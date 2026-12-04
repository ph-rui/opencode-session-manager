//! 与 DOM 无关的纯计算，宿主上可直接跑单测。

/// 分栏最小宽度，与旧版 `setupResizers` 一致。
pub const MIN_SIDE: f64 = 280.0;
/// 分栏槽宽度；右侧至少留出的对话区宽度。
pub const SIDE_GAP: f64 = 22.0;
pub const MIN_CHAT: f64 = 320.0;
/// 「贴着底」的判定，与旧版 `BOTTOM_SLACK` 一致。
pub const BOTTOM_SLACK: f64 = 80.0;
/// 真正贴底（1px 内）的判定，与旧版 `BOTTOM_EXACT` 一致。
pub const BOTTOM_EXACT: f64 = 2.0;

/// 把指针位置换算成分栏宽度。主区太窄时退回最小宽度，避免 max < min。
pub fn clamp_side(client_x: f64, shell_left: f64, shell_width: f64) -> f64 {
    let max = (shell_width - SIDE_GAP - MIN_CHAT).max(MIN_SIDE);
    (client_x - shell_left).clamp(MIN_SIDE, max)
}

pub fn near_bottom(top: f64, height: f64, client: f64) -> bool {
    height - top - client < BOTTOM_SLACK
}

/// 真正贴底：用来分清「用户上滑 30px」和「容器变矮后 scrollTop 变小、
/// 但人已经落到新底部」。
pub fn at_bottom_exact(top: f64, height: f64, client: f64) -> bool {
    height - top - client < BOTTOM_EXACT
}

/// 滚动位置按「顶部可见的那条消息 + 它距容器顶的偏移」保存，不存纯像素：
/// 加载更早的消息、图片变高或窗口变宽时，绝对像素会错位。
#[derive(Clone, Debug, PartialEq)]
pub struct ScrollMemo {
    pub id: String,
    pub off: f64,
    pub top: f64,
    pub bottom: bool,
}

/// 存档格式：`偏移|顶部像素|是否贴底|消息 ID`。ID 放最后，允许自带 `|`。
pub fn parse_memo(text: &str) -> Option<ScrollMemo> {
    let mut parts = text.splitn(4, '|');
    let first = parts.next()?.trim();
    let second = parts.next()?.trim();
    match (parts.next(), parts.next()) {
        (Some(third), Some(id)) => Some(ScrollMemo {
            id: id.to_string(),
            off: first.parse().ok()?,
            top: second.parse().ok()?,
            bottom: third.trim() == "1",
        }),
        // 旧格式 `顶部像素|是否贴底`：升级前留下的存档也能读。
        _ => Some(ScrollMemo {
            id: String::new(),
            off: 0.0,
            top: first.parse().ok()?,
            bottom: second == "1",
        }),
    }
}

pub fn format_memo(memo: &ScrollMemo) -> String {
    format!(
        "{}|{}|{}|{}",
        memo.off.round() as i64,
        memo.top.round().max(0.0) as i64,
        if memo.bottom { 1 } else { 0 },
        memo.id
    )
}

/// 进入会话时是否直接回到底部：带 `#latest`、没有存档、存档时贴着底。
pub fn scroll_to_bottom(memo: Option<&ScrollMemo>, hash_latest: bool) -> bool {
    hash_latest || memo.map(|m| m.bottom).unwrap_or(true)
}

/// 锚点还原：把锚消息放回原来的屏幕位置。
pub fn anchor_scroll_top(current: f64, anchor_delta: f64, anchor_offset: f64) -> f64 {
    (current + anchor_delta - anchor_offset).max(0.0)
}

/// 输入框里正在补全的 `@token`：替换区间是 UTF-16 下标。
#[derive(Clone, Debug, PartialEq)]
pub struct MentionToken {
    pub start: u32,
    pub end: u32,
    pub query: String,
}

/// 光标前最后一个 `@token`。`@` 只在行首或空白后成为新 token；
/// 查询里出现空白或超过 200 字符就不再补全（与 JS 版 `mentionQuery` 一致）。
pub fn mention_token(value: &str, caret: u32) -> Option<MentionToken> {
    let units: Vec<u16> = value.encode_utf16().collect();
    let end = (caret as usize).min(units.len());
    let before = String::from_utf16_lossy(&units[..end]);
    let at = before.rfind('@')?;
    if !before[..at].chars().last().map_or(true, char::is_whitespace) {
        return None;
    }
    let query = &before[at + 1..];
    if query.encode_utf16().count() > 200 || query.chars().any(char::is_whitespace) {
        return None;
    }
    let start = before[..at].encode_utf16().count() as u32;
    Some(MentionToken {
        start,
        end: end as u32,
        query: query.to_string(),
    })
}

