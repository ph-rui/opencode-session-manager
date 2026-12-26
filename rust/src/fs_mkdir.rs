//! 目录选择器的「新建文件夹」(§8.106)：POST /__fs/mkdir。
//!
//! 上游 fs 组只有 list / read / find / write，没有 mkdir，所以面板补一个本地端点。
//! 只建一层（父目录必须已存在），path 必须是绝对路径；已存在给 409。

use std::path::PathBuf;

use axum::body::Body;
use axum::http::{header, HeaderValue, Method, Request, Response, StatusCode};

use crate::util;

const BODY_MAX: usize = 64 * 1024;

pub async fn handle(req: Request<Body>) -> Response<Body> {
    let is_post = req.method() == Method::POST;
    let mut resp = match is_post {
        true => mkdir(req).await,
        false => {
            let mut r = util::json_response(
                StatusCode::METHOD_NOT_ALLOWED,
                &serde_json::json!({ "ok": false, "error": "只支持 POST" }),
            );
            r.headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("POST"));
            r
        }
    };
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

async fn mkdir(req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    if !crate::web::same_origin(&headers) {
        return util::json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "ok": false, "error": "同源校验失败" }),
        );
    }
    if !crate::web::csrf_ok(&headers) {
        return util::json_response(
            StatusCode::FORBIDDEN,
            &serde_json::json!({ "ok": false, "error": "CSRF 令牌无效" }),
        );
    }
    let body = match axum::body::to_bytes(req.into_body(), BODY_MAX + 1).await {
        Ok(b) => b,
        Err(_) => {
            return util::json_response(
                StatusCode::BAD_REQUEST,
                &serde_json::json!({ "ok": false, "error": "没读完请求体" }),
            )
        }
    };
    let json: serde_json::Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => {
            return util::json_response(
                StatusCode::BAD_REQUEST,
                &serde_json::json!({ "ok": false, "error": "请求体不是合法 JSON" }),
            )
        }
    };
    let path = json.get("path").and_then(|p| p.as_str()).unwrap_or("");
    if path.is_empty() || !path.starts_with('/') {
        return util::json_response(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({ "ok": false, "error": "path 需要是绝对路径" }),
        );
    }
    if path.contains('\0') {
        return util::json_response(
            StatusCode::BAD_REQUEST,
            &serde_json::json!({ "ok": false, "error": "path 含非法字符" }),
        );
    }
    // 收掉 ./ ../ 与重复斜杠；非递归 create_dir 把「父目录不存在」留成 404。
    let target: PathBuf = match std::path::absolute(path) {
        Ok(p) => p,
        Err(e) => {
            return util::json_response(
                StatusCode::BAD_REQUEST,
                &serde_json::json!({ "ok": false, "error": format!("path 不合法:{e}") }),
            )
        }
    };
    match std::fs::create_dir(&target) {
        Ok(()) => util::json_response(
            StatusCode::OK,
            &serde_json::json!({ "ok": true, "path": target.display().to_string() }),
        ),
        Err(e) => {
            let (status, msg) = match e.kind() {
                std::io::ErrorKind::AlreadyExists => {
                    (StatusCode::CONFLICT, "同名目录或文件已存在".to_string())
                }
                std::io::ErrorKind::PermissionDenied => {
                    (StatusCode::FORBIDDEN, "没有权限在这里新建目录".to_string())
                }
                std::io::ErrorKind::NotFound => {
                    (StatusCode::NOT_FOUND, "上级目录不存在".to_string())
                }
                _ => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("新建目录失败:{e}"),
                ),
            };
            util::json_response(status, &serde_json::json!({ "ok": false, "error": msg }))
        }
    }
}
