//! Tệp đính kèm, xuất dữ liệu và nhập từ Trello.

use crate::{
    App,
    auth::Auth,
    card::{self, log},
    db::{Ctx, DT, new_id, now},
    error::{Error, Result, bad},
    ops, perm, query,
};
use axum::{
    Json,
    body::Body,
    extract::{Multipart, Path, Query, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use tny_shared::*;
use tokio::io::AsyncWriteExt;

pub const MAX_FILE: usize = 25 * 1024 * 1024;

pub async fn upload(State(app): State<App>, Auth(actor): Auth, Path(card_id): Path<String>, mut form: Multipart) -> Result<Json<Value>> {
    if !actor.can_write {
        return Err(Error::Forbidden("Token này chỉ có quyền đọc.".into()));
    }
    // Kiểm tra quyền trước khi nhận dữ liệu.
    let k = card_id.clone();
    app.db.call(&actor, move |c| perm::edit(c, &perm::board_of(c, "cards", &k)?).map(|_| ())).await?;
    let field_err = |_| Error::Bad("Tải tệp lên bị gián đoạn hoặc tệp quá lớn (tối đa 25 MB).".into());
    let mut field = loop {
        match form.next_field().await.map_err(field_err)? {
            Some(f) if f.name() == Some("file") => break f,
            Some(_) => continue,
            None => return bad("Chưa chọn tệp nào."),
        }
    };
    let name: String = field.file_name().unwrap_or("tệp").rsplit(['/', '\\']).next().unwrap_or("tệp").chars().filter(|c| !c.is_control()).take(200).collect();
    let mime = mime_guess::from_path(&name).first_or_octet_stream().essence_str().to_owned();
    let id = new_id();
    let path = app.db.files.join(&id);
    let written: Result<usize> = async {
        let mut f = tokio::fs::File::create(&path).await?;
        let mut size = 0;
        while let Some(chunk) = field.chunk().await.map_err(field_err)? {
            size += chunk.len();
            if size > MAX_FILE {
                return bad("Tệp quá lớn. Mỗi tệp tối đa 25 MB.");
            }
            f.write_all(&chunk).await?;
        }
        f.flush().await?;
        Ok(size)
    }
    .await;
    let saved = match written {
        Ok(size) => {
            let id = id.clone();
            app.db
                .call(&actor, move |c| {
                    let b = perm::board_of(c, "cards", &card_id)?;
                    perm::edit(c, &b)?;
                    c.run(
                        "INSERT INTO attachments(id,card_id,user_id,is_link,name,url,mime,size,created_at) VALUES(?,?,?,0,?,?,?,?,?)",
                        params![id, card_id, c.uid(), name, format!("/api/files/{id}"), mime, size as i64, now()],
                    )?;
                    card::touch(c, &card_id)?;
                    log(c, &b, Some(&card_id), format!("đã đính kèm tệp {name}"))?;
                    Ok(Json(json!({ "id": id })))
                })
                .await
        }
        Err(e) => Err(e),
    };
    if saved.is_err() {
        let _ = tokio::fs::remove_file(&path).await;
    }
    saved
}

/// Mã hóa phần trăm theo RFC 5987 cho tên tệp tiếng Việt.
fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn disposition(kind: &str, name: &str) -> HeaderValue {
    HeaderValue::from_str(&format!("{kind}; filename*=UTF-8''{}", encode(name))).unwrap_or(HeaderValue::from_static("attachment"))
}

pub async fn download(State(app): State<App>, Auth(actor): Auth, Path(id): Path<String>) -> Result<Response> {
    let key = id.clone();
    let (name, mime) = app
        .db
        .call(&actor, move |c| {
            perm::card_of(c, "attachments", &key)?;
            c.one("SELECT name,mime FROM attachments WHERE id=? AND is_link=0", [&key], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .ok_or(Error::NotFound("tệp đính kèm"))
        })
        .await?;
    // `id` đã khớp với một dòng trong cơ sở dữ liệu nên không thể trỏ ra ngoài thư mục tệp.
    let bytes = tokio::fs::read(app.db.files.join(&id)).await.map_err(|_| Error::NotFound("tệp đính kèm"))?;
    // Chỉ ảnh an toàn được mở trực tiếp; loại khác (HTML, SVG…) buộc tải về để không chạy mã trên tên miền này.
    let inline = matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp");
    let mime = if inline { mime } else { "application/octet-stream".into() };
    let mut r = Body::from(bytes).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&mime)?);
    h.insert(header::CONTENT_DISPOSITION, disposition(if inline { "inline" } else { "attachment" }, &name));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(r)
}

pub async fn export_json(State(app): State<App>, Auth(actor): Auth, Path(id): Path<String>) -> Result<Response> {
    let (name, v) = app
        .db
        .call(&actor, move |c| {
            let b = query::board(c, &id)?;
            let cards = b.cards.iter().map(|k| query::card_detail(c, &k.id)).collect::<Result<Vec<_>>>()?;
            Ok((b.name.clone(), json!({ "format": "tny-board", "version": 1, "board": b, "cards": cards })))
        })
        .await?;
    Ok(([(header::CONTENT_TYPE, HeaderValue::from_static("application/json")), (header::CONTENT_DISPOSITION, disposition("attachment", &format!("{name}.json")))], v.to_string()).into_response())
}

/// Bọc ô CSV; thêm dấu nháy trước = + - @ để Excel không hiểu nội dung là công thức.
fn cell(s: &str) -> String {
    let safe = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_owned() };
    format!("\"{}\"", safe.replace('"', "\"\""))
}

