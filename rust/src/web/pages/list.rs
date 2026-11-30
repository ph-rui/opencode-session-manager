//! 列表页：搜索、目录筛选、归档切换、排序与 cursor 翻页。

use askama::Template;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode};
use serde_json::Value;

use crate::web::client::{self, UpstreamError};
use crate::web::list_query::{list_href, ListParams};
use crate::web::render;
use crate::web::sessions::{rel_time, rows_from};
use crate::AppState;

#[derive(Template)]
#[template(path = "list.html")]
pub struct ListPage<'a> {
    pub q: &'a str,
    pub dir: &'a str,
    pub project: &'a str,
    pub archived: bool,
    pub order: &'a str,
    pub rows: Vec<RowView>,
    pub count: usize,
    pub next_href: Option<String>,
    pub latest_href: String,
    pub has_cursor: bool,
    pub flash_ok: String,
    pub flash_err: String,
    pub csrf: String,
}

pub struct RowView {
    pub id: String,
    pub title: String,
    pub directory: String,
    pub model: String,
    pub tokens: String,
    pub updated: String,
    pub running: bool,
    pub retry: bool,
    pub archived: bool,
    pub pinned: bool,
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    let query = req.uri().query().unwrap_or("").to_string();
    let params = ListParams::from_query(&query);
    let pairs = crate::web::forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    let retry = list_href(&params, &[]);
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
                model: row.model,
                tokens: row.tokens,
                updated: rel_time(now, row.updated_ms),
                running: row.running || state == Some("busy") || state == Some("retry"),
                retry: state == Some("retry"),
                archived: row.archived,
                pinned: row.pinned,
            }
        })
        .collect();
    rows.sort_by_key(|row| !row.pinned);
    let next_href = next_cursor(&value).map(|cursor| list_href(&params, &[("cursor", &cursor)]));
    let latest_href = list_href(&params, &[("cursor", "")]);
    let token = crate::web::csrf_token(req.headers());
    let page = ListPage {
        q: &params.q,
        dir: &params.dir,
        project: &params.project,
        archived: params.archived,
        order: &params.order,
        count: rows.len(),
        rows,
        next_href,
        latest_href,
        has_cursor: params.cursor.is_some(),
        flash_ok,
        flash_err,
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
