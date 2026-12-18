# Requirement Frontend Chi Tiết — LMS Center Platform

> Bộ requirement giao diện chi tiết tới từng component cho web Nuxt 4, desktop
> Tauri 2 và mobile Tauri 2. Quy tắc áp dụng chung nằm ở
> [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md); design tokens ở
> [`../DESIGN.md`](../../DESIGN.md); quyết định nền tảng ở ADR-0006/0007/0009.
> Cập nhật: 16/12/2026. Quy tắc backend tương ứng ở [`backend-rules.md`](../03-backend-data/backend-rules.md); danh mục API 410 hàng endpoint (406 method+path duy nhất) ở [`api-specification.md`](../03-backend-data/api-specification.md). Trạng thái: áp dụng từ khi bắt đầu code giao diện.

## 1. Cách đọc tài liệu này

Mỗi component được đặc tả bằng bốn cột: **Props chính** (định danh tiếng Anh),
**Variant/State**, và **Hành vi & nghiệm thu**. Một component chỉ được coi là
hoàn thành khi đủ: Storybook với mọi variant/state chính, kiểm thử tương tác
cơ bản, đạt accessibility mục 11, hiển thị đúng sáng/tối và các điểm ngắt
responsive mục 12.

## 2. Nền tảng thiết kế

- Design tokens duy nhất từ `DESIGN.md`: màu, typography, spacing, bo góc,
  bóng, z-index, thời lượng chuyển động. Cấm hard-code giá trị trong component.
- Sáng/tối ngay từ đầu; màu thương hiệu tuỳ biến chỉ thay token primary và
  vẫn đạt tương phản WCAG 2.1 AA.
- Một bộ icon duy nhất (Lucide qua Nuxt UI); kích thước chuẩn 16/20/24px.
- Component dùng chung nằm trong `packages/ui`; component nghiệp vụ LMS nằm
  trong gói tính năng tương ứng, không đưa nghiệp vụ vào component nền tảng.
- Tên component/props/event tiếng Anh dạng PascalCase/camelCase; chuỗi hiển
  thị qua i18n `vi` mặc định, sẵn sàng `en`.
- Mọi component có đủ trạng thái: mặc định, hover, focus, active, disabled,
  loading, lỗi, rỗng (nếu áp dụng); hành vi khi không có quyền: ẩn hoặc
  disable kèm lý do theo ui-design-rules.md mục 2.

## 3. Bố cục & điều hướng

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| AppShell | `role, theme, sidebarCollapsed` | web/desktop/mobile | Khung chung 3 nền tảng; giữ trạng thái thu gọn sidebar; vùng nội dung cuộn độc lập |
| Sidebar | `items, activeKey, collapsed, badges` | mở rộng/thu gọn | Menu theo quyền, ẩn mục không có quyền; badge số lượng; điều hướng bàn phím |
| Header | `title, actions, user` | — | Chứa tìm kiếm toàn cục, thông báo, menu tài khoản; cố định trên cùng |
| Breadcrumb | `items` | — | Trang sâu hơn 2 cấp; giữ bộ lọc khi quay lại danh sách |
| Tabs | `items, modelValue, lazy` | ngang/dọc | Chuyển tab không tải lại trang; tab nặng tải lười; nhớ tab trên URL khi cần |
| BottomNavigation | `items, activeKey` | mobile | Tối đa 5 mục chính theo vai trò; vùng chạm 44pt; tôn trọng safe area |
| PageHeader | `title, description, actions` | — | Tối đa một nút primary; tiêu đề + mô tả một dòng |
| CommandPalette | `open, sources` | Ctrl/Cmd+K | Tìm học viên/lớp/mã; nhóm kết quả; điều hướng phím mũi tên + Enter |
| UserMenu / RoleSwitcher | `user, roles, activeRole` | — | Chuyển vai trò tường minh; hiển thị vai trò hiện tại bằng badge màu |
| NotificationBell | `unreadCount, items` | — | Badge chưa đọc; danh sách rút gọn; đánh dấu đã đọc; đi tới chi tiết |

