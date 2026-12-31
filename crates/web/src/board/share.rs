//! Chia sẻ bảng: thành viên, thêm người và liên kết mời. Nằm trong bảng nổi, nên việc xác nhận
//! làm ngay tại dòng thay vì mở hộp thoại (hộp thoại sẽ bị bảng nổi che mất).

use super::{
    menu::{Pick, submit},
    use_board,
};
use crate::{
    Route, api,
    components::button::{Button, ButtonVariant},
    state::use_loaded,
    ui::{Avatar, IconButton, Submit, copy_text},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

/// Số người gợi ý tối đa hiện cùng lúc.
const SUGGEST: usize = 5;

fn role_options() -> Vec<(String, String)> {
    BoardRole::ALL.iter().rev().map(|r| (r.as_str().to_owned(), r.label().to_owned())).collect()
}

#[component]
pub fn Share() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let manage = b.is_admin() && !b.closed;
    rsx! {
        div { class: "share",
            if manage {
                AddPeople {}
                hr { class: "menu-sep" }
            }
            section { class: "stack-sm",
                h4 { "{b.members.len()} thành viên" }
                if b.members.is_empty() {
                    p { class: "muted", "Chưa có ai được thêm trực tiếp vào bảng." }
                }
                ul { class: "rows people",
                    for m in b.members.iter().cloned() {
                        li { key: "{m.user.id}", Person { member: m, manage } }
                    }
                }
            }
            if manage {
                hr { class: "menu-sep" }
                InviteLink {}
            }
            hr { class: "menu-sep" }
            dl { class: "share-roles",
                dt { "Quản trị" }
                dd { "Đổi cài đặt bảng, thành viên, trường và quy tắc tự động." }
                dt { "Thành viên" }
                dd { "Thêm, sửa, chuyển thẻ và danh sách." }
                dt { "Người xem" }
                dd { if b.observers_can_comment { "Chỉ xem và bình luận." } else { "Chỉ xem." } }
            }
            p { class: "option-hint", "Quản trị không gian làm việc luôn có quyền quản trị mọi bảng trong đó." }
            if b.joined {
                Leave {}
            }
        }
    }
}

