//! 服务端渲染前端（阶段 1：骨架）。
//!
//! 页面由 `ocs` 直接渲染 HTML，不加载任何 JavaScript；现有 `/api/*` 代理与 `/__`
//! 端点保持不变。浏览器请求从这里进入，代理层不再承担界面逻辑。

pub mod client;
pub mod csrf;
pub mod diff;
pub mod forms;
pub mod highlight;
pub mod inbox;
pub mod list_query;
pub mod markdown;
pub mod messages;
pub mod page;
pub mod pages;
pub mod render;
pub mod sessions;
pub mod status;
pub mod tabs;
pub mod transcript;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderName, Request, Response, StatusCode};

const SEC_FETCH_SITE: HeaderName = HeaderName::from_static("sec-fetch-site");
const SEC_FETCH_MODE: HeaderName = HeaderName::from_static("sec-fetch-mode");

use crate::AppState;

/// 是否按浏览器整页请求处理（地址栏、链接、刷新、前进/后退）。
///
/// 会话已不存在时，整页请求回列表页并摘掉标签，脚本请求仍拿 404 自己处理，
/// 否则脚本会把列表页当成会话页解析。
///
/// 判定只看「是不是脚本请求」：`fetch`/XHR/`<img>` 由浏览器标成 `same-origin`、
/// `cors`、`no-cors` 之一，其余一律按整页处理。早先只认 `Sec-Fetch-Mode:
/// navigate`，不发这个头的客户端（旧内核、内嵌 WebView、剥掉 `Sec-Fetch-*`
/// 的反向代理）点开已删除的会话会落到「会话不存在」错误页上；2026-12-09
/// 用录屏复现过这一条路径。
pub fn is_navigation(headers: &HeaderMap) -> bool {
    !matches!(
        headers.get(SEC_FETCH_MODE).and_then(|v| v.to_str().ok()),
        Some("same-origin") | Some("cors") | Some("no-cors")
    )
}

/// 本次响应要用的 CSRF 令牌：cookie 里已有就复用，否则新生成并下发。
pub struct CsrfToken {
    pub value: String,
    pub set_cookie: bool,
}

pub fn csrf_token(headers: &HeaderMap) -> CsrfToken {
    match forms::cookie(headers, "ocs_csrf") {
        Some(value) if !value.is_empty() => CsrfToken {
            value,
            set_cookie: false,
        },
        _ => CsrfToken {
            value: csrf::new_token(),
            set_cookie: true,
        },
    }
}

pub fn csrf_cookie(token: &str) -> String {
    // 一年有效期：浏览器恢复上次标签、隔天再提交页面上的表单时，会话 cookie
    // 已经消失而表单里的令牌还在，会被误判成 CSRF 攻击。令牌只是随机数，
    // 长期保存不会扩大权限，真正的同源校验仍由 same_origin 负责。
    format!("ocs_csrf={token}; Path=/; SameSite=Lax; HttpOnly; Max-Age=31536000")
}

/// JSON 端点使用的 CSRF 请求头。浏览器同源请求可由页面从 `data-csrf` 读出并带上；
/// 跨站脚本拿不到 HttpOnly cookie 与同源页面里的令牌。
pub fn csrf_header(headers: &HeaderMap) -> &str {
    headers
        .get("x-ocs-csrf")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
}

pub fn csrf_ok(headers: &HeaderMap) -> bool {
    let cookie = forms::cookie(headers, "ocs_csrf");
    csrf::valid(cookie.as_deref(), csrf_header(headers))
}

