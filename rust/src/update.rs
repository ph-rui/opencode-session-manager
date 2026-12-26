//! OpenCode 版本检查与更新(§8.103)：GET /__update-check、POST /__update。
//!
//! 版本来源是 GitHub tags(anomalyco/opencode)：npm 上的 opencode-ai 还停在 V1 线。
//! tags 未认证限流 60 次/h/IP，所以缓存 1 小时；检查失败一律静默(ok:false)。

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use serde_json::Value;

use crate::util;
use crate::AppState;

const TAGS_URL: &str = "https://api.github.com/repos/anomalyco/opencode/tags";
const VERSION_TTL: Duration = Duration::from_secs(5 * 60);
const LATEST_TTL: Duration = Duration::from_secs(60 * 60);

pub struct UpdateState {
    current: Mutex<(String, Option<Instant>)>,
    latest: Mutex<(String, Option<Instant>)>,
    pub in_flight: AtomicBool,
    /// 后台更新的最终结果；页面刷新时用它写更新条，展示一次后清空。
    outcome: Mutex<UpdateOutcome>,
    checking: AtomicBool,
}

#[derive(Default, Clone)]
pub struct UpdateOutcome {
    pub error: Option<String>,
    pub new_version: Option<String>,
}

impl Default for UpdateState {
    fn default() -> Self {
        UpdateState {
            current: Mutex::new((String::new(), None)),
            latest: Mutex::new((String::new(), None)),
            in_flight: AtomicBool::new(false),
            outcome: Mutex::new(UpdateOutcome::default()),
            checking: AtomicBool::new(false),
        }
    }
}

/// 页面首屏渲染用的更新条状态，只读缓存，不发网络请求。
pub struct BarView {
    pub text: String,
    pub busy: bool,
    pub skip: String,
}

pub fn bar(state: &AppState, skip: &str) -> BarView {
    let busy = state.update.in_flight.load(Ordering::SeqCst);
    if busy {
        return BarView {
            text: "正在更新…（下载新二进制，完成后刷新本页）".to_string(),
            busy: true,
            skip: skip.to_string(),
        };
    }
    // 结果只提示一次：刷新页看到后清空，避免一直挂着「已更新」。
    let outcome = std::mem::take(&mut *state.update.outcome.lock().unwrap());
    if let Some(error) = outcome.error {
        return BarView {
            text: format!("更新失败：{}", clip(&error)),
            busy: false,
            skip: skip.to_string(),
        };
    }
    if let Some(version) = outcome.new_version {
        return BarView {
            text: format!("已更新到 v{version}，请刷新本页"),
            busy: false,
            skip: skip.to_string(),
        };
    }
    if let Some((current, latest, true)) = cached(state) {
        if latest != skip {
            return BarView {
                text: format!("OpenCode {latest} 可用（当前 {current}）"),
                busy: false,
                skip: skip.to_string(),
            };
        }
    }
    BarView {
        text: String::new(),
        busy: false,
        skip: skip.to_string(),
    }
}

/// 页面渲染时顺手预热版本缓存：缓存过期才在后台请求，不阻塞首屏。
/// 检查结果供下一次刷新使用。
pub fn warm(state: &AppState) {
    let stale = state
        .update
        .latest
        .lock()
        .unwrap()
        .1
        .map(|at| at.elapsed() >= LATEST_TTL)
        .unwrap_or(true);
    if !stale || state.update.checking.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let _ = check(&state).await;
        state.update.checking.store(false, Ordering::SeqCst);
    });
}

/// 只读当前/最新版本缓存；没有完整版本号时返回 None。
pub fn cached(state: &AppState) -> Option<(String, String, bool)> {
    let current = state.update.current.lock().unwrap().0.clone();
    let latest = state.update.latest.lock().unwrap().0.clone();
    let (c, l) = (parse_semver(&current)?, parse_semver(&latest)?);
    Some((current, latest, cmp_semver(&l, &c).is_gt()))
}

/// 从任意文本里取第一个 x.y.z（Node 用 /(\d+)\.(\d+)\.(\d+)/）。
fn parse_semver(s: &str) -> Option<[u64; 3]> {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let mut parts = [0u64; 3];
        let mut j = i;
        let mut ok = true;
        for (k, part) in parts.iter_mut().enumerate() {
            if k > 0 {
                if j >= b.len() || b[j] != b'.' {
                    ok = false;
                    break;
                }
                j += 1;
            }
            let start = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if start == j {
                ok = false;
                break;
            }
            *part = s[start..j].parse().ok()?;
        }
        if ok {
            return Some(parts);
        }
        i += 1;
    }
    None
}

