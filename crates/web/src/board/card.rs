//! Hộp thoại chi tiết thẻ: thanh trên, tiêu đề, khung hai cột và ngữ cảnh dùng chung ([`CardCtx`]).

mod actions;
mod checks;
mod comments;
mod desc;
mod files;
mod props;

use super::{BoardCtx, use_board};
use crate::{
    Route, api,
    components::{
        button::{Button, ButtonSize, ButtonVariant},
        dialog::{Dialog, DialogTitle},
    },
    state::{Loaded, use_loaded},
    ui::{Confirm, IconButton, LoadError, Pop},
};
use dioxus::prelude::*;
use dioxus::web::{WebEventExt, WebFileExt};
use dioxus_icons::lucide;
use gloo_timers::future::TimeoutFuture;
use serde_json::Value;
use std::{cell::RefCell, collections::HashMap};
use tny_shared::*;
use wasm_bindgen::JsCast;

/// Câu hỏi xác nhận trước một việc không hoàn tác được.
#[derive(Clone, PartialEq)]
struct Ask {
    title: String,
    body: String,
    action: String,
    cmd: Cmd,
}

/// Ngữ cảnh của thẻ đang mở. Lấy bằng `use_card()`.
#[derive(Clone, Copy)]
struct CardCtx {
    board: BoardCtx,
    detail: Loaded<CardDetail>,
    id: Signal<String>,
    /// Tăng để tải lại chi tiết thẻ. Tác vụ nền chỉ chạm vào tín hiệu này, nên hộp thoại đóng rồi vẫn an toàn.
    bump: Signal<u64>,
    /// Yêu cầu đóng hộp thoại.
    closing: Signal<bool>,
    /// Tệp đang tải lên: (số thứ tự, tên).
    uploads: Signal<Vec<(u32, String)>>,
    /// Việc AI đang làm. Máy chủ chỉ nhận mỗi người một việc một lúc.
    ai_busy: Signal<Option<CardAi>>,
    ask: Signal<Option<Ask>>,
    ask_open: Signal<bool>,
}

fn use_card() -> CardCtx {
    use_context()
}

/// Ghi vào tín hiệu nếu thành phần sở hữu nó còn tồn tại.
fn put<T: 'static>(mut s: Signal<T>, v: T) -> bool {
    match s.try_write() {
        Ok(mut w) => {
            *w = v;
            true
        }
        Err(_) => false,
    }
}

impl CardCtx {
    fn id(&self) -> String {
        self.id.peek().clone()
    }

    /// Thẻ ở dạng tóm tắt: ưu tiên dữ liệu bảng vì nó được cập nhật ngay khi thao tác.
    fn card(&self) -> Option<Card> {
        let id = self.id.read();
        let from_board = self.board.get().cards.iter().find(|c| c.id == *id).cloned();
        from_board.or_else(|| self.detail.data.read().as_ref().map(|d| d.card.clone()))
    }

    /// Tìm người theo id trong thành viên bảng; người đang dùng có thể không nằm trong đó.
    fn user(&self, id: &str) -> Option<User> {
        let me = || self.board.store.me.read().as_ref().filter(|m| m.user.id == id).map(|m| m.user.clone());
        self.board.get().user(id).cloned().or_else(me)
    }

    fn refresh(&self) {
        let mut b = self.bump;
        if let Ok(mut n) = b.try_write() {
            *n += 1;
        }
    }

    /// Gửi lệnh rồi tải lại cả bảng lẫn chi tiết thẻ.
    async fn exec(&self, cmd: Cmd) -> Option<Value> {
        let r = self.board.exec(cmd).await;
        self.refresh();
        r
    }

    fn run(&self, cmd: Cmd) {
        let cc = *self;
        dioxus::core::spawn_forever(async move {
            cc.exec(cmd).await;
        });
    }

    fn patch(&self, patch: CardPatch) {
        self.run(Cmd::UpdateCard { id: self.id(), patch });
    }

    /// Sửa bản tóm tắt tại chỗ để giao diện phản hồi ngay.
    fn edit_card(&self, f: impl Fn(&mut Card)) {
        let id = self.id();
        self.board.optimistic(|b| {
            if let Some(c) = b.cards.iter_mut().find(|c| c.id == id) {
                f(c);
            }
        });
        self.edit_detail(|d| f(&mut d.card));
    }

