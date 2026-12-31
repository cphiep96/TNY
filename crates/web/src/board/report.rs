//! Báo cáo công việc theo kỳ (tháng): tóm tắt, bảng việc theo người, xuất CSV, in, và chuyển việc dở sang kỳ sau.

use super::{
    BoardCtx, Filter, labels_of, members_of,
    table::{field_column, field_val, label_kind, label_name, label_val, member_kind, member_val},
    use_board,
};
use crate::{
    components::button::{Button, ButtonSize, ButtonVariant},
    dates::MonthInput,
    grid::{Column, Grid, GridBar, HeadButton, HeadCell, Kind, NoRows, Val},
    time::{self, Due},
    ui::{Avatar, Empty, IconButton, LabelChip},
};
use chrono::{Datelike, Months, NaiveDate};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

#[derive(Clone, Copy, PartialEq)]
enum By {
    Person,
    List,
    Label,
}

impl By {
    /// Tên cột nhóm trong tệp CSV.
    fn title(self) -> &'static str {
        match self {
            By::Person => "Người làm",
            By::List => "Danh sách",
            By::Label => "Nhãn",
        }
    }
    /// Mã cột tương ứng trong lưới.
    fn col(self) -> &'static str {
        match self {
            By::Person => "people",
            By::List => "list",
            By::Label => "labels",
        }
    }
}

/// Cột của bảng việc. Cột trùng với cách nhóm được bỏ vì đã nằm ở tiêu đề nhóm.
#[derive(Clone, PartialEq)]
enum Col {
    Number,
    Title,
    People,
    List,
    Labels,
    Due,
    Finished,
    Field(Field),
}

impl Col {
    fn name(&self) -> &str {
        match self {
            Col::Number => "Số",
            Col::Title => "Tên thẻ",
            Col::People => "Người làm",
            Col::List => "Danh sách",
            Col::Labels => "Nhãn",
            Col::Due => "Hạn chót",
            Col::Finished => "Ngày xong",
            Col::Field(f) => &f.name,
        }
    }
    /// Mã cột trong lưới lọc và sắp xếp.
    fn id(&self) -> String {
        match self {
            Col::Number => "number".into(),
            Col::Title => "title".into(),
            Col::People => By::Person.col().into(),
            Col::List => By::List.col().into(),
            Col::Labels => By::Label.col().into(),
            Col::Due => "due".into(),
            Col::Finished => "finished".into(),
            Col::Field(f) => super::table::field_col(&f.id),
        }
    }
    fn class(&self) -> &'static str {
        match self {
            Col::Number => "num muted rp-right",
            Col::Title => "rp-title",
            Col::Due | Col::Finished => "num rp-nowrap",
            Col::Field(f) if f.kind == FieldKind::Number => "num rp-right",
            _ => "",
        }
    }
    /// Nội dung dạng chữ, dùng chung cho bảng trên màn hình và tệp xuất.
    fn text(&self, b: &Board, c: &Card) -> String {
        match self {
            Col::Number => c.number.to_string(),
            Col::Title => c.title.clone(),
            Col::People => members_of(b, c).into_iter().map(|u| u.name).collect::<Vec<_>>().join(", "),
            Col::List => list_name(b, c),
            Col::Labels => labels_of(b, c).iter().map(label_name).collect::<Vec<_>>().join(", "),
            Col::Due => {
                let day = c.due.as_deref().map(due_text).unwrap_or_default();
                if is_late(b, c) { format!("{day} (quá hạn)") } else { day }
            }
            Col::Finished => finished(b, c),
            Col::Field(f) => c.fields.iter().find(|v| v.field_id == f.id).map(|v| f.show(&v.value)).unwrap_or_default(),
        }
    }
}

