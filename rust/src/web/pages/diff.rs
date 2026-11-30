//! 变更页：上游 `/api/session/{id}/diff` 的最近一轮或指定消息区间的净变更。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use serde_json::Value;

use crate::web::client::{self, UpstreamError};
use crate::web::diff::{self, DiffFile};
use crate::web::forms;
use crate::web::page::query_url;
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::AppState;

#[derive(Template)]
#[template(path = "diff.html")]
pub struct DiffPage {
    pub id: String,
    pub title: String,
    pub files: Vec<DiffFile>,
    pub split: bool,
    pub unified_href: String,
    pub split_href: String,
    pub additions: u64,
    pub deletions: u64,
    pub from: String,
    pub to: String,
    pub modes: Vec<LinkView>,
    pub need_base: bool,
    pub base_links: Vec<LinkView>,
    pub base_label: String,
    pub empty_hint: String,
    pub is_changes: bool,
}

pub struct LinkView {
    pub label: String,
    pub href: String,
    pub active: bool,
}

pub async fn handle(state: &AppState, session_id: &str, query: &str) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let from = forms::field(&pairs, "from").unwrap_or("").trim().to_string();
    let to = forms::field(&pairs, "to").unwrap_or("").trim().to_string();
    if (!from.is_empty() && !valid_message_id(&from)) || (!to.is_empty() && !valid_message_id(&to))
    {
        return render::error(
            StatusCode::BAD_REQUEST,
            "消息 ID 不合法",
            "from / to 只能是上游消息 ID。",
            Some(&format!("/s/{session_id}/diff")),
        );
    }
    let split = forms::field(&pairs, "view") == Some("split");
    let info_path = format!("/api/session/{session_id}");
    let diff_path = format!("/api/session/{session_id}/diff");
    let (info_value, diff_value) = tokio::join!(
        client::get_json(state, &info_path, &[]),
        async {
            let mut params: Vec<(&str, &str)> = vec![("context", "3")];
            if !from.is_empty() {
                params.push(("from", &from));
            }
            if !to.is_empty() {
                params.push(("to", &to));
            }
            client::get_json(state, &diff_path, &params).await
        }
    );
    let info = match info_value {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(session_id),
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取会话失败",
                &e.to_string(),
                Some(&format!("/s/{session_id}")),
            )
        }
    };
    let title = info
        .get("data")
        .and_then(|d| d.get("title"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(无标题)")
        .to_string();
    let diff_value = match diff_value {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(session_id),
        Err(UpstreamError::Status(400, message)) => {
            return render::error(
                StatusCode::BAD_REQUEST,
                "无法计算变更",
                &message,
                Some(&format!("/s/{session_id}/diff")),
            )
        }
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取变更失败",
                &e.to_string(),
                Some(&format!("/s/{session_id}")),
            )
        }
    };
    let empty: Vec<Value> = Vec::new();
    let items = diff_value
        .get("data")
        .and_then(|v| v.as_array())
        .unwrap_or(&empty);
    let view = diff::from_files(items, true);
    let additions = view.files.iter().map(|f| f.additions).sum();
    let deletions = view.files.iter().map(|f| f.deletions).sum();
    let unified_href = page_href(session_id, &from, &to, "unified");
    let split_href = page_href(session_id, &from, &to, "split");
    let page = DiffPage {
        id: session_id.to_string(),
        title,
        files: view.files,
        split,
        unified_href,
        split_href,
        additions,
        deletions,
        from,
        to,
        modes: Vec::new(),
        need_base: false,
        base_links: Vec::new(),
        base_label: String::new(),
        empty_hint: "这一轮没有文件变更。".to_string(),
        is_changes: false,
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some(&format!("/s/{session_id}/diff")),
        ),
    }
}

