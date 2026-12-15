# Mục Lục Tài Liệu — LMS Center Platform

Toàn bộ tài liệu nằm trong thư mục `docs/`, chia nhóm và đánh dấu theo thứ
tự đọc. Quyết định kiến trúc nằm ở `adr/`. Kiểm tra liên kết nội bộ lần cuối
16/12/2026: 474 liên kết, 0 liên kết hỏng.

## [01] Sản phẩm & Nghiệp vụ
- [brd.md](brd.md) — yêu cầu kinh doanh, phạm vi, bên liên quan
- [requirements.md](requirements.md) — yêu cầu sản phẩm, 90 tính năng, MVP, gói dịch vụ
- [functional-requirements-index.md](functional-requirements-index.md) — truy vết functional requirement
- [mvp-acceptance-criteria.md](mvp-acceptance-criteria.md) — tiêu chí nghiệm thu MVP
- [user-flows.md](user-flows.md)
- [user-stories-use-cases.md](user-stories-use-cases.md) — user story và use case theo vai trò — luồng người dùng
- [glossary.md](glossary.md) — thuật ngữ, hoàn tiền/bảo lưu

## [02] Thiết kế & Frontend
- [design-principles.md](design-principles.md) — nguyên tắc thiết kế toàn hệ thống
- [ui-design-rules.md](ui-design-rules.md) — quy tắc UI, bảng, biểu mẫu, component
- [frontend-requirements.md](frontend-requirements.md) — requirement 73 component, checklist FE
- [validation-rules.md](validation-rules.md) — validation dùng chung FE/BE

## [03] Backend & Dữ liệu
- [architecture.md](architecture.md) — kiến trúc, ERD, đa tenant
- [backend-rules.md](backend-rules.md) — quy tắc backend, checklist thiết kế, bài học go8
- [api-specification.md](api-specification.md) — danh mục 87 endpoint
- [api-error-codes.md](api-error-codes.md) — mã lỗi API
- [database-rules.md](database-rules.md) — quy tắc cơ sở dữ liệu
- [platform-rules.md](platform-rules.md) — nền tảng dùng chung, cache, job
- [external-integrations.md](external-integrations.md)
- [module-detail.md](module-detail.md) — class diagram và chi tiết module — tích hợp ngoài

## [04] Bảo mật & Quyền riêng tư
- [security-rules.md](security-rules.md) — quy tắc bảo mật, giới hạn phiên
- [security-testing-plan.md](security-testing-plan.md) — kiểm thử bảo mật, ASVS Level 3
- [privacy-and-compliance.md](privacy-and-compliance.md) — quyền riêng tư, dữ liệu trẻ em
- [rbac-permission-matrix.md](rbac-permission-matrix.md) — ma trận phân quyền 8 vai trò + TA

## [05] Chất lượng & Quy trình
- [nonfunctional-requirements.md](nonfunctional-requirements.md) — yêu cầu phi chức năng
- [test-plan.md](test-plan.md)
- [test-cases.md](test-cases.md) — ca kiểm thử sống còn trước MVP — kế hoạch kiểm thử
- [coding-readiness-checklist.md](coding-readiness-checklist.md) — cổng sẵn sàng code, RACI
- [conventions.md](conventions.md) — quy ước đặt tên/comment tiếng Anh
- [git-and-review-rules.md](git-and-review-rules.md) — Git và review PR

## [06] Vận hành & Khách hàng
- [deployment-and-operations.md](deployment-and-operations.md) — triển khai, trực vận hành, SLA
- [observability-and-slo.md](observability-and-slo.md) — quan trắc và SLO
- [app-release-rules.md](app-release-rules.md) — phát hành desktop/mobile
- [data-migration-and-import.md](data-migration-and-import.md) — di trú/nhập dữ liệu
- [analytics-events.md](analytics-events.md) — sự kiện analytics
- [support-and-training.md](support-and-training.md) — onboarding, demo, hỗ trợ
- [risk-register.md](risk-register.md) — sổ rủi ro và câu hỏi mở

## [07] Quyết định kiến trúc (ADR)
- [adr/](adr/) — ADR-0001 đến ADR-0012; ADR-0001 Go giữ dạng lịch sử đã bị thay thế bởi ADR-0008 Rust
