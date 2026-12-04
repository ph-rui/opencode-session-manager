//! 消息 → 会话页 HTML。
//!
//! 会话页直接输出拼好的段落 HTML：旧版（`public/app.js` 的 `renderMessage`）就是按这套
//! 结构生成 DOM 的，这里逐项对上，才能共用同一份样式与断言。
//! 单条 part 页仍走下面的 `Block` / `part_from`。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use serde_json::Value;

use super::diff::{self, DiffMode, DiffView};
use super::markdown;

const TRUNCATE_CHARS: usize = 2000;
const TRUNCATE_TEXT_CHARS: usize = 12000;

/// `/api/model` 里会话用得到的部分：显示名与上下文上限。
pub struct ModelInfo {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub context: u64,
}

/// 会话页渲染需要的上下文。
pub struct RenderCtx<'a> {
    pub session_id: &'a str,
    pub directory: &'a str,
    pub home: &'a str,
    pub models: &'a [ModelInfo],
    pub now_ms: u64,
    pub mode: DiffMode,
    pub thinking_open: bool,
    /// 探索工具是否并成一组；关闭时每个工具单独一行，也不跨消息吸收。
    pub explore_group: bool,
}

pub struct MessageView {
    pub id: String,
    /// 外层类名：user / assistant / compaction / minor。
    pub kind: String,
    /// 段落内部 HTML（已转义，模板按 safe 输出）。
    pub body: String,
    /// 类名与正文的摘要；轮询时据此判断这条消息是否要重绘。
    pub hash: String,
    /// 创建时刻（epoch 毫秒）；页内时间线据此显示时刻并定位。
    pub created_ms: u64,
}

pub struct Block {
    pub kind: &'static str,
    pub html: String,
    pub name: String,
    #[allow(dead_code)]
    pub status: String,
    pub summary: String,
    pub input: String,
    pub output: String,
    pub error: String,
    #[allow(dead_code)]
    pub truncated: bool,
    #[allow(dead_code)]
    pub href: String,
    #[allow(dead_code)]
    pub children: Vec<Block>,
    pub diff: Option<DiffView>,
    pub code: String,
    pub code_path: String,
}

/* ----------------------------- 小工具 ----------------------------- */

fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn number(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(|v| v.as_u64())
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_size(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn human_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn fmt_dur(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    if ms < 1000 {
        return format!("{ms}ms");
    }
    if ms < 60_000 {
        return format!("{:.1}s", ms as f64 / 1000.0);
    }
    if ms < 3_600_000 {
        return format!("{}m {}s", ms / 60_000, (ms % 60_000) / 1000);
    }
    if ms < 86_400_000 {
        return format!("{}h {}m", ms / 3_600_000, (ms % 3_600_000) / 60_000);
    }
    format!("{}d {}h", ms / 86_400_000, (ms % 86_400_000) / 3_600_000)
}

fn titlecase(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = true;
    for ch in text.chars() {
        if start && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
        } else {
            out.push(ch);
        }
        start = !ch.is_alphanumeric() && ch != '_';
    }
    out
}

/// 路径缩写：会话目录下取相对路径，home 下取 `~/…`，其余原样。
fn abbrev_path(path: &str, directory: &str, home: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    if !path.starts_with('/') {
        return path.trim_start_matches("./").to_string();
    }
    let norm = |p: &str| {
        let mut out: Vec<&str> = Vec::new();
        for seg in p.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    out.pop();
                }
                _ => out.push(seg),
            }
        }
        format!("/{}", out.join("/"))
    };
    let abs = norm(path);
    if !directory.is_empty() {
        let base = norm(directory);
        if abs == base {
            return ".".to_string();
        }
        if let Some(rest) = abs.strip_prefix(&format!("{base}/")) {
            return rest.to_string();
        }
    }
    if !home.is_empty() {
        let base = norm(home);
        if abs == base {
            return "~".to_string();
        }
        if let Some(rest) = abs.strip_prefix(&format!("{base}/")) {
            return format!("~/{rest}");
        }
    }
    abs
}

fn b64_size(data: &str) -> u64 {
    if data.is_empty() {
        return 0;
    }
    let mut n = (data.len() as u64) * 3 / 4;
    if data.ends_with("==") {
        n = n.saturating_sub(2);
    } else if data.ends_with('=') {
        n = n.saturating_sub(1);
    }
    n
}

fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        return (text.to_string(), false);
    }
    (text.chars().take(max).collect(), true)
}

/* ----------------------------- 时间 / 用量 ----------------------------- */

#[derive(Clone, Copy, Default)]
struct Tokens {
    input: u64,
    output: u64,
    reasoning: u64,
    cache_read: u64,
    cache_write: u64,
}

impl Tokens {
    fn parse(value: &Value) -> Option<Tokens> {
        let t = value.get("tokens")?;
        if !t.is_object() {
            return None;
        }
        let cache = t.get("cache").cloned().unwrap_or(Value::Null);
        Some(Tokens {
            input: number(t, "input").unwrap_or(0),
            output: number(t, "output").unwrap_or(0),
            reasoning: number(t, "reasoning").unwrap_or(0),
            cache_read: number(&cache, "read").unwrap_or(0),
            cache_write: number(&cache, "write").unwrap_or(0),
        })
    }

    fn total(&self) -> u64 {
        self.input + self.output + self.reasoning + self.cache_read + self.cache_write
    }

    /// 会话行用的口径：只算 input + output。
    fn in_out(&self) -> u64 {
        self.input + self.output
    }
}

#[derive(Clone, Copy, Default)]
struct Times {
    created: u64,
    completed: Option<u64>,
    streamed: Option<u64>,
}

impl Times {
    fn parse(value: &Value) -> Times {
        let time = value.get("time").cloned().unwrap_or(Value::Null);
        Times {
            created: number(&time, "created").unwrap_or(0),
            completed: number(&time, "completed"),
            streamed: number(&time, "streamed"),
        }
    }
}

#[derive(Clone, Default, PartialEq)]
struct ModelRef {
    provider: String,
    id: String,
    variant: String,
}

impl ModelRef {
    fn parse(value: &Value) -> ModelRef {
        let model = value.get("model").cloned().unwrap_or(Value::Null);
        ModelRef {
            provider: field(&model, "providerID").to_string(),
            id: field(&model, "id").to_string(),
            variant: field(&model, "variant").to_string(),
        }
    }

    fn is_empty(&self) -> bool {
        self.provider.is_empty() && self.id.is_empty()
    }
}

fn model_display(model: &ModelRef, models: &[ModelInfo]) -> String {
    if model.is_empty() {
        return String::new();
    }
    if let Some(info) = models
        .iter()
        .find(|m| m.provider == model.provider && m.id == model.id)
    {
        if !info.name.is_empty() {
            return info.name.clone();
        }
    }
    if model.provider.is_empty() {
        model.id.clone()
    } else {
        format!("{}/{}", model.provider, model.id)
    }
}

fn message_type(message: &Value) -> &str {
    field(message, "type")
}

/* ----------------------------- 轮次与 Tokens 块 ----------------------------- */

struct Segment {
    steps: Vec<usize>,
    prev_cache: Option<PrevCache>,
}

#[derive(Clone)]
struct PrevCache {
    read: u64,
    model: ModelRef,
}

struct TurnInfo {
    closed: HashMap<String, Segment>,
    open: HashSet<String>,
}

fn has_token_usage(message: &Value) -> bool {
    Tokens::parse(message).map(|t| t.total() > 0).unwrap_or(false)
}

fn terminal(message: &Value) -> bool {
    let finish = field(message, "finish");
    let error = message.get("error").map(|v| !v.is_null()).unwrap_or(false);
    error || (!finish.is_empty() && finish != "tool-calls" && finish != "unknown")
}

/// 按轮摊平：`closed` 是收尾那步的消息 ID → 这一轮的步骤，`open` 是还没收轮的。
fn turn_info(raw: &[&Value], legacy: bool) -> TurnInfo {
    let mut closed = HashMap::new();
    let mut cur: Vec<usize> = Vec::new();
    let mut prev_cache: Option<PrevCache> = None;
    let flush = |cur: &mut Vec<usize>,
                 prev_cache: &mut Option<PrevCache>,
                 closed: &mut HashMap<String, Segment>| {
        if cur.is_empty() {
            return;
        }
        let steps: Vec<usize> = cur
            .iter()
            .copied()
            .filter(|i| has_token_usage(raw[*i]))
            .collect();
        if !steps.is_empty() {
            let last = *steps.last().unwrap();
            let id = field(raw[*cur.last().unwrap()], "id").to_string();
            closed.insert(
                id,
                Segment {
                    steps: steps.clone(),
                    prev_cache: prev_cache.clone(),
                },
            );
            let tokens = Tokens::parse(raw[last]).unwrap_or_default();
            *prev_cache = Some(PrevCache {
                read: tokens.cache_read,
                model: ModelRef::parse(raw[last]),
            });
        }
        cur.clear();
    };
    for (i, message) in raw.iter().enumerate() {
        let kind = message_type(message);
        if kind == "idle" {
            flush(&mut cur, &mut prev_cache, &mut closed);
            continue;
        }
        if kind == "compaction" && field(message, "status") == "completed" {
            prev_cache = None;
        }
        if kind != "assistant" {
            continue;
        }
        cur.push(i);
        if legacy && terminal(message) {
            flush(&mut cur, &mut prev_cache, &mut closed);
        }
    }
    let mut open = HashSet::new();
    for i in &cur {
        if Tokens::parse(raw[*i]).is_some() {
            open.insert(field(raw[*i], "id").to_string());
        }
    }
    TurnInfo { closed, open }
}

/// 本轮输入消息的下标（照 TUI 的 `turnStart`）。
fn turn_start(raw: &[&Value], end: usize, legacy: bool) -> Option<usize> {
    let mut input = None;
    let mut i = end;
    while i > 0 {
        i -= 1;
        let kind = message_type(raw[i]);
        if kind == "idle" {
            return input;
        }
        if kind != "user" && kind != "synthetic" {
            continue;
        }
        if legacy {
            return Some(i);
        }
        input = Some(i);
    }
    input
}

