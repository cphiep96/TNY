//! Đăng nhập một lần bằng OpenID Connect: Authorization Code + PKCE, kiểm tra state và nonce.
//! Việc đọc và xác minh ID token do thư viện `openidconnect` đảm nhiệm.

use crate::{
    App,
    auth::{self, Auth},
    db::{Actor, Ctx, new_secret, now, sha},
    error::{Error, Result, bad},
    net, ops, query,
};
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::{HeaderMap, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
};
use futures::future::BoxFuture;
use openidconnect::{
    AsyncHttpClient, AuthType, AuthorizationCode, ClaimsVerificationError, ClientId, ClientSecret, CsrfToken, DiscoveryError, EndpointMaybeSet, EndpointNotSet,
    EndpointSet, HttpRequest, HttpResponse, IssuerUrl, Nonce, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RequestTokenError, Scope, TokenResponse,
    core::{CoreAuthenticationFlow, CoreClient, CoreClientAuthMethod, CoreIdTokenClaims, CoreProviderMetadata},
    http,
    url::{Host, Url},
};
use rusqlite::params;
use serde::Deserialize;
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use tny_shared::*;

const PENDING_MS: i64 = 10 * 60_000;
const MAX_PENDING: usize = 10_000;
const CACHE_MS: i64 = 10 * 60_000;
const MAX_BODY: usize = 1024 * 1024;
const COOKIE_PATH: &str = "/api/auth/sso";

// ── Trạng thái trong bộ nhớ ─────────────────────────────────────────

/// Một lượt đăng nhập đang chờ nhà cung cấp trả lời.
struct Pending {
    /// Mã băm của cookie đặt ở trình duyệt đã bấm nút đăng nhập.
    browser: String,
    nonce: Nonce,
    verifier: PkceCodeVerifier,
    invite: Option<String>,
    expires_at: i64,
}

struct Cached {
    issuer: String,
    at: i64,
    meta: Arc<CoreProviderMetadata>,
}

pub struct Sso {
    pub http: Http,
    pending: Mutex<HashMap<String, Pending>>,
    cache: Mutex<Option<Cached>>,
}

/// Cách `openidconnect` gọi ra ngoài: `reqwest` với kho chứng chỉ của hệ điều hành.
pub struct Http {
    client: reqwest::Client,
    /// Chỉ gọi ra địa chỉ công khai, xem [`net`].
    guarded: bool,
    /// Thay tiền tố địa chỉ khi gọi ra ngoài, để kiểm thử issuer của Microsoft bằng máy chủ giả.
    #[cfg(test)]
    pub reroute: Option<(String, String)>,
}

