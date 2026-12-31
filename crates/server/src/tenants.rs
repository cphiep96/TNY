//! Nhiều tổ chức (tenant) trên một máy chủ. Mỗi tổ chức có cơ sở dữ liệu, thư mục tệp và bộ máy [`App`] riêng,
//! nên phần còn lại của chương trình không cần biết tới tổ chức khác.
//!
//! - Tổ chức gốc dùng thẳng `data/tny.db` và `data/files`; quản trị hệ thống ở đây quản lý nền tảng.
//! - Tổ chức khác nằm trong `data/tenants/<slug>/`; danh sách ở `data/platform.db`.
//! - [`Edge`] đứng trước tất cả: xác định yêu cầu thuộc tổ chức nào rồi chuyển cho `router` của tổ chức đó.

use crate::{
    App, ai, auth, brand,
    card::text,
    db::{Actor, Db, new_id, now},
    error::{Error, Result, bad},
    llm, ops, router, rules, sso,
};
use axum::{
    Json, Router,
    body::{Body, HttpBody},
    extract::{FromRequestParts, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header, request::Parts},
    response::{IntoResponse, Response},
};
use futures::StreamExt;
use rusqlite::{Connection, OpenFlags, params};
use std::{
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    path::{Path as FsPath, PathBuf},
    sync::{Arc, Mutex, RwLock as StdRwLock},
    time::Duration,
};
use tny_shared::*;
use tokio::sync::{RwLock, watch};
use tower::ServiceExt;

pub const COOKIE: &str = "tny_tenant";
const COOKIE_AGE: i64 = 365 * 86_400;

