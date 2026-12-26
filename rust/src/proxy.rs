//! 反向代理 /api/*：注入 Basic 鉴权、丢弃逐跳头、GET JSON 缓冲后压缩（顺手摘图）、
//! SSE 按行改写、其余流式透传。行为对齐 server.js 的 proxy()。

use std::io;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use bytes::BytesMut;
use futures_util::StreamExt;
use serde_json::Value;

use crate::discover::auth_header;
use crate::{sse, strip, util, AppState};

const PROXY_BODY_MAX: usize = 128 * 1024 * 1024;

const SKIP_REQUEST_HEADERS: [&str; 6] = [
    "host",
    "connection",
    "content-length",
    "accept-encoding",
    "authorization",
    "expect",
];
const SKIP_RESPONSE_HEADERS: [&str; 4] = [
    "content-encoding",
    "transfer-encoding",
    "connection",
    "content-length",
];

pub async fn handle(state: AppState, req: Request<Body>) -> Response<Body> {
    let (parts, body) = req.into_parts();
    let payload: Option<Bytes> = if parts.method == Method::GET || parts.method == Method::HEAD {
        None
    } else {
        let mut stream = body.into_data_stream();
        let mut buf = BytesMut::new();
        loop {
            match stream.next().await {
                Some(Ok(chunk)) => {
                    if buf.len().saturating_add(chunk.len()) > PROXY_BODY_MAX {
                        return util::json_response(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            &serde_json::json!({ "error": "请求体过大" }),
                        );
                    }
                    buf.extend_from_slice(&chunk);
                }
                Some(Err(e)) => {
                    return util::json_response(
                        StatusCode::BAD_REQUEST,
                        &serde_json::json!({
                            "error": "读取请求体失败",
                            "detail": e.to_string(),
                        }),
                    )
                }
                None => break,
            }
        }
        if buf.is_empty() {
            None
        } else {
            Some(buf.freeze())
        }
    };
    let url = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".to_string());
    proxy_once(
        &state,
        parts.method,
        &url,
        &parts.headers,
        payload,
        0,
    )
    .await
}

async fn proxy_once(
    state: &AppState,
    method: Method,
    url: &str,
    request_headers: &HeaderMap,
    payload: Option<Bytes>,
    attempt: u8,
) -> Response<Body> {
    let upstream = {
        let mut tries = attempt;
        loop {
            let snapshot = state.discovery.ensure(tries > 0).await;
            let Some(base) = snapshot.base.clone() else {
                return util::json_response(
                    StatusCode::BAD_GATEWAY,
                    &serde_json::json!({
                        "error": "OpenCode 服务不可用",
                        "detail": snapshot.error,
                    }),
                );
            };
            let target = format!("{base}{url}");

            let mut headers = HeaderMap::new();
            for (name, value) in request_headers.iter() {
                if SKIP_REQUEST_HEADERS.contains(&name.as_str()) {
                    continue;
                }
                headers.append(name.clone(), value.clone());
            }
            let auth = auth_header(&snapshot.password);
            if let Ok(v) = HeaderValue::from_str(&auth) {
                headers.insert(header::AUTHORIZATION, v);
            }
            headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));

            let request = state
                .client
                .request(method.clone(), &target)
                .headers(headers);
            let request = match &payload {
                Some(b) => request.body(b.clone()),
                None => request,
            };
            match request.send().await {
                Ok(resp) => {
                    // 服务重启会更换密码；重读 service.json 后重试一次
                    if resp.status() == StatusCode::UNAUTHORIZED && tries < 1 {
                        // 先把 401 响应体消费掉，避免占着上游连接。
                        let _ = resp.bytes().await;
                        tries += 1;
                        state.discovery.ensure(true).await;
                        continue;
                    }
                    break resp;
                }
                Err(e) => {
                    if tries < 1 {
                        tries += 1;
                        state.discovery.ensure(true).await;
                        continue;
                    }
                    return util::json_response(
                        StatusCode::BAD_GATEWAY,
                        &serde_json::json!({
                            "error": "无法连接 OpenCode 服务",
                            "detail": e.to_string(),
                        }),
                    );
                }
            }
        }
    };

    let status = upstream.status();
    let mut out_headers = HeaderMap::new();
    for (name, value) in upstream.headers().iter() {
        if SKIP_RESPONSE_HEADERS.contains(&name.as_str()) {
            continue;
        }
        out_headers.append(name.clone(), value.clone());
    }
    // API 一律不缓存：会话/消息/状态是活的
    out_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    let content_type = out_headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let is_json = content_type.to_ascii_lowercase().contains("json");
    let is_head = method == Method::HEAD;

    if method == Method::GET && status == StatusCode::OK && is_json {
        let raw = match upstream.bytes().await {
            Ok(b) => b,
            Err(_) => {
                // 读到一半断了（多半是客户端已经走了），体已消费，收工
                return build_response(StatusCode::OK, out_headers, Body::empty());
            }
        };
        let mut out = raw.clone();
        if strip::is_message_list_url(&Method::GET, 200, url, &content_type) {
            if let Ok(mut json) = serde_json::from_slice::<Value>(&raw) {
                if strip::strip_tool_uris(&mut json) > 0 {
                    if let Ok(text) = serde_json::to_vec(&json) {
                        out = Bytes::from(text);
                    }
                }
            }
        }
        let enc = request_headers
            .get(header::ACCEPT_ENCODING)
            .and_then(|v| v.to_str().ok())
            .and_then(crate::compress::accepted_encoding);
        if let Some(enc) = enc {
            if out.len() >= 1024 {
                out = Bytes::from(crate::compress::encode(&out, enc));
                out_headers.insert(
                    header::CONTENT_ENCODING,
                    HeaderValue::from_static(if enc == "br" { "br" } else { "gzip" }),
                );
                let vary = out_headers
                    .get(header::VARY)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                if !vary.to_ascii_lowercase().contains("accept-encoding") {
                    let merged = if vary.is_empty() {
                        "accept-encoding".to_string()
                    } else {
                        format!("{vary}, accept-encoding")
                    };
                    out_headers.insert(header::VARY, HeaderValue::from_str(&merged).unwrap());
                }
            }
        }
        out_headers.insert(
            header::CONTENT_LENGTH,
            HeaderValue::from_str(&out.len().to_string()).unwrap(),
        );
        let body = if is_head {
            Body::empty()
        } else {
            Body::from(out.clone())
        };
        return build_response(status, out_headers, body);
    }

    if method == Method::GET && content_type.to_ascii_lowercase().contains("event-stream") {
        // §8.47：SSE 里 session.tool.success 背着的 data: 图按行摘掉
        let stream = sse::sse_stream(upstream.bytes_stream());
        return build_response(status, out_headers, Body::from_stream(stream));
    }

    if is_head {
        return build_response(status, out_headers, Body::empty());
    }
    let stream = upstream
        .bytes_stream()
        .map(|r| r.map_err(|e| io::Error::other(e.to_string())));
    build_response(status, out_headers, Body::from_stream(stream))
}

fn build_response(status: StatusCode, headers: HeaderMap, body: Body) -> Response<Body> {
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    *resp.headers_mut() = headers;
    resp
}