/// Mọi cột lọc được của báo cáo, kể cả cột đang ẩn vì là cách gom nhóm, và cột tình trạng chỉ dùng để lọc.
fn grid_columns(b: &Board, cards: &[Card], month: Option<&Field>) -> Vec<Column> {
    let mut lists: Vec<&List> = b.lists.iter().filter(|l| cards.iter().any(|c| c.list_id == l.id)).collect();
    lists.sort_by(|x, y| x.archived.cmp(&y.archived).then(x.pos.total_cmp(&y.pos)));
    let column = |c: Col, kind: Kind| Column::new(c.id(), c.name(), kind).class(c.class());
    let mut cols = vec![
        column(Col::Number, Kind::Number),
        column(Col::Title, Kind::Text),
        column(Col::People, member_kind(b)),
        column(Col::List, Kind::Choice(lists.into_iter().map(|l| l.name.clone()).collect())),
        column(Col::Labels, label_kind(b)),
        column(Col::Due, Kind::Date),
        column(Col::Finished, Kind::Date),
    ];
    cols.extend(b.fields.iter().filter(|f| month.is_none_or(|m| m.id != f.id)).map(|f| field_column(f, cards).class(Col::Field(f.clone()).class())));
    cols.push(Column::new(STATE, "Tình trạng", Kind::Choice(["Đã xong", "Chưa xong", "Quá hạn"].map(String::from).to_vec())).no_quick());
    cols
}
const STATE: &str = "state";

fn grid_val(b: &Board, c: &Card, col: &str) -> Val {
    match col {
        "number" => Val::Num(c.number as f64),
        "title" => Val::text(c.title.clone()),
        "people" => member_val(b, c),
        "list" => Val::text(b.list(&c.list_id).map(|l| l.name.clone()).unwrap_or_default()),
        "labels" => label_val(b, c),
        "due" => Val::date(c.due.as_deref()),
        "finished" => Val::date(c.completed_at.filter(|_| c.done).and_then(time::date_of).map(|d| d.to_string()).as_deref()),
        STATE if c.done => Val::text("Đã xong"),
        STATE if is_late(b, c) => Val::Many(vec!["Chưa xong".into(), "Quá hạn".into()]),
        STATE => Val::text("Chưa xong"),
        _ => field_val(b, col, c),
    }
}

struct GroupRows {
    id: String,
    name: String,
    user: Option<User>,
    cards: Vec<Card>,
}

impl GroupRows {
    fn done(&self) -> usize {
        self.cards.iter().filter(|c| c.done).count()
    }
}

// ---------- Kỳ và quy tắc chọn thẻ ----------

fn this_month() -> NaiveDate {
    let t = time::today();
    t.with_day(1).unwrap_or(t)
}
/// Giá trị lưu trong trường kỳ: `2026-12`.
fn key(m: NaiveDate) -> String {
    m.format("%Y-%m").to_string()
}
/// Tên kỳ để đọc: `12/2026`.
fn label(m: NaiveDate) -> String {
    m.format("%m/%Y").to_string()
}

/// Thẻ đã cất đi: bản thân nó hoặc danh sách chứa nó đã lưu trữ.
fn is_stored(b: &Board, c: &Card) -> bool {
    c.archived || b.list(&c.list_id).is_none_or(|l| l.archived)
}
fn is_late(b: &Board, c: &Card) -> bool {
    !is_stored(b, c) && c.due.as_deref().is_some_and(|d| time::due_state(d, c.done) == Due::Overdue)
}

/// Các thẻ thuộc kỳ `m`, kể cả thẻ đã lưu trữ. Không có trường kỳ thì suy ra từ ngày xong, hạn chót và ngày tạo.
fn in_period(b: &Board, f: &Filter, field: Option<&Field>, m: NaiveDate) -> Vec<Card> {
    let key = key(m);
    let ms = |t: i64| time::date_of(t).is_some_and(|d| d.format("%Y-%m").to_string() == key);
    let hit = |c: &Card| match field {
        Some(field) => c.fields.iter().any(|v| v.field_id == field.id && v.value == key),
        None => c.completed_at.is_some_and(ms) || c.due.as_ref().is_some_and(|d| d.starts_with(&key)) || (!c.done && !is_stored(b, c) && ms(c.created_at)),
    };
    let mut out: Vec<Card> = b.cards.iter().filter(|c| hit(c) && f.matches(c, b)).cloned().collect();
    // Việc đã xong trước, theo ngày xong; việc còn dở sau, theo hạn.
    out.sort_by(|x, y| (!x.done, x.completed_at, x.due.is_none(), &x.due, x.number).cmp(&(!y.done, y.completed_at, y.due.is_none(), &y.due, y.number)));
    out
}

