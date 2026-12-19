# Quy Tắc Nền Tảng Dùng Chung — LMS Center Platform

> **Mục đích:** quy định thống nhất các cơ chế nền tảng dùng chung cho mọi
> domain — tìm kiếm toàn cục, cache, hàng đợi job/outbox, feature flag và
> rate limit — để từng phân hệ không tự chế cách riêng gây lệch hành vi,
> rò rỉ phân quyền hoặc khó vận hành. **Phạm vi:** backend Rust modular
> monolith (Axum + Tokio + sqlx + PostgreSQL, Clean Architecture thực dụng
> theo ADR-0010) phục vụ web Nuxt 4 và desktop/mobile Tauri 2 qua API
> `/api/v1` (420 hàng endpoint/416 method+path duy nhất, 103 tính năng trên kế hoạch).
> **Trạng thái:** thiết kế đích — đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026);
> quy tắc áp dụng từ khi bắt đầu code, mức độ triển khai theo giai đoạn
> (MVP GĐ0–GĐ3 cộng thông báo tối thiểu). Cập nhật: 16/12/2026.
>
> Tài liệu liên quan: [README](../README.md) ·
> [ADR-0010](../adr/0010-pragmatic-clean-architecture.md) ·
> [quy tắc backend](../03-backend-data/backend-rules.md) · [kiến trúc](../03-backend-data/architecture.md) ·
> [đặc tả API](../03-backend-data/api-specification.md) · [quy ước mã nguồn](../05-quality-process/conventions.md) ·
> [đặc tả yêu cầu](../01-product/requirements.md) ·
> [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) ·
> [danh mục sự kiện đo lường](../06-operations-customers/analytics-events.md) ·
> [sổ rủi ro](../06-operations-customers/risk-register.md). Kế hoạch theo dõi ở GitHub Project #12 và
> các issue của repo.

## 1. Nguyên tắc chung

1. **PostgreSQL là nguồn chân lý.** Cache, chỉ mục tìm kiếm và hàng đợi là
   cơ chế phụ trợ; mất chúng không mất dữ liệu nghiệp vụ và luôn dựng lại
   được từ cơ sở dữ liệu.
2. **Phân quyền áp dụng ở mọi cơ chế dùng chung.** Tìm kiếm, cache và kết quả
   job đều phải tôn trọng phạm vi quyền của 8 vai trò RBAC; cơ chế dùng
   chung không được trở thành đường vòng qua kiểm tra phạm vi/IDOR.
3. **Đơn giản trước, đo rồi mới thêm hạ tầng.** Bắt đầu bằng PostgreSQL
   (tìm kiếm, job table, cache có giới hạn) trước khi thêm Redis/Elasticsearch/
   hàng đợi ngoài; chỉ thêm khi số đo cho thấy cần và ghi ADR.
4. **Mọi cơ chế đều quan trắc được:** metric, log có `request_id`, cảnh báo
   tồn đọng/lỗi theo [quy tắc backend](../03-backend-data/backend-rules.md) mục 11.
5. Định danh, khóa cache, tên job/cờ viết tiếng Anh; chuỗi hiển thị tiếng
   Việt. Bảng danh sách mặc định 20 dòng/trang (chọn 20/50/100) áp dụng cả
   cho kết quả tìm kiếm.

## 2. Tìm kiếm toàn cục (global search)

### 2.1. Phạm vi và hành vi

- Một ô tìm kiếm toàn cục trên web/desktop/mobile tìm theo các loại bản ghi
  người dùng được phép thấy: học viên, phụ huynh, giảng viên/nhân sự, lớp,
  khóa học, buổi học, bài tập, hóa đơn/công nợ (theo quyền tài chính). Loại
  bản ghi mới muốn vào tìm kiếm toàn cục phải đăng ký vào danh mục tìm kiếm
  dùng chung, không tự thêm ô tìm riêng lệch hành vi.
- Kết quả nhóm theo loại, mỗi nhóm giới hạn số mục hiển thị ban đầu, có
  "Xem tất cả" dẫn về danh sách đã lọc tương ứng (phân trang 20 dòng/trang).
  Điều hướng bàn phím đầy đủ trên web/desktop (mũi tên, Enter, Esc), vùng
  chạm đủ lớn trên mobile, trạng thái đang tải/rỗng/lỗi rõ ràng, không chỉ
  báo bằng màu.
