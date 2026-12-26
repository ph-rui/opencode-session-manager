//! MCP 管理：读取状态、连接/断开、删除、以 JSON 配置新增或替换。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::web::client;
use crate::web::page::query_url;
use crate::web::render;
use crate::web::{csrf, forms, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 256 * 1024;
const CONFIG_MAX: usize = 128 * 1024;
const NAME_MAX: usize = 100;

#[derive(Template)]
#[template(path = "mcps.html")]
pub struct McpsPage {
    pub csrf: String,
    pub rows: Vec<Row>,
    pub error: String,
    pub flash_ok: String,
    pub flash_err: String,
}

pub struct Row {
    pub name: String,
    pub title: String,
    pub status: String,
    pub error: String,
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    if req.method() == axum::http::Method::POST {
        return submit(state, req).await;
    }
    page(state, req).await
}

async fn page(state: &AppState, req: Request<Body>) -> Response<Body> {
    let query = req.uri().query().unwrap_or("").to_string();
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    let (rows, error) = match client::get_json(state, "/api/mcp", &[]).await {
        Ok(value) => (rows_from(&value), String::new()),
        Err(e) => (Vec::new(), e.to_string()),
    };
    let token = crate::web::csrf_token(req.headers());
    let page = McpsPage {
        csrf: token.value.clone(),
        rows,
        error,
        flash_ok,
        flash_err,
    };
    match page.render() {
        Ok(html) => {
            let cookies = if token.set_cookie {
                vec![crate::web::csrf_cookie(&token.value)]
            } else {
                Vec::new()
            };
            render::page_with_cookies(StatusCode::OK, html, &cookies)
        }
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/mcps"),
        ),
    }
}

async fn submit(state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let (_, body) = req.into_parts();
    let body = match to_bytes(body, BODY_LIMIT).await {
        Ok(body) => body,
        Err(_) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "表单内容超过 256 KB。",
                Some("/mcps"),
            )
        }
    };
    let pairs = forms::parse_urlencoded(&body);
    let token = forms::field(&pairs, "csrf").unwrap_or("");
    let cookie = forms::cookie(&headers, "ocs_csrf");
    if !same_origin(&headers) || !csrf::valid(cookie.as_deref(), token) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some("/mcps"),
        );
    }
    let action = forms::field(&pairs, "action").unwrap_or("");
    let name = forms::field(&pairs, "name").unwrap_or("").trim();
    if action != "put" && !valid_name(name) {
        return redirect("/mcps", None, Some("服务名不合法"));
    }
    let result = match action {
        "connect" => call(state, &format!("/api/experimental/mcp/{name}/connect")).await,
        "disconnect" => call(state, &format!("/api/experimental/mcp/{name}/disconnect")).await,
        "delete" => {
            client::send_json(
                state,
                reqwest::Method::DELETE,
                &format!("/api/experimental/mcp/{name}"),
                None,
            )
            .await
            .map(|_| "已删除 MCP 服务".to_string())
            .map_err(|e| format!("删除失败：{e}"))
        }
        "put" => put(state, &pairs).await,
        _ => Err("未知操作".to_string()),
    };
    match result {
        Ok(message) => redirect("/mcps", Some(&message), None),
        Err(message) => redirect("/mcps", None, Some(&message)),
    }
}

async fn call(state: &AppState, path: &str) -> Result<String, String> {
    let message = if path.ends_with("/connect") {
        "已请求连接"
    } else {
        "已请求断开"
    };
    client::send_json(state, reqwest::Method::POST, path, None)
        .await
        .map(|_| message.to_string())
        .map_err(|e| format!("操作失败：{e}"))
}

async fn put(state: &AppState, pairs: &[(String, String)]) -> Result<String, String> {
    let name = forms::field(pairs, "name").unwrap_or("").trim();
    if !valid_name(name) {
        return Err("服务名只能包含字母、数字、点、连字符与下划线".to_string());
    }
    let raw = forms::field(pairs, "config").unwrap_or("");
    if raw.chars().count() > CONFIG_MAX {
        return Err("配置超过 128 KB".to_string());
    }
    let config: Value =
        serde_json::from_str(raw).map_err(|e| format!("配置不是合法 JSON：{e}"))?;
    if !config.is_object() {
        return Err("配置必须是 JSON 对象".to_string());
    }
    client::send_json(
        state,
        reqwest::Method::PUT,
        &format!("/api/experimental/mcp/{name}"),
        Some(json!({ "config": config })),
    )
    .await
    .map_err(|e| format!("保存失败：{e}"))?;
    Ok(format!("已保存 MCP 服务 {name}"))
}

pub fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value.chars().count() <= NAME_MAX
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' || c == ':')
}

fn rows_from(value: &Value) -> Vec<Row> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let status = item
                .get("status")
                .and_then(|v| v.get("status"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            Some(Row {
                title: item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                error: item
                    .get("status")
                    .and_then(|v| v.get("error"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                name,
                status,
            })
        })
        .collect()
}

fn redirect(path: &str, ok: Option<&str>, err: Option<&str>) -> Response<Body> {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(message) = ok {
        params.push(("ok", message));
    }
    if let Some(message) = err {
        params.push(("err", message));
    }
    let location = if params.is_empty() {
        path.to_string()
    } else {
        query_url(path, &params)
    };
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, location)
        .body(Body::empty())
        .unwrap_or_else(|_| {
            render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "响应构造失败",
                "",
                None,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_mcp_names() {
        for value in ["playwright", "a.b", "a_b-c", "ns:server"] {
            assert!(valid_name(value), "{value}");
        }
        for value in ["", ".", "..", "a b", "a/b", "a;b", "a\nb"] {
            assert!(!valid_name(value), "{value:?}");
        }
    }

    #[test]
    fn reads_status_rows() {
        let value = json!({ "data": [
            { "name": "a", "status": { "status": "connected" }, "title": "A" },
            { "name": "b", "status": { "status": "failed", "error": "boom" } }
        ] });
        let rows = rows_from(&value);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].status, "connected");
        assert_eq!(rows[1].error, "boom");
    }
}
