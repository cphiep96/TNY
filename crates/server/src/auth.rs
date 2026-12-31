//! Đăng nhập, phiên làm việc, token API.

use crate::{
    App,
    card::text,
    db::{Actor, Ctx, new_id, new_secret, now, sha},
    error::{Error, Result, bad},
    ops, query, sso,
};
use argon2::{Argon2, PasswordHasher, PasswordVerifier};
use axum::{
    Json,
    extract::{ConnectInfo, FromRequestParts, Request, State},
    http::{HeaderMap, Method, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use rusqlite::params;
use std::{collections::HashMap, net::SocketAddr, sync::Mutex};
use tny_shared::*;

const SESSION_MS: i64 = 30 * 86_400_000;

pub fn hash(password: &str) -> Result<String> {
    Ok(Argon2::default().hash_password(password.as_bytes()).map_err(|e| anyhow::anyhow!("băm mật khẩu: {e}"))?.to_string())
}

pub fn verify(password: &str, hash: &str) -> bool {
    argon2::password_hash::phc::PasswordHash::new(hash)
        .is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

pub fn set_password(c: &Ctx, user: &str, new: &str) -> Result<()> {
    let n = new.chars().count();
    if !(8..=200).contains(&n) {
        return bad("Mật khẩu cần từ 8 đến 200 ký tự.");
    }
    c.run("UPDATE users SET password_hash=? WHERE id=?", params![hash(new)?, user])?;
    // Đổi mật khẩu thì đăng xuất mọi thiết bị.
    c.run("DELETE FROM sessions WHERE user_id=?", [user])?;
    Ok(())
}

pub fn cookie<'a>(h: &'a HeaderMap, name: &str) -> Option<&'a str> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|p| p.trim().strip_prefix(name)?.strip_prefix('='))
}

pub fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::trim)
}

/// Tên máy chủ (kèm cổng) mà trình duyệt đang mở. Người gọi tự đặt được header này, nên nó chỉ dùng để chọn
/// tổ chức và so nguồn, không bao giờ thay cho phiên đăng nhập.
pub fn host(h: &HeaderMap) -> &str {
    h.get("x-forwarded-host").or(h.get(header::HOST)).and_then(|v| v.to_str().ok()).unwrap_or_default()
}

pub async fn authenticate(app: &App, h: &HeaderMap) -> Result<Actor> {
    let (secret, is_token) = match (bearer(h), cookie(h, &app.tenant.session_cookie())) {
        (Some(t), _) => (sha(t), true),
        (None, Some(s)) => (sha(s), false),
        _ => return Err(Error::Unauthorized),
    };
    app.db
        .call(&Actor::system(), move |c| {
            let sql = if is_token {
                "SELECT u.id,u.name,u.site_admin,t.scope='write' FROM api_tokens t JOIN users u ON u.id=t.user_id WHERE t.token_hash=? AND u.active=1 AND ?>0"
            } else {
                "SELECT u.id,u.name,u.site_admin,1 FROM sessions s JOIN users u ON u.id=s.user_id WHERE s.token_hash=? AND u.active=1 AND s.expires_at>?"
            };
            let actor = c
                .one(sql, params![secret, now()], |r| {
                    Ok(Actor {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        site_admin: r.get(2)?,
                        can_write: r.get(3)?,
                        via: if is_token { "api" } else { "web" },
                        is_token,
                    })
                })?
                .ok_or(Error::Unauthorized)?;
            if is_token {
                c.run("UPDATE api_tokens SET last_used_at=?1 WHERE token_hash=?2 AND ifnull(last_used_at,0)<?1-60000", params![now(), secret])?;
            }
            Ok(actor)
        })
        .await
}

/// Tham số handler: người dùng đã đăng nhập.
pub struct Auth(pub Actor);

impl FromRequestParts<App> for Auth {
    type Rejection = Error;
    async fn from_request_parts(p: &mut Parts, app: &App) -> Result<Self> {
        authenticate(app, &p.headers).await.map(Auth)
    }
}

