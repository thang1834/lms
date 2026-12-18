# Sổ Rủi Ro Và Quyết Định Phạm Vi — LMS Center Platform

> **Mục đích:** ghi tập trung rủi ro kỹ thuật/nghiệp vụ, quyết định phạm vi
> MVP (giữ/cắt tính năng và lý do), quyết định đã chốt (ADR-0011) và câu hỏi
> mở còn lại, để quyết định
> không nằm rải rác trong chat và để rà soát lại khi bối cảnh thay đổi.
> **Phạm vi:** toàn bộ kế hoạch 103 tính năng, 410 hàng endpoint (406 method+path duy nhất), 8 vai trò RBAC,
> ba bề mặt web/desktop/mobile. **Trạng thái:** đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); mức độ rủi ro là đánh giá định tính tại thời điểm lập sổ
> (16/12/2026), không phải số liệu đo. Chủ sở hữu ghi theo vai trò trách
> nhiệm; chủ dự án chỉ định người cụ thể khi bắt đầu từng giai đoạn.
>
> Tài liệu liên quan: [README](../README.md) ·
> [đặc tả yêu cầu](../01-product/requirements.md) · [kiến trúc](../03-backend-data/architecture.md) ·
> [ADR-0008 backend Rust](../adr/0008-rust-backend-axum-sqlx.md) ·
> [ADR-0009 đa nền tảng](../adr/0009-multi-platform-web-desktop-mobile.md) ·
> [ADR-0010 Clean Architecture thực dụng](../adr/0010-pragmatic-clean-architecture.md) ·
> [quy tắc backend](../03-backend-data/backend-rules.md) ·
> [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) ·
> [hỗ trợ và đào tạo](../06-operations-customers/support-and-training.md) ·
> [danh mục sự kiện đo lường](../06-operations-customers/analytics-events.md) ·
> [quy tắc nền tảng](../03-backend-data/platform-rules.md). Kế hoạch theo dõi ở GitHub
> Project #12 và các issue của repo.

## 1. Cách dùng sổ này

- Mỗi rủi ro có mã `R-xx`, mức độ (Cao/Trung bình/Thấp theo tác động × khả
  năng xảy ra tại thời điểm đánh giá), giảm thiểu và chủ sở hữu. Rủi ro mới
  phát hiện khi triển khai được thêm vào sổ cùng issue theo dõi; rủi ro hết
  hiệu lực ghi trạng thái đóng và lý do, không xóa dòng.
- Quyết định phạm vi ở mục 3 là chốt hiện tại; thay đổi phải cập nhật sổ và
  Project #12/issue tương ứng, nêu lý do thay đổi.
- Câu hỏi mở còn lại ở mục 4.7 chưa có đáp án thì không tự ý giả định trong
  code; tính năng phụ thuộc câu hỏi mở phải thiết kế qua lớp trừu tượng/cấu hình hoặc
  chờ chốt.
- Rà soát sổ ở mỗi mốc giai đoạn (kết thúc GĐ0–GĐ3, trước khi mở desktop/
  mobile, trước khi mở cho trung tâm thật đầu tiên).

## 2. Sổ rủi ro

### 2.1. Rủi ro kỹ thuật

