//! Chế độ xem bảng Kanban. Trạng thái chung nằm ở [`Kan`]; phần còn lại chia theo việc:
//! `column` (danh sách và thẻ), `ops` (lệnh kèm hoàn tác), `drag` (kéo thả, cuộn), `quick` (menu của thẻ), `keys` (bàn phím).

mod column;
mod drag;
mod keys;
mod ops;
mod quick;

use super::{BoardCtx, MenuTab, labels_of, members_of, tile::field_text, use_board};
use column::{AddList, Column};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use drag::Drag;
use gloo_timers::future::TimeoutFuture;
use quick::{Quick, QuickMenu};
use std::collections::{HashMap, HashSet};
use tny_shared::*;
use wasm_bindgen::JsCast;

/// Nhiều hơn số này là nhập hàng loạt hoặc khôi phục, không phải “vừa có thẻ mới”.
const MAX_FRESH: usize = 12;

/// Trạng thái của chế độ xem. Thẻ không theo dõi trực tiếp tín hiệu nào ở đây, để bảng vài trăm thẻ vẫn nhẹ.
#[derive(Clone, Copy)]
struct Kan {
    ctx: BoardCtx,
    drag: Signal<Option<Drag>>,
    /// Chỗ sẽ thả. Với thẻ là (danh sách, thẻ đứng ngay sau); với danh sách là (danh sách đứng ngay sau, _).
    slot: Signal<Option<(String, Option<String>)>>,
    /// Vị trí con trỏ khi đang kéo và thời điểm ghi nhận.
    at: Signal<(f64, f64, f64)>,
    /// Danh sách thu gọn đang được mở tạm vì có thẻ kéo tới.
    peek: Signal<Option<String>>,
    /// Đang gõ thẻ mới ở danh sách nào, và có phải ở đầu danh sách không.
    adding: Signal<Option<(String, bool)>>,
    quick: Signal<Option<Quick>>,
    /// Thẻ đang được chọn bằng bàn phím, để lấy lại tiêu điểm sau khi bảng vẽ lại.
    cursor: Signal<Option<String>>,
    /// Câu đọc cho trình đọc màn hình.
    say: Signal<String>,
    /// Thẻ do chính mình vừa tạo hoặc chuyển: không cần làm nổi bật.
    mine: Signal<HashSet<String>>,
}

fn use_kan() -> Kan {
    use_context()
}

/// Mọi thứ cần để vẽ một thẻ, tính sẵn ở [`Kanban`].
#[derive(Clone, PartialEq)]
struct CardView {
    card: Card,
    labels: Vec<Label>,
    members: Vec<User>,
    fields: Vec<(String, String)>,
}

fn query(sel: &str) -> Option<web_sys::Element> {
    web_sys::window()?.document()?.query_selector(sel).ok()?
}

fn query_all(root: &web_sys::Element, sel: &str) -> Vec<web_sys::Element> {
    let Ok(n) = root.query_selector_all(sel) else { return vec![] };
    (0..n.length()).filter_map(|i| n.item(i)?.dyn_into().ok()).collect()
}

#[component]
pub fn Kanban() -> Element {
    let ctx = use_board();
    let kan = use_context_provider(|| Kan {
        ctx,
        drag: Signal::new(None),
        slot: Signal::new(None),
        at: Signal::new((0.0, 0.0, 0.0)),
        peek: Signal::new(None),
        adding: Signal::new(None),
        quick: Signal::new(None),
        cursor: Signal::new(None),
        say: Signal::new(String::new()),
        mine: Signal::new(HashSet::new()),
    });
    keys::use_keys(kan);
    use_arrivals(kan);
    let mut pan = use_signal(|| None::<drag::Pan>);
    // Chỉ vẽ lại cả bảng khi kéo danh sách; kéo thẻ thì từng danh sách tự lo.
    let list_slot = use_memo(move || match &*kan.drag.read() {
        Some(Drag::List { width, .. }) => kan.slot.read().as_ref().map(|s| (s.0.clone(), *width)),
        _ => None,
    });
    let gap = list_slot();
    let gap_at = |id: &str| gap.as_ref().filter(|g| g.0 == id).map(|g| g.1);

    let b = ctx.get();
    let filtering = ctx.filter.read().count() > 0;
    let can_edit = b.can_edit();
    let lists: Vec<List> = b.open_lists().into_iter().cloned().collect();
    let mut by_list: HashMap<String, Vec<CardView>> = HashMap::new();
    for c in ctx.visible_cards() {
        by_list.entry(c.list_id.clone()).or_default().push(CardView { labels: labels_of(&b, &c), members: members_of(&b, &c), fields: field_text(&b, &c), card: c });
    }
    by_list.values_mut().for_each(|v| v.sort_by(|a, b| a.card.pos.total_cmp(&b.card.pos)));
    let count = lists.len();
    let archived = b.lists.len() - count;
    rsx! {
        div { class: "kan", role: "group", aria_label: "Các danh sách của bảng",
            onpointerdown: move |e| {
                let mut kan = kan;
                kan.cursor.set(None);
                pan.set(drag::pan_start(&e));
            },
            onpointermove: move |e| drag::pan_move(&pan, &e),
            onpointerup: move |_| drag::pan_end(pan),
            onpointercancel: move |_| drag::pan_end(pan),
            ondragover: move |e| drag::over_board(kan, &e),
            ondrop: move |e| {
                e.prevent_default();
                drag::drop_now(kan);
            },
            for l in lists {
                div { key: "{l.id}", class: "contents",
                    if let Some(w) = gap_at(&l.id) {
                        div { class: "col-slot", style: "width: {w}px" }
                    }
                    Column { total: b.cards_in(&l.id).len(), cards: by_list.remove(&l.id).unwrap_or_default(), list: l, filtering, can_edit }
                }
            }
            if let Some(w) = gap_at("") {
                div { class: "col-slot", style: "width: {w}px" }
            }
            if can_edit {
                AddList { count }
            }
            if count == 0 {
                Teach { can_edit, archived }
            }
        }
        QuickMenu {}
        Announcer {}
    }
}

