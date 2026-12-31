//! Menu nhanh của thẻ: mở bằng nút “…”, chuột phải hoặc phím menu.
//!
//! Dùng Popover API ở chế độ `manual` với một lớp trong suốt phủ kín màn hình. Chế độ `auto` không hợp ở đây:
//! trên macOS và Linux, menu mở ngay khi nhấn chuột phải rồi bị chính lần nhả chuột đó đóng lại.

use super::{keys, ops, query, query_all, use_kan};
use crate::{
    Route,
    board::MenuTab,
    time,
    ui::{LabelChip, MenuItem, copy_text},
};
use dioxus::prelude::*;
use dioxus::web::WebEventExt;
use dioxus_icons::lucide;
use tny_shared::*;
use wasm_bindgen::JsCast;

/// Thẻ đang mở menu và chỗ đặt menu (toạ độ màn hình).
#[derive(Clone, PartialEq)]
pub struct Quick {
    card: String,
    x: f64,
    y: f64,
}

impl Quick {
    pub fn at_point(card: &str, x: f64, y: f64) -> Self {
        // Mở bằng bàn phím thì vài trình duyệt báo toạ độ (0, 0).
        if x == 0.0 && y == 0.0 { Self::under_button(card) } else { Quick { card: card.into(), x, y } }
    }

    pub fn under_button(card: &str) -> Self {
        let r = query(&format!("[data-card='{card}'] .tile-more")).map(|e| e.get_bounding_client_rect());
        Quick { card: card.into(), x: r.as_ref().map_or(0.0, |r| r.left()), y: r.as_ref().map_or(0.0, |r| r.bottom() + 4.0) }
    }

    /// Mở xuống nếu ở nửa trên màn hình, ngược lại mở lên; dài quá thì cuộn bên trong. Vì vậy không bao giờ bị cắt.
    fn style(&self) -> String {
        let tall = web_sys::window().and_then(|w| w.inner_height().ok()).and_then(|h| h.as_f64()).unwrap_or(800.0);
        let x = format!("left: max(8px, min({}px, 100vw - 268px));", self.x);
        if self.y < tall * 0.55 {
            format!("{x} top: {}px; max-height: calc(100dvh - {}px)", self.y, self.y + 8.0)
        } else {
            format!("{x} bottom: calc(100dvh - {}px); max-height: {}px", self.y, self.y - 8.0)
        }
    }
}

