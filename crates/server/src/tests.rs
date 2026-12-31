//! Kiểm thử hành vi: gọi `ops::exec` trên cơ sở dữ liệu trong bộ nhớ, hoặc cả `router` khi HTTP là thứ cần kiểm tra.

use crate::{
    App,
    ai::Ai,
    db::{Actor, Ctx, DT, Db, local_now, new_id, now, sha},
    error::{Error, Result},
    ops, perm, query, router, rules, tools,
};
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use chrono::Duration;
use http_body_util::BodyExt;
use rusqlite::params;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    net::SocketAddr,
    ops::Deref,
    sync::{Arc, Mutex},
};
use tny_shared::*;
use tower::ServiceExt;

// ── Dựng dữ liệu ────────────────────────────────────────────────────

struct TestApp(App);

impl Deref for TestApp {
    type Target = App;
    fn deref(&self) -> &App {
        &self.0
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.db.files);
    }
}

fn app_with(ai: Ai) -> TestApp {
    TestApp(App { db: Db::memory(), ai: Arc::new(ai), limiter: Arc::default(), secure: false, sso: Arc::new(crate::sso::Sso::new(false)), tenant: Arc::default(), platform: None })
}

fn app() -> TestApp {
    app_with(Ai::fake(None))
}

/// Tạo người dùng thẳng trong cơ sở dữ liệu, bỏ qua bước băm mật khẩu cho nhanh.
fn user(db: &Db, name: &str) -> Actor {
    let id = new_id();
    db.with(&Actor::system(), |c| {
        c.run(
            "INSERT INTO users(id,email,name,password_hash,color,created_at) VALUES(?,?,?,'','teal',?)",
            params![id, mail(name), name, now()],
        )
    })
    .unwrap();
    Actor { id, name: name.into(), site_admin: false, via: "web", is_token: false, can_write: true }
}

fn mail(name: &str) -> String {
    format!("{}@tny.vn", fold(name).replace(' ', "."))
}

fn get<T>(db: &Db, a: &Actor, f: impl FnOnce(&Ctx) -> Result<T>) -> T {
    db.with(a, f).unwrap()
}

/// Một không gian có đủ vai trò và ba bảng theo ba chế độ hiển thị, mỗi bảng có hai danh sách.
struct World {
    app: TestApp,
    owner: Actor,
    admin: Actor,
    member: Actor,
    guest: Actor,
    outsider: Actor,
    ws: String,
    private: String,
    shared: String,
    public: String,
}

impl Deref for World {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}

fn world() -> World {
    let app = app();
    let [owner, admin, member, guest, outsider] = ["Chủ", "Quản Trị", "Thành Viên", "Khách", "Người Ngoài"].map(|n| user(&app.db, n));
    let ws = new(&app, &owner, Cmd::CreateWorkspace { name: "Nhóm".into(), description: String::new() });
    for (u, role) in [(&admin, WsRole::Admin), (&member, WsRole::Member), (&guest, WsRole::Guest)] {
        ok(&app, &owner, Cmd::AddWorkspaceMember { id: ws.clone(), email: mail(&u.name), role });
    }
    let [private, shared, public] = [Visibility::Private, Visibility::Workspace, Visibility::Public].map(|visibility| {
        let name = format!("Bảng {}", visibility.as_str());
        let lists = vec!["Cần làm".into(), "Đang làm".into()];
        new(&app, &owner, Cmd::CreateBoard { workspace_id: ws.clone(), name, background: "teal".into(), visibility, lists })
    });
    World { app, owner, admin, member, guest, outsider, ws, private, shared, public }
}

fn run(app: &App, a: &Actor, cmd: Cmd) -> Result<Value> {
    app.db.with(a, |c| ops::exec(c, cmd))
}

#[track_caller]
fn ok(app: &App, a: &Actor, cmd: Cmd) -> Value {
    let text = format!("{cmd:?}");
    run(app, a, cmd).unwrap_or_else(|e| panic!("{} không làm được {text}: {e:?}", a.name))
}

/// Chạy lệnh và trả về id của đối tượng vừa tạo.
#[track_caller]
fn new(app: &App, a: &Actor, cmd: Cmd) -> String {
    result_id(&ok(app, a, cmd)).unwrap()
}

#[track_caller]
fn hidden(app: &App, a: &Actor, cmd: Cmd) -> String {
    let text = format!("{cmd:?}");
    match run(app, a, cmd) {
        Err(e @ Error::NotFound(_)) => e.message(),
        r => panic!("{} phải nhận “không tìm thấy” từ {text}, nhưng: {r:?}", a.name),
    }
}

#[track_caller]
fn forbidden(app: &App, a: &Actor, cmd: Cmd) {
    let text = format!("{cmd:?}");
    match run(app, a, cmd) {
        Err(Error::Forbidden(_)) => {}
        r => panic!("{} phải bị cấm {text}, nhưng: {r:?}", a.name),
    }
}

#[track_caller]
fn refused(app: &App, a: &Actor, cmd: Cmd) {
    let text = format!("{cmd:?}");
    match run(app, a, cmd) {
        Err(Error::Bad(_)) => {}
        r => panic!("{} phải bị từ chối {text}, nhưng: {r:?}", a.name),
    }
}

fn board(app: &App, a: &Actor, id: &str) -> Board {
    get(&app.db, a, |c| query::board(c, id))
}

fn list(app: &App, a: &Actor, id: &str, i: usize) -> String {
    board(app, a, id).open_lists()[i].id.clone()
}

fn add_card(app: &App, a: &Actor, list: &str, title: &str) -> String {
    new(app, a, Cmd::CreateCard { list_id: list.into(), title: title.into(), description: String::new() })
}

fn card(app: &App, a: &Actor, id: &str) -> CardDetail {
    get(&app.db, a, |c| query::card_detail(c, id))
}

fn titles(app: &App, a: &Actor, board_id: &str, list: &str) -> Vec<String> {
    board(app, a, board_id).cards_in(list).iter().map(|k| k.title.clone()).collect()
}

fn patch(id: &str, patch: CardPatch) -> Cmd {
    Cmd::UpdateCard { id: id.into(), patch }
}

fn close(id: &str, closed: bool) -> Cmd {
    Cmd::UpdateBoard { id: id.into(), patch: BoardPatch { closed: Some(closed), ..Default::default() } }
}

fn add_member(id: &str, who: &Actor, role: BoardRole) -> Cmd {
    Cmd::AddBoardMember { id: id.into(), email: mail(&who.name), role }
}

fn notes(app: &App, a: &Actor) -> Vec<String> {
    get(&app.db, a, query::notifications).into_iter().map(|n| n.text).collect()
}

fn in_hours(h: i64) -> String {
    (local_now().naive_local() + Duration::hours(h)).format(DT).to_string()
}

// ── 1. Phân quyền ───────────────────────────────────────────────────

#[test]
fn who_sees_and_edits_which_board() {
    let w = world();
    use BoardRole::{Admin, Observer};
    let cases = [
        (&w.owner, [Some(Admin), Some(Admin), Some(Admin)]),
        (&w.admin, [Some(Admin), Some(Admin), Some(Admin)]),
        (&w.member, [None, Some(Observer), Some(Observer)]),
        (&w.guest, [None, None, Some(Observer)]),
        (&w.outsider, [None, None, Some(Observer)]),
    ];
    for (who, want) in cases {
        for (id, role) in [&w.private, &w.shared, &w.public].into_iter().zip(want) {
            let l = list(&w, &w.owner, id, 0);
            let got = w.db.with(who, |c| query::board(c, id));
            let create = Cmd::CreateCard { list_id: l, title: "Thử".into(), description: String::new() };
            match role {
                None => {
                    assert!(matches!(got, Err(Error::NotFound(_))), "{} thấy {id}", who.name);
                    hidden(&w, who, create);
                }
                Some(r) => {
                    assert_eq!(got.unwrap().role, r, "{}", who.name);
                    if r == Admin { drop(ok(&w, who, create)) } else { forbidden(&w, who, create) }
                }
            }
        }
    }
}

#[test]
fn joining_is_for_workspace_members_only() {
    let w = world();
    hidden(&w, &w.member, Cmd::JoinBoard { id: w.private.clone() });
    refused(&w, &w.guest, Cmd::JoinBoard { id: w.public.clone() });
    refused(&w, &w.outsider, Cmd::JoinBoard { id: w.public.clone() });
    ok(&w, &w.member, Cmd::JoinBoard { id: w.shared.clone() });
    assert_eq!(board(&w, &w.member, &w.shared).role, BoardRole::Member);
    add_card(&w, &w.member, &list(&w, &w.member, &w.shared, 0), "Của tôi");
    // Thành viên bảng không có quyền quản trị bảng.
    forbidden(&w, &w.member, close(&w.shared, true));
    forbidden(&w, &w.member, add_member(&w.shared, &w.outsider, BoardRole::Observer));
    forbidden(&w, &w.member, Cmd::SetBoardRole { id: w.shared.clone(), user_id: w.member.id.clone(), role: BoardRole::Admin });

    // Khách thấy bảng công khai của không gian mình trong danh sách, không thấy bảng khác.
    let home = get(&w.db, &w.guest, query::home);
    let seen: Vec<_> = home.workspaces[0].boards.iter().map(|b| &b.id).collect();
    assert_eq!(seen, [&w.public]);
}

#[test]
fn guest_only_sees_the_board_they_were_added_to() {
    let w = world();
    ok(&w, &w.owner, add_member(&w.private, &w.guest, BoardRole::Member));
    let l = list(&w, &w.guest, &w.private, 0);
    let k = add_card(&w, &w.guest, &l, "Khách làm");
    hidden(&w, &w.guest, Cmd::StarBoard { id: w.shared.clone(), starred: true });
    forbidden(&w, &w.guest, Cmd::CreateBoard { workspace_id: w.ws.clone(), name: "X".into(), background: "teal".into(), visibility: Visibility::Private, lists: vec![] });
    // Bị gỡ khỏi bảng thì mất quyền xem, mất việc được giao, và thông báo cũ không lộ tên mới.
    ok(&w, &w.owner, Cmd::SetCardMember { id: k.clone(), user_id: w.guest.id.clone(), on: true });
    ok(&w, &w.owner, Cmd::RemoveBoardMember { id: w.private.clone(), user_id: w.guest.id.clone() });
    ok(&w, &w.owner, patch(&k, CardPatch { title: Some("Bí mật mới".into()), ..Default::default() }));
    hidden(&w, &w.guest, Cmd::AddComment { card_id: k.clone(), text: "?".into() });
    assert!(card(&w, &w.owner, &k).card.members.is_empty());
    let old = get(&w.db, &w.guest, query::notifications);
    assert!(!old.is_empty() && old.iter().all(|n| n.card_title.is_none() && !n.text.contains("Bí mật mới")), "{old:?}");
    // Gỡ người không ở trong bảng thì báo lỗi, không ghi hoạt động giả.
    hidden(&w, &w.outsider, Cmd::RemoveBoardMember { id: w.public.clone(), user_id: w.outsider.id.clone() });
}

#[test]
fn observer_reads_and_comments_only_when_enabled() {
    let w = world();
    ok(&w, &w.owner, add_member(&w.private, &w.guest, BoardRole::Observer));
    let k = add_card(&w, &w.owner, &list(&w, &w.owner, &w.private, 0), "Thẻ");
    let say = || Cmd::AddComment { card_id: k.clone(), text: "Chào".into() };
    forbidden(&w, &w.guest, patch(&k, CardPatch { done: Some(true), ..Default::default() }));
    forbidden(&w, &w.guest, say());
    forbidden(&w, &w.guest, Cmd::VoteCard { id: k.clone(), on: true });
    ok(&w, &w.guest, Cmd::WatchCard { id: k.clone(), on: true });
    ok(&w, &w.owner, Cmd::UpdateBoard { id: w.private.clone(), patch: BoardPatch { observers_can_comment: Some(true), ..Default::default() } });
    let m = new(&w, &w.guest, say());
    ok(&w, &w.guest, Cmd::VoteCard { id: k.clone(), on: true });
    forbidden(&w, &w.guest, patch(&k, CardPatch { done: Some(true), ..Default::default() }));
    // Sửa: chỉ chủ bình luận. Xóa: chủ bình luận hoặc quản trị bảng.
    forbidden(&w, &w.owner, Cmd::EditComment { id: m.clone(), text: "Sửa trộm".into() });
    let mine = new(&w, &w.owner, say());
    forbidden(&w, &w.guest, Cmd::DeleteComment { id: mine });
    ok(&w, &w.owner, Cmd::DeleteComment { id: m });
    assert_eq!(card(&w, &w.owner, &k).comments.len(), 1);
}

#[test]
fn closed_board_rejects_edits() {
    let w = world();
    let b = &w.shared;
    let l = list(&w, &w.owner, b, 0);
    let k = add_card(&w, &w.owner, &l, "Thẻ");
    refused(&w, &w.owner, Cmd::DeleteBoard { id: b.clone() });
    ok(&w, &w.owner, close(b, true));
    let s = String::new;
    for cmd in [
        Cmd::CreateCard { list_id: l.clone(), title: "X".into(), description: s() },
        patch(&k, CardPatch { done: Some(true), ..Default::default() }),
        Cmd::CreateList { board_id: b.clone(), name: "X".into() },
        Cmd::AddComment { card_id: k.clone(), text: "X".into() },
        Cmd::VoteCard { id: k.clone(), on: true },
        Cmd::CreateLabel { board_id: b.clone(), name: "X".into(), color: "red".into() },
        Cmd::UpdateBoard { id: b.clone(), patch: BoardPatch { name: Some("X".into()), ..Default::default() } },
        add_member(b, &w.guest, BoardRole::Member),
    ] {
        refused(&w, &w.owner, cmd);
    }
    refused(&w, &w.member, Cmd::JoinBoard { id: b.clone() });
    // Không chuyển được thẻ từ bảng khác vào bảng đã đóng.
    let other = add_card(&w, &w.owner, &list(&w, &w.owner, &w.private, 0), "Khác");
    refused(&w, &w.owner, Cmd::MoveCard { id: other, list_id: l.clone(), index: None });
    assert_eq!(titles(&w, &w.owner, b, &l), ["Thẻ"]);
    ok(&w, &w.owner, close(b, false));
    add_card(&w, &w.owner, &l, "Đã mở lại");
    ok(&w, &w.owner, close(b, true));
    ok(&w, &w.owner, Cmd::DeleteBoard { id: b.clone() });
    hidden(&w, &w.owner, Cmd::StarBoard { id: b.clone(), starred: true });
}

