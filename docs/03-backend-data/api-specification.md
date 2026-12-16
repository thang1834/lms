# Đặc Tả API (REST API Specification)

> **Dự án:** LMS Center Platform (Hệ thống Quản lý Học tập, Giảng viên & Vận hành Đào tạo Đa hình thức)  
> **Tài liệu:** `docs/03-backend-data/api-specification.md`  
> **Phiên bản:** 3.1.0 (Đồng bộ 16/12/2026: bổ sung 18 endpoint xác thực/tài khoản, tổng danh mục 148 endpoint; quy tắc triển khai backend ở [`backend-rules.md`](../03-backend-data/backend-rules.md))  
> **Trạng thái:** Tài liệu thiết kế đích, repo chưa có code. Kế hoạch triển khai ở [Project](https://github.com/users/thang1834/projects/12) và các issue của repo (epic/giai đoạn #1–#15, tính năng bổ sung có issue riêng). Khi đã có code, **OpenAPI sinh từ code bằng `utoipa` là nguồn sự thật cuối** cho hợp đồng API; file này giữ vai trò quy ước + danh mục endpoint dự kiến phía tài liệu.

---

## 1. Quy Ước API

### 1.1 Nền tảng và phạm vi

- Backend **Rust (Axum + Tokio + sqlx + PostgreSQL)** theo ADR-0008; một API duy nhất phục vụ Web (Nuxt 4), Desktop (Tauri 2) và Mobile (Tauri 2 iOS/Android, dự phòng Capacitor) theo ADR-0009.
- Base path: `/api/v1`. WebSocket (live cockpit, whiteboard, poll) dùng cùng tiền tố, xác thực bằng access token.
- Mọi định danh trong API (path, trường JSON) viết **tiếng Anh**: path `kebab-case`, trường JSON `camelCase`, mã lỗi `SCREAMING_SNAKE_CASE`. Chuỗi hiển thị cho người dùng do frontend dịch (tiếng Việt/i18n), backend không trả câu thông báo hiển thị sẵn ngoại trừ dữ liệu nghiệp vụ.

### 1.2 Envelope phản hồi

Mọi phản hồi JSON dùng một envelope thống nhất:

```json
{
  "data": {},
  "meta": { "page": 1, "perPage": 20, "total": 95, "totalPages": 5 },
  "error": null
}
```

- Thành công: `data` chứa kết quả, `error` là `null`; `meta` chỉ xuất hiện ở danh sách phân trang.
- Thất bại: `data` là `null`, `error` gồm `code` (mã lỗi tiếng Anh, ví dụ `STUDENT_NOT_FOUND`, `ROOM_CONFLICT`, `INVALID_CREDENTIALS`), `message` (mô tả kỹ thuật ngắn bằng tiếng Anh phục vụ debug/log) và `details` tuỳ chọn (ví dụ lỗi từng trường khi validate).
- HTTP status dùng đúng ngữ nghĩa: `200/201` thành công, `400` dữ liệu không hợp lệ, `401` chưa xác thực/hết phiên, `403` không đủ quyền, `404` không tìm thấy, `409` xung đột trạng thái (trùng phòng, trùng lịch, đơn đã xử lý), `422` vi phạm quy tắc nghiệp vụ, `429` quá giới hạn tần suất, `500` lỗi máy chủ (không lộ chi tiết nội bộ).
- **Mã truy vết (đã triển khai GĐ1):** mọi phản hồi — kể cả lỗi và đường dẫn không tồn tại (`404 RESOURCE_NOT_FOUND`, sai method `405 METHOD_NOT_ALLOWED`, đều dùng envelope trên) — mang header `X-Request-Id`; client có thể tự gửi `X-Request-Id` (1–64 ký tự `[A-Za-z0-9_-]`, sai định dạng thì máy chủ thay bằng mã mới, không phản chiếu nguyên văn) để một báo cáo của người dùng, log client và log máy chủ cùng chỉ một yêu cầu, và `error.requestId` luôn khớp header đó. Phản hồi API kèm header bảo mật nền `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, `Content-Security-Policy: frame-ancestors 'none'`; log máy chủ ghi một dòng cấu trúc mỗi yêu cầu (mã truy vết, method, path, status, độ trễ) — không ghi query string, header hay body.
- **CORS (đã triển khai GĐ1):** chỉ origin nằm trong allowlist cấu hình `CORS_ALLOWED_ORIGINS` (origin chính xác `scheme://host[:port]`, phân tách bằng dấu phẩy; cấm `*`, path, query và thông tin đăng nhập — sai định dạng backend không khởi động; không đặt biến = không cho trình duyệt đọc chéo origin, gọi cùng origin và app native không bị ảnh hưởng) mới đọc được phản hồi chéo origin: máy chủ trả `Access-Control-Allow-Origin` khớp chính xác origin đó, `Access-Control-Expose-Headers: x-request-id, retry-after`, `Vary: Origin`; preflight hợp lệ (method GET/POST/PUT/PATCH/DELETE/OPTIONS, header `authorization`/`content-type`/`x-request-id`/`idempotency-key`) trả `204` kèm max-age 600 giây. Origin/method/header ngoài allowlist không nhận header CORS nào. Không phát `Access-Control-Allow-Credentials` vì API xác thực bằng Bearer token, không dựa cookie.
- **Giới hạn tần suất auth (đã triển khai GĐ1):** `POST /api/v1/auth/login`, `/forgot-password`, `/reset-password`, `/activate`, `/refresh`, `/two-factor/verify` bị giới hạn theo IP peer thật của kết nối + từng endpoint trong cửa sổ cố định (mặc định 30 yêu cầu/60 giây, cấu hình `AUTH_RATE_LIMIT_MAX_REQUESTS`/`AUTH_RATE_LIMIT_WINDOW_SECONDS`); vượt ngưỡng trả `429 RATE_LIMIT_EXCEEDED` kèm header `Retry-After` và `error.details.retryAfterSeconds`, thông điệp không lộ ngưỡng nội bộ, phản hồi vẫn mang `X-Request-Id` và header bảo mật nền. Preflight CORS không bị đếm, endpoint ngoài nhóm nhạy cảm (ví dụ `/health`, `GET /api/v1/settings/website`) không bị giới hạn này. Máy chủ không tin `X-Forwarded-For` khi chưa có cấu hình trusted proxy nên header giả không tăng được hạn mức; bộ đếm trong bộ nhớ tiến trình chỉ đúng khi chạy một bản sao backend (nhiều bản sao cần bộ đếm dùng chung PostgreSQL/Redis). Riêng `forgot-password`, giới hạn theo IP + endpoint trả `429` chung cho mọi email nên không lộ tài khoản tồn tại, bổ sung cho `204` chung của handler và khóa đăng nhập theo email + `centerSlug`.
- **Metric vận hành (đã triển khai GĐ1):** `GET /metrics` ngoài tiền tố `/api/v1` trả số liệu RED dạng text Prometheus (`http_server_requests_total`, histogram `http_server_request_duration_seconds` theo method/route template/status, gauge request đang xử lý, `lms_db_pool_connections`, `lms_build_info`) cho scraper nội bộ, không dùng envelope JSON. Endpoint tắt mặc định: chỉ mở khi cấu hình `METRICS_TOKEN` (≥16 ký tự) và yêu cầu `Authorization: Bearer <token>`; thiếu/sai token trả `401 AUTHENTICATION_REQUIRED`, không cấu hình token trả `404 RESOURCE_NOT_FOUND` như route lạ. Nhãn route luôn là mẫu path của router (không chứa id/dữ liệu cá nhân), route lạ gom nhãn `unmatched`, lượt scrape không tự đếm. Chi tiết ở [quan trắc và SLO](../06-operations-customers/observability-and-slo.md) mục 3.
- **OpenAPI sinh từ code (đã triển khai GĐ1):** tài liệu OpenAPI 3.1 sinh bằng `utoipa` 5 từ chính handler/DTO (`backend/src/openapi.rs`) là nguồn sự thật cuối cho hợp đồng của các endpoint đã triển khai — hiện phủ `/health`, `/ready`, toàn bộ 18 endpoint auth (gồm xác thực hai lớp TOTP và lịch sử đăng nhập), 11 endpoint admin tài khoản/phiên/nhật ký/liên kết phụ huynh–học viên, 2 endpoint cấu hình website, 6 endpoint quản trị nền tảng (gói dịch vụ/trung tâm) 11 endpoint cơ sở/phòng học (gồm kiểm tra xung đột phòng), 10 endpoint môn học/khoá học 11 endpoint lớp học/lịch buổi học, 4 endpoint ghi danh học viên vào lớp và 4 endpoint điểm danh/đánh giá buổi học, 4 endpoint chấm công giáo viên/TA, 2 endpoint điểm danh QR, 3 endpoint phụ huynh xem điểm danh con + cảnh báo vắng/muộn, 8 endpoint bài tập/nộp bài/chấm điểm/sổ điểm và 9 endpoint hỏi đáp lớp học (105 operation gồm health/ready); endpoint của giai đoạn sau vào tài liệu trong cùng PR triển khai. Mỗi operation khai báo mô tả, body/params, envelope thành công/lỗi (`ErrorEnvelope` + mã lỗi ổn định) và quyền `resource:action` với endpoint admin; endpoint cần đăng nhập gắn scheme `bearer_auth` (JWT). Phục vụ tại `GET /api/v1/openapi.json` nhưng **tắt mặc định**: chỉ mở khi cấu hình `OPENAPI_ENABLED=true` (dev/staging bật, production tắt trừ khi chủ dự án quyết định tường minh theo [quy tắc bảo mật](../04-security-privacy/security-rules.md) mục 7); tắt thì trả `404 RESOURCE_NOT_FOUND` như route lạ, giá trị cấu hình sai định dạng backend không khởi động. Tài liệu chỉ chứa schema, không chứa secret hay thông tin đăng nhập mẫu. Client TypeScript `packages/api-client` sinh từ tài liệu này ở lát cắt frontend.
- **Timeout cứng cho mỗi request (đã triển khai GĐ1):** handler không trả lời trong `REQUEST_TIMEOUT_SECONDS` (mặc định 30 giây, khoảng 1–300, sai khoảng backend không khởi động) bị huỷ, client nhận `504 REQUEST_TIMEOUT` theo envelope thống nhất kèm `X-Request-Id` và header bảo mật nền; transaction chưa commit bị rollback, thao tác ghi đã commit trước mốc timeout vẫn giữ nguyên nên client phải kiểm tra trạng thái trước khi thử lại thao tác ghi. Timeout cũng giới hạn thời gian tắt êm chờ các request đang chạy. Chi tiết ở [quan trắc và SLO](../06-operations-customers/observability-and-slo.md) mục 5.1.

### 1.3 Phân trang, lọc, sắp xếp

- Tham số truy vấn: `page` (từ 1), `perPage` (mặc định 20, chọn 20/50/100, tối đa 100; khớp mặc định bảng dữ liệu ở [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md) mục 3), `search`, bộ lọc theo domain và `sort` (ví dụ `sort=-createdAt`).
- Phản hồi danh sách luôn kèm `meta` như trên; thứ tự mặc định ổn định (theo thời gian tạo giảm dần hoặc theo quy ước của domain) để phân trang không nhảy bản ghi.

### 1.4 Xác thực và phân quyền

- Đăng nhập trả **JWT access token ngắn hạn** + **refresh token rotation**; refresh token thu hồi được theo thiết bị, desktop/mobile lưu token ở kho bảo mật hệ điều hành.
- Mọi endpoint (trừ đăng ký/đăng nhập/kích hoạt/quên–đặt lại mật khẩu, cấu hình website công khai, xác minh chứng chỉ) yêu cầu `Authorization: Bearer <access-token>`.
- Phân quyền **Dynamic RBAC** theo ADR-0002: mỗi endpoint gắn một permission dạng `resource:action` (ví dụ `attendance:create`, `payroll:approve`); 8 vai trò `SUPER_ADMIN`, `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`, `TEACHER`, `TA`, `EXAMINER`, `STUDENT`, `PARENT`. Kiểm tra quyền ở backend cho từng yêu cầu, đồng thời kiểm tra phạm vi dữ liệu (chống IDOR: phụ huynh chỉ xem được con mình, giảng viên chỉ lớp mình phụ trách...).

### 1.5 Idempotency và webhook

- Webhook thanh toán (`POST /api/v1/webhooks/payment`): xác thực chữ ký nhà cung cấp, xử lý **idempotent** theo mã giao dịch (gửi lại không kích hoạt ghi danh hai lần), ghi nhật ký giao dịch không sửa/xoá cứng, đối soát được đơn treo/sai nội dung chuyển khoản.
- Các thao tác tạo đơn/thanh toán phía client gửi kèm `Idempotency-Key` để bấm hai lần không tạo hai đơn.
- Tiền tệ là số nguyên VND (hoặc decimal khi cần), không dùng float trong JSON.

### 1.6 Versioning và tương thích app cũ

- Thay đổi tương thích ngược (thêm trường tuỳ chọn, thêm endpoint) đi thẳng vào `/api/v1`. Thay đổi phá vỡ tương thích phải qua version mới (`/api/v2`) hoặc lộ trình deprecation có thời hạn công bố, vì app desktop/mobile đã cài không cập nhật đồng loạt như web.
- Backend công bố phiên bản app tối thiểu được hỗ trợ; app quá cũ nhận mã lỗi `APP_VERSION_TOO_OLD` để hiển thị yêu cầu cập nhật.
- Client TypeScript trong `packages/api-client` sinh tự động từ OpenAPI (`utoipa`), không viết tay.

---

## 2. Danh Mục Endpoint Dự Kiến (148 endpoint)

Danh mục gồm 69 endpoint trích từ đặc tả cũ (giữ method/path làm điểm khởi đầu thiết kế) cộng 18 endpoint xác thực/tài khoản bổ sung ngày 16/12/2026 (đăng ký, OTP, kích hoạt, quên/đặt lại/đổi mật khẩu, làm mới/đăng xuất phiên, hồ sơ cá nhân, tạo học viên và tạo hàng loạt theo lớp). Đây **không phải** danh sách đầy đủ của hệ thống đích: mỗi issue giai đoạn (GĐ1–GĐ9, App) sẽ bổ sung endpoint của domain mình (ví dụ CRUD khoá học/lớp học đầy đủ, ghi danh, sổ điểm, hợp đồng) và cập nhật OpenAPI khi code. Con số thật hiện tại là **148 endpoint** (139 endpoint trước cộng 9 endpoint hỏi đáp lớp học GĐ4 mục 2.26; trước đó nhóm assignment 8 endpoint thay 4 dự kiến cũ và nhóm attendance bổ sung 3 endpoint phụ huynh/cảnh báo) trong 26 nhóm domain, thay cho con số "105+" ghi ở tài liệu cũ. Danh mục này đồng bộ với view API của [GitHub Project #12](https://github.com/users/thang1834/projects/12).

### 2.1 Xác Thực & Người Dùng (`auth`) — 18 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/auth/login` | Đăng nhập hệ thống |
| `POST` | `/api/v1/auth/register` | Đăng ký tài khoản học viên/phụ huynh, chờ xác thực |
| `POST` | `/api/v1/auth/verify-otp` | Xác thực OTP email/SĐT khi đăng ký hoặc đổi liên hệ |
| `POST` | `/api/v1/auth/activate` | Kích hoạt tài khoản bằng mã mời và đặt mật khẩu lần đầu |
| `POST` | `/api/v1/auth/forgot-password` | Gửi mã đặt lại mật khẩu qua email/SĐT/Zalo |
| `POST` | `/api/v1/auth/reset-password` | Đặt lại mật khẩu bằng mã, thu hồi các phiên cũ |
| `POST` | `/api/v1/auth/change-password` | Người dùng đã đăng nhập tự đổi mật khẩu |
| `POST` | `/api/v1/auth/refresh` | Xoay refresh token và cấp access token mới |
| `POST` | `/api/v1/auth/logout` | Đăng xuất và thu hồi phiên của thiết bị hiện tại |
| `GET` | `/api/v1/auth/me` | Hồ sơ, vai trò và quyền của người dùng hiện tại |
| `PUT` | `/api/v1/auth/me` | Cập nhật hồ sơ cá nhân |
| `GET` | `/api/v1/auth/sessions` | Danh sách phiên/thiết bị đăng nhập của chính mình |
| `DELETE` | `/api/v1/auth/sessions/{id}` | Thu hồi một phiên/thiết bị đăng nhập |
| `GET` | `/api/v1/auth/login-history` | Lịch sử đăng nhập của chính mình (thành công/thất bại/khoá/2FA sai) |
| `POST` | `/api/v1/auth/two-factor/setup` | Bắt đầu bật xác thực hai lớp TOTP (xác thực lại mật khẩu, trả secret/URI một lần) |
| `POST` | `/api/v1/auth/two-factor/confirm` | Xác nhận mã TOTP đầu tiên để kích hoạt xác thực hai lớp |
| `POST` | `/api/v1/auth/two-factor/disable` | Tắt xác thực hai lớp (mật khẩu hiện tại + mã TOTP) |
| `POST` | `/api/v1/auth/two-factor/verify` | Bước hai đăng nhập: mã TOTP kèm challenge token để nhận phiên |

Đã triển khai (GĐ1): đủ 18 endpoint nhóm auth — `register`, `verify-otp`, `login`, `activate`, `forgot-password`, `reset-password`, `refresh`, `logout`, `GET me`, `PUT me`, `change-password`, `GET sessions`, `DELETE sessions/{id}`, `GET login-history`, `two-factor/setup`, `two-factor/confirm`, `two-factor/disable`, `two-factor/verify` (kênh gửi mã email/Zalo vẫn chờ nối, xem ghi chú mã một lần bên dưới). Đăng nhập nhận `{ email, password, deviceType: "mobile" | "tablet" | "pc", centerSlug? }` — `centerSlug` tuỳ chọn khi vận hành một trung tâm, bắt buộc trên thực tế khi cùng email tồn tại ở nhiều trung tâm (thiếu nó, đăng nhập mơ hồ bị từ chối như sai mật khẩu, không đoán trung tâm). Trả về envelope `data: { accessToken, refreshToken, tokenType: "Bearer", expiresIn, user: { id, email, fullName, centerId, roles, mustChangePassword, twoFactorEnabled } }`; access token JWT HS256 mặc định 15 phút, refresh token xoay vòng (dùng lại token cũ bị coi là chiếm phiên: thu hồi mọi phiên của người dùng), mỗi loại thiết bị tối đa một phiên đồng thời. `logout` thu hồi phiên phía máy chủ và trả `204`. `PUT me` hiện chỉ sửa `fullName` (2–100 ký tự, phải có chữ cái; đổi email đi qua luồng OTP riêng). `change-password` nhận `{ currentPassword, newPassword }`: sai mật khẩu hiện tại trả `CURRENT_PASSWORD_INCORRECT` (400), mật khẩu mới yếu/trùng mật khẩu cũ trả `PASSWORD_TOO_WEAK` (422, tối thiểu 8 ký tự, chặn mật khẩu phổ biến/trùng email/tên); đổi xong thu hồi **mọi** phiên kể cả thiết bị hiện tại, trả `204`, phải đăng nhập lại. `DELETE sessions/{id}` chỉ thu hồi phiên của chính mình, phiên của người khác/không tồn tại cùng trả `SESSION_NOT_FOUND` (404), thu hồi lại phiên đã thu hồi vẫn `204`. `GET sessions` liệt kê phiên của chính người gọi (mới nhất trước, phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`; mỗi phiên có `deviceType`, trạng thái `active`/`expired`/`revoked` do máy chủ suy ra, `current: true` cho phiên của access token đang dùng để client ghi "thiết bị này", không trả băm refresh token; được xem cả khi đang bị buộc đổi mật khẩu tạm, như xem hồ sơ và thu hồi phiên). `GET login-history` liệt kê lịch sử đăng nhập của chính người gọi từ `audit_logs` (mới nhất trước, phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`; chỉ các hành động `auth.login`/`auth.login_failed`/`auth.login_locked`/`auth.two_factor_failed` của chính tài khoản, mỗi dòng có `action`, `outcome` do máy chủ suy ra (`success`/`failed`/`locked`/`two_factor_failed`) và `createdAt`, không trả `metadata`/`entityId` của audit; chỉ số migration `0012_login_history_index` phục vụ truy vấn theo người thực hiện + hành động; được xem cả khi đang bị buộc đổi mật khẩu tạm như `GET sessions` để chủ tài khoản kiểm tra truy cập lạ trước). Đăng nhập sai nhiều lần bị khóa tạm thời theo email + `centerSlug` đã thử (kể cả email không tồn tại, để không dò được tài khoản): mặc định 5 lần sai khóa 15 phút (`LOGIN_MAX_FAILED_ATTEMPTS`/`LOGIN_LOCKOUT_MINUTES`), lần chạm ngưỡng vẫn trả `INVALID_CREDENTIALS`, các lần sau trong thời gian khóa trả `ACCOUNT_LOCKED` (429) kèm header `Retry-After` và `error.details.retryAfterSeconds`; mật khẩu đúng xóa bộ đếm, lần thử trong lúc khóa không kéo dài khóa. `activate` nhận `{ code, newPassword }`: mã mời một lần do admin cấp (xem `POST /admin/users/{id}/invite` mục 2.14), chủ tài khoản tự đặt mật khẩu đầu tiên theo chính sách chung và khác mật khẩu hiện tại; mã sai/hết hạn/đã dùng/bị thu hồi và tài khoản bị khóa cùng trả `ACTIVATION_CODE_INVALID` (400), mật khẩu yếu trả `PASSWORD_TOO_WEAK` (422) và không tiêu mã; kích hoạt thành công trả `204`, tiêu mã nguyên tử cùng transaction đặt mật khẩu, xoá cờ buộc đổi, thu hồi mọi phiên và xoá bộ đếm khoá đăng nhập, audit `auth.account_activated`. `forgot-password` nhận `{ email, centerSlug? }` (quy tắc `centerSlug` như đăng nhập) và luôn trả `204` chung cho mọi trường hợp — email không tồn tại, mơ hồ nhiều trung tâm, tài khoản bị khóa hay bị giới hạn tần suất đều không phân biệt được, không lộ tài khoản tồn tại; chỉ đúng một tài khoản đang hoạt động khớp mới được cấp mã đặt lại một lần hạn 30 phút (cấp mới thu hồi mọi mã chưa dùng trước đó nên tối đa một mã còn hiệu lực, chỉ lưu băm có pepper gắn mục đích `password-reset`, migration `0008_password_reset_codes`), giới hạn cấp mã theo tài khoản (tối thiểu 60 giây/lần, tối đa 5 mã/giờ) áp dụng im lặng — không trả `429` riêng vì sẽ lộ tài khoản tồn tại — và audit `auth.password_reset_requested`. Mã gốc không bao giờ trả trong response công khai (trả mã là trao tài khoản cho bất kỳ người gọi nào) và không ghi log/audit; kênh gửi mã qua email/Zalo OA (ADR-0011) chưa nối nên hiện mã chưa tới được chủ tài khoản — vòng đời mã (cấp, băm, hết hạn, dùng một lần, thu hồi) đã hoàn chỉnh với điểm nối kênh gửi tách riêng trong code, trong lúc chờ kênh, chủ tài khoản dùng luồng admin đặt lại/cấp mã kích hoạt. `reset-password` nhận `{ code, newPassword }`: mã sai/hết hạn/đã dùng/bị thu hồi và tài khoản bị khóa cùng trả `PASSWORD_RESET_CODE_INVALID` (400), mật khẩu yếu/trùng mật khẩu hiện tại trả `PASSWORD_TOO_WEAK` (422) và không tiêu mã; thành công trả `204`, tiêu mã nguyên tử cùng transaction đặt mật khẩu, xoá cờ buộc đổi, thu hồi mọi phiên cùng mọi mã một lần còn chờ (mã đặt lại khác và mã kích hoạt), xoá bộ đếm khoá đăng nhập, audit `auth.password_reset`. Kích hoạt thành công cũng thu hồi mã đặt lại còn chờ, để không còn đường song song đặt mật khẩu. `register` nhận `{ email, fullName, password, role?, centerSlug? }`: học viên/phụ huynh tự đăng ký và tự đặt mật khẩu ngay khi đăng ký (chính sách mật khẩu chung), `role` chỉ nhận `student` (mặc định) hoặc `parent` — vai trò nhân sự do admin cấp, giá trị khác trả `VALIDATION_FAILED`, trường ngoài allowlist (`status`, `centerId`, danh sách vai trò) bị bỏ qua; `centerSlug` theo quy tắc đăng nhập nhưng đăng ký phải vào đúng một trung tâm (không slug khi có nhiều trung tâm, hoặc slug lạ, trả `VALIDATION_FAILED` — slug trung tâm là định danh công khai như ở cấu hình website; tài khoản tự đăng ký không bao giờ là tài khoản cấp nền tảng). Tài khoản tạo ở trạng thái `pending_verification` với đúng một vai trò `STUDENT`/`PARENT`: chưa đăng nhập được (mật khẩu đúng vẫn trả `ACCOUNT_INACTIVE` 403, mật khẩu sai vẫn `INVALID_CREDENTIALS`), quên mật khẩu/mã mời cũng chỉ phục vụ tài khoản `active`. Phản hồi luôn là `204` chung cho tài khoản vừa tạo, email đã chờ xác thực (đăng ký lại là đường gửi lại OTP, cấp mới thu hồi mã cũ, giới hạn cấp mã im lặng tối thiểu 60 giây/lần và tối đa 5 mã/giờ như mã đặt lại, không sửa tên/mật khẩu đã lưu — người gọi chưa xác thực không được đổi mật khẩu của tài khoản đang chờ rồi chờ chủ email xác thực hộ) và email đã tồn tại đang hoạt động/bị khóa, để không dò được tài khoản tồn tại như `forgot-password`; chỉ lỗi hình thức dữ liệu mới trả riêng (`INVALID_EMAIL_FORMAT`, `VALIDATION_FAILED`, `PASSWORD_TOO_WEAK`). OTP đăng ký gồm 6 số (quy tắc validation dùng chung), hạn 10 phút — ngắn hơn mã đặt lại vì entropy thấp — chỉ lưu băm có pepper gắn mục đích + tài khoản (migration `0010_registration_otp_codes`), mã gốc không trả trong response/không ghi log/audit, chờ nối kênh email/Zalo OA như mã đặt lại; audit `auth.registered` (cấp lại: `auth.registration_otp_resent`). `verify-otp` nhận `{ email, code, centerSlug? }` (`code` nhận cả bí danh `otp`): mã sai/hết hạn/đã dùng/bị thu hồi, email không tồn tại/mơ hồ nhiều trung tâm và tài khoản không ở trạng thái chờ xác thực cùng trả `OTP_INVALID` (400) chung; đoán sai được đếm nguyên tử trên mã đang hiệu lực, đủ 5 lần mã bị thu hồi (giới hạn thử thực thi bằng thu hồi mã, không trả mã lỗi riêng để tránh xác nhận tài khoản đang chờ tồn tại — client hướng dẫn đăng ký lại để nhận mã mới). Xác thực thành công trả `204`: tiêu mã nguyên tử cùng transaction chuyển tài khoản sang `active`, xoá cờ buộc đổi mật khẩu, thu hồi mọi mã một lần còn chờ (OTP/mã đặt lại/mã mời) và xoá bộ đếm khoá đăng nhập, audit `auth.otp_verified`; sau đó đăng nhập bằng mật khẩu đã đặt khi đăng ký. Đổi email liên hệ của tài khoản đang hoạt động qua `verify-otp` thuộc lát cắt hồ sơ sau, hiện endpoint chỉ phục vụ xác thực đăng ký. Cả `register` và `verify-otp` nằm trong nhóm giới hạn tần suất auth nhạy cảm theo IP + endpoint như `login`/`forgot-password`. Xác thực hai lớp TOTP (tính năng 40, migration `0011_two_factor_totp`): `POST /auth/two-factor/setup` yêu cầu đã đăng nhập + xác thực lại mật khẩu hiện tại (`CURRENT_PASSWORD_INCORRECT` khi sai, tài khoản đang buộc đổi mật khẩu tạm bị chặn như các thao tác nhạy cảm khác), sinh secret 160 bit lưu dạng mã hoá AES-256-GCM bằng khoá `TOTP_ENCRYPTION_KEY` (64 ký tự hex, thiếu/sai định dạng backend không khởi động; gắn `user_id` làm dữ liệu xác thực kèm theo nên bản mã chép sang tài khoản khác không giải được) ở trạng thái chờ, trả đúng một lần `{ secret, otpauthUri, digits: 6, periodSeconds: 30 }` cho chủ tài khoản quét vào ứng dụng xác thực — secret/mã không ghi log/audit; gọi lại setup khi chưa xác nhận thì thay secret chờ, đã bật rồi trả `409 TWO_FACTOR_ALREADY_ENABLED` (phải tắt trước, phiên bị chiếm không tự đổi được yếu tố thứ hai). `POST /auth/two-factor/confirm` nhận `{ code }` 6 số (HMAC-SHA1, chu kỳ 30 giây, chấp nhận lệch một chu kỳ), đúng mới kích hoạt, ghi lại chu kỳ mã đã dùng để mã xác nhận không phát lại được ở đăng nhập, thu hồi mọi phiên thiết bị khác và audit `auth.two_factor_enabled`; sai trả `TWO_FACTOR_INVALID` chung. Đăng nhập tài khoản đã bật 2FA: mật khẩu đúng **không** cấp phiên/token mà trả `401 TWO_FACTOR_REQUIRED` kèm `error.details.challengeToken` (mã một lần hạn 5 phút, chỉ lưu băm có pepper gắn mục đích, cấp mới thu hồi challenge cũ, loại thiết bị chốt từ bước mật khẩu) và `expiresInSeconds`; `POST /auth/two-factor/verify` nhận `{ challengeToken, code }`, đúng mã mới cấp cặp token/phiên theo đúng quy tắc một phiên/loại thiết bị như đăng nhập thường, tiêu challenge nguyên tử, ghi chu kỳ mã đã dùng có điều kiện tăng dần nên mã đã dùng không phát lại được trong cửa sổ lệch giờ; đoán sai đếm nguyên tử trên challenge, đủ 5 lần thì thu hồi challenge, mọi dạng sai/hết hạn/phát lại cùng trả `TWO_FACTOR_INVALID` (400), audit `auth.two_factor_verified`/`auth.two_factor_failed`; endpoint này nằm trong nhóm giới hạn tần suất auth nhạy cảm theo IP + endpoint. `POST /auth/two-factor/disable` yêu cầu mật khẩu hiện tại + mã TOTP hiện tại, thành công xoá secret, thu hồi challenge đang chờ và phiên thiết bị khác, audit `auth.two_factor_disabled`. `GET /auth/me` và phản hồi token trả `user.twoFactorEnabled`. Chưa có mã khôi phục dùng một lần và quản trị đặt lại 2FA cho người khác (quy tắc bảo mật mục 3.3) — thuộc lát cắt sau; chính sách bắt buộc 2FA theo vai trò (SUPER_ADMIN/ACADEMIC_MANAGER) chưa ép ở đăng nhập trong lát cắt này, hiện là tự nguyện bật. Trung tâm bị quản trị nền tảng khóa (`centers.status = locked`, mục 2.24): mật khẩu đúng vẫn bị từ chối `403 CENTER_LOCKED` (mật khẩu sai vẫn `INVALID_CREDENTIALS` chung, không lộ trạng thái trung tâm), phiên đang sống của mọi tài khoản thuộc trung tâm bị thu hồi ngay khi khóa.

### 2.2 Khóa Học, Xếp Lớp & Lịch Học Linh Hoạt (`class`) — 14 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/classes` | Danh sách lớp học của trung tâm |
| `POST` | `/api/v1/classes` | Mở lớp học với quy tắc lịch lặp lại (Recurrence) & Trợ giảng tùy chọn |
| `GET` | `/api/v1/classes/{id}` | Chi tiết một lớp học |
| `PUT` | `/api/v1/classes/{id}` | Sửa lớp học (từng phần, mã không đổi) |
| `DELETE` | `/api/v1/classes/{id}` | Xoá mềm lớp học (chặn khi còn buổi học) |
| `GET` | `/api/v1/classes/{id}/sessions` | Danh sách buổi học của lớp |
| `POST` | `/api/v1/classes/{id}/sessions` | Thêm một buổi học (chống trùng phòng/giáo viên) |
| `POST` | `/api/v1/classes/{id}/sessions/generate` | Sinh lịch học lặp theo tuần (toàn bộ hoặc không) |
| `PUT` | `/api/v1/sessions/{id}` | Sửa buổi học (từng phần, chống trùng) |
| `PUT` | `/api/v1/sessions/{id}/reschedule` | Dời lịch học & phân công giáo viên dạy thay |
| `DELETE` | `/api/v1/sessions/{id}` | Xoá mềm buổi học |
| `GET` | `/api/v1/classes/{id}/students` | Danh sách ghi danh của lớp kèm sĩ số hiện tại/sức chứa |
| `POST` | `/api/v1/classes/{id}/students` | Ghi danh học viên đã có vào lớp (kiểm sĩ số, trùng ghi danh) |
| `DELETE` | `/api/v1/classes/{id}/students/{studentId}` | Rút ghi danh học viên khỏi lớp (xoá mềm, giải phóng chỗ) |

Đã triển khai (GĐ3, issue #6, migration `0016_classes_sessions`): đủ 11 endpoint ở trên cộng `GET /rooms/conflicts` mục 2.15. Lớp gắn khoá học + cơ sở cùng trung tâm (khoá ngoại tổ hợp chặn chéo tenant), mã duy nhất giữa bản ghi chưa xoá, sĩ số 1–500, ngày khai giảng/kết thúc, trạng thái `planned`/`ongoing`/`completed`/`cancelled`, giáo viên/trợ giảng phải là tài khoản đang hoạt động cùng trung tâm giữ đúng vai trò TEACHER/TA; xoá lớp còn buổi bị chặn `409 CLASS_HAS_SESSIONS`. Buổi học gắn phòng (tuỳ chọn, học trực tuyến không phòng), giáo viên/trợ giảng mặc định theo lớp, khung giờ ISO 8601 có offset dài 15 phút–12 giờ, trạng thái `scheduled`/`completed`/`cancelled`, chủ đề tuỳ chọn. **Chống trùng:** buổi chưa huỷ không được giao thời gian với buổi chưa huỷ khác cùng phòng hoặc cùng giáo viên/trợ giảng ở bất kỳ vai trò nào (buổi nối tiếp sát giờ không xung đột); kiểm tra trong transaction có khoá tư vấn theo trung tâm để hai yêu cầu đồng thời không cùng lọt, thay cho exclusion constraint cần extension `btree_gist`; xung đột trả `409 SESSION_CONFLICT` kèm `details.conflicts` (lớp, phòng, giáo viên, khung giờ, loại xung đột `room`/`teacher`/`assistant`). Sinh lịch lặp nhận thứ trong tuần (1 = Thứ 2 … 7 = Chủ nhật), giờ bắt đầu/kết thúc địa phương, khoảng ngày (mặc định theo ngày lớp), độ lệch UTC phút (mặc định +07:00), tối đa 200 buổi/lần, **toàn bộ hoặc không** — một buổi trùng từ chối cả đợt kèm danh sách xung đột. Dời lịch chỉ áp dụng buổi `scheduled`, đổi được phòng/giáo viên dạy thay, vẫn qua chống trùng trừ chính buổi đó. Quyền theo ma trận RBAC 3.4: đọc `classes:read`/`sessions:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER (TEACHER chỉ thấy lớp mình dạy/trợ giảng; TA/EXAMINER/STUDENT/PARENT đọc có điều kiện chờ phạm vi ghi danh/phân công nên chưa cấp, lớp dự kiến không lộ cho vai trò ngoài nhân viên), tạo/sửa/huỷ lớp và tạo/sửa/dời/huỷ buổi cấp SUPER_ADMIN + ACADEMIC_MANAGER (CLASS_COORDINATOR theo cơ sở chờ phân công cơ sở); bản ghi trung tâm khác/đã xoá cùng trả `CLASS_NOT_FOUND`/`SESSION_NOT_FOUND`, tài khoản cấp nền tảng bị từ chối. Danh sách phân trang mặc định 20/trang tối đa 100 kèm `meta`, lớp tìm mã/tên lọc trạng thái/khoá/cơ sở/giáo viên, buổi lọc trạng thái/khoảng thời gian. Audit `class.*`/`session.*` cùng transaction. Giao diện web `/dashboard/classes`: bảng lớp phân trang 20/trang, form mở/sửa lớp, sinh lịch theo tuần, xem lịch buổi theo lớp, thêm/dời/xoá buổi, danh sách buổi xung đột hiển thị tiếng Việt. Seed demo bổ sung lớp mẫu ROBO-101-A với 8 buổi tối Thứ 2 idempotent. Ghi danh học viên vào lớp đã triển khai (GĐ3, issue #6, migration `0017_enrollments`): bảng `enrollments` gắn `center_id`, khoá ngoại tổ hợp `(class_id, center_id)`, trạng thái `active`/`withdrawn`/`completed` (chỉ `active` chiếm chỗ), một ghi danh đang hoạt động duy nhất cho mỗi cặp lớp–học viên bằng chỉ số duy nhất từng phần, rút ghi danh là xoá mềm (`withdrawn` + `withdrawn_at` + `deleted_at`) nên ghi danh lại được bằng bản ghi mới. `GET /classes/{id}/students` trả trang ghi danh (mặc định 20/trang tối đa 100 kèm `meta`, tìm tên/email, lọc trạng thái) cùng tóm tắt sĩ số `capacity`/`enrolledCount`/`availableSeats`; DTO lớp bổ sung `enrolledCount`. `POST /classes/{id}/students` ghi danh học viên đã có (`studentUserId` phải là tài khoản đang hoạt động cùng trung tâm giữ vai trò STUDENT; tài khoản trung tâm khác/không tồn tại trả `STUDENT_NOT_FOUND`, sai vai trò/trạng thái trả `VALIDATION_FAILED`). Kiểm sĩ số, trùng ghi danh và lớp đã đóng chạy trong transaction có khoá tư vấn theo lớp nên hai yêu cầu đồng thời tranh ghế cuối chỉ một thành công: lớp đủ sĩ số trả `409 CLASS_FULL` kèm `details.capacity`/`enrolledCount`, trùng ghi danh đang hoạt động trả `409 ENROLLMENT_ALREADY_EXISTS` (không idempotent im lặng), lớp `completed`/`cancelled` trả `422 INVALID_STATE_TRANSITION` kèm `details.classStatus`. `DELETE /classes/{id}/students/{studentId}` rút ghi danh đang hoạt động (không có ghi danh đang hoạt động trả `ENROLLMENT_NOT_FOUND`). `POST /admin/classes/{id}/students/bulk` (mục 2.14) tạo tài khoản và ghi danh hàng loạt tối đa 50 dòng/lần theo đúng ngữ nghĩa bulk-import: lỗi từng dòng không chặn dòng hợp lệ (dòng vượt sĩ số báo `CLASS_FULL`), tài khoản + ghi danh commit nguyên tử từng dòng nên dòng bị từ chối không để lại tài khoản mồ côi hay mất mã kích hoạt, lớp đã đóng từ chối toàn bộ yêu cầu trước khi tạo tài khoản nào, toàn bộ thành công `201`, có dòng lỗi `422 BULK_IMPORT_PARTIAL_FAILURE` kèm kết quả từng dòng và mã kích hoạt trả một lần. Quyền theo ma trận RBAC 3.4: đọc `enrollments:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER (TEACHER chỉ lớp mình dạy/trợ giảng; TA/STUDENT/PARENT đọc có điều kiện chờ phạm vi phân công/chính mình/con nên chưa cấp), ghi `enrollments:create`/`enrollments:update-status` cấp SUPER_ADMIN + ACADEMIC_MANAGER (CLASS_COORDINATOR theo cơ sở/lớp chờ phân công); tài khoản cấp nền tảng bị từ chối. Sửa lớp không được giảm `capacity` xuống dưới sĩ số đang ghi danh, xoá lớp còn ghi danh đang hoạt động bị chặn `409 CLASS_HAS_ENROLLMENTS`. Audit `enrollment.created`/`enrollment.withdrawn` cùng transaction. Giao diện web `/dashboard/classes` bổ sung cột sĩ số, danh sách học viên của lớp kèm sĩ số/sức chứa, ghi danh học viên đã có, rút ghi danh, gán hàng loạt bằng danh sách dán `email, Họ tên` hiển thị kết quả từng dòng và mã kích hoạt một lần. Seed demo ghi danh học viên mẫu vào lớp ROBO-101-A idempotent.

### 2.3 Điểm Danh, Chấm Công & Cảnh Báo Trễ (`attendance`) — 11 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/attendance/teacher-checkin` | Giáo viên/trợ giảng check-in ca dạy (CC ghi hộ kèm lý do) |
| `POST` | `/api/v1/attendance/teacher-checkout` | Giáo viên/trợ giảng check-out ca dạy, tính phút dạy thực tế |
| `GET` | `/api/v1/sessions/{id}/timesheet` | Bảng chấm công giáo viên/trợ giảng của một buổi học |
| `GET` | `/api/v1/attendance/my-timesheet` | Danh sách ca dạy đã ghi nhận của chính mình |
| `GET` | `/api/v1/sessions/{id}/attendance` | Bảng điểm danh của một buổi học kèm tóm tắt sĩ số |
| `PUT` | `/api/v1/sessions/{id}/attendance` | Điểm danh học viên hàng loạt theo buổi & ghi chú chăm sóc |
| `POST` | `/api/v1/sessions/{id}/attendance/qr-code` | Mở/xoay mã QR điểm danh của buổi học (hết hạn 5 phút) |
| `POST` | `/api/v1/attendance/qr-checkin` | Học viên tự điểm danh bằng mã QR của buổi học |
| `GET` | `/api/v1/attendance/my-children` | Danh sách học viên đã liên kết với phụ huynh kèm tóm tắt điểm danh |
| `GET` | `/api/v1/attendance/children/{studentId}` | Lịch sử điểm danh của một học viên đã liên kết (phụ huynh) |
| `GET` | `/api/v1/attendance/alerts` | Danh sách cảnh báo vắng/đi muộn tính từ dữ liệu điểm danh (trong ứng dụng) |

Đã triển khai phần điểm danh học viên (GĐ3, issue #7, migration `0018_attendance_feedback`): bảng `student_attendance` gắn `center_id`, khoá ngoại tổ hợp `(class_id, center_id)`/`(session_id, center_id)`, trạng thái `present`/`absent`/`excused`/`late`, một bản ghi đang hiệu lực duy nhất cho mỗi cặp buổi–học viên, `teacher_note` và `coordinator_note` là hai trường riêng không ghi đè nhau. `GET /sessions/{id}/attendance` trả toàn bộ bảng điểm danh của buổi (học viên ghi danh đang hoạt động kèm trạng thái đã điểm danh hoặc `null` khi chưa, cộng học viên đã rút ghi danh nhưng đã có bản ghi để sửa lịch sử) cùng tóm tắt `totalStudents`/`present`/`absent`/`excused`/`late`/`unmarked` — không phân trang vì bảng là đơn vị điểm danh và lớp tối đa 500 chỗ (giao diện phân trang phía client mặc định 20 dòng/trang). `PUT /sessions/{id}/attendance` ghi hàng loạt 1–500 dòng **toàn bộ hoặc không** trong transaction có khoá tư vấn theo buổi: học viên phải đang ghi danh lớp của buổi (hoặc đã có bản ghi điểm danh buổi đó) nếu không trả `422 ATTENDANCE_STUDENT_NOT_ENROLLED` kèm `details.studentUserIds`, buổi đã huỷ trả `409 SESSION_CANCELLED`, trạng thái ngoài danh mục/trùng học viên trong một đợt trả `VALIDATION_FAILED`, ghi chú bỏ trống giữ nguyên còn `null`/rỗng thì xoá. Quyền theo ma trận RBAC 3.5: `attendance:read`/`attendance:update` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA (TEACHER/TA chỉ buổi của lớp mình dạy/trợ giảng — TA điểm danh thay giáo viên trong lớp phụ trách theo ADR-0011; STUDENT tự điểm danh QR đã cấp ở migration `0020_attendance_qr_checkin` bên dưới, PARENT xem của con đã cấp ở migration `0022_parent_attendance_read` bên dưới nhưng chỉ qua endpoint con liên kết, không qua bảng điểm danh cả buổi), buổi trung tâm khác/đã xoá/ngoài phạm vi cùng trả `SESSION_NOT_FOUND`, tài khoản cấp nền tảng bị từ chối. Cùng migration cấp TA đọc `classes:read`/`sessions:read`/`enrollments:read` theo lớp trợ giảng và STUDENT đọc `classes:read`/`sessions:read` theo lớp đang ghi danh để tới được màn hình điểm danh/đánh giá. Audit `attendance.marked` cùng transaction. Giao diện web `/dashboard/attendance`: chọn lớp/buổi, nút "Tất cả có mặt", bảng điểm danh phân trang client 20 dòng/trang (chọn 20/50/100), sửa trạng thái + nhận xét giáo viên + ghi chú vận hành rồi lưu một lần. Cảnh báo vắng/muộn trong ứng dụng đã triển khai bên dưới (điểm danh QR cũng đã triển khai).

Đã triển khai chấm công giáo viên/TA (GĐ3, issue #7, migration `0019_teacher_attendance`): bảng `teacher_attendance` gắn `center_id`, khoá ngoại tổ hợp `(class_id, center_id)`/`(session_id, center_id)`, một bản ghi đang hiệu lực duy nhất cho mỗi cặp buổi–người dạy/trợ giảng, `staff_role` `teacher`/`assistant`, trạng thái `on_time`/`late` do máy chủ suy ra lúc check-in kèm `late_minutes`, `actual_duration_minutes` suy ra lúc check-out, `note`/`check_out_note` và `recorded_by`/`check_out_recorded_by` để phân biệt tự chấm với ghi hộ. `POST /attendance/teacher-checkin` nhận `{ sessionId, staffUserId?, note? }`: không có `staffUserId` (hoặc là chính mình) thì người gọi phải là giáo viên/trợ giảng của buổi (phân công trực tiếp ở buổi hoặc qua lớp), `CLASS_COORDINATOR` nêu `staffUserId` của người khác là ghi hộ và bắt buộc có lý do ở `note` (thiếu lý do `VALIDATION_FAILED`, giáo viên/trợ giảng ghi cho đồng nghiệp `403 PERMISSION_DENIED`); giờ vào lấy từ đồng hồ máy chủ, client không gửi giờ. Quy tắc muộn: check-in sau giờ bắt đầu buổi là `late`, `lateMinutes` tính từ giờ bắt đầu làm tròn lên phút (check-in đúng giờ/trước giờ là `on_time`, `lateMinutes = 0`); cảnh báo tự động khi muộn 10 phút thuộc giai đoạn sau, không đổi quy tắc ghi nhận này. `POST /attendance/teacher-checkout` cùng quy tắc người gọi, tính phút dạy thực tế từ check-in tới check-out. Chặn trạng thái (không idempotent im lặng): buổi đã huỷ `409 SESSION_CANCELLED`, check-in lần hai (kể cả sau khi đã check-out, một buổi là một ca) `409 TEACHER_ALREADY_CHECKED_IN`, check-out khi chưa check-in `409 TEACHER_NOT_CHECKED_IN`, check-out lần hai `409 TEACHER_ALREADY_CHECKED_OUT`, người không phụ trách buổi (kể cả CC ghi hộ cho người không phụ trách) cùng trả `SESSION_NOT_FOUND`, kiểm tra + ghi trong transaction khoá tư vấn theo cặp buổi–người. `GET /sessions/{id}/timesheet` trả bảng chấm công của buổi gồm cả dòng trống cho giáo viên/trợ giảng dự kiến chưa check-in (trạng thái/giờ `null`) để thấy ai chưa tới; `GET /attendance/my-timesheet` trả ca dạy của chính người gọi, buổi mới nhất trước, phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`. Quyền theo ma trận RBAC 3.5: `attendance:teacher-checkin` (dùng cho cả check-out) cấp TEACHER/TA/CLASS_COORDINATOR — SUPER_ADMIN/ACADEMIC_MANAGER không chấm hộ; `timesheets:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA với TEACHER/TA chỉ buổi mình phụ trách và danh sách của chính mình; tài khoản cấp nền tảng bị từ chối. Audit `teacher_attendance.checked_in`/`teacher_attendance.checked_out` cùng transaction. Giao diện web `/dashboard/attendance` bổ sung mục "Chấm công ca dạy": nút check-in/check-out cho buổi mình phụ trách, trạng thái đúng giờ/đi muộn kèm giờ vào/ra và phút dạy thực tế, bảng chấm công buổi cho nhân viên quản lý, CC ghi hộ kèm lý do, danh sách "Ca dạy của tôi" phân trang 20/trang. Chưa làm: tính lương/thù lao (điểm danh QR và cảnh báo vắng/muộn trong ứng dụng đã triển khai bên dưới).


Đã triển khai điểm danh QR tự điểm danh của học viên (GĐ3, issue #7, tính năng 38, migration `0020_attendance_qr_checkin`): bảng `attendance_qr_codes` gắn `center_id`, khoá ngoại tổ hợp `(class_id, center_id)`/`(session_id, center_id)`, chỉ lưu hash SHA-256 có pepper của token 256-bit (token thô trả đúng một lần khi mở mã, không ghi log/audit), một mã đang hiệu lực duy nhất cho mỗi buổi; `student_attendance` thêm cột `checkin_source` (`staff`/`qr`) để phân biệt nhân viên điểm danh với học viên tự điểm danh. `POST /sessions/{id}/attendance/qr-code`: giáo viên/trợ giảng phụ trách buổi (phân công ở buổi hoặc qua lớp) hoặc `CLASS_COORDINATOR` mở mã, người không phụ trách buổi trả `SESSION_NOT_FOUND`, buổi đã huỷ `409 SESSION_CANCELLED`; mã hết hạn sau 300 giây, mở mã mới thu hồi mã cũ ngay (xoay mã chống điểm danh hộ bằng ảnh chụp/chuyển tiếp mã). `POST /attendance/qr-checkin` nhận `{ token }`: học viên đăng nhập chính tài khoản của mình (không có trường mã học viên nên không điểm danh hộ được), phải đang ghi danh lớp của buổi nếu không trả `422 ATTENDANCE_STUDENT_NOT_ENROLLED`; máy chủ suy trạng thái theo giờ bắt đầu buổi nhất quán chấm công giáo viên (đúng giờ/trước giờ `present`, sau giờ bắt đầu `late` kèm `lateMinutes` làm tròn lên phút). Mã sai (kể cả mã của trung tâm khác) `422 ATTENDANCE_QR_INVALID`, mã hết hạn `410 ATTENDANCE_QR_EXPIRED`, mã đã bị xoay `410 ATTENDANCE_QR_REVOKED`, buổi đã huỷ `409 SESSION_CANCELLED`; đã có bản ghi điểm danh (quét lần hai, hoặc nhân viên đã ghi vắng/vắng có phép/có mặt) trả `409 ATTENDANCE_ALREADY_RECORDED` và không ghi đè — chỉ nhân viên sửa qua bảng điểm danh mới đổi được, khi đó `checkin_source` quay về `staff`. Kiểm tra mã/ghi danh/bản ghi cũ + ghi trong transaction khoá tư vấn theo buổi (cùng khoá với điểm danh hàng loạt và xoay mã). Quyền theo ma trận RBAC 3.5: `attendance:qr-code-create` cấp TEACHER/TA/CLASS_COORDINATOR (TEACHER/TA chỉ buổi mình phụ trách, SUPER_ADMIN/ACADEMIC_MANAGER không mở mã hộ), `attendance:self-checkin` chỉ STUDENT; tài khoản cấp nền tảng bị từ chối. Audit `attendance.qr_code_created`/`attendance.qr_checked_in` cùng transaction. Giao diện web `/dashboard/attendance`: nhân viên mở/xoay mã kèm đếm ngược hết hạn và link điểm danh (chưa vẽ hình QR vì chưa có thư viện QR trong repo, học viên mở link hoặc nhập mã), học viên dán link/mã hoặc quét link `?qrToken=` để điểm danh ngay, bảng điểm danh gắn nhãn "Tự điểm danh QR". Phần còn lại của issue #7 sau lát cắt phụ huynh/cảnh báo bên dưới: gửi cảnh báo qua email/Zalo thật khi có kênh thông báo.

Đã triển khai phụ huynh xem điểm danh của con + danh sách cảnh báo vắng/đi muộn trong ứng dụng (GĐ3, issue #7, migration `0022_parent_attendance_read` chỉ cấp quyền, không thêm bảng): `GET /attendance/my-children` liệt kê học viên có liên kết `parent_student_links` đang hoạt động với chính tài khoản phụ huynh trong cùng trung tâm, kèm tóm tắt `totalMarked`/`present`/`absent`/`excused`/`late`/`alertCount` (vắng + muộn) trên các buổi chưa huỷ, phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`; tài khoản không giữ vai trò `PARENT` nhận trang rỗng. `GET /attendance/children/{studentId}` trả lịch sử điểm danh đã ghi của đúng học viên đã liên kết (buổi mới nhất trước, phân trang 20/trang, lọc tuỳ chọn `status` ∈ `present`/`absent`/`excused`/`late`, buổi đã huỷ bị loại, không lộ ghi chú chăm sóc nội bộ `coordinatorNote`, chỉ nhận xét giáo viên); học viên chưa liên kết, thuộc trung tâm khác, không tồn tại, hoặc người gọi không còn vai trò `PARENT` cùng trả `404 STUDENT_NOT_FOUND` không lộ tồn tại. `GET /attendance/alerts` là danh sách cảnh báo **tính khi đọc** từ `student_attendance` (dòng `absent`/`late` của buổi chưa huỷ, buổi mới nhất trước, phân trang 20/trang, lọc tuỳ chọn `status` ∈ `absent`/`late` và `studentUserId`; vắng có phép không phải cảnh báo; sửa bản ghi điểm danh thì cảnh báo tự đúng theo, không có trạng thái cảnh báo lưu riêng hay xác nhận đã đọc). Quyền dùng chung `attendance:read` theo ma trận RBAC 3.5: SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR thấy cảnh báo toàn trung tâm, TEACHER/TA chỉ lớp mình dạy/trợ giảng, PARENT (cấp ở migration `0022`) chỉ học viên đã liên kết; cấp quyền này không mở bảng điểm danh cả buổi cho phụ huynh (handler bảng buổi vẫn chặn theo vai trò nhân viên, trả `SESSION_NOT_FOUND`), học viên ngoài phạm vi trong bộ lọc cảnh báo chỉ cho trang rỗng, tài khoản cấp nền tảng bị từ chối. **Giới hạn:** cảnh báo hiện chỉ hiển thị trong ứng dụng, **chưa gửi email/Zalo** vì kênh thông báo chưa có (mục 2.8 vẫn là kế hoạch); gửi thật là phần còn lại của issue #7. Giao diện web `/dashboard/attendance`: phụ huynh chọn học viên đã liên kết xem tóm tắt + bảng lịch sử 20 dòng/trang và mục cảnh báo; nhân viên thấy mục cảnh báo theo phạm vi của mình kèm lọc vắng/muộn.

### 2.4 Đánh Giá Chất Lượng Giáo Viên & Buổi Học (`evaluation`) — 2 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/sessions/{sessionId}/feedback` | Học sinh đánh giá giáo viên sau mỗi buổi học |
| `GET` | `/api/v1/sessions/{sessionId}/feedback` | Xem đánh giá buổi học (nhân viên: ẩn danh; học viên: của chính mình) |

Đã triển khai đánh giá buổi học tối thiểu (GĐ3, issue #7, migration `0018_attendance_feedback`): bảng `session_feedback` gắn `center_id`, khoá ngoại tổ hợp như điểm danh, `rating` 1–5 kèm `comment` tuỳ chọn tối đa 1000 ký tự, một đánh giá đang hiệu lực duy nhất cho mỗi cặp buổi–học viên. `POST /sessions/{id}/feedback` chỉ học viên đang ghi danh lớp của buổi (ngoài phạm vi trả `SESSION_NOT_FOUND`), buổi đã huỷ trả `409 SESSION_CANCELLED`, buổi chưa bắt đầu trả `422 SESSION_NOT_STARTED`, học viên bị điểm danh `absent`/`excused` trả `422 FEEDBACK_NOT_ATTENDED` (chưa được điểm danh vẫn đánh giá được), đánh giá lần hai trả `409 FEEDBACK_ALREADY_SUBMITTED`. `GET /sessions/{id}/feedback`: nhân viên (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, TEACHER/TA chỉ buổi mình phụ trách) nhận `feedbackCount`/`averageRating` và danh sách nhận xét **ẩn danh** (không kèm danh tính học viên theo ma trận RBAC 3.5); học viên đang ghi danh chỉ nhận đánh giá của chính mình và trạng thái điểm danh của mình. Quyền `session-feedback:create` chỉ STUDENT, `session-feedback:read` cấp nhân viên trên + STUDENT; tài khoản cấp nền tảng bị từ chối. Audit `session_feedback.created` cùng transaction. Giao diện `/dashboard/attendance` hiển thị tổng hợp + nhận xét ẩn danh cho nhân viên và biểu mẫu chọn sao + nhận xét cho học viên.

### 2.5 Hội Đồng Giám Khảo & Chấm Đồ Án Tốt Nghiệp (`capstone`) — 1 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/capstone/evaluations` | Giám khảo chấm điểm đồ án tốt nghiệp |

### 2.6 Trình Phát Video Chống Tua & Heartbeat Anti-Cheat (`course_video`) — 1 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/courses/{courseId}/lessons/{lessonId}/heartbeat` | Client Heartbeat kiểm soát tua video |

### 2.7 Cổng Mua Khóa Học & Thanh Toán VietQR (`billing`) — 3 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/courses/{id}/enroll` | Đăng ký học ngay với Khóa học Miễn Phí (1-Click) |
| `POST` | `/api/v1/courses/{id}/checkout` | Mua khóa học Trả Phí, Áp Mã Giảm Giá & Sinh VietQR Động |
| `POST` | `/api/v1/webhooks/payment` | Webhook ngân hàng xác nhận giao dịch & Tự động kích hoạt |

### 2.8 Hệ Thống Tin Nhắn & Cảnh Báo Tự Động (`notification`) — 2 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/cron/teacher-late-alerts` | Cảnh báo Giảng viên đi muộn sau 10 phút |
| `POST` | `/api/v1/sessions/{sessionId}/attendance-alert` | Bắn tin sĩ số vắng/đủ sau 15 phút |

### 2.9 Bài Tập Về Nhà, Monaco Code Editor & Chấm Điểm (`assignment`) — 8 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/classes/{id}/assignments` | Danh sách bài tập của lớp (học viên kèm bài nộp của mình) |
| `POST` | `/api/v1/classes/{id}/assignments` | Giao bài tập cho lớp |
| `PUT` | `/api/v1/assignments/{id}` | Sửa bài tập (tiêu đề/mô tả/thang điểm/hạn nộp/nộp muộn/nháp–đã giao) |
| `POST` | `/api/v1/assignments/{id}/submissions` | Học viên nộp/nộp lại bài (văn bản và/hoặc link) |
| `GET` | `/api/v1/assignments/{id}/submissions` | Bảng bài nộp của lớp cho nhân viên |
| `PUT` | `/api/v1/submissions/{id}/grade` | Chấm điểm + nhận xét một bài nộp |
| `POST` | `/api/v1/assignments/{id}/publish-grades` | Công bố/ẩn điểm của bài tập |
| `GET` | `/api/v1/classes/{id}/gradebook` | Sổ điểm tối thiểu của lớp (học viên chỉ dòng của mình) |

Đã triển khai lát cắt đầu GĐ4 (issue #8, migration `0021_assignments_submissions`): bảng `assignments` (lớp, tiêu đề/mô tả, `draft`/`published`, thang điểm `max_score` mặc định 10, hạn nộp, cho phép nộp muộn, trạng thái công bố điểm) và `assignment_submissions` (văn bản/link, `version`, cờ nộp muộn do máy chủ suy từ hạn nộp, điểm + nhận xét + người chấm), gắn `center_id`, khoá ngoại tổ hợp chặn chéo tenant, một bài nộp đang hiệu lực duy nhất cho mỗi cặp bài tập–học viên. Nộp lại cập nhật cùng bản ghi, tăng `version`, tính lại cờ muộn và xoá điểm cũ để điểm không còn khớp nội dung mới (lịch sử ở audit log). Nộp sau hạn khi `allowLate=false` trả `422 ASSIGNMENT_DEADLINE_PASSED`; điểm vượt thang trả `422 GRADE_OUT_OF_RANGE`; hạ `maxScore` xuống dưới điểm đã chấm cũng bị chặn cùng mã. Quyền theo ma trận RBAC 3.6: đọc bài tập/sổ điểm SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT (TEACHER/TA chỉ lớp phụ trách, STUDENT chỉ lớp đang ghi danh và chỉ bài `published`), tạo/sửa SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER (lớp mình), nộp bài chỉ STUDENT (không có trường mã học viên nên không nộp hộ được), đọc bảng bài nộp nhân viên trong phạm vi, chấm điểm ACADEMIC_MANAGER/TEACHER/TA (TA chấm lớp trợ giảng theo ADR-0011), công bố điểm ACADEMIC_MANAGER/TEACHER (TA không công bố). Điểm/nhận xét chưa công bố không bao giờ trả cho học viên ở cả danh sách bài tập lẫn sổ điểm; sổ điểm tính trung bình phần trăm trên các ô đã chấm và nhìn thấy được. Bài tập/bài nộp trung tâm khác, đã xoá mềm hoặc ngoài phạm vi cùng trả `ASSIGNMENT_NOT_FOUND`/`SUBMISSION_NOT_FOUND`/`CLASS_NOT_FOUND`; tài khoản cấp nền tảng bị từ chối. Audit `assignment.created`/`assignment.updated`/`submission.submitted`/`submission.resubmitted`/`submission.graded`/`assignment.grades_published`/`assignment.grades_unpublished` cùng transaction. Giao diện web `/dashboard/assignments`: chọn lớp, bảng bài tập phân trang 20/trang, form giao/sửa bài, học viên nộp/nộp lại và xem điểm đã công bố, nhân viên xem bảng bài nộp (phân trang client 20/trang), chấm điểm + nhận xét, nút công bố/ẩn điểm, sổ điểm lớp. Phần còn lại của issue #8: video bài giảng chống tua + heartbeat tiến độ, hỏi đáp theo bài học (hỏi đáp theo lớp đã triển khai mục 2.26), Monaco/Tiptap, tải file bài nộp, rubric chấm chi tiết, PARENT xem điểm của con, EXAMINER theo phân công. Danh mục tăng từ 132 lên 136 endpoint (nhóm assignment 8 thay 4 dự kiến cũ); view API của Project #12 cần đồng bộ tương ứng qua trình duyệt vì PAT không có quyền Projects.

### 2.10 Chứng Chỉ Số Có URL Xác Thực Công Khai (`certificate`) — 1 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/verify/{certificateCode}` | Xác thực chứng chỉ công khai |

### 2.11 Quản Lý Môn Học Động (`subject`) — 5 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/subjects` | Lấy danh sách môn học động |
| `POST` | `/api/v1/subjects` | Tạo môn học mới |
| `GET` | `/api/v1/subjects/{id}` | Chi tiết một môn học |
| `PUT` | `/api/v1/subjects/{id}` | Cập nhật thông tin môn học |
| `DELETE` | `/api/v1/subjects/{id}` | Xóa mềm môn học (Soft Delete) |

Đã triển khai (GĐ2, issue #5, migration `0015_subjects_courses`): đủ 5 endpoint môn học ở trên và 5 endpoint khoá học mục 2.25. Mọi truy vấn giới hạn theo `center_id` của người gọi — môn/khoá của trung tâm khác và bản ghi đã xoá mềm cùng trả `SUBJECT_NOT_FOUND`/`COURSE_NOT_FOUND`; tài khoản cấp nền tảng bị từ chối. Quyền theo ma trận RBAC 3.2: đọc `subjects:read`/`courses:read` cấp cả 8 vai trò trong trung tâm nhưng EXAMINER/STUDENT/PARENT chỉ thấy môn `active` và khoá `published` (bản nháp/đã ngừng trả `*_NOT_FOUND` như không tồn tại), nhân viên thấy toàn bộ danh mục; tạo/sửa/xoá môn và khoá cấp SUPER_ADMIN + ACADEMIC_MANAGER, chuyển khoá sang `published` cần thêm quyền riêng `courses:publish` (TEACHER soạn nháp khoá được giao chờ phạm vi phân công). Danh sách phân trang mặc định 20/trang tối đa 100 kèm `meta`, tìm mã/tên, lọc `status`, khoá lọc thêm `subjectId`/`targetAudience` (lọc môn lạ trả rỗng). Mã môn/khoá 1–20 ký tự chuẩn hoá chữ hoa, duy nhất theo trung tâm giữa bản ghi chưa xoá, trùng trả `409 SUBJECT_CODE_ALREADY_EXISTS`/`COURSE_CODE_ALREADY_EXISTS`, không sửa sau tạo. Môn nhận `{ code, name, description?, status? }`, phản hồi kèm `courseCount`, xoá mềm còn khoá bị chặn `409 SUBJECT_HAS_COURSES` kèm `details.courseCount`. Khoá nhận `{ subjectId, code, name, description?, targetAudience?, minAge?, maxAge?, totalSessions?, sessionDurationMinutes?, tuitionFeeVnd?, status? }`: `targetAudience` `children`/`students`/`working_learners`/`all`, tuổi 3–100 và `minAge ≤ maxAge`, số buổi 1–500, thời lượng 15–480 phút, học phí tham chiếu số nguyên VND không âm (không float), `status` `draft`/`published`/`archived`; sửa từng phần gồm chuyển môn cùng trung tâm, `null` xoá mô tả/giới hạn tuổi; khoá ngoại tổ hợp `(subject_id, center_id)` chặn khoá trỏ sang môn trung tâm khác. Audit `subject.*`/`course.*` cùng transaction. Giao diện web `/dashboard/subjects`: hai bảng môn/khoá phân trang 20/trang, tìm/lọc, form VeeValidate + Zod, xác nhận xoá mềm, nút thao tác theo vai trò. Seed demo bổ sung 3 môn và 4 khoá mẫu Ánh Dương (Robotics nhập môn, Lập trình khối lệnh, Lập trình Web, Phân tích dữ liệu cho người đi làm) ở trạng thái `published`, idempotent.

### 2.12 Quản Lý Khuyến Mãi & Voucher Giảm Giá (`discount`) — 3 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/discounts` | Danh sách mã giảm giá |
| `POST` | `/api/v1/discounts` | Tạo mã giảm giá mới |
| `POST` | `/api/v1/discounts/validate` | Xác thực mã giảm giá trước thanh toán |

### 2.13 Bảng Lương Giáo Viên & Bậc Lương Giảng Dạy (`payroll`) — 6 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/salary-grades` | Danh sách bậc lương giảng viên |
| `POST` | `/api/v1/salary-grades` | Cấu hình định mức bậc lương |
| `POST` | `/api/v1/payrolls/generate` | Tự động tổng hợp bảng lương tháng |
| `GET` | `/api/v1/payrolls` | Danh sách bảng lương giáo viên |
| `GET` | `/api/v1/payrolls/{id}` | Xem chi tiết phiếu lương giáo viên |
| `POST` | `/api/v1/payrolls/{id}/approve` | Phê duyệt bảng lương |

### 2.14 Quản Trị Hệ Thống, Tài Khoản, Nhận Diện Thương Hiệu Website & Kiểm Toán (`system/admin`) — 14 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/settings/website` | Lấy cấu hình nhận diện thương hiệu & giao diện website (Public) |
| `PUT` | `/api/v1/admin/settings/website` | Super Admin tùy biến giao diện & thương hiệu website |
| `GET` | `/api/v1/admin/users` | Super Admin quản lý danh sách người dùng toàn trung tâm |
| `POST` | `/api/v1/admin/users` | Super Admin tạo tài khoản nhân sự mới |
| `PUT` | `/api/v1/admin/users/{id}/roles` | Super Admin gán/thu hồi vai trò |
| `PUT` | `/api/v1/admin/users/{id}/status` | Super Admin khóa hoặc mở khóa tài khoản |
| `GET` | `/api/v1/admin/audit-logs` | Super Admin xem nhật ký kiểm toán toàn hệ thống |
| `POST` | `/api/v1/admin/students` | Tạo tài khoản học viên và gửi mã kích hoạt |
| `POST` | `/api/v1/admin/students/bulk-import` | Tạo hàng loạt học viên từ Excel, báo lỗi từng dòng, chống trùng SĐT/email |
| `POST` | `/api/v1/admin/classes/{id}/students/bulk` | Tạo và gán hàng loạt học viên vào một lớp |
| `POST` | `/api/v1/admin/users/{id}/reset-password` | Admin đặt lại mật khẩu, buộc đổi ở lần đăng nhập sau |
| `POST` | `/api/v1/admin/users/{id}/invite` | Gửi lại lời mời/mã kích hoạt tài khoản |
| `POST` | `/api/v1/admin/parents/link-student` | Liên kết phụ huynh với một hoặc nhiều học viên |
| `GET` | `/api/v1/admin/users/{id}/sessions` | Xem phiên/thiết bị đăng nhập của người dùng |

Đã triển khai (GĐ1): `GET /admin/users` (phân trang `page`/`perPage` mặc định 20, tối đa 100, lọc `search`/`status`/`role`, kèm `meta`), `POST /admin/users` (tạo tài khoản nhân sự trong trung tâm của người gọi, mật khẩu ban đầu theo chính sách chung, `roles` tuỳ chọn, trùng email trả `EMAIL_ALREADY_EXISTS`), `PUT /admin/users/{id}/roles` (thay toàn bộ vai trò; không tự sửa vai trò của chính mình), `PUT /admin/users/{id}/status` (`active`/`locked`; khóa thu hồi mọi phiên ngay, không tự khóa chính mình). Mọi endpoint kiểm quyền Dynamic RBAC từ CSDL ở từng yêu cầu (`users:read`, `users:create`, `roles:assign`, `users:update-status`; thiếu quyền trả `403 PERMISSION_DENIED`) và giới hạn phạm vi theo `center_id` của người gọi — tài khoản trung tâm khác trả `USER_NOT_FOUND` như không tồn tại. Migration `0003` seed 8 vai trò hệ thống + quyền của tính năng đã có; SUPER_ADMIN giữ mọi quyền đã seed, quyền có điều kiện (◐) của vai trò khác chỉ cấp khi có kiểm phạm vi cơ sở/lớp tương ứng. Bổ sung `POST /admin/users/{id}/reset-password` (quyền `users:reset-password`, nhận `{ newPassword }` theo chính sách mật khẩu chung, khác mật khẩu hiện tại, không tự đặt lại cho chính mình — tự đổi qua `change-password`; đặt cờ `must_change_password` (migration `0005`), thu hồi mọi phiên ngay, xoá bộ đếm khoá đăng nhập của tài khoản, audit `admin.user_password_reset`, mật khẩu tạm không trả về/không ghi log; đăng nhập và `GET /auth/me` trả `user.mustChangePassword`, endpoint cần quyền và `PUT /auth/me` trả `403 PASSWORD_CHANGE_REQUIRED` cho tới khi chủ tài khoản tự đổi mật khẩu, đổi xong cờ tự xoá). Bổ sung `GET /admin/audit-logs` (quyền `audit-logs:read`, phân trang + lọc `action`/`entity`/`actorUserId`, kèm email/tên người thực hiện, phạm vi `center_id`; dòng cấp nền tảng chỉ người gọi không thuộc trung tâm mới thấy) và `GET /admin/users/{id}/sessions` (quyền `users:read`, phiên thiết bị kèm trạng thái `active`/`expired`/`revoked`, không trả băm refresh token). Bổ sung `POST /admin/parents/link-student` (quyền `parents:link-student` — SUPER_ADMIN và ACADEMIC_MANAGER; CLASS_COORDINATOR ◐ chờ kiểm phạm vi lớp/cơ sở): nhận `{ parentUserId, studentUserIds, relationship }` với `relationship` ∈ `father`/`mother`/`guardian`/`other`, tối đa 20 học viên/lần, tài khoản phụ huynh phải có vai trò `PARENT`, mỗi tài khoản liên kết phải có vai trò `STUDENT`, cùng một trung tâm với nhau và trong phạm vi `center_id` của người gọi (ngoài phạm vi trả `USER_NOT_FOUND`); nhân viên tạo liên kết là bước xác nhận quan hệ của vận hành, liên kết đã tồn tại trả lại nguyên trạng với `created: false` (idempotent), liên kết mới ghi audit `admin.parent_student_linked` cùng transaction, migration `0006_parent_student_links` (xoá mềm, tối đa một liên kết đang hoạt động cho mỗi cặp). Bổ sung `POST /admin/users/{id}/invite` (quyền `users:invite` đã seed từ migration `0003`, phạm vi `center_id`, ngoài phạm vi trả `USER_NOT_FOUND`; tài khoản bị khóa trả `409 ACCOUNT_INACTIVE`): cấp mã kích hoạt một lần hạn 48 giờ, cấp lại thu hồi mọi mã chưa dùng trước đó nên tối đa một mã còn hiệu lực, chỉ lưu băm có pepper gắn mục đích `invite` (migration `0007_account_invites`), mã gốc trả đúng một lần cho admin bàn giao tới khi có kênh email/Zalo, không ghi log/audit, audit `admin.user_invited`. Bổ sung `POST /admin/students` (quyền `users:create` theo ma trận RBAC 3.1 — ACADEMIC_MANAGER/CLASS_COORDINATOR ◐ chỉ tạo học viên/phụ huynh trong phạm vi được giao, chờ kiểm phạm vi cơ sở/lớp nên hiện chỉ SUPER_ADMIN giữ quyền; phạm vi `center_id` của người gọi): nhận `{ email, fullName }`, trường ngoài allowlist (mật khẩu/vai trò/`centerId` do client gửi) bị bỏ qua, tài khoản luôn nhận đúng vai trò `STUDENT`, admin không đặt mật khẩu — máy chủ băm một mật khẩu ngẫu nhiên không ai biết và đặt cờ `must_change_password` cho tới khi học viên kích hoạt; mã kích hoạt một lần hạn 48 giờ cấp cùng transaction tạo tài khoản (chỉ lưu băm có pepper gắn mục đích `invite`, mã gốc trả đúng một lần trong response `201` cùng thông tin tài khoản, `activationCode`, `expiresAt`, không ghi log/audit), trùng email trong trung tâm trả `EMAIL_ALREADY_EXISTS`, audit `admin.student_created` cùng transaction; mã hết hạn thì cấp lại qua `POST /admin/users/{id}/invite`.
 Bổ sung `POST /admin/students/bulk-import` (cùng quyền `users:create` và phạm vi `center_id`): nhận `{ students: [{ email, fullName }] }` tối đa 50 dòng/lần — client đọc file Excel thành dòng, máy chủ kiểm tra lại từng dòng theo đúng quy tắc tạo lẻ (trường ngoài allowlist bị bỏ qua, luôn vai trò `STUDENT`, không đặt mật khẩu); dòng sai định dạng/trùng email trong cùng lô/đã tồn tại trong trung tâm báo lỗi từng dòng (`INVALID_EMAIL_FORMAT`/`VALIDATION_FAILED`/`EMAIL_ALREADY_EXISTS`) mà không chặn dòng hợp lệ, mỗi tài khoản tạo thành công cấp mã kích hoạt một lần hạn 48 giờ trả đúng một lần cùng transaction và audit `admin.student_created`; lô rỗng/quá 50 dòng trả `VALIDATION_FAILED`, toàn bộ thành công trả `201` kèm `{ createdCount, failedCount, results }` (mỗi kết quả có `row` 1-based theo thứ tự dòng gửi lên), có dòng lỗi trả `422 BULK_IMPORT_PARTIAL_FAILURE` với `error.details` chứa cùng cấu trúc kết quả — dòng đã tạo không nhập lại, mã kích hoạt của chúng nằm trong `details.results`. Gán hàng loạt vào lớp (`POST /admin/classes/{id}/students/bulk`) đã triển khai cùng ghi danh GĐ3 ở mục 2.2 (quyền `enrollments:create`, cùng ngữ nghĩa lỗi từng dòng và mã kích hoạt một lần, tài khoản + ghi danh nguyên tử từng dòng, dòng vượt sĩ số báo `CLASS_FULL`).
 Bổ sung cặp cấu hình thương hiệu website: `GET /settings/website` công khai (không cần đăng nhập) nhận `?centerSlug=` tuỳ chọn theo cùng quy tắc đăng nhập — slug chọn đúng trung tâm đó, không gửi slug thì lấy trung tâm duy nhất khi nền tảng vận hành một trung tâm; thứ tự ưu tiên là dòng cấu hình của trung tâm, rồi dòng mặc định cấp nền tảng (`center_id` trống), rồi giá trị mặc định tích hợp (tiêu đề `LMS Center Platform`, màu theo nhóm 12 kiến trúc/`DESIGN.md`) nên không bao giờ trả `404`; slug không tồn tại hoặc nhiều trung tâm mà thiếu slug đều rơi về mặc định nền tảng, không đoán trung tâm và không lộ slug nào tồn tại, response kèm `centerSlug` đã phân giải (trống khi dùng mặc định nền tảng) và `updatedAt` (trống khi chưa từng lưu). `PUT /admin/settings/website` cần quyền `website-settings:update` đã seed từ migration `0003` (chỉ SUPER_ADMIN giữ) và ghi đúng phạm vi `center_id` của người gọi như `POST /admin/users` — SUPER_ADMIN cấp nền tảng sửa dòng mặc định nền tảng, admin trung tâm chỉ sửa trung tâm mình, client gửi kèm `centerId` bị bỏ qua; mỗi trường gửi lên thay giá trị cũ, trường vắng mặt giữ nguyên (lưu từng mục màu/liên hệ/SEO không cần gửi lại toàn bộ), `null`/chuỗi trống xoá trường tuỳ chọn, `siteTitle` (1–120 ký tự) và 5 mã màu không xoá được; màu nhận `#rgb`/`#rrggbb` chuẩn hoá về `#rrggbb` chữ thường, URL logo/favicon/banner/OG chỉ nhận `https` hoặc đường dẫn gốc `/...` của nền tảng, liên kết mạng xã hội (`facebook`/`youtube`/`zalo`/`tiktok`) chỉ `https`, email liên hệ chuẩn hoá chữ thường, điện thoại/hotline bỏ dấu phân cách và chuẩn hoá `+84` về `0` (nhận cả máy bàn `02x` và hotline `1900`/`1800`), `seoMeta.keywords` tối đa 20 từ khoá khử trùng; sai định dạng trả `VALIDATION_FAILED` kèm tên trường. Lưu lần đầu tạo dòng mới (migration `0009_website_settings`, một dòng/trung tâm + một dòng nền tảng), audit `admin.website_settings_updated` ghi tên trường đã đổi cùng transaction, lưu không đổi gì trên dòng đã có thì không ghi dòng/audit.
### 2.15 Quản Lý Cơ Sở, Phòng Học & Chống Trùng Lịch (`campus`) — 11 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/campuses` | Danh sách cơ sở đào tạo của trung tâm |
| `POST` | `/api/v1/campuses` | Tạo mới cơ sở |
| `GET` | `/api/v1/campuses/{id}` | Chi tiết một cơ sở |
| `PUT` | `/api/v1/campuses/{id}` | Sửa cơ sở (từng phần, mã không đổi) |
| `DELETE` | `/api/v1/campuses/{id}` | Xoá mềm cơ sở (chặn khi còn phòng) |
| `GET` | `/api/v1/rooms` | Danh sách phòng học của trung tâm |
| `POST` | `/api/v1/rooms` | Tạo mới phòng học |
| `GET` | `/api/v1/rooms/{id}` | Chi tiết một phòng học |
| `PUT` | `/api/v1/rooms/{id}` | Sửa phòng học (gồm chuyển cơ sở, mã không đổi) |
| `DELETE` | `/api/v1/rooms/{id}` | Xoá mềm phòng học |
| `GET` | `/api/v1/rooms/conflicts` | Kiểm tra xung đột phòng học (Room Conflict Guard) |

Đã triển khai (GĐ2, issue #5, migration `0014_campuses_rooms`): đủ 10 endpoint CRUD cơ sở/phòng ở trên và `GET /rooms/conflicts` (Room Conflict Guard, triển khai GĐ3 cùng domain lịch học mục 2.2: nhận `roomId`/`startsAt`/`endsAt`/`excludeSessionId?`, trả danh sách buổi chưa huỷ giao khung giờ trong phòng đó, rỗng nghĩa phòng trống; quyền `sessions:read`). Mọi truy vấn giới hạn theo `center_id` của người gọi — cơ sở/phòng của trung tâm khác và bản ghi đã xoá mềm cùng trả `CAMPUS_NOT_FOUND`/`ROOM_NOT_FOUND` như không tồn tại; tài khoản cấp nền tảng không có quyền nhóm này và bị từ chối kể cả khi có grant (dữ liệu nghiệp vụ của tenant). Quyền theo ma trận RBAC 3.3: đọc `campuses:read`/`rooms:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA (EXAMINER/STUDENT/PARENT đọc có điều kiện theo lớp liên quan chờ kiểm phạm vi lớp), tạo/sửa cơ sở và tạo/sửa/xoá phòng cấp SUPER_ADMIN + ACADEMIC_MANAGER, xoá cơ sở chỉ SUPER_ADMIN, quyền CLASS_COORDINATOR theo cơ sở được giao chờ phân công cơ sở. Danh sách phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`, tìm theo mã/tên (cơ sở thêm địa chỉ), lọc `status`, phòng lọc thêm `campusId`/`roomType` (lọc cơ sở lạ trả danh sách rỗng, không lộ tồn tại). Mã cơ sở/phòng 1–20 ký tự chữ/số/`-`/`_`, chuẩn hoá chữ hoa, duy nhất trong phạm vi (cơ sở theo trung tâm, phòng theo cơ sở) giữa các bản ghi chưa xoá — trùng trả `409 CAMPUS_CODE_ALREADY_EXISTS`/`ROOM_CODE_ALREADY_EXISTS`, mã không sửa được sau khi tạo, xoá mềm xong mã dùng lại được. Cơ sở nhận `{ code, name, address?, phone?, status? }` (`status` `active`/`inactive`, điện thoại Việt Nam chuẩn hoá `+84` về `0` như cấu hình website), sửa từng phần với `null` xoá địa chỉ/điện thoại, phản hồi kèm `roomCount`; tạo cơ sở kiểm tra giới hạn `maxCampuses` của gói dịch vụ ở service — chạm giới hạn trả `409 PLAN_LIMIT_EXCEEDED` kèm `details.limit/current/resource: "campuses"` (cơ sở chưa xoá tính cả `inactive`). Xoá cơ sở là xoá mềm trả `204`, còn phòng chưa xoá thì từ chối `409 CAMPUS_HAS_ROOMS` kèm `details.roomCount` để phòng không mất cơ sở âm thầm. Phòng nhận `{ campusId, code, name, capacity, roomType?, status? }` (`capacity` 1–1000, `roomType` `classroom`/`computer_lab`/`lab`/`music`/`art`/`meeting`/`other`, `status` `active`/`inactive`/`maintenance`), cơ sở đích phải thuộc cùng trung tâm và chưa xoá (ngoài phạm vi trả `CAMPUS_NOT_FOUND`), sửa từng phần gồm chuyển sang cơ sở khác cùng trung tâm, xoá mềm trả `204`; khoá ngoại tổ hợp `(campus_id, center_id)` chặn phòng trỏ sang cơ sở trung tâm khác ở tầng CSDL. Audit `campus.created`/`campus.updated`/`campus.deleted`/`room.created`/`room.updated`/`room.deleted` cùng transaction. Giao diện web `/dashboard/campuses`: hai bảng cơ sở/phòng phân trang 20/trang chọn 20/50/100, tìm/lọc, form tạo/sửa VeeValidate + Zod, xác nhận xoá mềm, nút thao tác theo vai trò. Seed demo (`SEED_DEMO_DATA=true`) bổ sung 2 cơ sở Ánh Dương (CS1/CS2) với 5 phòng mẫu idempotent.

### 2.16 Lên Lịch Học Bù & Dạy Bù Cho Học Sinh Vắng (`makeup`) — 3 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/makeup-sessions` | Danh sách ca học bù / dạy bù |
| `POST` | `/api/v1/makeup-sessions` | Lên lịch học bù ghép lớp hoặc kèm 1-1 |
| `PUT` | `/api/v1/makeup-sessions/{id}/attend` | Xác nhận tham gia & Đồng bộ chuyên cần |

### 2.17 Khảo Thí & Ngân Hàng Đề Thi Trắc Nghiệm Tự Động (`quiz`) — 2 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/quizzes/generate` | Sinh đề thi ngẫu nhiên từ ngân hàng câu hỏi |
| `POST` | `/api/v1/quizzes/{id}/submit` | Nộp bài thi trắc nghiệm & Chấm điểm tự động |

### 2.18 Trung Tâm Điều Hành & Radar Cảnh Báo Nguy Cơ Bỏ Học (`analytics`) — 3 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/admin/analytics/kpis` | Báo cáo chỉ số điều hành Real-time |
| `GET` | `/api/v1/admin/analytics/churn-risk` | Radar cảnh báo học sinh nguy cơ thôi học |
| `GET` | `/api/v1/admin/analytics/teacher-matrix` | Ma trận xếp hạng hiệu quả giảng viên |

### 2.19 Bảng Điều Khiển Ca Dạy Trực Tiếp & Bảng Trắng (`cockpit`) — 4 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/teacher/cockpit/{sessionId}` | Không gian ca dạy tập trung (Live Cockpit) |
| `POST` | `/api/v1/teacher/cockpit/{sessionId}/quick-poll` | Phát câu hỏi bình chọn tức thời |
| `POST` | `/api/v1/teacher/cockpit/{sessionId}/whiteboard` | Lưu bảng trắng kỹ thuật số (Vue-native Whiteboard) |
| `POST` | `/api/v1/teacher/whiteboards/{id}/export-pdf` | Xuất file PDF bảng vẽ đính kèm buổi học |

### 2.20 Trợ Lý Chấm Điểm AI & Voice Note (`assignment`) — 2 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/submissions/{id}/ai-review` | Trợ lý AI quét code review |
| `POST` | `/api/v1/submissions/{id}/voice-feedback` | Tải lên audio nhận xét dặn dò |

### 2.21 Hộp Thư Hỏi Đáp Tập Trung & Ủy Quyền Trợ Giảng (`inbox`) — 2 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/teacher/inbox/questions` | Danh sách câu hỏi cần giải đáp |
| `PUT` | `/api/v1/teacher/inbox/questions/{id}/delegate-ta` | Phân công câu hỏi cho Trợ giảng |

### 2.22 Sàn Dạy Thay & Lịch Rảnh Giảng Viên (`substitute`) — 2 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `POST` | `/api/v1/teacher/sessions/{sessionId}/substitute-request` | Đề xuất nhờ dạy thay |
| `PUT` | `/api/v1/teacher/substitute-requests/{id}/accept` | Đồng nghiệp nhận ca dạy thay |

### 2.23 Cổng Vận Hành Lớp, Chăm Sóc Học Viên & Chuyển Lớp (`coordinator`) — 10 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/coordinator/shifts/today` | Bảng điều hành ca học hôm nay & Giám sát Check-in |
| `POST` | `/api/v1/coordinator/sessions/{id}/broadcast` | Phát loa thông báo khẩn cấp cả lớp |
| `POST` | `/api/v1/coordinator/care-logs` | Ghi nhận nhật ký chăm sóc học sinh (Care CRM) |
| `GET` | `/api/v1/coordinator/students/{id}/care-history` | Xem toàn bộ lịch sử chăm sóc học viên |
| `POST` | `/api/v1/coordinator/transfers` | Tiếp nhận đơn xin chuyển lớp hoặc bảo lưu |
| `PUT` | `/api/v1/coordinator/transfers/{id}/approve` | Phê duyệt chuyển lớp hoặc bảo lưu |
| `POST` | `/api/v1/coordinator/sessions/{id}/incidents` | Báo cáo sự cố buổi học |
| `GET` | `/api/v1/coordinator/classes/{id}/materials` | Danh sách cấp phát học liệu & đồng phục |
| `PUT` | `/api/v1/coordinator/materials/{id}/deliver` | Xác nhận bàn giao học liệu |
| `POST` | `/api/v1/coordinator/sessions/{id}/digest` | Gửi báo cáo tóm tắt buổi học tới Phụ huynh |


### 2.24 Quản Trị Nền Tảng & Gói Dịch Vụ (`platform`) — 6 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/platform/service-plans` | Danh sách gói dịch vụ (phân trang 20, lọc tìm kiếm) |
| `POST` | `/api/v1/platform/service-plans` | Tạo gói dịch vụ mới |
| `PUT` | `/api/v1/platform/service-plans/{id}` | Sửa gói (từng phần; `null` xoá giá/giới hạn về liên hệ/không giới hạn) |
| `GET` | `/api/v1/platform/centers` | Danh sách trung tâm: gói, trạng thái, hạn, số học viên hoạt động |
| `POST` | `/api/v1/platform/centers` | Tạo trung tâm + SUPER_ADMIN đầu tiên + mã kích hoạt một lần |
| `PUT` | `/api/v1/platform/centers/{id}` | Đổi tên, khóa/mở khóa, đổi gói, gia hạn trung tâm |

Đã triển khai (GĐ1, tính năng 91, migration `0013_platform_admin_service_plans`): lớp quản trị nền tảng tách khỏi 8 vai trò trong trung tâm bằng vai trò hệ thống `PLATFORM_ADMIN` chỉ dành cho tài khoản không thuộc trung tâm nào (`center_id` trống); quyền `service-plans:read/create/update` và `centers:read/create/update` chỉ cấp cho vai trò này — SUPER_ADMIN của trung tâm không có quyền nền tảng, quản trị nền tảng không có `users:*`/`audit-logs:read`/`website-settings:update` nên không xem được dữ liệu nghiệp vụ chi tiết của khách hàng (truy cập hỗ trợ tạm thời có thời hạn + audit thuộc lát cắt sau), và endpoint admin trung tâm từ chối gán vai trò `PLATFORM_ADMIN` (`403 PERMISSION_DENIED`) để không leo thang quyền. Bảng `service_plans` cấu hình linh hoạt (mã, tên, giá tháng VND — trống nghĩa là liên hệ, giới hạn học viên hoạt động/cơ sở/dung lượng GB — trống nghĩa là không giới hạn, cờ tính năng JSON phẳng boolean, số ngày dùng thử, đang bán/ngừng bán, thứ tự hiển thị) seed sẵn 4 gói mẫu Khởi đầu 299.000 ₫/100 học viên/1 cơ sở/5 GB, Tăng trưởng 599.000 ₫/300/3/20 GB, Chuyên nghiệp 999.000 ₫/1.000/10/100 GB, Doanh nghiệp liên hệ/không giới hạn (dùng thử 14 ngày; dữ liệu seed sửa được qua API, logic không hard-code theo tên/mã gói, ngừng bán bằng `isActive: false` thay vì xoá). `centers` gắn `service_plan_id`, trạng thái vòng đời `trial`/`active`/`locked`, `trial_ends_at` và `subscription_expires_at`. Tạo trung tâm nhận `{ name, slug, servicePlanId, adminEmail, adminFullName, status? }`: slug trùng trả `409 CENTER_SLUG_ALREADY_EXISTS`, gói không tồn tại `404 SERVICE_PLAN_NOT_FOUND`, gói đã ngừng bán `VALIDATION_FAILED`; mặc định trạng thái `trial` với hạn dùng thử/hạn gói theo `trialDays` của gói, tài khoản SUPER_ADMIN đầu tiên nhận mã kích hoạt một lần 48 giờ trả đúng một lần (cùng cơ chế mời tài khoản, mật khẩu ngẫu nhiên không ai biết + cờ buộc đổi tới khi kích hoạt), audit `platform.center_created` cùng transaction. Cập nhật trung tâm từng phần: đổi tên, đổi gói (gói ngừng bán chỉ giữ được nếu đã gán từ trước), `renewDays` 1–3660 gia hạn từ mốc muộn hơn giữa hiện tại và hạn cũ, khóa trung tâm thu hồi mọi phiên của tài khoản thuộc trung tâm và đăng nhập bị từ chối `CENTER_LOCKED` tới khi mở khóa (dữ liệu giữ nguyên, không xoá); audit `platform.center_locked`/`center_unlocked`/`center_renewed`/`center_plan_changed`/`center_updated`, gói có audit `platform.service_plan_created`/`service_plan_updated`. Giới hạn gói kiểm tra ở service: tạo học viên đơn lẻ và từng dòng tạo hàng loạt bị từ chối `409 PLAN_LIMIT_EXCEEDED` (kèm `details.limit/current/resource`) khi số học viên `active` đã chạm `maxActiveStudents` của gói; trung tâm chưa gắn gói hoặc gói không giới hạn không bị chặn, giới hạn cơ sở `maxCampuses` áp dụng từ GĐ2 khi tạo cơ sở (mục 2.15), dung lượng/cờ tính năng áp dụng khi domain tương ứng triển khai. Danh sách phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`. Tài khoản quản trị nền tảng đầu tiên được cấp vai trò `PLATFORM_ADMIN` ngoài API (vận hành trực tiếp trên CSDL khi khởi tạo hệ thống); chưa có hoá đơn phí phần mềm/báo cáo doanh thu nền tảng và cảnh báo sắp chạm giới hạn — thuộc lát cắt sau của tính năng 91.

### 2.25 Quản Lý Khoá Học & Chương Trình Đào Tạo (`course`) — 5 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/courses` | Danh sách khoá học của trung tâm |
| `POST` | `/api/v1/courses` | Tạo mới khoá học (mặc định bản nháp) |
| `GET` | `/api/v1/courses/{id}` | Chi tiết một khoá học |
| `PUT` | `/api/v1/courses/{id}` | Sửa khoá học (từng phần, mã không đổi) |
| `DELETE` | `/api/v1/courses/{id}` | Xoá mềm khoá học |

Đã triển khai cùng môn học ở mục 2.11 (GĐ2, migration `0015_subjects_courses`); ghi danh/mua khoá ở mục 2.7 và video bài học ở mục 2.6 thuộc giai đoạn sau.

### 2.26 Hỏi Đáp Lớp Học (`discussion`) — 9 endpoint

| Method | Path | Mô tả |
| :--- | :--- | :--- |
| `GET` | `/api/v1/classes/{id}/questions` | Danh sách câu hỏi của lớp (ghim trước, mới nhất trước, lọc trạng thái) |
| `POST` | `/api/v1/classes/{id}/questions` | Đặt câu hỏi trong lớp |
| `GET` | `/api/v1/questions/{id}` | Chi tiết câu hỏi kèm câu trả lời (được chấp nhận hiện đầu) |
| `PUT` | `/api/v1/questions/{id}` | Tác giả sửa câu hỏi đang mở; kiểm duyệt ghim/đóng/mở lại |
| `DELETE` | `/api/v1/questions/{id}` | Xoá mềm câu hỏi kèm câu trả lời (tác giả hoặc kiểm duyệt) |
| `POST` | `/api/v1/questions/{id}/answers` | Trả lời câu hỏi |
| `POST` | `/api/v1/questions/{id}/accept-answer` | Chấp nhận một câu trả lời (`answerId: null` để bỏ chấp nhận) |
| `PUT` | `/api/v1/answers/{id}` | Tác giả sửa câu trả lời của mình |
| `DELETE` | `/api/v1/answers/{id}` | Xoá mềm câu trả lời (tác giả hoặc kiểm duyệt) |

Đã triển khai lát cắt hỏi đáp GĐ4 (issue #8, migration `0023_class_discussions`): bảng `class_questions` (lớp, tác giả, tiêu đề/nội dung, trạng thái `open`/`answered`/`closed`, cờ ghim, `accepted_answer_id`) và `class_answers` (câu hỏi + lớp, tác giả, nội dung, cờ được chấp nhận), gắn `center_id`, khoá ngoại tổ hợp chặn chéo tenant và chặn câu trả lời nằm khác lớp với câu hỏi, tối đa một câu trả lời được chấp nhận đang hiệu lực/câu hỏi. Danh sách phân trang mặc định 20/trang, ghim trước rồi mới nhất trước, lọc `status`; chi tiết trả câu trả lời được chấp nhận đầu tiên rồi theo thời gian. Quyền theo ma trận RBAC 3.8: đọc/tạo SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA/STUDENT (TEACHER/TA chỉ lớp phụ trách, STUDENT chỉ lớp đang ghi danh, PARENT/EXAMINER không cấp), kiểm duyệt `discussions:moderate` (ghim, đóng/mở lại, xoá bài của người khác, chấp nhận thay người hỏi) cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm và TEACHER lớp mình dạy — TA trả lời lớp trợ giảng nhưng **không** kiểm duyệt/chấp nhận thay vì quyền xác thực câu trả lời của TA còn là câu hỏi mở mục 7 ma trận RBAC chờ chủ dự án chốt; người hỏi tự chấp nhận câu trả lời cho câu hỏi của mình, sửa câu hỏi khi còn `open`, sửa/xoá bài của mình. Chấp nhận chuyển trạng thái sang `answered`, bỏ chấp nhận (`answerId: null` tường minh, thiếu trường bị từ chối) về `open`, đóng giữ nguyên câu trả lời được chấp nhận, mở lại về `answered` nếu còn câu được chấp nhận; xoá câu trả lời đang được chấp nhận tự bỏ chấp nhận và mở lại câu hỏi `answered`. Câu hỏi đã đóng trả `422 QUESTION_CLOSED` khi trả lời/sửa/chấp nhận, lớp đã huỷ chặn đặt câu hỏi/trả lời, câu hỏi/câu trả lời trung tâm khác, đã xoá mềm hoặc ngoài phạm vi cùng trả `QUESTION_NOT_FOUND`/`ANSWER_NOT_FOUND`/`CLASS_NOT_FOUND`; tài khoản cấp nền tảng bị từ chối. Audit `discussion.question_created`/`question_updated`/`question_moderated`/`question_deleted`/`answer_created`/`answer_updated`/`answer_deleted`/`answer_accepted`/`answer_unaccepted` cùng transaction. Giao diện web `/dashboard/discussions`: chọn lớp, bảng câu hỏi phân trang 20/trang lọc trạng thái, form đặt câu hỏi, chi tiết thảo luận, trả lời, chấp nhận/bỏ chấp nhận, ghim/đóng/mở lại và xoá theo vai trò. **Giới hạn:** chưa realtime, chưa gửi thông báo khi có câu hỏi/câu trả lời mới, chưa hỏi đáp theo bài học/video. Danh mục tăng từ 139 lên 148 endpoint (nhóm discussion 9); view API của Project #12 cần đồng bộ tương ứng qua trình duyệt vì PAT không có quyền Projects.

---

## 3. Bổ Sung Endpoint Theo Giai Đoạn

- **GĐ1 (nền tảng, auth/RBAC):** health/metrics, quản trị vai trò-quyền; nhóm auth/tài khoản mục 2.1 và 2.14 (99 endpoint danh mục) triển khai trong GĐ1–GĐ3 theo ưu tiên trên Project.
- **GĐ2 (dữ liệu nền):** CRUD khoá học/chương/bài giảng/tài liệu, phòng học, cấu hình tích hợp.
- **GĐ3 (lớp/lịch, điểm danh):** CRUD lớp/buổi học, ghi danh, điểm danh QR, đánh giá buổi học.
- **GĐ4 (học tập):** CRUD bài tập, sổ điểm, tiến độ học, Q&A đầy đủ.
- **GĐ5 (coordinator):** churn radar chi tiết, học bù, báo cáo phụ huynh.
- **GĐ6 (giảng viên):** lịch rảnh, sổ sư phạm, ngân hàng bài tập, whiteboard (sau spike).
- **GĐ7 (khảo thí/chứng chỉ):** ngân hàng câu hỏi, lượt thi, hội đồng đồ án, cấp/thu hồi chứng chỉ.
- **GĐ8 (tài chính):** đơn hàng/đối soát, hợp đồng PDF, phiếu lương.
- **GĐ9/App:** đăng ký thiết bị nhận push, phiên bản app tối thiểu, analytics bổ sung.

Mỗi khi thêm endpoint: cập nhật OpenAPI qua `utoipa` trong cùng PR, sinh lại `packages/api-client`, và bổ sung dòng vào danh mục mục 2 nếu endpoint thuộc thiết kế dài hạn.
