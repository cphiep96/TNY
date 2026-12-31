//! Thành phần giao diện nhỏ dùng lại ở mọi màn hình.

use crate::{
    components::{
        alert_dialog::*,
        button::{Button, ButtonSize, ButtonVariant},
    },
    time::{self, Due},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use pulldown_cmark::{CowStr, Event as Md, Options, Parser, Tag, TagEnd, html};
use tny_shared::*;
use wasm_bindgen::JsCast;

fn initials(name: &str) -> String {
    // Tên Việt gọi theo chữ cuối: "Nguyễn Văn An" → "NA".
    let mut w = name.split_whitespace();
    let first = w.next().and_then(|s| s.chars().next());
    let last = w.next_back().and_then(|s| s.chars().next());
    first.into_iter().chain(last).flat_map(char::to_uppercase).collect()
}

/// Ảnh đại diện chữ cái. `size`: "sm" (24px), "md" (32px), "lg" (56px).
#[component]
pub fn Avatar(user: User, #[props(default = "sm")] size: &'static str) -> Element {
    rsx! {
        span { class: "avatar avatar-{size} hue-{user.color}", title: "{user.name}", aria_label: "{user.name}", {initials(&user.name)} }
    }
}

#[component]
pub fn Avatars(users: Vec<User>, #[props(default = 4)] max: usize) -> Element {
    let more = users.len().saturating_sub(max);
    rsx! {
        span { class: "avatars",
            for u in users.iter().take(max) {
                Avatar { key: "{u.id}", user: u.clone() }
            }
            if more > 0 {
                span { class: "avatar avatar-sm avatar-more", title: "{more} người nữa", "+{more}" }
            }
        }
    }
}

#[component]
pub fn LabelChip(label: Label) -> Element {
    let name = if label.name.is_empty() { color_name(&label.color) } else { &label.name };
    rsx! {
        span { class: "chip hue-{label.color}", "{name}" }
    }
}

pub fn color_name(c: &str) -> &'static str {
    LABEL_COLORS.iter().find(|(k, _)| *k == c).map_or("Xám", |(_, n)| n)
}

#[component]
pub fn DueBadge(due: String, done: bool) -> Element {
    let (class, hint) = match time::due_state(&due, done) {
        Due::Done => ("due due-done", "Đã hoàn thành"),
        Due::Overdue => ("due due-over", "Đã quá hạn"),
        Due::Soon => ("due due-soon", "Sắp đến hạn"),
        Due::Later => ("due", "Hạn chót"),
    };
    rsx! {
        span { class, title: "{hint}",
            if done {
                lucide::CircleCheck { size: "14px" }
            } else {
                lucide::Clock { size: "14px" }
            }
            {time::short(&due)}
        }
    }
}

/// Bảng chọn màu nhãn / avatar.
#[component]
pub fn ColorPicker(value: String, onpick: EventHandler<String>) -> Element {
    rsx! {
        div { class: "swatches", role: "radiogroup", aria_label: "Màu",
            for (k , name) in LABEL_COLORS.iter().copied() {
                button {
                    key: "{k}",
                    r#type: "button",
                    class: "swatch hue-{k}",
                    role: "radio",
                    aria_checked: k == value,
                    aria_label: name,
                    title: name,
                    onclick: move |_| onpick.call(k.to_owned()),
                    if k == value {
                        lucide::Check { size: "16px" }
                    }
                }
            }
        }
    }
}

/// Tên trang trên thẻ trình duyệt, kèm tên tổ chức.
#[component]
pub fn PageTitle(text: String) -> Element {
    let site = crate::state::use_store().site;
    let name = site.read().as_ref().map_or("TNY".to_owned(), |s| s.brand.name.clone());
    rsx! {
        document::Title { "{text} · {name}" }
    }
}

/// Logo và tên tổ chức. Bản logo cho nền tối được đổi bằng CSS theo giao diện và kiểu thanh trên.
#[component]
pub fn BrandMark() -> Element {
    let site = crate::state::use_store().site;
    let b = site.read().as_ref().map(|s| s.brand.clone()).unwrap_or_default();
    let light = b.image(BrandImage::Logo);
    let dark = b.image(BrandImage::LogoDark);
    rsx! {
        span { class: if dark.is_some() { "mark two" } else { "mark" },
            img { class: "logo on-light", src: light.unwrap_or("/favicon.svg".into()), alt: if b.hide_name { "{b.name}" } }
            if let Some(d) = &dark { img { class: "logo on-dark", src: "{d}", alt: "" } }
            if !b.hide_name { span { class: "brand-name truncate", "{b.name}" } }
        }
    }
}

