//! Thương hiệu của tổ chức (logo, màu, ảnh nền) và ảnh nền bảng.

use crate::{
    App,
    auth::Auth,
    card::text,
    db::{Actor, Ctx, new_id},
    error::{Error, Result, bad},
    ops, perm, query,
    tenants::LinkPrefix,
};
use axum::{
    Extension, Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
};
use rusqlite::params;
use serde_json::{Value, json};
use tny_shared::*;

const SETTING: &str = "brand";
pub const MAX_IMAGE: usize = 6 * 1024 * 1024;

pub fn load(c: &Ctx) -> Result<Brand> {
    Ok(query::setting(c, SETTING)?.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default())
}

fn save(c: &Ctx, b: &Brand) -> Result<()> {
    c.run("INSERT INTO settings VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![SETTING, serde_json::to_string(b)?])?;
    Ok(())
}

/// Đặt tên khi tạo tổ chức mới.
pub fn set_name(c: &Ctx, name: &str) -> Result<()> {
    save(c, &Brand { name: text(name, "Tên tổ chức", 60)?, ..load(c)? })
}

/// Loại ảnh theo nội dung thật của tệp, không tin tên tệp hay header.
fn sniff(b: &[u8], svg: bool) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ if svg => {
            let head = String::from_utf8_lossy(&b[..b.len().min(1024)]).to_lowercase();
            let head = head.trim_start_matches('\u{feff}').trim_start();
            ((head.starts_with("<svg") || head.starts_with("<?xml") || head.starts_with("<!--")) && head.contains("<svg")).then_some("image/svg+xml")
        }
        _ => None,
    }
}

fn check(body: &[u8], svg: bool) -> Result<()> {
    if body.is_empty() {
        return bad("Chưa chọn ảnh nào.");
    }
    if body.len() > MAX_IMAGE {
        return bad("Ảnh quá lớn. Mỗi ảnh tối đa 6 MB.");
    }
    if sniff(body, svg).is_none() {
        return bad(if svg { "Chỉ nhận ảnh PNG, JPG, WebP hoặc SVG." } else { "Chỉ nhận ảnh PNG, JPG hoặc WebP." });
    }
    Ok(())
}

async fn serve(app: &App, file: String, public: bool) -> Result<Response> {
    let bytes = tokio::fs::read(app.db.files.join(file)).await.map_err(|_| Error::NotFound("ảnh"))?;
    let mime = sniff(&bytes, true).ok_or(Error::NotFound("ảnh"))?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            // Địa chỉ có kèm phiên bản nên lưu đệm lâu được.
            (header::CACHE_CONTROL, HeaderValue::from_static(if public { "public, max-age=31536000, immutable" } else { "private, max-age=31536000, immutable" })),
            // SVG mở trực tiếp có thể chứa mã: chặn mọi mã và tài nguyên ngoài.
            (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox")),
        ],
        bytes,
    )
        .into_response())
}

pub async fn site(State(app): State<App>, prefix: Option<Extension<LinkPrefix>>) -> Result<Json<Site>> {
    let slug = app.tenant.slug.clone();
    let brand = app.db.call(&Actor::system(), load).await?;
    Ok(Json(Site { brand, is_root: slug == ROOT_TENANT, tenant: slug, link_prefix: prefix.map(|p| p.0.0).unwrap_or_default() }))
}

pub async fn put(State(app): State<App>, Auth(a): Auth, Json(new): Json<Brand>) -> Result<Json<Brand>> {
    app.db
        .call(&a, move |c| {
            ops::need_site_admin(c)?;
            if !new.accent.is_empty() && !is_hex_color(&new.accent) {
                return bad("Màu thương hiệu phải ở dạng #rrggbb.");
            }
            let b = Brand {
                name: text(&new.name, "Tên hiển thị", 60)?,
                accent: new.accent.to_lowercase(),
                login_text: crate::card::limit(new.login_text.trim(), "Lời chào", 300)?,
                // Ảnh có đường tải riêng, không nhận từ đây.
                images: load(c)?.images,
                ..new
            };
            save(c, &b)?;
            Ok(Json(b))
        })
        .await
}

