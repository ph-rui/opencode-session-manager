//! 会话转录页：把完整导出转成 Markdown 后以等宽文本展示，便于复制。
//!
//! 与下载的 `export.md` 用同一份生成逻辑；思考块与工具行由查询参数控制。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};

use crate::web::client::{self, UpstreamError};
use crate::web::forms;
use crate::web::page::query_url;
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::web::transcript;
use crate::AppState;

#[derive(Template)]
#[template(path = "transcript.html")]
pub struct TranscriptPage {
    pub id: String,
    pub title: String,
    pub text: String,
    pub thinking: bool,
    pub tools: bool,
    pub thinking_href: String,
    pub tools_href: String,
    pub download_href: String,
}

pub async fn handle(state: &AppState, session_id: &str, query: &str) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found();
    }
    let value = match client::get_json(
        state,
        &format!("/api/experimental/session/{session_id}/export"),
        &[("sanitize", "false")],
    )
    .await
    {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(),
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
        return render::error(
            StatusCode::BAD_GATEWAY,
            "读取会话失败",
            "上游没有返回会话数据。",
            Some(&format!("/s/{session_id}")),
        );
    };
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let thinking = forms::field(&pairs, "thinking") == Some("show");
    let tools = forms::field(&pairs, "tools") != Some("hide");
    let info = data.get("info").unwrap_or(data);
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(无标题)")
        .to_string();
    let messages = data
        .get("messages")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let base = format!("/s/{session_id}/transcript");
    let page = TranscriptPage {
        id: session_id.to_string(),
        title,
        text: transcript::to_markdown(info, messages, thinking, tools),
        thinking,
        tools,
        thinking_href: query_url(
            &base,
            &[
                ("thinking", if thinking { "hide" } else { "show" }),
                ("tools", if tools { "show" } else { "hide" }),
            ],
        ),
        tools_href: query_url(
            &base,
            &[
                ("thinking", if thinking { "show" } else { "hide" }),
                ("tools", if tools { "hide" } else { "show" }),
            ],
        ),
        download_href: query_url(
            &format!("/s/{session_id}/export.md"),
            &[
                ("thinking", if thinking { "show" } else { "hide" }),
                ("tools", if tools { "show" } else { "hide" }),
            ],
        ),
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some(&format!("/s/{session_id}/transcript")),
        ),
    }
}

fn not_found() -> Response<Body> {
    render::error(
        StatusCode::NOT_FOUND,
        "会话不存在",
        "会话 ID 不合法或上游没有这个会话。",
        Some("/"),
    )
}