/// Bắt buộc token API cho `/mcp`.
pub async fn mcp_auth(State(app): State<App>, mut req: Request, next: Next) -> Response {
    match authenticate(&app, req.headers()).await {
        Ok(mut a) if a.is_token => {
            a.via = "mcp";
            req.extensions_mut().insert(a);
            next.run(req).await
        }
        _ => ([(header::WWW_AUTHENTICATE, "Bearer")], Error::Unauthorized).into_response(),
    }
}

/// Chống CSRF: yêu cầu ghi từ trình duyệt phải cùng nguồn với máy chủ.
pub async fn same_origin(req: Request, next: Next) -> Response {
    let h = req.headers();
    if !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        && let Some(origin) = h.get(header::ORIGIN).and_then(|v| v.to_str().ok())
        && origin.split_once("://").map(|x| x.1) != Some(host(h))
    {
        return Error::Forbidden("Yêu cầu đến từ trang web khác nên đã bị chặn.".into()).into_response();
    }
    next.run(req).await
}

/// Giới hạn số lần thử mật khẩu theo (IP, email).
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (u32, i64)>>);

impl Limiter {
    const MAX: u32 = 10;
    const WINDOW: i64 = 5 * 60_000;

    fn hit(&self, key: String) -> Result<()> {
        let mut m = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let t = now();
        m.retain(|_, (_, start)| t - *start < Self::WINDOW);
        let e = m.entry(key).or_insert((0, t));
        e.0 += 1;
        if e.0 > Self::MAX {
            return Err(Error::TooMany("Bạn đã thử quá nhiều lần. Hãy đợi 5 phút rồi thử lại.".into()));
        }
        Ok(())
    }
    fn clear(&self, key: &str) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    }
}

pub fn start_session(c: &Ctx, user: &str) -> Result<String> {
    c.run("DELETE FROM sessions WHERE expires_at<?", [now()])?;
    let s = new_secret();
    c.run("INSERT INTO sessions VALUES(?,?,?)", params![sha(&s), user, now() + SESSION_MS])?;
    Ok(s)
}

pub fn set_cookie(name: &str, value: &str, path: &str, max_age: i64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{name}={value}; Path={path}; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")
}

pub fn session_cookie(app: &App, value: &str, secure: bool) -> String {
    set_cookie(&app.tenant.session_cookie(), value, "/", SESSION_MS / 1000, secure)
}

fn with_cookie(cookie: String) -> Response {
    ([(header::SET_COOKIE, cookie)], Json(serde_json::json!({}))).into_response()
}

pub async fn info(State(app): State<App>) -> Result<Json<AuthInfo>> {
    app.db
        .call(&Actor::system(), |c| {
            let sso = sso::config(c)?;
            Ok(Json(AuthInfo {
                first_run: c.count("SELECT count(*) FROM users", [])? == 0,
                open_registration: query::setting(c, "open_registration")?.as_deref() == Some("1"),
                sso_only: sso.enabled && sso.sso_only,
                sso: sso.enabled.then_some(sso.label),
            }))
        })
        .await
}

pub async fn login(State(app): State<App>, ConnectInfo(ip): ConnectInfo<SocketAddr>, Json(q): Json<LoginRequest>) -> Result<Response> {
    let key = format!("{}|{}", ip.ip(), q.email.trim().to_lowercase());
    app.limiter.hit(key.clone())?;
    let row = {
        let email = q.email.trim().to_owned();
        app.db
            .call(&Actor::system(), move |c| {
                c.one("SELECT id,password_hash,active,site_admin FROM users WHERE email=?", [email], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, bool>(3)?))
                })
            })
            .await?
    };
    // Argon2 tốn CPU: chạy ngoài luồng async và ngoài khóa cơ sở dữ liệu.
    // Email không tồn tại hoặc chỉ dùng SSO vẫn băm một lần để thời gian phản hồi không để lộ điều đó.
    let ok = tokio::task::spawn_blocking(move || match row {
        Some((id, hash, active, admin)) if !hash.is_empty() => verify(&q.password, &hash).then_some((id, active, admin)),
        _ => {
            let _ = hash(&q.password);
            None
        }
    })
    .await?;
    match ok {
        Some((id, true, admin)) => {
            app.limiter.clear(&key);
            let s = app
                .db
                .call(&Actor::system(), move |c| {
                    // Quản trị hệ thống luôn vào được bằng mật khẩu, để còn sửa cấu hình khi SSO gặp sự cố.
                    if !admin && sso::required(c)? {
                        return Err(Error::Forbidden("Hệ thống chỉ cho đăng nhập bằng SSO. Hãy dùng nút đăng nhập của công ty.".into()));
                    }
                    start_session(c, &id)
                })
                .await?;
            Ok(with_cookie(session_cookie(&app, &s, app.secure)))
        }
        Some((_, false, _)) => Err(Error::Forbidden("Tài khoản đã bị khóa. Hãy liên hệ quản trị viên.".into())),
        None => bad("Email hoặc mật khẩu không đúng."),
    }
}

