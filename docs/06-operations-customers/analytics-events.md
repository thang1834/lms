# Danh Mục Sự Kiện Đo Lường Sản Phẩm — LMS Center Platform

> **Mục đích:** định nghĩa thống nhất các sự kiện đo lường sản phẩm (product
> analytics) để trả lời câu hỏi vận hành và cải tiến — người dùng có kích
> hoạt được không, luồng chính có hoàn thành không, tính năng nào được dùng
> — mà không thu thập dữ liệu thừa hoặc nhạy cảm. **Phạm vi:** sự kiện phía
> client (web/desktop/mobile) và sự kiện nghiệp vụ phía máy chủ phục vụ đo
> lường; không thay thế nhật ký kiểm toán, log vận hành hay báo cáo nghiệp
> vụ chính thức. **Trạng thái:** đang triển khai theo giai đoạn, chưa deploy. Backend ghi/tổng hợp
> đã triển khai (tính năng 88, migration `0083_product_analytics_events`): 11 sự
> kiện nguồn client của mục 4, danh mục đóng không văn bản tự do, mã giả danh
> HMAC phía máy chủ, tổng hợp và 3 phễu phía client; chưa client nào gửi sự
> kiện, chưa sự kiện phía máy chủ, chưa chọn nhà cung cấp analytics. Đo lường
> thật chỉ bật sau checklist mục 7 (thời gian lưu, đồng ý, muối giả danh riêng
> chờ chủ dự án chốt). Cập nhật: 19/12/2026.
>
> Tài liệu liên quan: [README](../README.md) ·
> [đặc tả yêu cầu](../01-product/requirements.md) · [quy tắc backend](../03-backend-data/backend-rules.md) ·
> [đặc tả API](../03-backend-data/api-specification.md) · [quy ước mã nguồn](../05-quality-process/conventions.md) ·
> [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) ·
> [hỗ trợ và đào tạo](../06-operations-customers/support-and-training.md) ·
> [quy tắc nền tảng](../03-backend-data/platform-rules.md) · [sổ rủi ro](../06-operations-customers/risk-register.md).
> Kế hoạch theo dõi ở GitHub Project #12; MVP là GĐ0–GĐ3 cộng thông báo tối
> thiểu, đo lường tối thiểu đi cùng MVP.

## 1. Nguyên tắc thu thập

1. **Đo để ra quyết định, không đo vì đo được.** Mỗi sự kiện phải gắn với một
   câu hỏi cụ thể (phễu mục 5, sức khỏe tính năng, tỉ lệ cập nhật app). Sự
   kiện không ai dùng trong hai quý liên tiếp thì gỡ khỏi danh mục.
2. **Tối thiểu hóa dữ liệu.** Chỉ gửi thuộc tính trong danh mục cho phép
   (mục 3). Không gửi nội dung tự do người dùng nhập (nhận xét, tin nhắn,
   bài làm, ghi chú chăm sóc), không gửi họ tên, email, số điện thoại, địa
   chỉ, số tài khoản, điểm số chi tiết của từng học viên.
3. **Định danh giả danh.** Người dùng trong analytics dùng mã giả danh ổn
   định (băm một chiều kèm muối phía máy chủ), không dùng mã học viên, email
   hay số điện thoại làm khóa. Không nối dữ liệu analytics với hồ sơ học
   viên để xếp hạng/đánh giá cá nhân; đánh giá chính thức lấy từ dữ liệu
   nghiệp vụ có phân quyền.
4. **Trẻ em và phụ huynh:** học viên có thể là người chưa thành niên. Không
   thu thập hành vi chi tiết của học viên ngoài nhu cầu vận hành lớp học;
   không quảng cáo, không chia sẻ dữ liệu đo lường cho bên thứ ba vì mục
   đích tiếp thị. Khai báo thu thập dữ liệu trên store phải khớp danh mục
   này (xem [phát hành ứng dụng](../06-operations-customers/app-release-rules.md) mục 9).
5. **Minh bạch và lựa chọn:** chính sách quyền riêng tư nêu rõ loại dữ liệu
   đo lường, mục đích, thời gian lưu; nơi pháp luật/yêu cầu store đòi hỏi
   đồng ý, phải xin đồng ý trước khi bật đo lường không thiết yếu.
6. **Không đo lén qua kênh khác:** log vận hành, nhật ký kiểm toán và sự kiện
   analytics là ba hệ riêng, mục đích riêng; không dùng log kỹ thuật để suy
   ra hành vi cá nhân ngoài mục đích vận hành/bảo mật đã công bố.
