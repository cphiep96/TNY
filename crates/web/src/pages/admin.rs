use super::{brand::BrandSettings, tenants::TenantSettings, llm::LlmSettings, settings::CopyBox, sso::SsoSettings};
use crate::{
    components::button::{Button, ButtonVariant},
    components::switch::Switch,
    state::{use_loaded, use_store},
    time,
    Route,
    ui::{Avatar, Confirm, LoadError, Tabs},
};
use crate::grid::{Column, Grid, GridBar, HeadCell, Kind, NoRows, Val};
use dioxus::prelude::*;
use tny_shared::*;

#[component]
pub fn Admin(tab: String) -> Element {
    let store = use_store();
    let users = use_loaded::<Vec<AdminUser>>("/admin/users".into());
    let mut temp = use_signal(|| None::<(String, String)>);
    let mut target = use_signal(|| None::<AdminUser>);
    let mut confirm = use_signal(|| false);
    let me = store.my_id();
    let info = store.me.read().clone();
    let act = move |cmd: Cmd| async move {
        let r = store.exec(cmd).await;
        users.reload();
        store.load_me().await;
        r
    };
    let data = users.data.read().clone();
    let grid = use_signal(Grid::default);
    let cols = [
        Column::new("name", "Người dùng", Kind::Text),
        Column::new("boards", "Bảng", Kind::Number),
        Column::new("joined", "Tham gia", Kind::Date),
        Column::new("state", "Trạng thái", Kind::Choice(["Hoạt động", "Quản trị hệ thống", "Đã khóa"].map(String::from).to_vec())),
    ];
    let Some(info) = info else { return rsx! {} };
    let open_reg = info.open_registration;
    let root = store.site.read().as_ref().is_some_and(|s| s.is_root);
    let mut tabs = vec![("", "Tài khoản"), ("brand", "Thương hiệu"), ("ai", "Mô hình AI"), ("sso", "Đăng nhập SSO")];
    if root {
        tabs.insert(1, ("tenants", "Tổ chức"));
    }
    rsx! {
        crate::ui::PageTitle { text: "Quản trị hệ thống" }
        div { class: "page",
            header { class: "page-head", h1 { "Quản trị hệ thống" } }
            Tabs { current: tab.clone(), items: tabs, onpick: move |t: String| { navigator().push(Route::Admin { tab: t }); } }
            match tab.as_str() {
                "tenants" => rsx! { if root { TenantSettings {} } },
                "brand" => rsx! { BrandSettings {} },
                "ai" => rsx! { LlmSettings {} },
                "sso" => rsx! { SsoSettings {} },
                _ => rsx! {
            section { class: "section", header { h2 { "Đăng ký" } }
                div { class: "panel stack",
                    div { class: "row",
                        div { class: "grow", strong { "Cho phép tự đăng ký" } p { class: "muted", "Khi tắt, chỉ người có liên kết mời mới tạo được tài khoản." } }
                        Switch { checked: Some(open_reg), aria_label: "Cho phép tự đăng ký", on_checked_change: move |v| { spawn(async move { act(Cmd::AdminSetRegistration { open: v }).await; }); } }
                    }
                }
            }
            section { class: "section",
                header { h2 { "Tài khoản" } if let Some(u) = &data { span { class: "muted num", "{u.len()}" } } }
                if let Some((n, p)) = temp() { div { class: "notice stack-sm", role: "status", strong { "Mật khẩu tạm của {n}. Hãy gửi riêng cho họ và nhắc đổi ngay." } CopyBox { text: p, label: "Mật khẩu tạm" } } }
                match data {
                    None => match (users.error)() { Some(m) => rsx! { LoadError { message: m, onretry: move |_| users.reload() } }, None => rsx! { div { class: "skel", style: "height: 200px" } } },
                    Some(all) => {
                        let total = all.len();
                        let list = grid.read().apply(&cols, all, |u, c| match c {
                            "name" => Val::text(format!("{} {}", u.user.name, u.user.email)),
                            "boards" => Val::Num(u.boards as f64),
                            "joined" => Val::Date(time::date_of(u.created_at).map(|d| d.to_string()).unwrap_or_default()),
                            _ => Val::text(if !u.active { "Đã khóa" } else if u.site_admin { "Quản trị hệ thống" } else { "Hoạt động" }),
                        });
                        rsx! {
                        GridBar { grid, cols: cols.to_vec(), shown: list.len(), total }
                    if list.is_empty() { NoRows { grid } }
                        div { class: "table-wrap", table { class: "table",
                            thead { tr { for c in cols.iter().cloned() { HeadCell { key: "{c.id}", grid, col: c } } th { span { class: "sr", "Thao tác" } } } }
                            tbody { for u in list { tr { key: "{u.user.id}",
                                td { div { class: "row", Avatar { user: u.user.clone(), size: "md" } div { class: "stack-0", strong { "{u.user.name}" } span { class: "muted", "{u.user.email}" } } } }
                                td { class: "num", "{u.boards}" }
                                td { class: "muted", {time::ago(u.created_at)} }
                                td { if !u.active { span { class: "chip hue-red", "Đã khóa" } } else if u.site_admin { span { class: "chip hue-teal", "Quản trị hệ thống" } } else { "Hoạt động" } }
                                td { if u.user.id != me { div { class: "row wrap",
                                    Button { variant: ButtonVariant::Outline, onclick: { let u = u.clone(); move |_| { let u = u.clone(); async move { act(Cmd::AdminSetUser { user_id: u.user.id, active: u.active, site_admin: !u.site_admin }).await; } } }, if u.site_admin { "Gỡ quyền quản trị" } else { "Cho quyền quản trị" } }
                                    Button { variant: ButtonVariant::Outline, onclick: { let u = u.clone(); move |_| { target.set(Some(u.clone())); confirm.set(true); } }, "Đặt lại mật khẩu" }
                                    Button { variant: ButtonVariant::Outline, onclick: { let u = u.clone(); move |_| { let u = u.clone(); async move { act(Cmd::AdminSetUser { user_id: u.user.id, active: !u.active, site_admin: u.site_admin }).await; } } }, if u.active { "Khóa" } else { "Mở khóa" } }
                                } } }
                            } } }
                        } }
                        }
                    }
                }
            }
                },
            }
        }
        if let Some(u) = target() {
            Confirm { open: confirm, title: "Đặt lại mật khẩu của {u.user.name}?", body: "Người này bị đăng xuất khỏi mọi thiết bị và phải dùng mật khẩu tạm để vào lại.", action: "Đặt lại mật khẩu",
                onconfirm: move |_| { let u = u.clone(); spawn(async move { if let Some(v) = act(Cmd::AdminResetPassword { user_id: u.user.id }).await { temp.set(Some((u.user.name, v["password"].as_str().unwrap_or_default().into()))); } }); } }
        }
    }
}
