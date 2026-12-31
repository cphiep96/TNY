//! Kiểm thử đăng nhập SSO từ đầu đến cuối: `router` thật nói chuyện với một nhà cung cấp OpenID Connect giả
//! chạy ở máy này, còn trình duyệt là một hũ cookie biết theo `Path` và `Max-Age`.

use crate::{
    App,
    ai::Ai,
    db::{Actor, Ctx, Db, now},
    error::Result,
    router,
    sso::Sso,
};
use axum::{
    Form, Json, Router,
    body::Body,
    extract::{ConnectInfo, State},
    http::{HeaderMap, Request, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine};
use http_body_util::BodyExt;
use openidconnect::{
    PrivateSigningKey,
    core::{CoreJwsSigningAlgorithm, CoreRsaPrivateSigningKey},
    url::Url,
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use rsa::pkcs1::{EncodeRsaPrivateKey, LineEnding};
use rusqlite::params;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{Arc, LazyLock, Mutex, MutexGuard},
};
use tny_shared::*;
use tower::ServiceExt;

pub const CLIENT: &str = "tny-app";
pub const SECRET: &str = "bí~mật/+của công ty";
const PASSWORD: &str = "mật khẩu dài";
const TENANT: &str = "0f9a1c2e-1111-4222-8333-444455556666";

// ── Nhà cung cấp giả ────────────────────────────────────────────────

/// Khóa ký chính, RS256 như Microsoft, Google và Keycloak. Sinh một lần vì khá chậm.
static RSA: LazyLock<CoreRsaPrivateSigningKey> = LazyLock::new(|| {
    let pem = rsa::PrivateKey::new(&mut rand::rng(), 2048).unwrap().to_pkcs1_pem(LineEnding::LF).unwrap();
    CoreRsaPrivateSigningKey::from_pem(&pem, Some(openidconnect::JsonWebKeyId::new("rsa".into()))).unwrap()
});

/// Khóa ES256, dùng làm khóa thay thế và khóa của kẻ giả mạo.
fn ec(seed: u8) -> SigningKey {
    SigningKey::from_slice(&[seed; 32]).unwrap()
}

fn b64(v: impl AsRef<[u8]>) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(v)
}

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Rsa,
    Ec(u8),
}

impl Key {
    fn jwk(self) -> Value {
        match self {
            Key::Rsa => serde_json::to_value(RSA.as_verification_key()).unwrap(),
            Key::Ec(seed) => {
                let p = ec(seed).verifying_key().to_sec1_point(false);
                json!({ "kty": "EC", "crv": "P-256", "use": "sig", "kid": "ec", "x": b64(&p.as_bytes()[1..33]), "y": b64(&p.as_bytes()[33..]) })
            }
        }
    }
    fn sign(self, claims: &Value) -> String {
        let (alg, kid) = if self == Key::Rsa { ("RS256", "rsa") } else { ("ES256", "ec") };
        let text = format!("{}.{}", b64(json!({ "alg": alg, "typ": "JWT", "kid": kid }).to_string()), b64(claims.to_string()));
        let sig = match self {
            Key::Rsa => RSA.sign(&CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256, text.as_bytes()).unwrap(),
            Key::Ec(seed) => Signer::<Signature>::sign(&ec(seed), text.as_bytes()).to_bytes().to_vec(),
        };
        format!("{text}.{}", b64(sig))
    }
}

struct Grant {
    challenge: String,
    redirect: String,
    claims: Value,
}

struct IdpState {
    issuer: String,
    base: String,
    /// Khóa đang công bố ở JWKS, và khóa thật sự dùng để ký.
    published: Key,
    signing: Key,
    auth_methods: Vec<&'static str>,
    grants: HashMap<String, Grant>,
    /// Cách máy chủ TNY tự xác thực ở lần đổi mã gần nhất: "basic", "post" hoặc "none".
    seen_auth: &'static str,
    token_error: bool,
    jwks_hits: u32,
}

#[derive(Clone)]
pub struct Idp(Arc<Mutex<IdpState>>);

impl Idp {
    fn get(&self) -> MutexGuard<'_, IdpState> {
        self.0.lock().unwrap()
    }

    pub fn issuer(&self) -> String {
        self.get().issuer.clone()
    }

    pub async fn start(issuer: Option<&str>) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let idp = Idp(Arc::new(Mutex::new(IdpState {
            issuer: issuer.unwrap_or(&base).to_owned(),
            base,
            published: Key::Rsa,
            signing: Key::Rsa,
            auth_methods: vec!["client_secret_basic", "client_secret_post"],
            grants: HashMap::new(),
            seen_auth: "",
            token_error: false,
            jwks_hits: 0,
        })));
        // Bắt mọi đường dẫn vì issuer của Microsoft có phần tenant ở trước.
        let routes = Router::new().route("/token", post(token)).fallback(get(documents)).with_state(idp.clone());
        tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        idp
    }

    /// Người dùng đồng ý ở trang của nhà cung cấp. Trả về đường dẫn callback mà trình duyệt được chuyển tới.
    /// `claims` ghi đè lên các claim mặc định; giá trị null là bỏ hẳn claim đó.
    pub fn approve(&self, auth_url: &str, claims: Value) -> String {
        let q = query(auth_url);
        assert_eq!((&*q["response_type"], &*q["client_id"], &*q["code_challenge_method"]), ("code", CLIENT, "S256"));
        assert_eq!(q["scope"], "openid email profile");
        let mut s = self.get();
        let mut all = json!({ "iss": s.issuer, "aud": CLIENT, "iat": now() / 1000, "exp": now() / 1000 + 300, "nonce": q["nonce"] });
        for (k, v) in claims.as_object().unwrap() {
            all[k] = v.clone();
        }
        all.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        let code = format!("code-{}", s.grants.len());
        s.grants.insert(code.clone(), Grant { challenge: q["code_challenge"].clone(), redirect: q["redirect_uri"].clone(), claims: all });
        format!("{SSO_CALLBACK}?code={code}&state={}", q["state"])
    }
}

