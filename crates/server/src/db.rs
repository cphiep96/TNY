use crate::error::{Error, Result};
use chrono::{DateTime, FixedOffset, NaiveDateTime, Utc};
use rusqlite::{Connection, OptionalExtension, Params, Row, functions::FunctionFlags};
use std::{
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
};
use tny_shared::Event;
use tokio::sync::broadcast;

/// Sự kiện thời gian thực kèm đối tượng nhận.
#[derive(Clone, Debug)]
pub enum Out {
    /// Mọi người xem được bảng này.
    Board(String),
    User(String, Event),
}

/// Người đang thao tác. `via` ghi lại nguồn: web, ai, mcp.
#[derive(Clone, Debug)]
pub struct Actor {
    pub id: String,
    pub name: String,
    pub site_admin: bool,
    pub via: &'static str,
    /// Token API: không được quản lý tài khoản hay quản trị hệ thống.
    pub is_token: bool,
    pub can_write: bool,
}

/// Ngữ cảnh của một giao dịch: kết nối, người thao tác và các việc làm sau khi commit.
pub struct Ctx<'a> {
    pub db: &'a Connection,
    /// Mã tổ chức, trống với tổ chức gốc.
    pub tenant: &'a str,
    pub actor: &'a Actor,
    pub via: Cell<&'static str>,
    pub events: RefCell<Vec<Out>>,
    pub remove_files: RefCell<Vec<String>>,
    pub in_rule: Cell<bool>,
}

