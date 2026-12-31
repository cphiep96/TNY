//! Cột thuộc tính: nhãn, thành viên, ngày, ảnh bìa, trường tùy chỉnh, nút của bảng.

use super::{put, use_card};
use crate::{
    board::{SmallButton, labels_of},
    components::button::{Button, ButtonVariant},
    dates::{DateInput, DateTimeInput, MonthInput},
    time,
    ui::{Avatar, ColorPicker, DueBadge, IconButton, LabelChip, Pop, PopCtl},
};
use chrono::Duration;
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

/// Một thuộc tính: dòng tên (bấm để sửa) và giá trị hiện tại.
#[component]
fn Prop(name: String, edit: String, title: String, can_edit: bool, value: Option<Element>, children: Element) -> Element {
    if !can_edit && value.is_none() {
        return rsx! {};
    }
    rsx! {
        section { class: "cd-prop",
            if can_edit {
                Pop { class: "cd-prop-head", label: edit, title,
                    trigger: rsx! {
                        span { "{name}" }
                        if value.is_some() { lucide::Pencil { size: "14px" } } else { lucide::Plus { size: "16px" } }
                    },
                    {children}
                }
            } else {
                h3 { class: "cd-prop-head", "{name}" }
            }
            if let Some(v) = value {
                div { class: "cd-prop-val", {v} }
            }
        }
    }
}