/// Chia nhóm, giữ nguyên thứ tự thẻ được đưa vào.
fn group(b: &Board, cards: &[Card], by: By) -> Vec<GroupRows> {
    let pick = |f: &dyn Fn(&Card) -> bool| cards.iter().filter(|c| f(c)).cloned().collect::<Vec<_>>();
    let mut out: Vec<GroupRows> = match by {
        By::Person => b
            .members
            .iter()
            .map(|m| GroupRows { id: m.user.id.clone(), name: m.user.name.clone(), user: Some(m.user.clone()), cards: pick(&|c| c.members.contains(&m.user.id)) })
            .chain([GroupRows { id: "none".into(), name: "Chưa giao ai".into(), user: None, cards: pick(&|c| members_of(b, c).is_empty()) }])
            .collect(),
        By::List => {
            let mut lists: Vec<&List> = b.lists.iter().collect();
            lists.sort_by(|x, y| x.archived.cmp(&y.archived).then(x.pos.total_cmp(&y.pos)));
            lists
                .into_iter()
                .map(|l| GroupRows { id: l.id.clone(), name: if l.archived { format!("{} (đã lưu trữ)", l.name) } else { l.name.clone() }, user: None, cards: pick(&|c| c.list_id == l.id) })
                .collect()
        }
        By::Label => b
            .labels
            .iter()
            .map(|l| GroupRows { id: l.id.clone(), name: label_name(l), user: None, cards: pick(&|c| c.labels.contains(&l.id)) })
            .chain([GroupRows { id: "none".into(), name: "Không có nhãn".into(), user: None, cards: pick(&|c| labels_of(b, c).is_empty()) }])
            .collect(),
    };
    out.retain(|g| !g.cards.is_empty());
    out
}

// ---------- Định dạng ----------

fn list_name(b: &Board, c: &Card) -> String {
    let name = b.list(&c.list_id).map(|l| l.name.clone()).unwrap_or_default();
    if is_stored(b, c) { format!("{name} (đã lưu trữ)") } else { name }
}
/// Ngày đầy đủ: báo cáo được in và gửi đi nên không dùng "hôm nay", "mai".
pub(super) fn due_text(s: &str) -> String {
    let Some(d) = time::parse(s) else { return s.to_owned() };
    d.format(if d.format("%H:%M").to_string() == "17:00" { "%d/%m/%Y" } else { "%d/%m/%Y %H:%M" }).to_string()
}
fn finished(b: &Board, c: &Card) -> String {
    match c.completed_at.filter(|_| c.done).and_then(time::date_of) {
        Some(d) => d.format("%d/%m/%Y").to_string(),
        None if c.done => "Đã xong".into(),
        None if is_stored(b, c) => "Lưu trữ khi chưa xong".into(),
        None => "Chưa xong".into(),
    }
}

/// Tỉ lệ hoàn thành, làm tròn đến phần trăm.
fn rate(cards: &[Card]) -> i64 {
    let done = cards.iter().filter(|c| c.done).count();
    ((done * 100 + cards.len() / 2).checked_div(cards.len()).unwrap_or(0)) as i64
}

fn compare(now: &[Card], before: &[Card], prev: NaiveDate) -> String {
    let prev = label(prev);
    if before.is_empty() {
        return format!("Kỳ {prev} không có thẻ nào để so sánh.");
    }
    let done = before.iter().filter(|c| c.done).count();
    let old = format!("kỳ {prev} (xong {done} trên {} thẻ)", before.len());
    match rate(now) - rate(before) {
        0 => format!("Tỉ lệ này bằng {old}."),
        d if d > 0 => format!("Tỉ lệ này cao hơn {d} điểm phần trăm so với {old}."),
        d => format!("Tỉ lệ này thấp hơn {} điểm phần trăm so với {old}.", -d),
    }
}

// ---------- Xuất Excel và PDF ----------

