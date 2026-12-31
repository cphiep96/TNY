//! Kiểm thử nhiều tổ chức: mọi yêu cầu đi qua dịch vụ ngoài cùng ([`tenants::edge`]) như khi chạy thật.

use crate::{
    App,
    db::{Actor, Db, new_id, now},
    llm::Llm,
    tenants::{Info, Options, Platform, edge},
    tests_sso::{CLIENT, Idp, SECRET, person},
};
use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode, header},
};
use futures::StreamExt;
use http_body_util::BodyExt;
use rusqlite::params;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, atomic::{AtomicU32, Ordering}},
    time::Duration,
};
use tny_shared::*;
use tower::ServiceExt;

const PASSWORD: &str = "mật khẩu dài";
const HOST: &str = "tny.local";

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Reply {
    #[track_caller]
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("không phải JSON ({}): {}", self.status, self.text))
    }
    #[track_caller]
    fn ok(self) -> Value {
        assert_eq!(self.status, 200, "{}", self.text);
        self.json()
    }
    #[track_caller]
    fn location(&self) -> &str {
        assert_eq!(self.status, 303, "{}", self.text);
        self.headers[header::LOCATION].to_str().unwrap()
    }
}

/// Trình duyệt: cookie theo từng tên máy chủ và `Path`; không tự theo chuyển hướng.
#[derive(Clone)]
struct Browser {
    net: Router,
    host: String,
    jar: HashMap<(String, String), (String, String)>,
    extra: Vec<(&'static str, String)>,
}

impl Browser {
    fn with(&self, k: &'static str, v: impl Into<String>) -> Self {
        let mut b = self.clone();
        b.extra.push((k, v.into()));
        b
    }

    fn at(&self, host: &str) -> Self {
        Self { host: host.into(), ..self.clone() }
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.jar.get(&(self.host.clone(), name.into())).map(|c| c.1.as_str())
    }

    async fn open(&mut self, method: &str, path: &str, kind: &str, body: Vec<u8>) -> axum::response::Response {
        let mut r = Request::builder().method(method).uri(path).header(header::HOST, &self.host).header(header::CONTENT_TYPE, kind);
        let sent = self.jar.iter().filter(|((h, _), (p, _))| *h == self.host && path.starts_with(p.as_str()));
        let sent: Vec<_> = sent.map(|((_, k), (_, v))| format!("{k}={v}")).collect();
        if !sent.is_empty() {
            r = r.header(header::COOKIE, sent.join("; "));
        }
        for (k, v) in &self.extra {
            r = r.header(*k, v);
        }
        let mut req = r.body(Body::from(body)).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 1))));
        let res = self.net.clone().oneshot(req).await.unwrap();
        for c in res.headers().get_all(header::SET_COOKIE) {
            let c = c.to_str().unwrap();
            assert!(c.contains("; HttpOnly; SameSite=Lax"), "{c}");
            let (name, value) = c.split(';').next().unwrap().split_once('=').unwrap();
            let path = c.split("; Path=").nth(1).unwrap().split(';').next().unwrap();
            let key = (self.host.clone(), name.to_owned());
            if c.contains("Max-Age=0") {
                self.jar.remove(&key);
            } else {
                self.jar.insert(key, (path.into(), value.into()));
            }
        }
        res
    }

    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let body = body.map(|b| b.to_string().into_bytes()).unwrap_or_default();
        let (head, body) = self.open(method, path, "application/json", body).await.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        Reply { status: head.status, headers: head.headers, text: String::from_utf8_lossy(&body).into_owned() }
    }

    async fn get(&mut self, path: &str) -> Reply {
        self.send("GET", path, None).await
    }
    async fn post(&mut self, path: &str, body: Value) -> Reply {
        self.send("POST", path, Some(body)).await
    }
    async fn cmd(&mut self, cmd: Cmd) -> Reply {
        self.post("/api/cmd", serde_json::to_value(cmd).unwrap()).await
    }
    async fn login(&mut self, email: &str, password: &str) -> Reply {
        self.post("/api/auth/login", json!({ "email": email, "password": password })).await
    }
    /// Email của người đang đăng nhập, hoặc mã lỗi.
    async fn who(&mut self) -> String {
        let r = self.get("/api/me").await;
        if r.status == 200 { r.json()["user"]["email"].as_str().unwrap().to_owned() } else { r.status.as_u16().to_string() }
    }
}

struct Net {
    dir: PathBuf,
    platform: Arc<Platform>,
    service: Router,
    /// Quản trị hệ thống của tổ chức gốc.
    boss: Browser,
}

impl Drop for Net {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Thư mục dữ liệu tạm. Trên Windows không xóa được khi cơ sở dữ liệu còn mở lúc kiểm thử kết thúc,
/// nên lần chạy sau dọn giúp những thư mục đã cũ.
fn temp() -> PathBuf {
    let old = |e: &std::fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|d| d > Duration::from_secs(3600)));
    for e in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with("tny-test-") && old(&e) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    std::env::temp_dir().join(format!("tny-test-{}", new_id()))
}

fn start(dir: &std::path::Path, opts: Options) -> (Arc<Platform>, Router) {
    let db = Db::open(dir).unwrap();
    let platform = Platform::open(dir, opts).unwrap();
    let mut root = App::new(db, Info::default(), Some(platform.clone()), false).unwrap();
    // Máy chạy kiểm thử có thể có sẵn tài khoản AI trong biến môi trường.
    root.ai = Arc::new(crate::ai::Ai::fake(None));
    (platform.clone(), edge(platform, root))
}

fn blank(net: &Router) -> Browser {
    Browser { net: net.clone(), host: HOST.into(), jar: HashMap::new(), extra: vec![] }
}

