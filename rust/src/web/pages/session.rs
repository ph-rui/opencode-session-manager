//! 会话页：元信息 + 消息（分页） + 思考块/工具卡片。

use askama::Template;
use axum::body::Body;
use axum::http::{header, HeaderMap, Response, StatusCode};
use serde_json::{json, Value};

use crate::config;
use crate::health;
use crate::web::client::{self, UpstreamError};
use crate::web::diff::{self, DiffMode};
use crate::web::inbox::{self, InboxItem};
use crate::web::list_query::{list_href, with_filters, ListParams};
use crate::web::messages::{
    context_usage, last_is_retry, messages_from, MessageView, ModelInfo, RenderCtx,
};
use crate::web::page::query_url;
use crate::web::pages::interactions::{asks_hash, forms_from, permissions_from, FormView, PermissionView};
use crate::web::render;
use crate::web::sessions::{dir_options, rel_time, rows_from, valid_session_id, DirOption};
use crate::web::status;
use crate::web::tabs::{self, TabView};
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
    /// 父会话 ID；顶层会话为空。
    pub parent: String,
    pub model: String,
    pub agent: String,
    pub created: String,
    pub updated: String,
    pub messages: Vec<MessageView>,
    pub session_id: String,
    pub next: String,
    pub forms: Vec<FormView>,
    pub perms: Vec<PermissionView>,
    pub asks_hash: String,
    pub asks_hidden: bool,
    pub asks_count: usize,
    pub inbox_items: Vec<InboxItem>,
    pub inbox_count: usize,
    pub inbox_next: String,
    pub inbox_hash: String,
    pub older_href: Option<String>,
    pub latest_href: String,
    pub has_cursor: bool,
    pub diff_mode: String,
    pub auto_href: String,
    pub unified_href: String,
    pub split_href: String,
    pub archived: bool,
    pub running: bool,
    pub pinned: bool,
    pub csrf: String,
    pub tabs: Vec<TabView>,
    pub flash_ok: String,
    pub flash_err: String,
    pub model_groups: Vec<ModelGroup>,
    pub agents: Vec<AgentOption>,
    pub skills: Vec<SkillOption>,
    pub model_key: String,
    /// 会话正在用的模型已经不在 `/api/model` 里（下架、禁用或只在旧配置里）：
    /// 下拉仍要把它列出来并选中，不能退回「默认」。
    pub model_missing: bool,
    pub model_variant: String,
    pub current_variants: Vec<String>,
    pub short_id: String,
    pub list_rows: Vec<SideRow>,
    pub list_err: String,
    pub count_text: String,
    pub filter_q: String,
    pub filter_project: String,
    pub filter_order: String,
    pub filter_dirs: Vec<DirOption>,
    pub filter_action: String,
    pub show_archived: bool,
    pub status_text: String,
    pub status_class: &'static str,
    pub status_title: String,
    pub update_text: String,
    pub update_busy: bool,
    pub update_skip: String,
    pub update_next: String,
    pub tui_command: String,
    pub all_href: String,
    pub side_open: bool,
    /// URL 指定输入区收起；缺省时保持脚本里的窄屏/存储默认。
    pub composer_hidden: bool,
    pub filters_open: bool,
    pub info_open: bool,
    pub ops_open: bool,
    pub more_open: bool,
    pub tui_open: bool,
    /// 左栏行与标签链接要沿用的列表筛选（`?q=...` 或空）。
    pub list_suffix: String,
    pub side_href: String,
    pub self_href: String,
    pub live_fp: String,
    pub live_n: usize,
    pub live_thinking: String,
    pub live_diff: String,
    pub explore_group: bool,
    pub state_text: String,
    pub state_class: &'static str,
    pub show_progress: bool,
    pub progress_retry: bool,
    pub footer_agent: String,
    pub footer_dir: String,
    pub footer_dir_title: String,
    pub footer_ctx: String,
    pub footer_ctx_compact: String,
    pub footer_ctx_title: String,
    pub footer_cost: String,
}

