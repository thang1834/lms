# Quy Tắc Backend — LMS Center Platform

> Quy tắc thiết kế và xây dựng backend Rust (Axum + Tokio + sqlx +
> PostgreSQL) cho LMS Center Platform. Quyết định nền tảng ở ADR-0008,
> kiến trúc tổng thể ở [`architecture.md`](../03-backend-data/architecture.md), danh mục API ở
> [`api-specification.md`](../03-backend-data/api-specification.md), quy ước mã nguồn ở
> [`conventions.md`](../05-quality-process/conventions.md). Tài liệu này quy định cách triển khai
> để mọi domain nhất quán, kiểm thử được và vận hành được.
>
> Cập nhật: 16/12/2026 (bổ sung cùng ngày: hiệu năng/tải, độ tin cậy và suy
> giảm có kiểm soát, sao lưu/khôi phục và diễn tập, quan trắc, kiểm thử hợp
> đồng API — mục 5, 8, 10, 11, 12). Quy tắc giao diện tương ứng ở
> [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md) và
> [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md); vận hành chi tiết ở
> [`deployment-and-operations.md`](../06-operations-customers/deployment-and-operations.md), quan trắc
> và SLO ở [`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md), tích hợp
> ngoài ở [`external-integrations.md`](../03-backend-data/external-integrations.md). Trạng thái:
> áp dụng từ khi bắt đầu code backend.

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
  được trên bản sao dữ liệu thật trước khi phát hành. Chi tiết lịch sao lưu,
  đích lưu tách khỏi máy chủ chính, mã hóa, RPO/RTO do chủ dự án chốt, quy
  trình khôi phục và diễn tập đo thời gian thật ở
  [`deployment-and-operations.md`](../06-operations-customers/deployment-and-operations.md) mục 6; sao
  lưu thất bại phải cảnh báo ngay, và bản sao lưu chưa từng khôi phục thử
  không được coi là đường quay lui đáng tin.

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

Bảng quy tắc validation dùng chung FE/BE theo từng loại dữ liệu nằm ở
[`validation-rules.md`](../02-design-frontend/validation-rules.md); mục này quy định nguyên tắc
phía backend.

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

Độ tin cậy khi dịch vụ ngoài lỗi (chi tiết từng tích hợp ở
[`external-integrations.md`](../03-backend-data/external-integrations.md) mục 1.2):

- Mọi lời gọi ra ngoài có timeout kết nối và timeout tổng cấu hình được;
  không giữ transaction cơ sở dữ liệu trong lúc chờ dịch vụ ngoài, không để
  request người dùng treo theo nhà cung cấp chậm — việc gửi thông báo/gọi AI
  đi qua worker và outbox.
- Thử lại chỉ với lỗi tạm thời, có giới hạn số lần và backoff kèm nhiễu;
  lỗi vĩnh viễn (sai chữ ký, địa chỉ không hợp lệ) không thử lại. Thử lại
  phải idempotent: khóa chống trùng phía nhà cung cấp khi có, ràng buộc
  unique và chuyển trạng thái nguyên tử ở cơ sở dữ liệu khi nhận webhook —
  kiểm tra-rồi-ghi tách rời bị cấm ở thanh toán, voucher, ghi danh và hạn
  mức OTP/AI vì yêu cầu đồng thời sẽ vượt qua khe hở giữa hai bước.
- Circuit breaker theo nhà cung cấp: lỗi liên tục thì tạm ngắt, xếp hàng
  đợi hoặc chuyển kênh dự phòng, và trạng thái breaker hiển thị ở trang
  trạng thái nội bộ.
- Suy giảm có kiểm soát theo tính năng: thông báo chuyển kênh dự phòng, AI
  báo không khả dụng, thanh toán tự động lỗi vẫn đối soát thủ công được;
  một nhà cung cấp lỗi không được làm sập đăng nhập, lịch học hay điểm danh.
  Readiness của hệ thống không đỏ chỉ vì một tích hợp ngoài lỗi; trạng thái
  từng tích hợp báo riêng.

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
  Đây là mục tiêu thiết kế để hiệu chỉnh bằng số đo thật, đồng bộ với SLO đề
  xuất ở [`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md) mục 6; tác vụ
  nặng bất đồng bộ (import hàng loạt, sinh báo cáo, tính lương) không tính
  vào p95 ghi thông thường mà đo riêng theo thời gian hoàn thành job.