    fn edit_detail(&self, f: impl FnOnce(&mut CardDetail)) {
        let mut data = self.detail.data;
        if let Some(d) = data.write().as_mut() {
            f(d);
        }
    }

    fn confirm(&self, title: impl Into<String>, body: impl Into<String>, action: impl Into<String>, cmd: Cmd) {
        let (mut ask, mut open) = (self.ask, self.ask_open);
        ask.set(Some(Ask { title: title.into(), body: body.into(), action: action.into(), cmd }));
        open.set(true);
    }

    fn close(&self) {
        put(self.closing, true);
    }

    /// Tải lần lượt từng tệp lên thẻ, kể cả khi hộp thoại đã đóng.
    fn upload(&self, files: Vec<web_sys::File>) {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let (cc, card) = (*self, self.id());
        let mut uploads = self.uploads;
        let jobs: Vec<(u32, web_sys::File)> =
            files.into_iter().map(|f| (NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed), f)).collect();
        uploads.write().extend(jobs.iter().map(|(n, f)| (*n, f.name())));
        dioxus::core::spawn_forever(async move {
            for (n, file) in jobs {
                if let Err(e) = api::upload(&card, file).await {
                    cc.board.store.error(e);
                }
                if let Ok(mut u) = uploads.try_write() {
                    u.retain(|x| x.0 != n);
                }
                cc.refresh();
            }
        });
    }

    /// Nhờ AI làm một việc với thẻ. Lỗi được hiện thông báo.
    async fn ask_ai(&self, action: CardAi) -> Option<CardAiResult> {
        let mut busy = self.ai_busy;
        busy.set(Some(action));
        let r = api::post("/ai/card", &CardAiRequest { card_id: self.id(), action }).await;
        busy.set(None);
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.board.store.error(e);
                None
            }
        }
    }
}

thread_local! {
    /// Nội dung đang soạn dở, giữ lại khi lỡ đóng thẻ. Khóa: `desc:<thẻ>`, `new:<thẻ>`, `edit:<bình luận>`.
    static DRAFTS: RefCell<HashMap<String, String>> = RefCell::default();
}

fn draft(key: &str) -> Option<String> {
    DRAFTS.with_borrow(|d| d.get(key).cloned())
}
fn keep_draft(key: &str, text: &str) {
    DRAFTS.with_borrow_mut(|d| if text.trim().is_empty() { d.remove(key) } else { d.insert(key.to_owned(), text.to_owned()) });
}
fn drop_draft(key: &str) {
    DRAFTS.with_borrow_mut(|d| d.remove(key));
}

fn doc() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

fn focused() -> Option<web_sys::HtmlElement> {
    doc()?.active_element()?.dyn_into().ok()
}

/// Giữ phím này lại trong ô đang nhập. `stop_propagation` của Dioxus không chặn được bộ nghe Esc
/// mà Dialog gắn trên `document`, nên phải chặn cả sự kiện gốc.
fn swallow(e: &KeyboardEvent) {
    e.stop_propagation();
    if let Some(w) = e.try_as_web_event() {
        w.stop_propagation();
    }
}

fn open_pops() -> Vec<web_sys::Element> {
    let Some(list) = doc().and_then(|d| d.query_selector_all(".cd :popover-open").ok()) else { return vec![] };
    (0..list.length()).filter_map(|i| list.item(i)?.dyn_into().ok()).collect()
}

/// Dialog muốn đóng (Esc, bấm ra ngoài). Trả `true` nếu thao tác đó thật ra dành cho thứ khác:
/// bảng nổi đang mở thì đóng bảng nổi, bấm vào thông báo nổi thì bỏ qua.
fn not_for_dialog() -> bool {
    let pops = open_pops();
    for p in &pops {
        if let Ok(f) = js_sys::Reflect::get(p, &"hidePopover".into())
            && let Ok(f) = f.dyn_into::<js_sys::Function>()
        {
            let _ = f.call0(p);
        }
    }
    !pops.is_empty() || doc().and_then(|d| d.query_selector("[class*='dx-toast']:hover").ok().flatten()).is_some()
}

