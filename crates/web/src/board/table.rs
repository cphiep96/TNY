//! Chế độ xem danh sách: mọi thẻ trong một bảng dữ liệu, sắp xếp, gom nhóm và sửa nhanh tại chỗ.
//! Các mảnh dùng chung với lịch, dòng thời gian và thống kê cũng nằm ở đây.

mod bulk;

use super::{BoardCtx, Filter, calendar::use_narrow, labels_of, members_of, report::{due_text, slug}, use_board};
use crate::{
    components::button::{Button, ButtonSize, ButtonVariant},
    dates::DateTimeInput,
    grid::{Column, ColumnPicker, Grid, GridBar, HeadCell, Kind, NoRows, Val, index, use_layout},
    time::{self, Due},
    ui::{Avatars, DueBadge, Empty, LabelChip, MenuItem, Pop, PopCtl},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use std::{cmp::Ordering, collections::BTreeSet, rc::Rc};
use tny_shared::*;

// ---------- Dùng chung giữa các chế độ xem ----------

/// Đổi ngày bắt đầu và/hoặc hạn chót. `None` là giữ nguyên, `Some(None)` là bỏ ngày.
pub(super) fn set_dates(ctx: BoardCtx, id: &str, start: Option<Option<String>>, due: Option<Option<String>>) {
    if start.is_none() && due.is_none() {
        return;
    }
    ctx.optimistic(|b| {
        if let Some(c) = b.cards.iter_mut().find(|c| c.id == id) {
            if let Some(s) = &start {
                c.start = s.clone();
            }
            if let Some(d) = &due {
                c.due = d.clone();
            }
        }
    });
    ctx.run(Cmd::UpdateCard { id: id.to_owned(), patch: CardPatch { start, due, ..Default::default() } });
}

pub(super) fn default_time() -> chrono::NaiveTime {
    chrono::NaiveTime::from_hms_opt(17, 0, 0).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Group {
    None,
    List,
    Member,
    Due,
}

/// Chia thẻ thành các nhóm có thứ tự: (mã nhóm, tên, thẻ). Thẻ nhiều người xuất hiện ở nhóm của từng người.
pub(super) fn group_cards(b: &Board, cards: Vec<Card>, by: Group) -> Vec<(String, String, Vec<Card>)> {
    let pick = |f: &dyn Fn(&Card) -> bool| cards.iter().filter(|c| f(c)).cloned().collect::<Vec<_>>();
    let mut out: Vec<(String, String, Vec<Card>)> = match by {
        Group::None => return vec![(String::new(), String::new(), cards)],
        Group::List => b.open_lists().into_iter().map(|l| (l.id.clone(), l.name.clone(), pick(&|c| c.list_id == l.id))).collect(),
        Group::Member => {
            let mut v: Vec<_> = b.members.iter().map(|m| (m.user.id.clone(), m.user.name.clone(), pick(&|c| c.members.contains(&m.user.id)))).collect();
            // Người đã rời bảng nhưng còn tên trên thẻ vẫn tính là "chưa giao cho ai trong bảng".
            v.push(("none".into(), "Chưa giao ai".into(), pick(&|c| !c.members.iter().any(|m| b.user(m).is_some()))));
            v
        }
        Group::Due => {
            let today = time::today();
            let slot = |c: &Card| match c.due.as_deref() {
                _ if c.done => 5,
                None => 4,
                Some(d) if time::due_state(d, false) == Due::Overdue => 0,
                Some(d) => match time::parse(d).map_or(99, |d| (d.date() - today).num_days()) {
                    ..=0 => 1,
                    1..=7 => 2,
                    _ => 3,
                },
            };
            ["Đã quá hạn", "Hôm nay", "Trong 7 ngày tới", "Muộn hơn", "Không có hạn", "Đã xong"]
                .iter()
                .enumerate()
                .map(|(i, name)| (i.to_string(), (*name).to_owned(), pick(&|c| slot(c) == i)))
                .collect()
        }
    };
    out.retain(|g| !g.2.is_empty());
    out
}

/// Không có thẻ nào để hiện: do bộ lọc, hoặc do bảng còn trống.
#[component]
pub(super) fn NoCards() -> Element {
    let mut ctx = use_board();
    let filtering = ctx.filter.read().count() > 0;
    rsx! {
        if filtering {
            Empty { title: "Không có thẻ nào khớp bộ lọc", hint: "Bớt điều kiện hoặc bỏ lọc để xem lại toàn bộ thẻ.",
                button { r#type: "button", class: "btn-line", onclick: move |_| ctx.filter.set(Filter::default()), "Bỏ lọc" }
            }
        } else {
            Empty { title: "Bảng chưa có thẻ nào", hint: "Thêm thẻ ở chế độ xem Bảng, thẻ sẽ xuất hiện tại đây." }
        }
    }
}

/// Hạn chót của một thẻ; người có quyền sửa thì bấm vào để đổi.
#[component]
pub(super) fn DueCell(id: String, start: Option<String>, due: Option<String>, done: bool, can_edit: bool) -> Element {
    if !can_edit {
        return rsx! {
            if let Some(d) = due {
                DueBadge { due: d, done }
            }
        };
    }
    let label = due.as_ref().map_or("Đặt hạn chót".to_owned(), |d| format!("Hạn chót {}, bấm để đổi", time::short(d)));
    rsx! {
        Pop { class: "vw-due", title: "Hạn chót", label,
            trigger: rsx! {
                if let Some(d) = &due {
                    DueBadge { due: d.clone(), done }
                } else {
                    span { class: "vw-due-none", "Đặt hạn" }
                }
            },
            DueForm { id, start, due }
        }
    }
}

#[component]
fn DueForm(id: String, start: Option<String>, due: Option<String>) -> Element {
    let ctx = use_board();
    let pop = use_context::<PopCtl>();
    let pop2 = pop.clone();
    let mut value = use_signal(|| {
        due.clone().unwrap_or_else(|| {
            let d = time::fmt(time::today().and_time(default_time()));
            start.clone().filter(|s| *s > d).unwrap_or(d)
        })
    });
    let id2 = id.clone();
    let field = format!("due-{id}");
    rsx! {
        form { class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                let v = value.peek().clone();
                if time::parse(&v).is_some() {
                    set_dates(ctx, &id, None, Some(Some(v)));
                    pop.close();
                }
            },
            div { class: "field",
                label { r#for: "{field}", "Ngày và giờ" }
                DateTimeInput { id: field.clone(), value: value(), min: start.clone().unwrap_or_default(), clear: false, onchange: move |v| value.set(v) }
                if let Some(s) = &start {
                    span { class: "hint", "Bắt đầu {time::short(s)}" }
                }
            }
            div { class: "row",
                Button { r#type: "submit", size: ButtonSize::Sm, "Lưu hạn" }
                if due.is_some() {
                    Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Outline,
                        onclick: move |_| {
                            set_dates(ctx, &id2, None, Some(None));
                            pop2.close();
                        },
                        "Bỏ hạn"
                    }
                }
            }
        }
    }
}

/// Danh sách thẻ gọn: số, tên, danh sách, hạn, người làm. `edit` cho phép đổi hạn tại chỗ.
#[component]
pub(super) fn CardRows(cards: Vec<Card>, #[props(default)] edit: bool) -> Element {
    let ctx = use_board();
    let pop = try_use_context::<PopCtl>();
    let b = ctx.get();
    let edit = edit && b.can_edit();
    rsx! {
        ul { class: "vw-rows",
            for c in cards {
                li { key: "{c.id}", "data-done": c.done,
                    button { r#type: "button", class: "vw-open",
                        onclick: {
                            let (id, pop) = (c.id.clone(), pop.clone());
                            move |_| {
                                if let Some(p) = &pop {
                                    p.close();
                                }
                                ctx.open_card(&id);
                            }
                        },
                        span { class: "num muted", "#{c.number}" }
                        span { class: "vw-open-title", "{c.title}" }
                    }
                    span { class: "vw-rows-meta",
                        span { class: "muted truncate",
                            if c.archived { "Đã lưu trữ" } else { {b.list(&c.list_id).map(|l| l.name.clone()).unwrap_or_default()} }
                        }
                        DueCell { id: c.id.clone(), start: c.start.clone(), due: c.due.clone(), done: c.done, can_edit: edit && !c.archived }
                        Avatars { users: members_of(&b, &c), max: 3 }
                    }
                }
            }
        }
    }
}

// ---------- Bảng ----------

/// Mã cột của một trường tùy chỉnh trong lưới.
pub(super) fn field_col(id: &str) -> String {
    format!("field:{id}")
}

/// Cột lưới cho một trường tùy chỉnh. `cards` là các thẻ có mặt trong bảng, để liệt kê các kỳ đang dùng.
pub(super) fn field_column(f: &Field, cards: &[Card]) -> Column {
    let kind = match f.kind {
        FieldKind::Text => Kind::Text,
        FieldKind::Number => Kind::Number,
        FieldKind::Date => Kind::Date,
        FieldKind::Checkbox => Kind::Choice(vec!["Có".into()]),
        FieldKind::Select => Kind::Choice(f.options.clone()),
        FieldKind::Month => {
            let mut v: Vec<&str> = cards.iter().flat_map(|c| &c.fields).filter(|v| v.field_id == f.id).map(|v| v.value.as_str()).collect();
            v.sort_unstable();
            v.dedup();
            Kind::Choice(v.into_iter().map(|v| f.show(v)).collect())
        }
    };
    let col = Column::new(field_col(&f.id), f.name.clone(), kind);
    if f.kind == FieldKind::Checkbox { col.no_quick() } else { col }
}

pub(super) fn field_val(b: &Board, col: &str, c: &Card) -> Val {
    let Some(f) = b.fields.iter().find(|f| field_col(&f.id) == col) else { return Val::Empty };
    let Some(v) = c.fields.iter().find(|v| v.field_id == f.id).map(|v| v.value.as_str()) else { return Val::Empty };
    match f.kind {
        FieldKind::Number => v.parse().map_or(Val::Empty, Val::Num),
        FieldKind::Date => Val::date(Some(v)),
        _ => Val::text(f.show(v)),
    }
}

pub(super) fn label_name(l: &Label) -> String {
    if l.name.is_empty() { crate::ui::color_name(&l.color).to_owned() } else { l.name.clone() }
}
/// Lựa chọn cho cột nhãn, theo thứ tự trên bảng.
pub(super) fn label_kind(b: &Board) -> Kind {
    let mut v: Vec<String> = vec![];
    for name in b.labels.iter().map(label_name) {
        if !v.contains(&name) {
            v.push(name);
        }
    }
    Kind::Choice(v)
}
/// Lựa chọn cho cột người, xếp theo tên.
pub(super) fn member_kind(b: &Board) -> Kind {
    let mut v: Vec<String> = b.members.iter().map(|m| m.user.name.clone()).collect();
    v.sort_by_cached_key(|n| (fold(n), n.clone()));
    v.dedup();
    Kind::Choice(v)
}
pub(super) fn label_val(b: &Board, c: &Card) -> Val {
    Val::many(labels_of(b, c).iter().map(label_name).collect())
}
pub(super) fn member_val(b: &Board, c: &Card) -> Val {
    Val::many(members_of(b, c).into_iter().map(|u| u.name).collect())
}

fn columns(b: &Board, cards: &[Card]) -> Vec<Column> {
    let choice = |v: Vec<&str>| Kind::Choice(v.into_iter().map(str::to_owned).collect());
    let mut cols = vec![
        Column::new("number", "Số", Kind::Number).class("tb-num").width(68).lock(),
        Column::new("title", "Tên thẻ", Kind::Text).class("tb-title").width(320).lock(),
        Column::new("done", "Xong", choice(vec!["Chưa xong", "Đã xong"])).no_quick().width(80),
        Column::new("list", "Danh sách", choice(b.open_lists().iter().map(|l| l.name.as_str()).collect())).width(150),
        Column::new("labels", "Nhãn", label_kind(b)).width(180),
        Column::new("members", "Thành viên", member_kind(b)).width(130),
        Column::new("start", "Bắt đầu", Kind::Date).width(120),
        Column::new("due", "Hạn chót", Kind::Date).width(140),
        Column::new("checks", "Việc con (%)", Kind::Number).no_quick().width(130),
    ];
    cols.extend(b.fields.iter().map(|f| field_column(f, cards).class(if f.kind == FieldKind::Number { "tb-right" } else { "" })));
    cols
}

fn cell(b: &Board, c: &Card, col: &str) -> Val {
    match col {
        "number" => Val::Num(c.number as f64),
        "done" => Val::text(if c.done { "Đã xong" } else { "Chưa xong" }),
        "title" => Val::text(c.title.clone()),
        "list" => Val::text(b.list(&c.list_id).map(|l| l.name.clone()).unwrap_or_default()),
        "labels" => label_val(b, c),
        "members" => member_val(b, c),
        "start" => Val::date(c.start.as_deref()),
        "due" => Val::date(c.due.as_deref()),
        "checks" if c.checks_total > 0 => Val::Num((c.checks_done * 100 / c.checks_total) as f64),
        "checks" => Val::Empty,
        _ => field_val(b, col, c),
    }
}

fn field_value(f: &Field, c: &Card) -> String {
    c.fields.iter().find(|v| v.field_id == f.id).map(|v| f.show(&v.value)).unwrap_or_default()
}

/// Nội dung ô dạng chữ, dùng khi xuất tệp. Ngày viết đầy đủ, không dùng "hôm nay", "mai".
fn cell_text(b: &Board, c: &Card, col: &str) -> String {
    let names = |v: Val| if let Val::Many(v) = v { v.join(", ") } else { String::new() };
    match col {
        "number" => c.number.to_string(),
        "title" => c.title.clone(),
        "done" => if c.done { "Đã xong" } else { "Chưa xong" }.to_owned(),
        "list" => b.list(&c.list_id).map(|l| l.name.clone()).unwrap_or_default(),
        "labels" => names(label_val(b, c)),
        "members" => names(member_val(b, c)),
        "start" => c.start.as_deref().map(due_text).unwrap_or_default(),
        "due" => c.due.as_deref().map(due_text).unwrap_or_default(),
        "checks" if c.checks_total > 0 => format!("{}/{}", c.checks_done, c.checks_total),
        "checks" => String::new(),
        _ => b.fields.iter().find(|f| field_col(&f.id) == col).map(|f| field_value(f, c)).unwrap_or_default(),
    }
}

/// Tệp Excel và PDF: đúng các cột, dòng, nhóm và thứ tự đang hiện.
fn export_doc(b: &Board, by: Group, cols: &[(Column, u32)], groups: &[(String, String, Vec<Card>)], notes: Vec<String>) -> ExportDoc {
    let late = |c: &Card| c.due.as_deref().is_some_and(|d| time::due_state(d, c.done) == Due::Overdue);
    ExportDoc {
        file_name: format!("danh-sach-{}-{}", slug(&b.name), time::today()),
        title: format!("{}: danh sách thẻ", b.name),
        notes,
        group_by: match by {
            Group::None => "",
            Group::List => "Danh sách",
            Group::Member => "Thành viên",
            Group::Due => "Hạn chót",
        }
        .to_owned(),
        columns: cols
            .iter()
            .map(|(c, px)| ExportColumn {
                name: if c.id == "checks" { "Việc con".to_owned() } else { c.name.clone() },
                kind: match c.kind {
                    Kind::Date => ExportKind::Date,
                    Kind::Number if c.id != "checks" => ExportKind::Number,
                    _ => ExportKind::Text,
                },
                width: (px / 9).clamp(6, 60) as u16,
            })
            .collect(),
        groups: groups
            .iter()
            .filter(|g| !g.2.is_empty())
            .map(|(_, name, cards)| ExportGroup {
                name: if by == Group::None { b.name.clone() } else { name.clone() },
                note: format!("{} thẻ", cards.len()),
                rows: cards.iter().map(|c| ExportRow { cells: cols.iter().map(|(col, _)| cell_text(b, c, &col.id)).collect(), late: late(c) }).collect(),
            })
            .collect(),
    }
}

/// Bề rộng cột chọn dòng (px), khớp với `.tb-pick` trong views.css.
const PICK: u32 = 40;

#[component]
pub fn TableView() -> Element {
    let ctx = use_board();
    let grid = use_signal(Grid::default);
    let layout = use_layout(format!("cols:{}", ctx.get().id));
    let narrow = use_narrow();
    let mut group = use_signal(|| Group::None);
    let mut closed = use_signal(Vec::<String>::new);
    let bulk = bulk::use_bulk();
    let mut picked = bulk.picked;
    // Dòng bấm chọn gần nhất, làm mốc cho Shift+bấm.
    let mut anchor = use_signal(|| None::<String>);
    let mut exporting = use_signal(|| "");
    // Đọc và bỏ dấu mọi ô một lần khi dữ liệu đổi; gõ vào ô lọc nhanh chỉ so chữ.
    let data = use_memo(move || {
        let b = ctx.get();
        let mut cards = ctx.visible_cards();
        // Thứ tự gốc là thứ tự trên bảng: theo danh sách, rồi theo vị trí thẻ.
        let place = |c: &Card| (b.list(&c.list_id).map_or(0.0, |l| l.pos), c.pos);
        cards.sort_by(|x, y| place(x).partial_cmp(&place(y)).unwrap_or(Ordering::Equal));
        let cols = columns(&b, &cards);
        let rows = index(&cols, cards, |c, col| cell(&b, c, col));
        (cols, rows)
    });
    let b = ctx.get();
    let can_edit = b.can_edit();

    let (all_cols, cards, total) = {
        let (d, l) = (data.read(), layout.read());
        // Ô lọc nhanh chỉ tìm trong cột đang hiện, để không có dòng khớp mà không thấy vì sao.
        let search: Vec<Column> = d.0.iter().cloned().map(|c| if l.shows(&c) { c } else { c.no_quick() }).collect();
        (d.0.clone(), grid.read().select(&search, &d.1), d.1.len())
    };
    let cols: Vec<(Column, u32)> = {
        let l = layout.read();
        l.visible(&all_cols).into_iter().map(|c| { let px = l.width(&c); (if narrow() && c.id == "title" { px.min(170) } else { px }, c) }).map(|(px, c)| (c, px)).collect()
    };
    let shown = cards.len();
    // Chỉ thao tác trên thẻ vừa được chọn vừa đang hiện, không bao giờ trên thẻ bị bộ lọc giấu đi.
    let chosen: Vec<Card> = if can_edit { cards.iter().filter(|c| picked.read().contains(&c.id)).cloned().collect() } else { vec![] };
    let every: Vec<String> = cards.iter().map(|c| c.id.clone()).collect();
    let mut groups = group_cards(&b, cards, group());
    // Thẻ của An và Bình khi lọc "Thành viên: An" chỉ hiện ở nhóm An.
    if group() == Group::Member {
        groups.retain(|g| grid.read().allows("members", &if g.0 == "none" { Val::Empty } else { Val::text(g.1.clone()) }));
    }
    let lists: Rc<Vec<(String, String)>> = Rc::new(b.open_lists().iter().map(|l| (l.id.clone(), l.name.clone())).collect());
    let ids: Rc<Vec<String>> = Rc::new(cols.iter().map(|c| c.0.id.clone()).collect());
    let lead = if can_edit { PICK } else { 0 };
    let sum = lead + cols.iter().map(|c| c.1).sum::<u32>();
    let number = cols.first().map_or(0, |c| c.1);
    let span = cols.len() + 1 + can_edit as usize;

    let onpick = {
        // Thứ tự các dòng đang thấy, bỏ nhóm đang thu gọn.
        let order: Vec<String> = groups.iter().filter(|g| !closed.read().contains(&g.0)).flat_map(|g| g.2.iter().map(|c| c.id.clone())).collect();
        use_callback(move |(id, shift): (String, bool)| {
            let on = !picked.peek().contains(&id);
            let at = |id: &String| order.iter().position(|x| x == id);
            let range = match (shift, anchor.peek().as_ref().and_then(at), at(&id)) {
                (true, Some(a), Some(z)) => order[a.min(z)..=a.max(z)].to_vec(),
                _ => vec![id.clone()],
            };
            let mut p = picked.write();
            for x in range {
                if on {
                    p.insert(x);
                } else {
                    p.remove(&x);
                }
            }
            drop(p);
            anchor.set(Some(id));
        })
    };
    let export = {
        let conditions = grid.read().describe(&all_cols);
        let (b, cols, groups) = (b.clone(), cols.clone(), groups.clone());
        use_callback(move |format: &'static str| {
            let done = every_done(&groups);
            let mut notes = vec![format!("{shown} thẻ, đã xong {done}. Xuất ngày {}.", time::today().format("%d/%m/%Y"))];
            if ctx.filter.peek().count() > 0 {
                notes.push("Đang lọc: chỉ gồm các thẻ khớp bộ lọc trên bảng.".into());
            }
            if !conditions.is_empty() {
                notes.push(format!("Điều kiện lọc của danh sách: {}.", conditions.join("; ")));
            }
            if groups.iter().map(|g| g.2.len()).sum::<usize>() > shown {
                notes.push("Thẻ giao cho nhiều người hiện ở từng người nhưng chỉ tính một lần trong tổng.".into());
            }
            let doc = export_doc(&b, *group.peek(), &cols, &groups, notes);
            exporting.set(format);
            // Menu chứa nút này đóng ngay sau khi bấm nên phải chạy ở phạm vi gốc.
            dioxus::core::spawn_forever(async move {
                if let Err(e) = crate::api::export(&doc, format).await {
                    ctx.store.error(e);
                }
                if let Ok(mut w) = exporting.try_write() {
                    *w = "";
                }
            });
        })
    };
    let mark = if chosen.is_empty() { "false" } else if chosen.len() == shown { "true" } else { "mixed" };

    rsx! {
        section { class: "vw", aria_label: "Danh sách thẻ",
            div { class: "vw-bar",
                GridBar { grid, cols: all_cols.clone(), shown, total,
                    label { class: "row",
                        span { class: "muted", "Nhóm theo" }
                        select { class: "select vw-select",
                            onchange: move |e| {
                                closed.set(vec![]);
                                group.set(match e.value().as_str() {
                                    "list" => Group::List,
                                    "member" => Group::Member,
                                    "due" => Group::Due,
                                    _ => Group::None,
                                });
                            },
                            for (v , g , name) in [("none", Group::None, "Không nhóm"), ("list", Group::List, "Danh sách"), ("member", Group::Member, "Thành viên"), ("due", Group::Due, "Hạn chót")] {
                                option { key: "{v}", value: v, selected: group() == g, "{name}" }
                            }
                        }
                    }
                    ColumnPicker { layout, cols: all_cols }
                    Pop { class: "btn-line", width: "sm", title: "Xuất danh sách", disabled: shown == 0 || !exporting.read().is_empty(),
                        trigger: rsx! {
                            if exporting.read().is_empty() { lucide::Download { size: "16px" } "Xuất" } else { span { class: "spin", lucide::LoaderCircle { size: "16px" } } "Đang xuất" }
                        },
                        p { class: "muted", "Gồm đúng {shown} dòng và các cột đang hiện." }
                        div {
                            MenuItem { onclick: move |_| export.call("xlsx"), lucide::FileSpreadsheet { size: "16px" } "Excel (.xlsx)" }
                            MenuItem { onclick: move |_| export.call("pdf"), lucide::FileText { size: "16px" } "PDF" }
                        }
                    }
                }
            }
            if total == 0 {
                NoCards {}
            } else {
                div { class: "vw-scroll", "data-bulk": !chosen.is_empty(),
                    table { class: "table tb", style: "width: max(100%, {sum}px); --pin-num: {lead}px; --pin-title: {lead + number}px",
                        colgroup {
                            if can_edit {
                                col { style: "width: {PICK}px" }
                            }
                            for (c , px) in cols.iter() {
                                col { key: "{c.id}", style: "width: {px}px" }
                            }
                            // Cột cuối hứng phần rộng còn thừa để các cột khác giữ đúng độ rộng đã chọn.
                            col {}
                        }
                        thead {
                            tr {
                                if can_edit {
                                    th { class: "tb-pick", scope: "col",
                                        button { r#type: "button", class: "tb-check", role: "checkbox", aria_checked: mark, disabled: shown == 0 || bulk.busy(),
                                            aria_label: "Chọn cả {shown} thẻ đang hiện", title: if mark == "true" { "Bỏ chọn tất cả" } else { "Chọn cả {shown} thẻ đang hiện" },
                                            onclick: {
                                                let every = every.clone();
                                                move |_| {
                                                    let mut p = picked.write();
                                                    if mark == "true" {
                                                        every.iter().for_each(|id| { p.remove(id); });
                                                    } else {
                                                        p.extend(every.iter().cloned());
                                                    }
                                                }
                                            },
                                            match mark {
                                                "true" => rsx! { lucide::SquareCheck { size: "18px" } },
                                                "mixed" => rsx! { lucide::SquareMinus { size: "18px" } },
                                                _ => rsx! { lucide::Square { size: "18px" } },
                                            }
                                        }
                                    }
                                }
                                for (c , _) in cols {
                                    HeadCell { key: "{c.id}", grid, col: c, layout }
                                }
                                th { aria_hidden: true }
                            }
                        }
                        for (gid , name , cards) in groups {
                            tbody { key: "{gid}",
                                if group() != Group::None {
                                    tr { class: "tb-group",
                                        th { colspan: span, scope: "rowgroup",
                                            button { r#type: "button", class: "tb-toggle", aria_expanded: !closed.read().contains(&gid),
                                                onclick: {
                                                    let gid = gid.clone();
                                                    move |_| {
                                                        let mut v = closed.write();
                                                        match v.iter().position(|x| *x == gid) {
                                                            Some(i) => { v.remove(i); }
                                                            None => v.push(gid.clone()),
                                                        }
                                                    }
                                                },
                                                lucide::ChevronDown { size: "16px" }
                                                "{name}"
                                                span { class: "num muted", "{cards.len()}" }
                                            }
                                        }
                                    }
                                }
                                if !closed.read().contains(&gid) {
                                    for c in cards {
                                        Row {
                                            key: "{c.id}",
                                            labels: labels_of(&b, &c),
                                            members: members_of(&b, &c),
                                            fields: b.fields.iter().map(|f| (field_col(&f.id), field_value(f, &c), f.kind == FieldKind::Number)).collect::<Vec<_>>(),
                                            lists: lists.clone(),
                                            cols: ids.clone(),
                                            picked: picked.read().contains(&c.id),
                                            onpick,
                                            can_edit,
                                            card: c,
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if shown == 0 {
                        NoRows { grid }
                    }
                }
            }
            bulk::BulkBar { bulk, cards: chosen }
        }
    }
}

/// Số thẻ đã xong, mỗi thẻ tính một lần dù nằm trong nhiều nhóm.
fn every_done(groups: &[(String, String, Vec<Card>)]) -> usize {
    groups.iter().flat_map(|g| &g.2).filter(|c| c.done).map(|c| c.id.as_str()).collect::<BTreeSet<_>>().len()
}

/// Một dòng. Chỉ nhận dữ liệu của chính thẻ (không đọc cả bảng) nên sửa một thẻ không vẽ lại các dòng khác.
#[component]
fn Row(
    card: Card,
    labels: Vec<Label>,
    members: Vec<User>,
    /// (mã cột, giá trị, căn phải)
    fields: Vec<(String, String, bool)>,
    lists: Rc<Vec<(String, String)>>,
    /// Mã các cột đang hiện, theo thứ tự.
    cols: Rc<Vec<String>>,
    picked: bool,
    onpick: Callback<(String, bool)>,
    can_edit: bool,
) -> Element {
    let ctx = use_board();
    let card_id = card.id.clone();
    let id = use_memo(use_reactive!(|card_id| card_id));
    let done = card.done;
    rsx! {
        tr { "data-done": done, "data-picked": picked,
            if can_edit {
                td { class: "tb-pick",
                    label {
                        input { r#type: "checkbox", checked: picked, aria_label: "Chọn {card.title}", onclick: move |e| onpick.call((id.peek().clone(), e.modifiers().shift())) }
                    }
                }
            }
            for col in cols.iter() {
                match col.as_str() {
                    "number" => rsx! { td { key: "{col}", class: "tb-num num muted", "{card.number}" } },
                    "title" => rsx! {
                        td { key: "{col}", class: "tb-title",
                            button { r#type: "button", class: "tb-open", title: "{card.title}", onclick: move |_| ctx.open_card(&id.peek()), "{card.title}" }
                        }
                    },
                    "done" => rsx! {
                        td { key: "{col}",
                            button { r#type: "button", class: "tick", role: "checkbox", disabled: !can_edit, aria_checked: done, aria_label: "Hoàn thành {card.title}",
                                title: if done { "Bỏ đánh dấu hoàn thành" } else { "Đánh dấu hoàn thành" },
                                onclick: move |_| {
                                    let id = id.peek().clone();
                                    ctx.optimistic(|b| if let Some(c) = b.cards.iter_mut().find(|c| c.id == id) { c.done = !done });
                                    ctx.run(Cmd::UpdateCard { id, patch: CardPatch { done: Some(!done), ..Default::default() } });
                                },
                                if done { lucide::CircleCheck { size: "18px" } } else { lucide::Circle { size: "18px" } }
                            }
                        }
                    },
                    "list" => rsx! {
                        td { key: "{col}",
                            if can_edit {
                                select { class: "tb-list", aria_label: "Danh sách của {card.title}",
                                    onchange: move |e| {
                                        let (id, to) = (id.peek().clone(), e.value());
                                        ctx.optimistic(|b| {
                                            let end = b.cards_in(&to).last().map_or(0.0, |c| c.pos) + 1024.0;
                                            if let Some(c) = b.cards.iter_mut().find(|c| c.id == id) {
                                                c.list_id = to.clone();
                                                c.pos = end;
                                            }
                                        });
                                        ctx.run(Cmd::MoveCard { id, list_id: to, index: None });
                                    },
                                    for (lid , name) in lists.iter() {
                                        option { key: "{lid}", value: "{lid}", selected: *lid == card.list_id, "{name}" }
                                    }
                                }
                            } else {
                                {lists.iter().find(|l| l.0 == card.list_id).map(|l| l.1.clone()).unwrap_or_default()}
                            }
                        }
                    },
                    "labels" => rsx! {
                        td { key: "{col}",
                            div { class: "tb-labels", title: labels.iter().map(label_name).collect::<Vec<_>>().join(", "),
                                for l in labels.iter().cloned() {
                                    LabelChip { key: "{l.id}", label: l }
                                }
                            }
                        }
                    },
                    "members" => rsx! {
                        td { key: "{col}",
                            if !members.is_empty() {
                                Avatars { users: members.clone() }
                            }
                        }
                    },
                    "start" => rsx! {
                        td { key: "{col}", class: "num",
                            if let Some(s) = &card.start { {time::short(s)} }
                        }
                    },
                    "due" => rsx! {
                        td { key: "{col}", class: "tb-due", DueCell { id: card.id.clone(), start: card.start.clone(), due: card.due.clone(), done, can_edit } }
                    },
                    "checks" => rsx! {
                        td { key: "{col}", class: "num",
                            if card.checks_total > 0 {
                                span { class: "tb-checks", title: "Đã xong {card.checks_done} trên {card.checks_total} việc con",
                                    span { class: "tb-meter", aria_hidden: true, span { style: "width: {card.checks_done * 100 / card.checks_total}%" } }
                                    "{card.checks_done}/{card.checks_total}"
                                }
                            }
                        }
                    },
                    _ => {
                        let (value, right) = fields.iter().find(|f| f.0 == *col).map(|f| (f.1.clone(), f.2)).unwrap_or_default();
                        rsx! { td { key: "{col}", class: if right { "num tb-right" }, title: if !value.is_empty() { "{value}" }, "{value}" } }
                    }
                }
            }
            td { aria_hidden: true }
        }
    }
}
