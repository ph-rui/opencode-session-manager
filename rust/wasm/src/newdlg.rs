//! 新建 / 导入 / 选择目录三个弹窗。
//!
//! 与 JS 版 `public/app.js` 的同名流程对齐：数据直接从同源 `/api/*` 代理取，
//! 目录浏览走上游 `/api/fs/list`，新建文件夹走本面板 `/__fs/mkdir`。所有请求
//! 都带同源模式；旧页面（无这些节点）直接返回。

use std::cell::RefCell;

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    Document, Element, Event, File, Headers, HtmlDialogElement, HtmlInputElement,
    HtmlSelectElement, KeyboardEvent, MouseEvent, Request, RequestInit, RequestMode, Response,
    Window,
};

use crate::logic::escape_html;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    New,
    Import,
}

#[derive(Clone)]
struct ModelMeta {
    key: String,
    variants: Vec<String>,
}

#[derive(Default)]
struct UiState {
    default_dir: String,
    home: String,
    dirs: Vec<String>,
    target: Option<Target>,
    browse_at: String,
    browse_items: Vec<String>,
    browse_filter: String,
    browse_hi: usize,
    browse_seq: u32,
    browse_busy: bool,
    mkdir_busy: bool,
    meta_seq: u32,
    models: Vec<ModelMeta>,
}

thread_local! {
    static UI: RefCell<UiState> = RefCell::new(UiState::default());
}

const WT_ADJ: &[&str] = &[
    "brave", "calm", "clever", "cosmic", "crisp", "curious", "eager", "gentle", "glowing", "happy",
    "hidden", "jolly", "kind", "lucky", "mighty", "misty", "neon", "nimble", "playful", "proud",
    "quick", "quiet", "shiny", "silent", "stellar", "sunny", "swift", "tidy", "witty",
];
const WT_NOUN: &[&str] = &[
    "cabin", "cactus", "canyon", "circuit", "comet", "eagle", "engine", "falcon", "forest",
    "garden", "harbor", "island", "knight", "lagoon", "meadow", "moon", "mountain", "nebula",
    "orchid", "otter", "panda", "pixel", "planet", "river", "rocket", "sailor", "squid", "star",
    "tiger", "wizard", "wolf",
];

pub fn setup(win: &Window, doc: &Document) -> Result<(), JsValue> {
    if elem(doc, "dlgNew").is_none() {
        return Ok(());
    }
    UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        *ui = UiState::default();
        ui.default_dir = default_dir(doc);
        ui.dirs = recent_dirs(doc);
    });
    if let Some(link) = doc.get_element_by_id("btnNewOpen") {
        let w = win.clone();
        let d = doc.clone();
        click(&link, move |ev| {
            ev.prevent_default();
            open_new(&w, &d);
        })?;
    }
    if let Some(link) = doc.get_element_by_id("btnImportOpen") {
        let d = doc.clone();
        click(&link, move |ev| {
            ev.prevent_default();
            open_import(&d);
        })?;
    }
    if let Some(btn) = elem(doc, "newBrowse") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| open_browse(&w, &d, Target::New))?;
    }
    if let Some(btn) = elem(doc, "importBrowse") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| open_browse(&w, &d, Target::Import))?;
    }
    if let Some(btn) = elem(doc, "newWtGen") {
        let d = doc.clone();
        click(&btn, move |_| {
            if let Some(input) = input(&d, "newWtName") {
                input.set_value(&wt_slug());
            }
        })?;
    }
    if let Some(wt) = elem(doc, "newWt") {
        let d = doc.clone();
        change(&wt, move |_| paint_worktree(&d))?;
    }
    if let Some(model) = elem(doc, "newModel") {
        let d = doc.clone();
        change(&model, move |_| paint_variant(&d))?;
    }
    if let Some(dir) = elem(doc, "newDir") {
        let w = win.clone();
        let d = doc.clone();
        change(&dir, move |_| load_meta(&w, &d))?;
    }
    if let Some(btn) = elem(doc, "newOk") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| submit_new(&w, &d))?;
    }
    if let Some(btn) = elem(doc, "importOk") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| submit_import(&w, &d))?;
    }

    if let Some(btn) = elem(doc, "browseUp") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| {
            let at = UI.with(|ui| ui.borrow().browse_at.clone());
            browse_go(&w, &d, &parent_of(&at));
        })?;
    }
    if let Some(path) = elem(doc, "browsePath") {
        let w = win.clone();
        let d = doc.clone();
        keydown(&path, move |ev| {
            if ev.key() != "Enter" {
                return;
            }
            ev.prevent_default();
            if let Some(input) = input(&d, "browsePath") {
                browse_go(&w, &d, &input.value());
            }
        })?;
    }
    if let Some(filter) = elem(doc, "browseFilter") {
        let d = doc.clone();
        input_event(&filter, move |_| {
            let text = input(&d, "browseFilter")
                .map(|el| el.value())
                .unwrap_or_default();
            UI.with(|ui| {
                let mut ui = ui.borrow_mut();
                ui.browse_filter = text;
                ui.browse_hi = 0;
            });
            paint_browse_list(&d);
        })?;
    }
    if let Some(list) = elem(doc, "browseList") {
        let d = doc.clone();
        click(&list, move |ev| {
            let Some(row) = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest(".browse-item").ok().flatten())
            else {
                return;
            };
            let hi = row
                .get_attribute("data-hi")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            browse_activate(&d, hi);
        })?;
    }
    if let Some(quick) = elem(doc, "browseQuick") {
        let w = win.clone();
        let d = doc.clone();
        click(&quick, move |ev| {
            let Some(btn) = ev
                .target()
                .and_then(|t| t.dyn_into::<Element>().ok())
                .and_then(|el| el.closest("button[data-path]").ok().flatten())
            else {
                return;
            };
            if let Some(path) = btn.get_attribute("data-path") {
                browse_go(&w, &d, &path);
            }
        })?;
    }
    if let Some(btn) = elem(doc, "browseNewFolder") {
        let d = doc.clone();
        click(&btn, move |_| {
            if let Some(row) = elem(&d, "browseNewRow") {
                let _ = row.remove_attribute("hidden");
            }
            if let Some(input) = input(&d, "browseNewName") {
                input.set_value("");
                let _ = input.focus();
            }
            show_err(&d, "browseErr", "");
        })?;
    }
    if let Some(btn) = elem(doc, "browseNewCancel") {
        let d = doc.clone();
        click(&btn, move |_| {
            if let Some(row) = elem(&d, "browseNewRow") {
                let _ = row.set_attribute("hidden", "");
            }
            show_err(&d, "browseErr", "");
        })?;
    }
    if let Some(btn) = elem(doc, "browseNewOk") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| submit_mkdir(&w, &d))?;
    }
    if let Some(name) = elem(doc, "browseNewName") {
        let w = win.clone();
        let d = doc.clone();
        keydown(&name, move |ev| {
            if ev.key() == "Enter" {
                ev.prevent_default();
                submit_mkdir(&w, &d);
            }
        })?;
    }
    if let Some(btn) = elem(doc, "browsePick") {
        let w = win.clone();
        let d = doc.clone();
        click(&btn, move |_| browse_pick(&w, &d))?;
    }
    if let Some(dlg) = elem(doc, "dlgBrowse") {
        let d = doc.clone();
        keydown(&dlg, move |ev| browse_key(&d, &ev))?;
    }

    if let Ok(nodes) = doc.query_selector_all("dialog.dlg [data-close]") {
        for i in 0..nodes.length() {
            let Some(node) = nodes.item(i) else { continue };
            let Some(btn) = node.dyn_into::<Element>().ok() else {
                continue;
            };
            let d = doc.clone();
            let own = btn.clone();
            click(&btn, move |_| {
                let Some(dlg) = own.closest("dialog").ok().flatten() else {
                    return;
                };
                let _ = dlg.dyn_into::<HtmlDialogElement>().map(|d| d.close());
                let _ = &d;
            })?;
        }
    }

    if let Some(root) = doc.document_element() {
        let _ = root.set_attribute("data-newdlg", "1");
    }

    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        if let Ok((status, value)) = fetch_json(&w, "/__health").await {
            if status == 200 {
                if let Some(home) = value.get("home").and_then(|v| v.as_str()) {
                    UI.with(|ui| ui.borrow_mut().home = home.to_string());
                    if is_open(&d, "dlgBrowse") {
                        paint_quick(&d);
                    }
                    // 列表页没有当前会话时，首个工程目录可能也为空；健康检查回来后再兜底到主目录。
                    if is_open(&d, "dlgNew") && value_of(&d, "newDir").trim().is_empty() {
                        if let Some(input) = input(&d, "newDir") {
                            input.set_value(home);
                        }
                        load_meta(&w, &d);
                    }
                }
            }
        }
    });
    Ok(())
}

