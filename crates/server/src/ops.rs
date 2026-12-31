//! Thực thi [`Cmd`]: kiểm tra quyền rồi ghi dữ liệu. Web, AI và MCP đều đi qua đây.

use crate::{
    auth,
    card::{self, limit, log, notify, pos_at, text},
    db::{Ctx, Out, local_now, new_id, new_secret, now, parse_dt, sha},
    error::{Error, Result, bad},
    perm::{access, access_of, board_of, card_of, edit, need, need_comment, need_ws, ws_role_of},
    query,
    rules::{self, Fired},
};
use rusqlite::params;
use std::collections::HashMap;
use serde_json::{Value, json};
use tny_shared::*;

const DAY: i64 = 86_400_000;

fn id(v: impl Into<String>) -> Result<Value> {
    Ok(json!({ "id": v.into() }))
}
fn ok() -> Result<Value> {
    Ok(json!({}))
}

fn is_account_cmd(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::UpdateProfile { .. }
            | Cmd::ChangePassword { .. }
            | Cmd::CreateToken { .. }
            | Cmd::RevokeToken { .. }
            | Cmd::AcceptInvite { .. }
            | Cmd::CreateInvite { .. }
            | Cmd::AdminSetUser { .. }
            | Cmd::AdminResetPassword { .. }
            | Cmd::AdminSetRegistration { .. }
    )
}

