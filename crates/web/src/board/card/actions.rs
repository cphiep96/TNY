//! Thao tác với cả thẻ: chuyển, sao chép, lưu trữ, xóa.

use super::{CardCtx, use_card};
use crate::{
    Route,
    board::SmallButton,
    components::button::Button,
    state::use_loaded,
    ui::{MenuItem, PopCtl, copy_text},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use std::rc::Rc;
use tny_shared::*;

/// Nơi thẻ sẽ tới.
#[derive(Clone, PartialEq)]
struct Dest {
    board_id: String,
    board_name: String,
    list_id: String,
    index: usize,
    /// Vị trí cuối danh sách.
    last: bool,
}

pub fn archive(cc: CardCtx, archived: bool) {
    cc.edit_card(|c| c.archived = archived);
    cc.patch(CardPatch { archived: Some(archived), ..Default::default() });
}

pub fn ask_delete(cc: CardCtx, title: &str) {
    cc.confirm(
        "Xóa vĩnh viễn thẻ này?",
        format!("“{title}” cùng mọi bình luận, việc cần làm và tệp đính kèm sẽ mất hẳn, không khôi phục được."),
        "Xóa vĩnh viễn",
        Cmd::DeleteCard { id: cc.id() },
    );
}

#[component]
pub fn CardMenu(card: Card) -> Element {
    let cc = use_card();
    let mut copying = use_signal(|| false);
    let can_edit = cc.board.get().can_edit();
    let (link, title, archived) = (Route::card(&card.board_id, &card.id).to_string(), card.title.clone(), card.archived);
    if copying() {
        return rsx! {
            CopyForm { card }
            SmallButton { onclick: move |_| copying.set(false), lucide::ArrowLeft { size: "14px" } "Quay lại" }
        };
    }
    rsx! {
        MenuItem {
            onclick: move |_| {
                let origin = cc.board.store.link_base();
                copy_text(&format!("{origin}{link}"));
                cc.board.store.success("Đã sao chép liên kết");
            },
            lucide::Link { size: "16px" }
            "Sao chép liên kết"
        }
        if can_edit {
            MenuItem { keep_open: true, onclick: move |_| copying.set(true), lucide::Copy { size: "16px" } "Sao chép thẻ" }
            hr { class: "menu-sep" }
            if archived {
                MenuItem { onclick: move |_| archive(cc, false), lucide::ArchiveRestore { size: "16px" } "Khôi phục thẻ" }
                MenuItem { danger: true, onclick: move |_| ask_delete(cc, &title), lucide::Trash2 { size: "16px" } "Xóa vĩnh viễn" }
            } else {
                MenuItem { onclick: move |_| archive(cc, true), lucide::Archive { size: "16px" } "Lưu trữ thẻ" }
            }
        }
    }
}

#[component]
pub fn MoveForm(card: Card) -> Element {
    let cc = use_card();
    let pop = use_context::<PopCtl>();
    let id = card.id.clone();
    let go = move |d: Dest| {
        pop.close();
        let here = cc.board.get();
        let cmd = Cmd::MoveCard { id: id.clone(), list_id: d.list_id.clone(), index: Some(d.index) };
        if d.board_id == here.id {
            let others: Vec<f64> = here.cards_in(&d.list_id).into_iter().filter(|c| c.id != id).map(|c| c.pos).collect();
            let pos = match (d.index.checked_sub(1).and_then(|i| others.get(i)), others.get(d.index)) {
                (Some(a), Some(z)) => (a + z) / 2.0,
                (Some(a), None) => a + 1024.0,
                (None, Some(z)) => z - 1024.0,
                (None, None) => 1024.0,
            };
            cc.edit_card(|c| {
                c.list_id = d.list_id.clone();
                c.pos = pos;
            });
            cc.run(cmd);
        } else {
            dioxus::core::spawn_forever(async move {
                if cc.board.exec(cmd).await.is_some() {
                    cc.board.store.success(format!("Đã chuyển thẻ sang bảng “{}”", d.board_name));
                    cc.close();
                }
            });
        }
    };
    rsx! {
        Destination { card, copy: false, action: "Chuyển thẻ", onsubmit: go }
    }
}

#[component]
fn CopyForm(card: Card) -> Element {
    let cc = use_card();
    let pop = use_context::<PopCtl>();
    let mut title = use_signal(|| card.title.clone());
    let id = card.id.clone();
    let go = move |d: Dest| {
        pop.close();
        let (id, title) = (id.clone(), title.peek().trim().to_owned());
        dioxus::core::spawn_forever(async move {
            // Lệnh sao chép luôn thêm vào cuối; người dùng chọn chỗ khác thì chuyển tiếp ngay sau đó.
            let Some(new) = cc.exec(Cmd::CopyCard { id, list_id: d.list_id.clone(), title }).await.as_ref().and_then(result_id) else { return };
            if !d.last {
                cc.exec(Cmd::MoveCard { id: new, list_id: d.list_id, index: Some(d.index) }).await;
            }
            cc.board.store.success(format!("Đã sao chép thẻ vào bảng “{}”", d.board_name));
        });
    };
    rsx! {
        div { class: "field",
            label { r#for: "cd-copy-title", "Tên thẻ mới" }
            textarea { id: "cd-copy-title", class: "input cd-short", rows: 2, maxlength: 500, value: "{title}", oninput: move |e| title.set(e.value()) }
        }
        Destination { card, copy: true, disabled: title.read().trim().is_empty(), action: "Tạo bản sao", onsubmit: go }
        p { class: "cd-hint", "Bản sao giữ mô tả, nhãn, việc cần làm và ngày. Bình luận và tệp không được sao chép." }
    }
}

/// Chọn bảng, danh sách và vị trí.
#[component]
fn Destination(card: Card, copy: bool, action: String, #[props(default)] disabled: bool, onsubmit: EventHandler<Dest>) -> Element {
    let cc = use_card();
    let here = cc.board.get();
    let mut board_id = use_signal(|| here.id.clone());
    // Bảng khác được chọn gần nhất; rỗng nghĩa là chưa cần tải gì.
    let mut remote = use_signal(String::new);
    let mut list_id = use_signal(|| card.list_id.clone());
    let mut index = use_signal(|| None::<usize>);
    let other = use_loaded::<Rc<Board>>(if remote.read().is_empty() { String::new() } else { format!("/boards/{remote}") });

    let sel = board_id.read().clone();
    let dest = if sel == here.id { Some(here.clone()) } else { other.data.read().clone().filter(|b| b.id == sel) };
    let error = other.error.read().clone().filter(|_| dest.is_none());
    let lists: Vec<List> = dest.iter().flat_map(|b| b.open_lists()).cloned().collect();
    let list = lists.iter().find(|l| l.id == *list_id.read()).or(lists.first()).map(|l| l.id.clone()).unwrap_or_default();
    let spots = dest.as_ref().map_or(0, |b| b.cards_in(&list).iter().filter(|c| copy || c.id != card.id).count());
    let current = (!copy).then(|| here.cards_in(&list).iter().position(|c| c.id == card.id)).flatten();
    let at = index().or(current).unwrap_or(spots).min(spots);
    let allowed = dest.as_ref().is_none_or(|b| b.can_edit());

    let home = cc.board.store.home.read().clone();
    let groups: Vec<(String, Vec<(String, String)>)> = home
        .iter()
        .flat_map(|h| &h.workspaces)
        .map(|w| (w.name.clone(), w.boards.iter().filter(|b| !b.closed && b.id != here.id).map(|b| (b.id.clone(), b.name.clone())).collect::<Vec<_>>()))
        .filter(|g| !g.1.is_empty())
        .collect();
    let blocked = disabled || !allowed || list.is_empty() || (!copy && current == Some(at));
    let (dest_name, list2, here_id) = (dest.as_ref().map(|b| b.name.clone()).unwrap_or_default(), list.clone(), here.id.clone());
    rsx! {
        form {
            class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                onsubmit.call(Dest { board_id: board_id.peek().clone(), board_name: dest_name.clone(), list_id: list2.clone(), index: at, last: at == spots });
            },
            div { class: "field",
                label { r#for: "cd-to-board", "Bảng" }
                select {
                    id: "cd-to-board", class: "select",
                    onchange: move |e| {
                        let v = e.value();
                        if v != here_id { remote.set(v.clone()); }
                        board_id.set(v);
                        index.set(None);
                    },
                    option { value: "{here.id}", selected: sel == here.id, "{here.name} (bảng này)" }
                    for (ws , boards) in groups {
                        optgroup { key: "{ws}", label: "{ws}",
                            for (id , name) in boards {
                                option { key: "{id}", value: "{id}", selected: sel == id, "{name}" }
                            }
                        }
                    }
                }
            }
            if let Some(e) = error {
                p { class: "form-error", role: "alert", "Không tải được bảng đã chọn. {e}" }
                SmallButton { onclick: move |_| other.reload(), "Thử lại" }
            } else if dest.is_none() {
                p { class: "cd-hint", role: "status", "Đang tải các danh sách của bảng" }
            } else if !allowed {
                p { class: "notice warn", "Bạn chỉ được xem bảng này. Hãy chọn bảng khác, hoặc nhờ quản trị bảng cấp quyền." }
            } else if lists.is_empty() {
                p { class: "notice warn", "Bảng này chưa có danh sách nào. Hãy tạo danh sách trước, hoặc chọn bảng khác." }
            } else {
                div { class: "cd-pair",
                    div { class: "field",
                        label { r#for: "cd-to-list", "Danh sách" }
                        select {
                            id: "cd-to-list", class: "select",
                            onchange: move |e| { list_id.set(e.value()); index.set(None); },
                            for l in lists {
                                option { key: "{l.id}", value: "{l.id}", selected: l.id == list, "{l.name}" }
                            }
                        }
                    }
                    div { class: "field",
                        label { r#for: "cd-to-pos", "Vị trí" }
                        select {
                            id: "cd-to-pos", class: "select",
                            onchange: move |e| index.set(e.value().parse().ok()),
                            for i in 0..=spots {
                                option { key: "{list}-{i}", value: "{i}", selected: i == at,
                                    if current == Some(i) { "{i + 1} (hiện tại)" } else { "{i + 1}" }
                                }
                            }
                        }
                    }
                }
            }
            Button { r#type: "submit", disabled: blocked, "{action}" }
        }
    }
}