- Kịch bản tải phải mô hình hóa giờ cao điểm thật của trung tâm, không chỉ
  tải đều: nhiều lớp bắt đầu cùng khung giờ (điểm danh hàng loạt, check-in
  giáo viên, xem lịch hôm nay, cảnh báo vắng sau 15 phút), ghi danh/thanh
  toán tập trung khi mở khóa, và tạo hàng loạt học viên theo lớp đầu kỳ.
  Tham số kịch bản (số lớp đồng thời, sĩ số, tỉ lệ online/hybrid) lấy từ dữ
  liệu vận hành dự kiến của trung tâm cộng biên dự phòng đã thống nhất, ghi
  trong báo cáo kiểm thử tải; không dùng con số bịa. Chi tiết kịch bản và
  cổng đạt ở [`test-plan.md`](../05-quality-process/test-plan.md) mục 4.
- Điểm danh hàng loạt và ghi danh hàng loạt ghi theo lô trong transaction có
  giới hạn kích thước, tránh N+1 và tránh giữ khóa dòng lâu; danh sách lớn
  luôn phân trang phía máy chủ. Truy vấn danh sách chính phải kiểm tra
  `EXPLAIN` với dữ liệu có quy mô giống thật trước khi phát hành tính năng.
- Connection pool có giới hạn rõ; truy vấn chậm ghi log kèm ngưỡng cảnh báo.
  Hết kết nối pool phải biểu hiện thành lỗi có kiểm soát kèm metric/cảnh báo,
  không treo request vô hạn.
- Cache chỉ cho dữ liệu đọc nhiều, ít đổi (cấu hình, danh mục) với thời gian
  hết hạn và xoá cache khi ghi; không cache dữ liệu phân quyền nhạy cảm
  không kèm phạm vi người dùng.
- Tiến trình không trạng thái để chạy nhiều bản sao sau load balancer khi
  cần; phiên đăng nhập và job dựa trên cơ sở dữ liệu, không bộ nhớ cục bộ.
  Worker nhiều bản sao phải chống xử lý trùng job bằng khóa/claim nguyên tử
  ở cơ sở dữ liệu.

## 11. Quan trắc và vận hành