7. Tên sự kiện và thuộc tính viết tiếng Anh theo quy ước mã nguồn; nhãn hiển
   thị trên bảng điều khiển có thể tiếng Việt.

## 2. Quy ước đặt tên và cấu trúc sự kiện

- Tên sự kiện: `snake_case`, dạng `<object>_<action>` ở thì quá khứ hoặc
  trạng thái hoàn thành, ví dụ `account_activated`, `assignment_submitted`.
  Không nhúng giá trị động vào tên sự kiện (không `class_123_opened`).
- Mỗi sự kiện gồm: `event_name`, `occurred_at` (UTC), `anonymous_id` hoặc
  `user_pseudonymous_id`, `session_id` (phiên dùng app, không phải phiên
  đăng nhập), thuộc tính ngữ cảnh chung (mục 3.1) và thuộc tính riêng theo
  danh mục (mục 4).
- Sự kiện nghiệp vụ quan trọng (thanh toán ghi nhận, ghi danh) phát từ máy
  chủ sau khi giao dịch thành công, không tin sự kiện client cho số liệu
  tài chính.
- Sự kiện gửi theo lô, thử lại khi mất mạng với giới hạn; mất sự kiện
  analytics không được chặn thao tác người dùng. Hàng đợi gửi tuân thủ
  [quy tắc nền tảng](../03-backend-data/platform-rules.md) mục 4 khi phát từ máy chủ.
- Thay đổi nghĩa sự kiện/thuộc tính phải đổi tên hoặc tăng phiên bản lược đồ
  (`schema_version`), không âm thầm đổi nghĩa dữ liệu lịch sử.

## 3. Thuộc tính cho phép

### 3.1. Ngữ cảnh chung (mọi sự kiện)

| Thuộc tính | Giá trị cho phép | Ghi chú |
| --- | --- | --- |
| `platform` | `web` / `desktop` / `mobile` | Bề mặt sử dụng |
| `app_version` | SemVer của app/web build | Đo tỉ lệ cập nhật, quyết định bỏ hỗ trợ bản cũ |
| `os_family` | `windows` / `macos` / `linux` / `ios` / `android` / `web` | Không gửi số hiệu thiết bị |
| `role` | Một trong 8 vai trò RBAC | Vai trò đang thao tác nếu đa vai trò |
| `center_pseudonymous_id` | Mã giả danh của trung tâm/cơ sở | Chỉ khi cần so sánh vận hành giữa cơ sở |
| `locale` | Ví dụ `vi-VN` | Ngôn ngữ giao diện |
| `schema_version` | Số nguyên | Phiên bản lược đồ sự kiện |

### 3.2. Thuộc tính riêng

Chỉ các thuộc tính liệt kê kèm từng sự kiện ở mục 4, với giá trị dạng danh
mục đóng (enum), số đếm, khoảng giá trị (bucket) hoặc cờ đúng/sai. Ví dụ
được phép: `class_format` (`offline`/`online`/`hybrid`), `payment_method`
(`vietqr`/`card`/`cash_recorded`), `result` (`success`/`failure`),
`error_code` (mã lỗi tiếng Anh ổn định), `duration_bucket`,
`item_count`. Không dùng thuộc tính văn bản tự do; trường hợp bất khả kháng
phải qua duyệt riêng và ghi vào danh mục này trước khi triển khai.

### 3.3. Cấm thu thập

- Họ tên, email, số điện thoại, địa chỉ, ngày sinh, ảnh, ghi âm, nội dung
  bài làm/nhận xét/tin nhắn/ghi chú chăm sóc.
- Điểm số, học phí, lương của cá nhân cụ thể; chỉ đo sự kiện xảy ra và
  khoảng giá trị tổng hợp khi thật cần, qua duyệt riêng.
- Vị trí chính xác, danh bạ, mã định danh quảng cáo, vân tay trình duyệt/
  thiết bị (fingerprinting).
- Mật khẩu, token, OTP, nội dung chuyển khoản, số tài khoản — kể cả trong
  thuộc tính lỗi. `error_code` chỉ là mã, không kèm thông điệp chứa dữ liệu
  người dùng.

## 4. Danh mục sự kiện

Danh mục khởi điểm theo phạm vi MVP và mở rộng dần theo giai đoạn; sự kiện
của tính năng chưa làm chỉ triển khai khi tính năng đó ra mắt. Cột "Nguồn":
C = client, S = máy chủ.

### 4.1. Tài khoản và kích hoạt