| Mã | Rủi ro | Mức | Giảm thiểu | Chủ sở hữu |
| --- | --- | --- | --- | --- |
| R-01 | Phạm vi 103 tính năng quá rộng, đội nhỏ làm dàn trải, MVP chậm hoặc chất lượng thấp | Cao | MVP khóa ở GĐ0–GĐ3 + thông báo tối thiểu (mục 3); tính năng ngoài MVP chỉ vào khi MVP vận hành được; mỗi giai đoạn có tiêu chí xong rõ trong issue | Chủ dự án |
| R-02 | Tauri 2 mobile (iOS/Android) không đạt yêu cầu push/QR/ghi âm/ổn định, phải chuyển Capacitor | Trung bình | Spike kỹ thuật sớm trước khi cam kết mobile; giao diện Vue và API dùng chung nên đổi vỏ không viết lại nghiệp vụ; dự phòng Capacitor đã ghi ở ADR-0009 | Trưởng kỹ thuật |
| R-03 | Mất khóa ký ứng dụng (upload key Android, khóa updater, chứng chỉ) khiến không cập nhật được app đã phát hành | Cao | Khóa trong kho bí mật CI + sao lưu ngoại tuyến, diễn tập khôi phục trước bản stable đầu tiên, quy trình thu hồi/thay khóa theo [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) mục 3 | Chủ dự án |
| R-04 | App cũ không tương thích API mới, người dùng bị khóa khỏi hệ thống khi ép nâng cấp | Trung bình | API tương thích ngược trong `/api/v1`, hỗ trợ hai phiên bản app gần nhất, feature flag, quy trình ép nâng cấp có thông báo trước (app-release mục 6–7) | Trưởng kỹ thuật |
| R-05 | Rust/Axum/sqlx ít nhân sự quen thuộc hơn stack phổ thông, tuyển/ bàn giao khó, tốc độ phát triển đầu chậm | Trung bình | Modular monolith + vertical slice mẫu, quy tắc backend rõ, kiểm thử tích hợp; tránh pattern phức tạp không cần thiết (ADR-0010); tài liệu hóa quyết định bằng ADR | Trưởng kỹ thuật |
| R-06 | Phân quyền RBAC theo phạm vi sai sót gây lộ dữ liệu học viên/phụ huynh (IDOR, tìm kiếm/cache lộ phạm vi) | Cao | Kiểm quyền ở service theo resource + action + phạm vi, bản ghi ngoài phạm vi trả 404, kiểm thử phân quyền bắt buộc, quy tắc tìm kiếm/cache ở [platform-rules](../03-backend-data/platform-rules.md) | Trưởng kỹ thuật |
| R-07 | Webhook thanh toán VietQR qua Casso (ADR-0011) mất/trùng/sai nội dung chuyển khoản, ghi nhận học phí sai | Cao | Xác thực chữ ký, idempotent theo mã giao dịch, nhật ký thô, đối soát đơn treo định kỳ, quy trình sửa thủ công có kiểm toán | Trưởng kỹ thuật + kế toán trung tâm |
| R-08 | Kênh thông báo (Zalo OA/ZNS, SMS, email, push) bị giới hạn, tăng giá hoặc thay đổi chính sách | Trung bình | Lớp adapter theo kênh, mẫu tin tập trung, thông báo trong app là kênh gốc; kênh đầu tiên email + Zalo OA đã chốt (ADR-0011), theo dõi chi phí thật để chỉnh thứ tự dự phòng | Chủ dự án |
| R-09 | Video bài giảng phụ thuộc nhà cung cấp ngoài (nhúng YouTube hiện tại), chống tua bị vòng qua hoặc nội dung bị gỡ | Trung bình | Heartbeat kiểm tra tiến độ phía máy chủ, không coi chống tua là bảo mật tuyệt đối; YouTube unlisted trước, tự host sau qua adapter nguồn video (ADR-0011) khi cần bảo vệ nội dung | Trưởng kỹ thuật |
| R-10 | Chi phí và chất lượng AI (chấm code, chatbot) không kiểm soát, gửi dữ liệu cá nhân thừa cho nhà cung cấp | Trung bình | Timeout/giới hạn chi phí, tối thiểu hóa dữ liệu gửi đi, AI chỉ gợi ý và người duyệt; adapter đa nhà cung cấp Gemini/Muse/custom provider đã chốt (ADR-0011), ngân sách chốt trước khi mở tính năng AI | Chủ dự án |
| R-11 | Hiệu năng suy giảm giờ cao điểm (điểm danh, ghi danh, nộp bài) khi nhiều lớp cùng lúc | Trung bình | Mục tiêu p95 và kiểm thử tải luồng chính theo backend-rules, phân trang 20 dòng/trang, job nền cho việc nặng, rate limit theo nhóm | Trưởng kỹ thuật |
| R-12 | Mất dữ liệu do sao lưu không khôi phục được hoặc migration lỗi trên dữ liệu thật | Cao | Sao lưu tự động, diễn tập khôi phục định kỳ, migration không sửa bản đã phát hành, chạy thử trên bản sao dữ liệu trước phát hành | Trưởng kỹ thuật |
| R-13 | Store từ chối duyệt hoặc thay đổi quy định thanh toán/quyền riêng tư làm chậm ra mắt mobile | Trung bình | Chuẩn bị metadata/khai báo quyền riêng tư/tài khoản demo sớm, lịch phát hành chừa thời gian duyệt, đánh giá lại in-app purchase nếu bán nội dung số | Chủ dự án |
| R-14 | Đo lường sản phẩm thu thập thừa dữ liệu nhạy cảm, đặc biệt của học viên chưa thành niên | Cao | Danh mục sự kiện đóng, cấm thuộc tính nhạy cảm, mã giả danh, rà soát định kỳ theo [analytics-events](../06-operations-customers/analytics-events.md) | Chủ dự án |