fn plan(slug: &str) -> NewTenant {
    NewTenant { slug: slug.into(), name: format!("Công ty {slug}"), domain: String::new(), admin_name: "Quản trị".into(), admin_email: format!("admin@{slug}.vn") }
}

impl Net {
    async fn new(opts: Options) -> Self {
        let dir = temp();
        let (platform, service) = start(&dir, opts);
        let mut boss = blank(&service);
        boss.post("/api/auth/register", json!({ "name": "An", "email": "an@goc.vn", "password": PASSWORD })).await.ok();
        Net { dir, platform, service, boss }
    }

    async fn plain() -> Self {
        Self::new(Options { base: Some("Viec.VN".into()), ..Default::default() }).await
    }

    fn browser(&self) -> Browser {
        blank(&self.service)
    }

    async fn create(&mut self, q: NewTenant) -> TenantCreated {
        serde_json::from_value(self.boss.post("/api/admin/tenants", serde_json::to_value(q).unwrap()).await.ok()).unwrap()
    }

    /// Tạo tổ chức rồi đăng nhập bằng tài khoản quản trị của nó, qua đường dẫn `/t/<slug>`.
    async fn tenant(&mut self, slug: &str) -> Browser {
        let t = self.create(plan(slug)).await;
        let mut b = self.browser();
        assert_eq!(b.get(&format!("/t/{slug}/login")).await.location(), "/login");
        b.login(&t.admin_email, &t.password).await.ok();
        b
    }

    async fn patch(&mut self, slug: &str, domain: &str, active: bool) -> Reply {
        self.boss.send("PUT", &format!("/api/admin/tenants/{slug}"), Some(json!({ "name": "Tên mới", "domain": domain, "active": active }))).await
    }
}

async fn token(b: &mut Browser) -> String {
    b.cmd(Cmd::CreateToken { name: "Máy".into(), scope: TokenScope::Write }).await.ok()["token"].as_str().unwrap().to_owned()
}

async fn workspace(b: &mut Browser) -> String {
    b.get("/api/home").await.ok()["workspaces"][0]["id"].as_str().unwrap().to_owned()
}

/// Tạo bảng có một thẻ; trả về (bảng, thẻ).
async fn board(b: &mut Browser) -> (String, String) {
    let ws = workspace(b).await;
    let new = Cmd::CreateBoard { workspace_id: ws, name: "Bảng".into(), background: "teal".into(), visibility: Visibility::Public, lists: vec!["Việc".into()] };
    let id = result_id(&b.cmd(new).await.ok()).unwrap();
    let list = b.get(&format!("/api/boards/{id}")).await.ok()["lists"][0]["id"].as_str().unwrap().to_owned();
    let card = result_id(&b.cmd(Cmd::CreateCard { list_id: list, title: "Thẻ".into(), description: String::new() }).await.ok()).unwrap();
    (id, card)
}

// ── Chọn tổ chức ────────────────────────────────────────────────────

#[tokio::test]
async fn each_rule_finds_the_tenant_and_earlier_rules_win() {
    let mut n = Net::plain().await;
    let mut acme = n.tenant("acme").await;
    let beta = n.create(NewTenant { domain: " https://Việc.Beta.vn/ ".into(), ..plan("beta") }).await;
    let beta_host = "xn--vic-5kz.beta.vn";
    assert_eq!(beta.tenant.domain, beta_host);
    assert_eq!(beta.url, format!("http://{beta_host}"));
    let site = async |b: &Browser| {
        let s = b.clone().get("/api/site").await.ok();
        (s["tenant"].as_str().unwrap().to_owned(), s["link_prefix"].as_str().unwrap().to_owned(), s["is_root"].as_bool().unwrap())
    };
    let is = |slug: &str, prefix: &str| (slug.to_owned(), prefix.to_owned(), slug.is_empty());

    let fresh = n.browser();
    // Có tổ chức khác dùng chung địa chỉ, nên liên kết của tổ chức gốc ghi rõ /t/root.
    assert_eq!(site(&fresh).await, is("", "/t/root"));
    assert_eq!(site(&acme).await, is("acme", "/t/acme"));
    // Tên máy chủ: tên miền riêng, tên miền con; không phân biệt hoa thường và cổng.
    for host in [beta_host.to_owned(), format!("{}:8443", beta_host.to_uppercase()), "beta.viec.vn".into(), "beta.viec.vn.:80".into()] {
        assert_eq!(site(&fresh.at(&host)).await, is("beta", ""), "{host}");
    }
    assert_eq!(site(&fresh.at("proxy").with("x-forwarded-host", "acme.viec.vn")).await, is("acme", ""));
    // Tên miền gốc và tên dành riêng là của tổ chức gốc; tên miền con lạ thì báo lỗi.
    assert_eq!(site(&fresh.at("viec.vn")).await, is("", "/t/root"));
    assert_eq!(site(&fresh.at("www.viec.vn")).await, is("", "/t/root"));
    assert_eq!(fresh.at("la.viec.vn").get("/").await.status, 404);
    assert_eq!(fresh.at("a.acme.viec.vn").get("/").await.status, 404);

    // Tên máy chủ thắng cookie.
    let mut mixed = acme.at("beta.viec.vn");
    mixed.jar.insert(("beta.viec.vn".into(), "tny_tenant".into()), ("/".into(), "acme".into()));
    assert_eq!(site(&mixed).await, is("beta", ""));
    // Token thắng tất cả, ở bất kỳ địa chỉ nào, kể cả khi địa chỉ có sẵn tiền tố.
    let t = token(&mut acme).await;
    assert!(t.starts_with("tny_acme_"), "{t}");
    let root_token = token(&mut n.boss).await;
    assert_eq!(root_token.split('_').count(), 2);
    let bearer = |b: &Browser, t: &str| b.with("authorization", format!("Bearer {t}"));
    assert_eq!(site(&bearer(&mixed, &t)).await, is("acme", "/t/acme"));
    assert_eq!(site(&bearer(&fresh.at("acme.viec.vn"), &t)).await, is("acme", ""));
    assert_eq!(site(&bearer(&acme, &root_token)).await, is("", ""));
    for path in ["/api/me", "/t/acme/api/me"] {
        assert_eq!(bearer(&fresh, &t).get(path).await.ok()["user"]["email"], "admin@acme.vn");
    }
    assert_eq!(bearer(&acme, &root_token).who().await, "an@goc.vn");
    let list = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} });
    for path in ["/mcp", "/t/acme/mcp"] {
        let mut b = bearer(&fresh, &t).with("accept", "application/json, text/event-stream").with("mcp-protocol-version", "2025-06-18");
        let r = b.post(path, list.clone()).await;
        assert!(r.status == 200 && r.text.contains("list_boards"), "{path}: {} {}", r.status, r.text);
    }
    // Phần nhận ra token ở danh sách: đủ mã tổ chức và vài ký tự đầu.
    assert_eq!(acme.get("/api/tokens").await.ok()[0]["prefix"], t[..15]);
}

