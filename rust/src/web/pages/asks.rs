//! 会话页的待应答卡片：首屏内联渲染，脚本每隔几秒取一次增量。
//!
//! 和消息轮询分开：表单只在问题出现或处理完时变化，没必要跟着消息一起重绘。
//! 页面带上当前 `#asks` 的摘要，内容没变返回 204。

use askama::Template;
use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, Response, StatusCode};
use serde_json::json;

use crate::web::client;
use crate::web::pages::interactions::{
    asks_hash, forms_from, permissions_from, FormView, PermissionView,
};
use crate::web::sessions::valid_session_id;
use crate::web::{csrf_cookie, csrf_token, forms};
use crate::AppState;

#[derive(Template)]
#[template(path = "asks_inner.html")]
struct AsksFrag {
    session_id: String,
    csrf: String,
    next: String,
    forms: Vec<FormView>,
    perms: Vec<PermissionView>,
}

pub async fn handle(
    state: &AppState,
    id: &str,
    query: &str,
    headers: &HeaderMap,
) -> Response<Body> {
    if !valid_session_id(id) {
        return no_content();
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let known = forms::field(&pairs, "h").unwrap_or("");
    let empty = json!({ "data": [] });
    let forms_path = format!("/api/session/{id}/form");
    let perms_path = format!("/api/session/{id}/permission");
    let (forms_value, perms_value) = tokio::join!(
        client::get_json(state, &forms_path, &[]),
        client::get_json(state, &perms_path, &[]),
    );
    let forms_raw = forms_value.as_ref().unwrap_or(&empty);
    let perms_raw = perms_value.as_ref().unwrap_or(&empty);
    let hash = asks_hash(forms_raw, perms_raw);
    if hash == known {
        return no_content();
    }
    let forms = forms_from(forms_raw);
    let perms = permissions_from(perms_raw);
    let hidden = forms.is_empty() && perms.is_empty();
    let token = csrf_token(headers);
    // 会话页可能带 side/筛选参数；提交后要回同一地址，只接受同会话路径。
    let prefix = format!("/s/{id}");
    let next = forms::field(&pairs, "next")
        .map(str::trim)
        .filter(|value| {
            *value == prefix
                || value
                    .strip_prefix(prefix.as_str())
                    .map(|rest| rest.starts_with('/') || rest.starts_with('?'))
                    .unwrap_or(false)
        })
        .unwrap_or(&prefix)
        .to_string();
    let frag = AsksFrag {
        session_id: id.to_string(),
        csrf: token.value.clone(),
        next,
        forms,
        perms,
    };
    let Ok(html) = frag.render() else {
        return no_content();
    };
    let body = json!({ "h": hash, "hidden": hidden, "html": html }).to_string();
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/json; charset=utf-8")
        .header(CACHE_CONTROL, "no-store");
    if token.set_cookie {
        builder = builder.header(SET_COOKIE, csrf_cookie(&token.value));
    }
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| no_content())
}

fn no_content() -> Response<Body> {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| Response::new(Body::empty()))
}