impl Http {
    fn new(guarded: bool) -> Self {
        let client = net::client(reqwest::Client::builder(), guarded)
            // Địa chỉ nhận secret phải đúng là địa chỉ trong tài liệu discovery, không theo chuyển hướng.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .expect("không khởi tạo được TLS của hệ điều hành");
        Http {
            client,
            guarded,
            #[cfg(test)]
            reroute: None,
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl<'c> AsyncHttpClient<'c> for Http {
    type Error = io::Error;
    type Future = BoxFuture<'c, io::Result<HttpResponse>>;
    fn call(&'c self, req: HttpRequest) -> Self::Future {
        Box::pin(self.send(req))
    }
}

impl Http {
    fn check(&self, url: &str) -> io::Result<()> {
        if self.guarded { net::check(url) } else { Ok(()) }
    }

    async fn send(&self, req: HttpRequest) -> io::Result<HttpResponse> {
        let (head, body) = req.into_parts();
        let url = Url::parse(&head.uri.to_string()).map_err(io::Error::other)?;
        // Tài liệu discovery có thể trỏ đi nơi khác; secret và mã đăng nhập không được đi qua http trần.
        if url.scheme() != "https" && !is_loopback(&url) {
            return Err(io::Error::other(format!("{url} không dùng https")));
        }
        self.check(url.as_str())?;
        #[cfg(test)]
        let url = match &self.reroute {
            Some((from, to)) => Url::parse(&url.as_str().replacen(from, to, 1)).map_err(io::Error::other)?,
            None => url,
        };
        let mut res = self.client.request(head.method, url).headers(head.headers).body(body).send().await.map_err(io::Error::other)?;
        let mut out = http::Response::new(Vec::new());
        *out.status_mut() = res.status();
        *out.headers_mut() = std::mem::take(res.headers_mut());
        while let Some(chunk) = res.chunk().await.map_err(io::Error::other)? {
            if out.body().len() + chunk.len() > MAX_BODY {
                return Err(io::Error::other("phản hồi quá lớn"));
            }
            out.body_mut().extend_from_slice(&chunk);
        }
        Ok(out)
    }
}

impl Sso {
    pub fn new(guarded: bool) -> Self {
        Sso { http: Http::new(guarded), pending: Mutex::default(), cache: Mutex::default() }
    }

    /// Đọc tài liệu discovery và khóa ký. Lỗi trả về là câu tiếng Việt cho quản trị viên.
    async fn discover(&self, issuer: &str) -> Result<CoreProviderMetadata, String> {
        let issuer = self.canonical_issuer(issuer).await?;
        let url = IssuerUrl::new(issuer).map_err(|e| format!("Issuer không hợp lệ: {e}"))?;
        CoreProviderMetadata::discover_async(url, &self.http).await.map_err(|e| match e {
            DiscoveryError::Request(e) => unreachable_text(&e),
            DiscoveryError::Response(status, ..) => status_text(status),
            DiscoveryError::Validation(e) => format!("Issuer không khớp với địa chỉ mà nhà cung cấp công bố: {e}"),
            e => format!("Địa chỉ này không trả về cấu hình OpenID Connect hợp lệ: {:#}", anyhow::Error::new(e)),
        })
    }

    /// Microsoft cho ghi tên miền thay mã tenant trong issuer, nhưng token luôn mang mã tenant dạng GUID.
    /// Đổi sang dạng GUID trước để thư viện so khớp issuer chính xác.
    async fn canonical_issuer(&self, issuer: &str) -> Result<String, String> {
        if ms_tenant(issuer).is_none_or(|t| is_guid(&t)) {
            return Ok(issuer.to_owned());
        }
        #[derive(Deserialize)]
        struct Doc {
            issuer: String,
        }
        let req = http::Request::get(format!("{issuer}/.well-known/openid-configuration")).body(Vec::new()).map_err(|e| e.to_string())?;
        let res = self.http.send(req).await.map_err(|e| unreachable_text(&e))?;
        if res.status() != StatusCode::OK {
            return Err(status_text(res.status()));
        }
        serde_json::from_slice::<Doc>(res.body())
            .ok()
            .map(|d| d.issuer)
            .filter(|i| ms_tenant(i).is_some_and(|t| is_guid(&t) && t != MS_PERSONAL))
            .ok_or_else(|| "Microsoft không nhận ra tenant này. Hãy dùng mã tenant (Directory ID).".into())
    }

    async fn metadata(&self, issuer: &str, refresh: bool) -> Result<Arc<CoreProviderMetadata>, Fail> {
        if !refresh && let Some(c) = &*lock(&self.cache) && c.issuer == issuer && now() - c.at < CACHE_MS {
            return Ok(c.meta.clone());
        }
        let meta = Arc::new(self.discover(issuer).await.map_err(Fail::failed)?);
        *lock(&self.cache) = Some(Cached { issuer: issuer.to_owned(), at: now(), meta: meta.clone() });
        Ok(meta)
    }

    fn remember(&self, state: String, p: Pending) {
        let mut m = lock(&self.pending);
        let t = now();
        m.retain(|_, p| p.expires_at > t);
        if m.len() >= MAX_PENDING
            && let Some(oldest) = m.iter().min_by_key(|(_, p)| p.expires_at).map(|(k, _)| k.clone())
        {
            m.remove(&oldest);
        }
        m.insert(state, p);
    }

    /// Lấy ra và xóa luôn, nên mỗi lượt chỉ dùng được một lần.
    fn take(&self, state: &str) -> Option<Pending> {
        lock(&self.pending).remove(state).filter(|p| p.expires_at > now())
    }

    /// Quên mọi thứ thuộc cấu hình cũ.
    fn reset(&self) {
        lock(&self.pending).clear();
        *lock(&self.cache) = None;
    }

    #[cfg(test)]
    pub fn expire_pending(&self) {
        lock(&self.pending).values_mut().for_each(|p| p.expires_at = now());
    }
}

fn unreachable_text(e: &io::Error) -> String {
    use std::error::Error;
    let mut text = format!("Không kết nối được tới nhà cung cấp SSO: {e}");
    let mut cause = e.source();
    while let Some(c) = cause {
        text += &format!(": {c}");
        cause = c.source();
    }
    text
}

fn status_text(status: StatusCode) -> String {
    format!("Nhà cung cấp SSO trả về mã {} khi đọc cấu hình. Hãy kiểm tra lại issuer.", status.as_u16())
}

// ── Cấu hình ────────────────────────────────────────────────────────

/// Tenant chung cho mọi tài khoản Microsoft cá nhân, tương đương `consumers`.
const MS_PERSONAL: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
const MS_HOSTS: [&str; 3] = ["login.microsoftonline.com", "login.microsoftonline.us", "login.partner.microsoftonline.cn"];

/// Tenant trong issuer của Microsoft; `None` nếu là nhà cung cấp khác.
fn ms_tenant(issuer: &str) -> Option<String> {
    let url = Url::parse(issuer).ok()?;
    MS_HOSTS.contains(&url.host_str()?).then(|| url.path_segments().and_then(|mut s| s.next()).unwrap_or_default().to_owned())
}

fn is_guid(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
}

fn is_domain(s: &str) -> bool {
    s.contains('.') && s.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_alphanumeric() || c == '-'))
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(d)) => d == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

pub fn config(c: &Ctx) -> Result<SsoConfig> {
    Ok(match query::setting(c, "sso")? {
        Some(json) => serde_json::from_str(&json)?,
        None => SsoConfig::default(),
    })
}

/// Có đang bắt buộc đăng nhập bằng SSO không.
pub fn required(c: &Ctx) -> Result<bool> {
    let cfg = config(c)?;
    Ok(cfg.enabled && cfg.sso_only)
}

/// Bản gửi ra ngoài: không bao giờ kèm secret.
fn masked(mut cfg: SsoConfig) -> SsoConfig {
    cfg.has_secret = cfg.client_secret.take().is_some();
    cfg
}

fn clean_issuer(raw: &str) -> Result<String> {
    let raw = raw.trim();
    let url = match Url::parse(raw) {
        Ok(u) if u.scheme() == "https" || u.scheme() == "http" && is_loopback(&u) => u,
        _ => return bad("Issuer phải là địa chỉ đầy đủ, bắt đầu bằng https://."),
    };
    if url.query().is_some() || url.fragment().is_some() || !url.username().is_empty() || url.password().is_some() {
        return bad("Issuer không được chứa tài khoản, dấu ? hoặc dấu #.");
    }
    if matches!(url.host_str(), Some("sts.windows.net" | "login.windows.net" | "login.microsoft.com")) {
        return bad("Với Microsoft, hãy dùng issuer dạng https://login.microsoftonline.com/<mã tenant>/v2.0.");
    }
    let Some(tenant) = ms_tenant(raw).map(|t| t.to_lowercase()) else { return Ok(raw.to_owned()) };
    if matches!(tenant.as_str(), "common" | "organizations" | "consumers" | MS_PERSONAL) {
        return bad("Issuer này nhận tài khoản Microsoft của bất kỳ ai. Hãy dùng mã tenant của công ty bạn thay cho phần đó.");
    }
    if !(is_guid(&tenant) || is_domain(&tenant)) || url.path().trim_end_matches('/').to_lowercase() != format!("/{tenant}/v2.0") {
        return bad("Với Microsoft, issuer phải có dạng https://login.microsoftonline.com/<mã tenant>/v2.0.");
    }
    Ok(raw.trim_end_matches('/').to_lowercase())
}

fn clean_public_url(raw: &str) -> Result<String> {
    match Url::parse(raw.trim()) {
        Ok(u)
            if matches!(u.scheme(), "http" | "https")
                && u.path() == "/"
                && u.query().is_none()
                && u.fragment().is_none()
                && u.username().is_empty()
                && u.password().is_none() =>
        {
            Ok(u.origin().ascii_serialization())
        }
        _ => bad("Địa chỉ ứng dụng phải có dạng https://tny.congty.vn, không kèm đường dẫn phía sau."),
    }
}

/// Kiểm tra và chuẩn hóa cấu hình trước khi lưu. SSO đang tắt thì được phép để trống các ô.
fn clean(c: &Ctx, mut cfg: SsoConfig) -> Result<SsoConfig> {
    let old = config(c)?;
    cfg.has_secret = false;
    if cfg.enabled || !cfg.issuer.trim().is_empty() {
        cfg.issuer = clean_issuer(&cfg.issuer)?;
    }
    if cfg.enabled || !cfg.public_url.trim().is_empty() {
        cfg.public_url = clean_public_url(&cfg.public_url)?;
    }
    cfg.client_id = cfg.client_id.trim().to_owned();
    if cfg.enabled && cfg.client_id.is_empty() {
        return bad("Client ID không được để trống.");
    }
    cfg.client_secret = match cfg.client_secret {
        Some(s) => Some(s.trim().to_owned()).filter(|s| !s.is_empty()),
        // Giữ secret cũ khi issuer đã đổi là gửi secret đó cho một máy chủ khác.
        None if old.client_secret.is_some() && old.issuer != cfg.issuer => {
            return bad("Bạn đã đổi issuer, nên hãy nhập lại client secret của nhà cung cấp mới.");
        }
        None => old.client_secret,
    };
    cfg.label = match cfg.label.trim() {
        "" => "SSO".into(),
        l => crate::card::limit(l, "Tên hiển thị", 40)?,
    };

    let mut domains: Vec<String> = Vec::new();
    for d in &cfg.allowed_domains {
        let d = d.trim().trim_start_matches('@').to_ascii_lowercase();
        if d.is_empty() || domains.contains(&d) {
            continue;
        }
        if !is_domain(&d) {
            return bad(format!("Tên miền “{d}” không hợp lệ. Hãy ghi dạng congty.vn."));
        }
        domains.push(d);
    }
    cfg.allowed_domains = domains;
    if cfg.auto_create && cfg.allowed_domains.is_empty() {
        return bad("Muốn tự tạo tài khoản thì phải khai báo tên miền email được phép.");
    }
    cfg.workspace_id = cfg.workspace_id.filter(|w| !w.is_empty());
    if let Some(w) = &cfg.workspace_id
        && cfg.enabled
        && !workspace_exists(c, w)?
    {
        return bad("Không gian làm việc đã chọn không còn tồn tại. Hãy chọn lại.");
    }
    if cfg.workspace_role > Some(WsRole::Admin) {
        return bad("Tài khoản tự tạo chỉ được nhận vai trò cao nhất là Quản trị.");
    }
    if cfg.sso_only {
        if !cfg.enabled {
            return bad("Hãy bật SSO trước khi bắt buộc đăng nhập bằng SSO.");
        }
        // Nhà cung cấp gặp sự cố hay cấu hình sai thì vẫn phải có người vào sửa được.
        if c.count("SELECT count(*) FROM users WHERE site_admin=1 AND active=1 AND password_hash<>''", [])? == 0 {
            return bad("Cần ít nhất một quản trị hệ thống có mật khẩu để phòng khi SSO gặp sự cố. Hãy đặt lại mật khẩu cho một quản trị viên trước.");
        }
    }
    Ok(cfg)
}

fn workspace_exists(c: &Ctx, id: &str) -> Result<bool> {
    Ok(c.count("SELECT count(*) FROM workspaces WHERE id=?", [id])? > 0)
}

pub async fn show(State(app): State<App>, Auth(a): Auth) -> Result<Json<SsoConfig>> {
    app.db
        .call(&a, |c| {
            ops::need_site_admin(c)?;
            Ok(Json(masked(config(c)?)))
        })
        .await
}

pub async fn save(State(app): State<App>, Auth(a): Auth, Json(cfg): Json<SsoConfig>) -> Result<Json<SsoConfig>> {
    let blocked = app.sso.http.check(cfg.issuer.trim()).is_err_and(|e| e.to_string() == net::BLOCKED);
    let saved = app
        .db
        .call(&a, move |c| {
            ops::need_site_admin(c)?;
            if blocked {
                return bad(net::BLOCKED);
            }
            let cfg = clean(c, cfg)?;
            c.run(
                "INSERT INTO settings VALUES('sso',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [serde_json::to_string(&cfg)?],
            )?;
            Ok(masked(cfg))
        })
        .await?;
    app.sso.reset();
    Ok(Json(saved))
}

pub async fn test(State(app): State<App>, Auth(a): Auth, Json(cfg): Json<SsoConfig>) -> Result<Json<LlmTest>> {
    app.db.call(&a, ops::need_site_admin).await?;
    let found = match clean_issuer(&cfg.issuer) {
        Ok(issuer) => app.sso.discover(&issuer).await,
        Err(e) => Err(e.message()),
    };
    Ok(Json(match found {
        Ok(meta) => LlmTest {
            ok: true,
            message: format!("Đã kết nối tới {}. Client ID và secret chỉ được kiểm tra khi có người đăng nhập thử.", meta.issuer().as_str()),
        },
        Err(message) => LlmTest { ok: false, message },
    }))
}

// ── Đăng nhập ───────────────────────────────────────────────────────

/// Đăng nhập không thành: mã cố định cho trang đăng nhập, chi tiết chỉ ghi ở máy chủ.
struct Fail {
    code: &'static str,
    detail: String,
}

impl Fail {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Fail { code, detail: detail.into() }
    }
    fn failed(detail: impl Into<String>) -> Self {
        Self::new("failed", detail)
    }
}