## 4. Hành động

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| Button | `variant, size, loading, disabled, icon, block` | primary/secondary/ghost/danger; sm/md/lg | Một primary mỗi màn hình; loading khoá bấm trùng; focus rõ; vùng chạm mobile 44pt |
| IconButton | `icon, label, variant, size` | — | Bắt buộc aria-label + tooltip; chỉ cho hành động phổ biến |
| ButtonGroup | `items, modelValue` | đơn/chọn một | Nhóm hành động liên quan; trạng thái chọn rõ bằng màu + chữ |
| DropdownMenu | `items, align` | — | Mục nguy hiểm màu danger và tách nhóm; đóng bằng Esc; điều hướng bàn phím |
| Link | `to, external` | — | Link ngoài mở tab mới kèm biểu tượng; không dùng link thay nút hành động |
| FloatingActionButton | `icon, label` | mobile | Hành động chính của màn hình mobile; không che nội dung cuối danh sách |

## 5. Biểu mẫu

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| FormField | `label, required, hint, error` | — | Nhãn trên ô nhập; lỗi dưới trường; dấu * cho bắt buộc |
| Input | `modelValue, type, placeholder, clearable` | mặc định/lỗi/disabled/readonly | Kiểm tra on blur + on submit; chống tự điền sai ngữ cảnh |
| Textarea | `rows, maxLength, counter` | — | Bộ đếm ký tự khi có giới hạn; tự giãn chiều cao trong giới hạn |
| Select / MultiSelect | `options, searchable, clearable` | đơn/nhiều | Tìm kiếm khi >10 lựa chọn; hiển thị chip cho chọn nhiều; tải lựa chọn từ máy chủ khi lớn |
| Combobox / Autocomplete | `options, query, debounce` | — | Gợi ý sau 300ms; chống gọi API thừa; chọn bằng bàn phím |
| Checkbox / Radio / Switch | `modelValue, label, disabled` | — | Nhãn bấm được; Switch chỉ cho bật/tắt có hiệu lực ngay hoặc rõ ràng khi lưu |
| DatePicker / DateRangePicker | `modelValue, min, max, presets` | ngày/khoảng | Định dạng dd/MM/yyyy; preset Hôm nay/Tuần này/Tháng này; chặn ngày không hợp lệ |
| TimePicker | `modelValue, step, min, max` | — | Bước 5/15 phút theo nghiệp vụ; hiển thị 24 giờ |
| NumberInput / CurrencyInput | `min, max, step, precision` | — | Định dạng nghìn Việt Nam; gửi API dạng số; chặn nhập chữ |
| PhoneInput | `modelValue, countryCode` | — | Mặt nạ 0901 234 567; kiểm tra độ dài số Việt Nam |
| FileUpload / AvatarUpload | `accept, maxSize, multiple` | kéo-thả/bấm chọn | Báo lỗi loại/dung lượng từng file; tiến độ tải; xem trước ảnh |
| OTPInput | `length, modelValue` | — | Tự chuyển ô, dán cả mã; đếm ngược gửi lại; lỗi rõ khi sai mã |
| PasswordInput | `strength, showToggle` | — | Hiện/ẩn mật khẩu; đo độ mạnh khi tạo mới; không tự điền mật khẩu cũ |
| SearchInput | `modelValue, debounce, clearable` | — | Debounce 300ms; nút xoá nhanh; giữ từ khoá trên URL ở trang danh sách |

