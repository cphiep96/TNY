//! Chế độ xem lịch theo tháng và tuần; trên điện thoại hiện dạng lịch trình theo ngày.

use super::{
    BoardCtx, labels_of,
    table::{CardRows, default_time, set_dates},
    use_board,
};
use crate::{
    components::button::{Button, ButtonSize},
    dates::DateInput,
    time::{self, Due},
    ui::{Empty, IconButton, Pop, PopCtl},
};
use chrono::{Datelike, Duration, Months, NaiveDate};
use dioxus::html::point_interaction::InteractionLocation;
use dioxus::prelude::*;
use dioxus_icons::lucide;
use std::{collections::BTreeMap, rc::Rc};
use tny_shared::*;
use wasm_bindgen::{JsCast, closure::Closure};

const LONG_DAYS: [&str; 7] = ["Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy", "Chủ Nhật"];
/// Số thẻ tối đa trong một ô ngày của lịch tháng.
const FIT: usize = 4;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Month,
    Week,
}

#[derive(Clone, Copy)]
struct Cal {
    /// Id thẻ đang kéo.
    drag: Signal<Option<String>>,
    /// Ngày đang nằm dưới con trỏ khi kéo.
    over: Signal<Option<NaiveDate>>,
    /// Danh sách chọn lần trước khi thêm thẻ.
    list: Signal<String>,
}

fn long_day(d: NaiveDate) -> String {
    format!("{} {}", LONG_DAYS[d.weekday().num_days_from_monday() as usize], d.format("%d/%m/%Y"))
}

fn day_of(s: &Option<String>) -> Option<NaiveDate> {
    s.as_deref().and_then(time::parse).map(|d| d.date())
}

/// Màn hình hẹp, theo dõi cả khi xoay máy hoặc đổi cỡ cửa sổ.
pub(super) fn use_narrow() -> Signal<bool> {
    let query = || web_sys::window()?.match_media("(max-width: 720px)").ok()?;
    let narrow = use_signal(|| query().is_some_and(|m| m.matches()));
    let watch = use_hook(|| {
        let mq = query()?;
        let (rt, scope, m) = (dioxus::core::Runtime::current(), dioxus::core::current_scope_id(), mq.clone());
        let mut narrow = narrow;
        let on = Closure::<dyn FnMut()>::new(move || rt.in_scope(scope, || narrow.set(m.matches())));
        mq.set_onchange(Some(on.as_ref().unchecked_ref()));
        Some(Rc::new((mq, on)))
    });
    use_drop(move || {
        if let Some(w) = &watch {
            w.0.set_onchange(None);
        }
    });
    narrow
}

/// Ô ngày chứa điểm (x, y) trên màn hình.
fn day_at(x: f64, y: f64) -> Option<NaiveDate> {
    let nodes = web_sys::window()?.document()?.query_selector_all("[data-day]").ok()?;
    (0..nodes.length()).filter_map(|i| nodes.item(i)?.dyn_into::<web_sys::Element>().ok()).find_map(|el| {
        let r = el.get_bounding_client_rect();
        (x >= r.left() && x < r.right() && y >= r.top() && y < r.bottom()).then(|| el.get_attribute("data-day")?.parse().ok()).flatten()
    })
}

/// Chuyển hạn chót sang ngày khác, giữ nguyên giờ.
fn move_due(ctx: BoardCtx, id: &str, day: NaiveDate) {
    let b = ctx.get();
    let Some(c) = b.cards.iter().find(|c| c.id == id) else { return };
    let old = c.due.as_deref().and_then(time::parse);
    let new = day.and_time(old.map_or(default_time(), |d| d.time()));
    if old == Some(new) {
        return;
    }
    // Hạn mới sớm hơn ngày bắt đầu thì dời ngày bắt đầu theo, giữ nguyên độ dài.
    let start = c.start.as_deref().and_then(time::parse).filter(|s| *s > new).map(|s| old.map_or(new, |o| (s + (new - o)).min(new)));
    set_dates(ctx, id, start.map(|s| Some(time::fmt(s))), Some(Some(time::fmt(new))));
}

