//! 问询表单与权限应答：列出待处理项，提交后回会话页。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, Request, Response, StatusCode};
use serde_json::{json, Map, Value};

use crate::web::client::{self, UpstreamError};
use crate::web::page::query_url;
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::web::{csrf, forms, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 256 * 1024;
const ANSWER_MAX: usize = 100_000;

#[derive(Template)]
#[template(path = "forms.html")]
pub struct FormsPage {
    pub session_id: String,
    pub csrf: String,
    pub forms: Vec<FormView>,
    pub error: String,
    pub flash_ok: String,
    pub flash_err: String,
}

pub struct FormView {
    pub id: String,
    pub title: String,
    pub fields: Vec<FieldView>,
}

pub struct FieldView {
    pub name: String,
    pub title: String,
    pub description: String,
    pub kind: String,
    pub required: bool,
    pub placeholder: String,
    pub default_value: String,
    pub default_bool: bool,
    pub default_values: Vec<String>,
    pub hidden: bool,
    pub options: Vec<OptionView>,
    pub min: String,
    pub max: String,
}

pub struct OptionView {
    pub value: String,
    pub label: String,
}

#[derive(Template)]
#[template(path = "permissions.html")]
pub struct PermissionsPage {
    pub session_id: String,
    pub csrf: String,
    pub rows: Vec<PermissionView>,
    pub error: String,
    pub flash_ok: String,
    pub flash_err: String,
}

pub struct PermissionView {
    pub id: String,
    pub action: String,
    pub resources: String,
    pub message: String,
}

pub async fn forms_page(state: &AppState, session_id: &str, query: &str, headers: &HeaderMap) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let (flash_ok, flash_err, forms, error) = fetch_forms(state, session_id, query).await;
    let token = crate::web::csrf_token(headers);
    let page = FormsPage {
        session_id: session_id.to_string(),
        csrf: token.value.clone(),
        forms,
        error,
        flash_ok,
        flash_err,
    };
    render_page(page, token, session_id)
}

async fn fetch_forms(
    state: &AppState,
    session_id: &str,
    query: &str,
) -> (String, String, Vec<FormView>, String) {
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    match client::get_json(state, &format!("/api/session/{session_id}/form"), &[]).await {
        Ok(value) => (flash_ok, flash_err, forms_from(&value), String::new()),
        Err(e) => (flash_ok, flash_err, Vec::new(), e.to_string()),
    }
}

pub async fn permissions_page(state: &AppState, session_id: &str, query: &str, headers: &HeaderMap) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let pairs = forms::parse_urlencoded(query.as_bytes());
    let flash_ok = crate::web::flash(&pairs, "ok").unwrap_or_default();
    let flash_err = crate::web::flash(&pairs, "err").unwrap_or_default();
    let (rows, error) = match client::get_json(
        state,
        &format!("/api/session/{session_id}/permission"),
        &[],
    )
    .await
    {
        Ok(value) => (permissions_from(&value), String::new()),
        Err(e) => (Vec::new(), e.to_string()),
    };
    let token = crate::web::csrf_token(headers);
    let page = PermissionsPage {
        session_id: session_id.to_string(),
        csrf: token.value.clone(),
        rows,
        error,
        flash_ok,
        flash_err,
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
            Some(&format!("/s/{session_id}/form")),
        ),
    }
}

pub async fn submit_form(state: &AppState, session_id: &str, req: Request<Body>) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let headers = req.headers().clone();
    let pairs = match read_pairs(req).await {
        Ok(pairs) => pairs,
        Err(response) => return response,
    };
    if !allowed(&headers, &pairs) {
        return forbidden(session_id, "form");
    }
    let form_id = forms::field(&pairs, "formID").unwrap_or("").trim();
    if !valid_form_id(form_id) {
        return redirect(&back(session_id, "form"), None, Some("表单 ID 不合法"));
    }
    let action = forms::field(&pairs, "action").unwrap_or("reply");
    let result = if action == "cancel" {
        client::send_json(
            state,
            reqwest::Method::DELETE,
            &format!("/api/session/{session_id}/form/{form_id}"),
            None,
        )
        .await
        .map(|_| "已取消表单".to_string())
        .map_err(|e| format!("取消失败：{e}"))
    } else {
        reply_form(state, session_id, form_id, &pairs).await
    };
    match result {
        Ok(message) => redirect(&back(session_id, "form"), Some(&message), None),
        Err(message) => redirect(&back(session_id, "form"), None, Some(&message)),
    }
}

