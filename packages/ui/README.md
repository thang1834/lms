# packages/ui — design system dùng chung (chưa tách)

Theo monorepo đích của [ADR-0009](../../docs/adr/0009-multi-platform-web-desktop-mobile.md),
`packages/ui` sẽ chứa design system dùng chung cho web/desktop/mobile.
Hiện giao diện vẫn nằm trong `apps/web` (Nuxt UI v4 + token trong
`DESIGN.md` ở gốc repo) và hai vỏ Tauri bọc chính bản build đó, nên chưa
có component nào bị nhân bản sang đây. Chỉ tách gói này khi có lát cắt
riêng di chuyển component thật kèm kiểm chứng typecheck/build; không tạo
bản sao giao diện cho desktop/mobile.
