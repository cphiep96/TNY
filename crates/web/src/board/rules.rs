//! Tự động hóa: danh sách quy tắc và trình soạn quy tắc.

use super::{
    menu::{Pick, name_of, submit},
    use_board,
};
use crate::{
    components::{
        button::{Button, ButtonVariant},
        switch::Switch,
    },
    ui::{Confirm, Empty, IconButton, Submit},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::{Action, *};

/// Giới hạn của máy chủ.
const MAX_ACTIONS: usize = 10;

/// Quy tắc đang soạn. Nằm ngoài component để lỡ đóng menu cũng không mất.
static DRAFT: GlobalSignal<Option<Draft>> = Signal::global(|| None);

#[derive(Clone, PartialEq)]
struct Draft {
    board: String,
    id: Option<String>,
    name: String,
    enabled: bool,
    trigger: Trigger,
    /// Kèm khóa ổn định, để đổi thứ tự mà ô nhập không bị lẫn.
    actions: Vec<(u32, Action)>,
    next: u32,
}

impl Draft {
    fn new(b: &Board, trigger: Trigger, actions: Vec<Action>) -> Self {
        let next = actions.len() as u32;
        Draft { board: b.id.clone(), id: None, name: String::new(), enabled: true, trigger, actions: (0..).zip(actions).collect(), next }
    }

    /// Mở quy tắc có sẵn. Chỗ nhắc tới thứ đã xóa được để trống, buộc chọn lại trước khi lưu.
    fn open(b: &Board, r: &Rule) -> Self {
        let mut d = Draft::new(b, r.trigger.clone(), r.actions.clone());
        (d.id, d.name, d.enabled) = (Some(r.id.clone()), r.name.clone(), r.enabled);
        if r.trigger != Trigger::Button && r.name == auto_name(b, &r.trigger) {
            d.name.clear();
        }
        match &mut d.trigger {
            Trigger::CardCreated { list_id: Some(l) } | Trigger::CardMoved { list_id: l } if !has_list(b, l) => l.clear(),
            Trigger::LabelAdded { label_id: l } if !has_label(b, l) => l.clear(),
            _ => {}
        }
        for (_, a) in &mut d.actions {
            match a {
                Action::MoveTo { list_id } if !has_list(b, list_id) => list_id.clear(),
                Action::AddLabel { label_id } | Action::RemoveLabel { label_id } if !has_label(b, label_id) => label_id.clear(),
                Action::Assign { user_id } if b.user(user_id).is_none() => user_id.clear(),
                _ => {}
            }
        }
        d
    }

    /// Điều đầu tiên còn thiếu, nói bằng việc cần làm.
    fn problem(&self, b: &Board) -> Option<String> {
        match &self.trigger {
            Trigger::CardCreated { list_id: Some(l) } | Trigger::CardMoved { list_id: l } if !has_list(b, l) => return Some("Chọn danh sách ở phần “Khi”.".into()),
            Trigger::LabelAdded { label_id } if !has_label(b, label_id) => return Some("Chọn nhãn ở phần “Khi”.".into()),
            Trigger::Button if self.name.trim().is_empty() => return Some("Đặt tên cho nút, vì tên này hiện trên thẻ.".into()),
            _ => {}
        }
        if self.actions.is_empty() {
            return Some("Thêm ít nhất một việc ở phần “Thì”.".into());
        }
        self.actions.iter().enumerate().find_map(|(i, (_, a))| {
            let what = match a {
                Action::MoveTo { list_id } if !has_list(b, list_id) => "chọn danh sách",
                Action::AddLabel { label_id } | Action::RemoveLabel { label_id } if !has_label(b, label_id) => "chọn nhãn",
                Action::Assign { user_id } if b.user(user_id).is_none() => "chọn người được giao",
                Action::DueInDays { days } if !(0..=3650).contains(days) => "nhập số ngày từ 0 đến 3650",
                Action::AddChecklist { name, .. } if name.trim().is_empty() => "đặt tên danh sách việc",
                Action::Comment { text } if text.trim().is_empty() => "viết nội dung bình luận",
                _ => return None,
            };
            Some(format!("Việc {}: {what}.", i + 1))
        })
    }
}

fn edit(f: impl FnOnce(&mut Draft)) {
    if let Some(d) = DRAFT.write().as_mut() {
        f(d);
    }
}

/// Danh sách đã lưu trữ không nhận thẻ, nên với quy tắc cũng coi như không còn.
fn has_list(b: &Board, id: &str) -> bool {
    b.list(id).is_some_and(|l| !l.archived)
}
fn has_label(b: &Board, id: &str) -> bool {
    b.labels.iter().any(|l| l.id == id)
}

// ── Diễn giải quy tắc bằng lời ──────────────────────────────────────

#[derive(Clone, PartialEq)]
enum Bit {
    Text(String),
    /// Tên danh sách, nhãn, người.
    Name(String),
    /// Thứ quy tắc nhắc tới nhưng không dùng được nữa.
    Gone(String),
}

fn t(s: impl Into<String>) -> Bit {
    Bit::Text(s.into())
}

fn list_bit(b: &Board, id: &str) -> Bit {
    match b.list(id) {
        // Đang soạn, chưa chọn.
        None if id.is_empty() => t("…"),
        Some(l) if l.archived => Bit::Gone(format!("{} (đã lưu trữ)", l.name)),
        Some(l) => Bit::Name(l.name.clone()),
        None => Bit::Gone("danh sách đã xóa".into()),
    }
}
fn label_bit(b: &Board, id: &str) -> Bit {
    match b.labels.iter().find(|l| l.id == id) {
        None if id.is_empty() => t("…"),
        Some(l) => Bit::Name(name_of(l)),
        None => Bit::Gone("nhãn đã xóa".into()),
    }
}

fn when(b: &Board, trigger: &Trigger) -> Vec<Bit> {
    match trigger {
        Trigger::CardCreated { list_id: None } => vec![t("Khi có thẻ mới")],
        Trigger::CardCreated { list_id: Some(l) } => vec![t("Khi có thẻ mới trong "), list_bit(b, l)],
        Trigger::CardMoved { list_id } => vec![t("Khi thẻ được chuyển vào "), list_bit(b, list_id)],
        Trigger::LabelAdded { label_id } => vec![t("Khi thẻ được gắn nhãn "), label_bit(b, label_id)],
        Trigger::CardCompleted => vec![t("Khi thẻ được đánh dấu hoàn thành")],
        Trigger::ChecklistsDone => vec![t("Khi mọi việc con trong thẻ đã xong")],
        Trigger::DueSoon => vec![t("Khi thẻ còn dưới 24 giờ là đến hạn")],
        Trigger::Overdue => vec![t("Khi thẻ quá hạn")],
        Trigger::Button => vec![t("Khi bấm nút trên thẻ")],
    }
}

fn short(s: &str) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 60 { line.chars().take(59).chain(['…']).collect() } else { line }
}

