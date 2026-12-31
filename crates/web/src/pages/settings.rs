use crate::{
    components::button::{Button, ButtonVariant},
    state::{use_loaded, use_store},
    time,
    ui::{Avatar, ColorPicker, Tabs, Submit, copy_text},
};
use crate::grid::{Column, Grid, GridBar, HeadCell, Kind, NoRows, Val};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

pub fn origin() -> String {
    web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default()
}

/// Đoạn chữ kèm nút sao chép.
#[component]
pub fn CopyBox(text: String, #[props(default)] label: String) -> Element {
    let mut copied = use_signal(|| false);
    let t = text.clone();
    rsx! {
        div { class: "copybox",
            pre { tabindex: "0", aria_label: "{label}", "{text}" }
            button { r#type: "button", class: "btn-line",
                onclick: move |_| { copy_text(&t); copied.set(true); async move { gloo_timers::future::TimeoutFuture::new(2000).await; copied.set(false); } },
                if copied() { lucide::Check { size: "14px" } "Đã chép" } else { lucide::Copy { size: "14px" } "Sao chép" }
            }
        }
    }
}

#[component]
pub fn Settings(tab: String) -> Element {
    rsx! {
        crate::ui::PageTitle { text: "Cài đặt" }
        div { class: "page page-narrow",
            header { class: "page-head", h1 { "Cài đặt" } }
            Tabs { current: tab.clone(), items: vec![("", "Hồ sơ"), ("security", "Mật khẩu"), ("mcp", "MCP và API")], onpick: move |t: String| { navigator().push(crate::Route::Settings { tab: t }); } }
            match tab.as_str() {
                "security" => rsx! { Password {} },
                "mcp" => rsx! { Tokens {} },
                _ => rsx! { Profile {} },
            }
        }
    }
}

