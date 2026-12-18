# Từ Điển Thuật Ngữ (Glossary)

> **Dự án:** LMS Center Platform — hệ thống quản lý học tập, giảng viên và vận hành đào tạo đa hình thức.
> **Ngày tài liệu:** 16/12/2026. **Trạng thái:** đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); kế hoạch triển khai ở GitHub Project #12 và các issue của repo. Hệ thống đích gồm 103 tính năng và 410 hàng endpoint (406 method+path duy nhất) trong danh mục hiện tại; MVP là GĐ0–GĐ3 cộng thông báo tối thiểu.

## Mục đích và phạm vi

Tài liệu này là nguồn chuẩn duy nhất cho cách dịch thuật ngữ nghiệp vụ tiếng Việt sang tiếng Anh dùng trong code, API và cơ sở dữ liệu (CSDL). Mọi định danh (biến, hàm, type, module, file, bảng/cột, trường API, mã lỗi, quyền RBAC) và mọi comment trong code viết tiếng Anh; chuỗi hiển thị cho người dùng viết tiếng Việt qua i18n. Khi một khái niệm đã có trong từ điển này, không tự chế cách dịch khác cho cùng khái niệm ở bất kỳ bề mặt nào (backend Rust Axum/sqlx/PostgreSQL, web Nuxt 4, desktop/mobile Tauri 2).

Phạm vi: thuật ngữ nghiệp vụ đào tạo, vận hành lớp, tài chính học phí, khảo thí, vai trò người dùng và thuật ngữ kỹ thuật dùng trong tài liệu. Tài liệu này không định nghĩa lại kiến trúc hay hợp đồng API; nó chỉ chốt tên gọi và nghĩa nghiệp vụ để các tài liệu khác dùng thống nhất.

Tài liệu liên quan: [quy ước mã nguồn](../05-quality-process/conventions.md) (bảng thuật ngữ gốc ở mục 5, quy tắc đặt tên và comment), [kiến trúc hệ thống](../03-backend-data/architecture.md), [đặc tả API](../03-backend-data/api-specification.md), [quy tắc backend](../03-backend-data/backend-rules.md), [ma trận phân quyền RBAC](../04-security-privacy/rbac-permission-matrix.md), [danh mục mã lỗi API](../03-backend-data/api-error-codes.md), [quy tắc cơ sở dữ liệu](../03-backend-data/database-rules.md), [ADR-0010 kiến trúc sạch thực dụng](../adr/0010-pragmatic-clean-architecture.md).

## 1. Cách dùng từ điển

Mỗi thuật ngữ gồm: tên tiếng Việt, tên tiếng Anh chuẩn, dạng định danh gợi ý (bảng CSDL `snake_case` số nhiều, trường JSON `camelCase`, quyền `resource:action`), và định nghĩa nghiệp vụ. Quy ước suy ra định danh:

| Ngữ cảnh | Quy tắc | Ví dụ |
| --- | --- | --- |
| Bảng CSDL | `snake_case`, danh từ số nhiều | `class_sessions`, `enrollments` |
| Cột CSDL | `snake_case`; khóa ngoại `<bảng_số_ít>_id` | `student_id`, `campus_id` |
| Trường JSON API | `camelCase` | `studentId`, `reservedCreditVnd` |
| Endpoint REST | danh từ số nhiều `kebab-case` dưới `/api/v1` | `/api/v1/class-sessions` |
| Mã lỗi API | `SCREAMING_SNAKE_CASE` tiếng Anh | `ROOM_SCHEDULE_CONFLICT` |
| Quyền RBAC | `resource:action` tiếng Anh | `attendance:create`, `grades:publish` |
| Type/struct Rust, component Vue | `PascalCase` | `Enrollment`, `AttendanceTable.vue` |
| Hàm/biến Rust | `snake_case`; hàm bắt đầu bằng động từ | `create_enrollment`, `mark_attendance` |
| Hàm/biến TypeScript | `camelCase`; composable bắt đầu bằng `use` | `useAttendance`, `studentCount` |
| Tiền | số nguyên VND hoặc decimal, tên kèm đơn vị khi dễ nhầm | `amount_vnd`, `tuition_fee_vnd` |
| Thời gian | lưu UTC; hậu tố `_at` cho thời điểm, `_on` cho ngày | `enrolled_at`, `session_date` |

