# ADR-0008: Backend Rust với Axum, Tokio và sqlx

## Status
**Accepted** (2026-12-15). Thay thế [ADR-0001](0001-go8-clean-layered-architecture.md) (Go-chi/blueprint go8).

## Context
Tài liệu thiết kế ban đầu chọn backend Go-chi theo blueprint `gmhafiz/go8` (ADR-0001), kèm mẫu DTO và chú thích Swagger viết theo Go trong đặc tả API. Repo hiện vẫn ở giai đoạn tài liệu, chưa có dòng code nào, nên đây là thời điểm đổi nền tảng rẻ nhất.

Hệ thống có nhiều nghiệp vụ cần độ chính xác cao: bảng lương giảng viên, thanh toán VietQR/webhook, tính học phí bảo lưu, xếp lịch chống trùng phòng/giảng viên, phân quyền RBAC hạt nhân. Lỗi kiểu dữ liệu hoặc truy vấn SQL sai trong các miền này gây thiệt hại tiền bạc và uy tín trực tiếp. Chủ dự án đồng thời đã có kinh nghiệm vận hành Rust và sqlx ở quy mô lớn trong dự án khác, nên chi phí học lại thấp hơn nhiều so với giả định ban đầu khi chọn Go.

## Decision
Backend được xây dựng bằng **Rust** với ngăn xếp sau:

1. **Framework HTTP:** Axum trên Tokio, tổ chức modular monolith theo domain nghiệp vụ trong một workspace tại `backend/`. Mỗi domain phân tầng handler (HTTP, validate DTO, đóng gói response envelope) → service/use-case (nghiệp vụ, transaction) → repository (truy vấn dữ liệu). Chưa tách microservice.
2. **Cơ sở dữ liệu:** PostgreSQL, truy cập bằng **sqlx** với kiểm tra truy vấn lúc biên dịch; migration bằng sqlx migrate (tập tin SQL thuần, có rollback). Quy chuẩn 6 audit fields và soft delete theo ADR-0005 giữ nguyên.
3. **API:** REST version hoá `/api/v1`, phục vụ đồng thời web, desktop và mobile (ADR-0009); OpenAPI sinh từ code bằng `utoipa`, client TypeScript cho frontend sinh tự động từ OpenAPI. Mẫu DTO/chú thích Swagger kiểu Go trong tài liệu cũ chỉ còn giá trị tham chiếu nghiệp vụ.
4. **Quy ước mã nguồn:** mọi định danh và comment viết tiếng Anh chuyên nghiệp theo [docs/conventions.md](../05-quality-process/conventions.md); `rustfmt` và `clippy` chạy trong CI.
5. **Triển khai:** một binary tĩnh duy nhất, cấu hình qua biến môi trường, structured logging kèm `trace_id`, OpenTelemetry theo ADR-0004 triển khai theo giai đoạn.

## Consequences

### Thuận lợi
- An toàn kiểu và sqlx kiểm tra SQL lúc compile bắt được nhiều lỗi ở miền lương, thanh toán, xếp lịch trước khi chạy thật.
- Tận dụng kinh nghiệm Rust/sqlx sẵn có của chủ dự án; cùng ngôn ngữ với lõi Tauri của desktop/mobile app (ADR-0009).
- Binary tĩnh nhẹ, ít RAM, dễ triển khai và sao lưu trên VPS.
- Hệ sinh thái async Tokio phù hợp với worker thông báo, webhook và kết nối realtime (mini poll, watchdog).

### Đánh đổi và biện pháp khắc phục
- Tốc độ viết CRUD cho nhiều domain chậm hơn Go, thời gian biên dịch dài hơn. Khắc phục bằng template vertical-slice dùng chung cho mọi domain (handler/service/repository/DTO/test), tránh over-engineer, và cắt MVP theo giai đoạn thay vì làm toàn bộ phân hệ cùng lúc.
- Tài liệu đặc tả API cũ viết theo Go cần được chuyển đổi dần sang DTO Rust/utoipa khi triển khai từng domain; không sao chép nguyên mẫu Go.
- Tuyển thêm lập trình viên Rust khó hơn Go/Java tại thị trường địa phương; giảm rủi ro bằng quy ước rõ ràng, tài liệu ADR/conventions và code phân tầng dễ đọc.
