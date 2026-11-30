//! 会话页的浏览器交互：分栏拖拽、Enter 发送、滚动记忆、提示条。
//!
//! 由 `wasm-bindgen` 生成的胶水在页面加载后调用 [`start`]。所有元素都按
//! SSR 模板里的 id 查找；找不到就安静退出，保证无脚本/旧页面不受影响。

mod logic;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{
    Document, Element, HtmlElement, HtmlFormElement, HtmlTextAreaElement, KeyboardEvent,
    MouseEvent, PointerEvent, Window,
};

use logic::{
    clamp_side, escape_html, format_memo, format_tabs, move_tab, near_bottom,
    neighbor_after_close, parse_memo, parse_tabs, scroll_target, touch_tab, ScrollMemo,
};

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let win = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let doc = win
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    // 列表页也有顶栏：即时筛选不依赖会话页元素。
    setup_topbar(&win, &doc)?;
    let Some(shell) = doc.get_element_by_id("chat-shell") else {
        return Ok(());
    };
    let session = shell.get_attribute("data-session-id").unwrap_or_default();

    setup_side(&win, &doc, &shell)?;
    setup_composer(&doc)?;
    setup_scroll(&win, &doc, &session)?;
    setup_toast(&win, &doc)?;
    setup_tabs(&win, &doc, &session)?;
    setup_composer_toggle(&win, &doc)?;
    Ok(())
}

/// 顶栏：有脚本时隐藏「筛选」按钮，搜索输入防抖提交，下拉/勾选即时提交。
fn setup_topbar(win: &Window, doc: &Document) -> Result<(), JsValue> {
    if let Some(root) = doc.document_element() {
        let _ = root.class_list().add_1("js");
    }
    let Some(form_el) = doc.query_selector(".topbar-form").ok().flatten() else {
        return Ok(());
    };
    let form: HtmlFormElement = form_el.dyn_into()?;

    if let Some(search) = doc.get_element_by_id("search") {
        let timer = Rc::new(Cell::new(0i32));
        let submit = Rc::new(Closure::<dyn FnMut()>::new({
            let form = form.clone();
            move || {
                let _ = form.request_submit();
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
        search.add_event_listener_with_callback("input", handler.as_ref().unchecked_ref())?;
        handler.forget();
    }

    let change = {
        let form = form.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            let tag = target.tag_name();
            let is_checkbox = tag == "INPUT"
                && target.get_attribute("type").as_deref() != Some("search");
            if tag == "SELECT" || is_checkbox {
                let _ = form.request_submit();
            }
        })
    };
    form.add_event_listener_with_callback("change", change.as_ref().unchecked_ref())?;
    change.forget();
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
    let tabs = Rc::new(RefCell::new(
        local_get(win, "ocs.tabs")
            .map(|text| parse_tabs(&text))
            .unwrap_or_default(),
    ));
    {
        let mut list = tabs.borrow_mut();
        touch_tab(&mut list, &active, &title);
        local_set(win, "ocs.tabs", &format_tabs(&list));
    }
    // 标签栏从隐藏变为可见会占掉 36px，消息区随之变矮。首次进入本来
    // 贴底，这里补一次，避免露出半截最后一条消息。
    let was_bottom = doc
        .get_element_by_id("messages")
        .map(|el| is_near_bottom(&el))
        .unwrap_or(false);
    render_tabs(&nav, &strip, &tabs.borrow(), &active);
    if was_bottom {
        if let Some(el) = doc.get_element_by_id("messages") {
            el.set_scroll_top(el.scroll_height());
        }
    }

    let suppress = Rc::new(Cell::new(0.0));

    let click = {
        let win = win.clone();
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
                let index = tabs.borrow().iter().position(|tab| tab.id == id);
                let Some(index) = index else { return };
                let next = {
                    let mut list = tabs.borrow_mut();
                    list.remove(index);
                    local_set(&win, "ocs.tabs", &format_tabs(&list));
                    if id == active {
                        neighbor_after_close(&list, index).map(str::to_string)
                    } else {
                        None
                    }
                };
                match next {
                    Some(next) => {
                        let _ = win.location().set_href(&format!("/s/{next}"));
                    }
                    None => render_tabs(&nav, &strip, &tabs.borrow(), &active),
                }
                return;
            }
            if let Some(tab_el) = target.closest(".tab").ok().flatten() {
                if let Some(id) = tab_el.get_attribute("data-id") {
                    if id != active {
                        let _ = win.location().set_href(&format!("/s/{id}"));
                    }
                }
            }
        })
    };
    strip.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
    click.forget();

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
                let cb = Closure::<dyn FnMut()>::new(move || {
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
                if let Ok(handle) =
                    win.set_timeout_with_callback_and_timeout_and_arguments_0(
                        cb.as_ref().unchecked_ref(),
                        300,
                    )
                {
                    if let Some(state) = drag.borrow_mut().as_mut() {
                        state.timer = handle;
                    }
                }
                cb.forget();
            }
        })
    };

    let moved = {
        let win = win.clone();
        let strip = strip.clone();
        let drag = drag.clone();
        Closure::<dyn FnMut(PointerEvent)>::new(move |ev: PointerEvent| {
            let Some(snapshot) = drag.borrow().as_ref().map(|d| {
                (
                    d.ptr, d.active, d.touch, d.start_x, d.start_y, d.timer,
                )
            }) else {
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
                    local_set(&win, "ocs.tabs", &format_tabs(&list));
                }
                changed
            };
            if changed {
                render_tabs(&nav, &strip, &tabs.borrow(), &active);
            }
        })
    };

    strip.add_event_listener_with_callback("pointerdown", down.as_ref().unchecked_ref())?;
    strip.add_event_listener_with_callback("pointermove", moved.as_ref().unchecked_ref())?;
    strip.add_event_listener_with_callback("pointerup", up.as_ref().unchecked_ref())?;
    strip.add_event_listener_with_callback("pointercancel", up.as_ref().unchecked_ref())?;
    down.forget();
    moved.forget();
    up.forget();
    Ok(())
}

