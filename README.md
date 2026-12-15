# LMS Center Platform

Hệ thống quản lý học tập, giảng viên và vận hành đào tạo đa hình thức (offline, online, hybrid) cho trung tâm đào tạo công nghệ thông tin, mở rộng được cho ngoại ngữ, thiết kế và quản trị. Hệ thống phục vụ 8 vai trò: `SUPER_ADMIN`, `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`, `TEACHER`, `TA`, `EXAMINER`, `STUDENT`, `PARENT`.

> **Trạng thái hiện tại (15/12/2026): giai đoạn tài liệu và kế hoạch.** Repo này hiện chỉ chứa tài liệu thiết kế, **chưa có mã nguồn**. Việc triển khai chỉ bắt đầu khi chủ dự án yêu cầu. Kế hoạch phát triển được theo dõi tại [GitHub Project](https://github.com/users/thang1834/projects/12) và [epic #1](https://github.com/thang1834/lms/issues/1) cùng các issue giai đoạn #2–#15.

## Công nghệ đã chốt

| Thành phần | Công nghệ |
| --- | --- |
| Backend | Rust (Axum + Tokio + sqlx) + PostgreSQL, modular monolith theo domain — xem [ADR-0008](docs/adr/0008-rust-backend-axum-sqlx.md) |
| Web | Nuxt 4 + Nuxt UI v4 (SSR cho trang công khai, SPA cho dashboard) — xem [ADR-0006](docs/adr/0006-nuxt-4-and-nuxt-ui-v4-frontend-foundation.md) |
| Desktop app | Tauri 2 (Windows/macOS/Linux) cho quản trị, vận hành lớp và giảng viên |
| Mobile app | Tauri 2 (iOS/Android) cho học viên, phụ huynh và giảng viên; dự phòng Capacitor nếu spike không đạt |

Ba bề mặt dùng chung một backend API và một codebase giao diện Vue trong monorepo `backend/`, `apps/web|desktop|mobile`, `packages/ui|api-client|shared` — xem [ADR-0009](docs/adr/0009-multi-platform-web-desktop-mobile.md). Thứ tự ra mắt: web trước (MVP), rồi desktop, rồi mobile.

## Quy ước mã nguồn

Mọi định danh (biến, hàm, type, module, file, bảng/cột cơ sở dữ liệu, trường API) và mọi comment trong code viết **tiếng Anh chuyên nghiệp**; tiếng Việt chỉ dùng cho chuỗi hiển thị cho người dùng và tài liệu. Chi tiết tại [docs/conventions.md](docs/conventions.md).

## Tài liệu

- [DESIGN.md](DESIGN.md) — design tokens, theme giao diện, quy chuẩn thành phần đặc thù.
- [docs/ui-design-rules.md](docs/ui-design-rules.md) — quy tắc thiết kế UI cho web, desktop và mobile: bố cục, bảng dữ liệu, biểu mẫu, trạng thái màn hình, khả năng tiếp cận.
- [docs/frontend-requirements.md](docs/frontend-requirements.md) — requirement frontend chi tiết tới từng component: props, variant/state, hành vi và nghiệm thu.
- [docs/backend-rules.md](docs/backend-rules.md) — quy tắc backend Rust: system design, design pattern, kiến trúc module, API, cơ sở dữ liệu, bảo mật, vận hành.
- [docs/requirements.md](docs/requirements.md) — đặc tả yêu cầu phần mềm (SRS), 31 phân hệ nghiệp vụ.
- [docs/architecture.md](docs/architecture.md) — kiến trúc hệ thống, thiết kế cơ sở dữ liệu, ma trận phân quyền RBAC.
- [docs/api-specification.md](docs/api-specification.md) — đặc tả REST API dự kiến theo domain.
- [docs/user-flows.md](docs/user-flows.md) — sơ đồ luồng thao tác người dùng và wireframe màn hình chính.
- [docs/test-plan.md](docs/test-plan.md) — chiến lược kiểm thử và ma trận test case nghiệp vụ.
- [docs/conventions.md](docs/conventions.md) — quy ước đặt tên, comment, thuật ngữ Việt → Anh, commit/PR.
- [docs/adr/](docs/adr/) — hồ sơ quyết định kiến trúc (ADR-0001 đến ADR-0009).

Kế hoạch triển khai theo giai đoạn không nằm trong repo nữa mà ở [GitHub Project](https://github.com/users/thang1834/projects/12) và các issue #1–#15, để tránh phải đối chiếu hai nơi.

## 19 trụ cột nghiệp vụ (tóm tắt)

1. Phân quyền hạt nhân động (Dynamic RBAC) cho 8 vai trò.
2. Xếp lịch học linh hoạt: lịch lặp hằng tuần, dời buổi, đổi ca/phòng/link học.
3. Khoang lái lớp học trực tuyến (Live Class Cockpit): mở Meet/Zoom một chạm, check-in tự động, mini poll.
4. Trợ lý AI chấm code và nhận xét giọng nói (voice note) cho bài tập.
5. Hộp thư hỏi đáp tập trung và phân công trợ giảng kèm SLA.
6. Chợ dạy thay, lịch rảnh giảng viên và sổ tay sư phạm.
7. Bảng điều hành ca học hôm nay và cảnh báo giảng viên đi muộn.
8. Hồ sơ chăm sóc học viên và radar nguy cơ bỏ học (Churn Radar).
9. Chuyển lớp, bảo lưu khoá học phê duyệt hai cấp, tính học phí bảo lưu tự động.
10. Quản lý sự cố vận hành buổi học, chuyển học online khi cần.
11. Sổ liên lạc điện tử gửi phụ huynh và quản lý cấp phát học liệu.
12. Điểm danh hai chiều (học viên và chấm công giảng viên), đánh giá buổi học.
13. Thông báo tự động: báo vắng, cảnh báo giảng viên muộn, nhắc lịch, gửi nhận xét.
14. Cửa hàng khoá học trực tuyến, thanh toán VietQR, kích hoạt tự động qua webhook.
15. Hội đồng giám khảo chấm đồ án tốt nghiệp theo rubric.
16. Trình phát video chống tua cho khoá học tự học, heartbeat tiến độ.
17. Quản lý đa cơ sở, phòng học và chống trùng lịch phòng.
18. Lên lịch học bù, dạy bù cho học viên vắng.
19. Ngân hàng câu hỏi và thi trắc nghiệm tự động, đồng bộ sổ điểm.

## Giấy phép

Dự án được phân phối theo giấy phép [MIT](LICENSE).
