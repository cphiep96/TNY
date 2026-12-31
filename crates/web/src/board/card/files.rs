//! Tệp đính kèm và liên kết.

use super::{props::set_cover, put, use_card};
use crate::{
    time,
    ui::{IconButton, Pop, PopCtl, Submit},
};
use dioxus::prelude::*;
use dioxus::web::WebFileExt;
use dioxus_icons::lucide;
use tny_shared::*;

fn size_text(n: i64) -> String {
    match n {
        ..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{} KB", n / 1024),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.0).replace('.', ","),
    }
}

#[component]
pub fn Files(items: Vec<Attachment>, cover: Option<String>, can_edit: bool) -> Element {
    let cc = use_card();
    let uploads = cc.uploads.read().clone();
    // Đổi khóa để ô chọn tệp được dựng lại, nhờ vậy chọn lại đúng tệp cũ vẫn có tác dụng.
    let mut round = use_signal(|| 0);
    if !can_edit && items.is_empty() {
        return rsx! {};
    }
    rsx! {
        section { class: "cd-sec",
            div { class: "cd-sec-head",
                h3 { "Tệp đính kèm" }
                span { class: "grow" }
                if can_edit {
                    Pop { title: "Thêm liên kết", trigger: rsx! { lucide::Link { size: "16px" } "Thêm liên kết" }, LinkForm {} }
                    for r in [round()] {
                        label { key: "{r}", class: "btn-ghost cd-file",
                            input {
                                r#type: "file", class: "sr", multiple: true,
                                onchange: move |e| {
                                    cc.upload(e.files().iter().filter_map(|f| f.get_web_file()).collect());
                                    round += 1;
                                },
                            }
                            lucide::Upload { size: "16px" }
                            "Tải tệp lên"
                        }
                    }
                }
            }
            if can_edit && items.is_empty() && uploads.is_empty() {
                p { class: "cd-hint", "Kéo thả tệp vào thẻ, hoặc dán ảnh bằng Ctrl+V. Mỗi tệp tối đa 25 MB." }
            }
            ul { class: "cd-files",
                for (n , name) in uploads {
                    li { key: "up-{n}", class: "cd-att", role: "status",
                        span { class: "cd-att-pic", span { class: "spin", lucide::LoaderCircle { size: "18px" } } }
                        div { class: "cd-att-text", span { class: "truncate", "{name}" } span { class: "cd-hint", "Đang tải lên" } }
                    }
                }
                for a in items {
                    Row { key: "{a.id}", is_cover: cover.as_ref().is_some_and(|c| c.strip_prefix("att:") == Some(&a.id)), item: a, can_edit }
                }
            }
        }
    }
}

#[component]
fn Row(item: Attachment, is_cover: bool, can_edit: bool) -> Element {
    let cc = use_card();
    let image = item.is_image();
    let (id, id2, name) = (item.id.clone(), item.id.clone(), item.name.clone());
    // Tệp không phải ảnh luôn được máy chủ trả về dạng tải xuống, nên chỉ ảnh và liên kết mới mở ở thẻ mới.
    let blank = image || item.is_link;
    rsx! {
        li { class: "cd-att",
            a {
                class: "cd-att-pic", href: "{item.url}", target: if blank { "_blank" }, rel: "noopener noreferrer", tabindex: "-1", aria_hidden: true,
                if image {
                    img { src: "{item.url}", alt: "", loading: "lazy" }
                } else if item.is_link {
                    lucide::Link { size: "18px" }
                } else {
                    lucide::FileText { size: "18px" }
                }
            }
            div { class: "cd-att-text",
                a { class: "truncate", href: "{item.url}", target: if blank { "_blank" }, rel: "noopener noreferrer", title: "{item.name}", "{item.name}" }
                span { class: "cd-hint num", title: time::full(item.created_at),
                    if !item.is_link { "{size_text(item.size)}, " }
                    "thêm {time::ago(item.created_at)}"
                    if is_cover { ", đang làm ảnh bìa" }
                }
            }
            if image && can_edit {
                button {
                    r#type: "button", class: "icon-btn", aria_pressed: is_cover,
                    title: if is_cover { "Bỏ ảnh bìa" } else { "Dùng làm ảnh bìa" }, aria_label: "Dùng {item.name} làm ảnh bìa",
                    onclick: move |_| set_cover(cc, (!is_cover).then(|| format!("att:{id}"))),
                    lucide::Image { size: "16px" }
                }
            }
            if !item.is_link {
                a { class: "icon-btn", href: "{item.url}", download: "{item.name}", title: "Tải xuống", aria_label: "Tải xuống {item.name}", lucide::Download { size: "16px" } }
            }
            if can_edit {
                IconButton {
                    label: "Xóa {item.name}",
                    onclick: move |_| cc.confirm(
                        if item.is_link { "Xóa liên kết này?" } else { "Xóa tệp này?" },
                        format!("“{name}” sẽ bị xóa khỏi thẻ và không khôi phục được."),
                        if item.is_link { "Xóa liên kết" } else { "Xóa tệp" },
                        Cmd::DeleteAttachment { id: id2.clone() },
                    ),
                    lucide::Trash2 { size: "16px" }
                }
            }
        }
    }
}

#[component]
fn LinkForm() -> Element {
    let cc = use_card();
    let pop = use_context::<PopCtl>();
    let mut url = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| false);
    rsx! {
        form {
            class: "stack", novalidate: true,
            onsubmit: move |e| {
                e.prevent_default();
                let mut u = url.peek().trim().to_owned();
                // Người dùng hay dán "vidu.vn/trang": tự thêm https://.
                if !u.contains("://") {
                    u = format!("https://{u}");
                }
                let ok = (u.starts_with("https://") || u.starts_with("http://")) && !u.contains(char::is_whitespace) && u.contains('.');
                error.set(!ok);
                if !ok {
                    return;
                }
                busy.set(true);
                let (cmd, pop) = (Cmd::AddLink { card_id: cc.id(), url: u, name: name.peek().trim().to_owned() }, pop.clone());
                dioxus::core::spawn_forever(async move {
                    let ok = cc.exec(cmd).await.is_some();
                    if put(busy, false) && ok {
                        pop.close();
                    }
                });
            },
            div { class: "field",
                label { r#for: "cd-link-url", "Địa chỉ" }
                input {
                    id: "cd-link-url", class: "input", r#type: "url", inputmode: "url", placeholder: "https://…", maxlength: 2000, aria_invalid: error(), value: "{url}",
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    oninput: move |e| { url.set(e.value()); error.set(false); },
                }
                if error() { p { class: "cd-bad", role: "alert", "Địa chỉ chưa đúng. Hãy dán cả liên kết, ví dụ https://vidu.vn/tai-lieu." } }
            }
            div { class: "field",
                label { r#for: "cd-link-name", "Tên hiển thị" }
                input { id: "cd-link-name", class: "input", maxlength: 200, placeholder: "Để trống sẽ hiện địa chỉ", value: "{name}", oninput: move |e| name.set(e.value()) }
            }
            Submit { busy: busy(), disabled: url.read().trim().is_empty(), "Thêm liên kết" }
        }
    }
}
