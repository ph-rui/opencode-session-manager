//! 会话输入：发送正文（可带附件）与执行服务端命令。

use axum::body::{to_bytes, Body};
use axum::http::header::{CONTENT_TYPE, LOCATION};
use axum::http::{Request, Response, StatusCode};
use bytes::Bytes;
use serde_json::{json, Value};

use crate::web::client::{self, UpstreamError};
use crate::web::page::query_url;
use crate::web::render;
use crate::web::sessions::valid_session_id;
use crate::web::{csrf, forms, same_origin};
use crate::AppState;

const BODY_LIMIT: usize = 1024 * 1024;
const TOTAL_UPLOAD: usize = 64 * 1024 * 1024;
const FILE_MAX: usize = 20 * 1024 * 1024;
const FILE_COUNT: usize = 10;
const TEXT_MAX: usize = 100_000;
const NAME_MAX: usize = 64;

#[derive(Default)]
struct Input {
    csrf: String,
    text: String,
    delivery: String,
    name: String,
    args: String,
    skills: Vec<String>,
    files: Vec<SavedFile>,
    next: String,
}

struct SavedFile {
    uri: String,
    name: String,
}

struct PendingFile {
    name: String,
    data: Bytes,
}

enum InputError {
    TooLarge,
    Bad(String),
}

pub async fn handle(
    state: &AppState,
    session_id: &str,
    action: &str,
    req: Request<Body>,
) -> Response<Body> {
    if !valid_session_id(session_id) || (action != "send" && action != "command") {
        return render::error(
            StatusCode::NOT_FOUND,
            "页面不存在",
            "未知的会话输入。",
            Some("/"),
        );
    }
    let headers = req.headers().clone();
    let (mut input, pending) = match read_input(req).await {
        Ok(input) => input,
        Err(InputError::TooLarge) => {
            return render::error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "请求体过大",
                "正文或附件超过上限。",
                Some(&format!("/s/{session_id}")),
            )
        }
        Err(InputError::Bad(message)) => {
            return render::error(
                StatusCode::BAD_REQUEST,
                "请求格式错误",
                &message,
                Some(&format!("/s/{session_id}")),
            )
        }
    };
    let cookie = forms::cookie(&headers, "ocs_csrf");
    if !same_origin(&headers) || !csrf::valid(cookie.as_deref(), &input.csrf) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some(&format!("/s/{session_id}")),
        );
    }
    for file in pending {
        match save_file(state, &file).await {
            Ok(saved) => input.files.push(saved),
            Err(InputError::Bad(message)) => {
                return render::error(
                    StatusCode::BAD_REQUEST,
                    "附件保存失败",
                    &message,
                    Some(&format!("/s/{session_id}")),
                )
            }
            Err(InputError::TooLarge) => {
                return render::error(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "请求体过大",
                    "附件超过上限。",
                    Some(&format!("/s/{session_id}")),
                )
            }
        }
    }

    let result = if action == "send" {
        send_prompt(state, session_id, &input).await
    } else {
        run_command(state, session_id, &input).await
    };
    let back = safe_next(&input.next, session_id);
    match result {
        Ok(message) => redirect(&back, Some(&message), None),
        Err(message) => redirect(&back, None, Some(&message)),
    }
}

/// 只接受本会话页面的相对地址；否则回到默认页。
fn safe_next(next: &str, session_id: &str) -> String {
    let default = format!("/s/{session_id}");
    let rest = match next.strip_prefix(&default) {
        Some(rest) => rest,
        None => return default,
    };
    if !rest.is_empty() && !rest.starts_with('?') && !rest.starts_with('#') {
        return default;
    }
    if rest.chars().any(|c| c.is_control() || c == '\\') {
        return default;
    }
    next.to_string()
}

async fn read_input(req: Request<Body>) -> Result<(Input, Vec<PendingFile>), InputError> {
    let content_type = req
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if content_type.starts_with("multipart/form-data") {
        read_multipart(req, &content_type).await
    } else {
        read_urlencoded(req).await.map(|input| (input, Vec::new()))
    }
}

