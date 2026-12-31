//! Bộ công cụ dùng chung cho trợ lý AI trong ứng dụng và máy chủ MCP.
//!
//! Mỗi công cụ chỉ dịch tham số rồi gọi `query` hoặc `ops::exec`, nên có đúng quyền của người dùng.
//! Cố ý không có công cụ xóa vĩnh viễn, mời người hay đổi vai trò: những việc đó phải do người làm.

use crate::{
    db::{Ctx, local_now},
    error::{Error, Result, bad},
    ops, perm, query,
};
use schemars::JsonSchema;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::sync::LazyLock;
use tny_shared::*;

type Run = Box<dyn Fn(&Ctx, Value) -> Result<Value> + Send + Sync>;

pub struct Tool {
    pub name: &'static str,
    /// Nhãn tiếng Việt hiện trong khung chat.
    pub label: &'static str,
    pub description: &'static str,
    pub schema: Value,
    pub write: bool,
    run: Run,
}

impl Tool {
    pub fn call(&self, c: &Ctx, input: Value) -> Result<Value> {
        (self.run)(c, input)
    }
    /// Ví dụ: "Tạo thẻ: Viết báo cáo".
    pub fn describe(&self, input: &Value) -> String {
        match ["title", "name", "query", "text"].iter().find_map(|k| input.get(k)?.as_str()) {
            Some(d) => format!("{}: {}", self.label, d.chars().take(80).collect::<String>()),
            None => self.label.to_owned(),
        }
    }
}

fn tool<I: DeserializeOwned + JsonSchema>(
    name: &'static str,
    label: &'static str,
    write: bool,
    description: &'static str,
    f: impl Fn(&Ctx, I) -> Result<Value> + Send + Sync + 'static,
) -> Tool {
    let mut schema = serde_json::to_value(schemars::schema_for!(I)).expect("schema hợp lệ");
    if let Some(o) = schema.as_object_mut() {
        o.remove("$schema");
        o.remove("title");
        o.entry("properties").or_insert_with(|| json!({}));
    }
    Tool {
        name,
        label,
        description,
        schema,
        write,
        run: Box::new(move |c, v| {
            let input = serde_json::from_value(v).map_err(|e| Error::Bad(format!("Tham số không hợp lệ: {e}")))?;
            f(c, input)
        }),
    }
}