async fn reply_form(
    state: &AppState,
    session_id: &str,
    form_id: &str,
    pairs: &[(String, String)],
) -> Result<String, String> {
    let detail = client::get_json(
        state,
        &format!("/api/session/{session_id}/form/{form_id}"),
        &[],
    )
    .await
    .map_err(|e| format!("读取表单失败：{e}"))?;
    let data = detail
        .get("data")
        .filter(|v| v.is_object())
        .ok_or_else(|| "读取表单失败：上游没有返回表单".to_string())?;
    let fields = data
        .get("fields")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "表单没有字段".to_string())?;
    let mut answer = Map::new();
    for field in fields {
        let Some(key) = field.get("key").and_then(|v| v.as_str()) else {
            continue;
        };
        let kind = field.get("type").and_then(|v| v.as_str()).unwrap_or("string");
        let required = field
            .get("required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let name = format!("f_{key}");
        let raw = forms::field(pairs, &name).unwrap_or("").trim();
        match kind {
            "boolean" => {
                let value = forms::field(pairs, &name).is_some();
                answer.insert(key.to_string(), json!(value));
            }
            "multiselect" => {
                let values: Vec<Value> = pairs
                    .iter()
                    .filter(|(k, _)| k == &name)
                    .map(|(_, v)| json!(v))
                    .collect();
                if required && values.is_empty() {
                    return Err(format!("请填写 {}", field_title(field, key)));
                }
                if !values.is_empty() {
                    answer.insert(key.to_string(), Value::Array(values));
                }
            }
            "external" => continue,
            "number" | "integer" => {
                if raw.is_empty() {
                    if required {
                        return Err(format!("请填写 {}", field_title(field, key)));
                    }
                    continue;
                }
                let number: f64 = raw
                    .parse()
                    .map_err(|_| format!("{} 必须是数字", field_title(field, key)))?;
                if kind == "integer" && number.fract() != 0.0 {
                    return Err(format!("{} 必须是整数", field_title(field, key)));
                }
                answer.insert(key.to_string(), json!(number));
            }
            _ => {
                if raw.is_empty() {
                    if required {
                        return Err(format!("请填写 {}", field_title(field, key)));
                    }
                    continue;
                }
                if raw.chars().count() > ANSWER_MAX {
                    return Err("回答过长".to_string());
                }
                answer.insert(key.to_string(), json!(raw));
            }
        }
    }
    client::send_json(
        state,
        reqwest::Method::POST,
        &format!("/api/session/{session_id}/form/{form_id}/reply"),
        Some(json!({ "answer": answer })),
    )
    .await
    .map_err(|e| format!("提交失败：{e}"))?;
    Ok("已提交表单".to_string())
}

pub async fn submit_permission(
    state: &AppState,
    session_id: &str,
    req: Request<Body>,
) -> Response<Body> {
    if !valid_session_id(session_id) {
        return not_found(session_id);
    }
    let headers = req.headers().clone();
    let pairs = match read_pairs(req).await {
        Ok(pairs) => pairs,
        Err(response) => return response,
    };
    if !allowed(&headers, &pairs) {
        return forbidden(session_id, "permission");
    }
    let request_id = forms::field(&pairs, "requestID").unwrap_or("").trim();
    if !valid_permission_id(request_id) {
        return redirect(&back(session_id, "permission"), None, Some("请求 ID 不合法"));
    }
    let decision = forms::field(&pairs, "decision").unwrap_or("");
    if !matches!(decision, "once" | "always" | "reject") {
        return redirect(&back(session_id, "permission"), None, Some("决定不合法"));
    }
    let body = json!({ "decision": decision });
    match client::send_json(
        state,
        reqwest::Method::POST,
        &format!("/api/session/{session_id}/permission/{request_id}/reply"),
        Some(body),
    )
    .await
    {
        Ok(_) => {
            let message = match decision {
                "once" => "已允许一次",
                "always" => "已始终允许",
                _ => "已拒绝",
            };
            redirect(&back(session_id, "permission"), Some(message), None)
        }
        Err(UpstreamError::Status(409, _)) => {
            redirect(&back(session_id, "permission"), None, Some("请求已处理"))
        }
        Err(e) => redirect(
            &back(session_id, "permission"),
            None,
            Some(&format!("应答失败：{e}")),
        ),
    }
}

async fn read_pairs(req: Request<Body>) -> Result<Vec<(String, String)>, Response<Body>> {
    let (_, body) = req.into_parts();
    let body = to_bytes(body, BODY_LIMIT).await.map_err(|_| {
        render::error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "请求体过大",
            "表单内容超过 256 KB。",
            None,
        )
    })?;
    Ok(forms::parse_urlencoded(&body))
}

fn allowed(headers: &HeaderMap, pairs: &[(String, String)]) -> bool {
    let token = forms::field(pairs, "csrf").unwrap_or("");
    let cookie = forms::cookie(headers, "ocs_csrf");
    same_origin(headers) && csrf::valid(cookie.as_deref(), token)
}

fn forms_from(value: &Value) -> Vec<FormView> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("(无标题)")
                .to_string();
            let fields = item
                .get("fields")
                .and_then(|v| v.as_array())
                .map(|list| list.iter().map(field_view).collect())
                .unwrap_or_default();
            Some(FormView { id, title, fields })
        })
        .collect()
}

