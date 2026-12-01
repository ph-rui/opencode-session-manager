//! 最近打开的会话标签（会话页顶部的标签栏）。
//!
//! 标签列表是浏览器本地的数据，原来只写在 localStorage 里。整页导航时 SSR
//! 读不到它，首帧只能画当前一个标签，等 WASM 就位后再补出其余标签 —— 标签
//! 先消失再出现，看起来就是闪一下。
//!
//! 现在 WASM 每次改标签都同步写一份 `ocs_tabs` cookie，SSR 按同一份列表渲染
//! 首帧，导航前后标签栏一致。cookie 值用百分号编码，与 WASM 的
//! `encodeURIComponent` 同一种写法。

use axum::http::HeaderMap;
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::web::forms;
use crate::web::sessions::valid_session_id;

/// 与旧版 `TABS_MAX` 一致：最多保留 8 个标签，超出丢最左边那个。
pub const TABS_MAX: usize = 8;
/// 标签标题最多留 30 个字符。标签本身最宽 220px，超出部分显示时也是省略号；
/// 限长是为了让整份列表稳定放进一个 cookie：按 4 字节字符百分号编码后
/// 每字符 12 字节算，8 个标签也在 4KB 以内。
pub const TITLE_MAX: usize = 30;
/// 会话 id 的长度上限。正常 id 是 `ses_` 加 20 来位；限长同样是给 cookie 留余量。
pub const ID_MAX: usize = 80;
pub const COOKIE: &str = "ocs_tabs";

/// 与 `encodeURIComponent` 保留的字符集一致，避免两边的编码写法不同。
const COOKIE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub title: String,
}

/// 模板用的一项；`active` 表示是不是当前会话。
pub struct TabView {
    pub id: String,
    pub title: String,
    pub active: bool,
}