#[derive(Deserialize, JsonSchema)]
struct Empty {}
#[derive(Deserialize, JsonSchema)]
struct BoardId {
    board_id: String,
}
#[derive(Deserialize, JsonSchema)]
struct CardId {
    card_id: String,
}
#[derive(Deserialize, JsonSchema)]
struct Search {
    /// Text to look for in titles, descriptions and comments. Vietnamese diacritics are ignored.
    query: String,
}
#[derive(Deserialize, JsonSchema)]
struct NewBoard {
    workspace_id: String,
    name: String,
    /// List names from left to right.
    lists: Vec<String>,
}
#[derive(Deserialize, JsonSchema)]
struct NewList {
    board_id: String,
    name: String,
}
#[derive(Deserialize, JsonSchema)]
struct EditList {
    list_id: String,
    name: Option<String>,
    /// true archives the list, false restores it.
    archived: Option<bool>,
}
#[derive(Deserialize, JsonSchema)]
struct NewCard {
    list_id: String,
    title: String,
    /// Markdown.
    description: Option<String>,
    /// Local time, YYYY-MM-DD or YYYY-MM-DDTHH:MM.
    due: Option<String>,
    /// Ids of existing labels on the same board.
    label_ids: Option<Vec<String>>,
    /// Ids of board members to assign.
    member_ids: Option<Vec<String>>,
    /// Items for an initial checklist.
    checklist: Option<Vec<String>>,
}
#[derive(Deserialize, JsonSchema)]
struct EditCard {
    card_id: String,
    title: Option<String>,
    /// Markdown. Replaces the whole description.
    description: Option<String>,
    /// Local time, YYYY-MM-DD or YYYY-MM-DDTHH:MM. An empty string clears it.
    start: Option<String>,
    /// Local time, YYYY-MM-DD or YYYY-MM-DDTHH:MM. An empty string clears it.
    due: Option<String>,
    /// Whether the card's work is complete.
    done: Option<bool>,
    /// true archives the card, false restores it.
    archived: Option<bool>,
}
#[derive(Deserialize, JsonSchema)]
struct Move {
    card_id: String,
    list_id: String,
    /// Zero-based position in the list. Omit to put the card at the bottom.
    index: Option<usize>,
}
#[derive(Deserialize, JsonSchema)]
struct CardLabels {
    card_id: String,
    add: Option<Vec<String>>,
    remove: Option<Vec<String>>,
}
#[derive(Deserialize, JsonSchema)]
struct NewLabel {
    board_id: String,
    name: String,
    /// One of: green, yellow, orange, red, purple, blue, teal, pink, brown, gray.
    color: String,
}
#[derive(Deserialize, JsonSchema)]
struct NewChecklist {
    card_id: String,
    name: String,
    items: Vec<String>,
}
#[derive(Deserialize, JsonSchema)]
struct EditItem {
    item_id: String,
    text: Option<String>,
    done: Option<bool>,
}
#[derive(Deserialize, JsonSchema)]
struct NewComment {
    card_id: String,
    /// Markdown. Write @Full Name to mention a board member.
    text: String,
}
#[derive(Deserialize, JsonSchema)]
struct FieldInput {
    card_id: String,
    field_id: String,
    /// The new value; an empty string clears it.
    value: String,
}

fn brief(k: &Card, b: Option<&Board>) -> Value {
    let mut v = json!({ "id": k.id, "number": k.number, "title": k.title, "list_id": k.list_id, "done": k.done });
    let o = v.as_object_mut().unwrap();
    if let Some(d) = &k.start {
        o.insert("start".into(), json!(d));
    }
    if let Some(d) = &k.due {
        o.insert("due".into(), json!(d));
        o.insert("overdue".into(), json!(!k.done && *d < query::now_text()));
    }
    if k.checks_total > 0 {
        o.insert("checklist".into(), json!(format!("{}/{}", k.checks_done, k.checks_total)));
    }
    if k.comments > 0 {
        o.insert("comments".into(), json!(k.comments));
    }
    if let Some(b) = b {
        let labels: Vec<_> = b.labels.iter().filter(|l| k.labels.contains(&l.id)).map(|l| if l.name.is_empty() { &l.color } else { &l.name }).collect();
        let members: Vec<_> = b.members.iter().filter(|m| k.members.contains(&m.user.id)).map(|m| &m.user.name).collect();
        if !labels.is_empty() {
            o.insert("labels".into(), json!(labels));
        }
        if !members.is_empty() {
            o.insert("members".into(), json!(members));
        }
    }
    v
}

fn hit(h: &CardHit) -> Value {
    let mut v = brief(&h.card, None);
    v["board"] = json!(h.board_name);
    v["board_id"] = json!(h.card.board_id);
    v["list"] = json!(h.list_name);
    v
}

fn clearable(s: Option<String>) -> Option<Option<String>> {
    s.map(|s| Some(s).filter(|s| !s.trim().is_empty()))
}

