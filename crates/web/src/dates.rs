//! Ô nhập ngày kiểu Việt Nam. Ô nhập có sẵn của trình duyệt hiện theo ngôn ngữ trình duyệt
//! (mm/dd/yyyy, "December 2026"), nên ở đây dùng ô chữ hiện `25/12/2026` kèm lịch tiếng Việt.
//!
//! [`DateInput`], [`MonthInput`], [`DateTimeInput`] nhận và trả giá trị dạng lưu trữ
//! (`2026-12-25`, `2026-12`, `2026-12-25T17:00`); chuỗi rỗng là chưa chọn. Người dùng gõ tự do:
//! `5/1`, `5/1/27`, `mai`, `thứ 6 tuần sau`, `9h30 mai`. Giá trị được chốt khi rời ô, nhấn Enter hoặc chọn trên lịch.

use crate::{
    time::{self, WEEKDAYS},
    ui::{IconButton, Pop, PopCtl},
};
use chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime};
use dioxus::prelude::*;
use dioxus::web::WebEventExt;
use dioxus_icons::lucide;
use tny_shared::fold;
use wasm_bindgen::JsCast;

// ---------- Đọc và viết ngày ----------

#[derive(Clone, Copy, PartialEq, Debug)]
enum Unit {
    Day,
    Month,
    Minute,
}

fn five_pm() -> NaiveTime {
    NaiveTime::from_hms_opt(17, 0, 0).unwrap_or_default()
}

/// Giá trị lưu trữ → chữ hiện trong ô.
fn show(value: &str, unit: Unit) -> String {
    let text = match unit {
        Unit::Day => value.get(..10).and_then(|v| v.parse::<NaiveDate>().ok()).map(|d| d.format("%d/%m/%Y").to_string()),
        Unit::Month => month_of(value).map(|d| d.format("%m/%Y").to_string()),
        Unit::Minute => minute_of(value).map(|d| d.format("%d/%m/%Y %H:%M").to_string()),
    };
    text.unwrap_or_else(|| value.to_owned())
}

fn minute_of(value: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M").ok()
}
/// Ngày đầu của tháng `2026-12`.
fn month_of(value: &str) -> Option<NaiveDate> {
    format!("{value}-01").parse().ok()
}
fn month_value(d: NaiveDate) -> String {
    d.format("%Y-%m").to_string()
}
fn minute_value(d: NaiveDate, t: NaiveTime) -> String {
    d.and_time(t).format("%Y-%m-%dT%H:%M").to_string()
}

/// Chữ người dùng gõ → giá trị lưu trữ. `clock` là giờ dùng khi người dùng chỉ gõ ngày.
fn read(text: &str, unit: Unit, today: NaiveDate, clock: NaiveTime) -> Option<String> {
    // Dán giá trị dạng 2026-12-25T17:00.
    if unit == Unit::Minute && minute_of(text.trim()).is_some() {
        return Some(text.trim().to_owned());
    }
    let text = fold(text).replace(" gio", "h");
    let mut words: Vec<&str> = text.split_whitespace().filter(|w| *w != "luc" && *w != "ngay" || text.contains("ngay nua")).collect();
    match unit {
        Unit::Month => read_month(&words.join(" "), today).map(month_value),
        Unit::Day => read_day(&words.join(" "), today).map(|d| d.to_string()),
        Unit::Minute => {
            let mut at = None;
            if let Some(i) = words.iter().position(|w| read_clock(w).is_some()) {
                at = read_clock(words.remove(i));
                // "3h chiều", "8h tối" sau giờ là buổi trong ngày.
                if let Some(half) = words.get(i).copied().filter(|w| ["sang", "chieu", "toi"].contains(w)) {
                    words.remove(i);
                    at = at.and_then(|t| if half != "sang" && t < NaiveTime::from_hms_opt(12, 0, 0)? { t.overflowing_add_signed(Duration::hours(12)).0.into() } else { Some(t) });
                }
            }
            let day = if words.is_empty() && at.is_some() { today } else { read_day(&words.join(" "), today)? };
            Some(minute_value(day, at.unwrap_or(clock)))
        }
    }
}

/// `9:30`, `9h`, `9h30`, `9g30`.
fn read_clock(w: &str) -> Option<NaiveTime> {
    let (h, m) = w.split_once([':', 'h', 'g'])?;
    let digits = |s: &str| (1..=2).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(h) || !(digits(m) || (m.is_empty() && !w.contains(':'))) {
        return None;
    }
    NaiveTime::from_hms_opt(h.parse().ok()?, if m.is_empty() { 0 } else { m.parse().ok()? }, 0)
}