## 6. Hiển thị dữ liệu

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| Table | `loading, sticky, rowActions, rowSelection, sorting, columnVisibility, filters, pagination, dragAndDrop` | tuỳ chọn: rowHover, columnSpan, columnPinning, rowPinning | Theo mục 3 của ui-design-rules.md; mặc định 20 dòng/trang |
| Card / StatCard | `title, value, delta, icon, trend` | — | Số liệu định dạng Việt Nam; delta kèm hướng tăng/giảm bằng biểu tượng + chữ |
| Badge / Tag / Chip | `color, variant, removable` | trạng thái/lọc | Màu kèm chữ; chip bộ lọc xoá được từng cái |
| Avatar / AvatarGroup | `src, name, size, max` | ảnh/chữ cái đầu | Thiếu ảnh hiển thị chữ cái đầu; nhóm avatar có số còn lại +n |
| ProgressBar / ProgressRing | `value, max, color, label` | — | Hiển thị phần trăm bằng chữ; màu theo ngưỡng kèm nhãn |
| Timeline | `items, orientation` | dọc/ngang | Mốc thời gian rõ ngày giờ; sự kiện quan trọng có biểu tượng + màu |
| Calendar / ScheduleGrid | `events, view, range` | ngày/tuần/tháng | Lịch học theo lớp/phòng/giáo viên; xung đột hiển thị cảnh báo; bấm buổi mở chi tiết |
| KanbanBoard | `columns, cards, dragAndDrop` | — | Kéo-thả đổi trạng thái có xác nhận khi nghiệp vụ yêu cầu; đếm thẻ mỗi cột |
| TreeView | `nodes, expandedKeys, selectable` | — | Cây môn học/chương trình; mở rộng/thu gọn; chọn nút lá |
| DescriptionList | `items, columns` | — | Cặp nhãn-giá trị cho hồ sơ chi tiết; giá trị trống hiển thị dấu gạch |
| EmptyState | `icon, title, description, action` | chưa có dữ liệu/lọc không khớp | Phân biệt hai loại rỗng; có hành động gợi ý |
| Chart | `type, data, options` | cột/đường/tròn/heatmap/radar | Màu theo token; có bảng số liệu thay thế; tooltip định dạng Việt Nam |

## 7. Phản hồi & lớp phủ

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| Alert | `color, title, description, actions, closable` | info/success/warning/danger | Theo mục 14.2 ui-design-rules.md |
| Toast | `color, title, description, duration, undo` | — | Theo mục 14.8; tối đa 3 cùng lúc; live region |
| Modal / ConfirmDialog | `open, title, size, persistent` | xác nhận/tác vụ ngắn | Theo mục 14.7; quản lý focus; nút chính ghi rõ hành động |
| Drawer | `open, side, size` | chi tiết/biểu mẫu dài | Giữ ngữ cảnh danh sách phía sau; đóng bằng Esc/nút đóng |
| Popover / Tooltip | `content, placement, trigger` | hover/bấm | Tooltip không chứa hành động; popover đóng khi bấm ngoài/Esc |
| Skeleton / Spinner / Progress | `shape, value` | — | Theo mục 14.5; spinner chỉ cho chờ ngắn tại chỗ |
| ErrorPage | `status, title, description, actions` | 403/404/500 | Theo mục 14.1; hành động thoát rõ ràng |
| Banner | `color, message, action, closable` | bảo trì/sự cố | Trên cùng app shell; không che nội dung chính |

## 8. Nội dung & học tập

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| RichTextEditor | `modelValue, toolbar, maxLength, autosave` | Tiptap | Theo mục 14.9; làm sạch HTML; trạng thái lưu rõ |
| CodeEditor | `language, theme, readOnly, minimap` | Monaco | Tải lười; theme đồng bộ sáng/tối; font mono |
| VideoPlayer | `src, startAt, antiSeek, heartbeat` | — | Chống tua theo quy định khóa học; nhớ vị trí xem; phụ đề khi có |
| AudioRecorder / AudioPlayer | `maxDuration, src` | voice note | Xin quyền micro rõ ràng; nghe lại trước khi gửi; hiển thị thời lượng |
| Whiteboard | `sessionId` (component `SessionWhiteboard` trong cockpit) | — | Đã triển khai GĐ6: Canvas thuần vẽ tay (bút/màu/độ dày/tẩy/hoàn tác), tự lưu debounce 3 giây, học viên xem chỉ đọc qua polling 10 giây; xuất PDF và realtime WebSocket là lát cắt sau |
| PdfViewer | `src, page, zoom` | — | Điều hướng trang, phóng to, tải xuống theo quyền |
| ImageGallery | `images, index` | — | Xem phóng to, vuốt mobile, alt text bắt buộc |
| MarkdownRenderer | `content` | — | Làm sạch HTML; bảng/code hiển thị đúng; link ngoài mở tab mới |
| QuizPlayer | `questions, timeLimit, autosave` | — | Đếm ngược rõ; tự lưu đáp án; cảnh báo rời trang khi đang làm bài |
| PollWidget | `question, options, results` | — | Bình chọn một chạm; kết quả thời gian thực cho giảng viên |
| CountdownTimer | `deadline, format` | — | Cảnh báo khi sắp hết hạn bằng màu + chữ; không chỉ dựa màu |

