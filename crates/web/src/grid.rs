//! Lưới dữ liệu kiểu Dynamics 365: bấm tiêu đề cột để sắp xếp và lọc, có ô lọc nhanh phía trên.
//!
//! Cách dùng: giữ `let grid = use_signal(Grid::default)`, vẽ [`GridBar`] phía trên bảng và [`HeadCell`]
//! cho mỗi cột, rồi lấy các dòng cần hiện bằng `grid.read().apply(&cols, rows, |row, col_id| Val::…)`.
//! Bảng có hàng trăm dòng thì gọi [`index`] một lần trong `use_memo` rồi [`Grid::select`] mỗi lần lọc,
//! để gõ vào ô lọc nhanh không phải đọc lại và bỏ dấu mọi ô.
//!
//! Cho người dùng ẩn, sắp xếp và đổi độ rộng cột: giữ `let layout = use_layout(khóa)`, vẽ các cột theo
//! [`Layout::visible`] trong bảng `table-layout: fixed` có `<colgroup>` theo [`Layout::width`],
//! truyền `layout` cho [`HeadCell`] và đặt [`ColumnPicker`] trên thanh công cụ.

use crate::{
    components::button::{Button, ButtonSize, ButtonVariant},
    dates::DateInput,
    ui::{IconButton, MenuItem, Pop, PopCtl, pref, set_pref},
};
use dioxus::html::point_interaction::InteractionLocation;
use dioxus::prelude::*;
use dioxus_icons::lucide;
use gloo_timers::future::TimeoutFuture;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, collections::BTreeMap};
use tny_shared::fold;
use wasm_bindgen::JsCast;

/// Giá trị của một ô, dùng để lọc và sắp xếp.
#[derive(Clone, PartialEq, Debug)]
pub enum Val {
    Empty,
    Text(String),
    Num(f64),
    /// `YYYY-MM-DD`, có thể kèm `THH:MM`.
    Date(String),
    /// Nhiều giá trị trong một ô, ví dụ nhãn hoặc thành viên.
    Many(Vec<String>),
}

impl Val {
    pub fn text(s: impl Into<String>) -> Self {
        let s = s.into();
        if s.trim().is_empty() { Val::Empty } else { Val::Text(s) }
    }
    pub fn date(s: Option<&str>) -> Self {
        s.filter(|s| !s.is_empty()).map_or(Val::Empty, |s| Val::Date(s.to_owned()))
    }
    pub fn many(v: Vec<String>) -> Self {
        if v.is_empty() { Val::Empty } else { Val::Many(v) }
    }
    fn words(&self) -> Vec<String> {
        match self {
            Val::Empty => vec![],
            Val::Text(s) => vec![fold(s)],
            Val::Num(n) => vec![n.to_string()],
            Val::Date(d) => vec![day(d).split('-').rev().collect::<Vec<_>>().join("/")],
            Val::Many(v) => v.iter().map(|s| fold(s)).collect(),
        }
    }
}

fn day(d: &str) -> &str {
    d.get(..10).unwrap_or(d)
}
/// Số người dùng gõ, chấp nhận cả dấu phẩy thập phân.
fn number(s: &str) -> Option<f64> {
    s.trim().replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite())
}

#[derive(Clone, PartialEq, Debug)]
pub enum Kind {
    Text,
    Number,
    Date,
    /// Chọn từ danh sách có sẵn (trạng thái, vai trò, nhãn…).
    Choice(Vec<String>),
}

#[derive(Clone, PartialEq, Debug)]
pub struct Column {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Lớp CSS cho ô tiêu đề.
    pub class: &'static str,
    /// Ô lọc nhanh có tìm trong cột này không.
    quick: bool,
    /// Độ rộng mặc định (px), dùng khi bảng có [`Layout`].
    width: u32,
    /// Luôn hiện và luôn đứng đầu bảng.
    locked: bool,
}

