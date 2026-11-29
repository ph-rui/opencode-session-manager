//! SSE 里同一批 data: 图也摘掉（§8.47）。
//!
//! 按行改写：只认 `data:` 开头的行，只认 type === 'session.tool.success'；
//! 其余（event: / 注释 / 心跳 / 别的 session.* / 解析失败）一个字节都不动。
//! 行缓冲按换行切，多字节汉字不会被切开；帧边界与换行照旧。

use std::collections::VecDeque;
use std::io;

use bytes::Bytes;
use futures_util::{stream, Stream};
use serde_json::Value;

/// 单行超 8MB 还没换行就原样放出去（自保，不无限攒内存）。
pub const SSE_MAX_LINE: usize = 8 * 1024 * 1024;

/// 就地摘掉一个 SSE 事件里的 data: 图，返回摘掉几处（0 = 没动）。纯函数。
pub fn strip_sse_data(json: &mut Value) -> usize {
    if json.get("type").and_then(|t| t.as_str()) != Some("session.tool.success") {
        return 0;
    }
    let Some(items) = json
        .get_mut("data")
        .and_then(|d| d.get_mut("content"))
        .and_then(|c| c.as_array_mut())
    else {
        return 0;
    };
    let mut n = 0;
    for it in items.iter_mut() {
        let Some(obj) = it.as_object_mut() else { continue };
        let Some(uri) = obj.get("uri").and_then(|v| v.as_str()) else {
            continue;
        };
        if !uri.starts_with("data:") {
            continue;
        }
        let len = uri.encode_utf16().count();
        obj.insert("omitted".to_string(), Value::from(len));
        obj.insert("uri".to_string(), Value::from(""));
        n += 1;
    }
    n
}

/// 一行 SSE → 改写后的整行（含换行）；不需要改时返回 None。
pub fn strip_sse_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("data:")?;
    let mut json: Value = serde_json::from_str(rest).ok()?;
    if strip_sse_data(&mut json) == 0 {
        return None;
    }
    Some(format!("data: {json}\n"))
}

fn rewrite_line_bytes(line: &[u8]) -> Vec<u8> {
    if !line.starts_with(b"data:") {
        let mut out = Vec::with_capacity(line.len() + 1);
        out.extend_from_slice(line);
        out.push(b'\n');
        return out;
    }
    match std::str::from_utf8(line) {
        Ok(s) => match strip_sse_line(s) {
            Some(new) => new.into_bytes(),
            None => {
                let mut out = Vec::with_capacity(line.len() + 1);
                out.extend_from_slice(line);
                out.push(b'\n');
                out
            }
        },
        Err(_) => {
            let mut out = Vec::with_capacity(line.len() + 1);
            out.extend_from_slice(line);
            out.push(b'\n');
            out
        }
    }
}

struct SseState<S> {
    inner: std::pin::Pin<Box<S>>,
    buf: Vec<u8>,
    out: VecDeque<Bytes>,
    finished: bool,
}

fn drain_lines(buf: &mut Vec<u8>, out: &mut VecDeque<Bytes>) {
    while let Some(i) = buf.iter().position(|&b| b == b'\n') {
        let line: Vec<u8> = buf.drain(..=i).collect();
        out.push_back(Bytes::from(rewrite_line_bytes(&line[..line.len() - 1])));
    }
    if buf.len() > SSE_MAX_LINE {
        out.push_back(Bytes::from(std::mem::take(buf)));
    }
}