fn click(el: &Element, f: impl FnMut(MouseEvent) + 'static) -> Result<(), JsValue> {
    let cb = Closure::<dyn FnMut(MouseEvent)>::new(f);
    crate::bind_listener(el, "click", cb)
}

fn change(el: &Element, f: impl FnMut(Event) + 'static) -> Result<(), JsValue> {
    let cb = Closure::<dyn FnMut(Event)>::new(f);
    crate::bind_listener(el, "change", cb)
}

fn input_event(el: &Element, f: impl FnMut(Event) + 'static) -> Result<(), JsValue> {
    let cb = Closure::<dyn FnMut(Event)>::new(f);
    crate::bind_listener(el, "input", cb)
}

fn keydown(el: &Element, f: impl FnMut(KeyboardEvent) + 'static) -> Result<(), JsValue> {
    let cb = Closure::<dyn FnMut(KeyboardEvent)>::new(f);
    crate::bind_listener(el, "keydown", cb)
}

fn elem(doc: &Document, id: &str) -> Option<Element> {
    doc.get_element_by_id(id)
}

fn input(doc: &Document, id: &str) -> Option<HtmlInputElement> {
    elem(doc, id).and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
}

fn value_of(doc: &Document, id: &str) -> String {
    let Some(el) = elem(doc, id) else {
        return String::new();
    };
    if let Ok(input) = el.clone().dyn_into::<HtmlInputElement>() {
        return input.value();
    }
    if let Ok(select) = el.dyn_into::<HtmlSelectElement>() {
        return select.value();
    }
    String::new()
}

fn dialog(doc: &Document, id: &str) -> Option<HtmlDialogElement> {
    elem(doc, id).and_then(|el| el.dyn_into::<HtmlDialogElement>().ok())
}

fn show_dialog(doc: &Document, id: &str) {
    if let Some(dlg) = dialog(doc, id) {
        let _ = dlg.show_modal();
    }
}

fn close_dialog(doc: &Document, id: &str) {
    if let Some(dlg) = dialog(doc, id) {
        let _ = dlg.close();
    }
}

fn is_open(doc: &Document, id: &str) -> bool {
    elem(doc, id)
        .map(|el| el.has_attribute("open"))
        .unwrap_or(false)
}

fn hide(el: Option<&Element>, hidden: bool) {
    if let Some(el) = el {
        if hidden {
            let _ = el.set_attribute("hidden", "");
        } else {
            let _ = el.remove_attribute("hidden");
        }
    }
}

fn show_err(doc: &Document, id: &str, msg: &str) {
    if let Some(el) = elem(doc, id) {
        el.set_text_content(Some(msg));
        hide(Some(&el), msg.is_empty());
    }
}

