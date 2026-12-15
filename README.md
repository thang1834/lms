# LMS Center Platform

Hệ thống quản lý học tập, giảng viên và vận hành đào tạo đa hình thức
(offline, online, hybrid) cho trung tâm đào tạo — trọng tâm công nghệ thông
tin, mở rộng được cho ngoại ngữ, thiết kế và quản trị. Một backend API phục
vụ ba bề mặt **web, desktop và mobile** cho 8 vai trò: `SUPER_ADMIN`,
`ACADEMIC_MANAGER`, `CLASS_COORDINATOR`, `TEACHER`, `TA`, `EXAMINER`,
`STUDENT`, `PARENT`.

> **Trạng thái hiện tại (16/12/2026): giai đoạn tài liệu và kế hoạch.**
> Repo này hiện chỉ chứa tài liệu thiết kế và kế hoạch, **chưa có mã nguồn**
> và chưa có bản chạy thử. Việc triển khai chỉ bắt đầu khi chủ dự án yêu
> cầu, theo từng giai đoạn trong kế hoạch bên dưới. Mọi mô tả tính năng,
> API và cấu trúc thư mục trong tài liệu là **thiết kế đích**, không phải
> hệ thống đang vận hành.

## Tính năng nổi bật (thiết kế đích)

Danh mục gồm **31 phân hệ gốc** và **tính năng bổ sung 32–90** (tổng 90 mục
trên kế hoạch), trong đó nổi bật:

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
- **Tài chính:** cửa hàng khoá học, thanh toán VietQR qua webhook, giảm
  giá/voucher, học phí–công nợ–trả góp, hợp đồng điện tử PDF, bậc lương và
  bảng lương giáo viên.
- **Tuyển sinh & tăng trưởng:** CRM phễu lead, chatbot tư vấn, lịch hẹn học
  thử, referral/điểm thưởng, khảo sát NPS.
- **Thông báo đa kênh:** Zalo OA, SMS, email và push notification cho nhắc
  lịch, báo vắng, nhắc học phí.

Chi tiết từng phân hệ ở [đặc tả yêu cầu](docs/requirements.md); trạng thái,
giai đoạn và ưu tiên của từng tính năng ở
[GitHub Project #12](https://github.com/users/thang1834/projects/12).

## Kiến trúc và công nghệ

| Thành phần | Công nghệ | Ghi chú |
| --- | --- | --- |
| Backend | Rust (Axum + Tokio + sqlx) + PostgreSQL | Modular monolith theo domain, OpenAPI bằng `utoipa` — [ADR-0008](docs/adr/0008-rust-backend-axum-sqlx.md), [quy tắc backend](docs/backend-rules.md) |
| Web | Nuxt 4 + Nuxt UI v4 | SSR trang công khai, SPA dashboard, mọi vai trò — [ADR-0006](docs/adr/0006-nuxt-4-and-nuxt-ui-v4-frontend-foundation.md) |
| Desktop app | Tauri 2 (Windows/macOS/Linux) | Quản trị, vận hành lớp, giảng viên; auto-update, in ấn, thông báo hệ thống |
| Mobile app | Tauri 2 (iOS/Android) | Học viên, phụ huynh, giảng viên/TA; push, QR điểm danh, ghi âm; dự phòng Capacitor nếu spike không đạt — [ADR-0009](docs/adr/0009-multi-platform-web-desktop-mobile.md) |

Ba bề mặt dùng chung một backend API `/api/v1` (danh mục hiện tại
**87 endpoint**) và một codebase giao diện Vue. Thứ tự ra mắt dự kiến: web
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

Cấu trúc trên là thiết kế đích; các thư mục code chưa tồn tại trong repo.

## Tài liệu

| Tài liệu | Nội dung |
| --- | --- |
| [docs/requirements.md](docs/requirements.md) | Đặc tả yêu cầu (SRS): 31 phân hệ gốc, tính năng bổ sung 32–90, user stories |
| [docs/architecture.md](docs/architecture.md) | Kiến trúc hệ thống, ERD 59 bảng thiết kế, ma trận RBAC |
| [docs/api-specification.md](docs/api-specification.md) | Quy ước API và danh mục 87 endpoint dự kiến |
| [docs/backend-rules.md](docs/backend-rules.md) | Quy tắc backend Rust: system design, design pattern, module, bảo mật, vận hành |
| [DESIGN.md](DESIGN.md) | Design tokens, theme, thành phần giao diện đặc thù |
| [docs/ui-design-rules.md](docs/ui-design-rules.md) | Quy tắc thiết kế UI: bố cục, bảng dữ liệu (20 dòng/trang), biểu mẫu, trạng thái, accessibility |
| [docs/frontend-requirements.md](docs/frontend-requirements.md) | Requirement frontend chi tiết tới từng component |
| [docs/user-flows.md](docs/user-flows.md) | Luồng thao tác người dùng và wireframe màn hình chính |
| [docs/test-plan.md](docs/test-plan.md) | Chiến lược kiểm thử và test case nghiệp vụ |
| [docs/conventions.md](docs/conventions.md) | Quy ước mã nguồn, thuật ngữ Việt → Anh, commit/PR |
| [docs/adr/](docs/adr/) | Quyết định kiến trúc ADR-0001 đến ADR-0010 |
| [CHANGELOG.md](CHANGELOG.md) | Lịch sử thay đổi tài liệu và kế hoạch |
| [llms.txt](llms.txt) | Tóm tắt dự án cho công cụ AI |

## Kế hoạch phát triển

Kế hoạch chỉ theo dõi ở một nơi để tránh đối chiếu hai bản:

- [GitHub Project #12 — LMS Center Platform](https://github.com/users/thang1834/projects/12):
  board tổng quan, lộ trình theo giai đoạn, danh mục 90 tính năng, bảng
  87 endpoint API (nhóm/role/method/path), MVP & ưu tiên, theo nền tảng.
- [Epic #1](https://github.com/thang1834/lms/issues/1) và các issue giai
  đoạn GĐ0–GĐ9 cùng issue desktop/mobile; tính năng bổ sung có issue riêng.
- MVP dự kiến: GĐ0 (chuẩn hoá quyết định) → GĐ1 (nền tảng, auth/RBAC) →
  GĐ2 (dữ liệu nền) → GĐ3 (lớp/lịch/ghi danh, điểm danh/đánh giá) cộng
  thông báo tối thiểu. Chưa gắn lịch ngày tháng.

## Quy ước đóng góp và mã nguồn

- Mọi định danh (biến, hàm, type, module, file, bảng/cột cơ sở dữ liệu,
  trường API) và mọi comment trong code viết **tiếng Anh chuyên nghiệp**;
  tiếng Việt chỉ cho chuỗi hiển thị người dùng (i18n) và tài liệu. Chi tiết:
  [docs/conventions.md](docs/conventions.md).
- Backend tuân thủ [docs/backend-rules.md](docs/backend-rules.md); giao diện
  tuân thủ [docs/ui-design-rules.md](docs/ui-design-rules.md) và
  [docs/frontend-requirements.md](docs/frontend-requirements.md).
- Thay đổi tài liệu đi kèm cập nhật CHANGELOG; thay đổi quyết định kiến trúc
  phải ghi ADR mới. Không commit secret, dữ liệu thật của học viên hay
  thông tin đăng nhập mặc định.
- Việc code chỉ bắt đầu khi chủ dự án yêu cầu theo từng giai đoạn; issue là
  đơn vị công việc, PR nhỏ theo checklist của issue.

## Giấy phép

Dự án được phân phối theo giấy phép [MIT](LICENSE).
