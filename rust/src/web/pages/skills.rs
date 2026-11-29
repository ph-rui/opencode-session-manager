//! 技能列表：只读展示上游当前可用的技能。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use serde_json::Value;

use crate::web::client;
use crate::web::render;
use crate::AppState;

#[derive(Template)]
#[template(path = "skills.html")]
pub struct SkillsPage {
    pub rows: Vec<Row>,
    pub error: String,
}

pub struct Row {
    pub id: String,
    pub name: String,
    pub description: String,
    pub autoinvoke: bool,
    pub path: String,
}

pub async fn handle(state: &AppState) -> Response<Body> {
    let (rows, error) = match client::get_json(state, "/api/skill", &[]).await {
        Ok(value) => (rows_from(&value), String::new()),
        Err(e) => (Vec::new(), e.to_string()),
    };
    let page = SkillsPage { rows, error };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/skills"),
        ),
    }
}

fn rows_from(value: &Value) -> Vec<Row> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let name = item
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            Some(Row {
                description: item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                autoinvoke: item
                    .get("autoinvoke")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                path: item
                    .get("path")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                id,
                name,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_skill_rows() {
        let value = json!({ "data": [
            { "id": "s1", "name": "技能一", "description": "说明", "autoinvoke": true, "path": "/p", "content": "" }
        ] });
        let rows = rows_from(&value);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "技能一");
        assert!(rows[0].autoinvoke);
    }
}