#[test]
fn no_privilege_escalation_in_workspace() {
    let w = world();
    let set = |u: &Actor, role| Cmd::SetWorkspaceRole { id: w.ws.clone(), user_id: u.id.clone(), role };
    let invite = |role, board: Option<&String>| Cmd::CreateInvite { workspace_id: w.ws.clone(), role, board_id: board.cloned(), board_role: Some(BoardRole::Admin) };
    let add = |role| Cmd::AddWorkspaceMember { id: w.ws.clone(), email: mail(&w.outsider.name), role };

    // Quản trị không tự lên chủ sở hữu, không đụng được tới chủ sở hữu.
    for cmd in [set(&w.admin, WsRole::Owner), set(&w.owner, WsRole::Member), invite(WsRole::Owner, None), add(WsRole::Owner)] {
        forbidden(&w, &w.admin, cmd);
    }
    forbidden(&w, &w.admin, Cmd::RemoveWorkspaceMember { id: w.ws.clone(), user_id: w.owner.id.clone() });
    forbidden(&w, &w.admin, Cmd::DeleteWorkspace { id: w.ws.clone() });
    // Thành viên và khách không quản lý được ai.
    for who in [&w.member, &w.guest] {
        for cmd in [set(who, WsRole::Admin), invite(WsRole::Guest, None), invite(WsRole::Member, None), add(WsRole::Guest)] {
            forbidden(&w, who, cmd);
        }
        forbidden(&w, who, Cmd::RemoveWorkspaceMember { id: w.ws.clone(), user_id: w.admin.id.clone() });
    }
    // Người ngoài không biết không gian có tồn tại, kể cả khi đoán đúng thành viên.
    for cmd in [set(&w.outsider, WsRole::Owner), invite(WsRole::Guest, None), invite(WsRole::Guest, Some(&w.public)), add(WsRole::Guest)] {
        hidden(&w, &w.outsider, cmd);
    }
    let probe = |id: &str| hidden(&w, &w.outsider, Cmd::RemoveWorkspaceMember { id: w.ws.clone(), user_id: id.into() });
    assert_eq!(probe(&w.member.id), probe("khong-co"));

    // Quản trị bảng chỉ mời được khách, và chỉ vào bảng của mình.
    ok(&w, &w.owner, add_member(&w.private, &w.member, BoardRole::Admin));
    ok(&w, &w.member, invite(WsRole::Guest, Some(&w.private)));
    forbidden(&w, &w.member, invite(WsRole::Member, Some(&w.private)));
    forbidden(&w, &w.member, invite(WsRole::Guest, Some(&w.shared)));

    // Chủ sở hữu cuối cùng được bảo vệ.
    refused(&w, &w.owner, set(&w.owner, WsRole::Admin));
    refused(&w, &w.owner, Cmd::RemoveWorkspaceMember { id: w.ws.clone(), user_id: w.owner.id.clone() });
    ok(&w, &w.owner, set(&w.admin, WsRole::Owner));
    ok(&w, &w.owner, set(&w.owner, WsRole::Member));
    refused(&w, &w.admin, Cmd::RemoveWorkspaceMember { id: w.ws.clone(), user_id: w.admin.id.clone() });
}

#[test]
fn old_invites_cannot_restore_lost_power() {
    let w = world();
    let token = |v: Value| v["token"].as_str().unwrap().to_owned();
    let ws_invite = || Cmd::CreateInvite { workspace_id: w.ws.clone(), role: WsRole::Admin, board_id: None, board_role: None };
    let t = token(ok(&w, &w.admin, ws_invite()));
    ok(&w, &w.owner, Cmd::RemoveWorkspaceMember { id: w.ws.clone(), user_id: w.admin.id.clone() });
    refused(&w, &w.admin, Cmd::AcceptInvite { token: t });

    // Quản trị bảng bị gỡ cũng không tự mời lại mình; hạ quyền rồi thì lời mời cũ hết hiệu lực.
    ok(&w, &w.owner, add_member(&w.private, &w.guest, BoardRole::Admin));
    let board_invite = || Cmd::CreateInvite { workspace_id: w.ws.clone(), role: WsRole::Guest, board_id: Some(w.private.clone()), board_role: Some(BoardRole::Admin) };
    let t = token(ok(&w, &w.guest, board_invite()));
    ok(&w, &w.owner, Cmd::RemoveBoardMember { id: w.private.clone(), user_id: w.guest.id.clone() });
    refused(&w, &w.guest, Cmd::AcceptInvite { token: t });
    ok(&w, &w.owner, add_member(&w.private, &w.guest, BoardRole::Admin));
    let t = token(ok(&w, &w.guest, board_invite()));
    ok(&w, &w.owner, Cmd::SetBoardRole { id: w.private.clone(), user_id: w.guest.id.clone(), role: BoardRole::Observer });
    refused(&w, &w.outsider, Cmd::AcceptInvite { token: t });
    // Lời mời của người còn quyền thì không bị ảnh hưởng.
    let t = token(ok(&w, &w.owner, ws_invite()));
    ok(&w, &w.owner, add_member(&w.private, &w.member, BoardRole::Observer));
    ok(&w, &w.outsider, Cmd::AcceptInvite { token: t });
}

// ── 2. Lệnh nhận id của đối tượng con ───────────────────────────────

#[test]
fn child_ids_of_foreign_boards_are_refused() {
    let w = world();
    let o = &w.owner;
    let (l, l2) = (list(&w, o, &w.private, 0), list(&w, o, &w.private, 1));
    let k = add_card(&w, o, &l, "Mật");
    let label = board(&w, o, &w.private).labels[0].id.clone();
    let field = new(&w, o, Cmd::CreateField { board_id: w.private.clone(), name: "Mã".into(), kind: FieldKind::Text, options: vec![] });
    let checklist = new(&w, o, Cmd::AddChecklist { card_id: k.clone(), name: "Việc".into(), items: vec!["Một".into()] });
    let item = card(&w, o, &k).checklists[0].items[0].id.clone();
    let comment = new(&w, o, Cmd::AddComment { card_id: k.clone(), text: "Mật".into() });
    let link = new(&w, o, Cmd::AddLink { card_id: k.clone(), url: "https://tny.vn".into(), name: String::new() });
    let rule = new(&w, o, Cmd::SaveRule { board_id: w.private.clone(), id: None, name: "Nút".into(), enabled: true, trigger: Trigger::Button, actions: vec![Action::Archive] });

    // Kẻ tấn công có bảng riêng với đủ quyền, và thử trỏ id sang bảng của người khác.
    let x = &w.outsider;
    let ws = new(&w, x, Cmd::CreateWorkspace { name: "Riêng".into(), description: String::new() });
    let own = new(&w, x, Cmd::CreateBoard { workspace_id: ws.clone(), name: "Của tôi".into(), background: "teal".into(), visibility: Visibility::Private, lists: vec!["A".into()] });
    let own_list = list(&w, x, &own, 0);
    let own_card = add_card(&w, x, &own_list, "Mồi");

    let s = |v: &str| v.to_owned();
    let commands = |k: &str, l: &str, l2: &str, label: &str, field: &str, checklist: &str, item: &str, comment: &str, link: &str, rule: &str| {
        vec![
            Cmd::RenameList { id: s(l), name: s("X") },
            Cmd::MoveList { id: s(l), index: 0 },
            Cmd::SetListLimit { id: s(l), limit: Some(1) },
            Cmd::ArchiveList { id: s(l), archived: true },
            Cmd::CopyList { id: s(l), name: s("X") },
            Cmd::SortList { id: s(l), by: SortBy::Title },
            Cmd::MoveAllCards { from: s(l), to: s(l2) },
            Cmd::MoveAllCards { from: s(l), to: own_list.clone() },
            Cmd::MoveAllCards { from: own_list.clone(), to: s(l) },
            Cmd::ArchiveAllCards { list_id: s(l) },
            Cmd::CreateCard { list_id: s(l), title: s("X"), description: s("") },
            patch(k, CardPatch { title: Some(s("X")), ..Default::default() }),
            Cmd::MoveCard { id: s(k), list_id: own_list.clone(), index: None },
            Cmd::MoveCard { id: own_card.clone(), list_id: s(l), index: None },
            Cmd::CopyCard { id: s(k), list_id: own_list.clone(), title: s("X") },
            Cmd::CopyCard { id: own_card.clone(), list_id: s(l), title: s("X") },
            Cmd::DeleteCard { id: s(k) },
            Cmd::SetCardLabel { id: s(k), label_id: s(label), on: true },
            Cmd::SetCardLabel { id: own_card.clone(), label_id: s(label), on: true },
            Cmd::SetCardMember { id: s(k), user_id: x.id.clone(), on: true },
            Cmd::WatchCard { id: s(k), on: true },
            Cmd::VoteCard { id: s(k), on: true },
            Cmd::SetField { card_id: s(k), field_id: s(field), value: s("X") },
            Cmd::SetField { card_id: own_card.clone(), field_id: s(field), value: s("X") },
            Cmd::UpdateLabel { id: s(label), name: s("X"), color: s("red") },
            Cmd::DeleteLabel { id: s(label) },
            Cmd::DeleteField { id: s(field) },
            Cmd::AddChecklist { card_id: s(k), name: s("X"), items: vec![] },
            Cmd::RenameChecklist { id: s(checklist), name: s("X") },
            Cmd::DeleteChecklist { id: s(checklist) },
            Cmd::AddCheckItem { checklist_id: s(checklist), text: s("X") },
            Cmd::UpdateCheckItem { id: s(item), patch: ItemPatch { done: Some(true), ..Default::default() } },
            Cmd::DeleteCheckItem { id: s(item) },
            Cmd::AddComment { card_id: s(k), text: s("X") },
            Cmd::EditComment { id: s(comment), text: s("X") },
            Cmd::DeleteComment { id: s(comment) },
            Cmd::AddLink { card_id: s(k), url: s("https://x.vn"), name: s("") },
            Cmd::DeleteAttachment { id: s(link) },
            Cmd::SaveRule { board_id: own.clone(), id: Some(s(rule)), name: s("X"), enabled: true, trigger: Trigger::Button, actions: vec![Action::Archive] },
            Cmd::SaveRule { board_id: own.clone(), id: None, name: s("X"), enabled: true, trigger: Trigger::Button, actions: vec![Action::MoveTo { list_id: s(l) }] },
            Cmd::SaveRule { board_id: own.clone(), id: None, name: s("X"), enabled: true, trigger: Trigger::Button, actions: vec![Action::AddLabel { label_id: s(label) }] },
            Cmd::DeleteRule { id: s(rule) },
            Cmd::RunRule { id: s(rule), card_id: s(k) },
            Cmd::RunRule { id: s(rule), card_id: own_card.clone() },
        ]
    };
    let before = (board(&w, o, &w.private), card(&w, o, &k));
    let real = commands(&k, &l, &l2, &label, &field, &checklist, &item, &comment, &link, &rule);
    let fake = commands("0", "0", "0", "0", "0", "0", "0", "0", "0", "0");
    for (r, f) in real.into_iter().zip(fake) {
        // Lời báo lỗi phải giống hệt trường hợp id không tồn tại, để không dò được id thật.
        assert_eq!(hidden(&w, x, r.clone()), hidden(&w, x, f), "{r:?}");
    }
    assert_eq!(before, (board(&w, o, &w.private), card(&w, o, &k)));
    assert_eq!(titles(&w, x, &own, &own_list), ["Mồi"]);
}

// ── 3. Thẻ ──────────────────────────────────────────────────────────

#[test]
fn move_card_keeps_requested_order() {
    let w = world();
    let (o, b) = (&w.owner, &w.private);
    let l = list(&w, o, b, 0);
    let ids: Vec<String> = ["A", "B", "C", "D"].iter().map(|t| add_card(&w, o, &l, t)).collect();
    let mv = |i: usize, index| ok(&w, o, Cmd::MoveCard { id: ids[i].clone(), list_id: l.clone(), index });
    mv(3, Some(0));
    assert_eq!(titles(&w, o, b, &l), ["D", "A", "B", "C"]);
    mv(3, Some(2));
    assert_eq!(titles(&w, o, b, &l), ["A", "B", "D", "C"]);
    mv(0, None);
    assert_eq!(titles(&w, o, b, &l), ["B", "D", "C", "A"]);
    mv(1, Some(99));
    assert_eq!(titles(&w, o, b, &l), ["D", "C", "A", "B"]);

    // Chèn liên tục vào cùng một khe: số thực cạn độ chính xác thì phải dồn lại, thứ tự vẫn đúng.
    let mut want = titles(&w, o, b, &l);
    for i in 0..120 {
        let t = format!("N{i}");
        let id = add_card(&w, o, &l, &t);
        ok(&w, o, Cmd::MoveCard { id, list_id: l.clone(), index: Some(1) });
        want.insert(1, t);
    }
    assert_eq!(titles(&w, o, b, &l), want);

    ok(&w, o, Cmd::SortList { id: l.clone(), by: SortBy::Title });
    assert_eq!(titles(&w, o, b, &l)[..4], ["A", "B", "C", "D"]);
    ok(&w, o, Cmd::MoveList { id: l.clone(), index: 1 });
    assert_eq!(list(&w, o, b, 1), l);
}

