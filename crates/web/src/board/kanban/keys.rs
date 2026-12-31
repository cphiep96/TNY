//! Bàn phím trên bảng: mũi tên để đi lại, Space, N, E, và Ctrl+mũi tên (hoặc `[` `]`) để chuyển thẻ.
//!
//! Vị trí hiện tại lấy từ tiêu điểm thật của trang, nên luôn khớp với bộ lọc, danh sách thu gọn và thứ tự trên màn hình.

use super::{Kan, ops, query, query_all};
use dioxus::prelude::*;
use gloo_events::{EventListener, EventListenerOptions};
use gloo_timers::future::TimeoutFuture;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::Element as Node;

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

fn closest(e: &Node, sel: &str) -> Option<Node> {
    e.closest(sel).ok().flatten()
}

fn find(e: &Node, sel: &str) -> Option<Node> {
    e.query_selector(sel).ok().flatten()
}

/// Đặt tiêu điểm; `scroll` là có cuộn tới phần tử hay không.
fn focus(e: &Node, scroll: bool) {
    let f = js_sys::Function::new_with_args("e,s", "e.focus({preventScroll: true}); if (s) (e.closest('.tile') || e).scrollIntoView({block: 'nearest', inline: 'nearest'});");
    let _ = f.call2(&wasm_bindgen::JsValue::NULL, e, &scroll.into());
}

fn tile_button(card: &str) -> Option<Node> {
    query(&format!("[data-card='{card}'] .tile-open"))
}

/// Trả tiêu điểm về thẻ sau khi bảng vẽ lại. Thẻ nằm trong danh sách thu gọn thì thôi.
pub fn focus_card(card: String) {
    dioxus::core::spawn_forever(async move {
        TimeoutFuture::new(20).await;
        if let Some(e) = tile_button(&card) {
            focus(&e, true);
        }
    });
}

/// Sau khi thu gọn hoặc mở: nút vừa bấm đã bị thay, nên chuyển tiêu điểm sang nút tương ứng.
pub fn focus_list(list: String) {
    dioxus::core::spawn_forever(async move {
        TimeoutFuture::new(20).await;
        if let Some(c) = query(&format!("[data-list='{list}']")) {
            enter(&c, None);
        }
    });
}

/// Đóng ô thêm thẻ bằng Esc: trở lại danh sách để tiếp tục dùng bàn phím.
pub fn leave_composer(mut kan: Kan) {
    let list = kan.adding.peek().as_ref().map(|a| a.0.clone());
    kan.adding.set(None);
    if let Some(l) = list {
        focus_list(l);
    }
}

/// Lưu trữ thẻ rồi chọn thẻ kế bên, để xử lý liên tiếp nhiều thẻ.
pub fn archive(mut kan: Kan, card: &str) {
    let next = query(&format!("[data-card='{card}']")).and_then(|t| {
        let tiles = query_all(&closest(&t, "[data-list]")?, "[data-card]");
        let i = tiles.iter().position(|x| *x == t)?;
        tiles.get(i + 1).or_else(|| tiles.get(i.checked_sub(1)?)).and_then(|x| x.get_attribute("data-card"))
    });
    ops::archive_card(kan, card);
    kan.cursor.set(next.clone());
    if let Some(n) = next {
        focus_card(n);
    }
}

/// Đi vào một danh sách: thẻ gần độ cao `y` nhất (hoặc thẻ đầu), nếu không có thẻ thì nút thêm thẻ hay phần đầu.
fn enter(col: &Node, y: Option<f64>) -> Option<String> {
    let tiles = query_all(col, ".tile");
    let tile = match y {
        Some(y) => tiles.iter().min_by(|a, b| {
            let d = |e: &Node| (e.get_bounding_client_rect().top() - y).abs();
            d(a).total_cmp(&d(b))
        }),
        None => tiles.first(),
    };
    if let Some(t) = tile {
        if let Some(e) = find(t, ".tile-open") {
            focus(&e, true);
        }
        return t.get_attribute("data-card");
    }
    if let Some(e) = find(col, ".col-strip").or_else(|| find(col, ".col-add")).or_else(|| find(col, ".col-head button")) {
        focus(&e, true);
    }
    None
}