Lưu ý đặc biệt: từ `class` là từ khóa trong nhiều ngôn ngữ. Trong code dùng `course_class` (Rust) / `courseClass` (TypeScript) cho thực thể lớp học khi cần tránh xung đột, nhưng khóa ngoại vẫn là `class_id` và endpoint vẫn là `/api/v1/classes`. Không dùng các từ đồng nghĩa thay thế như `group`, `batch`, `cohort` cho lớp học trừ khi nghiệp vụ tách khái niệm mới và bổ sung vào từ điển này.

## 2. Vai trò người dùng (8 vai trò RBAC)

| Tiếng Việt | English / mã vai trò | Định nghĩa nghiệp vụ |
| --- | --- | --- |
| Quản trị hệ thống | Super Admin / `SUPER_ADMIN` | Quản trị toàn hệ thống: tài khoản, vai trò–quyền, cấu hình thương hiệu, nhật ký kiểm toán. Không mặc định thay thế nghiệp vụ đào tạo hằng ngày. |
| Quản lý đào tạo / giáo vụ trưởng | Academic Manager / `ACADEMIC_MANAGER` | Chịu trách nhiệm chuyên môn và chất lượng đào tạo: khóa học, lớp, lịch, đánh giá giảng viên, phê duyệt nghiệp vụ đào tạo. |
| Chuyên viên vận hành lớp | Class Coordinator / `CLASS_COORDINATOR` | Vận hành lớp và chăm sóc học viên: điểm danh hỗ trợ, ghi chú chăm sóc, chuyển lớp/bảo lưu tiếp nhận, thông báo lớp, sự cố buổi học, học liệu, báo cáo phụ huynh. |
| Giảng viên | Teacher / `TEACHER` | Giảng dạy buổi học được phân công, điểm danh, giao/chấm bài, nhận xét học viên. Giảng viên chính của lớp: lead teacher. |
| Trợ giảng | Teaching Assistant / `TA` | Hỗ trợ giảng viên trong buổi học và học tập của học viên. Phạm vi quyền chi tiết của TA là **đề xuất cần chủ dự án duyệt**, xem [ma trận RBAC](../04-security-privacy/rbac-permission-matrix.md). |
| Giám khảo | Examiner / `EXAMINER` | Chấm đồ án tốt nghiệp/bảo vệ theo hội đồng được phân công; hội đồng chấm: examination board. |
| Học viên | Student / `STUDENT` | Người học có hồ sơ học viên, ghi danh vào lớp/khóa học, nộp bài, xem lịch/điểm/học phí của chính mình. |
| Phụ huynh | Parent / `PARENT` | Người giám hộ liên kết với một hoặc nhiều học viên; chỉ xem dữ liệu của con mình theo liên kết đã xác thực. |

Phân biệt quan trọng: **tài khoản người dùng** (`user`, bảng `users`) là danh tính đăng nhập; **hồ sơ** (`student_profile`, `teacher_profile`, `parent_profile`, `examiner_profile`) là vai trò nghiệp vụ gắn với tài khoản. Một tài khoản có thể có nhiều vai trò RBAC, nhưng dữ liệu nghiệp vụ luôn truy vết qua hồ sơ tương ứng.

