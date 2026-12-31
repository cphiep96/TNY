//! Trang bảng: ngữ cảnh dùng chung ([`BoardCtx`]), phần đầu và các chế độ xem.

pub mod ai;
mod calendar;
mod card;
mod filter;
mod kanban;
mod menu;
mod report;
mod rules;
mod share;
mod stats;
mod table;
mod tile;
mod timeline;

use crate::{
    Route,
    components::button::{Button, ButtonVariant},
    state::{Loaded, Store, use_loaded, use_store},
    ui::{Avatars, IconButton, LoadError, Pop},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
pub use filter::Filter;
pub use menu::MenuTab;
use serde_json::Value;
use std::{collections::BTreeSet, rc::Rc};
use tny_shared::*;

/// Ngữ cảnh của bảng đang mở. Lấy bằng `use_board()` ở mọi thành phần bên trong trang bảng.
#[derive(Clone, Copy)]
pub struct BoardCtx {
    pub store: Store,
    pub filter: Signal<Filter>,
    /// Bảng điều khiển bên phải đang mở ở mục nào.
    pub menu: Signal<Option<MenuTab>>,
    /// Id các danh sách đang thu gọn ở chế độ Bảng.
    pub folded: Signal<BTreeSet<String>>,
    loaded: Loaded<Rc<Board>>,
}

pub fn use_board() -> BoardCtx {
    use_context()
}

impl BoardCtx {
    /// Dữ liệu bảng hiện tại (đăng ký theo dõi thay đổi). Chỉ gọi khi bảng đã tải xong,
    /// điều luôn đúng với mọi thành phần con của trang bảng.
    pub fn get(&self) -> Rc<Board> {
        self.loaded.data.read().clone().expect("bảng đã tải")
    }

    /// Gửi lệnh rồi tải lại bảng. Lỗi được hiện thông báo; trả `None` khi lỗi.
    pub async fn exec(&self, cmd: Cmd) -> Option<Value> {
        let r = self.store.exec(cmd).await;
        self.loaded.reload();
        r
    }

    /// Như `exec` nhưng không chờ kết quả.
    pub fn run(&self, cmd: Cmd) {
        let ctx = *self;
        // Chạy ở phạm vi gốc: menu gọi lệnh có thể đóng trước khi lệnh xong.
        dioxus::core::spawn_forever(async move {
            ctx.exec(cmd).await;
        });
    }

    /// Sửa dữ liệu tại chỗ để giao diện phản hồi ngay, trong lúc lệnh thật đang chạy.
    /// Bỏ qua nếu trang bảng đã đóng.
    pub fn optimistic(&self, f: impl FnOnce(&mut Board)) {
        let mut data = self.loaded.data;
        if let Ok(mut d) = data.try_write()
            && let Some(b) = d.as_mut()
        {
            f(Rc::make_mut(b));
        }
    }

    /// Thu gọn hoặc mở các danh sách; nhớ theo từng bảng trong trình duyệt này.
    pub fn fold(&self, lists: &[String], on: bool) {
        let mut folded = self.folded;
        {
            let mut f = folded.write();
            for l in lists {
                if on {
                    f.insert(l.clone());
                } else {
                    f.remove(l);
                }
            }
        }
        let b = self.get();
        // Không giữ lại id của danh sách đã bị xóa.
        let keep: Vec<String> = folded.peek().iter().filter(|l| b.list(l).is_some()).cloned().collect();
        if let Some(s) = storage() {
            let _ = if keep.is_empty() { s.remove_item(&fold_key(&b.id)) } else { s.set_item(&fold_key(&b.id), &keep.join(",")) };
        }
    }

    pub fn fold_all(&self, on: bool) {
        let ids: Vec<String> = self.get().open_lists().into_iter().map(|l| l.id.clone()).collect();
        self.fold(&ids, on);
    }

    pub fn reload(&self) {
        self.loaded.reload();
    }

    /// Mở thẻ, giữ nguyên chế độ xem.
    pub fn open_card(&self, id: &str) {
        self.goto(None, id);
    }
    pub fn close_card(&self) {
        self.goto(None, "");
    }
    fn goto(&self, view: Option<&str>, card: &str) {
        if let Route::BoardPage { id, view: cur, .. } = router().current::<Route>() {
            navigator().push(Route::BoardPage { id, view: view.map_or(cur, String::from), card: card.into() });
        }
    }
    /// Thẻ khớp bộ lọc hiện tại, chưa lưu trữ, nằm trong danh sách chưa lưu trữ.
    pub fn visible_cards(&self) -> Vec<Card> {
        let (b, f) = (self.get(), self.filter.read());
        b.open_cards().into_iter().filter(|c| f.matches(c, &b)).cloned().collect()
    }
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok()?
}
fn fold_key(board: &str) -> String {
    format!("tny-folded:{board}")
}
fn saved_folds(board: &str) -> BTreeSet<String> {
    let s = storage().and_then(|s| s.get_item(&fold_key(board)).ok().flatten()).unwrap_or_default();
    s.split(',').filter(|x| !x.is_empty()).map(String::from).collect()
}

/// Nhãn của thẻ theo thứ tự trên bảng.
pub fn labels_of(b: &Board, c: &Card) -> Vec<Label> {
    b.labels.iter().filter(|l| c.labels.contains(&l.id)).cloned().collect()
}
pub fn members_of(b: &Board, c: &Card) -> Vec<User> {
    b.members.iter().filter(|m| c.members.contains(&m.user.id)).map(|m| m.user.clone()).collect()
}

#[component]
pub fn BoardPage(id: String, view: String, card: String) -> Element {
    let mut store = use_store();
    let loaded = use_loaded::<Rc<Board>>(format!("/boards/{id}"));
    let ctx = use_context_provider(|| BoardCtx { store, filter: Signal::new(Filter::default()), menu: Signal::new(None), folded: Signal::new(BTreeSet::new()), loaded });

    let opened = id.clone();
    use_effect(use_reactive!(|opened| {
        let mut c = ctx;
        c.folded.set(saved_folds(&opened));
        c.filter.set(Filter::default());
        c.menu.set(None);
    }));
    let screen = (Some(id.clone()), Some(card.clone()).filter(|c| !c.is_empty()));
    use_effect(use_reactive!(|screen| store.screen.set(screen)));
    use_drop(move || store.screen.set((None, None)));
    // Người khác (hoặc AI, MCP, quy tắc tự động) thay đổi bảng thì tải lại.
    let watch = id.clone();
    use_effect(use_reactive!(|watch| {
        let e = store.board_event.read();
        if e.0 == watch || e.0 == "*" {
            loaded.reload();
        }
    }));

    let data = loaded.data.read().clone();
    let error = loaded.error.read().clone();
    let Some(b) = data.filter(|b| b.id == id) else {
        return match error {
            Some(e) => rsx! {
                LoadError { message: e, onretry: move |_| loaded.reload() }
            },
            None => rsx! {
                div { class: "kan-skel", aria_busy: true, aria_label: "Đang tải bảng",
                    for h in [320, 210, 260] {
                        div { class: "skel", style: "height: {h}px" }
                    }
                }
            },
        };
    };
    let bg = crate::ui::board_bg(&b.id, &b.background);
    rsx! {
        crate::ui::PageTitle { text: "{b.name}" }
        div { class: "board {bg.0}", style: "{bg.1}",
            Header { view: view.clone() }
            if b.closed {
                div { class: "board-note", role: "status",
                    lucide::Archive { size: "16px" }
                    span { "Bảng này đã đóng, chỉ xem được." }
                    if b.is_admin() {
                        button { r#type: "button", class: "btn-line",
                            onclick: move |_| ctx.run(Cmd::UpdateBoard { id: ctx.get().id.clone(), patch: BoardPatch { closed: Some(false), ..Default::default() } }),
                            "Mở lại bảng"
                        }
                    }
                }
            } else if b.can_join && !b.joined && b.role < BoardRole::Member {
                div { class: "board-note", role: "status",
                    span { "Bạn đang xem bảng này. Tham gia để thêm và sửa thẻ." }
                    button { r#type: "button", class: "btn-line", onclick: move |_| ctx.run(Cmd::JoinBoard { id: ctx.get().id.clone() }), "Tham gia bảng" }
                }
            }
            div { class: "board-body",
                match view.as_str() {
                    "table" => rsx! { table::TableView {} },
                    "calendar" => rsx! { calendar::CalendarView {} },
                    "timeline" => rsx! { timeline::TimelineView {} },
                    "stats" => rsx! { stats::StatsView {} },
                    "report" => rsx! { report::ReportView {} },
                    _ => rsx! { kanban::Kanban {} },
                }
            }
        }
        if !card.is_empty() {
            card::CardDialog { key: "{card}", id: card.clone() }
        }
        menu::BoardMenu {}
    }
}

const VIEWS: [(&str, &str); 6] = [("", "Bảng"), ("table", "Danh sách"), ("calendar", "Lịch"), ("timeline", "Dòng thời gian"), ("stats", "Thống kê"), ("report", "Báo cáo")];

#[component]
fn ViewIcon(view: &'static str) -> Element {
    match view {
        "table" => rsx! { lucide::Table2 { size: "15px" } },
        "calendar" => rsx! { lucide::CalendarDays { size: "15px" } },
        "timeline" => rsx! { lucide::ChartNoAxesGantt { size: "15px" } },
        "stats" => rsx! { lucide::ChartColumn { size: "15px" } },
        "report" => rsx! { lucide::FileText { size: "15px" } },
        _ => rsx! { lucide::SquareKanban { size: "15px" } },
    }
}

/// Phần đầu bảng. Các mức thu gọn theo bề rộng thật của vùng này (container query trong board.css),
/// vì thanh bên và khung trợ lý có thể đang mở hoặc đóng.
#[component]
fn Header(view: String) -> Element {
    let mut ctx = use_board();
    let b = ctx.get();
    let active = ctx.filter.read().count();
    let people: Vec<User> = b.members.iter().map(|m| m.user.clone()).collect();
    let (id, starred) = (b.id.clone(), b.starred);
    // Người xem bảng công khai của nơi khác không mở được trang không gian làm việc.
    let inside = ctx.store.home.read().iter().flat_map(|h| &h.workspaces).any(|w| w.id == b.workspace_id);
    let vis = match b.visibility {
        Visibility::Private => "Riêng tư: chỉ thành viên bảng xem được",
        Visibility::Workspace => "Cả không gian làm việc xem được",
        Visibility::Public => "Công khai: ai có liên kết cũng xem được",
    };
    rsx! {
        header { class: "board-head",
            div { class: "board-title",
                if inside {
                    Link { to: Route::WorkspacePage { id: b.workspace_id.clone() }, class: "board-ws truncate", title: "Mở không gian {b.workspace_name}", "{b.workspace_name}" }
                } else {
                    span { class: "board-ws truncate", title: "{b.workspace_name}", "{b.workspace_name}" }
                }
                div { class: "board-line",
                    BoardName { name: b.name.clone(), editable: b.is_admin() && !b.closed }
                    IconButton { label: if starred { "Bỏ gắn sao" } else { "Gắn sao" }, class: if starred { "small starred" } else { "small" },
                        onclick: move |_| {
                            ctx.optimistic(|b| b.starred = !starred);
                            ctx.run(Cmd::StarBoard { id: id.clone(), starred: !starred });
                        },
                        lucide::Star { size: "16px", fill: if starred { "currentColor" } else { "none" } }
                    }
                    IconButton { label: "{vis}", class: "small", onclick: move |_| ctx.menu.set(Some(MenuTab::About)),
                        match b.visibility {
                            Visibility::Private => rsx! { lucide::Lock { size: "14px" } },
                            Visibility::Workspace => rsx! { lucide::Users { size: "14px" } },
                            Visibility::Public => rsx! { lucide::Globe { size: "14px" } },
                        }
                    }
                }
            }
            nav { class: "views", aria_label: "Chế độ xem",
                for (v , label) in VIEWS {
                    button { key: "{v}", r#type: "button", title: "{label}", aria_label: "{label}", aria_current: if v == view { "page" }, onclick: move |_| ctx.goto(Some(v), ""),
                        ViewIcon { view: v }
                        span { "{label}" }
                    }
                }
            }
            div { class: "row board-tools",
                Avatars { users: people, max: 3 }
                Pop { class: "btn-ghost", label: "Chia sẻ bảng", title: "Thành viên bảng", width: "lg", trigger: rsx! { lucide::UserPlus { size: "16px" } span { class: "tool-text tool-share", "Chia sẻ" } },
                    share::Share {}
                }
                Pop { class: if active > 0 { "btn-ghost on" } else { "btn-ghost" }, label: if active > 0 { "Lọc thẻ, đang dùng {active} điều kiện" } else { "Lọc thẻ" }, title: "Lọc thẻ",
                    trigger: rsx! {
                        lucide::ListFilter { size: "16px" }
                        span { class: "tool-text", "Lọc" }
                        if active > 0 { span { class: "num tool-count", "{active}" } }
                    },
                    filter::FilterPanel {}
                }
                if active > 0 {
                    IconButton { label: "Bỏ lọc", onclick: move |_| ctx.filter.set(Filter::default()), lucide::FunnelX { size: "16px" } }
                }
                IconButton { label: "Menu bảng", onclick: move |_| ctx.menu.set(Some(MenuTab::About)), lucide::Ellipsis { size: "18px" } }
            }
        }
    }
}

#[component]
fn BoardName(name: String, editable: bool) -> Element {
    let ctx = use_board();
    let mut editing = use_signal(|| false);
    let mut draft = use_signal(String::new);
    let mut save = move || {
        editing.set(false);
        let v = draft.read().trim().to_owned();
        if !v.is_empty() && v != ctx.get().name {
            ctx.optimistic(|b| b.name = v.clone());
            ctx.run(Cmd::UpdateBoard { id: ctx.get().id.clone(), patch: BoardPatch { name: Some(v), ..Default::default() } });
        }
    };
    rsx! {
        if editing() {
            input { class: "board-name-input", aria_label: "Tên bảng", value: "{draft}", maxlength: 200,
                oninput: move |e| draft.set(e.value()),
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                onfocusout: move |_| if editing() { save() },
                onkeydown: move |e| match e.key() {
                    Key::Escape => editing.set(false),
                    Key::Enter if !e.is_composing() => save(),
                    _ => {}
                },
            }
        } else if editable {
            h1 { button { r#type: "button", class: "board-name", title: "{name} (bấm để đổi tên)", onclick: move |_| { draft.set(name.clone()); editing.set(true); }, "{name}" } }
        } else {
            h1 { class: "board-name", title: "{name}", "{name}" }
        }
    }
}

/// Nút viền nhỏ dùng trong các biểu mẫu của bảng.
#[component]
pub fn SmallButton(onclick: EventHandler<()>, #[props(default)] disabled: bool, children: Element) -> Element {
    rsx! {
        Button { variant: ButtonVariant::Outline, disabled, onclick: move |_| onclick.call(()), {children} }
    }
}
