# Quan trắc và SLO (Observability and SLO)

Tài liệu này quy định cách LMS Center Platform tự quan sát chính mình: log,
metric, tracing, cảnh báo, mục tiêu chất lượng dịch vụ (SLO), trang trạng thái
và chi phí vận hành. Mục tiêu là phát hiện sự cố từ số đo trước khi học viên,
phụ huynh hay giảng viên phải báo, và khi có sự cố thì truy vết được một yêu
cầu cụ thể từ đầu tới cuối thay vì đoán.

**Phạm vi.** Áp dụng cho backend Rust (Axum + Tokio + sqlx + PostgreSQL),
worker nền, web Nuxt 4 và ứng dụng Tauri 2 trong phần báo lỗi phía client.
Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026) và chưa có số đo
thật; mọi ngưỡng trong tài liệu này là **mục tiêu ban đầu để chốt và hiệu
chỉnh bằng số đo thật sau khi chạy**, không phải cam kết đã đạt. Quan trắc có
từ GĐ1 (log cấu trúc, `request_id`, health/metrics), ngăn xếp đầy đủ hoàn
thiện dần theo giai đoạn vận hành; MVP là GĐ0–GĐ3 cộng thông báo tối thiểu.

**Tài liệu liên quan:** [kiến trúc](../03-backend-data/architecture.md) mục 1.1,
[ADR-0004 OpenTelemetry](../adr/0004-opentelemetry-observability.md),
[quy tắc backend](../03-backend-data/backend-rules.md) mục 10–11,
[triển khai và vận hành](../06-operations-customers/deployment-and-operations.md),
[tích hợp bên ngoài](../03-backend-data/external-integrations.md),
[kế hoạch kiểm thử](../05-quality-process/test-plan.md).

## 1. Nguyên tắc

1. **Đo được mới tối ưu, cảnh báo được mới yên tâm.** Tính năng mới quan trọng
   phải kèm log/metric đủ để trả lời "nó có đang chạy đúng không" mà không cần
   vào cơ sở dữ liệu xem tay.
2. **Một yêu cầu, một dấu vết.** Mọi request có `request_id`; log, trace và
   phản hồi lỗi cùng mang mã này để người dùng báo lỗi kèm mã, vận hành tra
   đúng dòng log.
3. **Không log bí mật và dữ liệu nhạy cảm.** Mật khẩu, token, khóa API, nội
   dung OTP không bao giờ vào log. Số điện thoại/email che một phần; dữ liệu
   học viên chỉ log mã định danh nội bộ khi cần truy vết.
4. **Cảnh báo phải hành động được.** Mỗi cảnh báo nêu rõ: chuyện gì, mức độ,
   ảnh hưởng tới ai, xem ở đâu, xử lý đầu tiên thế nào (liên kết runbook).
   Cảnh báo không ai xử lý được thì sửa ngưỡng hoặc xóa, tránh mệt mỏi vì
   cảnh báo giả.
5. **Chuẩn mở, không khóa nhà cung cấp.** OpenTelemetry cho log/metric/trace;
   đổi backend lưu trữ không phải viết lại code đo.

## 2. Log cấu trúc JSON

Backend dùng `tracing` + `tracing-subscriber` xuất JSON một dòng một sự kiện
ở staging/production (development có thể đọc dạng văn bản). Trường tối thiểu:

| Trường | Ý nghĩa |
| --- | --- |
| `timestamp` | Thời điểm UTC, định dạng ISO 8601 |
| `level` | `ERROR` / `WARN` / `INFO` / `DEBUG` |
| `message` | Mô tả ngắn tiếng Anh, ổn định để lọc (không ghép dữ liệu biến thiên vào message) |
| `request_id` | Mã yêu cầu xuyên suốt; job nền dùng `job_id` tương ứng |
| `trace_id`, `span_id` | Liên kết sang tracing (mục 4) |
| `service`, `environment`, `version` | Tên dịch vụ, môi trường, phiên bản/commit đang chạy |
| `user_id`, `role` | Người thực hiện khi đã xác thực; không log tên/SĐT/email đầy đủ |
| `domain`, `operation` | Module nghiệp vụ và thao tác, ví dụ `attendance`, `student_batch_checkin` |
| `duration_ms`, `status_code` | Với log kết thúc request |
| `error_code` | Mã lỗi tiếng Anh ổn định như trong envelope API, khi có lỗi |

