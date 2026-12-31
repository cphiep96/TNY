//! Kéo thả thẻ và danh sách, tự cuộn khi kéo gần mép, và kéo nền trống để cuộn ngang bảng.

use super::{Kan, ops, query, query_all};
use dioxus::html::point_interaction::InteractionLocation;
use dioxus::prelude::*;
use dioxus::web::WebEventExt;
use gloo_timers::future::TimeoutFuture;
use wasm_bindgen::JsCast;

/// Giữ thẻ trên danh sách thu gọn bao lâu (ms) thì nó mở ra.
const OPEN_AFTER: f64 = 450.0;
/// Trình duyệt báo vị trí con trỏ liên tục khi kéo (Firefox thưa nhất, 350 ms). Lâu hơn thế là con trỏ đã ra ngoài bảng.
const STALE: f64 = 420.0;
const MAX_STEP: f64 = 18.0;

#[derive(Clone, PartialEq)]
pub enum Drag {
    Card { id: String, from: String, height: f64 },
    List { id: String, width: f64 },
}

fn element_at(attr: &str, id: &str) -> Option<web_sys::DomRect> {
    query(&format!("[{attr}='{id}']")).map(|e| e.get_bounding_client_rect())
}

impl Kan {
    pub fn drag_card(mut self, id: &str, from: &str) {
        // Trên màn cảm ứng, nhấn giữ có thể vừa mở menu vừa bắt đầu kéo: ưu tiên kéo.
        self.quick.set(None);
        let height = element_at("data-card", id).map_or(60.0, |r| r.height());
        self.start(Drag::Card { id: id.into(), from: from.into(), height });
    }

    pub fn drag_list(mut self, id: &str) {
        self.quick.set(None);
        let width = element_at("data-list", id).map_or(276.0, |r| r.width());
        self.start(Drag::List { id: id.into(), width });
    }

    fn start(mut self, d: Drag) {
        self.at.set((0.0, 0.0, 0.0));
        self.drag.set(Some(d));
        if let Some(e) = query(".kan") {
            let _ = e.set_attribute("data-moving", "");
        }
        autoscroll(self);
    }

    pub fn end_drag(mut self) {
        if self.drag.peek().is_some() {
            self.drag.set(None);
            self.slot.set(None);
            self.peek.set(None);
        }
        if let Some(e) = query(".kan") {
            let _ = e.remove_attribute("data-moving");
        }
    }

    fn set_slot(mut self, s: (String, Option<String>)) {
        if self.slot.peek().as_ref() != Some(&s) {
            self.slot.set(Some(s));
        }
    }
}

/// Phần tử đầu tiên (theo `attr`) có điểm giữa nằm sau con trỏ, bỏ qua phần tử đang kéo.
fn first_after(sel: &str, attr: &str, skip: &str, pos: f64, horizontal: bool) -> Option<String> {
    query_all(&query(".kan")?, sel).into_iter().find_map(|el| {
        let id = el.get_attribute(attr)?;
        let r = el.get_bounding_client_rect();
        let mid = if horizontal { r.left() + r.width() / 2.0 } else { r.top() + r.height() / 2.0 };
        (id != skip && pos < mid).then_some(id)
    })
}

/// Con trỏ đang ở trên danh sách `list`.
pub fn over_list(kan: Kan, list: &str, e: &DragEvent) {
    let Some(Drag::Card { id, .. }) = kan.drag.peek().clone() else { return };
    e.prevent_default();
    let sel = format!("[data-list='{list}'] [data-card]");
    kan.set_slot((list.to_owned(), first_after(&sel, "data-card", &id, e.client_coordinates().y, false)));
}

/// Con trỏ ở trên một danh sách thu gọn: thả được ngay (vào cuối), giữ một chút thì mở tạm.
/// `hover` là (lúc bắt đầu, lần cuối) con trỏ có mặt ở đây.
pub fn over_folded(mut kan: Kan, list: &str, mut hover: Signal<(f64, f64)>, e: &DragEvent) {
    if !matches!(*kan.drag.peek(), Some(Drag::Card { .. })) {
        return;
    }
    e.prevent_default();
    kan.set_slot((list.to_owned(), None));
    let now = js_sys::Date::now();
    let (since, last) = *hover.peek();
    let since = if now - last > STALE { now } else { since };
    hover.set((since, now));
    if now - since > OPEN_AFTER {
        hover.set((0.0, 0.0));
        kan.peek.set(Some(list.to_owned()));
    }
}

pub fn over_board(mut kan: Kan, e: &DragEvent) {
    let Some(d) = kan.drag.peek().clone() else { return };
    let p = e.client_coordinates();
    kan.at.set((p.x, p.y, js_sys::Date::now()));
    if kan.slot.peek().is_some() {
        // Thả vào khe giữa hai danh sách vẫn tính là thả vào chỗ đang đánh dấu.
        e.prevent_default();
    }
    if let Drag::List { id, .. } = d {
        e.prevent_default();
        kan.set_slot((first_after("[data-list]", "data-list", &id, p.x, true).unwrap_or_default(), None));
    }
}