/// Đưa con trỏ bàn phím về phần tử đầu hoặc cuối của hộp thoại, để Tab chạy vòng bên trong.
fn wrap_focus(last: bool) {
    let _ = document::eval(&format!(
        "const r=[...document.querySelectorAll('.cd-in :is(button,a[href],input,select,textarea):not(:disabled)')].filter(e=>e.tabIndex>=0&&e.getClientRects().length);r.at({})?.focus()",
        if last { -1 } else { 0 }
    ));
}

fn drag_has_files(e: &DragEvent) -> bool {
    e.try_as_web_event().and_then(|w| w.data_transfer()).is_some_and(|t| t.types().includes(&"Files".into(), 0))
}

/// Tệp ảnh trong bộ nhớ tạm. Bỏ qua khi có kèm chữ (Excel và Word chép cả hai): lúc đó người dùng muốn dán chữ.
fn pasted_images(e: &ClipboardEvent) -> Vec<web_sys::File> {
    let Some(t) = e
        .try_as_web_event()
        .and_then(|w| js_sys::Reflect::get(&w, &"clipboardData".into()).ok())
        .and_then(|t| t.dyn_into::<web_sys::DataTransfer>().ok())
    else {
        return vec![];
    };
    if t.get_data("text/plain").is_ok_and(|s| !s.is_empty()) {
        return vec![];
    }
    let Some(files) = t.files() else { return vec![] };
    (0..files.length()).filter_map(|i| files.item(i)).filter(|f| f.type_().starts_with("image/")).collect()
}

