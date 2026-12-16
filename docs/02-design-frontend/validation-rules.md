# Quy Tắc Validation Dùng Chung FE/BE — LMS Center Platform

> Bảng quy tắc kiểm tra dữ liệu dùng chung cho frontend (Nuxt 4/Tauri) và
> backend (Rust/Axum) để hai phía không lệch chuẩn. Nguyên tắc nền:
> `design-principles.md` (không tin dữ liệu từ client),
> `backend-rules.md` mục 7, `ui-design-rules.md` mục 4,
> `api-error-codes.md`. Cập nhật: 16/12/2026.

## 1. Nguyên tắc chung

1. **FE kiểm tra để trải nghiệm, BE kiểm tra để an toàn.** Quy tắc ở FE
   không thay thế kiểm tra ở BE; BE luôn kiểm tra lại toàn bộ.
2. **Ba lớp ở BE:** hình thức ở DTO, nghiệp vụ ở service, ràng buộc ở cơ sở
   dữ liệu. Lỗi hình thức trả `VALIDATION_FAILED` gom mọi lỗi trường trong
   `details.fields`; lỗi nghiệp vụ dùng mã lỗi riêng.
3. **Chuẩn hoá trước khi kiểm tra:** cắt khoảng trắng đầu/cuối, email về chữ
   thường, số điện thoại bỏ khoảng trắng/dấu chấm, Unicode NFC cho tên
   tiếng Việt. Giá trị lưu là giá trị đã chuẩn hoá.
4. **Không tin trường do máy chủ sở hữu:** giá tiền, điểm tổng, trạng thái,
   vai trò, `center_id`, cờ hoàn thành do máy chủ tự tính/suy ra; client gửi
   kèm thì bỏ qua hoặc từ chối theo `api-error-codes.md`.
5. **Thông điệp lỗi tiếng Việt ở FE**, mã lỗi tiếng Anh ổn định ở BE; không
   lộ quy tắc chống gian lận hay dữ liệu của người khác trong lỗi.

## 2. Bảng quy tắc theo loại dữ liệu

