use crate::{Route, state::{use_loaded, use_store}, time, ui::{Avatar, Empty, LoadError, PopCtl}};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

/// Danh sách thông báo trong bảng nổi của thanh trên.
#[component]
pub fn Inbox() -> Element {
    let store = use_store();
    let nav = use_navigator();
    let pop = use_context::<PopCtl>();
    let list = use_loaded::<Vec<Notification>>("/notifications".into());
    use_effect(move || {
        if *store.notify_event.read() > 0 {
            list.reload();
        }
    });
    let read = move |id: Option<i64>| {
        dioxus::core::spawn_forever(async move {
            store.exec(Cmd::ReadNotifications { id }).await;
        });
    };
    let data = list.data.read().clone();
    rsx! {
        match data {
            None => match (list.error)() {
                Some(m) => rsx! { LoadError { message: m, onretry: move |_| list.reload() } },
                None => rsx! { div { class: "skel", style: "height: 120px" } },
            },
            Some(v) if v.is_empty() => rsx! { Empty { title: "Chưa có thông báo", hint: "Bạn sẽ nhận thông báo khi được giao việc, được nhắc tên, hoặc khi thẻ bạn theo dõi thay đổi hay sắp đến hạn." } },
            Some(v) => rsx! {
                if v.iter().any(|n| !n.read) { button { r#type: "button", class: "link", style: "align-self: flex-end", onclick: move |_| read(None), "Đánh dấu tất cả đã đọc" } }
                ul { class: "inbox",
                    for n in v {
                        li { key: "{n.id}",
                            button { r#type: "button", class: "inbox-item", "data-unread": !n.read,
                                onclick: { let (n, pop) = (n.clone(), pop.clone()); move |_| {
                                    if !n.read { read(Some(n.id)); }
                                    match (&n.board_id, &n.card_id) {
                                        (Some(b), Some(c)) => { nav.push(Route::card(b, c)); }
                                        (Some(b), None) => { nav.push(Route::board(b)); }
                                        _ => { nav.push(Route::HomePage {}); }
                                    }
                                    pop.close();
                                } },
                                if let Some(u) = &n.actor { Avatar { user: u.clone(), size: "md" } } else { span { class: "avatar avatar-md avatar-more", lucide::Clock { size: "16px" } } }
                                span { class: "grow",
                                    span { class: "inbox-text", "{n.text}" }
                                    span { class: "muted", title: time::full(n.created_at), if let Some(b) = &n.board_name { "{b} · " } {time::ago(n.created_at)} }
                                }
                                if !n.read { span { class: "dot", aria_label: "Chưa đọc" } }
                            }
                        }
                    }
                }
            },
        }
    }
}
