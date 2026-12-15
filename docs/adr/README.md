# Architecture Decision Records (ADRs)

Hồ sơ các quyết định kiến trúc quan trọng của hệ thống **LMS Center Platform**.
Định dạng tuân thủ chuẩn Michael Nygard ADR.

## Danh Sách Quyết Định Kiến Trúc

| Mã ADR | Tiêu đề | Trạng thái | Ngày quyết định |
| :--- | :--- | :--- | :--- |
| [**ADR-0001**](0001-go8-clean-layered-architecture.md) | Áp dụng blueprint `gmhafiz/go8` và Clean Layered Architecture cho Backend | **Superseded by ADR-0008** | 2026-09-20 |
| [**ADR-0002**](0002-dynamic-rbac-8-roles.md) | Phân quyền hạt nhân động Dynamic RBAC với 8 vai trò chuyên biệt | **Accepted** | 2026-09-21 |
| [**ADR-0003**](0003-excalidraw-whiteboard-integration.md) | Tích hợp bảng vẽ Excalidraw qua Standalone IFrame và Go WebSocket Hub | **Deferred (Tạm hoãn)** | 2026-09-23 |
| [**ADR-0004**](0004-opentelemetry-observability.md) | Chuẩn hóa ngăn xếp giám sát OpenTelemetry (Jaeger, Prometheus, Loki, Grafana) | **Accepted** | 2026-09-22 |
| [**ADR-0005**](0005-audit-fields-and-soft-delete-policy.md) | Quy chuẩn bắt buộc 6 Audit Fields và chính sách Soft Delete cho 100% bảng CSDL | **Accepted** | 2026-09-23 |
| [**ADR-0006**](0006-nuxt-4-and-nuxt-ui-v4-frontend-foundation.md) | Nền tảng Frontend chuẩn hóa với Nuxt 4 và Nuxt UI v4 (Tailwind CSS v4 & Reka UI) | **Accepted** | 2026-09-23 |
| [**ADR-0007**](0007-ui-states-tiptap-editor-and-pagination.md) | Chuẩn hóa trạng thái UI (Error, Empty, Skeleton, Loading, Marquee), Tiptap Editor và Phân trang | **Accepted** | 2026-09-23 |
| [**ADR-0008**](0008-rust-backend-axum-sqlx.md) | Backend Rust với Axum, Tokio và sqlx | **Accepted** | 2026-12-15 |
| [**ADR-0009**](0009-multi-platform-web-desktop-mobile.md) | Ba bề mặt Web, Desktop và Mobile dùng chung codebase Vue | **Accepted** | 2026-12-15 |
| [**ADR-0010**](0010-pragmatic-clean-architecture.md) | Clean Architecture thực dụng trong Modular Monolith | **Accepted** | 2026-12-16 |
| [**ADR-0011**](0011-product-and-integration-decisions.md) | Quyết định sản phẩm và tích hợp: đa trung tâm, email + Zalo OA, Casso, YouTube unlisted, AI đa nhà cung cấp, quyền TA | **Accepted** | 2026-12-16 |