## 9. Component nghiệp vụ LMS

| Component | Props chính | Variant / State | Hành vi & nghiệm thu |
| --- | --- | --- | --- |
| StudentCard | `student, status, actions` | — | Ảnh, họ tên, mã học viên, lớp, trạng thái học phí/chuyên cần |
| ClassCard / SessionCard | `class/session, status` | — | Lịch, phòng, giáo viên, hình thức offline/online/hybrid bằng badge |
| AttendanceGrid | `students, statuses, bulkActions` | điểm danh nhanh | Chạm đổi trạng thái có mặt/vắng/trễ; chọn hàng loạt; lưu theo lô |
| GradeInput | `value, maxScore, rubric` | — | Nhập điểm nhanh bằng bàn phím; chặn ngoài thang điểm; ghi chú kèm |
| TuitionStatusBadge | `status, amount, dueDate` | đã đóng/còn nợ/quá hạn | Màu + chữ + hạn đóng; không chỉ màu |
| PaymentQrCard | `amount, qrPayload, expiresAt, status` | VietQR | Mã QR rõ, đếm ngược hết hạn, trạng thái chờ/đã thanh toán tự cập nhật |
| CertificateCard | `certificate, verifyUrl` | — | Mã xác thực, QR kiểm chứng, tải PDF theo quyền |
| TeacherSchedule | `teacher, range, conflicts` | — | Lịch dạy + lịch rảnh; xung đột nổi bật; đề xuất dạy thay |
| CareLogTimeline | `logs, student` | — | Nhật ký chăm sóc theo thời gian; thêm ghi chú nhanh |
| ChurnRiskBadge | `score, level, reasons` | thấp/trung bình/cao | Điểm nguy cơ kèm lý do chính, không chỉ con số |
| EnrollmentStepper | `steps, currentStep` | ghi danh/thanh toán/kích hoạt | Bước hiện tại rõ; quay lại bước trước không mất dữ liệu |
| BulkImportWizard | `templateUrl, result` | Excel | Tải mẫu, xem trước, báo lỗi từng dòng, xác nhận mới ghi |

## 10. Trạng thái, quyền và dữ liệu biên

- Mọi màn hình dữ liệu đủ bốn trạng thái tải/rỗng/lỗi/có dữ liệu theo
  ui-design-rules.md mục 7.
- Kiểm tra dữ liệu biên khi nghiệm thu: tên tiếng Việt dài có dấu, số tiền
  lớn, danh sách rỗng, danh sách hàng nghìn bản ghi, ảnh thiếu/hỏng, mất mạng
  giữa chừng, phiên đăng nhập hết hạn.
- Hành động ghi dữ liệu phải chống gửi trùng, hiển thị kết quả và hoàn tác
  được khi nghiệp vụ cho phép.

## 11. Accessibility

- WCAG 2.1 AA: tương phản, focus nhìn thấy, điều hướng bàn phím đầy đủ,
  nhãn truy cập cho icon/nút, live region cho toast và thông báo động.
- Tôn trọng giảm chuyển động; không dùng màu làm tín hiệu duy nhất.
- Kiểm tra bằng trình đọc màn hình cho luồng chính: đăng nhập, điểm danh,
  nộp bài, thanh toán.

## 12. Responsive & nền tảng

- Điểm ngắt kiểm tra: 360px, 768px, 1280px, 1920px. Mobile vùng chạm tối
  thiểu 44×44pt, bottom navigation, bảng chuyển thẻ.