## 3. Đào tạo: môn, khóa, lớp, buổi học

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Lĩnh vực đào tạo | training field | `training_fields` | Nhóm lớn phân loại chương trình (ví dụ công nghệ thông tin, ngoại ngữ). |
| Môn học | subject | `subjects`, `subject_id` | Danh mục môn/lĩnh vực quản lý động (CRUD), khóa học thuộc về một môn học. |
| Khóa học | course | `courses`, `course_id` | Chương trình học có nội dung, học phí niêm yết và điều kiện hoàn thành; gồm khóa tự học trực tuyến (`SELF_PACED_ONLINE`) và khóa có giảng viên (`INSTRUCTOR_LED`). |
| Chương | chapter / module | `modules` | Nhóm bài giảng trong khóa học theo thứ tự. Trong CSDL hiện thiết kế là `modules`; hiển thị tiếng Việt là "chương". |
| Bài giảng | lesson | `lessons` | Đơn vị nội dung nhỏ nhất: video, tài liệu, nội dung tóm tắt; có thể khóa mở tuần tự theo tiến độ. |
| Học kỳ / kỳ học | term | `terms` | Khoảng thời gian đào tạo theo kế hoạch của trung tâm. |
| Lớp học | class | `classes`, `class_id`, `course_class` | Một đợt mở khóa học cụ thể: có giảng viên chính, trợ giảng tùy chọn, chuyên viên vận hành, lịch lặp, sĩ số tối đa, hình thức offline/online/hybrid và trạng thái. Lớp không đồng nghĩa khóa học. |
| Buổi học / ca học | session | `class_sessions`, `session_id` | Một lần học cụ thể của lớp vào ngày/giờ xác định, có giảng viên phụ trách, phòng/link học, chủ đề và trạng thái. Ca dạy của giảng viên: teaching session. |
| Lịch học | schedule | `schedule_rule` | Quy tắc lặp tạo buổi học (thứ, giờ bắt đầu/kết thúc); quy tắc lặp: recurrence rule. Buổi học sinh ra từ lịch vẫn sửa lẻ được (dời lịch, đổi phòng, dạy thay). |
| Sĩ số | class size | `max_students`, `enrollment_count` | Số học viên tối đa của lớp và số đã ghi danh; ghế còn trống: available seat. |
| Hình thức học | class type | `class_type` | `OFFLINE` (tại cơ sở), `ONLINE_VIRTUAL` (trực tuyến), `HYBRID` (kết hợp). |
| Học bù | make-up session | `makeup_sessions` | Buổi học thay thế cho buổi học viên đã vắng, theo hình thức ghép lớp song song hoặc kèm 1-1; dạy bù: make-up teaching. |
| Dạy thay | substitute teaching | `substitute_requests` | Giảng viên khác dạy thay buổi đã phân công; yêu cầu dạy thay: substitute request, cần ghi nhận người dạy thực tế để chấm công/lương. |
| Lịch rảnh | availability | `teacher_availability` | Khung giờ giảng viên/trợ giảng có thể nhận lớp hoặc dạy thay. |
| Sự cố buổi học | session incident | `session_incidents` | Vấn đề phát sinh trong buổi (thiết bị, phòng, kết nối, kỷ luật) do vận hành ghi nhận để xử lý và truy vết. |
| Đánh giá buổi học | session evaluation / session feedback | `session_feedbacks` | Học viên đánh giá giảng viên/trợ giảng và mức hiểu bài sau từng buổi; mặc định ẩn danh với giảng viên. |
| Khoang lái lớp học | live class cockpit | `cockpit` | Màn hình điều hành trực tiếp một buổi học cho giảng viên/vận hành: sĩ số, điểm danh, bình chọn nhanh, bảng trắng, thông báo. |
| Bảng trắng | whiteboard | `class_whiteboards` | Bảng vẽ số dùng trong buổi học trực tuyến/hybrid, lưu theo buổi học. |
| Bình chọn nhanh | quick poll | `quick_polls`, `poll_votes` | Câu hỏi trắc nghiệm tức thời trong buổi học để kiểm tra hiểu bài. |

Trạng thái lớp học (`class_status`): `UPCOMING` (sắp mở), `ACTIVE` (đang học), `COMPLETED` (đã kết thúc), `CANCELLED` (đã hủy). Trạng thái buổi học (`session_status`): `SCHEDULED` (đã xếp lịch), `RESCHEDULED` (đã dời lịch), `IN_PROGRESS` (đang diễn ra), `COMPLETED` (đã hoàn thành), `CANCELLED` (đã hủy). Không dùng lẫn hai bộ trạng thái này.

