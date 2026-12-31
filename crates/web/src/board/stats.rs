//! Thống kê: báo cáo tình hình ngắn gọn kèm biểu đồ. Mọi con số và cột đều bấm được để xem đúng các thẻ phía sau.

use super::{
    table::{CardRows, NoCards},
    use_board,
};
use crate::{
    grid::{Column, Grid, GridBar, HeadCell, Kind as ColKind, NoRows, Val},
    time::{self, Due},
    ui::{Avatar, Empty, IconButton},
};
use chrono::{Duration, NaiveDate};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use std::collections::HashSet;
use tny_shared::*;

const WEEKS: i64 = 8;
const DAY_MS: f64 = 86_400_000.0;
/// Khoảng thời gian làm một thẻ: (tên, từ, đến) theo ngày.
const SPEEDS: [(&str, f64, f64); 5] = [
    ("Trong 1 ngày", 0.0, 1.0),
    ("1 đến 3 ngày", 1.0, 3.0),
    ("3 đến 7 ngày", 3.0, 7.0),
    ("7 đến 14 ngày", 7.0, 14.0),
    ("Trên 14 ngày", 14.0, f64::INFINITY),
];

/// Loại phần trong thanh; mỗi loại luôn mang một màu trên mọi biểu đồ.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Done,
    Open,
    Late,
}

impl Kind {
    fn class(self) -> &'static str {
        match self {
            Kind::Done => "done",
            Kind::Open => "open",
            Kind::Late => "late",
        }
    }
}

/// Nhóm thẻ người dùng đang xem. `None` ở vị trí loại nghĩa là mọi loại.
#[derive(Clone, PartialEq)]
enum Pick {
    All(Option<Kind>),
    Person(String, Option<Kind>),
    List(String, Option<Kind>),
    /// `Open` là thẻ tạo trong tuần, `Done` là thẻ hoàn thành trong tuần.
    Week(NaiveDate, Option<Kind>),
    Speed(Option<usize>),
}

#[derive(Clone, PartialEq)]
struct Seg {
    kind: Kind,
    label: &'static str,
    n: usize,
    pick: Pick,
}

#[derive(Clone, PartialEq)]
struct BarRow {
    id: String,
    name: String,
    user: Option<User>,
    limit: Option<i64>,
    segs: Vec<Seg>,
    all: Pick,
}

impl BarRow {
    fn total(&self) -> usize {
        self.segs.iter().map(|s| s.n).sum()
    }
    /// Số thẻ vượt giới hạn.
    fn excess(&self) -> i64 {
        self.limit.map_or(0, |l| (self.total() as i64 - l).max(0))
    }
}

/// Thẻ đã chia sẵn theo tình trạng. `left` và `done` không giao nhau.
struct Data {
    /// Mọi thẻ khớp bộ lọc, kể cả thẻ đã lưu trữ.
    cards: Vec<Card>,
    board: std::rc::Rc<Board>,
    live_lists: HashSet<String>,
}

