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
