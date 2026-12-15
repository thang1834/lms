# ADR-0011: Quyết định sản phẩm và tích hợp (đa trung tâm, thông báo, thanh toán, video, AI, quyền TA)

- **Trạng thái:** Accepted
- **Ngày quyết định:** 2026-12-16
- **Liên quan:** ADR-0002 (Dynamic RBAC), ADR-0008 (Backend Rust),
  ADR-0010 (Clean Architecture thực dụng),
  [`../external-integrations.md`](../03-backend-data/external-integrations.md),
  [`../rbac-permission-matrix.md`](../04-security-privacy/rbac-permission-matrix.md),
  [`../architecture.md`](../03-backend-data/architecture.md)

## Bối cảnh

Trước khi bắt đầu code, sáu câu hỏi sản phẩm/tích hợp còn mở trong
[`../coding-readiness-checklist.md`](../05-quality-process/coding-readiness-checklist.md) mục 2
và [`../risk-register.md`](../06-operations-customers/risk-register.md) mục 4: mô hình đa trung tâm,
kênh thông báo đầu tiên, nhà cung cấp webhook thanh toán, nơi lưu video bài
học, nhà cung cấp AI chấm code và quyền chi tiết của trợ giảng (TA). Các
quyết định này ảnh hưởng schema dữ liệu, phân quyền và hợp đồng tích hợp ngay
từ GĐ1, nên chủ dự án chốt ngày 16/12/2026 như dưới đây.

## Quyết định

### 1. Đa trung tâm (multi-tenant), MVP vận hành một trung tâm

Hệ thống được thiết kế để sau này bán/mở cho nhiều trung tâm độc lập dùng
chung một hệ thống; giai đoạn đầu chỉ vận hành một trung tâm.

Hệ quả:

- Dữ liệu nghiệp vụ mang phạm vi trung tâm (`center_id`/tenant scope) ngay
  từ schema đầu tiên; mọi truy vấn, phân quyền, xuất dữ liệu và kiểm toán
  đều kiểm tra phạm vi trung tâm trước phạm vi cơ sở/lớp.
- Cách ly dữ liệu giữa các trung tâm là yêu cầu bảo mật bắt buộc (chống truy
  cập chéo tenant tương tự chống IDOR), kể cả khi MVP chỉ có một trung tâm;
  kiểm thử phải có dữ liệu hai trung tâm để chứng minh cách ly.
- Cấu hình, thương hiệu, tài chính và người dùng thuộc về từng trung tâm;
  vai trò quản trị toàn hệ thống (nếu có) tách khỏi `SUPER_ADMIN` của một
  trung tâm và chỉ mở khi thương mại hoá.
- MVP không xây giao diện đăng ký/bán cho trung tâm mới; chỉ giữ kiến trúc
  và dữ liệu sẵn sàng mở rộng.

### 2. Kênh thông báo thật đầu tiên: email và Zalo OA

Thông báo tối thiểu của MVP gửi qua **email và Zalo OA**; SMS và push
notification triển khai sau.

Hệ quả:

- Lớp adapter theo kênh giữ nguyên; thứ tự ưu tiên/dự phòng giữa email và
  Zalo cấu hình theo loại tin (khẩn, giao dịch, nhắc việc) trong
  [`../external-integrations.md`](../03-backend-data/external-integrations.md) mục 3.
- OTP/kích hoạt/đặt lại mật khẩu phải dùng được qua email; tin vận hành
  (đổi lịch, báo vắng) ưu tiên Zalo OA khi người nhận đã liên kết, email là
  dự phòng.
- Chi phí, mẫu tin Zalo và tên miền gửi email được theo dõi trong
  [`../observability-and-slo.md`](../06-operations-customers/observability-and-slo.md).

### 3. Webhook thanh toán: Casso

Webhook biến động số dư cho thanh toán VietQR dùng **Casso**; không dùng
SePay trong thiết kế hiện tại.

Hệ quả:

- Adapter thanh toán triển khai hợp đồng webhook của Casso (xác thực chữ
  ký/bí mật, chống phát lại, idempotent theo mã giao dịch, đối soát đơn
  treo) theo [`../external-integrations.md`](../03-backend-data/external-integrations.md)
  mục 2; nghiệp vụ ghi nhận học phí không phụ thuộc trực tiếp định dạng
  payload của Casso để còn đổi nhà cung cấp sau này bằng ADR mới.
