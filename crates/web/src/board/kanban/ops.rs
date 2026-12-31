//! Lệnh trên thẻ và danh sách: sửa ngay trên màn hình, gửi máy chủ, và cho hoàn tác khi có thể.

use super::{BoardCtx, Kan};
use crate::time;
use chrono::Duration;
use dioxus::prelude::WritableExt;
use tny_shared::*;

/// Vị trí số thực để chèn vào `index` trong dãy đã sắp xếp (cùng cách tính với máy chủ).
fn pos_at(sorted: &[f64], index: usize) -> f64 {
    match (index.checked_sub(1).and_then(|i| sorted.get(i)), sorted.get(index)) {
        (Some(a), Some(z)) => (a + z) / 2.0,
        (Some(a), None) => a + 1024.0,
        (None, Some(z)) => z - 1024.0,
        (None, None) => 1024.0,
    }
}

/// Tên thẻ rút gọn để đặt vào câu thông báo.
fn brief(title: &str) -> String {
    if title.chars().count() > 40 { title.chars().take(39).chain(['…']).collect() } else { title.to_owned() }
}

/// Chạy `run`; xong hết thì mời hoàn tác bằng `back`. Lời mời chỉ hiện sau khi máy chủ đã nhận,
/// nên lệnh hoàn tác không bao giờ tới trước lệnh gốc.
fn undoable(ctx: BoardCtx, run: Cmd, title: String, back: Vec<Cmd>) {
    dioxus::core::spawn_forever(async move {
        if ctx.exec(run).await.is_none() {
            return;
        }
        // Người dùng có thể đã sang trang khác khi bấm Hoàn tác: chỉ dùng `store` và `reload`, vốn an toàn lúc đó.
        ctx.store.undo(title, move || {
            let back = back.clone();
            dioxus::core::spawn_forever(async move {
                for cmd in back {
                    if ctx.store.exec(cmd).await.is_none() {
                        break;
                    }
                }
                ctx.reload();
            });
        });
    });
}

fn unarchive(id: &str) -> Cmd {
    Cmd::UpdateCard { id: id.to_owned(), patch: CardPatch { archived: Some(false), ..Default::default() } }
}

// ── Thẻ ─────────────────────────────────────────────────────────────

pub fn edit_card(ctx: BoardCtx, id: &str, f: impl FnOnce(&mut Card)) {
    ctx.optimistic(|b| {
        if let Some(c) = b.cards.iter_mut().find(|c| c.id == id) {
            f(c);
        }
    });
}

/// `index` là vị trí trong danh sách đích sau khi đã bỏ chính thẻ này ra.
pub fn move_card(mut kan: Kan, id: &str, list: &str, index: usize) {
    let b = kan.ctx.get();
    let (Some(card), Some(to)) = (b.cards.iter().find(|c| c.id == id), b.list(list)) else { return };
    let others: Vec<f64> = b.cards_in(list).into_iter().filter(|c| c.id != id).map(|c| c.pos).collect();
    let index = index.min(others.len());
    if card.list_id == list && b.cards_in(list).iter().position(|c| c.id == id) == Some(index) {
        return;
    }
    let pos = pos_at(&others, index);
    kan.say.set(format!("Đã chuyển “{}” tới {}, vị trí {} trên {}.", card.title, to.name, index + 1, others.len() + 1));
    if card.list_id != list {
        kan.mine.write().insert(id.to_owned());
    }
    edit_card(kan.ctx, id, |c| {
        c.list_id = list.to_owned();
        c.pos = pos;
    });
    kan.ctx.run(Cmd::MoveCard { id: id.to_owned(), list_id: list.to_owned(), index: Some(index) });
}

pub fn archive_card(mut kan: Kan, id: &str) {
    let b = kan.ctx.get();
    let Some(card) = b.cards.iter().find(|c| c.id == id) else { return };
    let index = b.cards_in(&card.list_id).iter().position(|c| c.id == id);
    let title = format!("Đã lưu trữ thẻ “{}”", brief(&card.title));
    kan.say.set(title.clone());
    edit_card(kan.ctx, id, |c| c.archived = true);
    let run = Cmd::UpdateCard { id: id.to_owned(), patch: CardPatch { archived: Some(true), ..Default::default() } };
    // Khôi phục đưa thẻ về cuối danh sách, nên phải chuyển lại đúng chỗ cũ.
    undoable(kan.ctx, run, title, vec![unarchive(id), Cmd::MoveCard { id: id.to_owned(), list_id: card.list_id.clone(), index }]);
}

pub fn set_done(mut kan: Kan, id: &str, done: bool) {
    edit_card(kan.ctx, id, |c| {
        c.done = done;
        kan.say.set(format!("{} “{}”.", if done { "Đã hoàn thành" } else { "Đã bỏ đánh dấu hoàn thành" }, c.title));
    });
    kan.ctx.run(Cmd::UpdateCard { id: id.to_owned(), patch: CardPatch { done: Some(done), ..Default::default() } });
}

