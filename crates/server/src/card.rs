//! Thao tác trên thẻ. Các hàm ở đây KHÔNG kiểm tra quyền: `ops::exec` và quy tắc tự động
//! (chạy với quyền của bảng) đã làm việc đó trước khi gọi.

use crate::{
    db::{Ctx, Out, local_now, new_id, now, parse_dt},
    error::{Error, Result, bad},
    perm,
    rules::{self, Fired},
};
use rusqlite::params;
use tny_shared::*;

pub fn text(s: &str, what: &str, max: usize) -> Result<String> {
    let t = s.trim();
    if t.is_empty() {
        return bad(format!("{what} không được để trống."));
    }
    limit(t, what, max)
}

pub fn limit(s: &str, what: &str, max: usize) -> Result<String> {
    if s.chars().count() > max {
        return bad(format!("{what} dài quá {max} ký tự."));
    }
    Ok(s.to_owned())
}

pub fn log(c: &Ctx, board: &str, card: Option<&str>, text: impl AsRef<str>) -> Result<()> {
    let user = Some(c.uid()).filter(|u| !u.is_empty());
    c.run(
        "INSERT INTO activities(board_id,card_id,user_id,text,via,created_at) VALUES(?,?,?,?,?,?)",
        params![board, card, user, text.as_ref(), c.via.get(), now()],
    )?;
    c.emit(Out::Board(board.to_owned()));
    Ok(())
}

pub fn touch(c: &Ctx, card: &str) -> Result<()> {
    c.run("UPDATE cards SET updated_at=? WHERE id=?", params![now(), card])?;
    Ok(())
}

pub fn notify(c: &Ctx, users: &[String], board: Option<&str>, card: Option<&str>, text: &str) -> Result<()> {
    let actor = Some(c.uid()).filter(|u| !u.is_empty());
    for u in users {
        if u == c.uid() {
            continue;
        }
        // Người đã mất quyền xem bảng thì không nhận thông báo nữa.
        if let Some(b) = board
            && perm::access_of(c, b, u)?.is_none()
        {
            continue;
        }
        c.run(
            "INSERT INTO notifications(user_id,actor_id,board_id,card_id,text,created_at) VALUES(?,?,?,?,?,?)",
            params![u, actor, board, card, text, now()],
        )?;
        c.emit(Out::User(u.clone(), Event::Notify));
    }
    Ok(())
}

fn followers(c: &Ctx, card: &str) -> Result<Vec<String>> {
    c.all(
        "SELECT user_id FROM card_members WHERE card_id=?1 UNION SELECT user_id FROM card_watchers WHERE card_id=?1",
        [card],
        |r| r.get(0),
    )
}

pub fn notify_followers(c: &Ctx, board: &str, card: &str, text: &str) -> Result<()> {
    notify(c, &followers(c, card)?, Some(board), Some(card), text)
}

pub struct Row {
    pub board: String,
    pub list: String,
    pub title: String,
    pub done: bool,
    pub archived: bool,
}

pub fn row(c: &Ctx, id: &str) -> Result<Row> {
    c.one("SELECT board_id,list_id,title,done,archived FROM cards WHERE id=?", [id], |r| {
        Ok(Row { board: r.get(0)?, list: r.get(1)?, title: r.get(2)?, done: r.get(3)?, archived: r.get(4)? })
    })?
    .ok_or(Error::NotFound("thẻ"))
}

fn list_name(c: &Ctx, id: &str) -> Result<String> {
    c.one("SELECT name FROM lists WHERE id=?", [id], |r| r.get(0))?.ok_or(Error::NotFound("danh sách"))
}

