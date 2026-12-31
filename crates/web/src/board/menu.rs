//! Menu bảng: ngăn bên phải gồm thông tin, nhãn, trường, tự động hóa, hoạt động và mục đã lưu trữ.

use super::{BoardCtx, SmallButton, rules::Rules, use_board};
use crate::{
    Route, api,
    components::{
        button::{Button, ButtonVariant},
        switch::Switch,
        tabs::{TabContent, TabList, TabTrigger, Tabs, TabsVariant},
    },
    state::use_loaded,
    time,
    ui::{Avatar, ColorPicker, Confirm, Empty, IconButton, LabelChip, LoadError, Markdown, Submit, color_name},
};
use dioxus::prelude::*;
use dioxus::web::WebFileExt;
use dioxus_icons::lucide;
use gloo_events::EventListener;
use serde_json::Value;
use std::rc::Rc;
use tny_shared::*;
use wasm_bindgen::JsCast;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MenuTab {
    About,
    Labels,
    Fields,
    Rules,
    Activity,
    Archive,
}

const TABS: [(MenuTab, &str, &str); 6] = [
    (MenuTab::About, "about", "Thông tin"),
    (MenuTab::Labels, "labels", "Nhãn"),
    (MenuTab::Fields, "fields", "Trường"),
    (MenuTab::Rules, "rules", "Tự động"),
    (MenuTab::Activity, "activity", "Hoạt động"),
    (MenuTab::Archive, "archive", "Lưu trữ"),
];

/// Số dòng tối đa mỗi lần trong mục lưu trữ; nhiều hơn thì mời tìm kiếm.
const MAX_ROWS: usize = 100;
/// Số hoạt động máy chủ trả mỗi trang.
const PAGE: usize = 50;

/// Bản nháp mô tả (id bảng, nội dung): giữ lại nếu lỡ đóng menu khi đang viết.
static DESC: GlobalSignal<Option<(String, String)>> = Signal::global(|| None);

/// Như `ctx.exec` nhưng trả lỗi về để biểu mẫu tự hiển thị cạnh ô nhập.
pub(super) async fn submit(ctx: BoardCtx, cmd: Cmd) -> api::Res<Value> {
    let r = api::cmd(&cmd).await;
    ctx.reload();
    r
}

/// Ô chọn có nhãn. `value` không nằm trong `options` thì hiện `placeholder`.
#[component]
pub(super) fn Pick(
    id: String,
    label: String,
    /// Chỉ dành cho trình đọc màn hình, khi ngữ cảnh đã đủ rõ.
    #[props(default)]
    hide_label: bool,
    value: String,
    options: Vec<(String, String)>,
    #[props(default)] placeholder: String,
    #[props(default)] disabled: bool,
    onpick: EventHandler<String>,
) -> Element {
    let known = options.iter().any(|o| o.0 == value);
    rsx! {
        div { class: "field",
            label { r#for: "{id}", class: if hide_label { "sr" }, "{label}" }
            select { id: "{id}", class: "select", disabled, onchange: move |e| onpick.call(e.value()),
                if !known {
                    option { value: "", selected: true, disabled: true, "{placeholder}" }
                }
                for (v , name) in options {
                    option { key: "o-{v}", value: "{v}", selected: v == value, "{name}" }
                }
            }
        }
    }
}

fn document() -> Option<web_sys::Document> {
    web_sys::window()?.document()
}

/// Đóng bằng Esc, trừ khi có bảng nổi hoặc hộp xác nhận ở trên, hoặc ô đang sửa đã tự xử lý phím này.
fn use_escape(on: Callback<()>) {
    use_hook(|| {
        let rt = dioxus::core::Runtime::current();
        let scope = dioxus::core::current_scope_id();
        document().map(|d| {
            Rc::new(EventListener::new(&d, "keydown", move |e| {
                let esc = e.dyn_ref::<web_sys::KeyboardEvent>().is_some_and(|k| k.key() == "Escape" && !k.is_composing());
                let covered = || document().and_then(|d| d.query_selector(":popover-open, [role='alertdialog']").ok().flatten()).is_some();
                if esc && !e.default_prevented() && !covered() {
                    rt.in_scope(scope, || on.call(()));
                }
            }))
        })
    });
}

#[component]
pub fn BoardMenu() -> Element {
    let ctx = use_board();
    match (ctx.menu)() {
        Some(tab) => rsx! {
            Drawer { tab }
        },
        None => rsx! {},
    }
}

#[component]
fn Drawer(tab: MenuTab) -> Element {
    let mut ctx = use_board();
    let close = use_callback(move |()| ctx.menu.set(None));
    use_escape(close);
    // Đóng xong thì trả tiêu điểm về nút đã mở menu.
    let before = use_hook(|| document().and_then(|d| d.active_element()).and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()));
    use_drop(move || {
        if let Some(e) = before {
            let _ = e.focus();
        }
    });
    let key = TABS.iter().find(|t| t.0 == tab).map_or("about", |t| t.1);
    rsx! {
        div { class: "drawer-scrim", onclick: move |_| close.call(()) }
        aside { class: "drawer", role: "dialog", aria_label: "Menu bảng", tabindex: "-1",
            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
            header { class: "drawer-head",
                h2 { "Menu bảng" }
                IconButton { label: "Đóng menu bảng", onclick: move |_| close.call(()), lucide::X { size: "18px" } }
            }
            Tabs { class: "drawer-tabs", variant: TabsVariant::Ghost, horizontal: true, value: Some(key.to_owned()),
                on_value_change: move |v: String| {
                    if let Some(t) = TABS.iter().find(|t| t.1 == v) {
                        ctx.menu.set(Some(t.0));
                    }
                },
                TabList { aria_label: "Mục của menu",
                    for (i , (_ , k , name)) in TABS.into_iter().enumerate() {
                        TabTrigger { key: "{k}", value: "{k}", index: i, "{name}" }
                    }
                }
                for (i , (t , k , _)) in TABS.into_iter().enumerate() {
                    TabContent { key: "{k}", value: "{k}", index: i, class: "drawer-body",
                        match t {
                            MenuTab::About => rsx! { About {} },
                            MenuTab::Labels => rsx! { Labels {} },
                            MenuTab::Fields => rsx! { Fields {} },
                            MenuTab::Rules => rsx! { Rules {} },
                            MenuTab::Activity => rsx! { History {} },
                            MenuTab::Archive => rsx! { Archive {} },
                        }
                    }
                }
            }
        }
    }
}