fn cmp_semver(a: &[u64; 3], b: &[u64; 3]) -> std::cmp::Ordering {
    a.cmp(b)
}

fn github_headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/vnd.github+json"),
    );
    h.insert(
        header::USER_AGENT,
        HeaderValue::from_static("opencode-session-manager"),
    );
    h
}

async fn run_cli(args: &[&str], timeout: Duration) -> (i32, String) {
    let mut cmd = tokio::process::Command::new("opencode");
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    match tokio::time::timeout(timeout, cmd.output()).await {
        Ok(Ok(out)) => {
            let mut text = String::from_utf8_lossy(&out.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            let code = if out.status.success() { 0 } else { 1 };
            (code, text.trim().to_string())
        }
        _ => (1, String::new()),
    }
}

async fn current_version() -> String {
    let (code, out) = run_cli(&["--version"], Duration::from_secs(8)).await;
    if code != 0 {
        return String::new();
    }
    parse_semver(&out)
        .map(|v| format!("{}.{}.{}", v[0], v[1], v[2]))
        .unwrap_or_default()
}

async fn latest_version(state: &AppState) -> Result<String, String> {
    {
        let guard = state.update.latest.lock().unwrap();
        if let Some(at) = guard.1 {
            if at.elapsed() < LATEST_TTL {
                return Ok(guard.0.clone());
            }
        }
    }
    let request = state.client.get(TAGS_URL).headers(github_headers());
    let response = match tokio::time::timeout(Duration::from_secs(10), request.send()).await {
        Ok(Ok(r)) => r,
        _ => return Err("GitHub 不可达".to_string()),
    };
    if !response.status().is_success() {
        return Err(format!("GitHub HTTP {}", response.status().as_u16()));
    }
    let tags: Value = match tokio::time::timeout(Duration::from_secs(10), response.json()).await {
        Ok(Ok(v)) => v,
        _ => return Err("GitHub 响应不是 JSON".to_string()),
    };
    let mut best: Option<[u64; 3]> = None;
    if let Some(list) = tags.as_array() {
        for t in list {
            if let Some(v) = t.get("name").and_then(|n| n.as_str()).and_then(parse_semver) {
                if best.map(|b| v > b).unwrap_or(true) {
                    best = Some(v);
                }
            }
        }
    }
    if let Some(b) = best {
        let text = format!("{}.{}.{}", b[0], b[1], b[2]);
        *state.update.latest.lock().unwrap() = (text.clone(), Some(Instant::now()));
        return Ok(text);
    }
    Err("tags 里没有合法版本".to_string())
}

fn no_store(resp: &mut Response<Body>) {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

pub async fn check_handler(state: &AppState) -> Response<Body> {
    let mut resp = check(state).await;
    no_store(&mut resp);
    resp
}

async fn check(state: &AppState) -> Response<Body> {
    let now = Instant::now();
    let stale = {
        let guard = state.update.current.lock().unwrap();
        guard.1.map(|at| at.elapsed() >= VERSION_TTL).unwrap_or(true)
    };
    if stale {
        let v = current_version().await;
        if !v.is_empty() {
            *state.update.current.lock().unwrap() = (v, Some(now));
        }
    }
    let current = state.update.current.lock().unwrap().0.clone();
    let latest = match latest_version(state).await {
        Ok(v) => v,
        Err(_) => {
            return util::json_response(
                StatusCode::OK,
                &serde_json::json!({ "ok": false, "current": current }),
            )
        }
    };
    let (Some(c), Some(l)) = (parse_semver(&current), parse_semver(&latest)) else {
        return util::json_response(
            StatusCode::OK,
            &serde_json::json!({ "ok": false, "current": current, "latest": latest }),
        );
    };
    util::json_response(
        StatusCode::OK,
        &serde_json::json!({
            "ok": true,
            "current": current,
            "latest": latest,
            "updateAvailable": cmp_semver(&l, &c).is_gt(),
        }),
    )
}

fn clip(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() > 400 {
        chars[chars.len() - 400..].iter().collect()
    } else {
        text.to_string()
    }
}

pub async fn update_handler(state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let mut resp = if req.method() != Method::POST {
        let mut r = util::json_response(
            StatusCode::METHOD_NOT_ALLOWED,
            &serde_json::json!({ "error": "只支持 POST" }),
        );
        r.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        r
    } else if !crate::web::same_origin(&headers) {
        util::json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "error": "同源校验失败" }),
        )
    } else if !crate::web::csrf_ok(&headers) {
        util::json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "error": "CSRF 令牌无效" }),
        )
    } else if state.update.in_flight.swap(true, Ordering::SeqCst) {
        util::json_response(
            StatusCode::CONFLICT,
            &serde_json::json!({ "error": "已有更新在进行中" }),
        )
    } else {
        let result = do_update(state).await;
        state.update.in_flight.store(false, Ordering::SeqCst);
        result
    };
    no_store(&mut resp);
    resp
}

