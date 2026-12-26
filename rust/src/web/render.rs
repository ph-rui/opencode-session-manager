//! 页面响应构造：安全头、错误页与样式表。

use std::sync::OnceLock;

use askama::Template;
use axum::body::Body;
use bytes::BytesMut;
use futures_util::stream::{self, StreamExt};
use axum::http::header::{
    ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_SECURITY_POLICY,
    CONTENT_TYPE, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, REFERRER_POLICY,
    SET_COOKIE, VARY, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderMap, HeaderValue, Response, StatusCode};

use crate::compress;

const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; style-src 'self'; img-src 'self' data: blob:; form-action 'self'";

/// 内嵌的静态资源在进程内只压一次。CSS/JS/WASM 加起来约 570 KB，
/// 每次导航重新压一遍既费 CPU 也没有意义。
struct AssetCache {
    br: Vec<u8>,
    gzip: Vec<u8>,
    etag: String,
}

/// 静态资源缓存 5 分钟。浏览器在这段时间里切标签不再发资源请求；
/// 过期后带 `If-None-Match` 回来，内容没变只回 304。
/// 升级后旧资源最多再存活 5 分钟，HTML 始终是新的。
const ASSET_MAX_AGE: &str = "public, max-age=300";
const HTML_COMPRESS_MAX: usize = 16 * 1024 * 1024;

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
pub fn js(headers: &HeaderMap) -> Response<Body> {
    static CACHE: OnceLock<AssetCache> = OnceLock::new();
    asset(
        headers,
        "text/javascript; charset=utf-8",
        include_str!("../../static/ocs_wasm.js").as_bytes(),
        &CACHE,
    )
}

/// 返回内嵌的 wasm 模块；`application/wasm` 是 `instantiateStreaming` 的前提。
pub fn wasm(headers: &HeaderMap) -> Response<Body> {
    static CACHE: OnceLock<AssetCache> = OnceLock::new();
    asset(
        headers,
        "application/wasm",
        include_bytes!("../../static/ocs_wasm_bg.wasm").as_slice(),
        &CACHE,
    )
}

/// 返回内嵌样式表。
pub fn css(headers: &HeaderMap) -> Response<Body> {
    static CACHE: OnceLock<AssetCache> = OnceLock::new();
    asset(
        headers,
        "text/css; charset=utf-8",
        include_str!("../../static/ssr.css").as_bytes(),
        &CACHE,
    )
}

/// 静态资源：按 `Accept-Encoding` 返回进程内压好的那份，先比 `If-None-Match`。
fn asset(
    headers: &HeaderMap,
    content_type: &'static str,
    raw: &'static [u8],
    cache: &'static OnceLock<AssetCache>,
) -> Response<Body> {
    let cached = cache.get_or_init(|| AssetCache {
        br: compress::encode(raw, "br"),
        gzip: compress::encode(raw, "gzip"),
        etag: etag_of(raw),
    });
    let common = |builder: axum::http::response::Builder| {
        builder
            .header(CONTENT_TYPE, content_type)
            .header(CACHE_CONTROL, ASSET_MAX_AGE)
            .header(ETAG, cached.etag.as_str())
            .header(LAST_MODIFIED, last_modified())
            .header(VARY, "Accept-Encoding")
    };
    if not_modified(headers, &cached.etag) {
        return common(Response::builder().status(StatusCode::NOT_MODIFIED))
            .body(Body::empty())
            .unwrap_or_else(|_| fallback(StatusCode::INTERNAL_SERVER_ERROR));
    }
    let encoding = headers
        .get(ACCEPT_ENCODING)
        .and_then(|value| value.to_str().ok())
        .and_then(compress::accepted_encoding);
    let builder = common(Response::builder().status(StatusCode::OK));
    let (builder, body) = match encoding {
        Some("br") => (builder.header(CONTENT_ENCODING, "br"), cached.br.clone()),
        Some("gzip") => (builder.header(CONTENT_ENCODING, "gzip"), cached.gzip.clone()),
        _ => (builder, raw.to_vec()),
    };
    builder
        .header(CONTENT_LENGTH, body.len())
        .body(Body::from(body))
        .unwrap_or_else(|_| fallback(StatusCode::INTERNAL_SERVER_ERROR))
}

/// `Last-Modified` 取进程启动时间：资源是编译进二进制的，重启（升级）才有变化。
/// 浏览器缓存里既有 ETag 也有这个时间，重验证时任一命中都能走 304。
fn last_modified() -> &'static str {
    static VALUE: OnceLock<String> = OnceLock::new();
    VALUE.get_or_init(|| httpdate::fmt_http_date(std::time::SystemTime::now()))
}

/// 弱 ETag：只按内容算，压缩前后共用同一个值，必须配 `Vary: Accept-Encoding`。
fn etag_of(raw: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    raw.hash(&mut hasher);
    format!("W/\"{:x}-{:x}\"", raw.len(), hasher.finish())
}

fn not_modified(headers: &HeaderMap, etag: &str) -> bool {
    if let Some(value) = headers.get(IF_NONE_MATCH).and_then(|value| value.to_str().ok()) {
        return value
            .split(',')
            .any(|candidate| candidate.trim() == etag || candidate.trim() == "*");
    }
    let Some(since) = headers
        .get(IF_MODIFIED_SINCE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| httpdate::parse_http_date(value).ok())
    else {
        return false;
    };
    httpdate::parse_http_date(last_modified())
        .map(|modified| modified <= since)
        .unwrap_or(false)
}