fn then(b: &Board, a: &Action) -> Vec<Bit> {
    match a {
        Action::MoveTo { list_id } => vec![t("chuyển vào "), list_bit(b, list_id)],
        Action::AddLabel { label_id } => vec![t("gắn nhãn "), label_bit(b, label_id)],
        Action::RemoveLabel { label_id } => vec![t("gỡ nhãn "), label_bit(b, label_id)],
        Action::Assign { user_id } => vec![t("giao cho "), b.user(user_id).map_or(Bit::Gone("người đã rời bảng".into()), |u| Bit::Name(u.name.clone()))],
        Action::SetDone { done: true } => vec![t("đánh dấu hoàn thành")],
        Action::SetDone { done: false } => vec![t("bỏ đánh dấu hoàn thành")],
        Action::DueInDays { days: 0 } => vec![t("đặt hạn chót là hôm đó")],
        Action::DueInDays { days } => vec![t(format!("đặt hạn chót sau {days} ngày"))],
        Action::AddChecklist { name, items } => vec![t("thêm danh sách việc "), Bit::Name(name.clone()), t(format!(" ({} việc)", items.len()))],
        Action::Comment { text } => vec![t(format!("bình luận “{}”", short(text)))],
        Action::Archive => vec![t("lưu trữ thẻ")],
    }
}