/// 把 `[start, end)` 换成本次选中的 `@路径 `，返回新正文与光标位置。
pub fn mention_insert(value: &str, start: u32, end: u32, path: &str) -> (String, u32) {
    let mut units: Vec<u16> = value.encode_utf16().collect();
    let len = units.len();
    let a = (start as usize).min(len);
    let b = (end as usize).min(len).max(a);
    let inserted: Vec<u16> = format!("@{path} ").encode_utf16().collect();
    let n = inserted.len();
    units.splice(a..b, inserted);
    (String::from_utf16_lossy(&units), (a + n) as u32)
}

/// 正文里仍然存在的已确认引用，按首次出现顺序返回路径。
pub fn mention_refs(text: &str, hits: &std::collections::BTreeMap<String, String>) -> Vec<String> {
    if hits.is_empty() {
        return Vec::new();
    }
    let mut keys: Vec<&String> = hits.keys().collect();
    keys.sort_by(|a, b| b.len().cmp(&a.len()));
    let mut out: Vec<String> = Vec::new();
    for (byte, ch) in text.char_indices() {
        if ch != '@' {
            continue;
        }
        let after = byte + 1;
        for key in &keys {
            if !text[after..].starts_with(key.as_str()) {
                continue;
            }
            let tail = text[after + key.len()..].chars().next();
            if !tail.map_or(true, mention_tail) {
                continue;
            }
            // 与 JS 版一致：正文出现几次就记几次，chip 也按出现次数显示。
            out.push((*key).clone());
            break;
        }
    }
    out
}

/// 路径后允许紧跟的收尾字符，与 JS 版 `MENTION_TAIL` 一致。
fn mention_tail(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '，' | '。' | ',' | '.' | '、' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']'
                | '{' | '}' | '<' | '>' | '"' | '\'' | '`' | '*'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_width_is_clamped() {
        assert_eq!(clamp_side(600.0, 0.0, 1200.0), 600.0);
        assert_eq!(clamp_side(100.0, 0.0, 1200.0), 280.0);
        assert_eq!(clamp_side(2000.0, 0.0, 1200.0), 858.0);
        assert_eq!(clamp_side(500.0, 40.0, 500.0), 280.0);
    }

    #[test]
    fn bottom_slack_matches_old_panel() {
        assert!(near_bottom(920.0, 1000.0, 100.0));
        assert!(!near_bottom(800.0, 1000.0, 100.0));
    }

    #[test]
    fn exact_bottom_only_counts_last_pixels() {
        assert!(at_bottom_exact(899.0, 1000.0, 100.0));
        assert!(!at_bottom_exact(850.0, 1000.0, 100.0));
        assert!(near_bottom(850.0, 1000.0, 100.0));
    }

    #[test]
    fn memo_round_trips() {
        let memo = ScrollMemo {
            id: "msg_abc".to_string(),
            off: 12.4,
            top: 123.4,
            bottom: true,
        };
        assert_eq!(
            parse_memo(&format_memo(&memo)),
            Some(ScrollMemo {
                id: "msg_abc".to_string(),
                off: 12.0,
                top: 123.0,
                bottom: true,
            })
        );
        assert_eq!(parse_memo("bad"), None);
        // 旧存档：只有顶部像素与是否贴底。
        assert_eq!(
            parse_memo("1|0"),
            Some(ScrollMemo {
                id: String::new(),
                off: 0.0,
                top: 1.0,
                bottom: false,
            })
        );
        // ID 自带 `|` 时仍能完整读回。
        let odd = ScrollMemo {
            id: "a|b".to_string(),
            off: 0.0,
            top: 1.0,
            bottom: false,
        };
        assert_eq!(parse_memo(&format_memo(&odd)).map(|m| m.id), Some("a|b".to_string()));
    }

    #[test]
    fn bottom_restore_follows_saved_state() {
        let memo = ScrollMemo {
            id: "m".to_string(),
            off: 0.0,
            top: 100.0,
            bottom: false,
        };
        assert!(!scroll_to_bottom(Some(&memo), false));
        assert!(scroll_to_bottom(Some(&memo), true));
        assert!(scroll_to_bottom(None, false));
        let bottom = ScrollMemo { bottom: true, ..memo };
        assert!(scroll_to_bottom(Some(&bottom), false));
    }

    #[test]
    fn anchor_restore_keeps_message_in_place() {
        assert_eq!(anchor_scroll_top(500.0, 40.0, 12.0), 528.0);
        assert_eq!(anchor_scroll_top(4.0, 0.0, 12.0), 0.0);
    }
}

/* ---------------- 最近会话标签栏 ---------------- */

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub title: String,
}

pub const TABS_MAX: usize = 8;
/// cookie 里标题的字符上限，与服务端 `web::tabs::TITLE_MAX` 对齐。
/// 标签最宽 220px，更长的部分本来也只显示省略号。
pub const TITLE_MAX: usize = 30;