pub async fn register(State(app): State<App>, ConnectInfo(ip): ConnectInfo<SocketAddr>, Json(q): Json<RegisterRequest>) -> Result<Response> {
    app.limiter.hit(format!("{}|register", ip.ip()))?;
    let s = app
        .db
        .call(&Actor::system(), move |c| {
            let id = create_user(c, &q)?;
            start_session(c, &id)
        })
        .await?;
    Ok(with_cookie(session_cookie(&app, &s, app.secure)))
}

pub fn create_user(c: &Ctx, q: &RegisterRequest) -> Result<String> {
    let first = c.count("SELECT count(*) FROM users", [])? == 0;
    if !first && sso::required(c)? {
        return Err(Error::Forbidden("Hệ thống chỉ cho đăng nhập bằng SSO, không đăng ký bằng mật khẩu.".into()));
    }
    let open = query::setting(c, "open_registration")?.as_deref() == Some("1");
    if !first && !open && q.invite.is_none() {
        return Err(Error::Forbidden("Hệ thống chỉ nhận thành viên qua liên kết mời.".into()));
    }
    let email = q.email.trim().to_lowercase();
    if !valid_email(&email) {
        return bad("Email không hợp lệ.");
    }
    if c.count("SELECT count(*) FROM users WHERE email=?", [&email])? > 0 {
        return bad("Email này đã có tài khoản. Hãy đăng nhập.");
    }
    let id = insert_user(c, &email, &q.name, first)?;
    set_password(c, &id, &q.password)?;
    match &q.invite {
        Some(t) => {
            ops::accept_invite(c, &id, t)?;
        }
        None => own_workspace(c, &id, &q.name)?,
    }
    Ok(id)
}

pub fn valid_email(s: &str) -> bool {
    s.len() <= 200 && !s.contains(char::is_whitespace) && s.split_once('@').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
}

/// Tạo tài khoản chưa có mật khẩu.
pub fn insert_user(c: &Ctx, email: &str, name: &str, site_admin: bool) -> Result<String> {
    let id = new_id();
    let color = LABEL_COLORS[rand::random::<u8>() as usize % LABEL_COLORS.len()].0;
    c.run(
        "INSERT INTO users(id,email,name,password_hash,color,site_admin,created_at) VALUES(?,?,?,'',?,?,?)",
        params![id, email, text(name, "Tên", 80)?, color, site_admin, now()],
    )?;
    Ok(id)
}

pub fn own_workspace(c: &Ctx, user: &str, name: &str) -> Result<()> {
    add_workspace(c, user, &format!("Không gian của {}", name.trim()))
}

pub fn add_workspace(c: &Ctx, owner: &str, name: &str) -> Result<()> {
    let ws = new_id();
    c.run("INSERT INTO workspaces(id,name,created_at) VALUES(?,?,?)", params![ws, name, now()])?;
    c.run("INSERT INTO workspace_members VALUES(?,?,'owner')", params![ws, owner])?;
    Ok(())
}

pub async fn logout(State(app): State<App>, h: HeaderMap) -> Result<Response> {
    if let Some(s) = cookie(&h, &app.tenant.session_cookie()).map(sha) {
        app.db.call(&Actor::system(), move |c| c.run("DELETE FROM sessions WHERE token_hash=?", [s])).await?;
    }
    Ok(with_cookie(set_cookie(&app.tenant.session_cookie(), "", "/", 0, app.secure)))
}
