//! 首页骨架：上游状态与「思考块默认状态」偏好表单。
//!
//! 本阶段只用于验证模板、CSRF 与表单链路；列表页在阶段 2 替换本页。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::{LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, Request, Response, StatusCode};

use crate::web::{client, csrf, csrf_token, forms, render, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 64 * 1024;

#[derive(Template)]
#[template(path = "home.html")]
pub struct HomePage<'a> {
    pub csrf: &'a str,
    pub upstream_ok: bool,
    pub upstream_detail: String,
    pub thinking_hide: bool,
    pub version: &'static str,
}

pub async fn handle(state: &AppState, headers: &HeaderMap) -> Response<Body> {
    let token = csrf_token(headers);
    let thinking_hide = forms::cookie(headers, "ocs_thinking").as_deref() == Some("hide");
    let (upstream_ok, upstream_detail) =
        match client::get_json(state, "/api/session", &[("limit", "1")]).await {
            Ok(value) => {
                let count = value
                    .get("data")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
                (true, format!("已连接，最近取到 {count} 个会话"))
            }
            Err(e) => (false, e.to_string()),
        };
    let page = HomePage {
        csrf: &token.value,
        upstream_ok,
        upstream_detail,
        thinking_hide,
        version: env!("CARGO_PKG_VERSION"),
    };
    let html = match page.render() {
        Ok(html) => html,
        Err(e) => {
            return render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "模板渲染失败",
                &e.to_string(),
                Some("/"),
            )
        }
    };
    let cookies = if token.set_cookie {
        vec![crate::web::csrf_cookie(&token.value)]
    } else {
        Vec::new()
    };
    render::page_with_cookies(StatusCode::OK, html, &cookies)
}

pub async fn prefs(_state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let (_, body) = req.into_parts();
    let body = match to_bytes(body, BODY_LIMIT).await {
        Ok(b) => b,
        Err(_) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "表单内容超过 64 KB。",
                None,
            )
        }
    };
    let pairs = forms::parse_urlencoded(&body);
    let token = forms::field(&pairs, "csrf").unwrap_or("");
    let value = forms::field(&pairs, "value").unwrap_or("");
    let cookie = forms::cookie(&headers, "ocs_csrf");
    if !same_origin(&headers) || !csrf::valid(cookie.as_deref(), token) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some("/"),
        );
    }
    if value != "hide" && value != "show" {
        return render::error(
            StatusCode::BAD_REQUEST,
            "参数无效",
            "value 只能是 hide 或 show。",
            Some("/"),
        );
    }
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, "/")
        .header(
            SET_COOKIE,
            format!("ocs_thinking={value}; Path=/; SameSite=Lax; Max-Age=31536000"),
        )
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
