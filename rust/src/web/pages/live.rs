//! 会话页轮询：状态、进度条与消息列表的增量刷新。
//!
//! 页面首屏由服务端渲染；脚本就位后每 2.5 秒请求一次 `/s/{id}/live`。
//! 请求带上页面渲染时的指纹，指纹没变就返回 204，不重绘消息。
//! 指纹由会话更新时间、运行状态和最新一条消息组成；会话运行中内容变化时
//! 更新时间与最新消息都会变。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use askama::Template;
use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use axum::http::{Response, StatusCode};
use serde_json::{json, Value};

use crate::config;
use crate::web::client;
use crate::web::diff;
use crate::web::inbox;
use crate::web::messages::{
    last_is_retry, messages_with_hidden, MessageView, ModelInfo, RenderCtx,
};
use crate::web::pages::session::model_infos;
use crate::web::render;
use crate::web::sessions::{rel_time, valid_session_id};
use crate::web::forms;
use crate::AppState;

const DEFAULT_MESSAGES: usize = 50;
const MAX_MESSAGES: usize = 100;

#[derive(Template)]
#[template(path = "messages.html")]
struct MessagesFrag {
    messages: Vec<MessageView>,
}

pub struct State {
    pub text: String,
    pub class: &'static str,
    pub running: bool,
    pub retrying: bool,
}

/// 与页面首屏相同的运行状态判断，供轮询复用。
pub fn state_of(active: Option<&str>, messages: &Value) -> State {
    let compaction_running = messages
        .get("data")
        .and_then(|v| v.as_array())
        .and_then(|list| list.first())
        .map(|m| {
            m.get("type").and_then(|v| v.as_str()) == Some("compaction")
                && m.get("status").and_then(|v| v.as_str()) == Some("running")
        })
        .unwrap_or(false);
    let running = active.is_some() || compaction_running;
    let retrying =
        active == Some("retry") || (active.is_none() && last_is_retry(messages));
    let (text, class) = if retrying {
        ("◌ 重试中".to_string(), "retry")
    } else if running {
        ("● 运行中".to_string(), "running")
    } else {
        ("空闲".to_string(), "")
    };
    State {
        text,
        class,
        running,
        retrying,
    }
}

/// 页面首屏与轮询共用的指纹：会话更新时间、运行状态、最新一条消息。
pub fn fingerprint(updated: Option<u64>, active: Option<&str>, newest: Option<&Value>) -> String {
    let mut hasher = DefaultHasher::new();
    if let Some(value) = newest {
        if let Ok(text) = serde_json::to_string(value) {
            text.hash(&mut hasher);
        }
    }
    format!(
        "{}:{}:{:016x}",
        updated.unwrap_or(0),
        active.unwrap_or(""),
        hasher.finish()
    )
}

