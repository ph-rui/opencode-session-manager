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

/// 请求体上限。正文走 `application/x-www-form-urlencoded` 时每个字节会膨胀成
/// `%XX`，留出三倍以上余量；旧版的 1 MB 会拦住几十万字的粘贴。
const BODY_LIMIT: usize = 32 * 1024 * 1024;
const TOTAL_UPLOAD: usize = 64 * 1024 * 1024;
const FILE_MAX: usize = 20 * 1024 * 1024;
const FILE_COUNT: usize = 10;
/// 正文上限，与 JS 版一样远离日常粘贴量；按字符计，200 万字符最坏 URL 编码后
/// 约 24 MB，仍在 `BODY_LIMIT` 以内。
const TEXT_MAX: usize = 2_000_000;
const NAME_MAX: usize = 64;
/// 一次消息里最多带多少个 `@` 文件引用。
const MENTION_COUNT: usize = 20;
const MENTION_PATH_MAX: usize = 200;
const MENTION_ABS_MAX: usize = 4096;

#[derive(Default)]
struct Input {
    csrf: String,
    text: String,
    delivery: String,
    name: String,
    args: String,
    skills: Vec<String>,
    files: Vec<SavedFile>,
    /// 输入区补全确认过的 `@` 引用，JSON 数组 `[{path, abs}]`；未确认的不在这里。
    mentions: String,
    next: String,
    /// 浏览器生成的待发送消息标识；作为上游 prompt 的幂等 ID，回跳时带回实际 ID。
    msg_id: String,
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
    if !same_origin(&headers) {
        return render::error(
            StatusCode::FORBIDDEN,
            "请求被拒绝",
            "同源校验或 CSRF 令牌无效。请返回上一页重新提交。",
            Some(&format!("/s/{session_id}")),
        );
    }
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
    if !csrf::valid(cookie.as_deref(), &input.csrf) {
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
        run_command(state, session_id, &input)
            .await
            .map(|message| (message, None))
    };
    let back = safe_next(&input.next, session_id);
    match result {
        Ok((message, mid)) => redirect(&back, Some(&message), None, mid.as_deref()),
        Err(message) => redirect(&back, None, Some(&message), None),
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
        mentions: forms::field(&pairs, "mentions").unwrap_or("").to_string(),
        next: forms::field(&pairs, "next").unwrap_or("").to_string(),
        msg_id: forms::field(&pairs, "msg_id").unwrap_or("").to_string(),
    })
}

async fn read_multipart(
    req: Request<Body>,
    content_type: &str,
) -> Result<(Input, Vec<PendingFile>), InputError> {
    let boundary = multer::parse_boundary(content_type)
        .map_err(|e| InputError::Bad(format!("multipart 头无效: {e}")))?;
    let constraints = multer::Constraints::new().size_limit(
        multer::SizeLimit::new()
            .whole_stream((TOTAL_UPLOAD + BODY_LIMIT) as u64)
            .per_field(BODY_LIMIT as u64)
            .for_field("files", FILE_MAX as u64),
    );
    let stream = req.into_body().into_data_stream();
    let mut multipart = multer::Multipart::with_constraints(stream, boundary, constraints);
    let mut input = Input::default();
    let mut pending: Vec<PendingFile> = Vec::new();
    let mut total = 0usize;
    loop {
        let next = multipart.next_field().await;
        let field = match next {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => return Err(map_multipart_error(e, "解析 multipart 失败")),
        };
        let name = field.name().unwrap_or("").to_string();
        let file_name = field.file_name().map(str::to_string);
        let data = field
            .bytes()
            .await
            .map_err(|e| map_multipart_error(e, "读取表单字段失败"))?;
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
            "mentions" => input.mentions = String::from_utf8_lossy(&data).into_owned(),
            "skill" => {
                let value = String::from_utf8_lossy(&data).trim().to_string();
                if !value.is_empty() {
                    input.skills.push(value);
                }
            }
            "csrf" => input.csrf = String::from_utf8_lossy(&data).into_owned(),
            "next" => input.next = String::from_utf8_lossy(&data).into_owned(),
            "msg_id" => input.msg_id = String::from_utf8_lossy(&data).into_owned(),
            _ => {}
        }
    }
    Ok((input, pending))
}