#[tokio::test]
async fn path_links_switch_tenant_and_never_leave_the_site() {
    let mut n = Net::plain().await;
    n.create(plan("acme")).await;
    let mut b = n.browser();
    for (path, to) in [
        ("/t/acme", "/"),
        ("/t/acme/", "/"),
        ("/t/ACME/b/x1?view=list&card=2", "/b/x1?view=list&card=2"),
        ("/t/acme?x=1", "/?x=1"),
        ("/t/acme//evil.com", "/evil.com"),
        ("/t/acme///evil.com/a", "/evil.com/a"),
        ("/t/acme/%2Fevil.com", "/%2Fevil.com"),
        ("/t/acme/%5Cevil.com", "/%5Cevil.com"),
        ("/t/acme/https://evil.com", "/https://evil.com"),
    ] {
        b.jar.clear();
        let r = b.get(path).await;
        assert_eq!(r.location(), to, "{path}");
        assert_eq!(b.cookie("tny_tenant"), Some("acme"), "{path}");
        // Trình duyệt hiểu địa chỉ này là vẫn ở trang cũ.
        let base = reqwest::Url::parse("https://tny.local/t/acme").unwrap();
        assert_eq!(base.join(r.location()).unwrap().host_str(), Some("tny.local"));
    }
    // Dấu \ được trình duyệt coi như /. Thư viện HTTP có thể từ chối luôn địa chỉ đó.
    if let Ok(uri) = r"/t/acme/\evil.com".parse::<axum::http::Uri>() {
        assert_eq!(b.get(&uri.to_string()).await.location(), "/evil.com");
    }
    for (path, to) in [("/t/root", "/"), ("/t/root/b/1", "/b/1"), ("/t/", "/"), ("/t", "/"), ("/t//evil.com", "/evil.com")] {
        b.get("/t/acme").await;
        assert_eq!(b.get(path).await.location(), to, "{path}");
        assert_eq!(b.cookie("tny_tenant"), None, "{path}");
    }
    // Đường dẫn chỉ giống phần đầu thì không liên quan.
    assert_ne!(b.get("/tasks").await.status, 303);
    // Mã lạ, đường dẫn leo thư mục: báo lỗi, không đặt cookie.
    for path in ["/t/khongco", "/t/../x", "/t/%2e%2e/x", "/t/..%2f..%2fdata/x", "/t/con"] {
        let r = b.get(path).await;
        assert!(r.status == 404 && r.text.contains("Không có tổ chức"), "{path}: {} {}", r.status, r.text);
        assert_eq!(b.cookie("tny_tenant"), None);
    }
    assert_eq!(b.post("/t/acme/api/auth/logout", json!({})).await.status, 405);
    // Trên tên miền của chính tổ chức, tiền tố chỉ được bỏ đi; tiền tố của nơi khác không có tác dụng.
    let mut own = b.at("acme.viec.vn");
    assert_eq!(own.get("/t/acme/b/1?card=2").await.location(), "/b/1?card=2");
    assert_eq!(own.cookie("tny_tenant"), None);
    assert_ne!(own.get("/t/root").await.status, 303);

    // HTTPS thì cookie có cờ Secure.
    let mut s = Net::new(Options { secure: true, ..Default::default() }).await;
    assert_eq!(s.create(plan("acme")).await.url, "/t/acme");
    let r = s.browser().get("/t/acme").await;
    let c = r.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(c.starts_with("tny_tenant=acme; Path=/;") && c.ends_with("; Secure"), "{c}");
}