- Tìm theo tên (có dấu và không dấu tiếng Việt), mã học viên/mã lớp/mã hóa
  đơn, email, số điện thoại (theo quyền xem thông tin liên hệ). Chuẩn hóa
  bỏ dấu phía máy chủ cho cả dữ liệu lập chỉ mục và truy vấn.
- Thứ hạng: khớp mã chính xác trước, khớp đầu tên trước khớp giữa, bản ghi
  đang hoạt động trước bản ghi đã lưu trữ/xóa mềm; không dùng thuật toán xếp
  hạng khó giải thích ở giai đoạn đầu.

### 2.2. Phân quyền và riêng tư

- Lọc theo phạm vi quyền **trong truy vấn**, không lọc sau khi lấy kết quả:
  giảng viên chỉ thấy lớp/học viên mình phụ trách, phụ huynh chỉ thấy con
  mình, học viên không thấy dữ liệu người khác. Bản ghi ngoài phạm vi không
  xuất hiện kể cả dưới dạng "có kết quả nhưng bị ẩn", và không lộ qua số
  lượng kết quả.
- Trường nhạy cảm (số điện thoại, email, học phí) chỉ tìm được và hiển thị
  khi vai trò có quyền xem trường đó; kết quả tìm kiếm che một phần thông
  tin liên hệ theo cùng quy tắc với màn hình chi tiết.
- Không ghi từ khóa tìm kiếm vào analytics/log dài hạn vì có thể chứa tên
  người; chỉ đo sự kiện `search_performed` theo
  [danh mục sự kiện](../06-operations-customers/analytics-events.md).

### 2.3. Triển khai

- Giai đoạn đầu dùng PostgreSQL: cột chuẩn hóa không dấu, chỉ mục trigram/
  full-text cho tên và mã, truy vấn có giới hạn và timeout. Chỉ cân nhắc
  công cụ tìm kiếm ngoài khi số đo (độ trễ, khối lượng) cho thấy PostgreSQL
  không đáp ứng, kèm ADR và kế hoạch đồng bộ + phân quyền tương đương.
- Truy vấn tìm kiếm có rate limit riêng (mục 6), độ dài từ khóa tối thiểu/
  tối đa, ký tự đặc biệt được xử lý an toàn (không chèn SQL/wildcard tự do).
- Kiểm thử bắt buộc: tìm không dấu ra kết quả có dấu, không lộ bản ghi ngoài
  phạm vi theo từng vai trò, hiệu năng trên dữ liệu mẫu khối lượng lớn.
- Đã triển khai lát cắt đầu (tính năng 61, migration `0072_global_search`,
  module `search`): `GET /api/v1/search` với 8 loại bản ghi đăng ký
  (học viên, phụ huynh, nhân sự, lớp, khoá học, môn học, bài tập, hoá đơn),
  gấp dấu hai phía + chỉ mục trigram, phạm vi vai trò trong truy vấn,
  palette Ctrl/Cmd+K trên web. Còn nợ: đăng ký buổi học, tìm theo số điện
  thoại (chưa có cột trên `users`), rate limit riêng theo người dùng và
  kiểm chứng hiệu năng trên dữ liệu khối lượng lớn/PostgreSQL thật.

## 3. Cache

### 3.1. Được cache và không được cache

| Được cache (có TTL và đường xóa) | Không cache hoặc chỉ cache kèm phạm vi người dùng |
| --- | --- |
| Cấu hình trung tâm/thương hiệu, danh mục môn học, mẫu thông báo | Dữ liệu phân quyền nhạy cảm dùng chung cho mọi người dùng (danh sách lớp/học viên theo phạm vi) |
| Nội dung công khai: danh mục khóa học, trang xác thực chứng chỉ theo thiết kế | Điểm số, học phí/công nợ, bảng lương, nhật ký chăm sóc |
| Kết quả tính toán đắt nhưng suy ra được (thống kê tổng hợp có mốc thời gian) | Token, OTP, dữ liệu phiên đăng nhập ngoài cơ chế phiên chính thức |

### 3.2. Quy tắc

- Cache chỉ tăng tốc đọc; ghi luôn vào PostgreSQL trước, xóa/làm mới cache
  sau khi ghi thành công. Không ghi nghiệp vụ chỉ vào cache.
- Khóa cache tiếng Anh có cấu trúc `<domain>:<resource>:<scope>:<id>` và
  phiên bản lược đồ khi cấu trúc dữ liệu đổi; khóa chứa phạm vi người dùng/
  cơ sở khi dữ liệu phụ thuộc phạm vi, để không trả nhầm dữ liệu giữa các
  vai trò/cơ sở.