// ── Thông tin ───────────────────────────────────────────────────────

fn patch(ctx: BoardCtx, patch: BoardPatch) {
    ctx.run(Cmd::UpdateBoard { id: ctx.get().id.clone(), patch });
}

fn who_sees(v: Visibility) -> &'static str {
    match v {
        Visibility::Private => "Chỉ thành viên của bảng và quản trị không gian làm việc.",
        Visibility::Workspace => "Mọi thành viên không gian làm việc xem được và tự tham gia được. Khách thì không.",
        Visibility::Public => "Mọi tài khoản có liên kết đều xem được. Chỉ thành viên bảng mới sửa được.",
    }
}

/// Màu bất kỳ hoặc ảnh tải lên làm nền bảng.
#[component]
fn CustomBackground() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let mut busy = use_signal(|| false);
    let color = if is_hex_color(&b.background) { b.background.clone() } else { "#2f628f".into() };
    let image = b.background.starts_with("img:");
    rsx! {
        div { class: "row wrap",
            label { class: "btn-line", "data-on": is_hex_color(&b.background),
                input { r#type: "color", class: "accent-any", value: "{color}",
                    // `change` chỉ báo khi chọn xong, tránh gửi hàng loạt lệnh lúc đang kéo.
                    onchange: move |e| {
                        let v = e.value();
                        ctx.optimistic(|b| b.background = v.clone());
                        patch(ctx, BoardPatch { background: Some(v), ..Default::default() });
                    },
                }
                "Màu khác"
            }
            label { class: "btn-line", r#for: "board-bg-file", "data-on": image,
                if busy() { span { class: "spin", lucide::LoaderCircle { size: "15px" } } } else { lucide::Image { size: "15px" } }
                if image { "Đổi ảnh nền" } else { "Dùng ảnh" }
            }
            input { id: "board-bg-file", class: "sr", r#type: "file", accept: "image/png,image/jpeg,image/webp", disabled: busy(),
                onchange: move |e| async move {
                    let Some(f) = e.files().into_iter().next().and_then(|f| f.get_web_file()) else { return };
                    busy.set(true);
                    let id = ctx.get().id.clone();
                    if let Err(m) = crate::api::send_image::<serde_json::Value>(&format!("/boards/{id}/background"), f).await {
                        ctx.store.error(m);
                    }
                    ctx.reload();
                    busy.set(false);
                },
            }
        }
        p { class: "option-hint", "Ảnh PNG, JPG hoặc WebP, tối đa 6 MB. Nên dùng ảnh ngang, rộng từ 1920 px." }
    }
}