fn then_all(b: &Board, actions: &[Action]) -> Vec<Bit> {
    let mut out = vec![];
    for a in actions {
        if !out.is_empty() {
            out.push(t(", "));
        }
        out.extend(then(b, a));
    }
    out
}

fn plain(bits: &[Bit]) -> String {
    bits.iter().map(|b| match b { Bit::Text(s) | Bit::Name(s) | Bit::Gone(s) => s.as_str() }).collect()
}

/// Tên dùng khi người dùng để trống ô tên.
fn auto_name(b: &Board, trigger: &Trigger) -> String {
    plain(&when(b, trigger)).chars().take(200).collect()
}

fn broken(bits: &[Bit]) -> bool {
    bits.iter().any(|b| matches!(b, Bit::Gone(_)))
}

#[component]
fn Sentence(when: Vec<Bit>, then: Vec<Bit>) -> Element {
    let show = |bits: Vec<Bit>| {
        rsx! {
            for (i , b) in bits.into_iter().enumerate() {
                match b {
                    Bit::Text(s) => rsx! { span { key: "{i}", "{s}" } },
                    Bit::Name(s) => rsx! { strong { key: "{i}", "{s}" } },
                    Bit::Gone(s) => rsx! { span { key: "{i}", class: "gone", "{s}" } },
                }
            }
        }
    };
    rsx! {
        p { class: "rule-say",
            {show(when)}
            span { class: "rule-arrow", aria_label: "thì", role: "img", lucide::ArrowRight { size: "14px" } }
            {show(then)}
        }
    }
}

// ── Mẫu có sẵn ──────────────────────────────────────────────────────

/// Tên có chứa trọn một trong các cụm từ (đã bỏ dấu), trừ khi là phủ định như “Chưa xong”.
fn named(name: &str, words: &[&str]) -> bool {
    let n = format!(" {} ", fold(name));
    !n.contains(" chua ") && words.iter().any(|w| n.contains(&format!(" {w} ")))
}

/// Mẫu chỉ dùng danh sách và nhãn đang có trên bảng, bỏ những mẫu đã được dùng.
fn templates(b: &Board) -> Vec<(Trigger, Vec<Action>)> {
    let lists = b.open_lists();
    let list = |words: &[&str]| lists.iter().find(|l| named(&l.name, words)).map(|l| l.id.clone());
    let done = list(&["hoan thanh", "da xong", "xong", "done", "completed"]);
    let doing = list(&["dang lam", "dang thuc hien", "dang xu ly", "doing", "in progress"]);
    let first = lists.first().map(|l| l.id.clone()).filter(|l| Some(l) != done.as_ref());
    let urgent = b.labels.iter().find(|l| named(&l.name, &["khan cap", "khan", "urgent", "qua han"])).map(|l| l.id.clone());

    let mut v = vec![];
    if let Some(list_id) = done {
        let mut a = vec![Action::SetDone { done: true }];
        a.extend(urgent.clone().map(|label_id| Action::RemoveLabel { label_id }));
        v.push((Trigger::CardMoved { list_id: list_id.clone() }, a));
        v.push((Trigger::CardCompleted, vec![Action::MoveTo { list_id }]));
    }
    v.push((
        Trigger::Overdue,
        vec![match urgent {
            Some(label_id) => Action::AddLabel { label_id },
            None => Action::Comment { text: "Thẻ đã quá hạn. Người phụ trách cập nhật tiến độ hoặc đặt lại hạn chót.".into() },
        }],
    ));
    if let Some(l) = first {
        v.push((Trigger::CardCreated { list_id: Some(l) }, vec![Action::DueInDays { days: 7 }]));
    }
    if let Some(list_id) = doing {
        v.push((Trigger::Button, vec![Action::MoveTo { list_id }, Action::DueInDays { days: 3 }]));
    }
    v.push((Trigger::ChecklistsDone, vec![Action::SetDone { done: true }]));
    v.retain(|(t, a)| !b.rules.iter().any(|r| r.trigger == *t && r.actions == *a));
    v.truncate(4);
    v
}

