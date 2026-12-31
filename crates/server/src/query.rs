//! Các truy vấn đọc. Mọi hàm công khai đều tự kiểm tra quyền xem.

use crate::{
    db::{Ctx, local_now, now, DT},
    error::{Error, Result},
    perm, rules,
};
use rusqlite::{Row, params};
use tny_shared::*;

fn user(r: &Row, i: usize) -> rusqlite::Result<User> {
    Ok(User { id: r.get(i)?, name: r.get(i + 1)?, email: r.get(i + 2)?, color: r.get(i + 3)? })
}

fn opt_user(r: &Row, i: usize) -> rusqlite::Result<Option<User>> {
    Ok(match r.get::<_, Option<String>>(i)? {
        Some(_) => Some(user(r, i)?),
        None => None,
    })
}

pub fn setting(c: &Ctx, key: &str) -> Result<Option<String>> {
    c.one("SELECT value FROM settings WHERE key=?", [key], |r| r.get(0))
}

pub fn me(c: &Ctx, ai_enabled: bool, ai_model: &str) -> Result<Me> {
    let u = c.one("SELECT id,name,email,color FROM users WHERE id=?", [c.uid()], |r| user(r, 0))?.ok_or(Error::Unauthorized)?;
    Ok(Me {
        user: u,
        site_admin: c.actor.site_admin,
        ai_enabled,
        ai_model: ai_model.into(),
        open_registration: setting(c, "open_registration")?.as_deref() == Some("1"),
        admins: c.all("SELECT name FROM users WHERE site_admin=1 AND active=1 ORDER BY created_at LIMIT 3", [], |r| r.get(0))?,
        unread: c.count("SELECT count(*) FROM notifications WHERE user_id=? AND read=0", [c.uid()])?,
    })
}

/// Điều kiện SQL "người ?1 xem được bảng b", khớp với perm::access_of. Chỉ khác một điểm: bảng công khai
/// của không gian mình không tham gia thì mở được bằng liên kết nhưng không hiện trong danh sách và tìm kiếm.
const VISIBLE: &str = "(EXISTS(SELECT 1 FROM board_members m WHERE m.board_id=b.id AND m.user_id=?1)
  OR EXISTS(SELECT 1 FROM workspace_members w WHERE w.workspace_id=b.workspace_id AND w.user_id=?1
            AND (w.role IN ('owner','admin') OR (w.role='member' AND b.visibility<>'private') OR b.visibility='public')))";

fn tiles(c: &Ctx, cond: &str, arg: &str) -> Result<Vec<BoardTile>> {
    let sql = format!(
        "SELECT b.id,b.workspace_id,b.name,b.background,b.visibility,
           EXISTS(SELECT 1 FROM board_stars s WHERE s.board_id=b.id AND s.user_id=?1), b.closed, b.is_template,
           (SELECT count(*) FROM cards k JOIN lists l ON l.id=k.list_id WHERE k.board_id=b.id AND k.archived=0 AND l.archived=0 AND k.done=0),
           (SELECT viewed_at FROM board_views v WHERE v.board_id=b.id AND v.user_id=?1)
         FROM boards b WHERE {VISIBLE} AND {cond} ORDER BY b.created_at"
    );
    c.all(&sql, params![c.uid(), arg], |r| {
        Ok(BoardTile {
            id: r.get(0)?,
            workspace_id: r.get(1)?,
            name: r.get(2)?,
            background: r.get(3)?,
            visibility: Visibility::parse(&r.get::<_, String>(4)?).unwrap_or(Visibility::Private),
            starred: r.get(5)?,
            closed: r.get(6)?,
            is_template: r.get(7)?,
            open_cards: r.get(8)?,
            viewed_at: r.get(9)?,
        })
    })
}

pub fn home(c: &Ctx) -> Result<Home> {
    let all = tiles(c, "?2=?2", "")?;
    let workspaces = c
        .all(
            "SELECT w.id,w.name,w.description,m.role FROM workspaces w JOIN workspace_members m ON m.workspace_id=w.id AND m.user_id=? ORDER BY w.created_at",
            [c.uid()],
            |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get::<_, String>(3)?)),
        )?
        .into_iter()
        .map(|(id, name, description, role)| Workspace {
            boards: all.iter().filter(|b| b.workspace_id == id).cloned().collect(),
            id,
            name,
            description,
            role: WsRole::parse(&role),
        })
        .collect();
    Ok(Home { workspaces })
}