Chi tiết trường log, danh mục metric, tracing, ngưỡng cảnh báo, SLO, trang
trạng thái và chi phí vận hành ở
[`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md); quy trình phát hành,
kiểm chứng sau phát hành, quay lui và runbook ở
[`deployment-and-operations.md`](../06-operations-customers/deployment-and-operations.md). Quy tắc tối
thiểu phía backend:

- Log cấu trúc JSON: thời gian, mức, `request_id`, `trace_id`/`span_id`,
  người dùng (mã nội bộ), domain, thời lượng, mã lỗi; không log bí mật, OTP,
  token hay dữ liệu nhạy cảm đầy đủ. Audit log nghiệp vụ lưu riêng ở cơ sở
  dữ liệu theo ADR-0005.
- Metric: tỉ lệ lỗi và độ trễ p50/p95/p99 theo route mẫu (không gắn id thật
  làm nhãn), hàng đợi job và tuổi job cũ nhất, pool cơ sở dữ liệu, webhook/
  đơn treo, chi phí kênh thông báo/AI. Cảnh báo khi lỗi tăng, độ trễ vượt
  SLO, job tồn đọng, sao lưu thất bại.
- Tracing OpenTelemetry theo ADR-0004 cho luồng quan trọng, truyền ngữ cảnh
  từ request sang job nền phát sinh.
- Health check tách liveness/readiness; readiness phản ánh cơ sở dữ liệu và
  phiên bản schema, không đỏ vì một tích hợp ngoài lỗi. Trang trạng thái nội
  bộ hiển thị phiên bản/commit đang chạy và trạng thái từng tích hợp.
- Tính năng quan trọng mới phải kèm log/metric/cảnh báo đủ để biết nó đang
  chạy đúng; thiếu quan trắc là lý do chưa mở tính năng cho người dùng thật.
- Phát hành: staging giống production, cùng một artifact cho staging và
  production, migration tương thích ngược, quay lui được; chỉ tuyên bố phát
  hành xong sau khi kiểm chứng binary/artifact đang chạy, chế độ runtime và
  định tuyến từ hệ thống thật. Changelog theo phiên bản.

## 12. Kiểm thử

- Kiểm thử đơn vị cho quy tắc nghiệp vụ thuần; kiểm thử tích hợp service +
  PostgreSQL thật (container) cho transaction, ràng buộc, phân quyền phạm vi.
- Kiểm thử hợp đồng API: OpenAPI sinh từ code bằng `utoipa` phải khớp
  handler thật (route, method, DTO, mã lỗi, envelope, phân trang); CI kiểm
  tra OpenAPI không lệch code và client TypeScript trong
  `packages/api-client` được sinh lại khớp OpenAPI — client viết tay hoặc
  sinh từ OpenAPI cũ là lỗi chặn merge. Thay đổi phá vỡ tương thích trong
  `/api/v1` (xóa/đổi nghĩa trường, siết validation làm app cũ lỗi) phải bị
  kiểm thử hợp đồng phát hiện; app desktop/mobile hai phiên bản gần nhất
  phải có kiểm thử tương thích với backend mới, và app quá cũ nhận
  `APP_VERSION_TOO_OLD` thay vì lỗi khó hiểu. Chi tiết ở
  [`test-plan.md`](../05-quality-process/test-plan.md) mục 8.
- Kiểm thử tải cho kịch bản giờ cao điểm điểm danh và ghi danh/tạo hàng loạt
  (mục 10), kiểm thử độ tin cậy bằng giả lập nhà cung cấp ngoài chậm/lỗi/
  gửi trùng, và diễn tập khôi phục từ bản sao lưu thật trên môi trường tách
  biệt; lịch và cổng đạt ở [`test-plan.md`](../05-quality-process/test-plan.md) mục 4–6. Kết quả
  kiểm thử tải/diễn tập chỉ ghi con số đã đo thật kèm cấu hình máy và dữ
  liệu kiểm thử.
- Mỗi lỗi sản xuất có kiểm thử hồi quy. Kiểm thử chạy trong CI; không merge
  khi kiểm thử đỏ trừ quyết định tường minh có ghi lý do.
- Dữ liệu kiểm thử dựng bằng factory/seed tiếng Anh rõ nghĩa; không dùng dữ
  liệu thật của học viên trong kiểm thử.

## 13. Quy ước mã nguồn Rust

Quy ước này chưng cất thêm từ
[BeautifulRust](https://github.com/morganlinton/BeautifulRust) (MIT, Morgan
Linton; bản thân nó tổng hợp Google Rust Style Guide, Rust API Guidelines,
Effective Rust, Rust Design Patterns và Microsoft Pragmatic Rust
Guidelines), áp dụng từ 16/12/2026. Cấu hình lint máy kiểm được nằm ở
`backend/clippy.toml` + khối `[lints]` trong `backend/Cargo.toml` (phỏng
theo `lints/` của BeautifulRust, điều chỉnh cho crate ứng dụng); mục này
ghi các quy tắc máy không kiểm hết được. Theo `conventions.md`: định danh
và comment tiếng Anh chuyên nghiệp, doc comment cho public API, giải thích
vì sao thay vì nhắc lại code.

### 13.1. Tư duy và mô hình hoá bằng kiểu

- Viết code "hình dáng Rust": lỗi bằng `Result`, tài nguyên bằng ownership
  và `Drop`, đa hình bằng trait/enum, vắng mặt bằng `Option`. Không dịch
  nguyên cấu trúc Java/Python (lớp `Manager`/`Factory` rỗng, `Deref` giả
  kế thừa, helper kiểu `throw_if_null`).
- Trạng thái không hợp lệ phải không biểu diễn được: enum thay cờ `bool`
  và comment "phải là X khi Y", newtype cho ID/đơn vị/tiền khi nhầm lẫn
  gây hậu quả (ví dụ tiền VND nguyên, không float), constructor có kiểm
  tra một lần ở biên rồi bên trong tin vào kiểu.
- Backend là ứng dụng, không phải thư viện công khai: ưu tiên đơn giản,
  kiểu cụ thể, không trừu tượng dự phòng. Quy tắc API thư viện
  (`missing_docs` từng trường, `#[non_exhaustive]`, `# Errors`/`# Panics`
  từng hàm) được nới trong `[lints]` kèm lý do ghi tại chỗ; tài liệu API
  nằm ở OpenAPI + danh mục mã lỗi. Crate dùng chung thật sự (nếu tách sau)
  áp lại các lint `[lib]` đó.