/// 内嵌静态资源一律压一遍再发。SSE 与大块流式响应不经过这里。
pub async fn compress_html(resp: Response<Body>, accept_encoding: Option<&str>) -> Response<Body> {
    let is_html = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.starts_with("text/html"))
        .unwrap_or(false);
    let Some(encoding) = accept_encoding.and_then(compress::accepted_encoding) else {
        return resp;
    };
    if !is_html {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    if parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .map(|len| len > HTML_COMPRESS_MAX)
        .unwrap_or(false)
    {
        return Response::from_parts(parts, body);
    }
    let mut stream = body.into_data_stream();
    let mut raw = BytesMut::new();
    loop {
        match stream.next().await {
            Some(Ok(chunk)) => {
                if raw.len().saturating_add(chunk.len()) > HTML_COMPRESS_MAX {
                    let mut pieces: Vec<Result<axum::body::Bytes, axum::Error>> = Vec::new();
                    if !raw.is_empty() {
                        pieces.push(Ok(raw.freeze()));
                    }
                    pieces.push(Ok(chunk));
                    let body = Body::from_stream(stream::iter(pieces).chain(stream));
                    return Response::from_parts(parts, body);
                }
                raw.extend_from_slice(&chunk);
            }
            Some(Err(_)) => return fallback(StatusCode::INTERNAL_SERVER_ERROR),
            None => break,
        }
    }
    let raw = raw.freeze();
    let encoded = compress::encode(&raw, encoding);
    if encoded.len() >= raw.len() {
        return Response::from_parts(parts, Body::from(raw));
    }
    parts.headers.insert(
        CONTENT_ENCODING,
        HeaderValue::from_static(if encoding == "br" { "br" } else { "gzip" }),
    );
    parts.headers.insert(VARY, HeaderValue::from_static("Accept-Encoding"));
    Response::from_parts(parts, Body::from(encoded))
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
        let resp = css(&HeaderMap::new());
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/css; charset=utf-8");
    }

    #[test]
    fn wasm_assets_are_served() {
        let js = js(&HeaderMap::new());
        assert_eq!(js.status(), StatusCode::OK);
        assert_eq!(js.headers()[header::CONTENT_TYPE], "text/javascript; charset=utf-8");
        let wasm = wasm(&HeaderMap::new());
        assert_eq!(wasm.status(), StatusCode::OK);
        assert_eq!(wasm.headers()[header::CONTENT_TYPE], "application/wasm");
    }

    fn with_encoding(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_str(value).unwrap());
        headers
    }

    #[test]
    fn asset_compresses_and_caches() {
        let resp = css(&with_encoding("gzip, br"));
        assert_eq!(resp.headers()[CONTENT_ENCODING], "br");
        assert_eq!(resp.headers()[VARY], "Accept-Encoding");
        assert!(resp.headers()[CACHE_CONTROL].to_str().unwrap().contains("max-age="));
        let etag = resp.headers()[ETAG].to_str().unwrap().to_string();
        assert!(etag.starts_with("W/"));
        assert!(resp.headers()[CONTENT_LENGTH].to_str().unwrap().parse::<usize>().unwrap() > 0);

        let mut conditional = with_encoding("gzip");
        conditional.insert(IF_NONE_MATCH, HeaderValue::from_str(&etag).unwrap());
        let resp = css(&conditional);
        assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(resp.headers()[ETAG], etag.as_str());
    }

    #[test]
    fn asset_without_encoding_is_plain() {
        let resp = js(&HeaderMap::new());
        assert!(resp.headers().get(CONTENT_ENCODING).is_none());
        assert!(resp.headers().get(ETAG).is_some());
    }

    #[tokio::test]
    async fn html_is_compressed_only_when_accepted() {
        let resp = page(StatusCode::OK, "<p>hi</p>".repeat(200));
        assert!(resp.headers().get(CONTENT_ENCODING).is_none(), "未压缩由调用方保留");

        let compressed = compress_html(
            page(StatusCode::OK, "<p>hi</p>".repeat(200)),
            Some("gzip, br"),
        )
        .await;
        assert_eq!(compressed.headers()[CONTENT_ENCODING], "br");
        assert_eq!(compressed.headers()[VARY], "Accept-Encoding");

        let plain = compress_html(page(StatusCode::OK, "hi".to_string()), None).await;
        assert!(plain.headers().get(CONTENT_ENCODING).is_none());
    }

    #[tokio::test]
    async fn oversized_html_skips_compression_instead_of_500() {
        let big = vec![b'a'; HTML_COMPRESS_MAX + 1];
        let resp = page(StatusCode::OK, String::from_utf8(big.clone()).unwrap());
        let out = compress_html(resp, Some("gzip, br")).await;
        assert_eq!(out.status(), StatusCode::OK);
        assert!(out.headers().get(CONTENT_ENCODING).is_none());
        let body = axum::body::to_bytes(out.into_body(), usize::MAX).await.unwrap();
        assert_eq!(body.len(), big.len());
    }

    #[test]
    fn csp_allows_same_origin_wasm() {
        let resp = page(StatusCode::OK, String::new());
        let csp = resp.headers()[CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("script-src 'self' 'wasm-unsafe-eval'"));
        assert!(csp.contains("connect-src 'self'"));
    }
}