Quy tắc ghi log:

- `ERROR`: lỗi cần người xử lý (5xx, job thất bại hết lượt thử, webhook không
  xử lý được). `WARN`: bất thường tự hồi phục được (thử lại thành công, nhà
  cung cấp ngoài chậm). `INFO`: sự kiện nghiệp vụ quan trọng (đăng nhập quản
  trị, phát hành, thanh toán được xác nhận, import hoàn tất) — ghi mã định
  danh và kết quả, không ghi nội dung nhạy cảm. `DEBUG` tắt ở production mặc
  định.
- Lỗi hệ thống ghi đầy đủ nguyên nhân phía máy chủ kèm `request_id`, nhưng
  phản hồi cho client chỉ gồm mã lỗi chung, không lộ stack trace/SQL.
- Nhật ký kiểm toán (audit log) nghiệp vụ — ai đổi điểm, ai duyệt lương, ai
  sửa hồ sơ — lưu trong cơ sở dữ liệu theo ADR-0005, tách khỏi log vận hành;
  log vận hành không thay thế audit log và ngược lại.
- Thời gian lưu log do chủ dự án chốt theo nhu cầu điều tra và chi phí; log
  chứa dữ liệu cá nhân gián tiếp nên áp dụng quyền truy cập tối thiểu và xóa
  theo lịch, không giữ vô hạn theo mặc định.

## 3. Metric

Metric xuất theo chuẩn OpenTelemetry/Prometheus tại endpoint metrics nội bộ
(không công khai ra internet; bảo vệ bằng mạng nội bộ hoặc xác thực). Nhóm
metric tối thiểu:

**Đã triển khai GĐ1:** `GET /metrics` trả định dạng text Prometheus
(`text/plain; version=0.0.4`) gồm `http_server_requests_total` và histogram
`http_server_request_duration_seconds` theo method + **route template** +
status (đường dẫn không khớp route gom vào nhãn `unmatched`; nhãn không bao
giờ chứa id bản ghi hay dữ liệu cá nhân), gauge
`http_server_requests_in_flight`, `lms_db_pool_connections{state="total"|"idle"}`
và `lms_build_info`. Endpoint **tắt mặc định**: chỉ mở khi đặt `METRICS_TOKEN`
(tối thiểu 16 ký tự, sai thì backend không khởi động) và scraper gửi
`Authorization: Bearer <token>` (so sánh hằng thời gian; thiếu/sai trả
`401 AUTHENTICATION_REQUIRED`); không đặt token thì trả `404
RESOURCE_NOT_FOUND` như route không tồn tại. Lượt scrape `/metrics` không tự
đếm vào số liệu. Bộ đếm nằm trong bộ nhớ tiến trình (đúng cho một bản sao
backend, reset khi khởi động lại theo chuẩn counter Prometheus); ngăn xếp
Collector/Prometheus/Grafana đầy đủ và metric nghiệp vụ theo domain thuộc
giai đoạn vận hành sau.

### 3.1. HTTP và hệ thống (RED)

- Số request theo route/method/status (`http_server_requests_total` hoặc tên
  tương đương theo chuẩn OTel), tỉ lệ lỗi 5xx và 4xx tách riêng.
- Độ trễ theo route: p50/p95/p99 (histogram), request đang xử lý, kích thước
  phản hồi khi cần.
- WebSocket: kết nối đang mở, tin nhắn gửi/nhận, lỗi đóng kết nối (live
  cockpit, poll, whiteboard).
- Tiến trình: CPU, bộ nhớ, số task Tokio; máy chủ: đĩa, mạng, tải hệ thống.

