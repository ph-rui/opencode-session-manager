//! 会话页：元信息 + 消息（分页） + 思考块/工具卡片。

use askama::Template;
use axum::body::Body;
use axum::http::{HeaderMap, Response, StatusCode};
use serde_json::{json, Value};

use crate::config;
use crate::health;
use crate::web::client::{self, UpstreamError};
use crate::web::messages::{messages_from, MessageView};
use crate::web::page::query_url;
use crate::web::render;
use crate::web::sessions::{rel_time, rows_from, valid_session_id};
use crate::web::{csrf_cookie, csrf_token, forms};
use crate::AppState;

const DEFAULT_MESSAGES: usize = 50;
const MAX_MESSAGES: usize = 100;

#[derive(Template)]
#[template(path = "session.html")]
pub struct SessionPage {
    pub id: String,
    pub title: String,
    pub directory: String,
    pub model: String,
    pub agent: String,
    pub status: &'static str,
    pub created: String,
    pub updated: String,
    pub messages: Vec<MessageView>,
    pub thinking_hide: bool,
    pub older_href: Option<String>,
    pub latest_href: String,
    pub has_cursor: bool,
    pub diff_split: bool,
    pub unified_href: String,
    pub split_href: String,
    pub archived: bool,
    pub running: bool,
    pub pinned: bool,
    pub csrf: String,
    pub flash_ok: String,
    pub flash_err: String,
    pub models: Vec<ModelOption>,
    pub agents: Vec<String>,
    pub skills: Vec<SkillOption>,
    pub model_key: String,
}

pub struct ModelOption {
    pub key: String,
    pub label: String,
}

pub struct SkillOption {
    pub id: String,
    pub name: String,
}

