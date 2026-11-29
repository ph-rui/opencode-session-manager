//! 会话转录：把上游完整导出（`info` + `messages`）转成 Markdown 或保留 JSON。
//!
//! 与页面渲染不同，这里不做 2000/12000 字符截断；`thinking` 与 `tools` 由查询参数控制。
//! 工具只保留一行摘要，不展开输入输出，避免导出文件过大。

use serde_json::Value;

pub fn to_markdown(info: &Value, messages: &[Value], thinking: bool, tools: bool) -> String {
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("会话");
    let mut out = String::new();
    out.push_str(&format!("# {title}\n\n"));
    if let Some(id) = info.get("id").and_then(|v| v.as_str()) {
        out.push_str(&format!("**会话 ID：** {id}\n\n"));
    }
    out.push_str("---\n\n");

    for message in messages {
        let kind = message.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match kind {
            "user" => {
                let text = message.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let text = text.trim();
                if !text.is_empty() {
                    out.push_str("## 用户\n\n");
                    out.push_str(text);
                    out.push_str("\n\n");
                }
            }
            "shell" => {
                let command = message
                    .get("command")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let output = message
                    .get("output")
                    .and_then(|v| v.get("output"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim_end();
                if !command.is_empty() || !output.is_empty() {
                    out.push_str("## Shell\n\n```\n");
                    if !command.is_empty() {
                        out.push_str("$ ");
                        out.push_str(command);
                        out.push('\n');
                    }
                    out.push_str(output);
                    out.push_str("\n```\n\n");
                }
            }
            "assistant" => {
                let Some(content) = message.get("content").and_then(|v| v.as_array()) else {
                    continue;
                };
                let mut parts: Vec<String> = Vec::new();
                for part in content {
                    match part.get("type").and_then(|v| v.as_str()) {
                        Some("text") => {
                            let text = part.get("text").and_then(|v| v.as_str()).unwrap_or("");
                            let text = text.trim();
                            if !text.is_empty() {
                                parts.push(text.to_string());
                            }
                        }
                        Some("reasoning") if thinking => {
                            let text = part.get("text").and_then(|v| v.as_str()).unwrap_or("");
                            let text = text.trim();
                            if !text.is_empty() {
                                let quoted: Vec<String> = text
                                    .lines()
                                    .map(|line| format!("> {line}"))
                                    .collect();
                                parts.push(format!("> **思考**\n>\n{}", quoted.join("\n")));
                            }
                        }
                        Some("tool") if tools => {
                            if let Some(line) = tool_line(part) {
                                parts.push(line);
                            }
                        }
                        _ => {}
                    }
                }
                if !parts.is_empty() {
                    out.push_str("## 助手\n\n");
                    out.push_str(&parts.join("\n\n"));
                    out.push_str("\n\n");
                }
            }
            _ => {}
        }
    }
    out
}

fn tool_line(part: &Value) -> Option<String> {
    let name = part
        .get("name")
        .or_else(|| part.get("tool"))
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .unwrap_or("tool");
    let state = part.get("state");
    let status = state
        .and_then(|v| v.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let input = state.and_then(|v| v.get("input"));
    let detail = input.and_then(describe).unwrap_or_default();
    let mut line = format!("- **{name}**");
    if !detail.is_empty() {
        line.push_str(" — ");
        line.push_str(&detail);
    }
    if status == "error" {
        line.push_str(" (error)");
    }
    Some(line)
}

fn describe(input: &Value) -> Option<String> {
    let candidates = [
        "description",
        "command",
        "filePath",
        "path",
        "pattern",
        "url",
        "query",
        "prompt",
    ];
    for key in candidates {
        if let Some(value) = input.get(key).and_then(|v| v.as_str()) {
            let text = one_line(value);
            if !text.is_empty() {
                return Some(truncate(&text, 200));
            }
        }
    }
    None
}

fn one_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate(value: &str, max: usize) -> String {
    let mut out: String = value.chars().take(max).collect();
    if value.chars().count() > max {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_user_and_assistant_text() {
        let info = json!({ "id": "ses_1", "title": "标题" });
        let messages = vec![
            json!({ "type": "user", "text": "你好" }),
            json!({ "type": "assistant", "content": [
                { "type": "text", "text": "回答" },
                { "type": "tool", "name": "bash", "state": {
                    "status": "completed",
                    "input": { "command": "ls -la" }
                } }
            ] }),
        ];
        let md = to_markdown(&info, &messages, false, true);
        assert!(md.contains("# 标题"));
        assert!(md.contains("## 用户\n\n你好"));
        assert!(md.contains("## 助手\n\n回答"));
        assert!(md.contains("- **bash** — ls -la"));
    }

    #[test]
    fn thinking_and_tools_follow_flags() {
        let info = json!({ "id": "ses_1" });
        let messages = vec![json!({ "type": "assistant", "content": [
            { "type": "reasoning", "text": "先想\n再答" },
            { "type": "text", "text": "答" },
            { "type": "tool", "name": "read", "state": { "input": { "path": "/tmp/a" } } }
        ] })];
        let hidden = to_markdown(&info, &messages, false, false);
        assert!(!hidden.contains("思考"));
        assert!(!hidden.contains("read"));
        let shown = to_markdown(&info, &messages, true, true);
        assert!(shown.contains("> **思考**"));
        assert!(shown.contains("> 先想\n> 再答"));
        assert!(shown.contains("- **read** — /tmp/a"));
    }

    #[test]
    fn collapses_multiline_tool_detail() {
        let value = json!({ "description": "第一行\n第二行" });
        assert_eq!(describe(&value).unwrap(), "第一行 第二行");
        assert_eq!(describe(&json!({})), None);
    }
}