| Sự kiện | Khi nào | Thuộc tính riêng | Nguồn |
| --- | --- | --- | --- |
| `account_invited` | Gửi mã mời/OTP kích hoạt | `role`, `channel` (`sms`/`email`/`zalo`/`in_person`) | S |
| `account_activated` | Kích hoạt thành công lần đầu | `role`, `activation_method` | S |
| `login_succeeded` | Đăng nhập thành công | `role`, `auth_method` (`password`/`otp`/`sso` nếu có) | S |
| `login_failed` | Đăng nhập thất bại | `error_code` | S |
| `parent_linked` | Phụ huynh liên kết học viên thành công | — | S |
| `password_reset_completed` | Đặt lại mật khẩu xong | — | S |

### 4.2. Lớp học, lịch và điểm danh

| Sự kiện | Khi nào | Thuộc tính riêng | Nguồn |
| --- | --- | --- | --- |
| `class_created` | Tạo lớp mới | `class_format`, `subject_code` | S |
| `session_rescheduled` | Dời buổi học | `reason_category` (danh mục đóng) | S |
| `attendance_recorded` | Điểm danh một buổi hoàn tất | `class_format`, `present_count`, `absent_count`, `recorded_by_role` | S |
| `teacher_checked_in` | Giảng viên check-in ca dạy | `late_bucket` (khoảng phút muộn) | S |
| `makeup_session_scheduled` | Xếp học bù | `makeup_type` (`parallel_class`/`one_on_one`) | S |

Không gửi danh sách học viên vắng/có mặt vào analytics; số đếm đủ cho vận
hành tổng hợp, chi tiết nằm ở dữ liệu nghiệp vụ có phân quyền.

### 4.3. Học tập

| Sự kiện | Khi nào | Thuộc tính riêng | Nguồn |
| --- | --- | --- | --- |
| `lesson_started` | Bắt đầu bài học/video | `lesson_type` (`video`/`reading`/`quiz`/`assignment`) | C |
| `lesson_completed` | Hoàn thành bài học | `lesson_type`, `duration_bucket` | C |
| `assignment_submitted` | Nộp bài thành công | `submission_type` (`code`/`github`/`file`/`audio`), `on_time` | S |
| `assignment_graded` | Chấm bài xong | `turnaround_bucket` (thời gian chờ chấm) | S |
| `quiz_completed` | Hoàn thành bài kiểm tra | `question_count`, `duration_bucket` | S |
| `question_asked` | Đặt câu hỏi hỏi đáp | `context_type` (`lesson`/`class`/`general`) | S |
| `certificate_issued` | Cấp chứng chỉ | — | S |

Không gửi điểm số, nội dung bài làm hay câu hỏi; chỉ đo hành vi hoàn thành
và thời gian xử lý ở mức khoảng giá trị.

### 4.4. Ghi danh và thanh toán

| Sự kiện | Khi nào | Thuộc tính riêng | Nguồn |
| --- | --- | --- | --- |
| `course_viewed` | Xem trang khóa học công khai | `subject_code`, `is_free` | C |
| `enrollment_created` | Tạo ghi danh/đơn hàng | `enrollment_type` (`free`/`paid`/`class`), `subject_code` | S |
| `checkout_started` | Bắt đầu thanh toán | `payment_method` | C |
| `payment_recorded` | Máy chủ ghi nhận thanh toán thành công | `payment_method`, `amount_bucket` | S |
| `payment_failed` | Thanh toán thất bại/hết hạn | `payment_method`, `error_code` | S |
| `coupon_applied` | Áp mã giảm giá thành công | `discount_type` (`percent`/`fixed`) | S |

Số liệu doanh thu chính thức lấy từ hệ thống tài chính, không cộng dồn từ
analytics; `amount_bucket` chỉ phục vụ phân tích phễu.

### 4.5. Thông báo

| Sự kiện | Khi nào | Thuộc tính riêng | Nguồn |
| --- | --- | --- | --- |
| `notification_sent` | Gửi thông báo qua một kênh | `channel` (`zalo`/`sms`/`email`/`push`/`in_app`), `template_code`, `result` | S |
| `notification_opened` | Mở thông báo trong app/push | `channel`, `template_code` | C |
| `notification_opted_out` | Tắt một kênh thông báo | `channel` | S |

Không gửi nội dung thông báo hay người nhận cụ thể; `template_code` là mã
mẫu dùng chung.

### 4.6. Sản phẩm và ứng dụng

| Sự kiện | Khi nào | Thuộc tính riêng | Nguồn |
| --- | --- | --- | --- |
| `app_opened` | Mở app/web dashboard | — (ngữ cảnh chung đủ) | C |
| `feature_used` | Dùng tính năng trọng yếu theo danh mục đóng | `feature_code` | C |
| `search_performed` | Tìm kiếm toàn cục | `result_count_bucket`, `scope` | C |
| `update_prompt_shown` | Hiện nhắc/ép nâng cấp | `prompt_type` (`recommended`/`forced`), `target_version` | C |
| `update_completed` | Cập nhật xong và mở lại app | `from_version`, `to_version` | C |
| `client_error` | Lỗi client đã xử lý, hiển thị cho người dùng | `error_code`, `screen_code` | C |