pub fn drop_now(kan: Kan) {
    let (drag, slot) = (kan.drag.peek().clone(), kan.slot.peek().clone());
    kan.end_drag();
    let (Some(drag), Some((list, before))) = (drag, slot) else { return };
    let b = kan.ctx.get();
    match drag {
        Drag::Card { id, .. } => {
            let others: Vec<&String> = b.cards_in(&list).into_iter().map(|c| &c.id).filter(|c| **c != id).collect();
            let index = before.and_then(|x| others.iter().position(|c| **c == x)).unwrap_or(others.len());
            ops::move_card(kan, &id, &list, index);
        }
        Drag::List { id, .. } => {
            let lists: Vec<&String> = b.open_lists().into_iter().map(|l| &l.id).collect();
            let others: Vec<&&String> = lists.iter().filter(|l| ***l != id).collect();
            let index = others.iter().position(|l| ***l == list).unwrap_or(others.len());
            if lists.iter().position(|l| **l == id) != Some(index) {
                ops::move_list(kan.ctx, &id, index);
            }
        }
    }
}

/// Tốc độ cuộn (px mỗi nhịp) khi con trỏ ở `p` gần một trong hai mép; càng sát mép càng nhanh.
fn pull(p: f64, lo: f64, hi: f64, edge: f64) -> i32 {
    // Vùng hẹp thì thu nhỏ mép, để vẫn còn khoảng giữa đứng yên.
    let edge = edge.min((hi - lo) / 4.0);
    let step = |d: f64| ((d / edge).clamp(0.0, 1.0) * MAX_STEP).ceil() as i32;
    if p < lo + edge {
        -step(lo + edge - p)
    } else if p > hi - edge {
        step(p - (hi - edge))
    } else {
        0
    }
}

fn autoscroll(kan: Kan) {
    dioxus::core::spawn_forever(async move {
        loop {
            TimeoutFuture::new(16).await;
            // Trang bảng có thể đã đóng giữa lúc kéo.
            let Ok(Some(d)) = kan.drag.try_peek().map(|d| d.clone()) else { return };
            let (x, y, seen) = *kan.at.peek();
            if js_sys::Date::now() - seen > STALE {
                continue;
            }
            let Some(board) = query(".kan") else { return };
            let r = board.get_bounding_client_rect();
            let dx = pull(x, r.left(), r.right(), 90.0);
            if dx != 0 {
                board.set_scroll_left(board.scroll_left() + dx);
            }
            let list = kan.slot.peek().as_ref().map(|s| s.0.clone());
            if let (Drag::Card { .. }, Some(list)) = (d, list)
                && let Some(body) = query(&format!("[data-list='{list}'] .col-body"))
            {
                let r = body.get_bounding_client_rect();
                let dy = pull(y, r.top(), r.bottom(), 64.0);
                if dy != 0 {
                    body.set_scroll_top(body.scroll_top() + dy);
                }
            }
        }
    });
}

/// Đang kéo nền bảng: phần tử cuộn, hoành độ con trỏ và vị trí cuộn lúc bắt đầu.
#[derive(Clone, PartialEq)]
pub struct Pan {
    el: web_sys::Element,
    x: f64,
    from: i32,
}

/// Chỉ nhận chuột trái bấm đúng vào nền trống. Màn cảm ứng đã cuộn sẵn bằng ngón tay.
pub fn pan_start(e: &PointerEvent) -> Option<Pan> {
    let e = e.data().try_as_web_event()?;
    let el = e.target()?.dyn_into::<web_sys::Element>().ok()?;
    if e.pointer_type() != "mouse" || e.button() != 0 || !el.matches(".kan").ok()? {
        return None;
    }
    // Bấm vào thanh cuộn cũng tính là bấm vào chính phần tử.
    if e.client_y() as f64 > el.get_bounding_client_rect().top() + el.client_height() as f64 {
        return None;
    }
    let _ = el.set_pointer_capture(e.pointer_id());
    let _ = el.set_attribute("data-pan", "");
    Some(Pan { x: e.client_x() as f64, from: el.scroll_left(), el })
}

pub fn pan_move(pan: &Signal<Option<Pan>>, e: &PointerEvent) {
    if let Some(p) = pan.peek().as_ref() {
        p.el.set_scroll_left(p.from - (e.client_coordinates().x - p.x) as i32);
    }
}

pub fn pan_end(mut pan: Signal<Option<Pan>>) {
    if let Some(p) = pan.take() {
        let _ = p.el.remove_attribute("data-pan");
    }
}