impl From<Error> for Fail {
    fn from(e: Error) -> Self {
        Self::failed(match e {
            Error::Internal(e) => format!("{e:#}"),
            e => e.message(),
        })
    }
}

fn redirect(to: &str, cookies: Vec<String>) -> Response {
    let cookies = AppendHeaders(cookies.into_iter().map(|c| (header::SET_COOKIE, c)));
    (StatusCode::SEE_OTHER, [(header::LOCATION, to), (header::CACHE_CONTROL, "no-store")], cookies).into_response()
}

fn refuse(f: Fail, cookies: Vec<String>) -> Response {
    tracing::warn!("đăng nhập SSO không thành ({}): {}", f.code, f.detail);
    redirect(&format!("/login?sso_error={}", f.code), cookies)
}

fn is_secure(app: &App, cfg: &SsoConfig) -> bool {
    app.secure || cfg.public_url.starts_with("https://")
}

/// Mỗi lượt một cookie riêng, để mở hai thẻ trình duyệt cùng lúc không làm hỏng nhau.
fn cookie_name(state: &str) -> String {
    format!("tny_sso_{}", state.get(..16).unwrap_or_default())
}

type Client = CoreClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointMaybeSet, EndpointMaybeSet>;

fn client(cfg: &SsoConfig, meta: &CoreProviderMetadata) -> Result<Client, Fail> {
    let redirect = RedirectUrl::new(format!("{}{SSO_CALLBACK}", cfg.public_url)).map_err(|e| Fail::failed(e.to_string()))?;
    let secret = cfg.client_secret.clone().map(ClientSecret::new);
    // Basic là mặc định của chuẩn. Secret của Microsoft hay có ký tự "~", gửi trong thân yêu cầu
    // thì không phụ thuộc vào cách mỗi bên mã hóa ký tự đó trong header.
    let basic = meta.token_endpoint_auth_methods_supported().is_none_or(|m| m.contains(&CoreClientAuthMethod::ClientSecretBasic));
    let auth = if basic && ms_tenant(&cfg.issuer).is_none() { AuthType::BasicAuth } else { AuthType::RequestBody };
    Ok(CoreClient::from_provider_metadata(meta.clone(), ClientId::new(cfg.client_id.clone()), secret).set_redirect_uri(redirect).set_auth_type(auth))
}