impl Column {
    pub fn new(id: impl Into<String>, name: impl Into<String>, kind: Kind) -> Self {
        Self { id: id.into(), name: name.into(), kind, class: "", quick: true, width: 140, locked: false }
    }
    pub fn class(mut self, class: &'static str) -> Self {
        self.class = class;
        self
    }
    /// Bỏ cột khỏi ô lọc nhanh, dùng cho cột mà giá trị là chữ có sẵn lặp ở mọi dòng (như "Chưa xong").
    pub fn no_quick(mut self) -> Self {
        self.quick = false;
        self
    }
    pub fn width(mut self, px: u32) -> Self {
        self.width = px;
        self
    }
    pub fn lock(mut self) -> Self {
        self.locked = true;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Contains,
    NotContains,
    Begins,
    Is,
    IsNot,
    After,
    Before,
    Between,
    OneOf,
    Blank,
    Filled,
}

impl Op {
    fn of(kind: &Kind) -> &'static [Op] {
        match kind {
            Kind::Text => &[Op::Contains, Op::Begins, Op::Is, Op::IsNot, Op::NotContains, Op::Blank, Op::Filled],
            Kind::Number | Kind::Date => &[Op::Is, Op::After, Op::Before, Op::Between, Op::Blank, Op::Filled],
            Kind::Choice(_) => &[Op::OneOf],
        }
    }
    fn name(self, kind: &Kind) -> &'static str {
        let date = *kind == Kind::Date;
        match self {
            Op::Contains => "chứa",
            Op::NotContains => "không chứa",
            Op::Begins => "bắt đầu bằng",
            Op::Is if date => "đúng ngày",
            Op::Is => "là",
            Op::IsNot => "khác",
            Op::After if date => "từ ngày",
            Op::After => "từ",
            Op::Before if date => "đến ngày",
            Op::Before => "đến",
            Op::Between => "trong khoảng",
            Op::OneOf => "là một trong",
            Op::Blank => "để trống",
            Op::Filled => "có giá trị",
        }
    }
    fn takes(self) -> usize {
        match self {
            Op::Blank | Op::Filled => 0,
            Op::Between => 2,
            _ => 1,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Rule {
    op: Op,
    a: String,
    b: String,
    picks: Vec<String>,
}

/// Chọn "(Trống)" trong danh sách của cột kiểu lựa chọn.
const BLANK: &str = "(Trống)";

impl Rule {
    /// Đã điền đủ để áp dụng.
    fn ready(&self, kind: &Kind) -> bool {
        let filled = |s: &str| if *kind == Kind::Number { number(s).is_some() } else { !s.trim().is_empty() };
        match self.op {
            Op::OneOf => !self.picks.is_empty(),
            o => (o.takes() < 1 || filled(&self.a)) && (o.takes() < 2 || filled(&self.b)),
        }
    }
    /// Có chữ đã gõ mà không đọc được thành số.
    fn garbled(&self, kind: &Kind) -> bool {
        let bad = |s: &str| !s.trim().is_empty() && number(s).is_none();
        *kind == Kind::Number && ((self.op.takes() > 0 && bad(&self.a)) || (self.op.takes() > 1 && bad(&self.b)))
    }

    /// `words` là chữ của ô đã bỏ dấu, tính sẵn trong [`Cell`].
    fn hit(&self, v: &Val, words: &[String]) -> bool {
        match self.op {
            Op::Blank => return *v == Val::Empty,
            Op::Filled => return *v != Val::Empty,
            Op::OneOf => {
                return match v {
                    Val::Empty => self.picks.iter().any(|p| p == BLANK),
                    Val::Many(m) => m.iter().any(|x| self.picks.contains(x)),
                    Val::Text(t) => self.picks.contains(t),
                    _ => false,
                };
            }
            _ => {}
        }
        // So sánh có thứ tự: số theo giá trị, ngày theo chuỗi YYYY-MM-DD.
        let range = |cmp: &dyn Fn(&str) -> Option<Ordering>| match self.op {
            Op::Is => cmp(&self.a) == Some(Ordering::Equal),
            Op::After => cmp(&self.a).is_some_and(Ordering::is_ge),
            Op::Before => cmp(&self.a).is_some_and(Ordering::is_le),
            // Nhập ngược hai đầu vẫn hiểu là cùng một khoảng.
            Op::Between => match (cmp(&self.a), cmp(&self.b)) {
                (Some(a), Some(b)) => (a.is_ge() && b.is_le()) || (a.is_le() && b.is_ge()),
                _ => false,
            },
            _ => false,
        };
        match v {
            Val::Num(n) => range(&|x| n.partial_cmp(&number(x)?)),
            Val::Date(d) => range(&|x| Some(day(d).cmp(x.trim()))),
            _ => {
                let q = fold(self.a.trim());
                match self.op {
                    Op::Contains => words.iter().any(|w| w.contains(&q)),
                    Op::NotContains => !words.iter().any(|w| w.contains(&q)),
                    Op::Begins => words.iter().any(|w| w.starts_with(&q)),
                    Op::Is => words.contains(&q),
                    Op::IsNot => !words.contains(&q),
                    _ => false,
                }
            }
        }
    }

    fn say(&self, c: &Column) -> String {
        let show = |s: &str| if c.kind == Kind::Date { s.split('-').rev().collect::<Vec<_>>().join("/") } else { s.to_owned() };
        match self.op {
            Op::OneOf => format!("{}: {}", c.name, self.picks.join(", ")),
            Op::Between => format!("{} {} {} – {}", c.name, self.op.name(&c.kind), show(&self.a), show(&self.b)),
            o if o.takes() == 0 => format!("{} {}", c.name, o.name(&c.kind)),
            o => format!("{} {} {}", c.name, o.name(&c.kind), show(&self.a)),
        }
    }
}

/// Một ô đã tính sẵn chữ không dấu.
#[derive(Clone, PartialEq, Debug)]
struct Cell {
    val: Val,
    words: Vec<String>,
}

/// Một dòng kèm giá trị của mọi cột, theo đúng thứ tự cột khi gọi [`index`].
#[derive(Clone, PartialEq, Debug)]
pub struct Indexed<T> {
    row: T,
    cells: Vec<Cell>,
}

/// Đọc giá trị mọi ô một lần để lọc và sắp xếp nhiều lần.
pub fn index<T>(cols: &[Column], rows: Vec<T>, val: impl Fn(&T, &str) -> Val) -> Vec<Indexed<T>> {
    rows.into_iter()
        .map(|row| {
            let cells = cols
                .iter()
                .map(|c| {
                    let val = val(&row, &c.id);
                    Cell { words: val.words(), val }
                })
                .collect();
            Indexed { row, cells }
        })
        .collect()
}

/// Trạng thái lọc và sắp xếp của một bảng.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Grid {
    pub quick: String,
    /// (cột, giảm dần)
    pub sort: Option<(String, bool)>,
    rules: Vec<(String, Rule)>,
}

impl Grid {
    pub fn filtering(&self) -> bool {
        !self.quick.trim().is_empty() || !self.rules.is_empty()
    }
    /// Bỏ mọi điều kiện lọc, giữ cách sắp xếp.
    pub fn clear(&mut self) {
        self.quick.clear();
        self.rules.clear();
    }
    fn rule(&self, id: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.0 == id).map(|r| &r.1)
    }
    fn set(&mut self, id: &str, rule: Option<Rule>) {
        self.rules.retain(|r| r.0 != id);
        self.rules.extend(rule.map(|r| (id.to_owned(), r)));
    }

    /// Cột `id` có cho qua giá trị này không. Dùng để ẩn nhóm không thuộc điều kiện khi bảng được gom nhóm theo chính cột đó.
    pub fn allows(&self, id: &str, v: &Val) -> bool {
        self.rule(id).is_none_or(|r| r.hit(v, &v.words()))
    }

    /// Các điều kiện đang lọc, viết thành lời. Bỏ qua cột không còn trong bảng.
    pub fn describe(&self, cols: &[Column]) -> Vec<String> {
        let quick = Some(self.quick.trim()).filter(|q| !q.is_empty()).map(|q| format!("có chữ “{q}”"));
        quick.into_iter().chain(self.rules.iter().filter_map(|(id, r)| cols.iter().find(|c| c.id == *id).map(|c| r.say(c)))).collect()
    }

    /// Vị trí các dòng khớp mọi điều kiện, theo thứ tự cần hiện. Ô trống luôn nằm cuối;
    /// chưa chọn cột sắp xếp thì giữ thứ tự gốc.
    fn order<T>(&self, cols: &[Column], rows: &[Indexed<T>]) -> Vec<usize> {
        let q = fold(self.quick.trim());
        let at = |id: &str| cols.iter().position(|c| c.id == id);
        // Cột đã bị xóa khỏi bảng thì bỏ qua điều kiện của nó.
        let rules: Vec<(usize, &Rule)> = self.rules.iter().filter_map(|(id, r)| Some((at(id)?, r))).collect();
        let mut out: Vec<usize> = (0..rows.len())
            .filter(|i| {
                let cells = &rows[*i].cells;
                (q.is_empty() || cells.iter().zip(cols).any(|(x, c)| c.quick && x.words.iter().any(|w| w.contains(&q)))) && rules.iter().all(|(c, r)| r.hit(&cells[*c].val, &cells[*c].words))
            })
            .collect();
        if let Some((col, desc)) = self.sort.as_ref().and_then(|(id, desc)| Some((at(id)?, *desc))) {
            // Cột lựa chọn xếp theo thứ tự các lựa chọn (danh sách trên bảng, vai trò…), không theo chữ cái.
            let place = |v: &Val| match (&cols[col].kind, v) {
                (Kind::Choice(all), Val::Text(t)) => all.iter().position(|x| x == t),
                (Kind::Choice(all), Val::Many(m)) => m.iter().filter_map(|t| all.iter().position(|x| x == t)).min(),
                _ => None,
            }
            .unwrap_or(usize::MAX);
            let places: Vec<usize> = rows.iter().map(|r| place(&r.cells[col].val)).collect();
            out.sort_by(|a, b| {
                let (x, y) = (&rows[*a].cells[col], &rows[*b].cells[col]);
                let o = match (&x.val, &y.val) {
                    (Val::Empty, Val::Empty) => return Ordering::Equal,
                    (Val::Empty, _) => return Ordering::Greater,
                    (_, Val::Empty) => return Ordering::Less,
                    (Val::Num(a), Val::Num(b)) => a.total_cmp(b),
                    (Val::Date(a), Val::Date(b)) => a.cmp(b),
                    _ => places[*a].cmp(&places[*b]).then_with(|| x.words.cmp(&y.words)),
                };
                if desc { o.reverse() } else { o }
            });
        }
        out
    }

    /// Lọc rồi sắp xếp.
    pub fn apply<T>(&self, cols: &[Column], rows: Vec<T>, val: impl Fn(&T, &str) -> Val) -> Vec<T> {
        let rows = index(cols, rows, val);
        let order = self.order(cols, &rows);
        let mut rows: Vec<Option<T>> = rows.into_iter().map(|r| Some(r.row)).collect();
        order.into_iter().filter_map(|i| rows[i].take()).collect()
    }

    /// Như [`Grid::apply`] trên dữ liệu đã tính sẵn bằng [`index`] với cùng `cols`.
    pub fn select<T: Clone>(&self, cols: &[Column], rows: &[Indexed<T>]) -> Vec<T> {
        self.order(cols, rows).into_iter().map(|i| rows[i].row.clone()).collect()
    }
}