#[component]
fn Profile() -> Element {
    let store = use_store();
    let me = store.me.read().clone();
    let user = me.map(|m| m.user);
    let mut name = use_signal(|| user.as_ref().map(|u| u.name.clone()).unwrap_or_default());
    let mut color = use_signal(|| user.as_ref().map(|u| u.color.clone()).unwrap_or_default());
    let mut busy = use_signal(|| false);
    let Some(user) = user else { return rsx! {} };
    rsx! {
        section { class: "section", header { h2 { "Hồ sơ" } }
            form { class: "panel stack",
                onsubmit: move |e| async move {
                    e.prevent_default();
                    busy.set(true);
                    if store.exec(Cmd::UpdateProfile { name: name(), color: color() }).await.is_some() { store.load_me().await; store.success("Đã lưu hồ sơ"); }
                    busy.set(false);
                },
                div { class: "row", Avatar { user: User { name: name(), color: color(), ..user.clone() }, size: "lg" } span { class: "muted", "{user.email}" } }
                div { class: "field", label { r#for: "p-name", "Họ và tên" } input { id: "p-name", class: "input", required: true, maxlength: 80, value: "{name}", oninput: move |e| name.set(e.value()) } }
                div { class: "field", span { class: "label", "Màu đại diện" } ColorPicker { value: color(), onpick: move |c| color.set(c) } }
                div { Submit { busy: busy(), "Lưu hồ sơ" } }
            }
        }
    }
}

#[component]
fn Password() -> Element {
    let store = use_store();
    let mut cur = use_signal(String::new);
    let mut new = use_signal(String::new);
    let mut busy = use_signal(|| false);
    rsx! {
        section { class: "section", header { h2 { "Mật khẩu" } }
            form { class: "panel stack",
                onsubmit: move |e| async move {
                    e.prevent_default();
                    busy.set(true);
                    if store.exec(Cmd::ChangePassword { current: cur(), new: new() }).await.is_some() { crate::state::signed_out(); store.success("Đã đổi mật khẩu. Hãy đăng nhập lại."); }
                    busy.set(false);
                },
                div { class: "field", label { r#for: "pw-c", "Mật khẩu hiện tại" } input { id: "pw-c", class: "input", r#type: "password", autocomplete: "current-password", required: true, value: "{cur}", oninput: move |e| cur.set(e.value()) } }
                div { class: "field", label { r#for: "pw-n", "Mật khẩu mới" } input { id: "pw-n", class: "input", r#type: "password", autocomplete: "new-password", required: true, minlength: 8, value: "{new}", oninput: move |e| new.set(e.value()) }
                    span { class: "hint", "Ít nhất 8 ký tự. Mọi thiết bị sẽ bị đăng xuất sau khi đổi." } }
                div { Submit { busy: busy(), "Đổi mật khẩu" } }
            }
        }
    }
}

#[component]
fn Tokens() -> Element {
    let store = use_store();
    let list = use_loaded::<Vec<ApiToken>>("/tokens".into());
    let mut name = use_signal(String::new);
    let mut scope = use_signal(|| TokenScope::Write);
    let mut fresh = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let mut client = use_signal(|| 0usize);
    let url = format!("{}/mcp", origin());
    let token = fresh().unwrap_or_else(|| "TOKEN_CỦA_BẠN".into());
    let guide = match client() {
        0 => format!("claude mcp add --transport http tny {url} --header \"Authorization: Bearer {token}\""),
        1 => format!("{{\n  \"mcpServers\": {{\n    \"tny\": {{\n      \"url\": \"{url}\",\n      \"headers\": {{ \"Authorization\": \"Bearer {token}\" }}\n    }}\n  }}\n}}"),
        2 => format!("{{\n  \"servers\": {{\n    \"tny\": {{\n      \"type\": \"http\",\n      \"url\": \"{url}\",\n      \"headers\": {{ \"Authorization\": \"Bearer {token}\" }}\n    }}\n  }}\n}}"),
        _ => format!("curl {}/api/home -H \"Authorization: Bearer {token}\"", origin()),
    };
    let place = ["Chạy lệnh này trong terminal.", "Thêm vào tệp ~/.cursor/mcp.json.", "Thêm vào tệp .vscode/mcp.json của dự án.", "Mọi thao tác ghi gửi tới POST /api/cmd; xem README để có danh sách lệnh."][client()];
    let all = list.data.read().clone().unwrap_or_default();
    let grid = use_signal(Grid::default);
    let cols = [
        Column::new("name", "Tên", Kind::Text),
        Column::new("scope", "Quyền", Kind::Choice(TokenScope::ALL.iter().map(|s| s.label().to_owned()).collect())),
        Column::new("prefix", "Bắt đầu bằng", Kind::Text),
        Column::new("used", "Dùng gần nhất", Kind::Date),
    ];
    let total = all.len();
    let tokens = grid.read().apply(&cols, all, |t, c| match c {
        "name" => Val::text(t.name.clone()),
        "scope" => Val::text(t.scope.label()),
        "prefix" => Val::text(t.prefix.clone()),
        _ => Val::date(t.last_used_at.and_then(time::date_of).map(|d| d.to_string()).as_deref()),
    });
    rsx! {
        section { class: "section", id: "mcp", header { h2 { "Kết nối MCP và API" } }
            p { class: "muted", "Cho phép Claude Code, Cursor, VS Code hay công cụ khác xem và cập nhật bảng thay bạn, với đúng quyền của bạn. Token không xóa vĩnh viễn được dữ liệu qua MCP và không quản lý được tài khoản." }
            div { class: "panel stack",
                form { class: "row wrap token-form",
                    onsubmit: move |e| async move {
                        e.prevent_default();
                        busy.set(true);
                        if let Some(v) = store.exec(Cmd::CreateToken { name: name(), scope: scope() }).await { fresh.set(v["token"].as_str().map(String::from)); name.set(String::new()); list.reload(); }
                        busy.set(false);
                    },
                    div { class: "field grow", label { r#for: "t-name", "Tên token" } input { id: "t-name", class: "input", required: true, maxlength: 80, placeholder: "Ví dụ: Claude Code trên máy công ty", value: "{name}", oninput: move |e| name.set(e.value()) } }
                    div { class: "field", label { r#for: "t-scope", "Quyền" }
                        select { id: "t-scope", class: "select", onchange: move |e| if let Some(s) = TokenScope::parse(&e.value()) { scope.set(s) },
                            option { value: "write", selected: true, "Đọc và ghi" } option { value: "read", "Chỉ đọc" } } }
                    Submit { busy: busy(), "Tạo token" }
                }
                if let Some(t) = fresh() {
                    div { class: "notice stack-sm", role: "status", strong { "Chép token ngay. Token chỉ hiện một lần này." } CopyBox { text: t, label: "Token mới" } }
                }
                if total > 0 {
                    GridBar { grid, cols: cols.to_vec(), shown: tokens.len(), total }
                    if tokens.is_empty() { NoRows { grid } }
                    div { class: "table-wrap", table { class: "table",
                        thead { tr { for c in cols.iter().cloned() { HeadCell { key: "{c.id}", grid, col: c } } th { span { class: "sr", "Thao tác" } } } }
                        tbody { for t in tokens { tr { key: "{t.id}",
                            td { "{t.name}" } td { "{t.scope.label()}" } td { code { "{t.prefix}…" } }
                            td { class: "muted", if let Some(u) = t.last_used_at { {time::ago(u)} } else { "Chưa dùng" } }
                            td { Button { variant: ButtonVariant::Outline, onclick: { let id = t.id.clone(); move |_| { let id = id.clone(); async move { store.exec(Cmd::RevokeToken { id }).await; list.reload(); } } }, "Thu hồi" } }
                        } } }
                    } }
                }
            }
            div { class: "stack-sm",
                h3 { "Cách kết nối" }
                div { class: "seg", role: "group", aria_label: "Công cụ", for (i , n) in ["Claude Code", "Cursor", "VS Code", "REST API"].into_iter().enumerate() { button { key: "{i}", r#type: "button", aria_pressed: client() == i, onclick: move |_| client.set(i), "{n}" } } }
                p { class: "muted", "{place}" }
                CopyBox { text: guide, label: "Cấu hình kết nối" }
            }
        }
    }
}
