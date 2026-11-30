//! 会话页的浏览器交互：分栏拖拽、Enter 发送、滚动记忆、提示条。
//!
//! 由 `wasm-bindgen` 生成的胶水在页面加载后调用 [`start`]。所有元素都按
//! SSR 模板里的 id 查找；找不到就安静退出，保证无脚本/旧页面不受影响。

mod logic;

use std::cell::Cell;
use std::rc::Rc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{Document, Element, HtmlElement, HtmlTextAreaElement, KeyboardEvent, PointerEvent, Window};

use logic::{clamp_side, format_memo, near_bottom, parse_memo, scroll_target, ScrollMemo};

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let win = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let doc = win
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let Some(shell) = doc.get_element_by_id("chat-shell") else {
        return Ok(());
    };
    let session = shell.get_attribute("data-session-id").unwrap_or_default();

    setup_side(&win, &doc, &shell)?;
    setup_composer(&doc)?;
    setup_scroll(&win, &doc, &session)?;
    setup_toast(&win, &doc)?;
    Ok(())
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