/// Các phần số của `5/1/27`, `5-1`, `5.1.2027`, `5 1 27`.
fn numbers(s: &str) -> Option<Vec<&str>> {
    let v: Vec<&str> = s.trim_end_matches(['/', '-', '.']).split(['/', '-', '.', ' ']).collect();
    v.iter().all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())).then_some(v)
}
fn year(s: &str) -> Option<i32> {
    match s.len() {
        2 => s.parse::<i32>().ok().map(|y| 2000 + y),
        4 => s.parse().ok().filter(|y| (1900..=2199).contains(y)),
        _ => None,
    }
}
fn date(y: &str, m: &str, d: &str) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year(y)?, m.parse().ok()?, d.parse().ok()?)
}

fn read_day(s: &str, today: NaiveDate) -> Option<NaiveDate> {
    let day = Duration::days;
    match s {
        "hom nay" | "nay" => return Some(today),
        "mai" => return Some(today + day(1)),
        "mot" | "ngay kia" => return Some(today + day(2)),
        "hom qua" | "qua" => return Some(today - day(1)),
        "tuan sau" | "tuan toi" => return Some(time::monday(today) + day(7)),
        _ => {}
    }
    // "3 ngày nữa", "2 tuần nữa".
    if let Some((n, unit)) = s.strip_suffix(" nua").and_then(|s| s.split_once(' '))
        && let Ok(n) = n.parse::<i64>()
        && (0..=3660).contains(&n)
    {
        match unit {
            "ngay" => return Some(today + day(n)),
            "tuan" => return Some(today + day(7 * n)),
            _ => {}
        }
    }
    if let Some(d) = read_weekday(s, today) {
        return Some(d);
    }
    match numbers(s)?[..] {
        [y, m, d] if y.len() == 4 => date(y, m, d),
        [d, m, y] => date(y, m, d),
        // Thiếu năm: lấy năm khiến ngày gần hôm nay nhất, nên cuối tháng 12 gõ 5/1 là tháng 1 năm sau.
        [d, m] => {
            let (d, m) = (d.parse().ok()?, m.parse().ok()?);
            (today.year() - 1..=today.year() + 1).filter_map(|y| NaiveDate::from_ymd_opt(y, m, d)).min_by_key(|x| (*x - today).num_days().abs())
        }
        [one] if one.len() == 8 => date(&one[4..], &one[2..4], &one[..2]),
        _ => None,
    }
}

/// `thứ 6`, `t6`, `chủ nhật`, kèm được `tuần này`, `tuần sau`, `tới`. Không nói tuần nào thì là lần gần nhất sắp tới, tính cả hôm nay.
fn read_weekday(s: &str, today: NaiveDate) -> Option<NaiveDate> {
    let (name, week) = ["tuan sau", "tuan toi", "tuan nay", "toi"].into_iter().find_map(|w| Some((s.strip_suffix(w)?.trim_end(), w))).unwrap_or((s, ""));
    let i = match name {
        "chu nhat" | "cn" => 6,
        _ => {
            let n = name.strip_prefix("thu ").or(name.strip_prefix("thu")).or(name.strip_prefix('t'))?;
            let words = ["hai", "ba", "tu", "nam", "sau", "bay"];
            words.iter().position(|w| *w == n).or_else(|| n.parse::<usize>().ok().filter(|n| (2..=7).contains(n)).map(|n| n - 2))?
        }
    } as i64;
    let monday = time::monday(today);
    let ahead = (monday + Duration::days(i) - today).num_days().rem_euclid(7);
    Some(match week {
        "tuan sau" | "tuan toi" => monday + Duration::days(7 + i),
        "tuan nay" => monday + Duration::days(i),
        "toi" if ahead == 0 => today + Duration::days(7),
        _ => today + Duration::days(ahead),
    })
}