// ── Danh sách quy tắc ───────────────────────────────────────────────

#[component]
pub fn Rules() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let manage = b.is_admin() && !b.closed;
    let mut confirm = use_signal(|| false);
    let mut target = use_signal(|| None::<(String, String)>);
    if manage && DRAFT.read().as_ref().is_some_and(|d| d.board == b.id) {
        return rsx! {
            Editor {}
        };
    }
    let gone = target.read().as_ref().map(|t| t.1.clone()).unwrap_or_default();
    let ideas = if manage { templates(&b) } else { vec![] };
    let new = move |_| *DRAFT.write() = Some(Draft::new(&ctx.get(), Trigger::CardMoved { list_id: String::new() }, vec![]));
    rsx! {
        p { class: "muted", "Quy tắc tự làm việc lặp lại khi thẻ thay đổi. Một quy tắc không kích hoạt quy tắc khác." }
        if !manage {
            p { class: "notice",
                if b.closed { "Bảng đã đóng nên quy tắc không chạy." } else { "Chỉ quản trị bảng mới thêm và sửa được quy tắc." }
            }
        }
        if b.rules.is_empty() {
            Empty { title: "Chưa có quy tắc nào", hint: if manage { "Bắt đầu từ một mẫu bên dưới hoặc tự tạo." } else { "" } }
        }
        ul { class: "rows",
            for r in b.rules.iter().cloned() {
                li { key: "{r.id}", class: "rule", "data-off": !r.enabled,
                    RuleRow { rule: r.clone(), manage, ondelete: move |_| { target.set(Some((r.id.clone(), r.name.clone()))); confirm.set(true); } }
                }
            }
        }
        if manage {
            div { Button { onclick: new, lucide::Plus { size: "16px" } "Tạo quy tắc" } }
        }
        if !ideas.is_empty() {
            section { class: "drawer-part",
                h3 { "Mẫu cho bảng này" }
                ul { class: "ideas",
                    for (i , (trigger , actions)) in ideas.into_iter().enumerate() {
                        li { key: "{i}",
                            button { r#type: "button", class: "idea",
                                onclick: {
                                    let (trigger, actions) = (trigger.clone(), actions.clone());
                                    move |_| {
                                        let mut d = Draft::new(&ctx.get(), trigger.clone(), actions.clone());
                                        if d.trigger == Trigger::Button {
                                            d.name = "Bắt đầu làm".into();
                                        }
                                        *DRAFT.write() = Some(d);
                                    }
                                },
                                Sentence { when: when(&b, &trigger), then: then_all(&b, &actions) }
                                span { class: "idea-use", "Dùng mẫu" }
                            }
                        }
                    }
                }
            }
        }
        Confirm { open: confirm, title: "Xóa quy tắc “{gone}”?", action: "Xóa quy tắc", body: "Quy tắc sẽ ngừng chạy. Những thay đổi nó đã làm trên thẻ vẫn giữ nguyên.",
            onconfirm: move |_| {
                if let Some((id, _)) = target.peek().clone() {
                    ctx.optimistic(|b| b.rules.retain(|r| r.id != id));
                    ctx.run(Cmd::DeleteRule { id });
                }
            },
        }
    }
}

