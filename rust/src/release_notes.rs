//! 更新说明(§8.104)：GET /__release-notes?version=x.y.z
//!
//! TUI 更新后弹的那份 What's new 就是 GitHub release 的正文（逐字一致），按 tag 取回
//! 交给前端现成的 md() 渲染。版本号只收 x.y.z（拼进 URL），拉不到就 ok:false，前端静默不弹。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, HeaderValue, Request, Response, StatusCode};
use percent_encoding::percent_decode_str;
use serde_json::Value;

use crate::util;
use crate::AppState;

const RELEASE_URL: &str = "https://api.github.com/repos/anomalyco/opencode/releases/tags/v";
const NOTES_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub struct NotesCache {
    map: Mutex<HashMap<String, (Instant, Value)>>,
}

fn no_store(resp: &mut Response<Body>) {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

fn query_version(query: Option<&str>) -> String {
    let Some(q) = query else {
        return String::new();
    };
    for pair in q.split('&') {
        let Some(value) = pair.strip_prefix("version=") else {
            continue;
        };
        let decoded = percent_decode_str(value).decode_utf8_lossy().to_string();
        return decoded.trim_start_matches(['v', 'V']).to_string();
    }
    String::new()
}

fn valid_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    // 只取标量再 await：`&Request<Body>` 不是 Sync，带过 await 会让 handler 的 future 不再 Send。
    let version = query_version(req.uri().query());
    let mut resp = handle_version(state, version).await;
    no_store(&mut resp);
    resp
}

async fn handle_version(state: &AppState, version: String) -> Response<Body> {
    if !valid_version(&version) {
        return util::json_response(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({ "ok": false, "error": "版本号不合法" }),
        );
    }
    match fetch_release_notes(state, &version).await {
        Ok(data) => {
            let mut body = data.clone();
            if let Some(obj) = body.as_object_mut() {
                obj.insert("ok".to_string(), Value::from(true));
            }
            util::json_response(StatusCode::OK, &body)
        }
        Err(_) => util::json_response(
            StatusCode::OK,
            &serde_json::json!({ "ok": false, "version": version }),
        ),
    }
}

async fn fetch_release_notes(state: &AppState, version: &str) -> Result<Value, String> {
    if let Some((at, data)) = state.notes.map.lock().unwrap().get(version) {
        if at.elapsed() < NOTES_TTL {
            return Ok(data.clone());
        }
    }
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    headers.insert(
        header::USER_AGENT,
        HeaderValue::from_static("opencode-session-manager"),
    );
    let url = format!("{RELEASE_URL}{version}");
    let response = match tokio::time::timeout(
        Duration::from_secs(10),
        state.client.get(&url).headers(headers).send(),
    )
    .await
    {
        Ok(Ok(r)) => r,
        _ => return Err("GitHub 不可达".to_string()),
    };
    if !response.status().is_success() {
        return Err(format!("GitHub HTTP {}", response.status().as_u16()));
    }
    let json: Value = match tokio::time::timeout(Duration::from_secs(10), response.json()).await {
        Ok(Ok(v)) => v,
        _ => return Err("GitHub 响应不是 JSON".to_string()),
    };
    let body = json.get("body").and_then(|b| b.as_str()).unwrap_or("");
    if body.trim().is_empty() {
        return Err("release 没有正文".to_string());
    }
    let name = json
        .get("name")
        .and_then(|n| n.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("v{version}"));
    // 面板自带 Markdown 渲染：前端直接注入，避免在 WASM 里重写 md()。
    let html = crate::web::markdown::render(body);
    let data = serde_json::json!({
        "version": version,
        "name": name,
        "body": body,
        "url": json.get("html_url").and_then(|u| u.as_str()).unwrap_or(""),
        "html": html,
    });
    state
        .notes
        .map
        .lock()
        .unwrap()
        .insert(version.to_string(), (Instant::now(), data.clone()));
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_must_be_exactly_semver() {
        assert!(valid_version("2.1.4"));
        assert!(!valid_version("2.1"));
        assert!(!valid_version("2.1.4-beta"));
        assert!(!valid_version("2..4"));
        assert!(!valid_version(""));
    }

    #[test]
    fn query_accepts_leading_v() {
        assert_eq!(query_version(Some("version=v2.1.4")), "2.1.4");
        assert_eq!(query_version(Some("x=1&version=1.0.0")), "1.0.0");
        assert_eq!(query_version(None), "");
        assert_eq!(query_version(Some("other=2")), "");
    }
}
