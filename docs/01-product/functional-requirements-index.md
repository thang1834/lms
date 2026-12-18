# Chỉ Mục Truy Vết Yêu Cầu Chức Năng — LMS Center Platform

> Chỉ mục ánh xạ 103 tính năng tới giai đoạn, ưu tiên, nhóm API và loại kiểm
> thử. Chi tiết yêu cầu nằm ở [`requirements.md`](../01-product/requirements.md) (31 phân
> hệ gốc và mục 5 tính năng bổ sung), trạng thái thực thi ở GitHub Project
> #12 và các issue; danh mục endpoint ở
> [`api-specification.md`](../03-backend-data/api-specification.md); yêu cầu phi chức năng ở
> [`nonfunctional-requirements.md`](../05-quality-process/nonfunctional-requirements.md); nguyên
> tắc thiết kế ở [`design-principles.md`](../02-design-frontend/design-principles.md); bảo mật ở
> [`security-rules.md`](../04-security-privacy/security-rules.md) và
> [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md). Tài liệu này không
> sao chép toàn bộ SRS, chỉ phục vụ truy vết và lập kế hoạch kiểm thử.
> Ghi chú: `GĐ9*`/`P0*` là phần thông báo tối thiểu kéo sớm vào MVP.
> Cập nhật: 18/12/2026 (đồng bộ trạng thái triển khai). Danh mục đủ **103 mục**: 31 phân hệ gốc, bổ sung 32–91 (91 = quản trị nền tảng & gói dịch vụ) và 92–103 rút ý tưởng từ hệ thi trực tuyến GEO của chủ dự án, chỉ lấy ý tưởng tính năng, không sao chép mã nguồn. Tính năng 92–103 đã gộp phía máy chủ + web ở PR #177–#188 (94→#177, 95→#178, 97→#179, 96→#180, 98→#181, 99→#182, 100→#183, 101→#184, 102→#185, 103→#186, 93→#187, 92→#188); các lát cắt tiếp theo #189–#203 (trigger/lịch thông báo, cảnh báo sĩ số, phân tích vận hành, sao lưu/DR, hardening, E2E, xuất kiểm toán, validation, hoàn học phí, hoá đơn/công nợ) và docs trạng thái #204 cũng đã gộp. **Chưa deploy**, chưa kiểm chứng đầu-cuối PostgreSQL/trình duyệt/Casso/Tauri thật; khoá máy thật của 92 và giải mã offline của 100 thuộc app Tauri, nhà cung cấp email/Zalo/AI/CAPTCHA–OTP thật chờ chủ dự án chốt (xem mục 10 của [`requirements.md`](requirements.md)).