/// 存储格式：每行 `id \t 标题`。标题里的制表符/换行折成空格，避免串行。
pub fn parse_tabs(text: &str) -> Vec<Tab> {
    // 同一端口从 JS 版切到 Rust 版时，localStorage 里是 `[{id,title}]`。
    // 先按 JSON 读出来，下一次 save_tabs 会改写成 TSV，标签栏不会丢。
    let trimmed = text.trim_start();
    if trimmed.starts_with('[') {
        if let Ok(list) = serde_json::from_str::<Vec<serde_json::Value>>(trimmed) {
            let mut out: Vec<Tab> = Vec::new();
            for entry in list {
                let (id, title) = if let Some(id) = entry.as_str() {
                    (id, "")
                } else {
                    (
                        entry.get("id").and_then(|v| v.as_str()).unwrap_or(""),
                        entry.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                    )
                };
                let id = id.trim();
                if id.is_empty() || out.iter().any(|tab| tab.id == id) {
                    continue;
                }
                out.push(Tab {
                    id: id.to_string(),
                    title: title.to_string(),
                });
            }
            if !out.is_empty() {
                if out.len() > TABS_MAX {
                    out.drain(0..out.len() - TABS_MAX);
                }
                return out;
            }
        }
    }
    let mut out: Vec<Tab> = Vec::new();
    for line in text.lines() {
        let (id, title) = line.split_once('\t').unwrap_or((line, ""));
        let id = id.trim();
        if id.is_empty() || out.iter().any(|tab| tab.id == id) {
            continue;
        }
        out.push(Tab {
            id: id.to_string(),
            title: title.to_string(),
        });
    }
    if out.len() > TABS_MAX {
        out.drain(0..out.len() - TABS_MAX);
    }
    out
}

