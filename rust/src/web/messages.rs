//! 消息 → 渲染块：文本、思考、工具。阶段 3 的会话页与单条 part 页共用。

use serde_json::Value;

use super::diff::{self, DiffView};
use super::markdown;
use super::sessions::rel_time;

const TRUNCATE_CHARS: usize = 2000;
const TRUNCATE_TEXT_CHARS: usize = 12000;

pub struct MessageView {
    pub id: String,
    pub role: &'static str,
    pub role_class: &'static str,
    pub time: String,
    pub finish: String,
    pub blocks: Vec<Block>,
}

pub struct Block {
    pub kind: &'static str,
    pub html: String,
    pub name: String,
    pub status: String,
    pub summary: String,
    pub input: String,
    pub output: String,
    pub error: String,
    pub truncated: bool,
    pub href: String,
    pub children: Vec<Block>,
    pub diff: Option<DiffView>,
    pub code: String,
    pub code_path: String,
}

/// 上游按「最新在前」返回；这里保持原顺序，由调用方决定是否 reverse。
pub fn messages_from(value: &Value, session_id: &str, now_ms: u64) -> Vec<MessageView> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<MessageView> = Vec::new();
    for message in list {
        let Some(mut view) = message_from(message, session_id, now_ms) else {
            continue;
        };
        view.blocks = group_explore(view.blocks);
        // 纯探索续步：非终步、整条只有探索工具，并进上一段最后一个探索组。
        let pure_explore = view.role_class == "assistant"
            && is_non_final(&view.finish)
            && !view.blocks.is_empty()
            && view.blocks.iter().all(|b| b.kind == "explore");
        if pure_explore {
            if let Some(prev) = out.last_mut() {
                if prev.role_class == "assistant" && is_non_final(&prev.finish) {
                    if let Some(last) = prev.blocks.last_mut() {
                        if last.kind == "explore" {
                            for block in view.blocks.drain(..) {
                                last.children.extend(block.children);
                            }
                            continue;
                        }
                    }
                }
            }
        }
        out.push(view);
    }
    out
}

fn is_non_final(finish: &str) -> bool {
    finish.is_empty() || finish == "tool-calls" || finish == "unknown"
}

const EXPLORE_TOOLS: &[&str] = &["read", "glob", "grep", "webfetch", "websearch"];

fn is_explore(block: &Block) -> bool {
    block.kind == "tool" && EXPLORE_TOOLS.contains(&block.name.as_str())
}

fn group_explore(blocks: Vec<Block>) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut iter = blocks.into_iter().peekable();
    while let Some(block) = iter.next() {
        if !is_explore(&block) {
            out.push(block);
            continue;
        }
        let mut children = vec![block];
        while iter.peek().map(is_explore).unwrap_or(false) {
            if let Some(next) = iter.next() {
                children.push(next);
            }
        }
        let names: Vec<&str> = children.iter().map(|c| c.name.as_str()).collect();
        let summary = format!("{} 项：{}", children.len(), names.join("、"));
        out.push(Block {
            kind: "explore",
            html: String::new(),
            name: "探索".to_string(),
            status: String::new(),
            summary,
            input: String::new(),
            output: String::new(),
            error: String::new(),
            truncated: false,
            href: String::new(),
            children,
            diff: None,
            code: String::new(),
            code_path: String::new(),
        });
    }
    out
}