/// Vị trí số thực để chèn vào `index` trong dãy đã sắp xếp; dồn lại số khi khoảng cách quá nhỏ.
pub fn pos_at(c: &Ctx, table: &'static str, parent: &str, skip: &str, index: Option<usize>) -> Result<f64> {
    let (select, update) = match table {
        "cards" => (
            "SELECT id,pos FROM cards WHERE list_id=? AND id<>? AND archived=0 ORDER BY pos,id",
            "UPDATE cards SET pos=? WHERE id=?",
        ),
        "lists" => (
            "SELECT id,pos FROM lists WHERE board_id=? AND id<>? AND archived=0 ORDER BY pos,id",
            "UPDATE lists SET pos=? WHERE id=?",
        ),
        _ => unreachable!("bảng dữ liệu lạ: {table}"),
    };
    let mut rows: Vec<(String, f64)> = c.all(select, params![parent, skip], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let i = index.unwrap_or(rows.len()).min(rows.len());
    let gap = |rows: &[(String, f64)]| {
        let lo = if i == 0 { None } else { Some(rows[i - 1].1) };
        match (lo, rows.get(i).map(|r| r.1)) {
            (None, None) => (1024.0, true),
            (Some(a), None) => (a + 1024.0, true),
            (None, Some(b)) => (b - 1024.0, true),
            (Some(a), Some(b)) => ((a + b) / 2.0, b - a > 1e-6),
        }
    };
    let (pos, ok) = gap(&rows);
    if ok {
        return Ok(pos);
    }
    for (n, r) in rows.iter_mut().enumerate() {
        r.1 = (n as f64 + 1.0) * 1024.0;
        c.run(update, params![r.1, r.0])?;
    }
    Ok(gap(&rows).0)
}

pub fn create(c: &Ctx, list: &str, title: &str, description: &str) -> Result<String> {
    let title = text(title, "Tên thẻ", 500)?;
    let description = limit(description, "Mô tả", 50_000)?;
    let (board, archived) = c
        .one("SELECT board_id,archived FROM lists WHERE id=?", [list], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
        .ok_or(Error::NotFound("danh sách"))?;
    if archived {
        return bad("Danh sách đã lưu trữ. Hãy khôi phục trước khi thêm thẻ.");
    }
    let id = new_id();
    let pos = pos_at(c, "cards", list, "", None)?;
    let number = next_number(c, &board)?;
    c.run(
        "INSERT INTO cards(id,board_id,list_id,number,title,description,pos,created_by,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?9)",
        params![id, board, list, number, title, description, pos, c.uid(), now()],
    )?;
    // Trường kỳ báo cáo có bật tự điền.
    c.run(
        "INSERT INTO card_fields SELECT ?1,id,?2 FROM fields WHERE board_id=?3 AND kind='month' AND options LIKE '%\"auto\"%'",
        params![id, local_now().format("%Y-%m").to_string(), board],
    )?;
    log(c, &board, Some(&id), format!("đã tạo thẻ trong {}", list_name(c, list)?))?;
    rules::fire(c, &board, &id, Fired::Created { list_id: list })?;
    Ok(id)
}

pub fn next_number(c: &Ctx, board: &str) -> Result<i64> {
    Ok(c.one("UPDATE boards SET next_number=next_number+1 WHERE id=? RETURNING next_number-1", [board], |r| r.get(0))?.unwrap_or(1))
}

pub fn patch(c: &Ctx, id: &str, p: &CardPatch) -> Result<()> {
    let old = row(c, id)?;
    if let Some(t) = &p.title {
        let t = text(t, "Tên thẻ", 500)?;
        if t != old.title {
            c.run("UPDATE cards SET title=? WHERE id=?", params![t, id])?;
            log(c, &old.board, Some(id), format!("đã đổi tên thẻ từ “{}”", old.title))?;
        }
    }
    if let Some(d) = &p.description {
        c.run("UPDATE cards SET description=? WHERE id=?", params![limit(d.trim_end(), "Mô tả", 50_000)?, id])?;
        log(c, &old.board, Some(id), "đã cập nhật mô tả")?;
    }
    if p.start.is_some() || p.due.is_some() {
        let (cur_start, cur_due) = c
            .one("SELECT start,due FROM cards WHERE id=?", [id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)))?
            .unwrap_or_default();
        let norm = |v: &Option<Option<String>>, cur: Option<String>| match v {
            None => Ok(cur),
            Some(None) => Ok(None),
            Some(Some(s)) => parse_dt(s).map(Some),
        };
        let (start, due) = (norm(&p.start, cur_start)?, norm(&p.due, cur_due.clone())?);
        if let (Some(s), Some(d)) = (&start, &due)
            && s > d
        {
            return bad("Ngày bắt đầu phải trước hạn chót.");
        }
        c.run("UPDATE cards SET start=?, due=? WHERE id=?", params![start, due, id])?;
        if due != cur_due {
            let msg = match &due {
                Some(d) => format!("đã đặt hạn {}", nice_dt(d)),
                None => "đã bỏ hạn chót".to_owned(),
            };
            log(c, &old.board, Some(id), &msg)?;
            notify_followers(c, &old.board, id, &format!("{} {msg} cho “{}”.", c.actor.name, old.title))?;
        }
    }
    if let Some(cover) = &p.cover {
        if let Some(v) = cover {
            let ok = match v.strip_prefix("att:") {
                Some(att) => c.count("SELECT count(*) FROM attachments WHERE id=? AND card_id=? AND is_link=0", params![att, id])? > 0,
                None => is_label_color(v),
            };
            if !ok {
                return bad("Ảnh bìa không hợp lệ.");
            }
        }
        c.run("UPDATE cards SET cover=? WHERE id=?", params![cover, id])?;
    }
    if let Some(a) = p.archived
        && a != old.archived
    {
        // Khôi phục thì đưa về cuối danh sách để không chen vào thứ tự hiện tại.
        let pos = pos_at(c, "cards", &old.list, id, None)?;
        c.run("UPDATE cards SET archived=?, pos=? WHERE id=?", params![a, pos, id])?;
        log(c, &old.board, Some(id), if a { "đã lưu trữ thẻ" } else { "đã khôi phục thẻ" })?;
    }
    touch(c, id)?;
    c.emit(Out::Board(old.board.clone()));
    if let Some(d) = p.done
        && d != old.done
    {
        c.run("UPDATE cards SET done=?, completed_at=? WHERE id=?", params![d, d.then(now), id])?;
        log(c, &old.board, Some(id), if d { "đã đánh dấu hoàn thành" } else { "đã bỏ đánh dấu hoàn thành" })?;
        if d {
            notify_followers(c, &old.board, id, &format!("{} đã hoàn thành “{}”.", c.actor.name, old.title))?;
            rules::fire(c, &old.board, id, Fired::Completed)?;
        }
    }
    Ok(())
}

pub fn nice_dt(s: &str) -> String {
    chrono::NaiveDateTime::parse_from_str(s, crate::db::DT)
        .map(|d| d.format("%H:%M ngày %d/%m/%Y").to_string())
        .unwrap_or_else(|_| s.to_owned())
}

/// Chuyển thẻ, kể cả sang bảng khác (nhãn được ghép theo tên và màu).
pub fn relocate(c: &Ctx, id: &str, list: &str, index: Option<usize>) -> Result<()> {
    let old = row(c, id)?;
    let (dest, archived) = c
        .one("SELECT board_id,archived FROM lists WHERE id=?", [list], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?
        .ok_or(Error::NotFound("danh sách"))?;
    if archived {
        return bad("Không thể chuyển thẻ vào danh sách đã lưu trữ.");
    }
    let pos = pos_at(c, "cards", list, id, index)?;
    c.run("UPDATE cards SET list_id=?, pos=?, updated_at=? WHERE id=?", params![list, pos, now(), id])?;
    if dest != old.board {
        let number = next_number(c, &dest)?;
        c.run("UPDATE cards SET board_id=?, number=? WHERE id=?", params![dest, number, id])?;
        remap_labels(c, id, &dest)?;
        c.run("DELETE FROM card_fields WHERE card_id=?", [id])?;
        for u in c.all("SELECT user_id FROM card_members WHERE card_id=?", [id], |r| r.get::<_, String>(0))? {
            if check_assignable(c, &dest, &u).is_err() {
                c.run("DELETE FROM card_members WHERE card_id=? AND user_id=?", params![id, u])?;
            }
        }
        for (item, u) in c.all(
            "SELECT i.id,i.assignee FROM checklist_items i JOIN checklists x ON x.id=i.checklist_id WHERE x.card_id=? AND i.assignee IS NOT NULL",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )? {
            if check_assignable(c, &dest, &u).is_err() {
                c.run("UPDATE checklist_items SET assignee=NULL WHERE id=?", [item])?;
            }
        }
        log(c, &old.board, None, format!("đã chuyển thẻ “{}” sang bảng khác", old.title))?;
    }
    if list != old.list {
        let to = list_name(c, list)?;
        log(c, &dest, Some(id), format!("đã chuyển thẻ từ {} sang {to}", list_name(c, &old.list)?))?;
        notify_followers(c, &dest, id, &format!("{} đã chuyển “{}” sang {to}.", c.actor.name, old.title))?;
        rules::fire(c, &dest, id, Fired::Moved { list_id: list })?;
    }
    c.emit(Out::Board(dest));
    Ok(())
}

fn remap_labels(c: &Ctx, card: &str, dest: &str) -> Result<()> {
    let old = c.all(
        "SELECT l.id,l.name,l.color FROM card_labels cl JOIN labels l ON l.id=cl.label_id WHERE cl.card_id=?",
        [card],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)),
    )?;
    c.run("DELETE FROM card_labels WHERE card_id=?", [card])?;
    for (_, name, color) in old {
        let id = find_or_create_label(c, dest, &name, &color)?;
        c.run("INSERT OR IGNORE INTO card_labels(card_id,label_id) VALUES(?,?)", params![card, id])?;
    }
    Ok(())
}

