# Kế Hoạch Kiểm Thử & Bộ Test Cases Nghiệp Vụ (QA Strategy & Test Plan)

> **Dự án:** LMS Center Platform (Hệ thống Quản lý Học tập, Giảng viên & Vận hành Đào tạo Đa hình thức)  
> **Tài liệu:** `docs/05-quality-process/test-plan.md`  
> **Phiên bản:** 2.5.0 (Bổ sung 16/12/2026: kiểm thử tải giờ cao điểm, độ tin
> cậy/suy giảm có kiểm soát, diễn tập sao lưu/khôi phục, quan trắc/cảnh báo,
> hợp đồng API và tương thích ngược app cũ, webhook/idempotency và import —
> mục 4–9)  
> **Ngày cập nhật:** 16/12/2026  
> Kiểm thử giao diện theo [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md) và [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md); kiểm thử backend theo [`backend-rules.md`](../03-backend-data/backend-rules.md) mục 12; vận hành và quan trắc theo [`deployment-and-operations.md`](../06-operations-customers/deployment-and-operations.md) và [`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md); tích hợp ngoài theo [`external-integrations.md`](../03-backend-data/external-integrations.md); nhập dữ liệu theo [`data-migration-and-import.md`](../06-operations-customers/data-migration-and-import.md); phạm vi tính năng gồm 31 phân hệ gốc và tính năng bổ sung 32–103 ([`requirements.md`](../01-product/requirements.md) mục 5), danh mục API 410 hàng endpoint (406 method+path duy nhất) ([`api-specification.md`](../03-backend-data/api-specification.md)). Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); mọi mục tiêu số trong tài liệu này là ngưỡng thiết kế để chốt và hiệu chỉnh bằng số đo thật, không phải kết quả đã đạt.

---

## 1. Chiến Lược Kiểm Thử (Testing Strategy & Pyramid)

Để đảm bảo toàn bộ hệ thống vận hành mượt mà, không xảy ra sai sót dữ liệu điểm số, tài chính hoặc xung đột quyền truy cập, chiến lược kiểm thử tuân theo mô hình **Testing Pyramid**:

```mermaid
flowchart TD
    E2E["1. Kiểm Thử Toàn Trình (E2E Tests)<br/>Playwright - Luồng nộp code Monaco, Điểm danh Hybrid, VietQR"]
    Integration["2. Kiểm Thử Tích Hợp (Integration Tests)<br/>Rust Axum handlers, sqlx/PostgreSQL, JWT & RBAC middleware"]
    Unit["3. Kiểm Thử Đơn Vị (Unit Tests)<br/>Rust validators, VietQR encoder, Tính thù lao giảng viên, Tính điểm Gradebook; Vitest cho frontend"]

    E2E --> Integration
    Integration --> Unit
```

### Tiêu chuẩn chất lượng:
- **Độ bao phủ kiểm thử (Coverage):** $\ge 80\%$ cho các hàm tính toán điểm số, thù lao và phân quyền.
- **Bảo mật:** 100% các endpoint nhạy cảm có test chống IDOR/Broken Access Control theo từng vai trò; quét dependency (`cargo audit`, `npm audit`) trong CI.
- **Khả năng tương thích web:** Chrome, Firefox, Safari (Webkit) và mobile viewport qua Playwright.
- **Desktop (Tauri 2):** kiểm thử bản cài đặt trên Windows, macOS, Linux (đăng nhập lưu token kho bảo mật hệ điều hành, thông báo hệ thống, auto-update, điểm danh offline đồng bộ).
- **Mobile (Tauri 2 iOS/Android):** kiểm thử trên thiết bị thật và emulator (push notification FCM/APNs, quét QR điểm danh, ghi âm voice note, thanh toán VietQR, deep link từ thông báo).
- **Quy ước mã nguồn:** định danh và comment code tiếng Anh, kiểm tra bằng `cargo clippy`/`rustfmt` và ESLint/Prettier trong CI.

---

## 2. Ma Trận Test Cases Nghiệp Vụ Chi Tiết (Detailed Test Cases)

### Nhóm 1: Bảo Mật & Phân Quyền RBAC (Authentication & Access Control)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-SEC-01** | RBAC | Học viên cố tình truy cập trang Admin | 1. Đăng nhập bằng tài khoản Student.<br>2. Gõ trực tiếp URL `/admin` hoặc `/admin/teachers`. | Middleware phát hiện sai role, chuyển hướng về `/student` hoặc báo lỗi 403 Forbidden. | **P0 (Blocker)** |
| **TC-SEC-02** | RBAC | Phụ huynh cố tình gọi API chấm điểm | 1. Đăng nhập bằng tài khoản Parent.<br>2. Gửi request POST tới `/api/grading`. | API trả về mã `403 Unauthorized` kèm thông điệp từ chối. | **P0 (Blocker)** |
| **TC-SEC-03** | Auth | Đăng nhập với mật khẩu sai | 1. Nhập email đúng, mật khẩu sai.<br>2. Nhấn Đăng nhập. | Báo lỗi "Email hoặc mật khẩu không chính xác", không tiết lộ email có tồn tại hay không. | **P1** |

---

### Nhóm 2: Giảng Viên, Lịch Dạy & Điểm Danh Hai Chiều (Teacher & Attendance)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-TEA-01** | Giáo viên | Giảng viên xem lịch dạy cá nhân | 1. Đăng nhập với vai trò Teacher.<br>2. Vào mục Thời khóa biểu `/teacher/schedule`. | Hiển thị đúng các ca dạy của giáo viên trong tuần, không hiển thị ca dạy của giáo viên khác. | **P0** |
| **TC-TEA-02** | Chấm công | Check-in và Check-out ca dạy | 1. Giáo viên nhấn [Check-in] lúc 19:25.<br>2. Giảng dạy đến 21:30 nhấn [Check-out]. | Hệ thống ghi nhận `checkInTime`, `checkOutTime`, tính toán đúng số phút dạy thực tế (125 phút) để tính thù lao. | **P0** |
| **TC-ATT-01** | Điểm danh | Điểm danh lớp Hybrid (Phân loại Offline/Online) | 1. Mở lớp học Hybrid buổi số 5.<br>2. Chọn học viên A: `PRESENT_OFFLINE`.<br>3. Chọn học viên B: `PRESENT_ONLINE`.<br>4. Nhấn Lưu điểm danh. | CSDL lưu chính xác trạng thái của từng học sinh; Phụ huynh của học viên A và B xem đúng trạng thái con mình tham gia tại lớp hay online. | **P0** |
| **TC-ATT-02** | Điểm danh | Cảnh báo học viên vắng học | 1. Điểm danh học viên C vắng buổi thứ 3 liên tiếp.<br>2. Kiểm tra thông báo. | Hệ thống gắn cờ cảnh báo chuyên cần dưới 80% trên Dashboard học viên và phụ huynh. | **P1** |

---

### Nhóm 3: Tài Liệu Khóa Học, Bài Giảng YouTube & BTVN (Materials & YouTube)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-MAT-01** | Tài liệu | Giáo viên upload slide PDF & code mẫu vào bài học | 1. Vào bài học số 3.<br>2. Đính kèm file `slide.pdf` và `starter.zip`.<br>3. Nhấn Lưu. | Học viên vào bài học thấy danh sách file đính kèm và tải về thành công. | **P1** |
| **TC-MAT-02** | BTVN | Đính kèm dataset mẫu vào bài tập về nhà | 1. Tạo bài tập CNTT.<br>2. Đính kèm file `data-sample.json`.<br>3. Giao bài cho lớp. | Học viên khi mở đề bài tập thấy nút tải file `data-sample.json` để làm bài. | **P1** |
| **TC-YT-01** | YouTube | Phát video bài giảng YouTube và lưu vết tiến độ | 1. Học viên mở bài học có video YouTube.<br>2. Xem video đạt trên 80% thời lượng bài học. | Hệ thống tự động phát sự kiện lưu tiến độ và đánh dấu bài học đã hoàn thành (`isCompleted = true`). | **P1** |
| **TC-VID-01** | Chống tua Video | Chặn thao tác tua tiến vượt mốc đã xem (`maxWatchedSeconds`) | 1. Học viên mở bài học mới (chưa xem).<br>2. Kéo thanh tua tới phút thứ 10.<br>3. Kiểm tra phản hồi trình phát. | Trình phát hiện cảnh báo cấm tua và tự động nhảy về giây 0 hoặc mốc xem hợp lệ gần nhất. | **P0** |
| **TC-VID-02** | Chống tua Video | Mở khóa tua tự do sau khi hoàn thành $\ge 95\%$ | 1. Học viên xem tuần tự bài giảng đạt 95% thời lượng.<br>2. Quay lại xem lại bài học lần 2. | Hệ thống cập nhật `allowFreeSeeking = true`, học viên được tự do tua nhanh/chậm mọi đoạn video để ôn tập. | **P1** |
| **TC-NOTIF-01** | Thông báo tự động | Phát cảnh báo điểm danh sau 15 phút vào lớp | 1. Buổi học bắt đầu lúc 19:30, có 2 học viên vắng.<br>2. Lúc 19:45 (sau 15p), trigger cảnh báo kích hoạt. | Phụ huynh 2 học viên vắng nhận được tin nhắn báo con chưa đến lớp; GV & Vận hành lớp nhận tin báo cáo vắng 2/20. | **P0** |
| **TC-NOTIF-02** | Thông báo tự động | Tự động gửi nhận xét buổi học tới Phụ huynh | 1. GV nhập nhận xét thái độ và BTVN trên lớp.<br>2. Bấm [Lưu nhận xét buổi học]. | Hệ thống tự động gửi tin nhắn tóm tắt kết quả ca học tới Phụ huynh & Học sinh; ghi log thành công vào `notification_logs`. | **P0** |
| **TC-NOTIF-03** | Thông báo tự động | Cron nhắc nhở lịch học trước 24h & 2h | 1. Cron job quét ca học ngày mai và ca học sắp bắt đầu trong 2h.<br>2. Kích hoạt phát tin nhắn. | Học viên & Phụ huynh nhận tin nhắn nhắc lịch kèm dặn dò đồ dùng học tập và link phòng học ảo (Google Meet/Zoom). | **P1** |
| **TC-NOTIF-04** | Thông báo tự động | Cảnh báo Giáo viên đi muộn / chưa vào lớp sau 10p | 1. Ca học bắt đầu lúc 19:30, đến 19:40 giáo viên chưa check-in.<br>2. Worker kiểm tra và kích hoạt cảnh báo. | Gửi tin SMS/Push khẩn cho Giảng viên; bắn cờ đỏ trên Dashboard Quản lý Đào tạo & Vận hành lớp. | **P0** |

---

### Nhóm 4: Làm Bài Tập Trên Web (Monaco Editor) & Chấm Điểm (Assignments & Grading)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-ASM-01** | Monaco Editor | Học viên viết code JavaScript/TypeScript và nộp trực tiếp | 1. Mở bài tập lập trình trên web.<br>2. Soạn thảo mã nguồn trên Monaco Editor.<br>3. Nhấn [Nộp bài tập]. | Mã nguồn được lưu trữ toàn vẹn trong CSDL; trạng thái chuyển sang `SUBMITTED`, ghi nhận đúng thời gian nộp. | **P0** |
| **TC-ASM-02** | Monaco Editor | Tự động lưu nháp (Auto-save) khi đang viết code | 1. Học viên đang gõ dở code bài tập.<br>2. Tắt trình duyệt hoặc bấm F5 tải lại trang. | Monaco Editor tự động phục hồi lại đoạn code dở từ `localStorage`, không bị mất bài làm. | **P1** |
| **TC-ASM-03** | Chấm điểm | Giảng viên xem bài nộp code và chấm điểm | 1. Giáo viên mở bài làm của học viên.<br>2. Xem code trên trình xem Monaco.<br>3. Nhập 90 điểm và lời nhận xét chi tiết.<br>4. Nhấn Lưu. | Học viên và phụ huynh lập tức xem được điểm số 90 và nhận xét của thầy cô trên màn hình cá nhân. | **P0** |
| **TC-GRD-01** | Sổ điểm | Tính toán Sổ điểm lớp học (Gradebook) | 1. Giáo viên chấm xong 3 bài tập của cả lớp.<br>2. Mở tab Sổ điểm lớp. | Bảng tổng hợp hiển thị đầy đủ điểm các cột của từng học sinh kèm điểm trung bình chính xác. | **P1** |

---

### Nhóm 5: Cổng Mua Khóa Học & Thanh Toán VietQR (Store & Payments)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-STORE-01** | Khóa học Free | Đăng ký học ngay khóa học trực tuyến Miễn Phí | 1. Học viên bấm nút [Đăng ký học ngay (Free)].<br>2. Kiểm tra quyền truy cập bài học. | Hệ thống tạo `enrollment` trạng thái `ACTIVE` trong 1 giây, mở khóa ngay bài học 1 mà không cần thanh toán. | **P0** |
| **TC-STORE-02** | Khóa học Paid | Mua khóa học Trả Phí qua VietQR & Webhook | 1. Chọn mua khóa học trả phí 1.500.000 đ.<br>2. Quét mã VietQR chuyển khoản.<br>3. Webhook ngân hàng bắn về API. | Khóa học được tự động kích hoạt trạng thái `ACTIVE` trong vòng 3 giây; gửi email hóa đơn và thông báo thành công. | **P0** |
| **TC-PAY-01** | VietQR | Sinh mã VietQR động chuẩn Napas247 cho học phí lớp | 1. Mở hóa đơn học phí trị giá 3.500.000 đ.<br>2. Nhấn [Thanh toán qua VietQR]. | Ảnh mã QR hiển thị rõ nét; dùng app ngân hàng thật quét mã tự động điền đúng Số tiền `3500000` và Nội dung `HP [MãHV] [MãHĐ]`. | **P0** |
| **TC-PAY-02** | Tiền mặt | Thu ngân xác nhận thu tiền mặt tại quầy | 1. Học viên nộp tiền mặt tại cơ sở.<br>2. Thu ngân bấm [Xác nhận thu tiền mặt]. | Trạng thái hóa đơn chuyển sang `PAID`, lưu vết người thu và xuất file biên lai điện tử PDF hợp lệ. | **P0** |

---

### Nhóm 6: Hội Đồng Giám Khảo & Chấm Đồ Án Tốt Nghiệp (Capstone Defense)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-CAP-01** | Giám khảo | Giám khảo chấm điểm đồ án theo Rubric 4 tiêu chí | 1. Đăng nhập tài khoản vai trò Examiner.<br>2. Mở đồ án của học viên, xem GitHub & Live Demo.<br>3. Nhập 4 đầu điểm Rubric và nhận xét.<br>4. Nhấn [Nộp phiếu chấm]. | Hệ thống tính điểm trung bình có trọng số chính xác, lưu phiếu chấm và cập nhật vào Sổ điểm tổng kết lớp. | **P0** |
| **TC-SCH-01** | Xếp lớp | Mở lớp học với Trợ giảng là tùy chọn (Optional) | 1. Quản lý Đào tạo tạo lớp mới, để trống ô Trợ giảng (TA).<br>2. Cấu hình lịch tuần T2-T4-T6 và bấm Lưu. | Hệ thống tạo lớp và sinh đầy đủ các buổi học thành công mà không báo lỗi thiếu TA. | **P0** |

---

### Nhóm 7: Bảng Lương Giáo Viên, Mã Giảm Giá, Môn Học & Chấm Điểm Lớp Học (Payroll, Discounts & Class Grading)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-PAYROLL-01** | Bảng lương | Tự động tổng hợp bảng lương tháng theo bậc lương, thưởng KPI & phạt muộn | 1. Giáo viên Senior (350.000 đ/h) dạy 40h trong tháng 10/2026.<br>2. Điểm đánh giá TB đạt 4.8/5 ($\ge 4.5$), đi muộn 20 phút (phạt 100k).<br>3. Admin chạy `POST /api/v1/payrolls/generate`. | Lương cơ bản = 14.000.000 đ; Thưởng KPI 15% = 2.100.000 đ; Phạt muộn = -100.000 đ; Thực lĩnh = 16.000.000 đ; trạng thái `DRAFT`. | **P0 (Blocker)** |
| **TC-PAYROLL-02** | Bảng lương | Admin phê duyệt bảng lương quyết toán chuyển khoản | 1. Admin kiểm tra phiếu lương `DRAFT` của GV.<br>2. Nhấn [Phê duyệt quyết toán]. | Trạng thái chuyển `APPROVED`, lưu `approved_by` và `approved_at`, xuất danh sách chi trả ngân hàng. | **P0** |
| **TC-NOTIF-01** | Thông báo | Gửi theo mẫu tôn trọng sở thích kênh | 1. Quản lý tạo mẫu nhắc lịch kênh trong ứng dụng + Zalo + SMS.<br>2. Học viên A giữ mặc định (SMS tắt), học viên B tắt mọi kênh.<br>3. Nhân viên gửi mẫu cho A và B. | A có 1 tin hộp thư + 1 lượt Zalo QUEUED, không có SMS; B bị đếm skipped, không có tin/lượt gửi; biến `{{tenBien}}` được thay, biến lạ giữ nguyên. | **P0** |
| **TC-NOTIF-02** | Thông báo | Hộp thư chỉ của chính mình, giáo viên thu phạm vi lớp | 1. Học viên thử đánh dấu đã đọc thông báo của người khác.<br>2. Giáo viên gửi cho học viên lớp khác. | Cả hai trả 404 `NOTIFICATION_NOT_FOUND`/`USER_NOT_FOUND`, không lộ dữ liệu người khác. | **P0** |
| **TC-DISCOUNT-01** | Khuyến mãi | Áp mã giảm giá phần trăm có giới hạn tối đa khi mua khóa học | 1. Khóa học trị giá 3.000.000 đ.<br>2. Nhập mã `GIAM20` (Giảm 20%, tối đa 400.000 đ).<br>3. Nhấn [Áp dụng]. | Hệ thống tính mức giảm là 400.000 đ (thay vì 600.000 đ do chạm trần); Số tiền thanh toán cuối cùng = 2.600.000 đ; Sinh mã VietQR đúng 2.600.000 đ. | **P0** |
| **TC-DISCOUNT-02** | Khuyến mãi | Chặn mã giảm giá khi hết lượt hoặc không đạt giá trị tối thiểu | 1. Mã giảm giá yêu cầu đơn tối thiểu 2.000.000 đ.<br>2. Áp dụng cho khóa học 1.500.000 đ. | Báo lỗi 422 `DISCOUNT_NOT_APPLICABLE` kèm `details.minOrderAmountVnd` 2.000.000 đ; mã hết lượt tổng/mỗi học viên báo 409 `DISCOUNT_USAGE_LIMIT_REACHED` kèm `details.limitScope`, không lộ số lượt còn lại. | **P1** |
| **TC-DISCOUNT-03** | Khuyến mãi | Kiểm tra mã không trừ lượt, áp mã trừ đúng một lượt và chống áp hai lần | 1. Kiểm tra mã hợp lệ nhiều lần rồi xem `usedCount`.<br>2. Áp mã thật kèm `reference` đơn hàng, áp lại cùng `reference`, rồi áp cho học viên đã chạm giới hạn mỗi học viên. | Kiểm tra không đổi `usedCount` và không tạo lịch sử; áp thật tăng đúng 1 lượt + một dòng lịch sử đúng số tiền ảnh chụp; áp lại cùng `reference` trả 409 `DISCOUNT_ALREADY_APPLIED`; học viên chạm giới hạn trả 409 `DISCOUNT_USAGE_LIMIT_REACHED` (`perStudent`). | **P0** |
| **TC-DISCOUNT-04** | Khuyến mãi | Quản trị mã: trùng mã, phạm vi khoá học, tắt mã và mã đã dùng giữ giá trị | 1. Tạo hai mã trùng nhau trong một trung tâm và một mã cùng tên ở trung tâm khác.<br>2. Giới hạn mã theo một khoá rồi kiểm tra với khoá khác, tắt mã rồi kiểm tra lại.<br>3. Sửa giá trị giảm của mã đã có lượt dùng. | Trùng trong trung tâm trả 409 `DISCOUNT_CODE_ALREADY_EXISTS`, trung tâm khác tạo được; khoá ngoài phạm vi trả 422 `DISCOUNT_NOT_APPLICABLE`; mã đã tắt trả 422 `DISCOUNT_CODE_INVALID` như mã không tồn tại; sửa giá trị mã đã dùng trả 422 `INVALID_STATE_TRANSITION`. | **P1** |
| **TC-CHECKOUT-01** | Mua khoá học | Checkout khoá trả phí áp mã và sinh VietQR đúng số tiền sau giảm | 1. Khoá 3.000.000 đ, mã giảm 20% trần 400.000 đ.<br>2. Học viên checkout kèm mã. | Đơn `pending` lưu ảnh chụp 3.000.000/400.000/2.600.000 đ, mã đơn duy nhất trong nội dung `LMS CRS...`, payload VietQR Napas247 chứa đúng 2.600.000 đ + nội dung + CRC hợp lệ; lượt mã trừ đúng 1 với `reference` = mã đơn; checkout lại trả đơn cũ, không trừ lượt lần hai. | **P0** |
| **TC-CHECKOUT-02** | Mua khoá học | Webhook kích hoạt đúng một lần, sai tiền/hết hạn/phát lại không kích hoạt | 1. Gửi webhook Casso đúng bí mật, đúng tiền, đúng mã đơn.<br>2. Gửi lại cùng mã giao dịch; gửi giao dịch sai số tiền; gửi cho đơn đã hết hạn; gửi sai bí mật. | Lần đầu đơn `paid` + ghi danh active + kiểm toán; phát lại outcome `duplicate` không tạo ghi danh thứ hai; sai tiền `amount_mismatch`, hết hạn `order_expired` đều ghi nhật ký đối soát không kích hoạt; sai bí mật `400 PAYMENT_WEBHOOK_INVALID_SIGNATURE` không xử lý gì. | **P0** |
| **TC-CHECKOUT-03** | Mua khoá học | Ghi danh miễn phí 1-click và các chặn trạng thái | 1. Học viên ghi danh khoá miễn phí hai lần.<br>2. Ghi danh khoá có phí; checkout khoá miễn phí; checkout khoá đã có quyền học; phụ huynh mua cho con chưa liên kết. | Lần đầu tạo ghi danh active, lần hai trả bản ghi cũ; lần lượt trả `422 COURSE_REQUIRES_PAYMENT`, `422 COURSE_IS_FREE`, `409 COURSE_ALREADY_ENROLLED`, con chưa liên kết trả không tìm thấy học viên. | **P1** |
| **TC-CONTRACT-02** | Hợp đồng đào tạo | Phát hành đóng băng snapshot + mã băm, sửa mẫu không đổi hợp đồng đã phát hành | 1. Tạo mẫu có placeholder, tạo hợp đồng nháp, phát hành.<br>2. Sửa nội dung mẫu, mở lại hợp đồng và bản in. | Snapshot giữ nguyên nội dung lúc phát hành, `contentSha256` khớp băm lại, bản in `hashVerified=true`; placeholder lạ bị chặn ngay khi ghi mẫu. | **P1** |
| **TC-CONTRACT-03** | Hợp đồng đào tạo | Ký đúng một lần, đúng bên ký kết, chống sửa sau phát hành | 1. Học viên ký hợp đồng chờ ký (đồng ý điều khoản + gõ họ tên), ký lại lần hai.<br>2. Phụ huynh chưa liên kết và nhân viên thử ký.<br>3. Sửa snapshot trong DB rồi ký. | Lần đầu `signed` kèm người ký/thời gian/IP/user-agent; lần hai `409 CONTRACT_ALREADY_SIGNED`; ngoài phạm vi `CONTRACT_NOT_FOUND`, nhân viên không có quyền ký; snapshot lệch băm trả `422 CONTRACT_CONTENT_TAMPERED`. | **P1** |
| **TC-CONTRACT-04** | Hợp đồng đào tạo | Huỷ/xoá theo trạng thái và phạm vi đọc | 1. Huỷ hợp đồng nháp và chờ ký, huỷ hợp đồng đã ký, xoá hợp đồng chờ ký.<br>2. Học viên/phụ huynh đọc hợp đồng của người khác. | Huỷ nháp/chờ ký giữ bản ghi + lý do; đã ký không huỷ, chỉ nháp xoá mềm được (`422 INVALID_STATE_TRANSITION`); ngoài phạm vi không xuất hiện trong danh sách và chi tiết trả `CONTRACT_NOT_FOUND`. | **P1** |
| **TC-PAYROLL-01** | Bậc lương & gán bậc | Cấu hình bậc, gán cho giáo viên, phạm vi đọc của giáo viên | 1. Quản lý tạo bậc (đơn giá giờ, hệ số ca tối/cuối tuần, KPI, phạt muộn), tạo trùng mã, gán cho giáo viên/trợ giảng và người ngoài trung tâm.<br>2. Giáo viên đọc danh sách bậc/gán bậc; xoá bậc đang được gán. | Trùng mã `409 SALARY_GRADE_CODE_ALREADY_EXISTS`; ngoài phạm vi `USER_NOT_FOUND`/`SALARY_GRADE_NOT_FOUND`; giáo viên chỉ thấy bậc của mình; xoá bậc đang dùng `409 SALARY_GRADE_IN_USE`. | **P1** |
| **TC-PAYROLL-02** | Bảng lương tháng | Tổng hợp từ chấm công kể cả dạy thay, truy vết từng buổi, loại trừ minh bạch | 1. Tháng có buổi thường, buổi tối/cuối tuần, buổi dạy thay, buổi đi muộn, buổi chưa check-out, giáo viên chưa gán bậc, đánh giá trung bình trên/dưới 4,5 sao.<br>2. Tổng hợp lại cùng tháng; sửa bậc sau khi tổng hợp. | Tiền từng buổi đúng phút thực tế × đơn giá × hệ số (làm tròn xuống), phạt muộn không vượt tiền buổi, KPI chỉ khi trung bình từ 4,5 sao; dòng buổi trỏ về chấm công/buổi/lớp; chưa gán bậc/chưa check-out nằm ở `skippedStaff`; tổng hợp lại `409 PAYROLL_ALREADY_GENERATED`; sửa bậc không đổi bảng đã tạo. | **P1** |
| **TC-PAYROLL-03** | Duyệt & chi trả lương | Bốn mắt, bất biến sau duyệt, công bố phiếu lương | 1. Người tổng hợp tự duyệt/tự chi trả; quản lý khác duyệt rồi chi trả; duyệt/chi trả lặp lại.<br>2. Chỉnh phụ cấp/xoá sau duyệt; giáo viên xem phiếu trước/sau duyệt và phiếu của đồng nghiệp. | Tự duyệt/tự chi trả `403 PAYROLL_SELF_APPROVAL`; chuyển trạng thái sai `422 INVALID_STATE_TRANSITION`; sau duyệt không chỉnh/xoá được; giáo viên chỉ thấy phiếu của mình từ lúc duyệt, ngoài phạm vi `PAYROLL_NOT_FOUND`. | **P1** |
| **TC-SUBJ-01** | Môn học | CRUD Môn học động trong hệ thống đào tạo | 1. Admin tạo môn `WEB_FE` ("Lập Trình Web Frontend").<br>2. Tạo khóa học gắn với môn `WEB_FE`.<br>3. Cập nhật tên môn học. | Môn học được tạo và cập nhật thành công; Khóa học liên kết đúng `subjectId`; API danh sách trả về đầy đủ. | **P0** |
| **TC-CLASS-GRD-01** | Chấm bài lớp | Giáo viên vào lớp học chấm bài tập và đồng bộ Sổ điểm lớp | 1. Giáo viên mở `/teacher/classes/{classId}` > tab Bài tập.<br>2. Chọn bài tập BTVN-03 > Xem danh sách học viên.<br>3. Mở bài làm học viên A, chấm 95 điểm kèm lời phê.<br>4. Bấm [Lưu điểm]. | Dữ liệu bài nộp lưu điểm 95; Sổ điểm của lớp (Gradebook) tự động cập nhật cột điểm tương ứng của học viên A; Học viên nhận thông báo điểm mới. | **P0** |
| **TC-SOFTDEL-01** | Audit & CSDL | Kiểm tra 6 trường Audit và cơ chế Xóa mềm (Soft Delete) | 1. Admin thực hiện xóa môn học hoặc lớp học.<br>2. Kiểm tra bản ghi trong PostgreSQL. | Bản ghi KHÔNG bị xóa vật lý; `deleted_at` được gán timestamp hiện tại; `deleted_by` lưu ID người xóa; Các câu lệnh query danh sách tự động loại trừ bản ghi đã xóa (`WHERE deleted_at IS NULL`). | **P0 (Blocker)** |

---

### Nhóm 8: Quản Trị Hệ Thống, Giao Diện Website & Giám Sát OpenTelemetry (Admin & OTel Observability)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-ADMIN-WEB-01** | Website | Super Admin tùy biến logo, favicon và màu sắc Header/Footer | 1. Đăng nhập tài khoản Super Admin.<br>2. Gọi `PUT /api/v1/admin/settings/website` cập nhật màu Header, logo mới.<br>3. Client Nuxt UI gọi `GET /api/v1/settings/website`. | CSDL lưu cấu hình thương hiệu mới; Client nhận đúng mã màu và đường dẫn logo mới; Giao diện cập nhật tức thì. | **P0** |
| **TC-ADMIN-USER-01** | User Mgmt | Super Admin tạo nhân sự mới, gán đa vai trò và khóa tài khoản | 1. Tạo user mới với vai trò `TEACHER` và `ACADEMIC_MANAGER`.<br>2. Kiểm tra danh sách permissions.<br>3. Gọi API khóa tài khoản (`isActive = false`). | User đăng nhập được và có đầy đủ quyền của cả 2 vai trò; Sau khi khóa, đăng nhập lập tức bị từ chối 401/403. | **P0** |
| **TC-AUDIT-01** | Audit Logs | Tự động ghi nhật ký kiểm toán khi thực hiện hành động nhạy cảm | 1. Admin bấm duyệt bảng lương giáo viên hoặc sửa điểm BTVN.<br>2. Kiểm tra bảng `system_audit_logs`. | Tự động sinh bản ghi log lưu rõ `actorId`, `action: "PAYROLL_APPROVE"`, `diffJson`, IP và thời gian thao tác. | **P1** |
| **TC-OTEL-01** | OTel Tracing | Truy vết phân tán (Distributed Tracing) qua OpenTelemetry của backend Rust | 1. Khởi chạy hạ tầng local và backend Rust (khi có code).<br>2. Gửi request `POST /api/v1/auth/login`.<br>3. Mở Jaeger (`http://localhost:16686`). | Trace hiển thị sơ đồ thác nước: root span từ Axum handler và child span từ truy vấn PostgreSQL qua sqlx. | **P0** |
| **TC-OTEL-02** | OTel Logging | Tương quan vết giữa Log và Trace (Trace-Log Correlation) | 1. Gửi request API xử lý nghiệp vụ bất kỳ.<br>2. Đọc structured log của backend Rust (`tracing`). | Mọi dòng log đều chứa trường `trace_id` và `span_id` trùng khớp với Trace context của request đó. | **P0** |
| **TC-OTEL-03** | OTel Metrics | Thu thập chỉ số hiệu năng và nghiệp vụ qua Prometheus | 1. Gửi 50 requests vào các API endpoints.<br>2. Mở Prometheus (`http://localhost:9090`).<br>3. Truy vấn `http_server_requests_total`. | Prometheus hiển thị đúng số lượng request phân loại theo method, route template và status code. | **P1** |

---

### Nhóm 9: Cơ Sở, Phòng Học, Lịch Học Bù, Khảo Thí & Radar Cảnh Báo (Campus, Make-up, Quiz & Churn Radar)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-CAMPUS-01** | Cơ sở & Phòng | CRUD Cơ sở chi nhánh và phòng học | 1. Tạo cơ sở mới `CS_HADONG` ("Cơ sở Hà Đông").<br>2. Thêm phòng học `LAB-201` (Sức chứa 25 máy, projector, lan).<br>3. Lấy danh sách phòng theo cơ sở. | Cơ sở và phòng học được lưu thành công; Dữ liệu tiện ích JSON parse chính xác; Phân trang và tìm kiếm hoạt động chuẩn. | **P0** |
| **TC-ROOM-CONF-01** | Chống trùng phòng | Ngăn chặn xếp lịch trùng phòng học cùng khung giờ | 1. Lớp A đặt phòng `LAB-101` từ 18:00 đến 20:00 ngày 15/10/2026.<br>2. Giáo vụ xếp lớp B vào phòng `LAB-101` lúc 19:30 - 21:30 cùng ngày.<br>3. Gọi `GET /api/v1/rooms/conflicts`. | Trả về `hasConflict: true`, cảnh báo trùng 30 phút với lớp A; Hệ thống chặn không cho phép lưu lịch; Đổi sang phòng trống trả về `hasConflict: false`. | **P0 (Blocker)** |
| **TC-MAKEUP-01** | Lịch học bù | Xếp học bù ghép lớp song song cho học sinh vắng | 1. Học sinh Nam vắng Buổi 4 lớp FE-K32.<br>2. Điều phối viên chọn ghép lớp song song FE-K33 (học tối T5 cùng bài).<br>3. Gọi `POST /api/v1/makeup-sessions`. | Tạo bản ghi `makeup_sessions` thành công (loại `PARALLEL_CLASS`); Gửi thông báo Zalo/Push cho học viên; Lớp FE-K33 xuất hiện tên Nam diện học bù. | **P0** |
| **TC-MAKEUP-02** | Lịch học bù | Điểm danh buổi học bù và tự động đồng bộ chuyên cần | 1. Giảng viên mở danh sách ca học bù / lớp ghép.<br>2. Tích chọn [Đã tham gia] kèm nhận xét bài làm.<br>3. Gọi `PUT /api/v1/makeup-sessions/{id}/attend`. | Trạng thái chuyển `ATTENDED`; Chuyên cần buổi học gốc của Nam được đồng bộ sang "ĐÃ HỌC BÙ"; Học viên đủ điều kiện thi tốt nghiệp. | **P0** |
| **TC-QUIZ-01** | Trắc nghiệm | Sinh đề ngẫu nhiên từ Ngân hàng câu hỏi và xáo trộn đề | 1. Tạo ngân hàng câu hỏi `QB_GOLANG` (50 câu).<br>2. Tạo bài kiểm tra rút 5 Dễ, 10 TB, 5 Khó, gọi `POST /api/v1/quizzes/{id}/generate` xem đề mẫu và `POST /api/v1/quizzes/{id}/attempts` cho từng học viên.<br>3. Hai học sinh khác nhau cùng vào thi. | Đề thi sinh ra đủ 20 câu theo đúng cấu trúc độ khó; Thứ tự câu hỏi và thứ tự đáp án A/B/C/D của 2 học sinh được xáo trộn ngẫu nhiên. | **P0** |
| **TC-QUIZ-02** | Trắc nghiệm | Nộp bài thi trắc nghiệm, tự động chấm điểm và đồng bộ Sổ điểm | 1. Học sinh chọn đáp án cho 20 câu và bấm nộp bài.<br>2. Gọi `POST /api/v1/quiz-attempts/{id}/submit`. | Hệ thống so khớp đáp án, tính điểm trong 0.5s; Trả về kết quả đúng/sai và lời giải; Điểm tự động ghi vào Sổ điểm tổng kết lớp học (`gradebook`). | **P0** |
| **TC-QUIZ-03** | Trắc nghiệm | Ngân hàng thiếu câu và chống lộ đáp án | 1. Ngân hàng chỉ có 3 câu Khó, bài cấu hình rút 5 câu Khó.<br>2. Gọi sinh đề mẫu và bắt đầu lượt thi.<br>3. Kiểm tra payload đề của học viên trước khi nộp. | Cả hai trả `422 QUIZ_QUESTION_BANK_INSUFFICIENT` kèm `details.shortages` nêu độ khó/số cần/số có, không sinh đề thiếu câu; payload học viên không chứa đáp án đúng/lời giải, chỉ hiện sau khi nộp nếu bài bật `showAnswersAfter`. | **P0** |
| **TC-QUIZ-04** | Trắc nghiệm | Hết lượt, nộp trùng và hết giờ | 1. Bài `maxAttempts=1`, học viên nộp xong rồi bắt đầu lại.<br>2. Nộp lại cùng lượt đã nộp.<br>3. Lượt khác để quá thời gian làm bài rồi mới nộp. | Lần lượt trả `409 QUIZ_ATTEMPT_LIMIT_REACHED`, `409 QUIZ_ATTEMPT_ALREADY_SUBMITTED`, `422 QUIZ_ATTEMPT_EXPIRED` và lượt chuyển `expired`; bắt đầu lại khi đang làm dở trả đúng lượt cũ, không sinh đề mới. | **P1** |
| **TC-QUIZ-05** | Trắc nghiệm | Đồng bộ điểm thi vào sổ điểm lớp | 1. Bài kiểm tra `published` hệ số sổ điểm 2, học viên nộp 2 lượt (nếu `maxAttempts` cho phép) điểm phần trăm khác nhau.<br>2. Gọi `GET /api/v1/classes/{id}/gradebook` bằng tài khoản nhân viên, học viên và phụ huynh liên kết. | Cột bài kiểm tra hiện ô điểm là lượt đã nộp cao nhất theo phần trăm (kèm điểm/thang/số lượt); trung bình thường và TB trọng số gồm điểm thi theo hệ số; bài nháp không hiện cột; học viên chỉ dòng của mình, phụ huynh chỉ dòng của con. | **P0** |
| **TC-QUIZ-06** | Trắc nghiệm | Một phiên thi tại một thời điểm và nhật ký toàn vẹn | 1. Học viên đang làm bài A, bấm bắt đầu bài B.<br>2. Trong lúc làm bài A chuyển tab/rời cửa sổ/sao chép, nộp muộn trong ân hạn; lượt khác nộp sau ân hạn.<br>3. Nhân viên mở danh sách lượt và nhật ký toàn vẹn. | Bước 1 trả `409 QUIZ_ATTEMPT_IN_PROGRESS` kèm `details` phiên đang dở, phiên quá hạn thì tự hết hạn và bắt đầu được; sự kiện chuyển tab/nộp muộn ghi vào nhật ký kèm thời gian máy chủ, lượt nộp muộn gắn cờ `submittedLate`, nộp sau ân hạn ghi sự kiện bị từ chối; nhật ký không tự trừ điểm, phụ huynh không đọc được nhật ký. | **P1** |
| **TC-CAPSTONE-01** | Hội đồng đồ án | Nộp đồ án, phân công hội đồng, xếp lịch và chấm rubric tới khi chốt vòng | 1. Học viên nộp đồ án kèm link GitHub/demo/slide cho lớp đang ghi danh, nộp trùng cùng lớp.<br>2. Quản lý phân công 2 giám khảo (trùng ghế, ghế cho chính học viên), xếp lịch bảo vệ khi chưa có hội đồng rồi xếp lại sau khi đủ hội đồng.<br>3. Giám khảo ngoài hội đồng chấm, thành viên chấm 2 phiếu cùng vòng, thành viên còn lại chấm nốt; học viên xem chi tiết trước và sau khi chốt. | Nộp trùng `409 CAPSTONE_PROJECT_EXISTS`; trùng ghế `409 CAPSTONE_COUNCIL_ALREADY_ASSIGNED`; chưa hội đồng `409 CAPSTONE_COUNCIL_EMPTY`; ngoài hội đồng `CAPSTONE_PROJECT_NOT_FOUND`; phiếu thứ hai `409 CAPSTONE_ALREADY_EVALUATED`; điểm từng phiếu tính trọng số 30/25/25/20 phía máy chủ, đủ phiếu chốt `finalScore` trung bình hội đồng (`passed` từ 50, dưới 50 `revision_required`); học viên chỉ thấy phiếu chấm sau khi vòng chốt. | **P0** |
| **TC-CAPSTONE-02** | Hội đồng đồ án | Nộp lại sau khi cần chỉnh sửa mở vòng bảo vệ mới | 1. Đồ án chốt `revision_required`, học viên sửa link sản phẩm và nộp lại.<br>2. Quản lý phân công lại đúng giám khảo vòng trước, xếp lịch và chấm lại.<br>3. Học viên sửa nội dung khi đang `defense_scheduled` và khi đã `passed`. | Vòng tăng 1, lịch/điểm chốt cũ xoá, hội đồng và phiếu vòng cũ giữ làm lịch sử, giám khảo chấm lại được ở vòng mới; sửa khi đã xếp lịch/đã đạt trả `422 INVALID_STATE_TRANSITION`. | **P1** |
| **TC-CERT-01** | Chứng chỉ số | Cấp chứng chỉ theo điều kiện và chặn cấp trùng | 1. Quản lý cấp chứng chỉ cho học viên ghi danh `active` chưa có đồ án đạt, rồi cho học viên ghi danh `completed` và học viên đồ án `passed` cùng khoá.<br>2. Cấp lại cho học viên đã có chứng chỉ hiệu lực ở lớp khác cùng khoá.<br>3. Học viên/phụ huynh liên kết và học viên khác mở danh sách chứng chỉ. | Bước 1 lần đầu trả `422 CERTIFICATE_NOT_ELIGIBLE` kèm `details.missingConditions`, hai trường hợp sau cấp thành công mã `CERT-…` duy nhất; cấp trùng trả `409 CERTIFICATE_ALREADY_ISSUED` kèm mã hiện tại; học viên chỉ thấy chứng chỉ của mình, phụ huynh chỉ của con đã liên kết, người ngoài phạm vi nhận `CERTIFICATE_NOT_FOUND`. | **P0** |
| **TC-CERT-02** | Chứng chỉ số | Thu hồi, xác thực công khai và cấp lại | 1. Mở `/verify/[code]` khi chưa đăng nhập với mã đúng, mã sai và mã sai định dạng.<br>2. Quản lý thu hồi kèm lý do, thu hồi lần hai, mở lại trang xác thực và xem chứng chỉ bằng tài khoản học viên.<br>3. Cấp lại chứng chỉ cho học viên đó. | Trang công khai chỉ hiện tên học viên/khoá học/trung tâm/ngày cấp/trạng thái; mã sai trả `404 CERTIFICATE_NOT_FOUND`; sau thu hồi trang công khai hiện trạng thái đã thu hồi không kèm lý do, học viên không thấy lý do nội bộ, thu hồi lần hai `422 CERTIFICATE_REVOKED`; cấp lại tạo mã mới, bản thu hồi giữ làm lịch sử. | **P0** |
| **TC-CHURN-01** | Churn Radar | Radar phát hiện học sinh có nguy cơ bỏ học | 1. Học sinh Long vắng 2 buổi liên tiếp và nợ 3 bài tập.<br>2. Điều phối viên truy cập `/admin/analytics/churn-risk`. | Tên Long xuất hiện trên danh sách cảnh báo đỏ (Mức độ: `HIGH`); Hiển thị nút thao tác nhanh: Gọi điện chăm sóc, Xếp lịch học bù, Gia hạn deadline. | **P0** |
| **TC-CONTRACT-01** | Hợp đồng & PDF | Ký hợp đồng đào tạo điện tử và xuất PDF | 1. Học sinh mở hợp đồng cam kết việc làm trực tuyến.<br>2. Xác nhận chữ ký số/OTP.<br>3. Tải file PDF hợp đồng. | Hợp đồng chuyển trạng thái `SIGNED`; File PDF sinh ra có mã băm bảo mật SHA-256 và dấu mộc điện tử của trung tâm. | **P1** |

---

### Nhóm 10: Giảng Viên - Live Class Cockpit, AI Code Review, Voice Note, Hộp Thư Q&A & Dạy Thay (Teacher Portal Advanced)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-COCKPIT-01** | Live Cockpit | Khởi động lớp 1-click, tự động check-in GV, điểm danh nhanh & tạo Mini Poll | 1. Giảng viên truy cập `/teacher/classes/{id}/live` trước giờ học 5 phút.<br>2. Nhấp nút [Bắt đầu lớp học].<br>3. Tích điểm danh nhanh 1 chạm cho cả lớp.<br>4. Tạo nhanh Mini Poll: "Đã hiểu bài 1 chưa?" với thời gian 120s. | Tab Google Meet/Zoom tự động mở; Hệ thống tự động ghi nhận Check-in ca dạy của GV; Danh sách học sinh cập nhật trạng thái có mặt; Học viên nhận realtime popup bình chọn và biểu đồ kết quả hiển thị tức thì. | **P0** |
| **TC-WHITEBOARD-01** | Whiteboard (Vue-native Canvas) | Bảng vẽ tay trong cockpit, lưu scene theo buổi, học viên xem lại chỉ đọc | 1. Giáo viên mở bảng trắng trong khoang lái, vẽ nét bút/tẩy, hoàn tác.<br>2. Ngừng vẽ 3 giây kiểm tra tự lưu + `sceneVersion` tăng; hai người vẽ đồng thời kiểm tra `VERSION_CONFLICT`.<br>3. Học viên lớp mở cùng buổi kiểm tra chỉ xem, bảng cập nhật qua polling; học viên lớp khác/phụ huynh bị `SESSION_NOT_FOUND`/403. | Scene `lms-whiteboard` v1 lưu đúng, phát lại giống bản vẽ; quá 1 MiB trả `WHITEBOARD_SCENE_TOO_LARGE`; xuất PDF chưa có (lát cắt sau). | **P1** |
| **TC-AICODE-01** | AI Code Review | Trợ lý chấm tạo bản nháp nhận xét + điểm gợi ý, giảng viên duyệt/sửa/từ chối trước khi học viên thấy | 1. Học viên nộp bài code (văn bản và một bài chỉ có liên kết).<br>2. Giảng viên bấm [Trợ lý chấm] → [Tạo gợi ý nháp], kiểm tra phát hiện + điểm gợi ý; học viên/phụ huynh kiểm tra chưa thấy gì trước duyệt và trước công bố điểm.<br>3. Giảng viên sửa nhận xét rồi duyệt; học viên nộp lại rồi thử duyệt bản nháp cũ; tạo nháp khác và từ chối. | Bản nháp cục bộ xác định (không gọi API ngoài), bài chỉ có liên kết không bịa điểm; chỉ bản đã duyệt hiện với học viên/phụ huynh sau công bố điểm và trường chưa duyệt bị che; duyệt bản stale trả `GRADING_SUGGESTION_STALE`, duyệt lại trả `GRADING_SUGGESTION_NOT_DRAFT`; duyệt không đổi điểm chính thức. Nhà cung cấp AI thật chờ chốt nhà cung cấp/chi phí. | **P0** |
| **TC-VOICE-01** | Voice Feedback | Ghi âm nhận xét bằng giọng nói (Voice Note) gửi học viên | 1. Tại màn hình chấm bài Monaco, GV bấm nút [Ghi âm nhận xét] (Microphone).<br>2. Nói nhận xét 45 giây và bấm [Lưu & Gửi].<br>3. Học sinh mở bài tập đã chấm để nghe phản hồi. | File âm thanh (WebM/AAC) upload thành công lên Object Storage; Trình phát audio hiển thị rõ sóng âm thanh; Học sinh nghe rõ phản hồi của thầy cô trực tiếp trên giao diện bài nộp. | **P1** |
| **TC-INBOX-TA-01** | Q&A Inbox & TA | Hộp thư câu hỏi tập trung, trả lời nhanh và ủy quyền cho Trợ giảng kèm SLA | 1. Học sinh bình luận hỏi đáp tại phút 12:45 bài giảng video.<br>2. Câu hỏi hiển thị ngay trong Hộp thư Q&A của GV.<br>3. GV chọn mẫu trả lời nhanh (Snippet) hoặc bấm [Giao cho Trợ giảng] với SLA 2 giờ. | Câu hỏi được phân loại theo lớp và bài; Trợ giảng nhận thông báo đẩy và đồng hồ đếm ngược SLA; Khi TA trả lời, hệ thống gửi thông báo phản hồi ngay cho học sinh. | **P0** |
| **TC-SUBSTITUTE-01** | Chợ dạy thay | Yêu cầu dạy thay khẩn cấp, tự động khớp lịch rảnh và chuyển đổi thù lao | 1. GV A có việc đột xuất vào tối Thứ 4, bấm [Tạo yêu cầu dạy thay].<br>2. Hệ thống quét `teacher_availabilities` tìm các GV cùng bộ môn đang rảnh.<br>3. GV B nhận được thông báo, bấm [Đồng ý dạy thay]. | Ca dạy của lớp tự động cập nhật `assignedTeacherId = GV_B`; Bảng tính công và thù lao buổi dạy đó tự động được ghi nhận cho GV B trong kỳ tính lương tháng. | **P0** |
| **TC-PEDAGOGY-01** | Sổ tay sư phạm | Lưu ghi chú sư phạm bảo mật nội bộ và ngân hàng đề bài cá nhân | 1. Giảng viên nhập ghi chú sư phạm cho học viên: "Học viên tiếp thu logic nhanh nhưng lười viết test".<br>2. Kiểm tra quyền hiển thị.<br>3. Lưu bài tập mẫu vào Ngân hàng đề bài riêng và bấm [Nhân bản sang Lớp FE-K33]. | Ghi chú sư phạm chỉ GV và Trợ giảng đọc được, Học sinh và Phụ huynh hoàn toàn KHÔNG thấy; Đề bài mẫu được nhân bản sang lớp mới với đầy đủ test case và rubric. | **P1** |

---

### Nhóm 11: Quản Nhiệm & Vận Hành Lớp - Live Shift Board, Student Care CRM, Chuyển Lớp/Bảo Lưu, Sự Cố & Học Liệu (Class Coordinator Operations)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-COORD-SHIFT-01** | Giám sát ca học | Giám sát ca học hôm nay, cảnh báo trễ 10p và phát loa thông báo khẩn | 1. Quản nhiệm mở `/coordinator/today`.<br>2. Ca học 19:30 bắt đầu, đến 19:40 giáo viên chưa check-in.<br>3. Watchdog kích hoạt cảnh báo đỏ.<br>4. Nhấp [Phát Loa Thông Báo Khẩn] gửi tin Zalo/Push đến học sinh: "Lớp bắt đầu muộn 15p do GV kẹt xe". | Dashboard hiển thị banner cảnh báo đỏ nhấp nháy; Nút phát loa gửi tin tức thì đến 100% học viên trong danh sách lớp; Audit log ghi nhận thông báo phát thành công lúc 19:41. | **P0 (Blocker)** |
| **TC-COORD-CARE-01** | Student Care CRM | Chăm sóc học viên vắng 2 buổi liên tiếp qua Churn Radar và lưu nhật ký care log kèm lịch hẹn | 1. Xem danh sách cảnh báo Churn Radar (học viên vắng buổi 3 và 4).<br>2. Nhấp nút [Gọi điện chăm sóc] và bấm số phụ huynh.<br>3. Nhập ghi chú: "Học viên ốm sốt, đề xuất xếp học bù buổi 3 và 4 với lớp FE-K33".<br>4. Đặt lịch follow-up sau 3 ngày. | Tạo bản ghi `student_care_logs` thành công; Lịch hẹn tự động hiển thị trong Tab "Việc cần làm hôm nay" của Quản nhiệm; Học viên được gắn cờ "Đang chăm sóc". | **P0** |
| **TC-COORD-TRANSFER-01** | Bảo lưu / Chuyển lớp | Tiếp nhận đơn bảo lưu khóa học, tính học phí còn lại và phê duyệt chuyển trạng thái DEFERRED | 1. Học sinh gửi đơn xin bảo lưu khóa học 3 tháng vì lý do công tác.<br>2. Quản nhiệm vào `/coordinator/transfers`, hệ thống tính số buổi đã học (8/24 buổi) và tự động tính `reservedCredit = 3,500,000 VND`.<br>3. Gửi đề xuất phê duyệt lên Trưởng ban Đào tạo duyệt `APPROVED`. | Trạng thái ghi danh của học viên chuyển thành `DEFERRED`; Ghế ngồi của học viên trong lớp được giải phóng; Thư xác nhận bảo lưu kèm thời hạn bảo lưu được tự động gửi qua email cho học viên. | **P0** |
| **TC-COORD-INCIDENT-01** | Sự cố ca học | Báo cáo sự cố phòng học và phát thông báo đổi link Meet cho cả lớp | 1. Phòng học LAB-201 gặp sự cố mất điện lúc 19:45.<br>2. Quản nhiệm lập biên bản sự cố nhanh trên hệ thống: Loại `FACILITY_ISSUE`, Mức độ `HIGH`.<br>3. Hệ thống sinh link Google Meet dự phòng và tự động gửi thông báo SMS/Push chuyển sang học Online. | Bản ghi `session_incidents` được tạo; Học viên nhận được tin nhắn đổi phòng/đổi link sau 30 giây; Giảng viên tiếp tục dạy qua Meet mà không bị gián đoạn toàn bộ buổi. | **P1** |
| **TC-COORD-MATERIAL-01** | Cấp phát học liệu | Quản lý cấp phát giáo trình, áo đồng phục và xác nhận bàn giao | 1. Lớp mới khai giảng 25 học viên.<br>2. Quản nhiệm tra cứu danh sách học liệu cần cấp: Giáo trình Golang + Áo đồng phục size L.<br>3. Khi học viên đến nhận, nhấp [Xác nhận đã giao] và lưu tên người nhận. | Bản ghi `student_materials` cập nhật `isDelivered = true`, `deliveredAt = NOW()`; Báo cáo tồn kho giáo trình tự động trừ 1; Danh sách lớp hiển thị tiến độ bàn giao đạt 100%. | **P1** |

### Nhóm 12: Nền Tảng Desktop & Mobile (Tauri 2)

| Mã Test Case | Phân hệ | Mô tả kịch bản | Các bước thực hiện | Kết quả mong đợi | Mức độ |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **TC-APP-DESKTOP-01** | Desktop app | Cài đặt và đăng nhập trên Windows/macOS/Linux | 1. Cài bản desktop trên 3 HĐH.<br>2. Đăng nhập vai trò Coordinator.<br>3. Đóng/mở lại app. | Đăng nhập thành công, token lưu kho bảo mật hệ điều hành, mở lại không phải đăng nhập lại trong thời hạn phiên; auto-update nhận bản mới. | **P0** |
| **TC-APP-DESKTOP-02** | Desktop app | Điểm danh offline và đồng bộ | 1. Ngắt mạng, điểm danh cả lớp trên desktop.<br>2. Có mạng lại. | Hàng đợi offline đồng bộ đúng một lần, không trùng bản ghi điểm danh. | **P1** |
| **TC-APP-MOBILE-01** | Mobile app | Push notification và deep link | 1. Học viên vắng buổi học.<br>2. Phụ huynh nhận push báo vắng trên iOS/Android.<br>3. Chạm vào thông báo. | Push tới đúng thiết bị, mở đúng màn hình chuyên cần của học viên. | **P0** |
| **TC-APP-MOBILE-02** | Mobile app | Quét QR điểm danh và ghi âm voice note | 1. Học viên quét QR buổi học bằng mobile.<br>2. Giảng viên ghi âm nhận xét 60 giây gửi học viên. | Điểm danh ghi nhận đúng buổi, mã QR hết hạn bị từ chối; voice note phát được trên web/mobile. | **P0** |

---

## 3. Lệnh Chạy Bộ Kiểm Thử Tự Động

Repo đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); các lệnh dưới đây là bộ lệnh kiểm thử hiện hành của repo (xem các issue giai đoạn và tính năng trên Project #12).

```bash
# 1. Backend Rust: format, lint, test
cd backend
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test

# 2. Frontend dùng chung (web Nuxt 4 + vỏ Tauri): typecheck, lint, unit test
cd ../apps/web
npm run typecheck
npm run lint
npm run test        # Vitest

# 3. E2E web (Playwright): build trước, smoke chạy trên bản preview
npm run build
npm run test:e2e

# 4. Desktop Tauri 2: build kiểm thử trên Windows/macOS/Linux (CI ma trận 3 HĐH)
cd ../desktop
npm run tauri build

# 5. Mobile Tauri 2: build Android/iOS, kiểm thử push/QR/ghi âm trên thiết bị thật + emulator
cd ../mobile
npm run tauri android build
npm run tauri ios build   # cần macOS/Xcode
```

**Trạng thái E2E (GĐ9, issue #13):** nền Playwright smoke đã có trong
`apps/web` (`playwright.config.ts`, Chromium, chạy trên bản build qua
`nuxt preview` cổng 4173; CI job `e2e`). Bộ smoke hiện có 8 test:
`e2e/login.spec.ts` phủ trang đăng nhập `/{centerSlug}/login` (render
form, header bảo mật, điều hướng quên mật khẩu, validation chặn submit
trống/thiếu mật khẩu và lỗi đăng nhập qua API mock `page.route`), còn
`e2e/dashboard-subject-form.spec.ts` chứng minh validation chặn submit
trên form dashboard thật (tạo môn học ở `/dashboard/subjects`: submit
trống/mã sai/thiếu tên hiện lỗi tiếng Việt và không gọi API tạo mới,
sửa đúng thì POST gửi đúng một lần). Spec dashboard dùng helper chung
`e2e/support/dashboard-session.ts` để mock phiên đăng nhập (refresh
token trong `sessionStorage` + mock `POST /api/v1/auth/refresh` và
badge thông báo) — không cần backend/PostgreSQL thật. Lần đầu chạy
local cần `npx playwright install chromium`. Luồng chính sâu hơn (đăng nhập thật,
điểm danh, nộp bài/thi, thanh toán VietQR) và ma trận
Firefox/WebKit/mobile viewport ở mục 1 vẫn là kế hoạch, triển khai khi có
môi trường seed dữ liệu cho E2E.

---

## 4. Kiểm Thử Hiệu Năng và Tải (Performance and Load Testing)

### 4.1. Mục tiêu và nguyên tắc đo

- Mục tiêu ban đầu đồng bộ [`backend-rules.md`](../03-backend-data/backend-rules.md) mục 10 và
  [`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md) mục 6: API đọc
  p95 < 300 ms, API ghi thông thường p95 < 800 ms ở tải điển hình; tác vụ nền
  nặng (import, báo cáo, tính lương) đo thời gian hoàn thành job riêng.
- Chỉ kết luận đạt/không đạt khi báo cáo ghi rõ: commit được kiểm thử, cấu
  hình máy/môi trường, quy mô dữ liệu, tham số kịch bản, thời gian chạy và số
  đo thật (p50/p95/p99, tỉ lệ lỗi, thông lượng). Không suy ra hiệu năng
  production từ máy phát triển cấu hình khác hẳn.
- Môi trường kiểm thử tải giống staging/production về cấu hình pool, chỉ mục
  và phiên bản schema; dữ liệu dựng bằng factory/seed có quy mô và phân bố
  giống thật (số lớp, sĩ số, lịch sử điểm danh), không dùng dữ liệu thật của
  học viên.
- Kiểm thử tải chạy trước phát hành lớn chạm điểm danh/ghi danh/import/thanh
  toán và định kỳ khi quy mô trung tâm tăng; không chạy kiểm thử tải lên
  production khi chưa có kế hoạch và đồng ý của chủ dự án.

### 4.2. Kịch bản tải bắt buộc

Tham số mỗi kịch bản lấy từ vận hành dự kiến của trung tâm (số lớp bắt đầu
cùng khung giờ, sĩ số trung bình/tối đa, tỉ lệ online/hybrid, số giáo vụ thao
tác đồng thời) cộng biên dự phòng đã thống nhất; ghi tham số vào báo cáo thay
vì dùng con số cố định trong tài liệu này.

| Mã | Kịch bản | Mô hình tải | Kiểm chứng |
| :--- | :--- | :--- | :--- |
| TC-LOAD-01 | Điểm danh giờ cao điểm | Nhiều lớp bắt đầu cùng khung giờ: giáo viên check-in, điểm danh hàng loạt cả lớp, coordinator xem bảng ca hôm nay, phụ huynh xem chuyên cần, cảnh báo vắng kích hoạt sau 15 phút | p95 điểm danh/xem lịch đạt mục tiêu, không lỗi 5xx, không trùng bản ghi điểm danh, hàng đợi thông báo không tồn đọng quá ngưỡng |
| TC-LOAD-02 | Ghi danh và thanh toán tập trung | Nhiều học viên cùng mở checkout, áp voucher, webhook thanh toán về dồn dập gồm cả webhook trùng | Đơn/ghi danh đúng một lần cho mỗi thanh toán, voucher giới hạn không bị dùng vượt, p95 checkout đạt mục tiêu ghi |
| TC-LOAD-03 | Tạo hàng loạt theo lớp / import Excel | Import file ở giới hạn số dòng cấu hình, gồm dòng hợp lệ và dòng lỗi/trùng | Dry-run và ghi hoàn thành trong thời gian job đã chốt, báo lỗi từng dòng đúng, không khóa bảng làm chậm điểm danh đồng thời |
| TC-LOAD-04 | Đọc danh sách và báo cáo | Danh sách học viên/lớp/sổ điểm có phân trang, lọc, sắp xếp trên dữ liệu quy mô giống thật; báo cáo nặng chạy nền | p95 đọc đạt mục tiêu, không truy vấn không phân trang, báo cáo không chiếm hết pool kết nối |
| TC-LOAD-05 | Video heartbeat và live class | Nhiều học viên xem video gửi heartbeat, poll/whiteboard trong buổi học trực tuyến | Heartbeat không làm nghẽn API lõi, WebSocket ổn định, metric heartbeat đúng |
| TC-LOAD-06 | Tải tăng dần tới điểm gãy (stress, chỉ staging) | Tăng tải vượt dự kiến theo bậc cho tới khi lỗi/độ trễ vượt ngưỡng | Xác định điểm gãy và biểu hiện suy giảm: lỗi có kiểm soát, không hỏng dữ liệu, hồi phục được khi tải giảm |

### 4.3. Cổng đạt

Kịch bản đạt khi đồng thời: p95 trong mục tiêu, tỉ lệ lỗi 5xx bằng không hoặc
dưới ngưỡng đã chốt trong báo cáo, không mất/trùng dữ liệu nghiệp vụ khi đối
chiếu sau chạy, pool cơ sở dữ liệu và hàng đợi job trở về trạng thái bình
thường sau khi tải dừng. Không đạt thì ghi issue hiệu năng kèm truy vấn/route
chậm nhất từ metric và trace, không nới mục tiêu lặng lẽ để cho qua.

## 5. Kiểm Thử Độ Tin Cậy và Suy Giảm Có Kiểm Soát

Giả lập lỗi nhà cung cấp ngoài bằng adapter giả (fake) trong kiểm thử tích
hợp, không gọi dịch vụ thật tính phí. Quy tắc thiết kế ở
[`backend-rules.md`](../03-backend-data/backend-rules.md) mục 8 và
[`external-integrations.md`](../03-backend-data/external-integrations.md) mục 1.2.

| Mã | Kịch bản | Kết quả mong đợi |
| :--- | :--- | :--- |
| TC-REL-01 | Nhà cung cấp thông báo chậm quá timeout | Request chính không treo; job thử lại có giới hạn/backoff; tin khẩn chuyển kênh dự phòng theo thứ tự đã chốt |
| TC-REL-02 | Nhà cung cấp trả lỗi 5xx liên tục | Circuit breaker mở, hàng đợi giữ job, cảnh báo tồn đọng kêu; khi nhà cung cấp hồi phục, job gửi tiếp không trùng tin tính phí |
| TC-REL-03 | Lỗi vĩnh viễn (sai địa chỉ người nhận, sai chữ ký webhook) | Không thử lại vô ích; ghi nhật ký và mã lỗi rõ ràng; webhook sai chữ ký không đổi trạng thái đơn |
| TC-REL-04 | AI không khả dụng/vượt ngân sách | Tính năng AI báo không khả dụng rõ ràng; học tập, điểm danh, lịch học chạy bình thường; không phát sinh chi phí tiếp |
| TC-REL-05 | Worker dừng rồi khởi động lại giữa chừng | Job chưa hoàn thành được xử lý tiếp đúng một lần nhờ claim nguyên tử/idempotency; không gửi trùng thông báo, không kích hoạt ghi danh hai lần |
| TC-REL-06 | Cơ sở dữ liệu chậm/hết kết nối pool tạm thời | Lỗi có kiểm soát kèm `request_id`, metric/cảnh báo pool kêu, hệ thống hồi phục khi cơ sở dữ liệu bình thường, không ghi dữ liệu nửa vời |
| TC-REL-07 | Một tích hợp ngoài lỗi toàn bộ | Readiness hệ thống vẫn xanh cho chức năng lõi; trang trạng thái nội bộ báo đúng tích hợp lỗi; đăng nhập/điểm danh dùng được |

## 6. Kiểm Thử Sao Lưu, Khôi Phục và Diễn Tập

Quy trình vận hành ở [`deployment-and-operations.md`](../06-operations-customers/deployment-and-operations.md)
mục 6; mục này quy định phần kiểm chứng.

| Mã | Kịch bản | Kết quả mong đợi |
| :--- | :--- | :--- |
| TC-BACKUP-01 | Sao lưu tự động hằng ngày | Bản sao lưu hoàn tất, ghi thời điểm/phiên bản schema/dung lượng/hash; thất bại thì cảnh báo ngay |
| TC-BACKUP-02 | Diễn tập khôi phục định kỳ | Khôi phục bản sao lưu production mới nhất vào môi trường tách biệt; đo thời gian thật so với RTO đã chốt; đăng nhập thử, đếm bản ghi bảng chính, mở thử file đính kèm |
| TC-BACKUP-03 | Khôi phục kèm migration | Bản sao lưu ở schema cũ khôi phục rồi chạy migration tới schema của code hiện tại thành công trên môi trường tách biệt |
| TC-BACKUP-04 | Quay lui sau phát hành lỗi | Quay về artifact/binary bản trước còn giữ, kiểm chứng phiên bản đang chạy và health check; dữ liệu ghi bởi bản mới không làm code cũ hỏng nhờ migration tương thích ngược |
| TC-BACKUP-05 | Quay lui đợt import sai | Xóa mềm đúng bản ghi của mã đợt nhập, thu hồi mã kích hoạt chưa dùng, đối chiếu số liệu sau quay lui khớp trước nhập |

Diễn tập thất bại hoặc chậm hơn RTO đã chốt là issue vận hành phải xử lý trước
khi coi sao lưu là đáng tin; kết quả diễn tập ghi số đo thật và ngày diễn tập,
không ghi ước lượng.

## 7. Kiểm Thử Quan Trắc và Cảnh Báo

Bổ sung cho TC-OTEL-01 đến TC-OTEL-03 ở Nhóm 8; quy định đầy đủ ở
[`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md).

| Mã | Kịch bản | Kết quả mong đợi |
| :--- | :--- | :--- |
| TC-OBS-01 | Log JSON và che dữ liệu nhạy cảm | Log đủ trường bắt buộc, `request_id`/`trace_id` khớp nhau; mật khẩu, token, OTP, SĐT/email đầy đủ không xuất hiện trong log |
| TC-OBS-02 | Metric theo route mẫu | Metric độ trễ/lỗi gắn route mẫu `/api/v1/classes/{id}`, không gắn id thật hay dữ liệu cá nhân làm nhãn |
| TC-OBS-03 | Cảnh báo kích hoạt ở staging | Giả lập lỗi 5xx, hàng đợi tồn đọng, sao lưu thất bại, đĩa sắp đầy: cảnh báo đúng mức, đúng kênh, kèm liên kết runbook |
| TC-OBS-04 | Health check và trang trạng thái | Liveness/readiness phân biệt đúng; readiness đỏ khi mất cơ sở dữ liệu, không đỏ vì một tích hợp ngoài lỗi; trang trạng thái nội bộ hiện đúng phiên bản/commit đang chạy |
| TC-OBS-05 | Đo SLI/SLO | Dashboard tính được tỉ lệ thành công API lõi và p95 đọc/ghi từ metric thật trong cửa sổ đo; tháng chưa có dữ liệu báo "chưa đo" |
| TC-OBS-06 | Metric chi phí | Số tin thông báo theo kênh và lượt gọi/token AI khớp nhật ký tích hợp; cảnh báo ngân sách kêu khi vượt ngưỡng cấu hình ở staging |

## 8. Kiểm Thử Hợp Đồng API và Tương Thích Ngược App Cũ

Quy ước API ở [`api-specification.md`](../03-backend-data/api-specification.md); quy tắc backend ở
[`backend-rules.md`](../03-backend-data/backend-rules.md) mục 4 và 12.

| Mã | Kịch bản | Kết quả mong đợi |
| :--- | :--- | :--- |
| TC-CONTRACT-01 | OpenAPI khớp handler | Mọi route/method/DTO/mã lỗi trong OpenAPI sinh bằng `utoipa` khớp handler thật; endpoint mới thiếu mô tả/mã lỗi trong OpenAPI bị CI chặn |
| TC-CONTRACT-02 | Client sinh tự động không lệch | `packages/api-client` sinh lại từ OpenAPI hiện tại không có khác biệt chưa commit; typecheck web/desktop/mobile xanh với client mới |
| TC-CONTRACT-03 | Envelope và mã lỗi đúng mẫu | Phản hồi thành công/lỗi đúng envelope, mã lỗi tiếng Anh ổn định, phân trang `page`/`perPage` và `meta` đúng quy ước ở mọi danh sách |
| TC-CONTRACT-04 | Thay đổi phá vỡ tương thích bị phát hiện | Xóa/đổi tên/đổi nghĩa trường, đổi mã lỗi, siết validation trong `/api/v1` làm kiểm thử hợp đồng đỏ; muốn thay đổi phải lên phiên bản mới hoặc lộ trình deprecation |
| TC-CONTRACT-05 | App cũ hai phiên bản gần nhất | Bản desktop/mobile của hai phiên bản phát hành gần nhất đăng nhập, xem lịch, điểm danh, nhận thông báo được với backend mới trên staging |
| TC-CONTRACT-06 | App quá cũ | App dưới `MIN_SUPPORTED_APP_VERSION` nhận `APP_VERSION_TOO_OLD` và hiển thị yêu cầu cập nhật tiếng Việt rõ ràng, không lỗi khó hiểu |
| TC-CONTRACT-07 | Idempotency-Key và webhook trùng | Gửi lại checkout cùng khóa trả đơn cũ; webhook thanh toán phát lại không kích hoạt ghi danh lần hai (chi tiết mục 9) |

## 9. Kiểm Thử Webhook, Idempotency, Đua Đồng Thời và Import

Các bất biến tiền bạc và dữ liệu ở
[`external-integrations.md`](../03-backend-data/external-integrations.md) mục 2.3 và
[`data-migration-and-import.md`](../06-operations-customers/data-migration-and-import.md) mục 5. Kiểm thử
đồng thời gửi các yêu cầu thật sự song song (không gửi tuần tự rồi kết luận
an toàn) trên PostgreSQL thật.

| Mã | Kịch bản | Kết quả mong đợi |
| :--- | :--- | :--- |
| TC-PAY-RACE-01 | Hai webhook giống hệt đến đồng thời | Chỉ một lần chuyển đơn sang đã thanh toán và một ghi danh; bản trùng nhận phản hồi idempotent |
| TC-PAY-RACE-02 | Hai checkout đồng thời dùng voucher còn một lượt | Chỉ một đơn được giảm giá; đơn còn lại báo hết lượt rõ ràng; số lượt voucher không âm |
| TC-PAY-SEC-01 | Sửa số tiền/giá phía client, số tiền âm/bằng không/sai tiền tệ | Máy chủ tính lại từ dữ liệu gốc và từ chối giá trị không hợp lệ; không ghi danh với số tiền sai |
| TC-PAY-SEC-02 | Webhook sai/thiếu chữ ký, phát lại webhook cũ, sai nội dung chuyển khoản | Từ chối hoặc đưa vào đối soát thủ công; không tự kích hoạt ghi danh |
| TC-IMPORT-01 | Import trùng SĐT/email trong file và với dữ liệu hiện có | Báo lỗi/đề xuất theo từng dòng đúng quy tắc chống trùng; không tạo tài khoản trùng kể cả hai đợt nhập đồng thời |
| TC-IMPORT-02 | Import theo lớp vượt sĩ số, lớp đã đóng, học viên đã ghi danh | Báo lỗi từng dòng, không vượt sĩ số, không ghi danh trùng |
| TC-IMPORT-03 | Dry-run rồi xác nhận, bấm xác nhận hai lần, nhập lại file đã sửa | Không ghi khi chưa xác nhận; xác nhận trùng không nhân đôi dữ liệu; dòng đã thành công được nhận diện và bỏ qua |
| TC-IMPORT-04 | Đối chiếu trước/sau và quay lui đợt nhập | Số liệu đối chiếu khớp nguồn; quay lui theo mã đợt nhập khôi phục trạng thái trước nhập khi chưa phát sinh nghiệp vụ |

## 10. Cổng Chất Lượng Trước Phát Hành

- CI xanh chỉ là bằng chứng cho đúng commit đã kiểm thử: ghi PR, nhánh, head
  commit và run/job trong biên bản phát hành; commit mới sau run xanh cần run
  mới. Run đang xếp hàng/đang chạy hoặc xanh một phần không tính là đạt cổng.
- Phân biệt kiểm tra nhanh theo thay đổi trên PR với kiểm thử đầy đủ trước
  phát hành; biên bản ghi rõ cổng nào đã đạt, cổng nào còn thiếu.
- Kiểm thử tải, diễn tập khôi phục và kiểm thử tương thích app cũ thuộc cổng
  phát hành khi thay đổi chạm phạm vi tương ứng (mục 4, 6, 8); kết quả ghi số
  đo thật, phần chưa kiểm chứng được nêu rõ thay vì bỏ qua lặng lẽ.
- Sau phát hành, kiểm chứng artifact/binary đang chạy, chế độ runtime và
  định tuyến theo [`deployment-and-operations.md`](../06-operations-customers/deployment-and-operations.md)
  mục 3.3; health check tổng hợp không thay thế bằng chứng người dùng thật
  dùng được.