pub struct SideRow {
    pub id: String,
    pub title: String,
    pub directory: String,
    pub updated: String,
    pub tokens: String,
    pub running: bool,
    pub retry: bool,
    pub current: bool,
    /// 右键菜单据此决定「置顶 / 取消置顶」「归档 / 取消归档」的文案。
    pub pinned: bool,
    pub archived: bool,
}

pub struct ModelOption {
    pub key: String,
    pub label: String,
    /// key 里的 provider 段，新建页用它区分同名模型。
    pub provider: String,
    /// 该模型支持的推理档位，空格分隔；Select 的 `data-variants` 直接读它。
    pub variants: String,
}

/// 会话页的模型下拉按 provider 分组，与旧版 `modelOptionsHtml` 一致。
pub struct ModelGroup {
    pub provider: String,
    pub models: Vec<ModelOption>,
}

pub struct AgentOption {
    pub name: String,
    pub label: String,
    pub selected: bool,
}

pub struct SkillOption {
    pub id: String,
    pub name: String,
}

pub async fn handle(state: &AppState, id: &str, query: &str, headers: &HeaderMap) -> Response<Body> {
    if !valid_session_id(id) {
        // 标签里存下的 ID 若在旧版本里被写坏，整页导航同样回列表并摘标签，
        // 不能把用户留在「会话 ID 不合法」的错误页上。
        if crate::web::is_navigation(headers) {
            return missing_session_redirect(query, id, headers);
        }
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
    // 与旧版一致：思考块默认收起，点摘要才展开。
    let thinking_hide = match thinking_param {
        Some("hide") => true,
        Some("show") => false,
        _ => forms::cookie(headers, "ocs_thinking").as_deref() != Some("show"),
    };
    let diff_mode = diff::mode_of(
        forms::field(&pairs, "diff"),
        health::read_diff_view(&config::cli_config_file())
            .view
            .as_deref(),
    );
    let side_param = forms::field(&pairs, "side").map(|v| v == "1" || v == "true");
    // 桌面默认展开左栏；只有显式收起（cookie=0）才折叠。
    let side_open = match side_param {
        Some(open) => open,
        None => forms::cookie(headers, "ocs_side").as_deref() != Some("0"),
    };
    // 探索工具组默认折叠；cookie 里记的是用户显式关掉的状态。
    let explore_group = forms::cookie(headers, "ocs_explore").as_deref() != Some("0");
    let flag = |name: &str| {
        matches!(
            forms::field(&pairs, name),
            Some("1") | Some("true")
        )
    };
    let composer_hidden = match forms::field(&pairs, "composer") {
        Some("0") | Some("false") => true,
        _ => false,
    };
    let filters_open = flag("filters");
    let info_open = flag("info");
    let ops_open = flag("ops");
    let more_open = flag("more");
    let tui_open = flag("tui");
    let side_cookie = side_param.map(|open| {
        format!(
            "ocs_side={}; Path=/; SameSite=Lax; Max-Age=31536000",
            if open { "1" } else { "0" }
        )
    });
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    // 左栏列表只借用 q/dir/archived/order；cursor 归消息分页，不参与列表。
    let mut list_params = ListParams::from_query(query);
    list_params.cursor = None;

    let path = format!("/api/session/{id}");
    let info = match client::get_json(state, &path, &[]).await {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => {
            // 整页导航（地址栏、标签、左栏链接）落到已删除的会话时回列表页，
            // 顺手把这个会话从标签 cookie 里摘掉；脚本请求仍返回 404 自己处理。
            if crate::web::is_navigation(headers) {
                return missing_session_redirect(query, id, headers);
            }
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
    let list_query = list_params.upstream_query();
    let list_refs: Vec<(&str, &str)> = list_query
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let now = crate::now_ms();
    let dir = row.directory.clone();
    let loc_query: [(&str, &str); 1] = [("location[directory]", dir.as_str())];
    // 冷目录第一次访问时，上游的模型表和智能体表会先空着、再按 provider 分批补齐。
    // 等表补齐再渲染，效果与 JS 版先取会话信息、再取选择器数据一致，
    // 免得第一帧的下拉只剩「默认」和补出来的「当前」。
    let current_model = row.model.clone();
    let current_agent = info
        .get("agent")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let forms_path = format!("/api/session/{id}/form");
    let perms_path = format!("/api/session/{id}/permission");
    let inbox_path = format!("/api/session/{id}/inbox");
    let (models_value, agents_value, skills_value, list_value, vcs_value, active_value, forms_value, perms_value, inbox_value) =
        tokio::join!(
            client::get_json_settled(state, "/api/model", &loc_query, |value| {
                model_sample(value, &current_model)
            }),
            client::get_json_settled(state, "/api/agent", &loc_query, |value| {
                agent_sample(value, &current_agent)
            }),
            client::get_json(state, "/api/skill", &[]),
            client::get_json(state, "/api/session", &list_refs),
            client::get_json(state, "/api/vcs", &loc_query),
            client::get_json(state, "/api/session/active", &[]),
            client::get_json(state, &forms_path, &[]),
            client::get_json(state, &perms_path, &[]),
            client::get_json(state, &inbox_path, &[]),
        );
    let empty_asks = json!({ "data": [] });
    let forms_raw = forms_value.as_ref().unwrap_or(&empty_asks);
    let perms_raw = perms_value.as_ref().unwrap_or(&empty_asks);
    let inbox_raw = inbox_value.as_ref().unwrap_or(&empty_asks);
    let inbox_view = inbox::view(inbox::items_from(inbox_raw));
    let inbox_hash = inbox::hash_of(&inbox_view.inbox_items);
    let forms = forms_from(forms_raw);
    let perms = permissions_from(perms_raw);
    let asks_hash = asks_hash(forms_raw, perms_raw);
    let asks_hidden = forms.is_empty() && perms.is_empty();
    let asks_count = forms.len() + perms.len();
    let active_data = active_value.as_ref().ok().and_then(|v| v.get("data"));
    let active_state = |sid: &str| {
        active_data
            .and_then(|d| d.get(sid))
            .and_then(|e| e.get("type"))
            .and_then(|v| v.as_str())
    };
    let mut list_err = String::new();
    let mut list_rows: Vec<SideRow> = match &list_value {
        Ok(value) => rows_from(value)
            .into_iter()
            .map(|row| {
                let state = active_state(&row.id);
                SideRow {
                    current: row.id == id,
                    id: row.id,
                    title: row.title,
                    directory: row.directory,
                    updated: rel_time(now, row.updated_ms),
                    tokens: row.tokens,
                    running: row.running || state == Some("busy") || state == Some("retry"),
                    retry: state == Some("retry"),
                    pinned: row.pinned,
                    archived: row.archived,
                }
            })
            .collect(),
        Err(e) => {
            list_err = e.to_string();
            Vec::new()
        }
    };
    if !list_rows.iter().any(|row| row.current) {
        // 当前会话不在首页时也要在左栏露出来，否则找不到自己在哪。
        list_rows.insert(
            0,
            SideRow {
                current: true,
                id: row.id.clone(),
                title: row.title.clone(),
                directory: row.directory.clone(),
                updated: rel_time(now, row.updated_ms),
                tokens: row.tokens.clone(),
                running: row.running,
                retry: false,
                pinned: row.pinned,
                archived: row.archived,
            },
        );
    }
    // 与列表页一致：默认不列已归档会话，当前会话始终保留；勾选「显示已归档」时放行。
    if !list_params.archived {
        list_rows.retain(|row| row.current || !row.archived);
    }
    list_rows.sort_by_key(|row| !row.pinned);
    let models = model_options(models_value.as_ref().ok());
    let model_missing = !row.model.is_empty() && !models.iter().any(|m| m.key == row.model);
    let mut agents: Vec<AgentOption> = agent_options(agents_value.as_ref().ok())
        .into_iter()
        .map(|name| AgentOption {
            selected: name == current_agent,
            label: titlecase_word(&name),
            name,
        })
        .collect();
    // 与 JS 版 agentOptionsHtml 一致：当前智能体可能不在 /api/agent 的列表里
    // （子智能体、旧配置），补一项并选中，否则下拉会退回「默认」，
    // 看起来像会话正在用默认智能体。
    if !current_agent.is_empty() && !agents.iter().any(|a| a.name == current_agent) {
        agents.insert(
            0,
            AgentOption {
                name: current_agent.clone(),
                label: format!("{current_agent}(当前)"),
                selected: true,
            },
        );
    }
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

    let model_infos = model_infos(models_value.as_ref().ok());
    let home = config::home_dir().display().to_string();
    let render_ctx = RenderCtx {
        directory: &dir,
        home: &home,
        models: &model_infos,
        now_ms: now,
        mode: diff_mode,
        thinking_open: !thinking_hide,
        explore_group,
    };
    let views = messages_from(&messages, &render_ctx);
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
    if !list_params.q.is_empty() {
        common.push(("q", &list_params.q));
    }
    if !list_params.dir.is_empty() {
        common.push(("dir", &list_params.dir));
    }
    if !list_params.project.is_empty() {
        common.push(("project", &list_params.project));
    }
    if list_params.archived {
        common.push(("archived", "1"));
    }
    if list_params.order != "desc" {
        common.push(("order", &list_params.order));
    }
    let older_href = older.map(|next| {
        let mut params = common.clone();
        params.push(("cursor", &next));
        if diff_mode != DiffMode::Auto {
            params.push(("diff", diff_mode.as_str()));
        }
        query_url(&format!("/s/{id}"), &params)
    });
    let mut latest_params = common.clone();
    latest_params.retain(|(k, _)| *k != "cursor");
    if diff_mode != DiffMode::Auto {
        latest_params.push(("diff", diff_mode.as_str()));
    }
    let latest_href = if latest_params.is_empty() {
        format!("/s/{id}")
    } else {
        query_url(&format!("/s/{id}"), &latest_params)
    };
    let mut unified_params = common.clone();
    unified_params.push(("diff", "unified"));
    let unified_href = query_url(&format!("/s/{id}"), &unified_params);
    let auto_href = if common.is_empty() {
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
    // 运行状态以 /api/session/active 为准（与旧版 runStatus 同源）；拿不到时退回会话行的 busy/idle。
    let active_type = active_value
        .as_ref()
        .ok()
        .and_then(|v| v.get("data"))
        .and_then(|d| d.get(id))
        .and_then(|e| e.get("type"))
        .and_then(|v| v.as_str());
    let compaction_running = messages
        .get("data")
        .and_then(|v| v.as_array())
        .and_then(|list| {
            list.iter()
                .find(|m| m.get("type").and_then(|v| v.as_str()) == Some("compaction"))
                .map(|m| m.get("status").and_then(|v| v.as_str()) == Some("running"))
        })
        .unwrap_or(false);
    let running = match &active_value {
        Ok(_) => active_type.is_some(),
        Err(_) => row.running,
    } || compaction_running;
    let retrying = active_type == Some("retry")
        || (active_type.is_none() && last_is_retry(&messages));
    let (state_text, state_class) = if retrying {
        ("◌ 重试中".to_string(), "retry")
    } else if running {
        ("● 运行中".to_string(), "running")
    } else if row.archived {
        ("已归档".to_string(), "")
    } else {
        ("空闲".to_string(), "")
    };
    let show_progress = retrying || running;

    let usage = context_usage(&messages, &model_infos);
    let ctx_full = usage
        .as_ref()
        .map(|u| match u.percent {
            Some(pct) => format!("{} ({}%)", crate::web::messages::fmt_size_public(u.tokens), pct),
            None => crate::web::messages::fmt_size_public(u.tokens),
        })
        .unwrap_or_default();
    let ctx_compact = usage
        .as_ref()
        .map(|u| match u.percent {
            Some(pct) => format!("{pct}% ctx"),
            None => crate::web::messages::fmt_size_public(u.tokens),
        })
        .unwrap_or_default();
    let ctx_title = usage
        .as_ref()
        .map(|u| match u.percent {
            Some(pct) => format!(
                "上下文用量 {} tokens（{pct}%）",
                crate::web::messages::thousands_public(u.tokens)
            ),
            None => format!(
                "上下文用量 {} tokens",
                crate::web::messages::thousands_public(u.tokens)
            ),
        })
        .unwrap_or_default();
    let cost = info.get("cost").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let footer_cost = if cost > 0.0 {
        format!("${cost:.2}")
    } else {
        String::new()
    };
    let agent_name = agent_options(agents_value.as_ref().ok())
        .into_iter()
        .find(|name| name == &agent)
        .map(|name| titlecase_word(&name))
        .unwrap_or_else(|| titlecase_word(&agent));
    let model_display = model_infos
        .iter()
        .find(|m| format!("{}/{}", m.provider, m.id) == row.model)
        .map(|m| {
            if m.name.is_empty() {
                m.id.clone()
            } else {
                m.name.clone()
            }
        })
        .unwrap_or_else(|| row.model.clone());
    let variant = info
        .get("model")
        .and_then(|m| m.get("variant"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let model_tail = if variant.is_empty() || variant == "default" {
        model_display
    } else {
        format!("{model_display} · {variant}")
    };
    let footer_agent = [agent_name, model_tail]
        .into_iter()
        .filter(|v| !v.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let branch = vcs_value
        .as_ref()
        .ok()
        .and_then(|v| v.get("data"))
        .and_then(|d| d.get("branch"))
        .and_then(|b| b.get("current"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let short_dir = abbreviate_home(&dir, &home);
    let footer_dir = if branch.is_empty() {
        short_dir
    } else {
        format!("{short_dir}:{branch}")
    };
    let token = csrf_token(headers);
    // 标签栏按浏览器上次的列表渲染首帧，WASM 就位后不会再补出其余标签。
    let mut tabs = tabs::from_headers(headers);
    tabs::touch(&mut tabs, &row.id, &row.title);
    let tab_cookie = tabs::cookie_line(&tabs);
    let tab_views = tabs::views(&tabs, &row.id);
    let at_root = row.archived;
    let model_key = row.model.clone();
    let model_groups = group_models(&models);
    let current_variants = models
        .iter()
        .find(|m| m.key == model_key)
        .map(|m| {
            m.variants
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let model_variant = variant.to_string();
    let short_id = short_project_id(info, &row.id);
    let all_href = with_filters(list_href(&list_params, &[("cursor", "")]), filters_open);
    let mut side_pairs: Vec<(&str, &str)> = pairs
        .iter()
        .filter(|(key, _)| key != "side")
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    side_pairs.push(("side", if side_open { "0" } else { "1" }));
    let side_href = query_url(&format!("/s/{id}"), &side_pairs);
    let self_pairs: Vec<(&str, &str)> = pairs
        .iter()
        .filter(|(key, _)| key != "ok" && key != "err")
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let self_href = query_url(&format!("/s/{id}"), &self_pairs);
    let list_count = list_rows.len();
    let filter_dirs = dir_options(
        list_rows.iter().map(|row| row.directory.as_str()),
        &list_params.dir,
    );
    let count_text = format!("共 {list_count} 个会话");
    let connection = status::connection(state).await;
    let skip = forms::cookie(headers, "ocs_update_skip").unwrap_or_default();
    crate::update::warm(state);
    let update = crate::update::bar(state, &skip);
    let tui_command = tui_command(&row.id, &dir);
    // 首屏指纹必须与 /s/{id}/live 的算法一致：会话更新时间、运行状态、最新一条消息。
    let newest = messages
        .get("data")
        .and_then(|v| v.as_array())
        .and_then(|list| list.first());
    let live_fp = super::live::fingerprint(
        info.get("time")
            .and_then(|t| t.get("updated"))
            .and_then(|v| v.as_u64()),
        active_type,
        newest,
    );
    let live_thinking = if thinking_hide { "hide" } else { "show" }.to_string();
    let live_diff = diff_mode.as_str().to_string();
    let page = SessionPage {
        id: row.id,
        title: row.title,
        directory: row.directory,
        parent: info
            .get("parentID")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        model: row.model,
        agent,
        created: rel_time(now, created_ms),
        updated: rel_time(now, row.updated_ms),
        messages: views,
        session_id: id.to_string(),
        next: self_href.clone(),
        forms,
        perms,
        asks_hash,
        asks_hidden,
        asks_count,
        inbox_items: inbox_view.inbox_items,
        inbox_count: inbox_view.inbox_count,
        inbox_next: inbox_view.inbox_next,
        inbox_hash,
        older_href,
        latest_href,
        has_cursor: cursor.is_some(),
        diff_mode: diff_mode.as_str().to_string(),
        auto_href,
        unified_href,
        split_href,
        archived: at_root,
        running,
        pinned: row.pinned,
        csrf: token.value.clone(),
        tabs: tab_views,
        flash_ok,
        flash_err,
        model_groups,
        agents,
        skills,
        model_key,
        model_missing,
        model_variant,
        current_variants,
        short_id,
        list_rows,
        list_err,
        count_text,
        filter_q: list_params.q.clone(),
        filter_project: list_params.project.clone(),
        filter_order: list_params.order.clone(),
        filter_dirs,
        filter_action: format!("/s/{id}"),
        show_archived: list_params.archived,
        status_text: connection.text,
        status_class: connection.class,
        status_title: connection.title,
        update_text: update.text,
        update_busy: update.busy,
        update_skip: update.skip,
        update_next: self_href.clone(),
        tui_command,
        all_href,
        side_open,
        composer_hidden,
        filters_open,
        info_open,
        ops_open,
        more_open,
        tui_open,
        list_suffix: with_filters(list_params.suffix(), filters_open),
        side_href,
        self_href,
        live_fp,
        live_n: limit,
        live_thinking,
        live_diff,
        explore_group,
        state_text,
        state_class,
        show_progress,
        progress_retry: retrying,
        footer_agent,
        footer_dir,
        footer_dir_title: dir.clone(),
        footer_ctx: ctx_full,
        footer_ctx_compact: ctx_compact,
        footer_ctx_title: ctx_title,
        footer_cost,
    };
    match page.render() {
        Ok(html) => {
            let mut cookies = Vec::new();
            if token.set_cookie {
                cookies.push(csrf_cookie(&token.value));
            }
            if let Some(cookie) = side_cookie {
                cookies.push(cookie);
            }
            cookies.push(tab_cookie);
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

/// 会话已不存在时的整页导航落点：回列表页并保留列表筛选，带上提示与待清理的标签。
///
/// 同时从 `ocs_tabs` cookie 里去掉这个会话，首帧标签栏（无脚本时也一样）不再画它。
fn missing_session_redirect(query: &str, id: &str, headers: &HeaderMap) -> Response<Body> {
    const MESSAGE: &str = "会话不存在，已关闭该标签。";
    let params = ListParams::from_query(query);
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if !params.q.is_empty() {
        pairs.push(("q", &params.q));
    }
    if !params.dir.is_empty() {
        pairs.push(("dir", &params.dir));
    }
    if !params.project.is_empty() {
        pairs.push(("project", &params.project));
    }
    if params.archived {
        pairs.push(("archived", "1"));
    }
    if params.order != "desc" {
        pairs.push(("order", "asc"));
    }
    pairs.push(("err", MESSAGE));
    pairs.push(("dead", id));
    let location = query_url("/", &pairs);
    let mut response = Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, location)
        .header(header::CACHE_CONTROL, "no-store");
    let mut tabs = tabs::from_headers(headers);
    if tabs.iter().any(|tab| tab.id == id) {
        tabs.retain(|tab| tab.id != id);
        response = response.header(header::SET_COOKIE, tabs::cookie_line(&tabs));
    }
    response.body(Body::empty()).unwrap_or_else(|_| {
        render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "响应构造失败",
            "",
            None,
        )
    })
}

/// 在终端 TUI 里继续该会话的命令；目录用单引号包住，内部单引号按 shell 规则转义。
pub(crate) fn tui_command(id: &str, dir: &str) -> String {
    if dir.is_empty() {
        return format!("opencode --session {id}");
    }
    format!("opencode --session {id} '{}'", dir.replace('\'', "'\\''"))
}

/// 标题行右侧的短号与旧版一致：取 projectID 前 8 位；
/// 上游没给 projectID 时退回会话 id 末 8 位，保证这一行不会空着。
fn short_project_id(info: &Value, id: &str) -> String {
    info.get("projectID")
        .and_then(|value| value.as_str())
        .map(|project| project.chars().take(8).collect::<String>())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| short_session_id(id))
}

/// 备用短号：去掉 `ses_` 前缀后取末尾 8 位。
fn short_session_id(id: &str) -> String {
    let tail = id.strip_prefix("ses_").unwrap_or(id);
    tail.chars()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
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
        let variants = item
            .get("variants")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.get("id").and_then(|id| id.as_str()))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        out.push(ModelOption {
            key: format!("{provider}/{id}"),
            // 与旧版一致：下拉里只写显示名，provider 作为 optgroup 留在 key 里。
            label: name.to_string(),
            provider: provider.to_string(),
            variants,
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

fn group_models(models: &[ModelOption]) -> Vec<ModelGroup> {
    let mut groups: Vec<ModelGroup> = Vec::new();
    for model in models {
        let provider = model.key.split_once('/').map(|(p, _)| p).unwrap_or("");
        match groups.iter_mut().find(|g| g.provider == provider) {
            Some(group) => group.models.push(ModelOption {
                key: model.key.clone(),
                label: model.label.clone(),
                provider: model.provider.clone(),
                variants: model.variants.clone(),
            }),
            None => groups.push(ModelGroup {
                provider: provider.to_string(),
                models: vec![ModelOption {
                    key: model.key.clone(),
                    label: model.label.clone(),
                    provider: model.provider.clone(),
                    variants: model.variants.clone(),
                }],
            }),
        }
    }
    groups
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

/// 模型表取样：空表说明 location 服务还在启动；有会话当前模型才算齐；
/// 表非空但没有这一项时记为 Missing，由重取逻辑判断是还在补还是已下架。
pub(crate) fn model_sample(value: &Value, current: &str) -> client::Sample {
    let models = model_options(Some(value));
    if models.is_empty() {
        client::Sample::Empty
    } else if current.is_empty() || models.iter().any(|m| m.key == current) {
        client::Sample::Ready
    } else {
        client::Sample::Missing
    }
}

/// 智能体表取样，判断口径与模型表相同。
pub(crate) fn agent_sample(value: &Value, current: &str) -> client::Sample {
    let agents = agent_options(Some(value));
    if agents.is_empty() {
        client::Sample::Empty
    } else if current.is_empty() || agents.iter().any(|name| name == current) {
        client::Sample::Ready
    } else {
        client::Sample::Missing
    }
}

/// 模型表：会话页的脚注、上下文用量都要拿它换显示名与 `limit.context`。
pub(crate) fn model_infos(value: Option<&Value>) -> Vec<ModelInfo> {
    let Some(list) = value.and_then(|v| v.get("data")).and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let provider = item.get("providerID").and_then(|v| v.as_str())?.to_string();
            let id = item.get("modelID").and_then(|v| v.as_str())?.to_string();
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|v| !v.is_empty())
                .unwrap_or(&id)
                .to_string();
            let context = item
                .get("limit")
                .and_then(|v| v.get("context"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            Some(ModelInfo {
                provider,
                id,
                name,
                context,
            })
        })
        .collect()
}

fn titlecase_word(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for ch in text.chars() {
        if start && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
        start = !ch.is_alphanumeric() && ch != '_';
    }
    out
}

/// home 下的路径缩成 `~/…`，正好是 home 就是 `~`；其余原样。
fn abbreviate_home(dir: &str, home: &str) -> String {
    if dir.is_empty() || home.is_empty() {
        return dir.to_string();
    }
    if dir == home {
        return "~".to_string();
    }
    match dir.strip_prefix(&format!("{home}/")) {
        Some(rest) => format!("~/{rest}"),
        None => dir.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_command_quotes_directory() {
        assert_eq!(
            tui_command("ses_a", "/tmp/a b"),
            "opencode --session ses_a '/tmp/a b'"
        );
        assert_eq!(
            tui_command("ses_a", "/tmp/it's"),
            "opencode --session ses_a '/tmp/it'\\''s'"
        );
        assert_eq!(tui_command("ses_a", ""), "opencode --session ses_a");
    }

    #[test]
    fn short_session_id_keeps_tail() {
        assert_eq!(short_session_id("ses_eb5ed39f1ffe"), "d39f1ffe");
        assert_eq!(short_session_id("ses_12345678"), "12345678");
        assert_eq!(short_session_id("abcdef"), "abcdef");
    }

    #[test]
    fn short_id_prefers_project() {
        let info = serde_json::json!({
            "id": "ses_0123456789ab",
            "projectID": "deadbeefdeadbeefdeadbeefdeadbeef"
        });
        assert_eq!(short_project_id(&info, "ses_0123456789ab"), "deadbeef");
        let bare = serde_json::json!({ "id": "ses_0123456789ab" });
        assert_eq!(short_project_id(&bare, "ses_0123456789ab"), "456789ab");
        let short = serde_json::json!({ "projectID": "abc" });
        assert_eq!(short_project_id(&short, "ses_0123456789ab"), "abc");
    }

    #[test]
    fn model_sample_waits_for_current_model() {
        let models = serde_json::json!({ "data": [
            { "providerID": "p", "modelID": "m1", "type": "chat" }
        ] });
        let empty = serde_json::json!({ "data": [] });
        assert_eq!(model_sample(&empty, "p/m1"), client::Sample::Empty);
        assert_eq!(model_sample(&models, "p/m1"), client::Sample::Ready);
        assert_eq!(model_sample(&models, "p/gone"), client::Sample::Missing);
        assert_eq!(model_sample(&models, ""), client::Sample::Ready);
    }

    #[test]
    fn agent_sample_waits_for_current_agent() {
        let agents = serde_json::json!({ "data": [
            { "id": "build", "mode": "primary" },
            { "id": "sub", "mode": "subagent" }
        ] });
        let empty = serde_json::json!({ "data": [] });
        assert_eq!(agent_sample(&empty, "build"), client::Sample::Empty);
        assert_eq!(agent_sample(&agents, "build"), client::Sample::Ready);
        assert_eq!(agent_sample(&agents, "sub"), client::Sample::Missing);
        assert_eq!(agent_sample(&agents, ""), client::Sample::Ready);
    }
}