#[component]
fn About() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let manage = b.is_admin() && !b.closed;
    rsx! {
        Description { manage }
        if manage {
            section { class: "drawer-part",
                h3 { id: "menu-bg-title", "Nền bảng" }
                div { class: "menu-bgs", role: "radiogroup", aria_labelledby: "menu-bg-title",
                    for (k , name) in BACKGROUNDS.iter().copied() {
                        button { key: "{k}", r#type: "button", class: "menu-bg bg-{k}", role: "radio", aria_checked: b.background == k, aria_label: name, title: name,
                            onclick: move |_| {
                                ctx.optimistic(|b| b.background = k.to_owned());
                                patch(ctx, BoardPatch { background: Some(k.to_owned()), ..Default::default() });
                            },
                            if b.background == k {
                                lucide::Check { size: "18px" }
                            }
                        }
                    }
                }
                crate::ui::Wallpapers { value: b.background.strip_prefix("pic:").unwrap_or_default().to_owned(),
                    onpick: move |k: String| {
                        let v = format!("pic:{k}");
                        ctx.optimistic(|b| b.background = v.clone());
                        patch(ctx, BoardPatch { background: Some(v), ..Default::default() });
                    },
                }
                CustomBackground {}
            }
        }
        section { class: "drawer-part",
            h3 { "Ai xem được bảng này" }
            if manage {
                div { class: "options",
                    for v in Visibility::ALL.iter().copied() {
                        label { key: "{v.as_str()}", class: "option",
                            input { r#type: "radio", name: "visibility", checked: b.visibility == v,
                                onchange: move |_| {
                                    ctx.optimistic(|b| b.visibility = v);
                                    patch(ctx, BoardPatch { visibility: Some(v), ..Default::default() });
                                },
                            }
                            span {
                                span { class: "option-name", "{v.label()}" }
                                span { class: "option-hint", {who_sees(v)} }
                            }
                        }
                    }
                }
            } else {
                p { strong { "{b.visibility.label()}. " } {who_sees(b.visibility)} }
            }
        }
        if manage {
            section { class: "drawer-part",
                h3 { "Tùy chọn" }
                Toggle { id: "opt-comment", name: "Người xem được bình luận", hint: "Khi tắt, người xem chỉ đọc thẻ.", on: b.observers_can_comment,
                    onchange: move |v| {
                        ctx.optimistic(|b| b.observers_can_comment = v);
                        patch(ctx, BoardPatch { observers_can_comment: Some(v), ..Default::default() });
                    },
                }
                Toggle { id: "opt-template", name: "Dùng làm bảng mẫu", hint: "Để sao chép mỗi khi bắt đầu việc tương tự. Bảng mẫu không nhắc hạn chót.", on: b.is_template,
                    onchange: move |v| {
                        ctx.optimistic(|b| b.is_template = v);
                        patch(ctx, BoardPatch { is_template: Some(v), ..Default::default() });
                    },
                }
            }
        }
        section { class: "drawer-part",
            h3 { "Danh sách trên bảng" }
            p { class: "muted", "Danh sách thu gọn chỉ còn một dải hẹp. Cách hiển thị này chỉ áp dụng cho bạn, trên trình duyệt này." }
            div { class: "row wrap",
                button { r#type: "button", class: "btn-line", onclick: move |_| ctx.fold_all(true), lucide::FoldHorizontal { size: "16px" } "Thu gọn tất cả" }
                button { r#type: "button", class: "btn-line", disabled: ctx.folded.read().is_empty(), onclick: move |_| ctx.fold_all(false), lucide::UnfoldHorizontal { size: "16px" } "Mở tất cả" }
            }
        }
        CopyBoard {}
        section { class: "drawer-part",
            h3 { "Xuất dữ liệu" }
            p { class: "muted", "Excel và PDF gồm các thẻ đang dùng, nhóm theo danh sách. CSV gồm cả thẻ đã lưu trữ. JSON đầy đủ nhất, hợp để sao lưu." }
            div { class: "row wrap",
                a { class: "btn-line", href: "/api/boards/{b.id}/export/xlsx", download: "", lucide::Download { size: "16px" } "Tải Excel" }
                a { class: "btn-line", href: "/api/boards/{b.id}/export/pdf", download: "", lucide::Download { size: "16px" } "Tải PDF" }
                a { class: "btn-line", href: "/api/boards/{b.id}/export.csv", download: "", lucide::Download { size: "16px" } "Tải CSV" }
                a { class: "btn-line", href: "/api/boards/{b.id}/export.json", download: "", lucide::Download { size: "16px" } "Tải JSON" }
            }
        }
        if b.is_admin() {
            CloseBoard {}
        }
    }
}

#[component]
fn Toggle(id: String, name: String, hint: String, on: bool, onchange: EventHandler<bool>) -> Element {
    rsx! {
        div { class: "toggle",
            div { class: "grow",
                label { r#for: "{id}", "{name}" }
                p { id: "{id}-hint", class: "option-hint", "{hint}" }
            }
            Switch { id: "{id}", aria_describedby: "{id}-hint", checked: Some(on), on_checked_change: move |v| onchange.call(v) }
        }
    }
}

#[component]
fn Description(manage: bool) -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let draft = DESC.read().clone().filter(|d| manage && d.0 == b.id).map(|d| d.1);
    rsx! {
        section { class: "drawer-part",
            header { class: "row",
                h3 { class: "grow", "Mô tả" }
                if manage && draft.is_none() {
                    button { r#type: "button", class: "btn-ghost", onclick: move |_| { let b = ctx.get(); *DESC.write() = Some((b.id.clone(), b.description.clone())); },
                        lucide::Pencil { size: "14px" }
                        if b.description.is_empty() { "Viết mô tả" } else { "Sửa mô tả" }
                    }
                }
            }
            if let Some(text) = draft {
                form { class: "stack-sm",
                    onsubmit: move |e| {
                        e.prevent_default();
                        if busy() {
                            return;
                        }
                        busy.set(true);
                        spawn(async move {
                            let text = DESC.peek().as_ref().map(|d| d.1.clone()).unwrap_or_default();
                            let r = submit(ctx, Cmd::UpdateBoard { id: ctx.get().id.clone(), patch: BoardPatch { description: Some(text.clone()), ..Default::default() } }).await;
                            busy.set(false);
                            match r {
                                Ok(_) => {
                                    ctx.optimistic(|b| b.description = text);
                                    error.set(None);
                                    *DESC.write() = None;
                                }
                                Err(e) => error.set(Some(e)),
                            }
                        });
                    },
                    textarea { class: "input", rows: 7, maxlength: 10000, aria_label: "Mô tả bảng", placeholder: "Bảng này để làm gì, ai phụ trách, quy ước chung", value: "{text}",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| *DESC.write() = Some((ctx.get().id.clone(), e.value())),
                    }
                    p { class: "option-hint", "Dùng được Markdown: **đậm**, danh sách, liên kết." }
                    if let Some(e) = error() {
                        p { class: "form-error", role: "alert", "{e}" }
                    }
                    div { class: "row",
                        Submit { busy: busy(), "Lưu mô tả" }
                        Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| { error.set(None); *DESC.write() = None; }, "Hủy" }
                    }
                }
            } else if b.description.is_empty() {
                p { class: "muted", "Chưa có mô tả." }
            } else {
                Markdown { text: b.description.clone() }
            }
        }
    }
}