impl Data {
    /// Còn phải làm: chưa xong, chưa lưu trữ, nằm trong danh sách đang dùng.
    fn is_left(&self, c: &Card) -> bool {
        !c.done && self.is_live(c)
    }
    fn is_live(&self, c: &Card) -> bool {
        !c.archived && self.live_lists.contains(&c.list_id)
    }
    fn kind(&self, c: &Card) -> Option<Kind> {
        if c.done {
            Some(Kind::Done)
        } else if !self.is_left(c) {
            None
        } else if late(c) {
            Some(Kind::Late)
        } else {
            Some(Kind::Open)
        }
    }
    fn owns(&self, person: &str, c: &Card) -> bool {
        if person.is_empty() { !c.members.iter().any(|m| self.board.user(m).is_some()) } else { c.members.iter().any(|m| m == person) }
    }
    fn select(&self, p: &Pick) -> Vec<Card> {
        let recent = recent_from();
        let hit = |c: &Card| match p {
            Pick::All(None) => self.is_left(c),
            Pick::All(k) => self.kind(c) == *k,
            Pick::Person(id, k) => self.is_left(c) && self.owns(id, c) && (k.is_none() || self.kind(c) == *k),
            Pick::List(id, k) => {
                self.is_live(c) && c.list_id == *id && match k {
                    None => true,
                    Some(Kind::Done) => c.done,
                    Some(_) => !c.done,
                }
            }
            Pick::Week(w, k) => {
                (*k != Some(Kind::Done) && week_of(Some(c.created_at)) == Some(*w)) || (*k != Some(Kind::Open) && week_of(c.completed_at) == Some(*w))
            }
            Pick::Speed(i) => cycle(c, recent).is_some_and(|d| i.is_none_or(|i| d >= SPEEDS[i].1 && d < SPEEDS[i].2)),
        };
        let mut v: Vec<Card> = self.cards.iter().filter(|c| hit(c)).cloned().collect();
        // Việc gấp lên đầu, thẻ đã xong xuống cuối theo lần xong gần nhất.
        v.sort_by_key(|c| (c.done, c.due.is_none(), c.due.clone(), std::cmp::Reverse(c.completed_at)));
        v
    }
}

fn late(c: &Card) -> bool {
    c.due.as_deref().is_some_and(|d| time::due_state(d, c.done) == Due::Overdue)
}
fn week_of(ms: Option<i64>) -> Option<NaiveDate> {
    ms.and_then(time::date_of).map(time::monday)
}
fn recent_from() -> i64 {
    (js_sys::Date::now() - 30.0 * DAY_MS) as i64
}
/// Số ngày từ lúc tạo đến lúc xong, chỉ tính thẻ xong sau mốc `from`.
fn cycle(c: &Card, from: i64) -> Option<f64> {
    let end = c.completed_at.filter(|t| *t >= from)?;
    Some(((end - c.created_at) as f64 / DAY_MS).max(0.0))
}

/// Khoảng thời gian dễ đọc: `40 phút`, `5 giờ`, `3,4 ngày`.
fn length(days: f64) -> String {
    let hours = days * 24.0;
    if hours < 1.0 {
        format!("{} phút", (hours * 60.0).round().max(1.0))
    } else if hours < 24.0 {
        format!("{} giờ", hours.round())
    } else {
        format!("{} ngày", format!("{days:.1}").trim_end_matches(".0").replace('.', ","))
    }
}

fn week_name(w: NaiveDate) -> String {
    format!("Tuần {} – {}", w.format("%d/%m"), (w + Duration::days(6)).format("%d/%m"))
}