fn cache_reuse_drop(prev: &Option<PrevCache>, cur_model: &ModelRef, cur_read: u64) -> Option<u64> {
    let prev = prev.as_ref()?;
    if prev.model.provider != cur_model.provider
        || prev.model.id != cur_model.id
        || prev.model.variant != cur_model.variant
    {
        return None;
    }
    let drop = prev.read.saturating_sub(cur_read);
    if cur_model.provider == "openai" && (1024..=2048).contains(&drop) {
        return None;
    }
    if drop > 0 {
        Some(drop)
    } else {
        None
    }
}

/// Tokens 块（一行总览 + 逐步表，默认收起）。
fn token_block_html(raw: &[&Value], segment: &Segment) -> String {
    let mut prev = segment.prev_cache.clone();
    let mut rows = Vec::new();
    for i in &segment.steps {
        let tokens = Tokens::parse(raw[*i]).unwrap_or_default();
        let model = ModelRef::parse(raw[*i]);
        let drop = cache_reuse_drop(&prev, &model, tokens.cache_read);
        prev = Some(PrevCache {
            read: tokens.cache_read,
            model: model.clone(),
        });
        let finish = field(raw[*i], "finish");
        rows.push((
            if finish == "tool-calls" {
                "tool-call".to_string()
            } else if finish.is_empty() {
                "unknown".to_string()
            } else {
                finish.to_string()
            },
            tokens.total().saturating_sub(tokens.cache_read),
            tokens.cache_read,
            tokens.total(),
            drop,
        ));
    }
    if rows.is_empty() {
        return String::new();
    }
    let latest = rows.last().unwrap();
    let busts = rows.iter().filter(|r| r.4.is_some()).count();
    let n = rows.len();
    let mut html = String::from("<details class=\"tokblk\"><summary>");
    html.push_str("<span class=\"tokWord\">Tokens</span><span class=\"tokSum\">: ");
    html.push_str(&format!(
        "{} {} · latest: {} new · {} cached · {} total",
        n,
        if n == 1 { "step" } else { "steps" },
        thousands(latest.1),
        thousands(latest.2),
        thousands(latest.3)
    ));
    html.push_str("</span>");
    if busts > 0 {
        html.push_str(&format!(
            "<span class=\"tokBust\"> · ! {} likely cache {}</span>",
            busts,
            if busts == 1 { "bust" } else { "busts" }
        ));
    }
    html.push_str("</summary><table class=\"toktab\"><thead><tr><th>Step</th><th>New</th><th>Cached</th><th>Total</th></tr></thead><tbody>");
    for row in &rows {
        html.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
            esc(&row.0),
            thousands(row.1),
            thousands(row.2),
            thousands(row.3)
        ));
        if let Some(drop) = row.4 {
            html.push_str(&format!(
                "<tr class=\"tokDrop\"><td colspan=\"4\">! Likely cache bust: {} fewer cached tokens than the previous step</td></tr>",
                thousands(drop)
            ));
        }
    }
    html.push_str("</tbody></table></details>");
    html
}

/* ----------------------------- 助手脚注 ----------------------------- */

fn is_interrupted(message: &Value) -> bool {
    let Some(error) = message.get("error").filter(|v| v.is_object()) else {
        return false;
    };
    field(error, "type") == "aborted" || field(error, "message") == "Step interrupted"
}

fn error_message(message: &Value) -> String {
    let Some(error) = message.get("error").filter(|v| v.is_object()) else {
        return String::new();
    };
    let msg = field(error, "message");
    if msg.is_empty() {
        field(error, "type").to_string()
    } else {
        msg.to_string()
    }
}

fn footer_parts(
    message: &Value,
    index: usize,
    raw: &[&Value],
    legacy: bool,
    ctx: &RenderCtx<'_>,
) -> (String, String) {
    let interrupted = is_interrupted(message);
    let error = message.get("error").map(|v| !v.is_null()).unwrap_or(false);
    let retry = message.get("retry").filter(|v| v.is_object());
    let mut head = String::new();
    if error && !interrupted && retry.is_none() {
        head.push_str(&format!(
            "<div class=\"afErr\">Error: {}</div>",
            esc(&error_message(message))
        ));
    }
    if let Some(retry) = retry {
        let attempt = number(retry, "attempt").map(|v| v.to_string()).unwrap_or_default();
        let at = number(retry, "at").unwrap_or(0);
        let left = if at == 0 {
            0
        } else {
            at.saturating_sub(ctx.now_ms).div_ceil(1000)
        };
        let when = if left > 0 {
            format!("Retrying in {left}s")
        } else {
            "Retry due".to_string()
        };
        let mut line = format!(
            "<div class=\"afRetry\">⚠ <span class=\"afWhen\">{}</span> · attempt {}",
            esc(&when),
            esc(&attempt)
        );
        let retry_msg = retry
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if !retry_msg.is_empty() {
            line.push_str(" · ");
            line.push_str(&esc(retry_msg));
        }
        line.push_str("</div>");
        head.push_str(&line);
    }

    let times = Times::parse(message);
    let live = times.completed.is_none();
    if live {
        return (head, String::new());
    }
    let model = ModelRef::parse(message);
    let mut parts: Vec<String> = Vec::new();
    let agent = titlecase(field(message, "agent"));
    if !agent.is_empty() {
        parts.push(format!(
            "<span class=\"afAgent{}\">{}</span>",
            if error { " muted" } else { "" },
            esc(&agent)
        ));
    }
    let display = model_display(&model, ctx.models);
    if !display.is_empty() {
        parts.push(format!("<span class=\"afModel\">{}</span>", esc(&display)));
    }
    if let Some(completed) = times.completed {
        let start = turn_start(raw, index, legacy);
        let created = start
            .map(|i| Times::parse(raw[i]).created)
            .unwrap_or(times.created);
        let dur = completed.saturating_sub(created);
        let dur_text = fmt_dur(dur);
        if !dur_text.is_empty() {
            parts.push(format!("<span class=\"afDur\">{}</span>", esc(&dur_text)));
        }
        let tps = turn_tps(raw, index, legacy);
        if tps > 0.0 {
            parts.push(format!("<span class=\"afTps\">{tps:.1} tok/s</span>"));
        }
    }
    if interrupted {
        parts.push("<span class=\"afInt\">interrupted</span>".to_string());
    }
    if parts.is_empty() {
        return (head, String::new());
    }
    let sep = "<span class=\"afSep\"> · </span>";
    let body = parts.join(sep);
    if live && parts.len() <= 2 {
        // 还没收工：只交代是谁，不印时长与速度。
        return (head, format!("<div class=\"afoot\">{body}</div>"));
    }
    (head, format!("<div class=\"afoot\">{body}</div>"))
}

fn turn_tps(raw: &[&Value], index: usize, legacy: bool) -> f64 {
    let start = turn_start(raw, index, legacy);
    let from = start.map(|v| v + 1).unwrap_or(0);
    let mut duration = 0u64;
    let mut output = 0u64;
    for message in raw.iter().take(index + 1).skip(from) {
        if message_type(message) != "assistant" {
            continue;
        }
        let times = Times::parse(message);
        let Some(streamed) = times.streamed else {
            return 0.0;
        };
        duration += streamed.saturating_sub(times.created);
        if let Some(tokens) = Tokens::parse(message) {
            output += tokens.output + tokens.reasoning;
        }
    }
    if output == 0 || duration == 0 {
        return 0.0;
    }
    output as f64 / (duration as f64 / 1000.0)
}

/* ----------------------------- 工具 ----------------------------- */

const TOOL_ALIAS: &[(&str, &str)] = &[("bash", "shell"), ("task", "subagent"), ("apply_patch", "patch")];
const SUMMARY_KEYS: &[&str] = &[
    "command",
    "id",
    "pattern",
    "url",
    "query",
    "path",
    "description",
    "code",
];
const EXPLORE_TOOLS: &[&str] = &["read", "glob", "grep", "webfetch", "websearch"];

fn tool_kind(part: &Value) -> String {
    let name = field(part, "name").to_lowercase();
    TOOL_ALIAS
        .iter()
        .find(|(alias, _)| *alias == name)
        .map(|(_, kind)| kind.to_string())
        .unwrap_or(name)
}

fn is_explore_tool(part: &Value) -> bool {
    EXPLORE_TOOLS.contains(&tool_kind(part).as_str())
}

fn tool_state(part: &Value) -> Value {
    part.get("state").cloned().unwrap_or(Value::Null)
}

fn tool_status(part: &Value) -> String {
    let state = tool_state(part);
    let status = field(&state, "status");
    if status.is_empty() {
        if part.get("executed").and_then(|v| v.as_bool()) == Some(true) {
            "completed".to_string()
        } else {
            "running".to_string()
        }
    } else {
        status.to_string()
    }
}

fn tool_running(part: &Value) -> bool {
    matches!(tool_status(part).as_str(), "running" | "streaming")
}