fn set_busy(btn: Option<Element>, on: bool, label: &str) {
    let Some(btn) = btn else { return };
    if on {
        if !btn.has_attribute("data-idle") {
            let idle = btn.text_content().unwrap_or_default();
            let _ = btn.set_attribute("data-idle", &idle);
        }
        let _ = btn.set_attribute("disabled", "");
        btn.set_text_content(Some(label));
    } else {
        let _ = btn.remove_attribute("disabled");
        if let Some(idle) = btn.get_attribute("data-idle") {
            btn.set_text_content(Some(&idle));
        }
    }
}

fn default_dir(doc: &Document) -> String {
    if let Some(el) = doc.get_element_by_id("ocsSession") {
        if let Some(dir) = el.get_attribute("data-dir") {
            if dir.starts_with('/') {
                return dir;
            }
        }
    }
    if let Some(sel) = doc
        .get_element_by_id("dirFilter")
        .and_then(|el| el.dyn_into::<web_sys::HtmlSelectElement>().ok())
    {
        if sel.value().starts_with('/') {
            return sel.value();
        }
    }
    doc.query_selector(".sessions tr[data-dir], .side-table tr[data-dir]")
        .ok()
        .flatten()
        .and_then(|el| el.get_attribute("data-dir"))
        .filter(|dir| dir.starts_with('/'))
        .unwrap_or_default()
}

/// 目录快捷入口的顺序照会话表来：会话表按更新时间倒序，等价于「最近用过的目录」。
fn recent_dirs(doc: &Document) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Ok(nodes) = doc.query_selector_all(".sessions tr[data-dir], .side-table tr[data-dir]") {
        for i in 0..nodes.length() {
            let Some(row) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            if let Some(dir) = row.get_attribute("data-dir") {
                if dir.starts_with('/') && !out.contains(&dir) {
                    out.push(dir);
                }
            }
        }
    }
    for dir in datalist_dirs(doc) {
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

fn datalist_dirs(doc: &Document) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(nodes) = doc.query_selector_all("#dirList option") {
        for i in 0..nodes.length() {
            let Some(opt) = nodes.item(i).and_then(|n| n.dyn_into::<Element>().ok()) else {
                continue;
            };
            let value = opt
                .get_attribute("value")
                .or_else(|| opt.text_content())
                .unwrap_or_default();
            if value.starts_with('/') && !out.contains(&value) {
                out.push(value);
            }
        }
    }
    out
}

fn set_default_dir(doc: &Document) {
    let empty = value_of(doc, "newDir").trim().is_empty();
    if empty {
        let dir = UI.with(|ui| ui.borrow().default_dir.clone());
        if !dir.is_empty() {
            if let Some(input) = input(doc, "newDir") {
                input.set_value(&dir);
            }
        }
    }
}

pub(crate) fn open_new(win: &Window, doc: &Document) {
    show_err(doc, "newErr", "");
    if let Some(input) = input(doc, "newTitle") {
        input.set_value("");
    }
    if let Some(input) = input(doc, "newWt") {
        input.set_checked(false);
    }
    if let Some(input) = input(doc, "newWtName") {
        input.set_value("");
    }
    if let Some(dlg) = elem(doc, "dlgNew") {
        let _ = dlg.remove_attribute("data-wt-dir");
        let _ = dlg.remove_attribute("data-wt-src");
        let _ = dlg.remove_attribute("data-wt-name");
    }
    set_default_dir(doc);
    paint_worktree(doc);
    show_dialog(doc, "dlgNew");
    if let Some(input) = input(doc, "newDir") {
        let _ = input.focus();
    }
    load_meta(win, doc);
}

fn open_import(doc: &Document) {
    show_err(doc, "importErr", "");
    if value_of(doc, "importDir").trim().is_empty() {
        let dir = UI.with(|ui| ui.borrow().default_dir.clone());
        if !dir.is_empty() {
            if let Some(input) = input(doc, "importDir") {
                input.set_value(&dir);
            }
        }
    }
    show_dialog(doc, "dlgImport");
}

fn paint_worktree(doc: &Document) {
    let on = input(doc, "newWt").map(|el| el.checked()).unwrap_or(false);
    hide(elem(doc, "newWtRow").as_ref(), !on);
    hide(elem(doc, "newWtHint").as_ref(), !on);
    if on {
        let empty = value_of(doc, "newWtName").trim().is_empty();
        if empty {
            if let Some(input) = input(doc, "newWtName") {
                input.set_value(&wt_slug());
            }
        }
    }
}

fn wt_slug() -> String {
    let a = js_sys::Math::random();
    let b = js_sys::Math::random();
    let adj = WT_ADJ[(a * WT_ADJ.len() as f64) as usize % WT_ADJ.len()];
    let noun = WT_NOUN[(b * WT_NOUN.len() as f64) as usize % WT_NOUN.len()];
    format!("{adj}-{noun}")
}

fn wt_slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.trim().chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

fn load_meta(win: &Window, doc: &Document) {
    let dir = value_of(doc, "newDir").trim().to_string();
    let seq = UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        ui.meta_seq = ui.meta_seq.wrapping_add(1);
        ui.meta_seq
    });
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let agent_url = format!("/api/agent?location%5Bdirectory%5D={}", encode(&dir));
        let model_url = format!("/api/model?location%5Bdirectory%5D={}", encode(&dir));
        let agents = fetch_settled_json(&w, &agent_url).await;
        let models = fetch_settled_json(&w, &model_url).await;
        let stale =
            UI.with(|ui| ui.borrow().meta_seq != seq) || value_of(&d, "newDir").trim() != dir;
        if stale {
            return;
        }
        if let Ok((status, value)) = agents {
            if (200..300).contains(&status) {
                populate_agents(&d, &value);
            }
        }
        if let Ok((status, value)) = models {
            if (200..300).contains(&status) {
                populate_models(&d, &value);
            }
        }
    });
}

