//! Tự động hóa kiểu Butler: khi có sự kiện thì chạy chuỗi hành động.
//! Quy tắc không kích hoạt quy tắc khác, nên không thể lặp vô hạn.

use crate::{
    card,
    db::{Ctx, DT, Out, local_now},
    error::{Error, Result, bad},
};
use chrono::{Duration, NaiveDateTime};
use rusqlite::params;
use tny_shared::*;

pub enum Fired<'a> {
    Created { list_id: &'a str },
    Moved { list_id: &'a str },
    Label { label_id: &'a str },
    Completed,
    ChecklistsDone,
    DueSoon,
    Overdue,
}

fn matches(t: &Trigger, f: &Fired) -> bool {
    match (t, f) {
        (Trigger::CardCreated { list_id: None }, Fired::Created { .. }) => true,
        (Trigger::CardCreated { list_id: Some(a) }, Fired::Created { list_id: b }) => a == b,
        (Trigger::CardMoved { list_id: a }, Fired::Moved { list_id: b }) => a == b,
        (Trigger::LabelAdded { label_id: a }, Fired::Label { label_id: b }) => a == b,
        (Trigger::CardCompleted, Fired::Completed)
        | (Trigger::ChecklistsDone, Fired::ChecklistsDone)
        | (Trigger::DueSoon, Fired::DueSoon)
        | (Trigger::Overdue, Fired::Overdue) => true,
        _ => false,
    }
}

pub fn load(c: &Ctx, board: &str) -> Result<Vec<Rule>> {
    let rows = c.all(
        "SELECT id,name,enabled,trigger,actions,runs FROM rules WHERE board_id=? ORDER BY created_at",
        [board],
        |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?))
        },
    )?;
    rows.into_iter()
        .map(|(id, name, enabled, t, a, runs)| {
            Ok(Rule { id, name, enabled, trigger: serde_json::from_str(&t)?, actions: serde_json::from_str(&a)?, runs })
        })
        .collect()
}

pub fn fire(c: &Ctx, board: &str, card_id: &str, f: Fired) -> Result<()> {
    if c.in_rule.get() {
        return Ok(());
    }
    for rule in load(c, board)? {
        if rule.enabled && matches(&rule.trigger, &f) {
            run(c, board, card_id, &rule)?;
        }
    }
    Ok(())
}

pub fn run(c: &Ctx, board: &str, card_id: &str, rule: &Rule) -> Result<()> {
    let (old_via, old_flag) = (c.via.replace("rule"), c.in_rule.replace(true));
    let res = rule.actions.iter().try_for_each(|a| match apply(c, board, card_id, a) {
        // Nhãn, danh sách hoặc thành viên trong quy tắc có thể đã bị xóa: bỏ qua bước đó.
        Err(Error::NotFound(_) | Error::Bad(_)) => Ok(()),
        other => other,
    });
    c.via.set(old_via);
    c.in_rule.set(old_flag);
    res?;
    c.run("UPDATE rules SET runs=runs+1 WHERE id=?", [&rule.id])?;
    c.emit(Out::Board(board.to_owned()));
    Ok(())
}

fn apply(c: &Ctx, board: &str, id: &str, a: &Action) -> Result<()> {
    match a {
        Action::MoveTo { list_id } => {
            check_list(c, board, list_id)?;
            card::relocate(c, id, list_id, None)
        }
        Action::AddLabel { label_id } => card::set_label(c, id, label_id, true),
        Action::RemoveLabel { label_id } => card::set_label(c, id, label_id, false),
        Action::Assign { user_id } => card::set_member(c, id, user_id, true),
        Action::SetDone { done } => card::patch(c, id, &CardPatch { done: Some(*done), ..Default::default() }),
        Action::DueInDays { days } => {
            let due = (local_now().naive_local().date() + Duration::days(*days)).and_hms_opt(17, 0, 0).unwrap();
            card::patch(c, id, &CardPatch { due: Some(Some(due.format(DT).to_string())), ..Default::default() })
        }
        Action::AddChecklist { name, items } => card::add_checklist(c, id, name, items).map(|_| ()),
        Action::Comment { text } => card::add_comment(c, id, text).map(|_| ()),
        Action::Archive => card::patch(c, id, &CardPatch { archived: Some(true), ..Default::default() }),
    }
}