pub fn find_or_create_label(c: &Ctx, board: &str, name: &str, color: &str) -> Result<String> {
    if let Some(id) = c.one("SELECT id FROM labels WHERE board_id=? AND name=? AND color=?", params![board, name, color], |r| r.get(0))? {
        return Ok(id);
    }
    let id = new_id();
    c.run("INSERT INTO labels(id,board_id,name,color) VALUES(?,?,?,?)", params![id, board, name, color])?;
    Ok(id)
}

pub fn set_label(c: &Ctx, id: &str, label: &str, on: bool) -> Result<()> {
    let card = row(c, id)?;
    let name = c
        .one("SELECT name,color FROM labels WHERE id=? AND board_id=?", params![label, card.board], |r| {
            let (n, col): (String, String) = (r.get(0)?, r.get(1)?);
            Ok(if n.is_empty() { col } else { n })
        })?
        .ok_or(Error::NotFound("nhãn"))?;
    let changed = if on {
        c.run("INSERT OR IGNORE INTO card_labels(card_id,label_id) VALUES(?,?)", params![id, label])?
    } else {
        c.run("DELETE FROM card_labels WHERE card_id=? AND label_id=?", params![id, label])?
    };
    if changed > 0 {
        touch(c, id)?;
        log(c, &card.board, Some(id), format!("đã {} nhãn {name}", if on { "gắn" } else { "gỡ" }))?;
        if on {
            rules::fire(c, &card.board, id, Fired::Label { label_id: label })?;
        }
    }
    Ok(())
}