fn populate_agents(doc: &Document, value: &Value) {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return;
    };
    let mut html = String::from("<option value=\"\">默认</option>");
    for item in list {
        if item.get("hidden").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        if item.get("mode").and_then(|v| v.as_str()) == Some("subagent") {
            continue;
        }
        let Some(id) = item.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(id);
        html.push_str(&format!(
            "<option value=\"{}\">{}</option>",
            escape_html(id),
            escape_html(name)
        ));
    }
    if let Some(sel) = elem(doc, "newAgent") {
        let _ = sel.set_inner_html(&html);
    }
}

fn populate_models(doc: &Document, value: &Value) {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return;
    };
    let mut groups: Vec<(String, Vec<(String, String)>)> = Vec::new();
    let mut metas = Vec::new();
    for item in list {
        if item.get("enabled").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let (Some(provider), Some(id)) = (
            item.get("providerID").and_then(|v| v.as_str()),
            item.get("modelID").and_then(|v| v.as_str()),
        ) else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(id);
        let key = format!("{provider}/{id}");
        let variants = item
            .get("variants")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.get("id").and_then(|id| id.as_str()))
                    .map(str::to_string)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        metas.push(ModelMeta {
            key: key.clone(),
            variants,
        });
        if let Some(group) = groups.iter_mut().find(|(pid, _)| pid == provider) {
            group.1.push((key, name.to_string()));
        } else {
            groups.push((provider.to_string(), vec![(key, name.to_string())]));
        }
    }
    let mut html = String::from("<option value=\"\">默认</option>");
    for (provider, models) in groups {
        html.push_str(&format!("<optgroup label=\"{}\">", escape_html(&provider)));
        for (key, label) in models {
            html.push_str(&format!(
                "<option value=\"{}\">{}</option>",
                escape_html(&key),
                escape_html(&label)
            ));
        }
        html.push_str("</optgroup>");
    }
    if let Some(sel) = elem(doc, "newModel") {
        let _ = sel.set_inner_html(&html);
    }
    UI.with(|ui| ui.borrow_mut().models = metas);
    paint_variant(doc);
}

fn paint_variant(doc: &Document) {
    let key = doc
        .get_element_by_id("newModel")
        .and_then(|el| el.dyn_into::<web_sys::HtmlSelectElement>().ok())
        .map(|el| el.value())
        .unwrap_or_default();
    let variants = UI.with(|ui| {
        ui.borrow()
            .models
            .iter()
            .find(|m| m.key == key)
            .map(|m| m.variants.clone())
            .unwrap_or_default()
    });
    hide(elem(doc, "newVariantWrap").as_ref(), variants.is_empty());
    let mut html = String::from("<option value=\"\">默认</option>");
    for variant in variants {
        html.push_str(&format!(
            "<option value=\"{}\">{}</option>",
            escape_html(&variant),
            escape_html(&variant)
        ));
    }
    if let Some(sel) = elem(doc, "newVariant") {
        let _ = sel.set_inner_html(&html);
    }
}