/// Dữ liệu cho tệp Excel và PDF: đúng những gì đang hiển thị.
fn export_doc(b: &Board, by: By, m: NaiveDate, notes: Vec<String>, cols: &[Col], groups: &[GroupRows]) -> ExportDoc {
    let column = |c: &Col| {
        let (kind, width) = match c {
            Col::Number => (ExportKind::Number, 5),
            Col::Title => (ExportKind::Text, 34),
            Col::People => (ExportKind::Text, 18),
            Col::List | Col::Labels => (ExportKind::Text, 14),
            Col::Due | Col::Finished => (ExportKind::Date, 13),
            Col::Field(f) => match f.kind {
                FieldKind::Number => (ExportKind::Number, 10),
                FieldKind::Date => (ExportKind::Date, 12),
                _ => (ExportKind::Text, 12),
            },
        };
        ExportColumn { name: c.name().to_owned(), kind, width }
    };
    let row = |c: &Card| ExportRow {
        // Quá hạn đã được tô đỏ; để riêng ngày thì Excel sắp xếp và lọc theo ngày được.
        cells: cols.iter().map(|col| if let Col::Due = col { c.due.as_deref().map(due_text).unwrap_or_default() } else { col.text(b, c) }).collect(),
        late: is_late(b, c),
    };
    ExportDoc {
        file_name: file_name(&b.name, m),
        title: format!("{}: kỳ báo cáo {}", b.name, label(m)),
        notes,
        group_by: by.title().to_owned(),
        columns: cols.iter().map(column).collect(),
        groups: groups.iter().map(|g| ExportGroup { name: g.name.clone(), note: format!("xong {}/{}", g.done(), g.cards.len()), rows: g.cards.iter().map(row).collect() }).collect(),
    }
}

/// Tên bảng không dấu để đặt tên tệp: `du-an-website`.
pub(super) fn slug(board: &str) -> String {
    let words: Vec<String> = fold(board).split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect();
    let slug: String = words.join("-").chars().take(60).collect();
    if slug.is_empty() { "bang".to_owned() } else { slug }
}
fn file_name(board: &str, m: NaiveDate) -> String {
    format!("bao-cao-{}-{}", slug(board), key(m))
}

// ---------- Giao diện ----------