#[test]
fn move_card_to_another_board() {
    let w = world();
    let o = &w.owner;
    ok(&w, o, add_member(&w.private, &w.guest, BoardRole::Member));
    let k = add_card(&w, o, &list(&w, o, &w.private, 0), "Đi xa");
    let tag = |name: &str| new(&w, o, Cmd::CreateLabel { board_id: w.private.clone(), name: name.into(), color: "red".into() });
    for label_id in [tag("Khẩn cấp"), tag("Chỉ có ở đây")] {
        ok(&w, o, Cmd::SetCardLabel { id: k.clone(), label_id, on: true });
    }
    for u in [&w.guest, o] {
        ok(&w, o, Cmd::SetCardMember { id: k.clone(), user_id: u.id.clone(), on: true });
    }
    ok(&w, o, Cmd::AddChecklist { card_id: k.clone(), name: "Việc".into(), items: vec!["Một".into()] });
    let item = card(&w, o, &k).checklists[0].items[0].id.clone();
    ok(&w, o, Cmd::UpdateCheckItem { id: item, patch: ItemPatch { assignee: Some(Some(w.guest.id.clone())), ..Default::default() } });
    let before = board(&w, o, &w.shared).labels.len();
    add_card(&w, o, &list(&w, o, &w.shared, 1), "Có sẵn");

    ok(&w, o, Cmd::MoveCard { id: k.clone(), list_id: list(&w, o, &w.shared, 1), index: Some(0) });
    let (b, d) = (board(&w, o, &w.shared), card(&w, o, &k));
    assert_eq!(d.card.board_id, w.shared);
    assert_eq!(d.card.number, 2, "số thẻ lấy theo bảng mới");
    assert_eq!(titles(&w, o, &w.shared, &d.card.list_id), ["Đi xa", "Có sẵn"]);
    // Nhãn trùng tên và màu thì dùng lại, nhãn lạ thì tạo mới; mọi nhãn đều thuộc bảng đích.
    let mut names: Vec<_> = b.labels.iter().filter(|x| d.card.labels.contains(&x.id)).map(|x| x.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Chỉ có ở đây", "Khẩn cấp"]);
    assert_eq!((b.labels.len(), d.card.labels.len()), (before + 1, 2));
    // Người không ở bảng mới bị gỡ khỏi thẻ và khỏi việc con.
    assert_eq!(d.card.members, std::slice::from_ref(&o.id));
    assert_eq!(d.checklists[0].items[0].assignee, None);
    hidden(&w, &w.guest, Cmd::WatchCard { id: k.clone(), on: true });
    // Nhật ký của bảng cũ không dẫn tới thẻ đã chuyển đi.
    let old = get(&w.db, &w.guest, |c| query::board_activity(c, &w.private, None));
    assert!(old.iter().all(|a| a.card_id.as_deref() != Some(&k)));
}

#[test]
fn copy_card_list_and_board() {
    let w = world();
    let o = &w.owner;
    let l = list(&w, o, &w.private, 0);
    let k = add_card(&w, o, &l, "Mẫu");
    let label = board(&w, o, &w.private).labels[0].clone();
    ok(&w, o, Cmd::SetCardLabel { id: k.clone(), label_id: label.id.clone(), on: true });
    ok(&w, o, patch(&k, CardPatch { description: Some("Mô tả".into()), due: Some(Some("2030-01-02".into())), ..Default::default() }));
    ok(&w, o, Cmd::AddChecklist { card_id: k.clone(), name: "Việc".into(), items: vec!["Một".into(), "Hai".into()] });
    ok(&w, o, Cmd::AddComment { card_id: k.clone(), text: "Không chép".into() });
    let gone = add_card(&w, o, &l, "Đã cất");
    ok(&w, o, patch(&gone, CardPatch { archived: Some(true), ..Default::default() }));

    let same = |d: &CardDetail| {
        assert_eq!((d.description.as_str(), d.card.due.as_deref()), ("Mô tả", Some("2030-01-02T17:00")));
        assert_eq!(d.checklists[0].items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["Một", "Hai"]);
        assert!(d.comments.is_empty());
    };
    let c1 = card(&w, o, &new(&w, o, Cmd::CopyCard { id: k.clone(), list_id: l.clone(), title: "Bản sao".into() }));
    same(&c1);
    assert_eq!(c1.card.labels, std::slice::from_ref(&label.id));
    assert_ne!(c1.card.number, card(&w, o, &k).card.number);

    let l2 = new(&w, o, Cmd::CopyList { id: l.clone(), name: "Danh sách 2".into() });
    assert_eq!(titles(&w, o, &w.private, &l2), ["Mẫu", "Bản sao"]);
    ok(&w, o, Cmd::ArchiveList { id: l2.clone(), archived: true });
    refused(&w, o, Cmd::CopyCard { id: k.clone(), list_id: l2, title: "X".into() });

    let copy = |with_cards| new(&w, o, Cmd::CopyBoard { id: w.private.clone(), workspace_id: w.ws.clone(), name: "Bảng 2".into(), with_cards });
    let b = board(&w, o, &copy(true));
    assert_eq!(b.open_lists().iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Cần làm", "Đang làm"]);
    assert_eq!(b.cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Mẫu", "Bản sao"]);
    let d = card(&w, o, &b.cards[0].id);
    same(&d);
    assert!(b.labels.iter().any(|x| d.card.labels == [x.id.clone()] && x.name == label.name && x.id != label.id));
    assert!(board(&w, o, &copy(false)).cards.is_empty());
    // Bản sao của bảng riêng tư không lộ ra cả không gian.
    hidden(&w, &w.member, Cmd::StarBoard { id: b.id, starred: true });
}

#[test]
fn archive_restore_delete() {
    let w = world();
    let (o, b) = (&w.owner, &w.private);
    let l = list(&w, o, b, 0);
    let [a, _, _] = ["A", "B", "C"].map(|t| add_card(&w, o, &l, t));
    let set = |v| ok(&w, o, patch(&a, CardPatch { archived: Some(v), ..Default::default() }));
    refused(&w, o, Cmd::DeleteCard { id: a.clone() });
    set(true);
    assert_eq!(titles(&w, o, b, &l), ["B", "C"]);
    set(false);
    assert_eq!(titles(&w, o, b, &l), ["B", "C", "A"]);
    set(true);
    ok(&w, o, Cmd::DeleteCard { id: a.clone() });
    hidden(&w, o, Cmd::WatchCard { id: a, on: true });
    ok(&w, o, Cmd::ArchiveAllCards { list_id: l.clone() });
    assert!(titles(&w, o, b, &l).is_empty());
}

#[test]
fn patch_clears_or_keeps_dates() {
    let w = world();
    let o = &w.owner;
    let k = add_card(&w, o, &list(&w, o, &w.private, 0), "Thẻ");
    let send = |v: Value| {
        let mut cmd = json!({ "cmd": "update_card", "id": k, "patch": {} });
        cmd["patch"] = v;
        run(&w, o, serde_json::from_value(cmd).unwrap())
    };
    let dates = || {
        let c = card(&w, o, &k).card;
        (c.start, c.due)
    };
    let s = |v: &str| Some(v.to_owned());
    send(json!({ "start": "2030-01-01T08:00", "due": "2030-01-02" })).unwrap();
    assert_eq!(dates(), (s("2030-01-01T08:00"), s("2030-01-02T17:00")));
    send(json!({ "title": "Đổi tên" })).unwrap();
    assert_eq!(dates(), (s("2030-01-01T08:00"), s("2030-01-02T17:00")));
    assert!(matches!(send(json!({ "due": "2029-12-31" })), Err(Error::Bad(_))));
    assert!(matches!(send(json!({ "due": "ngày mai" })), Err(Error::Bad(_))));
    send(json!({ "start": null })).unwrap();
    assert_eq!(dates(), (None, s("2030-01-02T17:00")));
    send(json!({ "due": null, "done": true })).unwrap();
    assert_eq!(dates(), (None, None));
    assert!(card(&w, o, &k).card.completed_at.is_some());
}

#[test]
fn custom_fields_validate_by_kind() {
    let w = world();
    let o = &w.owner;
    let k = add_card(&w, o, &list(&w, o, &w.private, 0), "Thẻ");
    let set = |kind, options: &[&str], value: &str| {
        let options = options.iter().map(|s| s.to_string()).collect();
        let field_id = new(&w, o, Cmd::CreateField { board_id: w.private.clone(), name: "Trường".into(), kind, options });
        run(&w, o, Cmd::SetField { card_id: k.clone(), field_id: field_id.clone(), value: value.into() })?;
        Ok(card(&w, o, &k).card.fields.into_iter().find(|f| f.field_id == field_id).map(|f| f.value))
    };
    let some = |v: &str| Some(v.to_owned());
    let check = |r: Result<Option<String>>| r.unwrap();
    assert_eq!(check(set(FieldKind::Number, &[], "1,5")), some("1.5"));
    assert_eq!(check(set(FieldKind::Date, &[], "2030-01-02")), some("2030-01-02"));
    assert_eq!(check(set(FieldKind::Checkbox, &[], "true")), some("true"));
    assert_eq!(check(set(FieldKind::Checkbox, &[], "false")), None);
    assert_eq!(check(set(FieldKind::Select, &["Cao", "Thấp"], "Cao")), some("Cao"));
    assert_eq!(check(set(FieldKind::Text, &[], "a\",b")), some("a\",b"));
    for (kind, options, value) in [(FieldKind::Number, &[][..], "nhiều"), (FieldKind::Date, &[], "hôm qua"), (FieldKind::Checkbox, &[], "có lẽ"), (FieldKind::Select, &["Cao"], "Vừa")] {
        assert!(matches!(set(kind, options, value), Err(Error::Bad(_))), "{kind:?}");
    }
}

#[test]
fn mentions_and_followers_are_notified_once() {
    let w = world();
    let o = &w.owner;
    let (an, binh) = (user(&w.db, "An"), user(&w.db, "An Bình"));
    for u in [&an, &binh] {
        ok(&w, o, add_member(&w.private, u, BoardRole::Member));
    }
    let k = add_card(&w, o, &list(&w, o, &w.private, 0), "Thẻ");
    ok(&w, &an, Cmd::WatchCard { id: k.clone(), on: true });
    let count = |u: &Actor| notes(&w, u).len();
    let (a0, b0) = (count(&an), count(&binh));
    ok(&w, o, Cmd::AddComment { card_id: k.clone(), text: "Nhờ @An Bình xem".into() });
    assert!(notes(&w, &binh)[0].contains("nhắc đến bạn"));
    // An theo dõi thẻ nên được báo có bình luận, nhưng không bị coi là được nhắc tên.
    assert!(notes(&w, &an)[0].contains("đã bình luận"));
    assert_eq!((count(&an), count(&binh)), (a0 + 1, b0 + 1));
    ok(&w, &an, Cmd::AddComment { card_id: k, text: "@An, @Anh và x@an.vn".into() });
    assert_eq!((count(&an), count(&binh)), (a0 + 1, b0 + 1));
}

// ── 4. Tự động hóa ──────────────────────────────────────────────────

fn rule(w: &World, trigger: Trigger, actions: Vec<Action>) -> String {
    new(w, &w.owner, Cmd::SaveRule { board_id: w.private.clone(), id: None, name: "Quy tắc".into(), enabled: true, trigger, actions })
}

#[test]
fn rules_run_their_actions() {
    let w = world();
    let o = &w.owner;
    let (l1, l2) = (list(&w, o, &w.private, 0), list(&w, o, &w.private, 1));
    let label_id = board(&w, o, &w.private).labels[0].id.clone();
    ok(&w, o, add_member(&w.private, &w.member, BoardRole::Member));
    rule(&w, Trigger::CardMoved { list_id: l2.clone() }, vec![
        Action::AddLabel { label_id: label_id.clone() },
        Action::Assign { user_id: w.member.id.clone() },
        Action::DueInDays { days: 3 },
        Action::AddChecklist { name: "Kiểm tra".into(), items: vec!["Một".into()] },
        Action::Comment { text: "Tự động".into() },
    ]);
    let k = add_card(&w, o, &l1, "Thẻ");
    assert!(card(&w, o, &k).card.labels.is_empty());
    ok(&w, o, Cmd::MoveCard { id: k.clone(), list_id: l2.clone(), index: None });
    let d = card(&w, o, &k);
    let due = format!("{}T17:00", (local_now() + Duration::days(3)).format("%Y-%m-%d"));
    assert_eq!((d.card.labels, d.card.members, d.card.due), (vec![label_id.clone()], vec![w.member.id.clone()], Some(due)));
    assert_eq!((d.checklists.len(), d.comments.len()), (1, 1));
    assert!(d.activity.iter().any(|a| a.via == "rule"));
    assert!(notes(&w, &w.member).iter().any(|n| n.contains("giao cho bạn")));
    assert_eq!(board(&w, o, &w.private).rules[0].runs, 1);

    // Xong hết việc con → hoàn thành; quy tắc này không kéo theo quy tắc "khi hoàn thành".
    rule(&w, Trigger::ChecklistsDone, vec![Action::SetDone { done: true }]);
    let archive = rule(&w, Trigger::CardCompleted, vec![Action::Archive]);
    let item = card(&w, o, &k).checklists[0].items[0].id.clone();
    ok(&w, o, Cmd::UpdateCheckItem { id: item, patch: ItemPatch { done: Some(true), ..Default::default() } });
    let c = card(&w, o, &k).card;
    assert!(c.done && !c.archived);
    let runs = |id: &str| board(&w, o, &w.private).rules.iter().find(|r| r.id == id).unwrap().runs;
    assert_eq!(runs(&archive), 0);

    // Nút bấm chỉ chạy đúng loại nút.
    refused(&w, o, Cmd::RunRule { id: archive, card_id: k.clone() });
    let button = rule(&w, Trigger::Button, vec![Action::RemoveLabel { label_id }]);
    ok(&w, &w.member, Cmd::RunRule { id: button, card_id: k.clone() });
    assert!(card(&w, o, &k).card.labels.is_empty());
}

#[test]
fn rules_do_not_loop() {
    let w = world();
    let o = &w.owner;
    let (l1, l2) = (list(&w, o, &w.private, 0), list(&w, o, &w.private, 1));
    let a = rule(&w, Trigger::CardMoved { list_id: l2.clone() }, vec![Action::MoveTo { list_id: l1.clone() }]);
    let b = rule(&w, Trigger::CardMoved { list_id: l1.clone() }, vec![Action::MoveTo { list_id: l2.clone() }]);
    let k = add_card(&w, o, &l1, "Bóng bàn");
    ok(&w, o, Cmd::MoveCard { id: k.clone(), list_id: l2, index: None });
    assert_eq!(card(&w, o, &k).card.list_id, l1);
    let rules = board(&w, o, &w.private).rules;
    assert_eq!([a, b].map(|id| rules.iter().find(|r| r.id == id).unwrap().runs), [1, 0]);
}

#[test]
fn rules_skip_deleted_references() {
    let w = world();
    let o = &w.owner;
    let (l1, l2) = (list(&w, o, &w.private, 0), list(&w, o, &w.private, 1));
    let label_id = new(&w, o, Cmd::CreateLabel { board_id: w.private.clone(), name: "Tạm".into(), color: "gray".into() });
    ok(&w, o, add_member(&w.private, &w.guest, BoardRole::Member));
    rule(&w, Trigger::CardCreated { list_id: Some(l1.clone()) }, vec![
        Action::AddLabel { label_id: label_id.clone() },
        Action::MoveTo { list_id: l2.clone() },
        Action::Assign { user_id: w.guest.id.clone() },
        Action::SetDone { done: true },
    ]);
    ok(&w, o, Cmd::DeleteLabel { id: label_id.clone() });
    ok(&w, o, Cmd::ArchiveList { id: l2.clone(), archived: true });
    ok(&w, o, Cmd::RemoveBoardMember { id: w.private.clone(), user_id: w.guest.id.clone() });
    let c = card(&w, o, &add_card(&w, o, &l1, "Vẫn chạy")).card;
    assert!(c.done && c.members.is_empty() && c.labels.is_empty() && c.list_id == l1);
    // Không lưu được quy tắc trỏ tới thứ đã xóa hoặc chắc chắn sẽ hỏng khi chạy.
    let save = |actions| run(&w, o, Cmd::SaveRule { board_id: w.private.clone(), id: None, name: "X".into(), enabled: true, trigger: Trigger::Button, actions });
    for a in [
        Action::AddLabel { label_id },
        Action::MoveTo { list_id: l2 },
        Action::Assign { user_id: w.guest.id.clone() },
        Action::DueInDays { days: -1 },
        Action::Comment { text: " ".into() },
        Action::AddChecklist { name: "Việc".into(), items: vec!["x".repeat(1001)] },
    ] {
        assert!(matches!(save(vec![a.clone()]), Err(Error::NotFound(_) | Error::Bad(_))), "{a:?}");
    }
    assert!(save(vec![]).is_err());
}

#[test]
fn scan_due_reminds_once_per_milestone() {
    let w = world();
    let o = &w.owner;
    ok(&w, o, add_member(&w.private, &w.member, BoardRole::Member));
    let l = list(&w, o, &w.private, 0);
    let label = |i: usize| board(&w, o, &w.private).labels[i].id.clone();
    rule(&w, Trigger::DueSoon, vec![Action::AddLabel { label_id: label(0) }, Action::Comment { text: "Sắp đến hạn".into() }]);
    rule(&w, Trigger::Overdue, vec![Action::AddLabel { label_id: label(1) }]);
    let k = add_card(&w, o, &l, "Gấp");
    let later = add_card(&w, o, &l, "Còn lâu");
    let done = add_card(&w, o, &l, "Đã xong");
    let due = |id: &str, h, done| ok(&w, o, patch(id, CardPatch { due: Some(Some(in_hours(h))), done, ..Default::default() }));
    due(&k, 5, None);
    due(&later, 48, None);
    due(&done, -5, Some(true));
    for id in [&k, &later, &done] {
        ok(&w, o, Cmd::SetCardMember { id: id.clone(), user_id: w.member.id.clone(), on: true });
    }
    let n = notes(&w, &w.member).len();
    let scan = || w.db.with(&Actor::system(), rules::scan_due).unwrap();
    scan();
    scan();
    assert_eq!(notes(&w, &w.member).len(), n + 1);
    assert!(notes(&w, &w.member)[0].contains("sắp đến hạn"));
    let d = card(&w, o, &k);
    assert_eq!(d.card.labels, [label(0)]);
    // Quy tắc nền không có người thực hiện nên ghi vào hoạt động, không tạo bình luận.
    assert!(d.comments.is_empty() && d.activity.iter().any(|a| a.user.is_none() && a.text.contains("Sắp đến hạn")));
    due(&k, -1, None);
    let n = notes(&w, &w.member).len();
    scan();
    scan();
    assert_eq!(notes(&w, &w.member).len(), n + 1);
    assert!(notes(&w, &w.member)[0].contains("quá hạn"));
    assert_eq!(card(&w, o, &k).card.labels.len(), 2);
}

// ── HTTP ────────────────────────────────────────────────────────────

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("không phải JSON: {}", self.text()))
    }
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    fn header(&self, k: header::HeaderName) -> &str {
        self.headers.get(k).map_or("", |v| v.to_str().unwrap())
    }
}

