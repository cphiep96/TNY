//! Bình luận (có nhắc tên bằng @) và nhật ký hoạt động.

use super::{doc, draft, drop_draft, keep_draft, put, swallow, use_card};
use crate::{
    components::button::{Button, ButtonSize, ButtonVariant},
    time,
    ui::{Avatar, Markdown},
};
use dioxus::prelude::*;
use dioxus_icons::lucide;
use tny_shared::*;

#[derive(Clone, PartialEq)]
enum Entry {
    Comment(Comment),
    Activity(Activity),
}

#[component]
pub fn Talk(comments: Vec<Comment>, activity: Vec<Activity>) -> Element {
    let cc = use_card();
    let b = cc.board.get();
    let mut all = use_signal(|| false);
    let me = cc.board.store.me.read().as_ref().map(|m| m.user.clone());
    let none = comments.is_empty();
    let mut entries: Vec<(i64, Entry)> = comments.into_iter().map(|c| (c.created_at, Entry::Comment(c))).collect();
    if all() {
        // Bình luận đã hiện đầy đủ ở trên nên bỏ dòng "đã bình luận".
        entries.extend(activity.into_iter().filter(|a| a.text != "đã bình luận").map(|a| (a.created_at, Entry::Activity(a))));
        entries.sort_by_key(|e| std::cmp::Reverse(e.0));
    }
    let (can_comment, admin) = (b.can_comment(), b.is_admin());
    rsx! {
        section { class: "cd-sec",
            div { class: "cd-sec-head",
                h3 { if all() { "Bình luận và hoạt động" } else { "Bình luận" } }
                span { class: "grow" }
                button { r#type: "button", class: "btn-ghost", aria_pressed: all(), onclick: move |_| all.toggle(),
                    lucide::History { size: "16px" }
                    if all() { "Ẩn hoạt động" } else { "Hiện hoạt động" }
                }
            }
            if let Some(u) = me.clone().filter(|_| can_comment) {
                div { class: "cd-comment",
                    Avatar { user: u }
                    Composer { name: format!("new:{}", cc.id()), initial: "", cta: "Gửi bình luận", make: move |text| Cmd::AddComment { card_id: cc.id(), text }, onclose: move |_| {} }
                }
            }
            if none && !all() {
                p { class: "cd-hint", if can_comment { "Chưa có bình luận. Gõ @ để nhắc một thành viên của bảng." } else { "Chưa có bình luận." } }
            }
            ul { class: "cd-talk",
                for (_ , e) in entries {
                    li {
                        key: "{entry_key(&e)}",
                        match e {
                            Entry::Comment(c) => rsx! {
                                CommentRow {
                                    can_edit: can_comment && me.as_ref().is_some_and(|m| m.id == c.user.id),
                                    can_delete: can_comment && (admin || me.as_ref().is_some_and(|m| m.id == c.user.id)),
                                    comment: c,
                                }
                            },
                            Entry::Activity(a) => rsx! { ActivityRow { item: a } },
                        }
                    }
                }
            }
        }
    }
}

fn entry_key(e: &Entry) -> String {
    match e {
        Entry::Comment(c) => format!("c-{}", c.id),
        Entry::Activity(a) => format!("a-{}", a.id),
    }
}

#[component]
fn ActivityRow(item: Activity) -> Element {
    let who = item.user.as_ref().map_or("Hệ thống", |u| &u.name);
    let via = match item.via.as_str() {
        "ai" => "qua trợ lý AI",
        "mcp" => "qua MCP",
        "api" => "qua API",
        "rule" => "tự động",
        _ => "",
    };
    rsx! {
        div { class: "cd-act",
            if let Some(u) = item.user.clone() {
                Avatar { user: u }
            } else {
                span { class: "cd-act-icon", lucide::Zap { size: "14px" } }
            }
            p {
                strong { "{who}" }
                " {item.text} "
                if !via.is_empty() { span { class: "tag", "{via}" } " " }
                time { class: "cd-hint", title: time::full(item.created_at), {time::ago(item.created_at)} }
            }
        }
    }
}