#[component]
pub fn Props(card: Card) -> Element {
    let cc = use_card();
    let b = cc.board.get();
    let can_edit = b.can_edit();
    let labels = labels_of(&b, &card);
    let people: Vec<User> = card.members.iter().filter_map(|id| cc.user(id)).collect();
    let me = cc.board.store.my_id();
    let offer_me = can_edit && (b.joined || b.is_admin()) && !me.is_empty() && !card.members.contains(&me);
    let dated = card.start.is_some() || card.due.is_some();
    let buttons: Vec<Rule> = b.rules.iter().filter(|r| r.enabled && r.trigger == Trigger::Button).cloned().collect();
    rsx! {
        Prop {
            name: "Thành viên", edit: "Sửa thành viên", title: "Thành viên của thẻ", can_edit,
            value: (!people.is_empty() || offer_me).then(|| rsx! {
                for u in people {
                    span { key: "{u.id}", class: "cd-person", Avatar { user: u.clone() } span { class: "truncate", "{u.name}" } }
                }
                if offer_me {
                    button { r#type: "button", class: "link", onclick: move |_| set_member(cc, &me, true), "Giao cho tôi" }
                }
            }),
            MembersPanel { card: card.clone() }
        }
        Prop {
            name: "Nhãn", edit: "Sửa nhãn", title: "Nhãn", can_edit,
            value: (!labels.is_empty()).then(|| rsx! {
                for l in labels {
                    LabelChip { key: "{l.id}", label: l }
                }
            }),
            LabelsPanel { card: card.clone() }
        }
        Prop {
            name: "Ngày", edit: "Sửa ngày bắt đầu và hạn chót", title: "Ngày", can_edit,
            value: dated.then(|| rsx! {
                if let Some(s) = &card.start {
                    span { class: "cd-date", span { class: "muted", "Bắt đầu" } span { class: "num", {time::short(s)} } }
                }
                if let Some(d) = &card.due {
                    span { class: "cd-date", span { class: "muted", "Hạn chót" } DueBadge { due: d.clone(), done: card.done } }
                }
            }),
            DatesForm { start: card.start.clone(), due: card.due.clone() }
        }
        if can_edit {
            Prop { name: "Ảnh bìa", edit: "Chọn ảnh bìa", title: "Ảnh bìa", can_edit, value: None,
                CoverPanel { cover: card.cover.clone() }
            }
        }
        for f in b.fields.iter().cloned() {
            {
                let value = card.fields.iter().find(|v| v.field_id == f.id).map(|v| v.value.clone()).unwrap_or_default();
                rsx! { FieldRow { key: "{f.id}", field: f, value, can_edit } }
            }
        }
        if can_edit && b.is_admin() {
            div { class: "cd-prop",
                Pop { title: "Thêm trường cho mọi thẻ", trigger: rsx! { lucide::Plus { size: "16px" } "Thêm trường" },
                    crate::board::menu::FieldForm {}
                }
            }
        }
        if can_edit && !buttons.is_empty() {
            section { class: "cd-prop cd-rules",
                h3 { class: "cd-prop-head", "Nút của bảng" }
                for r in buttons {
                    RuleButton { key: "{r.id}", id: r.id.clone(), name: r.name.clone() }
                }
            }
        }
    }
}

#[component]
fn RuleButton(id: String, name: String) -> Element {
    let cc = use_card();
    let mut busy = use_signal(|| false);
    rsx! {
        button {
            r#type: "button", class: "btn-line", disabled: busy(), aria_busy: busy(), title: "Chạy “{name}” trên thẻ này",
            onclick: {
                let name = name.clone();
                move |_| {
                    busy.set(true);
                    let (id, name, card_id) = (id.clone(), name.clone(), cc.id());
                    dioxus::core::spawn_forever(async move {
                        if cc.exec(Cmd::RunRule { id, card_id }).await.is_some() {
                            cc.board.store.success(format!("Đã chạy “{name}”"));
                        }
                        put(busy, false);
                    });
                }
            },
            if busy() {
                span { class: "spin", lucide::LoaderCircle { size: "16px" } }
            } else {
                lucide::Zap { size: "16px" }
            }
            span { class: "truncate", "{name}" }
        }
    }
}

fn set_member(cc: super::CardCtx, user: &str, on: bool) {
    cc.edit_card(|c| {
        c.members.retain(|m| m != user);
        if on {
            c.members.push(user.to_owned());
        }
    });
    cc.run(Cmd::SetCardMember { id: cc.id(), user_id: user.to_owned(), on });
}

#[component]
fn MembersPanel(card: Card) -> Element {
    let cc = use_card();
    let b = cc.board.get();
    let mut q = use_signal(String::new);
    let needle = fold(q.read().trim());
    let shown: Vec<User> = b.members.iter().map(|m| m.user.clone()).filter(|u| fold(&u.name).contains(&needle)).collect();
    rsx! {
        if b.members.len() > 7 {
            input { class: "input", r#type: "search", placeholder: "Tìm theo tên", aria_label: "Tìm thành viên", value: "{q}", oninput: move |e| q.set(e.value()) }
        }
        if b.members.is_empty() {
            p { class: "muted", "Bảng chưa có thành viên. Hãy mời thêm người bằng nút Chia sẻ trên bảng." }
        } else if shown.is_empty() {
            p { class: "muted", "Không có thành viên nào tên như vậy." }
        }
        div { class: "checks",
            for u in shown {
                {
                    let (id, on) = (u.id.clone(), card.members.contains(&u.id));
                    rsx! {
                        label { key: "{u.id}", class: "check",
                            input { r#type: "checkbox", checked: on, onchange: move |_| set_member(cc, &id, !on) }
                            Avatar { user: u.clone() }
                            span { class: "truncate", "{u.name}" }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, PartialEq)]
enum LabelView {
    List,
    New,
    Edit(Label),
}

#[component]
fn LabelsPanel(card: Card) -> Element {
    let cc = use_card();
    let b = cc.board.get();
    let mut view = use_signal(|| LabelView::List);
    let mut q = use_signal(String::new);
    match view() {
        LabelView::New => return rsx! { LabelForm { label: None, onclose: move |_| view.set(LabelView::List) } },
        LabelView::Edit(l) => return rsx! { LabelForm { label: l, onclose: move |_| view.set(LabelView::List) } },
        LabelView::List => {}
    }
    let needle = fold(q.read().trim());
    let shown: Vec<Label> = b.labels.iter().filter(|l| needle.is_empty() || fold(&l.name).contains(&needle)).cloned().collect();
    rsx! {
        if b.labels.len() > 8 {
            input { class: "input", r#type: "search", placeholder: "Tìm nhãn", aria_label: "Tìm nhãn", value: "{q}", oninput: move |e| q.set(e.value()) }
        }
        if b.labels.is_empty() {
            p { class: "muted", "Bảng chưa có nhãn nào. Nhãn giúp phân loại và lọc thẻ." }
        } else if shown.is_empty() {
            p { class: "muted", "Không có nhãn nào khớp." }
        }
        div { class: "checks",
            for l in shown {
                {
                    let (id, on, edit) = (l.id.clone(), card.labels.contains(&l.id), l.clone());
                    rsx! {
                        div { key: "{l.id}", class: "cd-label-row",
                            label { class: "check grow",
                                input {
                                    r#type: "checkbox", checked: on,
                                    onchange: move |_| {
                                        cc.edit_card(|c| {
                                            c.labels.retain(|x| *x != id);
                                            if !on { c.labels.push(id.clone()); }
                                        });
                                        cc.run(Cmd::SetCardLabel { id: cc.id(), label_id: id.clone(), on: !on });
                                    },
                                }
                                LabelChip { label: l.clone() }
                            }
                            IconButton { label: "Sửa nhãn {l.name}", onclick: move |_| view.set(LabelView::Edit(edit.clone())), lucide::Pencil { size: "14px" } }
                        }
                    }
                }
            }
        }
        SmallButton { onclick: move |_| view.set(LabelView::New), lucide::Plus { size: "16px" } "Tạo nhãn mới" }
    }
}

/// Tạo nhãn (rồi gắn luôn vào thẻ) hoặc sửa, xóa nhãn có sẵn.
#[component]
fn LabelForm(label: Option<Label>, onclose: EventHandler<()>) -> Element {
    let cc = use_card();
    let old = use_signal(|| label);
    let mut name = use_signal(|| old.peek().as_ref().map(|l| l.name.clone()).unwrap_or_default());
    let mut color = use_signal(|| {
        // Nhãn mới lấy màu đầu tiên chưa dùng.
        let b = cc.board.get();
        let free = LABEL_COLORS.iter().map(|(k, _)| *k).find(|k| !b.labels.iter().any(|l| l.color == *k));
        old.peek().as_ref().map(|l| l.color.clone()).unwrap_or_else(|| free.unwrap_or("green").to_owned())
    });
    let mut deleting = use_signal(|| false);
    let submit = move |e: FormEvent| {
        e.prevent_default();
        let (name, color) = (name.peek().trim().to_owned(), color.peek().clone());
        match old.peek().as_ref() {
            Some(l) => {
                let id = l.id.clone();
                cc.board.optimistic(|b| {
                    if let Some(x) = b.labels.iter_mut().find(|x| x.id == id) {
                        x.name = name.clone();
                        x.color = color.clone();
                    }
                });
                cc.run(Cmd::UpdateLabel { id, name, color });
            }
            None => {
                let (card, board_id) = (cc.id(), cc.board.get().id.clone());
                dioxus::core::spawn_forever(async move {
                    if let Some(label_id) = cc.exec(Cmd::CreateLabel { board_id, name, color }).await.as_ref().and_then(result_id) {
                        cc.exec(Cmd::SetCardLabel { id: card, label_id, on: true }).await;
                    }
                });
            }
        }
        onclose.call(());
    };
    let existing = old.read().clone();
    if let Some(l) = existing.clone().filter(|_| deleting()) {
        let id = l.id.clone();
        return rsx! {
            p { "Xóa nhãn này khỏi mọi thẻ trên bảng? Việc này không hoàn tác được." }
            div { LabelChip { label: l } }
            div { class: "row",
                Button {
                    variant: ButtonVariant::Destructive,
                    onclick: move |_| { cc.run(Cmd::DeleteLabel { id: id.clone() }); onclose.call(()); },
                    "Xóa nhãn"
                }
                Button { variant: ButtonVariant::Ghost, onclick: move |_| deleting.set(false), "Giữ lại" }
            }
        };
    }
    rsx! {
        form { class: "stack", onsubmit: submit,
            div { class: "field",
                label { r#for: "cd-label-name", "Tên nhãn" }
                input {
                    id: "cd-label-name", class: "input", maxlength: 100, placeholder: "Có thể để trống, chỉ dùng màu", value: "{name}",
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    oninput: move |e| name.set(e.value()),
                }
            }
            ColorPicker { value: color(), onpick: move |c| color.set(c) }
            div { LabelChip { label: Label { id: String::new(), name: name.read().trim().to_owned(), color: color() } } }
            div { class: "row",
                Button { r#type: "submit", if existing.is_some() { "Lưu nhãn" } else { "Tạo nhãn" } }
                Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| onclose.call(()), "Quay lại" }
                span { class: "grow" }
                if existing.is_some() {
                    IconButton { label: "Xóa nhãn", class: "cd-danger", onclick: move |_| deleting.set(true), lucide::Trash2 { size: "16px" } }
                }
            }
        }
    }
}

/// Các hạn hay dùng, đều vào 17:00.
fn quick_dates() -> [(&'static str, String); 3] {
    let t = time::today();
    let at = |d: chrono::NaiveDate| format!("{}T17:00", d.format("%Y-%m-%d"));
    [("Hôm nay", at(t)), ("Ngày mai", at(t + Duration::days(1))), ("Thứ Hai tới", at(time::monday(t) + Duration::days(7)))]
}

#[component]
fn DatesForm(start: Option<String>, due: Option<String>) -> Element {
    let cc = use_card();
    let pop = use_context::<PopCtl>();
    let pop2 = pop.clone();
    let has = start.is_some() || due.is_some();
    let mut start = use_signal(|| start.unwrap_or_default());
    let mut due = use_signal(|| due.unwrap_or_default());
    // Chuỗi ngày giờ cùng dạng nên so sánh trực tiếp được.
    let wrong = !start.read().is_empty() && !due.read().is_empty() && *start.read() > *due.read();
    let save = move |s: String, d: String| {
        let opt = |v: String| Some(v).filter(|v| !v.is_empty());
        let (s, d) = (opt(s), opt(d));
        cc.edit_card(|c| {
            c.start = s.clone();
            c.due = d.clone();
        });
        cc.patch(CardPatch { start: Some(s), due: Some(d), ..Default::default() });
    };
    rsx! {
        form {
            class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                // Enter trong ô ngày vừa chốt giá trị mới, nên so lại thay vì dùng `wrong` của lần vẽ trước.
                let (s, d) = (start(), due());
                if s.is_empty() || d.is_empty() || s <= d {
                    save(s, d);
                    pop.close();
                }
            },
            div { class: "field",
                label { r#for: "cd-start", "Bắt đầu" }
                DateTimeInput { id: "cd-start", value: start(), onchange: move |v| start.set(v) }
            }
            div { class: "field",
                label { r#for: "cd-due", "Hạn chót" }
                DateTimeInput { id: "cd-due", value: due(), invalid: wrong, describedby: "cd-due-note", onchange: move |v| due.set(v) }
                div { class: "row wrap cd-quick",
                    for (name , value) in quick_dates() {
                        button { key: "{name}", r#type: "button", class: "btn-line", onclick: move |_| due.set(value.clone()), "{name}" }
                    }
                }
            }
            p { id: "cd-due-note", class: if wrong { "form-error" } else { "cd-hint" }, role: if wrong { "alert" },
                if wrong { "Hạn chót đang trước ngày bắt đầu. Hãy sửa lại một trong hai ngày." } else { "Người theo dõi thẻ được báo khi hạn chót thay đổi." }
            }
            div { class: "row",
                Button { r#type: "submit", disabled: wrong, "Lưu ngày" }
                if has {
                    Button {
                        r#type: "button", variant: ButtonVariant::Ghost,
                        onclick: move |_| { save(String::new(), String::new()); pop2.close(); },
                        "Bỏ cả hai ngày"
                    }
                }
            }
        }
    }
}

pub fn set_cover(cc: super::CardCtx, cover: Option<String>) {
    cc.edit_card(|c| c.cover = cover.clone());
    cc.patch(CardPatch { cover: Some(cover), ..Default::default() });
}

#[component]
fn CoverPanel(cover: Option<String>) -> Element {
    let cc = use_card();
    let images: Vec<Attachment> = cc.detail.data.read().iter().flat_map(|d| &d.attachments).filter(|a| a.is_image()).cloned().collect();
    let color = cover.clone().filter(|c| !c.starts_with("att:")).unwrap_or_default();
    rsx! {
        div { class: "field",
            span { class: "label", "Màu" }
            ColorPicker { value: color, onpick: move |c| set_cover(cc, Some(c)) }
        }
        div { class: "field",
            span { class: "label", "Ảnh đính kèm" }
            if images.is_empty() {
                p { class: "cd-hint", "Đính kèm một ảnh vào thẻ rồi chọn ảnh đó ở đây." }
            } else {
                div { class: "cd-thumbs",
                    for a in images {
                        {
                            let v = format!("att:{}", a.id);
                            let on = cover.as_ref() == Some(&v);
                            rsx! {
                                button {
                                    key: "{a.id}", r#type: "button", aria_pressed: on, aria_label: "Dùng {a.name} làm ảnh bìa", title: "{a.name}",
                                    onclick: move |_| set_cover(cc, Some(v.clone())),
                                    img { src: "{a.url}", alt: "", loading: "lazy" }
                                }
                            }
                        }
                    }
                }
            }
        }
        if cover.is_some() {
            SmallButton { onclick: move |_| set_cover(cc, None), "Bỏ ảnh bìa" }
        }
    }
}

fn valid_number(s: &str) -> bool {
    s.is_empty() || s.replace(',', ".").parse::<f64>().is_ok_and(f64::is_finite)
}

#[component]
fn FieldRow(field: Field, value: String, can_edit: bool) -> Element {
    let cc = use_card();
    let mut text = use_signal(|| value.clone());
    let mut typing = use_signal(|| false);
    // Giá trị đang lưu, để chỉ gửi lệnh khi có thay đổi.
    let mut old = use_signal(|| value.clone());
    // Giá trị đổi từ nơi khác thì cập nhật ô, trừ khi người dùng đang gõ.
    use_effect(use_reactive!(|value| {
        if !*typing.peek() {
            text.set(value.clone());
        }
        old.set(value);
    }));
    let field_id = field.id.clone();
    let save = use_callback(move |v: String| {
        let v = v.trim().to_owned();
        if v == *old.peek() {
            return;
        }
        cc.edit_card(|c| {
            c.fields.retain(|f| f.field_id != field_id);
            if !v.is_empty() {
                c.fields.push(FieldValue { field_id: field_id.clone(), value: v.clone() });
            }
        });
        cc.run(Cmd::SetField { card_id: cc.id(), field_id: field_id.clone(), value: v });
    });
    if !can_edit {
        if value.is_empty() {
            return rsx! {};
        }
        let shown = field.show(&value);
        return rsx! {
            section { class: "cd-prop",
                h3 { class: "cd-prop-head", "{field.name}" }
                div { class: "cd-prop-val", "{shown}" }
            }
        };
    }
    let id = format!("cd-f-{}", field.id);
    let bad = field.kind == FieldKind::Number && !valid_number(text.read().trim());
    if field.kind == FieldKind::Checkbox {
        return rsx! {
            section { class: "cd-prop",
                label { class: "check cd-field-check",
                    input { r#type: "checkbox", checked: value == "true", onchange: move |e| save.call(if e.checked() { "true".into() } else { String::new() }) }
                    "{field.name}"
                }
            }
        };
    }
    rsx! {
        section { class: "cd-prop",
            label { class: "cd-prop-head", r#for: "{id}", "{field.name}" }
            match field.kind {
                FieldKind::Select => rsx! {
                    select { id: "{id}", class: "select", onchange: move |e| save.call(e.value()),
                        option { value: "", selected: value.is_empty(), "Chưa chọn" }
                        for o in field.options.iter() {
                            option { key: "{o}", value: "{o}", selected: *o == value, "{o}" }
                        }
                    }
                },
                FieldKind::Date => rsx! { DateInput { id: id.clone(), value: value.clone(), onchange: move |v| save.call(v) } },
                FieldKind::Month => rsx! { MonthInput { id: id.clone(), value: value.clone(), onchange: move |v| save.call(v) } },
                _ => rsx! {
                    input {
                        id: "{id}", class: "input", r#type: "text", inputmode: if field.kind == FieldKind::Number { "decimal" }, maxlength: 1000,
                        placeholder: "Chưa có", aria_invalid: bad, value: "{text}",
                        onfocusin: move |_| typing.set(true),
                        oninput: move |e| text.set(e.value()),
                        onfocusout: move |_| {
                            typing.set(false);
                            if !bad { save.call(text()); }
                        },
                        onkeydown: move |e| match e.key() {
                            Key::Enter if !e.is_composing() && !bad => save.call(text()),
                            Key::Escape => { super::swallow(&e); text.set(old()); super::leave(); }
                            _ => {}
                        },
                    }
                },
            }
            if bad { p { class: "cd-bad", role: "alert", "Nhập một số, ví dụ 12,5." } }
        }
    }
}