pub fn workspace(c: &Ctx, id: &str) -> Result<WorkspaceDetail> {
    let role = perm::need_ws(c, id, WsRole::Guest)?;
    let (name, description) = c
        .one("SELECT name,description FROM workspaces WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .ok_or(Error::NotFound("không gian làm việc"))?;
    // Khách không xem được danh sách nhân sự của cả không gian.
    let members = if role == WsRole::Guest {
        vec![]
    } else {
        c.all(
            "SELECT u.id,u.name,u.email,u.color,m.role FROM workspace_members m JOIN users u ON u.id=m.user_id WHERE m.workspace_id=? ORDER BY fold(u.name)",
            [id],
            |r| Ok(Member { user: user(r, 0)?, role: WsRole::parse(&r.get::<_, String>(4)?).unwrap_or(WsRole::Guest) }),
        )?
    };
    let invites = if role >= WsRole::Admin {
        c.all(
            "SELECT i.id,i.role,i.board_id,b.name,i.created_at,i.expires_at,i.uses FROM invites i LEFT JOIN boards b ON b.id=i.board_id WHERE i.workspace_id=? AND i.expires_at>? ORDER BY i.created_at DESC",
            params![id, now()],
            |r| Ok(Invite { id: r.get(0)?, role: r.get(1)?, board_id: r.get(2)?, board_name: r.get(3)?, created_at: r.get(4)?, expires_at: r.get(5)?, uses: r.get(6)? }),
        )?
    } else {
        vec![]
    };
    Ok(WorkspaceDetail { id: id.into(), name, description, role, members, invites })
}

pub fn invite_info(c: &Ctx, token: &str) -> Result<InviteInfo> {
    c.one(
        "SELECT w.name,b.name,i.role,i.board_role,u.name FROM invites i JOIN workspaces w ON w.id=i.workspace_id
         JOIN users u ON u.id=i.created_by LEFT JOIN boards b ON b.id=i.board_id WHERE i.token_hash=? AND i.expires_at>?",
        params![crate::db::sha(token), now()],
        |r| {
            let ws: String = r.get(2)?;
            let br: Option<String> = r.get(3)?;
            let role = br.and_then(|b| BoardRole::parse(&b)).map(BoardRole::label).or(WsRole::parse(&ws).map(WsRole::label));
            Ok(InviteInfo { workspace: r.get(0)?, board: r.get(1)?, role: role.unwrap_or_default().into(), invited_by: r.get(4)? })
        },
    )?
    .ok_or(Error::NotFound("lời mời (có thể đã hết hạn)"))
}

const CARD: &str = "SELECT c.id,c.board_id,c.list_id,c.number,c.title,c.pos,c.start,c.due,c.done,c.cover,c.archived,c.created_at,c.updated_at,c.completed_at,
  c.description<>'',
  (SELECT group_concat(label_id) FROM card_labels x WHERE x.card_id=c.id),
  (SELECT group_concat(user_id) FROM card_members x WHERE x.card_id=c.id),
  EXISTS(SELECT 1 FROM card_watchers x WHERE x.card_id=c.id AND x.user_id=?1),
  (SELECT count(*) FROM card_votes x WHERE x.card_id=c.id),
  EXISTS(SELECT 1 FROM card_votes x WHERE x.card_id=c.id AND x.user_id=?1),
  (SELECT count(*) FROM comments x WHERE x.card_id=c.id),
  (SELECT count(*) FROM attachments x WHERE x.card_id=c.id),
  (SELECT count(*) FROM checklists x JOIN checklist_items i ON i.checklist_id=x.id WHERE x.card_id=c.id AND i.done=1),
  (SELECT count(*) FROM checklists x JOIN checklist_items i ON i.checklist_id=x.id WHERE x.card_id=c.id),
  (SELECT json_group_array(json_object('field_id',field_id,'value',value)) FROM card_fields x WHERE x.card_id=c.id)
  FROM cards c";

fn card(r: &Row) -> rusqlite::Result<Card> {
    let ids = |s: Option<String>| s.map(|s| s.split(',').map(str::to_owned).collect()).unwrap_or_default();
    Ok(Card {
        id: r.get(0)?,
        board_id: r.get(1)?,
        list_id: r.get(2)?,
        number: r.get(3)?,
        title: r.get(4)?,
        pos: r.get(5)?,
        start: r.get(6)?,
        due: r.get(7)?,
        done: r.get(8)?,
        cover: r.get(9)?,
        archived: r.get(10)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
        completed_at: r.get(13)?,
        has_desc: r.get(14)?,
        labels: ids(r.get(15)?),
        members: ids(r.get(16)?),
        watching: r.get(17)?,
        votes: r.get(18)?,
        voted: r.get(19)?,
        comments: r.get(20)?,
        attachments: r.get(21)?,
        checks_done: r.get(22)?,
        checks_total: r.get(23)?,
        fields: serde_json::from_str(&r.get::<_, String>(24)?).unwrap_or_default(),
    })
}

pub fn labels(c: &Ctx, board: &str) -> Result<Vec<Label>> {
    c.all("SELECT id,name,color FROM labels WHERE board_id=? ORDER BY rowid", [board], |r| {
        Ok(Label { id: r.get(0)?, name: r.get(1)?, color: r.get(2)? })
    })
}

pub fn board(c: &Ctx, id: &str) -> Result<Board> {
    let a = perm::access(c, id)?;
    let mut b = c
        .one(
            "SELECT b.id,b.workspace_id,w.name,b.name,b.description,b.background,b.visibility,b.is_template,
               EXISTS(SELECT 1 FROM board_stars s WHERE s.board_id=b.id AND s.user_id=?2)
             FROM boards b JOIN workspaces w ON w.id=b.workspace_id WHERE b.id=?1",
            params![id, c.uid()],
            |r| {
                Ok(Board {
                    id: r.get(0)?,
                    workspace_id: r.get(1)?,
                    workspace_name: r.get(2)?,
                    name: r.get(3)?,
                    description: r.get(4)?,
                    background: r.get(5)?,
                    visibility: Visibility::parse(&r.get::<_, String>(6)?).unwrap_or(Visibility::Private),
                    is_template: r.get(7)?,
                    starred: r.get(8)?,
                    observers_can_comment: a.observers_can_comment,
                    closed: a.closed,
                    role: a.role,
                    joined: a.joined,
                    can_join: a.can_join,
                    lists: vec![],
                    cards: vec![],
                    labels: vec![],
                    members: vec![],
                    fields: vec![],
                    rules: vec![],
                })
            },
        )?
        .ok_or(Error::NotFound("bảng"))?;
    b.lists = c.all("SELECT id,name,pos,archived,wip_limit FROM lists WHERE board_id=? ORDER BY pos,id", [id], |r| {
        Ok(List { id: r.get(0)?, name: r.get(1)?, pos: r.get(2)?, archived: r.get(3)?, wip_limit: r.get(4)? })
    })?;
    b.cards = c.all(&format!("{CARD} WHERE c.board_id=?2 ORDER BY c.pos,c.id"), params![c.uid(), id], card)?;
    b.labels = labels(c, id)?;
    b.members = members(c, id)?;
    b.fields = c.all("SELECT id,name,kind,options FROM fields WHERE board_id=? ORDER BY pos", [id], |r| {
        Ok(Field {
            id: r.get(0)?,
            name: r.get(1)?,
            kind: FieldKind::parse(&r.get::<_, String>(2)?).unwrap_or(FieldKind::Text),
            options: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
        })
    })?;
    b.rules = rules::load(c, id)?;
    // Người chỉ xem (bảng công khai) không cần biết email của thành viên.
    if !a.joined && a.role == BoardRole::Observer {
        b.members.iter_mut().for_each(|m| m.user.email.clear());
    }
    Ok(b)
}

pub fn mark_viewed(c: &Ctx, id: &str) -> Result<()> {
    c.run(
        "INSERT INTO board_views VALUES(?,?,?) ON CONFLICT(board_id,user_id) DO UPDATE SET viewed_at=excluded.viewed_at",
        params![id, c.uid(), now()],
    )?;
    Ok(())
}

pub fn members(c: &Ctx, board: &str) -> Result<Vec<Member<BoardRole>>> {
    c.all(
        "SELECT u.id,u.name,u.email,u.color,m.role FROM board_members m JOIN users u ON u.id=m.user_id WHERE m.board_id=? ORDER BY fold(u.name)",
        [board],
        |r| Ok(Member { user: user(r, 0)?, role: BoardRole::parse(&r.get::<_, String>(4)?).unwrap_or(BoardRole::Observer) }),
    )
}

pub fn card_detail(c: &Ctx, id: &str) -> Result<CardDetail> {
    let k = c.one(&format!("{CARD} WHERE c.id=?2"), params![c.uid(), id], card)?.ok_or(Error::NotFound("thẻ"))?;
    if perm::access_of(c, &k.board_id, c.uid())?.is_none() {
        return Err(Error::NotFound("thẻ"));
    }
    let description = c.one("SELECT description FROM cards WHERE id=?", [id], |r| r.get(0))?.unwrap_or_default();
    let mut checklists = c.all("SELECT id,name FROM checklists WHERE card_id=? ORDER BY pos", [id], |r| {
        Ok(Checklist { id: r.get(0)?, name: r.get(1)?, items: vec![] })
    })?;
    for l in &mut checklists {
        l.items = c.all("SELECT id,text,done,assignee,due FROM checklist_items WHERE checklist_id=? ORDER BY pos", [&l.id], |r| {
            Ok(CheckItem { id: r.get(0)?, text: r.get(1)?, done: r.get(2)?, assignee: r.get(3)?, due: r.get(4)? })
        })?;
    }
    let comments = c.all(
        "SELECT m.id,m.text,m.created_at,m.edited_at,u.id,u.name,'',u.color FROM comments m JOIN users u ON u.id=m.user_id WHERE m.card_id=? ORDER BY m.created_at DESC, m.rowid DESC",
        [id],
        |r| Ok(Comment { id: r.get(0)?, text: r.get(1)?, created_at: r.get(2)?, edited_at: r.get(3)?, user: user(r, 4)? }),
    )?;
    let attachments = c.all(
        "SELECT id,is_link,name,url,mime,size,created_at FROM attachments WHERE card_id=? ORDER BY created_at DESC",
        [id],
        |r| Ok(Attachment { id: r.get(0)?, is_link: r.get(1)?, name: r.get(2)?, url: r.get(3)?, mime: r.get(4)?, size: r.get(5)?, created_at: r.get(6)? }),
    )?;
    let activity = activities(c, "a.card_id=?1", id, i64::MAX, 100)?;
    Ok(CardDetail { card: k, description, checklists, comments, attachments, activity })
}

fn activities(c: &Ctx, cond: &str, id: &str, before: i64, limit: i64) -> Result<Vec<Activity>> {
    c.all(
        &format!(
            "SELECT a.id,a.card_id,k.title,a.text,a.via,a.created_at,u.id,u.name,'',u.color FROM activities a
             LEFT JOIN users u ON u.id=a.user_id LEFT JOIN cards k ON k.id=a.card_id
             WHERE {cond} AND a.id<?2 ORDER BY a.id DESC LIMIT ?3"
        ),
        params![id, before, limit],
        |r| {
            Ok(Activity { id: r.get(0)?, card_id: r.get(1)?, card_title: r.get(2)?, text: r.get(3)?, via: r.get(4)?, created_at: r.get(5)?, user: opt_user(r, 6)? })
        },
    )
}

pub fn board_activity(c: &Ctx, id: &str, before: Option<i64>) -> Result<Vec<Activity>> {
    perm::access(c, id)?;
    // Hoạt động cũ của thẻ đã chuyển sang bảng khác không được lộ tên thẻ hiện tại.
    let mut v = activities(c, "a.board_id=?1", id, before.unwrap_or(i64::MAX), 50)?;
    for a in &mut v {
        if let Some(k) = &a.card_id
            && c.count("SELECT count(*) FROM cards WHERE id=? AND board_id=?", params![k, id])? == 0
        {
            (a.card_id, a.card_title) = (None, None);
        }
    }
    Ok(v)
}

fn hits(c: &Ctx, cond: &str, arg: &str, tail: &str) -> Result<Vec<CardHit>> {
    let sql = format!(
        "{} JOIN boards b ON b.id=c.board_id JOIN lists l ON l.id=c.list_id
         WHERE {VISIBLE} AND b.closed=0 AND c.archived=0 AND l.archived=0 AND {cond} {tail}",
        CARD.replace("FROM cards c", ",b.name,l.name,b.background FROM cards c")
    );
    let mut v = c.all(&sql, params![c.uid(), arg], |r| {
        Ok(CardHit { card: card(r)?, board_name: r.get(25)?, list_name: r.get(26)?, background: r.get(27)?, labels: vec![] })
    })?;
    for h in &mut v {
        h.labels = c.all(
            "SELECT l.id,l.name,l.color FROM card_labels x JOIN labels l ON l.id=x.label_id WHERE x.card_id=?",
            [&h.card.id],
            |r| Ok(Label { id: r.get(0)?, name: r.get(1)?, color: r.get(2)? }),
        )?;
    }
    Ok(v)
}

/// Tìm không phân biệt dấu trong tên, mô tả và bình luận.
pub fn search(c: &Ctx, q: &str) -> Result<SearchResult> {
    let q: String = fold(q.trim()).chars().take(200).collect();
    if q.is_empty() {
        return Ok(SearchResult { boards: vec![], cards: vec![] });
    }
    let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    Ok(SearchResult {
        boards: tiles(c, "b.closed=0 AND fold(b.name) LIKE ?2 ESCAPE '\\'", &like)?,
        cards: hits(
            c,
            "(fold(c.title) LIKE ?2 ESCAPE '\\' OR fold(c.description) LIKE ?2 ESCAPE '\\'
              OR EXISTS(SELECT 1 FROM comments m WHERE m.card_id=c.id AND fold(m.text) LIKE ?2 ESCAPE '\\'))",
            &like,
            "ORDER BY fold(c.title) LIKE ?2 ESCAPE '\\' DESC, c.updated_at DESC LIMIT 50",
        )?,
    })
}