- Mọi mục cache có TTL rõ ràng theo loại dữ liệu; không cache vô hạn. Dữ
  liệu cấu hình ít đổi TTL dài hơn nhưng vẫn có cơ chế xóa chủ động khi quản
  trị sửa.
- Chống dồn tải khi cache hết hạn (cache stampede) cho khóa nóng: khóa làm
  mới đơn lẻ hoặc trả bản cũ trong thời gian ngắn trong lúc làm mới, tùy
  mức nhạy cảm của dữ liệu; dữ liệu nhạy cảm không trả bản cũ.
- Giai đoạn đầu cache trong tiến trình cho cấu hình/danh mục và cache HTTP
  (ETag/Cache-Control) cho nội dung công khai; chỉ thêm Redis khi chạy nhiều
  bản sao máy chủ hoặc số đo cho thấy cần, ghi ADR. Cache trong tiến trình
  phải chấp nhận được việc các bản sao lệch nhau trong TTL.
- Client (web/desktop/mobile) cache dữ liệu đọc theo cùng nguyên tắc: dữ
  liệu nhạy cảm không lưu lâu trên thiết bị dùng chung, đăng xuất xóa cache
  cá nhân, trạng thái ngoại tuyến báo rõ dữ liệu có thể cũ.
- Metric: tỉ lệ trúng cache theo nhóm khóa, độ trễ đọc; cảnh báo khi tỉ lệ
  trúng sụt bất thường sau phát hành.

## 4. Hàng đợi job và outbox

### 4.1. Mô hình

- Việc nền (gửi thông báo Zalo/SMS/email/push, sinh PDF, nhắc lịch, đối soát
  thanh toán, đồng bộ chỉ mục tìm kiếm nếu có) chạy qua hàng đợi bền vững
  trong PostgreSQL: bảng job + outbox ghi cùng transaction với dữ liệu
  nghiệp vụ, worker lấy việc và xử lý sau. Không gửi thông báo/gọi dịch vụ
  ngoài ngay trong transaction của request người dùng.
- Worker dùng chung codebase với API (cùng binary khác chế độ chạy hoặc tiến
  trình riêng), theo [quy tắc backend](../03-backend-data/backend-rules.md) mục 8. Chỉ tách
  hàng đợi ngoài (ví dụ Redis/NATS) khi số đo tồn đọng/độ trễ cho thấy bảng
  PostgreSQL không đủ, kèm ADR.

### 4.2. Quy tắc job

- Mỗi loại job có tên tiếng Anh ổn định (`send_notification`,
  `generate_certificate_pdf`), payload có `schema_version`, khóa idempotency
  để chạy lại không nhân đôi tác dụng phụ (không gửi trùng tin nhắn, không
  ghi nhận thanh toán hai lần).
- Thử lại có giới hạn và backoff tăng dần kèm nhiễu (jitter); lỗi vĩnh viễn
  (dữ liệu sai, người nhận không tồn tại) không thử lại vô hạn mà vào hàng
  đợi chết (dead letter) kèm lý do, có giao diện/quy trình xem và chạy lại
  thủ công sau khi sửa nguyên nhân.
- Job có độ ưu tiên: thông báo điểm danh/cảnh báo giảng viên muộn cao hơn
  báo cáo/xuất file; job dài (sinh PDF hàng loạt, nhập Excel) không chặn job
  ngắn — tách hàng đợi hoặc giới hạn đồng thời theo loại.
- Job định kỳ (nhắc lịch 24h/2h, cảnh báo vắng sau N phút, đối soát đơn treo)
  đăng ký tập trung, chạy một bản duy nhất tại một thời điểm (khóa phân tán
  hoặc khóa hàng trong PostgreSQL), múi giờ nghiệp vụ Asia/Ho_Chi_Minh,
  lưu thời gian UTC.
- Gọi dịch vụ ngoài trong job có timeout, circuit breaker khi nhà cung cấp
  lỗi diện rộng, ghi nhật ký gửi và trạng thái giao cho từng kênh thông báo.
- Payload job không chứa secret; worker lấy bí mật từ biến môi trường/kho bí
  mật như API. Payload chứa dữ liệu cá nhân tối thiểu cần cho việc, hết hạn
  lưu theo chính sách dữ liệu.

### 4.3. Quan trắc và vận hành