pub fn use_keys(kan: Kan) {
    use_hook(|| {
        let rt = dioxus::core::Runtime::current();
        let scope = dioxus::core::current_scope_id();
        document().map(|d| {
            Rc::new(EventListener::new_with_options(&d, "keydown", EventListenerOptions::enable_prevent_default(), move |e| {
                let Some(k) = e.dyn_ref::<web_sys::KeyboardEvent>() else { return };
                // 229: bộ gõ tiếng Việt đang xử lý phím.
                if k.default_prevented() || k.is_composing() || k.key_code() == 229 || k.alt_key() || k.meta_key() {
                    return;
                }
                if rt.in_scope(scope, || handle(kan, &k.key(), k.ctrl_key())) {
                    k.prevent_default();
                }
            }))
        })
    });
    // Bảng vẽ lại có thể làm thẻ đang chọn mất tiêu điểm (trình duyệt bỏ tiêu điểm khi phần tử bị dời chỗ).
    use_effect(move || {
        let _ = kan.ctx.loaded.data.read();
        let Some(card) = kan.cursor.peek().clone() else { return };
        spawn(async move {
            TimeoutFuture::new(20).await;
            let lost = document().and_then(|d| d.active_element()).is_none_or(|a| a.tag_name() == "BODY");
            if lost && kan.cursor.peek().as_ref() == Some(&card) && let Some(e) = tile_button(&card) {
                focus(&e, false);
            }
        });
    });
}