fn render_tabs(nav: &Element, strip: &Element, tabs: &[logic::Tab], active: &str) {
    if tabs.is_empty() {
        let _ = nav.set_attribute("hidden", "");
        let _ = strip.set_inner_html("");
        return;
    }
    let _ = nav.remove_attribute("hidden");
    let mut html = String::new();
    for tab in tabs {
        let title = if tab.title.is_empty() { &tab.id } else { &tab.title };
        let on = tab.id == active;
        html.push_str(&format!(
            "<div class=\"tab{}\" data-id=\"{}\"><button type=\"button\" class=\"tabmain\" title=\"{}\"{}><span class=\"tabtitle\">{}</span></button><button type=\"button\" class=\"tabx\" title=\"关闭标签页\" aria-label=\"关闭标签页\">×</button></div>",
            if on { " active" } else { "" },
            escape_html(&tab.id),
            escape_html(title),
            if on { " aria-current=\"page\"" } else { "" },
            escape_html(title),
        ));
    }
    let _ = strip.set_inner_html(&html);
    if let Some(el) = strip.query_selector(".tab.active").ok().flatten() {
        el.scroll_into_view_with_bool(false);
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
        nodes.get(len - 1).and_then(|n| n.dyn_into::<Element>().ok())
    } else {
        nodes.get(index as u32).and_then(|n| n.dyn_into::<Element>().ok())
    };
    if let Some(el) = target {
        let class = if index >= len as usize { "drop-after" } else { "drop-before" };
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
    let hidden = local_get(win, "ocs.composerHidden").as_deref() == Some("1");
    paint_composer(&comp, &btn, hidden);

    let click = {
        let win = win.clone();
        let comp = comp.clone();
        let btn = btn.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            ev.prevent_default();
            let hidden = !comp.class_list().contains("collapsed");
            local_set(&win, "ocs.composerHidden", if hidden { "1" } else { "0" });
            paint_composer(&comp, &btn, hidden);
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
    btn.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
    click.forget();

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
            local_set(&win, "ocs.composerHidden", "0");
            paint_composer(&comp, &btn, false);
            if let Some(input) = win
                .document()
                .and_then(|d| d.get_element_by_id("input"))
                .and_then(|el| el.dyn_into::<HtmlElement>().ok())
            {
                let _ = input.focus();
            }
        })
    };
    comp.add_event_listener_with_callback("click", body.as_ref().unchecked_ref())?;
    body.forget();
    Ok(())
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
        if hidden { "展开输入区" } else { "收起输入区" },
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
    // sessionStorage 里记的收起状态优先于服务端 cookie；同一标签页刷新后保持一致。
    if session_get(win, "ocs.listHiddenTab").as_deref() == Some("1") {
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
        });
        handle.add_event_listener_with_callback("click", cb.as_ref().unchecked_ref())?;
        cb.forget();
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

    resizer.add_event_listener_with_callback("pointerdown", down.as_ref().unchecked_ref())?;
    resizer.add_event_listener_with_callback("pointermove", moved.as_ref().unchecked_ref())?;
    resizer.add_event_listener_with_callback("pointerup", up.as_ref().unchecked_ref())?;
    resizer.add_event_listener_with_callback("pointercancel", up.as_ref().unchecked_ref())?;
    resizer.add_event_listener_with_callback("dblclick", reset.as_ref().unchecked_ref())?;
    down.forget();
    moved.forget();
    up.forget();
    reset.forget();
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
        if open { "收起会话列表" } else { "展开会话列表" },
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