/// `auth` là giá trị header Authorization ("Bearer …") hoặc cookie ("tny_session=…"); rỗng là chưa đăng nhập.
fn request(method: &str, path: &str, auth: &str) -> axum::http::request::Builder {
    let r = Request::builder().method(method).uri(path).header(header::HOST, "tny.local");
    match auth {
        "" => r,
        a if a.starts_with("Bearer ") => r.header(header::AUTHORIZATION, a),
        a => r.header(header::COOKIE, a),
    }
}

async fn open(app: &App, mut req: Request<Body>, ip: [u8; 4]) -> Response {
    req.extensions_mut().insert(ConnectInfo(SocketAddr::from((ip, 1))));
    router(app.clone()).oneshot(req).await.unwrap()
}

async fn send(app: &App, req: Request<Body>) -> Reply {
    let (head, body) = open(app, req, [10, 0, 0, 1]).await.into_parts();
    Reply { status: head.status, headers: head.headers, body: body.collect().await.unwrap().to_bytes().to_vec() }
}

fn json_body(b: axum::http::request::Builder, v: &Value) -> Request<Body> {
    b.header(header::CONTENT_TYPE, "application/json").body(Body::from(v.to_string())).unwrap()
}

async fn fetch(app: &App, path: &str, auth: &str) -> Reply {
    send(app, request("GET", path, auth).body(Body::empty()).unwrap()).await
}

async fn submit(app: &App, path: &str, auth: &str, v: Value) -> Reply {
    send(app, json_body(request("POST", path, auth), &v)).await
}

async fn submit_cmd(app: &App, auth: &str, cmd: Cmd) -> Reply {
    submit(app, "/api/cmd", auth, serde_json::to_value(cmd).unwrap()).await
}

fn session(app: &App, a: &Actor) -> String {
    let secret = new_id();
    get(&app.db, a, |c| c.run("INSERT INTO sessions VALUES(?,?,?)", params![sha(&secret), a.id, now() + 3_600_000]));
    format!("tny_session={secret}")
}

fn token(app: &App, a: &Actor, scope: TokenScope) -> String {
    let v = ok(app, a, Cmd::CreateToken { name: "Thử".into(), scope });
    format!("Bearer {}", v["token"].as_str().unwrap())
}

const PASSWORD: &str = "mật khẩu dài";

fn sign_up(name: &str, invite: Option<&str>) -> Value {
    json!({ "name": name, "email": mail(name), "password": PASSWORD, "invite": invite })
}

fn cookie_of(r: &Reply) -> String {
    let c = r.header(header::SET_COOKIE);
    assert!(c.contains("HttpOnly") && c.contains("SameSite=Lax"), "{c}");
    c.split(';').next().unwrap().to_owned()
}

// ── 5. Đăng nhập ────────────────────────────────────────────────────

#[tokio::test]
async fn first_user_is_admin_then_registration_needs_an_invite() {
    let app = app();
    assert_eq!(fetch(&app, "/api/auth/info", "").await.json(), json!({ "first_run": true, "open_registration": false, "sso": null, "sso_only": false }));
    assert_eq!(fetch(&app, "/api/me", "").await.status, 401);
    let r = submit(&app, "/api/auth/register", "", sign_up("An", None)).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let boss = cookie_of(&r);
    assert_eq!(fetch(&app, "/api/me", &boss).await.json()["site_admin"], true);
    assert_eq!(submit(&app, "/api/auth/register", "", sign_up("Bình", None)).await.status, 403);
    assert_eq!(fetch(&app, "/api/admin/users", &boss).await.json().as_array().unwrap().len(), 1);

    let ws = fetch(&app, "/api/home", &boss).await.json()["workspaces"][0]["id"].as_str().unwrap().to_owned();
    let invite = async || {
        let r = submit_cmd(&app, &boss, Cmd::CreateInvite { workspace_id: ws.clone(), role: WsRole::Member, board_id: None, board_role: None }).await.json();
        (r["id"].as_str().unwrap().to_owned(), r["token"].as_str().unwrap().to_owned())
    };
    // Một liên kết dùng được nhiều lần, có đếm số lượt.
    let (_, t) = invite().await;
    assert_eq!(fetch(&app, &format!("/api/invites/{t}"), "").await.json()["invited_by"], "An");
    for name in ["Bình", "Chi"] {
        let r = submit(&app, "/api/auth/register", "", sign_up(name, Some(&t))).await;
        assert_eq!(r.status, 200, "{}", r.text());
        let me = cookie_of(&r);
        assert_eq!(fetch(&app, "/api/me", &me).await.json()["site_admin"], false);
        assert_eq!(fetch(&app, "/api/home", &me).await.json()["workspaces"][0]["role"], "member");
        assert_eq!(fetch(&app, "/api/admin/users", &me).await.status, 403);
        assert_eq!(submit_cmd(&app, &me, Cmd::AdminSetRegistration { open: true }).await.status, 403);
    }
    assert_eq!(fetch(&app, &format!("/api/workspaces/{ws}"), &boss).await.json()["invites"][0]["uses"], 2);

    // Hết hạn hoặc đã thu hồi: không tạo tài khoản dở dang.
    get(&app.db, &Actor::system(), |c| c.run("UPDATE invites SET expires_at=1", []));
    let (id, revoked) = invite().await;
    assert_eq!(submit_cmd(&app, &boss, Cmd::RevokeInvite { id }).await.status, 200);
    for t in [&t, &revoked, "bịa"] {
        assert_eq!(submit(&app, "/api/auth/register", "", sign_up("Dũng", Some(t))).await.status, 400);
    }
    assert_eq!(fetch(&app, &format!("/api/invites/{t}"), "").await.status, 404);
    assert_eq!(fetch(&app, "/api/admin/users", &boss).await.json().as_array().unwrap().len(), 3);

    submit_cmd(&app, &boss, Cmd::AdminSetRegistration { open: true }).await;
    let r = submit(&app, "/api/auth/register", "", sign_up("Dũng", None)).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(submit(&app, "/api/auth/register", "", sign_up("Dũng", None)).await.status, 400);
    assert_eq!(fetch(&app, "/api/me", &cookie_of(&r)).await.json()["site_admin"], false);
}

#[tokio::test]
async fn login_password_and_rate_limit() {
    let app = app();
    submit(&app, "/api/auth/register", "", sign_up("An", None)).await;
    let login = async |email: &str, password: &str| submit(&app, "/api/auth/login", "", json!({ "email": email, "password": password })).await;
    assert_eq!(login("an@tny.vn", "sai").await.status, 400);
    let one = login(" AN@tny.vn ", PASSWORD).await;
    assert_eq!(one.status, 200);
    let (one, two) = (cookie_of(&one), cookie_of(&login("an@tny.vn", PASSWORD).await));

    // Đổi mật khẩu thì đăng xuất mọi thiết bị.
    let change = |current: &str| Cmd::ChangePassword { current: current.into(), new: "mật khẩu mới".into() };
    assert_eq!(submit_cmd(&app, &one, change("sai")).await.status, 400);
    assert_eq!(submit_cmd(&app, &one, change(PASSWORD)).await.status, 200);
    assert_eq!(fetch(&app, "/api/me", &two).await.status, 401);
    let c = cookie_of(&login("an@tny.vn", "mật khẩu mới").await);
    assert_eq!(submit(&app, "/api/auth/logout", &c, json!({})).await.status, 200);
    assert_eq!(fetch(&app, "/api/me", &c).await.status, 401);

    for _ in 0..10 {
        assert_eq!(login("an@tny.vn", "sai").await.status, 400);
    }
    assert_eq!(login("an@tny.vn", "mật khẩu mới").await.status, 429);
    // Kẻ dò mật khẩu không khóa được người dùng thật ở địa chỉ mạng khác.
    let req = json_body(request("POST", "/api/auth/login", ""), &json!({ "email": "an@tny.vn", "password": "mật khẩu mới" }));
    assert_eq!(open(&app, req, [10, 0, 0, 2]).await.status(), 200);
}

#[tokio::test]
async fn deactivated_user_is_locked_out() {
    let app = app();
    let boss = cookie_of(&submit(&app, "/api/auth/register", "", sign_up("An", None)).await);
    submit_cmd(&app, &boss, Cmd::AdminSetRegistration { open: true }).await;
    let c = cookie_of(&submit(&app, "/api/auth/register", "", sign_up("Bình", None)).await);
    let me = fetch(&app, "/api/me", &c).await.json()["user"]["id"].as_str().unwrap().to_owned();
    let t = submit_cmd(&app, &c, Cmd::CreateToken { name: "Máy".into(), scope: TokenScope::Write }).await.json();
    let t = format!("Bearer {}", t["token"].as_str().unwrap());
    assert_eq!(fetch(&app, "/api/home", &t).await.status, 200);

    let set = |active| Cmd::AdminSetUser { user_id: me.clone(), active, site_admin: false };
    assert_eq!(submit_cmd(&app, &boss, set(false)).await.status, 200);
    for auth in [&c, &t] {
        assert_eq!(fetch(&app, "/api/home", auth).await.status, 401);
    }
    let login = json!({ "email": "binh@tny.vn", "password": PASSWORD });
    assert_eq!(submit(&app, "/api/auth/login", "", login.clone()).await.status, 403);
    submit_cmd(&app, &boss, set(true)).await;
    let r = submit_cmd(&app, &boss, Cmd::AdminResetPassword { user_id: me.clone() }).await.json();
    assert_eq!(submit(&app, "/api/auth/login", "", login).await.status, 400);
    let temp = json!({ "email": "binh@tny.vn", "password": r["password"] });
    assert_eq!(submit(&app, "/api/auth/login", "", temp).await.status, 200);
    // Quản trị viên không tự khóa mình.
    let my_id = fetch(&app, "/api/me", &boss).await.json()["user"]["id"].as_str().unwrap().to_owned();
    assert_eq!(submit_cmd(&app, &boss, Cmd::AdminSetUser { user_id: my_id, active: false, site_admin: true }).await.status, 400);
}