### 3.2. Cơ sở dữ liệu và hàng đợi

- Pool sqlx: kết nối đang dùng/rảnh/chờ, thời gian chờ lấy kết nối.
- Truy vấn chậm vượt ngưỡng cấu hình: số lượng và thời lượng, kèm tên truy
  vấn/route (không log tham số nhạy cảm).
- Hàng đợi job/outbox: độ sâu hàng đợi, tuổi job cũ nhất, job thành công/thất
  bại/dead letter theo loại job, thời gian xử lý job.
- Migration: phiên bản schema hiện tại xuất thành metric/thông tin phiên bản
  để đối chiếu sau phát hành.

### 3.3. Nghiệp vụ và chi phí

Metric nghiệp vụ đặt tên tiếng Anh dạng `lms_<domain>_<measure>`, ví dụ đã nêu
trong [architecture.md](../03-backend-data/architecture.md): `lms_attendance_checkin_total`,
`lms_vietqr_checkout_total`, `lms_teacher_late_alerts_total`,
`lms_video_heartbeats_total`. Bổ sung khi triển khai từng domain:

- Thanh toán: đơn tạo/đã thanh toán/treo/quá hạn, webhook nhận/trùng/lỗi chữ
  ký/không khớp đơn (xem [external-integrations.md](../03-backend-data/external-integrations.md)).
- Thông báo: tin gửi theo kênh (Zalo OA/SMS/email/push), giao thành công/thất
  bại, chi phí ước tính theo kênh.
- AI: số lượt gọi, token/chi phí theo tính năng, lỗi/timeout của nhà cung cấp.
- Import dữ liệu: số dòng thành công/lỗi theo đợt nhập (xem
  [data-migration-and-import.md](../06-operations-customers/data-migration-and-import.md)).
- Xác thực: đăng nhập thành công/thất bại, khóa tài khoản, OTP gửi/thất bại —
  phục vụ phát hiện tấn công dò mật khẩu.

Nhãn (label) metric giữ số lượng giá trị thấp: route dùng mẫu path
(`/api/v1/classes/{id}`) không dùng id thật; cấm gắn `user_id`, SĐT, email làm
nhãn vì làm bùng nổ số chuỗi metric và lộ dữ liệu.

## 4. Tracing OpenTelemetry

Theo [ADR-0004](../adr/0004-opentelemetry-observability.md):

- Span tự động cho HTTP inbound (middleware Axum/`tower-http`), truy vấn
  PostgreSQL và lời gọi dịch vụ ngoài; span thủ công cho logic nặng hoặc quan
  trọng như sinh lịch lặp, tính lương, sinh payload VietQR, import hàng loạt.
- Truyền ngữ cảnh W3C `traceparent` giữa client–backend khi khả thi và từ
  request sang job nền phát sinh, để một thao tác người dùng truy vết được cả
  phần xử lý bất đồng bộ (ví dụ thanh toán → webhook → ghi danh → thông báo).
- Thuộc tính span dùng tên chuẩn OTel (`http.request.method`, `http.route`,
  `http.response.status_code`, `db.system`...), không gắn dữ liệu cá nhân hay
  bí mật vào thuộc tính span.
- Tỉ lệ lấy mẫu (sampling) cấu hình theo môi trường: development/staging lấy
  mẫu cao để gỡ lỗi, production lấy mẫu theo tải và chi phí lưu trữ, nhưng
  luôn giữ trace của request lỗi khi cơ chế lấy mẫu cho phép (tail-based
  sampling nếu hạ tầng hỗ trợ). Con số cụ thể chốt khi có tải thật; ADR-0004
  từng nêu mức tham khảo cho lưu lượng lớn, không áp cứng khi chưa đo.
- Giai đoạn đầu có thể chỉ log JSON + `trace_id` + health/metrics; Collector,
  Prometheus, Loki, Jaeger/Tempo và Grafana (hoặc dịch vụ tương đương) bổ
  sung ở giai đoạn vận hành theo kế hoạch Project #12. Quyết định chọn tự vận
  hành hay dùng dịch vụ quản lý ghi thành ADR/cập nhật tài liệu này kèm lý do
  chi phí.