async fn enabled_config(app: &App) -> Result<SsoConfig, Fail> {
    let cfg = app.db.call(&Actor::system(), config).await?;
    if cfg.enabled { Ok(cfg) } else { Err(Fail::failed("SSO đang tắt")) }
}

#[derive(Default, Deserialize)]
pub struct StartQuery {
    invite: Option<String>,
    /// Đã chuyển địa chỉ một lần; không chuyển nữa để proxy đổi Host cũng không gây lặp.
    #[serde(default)]
    moved: String,
}

pub async fn start(State(app): State<App>, h: HeaderMap, q: Result<Query<StartQuery>, QueryRejection>) -> Response {
    let q = q.map(|q| q.0).unwrap_or_default();
    begin(&app, &h, q).await.unwrap_or_else(|f| refuse(f, vec![]))
}

async fn begin(app: &App, h: &HeaderMap, q: StartQuery) -> Result<Response, Fail> {
    let cfg = enabled_config(app).await?;
    let invite = q.invite;
    // Cookie gắn với tên máy chủ, còn nhà cung cấp luôn trả về `public_url`. Ai mở bằng địa chỉ khác
    // (IP, localhost) thì chuyển sang địa chỉ chính thức trước.
    let host = auth::host(h);
    let home = cfg.public_url.trim_end_matches('/');
    if q.moved.is_empty() && home.split_once("://").is_some_and(|(_, p)| !p.eq_ignore_ascii_case(host)) {
        let invite = invite.filter(|t| t.len() <= 100 && t.bytes().all(|b| b.is_ascii_alphanumeric())).unwrap_or_default();
        // Địa chỉ chính thức có thể dùng chung cho nhiều tổ chức: đi qua /t/<mã> để nơi đó biết đang mở tổ chức nào.
        let prefix = match app.tenant.slug.as_str() {
            ROOT_TENANT if app.platform.is_some() => "/t/root".into(),
            ROOT_TENANT => String::new(),
            slug => format!("/t/{slug}"),
        };
        return Ok(redirect(&format!("{home}{prefix}/api/auth/sso/start?moved=1&invite={invite}"), vec![]));
    }
    let meta = app.sso.metadata(&cfg.issuer, false).await?;
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (state, browser) = (new_secret(), new_secret());
    let csrf = CsrfToken::new(state.clone());
    let (url, _, nonce) = client(&cfg, &meta)?
        .authorize_url(CoreAuthenticationFlow::AuthorizationCode, || csrf, Nonce::new_random)
        .add_scopes(["email", "profile"].map(|s| Scope::new(s.into())))
        .set_pkce_challenge(challenge)
        .url();
    let cookie = auth::set_cookie(&cookie_name(&state), &browser, COOKIE_PATH, PENDING_MS / 1000, is_secure(app, &cfg));
    // Mã mời dài 64 ký tự; bỏ chuỗi dài bất thường để không ai làm đầy bộ nhớ.
    let invite = invite.filter(|t| !t.is_empty() && t.len() <= 100);
    app.sso.remember(state, Pending { browser: sha(&browser), nonce, verifier, invite, expires_at: now() + PENDING_MS });
    Ok(redirect(url.as_str(), vec![cookie]))
}

