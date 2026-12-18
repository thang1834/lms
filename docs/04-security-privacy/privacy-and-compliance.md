# Quyền Riêng Tư Và Tuân Thủ — LMS Center Platform

> Quy tắc quyền riêng tư và tuân thủ cho LMS Center Platform: hệ thống
> quản lý đào tạo cho trung tâm, 8 vai trò RBAC, web Nuxt 4 và
> desktop/mobile Tauri 2 dùng chung backend Rust/PostgreSQL. Học viên có
> thể là trẻ em, vì vậy dữ liệu cá nhân trong hệ thống được xử lý theo
> nguyên tắc tối thiểu, đúng mục đích và có đồng ý rõ ràng. Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026) và chưa thu thập dữ liệu thật;
> tài liệu này là quy tắc đích phải có trước khi nhập dữ liệu thật đầu
> tiên.
>
> Cập nhật: 16/12/2026. Tài liệu này **không phải tư vấn pháp lý**; trước
> khi vận hành thật, chủ dự án cần rà soát với quy định pháp luật Việt
> Nam hiện hành về bảo vệ dữ liệu cá nhân, trẻ em, giao dịch điện tử và
> lưu trữ chứng từ với người có chuyên môn. Tài liệu liên quan:
> [`security-rules.md`](../04-security-privacy/security-rules.md), [`requirements.md`](../01-product/requirements.md),
> [`architecture.md`](../03-backend-data/architecture.md), [`backend-rules.md`](../03-backend-data/backend-rules.md),
> [`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md),
> [`adr/0005-audit-fields-and-soft-delete-policy.md`](../adr/0005-audit-fields-and-soft-delete-policy.md).

## 1. Nguyên tắc xử lý dữ liệu cá nhân

1. **Tối thiểu và đúng mục đích:** chỉ thu thập trường dữ liệu cần cho
   đào tạo, vận hành lớp, liên lạc phụ huynh và nghĩa vụ tài chính/pháp
   lý; trường mới phải nêu mục đích trước khi thêm vào biểu mẫu/API.
2. **Minh bạch:** người dùng biết dữ liệu nào được thu thập, vì sao, ai
   xem được, lưu bao lâu, chia sẻ với bên nào và cách yêu cầu xuất/xóa.
3. **Đồng ý trước khi xử lý ngoài vận hành cốt lõi:** ảnh/video/ghi âm,
   quảng bá, gửi cho dịch vụ AI/bên thứ ba, thông báo tiếp thị cần đồng
   ý riêng, rút lại được.
4. **Phạm vi theo vai trò:** phụ huynh chỉ xem con mình đã liên kết xác
   minh, học viên chỉ xem dữ liệu của mình, nhân viên chỉ xem phạm vi
   lớp/cơ sở phụ trách; chi tiết kiểm soát ở
   [`security-rules.md`](../04-security-privacy/security-rules.md) mục 4 và 9.
5. **Không dùng dữ liệu thật để kiểm thử:** kiểm thử, demo, ảnh chụp tài
   liệu dùng dữ liệu giả; dữ liệu thật không đưa vào issue, PR, log hay
   công cụ AI ngoài.
6. **Trách nhiệm giải trình:** thao tác xem/xuất/sửa/xóa dữ liệu cá nhân
   nhạy cảm có audit log; yêu cầu của chủ thể dữ liệu có quy trình, thời
   hạn xử lý nội bộ và hồ sơ lưu vết.

## 2. Loại dữ liệu và mục đích

| Nhóm dữ liệu | Ví dụ | Mục đích | Ai được xem mặc định |
| --- | --- | --- | --- |
| Định danh và liên hệ | Họ tên, ngày sinh, SĐT, email, địa chỉ liên lạc | Tài khoản, liên lạc, hồ sơ học viên | Chủ tài khoản; phụ huynh của học viên; nhân viên trong phạm vi phụ trách |
| Quan hệ gia đình | Liên kết phụ huynh–học viên, người đón trẻ khi áp dụng | Báo cáo chuyên cần, an toàn đón trả | Phụ huynh liên quan, vận hành lớp, quản lý |
| Học tập | Lịch học, điểm danh, bài nộp, điểm, nhận xét | Đào tạo, đánh giá, sổ liên lạc | Học viên, phụ huynh của học viên, giảng viên/trợ giảng lớp, quản lý |
| Nội bộ sư phạm | Ghi chú sư phạm, cờ nguy cơ bỏ học, nhật ký chăm sóc | Hỗ trợ học viên, can thiệp sớm | Nhân viên được phân công; không hiển thị cho học viên/phụ huynh |
| Tài chính | Học phí, công nợ, thanh toán, giảm giá, lương giáo viên | Thu phí, đối soát, trả lương | Người liên quan tới khoản tiền; nhân viên tài chính/quản trị theo quyền |
| Media | Ảnh lớp, video buổi học, ghi âm bài nói/nhận xét | Học tập, báo cáo phụ huynh, quảng bá khi có đồng ý riêng | Theo đồng ý và phạm vi lớp; mặc định không công khai |
| Kỹ thuật và bảo mật | Phiên đăng nhập, địa chỉ IP, nhật ký audit, thiết bị | Bảo mật, chống gian lận, điều tra sự cố | Quản trị hệ thống theo quyền; chủ tài khoản xem phiên của mình |
| Hợp đồng/chứng từ | Hợp đồng đào tạo, biên lai, chứng chỉ | Nghĩa vụ pháp lý, xác minh kết quả học | Các bên ký, nhân viên được ủy quyền; xác minh chứng chỉ công khai chỉ dữ liệu tối thiểu |

Dữ liệu nhạy cảm hơn (sức khỏe, hoàn cảnh gia đình, thông tin y tế/bán
trú khi tính năng mở rộng) chỉ thu thập khi tính năng tương ứng được
chốt, có đồng ý riêng và phân quyền hẹp hơn dữ liệu học tập thông thường.

## 3. Đồng ý của phụ huynh và học viên

- Khi tạo tài khoản học viên chưa thành niên, hệ thống ghi nhận: phụ
  huynh/người giám hộ đồng ý, quan hệ với học viên, thời điểm, kênh xác
  minh, phạm vi đồng ý (vận hành đào tạo, thông báo, media, quảng bá là
  các phạm vi tách riêng, không gộp một ô đồng ý cho mọi thứ).
- Học viên trưởng thành tự đồng ý cho dữ liệu của mình; liên kết phụ
  huynh xem dữ liệu của học viên trưởng thành cần đồng ý của học viên,
  trừ nghĩa vụ pháp lý khác được xác nhận khi rà soát pháp lý.
- Đồng ý phải **rút lại được** qua kênh rõ ràng (trong ứng dụng hoặc liên
  hệ trung tâm); rút đồng ý media/quảng bá dừng việc phát hành mới và gỡ
  nội dung đang công khai trong thời hạn nội bộ đã công bố, không ảnh
  hưởng dữ liệu vận hành cốt lõi còn nghĩa vụ lưu trữ.
- Thay đổi mục đích xử lý hoặc thêm bên nhận dữ liệu mới (nhà cung cấp
  AI, kênh thông báo mới) phải thông báo trước và xin đồng ý mới khi mục
  đích vượt phạm vi đã đồng ý.
- Tạo tài khoản hàng loạt theo lớp từ Excel không thay thế đồng ý: trung
  tâm phải có cơ sở đồng ý ngoài hệ thống (đơn đăng ký, hợp đồng) và ghi
  nhận nguồn đó khi import; tài khoản kích hoạt lần đầu hiển thị điều
  khoản và chính sách riêng tư để xác nhận.
- Tranh chấp liên kết phụ huynh (cha/mẹ yêu cầu gỡ người còn lại, thay
  đổi người giám hộ) xử lý theo quy trình xác minh giấy tờ do trung tâm
  chốt, không tự động theo yêu cầu trong ứng dụng; mọi thay đổi ghi audit.

## 4. Thời hạn lưu trữ

Thời hạn cụ thể chốt với rà soát pháp lý và chính sách trung tâm trước
khi vận hành; bảng dưới là khung quyết định, không phải con số đã chốt:

| Nhóm dữ liệu | Nguyên tắc thời hạn | Khi hết hạn |
| --- | --- | --- |
| Tài khoản và hồ sơ học viên | Trong thời gian học và thời gian cần cho khiếu nại/chứng chỉ sau khi kết thúc | Ẩn danh hoặc xóa theo mục 5, giữ phần chứng từ bắt buộc |
| Điểm danh, điểm, nhận xét | Theo nhu cầu tra cứu kết quả học và tranh chấp | Lưu trữ lạnh có kiểm soát truy cập, sau đó ẩn danh/xóa |
| Media ảnh/video/ghi âm | Ngắn nhất trong các nhóm; ghi âm bài nói chỉ giữ tới khi chấm và hết phúc khảo | Xóa file và metadata, kể cả bản sao lưu theo chu kỳ sao lưu |
| Tài chính, hợp đồng, biên lai, lương | Theo nghĩa vụ kế toán/pháp lý hiện hành | Lưu trữ theo quy định, truy cập hẹp, hết hạn thì hủy có hồ sơ |
| Audit log và nhật ký bảo mật | Đủ dài để điều tra sự cố và tranh chấp | Xóa/ẩn danh theo lịch, không giữ vô hạn |
| Phiên đăng nhập, OTP, token | Hết hạn ngắn theo thiết kế bảo mật | Tự động vô hiệu hóa và dọn định kỳ |
| Sao lưu cơ sở dữ liệu/file | Chu kỳ sao lưu có hạn, mã hóa, kiểm tra khôi phục | Hết chu kỳ thì xóa bản sao lưu; xóa dữ liệu cá nhân lan tới sao lưu theo chu kỳ |

Quy tắc vận hành: soft delete không phải xóa thật và không thay thế thời
hạn lưu trữ; job dọn dữ liệu hết hạn chạy định kỳ, ghi nhật ký số bản
ghi đã xử lý, không ghi nội dung dữ liệu đã xóa. Câu hỏi mở: con số thời
hạn cho từng nhóm và thời gian lưu sao lưu — chốt trước khi nhập dữ liệu
thật, ghi vào chính sách riêng tư công bố cho người dùng.

## 5. Quyền của chủ thể dữ liệu: xem, xuất, sửa, xóa

- **Xem và sửa:** học viên/phụ huynh xem dữ liệu của mình/con mình trong
  ứng dụng; sửa thông tin liên hệ tự phục vụ, sửa định danh quan trọng
  (họ tên, ngày sinh) qua xác minh của trung tâm để tránh gian lận hồ sơ.
- **Xuất dữ liệu:** chủ thể dữ liệu yêu cầu bản sao dữ liệu cá nhân của
  mình/con mình; hệ thống xuất định dạng đọc được (PDF/Excel/JSON tùy
  nhóm), kiểm tra danh tính người yêu cầu, ghi audit, liên kết tải hết
  hạn ngắn. Xuất không kèm dữ liệu của người khác, ghi chú nội bộ sư
  phạm hay bí mật hệ thống.
- **Xóa dữ liệu:** yêu cầu xóa được tiếp nhận, xác minh danh tính và quan
  hệ phụ huynh, đánh giá nghĩa vụ lưu trữ còn lại (tài chính, hợp đồng,
  chứng chỉ, tranh chấp đang mở). Phần xóa được thì xóa thật hoặc ẩn
  danh không khôi phục được, gồm file media và liên kết chia sẻ; phần
  phải giữ thì thông báo rõ lý do và thời hạn. Xóa tài khoản không xóa
  lịch sử tài chính của trung tâm nhưng tách định danh khi hết nghĩa vụ.
- **Hạn chế và phản đối:** rút đồng ý media/quảng bá/thông báo tiếp thị
  thực thi không cần xóa tài khoản; thông báo vận hành cốt lõi (dời lịch,
  báo vắng, học phí) giải thích rõ là điều kiện vận hành lớp.
- Thời hạn phản hồi nội bộ cho mỗi loại yêu cầu phải công bố trong chính
  sách riêng tư và theo dõi được bằng ticket/issue nội bộ không chứa dữ
  liệu thừa. Câu hỏi mở: thời hạn phản hồi cụ thể và kênh tiếp nhận
  chính thức (trong ứng dụng, email, tại trung tâm).

## 6. Ảnh, video và ghi âm

- Mặc định **không công khai** media có trẻ em: truy cập theo quyền lớp/
  phụ huynh, URL ký hết hạn, không lập chỉ mục công khai, không tên file
  chứa tên học viên.
- Chụp/quay/ghi âm trong buổi học phải có thông báo cho phụ huynh và
  đồng ý theo phạm vi: dùng nội bộ lớp, gửi phụ huynh, hay quảng bá là
  ba phạm vi khác nhau. Quảng bá (website, mạng xã hội, tờ rơi) cần đồng
  ý riêng từng đợt/nội dung, rút lại được.
- Ghi âm bài nói của học viên và nhận xét giọng nói của giảng viên chỉ
  phục vụ chấm điểm/phản hồi; không dùng huấn luyện AI hay gửi dịch vụ
  ngoài khi chưa có đồng ý và đánh giá nhà cung cấp.
- Video buổi học trực tuyến (nếu ghi hình) thông báo trước khi ghi, nêu
  ai xem được và lưu bao lâu; học viên/phụ huynh không tải xuống hàng
  loạt media của lớp khi chính sách trung tâm không cho phép.
- Media do người dùng tải lên qua kiểm tra file theo
  [`security-rules.md`](../04-security-privacy/security-rules.md) mục 6; báo cáo nội dung không
  phù hợp có quy trình gỡ bỏ và ghi audit.

## 7. Chia sẻ với bên thứ ba và dịch vụ ngoài

- Chỉ chia sẻ dữ liệu tối thiểu cho nhà cung cấp cần thiết: thanh toán
  (số tiền, mã đơn), Zalo/SMS/email/push (người nhận, nội dung thông
  báo), lưu trữ file, AI hỗ trợ chấm/tư vấn khi đã chốt. Danh sách nhà
  cung cấp, mục đích và dữ liệu gửi phải ghi trong chính sách riêng tư.
- Nội dung thông báo gửi ra ngoài không chứa điểm chi tiết, ghi chú nội
  bộ hay dữ liệu của học viên khác; liên kết trong thông báo yêu cầu
  đăng nhập khi dẫn tới dữ liệu cá nhân.
- Không bán dữ liệu cá nhân, không dùng dữ liệu học viên/phụ huynh cho
  quảng cáo của bên thứ ba, không gắn mã theo dõi quảng cáo vào ứng dụng
  học viên/phụ huynh khi chưa có quyết định và đồng ý riêng.
- Hợp đồng/điều khoản với nhà cung cấp cần điều khoản bảo mật, xử lý dữ
  liệu theo chỉ dẫn, thông báo sự cố và xóa dữ liệu khi chấm dứt; đánh
  giá nơi lưu trữ dữ liệu khi nhà cung cấp ở ngoài Việt Nam trong rà
  soát pháp lý trước vận hành.
- API/webhook công khai cho đối tác (tính năng mở rộng) chỉ mở theo
  phạm vi dữ liệu đối tác được ủy quyền, có khóa riêng, rate limit và
  audit; không mở dữ liệu trẻ em cho đối tác khi chưa có cơ sở đồng ý.

## 8. Điều khoản sử dụng và chính sách công bố

Trước khi mở đăng ký thật, hệ thống phải công bố và lưu phiên bản:

- **Điều khoản sử dụng:** phạm vi dịch vụ, trách nhiệm tài khoản, quy
  tắc ứng xử lớp học/kênh nhắn tin, cấm chia sẻ tài khoản và nội dung,
  xử lý vi phạm, giới hạn trách nhiệm, thay đổi điều khoản.
- **Chính sách riêng tư:** nhóm dữ liệu, mục đích, bên nhận, thời hạn
  lưu trữ, quyền của chủ thể dữ liệu, kênh liên hệ, cách rút đồng ý.
- **Chính sách media và thông báo:** chụp/quay/ghi âm, quảng bá, kênh
  thông báo vận hành và tiếp thị tách riêng.
- **Điều khoản tài chính liên quan:** học phí, hoàn phí, bảo lưu, giảm
  giá hiển thị trước khi thanh toán; nội dung này thuộc chính sách trung
  tâm, hệ thống hiển thị đúng bản đã chốt, không tự suy diễn.

Người dùng xác nhận điều khoản khi kích hoạt tài khoản; thay đổi trọng
yếu thông báo trước và xin xác nhận lại. Bản điều khoản đã xác nhận lưu
theo phiên bản, thời điểm và tài khoản để đối chiếu khi tranh chấp.

## 9. Trách nhiệm các bên

| Bên | Trách nhiệm chính |
| --- | --- |
| Chủ dự án/trung tâm | Quyết định mục đích và thời hạn lưu trữ, công bố điều khoản/chính sách, xác minh liên kết phụ huynh, xử lý yêu cầu chủ thể dữ liệu, rà soát pháp lý trước vận hành |
| Đội phát triển/vận hành | Triển khai kiểm soát bảo mật và quyền riêng tư theo tài liệu, không dùng dữ liệu thật để kiểm thử, ghi audit, vá lỗi, thông báo sự cố nội bộ kịp thời |
| Giảng viên/trợ giảng/vận hành lớp | Chỉ truy cập dữ liệu lớp phụ trách, không xuất/chia sẻ danh sách học viên ngoài hệ thống, báo cáo khi thấy dữ liệu sai phạm vi |
| Phụ huynh/học viên | Cung cấp thông tin đúng, giữ bí mật tài khoản, thông báo khi mất thiết bị hoặc nghi ngờ bị chiếm tài khoản, tôn trọng dữ liệu của học viên khác |
| Nhà cung cấp dịch vụ | Xử lý dữ liệu theo hợp đồng/mục đích đã thỏa thuận, bảo mật, thông báo sự cố, xóa dữ liệu khi chấm dứt |

Sự cố lộ dữ liệu cá nhân: cô lập nguyên nhân, thu hồi phiên/khóa liên
quan, đánh giá phạm vi dữ liệu và người bị ảnh hưởng, thông báo cho chủ
dự án ngay và cho người dùng/cơ quan có thẩm quyền theo quy định hiện
hành sau rà soát pháp lý; ghi hồ sơ sự cố, nguyên nhân gốc và biện pháp
khắc phục. Không che giấu sự cố trong issue/PR công khai chứa dữ liệu bị
lộ; bằng chứng sự cố che dữ liệu nhạy cảm theo
[`security-rules.md`](../04-security-privacy/security-rules.md) mục 12.

## 10. Checklist trước khi nhập dữ liệu thật

- [ ] Điều khoản sử dụng và chính sách riêng tư đã công bố, có phiên bản
  và cơ chế xác nhận khi kích hoạt tài khoản.
- [ ] Đồng ý phụ huynh ghi nhận theo phạm vi tách riêng; quy trình liên
  kết/gỡ liên kết và tranh chấp đã chốt.
- [ ] Thời hạn lưu trữ từng nhóm dữ liệu và chu kỳ sao lưu đã chốt bằng
  số, job dọn dữ liệu hết hạn đã kiểm thử trên dữ liệu giả.
- [ ] Xuất/xóa dữ liệu cá nhân chạy được đầu-cuối trên staging bằng dữ
  liệu thử, gồm file media và liên kết chia sẻ.
- [ ] Danh sách nhà cung cấp nhận dữ liệu đã rà soát, dữ liệu gửi tối
  thiểu, bí mật tích hợp lưu trong kho bí mật.
- [ ] Kiểm thử phân quyền/IDOR cho dữ liệu trẻ em và phụ huynh đạt theo
  [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md); audit log xem/
  xuất dữ liệu hoạt động.
- [ ] Quy trình sự cố lộ dữ liệu có người chịu trách nhiệm và kênh liên
  hệ công bố cho người dùng.

## 11. Câu hỏi mở

- Thời hạn lưu trữ cụ thể cho hồ sơ học viên, media, audit log và sao
  lưu; thời hạn phản hồi yêu cầu xuất/xóa dữ liệu.
- Độ tuổi và điều kiện học viên tự đồng ý, tự quản lý liên kết phụ huynh
  theo quy định hiện hành và chính sách trung tâm.
- Nhà cung cấp thanh toán/thông báo/lưu trữ/AI cuối cùng và nơi lưu trữ
  dữ liệu của từng nhà cung cấp.
- Chính sách ghi hình buổi học trực tuyến và thời hạn giữ video.
- Kênh liên hệ chính thức về quyền riêng tư và người chịu trách nhiệm
  bảo vệ dữ liệu cá nhân của trung tâm khi vận hành thật.


## Đề xuất chính sách dữ liệu trẻ em (đã chốt ADR-0012, 16/12/2026)

- Tài khoản trẻ em do phụ huynh/trung tâm tạo; phụ huynh đồng ý thu thập dữ
  liệu khi ghi danh, ghi lại thời điểm/phiên bản điều khoản.
- Thu thập tối thiểu: chỉ dữ liệu cần cho học tập, điểm danh, học phí, an toàn.
- Phụ huynh xem/xuất dữ liệu của con, yêu cầu sửa/xoá khi thôi học theo thời
  hạn lưu trữ; xoá thật sau thời hạn, trừ chứng từ tài chính phải lưu theo luật.
- Không quảng cáo nhắm mục tiêu trẻ em, không bán/chia sẻ dữ liệu, AI không
  dùng dữ liệu trẻ em để huấn luyện mô hình bên ngoài.
- Ảnh/video trẻ em chỉ dùng nội bộ lớp/trung tâm, công khai phải có đồng ý riêng.