pub async fn export_csv(State(app): State<App>, Auth(actor): Auth, Path(id): Path<String>) -> Result<Response> {
    let (name, csv) = app
        .db
        .call(&actor, move |c| {
            let b = query::board(c, &id)?;
            let mut head: Vec<String> = ["Số", "Tên thẻ", "Danh sách", "Nhãn", "Thành viên", "Bắt đầu", "Hạn chót", "Hoàn thành", "Lưu trữ", "Mô tả"].map(String::from).to_vec();
            head.extend(b.fields.iter().map(|f| f.name.clone()));
            // BOM để Excel nhận đúng tiếng Việt.
            let mut out = String::from("\u{feff}") + &head.iter().map(|h| cell(h)).collect::<Vec<_>>().join(",") + "\r\n";
            for k in &b.cards {
                let desc: String = c.one("SELECT description FROM cards WHERE id=?", [&k.id], |r| r.get(0))?.unwrap_or_default();
                let labels = b.labels.iter().filter(|l| k.labels.contains(&l.id)).map(|l| l.name.as_str()).collect::<Vec<_>>().join("; ");
                let people = b.members.iter().filter(|m| k.members.contains(&m.user.id)).map(|m| m.user.name.as_str()).collect::<Vec<_>>().join("; ");
                let yes = |v: bool| if v { "Có" } else { "" }.to_owned();
                let mut row = vec![
                    k.number.to_string(),
                    k.title.clone(),
                    b.list(&k.list_id).map(|l| l.name.clone()).unwrap_or_default(),
                    labels,
                    people,
                    k.start.clone().unwrap_or_default().replace('T', " "),
                    k.due.clone().unwrap_or_default().replace('T', " "),
                    yes(k.done),
                    yes(k.archived),
                    desc,
                ];
                row.extend(b.fields.iter().map(|f| k.fields.iter().find(|v| v.field_id == f.id).map(|v| v.value.clone()).unwrap_or_default()));
                out += &(row.iter().map(|s| cell(s)).collect::<Vec<_>>().join(",") + "\r\n");
            }
            Ok((b.name, out))
        })
        .await?;
    Ok(([(header::CONTENT_TYPE, HeaderValue::from_static("text/csv; charset=utf-8")), (header::CONTENT_DISPOSITION, disposition("attachment", &format!("{name}.csv")))], csv).into_response())
}

#[derive(Deserialize)]
pub struct ImportQuery {
    workspace_id: String,
}

pub async fn import_trello(State(app): State<App>, Auth(actor): Auth, Query(q): Query<ImportQuery>, Json(v): Json<Value>) -> Result<Json<Value>> {
    if !actor.can_write {
        return Err(Error::Forbidden("Token này chỉ có quyền đọc.".into()));
    }
    app.db.call(&actor, move |c| import(c, &q.workspace_id, &v).map(Json)).await
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v[k].as_array().map(Vec::as_slice).unwrap_or_default()
}
fn cut(t: &str, n: usize) -> String {
    t.chars().take(n).collect()
}

/// Trello lưu giờ UTC; đổi về giờ địa phương.
fn trello_dt(v: &Value) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok()?;
    Some(t.with_timezone(crate::db::local_now().offset()).format(DT).to_string())
}

fn trello_color(c: &str) -> &str {
    let base = c.split('_').next().unwrap_or("");
    match base {
        "green" | "yellow" | "orange" | "red" | "purple" | "blue" | "pink" => base,
        "sky" => "teal",
        "lime" => "green",
        "black" => "gray",
        _ => "gray",
    }
}

