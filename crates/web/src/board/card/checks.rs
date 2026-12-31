//! Danh sách việc cần làm trong thẻ, kèm gợi ý chia nhỏ việc của AI.

use super::{AiButton, AiWait, CardCtx, InlineEdit, put, swallow, use_card};
use crate::{
    components::button::{Button, ButtonSize, ButtonVariant},
    dates::DateTimeInput,
    time,
    ui::{Avatar, DueBadge, IconButton, MenuItem, Pop, PopCtl},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use std::{cell::RefCell, collections::VecDeque, rc::Rc};
use tny_shared::*;

/// Id tạm của việc vừa gõ, trước khi máy chủ trả id thật.
const TEMP: &str = "tmp-";

#[component]
pub fn Checklists(lists: Vec<Checklist>, can_edit: bool) -> Element {
    let cc = use_card();
    let mut suggestion = use_signal(|| None::<(String, Vec<String>)>);
    if !can_edit && lists.is_empty() {
        return rsx! {};
    }
    let suggest = move |_| {
        spawn(async move {
            if let Some(CardAiResult::Checklist { name, items }) = cc.ask_ai(CardAi::Checklist).await {
                suggestion.set(Some((name, items)));
            }
        });
    };
    rsx! {
        section { class: "cd-sec",
            div { class: "cd-sec-head",
                h3 { "Việc cần làm" }
                span { class: "grow" }
                if can_edit {
                    AiButton { action: CardAi::Checklist, onclick: suggest }
                    Pop { title: "Thêm danh sách việc", trigger: rsx! { lucide::Plus { size: "16px" } "Thêm danh sách" }, NewList {} }
                }
            }
            AiWait { action: CardAi::Checklist }
            if let Some((name, items)) = suggestion() {
                Suggestion { name, items, onclose: move |_| suggestion.set(None) }
            }
            for l in lists {
                ListView { key: "{l.id}", list: l, can_edit }
            }
        }
    }
}

#[component]
fn NewList() -> Element {
    let cc = use_card();
    let pop = use_context::<PopCtl>();
    let mut name = use_signal(|| "Việc cần làm".to_owned());
    rsx! {
        form {
            class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                let n = name.peek().trim().to_owned();
                if !n.is_empty() {
                    cc.run(Cmd::AddChecklist { card_id: cc.id(), name: n, items: vec![] });
                    pop.close();
                }
            },
            div { class: "field",
                label { r#for: "cd-new-list", "Tên danh sách việc" }
                input {
                    id: "cd-new-list", class: "input", maxlength: 200, value: "{name}",
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    oninput: move |e| name.set(e.value()),
                }
            }
            Button { r#type: "submit", disabled: name.read().trim().is_empty(), "Thêm danh sách việc" }
        }
    }
}

/// Gợi ý của AI: chỉ tạo danh sách việc sau khi người dùng xác nhận.
#[component]
fn Suggestion(name: String, items: Vec<String>, onclose: EventHandler<()>) -> Element {
    let cc = use_card();
    let mut name = use_signal(|| name);
    let mut picks = use_signal(|| items.into_iter().map(|t| (t, true)).collect::<Vec<_>>());
    let mut busy = use_signal(|| false);
    let n = picks.read().iter().filter(|p| p.1).count();
    rsx! {
        form {
            class: "cd-ai", aria_label: "Việc do trợ lý AI gợi ý",
            onsubmit: move |e| {
                e.prevent_default();
                let items: Vec<String> = picks.peek().iter().filter(|p| p.1).map(|p| p.0.clone()).collect();
                let title = name.peek().trim().to_owned();
                let cmd = Cmd::AddChecklist { card_id: cc.id(), name: if title.is_empty() { "Việc cần làm".into() } else { title }, items };
                busy.set(true);
                dioxus::core::spawn_forever(async move {
                    let ok = cc.exec(cmd).await.is_some();
                    if put(busy, false) && ok {
                        onclose.call(());
                    }
                });
            },
            p { "Trợ lý AI gợi ý các việc sau. Bỏ chọn việc không cần, rồi tạo danh sách." }
            input { class: "input", aria_label: "Tên danh sách việc", maxlength: 200, value: "{name}", oninput: move |e| name.set(e.value()) }
            div { class: "checks",
                for (i , (text , on)) in picks().into_iter().enumerate() {
                    label { key: "{i}", class: "check cd-pick",
                        input { r#type: "checkbox", checked: on, onchange: move |_| picks.write()[i].1 = !on }
                        span { "{text}" }
                    }
                }
            }
            div { class: "row wrap",
                Button { r#type: "submit", size: ButtonSize::Sm, disabled: n == 0 || busy(), aria_busy: busy(),
                    if busy() { "Đang tạo" } else { "Tạo danh sách với {n} việc" }
                }
                Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Ghost, disabled: busy(), onclick: move |_| onclose.call(()), "Bỏ gợi ý" }
            }
        }
    }
}

#[component]
fn ListView(list: Checklist, can_edit: bool) -> Element {
    let cc = use_card();
    let mut renaming = use_signal(|| false);
    let mut hide = use_signal(|| false);
    let (done, total) = (list.items.iter().filter(|i| i.done).count(), list.items.len());
    let percent = (done * 100).checked_div(total).unwrap_or(0);
    let (id, id2, name) = (list.id.clone(), list.id.clone(), list.name.clone());
    rsx! {
        div { class: "cd-list-box",
            div { class: "cd-list-head",
                h4 { class: "grow",
                    if renaming() {
                        InlineEdit {
                            value: list.name.clone(), label: "Tên danh sách việc", max: 200,
                            onsave: move |v: String| {
                                cc.edit_detail(|d| if let Some(l) = d.checklists.iter_mut().find(|l| l.id == id) { l.name = v.clone() });
                                cc.run(Cmd::RenameChecklist { id: id.clone(), name: v });
                            },
                            onclose: move |_| renaming.set(false),
                        }
                    } else if can_edit {
                        button { r#type: "button", class: "cd-text", title: "Đổi tên danh sách việc", onclick: move |_| renaming.set(true), "{list.name}" }
                    } else {
                        "{list.name}"
                    }
                }
                if done > 0 {
                    button { r#type: "button", class: "btn-ghost cd-small", aria_pressed: hide(), onclick: move |_| hide.toggle(),
                        if hide() { "Hiện {done} việc đã xong" } else { "Ẩn việc đã xong" }
                    }
                }
                if can_edit {
                    IconButton {
                        label: "Xóa danh sách việc {list.name}",
                        onclick: move |_| cc.confirm(
                            "Xóa danh sách việc này?",
                            format!("“{name}” và {total} việc bên trong sẽ mất hẳn."),
                            "Xóa danh sách",
                            Cmd::DeleteChecklist { id: id2.clone() },
                        ),
                        lucide::Trash2 { size: "16px" }
                    }
                }
            }
            if total > 0 {
                div { class: "cd-progress", "data-full": done == total,
                    span { class: "num", "{done}/{total}" }
                    div { role: "progressbar", aria_label: "Tiến độ {list.name}", aria_valuemin: 0, aria_valuemax: total as i64, aria_valuenow: done as i64,
                        div { style: "width: {percent}%" }
                    }
                }
            }
            ul { class: "cd-items",
                for i in list.items.iter().filter(|i| !(hide() && i.done)).cloned() {
                    Item { key: "{i.id}", item: i, can_edit }
                }
            }
            if can_edit { AddItems { list_id: list.id.clone(), empty: total == 0 } }
        }
    }
}

fn edit_item(cc: CardCtx, id: &str, f: impl FnOnce(&mut CheckItem)) {
    cc.edit_detail(|d| {
        if let Some(i) = d.checklists.iter_mut().flat_map(|l| &mut l.items).find(|i| i.id == id) {
            f(i);
        }
    });
}

#[component]
fn Item(item: CheckItem, can_edit: bool) -> Element {
    let cc = use_card();
    let mut editing = use_signal(|| false);
    let can_edit = can_edit && !item.id.starts_with(TEMP);
    let person = item.assignee.as_deref().and_then(|u| cc.user(u));
    let (id, id2, done) = (item.id.clone(), item.id.clone(), item.done);
    rsx! {
        li { class: "cd-item", "data-done": done,
            input {
                r#type: "checkbox", checked: done, disabled: !can_edit, aria_label: "{item.text}",
                onchange: move |_| {
                    edit_item(cc, &id, |i| i.done = !done);
                    cc.edit_card(|c| c.checks_done += if done { -1 } else { 1 });
                    cc.run(Cmd::UpdateCheckItem { id: id.clone(), patch: ItemPatch { done: Some(!done), ..Default::default() } });
                },
            }
            if editing() {
                InlineEdit {
                    value: item.text.clone(), label: "Nội dung việc", max: 1000,
                    onsave: move |v: String| {
                        edit_item(cc, &id2, |i| i.text = v.clone());
                        cc.run(Cmd::UpdateCheckItem { id: id2.clone(), patch: ItemPatch { text: Some(v), ..Default::default() } });
                    },
                    onclose: move |_| editing.set(false),
                }
            } else if can_edit {
                button { r#type: "button", class: "cd-text", title: "Sửa việc này", onclick: move |_| editing.set(true), "{item.text}" }
            } else {
                span { class: "cd-text", "{item.text}" }
            }
            if let Some(d) = item.due.clone() {
                if can_edit {
                    Pop { class: "cd-bare", label: "Sửa hạn của việc", title: "Hạn của việc", trigger: rsx! { DueBadge { due: d, done } },
                        ItemDue { id: item.id.clone(), due: item.due.clone() }
                    }
                } else {
                    DueBadge { due: d, done }
                }
            }
            if let Some(u) = person {
                if can_edit {
                    Pop { class: "cd-bare", label: "Giao cho {u.name}. Đổi người làm", title: "Người làm", trigger: rsx! { Avatar { user: u } },
                        ItemPerson { id: item.id.clone(), assignee: item.assignee.clone() }
                    }
                } else {
                    Avatar { user: u }
                }
            }
            if can_edit {
                Pop { class: "icon-btn cd-more", label: "Thao tác với việc này", title: "Việc", trigger: rsx! { lucide::Ellipsis { size: "16px" } },
                    ItemMenu { item: item.clone() }
                }
            }
        }
    }
}

#[component]
fn ItemMenu(item: CheckItem) -> Element {
    let cc = use_card();
    let mut panel = use_signal(|| "");
    let (id, done) = (item.id.clone(), item.done);
    match panel() {
        "person" => rsx! { ItemPerson { id: item.id, assignee: item.assignee } },
        "due" => rsx! { ItemDue { id: item.id, due: item.due } },
        _ => rsx! {
            MenuItem { keep_open: true, onclick: move |_| panel.set("person"), lucide::UserPlus { size: "16px" } "Giao cho" }
            MenuItem { keep_open: true, onclick: move |_| panel.set("due"), lucide::Clock { size: "16px" } "Đặt hạn" }
            hr { class: "menu-sep" }
            MenuItem {
                danger: true,
                onclick: move |_| {
                    cc.edit_detail(|d| d.checklists.iter_mut().for_each(|l| l.items.retain(|i| i.id != id)));
                    cc.edit_card(|c| {
                        c.checks_total -= 1;
                        c.checks_done -= done as i64;
                    });
                    cc.run(Cmd::DeleteCheckItem { id: id.clone() });
                },
                lucide::Trash2 { size: "16px" }
                "Xóa việc này"
            }
        },
    }
}

#[component]
fn ItemPerson(id: String, assignee: Option<String>) -> Element {
    let cc = use_card();
    let b = cc.board.get();
    let id = use_signal(|| id);
    let assign = move |user: Option<String>| {
        edit_item(cc, &id.peek(), |i| i.assignee = user.clone());
        cc.run(Cmd::UpdateCheckItem { id: id(), patch: ItemPatch { assignee: Some(user), ..Default::default() } });
    };
    rsx! {
        if b.members.is_empty() {
            p { class: "muted", "Bảng chưa có thành viên để giao việc." }
        }
        for u in b.members.iter().map(|m| m.user.clone()) {
            {
                let on = assignee.as_ref() == Some(&u.id);
                let uid = u.id.clone();
                rsx! {
                    MenuItem { key: "{u.id}", onclick: move |_| assign(Some(uid.clone())),
                        Avatar { user: u.clone() }
                        span { class: "grow truncate", "{u.name}" }
                        if on { lucide::Check { size: "16px" } span { class: "sr", "đang được giao" } }
                    }
                }
            }
        }
        if assignee.is_some() {
            MenuItem { onclick: move |_| assign(None), lucide::X { size: "16px" } "Bỏ giao việc" }
        }
    }
}

#[component]
fn ItemDue(id: String, due: Option<String>) -> Element {
    let cc = use_card();
    let pop = use_context::<PopCtl>();
    let pop2 = pop.clone();
    let has = due.is_some();
    let id = use_signal(|| id);
    let mut value = use_signal(|| due.unwrap_or_else(|| format!("{}T17:00", time::today())));
    let save = move |due: Option<String>| {
        edit_item(cc, &id.peek(), |i| i.due = due.clone());
        cc.run(Cmd::UpdateCheckItem { id: id(), patch: ItemPatch { due: Some(due), ..Default::default() } });
    };
    rsx! {
        form {
            class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                save(Some(value()).filter(|v| !v.is_empty()));
                pop.close();
            },
            div { class: "field",
                label { r#for: "cd-item-due", "Hạn" }
                DateTimeInput { id: "cd-item-due", value: value(), clear: false, onchange: move |v| value.set(v) }
            }
            div { class: "row",
                Button { r#type: "submit", "Lưu hạn" }
                if has {
                    Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| { save(None); pop2.close(); }, "Bỏ hạn" }
                }
            }
        }
    }
}

/// Ô thêm việc: Enter để thêm rồi gõ tiếp; dán nhiều dòng thì mỗi dòng thành một việc.
#[component]
fn AddItems(list_id: String, empty: bool) -> Element {
    let cc = use_card();
    let mut open = use_signal(|| false);
    let mut text = use_signal(String::new);
    // Hàng đợi (việc chờ gửi, đang gửi): gửi lần lượt để giữ đúng thứ tự gõ.
    let queue = use_hook(|| Rc::new(RefCell::new((VecDeque::<String>::new(), false))));
    let add = use_callback(move |_: ()| {
        let lines: Vec<String> = text.peek().lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            return;
        }
        text.set(String::new());
        cc.edit_card(|c| c.checks_total += lines.len() as i64);
        cc.edit_detail(|d| {
            if let Some(l) = d.checklists.iter_mut().find(|l| l.id == list_id) {
                for t in &lines {
                    let id = format!("{TEMP}{}", l.items.len());
                    l.items.push(CheckItem { id, text: t.clone(), done: false, assignee: None, due: None });
                }
            }
        });
        let running = {
            let mut q = queue.borrow_mut();
            q.0.extend(lines);
            std::mem::replace(&mut q.1, true)
        };
        if running {
            return;
        }
        let (queue, list_id) = (queue.clone(), list_id.clone());
        dioxus::core::spawn_forever(async move {
            loop {
                let next = queue.borrow_mut().0.pop_front();
                let Some(t) = next else { break };
                if cc.exec(Cmd::AddCheckItem { checklist_id: list_id.clone(), text: t.clone() }).await.is_none() {
                    // Trả các việc chưa thêm được về ô nhập để người dùng thử lại.
                    let mut lost = vec![t];
                    lost.extend(queue.borrow_mut().0.drain(..));
                    if let Ok(mut w) = text.try_write() {
                        lost.push(std::mem::take(&mut *w));
                        *w = lost.join("\n").trim_end().to_owned();
                    }
                }
            }
            queue.borrow_mut().1 = false;
        });
    });
    if !open() {
        return rsx! {
            button { r#type: "button", class: "btn-ghost cd-add", onclick: move |_| open.set(true), lucide::Plus { size: "16px" }
                if empty { "Thêm việc đầu tiên" } else { "Thêm việc" }
            }
        };
    }
    rsx! {
        form { class: "stack-sm cd-add-form", onsubmit: move |e| { e.prevent_default(); add.call(()); },
            textarea {
                class: "input cd-short", rows: 1, placeholder: "Việc cần làm, Enter để thêm tiếp", aria_label: "Việc mới", value: "{text}",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                oninput: move |e| text.set(e.value()),
                onkeydown: move |e| match e.key() {
                    Key::Enter if !e.modifiers().shift() && !e.is_composing() => { e.prevent_default(); add.call(()); }
                    Key::Escape => { swallow(&e); open.set(false); super::leave(); }
                    _ => {}
                },
            }
            div { class: "row",
                Button { r#type: "submit", size: ButtonSize::Sm, disabled: text.read().trim().is_empty(), "Thêm việc" }
                Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Ghost, onclick: move |_| open.set(false), "Xong" }
            }
        }
    }
}
