//! 表单与 cookie 解析：不依赖 axum 的 `Form` 提取器，非法输入按字面保留。

use axum::http::header::COOKIE;
use axum::http::HeaderMap;

/// 解析 `application/x-www-form-urlencoded` 请求体。
///
/// - `+` 转为空格；
/// - `%XX` 合法时解码，非法时保留字面 `%` 并继续；
/// - 无值的字段记为空串；
/// - 非 UTF-8 字节按替换字符处理，不 panic。
pub fn parse_urlencoded(body: &[u8]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in body.split(|b| *b == b'&') {
        if pair.is_empty() {
            continue;
        }
        let mut it = pair.splitn(2, |b| *b == b'=');
        let key = it.next().unwrap_or(&[]);
        let value = it.next().unwrap_or(&[]);
        out.push((decode_component(key), decode_component(value)));
    }
    out
}

fn decode_component(raw: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'+' => {
                bytes.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < raw.len() => match (hex(raw[i + 1]), hex(raw[i + 2])) {
                (Some(high), Some(low)) => {
                    bytes.push(high * 16 + low);
                    i += 3;
                }
                _ => {
                    bytes.push(b'%');
                    i += 1;
                }
            },
            b => {
                bytes.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 取第一个同名 cookie 的值，去掉首尾空格；重名时不拼接。
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get(COOKIE)?.to_str().ok()?;
    for part in raw.split(';') {
        let part = part.trim();
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        if key.trim() == name {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// 取第一个同名表单字段的值。
pub fn field<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{header, HeaderValue};

    #[test]
    fn parses_urlencoded_values() {
        let got = parse_urlencoded(b"q=%E4%B8%AD+x&empty=&flag");
        assert_eq!(
            got,
            vec![
                ("q".to_string(), "中 x".to_string()),
                ("empty".to_string(), String::new()),
                ("flag".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn malformed_percent_stays_literal() {
        let got = parse_urlencoded(b"a=%zz%2");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, "%zz%2");
    }

    #[test]
    fn cookie_takes_first_named_value() {
        let mut h = HeaderMap::new();
        h.insert(
            header::COOKIE,
            HeaderValue::from_static("x=1; ocs_csrf=abc; ocs_csrf=def"),
        );
        assert_eq!(cookie(&h, "ocs_csrf").as_deref(), Some("abc"));
        assert_eq!(cookie(&h, "missing"), None);
    }

    #[test]
    fn field_takes_first_value() {
        let pairs = vec![
            ("a".to_string(), "1".to_string()),
            ("a".to_string(), "2".to_string()),
        ];
        assert_eq!(field(&pairs, "a"), Some("1"));
        assert_eq!(field(&pairs, "b"), None);
    }
}