- `match` trên enum phải exhaustive, không dùng `_` nuốt biến thể mới;
  hàm trả giá trị quan trọng gắn `#[must_use]` khi bỏ qua là lỗi logic.

### 13.2. Ownership, mượn và clone

- Không clone để né borrow checker: kéo dài biến tạm bằng `let` có tên,
  rút ngắn phạm vi mượn bằng block, `std::mem::take`/`Option::take` khi
  chuyển trường ra khỏi `&mut self`, tách struct để mượn rời từng trường;
  clone dữ liệu nhỏ bất biến là lựa chọn có chủ đích và ghi comment nếu
  không hiển nhiên. `redundant_clone`/`clone_on_ref_ptr` bị lint chặn.
- Tham số nhận kiểu mượn tổng quát nhất: `&str` không `&String`, `&[T]`
  không `&Vec<T>`, `Option<&T>` không `&Option<T>`. Hàm lưu trữ/tiêu thụ
  đối số thì nhận theo giá trị `T`, chỉ đọc thì `&T`, sửa tại chỗ `&mut T`;
  không dùng `&mut` làm tham số đầu ra.
- Struct ưu tiên sở hữu dữ liệu (`String`, `Vec<u8>`) thay vì mang
  lifetime lan khắp nơi; lifetime khi cần đặt tên mô tả (`'src`, `'conn`).
  `Rc`/`Arc`/`RefCell`/`Mutex` chỉ khi chia sẻ sở hữu/biến đổi nội bộ là
  một phần thiết kế, không để trong chữ ký công khai.
- Iterator/combinator thay vòng lặp thủ công khi rõ hơn, nhưng không ép
  chuỗi combinator khó đọc; dựng chuỗi bằng `format!`/`write!`/`push_str`,
  không cộng `String` bằng `+` (lint `string_add`).

### 13.3. Lỗi, panic và cast

- Cấm `unwrap()` trong đường chạy sản xuất (lint `unwrap_used`; test được
  phép vì panic là assertion). `expect("lý do không thể lỗi")` là dạng
  được phép duy nhất khi bất biến đã chứng minh được. Lỗi truyền bằng
  `Result` và kiểu lỗi domain; hàm trả `Result` không panic thêm
  (`panic_in_result_fn`).
- Tham số `bool` bị lint chặn (`max-fn-params-bools = 0`): dùng enum hai
  biến thể hoặc tách hai hàm; ngoại lệ hẹp (cờ gương cột CSDL, helper
  test) dùng `#[expect(..., reason = "...")]` ghi lý do tại chỗ.
- Cast `as` mất thông tin bị lint chặn (`as_conversions`,
  `cast_possible_truncation`, `cast_sign_loss`): dùng `From`/`TryFrom`
  (bão hoà bằng `unwrap_or(MAX)` khi ngữ nghĩa cho phép) hoặc
  `cast_signed()`/`cast_unsigned()` khi đổi dấu là có chủ đích.
- `assert!` phải có thông điệp (`missing_assert_message`); không để
  `dbg!`/`todo!` sót; log qua `tracing`, không `println!`/`eprintln!`
  trong backend.

### 13.4. Unsafe, suppress và tài liệu

