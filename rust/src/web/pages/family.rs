//! 会话家族页：父链与子会话树。只读，请求数与节点数都有上限。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use serde_json::Value;

use crate::web::client::{self, UpstreamError};
use crate::web::render;
use crate::web::sessions::{rows_from, valid_session_id};
use crate::AppState;

const MAX_DEPTH: usize = 5;
const MAX_NODES: usize = 200;
const MAX_REQUESTS: usize = 40;
const MAX_ANCESTORS: usize = 10;

#[derive(Template)]
#[template(path = "family.html")]
pub struct FamilyPage {
    pub title: String,
    pub ancestors: Vec<Link>,
    pub nodes: Vec<FlatNode>,
    pub truncated: bool,
    pub child_href: String,
}

pub struct Link {
    pub id: String,
    pub title: String,
}

pub struct FlatNode {
    pub id: String,
    pub title: String,
    pub status: String,
    pub depth: usize,
}

pub struct Node {
    pub id: String,
    pub title: String,
    pub status: String,
    pub children: Vec<Node>,
}

struct Budget {
    nodes: usize,
    requests: usize,
    truncated: bool,
}

pub async fn handle(state: &AppState, session_id: &str) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let value = match client::get_json(state, &format!("/api/session/{session_id}"), &[]).await {
        Ok(value) => value,
        Err(UpstreamError::Status(404, _)) => return not_found(session_id),
        Err(e) => {
            return render::error(
                StatusCode::BAD_GATEWAY,
                "读取会话失败",
                &e.to_string(),
                Some(&format!("/s/{session_id}")),
            )
        }
    };
    let Some(info) = value.get("data").filter(|v| v.is_object()) else {
        return not_found(session_id);
    };
    let title = title_of(info);
    let mut ancestors = ancestors_of(state, info).await;
    ancestors.reverse();
    let mut budget = Budget {
        nodes: 0,
        requests: 0,
        truncated: false,
    };
    let children = children_of(state, session_id, 1, &mut budget).await;
    let mut nodes = Vec::new();
    flatten(children, 0, &mut nodes);
    let page = FamilyPage {
        title,
        ancestors,
        nodes,
        truncated: budget.truncated,
        child_href: format!("/s/{session_id}"),
    };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some(&format!("/s/{session_id}")),
        ),
    }
}

async fn ancestors_of(state: &AppState, info: &Value) -> Vec<Link> {
    let mut out = Vec::new();
    let mut parent = info
        .get("parentID")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = parent {
        if out.len() >= MAX_ANCESTORS || !seen.insert(id.clone()) || !valid_session_id(&id) {
            break;
        }
        let Ok(value) = client::get_json(state, &format!("/api/session/{id}"), &[]).await else {
            break;
        };
        let Some(data) = value.get("data").filter(|v| v.is_object()) else {
            break;
        };
        out.push(Link {
            id: id.clone(),
            title: title_of(data),
        });
        parent = data
            .get("parentID")
            .and_then(|v| v.as_str())
            .map(str::to_string);
    }
    out
}

async fn children_of(
    state: &AppState,
    parent_id: &str,
    depth: usize,
    budget: &mut Budget,
) -> Vec<Node> {
    if depth > MAX_DEPTH
        || budget.nodes >= MAX_NODES
        || budget.requests >= MAX_REQUESTS
    {
        budget.truncated = true;
        return Vec::new();
    }
    budget.requests += 1;
    let value = match client::get_json(
        state,
        "/api/session",
        &[("limit", "50"), ("parentID", parent_id)],
    )
    .await
    {
        Ok(value) => value,
        Err(_) => {
            budget.truncated = true;
            return Vec::new();
        }
    };
    let rows = rows_from(&value);
    if rows.len() >= 50 {
        budget.truncated = true;
    }
    let mut out = Vec::new();
    for row in rows {
        if budget.nodes >= MAX_NODES {
            budget.truncated = true;
            break;
        }
        budget.nodes += 1;
        let status = if row.running {
            "运行中"
        } else if row.archived {
            "已归档"
        } else {
            "空闲"
        };
        let children = Box::pin(children_of(state, &row.id, depth + 1, budget)).await;
        out.push(Node {
            id: row.id,
            title: row.title,
            status: status.to_string(),
            children,
        });
    }
    out
}

fn flatten(children: Vec<Node>, depth: usize, out: &mut Vec<FlatNode>) {
    for node in children {
        out.push(FlatNode {
            id: node.id,
            title: node.title,
            status: node.status,
            depth: depth.min(5),
        });
        flatten(node.children, depth + 1, out);
    }
}

fn title_of(info: &Value) -> String {
    info.get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("(无标题)")
        .to_string()
}

fn not_found(_session_id: &str) -> Response<Body> {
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
    use serde_json::json;

    #[test]
    fn title_falls_back() {
        assert_eq!(title_of(&json!({ "title": "  " })), "(无标题)");
        assert_eq!(title_of(&json!({ "title": "标题" })), "标题");
    }
}
