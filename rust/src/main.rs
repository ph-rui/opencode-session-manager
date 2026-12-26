//! OpenCode 跨工程会话管理器 — Rust 实现（默认入口）。
//!
//! 与 Node 版（server.js）行为对齐、共用 public/ 与 OpenCode 服务；端口从 OCS_PORT
//! 读取，缺省 49450。
//!
//! 覆盖：静态托管、/api/* 透明代理、SSE 按行改写、Basic 鉴权、来源白名单、/__health、
//! 附件暂存目录，以及 /__config/diffs、/__fs/mkdir、/__update-check、/__update、
//! /__release-notes。

mod allow;
mod compress;
mod config;
mod config_diffs;
mod discover;
mod fs_mkdir;
mod health;
mod proxy;
mod release_notes;
mod sse;
mod static_files;
mod strip;
mod update;
mod util;
mod web;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, Response, StatusCode};
use axum::Router;

#[derive(Clone)]
pub struct AppState {
    pub discovery: Arc<discover::Discovery>,
    pub allow: Arc<allow::AllowList>,
    pub panel_auth: Option<String>,
    pub public_dir: PathBuf,
    pub upload_dir: PathBuf,
    pub static_cache: Arc<Mutex<HashMap<String, Arc<Vec<u8>>>>>,
    pub client: reqwest::Client,
    pub last_prune: Arc<Mutex<u64>>,
    pub update: Arc<update::UpdateState>,
    pub notes: Arc<release_notes::NotesCache>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn basic_authorized(headers: &HeaderMap, expected: &str) -> bool {
    use base64::Engine;
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return false;
    };
    let Ok(text) = value.to_str() else { return false };
    let Some(b64) = text.strip_prefix("Basic ") else {
        return false;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) else {
        return false;
    };
    let want = expected.as_bytes();
    if decoded.len() != want.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in decoded.iter().zip(want.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[axum::debug_handler]
async fn handle(State(state): State<AppState>, req: Request<Body>) -> Response<Body> {
    let peer = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip());
    if !state.allow.allowed(peer) {
        let from = peer
            .map(|p| p.to_string())
            .unwrap_or_else(|| "(未知)".to_string());
        eprintln!(
            "  拒绝来源地址: {}(白名单: {})",
            from,
            state.allow.status_text()
        );
        let text = format!(
            "来源地址不允许 / source address not allowed\n来源: {}\n白名单: {}",
            from,
            state.allow.status_text()
        );
        return util::text_response(StatusCode::FORBIDDEN, &text);
    }
    if let Some(expected) = &state.panel_auth {
        if !basic_authorized(req.headers(), expected) {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .header(
                    header::WWW_AUTHENTICATE,
                    "Basic realm=\"OpenCode Session Manager\", charset=\"UTF-8\"",
                )
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(Body::from("需要登录 / authentication required"))
                .expect("401");
        }
    }

    let path = req.uri().path().to_string();
    match path.as_str() {
        "/__health" => health_handler(&state).await,
        "/__config/diffs" => config_diffs::handle(&state, req).await,
        "/__update-check" => update::check_handler(&state).await,
        "/__update" => update::update_handler(&state, req).await,
        "/update" => update::form_handler(&state, req).await,
        "/update/later" => update::later_handler(&state, req).await,
        "/__fs/mkdir" => fs_mkdir::handle(req).await,
        "/__release-notes" => release_notes::handle(&state, req).await,
        "/" | "/ssr.css" | "/ocs_wasm.js" | "/ocs_wasm_bg.wasm" | "/prefs/thinking" | "/worktrees" | "/status" | "/skills" | "/commands"
            | "/settings" | "/settings/diff" | "/new" | "/new/import" | "/mcps" => web::serve(&state, req).await,
        _ if path.starts_with("/s/") => web::serve(&state, req).await,
        _ if path.starts_with("/api/") => proxy::handle(state.clone(), req).await,
        _ => {
            let method = req.method().clone();
            let raw_path = path.clone();
            let headers = req.headers().clone();
            static_files::serve_static(&state, method, raw_path, headers).await
        }
    }
}

async fn health_handler(state: &AppState) -> Response<Body> {
    let snapshot = state.discovery.ensure(true).await;
    ensure_upload_dir(&state.upload_dir);
    prune_uploads(state, false);

    let mut ok = false;
    let detail: Option<String>;
    if let (Some(base), Some(_)) = (&snapshot.base, &snapshot.password) {
        let url = format!("{base}/api/session?limit=1");
        let auth = discover::auth_header(&snapshot.password);
        let mut request = state.client.get(&url);
        if let Ok(v) = HeaderValue::from_str(&auth) {
            request = request.header(header::AUTHORIZATION, v);
        }
        let probe = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let r = request.send().await?;
            let status = r.status();
            // 健康检查只看状态码，但要把响应体读掉，避免占住上游连接。
            let _ = r.bytes().await;
            Ok::<StatusCode, reqwest::Error>(status)
        })
        .await;
        match probe {
            Ok(Ok(status)) => {
                ok = status.is_success();
                detail = Some(format!("HTTP {}", status.as_u16()));
            }
            Ok(Err(e)) => detail = Some(e.to_string()),
            Err(_) => detail = Some("请求超时".to_string()),
        }
    } else {
        detail = Some(
            snapshot
                .error
                .clone()
                .unwrap_or_else(|| "未发现服务或缺失密码".to_string()),
        );
    }
    let dv = health::read_diff_view(&config::cli_config_file());
    let body = serde_json::json!({
        "ok": ok,
        "base": snapshot.base,
        "version": config::PKG_VERSION,
        "hasPassword": snapshot.password.is_some(),
        "configDir": config::config_dir().display().to_string(),
        "uploadDir": state.upload_dir.display().to_string(),
        "home": config::home_dir().display().to_string(),
        "diffView": if dv.error.is_some() { serde_json::Value::Null } else { serde_json::json!(dv.view) },
        "diffMtime": dv.mtime,
        "detail": detail,
    });
    let mut resp = util::json_response(StatusCode::OK, &body);
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