fn tool_icon(part: &Value, status: &str, override_icon: Option<&'static str>) -> &'static str {
    if status == "error" {
        return "✗";
    }
    if let Some(icon) = override_icon {
        return icon;
    }
    match tool_kind(part).as_str() {
        "read" | "list" => "→",
        "glob" | "grep" => "✱",
        "webfetch" => "%",
        "websearch" => "◈",
        "write" | "edit" | "patch" => "←",
        "shell" => "$",
        "subagent" => "✓",
        "question" | "skill" => "→",
        _ => "✓",
    }
}

fn json_str(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn json_num(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(|v| v.as_u64())
}

fn input_summary(input: &Value) -> String {
    if input.is_null() {
        return String::new();
    }
    if let Some(text) = input.as_str() {
        return text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let Some(map) = input.as_object() else {
        return input.to_string();
    };
    let primary = SUMMARY_KEYS
        .iter()
        .find(|key| map.contains_key(**key))
        .copied();
    let scalars: Vec<(&String, String)> = map
        .iter()
        .filter(|(_, v)| !v.is_object() && !v.is_array())
        .map(|(k, v)| {
            let text = match v {
                Value::String(s) => s.clone(),
                Value::Bool(b) => b.to_string(),
                Value::Number(n) => n.to_string(),
                Value::Null => "null".to_string(),
                _ => String::new(),
            };
            (k, text)
        })
        .collect();
    let first = primary
        .and_then(|key| {
            scalars
                .iter()
                .find(|(k, _)| k.as_str() == key)
                .map(|(_, v)| v.clone())
        })
        .unwrap_or_default();
    let rest: Vec<String> = scalars
        .iter()
        .filter(|(k, _)| Some(k.as_str()) != primary)
        .map(|(k, v)| format!("{k}: {v}"))
        .collect();
    let mut out = first;
    for item in rest {
        if !out.is_empty() {
            out.push_str("  ");
        }
        out.push_str(&item);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn tool_line(part: &Value, ctx: &RenderCtx<'_>) -> (String, String) {
    let state = tool_state(part);
    let metadata = state.get("metadata").cloned().unwrap_or(Value::Null);
    let input = state.get("input").cloned().unwrap_or(Value::Null);
    let files = metadata
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let raw_path = if !json_str(&input, "path").is_empty() {
        json_str(&input, "path")
    } else if !json_str(&metadata, "filepath").is_empty() {
        json_str(&metadata, "filepath")
    } else {
        files
            .first()
            .map(|f| json_str(f, "file"))
            .unwrap_or_default()
    };
    let show = abbrev_path(&raw_path, ctx.directory, ctx.home);
    let kind = tool_kind(part);
    match kind.as_str() {
        "read" => {
            let mut tail = show;
            let offset = json_num(&input, "offset");
            let limit = json_num(&input, "limit");
            if offset.is_some() || limit.is_some() {
                let from = offset.filter(|v| *v > 0).unwrap_or(1);
                tail.push_str(&format!(":{from}"));
                if let Some(limit) = limit.filter(|v| *v > 0) {
                    tail.push_str(&format!("-{}", from + limit - 1));
                }
            }
            ("Read".to_string(), tail)
        }
        "list" => ("List".to_string(), show),
        "edit" => ("Edit".to_string(), show),
        "patch" => (
            "Patch".to_string(),
            if files.len() > 1 {
                format!("{} files", files.len())
            } else {
                show
            },
        ),
        "write" => ("Write".to_string(), show),
        "glob" | "grep" => {
            let mut tail = format!("\"{}\"", json_str(&input, "pattern"));
            let path = json_str(&input, "path");
            if !path.is_empty() {
                tail.push_str(&format!(
                    " in {}",
                    abbrev_path(&path, ctx.directory, ctx.home)
                ));
            }
            let n = if kind == "glob" {
                json_num(&metadata, "count")
            } else {
                json_num(&metadata, "matches")
            };
            if let Some(n) = n {
                tail.push_str(&format!(
                    " ({n} {})",
                    if n == 1 { "match" } else { "matches" }
                ));
            }
            (if kind == "glob" { "Glob" } else { "Grep" }.to_string(), tail)
        }
        "webfetch" => ("WebFetch".to_string(), json_str(&input, "url")),
        "websearch" => {
            let via = json_str(&metadata, "provider");
            let query = json_str(&input, "query");
            (
                "Web Search".to_string(),
                format!(
                    "{} \"{}\"",
                    if via.is_empty() {
                        String::new()
                    } else {
                        format!("via {via}")
                    },
                    query
                )
                .trim()
                .to_string(),
            )
        }
        "shell" => {
            let workdir = json_str(&input, "workdir");
            let command = json_str(&input, "command");
            if command.is_empty() {
                return (String::new(), "Writing command…".to_string());
            }
            let prefix = if workdir.is_empty() || workdir == "." {
                String::new()
            } else {
                format!("cd {workdir} && ")
            };
            (format!("{prefix}{command}"), String::new())
        }
        "subagent" => {
            let mut agent = json_str(&input, "agent");
            if agent.is_empty() {
                agent = json_str(&input, "subagent_type");
            }
            if agent.is_empty() {
                agent = "General".to_string();
            }
            let head = format!("{} Subagent", titlecase(&agent));
            let desc = json_str(&input, "description");
            let model = json_str(&input, "model");
            let tail = if desc.is_empty() {
                model
            } else if model.is_empty() {
                format!("— {desc}")
            } else {
                format!("— {desc} · {model}")
            };
            (head, tail)
        }
        "question" => {
            let n = input
                .get("questions")
                .and_then(|v| v.as_array())
                .map(|v| v.len())
                .unwrap_or(0);
            (
                format!("Asked {n}"),
                if n == 1 { "question" } else { "questions" }.to_string(),
            )
        }
        "skill" => {
            let name = if !json_str(&metadata, "name").is_empty() {
                json_str(&metadata, "name")
            } else {
                json_str(&input, "id")
            };
            (
                "Skill".to_string(),
                if name.is_empty() {
                    String::new()
                } else {
                    format!("\"{name}\"")
                },
            )
        }
        _ => (
            {
                let name = field(part, "name");
                if name.is_empty() {
                    "tool".to_string()
                } else {
                    name.to_string()
                }
            },
            input_summary(&input),
        ),
    }
}

fn tool_head(
    part: &Value,
    head: &str,
    tail: &str,
    additions: u64,
    deletions: u64,
    icon: Option<&'static str>,
) -> String {
    let status = tool_status(part);
    let running = tool_running(part);
    let mut html = String::new();
    if running {
        html.push_str(&spinner_html());
    } else {
        html.push_str(&format!(
            "<span class=\"tmark\">{}</span>",
            tool_icon(part, &status, icon)
        ));
    }
    if !head.is_empty() {
        html.push_str(&format!("<span class=\"tname\">{}</span>", esc(head)));
    }
    if !tail.is_empty() {
        html.push_str(&format!("<span class=\"tdesc\">{}</span>", esc(tail)));
    }
    if additions > 0 {
        html.push_str(&format!("<span class=\"tadd\">+{additions}</span>"));
    }
    if deletions > 0 {
        html.push_str(&format!("<span class=\"tdel\">-{deletions}</span>"));
    }
    if status == "error" {
        html.push_str("<span class=\"tstate err\">出错</span>");
    }
    html
}

const SPIN_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// 运行中的行首标记：10 帧轮播，CSS 按帧切换显隐（零 JS）。
fn spinner_html() -> String {
    let mut html = String::from("<span class=\"tmark spin\">");
    for frame in SPIN_FRAMES {
        html.push_str(&format!("<i>{frame}</i>"));
    }
    html.push_str("</span>");
    html
}

fn diff_counts(files: &[Value]) -> (u64, u64) {
    let mut additions = 0;
    let mut deletions = 0;
    for f in files {
        additions += number(f, "additions").unwrap_or(0);
        deletions += number(f, "deletions").unwrap_or(0);
    }
    (additions, deletions)
}

fn diff_badge(status: &str) -> (&'static str, &'static str) {
    match status {
        "新增" => ("# Created", "add"),
        "删除" => ("# Deleted", "del"),
        _ => ("← Patched", "mod"),
    }
}

fn render_diff(
    files: &[Value],
    mode: DiffMode,
    truncate: bool,
    dir: &str,
    home: &str,
) -> (String, bool) {
    let view = diff::from_files(files, truncate);
    let omitted = view.files.iter().any(|file| file.omitted);
    let mut html = String::new();
    for file in &view.files {
        let (badge, class) = diff_badge(file.status);
        html.push_str(&format!(
            "<div class=\"dfile\"><span class=\"dbadge {class}\">{badge}</span><span class=\"dpath\">{}</span>",
            esc(&abbrev_path(&file.path, dir, home))
        ));
        if file.additions > 0 {
            html.push_str(&format!("<span class=\"tadd\">+{}</span>", file.additions));
        }
        if file.deletions > 0 {
            html.push_str(&format!("<span class=\"tdel\">-{}</span>", file.deletions));
        }
        html.push_str("</div>");
        if file.unified.is_empty() {
            html.push_str(&format!(
                "<div class=\"dnote\">{}</div>",
                if file.deletions > 0 {
                    format!(
                        "-{} line{}",
                        file.deletions,
                        if file.deletions == 1 { "" } else { "s" }
                    )
                } else {
                    "(no content)".to_string()
                }
            ));
            continue;
        }
        let both = mode == DiffMode::Auto && file.status == "修改";
        if both {
            html.push_str("<div class=\"diff-auto\">");
        }
        if mode != DiffMode::Split || file.status != "修改" {
            let class = if both { "diff auto-unified" } else { "diff" };
            html.push_str(&format!("<table class=\"{class}\"><tbody>"));
            for line in &file.unified {
                if line.kind == "hunk" || line.kind == "meta" {
                    html.push_str(&format!(
                        "<tr class=\"dhunk\"><td colspan=\"3\">{}</td></tr>",
                        esc(&line.text)
                    ));
                } else {
                    html.push_str(&format!(
                        "<tr class=\"{}\"><td class=\"no\">{}</td><td class=\"no\">{}</td><td class=\"code\">{}</td></tr>",
                        line.kind, line.old_no, line.new_no, line.html
                    ));
                }
            }
            html.push_str("</tbody></table>");
        }
        if file.status == "修改" && mode != DiffMode::Unified {
            let class = if both { "diff split auto-split" } else { "diff split" };
            html.push_str(&format!("<table class=\"{class}\"><tbody>"));
            for row in &file.split {
                if row.kind == "hunk" || row.kind == "meta" {
                    html.push_str(&format!(
                        "<tr class=\"dhunk\"><td colspan=\"4\">{}</td></tr>",
                        esc(&row.old_text)
                    ));
                } else {
                    html.push_str(&format!(
                        "<tr class=\"{}\"><td class=\"no\">{}</td><td class=\"code old\">{}</td><td class=\"no\">{}</td><td class=\"code new\">{}</td></tr>",
                        row.kind, row.old_no, row.old_html, row.new_no, row.new_html
                    ));
                }
            }
            html.push_str("</tbody></table>");
        }
        if both {
            html.push_str("</div>");
        }
    }
    (html, omitted)
}

fn render_code(text: &str, path: &str, truncate: bool) -> (String, bool) {
    let (text, cut) = if truncate {
        truncate_chars(text, TRUNCATE_TEXT_CHARS)
    } else {
        (text.to_string(), false)
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') {
        lines.pop();
    }
    let lang = super::highlight::language(path);
    let mut html = String::from("<div class=\"diff code\">");
    for (i, line) in lines.iter().enumerate() {
        let painted = super::highlight::paint(line, lang, &[]);
        html.push_str(&format!(
            "<div class=\"dl ctx\"><span class=\"ln o\"></span><span class=\"ln n\">{}</span><span class=\"sign\"> </span><span class=\"src\">{painted}</span></div>",
            i + 1
        ));
    }
    html.push_str("</div>");
    (html, cut)
}

fn render_diagnostics(metadata: &Value, path: &str) -> String {
    let Some(all) = metadata.get("diagnostics").filter(|v| v.is_object()) else {
        return String::new();
    };
    let key = all.as_object().and_then(|map| {
        map.keys().find(|k| {
            k.as_str() == path
                || k.ends_with(&format!("/{path}"))
                || path.ends_with(&format!("/{k}"))
        })
    });
    let Some(key) = key else {
        return String::new();
    };
    let Some(list) = all.get(key).and_then(|v| v.as_array()) else {
        return String::new();
    };
    let mut html = String::from("<div class=\"ddiag\">");
    for diag in list {
        let start = diag
            .get("range")
            .and_then(|r| r.get("start"))
            .cloned()
            .unwrap_or(Value::Null);
        let line = number(&start, "line").unwrap_or(0) + 1;
        let col = number(&start, "character").unwrap_or(0) + 1;
        html.push_str(&format!(
            "<div class=\"dline\">Error [{line}:{col}] {}</div>",
            esc(field(diag, "message"))
        ));
    }
    html.push_str("</div>");
    html
}

fn tool_output(state: &Value) -> String {
    let Some(items) = state.get("content").and_then(|v| v.as_array()) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in items {
        if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
            parts.push(text);
        }
    }
    parts.join("\n").trim().to_string()
}

fn tool_body(part: &Value, ctx: &RenderCtx<'_>) -> (String, bool) {
    let state = tool_state(part);
    let metadata = state.get("metadata").cloned().unwrap_or(Value::Null);
    let input = state.get("input").cloned().unwrap_or(Value::Null);
    let files = metadata
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let path = if !json_str(&input, "path").is_empty() {
        json_str(&input, "path")
    } else if !json_str(&metadata, "filepath").is_empty() {
        json_str(&metadata, "filepath")
    } else {
        files
            .first()
            .map(|f| json_str(f, "file"))
            .unwrap_or_default()
    };
    match tool_kind(part).as_str() {
        "edit" | "patch" => {
            if files.is_empty() {
                return (String::new(), false);
            }
            let (mut html, omitted) =
                render_diff(&files, ctx.mode, true, ctx.directory, ctx.home);
            html.push_str(&render_diagnostics(&metadata, &path));
            (html, omitted)
        }
        "write" => {
            let content = json_str(&input, "content");
            if content.is_empty() {
                return (String::new(), false);
            }
            let (mut html, cut) = render_code(&content, &path, true);
            html.push_str(&render_diagnostics(&metadata, &path));
            (html, cut)
        }
        "question" => {
            let questions = input
                .get("questions")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let Some(answers) = metadata.get("answers").and_then(|v| v.as_array()) else {
                return (String::new(), false);
            };
            let mut html = String::from("<div class=\"qalist\">");
            for (i, question) in questions.iter().enumerate() {
                let answer = answers
                    .get(i)
                    .and_then(|v| v.as_array())
                    .map(|list| {
                        list.iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                html.push_str(&format!(
                    "<div class=\"qa\"><div class=\"qq\">{}</div><div class=\"aa\">{}</div></div>",
                    esc(field(question, "question")),
                    esc(if answer.is_empty() { "(no answer)" } else { &answer })
                ));
            }
            html.push_str("</div>");
            (html, false)
        }
        "shell" => {
            let output = tool_output(&state);
            if output.is_empty() {
                return (String::new(), false);
            }
            let (output, cut) = truncate_chars(&output, TRUNCATE_CHARS);
            (format!("<pre>{}</pre>", esc(&output)), cut)
        }
        _ => {
            let mut html = String::new();
            let mut cut_any = false;
            if !input.is_null() {
                let pretty = match &input {
                    Value::String(text) => text.clone(),
                    other => serde_json::to_string_pretty(other).unwrap_or_default(),
                };
                if !pretty.is_empty() && pretty != "{}" {
                    let (pretty, cut) = truncate_chars(&pretty, TRUNCATE_CHARS);
                    cut_any = cut_any || cut;
                    html.push_str(&format!("<pre>{}</pre>", esc(&pretty)));
                }
            }
            let output = tool_output(&state);
            if !output.is_empty() {
                let (output, cut) = truncate_chars(&output, TRUNCATE_CHARS);
                cut_any = cut_any || cut;
                html.push_str(&format!("<pre>{}</pre>", esc(&output)));
            }
            (html, cut_any)
        }
    }
}

fn tool_html(
    part: &Value,
    ctx: &RenderCtx<'_>,
    link: Option<(&str, usize)>,
) -> String {
    let (head, tail) = tool_line(part, ctx);
    let state = tool_state(part);
    let metadata = state.get("metadata").cloned().unwrap_or(Value::Null);
    let files = metadata
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let kind = tool_kind(part);
    // 工具调用 id 供前端对账：SSE 里先建的临时行要能在正式行出现后撤掉。
    let id = field(part, "id");
    let attr = if id.is_empty() {
        String::new()
    } else {
        format!(" data-tool-id=\"{}\"", esc(id))
    };
    if kind == "skill" {
        return format!(
            "<div class=\"toolrow\"{attr}>{}</div>",
            tool_head(part, &head, &tail, 0, 0, None)
        );
    }
    let (body, truncated) = tool_body(part, ctx);
    let (additions, deletions) = if kind == "edit" || kind == "patch" {
        diff_counts(&files)
    } else {
        (0, 0)
    };
    // write 的块标题照 TUI 是「# Wrote <路径>」；问题答完后是「# Questions」。
    let icon = match kind.as_str() {
        "write" => Some("#"),
        "question" if !body.is_empty() => Some("#"),
        _ => None,
    };
    let (head, tail) = match kind.as_str() {
        "write" if !body.is_empty() => ("Wrote".to_string(), tail),
        "question" if !body.is_empty() => ("Questions".to_string(), String::new()),
        _ => (head, tail),
    };
    let open = matches!(kind.as_str(), "edit" | "patch" | "write" | "question") && !body.is_empty();
    if body.is_empty() {
        return format!(
            "<div class=\"toolrow\"{attr}>{}</div>",
            tool_head(part, &head, &tail, additions, deletions, icon)
        );
    }
    let mut html = format!(
        "<details class=\"tool\"{attr}{}><summary>{}</summary><div class=\"toolbody\">{body}",
        if open { " open" } else { "" },
        tool_head(part, &head, &tail, additions, deletions, icon)
    );
    if truncated {
        let label = if kind == "edit" || kind == "patch" {
            "差异过长，只显示前一部分"
        } else {
            "内容已截断"
        };
        match link {
            Some((message_id, index)) => html.push_str(&format!(
                "<p class=\"muted small\">{label}，<a href=\"/s/{}/part/{}/{}\">查看全文</a></p>",
                ctx.session_id,
                esc(message_id),
                index
            )),
            None => html.push_str(&format!("<p class=\"muted small\">{label}。</p>")),
        }
    }
    html.push_str("</div></details>");
    html
}

fn explore_label(parts: &[&Value]) -> String {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for part in parts {
        let kind = tool_kind(part);
        let name = match kind.as_str() {
            "grep" | "glob" | "websearch" => "search",
            "webfetch" => "fetch",
            other => other,
        };
        if let Some(entry) = counts.iter_mut().find(|(k, _)| k == name) {
            entry.1 += 1;
        } else {
            counts.push((name.to_string(), 1));
        }
    }
    counts
        .iter()
        .map(|(name, n)| {
            format!(
                "{n} {}",
                if *n == 1 {
                    name.clone()
                } else if name == "search" || name == "fetch" {
                    format!("{name}es")
                } else {
                    format!("{name}s")
                }
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn explore_group_html(
    entries: &[(&Value, Option<(&str, usize)>)],
    ctx: &RenderCtx<'_>,
) -> String {
    let parts: Vec<&Value> = entries.iter().map(|(part, _)| *part).collect();
    let done = !parts.iter().any(|p| tool_running(p));
    let mark = if done {
        "<span class=\"tmark\">→</span>".to_string()
    } else {
        spinner_html()
    };
    let mut html = format!(
        "<details class=\"explore\"><summary>{mark}<span class=\"tname\">{}:</span><span class=\"tdesc\">{}</span></summary><div class=\"gbody\">",
        if done { "Explored" } else { "Exploring" },
        esc(&explore_label(&parts))
    );
    for (part, link) in entries {
        html.push_str(&tool_html(part, ctx, *link));
    }
    html.push_str("</div></details>");
    html
}

/* ----------------------------- 各类消息 ----------------------------- */

fn turn_head(marker: &str, who: &str, tag: Option<&str>) -> String {
    let mut html = format!(
        "<div class=\"turn-head\"><span class=\"marker\">{marker}</span><span class=\"who\">{}</span>",
        esc(who)
    );
    if let Some(tag) = tag {
        html.push_str(&format!("<span class=\"live-tag\">{}</span>", esc(tag)));
    }
    html.push_str("</div>");
    html
}

fn render_user(message: &Value) -> String {
    let text = field(message, "text");
    let mut html = turn_head("❯", "你", None);
    html.push_str(&format!("<div class=\"content\">{}</div>", esc(text)));

    let agents = message
        .get("agents")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let skills = message
        .get("skills")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if !agents.is_empty() || !skills.is_empty() {
        html.push_str("<div class=\"refs\">");
        for agent in &agents {
            let name = if !json_str(agent, "name").is_empty() {
                json_str(agent, "name")
            } else {
                json_str(agent, "id")
            };
            if !name.is_empty() {
                html.push_str(&format!(
                    "<span class=\"ref ref-agent\" title=\"智能体\">@{}</span>",
                    esc(&name)
                ));
            }
        }
        for skill in &skills {
            let name = if !json_str(skill, "name").is_empty() {
                json_str(skill, "name")
            } else {
                json_str(skill, "id")
            };
            if !name.is_empty() {
                html.push_str(&format!(
                    "<span class=\"ref ref-skill\" title=\"技能\"><span class=\"rBadge\">skill</span><span class=\"rName\">{}</span></span>",
                    esc(&name)
                ));
            }
        }
        html.push_str("</div>");
    }

    let files = message
        .get("files")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if !files.is_empty() {
        let message_id = json_str(message, "id");
        html.push_str("<div class=\"atts\">");
        for (file_index, file) in files.iter().enumerate() {
            let mime = json_str(file, "mime");
            let data = json_str(file, "data");
            let source = file
                .get("source")
                .filter(|v| field(v, "type") == "uri")
                .map(|v| json_str(v, "uri"))
                .unwrap_or_default();
            let mut name = json_str(file, "name");
            if name.is_empty() && !source.is_empty() {
                name = source.rsplit('/').next().unwrap_or("").to_string();
            }
            if name.is_empty() {
                name = "附件".to_string();
            }
            let size = b64_size(&data);
            let meta = [mime.clone(), if size > 0 { human_size(size) } else { String::new() }]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let label = if mime == "application/x-directory" {
                "dir"
            } else {
                "file"
            };
            html.push_str(&format!(
                "<div class=\"att\"><span class=\"att-name\"><span class=\"rBadge\">{label}</span><span class=\"rName\">{}</span></span>",
                esc(&name)
            ));
            if !meta.is_empty() {
                html.push_str(&format!("<span class=\"att-meta\">{}</span>", esc(&meta)));
            }
            if !source.is_empty() {
                html.push_str(&format!("<span class=\"att-src\">{}</span>", esc(&source)));
            }
            html.push_str("</div>");
            if mime.starts_with("image/") && !data.is_empty() {
                html.push_str(&format!(
                    "<img class=\"att-img\" data-img-id=\"{}:{}\" alt=\"{}\" title=\"点击放大\" role=\"button\" tabindex=\"0\" aria-label=\"放大图片：{}\" src=\"data:{};base64,{}\">",
                    esc(&message_id),
                    file_index,
                    esc(&name),
                    esc(&name),
                    esc(&mime),
                    data
                ));
            }
        }
        html.push_str("</div>");
    }
    html
}

fn reasoning_title(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("**") else {
        return String::new();
    };
    let Some(end) = rest.find("**") else {
        return String::new();
    };
    let title = &rest[..end];
    let after = &rest[end + 2..];
    if !title.contains('\n') && (after.is_empty() || after.starts_with("\n\n") || after.starts_with("\r\n\r\n")) {
        title.trim().to_string()
    } else {
        String::new()
    }
}

fn reasoning_group_html(
    run: &[&Value],
    live: bool,
    expanded: bool,
    session_id: &str,
    message_id: &str,
    start: usize,
) -> String {
    let mut chars = 0usize;
    let mut duration = 0u64;
    for part in run {
        chars += field(part, "text").chars().count();
        let time = part.get("time").cloned().unwrap_or(Value::Null);
        if let (Some(created), Some(completed)) = (number(&time, "created"), number(&time, "completed")) {
            duration += completed.saturating_sub(created);
        }
    }
    if chars == 0 && !live {
        return String::new();
    }
    let open = live || expanded;
    let null = Value::Null;
    let last = run.last().copied().unwrap_or(&null);
    let mut title = reasoning_title(field(&last, "text"));
    if title.is_empty() && last.get("time").and_then(|t| t.get("completed")).is_none() {
        for previous in run.iter().rev().skip(1) {
            title = reasoning_title(field(previous, "text"));
            if !title.is_empty() {
                break;
            }
        }
    }
    let mut html = format!(
        "<details class=\"reasoning{}\"{}><summary><span class=\"rWord{}\">{}</span>",
        if live { " live" } else { "" },
        if open { " open" } else { "" },
        if live { "" } else { " rDone" },
        if live { "Thinking" } else { "Thought" }
    );
    if !title.is_empty() {
        html.push_str(&format!("<span class=\"rTitle\">: {}</span>", esc(&title)));
    }
    if !live && run.len() > 1 {
        html.push_str(&format!("<span class=\"rSteps\"> · {} steps</span>", run.len()));
    }
    if !live {
        let dur_text = fmt_dur(duration);
        if !dur_text.is_empty() {
            html.push_str(&format!("<span class=\"rDur\"> · {}</span>", esc(&dur_text)));
        }
    }
    html.push_str("</summary>");
    for (offset, part) in run.iter().enumerate() {
        let text = field(part, "text");
        if text.trim().is_empty() {
            continue;
        }
        let (text, cut) = truncate_chars(text, TRUNCATE_TEXT_CHARS);
        html.push_str(&format!("<div class=\"content\">{}</div>", markdown::render(&text)));
        if cut {
            html.push_str(&format!(
                "<p class=\"muted small\">思考内容已截断，<a href=\"/s/{}/part/{}/{}\">查看全文</a></p>",
                session_id,
                esc(message_id),
                start + offset
            ));
        }
    }
    html.push_str("</details>");
    html
}

fn is_blank_part(part: &Value) -> bool {
    let kind = field(part, "type");
    (kind == "text" || kind == "reasoning") && field(part, "text").trim().is_empty()
}

fn last_visible_part(content: &[Value]) -> Option<usize> {
    content
        .iter()
        .rposition(|part| !is_blank_part(part))
}

fn step_can_continue(message: &Value) -> bool {
    matches!(field(message, "finish"), "tool-calls" | "unknown")
}

fn is_pure_explore_step(message: &Value) -> bool {
    if message_type(message) != "assistant"
        || message.get("error").map(|v| !v.is_null()).unwrap_or(false)
        || message.get("retry").map(|v| !v.is_null()).unwrap_or(false)
        || Times::parse(message).completed.is_none()
        || !step_can_continue(message)
    {
        return false;
    }
    let Some(content) = message.get("content").and_then(|v| v.as_array()) else {
        return false;
    };
    let mut seen = false;
    for part in content {
        if is_blank_part(part) {
            continue;
        }
        seen = true;
        if field(part, "type") != "tool" || !is_explore_tool(part) {
            return false;
        }
    }
    seen
}

fn can_start_explore_absorb(message: &Value) -> bool {
    if message_type(message) != "assistant"
        || message.get("error").map(|v| !v.is_null()).unwrap_or(false)
        || message.get("retry").map(|v| !v.is_null()).unwrap_or(false)
        || Times::parse(message).completed.is_none()
        || !step_can_continue(message)
    {
        return false;
    }
    let Some(content) = message.get("content").and_then(|v| v.as_array()) else {
        return false;
    };
    last_visible_part(content)
        .map(|i| field(&content[i], "type") == "tool" && is_explore_tool(&content[i]))
        .unwrap_or(false)
}

fn msg_hidden(message: &Value) -> bool {
    match message_type(message) {
        "idle" => true,
        "synthetic" => field(message, "description").trim().is_empty(),
        _ => false,
    }
}

fn render_assistant(
    message: &Value,
    index: usize,
    raw: &[&Value],
    legacy: bool,
    info: &TurnInfo,
    absorbed: &[(Value, String, usize)],
    ctx: &RenderCtx<'_>,
) -> String {
    let times = Times::parse(message);
    let live = times.completed.is_none();
    let content = message
        .get("content")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let message_id = field(message, "id");
    let mut html = turn_head("⏺", "助手", if live { Some("输出中") } else { None });

    let mut i = 0;
    while i < content.len() {
        let part = &content[i];
        if field(part, "type") == "text" {
            let text = field(part, "text");
            if text.trim().is_empty() {
                i += 1;
                continue;
            }
            let (text, cut) = truncate_chars(text, TRUNCATE_TEXT_CHARS);
            html.push_str(&format!("<div class=\"content\">{}</div>", markdown::render(&text)));
            if cut {
                html.push_str(&format!(
                    "<p class=\"muted small\">内容已截断，<a href=\"/s/{}/part/{}/{}\">查看全文</a></p>",
                    ctx.session_id,
                    esc(message_id),
                    i
                ));
            }
            i += 1;
            continue;
        }
        if field(part, "type") == "reasoning" {
            let start = i;
            let mut run: Vec<&Value> = vec![part];
            while i + 1 < content.len() && field(&content[i + 1], "type") == "reasoning" {
                i += 1;
                run.push(&content[i]);
            }
            html.push_str(&reasoning_group_html(
                &run,
                live,
                ctx.thinking_open,
                ctx.session_id,
                message_id,
                start,
            ));
            i += 1;
            continue;
        }
        if field(part, "type") == "tool" {
            if is_explore_tool(part) && ctx.explore_group {
                let start = i;
                let mut run: Vec<&Value> = vec![part];
                while i + 1 < content.len()
                    && field(&content[i + 1], "type") == "tool"
                    && is_explore_tool(&content[i + 1])
                {
                    i += 1;
                    run.push(&content[i]);
                }
                let at_end = i + 1 >= content.len();
                let mut entries: Vec<(&Value, Option<(&str, usize)>)> = run
                    .iter()
                    .enumerate()
                    .map(|(offset, part)| (*part, Some((message_id, start + offset))))
                    .collect();
                if at_end {
                    // 被跨消息并进来的探索工具属于它自己那条消息，链接要指向原消息的
                    // part 页，否则「查看全文」会打开错误的条目。
                    for (part, id, index) in absorbed {
                        entries.push((part, Some((id.as_str(), *index))));
                    }
                }
                html.push_str(&explore_group_html(&entries, ctx));
                i += 1;
                continue;
            }
            html.push_str(&tool_html(part, ctx, Some((message_id, i))));
            i += 1;
            continue;
        }
        i += 1;
    }

    let id = field(message, "id").to_string();
    let tokens = Tokens::parse(message);
    let mut meta: Vec<String> = Vec::new();
    if let Some(tokens) = tokens {
        if live || info.open.contains(&id) {
            meta.push(format!("{} tokens", thousands(tokens.in_out())));
        }
    }
    let cost = message.get("cost").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if cost > 0.0 {
        meta.push(format!("${cost:.2}"));
    }
    if live {
        meta.push("流式中".to_string());
    }
    if !meta.is_empty() {
        html.push_str(&format!("<div class=\"msg-meta\">{}</div>", esc(&meta.join(" · "))));
    }

    let (head, footer) = footer_parts(message, index, raw, legacy, ctx);
    html.push_str(&head);
    html.push_str(&footer);
    if let Some(segment) = info.closed.get(&id) {
        html.push_str(&token_block_html(raw, segment));
    }
    html
}

fn render_compaction(message: &Value, ctx: &RenderCtx<'_>) -> String {
    let status = field(message, "status");
    let running = status == "running";
    let aborted = message
        .get("error")
        .and_then(|e| e.get("type"))
        .and_then(|v| v.as_str())
        == Some("aborted");
    let failed = status == "failed" && !aborted;
    let mut head = String::from("<div class=\"turn-head\">");
    if running {
        head.push_str(&spinner_html());
    } else {
        head.push_str(&format!(
            "<span class=\"marker\">{}</span>",
            if failed || aborted { "✗" } else { "⏺" }
        ));
    }
    head.push_str("<span class=\"who\">上下文压缩</span>");
    if running {
        head.push_str("<span class=\"live-tag\">进行中</span>");
    }
    if aborted {
        head.push_str("<span class=\"live-tag\">已取消</span>");
    }
    if !running && !failed {
        if let Some(tokens) = Tokens::parse(message) {
            head.push_str(&format!(
                "<span class=\"model\">{} tokens</span>",
                thousands(tokens.in_out())
            ));
        }
    }
    head.push_str("</div>");

    let summary = message
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let mut html = head;
    if !summary.trim().is_empty() {
        let (summary, cut) = truncate_chars(summary, TRUNCATE_TEXT_CHARS);
        html.push_str("<details class=\"compact\" open><summary>摘要</summary><div class=\"content\">");
        html.push_str(&markdown::render(&summary));
        html.push_str("</div></details>");
        if cut {
            html.push_str(&format!(
                "<p class=\"muted small\">摘要已截断，<a href=\"/s/{}/part/{}/0\">查看全文</a></p>",
                ctx.session_id,
                esc(field(message, "id"))
            ));
        }
    }
    if (failed || aborted) && !error_message(message).is_empty() {
        html.push_str(&format!(
            "<div class=\"content\">{}</div>",
            esc(&error_message(message))
        ));
    }
    html
}

fn render_switch(message: &Value, models: &[ModelInfo]) -> String {
    match message_type(message) {
        "location-switched" => {
            let dir = message
                .get("location")
                .map(|v| field(v, "directory"))
                .unwrap_or("");
            format!(
                "<span class=\"swHead\">↳ Moved to </span><span class=\"swPath\">{}</span>",
                esc(dir)
            )
        }
        "agent-switched" => {
            let agent = titlecase(field(message, "agent"));
            let previous = titlecase(field(message, "previous"));
            let from = if !previous.is_empty() && previous != agent {
                format!("from {} to ", esc(&previous))
            } else {
                "to ".to_string()
            };
            format!("<span class=\"swText\">Switched agent {from}{}</span>", esc(&agent))
        }
        _ => {
            let model = ModelRef::parse(message);
            let previous = message.get("previous").cloned().unwrap_or(Value::Null);
            let previous = ModelRef {
                provider: field(&previous, "providerID").to_string(),
                id: field(&previous, "id").to_string(),
                variant: field(&previous, "variant").to_string(),
            };
            let text = if !previous.provider.is_empty()
                && previous.provider == model.provider
                && previous.id == model.id
            {
                format!(
                    "Switched variant to {}",
                    if model.variant.is_empty() { "default" } else { &model.variant }
                )
            } else {
                let found = models
                    .iter()
                    .find(|m| m.provider == model.provider && m.id == model.id && !m.name.is_empty());
                match found {
                    Some(info) => {
                        let variant = if !model.variant.is_empty() && model.variant != "default" {
                            format!(" ({})", model.variant)
                        } else {
                            String::new()
                        };
                        format!("Switched model to {}{variant}", info.name)
                    }
                    None => format!(
                        "Switched model to {}/{}/{}",
                        model.provider, model.id, model.variant
                    ),
                }
            };
            format!("<span class=\"swText\">{}</span>", esc(&text))
        }
    }
}

fn render_notice(message: &Value) -> String {
    let kind = message_type(message);
    let description = field(message, "description");
    let text = if kind == "system" && description.is_empty() {
        "Instructions updated"
    } else {
        description
    };
    let metadata = message.get("metadata").cloned().unwrap_or(Value::Null);
    let source = field(&metadata, "source");
    if source != "subagent" && source != "shell" {
        return format!(
            "<div class=\"toolrow notice\"><span class=\"tmark\">◈</span><span class=\"tdesc\">{}</span></div>",
            esc(text)
        );
    }
    let state = field(&metadata, "state");
    let actor = if source == "shell" {
        "Shell".to_string()
    } else {
        titlecase({
            let agent = field(&metadata, "agent");
            if agent.is_empty() { "Subagent" } else { agent }
        })
    };
    let status = match state {
        "completed" => "finished",
        "error" => "failed",
        "" => "finished",
        other => other,
    };
    let text = if source == "shell" {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        text.to_string()
    };
    let class = match state {
        "error" => " err",
        "cancelled" => " warn",
        _ => "",
    };
    let mut html = format!(
        "<div class=\"completion{class}\"><span class=\"cHead\">{} {} {}</span>",
        if state == "completed" { "↳" } else { "!" },
        esc(&actor),
        esc(status)
    );
    if !text.is_empty() {
        html.push_str(&format!("<span class=\"cSuffix\"> · {}</span>", esc(&text)));
    }
    html.push_str("</div>");
    html
}

fn render_message(
    message: &Value,
    index: usize,
    raw: &[&Value],
    legacy: bool,
    info: &TurnInfo,
    absorbed: &[(Value, String, usize)],
    ctx: &RenderCtx<'_>,
) -> Option<MessageView> {
    let id = field(message, "id").to_string();
    let kind = message_type(message);
    let (class, body) = match kind {
        "user" => ("user", render_user(message)),
        "assistant" => {
            let body = render_assistant(message, index, raw, legacy, info, absorbed, ctx);
            if body.is_empty() {
                return None;
            }
            if Times::parse(message).completed.is_none() {
                ("assistant live", body)
            } else {
                ("assistant", body)
            }
        }
        "compaction" => ("compaction", render_compaction(message, ctx)),
        "location-switched" | "agent-switched" | "model-switched" => {
            ("minor", render_switch(message, ctx.models))
        }
        "system" | "synthetic" => ("minor", render_notice(message)),
        "skill" => (
            "minor",
            format!(
                "<div class=\"toolrow skillmsg\"><span class=\"tmark\">→</span><span class=\"tname\">Skill</span><span class=\"tdesc\">{}</span></div>",
                esc(field(message, "name"))
            ),
        ),
        _ => return None,
    };
    // 只用来比对轮询前后是否变化；同一进程内稳定即可。
    let hash = {
        let mut hasher = DefaultHasher::new();
        class.hash(&mut hasher);
        body.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    };
    Some(MessageView {
        id,
        kind: class.to_string(),
        body,
        hash,
        created_ms: message
            .get("time")
            .and_then(|time| time.get("created"))
            .and_then(|value| value.as_u64())
            .unwrap_or(0),
    })
}

/// 上游按「最新在前」返回；这里翻成时间顺序后渲染。
pub fn messages_from(value: &Value, ctx: &RenderCtx<'_>) -> Vec<MessageView> {
    messages_with_hidden(value, ctx).0
}

/// 同时返回「被并进探索组、不再单独显示」的消息 id，轮询时据此移除旧节点。
pub fn messages_with_hidden(value: &Value, ctx: &RenderCtx<'_>) -> (Vec<MessageView>, Vec<String>) {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return (Vec::new(), Vec::new());
    };
    let raw: Vec<&Value> = list.iter().rev().collect();
    let legacy = !raw.iter().any(|m| message_type(m) == "idle");
    let info = turn_info(&raw, legacy);

    // 跨消息探索并组：只吸收「纯探索的非终步」到上一段最后一个探索组。
    // 用户关掉并组时整段跳过，每条探索工具各占一行。
    let mut hidden: HashSet<usize> = HashSet::new();
    let mut absorbed_by_owner: HashMap<usize, Vec<(Value, String, usize)>> = HashMap::new();
    if ctx.explore_group {
        let mut owner: Option<usize> = None;
        for (i, message) in raw.iter().enumerate() {
            if message_type(message) == "idle" || msg_hidden(message) {
                continue;
            }
            if message_type(message) != "assistant" {
                owner = None;
                continue;
            }
            if let Some(owner_index) = owner {
                if is_pure_explore_step(message) {
                    hidden.insert(i);
                    let content = message
                        .get("content")
                        .and_then(|v| v.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let entry = absorbed_by_owner.entry(owner_index).or_default();
                    let message_id = field(message, "id").to_string();
                    for (index, part) in content.iter().enumerate() {
                        if field(part, "type") == "tool" && is_explore_tool(part) {
                            entry.push((part.clone(), message_id.clone(), index));
                        }
                    }
                    continue;
                }
            }
            owner = if can_start_explore_absorb(message) {
                Some(i)
            } else {
                None
            };
        }
    }

    let mut out = Vec::new();
    let mut dropped = Vec::new();
    for (i, message) in raw.iter().enumerate() {
        if hidden.contains(&i) {
            let id = field(message, "id").to_string();
            if !id.is_empty() {
                dropped.push(id);
            }
            continue;
        }
        if msg_hidden(message) {
            continue;
        }
        let absorbed = absorbed_by_owner.get(&i).cloned().unwrap_or_default();
        if let Some(view) = render_message(message, i, &raw, legacy, &info, &absorbed, ctx) {
            out.push(view);
        }
    }
    (out, dropped)
}

/// 会话页页脚与上下文用量用：只算最后一次**已完成**压缩之后、最后一条带 tokens 的助手消息。
pub struct Usage {
    pub tokens: u64,
    pub percent: Option<u64>,
}

/// 上游消息按「最新在前」返回：最后一次已完成压缩之后的助手消息 = 压缩之前的那一段。
pub fn context_usage(messages: &Value, models: &[ModelInfo]) -> Option<Usage> {
    let list = messages.get("data")?.as_array()?;
    let end = list
        .iter()
        .position(|m| message_type(m) == "compaction" && field(m, "status") == "completed")
        .unwrap_or(list.len());
    let message = list
        .iter()
        .take(end)
        .find(|m| message_type(m) == "assistant" && Tokens::parse(m).is_some())?;
    let tokens = Tokens::parse(message)?;
    let total = tokens.total();
    if total == 0 {
        return None;
    }
    let model = ModelRef::parse(message);
    let limit = models
        .iter()
        .find(|m| m.provider == model.provider && m.id == model.id)
        .map(|m| m.context)
        .filter(|v| *v > 0);
    Some(Usage {
        tokens: total,
        percent: limit.map(|limit| (total as f64 / limit as f64 * 100.0).round() as u64),
    })
}

pub fn fmt_size_public(n: u64) -> String {
    fmt_size(n)
}

pub fn thousands_public(n: u64) -> String {
    thousands(n)
}

/// 最后一条消息是否在重试（页头状态用）。
pub fn last_is_retry(messages: &Value) -> bool {
    let Some(list) = messages.get("data").and_then(|v| v.as_array()) else {
        return false;
    };
    list.iter()
        .rev()
        .find(|m| message_type(m) == "assistant")
        .map(|m| m.get("retry").map(|v| !v.is_null()).unwrap_or(false))
        .unwrap_or(false)
}

/* ----------------------------- 单条 part 页 ----------------------------- */

/// 单条 part：`truncate=false` 时给出完整内容（part 独立页面使用）。
pub fn part_from(
    message: &Value,
    session_id: &str,
    message_id: &str,
    index: usize,
    truncate: bool,
) -> Option<Block> {
    if message.get("type").and_then(|v| v.as_str()) == Some("user") {
        if index != 0 {
            return None;
        }
        let text = message.get("text").and_then(|v| v.as_str()).unwrap_or("");
        return text_block(text, "", false);
    }
    if message_type(message) == "compaction" {
        if index != 0 {
            return None;
        }
        let summary = message.get("summary").and_then(|v| v.as_str()).unwrap_or("");
        return text_block(summary, "", false);
    }
    let content = message.get("content").and_then(|v| v.as_array())?;
    block_from(content.get(index)?, message_id, session_id, index, truncate)
}

fn block_from(
    part: &Value,
    message_id: &str,
    session_id: &str,
    index: usize,
    truncate: bool,
) -> Option<Block> {
    let href = format!("/s/{session_id}/part/{message_id}/{index}");
    match part.get("type").and_then(|v| v.as_str()) {
        Some("text") => text_block(
            part.get("text").and_then(|v| v.as_str()).unwrap_or(""),
            &href,
            truncate,
        ),
        Some("reasoning") => {
            let text = part.get("text").and_then(|v| v.as_str()).unwrap_or("");
            if text.trim().is_empty() {
                return None;
            }
            let (text, cut) = if truncate {
                truncate_chars(text, TRUNCATE_TEXT_CHARS)
            } else {
                (text.to_string(), false)
            };
            Some(Block {
                kind: "reasoning",
                html: markdown::render(&text),
                name: String::new(),
                status: String::new(),
                summary: String::new(),
                input: String::new(),
                output: String::new(),
                error: String::new(),
                truncated: cut,
                href,
                children: Vec::new(),
                diff: None,
                code: String::new(),
                code_path: String::new(),
            })
        }
        Some("tool") => Some(tool_block(part, message_id, session_id, index, truncate)),
        _ => None,
    }
}

fn text_block(text: &str, href: &str, truncate: bool) -> Option<Block> {
    if text.trim().is_empty() {
        return None;
    }
    let (text, cut) = if truncate {
        truncate_chars(text, TRUNCATE_TEXT_CHARS)
    } else {
        (text.to_string(), false)
    };
    Some(Block {
        kind: "text",
        html: markdown::render(&text),
        name: String::new(),
        status: String::new(),
        summary: String::new(),
        input: String::new(),
        output: String::new(),
        error: String::new(),
        truncated: cut,
        href: href.to_string(),
        children: Vec::new(),
        diff: None,
        code: String::new(),
        code_path: String::new(),
    })
}

fn tool_block(
    part: &Value,
    message_id: &str,
    session_id: &str,
    index: usize,
    truncate: bool,
) -> Block {
    let name = part
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("tool")
        .to_string();
    let state = part.get("state").cloned().unwrap_or(Value::Null);
    let status = state
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let input_value = state.get("input").cloned().unwrap_or(Value::Null);
    let input = if input_value.is_null() || input_value == Value::Object(Default::default()) {
        String::new()
    } else {
        serde_json::to_string_pretty(&input_value).unwrap_or_default()
    };
    let summary = input_summary(&input_value);
    let output = tool_output(&state);
    let (output, cut) = if truncate {
        truncate_chars(&output, TRUNCATE_CHARS)
    } else {
        (output, false)
    };
    let error = error_message(&Value::Object(
        [("error".to_string(), state.get("error").cloned().unwrap_or(Value::Null))]
            .into_iter()
            .collect(),
    ));
    let metadata = state.get("metadata").cloned().unwrap_or(Value::Null);
    let meta_truncated = metadata
        .get("truncated")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let changed = name == "edit" || name == "patch";
    let diff = if changed {
        diff::from_metadata(&metadata, truncate)
    } else {
        None
    };
    let mut code = String::new();
    let mut code_path = String::new();
    let mut code_cut = false;
    if name == "write" {
        let full = input_value
            .get("content")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        code_path = input_value
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let (text, cut) = if truncate {
            truncate_chars(full, TRUNCATE_TEXT_CHARS)
        } else {
            (full.to_string(), false)
        };
        code = text;
        code_cut = cut;
    }
    let truncated = cut || meta_truncated || code_cut;
    Block {
        kind: "tool",
        html: String::new(),
        name,
        status: status_label(&status).to_string(),
        summary,
        input,
        output,
        error,
        truncated,
        href: format!("/s/{session_id}/part/{message_id}/{index}"),
        children: Vec::new(),
        diff,
        code,
        code_path,
    }
}

fn status_label(status: &str) -> &str {
    match status {
        "completed" => "完成",
        "running" => "运行中",
        "streaming" => "输入中",
        "error" => "失败",
        "pending" => "等待",
        other => other,
    }
}

/* ----------------------------- 测试 ----------------------------- */

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx() -> RenderCtx<'static> {
        RenderCtx {
            session_id: "ses_s",
            directory: "/proj/a",
            home: "/home/u",
            models: &[],
            now_ms: 10_000,
            mode: DiffMode::Split,
            thinking_open: false,
            explore_group: true,
        }
    }

    fn ctx_flat() -> RenderCtx<'static> {
        RenderCtx {
            explore_group: false,
            ..ctx()
        }
    }

    fn sample() -> Value {
        json!({
            "data": [
                {"id": "msg_i", "type": "idle", "time": {"created": 4_100}},
                {
                    "id": "msg_a",
                    "type": "assistant",
                    "time": {"created": 1_000, "completed": 4_000, "streamed": 3_500},
                    "agent": "build",
                    "model": {"providerID": "p", "id": "m1", "variant": "default"},
                    "finish": "stop",
                    "tokens": {"input": 100, "output": 20, "reasoning": 5, "cache": {"read": 50, "write": 0}},
                    "cost": 0.5,
                    "content": [
                        {"type": "reasoning", "text": "**Inspect**\n\n先看一下目录。", "time": {"created": 1000, "completed": 1600}},
                        {"type": "text", "text": "完成 `<x>`"},
                        {
                            "type": "tool",
                            "id": "t1",
                            "name": "bash",
                            "state": {
                                "status": "completed",
                                "input": {"command": "ls -l"},
                                "content": [{"type": "text", "text": "total 0"}],
                                "metadata": {"truncated": true}
                            }
                        },
                        {"type": "tool", "id": "t2", "name": "read", "state": {"status": "error", "input": {"path": "/proj/a/x.txt"}, "error": {"message": "没有这个文件"}}}
                    ]
                },
                {
                    "id": "msg_u",
                    "type": "user",
                    "time": {"created": 500},
                    "text": "你好\n<b>"
                }
            ]
        })
    }

    #[test]
    fn renders_in_chronological_order() {
        let views = messages_from(&sample(), &ctx());
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].kind, "user");
        assert!(views[0].body.contains("你好\n&lt;b&gt;"));
        assert!(views[0].body.contains(">你</span>"));
        assert_eq!(views[1].kind, "assistant");
        assert!(views[1].body.contains("class=\"marker\">⏺"));
        assert!(views[1].body.contains("<strong>Inspect</strong>"));
        assert!(views[1].body.contains("Thought"));
        assert!(views[1].body.contains("<code>&lt;x&gt;</code>"));
        assert!(views[1].body.contains("Read"));
        assert!(views[1].body.contains("x.txt"));
        assert!(views[1].body.contains("ls -l"));
        assert!(views[1].body.contains("total 0"));
        assert!(views[1].body.contains("出错"));
        // 脚注与 Tokens 块
        assert!(views[1].body.contains("class=\"afoot\""));
        assert!(views[1].body.contains("Build"));
        assert!(views[1].body.contains("3.5s"));
        assert!(views[1].body.contains("tok/s"));
        assert!(views[1].body.contains("Tokens"));
        assert!(views[1].body.contains("175 total"));
    }

    #[test]
    fn user_attachments_and_refs() {
        let value = json!({
            "data": [{
                "id": "msg_u",
                "type": "user",
                "text": "看图",
                "agents": [{"name": "build"}],
                "skills": [{"name": "pdf"}],
                "files": [{
                    "name": "a.png",
                    "mime": "image/png",
                    "data": "aGVsbG8=",
                    "source": {"type": "uri", "uri": "/proj/a/a.png"}
                }]
            }]
        });
        let views = messages_from(&value, &ctx());
        let body = &views[0].body;
        assert!(body.contains("@build"));
        assert!(body.contains("rBadge\">skill"));
        assert!(body.contains("file"));
        assert!(body.contains("a.png"));
        assert!(body.contains("5 B"));
        assert!(body.contains("data:image/png;base64,aGVsbG8="));
        assert!(body.contains("/proj/a/a.png"));
    }

    #[test]
    fn truncated_parts_link_to_full_text() {
        let long_text = "x".repeat(TRUNCATE_TEXT_CHARS + 10);
        let long_output = "y".repeat(TRUNCATE_CHARS + 10);
        let value = json!({
            "data": [{
                "id": "msg_a",
                "type": "assistant",
                "finish": "stop",
                "time": {"created": 1, "completed": 2},
                "content": [
                    {"type": "reasoning", "text": long_text},
                    {"type": "text", "text": "完成"},
                    {"type": "tool", "id": "t1", "name": "bash", "state": {
                        "status": "completed",
                        "input": {"command": "ls"},
                        "content": [{"type": "text", "text": long_output}]
                    }}
                ]
            }]
        });
        let views = messages_from(&value, &ctx());
        let body = &views[0].body;
        assert!(body.contains("思考内容已截断"));
        assert!(body.contains("/s/ses_s/part/msg_a/0"));
        assert!(body.contains("内容已截断"));
        assert!(body.contains("/s/ses_s/part/msg_a/2"));
    }

    #[test]
    fn omitted_diff_says_so_and_links() {
        let mut patch = String::from("@@ -1 +1 @@\n");
        for i in 0..400 {
            patch.push_str(&format!("+line {i}\n"));
        }
        let value = json!({
            "data": [{
                "id": "msg_e",
                "type": "assistant",
                "finish": "stop",
                "time": {"created": 1, "completed": 2},
                "content": [{"type": "tool", "id": "t1", "name": "edit", "state": {
                    "status": "completed",
                    "input": {"path": "/proj/a/x"},
                    "metadata": {"files": [{
                        "file": "/proj/a/x", "status": "modified",
                        "additions": 400, "deletions": 0, "patch": patch
                    }]}
                }}]
            }]
        });
        let views = messages_from(&value, &ctx());
        let body = &views[0].body;
        assert!(body.contains("差异过长，只显示前一部分"));
        assert!(body.contains("/s/ses_s/part/msg_e/0"));
    }

    #[test]
    fn compaction_summary_has_full_text_page() {
        let long_summary = "摘要".repeat(TRUNCATE_TEXT_CHARS);
        let value = json!({
            "data": [{
                "id": "msg_c",
                "type": "compaction",
                "summary": long_summary,
                "time": {"created": 1, "completed": 2}
            }]
        });
        let views = messages_from(&value, &ctx());
        let body = &views[0].body;
        assert!(body.contains("摘要已截断"));
        assert!(body.contains("/s/ses_s/part/msg_c/0"));

        let message = &value["data"][0];
        let block = part_from(message, "ses_s", "msg_c", 0, false).unwrap();
        assert_eq!(block.kind, "text");
        assert!(block.html.contains(&"摘要".repeat(100)));
    }

    #[test]
    fn hidden_and_notice_messages() {
        let value = json!({
            "data": [
                {"id": "m1", "type": "synthetic", "description": "", "metadata": {"source": "subagent"}},
                {"id": "m2", "type": "synthetic", "description": "跑完了", "metadata": {"source": "subagent", "state": "completed", "agent": "explorer"}},
                {"id": "m3", "type": "model-switched", "model": {"providerID": "p", "id": "m1", "variant": "high"}, "previous": {"providerID": "p", "id": "m1"}},
                {"id": "m4", "type": "location-switched", "location": {"directory": "/proj/b"}},
                {"id": "m5", "type": "skill", "name": "pdf"}
            ]
        });
        let views = messages_from(&value, &ctx());
        assert_eq!(views.len(), 4);
        let bodies: Vec<&str> = views.iter().map(|v| v.body.as_str()).collect();
        assert!(bodies.iter().any(|b| b.contains("Explorer finished")));
        assert!(bodies.iter().any(|b| b.contains("跑完了")));
        assert!(bodies.iter().any(|b| b.contains("Switched variant to high")));
        assert!(bodies.iter().any(|b| b.contains("Moved to") && b.contains("/proj/b")));
        assert!(bodies.iter().any(|b| b.contains("Skill")));
    }

    #[test]
    fn absorbed_explore_steps_report_dropped_ids() {
        let value = json!({
            "data": [
                {"id": "m3", "type": "assistant", "finish": "stop",
                 "time": {"created": 3, "completed": 4},
                 "content": [{"type": "text", "text": "完成"}]},
                {"id": "m2", "type": "assistant", "finish": "tool-calls",
                 "time": {"created": 2, "completed": 3},
                 "content": [{"type": "tool", "name": "read",
                              "state": {"status": "completed", "input": {"filePath": "/p/x"}, "content": []}}]},
                {"id": "m1", "type": "assistant", "finish": "tool-calls",
                 "time": {"created": 1, "completed": 2},
                 "content": [{"type": "tool", "name": "read",
                              "state": {"status": "completed", "input": {"filePath": "/p/a"}, "content": []}}]},
            ]
        });
        let (views, dropped) = messages_with_hidden(&value, &ctx());
        assert_eq!(dropped, vec!["m2".to_string()]);
        assert!(!views.iter().any(|v| v.id == "m2"));
        assert!(views.iter().any(|v| v.id == "m1"));

        // 同一份输入连续渲染，hash 必须一致；轮询靠它判断要不要重绘。
        let (again, _) = messages_with_hidden(&value, &ctx());
        let hashes: Vec<&str> = views.iter().map(|v| v.hash.as_str()).collect();
        let twice: Vec<&str> = again.iter().map(|v| v.hash.as_str()).collect();
        assert_eq!(hashes, twice);
    }

    #[test]
    fn explore_group_can_be_turned_off() {
        let value = json!({
            "data": [
                {"id": "m3", "type": "assistant", "finish": "stop",
                 "time": {"created": 3, "completed": 4},
                 "content": [{"type": "text", "text": "完成"}]},
                {"id": "m2", "type": "assistant", "finish": "tool-calls",
                 "time": {"created": 2, "completed": 3},
                 "content": [{"type": "tool", "name": "read",
                              "state": {"status": "completed", "input": {"filePath": "/p/x"}, "content": []}}]},
                {"id": "m1", "type": "assistant", "finish": "tool-calls",
                 "time": {"created": 1, "completed": 2},
                 "content": [
                     {"type": "tool", "name": "read",
                      "state": {"status": "completed", "input": {"filePath": "/p/a"}, "content": []}},
                     {"type": "tool", "name": "grep",
                      "state": {"status": "completed", "input": {"pattern": "x"}, "content": []}},
                 ]},
            ]
        });
        let (views, dropped) = messages_with_hidden(&value, &ctx_flat());
        // 关掉并组后不吸收跨消息探索步，每条工具各自成行。
        assert!(dropped.is_empty());
        assert!(views.iter().any(|v| v.id == "m2"));
        let body = &views.iter().find(|v| v.id == "m1").unwrap().body;
        assert!(!body.contains("class=\"explore\""));
        assert!(!body.contains("read, 1 grep"));
        assert!(body.contains(">Read<"));
        assert!(body.contains(">Grep<"));
    }

    #[test]
    fn absorbed_explore_tools_link_to_their_own_part_page() {
        let long_output = "z".repeat(TRUNCATE_CHARS + 10);
        let value = json!({
            "data": [
                {"id": "m3", "type": "assistant", "finish": "stop",
                 "time": {"created": 3, "completed": 4},
                 "content": [{"type": "text", "text": "完成"}]},
                {"id": "m2", "type": "assistant", "finish": "tool-calls",
                 "time": {"created": 2, "completed": 3},
                 "content": [{"type": "tool", "name": "read",
                              "state": {"status": "completed", "input": {"filePath": "/p/x"},
                                        "content": [{"type": "text", "text": long_output}]}}]},
                {"id": "m1", "type": "assistant", "finish": "tool-calls",
                 "time": {"created": 1, "completed": 2},
                 "content": [{"type": "tool", "name": "read",
                              "state": {"status": "completed", "input": {"filePath": "/p/a"}, "content": []}}]},
            ]
        });
        let (views, _) = messages_with_hidden(&value, &ctx());
        let body = &views.iter().find(|v| v.id == "m1").unwrap().body;
        // 并进 m1 的探索组后，截断提示仍应打开 m2 自己的 part 页。
        assert!(body.contains("内容已截断"));
        assert!(body.contains("/s/ses_s/part/m2/0"));
    }

    #[test]
    fn compaction_block() {
        let value = json!({
            "data": [{
                "id": "c1",
                "type": "compaction",
                "status": "completed",
                "summary": "**摘要** 正文",
                "tokens": {"input": 10, "output": 20, "reasoning": 0, "cache": {"read": 0, "write": 0}},
                "time": {"created": 1}
            }]
        });
        let views = messages_from(&value, &ctx());
        assert_eq!(views[0].kind, "compaction");
        assert!(views[0].body.contains("上下文压缩"));
        assert!(views[0].body.contains("30 tokens"));
        assert!(views[0].body.contains("<strong>摘要</strong>"));
    }

    #[test]
    fn context_usage_after_compaction() {
        // 上游按最新在前；a2 在压缩之后，a1 在她之前。
        let value = json!({
            "data": [
                {"id": "a2", "type": "assistant", "model": {"providerID": "p", "id": "m1"}, "tokens": {"input": 10, "output": 20, "reasoning": 0, "cache": {"read": 70, "write": 0}}},
                {"id": "c1", "type": "compaction", "status": "completed"},
                {"id": "a1", "type": "assistant", "tokens": {"input": 100, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}}}
            ]
        });
        let models = [ModelInfo {
            provider: "p".to_string(),
            id: "m1".to_string(),
            name: "M1".to_string(),
            context: 1000,
        }];
        let usage = context_usage(&value, &models).unwrap();
        assert_eq!(usage.tokens, 100);
        assert_eq!(usage.percent, Some(10));
    }

    #[test]
    fn part_page_still_works() {
        let value = sample();
        let message = value["data"][1].clone();
        let block = part_from(&message, "ses_s", "msg_a", 1, false).unwrap();
        assert_eq!(block.kind, "text");
        assert!(block.html.contains("<code>&lt;x&gt;</code>"));
        let tool = part_from(&message, "ses_s", "msg_a", 3, false).unwrap();
        assert_eq!(tool.kind, "tool");
        assert_eq!(tool.summary, "/proj/a/x.txt");
        assert_eq!(tool.error, "没有这个文件");
    }

    #[test]
    fn abbrev_paths() {
        assert_eq!(abbrev_path("/proj/a/x.txt", "/proj/a", "/home/u"), "x.txt");
        assert_eq!(abbrev_path("/proj/a", "/proj/a", "/home/u"), ".");
        assert_eq!(abbrev_path("/home/u/x", "/proj/a", "/home/u"), "~/x");
        assert_eq!(abbrev_path("/tmp/x", "/proj/a", "/home/u"), "/tmp/x");
    }
}
