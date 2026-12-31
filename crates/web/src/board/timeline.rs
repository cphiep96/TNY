//! Dòng thời gian kiểu Gantt: mỗi thẻ một dòng, kéo thanh để dời ngày, kéo mép để đổi ngày bắt đầu hoặc hạn chót.

use super::{
    BoardCtx, members_of,
    table::{CardRows, Group, NoCards, default_time, group_cards, set_dates},
    use_board,
};
use crate::{
    time::{self, Due},
    ui::Avatars,
};
use chrono::{Datelike, Duration, Months, NaiveDate};
use dioxus::html::point_interaction::InteractionLocation;
use dioxus::prelude::*;
use dioxus_icons::lucide;
use gloo_timers::future::TimeoutFuture;
use tny_shared::*;

#[derive(Clone, Copy, PartialEq)]
enum Zoom {
    Day,
    Week,
    Month,
}

impl Zoom {
    /// Bề rộng một ngày, tính bằng px.
    fn px(self) -> f64 {
        match self {
            Zoom::Day => 40.0,
            Zoom::Week => 15.0,
            Zoom::Month => 5.0,
        }
    }
    /// Số ngày chừa thêm trước ngày sớm nhất.
    fn pad(self) -> i64 {
        match self {
            Zoom::Day => 14,
            Zoom::Week => 35,
            Zoom::Month => 120,
        }
    }
}

/// Ngày đầu và ngày cuối của thanh; chỉ có một trong hai ngày thì thanh dài một ngày.
fn span(c: &Card) -> Option<(NaiveDate, NaiveDate)> {
    let day = |s: &Option<String>| s.as_deref().and_then(time::parse).map(|d| d.date());
    let (s, d) = (day(&c.start), day(&c.due));
    let from = s.or(d)?;
    Some((from, d.unwrap_or(from).max(from)))
}

fn el(id: &str) -> Option<web_sys::Element> {
    web_sys::window()?.document()?.get_element_by_id(id)
}

/// Vị trí mốc neo trong phần lịch nhìn thấy: 30% tính từ trái.
fn anchor_offset(scroll: &web_sys::Element) -> f64 {
    let names = el("tl-corner").map_or(0.0, |c| c.get_bounding_client_rect().width());
    (scroll.client_width() as f64 - names) * 0.3
}

fn jump(day: f64, origin: i64, px: f64) {
    if let Some(s) = el("tl-scroll") {
        s.set_scroll_left(((day - origin as f64) * px - anchor_offset(&s)) as i32);
    }
}

struct Tick {
    x: f64,
    w: f64,
    label: String,
}

/// Các mốc bắt đầu từ `start`, mốc kế tiếp do `next` tính, cắt gọn trong khoảng đang vẽ.
fn ticks(origin: NaiveDate, days: i64, px: f64, start: NaiveDate, next: impl Fn(NaiveDate) -> NaiveDate, label: impl Fn(NaiveDate) -> String) -> Vec<Tick> {
    let (mut d, mut out) = (start, vec![]);
    while (d - origin).num_days() < days {
        let n = next(d);
        let (a, z) = ((d - origin).num_days().max(0), (n - origin).num_days().min(days));
        if z > a {
            out.push(Tick { x: a as f64 * px, w: (z - a) as f64 * px, label: label(d) });
        }
        d = n;
    }
    out
}