#[component]
pub fn ReportView() -> Element {
    let ctx = use_board();
    let mut month = use_signal(this_month);
    let mut by = use_signal(|| By::Person);
    let mut chosen = use_signal(String::new);
    let mut moving = use_signal(|| false);
    let grid = use_signal(Grid::default);
    let b = ctx.get();
    let filter = ctx.filter.read().clone();
    let filtering = filter.count() > 0;

    let fields: Vec<Field> = b.fields.iter().filter(|f| f.kind == FieldKind::Month).cloned().collect();
    let field = fields.iter().find(|f| f.id == *chosen.read()).or(fields.first()).cloned();
    let (m, prev, next) = (month(), month() - Months::new(1), month() + Months::new(1));
    let cards = in_period(&b, &filter, field.as_ref(), m);
    let before = in_period(&b, &filter, field.as_ref(), prev);
    // Bộ lọc của bảng chỉ quyết định các dòng được liệt kê; câu tóm tắt luôn nói về cả kỳ.
    let grid_cols = grid_columns(&b, &cards, field.as_ref());
    let rows = grid.read().apply(&grid_cols, cards.clone(), |c, col| grid_val(&b, c, col));
    let shown = rows.len();
    let mut groups = group(&b, &rows, by());
    // Lọc theo chính cột đang gom nhóm thì bỏ nhóm ngoài điều kiện: thẻ của An và Bình chỉ hiện ở An nếu lọc An.
    groups.retain(|g| {
        let name = match by() {
            _ if g.id == "none" => Val::Empty,
            By::List => Val::text(b.list(&g.id).map(|l| l.name.clone()).unwrap_or_default()),
            _ => Val::text(g.name.clone()),
        };
        grid.read().allows(by().col(), &name)
    });
    let repeated = groups.iter().map(|g| g.cards.len()).sum::<usize>() > shown;
    let conditions = grid.read().describe(&grid_cols);
    let narrowed = (!conditions.is_empty()).then(|| format!("Bảng dưới đây đang lọc, chỉ liệt kê {shown} trên {} thẻ của kỳ. Điều kiện: {}.", cards.len(), conditions.join("; ")));

    let mut cols = vec![Col::Number, Col::Title];
    if by() != By::Person {
        cols.push(Col::People);
    }
    if by() != By::List {
        cols.push(Col::List);
    }
    if by() != By::Label {
        cols.push(Col::Labels);
    }
    cols.extend([Col::Due, Col::Finished]);
    cols.extend(b.fields.iter().filter(|f| field.as_ref().is_none_or(|x| x.id != f.id)).cloned().map(Col::Field));

    let total = cards.len();
    let done = cards.iter().filter(|c| c.done).count();
    let late = cards.iter().filter(|c| is_late(&b, c)).count();
    let dropped = cards.iter().filter(|c| !c.done && is_stored(&b, c)).count();
    let undone: Vec<Card> = cards.iter().filter(|c| !c.done && !is_stored(&b, c)).cloned().collect();
    let can_move = b.can_edit() && field.is_some();
    // Thẻ đang dùng nhưng chưa ghi kỳ thì không vào báo cáo nào, cần nói ra để không bị sót việc.
    let missing = field.as_ref().map_or(0, |f| b.open_cards().iter().filter(|c| !c.fields.iter().any(|v| v.field_id == f.id)).count());

    let mut go = move |d: NaiveDate| {
        moving.set(false);
        month.set(d);
    };
    let mut exporting = use_signal(|| "");
    let export = {
        let mut notes = vec![format!("Kỳ này có {total} thẻ: đã xong {done}, chưa xong {}, trong đó {late} thẻ quá hạn. Tỉ lệ hoàn thành {}%.", total - done, rate(&cards))];
        if repeated {
            notes.push("Thẻ giao cho nhiều người, hoặc có nhiều nhãn, hiện ở từng nhóm nhưng chỉ tính một lần trong tổng.".into());
        }
        if filtering {
            notes.push("Đang lọc: chỉ gồm các thẻ khớp bộ lọc trên bảng.".into());
        }
        notes.extend(narrowed.clone());
        let doc = export_doc(&b, by(), m, notes, &cols, &groups);
        use_callback(move |format: &'static str| {
            let doc = doc.clone();
            async move {
                exporting.set(format);
                if let Err(e) = crate::api::export(&doc, format).await {
                    ctx.store.error(e);
                }
                exporting.set("");
            }
        })
    };

    rsx! {
        section { class: "vw", aria_label: "Báo cáo theo kỳ",
            div { class: "vw-bar",
                div { class: "row vw-nav", role: "group", aria_label: "Chọn kỳ",
                    IconButton { label: "Kỳ trước", onclick: move |_| go(prev), lucide::ChevronLeft { size: "18px" } }
                    div { class: "rp-month",
                        MonthInput { value: key(m), label: "Kỳ báo cáo", clear: false,
                            onchange: move |v: String| if let Ok(d) = format!("{v}-01").parse::<NaiveDate>() { go(d) },
                        }
                    }
                    IconButton { label: "Kỳ sau", onclick: move |_| go(next), lucide::ChevronRight { size: "18px" } }
                    if m != this_month() {
                        button { r#type: "button", class: "btn-line", onclick: move |_| go(this_month()), "Tháng này" }
                    }
                }
                if fields.len() > 1 {
                    label { class: "row",
                        span { class: "muted", "Theo trường" }
                        select { class: "select vw-select",
                            onchange: move |e| {
                                moving.set(false);
                                chosen.set(e.value());
                            },
                            for f in &fields {
                                option { key: "{f.id}", value: "{f.id}", selected: field.as_ref().is_some_and(|x| x.id == f.id), "{f.name}" }
                            }
                        }
                    }
                }
                div { class: "seg", role: "group", aria_label: "Nhóm theo",
                    for (v , name) in [(By::Person, "Theo người"), (By::List, "Theo danh sách"), (By::Label, "Theo nhãn")] {
                        button { key: "{name}", r#type: "button", aria_pressed: by() == v, onclick: move |_| by.set(v), "{name}" }
                    }
                }
                div { class: "row vw-end",
                    for (format , name) in [("xlsx", "Excel"), ("pdf", "PDF")] {
                        button { key: "{format}", r#type: "button", class: "btn-line", title: "Tải báo cáo dạng {name}", disabled: shown == 0 || !exporting().is_empty(), aria_busy: exporting() == format,
                            onclick: move |_| export.call(format),
                            if exporting() == format { span { class: "spin", lucide::LoaderCircle { size: "16px" } } } else { lucide::Download { size: "16px" } }
                            "{name}"
                        }
                    }
                    button { r#type: "button", class: "btn-line", disabled: shown == 0,
                        onclick: move |_| {
                            if let Some(w) = web_sys::window() {
                                let _ = w.print();
                            }
                        },
                        lucide::Printer { size: "16px" }
                        "In"
                    }
                }
            }
            div { class: "vw-scroll",
                div { class: "rp-doc",
                    header { class: "rp-head",
                        p { class: "rp-board", "{b.name}" }
                        h2 { "Kỳ báo cáo tháng {label(m)}" }
                        p { class: "muted rp-only-print", "In ngày {time::today().format(\"%d/%m/%Y\").to_string()}" }
                    }
                    if total > 0 {
                        div { class: "rp-text",
                            p {
                                "Kỳ này có "
                                strong { "{total} thẻ" }
                                ": đã xong "
                                strong { "{done}" }
                                ", chưa xong "
                                strong { "{total - done}" }
                                if late > 0 {
                                    ", trong đó "
                                    strong { class: "rp-late", "{late} thẻ quá hạn" }
                                }
                                ". Tỉ lệ hoàn thành "
                                strong { "{rate(&cards)}%" }
                                ". {compare(&cards, &before, prev)}"
                            }
                            if dropped > 0 {
                                p { "{dropped} thẻ được lưu trữ khi chưa xong, vẫn tính là chưa xong." }
                            }
                        }
                    }
                    div { class: "rp-notes muted",
                        p {
                            if let Some(f) = &field {
                                "Gồm các thẻ có trường “{f.name}” là {label(m)}, kể cả thẻ đã lưu trữ."
                            } else {
                                "Bảng chưa có trường ghi kỳ nên báo cáo tạm lấy các thẻ hoàn thành trong tháng, đến hạn trong tháng, hoặc tạo trong tháng mà chưa xong."
                            }
                            if filtering {
                                " Chỉ tính thẻ khớp bộ lọc đang bật."
                            }
                            if filter.hide_done {
                                " Bộ lọc đang ẩn thẻ đã xong nên tỉ lệ hoàn thành không phản ánh đúng."
                            }
                        }
                        if repeated {
                            p {
                                if by() == By::Label { "Thẻ có nhiều nhãn hiện ở từng nhãn" } else { "Thẻ giao cho nhiều người hiện ở từng người" }
                                ", nhưng chỉ tính một lần trong tổng."
                            }
                        }
                        if let Some(n) = &narrowed {
                            p { class: "rp-narrowed", "{n}" }
                        }
                        if missing > 0 {
                            p { class: "rp-no-print", "{missing} thẻ đang dùng chưa điền kỳ nên không nằm trong báo cáo nào. Mở thẻ để điền." }
                        }
                    }
                    if field.is_none() && b.is_admin() && !b.closed {
                        CreateField {}
                    }
                    if can_move && !undone.is_empty() && !moving() {
                        div { class: "rp-no-print",
                            button { r#type: "button", class: "btn-line", onclick: move |_| moving.set(true),
                                lucide::CalendarArrowUp { size: "16px" }
                                "Chuyển việc chưa xong sang kỳ sau"
                                span { class: "num muted", "{undone.len()}" }
                            }
                        }
                    }
                    if let (true, true, Some(f)) = (moving(), can_move, field.clone()) {
                        MoveOn { key: "{f.id}{m}", cards: undone, field_id: f.id, to: next, onclose: move |_| moving.set(false) }
                    }
                    if total == 0 {
                        Empty { title: "Kỳ {label(m)} chưa có thẻ nào",
                            hint: match (&field, filtering) {
                                (_, true) => "Bộ lọc đang bật có thể đã loại hết thẻ của kỳ này. Bỏ lọc hoặc chọn kỳ khác.".to_owned(),
                                (Some(f), _) => format!("Mở thẻ và điền trường “{}” là {} để đưa việc vào báo cáo, hoặc chọn kỳ khác.", f.name, label(m)),
                                _ => "Chưa có thẻ nào được tạo, đến hạn hoặc hoàn thành trong tháng này. Hãy chọn kỳ khác.".to_owned(),
                            },
                            if filtering {
                                button { r#type: "button", class: "btn-line", onclick: move |_| { let mut c = ctx; c.filter.set(Filter::default()) }, "Bỏ lọc" }
                            }
                        }
                    } else {
                        GridBar { grid, cols: grid_cols.clone(), shown, total,
                            // Hai cột không có trong bảng: cột đang gom nhóm và tình trạng.
                            for c in grid_cols.iter().filter(|c| c.id == by().col() || c.id == STATE).cloned() {
                                HeadButton { key: "{c.id}", grid, col: c }
                            }
                        }
                        div { class: "rp-wrap",
                            table { class: "table rp-table",
                                thead {
                                    tr {
                                        for c in cols.iter().filter_map(|c| grid_cols.iter().find(|g| g.id == c.id())).cloned() {
                                            HeadCell { key: "{c.id}", grid, col: c }
                                        }
                                    }
                                }
                                for g in groups {
                                    tbody { key: "{g.id}",
                                        tr { class: "rp-group",
                                            th { colspan: cols.len(), scope: "rowgroup",
                                                div {
                                                    if let Some(u) = &g.user {
                                                        Avatar { user: u.clone() }
                                                    }
                                                    span { "{g.name}" }
                                                    span { class: "num muted", "xong {g.done()}/{g.cards.len()}" }
                                                }
                                            }
                                        }
                                        for c in g.cards {
                                            tr { key: "{c.id}", "data-done": c.done,
                                                for (i , col) in cols.iter().enumerate() {
                                                    td { key: "{i}", class: col.class(), {show(ctx, &b, col, &c)} }
                                                }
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
            }
        }
    }
}

fn show(ctx: BoardCtx, b: &Board, col: &Col, c: &Card) -> Element {
    let text = col.text(b, c);
    match col {
        Col::Title => {
            let id = c.id.clone();
            rsx! { button { r#type: "button", class: "rp-open", onclick: move |_| ctx.open_card(&id), "{text}" } }
        }
        Col::Labels => rsx! {
            span { class: "rp-labels",
                for l in labels_of(b, c) {
                    LabelChip { key: "{l.id}", label: l }
                }
            }
        },
        Col::Due if is_late(b, c) => rsx! { span { class: "rp-late", "{text}" } },
        Col::Finished if !c.done => rsx! { span { class: "muted", "{text}" } },
        _ => rsx! { "{text}" },
    }
}

/// Mời quản trị bảng tạo trường kỳ báo cáo khi bảng chưa có.
#[component]
fn CreateField() -> Element {
    let ctx = use_board();
    let mut busy = use_signal(|| false);
    rsx! {
        div { class: "notice rp-setup rp-no-print",
            p { "Tạo trường “Kỳ báo cáo” để ghi rõ mỗi thẻ thuộc tháng nào. Thẻ mới tự nhận tháng tạo và có thể đổi lại; thẻ đang có cần được điền kỳ thì mới vào báo cáo." }
            Button { size: ButtonSize::Sm, disabled: busy(),
                onclick: move |_| {
                    busy.set(true);
                    let cmd = Cmd::CreateField { board_id: ctx.get().id.clone(), name: "Kỳ báo cáo".into(), kind: FieldKind::Month, options: vec![FIELD_AUTO.into()] };
                    dioxus::core::spawn_forever(async move {
                        // Thành công thì khung này biến mất khi bảng tải lại; chỉ mở lại nút khi lỗi.
                        if ctx.exec(cmd).await.is_none() && let Ok(mut b) = busy.try_write() {
                            *b = false;
                        }
                    });
                },
                "Tạo trường kỳ báo cáo"
            }
        }
    }
}

/// Chọn việc chưa xong rồi ghi sang kỳ sau, lần lượt từng thẻ.
#[component]
fn MoveOn(cards: Vec<Card>, field_id: String, to: NaiveDate, onclose: EventHandler<()>) -> Element {
    let ctx = use_board();
    // Chốt danh sách lúc mở: thẻ đã chuyển sẽ rời kỳ này nên danh sách gốc ngắn dần trong lúc chạy.
    let mut list = use_signal(|| cards);
    let mut on = use_signal(|| list.peek().iter().map(|c| c.id.clone()).collect::<Vec<String>>());
    let mut progress = use_signal(|| None::<(usize, usize)>);
    let mut failed = use_signal(|| None::<String>);
    let busy = progress.read().is_some();
    let count = on.read().len();
    let all = count == list.read().len();

    let start = move |e: FormEvent| {
        e.prevent_default();
        let picked: Vec<Card> = list.peek().iter().filter(|c| on.peek().contains(&c.id)).cloned().collect();
        let total = picked.len();
        if total == 0 || progress.peek().is_some() {
            return;
        }
        failed.set(None);
        progress.set(Some((0, total)));
        let (field_id, value) = (field_id.clone(), key(to));
        // Chạy ở phạm vi gốc để chuyển nốt cả khi người dùng sang màn hình khác; vì vậy signal ở đây có thể đã bị hủy.
        dioxus::core::spawn_forever(async move {
            for (i, c) in picked.iter().enumerate() {
                let cmd = Cmd::SetField { card_id: c.id.clone(), field_id: field_id.clone(), value: value.clone() };
                if ctx.store.exec(cmd).await.is_none() {
                    let text = format!("Đã chuyển {i} trên {total} thẻ rồi dừng ở “{}” vì có lỗi. Các thẻ còn lại vẫn ở kỳ này, bấm chuyển để thử lại.", c.title);
                    if let Ok(mut f) = failed.try_write() {
                        *f = Some(text);
                    }
                    if let Ok(mut p) = progress.try_write() {
                        *p = None;
                    }
                    ctx.reload();
                    return;
                }
                if let Ok(mut l) = list.try_write() {
                    l.retain(|x| x.id != c.id);
                }
                if let Ok(mut o) = on.try_write() {
                    o.retain(|x| *x != c.id);
                }
                if let Ok(mut p) = progress.try_write() {
                    *p = Some((i + 1, total));
                }
            }
            ctx.store.success(format!("Đã chuyển {total} thẻ sang kỳ {}", label(to)));
            ctx.reload();
            if progress.try_peek().is_ok() {
                onclose.call(());
            }
        });
    };

    rsx! {
        form { class: "rp-move rp-no-print", aria_label: "Chuyển việc chưa xong sang kỳ {label(to)}", onsubmit: start,
            h3 { "Chuyển việc chưa xong sang kỳ {label(to)}" }
            p { class: "muted", "Thẻ được chuyển sẽ rời báo cáo của kỳ này. Hạn chót giữ nguyên." }
            label { class: "check",
                input { r#type: "checkbox", checked: all, disabled: busy,
                    onchange: move |_| {
                        let v = if all { vec![] } else { list.peek().iter().map(|c| c.id.clone()).collect() };
                        on.set(v);
                    },
                }
                strong { "Chọn tất cả" }
            }
            div { class: "rp-picks",
                for c in list.read().iter().cloned() {
                    label { key: "{c.id}", class: "check",
                        input { r#type: "checkbox", checked: on.read().contains(&c.id), disabled: busy,
                            onchange: {
                                let id = c.id.clone();
                                move |_| {
                                    let mut v = on.write();
                                    match v.iter().position(|x| *x == id) {
                                        Some(i) => {
                                            v.remove(i);
                                        }
                                        None => v.push(id.clone()),
                                    }
                                }
                            },
                        }
                        span { class: "num muted", "#{c.number}" }
                        span { class: "rp-pick-title", "{c.title}" }
                        if let Some(d) = &c.due {
                            span { class: "num muted rp-nowrap", "hạn {due_text(d)}" }
                        }
                    }
                }
            }
            if let Some(f) = &*failed.read() {
                p { class: "form-error", role: "alert", "{f}" }
            }
            div { class: "row wrap",
                Button { r#type: "submit", size: ButtonSize::Sm, disabled: busy || count == 0, aria_busy: busy, "Chuyển {count} thẻ" }
                Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Outline, disabled: busy, onclick: move |_| onclose.call(()), "Hủy" }
                span { class: "num muted", role: "status",
                    if let Some((i, n)) = progress() { "Đang chuyển, xong {i} trên {n} thẻ" }
                }
            }
        }
    }
}