fn query(url: &str) -> HashMap<String, String> {
    Url::parse(url).unwrap().query_pairs().into_owned().collect()
}

async fn documents(State(idp): State<Idp>, uri: axum::http::Uri) -> Response {
    let mut s = idp.get();
    if uri.path() == "/jwks" {
        s.jwks_hits += 1;
        return Json(json!({ "keys": [s.published.jwk()] })).into_response();
    }
    if !uri.path().ends_with("/.well-known/openid-configuration") {
        return StatusCode::NOT_FOUND.into_response();
    }
    // Với issuer https, TNY đòi mọi địa chỉ đều là https nên phải công bố theo gốc của issuer.
    let root = if s.issuer.starts_with("https") { "https://login.microsoftonline.com" } else { &s.base };
    Json(json!({
        "issuer": s.issuer,
        "authorization_endpoint": format!("{root}/authorize"),
        "token_endpoint": format!("{root}/token"),
        "jwks_uri": format!("{root}/jwks"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "id_token_signing_alg_values_supported": ["RS256", "ES256"],
        "token_endpoint_auth_methods_supported": s.auth_methods,
    }))
    .into_response()
}

async fn token(State(idp): State<Idp>, h: HeaderMap, Form(f): Form<HashMap<String, String>>) -> Response {
    let mut s = idp.get();
    let decode = |v: &str| Url::parse(&format!("http://x/?v={v}")).unwrap().query_pairs().next().unwrap().1.into_owned();
    let basic = h.get(header::AUTHORIZATION).map(|v| {
        let raw = BASE64_STANDARD.decode(v.to_str().unwrap().strip_prefix("Basic ").unwrap()).unwrap();
        let raw = String::from_utf8(raw).unwrap();
        let (id, secret) = raw.split_once(':').unwrap();
        (decode(id), decode(secret))
    });
    let (how, id, secret) = match (basic, f.get("client_secret")) {
        (Some((id, secret)), None) => ("basic", id, Some(secret)),
        (None, Some(secret)) => ("post", f["client_id"].clone(), Some(secret.clone())),
        (None, None) => ("none", f["client_id"].clone(), None),
        _ => panic!("gửi secret hai lần"),
    };
    s.seen_auth = how;
    assert_eq!(id, CLIENT);
    assert!(secret.is_none_or(|x| x == SECRET));
    let deny = |e: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": e, "error_description": "chi tiết" }))).into_response();
    if s.token_error {
        return deny("invalid_client");
    }
    let Some(g) = s.grants.remove(&f["code"]) else { return deny("invalid_grant") };
    if b64(Sha256::digest(&f["code_verifier"])) != g.challenge || f["redirect_uri"] != g.redirect || f["grant_type"] != "authorization_code" {
        return deny("invalid_grant");
    }
    Json(json!({ "access_token": "at-bí-mật", "token_type": "Bearer", "expires_in": 300, "id_token": s.signing.sign(&g.claims) })).into_response()
}

// ── Trình duyệt và ứng dụng ─────────────────────────────────────────

struct Env {
    app: App,
    idp: Idp,
    admin: Browser,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.app.db.files);
    }
}

struct Reply {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("không phải JSON: {}", self.text))
    }
    #[track_caller]
    fn location(&self) -> &str {
        assert_eq!(self.status, 303, "{}", self.text);
        self.headers[header::LOCATION].to_str().unwrap()
    }
}

#[derive(Clone)]
struct Browser {
    app: App,
    /// Tên → (Path, giá trị).
    jar: HashMap<String, (String, String)>,
    bearer: Option<String>,
}

impl Browser {
    fn new(app: &App) -> Self {
        Browser { app: app.clone(), jar: HashMap::new(), bearer: None }
    }

