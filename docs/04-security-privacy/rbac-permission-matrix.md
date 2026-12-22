# Ma Trận Phân Quyền RBAC (RBAC Permission Matrix)

> **Dự án:** LMS Center Platform. **Ngày tài liệu:** 16/12/2026.
> **Trạng thái:** đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); kế hoạch ở GitHub Project #12/issues. Hệ thống đích: 103 tính năng, 410 hàng endpoint (406 method+path duy nhất) trong danh mục hiện tại, MVP GĐ0–GĐ3 + thông báo tối thiểu, backend Rust Axum/sqlx/PostgreSQL modular monolith theo ADR-0010, web Nuxt 4 và desktop/mobile Tauri 2 dùng chung API `/api/v1`.

## Mục đích và phạm vi

Tài liệu này chốt ma trận **resource × action × 8 vai trò × phạm vi dữ liệu** để triển khai Dynamic RBAC (ADR-0002) nhất quán ở backend, giao diện và kiểm thử. Quyền có dạng `resource:action` tiếng Anh. Ma trận là thiết kế đích: endpoint/tính năng ngoài MVP chỉ mở quyền khi giai đoạn tương ứng triển khai, không cấp quyền trước cho chức năng chưa tồn tại.

> **Quyền TA đã chốt một phần (ADR-0011, 16/12/2026):** TA được **điểm danh
> thay giáo viên, chấm bài và xem điểm** trong phạm vi lớp được phân công phụ
> trách — ba quyền này trong ma trận bỏ dấu `*` và được seed khi triển khai.
> **Mọi quyền TA còn lại (ô có dấu `*`) vẫn là ĐỀ XUẤT cần chủ dự án duyệt**,
> không tự mở rộng từ quyết định trên và không seed trước khi được phê duyệt
> bằng văn bản/issue.

Tài liệu liên quan: [ADR-0011 quyết định sản phẩm/tích hợp](../adr/0011-product-and-integration-decisions.md), [từ điển thuật ngữ](../01-product/glossary.md), [đặc tả API](../03-backend-data/api-specification.md), [kiến trúc hệ thống](../03-backend-data/architecture.md), [quy tắc backend](../03-backend-data/backend-rules.md), [quy ước mã nguồn](../05-quality-process/conventions.md), [danh mục mã lỗi API](../03-backend-data/api-error-codes.md), [quy tắc cơ sở dữ liệu](../03-backend-data/database-rules.md), [ADR-0002 Dynamic RBAC 8 vai trò](../adr/0002-dynamic-rbac-8-roles.md).

## 1. Tám vai trò

| Mã vai trò | Tên tiếng Việt | Phạm vi mặc định |
| --- | --- | --- |
| `SUPER_ADMIN` | Quản trị hệ thống | Toàn hệ thống về tài khoản, vai trò, cấu hình, kiểm toán. Không mặc định thực hiện nghiệp vụ đào tạo/tài chính thay vai trò chuyên môn; thao tác nhạy cảm vẫn ghi nhật ký kiểm toán. |
| `ACADEMIC_MANAGER` | Quản lý đào tạo / giáo vụ trưởng | Toàn bộ dữ liệu đào tạo của trung tâm (mọi cơ sở) trừ quản trị hệ thống và phê duyệt lương nếu chưa được giao. |
| `CLASS_COORDINATOR` | Chuyên viên vận hành lớp | Lớp/cơ sở được phân công phụ trách; nếu trung tâm chưa chia cơ sở thì phạm vi là các lớp được gán. |
| `TEACHER` | Giảng viên | Lớp/buổi học mình là giảng viên chính hoặc được phân công dạy (kể cả dạy thay trong thời gian hiệu lực). |
| `TA` | Trợ giảng | Lớp/buổi học mình được gán hỗ trợ, trong thời gian hiệu lực phân công. Đã chốt (ADR-0011): điểm danh thay giáo viên, chấm bài, xem điểm trong lớp phụ trách; quyền còn lại đã chốt ADR-0012. |
| `EXAMINER` | Giám khảo | Đồ án/bài chấm được hội đồng phân công cho mình, trong kỳ chấm còn hiệu lực. |
| `STUDENT` | Học viên | Dữ liệu của chính mình và nội dung lớp/khóa mình đang ghi danh. |
| `PARENT` | Phụ huynh | Dữ liệu của học viên đã liên kết xác thực với mình; chỉ đọc trừ khi ghi rõ. |

Một tài khoản có thể mang nhiều vai trò; quyền hiệu lực là hợp của các vai trò nhưng **phạm vi dữ liệu tính riêng theo từng vai trò**, không cộng dồn phạm vi chéo (ví dụ vừa là giảng viên vừa là phụ huynh thì xem điểm con mình theo phạm vi phụ huynh, xem lớp dạy theo phạm vi giảng viên). Thu hồi vai trò/phân công phải có hiệu lực ngay với yêu cầu tiếp theo, không chờ token hết hạn đối với thao tác nhạy cảm (mục 5).

## 2. Ký hiệu và phạm vi dữ liệu

| Ký hiệu | Nghĩa |
| --- | --- |
| ● | Được phép trong phạm vi ghi ở cột "Phạm vi dữ liệu". |
| ◐ | Được phép có điều kiện bổ sung ghi ở cột phạm vi/ghi chú (trạng thái, thời gian, phê duyệt, chỉ đọc một phần trường). |
| — | Không được phép. |
| ●\* / ◐\* | **Đề xuất cho TA, cần chủ dự án duyệt** trước khi cấp. Ô TA không dấu `*` là quyền đã chốt theo ADR-0011. |

Mọi phạm vi dưới đây nằm trong một trung tâm (`center_id`, ADR-0011): không vai trò nào truy cập dữ liệu trung tâm khác trừ quản trị toàn hệ thống khi thương mại hoá. Mã phạm vi dùng trong cột cuối: **ALL** = toàn trung tâm; **CAMPUS** = cơ sở được phân công; **CLASS** = lớp phụ trách/được gán; **SESSION** = buổi học được phân công; **OWN** = dữ liệu của chính mình; **CHILD** = học viên đã liên kết với phụ huynh; **ASSIGNED** = đối tượng được phân công chấm/xử lý; **PUBLIC** = công khai không cần đăng nhập. Phạm vi luôn kiểm tra ở backend theo từng bản ghi, không chỉ ẩn nút ở giao diện.

Quy tắc trả lỗi: chưa đăng nhập/token không hợp lệ → 401; đã đăng nhập nhưng vai trò không có quyền với chức năng → 403 `PERMISSION_DENIED`; bản ghi tồn tại nhưng ngoài phạm vi dữ liệu → 404 với mã `*_NOT_FOUND` tương ứng để không lộ sự tồn tại của dữ liệu người khác. Chi tiết ở [api-error-codes.md](../03-backend-data/api-error-codes.md).

## 3. Ma trận quyền

