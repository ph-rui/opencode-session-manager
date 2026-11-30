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
