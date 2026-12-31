use super::settings::CopyBox;
use crate::{
    api,
    components::button::{Button, ButtonVariant},
    grid::{Column, Grid, GridBar, HeadCell, Kind, NoRows, Val},
    state::{use_loaded, use_store},
    time,
    ui::{Confirm, LoadError, MenuItem, Pop, PopCtl, Submit},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use serde_json::Value;
use tny_shared::*;

fn size(b: i64) -> String {
    match b {
        ..1_048_576 => format!("{} KB", b / 1024),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}

fn full_url(u: &str) -> String {
    if u.starts_with('/') { format!("{}{u}", web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default()) } else { u.to_owned() }
}

/// Quản lý các tổ chức dùng chung nền tảng; chỉ hiện ở tổ chức gốc.
#[component]
pub fn TenantSettings() -> Element {
    let store = use_store();
    let list = use_loaded::<Vec<TenantStats>>("/admin/tenants".into());
    let mut made = use_signal(|| None::<TenantCreated>);
    let mut doomed = use_signal(|| None::<Tenant>);
    let mut confirm = use_signal(|| false);
    let grid = use_signal(Grid::default);
    let cols = [
        Column::new("name", "Tổ chức", Kind::Text),
        Column::new("domain", "Tên miền riêng", Kind::Text),
        Column::new("users", "Người dùng", Kind::Number),
        Column::new("boards", "Bảng", Kind::Number),
        Column::new("bytes", "Dung lượng (MB)", Kind::Number),
        Column::new("state", "Trạng thái", Kind::Choice(vec!["Hoạt động".into(), "Đã khóa".into()])),
        Column::new("made", "Tạo ngày", Kind::Date),
    ];
    let data = list.data.read().clone();
    let set_active = move |t: Tenant, active: bool| async move {
        let r: api::Res<Value> = api::put(&format!("/admin/tenants/{}", t.slug), &TenantPatch { name: t.name, domain: t.domain, active }).await;
        if let Err(m) = r {
            store.error(m);
        }
        list.reload();
    };
    rsx! {
        section { class: "section",
            header { h2 { "Tổ chức" } if let Some(l) = &data { span { class: "muted num", "{l.len()}" } } span { class: "grow" }
                Pop { class: "btn-create", title: "Tạo tổ chức mới", width: "lg", trigger: rsx! { lucide::Plus { size: "16px" } "Tạo tổ chức" },
                    NewForm { ondone: move |t| { made.set(Some(t)); list.reload(); } }
                }
            }
            p { class: "muted", "Mỗi tổ chức có người dùng, dữ liệu, giao diện, SSO và mô hình AI riêng, lưu ở cơ sở dữ liệu tách biệt. Quản trị viên của tổ chức tự cấu hình phần của mình." }
            if let Some(t) = made() {
                div { class: "notice stack-sm", role: "status",
                    strong { "Gửi thông tin này cho quản trị viên của {t.tenant.name}. Mật khẩu chỉ hiện một lần." }
                    CopyBox { text: format!("Địa chỉ: {}\nEmail: {}\nMật khẩu tạm: {}", full_url(&t.url), t.admin_email, t.password), label: "Thông tin đăng nhập" }
                }
            }
            match data {
                None => match (list.error)() {
                    Some(m) => rsx! { LoadError { message: m, onretry: move |_| list.reload() } },
                    None => rsx! { div { class: "skel", style: "height: 160px" } },
                },
                Some(all) if all.is_empty() => rsx! { p { class: "panel muted", "Chưa có tổ chức nào khác. Bạn đang ở tổ chức gốc." } },
                Some(all) => {
                    let total = all.len();
                    let rows = grid.read().apply(&cols, all, |t, c| match c {
                        "name" => Val::text(format!("{} {}", t.tenant.name, t.tenant.slug)),
                        "domain" => Val::text(t.tenant.domain.clone()),
                        "users" => Val::Num(t.users as f64),
                        "boards" => Val::Num(t.boards as f64),
                        "bytes" => Val::Num(t.bytes as f64 / 1_048_576.0),
                        "state" => Val::text(if t.tenant.active { "Hoạt động" } else { "Đã khóa" }),
                        _ => Val::date(time::date_of(t.tenant.created_at).map(|d| d.to_string()).as_deref()),
                    });
                    rsx! {
                        GridBar { grid, cols: cols.to_vec(), shown: rows.len(), total }
                        div { class: "table-wrap", table { class: "table",
                            thead { tr { for c in cols.iter().cloned() { HeadCell { key: "{c.id}", grid, col: c } } th { span { class: "sr", "Thao tác" } } } }
                            tbody { for r in rows.clone() { tr { key: "{r.tenant.slug}",
                                td { div { class: "stack-0", strong { "{r.tenant.name}" } a { class: "muted", href: "{r.url}", target: "_blank", rel: "noopener", "{r.url}" } } }
                                td { if r.tenant.domain.is_empty() { span { class: "muted", "Chưa có" } } else { "{r.tenant.domain}" } }
                                td { class: "num", "{r.users}" }
                                td { class: "num", "{r.boards}" }
                                td { class: "num", {size(r.bytes)} }
                                td { if r.tenant.active { "Hoạt động" } else { span { class: "chip hue-red", "Đã khóa" } } }
                                td { class: "muted num", {time::date_of(r.tenant.created_at).map(|d| d.format("%d/%m/%Y").to_string())} }
                                td { Pop { class: "icon-btn", label: "Thao tác với {r.tenant.name}", width: "md", trigger: rsx! { lucide::Ellipsis { size: "16px" } },
                                    TenantMenu { t: r.tenant.clone(),
                                        onactive: { let t = r.tenant.clone(); move |v| { let t = t.clone(); dioxus::core::spawn_forever(set_active(t, v)); } },
                                        onreset: { let slug = r.tenant.slug.clone(); move |_| { let slug = slug.clone(); dioxus::core::spawn_forever(async move {
                                            match api::post::<_, TenantCreated>(&format!("/admin/tenants/{slug}/reset-admin"), &()).await { Ok(t) => made.set(Some(t)), Err(m) => store.error(m) }
                                        }); } },
                                        ondelete: { let t = r.tenant.clone(); move |_| { doomed.set(Some(t.clone())); confirm.set(true); } },
                                        onchanged: move |_| list.reload(),
                                    }
                                } }
                            } } }
                        } }
                        if rows.is_empty() { NoRows { grid } }
                    }
                }
            }
        }
        if let Some(t) = doomed() {
            Confirm { open: confirm, title: "Xóa vĩnh viễn {t.name}?", body: "Mọi tài khoản, bảng, thẻ và tệp của tổ chức này bị xóa khỏi máy chủ. Không khôi phục được.", action: "Xóa tổ chức",
                onconfirm: move |_| { let slug = t.slug.clone(); spawn(async move { if let Err(m) = api::delete::<Value>(&format!("/admin/tenants/{slug}")).await { store.error(m); } list.reload(); }); } }
        }
    }
}

#[component]
fn TenantMenu(t: Tenant, onactive: EventHandler<bool>, onreset: EventHandler<()>, ondelete: EventHandler<()>, onchanged: EventHandler<()>) -> Element {
    let pop = use_context::<PopCtl>();
    let store = use_store();
    let slug = use_signal(|| t.slug.clone());
    let mut name = use_signal(|| t.name.clone());
    let mut domain = use_signal(|| t.domain.clone());
    let active = t.active;
    rsx! {
        form { class: "stack-sm",
            onsubmit: move |e| { e.prevent_default(); let pop = pop.clone(); async move {
                let r: api::Res<Value> = api::put(&format!("/admin/tenants/{slug}"), &TenantPatch { name: name(), domain: domain(), active }).await;
                match r { Ok(_) => { onchanged.call(()); pop.close(); } Err(m) => store.error(m) }
            } },
            div { class: "field", label { r#for: "tn-n", "Tên" } input { id: "tn-n", class: "input", required: true, maxlength: 120, value: "{name}", oninput: move |e| name.set(e.value()) } }
            div { class: "field", label { r#for: "tn-d", "Tên miền riêng" } input { id: "tn-d", class: "input", placeholder: "viec.congty.vn", value: "{domain}", oninput: move |e| domain.set(e.value()) }
                span { class: "hint", "Trỏ DNS của tên miền này về máy chủ. Để trống nếu dùng đường dẫn /t/{t.slug}." } }
            Button { r#type: "submit", variant: ButtonVariant::Outline, "Lưu thay đổi" }
        }
        hr { class: "menu-sep" }
        MenuItem { onclick: move |_| onreset.call(()), lucide::KeyRound { size: "16px" } "Đặt lại mật khẩu quản trị" }
        MenuItem { onclick: move |_| onactive.call(!active), lucide::Power { size: "16px" } if active { "Khóa tổ chức" } else { "Mở khóa tổ chức" } }
        MenuItem { danger: true, disabled: active, onclick: move |_| ondelete.call(()), lucide::Trash2 { size: "16px" } if active { "Xóa (cần khóa trước)" } else { "Xóa vĩnh viễn" } }
    }
}

/// Gợi ý mã từ tên: "Công ty ABC" → "cong-ty-abc".
fn slug_of(name: &str) -> String {
    fold(name).split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("-").chars().take(32).collect::<String>().trim_matches('-').to_owned()
}

#[component]
fn NewForm(ondone: EventHandler<TenantCreated>) -> Element {
    let pop = use_context::<PopCtl>();
    let mut n = use_signal(|| NewTenant { slug: String::new(), name: String::new(), domain: String::new(), admin_name: String::new(), admin_email: String::new() });
    let mut typed = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let v = n.read().clone();
    rsx! {
        form { class: "stack",
            onsubmit: move |e| { e.prevent_default(); let pop = pop.clone(); async move {
                busy.set(true);
                error.set(None);
                let body = n.peek().clone();
                match api::post::<_, TenantCreated>("/admin/tenants", &body).await {
                    Ok(t) => { ondone.call(t); pop.close(); }
                    Err(m) => error.set(Some(m)),
                }
                busy.set(false);
            } },
            if let Some(m) = error() { p { class: "form-error", role: "alert", "{m}" } }
            div { class: "field", label { r#for: "nt-name", "Tên tổ chức" }
                input { id: "nt-name", class: "input", required: true, maxlength: 60, placeholder: "Công ty ABC", value: "{v.name}", oninput: move |e| { let mut w = n.write(); w.name = e.value(); if !typed() { w.slug = slug_of(&e.value()); } } } }
            div { class: "field", label { r#for: "nt-slug", "Mã" }
                input { id: "nt-slug", class: "input", required: true, minlength: 2, maxlength: 32, pattern: "[a-z0-9]([a-z0-9\\-]*[a-z0-9])?", value: "{v.slug}", oninput: move |e| { typed.set(true); n.write().slug = e.value(); } }
                span { class: "hint", "Địa chỉ mở tổ chức: /t/" if v.slug.is_empty() { "ma-to-chuc" } else { "{v.slug}" } ". Không đổi được sau khi tạo." } }
            div { class: "field", label { r#for: "nt-dom", "Tên miền riêng (không bắt buộc)" }
                input { id: "nt-dom", class: "input", placeholder: "viec.congty.vn", value: "{v.domain}", oninput: move |e| n.write().domain = e.value() } }
            div { class: "two",
                div { class: "field", label { r#for: "nt-an", "Tên quản trị viên" } input { id: "nt-an", class: "input", required: true, maxlength: 80, value: "{v.admin_name}", oninput: move |e| n.write().admin_name = e.value() } }
                div { class: "field", label { r#for: "nt-ae", "Email quản trị viên" } input { id: "nt-ae", class: "input", r#type: "email", required: true, value: "{v.admin_email}", oninput: move |e| n.write().admin_email = e.value() } }
            }
            Submit { busy: busy(), "Tạo tổ chức" }
        }
    }
}
