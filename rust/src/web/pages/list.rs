//! 列表页：搜索、目录筛选、归档切换、排序与 cursor 翻页。

use askama::Template;
use axum::body::Body;
use axum::http::{header, Request, Response, StatusCode};
use serde_json::Value;

use crate::web::client::{self, UpstreamError};
use crate::web::list_query::{list_href, with_filters, ListParams};
use crate::web::render;
use crate::web::sessions::{dir_options, rel_time, rows_from, DirOption};
use crate::web::status;
use crate::web::tabs::{self, TabView};
use crate::AppState;

#[derive(Template)]
#[template(path = "list.html")]
pub struct ListPage {
    pub rows: Vec<RowView>,
    /// 最近打开的标签：首页右栏顶部与会话页同一份（来自 ocs_tabs cookie）。
    pub tabs: Vec<TabView>,
    pub count_text: String,
    pub filter_q: String,
    pub filter_project: String,
    pub filter_order: String,
    pub filter_dirs: Vec<DirOption>,
    pub filter_action: String,
    pub show_archived: bool,
    /// 窄屏筛选面板展开；写进模板类名与表单隐藏字段。
    pub filters_open: bool,
    /// 进入会话时要带上的列表筛选（`?q=...` 或空）。
    pub filter_suffix: String,
    pub next_href: Option<String>,
    pub latest_href: String,
    pub has_cursor: bool,
    pub flash_ok: String,
    pub flash_err: String,
    /// 左栏展开状态：URL 显式 side=0/1 优先，缺省展开（JS 版收起态只存 sessionStorage，首帧恒展开）。
    pub side_open: bool,
    /// 手柄的无脚本回退链接（翻转 side 参数，保留当前筛选与页码）。
    pub side_href: String,
    pub csrf: String,
    pub status_text: String,
    pub status_class: &'static str,
    pub status_title: String,
    pub update_text: String,
    pub update_busy: bool,
    pub update_skip: String,
    pub update_next: String,
}

pub struct RowView {
    pub id: String,
    pub title: String,
    pub directory: String,
    pub tokens: String,
    pub updated: String,
    pub running: bool,
    pub retry: bool,
    pub archived: bool,
    pub pinned: bool,
}

/// 列表左栏的独立模板：整页与会话页筛选后的局部刷新共用。
#[derive(Template)]
#[template(path = "list_side.html")]
pub struct ListSide {
    pub rows: Vec<RowView>,
    pub next_href: Option<String>,
    pub latest_href: String,
    pub has_cursor: bool,
    pub filter_suffix: String,
    pub flash_ok: String,
    pub flash_err: String,
}

#[derive(Template)]
#[template(path = "list_dirs.html")]
struct ListDirs {
    filter_dirs: Vec<DirOption>,
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    let query = req.uri().query().unwrap_or("").to_string();
    let params = ListParams::from_query(&query);
    let filters_open = matches!(
        crate::web::forms::field(&crate::web::forms::parse_urlencoded(query.as_bytes()), "filters"),
        Some("1") | Some("true")
    );
    let tab_views = tabs::views(&tabs::from_headers(req.headers()), "");
    let pairs = crate::web::forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    let retry = with_filters(list_href(&params, &[]), filters_open);
    // 列表页左栏默认展开；显式 side=0/1 用于无脚本时的收起/展开回退。
    let side_open = crate::web::forms::field(&pairs, "side")
        .map(|v| v == "1" || v == "true")
        .unwrap_or(true);
    let mut side_href = retry.clone();
    side_href.push_str(if side_href.contains('?') { "&" } else { "?" });
    side_href.push_str(if side_open { "side=0" } else { "side=1" });
    let query = params.upstream_query();
    let refs: Vec<(&str, &str)> = query
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let (value, active) = tokio::join!(
        client::get_json(state, "/api/session", &refs),
        client::get_json(state, "/api/session/active", &[]),
    );
    let value = match value {
        Ok(value) => value,
        Err(e) => {
            if crate::web::forms::field(&pairs, "partial") == Some("1") {
                // 原位刷新失败：回 JSON 错误，前端在左栏内联显示「加载失败 + 重试」
                //（对照 JS 版 #listState 语义），不再让浏览器整页提交。
                let body = serde_json::json!({
                    "error": format!("读取会话失败：{e}")
                })
                .to_string();
                return Response::builder()
                    .status(upstream_status(&e))
                    .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
                    .header(header::CACHE_CONTROL, "no-store")
                    .body(Body::from(body))
                    .unwrap_or_else(|_| {
                        render::error(
                            upstream_status(&e),
                            "读取会话失败",
                            &e.to_string(),
                            Some(&retry),
                        )
                    });
            }
            return render::error(
                upstream_status(&e),
                "读取会话失败",
                &e.to_string(),
                Some(&retry),
            )
        }
    };
    let active = active.ok();