    async fn send(&mut self, method: &str, path: &str, body: Option<Value>) -> Reply {
        let mut r = Request::builder().method(method).uri(path).header(header::HOST, "tny.local");
        let cookies: Vec<_> = self.jar.iter().filter(|(_, (p, _))| path.starts_with(p.as_str())).map(|(k, (_, v))| format!("{k}={v}")).collect();
        if !cookies.is_empty() {
            r = r.header(header::COOKIE, cookies.join("; "));
        }
        if let Some(t) = &self.bearer {
            r = r.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        if body.is_some() {
            r = r.header(header::CONTENT_TYPE, "application/json");
        }
        let mut req = r.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
        req.extensions_mut().insert(ConnectInfo(SocketAddr::from(([10, 0, 0, 1], 1))));
        let (head, body) = router(self.app.clone()).oneshot(req).await.unwrap().into_parts();
        for c in head.headers.get_all(header::SET_COOKIE) {
            let c = c.to_str().unwrap();
            assert!(c.contains("; HttpOnly; SameSite=Lax"), "{c}");
            let (name, value) = c.split(';').next().unwrap().split_once('=').unwrap();
            let path = c.split("; Path=").nth(1).unwrap().split(';').next().unwrap();
            if c.contains("Max-Age=0") {
                self.jar.remove(name);
            } else {
                self.jar.insert(name.into(), (path.into(), value.into()));
            }
        }
        let text = String::from_utf8(body.collect().await.unwrap().to_bytes().to_vec()).unwrap();
        Reply { status: head.status, headers: head.headers, text }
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

    /// Bấm nút đăng nhập SSO; trả về địa chỉ trang của nhà cung cấp.
    async fn begin(&mut self, invite: &str) -> String {
        let r = self.get(&format!("/api/auth/sso/start?invite={invite}")).await;
        let to = r.location().to_owned();
        assert!(to.contains("/authorize?"), "{to}");
        to
    }

    /// Đi hết lượt đăng nhập; trả về trang cuối cùng được chuyển tới.
    async fn sso(&mut self, idp: &Idp, claims: Value) -> String {
        self.sso_invited(idp, "", claims).await
    }

    async fn sso_invited(&mut self, idp: &Idp, invite: &str, claims: Value) -> String {
        let url = self.begin(invite).await;
        let r = self.get(&idp.approve(&url, claims)).await;
        r.location().to_owned()
    }

    async fn me(&mut self) -> Value {
        self.get("/api/me").await.json()
    }

    fn signed_in(&self) -> bool {
        self.jar.contains_key("tny_session")
    }
}

pub fn person(sub: &str, email: &str) -> Value {
    json!({ "sub": sub, "email": email, "email_verified": true, "name": "Nguyễn Văn Bình" })
}

impl Env {
    /// Ứng dụng có một quản trị hệ thống dùng mật khẩu và SSO đã bật.
    async fn new(edit: impl FnOnce(&mut SsoConfig)) -> Self {
        Self::with_issuer(None, edit).await
    }

    async fn with_issuer(issuer: Option<&str>, edit: impl FnOnce(&mut SsoConfig)) -> Self {
        let idp = Idp::start(issuer).await;
        let mut sso = Sso::new(false);
        if issuer.is_some() {
            sso.http.reroute = Some(("https://login.microsoftonline.com".into(), idp.get().base.clone()));
        }
        let app = App { db: Db::memory(), ai: Arc::new(Ai::fake(None)), limiter: Arc::default(), secure: false, sso: Arc::new(sso), tenant: Arc::default(), platform: None };
        let mut admin = Browser::new(&app);
        let r = admin.post("/api/auth/register", json!({ "name": "An", "email": "an@congty.vn", "password": PASSWORD })).await;
        assert_eq!(r.status, 200, "{}", r.text);
        let mut env = Env { app, idp, admin };
        let mut cfg = env.config();
        edit(&mut cfg);
        let r = env.save(&cfg).await;
        assert_eq!(r.status, 200, "{}", r.text);
        env
    }

    fn config(&self) -> SsoConfig {
        SsoConfig {
            enabled: true,
            label: "Công ty".into(),
            issuer: self.idp.get().issuer.clone(),
            client_id: CLIENT.into(),
            client_secret: Some(SECRET.into()),
            public_url: "http://tny.local".into(),
            ..Default::default()
        }
    }

    async fn save(&mut self, cfg: &SsoConfig) -> Reply {
        self.admin.send("PUT", "/api/admin/sso", Some(serde_json::to_value(cfg).unwrap())).await
    }

    fn browser(&self) -> Browser {
        Browser::new(&self.app)
    }

    fn db<T>(&self, f: impl FnOnce(&Ctx) -> Result<T>) -> T {
        self.app.db.with(&Actor::system(), f).unwrap()
    }

    fn count(&self, table: &str) -> i64 {
        self.db(|c| c.count(&format!("SELECT count(*) FROM {table}"), []))
    }

    /// Không gian của quản trị viên, tạo sẵn khi đăng ký.
    fn workspace(&self) -> String {
        self.db(|c| Ok(c.one("SELECT id FROM workspaces ORDER BY created_at", [], |r| r.get(0))?.unwrap()))
    }

    async fn invite(&mut self, board: Option<&str>) -> String {
        let cmd = Cmd::CreateInvite { workspace_id: self.workspace(), role: WsRole::Member, board_id: board.map(Into::into), board_role: None };
        self.admin.cmd(cmd).await.json()["token"].as_str().unwrap().to_owned()
    }

    async fn register_with_invite(&mut self, name: &str, email: &str) -> Browser {
        let t = self.invite(None).await;
        let mut b = self.browser();
        let r = b.post("/api/auth/register", json!({ "name": name, "email": email, "password": PASSWORD, "invite": t })).await;
        assert_eq!(r.status, 200, "{}", r.text);
        b
    }
}

fn error(code: &str) -> String {
    format!("/login?sso_error={code}")
}

fn auto(cfg: &mut SsoConfig) {
    cfg.auto_create = true;
    cfg.allowed_domains = vec!["congty.vn".into()];
}

// ── Đăng nhập ───────────────────────────────────────────────────────

#[tokio::test]
async fn auto_created_user_joins_the_chosen_workspace() {
    let mut e = Env::new(auto).await;
    let ws = e.workspace();
    let mut cfg = e.config();
    auto(&mut cfg);
    cfg.workspace_id = Some(ws.clone());
    assert_eq!(e.save(&cfg).await.status, 200);

    let info = e.browser().get("/api/auth/info").await.json();
    assert_eq!((&info["sso"], &info["sso_only"]), (&json!("Công ty"), &json!(false)));

    let mut b = e.browser();
    let url = b.begin("").await;
    assert_eq!(query(&url)["redirect_uri"], format!("http://tny.local{SSO_CALLBACK}"));
    let r = b.get(&e.idp.approve(&url, person("s1", "Binh@CongTy.vn"))).await;
    assert_eq!(r.location(), "/");
    assert_eq!(b.jar.keys().collect::<Vec<_>>(), ["tny_session"], "cookie tạm phải được dọn");
    assert_eq!(e.idp.get().seen_auth, "basic");

    let me = b.me().await;
    assert_eq!((&me["user"]["email"], &me["user"]["name"], &me["site_admin"]), (&json!("binh@congty.vn"), &json!("Nguyễn Văn Bình"), &json!(false)));
    assert!(is_label_color(me["user"]["color"].as_str().unwrap()));
    let home = b.get("/api/home").await.json();
    assert_eq!(home["workspaces"].as_array().unwrap().len(), 1);
    assert_eq!((&home["workspaces"][0]["id"], &home["workspaces"][0]["role"]), (&json!(ws), &json!("member")));

    // Chưa có mật khẩu: nói rõ lý do thay vì báo sai mật khẩu, và không đăng nhập được bằng mật khẩu rỗng.
    let r = b.cmd(Cmd::ChangePassword { current: String::new(), new: "12345678".into() }).await;
    assert!(r.status == 400 && r.text.contains("SSO"), "{}", r.text);
    assert_eq!(e.browser().login("binh@congty.vn", "").await.status, 400);
}

#[tokio::test]
async fn auto_created_user_without_a_workspace_gets_their_own() {
    let e = Env::new(auto).await;
    let mut b = e.browser();
    let claims = json!({ "sub": "s1", "email": "binh@congty.vn", "email_verified": true, "name": null });
    assert_eq!(b.sso(&e.idp, claims).await, "/");
    assert_eq!(b.me().await["user"]["name"], "binh");
    let home = b.get("/api/home").await.json();
    assert_eq!((&home["workspaces"][0]["name"], &home["workspaces"][0]["role"]), (&json!("Không gian của binh"), &json!("owner")));
}

#[tokio::test]
async fn links_by_email_then_follows_the_subject() {
    let mut e = Env::new(|_| {}).await;
    let mut old = e.register_with_invite("Bình", "binh@congty.vn").await;
    let id = old.me().await["user"]["id"].clone();

    let mut b = e.browser();
    assert_eq!(b.sso(&e.idp, person("s1", "BINH@congty.vn")).await, "/");
    assert_eq!(b.me().await["user"]["id"], id);
    assert_eq!(e.count("user_identities"), 1);

    // Đổi email ở nhà cung cấp: vẫn vào đúng tài khoản cũ, kể cả khi email mới trùng với người khác.
    let mut b = e.browser();
    assert_eq!(b.sso(&e.idp, person("s1", "an@congty.vn")).await, "/");
    assert_eq!(b.me().await["user"]["id"], id);
    // Đã liên kết và không giới hạn tên miền thì không cần email nữa.
    assert_eq!(e.browser().sso(&e.idp, json!({ "sub": "s1" })).await, "/");
    assert_eq!((e.count("user_identities"), e.count("users")), (1, 2));

    // Mật khẩu cũ vẫn dùng được khi không bắt buộc SSO.
    assert_eq!(e.browser().login("binh@congty.vn", PASSWORD).await.status, 200);
}

#[tokio::test]
async fn only_verified_emails_of_allowed_domains_get_in() {
    let mut e = Env::new(auto).await;
    for (claims, code) in [
        (json!({ "sub": "s1", "email": "an@congty.vn", "email_verified": false }), "email"),
        (json!({ "sub": "s1", "email": "an@congty.vn" }), "email"),
        (json!({ "sub": "s1", "email_verified": true }), "email"),
        (json!({ "sub": "s1", "email_verified": true, "email": "an@xau.vn@congty.vn" }), "email"),
        // `preferred_username` do người dùng tự đặt, chỉ Microsoft mới được ngoại lệ.
        (json!({ "sub": "s1", "preferred_username": "an@congty.vn" }), "email"),
        (person("s1", "an@xau.vn"), "domain"),
        (person("s1", "an@sub.congty.vn"), "domain"),
        (person("s1", "an@xaucongty.vn"), "domain"),
        // Chữ K là ký hiệu Kelvin (U+212A), hạ thành "k" thường nếu xử lý Unicode.
        (person("s1", "an@\u{212a}ongty.vn"), "domain"),
    ] {
        let mut b = e.browser();
        assert_eq!(b.sso(&e.idp, claims.clone()).await, error(code), "{claims}");
        assert!(!b.signed_in());
    }
    assert_eq!((e.count("users"), e.count("user_identities")), (1, 0));

    // Thu hẹp tên miền thì người đã liên kết cũng bị chặn.
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, "/");
    let cfg = SsoConfig { allowed_domains: vec!["@KHAC.vn ".into()], ..e.config() };
    assert_eq!(e.save(&cfg).await.json()["allowed_domains"], json!(["khac.vn"]));
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, error("domain"));
    assert_eq!(e.browser().sso(&e.idp, json!({ "sub": "s1" })).await, error("email"));
    // Tắt tự tạo tài khoản.
    assert_eq!(e.browser().sso(&e.idp, person("s2", "moi@khac.vn")).await, error("no_account"));
}

