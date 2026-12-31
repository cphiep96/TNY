//! Khung ứng dụng: thanh trên, thanh bên, khung trợ lý AI.

use crate::{
    Route,
    board::ai::AiPanel,
    pages::{create::CreateBoard, inbox::Inbox},
    palette::{Help, Offline, Overlay, Palette, UndoBar, use_shortcuts},
    state::{sign_out, use_live_events, use_store},
    ui::{Avatar, BoardDot, BrandMark, IconButton, MenuItem, Pop, apply_theme, pref, set_pref, theme},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

#[component]
pub fn Shell() -> Element {
    let store = use_store();
    // `side`: ngăn kéo trên điện thoại. `mini`: thanh bên thu gọn trên màn hình rộng, được nhớ lại.
    let mut side = use_signal(|| false);
    let mut mini = use_signal(|| pref("side-mini").as_deref() == Some("1"));
    let mut overlay = use_signal(Overlay::default);
    let toggle_side = use_callback(move |()| {
        mini.toggle();
        set_pref("side-mini", if mini() { "1" } else { "0" });
    });
    use_shortcuts(overlay, toggle_side);
    let route = use_route::<Route>();
    use_future(move || async move {
        store.load_me().await;
        store.load_home().await;
    });
    // Đổi trang thì đóng thanh bên (trên điện thoại nó che nội dung).
    use_effect(use_reactive!(|route| {
        let _ = &route;
        side.set(false);
    }));
    let Some(me) = store.me.read().clone() else {
        return rsx! {
            div { class: "boot", aria_busy: true, aria_label: "Đang tải",
                div { class: "boot-top" }
                div { class: "boot-side", "data-mini": mini(), for w in [70, 55, 80, 62] { div { class: "skel", style: "width: {w}%" } } }
            }
        };
    };
    rsx! {
        Live {}
        div { class: "shell", "data-side": side(), "data-mini": mini(), "data-ai": (store.ai_open)(),
            a { class: "skip", href: "#content", "Bỏ qua menu" }
            TopBar { me: me.clone(), onmenu: move |_| side.toggle(), onfind: move |_| overlay.set(Overlay::Palette) }
            if side() {
                div { class: "side-scrim", onclick: move |_| side.set(false) }
            }
            Side { mini: mini(), ontoggle: move |_| toggle_side.call(()) }
            main { id: "content", class: "content", tabindex: "-1", Outlet::<Route> {} }
            if (store.ai_open)() {
                AiPanel {}
            }
        }
        match overlay() {
            Overlay::Palette => rsx! { Palette { overlay, toggle_side } },
            Overlay::Help => rsx! { Help { overlay } },
            Overlay::None => rsx! {},
        }
        UndoBar {}
        Offline {}
    }
}

/// Chỉ mở luồng sự kiện khi đã đăng nhập.
#[component]
fn Live() -> Element {
    use_live_events(use_store());
    rsx! {}
}

#[component]
fn TopBar(me: Me, onmenu: EventHandler<()>, onfind: EventHandler<()>) -> Element {
    let mut store = use_store();
    let nav = use_navigator();
    let mut q = use_signal(String::new);
    rsx! {
        header { class: "top",
            IconButton { label: "Mở menu", class: "only-small", onclick: move |_| onmenu.call(()), lucide::Menu { size: "20px" } }
            Link { to: Route::HomePage {}, class: "brand", aria_label: "Về trang chủ", BrandMark {} }
            form { class: "top-search", role: "search",
                onsubmit: move |e| {
                    e.prevent_default();
                    if !q.read().trim().is_empty() {
                        nav.push(Route::Search { q: q() });
                    }
                },
                lucide::Search { size: "16px" }
                input { r#type: "search", placeholder: "Tìm thẻ, bảng, bình luận", aria_label: "Tìm kiếm", value: "{q}", oninput: move |e| q.set(e.value()) }
                button { r#type: "button", class: "find-key", title: "Tìm nhanh và chạy lệnh", aria_label: "Mở bảng lệnh", onclick: move |_| onfind.call(()), kbd { "Ctrl K" } }
            }
            Pop { class: "btn-create", title: "Tạo bảng mới", width: "lg", trigger: rsx! { lucide::Plus { size: "16px" } span { "Tạo bảng" } },
                CreateBoard { workspace_id: None }
            }
            div { class: "row top-right",
                button {
                    r#type: "button", class: "btn-ghost", aria_pressed: (store.ai_open)(),
                    title: "Trợ lý AI", aria_label: "Trợ lý AI",
                    onclick: move |_| store.ai_open.toggle(),
                    lucide::Sparkles { size: "18px" }
                    span { class: "hide-small", "Trợ lý" }
                }
                Pop { class: "icon-btn bell", label: if me.unread > 0 { "Thông báo, {me.unread} chưa đọc" } else { "Thông báo" }, title: "Thông báo", width: "lg",
                    trigger: rsx! {
                        lucide::Bell { size: "18px" }
                        if me.unread > 0 {
                            span { class: "badge num", if me.unread > 99 { "99+" } else { "{me.unread}" } }
                        }
                    },
                    Inbox {}
                }
                Pop { class: "me-btn", label: "Tài khoản", width: "sm", trigger: rsx! { Avatar { user: me.user.clone(), size: "md" } },
                    UserMenu { me: me.clone() }
                }
            }
        }
    }
}

#[component]
fn UserMenu(me: Me) -> Element {
    let store = use_store();
    let nav = use_navigator();
    let mut current = use_signal(theme);
    rsx! {
        div { class: "me-card",
            strong { class: "truncate", "{me.user.name}" }
            span { class: "muted truncate", "{me.user.email}" }
        }
        MenuItem { onclick: move |_| { nav.push(Route::Settings { tab: String::new() }); }, lucide::Settings { size: "16px" } "Cài đặt tài khoản" }
        if me.site_admin {
            MenuItem { onclick: move |_| { nav.push(Route::Admin { tab: String::new() }); }, lucide::ShieldCheck { size: "16px" } "Quản trị hệ thống" }
        }
        div { class: "seg", role: "radiogroup", aria_label: "Giao diện",
            for (v , name) in [(Some("light"), "Sáng"), (Some("dark"), "Tối"), (None, "Tự động")] {
                button {
                    key: "{name}", r#type: "button", role: "radio", aria_checked: current().as_deref() == v,
                    onclick: move |_| { apply_theme(v); current.set(v.map(String::from)); },
                    "{name}"
                }
            }
        }
        // Menu bị gỡ khỏi trang ngay khi đóng, nên lệnh phải chạy ở phạm vi gốc.
        MenuItem { onclick: move |_| { dioxus::core::spawn_forever(async move { sign_out(store).await }); }, lucide::LogOut { size: "16px" } "Đăng xuất" }
    }
}

/// Các nhóm đang gập trong thanh bên, nhớ theo trình duyệt.
fn closed_groups() -> Vec<String> {
    pref("side-closed").map(|s| s.split(',').filter(|x| !x.is_empty()).map(str::to_owned).collect()).unwrap_or_default()
}

#[component]
fn Side(mini: bool, ontoggle: EventHandler<()>) -> Element {
    let store = use_store();
    let mut closed = use_signal(closed_groups);
    let mut flip = move |id: String| {
        let mut c = closed.write();
        match c.iter().position(|x| *x == id) {
            Some(i) => {
                c.remove(i);
            }
            None => c.push(id),
        }
        set_pref("side-closed", &c.join(","));
    };
    let home = store.home.read();
    let spaces = home.as_ref().map(|h| h.workspaces.clone()).unwrap_or_default();
    let starred: Vec<BoardTile> = spaces.iter().flat_map(|w| &w.boards).filter(|b| b.starred && !b.closed).cloned().collect();
    // Thu gọn thì luôn hiện mọi bảng: không còn tiêu đề nhóm để mở ra.
    let shut = |id: &str| !mini && closed.read().iter().any(|x| x == id);
    let toggle_text = if mini { "Mở rộng thanh bên (Ctrl+B)" } else { "Thu gọn thanh bên (Ctrl+B)" };
    rsx! {
        nav { class: "side", aria_label: "Điều hướng",
            div { class: "side-scroll",
                Link { to: Route::HomePage {}, class: "side-link", active_class: "on", title: if mini { "Tất cả bảng" }, lucide::LayoutDashboard { size: "18px" } span { class: "side-text", "Tất cả bảng" } }
                Link { to: Route::Mine {}, class: "side-link", active_class: "on", title: if mini { "Việc của tôi" }, lucide::ListChecks { size: "18px" } span { class: "side-text", "Việc của tôi" } }
                if !starred.is_empty() {
                    div { class: "side-title",
                        GroupToggle { id: "*", name: "Đã gắn sao", shut: shut("*"), onflip: move |id| flip(id) }
                        span { class: "grow", "Đã gắn sao" }
                    }
                    if !shut("*") { for b in starred { SideBoard { key: "{b.id}", board: b, mini } } }
                }
                for w in spaces {
                    div { key: "{w.id}", class: "side-group",
                        div { class: "side-title",
                            GroupToggle { id: w.id.clone(), name: w.name.clone(), shut: shut(&w.id), onflip: move |id| flip(id) }
                            Link { to: Route::WorkspacePage { id: w.id.clone() }, class: "truncate grow", title: "{w.name}: thành viên và cài đặt", "{w.name}" }
                            if w.role.is_some_and(|r| r >= WsRole::Member) {
                                Pop { class: "icon-btn small", label: "Tạo bảng trong {w.name}", title: "Tạo bảng mới", width: "lg", trigger: rsx! { lucide::Plus { size: "14px" } },
                                    CreateBoard { workspace_id: Some(w.id.clone()) }
                                }
                            }
                        }
                        if !shut(&w.id) {
                            for b in w.boards.iter().filter(|b| !b.closed && !b.is_template) { SideBoard { key: "{b.id}", board: b.clone(), mini } }
                        }
                    }
                }
            }
            button { r#type: "button", class: "side-toggle", title: "{toggle_text}", aria_label: "{toggle_text}", aria_expanded: !mini, onclick: move |_| ontoggle.call(()),
                if mini { lucide::PanelLeftOpen { size: "18px" } } else { lucide::PanelLeftClose { size: "18px" } }
                span { class: "side-text", "Thu gọn" }
            }
        }
    }
}

#[component]
fn GroupToggle(id: String, name: String, shut: bool, onflip: EventHandler<String>) -> Element {
    rsx! {
        button { r#type: "button", class: "icon-btn small group-toggle", aria_expanded: !shut, aria_label: if shut { "Mở nhóm {name}" } else { "Gập nhóm {name}" }, title: if shut { "Mở nhóm" } else { "Gập nhóm" }, onclick: move |_| onflip.call(id.clone()),
            lucide::ChevronDown { size: "14px" }
        }
    }
}

#[component]
fn SideBoard(board: BoardTile, mini: bool) -> Element {
    let here = matches!(use_route::<Route>(), Route::BoardPage { id, .. } if id == board.id);
    rsx! {
        Link { to: Route::board(&board.id), class: if here { "side-link on" } else { "side-link" }, title: "{board.name}",
            BoardDot { id: board.id.clone(), background: board.background.clone(), name: board.name.clone() }
            span { class: "truncate grow side-text", "{board.name}" }
            if board.open_cards > 0 { span { class: "muted num side-text", title: "Thẻ chưa xong", "{board.open_cards}" } }
        }
    }
}