### 2.2. Rủi ro nghiệp vụ và vận hành

| Mã | Rủi ro | Mức | Giảm thiểu | Chủ sở hữu |
| --- | --- | --- | --- | --- |
| R-15 | Trung tâm không đổi quy trình (vẫn dùng bảng tính/chat), dữ liệu hệ thống không đầy đủ, báo cáo sai | Cao | Đào tạo theo vai trò + key user từng cơ sở, nhập liệu hàng loạt từ Excel, quy trình vận hành lớp bám việc thật; xem [support-and-training](../06-operations-customers/support-and-training.md) | Chủ dự án + quản lý đào tạo |
| R-16 | Phụ huynh/học viên không kích hoạt tài khoản, thông báo không tới nơi, mất niềm tin vào hệ thống | Trung bình | Mã mời/OTP đơn giản, hướng dẫn buổi đầu, nhiều kênh thông báo, phễu kích hoạt được đo để sửa điểm rơi | Điều phối viên trưởng |
| R-17 | Quy định học phí/hoàn phí/bảo lưu/chuyển lớp khác nhau theo trung tâm, hệ thống cứng nhắc không theo kịp | Trung bình | Cấu hình theo trung tâm cho ngưỡng/mẫu/quy tắc chính; trường hợp ngoại lệ xử lý có kiểm toán thay vì sửa code gấp | Quản lý đào tạo |
| R-18 | Bảng lương giảng viên tính sai do dữ liệu check-in/KPI thiếu chính xác, tranh chấp thù lao | Cao | Công thức minh bạch, trạng thái duyệt nháp → duyệt → đã trả, phiếu lương chi tiết để đối chiếu, sửa sai có nhật ký | Kế toán trung tâm + chủ dự án |
| R-19 | Hỗ trợ quá tải khi mở nhiều cơ sở cùng lúc, SLA không đạt, lỗi lặp lại không được sửa gốc | Trung bình | Hàng đợi phiếu duy nhất, phân loại/ưu tiên, FAQ/cẩm nang, mở theo đợt từng cơ sở; SLA đề xuất chỉ cam kết khi đủ người trực | Chủ dự án |
| R-20 | Đa trung tâm/đa cơ sở phát sinh yêu cầu tách dữ liệu, thương hiệu, tài chính ngoài thiết kế ban đầu | Trung bình | Đã chốt đa trung tâm (ADR-0011): `center_id`/tenant scope và cách ly dữ liệu ngay từ schema đầu, MVP vận hành 1 trung tâm; kiểm thử cách ly chéo tenant | Chủ dự án |
| R-21 | Dữ liệu cá nhân học viên bị lộ qua tài khoản nhân viên dùng chung/mật khẩu yếu | Cao | 2FA cho quản trị/giáo vụ, khóa đăng nhập sau nhiều lần sai, nhật ký đăng nhập/kiểm toán, đào tạo không dùng chung tài khoản | Chủ dự án |

## 3. Quyết định phạm vi MVP

### 3.1. Phạm vi đã chốt

MVP gồm **GĐ0** (chuẩn hóa quyết định) → **GĐ1** (nền tảng, xác thực/RBAC)
→ **GĐ2** (dữ liệu nền) → **GĐ3** (lớp/lịch/ghi danh, điểm danh/đánh giá)
cộng **thông báo tối thiểu**, trên **web trước**. Desktop/mobile, tài chính
đầy đủ, tuyển sinh/CRM và các tính năng tăng trưởng nằm sau MVP theo
Project #12. Lý do: vòng vận hành cốt lõi của trung tâm là mở lớp — xếp
lịch — ghi danh — điểm danh — thông báo; chưa chạy được vòng này thì tính
năng phụ không có giá trị và chỉ làm loãng nguồn lực (R-01).

### 3.2. Giữ trong MVP và lý do