fn map_multipart_error(error: multer::Error, context: &str) -> InputError {
    match error {
        multer::Error::FieldSizeExceeded { .. } | multer::Error::StreamSizeExceeded { .. } => {
            InputError::TooLarge
        }
        other => InputError::Bad(format!("{context}: {other}")),
    }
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

async fn send_prompt(
    state: &AppState,
    session_id: &str,
    input: &Input,
) -> Result<(String, Option<String>), String> {
    let text = input.text.trim();
    if text.is_empty() && input.files.is_empty() {
        return Err("正文与附件不能都为空".to_string());
    }
    if text.chars().count() > TEXT_MAX {
        return Err("正文过长".to_string());
    }
    let mut body = json!({ "text": text });
    let mentions = resolve_mentions(text, &input.mentions)?;
    let mut files: Vec<Value> = input
        .files
        .iter()
        .map(|file| json!({ "uri": file.uri, "name": file.name }))
        .collect();
    files.extend(mentions);
    if !input.skills.is_empty() {
        let mut ids: Vec<String> = Vec::new();
        for skill in &input.skills {
            if !valid_skill_id(skill) {
                return Err("技能标识不合法".to_string());
            }
            if !ids.iter().any(|id| id == skill) {
                ids.push(skill.clone());
            }
        }
        if ids.len() > 20 {
            return Err("一次最多附加 20 个技能".to_string());
        }
        let skills = resolve_skills(text, &ids);
        if !skills.is_empty() {
            // 同名时技能优先：正文里的 `@id` 只进 skills[]，不再当文件引用发一次。
            let texts: Vec<String> = skills
                .iter()
                .filter_map(|item| item["mention"]["text"].as_str().map(str::to_string))
                .collect();
            files.retain(|file| {
                file["mention"]["text"]
                    .as_str()
                    .map(|text| !texts.iter().any(|t| t == text))
                    .unwrap_or(true)
            });
            body["skills"] = Value::Array(skills);
        }
    }
    if !files.is_empty() {
        body["files"] = Value::Array(files);
    }
    if input.delivery == "steer" || input.delivery == "queue" {
        body["delivery"] = json!(input.delivery);
    }
    if !input.msg_id.is_empty() {
        if !valid_message_id(&input.msg_id) {
            return Err("消息标识不合法".to_string());
        }
        body["id"] = json!(input.msg_id);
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
            let mid = value
                .get("data")
                .and_then(|d| d.get("id"))
                .and_then(|v| v.as_str())
                .filter(|id| valid_message_id(id))
                .map(str::to_string)
                .or_else(|| {
                    (!input.msg_id.is_empty()).then(|| input.msg_id.clone())
                });
            let message = if queued {
                "已排队，当前回合结束后执行".to_string()
            } else {
                "已发送".to_string()
            };
            Ok((message, mid))
        }
        Err(UpstreamError::Status(409, _)) => Err("会话正忙，稍后再发".to_string()),
        Err(e) => Err(format!("发送失败：{e}")),
    }
}

/// 把「补全确认过」的 `@相对路径` 转成上游的 `files[]` 条目。
///
/// 只认输入区里实际确认过的路径：正文里手打一个没走补全的 `@路径` 不会变成附件，
/// 与 JS 版和 TUI 的「@ 是补全入口」一致。偏移是 UTF-16 下标，和 JS 版相同。
fn resolve_mentions(text: &str, raw: &str) -> Result<Vec<Value>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let parsed: Value =
        serde_json::from_str(raw).map_err(|_| "引用格式不合法".to_string())?;
    let items = parsed
        .as_array()
        .ok_or_else(|| "引用格式不合法".to_string())?;
    if items.len() > MENTION_COUNT {
        return Err(format!("一次最多引用 {MENTION_COUNT} 个文件"));
    }
    let mut refs: Vec<(&str, &str)> = Vec::new();
    for item in items {
        let path = item
            .get("path")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "引用缺少路径".to_string())?;
        let abs = item
            .get("abs")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "引用缺少绝对路径".to_string())?;
        if !valid_mention(path, abs) {
            return Err("引用路径不合法".to_string());
        }
        refs.push((path, abs));
    }
    // 长路径优先，避免 `a/b` 被同表的 `b` 抢先匹配。
    refs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

    let mut out: Vec<Value> = Vec::new();
    let mut u16_pos: u32 = 0;
    for (byte, ch) in text.char_indices() {
        if ch == '@' {
            let after = byte + 1;
            for (path, abs) in &refs {
                if !text[after..].starts_with(path) {
                    continue;
                }
                let tail = text[after + path.len()..].chars().next();
                if !tail.map_or(true, mention_tail) {
                    continue;
                }
                let name = path.rsplit('/').next().unwrap_or(path);
                let start = u16_pos;
                let end = start + 1 + path.encode_utf16().count() as u32;
                out.push(json!({
                    "uri": format!("file://{abs}"),
                    "name": name,
                    "mention": {
                        "start": start,
                        "end": end,
                        "text": format!("@{path}"),
                    },
                }));
                break;
            }
        }
        u16_pos += ch.len_utf16() as u32;
    }
    Ok(out)
}