/// 变更总览：从完整导出的工具 `metadata.files` 里按路径合并，保留每个文件最新的补丁。
pub async fn handle_changes(state: &AppState, session_id: &str, query: &str) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let split = forms::field(&pairs, "view") == Some("split");
    let mode = match forms::field(&pairs, "mode") {
        Some("branch") => "branch",
        Some("working") => "working",
        Some("committed") => "committed",
        _ => "turn",
    };
    let mut base_ref = forms::field(&pairs, "base").unwrap_or("").trim().to_string();
    let value = match client::get_json(
        state,
        &format!("/api/experimental/session/{session_id}/export"),
        &[("sanitize", "false")],
    )
    .await
    {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(session_id),
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取会话失败",
                &e.to_string(),
                Some(&format!("/s/{session_id}")),
            )
        }
    };
    let Some(data) = value.get("data").filter(|v| v.is_object()) else {
        return not_found(session_id);
    };
    let info = data.get("info").unwrap_or(data);
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(无标题)")
        .to_string();
    let directory = info
        .get("location")
        .and_then(|v| v.get("directory"))
        .or_else(|| info.get("directory"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut items: Vec<Value> = Vec::new();
    if let Some(messages) = data.get("messages").and_then(|v| v.as_array()) {
        for message in messages {
            let Some(content) = message.get("content").and_then(|v| v.as_array()) else {
                continue;
            };
            for part in content {
                let Some(files) = part
                    .get("state")
                    .and_then(|v| v.get("metadata"))
                    .and_then(|v| v.get("files"))
                    .and_then(|v| v.as_array())
                else {
                    continue;
                };
                for file in files {
                    let Some(path) = file.get("file").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    match items
                        .iter_mut()
                        .find(|item| item.get("file").and_then(|v| v.as_str()) == Some(path))
                    {
                        Some(existing) => *existing = file.clone(),
                        None => items.push(file.clone()),
                    }
                }
            }
        }
    }
    // 非「最近一轮」的三档来自 /api/vcs/diff：未提交不需要基线，全部 / 已提交需要。
    let needs_base = mode == "branch" || mode == "committed";
    let mut need_base = false;
    let mut base_links = Vec::new();
    let mut base_label = String::new();
    let mut empty_hint = match mode {
        "working" => "工作区没有未提交变更。".to_string(),
        "branch" => "与对比分支没有差异。".to_string(),
        "committed" => "相对对比分支没有已提交差异。".to_string(),
        _ => "这个会话没有记录到文件变更。".to_string(),
    };
    if mode != "turn" {
        if directory.is_empty() {
            need_base = true;
            empty_hint = "这个会话没有工程目录。".to_string();
        } else {
            if needs_base && base_ref.is_empty() {
                match client::get_json(
                    state,
                    "/api/vcs/base",
                    &[("location[directory]", directory.as_str())],
                )
                .await
                {
                    Ok(value) => {
                        if let Some(data) = value.get("data") {
                            base_ref = data
                                .get("ref")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            base_label = data
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(str::to_string)
                                .unwrap_or_else(|| short_ref(&base_ref));
                        }
                    }
                    Err(_) => {
                        need_base = true;
                        empty_hint = "请选择对比分支。".to_string();
                        if let Ok(value) = client::get_json(
                            state,
                            "/api/vcs/branch",
                            &[
                                ("location[directory]", directory.as_str()),
                                ("limit", "200"),
                            ],
                        )
                        .await
                        {
                            if let Some(list) = value.get("data").and_then(|v| v.as_array()) {
                                for name in list.iter().filter_map(|v| v.as_str()) {
                                    base_links.push(LinkView {
                                        label: short_ref(name),
                                        href: changes_href(
                                            session_id, mode, name, split,
                                        ),
                                        active: false,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            if needs_base && base_ref.is_empty() && !need_base {
                need_base = true;
            }
            if !needs_base || !base_ref.is_empty() {
                let mut params: Vec<(&str, &str)> = vec![
                    ("location[directory]", directory.as_str()),
                    ("mode", mode),
                    ("context", "3"),
                ];
                if !base_ref.is_empty() {
                    params.push(("base", base_ref.as_str()));
                    if base_label.is_empty() {
                        base_label = short_ref(&base_ref);
                    }
                }
                match client::get_json(state, "/api/vcs/diff", &params).await {
                    Ok(value) => {
                        if let Some(list) = value.get("data").and_then(|v| v.as_array()) {
                            items = list.clone();
                        }
                    }
                    Err(UpstreamError::Status(400, message)) => {
                        empty_hint = message;
                    }
                    Err(e) => {
                        return render::error(
                            StatusCode::BAD_GATEWAY,
                            "读取变更失败",
                            &e.to_string(),
                            Some(&format!("/s/{session_id}/changes")),
                        )
                    }
                }
            }
        }
    }
    let view = diff::from_files(&items, true);
    let additions = view.files.iter().map(|f| f.additions).sum();
    let deletions = view.files.iter().map(|f| f.deletions).sum();
    let unified_href = changes_href(session_id, mode, &base_ref, false);
    let split_href = changes_href(session_id, mode, &base_ref, true);
    let modes = [
        ("turn", "整个会话"),
        ("branch", "全部"),
        ("working", "未提交"),
        ("committed", "已提交"),
    ]
    .iter()
    .map(|(key, label)| LinkView {
        label: (*label).to_string(),
        href: changes_href(session_id, key, &base_ref, split),
        active: *key == mode,
    })
    .collect();
    let page = DiffPage {
        id: session_id.to_string(),
        title,
        files: view.files,
        split,
        unified_href,
        split_href,
        additions,
        deletions,
        from: String::new(),
        to: String::new(),
        modes,
        need_base,
        base_links,
        base_label,
        empty_hint,
        is_changes: true,
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some(&format!("/s/{session_id}/changes")),
        ),
    }
}

fn changes_href(session_id: &str, mode: &str, base: &str, split: bool) -> String {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if mode != "turn" {
        params.push(("mode", mode));
    }
    if !base.is_empty() {
        params.push(("base", base));
    }
    if split {
        params.push(("view", "split"));
    }
    let path = format!("/s/{session_id}/changes");
    if params.is_empty() {
        path
    } else {
        query_url(&path, &params)
    }
}

fn short_ref(value: &str) -> String {
    let short = value
        .strip_prefix("refs/heads/")
        .or_else(|| value.strip_prefix("refs/remotes/"))
        .unwrap_or(value);
    short.to_string()
}

fn page_href(session_id: &str, from: &str, to: &str, view: &str) -> String {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if !from.is_empty() {
        params.push(("from", from));
    }
    if !to.is_empty() {
        params.push(("to", to));
    }
    if view == "split" {
        params.push(("view", "split"));
    }
    let path = format!("/s/{session_id}/diff");
    if params.is_empty() {
        path
    } else {
        query_url(&path, &params)
    }
}

/// 上游消息 ID 形如 `msg_...`；这里只做字符集与长度校验，存在性交给上游。
fn valid_message_id(value: &str) -> bool {
    value.starts_with("msg_")
        && value.chars().count() > 4
        && value.chars().count() <= 200
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn not_found(_session_id: &str) -> Response<Body> {
    render::error(
        StatusCode::NOT_FOUND,
        "会话不存在",
        "会话 ID 不合法或上游没有这个会话。",
        Some("/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_message_ids() {
        assert!(valid_message_id("msg_abc-1"));
        for value in ["", "ses_1", "msg_", "msg_a/b", "msg_a b"] {
            assert!(!valid_message_id(value), "{value:?}");
        }
    }

    #[test]
    fn builds_changes_hrefs() {
        let href = changes_href("ses_1", "working", "", false);
        assert_eq!(href, "/s/ses_1/changes?mode=working");
        let split = changes_href("ses_1", "branch", "refs/heads/main", true);
        assert!(split.contains("mode=branch"));
        assert!(split.contains("base=refs%2Fheads%2Fmain") || split.contains("base=refs/heads/main"));
        assert!(split.contains("view=split"));
        assert_eq!(changes_href("ses_1", "turn", "", false), "/s/ses_1/changes");
        assert_eq!(short_ref("refs/heads/main"), "main");
        assert_eq!(short_ref("origin/dev"), "origin/dev");
    }

    #[test]
    fn keeps_view_and_range_in_href() {
        let href = page_href("ses_1", "msg_a", "", "split");
        assert!(href.starts_with("/s/ses_1/diff?"));
        assert!(href.contains("from=msg_a"));
        assert!(href.contains("view=split"));
        assert!(!href.contains("to="));
    }
}