    let now = crate::now_ms();
    let mut rows: Vec<RowView> = rows_from(&value)
        .into_iter()
        .map(|row| {
            let state = active
                .as_ref()
                .and_then(|v| v.get("data"))
                .and_then(|d| d.get(&row.id))
                .and_then(|e| e.get("type"))
                .and_then(|v| v.as_str());
            RowView {
                id: row.id,
                title: row.title,
                directory: row.directory,
                tokens: row.tokens,
                updated: rel_time(now, row.updated_ms),
                running: row.running || state == Some("busy") || state == Some("retry"),
                retry: state == Some("retry"),
                archived: row.archived,
                pinned: row.pinned,
            }
        })
        .collect();
    // 上游只按 time.archived 过滤；JS 版归档只写 metadata.ocs.archived，仍会出现在
    // 结果里。这里再按显示层字段过滤一次，默认列表才和 JS 一致。
    if !params.archived {
        rows.retain(|row| !row.archived);
    }
    rows.sort_by_key(|row| !row.pinned);
    let dirs = dir_options(rows.iter().map(|row| row.directory.as_str()), &params.dir);
    let count = rows.len();
    let count_text = if params.cursor.is_some() {
        format!("本页 {count} 个会话")
    } else {
        format!("共 {count} 个会话")
    };
    let next_href = next_cursor(&value)
        .map(|cursor| with_filters(list_href(&params, &[("cursor", &cursor)]), filters_open));
    let latest_href = with_filters(list_href(&params, &[("cursor", "")]), filters_open);
    let filter_suffix = with_filters(params.suffix(), filters_open);
    if crate::web::forms::field(&pairs, "partial") == Some("1") {
        return partial_response(
            rows,
            dirs,
            next_href,
            latest_href,
            params.cursor.is_some(),
            filter_suffix,
            count_text,
        );
    }
    let connection = status::connection(state).await;
    let skip = crate::web::forms::cookie(req.headers(), "ocs_update_skip").unwrap_or_default();
    crate::update::warm(state);
    let update = crate::update::bar(state, &skip);
    let token = crate::web::csrf_token(req.headers());
    let page = ListPage {
        count_text,
        filter_q: params.q.clone(),
        filter_project: params.project.clone(),
        filter_order: params.order.clone(),
        filter_dirs: dirs,
        filter_action: "/".to_string(),
        show_archived: params.archived,
        filters_open,
        filter_suffix,
        next_href,
        latest_href: latest_href.clone(),
        has_cursor: params.cursor.is_some(),
        rows,
        tabs: tab_views,
        status_text: connection.text,
        status_class: connection.class,
        status_title: connection.title,
        update_text: update.text,
        update_busy: update.busy,
        update_skip: update.skip,
        update_next: latest_href,
        flash_ok,
        flash_err,
        side_open,
        side_href,
        csrf: token.value.clone(),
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
            Some("/"),
        ),
    }
}

/// 筛选/搜索的原位刷新：只回传左栏、计数、目录选项与刷新链接。
/// 前端替换这些节点后不会重置输入焦点，也不新增浏览器历史。
#[allow(clippy::too_many_arguments)]
fn partial_response(
    rows: Vec<RowView>,
    dirs: Vec<DirOption>,
    next_href: Option<String>,
    latest_href: String,
    has_cursor: bool,
    filter_suffix: String,
    count_text: String,
) -> Response<Body> {
    let side = ListSide {
        rows,
        next_href,
        latest_href: latest_href.clone(),
        has_cursor,
        filter_suffix,
        flash_ok: String::new(),
        flash_err: String::new(),
    };
    let side = match side.render() {
        Ok(html) => html,
        Err(e) => {
            return render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "模板渲染失败",
                &e.to_string(),
                Some("/"),
            )
        }
    };
    let dirs = match (ListDirs { filter_dirs: dirs }).render() {
        Ok(html) => html,
        Err(e) => {
            return render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "模板渲染失败",
                &e.to_string(),
                Some("/"),
            )
        }
    };
    let body = serde_json::json!({
        "side": side,
        "count": count_text,
        "dirs": dirs,
        "refresh": latest_href,
    })
    .to_string();
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| {
            render::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "片段渲染失败",
                "无法构造响应。",
                Some("/"),
            )
        })
}

fn next_cursor(value: &Value) -> Option<String> {
    value
        .get("cursor")
        .and_then(|c| c.get("next"))
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .map(|v| v.to_string())
}

fn upstream_status(error: &UpstreamError) -> StatusCode {
    match error {
        UpstreamError::Unavailable(_) => StatusCode::BAD_GATEWAY,
        UpstreamError::Status(code, _) => {
            StatusCode::from_u16(*code).unwrap_or(StatusCode::BAD_GATEWAY)
        }
    }
}
