# @lms/shared — logic dùng chung ba bề mặt

Lớp abstraction `platform` theo [ADR-0009](../../docs/adr/0009-multi-platform-web-desktop-mobile.md):
nhận diện bề mặt đang chạy (web / desktop Tauri / mobile Tauri), khả năng
native đã nối thật, hợp đồng lưu refresh token và cách suy địa chỉ API theo
bề mặt. Giao diện Vue dùng chung cho cả ba vỏ; khác biệt nền tảng chỉ đi qua
gói này, không rải điều kiện Tauri khắp UI.

Trạng thái spike (issue #14/#15): mới có nhận diện + hợp đồng; chưa nối
plugin native nào nên mọi khả năng native đều báo `false`. Token desktop/
mobile sau này lưu ở kho bảo mật hệ điều hành (keychain/keystore), tuyệt đối
không `localStorage`; bản spike chỉ giữ trong bộ nhớ.

Xem thêm: [quy tắc phát hành app](../../docs/06-operations-customers/app-release-rules.md).
