# Hướng dẫn đóng góp

Cảm ơn bạn quan tâm tới LMS Center Platform. Tài liệu thiết kế nằm trong
[`docs/`](docs/README.md); quy ước giao diện/backend/bảo mật ở
`docs/02-design-frontend/`, `docs/03-backend-data/`, `docs/04-security-privacy/`.

## Trước khi bắt đầu

- Đọc issue liên quan; việc lớn nên mở issue mô tả vấn đề, cách làm và tiêu chí
  hoàn thành trước khi code.
- Không đưa dữ liệu thật của học viên/phụ huynh, bí mật hay khoá truy cập vào
  code, issue, PR hay log. Dữ liệu mẫu phải là dữ liệu hư cấu.
- Lỗ hổng bảo mật: báo riêng theo [SECURITY.md](SECURITY.md), không mở issue công khai.

## Quy ước code

- Định danh code/API/DB và comment code: tiếng Anh chuyên nghiệp.
- Giao diện người dùng và tài liệu: tiếng Việt.
- Backend theo `handler -> service -> repository`, cách ly dữ liệu theo
  `center_id`, kiểm toán (audit) cùng transaction cho thao tác ghi.
- Bảng quản trị mặc định 20 dòng/trang (chọn 20/50/100), đủ trạng thái
  tải/rỗng/lỗi/có dữ liệu.
- Migration mới phải đăng ký trong migrator; không sửa migration đã áp dụng.

## Pull request

- Một PR một việc; mô tả đầy đủ: mục đích, cách làm, thay đổi UI/API,
  test đã chạy, lưu ý/caveat (dùng mẫu PR sẵn có).
- CI phải xanh (docs/backend/frontend/e2e/audit/dependency-review) trước khi gộp;
  `main` được bảo vệ, chỉ gộp qua PR.
- Cập nhật `CHANGELOG.md` và tài liệu liên quan trong cùng PR.
- Issue liên quan gắn nhãn, Project, người phụ trách và milestone.

## Kiểm thử cục bộ

Xem `justfile` và workflow `.github/workflows/ci.yml` để biết lệnh chuẩn
(fmt/clippy/test backend, typecheck/build frontend, kiểm tra liên kết docs).
