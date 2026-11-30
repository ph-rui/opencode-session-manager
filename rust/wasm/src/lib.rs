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
    Document, Element, HtmlElement, HtmlFormElement, HtmlInputElement, HtmlTextAreaElement,
    KeyboardEvent, MouseEvent, PointerEvent, Window,
};

use logic::{
    clamp_side, escape_html, format_memo, format_tabs, move_tab, near_bottom, neighbor_after_close,
    parse_memo, parse_tabs, scroll_target, touch_tab, ScrollMemo,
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
    setup_images(&win, &doc)?;
    setup_attach(&win, &doc)?;
    let live = setup_live(&win, &doc, &session)?;
    setup_events(&win, &doc, &session, live)?;
    setup_asks(&win, &doc, &session)?;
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
            let is_checkbox =
                tag == "INPUT" && target.get_attribute("type").as_deref() != Some("search");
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
                        show_tab_loading(&doc);
                        let _ = win.location().set_href(&format!("/s/{next}"));
                    }
                    None => render_tabs(&nav, &strip, &tabs.borrow(), &active),
                }
                return;
            }
            if let Some(tab_el) = target.closest(".tab").ok().flatten() {
                if let Some(id) = tab_el.get_attribute("data-id") {
                    if id != active {
                        // 导航期间浏览器还会显示旧会话；先把消息区清空并标出新标签，
                        // 否则看起来像「新标签里是上一个会话的内容」。
                        mark_active(&strip, &id);
                        show_tab_loading(&doc);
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
                if let Ok(handle) = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                    cb.as_ref().unchecked_ref(),
                    300,
                ) {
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
        let title = if tab.title.is_empty() {
            &tab.id
        } else {
            &tab.title
        };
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
    win.set_timeout_with_callback_and_timeout_and_arguments_0(hide.as_ref().unchecked_ref(), 2600)?;
    hide.forget();
    Ok(())
}

/* ---------------- 会话页轮询：状态、进度条与消息重绘 ---------------- */

const LIVE_MS: i32 = 2500;
/// SSE 推来增量时按这个间隔合并请求；2.5 秒的定时轮询继续兜底。
const LIVE_MIN_GAP_MS: f64 = 120.0;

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
    let n = meta
        .get_attribute("data-n")
        .unwrap_or_else(|| "50".to_string());
    let thinking = meta
        .get_attribute("data-thinking")
        .unwrap_or_else(|| "hide".to_string());
    let diff = meta
        .get_attribute("data-diff")
        .unwrap_or_else(|| "unified".to_string());
    let busy = Rc::new(Cell::new(false));
    let dirty = Rc::new(Cell::new(false));
    let last = Rc::new(Cell::new(0.0f64));
    let trailing = Rc::new(Cell::new(false));
    // 闭包要能在自己跑完后再次调用自己，先留一个可回填的槽位。
    let holder: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let session_id = session.to_string();

    let trigger: Rc<dyn Fn()> = {
        let win = win.clone();
        let doc = doc.clone();
        let fp = fp.clone();
        let busy = busy.clone();
        let dirty = dirty.clone();
        let last = last.clone();
        let trailing = trailing.clone();
        let holder = holder.clone();
        let session = session_id.clone();
        let thinking = thinking.clone();
        let diff = diff.clone();
        let n = n.clone();
        Rc::new(move || {
            // 后台标签页不发请求；上一轮没回来就记下来，回来后再补。
            if doc.hidden() {
                dirty.set(true);
                return;
            }
            if busy.get() {
                dirty.set(true);
                return;
            }
            let now = js_sys::Date::now();
            if now - last.get() < LIVE_MIN_GAP_MS {
                dirty.set(true);
                if !trailing.replace(true) {
                    let win2 = win.clone();
                    let holder2 = holder.clone();
                    let trailing2 = trailing.clone();
                    let timer = Closure::<dyn FnMut()>::new(move || {
                        trailing2.set(false);
                        if let Some(f) = holder2.borrow().clone() {
                            f();
                        }
                    });
                    let _ = win2.set_timeout_with_callback_and_timeout_and_arguments_0(
                        timer.as_ref().unchecked_ref(),
                        120,
                    );
                    timer.forget();
                }
                return;
            }
            last.set(now);
            busy.set(true);
            let win = win.clone();
            let doc = doc.clone();
            let fp = fp.clone();
            let busy = busy.clone();
            let dirty = dirty.clone();
            let holder = holder.clone();
            let session = session.clone();
            let thinking = thinking.clone();
            let diff = diff.clone();
            let n = n.clone();
            let since = js_sys::encode_uri_component(&fp.borrow())
                .as_string()
                .unwrap_or_default();
            let hashes = js_sys::encode_uri_component(&hashes_param(&doc))
                .as_string()
                .unwrap_or_default();
            wasm_bindgen_futures::spawn_local(async move {
                let url = format!(
                    "/s/{session}/live?since={since}&hashes={hashes}&n={n}&thinking={thinking}&diff={diff}"
                );
                if let Some((status, body)) = fetch_get(&win, &url).await {
                    if status == 200 {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                            if apply_live(&win, &doc, &session, &value) {
                                if let Some(next) = value.get("fp").and_then(|v| v.as_str()) {
                                    *fp.borrow_mut() = next.to_string();
                                }
                            }
                        }
                    }
                }
                busy.set(false);
                if dirty.replace(false) {
                    if let Some(f) = holder.borrow().clone() {
                        f();
                    }
                }
            });
        })
    };
    *holder.borrow_mut() = Some(trigger.clone());

    let interval = {
        let trigger = trigger.clone();
        Closure::<dyn FnMut()>::new(move || trigger())
    };
    win.set_interval_with_callback_and_timeout_and_arguments_0(
        interval.as_ref().unchecked_ref(),
        LIVE_MS,
    )?;
    interval.forget();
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
    article.set_class_name("msg assistant");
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
        if let Some(text) = payload.get("text").and_then(|v| v.as_str()) {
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
    if let Some(box_el) = doc.get_element_by_id("messages") {
        if is_near_bottom(&box_el) {
            box_el.set_scroll_top(box_el.scroll_height());
        }
    }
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

/// 事件流推来的增量只用来触发一次增量对账；真正的 HTML 仍由服务端渲染，
/// 避免在 WASM 里重写一遍消息渲染逻辑。
fn setup_events(
    win: &Window,
    doc: &Document,
    session: &str,
    live: Option<Rc<dyn Fn()>>,
) -> Result<(), JsValue> {
    let Some(live) = live else {
        return Ok(());
    };
    let Ok(source) = web_sys::EventSource::new("/api/event") else {
        // 浏览器不支持或已被策略拦住时退回到 2.5 秒轮询。
        return Ok(());
    };
    let connected = Rc::new(Cell::new(false));
    let onmessage = {
        let live = live.clone();
        let connected = connected.clone();
        let session = session.to_string();
        let win = win.clone();
        let doc = doc.clone();
        Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
            let Ok(data) = ev.data().dyn_into::<js_sys::JsString>() else {
                return;
            };
            let data = String::from(data);
            let Ok(value) = serde_json::from_str::<serde_json::Value>(&data) else {
                return;
            };
            let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let payload = value.get("data");
            let sid = payload
                .and_then(|d| d.get("sessionID"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !sid.is_empty() && sid != session {
                return;
            }
            if kind == "server.connected" {
                // 第一次连上时首屏已经是最新的；重连后补一次，避免断线期间漏消息。
                if !connected.replace(true) {
                    return;
                }
                let _ = win.set_timeout_with_callback_and_timeout_and_arguments_0(
                    Closure::<dyn FnMut()>::new({
                        let live = live.clone();
                        move || live()
                    })
                    .into_js_value()
                    .unchecked_ref(),
                    0,
                );
                let _ = doc;
                return;
            }
            // 文本/推理增量直接写 DOM；step 结束时再由增量对账换成正式排版。
            if apply_stream(&doc, kind, payload) {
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
                        | "session.inbox.updated"
                        | "session.tool.progress"
                        | "session.tool.input.delta"
                        | "session.compaction.delta"
                );
            if structural {
                live();
            }
        })
    };
    source.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
    onmessage.forget();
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

/// 返回 false 表示这一轮没重绘消息（用户选中了文字），指纹保持不变，下一轮再试。
fn apply_live(win: &Window, doc: &Document, session: &str, value: &serde_json::Value) -> bool {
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

    let at_bottom = is_near_bottom(&box_el);
    let top = box_el.scroll_top();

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
            let id = el.id();
            if id.is_empty() {
                continue;
            }
            match doc.get_element_by_id(&id) {
                Some(old) => {
                    // 替换单条时保留其中已展开的 details，以及本地流式写出的正文。
                    let open = open_details(&old);
                    let (text, reasoning) = stream_cache(&old);
                    let node: &web_sys::Node = el.unchecked_ref();
                    let _ = old.replace_with_with_node_1(node);
                    restore_details(&el, &open);
                    resume_stream(&doc, &el, text.as_deref(), reasoning.as_deref());
                }
                None => {
                    let node: &web_sys::Node = el.unchecked_ref();
                    let _ = list.append_child(node);
                }
            }
        }
    }

    if at_bottom {
        box_el.set_scroll_top(box_el.scroll_height());
    } else {
        box_el.set_scroll_top(top);
    }
    let jump = doc.query_selector(".jump").ok().flatten();
    update_jump(&box_el, jump.as_ref());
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

fn open_details(list: &Element) -> Vec<u32> {
    let mut open = Vec::new();
    let Ok(nodes) = list.query_selector_all("details") else {
        return open;
    };
    for i in 0..nodes.length() {
        if let Some(node) = nodes.item(i) {
            if let Some(el) = node.dyn_ref::<Element>() {
                if el.has_attribute("open") {
                    open.push(i);
                }
            }
        }
    }
    open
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

/* ---------------- 附件：粘贴截图、拖放文件、待发送列表 ---------------- */

/// 切换标签时先把消息区清空：导航完成前浏览器还画着旧会话。
fn show_tab_loading(doc: &Document) {
    if let Some(list) = doc.get_element_by_id("msgList") {
        list.set_inner_html("<div class=\"msg-loading\" role=\"status\">正在打开会话…</div>");
    }
    if let Some(jump) = doc.query_selector(".jump").ok().flatten() {
        let _ = jump.set_attribute("hidden", "");
    }
    if let Some(box_el) = doc.get_element_by_id("messages") {
        box_el.set_scroll_top(0);
    }
}

/// 先把新标签标成当前，点击后不必等到新页面才看到反馈。
fn mark_active(strip: &Element, id: &str) {
    let Ok(nodes) = strip.query_selector_all(".tab") else {
        return;
    };
    for i in 0..nodes.length() {
        let Some(el) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
            continue;
        };
        let on = el.get_attribute("data-id").as_deref() == Some(id);
        if on {
            let _ = el.class_list().add_1("active");
        } else {
            let _ = el.class_list().remove_1("active");
        }
    }
}

/* ---------------- 图片预览：消息附件与待发送附件共用 ---------------- */

fn open_image(doc: &Document, src: &str, name: &str) {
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
}

fn close_image(doc: &Document) {
    if let Some(dlg) = doc.get_element_by_id("dlgImage") {
        if let Ok(dlg) = dlg.dyn_into::<web_sys::HtmlDialogElement>() {
            dlg.close();
        }
    }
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
                open_image(&doc, &src, &name);
            })
        };
        box_el.add_event_listener_with_callback("click", click.as_ref().unchecked_ref())?;
        click.forget();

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
                open_image(&doc, &src, &name);
            })
        };
        box_el.add_event_listener_with_callback("keydown", key.as_ref().unchecked_ref())?;
        key.forget();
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
    dlg.add_event_listener_with_callback("click", outside.as_ref().unchecked_ref())?;
    outside.forget();

    if let Some(btn) = doc.get_element_by_id("imgViewClose") {
        let close = {
            let doc = doc.clone();
            Closure::<dyn FnMut(MouseEvent)>::new(move |_ev: MouseEvent| close_image(&doc))
        };
        btn.add_event_listener_with_callback("click", close.as_ref().unchecked_ref())?;
        close.forget();
    }

    // Esc 关闭 dialog 时浏览器只移除 open，这里补上清 src 的收尾。
    let closed = {
        let doc = doc.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| close_image(&doc))
    };
    dlg.add_event_listener_with_callback("close", closed.as_ref().unchecked_ref())?;
    closed.forget();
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
    let tick = {
        let win = win.clone();
        let doc = doc.clone();
        let busy = busy.clone();
        let box_el = box_el.clone();
        let session = session.to_string();
        Closure::<dyn FnMut()>::new(move || {
            if busy.get() || doc.hidden() {
                return;
            }
            busy.set(true);
            let win = win.clone();
            let doc = doc.clone();
            let busy = busy.clone();
            let session = session.clone();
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
                if let Some((status, body)) = fetch_get(&win, &url).await {
                    if status == 200 {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                            let html = value.get("html").and_then(|v| v.as_str()).unwrap_or("");
                            if let Some(el) = doc.get_element_by_id("asks") {
                                let at_bottom = doc
                                    .get_element_by_id("messages")
                                    .map(|m| is_near_bottom(&m))
                                    .unwrap_or(false);
                                el.set_inner_html(html);
                                if let Some(hash) = value.get("h").and_then(|v| v.as_str()) {
                                    let _ = el.set_attribute("data-h", hash);
                                }
                                if value
                                    .get("hidden")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false)
                                {
                                    let _ = el.set_attribute("hidden", "");
                                } else {
                                    let _ = el.remove_attribute("hidden");
                                }
                                if at_bottom {
                                    if let Some(m) = doc.get_element_by_id("messages") {
                                        m.set_scroll_top(m.scroll_height());
                                    }
                                }
                            }
                        }
                    }
                }
                busy.set(false);
            });
        })
    };
    win.set_interval_with_callback_and_timeout_and_arguments_0(
        tick.as_ref().unchecked_ref(),
        ASKS_MS,
    )?;
    tick.forget();
    Ok(())
}

