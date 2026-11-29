//! 会话时间线：只列用户消息，最新的在前，链接到会话页对应锚点。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use crate::web::client::{self, UpstreamError};
use crate::web::render;
use crate::web::sessions::{rel_time, valid_session_id};
use crate::AppState;

const TEXT_MAX: usize = 300;

#[derive(Template)]
#[template(path = "timeline.html")]
pub struct TimelinePage {
    pub id: String,
    pub title: String,
    pub rows: Vec<Row>,
}

pub struct Row {
    pub id: String,
    pub time: String,
    pub text: String,
}

pub async fn handle(state: &AppState, session_id: &str) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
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
    let now = crate::now_ms();
    let mut rows = Vec::new();
    if let Some(messages) = data.get("messages").and_then(|v| v.as_array()) {
        for message in messages {
            if message.get("type").and_then(|v| v.as_str()) != Some("user") {
                continue;
            }
            let Some(id) = message.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let text = message.get("text").and_then(|v| v.as_str()).unwrap_or("");
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let created = message
                .get("time")
                .and_then(|t| t.get("created"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            rows.push(Row {
                id: id.to_string(),
                time: rel_time(now, created),
                text: truncate(text, TEXT_MAX),
            });
        }
    }
    rows.reverse();
    let page = TimelinePage {
        id: session_id.to_string(),
        title,
        rows,
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some(&format!("/s/{session_id}")),
        ),
    }
}

fn truncate(text: &str, max: usize) -> String {
    let one_line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out: String = one_line.chars().take(max).collect();
    if one_line.chars().count() > max {
        out.push('…');
    }
    out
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
    fn truncates_and_collapses_whitespace() {
        assert_eq!(truncate("a\n\n b", 10), "a b");
        let long = "x".repeat(TEXT_MAX + 5);
        assert_eq!(truncate(&long, TEXT_MAX).chars().count(), TEXT_MAX + 1);
    }
}