/// 把 `/skills` 面板选过的技能按正文里的 `@id` 转成上游 `skills[]` 条目。
///
/// 只认正文里仍然存在的 `@id`：选过之后把那段删掉就不再发送。`mention` 偏移是
/// UTF-16 下标，与 JS 版 `resolveSkills` 一致；同名文件引用在调用方被跳过。
fn resolve_skills(text: &str, ids: &[String]) -> Vec<Value> {
    if ids.is_empty() {
        return Vec::new();
    }
    // 长 ID 优先，避免一个 ID 是另一个前缀时匹配错项。
    let mut keys: Vec<&str> = ids.iter().map(String::as_str).collect();
    keys.sort_by(|a, b| b.len().cmp(&a.len()));

    let mut out: Vec<Value> = Vec::new();
    let mut u16_pos: u32 = 0;
    for (byte, ch) in text.char_indices() {
        if ch == '@' {
            let after = byte + 1;
            for id in &keys {
                if !text[after..].starts_with(*id) {
                    continue;
                }
                let tail = text[after + id.len()..].chars().next();
                if !tail.map_or(true, mention_tail) {
                    continue;
                }
                if out
                    .iter()
                    .any(|item| item.get("id").and_then(|v| v.as_str()) == Some(*id))
                {
                    break;
                }
                let start = u16_pos;
                let end = start + 1 + id.encode_utf16().count() as u32;
                out.push(json!({
                    "id": id,
                    "mention": {
                        "start": start,
                        "end": end,
                        "text": format!("@{id}"),
                    },
                }));
                break;
            }
        }
        u16_pos += ch.len_utf16() as u32;
    }
    out
}

/// 路径后面允许紧跟的收尾字符，与 JS 版 `MENTION_TAIL` 一致。
fn mention_tail(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '，' | '。' | ',' | '.' | '、' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']'
                | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | '*'
        )
}