fn message_from(message: &Value, session_id: &str, now_ms: u64) -> Option<MessageView> {
    let id = message.get("id")?.as_str()?.to_string();
    let role = match message.get("type").and_then(|v| v.as_str()) {
        Some("user") => "用户",
        Some("assistant") => "助手",
        _ => return None,
    };
    let role_class = if role == "用户" { "user" } else { "assistant" };
    let created = message
        .get("time")
        .and_then(|t| t.get("created"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let blocks = if role == "用户" {
        let text = message.get("text").and_then(|v| v.as_str()).unwrap_or("");
        let href = format!("/s/{session_id}/part/{id}/0");
        text_block(text, &href, true).into_iter().collect()
    } else {
        let mut blocks = Vec::new();
        if let Some(content) = message.get("content").and_then(|v| v.as_array()) {
            for (index, part) in content.iter().enumerate() {
                if let Some(block) = block_from(part, &id, session_id, index, true) {
                    blocks.push(block);
                }
            }
        }
        blocks
    };
    if blocks.is_empty() {
        return None;
    }
    let finish = message
        .get("finish")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Some(MessageView {
        id,
        role,
        role_class,
        time: rel_time(now_ms, created),
        finish,
        blocks,
    })
}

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
    let summary = tool_summary(&name, &input_value);
    let output = content_text(&state);
    let (output, cut) = if truncate {
        truncate_chars(&output, TRUNCATE_CHARS)
    } else {
        (output, false)
    };
    let error = error_text(state.get("error"));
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

fn content_text(state: &Value) -> String {
    let Some(items) = state.get("content").and_then(|v| v.as_array()) else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in items {
        if let Some(text) = item.get("text").and_then(|v| v.as_str()) {
            parts.push(text.to_string());
        }
    }
    parts.join("\n")
}

fn error_text(error: Option<&Value>) -> String {
    match error {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Object(map)) => {
            let mut parts = Vec::new();
            for key in ["name", "message"] {
                if let Some(text) = map.get(key).and_then(|v| v.as_str()) {
                    if !text.is_empty() {
                        parts.push(text.to_string());
                    }
                }
            }
            if parts.is_empty() {
                serde_json::to_string_pretty(&Value::Object(map.clone())).unwrap_or_default()
            } else {
                parts.join(": ")
            }
        }
        _ => String::new(),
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

fn tool_summary(name: &str, input: &Value) -> String {
    let pick = |keys: &[&str]| -> Option<&str> {
        keys.iter()
            .find_map(|key| input.get(*key).and_then(|v| v.as_str()))
            .filter(|v| !v.trim().is_empty())
    };
    let text = match name {
        "bash" | "shell" => pick(&["command"]),
        "read" | "write" | "edit" | "multiedit" | "patch" => {
            pick(&["filePath", "path", "file_path"])
        }
        "grep" | "glob" => pick(&["pattern"]),
        "webfetch" => pick(&["url"]),
        "task" => pick(&["description"]),
        _ => pick(&["description", "query", "url", "command", "path"]),
    }
    .unwrap_or("");
    markdown::plain_excerpt(text, 100)
}

fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        return (text.to_string(), false);
    }
    (text.chars().take(max).collect(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({
            "data": [
                {
                    "id": "msg_a",
                    "type": "assistant",
                    "time": {"created": 1_000},
                    "content": [
                        {"type": "reasoning", "text": "先看一下 **目录**。"},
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
                        {"type": "tool", "id": "t2", "name": "read", "state": {"status": "error", "input": {"filePath": "/tmp/a"}, "error": {"message": "没有这个文件"}}},
                        {"type": "step-start"}
                    ]
                },
                {
                    "id": "msg_u",
                    "type": "user",
                    "time": {"created": 500},
                    "text": "你好"
                }
            ]
        })
    }

    #[test]
    fn extracts_messages_and_blocks() {
        let views = messages_from(&sample(), "ses_s", 10_000);
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].role, "助手");
        assert_eq!(views[0].blocks.len(), 4);
        assert_eq!(views[0].blocks[0].kind, "reasoning");
        assert!(views[0].blocks[0].html.contains("<strong>目录</strong>"));
        assert_eq!(views[0].blocks[1].kind, "text");
        assert!(views[0].blocks[1].html.contains("<code>&lt;x&gt;</code>"));
        let tool = &views[0].blocks[2];
        assert_eq!(tool.kind, "tool");
        assert_eq!(tool.name, "bash");
        assert_eq!(tool.summary, "ls -l");
        assert_eq!(tool.status, "完成");
        assert_eq!(tool.output, "total 0");
        assert!(tool.truncated);
        assert_eq!(tool.href, "/s/ses_s/part/msg_a/2");
        assert_eq!(views[1].role, "用户");
        assert!(views[1].blocks[0].html.contains("你好"));
        assert_eq!(views[1].time, "刚刚");
    }

    #[test]
    fn error_tool_keeps_message() {
        let views = messages_from(&sample(), "ses_s", 10_000);
        let tool = &views[0].blocks[3].children[0];
        assert_eq!(tool.error, "没有这个文件");
        assert_eq!(tool.status, "失败");
    }

    #[test]
    fn part_from_returns_full_output() {
        let text = "x".repeat(3000);
        let message = json!({
            "id": "msg_b",
            "type": "assistant",
            "content": [
                {"type": "tool", "id": "t", "name": "bash", "state": {"status": "completed", "input": {"command": "cat"}, "content": [{"type": "text", "text": text}]}}
            ]
        });
        let truncated = part_from(&message, "ses_s", "msg_b", 0, true).unwrap();
        assert!(truncated.truncated);
        assert_eq!(truncated.output.chars().count(), 2000);
        let full = part_from(&message, "ses_s", "msg_b", 0, false).unwrap();
        assert!(!full.truncated);
        assert_eq!(full.output.chars().count(), 3000);
        assert!(part_from(&message, "ses_s", "msg_b", 9, false).is_none());
    }

    #[test]
    fn skips_empty_and_unknown_parts() {
        let message = json!({
            "id": "msg_c",
            "type": "assistant",
            "time": {"created": 1},
            "content": [{"type": "text", "text": "  "}, {"type": "reasoning", "text": ""}]
        });
        assert!(messages_from(&json!({"data": [message]}), "s", 1).is_empty());
    }

    fn tool_part(id: &str, name: &str) -> Value {
        json!({
            "type": "tool",
            "id": id,
            "name": name,
            "state": {"status": "completed", "input": {"pattern": "x", "filePath": "/a"}, "content": []}
        })
    }

    #[test]
    fn groups_consecutive_explore_tools() {
        let value = json!({"data": [{
            "id": "m1",
            "type": "assistant",
            "finish": "stop",
            "time": {"created": 1},
            "content": [
                tool_part("a", "read"),
                tool_part("b", "grep"),
                {"type": "text", "text": "结果"}
            ]
        }]});
        let views = messages_from(&value, "s", 1);
        assert_eq!(views[0].blocks.len(), 2);
        assert_eq!(views[0].blocks[0].kind, "explore");
        assert_eq!(views[0].blocks[0].children.len(), 2);
        assert!(views[0].blocks[0].summary.contains("2 项"));
        assert_eq!(views[0].blocks[1].kind, "text");
    }

    #[test]
    fn absorbs_pure_explore_follow_up() {
        let value = json!({"data": [
            {
                "id": "m1",
                "type": "assistant",
                "finish": "tool-calls",
                "time": {"created": 1},
                "content": [tool_part("a", "read")]
            },
            {
                "id": "m2",
                "type": "assistant",
                "finish": "tool-calls",
                "time": {"created": 2},
                "content": [tool_part("b", "glob")]
            },
            {
                "id": "m3",
                "type": "assistant",
                "finish": "stop",
                "time": {"created": 3},
                "content": [{"type": "text", "text": "完"}]
            }
        ]});
        let views = messages_from(&value, "s", 3);
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].blocks[0].kind, "explore");
        assert_eq!(views[0].blocks[0].children.len(), 2);
        assert_eq!(views[1].id, "m3");
    }

    #[test]
    fn does_not_absorb_finished_explore_message() {
        let value = json!({"data": [
            {
                "id": "m1",
                "type": "assistant",
                "finish": "tool-calls",
                "time": {"created": 1},
                "content": [tool_part("a", "read")]
            },
            {
                "id": "m2",
                "type": "assistant",
                "finish": "stop",
                "time": {"created": 2},
                "content": [tool_part("b", "glob")]
            }
        ]});
        let views = messages_from(&value, "s", 2);
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].blocks[0].children.len(), 1);
        assert_eq!(views[1].blocks[0].children.len(), 1);
    }

    #[test]
    fn edit_tool_carries_diff() {
        let message = json!({
            "id": "m_edit",
            "type": "assistant",
            "time": {"created": 1},
            "content": [{
                "type": "tool",
                "id": "t",
                "name": "edit",
                "state": {
                    "status": "completed",
                    "input": {"filePath": "/tmp/a"},
                    "content": [],
                    "metadata": {"files": [{"file": "/tmp/a", "status": "modified", "additions": 1, "deletions": 0, "patch": "@@ -1,1 +1,2 @@\n a\n+b\n"}]}
                }
            }]
        });
        let views = messages_from(&json!({"data": [message]}), "s", 1);
        let block = &views[0].blocks[0];
        let diff = block.diff.as_ref().unwrap();
        assert_eq!(diff.files.len(), 1);
        assert_eq!(diff.files[0].unified.len(), 3);
        assert_eq!(diff.files[0].unified[2].kind, "add");
        assert!(block.code.is_empty());
    }

    #[test]
    fn write_tool_carries_code_and_truncates() {
        let body = "x".repeat(13000);
        let message = json!({
            "id": "m_w",
            "type": "assistant",
            "time": {"created": 1},
            "content": [{
                "type": "tool",
                "id": "t",
                "name": "write",
                "state": {
                    "status": "completed",
                    "input": {"path": "/tmp/w.txt", "content": body},
                    "content": []
                }
            }]
        });
        let views = messages_from(&json!({"data": [message]}), "s", 1);
        let block = &views[0].blocks[0];
        assert_eq!(block.code_path, "/tmp/w.txt");
        assert_eq!(block.code.chars().count(), TRUNCATE_TEXT_CHARS);
        assert!(block.truncated);
        assert!(block.href.ends_with("/part/m_w/0"));
    }

    #[test]
    fn long_text_part_is_truncated_with_full_link() {
        let body = "y".repeat(13000);
        let message = json!({
            "id": "m_long",
            "type": "assistant",
            "time": {"created": 1},
            "content": [{"type": "text", "text": body}]
        });
        let views = messages_from(&json!({"data": [message]}), "ses_s", 1);
        let block = &views[0].blocks[0];
        assert!(block.truncated);
        assert_eq!(block.href, "/s/ses_s/part/m_long/0");
        let full = part_from(
            &json!({"id": "m_long", "type": "assistant", "content": [{"type": "text", "text": body}]}),
            "ses_s",
            "m_long",
            0,
            false,
        )
        .unwrap();
        assert!(!full.truncated);
        assert!(full.html.contains(&"y".repeat(13000)));
    }
}