- Bí mật webhook và khóa API Casso nằm trong kho bí mật từng môi trường,
  không commit vào repo.

### 4. Video bài học: YouTube unlisted trước, tự host sau

Video bài học giai đoạn đầu dùng **YouTube unlisted**; sau này chuyển sang
tự host/streaming riêng khi nhu cầu bảo vệ nội dung và chi phí cho phép.

Hệ quả:

- Nguồn video trừu tượng qua adapter/trường nguồn video có loại nguồn
  (`youtube`/`self_hosted`) thay vì khóa cứng một cột URL YouTube trong
  nghiệp vụ; tiến độ xem, heartbeat chống tua và hỏi đáp theo mốc thời gian
  hoạt động độc lập với nguồn phát.
- Không coi YouTube unlisted là bảo vệ nội dung tuyệt đối: link có thể bị
  chia sẻ; tài liệu và giao diện không hứa chống tải/chia sẻ tuyệt đối ở
  giai đoạn này.
- Khi tự host, chuyển đổi bằng cách đổi nguồn phát theo bài học, không đổi
  dữ liệu tiến độ/điểm danh đã ghi.

### 5. AI chấm code: đa nhà cung cấp Gemini / Muse / custom provider

Tính năng AI chấm code (và AI hỗ trợ liên quan) đi qua **lớp adapter đa nhà
cung cấp**, cấu hình chọn provider trong **Gemini, Muse hoặc custom
provider** (endpoint tương thích do chủ dự án cấu hình).

Hệ quả:

- Nghiệp vụ chấm bài không phụ thuộc SDK/định dạng của một nhà cung cấp;
  cấu hình provider, mô hình, khóa API và hạn mức nằm trong cấu hình hệ
  thống/kho bí mật, đổi provider không sửa logic nghiệp vụ.
- Giới hạn chi phí theo tháng/tính năng, timeout, tối thiểu hoá dữ liệu gửi
  ra ngoài (không gửi dữ liệu cá nhân thừa), ghi nhật ký sử dụng và chi phí
  theo [`../external-integrations.md`](../03-backend-data/external-integrations.md) mục 6.
- Kết quả AI là gợi ý; giảng viên/TA duyệt trước khi điểm chính thức được
  công bố. Custom provider phải qua cùng kiểm tra bảo mật, giới hạn tần
  suất và nhật ký như nhà cung cấp thương mại.

### 6. Quyền trợ giảng (TA): điểm danh thay, chấm bài, xem điểm

TA được phép, **trong phạm vi lớp được phân công phụ trách**:

- điểm danh học viên thay giảng viên;
- chấm bài;
- xem điểm của lớp phụ trách.

Hệ quả:

- Ba quyền trên chuyển từ đề xuất thành **đã chốt** trong
  [`../rbac-permission-matrix.md`](../04-security-privacy/rbac-permission-matrix.md) và được
  seed khi triển khai RBAC; mọi thao tác ghi nhật ký kiểm toán, sửa điểm
  danh/điểm sau khóa sổ vẫn theo quy tắc khóa sổ chung.
- Các quyền TA khác chưa nêu trong quyết định này (soạn bài tập, ghi chú sư
  phạm, xác thực hỏi đáp, xem lương của mình, thông tin liên hệ học
  viên/phụ huynh, gửi thông báo...) **giữ nguyên trạng thái đề xuất chờ chủ
  dự án duyệt**, không tự mở rộng từ quyết định này.

## Hệ quả chung

- Sáu câu hỏi mở tương ứng trong checklist sẵn sàng code, sổ rủi ro và các
  tài liệu liên quan được đóng; câu hỏi mở còn lại (đối tượng học viên
  chính, lịch trình/nhân sự, hóa đơn điện tử, đồng bộ lịch, chính sách hoàn
  tiền/bảo lưu...) vẫn theo dõi riêng.
- Thay đổi bất kỳ quyết định nào ở trên phải ghi ADR mới thay thế phần
  tương ứng của ADR này, không sửa ngược lịch sử quyết định.
