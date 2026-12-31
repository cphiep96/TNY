//! Mô tả thẻ: xem, sửa, bản nháp do AI viết, tóm tắt.

use super::{AiButton, AiWait, draft, drop_draft, keep_draft, swallow, use_card};
use crate::{
    components::button::{Button, ButtonVariant},
    ui::{IconButton, Markdown},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

#[derive(Clone, PartialEq)]
enum Mode {
    View,
    Edit,
    /// Bản nháp của AI. `before` là nội dung người dùng đang soạn dở lúc bản nháp tới, trả lại nếu họ bỏ bản nháp.
    Draft { before: Option<String> },
}

#[component]
pub fn Description(text: String, can_edit: bool) -> Element {
    let cc = use_card();
    let key = use_hook(|| format!("desc:{}", cc.id()));
    let saved = use_hook(|| draft(&key));
    let mut value = use_signal(|| saved.clone().unwrap_or_default());
    let mut mode = use_signal(|| if saved.is_some() && can_edit { Mode::Edit } else { Mode::View });
    // Mô tả tại thời điểm bắt đầu sửa, để báo khi người khác sửa cùng lúc.
    let mut base = use_signal(|| text.clone());
    let mut summary = use_signal(|| None::<String>);

    let key = use_signal(|| key);
    let start = use_callback({
        let text = text.clone();
        move |_: ()| {
            base.set(text.clone());
            value.set(text.clone());
            mode.set(Mode::Edit);
        }
    });
    let save = use_callback(move |_: ()| {
        let v = value.peek().trim_end().to_owned();
        drop_draft(&key.peek());
        mode.set(Mode::View);
        cc.edit_detail(|d| d.description = v.clone());
        cc.edit_card(|c| c.has_desc = !v.is_empty());
        cc.patch(CardPatch { description: Some(v), ..Default::default() });
    });
    let cancel = use_callback(move |_: ()| {
        let before = match &*mode.peek() {
            Mode::Draft { before } => before.clone(),
            _ => None,
        };
        match before {
            Some(b) => {
                keep_draft(&key.peek(), &b);
                value.set(b);
                mode.set(Mode::Edit);
            }
            None => {
                drop_draft(&key.peek());
                mode.set(Mode::View);
            }
        }
    });
    let describe = {
        let text = text.clone();
        move |_| {
            let text = text.clone();
            spawn(async move {
                if let Some(CardAiResult::Text { text: t }) = cc.ask_ai(CardAi::Describe).await {
                    let before = match &*mode.peek() {
                        Mode::View => None,
                        Mode::Edit => Some(value.peek().clone()),
                        Mode::Draft { before } => before.clone(),
                    };
                    if *mode.peek() == Mode::View {
                        base.set(text);
                    }
                    value.set(t);
                    mode.set(Mode::Draft { before });
                }
            });
        }
    };
    let summarize = move |_| {
        spawn(async move {
            if let Some(CardAiResult::Text { text }) = cc.ask_ai(CardAi::Summary).await {
                summary.set(Some(text));
            }
        });
    };
    let m = mode.read().clone();
    let is_draft = matches!(m, Mode::Draft { .. });
    let stale = m != Mode::View && *base.read() != text;
    rsx! {
        section { class: "cd-sec",
            div { class: "cd-sec-head",
                h3 { "Mô tả" }
                if can_edit && m == Mode::View && !text.is_empty() {
                    button { r#type: "button", class: "btn-ghost", aria_label: "Sửa mô tả", onclick: move |_| start.call(()), lucide::Pencil { size: "14px" } "Sửa" }
                }
                span { class: "grow" }
                if can_edit { AiButton { action: CardAi::Describe, onclick: describe } }
                AiButton { action: CardAi::Summary, onclick: summarize }
            }
            AiWait { action: CardAi::Summary }
            if let Some(s) = summary() {
                div { class: "cd-ai", role: "status",
                    div { class: "row",
                        strong { class: "grow", "Tóm tắt của trợ lý AI" }
                        IconButton { label: "Đóng tóm tắt", onclick: move |_| summary.set(None), lucide::X { size: "16px" } }
                    }
                    Markdown { text: s }
                }
            }
            AiWait { action: CardAi::Describe }
            if m == Mode::View {
                if !text.is_empty() {
                    Markdown { text: text.clone() }
                } else if can_edit {
                    button { r#type: "button", class: "cd-blank", onclick: move |_| start.call(()), "Thêm mô tả: mục tiêu, phạm vi, tiêu chí hoàn thành" }
                } else {
                    p { class: "muted", "Thẻ này chưa có mô tả." }
                }
            } else {
                form { class: "stack-sm", onsubmit: move |e| { e.prevent_default(); save.call(()); },
                    if is_draft {
                        p { class: "notice", role: "status", "Đây là bản nháp do AI viết, chưa được lưu. Hãy đọc lại và sửa trước khi dùng." }
                    }
                    if stale {
                        p { class: "notice warn", role: "status", "Mô tả vừa được sửa ở nơi khác. Nếu bạn lưu, nội dung bên dưới sẽ thay bản mới đó." }
                    }
                    textarea {
                        class: "input cd-editor", aria_label: "Mô tả thẻ", rows: 8, maxlength: 50000, value: "{value}",
                        placeholder: "Dùng Markdown: **đậm**, - danh sách, [liên kết](https://…)",
                        onmounted: move |e| async move { let _ = e.set_focus(true).await; },
                        oninput: move |e| {
                            keep_draft(&key.peek(), &e.value());
                            value.set(e.value());
                        },
                        onkeydown: move |e| match e.key() {
                            Key::Enter if (e.modifiers().ctrl() || e.modifiers().meta()) && !e.is_composing() => { e.prevent_default(); save.call(()); }
                            // Esc không bỏ nội dung đang soạn, chỉ rời ô nhập.
                            Key::Escape => { swallow(&e); super::leave(); }
                            _ => {}
                        },
                    }
                    div { class: "row wrap",
                        Button { r#type: "submit", if is_draft { "Dùng mô tả này" } else { "Lưu mô tả" } }
                        Button { r#type: "button", variant: ButtonVariant::Ghost, onclick: move |_| cancel.call(()), if is_draft { "Bỏ bản nháp" } else { "Hủy" } }
                        span { class: "cd-hint hide-small", "Ctrl+Enter để lưu" }
                    }
                }
            }
        }
    }
}
