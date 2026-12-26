//! 会话页的浏览器交互：分栏拖拽、Enter 发送、滚动记忆、提示条。
//!
//! 由 `wasm-bindgen` 生成的胶水在页面加载后调用 [`start`]。所有元素都按
//! SSR 模板里的 id 查找；找不到就安静退出，保证无脚本/旧页面不受影响。

mod logic;
mod newdlg;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::{Rc, Weak};

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Document, Element, Event, HtmlDialogElement, HtmlElement, HtmlFormElement, HtmlInputElement,
    HtmlOptionElement, HtmlSelectElement, HtmlTextAreaElement, KeyboardEvent, MouseEvent,
    PointerEvent, Window,
};

use logic::{
    anchor_scroll_top, at_bottom_exact, clamp_side, escape_html, format_memo, format_tabs,
    format_tabs_cookie, move_tab, near_bottom, neighbor_after_close, parse_memo, parse_tabs,
    scroll_to_bottom, touch_tab, ScrollMemo,
};

thread_local! {
    /// 当前是否在跟随最新消息。旧版 `store.nearBottom` 的同一口径：
    /// 只有用户自己上滑才关掉，内容变长 / 容器变矮不会。
    static FOLLOWING: Cell<bool> = Cell::new(true);
    /// 上一次看到的 scrollTop，用来分辨用户上滑和布局变化。
    static LAST_TOP: Cell<f64> = Cell::new(0.0);
    /// 同一份文档里换会话时递增：上一代的定时器、SSE、异步回调看到代次变了就停手。
    static EPOCH: Cell<u32> = Cell::new(0);
    /// 切标签的请求代次：连点两个标签时只让最后一次的结果落地。
    static NAV_SEQ: Cell<u32> = Cell::new(0);
    /// 鼠标扫过标签时预取的整页 HTML：地址 → (取回时间, 正文)。切标签时命中就跳过
    /// 一次「请求 + 服务端渲染」，只做解析与挂载。留多份，扫过一排标签再回头点也能命中。
    static PREFETCH: RefCell<BTreeMap<String, (f64, String)>> = RefCell::new(BTreeMap::new());
    /// 正在取的地址。同一地址的悬停与点击共用这一份请求，不重复打服务端。
    static PREFETCH_INFLIGHT: RefCell<BTreeSet<String>> = RefCell::new(BTreeSet::new());
    /// 同时只预取一页：已有请求在飞时，先记下最后停到的目标，等它完成再取。
    static PREFETCH_NEXT: RefCell<Option<String>> = RefCell::new(None);
    /// 摘掉一个标签的入口：标签状态由 `setup_tabs` 持有，`go()` 拿到 404 时
    /// 通过它同时改内存列表、localStorage/cookie 与标签栏 DOM。
    static TAB_EVICT: RefCell<Option<Rc<dyn Fn(&str) -> bool>>> = RefCell::new(None);
    /// 流式增量期间把「贴底」合并到下一帧：每个 token 都读一次 scrollHeight 会让整篇
    /// 长文档反复强制排版，主线程被切成碎片（与 JS 版 rAF 合并绘制的做法一致）。
    static PIN_RAF: Cell<bool> = Cell::new(false);
    /// 跨标签共享的事件流：本标签 ID、广播通道、角色、主标签与连接状态。
    static HUB_ID: RefCell<String> = RefCell::new(String::new());
    static HUB_CHANNEL: RefCell<Option<web_sys::BroadcastChannel>> = RefCell::new(None);
    static HUB_ROLE: Cell<u8> = Cell::new(0);
    static HUB_LEADER_ID: RefCell<String> = RefCell::new(String::new());
    static HUB_TERM: Cell<f64> = Cell::new(0.0);
    static HUB_SEEN_AT: Cell<f64> = Cell::new(0.0);
    static HUB_HEART_AT: Cell<f64> = Cell::new(0.0);
    static HUB_OPEN: Cell<bool> = Cell::new(false);
    /// 主标签的事件流是否处于断开重连状态（与 `HUB_OPEN` 区分开「刚启动正在连接」）。
    static HUB_ERR: Cell<bool> = Cell::new(false);
    static HUB_SOURCE: RefCell<Option<web_sys::EventSource>> = RefCell::new(None);
    /// 主标签的 EventSource 回调随文档存活，关闭连接时只释放连接自身的回调。
    static HUB_SOURCE_KEEP: RefCell<Vec<Box<dyn std::any::Any>>> = RefCell::new(Vec::new());
    static HUB_HANDLER: RefCell<Option<Rc<dyn Fn(&str)>>> = RefCell::new(None);
    static HUB_STATUS: RefCell<Option<Rc<dyn Fn(bool, bool)>>> = RefCell::new(None);
    static HUB_WIRED: Cell<bool> = Cell::new(false);
    static HUB_ELECT_HANDLE: Cell<i32> = Cell::new(0);
    static HUB_ATTACH_SEQ: Cell<u32> = Cell::new(0);
    /// 列表页隐藏期间漏掉的刷新，回到前台后补一次。
    static LIST_WAKE: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    /// 问询框隐藏期间不轮询，回到前台后立即对账一次。
    static ASKS_WAKE: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    /// 换会话前左栏列表的滚动位置：新页面的左栏要从原处接着显示。
    static SIDE_TOP: Cell<f64> = Cell::new(0.0);
    /// 命令面板当前显示的命令、高亮下标、替换区间（UTF-16 偏移）与开关。
    static CMD_ITEMS: RefCell<Vec<CmdItem>> = RefCell::new(Vec::new());
    static CMD_AT: Cell<usize> = Cell::new(0);
    static CMD_RANGE: Cell<Option<(u32, u32)>> = Cell::new(None);
    static CMD_OPEN: Cell<bool> = Cell::new(false);
    static CMD_FORCE: Cell<bool> = Cell::new(false);
    /// `@` 文件补全：当前列表、高亮下标、替换区间、开关、确认过的路径与防抖句柄。
    static MENTION_ITEMS: RefCell<Vec<MentionItem>> = RefCell::new(Vec::new());
    static MENTION_AT: Cell<usize> = Cell::new(0);
    static MENTION_RANGE: Cell<Option<(u32, u32)>> = Cell::new(None);
    static MENTION_OPEN: Cell<bool> = Cell::new(false);
    static MENTION_HITS: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new());
    /// `/skills` 选过的技能：id → 显示名。只认正文里仍在的 `@id`。
    static SKILL_HITS: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::new());
    /// SKILL_HITS 属于哪个会话；换会话时按会话留档，切回来再认回。
    static SKILL_SESSION: RefCell<String> = RefCell::new(String::new());
    /// 各会话选择过的技能：与 JS 版 `skillCache` 一致，只在内存里留到页面刷新。
    static SKILL_CACHE: RefCell<BTreeMap<String, BTreeMap<String, String>>> =
        RefCell::new(BTreeMap::new());
    static MENTION_SEQ: Cell<u32> = Cell::new(0);
    static MENTION_TIMER: Cell<i32> = Cell::new(0);
    /// `@` 补全的防抖回调：随页面创建一次，定时器只换句柄，避免每次按键泄漏闭包。
    static MENTION_CB: RefCell<Option<Closure<dyn FnMut()>>> = RefCell::new(None);
    /// 工程命令按目录缓存；同一目录只向上游拉一次。
    static CMD_SERVER: RefCell<HashMap<String, Vec<CmdItem>>> = RefCell::new(HashMap::new());
    /// 输入历史按会话保留 50 条。与 TUI 的 `prompt-history.jsonl` 同口径：
    /// 落 localStorage，刷新和重开浏览器都还在；首次用到时从存储恢复。
    static HISTORY: RefCell<HashMap<String, Vec<String>>> = RefCell::new(HashMap::new());
    static HIST_LOADED: Cell<bool> = Cell::new(false);
    /// 待发送气泡的 id 序号：同一毫秒连发两条也不能撞 id。
    static PENDING_SEQ: Cell<u32> = Cell::new(0);
    /// 当前页面的智能体 / 模型切换队列；每次挂载重建，切走页面后旧回调按 epoch 丢弃。
    static CONTROL_QUEUE: RefCell<Option<Rc<RefCell<ControlQueue>>>> = RefCell::new(None);
    static HIST_AT: Cell<i32> = Cell::new(-1);
    static HIST_DRAFT: RefCell<String> = RefCell::new(String::new());
    /// 用户手动拖过的输入框高度（内高口径）。自动长高只许比它更高，
    /// 不许在下次按键时缩回去 —— 与 JS 版 `inputUserH` 同一个口径。
    static INPUT_USER_H: Cell<f64> = Cell::new(0.0);
    /// 当前这代页面的增量对账入口；命令执行后用它刷新状态。
    static LIVE: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    /// 长时间隐藏后回到前台用的强制对账入口：跳过在飞的请求与最小间隔。
    static LIVE_WAKE: RefCell<Option<Rc<dyn Fn()>>> = RefCell::new(None);
    /// 页面转入后台的时刻；回到前台时据此判断是否已经放了很久。
    static HIDDEN_SINCE: Cell<f64> = Cell::new(0.0);
    /// `visibilitychange` 只挂一次：同文档切标签会换 body，监听仍挂在 document 上。
    static VIS_WIRED: Cell<bool> = Cell::new(false);
    /// 上一次 /__health 轮询是否还在飞：SSE onopen 与 15s 轮询可能撞车。
    static STATUS_POLLING: Cell<bool> = Cell::new(false);
    /// 待处理问询：键 `form:<id>` / `permission:<id>`，值是对应会话 ID。
    /// 与 JS 版 `store.asks` 同源，只由 SSE 增量维护，不查上游历史。
    static ASKS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// 选择弹层：当前用途、全部条目、过滤后的下标、高亮位置与查询词。
    static PICK_KIND: RefCell<String> = RefCell::new(String::new());
    static PICK_ITEMS: RefCell<Vec<PickItem>> = RefCell::new(Vec::new());
    static PICK_FILTERED: RefCell<Vec<usize>> = RefCell::new(Vec::new());
    static PICK_AT: Cell<usize> = Cell::new(0);
    static PICK_INIT: Cell<bool> = Cell::new(false);
    static PICK_QUERY: RefCell<String> = RefCell::new(String::new());
    /// 打开弹层时的当前值（高亮它，不改变过滤结果）。
    static PICK_CURRENT: RefCell<String> = RefCell::new(String::new());
    /// 模型→档位两步选择时，第一步选中的模型 key。
    static PICK_MODEL: RefCell<String> = RefCell::new(String::new());
    /// 同文档换页后要补的一条提示（探索组开关用）。
    static PENDING_TOAST: RefCell<Option<(String, String)>> = RefCell::new(None);
    /// 提示条的隐藏代次：旧提示的延时隐藏不能把新提示（如长时间分叉的等待提示）藏掉。
    static TOAST_GEN: Cell<u32> = Cell::new(0);
}

#[derive(Clone)]
struct PickItem {
    key: String,
    label: String,
    sub: String,
    group: String,
    disabled: bool,
    variants: String,
}

/// 命令面板的一条命令；`panel=true` 是界面内置动作，否则是工程命令。
#[derive(Clone)]
struct CmdItem {
    name: String,
    description: String,
    panel: bool,
}

#[derive(Clone)]
struct MentionItem {
    path: String,
    kind: String,
    abs: String,
}

impl CmdItem {
    fn new(name: &str, description: &str, panel: bool) -> Self {
        Self {
            name: name.to_string(),
            description: description.to_string(),
            panel,
        }
    }
}

pub(crate) fn epoch() -> u32 {
    EPOCH.with(|c| c.get())
}

/* ----------------------------- 地址栏状态 ----------------------------- */

/// 当前地址的查询参数；URL 解析失败时当作没有。
fn url_param(win: &Window, key: &str) -> Option<String> {
    let href = win.location().href().ok()?;
    let url = web_sys::Url::new(&href).ok()?;
    url.search_params().get(key)
}

fn url_flag(win: &Window, key: &str) -> bool {
    matches!(url_param(win, key).as_deref(), Some("1") | Some("true"))
}

/// 增删一个查询参数并同步地址栏；值不变时不写历史。
/// `push=true` 用于导航与对话框，`false` 用于布局开关。
fn url_set(win: &Window, key: &str, value: Option<&str>, push: bool) {
    let Ok(href) = win.location().href() else {
        return;
    };
    let Ok(url) = web_sys::Url::new(&href) else {
        return;
    };
    let params = url.search_params();
    match value {
        Some(value) => params.set(key, value),
        None => params.delete(key),
    }
    let next = url.href();
    if next == href {
        return;
    }
    let Ok(history) = win.history() else {
        return;
    };
    if push {
        let _ = history.push_state_with_url(&JsValue::NULL, "", Some(&next));
    } else {
        let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&next));
    }
}

fn url_set_global(key: &str, value: Option<&str>, push: bool) {
    if let Some(win) = web_sys::window() {
        url_set(&win, key, value, push);
    }
}

/// 会话切换时只带布局与列表筛选，浮层和展开项不跟到下一个会话。
fn merge_layout(win: &Window, href: &str) -> String {
    let Ok(current) = win.location().href() else {
        return href.to_string();
    };
    let Ok(target) = web_sys::Url::new_with_base(href, &current) else {
        return href.to_string();
    };
    if let Ok(current) = web_sys::Url::new(&current) {
        let from = current.search_params();
        let to = target.search_params();
        for key in [
            "side",
            "composer",
            "filters",
            "q",
            "dir",
            "project",
            "order",
            "archived",
        ] {
            match from.get(key) {
                Some(value) => to.set(key, &value),
                None => to.delete(key),
            }
        }
    }
    target.href()
}

fn set_details_open(doc: &Document, selector: &str, open: bool) {
    if let Ok(Some(el)) = doc.query_selector(selector) {
        if open {
            let _ = el.set_attribute("open", "");
        } else {
            let _ = el.remove_attribute("open");
        }
    }
}

fn set_checked(doc: &Document, id: &str, checked: bool) {
    if let Some(el) = doc
        .get_element_by_id(id)
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        el.set_checked(checked);
    }
}

/// 按地址栏还原布局与浮层。前进/后退与首次挂载共用；只改界面，不写历史。
fn sync_url_state(win: &Window, doc: &Document) {
    if let Some(open) = url_param(win, "side").map(|v| v == "1" || v == "true") {
        if let Some(shell) = doc.get_element_by_id("chat-shell") {
            let _ = shell.class_list().toggle_with_force("side-open", open);
        }
        set_side_cookie(doc, open);
        paint_handle(doc.get_element_by_id("btnList").as_ref(), open);
    }

    let composer = match url_param(win, "composer").as_deref() {
        Some("0") | Some("false") => Some(true),
        Some("1") | Some("true") => Some(false),
        _ => None,
    };
    if let (Some(hidden), Some(comp), Some(btn)) = (
        composer,
        doc.get_element_by_id("composer"),
        doc.get_element_by_id("btnComposer"),
    ) {
        paint_composer(&comp, &btn, hidden);
    }

    let filters = url_flag(win, "filters");
    if let Some(bar) = doc.get_element_by_id("topbar") {
        let _ = bar.class_list().toggle_with_force("filters-open", filters);
    }
    if let Some(btn) = doc.get_element_by_id("btnFilters") {
        let _ = btn.set_attribute("aria-expanded", if filters { "true" } else { "false" });
    }
    if let Ok(Some(form)) = doc.query_selector(".topbar-form") {
        paint_filter_input(doc, &form, filters);
    }

    set_details_open(doc, "details.info", url_flag(win, "info"));
    set_details_open(doc, "details.more", url_flag(win, "more"));
    set_details_open(doc, "details.tui", url_flag(win, "tui"));
    set_checked(doc, "opsToggle", url_flag(win, "ops"));

    if url_flag(win, "help") {
        open_help(doc, false);
    } else if let Some(dlg) = doc
        .get_element_by_id("dlgHelp")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    {
        if dlg.open() {
            dlg.close();
        }
    }

    if url_flag(win, "cmd") {
        open_commands(win, doc, true);
    } else {
        close_commands(doc);
    }

    match url_param(win, "img") {
        Some(id) => match find_message_image(doc, &id) {
            Some(img) => {
                let src = img.get_attribute("src").unwrap_or_default();
                let name = img
                    .get_attribute("alt")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "图片".to_string());
                open_image(doc, &src, &name, Some(&id), false);
            }
            None => close_image(doc),
        },
        None => close_image(doc),
    }
}

/// 展开项点击后写回地址栏；用 replace，不把每次开合都塞进历史。
fn setup_details_url(win: &Window, doc: &Document) {
    for (selector, key) in [
        ("details.info", "info"),
        ("details.more", "more"),
        ("details.tui", "tui"),
    ] {
        let Ok(Some(el)) = doc.query_selector(selector) else {
            continue;
        };
        let win = win.clone();
        let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let open = target.has_attribute("open");
            url_set(&win, key, if open { Some("1") } else { None }, false);
        });
        let _ = bind_listener(&el, "toggle", cb);
    }
    if let Some(el) = doc.get_element_by_id("opsToggle") {
        let win = win.clone();
        let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let checked = ev
                .target()
                .and_then(|t| t.dyn_into::<HtmlInputElement>().ok())
                .map(|el| el.checked())
                .unwrap_or(false);
            url_set(&win, "ops", if checked { Some("1") } else { None }, false);
        });
        let _ = bind_listener(&el, "change", cb);
    }
}

/* ------------------- 跨标签共享的 SSE 事件流 ------------------- */

/// 多个浏览器标签页只保留一条 `/api/event`：通过 BroadcastChannel 选出一个主标签，
/// 主标签连接事件流并把原始事件转发给其余标签；主标签关闭或失联时重新选举。
const SSE_CHANNEL_NAME: &str = "ocs-sse";
const SSE_ELECT_MS: i32 = 100;
const SSE_ELECT_JITTER_MS: f64 = 80.0;
const SSE_HEARTBEAT_MS: f64 = 1500.0;
const SSE_LEADER_LOST_MS: f64 = 5000.0;
const HUB_ROLE_NONE: u8 = 0;
const HUB_ROLE_CANDIDATE: u8 = 1;
const HUB_ROLE_LEADER: u8 = 2;
const HUB_ROLE_FOLLOWER: u8 = 3;

fn hub_role() -> u8 {
    HUB_ROLE.with(|r| r.get())
}

fn hub_set_role(role: u8) {
    HUB_ROLE.with(|r| r.set(role));
}

fn hub_id() -> String {
    HUB_ID.with(|s| s.borrow().clone())
}

fn hub_open_state() -> bool {
    HUB_OPEN.with(|c| c.get())
}

fn hub_err_state() -> bool {
    HUB_ERR.with(|c| c.get())
}

fn hub_post(value: &serde_json::Value) {
    HUB_CHANNEL.with(|slot| {
        if let Some(ch) = slot.borrow().as_ref() {
            let _ = ch.post_message(&JsValue::from_str(&value.to_string()));
        }
    });
}

fn hub_notify_status(open: bool, err: bool) {
    if !open && !err {
        return;
    }
    let cb = HUB_STATUS.with(|s| s.borrow().clone());
    if let Some(cb) = cb {
        cb(open, err);
    }
}

/// 把主标签的连接状态应用到本地；`force_status` 用于重连失败时的重复通知。
fn hub_apply_remote(open: bool, err: bool, force_status: bool) {
    let prev_open = HUB_OPEN.with(|c| c.replace(open));
    let prev_err = HUB_ERR.with(|c| c.replace(err));
    if open || err {
        if force_status || prev_open != open || prev_err != err {
            hub_notify_status(open, err);
        }
    }
}

fn hub_post_leader() {
    let id = hub_id();
    let term = HUB_TERM.with(|c| c.get());
    let open = hub_open_state();
    let err = hub_err_state();
    hub_post(&serde_json::json!({
        "t": "leader", "id": id, "term": term, "open": open, "err": err
    }));
}

fn hub_post_state() {
    let id = hub_id();
    let term = HUB_TERM.with(|c| c.get());
    let open = hub_open_state();
    let err = hub_err_state();
    hub_post(&serde_json::json!({
        "t": "state", "id": id, "term": term, "open": open, "err": err
    }));
}

fn hub_dispatch(data: &str) {
    let handler = HUB_HANDLER.with(|h| h.borrow().clone());
    if let Some(f) = handler {
        f(data);
    }
}

fn hub_clear_elect() {
    let handle = HUB_ELECT_HANDLE.with(|c| {
        let h = c.get();
        c.set(0);
        h
    });
    if handle != 0 {
        if let Some(win) = web_sys::window() {
            let _ = win.clear_timeout_with_handle(handle);
        }
    }
}

fn hub_close_source() {
    let src = HUB_SOURCE.with(|s| s.borrow_mut().take());
    if let Some(src) = src {
        src.set_onmessage(None);
        src.set_onopen(None);
        src.set_onerror(None);
        src.close();
    }
    HUB_SOURCE_KEEP.with(|k| k.borrow_mut().clear());
}

/// 主标签事件流连上或断开：更新本地状态、通知其它标签并驱动状态条。
fn hub_leader_state(open: bool, err: bool) {
    HUB_OPEN.with(|c| c.set(open));
    HUB_ERR.with(|c| c.set(err));
    hub_post_state();
    hub_notify_status(open, err);
}

fn hub_open_source() {
    if HUB_SOURCE.with(|s| s.borrow().is_some()) {
        return;
    }
    let Ok(source) = web_sys::EventSource::new("/api/event") else {
        hub_leader_state(false, true);
        return;
    };
    let onopen = Closure::<dyn FnMut()>::new(move || {
        if hub_role() != HUB_ROLE_LEADER {
            return;
        }
        hub_leader_state(true, false);
    });
    source.set_onopen(Some(onopen.as_ref().unchecked_ref()));
    let onerror = Closure::<dyn FnMut()>::new(move || {
        if hub_role() != HUB_ROLE_LEADER {
            return;
        }
        hub_leader_state(false, true);
    });
    source.set_onerror(Some(onerror.as_ref().unchecked_ref()));
    let onmessage = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(
        move |ev: web_sys::MessageEvent| {
            if hub_role() != HUB_ROLE_LEADER {
                return;
            }
            let Ok(data) = ev.data().dyn_into::<js_sys::JsString>() else {
                return;
            };
            let data = String::from(data);
            hub_post(&serde_json::json!({"t": "event", "id": hub_id(), "data": &data}));
            hub_dispatch(&data);
        },
    );
    source.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
    HUB_SOURCE_KEEP.with(|keep| {
        let mut keep = keep.borrow_mut();
        keep.push(Box::new(onopen));
        keep.push(Box::new(onerror));
        keep.push(Box::new(onmessage));
    });
    HUB_SOURCE.with(|s| *s.borrow_mut() = Some(source));
}

fn hub_become_leader() {
    hub_clear_elect();
    let now = js_sys::Date::now();
    let old = HUB_TERM.with(|c| c.get());
    let term = now.max(old + 1.0);
    HUB_TERM.with(|c| c.set(term));
    let id = hub_id();
    HUB_LEADER_ID.with(|s| *s.borrow_mut() = id);
    HUB_SEEN_AT.with(|c| c.set(now));
    HUB_HEART_AT.with(|c| c.set(now));
    HUB_OPEN.with(|c| c.set(false));
    HUB_ERR.with(|c| c.set(false));
    hub_set_role(HUB_ROLE_LEADER);
    hub_post_leader();
    hub_open_source();
}

fn hub_start_candidate() {
    hub_clear_elect();
    if HUB_CHANNEL.with(|c| c.borrow().is_none()) {
        hub_become_leader();
        return;
    }
    hub_set_role(HUB_ROLE_CANDIDATE);
    HUB_LEADER_ID.with(|s| s.borrow_mut().clear());
    HUB_SEEN_AT.with(|c| c.set(0.0));
    let id = hub_id();
    hub_post(&serde_json::json!({"t": "probe", "id": id}));
    let delay = SSE_ELECT_MS + (js_sys::Math::random() * SSE_ELECT_JITTER_MS) as i32;
    let cb = Closure::<dyn FnMut()>::once_into_js(move || {
        HUB_ELECT_HANDLE.with(|c| c.set(0));
        if hub_role() == HUB_ROLE_CANDIDATE {
            hub_become_leader();
        }
    });
    if let Some(win) = web_sys::window() {
        match win.set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), delay) {
            Ok(handle) => HUB_ELECT_HANDLE.with(|c| c.set(handle)),
            Err(_) => hub_become_leader(),
        }
    }
}

/// 同一任期下按标签 ID 字典序决定先后，避免两个候选同时成为主标签。
fn hub_leader_better(from: &str, term: f64, self_id: &str, my_term: f64) -> bool {
    if term != my_term {
        return term > my_term;
    }
    from < self_id
}

fn hub_accept_leader(id: &str, term: f64) -> bool {
    let current_term = HUB_TERM.with(|c| c.get());
    if term > current_term {
        return true;
    }
    if term < current_term {
        return false;
    }
    let current = HUB_LEADER_ID.with(|s| s.borrow().clone());
    current.is_empty() || current == id || id < current.as_str()
}

fn hub_adopt_leader(id: &str, term: f64) {
    hub_clear_elect();
    hub_set_role(HUB_ROLE_FOLLOWER);
    HUB_LEADER_ID.with(|s| *s.borrow_mut() = id.to_string());
    HUB_TERM.with(|c| c.set(c.get().max(term)));
    HUB_SEEN_AT.with(|c| c.set(js_sys::Date::now()));
}

fn hub_step_down_to(id: &str, term: f64, open: bool, err: bool, force_status: bool) {
    hub_close_source();
    hub_adopt_leader(id, term);
    hub_apply_remote(open, err, force_status);
}

fn hub_on_channel_message(ev: web_sys::MessageEvent) {
    let Ok(raw) = ev.data().dyn_into::<js_sys::JsString>() else {
        return;
    };
    let raw = String::from(raw);
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    let kind = value.get("t").and_then(|v| v.as_str()).unwrap_or("");
    let from = value.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let self_id = hub_id();
    if from == self_id {
        return;
    }
    match kind {
        "probe" => {
            if from.is_empty() {
                return;
            }
            match hub_role() {
                HUB_ROLE_LEADER => hub_post_leader(),
                HUB_ROLE_CANDIDATE if from < self_id.as_str() => {
                    // 同时启动的多个候选者让 ID 较小的一个先成为主标签。
                    hub_clear_elect();
                    hub_set_role(HUB_ROLE_FOLLOWER);
                    HUB_LEADER_ID.with(|s| *s.borrow_mut() = from.to_string());
                    HUB_SEEN_AT.with(|c| c.set(js_sys::Date::now()));
                }
                _ => {}
            }
        }
        "leader" | "state" => {
            if from.is_empty() {
                return;
            }
            let term = value.get("term").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let open = value.get("open").and_then(|v| v.as_bool()).unwrap_or(false);
            let err = value.get("err").and_then(|v| v.as_bool()).unwrap_or(false);
            let force_status = kind == "state";
            if hub_role() == HUB_ROLE_LEADER {
                if hub_leader_better(from, term, &self_id, HUB_TERM.with(|c| c.get())) {
                    hub_step_down_to(from, term, open, err, force_status);
                } else if kind == "leader" {
                    // 对方的任期/ID 不占优：重申自己，让对端尽快退下来。
                    hub_post_leader();
                }
                return;
            }
            if !hub_accept_leader(from, term) {
                return;
            }
            hub_adopt_leader(from, term);
            hub_apply_remote(open, err, force_status);
        }
        "bye" => {
            let current = HUB_LEADER_ID.with(|s| s.borrow().clone());
            if !from.is_empty() && current == from && hub_role() != HUB_ROLE_LEADER {
                hub_start_candidate();
            }
        }
        "event" => {
            if hub_role() == HUB_ROLE_LEADER {
                return;
            }
            if let Some(data) = value.get("data").and_then(|v| v.as_str()) {
                hub_dispatch(data);
            }
        }
        _ => {}
    }
}

fn hub_tick(doc: &Document) {
    let now = js_sys::Date::now();
    match hub_role() {
        HUB_ROLE_LEADER => {
            let last = HUB_HEART_AT.with(|c| c.get());
            if now - last >= SSE_HEARTBEAT_MS {
                HUB_HEART_AT.with(|c| c.set(now));
                hub_post_leader();
            }
        }
        HUB_ROLE_FOLLOWER => {
            let seen = HUB_SEEN_AT.with(|c| c.get());
            if !doc.hidden() && now - seen > SSE_LEADER_LOST_MS {
                hub_start_candidate();
            }
        }
        _ => {}
    }
}

/// 回到前台时补一次探测，避免后台定时器被降频后还按旧周期等主标签。
fn sse_hub_on_visible(doc: &Document) {
    if doc.hidden() {
        return;
    }
    let now = js_sys::Date::now();
    match hub_role() {
        HUB_ROLE_LEADER => {
            HUB_HEART_AT.with(|c| c.set(now));
            hub_post_leader();
        }
        HUB_ROLE_FOLLOWER => {
            let seen = HUB_SEEN_AT.with(|c| c.get());
            if now - seen > SSE_LEADER_LOST_MS {
                hub_start_candidate();
            } else {
                let id = hub_id();
                hub_post(&serde_json::json!({"t": "probe", "id": id}));
            }
        }
        HUB_ROLE_CANDIDATE | HUB_ROLE_NONE => hub_start_candidate(),
        _ => {}
    }
}

fn hub_attach(handler: Rc<dyn Fn(&str)>, status: Rc<dyn Fn(bool, bool)>) -> u32 {
    let token = HUB_ATTACH_SEQ.with(|c| {
        let next = c.get() + 1;
        c.set(next);
        next
    });
    HUB_HANDLER.with(|h| *h.borrow_mut() = Some(handler));
    HUB_STATUS.with(|s| *s.borrow_mut() = Some(status));
    // 把当前连接状态同步给新挂载的页面（同文档切会话时状态条也是新节点）。
    if hub_open_state() {
        hub_notify_status(true, false);
    } else if hub_err_state() {
        hub_notify_status(false, true);
    }
    // 新标签加入或换页后，向主标签要一次当前连接状态。
    if hub_role() == HUB_ROLE_FOLLOWER {
        let id = hub_id();
        hub_post(&serde_json::json!({"t": "probe", "id": id}));
    }
    token
}

fn hub_detach(token: u32) {
    if HUB_ATTACH_SEQ.with(|c| c.get()) != token {
        return;
    }
    HUB_HANDLER.with(|h| *h.borrow_mut() = None);
    HUB_STATUS.with(|s| *s.borrow_mut() = None);
}

fn make_hub_status(win: &Window, doc: &Document) -> Rc<dyn Fn(bool, bool)> {
    let win = win.clone();
    let doc = doc.clone();
    Rc::new(move |open: bool, err: bool| {
        if open {
            status_poll(&win, &doc);
        } else if err {
            status_set(&doc, false, "事件流断开,重连中…", None);
        }
    })
}

fn setup_sse_hub(win: &Window, doc: &Document) -> Result<(), JsValue> {
    if HUB_WIRED.replace(true) {
        return Ok(());
    }
    let id = format!(
        "{}-{}",
        js_sys::Date::now() as u64,
        (js_sys::Math::random() * 1_000_000_000.0) as u64
    );
    HUB_ID.with(|s| *s.borrow_mut() = id);
    match web_sys::BroadcastChannel::new(SSE_CHANNEL_NAME) {
        Ok(channel) => {
            let onmessage = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(
                hub_on_channel_message,
            );
            channel.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
            onmessage.forget();
            HUB_CHANNEL.with(|s| *s.borrow_mut() = Some(channel));
            hub_start_candidate();
        }
        Err(_) => {
            // 浏览器不支持 BroadcastChannel 时退回到本标签独享连接。
            hub_become_leader();
        }
    }
    let tick = {
        let doc = doc.clone();
        Closure::<dyn FnMut()>::new(move || hub_tick(&doc))
    };
    if win
        .set_interval_with_callback_and_timeout_and_arguments_0(
            tick.as_ref().unchecked_ref(),
            1000,
        )
        .is_ok()
    {
        tick.forget();
    }
    // 同文档切会话时 `apply_page` 会派发一个合成的 pagehide 保存滚动位置，
    // 只有浏览器真实触发的卸载事件才退出主标签，避免把共享连接误关掉。
    let leave = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        if !ev.is_trusted() {
            return;
        }
        if hub_role() == HUB_ROLE_LEADER {
            let id = hub_id();
            hub_post(&serde_json::json!({"t": "bye", "id": id}));
            hub_close_source();
            hub_set_role(HUB_ROLE_NONE);
        }
    });
    let leave: js_sys::Function = leave.into_js_value().unchecked_into();
    win.add_event_listener_with_callback("pagehide", leave.as_ref())?;
    win.add_event_listener_with_callback("beforeunload", leave.as_ref())?;
    // 页面从 bfcache 恢复时不会重新执行脚本，此时原来的主标签已让位，需要重新参与选举。
    let restore = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        if !ev.is_trusted() {
            return;
        }
        if hub_role() == HUB_ROLE_NONE {
            hub_start_candidate();
        }
    });
    let restore: js_sys::Function = restore.into_js_value().unchecked_into();
    win.add_event_listener_with_callback("pageshow", restore.as_ref())?;
    Ok(())
}

/// 其它模块只关心当前标签是否有一条正常连接的 SSE，决定轮询间隔。
fn sse_hub_open() -> bool {
    hub_open_state()
}

thread_local! {
    /// 本次会话页挂载期间登记的清理动作，换会话时统一执行。
    ///
    /// 监听的闭包用 `Closure::forget` 留下会永久占住它捕获的元素句柄，而一个
    /// 后代节点就能把整份旧 body 一起钉住，所以挂载期注册的监听都要能注销并释放。
    static MOUNTED: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

/// 登记一项随当前会话页销毁的清理动作。
pub(crate) fn mount_keep(cleanup: impl FnOnce() + 'static) {
    MOUNTED.with(|m| m.borrow_mut().push(Box::new(cleanup)));
}

/// 注册监听器，换会话时先摘监听再释放闭包。
pub(crate) fn bind_listener<T: ?Sized + 'static>(
    target: &web_sys::EventTarget,
    kind: &str,
    cb: Closure<T>,
) -> Result<(), JsValue> {
    bind_listeners(target, &[kind], cb)
}

/// 同一个回调挂到多个事件上，注销时按同样的事件名逐个摘掉。
pub(crate) fn bind_listeners<T: ?Sized + 'static>(
    target: &web_sys::EventTarget,
    kinds: &[&str],
    cb: Closure<T>,
) -> Result<(), JsValue> {
    for kind in kinds {
        target.add_event_listener_with_callback(kind, cb.as_ref().unchecked_ref())?;
    }
    let target = target.clone();
    let kinds: Vec<String> = kinds.iter().map(|kind| kind.to_string()).collect();
    mount_keep(move || {
        for kind in &kinds {
            let _ = target.remove_event_listener_with_callback(kind, cb.as_ref().unchecked_ref());
        }
        drop(cb);
    });
    Ok(())
}

/// 捕获阶段注册（右键菜单的关闭要赶在菜单自己的处理之前）。
pub(crate) fn bind_listener_capture<T: ?Sized + 'static>(
    target: &web_sys::EventTarget,
    kind: &'static str,
    cb: Closure<T>,
) -> Result<(), JsValue> {
    target.add_event_listener_with_callback_and_bool(kind, cb.as_ref().unchecked_ref(), true)?;
    let target = target.clone();
    mount_keep(move || {
        let _ = target.remove_event_listener_with_callback_and_bool(
            kind,
            cb.as_ref().unchecked_ref(),
            true,
        );
        drop(cb);
    });
    Ok(())
}

/// 一次性超时回调：`once_into_js` 在触发后自己释放，不会留下捕获的元素句柄。
fn timeout_once(win: &Window, ms: i32, cb: impl FnOnce() + 'static) {
    let js = Closure::<dyn FnMut()>::once_into_js(cb);
    let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(js.unchecked_ref(), ms);
}

/// 状态条（#status）文本与颜色。只动这三个属性，不碰其它 DOM。
fn status_set(doc: &Document, ok: bool, text: &str, title: Option<&str>) {
    let Some(el) = doc.get_element_by_id("status") else {
        return;
    };
    if ok {
        let _ = el.class_list().add_1("ok");
        let _ = el.class_list().remove_1("bad");
    } else {
        let _ = el.class_list().add_1("bad");
        let _ = el.class_list().remove_1("ok");
    }
    let _ = el.set_text_content(Some(text));
    if let Some(t) = title {
        let _ = el.set_attribute("title", t);
    }
}

/// 拉一次 `GET /__health` 并改写状态条。与 JS 版 `health()` 同口径：
/// 通了显示「已连接 {base}」，没通显示「未连接服务:{detail}」，请求失败显示代理异常。
fn status_poll(win: &Window, doc: &Document) {
    if STATUS_POLLING.with(|c| c.replace(true)) {
        return;
    }
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let done = || {
            STATUS_POLLING.with(|c| c.set(false));
        };
        match fetch_get(&w, "/__health").await {
            Some((200, body)) => {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                    if value.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                        let base = value
                            .get("base")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let cfg = value
                            .get("configDir")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let text = if base.is_empty() {
                            "已连接".to_string()
                        } else {
                            format!("已连接 {base}")
                        };
                        status_set(&d, true, &text, Some(&format!("配置目录: {cfg}")));
                        done();
                        return;
                    }
                    let detail = value
                        .get("detail")
                        .and_then(|v| v.as_str())
                        .unwrap_or("OpenCode 可能未运行");
                    status_set(&d, false, &format!("未连接服务:{detail}"), None);
                }
            }
            Some(_) | None => status_set(&d, false, "本地代理异常", None),
        }
        done();
    });
}

/// 状态条接线：首屏立即拉一次，之后 15 秒轮询（与 JS 版同周期）。
/// 轮询句柄交给 mount_keep，换会话时随其它挂载期资源一起清掉。
fn setup_status(win: &Window, doc: &Document) {
    if doc.get_element_by_id("status").is_none() {
        return;
    }
    status_poll(win, doc);
    let w = win.clone();
    let d = doc.clone();
    let tick = Closure::<dyn FnMut()>::new(move || status_poll(&w, &d));
    let Ok(id) = win.set_interval_with_callback_and_timeout_and_arguments_0(
        tick.as_ref().unchecked_ref(),
        15_000,
    ) else {
        return;
    };
    let win = win.clone();
    mount_keep(move || {
        let _ = win.clear_interval_with_handle(id);
        drop(tick);
    });
}

/// 换会话前收尾：停定时器、摘事件处理函数、抬高代次。共享 SSE 连接保留。
///
/// 消息区不重新藏起来：换 body 与重新挂载在同一个任务里跑完，浏览器不会画中间态；
/// 而恢复 `js-ready` 之前藏起来反而会在慢机器上留一帧空白。
fn unmount(win: &Window) {
    // 先摘这一代挂上的监听与定时器，再释放闭包；晚于 body 替换就摘不到了。
    // 这一步同时放掉闭包捕获的元素句柄，旧 body 才能被回收。
    let mounted: Vec<Box<dyn FnOnce()>> = MOUNTED.with(|m| m.borrow_mut().drain(..).collect());
    for cleanup in mounted {
        cleanup();
    }
    EPOCH.with(|c| c.set(c.get() + 1));
    // 新页面不该继承旧页面的面板与历史游标。
    CMD_OPEN.with(|c| c.set(false));
    CMD_ITEMS.with(|i| i.borrow_mut().clear());
    CMD_RANGE.with(|r| r.set(None));
    // @ 引用只在本页的输入过程里有效：换会话后旧路径不能继续生效。
    MENTION_OPEN.with(|c| c.set(false));
    MENTION_ITEMS.with(|i| i.borrow_mut().clear());
    MENTION_RANGE.with(|r| r.set(None));
    MENTION_HITS.with(|h| h.borrow_mut().clear());
    let timer = MENTION_TIMER.with(|t| {
        let old = t.get();
        t.set(0);
        old
    });
    if timer != 0 {
        let _ = win.clear_timeout_with_handle(timer);
    }
    HIST_AT.with(|a| a.set(-1));
    HIST_DRAFT.with(|d| d.borrow_mut().clear());
    LIVE.with(|l| *l.borrow_mut() = None);
    LIVE_WAKE.with(|l| *l.borrow_mut() = None);
    LIST_WAKE.with(|l| *l.borrow_mut() = None);
    ASKS_WAKE.with(|l| *l.borrow_mut() = None);
    CONTROL_QUEUE.with(|q| *q.borrow_mut() = None);
}

fn following() -> bool {
    FOLLOWING.with(|v| v.get())
}

fn set_following(on: bool) {
    FOLLOWING.with(|v| v.set(on));
}

fn last_top() -> f64 {
    LAST_TOP.with(|v| v.get())
}

fn set_last_top(top: f64) {
    LAST_TOP.with(|v| v.set(top));
}

/// 回到最新并继续跟随。
fn pin_bottom(box_el: &Element) {
    box_el.set_scroll_top(box_el.scroll_height());
    set_last_top(box_el.scroll_top() as f64);
    set_following(true);
}

/// 流式增量用的贴底：同一帧里的多次调用只读一次 scrollHeight。
///
/// 每个 token 都 `scrollTop = scrollHeight` 会把刚变长的长文档整篇强制重排一次；
/// 一次生成上百条增量时，主线程就只剩排版。合并到下一帧后，一帧最多排一次。
fn pin_bottom_soon(doc: &Document) {
    if !following() || PIN_RAF.get() {
        return;
    }
    let Some(win) = web_sys::window() else {
        return;
    };
    PIN_RAF.set(true);
    let gen = epoch();
    let doc = doc.clone();
    let cb = Closure::<dyn FnMut()>::once_into_js(move || {
        PIN_RAF.set(false);
        // 已经换到别的会话：这一帧属于旧页面，不能再碰新页面的滚动位置。
        if epoch() != gen || !following() {
            return;
        }
        if let Some(box_el) = doc.get_element_by_id("messages") {
            pin_bottom(&box_el);
        }
    });
    if win.request_animation_frame(cb.unchecked_ref()).is_err() {
        PIN_RAF.set(false);
    }
}

/// 滚动事件里更新「是否跟随」：上滑先判，小幅上滑不能被 80px 的贴底余量吃掉。
fn track_scroll(box_el: &Element) {
    let top = box_el.scroll_top() as f64;
    let last = last_top();
    if top < last - 1.0 {
        set_following(at_bottom_exact(
            top,
            box_el.scroll_height() as f64,
            box_el.client_height() as f64,
        ));
    } else if top > last + 1.0 && is_near_bottom(box_el) {
        set_following(true);
    }
    set_last_top(top);
}

/// 当前屏上第一条可见消息 + 它距滚动口上沿的偏移。
fn scroll_anchor(box_el: &Element) -> ScrollMemo {
    let box_top = box_el.get_bounding_client_rect().top();
    let mut id = String::new();
    let mut off = 0.0;
    if let Ok(nodes) = box_el.query_selector_all("article.msg") {
        for i in 0..nodes.length() {
            let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            let rect = el.get_bounding_client_rect();
            if rect.top() - box_top + rect.height() > 0.0 {
                let current = el.id();
                if !current.is_empty() {
                    id = current;
                    off = (rect.top() - box_top).round();
                }
                break;
            }
        }
    }
    ScrollMemo {
        id,
        off,
        top: box_el.scroll_top() as f64,
        bottom: is_near_bottom(box_el),
    }
}

/// 把锚消息放回原来的屏幕位置；消息已经不在（被删或掉出这一页）时退回像素值。
fn apply_scroll_anchor(doc: &Document, box_el: &Element, memo: &ScrollMemo) {
    if !memo.id.is_empty() {
        if let Some(el) = doc.get_element_by_id(&memo.id) {
            let node: &web_sys::Node = el.unchecked_ref();
            if box_el.contains(Some(node)) {
                let delta =
                    el.get_bounding_client_rect().top() - box_el.get_bounding_client_rect().top();
                let target = anchor_scroll_top(
                    box_el.scroll_top() as f64,
                    delta,
                    memo.off,
                );
                box_el.set_scroll_top(target.round() as i32);
                set_last_top(box_el.scroll_top() as f64);
                return;
            }
        }
    }
    box_el.set_scroll_top(memo.top.round().max(0.0) as i32);
    set_last_top(box_el.scroll_top() as f64);
}

/// 标记 `start()` 已经跑完，供脚本判断交互已经接管。
///
/// 只写 `<html>` 上的一个属性，样式与业务逻辑都不读它；同文档切标签不经过
/// `start()`，标记保持不变。
fn mark_ready(doc: &Document) {
    if let Some(root) = doc.document_element() {
        let _ = root.set_attribute("data-ocs-ready", "1");
    }
}

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let win = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let doc = win
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    // 服务端 303 回列表页时会带一个标签清理参数：`dead` 表示会话已不存在（另有
    // 提示），`drop` 表示刚删掉的会话（提示由 ok= 承担）。localStorage 里残留的
    // 标签一并摘掉，标签栏首帧就不会再画它。
    for key in ["dead", "drop"] {
        if let Some(id) = url_param(&win, key).filter(|id| !id.is_empty()) {
            evict_stored_tab(&win, &id);
        }
    }
    setup_visibility(&doc)?;
    setup_sse_hub(&win, &doc)?;
    setup_mention_debounce(&win, &doc);
    // document 级委托：body 随标签切换整份替换，监听仍有效。
    setup_code_copy(&doc)?;
    if doc.get_element_by_id("chat-shell").is_none() {
        // 列表页也有顶栏与标签栏：即时筛选不依赖会话页元素。
        setup_topbar(&win, &doc)?;
        setup_toast(&win, &doc)?;
        setup_tabs(&win, &doc, "")?;
        setup_row_menu(&win, &doc)?;
        setup_delete_confirm(&win, &doc)?;
        setup_list_live(&win, &doc)?;
        // 列表页左栏的宽度拖动 / 收起复用会话页的 setup_side（分栏条在列表页同样渲染）。
        if let Some(shell) = doc.query_selector(".home-shell").ok().flatten() {
            setup_side(&win, &doc, &shell)?;
        }
        setup_list_retry(&win, &doc)?;
        setup_status(&win, &doc);
        setup_update_guard(&win, &doc)?;
        setup_whats_new(&win, &doc)?;
        newdlg::setup(&win, &doc)?;
        mark_ready(&doc);
        return Ok(());
    }
    mount_session(&win, &doc)?;
    // 标签栏改成同文档切换后，浏览器前进/后退也要按同一套流程换内容。
    setup_popstate(&win, &doc)?;
    mark_ready(&doc);
    Ok(())
}

/// 给当前 `#chat-shell` 挂上全部会话页交互。
///
/// 首次加载与标签切换共用：切标签时整份 body 已被换掉，旧元素上的监听随之作废，
/// 这里按新 DOM 重新绑定；上一代的定时器/SSE 由 [`unmount`] 清掉。
fn mount_session(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(shell) = doc.get_element_by_id("chat-shell") else {
        return Ok(());
    };
    let session = shell.get_attribute("data-session-id").unwrap_or_default();

    // 同文档切标签后左栏是新渲染的行，按内存里的待处理问询补回 ⚑ 徽标。
    repaint_asks(doc);

    // 技能选择跟着会话走：切走时存回原会话，切回来再认回（与 JS 版 skillCache 一致）。
    let prev_skill_session = SKILL_SESSION.with(|s| s.borrow().clone());
    if prev_skill_session != session {
        if !prev_skill_session.is_empty() {
            stash_skill_hits();
        }
        restore_skill_hits(&session);
    }

    // 顶栏也在 body 里，换页后同样要重绑。
    setup_topbar(win, doc)?;
    setup_status(win, doc);
    setup_update_guard(win, doc)?;
    setup_whats_new(win, doc)?;
    setup_side(win, doc, &shell)?;
    setup_composer(win, doc, &session)?;
    setup_action_guards(win, doc, &session)?;
    setup_palette(win, doc, &session)?;
    // 草稿要在输入区挂好之后再回填，才能触发自动增高。
    restore_draft(win, doc, &session);
    // 先补回思考正文再加高，滚动锚点按补完后的高度还原。
    restore_reasoning(win, doc, &session);
    setup_scroll(win, doc, &session)?;
    setup_toast(win, doc)?;
    if let Some((text, kind)) = take_pending_toast() {
        show_toast(win, doc, &text, &kind);
    }
    setup_picker(win, doc)?;
    setup_export(win, doc)?;
    setup_delete_confirm(win, doc)?;
    setup_tabs(win, doc, &session)?;
    setup_row_menu(win, doc)?;
    // 滚动位置已经还原：首屏隐藏消息区，避免 SSR 先画在顶上再被 WASM 拉走。
    if let Some(root) = doc.document_element() {
        let _ = root.class_list().add_1("js-ready");
    }
    setup_composer_toggle(win, doc)?;
    setup_controls(win, doc)?;
    setup_images(win, doc)?;
    setup_attach(win, doc, &session)?;
    let live = setup_live(win, doc, &session)?;
    setup_events(win, doc, &session, live.clone())?;
    setup_asks(win, doc, &session)?;
    setup_asks_ui(win, doc)?;
    setup_ask_custom(doc)?;
    setup_inbox(win, doc, &session, live.clone())?;
    setup_interrupt_keys(win, doc, &session, live)?;
    setup_details_url(win, doc);
    newdlg::setup(win, doc)?;
    // 首帧由服务端按参数画出布局；对话框与图片预览在挂载后按地址栏补开。
    sync_url_state(win, doc);
    Ok(())
}

/// 预取正文的可用时长。鼠标停在标签上犹豫十几秒再点也还能命中；页面挂载后
/// 仍会走 `/live` 对账，所以稍旧的正文不会长期留在屏幕上。
const PREFETCH_TTL_MS: f64 = 300_000.0;
/// 最多留几页预取正文，避免标签很多时把整页 HTML 一直攒在内存里。
const PREFETCH_MAX: usize = 12;

/// 取走命中的预取正文；顺手清掉过期条目。
fn take_prefetch(href: &str) -> Option<String> {
    PREFETCH.with(|slot| {
        let mut map = slot.borrow_mut();
        let now = js_sys::Date::now();
        map.retain(|_, (at, _)| now - *at < PREFETCH_TTL_MS);
        map.remove(href).map(|(_, text)| text)
    })
}

/// 标签上的指针进入/按下或键盘聚焦时先取整页，点下去就不用再等服务端渲染。
/// 同一时间只预取一页；有请求在飞时只记下最后停到的目标，等它完成再取，
/// 避免扫过一排标签就同时向上游发起一堆整页渲染。
fn prefetch_page(win: &Window, href: String) {
    let now = js_sys::Date::now();
    if PREFETCH.with(|slot| {
        slot.borrow()
            .get(&href)
            .is_some_and(|(at, _)| now - *at < PREFETCH_TTL_MS)
    }) {
        return;
    }
    let busy = PREFETCH_INFLIGHT.with(|slot| !slot.borrow().is_empty());
    if busy {
        if !PREFETCH_INFLIGHT.with(|slot| slot.borrow().contains(&href)) {
            PREFETCH_NEXT.with(|slot| *slot.borrow_mut() = Some(href));
        }
        return;
    }
    PREFETCH_INFLIGHT.with(|slot| {
        slot.borrow_mut().insert(href.clone());
    });
    PREFETCH_NEXT.with(|slot| *slot.borrow_mut() = None);
    let w = win.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let fetched = fetch_get(&w, &href).await;
        PREFETCH_INFLIGHT.with(|slot| {
            slot.borrow_mut().remove(&href);
        });
        if let Some((200, text)) = fetched {
            PREFETCH.with(|slot| {
                let mut map = slot.borrow_mut();
                let now = js_sys::Date::now();
                map.retain(|_, (at, _)| now - *at < PREFETCH_TTL_MS);
                if map.len() >= PREFETCH_MAX && !map.contains_key(&href) {
                    if let Some(oldest) = map
                        .iter()
                        .min_by(|a, b| {
                            a.1 .0
                                .partial_cmp(&b.1 .0)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .map(|(key, _)| key.clone())
                    {
                        map.remove(&oldest);
                    }
                }
                map.insert(href.clone(), (now, text));
            });
        }
        let next = PREFETCH_NEXT.with(|slot| slot.borrow_mut().take());
        if let Some(next) = next {
            if next != href {
                prefetch_page(&w, next);
            }
        }
    });
}

/// 让出 `ms` 毫秒。`go()` 等同一地址的预取落地时用；回调只跑一次，不积闭包。
async fn sleep_ms(win: &Window, ms: i32) {
    let promise = js_sys::Promise::new(&mut |resolve, _reject| {
        let cb = Closure::once_into_js(move || {
            let _ = resolve.call0(&JsValue::NULL);
        });
        let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), ms);
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// 把取回/预取的整页换进当前文档。`seq` 用来丢弃连点标签时已经过期的结果。
fn apply_page(win: &Window, doc: &Document, href: &str, text: &str, push: bool, seq: u32) {
    if NAV_SEQ.with(|s| s.get()) != seq {
        return;
    }
    let fallback = |w: &Window| {
        let _ = w.location().set_href(href);
    };
    let Ok(parser) = web_sys::DomParser::new() else {
        fallback(win);
        return;
    };
    let Ok(next) =
        web_sys::DomParser::parse_from_string(&parser, text, web_sys::SupportedType::TextHtml)
    else {
        fallback(win);
        return;
    };
    let (Some(next_body), Some(_)) = (next.body(), next.get_element_by_id("chat-shell")) else {
        // 目标不是会话页（登录/错误页）：退回整页导航，别把半截内容塞进来。
        fallback(win);
        return;
    };
    let title = next.title();
    // 直接把解析好的 body 收养进当前文档：比 innerHTML 重解析一遍省一次整页
    // 解析和一次 400 KB 级别的序列化。脚本元素先摘掉，避免插回文档时被重放。
    let Ok(adopted) = doc.adopt_node(&next_body) else {
        fallback(win);
        return;
    };
    let Some(adopted_body) = adopted.dyn_into::<Element>().ok() else {
        fallback(win);
        return;
    };
    if let Ok(scripts) = adopted_body.query_selector_all("script") {
        for i in (0..scripts.length()).rev() {
            if let Some(node) = scripts.item(i) {
                if let Some(parent) = node.parent_node() {
                    let _ = parent.remove_child(&node);
                }
            }
        }
    }
    // 旧页先把滚动位置写进 sessionStorage，再让位。
    let _ = win.dispatch_event(&Event::new("pagehide").unwrap());
    unmount(win);
    let (Some(root), Some(old_body)) = (doc.document_element(), doc.body()) else {
        fallback(win);
        return;
    };
    let _ = root.replace_child(&adopted_body, &old_body);
    if !title.is_empty() {
        let _ = doc.set_title(&title);
    }
    if push {
        if let Ok(history) = win.history() {
            let _ = history.push_state_with_url(&JsValue::NULL, "", Some(href));
        }
    }
    set_following(true);
    set_last_top(0.0);
    let _ = mount_session(win, doc);
    // window 的 load 只在首次加载时发过，补一次让「图片加载完再贴底」
    // 的逻辑照常跑；旧一代的处理器已按代次退出。
    let _ = win.dispatch_event(&Event::new("load").unwrap());
}

/// 同文档切到另一个会话：取整页 HTML，只换 body，旧内容一直留到新内容解析完。
/// 地址在鼠标悬停时已经取过就直接用，省掉一次请求与服务端渲染。
fn go(win: Window, doc: Document, href: String, push: bool) {
    // 用户已经决定切走：不再接着预取之前扫过的其它标签。
    PREFETCH_NEXT.with(|slot| *slot.borrow_mut() = None);
    let seq = NAV_SEQ.with(|s| {
        let next = s.get() + 1;
        s.set(next);
        next
    });
    if let Some(text) = take_prefetch(&href) {
        apply_page(&win, &doc, &href, &text, push, seq);
        return;
    }
    let w = win.clone();
    wasm_bindgen_futures::spawn_local(async move {
        // 鼠标刚移到标签上就按下时，悬停预取还在飞：等这一份落地，别对同一地址
        // 再发一次整页请求（两次请求会互相拖慢，也浪费一次服务端渲染）。
        for _ in 0..150 {
            if NAV_SEQ.with(|s| s.get()) != seq {
                return;
            }
            if let Some(text) = take_prefetch(&href) {
                apply_page(&w, &doc, &href, &text, push, seq);
                return;
            }
            if !PREFETCH_INFLIGHT.with(|s| s.borrow().contains(&href)) {
                break;
            }
            sleep_ms(&w, 20).await;
        }
        let fetched = fetch_get(&w, &href).await;
        if NAV_SEQ.with(|s| s.get()) != seq {
            return;
        }
        match fetched {
            Some((200, text)) => apply_page(&w, &doc, &href, &text, push, seq),
            // 目标会话已不存在：留在当前页，摘掉残留标签并提示，不再整页跳到错误页。
            Some((404, _)) => missing_session(&w, &doc, &href),
            None | Some(_) => {
                let _ = w.location().set_href(&href);
                return;
            }
        }
    });
}

/// 同文档切换拿到 404：目标会话已被删除。能认出是标签就一并摘掉。
fn missing_session(win: &Window, doc: &Document, href: &str) {
    let removed = session_id_in_href(href).is_some_and(|id| {
        TAB_EVICT.with(|slot| slot.borrow().as_ref().is_some_and(|evict| evict(&id)))
    });
    let text = if removed {
        "会话不存在，已关闭该标签。"
    } else {
        "会话不存在或已被删除。"
    };
    show_toast(win, doc, text, "bad");
}

/// 从 `/s/<id>` 里取出会话 ID；绝对地址与带查询串的都认，带子路径的不算标签页。
fn session_id_in_href(href: &str) -> Option<String> {
    let path = href.split(['?', '#']).next()?;
    let path = match path.find("://") {
        Some(i) => {
            let rest = &path[i + 3..];
            rest.find('/').map(|j| &rest[j..]).unwrap_or("")
        }
        None => path,
    };
    let rest = path.strip_prefix("/s/")?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest.to_string())
}

/// 前进/后退：路径换了会话就按同文档流程换内容，退回列表页则整页加载。
fn setup_popstate(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let w = win.clone();
    let doc2 = doc.clone();
    let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
        let path = w.location().pathname().unwrap_or_default();
        if !path.starts_with("/s/") {
            let _ = w.location().reload();
            return;
        }
        let current = doc2
            .get_element_by_id("chat-shell")
            .and_then(|el| el.get_attribute("data-session-id"))
            .unwrap_or_default();
        if path.rsplit('/').next().unwrap_or("") == current {
            sync_url_state(&w, &doc2);
            return;
        }
        let search = w.location().search().unwrap_or_default();
        go(w.clone(), doc2.clone(), format!("{path}{search}"), false);
    });
    win.add_event_listener_with_callback("popstate", cb.as_ref().unchecked_ref())?;
    cb.forget();
    Ok(())
}

/// 顶栏：有脚本时隐藏「筛选」按钮。列表页搜索与筛选原位刷新，会话页维持整页提交。
fn setup_topbar(win: &Window, doc: &Document) -> Result<(), JsValue> {
    if let Some(root) = doc.document_element() {
        let _ = root.class_list().add_1("js");
    }
    setup_filter_toggle(win, doc)?;
    let Some(form_el) = doc.query_selector(".topbar-form").ok().flatten() else {
        return Ok(());
    };
    let form: HtmlFormElement = form_el.dyn_into()?;
    let list_mode =
        doc.get_element_by_id("chat-shell").is_none() && doc.get_element_by_id("count").is_some();
    let timer = Rc::new(Cell::new(0i32));

    if let Some(search) = doc.get_element_by_id("search") {
        let submit = Rc::new(Closure::<dyn FnMut()>::new({
            let win = win.clone();
            let doc = doc.clone();
            let form = form.clone();
            let timer = timer.clone();
            move || {
                timer.set(0);
                if list_mode {
                    refresh_list_in_place(&win, &doc, &form, true);
                } else {
                    let _ = form.request_submit();
                }
            }
        }));
        let handler = {
            let win = win.clone();
            let timer = timer.clone();
            let submit = submit.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let old = timer.replace(0);
                if old != 0 {
                    win.clear_timeout_with_handle(old);
                }
                if let Ok(handle) = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                    submit.as_ref().as_ref().unchecked_ref(),
                    250,
                ) {
                    timer.set(handle);
                }
            })
        };
        bind_listener(&search, "input", handler)?;
    }

    if list_mode {
        // Enter 与「筛选」按钮：不再整页导航，避免丢焦点和新增历史条目。
        let submit = {
            let win = win.clone();
            let doc = doc.clone();
            let form = form.clone();
            let timer = timer.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
                ev.prevent_default();
                let old = timer.replace(0);
                if old != 0 {
                    win.clear_timeout_with_handle(old);
                }
                refresh_list_in_place(&win, &doc, &form, true);
            })
        };
        bind_listener(&form, "submit", submit)?;
    }

    let change = {
        let win = win.clone();
        let doc = doc.clone();
        let form = form.clone();
        let timer = timer.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let tag = target.tag_name();
            let is_checkbox =
                tag == "INPUT" && target.get_attribute("type").as_deref() != Some("search");
            if tag == "SELECT" || is_checkbox {
                if list_mode {
                    let old = timer.replace(0);
                    if old != 0 {
                        win.clear_timeout_with_handle(old);
                    }
                    refresh_list_in_place(&win, &doc, &form, true);
                } else {
                    let _ = form.request_submit();
                }
            }
        })
    };
    bind_listener(&form, "change", change)?;
    Ok(())
}

/// 把顶栏表单序列化成查询串；空值也保留，和原生 GET 提交一致。
fn form_query(form: &HtmlFormElement) -> String {
    let Ok(data) = web_sys::FormData::new_with_form(form) else {
        return String::new();
    };
    let entries = web_sys::FormData::entries(&data);
    let mut out = String::new();
    loop {
        let Ok(next) = js_sys::Iterator::next(&entries) else {
            break;
        };
        if next.done() {
            break;
        }
        let pair = js_sys::Array::from(&next.value());
        let name = pair.get(0).as_string().unwrap_or_default();
        let value = pair.get(1).as_string().unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(&encode_component(&name));
        out.push('=');
        out.push_str(&encode_component(&value));
    }
    out
}

/// 列表页筛选地址。`partial` 为真时追加 `partial=1` 取左栏片段；
/// 路径取当前地址，保留夹具挂在 `/list` 之类路径下的情况。
fn list_url(win: &Window, form: &HtmlFormElement, partial: bool) -> String {
    let path = win
        .location()
        .pathname()
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "/".to_string());
    let query = form_query(form);
    if query.is_empty() && !partial {
        return path;
    }
    let mut url = path;
    url.push('?');
    if !query.is_empty() {
        url.push_str(&query);
    }
    if partial {
        if !query.is_empty() {
            url.push('&');
        }
        url.push_str("partial=1");
    }
    url
}

/// 用片段替换左栏、计数、目录选项与「刷新」链接。返回 false 表示片段不可用。
fn apply_list_partial(doc: &Document, value: &serde_json::Value) -> bool {
    let Some(side) = value.get("side").and_then(|v| v.as_str()) else {
        return false;
    };
    let Some(old) = doc.query_selector("aside.home-side").ok().flatten() else {
        return false;
    };
    let Ok(holder) = doc.create_element("div") else {
        return false;
    };
    holder.set_inner_html(side);
    let Some(fresh) = holder
        .children()
        .item(0)
        .and_then(|node| node.dyn_into::<Element>().ok())
    else {
        return false;
    };
    let node: &web_sys::Node = fresh.unchecked_ref();
    let _ = old.replace_with_with_node_1(node);
    if let Some(count) = value.get("count").and_then(|v| v.as_str()) {
        if let Some(el) = doc.get_element_by_id("count") {
            let node: &web_sys::Node = el.unchecked_ref();
            node.set_text_content(Some(count));
        }
    }
    if let Some(dirs) = value.get("dirs").and_then(|v| v.as_str()) {
        if let Some(sel) = doc.get_element_by_id("dirFilter") {
            sel.set_inner_html(dirs);
        }
    }
    if let Some(refresh) = value.get("refresh").and_then(|v| v.as_str()) {
        if let Some(a) = doc.get_element_by_id("refreshLink") {
            let _ = a.set_attribute("href", refresh);
        }
    }
    true
}

/// 列表页原位刷新。地址用 `replaceState` 同步，不新增历史条目；
/// 请求失败在左栏显示「加载失败 + 重试」（对照 JS 版 `#listState`），
/// 只有响应不是 JSON 片段时才退回整页提交。
fn refresh_list_in_place(
    win: &Window,
    doc: &Document,
    form: &HtmlFormElement,
    update_history: bool,
) {
    let win = win.clone();
    let doc = doc.clone();
    let form = form.clone();
    let shown = list_url(&win, &form, false);
    let url = list_url(&win, &form, true);
    let gen = epoch();
    wasm_bindgen_futures::spawn_local(async move {
        let fetched = fetch_get(&win, &url).await;
        if epoch() != gen {
            // 已经换到别的页面，旧结果不能再写回 DOM。
            return;
        }
        if list_url(&win, &form, false) != shown {
            // 响应回来前输入框又变了，丢弃这次结果（包括失败状态），等下一轮防抖。
            return;
        }
        let Some((status, text)) = fetched else {
            show_list_state(&doc, "加载失败：网络请求失败");
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            if status != 200 {
                // 非 JSON 响应（错误页等）：退回整页提交，由服务端渲染错误页。
                let _ = form.submit();
            }
            return;
        };
        if let Some(err) = value.get("error").and_then(|v| v.as_str()) {
            // 上游取会话失败：保留现有列表，内联显示原因与「重试」。
            show_list_state(&doc, err);
            return;
        }
        hide_list_state(&doc);
        hide_menu_by_id(&doc, "rowMenu");
        if !apply_list_partial(&doc, &value) {
            let _ = form.submit();
            return;
        }
        // 片段整块替换后，按内存里的待处理问询重放行内徽标。
        repaint_asks(&doc);
        if update_history {
            if let Ok(history) = win.history() {
                let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&shown));
            }
        }
    });
}

/// 左栏「加载失败 + 重试」状态行（对照 JS 版 §8.45 的 `#listState`）。
fn show_list_state(doc: &Document, msg: &str) {
    let Some(el) = doc.get_element_by_id("listState") else {
        return;
    };
    if let Some(text) = doc.get_element_by_id("listStateText") {
        let _ = text.set_text_content(Some(msg));
    }
    if let Some(btn) = doc.get_element_by_id("lsRetry") {
        let _ = btn.remove_attribute("hidden");
    }
    let _ = el.remove_attribute("hidden");
}

fn hide_list_state(doc: &Document) {
    if let Some(el) = doc.get_element_by_id("listState") {
        let _ = el.set_attribute("hidden", "hidden");
    }
}

/// 左栏「重试」按钮：按当前筛选重发片段请求。片段每次替换都会重建按钮，
/// 故用 document 级委托（与代码块复制同一套路）。
fn setup_list_retry(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let win2 = win.clone();
    let doc2 = doc.clone();
    let click = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return;
        };
        let Some(_btn) = target.closest("#lsRetry").ok().flatten() else {
            return;
        };
        hide_list_state(&doc2);
        let Some(form_el) = doc2.query_selector(".topbar-form").ok().flatten() else {
            return;
        };
        let Ok(form) = form_el.dyn_into::<HtmlFormElement>() else {
            return;
        };
        refresh_list_in_place(&win2, &doc2, &form, false);
    });
    doc.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
    click.forget();
    Ok(())
}

/// 问询徽标：与 JS 版 `store.asks` 同源，只由 SSE 增量维护。
///
/// `form.created` 加入、`form.replied/cancelled` 移除；`permission.asked`
/// 加入、`permission.replied/rejected` 移除。键带 kind，避免两类 id 撞车。
/// 返回受影响的会话 ID；事件与本页无关时返回 `None`。
fn ask_event(kind: &str, payload: Option<&serde_json::Value>) -> Option<String> {
    let data = payload?;
    let key = match kind {
        "form.created" => {
            let form = data.get("form")?;
            let id = form.get("id").and_then(|v| v.as_str())?;
            let sid = form
                .get("sessionID")
                .and_then(|v| v.as_str())
                .or_else(|| data.get("sessionID").and_then(|v| v.as_str()))?;
            let key = format!("form:{id}");
            ASKS.with(|asks| {
                asks.borrow_mut().insert(key, sid.to_string());
            });
            return Some(sid.to_string());
        }
        "permission.asked" => {
            let id = data.get("id").and_then(|v| v.as_str())?;
            let sid = data.get("sessionID").and_then(|v| v.as_str())?;
            let key = format!("permission:{id}");
            ASKS.with(|asks| {
                asks.borrow_mut().insert(key, sid.to_string());
            });
            return Some(sid.to_string());
        }
        "form.replied" | "form.cancelled" => format!("form:{}", data.get("id")?.as_str()?),
        "permission.replied" | "permission.rejected" => {
            let id = data
                .get("requestID")
                .and_then(|v| v.as_str())
                .or_else(|| data.get("id").and_then(|v| v.as_str()))?;
            format!("permission:{id}")
        }
        _ => return None,
    };
    ASKS.with(|asks| asks.borrow_mut().remove(&key))
}

fn ask_count(session: &str) -> usize {
    ASKS.with(|asks| {
        asks
            .borrow()
            .values()
            .filter(|sid| sid.as_str() == session)
            .count()
    })
}

fn drop_asks_for(session: &str) {
    ASKS.with(|asks| asks.borrow_mut().retain(|_, sid| sid != session));
}

/// 按当前集合重画某一行的 ⚑ 徽标；行不存在时安静退出。
fn paint_ask_badge(doc: &Document, session: &str) {
    let selector = format!("tr[data-id=\"{session}\"]");
    let Some(row) = doc.query_selector(&selector).ok().flatten() else {
        return;
    };
    let Some(holder) = row
        .query_selector(".tmain")
        .ok()
        .flatten()
        .or_else(|| row.query_selector("td.title").ok().flatten())
    else {
        return;
    };
    if let Ok(list) = holder.query_selector_all(".ask-badge") {
        for i in 0..list.length() {
            if let Some(node) = list.item(i) {
                if let Some(parent) = node.parent_node() {
                    let _ = parent.remove_child(&node);
                }
            }
        }
    }
    let count = ask_count(session);
    if count == 0 {
        return;
    }
    let Ok(badge) = doc.create_element("span") else {
        return;
    };
    let _ = badge.set_attribute("class", "ask-badge");
    let _ = badge.set_attribute("title", "有待处理问询");
    badge.set_text_content(Some(&format!("⚑ {count}")));
    let _ = holder.append_child(&badge);
}

/// 左栏被片段整块替换后重放已知徽标。
fn repaint_asks(doc: &Document) {
    let sessions: Vec<String> = ASKS.with(|asks| {
        let mut list: Vec<String> = asks.borrow().values().cloned().collect();
        list.sort();
        list.dedup();
        list
    });
    for session in sessions {
        paint_ask_badge(doc, &session);
    }
}

/// 列表页实时更新：会话新建/删除/状态变化后，防抖重取左栏。
/// 翻到更旧一页（`cursor=`）时不刷新，避免把当前分页换回第一页。
fn setup_list_live(win: &Window, doc: &Document) -> Result<(), JsValue> {
    // 只给真正的列表页接事件流：会话页有自己的处理，别的页面没有可替换的左栏。
    if doc.get_element_by_id("chat-shell").is_some()
        || doc.get_element_by_id("count").is_none()
        || doc.query_selector("aside.home-side").ok().flatten().is_none()
    {
        return Ok(());
    }
    let timer = Rc::new(Cell::new(0i32));
    let schedule: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let timer = timer.clone();
        Rc::new(move || {
            if doc.hidden() {
                return;
            }
            if win
                .location()
                .search()
                .map(|s| s.contains("cursor="))
                .unwrap_or(false)
            {
                return;
            }
            let old = timer.replace(0);
            if old != 0 {
                win.clear_timeout_with_handle(old);
            }
            let w = win.clone();
            let d = doc.clone();
            let tm = timer.clone();
            let cb = Closure::<dyn FnMut()>::once_into_js(move || {
                tm.set(0);
                let Some(form_el) = d.query_selector(".topbar-form").ok().flatten() else {
                    return;
                };
                let Ok(form) = form_el.dyn_into::<HtmlFormElement>() else {
                    return;
                };
                refresh_list_in_place(&w, &d, &form, false);
            });
            if let Ok(handle) =
                win.set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), 500)
            {
                timer.set(handle);
            }
        })
    };
    let connected = Rc::new(Cell::new(sse_hub_open()));
    let dirty = Rc::new(Cell::new(false));
    let handler: Rc<dyn Fn(&str)> = {
        let win = win.clone();
        let doc = doc.clone();
        let schedule = schedule.clone();
        let connected = connected.clone();
        let dirty = dirty.clone();
        let gen = epoch();
        Rc::new(move |data: &str| {
            if epoch() != gen {
                return;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
                return;
            };
            let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let payload = value.get("data");
            // 问询事件只改行内徽标，不重取左栏；隐藏页记下状态，回到前台再重画。
            if let Some(hit) = ask_event(kind, payload) {
                if !doc.hidden() {
                    paint_ask_badge(&doc, &hit);
                }
                return;
            }
            if kind == "server.connected" {
                if !connected.replace(true) {
                    return;
                }
            } else if !matches!(
                kind,
                "session.created"
                    | "session.updated"
                    | "session.deleted"
                    | "session.renamed"
                    | "session.moved"
                    | "session.agent.selected"
                    | "session.model.selected"
                    | "session.idle"
                    | "session.error"
                    | "shell.created"
                    | "shell.exited"
                    | "shell.deleted"
            ) {
                return;
            }
            if kind == "session.deleted" {
                let sid = payload.and_then(|d| {
                    d.get("id")
                        .and_then(|v| v.as_str())
                        .or_else(|| d.get("sessionID").and_then(|v| v.as_str()))
                });
                if let Some(sid) = sid {
                    drop_asks_for(sid);
                    purge_history(&win, sid);
                }
            }
            if doc.hidden() {
                dirty.set(true);
                return;
            }
            schedule();
        })
    };
    LIST_WAKE.with(|slot| {
        let schedule = schedule.clone();
        let dirty = dirty.clone();
        *slot.borrow_mut() = Some(Rc::new(move || {
            if dirty.replace(false) {
                schedule();
            }
        }));
    });
    let token = hub_attach(handler, make_hub_status(win, doc));
    let win2 = win.clone();
    mount_keep(move || {
        let old = timer.replace(0);
        if old != 0 {
            let _ = win2.clear_timeout_with_handle(old);
        }
        LIST_WAKE.with(|slot| *slot.borrow_mut() = None);
        hub_detach(token);
    });
    Ok(())
}

/// 窄屏的「筛选」按钮：展开/收起工程目录、排序、已归档与计数。
/// 没有脚本时按钮保持 `hidden`，这些字段照常显示，不影响提交。
/// 筛选面板展开时给表单补一个隐藏字段，提交搜索/筛选后仍保持展开。
fn paint_filter_input(doc: &Document, form: &Element, open: bool) {
    let existing = form
        .query_selector("input[name=\"filters\"]")
        .ok()
        .flatten();
    match (existing, open) {
        (Some(input), false) => {
            let _ = input.remove();
        }
        (Some(input), true) => {
            let _ = input.set_attribute("value", "1");
        }
        (None, true) => {
            if let Ok(el) = doc.create_element("input") {
                let _ = el.set_attribute("type", "hidden");
                let _ = el.set_attribute("name", "filters");
                let _ = el.set_attribute("value", "1");
                let _ = form.append_child(&el);
            }
        }
        (None, false) => {}
    }
}

fn setup_filter_toggle(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(btn) = doc.get_element_by_id("btnFilters") else {
        return Ok(());
    };
    let Some(bar) = doc.get_element_by_id("topbar") else {
        return Ok(());
    };
    let _ = btn.remove_attribute("hidden");
    let _ = btn.set_attribute(
        "aria-expanded",
        if bar.class_list().contains("filters-open") {
            "true"
        } else {
            "false"
        },
    );
    let click = {
        let win = win.clone();
        let btn = btn.clone();
        let bar = bar.clone();
        let doc = doc.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            let open = !bar.class_list().contains("filters-open");
            let _ = bar.class_list().toggle_with_force("filters-open", open);
            let _ = btn.set_attribute("aria-expanded", if open { "true" } else { "false" });
            if let Ok(Some(form)) = doc.query_selector(".topbar-form") {
                paint_filter_input(&doc, &form, open);
            }
            url_set(&win, "filters", if open { Some("1") } else { None }, false);
        })
    };
    bind_listener(&btn, "click", click)?;
    Ok(())
}

/* ----------------------------- 最近会话标签栏 ----------------------------- */

struct TabDrag {
    id: String,
    el: Element,
    ptr: i32,
    touch: bool,
    start_x: f64,
    start_y: f64,
    x: f64,
    y: f64,
    active: bool,
    moved: bool,
    timer: i32,
}


/// 列表页整页跳；会话页走同文档切换，保留左栏与输入区状态。
fn navigate_to(win: &Window, doc: &Document, href: &str) {
    if doc.get_element_by_id("chat-shell").is_some() {
        go(win.clone(), doc.clone(), href.to_string(), true);
    } else {
        let _ = win.location().set_href(href);
    }
}

/// 动作完成后回到同一视图：替换当前历史条目，不因一次置顶/归档多出一条。
fn replace_to(win: &Window, doc: &Document, href: &str) {
    if doc.get_element_by_id("chat-shell").is_some() {
        if let Ok(history) = win.history() {
            let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(href));
        }
        go(win.clone(), doc.clone(), href.to_string(), false);
    } else {
        let _ = win.location().replace(href);
    }
}

fn close_tab_now(
    win: &Window,
    doc: &Document,
    nav: &Element,
    strip: &Element,
    tabs: &Rc<RefCell<Vec<logic::Tab>>>,
    active: &str,
    id: &str,
) {
    let Some(index) = tabs.borrow().iter().position(|tab| tab.id == id) else {
        return;
    };
    let next = {
        let mut list = tabs.borrow_mut();
        list.remove(index);
        save_tabs(win, doc, &list);
        if id == active {
            neighbor_after_close(&list, index).map(str::to_string)
        } else {
            None
        }
    };
    match next {
        Some(next) => {
            // 关掉当前标签后跳到邻居：同样走同文档切换，不整页刷新。
            let href = merge_layout(win, &format!("/s/{next}"));
            go(win.clone(), doc.clone(), href, true);
        }
        None => render_tabs(win, nav, strip, &tabs.borrow(), active),
    }
}

/// 关闭其他标签只移出栏，不动会话本身；留下的不是当前会话时切过去。
fn close_other_tabs_now(
    win: &Window,
    doc: &Document,
    nav: &Element,
    strip: &Element,
    tabs: &Rc<RefCell<Vec<logic::Tab>>>,
    active: &str,
    id: &str,
) {
    if !tabs.borrow().iter().any(|tab| tab.id == id) {
        return;
    }
    {
        let mut list = tabs.borrow_mut();
        list.retain(|tab| tab.id == id);
        save_tabs(win, doc, &list);
    }
    if id != active {
        let href = merge_layout(win, &format!("/s/{id}"));
        navigate_to(win, doc, &href);
    } else {
        render_tabs(win, nav, strip, &tabs.borrow(), active);
    }
}

/* ----------------------------- 右键菜单 ----------------------------- */

fn menu_element(doc: &Document, id: &str) -> Option<HtmlElement> {
    if let Some(el) = doc.get_element_by_id(id) {
        return el.dyn_into::<HtmlElement>().ok();
    }
    let body = doc.body()?;
    let el = doc
        .create_element("div")
        .ok()?
        .dyn_into::<HtmlElement>()
        .ok()?;
    let _ = el.set_id(id);
    let _ = el.set_class_name("ctxmenu");
    let _ = el.set_attribute("role", "menu");
    let _ = el.set_attribute("hidden", "");
    body.append_child(&el).ok()?;
    Some(el)
}

fn menu_visible(menu: &HtmlElement) -> bool {
    !menu.has_attribute("hidden")
}

fn hide_menu(menu: &HtmlElement) {
    let _ = menu.set_attribute("hidden", "");
    let _ = menu.set_inner_html("");
}

fn hide_menu_by_id(doc: &Document, id: &str) {
    if let Some(menu) = doc
        .get_element_by_id(id)
        .and_then(|el| el.dyn_into::<HtmlElement>().ok())
    {
        if menu_visible(&menu) {
            hide_menu(&menu);
        }
    }
}

/// 先把菜单放到 0,0 量出尺寸，再夹回视口内（与旧版两个右键菜单同一算法）。
fn place_menu(menu: &HtmlElement, x: f64, y: f64) {
    let _ = menu.style().set_property("left", "0px");
    let _ = menu.style().set_property("top", "0px");
    let rect = menu.get_bounding_client_rect();
    let (vw, vh) = web_sys::window()
        .map(|w| {
            (
                w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(0.0),
                w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0),
            )
        })
        .unwrap_or((0.0, 0.0));
    let left = x.max(4.0).min((vw - rect.width() - 4.0).max(4.0));
    let top = y.max(4.0).min((vh - rect.height() - 4.0).max(4.0));
    let _ = menu
        .style()
        .set_property("left", &format!("{left}px"));
    let _ = menu.style().set_property("top", &format!("{top}px"));
}

pub(crate) fn page_csrf(doc: &Document) -> String {
    if let Some(token) = doc
        .get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-csrf"))
    {
        return token;
    }
    doc.query_selector(".home-shell[data-csrf]")
        .ok()
        .flatten()
        .and_then(|el| el.get_attribute("data-csrf"))
        .unwrap_or_default()
}

async fn post_action(
    win: &Window,
    doc: &Document,
    id: &str,
    action: &str,
    fields: &[(&str, &str)],
) -> Option<web_sys::Response> {
    // 服务端按 application/x-www-form-urlencoded 解析；用 FormData 会变成
    // multipart，csrf 与字段都取不到。
    let data = web_sys::UrlSearchParams::new().ok()?;
    data.append("csrf", &page_csrf(doc));
    for (key, value) in fields {
        data.append(key, value);
    }
    let body = data.to_string().as_string()?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&JsValue::from_str(&body));
    init.set_mode(web_sys::RequestMode::SameOrigin);
    let headers = web_sys::Headers::new().ok()?;
    headers
        .set("content-type", "application/x-www-form-urlencoded")
        .ok()?;
    init.set_headers(&headers);
    let url = format!("/s/{id}/{action}");
    let req = web_sys::Request::new_with_str_and_init(&url, &init).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .ok()?;
    value.dyn_into::<web_sys::Response>().ok()
}

/// 服务端动作成功时按 303 回到会话页并带 `ok=`；失败带 `err=`。
/// 分叉要跟到新会话；其余动作留在当前地址，并把 `ok` 接到现有查询参数后面，
/// 避免服务端的落地页重定向把列表筛选与布局参数冲掉。
fn finish_action(win: &Window, doc: &Document, resp: Option<web_sys::Response>, navigate: bool) {
    let Some(resp) = resp else {
        show_toast(win, doc, "操作失败", "bad");
        return;
    };
    let final_url = resp.url();
    let landed = web_sys::Url::new(&final_url).ok();
    let err = landed
        .as_ref()
        .and_then(|url| url.search_params().get("err"))
        .filter(|text| !text.is_empty());
    if !resp.ok() || err.is_some() {
        show_toast(win, doc, err.as_deref().unwrap_or("操作失败"), "bad");
        return;
    }
    if navigate {
        navigate_to(win, doc, &final_url);
        return;
    }
    let Some(current) = win.location().href().ok() else {
        let _ = win.location().reload();
        return;
    };
    let Some(url) = web_sys::Url::new(&current).ok() else {
        let _ = win.location().reload();
        return;
    };
    let params = url.search_params();
    params.delete("err");
    params.delete("ok");
    if let Some(ok) = landed
        .as_ref()
        .and_then(|url| url.search_params().get("ok"))
        .filter(|text| !text.is_empty())
    {
        params.set("ok", &ok);
    }
    let href = url.href();
    replace_to(win, doc, &href);
}

fn run_action(
    win: &Window,
    doc: &Document,
    id: &str,
    action: &'static str,
    fields: Vec<(&'static str, String)>,
    navigate: bool,
) {
    let win = win.clone();
    let doc = doc.clone();
    let id = id.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        let borrowed: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let resp = post_action(&win, &doc, &id, action, &borrowed).await;
        finish_action(&win, &doc, resp, navigate);
    });
}

/// 浏览器直接请求上游分叉接口（经代理，无服务端动作 `UPSTREAM_TIMEOUT` 的 10 秒限制）。
/// 上游要复制整段会话历史，大会话可能等待数十秒到数分钟；返回新会话 ID 与标题（若有）。
async fn fork_request(
    win: &Window,
    id: &str,
    before: &str,
) -> Result<(Option<String>, Option<String>), String> {
    let body = if before.is_empty() {
        "{}".to_string()
    } else {
        serde_json::json!({ "before": before }).to_string()
    };
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&JsValue::from_str(&body));
    init.set_mode(web_sys::RequestMode::SameOrigin);
    let headers = web_sys::Headers::new().map_err(|_| "网络错误".to_string())?;
    headers
        .set("content-type", "application/json")
        .map_err(|_| "网络错误".to_string())?;
    init.set_headers(&headers);
    let url = format!("/api/session/{id}/fork");
    let req = web_sys::Request::new_with_str_and_init(&url, &init)
        .map_err(|_| "网络错误".to_string())?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .map_err(|_| "网络错误".to_string())?;
    let resp: web_sys::Response = value.dyn_into().map_err(|_| "网络错误".to_string())?;
    let status = resp.status();
    let text = wasm_bindgen_futures::JsFuture::from(
        resp.text().map_err(|_| "读取响应失败".to_string())?,
    )
    .await
    .map_err(|_| "读取响应失败".to_string())?
    .as_string()
    .ok_or_else(|| "读取响应失败".to_string())?;
    let json = serde_json::from_str::<serde_json::Value>(&text).ok();
    if !resp.ok() {
        let message = json
            .as_ref()
            .and_then(|v| {
                v.get("message")
                    .and_then(|x| x.as_str())
                    .or_else(|| v.get("error").and_then(|x| x.as_str()))
                    .or_else(|| {
                        v.get("data")
                            .and_then(|d| d.get("message"))
                            .and_then(|x| x.as_str())
                    })
            })
            .map(str::to_string)
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(message);
    }
    let json = json.ok_or_else(|| "响应不是合法 JSON".to_string())?;
    let made = json.get("data").filter(|v| v.is_object()).unwrap_or(&json);
    let info = made.get("info").filter(|v| v.is_object()).unwrap_or(made);
    let made_id = info
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    let made_title = info
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .map(str::to_string);
    Ok((made_id, made_title))
}

/// 分叉成功后留在原页刷新：会话页重绘当前会话与左栏，列表页原位刷新左栏。
fn refresh_after_fork(win: &Window, doc: &Document, message: &str) {
    if doc.get_element_by_id("chat-shell").is_some() {
        PENDING_TOAST.with(|t| *t.borrow_mut() = Some((message.to_string(), "ok".to_string())));
        refresh_page(win, doc);
        return;
    }
    show_toast(win, doc, message, "ok");
    if let Some(form) = doc
        .query_selector(".topbar-form")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
    {
        refresh_list_in_place(win, doc, &form, false);
    } else {
        let _ = win.location().reload();
    }
}

/// 分叉：与 JS 版 `forkSession(sid, before, open)` 对齐。
/// 行菜单只刷新列表/左栏并提示；`/fork` 弹层成功后才打开新会话。
fn fork_session(win: &Window, doc: &Document, id: &str, before: &str, open: bool) {
    if id.is_empty() {
        return;
    }
    let win = win.clone();
    let doc = doc.clone();
    let id = id.to_string();
    let before = before.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        show_busy_toast(&doc, "正在分叉…");
        match fork_request(&win, &id, &before).await {
            Err(reason) => show_toast(&win, &doc, &format!("分叉失败：{reason}"), "bad"),
            Ok((new_id, title)) if open => {
                if let Some(new_id) = new_id {
                    let message = match title {
                        Some(title) => format!("已分叉会话：{title}"),
                        None => "已分叉会话".to_string(),
                    };
                    let href = merge_layout(
                        &win,
                        &format!("/s/{new_id}?ok={}", encode_component(&message)),
                    );
                    navigate_to(&win, &doc, &href);
                } else {
                    refresh_after_fork(&win, &doc, "已分叉会话，列表已刷新");
                }
            }
            Ok(_) => refresh_after_fork(&win, &doc, "已从末尾分叉会话"),
        }
    });
}

fn copy_transcript(win: &Window, doc: &Document, id: &str) {
    let win = win.clone();
    let doc = doc.clone();
    let url = format!("/s/{id}/export.md?thinking=hide&tools=hide");
    wasm_bindgen_futures::spawn_local(async move {
        match fetch_get(&win, &url).await {
            Some((200, text)) => copy_text(&win, &doc, text),
            _ => show_toast(&win, &doc, "复制转录失败", "bad"),
        }
    });
}

fn row_menu_html(pinned: bool, archived: bool) -> String {
    format!(
        "<div class=\"ctxmenu-item\" data-act=\"open\">打开</div>\
         <div class=\"ctxmenu-item\" data-act=\"rename\">改名</div>\
         <div class=\"ctxmenu-item\" data-act=\"move\">移动</div>\
         <div class=\"ctxmenu-item\" data-act=\"fork\">分叉</div>\
         <div class=\"ctxmenu-item\" data-act=\"pin\">{}</div>\
         <div class=\"ctxmenu-item\" data-act=\"copyid\">复制会话 ID</div>\
         <div class=\"ctxmenu-item\" data-act=\"transcript\">复制转录</div>\
         <div class=\"ctxmenu-item\" data-act=\"archive\">{}</div>\
         <div class=\"ctxmenu-item danger\" data-act=\"del\">删除</div>",
        if pinned { "取消置顶" } else { "置顶" },
        if archived { "取消归档" } else { "归档" },
    )
}

fn open_row_menu(
    menu: &HtmlElement,
    target: &Rc<RefCell<Option<Element>>>,
    tr: &Element,
    x: f64,
    y: f64,
) {
    let pinned = tr.get_attribute("data-pinned").as_deref() == Some("1");
    let archived = tr.get_attribute("data-archived").as_deref() == Some("1");
    let _ = menu.set_inner_html(&row_menu_html(pinned, archived));
    *target.borrow_mut() = Some(tr.clone());
    let _ = menu.remove_attribute("hidden");
    place_menu(menu, x, y);
}

/// 会话行右键菜单：打开 / 改名 / 移动 / 分叉 / 置顶 / 复制 ID / 复制转录 /
/// 归档 / 删除。列表页与会话页左栏共用；手机没有右键，行尾「⋯」用同一菜单。
fn setup_row_menu(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(body) = doc.body() else {
        return Ok(());
    };
    let Some(menu) = menu_element(doc, "rowMenu") else {
        return Ok(());
    };
    let target: Rc<RefCell<Option<Element>>> = Rc::new(RefCell::new(None));
    // 手机长按也会触发 contextmenu；记下最近一次指针类型，触摸时不接管。
    let touch = Rc::new(Cell::new(false));
    {
        let touch = touch.clone();
        let down = Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            touch.set(ev.pointer_type() == "touch");
        });
        bind_listener(&body, "pointerdown", down)?;
    }

    let ctx = {
        let doc = doc.clone();
        let menu = menu.clone();
        let target = target.clone();
        let touch = touch.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            if touch.get() {
                return;
            }
            let Some(el) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if el.closest("#tabStrip").ok().flatten().is_some() {
                return;
            }
            if el
                .closest("#tabMenu, #rowMenu")
                .ok()
                .flatten()
                .is_some()
            {
                return;
            }
            let Some(tr) = el.closest("tr[data-id]").ok().flatten() else {
                *target.borrow_mut() = None;
                hide_menu(&menu);
                return;
            };
            let id = tr.get_attribute("data-id").unwrap_or_default();
            if id.is_empty() {
                return;
            }
            ev.prevent_default();
            ev.stop_propagation();
            hide_menu_by_id(&doc, "tabMenu");
            open_row_menu(
                &menu,
                &target,
                &tr,
                ev.client_x() as f64,
                ev.client_y() as f64,
            );
        })
    };
    bind_listener(&body, "contextmenu", ctx)?;

    // 行尾「⋯」：触屏没有右键，点按钮在按钮下沿展开同一份菜单。
    let ops = {
        let doc = doc.clone();
        let menu = menu.clone();
        let target = target.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(btn) = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest(".rowops").ok().flatten())
            else {
                return;
            };
            ev.prevent_default();
            ev.stop_propagation();
            let Some(tr) = btn.closest("tr[data-id]").ok().flatten() else {
                return;
            };
            let id = tr.get_attribute("data-id").unwrap_or_default();
            if id.is_empty() {
                return;
            }
            hide_menu_by_id(&doc, "tabMenu");
            let rect = btn.get_bounding_client_rect();
            open_row_menu(&menu, &target, &tr, rect.left(), rect.bottom() + 2.0);
        })
    };
    bind_listener(&body, "click", ops)?;

    let click = {
        let win = win.clone();
        let doc = doc.clone();
        let menu = menu.clone();
        let target = target.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(item) = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest(".ctxmenu-item").ok().flatten())
            else {
                return;
            };
            let act = item.get_attribute("data-act").unwrap_or_default();
            let row = target.borrow_mut().take();
            hide_menu(&menu);
            let Some(row) = row else { return };
            let id = row.get_attribute("data-id").unwrap_or_default();
            if id.is_empty() {
                return;
            }
            let on_list = doc.get_element_by_id("chat-shell").is_none();
            let back: Vec<(&'static str, String)> = if on_list {
                vec![("back", "list".to_string())]
            } else {
                Vec::new()
            };
            match act.as_str() {
                "open" => {
                    let href = merge_layout(&win, &format!("/s/{id}"));
                    navigate_to(&win, &doc, &href);
                }
                "rename" => {
                    let title = row.get_attribute("data-title").unwrap_or_default();
                    let Some(value) = win
                        .prompt_with_message_and_default("新的标题", &title)
                        .ok()
                        .flatten()
                    else {
                        return;
                    };
                    let value = value.trim().to_string();
                    if value.is_empty() {
                        return;
                    }
                    run_action(&win, &doc, &id, "rename", vec![("title", value)], false);
                }
                "move" => {
                    let dir = row.get_attribute("data-dir").unwrap_or_default();
                    let Some(value) = win
                        .prompt_with_message_and_default("移动到目录(绝对路径)", &dir)
                        .ok()
                        .flatten()
                    else {
                        return;
                    };
                    let value = value.trim().to_string();
                    if !value.starts_with('/') {
                        show_toast(&win, &doc, "目标目录必须是绝对路径", "bad");
                        return;
                    }
                    run_action(&win, &doc, &id, "move", vec![("directory", value)], false);
                }
                "fork" => fork_session(&win, &doc, &id, "", false),
                "pin" => run_action(&win, &doc, &id, "pin", back, false),
                "archive" => {
                    let archived = row.get_attribute("data-archived").as_deref() == Some("1");
                    if !archived
                        && !win
                            .confirm_with_message(
                                "归档后该会话默认从列表隐藏(仅本面板记录,OpenCode 本身不感知)。继续?",
                            )
                            .unwrap_or(false)
                    {
                        return;
                    }
                    let action = if archived { "unarchive" } else { "archive" };
                    run_action(&win, &doc, &id, action, back, false);
                }
                "copyid" => copy_text(&win, &doc, id),
                "transcript" => copy_transcript(&win, &doc, &id),
                "del" => {
                    let title = row.get_attribute("data-title").unwrap_or_default();
                    if open_delete_dialog(&doc, &id, &title) {
                        return;
                    }
                    let suffix = if on_list { "?back=list" } else { "" };
                    let _ = win.location().set_href(&format!("/s/{id}/delete{suffix}"));
                }
                _ => {}
            }
        })
    };
    bind_listener(&menu, "click", click)?;

    let dismiss = {
        let menu = menu.clone();
        let target = target.clone();
        Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
            if !menu_visible(&menu) {
                return;
            }
            let inside = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest("#rowMenu").ok().flatten())
                .is_some();
            if !inside {
                *target.borrow_mut() = None;
                hide_menu(&menu);
            }
        })
    };
    bind_listener(&body, "pointerdown", dismiss)?;

    let key = {
        let menu = menu.clone();
        let target = target.clone();
        Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
            if ev.key() == "Escape" && menu_visible(&menu) {
                *target.borrow_mut() = None;
                hide_menu(&menu);
                ev.prevent_default();
                ev.stop_propagation();
            }
        })
    };
    bind_listener(&body, "keydown", key)?;
    Ok(())
}

fn setup_tabs(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    let Some(nav) = doc.get_element_by_id("sessionTabs") else {
        return Ok(());
    };
    let Some(strip) = doc.get_element_by_id("tabStrip") else {
        return Ok(());
    };
    let active = session.to_string();
    let title = doc
        .get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-title"))
        .unwrap_or_default();
    let stored = local_get(win, "ocs.tabs")
        .map(|text| parse_tabs(&text))
        .unwrap_or_default();
    let tabs = Rc::new(RefCell::new(if stored.is_empty() {
        cookie_tabs(doc)
    } else {
        stored
    }));
    {
        let mut list = tabs.borrow_mut();
        touch_tab(&mut list, &active, &title);
        save_tabs(win, doc, &list);
    }
    // 标签栏从隐藏变为可见会占掉 36px，消息区随之变矮。跟随中补一次贴底；
    // 用户正在看旧消息时按锚点还原，不能让这一下把画面顶走。
    let messages_box = doc.get_element_by_id("messages");
    let was_following = following();
    let anchor = messages_box
        .as_ref()
        .filter(|_| !was_following)
        .map(scroll_anchor);
    render_tabs(win, &nav, &strip, &tabs.borrow(), &active);
    // 同文档切换拿到 404 时，由 `go()` 通过这里摘标签：内存列表、存储与标签栏一起改。
    {
        let win = win.clone();
        let doc = doc.clone();
        let nav = nav.clone();
        let strip = strip.clone();
        let tabs = tabs.clone();
        let active = active.clone();
        TAB_EVICT.with(|slot| {
            *slot.borrow_mut() = Some(Rc::new(move |id: &str| {
                let mut list = tabs.borrow_mut();
                let before = list.len();
                list.retain(|tab| tab.id != id);
                if list.len() == before {
                    return false;
                }
                save_tabs(&win, &doc, &list);
                render_tabs(&win, &nav, &strip, &list, &active);
                true
            }));
        });
    }
    if let Some(el) = messages_box {
        if was_following {
            pin_bottom(&el);
        } else if let Some(anchor) = anchor {
            apply_scroll_anchor(doc, &el, &anchor);
            update_jump(doc.query_selector(".jump").ok().flatten().as_ref());
        }
    }

    let suppress = Rc::new(Cell::new(0.0));

    let click = {
        let win = win.clone();
        let doc = doc.clone();
        let nav = nav.clone();
        let strip = strip.clone();
        let tabs = tabs.clone();
        let active = active.clone();
        let suppress = suppress.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            if js_sys::Date::now() < suppress.get() {
                ev.prevent_default();
                return;
            }
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if let Some(close) = target.closest(".tabx").ok().flatten() {
                ev.prevent_default();
                let Some(tab_el) = close.closest(".tab").ok().flatten() else {
                    return;
                };
                let id = tab_el.get_attribute("data-id").unwrap_or_default();
                close_tab_now(&win, &doc, &nav, &strip, &tabs, &active, &id);
                return;
            }
            if let Some(tab_el) = target.closest(".tab").ok().flatten() {
                let Some(id) = tab_el.get_attribute("data-id") else {
                    return;
                };
                if id == active {
                    ev.prevent_default();
                    return;
                }
                // 带修饰键/非左键：交给浏览器按默认处理（新标签页打开等）。
                if ev.button() != 0
                    || ev.meta_key()
                    || ev.ctrl_key()
                    || ev.shift_key()
                    || ev.alt_key()
                {
                    return;
                }
                ev.prevent_default();
                // 只把目标标签标成当前并压暗等待新内容；旧会话的内容继续显示，
                // 直到新页面解析完整体换掉——先清空/遮挡才是「切标签后内容没了」。
                let _ = tab_el.class_list().add_1("pending");
                mark_active(&strip, &id);
                let href = merge_layout(&win, &format!("/s/{id}"));
                // 列表页没有挂 popstate，点标签仍整页跳，避免前进/后退只剩 URL 变化。
                navigate_to(&win, &doc, &href);
            }
        })
    };
    bind_listener(&strip, "click", click)?;

    // 鼠标移到标签上（或键盘聚焦）就先取目标页。点击时 go() 命中这份正文，
    // 省掉一次请求 + 服务端渲染；没命中也不影响原流程。
    let prefetch = {
        let win = win.clone();
        let active = active.clone();
        Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if target.closest(".tabx").ok().flatten().is_some() {
                return;
            }
            let Some(tab_el) = target.closest(".tab").ok().flatten() else {
                return;
            };
            let Some(id) = tab_el.get_attribute("data-id") else {
                return;
            };
            if id == active {
                return;
            }
            let href = merge_layout(&win, &format!("/s/{id}"));
            prefetch_page(&win, href);
        })
    };
    bind_listeners(&strip, &["pointerover", "pointerdown", "focusin"], prefetch)?;

    let drag: Rc<RefCell<Option<TabDrag>>> = Rc::new(RefCell::new(None));

    let down = {
        let win = win.clone();
        let strip = strip.clone();
        let drag = drag.clone();
        let suppress = suppress.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            if !ev.is_primary() || ev.button() != 0 {
                return;
            }
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if target.closest(".tabx").ok().flatten().is_some() {
                return;
            }
            let Some(tab_el) = target.closest(".tab").ok().flatten() else {
                return;
            };
            let Some(id) = tab_el.get_attribute("data-id") else {
                return;
            };
            suppress.set(0.0);
            let touch = ev.pointer_type() == "touch";
            if let Some(old) = drag.borrow_mut().take() {
                if old.timer != 0 {
                    win.clear_timeout_with_handle(old.timer);
                }
            }
            *drag.borrow_mut() = Some(TabDrag {
                id,
                el: tab_el,
                ptr: ev.pointer_id(),
                touch,
                start_x: ev.client_x() as f64,
                start_y: ev.client_y() as f64,
                x: ev.client_x() as f64,
                y: ev.client_y() as f64,
                active: false,
                moved: false,
                timer: 0,
            });
            if touch {
                let timer_drag = drag.clone();
                let timer_strip = strip.clone();
                let cb = Closure::<dyn FnMut()>::once_into_js(move || {
                    if let Some(state) = timer_drag.borrow_mut().as_mut() {
                        if !state.active {
                            state.active = true;
                            let _ = state.el.class_list().add_1("dragging");
                            let _ = timer_strip.class_list().add_1("tab-dragging");
                            let index = drop_index(&timer_strip, state.x);
                            paint_drop(&timer_strip, index);
                        }
                    }
                });
                if let Ok(handle) = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                    cb.unchecked_ref(),
                    300,
                ) {
                    if let Some(state) = drag.borrow_mut().as_mut() {
                        state.timer = handle;
                    }
                }
            }
        })
    };

    let moved = {
        let win = win.clone();
        let strip = strip.clone();
        let drag = drag.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            let Some(snapshot) = drag
                .borrow()
                .as_ref()
                .map(|d| (d.ptr, d.active, d.touch, d.start_x, d.start_y, d.timer))
            else {
                return;
            };
            let (ptr, active, touch, start_x, start_y, timer) = snapshot;
            if ev.pointer_id() != ptr {
                return;
            }
            let x = ev.client_x() as f64;
            let y = ev.client_y() as f64;
            if !active {
                let dx = (x - start_x).abs();
                let dy = (y - start_y).abs();
                if touch {
                    if dx > 8.0 || dy > 8.0 {
                        if timer != 0 {
                            win.clear_timeout_with_handle(timer);
                        }
                        *drag.borrow_mut() = None;
                    }
                    return;
                }
                if dx <= 4.0 && dy <= 4.0 {
                    return;
                }
                if let Some(state) = drag.borrow_mut().as_mut() {
                    if state.timer != 0 {
                        win.clear_timeout_with_handle(state.timer);
                        state.timer = 0;
                    }
                    state.active = true;
                    state.moved = true;
                    state.x = x;
                    state.y = y;
                    let _ = state.el.class_list().add_1("dragging");
                    let _ = strip.class_list().add_1("tab-dragging");
                    let _ = strip.set_pointer_capture(ptr);
                    let index = drop_index(&strip, x);
                    paint_drop(&strip, index);
                }
                return;
            }
            if ev.cancelable() {
                ev.prevent_default();
            }
            let index = {
                let mut holder = drag.borrow_mut();
                let Some(state) = holder.as_mut() else { return };
                state.x = x;
                state.y = y;
                state.moved = true;
                drop_index(&strip, x)
            };
            paint_drop(&strip, index);
        })
    };

    let up = {
        let win = win.clone();
        let doc = doc.clone();
        let strip = strip.clone();
        let tabs = tabs.clone();
        let drag = drag.clone();
        let nav = nav.clone();
        let active = active.clone();
        let suppress = suppress.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            let Some(state) = drag.borrow_mut().take() else {
                return;
            };
            if ev.pointer_id() != state.ptr {
                *drag.borrow_mut() = Some(state);
                return;
            }
            if state.timer != 0 {
                win.clear_timeout_with_handle(state.timer);
            }
            let _ = strip.release_pointer_capture(state.ptr);
            let _ = state.el.class_list().remove_1("dragging");
            let _ = strip.class_list().remove_1("tab-dragging");
            clear_drop(&strip);
            if !state.active || !state.moved {
                return;
            }
            suppress.set(js_sys::Date::now() + 800.0);
            let index = drop_index(&strip, state.x);
            let changed = {
                let mut list = tabs.borrow_mut();
                let changed = move_tab(&mut list, &state.id, index);
                if changed {
                    save_tabs(&win, &doc, &list);
                }
                changed
            };
            if changed {
                render_tabs(&win, &nav, &strip, &tabs.borrow(), &active);
            }
        })
    };

    bind_listener(&strip, "pointerdown", down)?;
    bind_listener(&strip, "pointermove", moved)?;
    bind_listeners(&strip, &["pointerup", "pointercancel"], up)?;

    // 标签主体是 <a>，浏览器默认会把按住拖动当成「拖链接」，抢走 pointer 事件。
    // 明确取消原生拖拽，排序仍由下面的 pointer 逻辑接管。
    let dragstart = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return;
        };
        if target.closest(".tab").ok().flatten().is_some() {
            ev.prevent_default();
        }
    });
    bind_listener(&strip, "dragstart", dragstart)?;

    // 标签右键菜单：关闭此标签 / 关闭其他标签。触摸长按仍是拖拽，进拖拽后不弹。
    let Some(body) = doc.body() else {
        return Ok(());
    };
    if let Some(menu) = menu_element(doc, "tabMenu") {
        let menu_target: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

        let ctx = {
            let doc = doc.clone();
            let menu = menu.clone();
            let menu_target = menu_target.clone();
            let drag = drag.clone();
            let tabs = tabs.clone();
            Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
                let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                    return;
                };
                let Some(tab_el) = target.closest(".tab").ok().flatten() else {
                    return;
                };
                if drag.borrow().as_ref().map(|state| state.active).unwrap_or(false) {
                    return;
                }
                let Some(id) = tab_el.get_attribute("data-id") else {
                    return;
                };
                ev.prevent_default();
                ev.stop_propagation();
                hide_menu_by_id(&doc, "rowMenu");
                let many = tabs.borrow().len() > 1;
                let disabled = if many { "" } else { " disabled" };
                let aria = if many { "" } else { " aria-disabled=\"true\"" };
                let html = format!(
                    "<div class=\"ctxmenu-item\" data-act=\"close\">关闭此标签</div>\
                     <div class=\"ctxmenu-item{}\" data-act=\"close-others\"{}>关闭其他标签</div>",
                    disabled, aria
                );
                let _ = menu.set_inner_html(&html);
                *menu_target.borrow_mut() = Some(id);
                let _ = menu.remove_attribute("hidden");
                place_menu(&menu, ev.client_x() as f64, ev.client_y() as f64);
            })
        };
        bind_listener(&nav, "contextmenu", ctx)?;

        let menu_click = {
            let win = win.clone();
            let doc = doc.clone();
            let nav = nav.clone();
            let strip = strip.clone();
            let tabs = tabs.clone();
            let active = active.clone();
            let menu = menu.clone();
            let menu_target = menu_target.clone();
            Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
                let Some(item) = ev
                    .target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .and_then(|el| el.closest(".ctxmenu-item").ok().flatten())
                else {
                    return;
                };
                let act = item.get_attribute("data-act").unwrap_or_default();
                let disabled = item.class_list().contains("disabled");
                let id = menu_target.borrow_mut().take();
                hide_menu(&menu);
                if disabled {
                    return;
                }
                let Some(id) = id else { return };
                match act.as_str() {
                    "close" => close_tab_now(&win, &doc, &nav, &strip, &tabs, &active, &id),
                    "close-others" => {
                        close_other_tabs_now(&win, &doc, &nav, &strip, &tabs, &active, &id)
                    }
                    _ => {}
                }
            })
        };
        bind_listener(&menu, "click", menu_click)?;

        let dismiss = {
            let menu = menu.clone();
            let menu_target = menu_target.clone();
            Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
                if !menu_visible(&menu) {
                    return;
                }
                let inside = ev
                    .target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .and_then(|el| el.closest("#tabMenu").ok().flatten())
                    .is_some();
                if !inside {
                    *menu_target.borrow_mut() = None;
                    hide_menu(&menu);
                }
            })
        };
        bind_listener(&body, "pointerdown", dismiss)?;

        let dismiss_ctx = {
            let menu = menu.clone();
            let menu_target = menu_target.clone();
            Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
                if !menu_visible(&menu) {
                    return;
                }
                let inside = ev
                    .target()
                    .and_then(|t| t.dyn_into::<Element>().ok())
                    .and_then(|el| el.closest("#tabMenu").ok().flatten())
                    .is_some();
                if !inside {
                    *menu_target.borrow_mut() = None;
                    hide_menu(&menu);
                }
            })
        };
        bind_listener_capture(&body, "contextmenu", dismiss_ctx)?;

        let key = {
            let menu = menu.clone();
            let menu_target = menu_target.clone();
            Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
                if ev.key() == "Escape" && menu_visible(&menu) {
                    *menu_target.borrow_mut() = None;
                    hide_menu(&menu);
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            })
        };
        bind_listener(&body, "keydown", key)?;
    }
    Ok(())
}

/// 把当前标签滚进横向标签栏的视野。用 strip 自己的 scrollLeft 而不是
/// `scrollIntoView`：后者会连带滚动外层页面，并在每次换会话时强制整页重排
/// （实测约 37ms）；这里只动标签栏，和 JS 版 revealActiveTab 一致。
fn reveal_active_tab(strip: &Element) {
    let Some(el) = strip.query_selector(".tab.active").ok().flatten() else {
        return;
    };
    let er = el.get_bounding_client_rect();
    let sr = strip.get_bounding_client_rect();
    if er.width() == 0.0 || sr.width() == 0.0 {
        return;
    }
    let left = strip.scroll_left();
    if er.left() < sr.left() {
        strip.set_scroll_left(left - (sr.left() - er.left()).round() as i32);
    } else if er.right() > sr.right() {
        strip.set_scroll_left(left + (er.right() - sr.right()).round() as i32);
    }
}

fn render_tabs(win: &Window, nav: &Element, strip: &Element, tabs: &[logic::Tab], active: &str) {
    if tabs.is_empty() {
        let _ = nav.set_attribute("hidden", "");
        let _ = strip.set_inner_html("");
        return;
    }
    let _ = nav.remove_attribute("hidden");
    let suffix = list_search_suffix(win);
    let mut html = String::new();
    for tab in tabs {
        let title = if tab.title.is_empty() {
            &tab.id
        } else {
            &tab.title
        };
        let on = tab.id == active;
        html.push_str(&format!(
            "<div class=\"tab{}\" data-id=\"{}\"><a class=\"tabmain\" draggable=\"false\" href=\"/s/{}{}\" title=\"{}\"{}><span class=\"tabtitle\">{}</span></a><button type=\"button\" class=\"tabx\" title=\"关闭标签页\" aria-label=\"关闭标签页\">×</button></div>",
            if on { " active" } else { "" },
            escape_html(&tab.id),
            escape_html(&tab.id),
            suffix,
            escape_html(title),
            if on { " aria-current=\"page\"" } else { "" },
            escape_html(title),
        ));
    }
    let _ = strip.set_inner_html(&html);
    reveal_active_tab(strip);
}

/// 从当前地址取出列表筛选，拼成 `?q=...`；其余参数不带。
fn list_search_suffix(win: &Window) -> String {
    let Ok(href) = win.location().href() else {
        return String::new();
    };
    let Ok(url) = web_sys::Url::new(&href) else {
        return String::new();
    };
    let from = url.search_params();
    let mut out = web_sys::UrlSearchParams::new().ok();
    let Some(params) = out.as_mut() else {
        return String::new();
    };
    for key in ["q", "dir", "project", "order", "archived", "filters"] {
        if let Some(value) = from.get(key) {
            params.set(key, &value);
        }
    }
    let text = params.to_string().as_string().unwrap_or_default();
    if text.is_empty() {
        String::new()
    } else {
        format!("?{text}")
    }
}

fn drop_index(strip: &Element, client_x: f64) -> usize {
    let Ok(nodes) = strip.query_selector_all(".tab") else {
        return 0;
    };
    let len = nodes.length();
    for i in 0..len {
        let Some(el) = nodes.get(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let rect = el.get_bounding_client_rect();
        if client_x < rect.left() + rect.width() / 2.0 {
            return i as usize;
        }
    }
    len as usize
}

fn paint_drop(strip: &Element, index: usize) {
    clear_drop(strip);
    let Ok(nodes) = strip.query_selector_all(".tab") else {
        return;
    };
    let len = nodes.length();
    if len == 0 {
        return;
    }
    let target = if index >= len as usize {
        nodes
            .get(len - 1)
            .and_then(|n| n.dyn_into::<Element>().ok())
    } else {
        nodes
            .get(index as u32)
            .and_then(|n| n.dyn_into::<Element>().ok())
    };
    if let Some(el) = target {
        let class = if index >= len as usize {
            "drop-after"
        } else {
            "drop-before"
        };
        let _ = el.class_list().add_1(class);
    }
}

fn clear_drop(strip: &Element) {
    let Ok(nodes) = strip.query_selector_all(".tab") else {
        return;
    };
    for i in 0..nodes.length() {
        if let Some(el) = nodes.get(i).and_then(|n| n.dyn_into::<Element>().ok()) {
            let _ = el.class_list().remove_1("drop-before");
            let _ = el.class_list().remove_1("drop-after");
        }
    }
}

/* ----------------------------- 输入区收起 ----------------------------- */

fn setup_composer_toggle(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(comp) = doc.get_element_by_id("composer") else {
        return Ok(());
    };
    let Some(btn) = doc.get_element_by_id("btnComposer") else {
        return Ok(());
    };
    let _ = btn.remove_attribute("hidden");
    // 收起状态桌面 / 手机各记一份（旧版 ocs.composerHidden / ocs.composerHiddenNarrow），
    // 手机上收起不影响桌面。没记过时：桌面默认展开，手机默认收起成一条细边。
    let narrow = is_narrow(win);
    let key = composer_key(narrow);
    let hidden = match url_param(win, "composer").as_deref() {
        Some("1") | Some("true") => false,
        Some("0") | Some("false") => true,
        _ => match local_get(win, &key).as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => narrow,
        },
    };
    paint_composer(&comp, &btn, hidden);

    let click = {
        let win = win.clone();
        let comp = comp.clone();
        let btn = btn.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            let hidden = !comp.class_list().contains("collapsed");
            local_set(&win, &composer_key(is_narrow(&win)), if hidden { "1" } else { "0" });
            paint_composer(&comp, &btn, hidden);
            url_set(&win, "composer", Some(if hidden { "0" } else { "1" }), false);
            if !hidden {
                if let Some(input) = win
                    .document()
                    .and_then(|d| d.get_element_by_id("input"))
                    .and_then(|el| el.dyn_into::<HtmlElement>().ok())
                {
                    let _ = input.focus();
                }
            }
        })
    };
    bind_listener(&btn, "click", click)?;

    let body = {
        let win = win.clone();
        let comp = comp.clone();
        let btn = btn.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            if !comp.class_list().contains("collapsed") {
                return;
            }
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if target.closest("#btnComposer").ok().flatten().is_some()
                || target.closest("form.interrupt").ok().flatten().is_some()
            {
                return;
            }
            local_set(&win, &composer_key(is_narrow(&win)), "0");
            paint_composer(&comp, &btn, false);
            url_set(&win, "composer", Some("1"), false);
            if let Some(input) = win
                .document()
                .and_then(|d| d.get_element_by_id("input"))
                .and_then(|el| el.dyn_into::<HtmlElement>().ok())
            {
                let _ = input.focus();
            }
        })
    };
    bind_listener(&comp, "click", body)?;

    // 跨断点（转屏 / 拉窗口）时换档：重读该档的存储并重画，
    // 与旧版 syncNarrowClass() 里 paintComposer() 同步。
    for query in ["(max-width: 860px)", "(max-height: 560px) and (pointer: coarse)"] {
        if let Ok(Some(mq)) = win.match_media(query) {
            let win = win.clone();
            let comp = comp.clone();
            let btn = btn.clone();
            let gen = epoch();
            let change = Closure::<dyn FnMut()>::new(move || {
                // 换会话后这块输入区已经不在文档里，别再去动它。
                if epoch() != gen {
                    return;
                }
                let key = composer_key(is_narrow(&win));
                let hidden = match url_param(&win, "composer").as_deref() {
                    Some("1") | Some("true") => false,
                    Some("0") | Some("false") => true,
                    _ => match local_get(&win, &key).as_deref() {
                        Some("1") => true,
                        Some("0") => false,
                        _ => is_narrow(&win),
                    },
                };
                paint_composer(&comp, &btn, hidden);
            });
            let _ = bind_listener(&mq, "change", change);
        }
    }
    Ok(())
}

/// 与旧版的窄屏判定源一致：宽度 ≤860px，或高度 ≤560px 的触控设备
/// （覆盖手机横屏：宽度 894px 不满足宽度断点，但 393px 高度满足）。
fn is_narrow(win: &Window) -> bool {
    let matches = |query: &str| {
        win.match_media(query)
            .ok()
            .flatten()
            .map(|mq| mq.matches())
            .unwrap_or(false)
    };
    matches("(max-width: 860px)")
        || matches("(max-height: 560px) and (pointer: coarse)")
}

/// 收起状态按档记两份，桌面与手机互不串（旧版 ocs.composerHidden /
/// ocs.composerHiddenNarrow 同一策略）。
fn composer_key(narrow: bool) -> &'static str {
    if narrow {
        "ocs.composerHiddenNarrow"
    } else {
        "ocs.composerHidden"
    }
}

fn paint_composer(comp: &Element, btn: &Element, hidden: bool) {
    if hidden {
        let _ = comp.class_list().add_1("collapsed");
    } else {
        let _ = comp.class_list().remove_1("collapsed");
    }
    let _ = btn.set_attribute("aria-expanded", if hidden { "false" } else { "true" });
    let _ = btn.set_attribute(
        "aria-label",
        if hidden {
            "展开输入区"
        } else {
            "收起输入区"
        },
    );
    let _ = btn.set_attribute(
        "title",
        if hidden {
            "展开输入区（智能体 / 模型 / 附件 / 输入框）"
        } else {
            "收起输入区（只留一条细边）"
        },
    );
    btn.set_text_content(Some(if hidden { "▴ 输入" } else { "▾ 收起" }));
}

fn setup_side(win: &Window, doc: &Document, shell: &Element) -> Result<(), JsValue> {
    let Some(resizer) = doc.get_element_by_id("resizer-mid") else {
        return Ok(());
    };
    let handle = doc.get_element_by_id("btnList");

    // 恢复上次拖出来的宽度。
    if let Some(width) = local_get(win, "ocs.listW").and_then(|v| v.parse::<f64>().ok()) {
        set_side_width(shell, width);
    }
    // 同文档换会话后：左侧列表从原来的滚动位置接着显示，别跳回顶部。
    let top = SIDE_TOP.with(|v| v.replace(0.0));
    if top > 0.0 {
        if let Ok(Some(list)) = doc.query_selector("#listpane .side-scroll") {
            list.set_scroll_top(top.round() as i32);
        }
    }
    // URL 参数优先；没有参数时看同一标签页的 sessionStorage，再看服务端 cookie。
    if let Some(open) = url_param(win, "side").map(|v| v == "1" || v == "true") {
        let _ = shell
            .class_list()
            .toggle_with_force("side-open", open);
        set_side_cookie(doc, open);
        paint_handle(handle.as_ref(), open);
        if open {
            session_remove(win, "ocs.listHiddenTab");
        } else {
            session_set(win, "ocs.listHiddenTab", "1");
        }
    } else if session_get(win, "ocs.listHiddenTab").as_deref() == Some("1") {
        let _ = shell.class_list().remove_1("side-open");
        set_side_cookie(doc, false);
        paint_handle(handle.as_ref(), false);
    }

    // 点手柄：展开 / 收起，不跳转；没有脚本时仍按 href 走服务端。
    if let Some(handle) = handle.clone() {
        let shell = shell.clone();
        let doc = doc.clone();
        let win = win.clone();
        let handle_for_paint = handle.clone();
        let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            let open = !shell.class_list().contains("side-open");
            let _ = if open {
                shell.class_list().add_1("side-open")
            } else {
                shell.class_list().remove_1("side-open")
            };
            if open {
                session_remove(&win, "ocs.listHiddenTab");
            } else {
                session_set(&win, "ocs.listHiddenTab", "1");
            }
            set_side_cookie(&doc, open);
            paint_handle(Some(&handle_for_paint), open);
            url_set(&win, "side", Some(if open { "1" } else { "0" }), false);
        });
        bind_listener(&handle, "click", cb)?;
    }

    let dragging = Rc::new(Cell::new(false));
    let last_width = Rc::new(Cell::new(0.0));

    let down = {
        let shell = shell.clone();
        let doc = doc.clone();
        let win = win.clone();
        let resizer = resizer.clone();
        let dragging = dragging.clone();
        let last_width = last_width.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            if event_targets_handle(&ev) {
                return;
            }
            ev.prevent_default();
            dragging.set(true);
            let _ = resizer.set_pointer_capture(ev.pointer_id());
            if let Some(body) = doc.body() {
                let _ = body.class_list().add_1("resizing");
            }
            // 收起状态直接从分栏条往外拖：顺手展开并记住。
            if !shell.class_list().contains("side-open") {
                let _ = shell.class_list().add_1("side-open");
                session_remove(&win, "ocs.listHiddenTab");
                set_side_cookie(&doc, true);
                paint_handle(doc.get_element_by_id("btnList").as_ref(), true);
                url_set(&win, "side", Some("1"), false);
            }
            let width = width_at(&shell, ev.client_x() as f64);
            last_width.set(width);
            set_side_width(&shell, width);
        })
    };

    let moved = {
        let shell = shell.clone();
        let dragging = dragging.clone();
        let last_width = last_width.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            if !dragging.get() {
                return;
            }
            let width = width_at(&shell, ev.client_x() as f64);
            last_width.set(width);
            set_side_width(&shell, width);
        })
    };

    let up = {
        let doc = doc.clone();
        let win = win.clone();
        let dragging = dragging.clone();
        let last_width = last_width.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |_ev: PointerEvent| {
            if !dragging.replace(false) {
                return;
            }
            if let Some(body) = doc.body() {
                let _ = body.class_list().remove_1("resizing");
            }
            let width = last_width.get();
            if width >= logic::MIN_SIDE {
                local_set(&win, "ocs.listW", &format!("{}", width.round() as i64));
            }
        })
    };

    let reset = {
        let shell = shell.clone();
        let win = win.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            if event_targets_handle(&ev) {
                return;
            }
            if let Some(shell) = shell.dyn_ref::<HtmlElement>() {
                let _ = shell.style().remove_property("--side-w");
            }
            local_remove(&win, "ocs.listW");
        })
    };

    bind_listener(&resizer, "pointerdown", down)?;
    bind_listener(&resizer, "pointermove", moved)?;
    bind_listeners(&resizer, &["pointerup", "pointercancel"], up)?;
    bind_listener(&resizer, "dblclick", reset)?;

    // 点左栏的会话行：与标签同一套同文档切换，旧内容留到新页解析完。
    if let Some(pane) = doc.get_element_by_id("listpane") {
        let win = win.clone();
        let doc = doc.clone();
        let session = shell
            .get_attribute("data-session-id")
            .unwrap_or_default();
        let gen = epoch();
        let click = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            if epoch() != gen {
                return;
            }
            // 带修饰键 / 非左键交给浏览器按默认处理（新标签页打开等）。
            if ev.button() != 0
                || ev.meta_key()
                || ev.ctrl_key()
                || ev.shift_key()
                || ev.alt_key()
            {
                return;
            }
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let Some(link) = target.closest("a.row-link").ok().flatten() else {
                return;
            };
            let href = link.get_attribute("href").unwrap_or_default();
            if !href.starts_with("/s/") {
                return;
            }
            ev.prevent_default();
            // 点的就是当前会话：什么都不用换。
            let same = web_sys::Url::new_with_base(
                &href,
                &win.location().href().unwrap_or_default(),
            )
            .ok()
            .map(|u| u.pathname() == format!("/s/{session}"))
            .unwrap_or(false);
            if same {
                return;
            }
            if let Ok(Some(list)) = doc.query_selector("#listpane .side-scroll") {
                SIDE_TOP.with(|v| v.set(list.scroll_top() as f64));
            }
            let href = merge_layout(&win, &href);
            go(win.clone(), doc.clone(), href, true);
        });
        bind_listener(&pane, "click", click)?;
    }
    Ok(())
}

fn event_targets_handle(ev: &web_sys::Event) -> bool {
    ev.target()
        .and_then(|t| t.dyn_into::<Element>().ok())
        .and_then(|el| el.closest(".handle").ok().flatten())
        .is_some()
}

fn width_at(shell: &Element, client_x: f64) -> f64 {
    let rect = shell.get_bounding_client_rect();
    clamp_side(client_x, rect.left(), rect.width())
}

fn set_side_width(shell: &Element, width: f64) {
    if let Some(shell) = shell.dyn_ref::<HtmlElement>() {
        let _ = shell
            .style()
            .set_property("--side-w", &format!("{}px", width.round() as i64));
    }
}

fn paint_handle(handle: Option<&Element>, open: bool) {
    let Some(handle) = handle else {
        return;
    };
    let _ = handle.set_attribute("aria-expanded", if open { "true" } else { "false" });
    let _ = handle.set_attribute(
        "aria-label",
        if open {
            "收起会话列表"
        } else {
            "展开会话列表"
        },
    );
    let _ = handle.set_attribute(
        "title",
        if open {
            "收起会话列表（拖动分栏条可改宽度）"
        } else {
            "展开会话列表（拖动分栏条可改宽度）"
        },
    );
    let _ = handle.set_attribute("href", if open { "?side=0" } else { "?side=1" });
}

/// 顶栏的智能体 / 模型 / 变体：无脚本时靠「应用」提交，有脚本时改完即提交，
/// 页脚与提示条同步更新，不整页刷新。
fn setup_controls(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let confirmed = control_snapshot(doc);
    CONTROL_QUEUE.with(|slot| {
        *slot.borrow_mut() = Some(Rc::new(RefCell::new(ControlQueue {
            busy: false,
            pending: Vec::new(),
            confirmed,
            epoch: epoch(),
            session: current_session(doc),
        })));
    });
    let agent_form = doc
        .query_selector("form.agentctl")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok());
    let agent_sel = doc
        .get_element_by_id("agentSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok());
    if let (Some(form), Some(select)) = (agent_form.clone(), agent_sel.clone()) {
        let win = win.clone();
        let doc = doc.clone();
        let target = select.clone();
        let change = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            if target.value().is_empty() {
                // 服务端不允许把智能体置空，回填最后一次确认成功的值。
                target.set_value(&control_confirmed_agent());
                show_toast(&win, &doc, "智能体不能置空，已保留当前设置", "warn");
                return;
            }
            let label = selected_text(&target);
            apply_control(
                &win,
                &doc,
                &form,
                format!("已切换到智能体 {label}"),
            );
        });
        bind_listener(&select, "change", change)?;
    }

    let model_form = doc
        .query_selector("form.modelctl")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok());
    let model_sel = doc
        .get_element_by_id("modelSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok());
    if let (Some(form), Some(select)) = (model_form.clone(), model_sel.clone()) {
        let win = win.clone();
        let doc = doc.clone();
        let target = select.clone();
        let change = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            if target.value().is_empty() {
                target.set_value(&control_confirmed_model());
                show_toast(&win, &doc, "模型不能置空，已保留当前设置", "warn");
                return;
            }
            rebuild_variants(&doc, &target);
            apply_control(&win, &doc, &form, model_message(&doc));
        });
        bind_listener(&select, "change", change)?;
    }
    let variant_sel = doc
        .get_element_by_id("variantSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok());
    if let (Some(form), Some(_)) = (model_form, variant_sel.as_ref()) {
        let win = win.clone();
        let doc = doc.clone();
        let change = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            apply_control(&win, &doc, &form, model_message(&doc));
        });
        let sel = variant_sel.unwrap();
        bind_listener(&sel, "change", change)?;
    }

    // 「tab agents」：按旧版 tab 键的语义切到下一个智能体。
    if let Some(hint) = doc.get_element_by_id("agentHint") {
        let win = win.clone();
        let doc = doc.clone();
        let click = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            if doc
                .query_selector("dialog[open]")
                .ok()
                .flatten()
                .is_some()
            {
                return;
            }
            cycle_agent(&win, &doc);
        });
        bind_listener(&hint, "click", click)?;
    }
    Ok(())
}

fn selected_text(select: &HtmlSelectElement) -> String {
    select
        .query_selector("option:checked")
        .ok()
        .flatten()
        .and_then(|el| el.text_content())
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 模型下拉换了以后，变体下拉跟着换成这个模型的档位；旧值不再适用，清空。
fn rebuild_variants(doc: &Document, model: &HtmlSelectElement) {
    let Some(wrap) = doc.get_element_by_id("variantWrap") else {
        return;
    };
    let Some(select) = doc
        .get_element_by_id("variantSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    else {
        return;
    };
    let raw = model
        .query_selector("option:checked")
        .ok()
        .flatten()
        .and_then(|el| el.get_attribute("data-variants"))
        .unwrap_or_default();
    select.set_inner_html("<option value=\"\">默认</option>");
    if raw.trim().is_empty() {
        let _ = wrap.set_attribute("hidden", "");
        return;
    }
    for variant in raw.split_whitespace() {
        if let Ok(option) = doc.create_element("option") {
            let _ = option.set_attribute("value", variant);
            option.set_text_content(Some(variant));
            let node: &web_sys::Node = option.unchecked_ref();
            let _ = select.append_child(node);
        }
    }
    let _ = wrap.remove_attribute("hidden");
}

fn model_message(doc: &Document) -> String {
    let model = doc
        .get_element_by_id("modelSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
        .map(|sel| selected_text(&sel))
        .unwrap_or_default();
    let variant = doc
        .get_element_by_id("variantSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
        .map(|sel| sel.value())
        .unwrap_or_default();
    if variant.is_empty() || variant == "default" {
        format!("已切换到 {model}")
    } else {
        format!("已切换到 {model} · {variant}")
    }
}

#[derive(Clone, Default)]
struct ControlSnapshot {
    agent: String,
    model: String,
    variant: String,
}

#[derive(Clone)]
struct ControlRequest {
    action: String,
    body: String,
    message: String,
    kind: &'static str,
    snapshot: ControlSnapshot,
}

struct ControlQueue {
    busy: bool,
    pending: Vec<ControlRequest>,
    confirmed: ControlSnapshot,
    epoch: u32,
    session: String,
}

fn control_snapshot(doc: &Document) -> ControlSnapshot {
    let value = |id: &str| {
        doc.get_element_by_id(id)
            .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
            .map(|sel| sel.value())
            .unwrap_or_default()
    };
    ControlSnapshot {
        agent: value("agentSel"),
        model: value("modelSel"),
        variant: value("variantSel"),
    }
}

fn control_confirmed() -> ControlSnapshot {
    CONTROL_QUEUE.with(|slot| {
        let queue = slot.borrow().clone();
        queue
            .map(|queue| queue.borrow().confirmed.clone())
            .unwrap_or_default()
    })
}

fn control_confirmed_agent() -> String {
    control_confirmed().agent
}

fn control_confirmed_model() -> String {
    control_confirmed().model
}

fn restore_control(doc: &Document, snapshot: &ControlSnapshot, kind: &str) {
    match kind {
        "agent" => {
            if let Some(select) = doc
                .get_element_by_id("agentSel")
                .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
            {
                let _ = select.set_value(&snapshot.agent);
            }
        }
        _ => {
            if let Some(select) = doc
                .get_element_by_id("modelSel")
                .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
            {
                let _ = select.set_value(&snapshot.model);
                rebuild_variants(doc, &select);
            }
            if let Some(select) = doc
                .get_element_by_id("variantSel")
                .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
            {
                let _ = select.set_value(&snapshot.variant);
            }
        }
    }
    paint_controls_footer(doc);
}

fn response_param(resp: &web_sys::Response, key: &str) -> Option<String> {
    let href = resp.url();
    let url = web_sys::Url::new(&href).ok()?;
    url.search_params()
        .get(key)
        .filter(|value| !value.is_empty())
}

/// 提交智能体 / 模型表单，不等整页导航。请求按顺序串行发送，同一类控件的
/// 连续改动只保留最后一次；失败时恢复该控件到最后一次确认成功的值。
fn apply_control(win: &Window, doc: &Document, form: &HtmlFormElement, message: String) {
    let Some(queue) = CONTROL_QUEUE.with(|slot| slot.borrow().clone()) else {
        return;
    };
    let action = form.get_attribute("action").unwrap_or_default();
    if action.is_empty() {
        return;
    }
    let Some(body) = form_urlencoded(form) else {
        show_toast(win, doc, "切换失败：表单编码失败", "bad");
        return;
    };
    let kind = if action.ends_with("/agent") {
        "agent"
    } else {
        "model"
    };
    let request = ControlRequest {
        action,
        body,
        message,
        kind,
        snapshot: control_snapshot(doc),
    };
    let start = {
        let mut state = queue.borrow_mut();
        state.pending.retain(|item| item.kind != kind);
        state.pending.push(request);
        if state.busy {
            false
        } else {
            state.busy = true;
            true
        }
    };
    if start {
        run_next_control(win, doc, &queue);
    }
}

fn run_next_control(
    win: &Window,
    doc: &Document,
    queue: &Rc<RefCell<ControlQueue>>,
) {
    let (request, gen, session) = {
        let mut state = queue.borrow_mut();
        if state.pending.is_empty() {
            state.busy = false;
            return;
        }
        let request = state.pending.remove(0);
        (request, state.epoch, state.session.clone())
    };
    let win = win.clone();
    let doc = doc.clone();
    let queue = queue.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let resp = post_form_encoded(&request.action, &request.body).await;
        if epoch() != gen || current_session(&doc) != session {
            return;
        }
        let failure = match &resp {
            None => Some("切换失败：网络错误".to_string()),
            Some(resp) => match response_param(resp, "err") {
                Some(err) => Some(err),
                None if !resp.ok() => Some(format!("切换失败：HTTP {}", resp.status())),
                None => None,
            },
        };
        let same_kind_pending = queue
            .borrow()
            .pending
            .iter()
            .any(|item| item.kind == request.kind);
        if let Some(err) = failure {
            if !same_kind_pending {
                let confirmed = queue.borrow().confirmed.clone();
                restore_control(&doc, &confirmed, request.kind);
                show_toast(&win, &doc, &err, "bad");
            }
        } else {
            {
                let mut state = queue.borrow_mut();
                match request.kind {
                    "agent" => state.confirmed.agent = request.snapshot.agent.clone(),
                    _ => {
                        state.confirmed.model = request.snapshot.model.clone();
                        state.confirmed.variant = request.snapshot.variant.clone();
                    }
                }
            }
            if !same_kind_pending {
                paint_controls_footer(&doc);
                let ok = resp
                    .as_ref()
                    .and_then(|resp| response_param(resp, "ok"))
                    .unwrap_or_else(|| request.message.clone());
                show_toast(&win, &doc, &ok, "ok");
            }
        }
        let more = {
            let mut state = queue.borrow_mut();
            if state.pending.is_empty() {
                state.busy = false;
                false
            } else {
                true
            }
        };
        if more {
            run_next_control(&win, &doc, &queue);
        }
    });
}

fn paint_controls_footer(doc: &Document) {
    let agent = doc
        .get_element_by_id("agentSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
        .map(|sel| selected_text(&sel))
        .unwrap_or_default();
    let model = doc
        .get_element_by_id("modelSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
        .map(|sel| selected_text(&sel))
        .unwrap_or_default();
    let variant = doc
        .get_element_by_id("variantSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
        .map(|sel| sel.value())
        .unwrap_or_default();
    let tail = if variant.is_empty() || variant == "default" {
        model
    } else {
        format!("{model} · {variant}")
    };
    let text = [agent, tail]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    if let Ok(Some(el)) = doc.query_selector(".pfoot-agent") {
        let node: &web_sys::Node = el.unchecked_ref();
        node.set_text_content(Some(&text));
        let _ = el.set_attribute("title", &text);
    }
}

async fn post_form_data(
    win: &Window,
    action: &str,
    data: web_sys::FormData,
) -> Option<web_sys::Response> {
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_body(&JsValue::from(data));
    init.set_mode(web_sys::RequestMode::SameOrigin);
    let req = web_sys::Request::new_with_str_and_init(action, &init).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .ok()?;
    value.dyn_into::<web_sys::Response>().ok()
}

/// 把表单字段编码成 `application/x-www-form-urlencoded`。
///
/// `fetch` 直接发 `FormData` 会编码成 multipart，而服务端的动作处理器只解
/// urlencoded，CSRF 字段取不到就会 403（页面重载后下拉又弹回旧值）。
fn form_urlencoded(form: &HtmlFormElement) -> Option<String> {
    let data = web_sys::FormData::new_with_form(form).ok()?;
    let entries = web_sys::FormData::entries(&data);
    let mut body = String::new();
    loop {
        let next = js_sys::Iterator::next(&entries).ok()?;
        if next.done() {
            break;
        }
        let item: JsValue = next.value();
        let pair = js_sys::Array::from(&item);
        let name = pair.get(0).as_string().unwrap_or_default();
        let value = pair.get(1).as_string().unwrap_or_default();
        if !body.is_empty() {
            body.push('&');
        }
        body.push_str(&encode_component(&name));
        body.push('=');
        body.push_str(&encode_component(&value));
    }
    Some(body)
}

async fn post_form_encoded(action: &str, body: &str) -> Option<web_sys::Response> {
    let headers = web_sys::Headers::new().ok()?;
    headers
        .set("content-type", "application/x-www-form-urlencoded;charset=UTF-8")
        .ok()?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(body));
    init.set_mode(web_sys::RequestMode::SameOrigin);
    let win = web_sys::window()?;
    let req = web_sys::Request::new_with_str_and_init(action, &init).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .ok()?;
    value.dyn_into::<web_sys::Response>().ok()
}

fn encode_component(text: &str) -> String {
    js_sys::encode_uri_component(text)
        .as_string()
        .unwrap_or_default()
}

/// 每会话输入草稿：与旧版 `ocs.drafts` 同一个 sessionStorage 键与格式，
/// 切标签、切左栏、刷新都能把没发出去的正文填回来。附件不进草稿。
const DRAFT_KEY: &str = "ocs.drafts";
const DRAFT_MAX: usize = 20;

fn read_drafts(win: &Window) -> serde_json::Map<String, serde_json::Value> {
    session_get(win, DRAFT_KEY)
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn draft_text(win: &Window, session: &str) -> String {
    read_drafts(win)
        .get(session)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 空正文等于删除该会话的草稿；超过 20 条时丢掉一条腾位置。
fn save_draft(win: &Window, session: &str, text: &str) {
    if session.is_empty() {
        return;
    }
    let mut map = read_drafts(win);
    map.remove(session);
    if !text.trim().is_empty() {
        map.insert(
            session.to_string(),
            serde_json::Value::String(text.to_string()),
        );
    }
    while map.len() > DRAFT_MAX {
        let Some(first) = map.keys().next().cloned() else {
            break;
        };
        map.remove(&first);
    }
    if map.is_empty() {
        session_remove(win, DRAFT_KEY);
        return;
    }
    if let Ok(text) = serde_json::to_string(&serde_json::Value::Object(map)) {
        session_set(win, DRAFT_KEY, &text);
    }
}

/// 查询参数里 `ok=` 的原文（已解码）。服务端只在成功时带它。
fn query_ok(search: &str) -> String {
    let raw = search.trim_start_matches('?');
    for pair in raw.split('&') {
        let Some(value) = pair.strip_prefix("ok=") else {
            continue;
        };
        return js_sys::decode_uri_component(value)
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_else(|| value.to_string());
    }
    String::new()
}

/// 回填这个会话的草稿。发送成功的整页跳转带 `?ok=已发送/已排队`，
/// 那一下说明正文已经交出去了，草稿要清掉，否则刷新会把它又填回来。
fn restore_draft(win: &Window, doc: &Document, session: &str) {
    let search = win.location().search().unwrap_or_default();
    let ok = query_ok(&search);
    if ok.starts_with("已发送") || ok.starts_with("已排队") {
        save_draft(win, session, "");
        // 成功提示只消费一次：把 ok 从地址里去掉，否则以后每次带着这个旧参数
        // 回到本页（切走再切回、刷新、书签）都会把新写的草稿清掉。
        url_set(win, "ok", None, false);
        return;
    }
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        return;
    };
    // 服务端回显了正文（带 `?err=` 的失败页）时以它为准，不再覆盖。
    if !input.value().trim().is_empty() {
        return;
    }
    let text = draft_text(win, session);
    if text.is_empty() {
        return;
    }
    input.set_value(&text);
    // 编程改 value 不会触发 input 事件；直接量一次高度。
    resize_input(&input);
}

/* ---------------- 命令面板与 TUI 键位 ---------------- */

const CMD_LIMIT: usize = 12;
const HISTORY_LIMIT: usize = 50;
/// 输入历史的存储键：会话 id → 已发送文本。与 TUI 一样只留正文。
const HISTORY_KEY: &str = "ocs.history";

fn resize_input(input: &HtmlTextAreaElement) {
    // 上限交给 CSS 的 max-height(45vh)，与 JS 版一致；这里只保证「放得下正文」，
    // 以及不把用户手动拖过的高度缩回去。写回的高度是 border-box 口径，
    // scrollHeight 含内边距、不含边框，补上上下边框才是真正要占的高度。
    let border = input
        .owner_document()
        .and_then(|doc| doc.default_view())
        .and_then(|win| win.get_computed_style(input).ok().flatten())
        .map(|cs| {
            let px = |v: Option<String>| {
                v.unwrap_or_default()
                    .trim_end_matches("px")
                    .parse::<f64>()
                    .unwrap_or(0.0)
            };
            px(cs.get_property_value("border-top-width").ok())
                + px(cs.get_property_value("border-bottom-width").ok())
        })
        .unwrap_or(0.0);
    let user = INPUT_USER_H.with(|h| h.get());
    let _ = input.style().set_property("height", "auto");
    let content = input.scroll_height() as f64 + border;
    let height = content.max(user).max(38.0);
    let _ = input.style().set_property("height", &format!("{height}px"));
}

/// 内置面板命令。服务端有同名命令时以服务端为准（与旧版 `mergedCommands` 一致）。
fn panel_commands() -> Vec<CmdItem> {
    [
        ("new", "新建会话"),
        ("sessions", "切换会话（页内选择）"),
        ("compact", "压缩当前会话的上下文"),
        ("undo", "撤销到最后一条用户消息"),
        ("redo", "重做：清除已暂存的撤销"),
        ("fork", "从完整会话或某条用户消息分叉"),
        ("archive", "归档 / 取消归档当前会话"),
        ("rename", "重命名当前会话"),
        ("delete", "删除当前会话（需确认）"),
        ("diff", "查看最近一轮变更"),
        ("timeline", "跳到某条用户消息（页内定位）"),
        ("family", "查看会话家族与子会话"),
        ("transcript", "查看纯文本转录"),
        ("export", "导出当前会话（Markdown / JSON）"),
        ("worktrees", "管理工作树"),
        ("status", "连接 / 配置 / Provider 摘要"),
        ("exploration", "折叠 / 逐条显示探索工具组"),
        ("skills", "插入技能（@技能，随下一条消息发送）"),
        ("mcps", "MCP 服务器与连接状态"),
        ("tui", "在 TUI 中打开当前会话"),
        ("interrupt", "中断当前正在执行的回合"),
        ("copy", "复制当前会话转录"),
        ("copyid", "复制当前会话 ID"),
        ("clear", "清空输入框"),
        ("help", "命令与快捷键"),
        ("models", "选择模型（含推理档位）"),
        ("agents", "选择智能体"),
        ("subagents", "选择子会话（页内）"),
        ("parent", "回到父会话"),
    ]
    .iter()
    .map(|(name, description)| CmdItem::new(name, description, true))
    .collect()
}

fn current_session(doc: &Document) -> String {
    doc.get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-id"))
        .unwrap_or_default()
}

fn current_dir(doc: &Document) -> String {
    doc.get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-dir"))
        .unwrap_or_default()
}

fn merged_commands(doc: &Document) -> Vec<CmdItem> {
    let dir = current_dir(doc);
    let server = CMD_SERVER.with(|m| m.borrow().get(&dir).cloned().unwrap_or_default());
    let mut out = server.clone();
    for item in panel_commands() {
        if !server.iter().any(|s| s.name.eq_ignore_ascii_case(&item.name)) {
            out.push(item);
        }
    }
    out
}

/// 按目录预取工程命令；失败也记空表，避免每次敲 `/` 都重试。
fn prefetch_commands(win: &Window, doc: &Document) {
    let dir = current_dir(doc);
    if dir.is_empty() || CMD_SERVER.with(|m| m.borrow().contains_key(&dir)) {
        return;
    }
    let encoded = js_sys::encode_uri_component(&dir)
        .as_string()
        .unwrap_or_default();
    let url = format!("/api/command?location%5Bdirectory%5D={encoded}");
    let win = win.clone();
    let doc = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let mut items = Vec::new();
        if let Some((200, body)) = fetch_get(&win, &url).await {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                if let Some(list) = value.get("data").and_then(|v| v.as_array()) {
                    for item in list {
                        let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        if name.is_empty() {
                            continue;
                        }
                        let description = item
                            .get("description")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        items.push(CmdItem::new(name, description, false));
                    }
                }
            }
        }
        CMD_SERVER.with(|m| m.borrow_mut().insert(dir, items));
        if CMD_OPEN.get() {
            open_commands(&win, &doc, CMD_FORCE.with(|f| f.get()));
        }
    });
}

/// 按 UTF-16 偏移切片（`selectionStart` 是 UTF-16 单位，不能直接按字节切）。
fn utf16_slice(text: &str, start: u32, end: u32) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let a = (start as usize).min(units.len());
    let b = (end as usize).min(units.len()).max(a);
    String::from_utf16_lossy(&units[a..b])
}

fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

/// 行首的 `/token`：`/` 必须在一行开头，之后到光标的整段都算查询词。
/// 偏移是 UTF-16。
fn cmd_query(value: &str, caret: u32) -> Option<(u32, u32, String)> {
    let before = utf16_slice(value, 0, caret);
    let line = before.rsplit('\n').next().unwrap_or("");
    // 行首那个 `/` 之后整段都算查询词：绝对路径里的 `/` 因此留在查询词里，
    // 由上层按「不像命令名」收起，与 JS 版 `(^|\n)\/` 的口径一致。
    let token = line.strip_prefix('/')?;
    if token.chars().any(|c| c.is_whitespace()) || token.chars().count() > 120 {
        return None;
    }
    let start = caret - utf16_len(token) - 1;
    Some((start, caret, token.to_string()))
}

fn close_commands(doc: &Document) {
    if let Some(box_el) = doc.get_element_by_id("cmds") {
        let _ = box_el.set_attribute("hidden", "");
        let _ = box_el.set_inner_html("");
    }
    CMD_OPEN.with(|c| c.set(false));
    CMD_ITEMS.with(|i| i.borrow_mut().clear());
    CMD_RANGE.with(|r| r.set(None));
    // 面板关了就把显式打开的参数撤掉；输入 `/` 自动弹出的面板本来就没有这个参数。
    url_set_global("cmd", None, false);
}

fn commands_visible(doc: &Document) -> bool {
    doc.get_element_by_id("cmds")
        .map(|el| !el.has_attribute("hidden"))
        .unwrap_or(false)
}

fn render_commands(doc: &Document) {
    let Some(box_el) = doc.get_element_by_id("cmds") else {
        return;
    };
    let items = CMD_ITEMS.with(|i| i.borrow().clone());
    let at = CMD_AT.with(|c| c.get());
    if items.is_empty() {
        box_el.set_inner_html("<div class=\"cmd-empty\">没有匹配的命令</div>");
        let _ = box_el.remove_attribute("hidden");
        CMD_OPEN.with(|c| c.set(true));
        return;
    }
    let mut html = String::new();
    for (i, item) in items.iter().enumerate() {
        let active = i == at;
        html.push_str(&format!(
            "<div class=\"cmd-item{}\" role=\"option\" data-i=\"{}\"{}><span class=\"ci-name\">/{}</span><span class=\"ci-desc\">{}</span>{}</div>",
            if active { " active" } else { "" },
            i,
            if active { " aria-selected=\"true\"" } else { "" },
            escape_html(&item.name),
            escape_html(&item.description),
            if item.panel {
                "<span class=\"ci-tag\">面板</span>"
            } else {
                ""
            },
        ));
    }
    box_el.set_inner_html(&html);
    let _ = box_el.remove_attribute("hidden");
    CMD_OPEN.with(|c| c.set(true));
    if let Ok(Some(active)) = box_el.query_selector(".cmd-item.active") {
        active.scroll_into_view_with_bool(false);
    }
}

fn open_commands(_win: &Window, doc: &Document, force: bool) {
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        close_commands(doc);
        return;
    };
    let value = input.value();
    let caret = input
        .selection_start()
        .ok()
        .flatten()
        .unwrap_or_else(|| utf16_len(&value));
    let token = cmd_query(&value, caret);
    if token.is_none() && !force {
        close_commands(doc);
        return;
    }
    let (start, end, query) = token.unwrap_or((caret, caret, String::new()));
    let q = query.to_lowercase();
    let mut hits: Vec<CmdItem> = merged_commands(doc)
        .into_iter()
        .filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q))
        .collect();
    // 行首 `/` 之后又出现 `/`（绝对路径）：不当命令补全，Ctrl+P 例外。
    if !force
        && q.contains('/')
        && !hits
            .iter()
            .any(|c| c.name.to_lowercase().starts_with(&q))
    {
        close_commands(doc);
        return;
    }
    hits.sort_by(|a, b| {
        let pa = a.name.to_lowercase().starts_with(&q);
        let pb = b.name.to_lowercase().starts_with(&q);
        pb.cmp(&pa)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    hits.truncate(CMD_LIMIT);
    CMD_ITEMS.with(|i| *i.borrow_mut() = hits);
    CMD_AT.with(|a| a.set(0));
    CMD_RANGE.with(|r| r.set(Some((start, end))));
    CMD_FORCE.with(|f| f.set(force));
    render_commands(doc);
}

fn accept_command(win: &Window, doc: &Document, idx: usize) {
    let items = CMD_ITEMS.with(|i| i.borrow().clone());
    let Some(item) = items.get(idx) else {
        close_commands(doc);
        return;
    };
    let Some((start, end)) = CMD_RANGE.with(|r| r.get()) else {
        close_commands(doc);
        return;
    };
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        close_commands(doc);
        return;
    };
    let value = input.value();
    let inserted = format!("/{} ", item.name);
    let next = format!(
        "{}{}{}",
        utf16_slice(&value, 0, start),
        inserted,
        utf16_slice(&value, end, utf16_len(&value))
    );
    input.set_value(&next);
    let caret = start + utf16_len(&inserted);
    let _ = input.set_selection_range(caret, caret);
    resize_input(&input);
    close_commands(doc);
    let _ = input.focus();
    // 补全后把草稿同步成新正文，避免切走时丢掉这一下。
    let session = current_session(doc);
    if !session.is_empty() {
        save_draft(win, &session, &next);
    }
}

/// `@` 文件补全：关闭弹层并清掉当前列表（确认过的路径仍保留在 MENTION_HITS）。
fn close_mentions(doc: &Document) {
    if let Some(box_el) = doc.get_element_by_id("mentions") {
        let _ = box_el.set_attribute("hidden", "");
        let _ = box_el.set_inner_html("");
    }
    MENTION_OPEN.with(|c| c.set(false));
    MENTION_ITEMS.with(|i| i.borrow_mut().clear());
    MENTION_AT.with(|c| c.set(0));
    MENTION_RANGE.with(|r| r.set(None));
}

fn mentions_visible(doc: &Document) -> bool {
    doc.get_element_by_id("mentions")
        .map(|el| !el.has_attribute("hidden"))
        .unwrap_or(false)
}

fn mention_split_path(path: &str) -> (&str, &str) {
    match path.rsplit_once('/') {
        Some((dir, name)) => (&path[..dir.len() + 1], name),
        None => ("", path),
    }
}

fn render_mentions(doc: &Document) {
    let Some(box_el) = doc.get_element_by_id("mentions") else {
        return;
    };
    let items = MENTION_ITEMS.with(|i| i.borrow().clone());
    if items.is_empty() {
        let _ = box_el.set_inner_html("<div class=\"mention-empty\">没有匹配的文件</div>");
        let _ = box_el.remove_attribute("hidden");
        return;
    }
    let at = MENTION_AT.with(|c| c.get());
    let mut html = String::new();
    for (i, item) in items.iter().enumerate() {
        let (dir, name) = mention_split_path(&item.path);
        html.push_str(&format!(
            "<div class=\"mention-item{}\" role=\"option\" data-i=\"{i}\">\
             <span class=\"mi-path\"><span class=\"mi-dir\">{}</span><span class=\"mi-name\">{}</span></span>{}</div>",
            if i == at { " active" } else { "" },
            escape_html(dir),
            escape_html(name),
            if item.kind == "directory" {
                "<span class=\"mi-dir\">目录</span>"
            } else {
                ""
            }
        ));
    }
    let _ = box_el.set_inner_html(&html);
    let _ = box_el.remove_attribute("hidden");
    if let Ok(Some(active)) = box_el.query_selector(".mention-item.active") {
        active.scroll_into_view_with_bool(false);
    }
}

fn join_dir(dir: &str, rel: &str) -> String {
    format!(
        "{}/{}",
        dir.trim_end_matches('/'),
        rel.trim_start_matches('/')
    )
}

/// 拉取 `/api/fs/find` 并按当前 token 重画。请求序号与光标位置都会复核，
/// 连续输入时只有最后一次结果落地。
fn open_mentions(win: &Window, doc: &Document) {
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        close_mentions(doc);
        return;
    };
    let value = input.value();
    let caret = input
        .selection_start()
        .ok()
        .flatten()
        .unwrap_or_else(|| utf16_len(&value));
    let Some(token) = logic::mention_token(&value, caret) else {
        close_mentions(doc);
        return;
    };
    let dir = current_dir(doc);
    let seq = MENTION_SEQ.with(|s| {
        let next = s.get() + 1;
        s.set(next);
        next
    });
    let mut url = format!(
        "/api/fs/find?query={}&type=file&limit=12",
        encode_component(&token.query)
    );
    if !dir.is_empty() {
        url.push_str("&location%5Bdirectory%5D=");
        url.push_str(&encode_component(&dir));
    }
    let win = win.clone();
    let doc = doc.clone();
    let gen = epoch();
    wasm_bindgen_futures::spawn_local(async move {
        let Some((200, body)) = fetch_get(&win, &url).await else {
            if MENTION_SEQ.with(|s| s.get()) == seq {
                close_mentions(&doc);
            }
            return;
        };
        if epoch() != gen || MENTION_SEQ.with(|s| s.get()) != seq {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
            close_mentions(&doc);
            return;
        };
        let location_dir = value
            .get("location")
            .and_then(|l| l.get("directory"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| current_dir(&doc));
        let mut items = Vec::new();
        if let Some(data) = value.get("data").and_then(|v| v.as_array()) {
            for entry in data {
                let Some(path) = entry.get("path").and_then(|v| v.as_str()) else {
                    continue;
                };
                let kind = entry
                    .get("type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("file");
                items.push(MentionItem {
                    path: path.to_string(),
                    kind: kind.to_string(),
                    abs: join_dir(&location_dir, path),
                });
            }
        }
        // 等待期间又敲了键：token 起点变了就不覆盖新结果。
        let Some(input) = doc
            .get_element_by_id("input")
            .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
        else {
            return;
        };
        let value = input.value();
        let caret = input
            .selection_start()
            .ok()
            .flatten()
            .unwrap_or_else(|| utf16_len(&value));
        let Some(now) = logic::mention_token(&value, caret) else {
            close_mentions(&doc);
            return;
        };
        if now.start != token.start {
            return;
        }
        MENTION_ITEMS.with(|i| *i.borrow_mut() = items);
        MENTION_AT.with(|c| c.set(0));
        MENTION_RANGE.with(|r| r.set(Some((now.start, now.end))));
        MENTION_OPEN.with(|c| c.set(true));
        render_mentions(&doc);
    });
}

fn schedule_mentions(win: &Window) {
    let Some(cb) = MENTION_CB.with(|c| {
        c.borrow()
            .as_ref()
            .map(|cb| cb.as_ref().unchecked_ref::<js_sys::Function>().clone())
    }) else {
        return;
    };
    let old = MENTION_TIMER.with(|t| {
        let old = t.get();
        t.set(0);
        old
    });
    if old != 0 {
        win.clear_timeout_with_handle(old);
    }
    if let Ok(handle) = win.set_timeout_with_callback_and_timeout_and_arguments_0(&cb, 120) {
        MENTION_TIMER.with(|t| t.set(handle));
    }
}

/// 一次性建立防抖闭包；`start()` 在每个页面只调用一次。
fn setup_mention_debounce(win: &Window, doc: &Document) {
    let win = win.clone();
    let doc = doc.clone();
    let cb = Closure::<dyn FnMut()>::new(move || {
        open_mentions(&win, &doc);
    });
    MENTION_CB.with(|c| *c.borrow_mut() = Some(cb));
}

fn accept_mention(win: &Window, doc: &Document, idx: usize) {
    let items = MENTION_ITEMS.with(|i| i.borrow().clone());
    let Some(item) = items.get(idx) else {
        close_mentions(doc);
        return;
    };
    let Some((start, end)) = MENTION_RANGE.with(|r| r.get()) else {
        close_mentions(doc);
        return;
    };
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        close_mentions(doc);
        return;
    };
    let (next, caret) = logic::mention_insert(&input.value(), start, end, &item.path);
    input.set_value(&next);
    let _ = input.set_selection_range(caret, caret);
    resize_input(&input);
    MENTION_HITS.with(|h| {
        h.borrow_mut()
            .insert(item.path.clone(), item.abs.clone());
    });
    close_mentions(doc);
    let _ = input.focus();
    let session = current_session(doc);
    if !session.is_empty() {
        save_draft(win, &session, &next);
    }
    repaint_attach(doc);
}

/// 补全列表开着时抢过方向键/Enter/Tab/Esc；返回 true 表示已消费。
fn mention_key(ev: &KeyboardEvent, win: &Window, doc: &Document) -> bool {
    if !mentions_visible(doc) {
        return false;
    }
    let items = MENTION_ITEMS.with(|i| i.borrow().clone());
    if items.is_empty() {
        return false;
    }
    let n = items.len();
    match ev.key().as_str() {
        "ArrowDown" => {
            MENTION_AT.with(|a| a.set((a.get() + 1) % n));
            render_mentions(doc);
            true
        }
        "ArrowUp" => {
            MENTION_AT.with(|a| a.set((a.get() + n - 1) % n));
            render_mentions(doc);
            true
        }
        "Enter" | "Tab" => {
            ev.prevent_default();
            let at = MENTION_AT.with(|a| a.get());
            accept_mention(win, doc, at);
            true
        }
        "Escape" => {
            ev.prevent_default();
            close_mentions(doc);
            true
        }
        _ => false,
    }
}

/// 附件栏里补画「@ 引用」chip（文件附件仍由 `paint_attach` 负责）。
fn repaint_attach(doc: &Document) {
    let Some(form) = doc.get_element_by_id("sendform") else {
        return;
    };
    let Some(list) = doc.get_element_by_id("attachList") else {
        return;
    };
    let Some(input) = form
        .query_selector("input[type=file]")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    else {
        return;
    };
    paint_attach(doc, &list, &input, 0);
}

/// 把正文里仍存在的已确认引用序列化成隐藏字段的值；没有引用时返回 `None`。
fn mentions_json(text: &str) -> Option<String> {
    let hits = MENTION_HITS.with(|h| h.borrow().clone());
    let refs = logic::mention_refs(text, &hits);
    if refs.is_empty() {
        return None;
    }
    let items: Vec<serde_json::Value> = refs
        .iter()
        .filter_map(|path| {
            hits.get(path)
                .map(|abs| serde_json::json!({ "path": path, "abs": abs }))
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    serde_json::to_string(&items).ok()
}

/// 把正文里仍存在的已确认引用写进隐藏字段 `mentions`，供服务端转成 files[]。
/// 暂时把客户端消息标识挂进发送表单，随一次 FormData 快照提交。
fn attach_msg_id(doc: &Document, form: &HtmlFormElement, id: &str) -> Option<Element> {
    let el = doc.create_element("input").ok()?;
    let _ = el.set_attribute("type", "hidden");
    let _ = el.set_attribute("name", "msg_id");
    let _ = el.set_attribute("value", id);
    form.append_child(&el).ok()?;
    Some(el)
}

fn attach_mentions(doc: &Document, form: &HtmlFormElement, text: &str) -> Option<Element> {
    let json = mentions_json(text)?;
    let el = doc.create_element("input").ok()?;
    let _ = el.set_attribute("type", "hidden");
    let _ = el.set_attribute("name", "mentions");
    let _ = el.set_attribute("value", &json);
    form.append_child(&el).ok()?;
    Some(el)
}

/// 把正文里仍存在的已选技能写进隐藏字段 `skill`，供服务端按正文计算 mention。
fn attach_skills(doc: &Document, form: &HtmlFormElement, text: &str) -> Vec<Element> {
    let hits = SKILL_HITS.with(|h| h.borrow().clone());
    let mut ids: Vec<String> = Vec::new();
    for id in logic::mention_refs(text, &hits) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut out = Vec::new();
    for id in ids {
        let Ok(el) = doc.create_element("input") else {
            continue;
        };
        let _ = el.set_attribute("type", "hidden");
        let _ = el.set_attribute("name", "skill");
        let _ = el.set_attribute("value", &id);
        if form.append_child(&el).is_ok() {
            out.push(el);
        }
    }
    out
}

/// 换会话时把当前技能选择存回它所属的会话（与 JS 版 `skillCache` 同口径）。
fn stash_skill_hits() {
    let sid = SKILL_SESSION.with(|s| s.borrow().clone());
    if sid.is_empty() {
        return;
    }
    let hits = SKILL_HITS.with(|h| h.borrow().clone());
    SKILL_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if hits.is_empty() {
            cache.remove(&sid);
        } else {
            cache.insert(sid, hits);
        }
    });
}

/// 切到另一个会话时认回它自己的技能选择；没有就清空。
fn restore_skill_hits(session: &str) {
    let hits = SKILL_CACHE.with(|cache| cache.borrow().get(session).cloned());
    SKILL_HITS.with(|h| *h.borrow_mut() = hits.unwrap_or_default());
    SKILL_SESSION.with(|s| *s.borrow_mut() = session.to_string());
}

/// 正文已发送 / 已清空：当前技能选择作废，缓存里那份也一起撤掉。
fn drop_skill_hits(session: &str) {
    SKILL_CACHE.with(|cache| {
        cache.borrow_mut().remove(session);
    });
    SKILL_HITS.with(|h| h.borrow_mut().clear());
}

/// 这条命令能否按 Enter 直接执行（只在行里没有其他正文时）。
fn command_should_execute(doc: &Document, idx: usize, require_unambiguous: bool) -> bool {
    let items = CMD_ITEMS.with(|i| i.borrow().clone());
    let Some(item) = items.get(idx) else {
        return false;
    };
    if !item.panel {
        return false;
    }
    let Some((start, end)) = CMD_RANGE.with(|r| r.get()) else {
        return false;
    };
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        return false;
    };
    let value = input.value();
    let others = format!(
        "{}{}",
        utf16_slice(&value, 0, start),
        utf16_slice(&value, end, utf16_len(&value))
    )
    .trim()
    .to_string();
    if !others.is_empty() {
        return false;
    }
    if value.trim().is_empty() {
        return true;
    }
    let tok = utf16_slice(&value, start, end);
    let typing = tok.starts_with('/')
        && item
            .name
            .to_lowercase()
            .starts_with(&tok[1..].to_lowercase());
    if !typing {
        return false;
    }
    if require_unambiguous && items.len() > 1 && tok != format!("/{}", item.name) {
        return false;
    }
    true
}

fn clear_attachments(win: &Window, doc: &Document, session: &str) {
    let Some(input) = doc
        .query_selector("#sendform input[type=file]")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    else {
        return;
    };
    let _ = apply_files(&input, &[]);
    ATTACH_CACHE.with(|cache| {
        cache.borrow_mut().remove(session);
    });
    attach_delete(win, session);
    if let Some(list) = doc.get_element_by_id("attachList") {
        paint_attach(doc, &list, &input, 0);
    }
}

fn clear_input(win: &Window, doc: &Document, session: &str) {
    if let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    {
        input.set_value("");
        resize_input(&input);
        let _ = input.focus();
    }
    save_draft(win, session, "");
    HIST_AT.with(|a| a.set(-1));
    HIST_DRAFT.with(|d| d.borrow_mut().clear());
    close_commands(doc);
    close_mentions(doc);
    repaint_attach(doc);
    if let Ok(ev) = Event::new("ocs-disarm") {
        let _ = win.dispatch_event(&ev);
    }
}

/// 从 localStorage 恢复输入历史。只在首次用到时读一次；坏数据按空历史处理。
fn load_history(win: &Window) {
    if HIST_LOADED.with(|c| c.replace(true)) {
        return;
    }
    let Some(raw) = local_get(win, HISTORY_KEY) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    let Some(obj) = value.as_object() else {
        return;
    };
    HISTORY.with(|h| {
        let mut map = h.borrow_mut();
        for (session, list) in obj {
            let Some(items) = list.as_array() else {
                continue;
            };
            let arr: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str())
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string)
                .collect();
            if !arr.is_empty() {
                let keep = arr.len().saturating_sub(HISTORY_LIMIT);
                map.insert(session.clone(), arr[keep..].to_vec());
            }
        }
    });
}

/// 整份写回。单条消息上限与 TUI 相同（按会话 50 条），体积可控。
fn persist_history(win: &Window) {
    let mut obj = serde_json::Map::new();
    HISTORY.with(|h| {
        for (session, arr) in h.borrow().iter() {
            obj.insert(
                session.clone(),
                serde_json::Value::Array(
                    arr.iter()
                        .map(|text| serde_json::Value::String(text.clone()))
                        .collect(),
                ),
            );
        }
    });
    if obj.is_empty() {
        local_remove(win, HISTORY_KEY);
    } else if let Ok(text) = serde_json::to_string(&serde_json::Value::Object(obj)) {
        local_set(win, HISTORY_KEY, &text);
    }
}

fn purge_history(win: &Window, session: &str) {
    load_history(win);
    HISTORY.with(|h| {
        h.borrow_mut().remove(session);
    });
    HIST_AT.with(|a| a.set(-1));
    HIST_DRAFT.with(|d| d.borrow_mut().clear());
    persist_history(win);
}

fn record_history(win: &Window, session: &str, text: &str) {
    if text.trim().is_empty() || session.is_empty() {
        return;
    }
    load_history(win);
    HISTORY.with(|h| {
        let mut map = h.borrow_mut();
        let arr = map.entry(session.to_string()).or_default();
        if arr.last().map(|s| s.as_str()) != Some(text) {
            arr.push(text.to_string());
        }
        while arr.len() > HISTORY_LIMIT {
            arr.remove(0);
        }
    });
    HIST_AT.with(|a| a.set(-1));
    HIST_DRAFT.with(|d| d.borrow_mut().clear());
    persist_history(win);
}

fn history_key(input: &HtmlTextAreaElement, session: &str, ev: &KeyboardEvent) -> bool {
    let up = match ev.key().as_str() {
        "ArrowUp" => true,
        "ArrowDown" => false,
        _ => return false,
    };
    let arr = HISTORY.with(|h| h.borrow().get(session).cloned().unwrap_or_default());
    if arr.is_empty() {
        return false;
    }
    let at = HIST_AT.with(|a| a.get());
    if !up && at < 0 {
        return false;
    }
    let value = input.value();
    let caret = input
        .selection_start()
        .ok()
        .flatten()
        .unwrap_or_else(|| utf16_len(&value));
    let before = utf16_slice(&value, 0, caret);
    let after = utf16_slice(&value, caret, utf16_len(&value));
    if up && before.contains('\n') {
        return false;
    }
    if !up && after.contains('\n') {
        return false;
    }
    let next;
    if up {
        if at < 0 {
            HIST_DRAFT.with(|d| *d.borrow_mut() = value.clone());
            next = 0;
        } else {
            next = at + 1;
            if next as usize >= arr.len() {
                return true;
            }
        }
    } else {
        next = at - 1;
    }
    HIST_AT.with(|a| a.set(next));
    let text = if next < 0 {
        HIST_DRAFT.with(|d| d.borrow().clone())
    } else {
        arr[arr.len() - 1 - next as usize].clone()
    };
    if input.value() != text {
        input.set_value(&text);
        resize_input(input);
        let end = utf16_len(&text);
        let _ = input.set_selection_range(end, end);
    }
    true
}

fn trigger_live() {
    LIVE.with(|l| {
        if let Some(f) = l.borrow().as_ref() {
            f();
        }
    });
}

/// 页面从后台回到前台时对账一次。只在 `start()` 里挂一次：同文档切标签
/// 不重跑 `start()`，闭包通过 `LIVE`/`LIVE_WAKE` 找到当前这代页面。
///
/// 后台期间定时器会被浏览器降频甚至挂起，在飞请求也可能没回来。回到前台
/// 如果只等下一轮 2.5 秒轮询，最坏要再等一个被推迟的周期；先记下的隐藏
/// 时长说明期间确实有中断，所以这里直接跳过最小间隔补拉一次。
fn setup_visibility(doc: &Document) -> Result<(), JsValue> {
    if VIS_WIRED.replace(true) {
        return Ok(());
    }
    let d = doc.clone();
    let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
        if d.hidden() {
            HIDDEN_SINCE.with(|c| c.set(js_sys::Date::now()));
            return;
        }
        let hidden = HIDDEN_SINCE.with(|c| {
            let at = c.get();
            c.set(0.0);
            at
        });
        sse_hub_on_visible(&d);
        repaint_asks(&d);
        if hidden > 0.0 {
            LIVE_WAKE.with(|l| {
                if let Some(f) = l.borrow().as_ref() {
                    f();
                }
            });
        } else {
            trigger_live();
        }
        // 列表页隐藏期间如果收到过变化事件，回到前台立即补一次刷新；
        // 没有变化时 wake 内部不会发请求。
        LIST_WAKE.with(|l| {
            if let Some(f) = l.borrow().as_ref() {
                f();
            }
        });
        // 隐藏期间问询卡片与徽标都停了；回到前台（或显式触发可见性事件）立即对账。
        ASKS_WAKE.with(|l| {
            if let Some(f) = l.borrow().as_ref() {
                f();
            }
        });
    });
    doc.add_event_listener_with_callback("visibilitychange", cb.as_ref().unchecked_ref())?;
    cb.forget();
    Ok(())
}

fn jump_to_latest(doc: &Document) {
    let Some(box_el) = doc.get_element_by_id("messages") else {
        return;
    };
    set_following(true);
    pin_bottom(&box_el);
    update_jump(doc.query_selector(".jump").ok().flatten().as_ref());
}

fn cycle_agent(win: &Window, doc: &Document) {
    let Some(select) = doc
        .get_element_by_id("agentSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    else {
        return;
    };
    let Some(form) = doc
        .query_selector("form.agentctl")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
    else {
        return;
    };
    let len = select.length();
    if len == 0 {
        return;
    }
    let cur = select.selected_index();
    let mut picked = None;
    for step in 1..=len as i32 {
        let idx = (cur + step).rem_euclid(len as i32);
        if let Some(option) = select.item(idx as u32) {
            if !option.get_attribute("value").unwrap_or_default().is_empty() {
                picked = Some(idx);
                break;
            }
        }
    }
    let Some(next) = picked else {
        return;
    };
    select.set_selected_index(next);
    let label = selected_text(&select);
    apply_control(win, doc, &form, format!("已切换到智能体 {label}"));
}

/// 非安全上下文（局域网 IP + http）没有 `navigator.clipboard`，退回临时 textarea。
fn legacy_copy(doc: &Document, text: &str) -> bool {
    let Some(body) = doc.body() else {
        return false;
    };
    let Ok(el) = doc.create_element("textarea") else {
        return false;
    };
    let Ok(ta) = el.dyn_into::<HtmlTextAreaElement>() else {
        return false;
    };
    ta.set_value(text);
    let _ = ta.set_attribute(
        "style",
        "position:fixed;top:-1000px;left:-1000px;opacity:0",
    );
    if body.append_child(&ta).is_err() {
        return false;
    }
    ta.select();
    let exec = js_sys::Reflect::get(doc.as_ref(), &JsValue::from_str("execCommand")).ok();
    let ok = exec
        .and_then(|f| f.dyn_into::<js_sys::Function>().ok())
        .and_then(|f| f.call1(doc.as_ref(), &JsValue::from_str("copy")).ok())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let _ = body.remove_child(&ta);
    ok
}

fn copy_text(win: &Window, doc: &Document, text: String) {
    let nav = win.navigator();
    let clipboard = js_sys::Reflect::get(nav.as_ref(), &JsValue::from_str("clipboard")).ok();
    let Some(clipboard) = clipboard.filter(|v| !v.is_undefined() && !v.is_null()) else {
        let ok = legacy_copy(doc, &text);
        let msg = if ok { "已复制到剪贴板" } else { "复制失败" };
        show_toast(win, doc, msg, if ok { "ok" } else { "bad" });
        return;
    };
    let func = js_sys::Reflect::get(&clipboard, &JsValue::from_str("writeText")).ok();
    let Some(func) = func.and_then(|f| f.dyn_into::<js_sys::Function>().ok()) else {
        let ok = legacy_copy(doc, &text);
        let msg = if ok { "已复制到剪贴板" } else { "复制失败" };
        show_toast(win, doc, msg, if ok { "ok" } else { "bad" });
        return;
    };
    let Ok(value) = func.call1(&clipboard, &JsValue::from_str(&text)) else {
        let ok = legacy_copy(doc, &text);
        let msg = if ok { "已复制到剪贴板" } else { "复制失败" };
        show_toast(win, doc, msg, if ok { "ok" } else { "bad" });
        return;
    };
    let Ok(promise) = value.dyn_into::<js_sys::Promise>() else {
        let ok = legacy_copy(doc, &text);
        let msg = if ok { "已复制到剪贴板" } else { "复制失败" };
        show_toast(win, doc, msg, if ok { "ok" } else { "bad" });
        return;
    };
    let win = win.clone();
    let doc = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if wasm_bindgen_futures::JsFuture::from(promise).await.is_ok() {
            show_toast(&win, &doc, "已复制到剪贴板", "ok");
        } else {
            let ok = legacy_copy(&doc, &text);
            let msg = if ok { "已复制到剪贴板" } else { "复制失败" };
            show_toast(&win, &doc, msg, if ok { "ok" } else { "bad" });
        }
    });
}

/// 代码块「复制」按钮：document 级委托点击（对照 JS 版 §8.112）。
/// 按钮由服务端随 Markdown 一起渲染，消息整批重建 / 流式对账后仍生效。
fn setup_code_copy(doc: &Document) -> Result<(), JsValue> {
    let Some(win) = doc.default_view() else {
        return Ok(());
    };
    let win2 = win.clone();
    let doc2 = doc.clone();
    let click = Closure::<dyn FnMut(web_sys::MouseEvent)>::new(move |ev: web_sys::MouseEvent| {
        let Some(target) = ev
            .target()
            .and_then(|t| t.dyn_into::<Element>().ok())
        else {
            return;
        };
        let Some(btn) = target.closest(".cbcopy").ok().flatten() else {
            return;
        };
        let Some(wrap) = btn.closest(".codeblock").ok().flatten() else {
            return;
        };
        let Some(code) = wrap.query_selector("pre code").ok().flatten() else {
            return;
        };
        let text = code.text_content().unwrap_or_default();
        if text.is_empty() {
            return;
        }
        ev.prevent_default();
        copy_text(&win2, &doc2, text);
        let _ = btn.set_text_content(Some("已复制"));
        let _ = btn.class_list().add_1("ok");
        let btn3 = btn.clone();
        let win3 = win2.clone();
        timeout_once(&win3, 1500, move || {
            let _ = btn3.set_text_content(Some("复制"));
            let _ = btn3.class_list().remove_1("ok");
        });
    });
    // 这个委托要在整份 body 反复替换后继续工作，故意不随会话卸载。
    doc.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
    click.forget();
    Ok(())
}

/// 顶栏更新条的「更新」：先确认，再原地走 `POST /__update`（阻塞至完成），
/// 成功后弹 What's new 并刷新列表；对照 JS 版 runOpencodeUpdate。
/// 无脚本时表单仍直接 POST `/update`，行为不变。
fn setup_update_guard(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(bar) = doc.get_element_by_id("updateBar") else {
        return Ok(());
    };
    let Some(form_el) = bar
        .query_selector("form[action=\"/update\"]")
        .ok()
        .flatten()
    else {
        return Ok(());
    };
    let Ok(form) = form_el.dyn_into::<HtmlFormElement>() else {
        return Ok(());
    };
    let w = win.clone();
    let d = doc.clone();
    let submit = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        ev.prevent_default();
        let ok = w
            .confirm_with_message("要更新 OpenCode 到最新版吗?后台服务会重启(会话短暂断线后自动恢复)。")
            .unwrap_or(false);
        if ok {
            run_update_in_place(w.clone(), d.clone());
        }
    });
    bind_listener(&form, "submit", submit)?;
    Ok(())
}

fn update_bar_set(doc: &Document, busy: bool, text: &str) {
    let Some(bar) = doc.get_element_by_id("updateBar") else {
        return;
    };
    if busy {
        let _ = bar.class_list().add_1("busy");
    } else {
        let _ = bar.class_list().remove_1("busy");
    }
    for btn in bar
        .query_selector_all("button")
        .ok()
        .map(|l| {
            let n = l.length();
            (0..n)
                .filter_map(|i| l.item(i).map(|e| e.unchecked_into::<Element>()))
                .collect::<Vec<Element>>()
        })
        .unwrap_or_default()
    {
        if busy {
            let _ = btn.set_attribute("disabled", "disabled");
        } else {
            let _ = btn.remove_attribute("disabled");
        }
    }
    if let Some(t) = doc.get_element_by_id("updateText") {
        let _ = t.set_text_content(Some(text));
    }
}

fn run_update_in_place(win: Window, doc: Document) {
    update_bar_set(
        &doc,
        true,
        "正在更新…(下载新二进制,视网速可能几分钟)",
    );
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let Some((_status, body)) = fetch_post_json(&w, "/__update", &page_csrf(&d)).await else {
            update_bar_set(&d, false, "更新失败:与面板连接中断");
            return;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
            update_bar_set(&d, false, "更新失败:响应不是 JSON");
            return;
        };
        if value.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            let version = value
                .get("newVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let text = if version.is_empty() {
                "更新完成,服务已重启".to_string()
            } else {
                format!("已更新到 v{version},服务已重启,本页会自动重连…")
            };
            update_bar_set(&d, false, &text);
            show_whats_new(&w, &d, &version);
            // 列表页原位刷一次新列表（上游已重启完毕）；会话页靠 SSE 重连与轮询自愈。
            if d.get_element_by_id("chat-shell").is_none() {
                if let Some(form_el) = d.query_selector(".topbar-form").ok().flatten() {
                    if let Ok(form) = form_el.dyn_into::<HtmlFormElement>() {
                        refresh_list_in_place(&w, &d, &form, false);
                    }
                }
            }
            // 版本已追平，3 秒后收起更新条（与 JS 版复检后收起同效）。
            let d2 = d.clone();
            timeout_once(&w, 3000, move || {
                if let Some(b) = d2.get_element_by_id("updateBar") {
                    let _ = b.set_attribute("hidden", "hidden");
                }
            });
        } else {
            let msg = value
                .get("error")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    value
                        .get("step")
                        .and_then(|v| v.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "未知错误".to_string());
            update_bar_set(&d, false, &format!("更新失败:{msg}"));
        }
    });
}

/// 更新完成后弹 What's new（对照 JS 版 §8.104）：按新版本拉 `/__release-notes`，
/// 拿不到就静默跳过，不挡更新本身。
fn show_whats_new(win: &Window, doc: &Document, version: &str) {
    if version.is_empty() {
        return;
    }
    let w = win.clone();
    let d = doc.clone();
    let v = version.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        let url = format!("/__release-notes?version={v}");
        let Some((status, body)) = fetch_get(&w, &url).await else {
            return;
        };
        if status != 200 {
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
            return;
        };
        if value.get("ok").and_then(|x| x.as_bool()) != Some(true) {
            return;
        }
        let Some(html) = value.get("html").and_then(|x| x.as_str()) else {
            return;
        };
        let Some(dlg) = d
            .get_element_by_id("dlgWhatsNew")
            .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
        else {
            return;
        };
        if let Some(t) = d.get_element_by_id("wnTitle") {
            let _ = t.set_text_content(Some(&format!("What's new in v{v}")));
        }
        if let Some(sub) = d.get_element_by_id("wnSub") {
            let _ = sub.set_text_content(Some(
                &format!("OpenCode 已更新到 v{v},下面是从官方 release 带回来的更新说明。"),
            ));
        }
        if let Some(body_el) = d.get_element_by_id("wnBody") {
            let _ = body_el.set_inner_html(html);
        }
        if let Some(link) = d.get_element_by_id("wnLink") {
            let url = value.get("url").and_then(|x| x.as_str()).unwrap_or("");
            if !url.is_empty() {
                let _ = link.set_attribute("href", url);
                let _ = link.remove_attribute("hidden");
            } else {
                let _ = link.set_attribute("hidden", "hidden");
                let _ = link.remove_attribute("href");
            }
        }
        let _ = dlg.show_modal();
    });
}

/// What's new 弹窗的「开始使用」与点遮罩关闭。
fn setup_whats_new(_win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(dlg) = doc
        .get_element_by_id("dlgWhatsNew")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    else {
        return Ok(());
    };
    let dlg_el: Option<Element> = dlg.clone().dyn_into().ok();
    let dlg2 = dlg.clone();
    let close_cb = Closure::<dyn FnMut()>::new(move || {
        if dlg2.open() {
            let _ = dlg2.close();
        }
    });
    if let Some(btn) = doc.get_element_by_id("wnClose") {
        let _ = bind_listener(&btn, "click", close_cb);
    }
    let click = Closure::<dyn FnMut(web_sys::MouseEvent)>::new({
        let dlg3 = dlg.clone();
        let dlg3_el = dlg_el.clone();
        move |ev: web_sys::MouseEvent| {
            // 点遮罩：事件目标是 dialog 本身（点内容时目标是内层节点）。
            let is_self = match (&dlg3_el, ev.target().and_then(|t| t.dyn_into::<Element>().ok())) {
                (Some(a), Some(b)) => *a == b,
                _ => false,
            };
            if is_self {
                let _ = dlg3.close();
            }
        }
    });
    let _ = bind_listener(&dlg, "click", click);
    Ok(())
}

/* ---------------- 删除会话确认弹窗 ---------------- */

/// 打开删除确认弹窗，返回是否真的打开。`id` 决定提交地址，`title` 写进说明；
/// 会话页的模板已按同一个口径渲染好文案，列表页由这里按行填入。
fn open_delete_dialog(doc: &Document, id: &str, title: &str) -> bool {
    if id.is_empty() {
        return false;
    }
    let Some(dlg) = doc
        .get_element_by_id("dlgDelete")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    else {
        return false;
    };
    let Some(form) = doc
        .get_element_by_id("dlgDeleteForm")
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
    else {
        return false;
    };
    form.set_action(&format!("/s/{id}/delete"));
    // 标题未知时保留模板渲染的文案：会话页本来就带着真实标题。
    if !title.is_empty() {
        if let Some(text) = doc.get_element_by_id("dlgDeleteText") {
            let _ = text.set_text_content(Some(&format!(
                "即将删除「{title}」。会话与消息会从 OpenCode 中移除，不能恢复。"
            )));
        }
    }
    // 上一次提交后按钮被禁用过，重新打开时恢复。
    if let Some(btn) = doc.get_element_by_id("dlgDeleteOk") {
        let _ = btn.remove_attribute("disabled");
    }
    if !dlg.open() {
        let _ = dlg.show_modal();
    }
    // 焦点默认落在「取消」上，误按 Enter 不会删掉会话。
    if let Ok(Some(cancel)) = doc.query_selector("#dlgDelete [data-close]") {
        if let Some(cancel) = cancel.dyn_ref::<HtmlElement>() {
            let _ = cancel.focus();
        }
    }
    true
}

fn setup_delete_confirm(_win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(dlg) = doc
        .get_element_by_id("dlgDelete")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    else {
        return Ok(());
    };
    let dlg_el: Element = dlg.clone().into();

    // 点遮罩关闭：事件目标是 dialog 本身，点内容时是内层节点。
    let click = {
        let dlg = dlg.clone();
        let dlg_el = dlg_el.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let target = ev.target().and_then(|t| t.dyn_into::<Element>().ok());
            if target.map(|el| el == dlg_el).unwrap_or(false) {
                let _ = dlg.close();
            }
        })
    };
    bind_listener(&dlg, "click", click)?;

    // 提交一次后禁用按钮，连点不会发出两次删除。
    if let Some(form) = doc.get_element_by_id("dlgDeleteForm") {
        let doc2 = doc.clone();
        let submit = Closure::<dyn FnMut(Event)>::new(move |_ev: Event| {
            if let Some(btn) = doc2.get_element_by_id("dlgDeleteOk") {
                let _ = btn.set_attribute("disabled", "");
            }
        });
        bind_listener(&form, "submit", submit)?;
    }

    // 会话页工具区的「删除」是链接：拦下跳转，改弹窗；无脚本时仍落到确认页。
    let Some(body) = doc.body() else {
        return Ok(());
    };
    let open = {
        let doc = doc.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(link) = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest("a[href$='/delete']").ok().flatten())
            else {
                return;
            };
            let href = link.get_attribute("href").unwrap_or_default();
            let Some(id) = href
                .strip_prefix("/s/")
                .and_then(|rest| rest.strip_suffix("/delete"))
                .filter(|id| !id.is_empty() && !id.contains('/'))
            else {
                return;
            };
            let title = doc
                .query_selector(".chat-titleline h1")
                .ok()
                .flatten()
                .and_then(|el| el.text_content())
                .unwrap_or_default();
            let title = title.trim().to_string();
            if open_delete_dialog(&doc, id, &title) {
                ev.prevent_default();
            }
        })
    };
    bind_listener(&body, "click", open)?;
    Ok(())
}

/* ---------------- 导出弹窗 ---------------- */

fn export_json(doc: &Document) -> bool {
    doc.get_element_by_id("exportFormatJson")
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
        .map(|el| el.checked())
        .unwrap_or(false)
}

fn sync_export_form(doc: &Document) {
    let json = export_json(doc);
    if let Some(row) = doc.get_element_by_id("exportSanitizeRow") {
        if json {
            let _ = row.remove_attribute("hidden");
        } else {
            let _ = row.set_attribute("hidden", "");
        }
    }
    if let Some(hint) = doc.get_element_by_id("exportHint") {
        let _ = hint.set_text_content(Some(if json {
            "下载为 JSON；脱敏会隐藏标题、目录与 metadata。"
        } else {
            "下载为 Markdown 转录（用户 + 助手正文 + 工具摘要，不含思考）。"
        }));
    }
}

/// 文件名与 JS 版 `safeName` 同口径：只留字母数字与 `_`、`-`，最长 60 字符。
fn safe_name(text: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').chars().take(60).collect()
}

fn download_text(doc: &Document, name: &str, text: &str) {
    let parts = js_sys::Array::new();
    parts.push(&JsValue::from_str(text));
    let Ok(blob) = web_sys::Blob::new_with_str_sequence(&parts) else {
        return;
    };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else {
        return;
    };
    let Ok(link) = doc.create_element("a") else {
        return;
    };
    let _ = link.set_attribute("href", &url);
    let _ = link.set_attribute("download", name);
    let _ = link.set_attribute("hidden", "");
    if let Some(body) = doc.body() {
        let _ = body.append_child(&link);
    }
    if let Some(link) = link.dyn_ref::<HtmlElement>() {
        link.click();
    }
    link.remove();
    if let Some(win) = web_sys::window() {
        let url = url.clone();
        timeout_once(&win, 4000, move || {
            let _ = web_sys::Url::revoke_object_url(&url);
        });
    }
}

fn open_export(doc: &Document) {
    set_checked(doc, "exportFormatMarkdown", true);
    set_checked(doc, "exportFormatJson", false);
    set_checked(doc, "exportSanitize", true);
    if let Some(err) = doc.get_element_by_id("exportErr") {
        let _ = err.set_text_content(Some(""));
        let _ = err.set_attribute("hidden", "");
    }
    sync_export_form(doc);
    if let Some(dlg) = doc
        .get_element_by_id("dlgExport")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    {
        if !dlg.open() {
            let _ = dlg.show_modal();
        }
    }
}

fn show_export_error(doc: &Document, text: &str) {
    if let Some(err) = doc.get_element_by_id("exportErr") {
        let _ = err.set_text_content(Some(text));
        let _ = err.remove_attribute("hidden");
    }
}

fn submit_export(win: &Window, doc: &Document, busy: &Rc<Cell<bool>>) {
    let session = current_session(doc);
    if session.is_empty() {
        return;
    }
    if busy.replace(true) {
        return;
    }
    if let Some(err) = doc.get_element_by_id("exportErr") {
        let _ = err.set_text_content(Some(""));
        let _ = err.set_attribute("hidden", "");
    }
    let json = export_json(doc);
    let sanitize = json
        && doc
            .get_element_by_id("exportSanitize")
            .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
            .map(|el| el.checked())
            .unwrap_or(true);
    if let Some(btn) = doc.get_element_by_id("exportOk") {
        let _ = btn.set_text_content(Some("导出中…"));
        let _ = btn.set_attribute("disabled", "");
    }
    let title = doc
        .get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-title"))
        .unwrap_or_default();
    let win = win.clone();
    let doc = doc.clone();
    let busy = busy.clone();
    let gen = epoch();
    wasm_bindgen_futures::spawn_local(async move {
        let url = if json {
            format!(
                "/s/{session}/export.json{}",
                if sanitize { "" } else { "?raw=1" }
            )
        } else {
            format!("/s/{session}/export.md")
        };
        let fetched = fetch_get(&win, &url).await;
        if epoch() != gen || current_session(&doc) != session {
            return;
        }
        busy.set(false);
        if let Some(btn) = doc.get_element_by_id("exportOk") {
            let _ = btn.set_text_content(Some("导出"));
            let _ = btn.remove_attribute("disabled");
        }
        let Some((status, body)) = fetched else {
            show_export_error(&doc, "导出失败：网络错误");
            return;
        };
        if status != 200 {
            show_export_error(&doc, &format!("导出失败：HTTP {status}"));
            return;
        }
        if body.trim().is_empty() {
            show_export_error(&doc, "这个会话还没有可导出的正文");
            return;
        }
        let stem = safe_name(&title);
        let name = if json {
            if sanitize {
                format!("{session}.json")
            } else {
                format!("{}-{session}.json", if stem.is_empty() { "session" } else { &stem })
            }
        } else {
            format!(
                "{}-{session}.md",
                if stem.is_empty() { "session" } else { &stem }
            )
        };
        download_text(&doc, &name, &body);
        if let Some(dlg) = doc
            .get_element_by_id("dlgExport")
            .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
        {
            let _ = dlg.close();
        }
        show_toast(&win, &doc, &format!("已导出 {name}"), "ok");
    });
}

fn setup_export(win: &Window, doc: &Document) -> Result<(), JsValue> {
    for id in ["exportFormatMarkdown", "exportFormatJson"] {
        let Some(input) = doc
            .get_element_by_id(id)
            .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
        else {
            continue;
        };
        let doc2 = doc.clone();
        let change = Closure::<dyn FnMut(Event)>::new(move |_ev: Event| {
            sync_export_form(&doc2);
        });
        bind_listener(&input, "change", change)?;
    }
    if let Some(btn) = doc.get_element_by_id("exportOk") {
        let win = win.clone();
        let doc = doc.clone();
        let busy = Rc::new(Cell::new(false));
        let click = Closure::<dyn FnMut(MouseEvent)>::new(move |_ev: MouseEvent| {
            submit_export(&win, &doc, &busy);
        });
        bind_listener(&btn, "click", click)?;
    }
    sync_export_form(doc);
    Ok(())
}

fn open_help(doc: &Document, push: bool) {
    let mut was_open = false;
    if let Some(dlg) = doc
        .get_element_by_id("dlgHelp")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    {
        was_open = dlg.open();
        if !was_open {
            let _ = dlg.show_modal();
        }
    }
    if push && !was_open {
        url_set_global("help", Some("1"), true);
    }
}

/* ---------------- 通用选择弹层：模型 / 智能体 / 分叉点 ---------------- */

fn pick_open(doc: &Document, kind: &str, title: &str, items: Vec<PickItem>, current: &str, filter: bool) {
    PICK_KIND.with(|k| *k.borrow_mut() = kind.to_string());
    PICK_ITEMS.with(|i| *i.borrow_mut() = items);
    PICK_QUERY.with(|q| q.borrow_mut().clear());
    PICK_CURRENT.with(|c| *c.borrow_mut() = current.to_string());
    PICK_AT.set(0);
    PICK_INIT.set(true);
    let Some(dlg) = doc
        .get_element_by_id("dlgPick")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    else {
        return;
    };
    if let Some(el) = doc.get_element_by_id("pickTitle") {
        let _ = el.set_text_content(Some(title));
    }
    if let Some(input) = doc
        .get_element_by_id("pickFilter")
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        let _ = input.set_value("");
        if filter {
            let _ = input.remove_attribute("hidden");
        } else {
            let _ = input.set_attribute("hidden", "");
        }
    }
    if !dlg.open() {
        let _ = dlg.show_modal();
    }
    render_picker(doc);
    if filter {
        if let Some(input) = doc.get_element_by_id("pickFilter") {
            if let Some(input) = input.dyn_ref::<HtmlElement>() {
                let _ = input.focus();
            }
        }
    }
}

fn pick_close(doc: &Document) {
    if let Some(dlg) = doc
        .get_element_by_id("dlgPick")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    {
        if dlg.open() {
            let _ = dlg.close();
        }
    }
    PICK_ITEMS.with(|i| i.borrow_mut().clear());
    PICK_FILTERED.with(|i| i.borrow_mut().clear());
    PICK_QUERY.with(|q| q.borrow_mut().clear());
}

fn pick_match(item: &PickItem, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    item.label.to_lowercase().contains(query)
        || item.sub.to_lowercase().contains(query)
        || item.group.to_lowercase().contains(query)
        || item.key.to_lowercase().contains(query)
}

fn render_picker(doc: &Document) {
    let Some(list) = doc.get_element_by_id("pickList") else {
        return;
    };
    let items = PICK_ITEMS.with(|i| i.borrow().clone());
    let query = PICK_QUERY.with(|q| q.borrow().to_lowercase());
    let filtered: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| pick_match(item, &query))
        .map(|(i, _)| i)
        .collect();
    if filtered.is_empty() {
        PICK_FILTERED.with(|i| i.borrow_mut().clear());
        let _ = list.set_inner_html("<div class=\"pick-empty\">没有匹配项</div>");
        return;
    }
    let mut at = PICK_AT.get().min(filtered.len() - 1);
    if PICK_INIT.replace(false) && query.is_empty() {
        // 打开时高亮当前值；之后上下移动不再被它拉回。
        let current = PICK_CURRENT.with(|c| c.borrow().clone());
        if let Some(pos) = filtered
            .iter()
            .position(|idx| items[*idx].key == current)
        {
            at = pos;
        }
    }
    PICK_AT.set(at);
    let mut html = String::new();
    let mut last_group = String::new();
    for (pos, idx) in filtered.iter().enumerate() {
        let item = &items[*idx];
        if !item.group.is_empty() && item.group != last_group {
            html.push_str(&format!(
                "<div class=\"pick-group\">{}</div>",
                escape_html(&item.group)
            ));
            last_group = item.group.clone();
        }
        html.push_str(&format!(
            "<div class=\"pick-item{}{}\" role=\"option\" data-i=\"{}\" aria-selected=\"{}\"{}>\
             <span class=\"pick-label\">{}</span>{}</div>",
            if pos == at { " active" } else { "" },
            if item.disabled { " disabled" } else { "" },
            pos,
            if pos == at { "true" } else { "false" },
            if item.disabled {
                " aria-disabled=\"true\""
            } else {
                ""
            },
            escape_html(&item.label),
            if item.sub.is_empty() {
                String::new()
            } else {
                format!("<span class=\"pick-sub\">{}</span>", escape_html(&item.sub))
            }
        ));
    }
    PICK_FILTERED.with(|i| *i.borrow_mut() = filtered);
    let _ = list.set_inner_html(&html);
    if let Ok(Some(active)) = list.query_selector(".pick-item.active") {
        active.scroll_into_view_with_bool(false);
    }
}

fn pick_move(doc: &Document, delta: isize) {
    let n = PICK_FILTERED.with(|i| i.borrow().len());
    if n == 0 {
        return;
    }
    let at = PICK_AT.get();
    let next = if delta < 0 {
        (at + n - 1) % n
    } else {
        (at + 1) % n
    };
    PICK_AT.set(next);
    render_picker(doc);
}

fn pick_accept(win: &Window, doc: &Document) {
    let at = PICK_AT.get();
    let Some(idx) = PICK_FILTERED.with(|i| i.borrow().get(at).copied()) else {
        return;
    };
    let Some(item) = PICK_ITEMS.with(|i| i.borrow().get(idx).cloned()) else {
        return;
    };
    if item.disabled {
        return;
    }
    let kind = PICK_KIND.with(|k| k.borrow().clone());
    match kind.as_str() {
        "model" => {
            let variants: Vec<&str> = item.variants.split_whitespace().collect();
            if variants.is_empty() {
                pick_close(doc);
                apply_model_selection(win, doc, &item.key, "");
                return;
            }
            PICK_MODEL.with(|m| *m.borrow_mut() = item.key.clone());
            let current = if item.key.is_empty() {
                String::new()
            } else {
                doc.get_element_by_id("variantSel")
                    .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
                    .map(|sel| sel.value())
                    .unwrap_or_default()
            };
            let mut items = vec![PickItem {
                key: String::new(),
                label: "默认".to_string(),
                sub: String::new(),
                group: String::new(),
                disabled: false,
                variants: String::new(),
            }];
            for variant in variants {
                items.push(PickItem {
                    key: variant.to_string(),
                    label: variant.to_string(),
                    sub: String::new(),
                    group: String::new(),
                    disabled: false,
                    variants: String::new(),
                });
            }
            let title = format!("选择变体 · {}", item.label);
            pick_open(doc, "variant", &title, items, &current, false);
        }
        "variant" => {
            let model = PICK_MODEL.with(|m| m.borrow().clone());
            pick_close(doc);
            apply_model_selection(win, doc, &model, &item.key);
        }
        "agent" => {
            pick_close(doc);
            if let Some(select) = doc
                .get_element_by_id("agentSel")
                .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
            {
                let _ = select.set_value(&item.key);
            }
            if let Some(form) = doc
                .query_selector("form.agentctl")
                .ok()
                .flatten()
                .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
            {
                apply_control(win, doc, &form, format!("已切换到智能体 {}", item.label));
            }
        }
        "fork" => {
            pick_close(doc);
            fork_session(win, doc, &current_session(doc), &item.key, true);
        }
        "session" | "subagent" => {
            pick_close(doc);
            if item.key == current_session(doc) {
                return;
            }
            let href = merge_layout(win, &format!("/s/{}", item.key));
            go(win.clone(), doc.clone(), href, true);
        }
        "timeline" => {
            pick_close(doc);
            let session = current_session(doc);
            jump_to_message(win, doc, &session, &item.key);
        }
        "skill" => {
            pick_close(doc);
            let session = current_session(doc);
            insert_skill(win, doc, &session, &item.key, &item.label);
        }
        _ => pick_close(doc),
    }
}

fn apply_model_selection(win: &Window, doc: &Document, model: &str, variant: &str) {
    if let Some(select) = doc
        .get_element_by_id("modelSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    {
        let _ = select.set_value(model);
        rebuild_variants(doc, &select);
    }
    if let Some(select) = doc
        .get_element_by_id("variantSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    {
        let _ = select.set_value(variant);
    }
    if let Some(form) = doc
        .query_selector("form.modelctl")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
    {
        apply_control(win, doc, &form, model_message(doc));
    }
}

fn select_options(select: &HtmlSelectElement) -> Vec<HtmlOptionElement> {
    let mut out = Vec::new();
    let Ok(list) = select.query_selector_all("option") else {
        return out;
    };
    for i in 0..list.length() {
        if let Some(option) = list.item(i).and_then(|el| el.dyn_into::<HtmlOptionElement>().ok()) {
            out.push(option);
        }
    }
    out
}

fn open_model_picker(doc: &Document) {
    let Some(select) = doc
        .get_element_by_id("modelSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    else {
        return;
    };
    let current = select.value();
    let mut items = Vec::new();
    for option in select_options(&select) {
        let key = option.value();
        if key.is_empty() {
            continue;
        }
        let group = option
            .parent_element()
            .filter(|el| el.tag_name().eq_ignore_ascii_case("optgroup"))
            .and_then(|el| el.get_attribute("label"))
            .unwrap_or_default();
        items.push(PickItem {
            label: option.text().trim().to_string(),
            sub: key.clone(),
            group,
            disabled: option.disabled(),
            variants: option.get_attribute("data-variants").unwrap_or_default(),
            key,
        });
    }
    pick_open(doc, "model", "选择模型", items, &current, true);
}

fn open_agent_picker(doc: &Document) {
    let Some(select) = doc
        .get_element_by_id("agentSel")
        .and_then(|el| el.dyn_into::<HtmlSelectElement>().ok())
    else {
        return;
    };
    let current = select.value();
    let mut items = Vec::new();
    for option in select_options(&select) {
        let key = option.value();
        if key.is_empty() {
            continue;
        }
        items.push(PickItem {
            label: option.text().trim().to_string(),
            sub: key.clone(),
            group: String::new(),
            disabled: option.disabled(),
            variants: String::new(),
            key,
        });
    }
    pick_open(doc, "agent", "选择智能体", items, &current, false);
}

fn user_message_label(el: &Element) -> String {
    let text = el
        .query_selector(".content")
        .ok()
        .flatten()
        .and_then(|c| c.text_content())
        .or_else(|| el.text_content())
        .unwrap_or_default();
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = collapsed.chars().take(80).collect();
    if collapsed.chars().count() > 80 {
        out.push('…');
    }
    if out.is_empty() {
        "(空消息)".to_string()
    } else {
        out
    }
}

fn open_fork_picker(doc: &Document) {
    let mut items = vec![PickItem {
        key: String::new(),
        label: "完整会话".to_string(),
        sub: "从末尾分叉".to_string(),
        group: String::new(),
        disabled: false,
        variants: String::new(),
    }];
    let mut users = Vec::new();
    if let Ok(list) = doc.query_selector_all("article.msg.user") {
        for i in 0..list.length() {
            let Some(el) = list.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            let key = el.id();
            if key.is_empty() {
                continue;
            }
            users.push(PickItem {
                key,
                label: user_message_label(&el),
                sub: String::new(),
                group: String::new(),
                disabled: false,
                variants: String::new(),
            });
        }
    }
    users.reverse();
    items.extend(users);
    pick_open(doc, "fork", "分叉会话", items, "", true);
}

/// 路径末尾一段，用作会话 / 目录的短标签。
fn dir_base(dir: &str) -> String {
    dir.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string()
}

/// epoch 毫秒 → 本地 HH:MM；与 JS 版 `fmtClock` 的显示粒度一致。
fn clock_text(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let date = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!("{:02}:{:02}", date.get_hours(), date.get_minutes())
}

/// epoch 毫秒 → 相对时刻；与 JS 版 `rel` 的分档一致。
fn rel_text(ms: u64) -> String {
    if ms == 0 {
        return String::new();
    }
    let now = js_sys::Date::now();
    let diff = now - ms as f64;
    if diff < 0.0 {
        return "刚刚".to_string();
    }
    let seconds = (diff / 1000.0).floor();
    if seconds < 60.0 {
        return format!("{} 秒前", seconds as u64);
    }
    let minutes = (seconds / 60.0).floor();
    if minutes < 60.0 {
        return format!("{} 分钟前", minutes as u64);
    }
    let hours = (minutes / 60.0).floor();
    if hours < 24.0 {
        return format!("{} 小时前", hours as u64);
    }
    let days = (hours / 24.0).floor();
    if days < 30.0 {
        return format!("{} 天前", days as u64);
    }
    let date = js_sys::Date::new(&JsValue::from_f64(ms as f64));
    format!(
        "{}/{}/{}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date()
    )
}

fn open_session_picker(win: &Window, doc: &Document) {
    let current = current_session(doc);
    let mut items = Vec::new();
    if let Ok(list) = doc.query_selector_all("#listpane tr[data-id]") {
        for i in 0..list.length() {
            let Some(el) = list.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            let key = el.get_attribute("data-id").unwrap_or_default();
            if key.is_empty() {
                continue;
            }
            let mut title = el
                .get_attribute("data-title")
                .unwrap_or_default()
                .trim()
                .to_string();
            if title.is_empty() {
                title = "(无标题)".to_string();
            }
            let updated = el
                .query_selector("td.upd")
                .ok()
                .flatten()
                .and_then(|cell| cell.text_content())
                .unwrap_or_default()
                .trim()
                .to_string();
            let dir = dir_base(&el.get_attribute("data-dir").unwrap_or_default());
            let sub = [dir, updated]
                .iter()
                .filter(|part| !part.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" · ");
            items.push(PickItem {
                key,
                label: title,
                sub,
                group: String::new(),
                disabled: false,
                variants: String::new(),
            });
        }
    }
    if items.is_empty() {
        show_toast(win, doc, "左栏没有可切换的会话", "warn");
        return;
    }
    pick_open(doc, "session", "切换会话", items, &current, true);
}

fn open_timeline_picker(win: &Window, doc: &Document) {
    let mut items = Vec::new();
    if let Ok(list) = doc.query_selector_all("#messages article.msg.user") {
        for i in 0..list.length() {
            let Some(el) = list.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            let key = el.id();
            if key.is_empty() {
                continue;
            }
            let created = el
                .get_attribute("data-created")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            items.push(PickItem {
                key,
                label: user_message_label(&el),
                sub: clock_text(created),
                group: String::new(),
                disabled: false,
                variants: String::new(),
            });
        }
    }
    items.reverse();
    if items.is_empty() {
        show_toast(win, doc, "这个会话还没有用户消息", "warn");
        return;
    }
    pick_open(doc, "timeline", "时间线", items, "", true);
}

fn open_subagent_picker(win: &Window, doc: &Document, session: &str) {
    if session.is_empty() {
        return;
    }
    let win = win.clone();
    let doc = doc.clone();
    let session = session.to_string();
    let gen = epoch();
    wasm_bindgen_futures::spawn_local(async move {
        let url = format!("/api/session?parentID={session}&limit=200");
        let Some((status, body)) = fetch_get(&win, &url).await else {
            show_toast(&win, &doc, "子会话列表拉取失败：网络错误", "bad");
            return;
        };
        if epoch() != gen {
            return;
        }
        if status != 200 {
            show_toast(&win, &doc, "子会话列表拉取失败", "bad");
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
            show_toast(&win, &doc, "子会话列表解析失败", "bad");
            return;
        };
        let mut items = Vec::new();
        if let Some(list) = value.get("data").and_then(|v| v.as_array()) {
            for item in list {
                if item.get("parentID").and_then(|v| v.as_str()) != Some(session.as_str()) {
                    continue;
                }
                let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or("(无标题)")
                    .to_string();
                let updated = item
                    .get("time")
                    .and_then(|v| v.get("updated"))
                    .and_then(|v| v.as_u64())
                    .map(rel_text)
                    .unwrap_or_default();
                let busy = item
                    .get("time")
                    .and_then(|v| v.get("busy"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let idle = item
                    .get("time")
                    .and_then(|v| v.get("idle"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
                let status = if busy > idle { "运行中" } else { "" };
                let sub = [status, updated.as_str()]
                    .iter()
                    .filter(|part| !part.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" · ");
                items.push(PickItem {
                    key: id.to_string(),
                    label: title,
                    sub,
                    group: String::new(),
                    disabled: false,
                    variants: String::new(),
                });
            }
        }
        if items.is_empty() {
            show_toast(&win, &doc, "当前会话没有子会话", "warn");
            return;
        }
        pick_open(&doc, "subagent", "子会话", items, &session, true);
    });
}

fn open_skill_picker(win: &Window, doc: &Document, dir: &str) {
    let win = win.clone();
    let doc = doc.clone();
    let dir = dir.to_string();
    let gen = epoch();
    wasm_bindgen_futures::spawn_local(async move {
        let encoded = js_sys::encode_uri_component(&dir)
            .as_string()
            .unwrap_or_default();
        let url = if dir.is_empty() {
            "/api/skill".to_string()
        } else {
            format!("/api/skill?location%5Bdirectory%5D={encoded}")
        };
        let Some((status, body)) = fetch_get(&win, &url).await else {
            show_toast(&win, &doc, "加载技能失败：网络错误", "bad");
            return;
        };
        if epoch() != gen {
            return;
        }
        if status != 200 {
            show_toast(&win, &doc, "加载技能失败", "bad");
            return;
        }
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
            show_toast(&win, &doc, "技能列表解析失败", "bad");
            return;
        };
        let mut items = Vec::new();
        if let Some(list) = value.get("data").and_then(|v| v.as_array()) {
            for item in list {
                let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let name = item
                    .get("name")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(id);
                let sub = item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .unwrap_or(id)
                    .to_string();
                items.push(PickItem {
                    key: id.to_string(),
                    label: name.to_string(),
                    sub,
                    group: String::new(),
                    disabled: false,
                    variants: String::new(),
                });
            }
        }
        if items.is_empty() {
            show_toast(&win, &doc, "这个工程没有可用技能", "warn");
            return;
        }
        pick_open(&doc, "skill", "选择技能", items, "", true);
    });
}

/// 把选中的技能插到光标处；同一个技能已经在正文里就不重复插。
fn insert_skill(win: &Window, doc: &Document, session: &str, id: &str, name: &str) {
    if id.is_empty() {
        return;
    }
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        return;
    };
    let value = input.value();
    let hits = SKILL_HITS.with(|h| h.borrow().clone());
    if logic::mention_refs(&value, &hits).iter().any(|key| key == id) {
        show_toast(
            win,
            doc,
            &format!("技能已在正文里：{}", if name.is_empty() { id } else { name }),
            "warn",
        );
        return;
    }
    let len = utf16_len(&value);
    let caret = input.selection_start().ok().flatten().unwrap_or(len).min(len);
    let end = input.selection_end().ok().flatten().unwrap_or(caret).max(caret).min(len);
    let before = utf16_slice(&value, 0, caret);
    let after = utf16_slice(&value, end, len);
    let pad = if before
        .chars()
        .last()
        .map(|c| !c.is_whitespace())
        .unwrap_or(false)
    {
        " "
    } else {
        ""
    };
    let inserted = format!("{pad}@{id} ");
    let next = format!("{before}{inserted}{after}");
    let pos = caret + inserted.encode_utf16().count() as u32;
    input.set_value(&next);
    let _ = input.set_selection_range(pos, pos);
    SKILL_HITS.with(|h| {
        h.borrow_mut()
            .insert(id.to_string(), if name.is_empty() { id } else { name }.to_string());
    });
    save_draft(win, session, &next);
    resize_input(&input);
    repaint_attach(doc);
    let _ = input.focus();
}

/// 页内时间线：把目标消息滚到消息区顶端并退出跟随。
fn jump_to_message(win: &Window, doc: &Document, session: &str, id: &str) {
    let Some(box_el) = doc.get_element_by_id("messages") else {
        return;
    };
    let Some(el) = doc.get_element_by_id(id) else {
        show_toast(win, doc, "这条消息不在当前已加载的消息里", "warn");
        return;
    };
    if el.closest("#messages").ok().flatten().is_none() {
        show_toast(win, doc, "这条消息不在当前已加载的消息里", "warn");
        return;
    }
    let top = box_el.get_bounding_client_rect().top();
    let target = el.get_bounding_client_rect().top();
    let next = (box_el.scroll_top() as f64 + target - top).max(0.0);
    set_following(false);
    box_el.set_scroll_top(next.round() as i32);
    set_last_top(box_el.scroll_top() as f64);
    update_jump(doc.query_selector(".jump").ok().flatten().as_ref());
    save_scroll(win, &format!("ocs.scroll.{session}"), &box_el);
}

fn setup_picker(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(dlg) = doc
        .get_element_by_id("dlgPick")
        .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
    else {
        return Ok(());
    };
    if let Some(btn) = doc.get_element_by_id("pickClose") {
        let dlg = dlg.clone();
        let close = Closure::<dyn FnMut()>::new(move || {
            let _ = dlg.close();
        });
        let _ = bind_listener(&btn, "click", close);
    }
    if let Some(input) = doc
        .get_element_by_id("pickFilter")
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        let doc2 = doc.clone();
        let input2 = input.clone();
        let change = Closure::<dyn FnMut(Event)>::new(move |_ev: Event| {
            PICK_QUERY.with(|q| *q.borrow_mut() = input2.value().to_lowercase());
            PICK_AT.set(0);
            render_picker(&doc2);
        });
        bind_listener(&input, "input", change)?;
    }
    {
        let win = win.clone();
        let doc2 = doc.clone();
        let key = Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
            match ev.key().as_str() {
                "ArrowDown" => {
                    ev.prevent_default();
                    pick_move(&doc2, 1);
                }
                "ArrowUp" => {
                    ev.prevent_default();
                    pick_move(&doc2, -1);
                }
                "Enter" => {
                    ev.prevent_default();
                    pick_accept(&win, &doc2);
                }
                "Escape" => {
                    ev.prevent_default();
                    pick_close(&doc2);
                }
                _ => {}
            }
        });
        bind_listener(&dlg, "keydown", key)?;
    }
    {
        let win = win.clone();
        let doc2 = doc.clone();
        let dlg_el: Element = dlg.clone().into();
        let click = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let target = ev.target().and_then(|t| t.dyn_into::<Element>().ok());
            let Some(target) = target else {
                return;
            };
            if target == dlg_el {
                let _ = dlg_el.dyn_ref::<HtmlDialogElement>().map(|d| d.close());
                return;
            }
            let Ok(Some(item)) = target.closest(".pick-item") else {
                return;
            };
            let pos = item
                .get_attribute("data-i")
                .and_then(|v| v.parse::<usize>().ok());
            if let Some(pos) = pos {
                PICK_AT.set(pos);
                render_picker(&doc2);
                pick_accept(&win, &doc2);
            }
        });
        bind_listener(&dlg, "click", click)?;
    }
    Ok(())
}

/// 换页后补一条提示；`setup_toast` 会先处理地址栏里的 ok/err。
fn take_pending_toast() -> Option<(String, String)> {
    PENDING_TOAST.with(|t| t.borrow_mut().take())
}

fn refresh_page(win: &Window, doc: &Document) {
    let path = win.location().pathname().unwrap_or_default();
    let search = win.location().search().unwrap_or_default();
    let href = format!("{path}{search}");
    let seq = NAV_SEQ.with(|s| {
        let next = s.get() + 1;
        s.set(next);
        next
    });
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        match fetch_get(&w, &href).await {
            Some((200, text)) => apply_page(&w, &d, &href, &text, false, seq),
            _ => {
                let _ = w.location().reload();
            }
        }
    });
}

fn toggle_explore(win: &Window, doc: &Document) {
    let current = doc
        .get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-explore"))
        .unwrap_or_else(|| "1".to_string());
    let next = if current == "1" { "0" } else { "1" };
    let _ = write_cookie(
        doc,
        &format!("ocs_explore={next}; Path=/; SameSite=Lax; Max-Age=31536000"),
    );
    let message = if next == "1" {
        "已折叠探索工具组"
    } else {
        "探索工具已改为逐条显示"
    };
    PENDING_TOAST.with(|t| *t.borrow_mut() = Some((message.to_string(), "ok".to_string())));
    refresh_page(win, doc);
}

fn open_details_by_class(doc: &Document, selector: &str) -> bool {
    if let Ok(Some(el)) = doc.query_selector(selector) {
        let _ = el.set_attribute("open", "");
        el.scroll_into_view_with_bool(false);
        return true;
    }
    false
}

fn run_panel_command(win: &Window, doc: &Document, session: &str, name: &str) {
    let base = format!("/s/{session}");
    let submit_form = |selector: &str| {
        if let Ok(Some(form)) = doc.query_selector(selector) {
            if let Some(form) = form.dyn_ref::<HtmlFormElement>() {
                let _ = form.request_submit();
                return true;
            }
        }
        false
    };
    match name {
        "new" => newdlg::open_new(win, doc),
        "sessions" => open_session_picker(win, doc),
        "compact" | "undo" | "redo" => {
            if !submit_form(&format!("form[action=\"{base}/{name}\"]")) {
                show_toast(win, doc, "当前页面没有这个操作", "warn");
            }
        }
        "fork" => open_fork_picker(doc),
        "archive" => {
            if !submit_form(&format!("form[action=\"{base}/archive\"]"))
                && !submit_form(&format!("form[action=\"{base}/unarchive\"]"))
            {
                show_toast(win, doc, "当前页面没有这个操作", "warn");
            }
        }
        "rename" => {
            // 「更多」收在「会话信息」浮层里，先把外层展开，否则标题输入框不可见。
            open_details_by_class(doc, "details.info");
            open_details_by_class(doc, "details.more");
            if let Ok(Some(input)) = doc.query_selector("input[name=\"title\"]") {
                input.scroll_into_view_with_bool(false);
                if let Some(input) = input.dyn_ref::<HtmlElement>() {
                    let _ = input.focus();
                }
            } else {
                show_toast(win, doc, "当前页面没有这个操作", "warn");
            }
        }
        "delete" => {
            let selector = format!("a.danger[href=\"{base}/delete\"]");
            if let Ok(Some(link)) = doc.query_selector(&selector) {
                if let Some(link) = link.dyn_ref::<HtmlElement>() {
                    link.click();
                    return;
                }
            }
            let _ = win.location().set_href(&format!("{base}/delete"));
        }
        "diff" => {
            let _ = win.location().set_href(&format!("{base}/diff"));
        }
        "timeline" => open_timeline_picker(win, doc),
        "family" => {
            let _ = win.location().set_href(&format!("{base}/family"));
        }
        "subagents" => open_subagent_picker(win, doc, session),
        "parent" => {
            let parent = doc
                .get_element_by_id("ocsSession")
                .and_then(|el| el.get_attribute("data-parent"))
                .unwrap_or_default();
            if parent.is_empty() {
                show_toast(win, doc, "当前是顶层会话", "warn");
            } else {
                let href = merge_layout(win, &format!("/s/{parent}"));
                go(win.clone(), doc.clone(), href, true);
            }
        }
        "transcript" => {
            let _ = win.location().set_href(&format!("{base}/transcript"));
        }
        "export" => open_export(doc),
        "worktrees" => {
            let _ = win.location().set_href("/worktrees");
        }
        "status" => {
            let _ = win.location().set_href("/status");
        }
        "skills" => open_skill_picker(win, doc, &current_dir(doc)),
        "mcps" => {
            let _ = win.location().set_href("/mcps");
        }
        "tui" => {
            if !open_details_by_class(doc, "details.tui") {
                show_toast(win, doc, "当前页面没有这个操作", "warn");
            }
        }
        "interrupt" => {
            if let Ok(ev) = Event::new("ocs-interrupt") {
                let _ = win.dispatch_event(&ev);
            }
        }
        "copy" => {
            let win2 = win.clone();
            let doc2 = doc.clone();
            let url = format!("{base}/export.md?thinking=hide&tools=hide");
            wasm_bindgen_futures::spawn_local(async move {
                match fetch_get(&win2, &url).await {
                    Some((200, text)) => copy_text(&win2, &doc2, text),
                    _ => show_toast(&win2, &doc2, "复制失败：读取转录失败", "bad"),
                }
            });
        }
        "copyid" => copy_text(win, doc, session.to_string()),
        "clear" => {
            clear_attachments(win, doc, session);
            clear_input(win, doc, session);
            MENTION_HITS.with(|h| h.borrow_mut().clear());
            drop_skill_hits(session);
        }
        "help" => open_help(doc, true),
        "exploration" => toggle_explore(win, doc),
        "models" => open_model_picker(doc),
        "agents" => open_agent_picker(doc),
        _ => {}
    }
}

fn parse_command(text: &str) -> Option<(String, String)> {
    let rest = text.trim().strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    let mut parts = rest.splitn(2, char::is_whitespace);
    let name = parts.next()?.to_string();
    if name.is_empty() {
        return None;
    }
    let args = parts.next().unwrap_or("").trim().to_string();
    Some((name, args))
}

fn execute_server_command(win: &Window, doc: &Document, session: &str, name: &str, args: &str) {
    let Some(form) = doc
        .query_selector("#sendform")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
    else {
        show_toast(win, doc, &format!("命令失败：/{name}"), "bad");
        return;
    };
    let Ok(data) = web_sys::FormData::new() else {
        show_toast(win, doc, &format!("命令失败：/{name}"), "bad");
        return;
    };
    let csrf = doc
        .get_element_by_id("ocsSession")
        .and_then(|el| el.get_attribute("data-csrf"))
        .unwrap_or_default();
    let path = win.location().pathname().unwrap_or_default();
    let search = win.location().search().unwrap_or_default();
    let next = format!("{path}{search}");
    for (key, value) in [
        ("csrf", csrf.as_str()),
        ("name", name),
        ("args", args),
        ("next", next.as_str()),
    ] {
        if data.append_with_str(key, value).is_err() {
            show_toast(win, doc, &format!("命令失败：/{name}"), "bad");
            return;
        }
    }
    if let Some(json) = mentions_json(args) {
        let _ = data.append_with_str("mentions", &json);
    }
    if let Some(files) = form
        .query_selector("input[type=file]")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
    {
        for file in collect_files(&files) {
            let blob: &web_sys::Blob = file.as_ref();
            let _ = data.append_with_blob_and_filename("files", blob, &file.name());
        }
    }

    let action = format!("/s/{session}/command");
    let gen = epoch();
    let win = win.clone();
    let doc = doc.clone();
    let session = session.to_string();
    let name = name.to_string();
    wasm_bindgen_futures::spawn_local(async move {
        let resp = post_form_data(&win, &action, data).await;
        if epoch() != gen || current_session(&doc) != session {
            // 已切走页面或会话：旧请求的结果不能写进新页面。
            return;
        }
        let Some(resp) = resp else {
            show_toast(&win, &doc, &format!("命令失败：/{name}"), "bad");
            return;
        };
        let url = web_sys::Url::new(&resp.url()).ok();
        let err = url
            .as_ref()
            .and_then(|u| u.search_params().get("err"))
            .filter(|text| !text.is_empty());
        let ok = url
            .as_ref()
            .and_then(|u| u.search_params().get("ok"))
            .filter(|text| !text.is_empty());
        if !resp.ok() || err.is_some() {
            show_toast(
                &win,
                &doc,
                err.as_deref().unwrap_or(&format!("命令失败：/{name}")),
                "bad",
            );
            return;
        }
        clear_input(&win, &doc, &session);
        clear_attachments(&win, &doc, &session);
        MENTION_HITS.with(|h| h.borrow_mut().clear());
        drop_skill_hits(&session);
        repaint_attach(&doc);
        show_toast(
            &win,
            &doc,
            ok.as_deref().unwrap_or(&format!("已执行 /{name}")),
            "ok",
        );
        trigger_live();
    });
}

/// 面板可见时优先消费的键；返回 true 表示这一下已经处理。
fn command_key(ev: &KeyboardEvent, win: &Window, doc: &Document, session: &str) -> bool {
    if !CMD_OPEN.with(|c| c.get()) {
        return false;
    }
    let items = CMD_ITEMS.with(|i| i.borrow().clone());
    if items.is_empty() {
        if ev.key() == "Escape" {
            ev.prevent_default();
            close_commands(doc);
            return true;
        }
        return false;
    }
    let n = items.len();
    match ev.key().as_str() {
        "ArrowDown" => {
            CMD_AT.with(|a| a.set((a.get() + 1) % n));
            render_commands(doc);
            true
        }
        "ArrowUp" => {
            CMD_AT.with(|a| a.set((a.get() + n - 1) % n));
            render_commands(doc);
            true
        }
        "Enter" | "Tab" => {
            ev.prevent_default();
            let at = CMD_AT.with(|a| a.get());
            let Some(item) = items.get(at) else {
                return true;
            };
            let whole = doc
                .get_element_by_id("input")
                .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
                .map(|el| el.value().trim().to_string())
                .unwrap_or_default();
            let exact = whole == format!("/{}", item.name);
            let run = ev.key() == "Enter"
                && (exact || command_should_execute(doc, at, true));
            if run {
                let name = item.name.clone();
                let panel = item.panel;
                let text = doc
                    .get_element_by_id("input")
                    .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
                    .map(|el| el.value())
                    .unwrap_or_default();
                close_commands(doc);
                record_history(win, session, &text);
                clear_input(win, doc, session);
                if panel {
                    run_panel_command(win, doc, session, &name);
                    drop_skill_hits(session);
                } else {
                    execute_server_command(win, doc, session, &name, "");
                }
            } else {
                accept_command(win, doc, at);
            }
            true
        }
        "Escape" => {
            ev.prevent_default();
            close_commands(doc);
            true
        }
        _ => false,
    }
}

fn setup_palette(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    prefetch_commands(win, doc);

    // 页脚提示是手机上的入口（没有 Ctrl 键）。
    if let Some(hint) = doc.get_element_by_id("cmdHint") {
        let win = win.clone();
        let doc = doc.clone();
        let click = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            if doc
                .query_selector("dialog[open]")
                .ok()
                .flatten()
                .is_some()
            {
                return;
            }
            if let Some(input) = doc
                .get_element_by_id("input")
                .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
            {
                let _ = input.focus();
            }
            open_commands(&win, &doc, true);
            if commands_visible(&doc) && !url_flag(&win, "cmd") {
                url_set(&win, "cmd", Some("1"), true);
            }
        });
        bind_listener(&hint, "click", click)?;
    }

    if let Some(box_el) = doc.get_element_by_id("cmds") {
        let down = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if target.closest(".cmd-item").ok().flatten().is_some() {
                // 别让点击把焦点从输入框拿走。
                ev.prevent_default();
            }
        });
        bind_listener(&box_el, "mousedown", down)?;

        let win = win.clone();
        let doc = doc.clone();
        let session = session.to_string();
        let click = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let Some(item) = target.closest(".cmd-item").ok().flatten() else {
                return;
            };
            let Some(idx) = item
                .get_attribute("data-i")
                .and_then(|v| v.parse::<usize>().ok())
            else {
                return;
            };
            ev.prevent_default();
            if command_should_execute(&doc, idx, false) {
                let name = CMD_ITEMS
                    .with(|i| i.borrow().get(idx).map(|c| c.name.clone()))
                    .unwrap_or_default();
                let text = doc
                    .get_element_by_id("input")
                    .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
                    .map(|el| el.value())
                    .unwrap_or_default();
                close_commands(&doc);
                record_history(&win, &session, &text);
                clear_input(&win, &doc, &session);
                if !name.is_empty() {
                    run_panel_command(&win, &doc, &session, &name);
                    drop_skill_hits(&session);
                }
            } else {
                accept_command(&win, &doc, idx);
            }
        });
        bind_listener(&box_el, "click", click)?;
    }

    if let Some(close) = doc.get_element_by_id("helpClose") {
        let doc = doc.clone();
        let click = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            if let Some(dlg) = doc
                .get_element_by_id("dlgHelp")
                .and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
            {
                dlg.close();
            }
        });
        bind_listener(&close, "click", click)?;
    }
    // Esc 或「关闭」都走 dialog 的 close 事件：撤掉地址栏里的 help，刷新不再弹出。
    if let Some(dlg) = doc.get_element_by_id("dlgHelp") {
        let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            url_set_global("help", None, false);
        });
        bind_listener(&dlg, "close", cb)?;
    }
    Ok(())
}

/// 生成客户端待发送消息标识：`msg_` + 毫秒时间 + 递增序号，符合上游 ID 字符集。
fn next_pending_id() -> String {
    let seq = PENDING_SEQ.with(|n| {
        let next = n.get() + 1;
        n.set(next);
        next
    });
    format!("msg_ocs_{}_{seq}", js_sys::Date::now() as u64)
}

/// 待发送气泡：按下发送后先画出来，等真实消息到达再退场。
fn append_pending(doc: &Document, pending_id: &str, text: &str, files: usize) -> Option<Element> {
    let list = doc.get_element_by_id("msgList")?;
    if let Ok(Some(empty)) = list.query_selector(".muted.empty") {
        empty.remove();
    }
    let el = doc.create_element("article").ok()?;
    let _ = el.set_id(&format!("pending_{}", pending_id.trim_start_matches("msg_")));
    let _ = el.set_attribute("data-pending-id", pending_id);
    let _ = el.set_class_name("msg user pending-send");
    let _ = el.set_attribute("data-h", "pending");
    let mut html = String::from(
        "<div class=\"turn-head\"><span class=\"marker\">❯</span><span class=\"who\">你</span><span class=\"live-tag\">发送中</span></div>",
    );
    if !text.is_empty() {
        html.push_str(&format!("<div class=\"content\">{}</div>", escape_html(text)));
    }
    if files > 0 {
        html.push_str(&format!(
            "<div class=\"atts\"><span class=\"muted\">{files} 个附件发送中…</span></div>"
        ));
    }
    let _ = el.set_inner_html(&html);
    let node: &web_sys::Node = el.unchecked_ref();
    list.append_child(node).ok()?;
    Some(el)
}

fn remove_pending(el: &Element) {
    if el.parent_node().is_some() {
        el.remove();
    }
}

/// 成功响应后留一点时间给 live 刷新；真实消息到了由 apply_live 摘掉气泡。
fn schedule_pending_cleanup(win: &Window, el: Element) {
    timeout_once(win, 6000, move || {
        if el.parent_node().is_some() {
            el.remove();
        }
    });
}

fn paint_send_busy(button: Option<&Element>, busy: bool) {
    let Some(button) = button else {
        return;
    };
    if !button.has_attribute("data-label") {
        let label = button.text_content().unwrap_or_else(|| "发送".to_string());
        let _ = button.set_attribute("data-label", &label);
    }
    let node: &web_sys::Node = button.unchecked_ref();
    if busy {
        let _ = button.set_attribute("disabled", "");
        node.set_text_content(Some("发送中…"));
    } else {
        let _ = button.remove_attribute("disabled");
        let label = button
            .get_attribute("data-label")
            .unwrap_or_else(|| "发送".to_string());
        node.set_text_content(Some(&label));
    }
}

fn restore_send(
    win: &Window,
    doc: &Document,
    session: &str,
    raw: &str,
    pending: Option<&Element>,
) {
    if let Some(el) = pending {
        remove_pending(el);
    }
    let Some(input) = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
    else {
        return;
    };
    // 请求期间用户又敲了新内容就保留新内容，旧正文还能从输入历史取回。
    if !input.value().is_empty() {
        return;
    }
    input.set_value(raw);
    resize_input(&input);
    let end = utf16_len(raw);
    let _ = input.set_selection_range(end, end);
    let _ = input.focus();
    save_draft(win, session, raw);
    repaint_attach(doc);
}

/// 发送正文：先清输入框、画待发送气泡，再在后台提交整份表单。
/// 不再整页跳转，提交期间页面、滚动位置和附件状态都留着。
fn send_message(
    win: &Window,
    doc: &Document,
    session: &str,
    form: &HtmlFormElement,
    input: &HtmlTextAreaElement,
    busy: &Rc<Cell<bool>>,
) {
    if busy.get() {
        return;
    }
    let raw = input.value();
    let file_input = form
        .query_selector("input[type=file]")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok());
    let file_count = file_input
        .as_ref()
        .map(|el| collect_files(el).len())
        .unwrap_or(0);
    if raw.trim().is_empty() && file_count == 0 {
        return;
    }
    let action = form.get_attribute("action").unwrap_or_default();
    // FormData 是快照：隐藏字段挂上取完就摘掉，失败回填时表单保持原样。
    let pending_id = next_pending_id();
    let msg_field = attach_msg_id(doc, form, &pending_id);
    let mention_field = attach_mentions(doc, form, &raw);
    let skill_fields = attach_skills(doc, form, &raw);
    let data = match web_sys::FormData::new_with_form(form) {
        Ok(data) => data,
        Err(_) => {
            if let Some(el) = msg_field {
                el.remove();
            }
            if let Some(el) = mention_field {
                el.remove();
            }
            for el in skill_fields {
                el.remove();
            }
            return;
        }
    };
    if let Some(el) = msg_field {
        el.remove();
    }
    if let Some(el) = mention_field {
        el.remove();
    }
    for el in skill_fields {
        el.remove();
    }
    busy.set(true);
    let pending = append_pending(doc, &pending_id, &raw, file_count);
    clear_input(win, doc, session);
    jump_to_latest(doc);
    let button = form.query_selector(".send-btn").ok().flatten();
    paint_send_busy(button.as_ref(), true);

    let gen = epoch();
    let win = win.clone();
    let doc = doc.clone();
    let session = session.to_string();
    let busy = busy.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let resp = post_form_data(&win, &action, data).await;
        if epoch() != gen || current_session(&doc) != session {
            // 已切走页面或会话：旧响应不能再改当前页面。
            return;
        }
        busy.set(false);
        paint_send_busy(button.as_ref(), false);
        let Some(resp) = resp else {
            restore_send(&win, &doc, &session, &raw, pending.as_ref());
            show_toast(&win, &doc, "发送失败：网络错误", "bad");
            return;
        };
        let url = web_sys::Url::new(&resp.url()).ok();
        let err = url
            .as_ref()
            .and_then(|u| u.search_params().get("err"))
            .filter(|text| !text.is_empty());
        let ok = url
            .as_ref()
            .and_then(|u| u.search_params().get("ok"))
            .filter(|text| !text.is_empty());
        let mid = url
            .as_ref()
            .and_then(|u| u.search_params().get("mid"))
            .filter(|text| !text.is_empty());
        if !resp.ok() || err.is_some() {
            restore_send(&win, &doc, &session, &raw, pending.as_ref());
            show_toast(
                &win,
                &doc,
                err.as_deref().unwrap_or("发送失败，请重试"),
                "bad",
            );
            return;
        }
        clear_attachments(&win, &doc, &session);
        // 正文已消费：未确认的引用记录也作废，避免之后重打同一段文字又悄悄带上文件。
        MENTION_HITS.with(|h| h.borrow_mut().clear());
        drop_skill_hits(&session);
        repaint_attach(&doc);
        let queued = ok
            .as_deref()
            .map(|text| text.starts_with("已排队"))
            .unwrap_or(false);
        // 排队消息会出现在待发送队列里，气泡立刻退场；普通发送等真实消息到达。
        if queued {
            if let Some(el) = pending {
                remove_pending(&el);
            }
        } else if let Some(el) = pending {
            // 服务端返回的实际消息 ID 与本地不同时，先更新到气泡上；
            // 若真实消息已经先到并渲染进 DOM，就直接摘掉气泡。
            let mut target = pending_id;
            if let Some(mid) = mid {
                if mid != target {
                    let _ = el.set_attribute("data-pending-id", &mid);
                    target = mid;
                }
            }
            if doc.get_element_by_id(&target).is_some() {
                remove_pending(&el);
            } else {
                schedule_pending_cleanup(&win, el);
            }
        }
        show_toast(&win, &doc, ok.as_deref().unwrap_or("已发送"), "ok");
        trigger_live();
    });
}

/// 会话页的撤销/重做表单：运行中拒绝，撤销前确认。
/// 命令面板的同名动作也走 `request_submit()`，同样会经过这里。
fn setup_action_guards(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    let base = format!("/s/{session}");
    let running = |doc: &Document| {
        doc.get_element_by_id("progress")
            .map(|el| !el.has_attribute("hidden"))
            .unwrap_or(false)
    };
    for (action, confirm_text, busy_text) in [
        (
            "undo",
            "撤销到最后一条用户消息？这会回退对话边界并还原该轮的文件改动。",
            "会话正在运行，先中断或等它结束再撤销",
        ),
        (
            "redo",
            "",
            "会话正在运行，先中断或等它结束再重做",
        ),
        (
            "archive",
            "归档后该会话默认从列表隐藏(仅本面板记录,OpenCode 本身不感知)。继续?",
            "",
        ),
    ] {
        let selector = format!("form[action=\"{base}/{action}\"]");
        let Some(form_el) = doc.query_selector(&selector).ok().flatten() else {
            continue;
        };
        let Ok(form) = form_el.dyn_into::<HtmlFormElement>() else {
            continue;
        };
        let win = win.clone();
        let doc = doc.clone();
        let form_for_submit = form.clone();
        let submit = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
            if !busy_text.is_empty() && running(&doc) {
                ev.prevent_default();
                show_toast(&win, &doc, busy_text, "warn");
                return;
            }
            if !confirm_text.is_empty()
                && !win.confirm_with_message(confirm_text).unwrap_or(false)
            {
                ev.prevent_default();
                return;
            }
            ev.prevent_default();
            // submit() 不再触发 submit 事件，避免和上面的拦截递归。
            let _ = form_for_submit.submit();
        });
        bind_listener(&form, "submit", submit)?;
    }
    Ok(())
}

fn setup_composer(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    let Some(input) = doc.get_element_by_id("input") else {
        return Ok(());
    };
    let input: HtmlTextAreaElement = input.dyn_into()?;
    load_history(win);
    // 无脚本时提示「点发送」；脚本就位后才承诺 Enter 行为。
    let _ = input.set_attribute(
        "placeholder",
        "输入消息,Enter 发送(Shift+Enter 换行);行首 / 打开命令面板",
    );

    let grow = {
        let input = input.clone();
        let win = win.clone();
        let doc = doc.clone();
        let session = session.to_string();
        Closure::<dyn FnMut()>::new(move || {
            resize_input(&input);
            // 历史浏览期间输入事件只来自用户改动：草稿仍保留浏览前的正文。
            if HIST_AT.with(|a| a.get()) >= 0 {
                let draft = HIST_DRAFT.with(|d| d.borrow().clone());
                save_draft(&win, &session, &draft);
            } else {
                save_draft(&win, &session, &input.value());
            }
            // 与 JS 版一致：继续打字就撤掉 Esc 中断的上膛，避免误触。
            if let Ok(ev) = Event::new("ocs-disarm") {
                let _ = win.dispatch_event(&ev);
            }
            open_commands(&win, &doc, false);
            if commands_visible(&doc) {
                close_mentions(&doc);
            } else {
                schedule_mentions(&win);
            }
            repaint_attach(&doc);
        })
    };
    bind_listener(&input, "input", grow)?;

    {
        // 用户拖动右下角 grip 改高度时记一笔，后续按键不再把它缩回去。
        // 浏览器只在用户拖动时派发 resize，程序改 style.height 不会触发。
        let input2 = input.clone();
        let on_resize = Closure::<dyn FnMut()>::new(move || {
            // 与 JS 版 inputUserH 同一口径：记内高，写回时按 border-box 补边框。
            INPUT_USER_H.with(|h| h.set(input2.client_height() as f64));
        });
        bind_listener(&input, "resize", on_resize)?;
    }

    let keys = {
        let input = input.clone();
        let win = win.clone();
        let doc = doc.clone();
        let session = session.to_string();
        Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
            if ev.is_composing() || ev.key_code() == 229 {
                return;
            }
            // Ctrl+C = 清空输入（有选区时留给浏览器复制）。
            if ev.ctrl_key()
                && !ev.meta_key()
                && !ev.alt_key()
                && !ev.shift_key()
                && ev.key().eq_ignore_ascii_case("c")
            {
                let start = input.selection_start().ok().flatten().unwrap_or(0);
                let end = input.selection_end().ok().flatten().unwrap_or(0);
                if !input.value().is_empty() && start == end {
                    ev.prevent_default();
                    clear_input(&win, &doc, &session);
                    return;
                }
            }
            if command_key(&ev, &win, &doc, &session) {
                return;
            }
            if mention_key(&ev, &win, &doc) {
                return;
            }
            if history_key(&input, &session, &ev) {
                return;
            }
            if ev.key() == "Tab"
                && !ev.shift_key()
                && !ev.alt_key()
                && !ev.ctrl_key()
                && !ev.meta_key()
            {
                ev.prevent_default();
                cycle_agent(&win, &doc);
                return;
            }
            if ev.key() == "Enter" && !ev.shift_key() {
                ev.prevent_default();
                record_history(&win, &session, &input.value());
                if let Some(form) = input.closest("form").ok().flatten() {
                    if let Some(form) = form.dyn_ref::<HtmlFormElement>() {
                        let _ = form.request_submit();
                    }
                }
            }
        })
    };
    bind_listener(&input, "keydown", keys)?;

    // 鼠标选择补全项：mousedown 里 preventDefault，焦点不离开输入框。
    if let Some(box_el) = doc.get_element_by_id("mentions") {
        let win = win.clone();
        let doc = doc.clone();
        let pick = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let Some(item) = target.closest(".mention-item").ok().flatten() else {
                return;
            };
            let Some(idx) = item
                .get_attribute("data-i")
                .and_then(|v| v.parse::<usize>().ok())
            else {
                return;
            };
            ev.prevent_default();
            accept_mention(&win, &doc, idx);
        });
        bind_listener(&box_el, "mousedown", pick)?;
    }

    // 正文就是一条已知命令时走命令通道；附件与 @ 引用随命令一起提交。
    if let Some(form) = input
        .closest("form")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlFormElement>().ok())
    {
        let win = win.clone();
        let doc = doc.clone();
        let input = input.clone();
        let session = session.to_string();
        let form_el = form.clone();
        let send_busy = Rc::new(Cell::new(false));
        let submit = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
            let text = input.value();
            record_history(&win, &session, &text);
            let Some((name, args)) = parse_command(&text) else {
                ev.prevent_default();
                send_message(&win, &doc, &session, &form_el, &input, &send_busy);
                return;
            };
            let items = merged_commands(&doc);
            let Some(item) = items
                .iter()
                .find(|c| c.name.eq_ignore_ascii_case(&name))
            else {
                // 未命中命令表：当普通消息发出去。
                ev.prevent_default();
                send_message(&win, &doc, &session, &form_el, &input, &send_busy);
                return;
            };
            ev.prevent_default();
            let panel = item.panel;
            let name = item.name.clone();
            clear_input(&win, &doc, &session);
            if panel {
                run_panel_command(&win, &doc, &session, &name);
                drop_skill_hits(&session);
            } else {
                execute_server_command(&win, &doc, &session, &name, &args);
            }
        });
        bind_listener(&form, "submit", submit)?;
    }
    Ok(())
}

fn setup_scroll(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    let Some(box_el) = doc.get_element_by_id("messages") else {
        return Ok(());
    };
    let jump = doc.query_selector(".jump").ok().flatten();
    let key = format!("ocs.scroll.{session}");

    let memo = session_get(win, &key).and_then(|s| parse_memo(&s));
    let hash_latest = win
        .location()
        .hash()
        .map(|h| h == "#latest")
        .unwrap_or(false);
    if scroll_to_bottom(memo.as_ref(), hash_latest) {
        pin_bottom(&box_el);
    } else {
        let memo = memo.expect("scroll_to_bottom 只在有锚点时为 false");
        set_following(false);
        apply_scroll_anchor(doc, &box_el, &memo);
        // 锚点落在最底部时仍算跟随，后续新消息继续贴底。
        set_following(is_near_bottom(&box_el));
        set_last_top(box_el.scroll_top() as f64);
    }
    update_jump(jump.as_ref());

    let last = Rc::new(Cell::new(0.0));
    // 窄屏滚到顶自动翻更旧一页（与 JS 版 autoLoadOlder 对齐）：整页导航后
    // 新页从底部起，天然不会立刻重触发；用户再往上翻顶可再翻一页。
    let older_fired = Rc::new(Cell::new(false));
    let on_scroll = {
        let box_el = box_el.clone();
        let jump = jump.clone();
        let win = win.clone();
        let key = key.clone();
        let last = last.clone();
        let doc = doc.clone();
        let older_fired = older_fired.clone();
        Closure::<dyn FnMut()>::new(move || {
            track_scroll(&box_el);
            update_jump(jump.as_ref());
            let top = box_el.scroll_top() as f64;
            if is_narrow(&win)
                && !older_fired.get()
                && top <= 120.0
                && box_el.scroll_height() as f64 > box_el.client_height() as f64
            {
                if let Some(href) = doc
                    .query_selector(".older-link")
                    .ok()
                    .flatten()
                    .and_then(|a| a.get_attribute("href"))
                {
                    older_fired.set(true);
                    // 带 #latest：新页落在更旧页的底部，正好衔接在刚才的边界处。
                    let target = if href.contains('#') {
                        href
                    } else {
                        format!("{href}#latest")
                    };
                    let _ = win.location().set_href(&target);
                }
            }
            let now = js_sys::Date::now();
            if now - last.get() < 200.0 {
                return;
            }
            last.set(now);
            save_scroll(&win, &key, &box_el);
        })
    };
    bind_listener(&box_el, "scroll", on_scroll)?;

    // 刷新/关页前兜底存一次；sessionStorage 是同步的，能赶上导航。
    // 换会话时同一事件由 go() 主动派发（旧页先存位置），换完这一代就不该再动。
    let gen = epoch();
    let on_hide = {
        let box_el = box_el.clone();
        let win = win.clone();
        let key = key.clone();
        Closure::<dyn FnMut()>::new(move || {
            if epoch() != gen {
                return;
            }
            save_scroll(&win, &key, &box_el);
        })
    };
    bind_listener(win, "pagehide", on_hide)?;

    // 图片/字体加载完高度会变：跟随中就重新贴底，否则把锚消息放回原处。
    let on_load = {
        let box_el = box_el.clone();
        let jump = jump.clone();
        let win = win.clone();
        let doc = doc.clone();
        let key = key.clone();
        Closure::<dyn FnMut()>::new(move || {
            if epoch() != gen {
                return;
            }
            if following() {
                pin_bottom(&box_el);
            } else if let Some(memo) = session_get(&win, &key).and_then(|s| parse_memo(&s)) {
                apply_scroll_anchor(&doc, &box_el, &memo);
            }
            update_jump(jump.as_ref());
        })
    };
    bind_listener(win, "load", on_load)?;
    Ok(())
}

fn is_near_bottom(box_el: &Element) -> bool {
    near_bottom(
        box_el.scroll_top() as f64,
        box_el.scroll_height() as f64,
        box_el.client_height() as f64,
    )
}

fn update_jump(jump: Option<&Element>) {
    let Some(jump) = jump else {
        return;
    };
    if following() {
        let _ = jump.set_attribute("hidden", "");
    } else {
        let _ = jump.remove_attribute("hidden");
    }
}

fn save_scroll(win: &Window, key: &str, box_el: &Element) {
    let memo = scroll_anchor(box_el);
    session_set(win, key, &format_memo(&memo));
}

fn setup_toast(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(toast) = doc.get_element_by_id("toast") else {
        return Ok(());
    };
    // 提示只应出现一次：把 ok/err/dead/drop 从地址栏去掉，刷新不会重复弹。
    let mut dead_text: Option<String> = None;
    if let Ok(href) = win.location().href() {
        if let Ok(url) = web_sys::Url::new(&href) {
            let params = url.search_params();
            // 整页导航到已删除的会话：服务端 303 回到列表页并带上提示语。
            // 左栏随后会被事件流整块重绘，服务端画的那条 banner 通常一闪就没，
            // 这里改用右上角提示条，与同文档切标签拿到 404 时的提示一致。
            if params.get("dead").is_some_and(|id| !id.is_empty()) {
                dead_text = Some(
                    params
                        .get("err")
                        .filter(|text| !text.is_empty())
                        .unwrap_or_else(|| "会话不存在，已关闭该标签。".to_string()),
                );
            }
            params.delete("ok");
            params.delete("err");
            params.delete("dead");
            params.delete("drop");
            if let Ok(history) = win.history() {
                let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&url.href()));
            }
        }
    }
    if let Some(text) = dead_text {
        // 同一条消息不要出现两次：有脚本时由提示条承担，无脚本时仍看 banner。
        if let Ok(flashes) = doc.query_selector_all("#listpane .flash") {
            for i in (0..flashes.length()).rev() {
                if let Some(node) = flashes.item(i) {
                    if let Some(parent) = node.parent_node() {
                        let _ = parent.remove_child(&node);
                    }
                }
            }
        }
        show_toast(win, doc, &text, "bad");
        return Ok(());
    }
    if toast.has_attribute("hidden") {
        return Ok(());
    }
    hide_toast_later(win, toast)?;
    Ok(())
}

fn toast_tick() -> u32 {
    TOAST_GEN.with(|g| {
        let next = g.get() + 1;
        g.set(next);
        next
    })
}

fn hide_toast_later(win: &Window, toast: Element) -> Result<(), JsValue> {
    let gen = toast_tick();
    timeout_once(win, 2600, move || {
        if TOAST_GEN.with(|g| g.get()) == gen {
            let _ = toast.set_attribute("hidden", "");
        }
    });
    Ok(())
}

/// 就地弹一次提示（切换智能体 / 模型成功时用），与页面加载时的服务端提示同一套样式。
fn show_toast(win: &Window, doc: &Document, text: &str, kind: &str) {
    let Some(toast) = doc.get_element_by_id("toast") else {
        return;
    };
    let _ = toast.set_class_name(kind);
    let _ = toast.set_attribute("role", if kind == "ok" { "status" } else { "alert" });
    let node: &web_sys::Node = toast.unchecked_ref();
    node.set_text_content(Some(text));
    let _ = toast.remove_attribute("hidden");
    let _ = hide_toast_later(win, toast);
}

/// 等待中的提示：停掉 CSS 退场动画并保持显示，直到被结果提示替换。
fn show_busy_toast(doc: &Document, text: &str) {
    let Some(toast) = doc.get_element_by_id("toast") else {
        return;
    };
    let _ = toast.set_class_name("warn busy");
    let _ = toast.set_attribute("role", "status");
    let node: &web_sys::Node = toast.unchecked_ref();
    node.set_text_content(Some(text));
    let _ = toast.remove_attribute("hidden");
    let _ = toast_tick();
}

/* ---------------- 会话页轮询：状态、进度条与消息重绘 ---------------- */

const LIVE_MS: i32 = 2500;
/// SSE 正常时 `/live` 兜底轮询的间隔；断线时恢复 2.5 秒。
const LIVE_HEALTHY_MS: f64 = 10_000.0;
/// SSE 推来增量时按这个间隔合并请求；2.5 秒的定时轮询继续兜底。
const LIVE_MIN_GAP_MS: f64 = 120.0;
/// 请求在飞超过这个时长就当作已经挂起，允许重新发起一轮。
const LIVE_STUCK_MS: f64 = 30_000.0;

fn setup_live(
    win: &Window,
    doc: &Document,
    session: &str,
) -> Result<Option<Rc<dyn Fn()>>, JsValue> {
    let Some(meta) = doc.get_element_by_id("ocsSession") else {
        return Ok(None);
    };
    // 翻到更旧消息时不轮询：重绘会用最新 100 条覆盖当前分页。
    if win
        .location()
        .search()
        .map(|s| s.contains("cursor="))
        .unwrap_or(false)
    {
        return Ok(None);
    }
    let fp = Rc::new(RefCell::new(
        meta.get_attribute("data-fp").unwrap_or_default(),
    ));
    let ib = Rc::new(RefCell::new(
        meta.get_attribute("data-ib").unwrap_or_default(),
    ));
    let n = meta
        .get_attribute("data-n")
        .unwrap_or_else(|| "50".to_string());
    let window_cap = n.parse::<usize>().unwrap_or(50).clamp(10, 100);
    let thinking = meta
        .get_attribute("data-thinking")
        .unwrap_or_else(|| "hide".to_string());
    let diff = meta
        .get_attribute("data-diff")
        .unwrap_or_else(|| "unified".to_string());
    let explore = meta
        .get_attribute("data-explore")
        .unwrap_or_else(|| "1".to_string());
    let busy = Rc::new(Cell::new(false));
    let dirty = Rc::new(Cell::new(false));
    let last = Rc::new(Cell::new(0.0f64));
    let trailing = Rc::new(Cell::new(false));
    // 每次请求一个代次：挂起后强制补拉时，旧请求晚到的结果不能再写回页面。
    let seq = Rc::new(Cell::new(0u32));
    // 闭包要能在自己跑完后再次调用自己，先留一个可回填的槽位。
    // 只存弱引用：trigger 自己也捕获 holder，强引用会成环并钉住旧页面资源。
    let holder: Rc<RefCell<Option<Weak<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let session_id = session.to_string();

    let trigger: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let fp = fp.clone();
        let ib = ib.clone();
        let busy = busy.clone();
        let dirty = dirty.clone();
        let last = last.clone();
        let trailing = trailing.clone();
        let seq = seq.clone();
        let holder = holder.clone();
        let session = session_id.clone();
        let thinking = thinking.clone();
        let diff = diff.clone();
        let explore = explore.clone();
        let n = n.clone();
        let gen = epoch();
        Rc::new(move || {
            // 已经切到别的会话：这一代不再轮询，也不许把结果写进新页面。
            if epoch() != gen {
                return;
            }
            let now = js_sys::Date::now();
            // 后台标签页不发请求；上一轮没回来就记下来，回来后再补。
            if doc.hidden() {
                dirty.set(true);
                return;
            }
            // 请求挂起太久（系统休眠、断网、上游不响应）：放弃这一代重拉。
            if busy.get() && now - last.get() > LIVE_STUCK_MS {
                busy.set(false);
            }
            if busy.get() {
                dirty.set(true);
                return;
            }
            if now - last.get() < LIVE_MIN_GAP_MS {
                dirty.set(true);
                if !trailing.replace(true) {
                    let win2 = win.clone();
                    let holder2 = holder.clone();
                    let trailing2 = trailing.clone();
                    let timer = Closure::<dyn FnMut()>::once_into_js(move || {
                        trailing2.set(false);
                        let next = holder2.borrow().as_ref().and_then(|w| w.upgrade());
                        if let Some(f) = next {
                            f();
                        }
                    });
                    let _ = win2.set_timeout_with_callback_and_timeout_and_arguments_0(
                        timer.unchecked_ref(),
                        120,
                    );
                }
                return;
            }
            last.set(now);
            busy.set(true);
            // 本次请求开始后到来的触发才算新变化。这个标记若不清，请求完成时
            // 会把同一次触发再续一轮，最后变成 120ms 一次的常驻空转。
            dirty.set(false);
            let my = seq.get() + 1;
            seq.set(my);
            let win = win.clone();
            let doc = doc.clone();
            let fp = fp.clone();
            let ib = ib.clone();
            let busy = busy.clone();
            let dirty = dirty.clone();
            let holder = holder.clone();
            let session = session.clone();
            let thinking = thinking.clone();
            let diff = diff.clone();
            let explore = explore.clone();
            let n = n.clone();
            let seq = seq.clone();
            let guard = gen;
            let since = js_sys::encode_uri_component(&fp.borrow())
                .as_string()
                .unwrap_or_default();
            let since_ib = js_sys::encode_uri_component(&ib.borrow())
                .as_string()
                .unwrap_or_default();
            let hashes = js_sys::encode_uri_component(&hashes_param(&doc))
                .as_string()
                .unwrap_or_default();
            wasm_bindgen_futures::spawn_local(async move {
                let url = format!(
                    "/s/{session}/live?since={since}&ib={since_ib}&hashes={hashes}&n={n}&thinking={thinking}&diff={diff}&ex={explore}"
                );
                if let Some((status, body)) = fetch_get(&win, &url).await {
                    // 已换会话，或这一代请求已被强制补拉取代：旧结果直接丢弃。
                    if epoch() != guard || seq.get() != my {
                        return;
                    }
                    if status == 200 {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                            if apply_live(&win, &doc, &session, &value, window_cap) {
                                if let Some(next) = value.get("fp").and_then(|v| v.as_str()) {
                                    *fp.borrow_mut() = next.to_string();
                                }
                                if let Some(next) = value.get("ib").and_then(|v| v.as_str()) {
                                    *ib.borrow_mut() = next.to_string();
                                }
                            }
                        }
                    }
                }
                busy.set(false);
                if dirty.replace(false) {
                    let next = holder.borrow().as_ref().and_then(|w| w.upgrade());
                    if let Some(f) = next {
                        f();
                    }
                }
            });
        })
    };
    *holder.borrow_mut() = Some(Rc::downgrade(&trigger));
    // 命令执行成功后用它刷新进度与状态，不必整页重载。
    let for_live = trigger.clone();
    LIVE.with(|l| *l.borrow_mut() = Some(for_live));
    // 长时间隐藏后回到前台：在飞请求可能已失效，不等它也不等最小间隔，直接补拉。
    let wake = {
        let busy = busy.clone();
        let dirty = dirty.clone();
        let last = last.clone();
        let trigger = trigger.clone();
        Rc::new(move || {
            busy.set(false);
            last.set(0.0);
            dirty.set(false);
            trigger();
        })
    };
    LIVE_WAKE.with(|l| *l.borrow_mut() = Some(wake));

    let interval = {
        let trigger = trigger.clone();
        let last = last.clone();
        Closure::<dyn FnMut()>::new(move || {
            if sse_hub_open()
                && js_sys::Date::now() - last.get() < LIVE_HEALTHY_MS
            {
                return;
            }
            trigger();
        })
    };
    let id = win.set_interval_with_callback_and_timeout_and_arguments_0(
        interval.as_ref().unchecked_ref(),
        LIVE_MS,
    )?;
    let win = win.clone();
    mount_keep(move || {
        let _ = win.clear_interval_with_handle(id);
        drop(interval);
    });
    Ok(Some(trigger))
}

fn last_match(root: &Element, selector: &str) -> Option<Element> {
    let nodes = root.query_selector_all(selector).ok()?;
    if nodes.length() == 0 {
        return None;
    }
    nodes
        .item(nodes.length() - 1)
        .and_then(|n| n.dyn_into::<Element>().ok())
}

/// 流式正文还不存在于上游消息接口时，先在 DOM 里挂一条「输出中」的消息；
/// 等上游落盘后，增量对账会按同一个 id 把整条替换成正式渲染。
fn stream_article(doc: &Document, id: &str) -> Option<Element> {
    if let Some(el) = doc.get_element_by_id(id) {
        return Some(el);
    }
    let list = doc.get_element_by_id("msgList")?;
    if let Some(empty) = list.query_selector("p.empty").ok().flatten() {
        empty.remove();
    }
    let article = doc.create_element("article").ok()?;
    article.set_id(id);
    // 与服务端渲染的运行中消息同一个类名：`live` 也表示思考块是自动展开的。
    article.set_class_name("msg assistant live");
    let _ = article.set_attribute("data-h", "live");
    article.set_inner_html(
        "<div class=\"turn-head\"><span class=\"marker\">⏺</span><span class=\"who\">助手</span><span class=\"live-tag\">输出中</span></div>",
    );
    let node: &web_sys::Node = article.unchecked_ref();
    list.append_child(node).ok()?;
    Some(article)
}

fn stream_section(doc: &Document, article: &Element, kind: &str) -> Option<Element> {
    let div = doc.create_element("div").ok()?;
    div.set_class_name("content streaming");
    let _ = div.set_attribute("data-stream", kind);
    let div_node: &web_sys::Node = div.unchecked_ref();
    if kind == "reasoning" {
        // 增量对账可能已经把服务端那条空思考块画出来了；直接往里写，
        // 别再叠一个空壳出来。
        let reuse = last_match(article, "details.reasoning")
            .filter(|details| details.query_selector(".content").ok().flatten().is_none());
        if let Some(details) = reuse {
            details.append_child(div_node).ok()?;
            return Some(div);
        }
        let details = doc.create_element("details").ok()?;
        details.set_class_name("reasoning live");
        let _ = details.set_attribute("open", "");
        details.set_inner_html("<summary><span class=\"rWord\">Thinking</span></summary>");
        details.append_child(div_node).ok()?;
        insert_reasoning(article, &details);
    } else {
        insert_before_meta(article, &div);
    }
    Some(div)
}

/// SSE 的文本/推理增量直接写进 DOM。上游消息接口在 step 结束前拿不到正文，
/// 只靠轮询会一段一段地跳；这里按事件逐字追加，落盘后再由增量对账换成正式排版。
/* ----------------------- 思考正文的跨页记账 ----------------------- */

/// 部分模型（本地模型、少数 provider）的思考只走流式增量，落盘时 part 里的
/// `text` 是空的；整页刷新或切换标签回来后，服务端就没有正文可渲染了。
/// 旧版是单页应用，内存里的 `adoptedReason` 记账能跨会话切换；这里是多页应用，
/// 把每段思考的权威全文放进 sessionStorage（只在本标签页、不落磁盘），
/// 首屏再把空思考块补回来。
fn reason_key(session: &str) -> String {
    format!("ocs.reason.{session}")
}

fn reason_load(win: &Window, session: &str) -> serde_json::Map<String, serde_json::Value> {
    session_get(win, &reason_key(session))
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn reason_store(
    win: &Window,
    session: &str,
    message_id: &str,
    ordinal: Option<usize>,
    text: &str,
) {
    if message_id.is_empty() || text.trim().is_empty() {
        return;
    }
    let mut map = reason_load(win, session);
    let entry = map
        .entry(message_id.to_string())
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    if !entry.is_array() {
        *entry = serde_json::Value::Array(Vec::new());
    }
    let Some(list) = entry.as_array_mut() else {
        return;
    };
    let index = ordinal.unwrap_or(list.len());
    while list.len() <= index {
        list.push(serde_json::Value::String(String::new()));
    }
    if list[index].as_str() != Some(text) {
        list[index] = serde_json::Value::String(text.to_string());
    }
    // 一个标签页里开过很多会话时，别把历史正文无限攒下去。
    while map.len() > 100 {
        let Some(first) = map.keys().next().cloned() else {
            break;
        };
        map.remove(&first);
    }
    if let Ok(raw) = serde_json::to_string(&serde_json::Value::Object(map)) {
        session_set(win, &reason_key(session), &raw);
    }
}

fn make_reasoning(doc: &Document, text: &str) -> Option<Element> {
    let details = doc.create_element("details").ok()?;
    details.set_class_name("reasoning");
    details.set_inner_html("<summary><span class=\"rWord rDone\">Thought</span></summary>");
    let div = doc.create_element("div").ok()?;
    div.set_class_name("content streaming");
    let _ = div.set_attribute("data-stream", "reasoning");
    div.set_text_content(Some(text));
    let node: &web_sys::Node = div.unchecked_ref();
    details.append_child(node).ok()?;
    Some(details)
}

/// 首屏把 sessionStorage 里记下的思考正文补回对应消息：服务端已有正文的
/// 一个字节都不动，只补空块和整段缺失的块。
fn restore_reasoning(win: &Window, doc: &Document, session: &str) {
    let map = reason_load(win, session);
    if map.is_empty() {
        return;
    }
    if doc.get_element_by_id("msgList").is_none() {
        return;
    }
    for (message_id, value) in map {
        let Some(article) = doc.get_element_by_id(&message_id) else {
            continue;
        };
        let Some(texts) = value.as_array() else {
            continue;
        };
        // 还在运行的 step 有自己的增量事件，补历史正文会和后续 delta 重复；
        // 只处理已经收工的消息（跨 session 切换时丢的正是这些）。
        if article.class_list().contains("live")
            || article.get_attribute("data-h").as_deref() == Some("live")
        {
            continue;
        }
        // 已有思考正文按出现顺序对齐；空 details 留着给下一段缺失正文用。
        let mut contents: Vec<Element> = Vec::new();
        let mut spare: Vec<Element> = Vec::new();
        if let Ok(details) = article.query_selector_all("details.reasoning") {
            for i in 0..details.length() {
                let Some(el) = details.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                    continue;
                };
                match el.query_selector_all(".content") {
                    Ok(nodes) if nodes.length() > 0 => {
                        for j in 0..nodes.length() {
                            if let Some(c) =
                                nodes.item(j).and_then(|n| n.dyn_into::<Element>().ok())
                            {
                                contents.push(c);
                            }
                        }
                    }
                    _ => spare.push(el),
                }
            }
        }
        for (index, text) in texts.iter().enumerate() {
            let Some(text) = text.as_str().filter(|t| !t.trim().is_empty()) else {
                continue;
            };
            if let Some(content) = contents.get(index) {
                if content.text_content().unwrap_or_default().trim().is_empty() {
                    content.set_text_content(Some(text));
                    let _ = content.set_attribute("data-stream", "reasoning");
                }
                continue;
            }
            // 服务端已经画了一个空的思考块就复用它，否则补一个。
            let filled = spare.first().cloned().and_then(|details| {
                let div = doc.create_element("div").ok()?;
                div.set_class_name("content streaming");
                let _ = div.set_attribute("data-stream", "reasoning");
                div.set_text_content(Some(text));
                let node: &web_sys::Node = div.unchecked_ref();
                details.append_child(node).ok()?;
                Some(details)
            });
            if let Some(details) = filled {
                spare.remove(0);
                let _ = details;
            } else if let Some(details) = make_reasoning(doc, text) {
                insert_reasoning(&article, &details);
            }
        }
    }
}

fn apply_stream(doc: &Document, kind: &str, payload: Option<&serde_json::Value>) -> bool {
    let (section_kind, action) = if let Some(rest) = kind.strip_prefix("session.text.") {
        ("text", rest)
    } else if let Some(rest) = kind.strip_prefix("session.reasoning.") {
        ("reasoning", rest)
    } else {
        return false;
    };
    if !matches!(action, "started" | "delta" | "ended") {
        return false;
    }
    let Some(payload) = payload else {
        return false;
    };
    let Some(id) = payload
        .get("assistantMessageID")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
    else {
        return false;
    };
    let Some(article) = stream_article(doc, id) else {
        return false;
    };
    let selector = format!(".content[data-stream=\"{section_kind}\"]");
    let section = if action == "started" {
        stream_section(doc, &article, section_kind)
    } else {
        last_match(&article, &selector).or_else(|| stream_section(doc, &article, section_kind))
    };
    let Some(section) = section else {
        return true;
    };
    if action == "delta" {
        let delta = payload.get("delta").and_then(|v| v.as_str()).unwrap_or("");
        if !delta.is_empty() {
            let text = doc.create_text_node(delta);
            let node: &web_sys::Node = text.unchecked_ref();
            let _ = section.append_child(node);
        }
    } else if action == "ended" {
        // 有的 provider 收尾事件不带正文；别用它把刚流出来的增量清空。
        if let Some(text) = payload
            .get("text")
            .and_then(|v| v.as_str())
            .filter(|v| !v.trim().is_empty())
        {
            section.set_text_content(Some(text));
        }
        if section_kind == "reasoning" {
            if let Some(details) = last_match(&article, "details.reasoning") {
                let _ = details.class_list().remove_1("live");
                let _ = details.class_list().add_1("rDone");
                if let Ok(Some(word)) = details.query_selector(".rWord") {
                    word.set_text_content(Some("Thought"));
                }
            }
        }
    }
    pin_bottom_soon(doc);
    update_jump(doc.query_selector(".jump").ok().flatten().as_ref());
    true
}

/// 取本地流式写进 DOM 的正文，按 text / reasoning 分开。
/// 增量对账替换整条消息时用它把还没落盘的内容接回去，否则每 2.5 秒会闪断。
fn stream_cache(article: &Element) -> (Option<String>, Option<String>) {
    let (mut text, mut reasoning) = (String::new(), String::new());
    let Ok(nodes) = article.query_selector_all(".content[data-stream]") else {
        return (None, None);
    };
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let Some(content) = el.text_content() else {
            continue;
        };
        match el.get_attribute("data-stream").as_deref() {
            Some("text") => text.push_str(&content),
            Some("reasoning") => reasoning.push_str(&content),
            _ => {}
        }
    }
    (
        (!text.is_empty()).then_some(text),
        (!reasoning.is_empty()).then_some(reasoning),
    )
}

/// 插到消息末尾的用量/耗时行之前，保持「头 → 内容 → 元信息」的顺序。
fn insert_before_meta(article: &Element, el: &Element) {
    let node: &web_sys::Node = el.unchecked_ref();
    if let Some(meta) = last_match(article, ".msg-meta") {
        let meta: &web_sys::Node = meta.unchecked_ref();
        if article.insert_before(node, Some(meta)).is_ok() {
            return;
        }
    }
    let _ = article.append_child(node);
}

/// 思考块在正文之前；上游把空的思考段省掉后补回时也不能排到回答后面。
fn insert_reasoning(article: &Element, el: &Element) {
    let node: &web_sys::Node = el.unchecked_ref();
    if let Ok(Some(first)) = article.query_selector(":scope > .content") {
        let first: &web_sys::Node = first.unchecked_ref();
        if article.insert_before(node, Some(first)).is_ok() {
            return;
        }
    }
    insert_before_meta(article, el);
}

/* ----------------------------- 流式工具行 ----------------------------- */

const SPIN_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// 与 SSR 渲染的 `spinner_html` 同一套标记，CSS 按帧显隐，不依赖脚本。
fn spinner_markup() -> String {
    let mut html = String::from("<span class=\"tmark spin\">");
    for frame in SPIN_FRAMES {
        html.push_str(&format!("<i>{frame}</i>"));
    }
    html.push_str("</span>");
    html
}

/// 工具名归一化，与旧版 `toolKind` 的别名一致。
fn tool_kind(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "bash" => "shell".to_string(),
        "task" => "subagent".to_string(),
        "apply_patch" => "patch".to_string(),
        other => other.to_string(),
    }
}

fn input_str(input: Option<&serde_json::Value>, key: &str) -> String {
    input
        .and_then(|v| v.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn input_summary(input: Option<&serde_json::Value>) -> String {
    let Some(input) = input else {
        return String::new();
    };
    if let Some(text) = input.as_str() {
        return text.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let Some(obj) = input.as_object() else {
        return String::new();
    };
    const KEYS: [&str; 8] = [
        "command", "id", "pattern", "url", "query", "path", "description", "code",
    ];
    let scalar = |key: &str| -> Option<String> {
        obj.get(key).and_then(|v| match v {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            serde_json::Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
    };
    let primary = KEYS.iter().find(|k| obj.contains_key(**k)).copied();
    let mut parts: Vec<String> = Vec::new();
    if let Some(primary) = primary {
        if let Some(value) = scalar(primary) {
            parts.push(value);
        }
    }
    for key in obj.keys() {
        if Some(key.as_str()) == primary {
            continue;
        }
        if let Some(value) = scalar(key) {
            parts.push(format!("{key}: {value}"));
        }
    }
    parts.join("  ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 工具行文案，照旧版 `toolLine` 的两段结构（head → `.tname`，tail → `.tdesc`）。
/// `input` 为 None 表示参数还没流完：shell 此时只写「Writing command…」。
fn tool_line_text(name: &str, input: Option<&serde_json::Value>) -> (String, String) {
    let kind = tool_kind(name);
    match kind.as_str() {
        "shell" => {
            let command = input_str(input, "command");
            if command.is_empty() {
                return (String::new(), "Writing command…".to_string());
            }
            let workdir = input_str(input, "workdir");
            let prefix = if workdir.is_empty() || workdir == "." {
                String::new()
            } else {
                format!("cd {workdir} && ")
            };
            (format!("{prefix}{command}"), String::new())
        }
        "read" => ("Read".to_string(), input_str(input, "path")),
        "list" => ("List".to_string(), input_str(input, "path")),
        "edit" => ("Edit".to_string(), input_str(input, "path")),
        "write" => ("Write".to_string(), input_str(input, "path")),
        "patch" => ("Patch".to_string(), input_str(input, "path")),
        "glob" | "grep" => {
            let pattern = input_str(input, "pattern");
            let mut tail = if pattern.is_empty() {
                String::new()
            } else {
                format!("\"{pattern}\"")
            };
            let path = input_str(input, "path");
            if !path.is_empty() {
                tail.push_str(&format!(" in {path}"));
            }
            (
                if kind == "glob" { "Glob" } else { "Grep" }.to_string(),
                tail,
            )
        }
        "webfetch" => ("WebFetch".to_string(), input_str(input, "url")),
        "websearch" => {
            let query = input_str(input, "query");
            (
                "Web Search".to_string(),
                if query.is_empty() {
                    String::new()
                } else {
                    format!("\"{query}\"")
                },
            )
        }
        "subagent" => {
            let agent = {
                let agent = input_str(input, "agent");
                if agent.is_empty() {
                    input_str(input, "subagent_type")
                } else {
                    agent
                }
            };
            let agent = if agent.is_empty() {
                "General".to_string()
            } else {
                agent
            };
            let mut chars = agent.chars();
            let head = match chars.next() {
                Some(first) => {
                    format!("{}{} Subagent", first.to_uppercase(), chars.as_str())
                }
                None => "Subagent".to_string(),
            };
            let desc = input_str(input, "description");
            let model = input_str(input, "model");
            let tail = if desc.is_empty() {
                model
            } else if model.is_empty() {
                format!("— {desc}")
            } else {
                format!("— {desc} · {model}")
            };
            (head, tail)
        }
        "question" => {
            let count = input
                .and_then(|v| v.get("questions"))
                .and_then(|v| v.as_array())
                .map(|v| v.len())
                .unwrap_or(0);
            (
                format!("Asked {count}"),
                if count == 1 { "question" } else { "questions" }.to_string(),
            )
        }
        "skill" => ("Skill".to_string(), String::new()),
        _ => (
            if name.is_empty() {
                "tool".to_string()
            } else {
                name.to_string()
            },
            input_summary(input),
        ),
    }
}

// 最近一次看到的工具名。`session.tool.called` 不带 `name`，只能靠前面的
// `input.started` / `input.ended` 记下来；按调用 id 存，成功或失败后清掉。
thread_local! {
    static TOOL_NAMES: RefCell<std::collections::HashMap<String, String>> =
        RefCell::new(std::collections::HashMap::new());
}

fn tool_name_remember(call_id: &str, name: &str) {
    if call_id.is_empty() || name.is_empty() {
        return;
    }
    TOOL_NAMES.with(|m| {
        m.borrow_mut().insert(call_id.to_string(), name.to_string());
    });
}

fn tool_name_recall(call_id: &str) -> String {
    TOOL_NAMES.with(|m| m.borrow().get(call_id).cloned().unwrap_or_default())
}

fn tool_name_forget(call_id: &str) {
    TOOL_NAMES.with(|m| {
        m.borrow_mut().remove(call_id);
    });
}

/// 正式工具行来了以后，临时行就没有存在的必要：两者叠在一起会显示两行。
fn has_formal_tool(article: &Element, call_id: &str) -> bool {
    article
        .query_selector(&format!("[data-tool-id=\"{}\"]", escape_html(call_id)))
        .ok()
        .flatten()
        .is_some()
}

/// 找到这一条工具调用在本步骤消息里的临时行。
fn tool_live_row(article: &Element, call_id: &str) -> Option<Element> {
    let selector = format!("[data-tool-live=\"{}\"]", escape_html(call_id));
    article.query_selector(&selector).ok().flatten()
}

/// 建或更新「Writing command…」这类临时行。正式工具行出现前先用它占位；
/// 服务端渲染出同 id 的工具行后，`apply_live` 会把临时行撤掉。
fn upsert_tool_live(
    doc: &Document,
    article: &Element,
    call_id: &str,
    head: &str,
    tail: &str,
) {
    let row = match tool_live_row(article, call_id) {
        Some(row) => row,
        None => {
            let Ok(row) = doc.create_element("div") else {
                return;
            };
            row.set_class_name("toolrow");
            let _ = row.set_attribute("data-tool-live", &escape_html(call_id));
            insert_before_meta(article, &row);
            row
        }
    };
    let mut html = spinner_markup();
    if !head.is_empty() {
        html.push_str(&format!(
            "<span class=\"tname\">{}</span>",
            escape_html(head)
        ));
    }
    if !tail.is_empty() {
        html.push_str(&format!(
            "<span class=\"tdesc\">{}</span>",
            escape_html(tail)
        ));
    }
    row.set_inner_html(&html);
}

fn remove_tool_live(article: &Element, call_id: &str) {
    if let Some(row) = tool_live_row(article, call_id) {
        row.remove();
    }
}

/// 取这一条消息里所有临时工具行；对账替换整条时要把它们接回新节点，
/// 否则每次 2.5 秒刷新都会把「Writing command…」闪掉。
fn tool_live_rows(article: &Element) -> Vec<(String, Element)> {
    let Ok(nodes) = article.query_selector_all("[data-tool-live]") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let Some(call_id) = el.get_attribute("data-tool-live") else {
            continue;
        };
        out.push((call_id, el));
    }
    out
}

/// 工具参数在流式阶段不会出现在消息接口里（上游要等 `tool.called` 才建 part），
/// 只靠 2.5 秒对账会比旧版晚好几秒。这里按 SSE 事件先建一行，参数流完再换成命令。
fn apply_tool(doc: &Document, kind: &str, payload: Option<&serde_json::Value>) -> bool {
    if !kind.starts_with("session.tool.") {
        return false;
    }
    let Some(payload) = payload else {
        return false;
    };
    let Some(message_id) = payload
        .get("assistantMessageID")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
    else {
        return false;
    };
    let Some(call_id) = payload
        .get("id")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
    else {
        return false;
    };
    let name = {
        let seen = payload.get("name").and_then(|v| v.as_str()).unwrap_or("");
        tool_name_remember(call_id, seen);
        if seen.is_empty() {
            tool_name_recall(call_id)
        } else {
            seen.to_string()
        }
    };
    match kind {
        "session.tool.input.started" => {
            let Some(article) = stream_article(doc, message_id) else {
                return false;
            };
            if has_formal_tool(&article, call_id) {
                remove_tool_live(&article, call_id);
                return false;
            }
            let (head, tail) = tool_line_text(&name, None);
            upsert_tool_live(doc, &article, call_id, &head, &tail);
        }
        "session.tool.input.delta" => {
            // 通常 started 已经建好；漏掉 started（重连）时补一个。
            if doc.get_element_by_id(message_id).is_none() {
                return true;
            }
            let Some(article) = stream_article(doc, message_id) else {
                return true;
            };
            if has_formal_tool(&article, call_id) {
                return true;
            }
            if tool_live_row(&article, call_id).is_none() {
                let (head, tail) = tool_line_text(&name, None);
                upsert_tool_live(doc, &article, call_id, &head, &tail);
            }
        }
        "session.tool.input.ended" => {
            let Some(article) = stream_article(doc, message_id) else {
                return false;
            };
            if has_formal_tool(&article, call_id) {
                remove_tool_live(&article, call_id);
                return false;
            }
            // 参数已经完整：先按落盘的 JSON 写进临时行，不必等 `called`。
            let input = payload
                .get("text")
                .and_then(|v| v.as_str())
                .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
                .filter(|v| v.is_object());
            let (head, tail) = tool_line_text(&name, input.as_ref());
            upsert_tool_live(doc, &article, call_id, &head, &tail);
        }
        "session.tool.called" => {
            // 参数已完整，先把命令写进临时行；正式行仍由随后的对账替换。
            let Some(article) = stream_article(doc, message_id) else {
                return false;
            };
            if has_formal_tool(&article, call_id) {
                remove_tool_live(&article, call_id);
                return false;
            }
            let input = payload.get("input");
            let (head, tail) = tool_line_text(&name, input);
            upsert_tool_live(doc, &article, call_id, &head, &tail);
            pin_bottom_soon(doc);
            return false;
        }
        "session.tool.success" | "session.tool.failed" => {
            if let Some(article) = doc.get_element_by_id(message_id) {
                remove_tool_live(&article, call_id);
            }
            tool_name_forget(call_id);
            return false;
        }
        _ => return false,
    }
    pin_bottom_soon(doc);
    update_jump(doc.query_selector(".jump").ok().flatten().as_ref());
    true
}

/// 服务端版本一到就把整条换成正式排版；本地已经流出来的正文不能丢，
/// 在新节点仍缺正文时补回去。新文本非空时说明服务端有权威全文，直接用它。
fn resume_stream(doc: &Document, article: &Element, text: Option<&str>, reasoning: Option<&str>) {
    if let Some(text) = text {
        // 只看消息顶层的正文；思考块里的 .content 不算回答正文。
        let has_body = article
            .query_selector(":scope > .content:not([data-stream])")
            .ok()
            .flatten()
            .is_some();
        if !has_body {
            if let Ok(div) = doc.create_element("div") {
                div.set_class_name("content streaming");
                let _ = div.set_attribute("data-stream", "text");
                div.set_text_content(Some(text));
                insert_before_meta(article, &div);
            }
        }
    }
    let Some(reasoning) = reasoning else {
        return;
    };
    // 思考块由 details 包着；服务端落盘的 text 可能为空（本地模型），
    // 这时把流式全文补回已经存在的 details，别留下一个点开是空的块。
    match last_match(article, "details.reasoning") {
        Some(details) => {
            let has_body = details.query_selector(".content").ok().flatten().is_some();
            if has_body {
                return;
            }
            if let Ok(div) = doc.create_element("div") {
                div.set_class_name("content streaming");
                let _ = div.set_attribute("data-stream", "reasoning");
                div.set_text_content(Some(reasoning));
                let node: &web_sys::Node = div.unchecked_ref();
                let _ = details.append_child(node);
            }
        }
        None => {
            // 上游落盘的思考正文为空时整块会被省掉；这里补回一个收起的
            // Thought 块，至少让用户还能展开看到流式期间的全文。
            if let (Ok(details), Ok(div)) =
                (doc.create_element("details"), doc.create_element("div"))
            {
                details.set_class_name("reasoning");
                details.set_inner_html(
                    "<summary><span class=\"rWord rDone\">Thought</span></summary>",
                );
                div.set_class_name("content streaming");
                let _ = div.set_attribute("data-stream", "reasoning");
                div.set_text_content(Some(reasoning));
                let div_node: &web_sys::Node = div.unchecked_ref();
                let _ = details.append_child(div_node);
                insert_reasoning(article, &details);
            }
        }
    }
}

/// 推理收尾时把权威全文记到本标签页，整页刷新/切标签回来还能补回空思考块。
/// 少数 provider 的 ended 不带正文，退回用增量拼出来的 DOM 内容（仅可见页）。
fn store_reason_ended(
    win: &Window,
    doc: &Document,
    session: &str,
    payload: Option<&serde_json::Value>,
    allow_dom: bool,
) {
    let Some(payload) = payload else {
        return;
    };
    let mut text = payload
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let message_id = payload
        .get("assistantMessageID")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if text.trim().is_empty() && allow_dom {
        if let Some(article) = doc.get_element_by_id(message_id) {
            if let Some(section) = last_match(&article, ".content[data-stream=\"reasoning\"]") {
                text = section.text_content().unwrap_or_default();
            }
        }
    }
    let ordinal = payload
        .get("ordinal")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    reason_store(win, session, message_id, ordinal, &text);
}

/// 事件流推来的增量只用来触发一次增量对账；真正的 HTML 仍由服务端渲染，
/// 避免在 WASM 里重写一遍消息渲染逻辑。事件来自跨标签共享的 Hub：
/// 主标签直连 `/api/event`，其余标签接收转发；隐藏标签只记轻量状态，
/// 流式 DOM 更新留到回到前台后由 `/live` 对账。
fn setup_events(
    win: &Window,
    doc: &Document,
    session: &str,
    live: Option<Rc<dyn Fn()>>,
) -> Result<(), JsValue> {
    let Some(live) = live else {
        return Ok(());
    };
    let gen = epoch();
    let connected = Rc::new(Cell::new(sse_hub_open()));
    let handler: Rc<dyn Fn(&str)> = {
        let live = live.clone();
        let connected = connected.clone();
        let session = session.to_string();
        let win = win.clone();
        let doc = doc.clone();
        Rc::new(move |data: &str| {
            if epoch() != gen {
                return;
            }
            let Ok(value) = serde_json::from_str::<serde_json::Value>(data) else {
                return;
            };
            let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let payload = value.get("data");
            let hidden = doc.hidden();
            // 问询事件只改左栏行内徽标；其他会话的事件也要处理（当前会话的消息区不受影响）。
            let ask_kind = matches!(
                kind,
                "form.created"
                    | "form.replied"
                    | "form.cancelled"
                    | "permission.asked"
                    | "permission.replied"
                    | "permission.rejected"
            );
            if let Some(hit) = ask_event(kind, payload) {
                if !hidden {
                    paint_ask_badge(&doc, &hit);
                }
            }
            if ask_kind {
                // 当前页的问询卡片可能新增、被别处回答或撤销；即使忙时没有记下键，
                // 也马上拉一次 `/asks` 对账（服务端内容没变时回 204）。
                if !hidden {
                    ASKS_WAKE.with(|slot| {
                        if let Some(f) = slot.borrow().as_ref() {
                            f();
                        }
                    });
                }
                return;
            }
            let sid = payload
                .and_then(|d| d.get("sessionID"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !sid.is_empty() && sid != session {
                return;
            }
            if kind == "server.connected" {
                // 第一次连上时首屏已经是最新的；重连后补一次，避免断线期间漏消息。
                if !connected.replace(true) || hidden {
                    return;
                }
                let live = live.clone();
                let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                    Closure::<dyn FnMut()>::new(move || live())
                        .into_js_value()
                        .unchecked_ref(),
                    0,
                );
                return;
            }
            if hidden {
                // 隐藏标签不写消息 DOM；推理全文仍记下来，回到前台统一对账。
                if kind == "session.reasoning.ended" {
                    store_reason_ended(&win, &doc, &session, payload, false);
                }
                return;
            }
            // 文本/推理增量直接写 DOM；step 结束时再由增量对账换成正式排版。
            let applied = apply_stream(&doc, kind, payload);
            if kind == "session.reasoning.ended" {
                store_reason_ended(&win, &doc, &session, payload, true);
            }
            if applied {
                return;
            }
            // 工具参数流式期间也先占一行，等正式 part 落盘后由对账替换。
            if apply_tool(&doc, kind, payload) {
                return;
            }
            let structural = (kind.starts_with("session.") || kind.starts_with("message."))
                && !matches!(
                    kind,
                    "session.created"
                        | "session.updated"
                        | "session.deleted"
                        | "session.renamed"
                        | "session.moved"
                        | "session.agent.selected"
                        | "session.model.selected"
                        | "session.tool.progress"
                        | "session.tool.input.delta"
                        | "session.compaction.delta"
                );
            if structural {
                live();
            }
        })
    };
    let token = hub_attach(handler, make_hub_status(win, doc));
    mount_keep(move || hub_detach(token));
    Ok(())
}

async fn fetch_get(win: &Window, url: &str) -> Option<(u16, String)> {
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_mode(web_sys::RequestMode::SameOrigin);
    let req = web_sys::Request::new_with_str_and_init(url, &init).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .ok()?;
    let resp: web_sys::Response = value.dyn_into().ok()?;
    let status = resp.status();
    let text = wasm_bindgen_futures::JsFuture::from(resp.text().ok()?)
        .await
        .ok()?
        .as_string()?;
    Some((status, text))
}

/// 待发送队列的 PATCH / DELETE：只关心是否成功，失败时页面保留原条目。
async fn send_json(win: &Window, method: &str, url: &str, body: Option<&str>) -> Option<bool> {
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_mode(web_sys::RequestMode::SameOrigin);
    if let Some(body) = body {
        init.set_body(&JsValue::from_str(body));
        let headers = web_sys::Headers::new().ok()?;
        headers.set("content-type", "application/json").ok()?;
        init.set_headers(&headers);
    }
    let req = web_sys::Request::new_with_str_and_init(url, &init).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .ok()?;
    let resp: web_sys::Response = value.dyn_into().ok()?;
    Some(resp.ok())
}

/// 用轮询返回的片段替换待发送队列；`details` 的展开状态按旧节点还原，
/// 否则条目一动（改投递 / 取消一条）整块就折回去。
fn apply_inbox(doc: &Document, value: &serde_json::Value) {
    let Some(html) = value.get("inbox").and_then(|v| v.as_str()) else {
        return;
    };
    if html.is_empty() {
        return;
    }
    let Some(old) = doc.get_element_by_id("inbox") else {
        return;
    };
    let was_open = old
        .query_selector(".ibdock")
        .ok()
        .flatten()
        .map(|dock| dock.has_attribute("open"))
        .unwrap_or(false);
    let Ok(holder) = doc.create_element("div") else {
        return;
    };
    holder.set_inner_html(html);
    let Some(fresh) = holder
        .children()
        .item(0)
        .and_then(|node| node.dyn_into::<Element>().ok())
    else {
        return;
    };
    if was_open {
        if let Ok(Some(dock)) = fresh.query_selector(".ibdock") {
            let _ = dock.set_attribute("open", "");
        }
    }
    let node: &web_sys::Node = fresh.unchecked_ref();
    let _ = old.replace_with_with_node_1(node);
}

/// 补进来的消息还不在 DOM 里时，按 `data-created` 插回原位。
///
/// 后台标签页会暂停轮询，但 SSE 仍在把最新一条写成「输出中」；回到前台后，
/// 对账把这期间漏掉的旧消息当新节点追加，就会排到最新一条下面。这里按消息
/// 时间找第一条更晚的兄弟节点插进去；本地占位（流式、待发送气泡）没有时间，
/// 视作比带时间的旧消息更新，旧消息插在它们前面。
fn insert_article_in_order(list: &Element, el: &Element) {
    let created = el
        .get_attribute("data-created")
        .and_then(|v| v.parse::<u64>().ok());
    let Some(created) = created else {
        let _ = list.append_child(el.unchecked_ref());
        return;
    };
    let Ok(nodes) = list.query_selector_all("article.msg") else {
        let _ = list.append_child(el.unchecked_ref());
        return;
    };
    for i in 0..nodes.length() {
        let Some(node) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let other = node
            .get_attribute("data-created")
            .and_then(|v| v.parse::<u64>().ok());
        if other.is_some_and(|other| other <= created) {
            continue;
        }
        let new_node: &web_sys::Node = el.unchecked_ref();
        let ref_node: &web_sys::Node = node.unchecked_ref();
        let _ = list.insert_before(new_node, Some(ref_node));
        return;
    }
    let _ = list.append_child(el.unchecked_ref());
}

/// 更新「加载更旧消息」链接。会话页首屏只有本来就有更旧消息时才渲染这个链接；
/// 页面开久了消息超过一页后要靠轮询回传的游标补出来，否则贴底裁剪会丢掉入口。
fn apply_older_link(win: &Window, doc: &Document, value: &serde_json::Value) {
    let Some(cursor) = value.get("cursor") else {
        return;
    };
    let cursor = cursor.as_str().unwrap_or("");
    if cursor.is_empty() {
        if let Ok(Some(link)) = doc.query_selector(".older-link") {
            link.remove();
        }
        return;
    }
    let Ok(href) = win.location().href() else {
        return;
    };
    let Ok(url) = web_sys::Url::new(&href) else {
        return;
    };
    let params = url.search_params();
    for key in ["ok", "err", "dead", "drop", "cmd", "help", "cursor"] {
        params.delete(key);
    }
    params.set("cursor", cursor);
    url.set_hash("");
    let link = match doc.query_selector(".older-link").ok().flatten() {
        Some(link) => link,
        None => {
            let Some(ops) = doc.get_element_by_id("chatOps") else {
                return;
            };
            let Some(parent) = ops.parent_node() else {
                return;
            };
            let Ok(link) = doc.create_element("a") else {
                return;
            };
            let _ = link.set_class_name("chip older-link");
            link.set_text_content(Some("加载更旧消息"));
            let reference = ops.next_sibling();
            if parent
                .insert_before(link.unchecked_ref(), reference.as_ref())
                .is_err()
            {
                return;
            }
            link
        }
    };
    let _ = link.set_attribute("href", url.href().as_str());
}

/// 贴底时把消息区裁到最新一页，避免同一页面开一整天后节点越堆越多。
/// 本地流式占位和待发送气泡没有 `data-created`，不参与裁剪。
fn trim_message_window(list: &Element, cap: usize) {
    let Ok(nodes) = list.query_selector_all("article.msg") else {
        return;
    };
    let total = nodes.length() as usize;
    if total <= cap {
        return;
    }
    let drop_count = total - cap;
    let mut stale: Vec<Element> = Vec::with_capacity(drop_count);
    for i in 0..drop_count {
        let Some(el) = nodes.item(i as u32).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        if el.get_attribute("data-created").is_none() {
            continue;
        }
        stale.push(el);
    }
    for el in stale {
        el.remove();
    }
}

/// 返回 false 表示这一轮没重绘消息（用户选中了文字），指纹保持不变，下一轮再试。
fn apply_live(
    win: &Window,
    doc: &Document,
    session: &str,
    value: &serde_json::Value,
    window_cap: usize,
) -> bool {
    apply_inbox(doc, value);
    apply_older_link(win, doc, value);
    let running = value
        .get("running")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let retrying = value
        .get("retrying")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if let Some(badge) = doc.get_element_by_id("stateBadge") {
        if let Some(text) = value.get("state_text").and_then(|v| v.as_str()) {
            let node: &web_sys::Node = badge.unchecked_ref();
            node.set_text_content(Some(text));
        }
        let class = value
            .get("state_class")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let _ = badge.set_class_name(&format!("state {class}"));
    }
    if let Some(progress) = doc.get_element_by_id("progress") {
        if running {
            let _ = progress.remove_attribute("hidden");
        } else {
            let _ = progress.set_attribute("hidden", "");
        }
        let _ = if retrying {
            progress.class_list().add_1("retry")
        } else {
            progress.class_list().remove_1("retry")
        };
    }
    if let Some(form) = doc.get_element_by_id("interruptForm") {
        if running {
            let _ = form.remove_attribute("hidden");
        } else {
            let _ = form.set_attribute("hidden", "");
        }
    }
    // 投递方式只在运行中可选，和旧版 updateComposerControls 一致。
    if let Some(delivery) = doc.get_element_by_id("delivery") {
        if running {
            let _ = delivery.remove_attribute("hidden");
        } else {
            let _ = delivery.set_attribute("hidden", "");
        }
    }
    if let Some(updated) = doc.get_element_by_id("updatedText") {
        if let Some(text) = value.get("updated").and_then(|v| v.as_str()) {
            let node: &web_sys::Node = updated.unchecked_ref();
            node.set_text_content(Some(text));
        }
    }

    let Some(html) = value.get("html").and_then(|v| v.as_str()) else {
        return true;
    };
    let Some(list) = doc.get_element_by_id("msgList") else {
        return true;
    };
    let Some(box_el) = doc.get_element_by_id("messages") else {
        return false;
    };
    // 正在选中文字时不替换 DOM，否则选区会消失。
    if let Ok(Some(selection)) = win.get_selection() {
        if !selection.is_collapsed() {
            return false;
        }
    }

    let was_following = following();
    let anchor = if was_following {
        None
    } else {
        Some(scroll_anchor(&box_el))
    };

    // 只移除服务端明确并进探索组的消息，窗口外的旧消息保持不动。
    if let Some(drop) = value.get("drop").and_then(|v| v.as_array()) {
        let drop: Vec<&str> = drop.iter().filter_map(|v| v.as_str()).collect();
        if !drop.is_empty() {
            if let Ok(existing) = list.query_selector_all("article.msg") {
                let mut stale: Vec<Element> = Vec::new();
                for i in 0..existing.length() {
                    if let Some(el) = existing.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                        if drop.iter().any(|id| el.id().as_str() == *id) {
                            stale.push(el);
                        }
                    }
                }
                for el in stale {
                    el.remove();
                }
            }
        }
    }

    // 这一轮真正到达的用户消息 ID，用来精确摘掉对应的待发送气泡。
    let mut arrived: Vec<String> = Vec::new();
    // html 只含变化的条目。解析后逐条替换；整段重设 innerHTML 会把上百条消息
    // 全部重新布局，运行中每 2.5 秒来一次，动画和滚动都会卡。
    if !html.is_empty() {
        let Ok(holder) = doc.create_element("div") else {
            return false;
        };
        holder.set_inner_html(html);
        let nodes = holder.children();
        let mut fresh: Vec<Element> = Vec::with_capacity(nodes.length() as usize);
        for i in 0..nodes.length() {
            if let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) {
                fresh.push(el);
            }
        }
        for el in fresh {
            if el.class_list().contains("user") {
                let id = el.id();
                if !id.is_empty() {
                    arrived.push(id);
                }
            }
            let id = el.id();
            if id.is_empty() {
                continue;
            }
            match doc.get_element_by_id(&id) {
                Some(old) => {
                    // 替换单条时保留其中已展开的 details，以及本地流式写出的正文。
                    let open = open_details(&old);
                    let closed = closed_reasoning(&old);
                    let (text, reasoning) = stream_cache(&old);
                    let live_rows = tool_live_rows(&old);
                    let node: &web_sys::Node = el.unchecked_ref();
                    let _ = old.replace_with_with_node_1(node);
                    for (call_id, row) in live_rows {
                        // 服务端已经画出同一次工具调用时，临时行让位给正式行。
                        let selector =
                            format!("[data-tool-id=\"{}\"]", escape_html(&call_id));
                        if el.query_selector(&selector).ok().flatten().is_none() {
                            insert_before_meta(&el, &row);
                        }
                    }
                    restore_details(&el, &open);
                    close_details(&el, &closed);
                    resume_stream(&doc, &el, text.as_deref(), reasoning.as_deref());
                }
                None => insert_article_in_order(&list, &el),
            }
        }
    }

    // 按消息 ID 精确摘掉待发送气泡：同一时间只匹配这一轮新到的真实消息，
    // 同文连发时先到的一条不会带走别的气泡，也不会误伤只有附件的气泡。
    if !arrived.is_empty() {
        if let Ok(nodes) = list.query_selector_all("article.pending-send") {
            for i in (0..nodes.length()).rev() {
                let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                    continue;
                };
                let pending_id = el.get_attribute("data-pending-id").unwrap_or_default();
                if !pending_id.is_empty() && arrived.iter().any(|seen| *seen == pending_id) {
                    el.remove();
                }
            }
        }
    }

    if was_following {
        trim_message_window(&list, window_cap);
        pin_bottom(&box_el);
    } else if let Some(anchor) = anchor {
        apply_scroll_anchor(doc, &box_el, &anchor);
    }
    let jump = doc.query_selector(".jump").ok().flatten();
    update_jump(jump.as_ref());
    save_scroll(win, &format!("ocs.scroll.{session}"), &box_el);
    true
}

/// 现有消息的 id.hash，逗号分隔；服务端据此只回传有变化的条目。
/// 只带最新的 100 条，长时间开着的标签页不会把 URL 越拉越长。
fn hashes_param(doc: &Document) -> String {
    let Some(list) = doc.get_element_by_id("msgList") else {
        return String::new();
    };
    let Ok(nodes) = list.query_selector_all("article.msg") else {
        return String::new();
    };
    let mut out = String::new();
    let start = nodes.length().saturating_sub(100);
    for i in start..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let id = el.id();
        let Some(hash) = el.get_attribute("data-h") else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&id);
        out.push('.');
        out.push_str(&hash);
    }
    out
}

/// 旧节点里手工摊开的 `<details>`。思考块的开合由渲染逻辑决定（运行中展开、
/// 收工后折起），不在这里搬；只搬用户确实折起来过的状态，见 [`closed_reasoning`]。
fn open_details(list: &Element) -> Vec<u32> {
    let mut open = Vec::new();
    let Ok(nodes) = list.query_selector_all("details") else {
        return open;
    };
    for i in 0..nodes.length() {
        if let Some(node) = nodes.item(i) {
            if let Some(el) = node.dyn_ref::<Element>() {
                if el.class_list().contains("reasoning") {
                    continue;
                }
                if el.has_attribute("open") {
                    open.push(i);
                }
            }
        }
    }
    open
}

/// 旧节点里被用户折起来的思考块。对账生成的新节点可能是「运行中默认展开」，
/// 用户的选择要压过它；反过来用户没动过的块一律按服务端默认。
fn closed_reasoning(list: &Element) -> Vec<u32> {
    let mut closed = Vec::new();
    let Ok(nodes) = list.query_selector_all("details") else {
        return closed;
    };
    for i in 0..nodes.length() {
        if let Some(node) = nodes.item(i) {
            if let Some(el) = node.dyn_ref::<Element>() {
                if el.class_list().contains("reasoning") && !el.has_attribute("open") {
                    closed.push(i);
                }
            }
        }
    }
    closed
}

fn restore_details(list: &Element, open: &[u32]) {
    if open.is_empty() {
        return;
    }
    let Ok(nodes) = list.query_selector_all("details") else {
        return;
    };
    for i in open {
        if let Some(node) = nodes.item(*i) {
            if let Some(el) = node.dyn_ref::<Element>() {
                let _ = el.set_attribute("open", "");
            }
        }
    }
}

fn close_details(list: &Element, closed: &[u32]) {
    if closed.is_empty() {
        return;
    }
    let Ok(nodes) = list.query_selector_all("details") else {
        return;
    };
    for i in closed {
        if let Some(node) = nodes.item(*i) {
            if let Some(el) = node.dyn_ref::<Element>() {
                let _ = el.remove_attribute("open");
            }
        }
    }
}

/* ---------------- 附件：粘贴截图、拖放文件、待发送列表 ---------------- */

/// 先把新标签标成当前并挂上加载态，点击后不必等到新页面才看到反馈。
/// 旧会话的消息区一概不动：整页导航期间浏览器还在显示它，直到新页面接管，
/// 这样就不会出现「点完标签内容先被清空、空白一阵」。
fn mark_active(strip: &Element, id: &str) {
    let Ok(nodes) = strip.query_selector_all(".tab") else {
        return;
    };
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let on = el.get_attribute("data-id").as_deref() == Some(id);
        let _ = el.class_list().remove_1("pending");
        if on {
            let _ = el.class_list().add_1("active");
            let _ = el.class_list().add_1("pending");
        } else {
            let _ = el.class_list().remove_1("active");
        }
    }
}

/* ---------------- 图片预览：消息附件与待发送附件共用 ---------------- */

fn open_image(
    doc: &Document,
    src: &str,
    name: &str,
    img_id: Option<&str>,
    push: bool,
) {
    if src.is_empty() {
        return;
    }
    if let Some(img) = doc.get_element_by_id("imgView") {
        let _ = img.set_attribute("src", src);
        let _ = img.set_attribute("alt", name);
    }
    if let Some(label) = doc.get_element_by_id("imgViewName") {
        let node: &web_sys::Node = label.unchecked_ref();
        node.set_text_content(Some(name));
    }
    let Some(dlg) = doc.get_element_by_id("dlgImage") else {
        return;
    };
    if let Ok(dlg) = dlg.dyn_into::<web_sys::HtmlDialogElement>() {
        if !dlg.open() {
            let _ = dlg.show_modal();
        }
    }
    if let Some(id) = img_id {
        url_set_global("img", Some(id), push);
    }
}

fn find_message_image(doc: &Document, id: &str) -> Option<Element> {
    let nodes = doc.query_selector_all("img.att-img").ok()?;
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        if el.get_attribute("data-img-id").as_deref() == Some(id) {
            return Some(el);
        }
    }
    None
}

fn close_image(doc: &Document) {
    if let Some(dlg) = doc.get_element_by_id("dlgImage") {
        if let Ok(dlg) = dlg.dyn_into::<web_sys::HtmlDialogElement>() {
            dlg.close();
        }
    }
    url_set_global("img", None, false);
    // 大图不再显示时把 base64 从 DOM 里撤掉，避免常驻内存。
    if let Some(img) = doc.get_element_by_id("imgView") {
        let _ = img.remove_attribute("src");
        let _ = img.set_attribute("alt", "");
    }
    if let Some(label) = doc.get_element_by_id("imgViewName") {
        let node: &web_sys::Node = label.unchecked_ref();
        node.set_text_content(Some(""));
    }
}

fn setup_images(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(dlg) = doc.get_element_by_id("dlgImage") else {
        return Ok(());
    };

    // 点消息里的附件图片放大。选中文字时不拦，避免复制内容时误开预览。
    if let Some(box_el) = doc.get_element_by_id("messages") {
        let click = {
            let win = win.clone();
            let doc = doc.clone();
            Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
                let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                    return;
                };
                let Some(img) = target.closest("img.att-img").ok().flatten() else {
                    return;
                };
                if let Ok(Some(selection)) = win.get_selection() {
                    if !selection.is_collapsed() {
                        return;
                    }
                }
                ev.prevent_default();
                let src = img.get_attribute("src").unwrap_or_default();
                let name = img
                    .get_attribute("alt")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "图片".to_string());
                let id = img.get_attribute("data-img-id");
                open_image(&doc, &src, &name, id.as_deref(), true);
            })
        };
        bind_listener(&box_el, "click", click)?;

        let key = {
            let doc = doc.clone();
            Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
                if ev.key() != "Enter" && ev.key() != " " {
                    return;
                }
                let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                    return;
                };
                let Some(img) = target.closest("img.att-img").ok().flatten() else {
                    return;
                };
                ev.prevent_default();
                let src = img.get_attribute("src").unwrap_or_default();
                let name = img
                    .get_attribute("alt")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "图片".to_string());
                let id = img.get_attribute("data-img-id");
                open_image(&doc, &src, &name, id.as_deref(), true);
            })
        };
        bind_listener(&box_el, "keydown", key)?;
    }

    // 点遮罩关闭；顶栏按钮与 Esc 走 dialog 自己的关闭流程。
    let outside = {
        let doc = doc.clone();
        let dlg = dlg.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            let target = ev.target().and_then(|t| t.dyn_into::<Element>().ok());
            if target.as_ref() == Some(&dlg) {
                close_image(&doc);
            }
        })
    };
    bind_listener(&dlg, "click", outside)?;

    if let Some(btn) = doc.get_element_by_id("imgViewClose") {
        let close = {
            let doc = doc.clone();
            Closure::<dyn FnMut(MouseEvent)>::new(move |_ev: MouseEvent| close_image(&doc))
        };
        bind_listener(&btn, "click", close)?;
    }

    // Esc 关闭 dialog 时浏览器只移除 open，这里补上清 src 的收尾。
    let closed = {
        let doc = doc.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| close_image(&doc))
    };
    bind_listener(&dlg, "close", closed)?;
    Ok(())
}

// 待发送图片的缩略图地址。同一个 File 只建一次；移除附件后统一回收。
thread_local! {
    static PREVIEW_URLS: RefCell<std::collections::HashMap<String, String>> =
        RefCell::new(std::collections::HashMap::new());
}

fn preview_key(file: &web_sys::File) -> String {
    format!(
        "{}\x00{}\x00{}",
        file.name(),
        file.last_modified() as i64,
        file_size(file) as i64
    )
}

fn preview_url(file: &web_sys::File) -> Option<String> {
    let key = preview_key(file);
    PREVIEW_URLS.with(|map| {
        let mut map = map.borrow_mut();
        if let Some(url) = map.get(&key) {
            return Some(url.clone());
        }
        let blob: &web_sys::Blob = file.unchecked_ref();
        let url = web_sys::Url::create_object_url_with_blob(blob).ok()?;
        map.insert(key, url.clone());
        Some(url)
    })
}

fn trim_previews(keep: &std::collections::HashSet<String>) {
    PREVIEW_URLS.with(|map| {
        let mut map = map.borrow_mut();
        let stale: Vec<String> = map
            .keys()
            .filter(|key| !keep.contains(*key))
            .cloned()
            .collect();
        for key in stale {
            if let Some(url) = map.remove(&key) {
                let _ = web_sys::Url::revoke_object_url(&url);
            }
        }
    });
}

/* ---------------- 待应答卡片轮询 ---------------- */

const ASKS_MS: i32 = 3000;
/// SSE 正常时 `/asks` 兜底轮询的间隔；断线或有问询事件时立即恢复。
const ASKS_HEALTHY_MS: f64 = 10_000.0;
/// 问询请求在飞超过这个时长就当作挂起，允许重新发起一轮。
const ASKS_STUCK_MS: f64 = 30_000.0;

fn ask_card_count(doc: &Document) -> usize {
    doc.query_selector_all("#asks .ask")
        .map(|list| list.length() as usize)
        .unwrap_or(0)
}

/// 把当前问询卡片数量同步到标题行徽标与问询框控制条。
fn sync_ask_chrome(doc: &Document) {
    let count = ask_card_count(doc);
    if let Some(bar_text) = doc.get_element_by_id("asksBarText") {
        let _ = bar_text.set_text_content(Some(&format!("待回答 {count} 项")));
    }
    if let Some(head) = doc.get_element_by_id("headAsk") {
        if count == 0 {
            let _ = head.set_attribute("hidden", "");
        } else {
            let _ = head.remove_attribute("hidden");
            let _ = head.set_text_content(Some(&format!("⚑ {count}")));
        }
    }
}

/// 问询容器与控制条一起显隐；内容轮询替换后也要保持两者一致。
fn set_asks_visible(doc: &Document, visible: bool) {
    for id in ["asksWrap", "asks"] {
        let Some(el) = doc.get_element_by_id(id) else {
            continue;
        };
        if visible {
            let _ = el.remove_attribute("hidden");
        } else {
            let _ = el.set_attribute("hidden", "");
        }
    }
}

/// 问询框高度下限与上限。上限同时受聊天区高度和消息区可用空间约束：
/// 至少给消息区留 96px，避免问询框拉高后把消息内容挤没。
fn asks_height_bounds(win: &Window, doc: &Document) -> (f64, f64) {
    let frame = doc
        .get_element_by_id("chatpane")
        .map(|el| el.get_bounding_client_rect().height())
        .filter(|h| *h > 0.0)
        .unwrap_or_else(|| {
            win.inner_height()
                .ok()
                .and_then(|v| v.as_f64())
                .unwrap_or(600.0)
        });
    let min_h = 96.0_f64;
    let mut max = (frame * 0.72).max(120.0);
    if let (Some(box_el), Some(msgs)) = (
        doc.get_element_by_id("asks"),
        doc.get_element_by_id("messages"),
    ) {
        let box_h = box_el.get_bounding_client_rect().height();
        let msg_h = msgs.get_bounding_client_rect().height();
        // 问询区隐藏时高度为 0，不参与消息区空间计算。
        if box_h > 0.0 {
            let room = msg_h + box_h - 96.0;
            if room > 0.0 {
                max = max.min(room.max(min_h));
            }
        }
    }
    (min_h.min(max), max)
}

/// 写入问询框的最大高度。用 `max-height` 而不是固定 `height`：
/// 卡片内容较短时盒子只占内容高度，拖高也不会在下方留下空白；
/// 内容较长时按上限裁切并在盒子内部滚动。
fn apply_asks_height(
    wrap: &Element,
    box_el: &Element,
    h: f64,
    min: f64,
    max: f64,
) -> f64 {
    let clamped = h.clamp(min, max);
    if let Some(el) = box_el.dyn_ref::<HtmlElement>() {
        let _ = el
            .style()
            .set_property("max-height", &format!("{}px", clamped.round() as i64));
    }
    let _ = wrap.class_list().add_1("sized");
    clamped
}

fn paint_asks_min(wrap: &Element, btn: &Element, minimized: bool) {
    let _ = wrap.class_list().toggle_with_force("minimized", minimized);
    let _ = btn.set_attribute("aria-expanded", if minimized { "false" } else { "true" });
    let (label, title) = if minimized {
        ("▴ 展开", "展开问询")
    } else {
        ("▾ 最小化", "最小化问询")
    };
    let _ = btn.set_text_content(Some(label));
    let _ = btn.set_attribute("title", title);
    let _ = btn.set_attribute("aria-label", title);
}

/// 问询框控制条：上下拖动调整高度，或最小化到只留一条计数栏。
/// 高度与最小化状态记在 localStorage，轮询替换卡片内容不会把它们冲掉。
fn setup_asks_ui(win: &Window, doc: &Document) -> Result<(), JsValue> {
    sync_ask_chrome(doc);
    let Some(wrap) = doc.get_element_by_id("asksWrap") else {
        return Ok(());
    };
    let Some(box_el) = doc.get_element_by_id("asks") else {
        return Ok(());
    };
    let Some(bar) = doc.get_element_by_id("asksBar") else {
        return Ok(());
    };
    let Some(btn) = doc.get_element_by_id("asksMin") else {
        return Ok(());
    };

    if let Some(h) = local_get(win, "ocs.asksH").and_then(|v| v.parse::<f64>().ok()) {
        if h.is_finite() && h > 0.0 {
            let (min, max) = asks_height_bounds(win, doc);
            apply_asks_height(&wrap, &box_el, h, min, max);
        }
    }
    let minimized = local_get(win, "ocs.asksMin").as_deref() == Some("1");
    paint_asks_min(&wrap, &btn, minimized);

    let click = {
        let wrap = wrap.clone();
        let btn = btn.clone();
        let win = win.clone();
        Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
            ev.prevent_default();
            ev.stop_propagation();
            let next = !wrap.class_list().contains("minimized");
            paint_asks_min(&wrap, &btn, next);
            local_set(&win, "ocs.asksMin", if next { "1" } else { "0" });
        })
    };
    bind_listener(&btn, "click", click)?;

    let gen = epoch();
    let dragging = Rc::new(Cell::new(false));
    let moved_flag = Rc::new(Cell::new(false));
    let start_y = Rc::new(Cell::new(0.0));
    let start_h = Rc::new(Cell::new(0.0));
    let drag_y = Rc::new(Cell::new(0.0));
    let min_h = Rc::new(Cell::new(0.0));
    let max_h = Rc::new(Cell::new(0.0));
    let raf_id = Rc::new(Cell::new(0i32));

    let down = {
        let wrap = wrap.clone();
        let bar = bar.clone();
        let box_el = box_el.clone();
        let doc = doc.clone();
        let win = win.clone();
        let dragging = dragging.clone();
        let moved_flag = moved_flag.clone();
        let start_y = start_y.clone();
        let start_h = start_h.clone();
        let drag_y = drag_y.clone();
        let min_h = min_h.clone();
        let max_h = max_h.clone();
        let raf_id = raf_id.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            let on_btn = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest(".asks-min").ok().flatten())
                .is_some();
            if on_btn || wrap.class_list().contains("minimized") {
                return;
            }
            ev.prevent_default();
            // 拖动期间不再读布局：上下限与起始高度只在按下时取一次。
            let (lo, hi) = asks_height_bounds(&win, &doc);
            let h = box_el.get_bounding_client_rect().height();
            let y = ev.client_y() as f64;
            dragging.set(true);
            moved_flag.set(false);
            start_y.set(y);
            start_h.set(h);
            drag_y.set(y);
            min_h.set(lo);
            max_h.set(hi);
            let _ = raf_id.replace(0);
            let _ = bar.set_pointer_capture(ev.pointer_id());
            if let Some(body) = doc.body() {
                let _ = body.class_list().add_1("asks-resizing");
            }
        })
    };
    let moved = {
        let win = win.clone();
        let wrap = wrap.clone();
        let box_el = box_el.clone();
        let dragging = dragging.clone();
        let moved_flag = moved_flag.clone();
        let start_y = start_y.clone();
        let start_h = start_h.clone();
        let drag_y = drag_y.clone();
        let min_h = min_h.clone();
        let max_h = max_h.clone();
        let raf_id = raf_id.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            if !dragging.get() {
                return;
            }
            ev.prevent_default();
            moved_flag.set(true);
            drag_y.set(ev.client_y() as f64);
            if raf_id.get() != 0 {
                return;
            }
            let win = win.clone();
            let wrap = wrap.clone();
            let box_el = box_el.clone();
            let dragging = dragging.clone();
            let start_y = start_y.clone();
            let start_h = start_h.clone();
            let drag_y = drag_y.clone();
            let min_h = min_h.clone();
            let max_h = max_h.clone();
            let raf_id2 = raf_id.clone();
            let cb = Closure::<dyn FnMut()>::once_into_js(move || {
                raf_id2.set(0);
                if epoch() != gen || !dragging.get() {
                    return;
                }
                let target = start_h.get() + (start_y.get() - drag_y.get());
                apply_asks_height(&wrap, &box_el, target, min_h.get(), max_h.get());
            });
            if let Ok(id) = win.request_animation_frame(cb.unchecked_ref()) {
                raf_id.set(id);
            }
        })
    };
    let up = {
        let doc = doc.clone();
        let win = win.clone();
        let wrap = wrap.clone();
        let box_el = box_el.clone();
        let dragging = dragging.clone();
        let moved_flag = moved_flag.clone();
        let start_y = start_y.clone();
        let start_h = start_h.clone();
        let drag_y = drag_y.clone();
        let min_h = min_h.clone();
        let max_h = max_h.clone();
        let raf_id = raf_id.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |_ev: PointerEvent| {
            if !dragging.replace(false) {
                return;
            }
            let pending = raf_id.replace(0);
            if pending != 0 {
                let _ = win.cancel_animation_frame(pending);
            }
            if let Some(body) = doc.body() {
                let _ = body.class_list().remove_1("asks-resizing");
            }
            if !moved_flag.get() {
                return;
            }
            let target = start_h.get() + (start_y.get() - drag_y.get());
            apply_asks_height(&wrap, &box_el, target, min_h.get(), max_h.get());
            // 按实际渲染高度落盘：卡片较短时请求的高度会被内容高度截住。
            let actual = box_el.get_bounding_client_rect().height();
            if actual.is_finite() && actual > 0.0 {
                local_set(&win, "ocs.asksH", &format!("{}", actual.round() as i64));
            }
        })
    };

    bind_listener(&bar, "pointerdown", down)?;
    bind_listener(&bar, "pointermove", moved)?;
    bind_listeners(&bar, &["pointerup", "pointercancel"], up)?;
    Ok(())
}

fn setup_asks(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    let Some(box_el) = doc.get_element_by_id("asks") else {
        return Ok(());
    };
    if win
        .location()
        .search()
        .map(|s| s.contains("cursor="))
        .unwrap_or(false)
    {
        return Ok(());
    }
    let busy = Rc::new(Cell::new(false));
    let dirty = Rc::new(Cell::new(false));
    let last = Rc::new(Cell::new(0.0f64));
    // 当前在飞请求的开始时刻：与 last（最小间隔/健康度基准）分开，避免
    // 回到前台把 last 清零后被误判为「挂起超过 ASKS_STUCK_MS」。
    let started = Rc::new(Cell::new(0.0f64));
    // 请求被挂起后重新发起时递增；旧请求晚到的结果直接丢弃。
    let seq = Rc::new(Cell::new(0u32));
    // 只存弱引用：tick 自己也捕获 holder，强引用会成环并钉住旧页面 DOM。
    let holder: Rc<RefCell<Option<Weak<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let tick: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let busy = busy.clone();
        let dirty = dirty.clone();
        let last = last.clone();
        let started = started.clone();
        let seq = seq.clone();
        let holder = holder.clone();
        let box_el = box_el.clone();
        let session = session.to_string();
        let gen = epoch();
        Rc::new(move || {
            if epoch() != gen {
                return;
            }
            if doc.hidden() {
                dirty.set(true);
                return;
            }
            let now = js_sys::Date::now();
            // 请求挂起太久（休眠、断网、上游不响应）时放弃这一代重新发起。
            if busy.get() && now - started.get() > ASKS_STUCK_MS {
                busy.set(false);
            }
            if busy.get() {
                dirty.set(true);
                return;
            }
            if sse_hub_open() && now - last.get() < ASKS_HEALTHY_MS {
                return;
            }
            started.set(now);
            last.set(now);
            busy.set(true);
            dirty.set(false);
            let my = seq.get() + 1;
            seq.set(my);
            let win = win.clone();
            let doc = doc.clone();
            let busy = busy.clone();
            let dirty = dirty.clone();
            let holder = holder.clone();
            let seq = seq.clone();
            let session = session.clone();
            let guard = gen;
            let known = box_el.get_attribute("data-h").unwrap_or_default();
            let known = js_sys::encode_uri_component(&known)
                .as_string()
                .unwrap_or_default();
            let here = win
                .location()
                .pathname()
                .unwrap_or_default()
                + &win.location().search().unwrap_or_default();
            let next = js_sys::encode_uri_component(&here)
                .as_string()
                .unwrap_or_default();
            wasm_bindgen_futures::spawn_local(async move {
                let url = format!("/s/{session}/asks?h={known}&next={next}");
                let fetched = fetch_get(&win, &url).await;
                if epoch() != guard || seq.get() != my {
                    return;
                }
                if let Some((status, body)) = fetched {
                    if status == 200 {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                            let html = value.get("html").and_then(|v| v.as_str()).unwrap_or("");
                            if let Some(el) = doc.get_element_by_id("asks") {
                                let messages = doc.get_element_by_id("messages");
                                let was_following = following();
                                let anchor = messages
                                    .as_ref()
                                    .filter(|_| !was_following)
                                    .map(scroll_anchor);
                                el.set_inner_html(html);
                                sync_ask_customs(&doc);
                                if let Some(hash) = value.get("h").and_then(|v| v.as_str()) {
                                    let _ = el.set_attribute("data-h", hash);
                                }
                                let hidden = value
                                    .get("hidden")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                set_asks_visible(&doc, !hidden);
                                sync_ask_chrome(&doc);
                                if let Some(m) = messages {
                                    if was_following {
                                        pin_bottom(&m);
                                    } else if let Some(anchor) = anchor {
                                        apply_scroll_anchor(&doc, &m, &anchor);
                                    }
                                    update_jump(
                                        doc.query_selector(".jump").ok().flatten().as_ref(),
                                    );
                                }
                            }
                        }
                    }
                }
                busy.set(false);
                if dirty.replace(false) {
                    let next = holder.borrow().as_ref().and_then(|w| w.upgrade());
                    if let Some(f) = next {
                        f();
                    }
                }
            });
        })
    };
    *holder.borrow_mut() = Some(Rc::downgrade(&tick));
    let wake: Rc<dyn Fn()> = {
        let last = last.clone();
        let tick = tick.clone();
        Rc::new(move || {
            // 不打断在飞请求：只清掉最小间隔并触发一次，正在请求时由 dirty 合并补拉。
            last.set(0.0);
            tick();
        })
    };
    ASKS_WAKE.with(|l| *l.borrow_mut() = Some(wake));
    let interval = {
        let tick = tick.clone();
        Closure::<dyn FnMut()>::new(move || tick())
    };
    let id = win.set_interval_with_callback_and_timeout_and_arguments_0(
        interval.as_ref().unchecked_ref(),
        ASKS_MS,
    )?;
    let win = win.clone();
    mount_keep(move || {
        let _ = win.clear_interval_with_handle(id);
        ASKS_WAKE.with(|l| *l.borrow_mut() = None);
        drop(interval);
    });
    Ok(())
}

/// 单选 + 自填：答案以「最后动的一侧」为准。
///
/// 点选项时自填框里的字保留，但置灰并从表单里摘掉 `name`，提交按选项；
/// 往自填框打字则取消同一字段的选项，提交按文字。卡片会被轮询整段替换，
/// 监听挂在 `#asks` 上，替换后仍在；替换完再按新内容对齐一次。
fn setup_ask_custom(doc: &Document) -> Result<(), JsValue> {
    let Some(box_el) = doc.get_element_by_id("asks") else {
        return Ok(());
    };
    let cb = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return;
        };
        let Ok(Some(field)) = target.closest(".ask-field") else {
            return;
        };
        let Ok(Some(custom)) = field.query_selector("input.custom") else {
            return;
        };
        let Ok(custom) = custom.dyn_into::<HtmlInputElement>() else {
            return;
        };
        // 打字：取消同组选项，改由自填文字作答。点选项：文字留着，但不参与提交。
        // 只认自填框自己的 input 事件：radio 也会发 input，不能顺带把刚点的选项抹掉。
        if ev.type_() == "input"
            && target.class_list().contains("custom")
            && !custom.value().trim().is_empty()
        {
            if let Ok(radios) = field.query_selector_all("input[type=radio]") {
                for i in 0..radios.length() {
                    if let Some(radio) = radios
                        .item(i)
                        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
                    {
                        radio.set_checked(false);
                    }
                }
            }
        }
        sync_ask_custom_field(&field, &custom);
    });
    bind_listeners(box_el.as_ref(), &["input", "change"], cb)?;
    sync_ask_customs(doc);
    Ok(())
}

/// 按当前选项与文字，同步自填框的置灰、提示与是否参与提交。
fn sync_ask_custom_field(field: &Element, custom: &HtmlInputElement) {
    let Ok(radios) = field.query_selector_all("input[type=radio]") else {
        return;
    };
    if radios.length() == 0 {
        return;
    }
    // 名字先记下来：选中选项时摘掉 name，改回打字时再挂回去。
    let name = custom
        .get_attribute("name")
        .filter(|v| !v.is_empty())
        .or_else(|| custom.get_attribute("data-name"))
        .unwrap_or_default();
    if !name.is_empty() {
        let _ = custom.set_attribute("data-name", &name);
    }
    let checked = field
        .query_selector("input[type=radio]:checked")
        .ok()
        .flatten()
        .and_then(|el| el.dyn_into::<HtmlInputElement>().ok());
    let text = custom.value().trim().to_string();
    let off = checked
        .as_ref()
        .map(|radio| !text.is_empty() && radio.value() != text)
        .unwrap_or(false);
    let _ = custom.class_list().toggle_with_force("inactive", off);
    if off {
        let _ = custom.set_attribute("title", "已选中上面的选项，这里填的字不会提交");
    } else {
        let _ = custom.remove_attribute("title");
    }
    if checked.is_some() {
        let _ = custom.remove_attribute("name");
    } else if custom.get_attribute("name").is_none() && !name.is_empty() {
        let _ = custom.set_attribute("name", &name);
    }
}

/// 卡片被轮询替换后重新对齐：服务端默认带出的选中项同样要摘掉自填框的 name。
fn sync_ask_customs(doc: &Document) {
    let Ok(Some(box_el)) = doc.query_selector("#asks") else {
        return;
    };
    let Ok(fields) = box_el.query_selector_all(".ask-field") else {
        return;
    };
    for i in 0..fields.length() {
        let Some(field) = fields
            .item(i)
            .and_then(|node| node.dyn_into::<Element>().ok())
        else {
            continue;
        };
        let Ok(Some(custom)) = field.query_selector("input.custom") else {
            continue;
        };
        if let Ok(custom) = custom.dyn_into::<HtmlInputElement>() {
            sync_ask_custom_field(&field, &custom);
        }
    }
}

/// 待发送队列：改投递方式 / 取消。按钮由服务端片段渲染，监听挂在稳定的聊天栏上，
/// 片段被轮询替换后不会丢。
fn setup_inbox(
    win: &Window,
    doc: &Document,
    session: &str,
    live: Option<Rc<dyn Fn()>>,
) -> Result<(), JsValue> {
    let Some(chat) = doc.get_element_by_id("chatpane") else {
        return Ok(());
    };
    let win = win.clone();
    let doc = doc.clone();
    let session = session.to_string();
    let gen = epoch();
    let busy: Rc<RefCell<BTreeSet<String>>> = Rc::new(RefCell::new(BTreeSet::new()));
    let click = Closure::<dyn FnMut(MouseEvent)>::new(move |ev: MouseEvent| {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
            return;
        };
        let Ok(Some(button)) = target.closest("button[data-inbox-op]") else {
            return;
        };
        let Some(item) = button.closest(".inbox-item").ok().flatten() else {
            return;
        };
        let id = item.get_attribute("data-inbox-id").unwrap_or_default();
        if id.is_empty() {
            return;
        }
        ev.prevent_default();
        // 同一条队列项一次只允许一个操作在飞，连点不重复提交。
        if !busy.borrow_mut().insert(id.clone()) {
            return;
        }
        let _ = button.set_attribute("disabled", "");
        let op = button.get_attribute("data-inbox-op").unwrap_or_default();
        let delivery = item.get_attribute("data-delivery").unwrap_or_default();
        let url = format!("/api/session/{session}/inbox/{id}");
        let session = session.clone();
        let win = win.clone();
        let doc = doc.clone();
        let live = live.clone();
        let busy = busy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let ok = if op == "cancel" {
                send_json(&win, "DELETE", &url, None).await
            } else {
                let next = if delivery == "steer" { "queue" } else { "steer" };
                let body = format!("{{\"delivery\":\"{next}\"}}");
                send_json(&win, "PATCH", &url, Some(&body)).await
            };
            if epoch() != gen || current_session(&doc) != session {
                return;
            }
            busy.borrow_mut().remove(&id);
            let _ = button.remove_attribute("disabled");
            match (ok, op.as_str()) {
                (Some(true), "cancel") => show_toast(&win, &doc, "已取消该条待发送消息", "ok"),
                (Some(true), _) => {
                    let text = if delivery == "steer" {
                        "投递方式已改为:排队"
                    } else {
                        "投递方式已改为:插话"
                    };
                    show_toast(&win, &doc, text, "ok");
                }
                (_, "cancel") => show_toast(&win, &doc, "取消失败", "bad"),
                _ => show_toast(&win, &doc, "修改投递方式失败", "bad"),
            }
            // 直接拉一次增量对账：队列指纹没变也不用重建片段。
            if let Some(live) = live {
                live();
            }
        });
    });
    bind_listener(&chat, "click", click)?;
    Ok(())
}

/// Esc 上膛后的有效期（毫秒），与旧版 `INTERRUPT_ARM_MS` 一致。
const INTERRUPT_ARM_MS: i32 = 5000;

fn paint_interrupt_hint(doc: &Document, armed: bool) {
    let Some(hint) = doc.query_selector("#progress .phint").ok().flatten() else {
        return;
    };
    if armed {
        hint.set_inner_html("<b>esc</b> 再按一次中断");
    } else {
        hint.set_inner_html("<b>esc</b> interrupt");
    }
}

/// POST 并读回正文：中断接口要判断 `interrupted`，不能只看状态码。
async fn fetch_post_json(win: &Window, url: &str, csrf: &str) -> Option<(u16, String)> {
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_mode(web_sys::RequestMode::SameOrigin);
    if !csrf.is_empty() {
        let headers = web_sys::Headers::new().ok()?;
        headers.set("x-ocs-csrf", csrf).ok()?;
        init.set_headers(&headers);
    }
    let req = web_sys::Request::new_with_str_and_init(url, &init).ok()?;
    let value = wasm_bindgen_futures::JsFuture::from(win.fetch_with_request(&req))
        .await
        .ok()?;
    let resp: web_sys::Response = value.dyn_into().ok()?;
    let status = resp.status();
    let text = wasm_bindgen_futures::JsFuture::from(resp.text().ok()?)
        .await
        .ok()?
        .as_string()?;
    Some((status, text))
}

/// 中断之后把 `delivery=queue` 的待发送正文改成插话。
///
/// 排队语义是「等下一个回合边界」，回合被打断之后就再没有边界了，
/// 这些消息会一直躺在队列里；改成 steer 服务器才会接着跑（旧版 resumeQueued）。
async fn resume_queued(
    win: &Window,
    base: &str,
    doc: &Document,
    session: &str,
    gen: u32,
) -> usize {
    let fetched = fetch_get(win, &format!("{base}/inbox")).await;
    if epoch() != gen || current_session(doc) != session {
        return 0;
    }
    let Some((200, body)) = fetched else {
        return 0;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return 0;
    };
    let Some(items) = value.get("data").and_then(|v| v.as_array()) else {
        return 0;
    };
    let mut count = 0;
    for item in items {
        if epoch() != gen || current_session(doc) != session {
            break;
        }
        if item.get("type").and_then(|v| v.as_str()) != Some("user")
            || item.get("delivery").and_then(|v| v.as_str()) != Some("queue")
        {
            continue;
        }
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let url = format!("{base}/inbox/{id}");
        if send_json(win, "PATCH", &url, Some("{\"delivery\":\"steer\"}")).await == Some(true) {
            count += 1;
        }
    }
    count
}

/// Esc 中断：第一下上膛（5 秒内有效），第二下才真打断，并把排队消息接着发出去。
/// 与旧版 `requestInterrupt` / `interrupt` 同一套语义。
fn setup_interrupt_keys(
    win: &Window,
    doc: &Document,
    session: &str,
    live: Option<Rc<dyn Fn()>>,
) -> Result<(), JsValue> {
    let win = win.clone();
    let doc = doc.clone();
    let gen = epoch();
    let armed = Rc::new(Cell::new(false));
    let timer = Rc::new(Cell::new(0i32));

    let disarm: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let armed = armed.clone();
        let timer = timer.clone();
        Rc::new(move || {
            if !armed.replace(false) && timer.get() == 0 {
                return;
            }
            let handle = timer.replace(0);
            if handle != 0 {
                let _ = win.clear_timeout_with_handle(handle);
            }
            paint_interrupt_hint(&doc, false);
        })
    };

    let arm: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let armed = armed.clone();
        let timer = timer.clone();
        let disarm = disarm.clone();
        Rc::new(move || {
            armed.set(true);
            paint_interrupt_hint(&doc, true);
            show_toast(&win, &doc, "再按一次 Esc 中断当前回合（5 秒内）", "warn");
            let handle = timer.replace(0);
            if handle != 0 {
                let _ = win.clear_timeout_with_handle(handle);
            }
            let d = disarm.clone();
            let timer2 = timer.clone();
            let cb = Closure::<dyn FnMut()>::once_into_js(move || {
                if epoch() != gen {
                    return;
                }
                timer2.set(0);
                d();
            });
            if let Ok(handle) = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                cb.unchecked_ref(),
                INTERRUPT_ARM_MS,
            ) {
                timer.set(handle);
            }
        })
    };

    let session = session.to_string();
    let running = Rc::new(Cell::new(false));
    let run: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let live = live.clone();
        let session = session.clone();
        let running = running.clone();
        Rc::new(move || {
            if running.replace(true) {
                return;
            }
            let win = win.clone();
            let doc = doc.clone();
            let live = live.clone();
            let session = session.clone();
            let running = running.clone();
            let base = format!("/api/session/{session}");
            let url = format!("{base}/interrupt?resume=true");
            wasm_bindgen_futures::spawn_local(async move {
                let fetched = fetch_post_json(&win, &url, "").await;
                if epoch() != gen || current_session(&doc) != session {
                    return;
                }
                let Some((status, body)) = fetched else {
                    running.set(false);
                    show_toast(&win, &doc, "中断失败：网络错误", "bad");
                    return;
                };
                let value =
                    serde_json::from_str::<serde_json::Value>(&body).unwrap_or(serde_json::Value::Null);
                let interrupted = value
                    .get("interrupted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !interrupted {
                    running.set(false);
                    let text = if status == 200 {
                        "当前没有正在执行的回合"
                    } else {
                        "中断失败"
                    };
                    show_toast(&win, &doc, text, "warn");
                    return;
                }
                let n = resume_queued(&win, &base, &doc, &session, gen).await;
                if epoch() != gen || current_session(&doc) != session {
                    return;
                }
                running.set(false);
                if n > 0 {
                    show_toast(
                        &win,
                        &doc,
                        &format!("已中断当前回合 · {n} 条排队消息接着发出"),
                        "ok",
                    );
                } else {
                    show_toast(&win, &doc, "已中断当前回合", "ok");
                }
                // 运行状态、进度条与中断按钮由增量对账刷新。
                if let Some(live) = live {
                    live();
                }
            });
        })
    };

    // 面板的 /interrupt 与 Ctrl+C 的撤销上膛，走同一套状态。
    {
        let run = run.clone();
        let disarm = disarm.clone();
        let on_interrupt = Closure::<dyn FnMut(Event)>::new(move |_ev: Event| {
            if epoch() != gen {
                return;
            }
            disarm();
            run();
        });
        bind_listener(&win, "ocs-interrupt", on_interrupt)?;
    }
    {
        let disarm = disarm.clone();
        let on_disarm = Closure::<dyn FnMut(Event)>::new(move |_ev: Event| {
            if epoch() != gen {
                return;
            }
            disarm();
        });
        bind_listener(&win, "ocs-disarm", on_disarm)?;
    }
    // 工具栏「中断」也走这条路径：带 resume=true 并唤醒排队消息，避免整页 POST
    // 丢掉地址里的 cursor/side/composer 等参数。
    if let Some(form) = doc.get_element_by_id("interruptForm") {
        let run = run.clone();
        let disarm = disarm.clone();
        let submit = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
            if epoch() != gen {
                return;
            }
            ev.prevent_default();
            disarm();
            run();
        });
        bind_listener(&form, "submit", submit)?;
    }

    let bind = win.clone();
    let key = Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
        if epoch() != gen || ev.is_composing() || ev.default_prevented() {
            return;
        }
        let dialog_open = doc
            .query_selector("dialog[open]")
            .ok()
            .flatten()
            .is_some();
        // Ctrl/Cmd+P：任意位置打开命令面板。
        if (ev.ctrl_key() || ev.meta_key())
            && !ev.alt_key()
            && !ev.shift_key()
            && ev.key().eq_ignore_ascii_case("p")
        {
            if dialog_open {
                return;
            }
            ev.prevent_default();
            if let Some(input) = doc
                .get_element_by_id("input")
                .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
            {
                let _ = input.focus();
            }
            open_commands(&win, &doc, true);
            if commands_visible(&doc) && !url_flag(&win, "cmd") {
                url_set(&win, "cmd", Some("1"), true);
            }
            return;
        }
        // End：焦点不在输入框时跳回最新消息。
        if ev.key() == "End" && !ev.alt_key() && !ev.ctrl_key() && !ev.meta_key() && !ev.shift_key()
        {
            let in_field = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .map(|el| {
                    matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA")
                        || el
                            .dyn_ref::<HtmlElement>()
                            .map(|el| el.is_content_editable())
                            .unwrap_or(false)
                })
                .unwrap_or(false);
            if !in_field && !dialog_open {
                ev.prevent_default();
                jump_to_latest(&doc);
            }
            return;
        }
        // Shift+Tab：切到下一个智能体（TUI 的 agent.cycle）。
        if ev.key() == "Tab"
            && ev.shift_key()
            && !ev.alt_key()
            && !ev.ctrl_key()
            && !ev.meta_key()
        {
            if dialog_open || CMD_OPEN.with(|c| c.get()) {
                return;
            }
            ev.prevent_default();
            cycle_agent(&win, &doc);
            return;
        }
        if ev.key() != "Escape" {
            return;
        }
        // 有对话框打开时 Esc 归它（原生 <dialog> 自己会关）。
        if dialog_open {
            return;
        }
        // 面板开着时 Esc 只关面板，不去中断会话。
        if CMD_OPEN.with(|c| c.get()) {
            ev.prevent_default();
            close_commands(&doc);
            return;
        }
        ev.prevent_default();
        if armed.get() {
            disarm();
            run();
        } else {
            arm();
        }
    });
    bind_listener(&bind, "keydown", key)?;
    Ok(())
}

const MAX_FILES: usize = 10;
const MAX_FILE_BYTES: f64 = 20.0 * 1024.0 * 1024.0;

fn setup_attach(win: &Window, doc: &Document, session: &str) -> Result<(), JsValue> {
    let Some(form) = doc.get_element_by_id("sendform") else {
        return Ok(());
    };
    let Some(input) = form.query_selector("input[type=file]").ok().flatten() else {
        return Ok(());
    };
    let input: HtmlInputElement = input.dyn_into()?;
    let Some(list) = doc.get_element_by_id("attachList") else {
        return Ok(());
    };
    let comp = doc.get_element_by_id("composer");
    let btn = doc.get_element_by_id("btnComposer");

    // 移除单个附件：重建 FileList 后重绘。
    let remove = {
        let win = win.clone();
        let doc = doc.clone();
        let list = list.clone();
        let input = input.clone();
        let session = session.to_string();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if let Ok(Some(button)) = target.closest("button[data-index]") {
                ev.prevent_default();
                let index = button
                    .get_attribute("data-index")
                    .and_then(|v| v.parse::<usize>().ok());
                let Some(index) = index else {
                    return;
                };
                let mut files = collect_files(&input);
                if index < files.len() {
                    files.remove(index);
                }
                let _ = apply_files(&input, &files);
                attach_remember(&input, &session);
                attach_save(&win, &session, &files);
                paint_attach(&doc, &list, &input, 0);
                return;
            }
            // 图片 chip 本体点开预览；右下角的 × 仍然只负责移除。
            if let Some(chip) = target.closest(".achip.img").ok().flatten() {
                ev.prevent_default();
                let src = chip.get_attribute("data-preview").unwrap_or_default();
                let name = chip
                    .get_attribute("data-name")
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| "图片".to_string());
                open_image(&doc, &src, &name, None, false);
            }
        })
    };
    bind_listener(&list, "click", remove)?;

    let preview_key = {
        let doc = doc.clone();
        Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
            if ev.key() != "Enter" && ev.key() != " " {
                return;
            }
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if target.closest("button").ok().flatten().is_some() {
                return;
            }
            let Some(chip) = target.closest(".achip.img").ok().flatten() else {
                return;
            };
            ev.prevent_default();
            let src = chip.get_attribute("data-preview").unwrap_or_default();
            let name = chip
                .get_attribute("data-name")
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| "图片".to_string());
            open_image(&doc, &src, &name, None, false);
        })
    };
    bind_listener(&list, "keydown", preview_key)?;

    let changed = {
        let win = win.clone();
        let doc = doc.clone();
        let list = list.clone();
        let input = input.clone();
        let session = session.to_string();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            let files = collect_files(&input);
            attach_remember(&input, &session);
            attach_save(&win, &session, &files);
            paint_attach(&doc, &list, &input, 0);
        })
    };
    bind_listener(&input, "change", changed)?;

    // 粘贴截图：文件进待发送列表，文字照旧交给浏览器。
    if let Some(textarea) = doc.get_element_by_id("input") {
        let paste = {
            let win = win.clone();
            let doc = doc.clone();
            let list = list.clone();
            let input = input.clone();
            let session = session.to_string();
            Closure::<dyn FnMut(web_sys::ClipboardEvent)>::new(
                move |ev: web_sys::ClipboardEvent| {
                    let Some(data) = ev.clipboard_data() else {
                        return;
                    };
                    let Some(files) = data.files() else {
                        return;
                    };
                    if files.length() == 0 {
                        return;
                    }
                    // 不拦默认行为：剪贴板里同时有文字时，文字照旧落进输入框。
                    append_files(
                        &win,
                        &doc,
                        &list,
                        &input,
                        files_from(&files),
                        &session,
                    );
                },
            )
        };
        bind_listener(&textarea, "paste", paste)?;
    }

    if let Some(comp) = comp {
        let over = {
            let comp = comp.clone();
            Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |ev: web_sys::DragEvent| {
                let Some(data) = ev.data_transfer() else {
                    return;
                };
                ev.prevent_default();
                data.set_drop_effect("copy");
                let _ = comp.class_list().add_1("dragover");
            })
        };
        bind_listener(&comp, "dragover", over)?;

        let leave = {
            let comp = comp.clone();
            Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |_ev: web_sys::DragEvent| {
                let _ = comp.class_list().remove_1("dragover");
            })
        };
        bind_listener(&comp, "dragleave", leave)?;

        let drop = {
            let win = win.clone();
            let doc = doc.clone();
            let list = list.clone();
            let input = input.clone();
            let comp = comp.clone();
            let btn = btn.clone();
            let session = session.to_string();
            Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |ev: web_sys::DragEvent| {
                let Some(data) = ev.data_transfer() else {
                    return;
                };
                let Some(files) = data.files() else {
                    return;
                };
                if files.length() == 0 {
                    return;
                }
                ev.prevent_default();
                let _ = comp.class_list().remove_1("dragover");
                // 收起状态拖文件进来时，顺手把输入区拉开。
                if comp.class_list().contains("collapsed") {
                    local_set(&win, "ocs.composerHidden", "0");
                    if let Some(btn) = btn.as_ref() {
                        paint_composer(&comp, btn, false);
                    }
                }
                append_files(
                    &win,
                    &doc,
                    &list,
                    &input,
                    files_from(&files),
                    &session,
                );
            })
        };
        bind_listener(&comp, "drop", drop)?;
    }

    paint_attach(doc, &list, &input, 0);
    attach_restore(win, doc, &list, &input, session);
    Ok(())
}

fn collect_files(input: &HtmlInputElement) -> Vec<web_sys::File> {
    let mut out = Vec::new();
    if let Some(files) = input.files() {
        for i in 0..files.length() {
            if let Some(file) = files.get(i) {
                out.push(file);
            }
        }
    }
    out
}

fn files_from(list: &web_sys::FileList) -> Vec<web_sys::File> {
    let mut out = Vec::new();
    for i in 0..list.length() {
        if let Some(file) = list.get(i) {
            out.push(file);
        }
    }
    out
}

fn file_size(file: &web_sys::File) -> f64 {
    js_sys::Reflect::get(file.as_ref(), &JsValue::from_str("size"))
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

fn apply_files(input: &HtmlInputElement, files: &[web_sys::File]) -> Result<(), JsValue> {
    let data = web_sys::DataTransfer::new()?;
    for file in files {
        let _ = data.items().add_with_file(file)?;
    }
    input.set_files(data.files().as_ref());
    Ok(())
}

fn append_files(
    win: &Window,
    doc: &Document,
    list: &Element,
    input: &HtmlInputElement,
    new_files: Vec<web_sys::File>,
    session: &str,
) {
    let mut files = collect_files(input);
    let mut skipped = 0usize;
    for file in new_files {
        if files.len() >= MAX_FILES || file_size(&file) > MAX_FILE_BYTES {
            skipped += 1;
            continue;
        }
        files.push(file);
    }
    let _ = apply_files(input, &files);
    attach_remember(input, session);
    attach_save(win, session, &files);
    paint_attach(doc, list, input, skipped);
}

fn paint_attach(doc: &Document, list: &Element, input: &HtmlInputElement, skipped: usize) {
    let files = collect_files(input);
    let mut html = String::new();
    // 正文中确认过的 @ 引用与文件附件同一排显示；删掉正文里的 @ 即消失。
    let text = doc
        .get_element_by_id("input")
        .and_then(|el| el.dyn_into::<HtmlTextAreaElement>().ok())
        .map(|el| el.value())
        .unwrap_or_default();
    let skill_hits = SKILL_HITS.with(|h| h.borrow().clone());
    for id in logic::mention_refs(&text, &skill_hits) {
        let name = skill_hits.get(&id).cloned().unwrap_or(id);
        html.push_str(&format!(
            "<span class=\"achip ref skill\" title=\"正文里的 @ 技能,发送时会作为 skills 带上(删掉正文里的那个 @ 即取消)\"><span class=\"aname\">{}</span><span class=\"asize\">技能</span></span>",
            escape_html(&name)
        ));
    }
    let refs = MENTION_HITS.with(|h| logic::mention_refs(&text, &h.borrow()));
    for path in refs {
        // 同名时技能优先，不再重复显示成文件引用。
        if skill_hits.contains_key(&path) {
            continue;
        }
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        html.push_str(&format!(
            "<span class=\"achip ref\" title=\"正文里的 @ 引用,发送时会作为文件一起带上(删掉正文里的那个 @ 即取消)\"><span class=\"aname\">{}</span><span class=\"asize\">@ 引用</span></span>",
            escape_html(&name)
        ));
    }
    let mut keep = std::collections::HashSet::new();
    for (index, file) in files.iter().enumerate() {
        let name = file.name();
        let size = format_bytes(file_size(file));
        // 图片给缩略图，点开就是预览；其它附件保持原来的名字 + 大小。
        if file.type_().starts_with("image/") {
            if let Some(url) = preview_url(file) {
                keep.insert(preview_key(file));
                html.push_str(&format!(
                    "<span class=\"achip img\" data-preview=\"{}\" data-name=\"{}\" role=\"button\" tabindex=\"0\" title=\"点击查看\"><img class=\"achip-img\" alt=\"\" src=\"{}\"><span class=\"aname\">{}</span><span class=\"asize\">{}</span><button type=\"button\" data-index=\"{index}\" aria-label=\"移除附件\" title=\"移除\">×</button></span>",
                    escape_html(&url),
                    escape_html(&name),
                    escape_html(&url),
                    escape_html(&name),
                    size,
                ));
                continue;
            }
        }
        html.push_str(&format!(
            "<span class=\"achip\"><span class=\"aname\">{}</span><span class=\"asize\">{}</span><button type=\"button\" data-index=\"{index}\" aria-label=\"移除附件\" title=\"移除\">×</button></span>",
            escape_html(&name),
            size,
        ));
    }
    trim_previews(&keep);
    if skipped > 0 {
        html.push_str(&format!(
            "<span class=\"attach-note\">已忽略 {skipped} 个超出上限的附件（单个不超过 20 MB，最多 10 个）</span>"
        ));
    }
    list.set_inner_html(&html);
}

fn format_bytes(bytes: f64) -> String {
    if bytes < 1024.0 {
        format!("{bytes:.0} B")
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KB", bytes / 1024.0)
    } else {
        format!("{:.1} MB", bytes / (1024.0 * 1024.0))
    }
}

/* ---------------- 待发送附件的会话缓存与刷新恢复 ---------------- */

const ATTACH_DB: &str = "ocs-attach";
const ATTACH_STORE: &str = "files";
const ATTACH_TAB_KEY: &str = "ocs.attachTab";
/// 标签页异常退出留下的记录没人再引用，超过这个时间在下次加载时清掉。
const ATTACH_MAX_AGE_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;

thread_local! {
    /// 切标签是同文档换 body，File 对象还在内存里；按会话存一份，切回来直接回填。
    static ATTACH_CACHE: RefCell<HashMap<String, Vec<web_sys::File>>> =
        RefCell::new(HashMap::new());
    static ATTACH_PRUNED: Cell<bool> = Cell::new(false);
}

fn attach_session(doc: &Document) -> String {
    doc.get_element_by_id("chat-shell")
        .and_then(|el| el.get_attribute("data-session-id"))
        .unwrap_or_default()
}

/// 每个标签页一个随机 id，放在 sessionStorage：刷新仍在，其他标签页互不可见。
fn attach_tab(win: &Window) -> String {
    if let Some(id) = session_get(win, ATTACH_TAB_KEY) {
        if !id.is_empty() {
            return id;
        }
    }
    let id = format!(
        "{:x}{:x}",
        js_sys::Date::now() as u64,
        (js_sys::Math::random() * 1e12) as u64
    );
    session_set(win, ATTACH_TAB_KEY, &id);
    id
}

fn attach_key(win: &Window, session: &str) -> Option<String> {
    if session.is_empty() {
        return None;
    }
    Some(format!("{}|{}", attach_tab(win), session))
}

/// 打开附件库；首次使用时建 `files` 对象仓。每笔操作都是独立连接，
/// 用完就关，避免测试或关页面时 `deleteDatabase` 被挂起的连接卡住。
fn attach_db(win: &Window, ready: impl FnOnce(web_sys::IdbDatabase) + 'static) {
    let Some(factory) = win.indexed_db().ok().flatten() else {
        return;
    };
    let Ok(req) = factory.open_with_u32(ATTACH_DB, 1) else {
        return;
    };
    let upgrade = {
        let req = req.clone();
        Closure::once_into_js(move |_ev: web_sys::IdbVersionChangeEvent| {
            if let Ok(value) = req.result() {
                if let Some(db) = value.dyn_ref::<web_sys::IdbDatabase>() {
                    let _ = db.create_object_store(ATTACH_STORE);
                }
            }
        })
    };
    req.set_onupgradeneeded(Some(upgrade.unchecked_ref()));
    let done = {
        let req = req.clone();
        Closure::once_into_js(move |_ev: web_sys::Event| {
            if let Ok(value) = req.result() {
                if let Some(db) = value.dyn_ref::<web_sys::IdbDatabase>() {
                    ready(db.clone());
                    db.close();
                }
            }
        })
    };
    req.set_onsuccess(Some(done.unchecked_ref()));
}

fn attach_save(win: &Window, session: &str, files: &[web_sys::File]) {
    let Some(key) = attach_key(win, session) else {
        return;
    };
    if files.is_empty() {
        attach_delete(win, session);
        return;
    }
    let array = js_sys::Array::new();
    for file in files {
        array.push(file.as_ref());
    }
    let record = js_sys::Object::new();
    let _ = js_sys::Reflect::set(
        &record,
        &JsValue::from_str("savedAt"),
        &JsValue::from_f64(js_sys::Date::now()),
    );
    let _ = js_sys::Reflect::set(&record, &JsValue::from_str("files"), &array);
    attach_db(win, move |db| {
        let Ok(tx) = db.transaction_with_str_and_mode(
            ATTACH_STORE,
            web_sys::IdbTransactionMode::Readwrite,
        ) else {
            return;
        };
        let Ok(store) = tx.object_store(ATTACH_STORE) else {
            return;
        };
        let _ = store.put_with_key(&record, &JsValue::from_str(&key));
    });
}

fn attach_delete(win: &Window, session: &str) {
    let Some(key) = attach_key(win, session) else {
        return;
    };
    attach_db(win, move |db| {
        let Ok(tx) = db.transaction_with_str_and_mode(
            ATTACH_STORE,
            web_sys::IdbTransactionMode::Readwrite,
        ) else {
            return;
        };
        let Ok(store) = tx.object_store(ATTACH_STORE) else {
            return;
        };
        let _ = store.delete(&JsValue::from_str(&key));
    });
}

fn attach_load(win: &Window, session: &str, done: impl FnOnce(Vec<web_sys::File>) + 'static) {
    let Some(key) = attach_key(win, session) else {
        return;
    };
    attach_db(win, move |db| {
        let Ok(tx) = db
            .transaction_with_str_and_mode(ATTACH_STORE, web_sys::IdbTransactionMode::Readonly)
        else {
            return;
        };
        let Ok(store) = tx.object_store(ATTACH_STORE) else {
            return;
        };
        let Ok(req) = store.get(&JsValue::from_str(&key)) else {
            return;
        };
        let success = {
            let req = req.clone();
            Closure::once_into_js(move |_ev: web_sys::Event| {
                let Ok(value) = req.result() else {
                    return;
                };
                if value.is_undefined() || value.is_null() {
                    done(Vec::new());
                    return;
                }
                let stored = js_sys::Reflect::get(&value, &JsValue::from_str("files"))
                    .unwrap_or(JsValue::NULL);
                let Ok(array) = stored.dyn_into::<js_sys::Array>() else {
                    done(Vec::new());
                    return;
                };
                let mut files = Vec::new();
                for item in array.iter() {
                    if let Ok(file) = item.dyn_into::<web_sys::File>() {
                        files.push(file);
                    }
                }
                done(files);
            })
        };
        req.set_onsuccess(Some(success.unchecked_ref()));
    });
}

fn attach_prune(win: &Window) {
    attach_db(win, |db| {
        let Ok(tx) = db.transaction_with_str_and_mode(
            ATTACH_STORE,
            web_sys::IdbTransactionMode::Readwrite,
        ) else {
            return;
        };
        let Ok(store) = tx.object_store(ATTACH_STORE) else {
            return;
        };
        let Ok(req) = store.open_cursor() else {
            return;
        };
        let success = {
            let req = req.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let Ok(value) = req.result() else {
                    return;
                };
                let Ok(cursor) = value.dyn_into::<web_sys::IdbCursorWithValue>() else {
                    return;
                };
                let saved = cursor
                    .value()
                    .ok()
                    .and_then(|v| js_sys::Reflect::get(&v, &JsValue::from_str("savedAt")).ok())
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0);
                if js_sys::Date::now() - saved > ATTACH_MAX_AGE_MS {
                    let _ = cursor.delete();
                }
                let _ = cursor.continue_();
            })
        };
        req.set_onsuccess(Some(success.as_ref().unchecked_ref()));
        success.forget();
    });
}

fn attach_prune_once(win: &Window) {
    if ATTACH_PRUNED.with(|done| done.replace(true)) {
        return;
    }
    attach_prune(win);
}

fn attach_remember(input: &HtmlInputElement, session: &str) {
    let files = collect_files(input);
    ATTACH_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if files.is_empty() {
            cache.remove(session);
        } else {
            cache.insert(session.to_string(), files);
        }
    });
}

fn attach_restore(
    win: &Window,
    doc: &Document,
    list: &Element,
    input: &HtmlInputElement,
    session: &str,
) {
    attach_prune_once(win);
    // 切标签走内存，刷新走 IndexedDB；有内存记录时它就是这一代的最新状态。
    let cached = ATTACH_CACHE.with(|cache| cache.borrow().get(session).cloned());
    if let Some(files) = cached {
        if !files.is_empty() && collect_files(input).is_empty() {
            let _ = apply_files(input, &files);
            paint_attach(doc, list, input, 0);
        }
        return;
    }
    let doc = doc.clone();
    let list = list.clone();
    let input = input.clone();
    let session = session.to_string();
    attach_load(win, &session.clone(), move |files| {
        if files.is_empty() || !collect_files(&input).is_empty() {
            return;
        }
        // 取回期间又切了会话，就别把旧会话的附件塞进新页面。
        if attach_session(&doc) != session {
            return;
        }
        let _ = apply_files(&input, &files);
        attach_remember(&input, &session);
        paint_attach(&doc, &list, &input, 0);
    });
}

fn set_side_cookie(doc: &Document, open: bool) {
    // web-sys 把 Document.cookie 放在 HtmlDocument 上；用 Reflect 直接写属性，
    // 避免为了一个设置器再拉一个 feature。
    let value = format!(
        "ocs_side={}; Path=/; SameSite=Lax; Max-Age=31536000",
        if open { "1" } else { "0" }
    );
    let _ = js_sys::Reflect::set(
        doc.as_ref(),
        &JsValue::from_str("cookie"),
        &JsValue::from_str(&value),
    );
}

fn local_get(win: &Window, key: &str) -> Option<String> {
    win.local_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(key).ok().flatten())
}

fn local_set(win: &Window, key: &str, value: &str) {
    if let Ok(Some(storage)) = win.local_storage() {
        let _ = storage.set_item(key, value);
    }
}

/* 标签列表同时写一份 cookie：整页导航时服务端读不到 localStorage，只能按
 * cookie 渲染首帧标签栏。两边写同一份列表，导航前后标签栏才不会先少后多。 */
fn write_cookie(doc: &Document, value: &str) {
    let _ = js_sys::Reflect::set(
        doc.as_ref(),
        &JsValue::from_str("cookie"),
        &JsValue::from_str(value),
    );
}

fn read_cookie(doc: &Document, name: &str) -> Option<String> {
    let value = js_sys::Reflect::get(doc.as_ref(), &JsValue::from_str("cookie")).ok()?;
    let raw = value.as_string()?;
    for part in raw.split(';') {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        if key.trim() == name {
            return Some(value.trim().to_string());
        }
    }
    None
}

/// 写 localStorage 并同步 cookie。cookie 值用 `encodeURIComponent` 编码，
/// 与服务端 `web::tabs` 的百分号编码一致。
fn save_tabs(win: &Window, doc: &Document, list: &[logic::Tab]) {
    local_set(win, "ocs.tabs", &format_tabs(list));
    let encoded = js_sys::encode_uri_component(&format_tabs_cookie(list));
    write_cookie(
        doc,
        &format!(
            "ocs_tabs={}; Path=/; SameSite=Lax; Max-Age=31536000",
            String::from(encoded)
        ),
    );
}

/// localStorage 里没有时（比如之前一直无脚本浏览，只有服务端写的 cookie），
/// 用 cookie 里的列表兜底，别把用户已有的标签丢掉。
fn cookie_tabs(doc: &Document) -> Vec<logic::Tab> {
    let Some(raw) = read_cookie(doc, "ocs_tabs") else {
        return Vec::new();
    };
    js_sys::decode_uri_component(&raw)
        .map(|text| parse_tabs(&String::from(text)))
        .unwrap_or_default()
}

fn local_remove(win: &Window, key: &str) {
    if let Ok(Some(storage)) = win.local_storage() {
        let _ = storage.remove_item(key);
    }
}

/// 只改 localStorage：cookie 已由服务端在 303 时摘过，`setup_tabs` 随后
/// 还会按清理后的列表重写一遍存储。
fn evict_stored_tab(win: &Window, id: &str) {
    let Some(text) = local_get(win, "ocs.tabs") else {
        return;
    };
    let mut list = parse_tabs(&text);
    let before = list.len();
    list.retain(|tab| tab.id != id);
    if list.len() != before {
        local_set(win, "ocs.tabs", &format_tabs(&list));
    }
}

fn session_get(win: &Window, key: &str) -> Option<String> {
    win.session_storage()
        .ok()
        .flatten()
        .and_then(|s| s.get_item(key).ok().flatten())
}

fn session_set(win: &Window, key: &str, value: &str) {
    if let Ok(Some(storage)) = win.session_storage() {
        let _ = storage.set_item(key, value);
    }
}

fn session_remove(win: &Window, key: &str) {
    if let Ok(Some(storage)) = win.session_storage() {
        let _ = storage.remove_item(key);
    }
}