## 4. Ghi danh, bảo lưu, chuyển lớp

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Ghi danh | enrollment | `enrollments`, `enrollment_id` | Quan hệ học viên tham gia một lớp (hoặc khóa tự học) với thời điểm ghi danh và trạng thái. Ghi danh là bản ghi nghiệp vụ, không chỉ là "đã đăng ký tài khoản". |
| Đăng ký học ngay | one-click enroll | `enroll` | Học viên tự ghi danh khóa miễn phí hoặc khóa đã đủ điều kiện trong một thao tác. |
| Bảo lưu | deferral | `deferrals` / yêu cầu qua `class_transfers` | Học viên tạm dừng học theo phê duyệt, giữ lại quyền học tiếp và phần học phí tương ứng chưa học trong thời hạn quy định của trung tâm. |
| Học phí bảo lưu | reserved credit | `reserved_credit_vnd` | Phần học phí đã đóng tương ứng số buổi chưa học được giữ lại khi bảo lưu; tính theo tỷ lệ buổi đã học và làm tròn xuống VND nguyên để không giữ quá số đã đóng. |
| Chuyển lớp | class transfer | `class_transfers` | Chuyển ghi danh của học viên từ lớp hiện tại sang lớp khác cùng khóa hoặc khóa tương đương theo phê duyệt; phải xử lý chênh lệch học phí và sĩ số lớp đích. |
| Thôi học / bỏ học | drop out | `DROPPED` | Học viên ngừng học không theo diện bảo lưu; nguy cơ bỏ học: churn risk. |
| Hoàn thành khóa | course completion | `COMPLETED` | Học viên đáp ứng điều kiện hoàn thành (chuyên cần, điểm, đồ án tùy khóa) và đủ điều kiện cấp chứng chỉ nếu khóa có chứng chỉ. |
| Hồ sơ chăm sóc học viên | student care log | `student_care_logs` | Nhật ký vận hành chăm sóc: liên hệ phụ huynh/học viên, lý do vắng, cam kết, theo dõi nguy cơ bỏ học. |
| Sổ tay sư phạm | pedagogical notes | `student_pedagogical_notes` | Ghi chú chuyên môn của giảng viên về học viên trong lớp, phục vụ giảng dạy; khác ghi chú chăm sóc của vận hành. |
| Sổ liên lạc điện tử | parent digest | `parent_digests` | Báo cáo tóm tắt buổi học/tiến độ gửi phụ huynh; nhận xét gửi phụ huynh: coordinator note. |
| Hợp đồng đào tạo | training contract | `contracts` | Thỏa thuận đào tạo giữa trung tâm và học viên/phụ huynh gắn với khóa học, lưu bản PDF đã ký. |
| Học liệu | learning material | `materials`, `student_materials` | Tài liệu học tập và vật phẩm cấp phát (giáo trình, đồng phục...); giáo trình: textbook/curriculum. Việc cấp phát có xác nhận bàn giao riêng. |

Trạng thái ghi danh (`enrollment_status`): `STUDYING` (đang học), `DEFERRED` (đang bảo lưu — đề xuất bổ sung khi triển khai bảo lưu), `DROPPED` (đã thôi học), `COMPLETED` (đã hoàn thành). Câu hỏi mở: thời hạn bảo lưu tối đa, số lần bảo lưu và chính sách hoàn/chuyển học phí khi thôi học chưa chốt trong tài liệu hiện có; không tự suy diễn thành quy tắc code trước khi chủ dự án quyết định.

## 5. Điểm danh và chấm công

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Điểm danh học viên | student attendance | `student_attendance` | Ghi nhận hiện diện của từng học viên trong một buổi học; duy nhất theo cặp (buổi học, học viên). |
| Có mặt tại lớp | present offline | `PRESENT_OFFLINE` | Học viên có mặt trực tiếp tại phòng học. |
| Có mặt trực tuyến | present online | `PRESENT_ONLINE` | Học viên tham gia buổi trực tuyến/hybrid từ xa. |
| Đi muộn | late | `LATE`, `late_minutes` | Đến sau giờ bắt đầu; ghi số phút muộn. Ngưỡng tính muộn theo cấu hình lớp/trung tâm. |
| Vắng mặt | absent | `ABSENT` | Không tham gia buổi học; phân biệt vắng có phép (`is_excused = true`) và vắng không phép. |
| Ghi chú điểm danh | attendance note | `teacher_note`, `coordinator_note` | Ghi chú của giảng viên và ghi chú chăm sóc của vận hành là hai trường riêng, không ghi đè nhau. |
| Chấm công giảng viên | teacher attendance / timesheet | `teacher_attendance` | Ghi nhận check-in/check-out ca dạy, thời lượng thực dạy và trạng thái đúng giờ/muộn/vắng/dạy thay; là căn cứ tính thù lao. |
| Cảnh báo sĩ số | attendance alert | `attendance_alert_sent_at` | Thông báo tự động sau khi buổi học bắt đầu (thiết kế hiện tại: 15 phút) về sĩ số vắng/đủ gửi vận hành/phụ huynh theo cấu hình. |
| Cảnh báo giảng viên muộn | teacher late alert | `teacher_late_alert` | Cảnh báo khi giảng viên chưa check-in sau mốc cấu hình (thiết kế hiện tại: 10 phút) để vận hành can thiệp. |
| Điểm danh QR | QR check-in | `qr_check_in` | Học viên/giảng viên quét mã QR của buổi học để ghi nhận hiện diện; mã phải gắn buổi học và hết hạn để chống điểm danh hộ. |