- Metric: độ sâu hàng đợi theo loại, tuổi job cũ nhất, tỉ lệ thất bại, số
  job chết; cảnh báo khi tồn đọng vượt ngưỡng đội đã chốt hoặc job chết tăng.
- Trang/truy vấn vận hành nội bộ cho phép xem job theo trạng thái, `request_id`
  gốc và bản ghi liên quan, chạy lại job chết có kiểm soát và ghi nhật ký
  người thao tác.
- Kiểm thử: idempotency khi worker sập giữa chừng, thử lại/backoff, job định
  kỳ không chạy trùng khi nhiều worker, outbox không mất sự kiện khi giao
  dịch rollback.

## 5. Feature flag

- Cờ tính năng dùng để: mở tính năng theo giai đoạn/cơ sở/vai trò, thử nghiệm
  có kiểm soát, tắt nhanh tính năng lỗi mà không cần phát hành lại, và ẩn
  tính năng cần API mới khỏi app cũ (xem
  [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) mục 7).
- Tên cờ tiếng Anh dạng `<domain>_<feature>` (ví dụ `billing_vietqr_auto_confirm`);
  mỗi cờ có chủ sở hữu, mô tả, ngày tạo, điều kiện gỡ bỏ. Cờ không có chủ
  sở hữu hoặc quá hạn rà soát phải được gỡ hoặc gia hạn có lý do.
- Phạm vi áp dụng theo thứ tự ưu tiên rõ ràng: người dùng cụ thể (chỉ để thử
  nghiệm nội bộ) → vai trò → cơ sở/trung tâm → toàn hệ thống. Giá trị mặc
  định an toàn khi không đọc được cấu hình: tính năng mới tắt, tính năng đã
  vận hành giữ hành vi hiện tại.
- Cờ kiểm tra ở máy chủ cho hành vi nghiệp vụ/quyền; client chỉ dùng cờ để
  ẩn/hiện giao diện. Ẩn nút không thay thế kiểm tra quyền ở API.
- Thay đổi cờ ghi nhật ký kiểm toán (ai, lúc nào, phạm vi, giá trị cũ/mới);
  cờ ảnh hưởng thanh toán/phân quyền chỉ `SUPER_ADMIN` hoặc người được ủy
  quyền mới đổi được.
- Tắt cờ không mất dữ liệu: dữ liệu đã tạo khi cờ bật vẫn đọc được hoặc có
  đường xử lý rõ ràng khi tắt; kiểm thử cả hai trạng thái cờ cho luồng chính.
- Không dùng feature flag thay cho phân quyền RBAC, thay cho cấu hình nghiệp
  vụ của trung tâm (ngưỡng cảnh báo, mẫu tin nhắn thuộc cấu hình), hay để
  giấu tính năng chính khỏi đội duyệt store.

## 6. Rate limit dùng chung

### 6.1. Nguyên tắc

- Giới hạn tốc độ áp dụng theo lớp: địa chỉ IP, tài khoản/người dùng, và
  khóa nghiệp vụ khi cần (số điện thoại nhận OTP, mã mời, endpoint webhook
  theo nhà cung cấp). Giới hạn theo người dùng quan trọng hơn IP vì nhiều
  người dùng trung tâm có thể chung một IP mạng.
- Vượt giới hạn trả `429` kèm mã lỗi ổn định và thời gian chờ gợi ý
  (`Retry-After`); thông điệp hiển thị tiếng Việt giải thích chờ bao lâu,
  không lộ ngưỡng nội bộ chi tiết giúp kẻ tấn công dò.
- Rate limit là một lớp phòng thủ, không thay thế xác thực, phân quyền,
  khóa tài khoản sau nhiều lần sai hay kiểm tra nghiệp vụ.

### 6.2. Nhóm endpoint và mức áp dụng

Mức cụ thể do đội chốt theo số đo tải thật khi triển khai từng giai đoạn;
bảng dưới quy định **nhóm nào bắt buộc có giới hạn riêng** và tính chất của
giới hạn, không đặt con số bịa.

