//! TUI diff 偏好共享的写侧(§8.60)：GET / PATCH /__config/diffs。
//!
//! 只动 cli.json 的 diffs.view，其它键、键顺序、文件权限都保留。写文件用同目录临时文件
//! + rename：TUI 的 watcher 永远读不到半截 JSON。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use axum::body::Body;
use axum::http::{header, HeaderValue, Method, Request, Response, StatusCode};
use serde_json::{Map, Value};

use crate::health;
use crate::util;
use crate::AppState;

const DIFF_VIEWS: [&str; 3] = ["auto", "split", "unified"];
const CONFIG_BODY_MAX: usize = 64 * 1024;

fn no_store(resp: &mut Response<Body>) {
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    let method = req.method().clone();
    let file = crate::config::cli_config_file();
    let mut resp = match method {
        Method::GET => get(&file),
        Method::PATCH => patch(&file, req).await,
        _ => {
            let mut r = util::json_response(
                StatusCode::METHOD_NOT_ALLOWED,
                &serde_json::json!({ "error": "只支持 GET / PATCH" }),
            );
            r.headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, PATCH"));
            r
        }
    };
    let _ = state;
    no_store(&mut resp);
    resp
}

fn mtime_ms(file: &Path) -> u64 {
    std::fs::metadata(file)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn get(file: &Path) -> Response<Body> {
    let dv = health::read_diff_view(file);
    if let Some(err) = dv.error {
        return util::json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            &serde_json::json!({ "view": Value::Null, "mtime": 0, "error": err }),
        );
    }
    util::json_response(
        StatusCode::OK,
        &serde_json::json!({ "view": dv.view, "mtime": dv.mtime }),
    )
}

async fn patch(file: &Path, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    if !crate::web::same_origin(&headers) {
        return util::json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "error": "同源校验失败" }),
        );
    }
    if !crate::web::csrf_ok(&headers) {
        return util::json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "error": "CSRF 令牌无效" }),
        );
    }
    let body = match axum::body::to_bytes(req.into_body(), CONFIG_BODY_MAX + 1).await {
        Ok(b) => b,
        Err(_) => {
            return util::json_response(
                StatusCode::PAYLOAD_TOO_LARGE,
                &serde_json::json!({ "error": "请求体太大" }),
            )
        }
    };
    if body.len() > CONFIG_BODY_MAX {
        return util::json_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            &serde_json::json!({ "error": "请求体太大" }),
        );
    }
    let Ok(json) = serde_json::from_slice::<Value>(&body) else {
        return util::json_response(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({ "error": "请求体不是合法 JSON" }),
        );
    };
    let keys: Vec<&String> = match json.as_object() {
        Some(obj) => obj.keys().collect(),
        None => Vec::new(),
    };
    let valid = keys.len() == 1
        && keys[0] == "view"
        && json
            .get("view")
            .and_then(|v| v.as_str())
            .map(|v| DIFF_VIEWS.contains(&v))
            .unwrap_or(false);
    if !valid {
        return util::json_response(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({ "error": "只收 {\"view\":\"auto|split|unified\"}" }),
        );
    }
    let view = json["view"].as_str().unwrap_or("auto").to_string();
    match write_diff_view(file, &view) {
        Ok(mtime) => util::json_response(
            StatusCode::OK,
            &serde_json::json!({ "view": view, "mtime": mtime }),
        ),
        Err((status, error)) => util::json_response(status, &serde_json::json!({ "error": error })),
    }
}

/// 读 cli.json → 改 diffs.view → 原子替换。返回新的 mtime（毫秒）。
pub(crate) fn write_diff_view(file: &Path, view: &str) -> Result<u64, (StatusCode, String)> {
    let mut mode: u32 = 0o600;
    let mut obj: Map<String, Value> = Map::new();
    match std::fs::read_to_string(file) {
        Ok(text) => {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(file) {
                mode = meta.permissions().mode() & 0o777;
            }
            match serde_json::from_str::<Value>(&text) {
                Ok(Value::Object(map)) => obj = map,
                _ => {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "cli.json 顶层不是对象".to_string(),
                    ))
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读不了 cli.json:{e}"),
            ))
        }
    }

    let diffs = obj
        .entry("diffs".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(diffs) = diffs.as_object_mut() else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            "cli.json 的 diffs 不是对象,未写入".to_string(),
        ));
    };
    diffs.insert("view".to_string(), Value::from(view));

    let mut text = serde_json::to_string_pretty(&Value::Object(obj))
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    text.push('\n');

    let dir: PathBuf = match file.parent() {
        Some(d) => d.to_path_buf(),
        None => {
            return Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                "cli.json 路径没有父目录".to_string(),
            ))
        }
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 cli.json 失败:{e}"),
        ));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(".cli.json.{}.{:x}.tmp", std::process::id(), stamp));
    let write_result = (|| -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(mode)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.flush()?;
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 cli.json 失败:{e}"),
        ));
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    }
    if let Err(e) = std::fs::rename(&tmp, file) {
        let _ = std::fs::remove_file(&tmp);
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("写 cli.json 失败:{e}"),
        ));
    }
    Ok(mtime_ms(file))
}
