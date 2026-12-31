//! Bảng lệnh (Ctrl+K), phím tắt toàn cục, thanh hoàn tác và thông báo mất kết nối.

use crate::{
    Route, api,
    state::{Link, sign_out, use_store},
    ui::{BoardDot, IconButton, apply_theme},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use gloo_timers::future::TimeoutFuture;
use tny_shared::*;
use wasm_bindgen::JsCast;

/// Lớp phủ đang mở.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Overlay {
    #[default]
    None,
    Palette,
    Help,
}

/// Đang gõ trong ô nhập, hoặc có hộp thoại mở, thì phím tắt một chữ không được chạy.
fn busy_typing() -> bool {
    let Some(d) = web_sys::window().and_then(|w| w.document()) else { return true };
    let typing = d.active_element().is_some_and(|e| matches!(e.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT") || e.dyn_ref::<web_sys::HtmlElement>().is_some_and(|h| h.is_content_editable()));
    typing || d.query_selector(":popover-open, [role='dialog'][data-state='open'], [role='alertdialog']").ok().flatten().is_some()
}

/// Phím tắt dùng ở mọi trang. `toggle_side` thu gọn hoặc mở thanh bên.
pub fn use_shortcuts(mut overlay: Signal<Overlay>, toggle_side: Callback<()>) {
    let store = use_store();
    use_hook(|| {
        let rt = dioxus::core::Runtime::current();
        let scope = dioxus::core::current_scope_id();
        let doc = web_sys::window().and_then(|w| w.document()).expect("có document");
        let opts = gloo_events::EventListenerOptions::enable_prevent_default();
        std::rc::Rc::new(gloo_events::EventListener::new_with_options(&doc, "keydown", opts, move |e| {
            let Some(e) = e.dyn_ref::<web_sys::KeyboardEvent>() else { return };
            if e.is_composing() || e.alt_key() {
                return;
            }
            let (cmd, key) = (e.ctrl_key() || e.meta_key(), e.key().to_lowercase());
            rt.in_scope(scope, || {
                let hit = match (cmd, key.as_str()) {
                    (true, "k") => {
                        let next = if *overlay.peek() == Overlay::Palette { Overlay::None } else { Overlay::Palette };
                        overlay.set(next);
                        true
                    }
                    (true, "b") if !busy_typing() => {
                        toggle_side.call(());
                        true
                    }
                    // Trong ô nhập, Ctrl+Z vẫn là hoàn tác chữ như bình thường.
                    (true, "z") if !e.shift_key() && !busy_typing() => store.undo_now(),
                    (false, "?") if !busy_typing() => {
                        overlay.set(Overlay::Help);
                        true
                    }
                    (false, "/") if !busy_typing() => web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.query_selector(".top-search input").ok().flatten())
                        .and_then(|i| i.dyn_into::<web_sys::HtmlElement>().ok())
                        .is_some_and(|i| i.focus().is_ok()),
                    _ => false,
                };
                if hit {
                    e.prevent_default();
                }
            });
        }))
    });
}

#[derive(Clone, PartialEq)]
enum Entry {
    Go(Route, &'static str),
    Board(BoardTile),
    Card(CardHit),
    Search(String),
    Theme(&'static str, &'static str),
    Ai,
    Side,
    Help,
    SignOut,
}

impl Entry {
    fn text(&self) -> String {
        match self {
            Entry::Go(_, n) | Entry::Theme(_, n) => (*n).into(),
            Entry::Board(b) => b.name.clone(),
            Entry::Card(c) => c.card.title.clone(),
            Entry::Search(q) => format!("Xem mọi kết quả cho “{q}”"),
            Entry::Ai => "Mở trợ lý AI".into(),
            Entry::Side => "Thu gọn hoặc mở thanh bên".into(),
            Entry::Help => "Xem phím tắt".into(),
            Entry::SignOut => "Đăng xuất".into(),
        }
    }
    fn note(&self) -> String {
        match self {
            Entry::Board(_) => "Bảng".into(),
            Entry::Card(c) => format!("{} / {}", c.board_name, c.list_name),
            Entry::Side => "Ctrl B".into(),
            Entry::Help => "?".into(),
            _ => String::new(),
        }
    }
}

/// Khớp không dấu, cho phép gõ các từ theo thứ tự bất kỳ.
fn fits(text: &str, q: &str) -> bool {
    let t = fold(text);
    fold(q).split_whitespace().all(|w| t.contains(w))
}

#[component]
pub fn Palette(overlay: Signal<Overlay>, toggle_side: Callback<()>) -> Element {
    let mut store = use_store();
    let nav = use_navigator();
    let mut q = use_signal(String::new);
    let mut at = use_signal(|| 0usize);
    let mut found = use_signal(Vec::<CardHit>::new);
    let mut seq = use_signal(|| 0u32);
    let me = store.me.read().clone();
    let query = q.read().trim().to_owned();

    let mut items: Vec<Entry> = vec![];
    if let Some(h) = store.home.read().as_ref() {
        let mut boards: Vec<BoardTile> = h.workspaces.iter().flat_map(|w| &w.boards).filter(|b| !b.closed && fits(&b.name, &query)).cloned().collect();
        // Chưa gõ gì thì gợi ý các bảng mở gần đây.
        boards.sort_by_key(|b| std::cmp::Reverse(b.viewed_at));
        items.extend(boards.into_iter().take(if query.is_empty() { 5 } else { 8 }).map(Entry::Board));
    }
    if !query.is_empty() {
        items.extend(found.read().iter().take(8).cloned().map(Entry::Card));
    }
    let mut actions = vec![
        Entry::Go(Route::HomePage {}, "Tất cả bảng"),
        Entry::Go(Route::Mine {}, "Việc của tôi"),
        Entry::Ai,
        Entry::Theme("light", "Giao diện sáng"),
        Entry::Theme("dark", "Giao diện tối"),
        Entry::Side,
        Entry::Help,
        Entry::Go(Route::Settings { tab: String::new() }, "Cài đặt tài khoản"),
        Entry::Go(Route::Settings { tab: "mcp".into() }, "Kết nối MCP và API"),
    ];
    if me.is_some_and(|m| m.site_admin) {
        actions.push(Entry::Go(Route::Admin { tab: String::new() }, "Quản trị hệ thống"));
        actions.push(Entry::Go(Route::Admin { tab: "brand".into() }, "Thương hiệu, logo và ảnh nền"));
        actions.push(Entry::Go(Route::Admin { tab: "ai".into() }, "Cấu hình mô hình AI"));
    }
    actions.push(Entry::SignOut);
    items.extend(actions.into_iter().filter(|a| fits(&a.text(), &query)));
    if query.chars().count() > 1 {
        items.push(Entry::Search(query.clone()));
    }
    let count = items.len();
    let chosen = at().min(count.saturating_sub(1));

    let run = use_callback(move |e: Entry| {
        overlay.set(Overlay::None);
        match e {
            Entry::Go(r, _) => {
                nav.push(r);
            }
            Entry::Board(b) => {
                nav.push(Route::board(&b.id));
            }
            Entry::Card(c) => {
                nav.push(Route::card(&c.card.board_id, &c.card.id));
            }
            Entry::Search(q) => {
                nav.push(Route::Search { q });
            }
            Entry::Theme(t, _) => apply_theme(Some(t)),
            Entry::Ai => store.ai_open.set(true),
            Entry::Side => toggle_side.call(()),
            Entry::Help => overlay.set(Overlay::Help),
            Entry::SignOut => {
                dioxus::core::spawn_forever(async move { sign_out(store).await });
            }
        }
    });
    let picked = items.get(chosen).cloned();
    rsx! {
        div { class: "pal-back", onclick: move |_| overlay.set(Overlay::None),
            div { class: "pal", role: "dialog", aria_modal: true, aria_label: "Tìm và chạy lệnh", onclick: move |e| e.stop_propagation(),
                div { class: "pal-input",
                    lucide::Search { size: "18px" }
                    input { placeholder: "Tìm bảng, thẻ hoặc lệnh", aria_label: "Tìm bảng, thẻ hoặc lệnh", role: "combobox", aria_expanded: true, aria_controls: "pal-list", aria_activedescendant: "pal-{chosen}", autocomplete: "off", spellcheck: false, value: "{q}",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| {
                            q.set(e.value());
                            at.set(0);
                            let n = seq() + 1;
                            seq.set(n);
                            spawn(async move {
                                TimeoutFuture::new(180).await;
                                let text = q.peek().trim().to_owned();
                                if seq() != n || text.chars().count() < 2 {
                                    return;
                                }
                                if let Ok(r) = api::get::<SearchResult>(&format!("/search?q={}", api::enc(&text))).await && seq() == n {
                                    found.set(r.cards);
                                }
                            });
                        },
                        onkeydown: move |e| {
                            if e.is_composing() {
                                return;
                            }
                            match e.key() {
                                Key::ArrowDown => { e.prevent_default(); at.set(if chosen + 1 < count { chosen + 1 } else { 0 }); }
                                Key::ArrowUp => { e.prevent_default(); at.set(if chosen > 0 { chosen - 1 } else { count.saturating_sub(1) }); }
                                Key::Enter => { e.prevent_default(); if let Some(p) = picked.clone() { run.call(p); } }
                                Key::Escape => { e.stop_propagation(); overlay.set(Overlay::None); }
                                Key::Tab => e.prevent_default(),
                                _ => {}
                            }
                            spawn(async move {
                                TimeoutFuture::new(0).await;
                                if let Some(el) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.query_selector(".pal [aria-selected='true']").ok().flatten()) {
                                    let o = web_sys::ScrollIntoViewOptions::new();
                                    o.set_block(web_sys::ScrollLogicalPosition::Nearest);
                                    el.scroll_into_view_with_scroll_into_view_options(&o);
                                }
                            });
                        },
                    }
                    kbd { "Esc" }
                }
                ul { id: "pal-list", class: "pal-list", role: "listbox", aria_label: "Kết quả",
                    for (i , it) in items.into_iter().enumerate() {
                        li { key: "{i}", id: "pal-{i}", role: "option", aria_selected: i == chosen, onmousemove: move |_| if *at.peek() != i { at.set(i) }, onclick: { let it = it.clone(); move |_| run.call(it.clone()) },
                            match &it {
                                Entry::Board(b) => rsx! { BoardDot { id: b.id.clone(), background: b.background.clone() } },
                                Entry::Card(c) if c.card.done => rsx! { lucide::CircleCheck { size: "16px" } },
                                Entry::Card(_) => rsx! { lucide::Circle { size: "16px" } },
                                Entry::Search(_) => rsx! { lucide::Search { size: "16px" } },
                                Entry::Ai => rsx! { lucide::Sparkles { size: "16px" } },
                                _ => rsx! { lucide::CornerDownRight { size: "16px" } },
                            }
                            span { class: "truncate grow", {it.text()} }
                            span { class: "muted truncate pal-note", {it.note()} }
                        }
                    }
                }
                if count == 0 { p { class: "pal-none muted", "Không có kết quả. Hãy thử từ khóa khác." } }
            }
        }
    }
}

const KEYS: &[(&str, &[(&str, &str)])] = &[
    ("Mọi nơi", &[("Ctrl K", "Tìm bảng, thẻ, lệnh"), ("Ctrl B", "Thu gọn hoặc mở thanh bên"), ("/", "Tới ô tìm kiếm"), ("Ctrl Z", "Hoàn tác việc vừa làm"), ("?", "Xem phím tắt"), ("Esc", "Đóng cửa sổ đang mở")]),
    ("Trên bảng", &[("← ↑ → ↓", "Di chuyển giữa các thẻ"), ("Enter", "Mở thẻ"), ("Space", "Đánh dấu hoàn thành"), ("N", "Thêm thẻ vào danh sách"), ("Ctrl ← →", "Chuyển thẻ sang danh sách bên cạnh"), ("Ctrl ↑ ↓", "Đổi thứ tự thẻ"), ("E", "Lưu trữ thẻ")]),
    ("Trong thẻ", &[("Ctrl Enter", "Gửi bình luận"), ("@", "Nhắc tên thành viên"), ("Ctrl V", "Dán ảnh làm tệp đính kèm")]),
];

#[component]
pub fn Help(overlay: Signal<Overlay>) -> Element {
    rsx! {
        div { class: "pal-back", onclick: move |_| overlay.set(Overlay::None),
            div { class: "pal help", role: "dialog", aria_modal: true, aria_label: "Phím tắt", tabindex: "-1", onclick: move |e| e.stop_propagation(),
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onkeydown: move |e| if e.key() == Key::Escape { overlay.set(Overlay::None) },
                header { class: "row", h2 { class: "grow", "Phím tắt" } IconButton { label: "Đóng", onclick: move |_| overlay.set(Overlay::None), lucide::X { size: "18px" } } }
                div { class: "help-cols",
                    for (title , keys) in KEYS.iter() {
                        section { key: "{title}", h3 { "{title}" }
                            dl { for (k , d) in keys.iter() { div { key: "{k}", dt { "{d}" } dd { for p in k.split(' ') { kbd { key: "{p}", "{p}" } } } } } }
                        }
                    }
                }
            }
        }
    }
}

/// Thanh hoàn tác ở góc dưới.
#[component]
pub fn UndoBar() -> Element {
    let mut store = use_store();
    let u = store.undoing.read().clone();
    rsx! {
        div { class: "undo-zone", role: "status",
            for u in u {
                div { key: "{u.id}", class: "undo",
                    span { class: "grow", "{u.title}" }
                    button { r#type: "button", onclick: move |_| { store.undo_now(); }, "Hoàn tác" }
                    IconButton { label: "Đóng", onclick: move |_| store.undoing.set(None), lucide::X { size: "16px" } }
                }
            }
        }
    }
}

/// Chỉ báo khi đang kết nối tốt mà bị ngắt quá 3 giây, để không nhấp nháy vì gián đoạn ngắn.
#[component]
pub fn Offline() -> Element {
    let store = use_store();
    let mut show = use_signal(|| false);
    use_effect(move || {
        let lost = *store.link.read() == Link::Lost;
        if !lost {
            show.set(false);
            return;
        }
        spawn(async move {
            TimeoutFuture::new(3000).await;
            if *store.link.peek() == Link::Lost {
                show.set(true);
            }
        });
    });
    rsx! {
        if show() {
            div { class: "offline", role: "alert", lucide::WifiOff { size: "16px" } "Mất kết nối tới máy chủ. Đang thử nối lại; thay đổi mới có thể chưa được lưu." }
        }
    }
}