| Hạng mục giữ | Lý do giữ |
| --- | --- |
| Xác thực, RBAC 8 vai trò theo phạm vi, 2FA quản trị/giáo vụ | Nền tảng an toàn cho mọi dữ liệu sau này; làm sau sẽ phải sửa toàn hệ thống (R-06, R-21) |
| Dữ liệu nền: môn học, khóa học, cơ sở/phòng, người dùng, tạo tài khoản hàng loạt theo lớp | Điều kiện để mở lớp thật; nhập tay từng học viên là điểm rơi vận hành (R-15) |
| Lớp, lịch lặp, dời buổi/đổi phòng, chống trùng phòng/giảng viên, ghi danh | Xương sống vận hành hằng ngày của trung tâm |
| Điểm danh học viên + check-in giảng viên, nhận xét buổi học | Dữ liệu gốc cho chăm sóc, thông báo phụ huynh, lương và báo cáo về sau |
| Đánh giá cơ bản (điểm bài tập/sổ điểm tối thiểu theo thiết kế GĐ3) | Học viên/phụ huynh cần thấy kết quả học tập ngay từ đầu để tin hệ thống |
| Thông báo tối thiểu (trong app + một kênh ngoài đã chốt) cho nhắc lịch, báo vắng, nhận xét | Giá trị nhìn thấy rõ nhất với phụ huynh; nhưng chỉ tối thiểu để không phụ thuộc toàn bộ vào nhà cung cấp ngoài (R-08) |
| Nhật ký kiểm toán, soft delete, sao lưu | Không bổ sung ngược được một cách đáng tin cậy sau khi đã có dữ liệu thật (R-12) |
| Đo lường tối thiểu theo danh mục sự kiện (kích hoạt, vận hành buổi học) | Biết MVP có được dùng thật không, với dữ liệu tối thiểu (R-14) |

### 3.3. Cắt khỏi MVP (làm sau) và lý do

"Cắt" ở đây là hoãn sau MVP, không phải hủy bỏ; thứ tự làm sau theo
Project #12 và nhu cầu trung tâm thật.

| Hạng mục hoãn | Lý do hoãn |
| --- | --- |
| Desktop/mobile app đầy đủ | Web đủ cho vòng vận hành cốt lõi; app cần ký số/store/cập nhật riêng (R-02, R-03, R-13), làm sau khi API ổn định |
| Cửa hàng khóa học, thanh toán VietQR tự động, voucher, trả góp, hợp đồng điện tử | Tài chính sai sót tốn kém (R-07); MVP ghi nhận học phí theo quy trình hiện tại của trung tâm trước, tự động hóa khi đối soát đã rõ |
| Bảng lương giảng viên tự động | Phụ thuộc dữ liệu check-in/KPI ổn định và quy tắc thù lao chốt (R-18); tính tay đối chiếu trong giai đoạn đầu |
| Video tự học chống tua, drip content, ngân hàng câu hỏi/thi tự động, hội đồng chấm đồ án, chứng chỉ số | Thuộc mô hình khóa học đóng gói/khảo thí chuyên sâu; lớp trực tiếp/hybrid là nhu cầu cốt lõi trước (R-09) |
| CRM tuyển sinh, chatbot tư vấn, referral/điểm thưởng, NPS | Tăng trưởng chỉ có ý nghĩa khi vận hành lớp học đã trơn tru |
| AI hỗ trợ chấm code/chatbot, nhận xét giọng nói, bảng trắng, live cockpit nâng cao | Nhà cung cấp đã chốt dạng adapter đa provider Gemini/Muse/custom (ADR-0011) nhưng chi phí/chất lượng cần đo thật (R-10); giảng viên vẫn dạy được bằng công cụ cơ bản |
| Radar nguy cơ bỏ học, phân tích điều hành nâng cao | Cần dữ liệu vận hành thật tích lũy mới có ngưỡng đúng; MVP chỉ cần báo cáo cơ bản |
| Đa trung tâm thương mại hóa (nhiều pháp nhân dùng chung hệ thống) | Mô hình đã chốt (ADR-0011): thiết kế đa trung tâm ngay từ đầu, MVP vận hành 1 trung tâm; giao diện bán/đăng ký trung tâm mới hoãn sau MVP |

### 3.4. Điều kiện mở rộng sau MVP

Chỉ mở giai đoạn tiếp theo khi: vòng vận hành cốt lõi chạy ổn định với dữ
liệu thật của ít nhất một cơ sở, lỗi P1/P2 không tồn đọng, sao lưu đã diễn
tập khôi phục, và câu hỏi mở liên quan tới giai đoạn đó đã chốt. Mở rộng
theo từng nhóm tính năng có issue riêng, không mở toàn bộ 103 tính năng cùng
lúc.

## 4. Quyết định đã chốt và câu hỏi mở