## 6. Học phí, công nợ và thanh toán

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Học phí | tuition | `tuition_fee_vnd` | Số tiền phải đóng cho khóa/lớp; phí khóa học: tuition fee. |
| Hóa đơn học phí | tuition invoice | `tuition_invoices`, `invoice_code` | Chứng từ phải thu của một học viên cho lớp/khóa, gồm số gốc, giảm giá, số thực thu, đã đóng, hạn đóng và trạng thái. |
| Đơn hàng | order | `orders` | Yêu cầu mua khóa học trước khi thanh toán; một đơn có thể sinh hóa đơn/giao dịch tương ứng. |
| Công nợ học phí | tuition debt / outstanding balance | `outstanding_amount_vnd` | Phần học phí đã đến hạn hoặc đã phát sinh mà học viên chưa đóng đủ: số thực thu trừ số đã đóng. Công nợ là số suy ra từ hóa đơn/giao dịch, không nhập tay độc lập. |
| Quá hạn | overdue | `OVERDUE`, `due_date` | Hóa đơn chưa đóng đủ sau hạn đóng; là trạng thái/truy vấn theo ngày, cần quy tắc nhắc nợ riêng. |
| Thanh toán | payment | `payment_transactions` | Giao dịch tiền vào thực tế gắn với hóa đơn: số tiền, phương thức, mã tham chiếu ngân hàng, thời điểm, người ghi nhận. |
| Đóng một phần | partially paid | `PARTIALLY_PAID`, `paid_amount_vnd` | Đã đóng một phần số thực thu nhưng chưa đủ. |
| Giảm giá / mã khuyến mãi | discount / coupon | `discounts`, `discount_code` | Ưu đãi theo phần trăm hoặc số tiền cố định, có điều kiện đơn tối thiểu, giới hạn lượt dùng và thời hạn. |
| Đối soát | reconciliation | `reconciliation` | Đối chiếu giao dịch ngân hàng/webhook với hóa đơn/đơn để xử lý giao dịch treo, sai nội dung hoặc trùng lặp. |
| Hoàn tiền | refund | `refunds` | Trả lại tiền đã thu theo phê duyệt; là giao dịch riêng, không sửa/xóa giao dịch gốc. Chính sách hoàn tiền chưa chốt, xem câu hỏi mở. |
| Biên lai | receipt | `receipt_pdf_url` | Chứng từ xác nhận đã thu tiền gửi học viên/phụ huynh. |
| Khóa chống trùng | idempotency key | `Idempotency-Key` | Khóa client/webhook gửi kèm để thao tác gửi lại không tạo hai đơn, hai giao dịch hay ghi danh hai lần. |

Trạng thái hóa đơn (`invoice_status`): `PENDING` (chờ đóng), `PARTIALLY_PAID` (đóng một phần), `PAID` (đã đóng đủ), `OVERDUE` (quá hạn). Tiền lưu số nguyên VND hoặc decimal cố định, không dùng float; hiển thị định dạng locale ở client.

## 7. Cơ sở, phòng học và lịch trùng

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Trung tâm | center / tenant | `centers`, `center_id` | Đơn vị đào tạo độc lập trong hệ thống đa trung tâm (ADR-0011); dữ liệu nghiệp vụ thuộc một trung tâm và cách ly với trung tâm khác. MVP vận hành 1 trung tâm. |
| Cơ sở / chi nhánh | campus | `campuses`, `campus_id`, `campus_code` | Địa điểm đào tạo của một trung tâm có địa chỉ và liên hệ riêng; phòng học thuộc về một cơ sở, cơ sở thuộc về một trung tâm. |
| Phòng học | classroom / room | `rooms`, `room_id` | Phòng vật lý thuộc cơ sở, có mã phòng, sức chứa, loại phòng và tiện ích. Trong CSDL thiết kế là `rooms`; thuật ngữ hiển thị là "phòng học". |
| Sức chứa phòng | room capacity | `capacity` | Số học viên tối đa phòng chứa được; xếp lớp vượt sức chứa phải cảnh báo/chặn theo quy tắc vận hành. |
| Trùng lịch phòng | room schedule conflict | `ROOM_SCHEDULE_CONFLICT` | Hai buổi học dùng cùng phòng trong khoảng thời gian giao nhau. Đây là xung đột phải chặn khi xếp/dời lịch, trừ ngoại lệ được phê duyệt rõ ràng. |
| Trùng lịch giảng viên | teacher schedule conflict | `TEACHER_SCHEDULE_CONFLICT` | Một giảng viên/trợ giảng bị xếp hai buổi giao nhau về thời gian. |
| Trùng lịch học viên | student schedule conflict | `STUDENT_SCHEDULE_CONFLICT` | Học viên có hai buổi học giao nhau do ghi danh nhiều lớp hoặc học bù. |
| Link học trực tuyến | meeting URL | `meet_url`, `meeting_platform` | Liên kết Google Meet/Zoom/MS Teams/Jitsi của lớp hoặc của riêng buổi học khi đổi lịch/phòng. |

