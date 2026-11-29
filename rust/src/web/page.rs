//! 分页参数与查询串拼接。

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use super::forms;

#[allow(dead_code)] // 阶段 2 的列表页与会话页分页使用。
pub const DEFAULT_PAGE_SIZE: usize = 50;
#[allow(dead_code)] // 阶段 2 的列表页与会话页分页使用。
pub const MAX_PAGE_SIZE: usize = 200;

/// 查询参数保留 RFC 3986 未保留字符，其余一律百分号编码（空格编码为 `%20`）。
const QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[allow(dead_code)] // 阶段 2 的列表页与会话页分页使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageSpec {
    pub n: usize,
    pub cursor: Option<String>,
}

#[allow(dead_code)] // 阶段 2 的列表页与会话页分页使用。
impl PageSpec {
    pub fn from_query(qs: &str) -> PageSpec {
        let pairs = forms::parse_urlencoded(qs.as_bytes());
        let n = forms::field(&pairs, "n")
            .and_then(|v| v.parse::<usize>().ok())
            .map(|v| v.clamp(1, MAX_PAGE_SIZE))
            .unwrap_or(DEFAULT_PAGE_SIZE);
        let cursor = forms::field(&pairs, "cursor")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string());
        PageSpec { n, cursor }
    }
}

/// 拼接路径与查询串：空值跳过；全部为空时原样返回路径。
pub fn query_url(path: &str, params: &[(&str, &str)]) -> String {
    let mut out = String::from(path);
    let mut first = !path.contains('?');
    for (key, value) in params {
        if value.is_empty() {
            continue;
        }
        out.push(if first { '?' } else { '&' });
        first = false;
        out.push_str(&utf8_percent_encode(key, QUERY_SET).to_string());
        out.push('=');
        out.push_str(&utf8_percent_encode(value, QUERY_SET).to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_clamps() {
        assert_eq!(PageSpec::from_query("").n, 50);
        assert_eq!(PageSpec::from_query("n=abc").n, 50);
        assert_eq!(PageSpec::from_query("n=0").n, 1);
        assert_eq!(PageSpec::from_query("n=999").n, 200);
        assert_eq!(PageSpec::from_query("n=20").n, 20);
    }

    #[test]
    fn keeps_cursor_and_rejects_blank() {
        assert_eq!(
            PageSpec::from_query("cursor=abc%2Fdef").cursor.as_deref(),
            Some("abc/def")
        );
        assert_eq!(PageSpec::from_query("cursor=").cursor, None);
        assert_eq!(PageSpec::from_query("").cursor, None);
    }

    #[test]
    fn query_url_encodes_and_skips_empty() {
        assert_eq!(
            query_url("/", &[("q", "中 x"), ("cursor", ""), ("n", "20")]),
            "/?q=%E4%B8%AD%20x&n=20"
        );
        assert_eq!(query_url("/s/abc", &[]), "/s/abc");
        assert_eq!(query_url("/", &[("a", "1")]), "/?a=1");
    }
}
