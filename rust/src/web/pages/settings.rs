//! 设置页：面板偏好与运行参数。只开放安全的本地偏好写入。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, Request, Response, StatusCode};

use crate::config;
use crate::config_diffs;
use crate::health;
use crate::web::{csrf, forms, render, same_origin};
use crate::AppState;

#[derive(Template)]
#[template(path = "settings.html")]
pub struct SettingsPage {
    pub version: &'static str,
    pub csrf: String,
    pub thinking_hide: bool,
    pub diff_view: String,
    pub auth: bool,
    pub upload_dir: String,
    pub public_dir: String,
    pub flash_ok: String,
}

pub async fn handle(state: &AppState, query: &str, headers: &HeaderMap) -> Response<Body> {
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let thinking_hide = forms::cookie(headers, "ocs_thinking").as_deref() != Some("show");
    let token = crate::web::csrf_token(headers);
    let page = SettingsPage {
        version: env!("CARGO_PKG_VERSION"),
        csrf: token.value.clone(),
        thinking_hide,
        diff_view: health::read_diff_view(&config::cli_config_file())
            .view
            .unwrap_or_else(|| "auto".to_string()),
        auth: state.panel_auth.is_some(),
        upload_dir: state.upload_dir.display().to_string(),
        public_dir: state.public_dir.display().to_string(),
        flash_ok,
    };
    match page.render() {
        Ok(html) => {
            let cookies = if token.set_cookie {
                vec![crate::web::csrf_cookie(&token.value)]
            } else {
                Vec::new()
            };
            render::page_with_cookies(StatusCode::OK, html, &cookies)
        }
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/settings"),
        ),
    }
}

/// `POST /settings/diff`：只写 cli.json 的 `diffs.view`，与 TUI 共用。
pub async fn diff_view(_state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let (_, body) = req.into_parts();
    let body = match to_bytes(body, 64 * 1024).await {
        Ok(body) => body,
        Err(_) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "表单内容超过 64 KB。",
                Some("/settings"),
            )
        }
    };
    let pairs = forms::parse_urlencoded(&body);
    let token = forms::field(&pairs, "csrf").unwrap_or("");
    let cookie = forms::cookie(&headers, "ocs_csrf");
    if !same_origin(&headers) || !csrf::valid(cookie.as_deref(), token) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some("/settings"),
        );
    }
    let view = forms::field(&pairs, "view").unwrap_or("auto");
    if !matches!(view, "auto" | "split" | "unified") {
        return redirect("/settings", None, Some("Diff 视图不合法"));
    }
    if let Err((_, message)) = config_diffs::write_diff_view(&config::cli_config_file(), view) {
        return redirect("/settings", None, Some(&message));
    }
    redirect("/settings", Some("已保存 Diff 视图"), None)
}

fn redirect(path: &str, ok: Option<&str>, err: Option<&str>) -> Response<Body> {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(message) = ok {
        params.push(("ok", message));
    }
    if let Some(message) = err {
        params.push(("err", message));
    }
    let location = if params.is_empty() {
        path.to_string()
    } else {
        crate::web::page::query_url(path, &params)
    };
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, location)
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
