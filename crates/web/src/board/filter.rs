use super::use_board;
use crate::{
    dates::{DateInput, MonthInput},
    time::{self, Due},
    ui::{Avatar, LabelChip},
};
use dioxus::prelude::*;
use std::collections::BTreeMap;
use tny_shared::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DueFilter {
    Overdue,
    Soon,
    None,
}

/// Điều kiện cho một trường tùy chỉnh.
#[derive(Clone, PartialEq, Debug)]
pub enum FieldRule {
    /// Khớp một trong các giá trị; chuỗi rỗng là "chưa điền".
    Picks(Vec<String>),
    /// Từ – đến; bỏ trống một đầu là không giới hạn đầu đó.
    Range(String, String),
    Contains(String),
}

impl FieldRule {
    fn active(&self) -> bool {
        match self {
            FieldRule::Picks(p) => !p.is_empty(),
            FieldRule::Range(a, b) => !a.trim().is_empty() || !b.trim().is_empty(),
            FieldRule::Contains(t) => !t.trim().is_empty(),
        }
    }
    fn hit(&self, kind: FieldKind, value: &str) -> bool {
        match self {
            FieldRule::Picks(p) => p.iter().any(|x| x == value),
            FieldRule::Contains(t) => fold(value).contains(&fold(t.trim())),
            FieldRule::Range(..) if value.is_empty() => false,
            FieldRule::Range(a, b) if kind == FieldKind::Number => {
                let num = |s: &str| s.trim().replace(',', ".").parse::<f64>().ok();
                let Some(v) = num(value) else { return false };
                num(a).is_none_or(|a| v >= a) && num(b).is_none_or(|b| v <= b)
            }
            // Ngày và kỳ viết theo năm-tháng-ngày nên so sánh chuỗi là đủ.
            FieldRule::Range(a, b) => (a.is_empty() || value >= a.as_str()) && (b.is_empty() || value <= b.as_str()),
        }
    }
}

#[derive(Clone, PartialEq, Default, Debug)]
pub struct Filter {
    pub text: String,
    pub labels: Vec<String>,
    /// Id người dùng; chuỗi rỗng nghĩa là "chưa giao ai".
    pub members: Vec<String>,
    pub due: Option<DueFilter>,
    pub hide_done: bool,
    /// Theo id trường tùy chỉnh.
    pub fields: BTreeMap<String, FieldRule>,
}

impl Filter {
    pub fn count(&self) -> usize {
        !self.text.trim().is_empty() as usize + self.labels.len() + self.members.len() + self.due.is_some() as usize + self.hide_done as usize + self.fields.values().filter(|r| r.active()).count()
    }
    /// Trong một nhóm điều kiện thì chỉ cần khớp một; giữa các nhóm phải khớp tất cả.
    pub fn matches(&self, c: &Card, b: &Board) -> bool {
        let q = fold(self.text.trim());
        let text = q.is_empty()
            || fold(&c.title).contains(&q)
            || c.number.to_string() == q.trim_start_matches('#')
            || b.labels.iter().any(|l| c.labels.contains(&l.id) && fold(&l.name).contains(&q));
        let label = self.labels.is_empty() || self.labels.iter().any(|l| c.labels.contains(l));
        let member = self.members.is_empty() || self.members.iter().any(|m| if m.is_empty() { c.members.is_empty() } else { c.members.contains(m) });
        let due = match (self.due, &c.due) {
            (None, _) => true,
            (Some(DueFilter::None), d) => d.is_none(),
            (Some(DueFilter::Overdue), Some(d)) => time::due_state(d, c.done) == Due::Overdue,
            (Some(DueFilter::Soon), Some(d)) => time::due_state(d, c.done) == Due::Soon,
            _ => false,
        };
        let fields = self.fields.iter().filter(|(_, r)| r.active()).all(|(id, r)| {
            // Trường đã bị xóa thì bỏ qua điều kiện của nó.
            let Some(f) = b.fields.iter().find(|f| f.id == *id) else { return true };
            r.hit(f.kind, c.fields.iter().find(|v| v.field_id == *id).map_or("", |v| &v.value))
        });
        text && label && member && due && fields && !(self.hide_done && c.done)
    }
}

fn flip(v: &mut Vec<String>, id: &str) {
    match v.iter().position(|x| x == id) {
        Some(i) => {
            v.remove(i);
        }
        None => v.push(id.to_owned()),
    }
}

