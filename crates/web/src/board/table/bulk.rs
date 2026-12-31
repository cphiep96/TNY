//! Sửa hàng loạt các thẻ đang chọn trong chế độ xem danh sách.

use crate::{
    api,
    board::{BoardCtx, use_board},
    components::button::{Button, ButtonSize, ButtonVariant},
    dates::{DateInput, DateTimeInput, MonthInput},
    time,
    ui::{Avatar, IconButton, LabelChip, MenuItem, Pop, PopCtl},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use std::collections::BTreeSet;
use tny_shared::*;

#[derive(Clone, Copy, PartialEq)]
pub struct Bulk {
    /// Id các thẻ đang chọn.
    pub picked: Signal<BTreeSet<String>>,
    /// (đã xong, tổng số) khi đang chạy.
    progress: Signal<Option<(usize, usize)>>,
    failed: Signal<Option<String>>,
}

pub fn use_bulk() -> Bulk {
    Bulk { picked: use_signal(BTreeSet::new), progress: use_signal(|| None), failed: use_signal(|| None) }
}

/// Việc cần làm trên một thẻ.
struct Step {
    id: String,
    title: String,
    cmd: Cmd,
}

fn patch(c: &Card, patch: CardPatch) -> Step {
    Step { id: c.id.clone(), title: c.title.clone(), cmd: Cmd::UpdateCard { id: c.id.clone(), patch } }
}

/// Báo đã xong; với lưu trữ thì kèm nút hoàn tác.
fn finish(ctx: BoardCtx, message: String, archived: Vec<String>) {
    if archived.is_empty() {
        ctx.store.success(message);
        return;
    }
    ctx.store.undo(message, move || {
        let ids = archived.clone();
        dioxus::core::spawn_forever(async move {
            for id in ids {
                let cmd = Cmd::UpdateCard { id, patch: CardPatch { archived: Some(false), ..Default::default() } };
                if ctx.store.exec(cmd).await.is_none() {
                    break;
                }
            }
            ctx.reload();
        });
    });
}

impl Bulk {
    pub fn busy(&self) -> bool {
        self.progress.read().is_some()
    }

    /// Chạy lần lượt từng lệnh. Gặp lỗi thì dừng, nói rõ dừng ở đâu và giữ chọn các thẻ chưa làm.
    /// `verb` là lời báo khi xong, `{n}` được thay bằng số thẻ.
    fn run(mut self, ctx: BoardCtx, steps: Vec<Step>, verb: String, archive: bool) {
        if self.progress.peek().is_some() {
            return;
        }
        self.failed.set(None);
        let total = steps.len();
        if total == 0 {
            ctx.store.success("Các thẻ đã chọn đều đã như vậy");
            return;
        }
        self.progress.set(Some((0, total)));
        // Phạm vi gốc: bảng nổi chứa nút bấm đóng ngay, và chuyển sang màn hình khác vẫn làm nốt.
        dioxus::core::spawn_forever(async move {
            let mut done: Vec<String> = vec![];
            for (i, s) in steps.iter().enumerate() {
                if let Err(e) = api::cmd(&s.cmd).await {
                    let text = format!("Đã làm {i} trên {total} thẻ rồi dừng ở “{}”. {e}", s.title);
                    match self.failed.try_write() {
                        Ok(mut f) => *f = Some(text),
                        Err(_) => ctx.store.error(text),
                    }
                    if let Ok(mut p) = self.picked.try_write() {
                        *p = steps[i..].iter().map(|s| s.id.clone()).collect();
                    }
                    break;
                }
                done.push(s.id.clone());
                if let Ok(mut p) = self.progress.try_write() {
                    *p = Some((i + 1, total));
                }
            }
            if let Ok(mut p) = self.progress.try_write() {
                *p = None;
            }
            ctx.reload();
            // Lưu trữ dở dang vẫn hoàn tác được phần đã làm.
            if done.len() == total || (archive && !done.is_empty()) {
                finish(ctx, verb.replace("{n}", &done.len().to_string()), if archive { done } else { vec![] });
            }
        });
    }
}

/// Thanh thao tác nổi ở cuối bảng, nên hiện ra không làm xê dịch các dòng đang chọn.
#[component]
pub fn BulkBar(bulk: Bulk, cards: Vec<Card>) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let progress = *bulk.progress.read();
    let failed = bulk.failed.read().clone();
    if cards.is_empty() && progress.is_none() && failed.is_none() {
        return rsx! {};
    }
    let (n, off) = (cards.len(), progress.is_some() || cards.is_empty());
    let lists: Vec<List> = b.open_lists().into_iter().cloned().collect();
    let cards = std::rc::Rc::new(cards);
    let (c1, c2, c3) = (cards.clone(), cards.clone(), cards.clone());
    rsx! {
        div { class: "bulk", role: "region", aria_label: "Thao tác với các thẻ đã chọn",
            if let Some(f) = failed {
                p { class: "bulk-error", role: "alert",
                    lucide::TriangleAlert { size: "16px" }
                    span { "{f}" }
                    IconButton { class: "small", label: "Ẩn thông báo lỗi", onclick: move |_| { let mut b = bulk; b.failed.set(None) }, lucide::X { size: "15px" } }
                }
            }
            div { class: "bulk-row",
                span { class: "bulk-count num", role: "status",
                    if let Some((i, total)) = progress {
                        span { class: "spin", lucide::LoaderCircle { size: "16px" } }
                        "Đang xử lý {i}/{total}"
                    } else {
                        "Đã chọn {n} thẻ"
                    }
                }
                div { class: "bulk-actions",
                    Pop { title: "Chuyển tới danh sách", disabled: off, trigger: rsx! { lucide::ArrowRight { size: "16px" } "Chuyển" },
                        for l in lists {
                            MenuItem { key: "{l.id}",
                                onclick: {
                                    let (cards, l) = (c1.clone(), l.clone());
                                    move |_| {
                                        let steps = cards.iter().filter(|c| c.list_id != l.id).map(|c| Step { id: c.id.clone(), title: c.title.clone(), cmd: Cmd::MoveCard { id: c.id.clone(), list_id: l.id.clone(), index: None } }).collect();
                                        bulk.run(ctx, steps, format!("Đã chuyển {{n}} thẻ sang “{}”", l.name), false);
                                    }
                                },
                                span { class: "truncate", "{l.name}" }
                            }
                        }
                    }
                    Pop { title: "Giao hoặc bỏ giao", disabled: off, trigger: rsx! { lucide::UserPlus { size: "16px" } "Người làm" },
                        People { bulk, cards: cards.to_vec() }
                    }
                    if !b.labels.is_empty() {
                        Pop { title: "Gắn hoặc gỡ nhãn", disabled: off, trigger: rsx! { lucide::Tag { size: "16px" } "Nhãn" },
                            Labels { bulk, cards: cards.to_vec() }
                        }
                    }
                    Pop { title: "Hạn chót", disabled: off, trigger: rsx! { lucide::Clock { size: "16px" } "Hạn" },
                        DueForm { bulk, cards: cards.to_vec() }
                    }
                    Pop { title: "Trạng thái", width: "sm", disabled: off, trigger: rsx! { lucide::CircleCheck { size: "16px" } "Xong" },
                        for (done , name) in [(true, "Đánh dấu đã xong"), (false, "Đánh dấu chưa xong")] {
                            MenuItem { key: "{name}",
                                onclick: {
                                    let cards = c2.clone();
                                    move |_| {
                                        let steps = cards.iter().filter(|c| c.done != done).map(|c| patch(c, CardPatch { done: Some(done), ..Default::default() })).collect();
                                        bulk.run(ctx, steps, format!("Đã đánh dấu {{n}} thẻ {}", if done { "đã xong" } else { "chưa xong" }), false);
                                    }
                                },
                                if done { lucide::CircleCheck { size: "16px" } } else { lucide::Circle { size: "16px" } }
                                "{name}"
                            }
                        }
                    }
                    if !b.fields.is_empty() {
                        Pop { title: "Trường tùy chỉnh", disabled: off, trigger: rsx! { lucide::TextCursorInput { size: "16px" } "Trường" },
                            FieldForm { bulk, cards: cards.to_vec() }
                        }
                    }
                    button { r#type: "button", class: "btn-ghost", disabled: off,
                        onclick: move |_| {
                            let steps = c3.iter().map(|c| patch(c, CardPatch { archived: Some(true), ..Default::default() })).collect();
                            bulk.run(ctx, steps, "Đã lưu trữ {n} thẻ".into(), true);
                        },
                        lucide::Archive { size: "16px" }
                        "Lưu trữ"
                    }
                }
                IconButton { label: "Bỏ chọn", disabled: progress.is_some(),
                    onclick: move |_| {
                        let mut b = bulk;
                        b.failed.set(None);
                        b.picked.set(BTreeSet::new());
                    },
                    lucide::X { size: "18px" }
                }
            }
        }
    }
}

