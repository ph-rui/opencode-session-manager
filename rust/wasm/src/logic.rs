//! 与 DOM 无关的纯计算，宿主上可直接跑单测。

/// 分栏最小宽度，与旧版 `setupResizers` 一致。
pub const MIN_SIDE: f64 = 280.0;
/// 分栏槽宽度；右侧至少留出的对话区宽度。
pub const SIDE_GAP: f64 = 22.0;
pub const MIN_CHAT: f64 = 320.0;
/// 「贴着底」的判定，与旧版 `BOTTOM_SLACK` 一致。
pub const BOTTOM_SLACK: f64 = 80.0;

/// 把指针位置换算成分栏宽度。主区太窄时退回最小宽度，避免 max < min。
pub fn clamp_side(client_x: f64, shell_left: f64, shell_width: f64) -> f64 {
    let max = (shell_width - SIDE_GAP - MIN_CHAT).max(MIN_SIDE);
    (client_x - shell_left).clamp(MIN_SIDE, max)
}

pub fn near_bottom(top: f64, height: f64, client: f64) -> bool {
    height - top - client < BOTTOM_SLACK
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMemo {
    pub top: f64,
    pub bottom: bool,
}

/// 存档格式：`顶部像素|是否贴底`。只存数字，避免在 wasm 里引入 JSON。
pub fn parse_memo(text: &str) -> Option<ScrollMemo> {
    let (top, bottom) = text.split_once('|')?;
    Some(ScrollMemo {
        top: top.trim().parse().ok()?,
        bottom: bottom.trim() == "1",
    })
}

pub fn format_memo(memo: ScrollMemo) -> String {
    format!(
        "{}|{}",
        memo.top.round().max(0.0) as i64,
        if memo.bottom { 1 } else { 0 }
    )
}

/// 进入会话时该滚到哪：`#latest`、没有存档、存档时贴着底，都回到底部；
/// 其余情况恢复顶部像素，并夹在可滚动范围内。
pub fn scroll_target(
    memo: Option<ScrollMemo>,
    hash_latest: bool,
    height: f64,
    client: f64,
) -> f64 {
    let max = (height - client).max(0.0);
    match memo {
        _ if hash_latest => max,
        None => max,
        Some(m) if m.bottom => max,
        Some(m) => m.top.clamp(0.0, max),
    }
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
    fn memo_round_trips() {
        let memo = ScrollMemo {
            top: 123.4,
            bottom: true,
        };
        assert_eq!(parse_memo(&format_memo(memo)), Some(ScrollMemo { top: 123.0, bottom: true }));
        assert_eq!(parse_memo("bad"), None);
        assert_eq!(parse_memo("1|0"), Some(ScrollMemo { top: 1.0, bottom: false }));
    }

    #[test]
    fn scroll_target_prefers_bottom() {
        let memo = ScrollMemo { top: 100.0, bottom: false };
        assert_eq!(scroll_target(Some(memo), false, 1000.0, 100.0), 100.0);
        assert_eq!(scroll_target(Some(memo), true, 1000.0, 100.0), 900.0);
        assert_eq!(scroll_target(None, false, 1000.0, 100.0), 900.0);
        let bottom = ScrollMemo { top: 0.0, bottom: true };
        assert_eq!(scroll_target(Some(bottom), false, 1000.0, 100.0), 900.0);
        assert_eq!(scroll_target(Some(ScrollMemo { top: 5000.0, bottom: false }), false, 1000.0, 100.0), 900.0);
    }
}

/* ---------------- 最近会话标签栏 ---------------- */

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: String,
    pub title: String,
}

pub const TABS_MAX: usize = 8;

/// 存储格式：每行 `id \t 标题`。标题里的制表符/换行折成空格，避免串行。
pub fn parse_tabs(text: &str) -> Vec<Tab> {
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