fn check_list(c: &Ctx, board: &str, list: &str) -> Result<()> {
    if c.count("SELECT count(*) FROM lists WHERE id=? AND board_id=? AND archived=0", params![list, board])? == 0 {
        return Err(Error::NotFound("danh sách"));
    }
    Ok(())
}

fn check_label(c: &Ctx, board: &str, label: &str) -> Result<()> {
    if c.count("SELECT count(*) FROM labels WHERE id=? AND board_id=?", params![label, board])? == 0 {
        return Err(Error::NotFound("nhãn"));
    }
    Ok(())
}

/// Kiểm tra quy tắc chỉ tham chiếu tới đối tượng của chính bảng đó.
pub fn validate(c: &Ctx, board: &str, t: &Trigger, actions: &[Action]) -> Result<()> {
    match t {
        Trigger::CardCreated { list_id: Some(l) } | Trigger::CardMoved { list_id: l } => check_list(c, board, l)?,
        Trigger::LabelAdded { label_id } => check_label(c, board, label_id)?,
        _ => {}
    }
    if actions.is_empty() || actions.len() > 10 {
        return bad("Quy tắc cần từ 1 đến 10 hành động.");
    }
    for a in actions {
        match a {
            Action::MoveTo { list_id } => check_list(c, board, list_id)?,
            Action::AddLabel { label_id } | Action::RemoveLabel { label_id } => check_label(c, board, label_id)?,
            Action::Assign { user_id } => card::check_assignable(c, board, user_id)?,
            Action::DueInDays { days } if !(0..=3650).contains(days) => return bad("Số ngày phải từ 0 đến 3650."),
            // Kiểm tra giống lúc chạy, vì khi chạy thì bước lỗi bị bỏ qua mà không ai biết.
            Action::Comment { text } => {
                card::text(text, "Bình luận tự động", 20_000)?;
            }
            Action::AddChecklist { name, items } => {
                card::text(name, "Tên danh sách việc", 200)?;
                if items.len() > 200 {
                    return bad("Mỗi danh sách việc có tối đa 200 mục.");
                }
                for t in items {
                    card::limit(t.trim(), "Nội dung việc", 1000)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Quét thẻ sắp đến hạn và quá hạn; mỗi mốc chỉ nhắc một lần cho mỗi giá trị hạn.
pub fn scan_due(c: &Ctx) -> Result<()> {
    let now = local_now().naive_local();
    let (now_s, soon) = (now.format(DT).to_string(), (now + Duration::hours(24)).format(DT).to_string());
    let cards = c.all(
        "SELECT c.id, c.board_id, c.title, c.due, c.reminded FROM cards c
         JOIN boards b ON b.id=c.board_id JOIN lists l ON l.id=c.list_id
         WHERE c.due IS NOT NULL AND c.due<=? AND c.done=0 AND c.archived=0 AND l.archived=0 AND b.closed=0 AND b.is_template=0
           AND c.reminded <> 'over:'||c.due",
        [&soon],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)),
    )?;
    for (id, board, title, due, reminded) in cards {
        let over = due <= now_s;
        let mark = format!("{}:{due}", if over { "over" } else { "soon" });
        if reminded == mark {
            continue;
        }
        c.run("UPDATE cards SET reminded=? WHERE id=?", params![mark, id])?;
        let when = NaiveDateTime::parse_from_str(&due, DT).map(|d| d.format("%H:%M ngày %d/%m").to_string()).unwrap_or(due);
        let text = if over { format!("Thẻ “{title}” đã quá hạn ({when}).") } else { format!("Thẻ “{title}” sắp đến hạn lúc {when}.") };
        card::notify_followers(c, &board, &id, &text)?;
        fire(c, &board, &id, if over { Fired::Overdue } else { Fired::DueSoon })?;
    }
    Ok(())
}