/// Trả về `true` nếu phím đã được dùng.
fn handle(mut kan: Kan, key: &str, ctrl: bool) -> bool {
    let Some(doc) = document() else { return false };
    let active = doc.active_element().filter(|a| a.tag_name() != "BODY" && a.id() != "content");
    if let Some(a) = &active {
        let typing = matches!(a.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT") || a.dyn_ref::<web_sys::HtmlElement>().is_some_and(|h| h.is_content_editable());
        if typing || closest(a, ".kan").is_none() {
            return false;
        }
    }
    // Bảng nổi của `Pop` luôn có trong trang kể cả khi đóng, nên phải loại ra khi tìm hộp thoại.
    if query(":popover-open, [role='dialog']:not([popover]), [role='alertdialog']").is_some() {
        return false;
    }
    let Some(board) = query(".kan") else { return false };
    let cols = query_all(&board, "[data-list]");
    if cols.is_empty() {
        return false;
    }
    let here = active.or_else(|| tile_button(kan.cursor.peek().as_ref()?));
    let col = here.as_ref().and_then(|h| closest(h, "[data-list]"));
    let ci = col.as_ref().and_then(|c| cols.iter().position(|x| x == c));
    let tile = here.as_ref().and_then(|h| closest(h, ".tile"));
    let card = tile.as_ref().and_then(|t| t.get_attribute("data-card"));
    let can_edit = kan.ctx.loaded.data.peek().as_ref().is_some_and(|b| b.can_edit());

    match key {
        "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" if ctrl => {
            let Some(card) = card.filter(|_| can_edit) else { return false };
            shift(kan, &card, key);
            true
        }
        "[" | "]" if !ctrl => {
            let Some(card) = card.filter(|_| can_edit) else { return false };
            shift(kan, &card, if key == "[" { "ArrowLeft" } else { "ArrowRight" });
            true
        }
        "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" => {
            let next = match (ci, &col) {
                (Some(i), Some(c)) => match key {
                    "ArrowLeft" | "ArrowRight" => {
                        let to = if key == "ArrowLeft" { i.checked_sub(1) } else { Some(i + 1) };
                        let Some(to) = to.and_then(|i| cols.get(i)) else {
                            if let Some(a) = query(".add-list-btn").filter(|_| key == "ArrowRight") {
                                focus(&a, true);
                            }
                            return true;
                        };
                        enter(to, tile.as_ref().map(|t| t.get_bounding_client_rect().top()))
                    }
                    _ => vertical(c, here.as_ref(), tile.as_ref(), key == "ArrowDown"),
                },
                // Từ nút “Thêm danh sách” ở cuối bảng quay lại.
                _ if here.is_some() && key == "ArrowLeft" => enter(&cols[cols.len() - 1], None),
                _ => enter(cols.iter().find(|c| find(c, ".tile").is_some()).unwrap_or(&cols[0]), None),
            };
            kan.cursor.set(next);
            true
        }
        // Chỉ khi tiêu điểm ở tên thẻ: trên các nút khác, phím cách vẫn bấm nút đó.
        " " if !ctrl => {
            let on_title = here.as_ref().is_some_and(|h| h.class_name().contains("tile-open"));
            let Some(card) = card.filter(|_| on_title && can_edit) else { return false };
            let done = kan.ctx.get().cards.iter().find(|c| c.id == card).is_some_and(|c| c.done);
            ops::set_done(kan, &card, !done);
            kan.cursor.set(Some(card));
            true
        }
        "n" | "N" if !ctrl && can_edit => {
            let open = |c: &&Node| c.get_attribute("data-folded").as_deref() != Some("true");
            let to = col.as_ref().filter(open).or_else(|| cols.iter().find(open));
            let Some(list) = to.and_then(|c| c.get_attribute("data-list")) else { return false };
            // Ô thêm thẻ đã mở sẵn thì chỉ cần quay lại đó.
            match query(&format!("[data-list='{list}'] .add-card textarea")) {
                Some(t) => focus(&t, true),
                None => kan.adding.set(Some((list, false))),
            }
            true
        }
        "e" | "E" if !ctrl => {
            let Some(card) = card.filter(|_| can_edit) else { return false };
            archive(kan, &card);
            true
        }
        _ => false,
    }
}

/// Lên hoặc xuống trong một danh sách: phần đầu, các thẻ, rồi nút thêm thẻ.
fn vertical(col: &Node, here: Option<&Node>, tile: Option<&Node>, down: bool) -> Option<String> {
    let tiles = query_all(col, ".tile");
    let at = tile.and_then(|t| tiles.iter().position(|x| x == t));
    let in_head = here.is_some_and(|h| closest(h, ".col-head").is_some());
    let next = match (at, down) {
        (Some(i), true) => tiles.get(i + 1),
        (Some(i), false) => i.checked_sub(1).and_then(|i| tiles.get(i)),
        (None, true) if in_head => tiles.first(),
        (None, false) if !in_head => tiles.last(),
        _ => None,
    };
    if let Some(t) = next {
        if let Some(e) = find(t, ".tile-open") {
            focus(&e, true);
        }
        return t.get_attribute("data-card");
    }
    if let Some(e) = find(col, if down { ".col-add" } else { ".col-head button" }) {
        focus(&e, true);
    }
    None
}

/// Chuyển thẻ một nấc theo hướng phím. Lên xuống tính theo các thẻ đang hiện, để vẫn đúng khi đang lọc.
fn shift(mut kan: Kan, card: &str, key: &str) {
    let Some(t) = query(&format!("[data-card='{card}']")) else { return };
    let Some(col) = closest(&t, "[data-list]") else { return };
    let b = kan.ctx.get();
    let lists: Vec<&str> = b.open_lists().into_iter().map(|l| l.id.as_str()).collect();
    let Some(from) = b.cards.iter().find(|c| c.id == card).map(|c| c.list_id.as_str()) else { return };
    let order = |list: &str| -> Vec<&str> { b.cards_in(list).into_iter().map(|c| c.id.as_str()).filter(|c| *c != card).collect() };
    let edge = |kan: &mut Kan| kan.say.set("Thẻ đã ở ngoài cùng, không chuyển thêm được.".into());
    if matches!(key, "ArrowUp" | "ArrowDown") {
        let tiles: Vec<String> = query_all(&col, "[data-card]").iter().filter_map(|x| x.get_attribute("data-card")).collect();
        let at = tiles.iter().position(|x| x == card);
        let near = at.and_then(|i| if key == "ArrowUp" { i.checked_sub(1) } else { Some(i + 1) }).and_then(|i| tiles.get(i));
        let Some(i) = near.and_then(|n| order(from).iter().position(|c| c == n)) else { return edge(&mut kan) };
        ops::move_card(kan, card, from, if key == "ArrowUp" { i } else { i + 1 });
    } else {
        let at = lists.iter().position(|l| *l == from);
        let to = at.and_then(|i| if key == "ArrowLeft" { i.checked_sub(1) } else { Some(i + 1) }).and_then(|i| lists.get(i));
        let Some(to) = to else { return edge(&mut kan) };
        let row = b.cards_in(from).iter().position(|c| c.id == card).unwrap_or(0);
        ops::move_card(kan, card, to, row);
        // Danh sách đích đang thu gọn thì thẻ không còn trên màn hình: chọn dải thu gọn đó.
        if kan.ctx.folded.peek().contains(*to) {
            kan.cursor.set(None);
            return focus_list(to.to_string());
        }
    }
    kan.cursor.set(Some(card.to_owned()));
    focus_card(card.to_owned());
}