pub fn exec(c: &Ctx, cmd: Cmd) -> Result<Value> {
    if !c.actor.can_write {
        return Err(Error::Forbidden("Token này chỉ có quyền đọc.".into()));
    }
    if c.actor.is_token && is_account_cmd(&cmd) {
        return Err(Error::Forbidden("Không thể quản lý tài khoản bằng token API. Hãy đăng nhập trên web.".into()));
    }
    match cmd {
        // ── Tài khoản ──────────────────────────────────────────────
        Cmd::UpdateProfile { name, color } => {
            if !is_label_color(&color) {
                return bad("Màu không hợp lệ.");
            }
            c.run("UPDATE users SET name=?, color=? WHERE id=?", params![text(&name, "Tên", 80)?, color, c.uid()])?;
            c.emit(Out::User(c.uid().into(), Event::Home));
            ok()
        }
        Cmd::ChangePassword { current, new } => {
            let hash: String = c.one("SELECT password_hash FROM users WHERE id=?", [c.uid()], |r| r.get(0))?.ok_or(Error::Unauthorized)?;
            if hash.is_empty() {
                return bad("Tài khoản này đăng nhập bằng SSO nên không có mật khẩu để đổi.");
            }
            if !auth::verify(&current, &hash) {
                return bad("Mật khẩu hiện tại không đúng.");
            }
            auth::set_password(c, c.uid(), &new)?;
            ok()
        }
        Cmd::CreateToken { name, scope } => {
            // Mã tổ chức nằm ngay trong token, để API và MCP dùng được ở mọi địa chỉ.
            let secret = if c.tenant.is_empty() { format!("tny_{}", new_secret()) } else { format!("tny_{}_{}", c.tenant, new_secret()) };
            let tid = new_id();
            c.run(
                "INSERT INTO api_tokens(id,user_id,name,token_hash,prefix,scope,created_at) VALUES(?,?,?,?,?,?,?)",
                params![tid, c.uid(), text(&name, "Tên token", 80)?, sha(&secret), &secret[..secret.len() - 58], scope.as_str(), now()],
            )?;
            Ok(json!({ "id": tid, "token": secret }))
        }
        Cmd::RevokeToken { id } => {
            c.run("DELETE FROM api_tokens WHERE id=? AND user_id=?", params![id, c.uid()])?;
            ok()
        }
        Cmd::ReadNotifications { id } => {
            c.run("UPDATE notifications SET read=1 WHERE user_id=?1 AND (?2 IS NULL OR id=?2)", params![c.uid(), id])?;
            c.emit(Out::User(c.uid().into(), Event::Notify));
            ok()
        }

        // ── Không gian làm việc ────────────────────────────────────
        Cmd::CreateWorkspace { name, description } => {
            let wid = new_id();
            c.run(
                "INSERT INTO workspaces(id,name,description,created_at) VALUES(?,?,?,?)",
                params![wid, text(&name, "Tên không gian", 120)?, limit(description.trim(), "Mô tả", 2000)?, now()],
            )?;
            c.run("INSERT INTO workspace_members VALUES(?,?,'owner')", params![wid, c.uid()])?;
            c.emit(Out::User(c.uid().into(), Event::Home));
            id(wid)
        }
        Cmd::UpdateWorkspace { id: wid, name, description } => {
            need_ws(c, &wid, WsRole::Admin)?;
            c.run(
                "UPDATE workspaces SET name=?, description=? WHERE id=?",
                params![text(&name, "Tên không gian", 120)?, limit(description.trim(), "Mô tả", 2000)?, wid],
            )?;
            ws_changed(c, &wid)
        }
        Cmd::DeleteWorkspace { id: wid } => {
            need_ws(c, &wid, WsRole::Owner)?;
            if c.count("SELECT count(*) FROM boards WHERE workspace_id=?", [&wid])? > 0 {
                return bad("Hãy xóa hết các bảng trong không gian này trước.");
            }
            ws_changed(c, &wid)?;
            c.run("DELETE FROM workspaces WHERE id=?", [&wid])?;
            ok()
        }
        Cmd::AddWorkspaceMember { id: wid, email, role } => {
            let mine = need_ws(c, &wid, WsRole::Admin)?;
            check_grant(mine, role)?;
            let user = find_user(c, &email)?;
            if ws_role_of(c, &wid, &user)?.is_some() {
                return bad("Người này đã ở trong không gian làm việc.");
            }
            c.run("INSERT INTO workspace_members VALUES(?,?,?)", params![wid, user, role.as_str()])?;
            let name: String = c.one("SELECT name FROM workspaces WHERE id=?", [&wid], |r| r.get(0))?.unwrap_or_default();
            notify(c, &[user], None, None, &format!("{} đã thêm bạn vào không gian {name}.", c.actor.name))?;
            ws_changed(c, &wid)
        }
        Cmd::SetWorkspaceRole { id: wid, user_id, role } => {
            let mine = need_ws(c, &wid, WsRole::Admin)?;
            let theirs = ws_role_of(c, &wid, &user_id)?.ok_or(Error::NotFound("thành viên"))?;
            check_grant(mine, role)?;
            check_grant(mine, theirs)?;
            if theirs == WsRole::Owner && role != WsRole::Owner {
                keep_an_owner(c, &wid)?;
            }
            c.run("UPDATE workspace_members SET role=? WHERE workspace_id=? AND user_id=?", params![role.as_str(), wid, user_id])?;
            prune_invites(c, &user_id)?;
            ws_changed(c, &wid)
        }
        Cmd::RemoveWorkspaceMember { id: wid, user_id } => {
            let mine = need_ws(c, &wid, if user_id == c.uid() { WsRole::Guest } else { WsRole::Admin })?;
            let theirs = ws_role_of(c, &wid, &user_id)?.ok_or(Error::NotFound("thành viên"))?;
            check_grant(mine, theirs)?;
            if theirs == WsRole::Owner {
                keep_an_owner(c, &wid)?;
            }
            ws_changed(c, &wid)?;
            c.run("DELETE FROM workspace_members WHERE workspace_id=? AND user_id=?", params![wid, user_id])?;
            c.run("DELETE FROM board_members WHERE user_id=? AND board_id IN (SELECT id FROM boards WHERE workspace_id=?)", params![user_id, wid])?;
            c.run(
                "DELETE FROM card_members WHERE user_id=? AND card_id IN (SELECT c.id FROM cards c JOIN boards b ON b.id=c.board_id WHERE b.workspace_id=?)",
                params![user_id, wid],
            )?;
            prune_invites(c, &user_id)?;
            ok()
        }
        Cmd::CreateInvite { workspace_id, role, board_id, board_role } => {
            let mine = need_ws(c, &workspace_id, WsRole::Guest)?;
            if let Some(b) = &board_id {
                let a = need(c, b, BoardRole::Admin)?;
                if a.workspace_id != workspace_id {
                    return bad("Bảng không thuộc không gian này.");
                }
            }
            // Quản trị bảng (không phải quản trị không gian) chỉ mời được khách vào đúng bảng của mình.
            if mine < WsRole::Admin {
                if board_id.is_none() || role != WsRole::Guest {
                    return Err(Error::Forbidden("Bạn chỉ có thể mời khách vào bảng mình quản trị.".into()));
                }
            } else {
                check_grant(mine, role)?;
            }
            let token = new_secret();
            let iid = new_id();
            let board_role = board_id.as_ref().map(|_| board_role.unwrap_or(BoardRole::Member).as_str());
            c.run(
                "INSERT INTO invites(id,token_hash,workspace_id,role,board_id,board_role,created_by,created_at,expires_at) VALUES(?,?,?,?,?,?,?,?,?)",
                params![iid, sha(&token), workspace_id, role.as_str(), board_id, board_role, c.uid(), now(), now() + 7 * DAY],
            )?;
            Ok(json!({ "id": iid, "token": token }))
        }
        Cmd::RevokeInvite { id } => {
            let (ws, by) = c
                .one("SELECT workspace_id,created_by FROM invites WHERE id=?", [&id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .ok_or(Error::NotFound("lời mời"))?;
            if by != c.uid() {
                need_ws(c, &ws, WsRole::Admin)?;
            }
            c.run("DELETE FROM invites WHERE id=?", [&id])?;
            ok()
        }
        Cmd::AcceptInvite { token } => accept_invite(c, c.uid(), &token),

        // ── Bảng ───────────────────────────────────────────────────
        Cmd::CreateBoard { workspace_id, name, background, visibility, lists } => {
            need_ws(c, &workspace_id, WsRole::Member)?;
            let bid = insert_board(c, &workspace_id, &name, &background, visibility)?;
            for l in lists.iter().take(50) {
                insert_list(c, &bid, l)?;
            }
            id(bid)
        }
        Cmd::CopyBoard { id: src, workspace_id, name, with_cards } => {
            need(c, &src, BoardRole::Observer)?;
            need_ws(c, &workspace_id, WsRole::Member)?;
            let (bg, vis) = c
                .one("SELECT background,visibility FROM boards WHERE id=?", [&src], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .ok_or(Error::NotFound("bảng"))?;
            // Bản sao của bảng riêng tư vẫn riêng tư, để nội dung không lộ ra cả không gian.
            // Ảnh nền thuộc về bảng gốc; bản sao dùng màu mặc định.
            let bg = if is_background(&bg) { bg } else { "teal".to_owned() };
            let vis = if vis == "private" { Visibility::Private } else { Visibility::Workspace };
            let bid = insert_board(c, &workspace_id, &name, &bg, vis)?;
            c.run("UPDATE boards SET description=(SELECT description FROM boards WHERE id=?) WHERE id=?", params![src, bid])?;
            c.run("DELETE FROM labels WHERE board_id=?", [&bid])?;
            // id cũ → id mới, để trường tùy chỉnh và quy tắc trỏ sang đúng đối tượng của bảng mới.
            let mut ids = HashMap::new();
            for l in query::labels(c, &src)? {
                let new = card::find_or_create_label(c, &bid, &l.name, &l.color)?;
                ids.insert(l.id, new);
            }
            for f in c.all("SELECT id FROM fields WHERE board_id=? ORDER BY pos", [&src], |r| r.get::<_, String>(0))? {
                let new = new_id();
                c.run("INSERT INTO fields SELECT ?,?,name,kind,options,pos FROM fields WHERE id=?", params![new, bid, f])?;
                ids.insert(f, new);
            }
            let lists = c.all("SELECT id,name,wip_limit FROM lists WHERE board_id=? AND archived=0 ORDER BY pos", [&src], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?))
            })?;
            for (l, n, limit) in lists {
                let nl = insert_list(c, &bid, &n)?;
                c.run("UPDATE lists SET wip_limit=? WHERE id=?", params![limit, nl])?;
                if with_cards {
                    copy_cards(c, &l, &nl, &bid, &ids)?;
                }
                ids.insert(l, nl);
            }
            let rules = c.all("SELECT name,enabled,trigger,actions FROM rules WHERE board_id=? ORDER BY created_at", [&src], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
            })?;
            let remap = |json: String| ids.iter().fold(json, |j, (old, new)| j.replace(&format!("\"{old}\""), &format!("\"{new}\"")));
            for (name, enabled, t, a) in rules {
                c.run(
                    "INSERT INTO rules(id,board_id,name,enabled,trigger,actions,created_at) VALUES(?,?,?,?,?,?,?)",
                    params![new_id(), bid, name, enabled, remap(t), remap(a), now()],
                )?;
            }
            id(bid)
        }
        Cmd::UpdateBoard { id: bid, patch: p } => {
            let a = access(c, &bid)?;
            if a.role < BoardRole::Admin {
                return Err(Error::Forbidden("Việc này cần quyền Quản trị của bảng.".into()));
            }
            if a.closed && p.closed != Some(false) {
                return bad("Bảng đã đóng. Hãy mở lại bảng trước khi chỉnh sửa.");
            }
            if let Some(n) = &p.name {
                c.run("UPDATE boards SET name=? WHERE id=?", params![text(n, "Tên bảng", 200)?, bid])?;
                log(c, &bid, None, "đã đổi tên bảng")?;
            }
            if let Some(d) = &p.description {
                c.run("UPDATE boards SET description=? WHERE id=?", params![limit(d.trim(), "Mô tả", 10_000)?, bid])?;
            }
            if let Some(b) = &p.background {
                if !is_background(b) {
                    return bad("Nền bảng không hợp lệ.");
                }
                c.remove_files.borrow_mut().extend(crate::brand::board_image(c, &bid)?);
                c.run("UPDATE boards SET background=? WHERE id=?", params![b, bid])?;
            }
            if let Some(v) = p.visibility {
                c.run("UPDATE boards SET visibility=? WHERE id=?", params![v.as_str(), bid])?;
                log(c, &bid, None, format!("đã đổi chế độ hiển thị thành {}", v.label()))?;
            }
            if let Some(v) = p.observers_can_comment {
                c.run("UPDATE boards SET observers_can_comment=? WHERE id=?", params![v, bid])?;
            }
            if let Some(v) = p.is_template {
                c.run("UPDATE boards SET is_template=? WHERE id=?", params![v, bid])?;
            }
            if let Some(v) = p.closed {
                c.run("UPDATE boards SET closed=? WHERE id=?", params![v, bid])?;
                log(c, &bid, None, if v { "đã đóng bảng" } else { "đã mở lại bảng" })?;
            }
            c.emit(Out::Board(bid));
            ws_changed(c, &a.workspace_id)
        }
        Cmd::DeleteBoard { id: bid } => {
            let a = access(c, &bid)?;
            if a.role < BoardRole::Admin {
                return Err(Error::Forbidden("Chỉ quản trị bảng mới xóa được bảng.".into()));
            }
            if !a.closed {
                return bad("Hãy đóng bảng trước khi xóa vĩnh viễn.");
            }
            drop_files(c, "SELECT a.id FROM attachments a JOIN cards c ON c.id=a.card_id WHERE c.board_id=? AND a.is_link=0", &bid)?;
            c.remove_files.borrow_mut().extend(crate::brand::board_image(c, &bid)?);
            c.run("DELETE FROM boards WHERE id=?", [&bid])?;
            ws_changed(c, &a.workspace_id)
        }
        Cmd::StarBoard { id: bid, starred } => {
            need(c, &bid, BoardRole::Observer)?;
            if starred {
                c.run("INSERT OR IGNORE INTO board_stars VALUES(?,?)", params![bid, c.uid()])?;
            } else {
                c.run("DELETE FROM board_stars WHERE board_id=? AND user_id=?", params![bid, c.uid()])?;
            }
            c.emit(Out::User(c.uid().into(), Event::Home));
            ok()
        }
        Cmd::JoinBoard { id: bid } => {
            let a = access(c, &bid)?;
            if !a.can_join {
                return bad("Bạn không thể tự tham gia bảng này.");
            }
            if a.closed {
                return bad("Bảng đã đóng. Hãy mở lại bảng trước khi tham gia.");
            }
            c.run("INSERT OR IGNORE INTO board_members VALUES(?,?,?)", params![bid, c.uid(), if a.role == BoardRole::Admin { "admin" } else { "member" }])?;
            log(c, &bid, None, "đã tham gia bảng")?;
            ok()
        }
        Cmd::AddBoardMember { id: bid, email, role } => {
            let a = need(c, &bid, BoardRole::Admin)?;
            let user = find_user(c, &email)?;
            c.run("INSERT OR IGNORE INTO workspace_members VALUES(?,?,'guest')", params![a.workspace_id, user])?;
            c.run(
                "INSERT INTO board_members VALUES(?,?,?) ON CONFLICT(board_id,user_id) DO UPDATE SET role=excluded.role",
                params![bid, user, role.as_str()],
            )?;
            prune_invites(c, &user)?;
            log(c, &bid, None, format!("đã thêm {} vào bảng", card::user_name(c, &user)?))?;
            let name: String = c.one("SELECT name FROM boards WHERE id=?", [&bid], |r| r.get(0))?.unwrap_or_default();
            notify(c, std::slice::from_ref(&user), Some(&bid), None, &format!("{} đã thêm bạn vào bảng {name}.", c.actor.name))?;
            c.emit(Out::User(user, Event::Home));
            ok()
        }
        Cmd::SetBoardRole { id: bid, user_id, role } => {
            need(c, &bid, BoardRole::Admin)?;
            if c.run("UPDATE board_members SET role=? WHERE board_id=? AND user_id=?", params![role.as_str(), bid, user_id])? == 0 {
                return Err(Error::NotFound("thành viên"));
            }
            prune_invites(c, &user_id)?;
            log(c, &bid, None, format!("đã đổi vai trò của {} thành {}", card::user_name(c, &user_id)?, role.label()))?;
            ok()
        }
        Cmd::RemoveBoardMember { id: bid, user_id } => {
            need(c, &bid, if user_id == c.uid() { BoardRole::Observer } else { BoardRole::Admin })?;
            if c.run("DELETE FROM board_members WHERE board_id=? AND user_id=?", params![bid, user_id])? == 0 {
                return Err(Error::NotFound("thành viên"));
            }
            prune_invites(c, &user_id)?;
            c.run("DELETE FROM card_members WHERE user_id=? AND card_id IN (SELECT id FROM cards WHERE board_id=?)", params![user_id, bid])?;
            log(c, &bid, None, format!("đã gỡ {} khỏi bảng", card::user_name(c, &user_id)?))?;
            c.emit(Out::User(user_id, Event::Home));
            ok()
        }

        // ── Danh sách ──────────────────────────────────────────────
        Cmd::CreateList { board_id, name } => {
            edit(c, &board_id)?;
            let lid = insert_list(c, &board_id, &name)?;
            log(c, &board_id, None, format!("đã thêm danh sách {}", name.trim()))?;
            id(lid)
        }
        Cmd::RenameList { id: l, name } => {
            let b = edit_of(c, "lists", &l)?;
            c.run("UPDATE lists SET name=? WHERE id=?", params![text(&name, "Tên danh sách", 200)?, l])?;
            log(c, &b, None, format!("đã đổi tên danh sách thành {}", name.trim()))?;
            ok()
        }
        Cmd::MoveList { id: l, index } => {
            let b = edit_of(c, "lists", &l)?;
            let pos = pos_at(c, "lists", &b, &l, Some(index))?;
            c.run("UPDATE lists SET pos=? WHERE id=?", params![pos, l])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::SetListLimit { id: l, limit } => {
            let b = edit_of(c, "lists", &l)?;
            if limit.is_some_and(|n| !(1..=999).contains(&n)) {
                return bad("Giới hạn phải từ 1 đến 999 thẻ.");
            }
            c.run("UPDATE lists SET wip_limit=? WHERE id=?", params![limit, l])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::ArchiveList { id: l, archived } => {
            let b = edit_of(c, "lists", &l)?;
            let pos = pos_at(c, "lists", &b, &l, None)?;
            c.run("UPDATE lists SET archived=?1, pos=CASE WHEN ?1 THEN pos ELSE ?2 END WHERE id=?3", params![archived, pos, l])?;
            let name: String = c.one("SELECT name FROM lists WHERE id=?", [&l], |r| r.get(0))?.unwrap_or_default();
            log(c, &b, None, format!("đã {} danh sách {name}", if archived { "lưu trữ" } else { "khôi phục" }))?;
            ok()
        }
        Cmd::CopyList { id: l, name } => {
            let b = edit_of(c, "lists", &l)?;
            let nl = insert_list(c, &b, &name)?;
            copy_cards(c, &l, &nl, &b, &HashMap::new())?;
            log(c, &b, None, format!("đã sao chép danh sách thành {}", name.trim()))?;
            id(nl)
        }
        Cmd::SortList { id: l, by } => {
            let b = edit_of(c, "lists", &l)?;
            let sql = match by {
                SortBy::Due => "SELECT id FROM cards WHERE list_id=? AND archived=0 ORDER BY due IS NULL, due, pos",
                SortBy::Title => "SELECT id FROM cards WHERE list_id=? AND archived=0 ORDER BY fold(title), pos",
                SortBy::Newest => "SELECT id FROM cards WHERE list_id=? AND archived=0 ORDER BY created_at DESC, pos",
                SortBy::Oldest => "SELECT id FROM cards WHERE list_id=? AND archived=0 ORDER BY created_at, pos",
            };
            for (i, cid) in c.all(sql, [&l], |r| r.get::<_, String>(0))?.into_iter().enumerate() {
                c.run("UPDATE cards SET pos=? WHERE id=?", params![(i as f64 + 1.0) * 1024.0, cid])?;
            }
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::MoveAllCards { from, to } => {
            let b = edit_of(c, "lists", &from)?;
            if board_of(c, "lists", &to)? != b {
                return bad("Hai danh sách phải cùng một bảng.");
            }
            if from != to {
                for cid in c.all("SELECT id FROM cards WHERE list_id=? AND archived=0 ORDER BY pos", [&from], |r| r.get::<_, String>(0))? {
                    card::relocate(c, &cid, &to, None)?;
                }
            }
            ok()
        }
        Cmd::ArchiveAllCards { list_id } => {
            let b = edit_of(c, "lists", &list_id)?;
            let n = c.run("UPDATE cards SET archived=1, updated_at=? WHERE list_id=? AND archived=0", params![now(), list_id])?;
            log(c, &b, None, format!("đã lưu trữ {n} thẻ trong một danh sách"))?;
            ok()
        }

        // ── Thẻ ────────────────────────────────────────────────────
        Cmd::CreateCard { list_id, title, description } => {
            edit_of(c, "lists", &list_id)?;
            id(card::create(c, &list_id, &title, &description)?)
        }
        Cmd::UpdateCard { id: cid, patch } => {
            edit_of(c, "cards", &cid)?;
            card::patch(c, &cid, &patch)?;
            ok()
        }
        Cmd::MoveCard { id: cid, list_id, index } => {
            let from = edit_of(c, "cards", &cid)?;
            let to = board_of(c, "lists", &list_id)?;
            if to != from {
                edit(c, &to)?;
            }
            card::relocate(c, &cid, &list_id, index)?;
            ok()
        }
        Cmd::CopyCard { id: cid, list_id, title } => {
            need(c, &board_of(c, "cards", &cid)?, BoardRole::Observer)?;
            let to = edit_of(c, "lists", &list_id)?;
            if c.count("SELECT archived FROM lists WHERE id=?", [&list_id])? != 0 {
                return bad("Danh sách đã lưu trữ. Hãy khôi phục trước khi thêm thẻ.");
            }
            let pos = pos_at(c, "cards", &list_id, "", None)?;
            let new = card::copy(c, &cid, &list_id, &to, &text(&title, "Tên thẻ", 500)?, pos)?;
            log(c, &to, Some(&new), "đã tạo thẻ bằng cách sao chép")?;
            id(new)
        }
        Cmd::DeleteCard { id: cid } => {
            let b = edit_of(c, "cards", &cid)?;
            let r = card::row(c, &cid)?;
            if !r.archived {
                return bad("Hãy lưu trữ thẻ trước khi xóa vĩnh viễn.");
            }
            drop_files(c, "SELECT id FROM attachments WHERE card_id=? AND is_link=0", &cid)?;
            log(c, &b, None, format!("đã xóa vĩnh viễn thẻ “{}”", r.title))?;
            c.run("DELETE FROM cards WHERE id=?", [&cid])?;
            ok()
        }
        Cmd::SetCardLabel { id: cid, label_id, on } => {
            edit_of(c, "cards", &cid)?;
            card::set_label(c, &cid, &label_id, on)?;
            ok()
        }
        Cmd::SetCardMember { id: cid, user_id, on } => {
            edit_of(c, "cards", &cid)?;
            card::set_member(c, &cid, &user_id, on)?;
            ok()
        }
        Cmd::WatchCard { id: cid, on } => {
            need(c, &board_of(c, "cards", &cid)?, BoardRole::Observer)?;
            toggle(c, on, "INSERT OR IGNORE INTO card_watchers VALUES(?,?)", "DELETE FROM card_watchers WHERE card_id=? AND user_id=?", &cid)
        }
        Cmd::VoteCard { id: cid, on } => {
            let b = board_of(c, "cards", &cid)?;
            need_comment(c, &b)?;
            c.emit(Out::Board(b));
            toggle(c, on, "INSERT OR IGNORE INTO card_votes VALUES(?,?)", "DELETE FROM card_votes WHERE card_id=? AND user_id=?", &cid)
        }
        Cmd::SetField { card_id, field_id, value } => {
            let b = edit_of(c, "cards", &card_id)?;
            let (name, kind, options) = c
                .one("SELECT name,kind,options FROM fields WHERE id=? AND board_id=?", params![field_id, b], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
                })?
                .ok_or(Error::NotFound("trường tùy chỉnh"))?;
            let value = value.trim();
            let kind = FieldKind::parse(&kind);
            // Hộp kiểm chỉ có hai trạng thái: "true" hoặc không có giá trị.
            if value.is_empty() || (kind == Some(FieldKind::Checkbox) && value == "false") {
                c.run("DELETE FROM card_fields WHERE card_id=? AND field_id=?", params![card_id, field_id])?;
            } else {
                let value = match kind {
                    Some(FieldKind::Number) => match value.replace(',', ".").parse::<f64>() {
                        Ok(n) if n.is_finite() => n.to_string(),
                        _ => return bad(format!("“{name}” phải là một số.")),
                    },
                    Some(FieldKind::Date) => parse_dt(value)?[..10].to_owned(),
                    Some(FieldKind::Month) => match chrono::NaiveDate::parse_from_str(&format!("{value}-01"), "%Y-%m-%d") {
                        Ok(d) => d.format("%Y-%m").to_string(),
                        Err(_) => return bad(format!("“{name}” phải là một tháng, dạng YYYY-MM.")),
                    },
                    Some(FieldKind::Checkbox) => match value {
                        "true" => value.to_owned(),
                        _ => return bad(format!("“{name}” chỉ nhận true hoặc false.")),
                    },
                    Some(FieldKind::Select) => {
                        if !serde_json::from_str::<Vec<String>>(&options)?.iter().any(|o| o == value) {
                            return bad(format!("“{value}” không có trong các lựa chọn của “{name}”."));
                        }
                        value.to_owned()
                    }
                    _ => limit(value, &name, 1000)?,
                };
                c.run(
                    "INSERT INTO card_fields VALUES(?,?,?) ON CONFLICT(card_id,field_id) DO UPDATE SET value=excluded.value",
                    params![card_id, field_id, value],
                )?;
            }
            card::touch(c, &card_id)?;
            c.emit(Out::Board(b));
            ok()
        }

        // ── Nhãn và trường ─────────────────────────────────────────
        Cmd::CreateLabel { board_id, name, color } => {
            edit(c, &board_id)?;
            if !is_label_color(&color) {
                return bad("Màu nhãn không hợp lệ.");
            }
            let lid = card::find_or_create_label(c, &board_id, &limit(name.trim(), "Tên nhãn", 100)?, &color)?;
            c.emit(Out::Board(board_id));
            id(lid)
        }
        Cmd::UpdateLabel { id: l, name, color } => {
            let b = edit_of(c, "labels", &l)?;
            if !is_label_color(&color) {
                return bad("Màu nhãn không hợp lệ.");
            }
            c.run("UPDATE labels SET name=?, color=? WHERE id=?", params![limit(name.trim(), "Tên nhãn", 100)?, color, l])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::DeleteLabel { id: l } => {
            let b = edit_of(c, "labels", &l)?;
            c.run("DELETE FROM labels WHERE id=?", [&l])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::CreateField { board_id, name, kind, options } => {
            need(c, &board_id, BoardRole::Admin)?;
            let options: Vec<String> = options.iter().map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()).collect();
            if kind == FieldKind::Select && options.is_empty() {
                return bad("Danh sách chọn cần ít nhất một lựa chọn.");
            }
            if c.count("SELECT count(*) FROM fields WHERE board_id=?", [&board_id])? >= 50 {
                return bad("Mỗi bảng có tối đa 50 trường tùy chỉnh.");
            }
            let fid = new_id();
            c.run(
                "INSERT INTO fields(id,board_id,name,kind,options,pos) VALUES(?1,?2,?3,?4,?5,(SELECT ifnull(max(pos),0)+1 FROM fields WHERE board_id=?2))",
                params![fid, board_id, text(&name, "Tên trường", 100)?, kind.as_str(), serde_json::to_string(&options)?],
            )?;
            if kind == FieldKind::Month && options.iter().any(|o| o == FIELD_AUTO) {
                backfill_period(c, &board_id, &fid)?;
            }
            c.emit(Out::Board(board_id));
            id(fid)
        }
        Cmd::UpdateField { id: f, name, options } => {
            let b = board_of(c, "fields", &f)?;
            need(c, &b, BoardRole::Admin)?;
            let kind: String = c.one("SELECT kind FROM fields WHERE id=?", [&f], |r| r.get(0))?.unwrap_or_default();
            let options: Vec<String> = options.iter().map(|o| o.trim().to_owned()).filter(|o| !o.is_empty()).collect();
            if kind == FieldKind::Select.as_str() && options.is_empty() {
                return bad("Danh sách chọn cần ít nhất một lựa chọn.");
            }
            c.run("UPDATE fields SET name=?, options=? WHERE id=?", params![text(&name, "Tên trường", 100)?, serde_json::to_string(&options)?, f])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::DeleteField { id: f } => {
            let b = board_of(c, "fields", &f)?;
            need(c, &b, BoardRole::Admin)?;
            c.run("DELETE FROM fields WHERE id=?", [&f])?;
            c.emit(Out::Board(b));
            ok()
        }

        // ── Nội dung thẻ ───────────────────────────────────────────
        Cmd::AddChecklist { card_id, name, items } => {
            edit_of(c, "cards", &card_id)?;
            id(card::add_checklist(c, &card_id, &name, &items)?)
        }
        Cmd::RenameChecklist { id: l, name } => {
            let b = edit_card_of(c, "checklists", &l)?.0;
            c.run("UPDATE checklists SET name=? WHERE id=?", params![text(&name, "Tên danh sách việc", 200)?, l])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::DeleteChecklist { id: l } => {
            let (b, cid) = edit_card_of(c, "checklists", &l)?;
            c.run("DELETE FROM checklists WHERE id=?", [&l])?;
            log(c, &b, Some(&cid), "đã xóa một danh sách việc")?;
            ok()
        }
        Cmd::AddCheckItem { checklist_id, text } => {
            let (b, cid) = edit_card_of(c, "checklists", &checklist_id)?;
            if c.count("SELECT count(*) FROM checklist_items WHERE checklist_id=?", [&checklist_id])? >= 200 {
                return bad("Mỗi danh sách việc có tối đa 200 mục.");
            }
            let iid = card::add_item(c, &checklist_id, &text)?;
            card::touch(c, &cid)?;
            c.emit(Out::Board(b));
            id(iid)
        }
        Cmd::UpdateCheckItem { id: i, patch: p } => {
            let (b, cid) = edit_card_of(c, "checklist_items", &i)?;
            if let Some(t) = &p.text {
                c.run("UPDATE checklist_items SET text=? WHERE id=?", params![text(t, "Nội dung việc", 1000)?, i])?;
            }
            if let Some(d) = &p.due {
                let d = d.as_deref().map(parse_dt).transpose()?;
                c.run("UPDATE checklist_items SET due=? WHERE id=?", params![d, i])?;
            }
            if let Some(u) = &p.assignee {
                if let Some(u) = u {
                    card::check_assignable(c, &b, u)?;
                    let title = card::row(c, &cid)?.title;
                    notify(c, std::slice::from_ref(u), Some(&b), Some(&cid), &format!("{} đã giao cho bạn một việc trong “{title}”.", c.actor.name))?;
                }
                c.run("UPDATE checklist_items SET assignee=? WHERE id=?", params![u, i])?;
            }
            card::touch(c, &cid)?;
            c.emit(Out::Board(b.clone()));
            if let Some(d) = p.done {
                let n = c.run("UPDATE checklist_items SET done=?1 WHERE id=?2 AND done<>?1", params![d, i])?;
                if n > 0 && d {
                    let t: String = c.one("SELECT text FROM checklist_items WHERE id=?", [&i], |r| r.get(0))?.unwrap_or_default();
                    log(c, &b, Some(&cid), format!("đã xong việc “{t}”"))?;
                    let left = c.count(
                        "SELECT count(*) FROM checklist_items i JOIN checklists x ON x.id=i.checklist_id WHERE x.card_id=? AND i.done=0",
                        [&cid],
                    )?;
                    if left == 0 {
                        rules::fire(c, &b, &cid, Fired::ChecklistsDone)?;
                    }
                }
            }
            ok()
        }
        Cmd::DeleteCheckItem { id: i } => {
            let (b, cid) = edit_card_of(c, "checklist_items", &i)?;
            c.run("DELETE FROM checklist_items WHERE id=?", [&i])?;
            card::touch(c, &cid)?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::AddComment { card_id, text } => {
            need_comment(c, &board_of(c, "cards", &card_id)?)?;
            id(card::add_comment(c, &card_id, &text)?)
        }
        Cmd::EditComment { id: m, text: t } => {
            let (b, _) = card_of(c, "comments", &m)?;
            need_comment(c, &b)?;
            if c.run("UPDATE comments SET text=?, edited_at=? WHERE id=? AND user_id=?", params![text(&t, "Bình luận", 20_000)?, now(), m, c.uid()])? == 0 {
                return Err(Error::Forbidden("Bạn chỉ sửa được bình luận của mình.".into()));
            }
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::DeleteComment { id: m } => {
            let (b, _) = card_of(c, "comments", &m)?;
            let a = need_comment(c, &b)?;
            let sql = if a.role == BoardRole::Admin { "DELETE FROM comments WHERE id=?1 AND ?2=?2" } else { "DELETE FROM comments WHERE id=?1 AND user_id=?2" };
            if c.run(sql, params![m, c.uid()])? == 0 {
                return Err(Error::Forbidden("Bạn chỉ xóa được bình luận của mình.".into()));
            }
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::AddLink { card_id, url, name } => {
            let b = edit_of(c, "cards", &card_id)?;
            let url = limit(url.trim(), "Liên kết", 2000)?;
            // Chặn javascript:, data:… vì liên kết sẽ hiển thị cho người khác bấm.
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return bad("Liên kết phải bắt đầu bằng http:// hoặc https://.");
            }
            let name = if name.trim().is_empty() { url.clone() } else { limit(name.trim(), "Tên liên kết", 200)? };
            let aid = new_id();
            c.run(
                "INSERT INTO attachments(id,card_id,user_id,is_link,name,url,created_at) VALUES(?,?,?,1,?,?,?)",
                params![aid, card_id, c.uid(), name, url, now()],
            )?;
            card::touch(c, &card_id)?;
            log(c, &b, Some(&card_id), format!("đã đính kèm liên kết {name}"))?;
            id(aid)
        }
        Cmd::DeleteAttachment { id: a } => {
            let (b, cid) = edit_card_of(c, "attachments", &a)?;
            let is_link: bool = c.one("SELECT is_link FROM attachments WHERE id=?", [&a], |r| r.get(0))?.unwrap_or(true);
            c.run("UPDATE cards SET cover=NULL WHERE id=? AND cover='att:'||?", params![cid, a])?;
            c.run("DELETE FROM attachments WHERE id=?", [&a])?;
            if !is_link {
                c.remove_files.borrow_mut().push(a);
            }
            log(c, &b, Some(&cid), "đã xóa một tệp đính kèm")?;
            ok()
        }

        // ── Tự động hóa ────────────────────────────────────────────
        Cmd::SaveRule { board_id, id: rid, name, enabled, trigger, actions } => {
            need(c, &board_id, BoardRole::Admin)?;
            // Chỉ bật/tắt hay đổi tên thì không kiểm tra lại, để tắt được quy tắc trỏ tới nhãn hoặc danh sách đã xóa.
            let old = rules::load(c, &board_id)?.into_iter().find(|r| Some(&r.id) == rid.as_ref());
            if old.is_none_or(|r| r.trigger != trigger || r.actions != actions) {
                rules::validate(c, &board_id, &trigger, &actions)?;
            }
            let (name, t, a) = (text(&name, "Tên quy tắc", 200)?, serde_json::to_string(&trigger)?, serde_json::to_string(&actions)?);
            let rid = match rid {
                Some(r) => {
                    let n = c.run(
                        "UPDATE rules SET name=?, enabled=?, trigger=?, actions=? WHERE id=? AND board_id=?",
                        params![name, enabled, t, a, r, board_id],
                    )?;
                    if n == 0 {
                        return Err(Error::NotFound("quy tắc"));
                    }
                    r
                }
                None => {
                    if c.count("SELECT count(*) FROM rules WHERE board_id=?", [&board_id])? >= 50 {
                        return bad("Mỗi bảng có tối đa 50 quy tắc.");
                    }
                    let r = new_id();
                    c.run(
                        "INSERT INTO rules(id,board_id,name,enabled,trigger,actions,created_at) VALUES(?,?,?,?,?,?,?)",
                        params![r, board_id, name, enabled, t, a, now()],
                    )?;
                    r
                }
            };
            c.emit(Out::Board(board_id));
            id(rid)
        }
        Cmd::DeleteRule { id: r } => {
            let b = board_of(c, "rules", &r)?;
            need(c, &b, BoardRole::Admin)?;
            c.run("DELETE FROM rules WHERE id=?", [&r])?;
            c.emit(Out::Board(b));
            ok()
        }
        Cmd::RunRule { id: r, card_id } => {
            let b = edit_of(c, "cards", &card_id)?;
            let rule = rules::load(c, &b)?.into_iter().find(|x| x.id == r).ok_or(Error::NotFound("quy tắc"))?;
            if rule.trigger != Trigger::Button || !rule.enabled {
                return bad("Quy tắc này không phải nút bấm, hoặc đang tắt.");
            }
            rules::run(c, &b, &card_id, &rule)?;
            ok()
        }

        // ── Quản trị hệ thống ──────────────────────────────────────
        Cmd::AdminSetUser { user_id, active, site_admin } => {
            need_site_admin(c)?;
            if user_id == c.uid() && !(active && site_admin) {
                return bad("Bạn không thể tự khóa hoặc tự gỡ quyền quản trị của mình.");
            }
            c.run("UPDATE users SET active=?, site_admin=? WHERE id=?", params![active, site_admin, user_id])?;
            if !active {
                c.run("DELETE FROM sessions WHERE user_id=?", [&user_id])?;
                c.run("DELETE FROM invites WHERE created_by=?", [&user_id])?;
            }
            ok()
        }
        Cmd::AdminResetPassword { user_id } => {
            need_site_admin(c)?;
            card::user_name(c, &user_id)?;
            let temp = new_id();
            auth::set_password(c, &user_id, &temp)?;
            Ok(json!({ "password": temp }))
        }
        Cmd::AdminSetRegistration { open } => {
            need_site_admin(c)?;
            c.run(
                "INSERT INTO settings VALUES('open_registration',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [if open { "1" } else { "0" }],
            )?;
            ok()
        }
        Cmd::DeleteChat { id } => {
            c.run("DELETE FROM ai_chats WHERE id=? AND user_id=?", params![id, c.uid()])?;
            ok()
        }
    }
}

pub fn need_site_admin(c: &Ctx) -> Result<()> {
    if c.actor.site_admin && !c.actor.is_token { Ok(()) } else { Err(Error::Forbidden("Việc này cần quyền quản trị hệ thống.".into())) }
}

/// Điền kỳ cho thẻ có từ trước, để báo cáo không bỏ sót: theo tháng hoàn thành, rồi hạn chót, rồi ngày tạo.
fn backfill_period(c: &Ctx, board: &str, field: &str) -> Result<()> {
    let month = |ms: i64| chrono::DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(local_now().offset()).format("%Y-%m").to_string());
    let cards = c.all("SELECT id,completed_at,due,created_at FROM cards WHERE board_id=?", [board], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, i64>(3)?))
    })?;
    for (id, completed, due, created) in cards {
        if let Some(m) = completed.and_then(month).or(due.map(|d| d[..7].to_owned())).or_else(|| month(created)) {
            c.run("INSERT OR IGNORE INTO card_fields VALUES(?,?,?)", params![id, field, m])?;
        }
    }
    Ok(())
}

fn edit_of(c: &Ctx, table: &'static str, id: &str) -> Result<String> {
    let b = board_of(c, table, id)?;
    edit(c, &b)?;
    Ok(b)
}

fn edit_card_of(c: &Ctx, table: &'static str, id: &str) -> Result<(String, String)> {
    let r = card_of(c, table, id)?;
    edit(c, &r.0)?;
    Ok(r)
}

fn toggle(c: &Ctx, on: bool, add: &str, del: &str, card: &str) -> Result<Value> {
    c.run(if on { add } else { del }, params![card, c.uid()])?;
    ok()
}

/// Không ai cấp hoặc đụng tới vai trò cao hơn vai trò của chính mình.
fn check_grant(mine: WsRole, role: WsRole) -> Result<()> {
    if role > mine {
        return Err(Error::Forbidden(format!("Chỉ {} mới thay đổi được vai trò này.", role.label())));
    }
    Ok(())
}

fn keep_an_owner(c: &Ctx, ws: &str) -> Result<()> {
    if c.count("SELECT count(*) FROM workspace_members WHERE workspace_id=? AND role='owner'", [ws])? <= 1 {
        return bad("Không gian phải còn ít nhất một chủ sở hữu.");
    }
    Ok(())
}

/// Thu hồi các lời mời mà người tạo không còn đủ quyền để tạo, nếu không họ có thể
/// dùng lại chính liên kết của mình để lấy lại quyền vừa bị gỡ.
fn prune_invites(c: &Ctx, user: &str) -> Result<()> {
    let rows = c.all("SELECT id,workspace_id,role,board_id FROM invites WHERE created_by=?", [user], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?))
    })?;
    for (iid, ws, role, board) in rows {
        let keep = match ws_role_of(c, &ws, user)? {
            Some(r) if r >= WsRole::Admin => WsRole::parse(&role).is_some_and(|x| x <= r),
            Some(_) if role == "guest" => match &board {
                Some(b) => access_of(c, b, user)?.is_some_and(|a| a.role == BoardRole::Admin),
                None => false,
            },
            _ => false,
        };
        if !keep {
            c.run("DELETE FROM invites WHERE id=?", [iid])?;
        }
    }
    Ok(())
}