pub async fn handle(state: &AppState, id: &str, query: &str, headers: &HeaderMap) -> Response<Body> {
    if !valid_session_id(id) {
        return render::error(
            StatusCode::NOT_FOUND,
            "会话不存在",
            "会话 ID 不合法。",
            Some("/"),
        );
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let limit = forms::field(&pairs, "n")
        .and_then(|v| v.parse::<usize>().ok())
        .map(|v| v.clamp(10, MAX_MESSAGES))
        .unwrap_or(DEFAULT_MESSAGES);
    let cursor = forms::field(&pairs, "cursor")
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let thinking_param = forms::field(&pairs, "thinking").filter(|v| *v == "hide" || *v == "show");
    let thinking_hide = match thinking_param {
        Some("hide") => true,
        Some("show") => false,
        _ => forms::cookie(headers, "ocs_thinking").as_deref() == Some("hide"),
    };
    let diff_split = match forms::field(&pairs, "diff") {
        Some("split") => true,
        Some("unified") => false,
        _ => {
            health::read_diff_view(&config::cli_config_file())
                .view
                .as_deref()
                == Some("split")
        }
    };
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();

    let path = format!("/api/session/{id}");
    let info = match client::get_json(state, &path, &[]).await {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => {
            return render::error(
                StatusCode::NOT_FOUND,
                "会话不存在",
                &format!("上游没有 {id} 这个会话。"),
                Some("/"),
            )
        }
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取会话失败",
                &e.to_string(),
                Some("/"),
            )
        }
    };
    let Some(info) = info.get("data").filter(|v| v.is_object()) else {
        return render::error(
            StatusCode::BAD_GATEWAY,
            "读取会话失败",
            "上游返回的会话数据不完整。",
            Some("/"),
        );
    };
    let Some(row) = rows_from(&json!({ "data": [info] })).into_iter().next() else {
        return render::error(
            StatusCode::BAD_GATEWAY,
            "读取会话失败",
            "上游返回的会话缺少 ID。",
            Some("/"),
        );
    };

    let messages_path = format!("/api/session/{id}/message");
    let limit_text = limit.to_string();
    let mut message_query: Vec<(&str, &str)> = vec![("limit", &limit_text)];
    if let Some(cursor) = cursor {
        message_query.push(("cursor", cursor));
    }
    let (models_value, agents_value, skills_value) = tokio::join!(
        client::get_json(state, "/api/model", &[]),
        client::get_json(state, "/api/agent", &[]),
        client::get_json(state, "/api/skill", &[]),
    );
    let models = model_options(models_value.as_ref().ok());
    let agents = agent_options(agents_value.as_ref().ok());
    let skills = skill_options(skills_value.as_ref().ok());

    let messages = match client::get_json(state, &messages_path, &message_query).await {
        Ok(value) => value,
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取消息失败",
                &e.to_string(),
                Some(&format!("/s/{id}")),
            )
        }
    };

    let now = crate::now_ms();
    let mut views = messages_from(&messages, id, now);
    views.reverse();
    let older = messages
        .get("cursor")
        .and_then(|c| c.get("next"))
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string());
    let mut common: Vec<(&str, &str)> = Vec::new();
    if limit != DEFAULT_MESSAGES {
        common.push(("n", &limit_text));
    }
    if let Some(c) = cursor {
        common.push(("cursor", c));
    }
    if let Some(t) = thinking_param {
        common.push(("thinking", t));
    }
    let older_href = older.map(|next| {
        let mut params = common.clone();
        params.push(("cursor", &next));
        if diff_split {
            params.push(("diff", "split"));
        }
        query_url(&format!("/s/{id}"), &params)
    });
    let mut latest_params = common.clone();
    latest_params.retain(|(k, _)| *k != "cursor");
    if diff_split {
        latest_params.push(("diff", "split"));
    }
    let latest_href = if latest_params.is_empty() {
        format!("/s/{id}")
    } else {
        query_url(&format!("/s/{id}"), &latest_params)
    };
    let unified_href = if common.is_empty() {
        format!("/s/{id}")
    } else {
        query_url(&format!("/s/{id}"), &common)
    };
    let mut split_params = common.clone();
    split_params.push(("diff", "split"));
    let split_href = query_url(&format!("/s/{id}"), &split_params);
    let created_ms = info
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let agent = info
        .get("agent")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status = if row.archived {
        "已归档"
    } else if row.running {
        "运行中"
    } else {
        "空闲"
    };
    let token = csrf_token(headers);
    let at_root = row.archived;
    let running = row.running;
    let model_key = row.model.clone();
    let page = SessionPage {
        id: row.id,
        title: row.title,
        directory: row.directory,
        model: row.model,
        agent,
        status,
        created: rel_time(now, created_ms),
        updated: rel_time(now, row.updated_ms),
        messages: views,
        thinking_hide,
        older_href,
        latest_href,
        has_cursor: cursor.is_some(),
        diff_split,
        unified_href,
        split_href,
        archived: at_root,
        running,
        pinned: row.pinned,
        csrf: token.value.clone(),
        flash_ok,
        flash_err,
        models,
        agents,
        skills,
        model_key,
    };
    match page.render() {
        Ok(html) => {
            let cookies = if token.set_cookie {
                vec![csrf_cookie(&token.value)]
            } else {
                Vec::new()
            };
            render::page_with_cookies(StatusCode::OK, html, &cookies)
        }
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some(&format!("/s/{id}")),
        ),
    }
}

pub(crate) fn model_options(value: Option<&Value>) -> Vec<ModelOption> {
    let Some(list) = value
        .and_then(|v| v.get("data"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list {
        if item.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        if let Some(kind) = item.get("type").and_then(|v| v.as_str()) {
            if kind != "chat" {
                continue;
            }
        }
        let (Some(provider), Some(id)) = (
            item.get("providerID").and_then(|v| v.as_str()),
            item.get("modelID").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(id);
        out.push(ModelOption {
            key: format!("{provider}/{id}"),
            label: format!("{name} · {provider}"),
        });
    }
    out.sort_by(|a, b| a.label.cmp(&b.label));
    out
}

pub(crate) fn skill_options(value: Option<&Value>) -> Vec<SkillOption> {
    value
        .and_then(|v| v.get("data"))
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let id = item.get("id").and_then(|v| v.as_str())?.to_string();
                    let name = item
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|v| !v.is_empty())
                        .unwrap_or(&id)
                        .to_string();
                    Some(SkillOption { id, name })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn agent_options(value: Option<&Value>) -> Vec<String> {
    let Some(list) = value
        .and_then(|v| v.get("data"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list {
        if item.get("hidden").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        if item.get("mode").and_then(|v| v.as_str()) == Some("subagent") {
            continue;
        }
        if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
            out.push(id.to_string());
        }
    }
    out.sort();
    out
}