#[component]
fn CopyBoard() -> Element {
    let ctx = use_board();
    let store = ctx.store;
    let nav = use_navigator();
    let b = ctx.get();
    let mut open = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut target = use_signal(String::new);
    let mut with_cards = use_signal(|| true);
    let spaces: Vec<(String, String)> = store.home.read().iter().flat_map(|h| &h.workspaces).filter(|w| w.role.is_some_and(|r| r >= WsRole::Member)).map(|w| (w.id.clone(), w.name.clone())).collect();
    let default = spaces.iter().find(|w| w.0 == b.workspace_id).or(spaces.first()).map(|w| w.0.clone()).unwrap_or_default();
    rsx! {
        section { class: "drawer-part",
            h3 { "Sao chép bảng" }
            if spaces.is_empty() {
                p { class: "muted", "Bạn cần là thành viên của một không gian làm việc để tạo bản sao." }
            } else if open() {
                form { class: "stack",
                    onsubmit: move |e| {
                        e.prevent_default();
                        let new = name.read().trim().to_owned();
                        if busy() || new.is_empty() {
                            return;
                        }
                        busy.set(true);
                        spawn(async move {
                            let r = store.exec(Cmd::CopyBoard { id: ctx.get().id.clone(), workspace_id: target(), name: new, with_cards: with_cards() }).await;
                            busy.set(false);
                            if let Some(id) = r.as_ref().and_then(result_id) {
                                open.set(false);
                                store.success("Đã tạo bản sao");
                                nav.push(Route::board(&id));
                            }
                        });
                    },
                    div { class: "field",
                        label { r#for: "copy-name", "Tên bảng mới" }
                        input { id: "copy-name", class: "input", maxlength: 200, value: "{name}", oninput: move |e| name.set(e.value()),
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        }
                    }
                    Pick { id: "copy-ws", label: "Đặt trong không gian", value: target(), options: spaces, onpick: move |v| target.set(v) }
                    label { class: "check",
                        input { r#type: "checkbox", checked: with_cards(), onchange: move |e| with_cards.set(e.checked()) }
                        "Sao chép cả thẻ"
                    }
                    p { class: "option-hint", "Bản sao giữ danh sách, nhãn và mô tả. Thành viên, trường tùy chỉnh và quy tắc tự động không đi theo." }
                    div { class: "row",
                        Submit { busy: busy(), disabled: name.read().trim().is_empty(), "Tạo bản sao" }
                        Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| open.set(false), "Hủy" }
                    }
                }
            } else {
                div {
                    button { r#type: "button", class: "btn-line",
                        onclick: move |_| {
                            name.set(format!("{} (bản sao)", ctx.get().name));
                            target.set(default.clone());
                            open.set(true);
                        },
                        lucide::Copy { size: "16px" }
                        "Sao chép bảng này"
                    }
                }
            }
        }
    }
}

#[component]
fn CloseBoard() -> Element {
    let ctx = use_board();
    let store = ctx.store;
    let nav = use_navigator();
    let b = ctx.get();
    let mut confirm = use_signal(|| false);
    let set_closed = move |v: bool| patch(ctx, BoardPatch { closed: Some(v), ..Default::default() });
    rsx! {
        section { class: "drawer-part",
            if b.closed {
                h3 { "Bảng đã đóng" }
                p { class: "muted", "Mở lại để dùng tiếp với đầy đủ dữ liệu, hoặc xóa hẳn nếu không cần nữa." }
                div { class: "row wrap",
                    button { r#type: "button", class: "btn-line", onclick: move |_| set_closed(false), lucide::ArchiveRestore { size: "16px" } "Mở lại bảng" }
                    button { r#type: "button", class: "btn-line danger", onclick: move |_| confirm.set(true), lucide::Trash2 { size: "16px" } "Xóa vĩnh viễn" }
                }
                Confirm { open: confirm, title: "Xóa vĩnh viễn bảng “{b.name}”?", action: "Xóa vĩnh viễn",
                    body: "Mọi thứ trong bảng sẽ mất, gồm {b.cards.len()} thẻ cùng bình luận và tệp đính kèm. Không khôi phục được.",
                    onconfirm: move |_| {
                        let id = ctx.get().id.clone();
                        dioxus::core::spawn_forever(async move {
                            if store.exec(Cmd::DeleteBoard { id }).await.is_some() {
                                nav.push(Route::HomePage {});
                                store.success("Đã xóa bảng");
                                store.load_home().await;
                            }
                        });
                    },
                }
            } else {
                h3 { "Đóng bảng" }
                p { class: "muted", "Bảng đã đóng chỉ xem được và ẩn khỏi thanh bên. Bạn mở lại được bất cứ lúc nào." }
                div {
                    button { r#type: "button", class: "btn-line", onclick: move |_| set_closed(true), lucide::Archive { size: "16px" } "Đóng bảng này" }
                }
            }
        }
    }
}

// ── Nhãn ────────────────────────────────────────────────────────────

#[component]
fn Labels() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let edit = b.can_edit();
    let mut editing = use_signal(|| None::<String>);
    let mut confirm = use_signal(|| false);
    let mut target = use_signal(|| None::<Label>);
    let used = |id: &str| b.cards.iter().filter(|c| c.labels.iter().any(|l| l == id)).count();
    let (gone, count) = target.read().as_ref().map(|l| (name_of(l), used(&l.id))).unwrap_or_default();
    rsx! {
        if b.labels.is_empty() {
            Empty { title: "Chưa có nhãn nào", hint: if edit { "Nhãn giúp phân loại thẻ, ví dụ theo mức ưu tiên hoặc loại việc." } else { "Thành viên bảng có thể tạo nhãn tại đây." } }
        }
        ul { class: "rows",
            for l in b.labels.iter().cloned() {
                li { key: "{l.id}",
                    if editing().as_ref() == Some(&l.id) {
                        LabelForm { label: l.clone(), onclose: move |_| editing.set(None) }
                    } else {
                        div { class: "row-line",
                            span { class: "grow", LabelChip { label: l.clone() } }
                            span { class: "muted num", "{used(&l.id)} thẻ" }
                            if edit {
                                IconButton { label: "Sửa nhãn {name_of(&l)}", onclick: { let id = l.id.clone(); move |_| editing.set(Some(id.clone())) }, lucide::Pencil { size: "15px" } }
                                IconButton { label: "Xóa nhãn {name_of(&l)}", onclick: { let l = l.clone(); move |_| { target.set(Some(l.clone())); confirm.set(true); } }, lucide::Trash2 { size: "15px" } }
                            }
                        }
                    }
                }
            }
        }
        if edit {
            section { class: "drawer-part",
                h3 { "Thêm nhãn" }
                LabelForm {}
            }
        }
        Confirm { open: confirm, title: "Xóa nhãn “{gone}”?", action: "Xóa nhãn",
            body: if count > 0 { "Nhãn sẽ được gỡ khỏi {count} thẻ. Không khôi phục được." } else { "Chưa có thẻ nào dùng nhãn này." },
            onconfirm: move |_| {
                if let Some(l) = target.peek().clone() {
                    ctx.optimistic(|b| b.labels.retain(|x| x.id != l.id));
                    ctx.run(Cmd::DeleteLabel { id: l.id });
                }
            },
        }
    }
}

/// Nhãn không tên thì gọi bằng màu.
pub(super) fn name_of(l: &Label) -> String {
    if l.name.is_empty() { color_name(&l.color).to_owned() } else { l.name.clone() }
}

/// Không có `label` là tạo mới.
#[component]
fn LabelForm(label: Option<Label>, onclose: Option<EventHandler<()>>) -> Element {
    let ctx = use_board();
    let id = use_hook(|| label.as_ref().map(|l| l.id.clone()));
    let editing = id.is_some();
    let mut name = use_signal(|| label.as_ref().map(|l| l.name.clone()).unwrap_or_default());
    let mut color = use_signal(|| label.as_ref().map_or("green".to_owned(), |l| l.color.clone()));
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    rsx! {
        form { class: "stack-sm label-form",
            onkeydown: move |e| {
                if e.key() == Key::Escape && let Some(f) = onclose {
                    e.prevent_default();
                    f.call(());
                }
            },
            onsubmit: move |e| {
                e.prevent_default();
                let (n, c, id) = (name.read().trim().to_owned(), color(), id.clone());
                if busy() {
                    return;
                }
                if ctx.get().labels.iter().any(|l| fold(&l.name) == fold(&n) && l.color == c && Some(&l.id) != id.as_ref()) {
                    error.set(Some("Bảng đã có nhãn cùng tên và màu này. Hãy đổi tên hoặc chọn màu khác.".into()));
                    return;
                }
                busy.set(true);
                error.set(None);
                spawn(async move {
                    let cmd = match id.clone() {
                        Some(id) => Cmd::UpdateLabel { id, name: n.clone(), color: c.clone() },
                        None => Cmd::CreateLabel { board_id: ctx.get().id.clone(), name: n.clone(), color: c.clone() },
                    };
                    let r = submit(ctx, cmd).await;
                    busy.set(false);
                    match r {
                        Ok(_) => {
                            if let Some(id) = id {
                                ctx.optimistic(|b| if let Some(l) = b.labels.iter_mut().find(|l| l.id == id) { (l.name, l.color) = (n, c) });
                            }
                            name.set(String::new());
                            if let Some(f) = onclose {
                                f.call(());
                            }
                        }
                        Err(e) => error.set(Some(e)),
                    }
                });
            },
            input { class: "input", maxlength: 100, aria_label: "Tên nhãn", placeholder: "Tên nhãn, ví dụ Cần duyệt", value: "{name}", oninput: move |e| name.set(e.value()),
                onmounted: move |e| async move { if editing { let _ = e.set_focus(true).await; } },
            }
            ColorPicker { value: color(), onpick: move |c| color.set(c) }
            if let Some(e) = error() {
                p { class: "form-error", role: "alert", "{e}" }
            }
            div { class: "row",
                if let Some(close) = onclose {
                    Submit { busy: busy(), "Lưu nhãn" }
                    Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| close.call(()), "Hủy" }
                } else {
                    Submit { busy: busy(), disabled: name.read().trim().is_empty(), "Thêm nhãn" }
                }
            }
        }
    }
}

// ── Trường tùy chỉnh ────────────────────────────────────────────────

#[component]
fn Fields() -> Element {
    let ctx = use_board();
    let b = ctx.get();
    let manage = b.is_admin() && !b.closed;
    let mut confirm = use_signal(|| false);
    let mut target = use_signal(|| None::<Field>);
    let mut editing = use_signal(String::new);
    let used = |id: &str| b.cards.iter().filter(|c| c.fields.iter().any(|f| f.field_id == id)).count();
    let (gone, count) = target.read().as_ref().map(|f| (f.name.clone(), used(&f.id))).unwrap_or_default();
    rsx! {
        p { class: "muted", "Trường tùy chỉnh thêm thông tin riêng cho mọi thẻ trong bảng, ví dụ khách hàng, chi phí, hay kỳ báo cáo để làm báo cáo hằng tháng." }
        if b.fields.is_empty() {
            Empty { title: "Chưa có trường nào", hint: if manage { "" } else { "Quản trị bảng có thể thêm trường tại đây." } }
        }
        ul { class: "rows",
            for f in b.fields.iter().cloned() {
                li { key: "{f.id}",
                    div { class: "row-line",
                        div { class: "grow",
                            p { class: "row-name", "{f.name}" }
                            p { class: "option-hint",
                                "{f.kind.label()}"
                                if f.kind == FieldKind::Month {
                                    if f.options.iter().any(|o| o == FIELD_AUTO) { ", tự điền tháng hiện tại khi tạo thẻ" }
                                } else if !f.options.is_empty() { ": {f.options.join(\", \")}" }
                            }
                        }
                        span { class: "muted num", title: "Số thẻ đã điền", "{used(&f.id)} thẻ" }
                        if manage {
                            IconButton { label: "Sửa trường {f.name}", onclick: { let id = f.id.clone(); move |_| editing.set(if editing() == id { String::new() } else { id.clone() }) }, lucide::Pencil { size: "15px" } }
                            IconButton { label: "Xóa trường {f.name}", onclick: { let f = f.clone(); move |_| { target.set(Some(f.clone())); confirm.set(true); } }, lucide::Trash2 { size: "15px" } }
                        }
                    }
                    if manage && editing() == f.id {
                        FieldForm { field: f.clone(), onsaved: move |_| editing.set(String::new()) }
                    }
                }
            }
        }
        if manage {
            section { class: "drawer-part",
                h3 { "Thêm trường" }
                FieldForm {}
            }
        }
        Confirm { open: confirm, title: "Xóa trường “{gone}”?", action: "Xóa trường",
            body: if count > 0 { "Giá trị đã điền trên {count} thẻ sẽ mất theo. Không khôi phục được." } else { "Chưa có thẻ nào điền trường này." },
            onconfirm: move |_| {
                if let Some(f) = target.peek().clone() {
                    ctx.optimistic(|b| b.fields.retain(|x| x.id != f.id));
                    ctx.run(Cmd::DeleteField { id: f.id });
                }
            },
        }
    }
}

/// Thêm trường mới, hoặc sửa `field` nếu có (không đổi được kiểu).
#[component]
pub fn FieldForm(field: Option<Field>, #[props(default)] onsaved: EventHandler<()>) -> Element {
    let ctx = use_board();
    let old = use_signal(|| field.clone());
    let mut name = use_signal(|| field.as_ref().map(|f| f.name.clone()).unwrap_or_default());
    let mut kind = use_signal(|| field.as_ref().map_or(FieldKind::Text, |f| f.kind));
    let mut options = use_signal(|| field.as_ref().filter(|f| f.kind == FieldKind::Select).map(|f| f.options.join("\n")).unwrap_or_default());
    let mut auto = use_signal(|| field.as_ref().is_none_or(|f| f.options.iter().any(|o| o == FIELD_AUTO)));
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let list = move || -> Vec<String> { options.read().lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect() };
    let ready = !name.read().trim().is_empty() && (kind() != FieldKind::Select || !list().is_empty());
    let id = old.read().as_ref().map(|f| f.id.clone()).unwrap_or("new".into());
    rsx! {
        form { class: "stack",
            onsubmit: move |e| {
                e.prevent_default();
                if busy() {
                    return;
                }
                busy.set(true);
                error.set(None);
                spawn(async move {
                    let options_now = match kind() {
                        FieldKind::Select => list(),
                        FieldKind::Month if auto() => vec![FIELD_AUTO.into()],
                        _ => vec![],
                    };
                    let name_now = name.peek().trim().to_owned();
                    let cmd = match old.peek().as_ref() {
                        Some(f) => Cmd::UpdateField { id: f.id.clone(), name: name_now, options: options_now },
                        None => Cmd::CreateField { board_id: ctx.get().id.clone(), name: name_now, kind: kind(), options: options_now },
                    };
                    let r = submit(ctx, cmd).await;
                    busy.set(false);
                    match r {
                        Ok(_) => {
                            if old.peek().is_none() {
                                name.set(String::new());
                                options.set(String::new());
                            }
                            onsaved.call(());
                        }
                        Err(e) => error.set(Some(e)),
                    }
                });
            },
            div { class: "field",
                label { r#for: "field-name-{id}", "Tên trường" }
                input { id: "field-name-{id}", class: "input", maxlength: 100, placeholder: "Ví dụ: Kỳ báo cáo", value: "{name}", oninput: move |e| name.set(e.value()) }
            }
            if old.read().is_none() {
                Pick { id: "field-kind", label: "Kiểu dữ liệu", value: kind().as_str(),
                    options: FieldKind::ALL.iter().map(|k| (k.as_str().to_owned(), k.label().to_owned())).collect::<Vec<_>>(),
                    onpick: move |v: String| if let Some(k) = FieldKind::parse(&v) { kind.set(k) },
                }
            }
            if kind() == FieldKind::Select {
                div { class: "field",
                    label { r#for: "field-options-{id}", "Các lựa chọn" }
                    textarea { id: "field-options-{id}", class: "input", rows: 4, placeholder: "Mỗi dòng một lựa chọn", value: "{options}", oninput: move |e| options.set(e.value()) }
                }
            }
            if kind() == FieldKind::Month {
                label { class: "check",
                    input { r#type: "checkbox", checked: auto(), onchange: move |e| auto.set(e.checked()) }
                    "Tự điền tháng hiện tại khi tạo thẻ"
                }
                p { class: "option-hint", "Dùng làm kỳ báo cáo: xem tổng hợp từng tháng ở chế độ xem Báo cáo. Khi bật tự điền, thẻ đã có được xếp kỳ theo tháng hoàn thành, hạn chót hoặc ngày tạo." }
            }
            if let Some(e) = error() {
                p { class: "form-error", role: "alert", "{e}" }
            }
            div { Submit { busy: busy(), disabled: !ready, if old.read().is_some() { "Lưu trường" } else { "Thêm trường" } } }
        }
    }
}

// ── Hoạt động ───────────────────────────────────────────────────────

fn via_text(via: &str) -> Option<&'static str> {
    Some(match via {
        "ai" => "qua trợ lý AI",
        "mcp" => "qua MCP",
        "api" => "qua API",
        "rule" => "tự động",
        _ => return None,
    })
}

#[component]
fn History() -> Element {
    let mut ctx = use_board();
    let store = ctx.store;
    let id = ctx.get().id.clone();
    let first = use_loaded::<Vec<Activity>>(format!("/boards/{id}/activity"));
    let mut all = use_signal(Vec::<Activity>::new);
    let mut ended = use_signal(|| false);
    let mut busy = use_signal(|| false);
    // Bảng vừa thay đổi thì có thể có hoạt động mới.
    use_effect(move || {
        // Không dùng `ctx.get()`: khi chuyển sang bảng khác, dữ liệu trống trong chốc lát.
        let _ = ctx.loaded.data.read();
        first.reload();
    });
    // Trang đầu được tải lại nhiều lần: ghép phần mới vào trên các trang cũ đã tải.
    use_effect(move || {
        let Some(page) = first.data.read().clone() else { return };
        let mut v = all.write();
        let newest = v.first().map_or(0, |a| a.id);
        if page.last().is_none_or(|a| a.id > newest) {
            ended.set(page.len() < PAGE);
            *v = page;
        } else {
            let fresh: Vec<Activity> = page.into_iter().filter(|a| a.id > newest).collect();
            v.splice(0..0, fresh);
        }
    });
    let more = move |_| {
        let Some(last) = all.peek().last().map(|a| a.id) else { return };
        if busy() {
            return;
        }
        busy.set(true);
        spawn(async move {
            let id = ctx.get().id.clone();
            match api::get::<Vec<Activity>>(&format!("/boards/{id}/activity?before={last}")).await {
                // Danh sách có thể vừa được thay mới trong lúc chờ.
                Ok(page) if all.peek().last().is_some_and(|a| a.id == last) => {
                    ended.set(page.len() < PAGE);
                    all.write().extend(page);
                }
                Ok(_) => {}
                Err(e) => store.error(e),
            }
            busy.set(false);
        });
    };
    let items = all.read().clone();
    if items.is_empty() {
        let error = first.error.read().clone();
        return match error {
            Some(e) => rsx! {
                LoadError { message: e, onretry: move |_| first.reload() }
            },
            None if first.data.read().is_none() => rsx! {
                div { class: "stack", aria_busy: true, aria_label: "Đang tải hoạt động",
                    for i in 0..5 {
                        div { key: "{i}", class: "skel", style: "height: 44px" }
                    }
                }
            },
            None => rsx! {
                Empty { title: "Chưa có hoạt động nào", hint: "Mọi thay đổi trên bảng sẽ được ghi lại ở đây." }
            },
        };
    }
    rsx! {
        ul { class: "acts",
            for a in items {
                li { key: "{a.id}",
                    if let Some(u) = a.user.clone() {
                        Avatar { user: u }
                    } else {
                        span { class: "act-sys", aria_hidden: true, lucide::Zap { size: "14px" } }
                    }
                    div { class: "grow",
                        p {
                            strong { {a.user.as_ref().map_or("Hệ thống", |u| u.name.as_str())} }
                            " {a.text}"
                        }
                        if let (Some(id), Some(title)) = (a.card_id.clone(), a.card_title.clone()) {
                            button { r#type: "button", class: "card-link", onclick: move |_| { ctx.menu.set(None); ctx.open_card(&id); }, "{title}" }
                        }
                        p { class: "act-meta",
                            time { title: time::full(a.created_at), {time::ago(a.created_at)} }
                            if let Some(v) = via_text(&a.via) { ", {v}" }
                        }
                    }
                }
            }
        }
        if !ended() {
            div { SmallButton { disabled: busy(), onclick: more, if busy() { "Đang tải" } else { "Xem hoạt động cũ hơn" } } }
        }
    }
}

// ── Lưu trữ ─────────────────────────────────────────────────────────

#[component]
fn Archive() -> Element {
    let mut ctx = use_board();
    let b = ctx.get();
    let edit = b.can_edit();
    let mut q = use_signal(String::new);
    let mut confirm = use_signal(|| false);
    let mut target = use_signal(|| None::<(String, String)>);
    let needle = fold(q.read().trim());
    let mut cards: Vec<Card> = b.cards.iter().filter(|c| c.archived && (fold(&c.title).contains(&needle) || needle.strip_prefix('#').unwrap_or(&needle) == c.number.to_string())).cloned().collect();
    cards.sort_by_key(|c| std::cmp::Reverse(c.updated_at));
    let lists: Vec<List> = b.lists.iter().filter(|l| l.archived && fold(&l.name).contains(&needle)).cloned().collect();
    let more = cards.len().saturating_sub(MAX_ROWS);
    let any = b.cards.iter().any(|c| c.archived) || b.lists.iter().any(|l| l.archived);
    if !any {
        return rsx! {
            Empty { title: "Chưa có gì được lưu trữ", hint: "Thẻ và danh sách lưu trữ sẽ nằm ở đây, khôi phục được bất cứ lúc nào." }
        };
    }
    let gone = target.read().as_ref().map(|t| t.1.clone()).unwrap_or_default();
    rsx! {
        input { class: "input", r#type: "search", placeholder: "Tìm trong mục đã lưu trữ", aria_label: "Tìm trong mục đã lưu trữ", value: "{q}", oninput: move |e| q.set(e.value()) }
        if cards.is_empty() && lists.is_empty() {
            Empty { title: "Không tìm thấy mục nào", hint: "Thử từ khóa ngắn hơn, hoặc gõ số thẻ." }
        }
        if !lists.is_empty() {
            section { class: "drawer-part",
                h3 { "Danh sách ({lists.len()})" }
                ul { class: "rows",
                    for l in lists {
                        li { key: "{l.id}",
                            div { class: "row-line",
                                div { class: "grow",
                                    p { class: "row-name", "{l.name}" }
                                    p { class: "option-hint num", "{b.cards_in(&l.id).len()} thẻ đi cùng" }
                                }
                                if edit {
                                    button { r#type: "button", class: "btn-line", aria_label: "Khôi phục danh sách {l.name}",
                                        onclick: move |_| {
                                            ctx.optimistic(|b| if let Some(x) = b.lists.iter_mut().find(|x| x.id == l.id) { x.archived = false });
                                            ctx.run(Cmd::ArchiveList { id: l.id.clone(), archived: false });
                                        },
                                        "Khôi phục"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if !cards.is_empty() {
            section { class: "drawer-part",
                h3 { "Thẻ ({cards.len()})" }
                ul { class: "rows",
                    for c in cards.into_iter().take(MAX_ROWS) {
                        li { key: "{c.id}",
                            div { class: "row-line",
                                div { class: "grow",
                                    button { r#type: "button", class: "card-link", onclick: { let id = c.id.clone(); move |_| { ctx.menu.set(None); ctx.open_card(&id); } }, "{c.title}" }
                                    p { class: "option-hint",
                                        "#{c.number}"
                                        if let Some(l) = b.list(&c.list_id) {
                                            " trong {l.name}"
                                            if l.archived { " (danh sách này cũng đã lưu trữ)" }
                                        }
                                        ", "
                                        time { title: time::full(c.updated_at), {time::ago(c.updated_at)} }
                                    }
                                }
                                if edit {
                                    button { r#type: "button", class: "btn-line", aria_label: "Khôi phục thẻ {c.title}",
                                        onclick: {
                                            let id = c.id.clone();
                                            move |_| {
                                                ctx.optimistic(|b| if let Some(x) = b.cards.iter_mut().find(|x| x.id == id) { x.archived = false });
                                                ctx.run(Cmd::UpdateCard { id: id.clone(), patch: CardPatch { archived: Some(false), ..Default::default() } });
                                            }
                                        },
                                        "Khôi phục"
                                    }
                                    IconButton { label: "Xóa vĩnh viễn thẻ {c.title}", onclick: { let t = (c.id.clone(), c.title.clone()); move |_| { target.set(Some(t.clone())); confirm.set(true); } }, lucide::Trash2 { size: "15px" } }
                                }
                            }
                        }
                    }
                }
                if more > 0 {
                    p { class: "muted", "Còn {more} thẻ nữa. Gõ từ khóa ở trên để thu hẹp." }
                }
            }
        }
        Confirm { open: confirm, title: "Xóa vĩnh viễn thẻ “{gone}”?", action: "Xóa vĩnh viễn",
            body: "Mô tả, bình luận và tệp đính kèm của thẻ sẽ mất. Không khôi phục được.",
            onconfirm: move |_| {
                if let Some((id, _)) = target.peek().clone() {
                    ctx.optimistic(|b| b.cards.retain(|c| c.id != id));
                    ctx.run(Cmd::DeleteCard { id });
                }
            },
        }
    }
}