struct UpdateResult {
    ok: bool,
    new_version: Option<String>,
    step: Option<&'static str>,
    error: Option<String>,
}

impl UpdateResult {
    fn fail(step: &'static str, message: impl Into<String>) -> UpdateResult {
        UpdateResult {
            ok: false,
            new_version: None,
            step: Some(step),
            error: Some(message.into()),
        }
    }

    fn json(&self) -> serde_json::Value {
        match (&self.new_version, &self.error) {
            (Some(version), _) => serde_json::json!({ "ok": true, "newVersion": version }),
            (None, Some(error)) => serde_json::json!({
                "ok": false,
                "step": self.step.unwrap_or("update"),
                "error": error,
            }),
            (None, None) => serde_json::json!({ "ok": false, "step": "update", "error": "更新失败" }),
        }
    }
}

async fn perform_update(state: &AppState) -> UpdateResult {
    // ① CLI 自己识别安装方式，换上新版
    let (code, out) = run_cli(&["update"], Duration::from_secs(5 * 60)).await;
    if code != 0 {
        let msg = clip(&out);
        return UpdateResult::fail(
            "update",
            if msg.is_empty() {
                "opencode update 失败".to_string()
            } else {
                msg
            },
        );
    }
    // ② 重启后台服务让新二进制生效
    let (code, out) = run_cli(&["service", "restart"], Duration::from_secs(30)).await;
    if code != 0 {
        let msg = clip(&out);
        return UpdateResult::fail(
            "restart",
            if msg.is_empty() {
                "service restart 失败".to_string()
            } else {
                msg
            },
        );
    }
    // ③ 等服务恢复：版本号 + 服务地址都要拿得回来
    let start = Instant::now();
    let mut new_version = String::new();
    while start.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_secs(2)).await;
        new_version = current_version().await;
        let snapshot = state.discovery.ensure(true).await;
        if !new_version.is_empty() && snapshot.base.is_some() {
            break;
        }
    }
    if new_version.is_empty() {
        return UpdateResult::fail("wait", "服务 30s 内未恢复，请手动 opencode service start");
    }
    state.discovery.ensure(true).await;
    *state.update.current.lock().unwrap() = (new_version.clone(), Some(Instant::now()));
    *state.update.latest.lock().unwrap() = (new_version.clone(), Some(Instant::now()));
    UpdateResult {
        ok: true,
        new_version: Some(new_version),
        step: None,
        error: None,
    }
}

fn record_outcome(state: &AppState, result: &UpdateResult) {
    let mut outcome = state.update.outcome.lock().unwrap();
    outcome.error = result.error.clone();
    outcome.new_version = result.new_version.clone();
}

async fn do_update(state: &AppState) -> Response<Body> {
    let result = perform_update(state).await;
    record_outcome(state, &result);
    let status = if result.ok {
        StatusCode::OK
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    util::json_response(status, &result.json())
}

/// 后台执行更新，立即返回。已有任务在跑时返回 false。
pub fn spawn_update(state: &AppState) -> bool {
    if state.update.in_flight.swap(true, Ordering::SeqCst) {
        return false;
    }
    {
        let mut outcome = state.update.outcome.lock().unwrap();
        outcome.error = None;
        outcome.new_version = None;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let result = perform_update(&state).await;
        record_outcome(&state, &result);
        state.update.in_flight.store(false, Ordering::SeqCst);
    });
    true
}

