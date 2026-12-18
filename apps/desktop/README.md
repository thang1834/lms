# Ứng dụng máy tính (Tauri 2) — lát chuẩn bị/spike

Vỏ desktop cho quản trị, vận hành và giảng viên theo
[ADR-0009](../../docs/adr/0009-multi-platform-web-desktop-mobile.md) và
issue #14. Vỏ này bọc chính bản build Vue của `apps/web`, dùng chung
`packages/api-client` (API `/api/v1`) và lớp `platform` ở
`packages/shared`; không nhân bản logic nghiệp vụ.

## Trạng thái thật

- Đã có: cấu trúc `src-tauri/` (crate Rust tối thiểu, lệnh `app_info`),
  `tauri.conf.json`, capability quyền tối thiểu `core:default`, script
  kiểm tra cấu hình `scripts/check_tauri_shell.py` chạy trong CI.
- **Chưa** build/chạy trên Windows/macOS/Linux thật, chưa có icon chính
  thức, chưa ký số (Authenticode/Developer ID + notarization), chưa
  auto-update, chưa thông báo hệ thống/khay hệ thống/in ấn/offline queue,
  chưa lưu token ở kho bảo mật hệ điều hành. CSP trong cấu hình đang để
  `null` cho spike và phải siết trước bản phát hành đầu tiên.
- Định danh gói `vn.lmscenter.desktop` là giả định tạm, chờ chủ dự án
  chốt tên miền/định danh chính thức trước khi ký/phát hành.

## Chạy thử khi có toolchain

Cần Rust stable, thư viện hệ thống của Tauri 2 cho từng hệ điều hành và
Node 22; xem [quy tắc phát hành app](../../docs/06-operations-customers/app-release-rules.md).

```bash
npm --prefix apps/web ci
npm --prefix apps/desktop install
npm --prefix apps/desktop run dev
```

Lệnh dev tự khởi động web ở cổng 3000 (`beforeDevCommand`) rồi mở cửa sổ
Tauri trỏ vào đó; build đóng gói dùng bản tĩnh `nuxt generate` của `apps/web` (bản SSR `nuxt build` không có `index.html` cho vỏ).