- Mọi khối `unsafe` có comment `// SAFETY:` giải thích bất biến và chỉ
  chứa một thao tác unsafe (`undocumented_unsafe_blocks`,
  `multiple_unsafe_ops_per_block`, `unsafe_op_in_unsafe_fn`).
- Suppress lint bằng `#[expect(clippy::..., reason = "...")]` ở phạm vi
  hẹp nhất: `expect` tự báo khi lint không còn kích hoạt để dọn suppress
  cũ; `#[allow]` chỉ cho code sinh tự động/macro và vẫn phải có `reason`
  (lint `allow_attributes`, `allow_attributes_without_reason`).
- Không đặt `#![deny(warnings)]` trong source (toolchain mới thêm cảnh
  báo sẽ vỡ build); ép cảnh báo thành lỗi ở CI bằng `-D warnings`.
  Cấu hình lint khai một chỗ trong `Cargo.toml`, không rải thuộc tính
  crate.
- DTO chứa bí mật (mật khẩu, token, mã một lần) không derive `Debug`;
  `missing_debug_implementations` được nới ở cấp crate vì lý do này,
  derive `Debug` xét từng kiểu khi an toàn.

### 13.5. Checklist trước khi bàn giao code Rust

Chạy và sửa hết những gì các lệnh sau báo, trước khi đẩy branch:

```bash
cargo fmt --manifest-path backend/Cargo.toml --check
cargo clippy --manifest-path backend/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path backend/Cargo.toml
```

- Sửa lint thay vì tắt lint; chỉ suppress khi lint sai cho đúng một mục,
  kèm `reason` như mục 13.4.
- Async không chặn luồng: việc nặng CPU đưa sang worker/`spawn_blocking`;
  không giữ lock qua điểm `await`.
- Phụ thuộc mới phải có lý do, kiểm tra giấy phép và mức bảo trì; khoá
  phiên bản bằng `Cargo.lock` commit trong repo.

## 14. Checklist duyệt backend

- [ ] Module đúng cấu trúc lớp mục 2, không phá vỡ ranh giới domain.
- [ ] Endpoint có OpenAPI, envelope, mã lỗi, phân trang/lọc/sắp xếp allowlist.
- [ ] Phân quyền theo phạm vi và chống IDOR có kiểm thử.
- [ ] Transaction, idempotency, optimistic locking đúng chỗ cần.
- [ ] Migration mới không sửa migration cũ; ràng buộc/chỉ mục đầy đủ.
- [ ] Log/metric/request_id đầy đủ; không lộ bí mật trong log/phản hồi.
- [ ] Lời gọi ngoài có timeout/thử lại giới hạn/circuit breaker; suy giảm có
      kiểm soát khi nhà cung cấp lỗi; webhook/voucher/ghi danh chống trùng
      nguyên tử ở cơ sở dữ liệu, có kiểm thử gửi đồng thời.
- [ ] OpenAPI khớp handler, client sinh tự động đã cập nhật, tương thích
      ngược `/api/v1` và app cũ hai phiên bản gần nhất không bị phá vỡ.
- [ ] Kiểm thử đơn vị + tích hợp cho nghiệp vụ và lỗi biên; kịch bản tải giờ
      cao điểm liên quan đã chạy khi thay đổi chạm điểm danh/ghi danh/import.
- [ ] `cargo fmt --check`, `clippy --all-targets -- -D warnings` (cấu
      hình lint mục 13), kiểm thử xanh trong CI; suppress lint nào cũng
      có `reason`, không `unwrap()`/`dbg!`/`todo!` sót trong code sản xuất.

## 15. Bài học áp dụng từ go8 (tham khảo, không sao chép)