fn ensure_upload_dir(dir: &PathBuf) {
    use std::os::unix::fs::DirBuilderExt;
    if let Err(e) = std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
    {
        eprintln!("上传目录不可用: {} {}", dir.display(), e);
    }
}

/// 顺手清理：超过 6 小时的上传文件清掉，最多每小时清一次；失败只记日志。
fn prune_uploads(state: &AppState, force: bool) {
    let now = now_ms();
    {
        let last = state.last_prune.lock().unwrap();
        if !force && now.saturating_sub(*last) < config::UPLOAD_PRUNE_EVERY_MS {
            return;
        }
    }
    *state.last_prune.lock().unwrap() = now;
    let Ok(entries) = std::fs::read_dir(&state.upload_dir) else {
        return;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let age = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| now.saturating_sub(d.as_millis() as u64))
            .unwrap_or(0);
        if age < config::UPLOAD_TTL_MS {
            continue;
        }
        if std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    if removed > 0 {
        println!("  清理上传附件: {removed} 个");
    }
}

async fn bind(host: &str, port: u16) -> tokio::net::TcpListener {
    match tokio::net::TcpListener::bind((host, port)).await {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && port != 0 => {
            eprintln!("端口 {port} 被占用,改用随机端口");
            tokio::net::TcpListener::bind((host, 0))
                .await
                .expect("绑定随机端口失败")
        }
        Err(e) => {
            eprintln!("监听 {host}:{port} 失败: {e}");
            std::process::exit(1);
        }
    }
}

#[tokio::main]
async fn main() {
    let host = config::env_or("OCS_HOST", "127.0.0.1");
    let port: u16 = config::env_or("OCS_PORT", "49450")
        .parse()
        .unwrap_or(49450);
    let panel_auth = match std::env::var("OCS_AUTH") {
        Ok(v) if !v.is_empty() => Some(v),
        _ => None,
    };
    let allow_spec = match std::env::var("OCS_ALLOW") {
        Ok(v) => v,
        Err(_) => config::DEFAULT_ALLOW.to_string(),
    };
    let allow = allow::AllowList::from_spec(&allow_spec);
    let public_dir = config::public_dir();
    let upload_dir = config::upload_dir();
    let service_file = config::service_file();

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .expect("构建 HTTP 客户端失败");

    let state = AppState {
        discovery: Arc::new(discover::Discovery::new(service_file.clone())),
        allow: Arc::new(allow),
        panel_auth,
        public_dir: public_dir.clone(),
        upload_dir: upload_dir.clone(),
        static_cache: Arc::new(Mutex::new(HashMap::new())),
        client,
        last_prune: Arc::new(Mutex::new(0)),
        update: Arc::new(update::UpdateState::default()),
        notes: Arc::new(release_notes::NotesCache::default()),
    };

    let snapshot = state.discovery.ensure(true).await;
    ensure_upload_dir(&state.upload_dir);
    prune_uploads(&state, true);

    let app = Router::new()
        .fallback(handle)
        .with_state(state.clone());
    let listener = bind(&host, port).await;
    let addr = listener.local_addr().expect("读取监听地址失败");

    println!();
    println!("  OpenCode 会话管理器已启动(Rust 版):");
    println!("    http://{host}:{}", addr.port());
    println!(
        "  服务发现: {}",
        snapshot.base.as_deref().unwrap_or("(未发现)")
    );
    println!(
        "  鉴权密码: {}",
        if snapshot.password.is_some() {
            "已加载"
        } else {
            "缺失(检查 service.json)"
        }
    );
    println!(
        "  面板访问: {}",
        if state.panel_auth.is_some() {
            "需要登录(Basic)"
        } else {
            "无密码"
        }
    );
    println!("  来源白名单: {}", state.allow.status_text());
    if state.allow.broken() {
        eprintln!("  ⚠ OCS_ALLOW 无法解析({}),已一律拒绝外部访问。", allow_spec);
    }
    println!("  附件暂存: {}", state.upload_dir.display());
    println!("  静态目录: {}", state.public_dir.display());
    println!();

    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
    .expect("服务运行失败");
}