#[tokio::test]
async fn microsoft_tenant_does_not_need_email_verified() {
    let issuer = format!("https://login.microsoftonline.com/{TENANT}/v2.0");
    let mut e = Env::with_issuer(Some(&issuer), auto).await;
    for (claims, to) in [
        (json!({ "sub": "a", "email": "a@congty.vn", "preferred_username": "x@congty.vn" }), "/".into()),
        (json!({ "sub": "b", "preferred_username": "b@congty.vn" }), "/".into()),
        (json!({ "sub": "c", "preferred_username": "khong phai email" }), error("email")),
        (json!({ "sub": "d", "preferred_username": "d_gmail.com#EXT#@congty.vn" }), error("email")),
        (json!({ "sub": "e", "email": "e@congty.vn", "email_verified": false }), error("email")),
        (json!({ "sub": "f", "email": "f@xau.vn" }), error("domain")),
        // Token của một tenant khác.
        (json!({ "sub": "g", "email": "g@congty.vn", "iss": issuer.replace("0f9a", "ffff") }), error("failed")),
    ] {
        assert_eq!(e.browser().sso(&e.idp, claims.clone()).await, to, "{claims}");
    }
    assert_eq!(e.idp.get().seen_auth, "post");
    let emails = e.db(|c| c.all("SELECT email FROM users ORDER BY created_at, email", [], |r| r.get::<_, String>(0)));
    assert_eq!(emails, ["an@congty.vn", "a@congty.vn", "b@congty.vn"]);

    // Issuer ghi bằng tên miền vẫn ra cùng một danh tính, vì token mang mã tenant.
    let mut cfg = SsoConfig { issuer: "https://login.microsoftonline.com/CongTy.onmicrosoft.com/v2.0/".into(), ..e.config() };
    auto(&mut cfg);
    let r = e.save(&cfg).await.json();
    assert_eq!(r["issuer"], "https://login.microsoftonline.com/congty.onmicrosoft.com/v2.0");
    assert_eq!(e.browser().sso(&e.idp, json!({ "sub": "a", "email": "a@congty.vn" })).await, "/");
    assert_eq!(e.count("user_identities"), 2);
    // Tên miền trỏ tới tenant của tài khoản cá nhân thì không dùng được.
    e.idp.get().issuer = "https://login.microsoftonline.com/9188040d-6c67-4c5b-b112-36a304b66dad/v2.0".into();
    let r = e.admin.post("/api/admin/sso/test", serde_json::to_value(&cfg).unwrap()).await.json();
    assert_eq!(r["ok"], false, "{r}");
}

