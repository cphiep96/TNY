//! Một danh sách trên bảng: phần đầu, thẻ, ô thêm thẻ, menu; và dạng thu gọn thành dải dọc.

use super::{CardView, Kan, drag, drag::Drag, keys, ops, quick::Quick, use_kan};
use crate::{
    board::{SmallButton, tile::Tile, use_board},
    components::button::{Button, ButtonSize},
    ui::{IconButton, MenuItem, Pop, PopCtl},
};
use dioxus::html::point_interaction::InteractionLocation;
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

/// Từ số thẻ này trở lên thì có thêm nút “Thêm thẻ ở đầu”, vì cuối danh sách đã xa.
const LONG: usize = 8;

#[component]
pub fn Column(list: List, cards: Vec<CardView>, total: usize, filtering: bool, can_edit: bool) -> Element {
    let mut kan = use_kan();
    let ctx = kan.ctx;
    let mut renaming = use_signal(|| false);
    let hover = use_signal(|| (0.0, 0.0));
    // Danh sách luôn được vẽ với `key` riêng, nên id không đổi suốt đời component.
    let id = use_signal(|| list.id.clone());
    let folded = use_memo(move || ctx.folded.read().contains(&*id.read()) && kan.peek.read().as_ref() != Some(&*id.read()));
    let adding = use_memo(move || kan.adding.read().as_ref().filter(|a| a.0 == *id.read()).map(|a| a.1));
    // Hai memo dưới đây giúp việc kéo chỉ vẽ lại danh sách nguồn và danh sách đang được trỏ tới.
    let dragged = use_memo(move || match &*kan.drag.read() {
        Some(Drag::Card { id: c, from, .. }) if *from == *id.read() => Some(c.clone()),
        Some(Drag::List { id: l, .. }) if *l == *id.read() => Some(String::new()),
        _ => None,
    });
    let here = use_memo(move || match (&*kan.drag.read(), &*kan.slot.read()) {
        (Some(Drag::Card { height, .. }), Some((l, before))) if *l == *id.read() => Some((before.clone(), *height)),
        _ => None,
    });

    let over = list.wip_limit.is_some_and(|n| total as i64 > n);
    let count = list.wip_limit.map_or(total.to_string(), |n| format!("{total}/{n}"));
    let count_hint = match list.wip_limit {
        Some(n) if over => format!("{total} thẻ, vượt giới hạn {n}"),
        Some(n) => format!("{total} thẻ, giới hạn {n}"),
        None => format!("{total} thẻ"),
    };
    let moving_list = dragged().is_some_and(|d| d.is_empty());

    if folded() {
        return rsx! {
            section { class: "col col-folded", "data-list": "{list.id}", "data-folded": true, "data-over": over, "data-dragging": moving_list, "data-target": here().is_some(),
                ondragover: move |e| drag::over_folded(kan, &id.peek(), hover, &e),
                button { r#type: "button", class: "col-strip", draggable: can_edit, aria_expanded: false, title: "Mở danh sách {list.name}", aria_label: "Mở danh sách {list.name}, {count_hint}",
                    onclick: move |_| {
                        ctx.fold(&[id()], false);
                        keys::focus_list(id());
                    },
                    ondragstart: move |e| {
                        let _ = e.data_transfer().set_data("text/plain", &id.peek());
                        kan.drag_list(&id.peek());
                    },
                    ondragend: move |_| kan.end_drag(),
                    lucide::ChevronsLeftRight { size: "16px" }
                    span { class: "col-count num", "{count}" }
                    span { class: "col-strip-name", "{list.name}" }
                }
            }
        };
    }

    let shown = cards.len();
    let hidden = total.saturating_sub(shown);
    let slot = here();
    let card_moving = dragged();
    let bottom = adding() == Some(false);
    rsx! {
        section { class: "col", "data-list": "{list.id}", "data-folded": false, "data-over": over, "data-dragging": moving_list, aria_label: "{list.name}, {count_hint}",
            ondragover: move |e| drag::over_list(kan, &id.peek(), &e),
            header { class: "col-head", draggable: can_edit && !renaming(),
                ondragstart: move |e| {
                    let _ = e.data_transfer().set_data("text/plain", &id.peek());
                    kan.drag_list(&id.peek());
                },
                ondragend: move |_| kan.end_drag(),
                if renaming() {
                    RenameList { list: list.clone(), onclose: move |_| renaming.set(false) }
                } else {
                    h2 { title: "{list.name}",
                        if can_edit {
                            button { r#type: "button", class: "col-name", aria_label: "Đổi tên danh sách {list.name}", onclick: move |_| renaming.set(true), "{list.name}" }
                        } else {
                            span { class: "col-name", "{list.name}" }
                        }
                    }
                }
                span { class: "col-count num", title: "{count_hint}", "{count}" }
                if can_edit && total >= LONG {
                    IconButton { label: "Thêm thẻ ở đầu danh sách {list.name}", class: "col-tool", onclick: move |_| kan.adding.set(Some((id(), true))), lucide::Plus { size: "16px" } }
                }
                IconButton { label: "Thu gọn danh sách {list.name}", class: "col-tool",
                    onclick: move |_| {
                        ctx.fold(&[id()], true);
                        keys::focus_list(id());
                    },
                    lucide::ChevronsRightLeft { size: "16px" }
                }
                if can_edit {
                    Pop { class: "icon-btn", label: "Thao tác với danh sách {list.name}", title: "Danh sách", trigger: rsx! { lucide::Ellipsis { size: "16px" } },
                        ListMenu { list: list.clone(), total }
                    }
                }
            }
            div { class: "col-body",
                if adding() == Some(true) {
                    AddCard { list_id: id(), top: true, total }
                }
                for v in cards {
                    div { key: "{v.card.id}", class: "contents",
                        if let Some((Some(before), h)) = &slot && *before == v.card.id {
                            div { class: "tile-slot", style: "height: {h}px" }
                        }
                        CardItem { dragging: card_moving.as_ref() == Some(&v.card.id), view: v, can_edit }
                    }
                }
                if let Some((None, h)) = &slot {
                    div { class: "tile-slot", style: "height: {h}px" }
                }
                if total == 0 && slot.is_none() && adding().is_none() {
                    p { class: "col-empty", if can_edit { "Chưa có thẻ. Kéo thẻ tới đây hoặc bấm Thêm thẻ." } else { "Chưa có thẻ." } }
                }
                if filtering && hidden > 0 {
                    p { class: "col-hidden", if shown == 0 { "Không có thẻ nào khớp bộ lọc ({hidden} thẻ đang ẩn)" } else { "{hidden} thẻ không khớp bộ lọc" } }
                }
                if bottom {
                    AddCard { list_id: id(), top: false, total }
                }
            }
            if can_edit && !bottom {
                button { r#type: "button", class: "col-add", onclick: move |_| kan.adding.set(Some((id(), false))), lucide::Plus { size: "16px" } "Thêm thẻ" }
            }
        }
    }
}

/// Một thẻ kèm kéo thả và menu. Chỉ vẽ lại khi dữ liệu của chính nó đổi.
#[component]
fn CardItem(view: CardView, dragging: bool, can_edit: bool) -> Element {
    let mut kan = use_kan();
    let CardView { card, labels, members, fields } = view;
    let (id, list) = (card.id.clone(), card.list_id.clone());
    let (open, drag, menu, more) = (id.clone(), id.clone(), id.clone(), id.clone());
    rsx! {
        article { class: "tile", "data-card": "{id}", "data-done": card.done, "data-dragging": dragging, draggable: can_edit,
            ondragstart: move |e| {
                e.stop_propagation();
                let _ = e.data_transfer().set_data("text/plain", &drag);
                kan.drag_card(&drag, &list);
            },
            ondragend: move |_| kan.end_drag(),
            onclick: move |_| kan.ctx.open_card(&open),
            oncontextmenu: move |e| {
                e.prevent_default();
                e.stop_propagation();
                if kan.drag.peek().is_none() {
                    let p = e.client_coordinates();
                    kan.quick.set(Some(Quick::at_point(&menu, p.x, p.y)));
                }
            },
            Tile { labels, members, fields, can_edit, card: card.clone(), ondone: move |(id, done): (String, bool)| ops::set_done(kan, &id, done) }
            IconButton { class: "tile-more", label: "Thao tác nhanh với {card.title}",
                onclick: move |e: MouseEvent| {
                    e.stop_propagation();
                    kan.quick.set(Some(Quick::under_button(&more)));
                },
                lucide::Ellipsis { size: "16px" }
            }
        }
    }
}

#[component]
fn RenameList(list: List, onclose: EventHandler<()>) -> Element {
    let ctx = use_board();
    let (id, old) = (list.id.clone(), list.name.clone());
    let mut name = use_signal(|| list.name.clone());
    // Enter và rời ô nhập đều lưu; Esc bỏ thay đổi.
    let mut finished = use_signal(|| false);
    let mut finish = move |keep: bool| {
        if finished() {
            return;
        }
        finished.set(true);
        let v = name.read().trim().to_owned();
        if keep && !v.is_empty() && v != old {
            ctx.optimistic(|b| if let Some(l) = b.lists.iter_mut().find(|l| l.id == id) { l.name = v.clone() });
            ctx.run(Cmd::RenameList { id: id.clone(), name: v });
        }
        onclose.call(());
    };
    let mut finish2 = finish.clone();
    rsx! {
        input { class: "col-rename", aria_label: "Tên danh sách", value: "{name}", maxlength: 200,
            oninput: move |e| name.set(e.value()),
            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
            onkeydown: move |e| match e.key() {
                Key::Enter if !e.is_composing() => finish(true),
                Key::Escape => finish(false),
                _ => {}
            },
            onfocusout: move |_| finish2(true),
        }
    }
}

/// Tạo lần lượt từng thẻ. `top`: chèn vào đầu danh sách theo đúng thứ tự đã gõ, bắt đầu từ vị trí `from`.
/// Trả về những tên chưa tạo được.
async fn create_all(mut kan: Kan, list: &str, titles: Vec<String>, top: bool, from: usize) -> Vec<String> {
    let mut left = titles.into_iter();
    let mut n = from;
    while let Some(title) = left.next() {
        let r = kan.ctx.exec(Cmd::CreateCard { list_id: list.to_owned(), title: title.clone(), description: String::new() }).await;
        let Some(id) = r.as_ref().and_then(result_id) else { return std::iter::once(title).chain(left).collect() };
        if let Ok(mut m) = kan.mine.try_write() {
            m.insert(id.clone());
        }
        if top {
            kan.ctx.exec(Cmd::MoveCard { id, list_id: list.to_owned(), index: Some(n) }).await;
            n += 1;
        }
    }
    vec![]
}

#[component]
fn AddCard(list_id: String, top: bool, total: usize) -> Element {
    let mut kan = use_kan();
    let mut text = use_signal(String::new);
    // Số thẻ đã thêm ở đầu danh sách trong lần mở này: thẻ sau nằm dưới thẻ trước.
    let mut added = use_signal(|| 0usize);
    let mut form = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let submit = use_callback(move |()| {
        // Dán nhiều dòng thì mỗi dòng thành một thẻ.
        let titles: Vec<String> = text.peek().lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).take(100).collect();
        if titles.is_empty() {
            return;
        }
        text.set(String::new());
        let (list, from) = (list_id.clone(), added());
        added += titles.len();
        dioxus::core::spawn_forever(async move {
            let left = create_all(kan, &list, titles, top, from).await;
            // Lỗi giữa chừng thì trả lại phần chưa tạo, nếu ô nhập còn mở và chưa gõ gì mới.
            if !left.is_empty() && let Ok(mut t) = text.try_write() && t.is_empty() {
                *t = left.join("\n");
            }
        });
    });
    // Thêm xong một thẻ ở cuối thì ô nhập bị đẩy xuống: cuộn theo để gõ tiếp được ngay.
    use_effect(use_reactive!(|total| {
        let _ = total;
        if let Some(f) = form() {
            spawn(async move { let _ = f.scroll_to_with_options(ScrollToOptions { behavior: ScrollBehavior::Instant, vertical: ScrollLogicalPosition::Nearest, horizontal: ScrollLogicalPosition::Nearest }).await; });
        }
    }));
    rsx! {
        form { class: "add-card", onsubmit: move |e| { e.prevent_default(); submit.call(()); },
            onmounted: move |e| form.set(Some(e.data())),
            textarea { class: "input", rows: 2, placeholder: "Tên thẻ (mỗi dòng một thẻ)", aria_label: if top { "Tên thẻ mới ở đầu danh sách" } else { "Tên thẻ mới" }, value: "{text}",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                oninput: move |e| text.set(e.value()),
                onkeydown: move |e| match e.key() {
                    // Đang gõ dấu tiếng Việt bằng bộ gõ thì Enter chỉ kết thúc từ.
                    Key::Enter if !e.modifiers().shift() && !e.is_composing() => { e.prevent_default(); submit.call(()); }
                    Key::Escape if !e.is_composing() => { e.prevent_default(); keys::leave_composer(kan); }
                    _ => {}
                },
            }
            div { class: "row",
                Button { r#type: "submit", size: ButtonSize::Sm, disabled: text.read().trim().is_empty(), "Thêm thẻ" }
                IconButton { label: "Đóng ô thêm thẻ", onclick: move |_| kan.adding.set(None), lucide::X { size: "18px" } }
            }
        }
    }
}

/// Ô thêm danh sách ở cuối bảng. `count` là số danh sách hiện có.
#[component]
pub fn AddList(count: usize) -> Element {
    let ctx = use_board();
    let mut open = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut form = use_signal(|| None::<std::rc::Rc<MountedData>>);
    use_effect(use_reactive!(|count| {
        let _ = count;
        if let Some(f) = form() {
            spawn(async move { let _ = f.scroll_to_with_options(ScrollToOptions { behavior: ScrollBehavior::Instant, vertical: ScrollLogicalPosition::Nearest, horizontal: ScrollLogicalPosition::Nearest }).await; });
        }
    }));
    rsx! {
        if open() {
            form { class: "col add-list",
                onmounted: move |e| form.set(Some(e.data())),
                onsubmit: move |e| {
                    e.prevent_default();
                    let n = name.read().trim().to_owned();
                    if !n.is_empty() {
                        name.set(String::new());
                        ctx.run(Cmd::CreateList { board_id: ctx.get().id.clone(), name: n });
                    }
                },
                input { class: "input", placeholder: "Tên danh sách, ví dụ Cần làm", aria_label: "Tên danh sách mới", value: "{name}", maxlength: 200,
                    onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    oninput: move |e| name.set(e.value()),
                    onkeydown: move |e| if e.key() == Key::Escape && !e.is_composing() { form.set(None); open.set(false) },
                }
                div { class: "row",
                    Button { r#type: "submit", size: ButtonSize::Sm, disabled: name.read().trim().is_empty(), "Thêm danh sách" }
                    IconButton { label: "Đóng ô thêm danh sách", onclick: move |_| { form.set(None); open.set(false) }, lucide::X { size: "18px" } }
                }
            }
        } else {
            button { r#type: "button", class: "add-list-btn", onclick: move |_| open.set(true), lucide::Plus { size: "16px" } "Thêm danh sách" }
        }
    }
}

#[component]
fn ListMenu(list: List, total: usize) -> Element {
    let mut kan = use_kan();
    let ctx = kan.ctx;
    let pop = use_context::<PopCtl>();
    let b = ctx.get();
    let lists: Vec<List> = b.open_lists().into_iter().cloned().collect();
    let at = lists.iter().position(|l| l.id == list.id).unwrap_or(0);
    let last = lists.len().saturating_sub(1);
    let mut limit = use_signal(|| list.wip_limit.map(|n| n.to_string()).unwrap_or_default());
    let mut panel = use_signal(|| "");
    let id = use_signal(|| list.id.clone());
    let name = list.name.clone();
    let mut compose = move |top: bool| kan.adding.set(Some((id(), top)));
    let back = rsx! {
        SmallButton { onclick: move |_| panel.set(""), lucide::ArrowLeft { size: "14px" } "Quay lại" }
    };
    rsx! {
        match panel() {
            "sort" => rsx! {
                h4 { class: "menu-title", "Sắp xếp thẻ theo" }
                for (by , label) in [(SortBy::Due, "Hạn chót gần nhất"), (SortBy::Title, "Tên thẻ A-Z"), (SortBy::Newest, "Mới tạo trước"), (SortBy::Oldest, "Cũ trước")] {
                    MenuItem { key: "{label}", onclick: move |_| ctx.run(Cmd::SortList { id: id(), by }), "{label}" }
                }
                {back}
            },
            "move" => rsx! {
                h4 { class: "menu-title", "Chuyển {total} thẻ sang" }
                for l in lists.iter().filter(|l| l.id != list.id).cloned() {
                    MenuItem { key: "{l.id}", onclick: move |_| ops::move_all(kan, &id(), &l.id), span { class: "truncate", title: "{l.name}", "{l.name}" } }
                }
                {back}
            },
            "limit" => rsx! {
                form { class: "stack-sm",
                    onsubmit: move |e| {
                        e.prevent_default();
                        ctx.run(Cmd::SetListLimit { id: id(), limit: limit.read().trim().parse().ok() });
                        pop.close();
                    },
                    div { class: "field",
                        label { r#for: "wip", "Số thẻ tối đa" }
                        input { id: "wip", class: "input", r#type: "number", min: 1, max: 999, value: "{limit}", oninput: move |e| limit.set(e.value()),
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        }
                        span { class: "hint", "Danh sách đổi màu khi vượt giới hạn. Để trống để bỏ giới hạn." }
                    }
                    div { class: "row", Button { r#type: "submit", "Lưu giới hạn" } {back} }
                }
            },
            _ => rsx! {
                MenuItem { onclick: move |_| compose(false), lucide::Plus { size: "16px" } "Thêm thẻ" }
                MenuItem { onclick: move |_| compose(true), lucide::ListStart { size: "16px" } "Thêm thẻ ở đầu danh sách" }
                MenuItem { onclick: move |_| ctx.run(Cmd::CopyList { id: id(), name: format!("{name} (bản sao)") }), lucide::Copy { size: "16px" } "Sao chép danh sách" }
                hr { class: "menu-sep" }
                MenuItem { onclick: move |_| { ctx.fold(&[id()], true); keys::focus_list(id()); }, lucide::ChevronsRightLeft { size: "16px" } "Thu gọn danh sách" }
                MenuItem { onclick: move |_| { ctx.fold_all(true); keys::focus_list(id()); }, lucide::FoldHorizontal { size: "16px" } "Thu gọn tất cả danh sách" }
                MenuItem { disabled: at == 0, onclick: move |_| ops::move_list(ctx, &id(), at - 1), lucide::ArrowLeft { size: "16px" } "Chuyển sang trái" }
                MenuItem { disabled: at >= last, onclick: move |_| ops::move_list(ctx, &id(), at + 1), lucide::ArrowRight { size: "16px" } "Chuyển sang phải" }
                hr { class: "menu-sep" }
                MenuItem { keep_open: true, disabled: total < 2, onclick: move |_| panel.set("sort"), lucide::ArrowUpDown { size: "16px" } "Sắp xếp thẻ" }
                MenuItem { keep_open: true, onclick: move |_| panel.set("limit"), lucide::Gauge { size: "16px" } "Giới hạn số thẻ" }
                MenuItem { keep_open: true, disabled: lists.len() < 2 || total == 0, onclick: move |_| panel.set("move"), lucide::ArrowRightLeft { size: "16px" } "Chuyển mọi thẻ sang" }
                hr { class: "menu-sep" }
                MenuItem { disabled: total == 0, onclick: move |_| ops::archive_all(ctx, &id()), lucide::Archive { size: "16px" } if total > 0 { "Lưu trữ cả {total} thẻ" } else { "Lưu trữ mọi thẻ" } }
                MenuItem { onclick: move |_| ops::archive_list(ctx, &id()), lucide::Archive { size: "16px" } "Lưu trữ danh sách này" }
            },
        }
    }
}
