//! Ngày giờ. Hạn chót lưu theo giờ địa phương dạng `YYYY-MM-DDTHH:MM` nên so sánh chuỗi là đủ.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime};

pub const DT: &str = "%Y-%m-%dT%H:%M";

pub fn now() -> NaiveDateTime {
    Local::now().naive_local()
}
pub fn today() -> NaiveDate {
    now().date()
}
pub fn parse(s: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(s, DT).ok()
}
pub fn fmt(d: NaiveDateTime) -> String {
    d.format(DT).to_string()
}

/// `Hôm nay 17:00`, `Mai`, `25/12`, `25/12/2025`. Bỏ giờ nếu là 17:00 (giờ mặc định).
pub fn short(s: &str) -> String {
    let Some(d) = parse(s) else { return s.to_owned() };
    let t = today();
    let day = match (d.date() - t).num_days() {
        -1 => "Hôm qua".to_owned(),
        0 => "Hôm nay".to_owned(),
        1 => "Mai".to_owned(),
        _ if d.year() == t.year() => d.format("%d/%m").to_string(),
        _ => d.format("%d/%m/%Y").to_string(),
    };
    let time = d.format("%H:%M").to_string();
    if time == "17:00" { day } else { format!("{day} {time}") }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Due {
    Done,
    Overdue,
    /// Trong 24 giờ tới.
    Soon,
    Later,
}

pub fn due_state(due: &str, done: bool) -> Due {
    if done {
        return Due::Done;
    }
    let n = now();
    if due < fmt(n).as_str() {
        Due::Overdue
    } else if due <= fmt(n + Duration::hours(24)).as_str() {
        Due::Soon
    } else {
        Due::Later
    }
}

fn local(ms: i64) -> Option<DateTime<Local>> {
    DateTime::from_timestamp_millis(ms).map(|d| d.with_timezone(&Local))
}

/// `vừa xong`, `5 phút trước`, `3 giờ trước`, `2 ngày trước`, `25/12/2025`.
pub fn ago(ms: i64) -> String {
    let s = (js_sys::Date::now() as i64 - ms) / 1000;
    match s {
        ..60 => "vừa xong".into(),
        60..3600 => format!("{} phút trước", s / 60),
        3600..86_400 => format!("{} giờ trước", s / 3600),
        86_400..604_800 => format!("{} ngày trước", s / 86_400),
        _ => local(ms).map(|d| d.format("%d/%m/%Y").to_string()).unwrap_or_default(),
    }
}

/// `14:05 25/12/2025`, dùng cho chú thích khi rê chuột.
pub fn full(ms: i64) -> String {
    local(ms).map(|d| d.format("%H:%M %d/%m/%Y").to_string()).unwrap_or_default()
}
pub fn date_of(ms: i64) -> Option<NaiveDate> {
    local(ms).map(|d| d.date_naive())
}

/// Thứ Hai của tuần chứa `d`.
pub fn monday(d: NaiveDate) -> NaiveDate {
    d - Duration::days(d.weekday().num_days_from_monday() as i64)
}
pub const WEEKDAYS: [&str; 7] = ["T2", "T3", "T4", "T5", "T6", "T7", "CN"];
