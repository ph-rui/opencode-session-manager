//! 静态托管：ETag / 304 / no-cache / br-gzip 压缩（压缩结果按「文件+ETag+编码」缓存）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode};
use percent_encoding::percent_decode_str;

use crate::compress;
use crate::AppState;

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        Some("json") => "application/json; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn forbidden() -> Response<Body> {
    Response::builder()
        .status(StatusCode::FORBIDDEN)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(Body::from("forbidden"))
        .expect("forbidden")
}

/// 把 URL 路径落到 public/ 下的文件；越界的一律 403。
fn resolve(public_dir: &Path, raw_path: &str) -> Result<PathBuf, ()> {
    let decoded = percent_decode_str(raw_path).decode_utf8_lossy();
    let decoded = if decoded == "/" {
        "/index.html".to_string()
    } else {
        decoded.to_string()
    };
    let rel = decoded.trim_start_matches('/');
    if rel.is_empty() || rel.contains('\0') {
        return Err(());
    }
    let mut out = public_dir.to_path_buf();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(());
        }
        out.push(seg);
    }
    if !out.starts_with(public_dir) {
        return Err(());
    }
    Ok(out)
}

/// 只收标量/可克隆的头，不收 `&Request`：`Body` 不是 `Sync`，
/// 把请求引用带过 await 会让整个 handler 的 future 不再 `Send`。
pub async fn serve_static(
    state: &AppState,
    method: Method,
    raw_path: String,
    headers: HeaderMap,
) -> Response<Body> {
    let Ok(file) = resolve(&state.public_dir, &raw_path) else {
        return forbidden();
    };
    let Ok(meta) = tokio::fs::metadata(&file).await else {
        return crate::util::text_response(StatusCode::NOT_FOUND, "not found");
    };
    if !meta.is_file() {
        return crate::util::text_response(StatusCode::NOT_FOUND, "not found");
    }
    let size = meta.len();
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let etag = format!("\"{:x}-{:x}\"", size, mtime_ms);
    let last_mod = meta
        .modified()
        .map(crate::util::http_date)
        .unwrap_or_else(|_| "Thu, 01 Jan 1970 00:00:00 GMT".to_string());

    if let Some(inm) = headers.get(header::IF_NONE_MATCH) {
        if inm.to_str().ok() == Some(etag.as_str()) {
            return Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header(header::ETAG, etag)
                .header(header::CACHE_CONTROL, "no-cache")
                .header(header::LAST_MODIFIED, last_mod)
                .header(header::VARY, "accept-encoding")
                .body(Body::empty())
                .expect("304");
        }
    }

    let Ok(data) = tokio::fs::read(&file).await else {
        return crate::util::text_response(StatusCode::NOT_FOUND, "not found");
    };

    let enc = headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .and_then(compress::accepted_encoding);
    let body: Arc<Vec<u8>> = match enc {
        Some(enc) => {
            let key = format!("{}|{}|{}", file.display(), etag, enc);
            let mut cache = state.static_cache.lock().unwrap();
            match cache.get(&key) {
                Some(hit) => hit.clone(),
                None => {
                    let out = Arc::new(compress::encode(&data, enc));
                    if cache.len() >= 24 {
                        cache.clear();
                    }
                    cache.insert(key, out.clone());
                    out
                }
            }
        }
        None => Arc::new(data),
    };

    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime_for(&file))
        .header(header::ETAG, etag)
        .header(header::LAST_MODIFIED, last_mod)
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::VARY, "accept-encoding")
        .header(header::CONTENT_LENGTH, body.len().to_string());
    if let Some(enc) = enc {
        builder = builder.header(header::CONTENT_ENCODING, HeaderValue::from_static(match enc {
            "br" => "br",
            _ => "gzip",
        }));
    }
    let is_head = method == Method::HEAD;
    builder
        .body(if is_head {
            Body::empty()
        } else {
            Body::from(body.as_ref().clone())
        })
        .expect("static response")
}
