# Hỗ Trợ Và Đào Tạo Người Dùng — LMS Center Platform

> **Mục đích:** quy định cách hướng dẫn, đào tạo và hỗ trợ 8 vai trò người
> dùng để trung tâm vận hành được hệ thống mà không phụ thuộc vào một cá
> nhân, đồng thời biến phản hồi/lỗi thành issue có thể xử lý và kiểm chứng.
> **Phạm vi:** tài liệu hướng dẫn theo vai trò, đào tạo nhân viên/học
> viên/phụ huynh, FAQ, tiếp nhận và phân loại lỗi, SLA hỗ trợ đề xuất.
> **Trạng thái:** thiết kế đích — đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026)
> và chưa có người dùng thật; SLA trong tài liệu là **đề xuất** để chủ dự án
> chốt khi có trung tâm vận hành thật, không phải cam kết đã ký. Cập nhật:
> 16/12/2026.
>
> Tài liệu liên quan: [README](../README.md) ·
> [đặc tả yêu cầu](../01-product/requirements.md) · [luồng người dùng](../01-product/user-flows.md) ·
> [quy tắc UI](../02-design-frontend/ui-design-rules.md) ·
> [yêu cầu frontend](../02-design-frontend/frontend-requirements.md) ·
> [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) ·
> [danh mục sự kiện đo lường](../06-operations-customers/analytics-events.md) ·
> [sổ rủi ro](../06-operations-customers/risk-register.md). Kế hoạch theo dõi ở GitHub Project #12 và
> các issue của repo; MVP là GĐ0–GĐ3 cộng thông báo tối thiểu.

## 1. Nguyên tắc

1. **Hướng dẫn theo việc cần làm, không theo cấu trúc hệ thống.** Người dùng
   tìm "điểm danh buổi học", "đóng học phí", không tìm tên phân hệ kỹ thuật.
2. **Một nguồn hướng dẫn duy nhất.** Tài liệu trong sản phẩm, bản PDF in và
   nội dung đào tạo sinh từ cùng một nguồn; sửa một nơi, cập nhật mọi nơi.
   Không duy trì bản hướng dẫn riêng trong chat/email.
3. **Tiếng Việt rõ ràng, thuật ngữ nhất quán.** Tên nút/màn hình trong hướng
   dẫn khớp đúng chuỗi hiển thị trong sản phẩm; định danh kỹ thuật tiếng Anh
   chỉ xuất hiện ở phần dành cho quản trị/kỹ thuật.
4. **Hỗ trợ không xin mật khẩu, không thao tác thay trên tài khoản người
   dùng** trừ quy trình quản trị có nhật ký kiểm toán. Mọi yêu cầu nhạy cảm
   (đổi điểm, hoàn tiền, cấp quyền) đi qua đúng vai trò có thẩm quyền trong
   hệ thống.
5. **Mỗi lỗi lặp lại là một thiếu sót của sản phẩm hoặc tài liệu:** sửa gốc
   (giao diện, thông điệp lỗi, hướng dẫn) thay vì trả lời lại cùng một câu.

## 2. Hướng dẫn theo vai trò

Mỗi vai trò có một cẩm nang riêng, cấu trúc thống nhất: việc hằng ngày →
việc theo tuần/tháng → tình huống bất thường → câu hỏi thường gặp → liên hệ
hỗ trợ. Nội dung dưới đây là khung bắt buộc; chi tiết thao tác viết khi tính
năng tương ứng hoàn thành, đối chiếu [luồng người dùng](../01-product/user-flows.md).

