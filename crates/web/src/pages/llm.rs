use crate::{
    api,
    components::button::{Button, ButtonVariant},
    state::{use_loaded, use_store},
    ui::{LoadError, Submit},
};
use dioxus::prelude::*;
use tny_shared::*;

/// (tên, giao thức, base URL, ví dụ tên mô hình)
const PRESETS: &[(&str, LlmProtocol, &str, &str)] = &[
    ("Anthropic", LlmProtocol::Anthropic, "", "claude-opus-5-6"),
    ("OpenAI", LlmProtocol::Openai, "https://api.openai.com/v1", ""),
    ("OpenRouter", LlmProtocol::Openai, "https://openrouter.ai/api/v1", ""),
    ("Google Gemini", LlmProtocol::Openai, "https://generativelanguage.googleapis.com/v1beta/openai", ""),
    ("Ollama (máy nội bộ)", LlmProtocol::Openai, "http://localhost:11434/v1", ""),
];

/// Cấu hình nhà cung cấp, địa chỉ, khóa và mô hình cho trợ lý AI.
#[component]
pub fn LlmSettings() -> Element {
    let status = use_loaded::<LlmStatus>("/admin/llm".into());
    let data = status.data.read().clone();
    rsx! {
        section { class: "section", header { h2 { "Mô hình AI" } }
            match data {
                None => match (status.error)() {
                    Some(m) => rsx! { LoadError { message: m, onretry: move |_| status.reload() } },
                    None => rsx! { div { class: "skel", style: "height: 220px" } },
                },
                // Lưu xong thì dựng lại biểu mẫu từ cấu hình mới.
                Some(s) => rsx! { for s in [s] { LlmForm { key: "{s:?}", status: s, onsaved: move |_| status.reload() } } },
            }
        }
    }
}

#[component]
fn LlmForm(status: LlmStatus, onsaved: EventHandler<()>) -> Element {
    let store = use_store();
    let cfg = status.config.clone();
    let mut protocol = use_signal(|| cfg.protocol);
    let mut url = use_signal(|| cfg.base_url.clone());
    let mut model = use_signal(|| cfg.model.clone());
    let mut key = use_signal(String::new);
    let mut busy = use_signal(|| "");
    let mut result = use_signal(|| None::<LlmTest>);
    // Ô khóa để trống nghĩa là giữ khóa đang có.
    let input = move || LlmConfig {
        protocol: protocol(),
        base_url: url.read().trim().to_owned(),
        model: model.read().trim().to_owned(),
        api_key: Some(key.read().trim().to_owned()).filter(|k| !k.is_empty()),
    };
    let same_place = protocol() == cfg.protocol && url.read().trim().trim_end_matches('/') == cfg.base_url;
    let hint = match &status.key_hint {
        Some(h) if same_place => format!("Đang dùng khóa kết thúc bằng …{h}. Để trống để giữ nguyên."),
        Some(_) => "Bạn đã đổi địa chỉ dịch vụ nên cần nhập khóa của nơi mới.".to_owned(),
        None if protocol() == LlmProtocol::Openai => "Để trống nếu máy chủ mô hình không cần khóa.".to_owned(),
        None => "Lấy khóa tại platform.claude.com.".to_owned(),
    };
    let done = move |r: api::Res<LlmStatus>, text: &'static str| async move {
        busy.set("");
        match r {
            Ok(_) => {
                store.load_me().await;
                store.success(text);
                onsaved.call(());
            }
            Err(m) => result.set(Some(LlmTest { ok: false, message: m })),
        }
    };
    rsx! {
        form { class: "panel stack",
            onsubmit: move |e| async move {
                e.prevent_default();
                busy.set("save");
                let r = api::put("/admin/llm", &input()).await;
                done(r, "Đã lưu mô hình AI").await;
            },
            p { class: "muted",
                if !status.enabled { "Trợ lý AI đang tắt. Điền thông tin bên dưới để bật." }
                else if status.saved { "Trợ lý AI đang bật, dùng cấu hình lưu tại đây. Thay đổi có hiệu lực ngay." }
                else { "Trợ lý AI đang bật theo biến môi trường trên máy chủ. Lưu tại đây sẽ thay thế cấu hình đó." }
            }
            div { class: "field",
                span { class: "label", "Điền nhanh" }
                div { class: "presets",
                    for (name , p , u , m) in PRESETS.iter().copied() {
                        button { key: "{name}", r#type: "button", class: "btn-line",
                            onclick: move |_| { protocol.set(p); url.set(u.into()); model.set(m.into()); result.set(None); },
                            "{name}"
                        }
                    }
                }
            }
            div { class: "two",
                div { class: "field", label { r#for: "llm-p", "Giao thức" }
                    select { id: "llm-p", class: "select", onchange: move |e| if let Some(p) = LlmProtocol::parse(&e.value()) { protocol.set(p) },
                        for p in LlmProtocol::ALL.iter().copied() { option { key: "{p.as_str()}", value: p.as_str(), selected: p == protocol(), "{p.label()}" } }
                    }
                }
                div { class: "field", label { r#for: "llm-m", "Model" }
                    input { id: "llm-m", class: "input", required: true, autocomplete: "off", spellcheck: false, placeholder: "Tên mô hình đúng như nhà cung cấp ghi", value: "{model}", oninput: move |e| model.set(e.value()) }
                }
            }
            div { class: "field", label { r#for: "llm-u", "Base URL" }
                input { id: "llm-u", class: "input", r#type: "url", autocomplete: "off", required: protocol() == LlmProtocol::Openai, value: "{url}", oninput: move |e| url.set(e.value()),
                    placeholder: if protocol() == LlmProtocol::Openai { "https://may-chu-cua-ban/v1" } else { "https://api.anthropic.com" } }
                span { class: "hint", if protocol() == LlmProtocol::Openai { "Địa chỉ phần gốc, thường kết thúc bằng /v1." } else { "Để trống để gọi thẳng Anthropic. Điền khi dùng cổng trung gian của công ty." } }
            }
            div { class: "field", label { r#for: "llm-k", "API key" }
                input { id: "llm-k", class: "input", r#type: "password", autocomplete: "off", value: "{key}", oninput: move |e| key.set(e.value()) }
                span { class: "hint", "{hint}" }
            }
            if let Some(r) = result() { p { class: if r.ok { "notice good" } else { "notice bad" }, role: "status", "{r.message}" } }
            div { class: "form-actions",
                Submit { busy: busy() == "save", disabled: !busy().is_empty(), "Lưu mô hình" }
                Button { r#type: "button", variant: ButtonVariant::Outline, disabled: !busy().is_empty(),
                    onclick: move |_| async move {
                        busy.set("test");
                        result.set(None);
                        let r = api::post("/admin/llm/test", &input()).await;
                        result.set(Some(r.unwrap_or_else(|m| LlmTest { ok: false, message: m })));
                        busy.set("");
                    },
                    if busy() == "test" { "Đang gọi thử mô hình" } else { "Thử kết nối" }
                }
                if status.saved {
                    Button { r#type: "button", variant: ButtonVariant::Ghost, disabled: !busy().is_empty(),
                        onclick: move |_| async move { busy.set("reset"); let r = api::delete("/admin/llm").await; done(r, "Đã xóa cấu hình mô hình AI").await; },
                        "Xóa cấu hình này"
                    }
                }
            }
            p { class: "muted", "Nội dung bảng được gửi tới dịch vụ này khi mọi người dùng trợ lý. Khóa được lưu trên máy chủ và không bao giờ hiện lại. Trợ lý cần mô hình biết gọi công cụ (tool calling)." }
        }
    }
}