### 3.1 Tài khoản, vai trò và hệ thống

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `auth:login`, `auth:refresh`, `auth:logout` | ● | ● | ● | ● | ●\* | ● | ● | ● | OWN; phiên/thiết bị của chính mình |
| `profile:read`, `profile:update` | ● | ● | ● | ● | ●\* | ● | ● | ● | OWN; không tự sửa vai trò/trạng thái/mã học viên |
| `profile:change-password` | ● | ● | ● | ● | ●\* | ● | ● | ● | OWN; yêu cầu mật khẩu hiện tại hoặc mã xác thực |
| `users:read` | ● | ◐ | ◐ | — | — | — | — | — | ALL với SUPER_ADMIN; AM/CC chỉ trường cần cho nghiệp vụ trong CAMPUS/CLASS, không xem băm mật khẩu/token |
| `users:create`, `users:invite` | ● | ◐ | ◐ | — | — | — | — | — | AM/CC chỉ tạo học viên/phụ huynh trong phạm vi được giao, không tạo nhân sự quản trị |
| `users:bulk-import` | ● | ◐ | ◐ | — | — | — | — | — | Như `users:create`; báo lỗi từng dòng, chống trùng email/SĐT, ghi kiểm toán |
| `users:update-status` (khóa/mở) | ● | — | — | — | — | — | — | — | ALL; khóa tài khoản thu hồi phiên |
| `users:reset-password` (admin) | ● | — | — | — | — | — | — | — | ALL; buộc đổi mật khẩu lần đăng nhập sau |
| `roles:read`, `permissions:read` | ● | ◐ | — | — | — | — | — | — | AM chỉ đọc để phối hợp phân công |
| `roles:assign`, `permissions:assign` | ● | — | — | — | — | — | — | — | ALL; cấm tự nâng quyền cho chính mình ngoài quy trình phê duyệt, ghi kiểm toán |
| `parents:link-student` | ● | ● | ◐ | — | — | — | — | — | CC trong CLASS/CAMPUS; liên kết phải có xác thực quan hệ |
| `website-settings:read` | ● | ● | ● | ● | ●\* | ● | ● | ● | PUBLIC cho phần hiển thị công khai |
| `website-settings:update` | ● | — | — | — | — | — | — | — | ALL |
| `audit-logs:read` | ● | ◐ | — | — | — | — | — | — | AM chỉ nhật ký đào tạo thuộc phạm vi, không xem dữ liệu nhạy cảm đã che |
| `analytics:read` | ● | ● | ◐ | ◐ | — | — | — | — | AM: ALL; CC: CAMPUS/CLASS; TEACHER: lớp mình dạy, không xem tài chính toàn trung tâm |
| `operating-costs:read`, `operating-costs:record` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; sổ chi phí vận hành + ngân sách tháng theo nhóm (tính năng 89, migration `0070_operating_costs`), tài chính trung tâm nên CC/TEACHER không cấp, PLATFORM_ADMIN không cấp (dữ liệu tenant); giả định chờ chủ dự án chốt |
| `class-profit:read` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; báo cáo quản trị & lợi nhuận theo lớp theo tháng (tính năng 48, migration `0081_class_profit_report`) chứa doanh thu + chi phí lương theo lớp nên theo cổng tài chính chi phí vận hành: CC/TEACHER không cấp, PLATFORM_ADMIN không cấp (dữ liệu tenant); giả định chờ chủ dự án chốt |
| `product-analytics:record` | ● | ● | ● | ◐ | ◐ | ◐ | ◐ | ◐ | OWN; gửi sự kiện sử dụng của chính mình theo danh mục đóng, vai trò trên sự kiện phải là vai của chính người gọi, máy chủ đóng dấu mã giả danh (tính năng 88, migration `0083_product_analytics_events`); giả định chờ chủ dự án chốt |
| `product-analytics:read` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; danh mục sự kiện, tổng hợp sử dụng và phễu phía client, chỉ số liệu tổng hợp, không đọc từng sự kiện/mã giả danh (tính năng 88); giả định chờ chủ dự án chốt |
| `trash:read/restore` | ● | ● | — | — | — | — | — | — | Thùng rác dữ liệu gốc/ngân hàng đề của trung tâm; khôi phục từng bản ghi, không kéo bản ghi con đã xoá (giả định theo vai trò issue #169) |
| `trash:purge` | ● | — | — | — | — | — | — | — | Xoá vĩnh viễn chỉ SUPER_ADMIN, gõ lại mã/tên xác nhận, chặn khi còn tham chiếu, audit kèm snapshot |
| `devices:register/read/revoke` | ● | ● | ● | ● | ●\* | ● | ● | ● | OWN; đăng ký/liệt kê/thu hồi-kích hoạt lại thiết bị desktop/mobile của chính tài khoản, thu hồi kết thúc phiên cùng loại thiết bị (tính năng 101) |
| `devices:manage`, `app-versions:manage` | ● | — | — | — | — | — | — | — | ALL trong trung tâm; xem/thu hồi/kích hoạt mọi thiết bị và cấu hình phiên bản tối thiểu + cập nhật bắt buộc theo nền tảng, ghi kiểm toán (tính năng 101) |
| `anti-abuse:read` | ● | ● | ● | ● | ●\* | ● | ● | ● | OWN trung tâm; xem chính sách CAPTCHA/OTP thi của trung tâm mình (tính năng 102) |
| `anti-abuse:manage` | ● | — | — | — | — | — | — | — | ALL trong trung tâm; bật/tắt CAPTCHA đăng ký/đăng nhập bất thường và OTP thi quan trọng, ghi kiểm toán (tính năng 102) |
| `exam-otp:request/verify` | — | — | — | — | — | — | ● | — | OWN; yêu cầu/xác minh OTP vào kỳ thi quan trọng của chính mình, bài ngoài phạm vi trả `QUIZ_NOT_FOUND` (tính năng 102) |
| `item-analysis:read` | — | ● | — | ● | — | ● | — | — | ALL với ACADEMIC_MANAGER/EXAMINER; TEACHER chỉ lớp mình dạy (CLASS); phân tích câu hỏi sau thi, gợi ý sửa/loại chỉ tham khảo, không tự sửa ngân hàng (tính năng 103) |
| `exam-proctoring:read` | — | ● | — | ● | — | ● | — | — | ALL với ACADEMIC_MANAGER/EXAMINER; TEACHER chỉ lớp mình dạy (CLASS); bảng giám sát phòng thi + cảnh báo toàn vẹn, đề/lớp ngoài phạm vi trả `QUIZ_NOT_FOUND`/`CLASS_NOT_FOUND` (tính năng 93) |
| `exam-proctoring:manage` | — | ● | — | ● | — | ● | — | — | ALL với ACADEMIC_MANAGER/EXAMINER; TEACHER chỉ lớp mình dạy (CLASS); tạm dừng/cho làm tiếp/giao lại/buộc nộp lượt thi, giao lại + buộc nộp bắt buộc lý do, mọi thao tác ghi kiểm toán (tính năng 93) |
| `exam-client:use` | — | — | — | — | — | — | ● | — | OWN; phiên thi an toàn của chính học viên: kiểm tra trước giờ thi, heartbeat, sự kiện toàn vẹn, kết thúc phiên; phiên của học viên khác trả `EXAM_CLIENT_SESSION_NOT_FOUND` (tính năng 92) |
| `exam-client:read` | — | ● | — | ● | — | ● | — | — | ALL với ACADEMIC_MANAGER/EXAMINER; TEACHER chỉ lớp mình dạy (CLASS); giám sát phiên thi an toàn + nhật ký sự kiện, mở một phiên ghi kiểm toán, đề/lớp ngoài phạm vi trả `QUIZ_NOT_FOUND`/`CLASS_NOT_FOUND` (tính năng 92) |

> Chỉ số điều hành (GĐ9, issue #13, FR-ANALYTICS-01, migration `0065_analytics_kpis`) cấp `analytics:read` cho SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm (phạm vi CAMPUS/CLASS của điều phối chờ phân công cơ sở như các màn điều phối khác); TEACHER chưa cấp ở lát cắt này vì bản tổng hợp có doanh thu toàn trung tâm mà ma trận không cho giáo viên xem — bản thu phạm vi lớp mình dạy, không tài chính, là lát cắt sau. Ma trận giảng viên FR-ANALYTICS-03 (`GET /api/v1/admin/analytics/teachers`, không migration mới) dùng cùng cổng quyền/vai này nên TEACHER cũng chưa xem được xếp hạng; bản xem phạm vi của chính giáo viên chờ chốt riêng. PLATFORM_ADMIN không cấp.

> Sao lưu & khôi phục thảm họa (GĐ9, issue #13, FR-BACKUP-01/02, migration `0066_backup_dr_registry`) thêm hai quyền `backup:read`/`backup:record` chỉ cấp PLATFORM_ADMIN: siêu dữ liệu sao lưu (thời điểm, dung lượng, mã băm, nhãn nơi lưu) bao phủ toàn bộ CSDL của mọi trung tâm nên là vận hành nền tảng, không phải dữ liệu tenant — SUPER_ADMIN trong trung tâm và mọi vai trò tenant không cấp, handler qua cổng `require_platform_permission` như gói dịch vụ. `storageLabel` chỉ là nhãn, chặn URL/thông tin xác thực; sổ đăng ký không chạy `pg_dump`/đẩy cloud/khôi phục. Cảnh báo chủ động sao lưu quá hạn (migration `0067_backup_overdue_alert`) chỉ gửi tới tài khoản không thuộc trung tâm giữ vai hệ thống `PLATFORM_ADMIN` + `backup:read` vào hộp thư phạm vi nền tảng, không vào hộp thư tenant.

> Thùng rác & khôi phục (tính năng 97, issue #169, migration `0055_trash_permissions`) thêm hai hàng `trash:*` ở mục 3.1 thành ba quyền lưu trữ `trash:read`/`restore`/`purge`: đọc/khôi phục cấp SUPER_ADMIN + ACADEMIC_MANAGER (vai trò ghi trong issue, giả định chờ chủ dự án chốt — tài liệu yêu cầu cũ từng ghi chỉ Super Admin khôi phục), xoá vĩnh viễn chỉ SUPER_ADMIN. Hạn lưu giả định 90 ngày chỉ hiển thị ngày hết hạn dự kiến, chưa chạy job tự dọn phá huỷ. Domain lịch sử/giao dịch chưa vào thùng rác.

### 3.2 Môn học, khóa học và nội dung

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `subjects:read` | ● | ● | ● | ● | ●\* | ● | ● | ● | Danh mục đang hoạt động; phần công khai theo cấu hình |
| `subjects:create/update/delete` | ◐ | ● | — | — | — | — | — | — | ALL; xóa là xóa mềm, chặn khi còn khóa học đang dùng |
| `courses:read` | ● | ● | ● | ● | ●\* | ◐ | ◐ | ◐ | EXAMINER/STUDENT/PARENT: khóa đã xuất bản hoặc khóa của lớp liên quan |
| `courses:create/update/publish` | ◐ | ● | — | ◐ | — | — | — | — | TEACHER chỉ soạn bản nháp khóa được giao, AM duyệt xuất bản |
| `lessons:read` | ● | ● | ◐ | ● | ◐\* | — | ◐ | ◐ | CC/TA/STUDENT/PARENT theo lớp/khóa ghi danh và điều kiện mở bài |
| `lessons:create/update` | ◐ | ● | — | ◐ | — | — | — | — | TEACHER trong khóa được giao |
| `materials:read/download` | ● | ● | ● | ● | ◐\* | ◐ | ◐ | ◐ | Theo lớp/khóa liên quan; tải qua URL ký hết hạn sau kiểm tra quyền |
| `materials:upload/update/delete` | ◐ | ● | ◐ | ◐ | ◐\* | — | — | — | CC: học liệu cấp phát; TEACHER/TA\*: tài liệu lớp mình; xóa mềm |
| `student-materials:deliver` | — | ◐ | ● | — | — | — | — | — | CLASS/CAMPUS; xác nhận bàn giao học liệu/đồng phục |

### 3.3 Lớp, lịch, cơ sở và phòng học

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `campuses:read`, `rooms:read` | ● | ● | ● | ● | ●\* | ◐ | ◐ | ◐ | EXAMINER/STUDENT/PARENT: cơ sở/phòng của lớp liên quan |
| `campuses:create/update/delete` | ● | ◐ | — | — | — | — | — | — | AM đề xuất/sửa thông tin vận hành; xóa mềm do SUPER_ADMIN |
| `rooms:create/update/delete` | ◐ | ● | ◐ | — | — | — | — | — | CC trong CAMPUS được giao |
| `classes:read` | ● | ● | ● | ● | ◐\* | ◐ | ◐ | ◐ | CC/TEACHER/TA\*: CLASS; EXAMINER/STUDENT/PARENT: lớp liên quan |
| `classes:create/update` | ◐ | ● | ◐ | — | — | — | — | — | CC tạo/sửa lớp trong CAMPUS theo phân công, AM duyệt mở lớp |
| `classes:cancel` | ◐ | ● | — | — | — | — | — | — | ALL; phải xử lý ghi danh/học phí liên quan trước |
| `sessions:read` | ● | ● | ● | ● | ◐\* | ◐ | ◐ | ◐ | SESSION/CLASS/CHILD tùy vai trò |
| `sessions:create/update/reschedule` | ◐ | ● | ◐ | ◐ | — | — | — | — | CC trong CLASS; TEACHER đề xuất dời buổi mình dạy, AM/CC duyệt; chặn trùng phòng/giảng viên |
| `sessions:cancel` | ◐ | ● | ◐ | — | — | — | — | — | CC chỉ hủy buổi trong CLASS kèm lý do và thông báo |
| `substitute-requests:create` | — | ◐ | ◐ | ● | ◐\* | — | — | — | SESSION của mình; TA\* chỉ đề xuất cho buổi được gán |
| `substitute-requests:accept/approve` | — | ● | ◐ | ◐ | — | — | — | — | TEACHER nhận ca đủ điều kiện; AM/CC phê duyệt phân công cuối |
| `makeup-sessions:read` | ● | ● | ● | ● | ◐\* | — | ◐ | ◐ | CLASS/SESSION/OWN/CHILD |
| `makeup-sessions:create/update/attend` | ◐ | ● | ● | ◐ | ◐\* | — | — | — | TEACHER/TA\* xác nhận buổi bù mình phụ trách |
| `coordinator:today-read` | ● | ● | ● | — | — | — | — | — | Bảng ca học hôm nay + cờ đỏ watchdog check-in GV, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:broadcast-send` | ● | ● | ● | — | — | — | — | — | Phát broadcast khẩn tới cả lớp của một buổi + xem lịch sử/đã đọc, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:broadcast-read` | ● | ● | ● | ● | ● | — | ● | ● | Hộp thư broadcast của chính mình (chỉ dòng người nhận đã chụp lúc gửi), đánh dấu đã đọc |
| `coordinator:care-read` | ● | ● | ● | — | — | — | — | — | Hàng đợi can thiệp churn + lịch sử chăm sóc học viên, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:care-write` | ● | ● | ● | — | — | — | — | — | Ghi nhật ký chăm sóc học viên sau khi liên hệ, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:transfer-read` | ● | ● | ● | — | — | — | — | — | Danh sách đơn chuyển lớp/bảo lưu, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:transfer-write` | ● | ● | ● | — | — | — | — | — | Đề xuất đơn chuyển lớp/bảo lưu (cấp 1), toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:transfer-approve` | ● | ● | — | — | — | — | — | — | Duyệt/từ chối đơn chuyển lớp/bảo lưu (cấp 2), người duyệt khác người đề xuất |
| `coordinator:incidents-read` | ● | ● | ● | ◐ | ◐ | — | — | — | Nhật ký sự cố buổi học + tổng hợp báo cáo, toàn trung tâm (TEACHER/TA chỉ sự cố buổi mình dạy/trợ giảng hoặc mình ghi nhận; CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:incidents-report` | ● | ● | ● | ◐ | ◐ | — | — | — | Ghi nhận sự cố buổi học (TEACHER/TA chỉ buổi mình dạy/trợ giảng) |
| `coordinator:incidents-update` | ● | ● | ● | — | — | — | — | — | Xử lý sự cố: chuyển trạng thái/ghi kết quả xử lý, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:digest-read` | ● | ● | ● | — | — | — | — | ◐ | Sổ liên lạc điện tử + báo cáo tiến độ, toàn trung tâm (PARENT chỉ báo cáo của con còn liên kết active và tiến độ của con) |
| `coordinator:digest-write` | ● | ● | ● | — | — | — | — | — | Soạn/sửa/công bố báo cáo buổi học tới phụ huynh, toàn trung tâm (CC theo CAMPUS chờ phân công cơ sở) |
| `coordinator:materials-read` | ● | ● | ● | — | — | — | — | — | Danh sách cấp phát học liệu theo lớp + danh sách chưa nhận, toàn trung tâm |
| `internal-tasks:manage` | ● | ● | ● | — | — | — | — | — | Tạo/sửa/huỷ công việc nội bộ & SLA toàn trung tâm (tính năng 54, migration `0071_internal_tasks`); giả định chờ chủ dự án chốt |
| `search:use` | ● | ● | ● | ◐ | ◐ | ◐ | ◐ | ◐ | Tìm kiếm toàn cục (tính năng 61, migration `0072_global_search`): quản lý mọi loại toàn trung tâm; TEACHER/TA học viên/lớp/bài tập lớp mình + tên nhân sự; STUDENT lớp/bài tập đã ghi danh + hoá đơn của mình; PARENT con đã liên kết; EXAMINER chỉ danh mục đã công bố; email chỉ quản lý thấy dạng che; giả định chờ chủ dự án chốt |
| `internal-tasks:read` | ● | ● | ● | ◐ | ◐ | — | — | — | Danh sách + tổng hợp SLA công việc nội bộ; TEACHER/TA chỉ việc được giao cho mình hoặc mình tạo, chuyển trạng thái việc của mình, không huỷ việc |
| `crm-leads:manage` | ● | ● | ● | — | — | — | — | — | Tạo/sửa/chuyển phễu lead CRM tuyển sinh toàn trung tâm (tính năng 32, migration `0073_crm_leads`); giả định chờ chủ dự án chốt |
| `crm-leads:read` | ● | ● | ● | — | — | — | — | — | Danh sách/chi tiết/tổng hợp phễu lead CRM tuyển sinh toàn trung tâm; giáo viên/học viên/phụ huynh không cấp vì là dữ liệu liên hệ trước ghi danh |
| `surveys:manage` | ● | ● | ● | — | — | — | — | — | Tạo/sửa/mở/đóng khảo sát hài lòng & NPS toàn trung tâm (tính năng 45, migration `0074_surveys_nps`); giả định chờ chủ dự án chốt |
| `surveys:read` | ● | ● | ● | — | — | — | — | — | Danh sách/chi tiết/tổng hợp NPS khảo sát hài lòng toàn trung tâm; giáo viên không cấp vì kết quả đánh giá chính họ, chỉ thấy số tổng hợp ẩn danh |
| `surveys:respond` | — | — | — | — | — | — | ◐ | ◐ | Xem khảo sát đang mở trong cửa sổ trả lời và gửi một phản hồi ẩn danh (NPS 0–10 + sao 1–5 + nhận xét) cho mỗi khảo sát; PARENT được cấp cùng STUDENT là giả định chờ chủ dự án chốt |
| `privacy-consents:manage` | ● | ● | ● | — | — | — | — | — | Ghi nhận đồng ý/rút đồng ý dữ liệu theo học viên + mục đích và xem tổng hợp độ phủ toàn trung tâm (tính năng 41, migration `0075_privacy_consents`); giả định chờ chủ dự án chốt |
| `privacy-consents:read` | ● | ● | ● | — | — | — | ◐ | ◐ | Danh sách bản ghi đồng ý: quản lý toàn trung tâm, STUDENT chỉ bản ghi của mình, PARENT chỉ con đang liên kết; giáo viên không cấp vì là dữ liệu gia đình |
| `support:use` | ● | ● | ● | ◐ | ◐ | ◐ | ◐ | ◐ | Bài hướng dẫn đã xuất bản đúng vai trò của mình; mở/đọc/trả lời/đóng/mở lại phiếu hỗ trợ của chính mình (tính năng 86, migration `0082_user_support_guides`); giả định chờ chủ dự án chốt |
| `support:manage` | ● | ● | ● | — | — | — | — | — | Viết bài hướng dẫn, xử lý mọi phiếu hỗ trợ của trung tâm, ghi chú nội bộ và tổng hợp hỗ trợ; CLASS_COORDINATOR là tuyến đầu là giả định chờ chủ dự án chốt |
| `approvals:request` | ● | ● | ● | ● | — | — | — | — | Tạo yêu cầu phê duyệt dùng chung và huỷ yêu cầu đang chờ của mình (SUPER_ADMIN huỷ được mọi yêu cầu đang chờ của trung tâm) (tính năng 52, migration `0076_approval_workflows`); giả định chờ chủ dự án chốt |
| `approvals:read` | ● | ● | ◐ | ◐ | — | — | — | — | Danh sách/chi tiết/tổng hợp yêu cầu phê duyệt: người duyệt (SUPER_ADMIN/ACADEMIC_MANAGER) toàn trung tâm, CLASS_COORDINATOR/TEACHER chỉ yêu cầu của mình |
| `approvals:decide` | ● | ● | — | — | — | — | — | — | Duyệt/từ chối yêu cầu đang chờ của người khác (từ chối bắt buộc ghi chú); người tạo không tự quyết định yêu cầu của mình, duyệt chỉ ghi nhận quyết định chứ không thực thi nghiệp vụ gốc |
| `business-rules:read` | ● | ● | — | — | — | — | — | — | Danh sách/tổng hợp sổ quy tắc nghiệp vụ và tra quy tắc đang bật theo khoá, toàn trung tâm (tính năng 53, migration `0077_business_rules`); giả định chờ chủ dự án chốt |
| `business-rules:manage` | ● | ● | — | — | — | — | — | — | Tạo quy tắc nghiệp vụ và sửa giá trị/mô tả/trạng thái bật-tắt (khoá/nhóm/kiểu giá trị không đổi); sổ cấu hình, module khác chưa tự đọc để đổi hành vi |
| `leave-requests:request` | — | — | — | ◐ | ◐ | — | — | — | Tạo đơn nghỉ phép của chính mình và huỷ đơn đang chờ của mình (tính năng 37, migration `0078_teacher_leave_requests`); giả định chờ chủ dự án chốt |
| `leave-requests:read` | ● | ● | — | ◐ | ◐ | — | — | — | Danh sách/chi tiết/tổng hợp đơn nghỉ phép: người duyệt (SUPER_ADMIN/ACADEMIC_MANAGER) toàn trung tâm, TEACHER/TA chỉ đơn của mình |
| `leave-requests:decide` | ● | ● | — | — | — | — | — | — | Duyệt/từ chối đơn nghỉ phép đang chờ của người khác (từ chối bắt buộc ghi chú); người xin không tự quyết định đơn của mình, duyệt chỉ ghi nhận nghỉ phép chứ chưa huỷ buổi/tìm người dạy thay |
| `documents:read` | ● | ● | ◐ | ● | ◐ | ◐ | ◐ | ◐ | Danh sách/chi tiết thư viện tài liệu: người quản trị (SUPER_ADMIN/ACADEMIC_MANAGER/TEACHER) toàn bộ kể cả nháp/lưu trữ, vai chỉ-đọc chỉ tài liệu `published` đúng mức hiển thị của vai mình (`staff`/`teachers`/`students`/`parents`/`everyone`) (tính năng 43, migration `0079_document_library`); giả định chờ chủ dự án chốt |
| `documents:manage` | ● | ● | — | ● | — | — | — | — | Tạo tài liệu kèm phiên bản 1, sửa metadata, thêm phiên bản, xuất bản/lưu trữ toàn thư viện trung tâm; chỉ lưu metadata + tham chiếu lưu trữ, chưa tải lên/phục vụ tệp |
| `student-profile:read` | ● | ● | ● | ◐ | ◐ | — | — | — | Danh sách/chi tiết hồ sơ học viên 360° tính khi đọc (tính năng 39, migration `0080_student_profile_360`): SA/AM/CC toàn trung tâm, TEACHER/TA chỉ học viên đang ghi danh lớp mình dạy/trợ giảng (kể cả công nợ học phí của học viên đó); STUDENT/PARENT chưa có bản tự xem vì hồ sơ trộn ghi chú nội bộ với công nợ |
| `student-profile:annotate` | ● | ● | ● | ◐ | — | — | — | — | Tạo/sửa/ghim/lưu trữ ghi chú nội bộ hồ sơ học viên 360° (tính năng 39, migration `0080_student_profile_360`): SA/AM/CC toàn trung tâm, TEACHER chỉ học viên đang ghi danh lớp mình dạy/trợ giảng; ghi chú chỉ nhân viên xem, STUDENT/PARENT không cấp |
| `teacher-cockpit:read` | ● | ● | ● | ◐ | ◐ | — | ◐ | — | Khoang lái lớp học + danh sách buổi hôm nay, toàn trung tâm (TEACHER/TA chỉ buổi mình dạy/trợ giảng, STUDENT chỉ buổi lớp đang ghi danh) |
| `teacher-cockpit:start` | ● | ● | ● | ◐ | ◐ | — | — | — | Bắt đầu buổi một chạm + check-in tự động (TEACHER/TA buổi mình; quản lý bắt đầu thay check-in cho giáo viên phụ trách, ghi rõ người bấm) |
| `teacher-cockpit:poll-create` | ● | ● | ● | ◐ | ◐ | — | — | — | Phát/đóng sớm mini poll (TEACHER/TA chỉ buổi mình dạy/trợ giảng) |
| `teacher-cockpit:poll-read` | ● | ● | ● | ◐ | ◐ | — | ◐ | — | Xem mini poll + kết quả (STUDENT chỉ lớp đang ghi danh, kết quả ẩn tới khi đã vote hoặc poll đóng) |
| `teacher-cockpit:poll-vote` | — | — | — | — | — | — | ◐ | — | Vote/đổi phiếu mini poll khi còn mở, chỉ học viên ghi danh active lớp của buổi |
| `whiteboard:read` | ● | ● | ● | ◐ | ◐ | — | ◐ | — | Xem bảng trắng kỹ thuật số của buổi học, toàn trung tâm (TEACHER/TA chỉ buổi mình dạy/trợ giảng, STUDENT chỉ buổi lớp đang ghi danh, chỉ đọc để xem lại bài giảng) |
| `whiteboard:write` | — | ● | — | ◐ | ◐ | — | — | — | Vẽ/lưu bảng trắng kỹ thuật số (ACADEMIC_MANAGER toàn trung tâm, TEACHER/TA chỉ buổi mình dạy/trợ giảng; SUPER_ADMIN/CLASS_COORDINATOR chỉ giám sát đọc) |
| `substitute:read` | ● | ● | ● | ◐ | — | — | — | — | Chợ dạy thay + yêu cầu của mình (TEACHER chỉ chợ đang mở của đồng nghiệp và yêu cầu mình đăng/đã nhận; quản lý toàn trung tâm) |
| `substitute:create` | — | — | — | ◐ | — | — | — | — | Đăng yêu cầu nhờ dạy thay cho buổi tương lai mình phụ trách hiệu lực |
| `substitute:claim` | — | — | — | ◐ | — | — | — | — | Nhận ca dạy thay đang mở của đồng nghiệp (chặn trùng lịch dạy/trợ giảng) |
| `substitute:approve` | ● | ● | ● | — | — | — | — | — | Duyệt/từ chối yêu cầu đã có người nhận; duyệt ghi người dạy thay vào buổi đó |
| `substitute:cancel` | ● | ● | ● | ◐ | — | — | — | — | Huỷ yêu cầu đang mở/chờ duyệt (TEACHER chỉ của mình, quản lý toàn trung tâm) |
| `availability:read` | ● | ● | ● | ◐ | — | — | — | — | Lịch rảnh/bận hàng tuần giảng viên (TEACHER chỉ lịch của mình; quản lý toàn trung tâm + phân loại theo khung giờ) |
| `availability:write` | — | — | — | ◐ | — | — | — | — | Khai/sửa lịch rảnh/bận hàng tuần của chính mình (quản lý không sửa hộ) |
| `pedagogy:read` | ● | ● | — | ◐ | ◐ | — | — | — | Sổ sư phạm nội bộ theo học viên (TEACHER/TA chỉ học viên phụ trách; SA/AM toàn trung tâm chỉ đọc) |
| `pedagogy:write` | — | — | — | ◐ | ◐ | — | — | — | Viết/sửa/xoá ghi chú sư phạm của chính mình về học viên phụ trách |
| `exercise-template:read` | — | — | — | ◐ | ◐ | — | — | — | Ngân hàng bài tập mẫu cá nhân của chính mình |
| `exercise-template:write` | — | — | — | ◐ | ◐ | — | — | — | Thêm/sửa/xoá bài tập mẫu trong ngân hàng cá nhân |
| `exercise-template:clone` | — | — | — | ◐ | — | — | — | — | Nhân bản mẫu sang lớp mình dạy thành bài tập thật |
| `coordinator:materials-write` | ● | ● | ● | — | — | — | — | — | Chuẩn bị/bàn giao/thu hồi học liệu học viên, toàn trung tâm |

Đã triển khai chợ dạy thay (GĐ6, issue #10, FR-SUB-02, migration `0038_substitute_requests`): năm dòng `substitute:*` ở trên cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR đọc/duyệt/huỷ toàn trung tâm và TEACHER thu phạm vi trong handler (đăng chỉ buổi mình phụ trách hiệu lực chưa bắt đầu, chợ chỉ yêu cầu đang mở của đồng nghiệp kèm cờ trùng lịch của chính mình, nhận ca chặn trùng lịch dạy/trợ giảng và khoá dòng chống hai người cùng nhận, huỷ chỉ yêu cầu của mình); TA/EXAMINER/STUDENT/PARENT/`PLATFORM_ADMIN` không cấp, ngoài phạm vi trả `SESSION_NOT_FOUND`/`SUBSTITUTE_REQUEST_NOT_FOUND`. Duyệt ghi người dạy thay vào `class_sessions.teacher_id` chỉ buổi đó nên khoang lái/bảng ca/điểm danh/chấm công nhất quán không cần bảng phụ; đã duyệt không huỷ qua chợ (gỡ bằng phân công lại của quản lý). Chưa tự lọc cùng bộ môn/bắn thông báo mời nhận ca.

Đã triển khai lịch rảnh hàng tuần (GĐ6, issue #10, FR-SUB-01, migration `0039_teacher_availability`): hai dòng `availability:*` ở trên cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR đọc toàn trung tâm (danh sách giáo viên phân loại rảnh/bận/chưa khai theo khung giờ cụ thể trong một ngày, tính cả buổi đang dạy/trợ giảng trùng giờ, và lịch tuần từng giáo viên) và TEACHER đọc/ghi lịch của chính mình (thay toàn bộ tuần một transaction, khung chồng lấn cùng thứ trả `AVAILABILITY_SLOT_OVERLAP` và bị exclusion constraint ở DB chặn); quản lý không sửa hộ khai báo của giáo viên. TA không cấp ở lát cắt này (FR-SUB-01 nói giảng viên, chợ dạy thay cũng không cho TA nhận ca — mở rộng sau nếu chốt khác); EXAMINER/STUDENT/PARENT/`PLATFORM_ADMIN` không cấp, giáo viên ngoài trung tâm/không active trả `TEACHER_NOT_FOUND`. Cờ `callerAvailability` trên chợ dạy thay chỉ cảnh báo theo lịch đã khai, không chặn nhận ca.

Đã triển khai sổ sư phạm nội bộ + ngân hàng bài tập mẫu (GĐ6, issue #10, FR-PEDAGOGY-01 + FR-ASG-BANK-01, migration `0040_pedagogy_notes_exercise_templates`): `pedagogy:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER toàn trung tâm **chỉ đọc** (quyết định giám sát an toàn/chất lượng học thuật, không viết hộ) và TEACHER/TA thu phạm vi trong handler về học viên đang ghi danh active ở lớp mình dạy/trợ giảng (vai trò khớp phân công), đọc toàn bộ ghi chú về học viên đó để bàn giao GV ↔ TA; `pedagogy:write` chỉ TEACHER/TA, chỉ ghi chú của chính mình và chỉ khi còn phụ trách học viên. CLASS_COORDINATOR không cấp sổ sư phạm (điều phối dùng nhật ký chăm sóc), EXAMINER/STUDENT/PARENT/`PLATFORM_ADMIN` không cấp, ngoài phạm vi trả `STUDENT_NOT_FOUND`/`PEDAGOGY_NOTE_NOT_FOUND`. Ngân hàng bài tập mẫu là cá nhân: `exercise-template:read`/`write` TEACHER/TA chỉ mẫu của mình (mẫu người khác `EXERCISE_TEMPLATE_NOT_FOUND`), `exercise-template:clone` chỉ TEACHER nhân bản sang lớp mình dạy thành bài tập thật mặc định bản nháp, nhất quán `assignments:create` không cấp TA.

Đã triển khai bảng trắng kỹ thuật số Vue-native (GĐ6, issue #10, FR-COCKPIT-03, migration `0042_class_whiteboards`): hai dòng `whiteboard:*` ở trên cấp `whiteboard:write` cho ACADEMIC_MANAGER toàn trung tâm và TEACHER/TA thu phạm vi trong handler về buổi mình dạy/trợ giảng (quan hệ suy từ phân công buổi, thiếu thì phân công lớp), `whiteboard:read` thêm SUPER_ADMIN/CLASS_COORDINATOR giám sát toàn trung tâm (chỉ đọc, không vẽ hộ) và STUDENT thu về buổi lớp đang ghi danh active để xem lại bài giảng; PARENT không cấp (ma trận kiến trúc không cho phụ huynh xem bảng trắng), EXAMINER/`PLATFORM_ADMIN` không cấp, ngoài phạm vi trả `SESSION_NOT_FOUND`. Một bảng sống duy nhất mỗi buổi dùng chung cho giáo viên/trợ giảng/quản lý học thuật, lưu theo phiên bản `sceneVersion` chống ghi đè đồng thời; chưa WebSocket realtime (client polling), chưa xuất PDF.

Đã triển khai khoang lái lớp học + mini poll (GĐ6, issue #10, FR-COCKPIT-01/02, migration `0037_live_cockpit_polls`): năm dòng `teacher-cockpit:*` ở trên cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm và TEACHER/TA thu phạm vi trong handler về buổi mình dạy/trợ giảng (quan hệ suy từ phân công buổi, thiếu thì phân công lớp); `teacher-cockpit:read`/`teacher-cockpit:poll-read` thêm STUDENT thu về buổi lớp đang ghi danh active, kết quả poll ẩn với học viên tới khi đã vote hoặc poll đóng/hết hạn, `teacher-cockpit:poll-vote` chỉ STUDENT; EXAMINER/PARENT/`PLATFORM_ADMIN` không cấp. Quản lý bắt đầu buổi thay giáo viên là check-in hộ có ghi `recorded_by` + audit `teacher_cockpit.started`, khác check-in hộ của điều phối ở mục chấm công (không bắt lý do vì đây là thao tác điều hành ca, không sửa bảng công). Chưa WebSocket realtime (client polling vài giây) và chưa tự tạo link Zoom/Meet; bảng trắng FR-COCKPIT-03 đã triển khai ở đoạn trên (migration `0042_class_whiteboards`).

Đã triển khai sổ liên lạc điện tử và cấp phát học liệu (GĐ5, issue #9, FR-COORD-DIGEST-01/02 + FR-COORD-MAT-01, migration `0036_parent_digest_materials`): bốn dòng `coordinator:digest-*`/`coordinator:materials-*` ở trên cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm, riêng `coordinator:digest-read` thêm PARENT thu phạm vi trong handler về báo cáo đã chụp người nhận cho con còn liên kết active (huỷ liên kết ẩn cả báo cáo cũ) và báo cáo tiến độ của con; TEACHER/TA/EXAMINER/STUDENT/`PLATFORM_ADMIN` không cấp. Công bố chỉ vào hộp thư trong ứng dụng, chưa Zalo/email; báo cáo tiến độ chưa có điểm quiz và nhắc học phí/VietQR vì chưa có hai phân hệ đó.

Đã triển khai nhật ký sự cố buổi học (GĐ5, issue #9, FR-COORD-INCIDENT-01, migration `0035_session_incidents`): `coordinator:incidents-read`/`coordinator:incidents-report` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm và TEACHER/TA thu phạm vi trong handler (báo sự cố chỉ buổi mình dạy/trợ giảng hiệu lực — phân công buổi, không có thì phân công lớp — buổi ngoài phạm vi trả `SESSION_NOT_FOUND`; đọc chỉ sự cố mình ghi nhận hoặc của buổi mình phụ trách, kể cả tổng hợp), `coordinator:incidents-update` chỉ 3 vai trò điều phối để chuyển trạng thái `open`/`in_progress`/`resolved`/`closed` và ghi kết quả xử lý. Handler vẫn chặn theo vai trò ma trận nên vai trò tuỳ biến được cấp quyền một mình cũng không vào được; EXAMINER/`PLATFORM_ADMIN` không có quyền dữ liệu sự cố của tenant.

Đã triển khai học bù cho học viên vắng (GĐ5, issue #9, FR-MAKEUP-01/02/03, migration `0034_makeup_sessions`): hai dòng `makeup-sessions:*` ở trên được tách thành bốn quyền `makeup-sessions:read` (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER toàn trung tâm hoặc lớp phụ trách, TA/STUDENT/PARENT thu về buổi mình kèm/của mình/của con đã liên kết trong handler; hàng đợi needs chỉ 3 vai trò điều phối), `makeup-sessions:create`/`makeup-sessions:update` (chỉ SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR — xếp lịch và huỷ lịch) và `makeup-sessions:attend` (3 vai trò điều phối + TEACHER/TA xác nhận buổi mình kèm hoặc buổi đích mình dạy/trợ giảng, đúng ghi chú ma trận). Handler vẫn chặn theo vai trò ma trận nên vai trò tuỳ biến được cấp quyền một mình cũng không vào được; EXAMINER/`PLATFORM_ADMIN` không có quyền dữ liệu học bù của tenant.

Đã triển khai bảng ca học hôm nay + watchdog check-in (GĐ5, issue #9, migration `0030_coordinator_today_board`): `coordinator:today-read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm cho `GET /api/v1/coordinator/shifts/today` (bảng tính khi đọc từ buổi học/chấm công GV/điểm danh học viên, cờ đỏ khi GV chưa check-in từ 10 phút sau giờ bắt đầu); quyền riêng thay vì dùng lại `sessions:read`/`timesheets:read` để TEACHER/TA không xem trạng thái check-in của mọi GV trong trung tâm, và handler vẫn chặn theo vai trò ma trận nên vai trò tuỳ biến được cấp quyền này một mình cũng không vào được. `PLATFORM_ADMIN` không có quyền dữ liệu vận hành của tenant.

Đã triển khai broadcast khẩn cả lớp (GĐ5, issue #9, FR-COORD-SHIFT-03, migration `0031_class_broadcasts`): `coordinator:broadcast-send` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm để phát thông báo tới học viên đang ghi danh của lớp buổi học + phụ huynh đã liên kết + GV/TA hiệu lực (chụp người nhận lúc gửi, khử trùng theo tài khoản, người gửi không nhận bản sao) và xem lịch sử/số đã đọc của buổi; `coordinator:broadcast-read` cấp các vai trò có thể là người nhận (3 vai trò trên + TEACHER/TA/STUDENT/PARENT) nhưng handler chỉ trả hộp thư của chính người gọi và đánh dấu đã đọc trên dòng của mình, EXAMINER không cấp. Kênh hiện tại là hộp thư trong ứng dụng; Zalo/SMS/push chờ kênh thông báo GĐ9. `PLATFORM_ADMIN` không có quyền dữ liệu broadcast của tenant.

Đã triển khai hàng đợi can thiệp churn + nhật ký chăm sóc (GĐ5, issue #9, migration `0032_student_care_logs`): `coordinator:care-read`/`coordinator:care-write` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm cho `GET /api/v1/coordinator/care-queue` (cờ đỏ CRITICAL khi vắng không phép 2 buổi liên tiếp gần nhất hoặc thiếu từ 3 bài tập quá hạn, tính khi đọc), `POST /api/v1/coordinator/care-logs` và `GET /api/v1/coordinator/students/{id}/care-history`; handler vẫn chặn theo vai trò ma trận nên vai trò tuỳ biến được cấp quyền một mình cũng không vào được. TEACHER ghi chú chăm sóc lớp mình và PARENT xem nội dung được chia sẻ (dòng `care-logs:*` mục 3.4) chờ lát cắt riêng nên chưa cấp. `PLATFORM_ADMIN` không có quyền dữ liệu chăm sóc của tenant.
### 3.4 Ghi danh, chuyển lớp và bảo lưu

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `enrollments:read` | ● | ● | ● | ◐ | ◐\* | — | ◐ | ◐ | TEACHER/TA\*: danh sách lớp mình, trường tối thiểu; STUDENT: OWN; PARENT: CHILD |
| `enrollments:create` | ◐ | ● | ● | — | — | — | ◐ | ◐ | STUDENT tự ghi danh khóa đủ điều kiện; PARENT ghi danh cho CHILD nếu chính sách cho phép |
| `enrollments:update-status` | ◐ | ● | ◐ | — | — | — | — | — | CC trong CLASS; thôi học/hoàn thành theo quy trình |
| `transfers:create` (chuyển lớp/bảo lưu) | — | ● | ● | — | — | — | ◐ | ◐ | STUDENT/PARENT gửi yêu cầu cho OWN/CHILD; CC tiếp nhận |
| `transfers:approve/reject` | ◐ | ● | ◐ | — | — | — | — | — | CC duyệt trong CAMPUS nếu được ủy quyền, còn lại AM duyệt; kiểm tra sĩ số và chênh lệch học phí nguyên tử |
| `care-logs:read` | ◐ | ● | ● | ◐ | — | — | — | ◐ | TEACHER chỉ phần liên quan lớp mình; PARENT chỉ nội dung được chia sẻ cho CHILD |
| `care-logs:create/update` | — | ◐ | ● | ◐ | — | — | — | — | CLASS; TEACHER ghi nhận học tập, CC ghi chăm sóc |
| `pedagogical-notes:read/create` | — | ● | ◐ | ● | ◐\* | — | — | — | CLASS; TA\* đề xuất chỉ ghi chú buổi mình hỗ trợ, không sửa ghi chú của giảng viên |
| `parent-digests:send` | — | ◐ | ● | ◐ | — | — | — | — | CLASS/SESSION; TEACHER soạn nội dung, CC gửi |

Đã triển khai ghi danh (GĐ3, migration `0017_enrollments`): `enrollments:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER (TEACHER chỉ danh sách lớp mình dạy/trợ giảng; TA/STUDENT/PARENT đọc có điều kiện chờ phạm vi phân công/chính mình/con nên chưa cấp), `enrollments:create`/`enrollments:update-status` cấp SUPER_ADMIN + ACADEMIC_MANAGER (CLASS_COORDINATOR theo cơ sở/lớp chờ phân công cơ sở, như ghi lớp/buổi mục 3.3; STUDENT tự ghi danh và PARENT ghi danh cho con thuộc lát cắt sau). `PLATFORM_ADMIN` không có quyền dữ liệu ghi danh của tenant.

Đã triển khai chuyển lớp & bảo lưu (GĐ5, issue #9, FR-COORD-TRANS-01, migration `0033_transfer_requests`): `coordinator:transfer-read`/`coordinator:transfer-write` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm để xem danh sách và đề xuất đơn (cấp 1) cho `GET`/`POST /api/v1/coordinator/transfers`; `coordinator:transfer-approve` chỉ cấp SUPER_ADMIN/ACADEMIC_MANAGER cho `PUT /api/v1/coordinator/transfers/{id}/approve`, và handler còn chặn người đề xuất tự duyệt đơn của mình (phê duyệt 2 cấp thật: CC đề xuất → AM duyệt; AM đề xuất → SA hoặc AM khác duyệt) nên vai trò tuỳ biến được cấp quyền một mình cũng không vào được. Duyệt chuyển lớp kiểm tra lại sĩ số/trùng ghi danh lớp đích dưới khoá advisory theo lớp rồi rút ghi danh nguồn + tạo ghi danh đích trong một transaction; duyệt bảo lưu (tối đa 6 tháng) chuyển ghi danh sang `deferred` — không chiếm chỗ, rời khỏi broadcast/điểm danh/hàng đợi chăm sóc (chỉ đọc `active`), chưa có endpoint khôi phục học. STUDENT/PARENT tự gửi yêu cầu (ô ◐ OWN/CHILD của dòng `transfers:create`) và CC duyệt theo CAMPUS được uỷ quyền chờ lát cắt/phân công cơ sở riêng nên chưa cấp. `PLATFORM_ADMIN` không có quyền dữ liệu chuyển lớp của tenant.

### 3.5 Điểm danh, chấm công và đánh giá buổi học

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `attendance:read` | ● | ● | ● | ● | ◐\* | — | ◐ | ◐ | CLASS/SESSION/OWN/CHILD |
| `attendance:create/update` (học viên) | — | ◐ | ● | ● | ◐ | — | ◐ | — | TEACHER buổi mình dạy; **TA điểm danh thay giáo viên trong lớp phụ trách (đã chốt ADR-0011)**; STUDENT chỉ tự điểm danh QR khi buổi mở; sửa sau khóa sổ cần AM/CC và ghi lý do |
| `attendance:teacher-checkin` | — | — | ◐ | ● | ◐\* | — | — | — | SESSION của mình; CC ghi nhận hộ kèm lý do khi sự cố |
| `attendance:qr-code-create` | — | — | ● | ● | ◐\* | — | — | — | Mở/xoay mã QR điểm danh: TEACHER/TA chỉ buổi mình phụ trách, CC toàn trung tâm |
| `attendance:self-checkin` | — | — | — | — | — | — | ◐ | — | OWN; học viên tự điểm danh QR cho chính mình khi đang ghi danh lớp của buổi |
| `timesheets:read` | ● | ● | ◐ | ◐ | ◐\* | — | — | — | TEACHER/TA\*: OWN; CC: CLASS/CAMPUS |
| `staff-attendance:record` | ◐ | ◐ | ◐ | ◐ | ◐ | ◐ | — | — | OWN; tự check-in/out ca hành chính và xem bản ghi của mình, máy chủ đóng dấu giờ (tính năng 55, migration `0084_staff_attendance_kpi`); giả định chờ chủ dự án chốt |
| `staff-attendance:manage` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; ghi/sửa ca hành chính hộ nhân viên kèm lý do như chấm công ca dạy (tính năng 55); giả định chờ chủ dự án chốt |
| `staff-kpi:read` | ◐ | ◐ | ◐ | ◐ | ◐ | ◐ | — | — | OWN; mục tiêu KPI tháng và dòng tổng hợp của mình, quản lý KPI xem toàn trung tâm (tính năng 55); giả định chờ chủ dự án chốt |
| `staff-kpi:manage` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; tạo mục tiêu KPI, ghi kết quả và đánh giá, KPI chưa nuôi bảng lương (tính năng 55); giả định chờ chủ dự án chốt |
| `teacher-recruitment:read` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; phễu ứng viên giáo viên, đánh giá, kế hoạch đào tạo hội nhập và tổng hợp (tính năng 56); giả định chờ chủ dự án chốt |
| `teacher-recruitment:manage` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; quản lý ứng viên/đánh giá/đào tạo, `hired` không tạo tài khoản hay đặt lương (tính năng 56); giả định chờ chủ dự án chốt |
| `learning-paths:read` | ● | ● | ● | ● | — | — | ◐ | — | ALL trong trung tâm cho nhân viên; STUDENT chỉ lộ trình của mình, tổng hợp chỉ nhân viên (tính năng 57); giả định chờ chủ dự án chốt |
| `learning-paths:manage` | ● | ● | ● | ● | — | — | — | — | ALL trong trung tâm; tạo/sửa lộ trình và bước, không nhà cung cấp AI ngoài (tính năng 57); giả định chờ chủ dự án chốt |
| `learning-paths:progress` | ● | ● | ● | ● | — | — | ◐ | — | Nhân viên toàn trung tâm; STUDENT chỉ trạng thái/điểm thành thạo/ghi chú trên bước của mình (tính năng 57); giả định chờ chủ dự án chốt |
| `community:read` | ● | ● | ● | ● | ● | — | ● | — | ALL trong trung tâm; chủ đề/trả lời đã ẩn chỉ người kiểm duyệt, sự kiện nháp chỉ người quản lý sự kiện, tổng hợp chỉ nhân viên (tính năng 58); giả định chờ chủ dự án chốt |
| `community:post` | ● | ● | ● | ● | ● | — | ● | — | ALL trong trung tâm; đăng chủ đề/trả lời và đăng ký sự kiện, thông báo chỉ người kiểm duyệt/quản lý sự kiện (tính năng 58); giả định chờ chủ dự án chốt |
| `community:moderate` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; khoá/ghim/ẩn chủ đề, ẩn trả lời, không sửa nội dung của người khác (tính năng 58); giả định chờ chủ dự án chốt |
| `community-events:manage` | ● | ● | ● | ● | — | — | — | — | ALL trong trung tâm; quản lý sự kiện/workshop, danh sách đăng ký và điểm danh (tính năng 58); giả định chờ chủ dự án chốt |
| `retail:read` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; danh mục mặt hàng, sổ kho, đơn bán và tổng hợp bán lẻ & kho (tính năng 59); giả định chờ chủ dự án chốt |
| `retail:manage` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; quản lý mặt hàng/tồn kho, bán tại quầy và huỷ đơn hoàn kho, đơn bán không ghi nhận thanh toán (tính năng 59); giả định chờ chủ dự án chốt |
| `access:read` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; thẻ học viên, nhật ký ra vào và tổng hợp kiểm soát ra vào (tính năng 60); giả định chờ chủ dự án chốt |
| `access:manage` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; cấp/sửa/thay thẻ học viên và ghi kiểm tra ra vào theo mã thẻ, từ chối vẫn ghi nhật ký (tính năng 60); giả định chờ chủ dự án chốt |
| `data-exchange:read` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; danh mục/mẫu/xuất CSV/lịch sử nhập-xuất (tính năng 36, file xuất chứa email học viên); giả định chờ chủ dự án chốt |
| `data-exchange:import` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; nhập môn học/khoá học nháp từ CSV (tính năng 36); giả định chờ chủ dự án chốt |
| `equipment:read` | ● | ● | ● | ● | ● | — | — | — | ALL trong trung tâm; danh mục thiết bị/phòng lab, sổ lượt mượn và tổng hợp (tính năng 47); giả định chờ chủ dự án chốt |
| `equipment:manage` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; tạo/sửa/xoá mềm thiết bị, đang cho mượn không đổi trạng thái/xoá được (tính năng 47); giả định chờ chủ dự án chốt |
| `equipment:loan` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; cho mượn thiết bị sẵn sàng cho người dùng cùng trung tâm và ghi nhận trả kèm tình trạng (tính năng 47); giả định chờ chủ dự án chốt |
| `grade-appeals:create` | — | — | — | — | — | — | ◐ | — | OWN; học viên gửi phúc khảo điểm đã công bố của mình trong 14 ngày và rút yêu cầu đang chờ (tính năng 44); giả định chờ chủ dự án chốt |
| `grade-appeals:read` | ● | ● | ● | ◐ | — | ◐ | ◐ | ◐ | SA/AM/CC toàn trung tâm (CC chỉ giám sát), TEACHER lớp mình phụ trách, EXAMINER bài tập được phân công, STUDENT của mình, PARENT con đã liên kết (tính năng 44); giả định chờ chủ dự án chốt |
| `grade-appeals:decide` | ● | ● | — | ◐ | — | ◐ | — | — | SA/AM toàn trung tâm, TEACHER lớp mình phụ trách, EXAMINER bài tập được phân công; cấm tự xét yêu cầu của mình (tính năng 44); giả định chờ chủ dự án chốt |
| `teacher-matching:read` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; hồ sơ năng lực, lớp ghép được, xếp hạng ứng viên, tổng hợp và lịch sử phân công (tính năng 65); giả định chờ chủ dự án chốt |
| `teacher-matching:manage` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; CRUD hồ sơ năng lực và áp dụng phân công giáo viên/trợ giảng vào lớp kèm kiểm tra lại trùng lịch/nghỉ phép (tính năng 65); giả định chờ chủ dự án chốt |
| `data-migration:read` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; sổ đợt di trú, dòng đối chiếu nguồn–đích, biên bản và tổng hợp (tính năng 85); giả định chờ chủ dự án chốt |
| `data-migration:manage` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; tạo/sửa/bắt đầu/chạy song song/huỷ đợt, ghi đối chiếu và biên bản (tính năng 85); giả định chờ chủ dự án chốt |
| `data-migration:approve` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; chốt đợt khi không còn chênh lệch chưa xử lý (bốn mắt, người tạo không tự chốt) và ghi nhận quay lui kèm lý do (tính năng 85); giả định chờ chủ dự án chốt |
| `release:read` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; sổ bản phát hành, kiểm tra cổng, biên bản và tổng hợp (tính năng 87); giả định chờ chủ dự án chốt |
| `release:manage` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; tạo/sửa/gửi phê duyệt/trả về nháp/huỷ bản, ghi kiểm tra cổng và biên bản (tính năng 87); giả định chờ chủ dự án chốt |
| `release:approve` | ● | ● | — | — | — | — | — | — | ALL trong trung tâm; phê duyệt khi cổng xanh + có kế hoạch quay lui (bốn mắt, người tạo không tự phê duyệt), ghi nhận phát hành và ghi nhận quay lui (người ghi nhận phát hành không tự ghi nhận quay lui) (tính năng 87); giả định chờ chủ dự án chốt |
| `appointments:read` | ● | ● | ● | ◐ | — | — | — | — | SA/AM/CC toàn trung tâm; TEACHER chỉ lịch hẹn được phân công (tính năng 74); giả định chờ chủ dự án chốt |
| `appointments:manage` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; đặt/sửa/dời lịch, xác nhận, hoàn thành kèm kết quả, không đến, huỷ kèm lý do (tính năng 74); giả định chờ chủ dự án chốt |
| `careers:read` | ● | ● | ● | — | — | — | ◐ | — | SA/AM/CC toàn trung tâm (sổ cựu học viên, mọi tin, mọi hồ sơ, tổng hợp); STUDENT chỉ tin đang đăng + hồ sơ của mình, không xem sổ cựu học viên (tính năng 46); giả định chờ chủ dự án chốt |
| `careers:manage` | ● | ● | ● | — | — | — | — | — | ALL trong trung tâm; hồ sơ cựu học viên, tin tuyển dụng (nháp/đăng/đóng), ghi nhận hồ sơ cho cựu học viên, chuyển phễu ứng tuyển (tính năng 46); giả định chờ chủ dự án chốt |
| `careers:apply` | — | — | — | — | — | — | ◐ | — | STUDENT ứng tuyển tin đang đăng còn hạn và rút hồ sơ của mình (tính năng 46); giả định chờ chủ dự án chốt |
| `portfolio:read` | ● | ● | ● | ◐ | — | — | ◐ | — | SA/AM/CC giám sát toàn trung tâm; TEACHER chỉ mục đã xuất bản; STUDENT mục của mình + mục đã xuất bản của trung tâm (tính năng 71); giả định chờ chủ dự án chốt |
| `portfolio:manage` | — | — | — | — | — | — | ◐ | — | STUDENT tạo/sửa/xuất bản/lưu trữ/xoá mục hồ sơ năng lực của mình (tính năng 71); giả định chờ chủ dự án chốt |
| `portfolio:endorse` | ● | ● | — | ◐ | — | — | — | — | SA/AM/TEACHER xác nhận mục đã xuất bản, thu hồi xác nhận của mình, SA/AM điều phối mọi xác nhận (tính năng 71); giả định chờ chủ dự án chốt |
| `forecast:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc lần dự báo vận hành, điểm lịch sử/dự báo và tổng hợp của trung tâm (tính năng 66); giả định chờ chủ dự án chốt |
| `forecast:manage` | ● | ● | — | — | — | — | — | — | SA/AM chạy dự báo, đối chiếu thực tế, lưu trữ và xoá lần dự báo đã lưu trữ (tính năng 66); giả định chờ chủ dự án chốt |
| `feature_flags:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc cờ tính năng, đánh giá phân nhóm A/B, đọc trang trạng thái và sự cố của trung tâm (tính năng 81); giả định chờ chủ dự án chốt |
| `feature_flags:manage` | ● | ● | — | — | — | — | — | — | SA/AM tạo/sửa/bật/tạm dừng/lưu trữ/xoá cờ tính năng, mở và chuyển trạng thái sự cố (tính năng 81); giả định chờ chủ dự án chốt |
| `print:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc lô in hàng loạt, mục người nhận và tổng hợp của trung tâm (tính năng 72); giả định chờ chủ dự án chốt |
| `print:manage` | ● | ● | ● | — | — | — | — | — | SA/AM/CC tạo lô in, đưa vào hàng đợi, bắt đầu/kết thúc/huỷ/xoá lô và ghi kết quả từng mục (tính năng 72); giả định chờ chủ dự án chốt |
| `transport:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc tuyến xe đưa đón, danh sách học sinh và tổng hợp chăm sóc của trung tâm (tính năng 77); giả định chờ chủ dự án chốt |
| `transport:manage` | ● | ● | ● | — | — | — | — | — | SA/AM/CC tạo/kích hoạt/tạm dừng/lưu trữ/xoá tuyến xe, thêm học sinh và ghi nhận lên/xuống xe (tính năng 77); giả định chờ chủ dự án chốt |
| `boarding:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc bản ghi bán trú ăn/ngủ trưa của trung tâm (tính năng 77); giả định chờ chủ dự án chốt |
| `boarding:manage` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đăng ký bán trú, ghi nhận có mặt/kết thúc/vắng/huỷ và xoá bản ghi chưa dùng (tính năng 77); giả định chờ chủ dự án chốt |
| `medical:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc hồ sơ y tế học sinh của trung tâm, dữ liệu nhạy cảm (tính năng 77); giáo viên/phụ huynh chưa có quyền, giả định chờ chủ dự án chốt |
| `medical:manage` | ● | ● | ● | — | — | — | — | — | SA/AM/CC mở hồ sơ y tế và theo dõi tới xử lý xong/chuyển tuyến (tính năng 77); giả định chờ chủ dự án chốt |
| `landing_pages:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc trang đích, tổng hợp và lượt gửi biểu mẫu của trung tâm (tính năng 70); đọc/gửi biểu mẫu trang đang xuất bản là PUBLIC không cần đăng nhập qua `/api/v1/public/landing-pages/*` (giới hạn tần suất endpoint nhạy cảm, chưa CAPTCHA); giả định chờ chủ dự án chốt |
| `landing_pages:manage` | ● | ● | — | — | — | — | — | — | SA/AM tạo/sửa/xuất bản/tạm dừng/lưu trữ/xoá trang đích, chuyển trạng thái lượt gửi (tính năng 70); giả định chờ chủ dự án chốt |
| `client_experience:use` | ● | ● | ● | ● | ● | ● | ● | ● | Mọi vai trung tâm đọc cài đặt PWA/ngoại tuyến/ngôn ngữ của trung tâm, giữ tuỳ chọn ngôn ngữ/trợ năng của mình, đăng ký/báo kết quả/đọc lô đồng bộ ngoại tuyến của mình (tính năng 80); giả định chờ chủ dự án chốt |
| `client_experience:manage` | ● | ● | — | — | — | — | — | — | SA/AM sửa cài đặt PWA/ngoại tuyến/ngôn ngữ của trung tâm và đọc mọi lô đồng bộ của trung tâm (tính năng 80); giả định chờ chủ dự án chốt |
| `public_api:read` | ● | ● | — | — | — | — | — | — | SA/AM đọc khoá API, điểm cuối webhook, lượt gửi và tổng hợp API công khai của trung tâm (tính năng 49); giả định chờ chủ dự án chốt |
| `public_api:manage` | ● | — | — | — | — | — | — | — | Chỉ SA cấp/xoay/thu hồi khoá API, đăng ký/tạm dừng/tiếp tục/xoay bí mật điểm cuối webhook, xếp hàng/ghi kết quả/huỷ/thử lại lượt gửi (tính năng 49); giả định chờ chủ dự án chốt |
| `loyalty:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc cài đặt chương trình giới thiệu, mã giới thiệu, lượt giới thiệu, tài khoản/sổ điểm, đổi điểm và tổng hợp của trung tâm (tính năng 68); giả định chờ chủ dự án chốt |
| `loyalty:manage` | ● | ● | — | — | — | — | — | — | SA/AM sửa cài đặt chương trình, cấp/tạm dừng/tiếp tục/thu hồi mã, ghi/chuyển/thưởng lượt giới thiệu, điều chỉnh điểm, quyết định đổi điểm (tính năng 68); điểm chưa áp vào hoá đơn thật, giả định chờ chủ dự án chốt |
| `branding:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc hồ sơ thương hiệu, tên miền đã đăng ký, mẫu nội dung và tổng hợp của trung tâm (tính năng 50); giả định chờ chủ dự án chốt |
| `branding:manage` | ● | ● | — | — | — | — | — | — | SA/AM tạo/sửa/kích hoạt/lưu trữ/xoá thương hiệu, đăng ký/xác minh/kích hoạt/tắt/xoá tên miền, viết và chuyển mẫu nội dung (tính năng 50); chưa kiểm tra DNS thật, giả định chờ chủ dự án chốt |
| `auto_scheduling:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc phương án xếp lịch tự động, nhu cầu, buổi đã xếp, xung đột và tổng hợp của trung tâm (tính năng 64); giả định chờ chủ dự án chốt |
| `auto_scheduling:manage` | ● | ● | — | — | — | — | — | — | SA/AM tạo/sửa/giải/duyệt/áp dụng/lưu trữ/xoá phương án và nhu cầu xếp lịch (tính năng 64); áp dụng chỉ đóng dấu sổ đăng ký, chưa ghi lịch học thật, giả định chờ chủ dự án chốt |
| `account_protection:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc chính sách chống chia sẻ, vụ việc, biện pháp, watermark và tổng hợp của trung tâm (tính năng 67); giả định chờ chủ dự án chốt |
| `account_protection:manage` | ● | ● | — | — | — | — | — | — | SA/AM sửa chính sách, ghi nhận/xem xét vụ việc, đánh giá tín hiệu và ghi nhận biện pháp (tính năng 67); áp dụng chỉ đóng dấu sổ đăng ký, chưa khoá tài khoản/thu hồi phiên thật, giả định chờ chủ dự án chốt |
| `campus_map:read` | ● | ● | ● | ● | ● | — | — | — | SA/AM/CC/GV/TA đọc điểm bản đồ, tuyến, chỉ đường, liên kết ngoài và tổng hợp của trung tâm (tính năng 76), khớp quyền đọc cơ sở/phòng; giả định chờ chủ dự án chốt |
| `campus_map:manage` | ● | ● | — | — | — | — | — | — | SA/AM tạo/sửa/xuất bản/lưu trữ/xoá điểm bản đồ và tuyến (tính năng 76); không API bản đồ trả phí, không định vị thời gian thực, giả định chờ chủ dự án chốt |
| `observability:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc định nghĩa chỉ số, mẫu, sự cố cảnh báo và tổng hợp quan trắc của trung tâm (tính năng 83); giả định chờ chủ dự án chốt |
| `observability:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý định nghĩa chỉ số, ghi mẫu và xử lý sự cố cảnh báo (tính năng 83); không gọi dịch vụ quan trắc ngoài, không gửi cảnh báo ra ngoài, giả định chờ chủ dự án chốt |
| `performance:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc kịch bản kiểm thử tải, ngân sách hiệu năng, lượt chạy đã ghi và tổng hợp của trung tâm (tính năng 82); giả định chờ chủ dự án chốt |
| `performance:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý kịch bản/ngân sách, ghi lượt chạy và đặt lượt mốc (tính năng 82); không tự tạo tải, không chạy tải lên production, giả định chờ chủ dự án chốt |
| `legal_signing:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc hồ sơ pháp lý, bên ký và tổng hợp của trung tâm (tính năng 78); giả định chờ chủ dự án chốt |
| `legal_signing:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý hồ sơ/bên ký, gửi ký, ghi kết quả ký/từ chối, huỷ/hết hạn (tính năng 78); không nhà cung cấp ký số ngoài, không khẳng định giá trị pháp lý, giả định chờ chủ dự án chốt |
| `notification_channels:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc cấu hình kênh Zalo OA/SMS/email, định tuyến, lượt thử nội bộ và tổng hợp của trung tâm (tính năng 35); giả định chờ chủ dự án chốt |
| `notification_channels:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý kênh/định tuyến, kích hoạt/tắt kênh, thử gửi nội bộ (tính năng 35); không gọi nhà cung cấp, không lưu secret, giả định chờ chủ dự án chốt |
| `operations_assistant:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc quy tắc tất định, đề xuất, lượt chạy và tổng hợp trợ lý vận hành của trung tâm (tính năng 51); giả định chờ chủ dự án chốt |
| `operations_assistant:manage` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đề xuất thủ công; service thu hẹp quản lý quy tắc, chạy trợ lý và duyệt/từ chối/ghi nhận đã áp dụng về SA/AM (tính năng 51); không gọi AI ngoài, không tự áp dụng thay đổi nghiệp vụ, giả định chờ chủ dự án chốt |
| `speaking_review:read` | ● | ● | ● | ● | — | ● | — | — | SA/AM/CC/GV/EXAMINER đọc thang chấm nói, tiêu chí, phiên chấm, điểm và tổng hợp của trung tâm (tính năng 63); giả định chờ chủ dự án chốt |
| `speaking_review:manage` | ● | ● | — | ● | — | ● | — | — | SA/AM/GV/EXAMINER quản lý thang/tiêu chí, chấm phiên, gửi duyệt/duyệt/trả lại/huỷ (tính năng 63); không nhận dạng giọng nói, không AI ngoài, không lưu tệp ghi âm |
| `admissions_chatbot:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc câu hỏi thường gặp, sổ hội thoại, tin nhắn và tổng hợp chatbot tuyển sinh của trung tâm (tính năng 69); giả định chờ chủ dự án chốt |
| `admissions_chatbot:manage_faqs` | ● | ● | — | — | — | — | — | — | SA/AM quản lý kho câu hỏi thường gặp (tạo/sửa/xuất bản/lưu trữ/xoá) của chatbot tuyển sinh (tính năng 69); không AI ngoài, giả định chờ chủ dự án chốt |
| `admissions_chatbot:manage_conversations` | ● | ● | ● | — | — | — | — | — | SA/AM/CC mở hội thoại nội bộ, ghi tin khách/nhân viên (bot khớp cục bộ theo từ khoá, không khớp chuyển nhân viên), chuyển nhân viên/đóng/mở lại (tính năng 69); không thu thập tên/SĐT/email khách, không gửi tin ra ngoài, giả định chờ chủ dự án chốt |
| `call_center:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc nhật ký cuộc gọi tư vấn, tham chiếu ghi âm và tổng hợp của trung tâm (tính năng 73); số điện thoại chỉ lưu 4 số cuối + mã băm, giả định chờ chủ dự án chốt |
| `call_center:manage` | ● | ● | ● | — | — | — | — | — | SA/AM/CC ghi/sửa cuộc gọi, hẹn gọi lại, đóng/mở lại, đăng ký ghi âm và xoá tham chiếu quá hạn lưu (tính năng 73); không nối tổng đài, không gọi/gửi tin ra ngoài, không lưu tệp ghi âm, giả định chờ chủ dự án chốt |
| `document_ocr:read` | ● | ● | ● | — | — | — | — | — | SA/AM/CC đọc giấy tờ quét, lượt OCR, trường trích xuất (giá trị nhạy cảm che ở danh sách) và tổng hợp của trung tâm (tính năng 75); giả định chờ chủ dự án chốt |
| `document_ocr:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý giấy tờ/lượt OCR, ghi và duyệt trường trích xuất, đọc giá trị nhạy cảm đầy đủ (tính năng 75); không chạy engine OCR, không lưu tệp, không gửi dữ liệu ra ngoài, giả định chờ chủ dự án chốt |
| `franchise:read` | ● | ● | — | — | — | — | — | — | SA/AM đọc đối tác nhượng quyền, gói white-label, checklist và tổng hợp của trung tâm (tính năng 79); hồ sơ đối tác nhạy cảm thương mại nên CC không đọc, PLATFORM_ADMIN chưa cấp chờ chủ dự án chốt, giả định chờ chủ dự án chốt |
| `franchise:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý đối tác/gói/checklist, chuyển vòng đời, kích hoạt gói (tính năng 79); không phí/hợp đồng, không kiểm chứng DNS, không tạo tenant, giả định chờ chủ dự án chốt |
| `security_testing:read` | ● | ● | — | — | — | — | — | — | SA/AM đọc đợt kiểm thử bảo mật, phát hiện, diễn tập khôi phục và tổng hợp của trung tâm (tính năng 84); chi tiết phát hiện nhạy cảm nên CC không đọc, giả định chờ chủ dự án chốt |
| `security_testing:manage` | ● | ● | — | — | — | — | — | — | SA/AM quản lý đợt kiểm thử, ghi/chuyển trạng thái phát hiện và ghi kết quả diễn tập (tính năng 84); không chạy pentest/quét, không khôi phục sao lưu thật, giả định chờ chủ dự án chốt |
| `meetings:read` | ● | ● | ● | ● | ● | — | ● | ● | Theo quan hệ buổi: nhân viên toàn trung tâm, GV/TA buổi phụ trách, học viên lớp ghi danh, phụ huynh con đã liên kết (tính năng 42); giả định chờ chủ dự án chốt |
| `meetings:manage` | ● | ● | ● | ● | — | — | — | — | Nhân viên toàn trung tâm, giáo viên chỉ buổi mình dạy (tính năng 42); giả định chờ chủ dự án chốt |
| `ai-tutor:read` | ● | ● | ● | ● | ◐ | — | ◐ | — | ALL trong trung tâm cho SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER (giám sát, gồm tổng hợp); TA/STUDENT chỉ phiên của mình (tính năng 62); giả định chờ chủ dự án chốt |
| `ai-tutor:use` | — | — | — | ◐ | ◐ | — | ◐ | — | OWN; mở phiên, hỏi theo giáo trình và chấm hữu ích cho câu trả lời của mình, trả lời trích xuất cục bộ không gọi AI ngoài (tính năng 62); giả định chờ chủ dự án chốt |
| `session-feedback:create` | — | — | — | — | — | — | ● | — | OWN; một lần mỗi buổi đã tham dự, ẩn danh với giảng viên |
| `session-feedback:read` | ◐ | ● | ● | ◐ | ◐\* | — | ◐ | — | TEACHER/TA\* chỉ thống kê ẩn danh lớp/buổi mình; STUDENT xem bài của mình |
| `teacher-evaluations:create` | — | ● | — | — | — | — | ◐ | — | AM đánh giá định kỳ; STUDENT khảo sát ẩn danh theo đợt |
| `teacher-evaluations:read` | ● | ● | ◐ | ◐ | — | — | — | — | TEACHER xem kết quả của mình; CC xem phần vận hành lớp phụ trách |
| `incidents:create/read` | ◐ | ● | ● | ● | ◐\* | — | — | — | SESSION/CLASS; TA\* báo cáo sự cố buổi mình hỗ trợ |
| `broadcasts:send` | — | ◐ | ● | ◐ | — | — | — | — | CLASS/SESSION; thông báo khẩn ghi kiểm toán |

Đã triển khai điểm danh học viên + đánh giá buổi học tối thiểu (GĐ3, issue #7, migration `0018_attendance_feedback`): `attendance:read`/`attendance:update` (gộp create/update của ma trận thành một quyền ghi hàng loạt) cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA với TEACHER/TA chỉ buổi của lớp mình dạy/trợ giảng; `session-feedback:create` chỉ STUDENT đang ghi danh lớp của buổi, `session-feedback:read` cấp nhân viên trên (TEACHER/TA chỉ buổi mình phụ trách, nhận xét ẩn danh) + STUDENT chỉ xem đánh giá của chính mình. Cùng migration cấp TA đọc `classes:read`/`sessions:read`/`enrollments:read` theo lớp trợ giảng (ADR-0011) và STUDENT đọc `classes:read`/`sessions:read` theo lớp đang ghi danh. STUDENT tự điểm danh QR cấp ở migration `0020_attendance_qr_checkin` bên dưới; PARENT xem điểm danh của con cấp ở migration `0022_parent_attendance_read` bên dưới.

Đã triển khai chấm công giáo viên/TA (GĐ3, issue #7, migration `0019_teacher_attendance`): `attendance:teacher-checkin` (dùng cho cả check-out) cấp TEACHER/TA chỉ buổi mình dạy/trợ giảng và CLASS_COORDINATOR ghi nhận hộ cho người phụ trách buổi kèm lý do bắt buộc — SUPER_ADMIN/ACADEMIC_MANAGER không có quyền chấm hộ; `timesheets:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (toàn trung tâm) và TEACHER/TA (chỉ buổi mình phụ trách + danh sách ca của chính mình). Trạng thái đúng giờ/muộn và phút dạy thực tế do máy chủ suy ra, client không gửi giờ check-in/check-out. `PLATFORM_ADMIN` không có quyền dữ liệu điểm danh/đánh giá của tenant.

Đã triển khai điểm danh QR của học viên (GĐ3, issue #7, tính năng 38, migration `0020_attendance_qr_checkin`): `attendance:qr-code-create` cấp TEACHER/TA chỉ buổi mình dạy/trợ giảng và CLASS_COORDINATOR toàn trung tâm mở/xoay mã (mã hết hạn 5 phút, mở mã mới thu hồi mã cũ, chỉ lưu hash token) — SUPER_ADMIN/ACADEMIC_MANAGER không mở mã hộ; `attendance:self-checkin` chỉ STUDENT đang ghi danh lớp của buổi, tự điểm danh cho chính mình (không có trường mã học viên nên không điểm danh hộ được), trạng thái có mặt/đi muộn do máy chủ suy ra từ giờ bắt đầu buổi, bản ghi đã có (kể cả nhân viên ghi vắng/có phép) không bị ghi đè. `PLATFORM_ADMIN` không có quyền dữ liệu điểm danh của tenant.

Đã triển khai phụ huynh xem điểm danh của con + cảnh báo vắng/đi muộn trong ứng dụng (GĐ3, issue #7, migration `0022_parent_attendance_read`): cấp `attendance:read` cho PARENT đúng ô ◐ CHILD của ma trận — chỉ học viên có liên kết đang hoạt động trong cùng trung tâm qua `GET /attendance/my-children`, `GET /attendance/children/{studentId}` (ngoài liên kết/chéo trung tâm trả `STUDENT_NOT_FOUND`, không lộ ghi chú chăm sóc nội bộ) và `GET /attendance/alerts` (cảnh báo tính khi đọc từ dòng `absent`/`late` của buổi chưa huỷ; SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm, TEACHER/TA chỉ lớp phụ trách, PARENT chỉ con đã liên kết). Cấp quyền này không cho phụ huynh xem bảng điểm danh cả buổi (handler vẫn chặn theo vai trò nhân viên). Chưa gửi cảnh báo qua email/Zalo vì kênh thông báo chưa có. `PLATFORM_ADMIN` không có quyền dữ liệu điểm danh của tenant.

### 3.6 Bài tập, điểm, khảo thí và chứng chỉ

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `assignments:read` | ● | ● | ◐ | ● | ◐\* | ◐ | ● | ◐ | CLASS/OWN/CHILD/ASSIGNED (EXAMINER chỉ bài được phân công chấm) |
| `assignments:create/update/delete` | ◐ | ● | — | ● | ◐\* | — | — | — | TEACHER lớp mình; TA\* đề xuất soạn nháp, giảng viên duyệt giao |
| `submissions:create/update` | — | — | — | — | — | — | ● | — | OWN; trước hạn hoặc theo chính sách nộp muộn/nộp lại |
| `submissions:read` | ◐ | ● | ◐ | ● | ◐\* | ◐ | ◐ | ◐ | CLASS/ASSIGNED/OWN/CHILD; CC chỉ trạng thái nộp, không xem nội dung bài trừ khi cần hỗ trợ được ghi nhận |
| `grades:create/update` (chấm bài) | — | ◐ | — | ● | ◐ | ◐ | — | — | TEACHER lớp mình; **TA chấm bài trong lớp phụ trách (đã chốt ADR-0011)**; công bố điểm vẫn theo `grades:publish`; EXAMINER theo ASSIGNED |
| `grades:publish` | — | ● | — | ● | — | — | — | — | Công bố điểm cho học viên/phụ huynh; sửa sau công bố ghi kiểm toán; EXAMINER chấm nhưng không công bố (như TA) |
| `gradebook:read` | ● | ● | ◐ | ● | ◐ | — | ◐ | ◐ | **TA xem điểm lớp phụ trách (đã chốt ADR-0011)**; CLASS/OWN/CHILD; điểm chưa công bố không hiện với STUDENT/PARENT |
| `gradebook:configure` | ◐ | ● | — | ◐ | — | — | — | — | TEACHER đề xuất trọng số khóa mình dạy, AM duyệt; tổng 100% |
| `questions:read/create/update` | ◐ | ● | — | ◐ | — | ◐ | — | — | TEACHER/EXAMINER theo môn được giao; đáp án không lộ cho STUDENT |
| `quizzes:create/generate` | ◐ | ● | — | ● | — | ◐ | — | — | CLASS/môn được giao |
| `exam-matrices:read` | ◐ | ● | — | ● | — | ● | — | — | Mẫu ma trận tái dùng trong trung tâm; đề sinh ra kèm đáp án nên không cấp STUDENT/PARENT/TA/CC |
| `exam-matrices:create/update/generate` | — | ● | — | ◐ | — | ◐ | — | — | TEACHER/EXAMINER sửa/xoá mẫu của mình (chưa có dữ liệu phân công môn), sinh đề từ mọi mẫu của trung tâm; SUPER_ADMIN chỉ giám sát |
| `bank-organization:read` | ◐ | ● | — | ● | — | ● | — | — | Cây thư mục/nhãn/chia sẻ ngân hàng trong trung tâm; không cấp STUDENT/PARENT/TA/CC vì gắn với đáp án |
| `bank-organization:write/share` | — | ● | — | ◐ | — | ◐ | — | — | TEACHER/EXAMINER thư mục/mục của mình (tổ chức thêm mục được chia sẻ `edit`), chỉ chủ sở hữu hoặc AM chia sẻ/thu hồi; SUPER_ADMIN chỉ giám sát |
| `offline-exams:manage` | — | ● | — | ◐ | — | ● | — | — | Tạo gói đề giấy/offline, in đề/đáp án tách riêng, tải gói mã hoá, thu hồi, đọc bài đã đồng bộ; TEACHER chỉ lớp mình dạy, SUPER_ADMIN không cấp để đáp án không mở rộng ngoài nhân viên khảo thí |
| `offline-exams:sync` | — | ● | — | ◐ | — | ● | ◐ | — | Đồng bộ bài offline kèm mã băm; STUDENT chỉ bài của mình, nhân viên nêu học viên từ máy giám thị, TEACHER lớp mình |
| `quiz-attempts:create/submit/report-event` | — | — | — | — | — | — | ● | — | OWN; trong thời gian mở bài, một lượt theo cấu hình, một phiên thi đang làm tại một thời điểm; report-event ghi tín hiệu toàn vẹn của lượt đang làm |
| `quiz-attempts:read` | ◐ | ● | ◐ | ● | — | ◐ | ◐ | ◐ | CLASS/ASSIGNED/OWN/CHILD sau khi công bố kết quả |
| `capstone:read` | ● | ● | ◐ | ● | — | ● | ◐ | ◐ | ASSIGNED/CLASS/OWN/CHILD |
| `capstone:submit` | — | ◐ | — | — | — | — | ● | — | STUDENT đồ án của mình; ACADEMIC_MANAGER nộp hộ học viên đã ghi danh |
| `capstone:manage` | ● | ● | — | — | — | — | — | — | Phân công hội đồng (EXAMINER/TEACHER) và xếp lịch bảo vệ, toàn trung tâm |
| `capstone:evaluate` | — | ◐ | — | ◐ | — | ● | — | — | Chỉ thành viên hội đồng được phân công vòng hiện tại mới nộp được phiếu chính thức |
| `certificates:issue/revoke` | ◐ | ● | — | — | — | — | — | — | ALL; thu hồi ghi lý do và kiểm toán |
| `voice-feedback:create/delete` | — | ◐ | — | ◐ | ◐ | ◐ | — | — | Ghi âm nhận xét 30 giây–2 phút trên bài nộp trong phạm vi chấm (AM toàn trung tâm, TEACHER/TA lớp phụ trách, EXAMINER bài được phân công); chỉ tác giả xoá ghi âm của mình |
| `grading-suggestions:create/review` | — | ◐ | — | ◐ | ◐ | ◐ | — | — | Tạo và duyệt/từ chối bản nháp gợi ý chấm trong phạm vi chấm (AM toàn trung tâm, TEACHER/TA lớp phụ trách, EXAMINER bài được phân công); bản nháp không bao giờ tự gửi học viên |
| `grading-suggestions:read` | — | ◐ | — | ◐ | ◐ | ◐ | ◐ | ◐ | Phạm vi chấm đọc mọi bản nháp/bản duyệt; STUDENT bài của mình và PARENT con đã liên kết chỉ đọc bản đã duyệt sau khi công bố điểm, trước đó danh sách rỗng như điểm bị che |
| `voice-feedback:read` | — | ◐ | — | ◐ | ◐ | ◐ | ◐ | ◐ | Phạm vi chấm nghe ngay; STUDENT bài của mình và PARENT con đã liên kết chỉ nghe sau khi công bố điểm, trước đó danh sách rỗng như điểm bị che |
| `certificates:read/verify` | ● | ● | ● | ◐ | — | ◐ | ◐ | ◐ | Verify PUBLIC theo mã chứng chỉ, chỉ trường xác thực tối thiểu |

> Rubric tiêu chí chấm bài tập (GĐ4, migration `0025`) dùng lại các quyền trên, không thêm quyền mới: tạo/thay/xoá rubric theo `assignments:update` (TA chỉ xem rubric lớp trợ giảng), chấm theo tiêu chí theo `grades:update`, đọc rubric theo `assignments:read` và đọc điểm theo tiêu chí theo `submissions:read`. PARENT được cấp hai quyền đọc này theo phạm vi CHILD của bảng trên (chỉ rubric/breakdown đã công bố của con đã liên kết; danh sách bài tập và bảng bài nộp vẫn không mở cho phụ huynh).
>
> Sổ điểm trọng số (GĐ4, migration `0027`) dùng lại các quyền trên: hệ số trọng số từng bài tập đặt/sửa theo `assignments:create`/`assignments:update` (luồng đề xuất/duyệt `gradebook:configure` theo khoá triển khai ở migration `0029` bên dưới), đọc sổ điểm theo `gradebook:read` — PARENT được cấp quyền này theo phạm vi CHILD (chỉ dòng của con đã liên kết đang ghi danh, điểm chưa công bố không hiện) cùng `classes:read` lớp liên quan để chọn lớp của con; danh sách bài tập, bảng bài nộp, buổi học và danh sách ghi danh vẫn không mở cho phụ huynh.
>
> EXAMINER chấm bài theo phân công (GĐ4, migration `0028`) dùng lại các quyền trên: quản lý phân công giám khảo theo `assignments:update` (SUPER_ADMIN/ACADEMIC_MANAGER toàn trung tâm, TEACHER lớp mình; CLASS_COORDINATOR/TA không quản lý), EXAMINER được cấp `assignments:read` + `submissions:read` + `grades:update` phạm vi ASSIGNED (chỉ bài tập có phân công đang hiệu lực, gồm bảng bài nộp, rubric và chấm theo tiêu chí) cùng `classes:read` lớp liên quan (chỉ lớp có bài được phân công). EXAMINER không được cấp `grades:publish` (không công bố điểm), không sửa bài tập/rubric/trọng số và không được cấp `gradebook:read` (không xem sổ điểm toàn lớp); bài chưa phân công trả `ASSIGNMENT_NOT_FOUND`/`SUBMISSION_NOT_FOUND` như không tồn tại.
>
> Cấu hình trọng số sổ điểm theo khoá (GĐ4, migration `0029`) triển khai đúng hàng `gradebook:configure` ở trên: cấp SUPER_ADMIN (◐)/ACADEMIC_MANAGER (●)/TEACHER (◐), không cấp vai trò nào khác kể cả PLATFORM_ADMIN. TEACHER chỉ xem/đề xuất trọng số (chuyên cần/bài tập/giữa kỳ/đồ án cuối kỳ, phần trăm nguyên tổng đúng 100%, mặc định 10/30/20/40 khi chưa cấu hình) cho khoá của lớp mình dạy/trợ giảng và không duyệt được; SUPER_ADMIN/ACADEMIC_MANAGER toàn trung tâm đề xuất + duyệt/từ chối, nhưng người đề xuất không tự duyệt/từ chối đề xuất của mình (bốn mắt). Một đề xuất chờ duy nhất/khoá (đề xuất mới trả `409 GRADEBOOK_CONFIG_PROPOSAL_PENDING`), từ chối bắt buộc lý do và không đổi cấu hình hiện hành, duyệt áp dụng thành cấu hình hiện hành cùng transaction kèm audit; khoá ngoài phạm vi/trung tâm khác trả `COURSE_NOT_FOUND`. Cấu hình này chưa tham gia tính sổ điểm lớp (vẫn theo hệ số từng bài tập) vì chưa có điểm thành phần chuyên cần/giữa kỳ/cuối kỳ.

> Nhận xét giọng nói (GĐ6, migration `0041_voice_feedback`, FR-AI-GRD-02) thêm ba quyền `voice-feedback:create`/`read`/`delete` theo hai hàng trên: SUPER_ADMIN/CLASS_COORDINATOR không chấm bài nên không ghi/nghe, EXAMINER theo ASSIGNED như chấm điểm, STUDENT/PARENT chỉ nghe sau công bố điểm. Ghi âm hết `retention_until` (mặc định 180 ngày từ lúc ghi, cấu hình `VOICE_FEEDBACK_RETENTION_DAYS` — giả định chờ trung tâm chốt chính sách lưu media) không còn liệt kê/phát được; tác giả xoá thì byte bị xoá ngay, metadata xoá mềm kèm audit. Byte đi qua adapter lưu trữ (`backend/src/storage`): chưa có MinIO/S3 và việc chọn kho là quyết định hạ tầng của chủ dự án, nên bản local-directory chỉ chạy khi đặt `VOICE_FEEDBACK_STORAGE_DIR` (dev/thử nghiệm một máy), chưa cấu hình thì ghi/nghe trả `503 STORAGE_UNAVAILABLE`.

> Trợ lý chấm bài (GĐ6, migration `0043_grading_suggestions`, FR-AI-GRD-01) thêm ba quyền `grading-suggestions:create`/`read`/`review` theo hai hàng trên: SUPER_ADMIN/CLASS_COORDINATOR không chấm bài nên không tạo/đọc bản nháp, EXAMINER theo ASSIGNED như chấm điểm, STUDENT/PARENT chỉ đọc bản đã duyệt (không stale) sau công bố điểm và các trường chưa duyệt bị che phía máy chủ. Duyệt không ghi điểm chính thức; nhà cung cấp hiện tại là bộ phân tích cục bộ `local-heuristic` qua adapter `backend/src/grading_assistant` — không gọi API AI bên ngoài, không gửi dữ liệu học viên ra ngoài, chờ chủ dự án chốt nhà cung cấp/chi phí/dữ liệu gửi ra (ADR-0011) mới nối Gemini/Claude/custom.

> Ngân hàng câu hỏi + khảo thí (GĐ7, migration `0044_question_bank_quizzes`, FR-QUIZ-01/02 và phần lượt thi/tự chấm của FR-QUIZ-03) triển khai các hàng `questions:*`/`quizzes:*`/`quiz-attempts:*` ở trên: `questions:read` cấp SUPER_ADMIN (giám sát, chỉ đọc)/ACADEMIC_MANAGER/TEACHER/EXAMINER, `questions:create`/`questions:update` cấp ACADEMIC_MANAGER toàn trung tâm + TEACHER/EXAMINER chỉ câu hỏi của mình (chưa có dữ liệu phân công môn nên thu phạm vi theo tác giả; xoá mềm dùng `questions:update`). `quizzes:create` (gồm sửa) cấp ACADEMIC_MANAGER + TEACHER lớp mình dạy, `quizzes:generate` thêm EXAMINER sinh đề mẫu kèm đáp án, `quizzes:read` bổ sung so với bảng cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/EXAMINER toàn phạm vi tương ứng + STUDENT chỉ bài `published` của lớp đang ghi danh active. EXAMINER tạo bài kiểm tra cho lớp chờ dữ liệu phân công môn/lớp. `quiz-attempts:create`/`quiz-attempts:submit` chỉ STUDENT lượt của mình; `quiz-attempts:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm, TEACHER lớp mình, STUDENT lượt của mình, PARENT lượt đã nộp của con đã liên kết (đáp án/lời giải chỉ hiện khi bài bật `showAnswersAfter`); EXAMINER đọc lượt thi chờ phân công, TA/`PLATFORM_ADMIN` không cấp. Lát cắt đồng bộ sổ điểm + chống gian lận cơ bản (migration `0045_exam_gradebook_anticheat`) thêm quyền `quiz-attempts:report-event` chỉ STUDENT lượt đang làm của mình (chuyển tab/rời cửa sổ/thoát toàn màn hình/sao chép/dán, tối đa 500 sự kiện client/lượt); nhật ký toàn vẹn đọc theo `quiz-attempts:read` nhưng chỉ nhân viên phạm vi trên + học viên của mình, PARENT không đọc nhật ký. Điểm thi vào sổ điểm lớp theo quyền `gradebook:read` hiện có (cột bài `published`/`closed`, lượt đã nộp cao nhất theo phần trăm, hệ số `gradebookWeight` đặt theo `quizzes:create`); điểm thi hiện ngay khi nộp vì học viên đã thấy điểm trên lượt của mình, không chờ công bố như điểm bài tập.


> Ma trận đề thi (tính năng 94, issue #166, migration `0053_exam_matrix_templates`) thêm hai hàng `exam-matrices:*` ở trên thành bốn quyền lưu trữ `exam-matrices:read`/`create`/`update`/`generate`: đọc cấp SUPER_ADMIN (giám sát)/ACADEMIC_MANAGER/TEACHER/EXAMINER toàn trung tâm để tái dùng mẫu giữa các kỳ và giữa đồng nghiệp; tạo/sửa/xoá/sinh đề cấp ACADEMIC_MANAGER (toàn trung tâm) + TEACHER/EXAMINER (sửa/xoá chỉ mẫu của mình vì chưa có dữ liệu phân công môn — giả định chờ chủ dự án chốt, sinh đề từ mọi mẫu của trung tâm). SUPER_ADMIN không tạo/sinh đề, theo đúng quy tắc ngân hàng câu hỏi; TA/CLASS_COORDINATOR/STUDENT/PARENT/PLATFORM_ADMIN không nhận quyền nào vì đề sinh ra kèm đáp án.

> Thư mục/nhãn/chia sẻ ngân hàng (tính năng 95, issue #167, migration `0054_bank_folders_tags_shares`) thêm hai hàng `bank-organization:*` ở trên thành ba quyền lưu trữ `bank-organization:read`/`write`/`share`: đọc cấp SUPER_ADMIN (giám sát)/ACADEMIC_MANAGER/TEACHER/EXAMINER; ghi và chia sẻ cấp ACADEMIC_MANAGER (toàn trung tâm) + TEACHER/EXAMINER (thư mục/mục của mình, tổ chức thêm mục được chia sẻ quyền `edit`). Chia sẻ chỉ trong cùng trung tâm cho đồng nghiệp ACADEMIC_MANAGER/TEACHER/EXAMINER quyền `read`/`use`/`edit`, chỉ chủ sở hữu hoặc ACADEMIC_MANAGER chia sẻ/thu hồi, người nhận không chia sẻ tiếp; `edit` là đường duy nhất sửa mục của người khác, `use` sinh đề mẫu từ bài kiểm tra ngoài lớp mình, `read` đọc bài kiểm tra được chia sẻ. EXAMINER được cấp thêm quyền lưu trữ `quizzes:create` để dùng chia sẻ `edit` trên bài kiểm tra, handler vẫn chặn EXAMINER tạo bài. Chia sẻ chéo trung tâm chưa mở chờ chủ dự án chốt (ADR-0011); TA/CLASS_COORDINATOR/STUDENT/PARENT/PLATFORM_ADMIN không nhận quyền nào.

> Đề giấy & gói đề offline (GĐ9, tính năng 100, issue #172, migration `0058_offline_exam_packages`) thêm hai hàng `offline-exams:*` ở trên: `offline-exams:manage` cấp ACADEMIC_MANAGER/EXAMINER toàn trung tâm và TEACHER lớp mình dạy (tạo gói nhiều mã đề, in đề học viên và đáp án tách riêng, tải gói mã hoá AES-256-GCM, thu hồi, đọc bài đã đồng bộ; xuất đáp án/tải gói ghi kiểm toán); `offline-exams:sync` thêm STUDENT chỉ đồng bộ bài của mình, nhân viên nêu học viên từ máy giám thị. SUPER_ADMIN/TA/CLASS_COORDINATOR/PARENT/`PLATFORM_ADMIN` không cấp để đáp án và khoá gói không mở rộng ngoài nhân viên khảo thí.
>
> Hội đồng đồ án (GĐ7, migration `0046_capstone_defense`, FR-EXAM-01/02/03) triển khai ba hàng `capstone:*` ở trên cộng `capstone:submit`/`capstone:manage`: `capstone:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm, TEACHER lớp mình dạy, EXAMINER chỉ đồ án có ghế hội đồng hiệu lực, STUDENT đồ án của mình, PARENT con đã liên kết; phiếu chấm ẩn với học viên/phụ huynh tới khi vòng bảo vệ chốt và giám khảo chỉ thấy phiếu thành viên khác sau khi chốt. `capstone:submit` cấp STUDENT (chỉ lớp đang ghi danh, một đồ án/lớp) + ACADEMIC_MANAGER nộp hộ học viên nêu tên; `capstone:manage` cấp SUPER_ADMIN/ACADEMIC_MANAGER để phân công hội đồng EXAMINER/TEACHER và xếp lịch bảo vệ; `capstone:evaluate` cấp EXAMINER/TEACHER/ACADEMIC_MANAGER nhưng handler bắt ghế hội đồng hiệu lực của vòng hiện tại nên quyền một mình không mở được gì, ngoài phạm vi trả `CAPSTONE_PROJECT_NOT_FOUND`. TA/`PLATFORM_ADMIN` không cấp.

> Chứng chỉ số (GĐ7, migration `0047_certificates`, US-FRP-02) triển khai hai hàng `certificates:*` ở trên thành ba quyền lưu trữ `certificates:issue`/`certificates:revoke`/`certificates:read`: cấp và thu hồi cấp SUPER_ADMIN/ACADEMIC_MANAGER (thu hồi bắt buộc lý do nội bộ + kiểm toán, cấp lại sau thu hồi tạo mã mới, một chứng chỉ hiệu lực duy nhất cho mỗi học viên–khoá học); đọc cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm, TEACHER lớp mình dạy, EXAMINER có ghế hội đồng đồ án của học viên trong lớp, STUDENT chứng chỉ của mình, PARENT con đã liên kết, ngoài phạm vi trả `CERTIFICATE_NOT_FOUND` và lý do thu hồi chỉ ba vai trò giám sát nhìn thấy. Xác thực theo mã là PUBLIC không cần quyền, chỉ trả tên học viên/khoá học/trung tâm/ngày cấp/trạng thái, chứng chỉ thu hồi hiện trạng thái `revoked` không kèm lý do. Điều kiện cấp (ghi danh `completed` hoặc đồ án `passed`) là giả định tường minh chờ chủ dự án xác nhận. TA/`PLATFORM_ADMIN` không cấp.
>
### 3.7 Học phí, khuyến mãi, lương và hợp đồng

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `invoices:read` | ● | ◐ | ◐ | — | — | — | ◐ | ◐ | AM/CC chỉ trạng thái/công nợ cần vận hành trong phạm vi; STUDENT OWN, PARENT CHILD |
| `invoices:create/update/cancel` | ◐ | ◐ | ◐ | — | — | — | — | — | Theo ủy quyền tài chính; hủy hóa đơn đã có giao dịch phải qua hoàn tiền/điều chỉnh |
| `payments:create` (ghi nhận thu) | ◐ | — | ◐ | — | — | — | ◐ | ◐ | CC ghi thu tại cơ sở nếu được ủy quyền; STUDENT/PARENT chỉ khởi tạo thanh toán cho OWN/CHILD |
| `payments:read` | ● | ◐ | ◐ | — | — | — | ◐ | ◐ | Như `invoices:read`; không lộ thông tin ngân hàng đầy đủ |
| `refunds:create/approve` | ◐ | ◐ | — | — | — | — | — | — | Cần chính sách hoàn tiền và người phê duyệt tài chính được chủ dự án chốt; chưa chốt thì không mở |
| `discounts:read/validate` | ● | ● | ● | ◐ | — | — | ◐ | ◐ | Validate không lộ giới hạn nội bộ/lượt còn lại chi tiết |
| `discounts:create/update/delete` | ◐ | ● | — | — | — | — | — | — | ALL; xóa mềm, mã đã dùng không sửa giá trị hồi tố |
| `practice-packs:manage` | ● | ● | — | — | — | — | — | — | ALL; cấu hình danh mục gói luyện thi, sửa/xoá không đổi gói đã cấp |
| `invoices:*` (đã triển khai 0069) | ● | ◐ | ◐ | — | — | — | ◐ | ◐ | create SA/AM/CC, cancel SA/AM, read thêm STUDENT OWN/PARENT CHILD; ghi nhận thu `payments:create` thu hẹp SA/CC |
| `practice-packs:read` | ● | ● | ◐ | — | — | — | ◐ | ◐ | Danh mục đang mở bán + gói đã cấp theo phạm vi; STUDENT OWN, PARENT CHILD |

> Mã giảm giá (GĐ8, migration `0048_discount_codes`, FR-DISC-01/02) triển khai hai hàng `discounts:*` ở trên thành sáu quyền lưu trữ `discounts:read`/`create`/`update`/`delete`/`validate`/`redeem`: đọc danh sách + lịch sử lượt dùng cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (mã là bí mật có giá trị tiền nên TEACHER/STUDENT/PARENT không liệt kê mã, chỉ kiểm tra mã được cấp), tạo/sửa/xoá mềm cấp SUPER_ADMIN/ACADEMIC_MANAGER (mã đã có lượt dùng giữ nguyên điều kiện giá trị), validate cấp thêm TEACHER + STUDENT của mình + PARENT con đã liên kết và không lộ giới hạn nội bộ/lượt còn lại, redeem như validate trừ TEACHER (khoá dòng mã + tăng lượt có điều kiện trong cùng transaction, `reference` đơn/hoá đơn duy nhất theo trung tâm chống áp hai lần). TA/EXAMINER/`PLATFORM_ADMIN` không cấp.
>
> Mua khoá học + VietQR (GĐ8, migration `0049_course_checkout`, FR-CRS-01..04) triển khai hai hàng `payments:*` ở trên thành `payments:create`/`payments:read`: tạo đơn/ghi danh miễn phí cấp SUPER_ADMIN + CLASS_COORDINATOR (nêu học viên, quầy lễ tân), STUDENT của mình, PARENT con đã liên kết; đọc đơn/ghi danh khoá thêm ACADEMIC_MANAGER toàn trung tâm, học viên/phụ huynh thu về phạm vi của mình, ngoài phạm vi trả `ORDER_NOT_FOUND`. Webhook thanh toán không dùng quyền người dùng, xác thực bằng bí mật nhà cung cấp. Hoàn học phí đã mở ở migration `0068` theo ghi chú dưới. TEACHER/TA/EXAMINER/`PLATFORM_ADMIN` không cấp.
>
> Hoàn học phí (GĐ8, ADR-0012, migration `0068_course_refunds`) triển khai hàng `refunds:create/approve` ở trên thành bốn quyền lưu trữ `refunds:create`/`refunds:read`/`refunds:approve`/`refunds:configure`: tạo/đọc/duyệt/từ chối/ghi nhận chi trả cấp SUPER_ADMIN/ACADEMIC_MANAGER toàn trung tâm, đặt phí hành chính theo trung tâm chỉ SUPER_ADMIN. Phê duyệt hai người: người tạo không tự duyệt/từ chối/chi trả yêu cầu của mình (`403 REFUND_SELF_APPROVAL`, cả CHECK CSDL). Trước khai giảng hoàn 100% không trừ phí; đã học một phần hoàn theo buổi chưa học trừ phí hành chính (chưa cấu hình = 0). CLASS_COORDINATOR/TEACHER/TA/EXAMINER/STUDENT/PARENT/`PLATFORM_ADMIN` không cấp; học viên/phụ huynh tự gửi yêu cầu chờ chủ dự án chốt kênh yêu cầu.
>
> Gói luyện thi trả phí (GĐ8 bổ sung, tính năng 99, issue #171, migration `0057_practice_packs`) thêm hai hàng `practice-packs:*` ở trên: `practice-packs:manage` cấp SUPER_ADMIN/ACADEMIC_MANAGER cấu hình danh mục gói (mã duy nhất theo trung tâm, phạm vi môn học hoặc mọi môn, lượt thi hoặc không giới hạn trong thời hạn); `practice-packs:read` thêm CLASS_COORDINATOR/STUDENT/PARENT đọc danh mục đang mở bán và gói đã cấp theo phạm vi (nhân viên toàn trung tâm, học viên của mình, phụ huynh con đã liên kết). Mua gói dùng lại `payments:create`/`payments:read` như mua khoá học (STUDENT của mình, PARENT con đã liên kết, SUPER_ADMIN/CLASS_COORDINATOR nêu học viên, ACADEMIC_MANAGER đọc đơn), webhook VietQR dùng chung kích hoạt gói đúng một lần. Gói đang mở bán của một môn biến bài luyện nhanh (`quick`) của môn đó thành lượt có tính gói, trừ lượt nguyên tử cùng transaction tạo lượt thi; bài giữa kỳ/cuối kỳ không tính gói, hết hạn/hết lượt chỉ chặn lượt mới, không khoá bài/kết quả đã làm. TEACHER/TA/EXAMINER/`PLATFORM_ADMIN` không cấp.
>
> Hợp đồng đào tạo điện tử (GĐ8, migration `0050_training_contracts`, FR-CONTRACT-01) triển khai hai hàng `contracts:*` ở dưới thành năm quyền lưu trữ `contracts:read`/`create`/`update`/`delete`/`sign`: đọc cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm, STUDENT của mình, PARENT con đã liên kết (ngoài phạm vi `CONTRACT_NOT_FOUND`; mẫu hợp đồng chỉ nhân viên xem), tạo mẫu + hợp đồng nháp cấp ba vai trò nhân viên, sửa mẫu/phát hành/huỷ và xoá mềm cấp SUPER_ADMIN/ACADEMIC_MANAGER, ký chỉ cấp STUDENT/PARENT đúng bên ký kết — nhân viên không ký thay khi chưa có luồng uỷ quyền hợp lệ. TEACHER/TA/EXAMINER/`PLATFORM_ADMIN` không cấp.
> Bậc lương & bảng lương giáo viên (GĐ8, migration `0051_teacher_payroll`, FR-PAYROLL-01/02) triển khai bốn hàng `salary-grades:*`/`payrolls:*` ở dưới thành tám quyền lưu trữ `salary-grades:read`/`create`/`update`/`delete` và `payrolls:generate`/`read`/`approve`/`pay`: đọc bậc cấp SUPER_ADMIN/ACADEMIC_MANAGER toàn trung tâm + TEACHER/TA chỉ bậc của mình, tạo/sửa/xoá bậc và gán bậc cấp SUPER_ADMIN/ACADEMIC_MANAGER, tổng hợp/chỉnh phụ cấp nháp/xoá nháp cấp SUPER_ADMIN/ACADEMIC_MANAGER, đọc bảng lương cấp SUPER_ADMIN/ACADEMIC_MANAGER toàn trung tâm + TEACHER/TA chỉ phiếu của mình sau khi duyệt (nháp không công bố, tổng toàn trung tâm không lộ cho giáo viên), duyệt và ghi nhận chi trả cấp SUPER_ADMIN/ACADEMIC_MANAGER với tách nhiệm vụ bốn mắt — người tổng hợp không tự duyệt/tự chi trả (`403 PAYROLL_SELF_APPROVAL`, kiểm tra cả ở handler lẫn CHECK của CSDL). TA nhận phạm vi của mình như chấm công trong lúc câu hỏi mở mục 7 chưa chốt; CLASS_COORDINATOR/EXAMINER/STUDENT/PARENT/`PLATFORM_ADMIN` không cấp.
>
| `salary-grades:read` | ● | ● | — | ◐ | ◐\* | — | — | — | TEACHER/TA\* chỉ bậc của mình |
| `salary-grades:create/update` | ● | ◐ | — | — | — | — | — | — | AM đề xuất, SUPER_ADMIN hoặc người được ủy quyền tài chính duyệt |
| `payrolls:generate/read` | ● | ◐ | — | ◐ | ◐\* | — | — | — | TEACHER/TA\* chỉ phiếu lương của mình sau khi công bố |
| `payrolls:approve/pay` | ◐ | ◐ | — | — | — | — | — | — | Người phê duyệt/chi trả lương cần chủ dự án chốt tách nhiệm vụ; người tạo bảng lương không tự duyệt |
| `contracts:read` | ● | ● | ◐ | — | — | — | ◐ | ◐ | CLASS/OWN/CHILD; tải PDF qua URL ký |
| `contracts:create/sign` | ◐ | ● | ◐ | — | — | — | ◐ | ◐ | Ký theo đúng bên ký kết; không ký thay khi chưa có ủy quyền hợp lệ |

### 3.8 Thông báo, hỏi đáp và tiến độ học

| Resource:action | SUPER_ADMIN | ACADEMIC_MANAGER | CLASS_COORDINATOR | TEACHER | TA* | EXAMINER | STUDENT | PARENT | Phạm vi dữ liệu |
| --- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | --- |
| `notifications:read` | ● | ● | ● | ● | ●\* | ● | ● | ● | OWN; đánh dấu đã đọc của chính mình |
| `notifications:send` | ◐ | ● | ● | ◐ | — | — | — | — | Theo CLASS/CAMPUS/ALL tùy vai trò; mẫu tin quản lý tập trung |
| `notification-templates:manage` | ● | ◐ | — | — | — | — | — | — | AM sửa nội dung đào tạo, SUPER_ADMIN quản trị kênh/cấu hình |
| `discussions:read/create` | ◐ | ● | ◐ | ● | ◐\* | — | ● | — | Theo bài học/lớp ghi danh; kiểm duyệt bởi AM/TEACHER lớp |
| `discussions:verify-answer/moderate` | ◐ | ● | ◐ | ● | ◐\* | — | — | — | CLASS; TA\* đề xuất xác thực câu trả lời trong lớp mình hỗ trợ |
| `inbox:read/delegate` | ◐ | ◐ | ◐ | ● | ◐\* | — | — | — | Đã triển khai dạng `qa-inbox:read/assign/update` + `qa-snippets:*` (migration 0026): quản lý điều phối toàn trung tâm, TEACHER ủy quyền câu hỏi cho TA\* trong lớp mình; TA\* chỉ câu lớp trợ giảng/câu được giao, không phân công |
| `lesson-progress:read` | ◐ | ● | ◐ | ● | ◐\* | — | ◐ | ◐ | CLASS/OWN/CHILD |
| `lesson-progress:update` (heartbeat) | — | — | — | — | — | — | ● | — | OWN; máy chủ tự tính hoàn thành, client không tự khai đã hoàn thành |
| `files:upload` | ● | ● | ● | ● | ◐\* | ◐ | ◐ | ◐ | Theo resource đích; kiểm tra loại/dung lượng và quyền trên đối tượng đích |
| `files:download` | ● | ● | ● | ● | ◐\* | ◐ | ◐ | ◐ | Kiểm tra quyền đối tượng gốc trước khi cấp URL ký ngắn hạn |
| `exports:create/download` | ◐ | ● | ◐ | ◐ | — | — | ◐ | ◐ | Xuất dữ liệu áp dụng đúng phạm vi như xem danh sách; ghi kiểm toán, file hết hạn |

Đã triển khai nền trung tâm thông báo (GĐ9, issue #13, migration `0052_notification_center`): ba hàng `notifications:*`/`notification-templates:manage` ở trên cấp đúng ma trận — `notifications:read` mọi vai trò tenant nhưng handler chỉ trả hộp thư/sở thích của chính người gọi, `notifications:send` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm và TEACHER thu về học viên lớp mình dạy + phụ huynh đã liên kết (ngoài phạm vi `USER_NOT_FOUND`), xem/xếp hàng lại outbox thu về ba vai trò nhân viên, `notification-templates:manage` cấp SUPER_ADMIN/ACADEMIC_MANAGER; `PLATFORM_ADMIN` không có quyền dữ liệu thông báo của tenant. Kênh ngoài mới xếp hàng outbox, chưa gọi Zalo/email/SMS/push thật. Thông báo thời gian thực (tính năng 98, issue #170) dùng lại `notifications:read`: cấp vé WebSocket một lần gắn trung tâm/người dùng/phiên đăng nhập, socket chỉ nhận sự kiện hộp thư của chính người gọi, tối đa 5 kết nối sống/phiên và 10/người dùng; `PLATFORM_ADMIN` không có hộp thư tenant. Từ migration `0067_backup_overdue_alert`, vai hệ thống `PLATFORM_ADMIN` được cấp thêm `notifications:read` chỉ để đọc hộp thư/sở thích phạm vi nền tảng của chính mình (`center_id` NULL, cảnh báo sao lưu quá hạn FR-BACKUP-01/02) và kết nối WebSocket cùng phạm vi đó; `notifications:send`/`notification-templates:manage`/xem outbox vẫn không cấp, nên người vận hành nền tảng không gửi được vào hay xem được hàng đợi của bất kỳ trung tâm nào.

Đã triển khai hỏi đáp lớp học (GĐ4, issue #8, migration `0023_class_discussions`): `discussions:read`/`discussions:create` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (toàn trung tâm), TEACHER/TA (chỉ lớp dạy/trợ giảng) và STUDENT (chỉ lớp đang ghi danh) đúng hàng `discussions:read/create` ở trên; `discussions:moderate` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (toàn trung tâm) và TEACHER (chỉ lớp mình dạy) cho ghim/đóng/mở lại/xoá bài người khác/chấp nhận thay người hỏi. TA **không** được cấp `discussions:moderate`: quyền TA xác thực câu trả lời vẫn là câu hỏi mở mục 7 chờ chủ dự án chốt, nên TA chỉ trả lời trong lớp trợ giảng; người hỏi tự chấp nhận câu trả lời cho câu hỏi của mình bằng `discussions:create`. PARENT/EXAMINER không cấp; `PLATFORM_ADMIN` không có quyền dữ liệu hỏi đáp của tenant. Thông báo/realtime chưa triển khai. Đã triển khai bài giảng video chống tua + tiến độ học (GĐ4, issue #8, migration `0024_course_lessons_progress`): `lessons:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (toàn trung tâm), TEACHER/TA (bài đã xuất bản của khoá dạy/trợ giảng) và STUDENT (bài đã xuất bản của khoá đã xuất bản đang ghi danh qua lớp, mở khoá tuần tự); `lessons:create/update/delete` cấp SUPER_ADMIN + ACADEMIC_MANAGER như khoá học (TEACHER soạn nháp chờ phạm vi phân công khoá); `lesson-progress:read` cấp quản lý toàn trung tâm, TEACHER/TA khoá phụ trách, STUDENT của chính mình, PARENT chỉ con đã liên kết và không nhận `videoUrl`; `lesson-progress:update` (heartbeat) chỉ STUDENT, máy chủ tự tính hoàn thành ở 95% thời lượng và kẹp vị trí tua vượt mốc đã xem — biện pháp răn đe, không phải DRM. EXAMINER không cấp; `PLATFORM_ADMIN` không có quyền dữ liệu bài giảng/tiến độ của tenant. Đã triển khai hộp thư hỏi đáp tập trung + kho câu trả lời mẫu (GĐ4, issue #8, tính năng 25, migration `0026_qa_inbox_snippets`): `qa-inbox:read`/`qa-inbox:update`/`qa-snippets:read` cấp SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (toàn trung tâm) và TEACHER/TA (chỉ câu của lớp dạy/trợ giảng hoặc câu được giao cho mình; STUDENT/PARENT không vào hộp thư nhân sự); `qa-inbox:assign` cấp quản lý toàn trung tâm và TEACHER chỉ lớp mình dạy đúng hàng `inbox:read/delegate` ở trên, người nhận phải là TEACHER/TA đang hoạt động cùng trung tâm, ngoài phạm vi trả `QUESTION_NOT_FOUND`/`USER_NOT_FOUND`; `qa-snippets:create/update/delete` cấp quản lý (toàn thư viện trung tâm) và TEACHER (chỉ mẫu mình tạo), TA chỉ đọc/dùng mẫu để trả lời. TA vẫn **không** được kiểm duyệt/chấp nhận thay: quyền đó vẫn là câu hỏi mở mục 7 chờ chủ dự án chốt. SLA phản hồi đầu tiên 2 giờ từ lúc tạo câu hỏi; nhân sự trả lời dừng đồng hồ SLA. `PLATFORM_ADMIN` không có quyền dữ liệu hộp thư của tenant.

## 4. Quy tắc chống truy cập chéo phạm vi (IDOR) và leo thang quyền

1. **Kiểm tra ở từng đối tượng, từng thao tác.** Có quyền `resource:action` chưa đủ; service phải kiểm tra bản ghi đích thuộc phạm vi của người gọi trong cùng truy vấn/transaction. Áp dụng cho mọi phương thức (đọc, tạo, sửa, xóa mềm, phê duyệt, tải file, xuất dữ liệu, thao tác hàng loạt) và mọi đường vào (web, desktop, mobile, job nền, webhook nội bộ). Endpoint "anh em" (export/download/bulk/reset) không được lỏng hơn endpoint chính.
2. **Không tin định danh do client gửi.** `studentId`, `classId`, `campusId`, `parentId`, vai trò, giá tiền, trạng thái thanh toán, điểm và cờ hoàn thành trong body/query chỉ là dữ liệu đề xuất; máy chủ suy ra chủ thể từ token đã xác thực và kiểm tra quan hệ trong CSDL. Trường nhạy cảm ngoài danh sách cho phép (allowlist) của DTO bị bỏ qua hoặc từ chối, không gán hàng loạt (mass assignment) vào entity.
3. **Danh sách cũng phải lọc theo phạm vi.** Bộ lọc/tìm kiếm/sắp xếp do client gửi chỉ thu hẹp thêm trong phạm vi đã cấp, không mở rộng phạm vi. Tổng số bản ghi phân trang tính sau khi lọc phạm vi để không lộ số lượng dữ liệu ngoài phạm vi.
4. **Liên kết gián tiếp không tạo quyền.** Thấy id của đối tượng liên quan (hóa đơn trong hồ sơ, bài nộp trong lớp, file trong thông báo) không đồng nghĩa được truy cập đối tượng đó; mỗi lần truy cập kiểm tra lại quan hệ hiện tại. Liên kết phụ huynh–học viên, phân công lớp, phân công chấm bị thu hồi thì quyền mất ngay.
5. **UUID không thay thế phân quyền.** Khóa chính khó đoán chỉ giảm dò quét; vẫn phải kiểm tra phạm vi. Mã nghiệp vụ tuần tự (mã học viên, mã hóa đơn, mã chứng chỉ) không dùng làm bằng chứng quyền truy cập, trừ trang xác thực chứng chỉ công khai chỉ trả trường tối thiểu.
6. **Tách nhiệm vụ tài chính và quản trị.** Người tạo không tự phê duyệt bảng lương/hoàn tiền của chính mình; gán vai trò, khóa tài khoản, đặt lại mật khẩu, cấp/thu hồi chứng chỉ, sửa điểm sau công bố đều ghi nhật ký kiểm toán với người thực hiện, đối tượng, giá trị trước/sau đã che dữ liệu nhạy cảm.
7. **Hành động hàng loạt kiểm tra từng dòng.** Tạo học viên hàng loạt, điểm danh hàng loạt, xuất danh sách: dòng ngoài phạm vi bị loại/báo lỗi riêng, không vì một dòng hợp lệ mà ghi cả lô ngoài phạm vi. Kết quả trả về không lộ dữ liệu của dòng bị từ chối ngoài mã lỗi chung.

## 5. Xác thực và vòng đời token phục vụ phân quyền

- Access token JWT ngắn hạn + refresh token rotation thu hồi được theo thiết bị; mật khẩu băm Argon2id; 2FA bắt buộc cho `SUPER_ADMIN` và giáo vụ theo [backend-rules.md](../03-backend-data/backend-rules.md). Token desktop/mobile lưu kho bảo mật hệ điều hành.
- Máy chủ **ghim thuật toán ký** được phép, từ chối token không chữ ký hoặc thuật toán khác cấu hình; kiểm tra chữ ký bằng khóa máy chủ quản lý, không tin khóa/đường dẫn khóa do token tự khai. Kiểm tra `iss`, `aud`, `exp`, `nbf`, `sub` và loại token: access token không dùng thay refresh token, token đặt lại mật khẩu/kích hoạt/OTP chỉ dùng đúng mục đích, đúng tài khoản, một lần và hết hạn ngắn.
- Claim vai trò trong token chỉ là ảnh chụp tại thời điểm cấp. Thao tác nhạy cảm (quản trị, tài chính, điểm, xuất dữ liệu) kiểm tra trạng thái tài khoản/vai trò/phân công hiện tại trong CSDL; khóa tài khoản, thu hồi vai trò/phiên phải chặn yêu cầu tiếp theo.
- Đăng nhập, OTP, quên/đặt lại mật khẩu, kích hoạt có giới hạn tần suất và khóa tạm thời đếm nguyên tử ở máy chủ; thông điệp lỗi không phân biệt tài khoản có tồn tại hay không (xem [api-error-codes.md](../03-backend-data/api-error-codes.md)). Đổi email/SĐT/mật khẩu yêu cầu xác thực lại và thông báo cho kênh liên hệ cũ khi phù hợp.
- Mọi bề mặt dùng cùng API và cùng kiểm tra quyền; không tạo endpoint cũ/phụ cho desktop/mobile với kiểm tra lỏng hơn. Khi thêm version API mới, ma trận này áp dụng cho cả version cũ còn hỗ trợ.

## 6. Điều kiện nghiệp vụ đi kèm quyền

Có quyền vẫn phải thỏa điều kiện trạng thái và tính nguyên tử; vi phạm trả mã lỗi nghiệp vụ/xung đột, không ghi một phần:

| Thao tác | Điều kiện bắt buộc kiểm tra nguyên tử |
| --- | --- |
| Ghi danh/chuyển lớp | Lớp còn chỗ, học viên chưa ghi danh trùng, không trùng lịch học viên, học phí/chênh lệch xử lý cùng transaction; hai yêu cầu tranh ghế cuối chỉ một thành công. |
| Xếp/dời buổi học, học bù | Không trùng phòng, giảng viên/trợ giảng và học viên liên quan; kiểm tra và ghi trong cùng transaction có khóa/ràng buộc CSDL, không kiểm tra rồi ghi tách rời. |
| Áp mã giảm giá/thanh toán | Máy chủ tự tính tiền từ giá niêm yết và điều kiện mã; lượt dùng mã trừ nguyên tử; webhook xác thực chữ ký, chống phát lại và idempotent theo mã giao dịch. |
| Điểm danh/nộp bài/làm bài thi | Đúng cửa sổ thời gian, đúng buổi/bài, chống nộp trùng bằng ràng buộc duy nhất; sửa sau khóa sổ cần quyền cao hơn và lý do. |
| Phê duyệt chuyển lớp/bảo lưu/lương/hoàn tiền | Đối tượng còn ở trạng thái chờ duyệt, người duyệt khác người tạo khi yêu cầu tách nhiệm vụ; phê duyệt hai lần không nhân đôi tác dụng. |
| Cấp chứng chỉ | Đủ điều kiện hoàn thành tại thời điểm cấp; cấp lại/thu hồi có lịch sử, không tạo hai chứng chỉ hiệu lực trùng điều kiện. |

## 7. Câu hỏi mở cần chủ dự án chốt

- Quyền TA ngoài ba quyền đã chốt ở ADR-0011 (điểm danh thay, chấm bài, xem điểm) — duyệt, sửa hay bỏ từng nhóm còn lại: soạn bài tập nháp, ghi chú sư phạm, xác thực hỏi đáp, xem lương của mình, thông tin liên hệ, gửi thông báo.
- Ai phê duyệt lương, hoàn tiền, hủy hóa đơn và sửa học phí: cần vai trò kế toán riêng hay ủy quyền cho vai trò hiện có với tách nhiệm vụ.
- Phạm vi của `CLASS_COORDINATOR` theo cơ sở hay theo lớp được gán; `ACADEMIC_MANAGER` có xem chi tiết tài chính đến mức nào.
- Phụ huynh có được ghi danh/đóng học phí/gửi yêu cầu chuyển lớp thay con trong mọi độ tuổi hay chỉ học viên chưa đủ tuổi.
- Giảng viên có được xem thông tin liên hệ phụ huynh/học viên ngoài lớp mình dạy không; trường nào được che.
- Thời gian khóa sổ điểm danh/điểm và cấp quyền sửa sau khóa sổ.

## Checklist triển khai và kiểm thử phân quyền

- [ ] Seed vai trò/quyền khớp ma trận đã duyệt; ba quyền TA đã chốt (ADR-0011) được seed, quyền TA còn lại chỉ seed sau phê duyệt của chủ dự án.
- [ ] Mỗi endpoint khai báo `resource:action` trong OpenAPI và kiểm tra phạm vi ở service; không endpoint nào chỉ kiểm tra đăng nhập.
- [ ] Kiểm thử hai tài khoản cùng vai trò khác phạm vi cho từng resource: đọc/sửa/xóa/tải file/xuất dữ liệu của nhau đều bị chặn đúng 403/404.
- [ ] Kiểm thử leo thang: sửa body thêm vai trò/giá/trạng thái, đổi id trong path/body/query, dùng token hết hạn/thu hồi/sai mục đích đều bị chặn.
- [ ] Kiểm thử đồng thời: tranh ghế ghi danh, trùng phòng, dùng mã giảm giá lượt cuối, webhook gửi lại, phê duyệt hai lần.
- [ ] Nhật ký kiểm toán có đủ cho quản trị, tài chính, điểm và xuất dữ liệu; log không chứa mật khẩu/token/dữ liệu nhạy cảm đầy đủ.
- [ ] Giao diện ẩn/hiện theo quyền chỉ là trải nghiệm; tắt giao diện và gọi API trực tiếp vẫn bị backend chặn.


## Đề xuất quyền TA còn lại (đã chốt ADR-0012, 16/12/2026)

Ngoài ba quyền đã chốt ở ADR-0011 (điểm danh thay, chấm bài, xem điểm trong
lớp phụ trách), đề xuất TA được: xem lịch/lớp được gán, tải tài liệu lớp,
trả lời Q&A lớp phụ trách, tạo nháp nhận xét học viên (giáo viên duyệt mới
gửi), xem danh sách học viên lớp phụ trách ở mức tối thiểu. TA không được:
công bố điểm, sửa học phí/công nợ, xuất dữ liệu hàng loạt, xem dữ liệu lớp
khác, quản trị người dùng.

## Quyền tính năng 92–103 (dự kiến 17/12/2026; đã triển khai, đồng bộ 18/12/2026)

- `exam-client:use` STUDENT; `quiz-monitor:read/suspend/reassign/force-submit`
  TEACHER/EXAMINER phạm vi lớp/đề phụ trách, ACADEMIC_MANAGER toàn trung tâm.
  **Đã triển khai (tính năng 92, issue #164, migration
  `0063_exam_client`):** `exam-client:use` chỉ STUDENT cho phiên của chính
  mình (gắn đề đã công bố + ghi danh, hoặc lượt thi đang làm của chính
  mình; bắt đầu phiên mới đóng phiên đang hoạt động cũ là `abandoned`),
  thêm `exam-client:read` cho ACADEMIC_MANAGER/EXAMINER (toàn trung tâm)
  và TEACHER (chỉ lớp mình dạy) để giám sát phiên + nhật ký sự kiện, mở
  một phiên ghi kiểm toán. Giám sát phòng thi theo dự kiến
  `quiz-monitor:*` đã triển khai ở tính năng 93 dưới tên
  `exam-proctoring:read`/`manage` (xem mục dưới). SUPER_ADMIN/
  CLASS_COORDINATOR/TA/PARENT/PLATFORM_ADMIN không nhận quyền nào của
  tính năng 92.
- `paper-matrices:*`, `question-library:share` TEACHER/ACADEMIC_MANAGER;
  chia sẻ xuyên trung tâm cần SUPER_ADMIN duyệt.
- `teacher-groups:create/invite/approve` TEACHER/ACADEMIC_MANAGER; quyền
  trong lớp dùng chung theo vai trò được gán trong lớp, không nâng quyền
  toàn trung tâm. **Đã triển khai (tính năng 96, issue #168, migration
  `0056_teacher_groups_shared_classes`):** thêm `teacher-groups:read` và
  `shared-classes:read` cho SUPER_ADMIN (chỉ giám sát)/ACADEMIC_MANAGER/
  TEACHER, `shared-classes:manage` cho ACADEMIC_MANAGER/TEACHER; handler
  thu hẹp tiếp: mời/duyệt/quản lý thành viên chỉ chủ/quản trị nhóm hoặc
  ACADEMIC_MANAGER, lời mời chỉ người được mời chấp nhận/từ chối, cấp
  quyền lớp dùng chung chỉ ACADEMIC_MANAGER/giáo viên chính/người giữ
  quyền `admin` trong lớp (`view` xem, `grade` chấm, `admin` quản lý
  giáo viên dùng chung của đúng lớp đó). TA/EXAMINER/CLASS_COORDINATOR/
  STUDENT/PARENT/PLATFORM_ADMIN không nhận quyền nào.
- `trash:read/restore` ACADEMIC_MANAGER/SUPER_ADMIN; `trash:purge` chỉ
  SUPER_ADMIN, ghi kiểm toán.
- `devices:read/revoke` chính chủ và SUPER_ADMIN; ép phiên bản tối thiểu
  do PLATFORM_ADMIN cấu hình theo nền tảng. **Đã triển khai (tính năng
  101, issue #173, migration `0059_device_activation`):** thêm
  `devices:register` cùng `devices:read/revoke` cho mọi vai trò tenant
  (chỉ thiết bị của mình; thu hồi kết thúc phiên cùng loại thiết bị,
  thiết bị đã thu hồi không tự đăng ký lại), `devices:manage` và
  `app-versions:manage` chỉ SUPER_ADMIN — chính sách phiên bản tối thiểu
  theo từng trung tâm × nền tảng thay cho dự kiến PLATFORM_ADMIN ở trên,
  theo vai trò issue; chưa cấu hình tối thiểu thì không ai bị chặn,
  `forceUpdate` (bản vá bảo mật) trả `426 APP_VERSION_TOO_OLD`.
  PLATFORM_ADMIN không nhận quyền nào (dữ liệu tenant, ADR-0011).
- CAPTCHA & OTP chống lạm dụng. **Đã triển khai (tính năng 102, issue
  #174, migration `0060_captcha_exam_otp`):** `anti-abuse:read` cho mọi
  vai trò tenant (chính sách trung tâm mình), `anti-abuse:manage` chỉ
  SUPER_ADMIN (công tắc CAPTCHA đăng ký/đăng nhập bất thường + OTP thi
  quan trọng, mặc định tắt hết, ghi kiểm toán), `exam-otp:request/verify`
  chỉ STUDENT cho kỳ thi quan trọng của chính mình; cấp thử thách CAPTCHA
  là endpoint công khai cho khách đăng ký/đăng nhập (giới hạn tần suất
  auth), nhà cung cấp ngoài chưa cấu hình/lỗi thì dự phòng thử thách nội
  bộ, không chặn người dùng thật. PLATFORM_ADMIN không nhận quyền nào
  (dữ liệu tenant, ADR-0011).
- Phân tích câu hỏi sau thi. **Đã triển khai (tính năng 103, issue
  #175, migration `0061_item_analysis`):** `item-analysis:read` cho
  ACADEMIC_MANAGER/EXAMINER (toàn trung tâm) và TEACHER (chỉ lớp mình
  dạy; đề/lớp ngoài phạm vi trả `QUIZ_NOT_FOUND`/`CLASS_NOT_FOUND`).
  SUPER_ADMIN/PLATFORM_ADMIN không nhận quyền theo vai trò issue.
- Giám sát phòng thi thời gian thực. **Đã triển khai (tính năng 93,
  issue #165, migration `0062_exam_proctoring`):**
  `exam-proctoring:read`/`exam-proctoring:manage` cho
  ACADEMIC_MANAGER/EXAMINER (toàn trung tâm) và TEACHER (chỉ lớp mình
  dạy; đề/lớp/lượt ngoài phạm vi trả
  `QUIZ_NOT_FOUND`/`CLASS_NOT_FOUND`/`QUIZ_ATTEMPT_NOT_FOUND`). Tạm dừng
  đóng băng hạn nộp và chặn nộp bài, giao lại huỷ lượt cũ kèm lý do để cấp
  lượt mới, buộc nộp kèm lý do; mọi thao tác ghi kiểm toán.
  SUPER_ADMIN/CLASS_COORDINATOR/TA/STUDENT/PARENT/PLATFORM_ADMIN không
  nhận quyền theo vai trò issue.
- Ma trận đề (94), thư mục/nhãn/chia sẻ ngân hàng (95), gói luyện thi
  (99) và in đề giấy/gói offline (100). **Đã triển khai** (issue
  #166/#167/#171/#172, migration `0053`/`0054`/`0057`/`0058`): ma trận
  và tổ chức ngân hàng dùng quyền khảo thí hiện có theo phạm vi
  lớp/môn phụ trách (TEACHER lớp mình dạy, EXAMINER/ACADEMIC_MANAGER toàn
  trung tâm), chia sẻ chỉ trong cùng trung tâm theo mức đọc/dùng/sửa và
  thu hồi được, không chia sẻ xuyên trung tâm; `practice-packs:manage`
  chỉ SUPER_ADMIN/ACADEMIC_MANAGER, `practice-packs:read` cho
  CLASS_COORDINATOR/STUDENT/PARENT chỉ thấy gói mở bán, mua gói dùng
  `payments:create`/`payments:read` như mua khoá học; `offline-exams:manage`
  cho ACADEMIC_MANAGER/EXAMINER toàn trung tâm và TEACHER lớp mình dạy
  (tạo/thu hồi/tải gói/xuất đáp án tách riêng, ghi kiểm toán),
  `offline-exams:sync` cho STUDENT bài của chính mình hoặc nhân viên nêu
  học viên từ máy giám thị. PLATFORM_ADMIN không nhận quyền nào (dữ liệu
  tenant, ADR-0011).
- Thùng rác (97) và thông báo thời gian thực (98). **Đã triển khai**
  (issue #169/#170, migration `0055_trash_permissions`; 98 không
  migration mới): khôi phục cho SUPER_ADMIN/ACADEMIC_MANAGER, xoá vĩnh
  viễn chỉ SUPER_ADMIN kèm gõ lại mã/tên và chặn khi còn tham chiếu, mọi
  thao tác ghi kiểm toán kèm snapshot; WebSocket thông báo dùng quyền
  `notifications:read` của mọi vai trò tenant với vé dùng một lần gắn
  trung tâm/người dùng/phiên đăng nhập, sự kiện chỉ tới đúng người nhận
  trong cùng trung tâm.
