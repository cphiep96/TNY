use super::mine::HitRow;
use crate::{Route, api, state::use_loaded, ui::{BoardDot, Empty, LoadError}};
use dioxus::prelude::*;
use tny_shared::*;

#[component]
pub fn Search(q: String) -> Element {
    let r = use_loaded::<SearchResult>(format!("/search?q={}", api::enc(&q)));
    let data = r.data.read().clone();
    rsx! {
        crate::ui::PageTitle { text: "Tìm “{q}”" }
        div { class: "page page-narrow",
            header { class: "page-head", h1 { "Kết quả cho “{q}”" } }
            match data {
                None => match (r.error)() {
                    Some(m) => rsx! { LoadError { message: m, onretry: move |_| r.reload() } },
                    None => rsx! { div { class: "skel", style: "height: 200px" } },
                },
                Some(v) if v.boards.is_empty() && v.cards.is_empty() => rsx! { Empty { title: "Không tìm thấy gì", hint: "Tìm được theo tên bảng, tên thẻ, mô tả và bình luận; gõ có dấu hay không dấu đều được. Hãy thử từ khóa ngắn hơn. Thẻ đã lưu trữ không có ở đây." } },
                Some(v) => rsx! {
                    if !v.boards.is_empty() {
                        section { class: "section", header { h2 { "Bảng" } }
                            ul { class: "hits", for b in v.boards { li { key: "{b.id}", class: "hit", Link { to: Route::board(&b.id), class: "hit-main row-link", BoardDot { id: b.id.clone(), background: b.background.clone() } span { class: "hit-title", "{b.name}" } } } } }
                        }
                    }
                    if !v.cards.is_empty() {
                        section { class: "section",
                            header { h2 { "Thẻ" } span { class: "muted num", if v.cards.len() == 50 { "50 kết quả đầu" } else { "{v.cards.len()}" } } }
                            ul { class: "hits", for h in v.cards { HitRow { key: "{h.card.id}", hit: h } } }
                        }
                    }
                },
            }
        }
    }
}