const NARROWEST: u32 = 56;
const WIDEST: u32 = 800;

/// Cách bày cột do người dùng chọn, nhớ trong trình duyệt.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    order: Vec<String>,
    hidden: Vec<String>,
    widths: BTreeMap<String, u32>,
}

impl Layout {
    /// Mọi cột theo thứ tự đang chọn: cột khóa đứng đầu; cột mới thêm vào bảng đứng ngay sau cột liền trước nó trong thứ tự gốc.
    fn arrange<'a>(&self, cols: &'a [Column]) -> Vec<&'a Column> {
        let free: Vec<&Column> = cols.iter().filter(|c| !c.locked).collect();
        let mut out: Vec<&Column> = self.order.iter().filter_map(|id| free.iter().find(|c| c.id == *id).copied()).collect();
        for (i, c) in free.iter().enumerate() {
            if !out.iter().any(|x| x.id == c.id) {
                let at = i.checked_sub(1).and_then(|p| out.iter().position(|x| x.id == free[p].id)).map_or(0, |p| p + 1);
                out.insert(at, c);
            }
        }
        cols.iter().filter(|c| c.locked).chain(out).collect()
    }
    pub fn shows(&self, c: &Column) -> bool {
        c.locked || !self.hidden.contains(&c.id)
    }
    /// Các cột đang hiện, theo thứ tự đang chọn.
    pub fn visible(&self, cols: &[Column]) -> Vec<Column> {
        self.arrange(cols).into_iter().filter(|c| self.shows(c)).cloned().collect()
    }
    pub fn width(&self, c: &Column) -> u32 {
        self.widths.get(&c.id).copied().unwrap_or(c.width).clamp(NARROWEST, WIDEST)
    }
    fn resize(&mut self, id: &str, px: u32) {
        self.widths.insert(id.to_owned(), px.clamp(NARROWEST, WIDEST));
    }
    fn toggle(&mut self, id: &str) {
        match self.hidden.iter().position(|x| x == id) {
            Some(i) => {
                self.hidden.remove(i);
            }
            None => self.hidden.push(id.to_owned()),
        }
    }
    /// Đưa cột `id` tới vị trí `to` trong các cột không khóa.
    fn place(&mut self, cols: &[Column], id: &str, to: usize) {
        let mut ids: Vec<String> = self.arrange(cols).into_iter().filter(|c| !c.locked).map(|c| c.id.clone()).collect();
        let Some(from) = ids.iter().position(|x| x == id) else { return };
        let moved = ids.remove(from);
        ids.insert(to.min(ids.len()), moved);
        self.order = ids;
    }
}