| Nhóm | Tính chất giới hạn |
| --- | --- |
| Đăng nhập, quên mật khẩu, OTP, kích hoạt mã mời | Chặt nhất; theo tài khoản + IP + số điện thoại/email đích; tăng dần thời gian chờ khi sai lặp lại; cảnh báo khi bị tấn công diện rộng |
| Tìm kiếm toàn cục, danh sách/xuất dữ liệu | Theo người dùng; chống quét dữ liệu hàng loạt; xuất file lớn đi qua job nền thay vì tải đồng bộ |
| Ghi nghiệp vụ (điểm danh, nộp bài, ghi danh) | Đủ rộng cho giờ cao điểm lớp học; chống gửi trùng bằng idempotency, rate limit chỉ chặn lạm dụng |
| Webhook thanh toán/thông báo | Theo nhà cung cấp + xác thực chữ ký; không chặn nhầm đợt giao dịch hợp lệ; hàng đợi xử lý hấp thụ đỉnh tải |
| API công khai (danh mục khóa học, xác thực chứng chỉ) | Theo IP; cache nội dung công khai giảm tải; chống dò mã chứng chỉ |
| Gọi AI/dịch vụ ngoài qua hệ thống | Theo người dùng/cơ sở và ngân sách chi phí; hết hạn mức báo rõ thay vì lỗi mơ hồ |

### 6.3. Triển khai và vận hành

- Middleware rate limit dùng chung một chỗ theo [quy tắc backend](../03-backend-data/backend-rules.md)
  mục 3, cấu hình theo nhóm endpoint trong mã/cấu hình tập trung, không rải
  hằng số trong từng handler.
- Bộ đếm lưu ở nơi nhất quán khi chạy nhiều bản sao máy chủ (PostgreSQL hoặc
  Redis khi đã có); giới hạn trong bộ nhớ từng tiến trình chỉ chấp nhận khi
  chạy một bản sao và phải ghi rõ giới hạn đó.
- Người dùng hợp lệ bị chặn nhầm phải có đường xử lý: log/metric theo nhóm
  giới hạn, cảnh báo khi tỉ lệ `429` tăng bất thường, điều chỉnh ngưỡng có
  ghi nhật ký thay đổi.
- Kiểm thử: vượt ngưỡng trả đúng `429`/`Retry-After`, người dùng khác không
  bị ảnh hưởng, giờ cao điểm điểm danh không chạm ngưỡng với tải mẫu.
- **Đã triển khai GĐ1 (nhóm auth nhạy cảm):** middleware dùng chung đếm theo
  IP peer thật của kết nối TCP + từng endpoint, cửa sổ cố định, cho
  `POST /api/v1/auth/login`, `/register`, `/verify-otp`,
  `/forgot-password`, `/reset-password`, `/activate`, `/refresh`. Mặc định 30 yêu cầu/60 giây, cấu hình qua
  `AUTH_RATE_LIMIT_MAX_REQUESTS`/`AUTH_RATE_LIMIT_WINDOW_SECONDS` (sai khoảng
  giá trị backend không khởi động); nhiều người dùng chung một IP NAT của
  trung tâm có thể chạm ngưỡng sớm hơn nên ngưỡng là cấu hình vận hành, chỉnh
  theo số đo thật. Vượt ngưỡng trả `429 RATE_LIMIT_EXCEEDED` kèm
  `Retry-After` và `error.details.retryAfterSeconds`, thông điệp không lộ
  ngưỡng nội bộ; preflight CORS không bị đếm và phản hồi `429` vẫn mang mã
  truy vết/header bảo mật. Không tin `X-Forwarded-For` khi chưa có cấu hình
  trusted proxy — header giả không đổi được bucket; hệ quả là sau reverse
  proxy mọi client tạm chung bucket của proxy cho tới khi thiết kế trusted
  proxy. Yêu cầu không có thông tin kết nối dùng chung một bucket `unknown`
  thay vì bỏ qua giới hạn. Bộ đếm hiện nằm trong bộ nhớ tiến trình (có dọn
  bucket hết hạn) nên **chỉ đúng khi chạy một bản sao backend**; chạy nhiều
  bản sao phải chuyển bộ đếm sang PostgreSQL/Redis dùng chung trước. Vì khóa
  đếm là IP + endpoint, không phải email đích, `429` ở `forgot-password`
  giống nhau cho mọi email từ IP đó và không lộ tài khoản tồn tại (handler
  vẫn trả `204` chung dưới ngưỡng); khóa tạm đăng nhập theo email +
  `centerSlug` giữ nguyên như lớp bổ sung theo tài khoản.

## 7. Checklist khi thêm cơ chế dùng chung mới

- [ ] Đã cân nhắc dùng PostgreSQL/cơ chế sẵn có trước khi thêm hạ tầng mới;
      hạ tầng mới có ADR và kế hoạch vận hành/sao lưu.
