use crate::{
    Route, api,
    state::use_store,
    ui::{BrandMark, Empty, Submit},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use serde_json::Value;
use tny_shared::*;

static START_QUERY: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Gọi trước khi dựng giao diện: router sẽ xóa phần `?…` mà nó không biết khỏi địa chỉ.
pub fn remember_query() {
    let _ = START_QUERY.set(web_sys::window().and_then(|w| w.location().search().ok()).unwrap_or_default());
}

/// Lỗi máy chủ gửi về sau khi đăng nhập SSO không thành (chỉ là mã, không bao giờ là chữ tự do).
fn sso_error() -> Option<&'static str> {
    let q = START_QUERY.get()?;
    let code = q.trim_start_matches('?').split('&').find_map(|p| p.strip_prefix("sso_error="))?.to_owned();
    Some(match code.as_str() {
        "denied" => "Bạn đã hủy đăng nhập, hoặc nhà cung cấp từ chối.",
        "expired" => "Phiên đăng nhập đã hết hạn. Hãy bấm đăng nhập lại.",
        "email" => "Nhà cung cấp không xác nhận email của bạn. Hãy liên hệ quản trị viên.",
        "domain" => "Email của bạn không thuộc tổ chức được phép đăng nhập.",
        "no_account" => "Bạn chưa có tài khoản ở đây. Hãy xin liên kết mời từ người quản trị nhóm.",
        "inactive" => "Tài khoản đã bị khóa. Hãy liên hệ quản trị viên.",
        _ => "Đăng nhập SSO không thành công. Hãy thử lại, hoặc báo quản trị viên nếu vẫn lỗi.",
    })
}

/// Nút chuyển sang trang đăng nhập của nhà cung cấp.
#[component]
fn SsoButton(label: String, #[props(default)] invite: String) -> Element {
    let href = if invite.is_empty() { "/api/auth/sso/start".to_owned() } else { format!("/api/auth/sso/start?invite={}", api::enc(&invite)) };
    rsx! {
        // Liên kết thường, không phải của router: địa chỉ này do máy chủ xử lý.
        a { class: "btn-line sso", href: "{href}", lucide::KeyRound { size: "16px" } "Đăng nhập bằng {label}" }
    }
}

/// Tải lại toàn trang để khung ứng dụng khởi động với phiên mới.
fn enter(path: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().set_href(path);
    }
}

#[component]
fn AuthFrame(title: String, children: Element) -> Element {
    let site = use_store().site;
    let welcome = site.read().as_ref().map(|s| s.brand.login_text.clone()).unwrap_or_default();
    rsx! {
        crate::ui::PageTitle { text: "{title}" }
        main { class: "auth",
            div { class: "auth-form",
                div { class: "brand", BrandMark {} }
                if !welcome.is_empty() { p { class: "auth-welcome", "{welcome}" } }
                h1 { "{title}" }
                {children}
            }
        }
    }
}

fn use_auth_info() -> Resource<Option<AuthInfo>> {
    use_resource(|| async { api::get::<AuthInfo>("/auth/info").await.ok() })
}