## 5. Health check và trang trạng thái

- `liveness`: tiến trình còn sống, không phụ thuộc dịch vụ ngoài — dùng cho
  quyết định khởi động lại tiến trình.
- `readiness`: sẵn sàng nhận lưu lượng — kiểm tra kết nối PostgreSQL, phiên
  bản schema đã áp dụng, cấu hình bắt buộc hợp lệ. Dịch vụ ngoài (Zalo, AI)
  lỗi không làm readiness đỏ toàn hệ thống; trạng thái từng tích hợp báo riêng
  để suy giảm có kiểm soát thay vì sập toàn bộ.
- Endpoint health/metrics không lộ thông tin nhạy cảm (không trả chuỗi kết
  nối, phiên bản chi tiết của phụ thuộc ra công khai nếu không cần).
- **Trang trạng thái nội bộ** cho vận hành: phiên bản/commit đang chạy, môi
  trường, trạng thái cơ sở dữ liệu/hàng đợi/tích hợp ngoài, sao lưu gần nhất,
  cảnh báo đang mở. Chỉ vai trò quản trị xem được.
- **Trang trạng thái công khai** (nếu chủ dự án quyết định có): chỉ trạng thái
  tổng quát theo nhóm dịch vụ (đăng nhập, học trực tuyến, thanh toán, thông
  báo) và thông báo bảo trì/sự cố đã được duyệt nội dung; không hiển thị
  metric nội bộ, không tự động đăng chi tiết sự cố chưa kiểm chứng.

### 5.1. Tắt máy êm (graceful shutdown)

**Đã triển khai GĐ1** cho backend HTTP, theo yêu cầu ở
[backend-rules.md](../03-backend-data/backend-rules.md) mục 16 (ngừng nhận
request mới, hoàn tất request đang chạy, rồi mới tắt):

- Backend nghe `SIGINT` (Ctrl+C khi chạy trực tiếp) và `SIGTERM` trên Unix —
  tín hiệu Docker/systemd gửi khi dừng container/dịch vụ. Ngoài Unix chỉ áp
  dụng Ctrl+C.
- Khi nhận một trong hai tín hiệu, backend ghi log cấu trúc kèm tên tín hiệu
  (`signal`), ngừng nhận kết nối mới và chờ các request đang xử lý hoàn tất
  (Axum `with_graceful_shutdown`), sau đó ghi log xác nhận đã tắt xong và kết
  thúc với mã thoát thành công nếu máy chủ HTTP không lỗi. Nhờ vậy
  deploy/khởi động lại không cắt request đang chạy giữa chừng.
- **Timeout cứng cho mỗi request (đã triển khai GĐ1):** handler không trả lời
  trong ngân sách `REQUEST_TIMEOUT_SECONDS` (mặc định 30 giây, khoảng
  1–300, sai khoảng backend không khởi động) bị huỷ và client nhận
  `504 REQUEST_TIMEOUT` theo envelope thống nhất, vẫn mang `X-Request-Id`,
  header bảo mật và được ghi vào metric như một mẫu 504. Transaction chưa
  commit bị rollback khi huỷ, nhưng thao tác ghi đã commit trước mốc timeout
  vẫn giữ nguyên — client phải kiểm tra trạng thái trước khi thử lại thao tác
  ghi (danh mục mã lỗi `REQUEST_TIMEOUT`). Việc CPU đồng bộ (ví dụ băm
  Argon2) chỉ bị ngắt ở điểm chờ tiếp theo, không bị cắt giữa chừng. Nhờ
  timeout này, quá trình tắt êm chờ tối đa khoảng ngân sách của request đang
  chạy lâu nhất; tầng giám sát tiến trình (thời gian chờ dừng của Docker
  `stop_grace_period`/`--stop-timeout` hoặc systemd `TimeoutStopSec`, hết hạn
  thì `SIGKILL`) vẫn là giới hạn cuối và cần đặt dài hơn ngân sách timeout.
