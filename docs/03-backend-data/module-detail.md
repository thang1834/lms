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

Module tính năng 92–103 (đã triển khai phía máy chủ + web, PR #177–#188;
đồng bộ 18/12/2026): `exams::exam_client` (92, phiên thi desktop/preflight/
sự kiện toàn vẹn), `exams::proctoring` (93, giám sát/tạm dừng/giao lại/
buộc nộp), `exams::matrix` (94, mẫu ma trận đề), `exams::organization`
(95, thư mục/nhãn/chia sẻ ngân hàng), `teacher_group` (96, nhóm giáo viên
và lớp dùng chung), `trash` (97, thùng rác/khôi phục), `notifications`
(98, WebSocket vé dùng một lần + trigger/lịch thông báo #189–#191),
`billing::practice_packs` (99, gói luyện thi trả phí), `exams::offline`
(100, in đề giấy/gói offline mã hoá), `devices` (101, kích hoạt thiết bị/
ép phiên bản), `anti_abuse` (102, CAPTCHA/OTP vào thi),
`exams::item_analysis` (103, phân tích câu hỏi sau thi). Mỗi module theo
cùng ranh giới handler → service → repository, cách ly `center_id`;
migration `0053`–`0063` (98 không migration mới). Khoá máy thật (92) và
giải mã/làm bài offline trên máy phòng thi (100) thuộc app Tauri — chưa
kiểm chứng bản Tauri thật, hệ thống chưa deploy.
