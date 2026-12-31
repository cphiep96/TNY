use crate::ui::{Avatars, DueBadge, LabelChip};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

/// Mặt thẻ trên bảng (phần khung và kéo thả ở `kanban/column.rs`). Nhận sẵn nhãn và thành viên để chỉ vẽ lại khi chính thẻ này đổi.
#[component]
pub fn Tile(card: Card, labels: Vec<Label>, members: Vec<User>, fields: Vec<(String, String)>, can_edit: bool, ondone: EventHandler<(String, bool)>) -> Element {
    let (id, done) = (card.id.clone(), card.done);
    rsx! {
        if let Some(c) = &card.cover {
            if let Some(att) = c.strip_prefix("att:") {
                img { class: "tile-cover", src: "/api/files/{att}", alt: "", loading: "lazy", draggable: false }
            } else {
                div { class: "tile-stripe hue-{c}" }
            }
        }
        div { class: "tile-body",
            if !labels.is_empty() {
                div { class: "tile-labels",
                    for l in labels {
                        LabelChip { key: "{l.id}", label: l }
                    }
                }
            }
            div { class: "tile-title",
                if can_edit || done {
                    button {
                        r#type: "button", class: "tick", disabled: !can_edit, role: "checkbox", aria_checked: done,
                        aria_label: "Hoàn thành {card.title}", title: if done { "Bỏ đánh dấu hoàn thành" } else { "Đánh dấu hoàn thành" },
                        onclick: move |e| { e.stop_propagation(); ondone.call((id.clone(), !done)); },
                        if done { lucide::CircleCheck { size: "18px" } } else { lucide::Circle { size: "18px" } }
                    }
                }
                // Bấm được xử lý ở <article>; nút này để bàn phím và trình đọc màn hình mở thẻ.
                // Phím cách đánh dấu hoàn thành (xem kanban/keys.rs), nên chặn cú bấm mà Firefox tạo khi nhả phím.
                button { r#type: "button", class: "tile-open", onkeyup: move |e| if can_edit && e.key() == Key::Character(" ".into()) { e.prevent_default() }, "{card.title}" }
            }
            if !fields.is_empty() {
                dl { class: "tile-fields",
                    for (k , v) in fields {
                        div { key: "{k}", dt { "{k}" } dd { "{v}" } }
                    }
                }
            }
            div { class: "tile-meta",
                if let Some(d) = &card.due { DueBadge { due: d.clone(), done } }
                if card.watching { span { title: "Bạn đang theo dõi", lucide::Eye { size: "14px" } } }
                if card.has_desc { span { title: "Có mô tả", lucide::TextAlignStart { size: "14px" } } }
                if card.checks_total > 0 {
                    span { class: if card.checks_done == card.checks_total { "num all" } else { "num" }, title: "Việc con đã xong", lucide::ListChecks { size: "14px" } "{card.checks_done}/{card.checks_total}" }
                }
                if card.comments > 0 { span { class: "num", title: "Bình luận", lucide::MessageSquare { size: "14px" } "{card.comments}" } }
                if card.attachments > 0 { span { class: "num", title: "Tệp đính kèm", lucide::Paperclip { size: "14px" } "{card.attachments}" } }
                if card.votes > 0 { span { class: "num", title: "Bình chọn", lucide::ThumbsUp { size: "14px" } "{card.votes}" } }
                if !members.is_empty() { span { class: "tile-people", Avatars { users: members } } }
            }
        }
    }
}

/// Giá trị trường tùy chỉnh để hiện trên mặt thẻ: (tên, giá trị đã định dạng).
pub fn field_text(b: &Board, c: &Card) -> Vec<(String, String)> {
    b.fields
        .iter()
        .filter_map(|f| {
            let v = &c.fields.iter().find(|v| v.field_id == f.id)?.value;
            Some((f.name.clone(), f.show(v)))
        })
        .collect()
}
