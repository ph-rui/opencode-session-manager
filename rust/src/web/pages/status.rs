//! 状态页：面板版本、上游地址与会话统计。只读；`?auto=1` 由布局加刷新。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};

use crate::config;
use crate::health;
use crate::web::client::{self, UpstreamError};
use crate::web::forms;
use crate::web::render;
use crate::AppState;

#[derive(Template)]
#[template(path = "status.html")]
pub struct StatusPage {
    pub version: &'static str,
    pub base: String,
    pub reachable: bool,
    pub detail: String,
    pub auth: &'static str,
    pub config_dir: String,
    pub upload_dir: String,
    pub diff_view: String,
    pub providers: String,
    pub default_model: String,
    pub mcp_summary: String,
    pub error: String,
    pub sessions: String,
    pub prompts: String,
    pub steps: String,
    pub active_days: String,
    pub cost: String,
    pub auto: bool,
    pub refresh_href: String,
    pub manual_href: String,
}

pub async fn handle(state: &AppState, query: &str) -> Response<Body> {
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let auto = forms::field(&pairs, "auto") == Some("1");
    let snapshot = state.discovery.ensure(false).await;
    let base = snapshot.base.clone().unwrap_or_default();
    let reachable = snapshot.base.is_some() && snapshot.password.is_some();
    let mut stats = None;
    let mut stats_error = String::new();
    let (config_value, mcp_value) = tokio::join!(
        client::get_json(state, "/api/config", &[]),
        client::get_json(state, "/api/mcp", &[]),
    );
    if reachable {
        match client::get_json(
            state,
            "/api/experimental/session/stats",
            // summary 会汇总全部工具调用，实测 10 秒以上；面板只要计数与费用，用 none。
            &[("tools", "none")],
        )
        .await
        {
            Ok(value) => stats = value.get("data").cloned(),
            Err(UpstreamError::Status(code, message)) => {
                stats_error = format!("统计接口返回 {code}：{message}")
            }
            Err(e) => stats_error = e.to_string(),
        }
    }
    let error = snapshot
        .error
        .clone()
        .or_else(|| {
            if reachable {
                None
            } else {
                Some("未发现 OpenCode 服务或缺失密码".to_string())
            }
        })
        .or_else(|| {
            if stats_error.is_empty() {
                None
            } else {
                Some(stats_error)
            }
        })
        .unwrap_or_default();
    let stats = stats.unwrap_or_default();
    let (providers, default_model) = config_summary(config_value.ok().as_ref());
    let mcp_summary = mcp_summary(mcp_value.ok().as_ref());
    let diff_view = health::read_diff_view(&config::cli_config_file());
    let page = StatusPage {
        version: env!("CARGO_PKG_VERSION"),
        base,
        reachable,
        detail: snapshot.error.clone().unwrap_or_default(),
        auth: if state.panel_auth.is_some() {
            "Basic 已启用（密码不显示）"
        } else {
            "未启用"
        },
        config_dir: config::config_dir().display().to_string(),
        upload_dir: state.upload_dir.display().to_string(),
        diff_view: diff_view.view.unwrap_or_else(|| "未设置".to_string()),
        providers,
        default_model,
        mcp_summary,
        error,
        sessions: number(&stats, "sessions"),
        prompts: number(&stats, "prompts"),
        steps: number(&stats, "steps"),
        active_days: number(&stats, "activeDays"),
        cost: money(&stats),
        auto,
        refresh_href: "/status?auto=1".to_string(),
        manual_href: "/status".to_string(),
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/status"),
        ),
    }
}

/// `/api/config` 返回配置文档数组；这里只统计 provider、模型数与默认模型。
fn config_summary(value: Option<&serde_json::Value>) -> (String, String) {
    let Some(list) = value.and_then(|v| v.as_array()) else {
        return (String::new(), String::new());
    };
    let mut providers = std::collections::BTreeSet::new();
    let mut models = std::collections::BTreeSet::new();
    let mut default_model = String::new();
    for doc in list {
        if doc.get("type").and_then(|v| v.as_str()) != Some("document") {
            continue;
        }
        let Some(info) = doc.get("info") else {
            continue;
        };
        if let Some(model) = info.get("model").and_then(|v| v.as_str()) {
            if !model.is_empty() {
                default_model = model.to_string();
            }
        }
        if let Some(map) = info.get("providers").and_then(|v| v.as_object()) {
            for (id, provider) in map {
                providers.insert(id.clone());
                if let Some(models_map) = provider.get("models").and_then(|v| v.as_object()) {
                    for model_id in models_map.keys() {
                        models.insert(format!("{id}/{model_id}"));
                    }
                }
            }
        }
    }
    let providers_text = if providers.is_empty() {
        "0 个".to_string()
    } else {
        format!("{} 个 · {} 个模型", providers.len(), models.len())
    };
    (providers_text, default_model)
}

fn mcp_summary(value: Option<&serde_json::Value>) -> String {
    let Some(list) = value
        .and_then(|v| v.get("data"))
        .and_then(|v| v.as_array())
    else {
        return String::new();
    };
    let connected = list
        .iter()
        .filter(|item| {
            item.get("status")
                .and_then(|v| v.get("status"))
                .and_then(|v| v.as_str())
                == Some("connected")
        })
        .count();
    let bad = list
        .iter()
        .filter(|item| {
            matches!(
                item.get("status")
                    .and_then(|v| v.get("status"))
                    .and_then(|v| v.as_str()),
                Some("failed") | Some("needs_auth")
            )
        })
        .count();
    format!("{} 个 · {connected} 已连接 · {bad} 异常", list.len())
}

fn number(stats: &serde_json::Value, key: &str) -> String {
    stats
        .get(key)
        .and_then(|v| v.as_u64())
        .map(|v| v.to_string())
        .unwrap_or_else(|| "—".to_string())
}

fn money(stats: &serde_json::Value) -> String {
    let cost = stats.get("cost");
    let value = cost.and_then(|v| {
        v.get("amount")
            .or_else(|| v.get("usd"))
            .and_then(|inner| inner.as_f64())
            .or_else(|| v.as_f64())
    });
    match value {
        Some(value) => format!("${value:.2}"),
        None => "—".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_numbers_and_cost() {
        let stats = json!({ "sessions": 12, "activeDays": 3, "cost": { "amount": 1.5 } });
        assert_eq!(number(&stats, "sessions"), "12");
        assert_eq!(number(&stats, "prompts"), "—");
        assert_eq!(money(&stats), "$1.50");
        assert_eq!(money(&json!({})), "—");
    }
}
