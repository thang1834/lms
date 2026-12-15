# Quy Tắc Backend — LMS Center Platform

> Quy tắc thiết kế và xây dựng backend Rust (Axum + Tokio + sqlx +
> PostgreSQL) cho LMS Center Platform. Quyết định nền tảng ở ADR-0008,
> kiến trúc tổng thể ở [`architecture.md`](architecture.md), danh mục API ở
> [`api-specification.md`](api-specification.md), quy ước mã nguồn ở
> [`conventions.md`](conventions.md). Tài liệu này quy định cách triển khai
> để mọi domain nhất quán, kiểm thử được và vận hành được.
>
> Cập nhật: 16/12/2026. Quy tắc giao diện tương ứng ở [`ui-design-rules.md`](ui-design-rules.md) và [`frontend-requirements.md`](frontend-requirements.md). Trạng thái: áp dụng từ khi bắt đầu code backend.

## 1. Nguyên tắc hệ thống (system design)

1. **Modular monolith trước, microservice sau (nếu cần).** Một binary Rust,
   một cơ sở dữ liệu PostgreSQL, chia module theo domain nghiệp vụ. Chỉ tách
   dịch vụ khi có bằng chứng về tải hoặc nhu cầu triển khai độc lập; không
   tách vì phong trào.
2. **Một backend cho ba nền tảng.** Web, desktop, mobile dùng chung API
   `/api/v1`; khác biệt nền tảng xử lý ở client, không tạo API riêng trừ khi
   hành vi nghiệp vụ thật sự khác.
3. **PostgreSQL là nguồn chân lý.** Không dùng cache/bộ nhớ tiến trình làm
   nơi lưu trạng thái nghiệp vụ. Cache chỉ tăng tốc đọc và luôn có đường
   quay về cơ sở dữ liệu.
4. **Thiết kế cho lỗi.** Mọi thao tác ghi quan trọng phải idempotent hoặc có
   khóa chống trùng; webhook và job nền xử lý lại được mà không nhân đôi
   tác dụng phụ.
5. **Đo được mới tối ưu.** Log, metric, tracing có từ GĐ1; tối ưu hiệu năng
   dựa trên số đo, không đoán.
6. **Tiếng Anh trong code, tiếng Việt cho người dùng.** Định danh, comment,
   mã lỗi API tiếng Anh theo `conventions.md`; thông điệp hiển thị do client
   ánh xạ từ mã lỗi.

## 2. Kiến trúc module

Mỗi domain là một module độc lập trong `backend/src/modules/<domain>/` với
cấu trúc lớp thống nhất (vertical slice):

```text
modules/attendance/
  mod.rs          # public surface của module
  routes.rs       # đăng ký route Axum
  handlers.rs     # HTTP handler: nhận request, gọi service, trả response
  service.rs      # nghiệp vụ, transaction, quy tắc domain
  repository.rs   # truy vấn sqlx, không chứa nghiệp vụ
  models.rs       # entity, DTO request/response
  errors.rs       # lỗi domain và ánh xạ mã lỗi API
  tests.rs        # kiểm thử service/repository
```

Quy tắc phụ thuộc:

- Handler không chứa nghiệp vụ và không truy vấn cơ sở dữ liệu trực tiếp.
- Service không biết HTTP (không nhận `Request`, không trả status code);
  nhận DTO đã kiểm tra, trả kết quả hoặc lỗi domain.
- Repository không gọi service của domain khác; phối hợp liên domain nằm ở
  service của domain điều phối hoặc qua sự kiện nội bộ (mục 8).
- Module chỉ dùng public surface của module khác qua `mod.rs`; cấm truy cập
  thẳng file nội bộ của module khác.
- Code dùng chung thật sự (auth context, pagination, error envelope, audit)
  nằm ở `backend/src/shared/`; không tạo "utils" chứa mọi thứ.
- Domain mới sao chép từ template vertical slice có sẵn để giữ nhất quán.

## 3. Design pattern áp dụng