- Desktop: phím tắt, menu ngữ cảnh, cửa sổ tối thiểu không vỡ bố cục.
- In ấn A4 có stylesheet riêng cho chứng chỉ, phiếu điểm, danh sách lớp.

## 13. Hiệu năng & chất lượng FE

- Tải lười component nặng (Monaco, biểu đồ, bảng trắng); chia bundle theo
  trang; ảnh đúng kích thước hiển thị và lazy ngoài màn hình đầu.
- Mục tiêu LCP dashboard < 2,5s trên 4G; danh sách lớn phân trang phía máy chủ.
- Storybook bắt buộc cho component mới/sửa variant; kiểm thử component cho
  hành vi chính; ảnh chụp regression cho màn hình quan trọng.
- PR giao diện đính kèm ảnh chụp sáng/tối và mobile/desktop khi thay đổi đáng kể.

## 14. Bổ sung rà soát 16/12/2026 — nghiệm thu accessibility, responsive, trạng thái, hiệu năng, tương thích và kiểm thử

Mục này bổ sung tiêu chí nghiệm thu còn thiếu/thiếu chi tiết ở mục 10–13;
quy tắc thiết kế tương ứng nằm ở `ui-design-rules.md` mục 15. Một component/
màn hình chỉ đạt nghiệm thu khi thỏa các tiêu chí áp dụng dưới đây, ngoài
tiêu chí đã nêu ở mục 1.

### 14.1 Accessibility — tiêu chí nghiệm thu

- Đạt WCAG 2.1 AA và các tiêu chí WCAG 2.2 AA đã nêu ở ui-design-rules mục
  15.1; tương phản chữ thường tối thiểu 4.5:1, chữ lớn/biểu tượng 3:1, kiểm
  tra riêng sáng/tối và khi trung tâm đổi màu thương hiệu.
- Điều hướng bàn phím trọn luồng: thứ tự Tab theo thị giác, vòng tiêu điểm
  nhìn thấy và không bị thanh dính/banner che, Esc đóng lớp phủ, modal giữ
  và trả tiêu điểm đúng, kéo-thả có nút thay thế, skip link trên web/desktop.
- Trình đọc màn hình: tiêu đề/landmark đúng cấp, nhãn truy cập cho mọi nút
  icon, lỗi biểu mẫu gắn `aria-describedby`/`aria-invalid`, toast và cập
  nhật động qua live region không giật tiêu điểm, biểu đồ có bảng/mô tả
  thay thế, video có phụ đề khi có bản ghi.
- Phóng to 200%, tăng cỡ chữ hệ điều hành và `prefers-reduced-motion` không
  làm mất nội dung/hành động; trạng thái không truyền đạt chỉ bằng màu.
- Xác thực thân thiện: dán được mật khẩu/OTP, tương thích trình quản lý mật
  khẩu, cảnh báo trước khi phiên/bài kiểm tra hết hạn.

### 14.2 Responsive và điểm ngắt — tiêu chí nghiệm thu

- Kiểm tra tối thiểu 360px, 768px (dọc/ngang), 1280px, 1920px và co giãn
  liên tục giữa các mốc theo bảng ui-design-rules mục 15.2; không cuộn ngang
  toàn trang, không cắt chữ/nút, nội dung desktop lớn có chiều rộng tối đa.
- Vùng chạm tối thiểu 44×44pt, khoảng cách chống chạm nhầm, safe area
  iOS/Android, bàn phím ảo không che trường/nút gửi, xoay màn hình và đổi
  kích thước cửa sổ không mất dữ liệu đang nhập.
- Bảng dữ liệu chuyển thẻ theo chiều ngang vùng chứa; bottom navigation tối
  đa 5 mục trên mobile; sidebar thu gọn đúng ở tablet/desktop nhỏ.

### 14.3 Trạng thái màn hình — tiêu chí nghiệm thu

- Ngoài tải/rỗng/lỗi/có dữ liệu (mục 10), màn hình liên quan phải có và
  được kiểm thử các trạng thái: ngoại tuyến, đang làm mới dữ liệu cũ, lỗi
  một phần, 401 hết hạn phiên, 403 không có quyền, vô hiệu hóa kèm lý do,
  đang gửi/xử lý nền, bảo trì/ép nâng cấp, dữ liệu biên (tên dài, số tiền
  lớn, ảnh hỏng, danh sách rất dài).
