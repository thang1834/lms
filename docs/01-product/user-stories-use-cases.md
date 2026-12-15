# User Story & Use Case

Định dạng: Là <vai trò>, tôi muốn <nhu cầu>, để <giá trị>. Mỗi use case có
luồng chính, luồng phụ, ngoại lệ và tiêu chí nghiệm thu; chi tiết tính năng
ở `functional-requirements-index.md`, luồng màn hình ở `user-flows.md`.

| Vai trò | User story cốt lõi | Ngoại lệ chính |
| --- | --- | --- |
| Quản lý trung tâm | Xem doanh thu, công nợ, lớp/lịch để điều hành | Dữ liệu chưa đồng bộ, quyền theo cơ sở |
| Giáo vụ | Ghi danh, xếp lớp/lịch, chuyển lớp/bảo lưu | Trùng phòng/giáo viên, lớp đầy |
| Giáo viên | Điểm danh, chấm bài, nhận xét học viên | Mất mạng, điểm danh thay bởi TA |
| TA | Điểm danh thay, chấm bài, xem điểm lớp phụ trách | Ngoài phạm vi lớp được gán |
| Học viên | Xem lịch, bài tập, điểm, nộp bài | Hết hạn nộp, file sai định dạng |
| Phụ huynh | Xem lịch/điểm/học phí của con, nhận thông báo Zalo | Nhiều con, đổi số điện thoại |
| Kế toán | Thu học phí VietQR, đối soát Casso, hoàn tiền | Webhook trùng/muộn, sai số tiền |
| Công ty chủ quản | Quản lý tenant, gói dịch vụ, giới hạn, gia hạn | Tenant quá hạn, vượt giới hạn gói |