/// 顶栏更新条的「更新」按钮：后台执行，页面立刻回到原地址。
pub async fn form_handler(state: &AppState, req: Request<Body>) -> Response<Body> {
    if req.method() != Method::POST {
        let mut resp = util::text_response(StatusCode::METHOD_NOT_ALLOWED, "只支持 POST");
        resp.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return resp;
    }
    let headers = req.headers().clone();
    let body = match axum::body::to_bytes(req.into_body(), 16 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return util::text_response(StatusCode::BAD_REQUEST, "读取表单失败"),
    };
    if !crate::web::same_origin(&headers) {
        return util::text_response(StatusCode::FORBIDDEN, "同源校验失败");
    }
    let pairs = crate::web::forms::parse_urlencoded(&body);
    let token = crate::web::forms::field(&pairs, "csrf").unwrap_or("");
    let cookie = crate::web::forms::cookie(&headers, "ocs_csrf");
    if !crate::web::csrf::valid(cookie.as_deref(), token) {
        return util::text_response(StatusCode::FORBIDDEN, "CSRF 令牌无效");
    }
    let next = safe_next(crate::web::forms::field(&pairs, "next").unwrap_or(""));
    let started = spawn_update(state);
    let message = if started {
        "正在更新…（完成后刷新本页）"
    } else {
        "更新已在进行中"
    };
    redirect_with(&next, "ok", message)
}

/// 顶栏更新条的「稍后」：记住要跳过的版本，本次浏览器会话内不再显示。
pub async fn later_handler(state: &AppState, req: Request<Body>) -> Response<Body> {
    if req.method() != Method::POST {
        let mut resp = util::text_response(StatusCode::METHOD_NOT_ALLOWED, "只支持 POST");
        resp.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return resp;
    }
    let headers = req.headers().clone();
    let body = match axum::body::to_bytes(req.into_body(), 16 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return util::text_response(StatusCode::BAD_REQUEST, "读取表单失败"),
    };
    if !crate::web::same_origin(&headers) {
        return util::text_response(StatusCode::FORBIDDEN, "同源校验失败");
    }
    let pairs = crate::web::forms::parse_urlencoded(&body);
    let token = crate::web::forms::field(&pairs, "csrf").unwrap_or("");
    let cookie = crate::web::forms::cookie(&headers, "ocs_csrf");
    if !crate::web::csrf::valid(cookie.as_deref(), token) {
        return util::text_response(StatusCode::FORBIDDEN, "CSRF 令牌无效");
    }
    let version = cached(state)
        .map(|(_, latest, _)| latest)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "1".to_string());
    let next = safe_next(crate::web::forms::field(&pairs, "next").unwrap_or(""));
    let mut resp = redirect_with(&next, "", "");
    let cookie = format!(
        "ocs_update_skip={version}; Path=/; SameSite=Lax; Max-Age=604800"
    );
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        resp.headers_mut().append(header::SET_COOKIE, value);
    }
    resp
}

fn safe_next(next: &str) -> String {
    let next = next.trim();
    if next.starts_with('/')
        && !next.starts_with("//")
        && !next.chars().any(|c| c.is_control() || c == '\\')
    {
        next.to_string()
    } else {
        "/".to_string()
    }
}

fn redirect_with(path: &str, key: &str, message: &str) -> Response<Body> {
    let location = if message.is_empty() {
        path.to_string()
    } else {
        crate::web::page::query_url(path, &[(key, message)])
    };
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, location)
        .body(Body::empty())
        .unwrap_or_else(|_| util::text_response(StatusCode::INTERNAL_SERVER_ERROR, "响应构造失败"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_matches_node_regex() {
        assert_eq!(parse_semver("opencode v2.1.4"), Some([2, 1, 4]));
        assert_eq!(parse_semver("1.2.3.4"), Some([1, 2, 3]));
        assert_eq!(parse_semver("v10.0.11"), Some([10, 0, 11]));
        assert_eq!(parse_semver("no version"), None);
        assert_eq!(parse_semver("1.2"), None);
    }

    #[test]
    fn version_compare() {
        assert!(cmp_semver(&[2, 1, 5], &[2, 1, 4]).is_gt());
        assert!(cmp_semver(&[10, 0, 0], &[9, 9, 9]).is_gt());
        assert!(cmp_semver(&[1, 2, 3], &[1, 2, 3]).is_eq());
    }

    #[test]
    fn clip_keeps_tail() {
        let long: String = "x".repeat(500) + "TAIL";
        let out = clip(&long);
        assert_eq!(out.chars().count(), 400);
        assert!(out.ends_with("TAIL"));
        assert_eq!(clip("short"), "short");
    }
}