#[component]
fn CommentRow(comment: Comment, can_edit: bool, can_delete: bool) -> Element {
    let cc = use_card();
    let mut editing = use_signal(|| false);
    let (id, id2) = (comment.id.clone(), comment.id.clone());
    rsx! {
        div { class: "cd-comment",
            Avatar { user: comment.user.clone() }
            div { class: "grow",
                p { class: "cd-by",
                    strong { "{comment.user.name}" }
                    time { class: "cd-hint", title: time::full(comment.created_at), {time::ago(comment.created_at)} }
                    if let Some(t) = comment.edited_at { span { class: "cd-hint", title: time::full(t), "đã sửa" } }
                }
                if editing() {
                    Composer {
                        name: "edit:{comment.id}", initial: comment.text.clone(), cta: "Lưu bình luận",
                        make: move |text| Cmd::EditComment { id: id.clone(), text },
                        onclose: move |_| editing.set(false),
                    }
                } else {
                    Markdown { text: comment.text.clone() }
                    if can_edit || can_delete {
                        div { class: "cd-acts",
                            if can_edit { button { r#type: "button", onclick: move |_| editing.set(true), "Sửa" } }
                            if can_delete {
                                button {
                                    r#type: "button",
                                    onclick: move |_| cc.confirm("Xóa bình luận này?", "Bình luận sẽ mất hẳn, không khôi phục được.", "Xóa bình luận", Cmd::DeleteComment { id: id2.clone() }),
                                    "Xóa"
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Phần đang gõ sau dấu @.
#[derive(Clone, PartialEq)]
struct Mention {
    /// Vị trí byte của dấu @ và của con trỏ trong nội dung.
    at: usize,
    end: usize,
    query: String,
    pick: usize,
}

/// Trình duyệt đếm vị trí con trỏ theo đơn vị UTF-16; Rust cắt chuỗi theo byte.
fn byte_of(text: &str, utf16: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= utf16 {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}

fn caret(id: &str) -> Option<usize> {
    let el = doc()?.get_element_by_id(id)?;
    js_sys::Reflect::get(&el, &"selectionStart".into()).ok()?.as_f64().map(|n| n as usize)
}

fn find_mention(text: &str, caret: usize) -> Option<Mention> {
    let end = byte_of(text, caret);
    let head = &text[..end];
    let at = head.rfind('@')?;
    let query = &head[at + 1..];
    let glued = head[..at].chars().next_back().is_some_and(char::is_alphanumeric);
    (!glued && !query.contains('\n') && !query.starts_with(' ') && query.chars().count() <= 40)
        .then(|| Mention { at, end, query: query.to_owned(), pick: 0 })
}

/// Ô soạn bình luận. `name` vừa là khóa bản nháp vừa là id của ô nhập.
/// `initial` khác rỗng nghĩa là đang sửa: khi đó có nút Hủy.
#[component]
fn Composer(name: String, initial: String, cta: String, make: Callback<String, Cmd>, onclose: EventHandler<()>) -> Element {
    let cc = use_card();
    let editing = !initial.is_empty();
    let name = use_signal(|| name);
    let mut text = use_signal(|| draft(&name.peek()).unwrap_or(initial));
    let mut busy = use_signal(|| false);
    let mut active = use_signal(|| editing);
    let mut mention = use_signal(|| None::<Mention>);
    let field = name.peek().replace(':', "-");

    let b = cc.board.get();
    let me = cc.board.store.my_id();
    let people: Vec<User> = mention.read().as_ref().map_or(vec![], |m| {
        let q = fold(&m.query);
        // Đã gõ trọn tên kèm dấu cách thì coi như chọn xong.
        let found = b.members.iter().map(|m| &m.user).filter(|u| u.id != me && fold(&u.name).contains(&q));
        found.take(6).cloned().collect()
    });
    let pick = mention.read().as_ref().map_or(0, |m| m.pick).min(people.len().saturating_sub(1));
    let picking = !people.is_empty();

    let send = use_callback(move |_: ()| {
        let t = text.peek().trim().to_owned();
        if t.is_empty() || busy() {
            return;
        }
        busy.set(true);
        mention.set(None);
        let (cmd, key) = (make.call(t), name.peek().clone());
        dioxus::core::spawn_forever(async move {
            let ok = cc.exec(cmd).await.is_some();
            if ok {
                drop_draft(&key);
            }
            if put(busy, false) && ok {
                text.set(String::new());
                onclose.call(());
            }
        });
    });
    let cancel = use_callback(move |_: ()| {
        drop_draft(&name.peek());
        onclose.call(());
    });
    let insert = use_callback({
        let field = field.clone();
        move |full_name: String| {
            let Some(m) = mention.take() else { return };
            let old = text.peek().clone();
            let rest = old[m.end..].trim_start_matches(' ');
            let head = format!("{}@{full_name} ", &old[..m.at]);
            let pos = head.encode_utf16().count();
            let new = head + rest;
            keep_draft(&name.peek(), &new);
            text.set(new);
            let _ = document::eval(&format!(
                "requestAnimationFrame(()=>{{const e=document.getElementById('{field}');e?.focus();e?.setSelectionRange({pos},{pos})}})"
            ));
        }
    });
    let names: Vec<String> = people.iter().map(|u| u.name.clone()).collect();
    let count = names.len();
    let empty = text.read().trim().is_empty();
    let shown = active() || !empty;
    let field2 = field.clone();
    rsx! {
        form { class: "cd-composer grow", onsubmit: move |e| { e.prevent_default(); send.call(()); },
            textarea {
                id: "{field}", class: "input cd-short", rows: if shown { 3 } else { 1 }, maxlength: 20000, readonly: busy(), value: "{text}",
                aria_label: if editing { "Sửa bình luận" } else { "Bình luận mới" }, placeholder: "Viết bình luận",
                role: "combobox", aria_autocomplete: "list", aria_expanded: picking, aria_controls: "{field}-people",
                aria_activedescendant: if picking { "{field}-p{pick}" },
                onmounted: move |e| async move { if editing { let _ = e.set_focus(true).await; } },
                onfocusin: move |_| active.set(true),
                onfocusout: move |_| { mention.set(None); active.set(editing); },
                oninput: move |e| {
                    let v = e.value();
                    keep_draft(&name.peek(), &v);
                    mention.set(caret(&field2).and_then(|c| find_mention(&v, c)));
                    text.set(v);
                },
                onkeydown: move |e| {
                    if e.is_composing() {
                        return;
                    }
                    let mut step = |d: usize| {
                        e.prevent_default();
                        if let Some(m) = mention.write().as_mut() { m.pick = (pick + d) % count; }
                    };
                    match e.key() {
                        Key::ArrowDown if picking => step(1),
                        Key::ArrowUp if picking => step(count - 1),
                        Key::Enter | Key::Tab if picking && !e.modifiers().ctrl() => { e.prevent_default(); insert.call(names[pick].clone()); }
                        Key::Escape if picking => { swallow(&e); mention.set(None); }
                        Key::Escape => { swallow(&e); super::leave(); }
                        Key::Enter if e.modifiers().ctrl() || e.modifiers().meta() => { e.prevent_default(); send.call(()); }
                        _ => {}
                    }
                },
            }
            ul { id: "{field}-people", class: "cd-people", role: "listbox", aria_label: "Nhắc thành viên", hidden: !picking,
                for (i , u) in people.into_iter().enumerate() {
                    {
                        let full = u.name.clone();
                        rsx! {
                            li {
                                key: "{u.id}", id: "{field}-p{i}", role: "option", aria_selected: i == pick, class: "menu-item",
                                // Giữ con trỏ trong ô nhập khi bấm chuột.
                                onmousedown: move |e| { e.prevent_default(); insert.call(full.clone()); },
                                Avatar { user: u.clone() }
                                span { class: "truncate", "{u.name}" }
                            }
                        }
                    }
                }
            }
            if shown {
                // Bấm nút không được làm ô nhập mất tiêu điểm, nếu không hàng nút biến mất trước khi nhận cú bấm.
                div { class: "row", onmousedown: move |e| e.prevent_default(),
                    Button { r#type: "submit", size: ButtonSize::Sm, disabled: empty || busy(), aria_busy: busy(),
                        if busy() { span { class: "spin", lucide::LoaderCircle { size: "16px" } } }
                        "{cta}"
                    }
                    if editing {
                        Button { r#type: "button", size: ButtonSize::Sm, variant: ButtonVariant::Ghost, disabled: busy(), onclick: move |_| cancel.call(()), "Hủy" }
                    }
                    span { class: "cd-hint hide-small", "Ctrl+Enter để gửi, @ để nhắc người khác" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_follows_caret() {
        let t = "Nhờ @Nguyễn V xem";
        let m = find_mention(t, 13).unwrap();
        assert_eq!((m.query.as_str(), &t[m.at..m.end]), ("Nguyễn V", "@Nguyễn V"));
        assert!(find_mention("a@tny.vn", 8).is_none());
        assert!(find_mention("@An\nxong", 7).is_none());
        assert!(find_mention("không có", 3).is_none());
    }
}