#[component]
pub fn Login() -> Element {
    let info = use_auth_info();
    let nav = use_navigator();
    let mut email = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let first = matches!(&*info.read(), Some(Some(i)) if i.first_run);
    use_effect(use_reactive!(|first| {
        if first {
            nav.replace(Route::Register { invite: String::new() });
        }
    }));
    let sso = info.read().clone().flatten().and_then(|i| i.sso);
    let sso_only = matches!(&*info.read(), Some(Some(i)) if i.sso_only);
    // Khi chỉ dùng SSO, ô mật khẩu được giấu đi nhưng quản trị hệ thống vẫn mở ra được.
    let mut by_password = use_signal(|| false);
    let open = matches!(&*info.read(), Some(Some(i)) if i.open_registration);
    rsx! {
        AuthFrame { title: "Đăng nhập",
            if error().is_none() && let Some(m) = sso_error() { p { class: "form-error", role: "alert", "{m}" } }
            if let Some(label) = sso.clone() {
                SsoButton { label }
                if !sso_only || by_password() { div { class: "or", "hoặc dùng mật khẩu" } }
            }
            if !sso_only || by_password() { form { class: "stack",
                onsubmit: move |e| async move {
                    e.prevent_default();
                    busy.set(true);
                    let q = LoginRequest { email: email(), password: password() };
                    match api::post::<_, Value>("/auth/login", &q).await {
                        Ok(_) => enter("/"),
                        Err(m) => { error.set(Some(m)); busy.set(false); }
                    }
                },
                if let Some(m) = error() { p { class: "form-error", role: "alert", "{m}" } }
                div { class: "field",
                    label { r#for: "email", "Email" }
                    input { id: "email", class: "input", r#type: "email", autocomplete: "username", required: true, autofocus: true, value: "{email}", oninput: move |e| email.set(e.value()) }
                }
                div { class: "field",
                    label { r#for: "password", "Mật khẩu" }
                    input { id: "password", class: "input", r#type: "password", autocomplete: "current-password", required: true, value: "{password}", oninput: move |e| password.set(e.value()) }
                }
                Submit { busy: busy(), "Đăng nhập" }
            } }
            if sso_only {
                if !by_password() { button { r#type: "button", class: "link", style: "align-self: flex-start", onclick: move |_| by_password.set(true), "Quản trị hệ thống đăng nhập bằng mật khẩu" } }
            } else if open {
                p { class: "muted", "Chưa có tài khoản? " Link { to: Route::Register { invite: String::new() }, "Đăng ký" } }
            } else {
                p { class: "muted", "Chưa có tài khoản? Hãy xin liên kết mời từ người quản trị nhóm. Quên mật khẩu thì nhờ quản trị hệ thống đặt lại." }
            }
        }
    }
}

#[component]
pub fn Register(invite: String) -> Element {
    let info = use_auth_info();
    let first = matches!(&*info.read(), Some(Some(i)) if i.first_run);
    let mut name = use_signal(String::new);
    let mut email = use_signal(String::new);
    let mut password = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    let token = invite.clone();
    let sso = info.read().clone().flatten().and_then(|i| i.sso);
    let sso_only = matches!(&*info.read(), Some(Some(i)) if i.sso_only) && !first;
    rsx! {
        AuthFrame { title: if first { "Tạo tài khoản quản trị" } else { "Tạo tài khoản" },
            if first { p { class: "muted", "Đây là tài khoản đầu tiên nên sẽ có quyền quản trị hệ thống." } }
            if let Some(label) = sso.clone() {
                SsoButton { label, invite: invite.clone() }
                if !sso_only { div { class: "or", "hoặc tạo mật khẩu riêng" } }
            }
            if !sso_only { form { class: "stack",
                onsubmit: move |e| {
                    e.prevent_default();
                    let q = RegisterRequest { name: name(), email: email(), password: password(), invite: Some(token.clone()).filter(|t| !t.is_empty()) };
                    async move {
                        busy.set(true);
                        match api::post::<_, Value>("/auth/register", &q).await {
                            Ok(_) => enter("/"),
                            Err(m) => { error.set(Some(m)); busy.set(false); }
                        }
                    }
                },
                if let Some(m) = error() { p { class: "form-error", role: "alert", "{m}" } }
                div { class: "field",
                    label { r#for: "name", "Họ và tên" }
                    input { id: "name", class: "input", autocomplete: "name", required: true, maxlength: 80, autofocus: true, value: "{name}", oninput: move |e| name.set(e.value()) }
                }
                div { class: "field",
                    label { r#for: "email", "Email" }
                    input { id: "email", class: "input", r#type: "email", autocomplete: "username", required: true, value: "{email}", oninput: move |e| email.set(e.value()) }
                }
                div { class: "field",
                    label { r#for: "password", "Mật khẩu" }
                    input { id: "password", class: "input", r#type: "password", autocomplete: "new-password", required: true, minlength: 8, value: "{password}", oninput: move |e| password.set(e.value()) }
                    span { class: "hint", "Ít nhất 8 ký tự." }
                }
                Submit { busy: busy(), "Tạo tài khoản" }
            } }
            p { class: "muted", "Đã có tài khoản? " Link { to: Route::Login {}, "Đăng nhập" } }
        }
    }
}

#[component]
pub fn Invite(token: String) -> Element {
    let t = token.clone();
    let info = use_resource(move || { let t = t.clone(); async move { api::get::<InviteInfo>(&format!("/invites/{}", api::enc(&t))).await } });
    // Gọi trực tiếp vì `/me` trả 401 khi chưa đăng nhập, và trang này không cần chuyển hướng.
    let me = use_resource(|| async { api::get::<Me>("/me").await.ok() });
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);
    rsx! {
        AuthFrame { title: "Lời mời tham gia",
            match &*info.read() {
                None => rsx! { div { class: "skel", style: "height: 90px" } },
                Some(Err(m)) => rsx! { Empty { title: "Không dùng được lời mời này", hint: m.clone(), Link { to: Route::HomePage {}, "Về trang chủ" } } },
                Some(Ok(i)) => rsx! {
                    p {
                        strong { "{i.invited_by}" } " mời bạn vào "
                        if let Some(b) = &i.board { "bảng " strong { "{b}" } " của " }
                        strong { "{i.workspace}" } " với vai trò {i.role}."
                    }
                    if let Some(m) = error() { p { class: "form-error", role: "alert", "{m}" } }
                    match &*me.read() {
                        Some(Some(me)) => rsx! {
                            form { class: "stack",
                                onsubmit: { let token = token.clone(); move |e: FormEvent| {
                                    e.prevent_default();
                                    let token = token.clone();
                                    async move {
                                        busy.set(true);
                                        match api::cmd(&Cmd::AcceptInvite { token }).await {
                                            Ok(v) => enter(&v["board_id"].as_str().map_or("/".into(), |b| format!("/b/{b}"))),
                                            Err(m) => { error.set(Some(m)); busy.set(false); }
                                        }
                                    }
                                } },
                                Submit { busy: busy(), "Tham gia với tên {me.user.name}" }
                            }
                        },
                        Some(None) => rsx! {
                            div { class: "stack-sm",
                                Link { class: "btn-create", to: Route::Register { invite: token.clone() }, "Tạo tài khoản để tham gia" }
                                p { class: "muted", "Đã có tài khoản? " Link { to: Route::Login {}, "Đăng nhập" } " rồi mở lại liên kết này." }
                            }
                        },
                        None => rsx! {},
                    }
                },
            }
        }
    }
}
