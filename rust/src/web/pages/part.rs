//! 单条 part 独立页面：工具输入/输出或长文本全文。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};

use crate::web::client::{self, UpstreamError};
use crate::web::messages::{part_from, Block};
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::AppState;

#[derive(Template)]
#[template(path = "part.html")]
pub struct PartPage {
    pub session_id: String,
    pub message_id: String,
    pub block: Block,
}

pub async fn handle(state: &AppState, session_id: &str, message_id: &str, index: &str) -> Response<Body> {
    if !valid_session_id(session_id) || !valid_session_id(message_id) {
        return not_found();
    }
    let Some(index) = index.parse::<usize>().ok().filter(|v| *v <= 1000) else {
        return not_found();
    };
    let path = format!("/api/session/{session_id}/message/{message_id}");
    let message = match client::get_json(state, &path, &[]).await {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(),
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取内容失败",
                &e.to_string(),
                Some(&format!("/s/{session_id}")),
            )
        }
    };
    let Some(message) = message.get("data") else {
        return not_found();
    };
    let Some(block) = part_from(message, session_id, message_id, index, false) else {
        return not_found();
    };
    let page = PartPage {
        session_id: session_id.to_string(),
        message_id: message_id.to_string(),
        block,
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

fn not_found() -> Response<Body> {
    render::error(
        StatusCode::NOT_FOUND,
        "内容不存在",
        "这条消息或分段不存在。",
        Some("/"),
    )
}