pub fn format_tabs(tabs: &[Tab]) -> String {
    tabs.iter()
        .map(|tab| format!("{}\t{}", one_line(&tab.id), one_line(&tab.title)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// cookie 版本：标题截到 `TITLE_MAX`，整份列表稳定放进 4KB。
pub fn format_tabs_cookie(tabs: &[Tab]) -> String {
    tabs.iter()
        .map(|tab| {
            let title: String = one_line(&tab.title).chars().take(TITLE_MAX).collect();
            format!("{}\t{}", one_line(&tab.id), title)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn one_line(value: &str) -> String {
    value
        .chars()
        .map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c })
        .collect()
}

/// 打开会话：已有就更新标题，没有就追加；超过 8 个丢最左边。
pub fn touch_tab(tabs: &mut Vec<Tab>, id: &str, title: &str) {
    if id.is_empty() {
        return;
    }
    if let Some(tab) = tabs.iter_mut().find(|tab| tab.id == id) {
        if !title.is_empty() && title != tab.title {
            tab.title = title.to_string();
        }
        return;
    }
    tabs.push(Tab {
        id: id.to_string(),
        title: if title.is_empty() { id.to_string() } else { title.to_string() },
    });
    while tabs.len() > TABS_MAX {
        tabs.remove(0);
    }
}

/// 把 id 挪到插入位；与旧版 moveTab 相同，先取后插，向后拖要减一。
pub fn move_tab(tabs: &mut Vec<Tab>, id: &str, insert_at: usize) -> bool {
    let Some(from) = tabs.iter().position(|tab| tab.id == id) else {
        return false;
    };
    let mut to = insert_at.min(tabs.len());
    if to > from {
        to -= 1;
    }
    to = to.min(tabs.len() - 1);
    if to == from {
        return false;
    }
    let tab = tabs.remove(from);
    tabs.insert(to, tab);
    true
}

pub fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// 关闭标签后该去哪：右邻居优先，再左邻居；没有标签返回 None。
pub fn neighbor_after_close(tabs: &[Tab], closed: usize) -> Option<&str> {
    tabs.get(closed)
        .or_else(|| closed.checked_sub(1).and_then(|i| tabs.get(i)))
        .map(|tab| tab.id.as_str())
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    fn t(id: &str, title: &str) -> Tab {
        Tab { id: id.into(), title: title.into() }
    }

    #[test]
    fn tabs_round_trip_and_dedupe() {
        let tabs = vec![t("ses_a", "A"), t("ses_b", "B")];
        let text = format_tabs(&tabs);
        assert_eq!(parse_tabs(&text), tabs);
        assert_eq!(parse_tabs("ses_a\tA\nses_a\tA2"), vec![t("ses_a", "A")]);
        assert!(parse_tabs("").is_empty());
        let mut tabs = vec![t("ses_a", "A")];
        touch_tab(&mut tabs, "ses_a", "A2");
        assert_eq!(tabs, vec![t("ses_a", "A2")]);
        touch_tab(&mut tabs, "ses_a", "");
        assert_eq!(tabs, vec![t("ses_a", "A2")]);
    }

    #[test]
    fn tabs_read_js_json_and_migrate() {
        let text = r#"[{"id":"ses_a","title":"A"},{"id":"ses_b"},{"id":"ses_a","title":"重复"}]"#;
        assert_eq!(parse_tabs(text), vec![t("ses_a", "A"), t("ses_b", "")]);
        // 读出来后按 TSV 写回，JS 的数组格式不会原样保留。
        assert_eq!(
            format_tabs(&parse_tabs(r#"[{"id":"ses_c","title":"C"}]"#)),
            "ses_c\tC"
        );
        // 非数组的普通文本仍按 TSV 解析。
        assert_eq!(parse_tabs("ses_d\tD"), vec![t("ses_d", "D")]);
    }

    #[test]
    fn tabs_keep_last_eight() {
        let mut tabs = Vec::new();
        for i in 0..10 {
            touch_tab(&mut tabs, &format!("ses_{i}"), "");
        }
        assert_eq!(tabs.len(), TABS_MAX);
        assert_eq!(tabs[0].id, "ses_2");
        assert_eq!(tabs[7].id, "ses_9");
    }

    #[test]
    fn move_tab_matches_old_insert_semantics() {
        let mut tabs = vec![t("a", ""), t("b", ""), t("c", "")];
        assert!(move_tab(&mut tabs, "a", 3));
        assert_eq!(tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["b", "c", "a"]);
        assert!(move_tab(&mut tabs, "a", 0));
        assert_eq!(tabs.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert!(!move_tab(&mut tabs, "a", 0));
        assert!(!move_tab(&mut tabs, "missing", 1));
    }

    #[test]
    fn close_picks_right_then_left() {
        // 参数是「移除后」的列表和原下标。
        assert_eq!(neighbor_after_close(&[t("a", ""), t("c", "")], 1), Some("c"));
        assert_eq!(neighbor_after_close(&[t("a", ""), t("b", "")], 2), Some("b"));
        assert_eq!(neighbor_after_close(&[t("b", "")], 0), Some("b"));
        assert_eq!(neighbor_after_close(&[], 0), None);
    }

    #[test]
    fn html_escape_blocks_markup() {
        assert_eq!(escape_html("<b>\"x\"&'</b>"), "&lt;b&gt;&quot;x&quot;&amp;&#39;&lt;/b&gt;");
    }
}

#[cfg(test)]
mod mention_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn token_only_starts_after_space() {
        assert_eq!(
            mention_token("hi @src", 7),
            Some(MentionToken { start: 3, end: 7, query: "src".into() })
        );
        assert_eq!(
            mention_token("@", 1),
            Some(MentionToken { start: 0, end: 1, query: String::new() })
        );
        assert!(mention_token("a@b", 3).is_none());
        assert!(mention_token("@a b", 4).is_none());
        assert!(mention_token("x @ab y", 5).is_some());
        let long = format!("@{}", "x".repeat(201));
        assert!(mention_token(&long, 202).is_none());
    }

    #[test]
    fn insert_replaces_the_token() {
        let (text, caret) = mention_insert("看 @sr 再说", 2, 5, "src/a.txt");
        assert_eq!(text, "看 @src/a.txt  再说");
        assert_eq!(caret, 13);
        let (text, caret) = mention_insert("🙂 @a", 3, 5, "a.txt");
        assert_eq!(text, "🙂 @a.txt ");
        assert_eq!(caret, 10);
    }

    #[test]
    fn refs_follow_text_and_tail() {
        let mut hits = BTreeMap::new();
        hits.insert("src/a.txt".to_string(), "/p/src/a.txt".to_string());
        hits.insert("b".to_string(), "/p/b".to_string());
        assert_eq!(
            mention_refs("@src/a.txt，然后 @b", &hits),
            vec!["src/a.txt".to_string(), "b".to_string()]
        );
        assert_eq!(
            mention_refs("@b 和 @b", &hits),
            vec!["b".to_string(), "b".to_string()]
        );
        assert!(mention_refs("@src/a.txtx", &hits).is_empty());
        assert!(mention_refs("@other", &hits).is_empty());
    }

    #[test]
    fn refs_accept_skill_ids() {
        let mut hits = BTreeMap::new();
        hits.insert("sk_1".to_string(), "技能一".to_string());
        hits.insert("pkg:tool.x".to_string(), "工具".to_string());
        assert_eq!(
            mention_refs("先 @sk_1，再 @pkg:tool.x。", &hits),
            vec!["sk_1".to_string(), "pkg:tool.x".to_string()]
        );
        // 前缀相同但后面紧跟正文时不算命中。
        assert!(mention_refs("@sk_1x", &hits).is_empty());
    }
}
