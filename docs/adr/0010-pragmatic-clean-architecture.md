# ADR-0010: Clean Architecture thực dụng trong Modular Monolith

- **Trạng thái:** Accepted
- **Ngày quyết định:** 2026-12-16
- **Liên quan:** ADR-0008 (Backend Rust), `docs/03-backend-data/backend-rules.md`,
  `docs/03-backend-data/architecture.md`

## Bối cảnh

Hệ thống có phạm vi lớn (90 tính năng, 87 endpoint dự kiến) nhưng đội phát
triển nhỏ và phần lớn nghiệp vụ là CRUD có quy tắc. Áp dụng Clean
Architecture nguyên mẫu bốn lớp (Entities, Use Cases, Interface Adapters,
Frameworks & Drivers) cho mọi module sẽ nhân số file và lớp trung gian,
làm chậm phát triển mà không tăng tương xứng khả năng kiểm thử. Ngược lại,
không phân lớp sẽ khiến nghiệp vụ dính vào Axum/PostgreSQL, khó kiểm thử và
khó thay dịch vụ ngoài (thanh toán, Zalo, AI, lưu trữ file).

## Quyết định

Áp dụng **Clean Architecture thực dụng** trong modular monolith theo domain
(vertical slice), chi tiết tại `docs/03-backend-data/backend-rules.md` mục 2–3:

1. Mỗi domain gồm `routes`, `handlers`, `service`, `repository`, `models`,
   `errors`; phụ thuộc hướng vào trong: handler → service → repository.
2. Service/domain không biết HTTP/Axum; handler không chứa nghiệp vụ và
   không truy vấn cơ sở dữ liệu trực tiếp.
3. Biên API bằng DTO và lỗi domain có mã ổn định; không trả thẳng hàng cơ
   sở dữ liệu cho client.
4. Dịch vụ ngoài đi qua adapter (ports & adapters ở biên): thanh toán,
   Zalo/SMS/email/push, AI, object storage. Thay nhà cung cấp không sửa
   nghiệp vụ.
5. Không tạo interface/lớp trừu tượng cho mọi struct khi chỉ có một bản
   triển khai; không tách domain model và database model khi chúng gần như
   giống hệt nhau.
6. Domain phức tạp thật sự (xếp lịch tối ưu, bảng lương, thanh toán) được
   tách thêm lớp domain thuần riêng; độ phân lớp tăng theo độ phức tạp.

## Hệ quả

- Kiểm thử nghiệp vụ ở service không cần dựng HTTP server; kiểm thử tích
  hợp dùng PostgreSQL thật cho transaction và phân quyền phạm vi.
- CRUD thông thường giữ tốc độ phát triển cao với số file tối thiểu.
- Ranh giới domain và quy tắc phụ thuộc phải được giữ bằng review và kiểm
  tra tự động khi có thể; vi phạm ranh giới là lý do chặn merge.
- Quyết định này không thay đổi stack ADR-0008 và không yêu cầu tách
  microservice.