/// 把上游的 SSE 字节流接成「按行改写」的流。结构与帧边界一个字节不动，只换 data: 行。
pub fn sse_stream<S>(inner: S) -> impl Stream<Item = Result<Bytes, io::Error>> + Send + 'static
where
    S: Stream<Item = Result<Bytes, reqwest::Error>> + Send + 'static,
{
    let state = SseState {
        inner: Box::pin(inner),
        buf: Vec::new(),
        out: VecDeque::new(),
        finished: false,
    };
    stream::unfold(state, |mut st| async move {
        loop {
            if let Some(chunk) = st.out.pop_front() {
                return Some((Ok(chunk), st));
            }
            if st.finished {
                return None;
            }
            match futures_util::future::poll_fn(|cx| st.inner.as_mut().poll_next(cx)).await {
                Some(Ok(chunk)) => {
                    st.buf.extend_from_slice(&chunk);
                    drain_lines(&mut st.buf, &mut st.out);
                }
                Some(Err(e)) => {
                    st.finished = true;
                    return Some((Err(io::Error::other(e.to_string())), st));
                }
                None => {
                    st.finished = true;
                    if !st.buf.is_empty() {
                        let tail = std::mem::take(&mut st.buf);
                        match std::str::from_utf8(&tail) {
                            Ok(s) => match strip_sse_line(s) {
                                Some(new) => st.out.push_back(Bytes::from(new)),
                                None => st.out.push_back(Bytes::from(tail)),
                            },
                            Err(_) => st.out.push_back(Bytes::from(tail)),
                        }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;
    use serde_json::json;

    #[test]
    fn only_tool_success_payloads_are_touched() {
        let mut other = json!({"type": "session.updated", "data": {"content": [{"uri": "data:x"}]}});
        assert_eq!(strip_sse_data(&mut other), 0);
        let mut ok = json!({
            "type": "session.tool.success",
            "data": {"content": [
                {"type": "text", "text": "done"},
                {"type": "file", "uri": "data:image/png;base64,AA", "name": "a.png"},
                {"type": "file", "uri": "file:///tmp/a.png", "name": "b.png"}
            ]}
        });
        assert_eq!(strip_sse_data(&mut ok), 1);
        assert_eq!(ok["data"]["content"][0]["text"], "done");
        assert_eq!(ok["data"]["content"][1]["uri"], "");
        assert_eq!(ok["data"]["content"][1]["omitted"], 24);
        assert_eq!(ok["data"]["content"][2]["uri"], "file:///tmp/a.png");
    }

    #[test]
    fn non_data_lines_pass_through() {
        assert!(strip_sse_line("event: message").is_none());
        assert!(strip_sse_line(": heartbeat").is_none());
        assert!(strip_sse_line("data: not json").is_none());
        assert!(strip_sse_line("data: {\"type\":\"session.updated\"}").is_none());
    }

    #[test]
    fn rewritten_line_keeps_shape() {
        let line = "data: {\"type\":\"session.tool.success\",\"data\":{\"content\":[{\"uri\":\"data:abc\"}]}}";
        let out = strip_sse_line(line).unwrap();
        assert!(out.starts_with("data: {"));
        assert!(out.ends_with("}\n"));
        assert!(out.contains("\"omitted\":8"));
        assert!(out.contains("\"uri\":\"\""));
    }

    #[tokio::test]
    async fn stream_reassembles_split_lines() {
        // 把一个事件拆成 3 个 chunk，其中一处正好切在汉字中间
        let ev = "data: {\"type\":\"session.tool.success\",\"data\":{\"content\":[{\"uri\":\"data:abc\"}],\"text\":\"完成\"}}\n\n";
        let bytes = ev.as_bytes();
        let start = ev.find("完成").expect("事件里应当有汉字");
        let cut1 = start + 1; // 切在汉字中间，验证跨 chunk 不会被切坏
        let chunk_a = Bytes::copy_from_slice(&bytes[..cut1]);
        let chunk_b = Bytes::copy_from_slice(&bytes[cut1..cut1 + 1]);
        let chunk_c = Bytes::copy_from_slice(&bytes[cut1 + 1..]);
        let upstream = stream::iter(vec![
            Ok::<Bytes, reqwest::Error>(chunk_a),
            Ok(chunk_b),
            Ok(chunk_c),
        ]);
        let collected: Vec<Bytes> = sse_stream(upstream)
            .map(|r| r.unwrap())
            .collect()
            .await;
        let all: Vec<u8> = collected.into_iter().flat_map(|b| b.to_vec()).collect();
        let text = String::from_utf8(all).unwrap();
        assert!(text.ends_with("\n\n"));
        assert!(text.contains("\"uri\":\"\""));
        assert!(text.contains("完成"));
        assert!(text.starts_with("data: {"));
    }
}