- Mỗi trạng thái có thông điệp tiếng Việt, hành động tiếp theo rõ ràng và
  không làm mất dữ liệu người dùng đã nhập; skeleton đúng hình dạng nội
  dung, không nhấp nháy khi tải nhanh.

### 14.4 Hiệu năng giao diện — tiêu chí nghiệm thu

- Theo dõi LCP, INP, CLS cho trang chính; LCP dashboard mục tiêu < 2,5s trên
  4G như mục 13, ngưỡng INP/CLS và ngân sách bundle theo route do đội chốt
  khi có bản chạy đầu tiên và ghi vào quy trình phát hành.
- Component nặng (Monaco, biểu đồ, bảng trắng, rich text editor) tải lười
  theo route/tính năng; CI cảnh báo bundle tăng bất thường; ảnh WebP/AVIF
  khi hỗ trợ, đúng kích thước, lazy ngoài màn hình đầu, giữ tỉ lệ khung
  chống CLS; phông chữ không chặn hiển thị.
- Danh sách phân trang máy chủ 20 dòng/trang mặc định; phản hồi chạm/bấm
  tức thì, debounce tìm kiếm khoảng 300ms và huỷ yêu cầu cũ; kiểm tra trên
  mạng 4G và thiết bị cấu hình thấp đại diện trước phát hành lớn.

### 14.5 Tương thích trình duyệt/thiết bị — ma trận nghiệm thu

| Bề mặt | Ma trận tối thiểu | Ghi chú |
| --- | --- | --- |
| Web | Chrome, Cốc Cốc, Edge, Safari, Firefox — hai phiên bản chính gần nhất | Kiểm tra riêng Cốc Cốc với tiện ích chặn quảng cáo/dịch trang; không hỗ trợ Internet Explorer |
| Desktop Tauri 2 | Windows/WebView2, macOS/WKWebView, Linux/WebKitGTK trong diện hệ điều hành đã công bố | Kiểm tra bố cục, phông chữ, in ấn, phím tắt từng hệ |
| Mobile Tauri 2 | iOS/Android từ phiên bản tối thiểu chốt khi gửi store | Thiết bị cấu hình thấp, safe area, quyền camera/micro/thông báo, bàn phím ảo |

- Dùng feature detection, không dò tên trình duyệt; luồng cốt lõi (đăng
  nhập, điểm danh, nộp bài, thanh toán) không phụ thuộc API chỉ một engine
  hỗ trợ khi chưa có dự phòng.
- Ma trận chính thức công bố trong tài liệu hỗ trợ; thay đổi ma trận (bỏ
  trình duyệt/hệ điều hành cũ) thông báo trước cho trung tâm.

### 14.6 Kiểm thử giao diện — yêu cầu bắt buộc

- **Storybook:** component dùng chung có story đủ variant/state chính,
  sáng/tối, mobile/desktop; story dùng dữ liệu mẫu, không dùng dữ liệu học
  viên thật.
- **Visual regression:** màn hình quan trọng theo vai trò có baseline ảnh
  sáng/tối và mobile/desktop; cập nhật baseline phải được duyệt tường minh.
- **Accessibility:** kiểm tra tự động trong CI cho component/trang chính,
  cộng kiểm tra thủ công bàn phím + trình đọc màn hình cho đăng nhập, điểm
  danh, nộp bài, thanh toán mỗi đợt phát hành lớn.
- **Thiết bị và trình duyệt thật:** trước bản stable/phát hành lớn, chạy
  luồng cốt lõi trên thiết bị thật đại diện (Android cấu hình thấp, iPhone
  trong diện hỗ trợ, Windows trung tâm, macOS nếu có người dùng) và trình
  duyệt theo ma trận mục 14.5; gồm cài mới/cập nhật, ngoại tuyến, quyền
  thiết bị, in ấn A4.
