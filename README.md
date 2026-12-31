# TNY

Ứng dụng quản lý công việc nhóm kiểu Trello, viết hoàn toàn bằng Rust. Cả máy chủ, giao diện web và cơ sở dữ liệu nằm trong **một tệp `tny.exe`**; máy chạy không cần cài thêm gì.

## Chạy

```powershell
.\target\release\tny.exe        # mở http://127.0.0.1:8080
```

Người đăng ký đầu tiên là quản trị hệ thống. Sau đó, người khác vào bằng liên kết mời (hoặc bật "Cho phép tự đăng ký" trong trang Quản trị hệ thống).

Cấu hình bằng biến môi trường hoặc tệp `.env` đặt ở thư mục đang chạy; xem [.env.example](.env.example). Dữ liệu nằm trong thư mục `data/` (gồm cả các tổ chức trong `data/tenants/`): muốn sao lưu thì dừng chương trình rồi chép cả thư mục.

Cho người khác trong mạng truy cập: đặt `TNY_ADDR=0.0.0.0:8080` và mở cổng 8080 trên tường lửa. Đưa ra Internet thì phải đặt sau một máy chủ HTTPS (Caddy, nginx…) và đặt `TNY_HTTPS=1`.

## Tính năng

- **Bảng**: danh sách, thẻ, kéo thả, nhãn, thành viên, hạn chót, danh sách việc, bình luận và nhắc tên, tệp đính kèm, ảnh bìa, trường tùy chỉnh, bình chọn, theo dõi, giới hạn số thẻ, lưu trữ, sao chép, bảng mẫu.
- **Sáu chế độ xem**: bảng, danh sách, lịch, dòng thời gian, thống kê, báo cáo. Có lọc, tìm kiếm không dấu và cập nhật thời gian thực.
- **Lưới dữ liệu kiểu Dynamics 365**: ở mọi bảng, bấm tiêu đề cột để sắp xếp và lọc, có ô lọc nhanh phía trên. Chọn nhiều dòng để chuyển, giao, gắn nhãn, đặt hạn hoặc lưu trữ hàng loạt; ẩn hiện cột tùy ý.
- **Thao tác nhanh**: Ctrl+K để tìm và nhảy tới mọi nơi, chuột phải trên thẻ, Ctrl+Z hoàn tác, thu gọn thanh bên và từng danh sách. Bấm `?` để xem các phím tắt.
- **Báo cáo hằng tháng**: trường "Kỳ (tháng)" trên thẻ, tổng hợp theo người, danh sách hoặc nhãn, xuất Excel và PDF, in, chuyển việc chưa xong sang kỳ sau.
- **Đăng nhập một lần (SSO)**: Microsoft 365, Google và mọi nhà cung cấp OpenID Connect.
- **Vai trò**: xem bảng bên dưới.
- **Tự động hóa**: khi thẻ được tạo, chuyển, gắn nhãn, hoàn thành, sắp hoặc đã quá hạn, hay khi bấm nút, thì chạy chuỗi hành động.
- **Trợ lý AI** (Claude): trò chuyện và thao tác trên bảng, viết mô tả, chia nhỏ việc, tóm tắt thẻ, lập cả bảng từ mô tả dự án.
- **MCP**: Claude Code, Cursor, VS Code… đọc và cập nhật bảng qua 20 công cụ.
- Nhập từ Trello (JSON), xuất Excel, PDF, CSV và JSON.

### Vai trò

| Phạm vi | Vai trò | Được làm |
|---|---|---|
| Hệ thống | Quản trị hệ thống | Khóa/mở tài khoản, đặt lại mật khẩu, bật tự đăng ký |
| Không gian | Chủ sở hữu | Toàn quyền, xóa không gian |
| | Quản trị | Mời, gỡ, đổi vai trò; quản trị mọi bảng |
| | Thành viên | Tạo bảng, xem và tham gia bảng không riêng tư |
| | Khách | Chỉ các bảng được thêm vào, và bảng công khai |
| Bảng | Quản trị | Cài đặt, thành viên, trường, tự động hóa |
| | Thành viên | Thêm và sửa danh sách, thẻ |
| | Người xem | Chỉ xem; bình luận nếu bảng cho phép |

## Nhiều tổ chức (multi-tenant)

Mỗi tổ chức có cơ sở dữ liệu, tệp, người dùng, thương hiệu, SSO và mô hình AI riêng. Quản trị hệ thống của **tổ chức gốc** tạo và quản lý chúng ở **Quản trị hệ thống → Tổ chức**; quản trị viên của từng tổ chức tự cấu hình phần của mình.

Có ba cách mở một tổ chức:

| Cách | Cần làm |
|---|---|
| Đường dẫn `https://tny.vidu.vn/t/<mã>` | Không cần gì thêm |
| Tên miền con `https://<mã>.tny.vidu.vn` | Đặt `TNY_BASE_DOMAIN=tny.vidu.vn` và trỏ DNS `*.tny.vidu.vn` về máy chủ |
| Tên miền riêng `https://viec.congty.vn` | Nhập tên miền khi tạo tổ chức và trỏ DNS về máy chủ |