fn submit_new(win: &Window, doc: &Document) {
    show_err(doc, "newErr", "");
    let dir = value_of(doc, "newDir").trim().to_string();
    if dir.is_empty() {
        show_err(doc, "newErr", "请填写工程目录");
        return;
    }
    if !dir.starts_with('/') {
        show_err(doc, "newErr", "工程目录需要是绝对路径");
        return;
    }
    let title = value_of(doc, "newTitle").trim().to_string();
    let agent = value_of(doc, "newAgent");
    let model = value_of(doc, "newModel");
    let variant = value_of(doc, "newVariant");
    let wt = input(doc, "newWt").map(|el| el.checked()).unwrap_or(false);
    let mut wt_name = value_of(doc, "newWtName");
    if wt && wt_slugify(&wt_name).is_empty() {
        wt_name = wt_slug();
        if let Some(input) = input(doc, "newWtName") {
            input.set_value(&wt_name);
        }
    }
    let wt_name = if wt {
        wt_slugify(&wt_name)
    } else {
        String::new()
    };
    let w = win.clone();
    let d = doc.clone();
    let btn = elem(doc, "newOk");
    set_busy(
        btn.clone(),
        true,
        if wt {
            "创建 worktree…"
        } else {
            "创建中…"
        },
    );
    wasm_bindgen_futures::spawn_local(async move {
        let mut dir = dir;
        if wt {
            let src = dir.clone();
            let reuse = elem(&d, "dlgNew").is_some_and(|dlg| {
                dlg.get_attribute("data-wt-src").as_deref() == Some(src.as_str())
                    && dlg.get_attribute("data-wt-name").as_deref() == Some(wt_name.as_str())
                    && dlg
                        .get_attribute("data-wt-dir")
                        .is_some_and(|v| !v.is_empty())
            });
            if reuse {
                dir = elem(&d, "dlgNew")
                    .and_then(|dlg| dlg.get_attribute("data-wt-dir"))
                    .unwrap_or(dir);
            } else {
                let loc_url = format!("/api/location?location%5Bdirectory%5D={}", encode(&src));
                let project = match fetch_json(&w, &loc_url).await {
                    Ok((status, value)) if (200..300).contains(&status) => value
                        .get("project")
                        .and_then(|p| p.get("id"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    Ok((status, value)) => {
                        show_err(
                            &d,
                            "newErr",
                            &format!("worktree 创建失败:{}", api_error(status, &value)),
                        );
                        set_busy(btn, false, "");
                        return;
                    }
                    Err(e) => {
                        show_err(&d, "newErr", &format!("worktree 创建失败:{e}"));
                        set_busy(btn, false, "");
                        return;
                    }
                };
                let Some(project) = project else {
                    show_err(
                        &d,
                        "newErr",
                        "worktree 创建失败:这个目录不属于任何工程(worktree 只支持 git 仓库)",
                    );
                    set_busy(btn, false, "");
                    return;
                };
                let body = json!({ "projectID": project, "name": wt_name });
                let (status, value) = match post_json(&w, "/api/worktree", &body, "").await {
                    Ok(v) => v,
                    Err(e) => {
                        show_err(&d, "newErr", &format!("worktree 创建失败:{e}"));
                        set_busy(btn, false, "");
                        return;
                    }
                };
                if !(200..300).contains(&status) {
                    show_err(
                        &d,
                        "newErr",
                        &format!("worktree 创建失败:{}", api_error(status, &value)),
                    );
                    set_busy(btn, false, "");
                    return;
                }
                let Some(created) = value.get("directory").and_then(|v| v.as_str()) else {
                    show_err(
                        &d,
                        "newErr",
                        "worktree 创建失败:服务端没有返回 worktree 目录",
                    );
                    set_busy(btn, false, "");
                    return;
                };
                dir = created.to_string();
                if let Some(dlg) = elem(&d, "dlgNew") {
                    let _ = dlg.set_attribute("data-wt-src", &src);
                    let _ = dlg.set_attribute("data-wt-name", &wt_name);
                    let _ = dlg.set_attribute("data-wt-dir", &dir);
                }
            }
            set_busy(btn.clone(), true, "创建中…");
        }
        let mut body = json!({ "location": { "directory": dir } });
        if !title.is_empty() {
            body["title"] = json!(title);
        }
        if !agent.is_empty() {
            body["agent"] = json!(agent);
        }
        if !model.is_empty() {
            let Some((provider, id)) = model.split_once('/') else {
                show_err(&d, "newErr", "模型标识不合法");
                set_busy(btn, false, "");
                return;
            };
            let mut model_ref = json!({ "providerID": provider, "id": id });
            if !variant.is_empty() {
                model_ref["variant"] = json!(variant);
            }
            body["model"] = model_ref;
        }
        let (status, value) = match post_json(&w, "/api/session", &body, "").await {
            Ok(v) => v,
            Err(e) => {
                show_err(&d, "newErr", &format!("创建失败:{e}"));
                set_busy(btn, false, "");
                return;
            }
        };
        if !(200..300).contains(&status) {
            show_err(
                &d,
                "newErr",
                &format!("创建失败:{}", api_error(status, &value)),
            );
            set_busy(btn, false, "");
            return;
        }
        let Some(id) = value
            .get("data")
            .and_then(|d| d.get("id"))
            .and_then(|v| v.as_str())
            .filter(|v| v.starts_with("ses"))
        else {
            show_err(&d, "newErr", "创建失败:服务端未返回会话信息");
            set_busy(btn, false, "");
            return;
        };
        close_dialog(&d, "dlgNew");
        let _ = w
            .location()
            .set_href(&format!("/s/{}?ok={}", id, encode("已创建会话")));
    });
}

fn submit_import(win: &Window, doc: &Document) {
    show_err(doc, "importErr", "");
    let Some(input_el) = input(doc, "importFile") else {
        return;
    };
    let Some(files) = input_el.files() else {
        show_err(doc, "importErr", "请选择要导入的 JSON 文件");
        return;
    };
    let Some(file) = files.get(0) else {
        show_err(doc, "importErr", "请选择要导入的 JSON 文件");
        return;
    };
    let dir = value_of(doc, "importDir").trim().to_string();
    if !dir.is_empty() && !dir.starts_with('/') {
        show_err(doc, "importErr", "目标工程目录需要是绝对路径");
        return;
    }
    let btn = elem(doc, "importOk");
    set_busy(btn.clone(), true, "导入中…");
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let text = match read_file(&file).await {
            Ok(text) => text,
            Err(e) => {
                show_err(&d, "importErr", &format!("读取文件失败:{e}"));
                set_busy(btn, false, "");
                return;
            }
        };
        let payload: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                show_err(&d, "importErr", &format!("文件不是合法 JSON:{e}"));
                set_busy(btn, false, "");
                return;
            }
        };
        let data = payload.get("data").unwrap_or(&payload);
        let Some(info) = data.get("info").filter(|v| v.is_object()) else {
            show_err(
                &d,
                "importErr",
                "文件缺少 info / messages 字段(需要本面板「导出」得到的 JSON)",
            );
            set_busy(btn, false, "");
            return;
        };
        let Some(messages) = data.get("messages").and_then(|v| v.as_array()) else {
            show_err(
                &d,
                "importErr",
                "文件缺少 info / messages 字段(需要本面板「导出」得到的 JSON)",
            );
            set_busy(btn, false, "");
            return;
        };
        let mut last = String::new();
        for _ in 0..3 {
            let mut new_info = info.clone();
            new_info["id"] = json!(new_session_id());
            let mut body = json!({ "info": new_info, "messages": messages });
            if !dir.is_empty() {
                body["location"] = json!({ "directory": dir });
            }
            let (status, value) =
                match post_json(&w, "/api/experimental/session/import", &body, "").await {
                    Ok(v) => v,
                    Err(e) => {
                        last = e;
                        break;
                    }
                };
            if status == 409 {
                continue;
            }
            if !(200..300).contains(&status) {
                last = api_error(status, &value);
                break;
            }
            let Some(id) = value
                .get("data")
                .and_then(|d| d.get("id"))
                .and_then(|v| v.as_str())
                .filter(|v| v.starts_with("ses"))
            else {
                last = "服务端未返回会话信息".to_string();
                break;
            };
            close_dialog(&d, "dlgImport");
            if let Some(input) = input(&d, "importFile") {
                input.set_value("");
            }
            let _ = w
                .location()
                .set_href(&format!("/s/{}?ok={}", id, encode("已导入会话")));
            return;
        }
        if last.is_empty() {
            last = "ID 连续冲突".to_string();
        }
        show_err(&d, "importErr", &format!("导入失败:{last}"));
        set_busy(btn, false, "");
    });
}

fn new_session_id() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut id = String::from("ses_");
    for _ in 0..24 {
        let n = (js_sys::Math::random() * ALPHABET.len() as f64) as usize % ALPHABET.len();
        id.push(ALPHABET[n] as char);
    }
    id
}