/// Thẻ được giao cho tôi (hoặc có việc con giao cho tôi) và chưa xong.
pub fn mine(c: &Ctx) -> Result<Vec<CardHit>> {
    hits(
        c,
        "c.done=0 AND ?2=?2 AND b.is_template=0 AND (EXISTS(SELECT 1 FROM card_members m WHERE m.card_id=c.id AND m.user_id=?1)
           OR EXISTS(SELECT 1 FROM checklists x JOIN checklist_items i ON i.checklist_id=x.id WHERE x.card_id=c.id AND i.assignee=?1 AND i.done=0))",
        "",
        "ORDER BY c.due IS NULL, c.due, c.updated_at DESC LIMIT 500",
    )
}

pub fn notifications(c: &Ctx) -> Result<Vec<Notification>> {
    let mut v = c.all(
        "SELECT n.id,n.board_id,b.name,n.card_id,k.title,n.text,n.read,n.created_at,u.id,u.name,'',u.color FROM notifications n
         LEFT JOIN users u ON u.id=n.actor_id LEFT JOIN boards b ON b.id=n.board_id LEFT JOIN cards k ON k.id=n.card_id
         WHERE n.user_id=? ORDER BY n.id DESC LIMIT 60",
        [c.uid()],
        |r| {
            Ok(Notification {
                id: r.get(0)?,
                board_id: r.get(1)?,
                board_name: r.get(2)?,
                card_id: r.get(3)?,
                card_title: r.get(4)?,
                text: r.get(5)?,
                read: r.get(6)?,
                created_at: r.get(7)?,
                actor: opt_user(r, 8)?,
            })
        },
    )?;
    // Người đã rời bảng không được thấy tên mới của bảng và thẻ qua thông báo cũ.
    for n in &mut v {
        if let Some(b) = &n.board_id
            && perm::access_of(c, b, c.uid())?.is_none()
        {
            (n.board_id, n.board_name, n.card_id, n.card_title) = (None, None, None, None);
        }
    }
    Ok(v)
}

