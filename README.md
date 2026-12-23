# LMS Center Platform

Hệ thống quản lý học tập, giảng viên và vận hành đào tạo đa hình thức
(offline, online, hybrid) cho trung tâm đào tạo — trọng tâm công nghệ thông
tin, mở rộng được cho ngoại ngữ, thiết kế và quản trị. Một backend API phục
vụ ba bề mặt **web, desktop và mobile** cho 8 vai trò: `SUPER_ADMIN`,
`ACADEMIC_MANAGER`, `CLASS_COORDINATOR`, `TEACHER`, `TA`, `EXAMINER`,
`STUDENT`, `PARENT`.

> **Trạng thái hiện tại (19/12/2026): đang triển khai theo giai đoạn, chưa
> deploy.** Mã nguồn backend Rust (Axum + PostgreSQL), web Nuxt 4 và khung
> Tauri 2 đã có trong repo; GĐ1–GĐ8 đã gộp vào `main`, GĐ9 (thông báo,
> phân tích vận hành, sao lưu/DR, bảo mật, E2E) và các tính năng bổ sung
> 92–103 đang được bổ sung theo lát cắt, mới nhất là quản trị chi phí vận
> hành (#209), công việc nội bộ & SLA (#210) và tìm kiếm toàn cục &
> thao tác nhanh Ctrl/Cmd+K (tính năng 61), CRM tuyển sinh & phễu
> lead (tính năng 32), khảo sát hài lòng & NPS (tính năng 45), quyền
> riêng tư & đồng ý dữ liệu phụ huynh (tính năng 41), workflow phê
> duyệt dùng chung (tính năng 52), cấu hình quy tắc nghiệp vụ
> (tính năng 53), đơn nghỉ phép giáo viên/TA (tính năng 37), thư viện
> tài liệu có phiên bản & phân quyền (tính năng 43), hồ sơ học viên
> 360° (tính năng 39), báo cáo quản trị & lợi nhuận theo lớp
> (tính năng 48), đào tạo người dùng, hướng dẫn theo vai trò &
> hỗ trợ trong ứng dụng (tính năng 86), đo lường sản phẩm theo
> danh mục sự kiện đóng (tính năng 88) chấm công ca hành chính
> & KPI nhân sự theo tháng (tính năng 55), tuyển dụng
> & đào tạo giáo viên (tính năng 56), lộ trình học
> cá nhân hóa (tính năng 57), cộng đồng học viên,
> forum & sự kiện/workshop (tính năng 58), bán lẻ
> & kho (tính năng 59), thẻ học viên & kiểm soát
> ra vào (tính năng 60) và AI tutor theo giáo trình
> trích xuất cục bộ, chưa gọi AI ngoài (tính năng 62).
> Hệ thống **chưa deploy**,
> chưa kiểm chứng
> đầu-cuối với PostgreSQL thật, trình duyệt thật, Casso thật hay bản Tauri
> thật; các mục còn lại trong danh mục vẫn là thiết kế đích chưa làm.

## Tính năng nổi bật

Danh mục gồm **31 phân hệ gốc**, **tính năng bổ sung 32–91** và **92–103**
(tổng 103 mục trên kế hoạch, theo dõi tại GitHub Project #12), trong đó
nổi bật:

- **Phân quyền động (Dynamic RBAC)** 8 vai trò, kiểm quyền theo phạm vi dữ
  liệu, chống IDOR, 2FA cho quản trị/giáo vụ.
- **Xếp lớp & lịch học linh hoạt:** lịch lặp, dời buổi, đổi phòng/link học,
  chống trùng phòng và trùng giáo viên, học bù/dạy bù, sàn dạy thay.
- **Vận hành lớp & chăm sóc học viên:** bảng ca học hôm nay, cảnh báo giáo
  viên muộn/vắng, nhật ký chăm sóc, radar nguy cơ bỏ học, chuyển lớp/bảo
  lưu, sổ liên lạc điện tử, hồ sơ học viên 360°.
- **Tài khoản học viên đầy đủ vòng đời:** đăng ký, xác thực OTP, kích hoạt
  bằng mã mời, quên/đặt lại/đổi mật khẩu, tạo lẻ và **tạo hàng loạt theo
  lớp từ Excel**, liên kết phụ huynh.
- **Học tập:** bài tập với Monaco Editor, chấm điểm, video chống tua, khảo
  thí trắc nghiệm tự động, hội đồng chấm đồ án, chứng chỉ số xác thực công
  khai, hộp thư hỏi đáp và điều phối trợ giảng.
- **Cổng giảng viên:** live class cockpit, quick poll, bảng trắng, AI hỗ trợ
  chấm code, nhận xét giọng nói, ngân hàng bài tập mẫu.
- **Tài chính:** cửa hàng khoá học, thanh toán VietQR qua webhook Casso, giảm
  giá/voucher, học phí–công nợ–trả góp, hợp đồng điện tử PDF, bậc lương và
  bảng lương giáo viên.
- **Tuyển sinh & tăng trưởng:** CRM phễu lead, chatbot tư vấn, lịch hẹn học
  thử, referral/điểm thưởng, khảo sát NPS.
- **Thông báo đa kênh:** email và Zalo OA là kênh thật đầu tiên (SMS/push
  sau) cho nhắc lịch, báo vắng, nhắc học phí — [ADR-0011](docs/adr/0011-product-and-integration-decisions.md).

Chi tiết từng phân hệ ở [đặc tả yêu cầu](docs/01-product/requirements.md); trạng thái,
giai đoạn và ưu tiên của từng tính năng ở
[GitHub Project #12](https://github.com/users/thang1834/projects/12).

## Kiến trúc và công nghệ

| Thành phần | Công nghệ | Ghi chú |
| --- | --- | --- |
| Backend | Rust (Axum + Tokio + sqlx) + PostgreSQL | Modular monolith theo domain, OpenAPI bằng `utoipa` — [ADR-0008](docs/adr/0008-rust-backend-axum-sqlx.md), [quy tắc backend](docs/03-backend-data/backend-rules.md) |
| Web | Nuxt 4 + Nuxt UI v4 | SSR trang công khai, SPA dashboard, mọi vai trò — [ADR-0006](docs/adr/0006-nuxt-4-and-nuxt-ui-v4-frontend-foundation.md) |
| Desktop app | Tauri 2 (Windows/macOS/Linux) | Quản trị, vận hành lớp, giảng viên; auto-update, in ấn, thông báo hệ thống |
| Mobile app | Tauri 2 (iOS/Android) | Học viên, phụ huynh, giảng viên/TA; push, QR điểm danh, ghi âm; dự phòng Capacitor nếu spike không đạt — [ADR-0009](docs/adr/0009-multi-platform-web-desktop-mobile.md) |

Ba bề mặt dùng chung một backend API `/api/v1` (danh mục hiện tại
**552 hàng endpoint (548 method+path duy nhất)**) và một codebase giao diện Vue. Thứ tự ra mắt dự kiến: web
trước trong MVP (GĐ0–GĐ3 cộng thông báo tối thiểu), rồi desktop và mobile.

### Cấu trúc monorepo dự kiến

```text
backend/            # Rust API (Axum + sqlx), module theo domain
apps/
  web/              # Nuxt 4
  desktop/          # Tauri 2 (Windows/macOS/Linux)
  mobile/           # Tauri 2 (iOS/Android)
packages/
  ui/               # Design system Vue dùng chung
  api-client/       # Client TypeScript sinh từ OpenAPI
  shared/           # Type, hằng số, tiện ích dùng chung
docs/               # Tài liệu thiết kế (thư mục hiện có)
DESIGN.md           # Design tokens
```

Cấu trúc trên là thiết kế đích; `backend/`, `apps/web/` và `packages/` đã có mã nguồn, app Tauri desktop/mobile đang được bổ sung theo lát cắt riêng và chưa kiểm chứng bản thật.

## Tài liệu

Mục lục tài liệu theo nhóm [01]–[07]: [docs/README.md](docs/README.md).

| Tài liệu | Nội dung |
| --- | --- |
| [docs/requirements.md](docs/01-product/requirements.md) | Đặc tả yêu cầu (SRS): 31 phân hệ gốc, tính năng bổ sung 32–91 và 92–103, user stories |
| [docs/architecture.md](docs/03-backend-data/architecture.md) | Kiến trúc hệ thống, ERD 59 bảng thiết kế, ma trận RBAC |
| [docs/api-specification.md](docs/03-backend-data/api-specification.md) | Quy ước API và danh mục 552 hàng endpoint (548 method+path duy nhất) |
| [docs/backend-rules.md](docs/03-backend-data/backend-rules.md) | Quy tắc backend Rust: system design, design pattern, module, bảo mật, vận hành |
| [docs/validation-rules.md](docs/02-design-frontend/validation-rules.md) | Quy tắc validation dùng chung FE/BE theo từng loại dữ liệu |
| [DESIGN.md](DESIGN.md) | Design tokens, theme, thành phần giao diện đặc thù |
| [docs/ui-design-rules.md](docs/02-design-frontend/ui-design-rules.md) | Quy tắc thiết kế UI: bố cục, bảng dữ liệu (20 dòng/trang), biểu mẫu, trạng thái, accessibility |
| [docs/frontend-requirements.md](docs/02-design-frontend/frontend-requirements.md) | Requirement frontend chi tiết tới từng component |
| [docs/user-flows.md](docs/01-product/user-flows.md) | Luồng thao tác người dùng và wireframe màn hình chính |
| [docs/test-plan.md](docs/05-quality-process/test-plan.md) | Chiến lược kiểm thử và test case nghiệp vụ |
| [docs/design-principles.md](docs/02-design-frontend/design-principles.md) | Nguyên tắc thiết kế toàn hệ thống: sản phẩm, UI/UX, backend, dữ liệu, bảo mật, vận hành |
| [docs/functional-requirements-index.md](docs/01-product/functional-requirements-index.md) | Chỉ mục truy vết 103 tính năng tới giai đoạn, ưu tiên, nhóm API, loại kiểm thử |
| [docs/nonfunctional-requirements.md](docs/05-quality-process/nonfunctional-requirements.md) | Yêu cầu phi chức năng đo được: hiệu năng, khả dụng, bảo mật, accessibility, chi phí |
| [docs/glossary.md](docs/01-product/glossary.md) | Từ điển thuật ngữ nghiệp vụ Việt → Anh cho code/API/CSDL |
| [docs/rbac-permission-matrix.md](docs/04-security-privacy/rbac-permission-matrix.md) | Ma trận phân quyền resource × action × 8 vai trò × phạm vi dữ liệu |
| [docs/api-error-codes.md](docs/03-backend-data/api-error-codes.md) | Danh mục mã lỗi API, HTTP status, thông điệp tiếng Việt, hướng xử lý client |
| [docs/database-rules.md](docs/03-backend-data/database-rules.md) | Quy tắc cơ sở dữ liệu: đặt tên, audit/soft delete, migration, chỉ mục, transaction |
| [docs/security-rules.md](docs/04-security-privacy/security-rules.md) | Quy tắc bảo mật: mô hình đe dọa, auth/2FA, IDOR, upload, bí mật, audit |
| [docs/security-testing-plan.md](docs/04-security-privacy/security-testing-plan.md) | Kế hoạch kiểm thử bảo mật OWASP ASVS + API Security Top 10, tiêu chí chặn phát hành |
| [docs/privacy-and-compliance.md](docs/04-security-privacy/privacy-and-compliance.md) | Quyền riêng tư, consent phụ huynh, lưu trữ/xuất/xóa dữ liệu |
| [docs/git-and-review-rules.md](docs/05-quality-process/git-and-review-rules.md) | Quy trình Git, PR, merge gate, CI, cập nhật Project/issue |
| [docs/coding-readiness-checklist.md](docs/05-quality-process/coding-readiness-checklist.md) | Cổng sẵn sàng trước khi code và cổng chất lượng UI/backend/bảo mật |
| [docs/mvp-acceptance-criteria.md](docs/01-product/mvp-acceptance-criteria.md) | Tiêu chí nghiệm thu MVP GĐ0–GĐ3, kịch bản UAT theo vai trò |
| [docs/deployment-and-operations.md](docs/06-operations-customers/deployment-and-operations.md) | Triển khai, biến môi trường, rollback, backup/restore, runbook sự cố |
| [docs/observability-and-slo.md](docs/06-operations-customers/observability-and-slo.md) | Log/metric/tracing, cảnh báo, SLO, chi phí vận hành |
| [docs/external-integrations.md](docs/03-backend-data/external-integrations.md) | Tích hợp VietQR/webhook, Zalo/SMS/email/push, Meet/Zoom, hóa đơn, AI |
| [docs/data-migration-and-import.md](docs/06-operations-customers/data-migration-and-import.md) | Mẫu Excel, tạo hàng loạt, chống trùng, đối chiếu, chạy song song |
| [docs/app-release-rules.md](docs/06-operations-customers/app-release-rules.md) | Phát hành desktop/mobile: ký số, auto-update, store, phiên bản tối thiểu |
| [docs/support-and-training.md](docs/06-operations-customers/support-and-training.md) | Hướng dẫn theo vai trò, đào tạo, FAQ, tiếp nhận lỗi, SLA hỗ trợ |
| [docs/analytics-events.md](docs/06-operations-customers/analytics-events.md) | Danh mục sự kiện đo lường sản phẩm, nguyên tắc tối thiểu hóa dữ liệu |
| [docs/platform-rules.md](docs/03-backend-data/platform-rules.md) | Quy tắc nền tảng dùng chung: tìm kiếm, cache, job/outbox, feature flag, rate limit |
| [docs/risk-register.md](docs/06-operations-customers/risk-register.md) | Sổ rủi ro, quyết định phạm vi MVP, câu hỏi mở |
| [docs/conventions.md](docs/05-quality-process/conventions.md) | Quy ước mã nguồn, thuật ngữ Việt → Anh, commit/PR |
| [docs/adr/](docs/adr/) | Quyết định kiến trúc ADR-0001 đến ADR-0012 |
| [CHANGELOG.md](CHANGELOG.md) | Lịch sử thay đổi tài liệu và kế hoạch |
| [llms.txt](llms.txt) | Tóm tắt dự án cho công cụ AI |

## Kế hoạch phát triển

Kế hoạch chỉ theo dõi ở một nơi để tránh đối chiếu hai bản:

- [GitHub Project #12 — LMS Center Platform](https://github.com/users/thang1834/projects/12):
  board tổng quan, lộ trình theo giai đoạn, danh mục 103 tính năng, bảng
  endpoint API (nhóm/role/method/path), MVP & ưu tiên, theo nền tảng.
- [Epic #1](https://github.com/thang1834/lms/issues/1) và các issue giai
  đoạn GĐ0–GĐ9 cùng issue desktop/mobile; tính năng bổ sung có issue riêng.
- MVP dự kiến: GĐ0 (chuẩn hoá quyết định) → GĐ1 (nền tảng, auth/RBAC) →
  GĐ2 (dữ liệu nền) → GĐ3 (lớp/lịch/ghi danh, điểm danh/đánh giá) cộng
  thông báo tối thiểu. Chưa gắn lịch ngày tháng.

## Quy ước đóng góp và mã nguồn

- Mọi định danh (biến, hàm, type, module, file, bảng/cột cơ sở dữ liệu,
  trường API) và mọi comment trong code viết **tiếng Anh chuyên nghiệp**;
  tiếng Việt chỉ cho chuỗi hiển thị người dùng (i18n) và tài liệu. Chi tiết:
  [docs/conventions.md](docs/05-quality-process/conventions.md).
- Backend tuân thủ [docs/backend-rules.md](docs/03-backend-data/backend-rules.md); giao diện
  tuân thủ [docs/ui-design-rules.md](docs/02-design-frontend/ui-design-rules.md) và
  [docs/frontend-requirements.md](docs/02-design-frontend/frontend-requirements.md).
- Thay đổi tài liệu đi kèm cập nhật CHANGELOG; thay đổi quyết định kiến trúc
  phải ghi ADR mới. Không commit secret, dữ liệu thật của học viên hay
  thông tin đăng nhập mặc định.
- Việc code chỉ bắt đầu khi chủ dự án yêu cầu theo từng giai đoạn; issue là
  đơn vị công việc, PR nhỏ theo checklist của issue.

## Giấy phép

Dự án được phân phối theo giấy phép [MITNC-1.0](LICENSE) (source-available, not OSI-approved; earlier releases keep old license).
