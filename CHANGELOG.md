# Changelog

Tất cả những thay đổi đáng chú ý của dự án **LMS Center Platform** sẽ được ghi chép trong tập tin này.
Định dạng tuân thủ theo tiêu chuẩn [Keep a Changelog](https://keepachangelog.com/en/1.0.0/) và quy ước phiên bản [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> **Lưu ý:** Repo hiện ở giai đoạn tài liệu và kế hoạch, chưa có mã nguồn. Các mốc 1.x–2.x dưới đây là **mốc tài liệu thiết kế**, không phải bản phát hành phần mềm. Mọi mô tả về migration, handler hay hạ tầng trong các mốc đó là **thiết kế dự kiến**, chưa tồn tại trong repo.

---

## [Unreleased]

### Added
- GĐ1 quản trị nền tảng & gói dịch vụ (tính năng 91, issue #77): vai trò hệ thống `PLATFORM_ADMIN` cho tài khoản không thuộc trung tâm, tách khỏi 8 vai trò trong trung tâm — quyền `service-plans:read/create/update` + `centers:read/create/update` chỉ cấp cho vai trò này, quản trị nền tảng không có quyền xem dữ liệu nghiệp vụ tenant, admin trung tâm không gán được vai trò `PLATFORM_ADMIN` qua API (`403 PERMISSION_DENIED`); bảng `service_plans` cấu hình linh hoạt (giá tháng VND trống = liên hệ, giới hạn học viên/cơ sở/dung lượng trống = không giới hạn, cờ tính năng JSON boolean, ngày dùng thử) seed 4 gói mẫu Khởi đầu 299.000 ₫/100/1/5 GB, Tăng trưởng 599.000 ₫/300/3/20 GB, Chuyên nghiệp 999.000 ₫/1.000/10/100 GB, Doanh nghiệp liên hệ/không giới hạn; `centers` gắn gói + trạng thái `trial`/`active`/`locked` + hạn dùng thử/hạn gói; 6 endpoint `GET/POST /api/v1/platform/service-plans`, `PUT /api/v1/platform/service-plans/{id}` (từng phần, `null` xoá giá/giới hạn), `GET/POST /api/v1/platform/centers` (tạo trung tâm kèm SUPER_ADMIN đầu tiên + mã kích hoạt một lần 48 giờ, slug trùng `CENTER_SLUG_ALREADY_EXISTS`), `PUT /api/v1/platform/centers/{id}` (đổi tên/khóa-mở/đổi gói/gia hạn `renewDays`, khóa thu hồi mọi phiên của trung tâm và đăng nhập trả `403 CENTER_LOCKED` sau khi mật khẩu đúng); giới hạn học viên hoạt động của gói kiểm tra ở service khi tạo học viên đơn lẻ/từng dòng hàng loạt (`409 PLAN_LIMIT_EXCEEDED` kèm `details.limit/current`), audit `platform.*` cùng transaction, migration `0012_platform_admin_service_plans`, OpenAPI phủ thêm nhóm platform. Danh mục API từ 92 lên 98 endpoint (nhóm platform 6); view API của Project #12 cần thêm 6 dòng tương ứng khi đồng bộ qua trình duyệt. Chưa có hoá đơn phí phần mềm, cảnh báo sắp chạm giới hạn, truy cập hỗ trợ tạm thời và giới hạn cơ sở/dung lượng/cờ tính năng (áp dụng theo domain sau); tài khoản `PLATFORM_ADMIN` đầu tiên cấp ngoài API khi khởi tạo hệ thống.
- GĐ1 OpenAPI sinh từ code bằng `utoipa` 5: tài liệu OpenAPI 3.1 (`backend/src/openapi.rs`) phủ `/health`, `/ready`, toàn bộ 17 endpoint auth (gồm TOTP hai lớp), 11 endpoint admin tài khoản/phiên/nhật ký kiểm toán/liên kết phụ huynh–học viên và 2 endpoint cấu hình website — mỗi operation có mô tả, body/params, envelope thành công/lỗi với mã lỗi ổn định, quyền `resource:action` ở endpoint admin và scheme `bearer_auth` (JWT) cho endpoint cần đăng nhập; DTO derive `ToSchema`, query derive `IntoParams`. Phục vụ tại `GET /api/v1/openapi.json` nhưng tắt mặc định, chỉ mở khi `OPENAPI_ENABLED=true` (sai định dạng backend không khởi động; tắt trả `404 RESOURCE_NOT_FOUND` như route lạ) theo quy tắc bảo mật mục 7 — production tắt trừ khi chủ dự án quyết định tường minh; tài liệu chỉ chứa schema, không secret/thông tin đăng nhập mẫu (có test chặn). Endpoint giai đoạn sau vào tài liệu trong cùng PR triển khai; sinh client TypeScript `packages/api-client` thuộc lát cắt frontend. Không thêm endpoint nghiệp vụ, danh mục API giữ nguyên 92 endpoint.
- GĐ1 xác thực hai lớp TOTP (tính năng 40): `POST /api/v1/auth/two-factor/setup` (đã đăng nhập + xác thực lại mật khẩu, secret 160 bit trả đúng một lần kèm `otpauthUri`, lưu mã hoá AES-256-GCM bằng `TOTP_ENCRYPTION_KEY` 64 ký tự hex fail-fast gắn `user_id`, trạng thái chờ; đã bật trả `409 TWO_FACTOR_ALREADY_ENABLED`), `POST /api/v1/auth/two-factor/confirm` (mã 6 số HMAC-SHA1/30 giây lệch tối đa một chu kỳ mới kích hoạt, ghi chu kỳ đã dùng chống phát lại, thu hồi phiên thiết bị khác), đăng nhập tài khoản đã bật 2FA đúng mật khẩu chỉ nhận `401 TWO_FACTOR_REQUIRED` + challenge token một lần hạn 5 phút (chỉ lưu băm có pepper, cấp mới thu hồi cũ, loại thiết bị chốt từ bước mật khẩu, chưa cấp phiên/token), `POST /api/v1/auth/two-factor/verify` (đúng mã mới cấp phiên theo quy tắc một phiên/loại thiết bị, tiêu challenge nguyên tử, đoán sai đếm nguyên tử đủ 5 lần thu hồi challenge, mọi dạng sai cùng `TWO_FACTOR_INVALID`, vào nhóm giới hạn tần suất auth theo IP), `POST /api/v1/auth/two-factor/disable` (mật khẩu hiện tại + mã hiện tại, xoá secret, thu hồi challenge/phiên khác); `user.twoFactorEnabled` ở `GET /auth/me`/phản hồi token, audit `auth.two_factor_*`, secret/mã không ghi log/audit, migration `0011_two_factor_totp`. Danh mục API từ 88 lên 92 endpoint (nhóm auth 17); view API của Project #12 cần thêm 4 dòng tương ứng khi đồng bộ qua trình duyệt. Chưa có mã khôi phục, quản trị đặt lại 2FA và ép bắt buộc theo vai trò.
- GĐ1 timeout cứng cho mỗi request backend: handler không trả lời trong `REQUEST_TIMEOUT_SECONDS` (mặc định 30 giây, khoảng 1–300, sai khoảng backend không khởi động) bị huỷ và client nhận `504 REQUEST_TIMEOUT` theo envelope thống nhất, vẫn mang `X-Request-Id`/header bảo mật/header CORS đọc được và được ghi metric như mẫu 504; transaction chưa commit bị rollback, thao tác ghi đã commit trước mốc timeout vẫn giữ nguyên nên client kiểm tra trạng thái trước khi thử lại, việc CPU đồng bộ (Argon2) chỉ ngắt ở điểm chờ tiếp theo. Timeout đồng thời giới hạn thời gian tắt êm chờ request đang chạy, thay cho ghi chú "chưa có timeout cứng" ở quan trắc mục 5.1. Không thêm endpoint, danh mục API giữ nguyên 88 endpoint.
- GĐ1 tự đăng ký + xác thực OTP: `POST /api/v1/auth/register` (học viên/phụ huynh tự đặt mật khẩu theo chính sách chung, `role` chỉ nhận `student` mặc định/`parent` — vai trò nhân sự không tự chọn được, `centerSlug` theo quy tắc đăng nhập nhưng phải vào đúng một trung tâm; tài khoản tạo ở trạng thái `pending_verification` với đúng một vai trò `STUDENT`/`PARENT`, chưa đăng nhập được — mật khẩu đúng trả `ACCOUNT_INACTIVE`, sai vẫn `INVALID_CREDENTIALS`; phản hồi luôn `204` chung cho tài khoản vừa tạo/email đang chờ xác thực/email đã tồn tại để không dò được tài khoản như `forgot-password`, đăng ký lại khi đang chờ là đường gửi lại OTP có giới hạn cấp mã im lặng 60 giây/lần, tối đa 5 mã/giờ và không sửa tên/mật khẩu đã lưu) và `POST /api/v1/auth/verify-otp` (OTP 6 số hạn 10 phút, chỉ lưu băm có pepper gắn mục đích + tài khoản, cấp mới thu hồi mã cũ, đoán sai đếm nguyên tử đủ 5 lần thì thu hồi mã, mã sai/hết hạn/đã dùng/email lạ cùng trả `OTP_INVALID` chung; thành công tiêu mã nguyên tử cùng transaction chuyển tài khoản sang `active`, thu hồi mọi mã một lần còn chờ, xoá bộ đếm khoá đăng nhập, audit `auth.registered`/`auth.registration_otp_resent`/`auth.otp_verified`), migration `0010_registration_otp_codes`; mã gốc không trả trong response/không ghi log — chờ nối kênh email/Zalo OA như mã đặt lại mật khẩu, đổi email liên hệ qua OTP thuộc lát cắt hồ sơ sau. Cả hai endpoint vào nhóm giới hạn tần suất auth nhạy cảm theo IP + endpoint. Nhóm auth đủ 13/13 endpoint đã triển khai, danh mục API giữ nguyên 88 endpoint.
- GĐ1 tắt máy êm (graceful shutdown) cho backend: tiến trình nghe `SIGINT` (Ctrl+C) và `SIGTERM` trên Unix (tín hiệu Docker/systemd gửi khi dừng dịch vụ); khi nhận tín hiệu, backend ghi log kèm tên tín hiệu, ngừng nhận kết nối mới và chờ các request đang xử lý hoàn tất (Axum `with_graceful_shutdown`) rồi mới kết thúc với log xác nhận tắt xong, nên deploy/khởi động lại không cắt request giữa chừng. Chưa có timeout cứng trong backend — request treo lâu có thể kéo dài quá trình tắt, giới hạn cuối vẫn do thời gian chờ dừng của Docker/systemd (sau đó `SIGKILL`); ngoài Unix chỉ áp dụng Ctrl+C. Chi tiết ở [quan trắc và SLO](docs/06-operations-customers/observability-and-slo.md) mục 5.1. Không thêm endpoint, danh mục API giữ nguyên 88 endpoint.
- GĐ1 metric vận hành cơ bản: `GET /metrics` dạng text Prometheus gồm `http_server_requests_total` + histogram `http_server_request_duration_seconds` theo method/route template/status (route lạ gom nhãn `unmatched`, nhãn không chứa id/dữ liệu cá nhân), gauge `http_server_requests_in_flight`, `lms_db_pool_connections{state="total"|"idle"}` và `lms_build_info`; middleware ghi số liệu bọc ngoài cùng nên tính cả phản hồi bị giới hạn tần suất/CORS từ chối, lượt scrape không tự đếm. Endpoint tắt mặc định — chỉ mở khi đặt `METRICS_TOKEN` (≥16 ký tự, sai khoảng backend không khởi động, giá trị bị che trong log cấu hình) và scraper gửi Bearer token (so sánh hằng thời gian, thiếu/sai trả `401 AUTHENTICATION_REQUIRED`); không đặt token trả `404 RESOURCE_NOT_FOUND` như route không tồn tại. Bộ đếm trong bộ nhớ tiến trình, đúng cho một bản sao backend; ngăn xếp quan trắc đầy đủ thuộc giai đoạn vận hành sau.
- GĐ1 danh sách phiên của chính mình: `GET /api/v1/auth/sessions` (tính năng 40 quản lý phiên; chỉ phiên của tài khoản trong access token, mới nhất trước, phân trang `page`/`perPage` mặc định 20 tối đa 100 kèm `meta`, trạng thái `active`/`expired`/`revoked` do máy chủ suy ra, cờ `current` cho phiên của thiết bị đang gọi, không trả băm refresh token; xem được cả khi đang bị buộc đổi mật khẩu tạm để chủ tài khoản cắt phiên thiết bị khác). Helper phân trang dùng chung chuyển về `http` cho mọi endpoint danh sách. Danh mục API từ 87 lên 88 endpoint (nhóm auth 13); view API của Project #12 cần thêm một dòng tương ứng khi đồng bộ qua trình duyệt.
- GĐ1 giới hạn tần suất cơ bản cho endpoint auth nhạy cảm: middleware dùng chung đếm theo IP peer thật + từng endpoint trong cửa sổ cố định cho `POST /api/v1/auth/login`, `/forgot-password`, `/reset-password`, `/activate`, `/refresh` (mặc định 30 yêu cầu/60 giây, cấu hình `AUTH_RATE_LIMIT_MAX_REQUESTS`/`AUTH_RATE_LIMIT_WINDOW_SECONDS`, sai khoảng giá trị thì backend không khởi động; trung tâm nhiều người dùng chung một IP NAT có thể nâng ngưỡng); vượt ngưỡng trả `429 RATE_LIMIT_EXCEEDED` kèm `Retry-After` + `error.details.retryAfterSeconds`, thông điệp không lộ ngưỡng nội bộ, phản hồi vẫn mang `X-Request-Id`/header bảo mật và header CORS đọc được, preflight CORS không bị đếm, endpoint ngoài nhóm nhạy cảm không bị giới hạn. Không tin `X-Forwarded-For` khi chưa có cấu hình trusted proxy (header giả không đổi được bucket), yêu cầu không có thông tin kết nối dùng chung bucket `unknown`; bộ đếm trong bộ nhớ tiến trình có dọn bucket hết hạn và chỉ đúng khi chạy một bản sao backend — nhiều bản sao cần bộ đếm dùng chung PostgreSQL/Redis sau. Giới hạn theo IP + endpoint nên `429` ở `forgot-password` giống nhau cho mọi email, không lộ tài khoản tồn tại; khóa đăng nhập theo email + `centerSlug` giữ nguyên như lớp bổ sung.
- GĐ1 cấu hình thương hiệu website: `GET /api/v1/settings/website` công khai nhận `?centerSlug=` tuỳ chọn theo quy tắc đăng nhập (slug chọn trung tâm, không slug lấy trung tâm duy nhất; ưu tiên dòng của trung tâm → dòng mặc định nền tảng → mặc định tích hợp, slug lạ/mơ hồ rơi về mặc định không lộ trung tâm tồn tại, không bao giờ `404`) và `PUT /api/v1/admin/settings/website` quyền `website-settings:update` (chỉ SUPER_ADMIN) ghi theo phạm vi `center_id` của người gọi, SUPER_ADMIN cấp nền tảng sửa dòng mặc định nền tảng; trường vắng mặt giữ nguyên, `null` xoá trường tuỳ chọn, màu hex chuẩn hoá `#rrggbb`, URL asset chỉ `https`/đường dẫn gốc, liên kết mạng xã hội chỉ `https`, điện thoại/hotline chuẩn hoá `+84` về `0` gồm máy bàn và `1900`/`1800`; migration `0009_website_settings` (một dòng/trung tâm + một dòng nền tảng), audit `admin.website_settings_updated` cùng transaction.
- GĐ1 CORS theo allowlist: cấu hình `CORS_ALLOWED_ORIGINS` (danh sách origin chính xác phân tách bằng dấu phẩy, chuẩn hoá chữ thường scheme/host, loại trùng; cấm `*`, path, query và thông tin đăng nhập trong origin — sai định dạng thì backend không khởi động; không đặt = không cho trình duyệt đọc chéo origin). Chỉ origin trong danh sách mới nhận `Access-Control-Allow-Origin` khớp chính xác kèm `Access-Control-Expose-Headers: x-request-id, retry-after` và `Vary: Origin`; preflight hợp lệ (method thuộc GET/POST/PUT/PATCH/DELETE/OPTIONS, header thuộc `authorization`/`content-type`/`x-request-id`/`idempotency-key`) trả `204` với max-age 600 giây, ngoài allowlist không nhận header CORS nào; không phát `Access-Control-Allow-Credentials` vì API xác thực bằng Bearer token, không dựa cookie.
- GĐ1 nền tảng HTTP: middleware mã truy vết — client gửi `X-Request-Id` đúng định dạng (1–64 ký tự `[A-Za-z0-9_-]`) thì máy chủ giữ nguyên, sai định dạng thì thay mã mới không phản chiếu; mọi phản hồi mang header `X-Request-Id` khớp `error.requestId`, kèm header bảo mật nền (`nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Cache-Control: no-store`, CSP `frame-ancestors 'none'`), một dòng log cấu trúc mỗi yêu cầu (chỉ method/path/status/độ trễ, không query/header/body); đường dẫn lạ trả `404 RESOURCE_NOT_FOUND` và sai method trả `405 METHOD_NOT_ALLOWED` theo envelope thống nhất thay cho body mặc định của framework.
- GĐ1 quên/đặt lại mật khẩu: `POST /api/v1/auth/forgot-password` luôn trả `204` chung không lộ tài khoản tồn tại, cấp mã một lần hạn 30 phút (chỉ lưu băm có pepper, cấp mới thu hồi mã cũ, giới hạn cấp mã im lặng, mã gốc không trả trong response/không ghi log — chờ nối kênh email/Zalo OA) và `POST /api/v1/auth/reset-password` tiêu mã nguyên tử cùng transaction đặt mật khẩu/thu hồi mọi phiên và mã một lần còn chờ, migration `0008_password_reset_codes`.
- GĐ1 tạo hàng loạt học viên: `POST /api/v1/admin/students/bulk-import` (quyền `users:create`, phạm vi `center_id`; nhận `{ students: [{ email, fullName }] }` tối đa 50 dòng/lần — client đọc file Excel, máy chủ kiểm tra lại từng dòng; dòng lỗi/trùng email trong lô hoặc đã có trong trung tâm báo lỗi từng dòng `INVALID_EMAIL_FORMAT`/`VALIDATION_FAILED`/`EMAIL_ALREADY_EXISTS` mà không chặn dòng hợp lệ, mỗi tài khoản tạo thành công nhận vai trò `STUDENT` + mã kích hoạt một lần hạn 48 giờ trả đúng một lần; toàn bộ thành công trả `201`, có dòng lỗi trả `422 BULK_IMPORT_PARTIAL_FAILURE` kèm `error.details` chứa kết quả từng dòng gồm mã kích hoạt của dòng đã tạo, audit `admin.student_created` từng tài khoản).
- GĐ1 tạo tài khoản học viên: `POST /api/v1/admin/students` (quyền `users:create` theo ma trận RBAC 3.1, phạm vi `center_id`; nhận `{ email, fullName }`, trường ngoài allowlist như mật khẩu/vai trò bị bỏ qua, tài khoản luôn nhận đúng vai trò `STUDENT`, admin không đặt mật khẩu — mật khẩu ngẫu nhiên không ai biết + cờ `must_change_password` tới khi kích hoạt; mã kích hoạt một lần hạn 48 giờ cấp cùng transaction, mã gốc trả đúng một lần trong response `201`, trùng email trả `EMAIL_ALREADY_EXISTS`, audit `admin.student_created`).
- GĐ1 lời mời kích hoạt tài khoản: `POST /api/v1/admin/users/{id}/invite` (quyền `users:invite`, phạm vi `center_id`, tài khoản khóa trả `409 ACCOUNT_INACTIVE`; mã một lần hạn 48 giờ, cấp lại thu hồi mã cũ chưa dùng, chỉ lưu băm có pepper gắn mục đích, mã gốc trả đúng một lần cho admin bàn giao tới khi có kênh email/Zalo, audit `admin.user_invited`) và `POST /api/v1/auth/activate` (chủ tài khoản tự đặt mật khẩu đầu tiên theo chính sách chung, khác mật khẩu hiện tại; mã sai/hết hạn/đã dùng cùng trả `ACTIVATION_CODE_INVALID`, mật khẩu yếu không tiêu mã; tiêu mã nguyên tử cùng transaction đặt mật khẩu/xoá cờ buộc đổi/thu hồi mọi phiên/xoá bộ đếm khoá đăng nhập, audit `auth.account_activated`), migration `0007_account_invites`.
- GĐ1 liên kết phụ huynh–học viên: `POST /api/v1/admin/parents/link-student` (quyền `parents:link-student` cho SUPER_ADMIN/ACADEMIC_MANAGER, CLASS_COORDINATOR ◐ chờ phạm vi lớp/cơ sở; một phụ huynh liên kết tối đa 20 học viên/lần với quan hệ `father`/`mother`/`guardian`/`other`, kiểm vai trò PARENT/STUDENT và cùng trung tâm, idempotent với cặp đã liên kết), migration `0006_parent_student_links` (xoá mềm, một liên kết đang hoạt động/cặp), audit `admin.parent_student_linked`.
- GĐ1 quản trị tiếp: `POST /api/v1/admin/users/{id}/reset-password` (quyền `users:reset-password`, phạm vi `center_id`, không tự đặt lại cho chính mình), migration `0005_must_change_password` buộc đổi mật khẩu tạm ở lần đăng nhập sau (`user.mustChangePassword` ở login/`GET /auth/me`, endpoint cần quyền trả `403 PASSWORD_CHANGE_REQUIRED` tới khi tự đổi), thu hồi mọi phiên + xoá bộ đếm khoá đăng nhập của tài khoản, audit `admin.user_password_reset`.
- GĐ1 chống dò mật khẩu: migration `0004_login_lockout` (bộ đếm theo email + centerSlug đã thử, email không tồn tại cũng khóa như tài khoản thật), khóa tạm đăng nhập mặc định 5 lần sai/15 phút cấu hình qua `LOGIN_MAX_FAILED_ATTEMPTS`/`LOGIN_LOCKOUT_MINUTES`, trả `ACCOUNT_LOCKED` (429) kèm `Retry-After` + `error.details.retryAfterSeconds`, mật khẩu đúng xóa bộ đếm, audit `auth.login_failed`/`auth.login_locked`.
- GĐ1 quản trị tiếp: `GET /api/v1/admin/audit-logs` (quyền `audit-logs:read`, phân trang/lọc theo hành động, đối tượng, người thực hiện, phạm vi trung tâm) và `GET /api/v1/admin/users/{id}/sessions` (phiên thiết bị kèm trạng thái active/expired/revoked, không lộ băm refresh token).
- GĐ1 RBAC + quản trị tài khoản: migration `0003_rbac_permissions` (bảng `permissions`/`role_permissions`, seed 8 vai trò hệ thống, SUPER_ADMIN giữ mọi quyền đã seed), kiểm quyền từ CSDL ở từng yêu cầu (`403 PERMISSION_DENIED`, thu hồi có hiệu lực ngay), `GET/POST /api/v1/admin/users`, `PUT /api/v1/admin/users/{id}/roles`, `PUT /api/v1/admin/users/{id}/status` (khóa thu hồi mọi phiên), phạm vi theo `center_id`, envelope danh sách kèm `meta` phân trang.
- GĐ1 auth tiếp: `PUT /api/v1/auth/me` (sửa họ tên), `POST /api/v1/auth/change-password` (kiểm mật khẩu hiện tại, chính sách mật khẩu mới, thu hồi mọi phiên), `DELETE /api/v1/auth/sessions/{id}` (thu hồi phiên thiết bị của chính mình).
- **GĐ1 auth (16/12/2026):** endpoint `POST /api/v1/auth/login`, `POST /api/v1/auth/refresh` (xoay refresh token, phát hiện dùng lại thì thu hồi mọi phiên), `POST /api/v1/auth/logout`, `GET /api/v1/auth/me`; mật khẩu Argon2id, JWT access token HS256 ghim thuật toán (mặc định 15 phút), refresh token lưu dạng băm có pepper, giới hạn một phiên mỗi loại thiết bị, envelope/mã lỗi thống nhất, audit log đăng nhập/đăng xuất/dùng lại token; cấu hình bắt buộc `JWT_SIGNING_KEY`/`REFRESH_TOKEN_PEPPER` (fail-fast khi thiếu/yếu); migration `0002_refresh_token_rotation`; sửa Dockerfile backend thiếu `migrations/` và `Cargo.lock`.
- Bổ sung BRD, user stories/use cases, module detail/class diagram, test cases cốt lõi; cập nhật mục lục docs.
- Mục lục tài liệu theo nhóm [01]–[07] tại `docs/README.md`; kiểm tra 474 liên kết nội bộ, 0 liên kết hỏng.
- Gói dịch vụ mẫu ban đầu 4 gói theo mặt bằng thị trường, dữ liệu demo hư cấu đổi tên, ngân sách ASVS Level 3/kiểm thử xâm nhập là chi phí nội bộ không tính vào giá bán.
- Chốt Pinia/VeeValidate+Zod/Storybook, prototype kiểm thử người dùng, OWASP ASVS Level 3 + kiểm thử xâm nhập độc lập, onboarding/demo/SLA hỗ trợ, ước lượng/RACI.
- Chốt gói dịch vụ cấu hình linh hoạt cho đơn vị kinh doanh, mục tiêu năm đầu 5 trung tâm, giới hạn phiên mobile 1/tablet 1/PC 1, DevOps trực vận hành với kênh cảnh báo và SLA sự cố P1/P2/P3.
- ADR-0012: chủ dự án duyệt chính sách hoàn tiền, bảo lưu, dữ liệu trẻ em và quyền TA còn lại.
- Chốt phạm vi MVP đầy đủ tính năng cốt lõi, AI nâng cao phase sau; mô hình thương mại công ty chủ quản bán phần mềm cho công ty/trường học khác với khu vực quản lý tenant/gói dịch vụ/giới hạn riêng.
- Phân phối cải thiện review liên phòng ban vào từng tài liệu cụ thể (risk-register, support-and-training, deployment-and-operations, security-testing-plan, frontend-requirements, backend-rules, coding-readiness-checklist); ghi rõ hệ thống multi-tenant phục vụ trẻ em/học sinh/sinh viên/người đi làm; đề xuất chính sách hoàn tiền/bảo lưu, dữ liệu trẻ em và quyền TA còn lại chờ duyệt. Bỏ file review riêng.
- Review 360 độ của Hội đồng thẩm định liên phòng ban vào `docs/company-review-improvements.md` mục 13 (Readiness Score, nhận xét 8 nhóm vai trò, câu hỏi Blocker/High/Medium, kế hoạch hành động ưu tiên).
- Rà soát liên bộ phận (`docs/company-review-improvements.md`): cải thiện kinh doanh/sản phẩm/UX/FE/BE/QA/bảo mật-pháp lý/DevOps/dữ liệu-AI/CS-bán hàng/quản lý dự án và 5 ưu tiên cao nhất.
- Đối chiếu checklist frontend chuyên nghiệp vào `docs/02-design-frontend/frontend-requirements.md` mục 15 (performance/rendering, forms/validation, security/auth token, accessibility/responsive, design system, testing/observability).
- Đối chiếu checklist thiết kế backend chuyên nghiệp vào `docs/03-backend-data/backend-rules.md` mục 16 (domain/data, API contract, AuthN/AuthZ ABAC phạm vi, consistency/concurrency, cache/async, security, observability RED/USE + graceful shutdown, testing/deployment, quy trình thiết kế tính năng, trade-off minh bạch).
- Bảng quy tắc validation dùng chung FE/BE (`docs/02-design-frontend/validation-rules.md`) theo từng loại dữ liệu, liên kết từ README, backend-rules và ui-design-rules.
- **Quyết định sản phẩm/tích hợp 16/12/2026 ([ADR-0011](docs/adr/0011-product-and-integration-decisions.md)):** thiết kế đa trung tâm (dữ liệu có `center_id`/tenant scope, cách ly giữa trung tâm) nhưng MVP vận hành 1 trung tâm; kênh thông báo thật đầu tiên email + Zalo OA (SMS/push sau); webhook thanh toán Casso; video bài học YouTube unlisted trước, tự host sau qua adapter nguồn video; AI chấm code qua adapter đa nhà cung cấp Gemini/Muse/custom provider với giới hạn chi phí/dữ liệu gửi ra; TA được điểm danh thay giáo viên, chấm bài và xem điểm trong lớp phụ trách (quyền TA khác giữ chờ duyệt). Sáu câu hỏi mở tương ứng đã đóng trong checklist sẵn sàng code, sổ rủi ro và các tài liệu liên quan.

- **Bộ documentation chuẩn bị trước khi code 16/12/2026:** thêm nguyên tắc thiết kế toàn hệ thống, chỉ mục truy vết functional requirement 90 tính năng, yêu cầu phi chức năng đo được, từ điển thuật ngữ, ma trận phân quyền RBAC, danh mục mã lỗi API, quy tắc cơ sở dữ liệu, quy tắc + kế hoạch kiểm thử bảo mật (OWASP ASVS/API Security Top 10), quyền riêng tư, quy trình Git/review, checklist sẵn sàng code, tiêu chí nghiệm thu MVP, triển khai/vận hành, quan trắc/SLO, tích hợp bên ngoài, di trú/nhập dữ liệu, phát hành app, hỗ trợ/đào tạo, sự kiện analytics, quy tắc nền tảng dùng chung và sổ rủi ro; bổ sung sơ đồ Mermaid đăng nhập/ghi danh-thanh toán, rà soát UI (accessibility/responsive/hiệu năng/tương thích) và backend (tải/độ tin cậy/backup/quan trắc/hợp đồng API).
- **Đồng bộ tài liệu 16/12/2026:**
  - Thêm [docs/ui-design-rules.md](docs/02-design-frontend/ui-design-rules.md) (quy tắc thiết kế UI, bảng dữ liệu mặc định 20 dòng/trang, quy tắc component Error/Alert/Icon/Kbd/Skeleton/Pagination/Modal/Toast/Editor), [docs/frontend-requirements.md](docs/02-design-frontend/frontend-requirements.md) (requirement chi tiết 73 component) và [docs/backend-rules.md](docs/03-backend-data/backend-rules.md) (system design, design pattern, kiến trúc module Rust, bảo mật, vận hành).
  - Bổ sung 18 endpoint xác thực/tài khoản vào [docs/api-specification.md](docs/03-backend-data/api-specification.md) (đăng ký, OTP, kích hoạt, quên/đặt lại/đổi mật khẩu, refresh/logout, hồ sơ cá nhân, thu hồi phiên, tạo học viên, tạo hàng loạt từ Excel/theo lớp, admin đặt lại mật khẩu, lời mời kích hoạt, liên kết phụ huynh, xem phiên đăng nhập); danh mục API từ 69 lên **87 endpoint**.
  - Ghi nhận tính năng bổ sung **32–90** vào [docs/requirements.md](docs/01-product/requirements.md) mục 5 (CRM tuyển sinh, công nợ/trả góp, Zalo OA, import Excel, 2FA, workflow phê duyệt, AI tutor, yêu cầu phi chức năng, quản lý tài khoản học viên/tạo hàng loạt...); tổng danh mục tính năng **90 mục**, chi tiết theo dõi tại GitHub Project #12 và issue từng tính năng.

### Changed
- README viết lại chuyên nghiệp và trung thực trạng thái docs-only: tính năng nổi bật, kiến trúc/tech stack, cấu trúc monorepo dự kiến, bảng tài liệu đầy đủ, kế hoạch/Project, quy ước đóng góp, giấy phép; không có hướng dẫn chạy code hay thông tin đăng nhập mặc định.
- Đồng bộ phân trang toàn bộ tài liệu: mặc định **20 dòng/trang**, chọn 20/50/100 (API `perPage`, bảng dữ liệu UI, DESIGN.md, ADR-0007).
- Liên kết chéo giữa README, DESIGN.md, requirements, architecture, api-specification, ui-design-rules, frontend-requirements, backend-rules, conventions, test-plan, user-flows và llms.txt.

### Added
- **Quyết định kiến trúc 15/12/2026:**
  - Backend chuyển sang **Rust (Axum + Tokio + sqlx + PostgreSQL)** theo [ADR-0008](docs/adr/0008-rust-backend-axum-sqlx.md), thay thế ADR-0001 (Go-chi/blueprint go8).
  - Làm đủ ba bề mặt **web (Nuxt 4 + Nuxt UI v4), desktop app (Tauri 2), mobile app (Tauri 2, dự phòng Capacitor)** theo [ADR-0009](docs/adr/0009-multi-platform-web-desktop-mobile.md), dùng chung monorepo `backend/`, `apps/web|desktop|mobile`, `packages/ui|api-client|shared`.
  - Quy ước mã nguồn: mọi định danh và comment trong code viết tiếng Anh chuyên nghiệp, tiếng Việt chỉ cho chuỗi hiển thị và tài liệu — xem [docs/conventions.md](docs/05-quality-process/conventions.md).
  - Kế hoạch phát triển chuyển lên [GitHub Project](https://github.com/users/thang1834/projects/12) và các issue #1–#15 (epic #1, giai đoạn GĐ0–GĐ9, desktop #14, mobile #15).
  - Thêm tập tin `LICENSE` (MIT) và `docs/05-quality-process/conventions.md`.

### Changed
- README viết lại đúng trạng thái docs-only, bỏ hướng dẫn chạy và thông tin đăng nhập mặc định của hệ thống chưa tồn tại.
- **Digital Whiteboard:** Tạm hoãn giải pháp Excalidraw qua IFrame (ADR-0003 ở trạng thái `Deferred`) để ưu tiên tìm kiếm giải pháp tương thích sâu với Nuxt UI / Vue 3.

### Removed
- Xoá `lms-center-platform.md` và `docs/implementation-plan.md` vì trùng lặp với GitHub Project và các issue giai đoạn; kế hoạch từ nay chỉ theo dõi một nơi.

### Planned
- Triển khai theo các giai đoạn trong GitHub Project, chỉ bắt đầu khi chủ dự án yêu cầu.
- Tích hợp cổng thanh toán trực tiếp VNPay & Momo song song với VietQR.
- Cổng thi trắc nghiệm trực tuyến chống gian lận qua WebRTC Proctored Camera.
- Nghiên cứu và triển khai giải pháp Bảng vẽ kỹ thuật số thuần Vue 3 (Vue-native Whiteboard) thay thế cho Excalidraw/React IFrame.

---

## [2.8.0] - 2026-09-23 (mốc tài liệu)

### Added
- **Thiết kế Class Coordinator Operations & Student Care CRM:**
  - Bảng điều hành ca học hôm nay `/coordinator/today` kèm bộ lọc theo cơ sở chi nhánh và trạng thái ca học.
  - Check-in Watchdog cảnh báo khi giảng viên/trợ giảng chưa check-in sau 10 phút vào lớp.
  - Broadcast thông báo khẩn một chạm qua Zalo OA, Mobile Push và SMS khi có sự cố.
  - Hồ sơ chăm sóc học viên và can thiệp nguy cơ bỏ học (`student_care_logs`) tích hợp Churn Radar.
  - Quy trình chuyển lớp và bảo lưu khóa học 2 cấp (`class_transfers`), tự động tính học phí bảo lưu (`reservedCredit`) và giải phóng ghế ngồi.
  - Quản lý biên bản sự cố phòng học & thiết bị (`session_incidents`), tự động cấp link Meet chuyển sang học Online.
  - Sổ liên lạc điện tử (`coordinatorNote`) và quản lý bàn giao học liệu đầu khóa (`student_materials`).
- **Thiết kế CSDL:** bổ sung các bảng vận hành/chăm sóc vào ERD, tổng số bảng thiết kế lên **59 bảng** (100% 6 audit fields & soft delete policy). Các migration tương ứng là kế hoạch, chưa tồn tại.
- **Thiết kế API:** bổ sung nhóm endpoint vận hành lớp vào đặc tả API.
- **QA & Test Cases:** bổ sung Nhóm 11 Test Cases (`TC-COORD-SHIFT-01` đến `TC-COORD-MATERIAL-01`).

---

## [2.7.0] - 2026-09-23 (mốc tài liệu)

### Added
- **Thiết kế Teacher Portal Advanced & Live Class Cockpit:**
  - Khoang lái lớp học trực tuyến một chạm khởi động lớp, tự động check-in giảng viên và mở Meet/Zoom.
  - Bảng vẽ kỹ thuật số tương tác, autosave và xuất bản PDF tự động sau ca học (giải pháp cụ thể đang tạm hoãn, xem ADR-0003).
  - Quick Mini Poll 2 phút đo lường mức độ tiếp thu bài giảng kèm biểu đồ kết quả thời gian thực.
  - Trợ lý AI Code Review phân tích bài nộp và gợi ý bản nháp nhận xét sư phạm.
  - Trình ghi âm nhận xét giọng nói (Voice Note 30s–2m) lưu trữ trên MinIO/S3.
  - Hộp thư Q&A tập trung thu gom thắc mắc từ video và bài tập, kho câu trả lời mẫu (Snippets) và phân công Trợ giảng kèm SLA 2 giờ.
  - Chợ dạy thay ngang hàng (`substitute_requests`) và quản lý khung giờ rảnh hàng tuần (`teacher_availabilities`).
  - Sổ tay sư phạm bảo mật (`student_pedagogical_notes`) và ngân hàng đề bài mẫu cá nhân (`assignment_banks`).
- **Thiết kế CSDL:** bổ sung 8 bảng mới vào ERD (bảng 48–55).

---

## [2.6.0] - 2026-09-23 (mốc tài liệu)

### Added
- **Thiết kế Super Admin System Management & Website Customization:**
  - Quản trị cấu hình nhận diện website: Favicon, Logo, màu sắc Header/Footer, SEO Meta tags, Hotline trung tâm.
  - Quản lý người dùng tập trung: phân quyền RBAC động, khóa/mở tài khoản, reset mật khẩu, lịch sử đăng nhập.
  - Phân hệ quản lý đa cơ sở chi nhánh (`campuses`) và phòng học (`rooms`), chống trùng lịch phòng học.
  - Lên lịch học bù & dạy bù ghép lớp song song hoặc kèm 1-1 với trợ giảng (`makeup_sessions`).
  - Khảo thí & Ngân hàng câu hỏi trắc nghiệm tự động (`question_banks`, `quizzes`, `quiz_attempts`).
  - Radar phát hiện học viên có nguy cơ bỏ học (Churn Radar) và Hợp đồng đào tạo điện tử xuất PDF (`contracts`).

---

## [2.5.0] - 2026-09-23 (mốc tài liệu)

### Added
- **Thiết kế hạ tầng OpenTelemetry Observability:**
  - OTel Collector, Jaeger (Distributed Tracing), Prometheus (Application Metrics) và Grafana Dashboard.
  - Tracing cho incoming HTTP requests kèm W3C Trace Context propagation.
  - Log correlation tiêm `trace_id` và `span_id` vào structured logger gửi Loki.

---

## [2.0.0] - 2026-09-22 (mốc tài liệu)

### Added
- Thiết kế kiến trúc backend phân tầng (sau này được thay thế bởi ADR-0008 chọn Rust).
- Thiết kế Dynamic RBAC 8 roles với các bảng `roles`, `permissions`, `role_permissions`, `user_roles`.
- Thiết kế trình phát video chống tua (Anti-Seeking Video Player) kèm heartbeat 5s và xác thực tiến độ.
- Thiết kế cổng mua khóa học trực tuyến & thanh toán VietQR động (Napas247) tự động kích hoạt qua Webhook.
- Thiết kế hội đồng chấm đồ án tốt nghiệp (Capstone Project Defense) theo Rubric 4 tiêu chí.
- Thiết kế hệ thống thông báo tự động (Notification Engine) qua SMS, Push và Zalo OA.

---

## [1.0.0] - 2026-09-20 (mốc tài liệu)

### Added
- Khởi tạo dự án LMS Center Platform ở giai đoạn tài liệu.
- Tài liệu đặc tả yêu cầu người dùng (SRS) phiên bản ban đầu.
- Bản đặc tả thiết kế giao diện `DESIGN.md` và mã màu Design Tokens.
<!-- auto flow verified -->
