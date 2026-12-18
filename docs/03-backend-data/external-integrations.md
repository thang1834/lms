# Tích hợp Bên ngoài (External Integrations)

Tài liệu này quy định cách LMS Center Platform kết nối các dịch vụ bên ngoài:
thanh toán VietQR/webhook, thông báo Zalo OA/SMS/email/push, họp trực tuyến
Zoom/Google Meet/Calendar, hóa đơn điện tử/kế toán và AI. Nguyên tắc chung:
**nghiệp vụ không phụ thuộc trực tiếp vào nhà cung cấp** — mỗi tích hợp đi qua
một adapter ở biên hệ thống (ports & adapters theo
[ADR-0010](../adr/0010-pragmatic-clean-architecture.md)), thay nhà cung cấp không
sửa logic nghiệp vụ, và mọi lời gọi ra ngoài đều có timeout, giới hạn thử lại
và cách tắt khẩn cấp.

**Phạm vi và trạng thái.** Repo hiện ở giai đoạn tài liệu (16/12/2026), chưa
có mã nguồn, chưa ký hợp đồng với nhà cung cấp nào. Các quyết định tích hợp
chính đã chốt 16/12/2026 theo
[ADR-0011](../adr/0011-product-and-integration-decisions.md): thông báo email +
Zalo OA trước, webhook thanh toán Casso, video YouTube unlisted trước rồi tự
host, AI đa nhà cung cấp Gemini/Muse/custom provider. Câu hỏi mở còn lại ở
mục 9 phải được chủ dự án chốt trước khi triển khai từng tích hợp tương ứng. MVP (GĐ0–GĐ3) chỉ cần thông báo tối thiểu; thanh toán, video, hóa đơn
điện tử và AI theo giai đoạn trong
[GitHub Project #12](https://github.com/users/thang1834/projects/12). Kế hoạch
gồm 103 tính năng và 410 hàng endpoint (406 method+path duy nhất) danh mục; endpoint liên quan trực tiếp gồm
`POST /api/v1/courses/{id}/checkout`, `POST /api/v1/webhooks/payment` và nhóm
thông báo trong [api-specification.md](../03-backend-data/api-specification.md).

**Tài liệu liên quan:** [kiến trúc](../03-backend-data/architecture.md),
[quy tắc backend](../03-backend-data/backend-rules.md) mục 3 và 8,
[đặc tả API](../03-backend-data/api-specification.md) mục 1.5,
[triển khai và vận hành](../06-operations-customers/deployment-and-operations.md),
[quan trắc và SLO](../06-operations-customers/observability-and-slo.md),
[di trú và nhập dữ liệu](../06-operations-customers/data-migration-and-import.md).

> Bí mật của nhà cung cấp (khóa API, bí mật webhook, token) chỉ nằm trong kho
> bí mật của môi trường theo tên biến ở
> [deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md) mục 2.3; tài
> liệu này không ghi giá trị thật. Định danh trong code viết tiếng Anh, nội
> dung hiển thị/gửi cho người dùng viết tiếng Việt.

## 1. Quy tắc chung cho mọi tích hợp

### 1.1. Adapter và cấu hình

- Mỗi nhà cung cấp một adapter triển khai giao diện nội bộ ổn định (ví dụ gửi
  thông báo, tạo mã thanh toán, tạo phòng họp, gọi AI). Service nghiệp vụ chỉ
  biết giao diện nội bộ và mã lỗi nội bộ, không biết định dạng payload của nhà
  cung cấp.
- Cấu hình theo môi trường: staging dùng sandbox/tài khoản kiểm thử; production
  dùng tài khoản thật. Cờ bật/tắt từng tích hợp để tắt khẩn cấp mà không cần
  phát hành lại code; tắt tích hợp không làm mất dữ liệu nghiệp vụ đã ghi.
- Mọi lời gọi ra ngoài ghi nhật ký tích hợp: thời điểm, nhà cung cấp, thao
  tác, mã tham chiếu nội bộ, kết quả/mã lỗi nhà cung cấp, thời lượng,
  `request_id`/`job_id`. Không log bí mật, OTP, nội dung nhạy cảm đầy đủ.

### 1.2. Timeout, thử lại, circuit breaker, suy giảm có kiểm soát

- **Timeout rõ ràng cho từng loại lời gọi** (kết nối và tổng thời gian), đặt
  theo đặc tính nhà cung cấp và đo lại bằng số thật; không để request người
  dùng treo chờ dịch vụ ngoài. Việc gửi thông báo/gọi AI chạy qua worker nền,
  không chặn request chính.
- **Thử lại có giới hạn và backoff** (tăng dần kèm nhiễu ngẫu nhiên) chỉ với
  lỗi tạm thời (mạng, 5xx của nhà cung cấp, quá giới hạn tần suất). Không thử
  lại lỗi vĩnh viễn (sai địa chỉ người nhận, sai chữ ký, dữ liệu không hợp lệ)
  vì chỉ tốn chi phí và làm bẩn nhật ký.
- **Idempotency phía gửi:** khi nhà cung cấp hỗ trợ khóa chống trùng, gửi kèm
  khóa ổn định theo thao tác nghiệp vụ để thử lại không tạo hai giao dịch/hai
  tin nhắn tính phí. Khi nhà cung cấp không hỗ trợ, ghi trạng thái "đã gửi,
  chưa rõ kết quả" và đối soát thay vì gửi lại mù quáng.
- **Circuit breaker:** nhà cung cấp lỗi liên tục thì tạm ngắt lời gọi trong
  khoảng thời gian cấu hình, xếp hàng đợi hoặc chuyển kênh dự phòng, tránh
  dồn ứ làm sập phần còn lại. Trạng thái breaker hiển thị ở trang trạng thái
  nội bộ.
- **Suy giảm có kiểm soát:** Zalo lỗi thì thông báo quan trọng chuyển SMS/email
  theo thứ tự ưu tiên đã chốt; AI lỗi thì tính năng AI báo không khả dụng,
  phần học tập còn lại chạy bình thường; thanh toán tự động lỗi thì vẫn ghi
  nhận chuyển khoản thủ công qua đối soát. Không để một nhà cung cấp kéo sập
  đăng nhập/điểm danh/lịch học.

### 1.3. Hàng đợi bền vững và outbox

Sự kiện cần gửi ra ngoài ghi vào outbox cùng transaction với dữ liệu nghiệp vụ
(ví dụ ghi danh thành công + sự kiện gửi thông báo), worker gửi sau. Job phải
idempotent, có giới hạn thử lại, hàng đợi chết (dead letter) và cảnh báo khi
tồn đọng (xem [observability-and-slo.md](../06-operations-customers/observability-and-slo.md) mục 7).
Không gọi dịch vụ ngoài trong lúc giữ transaction cơ sở dữ liệu.

### 1.4. Chi phí

Mỗi tích hợp có chủ sở hữu chi phí, hạn mức/cảnh báo ngân sách và metric số
lượt gọi/chi phí ước tính theo
[observability-and-slo.md](../06-operations-customers/observability-and-slo.md) mục 8. Tài liệu này không
ghi đơn giá vì chưa có báo giá/hợp đồng; khi chốt nhà cung cấp, bổ sung bảng
chi phí thật kèm ngày hiệu lực vào hồ sơ vận hành (không ghi thông tin thương
mại nhạy cảm vào repo nếu chủ dự án không đồng ý).

## 2. Thanh toán VietQR và webhook

### 2.1. Luồng dự kiến

1. Học viên/phụ huynh tạo đơn qua `POST /api/v1/courses/{id}/checkout` kèm
   `Idempotency-Key`; **máy chủ tự tính số tiền** từ giá khóa học, giảm giá/
   voucher hợp lệ và học phí còn nợ trong cơ sở dữ liệu. Client không được
   quyết định số tiền, đơn giá hay tỉ lệ giảm — mọi giá trị tiền client gửi
   lên (nếu có) chỉ để đối chiếu hiển thị, không dùng để ghi nhận.
2. Máy chủ sinh mã VietQR động (chuẩn Napas247) chứa số tài khoản nhận, số
   tiền nguyên VND và nội dung chuyển khoản chứa mã đơn duy nhất, khó đoán,
   không chứa dữ liệu cá nhân. Đơn ở trạng thái chờ thanh toán kèm thời hạn.
3. Casso (nhà cung cấp đã chốt theo ADR-0011) gửi webhook `POST /api/v1/webhooks/payment` khi có giao dịch vào.
4. Máy chủ xác thực webhook (mục 2.2), đối chiếu đơn (mục 2.3), chuyển đơn
   sang đã thanh toán và kích hoạt ghi danh đúng một lần, ghi sự kiện thông
   báo qua outbox.
5. Đơn quá hạn chưa thanh toán chuyển trạng thái hết hạn; giao dịch đến muộn
   hoặc sai nội dung đi vào hàng đợi đối soát thủ công (mục 2.4), không tự
   kích hoạt.

### 2.2. Xác thực webhook

- **Chữ ký:** xác thực chữ ký/bí mật webhook theo cơ chế nhà cung cấp đã chốt
  (HMAC trên nội dung thô hoặc cơ chế tương đương) bằng phép so sánh thời gian
  hằng định; sai/thiếu chữ ký thì từ chối và ghi nhật ký cảnh báo, không xử lý
  nghiệp vụ. Xác thực trên **body thô** trước khi phân tích JSON để tránh sai
  lệch do chuẩn hóa lại dữ liệu.
- **Chống phát lại (replay):** nếu nhà cung cấp có dấu thời gian/nonce trong
  chữ ký, kiểm tra cửa sổ thời gian hợp lệ; dù không có, idempotency theo mã
  giao dịch (mục 2.3) đảm bảo webhook gửi lại không nhân đôi tác dụng.
- **Không tin dữ liệu webhook một cách mù quáng:** số tiền, nội dung, tài
  khoản nhận trong webhook phải khớp đơn đang chờ; trạng thái "thành công"
  trong payload không tự nó kích hoạt ghi danh nếu số tiền/nội dung không khớp.
- Endpoint webhook không dùng phiên đăng nhập người dùng; bảo vệ bằng chữ ký,
  giới hạn tần suất và danh sách IP nguồn nếu nhà cung cấp công bố dải IP ổn
  định. Không dựa vào header tự khai như `X-Forwarded-For` để quyết định tin
  cậy.
- Lưu nhật ký webhook thô không sửa/xóa cứng (payload, thời điểm nhận, kết
  quả xác thực, kết quả xử lý) để đối soát và điều tra; che dữ liệu nhạy cảm
  không cần thiết khi hiển thị cho vận hành.

### 2.3. Idempotency và chống trùng khi đồng thời

Thanh toán là nơi lỗi logic gây thiệt hại tiền thật, nên các bất biến sau phải
được bảo vệ ở tầng cơ sở dữ liệu, không chỉ kiểm tra trong code:

- **Mã giao dịch duy nhất:** ràng buộc unique theo (nhà cung cấp, mã giao dịch
  nhà cung cấp). Webhook trùng — kể cả hai bản sao đến đồng thời — chỉ một
  bản được xử lý; bản còn lại nhận phản hồi thành công idempotent (để nhà
  cung cấp ngừng gửi lại) nhưng không tạo thêm ghi danh/thông báo.
- **Chuyển trạng thái nguyên tử:** đơn chỉ chuyển `pending → paid` bằng một
  câu lệnh cập nhật có điều kiện trạng thái hiện tại (hoặc khóa dòng
  `SELECT ... FOR UPDATE` trong transaction). Kiểm tra-rồi-ghi tách rời hai
  bước là cửa sổ đua (race) cho phép kích hoạt hai lần; cấm mẫu này ở thanh
  toán, dùng voucher và ghi danh.
- **Voucher/giảm giá:** lượt dùng voucher trừ nguyên tử cùng transaction với
  tạo đơn (cập nhật có điều kiện còn lượt, hoặc khóa dòng voucher), kèm ràng
  buộc unique theo phạm vi áp dụng (ví dụ một học viên một lần cho mã giới
  hạn). Hai yêu cầu đồng thời dùng cùng mã giới hạn một lượt thì chỉ một yêu
  cầu thành công.
- **Số tiền và tiền tệ:** số nguyên VND, không dùng float; từ chối số tiền âm,
  bằng không (trừ đơn miễn phí đi luồng riêng), sai tiền tệ, hoặc nhỏ hơn số
  phải trả. Thanh toán thừa/thiếu không tự ý làm tròn cho khớp; đưa vào đối
  soát theo quy tắc chủ dự án chốt.
- **Giá tại thời điểm tạo đơn:** đơn lưu ảnh chụp giá/giảm giá đã áp dụng;
  thay đổi giá khóa học sau đó không đổi số phải trả của đơn đang chờ, và
  không cho phép tráo mã giá cũ đã lưu trữ vào đơn mới.
- **Checkout idempotent:** cùng `Idempotency-Key` và cùng người dùng gửi lại
  trả về đơn cũ thay vì tạo đơn thứ hai; khóa có thời hạn và gắn với người
  dùng/phạm vi thao tác, không dùng chung toàn cục.

Kiểm thử bắt buộc cho mục này gồm: webhook sai chữ ký, webhook phát lại,
hai webhook giống hệt gửi đồng thời, hai checkout dùng cùng voucher giới hạn
đồng thời, sửa số tiền phía client, số tiền âm/không, đơn đã hết hạn nhận
webhook, nội dung chuyển khoản sai mã đơn. Xem [test-plan.md](../05-quality-process/test-plan.md).

### 2.4. Đối soát

- **Đối soát tự động định kỳ:** so khớp giao dịch nhà cung cấp/ngân hàng với
  đơn hàng theo mã giao dịch, mã đơn trong nội dung, số tiền, thời gian. Kết
  quả phân loại: khớp, đơn treo quá hạn, giao dịch không có đơn, sai số tiền,
  trùng giao dịch.
- **Hàng đợi xử lý thủ công:** giao dịch không khớp tự động vào danh sách cho
  vai trò tài chính/giáo vụ được phân quyền xử lý; mọi quyết định kích hoạt/
  hoàn tiền/ghi nhận thủ công ghi audit log kèm lý do, không sửa trực tiếp cơ
  sở dữ liệu.
- **Báo cáo đối soát** theo ngày/kỳ: tổng đơn, tổng tiền khớp, chênh lệch và
  trạng thái xử lý; số liệu lấy từ nhật ký giao dịch không sửa, đối chiếu được
  với sao kê ngân hàng/nhà cung cấp.
- Hoàn tiền (nếu nghiệp vụ cho phép) là luồng riêng có phê duyệt, không suy ra
  từ webhook âm; quy tắc hoàn tiền do chủ dự án chốt trước khi mở thanh toán
  thật.

### 2.5. Chi phí và vận hành thanh toán

Chi phí gồm phí nhà cung cấp trung gian (theo gói/giao dịch tùy hợp đồng),
phí ngân hàng nếu có, và công đối soát thủ công. Theo dõi metric đơn tạo/đã
thanh toán/treo, webhook lỗi chữ ký, thời gian kích hoạt sau webhook; cảnh
báo khi đơn treo hoặc lỗi chữ ký tăng bất thường.

## 3. Thông báo: Zalo OA, SMS, email, push

### 3.1. Kênh và thứ tự ưu tiên

Bốn kênh dự kiến: Zalo OA, SMS, email và push notification (FCM/APNs cho
mobile, thông báo hệ thống cho desktop). Kênh thật đầu tiên cho MVP thông
báo tối thiểu là **email và Zalo OA** (ADR-0011); SMS/push triển khai sau.
Kiến trúc adapter cho phép thêm kênh sau mà không đổi nghiệp vụ. Nguyên tắc chọn kênh theo loại tin:

| Loại tin | Ví dụ | Yêu cầu |
| --- | --- | --- |
| Khẩn/vận hành | Đổi lịch, hủy buổi, giáo viên vắng, cảnh báo vắng mặt | Gửi ngay, có kênh dự phòng nếu kênh chính lỗi |
| Giao dịch | Kích hoạt tài khoản, OTP, xác nhận thanh toán, nhắc học phí | Đúng người nhận, chống trùng, ghi nhật ký giao |
| Nhắc việc | Nhắc lịch học, hạn bài tập, lịch học bù | Gửi theo lịch, tôn trọng khung giờ yên tĩnh đã cấu hình |
| Chăm sóc/tuyển sinh | Khảo sát, ưu đãi, nhắc lead | Chỉ gửi khi có đồng ý nhận tin, có cách hủy đăng ký |

### 3.2. Mẫu tin, người nhận và chống gửi trùng

- Mẫu tin quản lý tập trung, có phiên bản; biến trong mẫu được kiểm tra trước
  khi gửi (thiếu tên học viên/giờ học thì không gửi tin lỗi). Nội dung tiếng
  Việt, không chứa mật khẩu; link kích hoạt/đặt lại mật khẩu có thời hạn và
  dùng một lần.
- Địa chỉ người nhận lấy từ hồ sơ đã xác thực (SĐT/email/Zalo đã liên kết/
  thiết bị đã đăng ký push). Không gửi OTP/mã kích hoạt tới địa chỉ chỉ mới
  được khai mà chưa xác thực quyền sở hữu, trừ chính luồng xác thực địa chỉ đó
  với giới hạn tần suất.
- Chống gửi trùng bằng khóa idempotency theo sự kiện nghiệp vụ + người nhận +
  kênh + mẫu tin; worker thử lại không gửi hai tin tính phí cho cùng một sự
  kiện. Riêng OTP: giới hạn số lần gửi theo tài khoản/địa chỉ/IP, mã hết hạn
  ngắn, số lần nhập sai bị khóa — và bộ đếm giới hạn phải cập nhật nguyên tử
  ở máy chủ để yêu cầu đồng thời không vượt hạn mức.
- Ghi nhật ký gửi từng tin: kênh, mẫu, người nhận (che một phần khi hiển thị),
  trạng thái nhà cung cấp chấp nhận/giao/thất bại, mã lỗi, chi phí ước tính.
  Trạng thái "đã gửi cho nhà cung cấp" không đồng nghĩa "người nhận đã đọc";
  giao diện vận hành phải phân biệt rõ.
- Tôn trọng hủy đăng ký/opt-out cho tin chăm sóc; tin giao dịch thiết yếu vẫn
  gửi theo quy định đã thông báo cho người dùng. Token push hết hạn/thiết bị
  gỡ ứng dụng phải được dọn khỏi danh sách gửi.

### 3.3. Đặc thù từng kênh

- **Zalo OA:** cần OA đã xác thực, mẫu tin ZNS/tin tư vấn theo quy định của
  Zalo tại thời điểm triển khai; token truy cập có thời hạn, cơ chế làm mới
  token phải chạy nền và cảnh báo trước khi hết hạn. Kiểm tra điều kiện gửi
  tin ngoài cửa sổ tương tác theo chính sách hiện hành của Zalo khi chốt triển
  khai, không giả định.
- **SMS:** cần thương hiệu gửi (brandname) và mẫu đã đăng ký với nhà cung cấp;
  chi phí theo tin/đoạn tin nên mẫu phải ngắn, tránh ký tự làm tăng số đoạn
  ngoài dự kiến. SMS là kênh dự phòng tốt cho OTP/khẩn nhưng đắt nhất, dùng có
  chọn lọc.
- **Email:** cấu hình SPF/DKIM/DMARC cho tên miền gửi, địa chỉ trả lời rõ
  ràng, xử lý email trả về (bounce) và khiếu nại spam để bảo vệ uy tín tên
  miền. Email phù hợp biên nhận, hợp đồng, báo cáo dài.
- **Push:** đăng ký thiết bị theo người dùng, thu hồi khi đăng xuất/đổi thiết
  bị; nội dung push không chứa dữ liệu nhạy cảm vì hiển thị trên màn hình khóa.

### 3.4. Chi phí thông báo

Chi phí tính theo tin/gói của từng nhà cung cấp; báo cáo tháng tách theo kênh
và loại tin để quyết định thứ tự ưu tiên kênh bằng số thật. Cảnh báo khi số
tin hoặc chi phí tăng bất thường (dấu hiệu vòng lặp gửi hoặc bị lạm dụng OTP).

## 4. Họp trực tuyến và lịch: Zoom, Google Meet, Google Calendar

- **Tạo phòng họp:** khi buổi học online/hybrid được xếp lịch, hệ thống tạo
  link họp qua adapter của nhà cung cấp đã chốt (Zoom hoặc Google Meet — câu
  hỏi mở mục 9) hoặc nhận link giáo viên dán thủ công nếu chưa tích hợp API.
  Link họp chỉ hiển thị cho người thuộc lớp/buổi học theo phạm vi RBAC; không
  công khai link trong trang không cần đăng nhập.
- **Đổi lịch/hủy buổi:** cập nhật hoặc hủy sự kiện họp tương ứng, thông báo cho
  học viên/giáo viên qua kênh mục 3; link cũ phải hết hiệu lực hoặc được thay
  thế rõ ràng để tránh học viên vào nhầm phòng.
- **Đồng bộ lịch:** xuất lịch cho giáo viên/học viên qua Google Calendar hoặc
  file ICS; đồng bộ hai chiều (nếu làm) phải xử lý xung đột và chống vòng lặp
  cập nhật, ghi rõ nguồn sự thật là lịch trong LMS.
- **Điểm danh online:** tham dự phòng họp chỉ là tín hiệu hỗ trợ; trạng thái
  điểm danh chính thức do quy tắc nghiệp vụ LMS quyết định (giáo viên xác
  nhận/QR/heartbeat), không tự suy ra từ việc vào phòng họp khi chưa có quy
  tắc được chốt.
- **Bản ghi buổi học:** nếu ghi hình, cần quy định đồng ý ghi hình, nơi lưu,
  thời gian giữ và quyền xem lại; video học liệu qua nhà cung cấp streaming
  chuyên dụng, không phục vụ file video lớn từ API chính (xem
  [backend-rules.md](../03-backend-data/backend-rules.md) mục 9). Video bài học dùng YouTube
  unlisted trước, tự host sau qua adapter nguồn video (ADR-0011).
- Chi phí: gói thuê bao theo tài khoản host/phút họp/dung lượng lưu trữ tùy
  nhà cung cấp; theo dõi số buổi online và dung lượng bản ghi để chọn gói bằng
  số thật.

## 5. Hóa đơn điện tử và kế toán

- Chỉ phát hành hóa đơn điện tử khi nghiệp vụ/pháp lý yêu cầu và chủ dự án đã
  chốt nhà cung cấp hóa đơn điện tử cùng quy trình kế toán; tài liệu này không
  tự khẳng định nghĩa vụ pháp lý cụ thể.
- Luồng dự kiến: thanh toán được đối soát → tạo yêu cầu phát hành hóa đơn qua
  adapter (thông tin người mua, khóa học, số tiền nguyên VND, thuế suất theo
  cấu hình kế toán) → lưu mã hóa đơn, link/PDF, trạng thái phát hành/hủy/điều
  chỉnh. Yêu cầu phát hành idempotent theo đơn hàng để thử lại không tạo hai
  hóa đơn cho một khoản thu.
- Hủy/điều chỉnh hóa đơn đi qua quy trình phê duyệt của kế toán, ghi audit log;
  không sửa trực tiếp dữ liệu hóa đơn đã phát hành trong LMS.
- Đối soát ba chiều theo kỳ: đơn hàng LMS ↔ giao dịch ngân hàng/nhà cung cấp
  thanh toán ↔ hóa đơn đã phát hành; chênh lệch vào hàng đợi xử lý thủ công.
- Xuất dữ liệu cho kế toán (file/CSV/API tùy phần mềm kế toán đã chốt) theo
  kỳ, có kiểm soát quyền truy cập vì chứa dữ liệu tài chính và cá nhân.
- Chi phí: phí theo hóa đơn/gói thuê bao của nhà cung cấp; theo dõi số hóa
  đơn phát hành/hủy theo kỳ.

## 6. AI

Các tính năng AI dự kiến: hỗ trợ chấm code/nhận xét bài nộp, chatbot tư vấn
tuyển sinh, tóm tắt/gợi ý chăm sóc học viên. AI đi qua adapter đa nhà cung
cấp, cấu hình chọn **Gemini, Muse hoặc custom provider** (ADR-0011);
adapter AI tách khỏi nghiệp vụ để đổi nhà cung cấp/mô hình bằng cấu hình.
Trợ lý chấm bài (FR-AI-GRD-01, GĐ6) đã triển khai pipeline gợi ý nháp chờ
duyệt qua adapter `backend/src/grading_assistant`, nhưng nhà cung cấp,
trần chi phí và dữ liệu học viên được gửi ra ngoài chưa được chủ dự án
chốt nên provider duy nhất hiện tại là bộ phân tích cục bộ xác định
`local-heuristic`: không gọi API bên ngoài, không gửi dữ liệu học viên ra
ngoài, đầu vào adapter không chứa danh tính học viên. Nối nhà cung cấp
thật phải kèm các kiểm soát chi phí/nhật ký/tối thiểu hoá dữ liệu dưới đây.

- **Con người duyệt kết quả:** kết quả AI là gợi ý; điểm số, nhận xét chính
  thức, quyết định tuyển sinh/chăm sóc chỉ áp dụng sau khi giáo viên/nhân viên
  duyệt. Giao diện phân biệt rõ nội dung AI sinh và nội dung người đã duyệt.
- **Dữ liệu gửi đi tối thiểu:** chỉ gửi nội dung cần cho tác vụ (đoạn code, câu
  hỏi), loại bỏ dữ liệu cá nhân thừa (SĐT, email, địa chỉ) trước khi gửi; không
  gửi toàn bộ hồ sơ học viên khi tác vụ không cần. Ghi nhật ký tác vụ AI gồm
  tính năng, mô hình, số token/chi phí, kết quả thành công/lỗi — không lưu nội
  dung nhạy cảm đầy đủ nếu không cần cho kiểm toán.
- **Giới hạn chi phí và lạm dụng:** ngân sách tháng theo tính năng, giới hạn
  lượt gọi theo người dùng/vai trò, timeout và circuit breaker như mục 1.2;
  vượt ngân sách thì tắt tính năng AI có thông báo rõ ràng, không âm thầm tính
  phí tiếp. Bộ đếm hạn mức cập nhật nguyên tử để yêu cầu đồng thời không vượt
  trần.
- **Chất lượng và an toàn nội dung:** kiểm thử bộ câu hỏi/bài nộp mẫu trước khi
  mở tính năng; lọc đầu ra không phù hợp; chatbot tư vấn chỉ trả lời trong
  phạm vi thông tin trung tâm đã duyệt, chuyển cho nhân viên khi không chắc
  chắn, không tự hứa học phí/lịch khai giảng ngoài dữ liệu hệ thống.
- **Chi phí:** theo token/lượt gọi của nhà cung cấp; báo cáo theo tính năng để
  quyết định giữ/mở rộng/tắt bằng số thật.

## 7. Bảo mật tích hợp

- Khóa API/token theo nguyên tắc quyền tối thiểu, tách theo môi trường, xoay
  vòng khi nhân sự thay đổi hoặc nghi ngờ lộ; xem
  [deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md) mục 2.4.
- Webhook đến: xác thực chữ ký, giới hạn tần suất, giới hạn kích thước payload,
  từ chối payload không đúng lược đồ. Webhook đi (nếu có): ký payload, thử lại
  có giới hạn, ghi nhật ký giao.
- Không tin dữ liệu từ nhà cung cấp để quyết định phân quyền; ánh xạ tài khoản
  ngoài (Zalo/Google) với người dùng LMS qua luồng liên kết có xác thực, chống
  liên kết tài khoản của người khác.
- Lỗi nhà cung cấp hiển thị cho người dùng bằng thông điệp tiếng Việt thân
  thiện kèm mã lỗi nội bộ; không lộ payload lỗi thô của nhà cung cấp.

## 8. Checklist đưa một tích hợp vào vận hành

- [ ] Nhà cung cấp và gói dịch vụ đã được chủ dự án chốt; điều khoản, chi phí,
      giới hạn tần suất đã đọc và ghi lại.
- [ ] Adapter + mã lỗi nội bộ + cờ tắt khẩn cấp; staging dùng sandbox.
- [ ] Timeout, thử lại có giới hạn/backoff, circuit breaker, idempotency phía
      gửi và phía nhận (nếu có webhook) đã kiểm thử, gồm gửi đồng thời trùng.
- [ ] Nhật ký tích hợp, metric thành công/lỗi/chi phí, cảnh báo tồn đọng/lỗi
      tăng bất thường.
- [ ] Đối soát (thanh toán/hóa đơn) hoặc báo cáo sử dụng (thông báo/AI/video)
      chạy được và có người chịu trách nhiệm xử lý chênh lệch.
- [ ] Bí mật nằm trong kho bí mật từng môi trường; quy trình xoay vòng đã rõ.
- [ ] Runbook sự cố nhà cung cấp đã bổ sung vào
      [deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md) mục 7.

## 9. Quyết định đã chốt và câu hỏi mở còn lại

Đã chốt 16/12/2026 theo [ADR-0011](../adr/0011-product-and-integration-decisions.md):
webhook thanh toán **Casso**; kênh thông báo đầu tiên **email + Zalo OA**
(SMS/push sau); video **YouTube unlisted trước, tự host sau**; AI qua adapter
đa nhà cung cấp **Gemini/Muse/custom provider**.

Câu hỏi mở còn lại:

1. Tài khoản ngân hàng nhận VietQR, quy tắc xử lý thanh toán thừa/thiếu/muộn
   và hoàn tiền qua Casso.
2. OA/brandname/tên miền gửi email đã có chưa; thứ tự kênh dự phòng email/Zalo
   cho từng loại tin khẩn.
3. Zoom hay Google Meet cho buổi học trực tuyến; có ghi hình buổi học không;
   thời điểm và điều kiện chuyển video sang tự host.
4. Ngân sách AI tháng, mô hình mặc định cho từng tính năng AI, dữ liệu cụ thể
   được phép gửi cho từng provider.
5. Hóa đơn điện tử: nhà cung cấp nào, phần mềm kế toán nào, ai phê duyệt hủy/
   điều chỉnh hóa đơn?
6. Lịch: đồng bộ Google Calendar một chiều (xuất lịch) hay hai chiều; nguồn sự
   thật khi xung đột?