// ── Chống giả mạo ───────────────────────────────────────────────────

#[tokio::test]
async fn callback_belongs_to_the_browser_that_started_it() {
    let e = Env::new(auto).await;
    let who = || person("s1", "binh@congty.vn");

    // Kẻ xấu gửi đường dẫn callback của mình cho nạn nhân.
    let mut attacker = e.browser();
    let url = attacker.begin("").await;
    let link = e.idp.approve(&url, who());
    let mut victim = e.browser();
    assert_eq!(victim.get(&link).await.location(), error("expired"));
    victim.begin("").await;
    assert_eq!(victim.get(&link).await.location(), error("expired"));
    assert!(!victim.signed_in());

    // Đúng cookie nhưng sai giá trị.
    let mut b = e.browser();
    let url = b.begin("").await;
    b.jar.values_mut().for_each(|c| c.1 = "0".repeat(64));
    assert_eq!(b.get(&e.idp.approve(&url, who())).await.location(), error("expired"));

    // State bịa, thiếu state, thiếu mọi thứ.
    for q in ["?code=x&state=bịa", "?code=x", "", "?state=a&state=b"] {
        let path = format!("{SSO_CALLBACK}{}", q.replace("bịa", "%E1%BB%8Ba"));
        assert_eq!(e.browser().get(&path).await.location(), error("expired"), "{q}");
    }
    assert_eq!(e.count("users"), 1);
}

#[tokio::test]
async fn login_attempts_are_single_use_and_expire() {
    let e = Env::new(auto).await;
    let mut b = e.browser();
    let url = b.begin("").await;
    let before = b.jar.clone();
    let link = e.idp.approve(&url, person("s1", "binh@congty.vn"));
    assert_eq!(b.get(&link).await.location(), "/");
    b.jar = before;
    assert_eq!(b.get(&link).await.location(), error("expired"));
    assert!(!b.signed_in());

    let url = b.begin("").await;
    e.app.sso.expire_pending();
    assert_eq!(b.get(&e.idp.approve(&url, person("s1", "binh@congty.vn"))).await.location(), error("expired"));

    // Hai thẻ trình duyệt đăng nhập cùng lúc không làm hỏng nhau.
    let (one, two) = (b.begin("").await, b.begin("").await);
    for url in [one, two] {
        assert_eq!(b.get(&e.idp.approve(&url, person("s1", "binh@congty.vn"))).await.location(), "/");
    }
}

#[tokio::test]
async fn forged_or_misdirected_tokens_are_rejected() {
    let e = Env::new(auto).await;
    let with = |k: &str, v: Value| {
        let mut p = person("s1", "binh@congty.vn");
        p[k] = v;
        p
    };
    for claims in [
        with("nonce", json!("khác")),
        with("nonce", Value::Null),
        with("aud", json!("ứng dụng khác")),
        with("aud", json!([CLIENT, "ứng dụng khác"])),
        with("iss", json!("https://xau.vn")),
        with("exp", json!(now() / 1000 - 3600)),
    ] {
        let mut b = e.browser();
        assert_eq!(b.sso(&e.idp, claims.clone()).await, error("failed"), "{claims}");
        assert!(!b.signed_in());
    }
    // Chữ ký của khóa lạ, dù mang đúng mã khóa đang công bố.
    e.idp.get().published = Key::Ec(1);
    e.idp.get().signing = Key::Ec(2);
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, error("failed"));
    assert_eq!(e.count("users"), 1);
}

