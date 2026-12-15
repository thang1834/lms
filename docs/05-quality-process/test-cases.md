# Test Case Cốt Lõi

Kế hoạch tổng thể ở `test-plan.md`; tài liệu này liệt kê ca kiểm thử sống
còn phải có trước MVP, mỗi ca ghi điều kiện đầu, bước, kết quả mong đợi khi
triển khai issue tương ứng.

| Nhóm | Ca kiểm thử bắt buộc |
| --- | --- |
| Xác thực | Đăng ký/OTP, đăng nhập, refresh rotation, giới hạn phiên mobile 1/tablet 1/PC 1, thu hồi phiên |
| Phân quyền | 8 vai trò + TA, cách ly tenant/center_id, IDOR lớp/học viên khác |
| Ghi danh/lịch | Trùng phòng/giáo viên/lớp, lớp đầy, chuyển lớp, bảo lưu 2 lần/3 tháng |
| Điểm danh | QR, điểm danh thay bởi TA, đồng thời nhiều lớp, mất mạng đồng bộ lại |
| Học tập | Nộp bài đúng/hết hạn, chấm điểm, công bố điểm, file sai định dạng |
| Tài chính | VietQR/Casso webhook trùng/muộn/sai tiền, hoàn tiền phê duyệt hai người, công nợ |
| Gói dịch vụ | Vượt giới hạn học viên/dung lượng, hết dùng thử, gia hạn, khoá tenant |
| Dữ liệu | Tạo hàng loạt Excel lỗi từng dòng, xuất dữ liệu theo quyền, xoá dữ liệu trẻ em theo chính sách |