| Vai trò | Nội dung trọng tâm của cẩm nang |
| --- | --- |
| `SUPER_ADMIN` | Cấu hình trung tâm/thương hiệu, phân quyền RBAC, tích hợp thanh toán/thông báo, nhật ký kiểm toán, sao lưu/khôi phục, quản lý phiên bản tối thiểu của app |
| `ACADEMIC_MANAGER` | Tạo khóa học/lớp, xếp lịch lặp, phân công giảng viên/TA/giám khảo, dời lịch/bù buổi, duyệt giáo án, đánh giá giảng viên |
| `CLASS_COORDINATOR` | Bảng ca học hôm nay, điểm danh và cảnh báo vắng, nhật ký chăm sóc, đôn đốc bài tập, liên hệ phụ huynh, xử lý học bù |
| `TEACHER` | Lịch dạy, check-in/out, điểm danh, giao/chấm bài, nhận xét buổi học, live cockpit, xem bảng lương cá nhân |
| `TA` | Hỗ trợ điểm danh/thực hành, giải đáp hỏi đáp, phạm vi quyền được cấp theo lớp, điều không được tự ý sửa (điểm chính thức, lịch) |
| `EXAMINER` | Cổng chấm đồ án, rubric, nhập điểm/nhận xét độc lập, hạn chấm và xử lý xung đột điểm |
| `STUDENT` | Đăng ký/kích hoạt tài khoản, lịch học, học video/bài tập, nộp bài, xem điểm, đóng học phí VietQR, hỏi đáp |
| `PARENT` | Liên kết tài khoản con, xem chuyên cần/điểm/nhận xét, nhận thông báo, thanh toán học phí, liên hệ điều phối viên |

Quy tắc trình bày cẩm nang:

- Mỗi nhiệm vụ là một mục ngắn: mục đích một câu, các bước đánh số, kết quả
  mong đợi, lỗi thường gặp và cách xử lý. Ảnh chụp màn hình đúng bản phát
  hành hiện tại, có chú thích; không dùng ảnh minh họa khác giao diện thật.
- Trợ giúp trong sản phẩm đặt nhất quán một vị trí trên mọi màn hình/nền
  tảng (web/desktop/mobile), mở đúng mục liên quan tới màn hình đang xem,
  không đẩy người dùng về trang chủ trợ giúp chung chung.
- Trạng thái rỗng/lỗi trong sản phẩm phải tự giải thích được bước tiếp theo
  (theo [quy tắc UI](../02-design-frontend/ui-design-rules.md)); cẩm nang không phải nơi chữa cho
  thông điệp lỗi khó hiểu.
- Cẩm nang đọc được bằng trình đọc màn hình: tiêu đề phân cấp đúng, ảnh có
  văn bản thay thế mô tả hành động, không truyền đạt thông tin chỉ bằng màu
  trong ảnh chụp có khoanh vùng.
- Mỗi lần phát hành thay đổi luồng thao tác, changelog người dùng và mục
  cẩm nang liên quan cập nhật cùng đợt; bản cũ lưu theo phiên bản để hỗ trợ
  người dùng chưa nâng cấp.

## 3. Đào tạo

### 3.1. Nhân viên trung tâm

- **Trước khi mở hệ thống:** buổi đào tạo theo vai trò cho quản lý đào tạo,
  điều phối viên, giảng viên/TA trên môi trường dữ liệu mẫu (không dùng dữ
  liệu học viên thật để tập). Nội dung bám đúng việc tuần đầu tiên: tạo lớp,
  xếp lịch, ghi danh, điểm danh, gửi thông báo.
- **Tài khoản mẫu theo vai trò** để thực hành và để đội hỗ trợ tái hiện lỗi;
  dữ liệu mẫu tách hẳn dữ liệu thật, đặt lại được.
- **Người phụ trách tại trung tâm (key user):** mỗi cơ sở cử ít nhất một
  người nắm quy trình và là đầu mối tiếp nhận câu hỏi nội bộ trước khi chuyển
  lên hỗ trợ kỹ thuật; tránh mọi câu hỏi dồn về một cá nhân phía phát triển.
- **Đào tạo lại khi thay đổi lớn:** bản phát hành đổi luồng chính kèm buổi
  hướng dẫn ngắn hoặc video ngắn theo vai trò bị ảnh hưởng, thông báo trước
  khi ép nâng cấp app (xem [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) mục 6).

### 3.2. Học viên và phụ huynh

- Hướng dẫn kích hoạt tài khoản gửi kèm mã mời: các bước ngắn, kèm kênh liên
  hệ khi không nhận được OTP/mã mời. Không gửi mật khẩu qua tin nhắn.
- Buổi học đầu tiên dành ít phút hướng dẫn trực tiếp: đăng nhập, xem lịch,
  nộp bài, nhận thông báo; phụ huynh được hướng dẫn liên kết tài khoản con
  và đọc báo cáo chuyên cần/nhận xét.
