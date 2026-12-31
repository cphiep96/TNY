use crate::{
    api,
    components::button::{Button, ButtonVariant},
    state::use_store,
    ui::{Pop, PopCtl, Submit, Wallpapers},
};
use dioxus::prelude::*;
use dioxus::web::WebFileExt;
use dioxus_icons::lucide;
use tny_shared::*;

const ACCENTS: [&str; 10] = ["#0c6b62", "#1d5fa8", "#4338a8", "#7a3b9c", "#b3265e", "#b3261e", "#c2560c", "#8a6500", "#2f7a34", "#37424a"];

fn reload() {
    if let Some(w) = web_sys::window() {
        let _ = w.location().reload();
    }
}

/// Logo, màu, kiểu dáng và ảnh nền của tổ chức.
#[component]
pub fn BrandSettings() -> Element {
    let mut store = use_store();
    let saved = store.site.read().as_ref().map(|s| s.brand.clone()).unwrap_or_default();
    let mut b = use_signal(|| saved.clone());
    let mut busy = use_signal(|| false);
    let v = b.read().clone();
    let shown = if v.accent.is_empty() { "#0c6b62".to_owned() } else { v.accent.clone() };
    let mut set_images = move |new: Brand| {
        b.write().images = new.images.clone();
        if let Some(s) = store.site.write().as_mut() {
            s.brand.images = new.images;
        }
    };
    rsx! {
        section { class: "section", header { h2 { "Thương hiệu" } }
            div { class: "panel stack",
                p { class: "muted", "Áp dụng cho mọi người trong tổ chức này, kể cả trang đăng nhập." }
                form { class: "stack",
                    onsubmit: move |e| async move {
                        e.prevent_default();
                        busy.set(true);
                        let body = b.peek().clone();
                        match api::put::<_, Brand>("/admin/brand", &body).await {
                            // Tải lại để mọi phần của trang nhận kiểu mới từ máy chủ.
                            Ok(_) => reload(),
                            Err(m) => { store.error(m); busy.set(false); }
                        }
                    },
                    div { class: "field", label { r#for: "br-name", "Tên hiển thị" }
                        input { id: "br-name", class: "input", required: true, maxlength: 60, value: "{v.name}", oninput: move |e| b.write().name = e.value() }
                    }
                    label { class: "check-line",
                        input { r#type: "checkbox", checked: v.hide_name, onchange: move |e| b.write().hide_name = e.checked() }
                        span { "Ẩn tên cạnh logo" span { class: "muted", "Dùng khi logo đã có sẵn chữ." } }
                    }
                    div { class: "field", span { class: "label", "Màu thương hiệu" }
                        div { class: "row wrap",
                            for a in ACCENTS {
                                button { key: "{a}", r#type: "button", class: "accent-dot", style: "background: {a}", aria_label: "Màu {a}", aria_pressed: shown == a, onclick: move |_| b.write().accent = a.to_owned() }
                            }
                            input { r#type: "color", class: "accent-any", aria_label: "Chọn màu khác", title: "Chọn màu khác", value: "{shown}", oninput: move |e| b.write().accent = e.value() }
                            code { "{shown}" }
                        }
                        span { class: "hint", "Sắc độ được tự chỉnh để chữ luôn đọc rõ ở cả giao diện sáng và tối." }
                    }
                    div { class: "two",
                        Choice { label: "Thanh trên", value: v.topbar.as_str(), options: TopbarStyle::ALL.iter().map(|x| (x.as_str(), x.label())).collect::<Vec<_>>(), onpick: move |s: String| if let Some(x) = TopbarStyle::parse(&s) { b.write().topbar = x } }
                        Choice { label: "Góc", value: v.corners.as_str(), options: Corners::ALL.iter().map(|x| (x.as_str(), x.label())).collect::<Vec<_>>(), onpick: move |s: String| if let Some(x) = Corners::parse(&s) { b.write().corners = x } }
                    }
                    Choice { label: "Giao diện mặc định", value: v.theme.as_str(), options: ThemeDefault::ALL.iter().map(|x| (x.as_str(), x.label())).collect::<Vec<_>>(), onpick: move |s: String| if let Some(x) = ThemeDefault::parse(&s) { b.write().theme = x } }
                    Preview { brand: v.clone() }
                    div { class: "field", label { r#for: "br-text", "Lời chào ở trang đăng nhập" }
                        textarea { id: "br-text", class: "input", rows: 2, maxlength: 300, placeholder: "Ví dụ: Cổng công việc nội bộ của Công ty ABC", value: "{v.login_text}", oninput: move |e| b.write().login_text = e.value() }
                    }
                    div { Submit { busy: busy(), "Lưu và áp dụng" } }
                }
            }
            div { class: "panel stack",
                h3 { "Logo và ảnh nền" }
                p { class: "muted", "Ảnh được lưu ngay khi tải lên. Tải lại trang để thấy trên mọi màn hình." }
                div { class: "brand-images",
                    for k in BrandImage::ALL.iter().copied() {
                        ImageSlot { key: "{k.as_str()}", kind: k, url: v.image(k), ondone: move |n| set_images(n) }
                    }
                }
            }
        }
    }
}

#[component]
fn Choice(label: String, value: String, options: Vec<(&'static str, &'static str)>, onpick: EventHandler<String>) -> Element {
    rsx! {
        div { class: "field", span { class: "label", "{label}" }
            div { class: "seg", role: "group", aria_label: "{label}", style: "margin: 0",
                for (k , name) in options { button { key: "{k}", r#type: "button", aria_pressed: value == k, onclick: move |_| onpick.call(k.to_owned()), "{name}" } }
            }
        }
    }
}

/// Khung xem trước dùng đúng CSS mà máy chủ sẽ chèn, giới hạn trong hai ô sáng và tối.
#[component]
fn Preview(brand: Brand) -> Element {
    let css = brand_css(&brand)
        .replace("html:root", ".bp")
        .replace(":root{", ".bp-light{")
        .replace("[data-theme=\"dark\"]{", ".bp-dark{");
    let bar = brand.topbar != TopbarStyle::Surface;
    let name = brand.name.clone();
    rsx! {
        style { dangerous_inner_html: "{css}" }
        div { class: "bp-pair", aria_hidden: true,
            for (theme , class) in [("light", "bp bp-light"), ("dark", "bp bp-dark")] {
                div { key: "{theme}", class, "data-theme": theme,
                    div { class: if bar { "bp-top bp-bar" } else { "bp-top" },
                        Logo { brand: brand.clone(), dark: bar || theme == "dark" }
                        if !brand.hide_name { strong { class: "truncate", "{name}" } }
                    }
                    div { class: "bp-body",
                        span { class: "bp-btn", "Tạo bảng" }
                        span { class: "bp-soft", "Đang chọn" }
                        span { class: "bp-link", "Liên kết" }
                    }
                }
            }
        }
    }
}

/// Logo của tổ chức; chưa tải lên thì dùng biểu tượng mặc định.
#[component]
pub fn Logo(brand: Brand, #[props(default)] dark: bool) -> Element {
    let light = brand.image(BrandImage::Logo);
    let url = if dark { brand.image(BrandImage::LogoDark).or(light) } else { light };
    rsx! {
        img { class: "logo", src: url.unwrap_or("/favicon.svg".into()), alt: "" }
    }
}

#[component]
fn ImageSlot(kind: BrandImage, url: Option<String>, ondone: EventHandler<Brand>) -> Element {
    let store = use_store();
    let mut busy = use_signal(|| false);
    let hint = match kind {
        BrandImage::Logo => "PNG hoặc SVG nền trong suốt, cao ít nhất 64 px. Cũng dùng làm biểu tượng thẻ trình duyệt.",
        BrandImage::LogoDark => "Bản màu sáng, dùng khi nền tối. Bỏ trống thì dùng logo thường.",
        BrandImage::Login => "Ảnh ngang, nên rộng từ 1920 px.",
        BrandImage::Home => "Hiện sau danh sách bảng ở trang chủ.",
    };
    let path = format!("/admin/brand/image/{}", kind.as_str());
    let path2 = path.clone();
    let id = format!("img-{}", kind.as_str());
    let logo = matches!(kind, BrandImage::Logo | BrandImage::LogoDark);
    rsx! {
        div { class: "image-slot",
            div { class: if kind == BrandImage::LogoDark { "image-box dark" } else { "image-box" }, "data-logo": logo,
                if let Some(u) = &url { img { src: "{u}", alt: "{kind.label()} hiện tại" } } else { span { class: "muted", "Chưa có ảnh" } }
            }
            strong { "{kind.label()}" }
            span { class: "muted", "{hint}" }
            div { class: "row wrap",
                label { class: "btn-line", r#for: "{id}",
                    if busy() { span { class: "spin", lucide::LoaderCircle { size: "15px" } } } else { lucide::Upload { size: "15px" } }
                    if url.is_some() { "Đổi ảnh" } else { "Tải ảnh lên" }
                }
                input { id: "{id}", class: "sr", r#type: "file", accept: if logo { "image/png,image/jpeg,image/webp,image/svg+xml" } else { "image/png,image/jpeg,image/webp" }, disabled: busy(),
                    onchange: move |e| { let path = path.clone(); async move {
                        let Some(f) = e.files().into_iter().next().and_then(|f| f.get_web_file()) else { return };
                        busy.set(true);
                        match api::send_image::<Brand>(&path, f).await { Ok(b) => ondone.call(b), Err(m) => store.error(m) }
                        busy.set(false);
                    } },
                }
                if !logo {
                    Pop { class: "btn-line", title: "Thư viện hình nền", width: "lg", trigger: rsx! { lucide::Images { size: "15px" } "Chọn có sẵn" },
                        Library { kind, current: url.clone().unwrap_or_default(), ondone }
                    }
                }
                if url.is_some() {
                    Button { r#type: "button", variant: ButtonVariant::Ghost, disabled: busy(),
                        onclick: move |_| { let path = path2.clone(); async move {
                            match api::delete::<Brand>(&path).await { Ok(b) => ondone.call(b), Err(m) => store.error(m) }
                        } },
                        "Bỏ ảnh"
                    }
                }
            }
        }
    }
}

#[component]
fn Library(kind: BrandImage, current: String, ondone: EventHandler<Brand>) -> Element {
    let store = use_store();
    let pop = use_context::<PopCtl>();
    let value = current.strip_prefix("/bg/").and_then(|c| c.strip_suffix(".webp")).unwrap_or_default().to_owned();
    rsx! {
        Wallpapers { value, onpick: move |k: String| { let pop = pop.clone(); async move {
            match api::put::<_, Brand>(&format!("/admin/brand/image/{}", kind.as_str()), &k).await {
                Ok(b) => { ondone.call(b); pop.close(); }
                Err(m) => store.error(m),
            }
        } } }
    }
}