#[component]
fn RuleRow(rule: Rule, manage: bool, ondelete: EventHandler<()>) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let (w, a) = (when(&b, &rule.trigger), then_all(&b, &rule.actions));
    let (dead, partly) = (broken(&w), broken(&a));
    let toggle = {
        let r = rule.clone();
        move |on: bool| {
            ctx.optimistic(|b| if let Some(x) = b.rules.iter_mut().find(|x| x.id == r.id) { x.enabled = on });
            let r = r.clone();
            ctx.run(Cmd::SaveRule { board_id: ctx.get().id.clone(), id: Some(r.id), name: r.name, enabled: on, trigger: r.trigger, actions: r.actions });
        }
    };
    let open = {
        let r = rule.clone();
        move |_| *DRAFT.write() = Some(Draft::open(&ctx.get(), &r))
    };
    rsx! {
        div { class: "row-line",
            if manage {
                Switch { aria_label: "Bật quy tắc {rule.name}", checked: Some(rule.enabled), on_checked_change: toggle }
            }
            p { class: "row-name grow", "{rule.name}" }
            if !rule.enabled {
                span { class: "tag", "Đang tắt" }
            }
            if manage {
                IconButton { label: "Sửa quy tắc {rule.name}", onclick: open, lucide::Pencil { size: "15px" } }
                IconButton { label: "Xóa quy tắc {rule.name}", onclick: move |_| ondelete.call(()), lucide::Trash2 { size: "15px" } }
            }
        }
        // Tên tự đặt đã nói phần “Khi” rồi thì không lặp lại.
        Sentence { when: if rule.name == auto_name(&b, &rule.trigger) { vec![] } else { w }, then: a }
        if dead || partly {
            p { class: "rule-warn",
                lucide::TriangleAlert { size: "14px" }
                span {
                    if dead { "Quy tắc không còn chạy vì điều kiện nhắc tới thứ đã xóa hoặc lưu trữ." } else { "Bước nhắc tới thứ đã xóa hoặc lưu trữ sẽ bị bỏ qua." }
                    if manage { " Bấm sửa để chọn lại." }
                }
            }
        }
        p { class: "option-hint num", if rule.runs == 0 { "Chưa chạy lần nào" } else { "Đã chạy {rule.runs} lần" } }
    }
}

// ── Trình soạn quy tắc ──────────────────────────────────────────────

const TRIGGERS: [(&str, &str); 8] = [
    ("card_moved", "Thẻ được chuyển vào danh sách"),
    ("card_created", "Có thẻ mới"),
    ("card_completed", "Thẻ được đánh dấu hoàn thành"),
    ("checklists_done", "Mọi việc con trong thẻ đã xong"),
    ("label_added", "Thẻ được gắn nhãn"),
    ("due_soon", "Thẻ còn dưới 24 giờ là đến hạn"),
    ("overdue", "Thẻ quá hạn"),
    ("button", "Bấm nút trên thẻ"),
];

fn trigger_key(t: &Trigger) -> &'static str {
    match t {
        Trigger::CardCreated { .. } => "card_created",
        Trigger::CardMoved { .. } => "card_moved",
        Trigger::LabelAdded { .. } => "label_added",
        Trigger::CardCompleted => "card_completed",
        Trigger::ChecklistsDone => "checklists_done",
        Trigger::DueSoon => "due_soon",
        Trigger::Overdue => "overdue",
        Trigger::Button => "button",
    }
}

fn new_trigger(key: &str) -> Trigger {
    match key {
        "card_created" => Trigger::CardCreated { list_id: None },
        "label_added" => Trigger::LabelAdded { label_id: String::new() },
        "card_completed" => Trigger::CardCompleted,
        "checklists_done" => Trigger::ChecklistsDone,
        "due_soon" => Trigger::DueSoon,
        "overdue" => Trigger::Overdue,
        "button" => Trigger::Button,
        _ => Trigger::CardMoved { list_id: String::new() },
    }
}

const ACTIONS: [(&str, &str); 10] = [
    ("move_to", "Chuyển thẻ vào danh sách"),
    ("done", "Đánh dấu hoàn thành"),
    ("undone", "Bỏ đánh dấu hoàn thành"),
    ("add_label", "Gắn nhãn"),
    ("remove_label", "Gỡ nhãn"),
    ("assign", "Giao cho"),
    ("due", "Đặt hạn chót"),
    ("checklist", "Thêm danh sách việc"),
    ("comment", "Viết bình luận"),
    ("archive", "Lưu trữ thẻ"),
];