#[component]
fn Person(member: Member<BoardRole>, manage: bool) -> Element {
    let ctx = use_board();
    let mut asking = use_signal(|| false);
    let u = member.user.clone();
    let me = ctx.store.my_id() == u.id;
    let id = use_signal(|| u.id.clone());
    rsx! {
        div { class: "row-line",
            Avatar { user: u.clone(), size: "md" }
            div { class: "grow",
                p { class: "row-name truncate", "{u.name}" if me { " (bạn)" } }
                if !u.email.is_empty() {
                    p { class: "option-hint truncate", title: "{u.email}", "{u.email}" }
                }
            }
            // Không cho tự đổi vai trò của mình, để tránh lỡ tay mất quyền quản trị.
            if manage && !me {
                Pick { id: "role-{u.id}", label: "Vai trò của {u.name}", hide_label: true, value: member.role.as_str(), options: role_options(),
                    onpick: move |v: String| {
                        if let Some(role) = BoardRole::parse(&v) {
                            ctx.optimistic(|b| if let Some(m) = b.members.iter_mut().find(|m| m.user.id == id()) { m.role = role });
                            ctx.run(Cmd::SetBoardRole { id: ctx.get().id.clone(), user_id: id(), role });
                        }
                    },
                }
                IconButton { label: "Gỡ {u.name} khỏi bảng", onclick: move |_| asking.set(true), lucide::X { size: "16px" } }
            } else {
                span { class: "muted", "{member.role.label()}" }
            }
        }
        if asking() {
            div { class: "ask", role: "alert",
                p { class: "grow", "Gỡ {u.name}? Người này cũng thôi được giao mọi thẻ trong bảng." }
                button { r#type: "button", class: "btn-line danger",
                    onclick: move |_| {
                        ctx.optimistic(|b| b.members.retain(|m| m.user.id != id()));
                        ctx.run(Cmd::RemoveBoardMember { id: ctx.get().id.clone(), user_id: id() });
                    },
                    "Gỡ khỏi bảng"
                }
                button { r#type: "button", class: "btn-ghost", onclick: move |_| asking.set(false), "Giữ lại" }
            }
        }
    }
}

#[component]
fn AddPeople() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let mut q = use_signal(String::new);
    let mut role = use_signal(|| BoardRole::Member);
    // Email đang được thêm.
    let mut busy = use_signal(|| None::<String>);
    let mut error = use_signal(|| None::<String>);
    let add = use_callback(move |email: String| {
        if busy.peek().is_some() {
            return;
        }
        if ctx.get().members.iter().any(|m| m.user.email.eq_ignore_ascii_case(&email)) {
            error.set(Some("Người này đã ở trong bảng. Đổi vai trò ở danh sách bên dưới.".into()));
            return;
        }
        busy.set(Some(email.clone()));
        error.set(None);
        spawn(async move {
            match submit(ctx, Cmd::AddBoardMember { id: ctx.get().id.clone(), email, role: role() }).await {
                Ok(_) => q.set(String::new()),
                Err(e) => error.set(Some(e)),
            }
            busy.set(None);
        });
    });
    // Khách không xem được danh sách nhân sự của không gian, chỉ thêm được bằng email.
    let insider = ctx.store.home.read().iter().flat_map(|h| &h.workspaces).any(|w| w.id == b.workspace_id && w.role.is_some_and(|r| r >= WsRole::Member));
    let typed = q.read().trim().to_owned();
    let is_email = typed.split_once('@').is_some_and(|(a, z)| !a.is_empty() && z.contains('.')) && !typed.contains(' ');
    rsx! {
        form { class: "stack-sm",
            onsubmit: move |e| {
                e.prevent_default();
                if is_email {
                    add.call(typed.clone());
                }
            },
            div { class: "add-who",
                div { class: "field grow",
                    label { r#for: "share-who", if insider { "Tên hoặc email" } else { "Email" } }
                    input { id: "share-who", class: "input", autocomplete: "off", placeholder: if insider { "Tìm đồng nghiệp hoặc nhập email" } else { "ten@congty.vn" }, value: "{q}",
                        oninput: move |e| { q.set(e.value()); error.set(None); },
                    }
                }
                Pick { id: "share-role", label: "Vai trò", value: role().as_str(), options: role_options(), onpick: move |v: String| if let Some(r) = BoardRole::parse(&v) { role.set(r) } }
            }
            if insider {
                Colleagues { q: q(), busy: busy(), onadd: add }
            } else {
                p { class: "option-hint", "Bạn là khách của không gian này nên không xem được danh sách đồng nghiệp. Hãy nhập đúng email của họ." }
            }
            if is_email {
                div { Submit { busy: busy().is_some(), "Thêm bằng email này" } }
            }
            if let Some(e) = error() {
                p { class: "form-error", role: "alert", "{e}" }
            }
        }
    }
}

/// Người trong không gian làm việc chưa có trong bảng.
#[component]
fn Colleagues(q: String, busy: Option<String>, onadd: Callback<String>) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let ws = use_loaded::<WorkspaceDetail>(format!("/workspaces/{}", b.workspace_id));
    if let Some(e) = ws.error.read().as_ref() {
        return rsx! {
            p { class: "option-hint", role: "alert",
                "Không tải được danh sách đồng nghiệp. {e} "
                button { r#type: "button", class: "link", onclick: move |_| ws.reload(), "Tải lại" }
            }
        };
    }
    let data = ws.data.read();
    let Some(w) = data.as_ref() else {
        return rsx! {
            div { class: "skel", style: "height: 40px", aria_busy: true, aria_label: "Đang tải đồng nghiệp" }
        };
    };
    let needle = fold(q.trim());
    let found: Vec<User> = w
        .members
        .iter()
        .map(|m| &m.user)
        .filter(|u| !b.members.iter().any(|m| m.user.id == u.id))
        .filter(|u| fold(&u.name).contains(&needle) || u.email.to_lowercase().contains(&needle))
        .cloned()
        .collect();
    let more = found.len().saturating_sub(SUGGEST);
    rsx! {
        if found.is_empty() {
            p { class: "option-hint",
                if needle.is_empty() { "Mọi người trong không gian này đã ở trong bảng. Nhập email để thêm người khác." } else { "Không có đồng nghiệp nào khớp. Nhập đủ email để thêm người ngoài không gian." }
            }
        }
        ul { class: "rows",
            for u in found.into_iter().take(SUGGEST) {
                li { key: "{u.id}",
                    div { class: "row-line",
                        Avatar { user: u.clone() }
                        div { class: "grow truncate", title: "{u.email}", "{u.name} " span { class: "muted", "{u.email}" } }
                        button { r#type: "button", class: "btn-line", disabled: busy.is_some(), aria_busy: busy.as_ref() == Some(&u.email), aria_label: "Thêm {u.name} vào bảng", onclick: { let e = u.email.clone(); move |_| onadd.call(e.clone()) }, "Thêm" }
                    }
                }
            }
        }
        if more > 0 {
            p { class: "option-hint", "Còn {more} người nữa. Gõ tên để tìm." }
        }
    }
}

#[component]
fn InviteLink() -> Element {
    let ctx = use_board();
    let mut role = use_signal(|| BoardRole::Member);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    // Liên kết vừa tạo và vai trò của nó.
    let mut made = use_signal(|| None::<(String, BoardRole)>);
    let mut copied = use_signal(|| false);
    let create = move |_| {
        if busy() {
            return;
        }
        busy.set(true);
        error.set(None);
        spawn(async move {
            let b = ctx.get();
            let role = role();
            let r = api::cmd(&Cmd::CreateInvite { workspace_id: b.workspace_id.clone(), role: WsRole::Guest, board_id: Some(b.id.clone()), board_role: Some(role) }).await;
            busy.set(false);
            match r {
                Ok(v) => {
                    let origin = ctx.store.link_base();
                    copied.set(false);
                    made.set(v["token"].as_str().map(|t| (format!("{origin}/invite/{t}"), role)));
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    rsx! {
        section { class: "stack-sm",
            h4 { "Liên kết mời" }
            if let Some((link, role)) = made() {
                div { class: "row",
                    input { id: "share-link", class: "input grow", readonly: true, aria_label: "Liên kết mời", value: "{link}", onfocus: move |_| { document::eval("document.activeElement?.select?.()"); } }
                    button { r#type: "button", class: "btn-line", onclick: move |_| { copy_text(&link); copied.set(true); },
                        if copied() {
                            lucide::Check { size: "16px" }
                            "Đã chép"
                        } else {
                            lucide::Copy { size: "16px" }
                            "Chép"
                        }
                    }
                }
                p { class: "option-hint", "Chép ngay vì liên kết chỉ hiện một lần. Trong 7 ngày, ai có liên kết đều vào được bảng với vai trò {role.label()}." }
                div { button { r#type: "button", class: "link", onclick: move |_| made.set(None), "Tạo liên kết khác" } }
            } else {
                p { class: "option-hint", "Dành cho người chưa có tài khoản. Gửi liên kết cho họ để đăng ký và vào thẳng bảng này." }
                div { class: "invite-new",
                    Pick { id: "invite-role", label: "Vai trò khi vào bảng", hide_label: true, value: role().as_str(), options: role_options(), onpick: move |v: String| if let Some(r) = BoardRole::parse(&v) { role.set(r) } }
                    Button { r#type: "button", variant: ButtonVariant::Outline, disabled: busy(), aria_busy: busy(), onclick: create, lucide::Link2 { size: "16px" } "Tạo liên kết mời" }
                }
            }
            if let Some(e) = error() {
                p { class: "form-error", role: "alert", "{e}" }
            }
        }
    }
}

#[component]
fn Leave() -> Element {
    let ctx = use_board();
    let store = ctx.store;
    let nav = use_navigator();
    let b = ctx.get();
    let mut asking = use_signal(|| false);
    rsx! {
        if asking() {
            div { class: "ask", role: "alert",
                p { class: "grow",
                    "Rời bảng? Bạn sẽ thôi được giao mọi thẻ ở đây. "
                    if b.visibility == Visibility::Private { "Đây là bảng riêng tư nên muốn vào lại phải được mời." }
                }
                button { r#type: "button", class: "btn-line danger",
                    onclick: move |_| {
                        let id = ctx.get().id.clone();
                        dioxus::core::spawn_forever(async move {
                            if store.exec(Cmd::RemoveBoardMember { id, user_id: store.my_id() }).await.is_some() {
                                nav.push(Route::HomePage {});
                                store.success("Đã rời bảng");
                                store.load_home().await;
                            }
                        });
                    },
                    "Rời bảng"
                }
                button { r#type: "button", class: "btn-ghost", onclick: move |_| asking.set(false), "Ở lại" }
            }
        } else {
            div { button { r#type: "button", class: "btn-ghost danger", onclick: move |_| asking.set(true), lucide::LogOut { size: "16px" } "Rời bảng" } }
        }
    }
}