| Pattern | Áp dụng | Quy tắc |
| --- | --- | --- |
| Repository | Truy cập dữ liệu từng domain | Một repository cho một aggregate; truy vấn sqlx kiểm tra lúc biên dịch khi có thể |
| Service layer | Nghiệp vụ và transaction | Một use case một hàm service; transaction mở ở service |
| DTO | Biên API | Request/response DTO tách khỏi entity cơ sở dữ liệu; không trả thẳng hàng cơ sở dữ liệu |
| Error envelope | Mọi phản hồi lỗi | Một định dạng lỗi duy nhất, mã lỗi tiếng Anh ổn định |
| Middleware | Auth, RBAC, request-id, log, rate limit | Thứ tự cố định, kiểm thử riêng; không đặt nghiệp vụ trong middleware |
| Outbox | Sự kiện cần gửi ra ngoài (thông báo, webhook) | Ghi sự kiện cùng transaction với dữ liệu, worker gửi sau |
| Idempotency key | Thanh toán, ghi danh, webhook, tạo hàng loạt | Lưu khóa + kết quả; gửi lại trả kết quả cũ |
| Optimistic locking | Bản ghi nhiều người sửa (lịch, điểm, hồ sơ) | Cột `version`; xung đột trả 409 kèm hướng dẫn tải lại |
| Soft delete + audit | Mọi bảng nghiệp vụ | `deleted_at`, audit fields theo ADR-0005; không xoá cứng dữ liệu nghiệp vụ |
| Feature flag | Tính năng chưa mở toàn bộ | Cờ cấu hình theo trung tâm/vai trò; tắt cờ không mất dữ liệu |
| Circuit breaker / timeout | Gọi dịch vụ ngoài (thanh toán, Zalo, AI) | Timeout rõ ràng, thử lại có giới hạn và backoff, không treo request người dùng |

Không áp dụng pattern chỉ để "đúng sách": không CQRS/event sourcing toàn hệ
thống, không generic repository trừu tượng hoá mọi truy vấn, không lớp
interface cho mọi struct khi chỉ có một bản triển khai.

## 4. API design

- REST theo danh từ số nhiều, `/api/v1/<resource>`; hành động nghiệp vụ đặc
  thù dùng sub-resource hoặc động từ rõ ràng (`POST /classes/{id}/enroll`).
- Envelope phản hồi thống nhất: dữ liệu, meta phân trang, mã lỗi; định dạng
  chi tiết theo `api-specification.md`.
- Phân trang phía máy chủ cho mọi danh sách: `page`, `perPage` (mặc định
  20, chọn 20/50/100, tối đa 100 — khớp `api-specification.md` mục 1.3 và
  `ui-design-rules.md` mục 3), tổng số bản ghi; sắp xếp và lọc qua tham số tường minh,
  danh sách trường sắp xếp cho phép phải liệt kê trắng (allowlist).
- Mã trạng thái đúng nghĩa: 201 tạo mới, 204 xoá/không nội dung, 400 dữ
  liệu sai, 401 chưa đăng nhập, 403 không có quyền, 404 không tồn tại hoặc
  không thuộc phạm vi quyền, 409 xung đột (trùng lịch, version, idempotency),
  422 vi phạm quy tắc nghiệp vụ, 429 quá giới hạn.
- OpenAPI sinh từ code bằng `utoipa`; mọi endpoint mới phải có mô tả, ví dụ
  và mã lỗi trong OpenAPI. Client TypeScript sinh từ OpenAPI, không viết tay.
- Tương thích ngược trong `/api/v1`: chỉ thêm trường tuỳ chọn; đổi/xoá
  trường hoặc đổi nghĩa phải lên phiên bản mới. App desktop/mobile cũ phải
  dùng được tối thiểu hai phiên bản phát hành gần nhất.
- Mọi request có `request_id` xuyên suốt log; client gửi idempotency key cho
  thao tác ghi quan trọng.

## 5. Cơ sở dữ liệu

- PostgreSQL; migration bằng sqlx, đánh số tăng dần, **không sửa migration
  đã phát hành**; thay đổi dữ liệu kèm migration dữ liệu riêng có kiểm tra.
- Tên bảng/cột tiếng Anh snake_case số nhiều cho bảng; khóa chính UUID hoặc
  bigint nhất quán toàn hệ thống theo ADR kiến trúc; khóa ngoại luôn có
  chỉ mục.
- Ràng buộc nghiệp vụ quan trọng đặt ở cơ sở dữ liệu khi có thể: unique
  (mã học viên, email/SĐT theo phạm vi), check (điểm trong thang, tiền không
  âm), exclusion constraint chống trùng phòng/giờ khi phù hợp.
