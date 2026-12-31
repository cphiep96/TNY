use super::settings::{CopyBox, origin};
use crate::{
    api,
    components::button::{Button, ButtonVariant},
    state::{use_loaded, use_store},
    ui::{LoadError, Submit},
};
use dioxus::prelude::*;
use tny_shared::*;

/// Cấu hình đăng nhập một lần qua OpenID Connect.
#[component]
pub fn SsoSettings() -> Element {
    let cfg = use_loaded::<SsoConfig>("/admin/sso".into());
    let data = cfg.data.read().clone();
    rsx! {
        section { class: "section", header { h2 { "Đăng nhập một lần (SSO)" } }
            match data {
                None => match (cfg.error)() {
                    Some(m) => rsx! { LoadError { message: m, onretry: move |_| cfg.reload() } },
                    None => rsx! { div { class: "skel", style: "height: 220px" } },
                },
                Some(c) => rsx! { for c in [c] { SsoForm { key: "{c:?}", cfg: c, onsaved: move |_| cfg.reload() } } },
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Provider {
    Microsoft,
    Google,
    Other,
}

const MS: &str = "https://login.microsoftonline.com/";
const GOOGLE: &str = "https://accounts.google.com";

fn provider_of(issuer: &str) -> Provider {
    if issuer.is_empty() || issuer.starts_with(MS) {
        Provider::Microsoft
    } else if issuer == GOOGLE {
        Provider::Google
    } else {
        Provider::Other
    }
}

#[component]
fn SsoForm(cfg: SsoConfig, onsaved: EventHandler<()>) -> Element {
    let store = use_store();
    let mut provider = use_signal(|| provider_of(&cfg.issuer));
    let mut tenant = use_signal(|| cfg.issuer.strip_prefix(MS).and_then(|t| t.strip_suffix("/v2.0")).unwrap_or_default().to_owned());
    let mut issuer = use_signal(|| cfg.issuer.clone());
    let mut c = use_signal(|| SsoConfig {
        public_url: if cfg.public_url.is_empty() { origin() } else { cfg.public_url.clone() },
        label: if cfg.label.is_empty() { "Microsoft 365".into() } else { cfg.label.clone() },
        ..cfg.clone()
    });
    let mut secret = use_signal(String::new);
    let mut domains = use_signal(|| cfg.allowed_domains.join(", "));
    let mut busy = use_signal(|| "");
    let mut result = use_signal(|| None::<LlmTest>);
    let spaces: Vec<Workspace> =
        store.home.read().as_ref().map(|h| h.workspaces.iter().filter(|w| w.role.is_some_and(|r| r >= WsRole::Admin)).cloned().collect()).unwrap_or_default();
    let input = move || {
        let v = c.read().clone();
        SsoConfig {
            issuer: match provider() {
                Provider::Microsoft => format!("{MS}{}/v2.0", tenant.read().trim()),
                Provider::Google => GOOGLE.into(),
                Provider::Other => issuer.read().trim().to_owned(),
            },
            client_secret: Some(secret.read().trim().to_owned()).filter(|s| !s.is_empty()),
            allowed_domains: domains.read().split([',', ' ', ';', '\n']).map(|d| d.trim().trim_start_matches('@').to_lowercase()).filter(|d| !d.is_empty()).collect(),
            public_url: v.public_url.trim().trim_end_matches('/').to_owned(),
            ..v
        }
    };
    let v = c.read().clone();
    let callback = format!("{}{SSO_CALLBACK}", v.public_url.trim().trim_end_matches('/'));
    let mut pick = move |p: Provider, label: &str| {
        provider.set(p);
        c.write().label = label.into();
        result.set(None);
    };
    rsx! {
        form { class: "panel stack",
            onsubmit: move |e| async move {
                e.prevent_default();
                busy.set("save");
                let r: api::Res<SsoConfig> = api::put("/admin/sso", &input()).await;
                busy.set("");
                match r {
                    Ok(_) => { store.success("Đã lưu cấu hình SSO"); onsaved.call(()); }
                    Err(m) => result.set(Some(LlmTest { ok: false, message: m })),
                }
            },
            label { class: "check-line",
                input { r#type: "checkbox", checked: v.enabled, onchange: move |e| c.write().enabled = e.checked() }
                span { strong { "Bật đăng nhập SSO" } span { class: "muted", "Hiện nút đăng nhập bằng tài khoản công ty ở trang đăng nhập." } }
            }
            div { class: "field", span { class: "label", "Nhà cung cấp" }
                div { class: "seg", role: "group", aria_label: "Nhà cung cấp", style: "margin: 0",
                    button { r#type: "button", aria_pressed: provider() == Provider::Microsoft, onclick: move |_| pick(Provider::Microsoft, "Microsoft 365"), "Microsoft 365" }
                    button { r#type: "button", aria_pressed: provider() == Provider::Google, onclick: move |_| pick(Provider::Google, "Google"), "Google" }
                    button { r#type: "button", aria_pressed: provider() == Provider::Other, onclick: move |_| pick(Provider::Other, "SSO"), "Khác (OIDC)" }
                }
            }
            div { class: "field", label { r#for: "sso-url", "Địa chỉ mọi người mở TNY" }
                input { id: "sso-url", class: "input", r#type: "url", required: true, value: "{v.public_url}", oninput: move |e| c.write().public_url = e.value() }
            }
            div { class: "field", span { class: "label", "Redirect URI, khai báo ở nhà cung cấp" }
                CopyBox { text: callback, label: "Redirect URI" }
                span { class: "hint",
                    match provider() {
                        Provider::Microsoft => "Microsoft Entra: App registrations → New registration → Redirect URI loại Web. Sau đó tạo Client secret trong Certificates & secrets.",
                        Provider::Google => "Google Cloud Console: APIs & Services → Credentials → OAuth client ID loại Web application, thêm vào Authorized redirect URIs.",
                        Provider::Other => "Keycloak, Okta, Authentik… tạo client loại confidential, bật Authorization Code, và thêm địa chỉ này.",
                    }
                }
            }
            match provider() {
                Provider::Microsoft => rsx! {
                    div { class: "field", label { r#for: "sso-tenant", "Tenant ID" }
                        input { id: "sso-tenant", class: "input", required: true, autocomplete: "off", spellcheck: false, placeholder: "00000000-0000-0000-0000-000000000000", value: "{tenant}", oninput: move |e| tenant.set(e.value()) }
                        span { class: "hint", "Ghi là Directory (tenant) ID trong trang Overview của ứng dụng. Không dùng “common”." }
                    }
                },
                Provider::Google => rsx! {},
                Provider::Other => rsx! {
                    div { class: "field", label { r#for: "sso-issuer", "Issuer URL" }
                        input { id: "sso-issuer", class: "input", r#type: "url", required: true, autocomplete: "off", placeholder: "https://sso.congty.vn/realms/noi-bo", value: "{issuer}", oninput: move |e| issuer.set(e.value()) }
                        span { class: "hint", "Địa chỉ gốc, không kèm /.well-known/openid-configuration." }
                    }
                },
            }
            div { class: "two",
                div { class: "field", label { r#for: "sso-id", "Client ID" } input { id: "sso-id", class: "input", required: true, autocomplete: "off", spellcheck: false, value: "{v.client_id}", oninput: move |e| c.write().client_id = e.value() } }
                div { class: "field", label { r#for: "sso-secret", "Client secret" } input { id: "sso-secret", class: "input", r#type: "password", autocomplete: "off", value: "{secret}", oninput: move |e| secret.set(e.value()) }
                    span { class: "hint", if v.has_secret { "Đã lưu. Để trống để giữ nguyên." } else { "Chép cột Value, không phải Secret ID." } }
                }
            }
            div { class: "two",
                div { class: "field", label { r#for: "sso-label", "Tên trên nút đăng nhập" } input { id: "sso-label", class: "input", required: true, maxlength: 40, value: "{v.label}", oninput: move |e| c.write().label = e.value() } }
                div { class: "field", label { r#for: "sso-domains", "Tên miền email được phép" } input { id: "sso-domains", class: "input", placeholder: "congty.vn", required: v.auto_create, value: "{domains}", oninput: move |e| domains.set(e.value()) }
                    span { class: "hint", "Cách nhau bằng dấu phẩy. Email ngoài danh sách sẽ bị từ chối." }
                }
            }
            label { class: "check-line",
                input { r#type: "checkbox", checked: v.auto_create, onchange: move |e| c.write().auto_create = e.checked() }
                span { strong { "Tự tạo tài khoản ở lần đăng nhập đầu" } span { class: "muted", "Khi tắt, chỉ người đã có tài khoản hoặc có liên kết mời mới vào được." } }
            }
            if v.auto_create {
                div { class: "two",
                    div { class: "field", label { r#for: "sso-ws", "Thêm người mới vào" }
                        select { id: "sso-ws", class: "select", onchange: move |e| c.write().workspace_id = Some(e.value()).filter(|x| !x.is_empty()),
                            option { value: "", selected: v.workspace_id.is_none(), "Không gian riêng của họ" }
                            for w in spaces { option { key: "{w.id}", value: "{w.id}", selected: v.workspace_id.as_ref() == Some(&w.id), "{w.name}" } }
                        }
                    }
                    if v.workspace_id.is_some() {
                        div { class: "field", label { r#for: "sso-role", "Với vai trò" }
                            select { id: "sso-role", class: "select", onchange: move |e| c.write().workspace_role = WsRole::parse(&e.value()),
                                for r in [WsRole::Member, WsRole::Guest, WsRole::Admin] { option { key: "{r.as_str()}", value: r.as_str(), selected: v.workspace_role.unwrap_or(WsRole::Member) == r, "{r.label()}" } }
                            }
                        }
                    }
                }
            }
            label { class: "check-line",
                input { r#type: "checkbox", checked: v.sso_only, disabled: !v.enabled, onchange: move |e| c.write().sso_only = e.checked() }
                span { strong { "Chỉ cho đăng nhập bằng SSO" } span { class: "muted", "Tắt đăng nhập bằng mật khẩu cho mọi người, trừ quản trị hệ thống để phòng khi SSO gặp sự cố. Hãy thử đăng nhập SSO thành công trước khi bật." } }
            }
            if let Some(r) = result() { p { class: if r.ok { "notice good" } else { "notice bad" }, role: "status", "{r.message}" } }
            div { class: "form-actions",
                Submit { busy: busy() == "save", disabled: !busy().is_empty(), "Lưu cấu hình SSO" }
                Button { r#type: "button", variant: ButtonVariant::Outline, disabled: !busy().is_empty(),
                    onclick: move |_| async move {
                        busy.set("test");
                        let r = api::post("/admin/sso/test", &input()).await;
                        result.set(Some(r.unwrap_or_else(|m| LlmTest { ok: false, message: m })));
                        busy.set("");
                    },
                    if busy() == "test" { "Đang kiểm tra" } else { "Kiểm tra nhà cung cấp" }
                }
            }
        }
    }
}