fn read_month(s: &str, today: NaiveDate) -> Option<NaiveDate> {
    let now = today.with_day(1)?;
    match s {
        "thang nay" => return Some(now),
        "thang sau" | "thang toi" => return Some(now + Months::new(1)),
        "thang truoc" => return Some(now - Months::new(1)),
        _ => {}
    }
    match numbers(s.strip_prefix("thang ").or(s.strip_prefix('t')).unwrap_or(s))?[..] {
        [y, m] if y.len() == 4 => date(y, m, "1"),
        [m, y] => date(y, m, "1"),
        [one] if one.len() == 6 => date(&one[2..], &one[..2], "1"),
        [m] if m.len() <= 2 => {
            let m = m.parse().ok()?;
            (today.year() - 1..=today.year() + 1).filter_map(|y| NaiveDate::from_ymd_opt(y, m, 1)).min_by_key(|x| (*x - now).num_days().abs())
        }
        _ => None,
    }
}

fn long(d: NaiveDate) -> String {
    const DAYS: [&str; 7] = ["Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy", "Chủ Nhật"];
    format!("{} {}", DAYS[d.weekday().num_days_from_monday() as usize], d.format("%d/%m/%Y"))
}

// ---------- Ô nhập ----------

#[derive(Props, Clone, PartialEq)]
pub struct DateProps {
    /// Giá trị dạng lưu trữ, rỗng nếu chưa chọn.
    value: String,
    /// Gọi khi giá trị đã chốt và khác giá trị cũ.
    onchange: EventHandler<String>,
    /// Id của ô nhập, để gắn với `<label for>`.
    #[props(default)]
    id: String,
    /// Nhãn khi không có `<label>`.
    #[props(default)]
    label: String,
    #[props(default)]
    placeholder: String,
    /// Giá trị sớm nhất được chọn, cùng dạng với `value`.
    #[props(default)]
    min: String,
    /// Nơi gọi thấy giá trị không hợp lệ (ví dụ hạn trước ngày bắt đầu) và tự hiện lý do ở `describedby`.
    #[props(default)]
    invalid: bool,
    #[props(default)]
    describedby: String,
    #[props(default)]
    autofocus: bool,
    /// Cho phép để trống.
    #[props(default = true)]
    clear: bool,
}

/// Ngày: `YYYY-MM-DD`.
#[allow(non_snake_case)]
pub fn DateInput(p: DateProps) -> Element {
    field(p, Unit::Day)
}
/// Tháng: `YYYY-MM`.
#[allow(non_snake_case)]
pub fn MonthInput(p: DateProps) -> Element {
    field(p, Unit::Month)
}
/// Ngày giờ: `YYYY-MM-DDTHH:MM`. Chỉ gõ ngày thì lấy giờ đang có, hoặc 17:00.
#[allow(non_snake_case)]
pub fn DateTimeInput(p: DateProps) -> Element {
    field(p, Unit::Minute)
}

static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn element(id: &str) -> Option<web_sys::HtmlElement> {
    web_sys::window()?.document()?.get_element_by_id(id)?.dyn_into().ok()
}
/// Báo lỗi cho trình duyệt để biểu mẫu không gửi đi khi ô còn sai.
fn set_validity(id: &str, message: &str) {
    if let Some(i) = element(id).and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        i.set_custom_validity(message);
    }
}

