mod ai;
mod auth;
mod brand;
mod card;
mod db;
mod error;
mod export;
mod files;
mod llm;
mod mcp;
mod net;
mod ops;
mod perm;
mod query;
mod rules;
mod sso;
mod tenants;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_sso;
#[cfg(test)]
mod tests_tenants;
mod tools;

use auth::Auth;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderName, HeaderValue, StatusCode, Uri, header},
    middleware,
    response::{
        IntoResponse, Response,
        sse::{Event as Sse, KeepAlive, Sse as SseResponse},
    },
    routing::{get, post, put},
};
use db::{Actor, Db, Out};
use error::{Error, Result};
use futures::Stream;
use serde::Deserialize;
use serde_json::Value;
use std::{convert::Infallible, net::SocketAddr, path::PathBuf, sync::Arc, time::Duration};
use tny_shared::*;
use tokio::sync::broadcast::error::RecvError;
use tower_http::{compression::CompressionLayer, set_header::SetResponseHeaderLayer, trace::TraceLayer};

#[derive(Clone)]
pub struct App {
    pub db: Db,
    pub ai: Arc<ai::Ai>,
    pub limiter: Arc<auth::Limiter>,
    pub sso: Arc<sso::Sso>,
    /// Đặt cờ Secure cho cookie khi chạy sau HTTPS.
    pub secure: bool,
    pub tenant: Arc<tenants::Info>,
    /// Chỉ tổ chức gốc mới có: nơi quản lý các tổ chức khác.
    pub platform: Option<Arc<tenants::Platform>>,
}

/// Giao diện web đã biên dịch, nhúng thẳng vào tệp thực thi.
#[derive(rust_embed::RustEmbed)]
#[folder = "../../dist"]
struct Web;

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn flag(k: &str) -> bool {
    env(k).is_some_and(|v| v == "1" || v == "true")
}

/// Nạp tệp `.env` (KEY=VALUE) nếu có; biến môi trường sẵn có được ưu tiên.
fn load_dotenv() {
    let Ok(text) = std::fs::read_to_string(".env") else { return };
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        if let Some((k, v)) = line.split_once('=')
            && std::env::var_os(k.trim()).is_none()
        {
            // SAFETY: gọi ở đầu main, trước khi tạo bất kỳ luồng nào.
            unsafe { std::env::set_var(k.trim(), v.trim().trim_matches('"')) };
        }
    }
}

fn main() -> anyhow::Result<()> {
    load_dotenv();
    tracing_subscriber::fmt().with_max_level(tracing::Level::INFO).init();
    tokio::runtime::Runtime::new()?.block_on(serve())
}

async fn serve() -> anyhow::Result<()> {
    if let Some(h) = env("TNY_TIMEZONE") {
        let h = h.parse::<i32>().ok().filter(|h| (-12..=14).contains(h));
        db::set_timezone(h.ok_or_else(|| anyhow::anyhow!("TNY_TIMEZONE phải là số giờ lệch UTC, từ -12 đến 14"))?);
    }
    let dir = PathBuf::from(env("TNY_DATA").unwrap_or_else(|| "data".into()));
    let opts = tenants::Options {
        base: env("TNY_BASE_DOMAIN"),
        secure: flag("TNY_HTTPS"),
        allow_private: flag("TNY_ALLOW_PRIVATE_URLS"),
        ai_shared: flag("TNY_AI_SHARED"),
    };
    let secure = opts.secure;
    let db = Db::open(&dir)?;
    let platform = tenants::Platform::open(&dir, opts)?;
    let app = App::new(db, tenants::Info::default(), Some(platform.clone()), secure)?;

    let (bg, all) = (app.db.clone(), platform.clone());
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(60));
        loop {
            tick.tick().await;
            if let Err(e) = bg.call(&Actor::system(), rules::scan_due).await {
                tracing::error!("quét hạn chót lỗi: {e:?}");
            }
            all.scan_due().await;
        }
    });

    let addr = env("TNY_ADDR").unwrap_or_else(|| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| anyhow::anyhow!("không mở được {addr}: {e}"))?;
    println!("TNY đang chạy tại http://{}", listener.local_addr()?);
    println!("  Dữ liệu: {}", std::path::absolute(&dir)?.display());
    println!("  Trợ lý AI: {}", app.ai.llm().map_or("chưa bật (cấu hình trong trang Quản trị hệ thống)".into(), |l| l.model().to_owned()));
    axum::serve(listener, tenants::edge(platform, app).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            // Kết nối SSE không tự đóng, nên chỉ chờ một chút rồi thoát.
            tokio::spawn(async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                std::process::exit(0);
            });
        })
        .await?;
    Ok(())
}