/// Dấu bên phải cho biết tất cả hay chỉ một phần thẻ đã chọn có giá trị này.
#[component]
fn Share(have: usize, total: usize) -> Element {
    rsx! {
        if have == total {
            lucide::Check { size: "16px" }
            span { class: "sr", "mọi thẻ đã chọn đều có, bấm để bỏ" }
        } else if have > 0 {
            span { class: "muted num", "{have}/{total}" }
        }
    }
}

/// Mọi thẻ đã có người này thì bấm để bỏ giao, còn lại là giao cho các thẻ chưa có.
#[component]
fn People(bulk: Bulk, cards: Vec<Card>) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let mut find = use_signal(String::new);
    let q = fold(find.read().trim());
    let total = cards.len();
    let cards = std::rc::Rc::new(cards);
    let people: Vec<User> = b.members.iter().map(|m| m.user.clone()).filter(|u| fold(&u.name).contains(&q)).collect();
    rsx! {
        if b.members.len() > 7 {
            input { class: "input", placeholder: "Tìm theo tên", aria_label: "Tìm thành viên", value: "{find}", oninput: move |e| find.set(e.value()) }
        }
        div { class: "bulk-list",
            for u in people {
                {
                    let have = cards.iter().filter(|c| c.members.contains(&u.id)).count();
                    let (cards, id, name) = (cards.clone(), u.id.clone(), u.name.clone());
                    rsx! {
                        MenuItem { key: "{u.id}", keep_open: true, disabled: bulk.busy(),
                            onclick: move |_| {
                                let on = have < total;
                                let steps = cards.iter().filter(|c| c.members.contains(&id) != on).map(|c| Step { id: c.id.clone(), title: c.title.clone(), cmd: Cmd::SetCardMember { id: c.id.clone(), user_id: id.clone(), on } }).collect();
                                bulk.run(ctx, steps, if on { format!("Đã giao {{n}} thẻ cho {name}") } else { format!("Đã bỏ {name} khỏi {{n}} thẻ") }, false);
                            },
                            Avatar { user: u.clone() }
                            span { class: "grow truncate", "{u.name}" }
                            Share { have, total }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn Labels(bulk: Bulk, cards: Vec<Card>) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let total = cards.len();
    let cards = std::rc::Rc::new(cards);
    rsx! {
        div { class: "bulk-list",
            for l in b.labels.iter().cloned() {
                {
                    let have = cards.iter().filter(|c| c.labels.contains(&l.id)).count();
                    let (cards, id, name) = (cards.clone(), l.id.clone(), super::label_name(&l));
                    rsx! {
                        MenuItem { key: "{l.id}", keep_open: true, disabled: bulk.busy(),
                            onclick: move |_| {
                                let on = have < total;
                                let steps = cards.iter().filter(|c| c.labels.contains(&id) != on).map(|c| Step { id: c.id.clone(), title: c.title.clone(), cmd: Cmd::SetCardLabel { id: c.id.clone(), label_id: id.clone(), on } }).collect();
                                bulk.run(ctx, steps, if on { format!("Đã gắn nhãn “{name}” cho {{n}} thẻ") } else { format!("Đã gỡ nhãn “{name}” khỏi {{n}} thẻ") }, false);
                            },
                            span { class: "grow truncate", LabelChip { label: l.clone() } }
                            Share { have, total }
                        }
                    }
                }
            }
        }
    }
}

#[component]
fn DueForm(bulk: Bulk, cards: Vec<Card>) -> Element {
    let ctx = use_board();
    let pop = use_context::<PopCtl>();
    let mut value = use_signal(|| time::fmt(time::today().and_time(super::default_time())));
    // `None` là bỏ hạn.
    let apply = use_callback(move |due: Option<String>| {
        let steps = cards.iter().filter(|c| c.due != due).map(|c| patch(c, CardPatch { due: Some(due.clone()), ..Default::default() })).collect();
        let verb = match &due {
            Some(d) => format!("Đã đặt hạn {} cho {{n}} thẻ", time::short(d)),
            None => "Đã bỏ hạn của {n} thẻ".to_owned(),
        };
        pop.close();
        bulk.run(ctx, steps, verb, false);
    });
    rsx! {
        form { class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                apply.call(Some(value()));
            },
            div { class: "field",
                label { r#for: "bulk-due", "Ngày và giờ" }
                DateTimeInput { id: "bulk-due", value: value(), clear: false, onchange: move |v| value.set(v) }
            }
            div { class: "row",
                Button { r#type: "submit", size: ButtonSize::Sm, "Đặt hạn" }
                Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Outline, onclick: move |_| apply.call(None), "Bỏ hạn" }
            }
        }
    }
}

#[component]
fn FieldForm(bulk: Bulk, cards: Vec<Card>) -> Element {
    let ctx = use_board();
    let pop = use_context::<PopCtl>();
    let b = ctx.get();
    let mut chosen = use_signal(String::new);
    let mut value = use_signal(String::new);
    let Some(f) = b.fields.iter().find(|f| f.id == *chosen.read()).or(b.fields.first()).cloned() else { return rsx! {} };
    let kind = f.kind;
    let bad = kind == FieldKind::Number && !value.read().trim().is_empty() && value.read().trim().replace(',', ".").parse::<f64>().is_err();
    let field = f.clone();
    let apply = use_callback(move |v: String| {
        let v = v.trim().to_owned();
        let old = |c: &Card| c.fields.iter().find(|x| x.field_id == field.id).map(|x| x.value.clone()).unwrap_or_default();
        let steps = cards.iter().filter(|c| old(c) != v).map(|c| Step { id: c.id.clone(), title: c.title.clone(), cmd: Cmd::SetField { card_id: c.id.clone(), field_id: field.id.clone(), value: v.clone() } }).collect();
        pop.close();
        bulk.run(ctx, steps, if v.is_empty() { format!("Đã xóa “{}” ở {{n}} thẻ", field.name) } else { format!("Đã ghi “{}” cho {{n}} thẻ", field.name) }, false);
    });
    rsx! {
        form { class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                let v = value();
                if !v.trim().is_empty() && !bad {
                    apply.call(v);
                }
            },
            div { class: "field",
                label { r#for: "bulk-field", "Trường" }
                select { id: "bulk-field", class: "select",
                    onchange: move |e| {
                        chosen.set(e.value());
                        value.set(String::new());
                    },
                    for x in b.fields.iter() {
                        option { key: "{x.id}", value: "{x.id}", selected: x.id == f.id, "{x.name}" }
                    }
                }
            }
            div { class: "field", key: "{f.id}",
                label { r#for: "bulk-value", "Giá trị mới" }
                match kind {
                    FieldKind::Date => rsx! { DateInput { id: "bulk-value", value: value(), onchange: move |v| value.set(v) } },
                    FieldKind::Month => rsx! { MonthInput { id: "bulk-value", value: value(), onchange: move |v| value.set(v) } },
                    FieldKind::Checkbox | FieldKind::Select => rsx! {
                        select { id: "bulk-value", class: "select", onchange: move |e| value.set(e.value()),
                            option { value: "", selected: value.read().is_empty(), "Chọn giá trị" }
                            if kind == FieldKind::Checkbox {
                                option { value: "true", selected: *value.read() == "true", "Có" }
                            }
                            for o in f.options.iter().filter(|_| kind == FieldKind::Select) {
                                option { key: "{o}", value: "{o}", selected: *value.read() == *o, "{o}" }
                            }
                        }
                    },
                    _ => rsx! {
                        input { id: "bulk-value", class: "input", autocomplete: "off", maxlength: 1000, inputmode: if kind == FieldKind::Number { "decimal" }, aria_invalid: bad, value: "{value}", oninput: move |e| value.set(e.value()) }
                    },
                }
                if bad {
                    p { class: "grid-bad", role: "alert", "Hãy nhập một số, ví dụ 12 hoặc 1,5." }
                }
            }
            div { class: "row",
                Button { r#type: "submit", size: ButtonSize::Sm, disabled: bad, "Ghi giá trị" }
                Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Outline, onclick: move |_| apply.call(String::new()), "Xóa giá trị" }
            }
        }
    }
}