#[derive(Default, Deserialize)]
pub struct CallbackQuery {
    #[serde(default)]
    state: String,
    code: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

pub async fn callback(State(app): State<App>, h: HeaderMap, q: Result<Query<CallbackQuery>, QueryRejection>) -> Response {
    let q = q.map(|q| q.0).unwrap_or_default();
    let name = cookie_name(&q.state);
    let cookie = auth::cookie(&h, &name);
    let drop_cookie = cookie.map(|_| auth::set_cookie(&name, "", COOKIE_PATH, 0, app.secure));
    match finish(&app, &q, cookie).await {
        Ok((to, session)) => redirect(&to, drop_cookie.into_iter().chain([session]).collect()),
        Err(f) => refuse(f, drop_cookie.into_iter().collect()),
    }
}

/// Trả về trang cần mở và cookie phiên làm việc.
async fn finish(app: &App, q: &CallbackQuery, cookie: Option<&str>) -> Result<(String, String), Fail> {
    let pending = app.sso.take(&q.state);
    if let Some(e) = &q.error {
        let code = if e == "access_denied" { "denied" } else { "failed" };
        let text: String = q.error_description.iter().flat_map(|d| d.chars()).take(500).collect();
        return Err(Fail::new(code, format!("nhà cung cấp báo {:?}: {text:?}", e.chars().take(100).collect::<String>())));
    }
    let p = pending.ok_or_else(|| Fail::new("expired", "lượt đăng nhập không tồn tại, đã dùng hoặc đã hết hạn"))?;
    // Thiếu bước này, kẻ xấu có thể gửi đường dẫn callback của mình để người khác vào nhầm tài khoản của hắn.
    if cookie.map(sha).as_ref() != Some(&p.browser) {
        return Err(Fail::new("expired", "trình duyệt không gửi đúng cookie; người dùng có mở ứng dụng bằng đúng địa chỉ đã khai báo không?"));
    }
    let code = q.code.clone().ok_or_else(|| Fail::failed("callback không có mã đăng nhập"))?;

    let cfg = enabled_config(app).await?;
    let id = identify(app, &cfg, code, p.verifier, &p.nonce).await?;
    let secure = is_secure(app, &cfg);
    let (to, session) = app.db.call(&Actor::system(), move |c| sign_in(c, &cfg, &id, p.invite.as_deref())).await??;
    Ok((to, auth::session_cookie(app, &session, secure)))
}

/// Người mà nhà cung cấp đã xác nhận.
struct Identity {
    issuer: String,
    subject: String,
    /// Chỉ có khi email đáng tin, xem [`trusted_email`].
    email: Option<String>,
    name: Option<String>,
}

async fn identify(app: &App, cfg: &SsoConfig, code: String, verifier: PkceCodeVerifier, nonce: &Nonce) -> Result<Identity, Fail> {
    let meta = app.sso.metadata(&cfg.issuer, false).await?;
    let cl = client(cfg, &meta)?;
    let tokens = cl
        .exchange_code(AuthorizationCode::new(code))
        .map_err(|e| Fail::failed(e.to_string()))?
        .set_pkce_verifier(verifier)
        .request_async(&app.sso.http)
        .await
        .map_err(|e| {
            Fail::failed(match e {
                // Lỗi đọc dữ liệu có thể trích nguyên token, nên chỉ ghi tên trường.
                RequestTokenError::Parse(e, _) => format!("đổi mã lấy token: phản hồi sai ở trường {}", e.path()),
                e => format!("đổi mã lấy token: {:#}", anyhow::Error::new(e)),
            })
        })?;
    let token = tokens.id_token().ok_or_else(|| Fail::failed("nhà cung cấp không trả ID token"))?;

    let claims = match token.claims(&cl.id_token_verifier(), nonce) {
        // Có thể nhà cung cấp vừa thay khóa ký: tải lại bộ khóa rồi thử đúng một lần nữa.
        Err(ClaimsVerificationError::SignatureVerification(_)) => {
            let meta = app.sso.metadata(&cfg.issuer, true).await?;
            token.claims(&client(cfg, &meta)?.id_token_verifier(), nonce).cloned()
        }
        r => r.cloned(),
    }
    .map_err(|e| Fail::failed(format!("ID token không hợp lệ: {:#}", anyhow::Error::new(e))))?;
    Ok(Identity {
        issuer: claims.issuer().to_string(),
        subject: claims.subject().to_string(),
        email: trusted_email(&claims),
        name: display_name(&claims),
    })
}

/// Email đủ tin để gắn với tài khoản có sẵn. Email là thứ quyết định vào tài khoản nào, nên nhà cung cấp
/// phải khẳng định đã xác minh (`email_verified`).
///
/// Microsoft Entra ID không gửi `email_verified`, và quản trị viên của bất kỳ tenant nào cũng ghi được email tùy ý
/// cho người dùng của họ. Nếu nhận token từ mọi tenant thì ai cũng mạo danh được email công ty (lỗi "nOAuth").
/// Vì vậy issuer của Microsoft bắt buộc ghim vào một tenant (xem [`clean_issuer`]): khi đó người đặt email
/// chính là quản trị viên của công ty, và email trong token dùng được.
fn trusted_email(claims: &CoreIdTokenClaims) -> Option<String> {
    let email = claims.email().map(|e| e.as_str()).filter(|e| auth::valid_email(e));
    let email = match claims.email_verified() {
        Some(true) => email,
        None if ms_tenant(claims.issuer().as_str()).is_some() => {
            // Tên đăng nhập của khách mời có dạng ten_gmail.com#EXT#@tenant.onmicrosoft.com, không phải email.
            let login = claims.preferred_username().map(|u| u.as_str()).filter(|u| auth::valid_email(u) && !u.contains('#'));
            email.or(login)
        }
        _ => None,
    };
    // Chỉ hạ chữ ASCII: hạ chữ Unicode biến vài ký tự lạ thành chữ thường, khiến hai email khác nhau trùng nhau.
    email.map(|e| e.trim().to_ascii_lowercase())
}

fn display_name(claims: &CoreIdTokenClaims) -> Option<String> {
    let full = claims.name().and_then(|n| n.get(None)).map(|n| n.to_string());
    let parts = || {
        let given = claims.given_name().and_then(|n| n.get(None)).map(|n| n.to_string());
        let family = claims.family_name().and_then(|n| n.get(None)).map(|n| n.to_string());
        [family, given].into_iter().flatten().collect::<Vec<_>>().join(" ")
    };
    let name: String = full.filter(|n| !n.trim().is_empty()).unwrap_or_else(parts).trim().chars().take(80).collect();
    Some(name).filter(|n| !n.is_empty())
}

/// Tìm hoặc tạo tài khoản rồi mở phiên làm việc. Mọi trường hợp `Fail` đều xảy ra trước khi ghi dữ liệu.
fn sign_in(c: &Ctx, cfg: &SsoConfig, id: &Identity, invite: Option<&str>) -> Result<Result<(String, String), Fail>> {
    let no_email = || Fail::new("email", format!("không có email đã xác minh cho {:?}", id.subject));
    // Áp dụng cả với người đã liên kết, để thu hẹp danh sách tên miền là có hiệu lực ngay.
    if !cfg.allowed_domains.is_empty() {
        let Some(email) = &id.email else { return Ok(Err(no_email())) };
        let domain = email.rsplit_once('@').map_or("", |x| x.1);
        if !cfg.allowed_domains.iter().any(|d| d.eq_ignore_ascii_case(domain)) {
            return Ok(Err(Fail::new("domain", format!("{email:?} không thuộc tên miền được phép"))));
        }
    }
    let invite = match invite {
        Some(t) if c.count("SELECT count(*) FROM invites WHERE token_hash=? AND expires_at>?", params![sha(t), now()])? > 0 => Some(t),
        _ => None,
    };
    let row = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?));
    let linked = c.one(
        "SELECT u.id,u.active FROM user_identities i JOIN users u ON u.id=i.user_id WHERE i.issuer=? AND i.subject=?",
        params![id.issuer, id.subject],
        row,
    )?;
    let is_linked = linked.is_some();
    let found = match (linked, &id.email) {
        (Some(u), _) => Some(u),
        (None, None) => return Ok(Err(no_email())),
        (None, Some(email)) => c.one("SELECT id,active FROM users WHERE email=?", [email], row)?,
    };
    let user = match (found, &id.email) {
        (Some((user, true)), _) => user,
        (Some((user, false)), _) => return Ok(Err(Fail::new("inactive", format!("tài khoản {user} đang bị khóa")))),
        (None, Some(email)) if cfg.auto_create || invite.is_some() => create(c, cfg, email, id.name.as_deref(), invite.is_some())?,
        (None, email) => return Ok(Err(Fail::new("no_account", format!("{email:?} chưa có tài khoản")))),
    };
    if !is_linked {
        c.run("INSERT INTO user_identities VALUES(?,?,?,?)", params![id.issuer, id.subject, user, now()])?;
    }
    let to = match invite {
        Some(t) => {
            let joined = ops::accept_invite(c, &user, t)?;
            match (joined["board_id"].as_str(), joined["workspace_id"].as_str()) {
                (Some(b), _) => format!("/b/{b}"),
                (None, Some(w)) => format!("/w/{w}"),
                _ => "/".into(),
            }
        }
        None => "/".into(),
    };
    Ok(Ok((to, auth::start_session(c, &user)?)))
}

fn create(c: &Ctx, cfg: &SsoConfig, email: &str, name: Option<&str>, invited: bool) -> Result<String> {
    let name = name.unwrap_or_else(|| email.split('@').next().unwrap_or(email));
    let name: String = name.chars().take(80).collect();
    let user = auth::insert_user(c, email, &name, false)?;
    // Không gian mặc định chỉ dành cho tài khoản tự tạo; người vào bằng lời mời thì theo lời mời.
    let home = match &cfg.workspace_id {
        Some(w) if cfg.auto_create && workspace_exists(c, w)? => Some(w),
        _ => None,
    };
    if let Some(w) = home {
        let role = cfg.workspace_role.unwrap_or(WsRole::Member).min(WsRole::Admin);
        c.run("INSERT INTO workspace_members VALUES(?,?,?)", params![w, user, role.as_str()])?;
        ops::ws_changed(c, w)?;
    } else if !invited {
        auth::own_workspace(c, &user, &name)?;
    }
    Ok(user)
}