/// 同源校验：优先看 `Sec-Fetch-Site`，缺失时比较 `Origin` 与 `Host`。
///
/// 两者都缺失时返回 false —— 无 Origin 的跨站表单提交必须被拒绝。
pub fn same_origin(headers: &HeaderMap) -> bool {
    if let Some(site) = headers.get(SEC_FETCH_SITE) {
        return match site.to_str() {
            Ok("same-origin") | Ok("none") => true,
            _ => false,
        };
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    match (host, origin) {
        (Some(host), Some(origin)) => {
            let without_scheme = origin
                .trim()
                .split_once("://")
                .map(|(_, rest)| rest)
                .unwrap_or(origin.trim());
            let origin_host = without_scheme.split('/').next().unwrap_or("");
            !origin_host.is_empty() && origin_host.eq_ignore_ascii_case(host)
        }
        _ => false,
    }
}

/// 读取动作结果提示，超过 300 字符截断，避免把上游正文整段塞进页面。
pub fn flash(pairs: &[(String, String)], name: &str) -> Option<String> {
    let value = forms::field(pairs, name)?;
    if value.is_empty() {
        return None;
    }
    let mut out: String = value.chars().take(300).collect();
    if value.chars().count() > 300 {
        out.push('…');
    }
    Some(out)
}

pub async fn serve(state: &AppState, req: Request<Body>) -> Response<Body> {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    // 页面正文（列表页 50 KB 上下）按客户端能力压一遍；SSE 等流式响应不走这里。
    let accept_encoding = req
        .headers()
        .get(header::ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let resp = match (method.as_str(), path.as_str()) {
        ("GET", "/") => pages::list::handle(state, req).await,
        ("GET", "/ssr.css") => render::css(req.headers()),
        ("GET", "/ocs_wasm.js") => render::js(req.headers()),
        ("GET", "/ocs_wasm_bg.wasm") => render::wasm(req.headers()),
        ("POST", "/update") => crate::update::form_handler(state, req).await,
        ("POST", "/update/later") => crate::update::later_handler(state, req).await,
        ("POST", "/prefs/thinking") => pages::home::prefs(state, req).await,
        ("GET", "/worktrees") | ("POST", "/worktrees") => {
            pages::worktrees::handle(state, req).await
        }
        ("GET", "/status") => {
            let query = req.uri().query().unwrap_or("").to_string();
            pages::status::handle(state, &query).await
        }
        ("GET", "/skills") => pages::skills::handle(state).await,
        ("GET", "/commands") => pages::commands::handle(state).await,
        ("POST", "/settings/diff") => pages::settings::diff_view(state, req).await,
        ("GET", "/settings") => {
            let query = req.uri().query().unwrap_or("").to_string();
            pages::settings::handle(state, &query, req.headers()).await
        }
        ("GET", "/new") | ("POST", "/new") => pages::new::handle(state, req).await,
        ("POST", "/new/import") => pages::new::import(state, req).await,
        ("GET", "/mcps") | ("POST", "/mcps") => pages::mcps::handle(state, req).await,
        ("POST", p) if p.starts_with("/s/") => {
            let segments: Vec<&str> = p["/s/".len()..].split('/').collect();
            match segments.as_slice() {
                [session_id, action @ ("send" | "command")] => {
                    pages::composer::handle(state, session_id, action, req).await
                }
                [session_id, "form"] => {
                    pages::interactions::submit_form(state, session_id, req).await
                }
                [session_id, "permission"] => {
                    pages::interactions::submit_permission(state, session_id, req).await
                }
                [session_id, action] => {
                    pages::actions::handle(state, session_id, action, req).await
                }
                _ => render::error(
                    StatusCode::NOT_FOUND,
                    "页面不存在",
                    &format!("没有 {p} 这个页面。"),
                    Some("/"),
                ),
            }
        }
        ("GET", p) if p.starts_with("/s/") => {
            let query = req.uri().query().unwrap_or("").to_string();
            let segments: Vec<&str> = p["/s/".len()..].split('/').collect();
            match segments.as_slice() {
                [session_id] => {
                    pages::session::handle(state, session_id, &query, req.headers()).await
                }
                [session_id, "live"] => pages::live::handle(state, session_id, &query).await,
                [session_id, "asks"] => {
                    pages::asks::handle(state, session_id, &query, req.headers()).await
                }
                [session_id, "delete"] => {
                    pages::actions::confirm(state, session_id, &query, req.headers()).await
                }
                [session_id, "family"] => pages::family::handle(state, session_id).await,
                [session_id, "timeline"] => pages::timeline::handle(state, session_id).await,
                [session_id, "transcript"] => {
                    pages::transcript::handle(state, session_id, &query).await
                }
                [session_id, "diff"] => {
                    pages::diff::handle(state, session_id, &query).await
                }
                [session_id, "changes"] => {
                    pages::diff::handle_changes(state, session_id, &query).await
                }
                [session_id, "form"] => {
                    pages::interactions::forms_page(state, session_id, &query, req.headers())
                        .await
                }
                [session_id, "permission"] => {
                    pages::interactions::permissions_page(
                        state,
                        session_id,
                        &query,
                        req.headers(),
                    )
                    .await
                }
                [session_id, "export.md"] | [session_id, "export.json"] => {
                    let format = p.rsplit('.').next().unwrap_or("");
                    pages::export::handle(state, session_id, &query, format).await
                }
                [session_id, "part", message_id, index] => {
                    pages::part::handle(state, session_id, message_id, index).await
                }
                _ => render::error(
                    StatusCode::NOT_FOUND,
                    "页面不存在",
                    &format!("没有 {p} 这个页面。"),
                    Some("/"),
                ),
            }
        }
        _ => render::error(
            StatusCode::NOT_FOUND,
            "页面不存在",
            &format!("没有 {path} 这个页面。"),
            Some("/"),
        ),
    };
    render::compress_html(resp, accept_encoding.as_deref()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn is_navigation_defaults_to_document_and_excludes_script_modes() {
        // 不发 Sec-Fetch-* 的客户端（旧内核、内嵌 WebView、代理剥头）按整页处理。
        let h = HeaderMap::new();
        assert!(is_navigation(&h));
        for mode in ["navigate", "websocket"] {
            let mut h = HeaderMap::new();
            h.insert(SEC_FETCH_MODE, HeaderValue::from_static(mode));
            assert!(is_navigation(&h), "mode={mode}");
        }
        for mode in ["same-origin", "cors", "no-cors"] {
            let mut h = HeaderMap::new();
            h.insert(SEC_FETCH_MODE, HeaderValue::from_static(mode));
            assert!(!is_navigation(&h), "mode={mode}");
        }
    }

    #[test]
    fn same_origin_accepts_matching_origin() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:49452"));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:49452"),
        );
        assert!(same_origin(&h));
    }

    #[test]
    fn same_origin_rejects_missing_or_mismatched() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:49452"));
        assert!(!same_origin(&h));
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://evil.example"),
        );
        assert!(!same_origin(&h));
        h.insert(SEC_FETCH_SITE, HeaderValue::from_static("cross-site"));
        assert!(!same_origin(&h));
    }

    #[test]
    fn same_origin_accepts_sec_fetch_same_origin() {
        let mut h = HeaderMap::new();
        h.insert(
            SEC_FETCH_SITE,
            HeaderValue::from_static("same-origin"),
        );
        assert!(same_origin(&h));
    }

    #[test]
    fn same_origin_rejects_bad_origin_and_missing_host() {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:49452"));
        h.insert(header::ORIGIN, HeaderValue::from_static("not a url"));
        assert!(!same_origin(&h));

        let mut h = HeaderMap::new();
        h.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:49452"),
        );
        assert!(!same_origin(&h));
    }

    #[test]
    fn csrf_ok_requires_matching_cookie_and_header() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("ocs_csrf=abc"));
        h.insert("x-ocs-csrf", HeaderValue::from_static("abc"));
        assert!(csrf_ok(&h));
        h.insert("x-ocs-csrf", HeaderValue::from_static("def"));
        assert!(!csrf_ok(&h));
        h.remove(header::COOKIE);
        h.insert("x-ocs-csrf", HeaderValue::from_static("abc"));
        assert!(!csrf_ok(&h));
    }

    #[test]
    fn csrf_token_reuses_cookie_and_marks_missing() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("ocs_csrf=abc"));
        let token = csrf_token(&h);
        assert_eq!(token.value, "abc");
        assert!(!token.set_cookie);

        let token = csrf_token(&HeaderMap::new());
        assert_eq!(token.value.len(), 64);
        assert!(token.set_cookie);
    }
}