- **Kiểm thử tương tác/E2E:** luồng cốt lõi theo vai trò có kiểm thử tự động
  đầu-cuối trên dữ liệu mẫu; lỗi giao diện tái phát bổ sung kiểm thử hồi quy
  tương ứng (component, visual hoặc E2E tùy nguyên nhân).
- PR giao diện đính kèm bằng chứng nghiệm thu tương ứng: ảnh chụp sáng/tối,
  mobile/desktop, kết quả kiểm tra accessibility/hiệu năng khi thay đổi
  chạm tới các khía cạnh đó.

## 15. Đối chiếu checklist frontend chuyên nghiệp

| Khía cạnh | Đã quy định ở | Bổ sung/chốt tại đây |
| --- | --- | --- |
| Performance & Rendering | Mục 13 tài liệu này, `ui-design-rules.md` mục 12, 15 | Code splitting/lazy loading theo route; ảnh WebP/AVIF đúng kích thước + lazy load; tránh re-render thừa (component nhỏ, props ổn định, danh sách có key đúng); virtualization cho bảng/danh sách hàng nghìn dòng như ngoại lệ có kiểm soát của phân trang 20 dòng; ngân sách Core Web Vitals LCP/INP/CLS đo trên bản phát hành |
| Forms & Validation | `ui-design-rules.md` mục 4, `validation-rules.md` | Quản lý form bằng thư viện chuẩn của hệ Nuxt/Vue (VeeValidate hoặc tương đương) + schema validation dùng chung kiểu Zod cho trường chính; validate client để phản hồi nhanh và ánh xạ lỗi validation từ máy chủ về đúng từng trường |
| Security & Auth | `security-rules.md`, `ui-design-rules.md` | Web ưu tiên HttpOnly cookie cho refresh token, access token ngắn hạn trong bộ nhớ; desktop/mobile lưu token ở kho bảo mật hệ điều hành; không lưu token nhạy cảm ở localStorage; HTML giàu phải làm sạch trước khi render; ẩn/hiện theo role/permission chỉ là lớp UX, backend là chốt chặn cuối |
| Accessibility & Responsive | `ui-design-rules.md` mục 10, 11, 15 | Semantic HTML đúng thẻ (nav/main/button/label), điều hướng Tab/Enter/Esc đầy đủ, tương phản WCAG 2.1 AA, kiểm tra nhiều kích thước màn hình và trình duyệt hỗ trợ |
| Design System & Styling | `DESIGN.md`, `ui-design-rules.md` | Design tokens thống nhất màu/spacing/typography/z-index; base component tái sử dụng trong `packages/ui`, cấm CSS trùng lặp và lệch giao diện giữa màn hình |
| Testing & Observability | `test-plan.md`, mục 13 tài liệu này | Unit test hàm logic/composable, component/integration test luồng form và tương tác, E2E Playwright cho luồng sống còn (đăng nhập, ghi danh, thanh toán, điểm danh); tracking lỗi runtime kiểu Sentry có che dữ liệu nhạy cảm và gắn phiên bản phát hành |


## 16. Bổ sung từ review liên phòng ban

Chốt thư viện state/form và component catalog, component chuẩn mẫu cho bảng/biểu mẫu/trang chi tiết, ngân sách hiệu năng đo được trong CI, prototype luồng chính kiểm thử người dùng trước khi code màn hình.


## 17. Thư viện frontend đã chốt (16/12/2026)

- State toàn cục: Pinia (phiên, trung tâm hiện tại, quyền); dữ liệu máy chủ
  qua composable fetch/cache của Nuxt, không đưa mọi dữ liệu API vào store.
- Form: VeeValidate + Zod schema theo `validation-rules.md`, ánh xạ lỗi máy
  chủ về từng trường.
- Component catalog: Storybook cho `packages/ui`, mỗi component có trạng
  thái tải/rỗng/lỗi/có dữ liệu và kiểm tra accessibility.
- Prototype tương tác 4 luồng ghi danh, xếp lịch, điểm danh, thu học phí;
  kiểm thử ít nhất 5 người dùng thật (quản lý, giáo viên, phụ huynh) trước
  khi code màn hình chính thức.
