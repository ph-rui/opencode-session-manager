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
    let view = diff::from_files(&items, true);
    let additions = view.files.iter().map(|f| f.additions).sum();
    let deletions = view.files.iter().map(|f| f.deletions).sum();
    let base = format!("/s/{session_id}/changes");
    let unified_href = base.clone();
    let split_href = query_url(&base, &[("view", "split")]);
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
    fn keeps_view_and_range_in_href() {
        let href = page_href("ses_1", "msg_a", "", "split");
        assert!(href.starts_with("/s/ses_1/diff?"));
        assert!(href.contains("from=msg_a"));
        assert!(href.contains("view=split"));
        assert!(!href.contains("to="));
    }
}