#[tokio::test]
async fn provider_key_rotation_is_picked_up() {
    let e = Env::new(auto).await;
    for _ in 0..2 {
        assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, "/");
    }
    assert_eq!(e.idp.get().jwks_hits, 1, "bộ khóa phải được lưu đệm");
    e.idp.get().published = Key::Ec(1);
    e.idp.get().signing = Key::Ec(1);
    for _ in 0..2 {
        assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, "/");
    }
    assert_eq!(e.idp.get().jwks_hits, 2);
}

#[tokio::test]
async fn provider_errors_become_fixed_codes() {
    let e = Env::new(auto).await;
    for (q, code) in [("error=access_denied&error_description=<script>", "denied"), ("error=server_error", "failed")] {
        let mut b = e.browser();
        let state = query(&b.begin("").await)["state"].clone();
        assert_eq!(b.get(&format!("{SSO_CALLBACK}?{q}&state={state}").replace(['<', '>'], "%3C")).await.location(), error(code));
        // Lượt đăng nhập đã bị hủy, không dùng tiếp được.
        assert_eq!(b.get(&format!("{SSO_CALLBACK}?code=x&state={state}")).await.location(), error("expired"));
    }
    e.idp.get().token_error = true;
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, error("failed"));
}

#[tokio::test]
async fn inactive_users_are_refused() {
    let mut e = Env::new(auto).await;
    let mut b = e.register_with_invite("Bình", "binh@congty.vn").await;
    let id = b.me().await["user"]["id"].as_str().unwrap().to_owned();
    let set = |active| Cmd::AdminSetUser { user_id: id.clone(), active, site_admin: false };
    e.admin.cmd(set(false)).await;
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, error("inactive"));
    assert_eq!(e.count("user_identities"), 0);
    e.admin.cmd(set(true)).await;
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, "/");
    e.admin.cmd(set(false)).await;
    assert_eq!(e.browser().sso(&e.idp, person("s1", "doi@congty.vn")).await, error("inactive"));
}

#[tokio::test]
async fn invites_work_through_sso() {
    let mut e = Env::new(|_| {}).await;
    let ws = e.workspace();
    let board = e
        .admin
        .cmd(Cmd::CreateBoard { workspace_id: ws.clone(), name: "Bảng".into(), background: "teal".into(), visibility: Visibility::Private, lists: vec![] })
        .await
        .json()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (to_ws, to_board) = (e.invite(None).await, e.invite(Some(&board)).await);

    // Không tự tạo tài khoản, nhưng lời mời còn hạn thì được.
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@doitac.vn")).await, error("no_account"));
    assert_eq!(e.browser().sso_invited(&e.idp, "bia", person("s1", "binh@doitac.vn")).await, error("no_account"));
    let mut b = e.browser();
    assert_eq!(b.sso_invited(&e.idp, &to_ws, person("s1", "binh@doitac.vn")).await, format!("/w/{ws}"));
    assert_eq!(b.get("/api/home").await.json()["workspaces"].as_array().unwrap().len(), 1);
    // Người đã có tài khoản nhận thêm lời mời vào bảng.
    assert_eq!(b.get(&format!("/api/boards/{board}")).await.status, 404);
    assert_eq!(b.sso_invited(&e.idp, &to_board, person("s1", "binh@doitac.vn")).await, format!("/b/{board}"));
    assert_eq!(b.get(&format!("/api/boards/{board}")).await.status, 200);

    // Hết hạn: người cũ vẫn đăng nhập được, người mới thì không.
    e.db(|c| c.run("UPDATE invites SET expires_at=1", []));
    assert_eq!(b.sso_invited(&e.idp, &to_ws, person("s1", "binh@doitac.vn")).await, "/");
    assert_eq!(e.browser().sso_invited(&e.idp, &to_ws, person("s2", "chi@doitac.vn")).await, error("no_account"));

    // Lời mời không vượt qua giới hạn tên miền.
    let cfg = SsoConfig { allowed_domains: vec!["congty.vn".into()], ..e.config() };
    assert_eq!(e.save(&cfg).await.status, 200);
    let t = e.invite(None).await;
    assert_eq!(e.browser().sso_invited(&e.idp, &t, person("s2", "chi@doitac.vn")).await, error("domain"));
}