pub fn router(app: App) -> Router {
    let api = Router::new()
        .route("/auth/info", get(auth::info))
        .route("/auth/login", post(auth::login))
        .route("/auth/register", post(auth::register))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/sso/start", get(sso::start))
        .route("/auth/sso/callback", get(sso::callback))
        .route("/me", get(me))
        .route("/home", get(home))
        .route("/cmd", post(cmd))
        .route("/workspaces/{id}", get(workspace))
        .route("/boards/{id}", get(board))
        .route("/boards/{id}/activity", get(activity))
        .route("/boards/{id}/export.json", get(files::export_json))
        .route("/boards/{id}/export.csv", get(files::export_csv))
        .route("/boards/{id}/export/{format}", get(export::board))
        .route("/export/{format}", post(export::from_view).layer(DefaultBodyLimit::max(20 * 1024 * 1024)))
        .route("/cards/{id}", get(card_detail))
        .route("/cards/{id}/attachments", post(files::upload).layer(DefaultBodyLimit::max(files::MAX_FILE + 64 * 1024)))
        .route("/files/{id}", get(files::download))
        .route("/import/trello", post(files::import_trello).layer(DefaultBodyLimit::max(100 * 1024 * 1024)))
        .route("/search", get(search))
        .route("/mine", get(mine))
        .route("/notifications", get(notifications))
        .route("/tokens", get(tokens))
        .route("/invites/{token}", get(invite))
        .route("/admin/users", get(admin_users))
        .route("/admin/tenants", get(tenants::list).post(tenants::create))
        .route("/admin/tenants/{slug}", put(tenants::update).delete(tenants::remove))
        .route("/admin/tenants/{slug}/reset-admin", post(tenants::reset_admin))
        .route("/admin/sso", get(sso::show).put(sso::save))
        .route("/admin/sso/test", post(sso::test))
        .route("/admin/llm", get(llm::get).put(llm::put).delete(llm::reset))
        .route("/admin/llm/test", post(llm::test))
        .route("/site", get(brand::site))
        .route("/brand/image/{kind}", get(brand::image))
        .route("/admin/brand", put(brand::put))
        .route("/admin/brand/image/{kind}", post(brand::upload).put(brand::choose).delete(brand::remove).layer(DefaultBodyLimit::max(brand::MAX_IMAGE + 1024)))
        .route("/boards/{id}/background", get(brand::board_background).post(brand::board_upload).layer(DefaultBodyLimit::max(brand::MAX_IMAGE + 1024)))
        .route("/events", get(events))
        .route("/ai/chat", post(ai::chat))
        .route("/ai/chats", get(chats))
        .route("/ai/chats/{id}", get(chat_items))
        .route("/ai/card", post(ai::card_ai))
        .route("/ai/board", post(ai::board_ai))
        .fallback(|| async { Error::NotFound("địa chỉ API") });

    let mcp = Router::new()
        .route_service("/mcp", mcp::service(app.clone()))
        .layer(middleware::from_fn_with_state(app.clone(), auth::mcp_auth));

    let head = |k: &'static str, v: &'static str| SetResponseHeaderLayer::if_not_present(HeaderName::from_static(k), HeaderValue::from_static(v));
    Router::new()
        .nest("/api", api)
        .merge(mcp)
        .fallback(web)
        .layer(middleware::from_fn(auth::same_origin))
        .layer(head("x-content-type-options", "nosniff"))
        .layer(head("referrer-policy", "same-origin"))
        .layer(head(
            "content-security-policy",
            "default-src 'self'; script-src 'self' 'unsafe-inline' 'unsafe-eval'; style-src 'self' 'unsafe-inline'; \
             img-src 'self' data: blob:; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'",
        ))
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

async fn web(State(app): State<App>, uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let (file, path) = match Web::get(path).filter(|_| !path.is_empty()) {
        Some(f) => (f, path),
        // Địa chỉ trong ứng dụng (/b/…, /login…) do giao diện tự xử lý.
        None if !path.contains('.') => match Web::get("index.html") {
            Some(f) => (f, "index.html"),
            None => return (StatusCode::SERVICE_UNAVAILABLE, "Chưa có giao diện web. Hãy chạy build.ps1 trước.").into_response(),
        },
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    // Tệp có mã băm trong tên (và phông chữ) thì lưu đệm vĩnh viễn; index.html luôn hỏi lại.
    let cache = if path.contains("-dxh") || path.ends_with(".woff2") || path.starts_with("bg/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    if path == "index.html" {
        let brand = app.db.call(&Actor::system(), brand::load).await.unwrap_or_default();
        let html = brand::dress(&String::from_utf8_lossy(&file.data), &brand);
        return ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, cache)], html).into_response();
    }
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    ([(header::CONTENT_TYPE, mime.essence_str()), (header::CACHE_CONTROL, cache)], Body::from(file.data)).into_response()
}

