//! worktree 管理：列项目与目录，创建与删除。全部走表单 POST。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::web::client::{self, UpstreamError};
use crate::web::page::query_url;
use crate::web::render;
use crate::web::{csrf, forms, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 64 * 1024;
const NAME_MAX: usize = 120;
const PATH_MAX: usize = 4096;

#[derive(Template)]
#[template(path = "worktrees.html")]
pub struct WorktreesPage {
    pub csrf: String,
    pub projects: Vec<Project>,
    pub project: String,
    pub worktrees: Vec<Worktree>,
    pub flash_ok: String,
    pub flash_err: String,
}

pub struct Project {
    pub id: String,
    pub label: String,
}

pub struct Worktree {
    pub directory: String,
    pub strategy: String,
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    if req.method() == axum::http::Method::POST {
        return submit(state, req).await;
    }
    page(state, req).await
}

async fn page(state: &AppState, req: Request<Body>) -> Response<Body> {
    let query = req.uri().query().unwrap_or("").to_string();
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    let project = forms::field(&pairs, "project").unwrap_or("").to_string();
    let projects_value = match client::get_json(state, "/api/project", &[]).await {
        Ok(value) => value,
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取项目失败",
                &e.to_string(),
                Some("/worktrees"),
            )
        }
    };
    let projects = projects_from(&projects_value);
    let mut worktrees = Vec::new();
    if !project.is_empty() {
        if !valid_project_id(&project) {
            return render::error(
                StatusCode::BAD_REQUEST,
                "项目 ID 不合法",
                "project 参数只能包含字母、数字、连字符与下划线。",
                Some("/worktrees"),
            );
        }
        match client::get_json(state, "/api/worktree", &[("projectID", &project)]).await {
            Ok(value) => worktrees = worktrees_from(&value),
            Err(e) => {
                return render::error(
                    StatusCode::BAD_GATEWAY,
                    "读取 worktree 失败",
                    &e.to_string(),
                    Some("/worktrees"),
                )
            }
        }
    }
    let token = crate::web::csrf_token(req.headers());
    let page = WorktreesPage {
        csrf: token.value.clone(),
        projects,
        project,
        worktrees,
        flash_ok,
        flash_err,
    };
    match page.render() {
        Ok(html) => {
            let cookies = if token.set_cookie {
                vec![crate::web::csrf_cookie(&token.value)]
            } else {
                Vec::new()
            };
            render::page_with_cookies(StatusCode::OK, html, &cookies)
        }
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/worktrees"),
        ),
    }
}

async fn submit(state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let (_, body) = req.into_parts();
    let body = match to_bytes(body, BODY_LIMIT).await {
        Ok(body) => body,
        Err(_) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "表单内容超过 64 KB。",
                Some("/worktrees"),
            )
        }
    };
    let pairs = forms::parse_urlencoded(&body);
    let token = forms::field(&pairs, "csrf").unwrap_or("");
    let cookie = forms::cookie(&headers, "ocs_csrf");
    if !same_origin(&headers) || !csrf::valid(cookie.as_deref(), token) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some("/worktrees"),
        );
    }
    let action = forms::field(&pairs, "action").unwrap_or("");
    let project = forms::field(&pairs, "projectID")
        .unwrap_or("")
        .trim()
        .to_string();
    if !valid_project_id(&project) {
        return redirect("/worktrees", None, Some("项目 ID 不合法"));
    }
    let back = query_url("/worktrees", &[("project", &project)]);
    // 删除时上游报「有未提交改动」(forceRequired) 就转带文件清单的确认页，
    // 对照 JS 版 §8.61：先列文件，二次确认才 force 删除。
    if matches!(action, "delete" | "delete_force") {
        let directory = field_trim(&pairs, "directory");
        let force = action == "delete_force" || forms::field(&pairs, "force") == Some("1");
        return match delete(state, &project, &directory, force).await {
            Ok(message) => redirect(&back, Some(&message), None),
            Err(DeleteErr::Failed(message)) => redirect(&back, None, Some(&message)),
            Err(DeleteErr::Blocked(blocked)) => {
                confirm_page(&headers, &project, &directory, &blocked).await
            }
        };
    }
    let result = match action {
        "create" => create(state, &pairs, &project).await,
        _ => Err("未知操作".to_string()),
    };
    match result {
        Ok(message) => redirect(&back, Some(&message), None),
        Err(message) => redirect(&back, None, Some(&message)),
    }
}

async fn create(
    state: &AppState,
    pairs: &[(String, String)],
    project: &str,
) -> Result<String, String> {
    let directory = field_trim(pairs, "directory");
    if directory.is_empty() {
        return Err("目录不能为空".to_string());
    }
    if !directory.starts_with('/') || directory.chars().count() > PATH_MAX {
        return Err("目录必须是绝对路径且不超过 4096 个字符".to_string());
    }
    let mut body = json!({ "projectID": project, "directory": directory });
    for key in ["name", "branch", "from"] {
        let value = field_trim(pairs, key);
        if value.is_empty() {
            continue;
        }
        if value.chars().count() > PATH_MAX {
            return Err(format!("{key} 过长"));
        }
        body[key] = json!(value);
    }
    if let Some(name) = body.get("name").and_then(|v| v.as_str()) {
        if name.chars().count() > NAME_MAX {
            return Err(format!("名称不能超过 {NAME_MAX} 个字符"));
        }
    }
    client::send_json(state, reqwest::Method::POST, "/api/worktree", Some(body))
        .await
        .map_err(|e| format!("创建失败：{e}"))?;
    Ok("已创建 worktree".to_string())
}