fn report(c: &Ctx, id: &str) -> Result<Value> {
    let b = query::board(c, id)?;
    let (now, week) = (query::now_text(), (local_now() - chrono::Duration::days(7)).timestamp_millis());
    let cards = b.open_cards();
    let lists: Vec<_> = b.open_lists().iter().map(|l| json!({ "list": l.name, "cards": b.cards_in(&l.id).len(), "wip_limit": l.wip_limit })).collect();
    let people: Vec<_> = b
        .members
        .iter()
        .map(|m| {
            let mine: Vec<_> = cards.iter().filter(|k| k.members.contains(&m.user.id)).collect();
            json!({ "name": m.user.name, "open": mine.iter().filter(|k| !k.done).count(),
                "overdue": mine.iter().filter(|k| !k.done && k.due.as_ref().is_some_and(|d| *d < now)).count() })
        })
        .collect();
    let pick = |f: &dyn Fn(&Card) -> bool| cards.iter().filter(|k| f(k)).take(30).map(|k| brief(k, Some(&b))).collect::<Vec<_>>();
    Ok(json!({
        "board": b.name, "now": now, "lists": lists, "people": people,
        "total": cards.len(), "done": cards.iter().filter(|k| k.done).count(),
        "created_last_7_days": b.cards.iter().filter(|k| k.created_at >= week).count(),
        "completed_last_7_days": b.cards.iter().filter(|k| k.completed_at.is_some_and(|t| t >= week)).count(),
        "overdue": pick(&|k| !k.done && k.due.as_ref().is_some_and(|d| *d < now)),
        "unassigned": pick(&|k| !k.done && k.members.is_empty()),
        "not_updated_for_7_days": pick(&|k| !k.done && k.updated_at < week),
    }))
}

