use crate::{Route, state::{use_loaded, use_store}, time::{self, Due}, ui::{BoardDot, DueBadge, Empty, LabelChip, LoadError}};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

/// Một dòng thẻ kèm tên bảng, dùng ở "Việc của tôi" và tìm kiếm.
#[component]
pub fn HitRow(hit: CardHit, #[props(default)] ondone: Option<EventHandler<(String, bool)>>) -> Element {
    let c = hit.card.clone();
    let (id, done) = (c.id.clone(), c.done);
    rsx! {
        li { class: "hit",
            if let Some(f) = ondone {
                button { r#type: "button", class: "tick", role: "checkbox", aria_checked: done, aria_label: "Hoàn thành {c.title}", title: "Đánh dấu hoàn thành", onclick: move |_| f.call((id.clone(), !done)),
                    if done { lucide::CircleCheck { size: "20px" } } else { lucide::Circle { size: "20px" } }
                }
            }
            Link { to: Route::card(&c.board_id, &c.id), class: "hit-main",
                span { class: "hit-title", "{c.title}" }
                span { class: "hit-where", BoardDot { id: c.board_id.clone(), background: hit.background.clone() } "{hit.board_name} / {hit.list_name}" }
            }
            div { class: "row wrap hit-side",
                for l in hit.labels.clone() { LabelChip { key: "{l.id}", label: l } }
                if c.checks_total > 0 { span { class: "muted num", "{c.checks_done}/{c.checks_total} việc con" } }
                if let Some(d) = &c.due { DueBadge { due: d.clone(), done } }
            }
        }
    }
}

#[component]
pub fn Mine() -> Element {
    let store = use_store();
    let mut list = use_loaded::<Vec<CardHit>>("/mine".into());
    use_effect(move || {
        if store.board_event.read().1 > 0 {
            list.reload();
        }
    });
    let data = list.data.read().clone();
    let done = move |(id, done): (String, bool)| {
        if let Some(v) = list.data.write().as_mut() {
            v.iter_mut().filter(|h| h.card.id == id).for_each(|h| h.card.done = done);
        }
        spawn(async move {
            if store.exec(Cmd::UpdateCard { id, patch: CardPatch { done: Some(done), ..Default::default() } }).await.is_none() {
                list.reload();
            }
        });
    };
    rsx! {
        crate::ui::PageTitle { text: "Việc của tôi" }
        div { class: "page page-narrow",
            header { class: "page-head", h1 { "Việc của tôi" } }
            match data {
                None => match (list.error)() {
                    Some(m) => rsx! { LoadError { message: m, onretry: move |_| list.reload() } },
                    None => rsx! { div { class: "skel", style: "height: 260px" } },
                },
                Some(v) if v.is_empty() => rsx! { Empty { title: "Bạn không còn việc nào", hint: "Thẻ được giao cho bạn ở mọi bảng, và việc con ghi tên bạn, sẽ hiện ở đây theo hạn chót." } },
                Some(v) => {
                    let week = time::fmt(time::now() + chrono::Duration::days(7));
                    let group = |h: &CardHit| match &h.card.due {
                        None => 4,
                        Some(d) => match time::due_state(d, false) { Due::Overdue => 0, _ if d[..10] == time::fmt(time::now())[..10] => 1, _ if *d <= week => 2, _ => 3 },
                    };
                    let names = ["Đã quá hạn", "Hôm nay", "Trong 7 ngày tới", "Sau đó", "Chưa có hạn"];
                    rsx! {
                        for (i , n) in names.into_iter().enumerate() {
                            {
                                let g: Vec<CardHit> = v.iter().filter(|h| group(h) == i).cloned().collect();
                                rsx! { if !g.is_empty() {
                                    section { key: "{i}", class: "section",
                                        header { h2 { "{n}" } span { class: "muted num", "{g.len()}" } }
                                        ul { class: "hits", for h in g { HitRow { key: "{h.card.id}", hit: h, ondone: done } } }
                                    }
                                } }
                            }
                        }
                    }
                }
            }
        }
    }
}