#[component]
pub fn TimelineView() -> Element {
    let ctx = use_board();
    let mut zoom = use_signal(|| Zoom::Week);
    let mut by_member = use_signal(|| false);
    // Ngày đang nằm ở mốc neo; giữ nguyên khi đổi tỉ lệ hoặc khi khoảng ngày dài ra.
    let mut anchor = use_signal(|| time::today().num_days_from_ce() as f64);
    let b = ctx.get();
    let can_edit = b.can_edit();
    let today = time::today();
    let px = zoom().px();

    let (mut dated, mut undated) = (vec![], vec![]);
    for c in ctx.visible_cards() {
        match span(&c) {
            Some(s) => dated.push((s, c)),
            None => undated.push(c),
        }
    }
    let has_dated = !dated.is_empty();
    let empty = !has_dated && undated.is_empty();
    undated.sort_by_key(|c| (c.done, c.number));
    dated.sort_by_key(|((s, e), c)| (*s, *e, c.number));

    // Giới hạn khoảng vẽ để một thẻ ghi nhầm năm không kéo giãn cả lịch.
    let floor = today - Duration::days(730);
    let ceil = today + Duration::days(1095);
    let min = dated.iter().map(|d| d.0.0).min().unwrap_or(today).clamp(floor, today);
    let max = dated.iter().map(|d| d.0.1).max().unwrap_or(today).clamp(today, ceil);
    let origin = time::monday(min - Duration::days(zoom().pad()));
    let days = ((max - origin).num_days() + zoom().pad()).max((2800.0 / px) as i64) / 7 * 7 + 7;
    let origin_day = origin.num_days_from_ce() as i64;
    let width = days as f64 * px;
    let today_x = (today - origin).num_days() as f64 * px;

    use_effect(use_reactive!(|(origin_day, px, has_dated)| {
        if has_dated {
            jump(*anchor.peek(), origin_day, px);
        }
    }));

    let month = origin.with_day(1).unwrap_or(origin);
    let next_month = |d: NaiveDate| d + Months::new(1);
    let (top, bottom) = match zoom() {
        Zoom::Month => (
            ticks(origin, days, px, NaiveDate::from_ymd_opt(origin.year(), 1, 1).unwrap_or(origin), |d| d + Months::new(12), |d| d.year().to_string()),
            ticks(origin, days, px, month, next_month, |d| format!("Tháng {}", d.month())),
        ),
        z => {
            let top = ticks(origin, days, px, month, next_month, |d| format!("Tháng {}, {}", d.month(), d.year()));
            let bottom = if z == Zoom::Week {
                ticks(origin, days, px, origin, |d| d + Duration::days(7), |d| d.format("%d/%m").to_string())
            } else {
                ticks(origin, days, px, origin, |d| d + Duration::days(1), |d| format!("{} {}", time::WEEKDAYS[d.weekday().num_days_from_monday() as usize], d.day()))
            };
            (top, bottom)
        }
    };
    let groups = group_cards(&b, dated.into_iter().map(|d| d.1).collect(), if by_member() { Group::Member } else { Group::List });

    rsx! {
        section { class: "vw", aria_label: "Dòng thời gian",
            div { class: "vw-bar",
                button { r#type: "button", class: "btn-line",
                    onclick: move |_| {
                        let t = time::today().num_days_from_ce() as f64;
                        anchor.set(t);
                        jump(t, origin_day, px);
                    },
                    "Hôm nay"
                }
                div { class: "seg", role: "group", aria_label: "Tỉ lệ",
                    for (z , name) in [(Zoom::Day, "Ngày"), (Zoom::Week, "Tuần"), (Zoom::Month, "Tháng")] {
                        button { key: "{name}", r#type: "button", aria_pressed: zoom() == z, onclick: move |_| zoom.set(z), "{name}" }
                    }
                }
                div { class: "tl-legend", aria_hidden: true,
                    span { span { class: "tl-key" } "Đang làm" }
                    span { span { class: "tl-key", "data-state": "late" } "Quá hạn" }
                    span { span { class: "tl-key", "data-state": "done" } "Đã xong" }
                }
                div { class: "row vw-end",
                    div { class: "seg", role: "group", aria_label: "Nhóm theo",
                        button { r#type: "button", aria_pressed: !by_member(), onclick: move |_| by_member.set(false), "Danh sách" }
                        button { r#type: "button", aria_pressed: by_member(), onclick: move |_| by_member.set(true), "Thành viên" }
                    }
                }
            }
            if empty {
                NoCards {}
            } else {
                if has_dated {
                    div { class: "vw-scroll", id: "tl-scroll",
                        onscroll: move |_| {
                            if let Some(s) = el("tl-scroll") {
                                anchor.set((s.scroll_left() as f64 + anchor_offset(&s)) / px + origin_day as f64);
                            }
                        },
                        div { class: "tl", style: "--tl-w: {width}px; --tl-day: {px}px",
                            div { class: "tl-head",
                                div { class: "tl-corner", id: "tl-corner", "Thẻ" }
                                div { class: "tl-axis", aria_hidden: true,
                                    for (i , t) in top.into_iter().enumerate() {
                                        div { key: "t{i}", class: "tl-top", style: "left: {t.x}px; width: {t.w}px", span { "{t.label}" } }
                                    }
                                    for (i , t) in bottom.into_iter().enumerate() {
                                        div { key: "b{i}", class: "tl-tick num", style: "left: {t.x}px; width: {t.w}px", "{t.label}" }
                                    }
                                }
                            }
                            div { class: "tl-body",
                                div { class: "tl-grid", aria_hidden: true,
                                    div { class: "tl-today", style: "left: {today_x}px; width: {px}px" }
                                }
                                for (gid , name , cards) in groups {
                                    div { key: "{gid}", role: "group", aria_label: "{name}",
                                        div { class: "tl-group",
                                            span { class: "truncate", "{name}" }
                                            span { class: "num muted", "{cards.len()}" }
                                        }
                                        for c in cards {
                                            Row { key: "{c.id}", gid: gid.clone(), members: members_of(&b, &c), card: c, origin, days, px, can_edit }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if !undated.is_empty() {
                    details { class: "tl-undated", open: !has_dated,
                        summary { "Thẻ chưa có ngày " span { class: "num muted", "{undated.len()}" } }
                        div { class: "tl-undated-body",
                            p { class: "muted", "Đặt ngày bắt đầu hoặc hạn chót để thẻ hiện thành thanh trên dòng thời gian." }
                            CardRows { cards: undated, edit: true }
                        }
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Whole,
    Start,
    End,
}

/// Dời ngày đầu `a` ngày và ngày cuối `z` ngày, giữ nguyên giờ.
fn commit(ctx: BoardCtx, card: &Card, (a, z): (i64, i64)) {
    let (start, due) = (card.start.as_deref().and_then(time::parse), card.due.as_deref().and_then(time::parse));
    let mut s = start.map(|d| d + Duration::days(a));
    let mut e = due.map(|d| d + Duration::days(z));
    // Kéo mép của thẻ mới có một ngày thì ngày còn thiếu được tạo ra, đúng như thanh đang hiện.
    if a != z {
        s = s.or(due.map(|d| d + Duration::days(a)));
        e = e.or(start.map(|d| (d + Duration::days(z)).date().and_time(default_time())));
    }
    if let (Some(x), Some(y)) = (s, e)
        && x > y
    {
        s = e;
    }
    set_dates(ctx, &card.id, (s != start).then(|| s.map(time::fmt)), (e != due).then(|| e.map(time::fmt)));
}

#[component]
fn Row(card: Card, gid: String, members: Vec<User>, origin: NaiveDate, days: i64, px: f64, can_edit: bool) -> Element {
    let ctx = use_board();
    // Số ngày đang dời (đầu, cuối) nhưng chưa lưu.
    let mut shift = use_signal(|| (0i64, 0i64));
    let mut drag = use_signal(|| None::<(Part, f64)>);
    // Lần bấm này không phải để mở thẻ: vừa kéo xong, hoặc mới chạm để chọn thanh.
    let mut skip_click = use_signal(|| false);
    let mut seq = use_signal(|| 0u32);

    let Some((s0, e0)) = span(&card) else { return rsx! {} };
    let len = (e0 - s0).num_days();
    let (a, z) = shift();
    let (s, e) = (s0 + Duration::days(a), e0 + Duration::days(z));
    let left = (s - origin).num_days().clamp(0, days - 1);
    let right = (e - origin).num_days().clamp(left, days - 1);
    let width = (right - left + 1) as f64 * px;
    let late = card.due.as_deref().is_some_and(|d| time::due_state(d, card.done) == Due::Overdue);
    let state = if card.done { "done" } else if late { "late" } else { "open" };
    let dates = if s == e { e.format("%d/%m/%Y").to_string() } else { format!("{} – {}", s.format("%d/%m/%Y"), e.format("%d/%m/%Y")) };
    let spoken = match state { "done" => ", đã xong", "late" => ", quá hạn", _ => "" };
    let bar = format!("bar-{gid}-{}", card.id);

    // Không cho hai đầu vượt qua nhau.
    let fit = move |part: Part, d: i64, (a, z): (i64, i64)| match part {
        Part::Whole => (a + d, z + d),
        Part::Start => ((a + d).min(len + z), z),
        Part::End => (a, (z + d).max(a - len)),
    };
    let save = {
        let card = card.clone();
        move || {
            let v = *shift.peek();
            if v != (0, 0) {
                shift.set((0, 0));
                commit(ctx, &card, v);
            }
        }
    };
    let (mut save_up, mut save_blur, save_key) = (save.clone(), save.clone(), save);
    let grab = {
        let bar = bar.clone();
        move |part: Part, e: &PointerEvent| {
            let Some(node) = el(&bar) else { return };
            skip_click.set(false);
            // Trên màn hình cảm ứng, chạm lần đầu chỉ chọn thanh, để vuốt cuộn lịch không vô tình đổi ngày.
            let focused = web_sys::window().and_then(|w| w.document()).and_then(|d| d.active_element()).is_some_and(|x| x == node);
            if e.pointer_type() == "touch" && !focused {
                skip_click.set(true);
                return;
            }
            if can_edit && e.is_primary() && e.trigger_button().is_none_or(|b| b == dioxus::html::input_data::MouseButton::Primary) {
                let _ = node.set_pointer_capture(e.pointer_id());
                drag.set(Some((part, e.client_coordinates().x)));
            }
        }
    };
    let (mut grab_l, mut grab_r, mut grab_all) = (grab.clone(), grab.clone(), grab);
    let (id, id2, id3) = (card.id.clone(), card.id.clone(), card.id.clone());

    rsx! {
        div { class: "tl-row",
            div { class: "tl-name",
                button { r#type: "button", class: "vw-open", title: "{card.title}", "data-done": card.done, onclick: move |_| ctx.open_card(&id), span { class: "truncate", "{card.title}" } }
                if !members.is_empty() {
                    span { class: "tl-people", Avatars { users: members, max: 2 } }
                }
            }
            div { class: "tl-lane",
                div { class: "tl-bar", id: "{bar}", role: "button", tabindex: 0, "data-state": state, "data-edit": can_edit, "data-dragging": drag.read().is_some(),
                    style: "left: {left as f64 * px}px; width: {width}px",
                    aria_label: "{card.title}, {dates}{spoken}",
                    aria_keyshortcuts: if can_edit { "ArrowLeft ArrowRight Shift+ArrowLeft Shift+ArrowRight Control+ArrowLeft Control+ArrowRight" },
                    onpointerdown: move |e| grab_all(Part::Whole, &e),
                    onpointermove: move |e| {
                        let Some((part, x0)) = *drag.peek() else { return };
                        let dx = e.client_coordinates().x - x0;
                        if !*skip_click.peek() {
                            // Tay run vài px khi bấm thì chưa coi là kéo.
                            if dx.abs() <= 4.0 {
                                return;
                            }
                            skip_click.set(true);
                        }
                        let v = fit(part, (dx / px).round() as i64, (0, 0));
                        if *shift.peek() != v {
                            shift.set(v);
                        }
                    },
                    onpointerup: move |_| {
                        if drag.peek().is_some() {
                            drag.set(None);
                            save_up();
                        }
                    },
                    onpointercancel: move |_| {
                        drag.set(None);
                        shift.set((0, 0));
                    },
                    onclick: move |_| {
                        if !skip_click.replace(false) {
                            ctx.open_card(&id2);
                        }
                    },
                    onblur: move |_| if drag.peek().is_none() { save_blur() },
                    onkeydown: move |e| {
                        let d = match e.key() {
                            Key::ArrowLeft => -1,
                            Key::ArrowRight => 1,
                            Key::Escape => {
                                drag.set(None);
                                shift.set((0, 0));
                                return;
                            }
                            Key::Enter => {
                                ctx.open_card(&id3);
                                return;
                            }
                            _ => return,
                        };
                        if !can_edit || e.modifiers().alt() {
                            return;
                        }
                        e.prevent_default();
                        let part = if e.modifiers().shift() { Part::End } else if e.modifiers().ctrl() { Part::Start } else { Part::Whole };
                        let v = fit(part, d, *shift.peek());
                        shift.set(v);
                        // Lưu một lần sau khi ngừng bấm phím.
                        let n = *seq.peek() + 1;
                        seq.set(n);
                        let mut save = save_key.clone();
                        spawn(async move {
                            TimeoutFuture::new(700).await;
                            if *seq.peek() == n {
                                save();
                            }
                        });
                    },
                    if can_edit {
                        span { class: "tl-grip", "data-side": "l", title: "Kéo để đổi ngày bắt đầu", onpointerdown: move |e| { e.stop_propagation(); grab_l(Part::Start, &e); } }
                        span { class: "tl-grip", "data-side": "r", title: "Kéo để đổi hạn chót", onpointerdown: move |e| { e.stop_propagation(); grab_r(Part::End, &e); } }
                    }
                    if width >= 26.0 && card.done {
                        lucide::Check { size: "13px" }
                    } else if width >= 26.0 && late {
                        lucide::Clock { size: "13px" }
                    }
                    span { class: "tl-tip num", aria_hidden: true, "{dates}" }
                }
            }
        }
    }
}
