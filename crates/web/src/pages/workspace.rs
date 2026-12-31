use super::settings::CopyBox;
use crate::{
    Route,
    components::button::{Button, ButtonVariant},
    state::{Loaded, use_loaded, use_store},
    time,
    ui::{Avatar, Confirm, LoadError, Submit},
};
use crate::grid::{Column, Grid, GridBar, HeadCell, Kind, NoRows, Val};
use dioxus::prelude::*;
use tny_shared::*;

fn role_options(max: WsRole) -> Vec<WsRole> {
    WsRole::ALL.iter().rev().copied().filter(|r| *r <= max).collect()
}

#[component]
pub fn WorkspacePage(id: String) -> Element {
    let ws = use_loaded::<WorkspaceDetail>(format!("/workspaces/{id}"));
    let data = ws.data.read().clone();
    match data {
        None => match (ws.error)() {
            Some(m) => rsx! { LoadError { message: m, onretry: move |_| ws.reload() } },
            None => rsx! { div { class: "page page-narrow", aria_busy: true, div { class: "skel", style: "height: 300px" } } },
        },
        Some(w) => rsx! { Detail { key: "{w.id}", w, ws } },
    }
}

#[component]
fn Detail(w: WorkspaceDetail, ws: Loaded<WorkspaceDetail>) -> Element {
    let store = use_store();
    let nav = use_navigator();
    let me = store.my_id();
    let admin = w.role >= WsRole::Admin;
    let id = use_signal(|| w.id.clone());
    let mut name = use_signal(|| w.name.clone());
    let mut desc = use_signal(|| w.description.clone());
    let mut email = use_signal(String::new);
    let mut role = use_signal(|| WsRole::Member);
    let mut link = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut removing = use_signal(|| None::<Member<WsRole>>);
    let mut confirm = use_signal(|| false);
    let mut deleting = use_signal(|| false);
    let act = move |cmd: Cmd| async move {
        let r = store.exec(cmd).await;
        ws.reload();
        store.load_home().await;
        r
    };
    let owner = w.role == WsRole::Owner;
    let grid = use_signal(Grid::default);
    let cols = [
        Column::new("name", "Người dùng", Kind::Text),
        Column::new("role", "Vai trò", Kind::Choice(WsRole::ALL.iter().rev().map(|r| r.label().to_owned()).collect())),
    ];
    let people = grid.read().apply(&cols, w.members.clone(), |m, c| match c {
        "name" => Val::text(format!("{} {}", m.user.name, m.user.email)),
        _ => Val::text(m.role.label()),
    });
    rsx! {
        crate::ui::PageTitle { text: "{w.name}" }
        div { class: "page page-narrow",
            header { class: "page-head", h1 { "{w.name}" } span { class: "tag", "Bạn là {w.role.label()}" } }
            if !w.description.is_empty() { p { class: "muted", "{w.description}" } }
            if w.role == WsRole::Guest {
                p { class: "notice", "Bạn là khách nên chỉ thấy các bảng được thêm vào, không thấy danh sách thành viên của cả không gian." }
            } else {
                section { class: "section",
                    header { h2 { "Thành viên" } span { class: "muted num", "{w.members.len()}" } }
                    GridBar { grid, cols: cols.to_vec(), shown: people.len(), total: w.members.len() }
                    if people.is_empty() { NoRows { grid } }
                    div { class: "table-wrap", table { class: "table",
                        thead { tr { for c in cols.iter().cloned() { HeadCell { key: "{c.id}", grid, col: c } } th { span { class: "sr", "Thao tác" } } } }
                        tbody { for m in people { tr { key: "{m.user.id}",
                            td { div { class: "row", Avatar { user: m.user.clone(), size: "md" } div { class: "stack-0", strong { "{m.user.name}" } span { class: "muted", "{m.user.email}" } } } }
                            td {
                                if admin && m.role <= w.role {
                                    select { class: "select", aria_label: "Vai trò của {m.user.name}", onchange: { let u = m.user.id.clone(); move |e: FormEvent| { let (u, r) = (u.clone(), WsRole::parse(&e.value())); async move { if let Some(role) = r { act(Cmd::SetWorkspaceRole { id: id(), user_id: u, role }).await; } } } },
                                        for r in role_options(w.role) { option { key: "{r.as_str()}", value: r.as_str(), selected: r == m.role, "{r.label()}" } }
                                    }
                                } else { "{m.role.label()}" }
                            }
                            td {
                                if m.user.id == me { Button { variant: ButtonVariant::Outline, onclick: { let m = m.clone(); move |_| { removing.set(Some(m.clone())); confirm.set(true); } }, "Rời đi" } }
                                else if admin && m.role <= w.role { Button { variant: ButtonVariant::Outline, onclick: { let m = m.clone(); move |_| { removing.set(Some(m.clone())); confirm.set(true); } }, "Gỡ" } }
                            }
                        } } }
                    } }
                    details { class: "roles", summary { "Mỗi vai trò làm được gì?" }
                        dl {
                            dt { "Chủ sở hữu" } dd { "Toàn quyền, kể cả xóa không gian và chọn chủ sở hữu khác." }
                            dt { "Quản trị" } dd { "Mời, gỡ người, đổi vai trò; quản trị mọi bảng trong không gian." }
                            dt { "Thành viên" } dd { "Tạo bảng, xem và tham gia các bảng không để riêng tư." }
                            dt { "Khách" } dd { "Chỉ vào các bảng được thêm trực tiếp, không tạo được bảng." }
                        }
                    }
                }
            }
            if admin {
                section { class: "section", header { h2 { "Mời người mới" } }
                    div { class: "panel stack",
                        form { class: "row wrap token-form",
                            onsubmit: move |e| async move {
                                e.prevent_default();
                                busy.set(true);
                                if act(Cmd::AddWorkspaceMember { id: id(), email: email(), role: role() }).await.is_some() { email.set(String::new()); store.success("Đã thêm thành viên"); }
                                busy.set(false);
                            },
                            div { class: "field grow", label { r#for: "i-email", "Email người đã có tài khoản" } input { id: "i-email", class: "input", r#type: "email", required: true, value: "{email}", oninput: move |e| email.set(e.value()) } }
                            div { class: "field", label { r#for: "i-role", "Vai trò" }
                                select { id: "i-role", class: "select", onchange: move |e| if let Some(r) = WsRole::parse(&e.value()) { role.set(r) }, for r in role_options(w.role) { option { key: "{r.as_str()}", value: r.as_str(), selected: r == role(), "{r.label()}" } } } }
                            Submit { busy: busy(), "Thêm" }
                        }
                        div { class: "stack-sm",
                            p { class: "muted", "Người chưa có tài khoản: gửi họ một liên kết mời với vai trò đã chọn ở trên. Liên kết dùng được trong 7 ngày." }
                            div { Button { variant: ButtonVariant::Outline,
                                onclick: move |_| async move { if let Some(v) = act(Cmd::CreateInvite { workspace_id: id(), role: role(), board_id: None, board_role: None }).await { link.set(v["token"].as_str().map(|t| format!("{}/invite/{t}", store.link_base()))); } },
                                "Tạo liên kết mời ({role().label()})" } }
                            if let Some(l) = link() { CopyBox { text: l, label: "Liên kết mời" } }
                        }
                        if !w.invites.is_empty() {
                            ul { class: "invites", for i in w.invites.clone() { li { key: "{i.id}",
                                span { class: "grow", if let Some(b) = &i.board_name { "Bảng {b}" } else { {WsRole::parse(&i.role).map_or("Khách", WsRole::label)} } span { class: "muted", " · tạo {time::ago(i.created_at)} · đã dùng {i.uses} lần" } }
                                Button { variant: ButtonVariant::Outline, onclick: { let iid = i.id.clone(); move |_| { let iid = iid.clone(); async move { act(Cmd::RevokeInvite { id: iid }).await; } } }, "Thu hồi" }
                            } } }
                        }
                    }
                }
                section { class: "section", header { h2 { "Thông tin" } }
                    form { class: "panel stack",
                        onsubmit: move |e| async move { e.prevent_default(); if act(Cmd::UpdateWorkspace { id: id(), name: name(), description: desc() }).await.is_some() { store.success("Đã lưu"); } },
                        div { class: "field", label { r#for: "w-n", "Tên" } input { id: "w-n", class: "input", required: true, maxlength: 120, value: "{name}", oninput: move |e| name.set(e.value()) } }
                        div { class: "field", label { r#for: "w-d", "Mô tả" } textarea { id: "w-d", class: "input", rows: 3, value: "{desc}", oninput: move |e| desc.set(e.value()) } }
                        div { class: "row", Submit { busy: false, "Lưu thông tin" } span { class: "grow" }
                            if owner { Button { r#type: "button", variant: ButtonVariant::Outline, onclick: move |_| deleting.set(true), "Xóa không gian" } } }
                    }
                }
            }
        }
        if let Some(m) = removing() {
            Confirm { open: confirm,
                title: if m.user.id == me { "Rời khỏi {w.name}?" } else { "Gỡ {m.user.name}?" },
                body: if m.user.id == me { "Bạn sẽ mất quyền vào mọi bảng ở đây và bị gỡ khỏi các thẻ được giao." } else { "Người này sẽ mất quyền vào mọi bảng ở đây và bị gỡ khỏi các thẻ được giao. Bình luận cũ vẫn còn." },
                action: if m.user.id == me { "Rời đi" } else { "Gỡ khỏi không gian" },
                onconfirm: { let (m, me) = (m.clone(), me.clone()); move |_| { let (u, mine) = (m.user.id.clone(), m.user.id == me); spawn(async move { if act(Cmd::RemoveWorkspaceMember { id: id(), user_id: u }).await.is_some() && mine { nav.push(Route::HomePage {}); } }); } },
            }
        }
        Confirm { open: deleting, title: "Xóa {w.name}?", body: "Chỉ xóa được khi không còn bảng nào. Không khôi phục lại được.", action: "Xóa không gian",
            onconfirm: move |_| { spawn(async move { if store.exec(Cmd::DeleteWorkspace { id: id() }).await.is_some() { store.load_home().await; nav.push(Route::HomePage {}); } }); } }
    }
}