fn field(p: DateProps, unit: Unit) -> Element {
    let auto_id = use_hook(|| format!("dt-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let id = if p.id.is_empty() { auto_id.clone() } else { p.id.clone() };
    // Chữ đang gõ, chưa chốt.
    let mut draft = use_signal(|| None::<String>);
    let mut error = use_signal(|| None::<String>);
    let DateProps { value, onchange, min, clear, .. } = p.clone();

    let accept = {
        let (id, value) = (id.clone(), value.clone());
        use_callback(move |v: String| {
            draft.set(None);
            error.set(None);
            set_validity(&id, "");
            if v != value {
                onchange.call(v);
            }
        })
    };
    // Chốt chữ đang gõ; trả `false` nếu không đọc được.
    let commit = {
        let (id, value, min) = (id.clone(), value.clone(), min.clone());
        use_callback(move |_: ()| {
            let Some(text) = draft.peek().clone() else { return error.peek().is_none() };
            if text.trim().is_empty() {
                accept.call(if clear { String::new() } else { value.clone() });
                return true;
            }
            let clock = minute_of(&value).map_or(five_pm(), |d| d.time());
            let message = match read(&text, unit, time::today(), clock) {
                Some(v) if min.is_empty() || v >= min => {
                    accept.call(v);
                    return true;
                }
                Some(_) => format!("Phải từ {} trở đi.", show(&min, unit)),
                None => match unit {
                    Unit::Month => "Nhập tháng dạng 12/2026.".to_owned(),
                    Unit::Day => "Nhập ngày dạng 25/12/2026, hoặc “mai”, “thứ 6”.".to_owned(),
                    Unit::Minute => "Nhập dạng 25/12/2026 17:00, hoặc “mai”, “9h thứ 6”.".to_owned(),
                },
            };
            set_validity(&id, &message);
            error.set(Some(message));
            false
        })
    };

    let shown = draft.read().clone().unwrap_or_else(|| show(&value, unit));
    let failed = error.read().clone();
    let error_id = format!("{auto_id}-error");
    let describe = if failed.is_some() { error_id.clone() } else { p.describedby.clone() };
    let hint = if !p.placeholder.is_empty() {
        p.placeholder.clone()
    } else {
        match unit {
            Unit::Day => "ngày/tháng/năm",
            Unit::Month => "tháng/năm",
            Unit::Minute => "ngày/tháng/năm giờ:phút",
        }
        .to_owned()
    };
    let (id_input, id_key, button) = (id.clone(), id.clone(), format!("{auto_id}-open"));
    let focus = p.autofocus;
    rsx! {
        div { class: "dt",
            div { class: "dt-box", id: "{button}",
                input {
                    id: "{id}", class: "input", r#type: "text", autocomplete: "off", maxlength: 40, placeholder: "{hint}",
                    aria_label: if !p.label.is_empty() { "{p.label}" }, aria_invalid: failed.is_some() || p.invalid, aria_describedby: if !describe.is_empty() { "{describe}" },
                    value: "{shown}",
                    onmounted: move |e| async move { if focus { let _ = e.set_focus(true).await; } },
                    oninput: move |e| {
                        draft.set(Some(e.value()));
                        if error.peek().is_some() {
                            error.set(None);
                            set_validity(&id_input, "");
                        }
                    },
                    onblur: move |_| { commit.call(()); },
                    onkeydown: move |e| match e.key() {
                        // Chốt trước khi biểu mẫu được gửi bằng chính phím Enter này.
                        Key::Enter if !e.is_composing() => if !commit.call(()) { e.prevent_default() },
                        Key::Escape if draft.peek().is_some() => {
                            e.prevent_default();
                            e.stop_propagation();
                            if let Some(w) = e.try_as_web_event() {
                                w.stop_propagation();
                            }
                            draft.set(None);
                            error.set(None);
                            set_validity(&id_key, "");
                        }
                        Key::ArrowDown => {
                            e.prevent_default();
                            if let Some(b) = element(&button).and_then(|b| b.query_selector("button").ok().flatten()).and_then(|b| b.dyn_into::<web_sys::HtmlElement>().ok()) {
                                b.click();
                            }
                        }
                        _ => {}
                    },
                }
                Pop { class: "dt-btn", label: if unit == Unit::Month { "Chọn tháng" } else { "Mở lịch" }, trigger: rsx! { lucide::Calendar { size: "16px" } },
                    Panel { unit, value, min, clear, onpick: accept }
                }
            }
            if let Some(m) = &failed {
                p { id: "{error_id}", class: "dt-error", role: "alert", "{m}" }
            }
        }
    }
}

/// Lịch trong bảng nổi. Phím mũi tên đi từng ngày, PageUp/PageDown từng tháng (kèm Shift là từng năm), Home/End về đầu và cuối tuần.
#[component]
fn Panel(unit: Unit, value: String, min: String, clear: bool, onpick: EventHandler<String>) -> Element {
    let pop = use_context::<PopCtl>();
    let today = time::today();
    let uid = use_hook(|| NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let selected = match unit {
        Unit::Month => month_of(&value),
        _ => value.get(..10).and_then(|v| v.parse::<NaiveDate>().ok()),
    };
    let first = match unit {
        Unit::Month => month_of(&min),
        _ => min.get(..10).and_then(|v| v.parse::<NaiveDate>().ok()),
    };
    // Ngày (hoặc tháng) đang được trỏ tới bằng bàn phím.
    let mut cur = use_signal(|| {
        let d = selected.unwrap_or(today).max(first.unwrap_or(NaiveDate::MIN));
        if unit == Unit::Month { d.with_day(1).unwrap_or(d) } else { d }
    });
    let mut months = use_signal(|| unit == Unit::Month);
    let mut clock = use_signal(|| minute_of(&value).map_or(five_pm(), |d| d.time()));
    let mut clock_text = use_signal(|| clock.peek().format("%H:%M").to_string());
    // Chỉ đưa con trỏ bàn phím vào lưới khi vừa mở hoặc khi dùng phím, không giành từ nút chuyển tháng.
    let mut grab = use_signal(|| true);
    let cell = move |d: NaiveDate, months: bool| format!("dt-{uid}-{}", if months { month_value(d) } else { d.to_string() });
    use_effect(move || {
        let id = cell(cur(), months());
        if grab.replace(false)
            && let Some(e) = element(&id)
        {
            let _ = e.focus();
        }
    });

    let make = move |d: NaiveDate| match unit {
        Unit::Day => d.to_string(),
        Unit::Month => month_value(d),
        Unit::Minute => minute_value(d, *clock.peek()),
    };
    let choose = {
        let (pop, min) = (pop.clone(), min.clone());
        use_callback(move |d: NaiveDate| {
            if *months.peek() && unit != Unit::Month {
                grab.set(true);
                months.set(false);
                cur.set(d);
                return;
            }
            let mut v = make(d);
            // Cùng ngày với mốc sớm nhất nhưng sớm giờ hơn thì lấy đúng giờ của mốc.
            if v < min {
                if v.get(..10) != min.get(..10) {
                    return;
                }
                v = min.clone();
            }
            onpick.call(v);
            pop.close();
        })
    };
    let mut step = move |n: i32| {
        let d = *cur.peek();
        cur.set(if n > 0 { d + Months::new(n as u32) } else { d - Months::new(n.unsigned_abs()) });
    };
    let c = cur();
    let by_month = months();
    let page = if by_month { 12 } else { 1 };
    let onkeydown = move |e: KeyboardEvent| {
        let d = *cur.peek();
        let day = |n: i64| d + Duration::days(n);
        let weekday = d.weekday().num_days_from_monday() as i64;
        let next = match (e.key(), by_month) {
            (Key::ArrowLeft, false) => day(-1),
            (Key::ArrowRight, false) => day(1),
            (Key::ArrowUp, false) => day(-7),
            (Key::ArrowDown, false) => day(7),
            (Key::Home, false) => day(-weekday),
            (Key::End, false) => day(6 - weekday),
            (Key::PageUp, false) => d - Months::new(if e.modifiers().shift() { 12 } else { 1 }),
            (Key::PageDown, false) => d + Months::new(if e.modifiers().shift() { 12 } else { 1 }),
            (Key::ArrowLeft, true) => d - Months::new(1),
            (Key::ArrowRight, true) => d + Months::new(1),
            (Key::ArrowUp, true) => d - Months::new(3),
            (Key::ArrowDown, true) => d + Months::new(3),
            (Key::Home, true) => d - Months::new(d.month0()),
            (Key::End, true) => d + Months::new(11 - d.month0()),
            (Key::PageUp, true) => d - Months::new(12),
            (Key::PageDown, true) => d + Months::new(12),
            _ => return,
        };
        e.prevent_default();
        e.stop_propagation();
        grab.set(true);
        cur.set(next);
    };
    let set_clock = use_callback(move |_: ()| {
        match read_clock(&fold(clock_text.peek().trim())) {
            Some(t) => {
                clock.set(t);
                if let Some(d) = selected {
                    onpick.call(minute_value(d, t));
                }
            }
            None => {}
        }
        let text = clock.peek().format("%H:%M").to_string();
        clock_text.set(text);
    });
    let start = time::monday(c.with_day(1).unwrap_or(c));
    let quick: Vec<(&str, NaiveDate)> = match unit {
        Unit::Month => {
            let m = today.with_day(1).unwrap_or(today);
            vec![("Tháng này", m), ("Tháng sau", m + Months::new(1))]
        }
        _ => vec![("Hôm nay", today), ("Mai", today + Duration::days(1)), ("Tuần sau", time::monday(today) + Duration::days(7))],
    };
    rsx! {
        div { class: "dt-head",
            IconButton { label: if by_month { "Năm trước" } else { "Tháng trước" }, onclick: move |_| step(-page), lucide::ChevronLeft { size: "18px" } }
            if by_month {
                strong { class: "num", aria_live: "polite", "Năm {c.year()}" }
            } else {
                button { r#type: "button", class: "btn-ghost num", title: "Chọn tháng khác", aria_live: "polite",
                    onclick: move |_| { grab.set(true); months.set(true); },
                    "Tháng {c.month()}, {c.year()}"
                    lucide::ChevronDown { size: "14px" }
                }
            }
            IconButton { label: if by_month { "Năm sau" } else { "Tháng sau" }, onclick: move |_| step(page), lucide::ChevronRight { size: "18px" } }
        }
        if by_month {
            div { class: "dt-months", role: "grid", aria_label: "Các tháng của năm {c.year()}", onkeydown,
                for row in 0..4u32 {
                    div { key: "{row}", role: "row",
                        for m in (row * 3 + 1..=row * 3 + 3).filter_map(|m| NaiveDate::from_ymd_opt(c.year(), m, 1)) {
                            button {
                                key: "{m}", id: cell(m, true), r#type: "button", role: "gridcell", class: "dt-cell", tabindex: if m.month() == c.month() { "0" } else { "-1" },
                                aria_selected: selected.is_some_and(|s| (s.year(), s.month()) == (m.year(), m.month())),
                                aria_current: if (m.year(), m.month()) == (today.year(), today.month()) { "date" },
                                aria_disabled: first.is_some_and(|f| (m.year(), m.month()) < (f.year(), f.month())),
                                onclick: move |_| choose.call(if unit == Unit::Month { m } else { m.with_day(c.day()).unwrap_or(m) }),
                                "Tháng {m.month()}"
                            }
                        }
                    }
                }
            }
        } else {
            div { class: "dt-days", role: "grid", aria_label: "Tháng {c.month()}, {c.year()}", onkeydown,
                div { role: "row",
                    for (i , w) in WEEKDAYS.iter().enumerate() {
                        span { key: "{i}", role: "columnheader", "{w}" }
                    }
                }
                for week in 0..6i64 {
                    div { key: "{week}", role: "row",
                        for d in (0..7).map(|i| start + Duration::days(week * 7 + i)) {
                            button {
                                key: "{d}", id: cell(d, false), r#type: "button", role: "gridcell", class: "dt-cell num", tabindex: if d == c { "0" } else { "-1" }, aria_label: long(d),
                                "data-outside": d.month() != c.month(), aria_selected: selected == Some(d), aria_current: if d == today { "date" },
                                aria_disabled: first.is_some_and(|f| d < f),
                                onclick: move |_| choose.call(d),
                                "{d.day()}"
                            }
                        }
                    }
                }
            }
        }
        if unit == Unit::Minute {
            div { class: "dt-clock",
                label { r#for: "dt-{uid}-clock", "Giờ" }
                input {
                    id: "dt-{uid}-clock", class: "input num", autocomplete: "off", maxlength: 8, value: "{clock_text}",
                    oninput: move |e| clock_text.set(e.value()),
                    onblur: move |_| set_clock.call(()),
                    onkeydown: move |e| if e.key() == Key::Enter {
                        e.prevent_default();
                        set_clock.call(());
                    },
                }
            }
        }
        div { class: "dt-quick",
            for (name , d) in quick {
                button { key: "{name}", r#type: "button", class: "btn-line", disabled: first.is_some_and(|f| d < f),
                    onclick: {
                        let pop = pop.clone();
                        move |_| {
                            onpick.call(make(d));
                            pop.close();
                        }
                    },
                    "{name}"
                }
            }
            if clear && !value.is_empty() {
                button { r#type: "button", class: "btn-ghost",
                    onclick: move |_| {
                        onpick.call(String::new());
                        pop.close();
                    },
                    "Xóa"
                }
            }
        }
    }
}

// Chạy bằng cách tách phần đọc và viết ngày ra một tệp riêng, vì đây là crate nhị phân cho trình duyệt.
#[cfg(test)]
mod tests {
    use super::*;

    /// Thứ Năm 31/12/2026.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 31).unwrap()
    }
    fn day(s: &str) -> Option<String> {
        read(s, Unit::Day, today(), five_pm())
    }
    fn month(s: &str) -> Option<String> {
        read(s, Unit::Month, today(), five_pm())
    }
    fn minute(s: &str) -> Option<String> {
        read(s, Unit::Minute, today(), five_pm())
    }

    #[test]
    fn full_dates() {
        for s in ["25/12/2026", "25-12-2026", "25.12.2026", "25/12/26", " 25 12 2026 ", "25122026", "2026-12-25", "ngày 25/12/2026", "25/12/2026/"] {
            assert_eq!(day(s).as_deref(), Some("2026-12-25"), "{s}");
        }
        for s in ["", "31/2/2026", "12/25/2026", "25/12/202", "25/12/0002", "abc", "25", "1/2/3/4", "25/12/2026 17:00", "25//12"] {
            assert_eq!(day(s), None, "{s}");
        }
    }

    #[test]
    fn missing_year_is_the_nearest() {
        assert_eq!(day("5/1").as_deref(), Some("2027-01-05"));
        assert_eq!(day("25/11").as_deref(), Some("2026-11-25"));
        assert_eq!(day("5/1/27").as_deref(), Some("2027-01-05"));
        // 29/2 chỉ có ở năm nhuận: 2026 không có năm nào gần.
        assert_eq!(day("29/2"), None);
    }

    #[test]
    fn words() {
        for (s, v) in [
            ("hôm nay", "2026-12-31"),
            ("Mai", "2027-01-01"),
            ("ngày mai", "2027-01-01"),
            ("ngày mốt", "2027-01-02"),
            ("hôm qua", "2026-12-30"),
            ("tuần sau", "2027-01-04"),
            ("3 ngày nữa", "2027-01-03"),
            ("2 tuần nữa", "2027-01-14"),
            ("thứ 6", "2027-01-01"),
            ("Thứ Sáu", "2027-01-01"),
            ("t6", "2027-01-01"),
            ("thứ năm", "2026-12-31"),
            ("thứ 5 tới", "2027-01-07"),
            ("thứ 2 tuần này", "2026-12-28"),
            ("thứ 6 tuần sau", "2027-01-08"),
            ("chủ nhật", "2027-01-03"),
            ("CN tuần tới", "2027-01-10"),
        ] {
            assert_eq!(day(s).as_deref(), Some(v), "{s}");
        }
        assert_eq!(day("thứ 8"), None);
        assert_eq!(day("tháng 5"), None);
    }

    #[test]
    fn months() {
        for s in ["12/2026", "12/26", "12-2026", "2026-12", "tháng 12", "Tháng 12/2026", "t12", "12", "122026", "tháng này"] {
            assert_eq!(month(s).as_deref(), Some("2026-12"), "{s}");
        }
        assert_eq!(month("1").as_deref(), Some("2027-01"));
        assert_eq!(month("tháng sau").as_deref(), Some("2027-01"));
        assert_eq!(month("tháng trước").as_deref(), Some("2026-11"));
        for s in ["13/2026", "25/12/2026", "0", "xyz"] {
            assert_eq!(month(s), None, "{s}");
        }
    }

    #[test]
    fn times() {
        for (s, v) in [
            ("25/12/2026 09:30", "2026-12-25T09:30"),
            ("2026-12-25T09:30", "2026-12-25T09:30"),
            ("25/12/2026", "2026-12-25T17:00"),
            ("9h30 mai", "2027-01-01T09:30"),
            ("mai 9h", "2027-01-01T09:00"),
            ("mai lúc 9 giờ", "2027-01-01T09:00"),
            ("3h chiều thứ 6", "2027-01-01T15:00"),
            ("8g tối mai", "2027-01-01T20:00"),
            ("12h chiều nay", "2026-12-31T12:00"),
            ("7h sáng thứ 6 tới", "2027-01-01T07:00"),
            ("8:15", "2026-12-31T08:15"),
        ] {
            assert_eq!(minute(s).as_deref(), Some(v), "{s}");
        }
        for s in ["25/12/2026 25:00", "9:", "mai 9h75", "9h 10h"] {
            assert_eq!(minute(s), None, "{s}");
        }
        // Chỉ sửa ngày thì giữ giờ đang có.
        assert_eq!(read("mai", Unit::Minute, today(), NaiveTime::from_hms_opt(8, 0, 0).unwrap()).as_deref(), Some("2027-01-01T08:00"));
    }

    #[test]
    fn shows_and_reads_back() {
        for (v, unit, text) in [("2026-12-05", Unit::Day, "05/12/2026"), ("2026-02", Unit::Month, "02/2026"), ("2026-12-05T08:05", Unit::Minute, "05/12/2026 08:05")] {
            assert_eq!(show(v, unit), text);
            assert_eq!(read(text, unit, today(), five_pm()).as_deref(), Some(v));
        }
        assert_eq!(show("", Unit::Day), "");
    }
}
