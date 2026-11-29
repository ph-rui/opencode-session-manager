//! 消息列表里摘掉面板不显示的 data: 图（§8.37）。
//!
//! 只认「会话消息列表」这一条 URL；只动 state.content[].uri 的 data: URL，
//! text/name/mime 一个不碰，结构还是原样。任何一步不认识就原样发。

use axum::http::Method;
use serde_json::Value;

/// ^/api/session/[^/?]+/message(\?|$)
pub fn is_message_list_url(method: &Method, status: u16, url: &str, content_type: &str) -> bool {
    method == Method::GET
        && status == 200
        && message_list_path(url)
        && content_type.to_ascii_lowercase().contains("json")
}

fn message_list_path(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("/api/session/") else {
        return false;
    };
    // 会话 ID 段：到 / 或 ? 为止，且至少一个字符
    let Some(idx) = rest.find(['/', '?']) else {
        return false;
    };
    if idx == 0 {
        return false;
    }
    let after = &rest[idx..];
    let Some(tail) = after.strip_prefix("/message") else {
        return false;
    };
    tail.is_empty() || tail.starts_with('?')
}

fn strip_items(items: &mut [Value]) -> usize {
    let mut n = 0;
    for it in items.iter_mut() {
        let Some(obj) = it.as_object_mut() else {
            continue;
        };
        let Some(uri) = obj.get("uri").and_then(|v| v.as_str()) else {
            continue;
        };
        if !uri.starts_with("data:") {
            continue;
        }
        // Node 记的是 uri.length（UTF-16 码元）；data: URL 是 ASCII，和字节数一致。
        let len = uri.encode_utf16().count();
        obj.insert("omitted".to_string(), Value::from(len));
        obj.insert("uri".to_string(), Value::from(""));
        n += 1;
    }
    n
}

/// 就地摘图，返回摘掉几处（0 = 没动，调用方原样发）。
pub fn strip_tool_uris(json: &mut Value) -> usize {
    let Some(list) = json.get_mut("data").and_then(|d| d.as_array_mut()) else {
        return 0;
    };
    let mut n = 0;
    for msg in list.iter_mut() {
        let Some(content) = msg.get_mut("content").and_then(|c| c.as_array_mut()) else {
            continue;
        };
        for part in content.iter_mut() {
            let Some(items) = part
                .get_mut("state")
                .and_then(|s| s.get_mut("content"))
                .and_then(|c| c.as_array_mut())
            else {
                continue;
            };
            n += strip_items(items);
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const IMG: &str = "data:image/png;base64,AAAA";

    #[test]
    fn message_list_url_recognition() {
        assert!(message_list_path("/api/session/abc/message"));
        assert!(message_list_path("/api/session/abc/message?limit=10"));
        assert!(!message_list_path("/api/session/abc/message/xyz"));
        assert!(!message_list_path("/api/session//message"));
        assert!(!message_list_path("/api/session/abc/messages"));
        assert!(!message_list_path("/api/event"));
        assert!(is_message_list_url(
            &Method::GET,
            200,
            "/api/session/abc/message",
            "application/json"
        ));
        assert!(!is_message_list_url(
            &Method::POST,
            200,
            "/api/session/abc/message",
            "application/json"
        ));
    }

    #[test]
    fn only_data_uris_are_stripped() {
        let mut v = json!({
            "data": [{
                "content": [{
                    "state": {
                        "content": [
                            {"type": "text", "text": "hi", "uri": "file:///tmp/a.png", "name": "a.png", "mime": "image/png"},
                            {"type": "file", "uri": IMG, "name": "b.png", "mime": "image/png"}
                        ]
                    }
                }]
            }]
        });
        assert_eq!(strip_tool_uris(&mut v), 1);
        let items = &v["data"][0]["content"][0]["state"]["content"];
        assert_eq!(items[0]["uri"], "file:///tmp/a.png");
        assert_eq!(items[1]["uri"], "");
        assert_eq!(items[1]["omitted"], IMG.len());
        assert_eq!(items[1]["name"], "b.png");
        assert_eq!(items[1]["mime"], "image/png");
    }

    #[test]
    fn unknown_shape_is_untouched() {
        let mut v = json!({"data": "not a list"});
        assert_eq!(strip_tool_uris(&mut v), 0);
        let mut v2 = json!({"data": [{"content": [{"type": "text"}]}]});
        assert_eq!(strip_tool_uris(&mut v2), 0);
        assert_eq!(v2["data"][0]["content"][0]["type"], "text");
    }
}