async fn read_urlencoded(req: Request<Body>) -> Result<Input, InputError> {
    let body = to_bytes(req.into_body(), BODY_LIMIT)
        .await
        .map_err(|_| InputError::TooLarge)?;
    let pairs = forms::parse_urlencoded(&body);
    Ok(Input {
        csrf: forms::field(&pairs, "csrf").unwrap_or("").to_string(),
        text: forms::field(&pairs, "text").unwrap_or("").to_string(),
        delivery: forms::field(&pairs, "delivery").unwrap_or("").to_string(),
        name: forms::field(&pairs, "name").unwrap_or("").to_string(),
        args: forms::field(&pairs, "args").unwrap_or("").to_string(),
        skills: pairs
            .iter()
            .filter(|(key, _)| key == "skill")
            .map(|(_, value)| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect(),
        files: Vec::new(),
        next: forms::field(&pairs, "next").unwrap_or("").to_string(),
    })
}

async fn read_multipart(
    req: Request<Body>,
    content_type: &str,
) -> Result<(Input, Vec<PendingFile>), InputError> {
    let boundary = multer::parse_boundary(content_type)
        .map_err(|e| InputError::Bad(format!("multipart 头无效: {e}")))?;
    let stream = req.into_body().into_data_stream();
    let mut multipart = multer::Multipart::new(stream, boundary);
    let mut input = Input::default();
    let mut pending: Vec<PendingFile> = Vec::new();
    let mut total = 0usize;
    loop {
        let next = multipart.next_field().await;
        let Some(field) = next.map_err(|e| InputError::Bad(format!("解析 multipart 失败: {e}")))? else {
            break;
        };
        let name = field.name().unwrap_or("").to_string();
        let file_name = field.file_name().map(str::to_string);
        let data = field
            .bytes()
            .await
            .map_err(|e| InputError::Bad(format!("读取表单字段失败: {e}")))?;
        total += data.len();
        if total > TOTAL_UPLOAD + BODY_LIMIT {
            return Err(InputError::TooLarge);
        }
        match name.as_str() {
            "files" => {
                let Some(file_name) = file_name else {
                    continue;
                };
                if data.is_empty() {
                    continue;
                }
                if data.len() > FILE_MAX {
                    return Err(InputError::TooLarge);
                }
                if pending.len() >= FILE_COUNT {
                    return Err(InputError::Bad(format!(
                        "一次最多上传 {FILE_COUNT} 个附件"
                    )));
                }
                pending.push(PendingFile {
                    name: file_name,
                    data,
                });
            }
            "text" => input.text = String::from_utf8_lossy(&data).into_owned(),
            "delivery" => input.delivery = String::from_utf8_lossy(&data).into_owned(),
            "name" => input.name = String::from_utf8_lossy(&data).into_owned(),
            "args" => input.args = String::from_utf8_lossy(&data).into_owned(),
            "skill" => {
                let value = String::from_utf8_lossy(&data).trim().to_string();
                if !value.is_empty() {
                    input.skills.push(value);
                }
            }
            "csrf" => input.csrf = String::from_utf8_lossy(&data).into_owned(),
            "next" => input.next = String::from_utf8_lossy(&data).into_owned(),
            _ => {}
        }
    }
    Ok((input, pending))
}

async fn save_file(state: &AppState, file: &PendingFile) -> Result<SavedFile, InputError> {
    let safe = sanitize_name(&file.name);
    let token = csrf::new_token();
    let file_name = format!("{}-{}-{}", crate::now_ms(), &token[..12], safe);
    let path = state.upload_dir.join(&file_name);
    tokio::fs::write(&path, &file.data)
        .await
        .map_err(|e| InputError::Bad(format!("保存附件失败: {e}")))?;
    let absolute = tokio::fs::canonicalize(&path).await.unwrap_or(path);
    Ok(SavedFile {
        uri: format!("file://{}", absolute.display()),
        name: file.name.clone(),
    })
}

/// 技能 ID 由上游生成，这里只挡明显不合法的值。
pub fn valid_skill_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 200
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ':' || c == '.')
}

/// 附件文件名只留基名：去掉路径分隔与控制字符，前导点去掉，最长 120 字符。
fn sanitize_name(name: &str) -> String {
    let base = name
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or("file");
    let mut out = String::new();
    for c in base.chars() {
        if c.is_control() || c == '/' || c == '\\' {
            out.push('_');
        } else {
            out.push(c);
        }
    }
    let trimmed = out.trim_start_matches('.').trim();
    let mut safe: String = trimmed.chars().take(120).collect();
    if safe.is_empty() {
        safe = "file".to_string();
    }
    safe
}