pub static TOOLS: LazyLock<Vec<Tool>> = LazyLock::new(|| {
    let run = ops::exec;
    vec![
        tool("list_boards", "Xem danh sách bảng", false, "List the workspaces and boards the user can see, with their ids.", |c, _: Empty| {
            let h = query::home(c)?;
            Ok(json!(h.workspaces.iter().map(|w| json!({
                "workspace_id": w.id, "workspace": w.name, "role": w.role,
                "boards": w.boards.iter().filter(|b| !b.closed).map(|b| json!({ "id": b.id, "name": b.name, "open_cards": b.open_cards, "starred": b.starred })).collect::<Vec<_>>()
            })).collect::<Vec<_>>()))
        }),
        tool("get_board", "Đọc bảng", false, "Read one board: its lists, open cards, labels, members and custom fields. Call this before changing a board, to get the ids.", |c, i: BoardId| {
            let b = query::board(c, &i.board_id)?;
            let lists: Vec<_> = b.open_lists().iter().map(|l| json!({
                "id": l.id, "name": l.name, "wip_limit": l.wip_limit,
                "cards": b.cards_in(&l.id).iter().map(|k| brief(k, Some(&b))).collect::<Vec<_>>()
            })).collect();
            Ok(json!({
                "id": b.id, "name": b.name, "description": b.description, "your_role": b.role, "closed": b.closed, "lists": lists,
                "labels": b.labels, "fields": b.fields,
                "members": b.members.iter().map(|m| json!({ "id": m.user.id, "name": m.user.name, "role": m.role })).collect::<Vec<_>>()
            }))
        }),
        tool("get_card", "Đọc thẻ", false, "Read one card in full: description, checklists with item ids, comments, attachments and custom field values.", |c, i: CardId| {
            let d = query::card_detail(c, &i.card_id)?;
            let b = query::board(c, &d.card.board_id)?;
            let mut v = brief(&d.card, Some(&b));
            v["board_id"] = json!(b.id);
            v["list"] = json!(b.list(&d.card.list_id).map(|l| &l.name));
            v["archived"] = json!(d.card.archived);
            v["description"] = json!(d.description);
            v["checklists"] = json!(d.checklists);
            v["fields"] = json!(d.card.fields);
            v["comments"] = json!(d.comments.iter().take(50).map(|m| json!({ "by": m.user.name, "text": m.text })).collect::<Vec<_>>());
            v["attachments"] = json!(d.attachments.iter().map(|a| json!({ "name": a.name, "url": a.url })).collect::<Vec<_>>());
            Ok(v)
        }),
        tool("search", "Tìm kiếm", false, "Search boards and cards across everything the user can see.", |c, i: Search| {
            let r = query::search(c, &i.query)?;
            Ok(json!({ "boards": r.boards.iter().map(|b| json!({ "id": b.id, "name": b.name })).collect::<Vec<_>>(), "cards": r.cards.iter().map(hit).collect::<Vec<_>>() }))
        }),
        tool("my_tasks", "Xem việc của tôi", false, "List unfinished cards assigned to the user, soonest due first.", |c, _: Empty| {
            Ok(json!(query::mine(c)?.iter().map(hit).collect::<Vec<_>>()))
        }),
        tool("board_report", "Thống kê bảng", false, "Statistics for one board: cards per list, workload per person, overdue, unassigned and stale cards, and what was completed in the last 7 days. Use it for progress reports.", |c, i: BoardId| {
            report(c, &i.board_id)
        }),
        tool("board_activity", "Xem hoạt động", false, "The 50 most recent activities on a board.", |c, i: BoardId| {
            Ok(json!(query::board_activity(c, &i.board_id, None)?.iter().map(|a| json!({
                "by": a.user.as_ref().map(|u| &u.name), "card": a.card_title, "action": a.text, "via": a.via,
                "at": chrono::DateTime::from_timestamp_millis(a.created_at).map(|t| t.with_timezone(local_now().offset()).format("%Y-%m-%dT%H:%M").to_string())
            })).collect::<Vec<_>>()))
        }),
        tool("create_board", "Tạo bảng", true, "Create a board with its lists. The user becomes its admin.", move |c, i: NewBoard| {
            run(c, Cmd::CreateBoard { workspace_id: i.workspace_id, name: i.name, background: "teal".into(), visibility: Visibility::Workspace, lists: i.lists })
        }),
        tool("create_list", "Thêm danh sách", true, "Add a list at the right end of a board.", move |c, i: NewList| {
            run(c, Cmd::CreateList { board_id: i.board_id, name: i.name })
        }),
        tool("update_list", "Sửa danh sách", true, "Rename, archive or restore a list.", move |c, i: EditList| {
            if let Some(name) = i.name {
                run(c, Cmd::RenameList { id: i.list_id.clone(), name })?;
            }
            if let Some(archived) = i.archived {
                run(c, Cmd::ArchiveList { id: i.list_id, archived })?;
            }
            Ok(json!({ "ok": true }))
        }),
        tool("create_card", "Tạo thẻ", true, "Create a card at the bottom of a list, optionally with due date, labels, members and a checklist.", move |c, i: NewCard| {
            let v = run(c, Cmd::CreateCard { list_id: i.list_id, title: i.title, description: i.description.unwrap_or_default() })?;
            let id = result_id(&v).unwrap_or_default();
            if let Some(due) = i.due.filter(|d| !d.trim().is_empty()) {
                run(c, Cmd::UpdateCard { id: id.clone(), patch: CardPatch { due: Some(Some(due)), ..Default::default() } })?;
            }
            for label_id in i.label_ids.unwrap_or_default() {
                run(c, Cmd::SetCardLabel { id: id.clone(), label_id, on: true })?;
            }
            for user_id in i.member_ids.unwrap_or_default() {
                run(c, Cmd::SetCardMember { id: id.clone(), user_id, on: true })?;
            }
            if let Some(items) = i.checklist.filter(|l| !l.is_empty()) {
                run(c, Cmd::AddChecklist { card_id: id, name: "Việc cần làm".into(), items })?;
            }
            Ok(v)
        }),
        tool("update_card", "Cập nhật thẻ", true, "Change a card's title, description, dates, completion or archived state. Omitted fields stay as they are.", move |c, i: EditCard| {
            let patch = CardPatch { title: i.title, description: i.description, start: clearable(i.start), due: clearable(i.due), done: i.done, archived: i.archived, cover: None };
            run(c, Cmd::UpdateCard { id: i.card_id, patch })?;
            Ok(json!({ "ok": true }))
        }),
        tool("move_card", "Chuyển thẻ", true, "Move a card to another position or list, including a list on another board.", move |c, i: Move| {
            run(c, Cmd::MoveCard { id: i.card_id, list_id: i.list_id, index: i.index })?;
            Ok(json!({ "ok": true }))
        }),
        tool("set_card_labels", "Gắn nhãn thẻ", true, "Add or remove labels on a card, by label id.", move |c, i: CardLabels| {
            for (ids, on) in [(i.add, true), (i.remove, false)] {
                for label_id in ids.unwrap_or_default() {
                    run(c, Cmd::SetCardLabel { id: i.card_id.clone(), label_id, on })?;
                }
            }
            Ok(json!({ "ok": true }))
        }),
        tool("set_card_members", "Giao việc", true, "Assign or unassign board members on a card, by user id. People who are assigned get a notification.", move |c, i: CardLabels| {
            for (ids, on) in [(i.add, true), (i.remove, false)] {
                for user_id in ids.unwrap_or_default() {
                    run(c, Cmd::SetCardMember { id: i.card_id.clone(), user_id, on })?;
                }
            }
            Ok(json!({ "ok": true }))
        }),
        tool("create_label", "Tạo nhãn", true, "Create a label on a board, or return the existing one with the same name and color.", move |c, i: NewLabel| {
            run(c, Cmd::CreateLabel { board_id: i.board_id, name: i.name, color: i.color })
        }),
        tool("add_checklist", "Thêm danh sách việc", true, "Add a checklist with items to a card.", move |c, i: NewChecklist| {
            run(c, Cmd::AddChecklist { card_id: i.card_id, name: i.name, items: i.items })
        }),
        tool("update_checklist_item", "Cập nhật việc con", true, "Tick, untick or reword one checklist item. Get item ids from get_card.", move |c, i: EditItem| {
            run(c, Cmd::UpdateCheckItem { id: i.item_id, patch: ItemPatch { text: i.text, done: i.done, ..Default::default() } })?;
            Ok(json!({ "ok": true }))
        }),
        tool("add_comment", "Bình luận", true, "Post a comment on a card as the user. Members and watchers of the card get a notification.", move |c, i: NewComment| {
            run(c, Cmd::AddComment { card_id: i.card_id, text: i.text })
        }),
        tool("set_custom_field", "Điền trường tùy chỉnh", true, "Set a custom field on a card. Get field ids from get_board.", move |c, i: FieldInput| {
            run(c, Cmd::SetField { card_id: i.card_id, field_id: i.field_id, value: i.value })?;
            Ok(json!({ "ok": true }))
        }),
    ]
});

