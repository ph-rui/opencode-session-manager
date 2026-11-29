//! 命令列表：只读展示服务端命令；执行仍在会话页。

use askama::Template;
use axum::body::Body;
use axum::http::{Response, StatusCode};
use serde_json::Value;

use crate::web::client;
use crate::web::render;
use crate::AppState;

#[derive(Template)]
#[template(path = "commands.html")]
pub struct CommandsPage {
    pub rows: Vec<Row>,
    pub error: String,
}

pub struct Row {
    pub name: String,
    pub description: String,
}

pub async fn handle(state: &AppState) -> Response<Body> {
    let (rows, error) = match client::get_json(state, "/api/command", &[]).await {
        Ok(value) => (rows_from(&value), String::new()),
        Err(e) => (Vec::new(), e.to_string()),
    };
    let page = CommandsPage { rows, error };
    match page.render() {
        Ok(html) => render::page(StatusCode::OK, html),
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/commands"),
        ),
    }
}

fn rows_from(value: &Value) -> Vec<Row> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            Some(Row {
                description: item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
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
    fn reads_command_rows() {
        let rows = rows_from(&json!({ "data": [{ "name": "compact", "description": "压缩" }] }));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "compact");
        assert_eq!(rows[0].description, "压缩");
    }
}