pub async fn handle(state: &AppState, id: &str, query: &str) -> Response<Body> {
    if !valid_session_id(id) {
        return no_content();
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let since = forms::field(&pairs, "since").unwrap_or("");
    // 待发送队列单独一个指纹：队列变化（排队/插话/取消）不一定会改会话更新时间，
    // 只靠消息指纹会让 `N queued` 一直停在上一次渲染的样子。
    let since_ib = forms::field(&pairs, "ib").unwrap_or("");
    // 必须与首屏用同一个窗口：窗口不同会改变 legacy 判断与回合信息，整页 hashes 都对不上。
    let limit = forms::field(&pairs, "n")
        .and_then(|v| v.parse::<usize>().ok())
        .map(|v| v.clamp(10, MAX_MESSAGES))
        .unwrap_or(DEFAULT_MESSAGES);
    let thinking_open = forms::field(&pairs, "thinking") == Some("show");
    let view_mode = diff::mode_of(forms::field(&pairs, "diff"), None);
    // 与首屏同一个探索并组偏好；页面按 data-explore 带上，缺省折叠。
    let explore_group = forms::field(&pairs, "ex") != Some("0");
    // 页面把现有消息的 id.hash 一起带上来，只回传变了的条目；
    // 整段 HTML 每 2.5 秒解析一次会让运行中的页面掉帧。
    let mut seen: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for pair in forms::field(&pairs, "hashes").unwrap_or("").split(',') {
        if let Some((id, hash)) = pair.split_once('.') {
            seen.insert(id, hash);
        }
    }

    let info = match client::get_json(state, &format!("/api/session/{id}"), &[]).await {
        Ok(value) => value,
        // 上游暂时不可用时不打扰页面；下一轮再试。
        Err(_) => return no_content(),
    };
    let Some(info) = info.get("data").filter(|v| v.is_object()) else {
        return no_content();
    };
    let directory = info
        .get("directory")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let updated = info
        .get("time")
        .and_then(|t| t.get("updated"))
        .and_then(|v| v.as_u64());

    let loc: [(&str, &str); 1] = [("location[directory]", directory.as_str())];
    let one: [(&str, &str); 1] = [("limit", "1")];
    let messages_path = format!("/api/session/{id}/message");
    let inbox_path = format!("/api/session/{id}/inbox");
    let (active_value, latest_value, inbox_value) = tokio::join!(
        client::get_json(state, "/api/session/active", &[]),
        client::get_json(state, &messages_path, &one),
        client::get_json(state, &inbox_path, &[]),
    );
    // `/api/session/active` 在没有运行中会话时返回 404，这是正常空表；
    // 其余失败以及消息、队列请求失败都不能当成空闲或空列表渲染，直接返回 204
    // 让页面保留上一轮状态，下一轮再对账。
    let active_value = match active_value {
        Ok(value) => Some(value),
        Err(client::UpstreamError::Status(404, _)) => None,
        Err(_) => return no_content(),
    };
    let active_type = active_value
        .as_ref()
        .and_then(|v| v.get("data"))
        .and_then(|d| d.get(id))
        .and_then(|e| e.get("type"))
        .and_then(|v| v.as_str());
    let Ok(latest) = latest_value else {
        return no_content();
    };
    let Ok(inbox_value) = inbox_value else {
        return no_content();
    };

    let current = state_of(active_type, &latest);
    let newest = latest
        .get("data")
        .and_then(|v| v.as_array())
        .and_then(|list| list.first());
    let fp = fingerprint(updated, active_type, newest);
    let inbox_items = inbox::items_from(&inbox_value);
    let inbox_hash = inbox::hash_of(&inbox_items);
    if fp == since && inbox_hash == since_ib {
        return no_content();
    }
    // 队列没变就不重传片段，避免每 2.5 秒重建一次展开中的 details。
    let inbox_html = if inbox_hash == since_ib {
        String::new()
    } else {
        match inbox::view(inbox_items).render() {
            Ok(html) => html,
            Err(_) => return no_content(),
        }
    };

    let limit_text = limit.to_string();
    let hundred: [(&str, &str); 1] = [("limit", limit_text.as_str())];
    let (messages_value, models_value) = tokio::join!(
        client::get_json(state, &messages_path, &hundred),
        client::get_json(state, "/api/model", &loc),
    );
    let Ok(messages) = messages_value else {
        return no_content();
    };

    let model_infos: Vec<ModelInfo> = model_infos(models_value.as_ref().ok());
    let home = config::home_dir().display().to_string();
    let now = crate::now_ms();
    let ctx = RenderCtx {
        directory: &directory,
        home: &home,
        models: &model_infos,
        now_ms: now,
        mode: view_mode,
        thinking_open,
        explore_group,
    };
    // 贴底裁剪后，WASM 用这个游标更新「加载更旧消息」链接，被裁掉的早期消息仍可翻回。
    let older_cursor = messages
        .get("cursor")
        .and_then(|c| c.get("next"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let (views, dropped) = messages_with_hidden(&messages, &ctx);
    let changed: Vec<MessageView> = views
        .into_iter()
        .filter(|view| seen.get(view.id.as_str()) != Some(&view.hash.as_str()))
        .collect();
    let html = if changed.is_empty() {
        String::new()
    } else {
        match (MessagesFrag { messages: changed }).render() {
            Ok(html) => html,
            Err(_) => return no_content(),
        }
    };

    let body = json!({
        "fp": fp,
        "state_text": current.text,
        "state_class": current.class,
        "running": current.running,
        "retrying": current.retrying,
        "updated": rel_time(now, updated.unwrap_or(0)),
        "drop": dropped,
        "html": html,
        "cursor": older_cursor,
        "ib": inbox_hash,
        "inbox": inbox_html,
    })
    .to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/json; charset=utf-8")
        .header(CACHE_CONTROL, "no-store")
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(body))
        .unwrap_or_else(|_| no_content())
}

fn no_content() -> Response<Body> {
    Response::builder()
        .status(StatusCode::NO_CONTENT)
        .header(CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| render::error(StatusCode::INTERNAL_SERVER_ERROR, "轮询失败", "", None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, text: &str) -> Value {
        json!({ "id": id, "type": "assistant", "content": [{ "type": "text", "text": text }] })
    }

    #[test]
    fn fingerprint_changes_with_newest_message() {
        let a = fingerprint(Some(10), Some("busy"), Some(&msg("m1", "a")));
        let b = fingerprint(Some(10), Some("busy"), Some(&msg("m1", "b")));
        assert_ne!(a, b);
        assert_eq!(
            a,
            fingerprint(Some(10), Some("busy"), Some(&msg("m1", "a")))
        );
    }

    #[test]
    fn state_prefers_retry_then_running() {
        let empty = json!({ "data": [] });
        assert_eq!(state_of(Some("retry"), &empty).text, "◌ 重试中");
        assert_eq!(state_of(Some("busy"), &empty).text, "● 运行中");
        assert_eq!(state_of(None, &empty).text, "空闲");
        assert!(state_of(Some("busy"), &empty).running);
    }

    #[test]
    fn state_sees_running_compaction() {
        let messages = json!({
            "data": [{ "type": "compaction", "status": "running" }]
        });
        let state = state_of(None, &messages);
        assert!(state.running);
        assert_eq!(state.text, "● 运行中");
    }
}