fn action_key(a: &Action) -> &'static str {
    match a {
        Action::MoveTo { .. } => "move_to",
        Action::SetDone { done: true } => "done",
        Action::SetDone { done: false } => "undone",
        Action::AddLabel { .. } => "add_label",
        Action::RemoveLabel { .. } => "remove_label",
        Action::Assign { .. } => "assign",
        Action::DueInDays { .. } => "due",
        Action::AddChecklist { .. } => "checklist",
        Action::Comment { .. } => "comment",
        Action::Archive => "archive",
    }
}

fn new_action(key: &str) -> Action {
    match key {
        "done" => Action::SetDone { done: true },
        "undone" => Action::SetDone { done: false },
        "add_label" => Action::AddLabel { label_id: String::new() },
        "remove_label" => Action::RemoveLabel { label_id: String::new() },
        "assign" => Action::Assign { user_id: String::new() },
        "due" => Action::DueInDays { days: 3 },
        "checklist" => Action::AddChecklist { name: "Việc cần làm".into(), items: vec![] },
        "comment" => Action::Comment { text: String::new() },
        "archive" => Action::Archive,
        _ => Action::MoveTo { list_id: String::new() },
    }
}

fn owned(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}
fn list_options(b: &Board) -> Vec<(String, String)> {
    b.open_lists().into_iter().map(|l| (l.id.clone(), l.name.clone())).collect()
}
fn label_options(b: &Board) -> Vec<(String, String)> {
    b.labels.iter().map(|l| (l.id.clone(), name_of(l))).collect()
}

