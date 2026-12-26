//! 新建会话：标题、目录、模型、智能体。创建成功后跳到新会话页。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{HeaderMap, Request, Response, StatusCode};
use serde_json::{json, Value};

use crate::web::client::{self, UpstreamError};
use crate::web::page::query_url;
use crate::web::pages::session::{agent_options, model_options, ModelOption};
use crate::web::{csrf, forms, render, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 64 * 1024;
const IMPORT_MAX: usize = 64 * 1024 * 1024;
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
    pub error: String,
}

pub async fn handle(state: &AppState, req: Request<Body>) -> Response<Body> {
    if req.method() == axum::http::Method::POST {
        return submit(state, req).await;
    }
    let query = req.uri().query().unwrap_or("").to_string();
    page(state, req.headers(), &query).await
}

async fn page(state: &AppState, headers: &HeaderMap, query: &str) -> Response<Body> {
    let (models_value, agents_value) = tokio::join!(
        client::get_json_stable(state, "/api/model", &[]),
        client::get_json_stable(state, "/api/agent", &[]),
    );
    let token = crate::web::csrf_token(headers);
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let page = NewPage {
        csrf: token.value.clone(),
        models: model_options(models_value.as_ref().ok()),
        agents: agent_options(agents_value.as_ref().ok()),
        title: String::new(),
        directory: String::new(),
        model_key: String::new(),
        agent: String::new(),
        error: crate::web::flash(&pairs, "err").unwrap_or_default(),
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

/// 导入本面板或上游导出的 JSON：{data:{info,messages}} 与 {info,messages} 两种都认。
/// 上游碰见重复 ID 会回 409，换一个 ID 重试，与旧版一致。
pub async fn import(state: &AppState, req: Request<Body>) -> Response<Body> {
    let headers = req.headers().clone();
    let content_type = headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !content_type.starts_with("multipart/form-data") {
        return import_error("请用表单上传 JSON 文件。");
    }
    if !same_origin(&headers) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some("/new"),
        );
    }
    let boundary = match multer::parse_boundary(&content_type) {
        Ok(boundary) => boundary,
        Err(e) => return import_error(&format!("multipart 头无效：{e}")),
    };
    let constraints = multer::Constraints::new().size_limit(
        multer::SizeLimit::new()
            .whole_stream((IMPORT_MAX + BODY_LIMIT) as u64)
            .per_field(BODY_LIMIT as u64)
            .for_field("file", IMPORT_MAX as u64),
    );
    let mut multipart = multer::Multipart::with_constraints(
        req.into_body().into_data_stream(),
        boundary,
        constraints,
    );
    let mut csrf_token = String::new();
    let mut directory = String::new();
    let mut file: Option<Vec<u8>> = None;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => return import_multipart_error(e),
        };
        let name = field.name().unwrap_or("").to_string();
        let is_file = field.file_name().is_some();
        let data = match field.bytes().await {
            Ok(data) => data,
            Err(e) => return import_multipart_error(e),
        };
        match name.as_str() {
            "csrf" => csrf_token = String::from_utf8_lossy(&data).into_owned(),
            "directory" => directory = String::from_utf8_lossy(&data).trim().to_string(),
            "file" if is_file => {
                if data.len() > IMPORT_MAX {
                    return import_error("文件超过 64 MB。");
                }
                file = Some(data.to_vec());
            }
            _ => {}
        }
    }
    let cookie = forms::cookie(&headers, "ocs_csrf");
    if !csrf::valid(cookie.as_deref(), &csrf_token) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some("/new"),
        );
    }
    let Some(bytes) = file else {
        return import_error("请选择要导入的 JSON 文件。");
    };
    if bytes.is_empty() {
        return import_error("请选择要导入的 JSON 文件。");
    }
    let payload: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(e) => return import_error(&format!("文件不是合法 JSON：{e}")),
    };
    let data = payload.get("data").unwrap_or(&payload);
    let Some(info) = data.get("info").filter(|v| v.is_object()) else {
        return import_error("文件缺少 info / messages 字段（需要本面板「导出」得到的 JSON）。");
    };
    let Some(messages) = data.get("messages").and_then(|v| v.as_array()) else {
        return import_error("文件缺少 info / messages 字段（需要本面板「导出」得到的 JSON）。");
    };
    if !directory.is_empty() && (!directory.starts_with('/') || directory.chars().count() > DIR_MAX) {
        return import_error("目标工程目录需要是绝对路径，且不超过 4096 个字符。");
    }
    let mut last_error = String::new();
    for _ in 0..3 {
        let mut new_info = info.clone();
        new_info["id"] = json!(new_session_id());
        let mut body = json!({ "info": new_info, "messages": messages });
        if !directory.is_empty() {
            body["location"] = json!({ "directory": directory });
        }
        match client::send_json(
            state,
            reqwest::Method::POST,
            "/api/experimental/session/import",
            Some(body),
        )
        .await
        {
            Ok(value) => {
                let Some(id) = value
                    .get("data")
                    .and_then(|d| d.get("id"))
                    .and_then(|v| v.as_str())
                    .filter(|v| crate::web::sessions::valid_session_id(v))
                else {
                    return import_error("上游没有返回导入后的会话 ID。");
                };
                return redirect(&query_url(&format!("/s/{id}"), &[("ok", "已导入会话")]));
            }
            Err(UpstreamError::Status(409, _)) => continue,
            Err(UpstreamError::Status(400, message)) => return import_error(&message),
            Err(e) => {
                last_error = e.to_string();
                break;
            }
        }
    }
    import_error(&format!(
        "导入失败：{}",
        if last_error.is_empty() {
            "ID 连续冲突".to_string()
        } else {
            last_error
        }
    ))
}

fn new_session_id() -> String {
    let mut bytes = [0u8; 24];
    let _ = getrandom::fill(&mut bytes);
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut id = String::from("ses_");
    for byte in bytes {
        id.push(ALPHABET[byte as usize % ALPHABET.len()] as char);
    }
    id
}

fn import_multipart_error(error: multer::Error) -> Response<Body> {
    match error {
        multer::Error::FieldSizeExceeded { .. } | multer::Error::StreamSizeExceeded { .. } => {
            import_error("上传内容超过大小上限。")
        }
        other => import_error(&format!("读取上传字段失败：{other}")),
    }
}

fn import_error(message: &str) -> Response<Body> {
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(
            LOCATION,
            query_url("/new", &[("err", message)]),
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_session_ids() {
        let id = new_session_id();
        assert!(id.starts_with("ses_"));
        assert_eq!(id.chars().count(), 28);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'));
        assert!(crate::web::sessions::valid_session_id(&id));
        assert_ne!(id, new_session_id());
    }
}
