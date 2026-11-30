//! 页面响应构造：安全头、错误页与样式表。

use askama::Template;
use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, SET_COOKIE,
    X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{Response, StatusCode};

const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; style-src 'self'; img-src 'self' data: blob:; form-action 'self'";

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorPage<'a> {
    pub title: &'a str,
    pub detail: &'a str,
    pub retry: Option<&'a str>,
}

/// HTML 响应，附带安全头与 `cache-control: no-store`。
#[allow(dead_code)] // 阶段 2 起供无 cookie 的页面使用。
pub fn page(status: StatusCode, html: String) -> Response<Body> {
    page_with_cookies(status, html, &[])
}

/// 同上，并追加 `Set-Cookie`（按传入顺序）。
pub fn page_with_cookies(status: StatusCode, html: String, cookies: &[String]) -> Response<Body> {
    let mut builder = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "text/html; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header(CONTENT_SECURITY_POLICY, CSP)
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(REFERRER_POLICY, "same-origin");
    for cookie in cookies {
        builder = builder.header(SET_COOKIE, cookie);
    }
    builder
        .body(Body::from(html))
        .unwrap_or_else(|_| fallback(status))
}

/// 错误页。`retry` 是「重试」链接的地址。
pub fn error(
    status: StatusCode,
    title: &str,
    detail: &str,
    retry: Option<&str>,
) -> Response<Body> {
    let page = ErrorPage {
        title,
        detail,
        retry,
    };
    match page.render() {
        Ok(html) => page_with_cookies(status, html, &[]),
        Err(e) => page_with_cookies(
            status,
            format!("<p>{title}</p><p>{detail}</p><p>模板渲染失败: {e}</p>"),
            &[],
        ),
    }
}

/// 返回内嵌的 wasm-bindgen 胶水脚本。
pub fn js() -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/javascript; charset=utf-8")
        .header(CACHE_CONTROL, "no-cache")
        .body(Body::from(include_str!("../../static/ocs_wasm.js")))
        .unwrap_or_else(|_| fallback(StatusCode::INTERNAL_SERVER_ERROR))
}

/// 返回内嵌的 wasm 模块；`application/wasm` 是 `instantiateStreaming` 的前提。
pub fn wasm() -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/wasm")
        .header(CACHE_CONTROL, "no-cache")
        .body(Body::from(include_bytes!("../../static/ocs_wasm_bg.wasm").as_slice()))
        .unwrap_or_else(|_| fallback(StatusCode::INTERNAL_SERVER_ERROR))
}

/// 返回内嵌样式表。
pub fn css() -> Response<Body> {
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "text/css; charset=utf-8")
        .header(CACHE_CONTROL, "no-cache")
        .body(Body::from(include_str!("../../static/ssr.css")))
        .unwrap_or_else(|_| fallback(StatusCode::INTERNAL_SERVER_ERROR))
}

fn fallback(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from("页面响应构造失败"))
        .expect("fallback response")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header;

    #[test]
    fn page_sets_security_headers() {
        let resp = page(StatusCode::OK, "<p>hi</p>".to_string());
        assert_eq!(resp.status(), StatusCode::OK);
        let h = resp.headers();
        assert_eq!(h[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(h[CACHE_CONTROL], "no-store");
        assert_eq!(h[X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert_eq!(h[REFERRER_POLICY], "same-origin");
        assert!(h[CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("default-src 'none'"));
    }

    #[test]
    fn page_carries_cookies() {
        let cookie = "ocs_csrf=abc; Path=/; SameSite=Lax".to_string();
        let resp = page_with_cookies(StatusCode::OK, String::new(), &[cookie]);
        assert_eq!(resp.headers()[SET_COOKIE], "ocs_csrf=abc; Path=/; SameSite=Lax");
    }

    #[test]
    fn css_is_served() {
        let resp = css();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/css; charset=utf-8");
    }

    #[test]
    fn wasm_assets_are_served() {
        let js = js();
        assert_eq!(js.status(), StatusCode::OK);
        assert_eq!(js.headers()[header::CONTENT_TYPE], "text/javascript; charset=utf-8");
        let wasm = wasm();
        assert_eq!(wasm.status(), StatusCode::OK);
        assert_eq!(wasm.headers()[header::CONTENT_TYPE], "application/wasm");
    }

    #[test]
    fn csp_allows_same_origin_wasm() {
        let resp = page(StatusCode::OK, String::new());
        let csp = resp.headers()[CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(csp.contains("connect-src 'self'"));
    }
}