`search_performed` không gửi từ khóa tìm kiếm (có thể chứa tên học viên);
chỉ gửi phạm vi và khoảng số kết quả. `screen_code`/`feature_code` là mã
trong danh mục đóng do đội sản phẩm quản lý, không phải URL chứa mã bản ghi.

## 5. Phễu chính (funnels)

| Phễu | Các bước | Câu hỏi trả lời |
| --- | --- | --- |
| Kích hoạt tài khoản | `account_invited` → `account_activated` → `login_succeeded` → việc đầu tiên theo vai trò (`lesson_started`/`attendance_recorded`/`class_created`) | Người được mời có vào được hệ thống và làm việc đầu tiên không, rơi ở bước nào |
| Ghi danh trả phí | `course_viewed` → `enrollment_created` → `checkout_started` → `payment_recorded` | Tỉ lệ chuyển đổi và điểm rơi của thanh toán VietQR |
| Hoàn thành học tập | `lesson_started` → `lesson_completed` → `assignment_submitted` → `assignment_graded` | Học viên có đi hết vòng học–nộp–nhận chấm không, chờ chấm bao lâu |
| Vận hành buổi học | `teacher_checked_in` → `attendance_recorded` → `notification_sent` (mẫu báo vắng/nhận xét) | Buổi học có được điểm danh và thông báo đúng quy trình không |
| Cập nhật ứng dụng | `update_prompt_shown` → `update_completed` | Tỉ lệ cập nhật theo nền tảng/phiên bản, thời điểm an toàn để nâng phiên bản tối thiểu |

Mỗi phễu có người phụ trách xem định kỳ và ngưỡng hành động do đội chốt khi
có dữ liệu thật; tài liệu này không đặt tỉ lệ mục tiêu bịa. Phân tích phễu
theo vai trò, nền tảng, cơ sở (mã giả danh); không phân tích tới từng học
viên/phụ huynh.

## 6. Quản trị danh mục và chất lượng dữ liệu

- Danh mục này là nguồn sự thật: thêm/đổi/gỡ sự kiện phải sửa tài liệu trước
  hoặc cùng PR triển khai, kèm câu hỏi đo lường và thuộc tính cho phép.
- Kiểm thử hợp đồng sự kiện trong CI: tên thuộc tính, kiểu giá trị, không có
  thuộc tính ngoài danh mục; sự kiện sai lược đồ bị loại và ghi log kỹ thuật
  (không ghi nội dung sự kiện chứa dữ liệu lạ vào log dài hạn).
- Môi trường phát triển/kiểm thử dùng khóa analytics riêng hoặc tắt gửi, để
  dữ liệu thử không lẫn dữ liệu thật; tài khoản mẫu đào tạo gắn cờ loại trừ.
- Thời gian lưu dữ liệu thô và dữ liệu tổng hợp do chủ dự án chốt trong chính
  sách quyền riêng tư trước khi bật đo lường thật; hết hạn thì xóa hoặc tổng
  hợp không thể truy ngược cá nhân.
- Quyền xem bảng điều khiển analytics giới hạn theo vai trò quản trị/sản
  phẩm; xuất dữ liệu thô phải qua phê duyệt và ghi nhật ký.
- Rà soát định kỳ (mỗi quý khi đã vận hành): sự kiện không dùng, thuộc tính
  thừa, khai báo store/chính sách quyền riêng tư còn khớp thực tế không.

## 7. Checklist trước khi bật đo lường thật

- [ ] Mọi sự kiện triển khai có trong danh mục mục 4, thuộc tính đúng mục 3,
      không có dữ liệu cấm mục 3.3.
- [ ] Mã giả danh người dùng/trung tâm hoạt động; không khóa nào là email,
      số điện thoại hay mã học viên.
- [ ] Chính sách quyền riêng tư và khai báo store khớp danh mục; cơ chế đồng
      ý (nếu áp dụng) hoạt động trước khi gửi sự kiện không thiết yếu.
- [ ] Kiểm thử hợp đồng sự kiện xanh trong CI; môi trường thử tách dữ liệu.
- [ ] Phễu mục 5 dựng được trên dữ liệu mẫu; người phụ trách và lịch rà soát
      đã chỉ định.
- [ ] Thời gian lưu và quyền truy cập dữ liệu analytics đã chốt bằng văn bản.