#[component]
pub fn CardDialog(id: String) -> Element {
    let board = use_board();
    let detail = use_loaded::<CardDetail>(format!("/cards/{id}"));
    let cc = use_context_provider(|| CardCtx {
        board,
        detail,
        id: Signal::new(id.clone()),
        bump: Signal::new(0),
        closing: Signal::new(false),
        uploads: Signal::new(vec![]),
        ai_busy: Signal::new(None),
        ask: Signal::new(None),
        ask_open: Signal::new(false),
    });
    let mut dragging = use_signal(|| false);

    let board_id = board.get().id.clone();
    use_effect(use_reactive!(|board_id| {
        let hit = {
            let e = board.store.board_event.read();
            e.0 == board_id || e.0 == "*"
        };
        if hit {
            detail.reload();
        }
    }));
    use_effect(move || {
        if (cc.bump)() > 0 {
            detail.reload();
        }
    });
    use_effect(move || {
        if (cc.closing)() {
            spawn(async move {
                // Rời ô đang sửa trước để nó kịp lưu, rồi mới gỡ hộp thoại. Gọi blur ngoài vòng chạy
                // của Dioxus vì nó phát sự kiện focusout ngay lập tức.
                gloo_timers::callback::Timeout::new(0, || {
                    if let Some(el) = focused() {
                        let _ = el.blur();
                    }
                })
                .forget();
                TimeoutFuture::new(30).await;
                board.close_card();
            });
        }
    });
    // Trả con trỏ bàn phím về chỗ cũ khi đóng.
    let back = use_hook(focused);
    use_drop(move || {
        gloo_timers::callback::Timeout::new(0, move || {
            if let Some(el) = back.filter(|e| e.is_connected()) {
                let _ = el.focus();
            }
        })
        .forget();
    });

    let b = board.get();
    let card = cc.card();
    let data = detail.data.read().clone();
    let error = detail.error.read().clone();
    let can_edit = b.can_edit();
    let ask = cc.ask.read().clone();
    let elsewhere = card.as_ref().filter(|c| c.board_id != b.id).map(|c| c.board_id.clone());

    rsx! {
        Dialog {
            class: "cd", open: true, is_modal: false,
            on_open_change: move |open: bool| if !open && !not_for_dialog() { cc.close() },
            div { class: "cd-edge", tabindex: "0", onfocus: move |_| wrap_focus(true) }
            div {
                class: "cd-in",
                onkeydown: move |e| if e.key() == Key::Escape && !open_pops().is_empty() { swallow(&e) },
                onpaste: move |e| {
                    let files = pasted_images(&e);
                    if can_edit && !files.is_empty() {
                        e.prevent_default();
                        cc.upload(files);
                    }
                },
                ondragover: move |e| if drag_has_files(&e) {
                    e.prevent_default();
                    if can_edit && !dragging() { dragging.set(true) }
                },
                ondrop: move |e| if drag_has_files(&e) {
                    e.prevent_default();
                    dragging.set(false);
                    if can_edit {
                        cc.upload(e.data_transfer().files().iter().filter_map(|f| f.get_web_file()).collect());
                    }
                },
                Bar { card: card.clone().filter(|_| elsewhere.is_none()) }
                div { class: "cd-scroll", tabindex: "-1", onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                    match (card, elsewhere) {
                        (Some(c), Some(other)) => rsx! {
                            DialogTitle { class: "cd-name", "{c.title}" }
                            div { class: "empty",
                                p { class: "empty-title", "Thẻ này đang ở một bảng khác" }
                                Button {
                                    variant: ButtonVariant::Outline,
                                    onclick: move |_| { navigator().replace(Route::card(&other, &c.id)); },
                                    "Mở thẻ ở bảng đó"
                                }
                            }
                        },
                        (Some(c), None) => rsx! {
                            Cover { cover: c.cover.clone() }
                            if c.archived { Archived { card: c.clone(), can_edit } }
                            if let Some(e) = error.clone().filter(|_| data.is_some()) {
                                div { class: "notice warn cd-note", role: "alert",
                                    span { class: "grow", "Chưa cập nhật được thẻ, có thể bạn đang xem dữ liệu cũ. {e}" }
                                    button { r#type: "button", class: "btn-line", onclick: move |_| detail.reload(), "Tải lại" }
                                }
                            }
                            Title { card: c.clone(), can_edit }
                            div { class: "cd-cols",
                                div { class: "cd-main",
                                    match (data, error) {
                                        (Some(d), _) => rsx! {
                                            desc::Description { text: d.description.clone(), can_edit }
                                            checks::Checklists { lists: d.checklists.clone(), can_edit }
                                            files::Files { items: d.attachments.clone(), cover: c.cover.clone(), can_edit }
                                            comments::Talk { comments: d.comments.clone(), activity: d.activity.clone() }
                                        },
                                        (None, Some(e)) => rsx! {
                                            LoadError { message: e, onretry: move |_| detail.reload() }
                                        },
                                        (None, None) => rsx! { Loading {} },
                                    }
                                }
                                aside { class: "cd-side", aria_label: "Thuộc tính thẻ", props::Props { card: c } }
                            }
                        },
                        (None, _) => match error {
                            Some(e) => rsx! {
                                DialogTitle { class: "sr", "Không mở được thẻ" }
                                LoadError { message: e, onretry: move |_| detail.reload() }
                            },
                            None => rsx! {
                                DialogTitle { class: "sr", "Đang tải thẻ" }
                                Loading {}
                            },
                        },
                    }
                }
                if dragging() {
                    div { class: "cd-drop", ondragleave: move |_| dragging.set(false),
                        lucide::Upload { size: "24px" }
                        "Thả tệp vào đây để đính kèm"
                    }
                }
            }
            div { class: "cd-edge", tabindex: "0", onfocus: move |_| wrap_focus(false) }
            if let Some(a) = ask {
                Confirm {
                    open: cc.ask_open, title: a.title, body: a.body, action: a.action,
                    onconfirm: move |_| {
                        if matches!(a.cmd, Cmd::DeleteCard { .. }) {
                            // Thẻ sắp mất: đóng trước để không tải lại một thẻ không còn tồn tại.
                            cc.board.run(a.cmd.clone());
                            cc.close();
                        } else {
                            cc.run(a.cmd.clone());
                        }
                    },
                }
            }
        }
    }
}

#[component]
fn Loading() -> Element {
    rsx! {
        div { class: "cd-loading", aria_busy: true, aria_label: "Đang tải nội dung thẻ",
            for h in [18, 72, 18, 110] {
                div { key: "{h}", class: "skel", style: "height: {h}px" }
            }
        }
    }
}

/// Thanh trên: danh sách chứa thẻ, số thẻ, bình chọn, theo dõi, menu, đóng.
#[component]
fn Bar(card: Option<Card>) -> Element {
    let cc = use_card();
    let b = cc.board.get();
    rsx! {
        header { class: "cd-bar",
            if let Some(c) = card {
                {
                    let list = b.list(&c.list_id).map(|l| l.name.clone()).unwrap_or_default();
                    let (watching, voted, votes) = (c.watching, c.voted, c.votes);
                    rsx! {
                        if b.can_edit() {
                            Pop { class: "btn-ghost cd-list", title: "Chuyển thẻ", label: "Chuyển thẻ khỏi {list}",
                                trigger: rsx! { span { class: "truncate", "{list}" } lucide::ChevronDown { size: "16px" } },
                                actions::MoveForm { card: c.clone() }
                            }
                        } else {
                            span { class: "cd-list truncate", "{list}" }
                        }
                        span { class: "num muted", title: "Số thẻ", "#{c.number}" }
                        span { class: "grow" }
                        if b.can_comment() {
                            button {
                                r#type: "button", class: "btn-ghost", aria_pressed: voted, title: if voted { "Bỏ bình chọn" } else { "Bình chọn cho thẻ này" },
                                aria_label: "Bình chọn, hiện có {votes}",
                                onclick: move |_| {
                                    cc.edit_card(|c| { c.voted = !voted; c.votes = votes + if voted { -1 } else { 1 }; });
                                    cc.run(Cmd::VoteCard { id: cc.id(), on: !voted });
                                },
                                lucide::ThumbsUp { size: "16px" }
                                if votes > 0 { span { class: "num", "{votes}" } }
                            }
                        } else if votes > 0 {
                            span { class: "cd-votes num muted", title: "Bình chọn", lucide::ThumbsUp { size: "16px" } "{votes}" }
                        }
                        button {
                            r#type: "button", class: "btn-ghost", aria_pressed: watching, aria_label: "Theo dõi thẻ",
                            title: if watching { "Bỏ theo dõi thẻ" } else { "Nhận thông báo khi thẻ thay đổi" },
                            onclick: move |_| {
                                cc.edit_card(|c| c.watching = !watching);
                                cc.run(Cmd::WatchCard { id: cc.id(), on: !watching });
                            },
                            lucide::Eye { size: "16px" }
                            span { class: "hide-small", if watching { "Đang theo dõi" } else { "Theo dõi" } }
                        }
                        Pop { class: "icon-btn", label: "Thao tác khác với thẻ", title: "Thẻ", trigger: rsx! { lucide::Ellipsis { size: "18px" } },
                            actions::CardMenu { card: c }
                        }
                    }
                }
            } else {
                span { class: "grow" }
            }
            IconButton { label: "Đóng thẻ", onclick: move |_| cc.close(), lucide::X { size: "18px" } }
        }
    }
}

#[component]
fn Cover(cover: Option<String>) -> Element {
    match cover.as_deref().map(|c| (c, c.strip_prefix("att:"))) {
        Some((_, Some(att))) => rsx! { img { class: "cd-cover", src: "/api/files/{att}", alt: "Ảnh bìa của thẻ" } },
        Some((color, None)) => rsx! { div { class: "cd-stripe hue-{color}" } },
        None => rsx! {},
    }
}

#[component]
fn Archived(card: Card, can_edit: bool) -> Element {
    let cc = use_card();
    let title = card.title.clone();
    rsx! {
        div { class: "notice warn cd-note", role: "status",
            lucide::Archive { size: "16px" }
            span { class: "grow", "Thẻ này đã lưu trữ và không hiện trên bảng." }
            if can_edit {
                button { r#type: "button", class: "btn-line", onclick: move |_| actions::archive(cc, false), "Khôi phục thẻ" }
                button { r#type: "button", class: "btn-line cd-danger", onclick: move |_| actions::ask_delete(cc, &title), "Xóa vĩnh viễn" }
            }
        }
    }
}

#[component]
fn Title(card: Card, can_edit: bool) -> Element {
    let cc = use_card();
    let mut editing = use_signal(|| false);
    let done = card.done;
    rsx! {
        div { class: "cd-title",
            if can_edit || done {
                button {
                    r#type: "button", class: "tick", role: "checkbox", disabled: !can_edit, aria_checked: done, aria_label: "Hoàn thành thẻ",
                    title: if done { "Bỏ đánh dấu hoàn thành" } else { "Đánh dấu hoàn thành" },
                    onclick: move |_| {
                        cc.edit_card(|c| c.done = !done);
                        cc.patch(CardPatch { done: Some(!done), ..Default::default() });
                    },
                    if done { lucide::CircleCheck { size: "24px" } } else { lucide::Circle { size: "24px" } }
                }
            }
            DialogTitle { class: "cd-name",
                if editing() {
                    InlineEdit {
                        value: card.title.clone(), label: "Tên thẻ", max: 500,
                        onsave: move |v: String| {
                            cc.edit_card(|c| c.title = v.clone());
                            cc.patch(CardPatch { title: Some(v), ..Default::default() });
                        },
                        onclose: move |_| editing.set(false),
                    }
                } else if can_edit {
                    button { r#type: "button", class: "cd-text", title: "Đổi tên thẻ", onclick: move |_| editing.set(true), "{card.title}" }
                } else {
                    "{card.title}"
                }
            }
        }
    }
}

/// Ô sửa chữ tại chỗ: Enter hoặc rời ô thì lưu, Esc thì bỏ. Tự cao theo nội dung.
#[component]
fn InlineEdit(value: String, label: String, max: i64, onsave: EventHandler<String>, onclose: EventHandler<()>) -> Element {
    let old = use_hook(|| value.clone());
    let mut text = use_signal(|| value);
    let mut finished = use_signal(|| false);
    let finish = use_callback(move |save: bool| {
        if finished() {
            return;
        }
        finished.set(true);
        let v = text.peek().split_whitespace().collect::<Vec<_>>().join(" ");
        if save && !v.is_empty() && v != old {
            onsave.call(v);
        }
        onclose.call(());
    });
    rsx! {
        textarea {
            class: "cd-inline", rows: 1, aria_label: "{label}", maxlength: max, value: "{text}",
            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
            oninput: move |e| text.set(e.value()),
            onfocusout: move |_| finish.call(true),
            onkeydown: move |e| match e.key() {
                Key::Enter if !e.is_composing() => { e.prevent_default(); finish.call(true); leave(); }
                Key::Escape => { swallow(&e); finish.call(false); leave(); }
                _ => {}
            },
        }
    }
}

/// Nút nhờ AI. Ẩn khi máy chủ chưa bật trợ lý; khóa khi đang có một việc AI khác chạy.
#[component]
fn AiButton(action: CardAi, onclick: EventHandler<()>) -> Element {
    let cc = use_card();
    if !cc.board.store.ai_enabled() {
        return rsx! {};
    }
    let now = (cc.ai_busy)();
    let mine = now == Some(action);
    let label = match action {
        CardAi::Describe if mine => "Đang viết",
        CardAi::Checklist if mine => "Đang chia việc",
        CardAi::Summary if mine => "Đang tóm tắt",
        a => a.label(),
    };
    rsx! {
        Button {
            r#type: "button", variant: ButtonVariant::Ghost, size: ButtonSize::Sm, disabled: now.is_some(), aria_busy: mine,
            title: if now.is_some() && !mine { "Trợ lý AI đang làm một việc khác" } else { "Nhờ trợ lý AI" },
            onclick: move |_| onclick.call(()),
            if mine {
                span { class: "spin", lucide::LoaderCircle { size: "16px" } }
            } else {
                lucide::Sparkles { size: "16px" }
            }
            "{label}"
        }
    }
}

/// Dòng báo AI đang chạy, đặt ở chỗ kết quả sẽ hiện ra.
#[component]
fn AiWait(action: CardAi) -> Element {
    let cc = use_card();
    if (cc.ai_busy)() != Some(action) {
        return rsx! {};
    }
    rsx! {
        p { class: "cd-hint", role: "status", "Trợ lý AI đang đọc thẻ, thường mất 5 đến 30 giây. Bạn cứ làm việc khác, đừng đóng thẻ." }
    }
}

/// Rời ô đang nhập và đưa con trỏ bàn phím về khung thẻ.
fn leave() {
    let _ = document::eval("setTimeout(()=>document.querySelector('.cd-scroll')?.focus())");
}