#[tokio::test]
async fn sso_only_keeps_a_way_in_for_admins() {
    let mut e = Env::new(auto).await;
    e.register_with_invite("Bình", "binh@congty.vn").await;
    let mut cfg = SsoConfig { sso_only: true, ..e.config() };
    auto(&mut cfg);
    assert_eq!(e.save(&SsoConfig { enabled: false, ..cfg.clone() }).await.status, 400);
    // Không quản trị viên nào có mật khẩu thì không cho bật, kẻo SSO hỏng là không ai vào được.
    let hash: String = e.db(|c| Ok(c.one("SELECT password_hash FROM users WHERE site_admin=1", [], |r| r.get(0))?.unwrap()));
    e.db(|c| c.run("UPDATE users SET password_hash='' WHERE site_admin=1", []));
    assert_eq!(e.save(&cfg).await.status, 400);
    e.db(|c| c.run("UPDATE users SET password_hash=? WHERE site_admin=1", [hash]));
    assert_eq!(e.save(&cfg).await.status, 200);
    assert_eq!(e.browser().get("/api/auth/info").await.json()["sso_only"], true);

    let mut b = e.browser();
    let r = b.login("binh@congty.vn", PASSWORD).await;
    assert!(r.status == 403 && r.text.contains("SSO") && !b.signed_in(), "{}", r.text);
    assert_eq!(e.browser().login("binh@congty.vn", "sai").await.status, 400);
    assert_eq!(e.browser().login("an@congty.vn", PASSWORD).await.status, 200);

    e.admin.cmd(Cmd::AdminSetRegistration { open: true }).await;
    let t = e.invite(None).await;
    for invite in [None, Some(t)] {
        let r = e.browser().post("/api/auth/register", json!({ "name": "Chi", "email": "chi@congty.vn", "password": PASSWORD, "invite": invite })).await;
        assert_eq!(r.status, 403, "{}", r.text);
    }
    assert_eq!(e.browser().sso(&e.idp, person("s1", "binh@congty.vn")).await, "/");

    // Tắt SSO thì mọi thứ trở lại như cũ.
    assert_eq!(e.save(&SsoConfig { enabled: false, sso_only: false, ..cfg }).await.status, 200);
    assert_eq!(e.browser().login("binh@congty.vn", PASSWORD).await.status, 200);
    assert_eq!(e.browser().get("/api/auth/info").await.json()["sso"], Value::Null);
    assert_eq!(e.browser().get("/api/auth/sso/start").await.location(), error("failed"));
}

#[tokio::test]
async fn cookies_are_secure_behind_https() {
    let e = Env::new(|c| c.public_url = "https://tny.congty.vn/".into()).await;
    let mut b = e.browser();
    let r = b.get("/api/auth/sso/start?moved=1").await;
    let cookie = r.headers[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.ends_with("; Secure") && cookie.contains("; Path=/api/auth/sso;") && cookie.contains("Max-Age=600"), "{cookie}");
    assert_eq!(query(r.location())["redirect_uri"], format!("https://tny.congty.vn{SSO_CALLBACK}"));
    let r = b.get(&e.idp.approve(r.location(), person("s1", "an@congty.vn"))).await;
    assert_eq!(r.location(), "/");
    let all: Vec<_> = r.headers.get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap()).collect();
    assert!(all.iter().any(|c| c.starts_with("tny_session=") && c.ends_with("; Secure")), "{all:?}");
}

// ── Cấu hình ────────────────────────────────────────────────────────

#[tokio::test]
async fn secret_is_never_returned_and_stays_with_its_issuer() {
    let mut e = Env::new(|_| {}).await;
    let r = e.admin.get("/api/admin/sso").await;
    assert!(!r.text.contains(SECRET), "{}", r.text);
    assert_eq!((&r.json()["has_secret"], &r.json()["client_secret"]), (&json!(true), &Value::Null));

    // Không gửi secret là giữ secret cũ.
    let keep = SsoConfig { client_secret: None, ..e.config() };
    let r = e.save(&keep).await;
    assert!(!r.text.contains(SECRET) && r.json()["has_secret"] == true, "{}", r.text);
    assert_eq!(e.browser().sso(&e.idp, person("s1", "an@congty.vn")).await, "/");

    // Đổi issuer mà không nhập lại secret thì từ chối, kể cả khi đang tắt SSO.
    for enabled in [true, false] {
        let r = e.save(&SsoConfig { enabled, issuer: "https://xau.vn".into(), ..keep.clone() }).await;
        assert!(r.status == 400 && r.text.contains("secret"), "{}", r.text);
    }
    let r = e.save(&SsoConfig { issuer: "https://khac.vn".into(), client_secret: Some("mới".into()), ..keep.clone() }).await;
    assert_eq!(r.status, 200, "{}", r.text);

    // Ứng dụng công khai không có secret: chỉ dựa vào PKCE.
    let r = e.save(&SsoConfig { client_secret: Some(String::new()), ..keep }).await;
    assert_eq!(r.json()["has_secret"], false);
    assert_eq!(e.browser().sso(&e.idp, person("s1", "an@congty.vn")).await, "/");
    assert_eq!(e.idp.get().seen_auth, "none");
}

#[tokio::test]
async fn posts_the_secret_when_basic_is_not_supported() {
    let e = Env::new(|_| {}).await;
    e.idp.get().auth_methods = vec!["client_secret_post"];
    assert_eq!(e.browser().sso(&e.idp, person("s1", "an@congty.vn")).await, "/");
    assert_eq!(e.idp.get().seen_auth, "post");
}