| # | Tính năng | Giai đoạn | Ưu tiên | Nhóm API liên quan | Loại kiểm thử chính |
| --- | --- | --- | --- | --- | --- |
| 1 | Quản trị hệ thống, người dùng, cấu hình website, RBAC | GĐ1 | P0 | system/admin, auth | Tích hợp, phân quyền |
| 2 | Xếp lớp & lịch học linh hoạt | GĐ3 | P0 | class | Nghiệp vụ, xung đột lịch |
| 3 | Vận hành lớp & chăm sóc học viên | GĐ5 | P1 | coordinator | Nghiệp vụ, UAT |
| 4 | Đánh giá chất lượng giáo viên | GĐ3 | P0 | evaluation | Nghiệp vụ |
| 5 | Tính năng kế thừa Moodle | GĐ4 | P1 | assignment, quiz | Nghiệp vụ |
| 6 | Khóa học online chuyên sâu | GĐ4 | P1 | course_video, assignment | Nghiệp vụ |
| 7 | Tin nhắn & thông báo tự động | GĐ9* | P0* | notification | Tích hợp, job |
| 8 | Video chống tua | GĐ4 | P1 | course_video | Nghiệp vụ, bảo mật nội dung |
| 9 | Hai mô hình khóa học trực tuyến | GĐ4 | P1 | class, course_video | Nghiệp vụ |
| 10 | Mua khóa học trực tuyến | GĐ8 | P1 | billing, discount | Thanh toán, idempotency |
| 11 | Hội đồng giám khảo & chấm đồ án | GĐ7 | P1 | capstone | Nghiệp vụ, phân quyền |
| 12 | Bậc lương & bảng lương giáo viên | GĐ8 | P1 | payroll | Tính toán, đối soát |
| 13 | Giảm giá & mã khuyến mãi | GĐ8 | P1 | discount | Nghiệp vụ, gian lận |
| 14 | Danh mục môn học động | GĐ2 | P0 | subject | CRUD, phân quyền |
| 15 | Bài tập & chấm điểm trong lớp | GĐ4 | P1 | assignment | Nghiệp vụ |
| 16 | Chuẩn CSDL audit fields & soft delete | GĐ1 | P0 | — (nền tảng) | Migration, tích hợp |
| 17 | Cơ sở, phòng học, chống trùng lịch | GĐ2 | P0 | campus | Xung đột lịch/phòng |
| 18 | Dạy bù/học bù | GĐ5 | P1 | makeup | Nghiệp vụ |
| 19 | Khảo thí & ngân hàng câu hỏi | GĐ7 | P1 | quiz | Nghiệp vụ, gian lận thi |
| 20 | Trung tâm điều hành & radar bỏ học | GĐ9 | P1 | analytics | Dữ liệu, hiệu năng |
| 21 | Hợp đồng điện tử & xuất PDF/chứng nhận | GĐ7 | P1 | certificate | File, phân quyền |
| 22 | Sao lưu & khôi phục thảm họa | GĐ9 | P1 | — (vận hành) | Diễn tập khôi phục |
| 23 | Lớp trực tuyến, cockpit, bảng trắng | GĐ6 | P1 | cockpit | Thời gian thực, UAT |
| 24 | AI chấm code & voice note | GĐ4 | P2 | assignment-ai | Tích hợp AI, chi phí |
| 25 | Hộp thư hỏi đáp & điều phối TA | GĐ4 | P1 | inbox | Nghiệp vụ, phân quyền |
| 26 | Sàn dạy thay & lịch rảnh giảng viên | GĐ6 | P1 | substitute | Nghiệp vụ, race |
| 27 | Hồ sơ sư phạm & ngân hàng bài tập mẫu | GĐ6 | P1 | assignment, inbox | Phân quyền dữ liệu nhạy cảm |
| 28 | Vận hành ca học hôm nay & cảnh báo khẩn | GĐ5 | P1 | coordinator | Thời gian thực |
| 29 | Hồ sơ chăm sóc & can thiệp thôi học | GĐ5 | P1 | coordinator, analytics | Nghiệp vụ |
| 30 | Chuyển lớp, bảo lưu, sự cố | GĐ5 | P1 | coordinator | Workflow, phê duyệt |
| 31 | Sổ liên lạc điện tử & cấp phát học liệu | GĐ5 | P1 | coordinator, notification | Nghiệp vụ, thông báo |
| 32 | CRM tuyển sinh & phễu lead | GĐ5 | P1 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 33 | Học phí, công nợ & trả góp | GĐ8 | P1 | billing | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 34 | Hóa đơn điện tử & tích hợp kế toán | GĐ8 | P1 | billing | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 35 | Kênh Zalo OA/SMS/Email | GĐ9* | P0* | notification | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 36 | Import/Export Excel chuẩn hoá | GĐ2 | P0 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 37 | Lịch rảnh, nghỉ phép & chống trùng giáo viên/TA | GĐ3 | P0 | class, substitute | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 38 | Điểm danh QR chống điểm danh hộ | GĐ3 | P1 | attendance | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 39 | Hồ sơ học viên 360° | GĐ5 | P1 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 40 | Bảo mật tài khoản 2FA/phiên/lịch sử | GĐ1 | P0 | auth, system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 41 | Quyền riêng tư & consent phụ huynh | GĐ1 | P1 | auth, system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 42 | Tích hợp Zoom/Meet/Calendar | GĐ6 | P1 | cockpit, class | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 43 | Thư viện tài liệu có phiên bản | GĐ4 | P1 | assignment | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 44 | Chống gian lận học tập & phúc khảo | GĐ7 | P2 | quiz, assignment | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 45 | Khảo sát hài lòng & NPS | GĐ9 | P2 | analytics | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 46 | Việc làm & cựu học viên | GĐ9 | P2 | certificate | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 47 | Quản lý thiết bị & phòng lab | GĐ2 | P2 | campus | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 48 | Báo cáo quản trị & lợi nhuận theo lớp | GĐ9 | P1 | analytics | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 49 | API/Webhook công khai | GĐ9 | P2 | — (tích hợp) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 50 | Đa trung tâm/đa thương hiệu | Tổng thể | P2 | — (kiến trúc) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 51 | Trợ lý AI vận hành & chăm sóc | GĐ9 | P2 | analytics, coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 52 | Workflow phê duyệt dùng chung | GĐ1 | P1 | coordinator, payroll | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 53 | Cấu hình quy tắc nghiệp vụ | GĐ1 | P1 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 54 | Công việc nội bộ & SLA | GĐ5 | P1 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 55 | Chấm công & KPI nhân sự | GĐ8 | P1 | attendance, payroll | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 56 | Tuyển dụng & đào tạo giáo viên | GĐ9 | P2 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 57 | Lộ trình học cá nhân hóa | GĐ4 | P2 | assignment, quiz | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 58 | Cộng đồng học viên & sự kiện | GĐ4 | P2 | inbox | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 59 | Bán lẻ & kho | GĐ8 | P2 | billing | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 60 | Thẻ học viên & kiểm soát ra vào | GĐ3 | P2 | attendance | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 61 | Tìm kiếm toàn cục & thao tác nhanh | GĐ1 | P1 | — (nền tảng) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 62 | AI tutor theo giáo trình | GĐ4 | P2 | assignment-ai | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 63 | Chấm nói/AI review dự án | GĐ4 | P2 | assignment-ai | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 64 | Xếp lịch tự động tối ưu | GĐ3 | P2 | class, campus | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 65 | Ghép giáo viên với lớp | GĐ3 | P2 | class, substitute | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 66 | Dự báo vận hành | GĐ9 | P2 | analytics | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 67 | Chống chia sẻ tài khoản & watermark | GĐ4 | P2 | auth, course_video | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 68 | Referral & điểm thưởng | GĐ8 | P2 | billing, discount | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 69 | Chatbot tư vấn tuyển sinh | GĐ5 | P2 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 70 | Trang đích & mẫu biểu tự dựng | GĐ9 | P2 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 71 | Hồ sơ năng lực số | GĐ7 | P2 | certificate | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 72 | In ấn hàng loạt | GĐ9 | P2 | certificate | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 73 | Tổng đài & ghi âm tư vấn | GĐ5 | P2 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 74 | Lịch hẹn tư vấn/học thử | GĐ5 | P2 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 75 | Quét OCR giấy tờ | GĐ2 | P2 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 76 | Bản đồ cơ sở & chỉ đường | GĐ2 | P2 | campus | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 77 | Xe đưa đón/bán trú/y tế | GĐ9 | P2 | coordinator | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 78 | Ký số/hồ sơ pháp lý/báo cáo cơ quan | GĐ9 | P2 | certificate | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 79 | Nhượng quyền & white-label | Tổng thể | P2 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 80 | Offline/PWA, đa ngôn ngữ, trợ năng | Tổng thể | P2 | — (nền tảng) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 81 | Vận hành sản phẩm feature flag/A/B/status | GĐ9 | P2 | — (vận hành) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 82 | Hiệu năng & kiểm thử tải | GĐ1 | P1 | — (NFR) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 83 | Quan trắc log/metric/tracing | GĐ1 | P1 | — (NFR) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 84 | Kiểm thử bảo mật & diễn tập khôi phục | GĐ9 | P1 | — (NFR) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 85 | Di trú dữ liệu & đối chiếu | GĐ2 | P1 | system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 86 | Đào tạo người dùng & hỗ trợ | GĐ9 | P1 | — (vận hành) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 87 | Quản lý phát hành & quay lui | GĐ9 | P1 | — (vận hành) | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 88 | Đo lường sản phẩm | GĐ9 | P1 | analytics | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 89 | Quản trị chi phí vận hành | GĐ9 | P1 | analytics | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 90 | Quản lý tài khoản học viên & tạo hàng loạt theo lớp | GĐ2 | P0 | auth, system/admin | Nghiệp vụ, phân quyền, UAT theo vai trò |
| 91 | Quản trị nền tảng & gói dịch vụ cho công ty chủ quản | GĐ1 | P0 | platform | Cách ly tenant, giới hạn gói |
| 92 | Ứng dụng thi an toàn trên desktop (khoá ứng dụng/chụp màn hình/clipboard, kiểm tra trước giờ thi) | Desktop/GĐ9 | P1 | exam-client, quiz | Chống gian lận, UAT phòng máy |
| 93 | Giám sát phòng thi thời gian thực (tạm dừng/giao lại/buộc nộp lượt thi) | GĐ9 | P1 | quiz, realtime | Thời gian thực, phân quyền |
| 94 | Ma trận đề thi theo chương/chủ đề/mức độ & mẫu ma trận tái dùng | GĐ7 bổ sung | P1 | quiz | Nghiệp vụ sinh đề |
| 95 | Thư mục, nhãn & chia sẻ ngân hàng câu hỏi/đề thi | GĐ7 bổ sung | P1 | quiz | Phân quyền chia sẻ |
| 96 | Nhóm giáo viên & lớp dùng chung (mời, yêu cầu tham gia, quyền trong lớp) | GĐ9 | P1 | teacher-group, class | Phân quyền, workflow |
| 97 | Thùng rác & khôi phục dữ liệu đã xoá mềm | GĐ9 | P1 | system/admin | Nghiệp vụ, kiểm toán |
| 98 | Thông báo thời gian thực trong ứng dụng (WebSocket) | GĐ9 | P1 | notification, realtime | Thời gian thực, tải |
| 99 | Gói luyện thi trả phí theo lượt/thời hạn | GĐ8 bổ sung | P2 | billing, quiz | Nghiệp vụ, thanh toán |
| 100 | In đề giấy & gói đề offline mã hoá cho phòng máy không mạng | Desktop/GĐ9 | P1 | quiz, exam-client | Đồng bộ, chống lộ đề |
| 101 | Kích hoạt thiết bị & ép phiên bản tối thiểu desktop/mobile | Desktop/Mobile | P1 | device, auth | Bảo mật phiên, phát hành |
| 102 | CAPTCHA & xác minh OTP khi đăng ký/vào thi | GĐ9 | P1 | auth | Chống lạm dụng |
| 103 | Phân tích câu hỏi sau thi (độ khó thực tế, độ phân biệt, thống kê đề) | GĐ9 | P1 | quiz, analytics | Nghiệp vụ, số liệu |

## Cách dùng chỉ mục

- Lập kế hoạch giai đoạn: lọc theo cột Giai đoạn và Ưu tiên; MVP là P0 thuộc
  GĐ0–GĐ3 cộng thông báo tối thiểu.
- Lập kế hoạch kiểm thử: mỗi tính năng tối thiểu có kiểm thử nghiệp vụ,
  phân quyền theo phạm vi và UAT theo vai trò; tính năng tiền/lịch/thi có
  thêm kiểm thử race, idempotency và gian lận theo
  [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md).
- Khi thêm/đổi tính năng: cập nhật đồng thời SRS hoặc issue tính năng,
  Project #12, chỉ mục này và danh mục API nếu có endpoint mới.
