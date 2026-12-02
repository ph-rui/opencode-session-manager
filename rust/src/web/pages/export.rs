//! 会话导出：`/s/{id}/export.md` 与 `.json`。
//!
//! 数据取自上游完整导出接口，不受会话页分页与截断影响。Markdown 的 `thinking`、
//! `tools` 查询参数控制是否包含思考块与工具行；JSON 原样返回上游 `data`。

use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{Response, StatusCode};
use crate::web::client::{self, UpstreamError};
use crate::web::forms;
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::web::transcript;
use crate::AppState;

pub async fn handle(
    state: &AppState,
    session_id: &str,
    query: &str,
    format: &str,
) -> Response<Body> {
    if !valid_session_id(session_id) {
        return render::error(
            StatusCode::NOT_FOUND,
            "会话不存在",
            "会话 ID 不合法或上游没有这个会话。",
            Some("/"),
        );
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    // 与 JS 版默认一致：JSON 导出脱敏（隐藏标题、目录与 metadata）。
    // 需要保留原值时显式加 `?raw=1` 或 `?sanitize=false`。Markdown 不受影响。
    let sanitize = format == "json"
        && forms::field(&pairs, "raw").is_none()
        && forms::field(&pairs, "sanitize") != Some("false");
    let value = match client::get_json(
        state,
        &format!("/api/experimental/session/{session_id}/export"),
        &[("sanitize", if sanitize { "true" } else { "false" })],
    )
    .await
    {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => {
            return render::error(
                StatusCode::NOT_FOUND,
                "会话不存在",
                "上游没有这个会话。",
                Some("/"),
            )
        }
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
            "导出失败",
            "上游没有返回会话数据。",
            Some(&format!("/s/{session_id}")),
        );
    };
    let filename = format!("session-{session_id}.{format}");
    if format == "json" {
        let bytes = match serde_json::to_vec_pretty(&value) {
            Ok(bytes) => bytes,
            Err(e) => {
                return render::error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "导出失败",
                    &e.to_string(),
                    Some(&format!("/s/{session_id}")),
                )
            }
        };
        return download("application/json; charset=utf-8", &filename, bytes);
    }

    let thinking = forms::field(&pairs, "thinking") == Some("show");
    let tools = forms::field(&pairs, "tools") != Some("hide");
    let info = data.get("info").unwrap_or(data);
    let messages = data
        .get("messages")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    let markdown = transcript::to_markdown(info, messages, thinking, tools);
    download(
        "text/markdown; charset=utf-8",
        &filename,
        markdown.into_bytes(),
    )
}

fn download(content_type: &str, filename: &str, bytes: Vec<u8>) -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, content_type)
        .header(
            CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .header(CACHE_CONTROL, "no-store")
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(REFERRER_POLICY, "no-referrer")
        .body(Body::from(bytes))
        .unwrap_or_else(|_| {
            render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "响应构造失败",
                "",
                None,
            )
        })
}
