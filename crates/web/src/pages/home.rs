use super::create::CreateBoard;
use crate::{Route, state::use_store, time, ui::{board_bg, Empty, IconButton, Pop, PopCtl, Submit}};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

#[component]
pub fn HomePage() -> Element {
    let store = use_store();
    let mut closed = use_signal(|| false);
    let home = store.home.read().clone();
    let Some(home) = home else {
        return rsx! { div { class: "page", aria_busy: true, div { class: "skel", style: "height: 34px; width: 220px" } div { class: "skel", style: "height: 180px" } } };
    };
    let all: Vec<&BoardTile> = home.workspaces.iter().flat_map(|w| &w.boards).collect();
    let mut recent: Vec<BoardTile> = all.iter().filter(|b| !b.closed && b.viewed_at.is_some()).map(|b| (*b).clone()).collect();
    recent.sort_by_key(|b| std::cmp::Reverse(b.viewed_at));
    recent.truncate(4);
    let archived: Vec<BoardTile> = all.iter().filter(|b| b.closed).map(|b| (*b).clone()).collect();
    let many = all.iter().filter(|b| !b.closed).count() > 4;
    rsx! {
        crate::ui::PageTitle { text: "Tất cả bảng" }
        div { class: "page home-page",
            header { class: "page-head",
                h1 { "Tất cả bảng" }
                Pop { class: "btn-line", title: "Không gian làm việc mới", trigger: rsx! { lucide::Building2 { size: "16px" } "Tạo không gian" }, NewWorkspace {} }
            }
            if many {
                section { class: "section", header { h2 { "Mở gần đây" } }
                    div { class: "tiles", for b in recent { BoardCard { key: "{b.id}", board: b } } }
                }
            }
            if home.workspaces.is_empty() {
                Empty { title: "Bạn chưa ở không gian làm việc nào", hint: "Không gian làm việc gom các bảng và thành viên của một nhóm. Hãy tạo một không gian, hoặc mở liên kết mời mà nhóm gửi cho bạn." }
            }
            for w in home.workspaces.iter().cloned() {
                section { key: "{w.id}", class: "section",
                    header {
                        h2 { "{w.name}" }
                        if let Some(r) = w.role { span { class: "tag", title: "Vai trò của bạn", "{r.label()}" } }
                        span { class: "grow" }
                        Link { to: Route::WorkspacePage { id: w.id.clone() }, class: "btn-ghost", lucide::Users { size: "16px" } "Thành viên" }
                    }
                    if !w.description.is_empty() { p { class: "muted", "{w.description}" } }
                    div { class: "tiles",
                        for b in w.boards.iter().filter(|b| !b.closed).cloned() { BoardCard { key: "{b.id}", board: b } }
                        if w.role.is_some_and(|r| r >= WsRole::Member) {
                            Pop { class: "tile-new", title: "Tạo bảng mới", width: "lg", trigger: rsx! { lucide::Plus { size: "18px" } "Tạo bảng" }, CreateBoard { workspace_id: Some(w.id.clone()) } }
                        } else if w.boards.iter().all(|b| b.closed) {
                            p { class: "muted", "Bạn chưa được thêm vào bảng nào ở đây." }
                        }
                    }
                }
            }
            if !archived.is_empty() {
                section { class: "section",
                    button { r#type: "button", class: "link", style: "align-self: flex-start", aria_expanded: closed(), onclick: move |_| closed.toggle(),
                        if closed() { "Ẩn bảng đã đóng" } else { "Xem {archived.len()} bảng đã đóng" }
                    }
                    if closed() { div { class: "tiles", for b in archived { BoardCard { key: "{b.id}", board: b } } } }
                }
            }
        }
    }
}

#[component]
fn BoardCard(board: BoardTile) -> Element {
    let store = use_store();
    let (id, starred) = (board.id.clone(), board.starred);
    let (class, style) = board_bg(&board.id, &board.background);
    rsx! {
        article { class: "bcard {class}", style, "data-closed": board.closed,
            Link { to: Route::board(&board.id), class: "bcard-link", "{board.name}" }
            div { class: "bcard-meta",
                if board.is_template { span { "Mẫu" } }
                if board.closed { span { "Đã đóng" } } else { span { class: "num", "{board.open_cards} thẻ chưa xong" } }
                if let Some(t) = board.viewed_at { span { class: "bcard-seen", title: "Lần mở gần nhất", {time::ago(t)} } }
            }
            IconButton { label: if starred { "Bỏ gắn sao {board.name}" } else { "Gắn sao {board.name}" }, class: if starred { "on" } else { "" },
                onclick: move |_| { let id = id.clone(); async move { store.exec(Cmd::StarBoard { id, starred: !starred }).await; store.load_home().await; } },
                lucide::Star { size: "16px", fill: if starred { "currentColor" } else { "none" } }
            }
        }
    }
}

#[component]
fn NewWorkspace() -> Element {
    let store = use_store();
    let pop = use_context::<PopCtl>();
    let mut name = use_signal(String::new);
    let mut desc = use_signal(String::new);
    let mut busy = use_signal(|| false);
    rsx! {
        form { class: "stack",
            onsubmit: move |e| { e.prevent_default(); let pop = pop.clone(); async move {
                busy.set(true);
                if store.exec(Cmd::CreateWorkspace { name: name(), description: desc() }).await.is_some() { store.load_home().await; pop.close(); }
                busy.set(false);
            } },
            div { class: "field", label { r#for: "ws-n", "Tên" } input { id: "ws-n", class: "input", required: true, maxlength: 120, placeholder: "Ví dụ: Phòng Kinh doanh", value: "{name}", oninput: move |e| name.set(e.value()) } }
            div { class: "field", label { r#for: "ws-d", "Mô tả (không bắt buộc)" } textarea { id: "ws-d", class: "input", rows: 2, value: "{desc}", oninput: move |e| desc.set(e.value()) } }
            Submit { busy: busy(), "Tạo không gian" }
        }
    }
}