#[component]
pub fn FilterPanel() -> Element {
    let ctx = use_board();
    let mut filter = ctx.filter;
    let b = ctx.get();
    let f = filter.read().clone();
    rsx! {
        input { class: "input", r#type: "text", placeholder: "Tên thẻ, số thẻ, nhãn", aria_label: "Từ khóa", value: "{f.text}", oninput: move |e| filter.write().text = e.value() }
        fieldset { class: "checks",
            legend { "Thành viên" }
            label { class: "check",
                input { r#type: "checkbox", checked: f.members.iter().any(String::is_empty), onchange: move |_| flip(&mut filter.write().members, "") }
                "Chưa giao ai"
            }
            for m in b.members.iter().map(|m| m.user.clone()) {
                label { key: "{m.id}", class: "check",
                    input { r#type: "checkbox", checked: f.members.contains(&m.id), onchange: { let id = m.id.clone(); move |_| flip(&mut filter.write().members, &id) } }
                    Avatar { user: m.clone() }
                    span { class: "truncate", "{m.name}" }
                }
            }
        }
        fieldset { class: "checks",
            legend { "Hạn chót" }
            for (v , name) in [(DueFilter::Overdue, "Đã quá hạn"), (DueFilter::Soon, "Trong 24 giờ tới"), (DueFilter::None, "Không có hạn")] {
                label { key: "{name}", class: "check",
                    input { r#type: "checkbox", checked: f.due == Some(v), onchange: move |_| { let d = if filter.peek().due == Some(v) { None } else { Some(v) }; filter.write().due = d; } }
                    "{name}"
                }
            }
            label { class: "check",
                input { r#type: "checkbox", checked: f.hide_done, onchange: move |e| filter.write().hide_done = e.checked() }
                "Ẩn thẻ đã xong"
            }
        }
        if !b.labels.is_empty() {
            fieldset { class: "checks",
                legend { "Nhãn" }
                for l in b.labels.iter().cloned() {
                    label { key: "{l.id}", class: "check",
                        input { r#type: "checkbox", checked: f.labels.contains(&l.id), onchange: { let id = l.id.clone(); move |_| flip(&mut filter.write().labels, &id) } }
                        LabelChip { label: l.clone() }
                    }
                }
            }
        }
        for f in b.fields.iter().cloned() {
            FieldFilter { key: "{f.id}", field: f }
        }
    }
}

/// Phần lọc của một trường tùy chỉnh, tùy theo kiểu dữ liệu.
#[component]
fn FieldFilter(field: Field) -> Element {
    let mut filter = use_board().filter;
    let id = use_signal(|| field.id.clone());
    let rule = filter.read().fields.get(&field.id).cloned();
    let picks = match &rule {
        Some(FieldRule::Picks(p)) => p.clone(),
        _ => vec![],
    };
    let (from, to) = match &rule {
        Some(FieldRule::Range(a, b)) => (a.clone(), b.clone()),
        _ => Default::default(),
    };
    let word = match &rule {
        Some(FieldRule::Contains(t)) => t.clone(),
        _ => String::new(),
    };
    let choices: Vec<(String, String)> = match field.kind {
        FieldKind::Select => field.options.iter().map(|o| (o.clone(), o.clone())).chain([(String::new(), "Chưa chọn".into())]).collect(),
        FieldKind::Checkbox => vec![("true".into(), "Có".into()), (String::new(), "Không".into())],
        _ => vec![],
    };
    let mut set = move |r: FieldRule| {
        filter.write().fields.insert(id(), r);
    };
    rsx! {
        fieldset { class: "checks",
            legend { "{field.name}" }
            if !choices.is_empty() {
                for (v , name) in choices {
                    label { key: "{v}", class: "check",
                        input { r#type: "checkbox", checked: picks.contains(&v),
                            onchange: { let picks = picks.clone(); move |_| {
                                let mut p = picks.clone();
                                flip(&mut p, &v);
                                set(FieldRule::Picks(p));
                            } },
                        }
                        span { class: "truncate", "{name}" }
                    }
                }
            } else if field.kind == FieldKind::Text {
                input { class: "input", placeholder: "Chứa nội dung", aria_label: "{field.name} chứa", value: "{word}", oninput: move |e| set(FieldRule::Contains(e.value())) }
            } else {
                div { class: "filter-range",
                    match field.kind {
                        FieldKind::Date | FieldKind::Month => {
                            let (to, from) = (to.clone(), from.clone());
                            let (a, z) = (from.clone(), to.clone());
                            let (la, lz) = (format!("{} từ", field.name), format!("{} đến", field.name));
                            let left = move |v: String| set(FieldRule::Range(v, to.clone()));
                            let right = move |v: String| set(FieldRule::Range(from.clone(), v));
                            if field.kind == FieldKind::Date {
                                rsx! {
                                    DateInput { value: a, label: la, placeholder: "Từ", onchange: left }
                                    span { class: "muted", "đến" }
                                    DateInput { value: z, label: lz, placeholder: "Đến", onchange: right }
                                }
                            } else {
                                rsx! {
                                    MonthInput { value: a, label: la, placeholder: "Từ", onchange: left }
                                    span { class: "muted", "đến" }
                                    MonthInput { value: z, label: lz, placeholder: "Đến", onchange: right }
                                }
                            }
                        }
                        _ => rsx! {
                            input { class: "input", r#type: "text", inputmode: "decimal", placeholder: "Từ", aria_label: "{field.name} từ", value: "{from}",
                                oninput: { let to = to.clone(); move |e: FormEvent| set(FieldRule::Range(e.value(), to.clone())) } }
                            span { class: "muted", "đến" }
                            input { class: "input", r#type: "text", inputmode: "decimal", placeholder: "Đến", aria_label: "{field.name} đến", value: "{to}",
                                oninput: { let from = from.clone(); move |e: FormEvent| set(FieldRule::Range(from.clone(), e.value())) } }
                        },
                    }
                }
            }
        }
    }
}