- Phạm vi hiện tại là request HTTP đang xử lý; backend chưa có worker/job nền
  riêng. Khi bổ sung job nền, cơ chế chờ job đang chạy hoàn tất phải được
  thiết kế riêng và cập nhật vào mục này.

## 6. SLO và SLI

SLO là mục tiêu chất lượng đo bằng SLI trong cửa sổ thời gian; dưới đây là
**đề xuất ban đầu cho MVP**, chủ dự án chốt chính thức trước khi công bố với
người dùng, và hiệu chỉnh sau giai đoạn chạy thật đầu tiên. Không dùng SLO
này để quảng bá khi chưa có số đo.

| SLI | Cách đo | SLO đề xuất ban đầu | Ghi chú |
| --- | --- | --- | --- |
| Sẵn sàng API lõi | Tỉ lệ request thành công (không phải 5xx) trên các route lõi: đăng nhập, danh sách lớp/lịch, điểm danh, ghi danh | ≥ 99,5% theo tháng | Loại trừ bảo trì đã thông báo trước; đo từ metric máy chủ, đối chiếu kiểm tra tổng hợp |
| Độ trễ API đọc | p95 thời gian phản hồi route đọc ở tải điển hình | < 300 ms | Mục tiêu ban đầu đã nêu ở [backend-rules.md](../03-backend-data/backend-rules.md) mục 10 |
| Độ trễ API ghi | p95 thời gian phản hồi route ghi thông thường | < 800 ms | Không tính import hàng loạt, sinh báo cáo nặng — các tác vụ này chạy nền và đo riêng |
| Điểm danh giờ cao điểm | p95 của điểm danh hàng loạt và tỉ lệ lỗi trong khung giờ bắt đầu buổi học | Cùng ngưỡng ghi ở trên, đo riêng theo khung giờ | Kịch bản tải ở [test-plan.md](../05-quality-process/test-plan.md) |
| Xử lý webhook thanh toán | Thời gian từ nhận webhook hợp lệ tới cập nhật đơn/ghi danh | p95 < 1 phút, không mất webhook hợp lệ | Webhook trùng không tính là lỗi; đơn treo có đối soát |
| Giao thông báo | Tỉ lệ tin được nhà cung cấp chấp nhận/giao theo kênh | Theo dõi theo kênh email/Zalo OA (kênh đầu tiên theo ADR-0011), chốt ngưỡng sau khi có số liệu thật | Phụ thuộc nhà cung cấp; tách lỗi hệ thống khỏi lỗi địa chỉ người nhận |
| Sao lưu | Tỉ lệ lần sao lưu hằng ngày thành công và tuổi bản sao lưu tốt gần nhất | 100% lần chạy có kết quả rõ ràng; bản tốt gần nhất không quá chu kỳ sao lưu đã chốt | Kèm diễn tập khôi phục ở [deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md) mục 6 |

Quy tắc vận hành SLO:

- Ngân sách lỗi (error budget): khi SLO tháng bị đe dọa, ưu tiên độ tin cậy
  (vá lỗi, giảm phát hành tính năng rủi ro) hơn tốc độ ra tính năng; quyết
  định đánh đổi ghi lại, không âm thầm bỏ SLO.
- Báo cáo SLO định kỳ (đề xuất hằng tháng) từ số đo thật: SLI đạt được, sự cố
  ảnh hưởng, nguyên nhân, việc cải thiện. Tháng chưa có dữ liệu thì ghi "chưa
  đo", không điền số ước lượng.
- SLO nội bộ chặt hơn cam kết công khai (nếu có cam kết với học viên/trung
  tâm đối tác) để còn khoảng đệm xử lý.

## 7. Cảnh báo

Cảnh báo chia mức: **khẩn** (ảnh hưởng người dùng ngay, cần xử lý tức thời),
**cảnh báo** (suy giảm, xử lý trong giờ vận hành), **thông tin** (ghi nhận xu
hướng). Ngưỡng dưới đây là điểm khởi đầu, hiệu chỉnh theo số đo thật để tránh
cảnh báo giả; mỗi cảnh báo liên kết runbook tương ứng trong
[deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md) mục 7.