#[component]
pub fn StatsView() -> Element {
    let ctx = use_board();
    let pick = use_signal(|| None::<Pick>);
    let mut table = use_signal(|| false);
    let b = ctx.get();
    let f = ctx.filter.read().clone();
    let d = Data {
        cards: b.cards.iter().filter(|c| f.matches(c, &b)).cloned().collect(),
        live_lists: b.open_lists().iter().map(|l| l.id.clone()).collect(),
        board: b.clone(),
    };

    if d.cards.is_empty() {
        return rsx! {
            section { class: "vw", aria_label: "Thống kê",
                if b.cards.is_empty() {
                    Empty { title: "Chưa có số liệu để báo cáo", hint: "Khi bảng có thẻ, trang này cho biết còn bao nhiêu việc, việc nào quá hạn, ai đang giữ nhiều việc và mỗi tuần xong được bao nhiêu." }
                } else {
                    NoCards {}
                }
            }
        };
    }

    let count = |k: Kind| d.cards.iter().filter(|c| d.kind(c) == Some(k)).count();
    let (done, open, over) = (count(Kind::Done), count(Kind::Open), count(Kind::Late));
    let left = open + over;
    let stored = d.cards.iter().filter(|c| c.done && !d.is_live(c)).count();
    let worst = d.cards.iter().filter(|c| d.kind(c) == Some(Kind::Late)).filter_map(|c| c.due.as_deref().and_then(time::parse)).min();
    let worst = worst.map(|w| length((time::now() - w).num_minutes() as f64 / 1440.0));

    let people = {
        let person = |id: &str, name: &str, user: Option<User>| {
            let mine: Vec<&Card> = d.cards.iter().filter(|c| d.is_left(c) && d.owns(id, c)).collect();
            let over = mine.iter().filter(|c| late(c)).count();
            let seg = |kind, label, n| Seg { kind, label, n, pick: Pick::Person(id.to_owned(), Some(kind)) };
            BarRow {
                id: id.to_owned(),
                name: name.to_owned(),
                user,
                limit: None,
                segs: vec![seg(Kind::Late, "Quá hạn", over), seg(Kind::Open, "Chưa quá hạn", mine.len() - over)],
                all: Pick::Person(id.to_owned(), None),
            }
        };
        let mut v: Vec<BarRow> = b.members.iter().map(|m| person(&m.user.id, &m.user.name, Some(m.user.clone()))).collect();
        v.push(person("", "Chưa giao ai", None));
        v.sort_by_key(|r| std::cmp::Reverse(r.total()));
        v
    };
    let (busy, free): (Vec<BarRow>, Vec<BarRow>) = people.into_iter().partition(|r| r.total() > 0);
    let free = free.iter().filter(|r| r.user.is_some()).map(|r| r.name.clone()).collect::<Vec<_>>().join(", ");

    let filtering = f.count() > 0;
    let lists: Vec<BarRow> = b
        .open_lists()
        .iter()
        .map(|l| {
            let here: Vec<&Card> = d.cards.iter().filter(|c| c.list_id == l.id && !c.archived).collect();
            let done = here.iter().filter(|c| c.done).count();
            let seg = |kind, label, n| Seg { kind, label, n, pick: Pick::List(l.id.clone(), Some(kind)) };
            BarRow {
                id: l.id.clone(),
                name: l.name.clone(),
                user: None,
                // Giới hạn áp dụng cho mọi thẻ trong danh sách nên chỉ so được khi không lọc.
                limit: l.wip_limit.filter(|_| !filtering),
                segs: vec![seg(Kind::Open, "Chưa xong", here.len() - done), seg(Kind::Done, "Đã xong", done)],
                all: Pick::List(l.id.clone(), None),
            }
        })
        .collect();
    let crowded = lists.iter().filter(|r| r.excess() > 0).count();

    let this_week = time::monday(time::today());
    let weeks: Vec<(NaiveDate, usize, usize)> = (0..WEEKS)
        .rev()
        .map(|i| {
            let w = this_week - Duration::days(7 * i);
            let made = d.cards.iter().filter(|c| week_of(Some(c.created_at)) == Some(w)).count();
            let done = d.cards.iter().filter(|c| week_of(c.completed_at) == Some(w)).count();
            (w, made, done)
        })
        .collect();
    let (made_all, done_all) = weeks.iter().fold((0, 0), |s, w| (s.0 + w.1, s.1 + w.2));
    let (_, made_now, done_now) = weeks[WEEKS as usize - 1];

    let from = recent_from();
    let mut cycles: Vec<f64> = d.cards.iter().filter_map(|c| cycle(c, from)).collect();
    cycles.sort_by(f64::total_cmp);
    let average = (!cycles.is_empty()).then(|| cycles.iter().sum::<f64>() / cycles.len() as f64);
    let median = cycles.get(cycles.len() / 2).map(|m| if cycles.len() % 2 == 0 { (m + cycles[cycles.len() / 2 - 1]) / 2.0 } else { *m });
    let speeds: Vec<BarRow> = SPEEDS
        .iter()
        .enumerate()
        .map(|(i, (name, lo, hi))| BarRow {
            id: i.to_string(),
            name: (*name).to_owned(),
            user: None,
            limit: None,
            segs: vec![Seg { kind: Kind::Done, label: "Đã xong", n: cycles.iter().filter(|c| *c >= lo && *c < hi).count(), pick: Pick::Speed(Some(i)) }],
            all: Pick::Speed(Some(i)),
        })
        .collect();

    // Thẻ của mục đang chọn, hiện ngay dưới biểu đồ chứa nó.
    let chosen = pick.read().as_ref().map(|p| (p.clone(), title_of(p, &b), d.select(p)));
    let drill = |here: fn(&Pick) -> bool| match &chosen {
        Some((p, title, cards)) if here(p) => rsx! { Drill { title: title.clone(), cards: cards.clone(), pick } },
        _ => rsx! {},
    };
    let share = [(Kind::Done, "Đã xong", done), (Kind::Open, "Chưa quá hạn", open), (Kind::Late, "Quá hạn", over)];

    rsx! {
        section { class: "vw", aria_label: "Thống kê",
            div { class: "vw-bar",
                span { class: "muted",
                    if filtering { "Chỉ tính các thẻ khớp bộ lọc, kể cả thẻ đã lưu trữ" } else { "Tính trên mọi thẻ của bảng, kể cả thẻ đã lưu trữ" }
                }
                div { class: "seg vw-end", role: "group", aria_label: "Cách hiển thị",
                    button { r#type: "button", aria_pressed: !table(), onclick: move |_| table.set(false), "Biểu đồ" }
                    button { r#type: "button", aria_pressed: table(), onclick: move |_| table.set(true), "Bảng số" }
                }
            }
            div { class: "vw-scroll st",
                section { class: "st-lead",
                    p { class: "st-text",
                        if left == 0 {
                            "Không còn thẻ nào phải làm, đã xong "
                        } else {
                            "Còn "
                            Figure { pick, to: Pick::All(None), "{left} thẻ" }
                            " phải làm, đã xong "
                        }
                        Figure { pick, to: Pick::All(Some(Kind::Done)), "{done} thẻ" }
                        if stored > 0 { " ({stored} thẻ đã lưu trữ)" }
                        ". "
                        if let Some(w) = &worst {
                            Figure { pick, to: Pick::All(Some(Kind::Late)), "{over} thẻ" }
                            " đang quá hạn, trễ nhất là {w}. "
                        } else if left > 0 {
                            "Không có thẻ nào quá hạn. "
                        }
                        "Tuần này thêm "
                        Figure { pick, to: Pick::Week(this_week, Some(Kind::Open)), "{made_now} thẻ" }
                        " mới và hoàn thành "
                        Figure { pick, to: Pick::Week(this_week, Some(Kind::Done)), "{done_now} thẻ" }
                        "."
                        if f.hide_done { " Bộ lọc đang ẩn thẻ đã xong nên các số về thẻ đã xong đều bằng 0." }
                    }
                    if table() {
                        table { class: "table st-table",
                            thead { tr { th { scope: "col", "Tình trạng" } th { scope: "col", class: "tb-right", "Số thẻ" } th { scope: "col", class: "tb-right", "Tỉ lệ" } } }
                            tbody {
                                for (_ , name , n) in share {
                                    tr { key: "{name}", th { scope: "row", "{name}" } td { class: "num tb-right", "{n}" } td { class: "num tb-right", "{percent(n, done + left)}" } }
                                }
                            }
                        }
                    } else if done + left > 0 {
                        div { class: "st-whole",
                            for (k , name , n) in share.into_iter().filter(|s| s.2 > 0) {
                                Mark { key: "{name}", kind: k, pick, to: Pick::All(Some(k)), style: "flex-grow: {n}", label: "{name}", value: "{n} thẻ, {percent(n, done + left)}" }
                            }
                        }
                        Legend { items: share.iter().filter(|s| s.2 > 0).map(|s| (s.0, format!("{}: {}", s.1, s.2))).collect::<Vec<_>>() }
                    }
                    {drill(|p| matches!(p, Pick::All(_)))}
                }

                div { class: "st-pair",
                    section {
                        h2 { "Ai đang giữ việc" }
                        if busy.is_empty() {
                            p { class: "muted", "Không ai còn việc phải làm." }
                        } else {
                            p { class: "muted", "Số thẻ chưa xong của từng người. Thẻ giao cho nhiều người được tính cho mỗi người." }
                            Bars { head: "Người", rows: busy, table: table(), pick, legend: true }
                            if !free.is_empty() {
                                p { class: "muted", "Chưa có việc: {free}." }
                            }
                        }
                        {drill(|p| matches!(p, Pick::Person(..)))}
                    }
                    section {
                        h2 { "Thẻ trong từng danh sách" }
                        if lists.is_empty() {
                            p { class: "muted", "Bảng chưa có danh sách nào đang dùng." }
                        } else {
                            p { class: "muted",
                                if crowded > 0 {
                                    "{crowded} danh sách đang vượt giới hạn số thẻ. Vạch đứt là giới hạn."
                                } else if lists.iter().any(|l| l.limit.is_some()) {
                                    "Chưa danh sách nào vượt giới hạn. Vạch đứt là giới hạn."
                                } else if filtering && b.lists.iter().any(|l| l.wip_limit.is_some()) {
                                    "Bỏ lọc để so với giới hạn số thẻ của danh sách."
                                } else {
                                    "Chưa danh sách nào đặt giới hạn số thẻ."
                                }
                            }
                            Bars { head: "Danh sách", rows: lists, table: table(), pick, legend: true }
                        }
                        {drill(|p| matches!(p, Pick::List(..)))}
                    }
                    section {
                        h2 { "Tạo mới và hoàn thành mỗi tuần" }
                        if made_all + done_all == 0 {
                            p { class: "muted", "Trong 8 tuần qua không có thẻ nào được tạo hoặc hoàn thành." }
                        } else {
                            p { class: "muted",
                                "Trong 8 tuần qua, tạo {made_all} thẻ và hoàn thành {done_all} thẻ"
                                if made_all > done_all { ", việc tồn tăng thêm {made_all - done_all}." } else if made_all < done_all { ", việc tồn giảm {done_all - made_all}." } else { ", việc tồn giữ nguyên." }
                            }
                            Weekly { weeks, table: table(), pick }
                        }
                        {drill(|p| matches!(p, Pick::Week(..)))}
                    }
                    section {
                        h2 { "Thời gian làm một thẻ" }
                        if let (Some(avg), Some(mid)) = (average, median) {
                            p { class: "muted",
                                "Tính từ lúc tạo đến lúc xong, trên "
                                Figure { pick, to: Pick::Speed(None), "{cycles.len()} thẻ" }
                                " hoàn thành trong 30 ngày qua. Trung bình "
                                strong { "{length(avg)}" }
                                ", một nửa số thẻ xong trong "
                                strong { "{length(mid)}" }
                                "."
                            }
                            Bars { head: "Thời gian", rows: speeds, table: table(), pick }
                        } else {
                            p { class: "muted", "Chưa có thẻ nào hoàn thành trong 30 ngày qua. Đánh dấu hoàn thành trên thẻ để theo dõi tốc độ làm việc." }
                        }
                        {drill(|p| matches!(p, Pick::Speed(_)))}
                    }
                }
            }
        }
    }
}

fn percent(n: usize, of: usize) -> String {
    format!("{}%", (n * 100 + of / 2).checked_div(of).unwrap_or(0))
}

fn title_of(p: &Pick, b: &Board) -> String {
    let tail = |k: &Option<Kind>| match k {
        Some(Kind::Late) => ", quá hạn",
        Some(Kind::Open) => ", chưa quá hạn",
        _ => "",
    };
    match p {
        Pick::All(None) => "Thẻ còn phải làm".into(),
        Pick::All(Some(Kind::Done)) => "Thẻ đã xong".into(),
        Pick::All(Some(Kind::Open)) => "Thẻ chưa quá hạn".into(),
        Pick::All(Some(Kind::Late)) => "Thẻ quá hạn".into(),
        Pick::Person(id, k) if id.is_empty() => format!("Chưa giao ai{}", tail(k)),
        Pick::Person(id, k) => format!("Việc của {}{}", b.user(id).map_or("người đã rời bảng", |u| &u.name), tail(k)),
        Pick::List(id, k) => {
            let name = b.list(id).map_or("Danh sách", |l| &l.name);
            match k {
                None => name.to_owned(),
                Some(Kind::Done) => format!("{name}, đã xong"),
                Some(_) => format!("{name}, chưa xong"),
            }
        }
        Pick::Week(w, k) => format!(
            "{}: {}",
            week_name(*w),
            match k {
                Some(Kind::Open) => "tạo mới",
                Some(_) => "hoàn thành",
                None => "tạo mới hoặc hoàn thành",
            }
        ),
        Pick::Speed(None) => "Hoàn thành trong 30 ngày qua".into(),
        Pick::Speed(Some(i)) => format!("Thời gian làm: {}", SPEEDS[*i].0.to_lowercase()),
    }
}

/// Bấm lần nữa vào mục đang chọn thì đóng danh sách thẻ.
fn toggle(mut pick: Signal<Option<Pick>>, to: &Pick) {
    let same = pick.peek().as_ref() == Some(to);
    pick.set((!same).then(|| to.clone()));
}

/// Con số trong câu văn, bấm để xem thẻ.
#[component]
fn Figure(pick: Signal<Option<Pick>>, to: Pick, children: Element) -> Element {
    let on = *pick.read() == Some(to.clone());
    rsx! {
        button { r#type: "button", class: "st-figure", aria_pressed: on, title: "Xem các thẻ này", onclick: move |_| toggle(pick, &to), {children} }
    }
}

/// Một phần của thanh: vùng bấm cao hơn phần tô màu, chú thích hiện khi rê chuột hoặc focus.
#[component]
fn Mark(kind: Kind, pick: Signal<Option<Pick>>, to: Pick, style: String, label: String, value: String) -> Element {
    let on = *pick.read() == Some(to.clone());
    rsx! {
        button { r#type: "button", class: "st-mark", "data-kind": kind.class(), style, aria_pressed: on, aria_label: "{label}: {value}", onclick: move |_| toggle(pick, &to),
            span { class: "st-fill" }
            span { class: "st-tip", aria_hidden: true, strong { "{value}" } span { class: "st-line", "data-kind": kind.class() } "{label}" }
        }
    }
}

#[component]
fn Legend(items: Vec<(Kind, String)>) -> Element {
    rsx! {
        ul { class: "st-legend",
            for (k , name) in items {
                li { key: "{name}", span { class: "st-swatch", "data-kind": k.class() } "{name}" }
            }
        }
    }
}

/// Bảng số của biểu đồ thanh ngang: mỗi dòng một người hoặc một danh sách.
#[component]
fn BarTable(head: String, rows: Vec<BarRow>, pick: Signal<Option<Pick>>) -> Element {
    let grid = use_signal(Grid::default);
    let mut cols = vec![Column::new("name", head, ColKind::Text)];
    if let Some(r) = rows.first() {
        cols.extend(r.segs.iter().map(|s| Column::new(s.kind.class(), s.label, ColKind::Number).class("tb-right")));
    }
    cols.push(Column::new("total", "Tổng", ColKind::Number).class("tb-right"));
    let limits = rows.iter().any(|r| r.limit.is_some());
    if limits {
        cols.push(Column::new("limit", "Giới hạn", ColKind::Number).class("tb-right"));
    }
    let total = rows.len();
    let rows = grid.read().apply(&cols, rows, |r, c| match c {
        "name" => Val::text(r.name.clone()),
        "total" => Val::Num(r.total() as f64),
        "limit" => r.limit.map_or(Val::Empty, |l| Val::Num(l as f64)),
        kind => r.segs.iter().find(|s| s.kind.class() == kind).map_or(Val::Empty, |s| Val::Num(s.n as f64)),
    });
    let shown = rows.len();
    rsx! {
        GridBar { grid, cols: cols.clone(), shown, total }
        div { class: "table-wrap",
            table { class: "table st-table",
                thead {
                    tr {
                        for c in cols {
                            HeadCell { key: "{c.id}", grid, col: c }
                        }
                    }
                }
                tbody {
                    for r in rows {
                        tr { key: "{r.id}",
                            th { scope: "row", "{r.name}" }
                            for s in &r.segs {
                                td { key: "{s.label}", class: "num tb-right", "{s.n}" }
                            }
                            td { class: "num tb-right", Figure { pick, to: r.all.clone(), "{r.total()}" } }
                            if limits {
                                td { class: "num tb-right",
                                    if let Some(l) = r.limit { "{l}" }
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

/// Biểu đồ thanh ngang, hoặc bảng số tương đương.
#[component]
fn Bars(head: String, rows: Vec<BarRow>, table: bool, pick: Signal<Option<Pick>>, #[props(default)] legend: bool) -> Element {
    let max = rows.iter().map(|r| (r.total() as i64).max(r.limit.unwrap_or(0))).max().unwrap_or(0).max(1);
    let kinds: Vec<(Kind, String)> = rows.first().map(|r| r.segs.iter().map(|s| (s.kind, s.label.to_owned())).collect()).unwrap_or_default();
    if table && legend {
        return rsx! { BarTable { head, rows, pick } };
    }
    if table {
        return rsx! {
            div { class: "table-wrap",
                table { class: "table st-table",
                    thead { tr { th { scope: "col", "{head}" } th { scope: "col", class: "tb-right", "Số thẻ" } } }
                    tbody {
                        for r in rows {
                            tr { key: "{r.id}",
                                th { scope: "row", "{r.name}" }
                                td { class: "num tb-right", Figure { pick, to: r.all.clone(), "{r.total()}" } }
                            }
                        }
                    }
                }
            }
        };
    }
    rsx! {
        div { class: "st-bars",
            for r in rows {
                div { key: "{r.id}", class: "st-bar",
                    div { class: "st-name",
                        if let Some(u) = &r.user { Avatar { user: u.clone() } }
                        span { class: "truncate", title: "{r.name}", "{r.name}" }
                        if r.excess() > 0 {
                            span { class: "st-over", lucide::TriangleAlert { size: "13px" } "vượt {r.excess()}" }
                        }
                    }
                    div { class: "st-track",
                        for s in r.segs.iter().filter(|s| s.n > 0) {
                            Mark { key: "{s.label}", kind: s.kind, pick, to: s.pick.clone(), style: "width: {s.n as f64 * 100.0 / max as f64}%",
                                label: if legend { format!("{}, {}", r.name, s.label.to_lowercase()) } else { r.name.clone() }, value: "{s.n} thẻ" }
                        }
                        if let Some(l) = r.limit {
                            span { class: "st-limit", style: "left: {l as f64 * 100.0 / max as f64}%", title: "Giới hạn {l} thẻ", span { class: "sr", "Giới hạn {l} thẻ" } }
                        }
                    }
                    button { r#type: "button", class: "st-total num", disabled: r.total() == 0, aria_label: "{r.name}: {r.total()} thẻ, xem danh sách",
                        aria_pressed: *pick.read() == Some(r.all.clone()),
                        onclick: { let all = r.all.clone(); move |_| toggle(pick, &all) },
                        "{r.total()}"
                        if let Some(l) = r.limit { span { class: "muted", "/{l}" } }
                    }
                }
            }
        }
        if legend {
            Legend { items: kinds }
        }
    }
}

/// Bước chia trục tròn số, tối đa bốn khoảng.
fn step(max: usize) -> usize {
    [1, 2, 5, 10, 20, 25, 50, 100, 200, 250, 500, 1000, 2500, 5000].into_iter().find(|s| s * 4 >= max).unwrap_or(max.div_ceil(4))
}

#[component]
fn Weekly(weeks: Vec<(NaiveDate, usize, usize)>, table: bool, pick: Signal<Option<Pick>>) -> Element {
    if table {
        return rsx! {
            div { class: "table-wrap",
                table { class: "table st-table",
                    thead { tr { th { scope: "col", "Tuần" } th { scope: "col", class: "tb-right", "Tạo mới" } th { scope: "col", class: "tb-right", "Hoàn thành" } } }
                    tbody {
                        for (w , made , done) in weeks {
                            tr { key: "{w}",
                                th { scope: "row", "{week_name(w)}" }
                                td { class: "num tb-right", Figure { pick, to: Pick::Week(w, Some(Kind::Open)), "{made}" } }
                                td { class: "num tb-right", Figure { pick, to: Pick::Week(w, Some(Kind::Done)), "{done}" } }
                            }
                        }
                    }
                }
            }
        };
    }
    let peak = weeks.iter().map(|w| w.1.max(w.2)).max().unwrap_or(0).max(1);
    let step = step(peak);
    let lines = peak.div_ceil(step);
    let top = (lines * step) as f64;
    rsx! {
        div { class: "st-weekly",
            div { class: "st-axis", aria_hidden: true,
                for i in 0..=lines {
                    span { key: "{i}", class: "num", style: "bottom: {i as f64 * 100.0 / lines as f64}%", "{i * step}" }
                }
            }
            div { class: "st-weeks",
                for (w , made , done) in weeks {
                    button { key: "{w}", r#type: "button", class: "st-week", aria_pressed: *pick.read() == Some(Pick::Week(w, None)),
                        aria_label: "{week_name(w)}: tạo mới {made} thẻ, hoàn thành {done} thẻ",
                        onclick: move |_| toggle(pick, &Pick::Week(w, None)),
                        span { class: "st-plot",
                            span { class: "st-col", "data-kind": "open", style: "height: {made as f64 * 100.0 / top}%" }
                            span { class: "st-col", "data-kind": "done", style: "height: {done as f64 * 100.0 / top}%" }
                        }
                        span { class: "st-week-name num", {w.format("%d/%m").to_string()} }
                        span { class: "st-tip", aria_hidden: true,
                            span { "{week_name(w)}" }
                            span { strong { "{made}" } span { class: "st-line", "data-kind": "open" } "Tạo mới" }
                            span { strong { "{done}" } span { class: "st-line", "data-kind": "done" } "Hoàn thành" }
                        }
                    }
                }
            }
        }
        Legend { items: vec![(Kind::Open, "Tạo mới".to_owned()), (Kind::Done, "Hoàn thành".to_owned())] }
    }
}

/// Các thẻ phía sau con số vừa bấm.
#[component]
fn Drill(title: String, cards: Vec<Card>, pick: Signal<Option<Pick>>) -> Element {
    rsx! {
        div { class: "st-drill", role: "region", aria_label: "{title}",
            header {
                h3 { "{title}" }
                span { class: "num muted", role: "status", "{cards.len()} thẻ" }
                IconButton { label: "Đóng danh sách thẻ", onclick: move |_| pick.set(None), lucide::X { size: "16px" } }
            }
            if cards.is_empty() {
                p { class: "muted", "Không có thẻ nào." }
            } else {
                CardRows { cards, edit: true }
            }
        }
    }
}