fn find_user(c: &Ctx, email: &str) -> Result<String> {
    c.one("SELECT id FROM users WHERE email=? AND active=1", [email.trim()], |r| r.get(0))?
        .ok_or_else(|| Error::Bad("Chưa có tài khoản nào dùng email này. Hãy gửi liên kết mời cho họ.".into()))
}

pub fn ws_changed(c: &Ctx, ws: &str) -> Result<Value> {
    for u in c.all("SELECT user_id FROM workspace_members WHERE workspace_id=?", [ws], |r| r.get::<_, String>(0))? {
        c.emit(Out::User(u, Event::Home));
    }
    ok()
}

fn drop_files(c: &Ctx, sql: &str, id: &str) -> Result<()> {
    let ids = c.all(sql, [id], |r| r.get::<_, String>(0))?;
    c.remove_files.borrow_mut().extend(ids);
    Ok(())
}

pub fn insert_board(c: &Ctx, ws: &str, name: &str, background: &str, vis: Visibility) -> Result<String> {
    if !is_background(background) {
        return bad("Nền bảng không hợp lệ.");
    }
    let bid = new_id();
    c.run(
        "INSERT INTO boards(id,workspace_id,name,background,visibility,created_at) VALUES(?,?,?,?,?,?)",
        params![bid, ws, text(name, "Tên bảng", 200)?, background, vis.as_str(), now()],
    )?;
    c.run("INSERT INTO board_members VALUES(?,?,'admin')", params![bid, c.uid()])?;
    for (n, col) in [("Khẩn cấp", "red"), ("Quan trọng", "orange"), ("Ý tưởng", "purple"), ("Lỗi", "pink"), ("Cải tiến", "blue"), ("Tài liệu", "teal")] {
        c.run("INSERT INTO labels(id,board_id,name,color) VALUES(?,?,?,?)", params![new_id(), bid, n, col])?;
    }
    log(c, &bid, None, "đã tạo bảng")?;
    ws_changed(c, ws)?;
    Ok(bid)
}

