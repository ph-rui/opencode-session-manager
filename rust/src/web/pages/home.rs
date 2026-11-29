//! 偏好表单处理器：思考块默认收起/展开（阶段 3 起由会话页使用）。
//!
//! 首页已换成列表页，这里只保留 `POST /prefs/thinking` 的写入链路。

use axum::body::{to_bytes, Body};
use axum::http::header::{LOCATION, SET_COOKIE};
use axum::http::{Request, Response, StatusCode};

use crate::web::{csrf, forms, render, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 64 * 1024;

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
    let next = forms::field(&pairs, "next").unwrap_or("");
    let location = if next == "/settings" {
        "/settings?ok=%E5%B7%B2%E4%BF%9D%E5%AD%98"
    } else {
        "/"
    };
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, location)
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
