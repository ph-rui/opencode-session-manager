//! 会话动作：中断、压缩、撤销/重做、改名、移动、归档、删除、分叉。
//!
//! 全部走表单 POST，先校验同源与 CSRF，再以服务端身份调用上游。结果用 303 重定向
//! 回会话页（删除回列表），`ok` / `err` 查询参数由页面顶部提示。

use std::time::Duration;

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{header, HeaderMap, Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::web::client::{self, UpstreamError};
use crate::web::page::query_url;
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::web::tabs;
use crate::web::{csrf, forms, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 64 * 1024;
const FLASH_MAX: usize = 300;
const TITLE_MAX: usize = 200;
const DIR_MAX: usize = 4096;
/// 撤销要沿消息游标找最后一条用户消息；每页 100 条，最多检查 2000 条。
const UNDO_PAGE_LIMIT: usize = 100;
const UNDO_MAX_PAGES: usize = 20;
/// 分叉在上游会复制整段会话历史，大会话可能耗时数十秒到数分钟。
const FORK_TIMEOUT: Duration = Duration::from_secs(300);

const ACTIONS: &[&str] = &[
    "interrupt",
    "compact",
    "undo",
    "redo",
    "rename",
    "move",
    "archive",
    "unarchive",
    "fork",
    "model",
    "agent",
    "pin",
    "delete",
];

#[derive(Template)]
#[template(path = "confirm_delete.html")]
pub struct ConfirmDeletePage {
    pub id: String,
    pub title: String,
    pub csrf: String,
    /// 从列表行进入时，取消与返回都回列表；从会话页进入时回会话页。
    pub back_list: bool,
}

enum Done {
    /// 回到会话页。
    Stay(String),
    /// 回到列表页。
    List(String),
    /// 跳到另一个会话（分叉）。
    Session(String, String),
}

pub async fn handle(
    state: &AppState,
    session_id: &str,
    action: &str,
    req: Request<Body>,
) -> Response<Body> {
    if !valid_session_id(session_id) || !ACTIONS.contains(&action) {
        return render::error(
            StatusCode::NOT_FOUND,
            "页面不存在",
            "未知的会话动作。",
            Some("/"),
        );
    }
    let headers = req.headers().clone();
    let (_, body) = req.into_parts();
    let body = match to_bytes(body, BODY_LIMIT).await {
        Ok(body) => body,
        Err(_) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "表单内容超过 64 KB。",
                Some(&format!("/s/{session_id}")),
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
            Some(&format!("/s/{session_id}")),
        );
    }

    match run(state, session_id, action, &pairs).await {
        Ok(Done::Stay(message)) => redirect(&format!("/s/{session_id}"), Some(&message), None),
        // 真删掉的会话也要从标签栏摘掉，与 JS 版删除后 `removeTab` 一致。
        Ok(Done::List(message)) if action == "delete" => {
            drop_tab_redirect("/", &message, session_id, &headers)
        }
        Ok(Done::List(message)) => redirect("/", Some(&message), None),
        Ok(Done::Session(id, message)) => redirect(&format!("/s/{id}"), Some(&message), None),
        Err(message) => redirect(
            &format!("/s/{session_id}"),
            None,
            Some(&cap_chars(&message)),
        ),
    }
}

pub async fn confirm(
    state: &AppState,
    session_id: &str,
    query: &str,
    headers: &axum::http::HeaderMap,
) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found();
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let back_list = forms::field(&pairs, "back") == Some("list");
    let value = match client::get_json(state, &format!("/api/session/{session_id}"), &[]).await {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(),
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取会话失败",
                &e.to_string(),
                Some("/"),
            )
        }
    };
    let Some(info) = value.get("data").filter(|v| v.is_object()) else {
        return not_found();
    };
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|v| !v.trim().is_empty())
        .unwrap_or("(无标题)");
    let token = crate::web::csrf_token(headers);
    let page = ConfirmDeletePage {
        id: session_id.to_string(),
        title: title.to_string(),
        csrf: token.value.clone(),
        back_list,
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
            Some(&format!("/s/{session_id}")),
        ),
    }
}