impl Ctx<'_> {
    pub fn uid(&self) -> &str {
        &self.actor.id
    }
    pub fn emit(&self, e: Out) {
        self.events.borrow_mut().push(e);
    }
    pub fn run(&self, sql: &str, p: impl Params) -> Result<usize> {
        Ok(self.db.prepare_cached(sql)?.execute(p)?)
    }
    pub fn one<T>(&self, sql: &str, p: impl Params, f: impl FnOnce(&Row) -> rusqlite::Result<T>) -> Result<Option<T>> {
        Ok(self.db.prepare_cached(sql)?.query_row(p, f).optional()?)
    }
    pub fn all<T>(&self, sql: &str, p: impl Params, f: impl FnMut(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
        Ok(self.db.prepare_cached(sql)?.query_map(p, f)?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn count(&self, sql: &str, p: impl Params) -> Result<i64> {
        Ok(self.db.prepare_cached(sql)?.query_row(p, |r| r.get(0))?)
    }
}

/// Nâng cấp từ phiên bản 1 (`schema.sql`): danh tính SSO đã liên kết với tài khoản.
const V2: &str = "
CREATE TABLE user_identities(
  issuer TEXT NOT NULL, subject TEXT NOT NULL, user_id TEXT NOT NULL REFERENCES users ON DELETE CASCADE,
  created_at INTEGER NOT NULL, PRIMARY KEY(issuer, subject)) WITHOUT ROWID;
CREATE INDEX user_identities_user ON user_identities(user_id);";

#[derive(Clone)]
pub struct Db {
    /// `None` sau khi [`Db::close`].
    conn: Arc<Mutex<Option<Connection>>>,
    tenant: Arc<str>,
    pub events: broadcast::Sender<Out>,
    pub files: PathBuf,
}

impl Db {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        let files = dir.join("files");
        std::fs::create_dir_all(&files)?;
        Self::init(Connection::open(dir.join("tny.db"))?, files)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        let dir = std::env::temp_dir().join(format!("tny-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self::init(Connection::open_in_memory().unwrap(), dir).unwrap()
    }

    fn init(conn: Connection, files: PathBuf) -> anyhow::Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA busy_timeout=5000;",
        )?;
        conn.set_prepared_statement_cache_capacity(256);
        conn.create_scalar_function("fold", 1, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC, |c| {
            Ok(tny_shared::fold(&c.get::<String>(0)?))
        })?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 {
            conn.execute_batch(&format!("BEGIN;\n{}\nPRAGMA user_version=1;\nCOMMIT;", include_str!("schema.sql")))?;
        }
        if version < 2 {
            conn.execute_batch(&format!("BEGIN;\n{V2}\nPRAGMA user_version=2;\nCOMMIT;"))?;
        }
        Ok(Self { conn: Arc::new(Mutex::new(Some(conn))), tenant: Arc::default(), events: broadcast::channel(512).0, files })
    }

    pub fn for_tenant(self, slug: &str) -> Self {
        Self { tenant: slug.into(), ..self }
    }

    /// Đóng tệp dữ liệu, chờ giao dịch đang chạy xong. Mọi bản sao của `Db` này không dùng được nữa.
    pub fn close(&self) {
        self.conn.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    /// Chạy `f` trong một giao dịch; lỗi thì hoàn tác, thành công thì phát sự kiện.
    pub fn with<T>(&self, actor: &Actor, f: impl FnOnce(&Ctx) -> Result<T>) -> Result<T> {
        let (out, events, remove) = {
            let mut conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let conn = conn.as_mut().ok_or_else(|| Error::Forbidden("Tổ chức này đã ngừng hoạt động.".into()))?;
            let tx = conn.transaction()?;
            let ctx = Ctx {
                db: &tx,
                tenant: &self.tenant,
                actor,
                via: Cell::new(actor.via),
                events: RefCell::default(),
                remove_files: RefCell::default(),
                in_rule: Cell::new(false),
            };
            let out = f(&ctx)?;
            let (events, remove) = (ctx.events.take(), ctx.remove_files.take());
            tx.commit()?;
            (out, events, remove)
        };
        for id in remove {
            // Tệp có thể đã bị xóa tay; không coi là lỗi.
            let _ = std::fs::remove_file(self.files.join(id));
        }
        let mut sent: Vec<String> = Vec::new();
        for e in events {
            let key = format!("{e:?}");
            if !sent.contains(&key) {
                sent.push(key);
                let _ = self.events.send(e);
            }
        }
        Ok(out)
    }

    /// Như [`Db::with`], nhưng không chặn luồng async.
    pub async fn call<T: Send + 'static>(
        &self,
        actor: &Actor,
        f: impl FnOnce(&Ctx) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (db, actor) = (self.clone(), actor.clone());
        tokio::task::spawn_blocking(move || db.with(&actor, f)).await.map_err(|e| Error::Internal(e.into()))?
    }
}

impl Actor {
    /// Dùng cho tác vụ nền và các bước chưa đăng nhập.
    pub fn system() -> Self {
        Actor { id: String::new(), name: "Hệ thống".into(), site_admin: false, via: "rule", is_token: false, can_write: true }
    }
}

pub fn new_id() -> String {
    const CH: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
    // 32 ký tự (bỏ i, l, o, u) nên lấy 5 bit là phân bố đều.
    rand::random::<[u8; 12]>().iter().map(|b| CH[(b & 31) as usize] as char).collect()
}

/// Chuỗi bí mật 256 bit cho phiên đăng nhập, token API và liên kết mời.
pub fn new_secret() -> String {
    hex::encode(rand::random::<[u8; 32]>())
}

pub fn sha(s: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(s.as_bytes()))
}

pub fn now() -> i64 {
    Utc::now().timestamp_millis()
}

static TZ: OnceLock<FixedOffset> = OnceLock::new();

pub fn set_timezone(hours: i32) {
    let _ = TZ.set(FixedOffset::east_opt(hours * 3600).expect("múi giờ không hợp lệ"));
}

pub fn local_now() -> DateTime<FixedOffset> {
    Utc::now().with_timezone(TZ.get_or_init(|| FixedOffset::east_opt(7 * 3600).unwrap()))
}

pub const DT: &str = "%Y-%m-%dT%H:%M";

/// Chuẩn hóa ngày giờ người dùng/AI nhập về `YYYY-MM-DDTHH:MM`. Chỉ có ngày thì lấy 17:00.
pub fn parse_dt(s: &str) -> Result<String> {
    let s = s.trim();
    let full = if s.len() == 10 { format!("{s}T17:00") } else { s.replace(' ', "T").chars().take(16).collect() };
    NaiveDateTime::parse_from_str(&full, DT)
        .map(|d| d.format(DT).to_string())
        .map_err(|_| Error::Bad(format!("Ngày giờ “{s}” không đúng dạng YYYY-MM-DD hoặc YYYY-MM-DDTHH:MM.")))
}