#[tokio::test]
async fn cross_origin_writes_are_blocked() {
    let w = world();
    let c = session(&w, &w.owner);
    let star = json!({ "cmd": "star_board", "id": w.private, "starred": true });
    for (origin, status) in [("https://xau.vn", 403), ("null", 403), ("https://tny.local.xau.vn", 403), ("https://tny.local", 200)] {
        let r = send(&w, json_body(request("POST", "/api/cmd", &c).header(header::ORIGIN, origin), &star)).await;
        assert_eq!(r.status, status, "{origin}");
    }
    let r = send(&w, request("GET", "/api/home", &c).header(header::ORIGIN, "https://xau.vn").body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, 200);
    assert!(r.headers.get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    assert_eq!(r.headers["x-content-type-options"], "nosniff");
}

#[tokio::test]
async fn token_scopes() {
    let w = world();
    let mut boss = w.owner.clone();
    boss.site_admin = true;
    get(&w.db, &boss, |c| c.run("UPDATE users SET site_admin=1 WHERE id=?", [&boss.id]));
    let (read, write) = (token(&w, &boss, TokenScope::Read), token(&w, &boss, TokenScope::Write));
    let l = list(&w, &boss, &w.private, 0);
    let k = add_card(&w, &boss, &l, "Thẻ");
    let create = || Cmd::CreateCard { list_id: l.clone(), title: "Mới".into(), description: String::new() };

    assert_eq!(fetch(&w, &format!("/api/boards/{}", w.private), &read).await.status, 200);
    assert_eq!(submit_cmd(&w, &read, create()).await.status, 403);
    assert_eq!(submit(&w, &format!("/api/import/trello?workspace_id={}", w.ws), &read, json!({ "lists": [], "cards": [] })).await.status, 403);
    assert_eq!(submit(&w, "/api/ai/chat", &read, json!({ "message": "Xóa hết" })).await.status, 403);
    assert_eq!(send(&w, upload(&k, &read, "a.txt", b"x")).await.status, 403);

    assert_eq!(submit_cmd(&w, &write, create()).await.status, 200);
    let id = boss.id.clone();
    for cmd in [
        Cmd::CreateToken { name: "Con".into(), scope: TokenScope::Write },
        Cmd::RevokeToken { id: id.clone() },
        Cmd::UpdateProfile { name: "Khác".into(), color: "red".into() },
        Cmd::ChangePassword { current: String::new(), new: "12345678".into() },
        Cmd::CreateInvite { workspace_id: w.ws.clone(), role: WsRole::Member, board_id: None, board_role: None },
        Cmd::AcceptInvite { token: "x".into() },
        Cmd::AdminSetRegistration { open: true },
        Cmd::AdminResetPassword { user_id: id.clone() },
        Cmd::AdminSetUser { user_id: id, active: true, site_admin: true },
    ] {
        assert_eq!(submit_cmd(&w, &write, cmd.clone()).await.status, 403, "{cmd:?}");
    }
    assert_eq!(fetch(&w, "/api/admin/users", &write).await.status, 403);
    assert_eq!(fetch(&w, "/api/home", "Bearer tny_sai").await.status, 401);
}

async fn next_frame(body: &mut Body) -> String {
    let f = tokio::time::timeout(std::time::Duration::from_secs(5), body.frame()).await.unwrap().unwrap().unwrap();
    String::from_utf8(f.into_data().unwrap().to_vec()).unwrap()
}

#[tokio::test]
async fn live_events_only_reach_people_who_can_see_the_board() {
    let w = world();
    let c = session(&w, &w.guest);
    let res = open(&w, request("GET", "/api/events", &c).body(Body::empty()).unwrap(), [10, 0, 0, 1]).await;
    let mut body = res.into_body();
    // Nhịp đầu tới ngay khi nối, để trình duyệt biết luồng thật sự thông.
    assert_eq!(next_frame(&mut body).await.trim(), "event: beat\ndata: 1");
    let next = tokio::spawn(async move { next_frame(&mut body).await });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    add_card(&w, &w.owner, &list(&w, &w.owner, &w.private, 0), "Kín");
    add_card(&w, &w.owner, &list(&w, &w.owner, &w.public, 0), "Hở");
    assert_eq!(next.await.unwrap().trim(), format!("data: {}", json!({ "type": "board", "id": w.public })));
}

// ── 6. MCP ──────────────────────────────────────────────────────────

/// Giao thức mới (2026-07-28) không có bước initialize; mỗi yêu cầu tự mang thông tin phiên bản.
#[tokio::test]
async fn mcp_works_without_a_handshake() {
    let w = world();
    let auth = token(&w, &w.owner, TokenScope::Read);
    let r = request("POST", "/mcp", &auth)
        .header(header::ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", "tools/call")
        .header("mcp-name", "list_boards");
    let meta = json!({ "io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {},
        "io.modelcontextprotocol/clientInfo": { "name": "thử", "version": "1" } });
    let r = send(&w, json_body(r, &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_boards", "arguments": {}, "_meta": meta } }))).await;
    assert!(r.status == 200 && r.text().contains("Bảng private"), "{} {}", r.status, r.text());
}

async fn rpc(app: &App, auth: &str, version: &str, method: &str, params: Value) -> Reply {
    let r = request("POST", "/mcp", auth).header(header::ACCEPT, "application/json, text/event-stream").header("mcp-protocol-version", version);
    send(app, json_body(r, &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))).await
}

#[tokio::test]
async fn mcp_round_trip() {
    let w = world();
    let v = "2025-06-18";
    let (read, write) = (token(&w, &w.owner, TokenScope::Read), token(&w, &w.owner, TokenScope::Write));
    let hello = json!({ "protocolVersion": v, "capabilities": {}, "clientInfo": { "name": "thử", "version": "1" } });
    // Cookie đăng nhập không thay được token.
    for auth in ["", "Bearer sai", &session(&w, &w.owner)] {
        let r = rpc(&w, auth, v, "initialize", hello.clone()).await;
        assert_eq!((r.status, r.header(header::WWW_AUTHENTICATE)), (StatusCode::UNAUTHORIZED, "Bearer"));
    }
    let r = rpc(&w, &write, v, "initialize", hello).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!(r.json()["result"]["serverInfo"]["name"], "tny");
    assert_eq!(r.json()["result"]["protocolVersion"], v);
    let note = json_body(
        request("POST", "/mcp", &write).header(header::ACCEPT, "application/json, text/event-stream").header("mcp-protocol-version", v),
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    );
    assert_eq!(send(&w, note).await.status, 202);

    let names = async |auth: &str| {
        let r = rpc(&w, auth, v, "tools/list", json!({})).await.json();
        r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    let all = names(&write).await;
    assert_eq!(all.len(), tools::TOOLS.len());
    let safe = names(&read).await;
    assert!(safe.contains(&"get_board".into()) && !safe.contains(&"create_card".into()));
    assert!(safe.iter().all(|n| tools::TOOLS.iter().any(|t| t.name == n && !t.write)));

    let call = async |auth: &str, name: &str, args: Value| {
        let r = rpc(&w, auth, v, "tools/call", json!({ "name": name, "arguments": args })).await;
        assert_eq!(r.status, 200, "{}", r.text());
        let v = r.json()["result"].clone();
        (v["isError"] == true, v["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{v}")).to_owned())
    };
    let l = list(&w, &w.owner, &w.private, 0);
    let args = json!({ "list_id": l, "title": "Từ MCP", "due": "2030-01-02", "checklist": ["Một"] });
    let (err, out) = call(&write, "create_card", args.clone()).await;
    assert!(!err, "{out}");
    let id = serde_json::from_str::<Value>(&out).unwrap()["id"].as_str().unwrap().to_owned();
    let d = card(&w, &w.owner, &id);
    assert_eq!((d.card.title.as_str(), d.card.checks_total), ("Từ MCP", 1));
    assert!(d.activity.iter().all(|a| a.via == "mcp"));
    let (_, out) = call(&read, "get_board", json!({ "board_id": w.private })).await;
    assert!(out.contains("Từ MCP"));

    // Lỗi của công cụ là kết quả có isError, và lệnh nhiều bước hỏng giữa chừng thì không để lại gì.
    let count = || board(&w, &w.owner, &w.private).cards.len();
    let n = count();
    let mut bad = args.clone();
    bad["label_ids"] = json!(["không có"]);
    for (auth, name, args, want) in [
        (&read, "create_card", args, "chỉ có quyền đọc"),
        (&write, "create_card", bad, "Không tìm thấy nhãn"),
        (&write, "create_card", json!({ "title": "Thiếu list_id" }), "Tham số không hợp lệ"),
        (&write, "delete_everything", json!({}), "Không có công cụ"),
    ] {
        let (err, out) = call(auth, name, args).await;
        assert!(err && out.contains(want), "{out}");
    }
    assert_eq!(count(), n);
    let outsider = token(&w, &w.outsider, TokenScope::Write);
    let (err, _) = call(&outsider, "get_card", json!({ "card_id": id })).await;
    assert!(err);
}

#[test]
fn every_tool_runs_and_has_a_valid_schema() {
    let w = world();
    let o = &w.owner;
    for t in tools::TOOLS.iter() {
        assert_eq!(t.schema["type"], "object", "{}", t.name);
        assert!(t.schema["properties"].is_object(), "{}", t.name);
    }
    let use_tool = |name: &str, v: Value| w.db.with(o, |c| tools::call(c, name, v)).unwrap_or_else(|e| panic!("{name}: {e:?}"));
    let id = |v: Value| v["id"].as_str().unwrap().to_owned();
    let b = id(use_tool("create_board", json!({ "workspace_id": w.ws, "name": "Dự án", "lists": ["A", "B"] })));
    let l = id(use_tool("create_list", json!({ "board_id": b, "name": "C" })));
    use_tool("update_list", json!({ "list_id": l, "name": "C2", "archived": false }));
    let label = id(use_tool("create_label", json!({ "board_id": b, "name": "Gấp", "color": "red" })));
    let k = id(use_tool("create_card", json!({ "list_id": l, "title": "Thẻ", "due": "2020-01-01", "label_ids": [label], "member_ids": [o.id] })));
    use_tool("update_card", json!({ "card_id": k, "description": "Mô tả", "start": "2019-12-01T08:00" }));
    use_tool("add_checklist", json!({ "card_id": k, "name": "Việc", "items": ["Một"] }));
    let d = use_tool("get_card", json!({ "card_id": k }));
    assert_eq!((&d["labels"], &d["members"], &d["overdue"]), (&json!(["Gấp"]), &json!(["Chủ"]), &json!(true)));
    use_tool("update_checklist_item", json!({ "item_id": d["checklists"][0]["items"][0]["id"], "done": true }));
    use_tool("add_comment", json!({ "card_id": k, "text": "Xong" }));
    let f = new(&w, o, Cmd::CreateField { board_id: b.clone(), name: "Điểm".into(), kind: FieldKind::Number, options: vec![] });
    use_tool("set_custom_field", json!({ "card_id": k, "field_id": f, "value": "3" }));
    assert_eq!(use_tool("my_tasks", json!({}))[0]["title"], "Thẻ");
    assert_eq!(use_tool("search", json!({ "query": "the" }))["cards"][0]["id"], json!(k));
    let r = use_tool("board_report", json!({ "board_id": b }));
    assert_eq!((&r["total"], r["overdue"].as_array().unwrap().len(), &r["people"][0]["overdue"]), (&json!(1), 1, &json!(1)));
    use_tool("set_card_labels", json!({ "card_id": k, "remove": [label] }));
    use_tool("set_card_members", json!({ "card_id": k, "remove": [o.id] }));
    use_tool("move_card", json!({ "card_id": k, "list_id": list(&w, o, &b, 0), "index": 0 }));
    // Chuỗi rỗng là xóa hạn, không gửi là giữ nguyên.
    use_tool("update_card", json!({ "card_id": k, "due": "" }));
    let c = card(&w, o, &k).card;
    assert_eq!((c.due, c.start.as_deref(), c.members.len(), c.labels.len()), (None, Some("2019-12-01T08:00"), 0, 0));
    assert_eq!(use_tool("get_board", json!({ "board_id": b }))["lists"].as_array().unwrap().len(), 3);
    assert_eq!(use_tool("list_boards", json!({}))[0]["boards"].as_array().unwrap().len(), 4);
    assert!(!use_tool("board_activity", json!({ "board_id": b })).as_array().unwrap().is_empty());
}

// ── 7. Trợ lý AI (máy chủ Anthropic giả) ────────────────────────────

/// Câu trả lời đã soạn sẵn. Mã 0 là treo mãi không trả lời.
type Scripted = (u16, &'static str, String);

#[derive(Clone, Default)]
struct Fake {
    replies: Arc<Mutex<VecDeque<Scripted>>>,
    seen: Arc<Mutex<Vec<(HeaderMap, Value)>>>,
}

impl Fake {
    async fn start(replies: Vec<Scripted>) -> (Self, Ai) {
        let fake = Self { replies: Arc::new(Mutex::new(replies.into())), ..Default::default() };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ai = Ai::fake(Some(&format!("http://{}", listener.local_addr().unwrap())));
        let app = Router::new().route("/v1/messages", post(Self::answer)).with_state(fake.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (fake, ai)
    }
    async fn answer(State(f): State<Self>, h: HeaderMap, body: axum::Json<Value>) -> Response {
        f.seen.lock().unwrap().push((h, body.0));
        let next = f.replies.lock().unwrap().pop_front();
        match next {
            None => (StatusCode::IM_A_TEAPOT, "hết kịch bản").into_response(),
            Some((0, ..)) => std::future::pending().await,
            Some((s, mime, body)) => (StatusCode::from_u16(s).unwrap(), [(header::CONTENT_TYPE, mime)], body).into_response(),
        }
    }
    fn request(&self, i: usize) -> Value {
        self.seen.lock().unwrap()[i].1.clone()
    }
    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

fn message(content: Value, stop: Value) -> Value {
    json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-test", "content": content, "stop_reason": stop,
        "stop_sequence": null, "usage": { "input_tokens": 1, "output_tokens": 1 } })
}

fn events(list: &[Value]) -> String {
    list.iter().map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap())).collect()
}

fn stream_events(blocks: &[Value]) -> Vec<Value> {
    let mut out = vec![json!({ "type": "message_start", "message": message(json!([]), Value::Null) })];
    for (i, b) in blocks.iter().enumerate() {
        let (start, deltas) = match b["type"].as_str().unwrap() {
            "text" => (json!({ "type": "text", "text": "" }), vec![json!({ "type": "text_delta", "text": b["text"] })]),
            "thinking" => (
                json!({ "type": "thinking", "thinking": "", "signature": "" }),
                vec![json!({ "type": "thinking_delta", "thinking": b["thinking"] }), json!({ "type": "signature_delta", "signature": "ký" })],
            ),
            "tool_use" => (
                json!({ "type": "tool_use", "id": b["id"], "name": b["name"], "input": {} }),
                vec![json!({ "type": "input_json_delta", "partial_json": b["input"].to_string() })],
            ),
            _ => (b.clone(), vec![]),
        };
        out.push(json!({ "type": "content_block_start", "index": i, "content_block": start }));
        out.extend(deltas.into_iter().map(|d| json!({ "type": "content_block_delta", "index": i, "delta": d })));
        out.push(json!({ "type": "content_block_stop", "index": i }));
    }
    out
}

fn streamed(blocks: &[Value], stop: &str) -> Scripted {
    let mut e = stream_events(blocks);
    e.push(json!({ "type": "message_delta", "delta": { "stop_reason": stop, "stop_sequence": null }, "usage": { "output_tokens": 5 } }));
    e.push(json!({ "type": "message_stop" }));
    (200, "text/event-stream", events(&e))
}

fn text(t: &str) -> Value {
    json!({ "type": "text", "text": t })
}

fn tool_use(id: &str, name: &str, input: Value) -> Value {
    json!({ "type": "tool_use", "id": id, "name": name, "input": input })
}

fn api_error(status: u16, kind: &str) -> Scripted {
    (status, "application/json", json!({ "type": "error", "error": { "type": kind, "message": "không được" } }).to_string())
}

async fn ask(app: &App, auth: &str, chat: Option<&str>, board: Option<&str>, message: &str) -> (String, Vec<ChatEvent>) {
    let r = submit(app, "/api/ai/chat", auth, json!({ "chat_id": chat, "board_id": board, "message": message })).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let list: Vec<ChatEvent> = r.text().lines().filter_map(|l| l.strip_prefix("data: ")).map(|l| serde_json::from_str(l).unwrap()).collect();
    let ChatEvent::Start { chat_id } = &list[0] else { panic!("{list:?}") };
    assert_eq!(list.last(), Some(&ChatEvent::Done));
    (chat_id.clone(), list)
}

async fn world_with_ai(replies: Vec<Scripted>) -> (World, Fake) {
    let (fake, ai) = Fake::start(replies).await;
    let mut w = world();
    w.app.0.ai = Arc::new(ai);
    (w, fake)
}

fn error_of(list: &[ChatEvent]) -> &str {
    list.iter().find_map(|e| if let ChatEvent::Error { message } = e { Some(message.as_str()) } else { None }).unwrap_or_else(|| panic!("{list:?}"))
}

#[tokio::test]
async fn ai_chat_uses_tools_with_the_users_permission() {
    let (w, fake) = world_with_ai(vec![]).await;
    let me = &w.member;
    ok(&w, me, Cmd::JoinBoard { id: w.shared.clone() });
    let l = list(&w, me, &w.shared, 0);
    fake.replies.lock().unwrap().extend([
        streamed(
            &[
                json!({ "type": "thinking", "thinking": "Nghĩ" }),
                text("Để tôi làm."),
                tool_use("t1", "create_card", json!({ "list_id": l, "title": "Viết báo cáo" })),
                tool_use("t2", "get_board", json!({ "board_id": w.private })),
            ],
            "tool_use",
        ),
        streamed(&[text("Đã tạo thẻ.")], "end_turn"),
        streamed(&[text("Không có gì.")], "end_turn"),
    ]);
    let c = session(&w, me);
    let (chat, list) = ask(&w, &c, None, Some(&w.shared), "Tạo thẻ viết báo cáo").await;
    assert_eq!(
        list[1..list.len() - 1],
        [
            ChatEvent::Text { delta: "Để tôi làm.".into() },
            ChatEvent::ToolStart { id: "t1".into(), label: "Tạo thẻ: Viết báo cáo".into() },
            ChatEvent::ToolEnd { id: "t1".into(), ok: true },
            ChatEvent::ToolStart { id: "t2".into(), label: "Đọc bảng".into() },
            ChatEvent::ToolEnd { id: "t2".into(), ok: false },
            ChatEvent::Text { delta: "Đã tạo thẻ.".into() },
        ]
    );
    // Công cụ chạy thật, dưới tên người dùng, và không vượt quyền của họ.
    assert_eq!(titles(&w, me, &w.shared, &l), ["Viết báo cáo"]);
    let act = &get(&w.db, me, |c| query::board_activity(c, &w.shared, None))[0];
    assert_eq!((act.via.as_str(), act.user.as_ref().map(|u| &u.id)), ("ai", Some(&me.id)));

    let first = fake.request(0);
    assert_eq!(first["fallbacks"], "default");
    assert_eq!(first["tools"].as_array().unwrap().len(), tools::TOOLS.len());
    assert!(fake.seen.lock().unwrap()[0].0["anthropic-beta"].to_str().unwrap().contains("server-side-fallback-2026-07-01"));
    let prompt = first["messages"][0]["content"].to_string();
    assert!(prompt.contains(&w.shared) && prompt.contains("Tạo thẻ viết báo cáo"), "{prompt}");

    let second = fake.request(1);
    let m = second["messages"].as_array().unwrap();
    assert_eq!(m.len(), 3);
    assert_eq!(m[1]["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect::<Vec<_>>(), ["thinking", "text", "tool_use", "tool_use"]);
    let [good, bad] = m[2]["content"].as_array().unwrap().as_slice() else { panic!("{}", m[2]) };
    let card_id = &board(&w, me, &w.shared).cards[0].id;
    assert_eq!((&good["type"], &good["tool_use_id"]), (&json!("tool_result"), &json!("t1")));
    assert!(good["content"].to_string().contains(card_id) && good["is_error"] != true);
    assert_eq!((&bad["tool_use_id"], &bad["is_error"]), (&json!("t2"), &json!(true)));
    assert!(bad["content"].to_string().contains("Không tìm thấy bảng") && !bad.to_string().contains("Bảng private"));

    // Lịch sử được lưu, gửi lại đầy đủ ở lượt sau, và chỉ chủ nhân xem được.
    let items: Vec<ChatItem> = serde_json::from_value(fetch(&w, &format!("/api/ai/chats/{chat}"), &c).await.json()).unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[0], ChatItem::User { text: "Tạo thẻ viết báo cáo".into() });
    assert_eq!(items[4], ChatItem::Assistant { text: "Đã tạo thẻ.".into() });
    let (again, _) = ask(&w, &c, Some(&chat), None, "Cảm ơn").await;
    assert_eq!(again, chat);
    let third = fake.request(2);
    assert_eq!(third["messages"].as_array().unwrap().len(), 5);
    assert_eq!(third["messages"].as_array().unwrap()[..3], m[..]);
    let other = session(&w, &w.owner);
    assert_eq!(fetch(&w, &format!("/api/ai/chats/{chat}"), &other).await.status, 404);
    assert_eq!(submit(&w, "/api/ai/chat", &other, json!({ "chat_id": chat, "message": "Xem trộm" })).await.status, 404);
    ok(&w, &w.owner, Cmd::DeleteChat { id: chat.clone() });
    assert_eq!(fetch(&w, "/api/ai/chats", &c).await.json()[0]["id"], json!(chat));
}

#[tokio::test]
async fn ai_chat_reports_api_errors_and_refusals() {
    let mut broken = stream_events(&[text("Đang trả lời")]);
    broken.push(json!({ "type": "error", "error": { "type": "overloaded_error", "message": "quá tải" } }));
    let (w, fake) = world_with_ai(vec![
        api_error(429, "rate_limit_error"),
        api_error(401, "authentication_error"),
        (200, "text/event-stream", events(&broken)),
        streamed(&[], "refusal"),
        streamed(&[text("Dài")], "max_tokens"),
        streamed(&[text("Ổn rồi.")], "end_turn"),
    ])
    .await;
    let c = session(&w, &w.member);
    let (chat, list) = ask(&w, &c, None, None, "Một").await;
    assert!(error_of(&list).contains("thử lại sau một phút"), "{list:?}");
    for (q, want) in [("Hai", "khóa API"), ("Ba", "Dịch vụ AI báo lỗi"), ("Bốn", "không thể hỗ trợ"), ("Năm", "quá dài")] {
        let (_, list) = ask(&w, &c, Some(&chat), None, q).await;
        assert!(error_of(&list).contains(want), "{list:?}");
    }
    // Các câu hỏi thất bại không nằm lại trong lịch sử gửi cho mô hình, nhưng người dùng vẫn thấy.
    let (_, list) = ask(&w, &c, Some(&chat), None, "Sáu").await;
    assert!(!list.iter().any(|e| matches!(e, ChatEvent::Error { .. })));
    let last = fake.request(5);
    assert_eq!(last["messages"].as_array().unwrap().len(), 1);
    let items: Vec<ChatItem> = serde_json::from_value(fetch(&w, &format!("/api/ai/chats/{chat}"), &c).await.json()).unwrap();
    assert_eq!(items.iter().filter(|i| matches!(i, ChatItem::User { .. })).count(), 6);
    assert!(items.contains(&ChatItem::Assistant { text: "Đang trả lời".into() }));

    // Chưa cấu hình khóa API.
    let plain = world();
    let r = submit(&plain, "/api/ai/chat", &session(&plain, &plain.member), json!({ "message": "Chào" })).await;
    assert_eq!(r.status, 400);
    assert!(r.text().contains("chưa được bật"));
}

#[tokio::test]
async fn ai_chat_drops_the_refusing_models_blocks() {
    let (w, fake) = world_with_ai(vec![]).await;
    let l = list(&w, &w.owner, &w.private, 0);
    fake.replies.lock().unwrap().extend([
        streamed(
            &[
                json!({ "type": "thinking", "thinking": "Cũ" }),
                tool_use("old", "create_card", json!({ "list_id": l, "title": "Của mô hình cũ" })),
                json!({ "type": "fallback", "from": { "model": "a" }, "to": { "model": "b" }, "trigger": { "type": "refusal" } }),
                text("Tiếp tục."),
                tool_use("new", "create_card", json!({ "list_id": l, "title": "Của mô hình mới" })),
            ],
            "tool_use",
        ),
        streamed(&[text("Xong.")], "end_turn"),
    ]);
    ask(&w, &session(&w, &w.owner), None, None, "Tạo thẻ").await;
    assert_eq!(titles(&w, &w.owner, &w.private, &l), ["Của mô hình mới"]);
    let m = fake.request(1)["messages"].clone();
    assert_eq!(m[1]["content"].as_array().unwrap().iter().map(|b| b["type"].as_str().unwrap()).collect::<Vec<_>>(), ["fallback", "text", "tool_use"]);
    assert_eq!(m[2]["content"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn ai_chat_can_be_stopped_while_thinking() {
    let (w, fake) = world_with_ai(vec![(0, "", String::new()), streamed(&[text("Chào.")], "end_turn")]).await;
    let c = session(&w, &w.member);
    let first = open(&w, json_body(request("POST", "/api/ai/chat", &c), &json!({ "message": "Lâu" })), [10, 0, 0, 1]).await;
    assert_eq!(first.status(), 200);
    while fake.count() == 0 {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    // Mỗi người một lượt; bấm Dừng (trình duyệt ngắt kết nối) thì hỏi tiếp được ngay.
    assert_eq!(submit(&w, "/api/ai/chat", &c, json!({ "message": "Chen ngang" })).await.status, 429);
    drop(first);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (_, list) = ask(&w, &c, None, None, "Chào").await;
    assert!(list.contains(&ChatEvent::Text { delta: "Chào.".into() }));
}

#[tokio::test]
async fn ai_card_help_and_board_plan() {
    let answer = |v: Value| (200, "application/json", message(json!([text(&v.to_string())]), json!("end_turn")).to_string());
    let plan = json!({ "name": "Ra mắt", "description": "Kế hoạch", "lists": [
        { "name": "Cần làm", "cards": [{ "title": "Thiết kế", "description": "", "due_in_days": 2, "checklist": ["Phác thảo"] }] },
        { "name": "Xong", "cards": [] },
    ] });
    let (w, fake) = world_with_ai(vec![
        answer(json!({ "text": "Mô tả mới" })),
        answer(json!({ "name": "Các bước", "items": ["Gọi khách"] })),
        answer(plan),
        (200, "application/json", message(json!([]), json!("refusal")).to_string()),
    ])
    .await;
    let k = add_card(&w, &w.owner, &list(&w, &w.owner, &w.private, 0), "Bí mật");
    let (o, m) = (session(&w, &w.owner), session(&w, &w.member));
    let ask = |auth: &str, action: &str| {
        let (app, auth, v) = (w.app.0.clone(), auth.to_owned(), json!({ "card_id": k, "action": action }));
        async move { submit(&app, "/api/ai/card", &auth, v).await }
    };
    // Không xem được thẻ thì dữ liệu không được gửi cho AI.
    assert_eq!(ask(&m, "describe").await.status, 404);
    assert_eq!(fake.count(), 0);
    let r = ask(&o, "describe").await;
    assert_eq!(r.json(), json!({ "type": "text", "text": "Mô tả mới" }), "{}", r.text());
    assert!(fake.request(0)["output_config"]["format"]["schema"].is_object(), "{}", fake.request(0));
    assert_eq!(ask(&o, "checklist").await.json(), json!({ "type": "checklist", "name": "Các bước", "items": ["Gọi khách"] }));

    let r = submit(&w, "/api/ai/board", &m, json!({ "workspace_id": w.ws, "prompt": "Ra mắt sản phẩm" })).await;
    assert_eq!(r.status, 200, "{}", r.text());
    let b = board(&w, &w.member, r.json()["id"].as_str().unwrap());
    assert_eq!((b.name.as_str(), b.lists.len(), b.cards.len(), b.cards[0].checks_total), ("Ra mắt", 2, 1, 1));
    assert!(b.cards[0].due.is_some());
    assert_eq!(ask(&o, "summary").await.status, 400);
    let guest = session(&w, &w.guest);
    assert_eq!(submit(&w, "/api/ai/board", &guest, json!({ "workspace_id": w.ws, "prompt": "X" })).await.status, 403);
    assert_eq!(fake.count(), 4);
}

// ── 8. Tệp, nhập và xuất dữ liệu ────────────────────────────────────

fn upload(card: &str, auth: &str, name: &str, bytes: &[u8]) -> Request<Body> {
    let mut b = format!("--ranh\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: image/png\r\n\r\n").into_bytes();
    b.extend_from_slice(bytes);
    b.extend_from_slice(b"\r\n--ranh--\r\n");
    request("POST", &format!("/api/cards/{card}/attachments"), auth).header(header::CONTENT_TYPE, "multipart/form-data; boundary=ranh").body(Body::from(b)).unwrap()
}

#[tokio::test]
async fn upload_and_download() {
    let w = world();
    let (o, m) = (session(&w, &w.owner), session(&w, &w.member));
    let k = add_card(&w, &w.owner, &list(&w, &w.owner, &w.private, 0), "Thẻ");
    let files = || std::fs::read_dir(&w.db.files).unwrap().count();
    let put = async |name: &str, bytes: &[u8]| {
        let r = send(&w, upload(&k, &o, name, bytes)).await;
        assert_eq!(r.status, 200, "{}", r.text());
        r.json()["id"].as_str().unwrap().to_owned()
    };
    let html = put("báo cáo.html", b"<script>alert(1)</script>").await;
    let r = fetch(&w, &format!("/api/files/{html}"), &o).await;
    assert_eq!((r.status, r.body.as_slice()), (StatusCode::OK, &b"<script>alert(1)</script>"[..]));
    // Dù khai là image/png, tệp HTML vẫn chỉ tải về chứ không mở trên tên miền này.
    assert_eq!(r.header(header::CONTENT_TYPE), "application/octet-stream");
    assert_eq!(r.header(header::CONTENT_DISPOSITION), "attachment; filename*=UTF-8''b%C3%A1o%20c%C3%A1o.html");
    let png = put("..\\..\\ảnh.png", b"\x89PNG").await;
    let r = fetch(&w, &format!("/api/files/{png}"), &o).await;
    assert_eq!(r.header(header::CONTENT_TYPE), "image/png");
    assert!(r.header(header::CONTENT_DISPOSITION).starts_with("inline"));
    let d = card(&w, &w.owner, &k);
    assert!(d.attachments.iter().any(|a| a.name == "ảnh.png" && a.is_image() && a.size == 4));
    let svg = put("x.svg", b"<svg/>").await;
    assert!(fetch(&w, &format!("/api/files/{svg}"), &o).await.header(header::CONTENT_DISPOSITION).starts_with("attachment"));

    // Người không xem được bảng: tệp thật và tệp không tồn tại phải giống hệt nhau.
    let (real, fake) = (fetch(&w, &format!("/api/files/{png}"), &m).await, fetch(&w, "/api/files/khong-co", &m).await);
    assert_eq!((real.status, &real.body), (StatusCode::NOT_FOUND, &fake.body));
    assert_eq!(fetch(&w, &format!("/api/files/{png}"), "").await.status, 401);
    assert_eq!(send(&w, upload(&k, &m, "a.txt", b"x")).await.status, 404);
    assert_eq!(fetch(&w, &format!("/api/cards/{k}"), &m).await.status, 404);

    // Tệp quá lớn bị từ chối và không để lại rác trên đĩa.
    assert_eq!(files(), 3);
    let r = send(&w, upload(&k, &o, "to.bin", &vec![0; crate::files::MAX_FILE + 1])).await;
    assert_eq!(r.status, 400, "{}", r.text());
    assert_eq!(files(), 3);

    // Ảnh bìa phải là tệp của chính thẻ đó; xóa tệp thì bỏ bìa, xóa thẻ thì dọn hết tệp.
    let cover = |v: &str| patch(&k, CardPatch { cover: Some(Some(v.into())), ..Default::default() });
    refused(&w, &w.owner, cover("att:khac"));
    ok(&w, &w.owner, cover(&format!("att:{png}")));
    ok(&w, &w.owner, Cmd::DeleteAttachment { id: png });
    assert_eq!((card(&w, &w.owner, &k).card.cover, files()), (None, 2));
    refused(&w, &w.owner, Cmd::AddLink { card_id: k.clone(), url: "javascript:alert(1)".into(), name: String::new() });
    ok(&w, &w.owner, patch(&k, CardPatch { archived: Some(true), ..Default::default() }));
    ok(&w, &w.owner, Cmd::DeleteCard { id: k });
    assert_eq!(files(), 0);
}

#[tokio::test]
async fn import_from_trello() {
    let w = world();
    let c = session(&w, &w.member);
    let data = json!({
        "name": "Marketing", "desc": "Quý 1",
        "labels": [{ "id": "lb1", "name": "Gấp", "color": "red_dark" }, { "id": "lb2", "name": "", "color": "sky" }, { "id": "lb3", "name": "Không màu", "color": null }],
        "lists": [{ "id": "L2", "name": "Xong", "pos": 200, "closed": false }, { "id": "L1", "name": "Làm", "pos": 100.5, "closed": false }, { "id": "L3", "name": "Cũ", "pos": 300, "closed": true }],
        "cards": [
            { "id": "c2", "name": "Sau", "idList": "L1", "pos": 20, "desc": "", "closed": false, "idLabels": [], "due": null, "dueComplete": false },
            { "id": "c1", "name": "Trước", "idList": "L1", "pos": 10, "desc": "**Đậm**", "closed": false, "idLabels": ["lb1", "lb2", "mất"], "due": "2030-01-02T20:00:00.000Z", "dueComplete": true,
              "attachments": [{ "name": "Tài liệu", "url": "https://trello.com/x" }, { "name": "Độc", "url": "javascript:alert(1)" }] },
            { "id": "c3", "name": "Mồ côi", "idList": "không có", "pos": 1 },
        ],
        "checklists": [{ "id": "k1", "idCard": "c1", "name": "Việc", "pos": 1, "checkItems": [{ "name": "Hai", "state": "incomplete", "pos": 2 }, { "name": "Một", "state": "complete", "pos": 1 }] }],
        "actions": [
            { "type": "commentCard", "date": "2024-05-01T00:00:00.000Z", "data": { "card": { "id": "c1" }, "text": "Chào" }, "memberCreator": { "fullName": "Lan" } },
            { "type": "updateCard", "data": {} },
        ],
    });
    let path = format!("/api/import/trello?workspace_id={}", w.ws);
    let r = submit(&w, &path, &c, data.clone()).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert_eq!((&r.json()["lists"], &r.json()["cards"]), (&json!(3), &json!(2)));
    let b = board(&w, &w.member, r.json()["id"].as_str().unwrap());
    assert_eq!((b.name.as_str(), b.description.as_str(), b.role), ("Marketing", "Quý 1", BoardRole::Admin));
    assert_eq!(b.open_lists().iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Làm", "Xong"]);
    assert_eq!(b.labels.iter().map(|l| (l.name.as_str(), l.color.as_str())).collect::<Vec<_>>(), [("Gấp", "red"), ("", "teal"), ("Không màu", "gray")]);
    let cards = b.cards_in(&b.open_lists()[0].id);
    assert_eq!(cards.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["Trước", "Sau"]);
    let d = card(&w, &w.member, &cards[0].id);
    // Giờ UTC của Trello đổi sang giờ Việt Nam nên qua ngày hôm sau.
    assert_eq!((d.card.due.as_deref(), d.card.done, d.card.labels.len()), (Some("2030-01-03T03:00"), true, 2));
    assert_eq!(d.checklists[0].items.iter().map(|i| (i.text.as_str(), i.done)).collect::<Vec<_>>(), [("Một", true), ("Hai", false)]);
    assert_eq!(d.attachments.iter().map(|a| a.url.as_str()).collect::<Vec<_>>(), ["https://trello.com/x"]);
    assert!(d.comments[0].text.contains("Lan") && d.comments[0].text.contains("Chào"));

    assert_eq!(submit(&w, &path, &c, json!({ "lists": 1 })).await.status, 400);
    assert_eq!(submit(&w, &path, &session(&w, &w.guest), data.clone()).await.status, 403);
    assert_eq!(submit(&w, &path, &session(&w, &w.outsider), data).await.status, 404);
}

#[tokio::test]
async fn export_escapes_formulas() {
    let w = world();
    let (o, l) = (session(&w, &w.owner), list(&w, &w.owner, &w.private, 0));
    for t in ["=HYPERLINK(\"http://x\")", "+1", "-1", "@SUM(A1)", "Bình \"thường\", 1=1"] {
        add_card(&w, &w.owner, &l, t);
    }
    let path = format!("/api/boards/{}/export", w.private);
    let r = fetch(&w, &format!("{path}.csv"), &o).await;
    let csv = r.text();
    assert!(r.header(header::CONTENT_TYPE).starts_with("text/csv") && csv.starts_with('\u{feff}'));
    for cell in ["\"'=HYPERLINK(\"\"http://x\"\")\"", "\"'+1\"", "\"'-1\"", "\"'@SUM(A1)\"", "\"Bình \"\"thường\"\", 1=1\""] {
        assert!(csv.contains(&format!(",{cell},")), "{cell}\n{csv}");
    }
    assert_eq!(csv.lines().count(), 6);
    let v = fetch(&w, &format!("{path}.json"), &o).await.json();
    assert_eq!((&v["format"], v["cards"].as_array().unwrap().len()), (&json!("tny-board"), 5));
    let m = session(&w, &w.member);
    for ext in ["csv", "json"] {
        assert_eq!(fetch(&w, &format!("{path}.{ext}"), &m).await.status, 404);
    }
}

// ── 9. Tìm kiếm ─────────────────────────────────────────────────────

#[test]
fn search_ignores_diacritics_and_hides_foreign_cards() {
    let w = world();
    let o = &w.owner;
    let found = |a: &Actor, q: &str| -> Vec<String> { get(&w.db, a, |c| query::search(c, q)).cards.into_iter().map(|h| h.card.title).collect() };
    let mut ids = vec![];
    for (b, t) in [(&w.private, "Kế hoạch Đà Nẵng mật"), (&w.shared, "Kế hoạch Đà Nẵng chung"), (&w.public, "Giảm 50% giá")] {
        ids.push(add_card(&w, o, &list(&w, o, b, 0), t));
    }
    ok(&w, o, Cmd::AddComment { card_id: ids[1].clone(), text: "Đặt vé máy bay".into() });
    for q in ["ke hoach da nang", "KẾ HOẠCH đà nẵng", "  Đà nang "] {
        assert_eq!(found(o, q).len(), 2, "{q}");
        assert_eq!(found(&w.member, q), ["Kế hoạch Đà Nẵng chung"], "{q}");
        assert!(found(&w.guest, q).is_empty() && found(&w.outsider, q).is_empty(), "{q}");
    }
    assert_eq!(found(o, "ve may bay"), ["Kế hoạch Đà Nẵng chung"]);
    // Ký tự đại diện của LIKE phải được hiểu theo nghĩa đen.
    assert_eq!(found(o, "50%"), ["Giảm 50% giá"]);
    assert!(found(o, "%_%").is_empty() && found(o, " ").is_empty() && found(o, &"x".repeat(60_000)).is_empty());
    assert_eq!(found(&w.guest, "giam"), ["Giảm 50% giá"]);
    assert!(get(&w.db, &w.member, |c| query::search(c, "bang private")).boards.is_empty());

    // "Việc của tôi" cũng không lộ thẻ của bảng đã mất quyền xem.
    ok(&w, o, add_member(&w.private, &w.guest, BoardRole::Member));
    ok(&w, o, Cmd::SetCardMember { id: ids[0].clone(), user_id: w.guest.id.clone(), on: true });
    assert_eq!(get(&w.db, &w.guest, query::mine).len(), 1);
    ok(&w, o, patch(&ids[0], CardPatch { archived: Some(true), ..Default::default() }));
    assert!(get(&w.db, &w.guest, query::mine).is_empty() && found(o, "mật").is_empty());
    assert!(get(&w.db, o, |c| Ok(perm::access_of(c, &w.private, &w.outsider.id)?.is_none())));
}

#[test]
fn copy_board_keeps_fields_limits_and_rules() {
    let w = world();
    let (o, b) = (&w.owner, w.shared.clone());
    let src = get(&w.app.db, o, |c| query::board(c, &b));
    let (l1, l2, label) = (src.lists[0].id.clone(), src.lists[1].id.clone(), src.labels[0].clone());
    ok(&w.app, o, Cmd::SetListLimit { id: l2.clone(), limit: Some(3) });
    let field = new(&w.app, o, Cmd::CreateField { board_id: b.clone(), name: "Điểm".into(), kind: FieldKind::Number, options: vec![] });
    let card = new(&w.app, o, Cmd::CreateCard { list_id: l1.clone(), title: "Việc".into(), description: String::new() });
    ok(&w.app, o, Cmd::SetField { card_id: card, field_id: field, value: "5".into() });
    ok(
        &w.app,
        o,
        Cmd::SaveRule {
            board_id: b.clone(),
            id: None,
            name: "Gắn nhãn".into(),
            enabled: true,
            trigger: Trigger::CardMoved { list_id: l2 },
            actions: vec![Action::AddLabel { label_id: label.id.clone() }],
        },
    );
    let copy = new(&w.app, o, Cmd::CopyBoard { id: b, workspace_id: w.ws.clone(), name: "Bản sao".into(), with_cards: true });
    let dst = get(&w.app.db, o, |c| query::board(c, &copy));
    assert_eq!(dst.lists[1].wip_limit, Some(3));
    assert_eq!(dst.cards[0].fields, vec![FieldValue { field_id: dst.fields[0].id.clone(), value: "5".into() }]);
    // Quy tắc của bảng mới phải trỏ tới danh sách và nhãn của chính nó, và chạy được.
    assert_eq!(dst.rules[0].trigger, Trigger::CardMoved { list_id: dst.lists[1].id.clone() });
    ok(&w.app, o, Cmd::MoveCard { id: dst.cards[0].id.clone(), list_id: dst.lists[1].id.clone(), index: None });
    let dst = get(&w.app.db, o, |c| query::board(c, &copy));
    let new_label = dst.labels.iter().find(|l| l.name == label.name && l.color == label.color).unwrap();
    assert_ne!(new_label.id, label.id);
    assert_eq!(dst.cards[0].labels, vec![new_label.id.clone()]);
}

#[test]
fn rule_with_deleted_label_can_be_switched_off_but_not_changed() {
    let w = world();
    let (o, b) = (&w.owner, w.shared.clone());
    let label_id = get(&w.app.db, o, |c| query::board(c, &b)).labels[0].id.clone();
    let save = |id: Option<String>, enabled: bool, trigger: Trigger| Cmd::SaveRule {
        board_id: b.clone(),
        id,
        name: "Gắn nhãn".into(),
        enabled,
        trigger,
        actions: vec![Action::AddLabel { label_id: label_id.clone() }],
    };
    let rule = new(&w.app, o, save(None, true, Trigger::CardCompleted));
    ok(&w.app, o, Cmd::DeleteLabel { id: label_id.clone() });
    ok(&w.app, o, save(Some(rule.clone()), false, Trigger::CardCompleted));
    assert!(!get(&w.app.db, o, |c| query::board(c, &b)).rules[0].enabled);
    assert!(run(&w.app, o, save(Some(rule), true, Trigger::Overdue)).is_err());
}

#[test]
fn report_period_field_fills_itself_and_accepts_only_months() {
    let w = world();
    let (o, b) = (&w.owner, w.shared.clone());
    let list_id = get(&w.app.db, o, |c| query::board(c, &b)).lists[0].id.clone();
    let field = |name: &str, options: Vec<String>| Cmd::CreateField { board_id: b.clone(), name: name.into(), kind: FieldKind::Month, options };
    // Thẻ có từ trước được xếp kỳ theo hạn chót, không có hạn thì theo ngày tạo.
    let [dated, plain] = ["Có hạn", "Không hạn"].map(|t| new(&w.app, o, Cmd::CreateCard { list_id: list_id.clone(), title: t.into(), description: String::new() }));
    ok(&w.app, o, Cmd::UpdateCard { id: dated.clone(), patch: CardPatch { due: Some(Some("2025-03-10".into())), ..Default::default() } });
    let auto = new(&w.app, o, field("Kỳ báo cáo", vec![FIELD_AUTO.into()]));
    let period = |k: &str| get(&w.app.db, o, |c| query::card_detail(c, k)).card.fields[0].value.clone();
    assert_eq!((period(&dated), period(&plain)), ("2025-03".into(), local_now().format("%Y-%m").to_string()));
    let manual = new(&w.app, o, field("Kỳ khác", vec![]));
    let card = new(&w.app, o, Cmd::CreateCard { list_id, title: "Việc".into(), description: String::new() });
    let value = |id: &str| get(&w.app.db, o, |c| query::card_detail(c, &card)).card.fields.iter().find(|f| f.field_id == id).map(|f| f.value.clone());
    assert_eq!(value(&auto), Some(local_now().format("%Y-%m").to_string()));
    assert_eq!(value(&manual), None);
    let set = |v: &str| Cmd::SetField { card_id: card.clone(), field_id: manual.clone(), value: v.into() };
    ok(&w.app, o, set("2026-12"));
    assert_eq!(value(&manual).as_deref(), Some("2026-12"));
    assert!(run(&w.app, o, set("2026-13")).is_err());
    let edit = || Cmd::UpdateField { id: auto.clone(), name: "Kỳ".into(), options: vec![] };
    ok(&w.app, &w.admin, Cmd::JoinBoard { id: b.clone() });
    ok(&w.app, o, edit());
    hidden(&w.app, &w.outsider, edit());
    forbidden(&w.app, &w.member, edit());
}

// ── 10. Cấu hình mô hình AI và giao thức OpenAI ─────────────────────

/// Máy chủ Chat Completions giả, dùng chung kịch bản với [`Fake`].
async fn openai(replies: Vec<Scripted>) -> (Fake, String) {
    let fake = Fake { replies: Arc::new(Mutex::new(replies.into())), ..Default::default() };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let app = Router::new().route("/v1/chat/completions", post(Fake::answer)).with_state(fake.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (fake, url)
}

fn chunks(deltas: &[Value], finish: &str) -> Scripted {
    let mut s: String = deltas.iter().map(|d| format!("data: {}\n\n", json!({ "choices": [{ "index": 0, "delta": d, "finish_reason": null }] }))).collect();
    s += &format!("data: {}\n\ndata: [DONE]\n\n", json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": finish }] }));
    (200, "text/event-stream", s)
}

fn site_admin(w: &World) -> String {
    get(&w.db, &w.owner, |c| c.run("UPDATE users SET site_admin=1 WHERE id=?", [&w.owner.id]));
    session(w, &w.owner)
}

async fn admin_call(app: &App, method: &str, path: &str, auth: &str, body: Value) -> Reply {
    send(app, request(method, path, auth).header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())).unwrap()).await
}

#[tokio::test]
async fn custom_llm_is_saved_and_drives_the_assistant() {
    let w = world();
    let c = site_admin(&w);
    let l = list(&w, &w.owner, &w.shared, 0);
    let args = json!({ "list_id": l, "title": "Từ mô hình riêng" }).to_string();
    let (a, b) = args.split_at(20);
    let (fake, url) = openai(vec![
        chunks(
            &[
                json!({ "role": "assistant", "content": "<think>nghĩ</th" }),
                json!({ "content": "ink>Để tôi làm." }),
                json!({ "tool_calls": [{ "index": 0, "id": "c1", "function": { "name": "create_card", "arguments": a } }] }),
                json!({ "tool_calls": [{ "index": 0, "function": { "arguments": b } }] }),
            ],
            "tool_calls",
        ),
        chunks(&[json!({ "content": "Đã tạo." })], "stop"),
    ])
    .await;
    let cfg = json!({ "protocol": "openai", "base_url": url, "model": "qwen", "api_key": "khoa-bi-mat-789" });
    let r = admin_call(&w, "PUT", "/api/admin/llm", &c, cfg).await;
    assert_eq!(r.status, 200, "{}", r.text());
    assert!(!r.text().contains("khoa-bi-mat"));
    let (chat, events) = ask(&w, &c, None, Some(&w.shared), "Tạo thẻ").await;
    let said: String = events.iter().filter_map(|e| if let ChatEvent::Text { delta } = e { Some(delta.as_str()) } else { None }).collect();
    assert_eq!(said, "Để tôi làm.Đã tạo.");
    assert_eq!(titles(&w, &w.owner, &w.shared, &l), ["Từ mô hình riêng"]);
    assert_eq!(fake.seen.lock().unwrap()[0].0["authorization"], "Bearer khoa-bi-mat-789");
    // Lượt sau gửi lại đúng lời gọi công cụ và kết quả theo chuẩn OpenAI.
    let m = fake.request(1)["messages"].as_array().unwrap().clone();
    assert_eq!(m.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["system", "user", "assistant", "tool"]);
    assert_eq!((&m[2]["tool_calls"][0]["id"], &m[3]["tool_call_id"]), (&json!("c1"), &json!("c1")));

    // Đổi mô hình giữa cuộc trò chuyện: chỉ mang theo phần chữ, không mang lời gọi công cụ cũ.
    let (other, url) = openai(vec![chunks(&[json!({ "content": "Chào." })], "stop")]).await;
    admin_call(&w, "PUT", "/api/admin/llm", &c, json!({ "protocol": "openai", "base_url": url, "model": "khac", "api_key": "" })).await;
    ask(&w, &c, Some(&chat), None, "Tiếp").await;
    let m = other.request(0)["messages"].as_array().unwrap().clone();
    assert_eq!(m.iter().map(|m| m["role"].as_str().unwrap()).collect::<Vec<_>>(), ["system", "user", "assistant", "user"]);
    assert!(other.seen.lock().unwrap()[0].0.get("authorization").is_none());

    // Khởi động lại thì đọc lại cấu hình đã lưu.
    let model = get(&w.db, &w.owner, |c| Ok(crate::llm::Llm::load(c, &w.tenant).map(|l| l.model().to_owned())));
    assert_eq!(model.as_deref(), Some("khac"));
}

#[tokio::test]
async fn llm_settings_are_for_site_admins_and_never_leak_the_key() {
    let w = world();
    let cfg = json!({ "protocol": "openai", "base_url": "http://127.0.0.1:9/v1", "model": "m", "api_key": "khoa-bi-mat-789" });
    let member = session(&w, &w.member);
    for (method, path) in [("GET", "/api/admin/llm"), ("PUT", "/api/admin/llm"), ("DELETE", "/api/admin/llm"), ("POST", "/api/admin/llm/test")] {
        assert_eq!(admin_call(&w, method, path, &member, cfg.clone()).await.status, 403, "{method} {path}");
    }
    let c = site_admin(&w);
    assert_eq!(admin_call(&w, "PUT", "/api/admin/llm", &c, cfg).await.status, 200);
    let r = admin_call(&w, "GET", "/api/admin/llm", &c, json!({})).await;
    assert!(r.text().contains("-789") && !r.text().contains("khoa-bi-mat"), "{}", r.text());
    // Trỏ sang máy chủ khác mà không nhập lại khóa thì bị từ chối, kể cả khi chỉ bấm thử.
    let moved = json!({ "protocol": "openai", "base_url": "http://ke-xau.vn/v1", "model": "m", "api_key": null });
    assert_eq!(admin_call(&w, "PUT", "/api/admin/llm", &c, moved.clone()).await.status, 400);
    assert_eq!(admin_call(&w, "POST", "/api/admin/llm/test", &c, moved).await.status, 400);
}

#[tokio::test]
async fn llm_test_reports_tool_support_and_errors() {
    let w = world();
    let c = site_admin(&w);
    let (_, url) = openai(vec![
        chunks(&[json!({ "tool_calls": [{ "index": 0, "id": "x", "function": { "name": "list_boards", "arguments": "" } }] })], "tool_calls"),
        chunks(&[json!({ "content": "Tôi không biết." })], "stop"),
        (401, "application/json", "{}".into()),
        (200, "text/html", "<html>".into()),
    ])
    .await;
    let cfg = json!({ "protocol": "openai", "base_url": url, "model": "m", "api_key": "k" });
    let mut out = vec![];
    for _ in 0..4 {
        let r = admin_call(&w, "POST", "/api/admin/llm/test", &c, cfg.clone()).await;
        out.push(serde_json::from_str::<LlmTest>(&r.text()).unwrap());
    }
    assert_eq!(out.iter().map(|t| t.ok).collect::<Vec<_>>(), [true, false, false, false], "{out:?}");
    assert!(out[1].message.contains("không gọi công cụ") && out[2].message.contains("khóa API") && out[3].message.contains("chuẩn OpenAI"), "{out:?}");
}

#[tokio::test]
async fn structured_answers_fall_back_when_the_server_rejects_response_format() {
    let w = world();
    let c = site_admin(&w);
    let answer = "Đây:\n```json\n{\"name\":\"Các bước\",\"items\":[\"Đo\",\"Vẽ\"]}\n```";
    let (fake, url) = openai(vec![(400, "application/json", "{}".into()), chunks(&[json!({ "content": answer })], "stop")]).await;
    admin_call(&w, "PUT", "/api/admin/llm", &c, json!({ "protocol": "openai", "base_url": url, "model": "m", "api_key": "" })).await;
    let l = list(&w, &w.owner, &w.shared, 0);
    let k = new(&w, &w.owner, Cmd::CreateCard { list_id: l, title: "Thẻ".into(), description: String::new() });
    let r = submit(&w, "/api/ai/card", &c, json!({ "card_id": k, "action": "checklist" })).await;
    assert_eq!(serde_json::from_str::<CardAiResult>(&r.text()).unwrap(), CardAiResult::Checklist { name: "Các bước".into(), items: vec!["Đo".into(), "Vẽ".into()] });
    assert!(fake.request(0).get("response_format").is_some() && fake.request(1).get("response_format").is_none());
}

/// Luồng đứt giữa lúc gửi tham số: không được chạy công cụ với tham số cụt.
#[tokio::test]
async fn cut_off_openai_stream_runs_no_tool() {
    let w = world();
    let c = site_admin(&w);
    let l = list(&w, &w.owner, &w.shared, 0);
    let half = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": "c", "function": { "name": "create_card", "arguments": json!({ "list_id": l, "title": "Cụt" }).to_string() } }] } }] });
    let (_, url) = openai(vec![(200, "text/event-stream", format!("data: {half}\n\n"))]).await;
    admin_call(&w, "PUT", "/api/admin/llm", &c, json!({ "protocol": "openai", "base_url": url, "model": "m", "api_key": "" })).await;
    let (_, events) = ask(&w, &c, None, Some(&w.shared), "Tạo thẻ").await;
    assert!(error_of(&events).contains("Mất kết nối"));
    assert!(titles(&w, &w.owner, &w.shared, &l).is_empty());
}

#[tokio::test]
async fn excel_and_pdf_exports_follow_board_access() {
    let w = world();
    let (o, x) = (session(&w, &w.owner), session(&w, &w.outsider));
    let l = list(&w, &w.owner, &w.private, 0);
    new(&w, &w.owner, Cmd::CreateCard { list_id: l, title: "Việc mật".into(), description: String::new() });
    for (format, magic) in [("xlsx", &b"PK"[..]), ("pdf", b"%PDF-")] {
        let path = format!("/api/boards/{}/export/{format}", w.private);
        let r = fetch(&w, &path, &o).await;
        assert_eq!(r.status, 200, "{}", r.text());
        assert!(r.body.starts_with(magic) && r.header(header::CONTENT_DISPOSITION).starts_with("attachment"));
        assert_eq!(fetch(&w, &path, &x).await.status, 404);
        assert_eq!(fetch(&w, &path, "").await.status, 401);
        assert_eq!(submit(&w, &format!("/api/export/{format}"), "", json!({})).await.status, 401);
    }
    assert_eq!(fetch(&w, &format!("/api/boards/{}/export/exe", w.private), &o).await.status, 404);
}

// ── 11. Thương hiệu và nền bảng ─────────────────────────────────────

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nanh";

async fn send_bytes(app: &App, method: &str, path: &str, auth: &str, body: &[u8]) -> Reply {
    send(app, request(method, path, auth).body(Body::from(body.to_vec())).unwrap()).await
}

fn files_in(app: &App, prefix: &str) -> usize {
    std::fs::read_dir(&app.db.files).unwrap().filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().starts_with(prefix)).count()
}

#[tokio::test]
async fn branding_is_public_to_read_and_admin_only_to_change() {
    let w = world();
    let member = session(&w, &w.member);
    let admin = site_admin(&w);
    let new = json!({ "name": "Công ty ABC", "accent": "#AA0033", "topbar": "accent", "images": [["logo", "gia-mao"]] });
    assert_eq!(admin_call(&w, "PUT", "/api/admin/brand", &member, new.clone()).await.status, 403);
    assert_eq!(send_bytes(&w, "POST", "/api/admin/brand/image/logo", &member, PNG).await.status, 403);
    assert_eq!(admin_call(&w, "PUT", "/api/admin/brand", &admin, new).await.status, 200);
    let bad = json!({ "name": "A", "accent": "red;}</style>" });
    assert_eq!(admin_call(&w, "PUT", "/api/admin/brand", &admin, bad).await.status, 400);
    assert_eq!(fetch(&w, "/api/brand/image/logo", "").await.status, 404);

    assert_eq!(send_bytes(&w, "POST", "/api/admin/brand/image/logo", &admin, PNG).await.status, 200);
    assert_eq!(send_bytes(&w, "POST", "/api/admin/brand/image/logo", &admin, PNG).await.status, 200);
    assert_eq!(files_in(&w, "brand-logo-"), 1, "ảnh cũ phải được dọn");
    for (kind, body) in [("logo", &b"<html><script>"[..]), ("login", b"<svg xmlns=''>"), ("khac", PNG)] {
        assert!(!send_bytes(&w, "POST", &format!("/api/admin/brand/image/{kind}"), &admin, body).await.status.is_success(), "{kind}");
    }
    let site = fetch(&w, "/api/site", "").await.json();
    assert_eq!((&site["brand"]["name"], &site["brand"]["accent"], &site["is_root"]), (&json!("Công ty ABC"), &json!("#aa0033"), &json!(true)));
    let r = fetch(&w, "/api/brand/image/logo", "").await;
    assert_eq!((r.status.as_u16(), r.header(header::CONTENT_TYPE)), (200, "image/png"));
    assert!(r.header(header::CONTENT_SECURITY_POLICY).contains("sandbox"));
    assert_eq!(send_bytes(&w, "DELETE", "/api/admin/brand/image/logo", &admin, b"").await.status, 200);
    assert_eq!(files_in(&w, "brand-logo-"), 0);
}

#[tokio::test]
async fn board_image_follows_board_access_and_is_cleaned_up() {
    let w = world();
    let (o, x, m) = (session(&w, &w.owner), session(&w, &w.outsider), session(&w, &w.member));
    let path = format!("/api/boards/{}/background", w.private);
    for who in [&x, &m] {
        assert_eq!(send_bytes(&w, "POST", &path, who, PNG).await.status, 404);
    }
    assert_eq!(send_bytes(&w, "POST", &path, &o, PNG).await.status, 200);
    assert_eq!((fetch(&w, &path, &o).await.status.as_u16(), fetch(&w, &path, &x).await.status.as_u16(), fetch(&w, &path, "").await.status.as_u16()), (200, 404, 401));
    let bg = get(&w.db, &w.owner, |c| query::board(c, &w.private)).background;
    assert!(bg.starts_with("img:"));
    // Không ai tự đặt được địa chỉ ảnh qua lệnh sửa bảng.
    let set = |v: &str| Cmd::UpdateBoard { id: w.private.clone(), patch: BoardPatch { background: Some(v.into()), ..Default::default() } };
    assert!(run(&w, &w.owner, set("img:../../tny.db")).is_err());
    let copy = new(&w, &w.owner, Cmd::CopyBoard { id: w.private.clone(), workspace_id: w.ws.clone(), name: "Sao".into(), with_cards: false });
    assert_eq!(get(&w.db, &w.owner, |c| query::board(c, &copy)).background, "teal");
    ok(&w, &w.owner, set("#336699"));
    assert_eq!(files_in(&w, "bg-"), 0);
    assert_eq!(fetch(&w, &path, &o).await.status, 404);
}

#[tokio::test]
async fn brand_image_of_another_version_is_not_served() {
    let w = world();
    let admin = site_admin(&w);
    assert_eq!(send_bytes(&w, "POST", "/api/admin/brand/image/logo", &admin, PNG).await.status, 200);
    assert_eq!(fetch(&w, "/api/brand/image/logo?v=cua-to-chuc-khac", "").await.status, 404);
    assert!(fetch(&w, "/api/brand/image/logo", "").await.header(header::CACHE_CONTROL).starts_with("private"));
}

#[tokio::test]
async fn library_wallpapers_can_be_chosen_by_name_only() {
    let w = world();
    let admin = site_admin(&w);
    let set = |v: &str| Cmd::UpdateBoard { id: w.shared.clone(), patch: BoardPatch { background: Some(v.into()), ..Default::default() } };
    ok(&w, &w.owner, set("pic:ha-long"));
    assert!(run(&w, &w.owner, set("pic:../x")).is_err());
    let copy = new(&w, &w.owner, Cmd::CopyBoard { id: w.shared.clone(), workspace_id: w.ws.clone(), name: "Sao".into(), with_cards: false });
    assert_eq!(get(&w.db, &w.owner, |c| query::board(c, &copy)).background, "pic:ha-long");
    assert_eq!(admin_call(&w, "PUT", "/api/admin/brand/image/login", &admin, json!("sai-gon")).await.status, 200);
    assert_eq!(admin_call(&w, "PUT", "/api/admin/brand/image/logo", &admin, json!("sai-gon")).await.status, 400);
    assert_eq!(admin_call(&w, "PUT", "/api/admin/brand/image/login", &admin, json!("khong-co")).await.status, 400);
    let b = get(&w.db, &w.owner, crate::brand::load);
    assert_eq!(b.image(BrandImage::Login).as_deref(), Some("/bg/sai-gon.webp"));
    assert!(brand_css(&b).contains("--login-img:url(/bg/sai-gon.webp)"));
}