async fn delete(state: &AppState, project: &str, directory: &str, force: bool) -> Result<String, DeleteErr> {
    if !directory.starts_with('/') || directory.chars().count() > PATH_MAX {
        return Err(DeleteErr::Failed("目录必须是绝对路径".to_string()));
    }
    let body = json!({ "projectID": project, "directory": directory, "force": force });
    match client::send_json(state, reqwest::Method::DELETE, "/api/worktree", Some(body)).await {
        Ok(_) => Ok("已删除 worktree".to_string()),
        Err(e) => {
            if !force {
                if let UpstreamError::Status(_, text) = &e {
                    if force_required(text) {
                        // 尽力拉未提交文件清单；拉不到降级为纯文案确认页（对照 JS 版 confirm 回退）。
                        let (files, status_fetched) = match client::get_json(
                            state,
                            "/api/vcs/status",
                            &[("location[directory]", directory)],
                        )
                        .await
                        {
                            Ok(value) => (files_from_status(&value, directory), true),
                            Err(_) => (Vec::new(), false),
                        };
                        return Err(DeleteErr::Blocked(WtDeleteBlock {
                            files,
                            status_fetched,
                        }));
                    }
                }
            }
            Err(DeleteErr::Failed(format!("删除失败：{e}")))
        }
    }
}

/// 删除被上游拦截：要求 force，附尽力获取的未提交文件清单。
#[derive(Clone, Debug)]
pub struct WtDeleteBlock {
    pub files: Vec<WtFile>,
    pub status_fetched: bool,
}

/// 未提交文件条目（对照 JS 版 `wtStatusFiles` / `wtRelFile` / `wtStatusMark` 语义）。
#[derive(Clone, Debug)]
pub struct WtFile {
    pub rel: String,
    pub mark: char,
    pub cls: &'static str,
    pub add: i64,
    pub del: i64,
}

enum DeleteErr {
    Failed(String),
    Blocked(WtDeleteBlock),
}

/// 与 JS 版一致：只认错误正文里的 `data.forceRequired == true`，不限制状态码。
/// 上游正文可能被客户端截断到 500 字符，JSON 解析失败时退回文本查找。
pub fn force_required(body: &str) -> bool {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        return value
            .get("data")
            .and_then(|d| d.get("forceRequired"))
            .and_then(|v| v.as_bool())
            == Some(true);
    }
    body.contains("\"forceRequired\":true") || body.contains("\"forceRequired\": true")
}

/// 与 JS 版 `normPath` 一致：去掉空段与 `.`，合并 `..`。
fn norm_path(p: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in p.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            out.pop();
        } else {
            out.push(seg);
        }
    }
    format!("/{}", out.join("/"))
}

/// 从 `/api/vcs/status` 响应提取改动文件（对照 JS 版 `wtStatusFiles`）：
/// 只留 file 非空的条目；目录前缀剥成相对路径，目录外文件保留原值；
/// 状态 added/deleted/其它 → A/D/M 标记。
pub fn files_from_status(value: &Value, dir: &str) -> Vec<WtFile> {
    let raw = value
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| value.as_array())
        .cloned()
        .unwrap_or_default();
    let dir = norm_path(dir);
    let prefix = format!("{dir}/");
    raw.into_iter()
        .filter_map(|f| {
            let file = f.get("file").and_then(|v| v.as_str())?.to_string();
            if file.is_empty() {
                return None;
            }
            let status = f.get("status").and_then(|v| v.as_str()).unwrap_or("modified");
            let add = f.get("additions").and_then(|v| v.as_i64()).unwrap_or(0);
            let del = f.get("deletions").and_then(|v| v.as_i64()).unwrap_or(0);
            let nf = norm_path(&file);
            let rel = if nf == dir {
                nf
            } else if let Some(r) = nf.strip_prefix(&prefix) {
                r.to_string()
            } else {
                file
            };
            let (mark, cls) = match status {
                "added" => ('A', "add"),
                "deleted" => ('D', "del"),
                _ => ('M', "mod"),
            };
            Some(WtFile { rel, mark, cls, add, del })
        })
        .collect()
}