fn open_browse(win: &Window, doc: &Document, target: Target) {
    let input_id = match target {
        Target::New => "newDir",
        Target::Import => "importDir",
    };
    let typed = value_of(doc, input_id).trim().to_string();
    let mut start = if typed.starts_with('/') {
        typed
    } else {
        String::new()
    };
    if start.is_empty() {
        start = UI.with(|ui| ui.borrow().default_dir.clone());
    }
    if !start.starts_with('/') {
        start = UI.with(|ui| ui.borrow().home.clone());
    }
    if !start.starts_with('/') {
        start = "/".to_string();
    }
    UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        ui.target = Some(target);
        ui.browse_filter.clear();
        ui.browse_hi = 0;
        ui.browse_busy = false;
        ui.mkdir_busy = false;
        ui.browse_items.clear();
    });
    if let Some(filter) = input(doc, "browseFilter") {
        filter.set_value("");
    }
    if let Some(row) = elem(doc, "browseNewRow") {
        let _ = row.set_attribute("hidden", "");
    }
    if let Some(name) = input(doc, "browseNewName") {
        name.set_value("");
    }
    show_err(doc, "browseErr", "");
    paint_quick(doc);
    show_dialog(doc, "dlgBrowse");
    if let Some(list) =
        elem(doc, "browseList").and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = list.focus();
    }
    browse_go(win, doc, &start);
}

fn browse_go(win: &Window, doc: &Document, dir: &str) {
    let raw = dir.trim();
    if raw.is_empty() {
        return;
    }
    if !raw.starts_with('/') {
        show_err(doc, "browseErr", "目录需要是绝对路径");
        return;
    }
    let at = norm_path(raw);
    let seq = UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        ui.browse_seq = ui.browse_seq.wrapping_add(1);
        ui.browse_at = at.clone();
        ui.browse_busy = true;
        ui.mkdir_busy = false;
        ui.browse_items.clear();
        ui.browse_seq
    });
    if let Some(input) = input(doc, "browsePath") {
        input.set_value(&at);
    }
    show_err(doc, "browseErr", "");
    paint_browse_list(doc);
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let url = format!("/api/fs/list?location%5Bdirectory%5D={}", encode(&at));
        let (status, base, items, error) = match fetch_json(&w, &url).await {
            Ok((status, value)) if (200..300).contains(&status) => {
                let base = value
                    .get("location")
                    .and_then(|l| l.get("directory"))
                    .and_then(|v| v.as_str())
                    .map(norm_path)
                    .unwrap_or_else(|| at.clone());
                let items = browse_items(&value);
                (status, base, items, String::new())
            }
            Ok((status, value)) => (
                status,
                at.clone(),
                Vec::new(),
                if status == 404 {
                    "目录不存在或无法访问".to_string()
                } else {
                    format!("读取失败:{}", api_error(status, &value))
                },
            ),
            Err(e) => (0, at.clone(), Vec::new(), format!("读取失败:{e}")),
        };
        let current = UI.with(|ui| ui.borrow().browse_seq);
        if current != seq {
            return;
        }
        UI.with(|ui| {
            let mut ui = ui.borrow_mut();
            ui.browse_busy = false;
            ui.browse_at = base.clone();
            ui.browse_items = items;
            ui.browse_hi = 0;
        });
        if let Some(input) = input(&d, "browsePath") {
            input.set_value(&base);
        }
        show_err(&d, "browseErr", &error);
        paint_browse_list(&d);
        if status == 0 && !error.is_empty() {
            // 保持错误文案；列表已置空。
        }
    });
}

fn browse_items(value: &Value) -> Vec<String> {
    let Some(list) = value.get("data").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<String> = list
        .iter()
        .filter(|item| item.get("type").and_then(|v| v.as_str()) == Some("directory"))
        .filter_map(|item| item.get("path").and_then(|v| v.as_str()))
        .map(|path| path.trim_end_matches('/').to_string())
        .filter(|name| !name.is_empty() && !name.starts_with('.'))
        .collect();
    out.sort_by(|a, b| natural_cmp(a, b));
    out.dedup();
    out
}

fn filtered_items() -> Vec<String> {
    UI.with(|ui| {
        let ui = ui.borrow();
        let q = ui.browse_filter.trim().to_lowercase();
        if q.is_empty() {
            ui.browse_items.clone()
        } else {
            ui.browse_items
                .iter()
                .filter(|name| name.to_lowercase().contains(&q))
                .cloned()
                .collect()
        }
    })
}

fn paint_browse_list(doc: &Document) {
    let Some(box_el) = elem(doc, "browseList") else {
        return;
    };
    let (busy, at, hi) = UI.with(|ui| {
        let ui = ui.borrow();
        (ui.browse_busy, ui.browse_at.clone(), ui.browse_hi)
    });
    let can_up = !at.is_empty() && at != "/";
    let rows = filtered_items();
    let mut html = String::new();
    if busy {
        html.push_str("<div class=\"browse-empty\">读取中…</div>");
    } else {
        if can_up {
            let active = if hi == 0 { " active" } else { "" };
            html.push_str(&format!(
                "<div class=\"browse-item up{}\" role=\"option\" data-hi=\"0\"><span class=\"bi-ico\">↰</span><span class=\"bi-name\">..</span><span class=\"bi-sub\">{}</span></div>",
                active,
                escape_html(&parent_of(&at))
            ));
        }
        let off = if can_up { 1 } else { 0 };
        for (i, name) in rows.iter().enumerate() {
            let active = if hi == i + off { " active" } else { "" };
            html.push_str(&format!(
                "<div class=\"browse-item{}\" role=\"option\" data-hi=\"{}\"><span class=\"bi-ico\">▸</span><span class=\"bi-name\">{}</span></div>",
                active,
                i + off,
                escape_html(name)
            ));
        }
        if rows.is_empty() {
            let empty = if UI.with(|ui| !ui.borrow().browse_filter.trim().is_empty()) {
                "没有匹配的目录"
            } else {
                "这里没有子目录"
            };
            html.push_str(&format!("<div class=\"browse-empty\">{empty}</div>"));
        }
    }
    let _ = box_el.set_inner_html(&html);
    if let Ok(Some(active)) = box_el.query_selector(".browse-item.active") {
        if let Ok(active) = active.dyn_into::<web_sys::HtmlElement>() {
            active.scroll_into_view_with_bool(false);
        }
    }
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut an = String::new();
                while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                    an.push(c);
                    ai.next();
                }
                let mut bn = String::new();
                while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                    bn.push(c);
                    bi.next();
                }
                let at = an.trim_start_matches('0');
                let bt = bn.trim_start_matches('0');
                let ord = at.len().cmp(&bt.len()).then_with(|| at.cmp(bt));
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                ai.next();
                bi.next();
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != std::cmp::Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