#[component]
pub fn QuickMenu() -> Element {
    let kan = use_kan();
    let q = kan.quick.read().clone();
    rsx! {
        for q in q {
            Layer { key: "{q.card}", q: q.clone() }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Main,
    Lists,
    Labels,
    Due,
}

#[component]
fn Layer(q: Quick) -> Element {
    let mut kan = use_kan();
    let ctx = kan.ctx;
    let b = ctx.get();
    let mut panel = use_signal(|| Panel::Main);
    let id = use_signal(|| q.card.clone());
    let close = use_callback(move |()| {
        kan.quick.set(None);
        keys::focus_card(id());
    });
    // Đổi mục thì đưa tiêu điểm về đầu mục mới, vì nút vừa bấm không còn nữa.
    use_effect(move || {
        let _ = panel();
        if let Some(e) = query(".quick .menu-item:not(:disabled), .quick .check input").and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = e.focus();
        }
    });
    let Some(card) = b.cards.iter().find(|c| c.id == q.card && !c.archived).cloned() else { return rsx! {} };
    let can_edit = b.can_edit();
    let me = ctx.store.my_id();
    let mine = card.members.contains(&me);
    let link = format!("{}{}", ctx.store.link_base(), Route::card(&b.id, &card.id));
    let lists: Vec<List> = b.open_lists().into_iter().cloned().collect();
    let done = card.done;
    let title = match panel() {
        Panel::Main => card.title.clone(),
        Panel::Lists => "Chuyển sang danh sách".into(),
        Panel::Labels => "Nhãn".into(),
        Panel::Due => "Hạn chót".into(),
    };
    rsx! {
        div { class: "quick-layer", "popover": "manual",
            onmounted: move |e| {
                let el = e.as_web_event();
                if let Ok(f) = js_sys::Reflect::get(&el, &"showPopover".into()) && let Ok(f) = f.dyn_into::<js_sys::Function>() {
                    let _ = f.call0(&el);
                }
                if let Some(b) = query(".quick .menu-item").and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
                    let _ = b.focus();
                }
            },
            onclick: move |_| close.call(()),
            oncontextmenu: move |e| { e.prevent_default(); close.call(()); },
            onkeydown: move |e| match e.key() {
                Key::Escape | Key::ArrowLeft if panel() != Panel::Main => { e.prevent_default(); panel.set(Panel::Main); }
                Key::Escape | Key::Tab => { e.prevent_default(); close.call(()); }
                Key::ArrowDown => { e.prevent_default(); step(1); }
                Key::ArrowUp => { e.prevent_default(); step(-1); }
                _ => {}
            },
            div { class: "quick", role: "dialog", aria_label: "Thao tác với thẻ {card.title}", style: q.style(), onclick: move |e| e.stop_propagation(),
                header { class: "quick-head",
                    if panel() != Panel::Main {
                        button { r#type: "button", class: "icon-btn small", title: "Quay lại", aria_label: "Quay lại", onclick: move |_| panel.set(Panel::Main), lucide::ArrowLeft { size: "15px" } }
                    }
                    p { class: "truncate", title: "{title}", "{title}" }
                }
                match panel() {
                    Panel::Main => rsx! {
                        MenuItem { onclick: move |_| { kan.quick.set(None); ctx.open_card(&id()); }, lucide::Maximize2 { size: "16px" } "Mở thẻ" }
                        if can_edit {
                            MenuItem { onclick: move |_| { ops::set_done(kan, &id(), !done); close.call(()); }, lucide::CircleCheck { size: "16px" } if done { "Bỏ đánh dấu hoàn thành" } else { "Đánh dấu hoàn thành" } }
                            hr { class: "menu-sep" }
                            More { onclick: move |_| panel.set(Panel::Lists), note: b.list(&card.list_id).map(|l| l.name.clone()).unwrap_or_default(), lucide::ArrowRightLeft { size: "16px" } "Chuyển sang" }
                            More { onclick: move |_| panel.set(Panel::Due), note: card.due.as_deref().map(time::short).unwrap_or_default(), lucide::Clock { size: "16px" } "Hạn chót" }
                            More { onclick: move |_| panel.set(Panel::Labels), note: if card.labels.is_empty() { String::new() } else { card.labels.len().to_string() }, lucide::Tag { size: "16px" } "Nhãn" }
                            MenuItem { onclick: { let me = me.clone(); move |_| { ops::set_member(ctx, &id(), &me, !mine); close.call(()); } },
                                if mine { lucide::UserMinus { size: "16px" } "Bỏ giao cho tôi" } else { lucide::UserPlus { size: "16px" } "Giao cho tôi" }
                            }
                        }
                        hr { class: "menu-sep" }
                        MenuItem { onclick: move |_| { copy_text(&link); ctx.store.success("Đã sao chép liên kết"); close.call(()); }, lucide::Link { size: "16px" } "Sao chép liên kết" }
                        if can_edit {
                            MenuItem { onclick: move |_| { kan.quick.set(None); keys::archive(kan, &id()); }, lucide::Archive { size: "16px" } "Lưu trữ thẻ" }
                        }
                    },
                    Panel::Lists => rsx! {
                        for l in lists {
                            MenuItem { key: "{l.id}", disabled: l.id == card.list_id,
                                onclick: {
                                    let to = l.id.clone();
                                    move |_| {
                                        ops::move_card(kan, &id(), &to, usize::MAX);
                                        close.call(());
                                    }
                                },
                                span { class: "truncate grow", title: "{l.name}", "{l.name}" }
                                if l.id == card.list_id { span { class: "quick-note", "đang ở đây" } }
                            }
                        }
                    },
                    Panel::Due => rsx! {
                        for (name , due) in ops::due_presets() {
                            MenuItem { key: "{name}", onclick: { let due = due.clone(); move |_| { ops::set_due(ctx, &id(), Some(due.clone())); close.call(()); } },
                                span { class: "grow", "{name}" }
                                span { class: "quick-note num", {date_note(&due)} }
                            }
                        }
                        hr { class: "menu-sep" }
                        MenuItem { disabled: card.due.is_none(), onclick: move |_| { ops::set_due(ctx, &id(), None); close.call(()); }, lucide::X { size: "16px" } "Bỏ hạn chót" }
                    },
                    Panel::Labels => rsx! {
                        for l in b.labels.iter().cloned() {
                            label { key: "{l.id}", class: "check",
                                input { r#type: "checkbox", checked: card.labels.contains(&l.id), onchange: { let l = l.id.clone(); move |e: FormEvent| ops::set_label(ctx, &id(), &l, e.checked()) } }
                                LabelChip { label: l.clone() }
                            }
                        }
                        if b.labels.is_empty() { p { class: "quick-empty", "Bảng này chưa có nhãn nào." } }
                        hr { class: "menu-sep" }
                        MenuItem { onclick: move |_| { let mut ctx = ctx; kan.quick.set(None); ctx.menu.set(Some(MenuTab::Labels)); }, lucide::Pencil { size: "16px" } if b.labels.is_empty() { "Tạo nhãn" } else { "Sửa nhãn của bảng" } }
                    },
                }
            }
        }
    }
}

/// `17:00 04/01`
fn date_note(due: &str) -> String {
    time::parse(due).map(|d| d.format("%d/%m %H:%M").to_string()).unwrap_or_default()
}

/// Dòng menu mở ra mục con, kèm giá trị hiện tại.
#[component]
fn More(note: String, onclick: EventHandler<()>, children: Element) -> Element {
    rsx! {
        MenuItem { onclick,
            {children}
            span { class: "quick-note truncate grow", title: "{note}", "{note}" }
            lucide::ChevronRight { size: "15px" }
        }
    }
}

/// Đưa tiêu điểm sang dòng kế (`1`) hoặc trước (`-1`), vòng lại khi hết.
fn step(by: isize) {
    let Some(root) = query(".quick") else { return };
    let items = query_all(&root, "button:not(:disabled), input");
    let now = web_sys::window().and_then(|w| w.document()).and_then(|d| d.active_element());
    let at = items.iter().position(|e| Some(e) == now.as_ref()).map_or(-1, |i| i as isize);
    if items.is_empty() {
        return;
    }
    let next = (at + by).rem_euclid(items.len() as isize) as usize;
    if let Some(e) = items[next].dyn_ref::<web_sys::HtmlElement>() {
        let _ = e.focus();
    }
}
