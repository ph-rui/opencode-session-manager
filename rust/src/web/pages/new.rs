//! 新建会话：标题、目录、模型、智能体。创建成功后跳到新会话页。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, Request, Response, StatusCode};
use serde_json::json;

use crate::web::client::{self, UpstreamError};
use crate::web::page::query_url;
use crate::web::pages::session::{agent_options, model_options, ModelOption};
use crate::web::{csrf, forms, render, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 64 * 1024;
const TITLE_MAX: usize = 200;
const DIR_MAX: usize = 4096;

#[derive(Template)]
#[template(path = "new.html")]
pub struct NewPage {
    pub csrf: String,
    pub models: Vec<ModelOption>,
    pub agents: Vec<String>,
    pub title: String,
    pub directory: String,
    pub model_key: String,
    pub agent: String,
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    if req.method() == axum::http::Method::POST {
        return submit(state, req).await;
    }
    page(state, req.headers()).await
}

async fn page(state: &AppState, headers: &HeaderMap) -> Response<Body> {
    let (models_value, agents_value) = tokio::join!(
        client::get_json(state, "/api/model", &[]),
        client::get_json(state, "/api/agent", &[]),
    );
    let token = crate::web::csrf_token(headers);
    let page = NewPage {
        csrf: token.value.clone(),
        models: model_options(models_value.as_ref().ok()),
        agents: agent_options(agents_value.as_ref().ok()),
        title: String::new(),
        directory: String::new(),
        model_key: String::new(),
        agent: String::new(),
    };
    respond(page, token, StatusCode::OK)
}

async fn submit(state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let (_, body) = req.into_parts();
    let body = match to_bytes(body, BODY_LIMIT).await {
        Ok(body) => body,
        Err(_) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "表单内容超过 64 KB。",
                Some("/new"),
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
            Some("/new"),
        );
    }
    let title = forms::field(&pairs, "title").unwrap_or("").trim();
    let directory = forms::field(&pairs, "directory").unwrap_or("").trim();
    let agent = forms::field(&pairs, "agent").unwrap_or("").trim();
    let model = forms::field(&pairs, "model").unwrap_or("").trim();
    let fail = |message: &str| {
        render::error(StatusCode::BAD_REQUEST, "无法创建会话", message, Some("/new"))
    };
    if !directory.starts_with('/') || directory.chars().count() > DIR_MAX {
        return fail("目录必须是绝对路径且不超过 4096 个字符。");
    }
    if title.chars().count() > TITLE_MAX {
        return fail("标题不能超过 200 个字符。");
    }
    if !agent.is_empty() && !crate::web::pages::actions::valid_agent_id(agent) {
        return fail("智能体标识不合法。");
    }
    let mut request = json!({ "location": { "directory": directory } });
    if !title.is_empty() {
        request["title"] = json!(title);
    }
    if !agent.is_empty() {
        request["agent"] = json!(agent);
    }
    if !model.is_empty() {
        let Some((provider, id)) = model.split_once('/') else {
            return fail("模型标识不合法。");
        };
        request["model"] = json!({ "providerID": provider, "id": id });
    }
    match client::send_json(state, reqwest::Method::POST, "/api/session", Some(request)).await {
        Ok(value) => {
            let Some(id) = value
                .get("data")
                .and_then(|d| d.get("id"))
                .and_then(|v| v.as_str())
                .filter(|v| crate::web::sessions::valid_session_id(v))
            else {
                return render::error(
                    StatusCode::BAD_GATEWAY,
                    "创建失败",
                    "上游没有返回新会话 ID。",
                    Some("/new"),
                );
            };
            let location = query_url(&format!("/s/{id}"), &[("ok", "已创建会话")]);
            redirect(&location)
        }
        Err(UpstreamError::Status(400, message)) => {
            render::error(StatusCode::BAD_REQUEST, "创建失败", &message, Some("/new"))
        }
        Err(e) => render::error(
            StatusCode::BAD_GATEWAY,
            "创建失败",
            &e.to_string(),
            Some("/new"),
        ),
    }
}

fn respond(
    page: NewPage,
    token: crate::web::CsrfToken,
    status: StatusCode,
) -> Response<Body> {
    match page.render() {
        Ok(html) => {
            let cookies = if token.set_cookie {
                vec![crate::web::csrf_cookie(&token.value)]
            } else {
                Vec::new()
            };
            render::page_with_cookies(status, html, &cookies)
        }
        Err(e) => render::error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "模板渲染失败",
            &e.to_string(),
            Some("/new"),
        ),
    }
}

fn redirect(location: &str) -> Response<Body> {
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