async fn run(
    state: &AppState,
    id: &str,
    action: &str,
    pairs: &[(String, String)],
) -> Result<Done, String> {
    match action {
        "interrupt" => {
            post(state, &format!("/api/session/{id}/interrupt"), None)
                .await
                .map_err(|e| format!("中断失败：{e}"))?;
            Ok(Done::Stay("已请求中断".to_string()))
        }
        "compact" => match post(state, &format!("/api/session/{id}/compact"), Some(json!({}))).await
        {
            Ok(_) => Ok(Done::Stay("已请求压缩上下文".to_string())),
            Err(UpstreamError::Status(409, _)) => Err("会话正忙，暂不能压缩".to_string()),
            Err(e) => Err(format!("压缩失败：{e}")),
        },
        "undo" => {
            let message_id = last_user_message(state, id).await?;
            let body = json!({ "messageID": message_id, "files": true });
            match post(state, &format!("/api/session/{id}/revert/stage"), Some(body)).await {
                Ok(_) => Ok(Done::Stay("已撤销到最后一条用户消息".to_string())),
                Err(UpstreamError::Status(409, _)) => Err("会话正忙，暂不能撤销".to_string()),
                Err(e) => Err(format!("撤销失败：{e}")),
            }
        }
        "redo" => {
            let method = reqwest::Method::DELETE;
            match client::send_json(state, method, &format!("/api/session/{id}/revert"), None).await {
                Ok(_) => Ok(Done::Stay("已重做撤销的改动".to_string())),
                Err(UpstreamError::Status(409, _)) => Err("没有可重做的撤销".to_string()),
                Err(e) => Err(format!("重做失败：{e}")),
            }
        }
        "rename" => {
            let title = forms::field(pairs, "title").unwrap_or("").trim();
            if title.is_empty() {
                return Err("标题不能为空".to_string());
            }
            if title.chars().count() > TITLE_MAX {
                return Err(format!("标题不能超过 {TITLE_MAX} 个字符"));
            }
            patch(state, id, json!({ "title": title }))
                .await
                .map_err(|e| format!("改名失败：{e}"))?;
            Ok(Done::Stay("已改名".to_string()))
        }
        "move" => {
            let directory = forms::field(pairs, "directory").unwrap_or("").trim();
            if !directory.starts_with('/') {
                return Err("目标目录必须是绝对路径".to_string());
            }
            if directory.chars().count() > DIR_MAX {
                return Err("目标目录过长".to_string());
            }
            post(
                state,
                &format!("/api/session/{id}/move"),
                Some(json!({ "directory": directory })),
            )
            .await
            .map_err(|e| format!("移动失败：{e}"))?;
            Ok(Done::Stay("已移动会话".to_string()))
        }
        "archive" | "unarchive" => {
            let archived = action == "archive";
            // 两版归档字段不同：JS 只认 metadata.ocs.archived，Rust 与上游过滤认顶层
            // archived（落到 time.archived）。两边都写，才能互相看到。
            let value = client::get_json(state, &format!("/api/session/{id}"), &[])
                .await
                .map_err(|e| format!("归档失败：{e}"))?;
            let data = value
                .get("data")
                .filter(|v| v.is_object())
                .ok_or_else(|| "归档失败：上游没有返回会话".to_string())?;
            patch(state, id, archive_body(data, archived, crate::now_ms()))
                .await
                .map_err(|e| format!("归档失败：{e}"))?;
            let message = if archived {
                "已归档".to_string()
            } else {
                "已取消归档".to_string()
            };
            if forms::field(pairs, "back") == Some("list") {
                Ok(Done::List(message))
            } else {
                Ok(Done::Stay(message))
            }
        }
        "fork" => {
            let before = forms::field(pairs, "before").unwrap_or("").trim();
            let body = if before.is_empty() {
                json!({})
            } else if valid_message_id(before) {
                json!({ "before": before })
            } else {
                return Err("分叉位置不合法".to_string());
            };
            let value = client::send_json_with_timeout(
                state,
                reqwest::Method::POST,
                &format!("/api/session/{id}/fork"),
                Some(body),
                FORK_TIMEOUT,
            )
            .await
            .map_err(|e| format!("分叉失败：{e}"))?;
            let new_id = value
                .get("data")
                .and_then(|d| d.get("id"))
                .and_then(|v| v.as_str())
                .filter(|v| valid_session_id(v))
                .ok_or_else(|| "分叉失败：上游没有返回新会话 ID".to_string())?;
            Ok(Done::Session(
                new_id.to_string(),
                "已创建分叉会话".to_string(),
            ))
        }
        "model" => {
            let raw = forms::field(pairs, "model").unwrap_or("").trim();
            let Some((provider, model)) = raw.split_once('/') else {
                return Err("请选择模型".to_string());
            };
            if provider.is_empty() || model.is_empty() || raw.chars().count() > 300 {
                return Err("模型标识不合法".to_string());
            }
            let variant = forms::field(pairs, "variant").unwrap_or("").trim();
            if !variant.is_empty() && !valid_variant_id(variant) {
                return Err("推理档位不合法".to_string());
            }
            let mut body = json!({ "model": { "providerID": provider, "id": model } });
            if !variant.is_empty() && variant != "default" {
                body["model"]["variant"] = json!(variant);
            }
            post(state, &format!("/api/session/{id}/model"), Some(body))
                .await
                .map_err(|e| format!("切换模型失败：{e}"))?;
            let tail = if variant.is_empty() || variant == "default" {
                String::new()
            } else {
                format!(" · {variant}")
            };
            Ok(Done::Stay(format!("已切换到 {raw}{tail}")))
        }
        "agent" => {
            let agent = forms::field(pairs, "agent").unwrap_or("").trim();
            if !valid_agent_id(agent) {
                return Err("智能体标识不合法".to_string());
            }
            post(
                state,
                &format!("/api/session/{id}/agent"),
                Some(json!({ "agent": agent })),
            )
            .await
            .map_err(|e| format!("切换智能体失败：{e}"))?;
            Ok(Done::Stay(format!("已切换到智能体 {agent}")))
        }
        "pin" => {
            let value = client::get_json(state, &format!("/api/session/{id}"), &[])
                .await
                .map_err(|e| format!("读取会话失败：{e}"))?;
            let data = value
                .get("data")
                .filter(|v| v.is_object())
                .ok_or_else(|| "读取会话失败：上游没有返回会话".to_string())?;
            let mut metadata = data
                .get("metadata")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let current = metadata
                .get("sessionManager")
                .and_then(|v| v.get("pinned"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let pinned = !current;
            let entry = metadata
                .entry("sessionManager".to_string())
                .or_insert_with(|| json!({}));
            if !entry.is_object() {
                *entry = json!({});
            }
            entry["pinned"] = json!(pinned);
            patch(state, id, json!({ "metadata": metadata }))
                .await
                .map_err(|e| format!("置顶失败：{e}"))?;
            let message = if pinned { "已置顶" } else { "已取消置顶" };
            if forms::field(pairs, "back") == Some("list") {
                Ok(Done::List(message.to_string()))
            } else {
                Ok(Done::Stay(message.to_string()))
            }
        }
        "delete" => {
            let method = reqwest::Method::DELETE;
            client::send_json(state, method, &format!("/api/session/{id}"), None)
                .await
                .map_err(|e| format!("删除失败：{e}"))?;
            Ok(Done::List("已删除会话".to_string()))
        }
        _ => Err("未知的会话动作".to_string()),
    }
}

async fn post(state: &AppState, path: &str, body: Option<Value>) -> Result<Value, UpstreamError> {
    client::send_json(state, reqwest::Method::POST, path, body).await
}

async fn patch(state: &AppState, id: &str, body: Value) -> Result<Value, UpstreamError> {
    client::send_json(
        state,
        reqwest::Method::PATCH,
        &format!("/api/session/{id}"),
        Some(body),
    )
    .await
}

/// 归档 PATCH 的请求体。归档状态以 `metadata.ocs.archived` 为准，与 JS 版一致；
/// 不再写顶层 `archived`，否则在 JS 版取消归档后，上游仍会按 `time.archived`
/// 把会话从默认列表滤掉。取消归档时顺带写 `archived: false`，清掉旧版本或 TUI
/// 留下的顶层标记。metadata 是整体替换，先读再改。
fn archive_body(data: &Value, archived: bool, now: u64) -> Value {
    let mut metadata = data
        .get("metadata")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let mut ocs = metadata
        .get("ocs")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    if archived {
        ocs.insert("archived".to_string(), json!(now));
    } else {
        ocs.remove("archived");
    }
    if ocs.is_empty() {
        metadata.remove("ocs");
    } else {
        metadata.insert("ocs".to_string(), Value::Object(ocs));
    }
    if archived {
        json!({ "metadata": metadata })
    } else {
        json!({ "archived": false, "metadata": metadata })
    }
}

fn newest_user_message(list: &[Value]) -> Option<&str> {
    let mut best: Option<(u64, &str)> = None;
    for message in list {
        if message.get("type").and_then(|v| v.as_str()) != Some("user") {
            continue;
        }
        let Some(message_id) = message.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let created = message
            .get("time")
            .and_then(|t| t.get("created"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if best.map(|(at, _)| created >= at).unwrap_or(true) {
            best = Some((created, message_id));
        }
    }
    best.map(|(_, id)| id)
}

async fn last_user_message(state: &AppState, id: &str) -> Result<String, String> {
    let path = format!("/api/session/{id}/message");
    let limit_text = UNDO_PAGE_LIMIT.to_string();
    let mut cursor: Option<String> = None;
    for page in 0..UNDO_MAX_PAGES {
        let mut params: Vec<(&str, &str)> = vec![("limit", limit_text.as_str())];
        match cursor.as_deref() {
            // 带 cursor 时不能再带 order（服务端会 400）。
            Some(value) => params.push(("cursor", value)),
            None => params.push(("order", "desc")),
        }
        let value = client::get_json(state, &path, &params)
            .await
            .map_err(|e| format!("读取消息失败：{e}"))?;
        let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
            return Err("没有可撤销的用户消息".to_string());
        };
        if let Some(message_id) = newest_user_message(list) {
            return Ok(message_id.to_string());
        }
        let next = value
            .get("cursor")
            .and_then(|c| c.get("next"))
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string());
        let Some(next) = next else {
            return Err("没有可撤销的用户消息".to_string());
        };
        if page + 1 == UNDO_MAX_PAGES {
            return Err(format!(
                "未找到可撤销的用户消息（已检查最近 {} 条）",
                UNDO_PAGE_LIMIT * UNDO_MAX_PAGES
            ));
        }
        cursor = Some(next);
    }
    Err("没有可撤销的用户消息".to_string())
}

pub(crate) fn valid_agent_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_variant_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// 分叉点用上游的消息 ID（`msg_` 前缀）。只挡明显不合法的值。
fn valid_message_id(value: &str) -> bool {
    value.len() > 4
        && value.starts_with("msg_")
        && value.chars().count() <= 120
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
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

/// 删除成功后的 303：地址带 `drop=<会话ID>`，并把该 id 从 `ocs_tabs` 里摘掉。
///
/// cookie 在这里改，无脚本的首帧标签栏就是干净的；有脚本时列表页还会按 `drop`
/// 清一遍 localStorage —— 只改 cookie 的话，客户端下一次 `save_tabs` 会把残留的
/// 标签又写回来。这条通道与「导航到已不存在的会话」的 `dead` 分开，是因为提示语
/// 不同：`dead` 要说明标签为什么没了，删除的提示由 `ok` 承担。
fn drop_tab_redirect(path: &str, message: &str, id: &str, headers: &HeaderMap) -> Response<Body> {
    let location = query_url(path, &[("ok", message), ("drop", id)]);
    let mut builder = Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(LOCATION, location)
        .header(header::CACHE_CONTROL, "no-store");
    let mut tabs = tabs::from_headers(headers);
    if tabs.iter().any(|tab| tab.id == id) {
        tabs.retain(|tab| tab.id != id);
        builder = builder.header(header::SET_COOKIE, tabs::cookie_line(&tabs));
    }
    builder.body(Body::empty()).unwrap_or_else(|_| {
        render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "响应构造失败",
            "",
            None,
        )
    })
}

fn cap_chars(text: &str) -> String {
    let mut out: String = text.chars().take(FLASH_MAX).collect();
    if text.chars().count() > FLASH_MAX {
        out.push('…');
    }
    out
}

fn not_found() -> Response<Body> {
    render::error(
        StatusCode::NOT_FOUND,
        "会话不存在",
        "会话 ID 不合法或上游没有这个会话。",
        Some("/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_long_flash_messages() {
        let text = "x".repeat(FLASH_MAX + 10);
        let capped = cap_chars(&text);
        assert_eq!(capped.chars().count(), FLASH_MAX + 1);
        assert!(capped.ends_with('…'));
        assert_eq!(cap_chars("short"), "short");
    }

    #[test]
    fn action_list_covers_routes() {
        for action in [
            "interrupt", "compact", "undo", "redo", "rename", "move", "archive", "unarchive", "fork",
            "model", "agent", "pin", "delete",
        ] {
            assert!(ACTIONS.contains(&action), "{action}");
        }
        assert!(!ACTIONS.contains(&"drop"));
    }

    #[test]
    fn archive_body_prefers_metadata() {
        let data = json!({"metadata": {"keep": "x", "ocs": {"archived": 1, "note": "n"}}});
        let body = archive_body(&data, true, 99);
        // 归档只写 metadata，避免上游按 time.archived 过滤，挡住 JS 版的取消归档。
        assert!(body.get("archived").is_none());
        assert_eq!(body["metadata"]["keep"], "x");
        assert_eq!(body["metadata"]["ocs"]["archived"], 99);
        assert_eq!(body["metadata"]["ocs"]["note"], "n");

        let body = archive_body(&data, false, 99);
        assert_eq!(body["archived"], false);
        assert_eq!(body["metadata"]["keep"], "x");
        assert_eq!(body["metadata"]["ocs"], json!({"note": "n"}));

        let body = archive_body(&json!({}), false, 99);
        assert_eq!(body["archived"], false);
        assert_eq!(body["metadata"], json!({}));
    }

    #[test]
    fn validates_message_ids() {
        for value in ["msg_abc", "msg_a-b_c", "msg_0123456789"] {
            assert!(valid_message_id(value), "{value}");
        }
        for value in ["", "msg_", "ses_abc", "msg_a b", "msg_a/b", "msg_a\nb"] {
            assert!(!valid_message_id(value), "{value:?}");
        }
    }

    #[test]
    fn picks_newest_user_message() {
        let list = vec![
            json!({"id": "msg_u1", "type": "user", "time": {"created": 10}}),
            json!({"id": "msg_a", "type": "assistant", "time": {"created": 20}}),
            json!({"id": "msg_u2", "type": "user", "time": {"created": 15}}),
        ];
        assert_eq!(newest_user_message(&list), Some("msg_u2"));
        assert_eq!(
            newest_user_message(&[json!({"id": "msg_a", "type": "assistant"})]),
            None
        );
    }

    #[test]
    fn validates_agent_ids() {
        for value in ["build", "plan", "a-b_c", "x1"] {
            assert!(valid_agent_id(value), "{value}");
        }
        for value in ["", "a b", "a/b", "a;b", "a\nb"] {
            assert!(!valid_agent_id(value), "{value:?}");
        }
    }
}