- Video hướng dẫn ngắn theo từng việc (đăng nhập, đóng học phí, xem điểm),
  có phụ đề tiếng Việt; bản chữ tương ứng nằm trong FAQ để tìm kiếm được.
- Ngôn ngữ đơn giản, tránh thuật ngữ kỹ thuật; chữ đủ lớn, tương phản đủ rõ
  cho phụ huynh lớn tuổi, vùng chạm đủ lớn trên mobile.

### 3.3. Đánh giá hiệu quả đào tạo

- Theo dõi câu hỏi hỗ trợ lặp lại theo vai trò/chủ đề; chủ đề lặp nhiều là
  tín hiệu sửa giao diện hoặc bổ sung đào tạo, không chỉ trả lời thêm.
- Kiểm tra nhanh sau đào tạo nhân viên bằng tình huống thực hành (tạo lớp,
  dời buổi, xử lý học viên vắng) thay vì khảo sát cảm tính đơn thuần.
- Sự kiện đo lường liên quan (kích hoạt tài khoản, hoàn thành việc đầu tiên)
  theo [danh mục sự kiện](../06-operations-customers/analytics-events.md), không thu thập nội dung trao
  đổi hỗ trợ vào đo lường sản phẩm.

## 4. FAQ

FAQ là một phần của cẩm nang, tổ chức theo vai trò và theo việc; mỗi câu trả
lời ngắn, có bước thao tác và liên kết tới mục cẩm nang đầy đủ. Nhóm câu hỏi
tối thiểu phải có khi mở hệ thống:

- **Tài khoản:** không nhận được OTP/mã mời; quên mật khẩu; đăng nhập được
  trên web nhưng không vào được app (phiên bản cũ, sai cơ sở); phụ huynh
  liên kết nhầm học viên; đổi số điện thoại/email.
- **Lịch và điểm danh:** lịch hiển thị sai giờ; buổi học bị dời mà không nhận
  được thông báo; điểm danh nhầm trạng thái; xin nghỉ/học bù.
- **Học tập:** video không phát/không tua được (cơ chế chống tua), bài nộp
  không tải lên được, quá hạn nộp, không thấy điểm/nhận xét.
- **Học phí:** đã chuyển khoản VietQR nhưng chưa ghi nhận; chuyển sai nội
  dung/số tiền; xem hóa đơn/công nợ; hoàn phí (quy trình nghiệp vụ của trung
  tâm, hệ thống chỉ ghi nhận).
- **Thông báo:** không nhận Zalo/SMS/email/push; nhận trùng; muốn đổi kênh
  nhận; thông báo gửi nhầm người (báo ngay cho hỗ trợ, mức ưu tiên cao).
- **Ứng dụng:** app yêu cầu cập nhật bắt buộc; cập nhật thất bại; mất dữ liệu
  nháp sau cập nhật; đổi thiết bị.

Quy tắc duy trì FAQ: câu hỏi xuất hiện từ hỗ trợ thật được thêm vào FAQ sau
khi xử lý xong nếu có khả năng lặp lại; câu trả lời ghi rõ phiên bản áp dụng
khi hành vi thay đổi theo bản phát hành; không ghi thông tin cá nhân của
người hỏi vào FAQ.

## 5. Tiếp nhận và phân loại lỗi

### 5.1. Kênh tiếp nhận

- Trong sản phẩm: nút báo lỗi/góp ý kèm tự động đính kèm ngữ cảnh kỹ thuật
  tối thiểu (vai trò, màn hình, phiên bản app/web, `request_id` của lỗi gần
  nhất) — người dùng không phải tự mô tả kỹ thuật. Không tự đính kèm nội
  dung nhạy cảm (điểm số, tin nhắn, file bài nộp) khi chưa được người dùng
  đồng ý.
- Ngoài sản phẩm: kênh liên hệ chính thức của trung tâm (điện thoại/Zalo/
  email hỗ trợ) cho trường hợp không đăng nhập được. Mọi kênh đều đổ về một
  hàng đợi xử lý duy nhất, có mã phiếu để người dùng tra cứu.