/// Lớp CSS và kiểu cho nền một bảng: tên có sẵn, màu `#rrggbb`, hoặc ảnh `img:<phiên bản>`.
pub fn board_bg(id: &str, bg: &str) -> (String, String) {
    if let Some(v) = bg.strip_prefix("img:") {
        ("has-img".into(), format!("--board:#2f3a3f;--board-ink:#fff;--board-img:url(/api/boards/{id}/background?v={v})"))
    } else if let Some((key, _, color)) = bg.strip_prefix("pic:").and_then(wallpaper) {
        ("has-img".into(), format!("--board:{color};--board-ink:#fff;--board-img:url(/bg/{key}.webp);--board-thumb:url(/bg/{key}-s.webp)"))
    } else if is_hex_color(bg) {
        (String::new(), format!("--board:{bg};--board-ink:{}", ink_on(bg)))
    } else {
        (format!("bg-{bg}"), String::new())
    }
}

/// Thư viện hình nền có sẵn. `value` là mã đang chọn.
#[component]
pub fn Wallpapers(value: String, onpick: EventHandler<String>) -> Element {
    rsx! {
        div { class: "papers", role: "radiogroup", aria_label: "Thư viện hình nền",
            for (key , name , _) in WALLPAPERS.iter().copied() {
                button { key: "{key}", r#type: "button", class: "paper", role: "radio", aria_checked: value == key, title: "{name}", onclick: move |_| onpick.call(key.to_owned()),
                    img { src: "/bg/{key}-s.webp", alt: "", loading: "lazy", draggable: false }
                    span { "{name}" }
                }
            }
        }
    }
}

/// Ô màu nhỏ đại diện cho một bảng.
#[component]
pub fn BoardDot(id: String, background: String, #[props(default)] name: String) -> Element {
    let (class, style) = board_bg(&id, &background);
    // Chữ cái đầu chỉ hiện khi thanh bên thu gọn.
    let letters = initials(&name);
    rsx! {
        span { class: "side-dot {class}", style, "data-letters": "{letters}" }
    }
}