Sáu quyết định dưới đây đã chốt 16/12/2026 theo
[ADR-0011](../adr/0011-product-and-integration-decisions.md); rủi ro liên quan
(R-07–R-10, R-20) vẫn theo dõi trong quá trình triển khai.

### 4.1. Đa trung tâm — ĐÃ CHỐT

Thiết kế đa trung tâm để sau này bán/mở cho nhiều trung tâm độc lập; MVP vận
hành 1 trung tâm. Dữ liệu có `center_id`/tenant scope và cách ly giữa trung
tâm ngay từ schema đầu tiên.

### 4.2. Kênh thông báo chính — ĐÃ CHỐT

Kênh thật đầu tiên: **email và Zalo OA**; SMS/push triển khai sau. Thông báo
trong app vẫn là kênh gốc, lớp adapter theo kênh để đổi thứ tự dự phòng theo
loại tin và chi phí thật.

### 4.3. Webhook thanh toán — ĐÃ CHỐT Casso

Dùng **Casso** cho webhook biến động số dư VietQR, qua adapter + idempotent +
đối soát; không khóa cứng định dạng payload vào nghiệp vụ ghi nhận học phí.

### 4.4. Video host — ĐÃ CHỐT YouTube unlisted trước

Video bài học dùng **YouTube unlisted** giai đoạn đầu, **tự host sau** qua
adapter/trừu tượng nguồn video; heartbeat tiến độ phía máy chủ, không hứa bảo
vệ nội dung tuyệt đối ở giai đoạn YouTube.

### 4.5. Nhà cung cấp AI — ĐÃ CHỐT adapter đa nhà cung cấp

AI chấm code qua adapter cấu hình chọn **Gemini, Muse hoặc custom
provider**; giới hạn chi phí/dữ liệu gửi ra, AI chỉ gợi ý và người duyệt
trước khi áp dụng chính thức.

### 4.6. Quyền của trợ giảng (TA) — ĐÃ CHỐT phần cốt lõi

TA được **điểm danh thay giáo viên, chấm bài và xem điểm** trong phạm vi lớp
phụ trách. Quyền TA khác (sửa điểm sau khóa sổ, thông tin liên hệ, gửi thông
báo...) vẫn chờ chủ dự án duyệt riêng, không tự mở rộng; mọi thao tác có nhật
ký kiểm toán.

### 4.7. Câu hỏi mở còn lại cần theo dõi

- Bán nội dung số trong app mobile có kích hoạt quy định in-app purchase của
  store không, hay toàn bộ thanh toán là dịch vụ đào tạo ngoài ứng dụng qua
  VietQR (liên quan R-13)?
- Thời gian lưu dữ liệu đo lường, nhật ký và bản ghi đã xóa mềm; quy trình
  xuất/xóa dữ liệu khi học viên/phụ huynh yêu cầu.
- Ngưỡng cảnh báo vận hành mặc định (vắng sau bao nhiêu phút, giảng viên
  muộn bao nhiêu phút) do trung tâm cấu hình hay chốt cứng theo thiết kế
  hiện tại trong đặc tả yêu cầu.

## 5. Checklist rà soát sổ

- [ ] Rủi ro Cao (R-01, R-03, R-06, R-07, R-12, R-14, R-15, R-18, R-21) có
      biện pháp giảm thiểu đang thực thi hoặc issue theo dõi cụ thể.
- [ ] Phạm vi MVP mục 3 khớp Project #12 và issue giai đoạn; thay đổi phạm
      vi đã cập nhật cả hai nơi.
- [ ] Câu hỏi mở tới hạn chốt trong giai đoạn sắp làm đã có quyết định và
      ADR nếu là quyết định kiến trúc.
- [ ] Chủ sở hữu từng rủi ro đã được chỉ định người cụ thể cho giai đoạn
      hiện tại.


## Rủi ro từ review liên phòng ban 16/12/2026

Scope creep 103 tính năng, chưa có mô hình giá đa trung tâm, chưa có bằng chứng người dùng thật, chính sách hoàn tiền/bảo lưu/dữ liệu trẻ em đã chốt ADR-0012, Project #12 cần kiểm chứng số lượng sau mỗi đợt bổ sung.


## Cập nhật phạm vi 16/12/2026

MVP làm đầy đủ tính năng cốt lõi; AI nâng cao phase sau. Mô hình giá/gói do
công ty chủ quản quản lý trong khu vực quản trị nền tảng, bán cho công
ty/trường học/trung tâm khác.