| Loại dữ liệu | Quy tắc FE | Quy tắc BE | Mã lỗi |
| --- | --- | --- | --- |
| Email | Định dạng email, tối đa 254 ký tự, gợi ý sửa miền gõ nhầm phổ biến | Chuẩn hoá chữ thường, duy nhất theo phạm vi trung tâm khi là định danh đăng nhập | `VALIDATION_FAILED`, `EMAIL_ALREADY_EXISTS` |
| Số điện thoại VN | Mặt nạ `0901 234 567`, chấp nhận `+84` khi dán | Chuẩn hoá về `0xxxxxxxxx` 10 số, đầu số di động hợp lệ, duy nhất theo phạm vi khi là định danh | `VALIDATION_FAILED`, `PHONE_ALREADY_EXISTS` |
| Mật khẩu | Tối thiểu 8 ký tự, hiện/ẩn, đo độ mạnh khi tạo mới | Argon2id, chặn mật khẩu quá phổ biến, không ghi log; đổi mật khẩu thu hồi phiên cũ theo chính sách | `WEAK_PASSWORD` |
| OTP | 6 số, tự chuyển ô, dán cả mã, đếm ngược gửi lại | Hết hạn ngắn, giới hạn lần thử/gửi lại, so sánh an toàn thời gian | `OTP_INVALID`, `OTP_EXPIRED`, `RATE_LIMITED` |
| Họ tên | 2–100 ký tự, giữ dấu tiếng Việt, không chỉ gồm số/ký tự đặc biệt | Unicode NFC, cắt khoảng trắng thừa, chặn ký tự điều khiển | `VALIDATION_FAILED` |
| Ngày tháng | Hiển thị `dd/MM/yyyy`, chọn lịch, chặn ngày vô lý theo ngữ cảnh | Nhận ISO 8601, lưu UTC/`date` đúng loại, kiểm tra khoảng hợp lệ (ngày sinh không ở tương lai) | `VALIDATION_FAILED` |
| Ngày giờ/buổi học | Chọn ngày + giờ bắt đầu/kết thúc, cảnh báo trùng ngay khi biết | Kết thúc sau bắt đầu, chống trùng phòng/giáo viên/lớp bằng ràng buộc + service | `CLASS_ROOM_CONFLICT`, `TEACHER_SCHEDULE_CONFLICT` |
| Tiền học phí/giá | Định dạng `1.500.000 ₫`, không nhập chữ, không âm | Số nguyên/`numeric`, không float, máy chủ tự tính tổng/giảm giá | `VALIDATION_FAILED`, `DISCOUNT_INVALID` |
| Điểm số | Nhập theo thang, chặn ngoài thang ngay khi nhập | Trong khoảng thang điểm của bài/lớp, công bố điểm là hành động riêng | `SCORE_OUT_OF_RANGE` |
| Phần trăm/tỉ lệ | 0–100, tối đa một chữ số thập phân khi cần | Kiểm tra khoảng và độ chính xác lưu trữ | `VALIDATION_FAILED` |
| Mã học viên/mã lớp | Hiển thị nguyên định dạng, tìm kiếm không phân biệt hoa thường | Duy nhất theo trung tâm, định dạng do hệ thống cấp, không sửa sau khi cấp | `CODE_ALREADY_EXISTS` |
| Văn bản ngắn (tiêu đề) | Giới hạn ký tự theo trường, bộ đếm khi gần chạm | Độ dài tối đa theo schema, chặn ký tự điều khiển, làm sạch khi hiển thị | `VALIDATION_FAILED` |
| Văn bản giàu (rich text) | Thanh công cụ tối giản, giới hạn độ dài, dán từ Word làm sạch | Làm sạch HTML phía máy chủ, danh sách thẻ thuộc tính cho phép, chống XSS | `CONTENT_TOO_LARGE`, `VALIDATION_FAILED` |
| File tải lên | Kiểm tra loại/dung lượng trước khi tải, tiến độ, lỗi từng file | Kiểm tra nội dung thật không chỉ đuôi file, giới hạn dung lượng, quét an toàn, URL ký hết hạn | `FILE_TYPE_NOT_ALLOWED`, `FILE_TOO_LARGE` |
| Ảnh đại diện/chứng chỉ | Xem trước, cắt ảnh, giới hạn dung lượng | Chỉ định dạng ảnh cho phép, tạo bản thu nhỏ, xoá metadata nhạy cảm | `FILE_TYPE_NOT_ALLOWED` |
| URL/liên kết họp | Định dạng URL, gợi ý Meet/Zoom | Chỉ `https`, chặn URL nội bộ/SSRF khi máy chủ phải gọi tới | `VALIDATION_FAILED` |
| Cấu hình thương hiệu website | Color picker cho mã màu, xem trước logo/favicon | Màu `#rgb`/`#rrggbb` chuẩn hoá về `#rrggbb` chữ thường; URL logo/favicon/banner/OG chỉ `https` hoặc đường dẫn gốc `/...`, liên kết mạng xã hội chỉ `https`; `siteTitle` 1–120 ký tự; điện thoại/hotline liên hệ chuẩn hoá `+84` về `0`, nhận máy bàn `02x` và hotline `1900`/`1800`; `seoMeta.keywords` tối đa 20 | `VALIDATION_FAILED` |
| Trạng thái nghiệp vụ | Chỉ hiện hành động hợp lệ theo trạng thái hiện tại | Máy trạng thái ở service, chuyển trạng thái nhảy cóc bị chặn | `INVALID_STATE_TRANSITION` |
| Phân trang/lọc/sắp xếp | Mặc định 20 dòng/trang, chọn 20/50/100, bộ lọc hiển thị chip | `perPage` tối đa 100, trường sắp xếp/lọc theo allowlist | `VALIDATION_FAILED` |
| Tạo hàng loạt Excel | Xem trước, báo lỗi từng dòng/cột, xác nhận mới ghi | Kiểm tra toàn bộ file trước khi ghi, chống trùng trong file và với dữ liệu hiện có, ghi theo transaction | `BULK_IMPORT_VALIDATION_FAILED` |

## 3. Đồng bộ FE/BE khi thay đổi quy tắc

- Thay đổi quy tắc validation phải sửa tài liệu này trước, rồi sửa cả FE và
  BE trong cùng một đợt; siết quy tắc làm app cũ lỗi phải cân nhắc tương
  thích API theo `backend-rules.md`.
- Kiểm thử: mỗi quy tắc có ca kiểm thử biên ở BE và kiểm thử tương tác ở FE
  cho trường chính; ca dữ liệu biên theo `frontend-requirements.md` mục 10.
- Mã lỗi mới phải thêm vào `api-error-codes.md` cùng lúc.