pub fn set_due(ctx: BoardCtx, id: &str, due: Option<String>) {
    edit_card(ctx, id, |c| c.due = due.clone());
    ctx.run(Cmd::UpdateCard { id: id.to_owned(), patch: CardPatch { due: Some(due), ..Default::default() } });
}

fn toggle(v: &mut Vec<String>, id: &str, on: bool) {
    v.retain(|x| x != id);
    if on {
        v.push(id.to_owned());
    }
}

pub fn set_label(ctx: BoardCtx, id: &str, label: &str, on: bool) {
    edit_card(ctx, id, |c| toggle(&mut c.labels, label, on));
    ctx.run(Cmd::SetCardLabel { id: id.to_owned(), label_id: label.to_owned(), on });
}

pub fn set_member(ctx: BoardCtx, id: &str, user: &str, on: bool) {
    edit_card(ctx, id, |c| toggle(&mut c.members, user, on));
    ctx.run(Cmd::SetCardMember { id: id.to_owned(), user_id: user.to_owned(), on });
}

/// Các mốc hạn chót hay dùng: (tên, giá trị).
pub fn due_presets() -> [(&'static str, String); 3] {
    let (now, today) = (time::now(), time::today());
    let at = |d: chrono::NaiveDate, h, m| d.and_hms_opt(h, m, 0).map(time::fmt).unwrap_or_default();
    // Đã quá 17:00 thì “hôm nay” là hết ngày, nếu không thẻ sẽ quá hạn ngay.
    let tonight = at(today, 17, 0);
    let tonight = if tonight <= time::fmt(now) { at(today, 23, 59) } else { tonight };
    [("Hôm nay", tonight), ("Ngày mai", at(today + Duration::days(1), 17, 0)), ("Thứ Hai tuần sau", at(time::monday(today) + Duration::days(7), 17, 0))]
}

// ── Danh sách ───────────────────────────────────────────────────────

pub fn move_list(ctx: BoardCtx, id: &str, index: usize) {
    let b = ctx.get();
    let others: Vec<String> = b.open_lists().into_iter().filter(|l| l.id != id).map(|l| l.id.clone()).collect();
    ctx.optimistic(|b| {
        for l in &mut b.lists {
            if l.id == id {
                l.pos = index as f64;
            } else if let Some(i) = others.iter().position(|o| *o == l.id) {
                l.pos = if i < index { i } else { i + 1 } as f64;
            }
        }
    });
    ctx.run(Cmd::MoveList { id: id.to_owned(), index });
}

pub fn archive_list(ctx: BoardCtx, id: &str) {
    let b = ctx.get();
    let Some(index) = b.open_lists().iter().position(|l| l.id == id) else { return };
    let title = format!("Đã lưu trữ danh sách “{}”", brief(b.list(id).map_or("", |l| &l.name)));
    ctx.optimistic(|b| {
        if let Some(l) = b.lists.iter_mut().find(|l| l.id == id) {
            l.archived = true;
        }
    });
    let id = id.to_owned();
    undoable(ctx, Cmd::ArchiveList { id: id.clone(), archived: true }, title, vec![Cmd::ArchiveList { id: id.clone(), archived: false }, Cmd::MoveList { id, index }]);
}

pub fn archive_all(ctx: BoardCtx, list: &str) {
    let b = ctx.get();
    // Ghi lại đúng những thẻ sắp lưu trữ, theo thứ tự: khôi phục lần lượt thì thứ tự cũ được giữ.
    let ids: Vec<String> = b.cards_in(list).into_iter().map(|c| c.id.clone()).collect();
    if ids.is_empty() {
        return;
    }
    ctx.optimistic(|b| b.cards.iter_mut().filter(|c| c.list_id == list).for_each(|c| c.archived = true));
    undoable(ctx, Cmd::ArchiveAllCards { list_id: list.to_owned() }, format!("Đã lưu trữ {} thẻ", ids.len()), ids.iter().map(|id| unarchive(id)).collect());
}

pub fn move_all(mut kan: Kan, from: &str, to: &str) {
    let b = kan.ctx.get();
    let ids: Vec<String> = b.cards_in(from).into_iter().map(|c| c.id.clone()).collect();
    if ids.is_empty() {
        return;
    }
    kan.mine.write().extend(ids.iter().cloned());
    let last = b.cards_in(to).last().map_or(0.0, |c| c.pos);
    kan.ctx.optimistic(|b| {
        for c in &mut b.cards {
            if let Some(i) = ids.iter().position(|id| *id == c.id) {
                c.list_id = to.to_owned();
                c.pos = last + (i as f64 + 1.0) * 1024.0;
            }
        }
    });
    let title = format!("Đã chuyển {} thẻ sang “{}”", ids.len(), brief(b.list(to).map_or("", |l| &l.name)));
    let back = ids.into_iter().map(|id| Cmd::MoveCard { id, list_id: from.to_owned(), index: None }).collect();
    undoable(kan.ctx, Cmd::MoveAllCards { from: from.to_owned(), to: to.to_owned() }, title, back);
}