/// Chỉ giao việc cho người xem được bảng (thành viên bảng hoặc quản trị không gian).
pub fn check_assignable(c: &Ctx, board: &str, user: &str) -> Result<()> {
    match perm::access_of(c, board, user)? {
        Some(a) if a.joined || a.role == BoardRole::Admin => Ok(()),
        _ => bad("Người này chưa là thành viên của bảng."),
    }
}

pub fn user_name(c: &Ctx, id: &str) -> Result<String> {
    c.one("SELECT name FROM users WHERE id=?", [id], |r| r.get(0))?.ok_or(Error::NotFound("người dùng"))
}

pub fn set_member(c: &Ctx, id: &str, user: &str, on: bool) -> Result<()> {
    let card = row(c, id)?;
    let name = user_name(c, user)?;
    let changed = if on {
        check_assignable(c, &card.board, user)?;
        c.run("INSERT OR IGNORE INTO card_members(card_id,user_id) VALUES(?,?)", params![id, user])?
    } else {
        c.run("DELETE FROM card_members WHERE card_id=? AND user_id=?", params![id, user])?
    };
    if changed > 0 {
        touch(c, id)?;
        log(c, &card.board, Some(id), format!("đã {} {name}", if on { "giao thẻ cho" } else { "gỡ khỏi thẻ:" }))?;
        if on {
            let msg = format!("{} đã giao cho bạn thẻ “{}”.", c.actor.name, card.title);
            notify(c, &[user.to_owned()], Some(&card.board), Some(id), &msg)?;
        }
    }
    Ok(())
}

pub fn add_checklist(c: &Ctx, card: &str, name: &str, items: &[String]) -> Result<String> {
    let board = row(c, card)?.board;
    let name = text(name, "Tên danh sách việc", 200)?;
    if items.len() > 200 {
        return bad("Mỗi danh sách việc có tối đa 200 mục.");
    }
    let id = new_id();
    c.run(
        "INSERT INTO checklists(id,card_id,name,pos) VALUES(?1,?2,?3,(SELECT ifnull(max(pos),0)+1 FROM checklists WHERE card_id=?2))",
        params![id, card, name],
    )?;
    for t in items.iter().filter(|t| !t.trim().is_empty()) {
        add_item(c, &id, t)?;
    }
    touch(c, card)?;
    log(c, &board, Some(card), format!("đã thêm danh sách việc “{name}”"))?;
    Ok(id)
}

pub fn add_item(c: &Ctx, checklist: &str, t: &str) -> Result<String> {
    let id = new_id();
    c.run(
        "INSERT INTO checklist_items(id,checklist_id,text,pos) VALUES(?1,?2,?3,(SELECT ifnull(max(pos),0)+1 FROM checklist_items WHERE checklist_id=?2))",
        params![id, checklist, text(t, "Nội dung việc", 1000)?],
    )?;
    Ok(id)
}