pub fn import(c: &Ctx, ws: &str, v: &Value) -> Result<Value> {
    perm::need_ws(c, ws, WsRole::Member)?;
    if !v["lists"].is_array() || !v["cards"].is_array() {
        return bad("Tệp này không phải bản xuất JSON của Trello. Trong Trello, mở Menu bảng → In, xuất và chia sẻ → Xuất JSON.");
    }
    let name = cut(s(v, "name"), 200);
    let bid = ops::insert_board(c, ws, if name.trim().is_empty() { "Bảng từ Trello" } else { &name }, "blue", Visibility::Workspace)?;
    c.run("DELETE FROM labels WHERE board_id=?", [&bid])?;
    c.run("UPDATE boards SET description=? WHERE id=?", params![cut(s(v, "desc"), 10_000), bid])?;

    let mut labels = HashMap::new();
    for l in arr(v, "labels") {
        labels.insert(s(l, "id"), card::find_or_create_label(c, &bid, &cut(s(l, "name"), 100), trello_color(s(l, "color")))?);
    }
    let by_pos = |a: &&Value, b: &&Value| a["pos"].as_f64().unwrap_or(0.0).total_cmp(&b["pos"].as_f64().unwrap_or(0.0));
    let mut lists = HashMap::new();
    let mut src: Vec<&Value> = arr(v, "lists").iter().collect();
    src.sort_by(by_pos);
    for (i, l) in src.into_iter().enumerate() {
        let id = new_id();
        let n = cut(s(l, "name").trim(), 200);
        let archived = l["closed"].as_bool().unwrap_or(false);
        c.run(
            "INSERT INTO lists(id,board_id,name,pos,archived) VALUES(?,?,?,?,?)",
            params![id, bid, if n.is_empty() { "Không tên" } else { &n }, (i as f64 + 1.0) * 1024.0, archived],
        )?;
        lists.insert(s(l, "id"), id);
    }
    let mut cards = HashMap::new();
    let mut src: Vec<&Value> = arr(v, "cards").iter().collect();
    src.sort_by(by_pos);
    for (i, k) in src.into_iter().enumerate() {
        let Some(list) = lists.get(s(k, "idList")) else { continue };
        let id = new_id();
        let title = cut(s(k, "name").trim(), 500);
        let done = k["dueComplete"].as_bool().unwrap_or(false);
        c.run(
            "INSERT INTO cards(id,board_id,list_id,number,title,description,pos,start,due,done,archived,created_by,created_at,updated_at,completed_at)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?13,?14)",
            params![
                id, bid, list, card::next_number(c, &bid)?, if title.is_empty() { "Không tên" } else { &title }, cut(s(k, "desc"), 50_000),
                (i as f64 + 1.0) * 1024.0, trello_dt(&k["start"]), trello_dt(&k["due"]), done, k["closed"].as_bool().unwrap_or(false),
                c.uid(), now(), done.then(now)
            ],
        )?;
        for l in arr(k, "idLabels").iter().filter_map(|l| labels.get(l.as_str()?)) {
            c.run("INSERT OR IGNORE INTO card_labels(card_id,label_id) VALUES(?,?)", params![id, l])?;
        }
        for a in arr(k, "attachments") {
            let url = s(a, "url");
            if url.starts_with("https://") || url.starts_with("http://") {
                let n = if s(a, "name").is_empty() { url } else { s(a, "name") };
                c.run(
                    "INSERT INTO attachments(id,card_id,user_id,is_link,name,url,created_at) VALUES(?,?,?,1,?,?,?)",
                    params![new_id(), id, c.uid(), cut(n, 200), cut(url, 2000), now()],
                )?;
            }
        }
        cards.insert(s(k, "id"), id);
    }
    for l in arr(v, "checklists") {
        let Some(card) = cards.get(s(l, "idCard")) else { continue };
        let id = new_id();
        c.run("INSERT INTO checklists(id,card_id,name,pos) VALUES(?,?,?,?)", params![id, card, cut(s(l, "name"), 200), l["pos"].as_f64().unwrap_or(0.0)])?;
        for i in arr(l, "checkItems") {
            c.run(
                "INSERT INTO checklist_items(id,checklist_id,text,done,pos,due) VALUES(?,?,?,?,?,?)",
                params![new_id(), id, cut(s(i, "name"), 1000), s(i, "state") == "complete", i["pos"].as_f64().unwrap_or(0.0), trello_dt(&i["due"])],
            )?;
        }
    }
    // Bình luận: người viết bên Trello có thể không có tài khoản ở đây nên ghi tên vào nội dung.
    for a in arr(v, "actions").iter().filter(|a| s(a, "type") == "commentCard") {
        let Some(card) = cards.get(s(&a["data"]["card"], "id")) else { continue };
        let at = chrono::DateTime::parse_from_rfc3339(s(a, "date")).map(|d| d.timestamp_millis()).unwrap_or_else(|_| now());
        let text = format!("**{}** (từ Trello): {}", s(&a["memberCreator"], "fullName"), cut(s(&a["data"], "text"), 19_000));
        c.run("INSERT INTO comments(id,card_id,user_id,text,created_at) VALUES(?,?,?,?,?)", params![new_id(), card, c.uid(), text, at])?;
    }
    log(c, &bid, None, "đã nhập dữ liệu từ Trello")?;
    Ok(json!({ "id": bid, "lists": lists.len(), "cards": cards.len() }))
}
