# Đặc Tả Yêu Cầu Phần Mềm (Software Requirements Specification - SRS)

> **Dự án:** LMS Center Platform (Hệ thống Quản lý Học tập, Giảng viên & Vận hành Đào tạo Đa hình thức)  
> **Tài liệu:** `docs/01-product/requirements.md`  
> **Phiên bản:** 1.11.0 (Backend Rust, 3 nền tảng web/desktop/mobile; tính năng bổ sung 32–91 ở mục 5, 92–103 ở mục 10; tổng danh mục 103 mục)  
> **Ngày cập nhật:** 18/12/2026 (đồng bộ trạng thái triển khai tới #204)  

---

## 1. Mục Đích & Phạm Vi Dự Án (Scope & Objectives)

Hệ thống **LMS Center Platform** là giải pháp phần mềm quản lý toàn diện dành cho các trung tâm đào tạo hiện đại với trọng tâm chuyên sâu là **Công nghệ Thông tin (CNTT)**, kết hợp mở rộng linh hoạt cho **Ngoại ngữ** và các bộ môn khác.

Hệ thống chạy trên **ba nền tảng dùng chung một backend Rust API và một codebase giao diện Vue**:

- **Web (Nuxt 4 + Nuxt UI v4):** bề mặt chính cho cả 8 vai trò, gồm trang công khai giới thiệu khoá học và xác minh chứng chỉ.
- **Desktop app (Tauri 2, Windows/macOS/Linux):** ưu tiên SUPER_ADMIN, ACADEMIC_MANAGER, CLASS_COORDINATOR và TEACHER làm việc cả ngày trên máy tính (bảng ca hôm nay, live cockpit, chấm bài, in báo cáo).
- **Mobile app (Tauri 2, iOS/Android; dự phòng Capacitor nếu spike không đạt):** ưu tiên STUDENT, PARENT, TEACHER, TA (lịch học, điểm danh QR, push notification, thanh toán VietQR, voice note).

Backend: **Rust (Axum + Tokio + sqlx + PostgreSQL)**, OpenAPI sinh bằng `utoipa`. Mọi định danh và comment trong code viết tiếng Anh; chuỗi hiển thị cho người dùng tiếng Việt, sẵn sàng i18n. Tài liệu này là đặc tả yêu cầu; hệ thống **đang triển khai theo giai đoạn, chưa deploy** (GĐ1–GĐ8, tính năng 92–103 ở #177–#188 và các lát cắt #189–#203 đã gộp vào `main`; chưa kiểm chứng đầu-cuối PostgreSQL/trình duyệt/Casso/Tauri thật), kế hoạch theo dõi tại [GitHub Project #12](https://github.com/users/thang1834/projects/12) và các issue của repo. Quy tắc giao diện ở [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md) và [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md); quy tắc backend ở [`backend-rules.md`](../03-backend-data/backend-rules.md); danh mục API ở [`api-specification.md`](../03-backend-data/api-specification.md).

Hệ thống giải quyết triệt để các bài toán vận hành thực tế:
- **Chuẩn hóa quản trị RBAC phân cấp:** Phân định rõ quyền hạn giữa Super Admin, Quản lý đào tạo (xếp lớp, đánh giá giáo viên), Chuyên viên vận hành lớp (chăm sóc học viên, điều phối), Giảng viên, Học viên và Phụ huynh.
- **Xếp lịch học linh hoạt:** Hỗ trợ lịch 1 buổi/tuần, nhiều buổi/tuần, dời ngày, đổi phòng/meet link, bù buổi học dễ dàng.
- **Phân định rõ 2 mô hình Học Trực Tuyến (Online Learning Taxonomy):**
  1. *Khóa học Online Tự học / Video đóng gói (Self-Paced / Recorded Courses):* Học qua video quay sẵn nhúng YouTube, cấm tua video, làm quiz và code Monaco, hỏi đáp theo timestamp.
  2. *Lớp học Online Trực tiếp & Hybrid (Virtual Live & Hybrid Classes):* Học theo lịch cố định với Giảng viên qua link phòng học trực tuyến (Google Meet/Zoom), điểm danh, nhắc lịch và nhận xét sau buổi.
- **Hệ thống Tin nhắn & Thông báo Tự động (Automated Notification Engine):** Tự động bắn thông báo/Zalo/SMS về sĩ số điểm danh sau N phút, thông báo nhận xét của giáo viên sau buổi học, và nhắc nhở lịch học trước 24h/2h kèm link lớp và dặn dò.
- **Cơ chế Chống tua Video (Anti-Seeking Video Player):** Ngăn học viên tua nhanh video lý thuyết để chống học đối phó; chỉ cho phép tua lại hoặc tua trong phạm vi đã xem; mở khóa tua tự do sau khi hoàn thành 100%.
- **Tự động hóa điểm danh hai chiều:** Điểm danh học viên lớp Offline, Online, Hybrid và Chấm công giáo viên (Timesheet).
- **Môi trường thực hành lập trình trực tuyến:** Tích hợp Monaco Code Editor cho môn CNTT, nộp link GitHub/zip, hỗ trợ ghi âm bài nói cho ngoại ngữ.
- **Kế thừa & Nâng cấp các tính năng tinh hoa từ Moodle & Frappe LMS:** Sổ điểm đa trọng số, Drip Content tuần tự, Timestamped Q&A, Ghi chú cá nhân, Chứng chỉ số xác thực công khai.

---

## 2. Các Tác Nhân Hệ Thống & Ma Trận Phân Cấp (Actors & Roles)

```mermaid
flowchart TD
    SuperAdmin["1. Super Admin (Chủ trung tâm / Giám đốc)"]
    AcademicMgr["2. Academic Manager (Quản lý Đào tạo / Giáo vụ trưởng)"]
    ClassCoord["3. Class Coordinator (Chuyên viên Vận hành lớp & CSKH)"]
    Teacher["4. Giảng viên chính (Lead Teacher)"]
    TA["5. Trợ giảng - Tùy chọn (Teaching Assistant - Optional)"]
    Examiner["6. Giám khảo / Hội đồng chuyên môn (Examiner / Judge / Reviewer)"]
    Student["7. Học viên (Student)"]
    Parent["8. Phụ huynh (Parent)"]

    SuperAdmin --> AcademicMgr
    SuperAdmin --> ClassCoord
    AcademicMgr --> |Xếp lớp, Lịch dạy, Đánh giá| Teacher
    AcademicMgr --> |Phân công tùy chọn| TA
    AcademicMgr --> |Mời chấm đồ án / Thuyết trình| Examiner
    ClassCoord --> |Đồng hành, Chăm sóc, Nhắc nhở| Student
    ClassCoord --> |Báo cáo chuyên cần, Hỗ trợ| Parent
    Teacher --> |Giảng dạy, Điểm danh, Chấm bài| Student
    TA -.-> |Hỗ trợ kỹ thuật, giải đáp code| Student
    Examiner --> |Chấm điểm đồ án, review dự án| Student
    Student -.-> Parent
```

### Chi tiết vai trò:
1. **Super Admin (Chủ trung tâm / Quản trị viên cấp cao):** Toàn quyền cấu hình hệ thống, quản lý tài chính, phân quyền các Role trong bảng `roles` và `permissions`.
2. **Academic Manager (Quản lý Đào tạo / Giáo vụ trưởng):**
   - Tạo khóa học, phân công giảng viên chính, chỉ định trợ giảng (nếu lớp yêu cầu) và mời hội đồng giám khảo.
   - Xếp lớp học, thiết lập thời khóa biểu định kỳ và xử lý dời lịch/bù buổi.
   - Đánh giá chất lượng giảng viên (Teacher Evaluation / Audit), duyệt giáo án và tài liệu khóa học.
3. **Class Coordinator / Operations & Care (Chuyên viên Vận hành lớp & Chăm sóc học viên):**
   - Mỗi lớp học có 1 Chuyên viên vận hành đồng hành cùng Giảng viên.
   - Nhận cảnh báo tức thời khi giáo viên đi trễ/chưa vào lớp để can thiệp kịp thời.
   - Theo dõi chuyên cần buổi học, trực tiếp liên hệ học sinh vắng hoặc đi trễ.
   - Ghi nhận `coordinatorNote` (lý do nghỉ ốm, hoàn cảnh học sinh) gửi cho Phụ huynh.
   - Đôn đốc học viên nộp BTVN trước deadline, tiếp nhận và giải quyết phản hồi về chất lượng buổi học.
4. **Giảng viên chính (Lead Teacher):**
   - Xem thời khóa biểu cá nhân, Check-in / Check-out ca dạy để chấm công.
   - Điểm danh học sinh lớp Hybrid (Offline/Online), upload tài liệu bài học, giao BTVN và chấm điểm theo rubric.
5. **Trợ giảng - Tùy chọn (Teaching Assistant - Optional):**
   - Là vai trò **tùy chọn (không bắt buộc)** trong cấu hình lớp học. Tùy quy mô lớp (lớp đông trên 15 học viên CNTT) hoặc cấp độ, lớp học có thể có hoặc không có Trợ giảng.
   - Hỗ trợ giải đáp thắc mắc bài tập code trên lớp, hỗ trợ điểm danh và theo dõi thực hành.
6. **Giám khảo / Hội đồng chuyên môn (Examiner / Judge / Reviewer):**
   - Chuyên gia, giảng viên cao cấp hoặc đối tác doanh nghiệp được mời tham gia vào các buổi bảo vệ đồ án tốt nghiệp (Capstone Project), thi thuyết trình hoặc thi vấn đáp cuối khóa.
   - Đăng nhập vào cổng chấm thi, xem sản phẩm/code của học sinh, chấm điểm theo Rubric tiêu chí và nhập nhận xét chuyên môn độc lập.
7. **Học viên (Student):**
   - Mua trực tiếp các khóa học trực tuyến (khóa học miễn phí hoặc trả phí qua VietQR/Thẻ).
   - Xem lịch học, học bài giảng YouTube chống tua, tải tài liệu bài học.
   - Làm BTVN CNTT trực tiếp trên Monaco Code Editor hoặc nộp link GitHub / file ghi âm.
   - Xem điểm số, nhận xét và thanh toán học phí qua mã VietQR.
8. **Phụ huynh (Parent):**
   - Theo dõi chuyên cần từng buổi, điểm số bài tập và nhận xét của thầy cô.
   - Nhận thông báo học phí và quét mã VietQR thanh toán.

---

## 3. Yêu Cầu Chức Năng Chi Tiết (Functional Requirements)

### Phân hệ 1: Quản Trị Hệ Thống, Người Dùng, Cấu Hình Website & Phân Quyền Hạt Nhân (SUPER_ADMIN Portal)

- **FR-USER-01 (Quản trị Người Dùng Toàn Diện - User Management):**
  - Quản trị viên cấp cao (SUPER_ADMIN) quản lý danh sách toàn bộ người dùng trong hệ thống (Học viên, Phụ huynh, Giảng viên, Trợ giảng, Giám khảo, Vận hành lớp, Quản lý đào tạo).
  - Tìm kiếm theo Họ tên, Email, Số điện thoại, Mã học sinh; Lọc theo Vai trò và Trạng thái hoạt động.
  - CRUD User: Tạo tài khoản nhân sự mới, chỉnh sửa thông tin, đặt lại mật khẩu, kích hoạt hoặc vô hiệu hóa (`isActive = false`).
  - Gán và thu hồi linh hoạt 1 hoặc nhiều vai trò cho từng người dùng (Multi-Role Support).
  - Áp dụng xóa mềm (Soft Delete) có lưu vết `deleted_at`, `deleted_by`; nghiêm cấm xóa vật lý (Hard Delete).
- **FR-RBAC-01 (Quản lý Roles & Permissions):**
  - CSDL sử dụng các bảng `roles`, `permissions`, `role_permissions`, `user_roles`.
  - Super Admin có thể tạo thêm role mới (ví dụ: "Nhân viên Tư vấn Tuyển sinh", "Kế toán Thu ngân") và tick chọn các permissions chi tiết theo từng phân hệ (`classes.create`, `payroll.approve`, `settings.edit`...).
- **FR-WEB-01 (Quản lý Thương hiệu & Giao diện Website - Whitelabel Branding Settings):**
  - Super Admin có thể tùy biến toàn bộ nhận diện thương hiệu của trung tâm mà không cần can thiệp mã nguồn:
    - **Logo & Biểu tượng:** Tải lên logo Header (hỗ trợ logo nền sáng và nền tối), thay đổi icon favicon trình duyệt (`faviconUrl`).
    - **Tùy biến Màu sắc Giao diện:** Thiết lập mã màu nền Header (`headerBgColor`), màu chữ Header (`headerTextColor`), màu nền Footer (`footerBgColor`), màu chữ Footer (`footerTextColor`), màu nhấn thương hiệu (`primaryColor` tuân thủ bảng màu chuẩn không dùng tím của `DESIGN.md`).
    - **Thông tin Website:** Tên hệ thống / Trung tâm (`siteTitle`), slogan (`siteTagline`), nội dung bản quyền Footer (`footerCopyright`).
    - **Thông tin Liên hệ:** Hotline, email hỗ trợ, địa chỉ trụ sở/cơ sở đào tạo, danh sách mạng xã hội (Facebook, YouTube, Zalo, TikTok).
    - **Tối ưu SEO:** Meta Title, Meta Description, ảnh chia sẻ mạng xã hội (OG Image).
- **FR-INT-01 (Cấu hình Tích hợp & Cổng Thanh toán):**
  - Cấu hình tài khoản ngân hàng thụ hưởng VietQR (Mã ngân hàng, Số tài khoản, Tên chủ tài khoản, Cú pháp chuyển khoản mặc định).
  - Cấu hình Webhook Secret tiếp nhận thông báo chuyển khoản tự động qua **Casso** (ADR-0011).
  - Cấu hình Zalo OA (App ID, Secret Key, Template IDs cho tin nhắn điểm danh, nhắc lịch, cảnh báo GV trễ) và Email SMTP — hai kênh thông báo thật đầu tiên theo ADR-0011; SMS/push triển khai sau.
  - Cấu hình máy chủ gửi Email SMTP (Host, Port, Username, Password, Sender Name).
- **FR-AUDIT-01 (Nhật ký Kiểm toán Hệ thống - System Audit Logs):**
  - Tự động ghi vết toàn bộ các hành động nhạy cảm trong hệ thống (ai sửa điểm số, ai duyệt bảng lương, ai dời lịch học, ai gán quyền).
  - Bảng log lưu thông tin: `actor_id`, `action`, `resource_type`, `resource_id`, `diff_json`, `ip_address`, `user_agent`, `created_at`.
  - Super Admin có giao diện tra cứu và xuất báo cáo kiểm toán.

---

### Phân hệ 2: Xếp Lớp & Lịch Học Linh Hoạt (Flexible Scheduling Engine)

- **FR-SCH-01 (Quy tắc lịch lặp lại - Recurrence Rule):**
  - Khi mở lớp, Quản lý Đào tạo cấu hình lịch học:
    - *1 buổi/tuần:* Ví dụ sáng Chủ Nhật (08:30 - 11:30).
    - *Nhiều buổi/tuần:* Ví dụ T2-T4-T6 (19:30 - 21:30) hoặc T3-T5 (18:00 - 20:00).
  - Hệ thống tự động sinh toàn bộ danh sách các buổi học (`class_sessions`) cho cả khóa học.
- **FR-SCH-02 (Tùy biến & Dời lịch từng buổi - Rescheduling):**
  - Quản lý Đào tạo hoặc Chuyên viên Vận hành lớp có thể:
    - **Dời ngày học:** Đổi ngày buổi học sang ngày khác, hệ thống lưu `originalDate` và `rescheduleReason`.
    - **Đổi giờ học / Đổi phòng:** Chuyển ca học sang phòng khác nếu phòng cũ bảo trì.
    - **Đổi link Meet:** Cập nhật link Google Meet riêng cho buổi đó nếu cần.
    - **Bù buổi học:** Thêm buổi học phát sinh vào khóa học.
  - Tự động gửi thông báo cập nhật lịch học tới Giảng viên, Học viên và Phụ huynh.
- **FR-SCH-03 (Phân công Giảng viên dạy thay):** Khi giảng viên chính có việc bận, Quản lý Đào tạo có thể gán `assignedTeacherId` là một giáo viên khác chỉ riêng cho buổi học đó, hệ thống tự động ghi nhận công dạy buổi đó cho giáo viên dạy thay.

---

### Phân hệ 3: Vận Hành Lớp Học & Chăm Sóc Học Viên (Class Operations & Student Care)

- **FR-OPS-01 (Mô hình Tam Giác Lớp Học):** Mỗi lớp học được quản lý bởi bộ 3:
  1. *Giảng viên chính:* Chịu trách nhiệm chuyên môn & bài giảng.
  2. *Trợ giảng (TA):* Hỗ trợ kỹ thuật, giải đáp bài tập code cho học viên.
  3. *Chuyên viên Vận hành (Class Coordinator):* Quản lý kỷ luật, sĩ số, chăm sóc học viên và phụ huynh.
- **FR-OPS-02 (Ghi chú Chăm sóc Học viên - Student Care Log):**
  - Khi học sinh vắng mặt hoặc đi trễ, Chuyên viên Vận hành vào danh sách lớp xem thông tin liên hệ và gọi điện thoại.
  - Nhập `coordinatorNote` (ví dụ: "Đã liên hệ mẹ, bạn bị sốt xin nghỉ buổi 3, đã gửi link video xem lại").
  - Phụ huynh và Giáo vụ xem được lịch sử chăm sóc này.
- **FR-OPS-03 (Đôn đốc nộp bài tập):** Chuyên viên Vận hành có màn hình theo dõi tiến độ nộp BTVN của cả lớp, tự động lọc danh sách các học viên chưa nộp bài khi còn 24h trước deadline để gửi tin nhắn nhắc nhở.

---

### Phân hệ 4: Đánh Giá Chất Lượng Giáo Viên (Teacher Quality Evaluation)

- **FR-EVAL-01 (Đánh giá từ Quản lý Đào tạo - Academic Audit):**
  - Quản lý Đào tạo dự giờ hoặc kiểm tra định kỳ chất lượng lớp học.
  - Đánh giá giảng viên theo các tiêu chí: Kiến thức chuyên môn, Kỹ năng sư phạm, Mức độ tương tác với học viên, Tác phong đúng giờ (dựa trên dữ liệu check-in/out).
  - Lưu trữ kết quả và tính điểm KPI của giảng viên.
- **FR-EVAL-02 (Khảo sát học viên cuối khóa - Student Feedback Survey):**
  - Cuối khóa học hoặc định kỳ giữa kỳ, học viên làm form khảo sát ẩn danh đánh giá giáo viên và trợ giảng (chấm điểm sao từ 1-5 và nhận xét góp ý).
  - Hệ thống tự động tổng hợp báo cáo điểm hài lòng của giảng viên để Ban Giám đốc trung tâm xem xét thù lao và khen thưởng.

---

### Phân hệ 5: Các Tính Năng Kế Thừa & Nâng Cấp Từ Moodle (Moodle-Inspired Features)

Dưới đây là các tính năng tinh hoa từ hệ thống Moodle được chọn lọc và tinh gọn cho trải nghiệm trung tâm đào tạo:

| Tính Năng Moodle | Cơ Chế Ứng Dụng Trong Hệ Thống LMS Của Chúng Ta | Giá Trị Mang Lại Cho Trung Tâm |
| :--- | :--- | :--- |
| **1. Activity Completion & Drip Content** | Cấu hình bài học tuần tự: Học viên phải xem video YouTube đạt $\ge 80\%$ thời lượng hoặc nộp xong BTVN bài trước thì bài học tiếp theo mới tự động mở khóa. | Tránh học viên học nhảy cóc, đảm bảo lộ trình tiếp thu kiến thức bài bản. |
| **2. Weighted Gradebook (Sổ điểm đa trọng số)** | Cho phép Quản lý Đào tạo cấu hình trọng số điểm cho từng khóa học (ví dụ: Chuyên cần 10%, BTVN 30%, Thi giữa kỳ 20%, Đồ án cuối kỳ 40%). Hệ thống tự động tính điểm tổng kết. | Đánh giá năng lực học viên toàn diện, chuẩn hóa xếp loại tốt nghiệp (Xuất sắc, Giỏi, Khá, Trung bình). |
| **3. Question Bank & Random Quiz** | Ngân hàng câu hỏi trắc nghiệm chia theo chuyên đề và mức độ khó (Dễ, Trung bình, Khó). Khi học viên làm bài kiểm tra, hệ thống tự động bốc ngẫu nhiên câu hỏi theo cấu trúc đề để chống nhìn bài nhau. | Hỗ trợ thi chứng chỉ đầu ra, kiểm tra định kỳ tự động chấm điểm ngay tức thì. |
| **4. Course Template Cloning (Nhân bản khóa học)** | Quản lý Đào tạo khi mở lớp mới chỉ cần nhấn nút "Nhân bản khóa học" (Clone Course): toàn bộ Module, Bài giảng YouTube, Tài liệu slide và BTVN mẫu được sao chép sang lớp mới chỉ trong 2 giây. | Tiết kiệm 95% thời gian giáo vụ nhập liệu khi mở khóa mới hàng tháng. |
- **FR-EVAL-03 (Đánh giá giáo viên theo từng buổi học từ học sinh - Per-Session Feedback):**
  - Sau khi buổi học kết thúc hoặc trong vòng 24h, khi học sinh truy cập hệ thống sẽ xuất hiện form đánh giá nhanh buổi học (thao tác dưới 15 giây):
    - Đánh giá sao Giảng viên (1 đến 5 sao).
    - Đánh giá sao Trợ giảng (1 đến 5 sao, nếu có).
    - Mức độ tiếp thu bài học (`POOR`, `AVERAGE`, `GOOD`, `EXCELLENT`).
    - Tốc độ giảng dạy (`TOO_SLOW`, `JUST_RIGHT`, `TOO_FAST`).
    - Nhận xét ẩn danh (tùy chọn).
  - Dữ liệu thống kê được cập nhật ngay lập tức cho Quản lý Đào tạo và Chuyên viên Vận hành lớp. Nếu một buổi học có điểm trung bình $< 3.5$ sao hoặc nhiều học sinh báo "Không hiểu bài / Dạy quá nhanh", hệ thống lập tức gắn cờ cảnh báo đỏ để trung tâm can thiệp và hỗ trợ học sinh ngay trong tuần.

---

### Phân hệ 6: Tính Năng Khóa Học Online Chuyên Sâu (Kế Thừa Từ Frappe LMS)

Tham khảo từ kiến trúc hiện đại của **Frappe LMS** (`https://github.com/frappe/lms`), hệ thống tích hợp các tính năng tối ưu trải nghiệm học online:

| Tính Năng Frappe LMS | Ứng Dụng Trong Hệ Thống LMS Của Chúng Ta | Lợi Ích Trực Tiếp |
| :--- | :--- | :--- |
| **1. In-Lesson Timestamped Q&A** | **Hỏi đáp gắn mốc thời gian video bài giảng:** Học viên có thể đặt câu hỏi ngay tại phút/giây thứ $T$ của video YouTube. Giảng viên hoặc trợ giảng bấm vào câu hỏi là video tự động tua tới đúng đoạn đó để xem ngữ cảnh và trả lời. Giảng viên có nút tích xanh xác nhận *"Câu trả lời chuẩn xác"*. | Loại bỏ việc học sinh hỏi chung chung "thầy ơi đoạn đó em không hiểu", tiết kiệm 80% thời gian trao đổi. |
| **2. Personal Course Notes** | **Ghi chú cá nhân trong khi học:** Học viên có khung ghi chú riêng tư ngay cạnh video bài giảng, lưu tự động kèm mốc thời gian video. Học viên có thể xem lại toàn bộ ghi chú của khóa học hoặc xuất ra file Markdown/PDF. | Tăng tính chủ động ghi chép và ghi nhớ kiến thức của học viên khi học online. |
| **3. Public Verifiable Certificate** | **Chứng chỉ số có URL xác thực công khai:** Khi học sinh hoàn thành khóa học và đạt chuẩn đầu ra, hệ thống tự động sinh chứng chỉ PDF kèm một mã định danh duy nhất và đường dẫn công khai `/verify/[certificateCode]` để nhà tuyển dụng xác minh trực tiếp. | Tăng uy tín thương hiệu của trung tâm, học viên dễ dàng đính kèm vào CV hoặc chia sẻ lên LinkedIn. |
| **4. Cohort Batches & Self-Paced Blending** | **Mô hình học kết hợp Đợt (Batch) và Tự học:** Khóa học online được tổ chức theo từng Batch (khóa khai giảng). Học viên có thể xem trước các video lý thuyết theo nhịp độ cá nhân (Self-paced), sau đó tham gia các buổi thực hành / giải đáp trực tiếp theo lịch cố định của Batch. | Tối ưu hóa thời lượng giảng dạy của giáo viên, học viên chủ động học trước lý thuyết để dành trọn vẹn giờ học trực tuyến cho thực hành. |

---

### Phân hệ 7: Hệ Thống Tin Nhắn & Thông Báo Tự Động (Automated Notification Engine)

Hệ thống cung cấp một engine gửi tin nhắn đa kênh (Zalo ZNS, SMS, Web Push, Email và In-App Notification) hoạt động theo các trigger nghiệp vụ tự động:

- **FR-NOTIF-01 (Cảnh báo điểm danh sau N phút - Attendance Broadcast):**
  - Cấu hình linh hoạt theo lớp học: `attendanceAlertMinutes` (mặc định $N = 15$ phút sau giờ vào lớp).
  - Khi hết $N$ phút, hệ thống tự động kiểm tra bảng `session_attendances`:
    - **Trường hợp lớp còn vắng học viên:** Tự động gửi thông báo tổng hợp tới Giảng viên và Chuyên viên Vận hành lớp: *"Lớp [Mã lớp] hiện có mặt X/Y bạn, vắng Z bạn: [Danh sách tên học sinh vắng]"*. Đồng thời tự động gửi tin nhắn đến từng Phụ huynh của học sinh vắng: *"Kính gửi phụ huynh, buổi học [Mã lớp] đã bắt đầu lúc [Giờ], hiện hệ thống chưa ghi nhận bé [Tên] có mặt tại lớp. Vui lòng kiểm tra hoặc liên hệ Chuyên viên Vận hành [SĐT]"*.
    - **Trường hợp lớp đi đủ:** Tự động gửi thông báo xác nhận: *"Lớp [Mã lớp] đã đủ quân số 100% (X/X học viên). Chúc thầy cô và các bạn có buổi học hiệu quả!"*.
- **FR-NOTIF-02 (Tự động gửi nhận xét buổi học tới Phụ huynh & Học sinh - Teacher Feedback Dispatch):**
  - Ngay sau khi Giảng viên hoàn tất nhập nhận xét và lưu sổ buổi học (`session_attendances.teacherNotes`, `attitudeRating`), hệ thống kích hoạt trigger tự động định dạng và gửi tin nhắn/Zalo ZNS tới Phụ huynh & Học sinh:
    - *Nội dung:* *"Trung tâm xin gửi nhận xét buổi học ngày [Ngày] môn [Tên môn] của bé [Tên]: Thái độ: [Chăm chú/Tích cực], Thực hành trên lớp: [Đạt/Cần cố gắng thêm], Dặn dò từ Thầy/Cô: [Lời dặn] - Xem chi tiết tại [Link]"*.
- **FR-NOTIF-03 (Nhắc nhở buổi học sắp diễn ra - Upcoming Class Reminder):**
  - Hệ thống chạy tiến trình định kỳ (Cron / Scheduled Job) quét các buổi học sắp tới:
    - **Nhắc trước 24 giờ (1 ngày):** Gửi thông báo nhắc lịch học, thời gian, phòng học và danh mục dặn dò (`preparationNotes`: ví dụ mang laptop sạc đầy, cài đặt môi trường NodeJS/Python, hoặc nộp bài tập còn nợ).
    - **Nhắc trước 2 giờ (hoặc tùy biến theo setting):** Gửi nhắc nhở khẩn, đính kèm link phòng học ảo (Google Meet / Zoom URL) nếu là lớp Online hoặc Hybrid.
- **FR-NOTIF-04 (Cảnh báo Giảng viên đi muộn / chưa vào lớp sau M phút - Teacher Late Alert):**
  - Cấu hình ngưỡng thời gian: `teacherLateAlertMinutes` (mặc định $M = 10$ phút sau giờ bắt đầu ca học).
  - Định kỳ mỗi phút, Worker kiểm tra các ca học đang diễn ra (`IN_PROGRESS` hoặc vừa qua giờ `startTime` $M$ phút):
    - Nếu Giảng viên chính chưa Check-in hoặc chưa bấm "Vào lớp" (`teacher_attendance.checkInTime` IS NULL):
    - **Hành động 1 (Tức thì với Giảng viên):** Gửi tin nhắn SMS / Zalo ZNS / High-priority App Push: *"Thầy/Cô có ca dạy lớp [Mã lớp] bắt đầu lúc [Giờ], hiện đã quá 10 phút, vui lòng check-in hoặc liên hệ Hotline Giáo vụ"*.
    - **Hành động 2 (Cảnh báo Quản lý):** Bắn cờ đỏ và tin nhắn khẩn cấp tới Quản lý Đào tạo (Academic Manager) và Chuyên viên Vận hành lớp (Class Coordinator): *"CẢNH BÁO: Giảng viên [Tên GV] chưa vào lớp [Mã lớp] (Phòng [Phòng] / Link [MeetUrl]) sau 10 phút. Đề nghị Vận hành liên hệ kiểm tra ngay!"*.

---

### Phân hệ 8: Trình Phát Video Chống Tua Cho Khóa Học Tự Học (Anti-Seeking Video Player)

Nhằm đảm bảo học viên thực sự tiếp thu kiến thức và không "học đối phó", trình phát video nhúng YouTube trong các khóa học online đóng gói (Self-Paced) được trang bị cơ chế kiểm soát tiến độ nghiêm ngặt:

- **FR-VID-01 (Cấm tua nhanh - Block Forward Seeking):**
  - Hệ thống lưu trữ biến trạng thái `maxWatchedSeconds` (thời điểm xem xa nhất mà học viên đã thực sự theo dõi).
  - Học viên **không được phép tua nhanh vượt quá `maxWatchedSeconds`**. Mọi thao tác click chuột trên thanh tiến trình (progress bar) tới vị trí tương lai đều bị chặn và trình phát tự động đưa về mốc thời gian xem hợp lệ gần nhất.
  - Học viên **được phép tua lùi (Seek Backward)** tự do để xem lại kiến thức cũ bất cứ lúc nào.
- **FR-VID-02 (Heartbeat & Chống gian lận Client-Side - Anti-Cheat Heartbeat):**
  - Trong quá trình phát video, client gửi heartbeat mỗi $5$ giây về API `POST /api/courses/[id]/lessons/[lessonId]/heartbeat` kèm thời lượng thực tế đã xem.
  - Backend kiểm tra tính hợp lệ: Nếu mốc thời gian xem giữa 2 lần heartbeat tăng đột biến bất thường (ví dụ học viên can thiệp DevTools chỉnh `currentTime` nhảy cóc $5$ phút chỉ trong $2$ giây), hệ thống từ chối cập nhật và ghi nhận cờ gian lận.
- **FR-VID-03 (Mở khóa tua tự do sau khi hoàn thành 100% - Unlock Seeking Upon Completion):**
  - Khi học viên đã xem video đạt $\ge 95\%$ thời lượng bài giảng (hoặc 100% tùy cấu hình), bài học được ghi nhận trạng thái `isCompleted = true`.
  - Từ thời điểm này trở đi, học viên được cấp quyền `allowFreeSeeking = true` để tự do tua nhanh/chậm mọi đoạn video phục vụ ôn tập và tra cứu.

---

### Phân hệ 9: Phân Định Rõ Ràng 2 Mô Hình Khóa Học Trực Tuyến (Dual Online Learning Paradigms)

Hệ thống hỗ trợ song song và phân tách mạch lạc hai hình thức học tập trực tuyến đáp ứng trọn vẹn nhu cầu của trung tâm:

| Tiêu Chí So Sánh | 1. Khóa Học Online Đóng Gói (Self-Paced Online Course) | 2. Lớp Học Online Trực Tiếp & Hybrid (Virtual Live & Hybrid Classes) |
| :--- | :--- | :--- |
| **Bản chất đào tạo** | Học viên tự học theo nhịp độ cá nhân qua video bài giảng thu sẵn (Video On-Demand). | Lớp học tương tác thời gian thực với Giảng viên & Trợ giảng qua phòng học trực tuyến. |
| **Thời khóa biểu** | Không có lịch cố định. Học viên chủ động học bất kỳ lúc nào 24/7. | Có lịch học định kỳ cố định (ví dụ: T3-T5 lúc 19:30 - 21:30). |
| **Trải nghiệm Video** | Nhúng YouTube Player có **cơ chế cấm tua video**; tích hợp hỏi đáp Timestamped Q&A và Ghi chú cá nhân. | Giảng dạy trực tiếp qua link phòng học ảo (`meetingUrl`: Google Meet / Zoom / MS Teams); buổi học có thể ghi hình lại để học sinh xem lại sau. |
| **Quy trình Điểm danh** | Không áp dụng điểm danh theo ca; tiến độ được đo bằng % video đã xem và số bài tập/quiz đã nộp. | **Bắt buộc điểm danh từng buổi:** Check-in qua web / OTP phòng học ảo / Giáo viên điểm danh tay; kích hoạt cảnh báo vắng sau 15 phút. |
| **Chăm sóc & Nhắc nhở** | Hệ thống tự động gửi email/thông báo khi học viên không đăng nhập quá 7 ngày. | **Tự động nhắc lịch học trước 24h/2h** kèm link Meet; gửi nhận xét của giáo viên sau mỗi buổi học về cho phụ huynh. |
| **Chứng nhận hoàn thành** | Hoàn thành tất cả bài học tuần tự (Drip content) + đạt điểm Quiz $\ge 80\%$. | Dựa trên sổ điểm tổng kết đa trọng số (Chuyên cần $\ge 80\%$, BTVN, Thi giữa kỳ, Đồ án cuối khóa). |

---

### Phân hệ 10: Mua Trực Tiếp Khóa Học Trực Tuyến (Course Store & Direct Enrollment)

Cổng hiển thị và phân phối trực tiếp khóa học trực tuyến (Self-Paced) cho học viên và khách vãng lai:

- **FR-CRS-01 (Duyệt danh mục & Thông tin khóa học):**
  - Trang Store hiển thị danh sách khóa học với bộ lọc theo chủ đề (CNTT, Ngoại ngữ, Kỹ năng mềm).
  - Phân loại rõ ràng 2 trạng thái tài chính: **Miễn Phí (`isFree = true`, Giá = 0đ)** và **Có Phí (`isFree = false`, Giá > 0đ)**.
- **FR-CRS-02 (Đăng ký học ngay với Khóa Miễn Phí - 1-Click Free Enrollment):**
  - Học viên đã đăng nhập chỉ cần click nút **"Đăng ký học ngay (Free)"**.
  - Backend tự động khởi tạo bản ghi `enrollments` với trạng thái `ACTIVE` trong vòng 1 giây, mở khóa toàn bộ bài học nhập môn mà không cần qua giỏ hàng hay cổng thanh toán.
- **FR-CRS-03 (Mua khóa học trả phí & Thanh toán VietQR Động - Instant Direct Checkout):**
  - Học viên nhấn **"Mua khóa học"** -> Hệ thống tạo đơn hàng và sinh mã VietQR Napas247 động với số tiền chính xác và cú pháp chuyển khoản định danh duy nhất (ví dụ: `LMS CRS [EnrollmentCode]`).
  - Hỗ trợ thanh toán nhanh bằng ứng dụng ngân hàng di động hoặc thẻ Visa/Mastercard.
- **FR-CRS-04 (Tự động kích hoạt khóa học qua Webhook Ngân Hàng - Auto-Fulfillment):**
  - Khi người dùng quét mã VietQR và hoàn tất chuyển khoản, cổng thanh toán/ngân hàng gửi Webhook về Backend `POST /api/v1/webhooks/payment`.
  - Hệ thống kiểm tra số tiền và nội dung chuyển khoản trong vòng dưới 3 giây, tự động kích hoạt `enrollment.status = ACTIVE`, gửi email biên lai thanh toán và thông báo In-app chào mừng học viên vào học.
  - Đã triển khai GĐ8 (issue #12, migration `0049_course_checkout`): cửa hàng khoá học `/dashboard/store` liệt kê khoá đã xuất bản phân biệt miễn phí/có phí; khoá miễn phí ghi danh 1-click tạo `course_enrollments` active ngay (bấm lại trả bản ghi cũ), khoá trả phí tạo đơn máy chủ tự tính tiền, áp tối đa một mã giảm giá trừ lượt nguyên tử cùng transaction tạo đơn (FR-DISC-02), sinh VietQR Napas247 động đúng số tiền sau giảm với nội dung `LMS CRS...` chứa mã đơn duy nhất; webhook Casso `POST /api/v1/webhooks/payment` xác thực bí mật/chữ ký HMAC, idempotent theo mã giao dịch nhà cung cấp, sai số tiền/sai tài khoản/đơn hết hạn không kích hoạt mà ghi nhật ký đối soát, khớp thì chuyển đơn `paid` + kích hoạt ghi danh đúng một lần trong cùng transaction. Giả định tường minh chờ chủ dự án chốt: một tài khoản ngân hàng thụ hưởng cho mỗi bản triển khai cấu hình qua biến môi trường (chưa theo từng trung tâm), hạn đơn mặc định 30 phút áp dụng lười khi đọc/checkout/webhook (chưa job nền), lượt mã giảm giá của đơn hết hạn chưa thanh toán chưa tự hoàn, định dạng webhook theo Casso v2 và tài khoản ảo chưa hỗ trợ, hoàn tiền/email biên lai/thông báo chào mừng chưa làm; thanh toán thẻ Visa/Mastercard chưa làm.

---

### Phân hệ 11: Hội Đồng Giám Khảo & Chấm Đồ Án Tốt Nghiệp (Examiner & Capstone Defense)

Phục vụ các khóa học chuyên sâu (nhất là CNTT và Ngoại ngữ nâng cao) có phần bảo vệ đồ án tốt nghiệp hoặc thi thuyết trình cuối khóa:

- **FR-EXAM-01 (Vai trò Hội đồng Giám khảo & Trợ giảng tùy chọn):**
  - Trợ giảng (TA) là vai trò **tùy chọn (Optional)** trong cấu hình lớp học. Một lớp có thể có hoặc không có Trợ giảng tùy theo số lượng học sinh.
  - Quản lý Đào tạo có quyền phân công một hoặc nhiều **Giám khảo / Reviewer (`EXAMINER`)** tham gia Hội đồng chấm thi đồ án (Capstone Jury Board). Giám khảo có thể là giảng viên cao cấp, chuyên gia ngoài ngành hoặc đối tác doanh nghiệp.
- **FR-EXAM-02 (Cổng chấm thi dành riêng cho Giám khảo - Defense Portal):**
  - Giám khảo có giao diện riêng hiển thị danh sách nhóm / học viên bảo vệ đồ án.
  - Xem trực tiếp thông tin sản phẩm: Link GitHub Repository, Live Demo URL, Slide thuyết trình PDF, Video demo sản phẩm.
- **FR-EXAM-03 (Chấm điểm Rubric & Phản biện chuyên sâu):**
  - Giám khảo chấm điểm theo Rubric đa tiêu chí được cấu hình sẵn:
    - *Tính hoàn thiện sản phẩm & Chức năng (30%).*
    - *Kiến trúc kỹ thuật, Code Quality & Clean Code (25%).*
    - *Kỹ năng thuyết trình & Trả lời phản biện Q&A (25%).*
    - *Tính sáng tạo & Khả năng ứng dụng thực tế (20%).*
  - Nhập nhận xét độc lập (Điểm mạnh, Điểm yếu cần cải thiện, Định hướng nghề nghiệp).
  - Điểm tổng hợp của Hội đồng được tính trung bình tự động và đồng bộ vào Sổ điểm tổng kết của lớp học.
  - Đã triển khai GĐ7 (issue #11, migration `0046_capstone_defense`): học viên nộp một đồ án cá nhân cho lớp đang ghi danh kèm link GitHub/demo/slide/video (quản lý đào tạo nộp hộ được), SUPER_ADMIN/ACADEMIC_MANAGER phân công hội đồng gồm tài khoản `EXAMINER`/`TEACHER` và xếp lịch bảo vệ (phòng và/hoặc link họp trực tuyến), từng thành viên nộp một phiếu chấm độc lập mỗi vòng theo rubric 30/25/25/20 kèm nhận xét, đủ phiếu thì hệ thống chốt điểm trung bình hội đồng — từ 50 `passed`, dưới 50 `revision_required` và học viên nộp lại mở vòng bảo vệ mới (ngưỡng 50 là giả định tường minh chờ chủ dự án xác nhận); phiếu chấm ẩn với học viên/phụ huynh tới khi vòng chốt. Điểm hội đồng chưa gộp vào trung bình Sổ điểm lớp vì trọng số thành phần khoá học chưa có công thức thành phần (migration `0029`); chưa đồ án nhóm, chưa thông báo lịch qua Zalo/email/push.
  - Đã triển khai GĐ7 (issue #11, US-FRP-02, migration `0047_certificates`): quản lý cấp chứng chỉ số cho học viên đủ điều kiện (ghi danh lớp `completed` hoặc đồ án tốt nghiệp `passed` — giả định tường minh chờ chủ dự án xác nhận vì yêu cầu chưa chốt quy tắc hoàn thành từng khoá), mã chứng chỉ duy nhất toàn hệ thống không tái sử dụng, một chứng chỉ hiệu lực cho mỗi học viên–khoá học, thu hồi kèm lý do nội bộ + kiểm toán và cấp lại được với mã mới; link công khai `/verify/[code]` hiển thị tên học viên, khoá học, trung tâm, ngày cấp và trạng thái (thu hồi hiện trạng thái đã thu hồi, không lộ lý do). Chưa tự động cấp khi hoàn thành, chưa PDF chứng chỉ A4 kèm QR (FR-PDF-01).

---

### Phân hệ 12: Quản Lý Bậc Lương & Bảng Lương Giáo Viên (Teacher Salary Grades & Monthly Payroll)

Đáp ứng yêu cầu quản lý nhân sự và chi trả thù lao minh bạch, tự động hóa tại trung tâm đào tạo:

- **FR-PAYROLL-01 (Quản lý Bậc Lương - Salary Grades / Levels):**
  - Super Admin và Quản lý Đào tạo cấu hình các bậc lương giảng viên:
    - *Bậc 1 - Trợ giảng / Tập sự (`GRADE_INTERN_TA`):* Đơn giá giờ dạy cơ bản (ví dụ: 100.000 - 150.000 VNĐ/giờ).
    - *Bậc 2 - Giảng viên chuẩn (`GRADE_STANDARD`):* Đơn giá giờ dạy (ví dụ: 250.000 - 350.000 VNĐ/giờ).
    - *Bậc 3 - Giảng viên cao cấp (`GRADE_SENIOR`):* Đơn giá giờ dạy (ví dụ: 400.000 - 600.000 VNĐ/giờ).
    - *Bậc 4 - Chuyên gia / Master (`GRADE_MASTER`):* Đơn giá đặc biệt cho đồ án hoặc chuyên đề nâng cao.
  - Mỗi bậc lương định nghĩa: Đơn giá giờ dạy cơ bản (`baseHourlyRate`), Hệ số ca tối/cuối tuần (`overtimeMultiplier`), Tỷ lệ thưởng KPI buổi học (`kpiBonusRate`).
  - Hồ sơ giáo viên (`teacher_profiles`) liên kết với một bậc lương cụ thể (`salaryGradeId`).
- **FR-PAYROLL-02 (Bảng Lương Tháng Tự Động - Automated Monthly Payroll Slip):**
  - Định kỳ cuối tháng (hoặc ngày chốt lương), Admin bấm **"Tổng hợp bảng lương"**:
    - *Tổng giờ dạy:* Hệ thống tự động tính tổng số phút dạy thực tế từ các bản ghi `teacher_attendance` có trạng thái `ON_TIME` hoặc hoàn thành ca dạy.
    - *Thưởng KPI chất lượng:* Nếu điểm sao trung bình học sinh đánh giá sau buổi học (`session_feedbacks`) trong tháng $\ge 4.5$ sao, cộng thêm thưởng theo tỷ lệ `kpiBonusRate`.
    - *Phạt đi muộn:* Trừ tiền phạt tự động nếu giáo viên bị ghi nhận cảnh báo đi muộn (`lateMinutes > 0`).
    - *Lương thực lĩnh:* $\text{NetSalary} = (\text{Số giờ} \times \text{Đơn giá bậc}) + \text{Thưởng KPI} - \text{Phạt đi muộn} + \text{Phụ cấp}$.
  - Quy trình phê duyệt bảng lương: `DRAFT` (Dự thảo) $\to$ `APPROVED` (Giám đốc duyệt) $\to$ `PAID` (Đã thanh toán).
  - Tự động xuất phiếu lương điện tử (PDF Payroll Slip) gửi về email và Dashboard cá nhân của Giảng viên.
  - Đã triển khai GĐ8 (issue #12, migration `0051_teacher_payroll`): quản lý cấu hình bậc lương theo trung tâm (đơn giá giờ dạy VNĐ nguyên, hệ số ca tối/cuối tuần và tỷ lệ thưởng KPI theo điểm cơ sở, phạt đi muộn VNĐ/phút, bật/tắt, xoá mềm khi không còn giáo viên được gán) và gán một bậc cho mỗi giáo viên/trợ giảng; tổng hợp bảng lương tháng từ chấm công `teacher_attendance` (kể cả buổi dạy thay) thành bản nháp một kỳ/trung tâm, mỗi dòng phiếu lương chụp lại điều khoản bậc và từng buổi truy vết về bản ghi chấm công, người chưa có bậc/buổi chưa check-out được liệt kê ở `skippedStaff` thay vì đoán; quản lý chỉnh phụ cấp khi còn nháp hoặc xoá nháp để tổng hợp lại, duyệt và ghi nhận chi trả theo nguyên tắc bốn mắt (người tổng hợp không tự duyệt/tự chi trả), bản đã duyệt/đã chi trả bất biến; giáo viên/trợ giảng chỉ xem bậc của mình và phiếu lương của mình sau khi duyệt, phiếu lương in HTML in/lưu PDF từ trình duyệt, trang `/dashboard/payroll`. Giả định tường minh chờ chủ dự án chốt: buổi bắt đầu từ 18:00 giờ Việt Nam hoặc thứ Bảy/Chủ Nhật tính hệ số ca tối/cuối tuần cho toàn bộ phút dạy, phút tính lương là thời lượng thực tế đã check-out, phạt muộn bằng phút muộn nhân đơn giá phạt của bậc và không vượt tiền buổi, thưởng KPI là tỷ lệ của bậc trên lương buổi dạy khi đánh giá trung bình tháng từ 4,5 sao, không tổng hợp tháng tương lai. Giới hạn chờ chốt: PDF nhị phân có dấu mộc điện tử thuộc FR-PDF-01 chưa làm, chưa gửi phiếu lương qua email/thông báo, ghi nhận chi trả chỉ là trạng thái quyết toán chưa chuyển khoản ngân hàng, chưa có lương cơ bản cố định/thuế/bảo hiểm/khấu trừ khác ngoài phạt muộn và phụ cấp thủ công.
  - Đã triển khai nền trung tâm thông báo GĐ9 (issue #13, tính năng 7/35, migration `0052_notification_center`): mẫu thông báo quản trị tập trung với biến `{{tenBien}}` thay ở máy chủ khi gửi (biến lạ giữ nguyên để lộ lỗi gõ), nhân viên gửi một tin tới tối đa 200 người nhận nêu tên trong trung tâm theo mẫu hoặc tiêu đề/nội dung tự soạn, giáo viên chỉ tới học viên lớp mình dạy và phụ huynh đã liên kết; giao tin tôn trọng sở thích kênh theo từng nhóm (Chung/Lịch học/Điểm danh/Học tập/Học phí/Hệ thống; mặc định trong ứng dụng/email/Zalo/push bật, SMS tắt vì tốn phí) — bật trong ứng dụng thì vào hộp thư hợp nhất của người nhận, kênh ngoài được bật thì xếp một dòng hàng đợi outbox cho worker nhà cung cấp ở lát cắt sau, tắt mọi kênh yêu cầu thì đếm `skippedCount` không bỏ lặng. Mọi vai trò chỉ đọc hộp thư và sở thích của chính mình, đánh dấu đã đọc từng tin/tất cả; nhân viên xem hàng đợi gửi và xếp hàng lại lượt lỗi/chờ. Quyền `notifications:read`/`notifications:send`/`notification-templates:manage` theo ma trận RBAC 3.8, ngoài phạm vi trả `NOTIFICATION_NOT_FOUND`/`NOTIFICATION_TEMPLATE_NOT_FOUND`/`NOTIFICATION_OUTBOX_NOT_FOUND`/`USER_NOT_FOUND`. Frontend trang `/dashboard/notifications` (hộp thư, sở thích kênh, gửi tin, mẫu, hàng đợi) + menu mọi vai trò; type vào `packages/api-client`, thông điệp lỗi tiếng Việt. Danh mục API 277 → 290 endpoint (mục 2.8 tăng 2 → 15), OpenAPI 276 → 289 operation; view API của Project #12 cần đồng bộ endpoint mới qua trình duyệt vì PAT không có quyền Projects. **Giới hạn chờ chủ dự án chốt:** chưa gọi nhà cung cấp thật nào (Zalo OA/SMTP/SMS/push chờ credential), outbox ở trạng thái QUEUED; trigger tự động theo nghiệp vụ đã nối ở migration `0064_notification_triggers` (vắng/muộn báo phụ huynh đã liên kết, trả lời Q&A, công bố điểm/nhận xét, sự cố buổi học, thông báo khẩn cả lớp; cùng transaction, chống trùng bằng `dedupe_key`, đẩy WebSocket sau commit — chi tiết mục 2.8 api-specification), job nền nhắc lịch học (học viên đang ghi danh + giáo viên/trợ giảng, mặc định trước 60 phút) và cảnh báo giáo viên chưa check-in quá ngưỡng (mặc định 10 phút, cùng watchdog bảng điều phối) báo điều phối viên/quản lý học vụ + chính giáo viên đã nối qua cùng đường trigger/dedupe/WebSocket, cấu hình bằng biến môi trường `NOTIFICATION_SCHEDULER_*`/`NOTIFICATION_REMINDER_LEAD_MINUTES`/`NOTIFICATION_TEACHER_LATE_THRESHOLD_MINUTES` (mặc định bật, quét 60 giây, tắt được); cảnh báo sĩ số sau ngưỡng (mặc định 15 phút, `NOTIFICATION_HEADCOUNT_THRESHOLD_MINUTES`) khi điểm danh chưa đủ sĩ số ghi danh đang hoạt động báo điều phối viên/quản lý học vụ + giáo viên/trợ giảng hiệu lực kèm số đã điểm danh/tổng/còn thiếu, mỗi người một lần/buổi qua `dedupe_key` `headcount:{sessionId}`, nhóm `ATTENDANCE`; còn nhắc phụ huynh, gửi theo lớp/cơ sở/toàn trung tâm một chạm và giờ yên lặng chưa làm; chưa deploy, chưa test PostgreSQL thật/trình duyệt thật.

---

### Phân hệ 13: Hệ Thống Giảm Giá & Áp Mã Khuyến Mãi (Course Discounts & Coupons)

Hỗ trợ các chiến dịch marketing, ưu đãi tuyển sinh và bán khóa học:

- **FR-DISC-01 (Quản lý Mã Khuyến Mãi - Coupon Management):**
  - Quản trị viên tạo và cấu hình mã giảm giá:
    - *Mã định danh (`code`):* Ví dụ `CHAOBANMOI`, `LMS2026`, `BLACKFRIDAY`.
    - *Loại giảm giá (`discountType`):* Theo phần trăm (`PERCENT` - ví dụ giảm 20%) hoặc Số tiền cố định (`FIXED` - ví dụ giảm 300.000 VNĐ).
    - *Giới hạn giảm tối đa (`maxDiscountAmount`):* Áp dụng khi giảm theo %, tránh giảm vượt ngân sách.
    - *Giá trị đơn hàng tối thiểu (`minOrderAmount`):* Ví dụ chỉ áp dụng cho đơn từ 1.000.000 VNĐ.
    - *Thời hạn hiệu lực:* `startDate` đến `endDate`.
    - *Số lượt dùng tối đa (`usageLimit`):* Ví dụ 100 lượt; thống kê số lượt đã dùng (`usedCount`).
    - *Phạm vi áp dụng:* Áp dụng toàn bộ khóa học hoặc theo từng danh mục môn học (`subjects`) hoặc khóa học chỉ định.
- **FR-DISC-02 (Áp mã khi Mua Khóa Học - Coupon Application at Checkout):**
  - Tại màn hình thanh toán khóa học trực tuyến hoặc đóng học phí lớp học, người dùng nhập mã giảm giá.
  - Hệ thống kiểm tra hợp lệ tức thì: Còn hạn sử dụng, chưa vượt số lượt tối đa, đạt giá trị đơn tối thiểu.
  - Tự động tính toán số tiền giảm (`discountAmount`) và số tiền thực trả (`finalAmount`).
  - Sinh mã VietQR Napas247 động với đúng số tiền đã giảm để học viên thanh toán ngay.
  - Đã triển khai GĐ8 lát cắt đầu (issue #12, migration `0048_discount_codes`): quản trị mã theo trung tâm (phần trăm nguyên có trần hoặc số tiền cố định, đơn tối thiểu, cửa sổ hiệu lực, giới hạn tổng lượt/mỗi học viên, phạm vi khoá học, bật/tắt, xoá mềm), kiểm tra mã tính tiền phía máy chủ không trừ lượt và áp mã thật trừ đúng một lượt dưới khoá dòng kèm lịch sử lượt dùng + kiểm toán. Giả định tường minh chờ chủ dự án chốt: phần trăm nguyên làm tròn xuống tới đồng, một đơn một mã (không cộng dồn), phạm vi chỉ theo khoá học (chưa theo môn học). Luồng mua khoá học/hoá đơn/VietQR gọi áp mã để lát cắt GĐ8 sau. Đã triển khai hoá đơn/công nợ/trả góp/biên lai (GĐ8, tính năng 33/34, migration `0069_tuition_invoices`): phát hành hoá đơn độc lập hoặc từ đơn mua khoá, máy chủ chia 1–24 kỳ, ghi nhận thu thủ công từng kỳ kèm biên lai bất biến, huỷ chỉ khi chưa thu, tổng công nợ/quá hạn cho nhân viên, học viên/phụ huynh xem của mình/con đã liên kết; giả định chờ chốt: không phí trả chậm, chưa nộp hoá đơn điện tử thuế qua nhà cung cấp, chưa tự đối soát VietQR kỳ trả góp, chưa nhắc nợ tự động.

---

### Phân hệ 14: Danh Mục Môn Học & Lĩnh Vực Đào Tạo Động (Dynamic Subject Management - CRUD)

Loại bỏ hoàn toàn cơ chế hardcode enum tĩnh, chuyển sang quản lý danh mục môn học động linh hoạt cho trung tâm:

- **FR-SUBJ-01 (CRUD Danh mục Môn học):**
  - Super Admin và Quản lý Đào tạo có toàn quyền:
    - **Xem danh sách (Read):** Lọc theo trạng thái hoạt động, tìm kiếm theo tên hoặc mã môn.
    - **Thêm mới (Create):** Tạo môn học mới (Mã môn `code`: ví dụ `IT`, `ENGLISH`, `JAPANESE`, `DESIGN`, `MARKETING`; Tên môn `name`; Mô tả; Icon URL).
    - **Cập nhật (Update):** Đổi tên, sửa mô tả, cập nhật icon môn học.
    - **Xóa mềm (Soft Delete):** Ẩn môn học không còn đào tạo mà không làm mất tính toàn vẹn của các khóa học và lớp học lịch sử.
  - Mọi khóa học (`courses`) liên kết khóa ngoại trực tiếp tới `subjects.id`.

---

### Phân hệ 15: Quản Lý & Chấm Bài Tập Trực Tiếp Trong Lớp Học (Class Assignment & Grading Portal)

Đặc tả chi tiết quy trình Giảng viên quản lý và chấm bài tập của học sinh trong ngữ cảnh lớp học cụ thể:

- **FR-CLASS-GRD-01 (Quản lý Bài tập theo Lớp học - Class Assignment Dashboard):**
  - Giảng viên truy cập vào lớp học phụ trách (`/teacher/classes/{classId}`) $\to$ Tab **"Bài tập về nhà (Assignments)"**.
  - Hiển thị danh sách các bài tập đã giao cho lớp kèm các chỉ số thống kê trực quan:
    - Tiêu đề bài tập, Hạn nộp (Deadline), Định dạng yêu cầu (Monaco Code / GitHub / File).
    - Tỷ lệ nộp bài: Số học sinh đã nộp ($X/Y$ học viên).
    - Tiến độ chấm bài: Số bài đã chấm ($Z/X$ bài nộp), Số bài còn chờ chấm.
- **FR-CLASS-GRD-02 (Màn hình Chấm bài tập lớp học - Class Submission Grading Workspace):**
  - Giáo viên bấm nút **[Chấm bài lớp]** tại bài tập cần chấm:
    - Hiển thị danh sách toàn bộ học viên trong lớp kèm trạng thái nộp bài (`Đã nộp đúng giờ`, `Nộp muộn`, `Chưa nộp`).
    - Khung xem bài làm trực tiếp:
      - Nếu là bài lập trình: Trình xem Monaco Editor hiển thị mã nguồn học viên viết (syntax highlighting, định dạng thụt dòng).
      - Nếu là GitHub: Nút mở nhanh kho mã nguồn hoặc pull request.
      - Nếu là file/audio: Trình nghe audio hoặc xem PDF trực tiếp trên web.
    - Form chấm điểm theo Rubric tiêu chí và nhập lời nhận xét chi tiết cho học sinh.
    - Nút **[Lưu điểm & Gửi nhận xét]**: Cập nhật trạng thái bài nộp sang `GRADED`.
- **FR-CLASS-GRD-03 (Đồng bộ Sổ Điểm Lớp & Thông Báo Tức Thời):**
  - Điểm số sau khi chấm lập tức được tính toán và đồng bộ vào Sổ điểm tổng kết của lớp học (`gradebook_configs`).
  - Tự động phát thông báo In-app và Zalo/SMS thông báo điểm số và nhận xét của thầy cô tới Học viên và Phụ huynh.

---

### Phân hệ 16: Quy Chuẩn Toàn Bộ Bảng CSDL: 6 Audit Fields & Chính Sách Soft Delete

Đảm bảo an toàn dữ liệu, phục vụ kiểm toán tài chính và khả năng phục hồi dữ liệu:

- **FR-AUDIT-01 (Chuẩn 6 Trường Audit Trên 100% Bảng CSDL):**
  - Mọi bảng trong hệ thống CSDL bắt buộc phải có đầy đủ 6 trường:
    - `createdAt` (Timestamp with time zone, Default `now()`).
    - `createdBy` (UUID, Nullable, FK -> `users.id`): Người tạo bản ghi.
    - `updatedAt` (Timestamp with time zone, Default `now()`).
    - `updatedBy` (UUID, Nullable, FK -> `users.id`): Người cập nhật gần nhất.
    - `deletedAt` (Timestamp with time zone, Nullable): Mốc thời gian xóa mềm.
    - `deletedBy` (UUID, Nullable, FK -> `users.id`): Người thực hiện xóa mềm.
- **FR-AUDIT-02 (Chính Sách Bắt Buộc Soft Delete):**
  - **Nghiêm cấm Hard Delete (DELETE SQL vật lý)** trên các bảng thực thể cốt lõi: `users`, `classes`, `class_sessions`, `courses`, `subjects`, `enrollments`, `tuition_invoices`, `assignments`, `submissions`, `teacher_profiles`, `salary_grades`, `teacher_payrolls`, `discounts`.
  - Mọi thao tác xóa dữ liệu từ người dùng sẽ chuyển thành cập nhật cờ `deletedAt = now()` và `deletedBy = currentUserId`.
  - Toàn bộ các truy vấn nghiệp vụ (SELECT/JOIN) mặc định tự động áp dụng điều kiện `WHERE deleted_at IS NULL`.
  - Chỉ Super Admin trong màn hình Thùng rác (Recycle Bin) mới có quyền Khôi phục (Restore: gán `deletedAt = NULL`) hoặc Xóa vĩnh viễn (Hard Delete) sau khi có xác nhận 2 lớp.

---

### Phân hệ 17: Quản Lý Cơ Sở, Phòng Học & Chống Trùng Lịch (Multi-Campus & Room Conflict Guard)

Hỗ trợ trung tâm đào tạo mở rộng quy mô đa chi nhánh và kiểm soát tài nguyên phòng học:

- **FR-CAMPUS-01 (Quản lý Chuỗi Cơ sở / Chi nhánh - Multi-Campus Support):**
  - Quản lý danh sách các chi nhánh trung tâm: Mã cơ sở, Tên cơ sở, Địa chỉ chi tiết, Hotline, Email liên hệ, Bản đồ định vị GPS.
  - Phân quyền nhân sự quản lý theo cơ sở (Campus Admin/Staff) hoặc quản trị toàn chuỗi (Super Admin).
- **FR-CAMPUS-02 (Quản lý Danh mục Phòng học & Cơ sở vật chất):**
  - Phân loại phòng học: Phòng thực hành máy tính (Lab PC), Phòng lý thuyết tiêu chuẩn, Hội trường lớn, Phòng Studio quay bài giảng.
  - Định mức sức chứa tối đa (Capacity: 15-100 học viên) và tiện ích đi kèm (Máy chiếu, Điều hòa, Bảng tương tác, Mạng LAN gigabit).
- **FR-CAMPUS-03 (Bộ Kiểm Soát Chống Trùng Phòng Học Tự Động - Room Conflict Guard):**
  - Khi tạo lớp học hoặc dời ngày/đổi giờ buổi học (`class_sessions`), hệ thống tự động kiểm tra xung đột thời gian với phòng học đã chọn:
    - Logic kiểm tra SQL: Không cho phép tồn tại ca học khác cùng phòng trong khoảng thời gian giao thoa `(start_time, end_time) OVERLAPS (:new_start, :new_end)` tại cùng ngày học.
    - Cảnh báo trực quan trên giao diện lưới thời khóa biểu (Timetable Grid): Phòng học bận sẽ hiển thị màu đỏ kèm thông tin lớp đang chiếm dụng.

---

### Phân hệ 18: Lên Lịch Dạy Bù & Học Bù Cho Học Sinh Vắng (Make-up Class Scheduling Engine)

Đặc tả chuyên sâu quy trình hỗ trợ học viên vắng buổi học trước được học bù đầy đủ kiến thức, không bị gián đoạn lộ trình:

- **FR-MAKEUP-01 (Tự Động Phát Hiện & Đề Xuất Học Bù Sau Điểm Danh):**
  - Khi giáo viên hoặc vận hành điểm danh học sinh trạng thái `ABSENT` (Vắng có phép hoặc không phép), hệ thống tự động sinh cờ **"Cần Xếp Học Bù"** trên Dashboard của Chuyên viên Vận hành lớp (Class Coordinator).
  - Hệ thống gợi ý 2 phương án học bù linh hoạt:
    1. **Ghép Lớp Song Song (Parallel Class Make-up):** Tìm các lớp học khác đang học cùng chương trình, cùng môn học và có buổi học dạy đúng chủ đề (`topic` / `lesson_id`) diễn ra trong vòng 7 ngày tới còn chỗ trống.
    2. **Kèm Dạy Bù 1-1 (Tutor 1-on-1 Make-up):** Phân công một Trợ giảng (TA) hoặc Giảng viên phụ trách buổi bù 1-1 qua Google Meet/Zoom hoặc trực tiếp tại phòng học cơ sở.
- **FR-MAKEUP-02 (Giao Diện Xếp Lịch Bù & Xác Nhận Thời Gian):**
  - Điều phối viên chọn hình thức, chọn buổi học ghép hoặc chọn giáo viên kèm 1-1, ấn định thời gian (`scheduledDate`, `startTime`, `endTime`, `roomId` hoặc `meetUrl`).
  - Hệ thống gửi tin nhắn xác nhận lịch học bù tự động qua Zalo ZNS / Push Notification kèm link xác nhận tới Học viên và Phụ huynh.
- **FR-MAKEUP-03 (Điểm Danh Buổi Bù & Đồng Bộ Tiến Độ Học Tập):**
  - Khi buổi học bù diễn ra, Giáo viên/Trợ giảng phụ trách xác nhận tham gia (`ATTENDED`).
  - Hệ thống tự động ghi nhận hoàn thành buổi bù và cập nhật tiến độ học tập của học viên, bảo lưu điều kiện chuyên cần để được thi tốt nghiệp và cấp chứng chỉ.

---

### Phân hệ 19: Khảo Thí, Ngân Hàng Câu Hỏi & Thi Trắc Nghiệm Tự Động (Question Bank & Auto-Quiz)

- **FR-QUIZ-01 (Quản trị Ngân hàng Câu hỏi Đa dạng):**
  - Quản lý câu hỏi phân theo Môn học (`subjects`) và Cấp độ khó (`EASY`, `MEDIUM`, `HARD`).
  - Hỗ trợ 4 định dạng câu hỏi: Trắc nghiệm 1 đáp án (Single Choice), Trắc nghiệm nhiều đáp án (Multiple Choice), Đúng/Sai (True/False), và Điền từ ngắn (Short Answer).
  - Cho phép chèn hình ảnh, công thức toán LaTeX, đoạn mã code lập trình vào nội dung câu hỏi và từng đáp án.
- **FR-QUIZ-02 (Tạo Đề Thi & Sinh Đề Tự Động Ngẫu Nhiên):**
  - Cho phép tạo bài kiểm tra nhanh 15 phút, bài thi giữa kỳ, bài kiểm tra cuối module.
  - Cơ chế sinh đề ngẫu nhiên (Randomization): Tự động rút ngẫu nhiên $X$ câu Dễ, $Y$ câu Trung bình, $Z$ câu Khó từ ngân hàng câu hỏi; Xáo trộn thứ tự câu hỏi và thứ tự đáp án đối với từng học viên nhằm chống gian lận.
- **FR-QUIZ-03 (Chấm Điểm Tự Động & Đồng Bộ Sổ Điểm):**
  - Học viên nộp bài thi, hệ thống tính điểm tự động trong 0.5 giây.
  - Hiển thị bảng đáp án đúng/sai kèm lời giải chi tiết (nếu cấu hình cho phép xem sau khi thi).
  - Tự động đồng bộ điểm bài thi vào Sổ điểm tổng kết khóa học (`gradebook_configs`).
  - Đã triển khai GĐ7 lát cắt đầu (issue #11, migration `0044_question_bank_quizzes`): FR-QUIZ-01 ngân hàng câu hỏi theo môn/chủ đề/độ khó đủ 4 dạng (nội dung văn bản chèn LaTeX/code; tải ảnh chờ quyết định object storage), FR-QUIZ-02 tạo bài kiểm tra nhanh/giữa kỳ/cuối module theo lớp với cấu hình số câu Dễ/Trung bình/Khó + thời gian + số lượt + cho xem đáp án sau thi, sinh đề mẫu và đề riêng từng học viên đúng tỷ lệ độ khó, xáo trộn thứ tự câu và đáp án, không lộ đáp án đúng trong payload học viên; FR-QUIZ-03 phần lượt thi + chấm tự động ngay khi nộp + bảng đáp án/lời giải theo cấu hình đã xong, đồng bộ điểm vào sổ điểm và chống gian lận cơ bản đã triển khai ở lát cắt tiếp theo (migration `0045_exam_gradebook_anticheat`): sổ điểm lớp thêm cột bài kiểm tra `published`/`closed`, ô điểm là lượt đã nộp cao nhất theo phần trăm của học viên, trung bình thường/trọng số gồm cả điểm thi theo hệ số `gradebookWeight` của bài (mặc định 1, đặt khi tạo/sửa bài); một học viên chỉ có một phiên thi đang làm tại một thời điểm trên mọi bài (bắt đầu bài khác trả `409 QUIZ_ATTEMPT_IN_PROGRESS` kèm phiên đang dở, phiên quá hạn tự hết hạn để không khoá học viên); nhật ký toàn vẹn từng lượt ghi chuyển tab/rời cửa sổ/thoát toàn màn hình/sao chép/dán do trình duyệt báo và nộp muộn (trong ân hạn gắn cờ `submittedLate` + số giây muộn, sau ân hạn ghi sự kiện bị từ chối), nhân viên xem nhật ký để xét thủ công — nhật ký không tự trừ điểm, khoá trình duyệt/camera thuộc phân hệ 44.

---

### Phân hệ 20: Trung Tâm Điều Hành & Radar Cảnh Báo Nguy Cơ Bỏ Học (Executive Analytics & Student Churn Risk Radar)

Cung cấp cho Ban Giám đốc và Quản lý Đào tạo cái nhìn toàn cảnh về hiệu quả vận hành và chất lượng đào tạo:

- **FR-ANALYTICS-01 (Executive Analytics & Real-time KPIs Dashboard):**
  - Tổng doanh thu đào tạo theo tháng/quý/năm, so sánh cùng kỳ.
  - Số lượng học viên đang học (`ACTIVE`), số lớp đang mở, tỷ lệ lấp đầy phòng học.
  - Tỷ lệ chuyên cần trung bình toàn trung tâm, tỷ lệ hoàn thành khóa học và tỷ lệ tốt nghiệp.
  - Đã triển khai lát cắt đầu (GĐ9, issue #13, migration `0065_analytics_kpis` chỉ seed quyền): `GET /api/v1/admin/analytics/kpis?windowDays=` (1–366, mặc định 30) tính khi đọc từ dữ liệu gốc của đúng trung tâm người gọi — học viên phân biệt/ghi danh đang hoạt động/bảo lưu của lớp `planned`/`ongoing`, số lớp sắp mở/đang học/tổng sức chứa và tỷ lệ lấp đầy (điểm cơ sở, `null` khi không có sức chứa, có thể vượt 100% nếu sức chứa giảm dưới sĩ số), buổi học bắt đầu trong kỳ (tổng/hoàn thành/huỷ), điểm danh đã ghi trên buổi không huỷ trong kỳ theo trạng thái kèm tỷ lệ chuyên cần `(present+late)/marked` điểm cơ sở (`null` khi chưa ghi điểm danh nào), số học viên nguy cơ bỏ học lấy đúng read model hàng đợi chăm sóc nên luôn khớp tổng của `GET /api/v1/coordinator/care-queue`, đơn khoá học + gói luyện đã thanh toán trong kỳ (VNĐ nguyên theo quy ước billing; đơn 0 đồng chốt lúc thanh toán không có `paid_at` tính theo thời điểm tạo), tải giảng dạy theo giáo viên hiệu lực (gán buổi, thiếu thì gán lớp) trên buổi không huỷ trong kỳ. Ghi danh/lớp/nguy cơ bỏ học là trạng thái hiện tại, còn lại theo kỳ; không lưu bảng tổng hợp nên mọi số đối chiếu được với dữ liệu nguồn. Quyền `analytics:read`: SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm (phạm vi cơ sở/lớp của điều phối chờ phân công cơ sở như các màn điều phối khác), TEACHER chưa cấp vì bản tổng hợp có doanh thu toàn trung tâm (ma trận không cho giáo viên xem tài chính toàn trung tâm; bản thu phạm vi không tài chính là lát cắt sau), PLATFORM_ADMIN không cấp. Frontend trang `/dashboard/analytics` (thẻ KPI, chọn kỳ 7/30/90/365 ngày, liên kết hàng đợi chăm sóc) + menu ba vai trò trên; type `AnalyticsKpis` và các type con vào `packages/api-client`. Hàng endpoint này đã có sẵn trong danh mục nên danh mục giữ nguyên 390 hàng (386 duy nhất), OpenAPI 380 → 381 operation. **Giả định chờ chủ dự án chốt:** kỳ mặc định 30 ngày/tối đa 366 ngày, chuyên cần tính cả vắng có phép ở mẫu số, doanh thu chỉ từ đơn khoá học/gói luyện đã thanh toán (chưa có học phí lớp trực tiếp/hợp đồng trong doanh thu), chưa so sánh cùng kỳ/xu hướng theo tháng; chưa deploy, chưa kiểm chứng PostgreSQL thật/trình duyệt thật.
- **FR-ANALYTICS-02 (Radar Cảnh Báo Học Sinh Có Nguy Cơ Bỏ Học - Churn Risk Radar):**
  - Thuật toán tự động gắn cờ đỏ cảnh báo học sinh có nguy cơ thôi học/bỏ dở theo 3 tiêu chí:
    1. Nghỉ học 2 buổi liên tiếp gần nhất mà chưa học bù.
    2. Tỷ lệ chuyên cần lũy kế dưới 70%.
    3. Thiếu từ 3 bài tập về nhà liên tiếp hoặc điểm số trung bình dưới 50/100.
  - Danh sách cảnh báo hiển thị trên giao diện của Chuyên viên Vận hành và Giám đốc Đào tạo để can thiệp kịp thời (gọi điện chăm sóc, hỗ trợ xếp học bù, gia hạn thời gian làm bài).
  - Đã triển khai (GĐ9, issue #13, FR-ANALYTICS-02): `GET /api/v1/admin/analytics/churn-risk?page=&perPage=` (phân trang mặc định 20, tối đa 100; hàng catalog mục 2.18 đã có sẵn nên danh mục giữ nguyên 390 hàng/386 duy nhất, OpenAPI 382 → 383 operation) tính khi đọc như trạng thái hiện tại (không theo kỳ) từ dữ liệu gốc của đúng trung tâm người gọi, không migration mới — dùng lại quyền `analytics:read` của migration `0065_analytics_kpis`, không thêm bảng tổng hợp; module `analytics`. Học viên tài khoản `active` đang ghi danh `active` lớp `planned`/`ongoing` bị gắn cờ với tối đa 4 lý do: `consecutive_absences` (chuỗi vắng không phép ở các buổi đã điểm danh gần nhất từ 2 buổi liên tiếp) và `missing_assignments` (thiếu từ 3 bài tập `published` quá hạn chưa có bài nộp) lấy đúng read model hàng đợi chăm sóc nên số liệu luôn khớp `GET /api/v1/coordinator/care-queue`, bổ sung `low_attendance` (chuyên cần lũy kế `(present+late)/marked` trên buổi không huỷ đã bắt đầu của lớp đang ghi danh, vắng có phép ở mẫu số như bản KPI, dưới 70% điểm cơ sở) và `low_average_score` (điểm trung bình bài đã chấm của bài tập `published` lớp đang ghi danh dưới 50/100, quy đổi theo thang thật `score/max_score` và trọng số `assignments.weight` đúng công thức sổ điểm lớp, trả điểm cơ sở 5000 = 50/100 kèm số bài đã chấm; bài chưa chấm/mẫu số rỗng không gắn cờ). Mỗi dòng trả học viên, các lớp đang ghi danh, `reasons[]`, số liệu nền của từng lý do, lần chăm sóc gần nhất + `nextFollowUpAt` kèm cờ quá hẹn từ `student_care_logs` như hàng đợi chăm sóc; mức `CRITICAL` khi từ 2 lý do hoặc dính một trong hai lý do hàng đợi chăm sóc, còn lại `WARNING`; sắp xếp số lý do giảm dần, rồi mức cảnh báo, quá hẹn gọi lại, số bài thiếu/chuỗi vắng giảm dần, chuyên cần và điểm trung bình tăng dần. Tổng radar có thể lớn hơn số nguy cơ ở bản KPI (số đó giữ nguyên là tổng hàng đợi chăm sóc). Quyền `analytics:read` SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm như bản KPI, TEACHER chưa cấp, PLATFORM_ADMIN không cấp, vai tuỳ biến chỉ có quyền mà không có vai ma trận vẫn bị chặn. Frontend thêm bảng radar vào trang `/dashboard/analytics` (trạng thái hiện tại, không dùng chung bộ chọn kỳ, phân trang 20, liên kết `/dashboard/care` để can thiệp); type `AnalyticsChurnRiskItem`/`AnalyticsChurnRiskReason` vào `packages/api-client`. **Giả định chờ chủ dự án chốt:** chuyên cần lũy kế chỉ xét khi đã có từ 5 buổi được điểm danh (tránh nhiễu mẫu nhỏ; ngưỡng 70% so trên tỷ lệ điểm cơ sở đã làm tròn như số hiển thị), điểm trung bình chỉ tính bài tập đã chấm (chưa gồm quiz/đồ án, tính cả bài đã chấm chưa công bố điểm vì radar là màn nội bộ nhân viên, chưa đặt mẫu tối thiểu số bài), mức `CRITICAL`/`WARNING` và thứ tự sắp xếp như trên, ngưỡng là hằng số có tên trong handler vì chưa có bảng cấu hình vận hành theo trung tâm; chưa deploy, chưa kiểm chứng PostgreSQL thật/trình duyệt thật.
- **FR-ANALYTICS-03 (Ma Trận Đánh Giá Giảng Viên Toàn Diện - Teacher Performance Matrix):**
  - Bảng xếp hạng giảng viên dựa trên:
    - Điểm hài lòng từ học sinh qua feedback từng buổi (`session_feedbacks`).
    - Tỷ lệ đúng giờ (dựa trên check-in thực tế).
    - Tốc độ chấm bài tập (thời gian từ lúc học sinh nộp đến khi trả bài có điểm & nhận xét).
    - Tỷ lệ học viên vượt qua kỳ thi tốt nghiệp / bảo vệ đồ án của lớp phụ trách.
  - Đã triển khai (GĐ9, issue #13, FR-ANALYTICS-03, không migration mới — dùng lại quyền `analytics:read` của migration `0065_analytics_kpis`, không thêm bảng; module `analytics`): `GET /api/v1/admin/analytics/teachers?windowDays=` (1–366, mặc định 30; hàng catalog mục 2.18 đổi path dự kiến `teacher-matrix` thành `teachers` nên danh mục giữ nguyên 390 hàng/386 duy nhất, OpenAPI 381 → 382 operation) tính khi đọc từ dữ liệu gốc của đúng trung tâm người gọi, một dòng cho mỗi tài khoản TEACHER đang hoạt động cộng người có hoạt động giảng dạy trong kỳ (dạy hiệu lực/check-in buổi, giáo viên hiện tại của lớp có bảo vệ đồ án đã chốt, hoặc chấm bài khi giữ vai TEACHER), xếp theo điểm hài lòng trung bình giảm dần, chưa có phản hồi xếp cuối, hoà thì theo số phản hồi/số buổi/tên. Buổi dạy, điểm hài lòng `session_feedback` (trung bình ×100 kèm số phản hồi) và chuyên cần lớp `(present+late)/marked` điểm cơ sở tính theo giáo viên hiệu lực (gán buổi, thiếu thì gán lớp) trên buổi không huỷ bắt đầu trong kỳ; đúng giờ là `on_time`/số buổi đã check-in điểm cơ sở từ `teacher_attendance` vai teacher, buổi dạy chưa check-in đếm riêng chứ không ngầm tính đúng giờ hay muộn; tốc độ chấm bài là thời gian trung bình từ `submitted_at` đến `graded_at` (giờ ×100 kèm số bài) chỉ trên bài giáo viên tự chấm (`graded_by`) và chấm trong kỳ, bài trợ giảng/quản lý chấm không ghi công cho giáo viên lớp; tỷ lệ đồ án đạt là `passed`/(`passed`+`revision_required`) điểm cơ sở trên đồ án của lớp giáo viên hiện đang phụ trách có buổi bảo vệ trong kỳ. Mọi tỷ lệ `null` khi mẫu số rỗng. Quyền `analytics:read` SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR toàn trung tâm như bản KPI, TEACHER chưa cấp (bản xem phạm vi của chính giáo viên là lát cắt sau), PLATFORM_ADMIN không cấp, vai tuỳ biến chỉ có quyền mà không có vai ma trận vẫn bị chặn. Frontend thêm bảng ma trận vào trang `/dashboard/analytics` dùng chung bộ chọn kỳ; type `AnalyticsTeacherMatrix`/`AnalyticsTeacherMatrixRow` vào `packages/api-client`. **Giả định chờ chủ dự án chốt:** xếp hạng mặc định theo hài lòng (chưa có điểm tổng hợp/trọng số), đúng giờ chỉ trên buổi đã check-in, chấm bài chỉ ghi công người chấm thật, đồ án không có trường giáo viên hướng dẫn/phụ trách riêng và không có thời điểm chốt kết quả nên gán theo giáo viên hiện tại của lớp + thời gian bảo vệ đã lên lịch, đồ án bị trả sửa rồi nộp lại không còn tính là đã chốt; chưa deploy, chưa kiểm chứng PostgreSQL thật/trình duyệt thật.

---

### Phân hệ 21: Quản Trị Hợp Đồng Đào Tạo Điện Tử & Công Cụ Xuất Báo Cáo/Chứng Nhận PDF (Contracts & PDF Engine)

- **FR-CONTRACT-01 (Quản lý Hợp Đồng Đào Tạo Điện Tử):**
  - Quản lý hợp đồng cam kết đào tạo việc làm, thỏa thuận bảo mật và cam kết học tập đối với các khóa học dài hạn.
  - Cho phép học viên và phụ huynh ký hợp đồng điện tử bằng chữ ký số / ký tay trên màn hình cảm ứng hoặc mã OTP qua SMS.
  - Lưu trữ hợp đồng đã ký dưới định dạng PDF có mã băm bảo mật SHA-256 chống chỉnh sửa.
  - Đã triển khai GĐ8 (issue #12, migration `0050_training_contracts`): mẫu hợp đồng theo trung tâm (cam kết đào tạo/trả góp học phí/cam kết việc làm, placeholder học viên/khoá/lớp/trung tâm/mã hợp đồng), tạo hợp đồng nháp cho học viên gắn khoá/lớp, phát hành đóng băng snapshot nội dung + mã băm SHA-256, học viên/phụ huynh đã liên kết ký xác nhận điện tử trong ứng dụng đúng một lần (ghi người ký/thời gian/IP/user-agent), huỷ nháp/chờ ký giữ kiểm toán, bản in HTML in/lưu PDF từ trình duyệt kèm cờ kiểm chứng mã băm, trang `/dashboard/contracts`. Giới hạn chờ chốt: PDF nhị phân có dấu mộc điện tử thuộc FR-PDF-01 chưa làm, ký OTP SMS/chữ ký số CA chờ nhà cung cấp (schema đã chừa điểm mở rộng), chưa chấm dứt hợp đồng đã ký và chưa chặn ghi danh khi chưa ký.
- **FR-PDF-01 (PDF Rendering Engine):**
  - Module Rust sinh tài liệu PDF tốc độ cao (không phụ thuộc Headless Chrome) cho:
    - Phiếu thu học phí / Biên lai thanh toán điện tử có mã VietQR và dấu mộc điện tử.
    - Bảng điểm chi tiết kết quả học tập của từng học viên.
    - Chứng chỉ số tốt nghiệp khổ A4 ngang có mã QR xác thực công khai.
    - Phiếu lương chi tiết gửi từng giảng viên hàng tháng.

---

### Phân hệ 22: Sao Lưu CSDL & Khôi Phục Thảm Họa Tự Động (Database Backup & Disaster Recovery)

- **FR-BACKUP-01 (Lập Lịch Sao Lưu Tự Động Định Kỳ):**
  - Tự động chạy tiến trình `pg_dump` nén sao lưu toàn bộ CSDL PostgreSQL hàng ngày vào lúc 02:00 sáng.
  - Mã hóa bản sao lưu bằng AES-256 và tự động đẩy lên Cloud Storage (AWS S3 / Google Cloud Storage / MinIO).
- **FR-BACKUP-02 (Chính Sách Lưu Trữ & Thử Nghiệm Khôi Phục Thảm Họa - DR):**
  - Chính sách lưu trữ (Retention Policy): Giữ bản sao lưu hàng ngày trong 30 ngày, bản sao lưu hàng tháng trong 12 tháng.
  - Cung cấp tài liệu và script kiểm thử khôi phục thảm họa định kỳ để đảm bảo RPO (Recovery Point Objective) $\le 24$ giờ và RTO (Recovery Time Objective) $\le 2$ giờ.
  - Đã triển khai lát cắt sổ đăng ký/trạng thái (GĐ9, issue #13, FR-BACKUP-01/02, migration `0066_backup_dr_registry`, module `backup`): hai bảng `backup_runs`/`restore_drills` (không gắn `center_id` vì sao lưu bao phủ toàn bộ CSDL mọi trung tâm; đủ 6 audit fields + xoá mềm ADR-0005) và 4 endpoint `POST|GET /api/v1/admin/backup-runs`, `POST /api/v1/admin/restore-drills`, `GET /api/v1/admin/backup-status`. **Ranh giới nói rõ: đây chỉ là sổ đăng ký/trạng thái — hệ thống không chạy `pg_dump`, không mã hoá AES-256, không đẩy cloud storage và không khôi phục**; lịch 02:00, đích lưu, khoá mã hoá và thông tin xác thực là quyết định hạ tầng của chủ dự án chưa chốt, khi có tiến trình sao lưu bên ngoài thì tiến trình đó (hoặc người vận hành) ghi từng lần chạy/diễn tập vào sổ này. Ghi lần sao lưu: `status` succeeded/failed, `startedAt`/`finishedAt` RFC 3339 có offset (kết thúc không trước bắt đầu, không ở tương lai quá 5 phút lệch đồng hồ), bản thành công bắt buộc `sizeBytes` > 0, `sha256Checksum` 64 hex, `schemaVersion`, `storageLabel` chỉ là nhãn (chặn URL/thông tin xác thực) và không có `errorSummary`, bản thất bại bắt buộc `errorSummary`; danh sách mới nhất trước phân trang mặc định 20/tối đa 100. Ghi diễn tập gắn `backupRunId` phải tồn tại (không có trả `404 BACKUP_RUN_NOT_FOUND`), bản thành công bắt buộc cả ba kiểm tra TC-BACKUP-02 `loginOk`/`coreTableCountsOk`/`attachmentOpenOk` đều đạt. Trạng thái tính khi đọc: tổng thể `healthy`/`warning`/`critical` kèm `reasons[]` mã máy đọc, bản thành công gần nhất + tuổi giờ ×100 so RPO 24 giờ, diễn tập thành công gần nhất + thời lượng phút ×100 so RTO 2 giờ + số ngày từ lần diễn tập, bằng chứng lưu trữ (số bản thành công 30 ngày, số tháng có bản trong 12 tháng; chỉ báo cáo, không tự xoá bản cũ). Quy tắc: chưa có bản thành công nào hoặc bản gần nhất quá 24 giờ là `critical` (job hàng ngày quá 24 giờ nghĩa là đã lỡ một lần chạy); lần chạy/diễn tập gần nhất thất bại khi bằng chứng cũ còn tươi, chưa diễn tập thành công, diễn tập quá hạn hoặc vượt RTO là `warning`. Quyền `backup:read`/`backup:record` chỉ cấp PLATFORM_ADMIN (siêu dữ liệu sao lưu là vận hành nền tảng, không phải dữ liệu tenant; SUPER_ADMIN trong trung tâm không cấp) và handler qua cổng `require_platform_permission` như gói dịch vụ nên vai tuỳ biến có quyền một mình vẫn bị chặn; ghi sổ kèm audit `backup.run_recorded`/`backup.restore_drill_recorded` cùng transaction. Frontend trang `/dashboard/backup` (menu chỉ PLATFORM_ADMIN: thẻ trạng thái + lý do, bản gần nhất/diễn tập/lưu trữ, bảng 20 dòng/trang, form ghi lần sao lưu + diễn tập); type `BackupRun`/`RestoreDrill`/`BackupStatus` vào `packages/api-client`. Danh mục API 390 → 394 hàng (386 → 390 duy nhất; mục 2.40 mới 4 endpoint), OpenAPI 383 → 387 operation. **Giả định chờ chủ dự án chốt:** diễn tập định kỳ hiểu là hàng quý (92 ngày; FR-BACKUP-02 chỉ nói định kỳ), trạng thái lưu trữ chỉ báo cáo không lái mức cảnh báo, cảnh báo chủ động khi sao lưu lỡ hạn đã nối ở migration `0067` (chi tiết câu sau); chưa deploy, chưa kiểm chứng PostgreSQL thật/trình duyệt thật. Cảnh báo chủ động đã nối (migration `0067_backup_overdue_alert`): job nền thông báo mỗi lượt quét tính lại trạng thái từ bằng chứng sổ đăng ký, `warning`/`critical` thì báo người vận hành nền tảng (không thuộc trung tâm, vai hệ thống `PLATFORM_ADMIN` + quyền `backup:read`) qua hộp thư phạm vi nền tảng (`center_id` NULL) nhóm `SYSTEM` cùng đường trigger/dedupe/outbox/WebSocket, tối đa một cảnh báo/người/mức trạng thái/ngày Asia/Ho_Chi_Minh (`dedupe_key` `backup-overdue:{status}:{yyyymmdd}`, leo thang mức trong ngày báo ngay), `healthy` không gửi; `NOTIFICATION_BACKUP_ALERT_ENABLED` mặc định bật, tắt riêng được. **Giả định chờ chủ dự án chốt:** nhịp một cảnh báo/mức/ngày, đổi lý do trong cùng mức chờ ngày hôm sau, mặc định bật; kênh ngoài chưa gửi thật; chưa deploy, chưa kiểm chứng PostgreSQL thật/trình duyệt thật.

---

### Phân hệ 23: Không Gian Lớp Học Trực Tuyến & Bảng Điều Khiển Ca Dạy (Live Class Cockpit & Digital Whiteboard)

Tối ưu hóa trải nghiệm trực tiếp của giảng viên trong từng giờ lên lớp:

- **FR-COCKPIT-01 (Màn hình Điều khiển Ca dạy Tập trung - Live Cockpit Workspace):**
  - Giao diện chuyên dụng `/teacher/classes/{id}/live`:
    - **1-Click Launch:** Mở phòng học Google Meet / Zoom chỉ với 1 click và tự động kích hoạt Check-in chấm công ca dạy.
    - **Quick Attendance Widget:** Thanh điểm danh 1 chạm có nút *"Tất cả có mặt"* $\to$ GV chỉ cần tích nhanh 1-2 học viên vắng/muộn.
    - **Trình chiếu Giáo án & Bài tập:** Tích hợp bộ xem slide PDF và starter code ngay bên cạnh danh sách học sinh.
- **FR-COCKPIT-02 (Tương Tác Tức Thì - Quick Poll / Mini Quiz 2 Phút):**
  - Giảng viên có thể phát nhanh 1 câu hỏi bình chọn / trắc nghiệm ngắn trong 2 phút để kiểm tra độ hiểu bài ngay tại lớp.
  - Học viên bình chọn trực tiếp trên điện thoại/laptop; hệ thống hiển thị biểu đồ phần trăm kết quả theo thời gian thực (Real-time).
- **FR-COCKPIT-03 (Bảng Trắng Kỹ Thuật Số - Digital Whiteboard - Vue-native, đã triển khai GĐ6):**
  - **Định hướng công nghệ:** Tạm hoãn phương án tích hợp Excalidraw (React qua IFrame, ADR-0003); giải pháp đã chọn và triển khai là bảng vẽ tay **Canvas thuần trong Nuxt/Vue 3** (không thêm thư viện vẽ), scene nét vẽ JSON riêng `lms-whiteboard` phiên bản 1 lưu theo buổi học (`class_whiteboards`, migration `0042_class_whiteboards`).
  - Giáo viên/trợ giảng phụ trách và quản lý học thuật vẽ/lưu (tự lưu debounce 3 giây, lưu theo phiên bản chống ghi đè đồng thời), học viên lớp xem lại chỉ đọc kể cả sau buổi học. Chưa WebSocket realtime đa người (client polling), chưa xuất PDF và chưa hình khối/chữ/ảnh — các phần này là lát cắt sau.

---

### Phân hệ 24: Trợ Lý Chấm Code AI & Nhận Xét Giọng Nói (AI Code Review Assistant & Voice Feedback)

Giải phóng thời gian chấm bài cho giảng viên và nâng cao chất lượng phản hồi sư phạm:

- **FR-AI-GRD-01 (Trợ Lý Quét Mã Nguồn & Gợi Ý Nhận Xét Bằng AI — đã triển khai GĐ6 dạng gợi ý nháp chờ duyệt, migration `0043_grading_suggestions`):**
  - Khi học sinh nộp bài làm Monaco Code Editor hoặc link GitHub, hệ thống tự động phân tích:
    - Kiểm tra linter, phát hiện vi phạm Clean Code, lỗi rò rỉ tài nguyên (ví dụ: unclosed channels, memory leaks).
    - AI sinh bản nháp nhận xét sư phạm (Draft Feedback): Chỉ ra điểm làm tốt, dòng code có vấn đề và gợi ý đoạn code tối ưu.
  - Giảng viên soát xét nhanh bản nháp của AI, chỉnh sửa nếu cần và bấm **[Duyệt & Gửi điểm]** trong dưới 30 giây mỗi bài.
  - **Trạng thái triển khai:** pipeline gợi ý nháp → duyệt/sửa/từ chối đã có (chỉ bản đã duyệt học viên mới thấy, sau khi công bố điểm; không bao giờ tự gửi điểm/nhận xét, duyệt không ghi điểm chính thức). Nhà cung cấp hiện tại là bộ phân tích cục bộ xác định qua adapter cắm được (`local-heuristic`: độ dài, cấu trúc, chú thích, từ khoá rubric, debug/TODO/giữ chỗ) vì nhà cung cấp AI thật, trần chi phí và dữ liệu gửi ra ngoài chưa được chốt; linter/chạy test/phân tích link GitHub và nối Gemini/Claude/custom là lát cắt sau khi có quyết định đó.
- **FR-AI-GRD-02 (Chấm Điểm Bằng Giọng Nói - Voice Note Feedback):**
  - Giảng viên bấm nút ghi âm trực tiếp trên trình duyệt để thu âm lời dặn dò, hướng dẫn cách sửa bài (thời lượng 30s - 2 phút).
  - Tự động nén audio MP3/WebM và gắn vào phiếu chấm bài. Học viên và phụ huynh có thể vừa nghe lời thầy cô dặn dò vừa nhìn bài làm.

---

### Phân hệ 25: Hộp Thư Hỏi Đáp Tập Trung & Điều Phối Trợ Giảng (Unified Q&A Inbox & TA Delegation)

Chấm dứt tình trạng trôi tin nhắn hỏi bài rải rác trên Zalo, Meet chat và comment video:

- **FR-INBOX-01 (Hộp Thư Hỏi Đáp Tập Trung - Unified Teacher Inbox):**
  - Gom toàn bộ thắc mắc của học viên từ video YouTube (Timestamped Q&A), câu hỏi bài tập về nhà và diễn đàn lớp học vào `/teacher/inbox`.
  - Phân loại rõ ràng: *Chưa trả lời*, *Đang xử lý*, *Đã giải quyết*, *Có gắn cờ khẩn cấp*.
- **FR-INBOX-02 (Điều Phối Câu Hỏi Cho Trợ Giảng Kèm SLA):**
  - Giảng viên có thể phân công câu hỏi cụ thể cho Trợ giảng (TA) phụ trách kèm cam kết thời hạn trả lời (SLA 2 giờ).
  - Đánh dấu **[Tích xanh: Câu trả lời chính xác]** để ghim câu trả lời mẫu cho toàn bộ học viên cùng khóa tham khảo.
- **FR-INBOX-03 (Kho Đoạn Trả Lời Nhanh - Saved Quick Snippets):**
  - Giảng viên lưu sẵn kho câu trả lời mẫu cho các lỗi thường gặp (CORS, Null Pointer, Docker port conflict, Async/Await bug) để giải đáp nhanh trong 1 chạm.

---

### Phân hệ 26: Sàn Dạy Thay Tự Động & Lịch Rảnh Giảng Viên (Substitute Marketplace & Teacher Availability)

Tự động hóa hoàn toàn quy trình xin nghỉ đột xuất và hỗ trợ đổi ca giữa các đồng nghiệp:

- **FR-SUB-01 (Cấu Hình Khung Giờ Rảnh Giảng Viên - Weekly Availability Calendar):**
  - Giảng viên chủ động cập nhật lịch rảnh/bận định kỳ hàng tuần trên hệ thống để phòng đào tạo tự động né các khung giờ bận khi xếp lớp.
- **FR-SUB-02 (Đề Xuất Nhờ Dạy Thay Ca Học - Substitute Request Marketplace):**
  - Khi bận đột xuất, GV bấm **[Đề xuất nhờ dạy thay]** tại buổi học và chọn lý do (ốm, công tác, việc gia đình).
  - Hệ thống tự động lọc danh sách các giảng viên cùng bộ môn đang rảnh ca đó và bắn thông báo mời nhận ca dạy thay.
  - Khi có đồng nghiệp bấm **[Nhận ca dạy]**, hệ thống tự động:
    1. Chuyển quyền phụ trách ca học cho giáo viên dạy thay.
    2. Cập nhật phòng học/Meet link và gửi thông báo cho học sinh trong lớp.
    3. Tự động tính thù lao ca dạy đó vào bảng lương tháng của người dạy thay.

---

### Phân hệ 27: Hồ Sơ Sư Phạm Nội Bộ & Ngân Hàng Bài Tập Mẫu (Student Pedagogical Notes & Assignment Bank)

Nâng cao chất lượng đào tạo và tái sử dụng giáo án sư phạm:

- **FR-PEDAGOGY-01 (Ghi Chú Sư Phạm Nội Bộ - Private Pedagogical Notes):**
  - Giáo viên và Trợ giảng ghi chú tiến trình nhận thức, thói quen học tập hoặc khó khăn của từng học sinh (chỉ GV & TA xem được, bảo mật với học sinh/phụ huynh).
  - Giúp việc bàn giao giữa Giảng viên chính và Trợ giảng liền mạch, bám sát các học viên yếu để kèm cặp riêng.
- **FR-ASG-BANK-01 (Ngân Hàng Bài Tập Mẫu & Nhân Bản 1-Click - Assignment Bank & Cloner):**
  - Kho lưu trữ bài tập mẫu, bộ test case và starter code cá nhân của giáo viên.
  - Hỗ trợ nhân bản toàn bộ bài tập của khóa cũ sang lớp học mới mở trong 1 click mà không cần nhập lại đề bài.

---

### Phân hệ 28: Trung Tâm Vận Hành Ca Học Hôm Nay & Cảnh Báo Khẩn Cấp (Today's Live Shift Board & Incident Broadcast)

Chuyên viên Vận hành lớp (`CLASS_COORDINATOR`) kiểm soát toàn diện các ca học đang diễn ra trong ngày trên một bảng điều khiển tập trung:

- **FR-COORD-SHIFT-01 (Bảng Điều Phối Ca Học Trong Ngày - Shift Command Center):**
  - Màn hình `/coordinator/today` hiển thị toàn bộ ca dạy chia theo cơ sở chi nhánh và khung giờ (Sáng / Chiều / Tối).
  - Trạng thái trực quan: *Sắp diễn ra*, *Đang học*, *Chưa Check-in (Nguy cơ trễ)*, *Đã kết thúc*.
  - Hiển thị nhanh sĩ số thời gian thực: Đã có mặt / Vắng mặt / Đi muộn / Có phép.
- **FR-COORD-SHIFT-02 (Giám Sát Check-in & Cảnh Báo Trễ - Check-in Watchdog):**
  - Đồng hồ đếm ngược trước giờ học 15 phút.
  - Nếu trước giờ học 10 phút mà Giảng viên/Trợ giảng chưa check-in $\to$ tự động hiển thị cảnh báo đỏ rung chuông, kích hoạt SMS/Zalo nhắc nhở kèm nút **"Gọi nhanh GV"** và **"Phát đề xuất dạy thay khẩn cấp"**.
- **FR-COORD-SHIFT-03 (Phát Loa Thông Báo Khẩn Cấp Lớp Học - 1-Click Class Broadcast):**
  - Khi phát sinh sự cố đột xuất (hỏng máy chiếu, đổi sang phòng học khác, đổi đường link Google Meet) $\to$ Coordinator bấm phát thông báo, hệ thống lập tức gửi Zalo ZNS / Push Notification tới toàn bộ học sinh và giảng viên trong vòng 3 giây.

---

### Phân hệ 29: Hồ Sơ Chăm Sóc Học Viên & Can Thiệp Nguy Cơ Thôi Học (Student Retention & Care CRM)

Chặn đứng tình trạng học viên chán nản, đuối kiến thức hoặc bỏ học giữa chừng:

- **FR-COORD-CARE-01 (Hàng Đợi Can Thiệp Churn - Churn Intervention Queue):**
  - Tích hợp trực tiếp với thuật toán **Student Churn Radar**: Tự động đưa học sinh vắng 2 buổi liên tiếp hoặc thiếu 3 bài tập về nhà vào hàng đợi chăm sóc ưu tiên (Cờ đỏ `CRITICAL`).
- **FR-COORD-CARE-02 (Sổ Nhật Ký Chăm Sóc Học Viên - Student Care Logs):**
  - Cho phép Coordinator bấm nút **"Gọi điện chăm sóc"** và ghi nhận lịch sử tương tác:
    - Đối tượng liên hệ: Học sinh hay Phụ huynh.
    - Phân loại nguyên nhân: *Ốm đau / Bận thi cử ở trường / Kiến thức quá nhanh / Đổi ca làm thêm*.
    - Giải pháp cam kết: *Đã xếp lịch học bù / Gia hạn deadline nộp code / Phân công TA kèm 30 phút trước buổi sau*.
    - Đặt lịch hẹn nhắc gọi lại sau $N$ ngày (`next_follow_up_at`).

---

### Phân hệ 30: Quản Lý Chuyển Lớp, Bảo Lưu & Sự Cố Lớp Học (Transfers, Deferrals & Incidents)

Xử lý các tình huống thay đổi lộ trình học tập và ghi nhận sự cố vận hành:

- **FR-COORD-TRANS-01 (Quy Trình Chuyển Lớp & Bảo Lưu Khóa Học - Transfers & Deferrals):**
  - Tiếp nhận và xử lý đơn xin chuyển lớp (sang ca học khác, giảng viên khác) hoặc xin bảo lưu khóa học (tối đa 6 tháng).
  - Tự động tính toán số buổi đã học, số tiền học phí còn bảo lưu (`reserved_credit`) và lập biên bản bảo lưu điện tử gửi học viên/phụ huynh.
  - Phê duyệt 2 cấp: Coordinator đề xuất $\to$ Academic Manager duyệt.
- **FR-COORD-INCIDENT-01 (Nhật Ký Sự Cố Vận Hành - Session Incident Reports):**
  - Ghi nhận sự cố cơ sở vật chất (mất điện, rớt mạng LAN, hỏng điều hòa, giáo viên ốm giữa buổi).
  - Lưu trữ giải pháp xử lý tức thời và đánh giá mức độ nghiêm trọng để báo cáo cho Ban Giám đốc và bộ phận Kỹ thuật.

---

### Phân hệ 31: Sổ Liên Lạc Điện Tử & Quản Lý Cấp Phát Học Liệu (Parent Digest & Materials Tracker)

Cầu nối minh bạch với phụ huynh và đảm bảo học viên nhận đầy đủ học liệu:

- **FR-COORD-DIGEST-01 (Trình Soạn Báo Cáo Buổi Học Gửi Phụ Huynh - Session Digest Builder):**
  - Bộ mẫu có sẵn (`coordinatorNote` templates): Tóm tắt nội dung bài học, tuyên dương học viên xuất sắc, nhắc lịch nộp bài tập.
  - 1-Click bắn tin tóm tắt qua App Phụ huynh hoặc Zalo ZNS sau khi buổi học kết thúc.
- **FR-COORD-DIGEST-02 (Báo Cáo Tiến Độ Định Kỳ & Nhắc Học Phí - Progress & Tuition Reminder):**
  - Tự động sinh báo cáo tổng hợp tuần/tháng: Tỷ lệ chuyên cần %, điểm trung bình BTVN, điểm thi Quiz.
  - Danh sách học sinh đóng học phí nhiều đợt/trả góp sắp tới hạn: Coordinator gửi tin nhắn nhắc nợ nhẹ nhàng có đính kèm **Mã VietQR động Napas247** để phụ huynh thanh toán nhanh chóng.
- **FR-COORD-MAT-01 (Quản Lý Cấp Phát Giáo Trình & Đồng Phục - Student Materials Tracker):**
  - Quản lý danh sách học viên đã nhận: Áo đồng phục (size S/M/L/XL), Sổ tay, Balo, Giáo trình bản in (Welcome Kit).
  - Tránh tình trạng bỏ sót học viên không nhận được tài liệu học tập trong tuần đầu khai giảng.

---

## 4. Bổ Sung Ma Trận User Stories (Acceptance Criteria)

| Mã Story | Đối tượng | Hành động (User Story) | Tiêu chí chấp nhận (Acceptance Criteria) |
| :--- | :--- | :--- | :--- |
| **US-SCH-01** | Quản lý Đào tạo | Tạo lớp học với lịch 1 tuần 1 buổi hoặc nhiều buổi | - Chọn được lịch tuần linh hoạt (ví dụ: T2-T4-T6 lúc 19:30).<br>- Tự động sinh ra đúng $N$ buổi học trong bảng `class_sessions`.<br>- Trợ giảng là tùy chọn (có thể để trống). |
| **US-SCH-02** | Quản lý / Vận hành | Dời ngày học một buổi cụ thể khi có sự cố | - Đổi ngày từ ngày $D$ sang $D'$, nhập lý do dời lịch.<br>- Hệ thống cập nhật và gửi thông báo cho giáo viên, học sinh, phụ huynh. |
| **US-OPS-01** | Chuyên viên Vận hành | Ghi chú chăm sóc học viên vắng học | - Xem được danh sách học viên vắng sau khi giáo viên điểm danh.<br>- Nhập ghi chú chăm sóc `coordinatorNote`, phụ huynh đọc được ghi chú. |
| **US-EVAL-01** | Quản lý Đào tạo | Đánh giá chất lượng giáo viên định kỳ | - Form chấm điểm các tiêu chí sư phạm, chuyên môn, đúng giờ.<br>- Cập nhật điểm KPI vào hồ sơ giảng viên. |
| **US-EVAL-02** | Học viên | Đánh giá giáo viên ngay sau buổi học | - Form đánh giá nhanh 1-5 sao, mức độ hiểu bài, tốc độ dạy.<br>- Đánh giá ẩn danh, cảnh báo cờ đỏ cho quản lý nếu điểm dưới 3 sao. |
| **US-FRP-01** | Học viên | Đặt câu hỏi tại mốc thời gian video YouTube | - Nhập câu hỏi kèm timestamp video.<br>- Click câu hỏi video tự tua đến đúng đoạn; Giáo viên có nút tích xanh câu trả lời đúng. |
| **US-FRP-02** | Học viên | Nhận chứng chỉ có link xác thực công khai | - Hoàn thành khóa học tự động cấp chứng chỉ.<br>- Link `/verify/[code]` hiển thị thông tin khóa học và tên học viên công khai. |
| **US-MDL-01** | Quản lý Đào tạo | Cấu hình trọng số điểm cho khóa học | - Nhập % chuyên cần, % BTVN, % thi giữa kỳ, % đồ án cuối kỳ (tổng = 100%).<br>- Sổ điểm tự động tính điểm trung bình môn theo đúng công thức trọng số. |
| **US-MDL-02** | Quản lý Đào tạo | Nhân bản khóa học sang lớp mới | - Bấm "Nhân bản khóa học" sao chép đầy đủ nội dung bài học, video và BTVN.<br>- Không sao chép học viên hay điểm số của lớp cũ. |
| **US-NOTIF-01** | Vận hành / Phụ huynh | Tự động nhận thông báo sĩ số sau 15 phút mở lớp | - Sau $N$ phút (mặc định 15p), hệ thống quét dữ liệu điểm danh.<br>- Bắn tin nhắn danh sách vắng cho Vận hành & GV; gửi tin nhắn riêng cho Phụ huynh học sinh vắng. |
| **US-NOTIF-02** | Phụ huynh / Học sinh | Nhận tin nhắn nhận xét của giáo viên sau ca học | - Ngay khi GV lưu nhận xét buổi học, hệ thống gửi Zalo/SMS/Push cho Phụ huynh & Học sinh tóm tắt thái độ và kết quả trên lớp. |
| **US-NOTIF-03** | Học viên / Phụ huynh | Nhận thông báo nhắc lịch học trước 24h và 2h | - Cron tự động quét và gửi tin nhắn trước 24h (kèm dặn dò chuẩn bị) và trước 2h (kèm link Google Meet/Zoom). |
| **US-NOTIF-04** | Quản lý / Vận hành | Nhận cảnh báo giáo viên đi muộn / chưa vào lớp sau 10p | - Sau 10p từ giờ bắt đầu, nếu GV chưa check-in, tự động gửi SMS/Push cho GV và báo động đỏ cho Quản lý & Vận hành lớp. |
| **US-VID-01** | Học viên | Xem video bài giảng khóa tự học (Self-Paced) | - Không thể kéo tua tiến thanh thời lượng nếu chưa xem tới mốc đó.<br>- Có thể tua lùi để nghe lại.<br>- Gửi heartbeat 5s/lần cập nhật tiến độ. |
| **US-VID-02** | Học viên đã hoàn thành | Ôn tập lại bài giảng video sau khi học xong | - Sau khi xem đạt 100% thời lượng, thanh thời gian mở khóa hoàn toàn để học viên tự do tua nhanh/chậm ôn tập. |
| **US-CRS-01** | Học viên | Đăng ký học ngay khóa học trực tuyến Miễn Phí | - Click "Đăng ký học ngay", hệ thống kích hoạt enrollment `ACTIVE` trong 1 giây, truy cập bài học tức thì không cần thanh toán. |
| **US-CRS-02** | Học viên | Mua trực tiếp khóa học trực tuyến Trả Phí qua VietQR | - Click "Mua khóa học", hiển thị mã VietQR Napas247 động.<br>- Tự động kích hoạt khóa học trong 3 giây khi nhận webhook chuyển khoản thành công. |
| **US-EXAM-01** | Giám khảo | Chấm điểm đồ án tốt nghiệp & nhận xét phản biện | - Xem GitHub repo, live demo và slide thuyết trình của học sinh.<br>- Nhập điểm theo 4 tiêu chí Rubric và lưu nhận xét chuyên môn. |
| **US-PAYROLL-01** | Admin / Kế toán | Tính bảng lương giáo viên tự động theo bậc & KPI | - Tự động tổng hợp giờ dạy từ check-in thực tế nhân đơn giá bậc lương.<br>- Tự động cộng thưởng KPI nếu sao đánh giá $\ge 4.5$, trừ phạt nếu đi muộn.<br>- Xuất phiếu lương PDF gửi giáo viên. |
| **US-DISC-01** | Học viên | Áp mã giảm giá khi thanh toán khóa học | - Nhập mã coupon hợp lệ, hệ thống tự trừ tiền và cập nhật mã VietQR động với số tiền đã giảm. |
| **US-SUBJ-01** | Quản lý Đào tạo | Quản lý danh mục môn học động (CRUD) | - Thêm/sửa/xóa mềm môn học (CNTT, Ngoại ngữ, Thiết kế...) linh hoạt trên giao diện quản trị. |
| **US-CLASS-GRD-01**| Giảng viên | Chấm bài tập của học sinh trực tiếp trong lớp học | - Vào lớp học phụ trách, xem danh sách bài nộp của cả lớp.<br>- Mở bài làm xem code Monaco/GitHub, chấm điểm theo Rubric và gửi nhận xét tức thì. |
| **US-AUDIT-01** | Hệ thống | Ghi nhận Audit fields và áp dụng Soft Delete | - Tự động điền 6 trường audit trên mọi bản ghi.<br>- Xóa mềm chuyển cờ `deletedAt`, dữ liệu lịch sử được bảo toàn toàn vẹn. |
| **US-CAMPUS-01** | Quản lý Đào tạo | Quản lý cơ sở đào tạo và danh mục phòng học | - Thêm/sửa/xóa mềm cơ sở chi nhánh và phòng học (Lab PC, Lý thuyết, Sức chứa). |
| **US-ROOM-01** | Quản trị / Giáo vụ | Chống trùng lịch xếp phòng học tự động | - Khi lưu lịch học, hệ thống chặn lưu nếu phòng học đã có lớp khác học cùng khung giờ giao thoa. |
| **US-MAKEUP-01** | Điều phối viên | Lên lịch học bù ghép lớp song song cho học sinh vắng | - Chọn học sinh vắng buổi trước $\to$ hệ thống đề xuất các lớp song song có cùng chủ đề bài giảng $\to$ chọn lớp ghép và gửi thông báo cho học sinh/phụ huynh. |
| **US-MAKEUP-02** | Điều phối viên | Lên lịch dạy bù 1-1 với Trợ giảng/Giáo viên | - Phân công Trợ giảng kèm bù 1-1 qua Meet hoặc tại phòng học $\to$ Trợ giảng xác nhận hoàn thành $\to$ cập nhật tiến độ học tập cho học viên. |
| **US-QUIZ-01** | Học viên | Làm bài kiểm tra trắc nghiệm sinh đề tự động | - Hệ thống sinh đề ngẫu nhiên từ ngân hàng câu hỏi, xáo trộn đáp án.<br>- Tự động chấm điểm ngay khi nộp bài và đồng bộ vào Sổ điểm lớp. |
| **US-CHURN-01** | Điều phối viên / Admin | Giám sát radar nguy cơ học sinh bỏ học | - Danh sách học sinh vắng 2 buổi liên tiếp hoặc thiếu 3 bài tập được đưa vào danh sách cảnh báo đỏ để CSKH liên hệ hỗ trợ kịp thời. |
| **US-CONTRACT-01**| Học viên / Phụ huynh | Ký hợp đồng cam kết đào tạo điện tử | - Xem hợp đồng trực tuyến, ký xác nhận điện tử/OTP $\to$ tải file PDF có dấu mộc điện tử. |
| **US-PDF-01** | Kế toán / Học viên | Tải biên lai thu học phí và chứng chỉ định dạng PDF | - PDF Engine (Rust) sinh biên lai/chứng chỉ có mã QR xác thực trong dưới 1 giây. |
| **US-BACKUP-01** | Hệ thống / DevOps | Sao lưu CSDL tự động hàng ngày lên Cloud Storage | - Cron 02:00 sáng tự động dump CSDL, mã hóa AES-256 và lưu trữ an toàn. |
| **US-TEACH-COCKPIT-01** | Giảng viên | Điều khiển ca dạy tập trung qua Live Class Cockpit | - 1-click mở Meet/Zoom, điểm danh nhanh 1 chạm toàn bộ học sinh, tạo quick poll kiểm tra độ hiểu bài ngay trong giờ học. |
| **US-TEACH-WHITEBOARD-01** | Giảng viên | Sử dụng bảng trắng kỹ thuật số giảng bài *(Vue-native Canvas, đã triển khai)* | - Vẽ sơ đồ trực tiếp trên bảng trắng trong khoang lái, tự lưu theo buổi học; học viên lớp xem lại chỉ đọc. |
| **US-TEACH-AI-01** | Giảng viên | Dùng trợ lý AI hỗ trợ chấm bài tập lập trình | - AI quét code review, phát hiện vi phạm Clean Code và gợi ý bản nháp nhận xét để giáo viên duyệt nhanh. |
| **US-TEACH-VOICE-01** | Giảng viên | Ghi âm nhận xét dặn dò bài tập bằng giọng nói | - Thu âm 30s - 2 phút nhận xét trực tiếp trên trình duyệt, đính kèm vào phiếu chấm gửi cho học sinh/phụ huynh. |
| **US-TEACH-INBOX-01** | Giảng viên | Quản lý thắc mắc tập trung và giao việc cho Trợ giảng | - Gom câu hỏi từ video/BTVN vào Unified Inbox; phân công cho Trợ giảng trả lời kèm deadline SLA 2 giờ. |
| **US-TEACH-SUB-01** | Giảng viên | Nhờ đồng nghiệp dạy thay khi bận đột xuất | - Đăng ký nhờ dạy thay $\to$ hệ thống đề xuất đồng nghiệp rảnh ca nhận dạy $\to$ tự động tính thù lao vào bảng lương người dạy thay. |
| **US-TEACH-NOTE-01** | Giảng viên | Ghi chú sư phạm nội bộ về học sinh | - Lưu nhận xét riêng tư về năng lực/thói quen học sinh, chia sẻ bảo mật với Trợ giảng để kèm cặp riêng. |
| **US-TEACH-BANK-01** | Giảng viên | Tái sử dụng bài tập từ ngân hàng bài tập mẫu | - 1-click nhân bản bài tập, test case và starter code từ khóa trước sang lớp học mới. |
| **US-COORD-SHIFT-01** | Chuyên viên Vận hành | Giám sát ca học hôm nay và nhận cảnh báo GV trễ | - Bảng `/coordinator/today` hiển thị toàn bộ phòng học; Nếu trước 10p GV chưa check-in $\to$ rung chuông cảnh báo đỏ, hỗ trợ phát ca dạy thay khẩn. |
| **US-COORD-CARE-01** | Chuyên viên Vận hành | Ghi nhật ký chăm sóc học viên có nguy cơ thôi học | - Nhận danh sách Churn Radar vắng 2 buổi; Gọi điện tìm hiểu nguyên nhân, xếp lịch học bù/kèm 1-1 và đặt lịch follow-up sau 3 ngày. |
| **US-COORD-TRANSFER-01** | Chuyên viên Vận hành | Xử lý đơn chuyển lớp hoặc bảo lưu khóa học | - Tiếp nhận yêu cầu chuyển lớp hoặc bảo lưu $\to$ hệ thống tự tính học phí còn lại $\to$ gửi Giáo vụ trưởng duyệt $\to$ cập nhật danh sách lớp. |
| **US-COORD-INCIDENT-01** | Chuyên viên Vận hành | Ghi nhận sự cố buổi học và phát thông báo khẩn | - Nhập sự cố (mất điện, rớt mạng, GV ốm) $\to$ 1-click bắn tin Zalo/Push đổi phòng hoặc đổi link Meet cho học sinh trong 3 giây. |
| **US-COORD-MATERIAL-01** | Chuyên viên Vận hành | Theo dõi cấp phát giáo trình, áo đồng phục lớp | - Danh sách học viên lớp kèm trạng thái bàn giao: Áo đồng phục (size), Giáo trình in $\to$ tích chọn đã giao khi học viên nhận. |




---

## 5. Tính Năng Bổ Sung 32–91 (rà soát 15–16/12/2026)

Ngoài 31 phân hệ gốc ở mục 3, quá trình rà soát chuyên gia ngày 15–16/12/2026
bổ sung các tính năng đánh số **32–91** (91 = quản trị nền tảng & gói dịch vụ
cho công ty chủ quản, chi tiết ở mục 7–9), đưa tổng danh mục lên 91 mục;
cộng tính năng 92–103 ở mục 10, tổng danh mục hiện là **103 mục**. Danh sách chi tiết, giai đoạn, nền tảng, ưu tiên (P0/P1/P2) và
quyền sử dụng của từng mục được theo dõi tại view Tính năng của
[GitHub Project #12](https://github.com/users/thang1834/projects/12) và issue
riêng của từng tính năng; mục này chỉ ghi nhận phạm vi để SRS không lệch với
kế hoạch, không lặp lại đặc tả chi tiết ở hai nơi.

Nhóm bổ sung gồm:

- **Tuyển sinh & tài chính:** CRM tuyển sinh/phễu lead, học phí–công nợ–trả
  góp, hoá đơn điện tử/tích hợp kế toán, referral/điểm thưởng, bán lẻ & kho.
- **Vận hành:** kênh Zalo OA/SMS/email, import/export Excel chuẩn hoá, lịch
  rảnh/nghỉ phép/chống trùng giáo viên–TA, điểm danh QR, hồ sơ học viên 360°,
  workflow phê duyệt dùng chung, cấu hình quy tắc nghiệp vụ, công việc nội bộ
  & SLA, tìm kiếm toàn cục, in ấn hàng loạt, tổng đài/ghi âm tư vấn, lịch hẹn
  học thử, OCR giấy tờ, bản đồ cơ sở.
- **Tài khoản & bảo mật:** quản lý tài khoản học viên và tạo hàng loạt theo
  lớp (mục 90), bảo mật 2FA/phiên đăng nhập, quyền riêng tư/đồng ý dữ liệu,
  chống chia sẻ tài khoản/bảo vệ nội dung, thẻ học viên/kiểm soát ra vào.
- **Học tập & AI:** lộ trình cá nhân hoá, cộng đồng học viên, AI tutor, chấm
  nói/AI review dự án, trợ lý AI vận hành, xếp lịch tự động, ghép giáo viên
  với lớp, dự báo vận hành.
- **Mở rộng hệ sinh thái:** Zoom/Meet/Calendar, thư viện tài liệu có phiên
  bản, chống gian lận/phúc khảo, NPS, việc làm/cựu học viên, thiết bị/phòng
  lab, báo cáo lợi nhuận theo lớp, API/webhook công khai, đa trung tâm,
  nhượng quyền/white-label, xe đưa đón/bán trú/y tế, ký số/hồ sơ pháp lý,
  offline-first/đa ngôn ngữ/trợ năng, chatbot tuyển sinh, trang đích/mẫu biểu
  tự dựng, hồ sơ năng lực số.
- **80 Offline/PWA, đa ngôn ngữ, trợ năng (P2, nền tảng):** đã triển khai
  lát cắt tự chứa (migration `0106_offline_pwa`): cài đặt PWA/đệm khung
  ngoại tuyến/ngôn ngữ theo trung tâm, tuỳ chọn ngôn ngữ (vi/en cho khung
  giao diện) và trợ năng (cỡ chữ, giảm chuyển động, tương phản cao) theo
  người dùng, sổ lô đồng bộ ngoại tuyến idempotent chỉ lưu số lượng/kết
  quả, manifest + service worker chỉ đệm khung tĩnh và trang ngoại tuyến
  (không đệm API/dữ liệu tenant). Chưa dịch toàn bộ màn hình nghiệp vụ,
  chưa hàng đợi gốc Tauri/push, chưa kiểm chứng trình duyệt/thiết bị thật;
  giả định chờ chủ dự án chốt ghi ở mục 2.56 của đặc tả API.
- **49 API/webhook công khai (P2, mở rộng hệ sinh thái):** đã triển khai
  lát cắt tự chứa (migration `0107_public_api_webhooks`): khoá API theo
  trung tâm chỉ lưu bản băm, phạm vi allowlist cố định, hạn dùng/thu
  hồi/xoay bí mật hiển thị một lần, đường đọc công khai bằng khoá
  (`ping`, hồ sơ trung tâm theo `center:read`), điểm cuối webhook HTTPS
  theo danh mục sự kiện cố định và hàng đợi lượt gửi ký HMAC-SHA256 ghi
  kết quả lần thử. Chưa gửi HTTP ra ngoài (worker gửi là việc tiếp
  nối), chưa tự phát sự kiện nghiệp vụ, phạm vi ngoài `center:read`
  chưa có endpoint đọc, chưa giới hạn tần suất theo khoá; giả định chờ
  chủ dự án chốt ghi ở mục 2.57 của đặc tả API.
- **68 Referral & điểm thưởng (P2, GĐ8):** đã triển khai lát cắt tự
  chứa (migration `0108_referral_points`): cài đặt chương trình theo
  trung tâm (điểm hai phía, giá trị VNĐ/điểm, giới hạn đổi, hạn điểm,
  trần giới thiệu/mã/tháng — mọi con số tiền/điểm cấu hình được, mặc
  định chờ chủ dự án chốt), mã giới thiệu, vòng đời lượt giới thiệu
  chờ/đủ điều kiện/đã thưởng kèm chống tự giới thiệu/trùng người/trần
  tháng, sổ điểm theo thành viên với điều chỉnh thủ công có lý do, đổi
  điểm chờ duyệt/duyệt/áp dụng chốt giá trị VNĐ khi duyệt. Điểm chưa
  áp vào hoá đơn/thanh toán thật, chưa thông báo tự động, chưa quét
  hết hạn điểm; giả định chờ chủ dự án chốt ghi ở mục 2.58 của đặc tả
  API.
- **50 Đa trung tâm/đa thương hiệu (P2, tổng thể):** đã triển khai lát
  cắt tự chứa (migration `0109_multi_center_branding`): một trung tâm
  vận hành nhiều thương hiệu (tên hiển thị, slug, màu, logo tham chiếu,
  liên hệ; một mặc định mỗi trung tâm), đăng ký tên miền duy nhất toàn
  hệ thống kèm mã TXT xác minh và vòng đời chờ xác minh/đã xác
  minh/đang hoạt động/đã tắt, mẫu email/chứng chỉ/hoá đơn/biên lai theo
  thương hiệu với allowlist biến cố định, endpoint công khai phân giải
  tên miền đang hoạt động thành trường hiển thị thương hiệu. Bổ sung
  trên `website_settings` sẵn có chứ không thay thế; chưa mua tên
  miền, chưa kiểm tra DNS thật, chưa lưu tệp logo, chưa render/gửi mẫu;
  giả định chờ chủ dự án chốt ghi ở mục 2.59 của đặc tả API.
- **78 Ký số/hồ sơ pháp lý (P2, mở rộng hệ sinh thái):** đã triển khai
  lát cắt tự chứa (migration `0116_legal_signing`): sổ hồ sơ pháp lý
  theo trung tâm (bảy loại phụ lục/phiếu đồng ý/cam kết/biên bản/quyết
  định/uỷ quyền/khác, mã duy nhất trong trung tâm, tham chiếu tệp + mã
  băm SHA-256 chỉ lưu tham chiếu/mã băm chứ không lưu tệp, hạn ký dạng
  ngày kèm cờ quá hạn), các bên ký theo thứ tự tuần tự (bảy vai trò,
  email tuỳ chọn), vòng đời nháp → chờ ký → đã ký đủ/bị từ chối/hết
  hạn/đã huỷ (gửi ký cần tệp đã đăng ký + ít nhất một bên ký + hạn chưa
  qua; hồ sơ đã gửi đóng băng; từ chối đóng hồ sơ và huỷ các bên chờ
  còn lại). Hợp đồng đào tạo vẫn ở module hợp đồng điện tử và chứng chỉ
  số vẫn ở module chứng chỉ, sổ này không thay hai module đó; chưa nhà
  cung cấp ký số/CA ngoài, chưa gửi thông báo, chưa lưu tệp thật và
  không tự khẳng định giá trị pháp lý; giả định chờ chủ dự án chốt ghi
  ở mục 2.66 của đặc tả API.
- **35 Kênh Zalo OA/SMS/Email (GĐ9, P0):** nền trung tâm thông báo
  (mẫu tin, hộp thư, sở thích kênh, outbox, trigger, lịch nhắc, đẩy thời
  gian thực) đã có ở migration `0052`/`0064`; lát cắt tự chứa tiếp theo
  (migration `0117_notification_channels`) thêm sổ cấu hình kênh theo
  trung tâm (ba loại Zalo OA/SMS/email, vòng đời nháp → sẵn sàng → đã
  tắt, nhãn người gửi, tham chiếu cấu hình chỉ là tên biến môi
  trường/khoá vault — không lưu token/mật khẩu/secret — giờ yên lặng và
  hạn mức ngày/phút), định tuyến theo nhóm thông báo + ưu tiên và thử
  gửi nội bộ đánh giá trên outbox đang chờ (không gửi thật, không gọi
  nhà cung cấp, không đổi outbox, không tiêu hạn mức). Worker nhà cung
  cấp thật chờ chủ dự án chốt nhà cung cấp + credential; giả định chờ
  chốt ghi ở mục 2.67 của đặc tả API.
- **51 Trợ lý AI vận hành & chăm sóc (GĐ9, P2):** lát cắt tự chứa
  (migration `0118_operations_assistant`) thêm sổ đề xuất-duyệt theo
  trung tâm: quy tắc tất định trên dữ liệu nội bộ đã có (sĩ số lớp
  chưa đủ/sắp đầy, buổi học chưa có giáo viên, công việc nội bộ quá
  hạn SLA, khách tiềm năng quá hạn chăm sóc, hoá đơn học phí quá
  hạn) sinh đề xuất chờ duyệt, nhân viên đề xuất thủ công được,
  vòng đời chờ duyệt → đã duyệt → đã áp dụng hoặc từ chối kèm lý
  do, chạy lại không nhân đôi đề xuất đang mở. Sổ này là lớp đề
  xuất-duyệt, không thay dự báo vận hành (66), xếp lịch tự động
  (64), ghép giáo viên (65), quan trắc (83), công việc/SLA (54)
  hay AI tutor (62); không gọi AI bên ngoài, không gửi tin, không
  tự áp dụng thay đổi nghiệp vụ — “đã áp dụng” chỉ là ghi nhận sau
  khi làm tay ở module gốc. Nhà cung cấp AI thật chờ chủ dự án
  chốt nhà cung cấp + chi phí + dữ liệu; giả định chờ chốt ghi ở
  mục 2.68 của đặc tả API.
- **63 Chấm nói/AI review (GĐ4, P2):** đã triển khai lát cắt tự chứa
  (migration `0119_speaking_review`): sổ chấm nói theo trung tâm (thang
  chấm sáu mã ngôn ngữ, vòng đời nháp → đang dùng → đã tắt, tiêu chí kèm
  điểm tối đa nguyên và thứ tự duy nhất, thang/tiêu chí đóng băng sau
  kích hoạt), phiên chấm gắn học viên/lớp tuỳ chọn theo tham chiếu id,
  tham chiếu ghi âm + mã băm SHA-256 chỉ lưu tham chiếu/mã băm chứ không
  lưu tệp, điểm + nhận xét từng tiêu chí do nhân viên ghi với tổng điểm
  tính từ tiêu chí, vòng đời nháp → chờ duyệt → đã duyệt/đã trả lại/đã
  huỷ (gửi duyệt cần chấm đủ mọi tiêu chí). Rubric bài tập, chấm thi của
  giám khảo và AI tutor vẫn ở module riêng, sổ này không thay chúng;
  chưa nhận dạng giọng nói, chưa gọi AI ngoài và không tự khẳng định
  điểm tự động; giả định chờ chủ dự án chốt ghi ở mục 2.69 của đặc tả
  API.
- **69 Chatbot tư vấn tuyển sinh (GĐ5, P2):** lát cắt tự chứa
  (migration `0120_admissions_chatbot`) thêm kho câu hỏi thường gặp theo
  trung tâm (tám chủ đề học phí/lịch học/khoá học/đăng ký/học thử/địa
  điểm/chính sách/khác, từ khoá, ưu tiên hoà, vòng đời nháp → đã xuất
  bản → đã lưu trữ) và sổ hội thoại nội bộ (mở → chờ nhân viên → đóng,
  nhãn kênh, người phụ trách tuỳ chọn, tin khách/bot/nhân viên theo thứ
  tự): tin của khách khớp cục bộ xác định theo từ khoá (gấp dấu tiếng
  Việt, câu đã xuất bản khớp nhất trả lời kèm trích dẫn câu hỏi + điểm,
  không khớp chuyển nhân viên thay vì đoán), nhân viên trả lời thì gỡ
  trạng thái chờ. Không gọi AI bên ngoài, không widget công khai, không
  gửi tin ra ngoài, không thu thập tên/số điện thoại/email của khách;
  CRM tuyển sinh (tính năng 32) giữ thông tin liên hệ + phễu lead và
  trang đích (tính năng 70) giữ trang/biểu mẫu công khai, hội thoại
  chuyển nhân viên không tự tạo lead. Giả định chờ chốt ghi ở mục 2.70
  của đặc tả API.
- **73 Tổng đài/ghi âm tư vấn (GĐ5, P2):** đã triển khai lát cắt tự chứa
  (migration `0121_call_center`): sổ cuộc gọi tư vấn theo trung tâm
  (gọi vào/gọi ra, sáu mục đích, sáu kết quả, thời lượng, nhân viên phụ
  trách, hẹn gọi lại kèm cờ quá hẹn, liên kết tuỳ chọn tới lead CRM và
  lịch hẹn tư vấn, vòng đời đã ghi → chờ gọi lại → đã đóng kèm mở lại),
  số điện thoại chỉ lưu 4 số cuối + mã băm SHA-256 theo trung tâm chứ
  không lưu số đầy đủ (tra cuộc gọi cũ theo 4 số cuối, số đầy đủ
  không đi qua query string), tham chiếu ghi âm + mã băm SHA-256 + hạn lưu dạng ngày
  (quá hạn mới xoá tham chiếu được, xoá xong giữ mã băm làm dấu vết).
  Lead CRM vẫn giữ phễu tuyển sinh và lịch hẹn vẫn giữ lịch tư vấn/học
  thử, sổ này chỉ liên kết chứ không thay hai module đó và không tự
  chuyển lead/đặt lịch; chưa nối tổng đài/nhà cung cấp nào, chưa tự gọi
  ra, chưa gửi SMS/tin nhắn, chưa ghi âm và chưa lưu tệp ghi âm; giả
  định chờ chủ dự án chốt ghi ở mục 2.71 của đặc tả API.
- **75 Quét OCR giấy tờ (GĐ2, P2):** lát cắt tự chứa
  (migration `0122_document_ocr`) thêm sổ giấy tờ quét theo trung tâm
  (bảy loại căn cước/hộ chiếu/khai sinh/bằng cấp/chứng chỉ/bảng
  điểm/khác, tham chiếu tệp + mã băm SHA-256, không lưu tệp), lượt OCR
  (nhãn engine ghi tay `manual`/`not_run`, vòng đời chờ/đang xử
  lý/hoàn thành/thất bại/đã duyệt xong) và trường trích xuất chờ duyệt
  từng trường (độ tin cậy nguyên phần trăm, duyệt/sửa/từ chối, người
  duyệt; giá trị nhạy cảm che ở danh sách, không vào kiểm toán).
  Engine OCR thật, kho tệp và xử lý ngoài chờ chủ dự án chốt nhà cung
  cấp + quyết định dữ liệu; giả định chờ chốt ghi ở mục 2.72 của đặc
  tả API.
- **79 Nhượng quyền/white-label (P0):** thương hiệu đa trung tâm đang chạy
  thật (hồ sơ thương hiệu, tên miền phân giải, mẫu tin) đã có ở tính năng
  50/migration `0109` và hồ sơ pháp lý/ký số ở tính năng 78; lát cắt tự
  chứa tiếp theo (migration `0123_franchise_whitelabel`) thêm sổ đối tác
  nhượng quyền theo trung tâm (tên tổ chức, vòng đời tiềm năng → đang đàm
  phán → đang hoạt động → tạm ngưng/chấm dứt), gói thương hiệu white-label
  của đối tác (tên hiển thị, màu/logo tham chiếu, tên miền dạng chuỗi tham
  chiếu chưa kiểm chứng DNS, nháp/đang hoạt động, một gói hoạt động cho mỗi
  đối tác) và checklist mốc vận hành (sáu loại, bắt buộc/tuỳ chọn, hạn,
  trạng thái chưa làm/đang làm/đã xong/bị chặn/được miễn); đối tác chỉ hoạt
  động khi có gói đang hoạt động và mọi mốc bắt buộc đã xong/được miễn.
  Không phí/giá nhượng quyền, không hợp đồng/pháp lý thật, không
  DNS/chứng chỉ thật, không tạo tenant/trung tâm thật; giả định chờ chốt
  (kể cả PLATFORM_ADMIN có xem xuyên trung tâm hay không — chưa cấp) ghi ở
  mục 2.73 của đặc tả API.
- **Phi chức năng & vận hành sản phẩm:** hiệu năng/kiểm thử tải, quan trắc hệ
  thống, kiểm thử bảo mật/diễn tập khôi phục, di trú dữ liệu, đào tạo/hỗ trợ
  người dùng, quản lý phát hành, đo lường sản phẩm, quản trị chi phí vận hành,
  feature flag/A-B test/status page.

Nguyên tắc phạm vi: MVP giữ ở GĐ0–GĐ3 cộng thông báo tối thiểu; tính năng bổ
sung chỉ vào MVP khi được đánh dấu P0 trên Project. Không mở rộng phạm vi
code ngoài issue đã chốt khi chủ dự án chưa yêu cầu.


## 6. Đối tượng phục vụ và đa trung tâm

Hệ thống multi-tenant phục vụ đầy đủ các đối tượng: trẻ em, học sinh, sinh
viên và người đi làm. Mỗi trung tâm cấu hình theo đối tượng của mình (vai trò
phụ huynh bật/tắt, điểm danh ra/vào, học phí, nội dung, thông báo) thay vì
hệ thống chỉ tối ưu cho một phân khúc. Dữ liệu và cấu hình cách ly theo
`center_id` theo ADR-0011.


## 7. Phạm vi MVP và mô hình thương mại hoá (chốt 16/12/2026)

- **MVP làm đầy đủ các tính năng cốt lõi** vận hành trung tâm: tài khoản/phân
  quyền, dữ liệu nền, lớp/lịch/ghi danh, điểm danh, học tập/chấm điểm cơ bản,
  tài chính học phí, thông báo email/Zalo OA, báo cáo vận hành.
- **Tính năng nâng cao dùng AI làm phase sau** (AI tutor, AI chấm code nâng
  cao, dự báo, chatbot): thiết kế adapter sẵn nhưng không chặn MVP.
- **Mô hình thương mại:** công ty chủ quản (chủ dự án) bán phần mềm cho các
  công ty/trường học/trung tâm khác. Có khu vực quản lý dành riêng cho công
  ty chủ quản: quản lý tenant/trung tâm khách hàng, gói dịch vụ, giới hạn
  từng gói (học viên, lớp, cơ sở, tính năng, dung lượng), thời hạn dùng thử,
  gia hạn, khoá/mở tenant, hoá đơn phí phần mềm và báo cáo doanh thu nền tảng.
- Quản trị nền tảng tách khỏi quản trị trung tâm: công ty chủ quản không xem
  dữ liệu nghiệp vụ chi tiết của khách hàng trừ khi được cấp quyền hỗ trợ có
  thời hạn và ghi audit log.


## 8. Gói dịch vụ, quy mô năm đầu và giới hạn phiên (chốt 16/12/2026)

- **Gói dịch vụ cấu hình linh hoạt:** đơn vị kinh doanh tự cấu hình tên gói,
  giá, giới hạn học viên/lớp/cơ sở/tính năng/dung lượng và thời hạn dùng thử
  trong khu vực quản trị nền tảng; không hard-code gói trong code. Thay đổi
  gói áp dụng cho tenant mới/gia hạn, tenant đang dùng giữ điều khoản tới hết kỳ.
- **Quy mô năm đầu:** mục tiêu 5 trung tâm khách hàng; hạ tầng/NFR tính theo
  quy mô này kèm dư địa tăng trưởng, không đầu tư hạ tầng lớn trước nhu cầu.
- **Giới hạn phiên/thiết bị đồng thời mỗi tài khoản:** mobile 1, tablet 1,
  PC 1. Đăng nhập thiết bị mới cùng loại thu hồi phiên cũ cùng loại và thông
  báo cho người dùng; quản trị viên xem/thu hồi phiên theo quyền.


## 9. Gói dịch vụ mẫu ban đầu (tham khảo thị trường, cấu hình lại được)

Mức giá tham khảo mặt bằng phần mềm quản lý trung tâm tại Việt Nam; đơn vị
kinh doanh cấu hình lại tên/giá/giới hạn trong quản trị nền tảng.

| Gói mẫu | Giá khởi điểm | Học viên hoạt động | Cơ sở | Dung lượng | Tính năng |
| --- | ---: | ---: | ---: | ---: | --- |
| Khởi đầu | 299.000 ₫/tháng | 100 | 1 | 5 GB | Cốt lõi: lớp/lịch/điểm danh/học phí/thông báo |
| Tăng trưởng | 599.000 ₫/tháng | 300 | 3 | 20 GB | Cốt lõi + CRM tuyển sinh, báo cáo, Zalo OA |
| Chuyên nghiệp | 999.000 ₫/tháng | 1.000 | 10 | 100 GB | Toàn bộ tính năng cốt lõi, đa cơ sở, API/webhook |
| Doanh nghiệp | Liên hệ | Không giới hạn | Không giới hạn | Theo hợp đồng | Tuỳ chỉnh, SLA riêng, hỗ trợ ưu tiên |

- Dùng thử 14 ngày, không cần thẻ; thanh toán năm giảm tương đương 2 tháng.
- Vượt giới hạn học viên/dung lượng: cảnh báo trước, mua thêm hoặc nâng gói,
  không khoá dữ liệu đột ngột.
- Ngân sách kiểm thử xâm nhập độc lập và ASVS Level 3 là chi phí nội bộ của
  công ty chủ quản, **không tính riêng vào giá bán** cho khách hàng.

## 10. Tính năng bổ sung 92–103 (tham khảo hệ GEO, 17/12/2026; đồng bộ trạng thái 18/12/2026)

Rà soát bốn repo GEO (Guardian Exam Online) của chủ dự án — ứng dụng thi
desktop chống gian lận (DLL/loader), API quản trị thi và giao diện quản trị —
rút ra các tính năng LMS chưa có. Chỉ lấy ý tưởng tính năng, không sao chép
mã nguồn hay dữ liệu. Đối chiếu danh mục 1–91 để tránh trùng: chống gian lận
web (44), phúc khảo (44), kênh Zalo/SMS/email (35), quản lý phát hành (87)
và báo cáo quản trị (48) đã có nên không lặp lại.

Trạng thái 18/12/2026: cả 12 tính năng 92–103 đã gộp phía máy chủ + web
(PR #177–#188, issue #164–#175, migration `0053`–`0063` trừ 98 không
migration mới), tiếp nối là trigger/lịch thông báo, cảnh báo sĩ số, phân
tích vận hành, sao lưu/DR, hardening bảo mật, E2E, xuất kiểm toán,
validation phía client, hoàn học phí và hoá đơn/công nợ (#189–#203), docs
trạng thái #204. Hệ thống **chưa deploy**, chưa kiểm chứng đầu-cuối
PostgreSQL/trình duyệt/Casso/Tauri thật; nhà cung cấp email/Zalo/AI và
CAPTCHA/OTP thật chờ chủ dự án chốt, các giả định còn mở ghi ngay tại từng
mục dưới đây và trong [`api-specification.md`](../03-backend-data/api-specification.md).

- **92 Ứng dụng thi an toàn desktop (P1, Desktop/GĐ9):** chế độ thi khoá
  máy trong app Tauri — chặn chuyển ứng dụng, chụp màn hình, clipboard,
  phím tắt hệ thống trong phạm vi hệ điều hành cho phép; kiểm tra trước
  giờ thi (âm thanh, phông chữ, mạng, phiên bản app); nhật ký sự kiện gửi
  về máy chủ. Vai trò: STUDENT thi, TEACHER/EXAMINER giám sát. Đã triển
  khai phía máy chủ + bản web (issue #164, migration `0063_exam_client`):
  phiên thi an toàn gắn đề (kiểm tra trước giờ thi) hoặc lượt thi đang làm
  của chính học viên, kiểm tra mạng/âm thanh/phông chữ/màn hình do client
  báo, phiên bản app máy chủ đối chiếu chính sách tối thiểu tính năng 101
  (ép cập nhật thì trả `426 APP_VERSION_TOO_OLD`, không tạo phiên), trạng
  thái khoá máy client khai (toàn màn hình/kiosk), heartbeat 30 giây, sự
  kiện toàn vẹn (chuyển ứng dụng, chụp màn hình, clipboard, phím tắt, mất
  tiêu điểm…) máy chủ gán mức `info`/`warning`/`critical` và ghi kèm vào
  nhật ký lượt thi để bảng giám sát tính năng 93 cảnh báo, kết thúc
  `submitted`/`abandoned`, quá 12 giờ tự hết hạn, một học viên một phiên
  đang hoạt động (bắt đầu phiên mới đóng phiên cũ là `abandoned`); giám
  sát cho ACADEMIC_MANAGER/EXAMINER toàn trung tâm, TEACHER lớp mình dạy.
  Mọi khai báo của client chỉ tham khảo, không tự trừ điểm, không chặn
  luồng thi hiện tại. Khoá máy thật ở mức hệ điều hành thuộc lát cắt app
  Tauri (repo chưa có app desktop); việc bắt buộc dùng ứng dụng thi an
  toàn theo từng đề chưa chốt, mặc định không bắt buộc.
- **93 Giám sát phòng thi thời gian thực (P1, GĐ9):** bảng giám sát lượt
  thi đang diễn ra theo lớp/đề, cảnh báo sự kiện toàn vẹn, tạm dừng lượt,
  giao lại lượt mới, buộc nộp kèm lý do; mọi thao tác ghi kiểm toán. Đã
  triển khai phía máy chủ + trang quản trị (issue #165, migration
  `0062_exam_proctoring`): bảng giám sát + tổng hợp theo đề/lớp (trang web
  tự làm mới 10 giây, chưa dùng WebSocket riêng), cảnh báo từ nhật ký toàn
  vẹn hiện có (mức `watch`/`alert` chỉ tham khảo, không tự trừ điểm), tạm
  dừng đóng băng hạn nộp và chặn nộp bài — cho làm tiếp cộng đúng thời gian
  đã dừng vào hạn, giao lại huỷ lượt cũ kèm lý do (không tính vào số lượt
  tối đa, học viên tự bắt đầu lượt mới khi bài còn mở), buộc nộp kèm lý do
  chấm bằng đúng quy tắc nộp bài thường trên đáp án đã lưu (chưa từng nộp
  thì tính bài trống vì chưa có tự lưu đáp án); TEACHER chỉ lớp mình dạy,
  EXAMINER/ACADEMIC_MANAGER toàn trung tâm, mọi thao tác ghi kiểm toán kèm
  lý do.
- **94 Ma trận đề thi (P1, GĐ7 bổ sung):** mẫu ma trận theo
  chương/chủ đề × mức độ × dạng câu, sinh đề đúng ma trận, cảnh báo ô
  thiếu câu hỏi, tái dùng mẫu giữa các kỳ. Đã triển khai phía máy chủ +
  trang quản trị (issue #166, migration `0053_exam_matrix_templates`,
  module `exams/matrix.rs`): mẫu theo môn (tuỳ chọn gắn khoá của môn), ô
  chương/chủ đề × mức độ × dạng câu kèm số câu/điểm, sinh đề đúng ma trận
  và báo ô thiếu câu hỏi thay vì sinh đề lệch.
- **95 Thư mục/nhãn/chia sẻ ngân hàng (P1, GĐ7 bổ sung):** tổ chức câu
  hỏi và đề theo thư mục/nhãn, chia sẻ cho giáo viên/nhóm/trung tâm khác
  theo quyền đọc/dùng/sửa, thu hồi chia sẻ. Đã triển khai phía máy chủ +
  trang quản trị (issue #167, migration `0054_bank_folders_tags_shares`,
  module `exams/organization.rs`): ba cây thư mục câu hỏi/đề/ma trận (tối
  đa 5 cấp, chống vòng lặp), nhãn dùng chung toàn trung tâm, chia sẻ
  đọc/dùng/sửa cho giáo viên/nhóm trong cùng trung tâm và thu hồi được;
  chia sẻ xuyên trung tâm chưa mở (cách ly tenant ADR-0011).
- **96 Nhóm giáo viên & lớp dùng chung (P1, GĐ9):** nhóm bộ môn, mời và
  duyệt yêu cầu tham gia, lớp dùng chung nhiều giáo viên với quyền theo
  lớp (xem/chấm/quản trị), rời nhóm không mất dữ liệu lớp. Đã triển khai
  phía máy chủ + trang quản trị (issue #168, migration
  `0056_teacher_groups_shared_classes`, module `teacher_group`): nhóm bộ
  môn, lời mời/yêu cầu tham gia có duyệt, quyền trong lớp dùng chung
  `view`/`grade`/`admin` không nâng quyền toàn trung tâm, rời nhóm giữ
  nguyên dữ liệu và điểm đã chấm.
- **97 Thùng rác & khôi phục (P1, GĐ9):** danh sách bản ghi đã xoá mềm
  (lớp, đề, câu hỏi, khoá học) theo trung tâm, khôi phục trong hạn lưu
  cấu hình được, xoá vĩnh viễn chỉ SUPER_ADMIN và ghi kiểm toán. Đã triển
  khai phía máy chủ + trang quản trị (issue #169, migration
  `0055_trash_permissions`, module `trash`): 10 domain dữ liệu
  gốc/ngân hàng đề khôi phục an toàn được, hạn lưu dự kiến 90 ngày là giả
  định chờ chủ dự án chốt (chỉ hiển thị/cảnh báo quá hạn, chưa có job tự
  xoá), khôi phục SUPER_ADMIN/ACADEMIC_MANAGER, xoá vĩnh viễn chỉ
  SUPER_ADMIN khi không còn bản ghi tham chiếu.
- **98 Thông báo thời gian thực trong ứng dụng (P1, GĐ9):** kênh
  WebSocket đẩy sự kiện điểm mới, trả lời Q&A, cảnh báo vắng, sự cố buổi
  học tới web/desktop/mobile đang đăng nhập; bổ sung cho Zalo/SMS/email
  (35), có trạng thái đã đọc và giới hạn kết nối theo phiên. Đã triển
  khai phía máy chủ + web (issue #170, không migration mới): vé WebSocket
  dùng một lần 30 giây gắn trung tâm/người dùng/phiên (access token không
  đi trong URL), đẩy thông báo mới và đồng bộ đã đọc, giới hạn 5
  socket/phiên và 10/người dùng (giả định vận hành); trigger tự động theo
  sự kiện nghiệp vụ đã bổ sung ở #189–#191, hub trong bộ nhớ tiến trình
  nên triển khai nhiều instance cần bus dùng chung ở lát cắt sau.
- **99 Gói luyện thi trả phí (P2, GĐ8 bổ sung):** bán gói lượt thi/thời
  hạn truy cập ngân hàng đề qua luồng thanh toán hiện có, trừ lượt nguyên
  tử, hết hạn không khoá dữ liệu đã làm. Đã triển khai (issue #171,
  migration `0057_practice_packs`): SUPER_ADMIN/ACADEMIC_MANAGER cấu hình
  gói theo môn/mọi môn, STUDENT/PARENT mua qua VietQR dùng chung, bài
  luyện nhanh của môn có gói mở bán trừ lượt nguyên tử, hết hạn/hết lượt
  chỉ chặn lượt mới.
- **100 In đề giấy & gói đề offline (P1, Desktop/GĐ9):** xuất đề giấy
  nhiều mã đề kèm đáp án tách rời; gói đề mã hoá tải trước cho phòng máy
  không mạng, làm bài offline và đồng bộ bài nộp khi có mạng, chống sửa
  bài sau nộp bằng mã băm. Đã triển khai phía máy chủ + trang quản trị
  (issue #172, migration `0058_offline_exam_packages`):
  ACADEMIC_MANAGER/TEACHER/EXAMINER tạo gói 1–20 mã đề xáo trộn tất định,
  đề học viên và đáp án là hai tài liệu tách riêng, gói AES-256-GCM chỉ
  chứa đề học viên (khoá cấp một lần qua kênh riêng), đồng bộ bài nộp
  kiểm tra mã băm SHA-256, gửi lặp y hệt trả kết quả cũ; ứng dụng thi
  desktop giải mã/làm bài offline thuộc tính năng 92.
- **101 Kích hoạt thiết bị & ép phiên bản (P1, Desktop/Mobile):** đăng ký
  thiết bị theo tài khoản, thu hồi thiết bị lạ, phiên bản app tối thiểu
  theo nền tảng, cập nhật bắt buộc khi có bản vá bảo mật. Đã triển khai
  phía máy chủ + trang quản trị (issue #173, migration
  `0059_device_activation`): app desktop/mobile đăng ký thiết bị vào tài
  khoản (mã thiết bị chỉ lưu băm SHA-256, đăng ký lại là heartbeat),
  chính chủ thu hồi thiết bị lạ (kết thúc phiên cùng loại, không tự kích
  hoạt lại), SUPER_ADMIN quản lý thiết bị toàn trung tâm và chính sách
  phiên bản tối thiểu theo nền tảng — chưa cấu hình thì không ai bị chặn,
  cập nhật bắt buộc trả `426 APP_VERSION_TOO_OLD`; app Tauri tự lưu mã
  thiết bị/chặn giao diện thuộc lát cắt client.
- **102 CAPTCHA & OTP chống lạm dụng (P1, GĐ9):** CAPTCHA cho đăng ký/
  đăng nhập bất thường, OTP xác minh khi vào thi quan trọng; nhà cung cấp
  qua adapter, không chặn người dùng thật khi dịch vụ lỗi. Đã triển khai
  phía máy chủ + trang quản trị (issue #174, migration
  `0060_captcha_exam_otp`): chính sách theo trung tâm do SUPER_ADMIN bật/
  tắt (mặc định tắt hết, luồng hiện hữu không đổi), CAPTCHA nội bộ dạng
  câu hỏi tính toán cho đăng ký khi trung tâm chọn và cho đăng nhập sai
  nhiều lần gần đây (adapter nhà cung cấp ngoài chưa có thông tin xác
  thực nên tự dự phòng nội bộ — fail-open), OTP 6 số xác minh trước khi
  vào bài giữa kỳ/cuối kỳ (mã chỉ lưu băm, hết hạn/giới hạn lần thử/gửi
  lại, tiêu thụ một lần khi bắt đầu lượt thi); kênh gửi OTP thật
  (SMS/email/Zalo) và nhà cung cấp CAPTCHA ngoài chờ chủ dự án chốt.
- **103 Phân tích câu hỏi sau thi (P1, GĐ9):** độ khó thực tế, độ phân
  biệt, tỷ lệ chọn từng phương án, thống kê theo đề/lớp; gợi ý sửa/loại
  câu hỏi kém chất lượng, không tự sửa ngân hàng. Đã triển khai phía máy
  chủ + trang quản trị (issue #175, migration `0061_item_analysis` chỉ
  cấp quyền, không thêm bảng): tính khi đọc từ snapshot đề + bài nộp đã
  chấm (độ khó `p`, độ phân biệt nhóm trên/dưới 27% `D`, tương quan
  point-biserial, tỷ lệ chọn từng phương án, phân phối điểm theo
  đề/lớp/toàn trung tâm), gắn cờ chất lượng + gợi ý giữ/sửa/loại khi câu
  hỏi xuất hiện ít nhất 20 lượt; TEACHER chỉ xem lớp mình dạy,
  EXAMINER/ACADEMIC_MANAGER xem toàn trung tâm, gợi ý chỉ tham khảo —
  không tự sửa/lưu trữ câu hỏi trong ngân hàng.

Trạng thái bổ sung 20/12/2026 — **44 Chống gian lận học tập & phúc khảo
(GĐ7):** phần chống gian lận cơ bản đã có từ trước (một phiên thi trực
tiếp/học viên, nhật ký toàn vẹn lượt thi, migration `0045`; giám sát
phòng thi/máy thi ở các lát cắt 95/97); phần phúc khảo nay đã triển
khai phía máy chủ + trang web (migration `0094_grade_appeals`): học
viên phúc khảo điểm bài tập đã công bố hoặc điểm bài thi đã nộp kèm lý
do bắt buộc trong 14 ngày sau công bố, một yêu cầu đang mở/mục tiêu;
giáo viên phụ trách lớp, EXAMINER được phân công chấm bài tập đó hoặc
SUPER_ADMIN/ACADEMIC_MANAGER xét điều chỉnh điểm thật (cùng transaction,
sổ điểm tự cập nhật) hoặc giữ nguyên kèm lý do; cấm tự xét yêu cầu của
mình; học viên xem của mình, phụ huynh đã liên kết xem của con.
Giả định chờ chủ dự án chốt: hạn 14 ngày, gửi lại sau khi đã xét/rút
nếu còn hạn, EXAMINER chỉ xét phúc khảo bài tập được phân công, trợ
giảng/TA không xét, CLASS_COORDINATOR chỉ đọc giám sát; chưa phí phúc
khảo/hội đồng nhiều cấp/thông báo tự động, chưa deploy.

Trạng thái bổ sung 20/12/2026 — **65 Ghép giáo viên với lớp (GĐ3):**
đã triển khai phía máy chủ + trang web (migration
`0095_teacher_matching`): hồ sơ năng lực theo giáo viên/trợ giảng–môn
học (mức năng lực, trần buổi/giờ tuần, cơ sở ưu tiên), xếp hạng ứng
viên xác định thang 100 cho lớp đang lên kế hoạch/đang diễn ra
(năng lực môn 35, lịch rảnh khớp buổi học 25, tải tuần so với trần
20, cơ sở ưu tiên 10, kinh nghiệm dạy cùng khoá/môn 10) kèm lý do
từng thành phần; loại cứng người không hoạt động, đã giữ vai trò
trong lớp, trùng lịch buổi học hoặc nghỉ phép đã duyệt trùng buổi
học; quản lý xác nhận phân công thì ghi giáo viên/trợ giảng của lớp,
lan xuống buổi sắp tới và ghi lịch sử kèm snapshot điểm trong một
transaction có kiểm tra lại xung đột; tổng hợp lớp chưa có giáo
viên/trợ giảng và người quá tải tuần tới. Giả định chờ chủ dự án
chốt: trọng số/điểm từng mức năng lực, trần mặc định 20 buổi/40 giờ
khi chưa có hồ sơ, tải đo 7 ngày tới trừ lớp đích, lịch rảnh trung
tính khi lớp chưa có buổi sắp tới, CLASS_COORDINATOR chỉ đọc không
áp dụng phân công; chưa tự động phân công/sinh lịch/ảnh hưởng
lương/thông báo tự động, chưa deploy.

Trạng thái bổ sung 20/12/2026 — **85 Di trú dữ liệu & đối chiếu
(GĐ2):** đã triển khai phía máy chủ + trang web (migration
`0096_data_migration_reconciliation`): sổ đợt di trú theo trung tâm
(mã duy nhất, hệ thống nguồn, ngày cắt chuyển dự kiến) với vòng đời
nháp → đang di trú → chạy song song → đã chốt, quay lui được cả sau
chốt, huỷ giữ trong sổ; đối chiếu số lượng nguồn–đích theo bộ dữ
liệu (học viên/giáo viên/lớp/ghi danh/môn/khoá/hoá đơn/khác), trạng
thái khớp/còn chênh lệch/đã chấp nhận kèm giải thích; chốt đợt bị
chặn khi chưa có dòng đối chiếu hoặc còn chênh lệch chưa xử lý và
người tạo không tự chốt (bốn mắt); biên bản bất biến cho chạy song
song/chốt/quay lui/ghi chú; chỉ SUPER_ADMIN/ACADEMIC_MANAGER. Ranh
giới: sổ + cổng đối chiếu + biên bản, không tự chuyển dữ liệu,
không so khớp từng dòng, không tự chạy quay lui. Giả định chờ chủ
dự án chốt: danh mục bộ dữ liệu, vòng đời, điều kiện chốt và bốn
mắt như trên; chưa deploy.

Trạng thái bổ sung 20/12/2026 — **87 Quản lý phát hành & quay lui
(GĐ9):** đã triển khai phía máy chủ + trang web (migration
`0097_release_management`): sổ bản phát hành theo trung tâm (mã
duy nhất, phiên bản, môi trường, ngày dự kiến, phiên bản trước,
kế hoạch quay lui) với vòng đời nháp → chờ phê duyệt → đã phê
duyệt → đã phát hành → đã quay lui, trả về nháp khi rà soát chưa
đạt, huỷ giữ trong sổ; kiểm tra cổng trước phát hành theo danh
mục (kiểm thử/sao lưu/migration/bảo mật/smoke test/tài liệu/kế
hoạch quay lui/khác) với kết quả chờ/đạt/không đạt/miễn trừ (đạt
bắt buộc bằng chứng, miễn trừ bắt buộc giải thích); phê duyệt bị
chặn khi chưa có kiểm tra, còn kiểm tra chờ/không đạt, chưa có kế
hoạch quay lui hoặc người tạo tự phê duyệt (bốn mắt), người ghi
nhận phát hành không tự ghi nhận quay lui (bốn mắt); biên bản bất
biến rà soát/phê duyệt/phát hành/quay lui/ghi chú; chỉ
SUPER_ADMIN/ACADEMIC_MANAGER. Ranh giới: sổ + cổng
kiểm tra/phê duyệt + ghi nhận quay lui, không tự deploy, không tự
quay lui thật. Giả định chờ chủ dự án chốt: danh mục môi
trường/kiểm tra cổng, vòng đời, điều kiện phê duyệt và bốn mắt
như trên; chưa deploy.

Trạng thái bổ sung 21/12/2026 — **74 Lịch hẹn tư vấn & học thử
(GĐ5):** đã triển khai phía máy chủ + trang web (migration
`0098_consultation_appointments`): lịch hẹn tư vấn/học thử theo
trung tâm gắn lead CRM/cơ sở tuỳ chọn, phân công một nhân viên
phụ trách với chặn trùng giờ lịch mở, vòng đời đã đặt → đã xác
nhận → hoàn thành (kèm kết quả ghi danh/chăm sóc tiếp/không quan
tâm/khác)/không đến/đã huỷ kèm lý do, sửa/dời lịch khi còn mở;
đặt học thử chuyển lead còn mới/đã liên hệ sang đã đặt học thử;
SA/AM/CC quản trị, giáo viên chỉ đọc lịch được phân công. Ranh
giới: đặt lịch + ghi kết quả, không tự gửi nhắc lịch, không tự
ghi danh/tạo tài khoản/hoá đơn. Giả định chờ chủ dự án chốt:
danh mục loại/hình thức/kết quả, vòng đời, thời lượng 15–480
phút, chặn trùng giờ, chuyển lead và phân quyền như trên; chưa
deploy.

Trạng thái bổ sung 21/12/2026 — **46 Việc làm & cựu học viên
(GĐ9):** đã triển khai phía máy chủ + trang web (migration
`0099_careers_alumni`): sổ cựu học viên theo trung tâm kèm cờ
đồng ý liên hệ (từ chối liên hệ tự xoá cờ), tin tuyển dụng của
doanh nghiệp vòng đời nháp → đang đăng → đã đóng, hồ sơ ứng
tuyển phễu đã ứng tuyển → sàng lọc → phỏng vấn → offer → đã
nhận việc (thoát không phù hợp/đã rút, chỉ tiến không lùi, một
hồ sơ sống cho mỗi người trên một tin, chỉ ứng tuyển tin đang
đăng còn hạn); SA/AM/CC quản trị, học viên chỉ xem tin đang
đăng, tự ứng tuyển/rút hồ sơ của mình và không xem sổ cựu học
viên. Ranh giới: sổ + tin nội bộ + phễu, không nối sàn việc làm
ngoài, không lưu tệp CV, không tự gửi thông báo, đã nhận việc
không tạo hợp đồng/lương/tài khoản. Giả định chờ chủ dự án
chốt: danh mục trạng thái/hình thức/kinh nghiệm, vòng đời, phễu
và phân quyền như trên; chưa deploy.

Trạng thái bổ sung 21/12/2026 — **71 Hồ sơ năng lực số
(GĐ7):** đã triển khai phía máy chủ + trang web (migration
`0100_digital_portfolio`): học viên giữ mục kỹ năng/dự
án/thành tích/ngoại ngữ gắn khoá tuỳ chọn kèm liên kết
minh chứng https, vòng đời nháp → đã xuất bản trong trung
tâm → đã lưu trữ (đã lưu trữ khoá sửa, xoá mềm chỉ
nháp/đã lưu trữ), giáo viên/SA/AM xác nhận mục đã xuất
bản (một xác nhận sống mỗi người mỗi mục, không tự xác
nhận, thu hồi được); SA/AM/CC giám sát toàn trung tâm,
giáo viên chỉ đọc mục đã xuất bản, học viên đọc mục của
mình + mục đã xuất bản của trung tâm. Ranh giới: mục hồ
sơ + xác nhận trong trung tâm, không lưu tệp/CV, không
liên kết công khai ngoài trung tâm, không tự gửi thông
báo, không cấp chứng chỉ. Giả định chờ chủ dự án chốt:
danh mục loại/mức độ, vòng đời, phạm vi hiển thị mục đã
xuất bản và phân quyền như trên; chưa deploy.

Trạng thái bổ sung 21/12/2026 — **66 Dự báo vận hành
(GĐ9):** đã triển khai phía máy chủ + trang web (migration
`0101_operations_forecast`): dự báo theo tháng từ dữ liệu
trung tâm đã có (ghi danh mới, học viên đang học, doanh
thu học phí đã thu, tỷ lệ điểm danh) bằng xu hướng tuyến
tính hoặc trung bình trượt 3 tháng, lịch sử 3–24 tháng đã
kết thúc, tầm dự báo 1–12 tháng từ tháng hiện tại, khoảng
dao động ±1,96 sai số dư, lưu điểm lịch sử/dự báo từng lần
chạy và đối chiếu thực tế kèm MAPE khi tháng kết thúc;
vòng đời đã chạy → đã lưu trữ (khoá đối chiếu, xoá mềm chỉ
bản đã lưu trữ); SA/AM chạy/đối chiếu/lưu trữ/xoá, CC chỉ
đọc. Ranh giới: dự báo xác định từ dữ liệu sẵn có, không
AI/dịch vụ ngoài, không tự gửi thông báo, không ghi ngược
bảng nguồn. Giả định chờ chủ dự án chốt: chỉ số/phương
pháp/mặc định lịch sử–tầm dự báo/ngưỡng 3 tháng/khoảng dao
động/cách tính học viên đang học và phân quyền như trên;
chưa deploy.

Trạng thái bổ sung 21/12/2026 — **81 Cờ tính năng, A/B
test & trang trạng thái (GĐ9):** đã triển khai phía máy
chủ + trang web (migration `0102_feature_flags_status`):
cờ tính năng theo từng trung tâm với khoá slug chữ thường không đổi, duy nhất trong các cờ còn sống của trung tâm (trùng khoá `409 FEATURE_FLAG_KEY_ALREADY_EXISTS`), vòng đời `draft` → `active` ↔ `paused` → `archived` (cờ đang bật phải tạm dừng trước khi lưu trữ, đã lưu trữ khoá sửa, xoá mềm chỉ nháp/đã lưu trữ và giải phóng khoá, sai vòng đời `422 FEATURE_FLAG_INVALID_TRANSITION`, cờ trung tâm khác trả `404 FEATURE_FLAG_NOT_FOUND`); tỷ lệ triển khai và tỷ lệ nhóm thử nghiệm nguyên phần trăm, đánh giá cho một đối tượng bằng bucket xác định (hash FNV-1a trên trung tâm + khoá cờ + mã đối tượng, bucket triển khai và bucket A/B độc lập nên tăng tỷ lệ triển khai không làm đối tượng mất quyền hay đổi nhóm đối chứng/thử nghiệm, chỉ cờ `active` mới bật được, mã đối tượng chỉ dùng để băm, không lưu và không kiểm toán); sự cố trạng thái mức nhẹ/nặng/nghiêm trọng vòng đời đang điều tra/đã xác định nguyên nhân/đang theo dõi → đã xử lý xong (đã xong là cuối, giữ làm lịch sử, sai vòng đời `422 STATUS_INCIDENT_INVALID_TRANSITION`, sự cố trung tâm khác trả `404 STATUS_INCIDENT_NOT_FOUND`); trang trạng thái chung `outage` khi có sự cố nghiêm trọng đang mở, `degraded` khi có sự cố đang mở khác, `operational` khi không còn sự cố mở, kèm tổng hợp cờ theo trạng thái và sự cố theo mức độ; kiểm toán cùng transaction chỉ khoá/trạng thái/mức độ/tỷ lệ, không mô tả cờ/nội dung sự cố/mã đối tượng. Quyền `feature_flags:read` SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (đọc cờ, đánh giá phân nhóm, đọc trang trạng thái/sự cố), `feature_flags:manage` SUPER_ADMIN/ACADEMIC_MANAGER (tạo/sửa/bật/tạm dừng/lưu trữ/xoá cờ, mở và chuyển trạng thái sự cố); vai tuỳ biến có quyền một mình hoặc tài khoản nền tảng không qua được. **Ranh giới:** chỉ lưu định nghĩa cờ, bản ghi sự cố và đánh giá xác định trong trung tâm; không nối dịch vụ cờ bên ngoài, không tự gửi thông báo, không công khai trang trạng thái ra ngoài (vẫn sau quyền nhân viên), cờ chỉ có tác dụng ở nơi mã nguồn chọn đánh giá nó. **Giả định chờ chủ dự án chốt:** khoá cờ không đổi/duy nhất trong trung tâm, vòng đời cờ và sự cố như trên, tỷ lệ nguyên phần trăm, đánh giá là màn kiểm tra của nhân viên dưới quyền đọc và không kiểm toán, trạng thái chung theo mức độ sự cố đang mở, phân quyền như trên; chưa deploy, chưa kiểm chứng trình duyệt thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **70 Trang đích & mẫu biểu tự dựng
(GĐ9):** đã triển khai phía máy chủ + trang web (migration
`0103_landing_pages_forms`): trang đích theo từng trung tâm với slug
chữ thường không đổi, duy nhất trong các trang còn sống của trung
tâm (trùng slug `409 LANDING_PAGE_SLUG_ALREADY_EXISTS`), tiêu
đề/dòng giới thiệu/nội dung/nhãn nút kêu gọi và biểu mẫu tự dựng
JSON tối đa 20 trường (khoá slug duy nhất trong biểu mẫu, nhãn, loại
văn bản ngắn/email/số điện thoại/số/văn bản dài/chọn một trong danh
sách, cờ bắt buộc, lựa chọn 2–20 chỉ cho trường chọn; khoá lạ trong
định nghĩa bị từ chối), vòng đời `draft` → `published` ↔ `paused` →
`archived` (trang đang xuất bản phải tạm dừng trước khi lưu trữ, đã
lưu trữ khoá sửa, xoá mềm chỉ nháp/đã lưu trữ và giải phóng slug,
lượt gửi giữ làm lịch sử, sai vòng đời `422
LANDING_PAGE_INVALID_TRANSITION`, trang trung tâm khác trả `404
LANDING_PAGE_NOT_FOUND`); endpoint công khai không xác thực `GET
/api/v1/public/landing-pages/{centerSlug}/{pageSlug}` chỉ trả trang
đang xuất bản (nội dung + định nghĩa biểu mẫu, không trạng thái nội
bộ) và `POST .../submissions` nhận lượt gửi khi trang đang xuất bản,
câu trả lời kiểm tra theo định nghĩa biểu mẫu (trường bắt buộc, dạng
email/số điện thoại/số, thuộc danh sách lựa chọn, trần độ dài theo
loại, khoá lạ bị từ chối, câu trả lời tuỳ chọn để trống không lưu),
lưu JSON trạng thái `new`, dùng chung giới hạn tần suất của endpoint
nhạy cảm theo IP (một bucket chung, slug không tạo bucket mới), chưa
nối CAPTCHA (tính năng 102 riêng); trung tâm không tồn tại/slug
không tồn tại/trang chưa xuất bản đều trả cùng `404
LANDING_PAGE_NOT_FOUND`; nhân viên xử lý lượt gửi theo phễu `new` →
`contacted` → `converted` hoặc `new`/`contacted` → `rejected` (đã
chuyển đổi/từ chối là cuối, sai phễu `422
FORM_SUBMISSION_INVALID_TRANSITION`, lượt gửi trung tâm khác trả
`404 FORM_SUBMISSION_NOT_FOUND`), danh sách lượt gửi lọc trạng
thái/trang đích, tổng hợp trang theo trạng thái và lượt gửi theo
phễu; kiểm toán cùng transaction chỉ slug/trạng thái/số lượng (lượt
gửi công khai actor trống), không nội dung trang/câu trả lời/dữ liệu
cá nhân. Quyền `landing_pages:read`
SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR (đọc trang/tổng
hợp/lượt gửi), `landing_pages:manage` SUPER_ADMIN/ACADEMIC_MANAGER
(tạo/sửa/xuất bản/tạm dừng/lưu trữ/xoá trang, chuyển trạng thái lượt
gửi); vai tuỳ biến có quyền một mình hoặc tài khoản nền tảng không
qua được, endpoint công khai không cần quyền. Frontend trang
`/dashboard/landing-pages` (thẻ tổng hợp, form tạo/sửa trang kèm
trình dựng trường biểu mẫu thêm/xoá trường, bảng trang và bảng lượt
gửi 20 dòng/trang chọn 20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ
liệu, xuất bản/tạm dừng/lưu trữ/xoá trang, liên hệ/chuyển đổi/từ
chối lượt gửi) + menu 3 vai; type vào `packages/api-client`, thông
điệp lỗi tiếng Việt cho mã mới. Danh mục API 677 → 691 hàng (673 →
687 duy nhất; mục 2.53 mới 14 endpoint), OpenAPI 670 → 684
operation. **Ranh giới:** chỉ lưu định nghĩa trang và lượt gửi biểu
mẫu trong trung tâm; máy chủ không tự dựng trang web công khai
(client đọc API công khai rồi hiển thị), không tự gửi thông
báo/email, không tạo khách tiềm năng CRM/học viên/tài khoản từ lượt
gửi, không nối dịch vụ biểu mẫu/CAPTCHA/phân tích bên ngoài. **Giả
định chờ chủ dự án chốt:** slug không đổi/duy nhất trong trung tâm,
vòng đời trang và phễu lượt gửi như trên, tối đa 20 trường với 6
loại trường, endpoint công khai không xác thực chỉ cho trang đang
xuất bản và dùng chung giới hạn tần suất endpoint nhạy cảm (chưa
CAPTCHA), sửa trang đang xuất bản có tác dụng ngay trên bản công
khai, phân quyền như trên; chưa deploy, chưa kiểm chứng trình duyệt
thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **72 In ấn hàng loạt (GĐ9):** đã
triển khai phía máy chủ + trang web (migration `0104_bulk_printing`):
lô in theo từng trung tâm theo loại tài liệu (chứng chỉ, thẻ học
viên, biên lai, bảng điểm/học bạ, hợp đồng, bảng điểm danh, đề thi
giấy, tài liệu khác) với 1–500 mục người nhận theo thứ tự in (họ tên,
mã tham chiếu tuỳ chọn, 1–100 trang/mục), thiết lập giấy chung (khổ
A4/A5/A3/Letter/thẻ, dọc/ngang, đen trắng/màu, in hai mặt, 1–20 bản
mỗi mục, ưu tiên thường/cao/khẩn), tổng trang = trang các mục × số
bản; vòng đời `draft` → `queued` → `printing` → `completed` (hoặc
`failed` khi còn mục lỗi lúc kết thúc, mục chưa ghi kết quả tính là
đã in), huỷ từ nháp/chờ in/đang in, ghi kết quả từng mục
(chưa in/đã in/lỗi/bỏ qua) chỉ khi lô đang chờ/đang in, xoá mềm chỉ
lô nháp/đã xong/có mục lỗi/đã huỷ kèm các mục, sai vòng đời `422
PRINT_BATCH_INVALID_TRANSITION`, lô trung tâm khác trả `404
PRINT_BATCH_NOT_FOUND`, mục ngoài lô trả `404 PRINT_ITEM_NOT_FOUND`;
danh sách lọc trạng thái/loại tài liệu/tìm tiêu đề (đang in và đang
chờ lên trước theo ưu tiên), tổng hợp lô theo trạng thái kèm tổng
mục/mục đã in/tổng trang; kiểm toán cùng transaction chỉ loại tài
liệu/trạng thái/số lượng, không tên người nhận/ghi chú. Quyền
`print:read` và `print:manage` SUPER_ADMIN/ACADEMIC_MANAGER/
CLASS_COORDINATOR (in ấn là việc quầy lễ tân hằng ngày); vai tuỳ biến
có quyền một mình hoặc tài khoản nền tảng không qua được. Frontend
trang `/dashboard/print-batches` (thẻ tổng hợp, form tạo lô với danh
sách người nhận mỗi dòng một người, bảng 20 dòng/trang chọn
20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ liệu, panel chi tiết mục
kèm ghi kết quả từng mục) + menu 3 vai; type vào
`packages/api-client`, thông điệp lỗi tiếng Việt cho mã mới. Danh
mục API 691 → 701 hàng (687 → 697 duy nhất; mục 2.54 mới 10
endpoint), OpenAPI 684 → 694 operation. **Ranh giới:** chỉ sổ lô in
và hàng đợi trong trung tâm; không dựng tài liệu, không lưu file,
không nối máy in/dịch vụ in, không tự gửi thông báo — nhân viên in
từ màn hình nguồn rồi ghi kết quả từng mục. **Giả định chờ chủ dự án
chốt:** tám loại tài liệu, khổ giấy/hướng/màu/hai mặt, 1–20 bản mỗi
mục, ưu tiên ba mức, trần 500 mục và 100 trang/mục, vòng đời và quy
tắc kết thúc như trên, phân quyền như trên; chưa deploy, chưa kiểm
chứng trình duyệt thật, Project #12 chưa đồng bộ (PAT không có quyền
Projects).

Trạng thái bổ sung 21/12/2026 — **77 Xe đưa đón/bán trú/y tế (GĐ9):** đã triển khai phía máy chủ + trang web: xe đưa đón/bán trú/y tế theo từng trung tâm (tính năng 77, migration `0105_student_care`, module `student_care::{handler,service,repository}`): tuyến xe theo chiều đón/trả/đón-trả với biển số, tài xế, sức chứa 1–100 chỗ (mặc định 16), giờ khởi hành HH:MM và danh sách học sinh theo thứ tự điểm đón/trả (họ tên, mã học sinh tuỳ chọn, điểm đón/trả, điện thoại phụ huynh, tối đa 100 học sinh khi tạo, danh sách phải vừa sức chứa `422 TRANSPORT_ROUTE_FULL`, trùng học sinh trên tuyến `409 TRANSPORT_PASSENGER_ALREADY_REGISTERED`, khoá ngoại tổ hợp `(route_id, center_id)`); vòng đời tuyến `draft` → `active` ↔ `suspended` → `archived` (tuyến đang chạy phải tạm dừng trước khi lưu trữ/xoá, xoá mềm chỉ nháp/tạm dừng/đã lưu trữ kèm danh sách, sai vòng đời `422 TRANSPORT_ROUTE_INVALID_TRANSITION`, tuyến trung tâm khác `404 TRANSPORT_ROUTE_NOT_FOUND`, học sinh ngoài tuyến `404 TRANSPORT_PASSENGER_NOT_FOUND`), ghi kết quả từng học sinh (đã đăng ký/đã lên xe/đã xuống xe/vắng/huỷ chỗ, huỷ chỗ giải phóng ghế, đặt lại về đã đăng ký cho lượt sau) chỉ khi tuyến đang chạy, thêm học sinh vào tuyến nháp/đang chạy với kiểm tra trùng và sức chứa dưới khoá dòng tuyến; bán trú theo học sinh theo ngày (bữa ăn trưa/ăn nhẹ/trưa+nhẹ/không ăn, cờ ngủ trưa, lưu ý ăn uống/dị ứng, một bản ghi còn sống cho mỗi học sinh mỗi ngày `409 BOARDING_RECORD_ALREADY_EXISTS`, vòng đời `registered` → `present` → `completed` hoặc `registered` → `absent`/`cancelled`, xoá mềm chỉ bản ghi đã đăng ký/đã huỷ, ngày đã có mặt giữ làm lịch sử, sai vòng đời `422 BOARDING_RECORD_INVALID_TRANSITION`, bản ghi trung tâm khác `404 BOARDING_RECORD_NOT_FOUND`); hồ sơ y tế học sinh (khám sức khoẻ/tiêm chủng/dùng thuốc/ốm/chấn thương/khác, mức độ nhẹ/trung bình/nặng/nghiêm trọng, ngày xảy ra, nội dung, xử lý đã thực hiện, cờ đã báo phụ huynh, ngày tái kiểm tra không trước ngày xảy ra, vòng đời `open` → `monitoring`/`referred` → `resolved` với đã xử lý xong là cuối và giữ làm lịch sử không xoá, sai vòng đời `422 MEDICAL_RECORD_INVALID_TRANSITION`, hồ sơ trung tâm khác `404 MEDICAL_RECORD_NOT_FOUND`); tổng hợp tuyến đang chạy/học sinh đã lên xe/bán trú hôm nay/hồ sơ y tế đang mở và nặng chưa xong; kiểm toán cùng transaction chỉ chiều tuyến/loại/mức độ/trạng thái/số lượng, không tên học sinh/tài xế/phụ huynh, số điện thoại, lưu ý ăn uống hay nội dung y tế. Quyền `transport:read`/`transport:manage`, `boarding:read`/`boarding:manage`, `medical:read`/`medical:manage` SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR; vai tuỳ biến có quyền một mình hoặc tài khoản nền tảng không qua được, giáo viên/phụ huynh chưa có quyền trong lát cắt này. Frontend trang `/dashboard/student-care` (thẻ tổng hợp, ba tab xe đưa đón/bán trú/y tế, form tạo tuyến với danh sách học sinh mỗi dòng một học sinh, bảng 20 dòng/trang chọn 20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ liệu, panel chi tiết tuyến kèm thêm học sinh và ghi nhận lên/xuống xe) + menu 3 vai; type vào `packages/api-client`, thông điệp lỗi tiếng Việt cho mã mới. Danh mục API 701 → 718 hàng (697 → 714 duy nhất; mục 2.55 mới 17 endpoint), OpenAPI 694 → 711 operation. **Ranh giới:** chỉ ba sổ đăng ký chăm sóc trong trung tâm; không theo dõi vị trí xe/GPS, không vẽ tuyến trên bản đồ, không thu phí xe/bán trú, không tự gửi thông báo cho phụ huynh, không lưu file y tế, không tự quyết định y tế. **Giả định chờ chủ dự án chốt:** chiều tuyến và sức chứa mặc định 16, trần 100 học sinh khi tạo, vòng đời tuyến/học sinh/bán trú/y tế như trên, chưa có thực thể chuyến theo ngày (đặt lại danh sách về đã đăng ký cho lượt sau), học sinh nhận diện bằng họ tên tự do kèm mã tuỳ chọn (chưa khoá ngoại tới tài khoản học sinh), hồ sơ y tế đã xử lý xong giữ lịch sử không xoá, phân quyền như trên; chưa deploy, chưa kiểm chứng trình duyệt thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **64 Xếp lịch tự động tối ưu (GĐ3, P2):**
đã triển khai phía máy chủ + trang web (migration `0110_auto_scheduling`,
module `auto_scheduling::{handler,service,repository}`): phương án theo
tuần (ngày làm việc, khung giờ ngày, lưới slot, bốn trọng số hàm mục tiêu
cấu hình được mặc định ngày ưu tiên 40/phòng vừa sức chứa 20/cân bằng
giáo viên 20/trải đều ngày 20; vòng đời nháp → đã giải → đã duyệt → đã
áp dụng, lưu trữ từ trước áp dụng) và nhu cầu theo lớp (giáo viên tự do
kèm liên kết tài khoản tuỳ chọn, số buổi/thời lượng/sĩ số, ngày/giờ ưu
tiên, loại phòng, ưu tiên 1–5, tối đa 200 nhu cầu/phương án); bộ giải
heuristic tham lam xác định xếp vào phòng đang hoạt động của trung tâm,
ràng buộc cứng không trùng giáo viên/lớp/phòng, phòng đủ sức chứa/đúng
loại, tránh giờ bận giáo viên đã khai, buổi chưa xếp được thành xung đột
kèm lý do, điểm chất lượng 0–10000 bp; kiểm toán cùng transaction chỉ
trạng thái/trọng số/số lượng. Quyền `auto_scheduling:read`
SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR, `auto_scheduling:manage`
SUPER_ADMIN/ACADEMIC_MANAGER; vai tuỳ biến có quyền một mình hoặc tài
khoản nền tảng không qua được. Frontend trang `/dashboard/auto-scheduling`
(thẻ tổng hợp, tạo/giải/duyệt/áp dụng/lưu trữ/xoá phương án, thêm/xoá nhu
cầu, bảng buổi đã xếp/xung đột, bốn bảng 20 dòng/trang chọn 20/50/100 đủ
trạng thái tải/rỗng/lỗi/có dữ liệu) + menu SA/AM/CC; type vào
`packages/api-client`, thông điệp lỗi tiếng Việt. Danh mục API 801 → 816
hàng duy nhất (mục 2.60 mới 15 endpoint), OpenAPI 794 → 809 operation.
**Ranh giới:** sổ phương án trong trung tâm; áp dụng phương án chỉ đóng
dấu sổ đăng ký, chưa ghi hay ghi đè buổi học thật và bộ giải chưa đọc buổi
học hiện có làm vật cản — quy tắc buổi nào được thay là quyết định của chủ
dự án chưa chốt. **Giả định chờ chủ dự án chốt:** trọng số hàm mục tiêu và
mặc định 40/20/20/20, công thức điểm chất lượng, thứ tự tham lam xác định,
vòng đời và phân quyền như trên; chưa deploy, chưa kiểm chứng trình duyệt
thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **67 Chống chia sẻ tài khoản/watermark:**
đã triển khai phía máy chủ + trang web (migration
`0111_account_protection`, module
`account_protection::{handler,service,repository}`), lớp chính sách trên
phiên thiết bị sẵn có (mỗi loại di động/máy tính bảng/máy tính một phiên
sống): chính sách theo trung tâm cấu hình được (giới hạn thiết bị mỗi loại
mặc định 1, phiên đồng thời mặc định 3, cửa sổ bất thường 24 giờ, ngưỡng
5 tín hiệu, chế độ chỉ quan sát/cảnh báo/hạn chế mặc định chỉ quan sát,
watermark tên/mã học viên độ mờ 18% kiểu chéo); vụ việc sáu loại với vòng
đời mới ghi nhận → đang xem xét → đã xác nhận/đã bỏ qua; đánh giá tín hiệu
xác định điểm rủi ro 0–100, bất thường thì ghi nhận vụ việc kèm đề xuất
biện pháp; biện pháp cảnh báo/hạn chế nội dung/thu hồi phiên/theo dõi với
vòng đời đã ghi nhận → đã áp dụng/đã huỷ; kiểm toán chỉ loại/trạng
thái/số lượng/điểm. Quyền `account_protection:read`
SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR,
`account_protection:manage` SUPER_ADMIN/ACADEMIC_MANAGER; vai tuỳ biến có
quyền một mình hoặc tài khoản nền tảng không qua được. Frontend trang
`/dashboard/account-protection` (thẻ tổng hợp, form chính sách, xem trước
watermark, đánh giá tín hiệu, hai bảng vụ việc/biện pháp 20 dòng/trang
chọn 20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ liệu) + menu SA/AM/CC;
type vào `packages/api-client`, thông điệp lỗi tiếng Việt. Danh mục API
816 → 831 hàng duy nhất (mục 2.61 mới 15 endpoint), OpenAPI 809 → 824
operation. **Ranh giới:** sổ chính sách/vụ việc trong trung tâm; chưa tự
khoá tài khoản, chưa thu hồi phiên thật, chưa DRM, watermark chưa có
trình hiển thị nội dung tiêu thụ. **Giả định chờ chủ dự án chốt:**
giới hạn/ngưỡng mặc định, trọng số điểm rủi ro, chế độ xử lý, mặc định
watermark và phân quyền như trên; chưa deploy, chưa kiểm chứng trình
duyệt thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **76 Bản đồ cơ sở & chỉ đường:**
đã triển khai phía máy chủ + trang web (migration `0112_campus_map`,
module `campus_map::{handler,service,repository}`), lớp sổ điểm trên
cơ sở/phòng sẵn có: điểm bản đồ theo cơ sở kèm phòng cùng cơ sở tuỳ
chọn, mã slug duy nhất trong trung tâm, mười loại điểm, toạ độ tuỳ
chọn theo cặp, địa chỉ/tầng-khu, giờ mở cửa HH:MM theo cặp, ngày mở
cửa, chỉ dẫn text, liên kết bản đồ ngoài https, cờ công khai, vòng
đời nháp → đã xuất bản → đã lưu trữ → nháp, xoá mềm chỉ nháp/lưu trữ
kèm tuyến liên quan; tuyến giữa hai điểm (đi bộ/ô tô/xe đưa đón/xe
đạp, khoảng cách/thời gian tuỳ chọn, các bước chỉ đường mỗi dòng một
bước, cùng vòng đời xuất bản); tra cứu chỉ đường xác định chọn tuyến
đã xuất bản tốt nhất hai chiều kèm cờ chiều ngược; liên kết ngoài
dạng tham chiếu ưu tiên URL đã nêu → toạ độ → địa chỉ; kiểm toán chỉ
loại/trạng thái/số lượng. Quyền `campus_map:read`
SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR/TEACHER/TA,
`campus_map:manage` SUPER_ADMIN/ACADEMIC_MANAGER; vai tuỳ biến có
quyền một mình hoặc tài khoản nền tảng không qua được. Frontend trang
`/dashboard/campus-map` (thẻ tổng hợp, tra cứu chỉ đường, form
điểm/tuyến kèm sửa, liên kết ngoài, hai bảng điểm/tuyến 20 dòng/trang
chọn 20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ liệu) + menu
SA/AM/CC/GV/TA; type vào `packages/api-client`, thông điệp lỗi tiếng
Việt. Danh mục API 831 → 850 hàng duy nhất (mục 2.62 mới 19
endpoint), OpenAPI 824 → 843 operation. **Ranh giới:** sổ điểm/tuyến
trong trung tâm; không API bản đồ trả phí, không vẽ bản đồ/tiles,
không định vị thời gian thực, cờ công khai mới lưu cho trang công
khai tương lai. **Giả định chờ chủ dự án chốt:** mười loại điểm, bốn
phương tiện tuyến, vòng đời xuất bản, ý nghĩa cờ công khai và phân
quyền như trên; chưa deploy, chưa kiểm chứng trình duyệt thật,
Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **83 Quan trắc & cảnh báo:**
đã triển khai phía máy chủ + trang web (migration `0113_observability`,
module `observability::{handler,service,repository}`), sổ đăng ký theo
trung tâm: định nghĩa chỉ số (mã slug duy nhất trong trung tâm, ba loại
gauge/counter/histogram, đơn vị tuỳ chọn, ngưỡng cảnh báo/nghiêm trọng
tuỳ chọn, chiều vượt trên/dưới, cờ bật/tắt, xoá mềm chỉ khi đang tắt và
không còn sự cố đang sống); mẫu ghi qua API (nguồn ghi tay/sức
khoẻ/endpoint metrics/nhập chỉ nêu xuất xứ); mẫu bằng hoặc vượt ngưỡng
mở sự cố cảnh báo, mẫu vượt tiếp gộp vào sự cố đang sống duy nhất của
chỉ số (số lần vượt tăng, mức độ chỉ leo thang), vòng đời đang mở → đã
ghi nhận → đã xử lý; kiểm toán chỉ loại/trạng thái/số lượng. Quyền
`observability:read` SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR,
`observability:manage` SUPER_ADMIN/ACADEMIC_MANAGER; vai tuỳ biến có
quyền một mình hoặc tài khoản nền tảng không qua được. Frontend trang
`/dashboard/observability` (thẻ tổng hợp, form chỉ số kèm sửa/bật/tắt/xoá,
ghi mẫu kèm kết quả mở/gộp sự cố, ghi nhận/xử lý sự cố, ba bảng
chỉ số/mẫu/sự cố 20 dòng/trang chọn 20/50/100 đủ trạng thái
tải/rỗng/lỗi/có dữ liệu) + menu SA/AM/CC; type vào `packages/api-client`,
thông điệp lỗi tiếng Việt. Danh mục API 850 → 864 hàng duy nhất (mục
2.63 mới 14 endpoint), OpenAPI 843 → 857 operation. **Ranh giới:** sổ
chỉ số/mẫu/sự cố trong trung tâm, bổ sung chứ không thay endpoint
Prometheus `GET /metrics` cấp tiến trình, probe `/health` và nhật ký
kiểm toán; không scrape, không dịch vụ quan trắc ngoài, không gửi cảnh
báo ra ngoài. **Giả định chờ chủ dự án chốt:** ba loại chỉ số, bốn nguồn
mẫu, ngữ nghĩa bằng-hoặc-vượt ngưỡng, mức độ chỉ leo thang, vòng đời sự
cố và phân quyền như trên; chưa deploy, chưa kiểm chứng trình duyệt
thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).

Trạng thái bổ sung 21/12/2026 — **82 Hiệu năng & kiểm thử tải:**
đã triển khai phía máy chủ + trang web (migration `0114_performance`,
module `performance::{handler,service,repository}`), sổ đăng ký theo
trung tâm: kịch bản kiểm thử tải (mã slug duy nhất trong trung tâm, năm
đối tượng API/web/di động/máy tính/toàn hệ thống, môi trường máy cục
bộ/CI/staging, người dùng ảo/thời lượng/tăng tải dần, ngân sách p95 mặc
định 500 ms, p99 tuỳ chọn lớn hơn p95, tỷ lệ lỗi tối đa mặc định 1%,
thông lượng tối thiểu tuỳ chọn, dung sai hồi quy mặc định 10%, cờ
bật/tắt, xoá mềm chỉ khi đang tắt); lượt chạy ghi qua API (nguồn ghi
tay/CI/nhập chỉ nêu xuất xứ kết quả, kịch bản đang tắt bị chặn ghi, độ
trễ p50 ≤ p95 ≤ p99 ≤ tối đa) được máy chủ chấm đạt/vượt ngân sách xác
định và so sánh hồi quy với lượt mốc duy nhất của kịch bản (p95/tỷ lệ
lỗi/thông lượng xấu đi quá dung sai thì gắn cờ hồi quy kèm độ lệch bp;
chỉ lượt đạt mới đặt làm mốc được); kiểm toán chỉ loại/kết luận/số
lượng. Quyền `performance:read` SUPER_ADMIN/ACADEMIC_MANAGER/
CLASS_COORDINATOR, `performance:manage` SUPER_ADMIN/ACADEMIC_MANAGER;
vai tuỳ biến có quyền một mình hoặc tài khoản nền tảng không qua được.
Frontend trang `/dashboard/performance` (thẻ tổng hợp, form kịch bản
kèm sửa/bật/tắt/xoá, ghi lượt chạy kèm kết luận/hồi quy, đặt lượt mốc,
ba bảng kịch bản/lượt theo kịch bản/mọi lượt chạy 20 dòng/trang chọn
20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ liệu) + menu SA/AM/CC; type
vào `packages/api-client`, thông điệp lỗi tiếng Việt. Danh mục API
864 → 877 hàng duy nhất (mục 2.64 mới 13 endpoint), OpenAPI 857 → 870
operation. **Ranh giới:** sổ kịch bản/lượt chạy trong trung tâm, bổ
sung sổ quan trắc (tính năng 83) và endpoint `/metrics`; không tự tạo
tải, không dịch vụ ngoài, không chạy tải lên production — kết quả do
nhân viên/CI ghi sau khi chạy công cụ tải ở nơi khác. **Giả định chờ
chủ dự án chốt:** năm đối tượng, ba môi trường, ngân sách/dung sai mặc
định, ngữ nghĩa hồi quy và phân quyền như trên; chưa deploy, chưa kiểm
chứng trình duyệt thật, Project #12 chưa đồng bộ (PAT không có quyền
Projects).

Trạng thái bổ sung 21/12/2026 — **84 Kiểm thử bảo mật & diễn tập
khôi phục:** đã triển khai phía máy chủ + trang web (migration
`0115_security_testing`, module
`security_testing::{handler,service,repository}`), sổ đăng ký theo
trung tâm: đợt kiểm thử bảo mật (mã slug duy nhất trong trung tâm,
sáu loại pentest/quét lỗ hổng/ASVS/phân quyền-IDOR/kiểm toán phụ
thuộc/rà soát mã, năm đối tượng, môi trường máy cục bộ/CI/staging,
hạn khắc phục theo mức độ mặc định nghiêm trọng 7/cao 30/trung bình
90/thấp 180 ngày, vòng đời đã lên kế hoạch → đang thực hiện → đã
hoàn thành/đã huỷ, xoá mềm chỉ planned/cancelled); phát hiện ghi vào
đợt đang thực hiện (mười một nhóm, năm mức độ, máy chủ suy hạn chót
từ cấu hình đợt, mức thông tin cố định 365 ngày, vòng đời đang mở →
đang khắc phục/đã khắc phục/chấp nhận rủi ro/báo nhầm, đóng rồi mở
lại được, quá hạn kèm số ngày quá hạn); diễn tập khôi phục cấp
trung tâm (bốn loại khôi phục/trên bàn/chuyển đổi dự phòng/kiểm
chứng sao lưu, mục tiêu RTO mặc định 120 phút, chu kỳ mặc định 92
ngày, ghi kết quả đạt/không đạt kèm phút thực tế và hạn chu kỳ tới);
kiểm toán chỉ loại/mức độ/trạng thái/số lượng. Quyền
`security_testing:read`/`security_testing:manage`
SUPER_ADMIN/ACADEMIC_MANAGER (chi tiết phát hiện nhạy cảm nên điều
phối viên không đọc); vai tuỳ biến có quyền một mình hoặc tài khoản
nền tảng không qua được. Frontend trang `/dashboard/security-testing`
(thẻ tổng hợp, form đợt/phát hiện/diễn tập kèm vòng đời, bốn bảng
20 dòng/trang chọn 20/50/100 đủ trạng thái tải/rỗng/lỗi/có dữ liệu)
+ menu SA/AM; type vào `packages/api-client`, thông điệp lỗi tiếng
Việt. Danh mục API 877 → 898 hàng duy nhất (mục 2.65 mới 21
endpoint), OpenAPI 870 → 891 operation. **Ranh giới:** sổ trong
trung tâm bổ sung sổ sao lưu/khôi phục cấp nền tảng (migration
`0066`) và kế hoạch kiểm thử bảo mật; không chạy pentest, không
quét, không khôi phục sao lưu thật, không dịch vụ ngoài, không kiểm
thử trên production. **Giả định chờ chủ dự án chốt:** loại đợt/nhóm
phát hiện, hạn khắc phục mặc định, loại diễn tập, RTO/chu kỳ mặc
định và phân quyền như trên; chưa deploy, chưa kiểm chứng trình
duyệt thật, Project #12 chưa đồng bộ (PAT không có quyền Projects).