pub fn insert_list(c: &Ctx, board: &str, name: &str) -> Result<String> {
    let name = text(name, "Tên danh sách", 200)?;
    if c.count("SELECT count(*) FROM lists WHERE board_id=? AND archived=0", [board])? >= 200 {
        return bad("Mỗi bảng có tối đa 200 danh sách.");
    }
    let lid = new_id();
    let pos = pos_at(c, "lists", board, "", None)?;
    c.run("INSERT INTO lists(id,board_id,name,pos) VALUES(?,?,?,?)", params![lid, board, name, pos])?;
    Ok(lid)
}

/// `fields`: trường tùy chỉnh cũ → mới khi chép sang bảng khác.
fn copy_cards(c: &Ctx, from: &str, to: &str, dest: &str, fields: &HashMap<String, String>) -> Result<()> {
    for (cid, title, pos) in c.all("SELECT id,title,pos FROM cards WHERE list_id=? AND archived=0 ORDER BY pos", [from], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, f64>(2)?))
    })? {
        let new = card::copy(c, &cid, to, dest, &title, pos)?;
        for (f, v) in c.all("SELECT field_id,value FROM card_fields WHERE card_id=?", [&cid], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            if let Some(f) = fields.get(&f) {
                c.run("INSERT OR IGNORE INTO card_fields VALUES(?,?,?)", params![new, f, v])?;
            }
        }
    }
    Ok(())
}