fn browse_activate(doc: &Document, hi: usize) {
    let (at, can_up) = UI.with(|ui| {
        let ui = ui.borrow();
        (
            ui.browse_at.clone(),
            !ui.browse_at.is_empty() && ui.browse_at != "/",
        )
    });
    if can_up && hi == 0 {
        if let Some(win) = web_sys::window() {
            browse_go(&win, doc, &parent_of(&at));
        }
        return;
    }
    let rows = filtered_items();
    let index = hi.saturating_sub(if can_up { 1 } else { 0 });
    let Some(name) = rows.get(index) else {
        return;
    };
    let next = join_path(&at, name);
    if let Some(win) = web_sys::window() {
        browse_go(&win, doc, &next);
    }
}

fn browse_key(doc: &Document, ev: &KeyboardEvent) {
    let Some(target) = ev.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
        return;
    };
    if target.closest("button").ok().flatten().is_some() {
        return;
    }
    if matches!(
        target.id().as_str(),
        "browsePath" | "browseFilter" | "browseNewName"
    ) {
        return;
    }
    if ev.key() != "ArrowDown" && ev.key() != "ArrowUp" && ev.key() != "Enter" {
        return;
    }
    let (can_up, len) = UI.with(|ui| {
        let ui = ui.borrow();
        (
            !ui.browse_at.is_empty() && ui.browse_at != "/",
            filtered_items().len(),
        )
    });
    let n = len + if can_up { 1 } else { 0 };
    if n == 0 {
        return;
    }
    ev.prevent_default();
    if ev.key() == "Enter" {
        let hi = UI.with(|ui| ui.borrow().browse_hi);
        browse_activate(doc, hi);
        return;
    }
    UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        if ev.key() == "ArrowDown" {
            ui.browse_hi = (ui.browse_hi + 1) % n;
        } else {
            ui.browse_hi = (ui.browse_hi + n - 1) % n;
        }
    });
    paint_browse_list(doc);
}

fn paint_quick(doc: &Document) {
    let Some(box_el) = elem(doc, "browseQuick") else {
        return;
    };
    let (home, dirs) = UI.with(|ui| {
        let ui = ui.borrow();
        (ui.home.clone(), ui.dirs.clone())
    });
    let mut out: Vec<(String, String)> = Vec::new();
    if home.starts_with('/') {
        out.push(("主目录".to_string(), home));
    }
    out.push(("根目录".to_string(), "/".to_string()));
    for dir in dirs {
        if out.len() >= 6 {
            break;
        }
        if !dir.starts_with('/') || out.iter().any(|(_, p)| p == &dir) {
            continue;
        }
        out.push((dir_base(&dir), dir));
    }
    let html = out
        .iter()
        .map(|(label, path)| {
            format!(
                "<button type=\"button\" class=\"chip\" data-path=\"{}\" title=\"{}\">{}</button>",
                escape_html(path),
                escape_html(path),
                escape_html(label)
            )
        })
        .collect::<String>();
    let _ = box_el.set_inner_html(&html);
}

fn browse_pick(win: &Window, doc: &Document) {
    let raw = value_of(doc, "browsePath").trim().to_string();
    if !raw.starts_with('/') {
        show_err(doc, "browseErr", "目录需要是绝对路径");
        return;
    }
    let at = norm_path(&raw);
    let target = UI.with(|ui| ui.borrow().target);
    let input_id = match target {
        Some(Target::New) => "newDir",
        Some(Target::Import) => "importDir",
        None => {
            close_dialog(doc, "dlgBrowse");
            return;
        }
    };
    if let Some(input) = input(doc, input_id) {
        input.set_value(&at);
    }
    close_dialog(doc, "dlgBrowse");
    if target == Some(Target::New) {
        load_meta(win, doc);
    }
}

fn submit_mkdir(win: &Window, doc: &Document) {
    let name = value_of(doc, "browseNewName").trim().to_string();
    if name.is_empty() {
        show_err(doc, "browseErr", "请填写文件夹名字");
        return;
    }
    if name.contains('/') || name.contains('\0') || name == "." || name == ".." {
        show_err(doc, "browseErr", "名字不能包含 /,也不能是 . 或 ..");
        return;
    }
    let (at, browse_seq) = UI.with(|ui| {
        let mut ui = ui.borrow_mut();
        if ui.mkdir_busy {
            return (String::new(), 0);
        }
        if !ui.browse_at.starts_with('/') {
            return (String::new(), 0);
        }
        ui.mkdir_busy = true;
        (ui.browse_at.clone(), ui.browse_seq)
    });
    if at.is_empty() {
        if !UI.with(|ui| ui.borrow().mkdir_busy) {
            show_err(doc, "browseErr", "还没有选中目录");
        }
        return;
    }
    let path = join_path(&at, &name);
    let gen = crate::epoch();
    let w = win.clone();
    let d = doc.clone();
    wasm_bindgen_futures::spawn_local(async move {
        let body = json!({ "path": path });
        let csrf = crate::page_csrf(&d);
        let result = post_json(&w, "/__fs/mkdir", &body, &csrf).await;
        if crate::epoch() != gen {
            return;
        }
        let current_seq = UI.with(|ui| {
            let mut ui = ui.borrow_mut();
            if ui.browse_seq != browse_seq {
                return false;
            }
            ui.mkdir_busy = false;
            true
        });
        if !current_seq {
            return;
        }
        let (status, value) = match result {
            Ok(v) => v,
            Err(e) => {
                show_err(&d, "browseErr", &format!("新建文件夹失败:{e}"));
                return;
            }
        };
        if !(200..300).contains(&status) {
            show_err(&d, "browseErr", &format!("{}", api_error(status, &value)));
            return;
        }
        if let Some(row) = elem(&d, "browseNewRow") {
            let _ = row.set_attribute("hidden", "");
        }
        show_err(&d, "browseErr", "");
        browse_go(&w, &d, &path);
    });
}