## 8. Học tập, bài tập, điểm và khảo thí

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Bài tập | assignment | `assignments` | Nhiệm vụ học tập giao cho lớp có hạn nộp, thang điểm và hình thức nộp; bài tập về nhà: homework. |
| Ngân hàng bài tập | assignment bank | `assignment_banks` | Kho bài tập tái sử dụng của giảng viên theo môn học. |
| Bài nộp | submission | `submissions` | Sản phẩm học viên nộp cho một bài tập (code, repo, file, audio, bài viết); duy nhất theo cặp (bài tập, học viên) trừ khi cho phép nộp lại có phiên bản. |
| Chấm điểm | grading | `grade_feedbacks` | Giảng viên/trợ giảng chấm bài nộp theo tiêu chí và nhận xét; tiêu chí chấm: rubric. |
| Sổ điểm | gradebook | `gradebook_configs` | Tổng hợp điểm theo trọng số cấu hình của khóa (chuyên cần, bài tập, giữa kỳ, đồ án/cuối kỳ); tổng trọng số bằng 100%. |
| Tiến độ học | lesson progress | `lesson_progress` | Mức xem/hoàn thành bài giảng của học viên; video tự học có kiểm soát chống tua (heartbeat, mốc xem xa nhất). |
| Hỏi đáp bài học | lesson discussion | `lesson_discussions` | Câu hỏi/phản hồi gắn bài học và mốc thời gian video; câu trả lời đã xác thực: verified answer. |
| Hộp thư hỏi đáp | question inbox | `inbox` | Hàng đợi câu hỏi học viên cần giảng viên/trợ giảng giải đáp, có thể ủy quyền cho trợ giảng. |
| Ngân hàng câu hỏi | question bank | `question_banks`, `questions` | Kho câu hỏi trắc nghiệm theo môn để sinh đề. |
| Đề thi / bài kiểm tra | quiz / exam | `quizzes` | Bài kiểm tra sinh từ ngân hàng câu hỏi hoặc soạn riêng; lượt làm bài: attempt (`quiz_attempts`), đáp án từng câu: `quiz_answers`. |
| Đồ án tốt nghiệp | capstone project | `capstone_projects` | Sản phẩm cuối khóa của học viên/nhóm; bảo vệ đồ án: capstone defense. |
| Phiếu chấm đồ án | capstone evaluation | `capstone_evaluations` | Điểm và nhận xét của từng giám khảo theo tiêu chí; mỗi giám khảo một phiếu chính thức cho một đồ án. |
| Chứng chỉ | certificate | `certificates`, `certificate_code` | Chứng nhận hoàn thành có mã và trang xác minh công khai; xác minh chứng chỉ: certificate verification. |
| Trợ lý chấm AI | AI review | `ai_code_reviews` | Gợi ý nhận xét tự động cho bài nộp; là gợi ý, giảng viên duyệt trước khi thành điểm/nhận xét chính thức. |
| Nhận xét thoại | voice feedback / voice note | `voice_feedback` | Audio nhận xét của giảng viên gửi học viên sau khi chấm bài/buổi học. |

## 9. Nhân sự giảng dạy và lương

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Bậc lương | salary grade | `salary_grades` | Định mức thù lao giờ dạy theo cấp bậc giảng viên/trợ giảng, hệ số ca tối/cuối tuần và thưởng KPI. |
| Thù lao ca dạy | session pay | `session_salary_vnd` | Tiền cho một ca dạy tính từ phút dạy thực tế và đơn giá áp dụng. |
| Bảng lương | payroll | `teacher_payrolls`, `payroll_period` | Tổng hợp thù lao một kỳ lương của giảng viên: giờ dạy, lương cơ bản, thưởng, phạt muộn, phụ cấp, thực lĩnh và trạng thái duyệt/chi trả. |
| Phiếu lương | payslip | `payslip_pdf_url` | Bản PDF chi tiết lương gửi giảng viên sau phê duyệt. |
| Đánh giá giảng viên | teacher evaluation | `teacher_evaluations` | Đánh giá định kỳ của quản lý đào tạo hoặc khảo sát học viên về chất lượng giảng dạy. |
| Chỉ số hiệu quả | KPI | `kpi_rating` | Điểm đánh giá trung bình dùng cho thưởng/xếp hạng; ngưỡng thưởng theo cấu hình bậc lương. |