fn one_line(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if c == '\t' || c == '\n' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn trim_title(value: &str) -> String {
    one_line(value).chars().take(TITLE_MAX).collect()
}

/// 解析 `id\ttitle` 每行一项的存储格式。坏行（id 为空或字符不合规）直接丢掉，
/// cookie 里的内容不可信，不能原样进到链接和 DOM 里。
pub fn parse(text: &str) -> Vec<Tab> {
    let mut out: Vec<Tab> = Vec::new();
    for line in text.lines() {
        let (id, title) = line.split_once('\t').unwrap_or((line, ""));
        let id = id.trim();
        if !valid_session_id(id) || id.len() > ID_MAX || out.iter().any(|tab| tab.id == id) {
            continue;
        }
        out.push(Tab {
            id: id.to_string(),
            title: trim_title(title),
        });
    }
    if out.len() > TABS_MAX {
        out.drain(0..out.len() - TABS_MAX);
    }
    out
}

pub fn format(tabs: &[Tab]) -> String {
    tabs.iter()
        .map(|tab| format!("{}\t{}", tab.id, one_line(&tab.title)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 打开会话：已有就更新标题，没有就追加；超过 8 个丢最左边。
pub fn touch(tabs: &mut Vec<Tab>, id: &str, title: &str) {
    if !valid_session_id(id) {
        return;
    }
    let title = trim_title(title);
    if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
        if !title.is_empty() && tab.title != title {
            tab.title = title;
        }
    } else {
        tabs.push(Tab {
            id: id.to_string(),
            title,
        });
    }
    if tabs.len() > TABS_MAX {
        tabs.drain(0..tabs.len() - TABS_MAX);
    }
}

pub fn encode(tabs: &[Tab]) -> String {
    utf8_percent_encode(&format(tabs), COOKIE_SET).to_string()
}

pub fn decode(raw: &str) -> Vec<Tab> {
    let text = percent_decode_str(raw).decode_utf8_lossy();
    parse(&text)
}

/// 从请求 cookie 里取标签列表（没带或解不出就是空）。
pub fn from_headers(headers: &HeaderMap) -> Vec<Tab> {
    forms::cookie(headers, COOKIE)
        .map(|raw| decode(&raw))
        .unwrap_or_default()
}

pub fn cookie_line(tabs: &[Tab]) -> String {
    format!(
        "{COOKIE}={}; Path=/; SameSite=Lax; Max-Age=31536000",
        encode(tabs)
    )
}

pub fn views(tabs: &[Tab], active: &str) -> Vec<TabView> {
    tabs.iter()
        .map(|tab| TabView {
            id: tab.id.clone(),
            title: tab.title.clone(),
            active: tab.id == active,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn tab(id: &str, title: &str) -> Tab {
        Tab {
            id: id.to_string(),
            title: title.to_string(),
        }
    }

    #[test]
    fn parse_reads_lines_and_drops_bad_ids() {
        let list = parse("ses_a\t甲\n\nses_b\t乙\nbad id\t丙\nses_a\t重复");
        assert_eq!(list, vec![tab("ses_a", "甲"), tab("ses_b", "乙")]);
    }

    #[test]
    fn parse_keeps_only_last_eight() {
        let text = (0..10)
            .map(|i| format!("ses_{i}\t标签{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let list = parse(&text);
        assert_eq!(list.len(), TABS_MAX);
        assert_eq!(list[0].id, "ses_2");
        assert_eq!(list[TABS_MAX - 1].id, "ses_9");
    }

    #[test]
    fn touch_appends_updates_and_trims() {
        let mut list = Vec::new();
        touch(&mut list, "ses_a", "甲");
        touch(&mut list, "ses_b", "乙");
        touch(&mut list, "ses_a", "新标题");
        assert_eq!(list, vec![tab("ses_a", "新标题"), tab("ses_b", "乙")]);
        for i in 0..TABS_MAX {
            touch(&mut list, &format!("ses_x{i}"), "x");
        }
        assert_eq!(list.len(), TABS_MAX);
        assert_eq!(list[TABS_MAX - 1].id, "ses_x7");
    }

    #[test]
    fn touch_ignores_empty_and_invalid_ids() {
        let mut list = vec![tab("ses_a", "甲")];
        touch(&mut list, "", "乙");
        touch(&mut list, "ses_b/../x", "乙");
        assert_eq!(list, vec![tab("ses_a", "甲")]);
    }

    #[test]
    fn title_is_single_line_and_capped() {
        let mut list = Vec::new();
        touch(&mut list, "ses_a", "换\n行");
        assert_eq!(list[0].title, "换 行");
        touch(&mut list, "ses_b", &"长".repeat(80));
        assert_eq!(list[1].title.chars().count(), TITLE_MAX);
    }

    #[test]
    fn cookie_roundtrip_keeps_chinese_and_punctuation() {
        let list = vec![tab("ses_a", "串口工具, 4: 列头"), tab("ses_b", "100% 完成")];
        let raw = encode(&list);
        assert!(!raw.contains(' ') && !raw.contains(';') && !raw.contains(','));
        assert_eq!(decode(&raw), list);
    }

    #[test]
    fn decode_does_not_panic_on_broken_utf8() {
        let list = decode("ses_a%09%E7");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "ses_a");
    }

    #[test]
    fn from_headers_reads_cookie() {
        let mut headers = HeaderMap::new();
        let raw = encode(&[tab("ses_a", "甲")]);
        headers.insert(
            axum::http::header::COOKIE,
            HeaderValue::from_str(&format!("a=1; {COOKIE}={raw}; b=2")).unwrap(),
        );
        assert_eq!(from_headers(&headers), vec![tab("ses_a", "甲")]);
        assert!(from_headers(&HeaderMap::new()).is_empty());
    }

    #[test]
    fn views_marks_active() {
        let list = vec![tab("ses_a", "甲"), tab("ses_b", "乙")];
        let views = views(&list, "ses_b");
        assert!(!views[0].active);
        assert!(views[1].active);
    }
}