pub fn add_comment(c: &Ctx, card: &str, body: &str) -> Result<String> {
    let r = row(c, card)?;
    let body = text(body, "Bình luận", 20_000)?;
    if c.uid().is_empty() {
        // Quy tắc chạy nền không có người thực hiện: ghi vào hoạt động thay cho bình luận.
        log(c, &r.board, Some(card), format!("ghi chú tự động: {body}"))?;
        return Ok(String::new());
    }
    let id = new_id();
    c.run("INSERT INTO comments(id,card_id,user_id,text,created_at) VALUES(?,?,?,?,?)", params![id, card, c.uid(), body, now()])?;
    touch(c, card)?;
    log(c, &r.board, Some(card), "đã bình luận")?;
    let people = c.all(
        "SELECT u.id,u.name FROM board_members m JOIN users u ON u.id=m.user_id WHERE m.board_id=?1
         UNION SELECT u.id,u.name FROM workspace_members m JOIN users u ON u.id=m.user_id
         JOIN boards b ON b.workspace_id=m.workspace_id WHERE b.id=?1 AND m.role IN ('owner','admin')",
        [&r.board],
        |x| Ok((x.get::<_, String>(0)?, x.get::<_, String>(1)?)),
    )?;
    let mentioned = mentions(&body, &people);
    let who = &c.actor.name;
    notify(c, &mentioned, Some(&r.board), Some(card), &format!("{who} nhắc đến bạn trong “{}”.", r.title))?;
    let rest: Vec<String> = followers(c, card)?.into_iter().filter(|u| !mentioned.contains(u)).collect();
    notify(c, &rest, Some(&r.board), Some(card), &format!("{who} đã bình luận trong “{}”.", r.title))?;
    Ok(id)
}

/// Những người được nhắc bằng `@Tên`. Lấy tên dài nhất khớp trọn từ, để “@An Bình” không nhắc nhầm “An”.
fn mentions(body: &str, people: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (i, _) in body.match_indices('@') {
        let hit = |n: &str| body[i + 1..].strip_prefix(n).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric));
        let found: Vec<_> = people.iter().filter(|(_, n)| hit(n)).collect();
        let longest = found.iter().map(|(_, n)| n.len()).max();
        for (id, n) in found {
            if Some(n.len()) == longest && !out.contains(id) {
                out.push(id.clone());
            }
        }
    }
    out
}

/// Sao chép thẻ cùng nhãn, thành viên, trường và danh sách việc (không gồm bình luận, tệp).
pub fn copy(c: &Ctx, id: &str, list: &str, dest: &str, title: &str, pos: f64) -> Result<String> {
    let src = row(c, id)?.board;
    let new = new_id();
    let number = next_number(c, dest)?;
    c.run(
        "INSERT INTO cards(id,board_id,list_id,number,title,description,pos,start,due,done,cover,created_by,created_at,updated_at,completed_at)
         SELECT ?1,?2,?3,?4,?5,description,?6,start,due,done,CASE WHEN cover LIKE 'att:%' THEN NULL ELSE cover END,?7,?8,?8,completed_at FROM cards WHERE id=?9",
        params![new, dest, list, number, title, pos, c.uid(), now(), id],
    )?;
    c.run("INSERT INTO card_labels SELECT ?1,label_id FROM card_labels WHERE card_id=?2", params![new, id])?;
    if src == dest {
        c.run("INSERT INTO card_members SELECT ?1,user_id FROM card_members WHERE card_id=?2", params![new, id])?;
        c.run("INSERT INTO card_fields SELECT ?1,field_id,value FROM card_fields WHERE card_id=?2", params![new, id])?;
    } else {
        remap_labels(c, &new, dest)?;
    }
    for (cl, name, p) in
        c.all("SELECT id,name,pos FROM checklists WHERE card_id=? ORDER BY pos", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?)))?
    {
        let ncl = new_id();
        c.run("INSERT INTO checklists(id,card_id,name,pos) VALUES(?,?,?,?)", params![ncl, new, name, p])?;
        for (t, d, p) in c.all("SELECT text,done,pos FROM checklist_items WHERE checklist_id=?", [&cl], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, f64>(2)?))
        })? {
            c.run("INSERT INTO checklist_items(id,checklist_id,text,done,pos) VALUES(?,?,?,?,?)", params![new_id(), ncl, t, d, p])?;
        }
    }
    Ok(new)
}