## 10. Thông báo và vận hành hệ thống

| Tiếng Việt | English | Định danh gợi ý | Định nghĩa nghiệp vụ |
| --- | --- | --- | --- |
| Thông báo | notification | `notifications`, `notification_logs` | Tin gửi người dùng qua ứng dụng, push, email, SMS hoặc Zalo; có mẫu, kênh, trạng thái gửi/giao/thất bại. |
| Mẫu thông báo | notification template | `notification_templates`, `template_code` | Nội dung mẫu có placeholder, quản lý tập trung, không hard-code rải rác trong code nghiệp vụ. |
| Thông báo khẩn cả lớp | class broadcast | `broadcast` | Vận hành phát thông báo khẩn tới toàn bộ lớp trong một buổi/sự kiện. |
| Nhật ký kiểm toán | audit log | `system_audit_logs` | Bản ghi ai làm gì với tài nguyên nào, trước/sau thay đổi, IP/thiết bị; phục vụ bảo mật và truy vết, không sửa/xóa tùy tiện. |
| Trường kiểm toán | audit fields | `created_at/by`, `updated_at/by`, `deleted_at/by` | Sáu trường bắt buộc trên bảng nghiệp vụ theo ADR-0005; chi tiết ở [quy tắc CSDL](../03-backend-data/database-rules.md). |
| Xóa mềm | soft delete | `deleted_at`, `deleted_by` | Đánh dấu bản ghi đã xóa thay vì xóa vật lý; truy vấn nghiệp vụ mặc định lọc bản ghi chưa xóa mềm. |
| Cấu hình thương hiệu | website settings / whitelabel | `website_settings` | Tên trung tâm, logo, màu sắc, liên hệ, SEO hiển thị trên web; chỉ quản trị hệ thống sửa. |
| Radar nguy cơ bỏ học | churn-risk radar | `churn_risk` | Cảnh báo học viên có dấu hiệu thôi học từ vắng, điểm, tương tác và công nợ để vận hành chăm sóc. |
| Chỉ số điều hành | KPI dashboard | `analytics/kpis` | Báo cáo tổng hợp vận hành/đào tạo/tài chính cho quản lý. |

## 11. Thuật ngữ kỹ thuật dùng trong tài liệu

| Tiếng Việt | English | Nghĩa trong dự án |
| --- | --- | --- |
| Kiến trúc một khối mô-đun | modular monolith | Một backend Rust duy nhất chia module theo domain, một CSDL PostgreSQL; chỉ tách dịch vụ khi có bằng chứng tải/nhu cầu triển khai độc lập. |
| Kiến trúc sạch thực dụng | pragmatic Clean Architecture | Phân tầng handler → service → repository theo ADR-0010, không ép interface/trait khi chưa có nhu cầu thay thế thật. |
| Lát cắt dọc | vertical slice | Mỗi domain gồm đủ route/handler/service/repository/model/error/test của chính nó. |
| Phân quyền theo vai trò | RBAC (role-based access control) | Quyền dạng `resource:action` gán cho vai trò, cộng kiểm tra phạm vi dữ liệu ở service. |
| Phạm vi dữ liệu | data scope | Giới hạn bản ghi một người được thấy/sửa (lớp phụ trách, cơ sở, con của phụ huynh, chính mình); chống truy cập chéo qua id (IDOR). |
| Mã lỗi | error code | Chuỗi tiếng Anh ổn định để client ánh xạ sang thông điệp tiếng Việt; danh mục ở [api-error-codes.md](../03-backend-data/api-error-codes.md). |
| Phong bì phản hồi | response envelope | Cấu trúc JSON thống nhất gồm `data`, `meta` phân trang và `error`. |
| Phân trang | pagination | `page` từ 1, `perPage` mặc định 20 (chọn 20/50/100, tối đa 100), khớp mặc định bảng dữ liệu 20 dòng/trang. |
| Giao dịch CSDL | transaction | Nhóm thao tác ghi thành công hoặc thất bại cùng nhau, bao trọn một use case. |
| Khóa lạc quan | optimistic locking | Cột `version` phát hiện hai người sửa cùng bản ghi; xung đột trả 409 để tải lại. |
| Hộp thư gửi đi | outbox | Ghi sự kiện cần gửi ra ngoài cùng transaction với dữ liệu, worker gửi sau để không mất thông báo. |
| Di trú CSDL | migration | File SQL sqlx đánh số tăng dần thay đổi schema/dữ liệu; không sửa migration đã phát hành. |
| Dữ liệu mẫu ban đầu | seed data | Dữ liệu nền tạo khi khởi tạo (vai trò, quyền, mẫu thông báo); khác dữ liệu thử nghiệm cho test. |
| Phiên đăng nhập | session (auth) | Phiên/thiết bị đăng nhập của tài khoản, thu hồi được. Không nhầm với buổi học (`class_session`); trong API xác thực dùng `/auth/sessions`. |
| Mã truy vết yêu cầu | request ID / trace ID | Định danh xuyên suốt log/metric/trace của một yêu cầu HTTP. |