const MAX_FILES: usize = 10;
const MAX_FILE_BYTES: f64 = 20.0 * 1024.0 * 1024.0;

fn setup_attach(win: &Window, doc: &Document) -> Result<(), JsValue> {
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
        let doc = doc.clone();
        let list = list.clone();
        let input = input.clone();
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
                open_image(&doc, &src, &name);
            }
        })
    };
    list.add_event_listener_with_callback("click", remove.as_ref().unchecked_ref())?;
    remove.forget();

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
            open_image(&doc, &src, &name);
        })
    };
    list.add_event_listener_with_callback("keydown", preview_key.as_ref().unchecked_ref())?;
    preview_key.forget();

    let changed = {
        let doc = doc.clone();
        let list = list.clone();
        let input = input.clone();
        Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
            paint_attach(&doc, &list, &input, 0);
        })
    };
    input.add_event_listener_with_callback("change", changed.as_ref().unchecked_ref())?;
    changed.forget();

    // 粘贴截图：文件进待发送列表，文字照旧交给浏览器。
    if let Some(textarea) = doc.get_element_by_id("input") {
        let paste = {
            let doc = doc.clone();
            let list = list.clone();
            let input = input.clone();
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
                    append_files(&doc, &list, &input, files_from(&files));
                },
            )
        };
        textarea.add_event_listener_with_callback("paste", paste.as_ref().unchecked_ref())?;
        paste.forget();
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
        comp.add_event_listener_with_callback("dragover", over.as_ref().unchecked_ref())?;
        over.forget();

        let leave = {
            let comp = comp.clone();
            Closure::<dyn FnMut(web_sys::DragEvent)>::new(move |_ev: web_sys::DragEvent| {
                let _ = comp.class_list().remove_1("dragover");
            })
        };
        comp.add_event_listener_with_callback("dragleave", leave.as_ref().unchecked_ref())?;
        leave.forget();

        let drop = {
            let win = win.clone();
            let doc = doc.clone();
            let list = list.clone();
            let input = input.clone();
            let comp = comp.clone();
            let btn = btn.clone();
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
                append_files(&doc, &list, &input, files_from(&files));
            })
        };
        comp.add_event_listener_with_callback("drop", drop.as_ref().unchecked_ref())?;
        drop.forget();
    }

    paint_attach(doc, &list, &input, 0);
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
    doc: &Document,
    list: &Element,
    input: &HtmlInputElement,
    new_files: Vec<web_sys::File>,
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
    paint_attach(doc, list, input, skipped);
}

fn paint_attach(_doc: &Document, list: &Element, input: &HtmlInputElement, skipped: usize) {
    let files = collect_files(input);
    let mut html = String::new();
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
