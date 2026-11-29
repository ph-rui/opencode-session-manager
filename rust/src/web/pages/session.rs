//! 最小会话页：本阶段只渲染会话元信息，消息视图在阶段 3 接入。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use serde_json::json;

use crate::web::client::{self, UpstreamError};
use crate::web::render;
use crate::web::sessions::{rel_time, rows_from, valid_session_id};
use crate::AppState;

#[derive(Template)]
#[template(path = "session.html")]
pub struct SessionPage {
    pub id: String,
    pub title: String,
    pub directory: String,
    pub model: String,
    pub agent: String,
    pub status: &'static str,
    pub created: String,
    pub updated: String,
}

pub async fn handle(state: &AppState, id: &str) -> Response<Body> {
    if !valid_session_id(id) {
        return render::error(
            StatusCode::NOT_FOUND,
            "会话不存在",
            "会话 ID 不合法。",
            Some("/"),
        );
    }
    let path = format!("/api/session/{id}");
    let value = match client::get_json(state, &path, &[]).await {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => {
            return render::error(
                StatusCode::NOT_FOUND,
                "会话不存在",
                &format!("上游没有 {id} 这个会话。"),
                Some("/"),
            )
        }
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取会话失败",
                &e.to_string(),
                Some("/"),
            )
        }
    };
    let Some(info) = value.get("data").filter(|v| v.is_object()) else {
        return render::error(
            StatusCode::BAD_GATEWAY,
            "读取会话失败",
            "上游返回的会话数据不完整。",
            Some("/"),
        );
    };
    let row = rows_from(&json!({ "data": [info] })).into_iter().next();
    let Some(row) = row else {
        return render::error(
            StatusCode::BAD_GATEWAY,
            "读取会话失败",
            "上游返回的会话缺少 ID。",
            Some("/"),
        );
    };
    let now = crate::now_ms();
    let created_ms = info
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let agent = info
        .get("agent")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status = if row.archived {
        "已归档"
    } else if row.running {
        "运行中"
    } else {
        "空闲"
    };
    let page = SessionPage {
        id: row.id,
        title: row.title,
        directory: row.directory,
        model: row.model,
        agent,
        status,
        created: rel_time(now, created_ms),
        updated: rel_time(now, row.updated_ms),
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/"),
        ),
    }
}