## 12. Viết tắt được phép

Chỉ dùng viết tắt thông dụng và đã định nghĩa lần đầu trong tài liệu/code comment: API, RBAC, JWT, OTP, QR, KPI, SLA (nếu dùng), CSDL (chỉ trong tài liệu tiếng Việt; code dùng `database`/`db` theo ngữ cảnh), MVP, ADR. Trong định danh code tránh viết tắt tự chế; các viết tắt `id`, `url`, `cfg`, `ctx` được phép theo [conventions.md](../05-quality-process/conventions.md).

## 13. Câu hỏi mở cần chủ dự án chốt

- Thời hạn và số lần bảo lưu tối đa; học phí bảo lưu hết hạn xử lý thế nào; chính sách hoàn tiền khi thôi học/chuyển lớp chênh lệch.
- Ngưỡng đi muộn, vắng có phép và điều kiện học bù (số buổi bù tối đa, thời hạn đăng ký bù).
- Quyền trợ giảng (TA) ngoài ba quyền đã chốt (điểm danh thay giáo viên, chấm bài, xem điểm trong lớp phụ trách — ADR-0011) vẫn là đề xuất trong ma trận RBAC.
- Học viên chưa đủ tuổi: phụ huynh là người ký hợp đồng/đóng học phí thay trong mọi trường hợp hay có ngoại lệ.
- Thuật ngữ hiển thị cho "chương" (`modules`) và "phòng học" (`rooms`): giữ tên bảng hiện thiết kế hay đổi trước khi code để khớp hiển thị.

## Checklist khi thêm thuật ngữ mới

- [ ] Đã tra từ điển này và [conventions.md](../05-quality-process/conventions.md) mục 5, khẳng định chưa có thuật ngữ tương đương.
- [ ] Tên tiếng Anh, định danh CSDL/API/RBAC và định nghĩa nghiệp vụ bổ sung vào file này trong cùng PR giới thiệu thuật ngữ.
- [ ] Chuỗi hiển thị tiếng Việt đưa vào i18n với khóa tiếng Anh, không hard-code trong component.
- [ ] Trạng thái/mã lỗi/quyền mới (nếu có) cập nhật đồng thời vào ma trận RBAC và danh mục mã lỗi.


## Đề xuất chính sách hoàn tiền và bảo lưu (đã chốt ADR-0012, 16/12/2026)

- Hoàn tiền: trước khai giảng hoàn 100% học phí chưa học; đã học một phần
  hoàn theo buổi chưa học trừ phí hành chính cấu hình theo trung tâm; giao
  dịch hoàn là giao dịch riêng, cần phê duyệt hai người (tạo và duyệt khác nhau).
- Bảo lưu: tối đa 2 lần/khoá, mỗi lần tối đa 3 tháng, học phí bảo lưu chuyển
  sang lớp/khoá sau trong thời hạn; quá hạn coi như thôi học theo chính sách trung tâm.
- Chuyển lớp: chênh lệch học phí thu thêm hoặc ghi công nợ/hoàn theo quy tắc trên.
- Mọi ngoại lệ ngoài chính sách cần phê duyệt và ghi audit log kèm lý do.