#[tokio::test]
async fn stale_cookie_is_cleared_by_pages_but_not_by_api_calls() {
    let n = Net::plain().await;
    let mut b = n.browser();
    for junk in ["khongco", "../..", "ACME"] {
        b.jar.insert((HOST.into(), "tny_tenant".into()), ("/".into(), junk.into()));
        let r = b.get("/api/home").await;
        assert_eq!((r.status.as_u16(), r.json()["error"].is_string()), (404, true));
        assert_eq!(b.cookie("tny_tenant"), Some(junk));
        let r = b.get("/w/1").await;
        assert!(r.status == 404 && r.headers[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
        assert_eq!(b.cookie("tny_tenant"), None);
    }
    assert_eq!(b.get("/api/site").await.ok()["is_root"], true);
}

// ── Cách ly ─────────────────────────────────────────────────────────

#[tokio::test]
async fn one_browser_holds_a_session_per_tenant() {
    let mut n = Net::plain().await;
    let mut b = n.tenant("acme").await;
    let beta = n.create(plan("beta")).await;
    b.get("/t/beta").await;
    assert_eq!(b.who().await, "401");
    b.login(&beta.admin_email, &beta.password).await.ok();
    b.get("/t/root").await;
    assert_eq!(b.who().await, "401");
    b.login("an@goc.vn", PASSWORD).await.ok();
    for (path, who) in [("/t/acme", "admin@acme.vn"), ("/t/beta", "admin@beta.vn"), ("/t/", "an@goc.vn")] {
        b.get(path).await;
        assert_eq!(b.who().await, who);
    }
    let names: Vec<_> = ["tny_session", "tny_session_acme", "tny_session_beta"].map(|c| b.cookie(c).is_some()).into();
    assert_eq!(names, [true; 3]);

    // Đăng xuất ở một nơi không ảnh hưởng nơi khác.
    b.get("/t/beta").await;
    b.post("/api/auth/logout", json!({})).await.ok();
    assert_eq!(b.who().await, "401");
    b.get("/t/acme").await;
    assert_eq!(b.who().await, "admin@acme.vn");

    // Thẻ trình duyệt cũ còn nghĩ mình ở beta: báo xung đột thay vì ghi nhầm vào acme.
    let mut old = b.with("x-tny-tenant", "beta");
    let r = old.cmd(Cmd::CreateWorkspace { name: "Nhầm".into(), description: String::new() }).await;
    assert_eq!(r.status, 409, "{}", r.text);
    assert_eq!(b.with("x-tny-tenant", "acme").who().await, "admin@acme.vn");
    b.get("/t/").await;
    assert_eq!(b.with("x-tny-tenant", "").who().await, "an@goc.vn");
    assert_eq!(b.with("x-tny-tenant", "acme").get("/api/me").await.status, 409);
}

#[tokio::test]
async fn nothing_from_one_tenant_works_in_another() {
    let mut n = Net::plain().await;
    let mut acme = n.tenant("acme").await;
    let mut root = n.boss.clone();

    // Phiên của nơi này đem dùng ở nơi kia, dưới cả hai tên cookie, cả hai chiều.
    let secret = |b: &Browser, c: &str| b.cookie(c).unwrap().to_owned();
    let (a, r) = (secret(&acme, "tny_session_acme"), secret(&root, "tny_session"));
    for (host, value) in [(HOST, &a), ("viec.vn", &a), ("acme.viec.vn", &r)] {
        let mut b = n.browser().at(host);
        for name in ["tny_session", "tny_session_acme"] {
            b.jar.insert((host.into(), name.into()), ("/".into(), value.clone()));
        }
        assert_eq!(b.who().await, "401", "{host}");
    }
    // Giả Host không cho thêm quyền gì: vẫn cần phiên của chính tổ chức đó.
    assert_eq!(root.with("x-forwarded-host", "acme.viec.vn").who().await, "401");

    // Token: sửa mã tổ chức trong token cũng vô ích.
    let t = token(&mut acme).await;
    let rt = token(&mut root).await;
    let hex = t.rsplit('_').next().unwrap().to_owned();
    for bad in [format!("tny_{hex}"), format!("tny_acme_{}", &rt[4..]), format!("tny_beta_{hex}"), format!("tny__{hex}")] {
        let r = n.browser().with("authorization", format!("Bearer {bad}")).get("/api/me").await;
        assert!(matches!(r.status.as_u16(), 401 | 404), "{bad}: {}", r.status);
    }

    // Bảng công khai, thẻ, tệp và lời mời.
    let (board_id, card) = board(&mut acme).await;
    let form = "--X\r\nContent-Disposition: form-data; name=\"file\"; filename=\"mat.txt\"\r\n\r\nnội dung mật\r\n--X--\r\n";
    let res = acme.open("POST", &format!("/api/cards/{card}/attachments"), "multipart/form-data; boundary=X", form.into()).await;
    let file: Value = serde_json::from_slice(&res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let file = file["id"].as_str().unwrap().to_owned();
    let ws = workspace(&mut acme).await;
    let invite = acme.cmd(Cmd::CreateInvite { workspace_id: ws, role: WsRole::Member, board_id: None, board_role: None }).await.ok();
    let invite = invite["token"].as_str().unwrap().to_owned();
    for path in [format!("/api/boards/{board_id}"), format!("/api/cards/{card}"), format!("/api/files/{file}"), format!("/api/invites/{invite}")] {
        assert_eq!(acme.get(&path).await.status, 200, "{path}");
        assert_eq!(root.get(&path).await.status, 404, "{path}");
    }
    assert!(n.dir.join("tenants/acme/files").join(&file).is_file() && !n.dir.join("files").join(&file).exists());
    assert_eq!(root.cmd(Cmd::AcceptInvite { token: invite.clone() }).await.status, 400);
    assert_eq!(root.get("/api/admin/users").await.ok().as_array().unwrap().len(), 1);
    // Chiều ngược lại.
    let (board_id, _) = board(&mut root).await;
    assert_eq!(acme.get(&format!("/api/boards/{board_id}")).await.status, 404);

    // Cùng một email là hai người khác nhau.
    let q = json!({ "name": "An", "email": "an@goc.vn", "password": "mật khẩu khác", "invite": invite });
    let mut b = n.browser();
    b.get("/t/acme").await;
    b.post("/api/auth/register", q).await.ok();
    assert_eq!(b.get("/api/me").await.ok()["site_admin"], false);
    assert_eq!(b.login("an@goc.vn", PASSWORD).await.status, 400);
    // Dò mật khẩu ở một nơi không khóa đăng nhập ở nơi khác.
    for _ in 0..12 {
        b.login("an@goc.vn", "sai").await;
    }
    assert_eq!(b.login("an@goc.vn", "sai").await.status, 429);
    assert_eq!(n.browser().login("an@goc.vn", PASSWORD).await.status, 200);
}

/// Mở luồng sự kiện và đọc trong nền; trả về các sự kiện nhận được khi luồng kết thúc hoặc hết giờ.
async fn listen(b: &Browser, ms: u64) -> tokio::task::JoinHandle<(String, bool)> {
    let res = b.clone().open("GET", "/api/events", "text/plain", vec![]).await;
    assert_eq!(res.status(), 200);
    let mut body = res.into_body().into_data_stream();
    let h = tokio::spawn(async move {
        let mut got = String::new();
        let ended = tokio::time::timeout(Duration::from_millis(ms), async {
            while let Some(Ok(c)) = body.next().await {
                got += &String::from_utf8_lossy(&c);
            }
        })
        .await
        .is_ok();
        (got, ended)
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    h
}

#[tokio::test]
async fn events_stay_inside_their_tenant() {
    let mut n = Net::plain().await;
    let mut acme = n.tenant("acme").await;
    let (root_ear, acme_ear) = (listen(&n.boss, 700).await, listen(&acme, 700).await);
    let (a, _) = board(&mut acme).await;
    let (r, _) = board(&mut n.boss).await;
    let (root_got, acme_got) = (root_ear.await.unwrap(), acme_ear.await.unwrap());
    assert!(root_got.0.contains(&r) && !root_got.0.contains(&a), "{root_got:?}");
    assert!(acme_got.0.contains(&a) && !acme_got.0.contains(&r), "{acme_got:?}");
    assert!(!root_got.1 && !acme_got.1);
}

// ── Quản lý tổ chức ─────────────────────────────────────────────────

#[tokio::test]
async fn create_first_login_and_reset_password() {
    let mut n = Net::plain().await;
    assert_eq!(n.boss.get("/api/admin/tenants").await.ok(), json!([]));
    let t = n.create(plan("acme")).await;
    assert_eq!((&*t.url, &*t.admin_email, t.tenant.active), ("http://acme.viec.vn", "admin@acme.vn", true));
    let mut b = n.browser().at("acme.viec.vn");
    assert_eq!(b.get("/api/auth/info").await.ok()["first_run"], false);
    b.login(&t.admin_email, &t.password).await.ok();
    assert_eq!(b.get("/api/me").await.ok()["site_admin"], true);
    let home = b.get("/api/home").await.ok();
    assert_eq!((&home["workspaces"][0]["name"], &home["workspaces"][0]["role"]), (&json!("Công ty acme"), &json!("owner")));
    assert_eq!(b.get("/api/site").await.ok()["brand"]["name"], "Công ty acme");

    let (_, _) = board(&mut b).await;
    let all = n.boss.get("/api/admin/tenants").await.ok();
    assert_eq!((&all[0]["tenant"]["slug"], &all[0]["users"], &all[0]["boards"]), (&json!("acme"), &json!(1), &json!(1)));
    assert!(all[0]["bytes"].as_i64().unwrap() > 0 && all.as_array().unwrap().len() == 1);

    let r: TenantCreated = serde_json::from_value(n.boss.post("/api/admin/tenants/acme/reset-admin", json!({})).await.ok()).unwrap();
    assert_eq!(b.who().await, "401", "đổi mật khẩu phải đăng xuất phiên cũ");
    assert_eq!(b.login(&t.admin_email, &t.password).await.status, 400);
    b.login(&r.admin_email, &r.password).await.ok();
    // Đặt lại được cả khi tổ chức đang ngừng.
    n.patch("acme", "", false).await.ok();
    let r: TenantCreated = serde_json::from_value(n.boss.post("/api/admin/tenants/acme/reset-admin", json!({})).await.ok()).unwrap();
    n.patch("acme", "", true).await.ok();
    b.login(&r.admin_email, &r.password).await.ok();
    assert_eq!(n.boss.post("/api/admin/tenants/khongco/reset-admin", json!({})).await.status, 404);
}

#[tokio::test]
async fn deactivation_cuts_everything_and_deletion_removes_only_that_folder() {
    let mut n = Net::plain().await;
    let mut acme = n.tenant("acme").await;
    let mut beta = n.tenant("beta").await;
    let mut bot = n.browser().with("authorization", format!("Bearer {}", token(&mut acme).await));
    assert_eq!(bot.who().await, "admin@acme.vn");
    let ear = listen(&acme, 5000).await;
    let held = n.platform.app("acme").await.unwrap();

    assert_eq!(n.boss.send("DELETE", "/api/admin/tenants/acme", None).await.status, 400);
    let t = n.patch("acme", "", false).await.ok();
    assert_eq!((&t["active"], &t["name"]), (&json!(false), &json!("Tên mới")));
    let (_, ended) = tokio::time::timeout(Duration::from_secs(2), ear).await.expect("luồng sự kiện phải bị cắt ngay").unwrap();
    assert!(ended);
    assert_eq!((acme.who().await, bot.who().await), ("403".into(), "403".into()));
    assert_eq!(n.browser().get("/t/acme").await.status, 403);
    assert_eq!(n.browser().at("acme.viec.vn").get("/").await.status, 403);
    // Việc chạy nền còn giữ `App` cũng không ghi được nữa.
    assert!(held.db.call(&Actor::system(), |c| c.count("SELECT 1", [])).await.is_err());
    assert_eq!(beta.who().await, "admin@beta.vn");
    assert_eq!(n.boss.get("/api/admin/tenants").await.ok()[0]["users"], 1);

    n.patch("acme", "", true).await.ok();
    assert_eq!((acme.who().await, bot.who().await), ("admin@acme.vn".into(), "admin@acme.vn".into()));
    n.patch("acme", "", false).await.ok();

    n.boss.send("DELETE", "/api/admin/tenants/acme", None).await.ok();
    assert!(!n.dir.join("tenants/acme").exists() && n.dir.join("tenants/beta/tny.db").is_file() && n.dir.join("tny.db").is_file());
    assert_eq!((acme.who().await, bot.who().await, beta.who().await), ("404".into(), "404".into(), "admin@beta.vn".into()));
    assert_eq!(n.boss.send("DELETE", "/api/admin/tenants/acme", None).await.status, 404);
    // Tạo lại cùng mã là một tổ chức trống, phiên và token cũ không sống lại.
    n.create(plan("acme")).await;
    assert_eq!((acme.who().await, bot.who().await), ("401".into(), "401".into()));
}

#[tokio::test]
async fn management_is_for_root_admins_in_a_browser() {
    let mut n = Net::plain().await;
    let acme = n.tenant("acme").await;
    let bot = n.browser().with("authorization", format!("Bearer {}", token(&mut n.boss).await));
    let ws = workspace(&mut n.boss).await;
    let invite = n.boss.cmd(Cmd::CreateInvite { workspace_id: ws, role: WsRole::Member, board_id: None, board_role: None }).await.ok();
    let mut member = n.browser();
    member.post("/api/auth/register", json!({ "name": "Bình", "email": "binh@goc.vn", "password": PASSWORD, "invite": invite["token"] })).await.ok();
    let mut stranger = n.browser();
    stranger.get("/t/acme").await;
    for (mut b, status) in [(acme, 404), (stranger, 404), (bot, 403), (member, 403), (n.browser(), 401)] {
        let patch = json!({ "name": "x", "domain": "", "active": false });
        assert_eq!(b.get("/api/admin/tenants").await.status, status);
        assert_eq!(b.post("/api/admin/tenants", serde_json::to_value(plan("moi")).unwrap()).await.status, status);
        assert_eq!(b.send("PUT", "/api/admin/tenants/acme", Some(patch)).await.status, status);
        assert_eq!(b.send("DELETE", "/api/admin/tenants/acme", None).await.status, status);
        assert_eq!(b.post("/api/admin/tenants/acme/reset-admin", json!({})).await.status, status);
    }
    assert!(!n.dir.join("tenants/moi").exists());
}

#[tokio::test]
async fn bad_slugs_and_domains_are_refused() {
    let mut n = Net::plain().await;
    n.create(NewTenant { domain: "viec.acme.vn".into(), ..plan("acme") }).await;
    let before = std::fs::read_dir(n.dir.join("tenants")).unwrap().count();
    let long = "a".repeat(33);
    for slug in [
        "", "a", &long, "Acme", "-acme", "acme-", "a_b", "a.b", "..", "../x", "a/b", r"a\b", "công-ty", "a b", "acme", "api", "mcp", "root", "www", "admin", "assets",
        "con", "nul", "com1",
    ] {
        let r = n.boss.post("/api/admin/tenants", serde_json::to_value(plan(slug)).unwrap()).await;
        assert_eq!(r.status, 400, "{slug:?}: {}", r.text);
    }
    for domain in [
        "viec.acme.vn", "VIEC.acme.vn.", "viec.vn", "x.viec.vn", HOST, "localhost", "127.0.0.1", "10.1", "a.vn:8080", "a.vn/x", "a.vn?x", "u@a.vn", "a..vn", "-a.vn", "a b.vn", "a_b.vn",
    ] {
        let r = n.boss.post("/api/admin/tenants", serde_json::to_value(NewTenant { domain: domain.into(), ..plan("moi") }).unwrap()).await;
        assert_eq!(r.status, 400, "{domain:?}: {}", r.text);
    }
    for q in [NewTenant { admin_email: "khong".into(), ..plan("moi") }, NewTenant { name: " ".into(), ..plan("moi") }, NewTenant { admin_name: "".into(), ..plan("moi") }] {
        assert_eq!(n.boss.post("/api/admin/tenants", serde_json::to_value(q).unwrap()).await.status, 400);
    }
    assert_eq!(std::fs::read_dir(n.dir.join("tenants")).unwrap().count(), before);
    // Leo thư mục qua đường dẫn của API quản lý.
    std::fs::write(n.dir.join("giu-lai.txt"), "x").unwrap();
    for slug in ["..", "%2e%2e", "..%2f..", "..%5c..", "acme%2f..", "%2e"] {
        for path in [format!("/api/admin/tenants/{slug}"), format!("/api/admin/tenants/{slug}/reset-admin")] {
            let r = n.boss.send("DELETE", &path, None).await;
            assert!(matches!(r.status.as_u16(), 404 | 405), "{path}: {}", r.status);
        }
    }
    assert!(n.dir.join("giu-lai.txt").is_file() && n.dir.join("tenants/acme/tny.db").is_file());

    // Giữ nguyên tên miền của mình, đổi sang tên miền khác, rồi bỏ hẳn.
    assert_eq!(n.patch("acme", "viec.acme.vn", true).await.status, 200);
    n.patch("acme", "moi.acme.vn", true).await.ok();
    assert_eq!(n.browser().at("moi.acme.vn").get("/api/site").await.ok()["tenant"], "acme");
    assert_eq!(n.browser().at("viec.acme.vn").get("/api/site").await.ok()["tenant"], "");
    n.create(NewTenant { domain: "viec.acme.vn".into(), ..plan("beta") }).await;
    assert_eq!(n.patch("acme", "viec.acme.vn", true).await.status, 400);
    // Dữ liệu cũ còn sót trên đĩa thì không bị dùng lại hay ghi đè.
    std::fs::create_dir_all(n.dir.join("tenants/cu")).unwrap();
    assert_eq!(n.boss.post("/api/admin/tenants", serde_json::to_value(plan("cu")).unwrap()).await.status, 400);
    assert!(n.dir.join("tenants/cu").is_dir());
}

// ── Gọi ra ngoài ────────────────────────────────────────────────────

/// Máy chủ nội bộ đếm số lần bị gọi tới.
async fn trap() -> (u16, Arc<AtomicU32>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicU32::new(0));
    let h = hits.clone();
    let app = Router::new().fallback(move || {
        h.fetch_add(1, Ordering::SeqCst);
        async { StatusCode::NOT_FOUND }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (port, hits)
}

#[tokio::test]
async fn tenants_cannot_reach_the_private_network() {
    let (port, hits) = trap().await;
    let mut n = Net::plain().await;
    let mut acme = n.tenant("acme").await;
    let llm = |protocol: &str, url: &str| json!({ "protocol": protocol, "base_url": url, "model": "m", "api_key": "k" });
    let literals = ["127.0.0.1", "[::1]", "[::ffff:127.0.0.1]", "2130706433", "0x7f.1"].map(|h| format!("http://{h}:{port}"));
    for url in &literals {
        for protocol in ["anthropic", "openai"] {
            for (method, path) in [("PUT", "/api/admin/llm"), ("POST", "/api/admin/llm/test")] {
                let r = acme.send(method, path, Some(llm(protocol, url))).await;
                assert!(r.status == 400 && r.text.contains("mạng nội bộ"), "{method} {url}: {} {}", r.status, r.text);
            }
        }
        assert_eq!(acme.post("/api/admin/sso/test", json!({ "issuer": url })).await.ok()["ok"], false, "{url}");
    }
    let metadata = json!({ "enabled": true, "issuer": "https://169.254.169.254", "client_id": "x", "public_url": "https://a.vn" });
    let r = acme.send("PUT", "/api/admin/sso", Some(metadata)).await;
    assert!(r.status == 400 && r.text.contains("mạng nội bộ"), "{}", r.text);

    // Tên miền phân giải ra địa chỉ nội bộ: lưu được, nhưng không kết nối được.
    let named = format!("http://localhost:{port}");
    for protocol in ["anthropic", "openai"] {
        assert_eq!(acme.post("/api/admin/llm/test", llm(protocol, &named)).await.ok()["ok"], false);
    }
    let r = acme.post("/api/admin/sso/test", json!({ "issuer": named })).await.ok();
    assert!(r["message"].as_str().unwrap().contains("mạng nội bộ"), "{r}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Cấu hình đã lưu vẫn bị kiểm tra sau khi nạp lại.
    acme.send("PUT", "/api/admin/llm", Some(llm("openai", &named))).await.ok();
    n.patch("acme", "", false).await.ok();
    n.patch("acme", "", true).await.ok();
    let mut same = llm("openai", &named);
    same["api_key"] = Value::Null;
    assert_eq!(acme.post("/api/admin/llm/test", same).await.ok()["ok"], false);
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Tổ chức gốc vẫn dùng được mô hình chạy trong mạng nội bộ.
    for protocol in ["anthropic", "openai"] {
        let before = hits.load(Ordering::SeqCst);
        n.boss.post("/api/admin/llm/test", llm(protocol, &literals[0])).await.ok();
        assert!(hits.load(Ordering::SeqCst) > before, "{protocol}");
    }
    let before = hits.load(Ordering::SeqCst);
    n.boss.post("/api/admin/sso/test", json!({ "issuer": literals[0] })).await.ok();
    assert!(hits.load(Ordering::SeqCst) > before);

    // Người quản lý nền tảng chủ động cho phép.
    let mut open = Net::new(Options { allow_private: true, ..Default::default() }).await;
    let mut acme = open.tenant("acme").await;
    let before = hits.load(Ordering::SeqCst);
    acme.post("/api/admin/llm/test", llm("openai", &literals[0])).await.ok();
    assert!(hits.load(Ordering::SeqCst) > before);
}

#[tokio::test]
async fn platform_ai_account_is_not_handed_to_tenants() {
    let mut n = Net::plain().await;
    let mut acme = n.tenant("acme").await;
    assert_eq!(acme.get("/api/admin/llm").await.ok()["enabled"], false);
    // Giả như người quản lý nền tảng cho dùng chung tài khoản lấy từ biến môi trường.
    let app = n.platform.app("acme").await.unwrap();
    app.ai.set(Some(Llm::fake("http://khoa-chung.vn")));
    let s = acme.get("/api/admin/llm").await.ok();
    assert_eq!((&s["enabled"], &s["saved"], &s["key_hint"], &s["config"]["api_key"]), (&json!(true), &json!(false), &Value::Null, &Value::Null));
    let mut cfg = s["config"].clone();
    cfg["model"] = json!("dat-hon");
    for (method, path) in [("PUT", "/api/admin/llm"), ("POST", "/api/admin/llm/test")] {
        let r = acme.send(method, path, Some(cfg.clone())).await;
        assert!(r.status == 400 && r.text.contains("API key"), "{method}: {}", r.text);
    }
    let kept = app.db.call(&Actor::system(), |c| crate::query::setting(c, "llm")).await.unwrap();
    assert_eq!(kept, None);
}

#[tokio::test]
async fn sso_works_for_a_tenant_reached_by_path() {
    let idp = Idp::start(None).await;
    let mut n = Net::new(Options { allow_private: true, ..Default::default() }).await;
    let mut admin = n.tenant("acme").await;
    let mut cfg = json!({
        "enabled": true, "label": "Acme", "issuer": idp.issuer(), "client_id": CLIENT, "client_secret": SECRET,
        "public_url": format!("http://{HOST}"), "allowed_domains": ["acme.vn"], "auto_create": true,
    });
    admin.send("PUT", "/api/admin/sso", Some(cfg.clone())).await.ok();
    assert_eq!(n.browser().get("/api/auth/info").await.ok()["sso"], Value::Null);

    // Mở bằng địa chỉ khác: bước chuyển sang địa chỉ chính thức phải mang theo tổ chức.
    let mut b = n.browser().at("10.0.0.5:8080");
    b.get("/t/acme/login").await;
    let r = b.get("/api/auth/sso/start?invite=abc").await;
    assert_eq!(r.location(), format!("http://{HOST}/t/acme/api/auth/sso/start?moved=1&invite=abc"));
    let next = r.location().strip_prefix(&format!("http://{HOST}")).unwrap().to_owned();
    b.host = HOST.into();
    let to = b.get(&next).await.location().to_owned();
    assert_eq!(to, "/api/auth/sso/start?moved=1&invite=abc");
    let auth_url = b.get(&to).await.location().to_owned();
    let r = b.get(&idp.approve(&auth_url, person("s1", "binh@acme.vn"))).await;
    assert_eq!(r.location(), "/");
    assert!(b.cookie("tny_session_acme").is_some() && b.cookie("tny_session").is_none());
    assert_eq!(b.who().await, "binh@acme.vn");
    assert_eq!(n.boss.get("/api/admin/users").await.ok().as_array().unwrap().len(), 1);

    // Callback mà cookie trỏ sang tổ chức khác thì không đăng nhập vào đâu cả.
    let mut b = n.browser();
    b.get("/t/acme").await;
    let auth_url = b.get("/api/auth/sso/start").await.location().to_owned();
    b.get("/t/").await;
    assert_eq!(b.get(&idp.approve(&auth_url, person("s1", "binh@acme.vn"))).await.location(), "/login?sso_error=expired");
    assert_eq!(b.who().await, "401");

    // Tổ chức gốc cũng ghi rõ mình là ai, phòng khi trình duyệt còn cookie của nơi khác.
    cfg["label"] = json!("Gốc");
    n.boss.send("PUT", "/api/admin/sso", Some(cfg)).await.ok();
    let r = n.browser().at("10.0.0.5").get("/api/auth/sso/start").await;
    assert_eq!(r.location(), format!("http://{HOST}/t/root/api/auth/sso/start?moved=1&invite="));
}

// ── Vận hành ────────────────────────────────────────────────────────

#[tokio::test]
async fn existing_data_folder_keeps_working_and_tenants_survive_a_restart() {
    let dir = temp();
    let secret = "phien-cu";
    {
        let db = Db::open(&dir).unwrap();
        db.with(&Actor::system(), |c| {
            c.run("INSERT INTO users(id,email,name,password_hash,color,site_admin,created_at) VALUES('u','cu@goc.vn','Cũ','','teal',1,1)", [])?;
            c.run("INSERT INTO api_tokens(id,user_id,name,token_hash,prefix,scope,created_at) VALUES('t','u','x',?,'tny_abc','write',1)", [crate::db::sha("tny_abc")])?;
            c.run("INSERT INTO sessions VALUES(?,'u',?)", params![crate::db::sha(secret), now() + 3_600_000])
        })
        .unwrap();
        std::fs::write(db.files.join("tep"), "x").unwrap();
    }
    assert!(!dir.join("platform.db").exists());
    let (platform, service) = start(&dir, Options::default());
    let mut boss = blank(&service);
    boss.jar.insert((HOST.into(), "tny_session".into()), ("/".into(), secret.into()));
    let mut n = Net { dir: dir.clone(), platform, service, boss };
    assert_eq!(n.boss.who().await, "cu@goc.vn");
    assert_eq!(n.browser().with("authorization", "Bearer tny_abc").who().await, "cu@goc.vn");
    assert!(dir.join("files/tep").is_file() && !dir.join("tenants").exists());

    let mut acme = n.tenant("acme").await;
    n.tenant("beta").await;
    n.patch("beta", "", false).await.ok();
    let (_, again) = start(&dir, Options::default());
    acme.net = again.clone();
    assert_eq!(acme.who().await, "admin@acme.vn");
    assert_eq!(blank(&again).get("/t/beta").await.status, 403);
}

#[tokio::test]
async fn due_dates_are_scanned_in_every_active_tenant() {
    let mut n = Net::plain().await;
    let mut seen = vec![];
    for slug in ["hong", "acme", "beta", "nghi"] {
        let mut b = n.tenant(slug).await;
        let (_, card) = board(&mut b).await;
        let me = b.get("/api/me").await.ok()["user"]["id"].as_str().unwrap().to_owned();
        b.cmd(Cmd::SetCardMember { id: card.clone(), user_id: me, on: true }).await.ok();
        b.cmd(Cmd::UpdateCard { id: card, patch: CardPatch { due: Some(Some("2020-01-01T09:00".into())), ..Default::default() } }).await.ok();
        seen.push(b);
    }
    let count = async |b: &mut Browser| b.get("/api/notifications").await.ok().as_array().unwrap().iter().filter(|x| x["text"].as_str().unwrap().contains("quá hạn")).count();
    n.patch("nghi", "", false).await.ok();
    // Khởi động lại nên chưa tổ chức nào được mở; một tổ chức mất dữ liệu không được cản các tổ chức khác.
    n.patch("hong", "", false).await.ok();
    n.patch("hong", "", true).await.ok();
    std::fs::rename(n.dir.join("tenants/hong"), n.dir.join("hong-cat-di")).unwrap();
    let (platform, service) = start(&n.dir, Options::default());
    platform.scan_due().await;
    platform.scan_due().await;
    for b in &mut seen {
        b.net = service.clone();
    }
    assert_eq!(count(&mut seen[1]).await, 1);
    assert_eq!(count(&mut seen[2]).await, 1);
    assert_eq!(seen[0].get("/api/home").await.status, 503);
    assert!(!n.dir.join("tenants/hong").exists(), "không được tự dựng lại cơ sở dữ liệu trống");
    let nghi = Db::open(&n.dir.join("tenants/nghi")).unwrap();
    let left = nghi.with(&Actor::system(), |c| c.count("SELECT count(*) FROM cards WHERE reminded<>''", [])).unwrap();
    assert_eq!(left, 0);
}