- [ ] Phân quyền phạm vi được kiểm thử cho cơ chế mới theo từng vai trò liên
      quan, gồm cả số lượng/metadata không lộ dữ liệu ngoài phạm vi.
- [ ] Idempotency, thử lại, timeout và hành vi khi cơ chế phụ trợ sập đã rõ:
      hệ thống suy giảm có kiểm soát, không mất dữ liệu nghiệp vụ.
- [ ] Metric, log `request_id`, cảnh báo tồn đọng/lỗi và trang vận hành tối
      thiểu đã có trước khi mở cho người dùng thật.
- [ ] Tên khóa/job/cờ tiếng Anh, tài liệu này hoặc tài liệu domain liên quan
      đã cập nhật cùng thay đổi.

## 8. Quản trị nền tảng và gói dịch vụ (đã triển khai GĐ1)

- Vai trò hệ thống `PLATFORM_ADMIN` (tài khoản không thuộc trung tâm) tách
  khỏi 8 vai trò trong trung tâm: chỉ giữ quyền gói dịch vụ/vòng đời trung
  tâm (`service-plans:*`, `centers:*`) và quyền hồ sơ của chính mình;
  không có quyền xem dữ liệu nghiệp vụ của tenant. Ngược lại, quản trị
  trung tâm không chạm được endpoint nền tảng và không gán được vai trò
  `PLATFORM_ADMIN` qua API admin. Truy cập hỗ trợ vào dữ liệu khách hàng
  phải là quyền tạm thời, có thời hạn và audit — chưa triển khai, không
  suy ra từ vai trò nền tảng.
- Gói dịch vụ là dữ liệu cấu hình (`service_plans`), không hard-code theo
  tên gói: giá, giới hạn học viên/cơ sở/dung lượng (trống = không giới
  hạn), cờ tính năng, ngày dùng thử. Giới hạn kiểm tra ở service khi ghi
  dữ liệu (hiện tại: số học viên hoạt động khi tạo học viên, trả
  `PLAN_LIMIT_EXCEEDED`); ẩn nút ở client không thay kiểm tra này.
- Vòng đời trung tâm `trial` → `active`, `locked` khi bị khóa: khóa thu
  hồi phiên và từ chối đăng nhập (`CENTER_LOCKED`) nhưng không xoá dữ
  liệu; mở khóa/gia hạn/đổi gói đều ghi audit `platform.center_*`. Chi
  tiết endpoint ở [đặc tả API](../03-backend-data/api-specification.md) mục 2.24.
- Bootstrap tài khoản `PLATFORM_ADMIN` đầu tiên qua biến môi trường
  `BOOTSTRAP_PLATFORM_ADMIN_EMAIL` + `BOOTSTRAP_PLATFORM_ADMIN_PASSWORD`
  (tuỳ chọn `_FULL_NAME`): chỉ tạo khi chưa có quản trị nền tảng nào,
  mật khẩu tạm tối thiểu 12 ký tự, buộc đổi ở lần đăng nhập đầu, ghi
  audit `platform_admin.bootstrapped`, mật khẩu không vào log/audit.
  Đã có quản trị nền tảng thì biến bị bỏ qua (nên xoá khỏi môi trường
  sau lần khởi động đầu); thiếu cả hai biến thì bỏ qua kèm cảnh báo
  khởi động, đặt thiếu một trong hai hoặc mật khẩu yếu thì backend
  không khởi động. Không có tài khoản mặc định/mật khẩu đoán được.
  Vai trò, quyền và 4 gói mẫu đã seed bằng migration, không seed lại.
- Seed demo hư cấu qua `SEED_DEMO_DATA=true` + `SEED_DEMO_PASSWORD`
  (tắt mặc định, không dùng ở production): trung tâm hư cấu "Trung tâm
  Ánh Dương" (`anh-duong`, gắn gói Tăng trưởng nếu còn) và một tài
  khoản mẫu cho mỗi vai trò trong trung tâm trên miền
  `anh-duong.example.com`, mật khẩu tạm buộc đổi lần đầu, chạy lại
  không trùng và không ghi đè sửa đổi của người vận hành, audit
  `demo_data.seeded`. Domain cơ sở chưa triển khai nên chưa seed 2 cơ
  sở của kịch bản demo; bổ sung khi domain cơ sở có mặt. Lệnh tiện ích:
  `just seed-demo`.