| Tín hiệu | Ngưỡng khởi đầu đề xuất | Mức | Hành động đầu tiên |
| --- | --- | --- | --- |
| Readiness đỏ / không có instance sẵn sàng | Kéo dài hơn vài phút liên tục | Khẩn | Kiểm tra tiến trình, cơ sở dữ liệu, phát hành gần nhất |
| Tỉ lệ lỗi 5xx | Vượt ngưỡng nền rõ rệt trong cửa sổ ngắn (ví dụ > 2% request trong 10 phút, có lưu lượng đủ lớn) | Khẩn | Log theo route/`request_id`, cân nhắc quay lui/tắt cờ |
| Độ trễ p95 API lõi | Vượt SLO độ trễ kéo dài trong cửa sổ đo | Cảnh báo | Truy vấn chậm, pool kết nối, tải bất thường |
| Pool cơ sở dữ liệu cạn/chờ lâu | Kết nối chờ tăng liên tục | Khẩn/Cảnh báo theo mức | Xác định truy vấn giữ kết nối, khóa bảng |
| Hàng đợi job tồn đọng | Tuổi job cũ nhất vượt ngưỡng theo loại job (thông báo nhắc lịch nhạy cảm hơn báo cáo) | Cảnh báo | Worker có chạy không, dead letter, lỗi nhà cung cấp |
| Webhook thanh toán lỗi chữ ký tăng bất thường | Tăng đột biến so với nền | Cảnh báo | Kiểm tra cấu hình bí mật, nguồn gửi, khả năng bị dò |
| Đơn thanh toán treo | Đơn quá hạn chưa đối soát vượt số lượng/thời gian đã chốt | Cảnh báo | Đối soát theo [external-integrations.md](../03-backend-data/external-integrations.md) |
| Sao lưu thất bại hoặc bản tốt quá cũ | Ngay lần thất bại đầu tiên | Khẩn | Runbook sao lưu; chạy lại và xác nhận đọc được |
| Dung lượng đĩa | Còn trống dưới ngưỡng an toàn đã cấu hình | Cảnh báo → Khẩn khi sắp đầy | Xác định nguồn tăng, không xóa bản sao lưu duy nhất |
| Chứng chỉ TLS sắp hết hạn | Trước hạn đủ thời gian gia hạn (đề xuất 14 ngày) | Cảnh báo | Gia hạn và kiểm chứng sau gia hạn |
| Chi phí kênh thông báo/AI | Vượt ngân sách kỳ hoặc tăng bất thường theo ngày | Cảnh báo | Kiểm tra vòng lặp gửi/gọi, hạn mức, tắt tính năng gây chi phí |
| Đăng nhập thất bại tăng đột biến | Vượt nền rõ rệt theo IP/tài khoản | Cảnh báo | Rate limit, khóa tạm thời, rà soát nhật ký bảo mật |

Kênh nhận cảnh báo và người trực do chủ dự án chốt (câu hỏi mở mục 9); cảnh
báo khẩn không chỉ gửi vào một kênh duy nhất dễ bị bỏ lỡ. Sau mỗi sự cố, rà
soát cảnh báo đã kêu đúng/chậm/không kêu và cập nhật ngưỡng.

## 8. Chi phí vận hành

Theo dõi chi phí theo nhóm, báo cáo định kỳ (đề xuất hằng tháng) bằng số liệu
hóa đơn thật của nhà cung cấp, không ước lượng thay số thật:

| Nhóm chi phí | Đo bằng gì | Cách kiểm soát |
| --- | --- | --- |
| Máy chủ/container, cơ sở dữ liệu, object storage, băng thông | Hóa đơn hạ tầng; dung lượng lưu trữ và lưu lượng theo metric | Kích thước theo tải đo được; vòng đời xóa file/log cũ; nén và giới hạn dung lượng tải lên |
| Quan trắc (log/metric/trace) | Dung lượng ingest/lưu trữ theo tín hiệu | Lấy mẫu trace, thời gian lưu log, nhãn metric ít giá trị, tắt `DEBUG` production |
| Kênh thông báo Zalo OA/SMS/email/push | Số tin theo kênh × đơn giá nhà cung cấp; metric mục 3.3 | Mẫu tin gọn, chống gửi trùng, chọn kênh theo mức quan trọng, hạn mức cảnh báo |
| Thanh toán VietQR/webhook Casso | Phí Casso theo giao dịch/kỳ | Đối soát phí với số giao dịch thật trong báo cáo đối soát |
| Video/meeting (YouTube unlisted, sau này tự host; Zoom/Google Meet) | Gói thuê bao hoặc theo phút/dung lượng khi tự host | Theo dõi chi phí khi chuyển tự host; xem [external-integrations.md](../03-backend-data/external-integrations.md) và ADR-0011 |
| AI | Token/lượt gọi theo tính năng | Ngân sách tháng, giới hạn theo người dùng/tính năng, cache kết quả phù hợp, tắt khi vượt ngân sách |
| Hóa đơn điện tử/kế toán | Số hóa đơn/phí thuê bao | Chỉ phát hành khi nghiệp vụ yêu cầu, đối soát số lượng |

Mỗi tích hợp ngoài khi đưa vào vận hành phải có: chủ sở hữu chi phí, hạn mức
cảnh báo, cách tắt khẩn cấp và dòng chi phí trong báo cáo tháng. Tính năng
không đo được chi phí thì chưa sẵn sàng mở cho toàn bộ người dùng.

**Đã triển khai sổ chi phí (GĐ9, tính năng 89, issue #54, migration
`0070_operating_costs`):** nhân viên ghi từng khoản chi từ hoá đơn thật
theo 7 nhóm trên cộng `other` và kỳ tháng (`POST|GET
/api/v1/admin/analytics/operating-costs`), đặt trần ngân sách tháng cho
từng nhóm (`PUT .../operating-costs/budgets`; không đặt nghĩa là không
có ngưỡng, không có ngân sách mặc định) và xem tổng hợp tháng kèm cờ
vượt ngân sách (`GET .../operating-costs/summary`, cảnh báo sớm từ 80%
ngân sách — giả định chờ chủ dự án chốt). Đây là sổ ghi tay: hệ thống
chưa gọi API thanh toán của nhà cung cấp và chưa gửi cảnh báo chủ động
khi vượt ngân sách; hai phần đó chờ chủ dự án chốt nhà cung cấp/kênh
cảnh báo.

## 9. Checklist và câu hỏi mở

Checklist trước khi mở một tính năng quan trọng cho người dùng thật:

- [ ] Log JSON đủ trường mục 2, không lộ bí mật/dữ liệu nhạy cảm.
- [ ] Metric thành công/lỗi/độ trễ và metric chi phí (nếu dùng dịch vụ ngoài).
- [ ] Trace xuyên suốt các bước bất đồng bộ quan trọng.
- [ ] Cảnh báo có ngưỡng, mức độ, runbook; đã thử kích hoạt cảnh báo ở staging.
- [ ] SLI liên quan đo được trên dashboard; SLO (nếu áp dụng) đã được chốt.
- [ ] Trang trạng thái nội bộ phản ánh đúng phiên bản và trạng thái tích hợp.

Câu hỏi mở cần chủ dự án chốt:

1. Tự vận hành ngăn xếp quan trắc (Collector/Prometheus/Loki/Jaeger/Grafana)
   hay dùng dịch vụ quản lý; ngân sách tháng cho quan trắc.
2. SLO chính thức cho MVP và có công bố trang trạng thái công khai hay không.
3. Kênh nhận cảnh báo khẩn và người trực ngoài giờ; thời gian lưu log/metric/
   trace.
4. Ngưỡng ngân sách cảnh báo cho thông báo, AI và hạ tầng theo tháng.