fn valid_mention(path: &str, abs: &str) -> bool {
    !path.is_empty()
        && path.chars().count() <= MENTION_PATH_MAX
        && !path.starts_with('/')
        && !path.chars().any(char::is_control)
        && abs.starts_with('/')
        && abs.chars().count() <= MENTION_ABS_MAX
        && !abs.chars().any(char::is_control)
        && abs.len() > path.len()
        && abs.ends_with(&format!("/{path}"))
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
    let mentions = resolve_mentions(text, &input.mentions)?;
    let mut files: Vec<Value> = input
        .files
        .iter()
        .map(|file| json!({ "uri": file.uri, "name": file.name }))
        .collect();
    files.extend(mentions);
    let mut body = json!({ "name": name, "text": text });
    if !files.is_empty() {
        body["files"] = Value::Array(files);
    }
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

/// 上游消息 ID 形如 `msg_...`；只做字符集与长度校验，与动作路由同一口径。
fn valid_message_id(value: &str) -> bool {
    value.len() > 4
        && value.starts_with("msg_")
        && value.chars().count() <= 120
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn redirect(
    path: &str,
    ok: Option<&str>,
    err: Option<&str>,
    mid: Option<&str>,
) -> Response<Body> {
    let mut params: Vec<(&str, &str)> = Vec::new();
    if let Some(message) = ok {
        params.push(("ok", message));
    }
    if let Some(message) = err {
        params.push(("err", message));
    }
    if let Some(message) = mid {
        params.push(("mid", message));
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
    fn validates_message_ids() {
        assert!(valid_message_id("msg_ocs_1700000000000_1"));
        assert!(valid_message_id("msg_abc-DEF_123"));
        for bad in [
            "",
            "msg_",
            "id_12345",
            "msg_含中文",
            "msg_a b",
            "msg_a/b",
            &format!("msg_{}", "x".repeat(120)),
        ] {
            assert!(!valid_message_id(bad), "{bad:?}");
        }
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
    fn resolves_confirmed_mentions() {
        let raw = r#"[{"path":"src/a.txt","abs":"/proj/a/src/a.txt"}]"#;
        let out = resolve_mentions("看 @src/a.txt，再改", raw).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["uri"], "file:///proj/a/src/a.txt");
        assert_eq!(out[0]["name"], "a.txt");
        assert_eq!(out[0]["mention"]["start"], 2);
        assert_eq!(out[0]["mention"]["end"], 12);
        assert_eq!(out[0]["mention"]["text"], "@src/a.txt");
        // 没走补全确认的路径不转。
        assert!(resolve_mentions("@other.txt", raw).unwrap().is_empty());
        // 正文里已经删掉的引用也不转。
        assert!(resolve_mentions("没有引用了", raw).unwrap().is_empty());
        // 路径后面紧跟正文（没有空格）时不认。
        assert!(resolve_mentions("@src/a.txtx", raw).unwrap().is_empty());
    }

    #[test]
    fn mention_offsets_are_utf16() {
        let raw = r#"[{"path":"a.txt","abs":"/proj/a.txt"}]"#;
        let out = resolve_mentions("🙂 @a.txt", raw).unwrap();
        assert_eq!(out[0]["mention"]["start"], 3);
        assert_eq!(out[0]["mention"]["end"], 9);
    }

    #[test]
    fn resolves_selected_skills() {
        let ids = vec!["sk1".to_string(), "sk2".to_string()];
        let out = resolve_skills("先用 @sk1，再用 @sk2 收尾", &ids);
        ck_skills(&out, &[("sk1", 3, 7), ("sk2", 11, 15)]);
        // 重复出现只发一次。
        let dup = resolve_skills("@sk1 和 @sk1", &ids);
        ck_skills(&dup, &[("sk1", 0, 4)]);
        // 没选过的、或后面紧跟正文的不认。
        assert!(resolve_skills("@sk3", &ids).is_empty());
        assert!(resolve_skills("@sk1x", &ids).is_empty());
        // 没出现在正文里的选中技能不发送。
        assert!(resolve_skills("正文没有引用", &ids).is_empty());
    }

    #[test]
    fn skill_offsets_are_utf16() {
        let ids = vec!["sk1".to_string()];
        let out = resolve_skills("🙂 @sk1", &ids);
        ck_skills(&out, &[("sk1", 3, 7)]);
    }

    fn ck_skills(out: &[Value], want: &[(&str, u32, u32)]) {
        let got: Vec<(&str, u32, u32)> = out
            .iter()
            .map(|item| {
                (
                    item["id"].as_str().unwrap_or(""),
                    item["mention"]["start"].as_u64().unwrap() as u32,
                    item["mention"]["end"].as_u64().unwrap() as u32,
                )
            })
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn longest_mention_path_wins() {
        let raw = r#"[{"path":"b","abs":"/p/b"},{"path":"a/b","abs":"/p/a/b"}]"#;
        let out = resolve_mentions("@a/b 末尾", raw).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["name"], "b");
        assert_eq!(out[0]["mention"]["text"], "@a/b");
    }

    #[test]
    fn rejects_bad_mentions() {
        assert!(resolve_mentions("x", "not json").is_err());
        assert!(resolve_mentions("x", r#"[{"path":"a"}]"#).is_err());
        assert!(resolve_mentions("x", r#"[{"path":"/a","abs":"/p/a"}]"#).is_err());
        assert!(resolve_mentions("x", r#"[{"path":"a","abs":"/p/b"}]"#).is_err());
        assert!(resolve_mentions("x", r#"[{"path":"a\nb","abs":"/p/a\nb"}]"#).is_err());
        let many: Vec<String> = (0..21)
            .map(|i| format!(r#"{{"path":"f{i}","abs":"/p/f{i}"}}"#))
            .collect();
        let raw = format!("[{}]", many.join(","));
        assert!(resolve_mentions("x", &raw).is_err());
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
