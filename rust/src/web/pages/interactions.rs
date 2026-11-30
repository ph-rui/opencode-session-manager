//! 问询表单与权限应答：列出待处理项，提交后回会话页。

use askama::Template;
use axum::body::{to_bytes, Body};
use axum::http::header::LOCATION;
use axum::http::{HeaderMap, Request, Response, StatusCode};
use std::collections::HashMap;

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
    pub next: String,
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
    pub custom: bool,
    pub single: bool,
    pub url: String,
    pub url_ok: bool,
    pub input_type: String,
    pub min_len: String,
    pub max_len: String,
    pub pattern: String,
}

pub struct OptionView {
    pub value: String,
    pub label: String,
    pub description: String,
}

#[derive(Template)]
#[template(path = "permissions.html")]
pub struct PermissionsPage {
    pub session_id: String,
    pub csrf: String,
    pub next: String,
    pub rows: Vec<PermissionView>,
    pub error: String,
    pub flash_ok: String,
    pub flash_err: String,
}

pub struct PermissionView {
    pub id: String,
    pub action: String,
    pub tool: String,
    pub resources: Vec<String>,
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
        next: format!("/s/{session_id}/form"),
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
        next: format!("/s/{session_id}/permission"),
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
        let next = target(&pairs, session_id, "form");
        return redirect(&next, None, Some("表单 ID 不合法"));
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
    let next = target(&pairs, session_id, "form");
    match result {
        Ok(message) => redirect(&next, Some(&message), None),
        Err(message) => redirect(&next, None, Some(&message)),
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

    // 先按字段把原始值读出来（含 inactive 字段），用于 when 条件求值。
    let raws: Vec<Option<Value>> = fields.iter().map(|f| raw_value(f, pairs)).collect();
    let mut raw_map: HashMap<&str, &Value> = HashMap::new();
    for (field, raw) in fields.iter().zip(raws.iter()) {
        if let (Some(key), Some(value)) = (field.get("key").and_then(|v| v.as_str()), raw) {
            raw_map.insert(key, value);
        }
    }

    let mut answer = Map::new();
    for (field, raw) in fields.iter().zip(raws.iter()) {
        let Some(key) = field.get("key").and_then(|v| v.as_str()) else {
            continue;
        };
        // when 不满足的字段与旧版一致：不提交、也不校验。
        if !field_active(field, &raw_map) {
            continue;
        }
        let kind = field.get("type").and_then(|v| v.as_str()).unwrap_or("string");
        let required = field
            .get("required")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let title = field_title(field, key);
        match kind {
            "boolean" => {
                let value = raw.as_ref().and_then(|v| v.as_bool()).unwrap_or(false);
                answer.insert(key.to_string(), json!(value));
            }
            "external" => {
                if raw.as_ref().and_then(|v| v.as_bool()) != Some(true) {
                    return Err("请先打开授权页面并勾选「我已完成授权」".to_string());
                }
                answer.insert(key.to_string(), json!(true));
            }
            "multiselect" => {
                let mut values: Vec<Value> = raw
                    .as_ref()
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let mut seen = std::collections::HashSet::new();
                values.retain(|v| seen.insert(v.to_string()));
                if values.is_empty() {
                    if required {
                        return Err(format!("{title}：请至少选择一项"));
                    }
                    continue;
                }
                if let Some(min) = field.get("minItems").and_then(|v| v.as_u64()) {
                    if (values.len() as u64) < min {
                        return Err(format!("{title}：至少选 {min} 项"));
                    }
                }
                if let Some(max) = field.get("maxItems").and_then(|v| v.as_u64()) {
                    if (values.len() as u64) > max {
                        return Err(format!("{title}：最多选 {max} 项"));
                    }
                }
                if field.get("custom").and_then(|v| v.as_bool()) != Some(true) {
                    if let Some(options) = field.get("options").and_then(|v| v.as_array()) {
                        for value in &values {
                            if !options.iter().any(|o| o.get("value") == Some(value)) {
                                return Err(format!("{title}：不可选项 {}", text_of(value)));
                            }
                        }
                    }
                }
                answer.insert(key.to_string(), Value::Array(values));
            }
            "number" | "integer" => {
                let Some(raw) = raw else {
                    if required {
                        return Err(format!("{title}：此项必填"));
                    }
                    continue;
                };
                let Some(number) = raw.as_f64() else {
                    return Err(format!("{title}：应为数字"));
                };
                if kind == "integer" && number.fract() != 0.0 {
                    return Err(format!("{title}：应为整数"));
                }
                if let Some(min) = field.get("minimum").and_then(|v| v.as_f64()) {
                    if number < min {
                        return Err(format!("{title}：不得小于 {}", default_text(&json!(min))));
                    }
                }
                if let Some(max) = field.get("maximum").and_then(|v| v.as_f64()) {
                    if number > max {
                        return Err(format!("{title}：不得大于 {}", default_text(&json!(max))));
                    }
                }
                answer.insert(key.to_string(), json!(number));
            }
            _ => {
                let Some(raw) = raw else {
                    if required {
                        return Err(format!("{title}：此项必填"));
                    }
                    continue;
                };
                let text = raw.as_str().unwrap_or("").to_string();
                if text.chars().count() > ANSWER_MAX {
                    return Err("回答过长".to_string());
                }
                if let Some(min) = field.get("minLength").and_then(|v| v.as_u64()) {
                    if (text.chars().count() as u64) < min {
                        return Err(format!("{title}：至少 {min} 个字符"));
                    }
                }
                if let Some(max) = field.get("maxLength").and_then(|v| v.as_u64()) {
                    if (text.chars().count() as u64) > max {
                        return Err(format!("{title}：最多 {max} 个字符"));
                    }
                }
                let custom = field.get("custom").and_then(|v| v.as_bool()).unwrap_or(false);
                if !custom {
                    if let Some(options) = field.get("options").and_then(|v| v.as_array()) {
                        if !options.is_empty()
                            && !options
                                .iter()
                                .any(|o| o.get("value").and_then(|v| v.as_str()) == Some(text.as_str()))
                        {
                            return Err(format!("{title}：请选择可选值"));
                        }
                    }
                }
                answer.insert(key.to_string(), json!(text));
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
    let next = target(&pairs, session_id, "permission");
    let request_id = forms::field(&pairs, "requestID").unwrap_or("").trim();
    if !valid_permission_id(request_id) {
        return redirect(&next, None, Some("请求 ID 不合法"));
    }
    let decision = forms::field(&pairs, "decision").unwrap_or("");
    if !matches!(decision, "once" | "always" | "reject") {
        return redirect(&next, None, Some("决定不合法"));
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
            redirect(&next, Some(message), None)
        }
        Err(UpstreamError::Status(409, _)) => {
            redirect(&next, None, Some("请求已处理"))
        }
        Err(e) => redirect(&next, None, Some(&format!("应答失败：{e}"))),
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

/// 上游会连同已处理的表单一并返回；会话页只画还在等待回答的。
pub fn forms_from(value: &Value) -> Vec<FormView> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    list.iter()
        .filter(|item| {
            item.get("state")
                .and_then(|s| s.get("status"))
                .and_then(|v| v.as_str())
                .map(|status| status == "pending")
                .unwrap_or(true)
        })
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
    let url = field
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // 标题兜底与旧版 fldLabel 一致：external 没有标题时显示授权地址。
    let title = field
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_else(|| {
            if kind == "external" && !url.is_empty() {
                url.clone()
            } else {
                key.clone()
            }
        });
    FieldView {
        name: format!("f_{key}"),
        title,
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
        default_values: match default {
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
            Some(Value::String(text)) if !text.is_empty() => vec![text.clone()],
            _ => Vec::new(),
        },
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
                            description: option
                                .get("description")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string(),
                            value,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default(),
        min: field.get("minimum").map(default_text).unwrap_or_default(),
        max: field.get("maximum").map(default_text).unwrap_or_default(),
        custom: field.get("custom").and_then(|v| v.as_bool()).unwrap_or(false),
        single: field.get("maxItems").and_then(|v| v.as_u64()) == Some(1),
        url: url.clone(),
        url_ok: {
            let lower = url.trim().to_ascii_lowercase();
            lower.starts_with("http://") || lower.starts_with("https://")
        },
        input_type: match field.get("format").and_then(|v| v.as_str()) {
            Some("email") => "email",
            Some("uri") => "url",
            Some("date") => "date",
            Some("date-time") => "datetime-local",
            _ => "text",
        }
        .to_string(),
        min_len: field.get("minLength").map(default_text).unwrap_or_default(),
        max_len: field.get("maxLength").map(default_text).unwrap_or_default(),
        pattern: field
            .get("pattern")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        kind,
    }
}

/// 待应答内容的摘要；页面与轮询端点用同一份原始 JSON 计算。
pub fn asks_hash(forms: &Value, perms: &Value) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    forms.to_string().hash(&mut hasher);
    perms.to_string().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub fn permissions_from(value: &Value) -> Vec<PermissionView> {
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
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let tool = item
                .get("source")
                .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("tool"))
                .and_then(|v| v.get("id"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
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
                tool,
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

/// 读取字段的原始值（不校验）：布尔与 external 一律给出布尔，数字尝试转成数值，
/// 多选给出数组，其余给出字符串；空值给 None。
fn raw_value(field: &Value, pairs: &[(String, String)]) -> Option<Value> {
    let key = field.get("key")?.as_str()?;
    let kind = field.get("type").and_then(|v| v.as_str()).unwrap_or("string");
    let name = format!("f_{key}");
    match kind {
        "boolean" => Some(json!(forms::field(pairs, &name).is_some())),
        "external" => {
            let checked = forms::field(pairs, &name).is_some();
            if checked {
                Some(json!(true))
            } else {
                None
            }
        }
        "multiselect" => {
            let values: Vec<Value> = pairs
                .iter()
                .filter(|(k, _)| k == &name)
                .map(|(_, v)| json!(v))
                .collect();
            if values.is_empty() {
                None
            } else {
                Some(Value::Array(values))
            }
        }
        "number" | "integer" => {
            let text = forms::field(pairs, &name).unwrap_or("").trim();
            if text.is_empty() {
                None
            } else {
                Some(
                    text.parse::<f64>()
                        .map(|n| json!(n))
                        .unwrap_or_else(|_| json!(text)),
                )
            }
        }
        _ => {
            let text = forms::field(pairs, &name).unwrap_or("").trim();
            if text.is_empty() {
                None
            } else {
                Some(json!(text))
            }
        }
    }
}

/// 与旧版 fldActive 等价的条件求值：when 全部满足才算激活。
fn field_active(field: &Value, values: &HashMap<&str, &Value>) -> bool {
    let Some(list) = field.get("when").and_then(|v| v.as_array()) else {
        return true;
    };
    list.iter().all(|cond| {
        let Some(key) = cond.get("key").and_then(|v| v.as_str()) else {
            return true;
        };
        let Some(value) = values.get(key) else {
            return false;
        };
        let value = *value;
        let expected = cond.get("value");
        let eq = match value {
            Value::Array(list) => expected
                .map(|e| list.iter().any(|item| item == e || text_of(item) == text_of(e)))
                .unwrap_or(false),
            other => expected
                .map(|e| other == e || text_of(other) == text_of(e))
                .unwrap_or(false),
        };
        if cond.get("op").and_then(|v| v.as_str()) == Some("ne") {
            !eq
        } else {
            eq
        }
    })
}

/// 条件里的值可能是 true / 1 / "1"，比较前统一成文本。
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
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

/// 表单页与会话页共用同一套提交端点；`next` 决定回哪一页。
fn target(pairs: &[(String, String)], session_id: &str, kind: &str) -> String {
    let prefix = format!("/s/{session_id}");
    forms::field(pairs, "next")
        .map(str::trim)
        .filter(|value| {
            *value == prefix
                || value
                    .strip_prefix(prefix.as_str())
                    .map(|rest| rest.starts_with('/') || rest.starts_with('?'))
                    .unwrap_or(false)
        })
        .map(str::to_string)
        .unwrap_or_else(|| back(session_id, kind))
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
    fn reads_conditional_and_option_fields() {
        let value = json!({ "data": [{
            "id": "frm_3",
            "title": "条件",
            "fields": [
                { "key": "t", "type": "string", "title": "类型", "default": "x",
                  "options": [{ "value": "x", "label": "X", "description": "说明" }], "custom": true },
                { "key": "y", "type": "string", "when": [{ "key": "t", "op": "eq", "value": "x" }] }
            ]
        }] });
        let forms = forms_from(&value);
        let field = &forms[0].fields[0];
        assert_eq!(field.options[0].description, "说明");
        assert!(field.custom);
        assert!(field.single == false);
    }

    #[test]
    fn evaluates_when_conditions() {
        let field = json!({ "key": "b", "when": [{ "key": "a", "op": "eq", "value": "x" }] });
        let hit = json!("x");
        let miss = json!("y");
        let mut map = HashMap::new();
        assert!(!field_active(&field, &map));
        map.insert("a", &hit);
        assert!(field_active(&field, &map));
        map.insert("a", &miss);
        assert!(!field_active(&field, &map));

        let multi = json!({ "key": "b", "when": [{ "key": "a", "op": "eq", "value": "x" }] });
        let list = json!(["y", "x"]);
        let mut map = HashMap::new();
        map.insert("a", &list);
        assert!(field_active(&multi, &map));
    }

    #[test]
    fn reads_raw_field_values() {
        let pairs = vec![
            ("f_tags".to_string(), "x".to_string()),
            ("f_tags".to_string(), "y".to_string()),
            ("f_n".to_string(), "2.5".to_string()),
            ("f_ok".to_string(), "1".to_string()),
        ];
        let tags = json!({ "key": "tags", "type": "multiselect" });
        assert_eq!(raw_value(&tags, &pairs), Some(json!(["x", "y"])));
        let n = json!({ "key": "n", "type": "number" });
        assert_eq!(raw_value(&n, &pairs), Some(json!(2.5)));
        let ok = json!({ "key": "ok", "type": "boolean" });
        assert_eq!(raw_value(&ok, &pairs), Some(json!(true)));
        let miss = json!({ "key": "none", "type": "string" });
        assert_eq!(raw_value(&miss, &pairs), None);
    }

    #[test]
    fn skips_answered_forms_and_hashes_stably() {
        let value = json!({ "data": [
            { "id": "frm_a", "title": "等待", "state": { "status": "pending" }, "fields": [] },
            { "id": "frm_b", "title": "已答", "state": { "status": "answered" }, "fields": [] }
        ] });
        let forms = forms_from(&value);
        assert_eq!(forms.len(), 1);
        assert_eq!(forms[0].id, "frm_a");

        let perms = json!({ "data": [] });
        let a = asks_hash(&value, &perms);
        let b = asks_hash(&value, &perms);
        assert_eq!(a, b);
        assert_ne!(a, asks_hash(&json!({ "data": [] }), &perms));
    }

    #[test]
    fn target_only_accepts_same_session() {
        let pairs = vec![
            ("next".to_string(), "/s/ses_a1?thinking=hide".to_string()),
        ];
        assert_eq!(target(&pairs, "ses_a1", "form"), "/s/ses_a1?thinking=hide");
        let evil = vec![("next".to_string(), "https://evil.example/".to_string())];
        assert_eq!(target(&evil, "ses_a1", "form"), "/s/ses_a1/form");
        let other = vec![("next".to_string(), "/s/ses_a2".to_string())];
        assert_eq!(target(&other, "ses_a1", "form"), "/s/ses_a1/form");
    }

    #[test]
    fn reads_permissions() {
        let rows = permissions_from(&json!({ "data": [{
            "id": "per_1", "action": "bash", "resources": ["/tmp/a", "/tmp/b"], "message": "确认"
        }] }));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].resources.iter().any(|r| r == "/tmp/a"));
        assert_eq!(rows[0].message, "确认");
    }
}