#[component]
fn Editor() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let mut tried = use_signal(|| false);
    let Some(d) = DRAFT.read().clone() else { return rsx! {} };
    let is_button = d.trigger == Trigger::Button;
    let auto = auto_name(&b, &d.trigger);
    // Chỉ nhắc chỗ thiếu sau lần bấm lưu đầu tiên, và tự hết khi đã điền.
    let shown = error().or_else(|| d.problem(&b).filter(|_| tried()));
    let save = move |e: FormEvent| {
        e.prevent_default();
        let b = ctx.get();
        let Some(d) = DRAFT.peek().clone() else { return };
        if busy() {
            return;
        }
        tried.set(true);
        error.set(None);
        if d.problem(&b).is_some() {
            return;
        }
        let name = if d.name.trim().is_empty() { auto_name(&b, &d.trigger) } else { d.name.trim().to_owned() };
        let actions = d
            .actions
            .into_iter()
            .map(|(_, a)| match a {
                Action::AddChecklist { name, items } => Action::AddChecklist { name, items: items.into_iter().map(|i| i.trim().to_owned()).filter(|i| !i.is_empty()).collect() },
                a => a,
            })
            .collect();
        busy.set(true);
        spawn(async move {
            let r = submit(ctx, Cmd::SaveRule { board_id: d.board, id: d.id, name, enabled: d.enabled, trigger: d.trigger, actions }).await;
            busy.set(false);
            match r {
                Ok(_) => {
                    ctx.store.success("Đã lưu quy tắc");
                    *DRAFT.write() = None;
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    rsx! {
        form { class: "stack rule-form", onsubmit: save,
            h3 { if d.id.is_some() { "Sửa quy tắc" } else { "Quy tắc mới" } }
            fieldset {
                legend { "Khi" }
                Pick { id: "rule-when", label: "Sự kiện", hide_label: true, value: trigger_key(&d.trigger), options: owned(&TRIGGERS), onpick: move |k: String| edit(|d| d.trigger = new_trigger(&k)) }
                match &d.trigger {
                    Trigger::CardCreated { list_id } => rsx! {
                        Pick { id: "rule-when-list", label: "Trong danh sách", value: list_id.clone().unwrap_or_else(|| "*".into()), placeholder: "Chọn danh sách",
                            options: [("*".to_owned(), "Bất kỳ danh sách nào".to_owned())].into_iter().chain(list_options(&b)).collect::<Vec<_>>(),
                            onpick: move |v: String| edit(|d| d.trigger = Trigger::CardCreated { list_id: (v != "*").then_some(v) }),
                        }
                    },
                    Trigger::CardMoved { list_id } => rsx! {
                        Pick { id: "rule-when-list", label: "Danh sách", value: list_id.clone(), placeholder: "Chọn danh sách", options: list_options(&b), onpick: move |v: String| edit(|d| d.trigger = Trigger::CardMoved { list_id: v }) }
                    },
                    Trigger::LabelAdded { label_id } => rsx! {
                        Pick { id: "rule-when-label", label: "Nhãn", value: label_id.clone(), placeholder: if b.labels.is_empty() { "Bảng chưa có nhãn" } else { "Chọn nhãn" }, options: label_options(&b), onpick: move |v: String| edit(|d| d.trigger = Trigger::LabelAdded { label_id: v }) }
                    },
                    Trigger::DueSoon | Trigger::Overdue => rsx! {
                        p { class: "option-hint", "Chỉ tính thẻ chưa hoàn thành, mỗi hạn chót chạy một lần." }
                    },
                    _ => rsx! {},
                }
            }
            fieldset {
                legend { "Thì lần lượt" }
                if d.actions.is_empty() {
                    p { class: "muted", "Chưa có việc nào. Chọn việc đầu tiên bên dưới." }
                }
                ol { class: "steps",
                    for (i , (key , a)) in d.actions.iter().cloned().enumerate() {
                        Step { key: "{key}", id: key, index: i, last: i + 1 == d.actions.len(), action: a }
                    }
                }
                if d.actions.len() < MAX_ACTIONS {
                    select { class: "select add-step", aria_label: "Thêm việc", value: "",
                        onchange: move |e| {
                            let k = e.value();
                            if !k.is_empty() {
                                edit(|d| {
                                    d.actions.push((d.next, new_action(&k)));
                                    d.next += 1;
                                });
                            }
                        },
                        // Khóa đổi sau mỗi lần thêm: dòng vừa chọn được thay mới nên ô tự về dòng đầu.
                        option { value: "", selected: true, "Thêm việc…" }
                        for (k , name) in ACTIONS {
                            option { key: "{k}-{d.next}", value: "{k}", "{name}" }
                        }
                    }
                } else {
                    p { class: "option-hint", "Mỗi quy tắc có tối đa {MAX_ACTIONS} việc." }
                }
            }
            div { class: "field",
                label { r#for: "rule-name", if is_button { "Tên nút trên thẻ" } else { "Tên quy tắc" } }
                input { id: "rule-name", class: "input", maxlength: 200, value: "{d.name}", placeholder: if is_button { "Ví dụ: Bắt đầu làm" } else { "{auto}" }, oninput: move |e| edit(|d| d.name = e.value()) }
                if !is_button {
                    span { class: "hint", "Để trống thì dùng tên gợi ý." }
                }
            }
            if let Some(e) = shown {
                p { class: "form-error", role: "alert", "{e}" }
            }
            div { class: "row",
                Submit { busy: busy(), "Lưu quy tắc" }
                Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| *DRAFT.write() = None, "Hủy" }
            }
        }
    }
}

/// Sửa hành động có khóa `id` trong bản nháp.
fn set_action(id: u32, a: Action) {
    edit(|d| if let Some(x) = d.actions.iter_mut().find(|x| x.0 == id) { x.1 = a });
}

#[component]
fn Step(id: u32, index: usize, last: bool, action: Action) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let n = index + 1;
    let field = format!("step-{id}-value");
    rsx! {
        li { class: "step",
            div { class: "step-head",
                span { class: "step-no num", aria_hidden: true, "{n}" }
                div { class: "grow",
                    Pick { id: "step-{id}", label: "Việc {n}", hide_label: true, value: action_key(&action), options: owned(&ACTIONS), onpick: move |k: String| set_action(id, new_action(&k)) }
                }
                IconButton { label: "Đưa việc {n} lên trên", disabled: index == 0, onclick: move |_| edit(|d| d.actions.swap(index, index - 1)), lucide::ArrowUp { size: "15px" } }
                IconButton { label: "Đưa việc {n} xuống dưới", disabled: last, onclick: move |_| edit(|d| d.actions.swap(index, index + 1)), lucide::ArrowDown { size: "15px" } }
                IconButton { label: "Bỏ việc {n}", onclick: move |_| edit(|d| d.actions.retain(|x| x.0 != id)), lucide::X { size: "15px" } }
            }
            match action {
                Action::MoveTo { list_id } => rsx! {
                    Pick { id: field, label: "Danh sách", hide_label: true, value: list_id, placeholder: "Chọn danh sách", options: list_options(&b), onpick: move |v| set_action(id, Action::MoveTo { list_id: v }) }
                },
                Action::AddLabel { label_id } => rsx! {
                    Pick { id: field, label: "Nhãn", hide_label: true, value: label_id, placeholder: if b.labels.is_empty() { "Bảng chưa có nhãn" } else { "Chọn nhãn" }, options: label_options(&b), onpick: move |v| set_action(id, Action::AddLabel { label_id: v }) }
                },
                Action::RemoveLabel { label_id } => rsx! {
                    Pick { id: field, label: "Nhãn", hide_label: true, value: label_id, placeholder: if b.labels.is_empty() { "Bảng chưa có nhãn" } else { "Chọn nhãn" }, options: label_options(&b), onpick: move |v| set_action(id, Action::RemoveLabel { label_id: v }) }
                },
                Action::Assign { user_id } => rsx! {
                    Pick { id: field, label: "Người được giao", hide_label: true, value: user_id, placeholder: "Chọn thành viên bảng",
                        options: b.members.iter().map(|m| (m.user.id.clone(), m.user.name.clone())).collect::<Vec<_>>(),
                        onpick: move |v| set_action(id, Action::Assign { user_id: v }),
                    }
                },
                Action::DueInDays { days } => rsx! {
                    div { class: "row",
                        label { r#for: "{field}", "Sau" }
                        // Ô trống hoặc nhập sai được giữ là -1 để báo lỗi khi lưu.
                        input { id: "{field}", class: "input days", r#type: "number", min: 0, max: 3650, value: if days >= 0 { "{days}" } else { "" }, oninput: move |e| set_action(id, Action::DueInDays { days: e.value().trim().parse().unwrap_or(-1) }) }
                        span { "ngày kể từ lúc chạy, lúc 17:00" }
                    }
                },
                Action::AddChecklist { name, items } => {
                    let (n1, i1) = (name.clone(), items.clone());
                    rsx! {
                        div { class: "stack-sm",
                            input { class: "input", maxlength: 200, aria_label: "Tên danh sách việc", placeholder: "Tên danh sách việc", value: "{name}", oninput: move |e| set_action(id, Action::AddChecklist { name: e.value(), items: i1.clone() }) }
                            textarea { class: "input", rows: 4, aria_label: "Các việc, mỗi dòng một việc", placeholder: "Mỗi dòng một việc", value: items.join("\n"),
                                oninput: move |e| set_action(id, Action::AddChecklist { name: n1.clone(), items: e.value().split('\n').map(String::from).collect() }),
                            }
                        }
                    }
                }
                Action::Comment { text } => rsx! {
                    textarea { class: "input", rows: 3, maxlength: 20000, aria_label: "Nội dung bình luận", placeholder: "Nội dung bình luận", value: "{text}", oninput: move |e| set_action(id, Action::Comment { text: e.value() }) }
                },
                Action::SetDone { .. } | Action::Archive => rsx! {},
            }
        }
    }
}
