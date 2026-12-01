//! 会话待发送队列（inbox）：首屏渲染与 `/s/{id}/live` 增量共用。
//!
//! 数据来自 `/api/session/{id}/inbox`。`synthetic` 是服务端注入的内部提醒，
//! 旧版不展示也不允许取消，这里同样过滤掉。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use askama::Template;
use serde_json::Value;

#[derive(Template)]
#[template(path = "inbox.html")]
pub struct InboxFrag {
    pub inbox_items: Vec<InboxItem>,
    pub inbox_count: usize,
    pub inbox_next: String,
}

#[derive(Clone)]
pub struct InboxItem {
    pub id: String,
    pub kind: &'static str,
    pub delivery: &'static str,
    pub delivery_text: &'static str,
    pub toggle_text: &'static str,
    /// 原文，放在 `title` 里。
    pub text: String,
    /// 列表里显示的文本；空正文写成「(无文本)」。
    pub display: String,
}

pub fn items_from(value: &Value) -> Vec<InboxItem> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in list {
        let kind = match item.get("type").and_then(|v| v.as_str()).unwrap_or("") {
            "synthetic" => continue,
            "compaction" => "压缩",
            "move" => "移动",
            _ => "待发送",
        };
        let steer = item.get("delivery").and_then(|v| v.as_str()) == Some("steer");
        let payload = item.get("payload");
        let text = payload
            .and_then(|p| p.get("text").and_then(|v| v.as_str()))
            .or_else(|| {
                payload
                    .and_then(|p| p.get("location"))
                    .and_then(|l| l.get("directory"))
                    .and_then(|v| v.as_str())
            })
            .or_else(|| payload.and_then(|p| p.get("directory")).and_then(|v| v.as_str()))
            .unwrap_or("")
            .to_string();
        out.push(InboxItem {
            id: item
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            kind,
            delivery: if steer { "steer" } else { "queue" },
            delivery_text: if steer { "插话" } else { "排队" },
            toggle_text: if steer { "改为排队" } else { "改为插话" },
            display: if text.is_empty() {
                "(无文本)".to_string()
            } else {
                text.clone()
            },
            text,
        });
    }
    out
}

/// 行头照 TUI 的 QueuedPromptDock：`N queued · 下一条正文`，换行压成空格。
pub fn view(items: Vec<InboxItem>) -> InboxFrag {
    let inbox_next = items
        .first()
        .map(|it| {
            it.text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    InboxFrag {
        inbox_count: items.len(),
        inbox_next,
        inbox_items: items,
    }
}

/// 队列指纹：只随条目本身变化，供 `/s/{id}/live` 判断是否需要重传片段。
pub fn hash_of(items: &[InboxItem]) -> String {
    let mut hasher = DefaultHasher::new();
    for item in items {
        item.id.hash(&mut hasher);
        item.kind.hash(&mut hasher);
        item.delivery.hash(&mut hasher);
        item.text.hash(&mut hasher);
    }
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_synthetic_and_maps_kinds() {
        let value = serde_json::json!({ "data": [
            { "id": "a", "type": "user", "delivery": "queue", "payload": { "text": "排队一" } },
            { "id": "b", "type": "user", "delivery": "steer", "payload": { "text": "插话一" } },
            { "id": "c", "type": "compaction", "delivery": "steer", "payload": {} },
            { "id": "d", "type": "move", "delivery": "queue", "payload": { "directory": "/tmp/x" } },
            { "id": "e", "type": "synthetic", "payload": { "text": "内部提醒" } },
        ] });
        let items = items_from(&value);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].kind, "待发送");
        assert_eq!(items[0].delivery, "queue");
        assert_eq!(items[0].toggle_text, "改为插话");
        assert_eq!(items[1].delivery, "steer");
        assert_eq!(items[1].toggle_text, "改为排队");
        assert_eq!(items[2].kind, "压缩");
        assert_eq!(items[3].kind, "移动");
        assert_eq!(items[3].text, "/tmp/x");
    }

    #[test]
    fn next_text_collapses_newlines() {
        let value = serde_json::json!({ "data": [
            { "id": "a", "type": "user", "payload": { "text": " 第一行\n第二行 " } },
            { "id": "b", "type": "user", "payload": { "text": "第二条" } },
        ] });
        let frag = view(items_from(&value));
        assert_eq!(frag.inbox_count, 2);
        assert_eq!(frag.inbox_next, "第一行 第二行");
    }

    #[test]
    fn empty_text_shows_placeholder() {
        let value = serde_json::json!({ "data": [
            { "id": "a", "type": "user", "delivery": "queue", "payload": {} },
        ] });
        let frag = view(items_from(&value));
        assert_eq!(frag.inbox_items[0].display, "(无文本)");
        assert_eq!(frag.inbox_next, "");
    }

    #[test]
    fn hash_tracks_delivery_and_text() {
        let a = view(items_from(&serde_json::json!({ "data": [
            { "id": "a", "type": "user", "delivery": "queue", "payload": { "text": "一" } },
        ] })));
        let b = view(items_from(&serde_json::json!({ "data": [
            { "id": "a", "type": "user", "delivery": "steer", "payload": { "text": "一" } },
        ] })));
        assert_ne!(hash_of(&a.inbox_items), hash_of(&b.inbox_items));
        assert_eq!(hash_of(&a.inbox_items), hash_of(&a.inbox_items));
    }
}