/// Đọc to việc vừa xảy ra khi thao tác bằng bàn phím hoặc kéo thả.
#[component]
fn Announcer() -> Element {
    let kan = use_kan();
    rsx! {
        div { class: "sr", role: "status", aria_live: "polite", "{kan.say}" }
    }
}

/// Bảng chưa có danh sách nào.
#[component]
fn Teach(can_edit: bool, archived: usize) -> Element {
    let mut ctx = use_board();
    let mut busy = use_signal(|| false);
    let start = move |_| {
        if busy() {
            return;
        }
        busy.set(true);
        spawn(async move {
            for name in ["Cần làm", "Đang làm", "Hoàn thành"] {
                if ctx.store.exec(Cmd::CreateList { board_id: ctx.get().id.clone(), name: name.into() }).await.is_none() {
                    break;
                }
            }
            busy.set(false);
            ctx.reload();
        });
    };
    rsx! {
        section { class: "teach",
            if can_edit {
                h2 { "Bắt đầu bằng các bước công việc" }
                p { "Mỗi danh sách là một bước. Thẻ là việc cần làm, đi từ trái sang phải cho tới khi xong." }
                button { r#type: "button", class: "btn-line", disabled: busy(), aria_busy: busy(), onclick: start,
                    lucide::Columns3 { size: "16px" }
                    if busy() { "Đang tạo danh sách" } else { "Tạo Cần làm, Đang làm, Hoàn thành" }
                }
            } else {
                h2 { "Bảng này chưa có danh sách nào" }
                p { "Khi thành viên bảng thêm danh sách và thẻ, chúng sẽ hiện ở đây." }
            }
            if archived > 0 {
                p {
                    "Có {archived} danh sách trong mục lưu trữ. "
                    button { r#type: "button", class: "link", onclick: move |_| ctx.menu.set(Some(MenuTab::Archive)), "Xem mục lưu trữ" }
                }
            }
        }
    }
}

/// Làm nổi bật trong chốc lát những thẻ người khác, trợ lý AI hoặc quy tắc vừa thêm hay chuyển tới.
/// Đánh dấu thẳng lên DOM (`data-fresh`) để không phải vẽ lại danh sách nào.
fn use_arrivals(kan: Kan) {
    let mut seen = use_signal(|| (String::new(), HashMap::<String, String>::new()));
    use_effect(move || {
        let Some(b) = kan.ctx.loaded.data.read().clone() else { return };
        let now: HashMap<String, String> = b.open_cards().into_iter().map(|c| (c.id.clone(), c.list_id.clone())).collect();
        let (board, before) = seen.replace((b.id.clone(), now.clone()));
        if board != b.id {
            return;
        }
        let mut mine = kan.mine;
        let mut fresh: Vec<(String, String)> = now.into_iter().filter(|(id, list)| before.get(id) != Some(list)).collect();
        if fresh.is_empty() {
            return;
        }
        fresh.retain(|(id, _)| !mine.write().remove(id));
        if fresh.is_empty() || fresh.len() > MAX_FRESH {
            return;
        }
        dioxus::core::spawn_forever(async move {
            TimeoutFuture::new(30).await;
            // Danh sách đang thu gọn thì không có thẻ để làm nổi, nên báo trên chính dải thu gọn.
            let marked: Vec<web_sys::Element> = fresh
                .iter()
                .filter_map(|(id, list)| query(&format!("[data-card='{id}']")).or_else(|| query(&format!("[data-list='{list}'][data-folded='true']"))))
                .collect();
            for e in &marked {
                let _ = e.set_attribute("data-fresh", "");
            }
            TimeoutFuture::new(2600).await;
            for e in &marked {
                let _ = e.remove_attribute("data-fresh");
            }
        });
    });
}