/// Bảng dài hơn mức này thì chờ người dùng ngừng gõ một nhịp rồi mới lọc.
const LONG: usize = 100;

/// Ô lọc nhanh, các điều kiện đang áp dụng và số dòng. Đặt ngay trên bảng.
#[component]
pub fn GridBar(grid: Signal<Grid>, cols: Vec<Column>, shown: usize, total: usize, #[props(default)] children: Element) -> Element {
    // Chữ đang gõ mà chưa áp dụng.
    let mut draft = use_signal(|| None::<String>);
    let mut seq = use_signal(|| 0u32);
    let mut typed = move |text: String| {
        if total <= LONG {
            grid.write().quick = text;
            return;
        }
        draft.set(Some(text));
        let n = *seq.peek() + 1;
        seq.set(n);
        spawn(async move {
            TimeoutFuture::new(180).await;
            if *seq.peek() == n && let Some(t) = draft.take() {
                grid.write().quick = t;
            }
        });
    };
    let g = grid.read();
    let text = draft.read().clone().unwrap_or_else(|| g.quick.clone());
    rsx! {
        div { class: "grid-bar",
            div { class: "grid-quick",
                lucide::Search { size: "15px" }
                input { r#type: "text", placeholder: "Lọc nhanh trong bảng", aria_label: "Lọc nhanh trong bảng", value: "{text}", oninput: move |e| typed(e.value()),
                    onkeydown: move |e| if e.key() == Key::Escape && (draft.peek().is_some() || !grid.peek().quick.is_empty()) {
                        e.stop_propagation();
                        draft.set(None);
                        grid.write().quick.clear();
                    },
                }
            }
            for (id , r) in g.rules.iter().cloned() {
                if let Some(c) = cols.iter().find(|c| c.id == id) {
                    button { key: "{id}", r#type: "button", class: "grid-chip", title: "Bỏ điều kiện này", onclick: move |_| grid.write().set(&id, None),
                        span { class: "truncate", {r.say(c)} }
                        lucide::X { size: "13px" }
                    }
                }
            }
            if g.filtering() {
                button { r#type: "button", class: "link", onclick: move |_| { draft.set(None); grid.write().clear(); }, "Bỏ lọc" }
            }
            span { class: "muted num grid-count", role: "status", if g.filtering() { "{shown}/{total} dòng" } else { "{total} dòng" } }
            {children}
        }
    }
}

/// Không dòng nào khớp điều kiện. Đặt ngay dưới bảng để tiêu đề cột vẫn còn đó mà sửa điều kiện.
#[component]
pub fn NoRows(grid: Signal<Grid>) -> Element {
    rsx! {
        div { class: "grid-none",
            p { "Không có dòng nào khớp điều kiện lọc." }
            button { r#type: "button", class: "btn-line", onclick: move |_| grid.write().clear(), "Bỏ lọc" }
        }
    }
}

/// Cách bày cột của một bảng, nhớ trong trình duyệt theo `key`.
pub fn use_layout(key: String) -> Signal<Layout> {
    let layout = use_signal(|| pref(&key).and_then(|s| serde_json::from_str::<Layout>(&s).ok()).unwrap_or_default());
    use_effect(move || {
        let text = serde_json::to_string(&*layout.read()).unwrap_or_default();
        if pref(&key).is_some_and(|old| old != text) || (pref(&key).is_none() && *layout.read() != Layout::default()) {
            set_pref(&key, &text);
        }
    });
    layout
}

fn grip_id(col: &str) -> String {
    format!("grid-grip-{col}")
}

/// Bảng, ô tiêu đề và phần tử `<col>` của một cột, tìm từ tay kéo của nó.
fn column_parts(col: &str) -> Option<(web_sys::Element, web_sys::Element, web_sys::Element)> {
    let grip = web_sys::window()?.document()?.get_element_by_id(&grip_id(col))?;
    let (table, th) = (grip.closest("table").ok()??, grip.closest("th").ok()??);
    let row = th.parent_element()?.query_selector_all(":scope > *").ok()?;
    let i = (0..row.length()).position(|i| row.item(i).is_some_and(|n| th.is_same_node(Some(&n))))?;
    let c = table.query_selector(&format!("colgroup > col:nth-child({})", i + 1)).ok()??;
    Some((table, th, c))
}

/// Độ rộng vừa khít nội dung: tạm để trình duyệt tự dàn bảng rồi đo. Diễn ra trong một nhịp nên không thấy nháy.
fn fitted(col: &str) -> Option<u32> {
    let (table, th, _) = column_parts(col)?;
    let cols = table.query_selector_all("colgroup > col").ok()?;
    let all: Vec<web_sys::Element> = (0..cols.length()).filter_map(|i| cols.item(i)?.dyn_into().ok()).chain([table.clone()]).collect();
    let old: Vec<Option<String>> = all.iter().map(|e| e.get_attribute("style")).collect();
    for e in &all {
        let _ = e.remove_attribute("style");
    }
    let _ = table.set_attribute("style", "table-layout: auto; width: max-content; min-width: 0");
    let px = th.get_bounding_client_rect().width();
    for (e, s) in all.iter().zip(old) {
        let _ = match s {
            Some(s) => e.set_attribute("style", &s),
            None => e.remove_attribute("style"),
        };
    }
    Some((px.ceil() as u32 + 2).min(600))
}

fn fit(mut layout: Signal<Layout>, col: &str) {
    if let Some(px) = fitted(col) {
        layout.write().resize(col, px);
    }
}

/// Tay kéo ở mép phải ô tiêu đề. Trong lúc kéo chỉ sửa thẳng `<col>`, thả ra mới ghi vào [`Layout`],
/// nên bảng dài không phải vẽ lại theo từng nhịp chuột. Bàn phím dùng các nút độ rộng trong bảng nổi của cột.
#[component]
fn Grip(layout: Signal<Layout>, col: Column) -> Element {
    // (vị trí chuột lúc bấm, độ rộng ban đầu, độ rộng hiện tại)
    let mut drag = use_signal(|| None::<(f64, f64, f64)>);
    let id = use_signal(|| col.id.clone());
    let paint = move |px: f64| {
        if let Some((_, _, c)) = column_parts(&id.peek()) {
            let _ = c.set_attribute("style", &format!("width: {px}px"));
        }
    };
    rsx! {
        span {
            class: "grid-grip", id: grip_id(&col.id), aria_hidden: true, title: "Kéo để đổi độ rộng, bấm đúp để vừa nội dung", "data-on": drag.read().is_some(),
            onpointerdown: move |e| {
                e.prevent_default();
                e.stop_propagation();
                if let Some((_, th, _)) = column_parts(&id.peek()) {
                    let px = th.get_bounding_client_rect().width();
                    if let Some(g) = th.query_selector(".grid-grip").ok().flatten() {
                        let _ = g.set_pointer_capture(e.pointer_id());
                    }
                    drag.set(Some((e.client_coordinates().x, px, px)));
                }
            },
            onpointermove: move |e| {
                let Some((x, from, _)) = *drag.peek() else { return };
                let px = (from + e.client_coordinates().x - x).clamp(NARROWEST as f64, WIDEST as f64);
                paint(px);
                drag.set(Some((x, from, px)));
            },
            onpointerup: move |_| {
                if let Some((_, from, px)) = drag.take()
                    && (px - from).abs() >= 1.0
                {
                    layout.write().resize(&id.peek(), px.round() as u32);
                }
            },
            onpointercancel: move |_| if let Some((_, from, _)) = drag.take() { paint(from) },
            ondoubleclick: move |e| {
                e.stop_propagation();
                fit(layout, &id.peek());
            },
        }
    }
}

/// Nút "Cột": chọn cột hiện, đổi thứ tự bằng nút lên xuống hoặc kéo thả, đặt lại như ban đầu.
#[component]
pub fn ColumnPicker(layout: Signal<Layout>, cols: Vec<Column>) -> Element {
    let hidden = cols.iter().filter(|c| !layout.read().shows(c)).count();
    rsx! {
        Pop { class: "btn-line", title: "Cột hiển thị", trigger: rsx! {
                lucide::Columns3 { size: "16px" }
                "Cột"
                if hidden > 0 { span { class: "muted num", "ẩn {hidden}" } }
            },
            ColumnList { layout, cols }
        }
    }
}

#[component]
fn ColumnList(layout: Signal<Layout>, cols: Vec<Column>) -> Element {
    let mut drag = use_signal(|| None::<String>);
    let cols = use_signal(|| cols);
    let l = layout.read();
    let all: Vec<Column> = l.arrange(&cols.read()).into_iter().cloned().collect();
    let locked = all.iter().filter(|c| c.locked).map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
    let free: Vec<(Column, bool)> = all.into_iter().filter(|c| !c.locked).map(|c| (c.clone(), l.shows(&c))).collect();
    let last = free.len().saturating_sub(1);
    let mut place = move |id: &str, to: usize| layout.write().place(&cols.peek(), id, to);
    rsx! {
        p { class: "muted grid-note", "Luôn hiện và đứng đầu: {locked}." }
        ul { class: "grid-cols",
            for (i , (c , on)) in free.into_iter().enumerate() {
                li { key: "{c.id}", draggable: true, "data-dragging": drag.read().as_ref() == Some(&c.id),
                    ondragstart: {
                        let id = c.id.clone();
                        move |e: DragEvent| {
                            e.stop_propagation();
                            let _ = e.data_transfer().set_data("text/plain", &id);
                            drag.set(Some(id.clone()));
                        }
                    },
                    ondragover: {
                        let id = c.id.clone();
                        move |e: DragEvent| {
                            let Some(from) = drag.peek().clone() else { return };
                            e.prevent_default();
                            if from != id {
                                place(&from, i);
                            }
                        }
                    },
                    ondrop: move |e| e.prevent_default(),
                    ondragend: move |_| drag.set(None),
                    span { class: "grid-drag", aria_hidden: true, lucide::GripVertical { size: "15px" } }
                    label { class: "check grow",
                        input { r#type: "checkbox", checked: on, onchange: { let id = c.id.clone(); move |_| layout.write().toggle(&id) } }
                        span { class: "truncate", "{c.name}" }
                    }
                    IconButton { class: "small", label: "Đưa {c.name} lên trước", disabled: i == 0, onclick: { let id = c.id.clone(); move |_| place(&id, i - 1) }, lucide::ArrowUp { size: "15px" } }
                    IconButton { class: "small", label: "Đưa {c.name} ra sau", disabled: i == last, onclick: { let id = c.id.clone(); move |_| place(&id, i + 1) }, lucide::ArrowDown { size: "15px" } }
                }
            }
        }
        button { r#type: "button", class: "btn-line grid-reset", disabled: *l == Layout::default(), onclick: move |_| layout.set(Layout::default()),
            lucide::RotateCcw { size: "15px" }
            "Đặt lại cột và độ rộng"
        }
    }
}

/// Ô tiêu đề `<th>`: bấm để sắp xếp hoặc lọc cột. Có `layout` thì kéo được mép phải để đổi độ rộng.
#[component]
pub fn HeadCell(grid: Signal<Grid>, col: Column, #[props(default)] layout: Option<Signal<Layout>>) -> Element {
    let sort = grid.read().sort.as_ref().filter(|s| s.0 == col.id).map(|s| s.1);
    rsx! {
        th { class: "{col.class}", scope: "col", aria_sort: match sort { Some(true) => "descending", Some(false) => "ascending", None => "none" },
            HeadButton { grid, col: col.clone(), layout }
            if let Some(layout) = layout {
                Grip { key: "{col.id}", layout, col: col.clone() }
            }
        }
    }
}

/// Nút sắp xếp và lọc của một cột. Dùng riêng khi cột không có mặt trong bảng, ví dụ cột đang được gom nhóm.
#[component]
pub fn HeadButton(grid: Signal<Grid>, col: Column, #[props(default)] layout: Option<Signal<Layout>>) -> Element {
    let g = grid.read();
    let sort = g.sort.as_ref().filter(|s| s.0 == col.id).map(|s| s.1);
    let on = g.rule(&col.id).is_some();
    rsx! {
        Pop { class: if on { "grid-head on" } else { "grid-head" }, title: "{col.name}", width: "md",
            trigger: rsx! {
                span { "{col.name}" }
                match sort {
                    Some(true) => rsx! { lucide::ArrowDown { size: "13px" } },
                    Some(false) => rsx! { lucide::ArrowUp { size: "13px" } },
                    None => rsx! {},
                }
                if on { lucide::ListFilter { size: "13px" } } else { span { class: "grid-hint", lucide::ChevronDown { size: "13px" } } }
                if on { span { class: "sr", "đang lọc" } }
            },
            HeadPanel { grid, col: col.clone(), layout }
        }
    }
}

#[component]
fn HeadPanel(grid: Signal<Grid>, col: Column, layout: Option<Signal<Layout>>) -> Element {
    let pop = use_context::<PopCtl>();
    let ops = Op::of(&col.kind);
    let old = grid.peek().rule(&col.id).cloned();
    let mut rule = use_signal(|| old.clone().unwrap_or(Rule { op: ops[0], a: String::new(), b: String::new(), picks: vec![] }));
    let mut find = use_signal(String::new);
    let (up, down) = match col.kind {
        Kind::Number => ("Nhỏ đến lớn", "Lớn đến nhỏ"),
        Kind::Date => ("Cũ đến mới", "Mới đến cũ"),
        Kind::Choice(_) => ("Xuôi thứ tự", "Ngược thứ tự"),
        _ => ("A đến Z", "Z đến A"),
    };
    let sorted = grid.read().sort.as_ref().filter(|s| s.0 == col.id).map(|s| s.1);
    let r = rule.read().clone();
    let (ready, garbled) = (r.ready(&col.kind), r.garbled(&col.kind));
    let kind = col.kind.clone();
    let id = col.id.clone();
    let (id2, id3) = (id.clone(), id.clone());
    let pop2 = pop.clone();
    rsx! {
        div { class: "grid-sort", role: "group", aria_label: "Sắp xếp",
            for (desc , name) in [(false, up), (true, down)] {
                MenuItem { key: "{name}",
                    onclick: { let id = id.clone(); move |_| {
                        // Bấm lại cách đang dùng thì bỏ sắp xếp.
                        let next = Some((id.clone(), desc)).filter(|n| grid.peek().sort.as_ref() != Some(n));
                        grid.write().sort = next;
                    } },
                    if desc { lucide::ArrowDown { size: "15px" } } else { lucide::ArrowUp { size: "15px" } }
                    span { class: "grow", "{name}" }
                    if sorted == Some(desc) { lucide::Check { size: "15px" } }
                }
            }
        }
        form { class: "stack-sm",
            onsubmit: move |e| {
                e.prevent_default();
                let r = rule.peek().clone();
                if !r.garbled(&kind) {
                    grid.write().set(&id2, Some(r).filter(|r| r.ready(&kind)));
                    pop.close();
                }
            },
            if let Kind::Choice(all) = &col.kind {
                if all.len() > 8 {
                    input { class: "input", placeholder: "Tìm lựa chọn", aria_label: "Tìm lựa chọn", value: "{find}", oninput: move |e| find.set(e.value()) }
                }
                fieldset { class: "checks grid-picks",
                    legend { class: "sr", "Chọn giá trị cần hiện" }
                    for v in all.iter().cloned().chain([BLANK.to_owned()]).filter(|v| fold(v).contains(&fold(find.read().trim()))) {
                        label { key: "{v}", class: "check",
                            input { r#type: "checkbox", checked: r.picks.contains(&v),
                                onchange: { let v = v.clone(); move |_| {
                                    let mut w = rule.write();
                                    match w.picks.iter().position(|p| *p == v) { Some(i) => { w.picks.remove(i); } None => w.picks.push(v.clone()) }
                                } },
                            }
                            span { class: "truncate", "{v}" }
                        }
                    }
                }
            } else {
                select { class: "select", aria_label: "Điều kiện lọc cột {col.name}",
                    onchange: move |e| if let Some(o) = e.value().parse::<usize>().ok().and_then(|i| ops.get(i)) { rule.write().op = *o },
                    for (i , o) in ops.iter().enumerate() { option { key: "{i}", value: "{i}", selected: *o == r.op, {o.name(&col.kind)} } }
                }
                if col.kind == Kind::Date {
                    if r.op.takes() > 0 {
                        DateInput { value: r.a.clone(), autofocus: true, label: if r.op.takes() > 1 { "Từ ngày" } else { "Ngày" }, onchange: move |v| rule.write().a = v }
                    }
                    if r.op.takes() > 1 {
                        DateInput { value: r.b.clone(), label: "Đến ngày", onchange: move |v| rule.write().b = v }
                    }
                } else {
                    if r.op.takes() > 0 {
                        input { class: "input", r#type: "text", inputmode: if col.kind == Kind::Number { "decimal" }, aria_label: if r.op.takes() > 1 { "Từ" } else { "Giá trị" }, value: "{r.a}", oninput: move |e| rule.write().a = e.value(),
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        }
                    }
                    if r.op.takes() > 1 {
                        input { class: "input", r#type: "text", inputmode: if col.kind == Kind::Number { "decimal" }, aria_label: "Đến", value: "{r.b}", oninput: move |e| rule.write().b = e.value() }
                    }
                }
                if garbled {
                    p { class: "grid-bad", role: "status", "Hãy nhập một số, ví dụ 12 hoặc 1,5." }
                }
            }
            div { class: "row",
                Button { r#type: "submit", size: ButtonSize::Sm, disabled: garbled || (!ready && old.is_none() && col.kind != Kind::Date), "Áp dụng" }
                Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Outline, disabled: old.is_none(), onclick: move |_| { grid.write().set(&id3, None); pop2.close(); }, "Xóa lọc" }
            }
        }
        if let Some(mut layout) = layout {
            {
                let (id, id2, id3) = (col.id.clone(), col.id.clone(), col.id.clone());
                let px = layout.read().width(&col);
                let mut by = move |id: &str, px: u32| layout.write().resize(id, px);
                let mut by2 = by;
                rsx! {
                    div { class: "grid-size", role: "group", aria_label: "Độ rộng cột",
                        span { class: "muted grow", "Độ rộng" }
                        IconButton { class: "small", label: "Hẹp hơn", disabled: px <= NARROWEST, onclick: { let id = id.clone(); move |_| by(&id, px.saturating_sub(24)) }, lucide::Minus { size: "15px" } }
                        IconButton { class: "small", label: "Rộng hơn", disabled: px >= WIDEST, onclick: move |_| by2(&id, px + 24), lucide::Plus { size: "15px" } }
                        button { r#type: "button", class: "btn-line", onclick: move |_| fit(layout, &id2), "Vừa nội dung" }
                    }
                    if !col.locked {
                        MenuItem { onclick: move |_| layout.write().toggle(&id3), lucide::EyeOff { size: "15px" } "Ẩn cột này" }
                    }
                }
            }
        }
    }
}

// Chạy bằng cách tách phần logic (trước [`GridBar`]) ra một tệp riêng, vì đây là crate nhị phân cho trình duyệt.
#[cfg(test)]
mod tests {
    use super::*;

    fn rule(op: Op, a: &str, b: &str) -> Rule {
        Rule { op, a: a.into(), b: b.into(), picks: vec![] }
    }
    fn picks(p: &[&str]) -> Rule {
        Rule { op: Op::OneOf, a: String::new(), b: String::new(), picks: p.iter().map(|s| s.to_string()).collect() }
    }
    fn hit(r: &Rule, v: Val) -> bool {
        r.hit(&v, &v.words())
    }
    fn many(v: &[&str]) -> Val {
        Val::many(v.iter().map(|s| s.to_string()).collect())
    }

    #[test]
    fn text_ignores_accents_and_case() {
        let v = || Val::text("Rà soát Hợp đồng");
        assert!(hit(&rule(Op::Contains, " hop dong ", ""), v()));
        assert!(!hit(&rule(Op::NotContains, "HỢP", ""), v()));
        assert!(hit(&rule(Op::Begins, "ra soat", ""), v()));
        assert!(!hit(&rule(Op::Begins, "soat", ""), v()));
        assert!(hit(&rule(Op::Is, "ra soat hop dong", ""), v()));
        assert!(!hit(&rule(Op::IsNot, "ra soat hop dong", ""), v()));
    }

    #[test]
    fn blank_cells() {
        assert_eq!(Val::text("  "), Val::Empty);
        assert!(hit(&rule(Op::Blank, "", ""), Val::Empty) && !hit(&rule(Op::Filled, "", ""), Val::Empty));
        assert!(!hit(&rule(Op::Contains, "a", ""), Val::Empty));
        assert!(hit(&rule(Op::NotContains, "a", ""), Val::Empty) && hit(&rule(Op::IsNot, "a", ""), Val::Empty));
        assert!(!hit(&rule(Op::Before, "5", ""), Val::Empty));
    }

    #[test]
    fn numbers() {
        assert!(hit(&rule(Op::Is, "1,5", ""), Val::Num(1.5)));
        assert!(hit(&rule(Op::Is, "0", ""), Val::Num(-0.0)));
        assert!(hit(&rule(Op::After, "10", ""), Val::Num(10.0)) && !hit(&rule(Op::After, "10", ""), Val::Num(9.0)));
        assert!(hit(&rule(Op::Before, "10", ""), Val::Num(10.0)) && !hit(&rule(Op::Before, "10", ""), Val::Num(11.0)));
        for (a, b) in [("2", "10"), ("10", "2")] {
            assert!(hit(&rule(Op::Between, a, b), Val::Num(2.0)) && hit(&rule(Op::Between, a, b), Val::Num(10.0)));
            assert!(!hit(&rule(Op::Between, a, b), Val::Num(1.0)) && !hit(&rule(Op::Between, a, b), Val::Num(11.0)));
        }
    }

    #[test]
    fn dates_compare_by_day() {
        let v = || Val::date(Some("2026-12-25T09:30"));
        assert!(hit(&rule(Op::Is, "2026-12-25", ""), v()));
        assert!(hit(&rule(Op::After, "2026-12-25", ""), v()) && hit(&rule(Op::Before, "2026-12-25", ""), v()));
        assert!(!hit(&rule(Op::Before, "2026-12-24", ""), v()));
        assert!(hit(&rule(Op::Between, "2026-12-01", "2026-12-31"), v()));
        assert_eq!(v().words(), ["25/12/2026"]);
    }

    #[test]
    fn choices() {
        assert!(hit(&picks(&["Gấp"]), many(&["Khách", "Gấp"])) && !hit(&picks(&["Gấp"]), many(&["Khách"])));
        assert!(hit(&picks(&[BLANK, "Gấp"]), Val::Empty) && !hit(&picks(&["Gấp"]), Val::Empty));
        // Chọn đúng giá trị, không bỏ dấu: "Mai" khác "Mãi".
        assert!(!hit(&picks(&["Mai"]), Val::text("Mãi")));
    }

    #[test]
    fn unfinished_rules_are_not_ready() {
        assert!(!rule(Op::Contains, " ", "").ready(&Kind::Text) && rule(Op::Blank, "", "").ready(&Kind::Text));
        assert!(!rule(Op::Between, "1", "").ready(&Kind::Number) && rule(Op::Between, "1", "2").ready(&Kind::Number));
        assert!(rule(Op::Is, "abc", "").garbled(&Kind::Number) && !rule(Op::Is, "abc", "").garbled(&Kind::Text));
        assert!(!rule(Op::Blank, "abc", "").garbled(&Kind::Number));
        assert!(!picks(&[]).ready(&Kind::Choice(vec![])));
    }

    type Row = (&'static str, Option<f64>, &'static str);
    fn cols() -> Vec<Column> {
        vec![
            Column::new("name", "Tên", Kind::Text),
            Column::new("n", "Số", Kind::Number),
            Column::new("list", "Danh sách", Kind::Choice(vec!["Cần làm".into(), "Đang làm".into(), "Xong".into()])).no_quick(),
        ]
    }
    fn val(r: &Row, c: &str) -> Val {
        match c {
            "name" => Val::text(r.0),
            "n" => r.1.map_or(Val::Empty, Val::Num),
            _ => Val::text(r.2),
        }
    }
    const ROWS: [Row; 4] = [("Ánh", Some(3.0), "Xong"), ("bình", None, "Cần làm"), ("An", Some(10.0), "Đang làm"), ("Cúc", Some(3.0), "Cần làm")];
    fn names(g: &Grid) -> Vec<&'static str> {
        let out: Vec<&str> = g.apply(&cols(), ROWS.to_vec(), val).iter().map(|r| r.0).collect();
        let again: Vec<&str> = g.select(&cols(), &index(&cols(), ROWS.to_vec(), val)).iter().map(|r| r.0).collect();
        assert_eq!(out, again);
        out
    }
    fn sorted(id: &str, desc: bool) -> Grid {
        Grid { sort: Some((id.into(), desc)), ..Grid::default() }
    }

    #[test]
    fn sorting() {
        assert_eq!(names(&Grid::default()), ["Ánh", "bình", "An", "Cúc"]);
        assert_eq!(names(&sorted("name", false)), ["An", "Ánh", "bình", "Cúc"]);
        // Ô trống nằm cuối ở cả hai chiều; giá trị bằng nhau giữ thứ tự gốc.
        assert_eq!(names(&sorted("n", false)), ["Ánh", "Cúc", "An", "bình"]);
        assert_eq!(names(&sorted("n", true)), ["An", "Ánh", "Cúc", "bình"]);
        // Cột lựa chọn theo thứ tự lựa chọn.
        assert_eq!(names(&sorted("list", false)), ["bình", "Cúc", "An", "Ánh"]);
        assert_eq!(names(&sorted("đã xóa", true)), ["Ánh", "bình", "An", "Cúc"]);
    }

    #[test]
    fn layout() {
        let ids = |v: Vec<Column>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
        let col = |id: &str| Column::new(id, id, Kind::Text);
        let cols = vec![col("số").lock(), col("tên").lock(), col("a"), col("b").width(200), col("c")];
        let mut l = Layout::default();
        assert_eq!(ids(l.visible(&cols)), ["số", "tên", "a", "b", "c"]);
        l.place(&cols, "c", 0);
        assert_eq!(ids(l.visible(&cols)), ["số", "tên", "c", "a", "b"]);
        l.place(&cols, "c", 99);
        l.place(&cols, "số", 2);
        assert_eq!(ids(l.visible(&cols)), ["số", "tên", "a", "b", "c"]);
        l.toggle("b");
        l.toggle("tên"); // cột khóa thì không ẩn được
        assert_eq!(ids(l.visible(&cols)), ["số", "tên", "a", "c"]);
        // Trường mới đứng sau cột liền trước nó; cột đã xóa bị bỏ qua.
        l.place(&cols, "a", 2);
        let more = vec![col("số").lock(), col("tên").lock(), col("a"), col("mới"), col("c")];
        assert_eq!(ids(l.visible(&more)), ["số", "tên", "c", "a", "mới"]);
        assert_eq!(l.width(&cols[3]), 200);
        l.resize("b", 5);
        assert_eq!(l.width(&cols[3]), NARROWEST);
    }

    #[test]
    fn filtering() {
        let mut g = Grid { quick: "ÁN".into(), ..Grid::default() };
        assert_eq!(names(&g), ["Ánh", "An"]);
        g.quick = "dang".into(); // chỉ có ở cột không tham gia lọc nhanh
        assert!(names(&g).is_empty());
        g.clear();
        g.set("list", Some(picks(&["Cần làm", "Đang làm"])));
        g.set("n", Some(rule(Op::Filled, "", "")));
        g.set("đã xóa", Some(rule(Op::Is, "x", "")));
        assert_eq!(names(&g), ["An", "Cúc"]);
        assert_eq!(g.describe(&cols()), ["Danh sách: Cần làm, Đang làm", "Số có giá trị"]);
        assert!(g.allows("list", &Val::text("Cần làm")) && !g.allows("list", &Val::text("Xong")) && g.allows("name", &Val::Empty));
        g.set("n", None);
        assert_eq!(names(&g), ["bình", "An", "Cúc"]);
    }
}