fn file_of(kind: BrandImage, version: &str) -> String {
    format!("brand-{}-{version}", kind.as_str())
}

fn kind_of(s: &str) -> Result<BrandImage> {
    BrandImage::parse(s).ok_or(Error::NotFound("loại ảnh"))
}

async fn admin(app: &App, a: &Actor) -> Result<()> {
    app.db.call(a, ops::need_site_admin).await
}

pub async fn upload(State(app): State<App>, Auth(a): Auth, Path(kind): Path<String>, body: Bytes) -> Result<Json<Brand>> {
    admin(&app, &a).await?;
    let kind = kind_of(&kind)?;
    check(&body, matches!(kind, BrandImage::Logo | BrandImage::LogoDark))?;
    let version = new_id();
    tokio::fs::write(app.db.files.join(file_of(kind, &version)), &body).await?;
    set_image(&app, &a, kind, Some(version)).await
}

/// Dùng một hình có sẵn trong thư viện.
pub async fn choose(State(app): State<App>, Auth(a): Auth, Path(kind): Path<String>, Json(key): Json<String>) -> Result<Json<Brand>> {
    admin(&app, &a).await?;
    let kind = kind_of(&kind)?;
    if wallpaper(&key).is_none() || !matches!(kind, BrandImage::Login | BrandImage::Home) {
        return bad("Hình nền này không có trong thư viện.");
    }
    set_image(&app, &a, kind, Some(format!("pic:{key}"))).await
}

pub async fn remove(State(app): State<App>, Auth(a): Auth, Path(kind): Path<String>) -> Result<Json<Brand>> {
    admin(&app, &a).await?;
    set_image(&app, &a, kind_of(&kind)?, None).await
}

async fn set_image(app: &App, a: &Actor, kind: BrandImage, version: Option<String>) -> Result<Json<Brand>> {
    app.db
        .call(a, move |c| {
            let mut b = load(c)?;
            let old = b.images.iter().filter(|i| i.0 == kind && !i.1.starts_with("pic:")).map(|i| file_of(kind, &i.1)).collect::<Vec<_>>();
            c.remove_files.borrow_mut().extend(old);
            b.images.retain(|i| i.0 != kind);
            b.images.extend(version.map(|v| (kind, v)));
            save(c, &b)?;
            Ok(Json(b))
        })
        .await
}

#[derive(Default, serde::Deserialize)]
pub struct Version {
    #[serde(default)]
    v: String,
}

pub async fn image(State(app): State<App>, Path(kind): Path<String>, Query(q): Query<Version>) -> Result<Response> {
    let kind = kind_of(&kind)?;
    let b = app.db.call(&Actor::system(), load).await?;
    let version = b.images.iter().find(|i| i.0 == kind).map(|i| i.1.clone()).ok_or(Error::NotFound("ảnh"))?;
    // Phiên bản lạ có thể là ảnh của tổ chức khác (thẻ trình duyệt cũ): không được lưu đệm dưới địa chỉ đó.
    if !q.v.is_empty() && q.v != version {
        return Err(Error::NotFound("ảnh"));
    }
    serve(&app, file_of(kind, &version), !q.v.is_empty()).await
}

// ── Ảnh nền bảng ────────────────────────────────────────────────────

fn board_file(board: &str, version: &str) -> String {
    format!("bg-{board}-{version}")
}

/// Tệp ảnh nền hiện tại của bảng, để dọn khi đổi nền hoặc xóa bảng.
pub fn board_image(c: &Ctx, board: &str) -> Result<Option<String>> {
    let bg: Option<String> = c.one("SELECT background FROM boards WHERE id=?", [board], |r| r.get(0))?;
    Ok(bg.and_then(|b| b.strip_prefix("img:").map(|v| board_file(board, v))))
}