#[tokio::test]
async fn bad_settings_are_rejected() {
    let mut e = Env::new(|_| {}).await;
    let ok = e.config();
    let ms = |t: &str| format!("https://login.microsoftonline.com/{t}/v2.0");
    let issuers = [
        "", "congty.vn", "http://congty.vn", "ftp://localhost", "https://a:b@congty.vn", "https://congty.vn?x=1",
        "https://sts.windows.net/x/", &ms("common"), &ms("Organizations"), &ms("consumers"), &ms("9188040D-6c67-4c5b-b112-36a304b66dad"),
        &ms("<tenant-id>"), &format!("https://login.microsoftonline.com/{TENANT}"), "https://login.microsoftonline.com",
    ];
    let mut cases: Vec<SsoConfig> = issuers.iter().map(|i| SsoConfig { issuer: (*i).into(), ..ok.clone() }).collect();
    for u in ["", "tny.vn", "ftp://tny.vn", "https://tny.vn/app", "https://tny.vn?x"] {
        cases.push(SsoConfig { public_url: u.into(), ..ok.clone() });
    }
    cases.extend([
        SsoConfig { client_id: " ".into(), ..ok.clone() },
        SsoConfig { auto_create: true, ..ok.clone() },
        SsoConfig { auto_create: true, allowed_domains: vec![" ".into()], ..ok.clone() },
        SsoConfig { allowed_domains: vec!["*.congty.vn".into()], ..ok.clone() },
        SsoConfig { allowed_domains: vec!["an@congty.vn".into()], ..ok.clone() },
        SsoConfig { workspace_id: Some("không có".into()), ..ok.clone() },
        SsoConfig { workspace_role: Some(WsRole::Owner), ..ok.clone() },
    ]);
    for cfg in cases {
        let r = e.save(&cfg).await;
        assert_eq!(r.status, 400, "{cfg:?}: {}", r.text);
    }
    assert_eq!(e.admin.get("/api/admin/sso").await.json()["issuer"], ok.issuer);

    // Chưa điền gì vẫn lưu được khi SSO tắt.
    e.db(|c| c.run("DELETE FROM settings WHERE key='sso'", []));
    assert_eq!(e.save(&SsoConfig::default()).await.status, 200);
    let r = e.save(&SsoConfig { issuer: ms(&TENANT.to_uppercase()), ..ok }).await;
    assert_eq!(r.json()["issuer"], ms(TENANT));
}

#[tokio::test]
async fn connection_test_reports_problems_without_saving() {
    let mut e = Env::new(|_| {}).await;
    let mut test = async |issuer: &str| {
        let r = e.admin.post("/api/admin/sso/test", json!({ "issuer": issuer })).await;
        assert_eq!(r.status, 200, "{}", r.text);
        let r = r.json();
        (r["ok"].as_bool().unwrap(), r["message"].as_str().unwrap().to_owned())
    };
    let good = e.idp.get().issuer.clone();
    assert!(test(&good).await.0);
    for (issuer, part) in [
        ("http://127.0.0.1:1", "Không kết nối được"),
        ("https://login.microsoftonline.com/common/v2.0", "bất kỳ ai"),
        (&format!("{good}/khac"), "không khớp"),
        (&format!("{good}/jwks?"), "dấu ?"),
    ] {
        let (ok, message) = test(issuer).await;
        assert!(!ok && message.contains(part), "{issuer}: {message}");
    }
    assert_eq!(e.admin.get("/api/admin/sso").await.json()["issuer"], good);
}

#[tokio::test]
async fn settings_are_for_site_admins_in_a_browser() {
    let mut e = Env::new(|_| {}).await;
    let member = e.register_with_invite("Bình", "binh@congty.vn").await;
    let token = e.admin.cmd(Cmd::CreateToken { name: "Máy".into(), scope: TokenScope::Write }).await.json()["token"].as_str().unwrap().to_owned();
    let with_token = Browser { bearer: Some(token), ..e.browser() };
    let body = serde_json::to_value(e.config()).unwrap();
    for (mut b, status) in [(member, 403), (with_token, 403), (e.browser(), 401)] {
        assert_eq!(b.get("/api/admin/sso").await.status, status);
        assert_eq!(b.send("PUT", "/api/admin/sso", Some(body.clone())).await.status, status);
        assert_eq!(b.post("/api/admin/sso/test", body.clone()).await.status, status);
    }
}

// ── Nâng cấp cơ sở dữ liệu ──────────────────────────────────────────

#[test]
fn version_1_database_is_upgraded_in_place() {
    let dir = std::env::temp_dir().join(format!("tny-test-{}", crate::db::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    {
        let old = rusqlite::Connection::open(dir.join("tny.db")).unwrap();
        old.execute_batch(include_str!("schema.sql")).unwrap();
        old.execute_batch("PRAGMA user_version=1").unwrap();
        old.execute("INSERT INTO users(id,email,name,password_hash,color,created_at) VALUES('u','an@tny.vn','An','x','teal',1)", []).unwrap();
        old.execute("INSERT INTO settings VALUES('open_registration','1')", []).unwrap();
    }
    // Mở hai lần: lần sau không được nâng cấp lại.
    for _ in 0..2 {
        let db = Db::open(&dir).unwrap();
        db.with(&Actor::system(), |c| {
            assert_eq!(c.count("PRAGMA user_version", [])?, 2);
            assert_eq!(c.one("SELECT name FROM users WHERE id='u'", [], |r| r.get::<_, String>(0))?.as_deref(), Some("An"));
            assert_eq!(crate::query::setting(c, "open_registration")?.as_deref(), Some("1"));
            c.run("INSERT OR REPLACE INTO user_identities VALUES(?,?,?,?)", params!["https://idp", "s", "u", now()])?;
            assert_eq!(c.count("SELECT count(*) FROM user_identities", [])?, 1);
            Ok(())
        })
        .unwrap();
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mở bằng địa chỉ khác `public_url` thì được đưa về địa chỉ chính thức, giữ mã mời, và chỉ chuyển một lần.
#[tokio::test]
async fn start_moves_to_the_public_address_once() {
    let e = Env::new(|c| c.public_url = "https://tny.congty.vn".into()).await;
    let mut b = e.browser();
    assert_eq!(b.get("/api/auth/sso/start?invite=abc123").await.location(), "https://tny.congty.vn/api/auth/sso/start?moved=1&invite=abc123");
    assert!(!b.get("/api/auth/sso/start?moved=1").await.location().contains("moved"));
}
