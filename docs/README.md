# Mục Lục Tài Liệu — LMS Center Platform

Toàn bộ tài liệu nằm trong thư mục `docs/`, chia nhóm và đánh dấu theo thứ
tự đọc. Quyết định kiến trúc nằm ở `adr/`. Kiểm tra liên kết nội bộ bằng `scripts/check_links.py` (CI job `docs`); số liên kết cập nhật ở CHANGELOG mỗi đợt đồng bộ.

## [01] Sản phẩm & Nghiệp vụ
- [brd.md](01-product/brd.md) — yêu cầu kinh doanh, phạm vi, bên liên quan
- [requirements.md](01-product/requirements.md) — yêu cầu sản phẩm, 103 tính năng, MVP, gói dịch vụ
- [functional-requirements-index.md](01-product/functional-requirements-index.md) — truy vết functional requirement
- [mvp-acceptance-criteria.md](01-product/mvp-acceptance-criteria.md) — tiêu chí nghiệm thu MVP
- [user-flows.md](01-product/user-flows.md)
- [user-stories-use-cases.md](01-product/user-stories-use-cases.md) — user story và use case theo vai trò — luồng người dùng
- [glossary.md](01-product/glossary.md) — thuật ngữ, hoàn tiền/bảo lưu

## [02] Thiết kế & Frontend
- [design-principles.md](02-design-frontend/design-principles.md) — nguyên tắc thiết kế toàn hệ thống
- [ui-design-rules.md](02-design-frontend/ui-design-rules.md) — quy tắc UI, bảng, biểu mẫu, component
- [frontend-requirements.md](02-design-frontend/frontend-requirements.md) — requirement 73 component, checklist FE
- [validation-rules.md](02-design-frontend/validation-rules.md) — validation dùng chung FE/BE

## [03] Backend & Dữ liệu
- [architecture.md](03-backend-data/architecture.md) — kiến trúc, ERD, đa tenant
- [backend-rules.md](03-backend-data/backend-rules.md) — quy tắc backend, checklist thiết kế, bài học go8
- [api-specification.md](03-backend-data/api-specification.md) — danh mục 410 hàng endpoint (406 method+path duy nhất)
- [api-error-codes.md](03-backend-data/api-error-codes.md) — mã lỗi API
- [database-rules.md](03-backend-data/database-rules.md) — quy tắc cơ sở dữ liệu
- [platform-rules.md](03-backend-data/platform-rules.md) — nền tảng dùng chung, cache, job
- [external-integrations.md](03-backend-data/external-integrations.md)
- [module-detail.md](03-backend-data/module-detail.md) — class diagram và chi tiết module — tích hợp ngoài

## [04] Bảo mật & Quyền riêng tư
- [security-rules.md](04-security-privacy/security-rules.md) — quy tắc bảo mật, giới hạn phiên
- [security-testing-plan.md](04-security-privacy/security-testing-plan.md) — kiểm thử bảo mật, ASVS Level 3
- [privacy-and-compliance.md](04-security-privacy/privacy-and-compliance.md) — quyền riêng tư, dữ liệu trẻ em
- [rbac-permission-matrix.md](04-security-privacy/rbac-permission-matrix.md) — ma trận phân quyền 8 vai trò + TA

## [05] Chất lượng & Quy trình
- [nonfunctional-requirements.md](05-quality-process/nonfunctional-requirements.md) — yêu cầu phi chức năng
- [test-plan.md](05-quality-process/test-plan.md)
- [test-cases.md](05-quality-process/test-cases.md) — ca kiểm thử sống còn trước MVP — kế hoạch kiểm thử
- [coding-readiness-checklist.md](05-quality-process/coding-readiness-checklist.md) — cổng sẵn sàng code, RACI
- [conventions.md](05-quality-process/conventions.md) — quy ước đặt tên/comment tiếng Anh
- [git-and-review-rules.md](05-quality-process/git-and-review-rules.md) — Git và review PR

## [06] Vận hành & Khách hàng
- [deployment-and-operations.md](06-operations-customers/deployment-and-operations.md) — triển khai, trực vận hành, SLA
- [observability-and-slo.md](06-operations-customers/observability-and-slo.md) — quan trắc và SLO
- [app-release-rules.md](06-operations-customers/app-release-rules.md) — phát hành desktop/mobile
- [data-migration-and-import.md](06-operations-customers/data-migration-and-import.md) — di trú/nhập dữ liệu
- [analytics-events.md](06-operations-customers/analytics-events.md) — sự kiện analytics
- [support-and-training.md](06-operations-customers/support-and-training.md) — onboarding, demo, hỗ trợ
- [risk-register.md](06-operations-customers/risk-register.md) — sổ rủi ro và câu hỏi mở

## [07] Quyết định kiến trúc (ADR)
- [adr/](adr/) — ADR-0001 đến ADR-0012; ADR-0001 Go giữ dạng lịch sử đã bị thay thế bởi ADR-0008 Rust