fn setup_composer(doc: &Document) -> Result<(), JsValue> {
    let Some(input) = doc.get_element_by_id("input") else {
        return Ok(());
    };
    let input: HtmlTextAreaElement = input.dyn_into()?;
    // 无脚本时提示「点发送」；脚本就位后才承诺 Enter 行为。
    let _ = input.set_attribute(
        "placeholder",
        "输入消息，Enter 发送（Shift+Enter 换行）；/ 命令，@ 可补全工程内的文件",
    );

    let grow = {
        let input = input.clone();
        Closure::<dyn FnMut()>::new(move || {
            let _ = input.style().set_property("height", "auto");
            let height = input.scroll_height().clamp(38, 200);
            let _ = input.style().set_property("height", &format!("{height}px"));
        })
    };
    input.add_event_listener_with_callback("input", grow.as_ref().unchecked_ref())?;
    grow.forget();

    let keys = {
        let input = input.clone();
        Closure::<dyn FnMut(KeyboardEvent)>::new(move |ev: KeyboardEvent| {
            if ev.key() != "Enter" || ev.shift_key() || ev.is_composing() || ev.key_code() == 229 {
                return;
            }
            ev.prevent_default();
            if let Some(form) = input.closest("form").ok().flatten() {
                if let Some(form) = form.dyn_ref::<web_sys::HtmlFormElement>() {
                    let _ = form.request_submit();
                }
            }
        })
    };
    input.add_event_listener_with_callback("keydown", keys.as_ref().unchecked_ref())?;
    keys.forget();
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
    let target = scroll_target(
        memo,
        hash_latest,
        box_el.scroll_height() as f64,
        box_el.client_height() as f64,
    );
    box_el.set_scroll_top(target.round() as i32);
    update_jump(&box_el, jump.as_ref());

    let last = Rc::new(Cell::new(0.0));
    let on_scroll = {
        let box_el = box_el.clone();
        let jump = jump.clone();
        let win = win.clone();
        let key = key.clone();
        let last = last.clone();
        Closure::<dyn FnMut()>::new(move || {
            update_jump(&box_el, jump.as_ref());
            let now = js_sys::Date::now();
            if now - last.get() < 200.0 {
                return;
            }
            last.set(now);
            save_scroll(&win, &key, &box_el);
        })
    };
    box_el.add_event_listener_with_callback("scroll", on_scroll.as_ref().unchecked_ref())?;
    on_scroll.forget();

    // 刷新/关页前兜底存一次；sessionStorage 是同步的，能赶上导航。
    let on_hide = {
        let box_el = box_el.clone();
        let win = win.clone();
        let key = key.clone();
        Closure::<dyn FnMut()>::new(move || save_scroll(&win, &key, &box_el))
    };
    win.add_event_listener_with_callback("pagehide", on_hide.as_ref().unchecked_ref())?;
    on_hide.forget();

    // 图片/字体加载完高度会变：原先贴着底就重新贴底，否则保持原位置。
    let on_load = {
        let box_el = box_el.clone();
        let jump = jump.clone();
        Closure::<dyn FnMut()>::new(move || {
            if is_near_bottom(&box_el) {
                box_el.set_scroll_top(box_el.scroll_height());
            }
            update_jump(&box_el, jump.as_ref());
        })
    };
    win.add_event_listener_with_callback("load", on_load.as_ref().unchecked_ref())?;
    on_load.forget();
    Ok(())
}

fn is_near_bottom(box_el: &Element) -> bool {
    near_bottom(
        box_el.scroll_top() as f64,
        box_el.scroll_height() as f64,
        box_el.client_height() as f64,
    )
}

fn update_jump(box_el: &Element, jump: Option<&Element>) {
    let Some(jump) = jump else {
        return;
    };
    if is_near_bottom(box_el) {
        let _ = jump.set_attribute("hidden", "");
    } else {
        let _ = jump.remove_attribute("hidden");
    }
}

fn save_scroll(win: &Window, key: &str, box_el: &Element) {
    let memo = ScrollMemo {
        top: box_el.scroll_top() as f64,
        bottom: is_near_bottom(box_el),
    };
    session_set(win, key, &format_memo(memo));
}

fn setup_toast(win: &Window, doc: &Document) -> Result<(), JsValue> {
    let Some(toast) = doc.get_element_by_id("toast") else {
        return Ok(());
    };
    // 提示只应出现一次：把 ok/err 从地址栏去掉，刷新不会重复弹。
    if let Ok(href) = win.location().href() {
        if let Ok(url) = web_sys::Url::new(&href) {
            let params = url.search_params();
            params.delete("ok");
            params.delete("err");
            if let Ok(history) = win.history() {
                let _ = history.replace_state_with_url(&JsValue::NULL, "", Some(&url.href()));
            }
        }
    }
    let hide = {
        let toast = toast.clone();
        Closure::<dyn FnMut()>::new(move || {
            let _ = toast.set_attribute("hidden", "");
        })
    };
    win.set_timeout_with_callback_and_timeout_and_arguments_0(
        hide.as_ref().unchecked_ref(),
        2600,
    )?;
    hide.forget();
    Ok(())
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

fn local_remove(win: &Window, key: &str) {
    if let Ok(Some(storage)) = win.local_storage() {
        let _ = storage.remove_item(key);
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