pub fn call(c: &Ctx, name: &str, input: Value) -> Result<Value> {
    let Some(t) = TOOLS.iter().find(|t| t.name == name) else {
        return bad(format!("Không có công cụ “{name}”."));
    };
    if t.write && !c.actor.can_write {
        return Err(Error::Forbidden("Token này chỉ có quyền đọc.".into()));
    }
    t.call(c, input)
}

/// Ngữ cảnh màn hình đang mở, để người dùng nói "bảng này", "thẻ này".
pub fn screen(c: &Ctx, board: Option<&str>, card: Option<&str>) -> Result<String> {
    let mut s = format!("Bây giờ: {}. Người dùng: {} (id {}).", local_now().format("%A %Y-%m-%dT%H:%M"), c.actor.name, c.uid());
    if let Some(b) = board {
        let a = perm::access(c, b)?;
        let name: String = c.one("SELECT name FROM boards WHERE id=?", [b], |r| r.get(0))?.unwrap_or_default();
        s += &format!(" Đang mở bảng “{name}” (id {b}, vai trò {}).", a.role.label());
    }
    if let Some(k) = card {
        let d = query::card_detail(c, k)?;
        s += &format!(" Đang mở thẻ “{}” (id {k}).", d.card.title);
    }
    Ok(s)
}
