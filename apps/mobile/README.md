# Ứng dụng điện thoại (Tauri 2 Mobile) — lát chuẩn bị/spike

Vỏ mobile cho học viên, phụ huynh và giảng viên theo
[ADR-0009](../../docs/adr/0009-multi-platform-web-desktop-mobile.md) và
issue #15. Cùng giao diện Vue của `apps/web`, cùng `packages/api-client`
và lớp `platform` ở `packages/shared`; không nhân bản logic nghiệp vụ.
Phương án dự phòng Capacitor vẫn giữ nguyên nếu spike không đạt tiêu chí
của ADR-0009 mục 7.

## Trạng thái thật

- Đã có: cấu trúc `src-tauri/` dùng chung mẫu với desktop (entry point
  mobile qua `tauri::mobile_entry_point`), `tauri.conf.json`, capability
  quyền tối thiểu, kiểm tra cấu hình trong CI.
- **Chưa** chạy `tauri android init`/`tauri ios init` (chưa có thư mục
  `gen/android`/`gen/apple`), chưa build thiết bị thật/máy ảo, chưa có
  icon, chưa push FCM/APNs, chưa quét QR camera, chưa ghi âm, chưa lưu
  token ở keychain/keystore, chưa khoá sinh trắc học, chưa tài khoản
  store/ký số. Địa chỉ API trên điện thoại phải cấu hình tường minh
  (LAN khi dev, HTTPS khi thật) — `localhost` trên điện thoại là chính
  điện thoại, nên lớp `platform` cố ý không suy mặc định cho mobile.
- Định danh gói `vn.lmscenter.mobile` là giả định tạm, chờ chủ dự án
  chốt trước khi tạo tài khoản nhà phát triển/gửi store.

## Tiêu chí spike còn phải chứng minh

Push notification, camera/QR điểm danh, ghi âm voice note, lưu token an
toàn và build iOS/Android trên CI (iOS cần runner macOS/Xcode) — đúng
danh sách ADR-0009 mục 7. Chưa đạt thì xét vỏ Capacitor, giữ nguyên Vue
và API.