async fn send_prompt(state: &AppState, session_id: &str, input: &Input) -> Result<String, String> {
    let text = input.text.trim();
    if text.is_empty() && input.files.is_empty() {
        return Err("正文与附件不能都为空".to_string());
    }
    if text.chars().count() > TEXT_MAX {
        return Err("正文过长".to_string());
    }
    let mut body = json!({ "text": text });
    if !input.files.is_empty() {
        let files: Vec<Value> = input
            .files
            .iter()
            .map(|file| json!({ "uri": file.uri, "name": file.name }))
            .collect();
        body["files"] = Value::Array(files);
    }
    if !input.skills.is_empty() {
        let mut skills: Vec<Value> = Vec::new();
        for skill in &input.skills {
            if !valid_skill_id(skill) {
                return Err("技能标识不合法".to_string());
            }
            if !skills.iter().any(|item| item.get("id").and_then(|v| v.as_str()) == Some(skill.as_str())) {
                skills.push(json!({ "id": skill }));
            }
        }
        if skills.len() > 20 {
            return Err("一次最多附加 20 个技能".to_string());
        }
        body["skills"] = Value::Array(skills);
    }
    if input.delivery == "steer" || input.delivery == "queue" {
        body["delivery"] = json!(input.delivery);
    }
    match client::send_json(
        state,
        reqwest::Method::POST,
        &format!("/api/session/{session_id}/prompt"),
        Some(body),
    )
    .await
    {
        Ok(value) => {
            let queued = value
                .get("data")
                .and_then(|d| d.get("delivery"))
                .and_then(|v| v.as_str())
                == Some("queue");
            Ok(if queued {
                "已排队，当前回合结束后执行".to_string()
            } else {
                "已发送".to_string()
            })
        }
        Err(UpstreamError::Status(409, _)) => Err("会话正忙，稍后再发".to_string()),
        Err(e) => Err(format!("发送失败：{e}")),
    }
}

async fn run_command(state: &AppState, session_id: &str, input: &Input) -> Result<String, String> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err("命令名不能为空".to_string());
    }
    if name.chars().count() > NAME_MAX
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("命令名只能包含字母、数字、连字符与下划线".to_string());
    }
    let text = input.args.trim();
    if text.chars().count() > TEXT_MAX {
        return Err("命令参数过长".to_string());
    }
    let body = json!({ "name": name, "text": text });
    client::send_json(
        state,
        reqwest::Method::POST,
        &format!("/api/session/{session_id}/command"),
        Some(body),
    )
    .await
    .map_err(|e| format!("命令失败：{e}"))?;
    Ok(format!("已执行 /{name}"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_attachment_names() {
        assert_eq!(sanitize_name("/tmp/a b.txt"), "a b.txt");
        assert_eq!(sanitize_name("..\\evil/../../x"), "x");
        assert_eq!(sanitize_name("a\u{7}b"), "a_b");
        assert_eq!(sanitize_name("..."), "file");
        assert_eq!(sanitize_name(""), "file");
        let long = "x".repeat(200);
        assert_eq!(sanitize_name(&long).chars().count(), 120);
    }

    #[test]
    fn next_url_stays_on_session_page() {
        assert_eq!(
            safe_next("/s/ses_a1?side=0&q=x", "ses_a1"),
            "/s/ses_a1?side=0&q=x"
        );
        assert_eq!(safe_next("/s/ses_a1", "ses_a1"), "/s/ses_a1");
        assert_eq!(safe_next("/s/ses_a1evil", "ses_a1"), "/s/ses_a1");
        assert_eq!(safe_next("https://evil.example/x", "ses_a1"), "/s/ses_a1");
        assert_eq!(safe_next("/s/ses_b1?x=1", "ses_a1"), "/s/ses_a1");
        assert_eq!(safe_next("//evil.example", "ses_a1"), "/s/ses_a1");
        assert_eq!(safe_next("/s/ses_a1?x=\\evil", "ses_a1"), "/s/ses_a1");
        assert_eq!(safe_next("", "ses_a1"), "/s/ses_a1");
    }

    #[test]
    fn rejects_unsafe_command_names() {
        for name in ["", "a b", "a/b", "a;b", "a\nb"] {
            let ok = !name.is_empty()
                && name.chars().count() <= NAME_MAX
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
            assert!(!ok, "{name:?}");
        }
        for name in ["compact", "undo-2", "x_y"] {
            assert!(name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        }
    }
}
