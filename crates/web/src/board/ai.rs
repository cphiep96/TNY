//! Khung trợ lý AI. Nằm ở khung ứng dụng nên có mặt trên mọi trang, không chỉ trang bảng.

use crate::{
    api,
    components::button::{Button, ButtonSize, ButtonVariant},
    state::{Store, use_loaded, use_store},
    time,
    ui::{Confirm, Empty, IconButton, LoadError, Markdown},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use gloo_timers::future::TimeoutFuture;
use tny_shared::*;
use wasm_bindgen::JsCast;

/// Cuộc trò chuyện đang mở. Đặt ngoài component để câu trả lời vẫn chạy tiếp khi đóng khung.
#[derive(Clone, PartialEq, Default)]
struct Chat {
    /// Chưa có khi chưa gửi tin nào.
    id: Option<String>,
    items: Vec<ChatItem>,
    busy: bool,
    stopped: bool,
    error: Option<String>,
}

static CHAT: GlobalSignal<Chat> = Signal::global(Chat::default);
static ABORT: GlobalSignal<Option<web_sys::AbortController>> = Signal::global(|| None);
/// Tin nhắn đang gõ dở.
static DRAFT: GlobalSignal<String> = Signal::global(String::new);

const LOG: &str = "ai-log";
const INPUT: &str = "ai-input";
/// Máy chủ lưu lỗi vào lịch sử dưới dạng câu trả lời có tiền tố này.
const FAILED: &str = "⚠ ";
const STOPPED: &str = "Đã dừng theo yêu cầu.";

fn send(store: Store, text: &str) {
    let text = text.trim().to_owned();
    if text.is_empty() || CHAT.peek().busy {
        return;
    }
    let Ok(abort) = web_sys::AbortController::new() else { return store.error("Trình duyệt quá cũ. Hãy cập nhật rồi thử lại.") };
    let (board_id, card_id) = store.screen.peek().clone();
    let req = {
        let mut c = CHAT.write();
        c.items.push(ChatItem::User { text: text.clone() });
        (c.busy, c.stopped, c.error) = (true, false, None);
        ChatRequest { chat_id: c.id.clone(), board_id, card_id, message: text }
    };
    *ABORT.write() = Some(abort.clone());
    dioxus::core::spawn_forever(async move {
        let mut done = false;
        let r = api::chat(&req, &abort, |e| {
            let mut c = CHAT.write();
            match e {
                ChatEvent::Start { chat_id } => c.id = Some(chat_id),
                ChatEvent::Text { delta } => match c.items.last_mut() {
                    Some(ChatItem::Assistant { text }) => text.push_str(&delta),
                    _ => c.items.push(ChatItem::Assistant { text: delta }),
                },
                ChatEvent::ToolStart { id, label } => c.items.push(ChatItem::Tool { id, label, ok: None }),
                ChatEvent::ToolEnd { id, ok } => {
                    for i in c.items.iter_mut().rev() {
                        if let ChatItem::Tool { id: x, ok: state, .. } = i
                            && *x == id
                        {
                            *state = Some(ok);
                            break;
                        }
                    }
                }
                ChatEvent::Error { message } => c.error = Some(message),
                ChatEvent::Done => done = true,
            }
        })
        .await;
        let mut c = CHAT.write();
        c.busy = false;
        c.stopped = abort.signal().aborted();
        if let Err(e) = r {
            c.error = Some(e);
        } else if !done && !c.stopped && c.error.is_none() {
            c.error = Some("Mất kết nối khi trợ lý đang trả lời. Hãy gửi lại.".into());
        }
    });
}

fn stop() {
    if let Some(a) = ABORT.peek().as_ref() {
        a.abort();
    }
}

/// Gửi lại câu hỏi gần nhất sau khi lỗi.
fn retry(store: Store) {
    let last = CHAT.peek().items.iter().rposition(|i| matches!(i, ChatItem::User { .. }));
    let Some(i) = last else { return };
    let ChatItem::User { text } = CHAT.peek().items[i].clone() else { return };
    // Chưa có phản hồi nào thì thay câu cũ, tránh hiện hai lần.
    if i + 1 == CHAT.peek().items.len() {
        CHAT.write().items.pop();
    }
    send(store, &text);
}

fn element(id: &str) -> Option<web_sys::HtmlElement> {
    web_sys::window()?.document()?.get_element_by_id(id)?.dyn_into().ok()
}

fn scroll_end() {
    if let Some(e) = element(LOG) {
        e.set_scroll_top(e.scroll_height());
    }
}

fn focus_input() {
    if let Some(e) = element(INPUT) {
        let _ = e.focus();
    }
}

#[component]
pub fn AiPanel() -> Element {
    let mut store = use_store();
    let mut history = use_signal(|| false);
    let enabled = store.ai_enabled();
    let (busy, fresh) = {
        let c = CHAT.read();
        (c.busy, c.items.is_empty())
    };
    let wait = "Đang trả lời. Bấm Dừng trước";
    rsx! {
        aside { class: "ai", aria_label: "Trợ lý AI",
            onkeydown: move |e| {
                let asking = || web_sys::window().and_then(|w| w.document()).and_then(|d| d.query_selector("[role='alertdialog']").ok().flatten()).is_some();
                if e.key() == Key::Escape && !e.is_composing() && !asking() {
                    e.prevent_default();
                    store.ai_open.set(false);
                }
            },
            header { class: "ai-head",
                h2 { class: "grow truncate", if history() { "Các cuộc trò chuyện" } else { "Trợ lý AI" } }
                if enabled {
                    IconButton { label: if busy { wait } else { "Cuộc trò chuyện mới" }, disabled: busy || (fresh && !history()),
                        onclick: move |_| {
                            *CHAT.write() = Chat::default();
                            history.set(false);
                            focus_input();
                        },
                        lucide::SquarePen { size: "17px" }
                    }
                    IconButton { label: if history() { "Quay lại cuộc trò chuyện" } else if busy { wait } else { "Xem các cuộc trò chuyện trước" }, disabled: busy && !history(), class: if history() { "on" } else { "" },
                        onclick: move |_| history.toggle(),
                        lucide::History { size: "17px" }
                    }
                }
                IconButton { label: "Đóng trợ lý AI", onclick: move |_| store.ai_open.set(false), lucide::X { size: "18px" } }
            }
            if !enabled {
                AiOff {}
            } else if history() {
                Chats { onopen: move |_| history.set(false) }
            } else {
                Talk {}
            }
        }
    }
}

/// Chưa cấu hình mô hình: quản trị hệ thống có nút mở thẳng trang cấu hình, người khác biết cần hỏi ai.
#[component]
fn AiOff() -> Element {
    let store = use_store();
    let me = store.me.read().clone();
    let admin = me.as_ref().is_some_and(|m| m.site_admin);
    let names = me.map(|m| m.admins.join(", ")).unwrap_or_default();
    if admin {
        return rsx! {
            Empty { title: "Trợ lý AI chưa được bật", hint: "Nhập API key và chọn mô hình để mọi người trong tổ chức dùng được trợ lý.",
                Link { class: "btn-create", to: crate::Route::Admin { tab: "ai".into() }, "Cấu hình mô hình AI" }
            }
        };
    }
    rsx! {
        Empty { title: "Trợ lý AI chưa được bật",
            hint: if names.is_empty() { "Chỉ quản trị hệ thống mới bật được. Các chức năng khác vẫn dùng bình thường.".to_owned() } else { format!("Chỉ quản trị hệ thống mới bật được. Hãy nhờ {names}. Các chức năng khác vẫn dùng bình thường.") }
        }
    }
}

/// Tên bảng đang mở, tra từ trang chủ; bảng công khai của nơi khác thì không có tên.
fn board_name(store: Store, id: &str) -> Option<String> {
    store.home.read().iter().flat_map(|h| &h.workspaces).flat_map(|w| &w.boards).find(|b| b.id == id).map(|b| b.name.clone())
}

#[component]
fn Talk() -> Element {
    let store = use_store();
    let mut at_end = use_signal(|| true);
    // Có nội dung mới thì cuộn theo, trừ khi người dùng đang đọc phía trên.
    use_effect(move || {
        let _ = CHAT.read();
        if *at_end.peek() {
            spawn(async {
                // Đợi Markdown vẽ xong mới biết chiều cao thật.
                TimeoutFuture::new(16).await;
                scroll_end();
            });
        }
    });
    let mut ask = move |text: String| {
        at_end.set(true);
        send(store, &text);
    };
    let mut submit = move || {
        if !CHAT.peek().busy {
            let text = std::mem::take(&mut *DRAFT.write());
            ask(text);
        }
    };
    let c = CHAT.read();
    let (busy, empty) = (c.busy, c.items.is_empty());
    let waiting = busy && !matches!(c.items.last(), Some(ChatItem::Assistant { .. } | ChatItem::Tool { ok: None, .. }));
    let context = match store.screen.read().clone() {
        (Some(b), card) => {
            let b = board_name(store, &b).map_or("bảng này".to_owned(), |n| format!("bảng {n}"));
            if card.is_some() { format!("Đang xem một thẻ trong {b}") } else { format!("Đang xem {b}") }
        }
        _ => "Shift+Enter để xuống dòng".into(),
    };
    rsx! {
        div { id: LOG, class: "ai-log", role: "log", aria_label: "Nội dung trò chuyện", aria_busy: busy, tabindex: "0",
            onscroll: move |_| {
                if let Some(e) = element(LOG) {
                    let end = e.scroll_height() - e.scroll_top() - e.client_height() < 40;
                    if *at_end.peek() != end {
                        at_end.set(end);
                    }
                }
            },
            if empty {
                Ideas { onask: ask }
            }
            for (i , item) in c.items.iter().cloned().enumerate() {
                Item { key: "{i}", item, busy }
            }
            if waiting {
                p { class: "ai-step", span { class: "spin", lucide::LoaderCircle { size: "14px" } } "Đang suy nghĩ" }
            }
            if let Some(e) = c.error.clone() {
                div { class: "ai-error", role: "alert",
                    p { "{e}" }
                    button { r#type: "button", class: "btn-line", disabled: busy, onclick: move |_| { at_end.set(true); retry(store); }, lucide::RotateCcw { size: "15px" } "Gửi lại câu hỏi" }
                }
            } else if c.stopped {
                p { class: "ai-step", "Đã dừng. Những việc đã làm xong vẫn giữ nguyên." }
            }
        }
        form { class: "ai-form",
            onsubmit: move |e| { e.prevent_default(); submit(); },
            if !at_end() {
                button { r#type: "button", class: "btn-line ai-down", onclick: move |_| { at_end.set(true); scroll_end(); }, lucide::ArrowDown { size: "15px" } "Xuống cuối" }
            }
            textarea { id: INPUT, class: "input", rows: 2, maxlength: 20000, aria_label: "Tin nhắn cho trợ lý", placeholder: "Hỏi hoặc giao việc cho trợ lý", value: "{DRAFT}",
                onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                oninput: move |e| *DRAFT.write() = e.value(),
                onkeydown: move |e| {
                    // Đang gõ dấu tiếng Việt bằng bộ gõ thì Enter chỉ kết thúc từ.
                    if e.key() == Key::Enter && !e.modifiers().shift() && !e.is_composing() {
                        e.prevent_default();
                        submit();
                    }
                },
            }
            div { class: "row",
                span { class: "option-hint grow truncate", title: "{context}", "{context}" }
                if busy {
                    Button { r#type: "button", variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| stop(), lucide::Square { size: "14px" } "Dừng" }
                } else {
                    Button { r#type: "submit", size: ButtonSize::Sm, disabled: DRAFT.read().trim().is_empty(), lucide::ArrowUp { size: "15px" } "Gửi" }
                }
            }
        }
    }
}

#[component]
fn Item(item: ChatItem, busy: bool) -> Element {
    match item {
        ChatItem::User { text } => rsx! {
            div { class: "ai-me", span { class: "sr", "Bạn: " } "{text}" }
        },
        ChatItem::Assistant { text } => match text.strip_prefix(FAILED) {
            Some(STOPPED) => rsx! {
                p { class: "ai-step", {STOPPED} }
            },
            Some(e) => rsx! {
                div { class: "ai-error", p { "{e}" } }
            },
            None => rsx! {
                div { class: "ai-say", span { class: "sr", "Trợ lý: " } Markdown { text } }
            },
        },
        ChatItem::Tool { label, ok, .. } => {
            let (state, icon) = match ok {
                Some(true) => ("đã xong", rsx! { lucide::Check { size: "14px" } }),
                Some(false) => ("không làm được", rsx! { lucide::X { size: "14px" } }),
                None if busy => ("đang làm", rsx! { span { class: "spin", lucide::LoaderCircle { size: "14px" } } }),
                None => ("đã dừng", rsx! { lucide::Square { size: "12px" } }),
            };
            rsx! {
                p { class: "ai-step", "data-ok": ok.map(|v| v.to_string()),
                    {icon}
                    span { class: "truncate", title: "{label}", "{label}" }
                    if ok == Some(true) { span { class: "sr", "{state}" } } else { span { class: "ai-state", "{state}" } }
                }
            }
        }
    }
}

/// Gợi ý: (nội dung hiện, câu gửi đi, gửi luôn hay để người dùng điền tiếp).
type Idea = (&'static str, &'static str, bool);

const ON_CARD: [Idea; 4] = [
    ("Chia thẻ này thành các bước nhỏ", "Chia thẻ này thành các bước nhỏ và thêm vào thẻ dưới dạng danh sách việc.", true),
    ("Tóm tắt thẻ này và chỗ đang vướng", "Tóm tắt tình trạng thẻ này: đã làm gì, đang vướng gì, việc tiếp theo là gì.", true),
    ("Viết lại mô tả cho dễ hiểu", "Viết lại mô tả của thẻ này cho rõ mục tiêu và tiêu chí hoàn thành, giữ đủ thông tin đang có.", true),
    ("Báo cáo tiến độ cả bảng", "Báo cáo tiến độ của bảng này: việc đã xong, đang làm, quá hạn và rủi ro.", true),
];
const ON_BOARD: [Idea; 4] = [
    ("Báo cáo tiến độ bảng này", "Báo cáo tiến độ của bảng này: việc đã xong, đang làm, quá hạn và rủi ro.", true),
    ("Tìm việc quá hạn hoặc chưa giao ai", "Liệt kê các thẻ quá hạn và các thẻ chưa giao ai trong bảng này, kèm đề xuất xử lý. Chưa sửa gì cả.", true),
    ("Xem ai đang có nhiều việc nhất", "Thống kê số thẻ chưa xong của từng người trong bảng này và cho biết ai đang quá tải.", true),
    ("Tạo thẻ từ biên bản họp", "Đọc biên bản họp sau và tạo thẻ cho từng việc cần làm trong bảng này, kèm người phụ trách và hạn chót nếu có:\n\n", false),
];
const ANYWHERE: [Idea; 3] = [
    ("Việc nào của tôi cần làm trước", "Xem các thẻ đang giao cho tôi và đề xuất thứ tự nên làm, ưu tiên việc quá hạn và sắp đến hạn.", true),
    ("Tìm việc quá hạn trong mọi bảng", "Tìm các thẻ quá hạn trong các bảng của tôi, nhóm theo bảng.", true),
    ("Tạo bảng cho một dự án mới", "Tạo bảng mới cho dự án sau, gồm các danh sách và thẻ khởi đầu:\n\n", false),
];

#[component]
fn Ideas(onask: EventHandler<String>) -> Element {
    let store = use_store();
    let (title, ideas): (_, &[Idea]) = match *store.screen.read() {
        (_, Some(_)) => ("Bạn muốn làm gì với thẻ này?", &ON_CARD),
        (Some(_), None) => ("Bạn muốn làm gì với bảng này?", &ON_BOARD),
        _ => ("Tôi giúp gì được cho bạn?", &ANYWHERE),
    };
    rsx! {
        div { class: "ai-start",
            h3 { "{title}" }
            ul {
                for (label , text , now) in ideas.iter().copied() {
                    li { key: "{label}",
                        button { r#type: "button",
                            onclick: move |_| {
                                if now {
                                    onask.call(text.to_owned());
                                } else {
                                    *DRAFT.write() = text.to_owned();
                                    focus_input();
                                }
                            },
                            span { class: "grow", "{label}" }
                            if now { lucide::ArrowUp { size: "15px" } } else { lucide::Pencil { size: "14px" } }
                        }
                    }
                }
            }
            p { class: "option-hint", "Trợ lý làm việc với đúng quyền của bạn. Thay đổi trợ lý thực hiện có hiệu lực ngay." }
        }
    }
}

/// Các cuộc trò chuyện đã lưu.
#[component]
fn Chats(onopen: EventHandler<()>) -> Element {
    let store = use_store();
    let list = use_loaded::<Vec<ChatSummary>>("/ai/chats".into());
    let mut opening = use_signal(|| None::<String>);
    let mut confirm = use_signal(|| false);
    let mut target = use_signal(|| None::<ChatSummary>);
    let mut open = move |id: String| {
        if opening.peek().is_some() {
            return;
        }
        opening.set(Some(id.clone()));
        spawn(async move {
            match api::get::<Vec<ChatItem>>(&format!("/ai/chats/{id}")).await {
                Ok(items) => {
                    *CHAT.write() = Chat { id: Some(id), items, ..Default::default() };
                    opening.set(None);
                    onopen.call(());
                }
                Err(e) => {
                    opening.set(None);
                    store.error(e);
                }
            }
        });
    };
    let data = list.data.read().clone();
    let error = list.error.read().clone();
    let gone = target.read().as_ref().map(|c| c.title.clone()).unwrap_or_default();
    let current = CHAT.read().id.clone();
    rsx! {
        div { class: "ai-log",
            match (data, error) {
                (Some(v), _) if v.is_empty() => rsx! {
                    Empty { title: "Chưa có cuộc trò chuyện nào", hint: "Các câu hỏi bạn gửi cho trợ lý sẽ được lưu ở đây. Chỉ mình bạn xem được." }
                },
                (Some(v), _) => rsx! {
                    ul { class: "ai-chats",
                        for c in v {
                            li { key: "{c.id}",
                                button { r#type: "button", class: "ai-chat", aria_current: if current.as_ref() == Some(&c.id) { "true" }, disabled: opening().is_some(), aria_busy: opening().as_ref() == Some(&c.id),
                                    onclick: { let id = c.id.clone(); move |_| open(id.clone()) },
                                    span { class: "truncate", "{c.title}" }
                                    span { class: "option-hint truncate",
                                        time { title: time::full(c.updated_at), {time::ago(c.updated_at)} }
                                        if let Some(n) = c.board_id.as_deref().and_then(|b| board_name(store, b)) { ", bảng {n}" }
                                    }
                                }
                                IconButton { label: "Xóa cuộc trò chuyện {c.title}", onclick: { let c = c.clone(); move |_| { target.set(Some(c.clone())); confirm.set(true); } }, lucide::Trash2 { size: "15px" } }
                            }
                        }
                    }
                },
                (None, Some(e)) => rsx! {
                    LoadError { message: e, onretry: move |_| list.reload() }
                },
                (None, None) => rsx! {
                    div { class: "stack", aria_busy: true, aria_label: "Đang tải các cuộc trò chuyện",
                        for i in 0..4 {
                            div { key: "{i}", class: "skel", style: "height: 46px" }
                        }
                    }
                },
            }
        }
        Confirm { open: confirm, title: "Xóa cuộc trò chuyện này?", action: "Xóa cuộc trò chuyện", body: "“{gone}” sẽ bị xóa vĩnh viễn. Những thay đổi trợ lý đã làm trên bảng vẫn giữ nguyên.",
            onconfirm: move |_| {
                let Some(c) = target.peek().clone() else { return };
                spawn(async move {
                    if store.exec(Cmd::DeleteChat { id: c.id.clone() }).await.is_some() {
                        if CHAT.peek().id.as_ref() == Some(&c.id) {
                            *CHAT.write() = Chat::default();
                        }
                        list.reload();
                    }
                });
            },
        }
    }
}