Các tổ chức mở bằng đường dẫn dùng chung một địa chỉ web, nên chỉ hợp với các đơn vị tin cậy nhau. Với khách hàng bên ngoài, hãy dùng tên miền con hoặc tên miền riêng.

Vì lý do an toàn, tổ chức không phải gốc không được trỏ mô hình AI hay SSO vào địa chỉ mạng nội bộ; đặt `TNY_ALLOW_PRIVATE_URLS=1` nếu bạn tin các quản trị viên của họ. Khóa AI trong `.env` chỉ dùng cho tổ chức gốc; đặt `TNY_AI_SHARED=1` để dùng chung. Chưa có giới hạn dung lượng theo tổ chức.

## Thương hiệu

**Quản trị hệ thống → Thương hiệu**: tên, logo (bản sáng và tối), màu, thanh trên, độ bo góc, giao diện mặc định, lời chào, ảnh nền trang đăng nhập và trang chủ. Có sẵn 10 ảnh nền; từng bảng cũng có thể dùng màu hoặc ảnh nền riêng.

## Trợ lý AI

Vào **Quản trị hệ thống → Mô hình AI**, nhập giao thức, Base URL, API key và model, bấm **Thử kết nối** rồi lưu; có hiệu lực ngay. Hỗ trợ Anthropic và mọi dịch vụ tương thích OpenAI (OpenAI, OpenRouter, Gemini, Azure, vLLM, Ollama, LiteLLM…); mô hình cần biết gọi công cụ. Cũng có thể đặt `ANTHROPIC_API_KEY` và `TNY_AI_MODEL` trong `.env`; cấu hình trên web được ưu tiên.

Khóa API và client secret của SSO được lưu không mã hóa trong `data/tny.db`, nên hãy giới hạn người đọc được thư mục `data`.

 AI thao tác với đúng quyền của người đang trò chuyện, và không có công cụ xóa vĩnh viễn, mời người hay đổi vai trò. Nội dung bảng được gửi tới dịch vụ AI bạn cấu hình.

## Đăng nhập một lần (SSO)

Vào **Quản trị hệ thống → Đăng nhập một lần (SSO)**. Với Microsoft 365:

1. Trong [Microsoft Entra](https://entra.microsoft.com) mở *App registrations → New registration*, chọn tài khoản trong tổ chức của bạn, thêm Redirect URI loại **Web** là địa chỉ mà trang cấu hình hiển thị (`https://<địa chỉ TNY>/api/auth/sso/callback`).
2. Trong *Certificates & secrets* tạo Client secret, chép cột **Value**.
3. Chép *Application (client) ID* và *Directory (tenant) ID* ở trang Overview vào TNY, nhập tên miền email được phép, bấm **Kiểm tra nhà cung cấp** rồi lưu.

Microsoft và Google chỉ nhận Redirect URI `https://`, trừ `http://localhost`. Khi bật "Chỉ cho đăng nhập bằng SSO", quản trị hệ thống vẫn vào được bằng mật khẩu để phòng sự cố.

## MCP và REST API

Vào **Cài đặt → Kết nối MCP và API** để tạo token và chép cấu hình. Ví dụ:

```powershell
claude mcp add --transport http tny http://127.0.0.1:8080/mcp --header "Authorization: Bearer tny_..."
```

REST API dùng cùng token. Đọc bằng `GET /api/home`, `/api/boards/{id}`, `/api/cards/{id}`, `/api/search?q=`, `/api/mine`. Mọi thao tác ghi đều gửi tới một địa chỉ:

```bash
curl http://127.0.0.1:8080/api/cmd -H "Authorization: Bearer tny_..." -H "Content-Type: application/json" \
  -d '{"cmd":"create_card","list_id":"...","title":"Viết báo cáo","description":""}'
```

Danh sách lệnh đầy đủ: [crates/shared/src/cmd.rs](crates/shared/src/cmd.rs).

## Phát triển

```powershell
.\build.ps1          # bản phát hành
.\build.ps1 -Dev     # bản gỡ lỗi
cargo test -p tny    # kiểm thử máy chủ
```

Cần Rust và Dioxus CLI 0.7.12. Nếu mạng công ty kiểm tra TLS, `dx` có thể không tải được công cụ phụ; khi đó tải bằng trình duyệt hoặc npm rồi đặt vào `~/.dx/tools/esbuild-0.27.3/esbuild.exe` và `~/.dx/tools/binaryen-129/bin/wasm-opt.exe`.

| Thư mục | Nội dung |
|---|---|
| `crates/shared` | Kiểu dữ liệu và tập lệnh dùng chung |
| `crates/server` | Axum, SQLite, phân quyền (`perm.rs`), lệnh (`ops.rs`), AI (`ai.rs`), MCP (`mcp.rs`) |
| `crates/web` | Giao diện Dioxus (WebAssembly) |

## Thành phần mã nguồn mở

[Dioxus](https://github.com/DioxusLabs/dioxus) và [Dioxus Components](https://github.com/DioxusLabs/components) (MIT/Apache-2.0), biểu tượng Lucide (ISC), phông Be Vietnam Pro (SIL OFL 1.1), Axum, SQLite, rmcp, openidconnect, rust_xlsxwriter, krilla.

## Giấy phép

[MIT](LICENSE). Phông chữ và thư viện đi kèm giữ giấy phép riêng của chúng.
