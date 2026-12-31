use serde::{Deserialize, Serialize};
use serde_json::Value;

macro_rules! str_enum {
    ($(#[$m:meta])* $name:ident { $($var:ident = $s:literal => $label:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($var),+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];
            pub fn as_str(self) -> &'static str { match self { $($name::$var => $s),+ } }
            /// Tên hiển thị tiếng Việt.
            pub fn label(self) -> &'static str { match self { $($name::$var => $label),+ } }
            pub fn parse(s: &str) -> Option<Self> { match s { $($s => Some($name::$var),)+ _ => None } }
        }
    };
}

str_enum!(
    /// Vai trò trong không gian làm việc, xếp từ thấp đến cao.
    WsRole { Guest = "guest" => "Khách", Member = "member" => "Thành viên", Admin = "admin" => "Quản trị", Owner = "owner" => "Chủ sở hữu" }
);
str_enum!(
    /// Vai trò trong bảng, xếp từ thấp đến cao.
    BoardRole { Observer = "observer" => "Người xem", Member = "member" => "Thành viên", Admin = "admin" => "Quản trị" }
);
str_enum!(Visibility { Private = "private" => "Riêng tư", Workspace = "workspace" => "Không gian làm việc", Public = "public" => "Công khai" });
str_enum!(FieldKind { Text = "text" => "Văn bản", Number = "number" => "Số", Date = "date" => "Ngày", Month = "month" => "Kỳ (tháng)", Checkbox = "checkbox" => "Hộp kiểm", Select = "select" => "Danh sách chọn" });
str_enum!(TokenScope { Read = "read" => "Chỉ đọc", Write = "write" => "Đọc và ghi" });

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub name: String,
    pub email: String,
    pub color: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Me {
    pub user: User,
    pub site_admin: bool,
    pub ai_enabled: bool,
    pub ai_model: String,
    pub open_registration: bool,
    pub unread: i64,
    /// Tên các quản trị hệ thống, để người dùng biết hỏi ai.
    pub admins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub description: String,
    pub role: Option<WsRole>,
    pub boards: Vec<BoardTile>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceDetail {
    pub id: String,
    pub name: String,
    pub description: String,
    pub role: WsRole,
    pub members: Vec<Member<WsRole>>,
    pub invites: Vec<Invite>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Member<R> {
    pub user: User,
    pub role: R,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub id: String,
    pub role: String,
    pub board_id: Option<String>,
    pub board_name: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
    pub uses: i64,
}

/// Thông tin hiển thị khi mở liên kết mời (chưa cần đăng nhập).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InviteInfo {
    pub workspace: String,
    pub board: Option<String>,
    pub role: String,
    pub invited_by: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardTile {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    pub background: String,
    pub visibility: Visibility,
    pub starred: bool,
    pub closed: bool,
    pub is_template: bool,
    pub open_cards: i64,
    pub viewed_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Home {
    pub workspaces: Vec<Workspace>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub id: String,
    pub workspace_id: String,
    pub workspace_name: String,
    pub name: String,
    pub description: String,
    pub background: String,
    pub visibility: Visibility,
    pub observers_can_comment: bool,
    pub closed: bool,
    pub is_template: bool,
    pub starred: bool,
    /// Quyền thực tế của người đang xem.
    pub role: BoardRole,
    /// Có phải thành viên trực tiếp của bảng không (để hiện nút "Tham gia").
    pub joined: bool,
    pub can_join: bool,
    pub lists: Vec<List>,
    pub cards: Vec<Card>,
    pub labels: Vec<Label>,
    pub members: Vec<Member<BoardRole>>,
    pub fields: Vec<Field>,
    pub rules: Vec<Rule>,
}

impl Board {
    pub fn can_edit(&self) -> bool {
        self.role >= BoardRole::Member && !self.closed
    }
    pub fn is_admin(&self) -> bool {
        self.role == BoardRole::Admin
    }
    pub fn can_comment(&self) -> bool {
        !self.closed && (self.role >= BoardRole::Member || self.observers_can_comment)
    }
    pub fn user(&self, id: &str) -> Option<&User> {
        self.members.iter().find(|m| m.user.id == id).map(|m| &m.user)
    }
    pub fn list(&self, id: &str) -> Option<&List> {
        self.lists.iter().find(|l| l.id == id)
    }
    /// Thẻ đang hoạt động trong một danh sách, theo đúng thứ tự.
    pub fn cards_in(&self, list_id: &str) -> Vec<&Card> {
        let mut v: Vec<&Card> =
            self.cards.iter().filter(|c| c.list_id == list_id && !c.archived).collect();
        v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        v
    }
    pub fn open_lists(&self) -> Vec<&List> {
        let mut v: Vec<&List> = self.lists.iter().filter(|l| !l.archived).collect();
        v.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        v
    }
    /// Thẻ chưa lưu trữ và nằm trong danh sách chưa lưu trữ.
    pub fn open_cards(&self) -> Vec<&Card> {
        self.cards
            .iter()
            .filter(|c| !c.archived && self.list(&c.list_id).is_some_and(|l| !l.archived))
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub id: String,
    pub name: String,
    pub pos: f64,
    pub archived: bool,
    pub wip_limit: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
    pub id: String,
    pub name: String,
    pub color: String,
}

/// Thẻ ở dạng tóm tắt, đủ để vẽ mặt thẻ trên bảng.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: String,
    pub board_id: String,
    pub list_id: String,
    pub number: i64,
    pub title: String,
    pub pos: f64,
    /// Giờ địa phương, dạng `YYYY-MM-DDTHH:MM`.
    pub start: Option<String>,
    pub due: Option<String>,
    pub done: bool,
    /// Mã màu, hoặc `att:<id>` nếu bìa là ảnh đính kèm.
    pub cover: Option<String>,
    pub archived: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub completed_at: Option<i64>,
    pub labels: Vec<String>,
    pub members: Vec<String>,
    pub watching: bool,
    pub votes: i64,
    pub voted: bool,
    pub has_desc: bool,
    pub comments: i64,
    pub attachments: i64,
    pub checks_done: i64,
    pub checks_total: i64,
    pub fields: Vec<FieldValue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardDetail {
    pub card: Card,
    pub description: String,
    pub checklists: Vec<Checklist>,
    pub comments: Vec<Comment>,
    pub attachments: Vec<Attachment>,
    pub activity: Vec<Activity>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checklist {
    pub id: String,
    pub name: String,
    pub items: Vec<CheckItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckItem {
    pub id: String,
    pub text: String,
    pub done: bool,
    pub assignee: Option<String>,
    pub due: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub user: User,
    pub text: String,
    pub created_at: i64,
    pub edited_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub is_link: bool,
    pub name: String,
    pub url: String,
    pub mime: String,
    pub size: i64,
    pub created_at: i64,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        !self.is_link && matches!(self.mime.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub id: i64,
    pub user: Option<User>,
    pub card_id: Option<String>,
    pub card_title: Option<String>,
    /// Câu mô tả tiếng Việt, ví dụ "đã chuyển thẻ sang Đang làm".
    pub text: String,
    /// `web`, `api` (REST bằng token), `ai`, `mcp` hoặc `rule`.
    pub via: String,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub id: String,
    pub name: String,
    pub kind: FieldKind,
    /// Các lựa chọn của `Select`. Với `Month`, chứa [`FIELD_AUTO`] nghĩa là tự điền tháng hiện tại khi tạo thẻ.
    pub options: Vec<String>,
}

pub const FIELD_AUTO: &str = "auto";

impl Field {
    /// Giá trị để hiển thị: ngày `25/12/2026`, kỳ `12/2026`, hộp kiểm `Có`.
    pub fn show(&self, value: &str) -> String {
        match self.kind {
            FieldKind::Checkbox => "Có".to_owned(),
            FieldKind::Date | FieldKind::Month => value.split('-').rev().collect::<Vec<_>>().join("/"),
            _ => value.to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FieldValue {
    pub field_id: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub trigger: Trigger,
    pub actions: Vec<Action>,
    pub runs: i64,
}

/// Điều kiện kích hoạt quy tắc tự động.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Trigger {
    CardCreated { list_id: Option<String> },
    CardMoved { list_id: String },
    LabelAdded { label_id: String },
    CardCompleted,
    ChecklistsDone,
    /// Còn dưới 24 giờ là đến hạn.
    DueSoon,
    Overdue,
    /// Nút bấm trên thẻ, chạy thủ công.
    Button,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    MoveTo { list_id: String },
    AddLabel { label_id: String },
    RemoveLabel { label_id: String },
    Assign { user_id: String },
    SetDone { done: bool },
    DueInDays { days: i64 },
    AddChecklist { name: String, items: Vec<String> },
    Comment { text: String },
    Archive,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    pub id: i64,
    pub actor: Option<User>,
    pub board_id: Option<String>,
    pub board_name: Option<String>,
    pub card_id: Option<String>,
    pub card_title: Option<String>,
    pub text: String,
    pub read: bool,
    pub created_at: i64,
}

/// Một thẻ kèm ngữ cảnh bảng, dùng cho tìm kiếm và "Việc của tôi".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardHit {
    pub card: Card,
    pub board_name: String,
    pub list_name: String,
    pub background: String,
    pub labels: Vec<Label>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub boards: Vec<BoardTile>,
    pub cards: Vec<CardHit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApiToken {
    pub id: String,
    pub name: String,
    pub scope: TokenScope,
    pub prefix: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminUser {
    pub user: User,
    pub site_admin: bool,
    pub active: bool,
    pub created_at: i64,
    pub boards: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    pub board_id: Option<String>,
    pub updated_at: i64,
}

/// Một mục hiển thị trong khung chat AI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatItem {
    User { text: String },
    Assistant { text: String },
    Tool { id: String, label: String, ok: Option<bool> },
}

/// Sự kiện AI gửi về trình duyệt qua SSE.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatEvent {
    Start { chat_id: String },
    Text { delta: String },
    ToolStart { id: String, label: String },
    ToolEnd { id: String, ok: bool },
    Error { message: String },
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChatRequest {
    pub chat_id: Option<String>,
    pub board_id: Option<String>,
    pub card_id: Option<String>,
    pub message: String,
}

str_enum!(CardAi { Describe = "describe" => "Viết mô tả", Checklist = "checklist" => "Chia nhỏ việc", Summary = "summary" => "Tóm tắt thẻ" });

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardAiRequest {
    pub card_id: String,
    pub action: CardAi,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CardAiResult {
    Text { text: String },
    Checklist { name: String, items: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AiBoardRequest {
    pub workspace_id: String,
    pub prompt: String,
}

/// Tín hiệu thời gian thực: trình duyệt nhận được thì tải lại phần liên quan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Board { id: String },
    Home,
    Notify,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub name: String,
    pub email: String,
    pub password: String,
    pub invite: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthInfo {
    /// Chưa có tài khoản nào: người đăng ký đầu tiên sẽ là quản trị hệ thống.
    pub first_run: bool,
    pub open_registration: bool,
    /// Chữ trên nút đăng nhập SSO, ví dụ "Microsoft 365". `None` là SSO đang tắt.
    pub sso: Option<String>,
    /// Chỉ cho đăng nhập bằng SSO; quản trị hệ thống vẫn dùng được mật khẩu để phòng sự cố.
    pub sso_only: bool,
}

/// Cấu hình đăng nhập một lần (OpenID Connect).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SsoConfig {
    pub enabled: bool,
    /// Tên hiện trên nút đăng nhập.
    pub label: String,
    /// Ví dụ `https://login.microsoftonline.com/<tenant-id>/v2.0` hoặc `https://accounts.google.com`.
    pub issuer: String,
    pub client_id: String,
    /// Khi đọc luôn là `None`. Khi lưu: `None` là giữ secret cũ.
    pub client_secret: Option<String>,
    /// Chỉ có khi đọc: máy chủ đã lưu secret.
    pub has_secret: bool,
    /// Địa chỉ người dùng mở ứng dụng, để tạo đường dẫn callback. Ví dụ `https://tny.congty.vn`.
    pub public_url: String,
    /// Tên miền email được phép, ví dụ `congty.vn`. Trống là mọi email đã xác minh.
    pub allowed_domains: Vec<String>,
    /// Tự tạo tài khoản ở lần đăng nhập đầu; bắt buộc phải có `allowed_domains`.
    pub auto_create: bool,
    /// Không gian mà tài khoản tự tạo được thêm vào, và vai trò ở đó.
    pub workspace_id: Option<String>,
    pub workspace_role: Option<WsRole>,
    pub sso_only: bool,
}

/// Đường dẫn callback cần khai báo ở nhà cung cấp SSO.
pub const SSO_CALLBACK: &str = "/api/auth/sso/callback";

str_enum!(LlmProtocol { Anthropic = "anthropic" => "Anthropic", Openai = "openai" => "Tương thích OpenAI" });

/// Cấu hình mô hình AI.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmConfig {
    pub protocol: LlmProtocol,
    /// Trống là địa chỉ mặc định của Anthropic. Với OpenAI thường kết thúc bằng `/v1`.
    pub base_url: String,
    pub model: String,
    /// Khi đọc luôn là `None`. Khi lưu: `None` là giữ khóa cũ, chuỗi rỗng là không dùng khóa.
    pub api_key: Option<String>,
}

/// Cấu hình AI đang dùng, trả về cho quản trị hệ thống.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmStatus {
    pub config: LlmConfig,
    /// Bốn ký tự cuối của khóa đang dùng, để nhận ra khóa nào.
    pub key_hint: Option<String>,
    /// `true` khi cấu hình lưu trên web; `false` khi lấy từ biến môi trường.
    pub saved: bool,
    pub enabled: bool,
}

/// Kết quả nút "Thử kết nối".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LlmTest {
    pub ok: bool,
    pub message: String,
}

/// Giá trị trả về của lệnh: phần lớn là `{"id": "..."}`.
pub fn result_id(v: &Value) -> Option<String> {
    v.get("id").and_then(Value::as_str).map(str::to_owned)
}

str_enum!(ExportKind { Text = "text" => "Chữ", Number = "number" => "Số", Date = "date" => "Ngày" });

/// Một bảng dữ liệu đã sắp xếp sẵn để máy chủ dựng thành tệp Excel hoặc PDF.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExportDoc {
    /// Tên tệp, không có phần mở rộng.
    pub file_name: String,
    pub title: String,
    /// Các dòng tóm tắt dưới tiêu đề.
    pub notes: Vec<String>,
    /// Tên cột nhóm trong Excel, ví dụ "Người làm".
    pub group_by: String,
    pub columns: Vec<ExportColumn>,
    pub groups: Vec<ExportGroup>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportColumn {
    pub name: String,
    pub kind: ExportKind,
    /// Độ rộng tương đối giữa các cột.
    pub width: u16,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportGroup {
    pub name: String,
    /// Ghi chú cạnh tên nhóm, ví dụ "xong 3/5".
    pub note: String,
    pub rows: Vec<ExportRow>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExportRow {
    pub cells: Vec<String>,
    /// Thẻ quá hạn, được tô đỏ.
    pub late: bool,
}

// ── Tổ chức (tenant) ────────────────────────────────────────────────

/// Mã của tổ chức gốc: nơi chứa dữ liệu ban đầu, và là nơi quản trị nền tảng tạo tổ chức khác.
pub const ROOT_TENANT: &str = "";

/// Một tổ chức dùng chung nền tảng. Mỗi tổ chức có cơ sở dữ liệu và thư mục tệp riêng.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tenant {
    /// Chữ thường không dấu, số và gạch ngang; dùng trong `/t/<slug>` và tên miền con.
    pub slug: String,
    pub name: String,
    /// Tên miền riêng, ví dụ `viec.congty.vn`; trống nếu không có.
    pub domain: String,
    pub active: bool,
    pub created_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TenantStats {
    pub tenant: Tenant,
    pub users: i64,
    pub boards: i64,
    /// Dung lượng cơ sở dữ liệu và tệp, tính bằng byte.
    pub bytes: i64,
    /// Đường dẫn mở tổ chức này, ví dụ `/t/acme` hoặc `https://viec.congty.vn`.
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewTenant {
    pub slug: String,
    pub name: String,
    pub domain: String,
    pub admin_name: String,
    pub admin_email: String,
}

/// Trả về một lần khi tạo tổ chức: mật khẩu tạm của quản trị viên đầu tiên.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TenantCreated {
    pub tenant: Tenant,
    pub url: String,
    pub admin_email: String,
    pub password: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TenantPatch {
    pub name: String,
    pub domain: String,
    pub active: bool,
}

// ── Nhận diện thương hiệu ───────────────────────────────────────────

str_enum!(TopbarStyle { Surface = "surface" => "Nền sáng", Accent = "accent" => "Màu thương hiệu", Dark = "dark" => "Nền tối" });
str_enum!(Corners { Sharp = "sharp" => "Vuông", Normal = "normal" => "Vừa", Round = "round" => "Tròn" });
str_enum!(ThemeDefault { Auto = "auto" => "Theo thiết bị", Light = "light" => "Sáng", Dark = "dark" => "Tối" });
str_enum!(BrandImage { Logo = "logo" => "Logo", LogoDark = "logo_dark" => "Logo cho nền tối", Login = "login" => "Ảnh nền trang đăng nhập", Home = "home" => "Ảnh nền trang chủ" });

/// Giao diện riêng của một tổ chức.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brand {
    /// Tên hiện cạnh logo và trên thẻ trình duyệt.
    pub name: String,
    /// Màu thương hiệu `#rrggbb`; trống là màu mặc định.
    pub accent: String,
    pub topbar: TopbarStyle,
    pub corners: Corners,
    pub theme: ThemeDefault,
    /// Logo đã có sẵn chữ thì ẩn tên bên cạnh.
    pub hide_name: bool,
    /// Lời chào ở trang đăng nhập.
    pub login_text: String,
    /// Các ảnh đang dùng: (loại, phiên bản đã tải lên hoặc `pic:<mã>` trong thư viện).
    pub images: Vec<(BrandImage, String)>,
}

impl Default for Brand {
    fn default() -> Self {
        Self {
            name: "TNY".into(),
            accent: String::new(),
            topbar: TopbarStyle::Surface,
            corners: Corners::Normal,
            theme: ThemeDefault::Auto,
            hide_name: false,
            login_text: String::new(),
            images: vec![],
        }
    }
}

impl Brand {
    pub fn image(&self, kind: BrandImage) -> Option<String> {
        self.images.iter().find(|i| i.0 == kind).map(|(k, v)| match v.strip_prefix("pic:") {
            Some(key) => format!("/bg/{key}.webp"),
            None => format!("/api/brand/image/{}?v={v}", k.as_str()),
        })
    }
}

/// Thông tin công khai của tổ chức đang mở, tải trước khi đăng nhập.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Site {
    pub brand: Brand,
    pub tenant: String,
    /// Phần thêm vào trước đường dẫn khi chia sẻ liên kết, ví dụ `/t/acme`; trống nếu dùng tên miền riêng.
    pub link_prefix: String,
    /// Tổ chức gốc: quản trị hệ thống ở đây quản lý được các tổ chức khác.
    pub is_root: bool,
}

/// `#rrggbb` hợp lệ.
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].bytes().all(|b| b.is_ascii_hexdigit())
}