- Transaction bao trọn một use case; không giữ transaction khi gọi dịch vụ
  ngoài. Truy vấn tránh N+1 bằng join/lateral hoặc tải theo lô; danh sách
  lớn không `SELECT *` không phân trang.
- Thời gian lưu UTC (`timestamptz`), hiển thị Asia/Ho_Chi_Minh ở client.
  Tiền lưu số nguyên đơn vị nhỏ nhất hoặc `numeric` cố định, không dùng float.
- Chỉ mục theo truy vấn thật: cột lọc/sắp xếp thường xuyên, khóa ngoại,
  trường tìm kiếm; kiểm tra `EXPLAIN` cho truy vấn danh sách chính.
- Sao lưu tự động hằng ngày, diễn tập khôi phục định kỳ; migration chạy
  được trên bản sao dữ liệu thật trước khi phát hành.

## 6. Xác thực và phân quyền

- JWT access token ngắn hạn + refresh token rotation, thu hồi được theo
  thiết bị; mật khẩu băm Argon2id; token desktop/mobile lưu kho bảo mật hệ
  điều hành.
- Dynamic RBAC 8 vai trò theo ADR-0002: quyền kiểm tra ở service theo
  resource + action + phạm vi (lớp phụ trách, cơ sở, con của phụ huynh),
  không chỉ kiểm tra vai trò ở route.
- Chống IDOR: mọi truy cập bản ghi theo id đều kiểm tra phạm vi quyền;
  bản ghi ngoài phạm vi trả 404.
- 2FA bắt buộc cho SUPER_ADMIN và Giáo vụ; khoá đăng nhập sau nhiều lần sai,
  rate limit cho đăng nhập/quên mật khẩu/OTP; nhật ký đăng nhập và phiên.
- Bí mật chỉ qua biến môi trường/kho bí mật; không commit `.env`, không ghi
  mật khẩu/token vào log; log che dữ liệu nhạy cảm (SĐT, email một phần).

## 7. Kiểm tra dữ liệu và lỗi

- Kiểm tra hai lớp: hình thức ở DTO (độ dài, định dạng, khoảng giá trị) và
  nghiệp vụ ở service (trùng lịch, đủ chỗ, trạng thái hợp lệ). Cơ sở dữ
  liệu là lớp phòng thủ cuối bằng ràng buộc.
- Lỗi domain có mã ổn định tiếng Anh (`CLASS_ROOM_CONFLICT`,
  `TUITION_OVERDUE`); client ánh xạ sang thông điệp tiếng Việt. Không trả
  stack trace/SQL cho client.
- Lỗi hệ thống ghi log đầy đủ kèm `request_id`, trả 500 với mã chung.

## 8. Job nền, thông báo và tích hợp ngoài

- Worker trong cùng binary hoặc tiến trình riêng dùng chung codebase; hàng
  đợi bền vững trong PostgreSQL (outbox/job table) trước khi cân nhắc hàng
  đợi ngoài.
- Job phải idempotent, có giới hạn thử lại + backoff, hàng đợi chết (dead
  letter) và cảnh báo khi job thất bại liên tục.
- Gửi Zalo/SMS/email/push qua lớp adapter theo kênh; mẫu tin nhắn quản lý
  tập trung; ghi nhật ký gửi và trạng thái giao.
- Webhook đến (thanh toán): xác thực chữ ký, idempotent theo mã giao dịch,
  ghi nhật ký thô không sửa, đối soát đơn treo định kỳ.
- Gọi AI/dịch vụ ngoài: timeout, giới hạn chi phí, không gửi dữ liệu cá
  nhân thừa; kết quả AI là gợi ý, người dùng duyệt trước khi áp dụng vào
  điểm số/hồ sơ chính thức.

## 9. File và nội dung

- File tải lên lưu object storage hoặc thư mục dữ liệu ngoài mã nguồn; cơ sở
  dữ liệu chỉ lưu metadata. Kiểm tra loại file bằng nội dung thật, giới hạn
  dung lượng theo loại, quét an toàn khi cần.
- Truy cập file qua URL ký hết hạn theo quyền; không để file học viên/chứng
  chỉ công khai trừ trang xác thực chứng chỉ theo thiết kế.