/// Không dùng làm mã: trùng đường dẫn của ứng dụng, tên miền con hay dùng cho việc khác, hoặc tên thiết bị của Windows
/// (không tạo được thư mục).
const RESERVED: &[&str] = &[
    "api", "mcp", "t", "b", "w", "root", "www", "admin", "app", "assets", "static", "login", "register", "invite", "auth", "sso", "platform", "tenant",
    "tenants", "tny", "mail", "smtp", "ftp", "localhost", "con", "prn", "aux", "nul", "com0", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt0", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Tổ chức mà một [`App`] đang phục vụ.
#[derive(Debug, Default)]
pub struct Info {
    /// [`ROOT_TENANT`] với tổ chức gốc.
    pub slug: String,
    name: StdRwLock<String>,
    /// Chỉ cho gọi ra địa chỉ công khai, xem [`crate::net`].
    pub guarded: bool,
    /// Không được dùng tài khoản AI trong biến môi trường của máy chủ.
    pub no_env_ai: bool,
}

impl Info {
    pub fn is_root(&self) -> bool {
        self.slug == ROOT_TENANT
    }
    pub fn name(&self) -> String {
        self.name.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Cookie phiên riêng cho từng tổ chức, để một trình duyệt đăng nhập được nhiều nơi cùng lúc.
    pub fn session_cookie(&self) -> String {
        if self.is_root() { "tny_session".into() } else { format!("tny_session_{}", self.slug) }
    }
}

/// Phần thêm vào trước đường dẫn khi tạo liên kết để chia sẻ: `/t/<slug>` nếu tổ chức được chọn bằng cookie,
/// trống nếu bằng tên miền hoặc là tổ chức gốc.
#[derive(Clone, Debug, Default)]
pub struct LinkPrefix(pub String);

impl<S: Sync> FromRequestParts<S> for LinkPrefix {
    type Rejection = Infallible;
    async fn from_request_parts(p: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(p.extensions.get().cloned().unwrap_or_default())
    }
}

// ── Nền tảng ────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Mỗi tổ chức có thêm địa chỉ `<slug>.<base>`.
    pub base: Option<String>,
    pub secure: bool,
    /// Cho tổ chức khác gọi vào mạng nội bộ (`TNY_ALLOW_PRIVATE_URLS`).
    pub allow_private: bool,
    /// Cho tổ chức khác dùng chung tài khoản AI trong biến môi trường (`TNY_AI_SHARED`).
    pub ai_shared: bool,
}

struct Open {
    app: App,
    router: Router,
    /// Chuyển thành `true` khi tổ chức ngừng hoạt động, để cắt các luồng đang mở.
    closed: watch::Sender<bool>,
}

#[derive(Default)]
struct Live {
    tenants: BTreeMap<String, Tenant>,
    open: HashMap<String, Arc<Open>>,
}

pub struct Platform {
    dir: PathBuf,
    opts: Options,
    registry: Mutex<Connection>,
    live: RwLock<Live>,
    /// Các thao tác quản lý (tạo, sửa, xóa) chạy lần lượt.
    admin: tokio::sync::Mutex<()>,
}

enum Missing {
    Unknown,
    Inactive,
    Broken(anyhow::Error),
}

impl Platform {
    pub fn open(dir: &FsPath, mut opts: Options) -> anyhow::Result<Arc<Self>> {
        opts.base = opts.base.map(|b| b.trim().trim_start_matches("*.").trim_matches('.').to_lowercase()).filter(|b| !b.is_empty());
        std::fs::create_dir_all(dir)?;
        let conn = Connection::open(dir.join("platform.db"))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;")?;
        if conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 0 {
            conn.execute_batch(
                "BEGIN;
                 CREATE TABLE tenants(
                   slug TEXT PRIMARY KEY, name TEXT NOT NULL, domain TEXT NOT NULL DEFAULT '',
                   active INTEGER NOT NULL DEFAULT 1, created_at INTEGER NOT NULL) WITHOUT ROWID;
                 CREATE UNIQUE INDEX tenants_domain ON tenants(domain) WHERE domain<>'';
                 PRAGMA user_version=1;
                 COMMIT;",
            )?;
        }
        let tenants = conn
            .prepare("SELECT slug,name,domain,active,created_at FROM tenants")?
            .query_map([], |r| {
                let slug: String = r.get(0)?;
                Ok((slug.clone(), Tenant { slug, name: r.get(1)?, domain: r.get(2)?, active: r.get(3)?, created_at: r.get(4)? }))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Arc::new(Self {
            dir: dir.to_owned(),
            opts,
            registry: Mutex::new(conn),
            live: RwLock::new(Live { tenants, open: HashMap::new() }),
            admin: Default::default(),
        }))
    }

    fn folder(&self, slug: &str) -> PathBuf {
        self.dir.join("tenants").join(slug)
    }

    fn sql(&self, sql: &str, p: impl rusqlite::Params) -> Result<()> {
        self.registry.lock().unwrap_or_else(|e| e.into_inner()).execute(sql, p)?;
        Ok(())
    }

    /// Bộ máy của một tổ chức; mở cơ sở dữ liệu ở lần dùng đầu tiên.
    async fn get(&self, slug: &str) -> Result<Arc<Open>, Missing> {
        if let Some(o) = self.live.read().await.open.get(slug) {
            return Ok(o.clone());
        }
        // Giữ khóa ghi suốt lúc mở: không mở hai lần, và không mở lại tổ chức vừa bị ngừng.
        let mut live = self.live.write().await;
        if let Some(o) = live.open.get(slug) {
            return Ok(o.clone());
        }
        let t = live.tenants.get(slug).ok_or(Missing::Unknown)?;
        if !t.active {
            return Err(Missing::Inactive);
        }
        let (dir, tenant) = (self.folder(slug), t.clone());
        let opts = self.opts.clone();
        let app = tokio::task::spawn_blocking(move || build(&dir, &tenant, &opts)).await.map_err(|e| Missing::Broken(e.into()))?.map_err(Missing::Broken)?;
        let o = Arc::new(Open { router: router(app.clone()), app, closed: watch::Sender::new(false) });
        live.open.insert(slug.to_owned(), o.clone());
        Ok(o)
    }

    #[cfg(test)]
    pub async fn app(&self, slug: &str) -> Option<App> {
        self.get(slug).await.ok().map(|o| o.app.clone())
    }

    /// Tìm theo tên máy chủ: `Some` là địa chỉ dành riêng cho một tổ chức (có thể không tồn tại).
    async fn by_host(&self, host: &str) -> Option<String> {
        if let Some(t) = self.live.read().await.tenants.values().find(|t| !t.domain.is_empty() && t.domain == host) {
            return Some(t.slug.clone());
        }
        let slug = host.strip_suffix(self.opts.base.as_deref()?)?.strip_suffix('.')?;
        // Tên dành riêng (www, app…) không bao giờ là tổ chức, nên dùng được cho tổ chức gốc.
        (!RESERVED.contains(&slug)).then(|| slug.to_owned())
    }

    /// Quét hạn chót ở mọi tổ chức đang hoạt động. Một tổ chức lỗi không ảnh hưởng tới nơi khác.
    pub async fn scan_due(&self) {
        let slugs: Vec<String> = self.live.read().await.tenants.values().filter(|t| t.active).map(|t| t.slug.clone()).collect();
        for slug in slugs {
            match self.get(&slug).await {
                Ok(o) => {
                    if let Err(e) = o.app.db.call(&Actor::system(), rules::scan_due).await {
                        tracing::error!("quét hạn chót của {slug} lỗi: {e:?}");
                    }
                }
                Err(Missing::Broken(e)) => tracing::error!("không mở được tổ chức {slug}: {e:#}"),
                Err(_) => {}
            }
        }
    }

    fn url(&self, t: &Tenant) -> String {
        let scheme = if self.opts.secure { "https" } else { "http" };
        match &self.opts.base {
            _ if !t.domain.is_empty() => format!("{scheme}://{}", t.domain),
            Some(b) => format!("{scheme}://{}.{b}", t.slug),
            None => format!("/t/{}", t.slug),
        }
    }

    /// Chuẩn hóa tên miền riêng. `here` là địa chỉ quản trị viên đang mở, tức là của tổ chức gốc.
    async fn clean_domain(&self, raw: &str, slug: &str, here: &str) -> Result<String> {
        let raw = raw.trim().trim_end_matches(['/', '.']);
        let raw = raw.strip_prefix("https://").or(raw.strip_prefix("http://")).unwrap_or(raw);
        if raw.is_empty() {
            return Ok(String::new());
        }
        // Phân tích như một URL để tên miền có dấu về đúng dạng trình duyệt gửi (punycode).
        let domain = reqwest::Url::parse(&format!("http://{raw}/"))
            .ok()
            .filter(|u| u.path() == "/" && u.port().is_none() && u.username().is_empty() && u.password().is_none() && u.query().is_none())
            .and_then(|u| u.domain().map(str::to_owned))
            .filter(|d| d.len() <= 253 && d.contains('.') && d.split('.').all(is_label));
        let Some(domain) = domain else { return bad("Tên miền không hợp lệ. Hãy ghi dạng viec.congty.vn, không kèm cổng hay đường dẫn.") };
        if self.opts.base.as_ref().is_some_and(|b| domain == *b || domain.ends_with(&format!(".{b}"))) {
            return bad("Tên miền này thuộc nền tảng. Mỗi tổ chức đã có sẵn tên miền con theo mã của mình.");
        }
        if domain == here {
            return bad("Tên miền này đang là địa chỉ của tổ chức gốc.");
        }
        match self.live.read().await.tenants.values().find(|t| t.domain == domain && t.slug != slug) {
            Some(t) => bad(format!("Tên miền này đã dùng cho tổ chức {}.", t.name)),
            None => Ok(domain),
        }
    }

    async fn find(&self, slug: &str) -> Result<Tenant> {
        self.live.read().await.tenants.get(slug).cloned().ok_or(Error::NotFound("tổ chức"))
    }

    async fn list(&self) -> Result<Vec<TenantStats>> {
        let _lock = self.admin.lock().await;
        let all: Vec<_> = self.live.read().await.tenants.values().map(|t| (t.clone(), self.url(t), self.folder(&t.slug))).collect();
        Ok(tokio::task::spawn_blocking(move || {
            all.into_iter()
                .map(|(tenant, url, dir)| {
                    let (users, boards) = counts(&dir).unwrap_or_else(|e| {
                        tracing::error!("không đọc được số liệu của {}: {e}", tenant.slug);
                        (0, 0)
                    });
                    TenantStats { tenant, users, boards, bytes: size(&dir) + size(&dir.join("files")), url }
                })
                .collect()
        })
        .await?)
    }

    async fn create(&self, q: NewTenant, here: &str) -> Result<TenantCreated> {
        let _lock = self.admin.lock().await;
        let slug = q.slug.trim().to_owned();
        if !is_slug(&slug) {
            return bad("Mã tổ chức gồm 2 đến 32 ký tự: chữ thường không dấu, số và gạch ngang (không ở đầu hoặc cuối).");
        }
        if RESERVED.contains(&slug.as_str()) {
            return bad("Mã này dành riêng cho hệ thống. Hãy chọn mã khác.");
        }
        if self.live.read().await.tenants.contains_key(&slug) {
            return bad("Mã này đã có tổ chức khác dùng.");
        }
        let name = text(&q.name, "Tên tổ chức", 60)?;
        let domain = self.clean_domain(&q.domain, &slug, here).await?;
        let admin_name = text(&q.admin_name, "Tên quản trị viên", 80)?;
        let email = q.admin_email.trim().to_lowercase();
        if !auth::valid_email(&email) {
            return bad("Email quản trị viên không hợp lệ.");
        }
        let dir = self.folder(&slug);
        if dir.exists() {
            return bad(format!("Thư mục dữ liệu tenants/{slug} vẫn còn trên máy chủ. Hãy chuyển nó đi nơi khác rồi tạo lại."));
        }
        let tenant = Tenant { slug: slug.clone(), name, domain, active: true, created_at: now() };
        let password = new_id();
        let made: Result<()> = {
            let (dir, name, email, password) = (dir.clone(), tenant.name.clone(), email.clone(), password.clone());
            tokio::task::spawn_blocking(move || {
                Db::open(&dir)?.with(&Actor::system(), |c| {
                    let admin = auth::insert_user(c, &email, &admin_name, true)?;
                    auth::set_password(c, &admin, &password)?;
                    auth::add_workspace(c, &admin, &name)?;
                    brand::set_name(c, &name)
                })
            })
            .await?
        };
        let made = made.and_then(|()| {
            self.sql(
                "INSERT INTO tenants(slug,name,domain,active,created_at) VALUES(?,?,?,1,?)",
                params![tenant.slug, tenant.name, tenant.domain, tenant.created_at],
            )
        });
        if let Err(e) = made {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(e);
        }
        self.live.write().await.tenants.insert(slug, tenant.clone());
        Ok(TenantCreated { url: self.url(&tenant), tenant, admin_email: email, password })
    }

    async fn update(&self, slug: &str, p: TenantPatch, here: &str) -> Result<Tenant> {
        let _lock = self.admin.lock().await;
        let old = self.find(slug).await?;
        let name = text(&p.name, "Tên tổ chức", 60)?;
        let domain = self.clean_domain(&p.domain, slug, here).await?;
        let new = Tenant { name, domain, active: p.active, ..old };
        self.sql("UPDATE tenants SET name=?,domain=?,active=? WHERE slug=?", params![new.name, new.domain, new.active, slug])?;
        let mut live = self.live.write().await;
        live.tenants.insert(slug.to_owned(), new.clone());
        let stopped = if new.active {
            if let Some(o) = live.open.get(slug) {
                *o.app.tenant.name.write().unwrap_or_else(|e| e.into_inner()) = new.name.clone();
            }
            None
        } else {
            live.open.remove(slug)
        };
        drop(live);
        if let Some(o) = stopped {
            o.closed.send_replace(true);
            // Đóng hẳn cơ sở dữ liệu: việc đang chạy dở (ví dụ trợ lý AI) không ghi thêm được gì.
            let db = o.app.db.clone();
            tokio::task::spawn_blocking(move || db.close()).await?;
        }
        Ok(new)
    }

    async fn remove(&self, slug: &str) -> Result<()> {
        let _lock = self.admin.lock().await;
        if self.find(slug).await?.active {
            return bad("Hãy ngừng hoạt động tổ chức này trước khi xóa.");
        }
        let dir = self.folder(slug);
        // Mã lấy từ danh sách đã kiểm tra lúc tạo; kiểm tra lại vì đây là lệnh xóa cả thư mục.
        if !is_slug(slug) || dir.parent() != Some(self.dir.join("tenants").as_path()) {
            return Err(anyhow::anyhow!("mã tổ chức hỏng: {slug:?}").into());
        }
        // Trên Windows, tệp còn mở (đang gửi dở, trình quét virus) thì chưa xóa được ngay.
        for i in 0.. {
            match tokio::fs::remove_dir_all(&dir).await {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Ok(()) => break,
                Err(e) if i >= 10 => {
                    tracing::error!("không xóa được {}: {e}", dir.display());
                    return bad("Chưa xóa hết được dữ liệu vì có tệp đang mở. Hãy thử lại sau ít phút.");
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
        self.sql("DELETE FROM tenants WHERE slug=?", [slug])?;
        self.live.write().await.tenants.remove(slug);
        Ok(())
    }

    async fn reset_admin(&self, slug: &str) -> Result<TenantCreated> {
        let _lock = self.admin.lock().await;
        let tenant = self.find(slug).await?;
        let password = new_id();
        let new = password.clone();
        let reset = move |c: &crate::db::Ctx| {
            let (id, email) = c
                .one("SELECT id,email FROM users WHERE site_admin=1 AND active=1 ORDER BY created_at,rowid LIMIT 1", [], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .ok_or_else(|| Error::Bad("Tổ chức này không còn quản trị viên nào đang hoạt động.".into()))?;
            auth::set_password(c, &id, &new)?;
            Ok(email)
        };
        let admin_email = if tenant.active {
            let o = self.get(slug).await.map_err(|_| anyhow::anyhow!("không mở được tổ chức {slug}"))?;
            o.app.db.call(&Actor::system(), reset).await?
        } else {
            let dir = self.folder(slug);
            tokio::task::spawn_blocking(move || Db::open(&dir)?.with(&Actor::system(), reset)).await??
        };
        Ok(TenantCreated { url: self.url(&tenant), tenant, admin_email, password })
    }
}

fn build(dir: &FsPath, t: &Tenant, opts: &Options) -> anyhow::Result<App> {
    // Danh sách còn mà dữ liệu mất: báo lỗi, đừng lặng lẽ dựng một tổ chức trống cho người lạ đăng ký làm quản trị.
    anyhow::ensure!(dir.join("tny.db").is_file(), "thiếu {}", dir.join("tny.db").display());
    let info = Info { slug: t.slug.clone(), name: StdRwLock::new(t.name.clone()), guarded: !opts.allow_private, no_env_ai: !opts.ai_shared };
    App::new(Db::open(dir)?.for_tenant(&t.slug), info, None, opts.secure)
}

fn is_label(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && !s.starts_with('-') && !s.ends_with('-') && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_slug(s: &str) -> bool {
    (2..=32).contains(&s.len()) && is_label(s)
}

fn counts(dir: &FsPath) -> rusqlite::Result<(i64, i64)> {
    let c = Connection::open_with_flags(dir.join("tny.db"), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    c.busy_timeout(Duration::from_secs(2))?;
    c.query_row("SELECT (SELECT count(*) FROM users),(SELECT count(*) FROM boards)", [], |r| Ok((r.get(0)?, r.get(1)?)))
}

/// Tổng dung lượng các tệp nằm ngay trong thư mục.
fn size(dir: &FsPath) -> i64 {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len() as i64).sum()
}

// ── Chọn tổ chức cho từng yêu cầu ───────────────────────────────────

#[derive(Clone)]
struct Edge {
    platform: Arc<Platform>,
    root: Router,
}

/// Dịch vụ ngoài cùng, phục vụ tổ chức gốc và mọi tổ chức khác.
pub fn edge(platform: Arc<Platform>, root: App) -> Router {
    Router::new().fallback(dispatch).with_state(Edge { platform, root: router(root) })
}

/// Tổ chức ghi trong token API: `tny_<slug>_<hex>`, hoặc `tny_<hex>` với tổ chức gốc.
fn token_tenant(h: &HeaderMap) -> Option<&str> {
    let rest = auth::bearer(h)?.strip_prefix("tny_")?;
    Some(rest.rsplit_once('_').map_or(ROOT_TENANT, |x| x.0))
}

/// Tên máy chủ người dùng đang mở, bỏ cổng.
fn hostname(h: &HeaderMap) -> String {
    let host = auth::host(h);
    let host = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// Tách `/t/<slug>/<phần còn lại>`. Phần còn lại luôn bắt đầu bằng đúng một dấu `/` và kèm cả tham số,
/// nên dùng làm địa chỉ chuyển hướng thì không bao giờ ra khỏi trang này (`//evil.com` là một trang khác).
fn split_path(uri: &Uri) -> Option<(String, String)> {
    let rest = uri.path().strip_prefix("/t")?;
    let rest = if rest.is_empty() { rest } else { rest.strip_prefix('/')? };
    let (slug, rest) = rest.split_once('/').unwrap_or((rest, ""));
    let query = uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    Some((slug.to_ascii_lowercase(), format!("/{}{query}", rest.trim_start_matches(['/', '\\']))))
}

async fn dispatch(State(e): State<Edge>, mut req: Request) -> Response {
    let (h, p) = (req.headers(), &e.platform);
    let is_api = req.uri().path().starts_with("/api/") || req.uri().path() == "/mcp" || h.contains_key(header::AUTHORIZATION);
    let host = p.by_host(&hostname(h)).await;
    let path = split_path(req.uri());

    let (slug, prefix, by_cookie) = if let Some(slug) = token_tenant(h).map(str::to_owned) {
        // Cho phép ghi cả tiền tố vào địa chỉ, ví dụ cấu hình MCP trỏ tới https://…/t/acme/mcp.
        if let Some((s, rest)) = path
            && (s == slug || slug == ROOT_TENANT && s == "root")
            && let Ok(uri) = rest.parse()
        {
            *req.uri_mut() = uri;
        }
        let prefix = if slug == ROOT_TENANT || host.as_ref() == Some(&slug) { String::new() } else { format!("/t/{slug}") };
        (slug, prefix, false)
    } else if let Some(slug) = host {
        if let Some((s, rest)) = path
            && s == slug
        {
            // Liên kết chia sẻ dạng /t/<slug> mở ngay trên tên miền của chính tổ chức đó.
            return go(req.method(), &rest, None);
        }
        (slug, String::new(), false)
    } else if let Some((slug, rest)) = path {
        if slug.is_empty() || slug == "root" {
            return go(req.method(), &rest, Some(e.cookie("", 0)));
        }
        let live = p.live.read().await;
        return match live.tenants.get(&slug) {
            Some(t) if t.active => go(req.method(), &rest, Some(e.cookie(&slug, COOKIE_AGE))),
            t => missing(&if t.is_some() { Missing::Inactive } else { Missing::Unknown }, false, None),
        };
    } else if let Some(slug) = auth::cookie(h, COOKIE).filter(|s| !s.is_empty()) {
        (slug.to_owned(), format!("/t/{slug}"), true)
    } else {
        // Có tổ chức khác dùng chung địa chỉ này thì liên kết của tổ chức gốc cũng phải nói rõ nó thuộc về đâu.
        let shared = p.live.read().await.tenants.values().any(|t| t.active);
        (ROOT_TENANT.to_owned(), if shared { "/t/root".into() } else { String::new() }, false)
    };

    // Cookie dùng chung cho mọi thẻ trình duyệt: thẻ mở từ trước có thể đang gửi nhầm sang tổ chức vừa chọn ở thẻ khác.
    if req.headers().get("x-tny-tenant").is_some_and(|v| v.as_bytes() != slug.as_bytes()) {
        let error = "Bạn đã chuyển sang tổ chức khác ở một thẻ trình duyệt khác. Hãy tải lại trang.".into();
        return (StatusCode::CONFLICT, Json(ApiError { error })).into_response();
    }
    req.extensions_mut().insert(LinkPrefix(prefix));
    if slug == ROOT_TENANT {
        return e.root.oneshot(req).await.into_response();
    }
    match p.get(&slug).await {
        Ok(o) => {
            let closed = o.closed.subscribe();
            until_closed(o.router.clone().oneshot(req).await.into_response(), closed)
        }
        // Yêu cầu API giữ nguyên cookie, để trang đang mở không lặng lẽ chuyển sang dữ liệu của tổ chức gốc.
        Err(m) => missing(&m, is_api, (by_cookie && !is_api).then(|| e.cookie("", 0))),
    }
}

impl Edge {
    fn cookie(&self, slug: &str, age: i64) -> String {
        auth::set_cookie(COOKIE, slug, "/", age, self.platform.opts.secure)
    }
}

fn go(method: &Method, to: &str, cookie: Option<String>) -> Response {
    if !matches!(*method, Method::GET | Method::HEAD) {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let mut r = (StatusCode::SEE_OTHER, [(header::LOCATION, to), (header::CACHE_CONTROL, "no-store")]).into_response();
    add_cookie(&mut r, cookie);
    r
}

fn add_cookie(r: &mut Response, cookie: Option<String>) {
    if let Some(v) = cookie.and_then(|c| HeaderValue::from_str(&c).ok()) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
}

fn missing(m: &Missing, is_api: bool, cookie: Option<String>) -> Response {
    let (status, error) = match m {
        Missing::Unknown => (StatusCode::NOT_FOUND, "Không có tổ chức nào ở địa chỉ này. Hãy kiểm tra lại đường dẫn."),
        Missing::Inactive => (StatusCode::FORBIDDEN, "Tổ chức này đã ngừng hoạt động. Hãy liên hệ người quản lý nền tảng."),
        Missing::Broken(e) => {
            tracing::error!("không mở được tổ chức: {e:#}");
            (StatusCode::SERVICE_UNAVAILABLE, "Chưa mở được dữ liệu của tổ chức này. Hãy thử lại sau ít phút.")
        }
    };
    let mut r = if is_api {
        (status, Json(ApiError { error: error.into() })).into_response()
    } else {
        let page = format!(
            "<!doctype html><html lang=\"vi\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>TNY</title>\
             <body style=\"font:16px/1.5 system-ui,sans-serif;max-width:32rem;margin:20vh auto;padding:0 1rem\"><p>{error}</p>"
        );
        (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], page).into_response()
    };
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    add_cookie(&mut r, cookie);
    r
}

/// Cắt phản hồi dạng luồng (sự kiện, trò chuyện AI) ngay khi tổ chức ngừng hoạt động.
fn until_closed(r: Response, mut closed: watch::Receiver<bool>) -> Response {
    if r.body().size_hint().exact().is_some() {
        return r;
    }
    r.map(|b| {
        Body::from_stream(b.into_data_stream().take_until(Box::pin(async move {
            // Lỗi nghĩa là phía gửi đã bị hủy, cũng coi như đã đóng.
            let _ = closed.wait_for(|c| *c).await;
        })))
    })
}

// ── API quản lý ─────────────────────────────────────────────────────

/// Quản trị nền tảng: quản trị hệ thống của tổ chức gốc, đăng nhập bằng trình duyệt.
/// Ở tổ chức khác, các địa chỉ này coi như không tồn tại.
pub struct Admin(Arc<Platform>);

impl FromRequestParts<App> for Admin {
    type Rejection = Error;
    async fn from_request_parts(p: &mut Parts, app: &App) -> Result<Self> {
        let platform = app.platform.clone().ok_or(Error::NotFound("địa chỉ API"))?;
        let actor = auth::authenticate(app, &p.headers).await?;
        app.db.call(&actor, ops::need_site_admin).await?;
        Ok(Self(platform))
    }
}

pub async fn list(Admin(p): Admin) -> Result<Json<Vec<TenantStats>>> {
    p.list().await.map(Json)
}

pub async fn create(Admin(p): Admin, h: HeaderMap, Json(q): Json<NewTenant>) -> Result<Json<TenantCreated>> {
    p.create(q, &hostname(&h)).await.map(Json)
}

pub async fn update(Admin(p): Admin, Path(slug): Path<String>, h: HeaderMap, Json(q): Json<TenantPatch>) -> Result<Json<Tenant>> {
    p.update(&slug, q, &hostname(&h)).await.map(Json)
}

pub async fn remove(Admin(p): Admin, Path(slug): Path<String>) -> Result<Json<serde_json::Value>> {
    p.remove(&slug).await?;
    Ok(Json(serde_json::json!({})))
}

pub async fn reset_admin(Admin(p): Admin, Path(slug): Path<String>) -> Result<Json<TenantCreated>> {
    p.reset_admin(&slug).await.map(Json)
}

impl App {
    pub fn new(db: Db, tenant: Info, platform: Option<Arc<Platform>>, secure: bool) -> anyhow::Result<Self> {
        let llm = db.with(&Actor::system(), |c| Ok(llm::Llm::load(c, &tenant))).unwrap_or_default();
        Ok(Self {
            db,
            ai: Arc::new(ai::Ai::new(llm)),
            limiter: Arc::default(),
            sso: Arc::new(sso::Sso::new(tenant.guarded)),
            secure,
            tenant: Arc::new(tenant),
            platform,
        })
    }
}