async fn cmd(State(app): State<App>, Auth(a): Auth, Json(cmd): Json<Cmd>) -> Result<Json<Value>> {
    app.db.call(&a, move |c| ops::exec(c, cmd).map(Json)).await
}
async fn me(State(app): State<App>, Auth(a): Auth) -> Result<Json<Me>> {
    let llm = app.ai.llm();
    app.db.call(&a, move |c| query::me(c, llm.is_some(), llm.as_ref().map_or("", |l| l.model())).map(Json)).await
}
async fn home(State(app): State<App>, Auth(a): Auth) -> Result<Json<Home>> {
    app.db.call(&a, |c| query::home(c).map(Json)).await
}
async fn workspace(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>) -> Result<Json<WorkspaceDetail>> {
    app.db.call(&a, move |c| query::workspace(c, &id).map(Json)).await
}
async fn board(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>) -> Result<Json<Board>> {
    app.db
        .call(&a, move |c| {
            let b = query::board(c, &id)?;
            query::mark_viewed(c, &id)?;
            Ok(Json(b))
        })
        .await
}
#[derive(Deserialize)]
struct Before {
    before: Option<i64>,
}
async fn activity(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>, Query(q): Query<Before>) -> Result<Json<Vec<Activity>>> {
    app.db.call(&a, move |c| query::board_activity(c, &id, q.before).map(Json)).await
}
async fn card_detail(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>) -> Result<Json<CardDetail>> {
    app.db.call(&a, move |c| query::card_detail(c, &id).map(Json)).await
}
#[derive(Deserialize)]
struct Q {
    q: String,
}
async fn search(State(app): State<App>, Auth(a): Auth, Query(q): Query<Q>) -> Result<Json<SearchResult>> {
    app.db.call(&a, move |c| query::search(c, &q.q).map(Json)).await
}
async fn mine(State(app): State<App>, Auth(a): Auth) -> Result<Json<Vec<CardHit>>> {
    app.db.call(&a, |c| query::mine(c).map(Json)).await
}
async fn notifications(State(app): State<App>, Auth(a): Auth) -> Result<Json<Vec<Notification>>> {
    app.db.call(&a, |c| query::notifications(c).map(Json)).await
}
async fn tokens(State(app): State<App>, Auth(a): Auth) -> Result<Json<Vec<ApiToken>>> {
    app.db.call(&a, |c| query::tokens(c).map(Json)).await
}
async fn invite(State(app): State<App>, Path(t): Path<String>) -> Result<Json<InviteInfo>> {
    app.db.call(&Actor::system(), move |c| query::invite_info(c, &t).map(Json)).await
}
async fn admin_users(State(app): State<App>, Auth(a): Auth) -> Result<Json<Vec<AdminUser>>> {
    app.db.call(&a, |c| query::admin_users(c).map(Json)).await
}
async fn chats(State(app): State<App>, Auth(a): Auth) -> Result<Json<Vec<ChatSummary>>> {
    app.db.call(&a, |c| query::chats(c).map(Json)).await
}
async fn chat_items(State(app): State<App>, Auth(a): Auth, Path(id): Path<String>) -> Result<Json<Vec<ChatItem>>> {
    app.db.call(&a, move |c| query::chat_items(c, &id).map(Json)).await
}

/// Luồng sự kiện thời gian thực. Quyền xem bảng được kiểm tra lại cho từng sự kiện.
///
/// Nhịp `beat` gửi ngay khi nối và lặp lại đều đặn: có proxy báo đã nối nhưng giữ lại dữ liệu,
/// nên trình duyệt chỉ coi luồng là sống khi thật sự nhận được nhịp này.
async fn events(State(app): State<App>, Auth(a): Auth) -> SseResponse<impl Stream<Item = Result<Sse, Infallible>>> {
    let mut rx = app.db.events.subscribe();
    let beat = || Sse::default().event("beat").data("1");
    let stream = async_stream::stream! {
        yield Ok(beat());
        loop {
            let event = match rx.recv().await {
                Ok(Out::User(u, e)) if u == a.id => e,
                Ok(Out::User(..)) => continue,
                Ok(Out::Board(id)) => {
                    let b = id.clone();
                    match app.db.call(&a, move |c| Ok(perm::access_of(c, &b, c.uid())?.is_some())).await {
                        Ok(true) => Event::Board { id },
                        _ => continue,
                    }
                }
                // Nghẽn quá lâu nên mất sự kiện: bảo trình duyệt tải lại toàn bộ.
                Err(RecvError::Lagged(_)) => Event::Board { id: "*".into() },
                Err(RecvError::Closed) => break,
            };
            yield Ok(Sse::default().data(serde_json::to_string(&event).unwrap_or_default()));
        }
    };
    SseResponse::new(stream).keep_alive(KeepAlive::new().event(beat()))
}