fn field_view(field: &Value) -> FieldView {
    let key = field
        .get("key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let kind = field
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("string")
        .to_string();
    let default = field.get("default");
    FieldView {
        name: format!("f_{key}"),
        title: field
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(&key)
            .to_string(),
        description: field
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        required: field
            .get("required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        placeholder: field
            .get("placeholder")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        default_value: default
            .map(default_text)
            .unwrap_or_default(),
        default_bool: default.and_then(|v| v.as_bool()).unwrap_or(false),
        default_values: default
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        hidden: field.get("hidden").and_then(|v| v.as_bool()).unwrap_or(false),
        options: field
            .get("options")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|option| {
                        let value = option.get("value")?.as_str()?.to_string();
                        Some(OptionView {
                            label: option
                                .get("label")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&value)
                                .to_string(),
                            value,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        min: field.get("minimum").map(default_text).unwrap_or_default(),
        max: field.get("maximum").map(default_text).unwrap_or_default(),
        kind,
    }
}

fn permissions_from(value: &Value) -> Vec<PermissionView> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let id = item.get("id")?.as_str()?.to_string();
            let resources = item
                .get("resources")
                .and_then(|v| v.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .unwrap_or_default();
            Some(PermissionView {
                action: item
                    .get("action")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                resources,
                message: item
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                id,
            })
        })
        .collect()
}

/// 表单默认值与上下界既可能是字符串也可能是数字；`Infinity` / `NaN` 一律忽略。
fn default_text(value: &Value) -> String {
    match value {
        Value::String(text) if !matches!(text.as_str(), "Infinity" | "-Infinity" | "NaN") => {
            text.clone()
        }
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn field_title<'a>(field: &'a Value, key: &'a str) -> &'a str {
    field
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or(key)
}

pub fn valid_form_id(value: &str) -> bool {
    value.starts_with("frm_")
        && value.chars().count() > 4
        && value.chars().count() <= 200
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn valid_permission_id(value: &str) -> bool {
    value.starts_with("per")
        && value.chars().count() > 3
        && value.chars().count() <= 200
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn back(session_id: &str, kind: &str) -> String {
    format!("/s/{session_id}/{kind}")
}

fn render_page(page: FormsPage, token: crate::web::CsrfToken, session_id: &str) -> Response<Body> {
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
            Some(&format!("/s/{session_id}/form")),
        ),
    }
}

fn forbidden(session_id: &str, kind: &str) -> Response<Body> {
    render::error(
        StatusCode::FORBIDDEN,
        "请求被拒绝",
        "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
        Some(&back(session_id, kind)),
    )
}

fn redirect(path: &str, ok: Option<&str>, err: Option<&str>) -> Response<Body> {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(message) = ok {
        params.push(("ok", message));
    }
    if let Some(message) = err {
        params.push(("err", message));
    }
    let location = if params.is_empty() {
        path.to_string()
    } else {
        query_url(path, &params)
    };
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

    #[test]
    fn validates_ids() {
        assert!(valid_form_id("frm_abc-1"));
        assert!(!valid_form_id("frm_a/b"));
        assert!(valid_permission_id("per_1"));
        assert!(!valid_permission_id("per a"));
    }

    #[test]
    fn reads_form_fields() {
        let value = json!({ "data": [{
            "id": "frm_1",
            "title": "标题",
            "fields": [
                { "key": "name", "type": "string", "title": "名字", "required": true, "default": "x" },
                { "key": "ok", "type": "boolean", "default": true }
            ]
        }] });
        let forms = forms_from(&value);
        assert_eq!(forms.len(), 1);
        assert_eq!(forms[0].fields[0].name, "f_name");
        assert_eq!(forms[0].fields[0].default_value, "x");
        assert!(forms[0].fields[1].default_bool);
    }

    #[test]
    fn reads_numeric_defaults() {
        let value = json!({ "data": [{
            "id": "frm_2",
            "title": "数字",
            "fields": [
                { "key": "n", "type": "number", "default": 1.5, "minimum": 0, "maximum": 10 },
                { "key": "tag", "type": "multiselect", "options": [], "default": ["a"] }
            ]
        }] });
        let forms = forms_from(&value);
        assert_eq!(forms[0].fields[0].default_value, "1.5");
        assert_eq!(forms[0].fields[0].min, "0");
        assert_eq!(forms[0].fields[1].default_values, vec!["a".to_string()]);
    }

    #[test]
    fn reads_permissions() {
        let rows = permissions_from(&json!({ "data": [{
            "id": "per_1", "action": "bash", "resources": ["/tmp/a", "/tmp/b"], "message": "确认"
        }] }));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].resources.contains("/tmp/a"));
        assert_eq!(rows[0].message, "确认");
    }
}