- Ảnh có bản thu nhỏ; video qua nhà cung cấp/streaming chuyên dụng, không
  phục vụ file video lớn trực tiếp từ API chính.

## 10. Hiệu năng và khả năng mở rộng

- Mục tiêu ban đầu: API đọc p95 < 300ms, ghi p95 < 800ms ở tải trung tâm
  điển hình; đo bằng metric thật và kiểm thử tải cho luồng điểm danh/ghi danh.
- Connection pool có giới hạn rõ; truy vấn chậm ghi log kèm ngưỡng cảnh báo.
- Cache chỉ cho dữ liệu đọc nhiều, ít đổi (cấu hình, danh mục) với thời gian
  hết hạn và xoá cache khi ghi; không cache dữ liệu phân quyền nhạy cảm
  không kèm phạm vi người dùng.
- Tiến trình không trạng thái để chạy nhiều bản sao sau load balancer khi
  cần; phiên đăng nhập và job dựa trên cơ sở dữ liệu, không bộ nhớ cục bộ.

## 11. Quan trắc và vận hành

- Log cấu trúc JSON: thời gian, mức, `request_id`, người dùng, domain, thời
  lượng; không log bí mật/dữ liệu nhạy cảm.
- Metric: tỉ lệ lỗi, độ trễ theo endpoint, hàng đợi job, kết nối cơ sở dữ
  liệu, chi phí kênh thông báo/AI. Cảnh báo khi lỗi tăng hoặc job tồn đọng.
- Tracing OpenTelemetry theo ADR-0004 cho luồng quan trọng.
- Health check tách liveness/readiness; trang trạng thái nội bộ cho vận hành.
- Phát hành: staging giống production, migration chạy trước/tương thích
  ngược, quay lui được; changelog theo phiên bản.

## 12. Kiểm thử

- Kiểm thử đơn vị cho quy tắc nghiệp vụ thuần; kiểm thử tích hợp service +
  PostgreSQL thật (container) cho transaction, ràng buộc, phân quyền phạm vi.
- Kiểm thử hợp đồng API: OpenAPI khớp handler, envelope/mã lỗi đúng mẫu.
- Mỗi lỗi sản xuất có kiểm thử hồi quy. Kiểm thử chạy trong CI; không merge
  khi kiểm thử đỏ trừ quyết định tường minh có ghi lý do.
- Dữ liệu kiểm thử dựng bằng factory/seed tiếng Anh rõ nghĩa; không dùng dữ
  liệu thật của học viên trong kiểm thử.

## 13. Quy ước mã nguồn Rust

- Theo `conventions.md`: định danh và comment tiếng Anh chuyên nghiệp, doc
  comment cho public API, giải thích vì sao thay vì nhắc lại code.
- `cargo fmt` + `clippy` không cảnh báo trong CI; cấm `unwrap()`/`expect()`
  trong đường chạy sản xuất trừ trường hợp chứng minh không thể lỗi và ghi
  comment lý do; lỗi truyền bằng `Result` và kiểu lỗi domain.
- Không clone thừa để né borrow checker ở đường nóng; ưu tiên mượn và DTO
  rõ ràng. Async không chặn luồng: việc nặng CPU đưa sang worker/`spawn_blocking`.
- Phụ thuộc mới phải có lý do, kiểm tra giấy phép và mức bảo trì; khoá phiên
  bản bằng `Cargo.lock` commit trong repo.

## 14. Checklist duyệt backend

- [ ] Module đúng cấu trúc lớp mục 2, không phá vỡ ranh giới domain.
- [ ] Endpoint có OpenAPI, envelope, mã lỗi, phân trang/lọc/sắp xếp allowlist.
- [ ] Phân quyền theo phạm vi và chống IDOR có kiểm thử.
- [ ] Transaction, idempotency, optimistic locking đúng chỗ cần.
- [ ] Migration mới không sửa migration cũ; ràng buộc/chỉ mục đầy đủ.
- [ ] Log/metric/request_id đầy đủ; không lộ bí mật trong log/phản hồi.
- [ ] Kiểm thử đơn vị + tích hợp cho nghiệp vụ và lỗi biên.
- [ ] `cargo fmt`, `clippy`, kiểm thử xanh trong CI.