/// 删除被拦截时的确认页：列未提交文件清单，二次确认后才发 force 删除。
async fn confirm_page(
    headers: &HeaderMap,
    project: &str,
    directory: &str,
    blocked: &WtDeleteBlock,
) -> Response<Body> {
    let token = crate::web::csrf_token(headers);
    let page = WtDeleteConfirm {
        project: project.to_string(),
        directory: directory.to_string(),
        files: blocked.files.clone(),
        status_fetched: blocked.status_fetched,
        csrf: token.value.clone(),
    };
    match page.render() {
        Ok(html) => {
            let cookies = if token.set_cookie {
                vec![crate::web::csrf_cookie(&token.value)]
            } else {
                Vec::new()
            };
            render::page_with_cookies(StatusCode::OK, html, &cookies)
        }
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/worktrees"),
        ),
    }
}

/// 删除确认页（未提交文件清单 + 「仍然删除」/「取消」）。
#[derive(Template)]
#[template(path = "worktree_delete_confirm.html")]
pub struct WtDeleteConfirm {
    pub project: String,
    pub directory: String,
    pub files: Vec<WtFile>,
    pub status_fetched: bool,
    pub csrf: String,
}

fn field_trim(pairs: &[(String, String)], key: &str) -> String {
    forms::field(pairs, key).unwrap_or("").trim().to_string()
}

pub fn valid_project_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 200
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn projects_from(value: &Value) -> Vec<Project> {
    let list = value
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| value.as_array());
    let Some(list) = list else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let canonical = item
                .get("canonical")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .unwrap_or(&id);
            Some(Project {
                label: if canonical.is_empty() {
                    name.to_string()
                } else {
                    format!("{name} · {canonical}")
                },
                id,
            })
        })
        .collect()
}

fn worktrees_from(value: &Value) -> Vec<Worktree> {
    let list = value
        .get("data")
        .and_then(|v| v.as_array())
        .or_else(|| value.as_array());
    let Some(list) = list else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let directory = item.get("directory")?.as_str()?.to_string();
            let strategy = item
                .get("strategy")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(Worktree {
                directory,
                strategy,
            })
        })
        .collect()
}

fn redirect(path: &str, ok: Option<&str>, err: Option<&str>) -> Response<Body> {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(message) = ok {
        params.push(("ok", message));
    }
    if let Some(message) = err {
        params.push(("err", message));
    }
    let location = if params.is_empty() {
        path.to_string()
    } else {
        query_url(path, &params)
    };
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, location)
        .body(Body::empty())
        .unwrap_or_else(|_| {
            render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "响应构造失败",
                "",
                None,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_project_ids() {
        for value in ["prj_1", "abc-def", "x"] {
            assert!(valid_project_id(value), "{value}");
        }
        for value in ["", "a b", "a/b", "a;b"] {
            assert!(!valid_project_id(value), "{value:?}");
        }
    }

    #[test]
    fn parses_projects() {
        let value = json!([{ "id": "p1", "canonical": "/proj", "name": "项目" }]);
        let list = projects_from(&value);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "p1");
        assert!(list[0].label.contains("项目"));
        assert!(list[0].label.contains("/proj"));
    }

    #[test]
    fn force_required_detection() {
        assert!(force_required(r#"{"error":"x","data":{"forceRequired":true}}"#));
        assert!(force_required(r#"{"data":{"forceRequired": true}}"#));
        assert!(!force_required(r#"{"data":{"forceRequired":false}}"#));
        assert!(!force_required(r#"{"error":"other"}"#));
        assert!(!force_required(""));
        // 正文被截断导致 JSON 解析失败时，退回文本匹配
        assert!(force_required(r#"{"data":{"forceRequired":true,"files":["a.txt","b.tx"#));
        assert!(!force_required(r#"{"data":{"forceRequired":false,"files":["a.txt"#));
    }

    #[test]
    fn wt_status_files() {
        let value = json!({ "data": [
            { "file": "/proj/.wt/a/src/a.txt", "status": "modified", "additions": 2, "deletions": 1 },
            { "file": "/proj/.wt/a/new.txt", "status": "added", "additions": 5, "deletions": 0 },
            { "file": "/proj/.wt/a/gone.txt", "status": "deleted", "additions": 0, "deletions": 9 },
            { "file": "/elsewhere/keep.txt", "status": "modified", "additions": 1, "deletions": 1 },
            { "file": "" },
            { "status": "added" },
        ]});
        let files = files_from_status(&value, "/proj/.wt/a");
        assert_eq!(files.len(), 4);
        assert_eq!(files[0].rel, "src/a.txt");
        assert_eq!(files[0].mark, 'M');
        assert_eq!(files[0].cls, "mod");
        assert_eq!((files[0].add, files[0].del), (2, 1));
        assert_eq!((files[1].rel.as_str(), files[1].mark), ("new.txt", 'A'));
        assert_eq!((files[2].rel.as_str(), files[2].mark), ("gone.txt", 'D'));
        // 目录外文件保留原路径
        assert_eq!(files[3].rel, "/elsewhere/keep.txt");
        // data 直接是数组也认
        let flat = json!([ { "file": "/x/y", "status": "added" } ]);
        assert_eq!(files_from_status(&flat, "/x").len(), 1);
        // 空响应
        assert!(files_from_status(&json!({}), "/x").is_empty());
    }
}