pub fn tokens(c: &Ctx) -> Result<Vec<ApiToken>> {
    c.all("SELECT id,name,scope,prefix,created_at,last_used_at FROM api_tokens WHERE user_id=? ORDER BY created_at DESC", [c.uid()], |r| {
        Ok(ApiToken {
            id: r.get(0)?,
            name: r.get(1)?,
            scope: TokenScope::parse(&r.get::<_, String>(2)?).unwrap_or(TokenScope::Read),
            prefix: r.get(3)?,
            created_at: r.get(4)?,
            last_used_at: r.get(5)?,
        })
    })
}

pub fn admin_users(c: &Ctx) -> Result<Vec<AdminUser>> {
    crate::ops::need_site_admin(c)?;
    c.all(
        "SELECT u.id,u.name,u.email,u.color,u.site_admin,u.active,u.created_at,(SELECT count(*) FROM board_members m WHERE m.user_id=u.id) FROM users u ORDER BY u.created_at",
        [],
        |r| Ok(AdminUser { user: user(r, 0)?, site_admin: r.get(4)?, active: r.get(5)?, created_at: r.get(6)?, boards: r.get(7)? }),
    )
}

pub fn chats(c: &Ctx) -> Result<Vec<ChatSummary>> {
    c.all("SELECT id,title,board_id,updated_at FROM ai_chats WHERE user_id=? ORDER BY updated_at DESC LIMIT 50", [c.uid()], |r| {
        Ok(ChatSummary { id: r.get(0)?, title: r.get(1)?, board_id: r.get(2)?, updated_at: r.get(3)? })
    })
}

pub fn chat_items(c: &Ctx, id: &str) -> Result<Vec<ChatItem>> {
    let s: String = c
        .one("SELECT items FROM ai_chats WHERE id=? AND user_id=?", params![id, c.uid()], |r| r.get(0))?
        .ok_or(Error::NotFound("cuộc trò chuyện"))?;
    Ok(serde_json::from_str(&s)?)
}

pub fn now_text() -> String {
    local_now().naive_local().format(DT).to_string()
}