- Giờ tiếp nhận và kênh khẩn cấp công bố rõ trong cẩm nang; ngoài giờ, phiếu
  vẫn ghi nhận và trả lời tự động nêu thời gian xử lý dự kiến.

### 5.2. Thông tin tối thiểu của một phiếu

Người báo và vai trò, cơ sở/lớp liên quan, thời điểm xảy ra, thao tác đang
làm, kết quả mong đợi và kết quả thực tế, ảnh chụp màn hình nếu có, phiên
bản app/trình duyệt, `request_id` nếu hệ thống hiển thị. Thiếu thông tin thì
hỏi bổ sung một lần gộp, không hỏi rải rác nhiều vòng.

### 5.3. Phân loại

| Loại | Định nghĩa | Hướng xử lý |
| --- | --- | --- |
| Sự cố vận hành | Hệ thống không dùng được hoặc sai dữ liệu diện rộng (đăng nhập, điểm danh, thanh toán) | Ưu tiên cao nhất, thông báo chủ động cho trung tâm bị ảnh hưởng, ghi sổ sự cố |
| Lỗi phần mềm | Hành vi sai so với đặc tả, tái hiện được | Tạo issue kèm bước tái hiện, kiểm thử hồi quy khi sửa |
| Lỗi dữ liệu | Dữ liệu nhập sai/cấu hình sai gây kết quả sai | Sửa dữ liệu theo quy trình có kiểm toán, hướng dẫn tránh lặp lại |
| Hướng dẫn sử dụng | Hệ thống đúng nhưng người dùng chưa biết cách | Trả lời kèm liên kết cẩm nang/FAQ; lặp lại nhiều thì sửa giao diện/tài liệu |
| Yêu cầu tính năng | Nhu cầu ngoài phạm vi hiện tại | Ghi nhận vào kế hoạch (Project #12/issue), phản hồi kỳ vọng rõ ràng, không hứa ngày khi chưa chốt |
| Bảo mật/quyền riêng tư | Lộ dữ liệu, sai phân quyền, thông báo nhầm người | Xử lý khẩn, giới hạn lan truyền, thông báo chủ dự án ngay, ghi nhật ký |

Mức ưu tiên theo tác động, không theo người báo: **P1** chặn vận hành lớp học/
thanh toán hoặc rủi ro dữ liệu; **P2** một nhóm người dùng không làm được
việc chính, có cách vòng; **P3** bất tiện, lỗi hiển thị, câu hỏi hướng dẫn;
**P4** góp ý/cải tiến. Phiếu P1/P2 phải có người phụ trách và cập nhật trạng
thái định kỳ cho người báo cho tới khi đóng.

### 5.4. Quy trình xử lý

1. Tiếp nhận, cấp mã phiếu, phân loại loại + mức ưu tiên, gán người phụ trách.
2. Tái hiện trên dữ liệu mẫu/tài khoản mẫu; nếu là lỗi phần mềm, tạo issue
   liên kết với phiếu, ghi bước tái hiện và `request_id` liên quan.
3. Xử lý: sửa code/dữ liệu/cấu hình hoặc hướng dẫn; thông báo giải pháp tạm
   thời nếu chưa sửa triệt để.
4. Kiểm chứng: người báo hoặc key user xác nhận trên môi trường thật; lỗi
   phần mềm có kiểm thử hồi quy trước khi đóng issue.
5. Đóng phiếu kèm tóm tắt nguyên nhân và cách tránh lặp lại; bổ sung FAQ/
   cẩm nang nếu cần. Lỗi tái phát mở lại phiếu cũ/issue cũ, không tạo bản
   trùng.

## 6. SLA hỗ trợ đề xuất

Bảng dưới là **đề xuất khởi điểm** để chủ dự án và trung tâm chốt theo nhân
sự thật; chỉ công bố thành cam kết khi có người trực và kênh tiếp nhận tương
ứng. Thời gian tính trong giờ hỗ trợ đã công bố, trừ P1.

| Mức | Phản hồi đầu tiên (đề xuất) | Cập nhật trạng thái | Mục tiêu xử lý (đề xuất) |
| --- | --- | --- | --- |
| P1 — chặn vận hành/rủi ro dữ liệu | 30 phút | Mỗi 2 giờ cho tới khi ổn định | Giải pháp tạm thời trong ngày; sửa triệt để theo kế hoạch sự cố |
| P2 — nhóm người dùng bị chặn việc chính | 4 giờ làm việc | Hằng ngày làm việc | 3 ngày làm việc |
| P3 — bất tiện/hướng dẫn | 1 ngày làm việc | Khi có tiến triển | 5 ngày làm việc |
| P4 — góp ý/cải tiến | 3 ngày làm việc | Theo đợt kế hoạch | Đưa vào backlog, không cam kết ngày |

- "Phản hồi đầu tiên" là phản hồi của người thật có phân loại và bước tiếp
  theo, không tính tin nhắn tự động.
- Sự cố do nhà cung cấp ngoài (Zalo/SMS, cổng thanh toán, store) thông báo rõ
  phần phụ thuộc ngoài và giải pháp vòng, không im lặng chờ.
- Báo cáo hỗ trợ định kỳ: số phiếu theo loại/mức, thời gian phản hồi/xử lý
  thực tế so với SLA, chủ đề lặp lại nhiều nhất, lỗi tái phát. Số liệu lấy từ
  hệ thống phiếu thật khi vận hành; tài liệu này không đặt số liệu mẫu.

## 7. Checklist mở hỗ trợ cho một trung tâm

- [ ] Cẩm nang 8 vai trò và FAQ tối thiểu (mục 4) khớp bản phát hành mở hệ
      thống; trợ giúp trong sản phẩm mở đúng mục theo màn hình.
- [ ] Tài khoản/dữ liệu mẫu theo vai trò sẵn sàng cho đào tạo và tái hiện lỗi.
- [ ] Key user từng cơ sở được chỉ định và đào tạo; kênh tiếp nhận, giờ hỗ
      trợ, kênh khẩn cấp đã công bố.
- [ ] Hàng đợi phiếu duy nhất hoạt động: mã phiếu, phân loại, mức ưu tiên,
      liên kết issue, báo cáo SLA.
- [ ] SLA chính thức đã được chủ dự án/trung tâm chốt (thay bảng đề xuất mục
      6) và có người trực tương ứng.
- [ ] Quy trình sự cố P1 và bảo mật/quyền riêng tư đã diễn tập ít nhất một
      lần trên tình huống giả định.


## Bổ sung từ review liên phòng ban

Cần gói onboarding trung tâm mới, luồng demo bán hàng, microcopy chuẩn, công cụ chẩn đoán nhanh cho CS và SLA hỗ trợ theo mức độ sự cố.


## Onboarding, demo và SLA hỗ trợ đã chốt (16/12/2026)

- Onboarding 5 bước: tạo tenant, cấu hình gói/trung tâm, nhập dữ liệu Excel,
  đào tạo theo vai trò, kiểm tra trước khai trương; mục tiêu dùng thật trong
  3–5 ngày làm việc.
- Demo bán hàng 20 phút: ghi danh, xếp lớp/lịch, điểm danh, thu học phí
  VietQR/Casso, báo cáo công nợ, thông báo Zalo phụ huynh.
- SLA hỗ trợ: P1 phản hồi 30 phút, P2 4 giờ làm việc, P3 1 ngày làm việc.


## Dữ liệu mẫu demo bán hàng (hư cấu, đổi tên)

Trung tâm mẫu hư cấu "Trung tâm Ánh Dương" với 2 cơ sở, các khoá: Robotics
nhập môn (6–9 tuổi), Lập trình khối lệnh (9–12 tuổi), Lập trình Web (13–17
tuổi), Phân tích dữ liệu cho người đi làm. Học phí mẫu theo mặt bằng thị
trường: khoá trẻ em 1,8–3,5 triệu ₫/tháng, lộ trình người đi làm 18–30 triệu
₫/khoá. Dữ liệu học viên/phụ huynh/giáo viên trong demo là hư cấu hoàn toàn,
không dùng tên, hình ảnh hay dữ liệu của bất kỳ trung tâm thật nào. Tài liệu
giới thiệu sản phẩm dùng cùng dữ liệu mẫu này.