/// Hàng thẻ mục của một trang. Mỗi mục có địa chỉ riêng nên gửi liên kết và bấm Quay lại đều đúng.
#[component]
pub fn Tabs(current: String, items: Vec<(&'static str, &'static str)>, onpick: EventHandler<String>) -> Element {
    rsx! {
        nav { class: "tabs", aria_label: "Các mục",
            for (k , name) in items { button { key: "{k}", r#type: "button", aria_current: if current == k { "page" }, onclick: move |_| onpick.call(k.to_owned()), "{name}" } }
        }
    }
}

/// Trạng thái trống: nói rõ màn hình này dùng để làm gì và việc nên làm tiếp.
#[component]
pub fn Empty(title: String, #[props(default)] hint: String, children: Element) -> Element {
    rsx! {
        div { class: "empty",
            p { class: "empty-title", "{title}" }
            if !hint.is_empty() {
                p { class: "empty-hint", "{hint}" }
            }
            {children}
        }
    }
}

#[component]
pub fn LoadError(message: String, onretry: EventHandler<()>) -> Element {
    rsx! {
        div { class: "empty", role: "alert",
            p { class: "empty-title", "Không tải được dữ liệu" }
            p { class: "empty-hint", "{message}" }
            Button { variant: ButtonVariant::Outline, onclick: move |_| onretry.call(()), "Thử lại" }
        }
    }
}

/// Nút chỉ có biểu tượng, luôn kèm nhãn cho trình đọc màn hình.
#[component]
pub fn IconButton(label: String, onclick: EventHandler<MouseEvent>, #[props(default)] class: String, #[props(default)] disabled: bool, children: Element) -> Element {
    rsx! {
        button { r#type: "button", class: "icon-btn {class}", title: "{label}", aria_label: "{label}", disabled, onclick: move |e| onclick.call(e), {children} }
    }
}

static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// Cho phép nội dung trong [`Pop`] tự đóng: `use_context::<PopCtl>().close()`.
#[derive(Clone, PartialEq)]
pub struct PopCtl {
    id: String,
}

fn popover_call(id: &str, method: &str) {
    if let Some(el) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.get_element_by_id(id))
        && let Ok(f) = js_sys::Reflect::get(&el, &method.into())
        && let Ok(f) = f.dyn_into::<js_sys::Function>()
    {
        let _ = f.call0(&el);
    }
}

impl PopCtl {
    pub fn close(&self) {
        popover_call(&self.id, "hidePopover");
    }
}

/// Nút mở bảng nổi. Dùng Popover API của trình duyệt: nằm trên cùng (không bị cắt trong vùng cuộn),
/// tự đóng khi bấm ra ngoài hoặc nhấn Esc. Nội dung chỉ được dựng khi mở nên luôn bắt đầu mới.
///
/// `trigger` là nội dung nút; `class` là lớp CSS của nút; `title` là tiêu đề bảng nổi (có thể để trống).
#[component]
pub fn Pop(
    trigger: Element,
    #[props(default = "btn-ghost".to_owned())] class: String,
    /// Nhãn cho nút khi nút chỉ có biểu tượng.
    #[props(default)]
    label: String,
    #[props(default)] title: String,
    /// "sm" (220px), "md" (320px), "lg" (420px).
    #[props(default = "md")]
    width: &'static str,
    #[props(default)] disabled: bool,
    children: Element,
) -> Element {
    let ctl = use_context_provider(|| PopCtl { id: format!("pop-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) });
    let mut open = use_signal(|| false);
    let id = ctl.id.clone();
    let on_toggle = {
        let id = id.clone();
        move |_| {
            let is = web_sys::window()
                .and_then(|w| w.document())
                .and_then(|d| d.get_element_by_id(&id))
                .is_some_and(|e| e.matches(":popover-open").unwrap_or(false));
            open.set(is);
        }
    };
    rsx! {
        button {
            r#type: "button",
            class: "{class}",
            disabled,
            title: if !label.is_empty() { "{label}" },
            aria_label: if !label.is_empty() { "{label}" },
            aria_haspopup: "dialog",
            aria_expanded: open(),
            "popovertarget": "{id}",
            onclick: move |e| e.stop_propagation(),
            {trigger}
        }
        div {
            id: "{id}",
            class: "pop pop-{width}",
            "popover": "auto",
            role: "dialog",
            aria_label: if title.is_empty() { "{label}" } else { "{title}" },
            ontoggle: on_toggle,
            onclick: move |e| e.stop_propagation(),
            if open() {
                if !title.is_empty() {
                    header { class: "pop-head",
                        h3 { "{title}" }
                        IconButton { label: "Đóng", onclick: move |_| ctl.close(), lucide::X { size: "16px" } }
                    }
                }
                div { class: "pop-body", {children} }
            }
        }
    }
}

/// Một dòng trong menu; tự đóng bảng nổi chứa nó sau khi bấm.
#[component]
pub fn MenuItem(onclick: EventHandler<()>, #[props(default)] danger: bool, #[props(default)] disabled: bool, #[props(default)] keep_open: bool, children: Element) -> Element {
    let ctl = try_use_context::<PopCtl>();
    rsx! {
        button {
            r#type: "button",
            class: if danger { "menu-item danger" } else { "menu-item" },
            disabled,
            onclick: move |_| {
                if !keep_open && let Some(c) = &ctl {
                    c.close();
                }
                onclick.call(());
            },
            {children}
        }
    }
}

/// Hộp xác nhận cho việc không hoàn tác được. `open` do nơi gọi giữ.
#[component]
pub fn Confirm(open: Signal<bool>, title: String, body: String, action: String, onconfirm: EventHandler<()>) -> Element {
    rsx! {
        AlertDialog { open: open(), on_open_change: move |v| open.set(v),
            AlertDialogTitle { "{title}" }
            AlertDialogDescription { "{body}" }
            AlertDialogActions {
                AlertDialogCancel { "Hủy" }
                AlertDialogAction { on_click: move |_| onconfirm.call(()), "{action}" }
            }
        }
    }
}

/// Nút chính kèm trạng thái đang xử lý.
#[component]
pub fn Submit(busy: bool, #[props(default)] disabled: bool, children: Element) -> Element {
    rsx! {
        Button { r#type: "submit", size: ButtonSize::Default, disabled: busy || disabled, aria_busy: busy,
            if busy {
                span { class: "spin", lucide::LoaderCircle { size: "16px" } }
            }
            {children}
        }
    }
}

fn safe_url(u: &str) -> bool {
    let l = u.trim().to_ascii_lowercase();
    l.starts_with("https://") || l.starts_with("http://") || l.starts_with("mailto:") || (l.starts_with('/') && !l.starts_with("//"))
}

/// Chuyển Markdown thành HTML an toàn: thẻ HTML thô hiện thành chữ, chỉ nhận liên kết http(s)/mailto/nội bộ,
/// ảnh bên ngoài đổi thành liên kết.
pub fn markdown_html(src: &str) -> String {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut depth: Vec<bool> = vec![];
    let events = Parser::new_ext(src, opts).map(move |e| match e {
        Md::Html(t) | Md::InlineHtml(t) => Md::Text(t),
        Md::Start(Tag::Link { dest_url, title, link_type, id }) => {
            let dest_url = if safe_url(&dest_url) { dest_url } else { CowStr::Borrowed("#") };
            Md::Start(Tag::Link { dest_url, title, link_type, id })
        }
        Md::Start(Tag::Image { dest_url, title, link_type, id }) => {
            let internal = dest_url.starts_with("/api/files/");
            depth.push(internal);
            if internal {
                Md::Start(Tag::Image { dest_url, title, link_type, id })
            } else {
                let dest_url = if safe_url(&dest_url) { dest_url } else { CowStr::Borrowed("#") };
                Md::Start(Tag::Link { dest_url, title, link_type, id })
            }
        }
        Md::End(TagEnd::Image) => {
            if depth.pop().unwrap_or(false) {
                Md::End(TagEnd::Image)
            } else {
                Md::End(TagEnd::Link)
            }
        }
        Md::SoftBreak => Md::HardBreak,
        e => e,
    });
    let mut out = String::new();
    html::push_html(&mut out, events);
    out.replace("<a href=", "<a target=\"_blank\" rel=\"noopener noreferrer\" href=")
}

#[component]
pub fn Markdown(text: String) -> Element {
    let html = use_memo(use_reactive!(|text| markdown_html(&text)));
    rsx! {
        div { class: "md", dangerous_inner_html: "{html}" }
    }
}

/// Chép vào bộ nhớ tạm. Clipboard API chỉ có trên HTTPS và localhost, nên khi mở bằng `http://`
/// qua mạng nội bộ thì dùng cách cũ với một ô nhập tạm.
/// Đọc và ghi lựa chọn giao diện của riêng người dùng trên trình duyệt này.
pub fn pref(key: &str) -> Option<String> {
    web_sys::window()?.local_storage().ok()??.get_item(key).ok()?
}
pub fn set_pref(key: &str, value: &str) {
    if let Some(Ok(Some(s))) = web_sys::window().map(|w| w.local_storage()) {
        let _ = s.set_item(key, value);
    }
}

pub fn copy_text(s: &str) {
    let js = "if (navigator.clipboard) { navigator.clipboard.writeText(t).catch(function () {}); return; } \
              var back = document.activeElement, a = document.createElement('textarea'); \
              a.value = t; a.style.cssText = 'position:fixed;opacity:0'; document.body.appendChild(a); \
              a.select(); document.execCommand('copy'); a.remove(); if (back) back.focus();";
    let _ = js_sys::Function::new_with_args("t", js).call1(&wasm_bindgen::JsValue::NULL, &s.into());
}

/// Giao diện sáng/tối, nhớ trong trình duyệt. `None` là theo hệ thống.
pub fn theme() -> Option<String> {
    web_sys::window()?.local_storage().ok()??.get_item("theme").ok()?
}

pub fn apply_theme(choice: Option<&str>) {
    let Some(w) = web_sys::window() else { return };
    if let Ok(Some(s)) = w.local_storage() {
        let _ = match choice {
            Some(c) => s.set_item("theme", c),
            None => s.remove_item("theme"),
        };
    }
    let system = w.match_media("(prefers-color-scheme: dark)").ok().flatten().is_some_and(|m| m.matches());
    // Tổ chức có thể đặt giao diện mặc định cho người chưa chọn.
    let default = w.document().and_then(|d| d.document_element()).and_then(|r| r.get_attribute("data-default-theme"));
    let t = choice.or(default.as_deref()).unwrap_or(if system { "dark" } else { "light" });
    if let Some(root) = w.document().and_then(|d| d.document_element()) {
        let _ = root.set_attribute("data-theme", t);
    }
}