pub async fn board_upload(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>, body: Bytes) -> Result<Json<Value>> {
    if !a.can_write {
        return Err(Error::Forbidden("Token này chỉ có quyền đọc.".into()));
    }
    let b = id.clone();
    app.db.call(&a, move |c| perm::need(c, &b, BoardRole::Admin).map(|_| ())).await?;
    check(&body, false)?;
    let version = new_id();
    let path = app.db.files.join(board_file(&id, &version));
    tokio::fs::write(&path, &body).await?;
    let done = app
        .db
        .call(&a, move |c| {
            perm::need(c, &id, BoardRole::Admin)?;
            c.remove_files.borrow_mut().extend(board_image(c, &id)?);
            let bg = format!("img:{version}");
            c.run("UPDATE boards SET background=? WHERE id=?", params![bg, id])?;
            crate::card::log(c, &id, None, "đã đổi ảnh nền bảng")?;
            Ok(Json(json!({ "background": bg })))
        })
        .await;
    if done.is_err() {
        let _ = tokio::fs::remove_file(path).await;
    }
    done
}

pub async fn board_background(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>) -> Result<Response> {
    let file = app
        .db
        .call(&a, move |c| {
            perm::access(c, &id)?;
            board_image(c, &id)?.ok_or(Error::NotFound("ảnh nền"))
        })
        .await?;
    serve(&app, file, false).await
}

// ── Chèn vào index.html ─────────────────────────────────────────────

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Đưa thương hiệu vào trang ngay từ máy chủ, để không bị nháy màu và tên lúc tải.
pub fn dress(html: &str, b: &Brand) -> String {
    let attrs: String = brand_attrs(b).iter().map(|(k, v)| format!(" {k}=\"{v}\"")).collect();
    let mut out = html.replacen("<html lang=\"vi\"", &format!("<html lang=\"vi\"{attrs}"), 1);
    if let (Some(i), Some(j)) = (out.find("<title>"), out.find("</title>")) {
        out.replace_range(i + 7..j, &escape(&b.name));
    }
    if let Some(u) = b.image(BrandImage::Logo) {
        out = out.replacen("<link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\" />", &format!("<link rel=\"icon\" href=\"{}\" />", escape(&u)), 1);
    }
    let css = brand_css(b);
    // Đặt ở đầu <body>: chắc chắn đứng sau mọi tệp kiểu trong <head> nên được ưu tiên.
    if css.is_empty() { out } else { out.replacen("<body>", &format!("<body><style id=\"brand\">{css}</style>"), 1) }
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn dress_escapes_and_orders() {
        let html = "<html lang=\"vi\"><head><title>TNY</title><link rel=\"icon\" href=\"/favicon.svg\" type=\"image/svg+xml\" /></head><body><div></div></body></html>";
        let b = Brand { name: "A</title><script>".into(), accent: "#aa0033".into(), topbar: TopbarStyle::Dark, images: vec![(BrandImage::Logo, "v1".into())], ..Default::default() };
        let out = dress(html, &b);
        assert!(out.contains("<title>A&lt;/title&gt;&lt;script&gt;</title>") && out.contains("data-topbar=\"dark\""), "{out}");
        assert!(out.contains("<body><style id=\"brand\">:root{--accent:#aa0033") && out.contains("href=\"/api/brand/image/logo?v=v1\""), "{out}");
        assert_eq!(dress(html, &Brand::default()), html);
    }

    #[test]
    fn images_are_recognised_by_content() {
        assert_eq!(sniff(b"\x89PNG\r\n", false), Some("image/png"));
        assert_eq!(sniff(b"<html><svg>", true), None);
        assert_eq!(sniff(b"<?xml version='1.0'?><svg xmlns=''>", true), Some("image/svg+xml"));
        assert_eq!(sniff(b"<svg>", false), None);
    }
}
