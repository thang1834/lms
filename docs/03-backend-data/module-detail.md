# Class Diagram & Module Detail

Kiến trúc modular monolith theo domain, Clean Architecture thực dụng
ADR-0010. Mỗi module backend gồm handlers, service, repository, DTO và lỗi
domain; frontend gồm route, component, composable, store Pinia khi cần.

```mermaid
classDiagram
  Handler --> Service
  Service --> Repository
  Service --> DomainRule
  Repository --> Database
  Service --> ExternalAdapter
```

Module cốt lõi: identity/RBAC, tenant/package, academic (course/class/
schedule), enrollment, attendance, learning/grading, finance, notification,
reporting, platform-admin. Ranh giới module và quy tắc phụ thuộc ở
`backend-rules.md`; chi tiết lớp/hàm cụ thể viết trong doc comment khi code,
không dựng class diagram giả trước khi có code.

Module dự kiến cho tính năng 92–103 (17/12/2026): `exam_client` (phiên thi
desktop/offline), `quiz_monitor`, `paper_matrix`, `question_library`
(thư mục/nhãn/chia sẻ), `teacher_group`, `trash`, `realtime`
(WebSocket), `exam_package`, `device`, `question_analytics`. Mỗi module
theo cùng ranh giới handler → service → repository, cách ly `center_id`.