Dự án tham khảo [gmhafiz/go8](https://github.com/gmhafiz/go8) là starter kit
Go (Chi, sqlx, ent, OpenTelemetry). LMS dùng Rust nên không lấy cú pháp hay
thư viện Go; chỉ áp dụng các nguyên tắc tốt sau, đã chuyển hoá sang Rust:

| Nguyên tắc từ go8 | Áp dụng trong LMS (Rust) |
| --- | --- |
| Phân lớp handler → business logic → database, phụ thuộc tiêm từ ngoài vào trong | `handlers → service → repository`, dependency truyền qua `AppState`/constructor; khớp Clean Architecture thực dụng ADR-0010 |
| Cấu trúc thư mục rõ ràng theo domain, biết ngay middleware/domain/config/migration ở đâu | `modules/<domain>/` theo mục 2; domain mới sao chép template vertical slice |
| Cấu hình một nguồn từ biến môi trường, có `env.example` | Cấu hình qua biến môi trường + file `.env.example` không chứa bí mật thật; thiếu cấu hình bắt buộc thì dừng khởi động kèm thông báo rõ |
| Validation trả nhiều lỗi cùng lúc | DTO validation gom mọi lỗi trường và trả một lần theo `api-error-codes.md`, không bắt client sửa từng lỗi một |
| Filter (input DTO) và Resource (output DTO) riêng cho phân trang/phản hồi | DTO lọc/phân trang và DTO phản hồi tách khỏi entity; envelope thống nhất mục 4 |
| Lệnh liệt kê route | Có lệnh/endpoint nội bộ liệt kê route để đối chiếu OpenAPI và kiểm thử hợp đồng |
| Task runner thống nhất cho format, lint, test, coverage, build, migrate, seed | `just` làm task runner duy nhất: `just fmt`, `just lint`, `just test`, `just coverage`, `just migrate`, `just seed`, `just build` |
| Migration và seed là lệnh riêng, chạy lặp lại được | Migration sqlx + seed dữ liệu mẫu tách lệnh; seed chỉ cho môi trường dev/test |
| Kiểm thử ba tầng: unit (handler/use case/repository), integration, e2e bằng container tạm | Unit cho service, integration với PostgreSQL thật, e2e luồng chính bằng môi trường container dùng một lần |
| Kiểm tra lỗ hổng phụ thuộc trong quy trình kiểm tra | `cargo audit` (hoặc tương đương) trong CI; phụ thuộc có lỗ hổng nghiêm trọng chặn merge |
| OpenTelemetry ngay từ đầu | Theo ADR-0004 và `observability-and-slo.md` |
| Hot reload khi phát triển | Công cụ watch cho backend/frontend ở môi trường dev, không dùng ở production |
| Cache là lớp tuỳ chọn rõ ràng | Chỉ thêm cache khi có số đo, theo `platform-rules.md`; không cache mặc định mọi truy vấn |

Điểm **không** áp dụng từ go8: cú pháp/thư viện Go, ent ORM, cookie session
làm cơ chế xác thực chính (LMS dùng JWT + refresh rotation theo mục 6),
Swagger sinh từ comment (LMS sinh OpenAPI từ code bằng utoipa).

## 16. Đối chiếu checklist thiết kế backend chuyên nghiệp

Bảng này đối chiếu các khía cạnh thiết kế backend chuẩn với tài liệu của dự
án và bổ sung các điểm còn thiếu thành quy tắc chính thức.

| Khía cạnh | Đã quy định ở | Bổ sung/chốt tại đây |
| --- | --- | --- |
| Domain & Data Model | `architecture.md`, `database-rules.md`, `glossary.md` | Phân biệt dữ liệu transactional (ghi nghiệp vụ, nhất quán mạnh) với analytical/audit (báo cáo, nhật ký): báo cáo nặng không chạy trên đường ghi chính; audit log chỉ ghi thêm, không sửa |
| API & Contract | `api-specification.md`, `api-error-codes.md`, `validation-rules.md` | Phân trang offset mặc định cho bảng quản trị; cursor chỉ cho dòng dữ liệu liên tục (thông báo, nhật ký) khi offset gây trùng/thiếu bản ghi |
| Authentication & Authorization | `security-rules.md`, `rbac-permission-matrix.md` | AuthN: JWT + refresh rotation (OAuth2/OIDC chỉ khi tích hợp đăng nhập bên ngoài); AuthZ: RBAC theo vai trò cộng kiểm tra thuộc tính phạm vi kiểu ABAC (trung tâm, cơ sở, lớp phụ trách, quan hệ phụ huynh–học viên); least privilege mặc định |
| Consistency & Concurrency | Mục 3, 5 tài liệu này; `platform-rules.md` | Isolation mặc định Read Committed; nâng mức hoặc khóa bi quan (`SELECT ... FOR UPDATE`) chỉ cho tranh chấp thật (suất lớp, thanh toán, bảng lương); optimistic locking cho sửa hồ sơ/lịch; idempotency + outbox cho mutation quan trọng và đồng bộ sự kiện |
| Caching & Async | `platform-rules.md`, mục 8, 10 | Chống cache stampede bằng khóa làm mới/gia hạn sớm; chống penetration bằng không cache kết quả rỗng lâu và kiểm tra tồn tại trước; tác vụ nặng (mail/Zalo, OCR, export, webhook) luôn qua job nền |
| Security | `security-rules.md`, `security-testing-plan.md` | TLS mọi kết nối, mã hoá at-rest cho dữ liệu nhạy cảm, secret qua kho bí mật, rate limit, chống injection/CSRF/SSRF/IDOR, audit hành động nhạy cảm |
| Observability & Operations | `observability-and-slo.md`, mục 11 | Metric theo RED cho API (rate, errors, duration) và USE cho tài nguyên (utilization, saturation, errors); health `/health` và readiness `/ready` tách riêng; graceful shutdown: ngừng nhận request mới, hoàn tất request/job đang chạy trong thời hạn, rồi mới tắt |
| Testing & Deployment | `test-plan.md`, `deployment-and-operations.md`, `git-and-review-rules.md` | Unit nghiệp vụ, integration DB/API/job, e2e luồng chính; migration rollback an toàn, CI/CD, cấu hình tách dev/staging/prod |

### Quy trình thiết kế một tính năng backend

1. Làm rõ bài toán và NFR: luồng nghiệp vụ chính, quy mô kỳ vọng (người dùng
   đồng thời, QPS giờ cao điểm điểm danh/ghi danh, dung lượng dữ liệu), độ
   trễ mục tiêu, SLA, ràng buộc chi phí/hạ tầng — ghi vào issue tính năng.
2. Vẽ luồng dữ liệu và ranh giới: actor, module, kho dữ liệu, hệ thống
   ngoài; dữ liệu đi đâu và đổi trạng thái thế nào (sơ đồ Mermaid khi phức tạp).
3. Thiết kế schema và API contract trước khi code: bảng, ràng buộc, chỉ mục
   theo truy vấn thật, máy trạng thái (state machine) của thực thể, payload
   request/response/error để FE/mobile/BE thống nhất sớm.
4. Rà soát edge case và failure mode: request chạy hai lần, cơ sở dữ liệu
   chậm 5 giây, hàng đợi job kẹt, webhook đến trùng/muộn, mất mạng giữa
   chừng — mỗi trường hợp có hành vi dự kiến và kiểm thử.
5. Chốt kế hoạch vận hành: cấu hình, migration, giám sát lỗi, rollback khi
   deploy sự cố.

### Dấu hiệu thiết kế đạt chuẩn

- Đọc cấu trúc module là hiểu nghiệp vụ chính và nơi giao tiếp hạ tầng.
- Lỗi phân biệt rõ: lỗi client 4xx, lỗi tạm thời thử lại được, lỗi hệ thống
  nghiêm trọng cần cảnh báo.
- Nghiệp vụ lõi ít cột chặt vào framework/nhà cung cấp; thay adapter không
  sửa nghiệp vụ.
- Mọi quyết định lớn (SQL/NoSQL, đồng bộ/bất đồng bộ, monolith/tách dịch vụ,
  offset/cursor, khóa lạc quan/bi quan) ghi trade-off minh bạch trong ADR
  hoặc issue tính năng.


## 17. Bổ sung từ review liên phòng ban

Cần catalog sự kiện domain/quy tắc đặt tên sự kiện outbox, chính sách lưu trữ/xoá theo loại dữ liệu, ước lượng quy mô thật (trung tâm, học viên, buổi/ngày, QPS giờ cao điểm) để chốt hạ tầng/NFR.