async fn fetch_json(win: &Window, url: &str) -> Result<(u16, Value), String> {
    let (status, text) = fetch_text(win, "GET", url, None, None).await?;
    if text.trim().is_empty() {
        return Ok((status, Value::Null));
    }
    serde_json::from_str(&text)
        .map(|value| (status, value))
        .map_err(|e| format!("响应不是 JSON：{e}"))
}

/// 冷目录首次访问时，上游 `/api/model`、`/api/agent` 会先返回空表，再按 provider
/// 分批补齐。连续两次取到相同的非空表再交给下拉框，超时则退回最后一次结果。
async fn fetch_settled_json(win: &Window, url: &str) -> Result<(u16, Value), String> {
    const WAIT_MS: i32 = 250;
    const MAX_MS: f64 = 1500.0;
    let started = js_sys::Date::now();
    let mut previous: Option<Value> = None;
    loop {
        let (status, value) = fetch_json(win, url).await?;
        if !(200..300).contains(&status) {
            return Ok((status, value));
        }
        let non_empty = value
            .get("data")
            .and_then(|v| v.as_array())
            .is_some_and(|list| !list.is_empty());
        if non_empty && previous.as_ref() == Some(&value) {
            return Ok((status, value));
        }
        if js_sys::Date::now() - started >= MAX_MS {
            return Ok((status, value));
        }
        previous = Some(value);
        crate::sleep_ms(win, WAIT_MS).await;
    }
}

async fn post_json(
    win: &Window,
    url: &str,
    body: &Value,
    csrf: &str,
) -> Result<(u16, Value), String> {
    let text = serde_json::to_string(body).map_err(|e| e.to_string())?;
    let csrf = if csrf.is_empty() { None } else { Some(csrf) };
    let (status, text) = fetch_text(win, "POST", url, Some(&text), csrf).await?;
    if text.trim().is_empty() {
        return Ok((status, Value::Null));
    }
    serde_json::from_str(&text)
        .map(|value| (status, value))
        .map_err(|e| format!("响应不是 JSON：{e}"))
}

async fn fetch_text(
    win: &Window,
    method: &str,
    url: &str,
    body: Option<&str>,
    csrf: Option<&str>,
) -> Result<(u16, String), String> {
    let init = RequestInit::new();
    init.set_method(method);
    init.set_mode(RequestMode::SameOrigin);
    if body.is_some() || csrf.is_some() {
        let headers = Headers::new().map_err(|_| "请求头创建失败".to_string())?;
        if let Some(body) = body {
            init.set_body(&JsValue::from_str(body));
            headers
                .set("content-type", "application/json")
                .map_err(|_| "请求头创建失败".to_string())?;
        }
        if let Some(csrf) = csrf {
            headers
                .set("x-ocs-csrf", csrf)
                .map_err(|_| "请求头创建失败".to_string())?;
        }
        init.set_headers(&headers);
    }
    let request =
        Request::new_with_str_and_init(url, &init).map_err(|_| "请求构造失败".to_string())?;
    let value = JsFuture::from(win.fetch_with_request(&request))
        .await
        .map_err(|_| "连接失败".to_string())?;
    let resp: Response = value.dyn_into().map_err(|_| "响应类型异常".to_string())?;
    let status = resp.status();
    let text = JsFuture::from(resp.text().map_err(|_| "读取响应失败".to_string())?)
        .await
        .map_err(|_| "读取响应失败".to_string())?
        .as_string()
        .unwrap_or_default();
    Ok((status, text))
}

async fn read_file(file: &File) -> Result<String, String> {
    let value = JsFuture::from(file.text())
        .await
        .map_err(|_| "读取文件失败".to_string())?;
    Ok(value.as_string().unwrap_or_default())
}

fn api_error(status: u16, value: &Value) -> String {
    let message = value
        .get("message")
        .and_then(|v| v.as_str())
        .or_else(|| value.get("error").and_then(|v| v.as_str()))
        .or_else(|| {
            value
                .get("data")
                .and_then(|d| d.get("message"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("");
    if message.is_empty() {
        format!("上游返回 {status}")
    } else {
        message.to_string()
    }
}

fn encode(text: &str) -> String {
    js_sys::encode_uri_component(text)
        .as_string()
        .unwrap_or_default()
}

fn norm_path(path: &str) -> String {
    if !path.starts_with('/') {
        return path.to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

fn parent_of(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/".to_string();
    }
    match trimmed.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(idx) => trimmed[..idx].to_string(),
    }
}

fn join_path(base: &str, name: &str) -> String {
    if base == "/" {
        format!("/{}", name.trim_matches('/'))
    } else {
        format!("{}/{}", base.trim_end_matches('/'), name.trim_matches('/'))
    }
}

fn dir_base(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    trimmed
        .rsplit('/')
        .next()
        .filter(|v| !v.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}