pub fn accept_invite(c: &Ctx, user: &str, token: &str) -> Result<Value> {
    let (iid, ws, role, board, board_role) = c
        .one(
            "SELECT id,workspace_id,role,board_id,board_role FROM invites WHERE token_hash=? AND expires_at>?",
            params![sha(token), now()],
            |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, Option<String>>(4)?))
            },
        )?
        .ok_or_else(|| Error::Bad("Liên kết mời không đúng hoặc đã hết hạn. Hãy xin liên kết mới.".into()))?;
    // Đã là thành viên thì giữ vai trò cũ, chỉ nâng khách lên nếu lời mời cao hơn.
    let upgrade = match ws_role_of(c, &ws, user)? {
        None => true,
        Some(cur) => cur == WsRole::Guest && WsRole::parse(&role).is_some_and(|r| r > cur),
    };
    if upgrade {
        c.run(
            "INSERT INTO workspace_members VALUES(?,?,?) ON CONFLICT(workspace_id,user_id) DO UPDATE SET role=excluded.role",
            params![ws, user, role],
        )?;
    }
    if let Some(b) = &board {
        c.run("INSERT OR IGNORE INTO board_members VALUES(?,?,?)", params![b, user, board_role])?;
        c.emit(Out::Board(b.clone()));
    }
    c.run("UPDATE invites SET uses=uses+1 WHERE id=?", [iid])?;
    ws_changed(c, &ws)?;
    Ok(json!({ "workspace_id": ws, "board_id": board }))
}
