//! Toàn bộ quy tắc phân quyền nằm ở đây.
//!
//! - Chủ sở hữu / quản trị không gian: có quyền quản trị mọi bảng trong không gian.
//! - Thành viên bảng: theo vai trò được gán (quản trị, thành viên, người xem).
//! - Thành viên không gian: xem và tự tham gia bảng ở chế độ "Không gian làm việc" / "Công khai".
//! - Khách: chỉ thấy bảng được thêm vào và bảng công khai.
//! - Người khác: chỉ xem bảng công khai.

use crate::{
    db::Ctx,
    error::{Error, Result, bad},
};
use rusqlite::params;
use tny_shared::*;

pub struct Access {
    pub workspace_id: String,
    pub role: BoardRole,
    pub joined: bool,
    pub can_join: bool,
    pub closed: bool,
    pub observers_can_comment: bool,
}

pub fn ws_role(c: &Ctx, ws: &str) -> Result<Option<WsRole>> {
    ws_role_of(c, ws, c.uid())
}

pub fn ws_role_of(c: &Ctx, ws: &str, user: &str) -> Result<Option<WsRole>> {
    Ok(c.one(
        "SELECT role FROM workspace_members WHERE workspace_id=? AND user_id=?",
        params![ws, user],
        |r| r.get::<_, String>(0),
    )?
    .and_then(|r| WsRole::parse(&r)))
}

pub fn need_ws(c: &Ctx, ws: &str, min: WsRole) -> Result<WsRole> {
    let role = ws_role(c, ws)?.ok_or(Error::NotFound("không gian làm việc"))?;
    if role < min {
        return Err(Error::Forbidden(format!("Việc này cần quyền {} của không gian làm việc.", min.label())));
    }
    Ok(role)
}

/// Quyền thực tế trên bảng, hoặc `NotFound` nếu không được xem (không để lộ bảng có tồn tại).
pub fn access(c: &Ctx, board: &str) -> Result<Access> {
    access_of(c, board, c.uid())?.ok_or(Error::NotFound("bảng"))
}

pub fn access_of(c: &Ctx, board: &str, user: &str) -> Result<Option<Access>> {
    let row = c.one(
        "SELECT b.workspace_id, b.visibility, b.closed, b.observers_can_comment,
                (SELECT role FROM board_members WHERE board_id=b.id AND user_id=?2),
                (SELECT role FROM workspace_members WHERE workspace_id=b.workspace_id AND user_id=?2)
         FROM boards b WHERE b.id=?1",
        params![board, user],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, bool>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        },
    )?;
    let Some((workspace_id, vis, closed, observers_can_comment, direct, ws)) = row else { return Ok(None) };
    let direct = direct.and_then(|r| BoardRole::parse(&r));
    let ws = ws.and_then(|r| WsRole::parse(&r));
    let open_to_ws = vis != "private" && ws.is_some_and(|r| r >= WsRole::Member);
    let role = if ws.is_some_and(|r| r >= WsRole::Admin) {
        Some(BoardRole::Admin)
    } else {
        direct.or((open_to_ws || vis == "public").then_some(BoardRole::Observer))
    };
    Ok(role.map(|role| Access {
        workspace_id,
        role,
        joined: direct.is_some(),
        can_join: direct.is_none() && (open_to_ws || role == BoardRole::Admin),
        closed,
        observers_can_comment,
    }))
}

/// Yêu cầu vai trò tối thiểu để sửa bảng. Bảng đã đóng thì chỉ xem.
pub fn need(c: &Ctx, board: &str, min: BoardRole) -> Result<Access> {
    let a = access(c, board)?;
    if a.role < min {
        return Err(Error::Forbidden(format!("Việc này cần quyền {} của bảng.", min.label())));
    }
    if a.closed && min > BoardRole::Observer {
        return bad("Bảng đã đóng. Hãy mở lại bảng trước khi chỉnh sửa.");
    }
    Ok(a)
}

pub fn edit(c: &Ctx, board: &str) -> Result<Access> {
    need(c, board, BoardRole::Member)
}

pub fn need_comment(c: &Ctx, board: &str) -> Result<Access> {
    let a = access(c, board)?;
    if a.closed {
        return bad("Bảng đã đóng. Hãy mở lại bảng trước khi bình luận.");
    }
    if a.role < BoardRole::Member && !a.observers_can_comment {
        return Err(Error::Forbidden("Người xem không được bình luận ở bảng này.".into()));
    }
    Ok(a)
}

/// Không xem được bảng thì báo "không tìm thấy" giống hệt khi đối tượng không tồn tại.
fn hide(c: &Ctx, board: &str, what: &'static str) -> Result<()> {
    access_of(c, board, c.uid())?.map(|_| ()).ok_or(Error::NotFound(what))
}

/// Bảng chứa đối tượng, tra theo loại. `table` luôn là hằng trong mã nguồn.
pub fn board_of(c: &Ctx, table: &'static str, id: &str) -> Result<String> {
    let (sql, what) = match table {
        "lists" => ("SELECT board_id FROM lists WHERE id=?", "danh sách"),
        "cards" => ("SELECT board_id FROM cards WHERE id=?", "thẻ"),
        "labels" => ("SELECT board_id FROM labels WHERE id=?", "nhãn"),
        "fields" => ("SELECT board_id FROM fields WHERE id=?", "trường tùy chỉnh"),
        "rules" => ("SELECT board_id FROM rules WHERE id=?", "quy tắc"),
        _ => unreachable!("bảng dữ liệu lạ: {table}"),
    };
    let board: String = c.one(sql, [id], |r| r.get(0))?.ok_or(Error::NotFound(what))?;
    hide(c, &board, what)?;
    Ok(board)
}

/// Trả về (bảng, thẻ) của đối tượng con trong thẻ.
pub fn card_of(c: &Ctx, table: &'static str, id: &str) -> Result<(String, String)> {
    let (sql, what) = match table {
        "checklists" => ("SELECT c.board_id, c.id FROM checklists x JOIN cards c ON c.id=x.card_id WHERE x.id=?", "danh sách việc"),
        "checklist_items" => (
            "SELECT c.board_id, c.id FROM checklist_items i JOIN checklists x ON x.id=i.checklist_id JOIN cards c ON c.id=x.card_id WHERE i.id=?",
            "mục việc",
        ),
        "comments" => ("SELECT c.board_id, c.id FROM comments x JOIN cards c ON c.id=x.card_id WHERE x.id=?", "bình luận"),
        "attachments" => ("SELECT c.board_id, c.id FROM attachments x JOIN cards c ON c.id=x.card_id WHERE x.id=?", "tệp đính kèm"),
        _ => unreachable!("bảng dữ liệu lạ: {table}"),
    };
    let (board, card): (String, String) = c.one(sql, [id], |r| Ok((r.get(0)?, r.get(1)?)))?.ok_or(Error::NotFound(what))?;
    hide(c, &board, what)?;
    Ok((board, card))
}
