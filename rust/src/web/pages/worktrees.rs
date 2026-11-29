//! worktree 管理：列项目与目录，创建与删除。全部走表单 POST。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::web::client;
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
    let result = match action {
        "create" => create(state, &pairs, &project).await,
        "delete" => delete(state, &pairs, &project).await,
        _ => Err("未知操作".to_string()),
    };
    let back = query_url("/worktrees", &[("project", &project)]);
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

async fn delete(
    state: &AppState,
    pairs: &[(String, String)],
    project: &str,
) -> Result<String, String> {
    let directory = field_trim(pairs, "directory");
    if !directory.starts_with('/') || directory.chars().count() > PATH_MAX {
        return Err("目录必须是绝对路径".to_string());
    }
    let force = forms::field(pairs, "force") == Some("1");
    let body = json!({ "projectID": project, "directory": directory, "force": force });
    client::send_json(state, reqwest::Method::DELETE, "/api/worktree", Some(body))
        .await
        .map_err(|e| format!("删除失败：{e}"))?;
    Ok("已删除 worktree".to_string())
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
}