#[component]
pub fn CalendarView() -> Element {
    let ctx = use_board();
    let narrow = use_narrow();
    let mut mode = use_signal(|| Mode::Month);
    let mut cursor = use_signal(time::today);
    let mut side = use_signal(|| true);
    let mut cal = use_context_provider(|| Cal { drag: Signal::new(None), over: Signal::new(None), list: Signal::new(String::new()) });

    let b = ctx.get();
    let can_edit = b.can_edit();
    let today = time::today();
    let cards = ctx.visible_cards();

    // Khoảng ngày của kỳ đang xem, và các ngày thực sự vẽ (lịch tháng vẽ trọn tuần).
    let first = match mode() {
        Mode::Month => cursor().with_day(1).unwrap_or(cursor()),
        Mode::Week => time::monday(cursor()),
    };
    let next = match mode() {
        Mode::Month => first + Months::new(1),
        Mode::Week => first + Duration::days(7),
    };
    let last = next - Duration::days(1);
    let grid_start = time::monday(first);
    let grid_len = (time::monday(last) - grid_start).num_days() + 7;
    let days: Vec<NaiveDate> = (0..grid_len).map(|i| grid_start + Duration::days(i)).collect();

    let mut by_day: BTreeMap<NaiveDate, Vec<Card>> = BTreeMap::new();
    let mut undated = vec![];
    for c in &cards {
        match day_of(&c.due) {
            Some(d) => by_day.entry(d).or_default().push(c.clone()),
            None if !c.done => undated.push(c.clone()),
            None => {}
        }
    }
    for v in by_day.values_mut() {
        v.sort_by(|a, z| (a.done, &a.due, a.number).cmp(&(z.done, &z.due, z.number)));
    }
    let count: usize = by_day.range(first..=last).map(|(_, v)| v.len()).sum();

    let step = move |dir: i32| {
        let c = *cursor.peek();
        cursor.set(match *mode.peek() {
            Mode::Month => {
                let m = c.with_day(1).unwrap_or(c);
                if dir > 0 { m + Months::new(1) } else { m - Months::new(1) }
            }
            Mode::Week => c + Duration::days(7 * dir as i64),
        });
    };
    let (mut back, mut forward) = (step, step);
    let title = match mode() {
        Mode::Month => format!("Tháng {}, {}", first.month(), first.year()),
        Mode::Week if first.year() == last.year() => format!("{} – {}", first.format("%d/%m"), last.format("%d/%m/%Y")),
        Mode::Week => format!("{} – {}", first.format("%d/%m/%Y"), last.format("%d/%m/%Y")),
    };
    let unit = if mode() == Mode::Month { "tháng" } else { "tuần" };
    let show_side = side() && !narrow();

    rsx! {
        section { class: "vw", aria_label: "Lịch",
            ondragover: move |e| {
                if cal.drag.peek().is_some() {
                    let p = e.client_coordinates();
                    let day = day_at(p.x, p.y);
                    if day.is_some() {
                        e.prevent_default();
                    }
                    if *cal.over.peek() != day {
                        cal.over.set(day);
                    }
                }
            },
            ondrop: move |e| {
                let (id, day) = (cal.drag.peek().clone(), *cal.over.peek());
                if let (Some(id), Some(day)) = (id, day) {
                    e.prevent_default();
                    move_due(ctx, &id, day);
                }
                cal.drag.set(None);
                cal.over.set(None);
            },
            div { class: "vw-bar",
                div { class: "row vw-nav",
                    IconButton { label: "Về {unit} trước", onclick: move |_| back(-1), lucide::ChevronLeft { size: "18px" } }
                    IconButton { label: "Tới {unit} sau", onclick: move |_| forward(1), lucide::ChevronRight { size: "18px" } }
                    button { r#type: "button", class: "btn-line", onclick: move |_| cursor.set(time::today()), "Hôm nay" }
                }
                h2 { class: "vw-title num", aria_live: "polite", "{title}" }
                if count == 0 {
                    span { class: "muted", "Không có thẻ nào đến hạn trong {unit} này" }
                }
                div { class: "row vw-end",
                    div { class: "seg", role: "group", aria_label: "Khoảng thời gian",
                        for (m , name) in [(Mode::Month, "Tháng"), (Mode::Week, "Tuần")] {
                            button { key: "{name}", r#type: "button", aria_pressed: mode() == m, onclick: move |_| mode.set(m), "{name}" }
                        }
                    }
                    if !narrow() {
                        button { r#type: "button", class: "btn-line vw-toggle", aria_pressed: side(), onclick: move |_| side.toggle(),
                            lucide::PanelRight { size: "16px" }
                            "Chưa có hạn"
                            span { class: "num muted", "{undated.len()}" }
                        }
                    } else if can_edit {
                        Pop { class: "btn-line", title: "Thêm thẻ có hạn", trigger: rsx! { lucide::Plus { size: "16px" } "Thêm thẻ" },
                            AddForm { day: today.clamp(first, last), pick: true }
                        }
                    }
                }
            }
            if narrow() {
                Agenda { key: "{first}{unit}", first, last, week: mode() == Mode::Week, by_day, undated, can_edit }
            } else {
                div { class: "cal",
                    div { class: "cal-main", "data-dragging": cal.drag.read().is_some(),
                        if mode() == Mode::Month {
                            div { class: "cal-heads", aria_hidden: true,
                                for (i , w) in time::WEEKDAYS.iter().enumerate() {
                                    span { key: "{i}", "{w}" }
                                }
                            }
                            div { class: "cal-month", style: "grid-template-rows: repeat({grid_len / 7}, minmax(140px, 1fr))",
                                for d in days {
                                    Day { key: "{d}", day: d, today: d == today, outside: d < first || d > last, cards: by_day.remove(&d).unwrap_or_default(), can_edit }
                                }
                            }
                        } else {
                            Week { days, today, cards, can_edit }
                        }
                    }
                    if show_side {
                        aside { class: "cal-side", aria_label: "Thẻ chưa có hạn",
                            if undated.is_empty() {
                                p { class: "muted", "Mọi thẻ chưa xong đều đã có hạn." }
                            } else {
                                if can_edit {
                                    p { class: "muted", "Kéo thẻ vào một ngày để đặt hạn." }
                                } else {
                                    p { class: "muted", "Thẻ chưa xong và chưa có hạn." }
                                }
                                for c in undated {
                                    CalCard { key: "{c.id}", hues: hues(&b, &c), card: c, can_edit }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn hues(b: &Board, c: &Card) -> Vec<String> {
    labels_of(b, c).into_iter().take(3).map(|l| l.color).collect()
}

/// Thẻ thu gọn thành một dòng. Dùng `div` thay vì `button` vì Firefox không cho kéo nút bấm.
#[component]
fn CalCard(card: Card, hues: Vec<String>, can_edit: bool, #[props(default)] style: String) -> Element {
    let ctx = use_board();
    let mut cal = use_context::<Cal>();
    let (id, id2, id3) = (card.id.clone(), card.id.clone(), card.id.clone());
    let late = card.due.as_deref().is_some_and(|d| time::due_state(d, card.done) == Due::Overdue);
    let hour = card.due.as_deref().and_then(time::parse).filter(|d| d.time() != default_time()).map(|d| d.format("%H:%M").to_string());
    let state = if card.done { ", đã xong" } else if late { ", quá hạn" } else { "" };
    let hint = match (&card.start, &card.due) {
        (Some(s), Some(d)) => format!("{} ({} – {}{state})", card.title, time::short(s), time::short(d)),
        (_, Some(d)) => format!("{} (hạn {}{state})", card.title, time::short(d)),
        _ => card.title.clone(),
    };
    rsx! {
        div { class: "cal-card", role: "button", tabindex: 0, draggable: can_edit, style, title: "{hint}", aria_label: "{hint}",
            "data-done": card.done, "data-late": late, "data-dragging": cal.drag.read().as_ref() == Some(&card.id),
            ondragstart: move |e: DragEvent| {
                let _ = e.data_transfer().set_data("text/plain", &id);
                cal.drag.set(Some(id.clone()));
            },
            ondragend: move |_| {
                cal.drag.set(None);
                cal.over.set(None);
            },
            onclick: move |_| ctx.open_card(&id2),
            onkeydown: move |e| {
                if e.key() == Key::Enter || e.key() == Key::Character(" ".into()) {
                    e.prevent_default();
                    ctx.open_card(&id3);
                }
            },
            if card.done {
                lucide::CircleCheck { size: "13px" }
            } else if late {
                lucide::Clock { size: "13px" }
            }
            for (i , h) in hues.iter().enumerate() {
                span { key: "{i}", class: "cal-dot hue-{h}" }
            }
            span { class: "truncate", "{card.title}" }
            if let Some(h) = hour {
                span { class: "num cal-hour", "{h}" }
            }
        }
    }
}

#[component]
fn AddButton(day: NaiveDate) -> Element {
    let short = day.format("%d/%m").to_string();
    rsx! {
        Pop { class: "icon-btn small cal-add", label: "Thêm thẻ đến hạn {short}", title: "Thẻ mới, hạn {short}", trigger: rsx! { lucide::Plus { size: "15px" } },
            AddForm { day }
        }
    }
}

#[component]
fn Day(day: NaiveDate, today: bool, outside: bool, cards: Vec<Card>, can_edit: bool) -> Element {
    let b = use_board().get();
    let cal = use_context::<Cal>();
    let total = cards.len();
    let fit = if total > FIT { FIT - 1 } else { total };
    rsx! {
        div { class: "cal-day", role: "group", aria_label: "{long_day(day)}, {total} thẻ",
            "data-day": "{day}", "data-today": today, "data-outside": outside, "data-over": *cal.over.read() == Some(day),
            div { class: "cal-day-head",
                span { class: "cal-date num", if day.day() == 1 { "{day.day()}/{day.month()}" } else { "{day.day()}" } }
                if can_edit {
                    AddButton { day }
                }
            }
            for c in cards.iter().take(fit).cloned() {
                CalCard { key: "{c.id}", hues: hues(&b, &c), card: c, can_edit }
            }
            if total > fit {
                Pop { class: "cal-more", title: "{long_day(day)}", width: "lg", trigger: rsx! { "+{total - fit} thẻ" },
                    CardRows { cards }
                    if can_edit {
                        details { class: "cal-more-add",
                            summary { "Thêm thẻ vào ngày này" }
                            AddForm { day }
                        }
                    }
                }
            }
        }
    }
}

/// Lịch tuần: thẻ kéo dài nhiều ngày nằm vắt ngang phía trên, thẻ một ngày nằm trong cột của ngày đến hạn.
#[component]
fn Week(days: Vec<NaiveDate>, today: NaiveDate, cards: Vec<Card>, can_edit: bool) -> Element {
    let b = use_board().get();
    let cal = use_context::<Cal>();
    let (first, last) = (days[0], days[6]);
    let mut single: BTreeMap<NaiveDate, Vec<Card>> = BTreeMap::new();
    let mut spans: Vec<(NaiveDate, NaiveDate, Card)> = vec![];
    for c in cards {
        match (day_of(&c.start), day_of(&c.due)) {
            (Some(s), Some(d)) if s < d => {
                if s <= last && d >= first {
                    spans.push((s, d, c));
                }
            }
            (_, Some(d)) => single.entry(d).or_default().push(c),
            _ => {}
        }
    }
    spans.sort_by(|a, z| (a.0, a.1, a.2.number).cmp(&(z.0, z.1, z.2.number)));
    // Xếp mỗi thẻ vào hàng đầu tiên còn trống.
    let mut lanes: Vec<NaiveDate> = vec![];
    let placed: Vec<(usize, NaiveDate, NaiveDate, Card)> = spans
        .into_iter()
        .map(|(s, d, c)| {
            let lane = lanes.iter().position(|end| *end < s).unwrap_or(lanes.len());
            if lane == lanes.len() {
                lanes.push(d);
            } else {
                lanes[lane] = d;
            }
            (lane, s, d, c)
        })
        .collect();
    let rows = "28px ".repeat(lanes.len());
    rsx! {
        div { class: "cal-week", style: "grid-template-rows: 40px {rows}minmax(120px, 1fr)",
            for (i , d) in days.into_iter().enumerate() {
                div { key: "{d}", class: "cal-day", role: "group", aria_label: "{long_day(d)}", style: "grid-column: {i + 1}",
                    "data-day": "{d}", "data-today": d == today, "data-over": *cal.over.read() == Some(d),
                    div { class: "cal-day-head",
                        span { class: "muted", "{time::WEEKDAYS[i]}" }
                        span { class: "cal-date num", {d.format("%d/%m").to_string()} }
                        if can_edit {
                            AddButton { day: d }
                        }
                    }
                    div { class: "cal-day-list", style: "margin-top: {lanes.len() * 28}px",
                        for c in single.remove(&d).unwrap_or_default() {
                            CalCard { key: "{c.id}", hues: hues(&b, &c), card: c, can_edit }
                        }
                    }
                }
            }
            for (lane , s , d , c) in placed {
                {
                    let (from, to) = ((s.max(first) - first).num_days() + 1, (d.min(last) - first).num_days() + 2);
                    // Đầu bị cắt ở mép tuần thì để vuông, báo rằng thẻ còn kéo dài.
                    let radius = format!("{0} {1} {1} {0}", if s < first { "0" } else { "var(--r-sm)" }, if d > last { "0" } else { "var(--r-sm)" });
                    rsx! {
                        CalCard { key: "span-{c.id}", hues: hues(&b, &c), card: c, can_edit, style: "grid-column: {from} / {to}; grid-row: {lane + 2}; border-radius: {radius}" }
                    }
                }
            }
        }
    }
}

/// Lịch trình cho màn hình hẹp: mỗi ngày một mục, thẻ chưa có hạn ở cuối.
#[component]
fn Agenda(first: NaiveDate, last: NaiveDate, week: bool, by_day: BTreeMap<NaiveDate, Vec<Card>>, undated: Vec<Card>, can_edit: bool) -> Element {
    let today = time::today();
    // Lịch tuần hiện đủ bảy ngày; lịch tháng chỉ hiện ngày có thẻ và hôm nay.
    let days: Vec<(NaiveDate, Vec<Card>)> = first
        .iter_days()
        .take_while(|d| *d <= last)
        .map(|d| (d, by_day.get(&d).cloned().unwrap_or_default()))
        .filter(|(d, v)| week || *d == today || !v.is_empty())
        .collect();
    rsx! {
        div { class: "vw-scroll cal-agenda",
            if days.is_empty() {
                Empty { title: "Không có thẻ nào đến hạn", hint: "Xem tháng khác, hoặc đặt hạn cho các thẻ bên dưới." }
            }
            for (d , cards) in days {
                section { key: "{d}", "data-today": d == today, aria_label: "{long_day(d)}",
                    onmounted: move |e| async move {
                        if d == today {
                            let _ = e.scroll_to(ScrollBehavior::Instant).await;
                        }
                    },
                    header {
                        h3 { if d == today { "Hôm nay, " } "{long_day(d)}" }
                        if can_edit {
                            AddButton { day: d }
                        }
                    }
                    if cards.is_empty() {
                        p { class: "muted", "Không có thẻ nào đến hạn." }
                    } else {
                        CardRows { cards, edit: true }
                    }
                }
            }
            if !undated.is_empty() {
                section {
                    header { h3 { "Chưa có hạn" } span { class: "num muted", "{undated.len()}" } }
                    CardRows { cards: undated, edit: true }
                }
            }
        }
    }
}

/// Biểu mẫu tạo thẻ có sẵn hạn chót. `pick` cho phép chọn cả ngày.
#[component]
fn AddForm(day: NaiveDate, #[props(default)] pick: bool) -> Element {
    let ctx = use_board();
    let mut cal = use_context::<Cal>();
    let pop = use_context::<PopCtl>();
    let b = ctx.get();
    let lists: Vec<List> = b.open_lists().into_iter().cloned().collect();
    let mut title = use_signal(String::new);
    let mut date = use_signal(|| day);
    let chosen = lists.iter().find(|l| l.id == *cal.list.read()).or(lists.first()).map(|l| l.id.clone());
    let Some(chosen) = chosen else {
        return rsx! { p { class: "muted", "Bảng chưa có danh sách nào. Thêm danh sách trước khi tạo thẻ." } };
    };
    let target = chosen.clone();
    rsx! {
        form { class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                let name = title.peek().trim().to_owned();
                if name.is_empty() {
                    return;
                }
                let (list_id, due) = (target.clone(), time::fmt(date.peek().and_time(default_time())));
                pop.close();
                dioxus::core::spawn_forever(async move {
                    let made = ctx.store.exec(Cmd::CreateCard { list_id, title: name, description: String::new() }).await;
                    if let Some(id) = made.as_ref().and_then(result_id) {
                        ctx.exec(Cmd::UpdateCard { id, patch: CardPatch { due: Some(Some(due)), ..Default::default() } }).await;
                    }
                });
            },
            label { class: "field",
                span { class: "label", "Tên thẻ" }
                input { class: "input", maxlength: 500, value: "{title}",
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    oninput: move |e| title.set(e.value()),
                }
            }
            if pick {
                div { class: "field",
                    label { r#for: "cal-new-due", "Ngày đến hạn" }
                    DateInput { id: "cal-new-due", value: date.read().to_string(), clear: false, onchange: move |v: String| if let Ok(d) = v.parse() { date.set(d) } }
                }
            }
            label { class: "field",
                span { class: "label", "Danh sách" }
                select { class: "select", onchange: move |e| cal.list.set(e.value()),
                    for l in lists {
                        option { key: "{l.id}", value: "{l.id}", selected: l.id == chosen, "{l.name}" }
                    }
                }
            }
            Button { r#type: "submit", size: ButtonSize::Sm, disabled: title.read().trim().is_empty(), "Thêm thẻ" }
        }
    }
}
