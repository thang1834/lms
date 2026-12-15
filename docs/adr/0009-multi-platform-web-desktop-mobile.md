# ADR-0009: Ba bề mặt Web, Desktop và Mobile dùng chung codebase Vue

## Status
**Accepted** (2026-12-15)

## Context
Người dùng của hệ thống làm việc trên ba loại thiết bị khác nhau: quản trị, vận hành lớp và giảng viên ngồi máy tính cả ngày; học viên và phụ huynh chủ yếu dùng điện thoại; trang giới thiệu khoá học và xác minh chứng chỉ cần web công khai có SEO. Nếu chỉ làm web, các nhu cầu native như push notification, quét QR điểm danh, ghi âm voice note, thông báo hệ thống khi giảng viên đi muộn, in báo cáo và làm việc khi mất mạng tạm thời sẽ bị hạn chế. Ngược lại, viết ba ứng dụng riêng bằng ba công nghệ khác nhau nhân ba chi phí phát triển và bảo trì cho cùng một nghiệp vụ.

Frontend đã chốt Nuxt 4 + Nuxt UI v4 (ADR-0006, ADR-0007) và backend đã chốt Rust (ADR-0008), nên lựa chọn tự nhiên là bọc cùng giao diện Vue trong vỏ native dùng lõi Rust.

## Decision
Hệ thống phát triển đủ **ba bề mặt** trên một backend API và một codebase giao diện Vue:

1. **Web:** Nuxt 4 + Nuxt UI v4; SSR/SSG cho trang công khai (`/`, `/courses/**`, `/verify/**`), SPA cho dashboard nội bộ. Đây là bề mặt chính, ra mắt trước trong MVP.
2. **Desktop app:** Tauri 2 cho Windows/macOS/Linux, ưu tiên các cổng `SUPER_ADMIN`, `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`, `TEACHER`. Tính năng native gồm thông báo hệ thống, khay hệ thống, deep link, in báo cáo/chứng chỉ/phiếu lương, hàng đợi offline cho điểm danh, auto-update có ký số.
3. **Mobile app:** Tauri 2 Mobile cho iOS/Android, ưu tiên `STUDENT`, `PARENT`, `TEACHER`, `TA`. Tính năng native gồm push notification FCM/APNs, camera quét QR điểm danh, ghi âm voice note, cache offline, mở khoá sinh trắc học ở giai đoạn sau.
4. **Monorepo dùng chung:** `backend/` (Rust), `apps/web|desktop|mobile`, `packages/ui` (design system), `packages/api-client` (sinh tự động từ OpenAPI), `packages/shared` (logic/validation dùng chung). Tính năng đặc thù nền tảng đi qua một lớp abstraction `platform`, không rải điều kiện nền tảng khắp giao diện.
5. **Bảo mật phiên đăng nhập:** token trên desktop/mobile lưu ở kho bảo mật của hệ điều hành (keychain/keystore), không lưu localStorage; refresh token rotation và thu hồi theo thiết bị.
6. **Tương thích API:** backend version hoá `/api/v1` và giữ tương thích ngược cho phiên bản app cũ chưa cập nhật; cơ chế cập nhật bắt buộc khi thay đổi không tương thích.
7. **Spike mobile và phương án dự phòng:** ở giai đoạn đầu phải spike Tauri 2 Mobile với tiêu chí push notification, camera/QR, ghi âm, lưu token an toàn và build iOS/Android trên CI (iOS cần runner macOS/Xcode). Nếu spike không đạt, chuyển vỏ mobile sang **Capacitor** mà vẫn giữ nguyên giao diện Vue và API. Flutter/React Native bị loại vì phải viết lại toàn bộ giao diện bằng ngôn ngữ khác.

Thứ tự ra mắt: web (MVP) → desktop → mobile. Kiến trúc và API thiết kế cho cả ba ngay từ đầu để không phải viết lại, nhưng không chờ đủ ba app mới phát hành MVP.

## Consequences

### Thuận lợi
- Một giao diện Vue, một API client, một design system cho ba bề mặt; sửa nghiệp vụ một nơi, cả ba cùng hưởng.
- Tauri dùng lõi Rust cùng ngôn ngữ backend, binary nhẹ hơn Electron, ít RAM.
- Trải nghiệm native thật cho vận hành (desktop) và học viên/phụ huynh (mobile) mà không nhân ba đội phát triển.

### Đánh đổi và biện pháp khắc phục
- Tauri 2 Mobile còn trẻ hơn Capacitor/Flutter về plugin và quy trình phát hành store; khắc phục bằng spike có tiêu chí rõ ràng và phương án dự phòng Capacitor đã định trước.
- Build iOS cần macOS/Xcode trên CI và tài khoản nhà phát triển Apple/Google; đưa vào kế hoạch giai đoạn phát hành, không để tới cuối mới phát hiện.
- Ba bề mặt làm tăng ma trận kiểm thử; khắc phục bằng logic dùng chung trong `packages/`, kiểm thử tự động cho luồng chính và chỉ kiểm thử tay phần native đặc thù.
