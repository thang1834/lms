# Quy Tắc Thiết Kế UI — LMS Center Platform

> Tài liệu này quy định **cách thiết kế và xây dựng giao diện** cho cả ba nền tảng
> (web Nuxt 4, desktop Tauri 2, mobile Tauri 2). Giá trị cụ thể của màu sắc,
> typography, spacing và elevation nằm ở [`../DESIGN.md`](../../DESIGN.md) (design
> tokens); quyết định nền tảng UI nằm ở ADR-0006 và ADR-0007. Tài liệu này
> không lặp lại token, chỉ quy định cách áp dụng chúng.
>
> Cập nhật: 16/12/2026. Requirement chi tiết từng component ở [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md); quy tắc backend ở [`backend-rules.md`](../03-backend-data/backend-rules.md). Trạng thái: áp dụng từ khi bắt đầu code giao diện.

## 1. Nguyên tắc chung

1. **Một design system, ba nền tảng.** Mọi component dùng chung nằm trong
   `packages/ui`; cấm sao chép component riêng cho web/desktop/mobile khi
   hành vi giống nhau. Khác biệt nền tảng xử lý bằng lớp `platform`
   (thông báo hệ thống, in ấn, lưu token, camera/QR).
2. **Rõ ràng theo vai trò.** Mỗi cổng (Admin, Giáo vụ, Vận hành, Giảng viên,
   TA, Giám khảo, Học viên, Phụ huynh) có màu huy hiệu nhận diện theo
   `DESIGN.md`; người dùng luôn biết mình đang ở ngữ cảnh nào. Chuyển vai trò
   (nếu một tài khoản có nhiều vai trò) phải là hành động tường minh.
3. **Thao tác nghiệp vụ thường xuyên ≤ 3 cú nhấp.** Điểm danh, chấm bài,
   duyệt đơn, ghi nhận thu tiền phải tới được từ màn hình chính của vai trò
   đó trong tối đa 3 bước.
4. **Không dùng màu làm tín hiệu duy nhất.** Trạng thái luôn kèm chữ hoặc
   biểu tượng (ví dụ: chấm xanh + "Có mặt", chấm đỏ + "Vắng").
5. **Tiếng Việt cho người dùng, tiếng Anh cho code.** Chuỗi hiển thị qua i18n
   (mặc định `vi`, sẵn sàng `en`); tên component/props/biến tiếng Anh theo
   `docs/05-quality-process/conventions.md`. Cấm hard-code chuỗi tiếng Việt trong component.
6. **Không bịa dữ liệu.** Màn hình chưa có dữ liệu thật hiển thị trạng thái
   rỗng đúng quy định mục 7, không hiển thị số liệu mẫu như dữ liệu thật.

## 2. Bố cục và điều hướng

- **App shell thống nhất:** thanh điều hướng chính (sidebar trên web/desktop,
  bottom navigation trên mobile), thanh trên cùng chứa tìm kiếm toàn cục,
  thông báo, menu tài khoản/vai trò.
- **Tiêu đề trang** gồm tên trang + mô tả ngắn một dòng khi cần; hành động
  chính của trang đặt ở góc phải trên cùng, tối đa một nút primary.
- **Breadcrumb** cho trang sâu hơn 2 cấp; nút quay lại giữ nguyên bộ lọc và
  vị trí cuộn của trang danh sách.
- **Điều hướng theo quyền:** mục menu không có quyền thì ẩn hẳn, không hiển
  thị mờ. Hành động không có quyền trên một bản ghi cụ thể thì ẩn; chỉ
  disable khi người dùng có quyền nhưng điều kiện chưa đủ, kèm tooltip lý do.
- **Tìm kiếm toàn cục** (Ctrl/Cmd+K trên web/desktop) tìm theo tên học viên,
  số điện thoại, mã lớp, mã học viên; kết quả nhóm theo loại đối tượng.

## 3. Bảng dữ liệu (data table)

Bảng dữ liệu dùng component bảng của Nuxt UI v4 (`UTable`) bọc trong
`packages/ui`. Mọi bảng quản trị phải bật đủ các tính năng bắt buộc dưới đây;
tính năng tuỳ chọn chỉ bật khi nghiệp vụ cần và ghi rõ trong PR.

**Tính năng bắt buộc (props/hành vi chuẩn):**

- **`loading`:** trạng thái đang tải hiển thị skeleton đúng cấu trúc cột
  theo mục 14.5; tải lại dữ liệu giữ hàng cũ kèm chỉ báo làm mới, không xoá
  trắng bảng.
- **`sticky`:** tiêu đề bảng dính khi cuộn dọc trong vùng bảng; cột hành
  động dính bên phải khi cuộn ngang. Bảng dài cuộn trong khung riêng, không
  kéo dài toàn trang.
- **Row actions:** mỗi hàng có menu hành động ở cột cuối (xem, sửa, xoá và
  hành động nghiệp vụ theo quyền). Hành động thường xuyên nhất được hiện
  thành nút riêng; còn lại gom vào menu. Hành động không có quyền thì ẩn.
- **Row selection:** chọn nhiều hàng bằng checkbox, có chọn tất cả trang
  hiện tại; khi có hàng được chọn mới hiện thanh hành động hàng loạt kèm số
  lượng đã chọn và nút bỏ chọn. Chọn hàng không tự chọn các trang khác nếu
  người dùng chưa chọn tường minh "chọn tất cả kết quả đã lọc".
- **Column sorting:** cột sắp xếp được hiển thị chỉ báo hướng sắp xếp; sắp
  xếp phía máy chủ cho dữ liệu phân trang; mặc định sắp xếp theo trường
  nghiệp vụ hợp lý (mới nhất hoặc tên) và ghi rõ trong đặc tả màn hình.
- **Column visibility:** người dùng ẩn/hiện cột tuỳ chọn; cột định danh
  chính và cột hành động không ẩn được; lựa chọn cột được ghi nhớ theo người
  dùng và màn hình.
- **Filters:** bộ lọc theo trường nghiệp vụ (trạng thái, lớp, cơ sở, khoảng
  ngày) kết hợp tìm kiếm từ khoá; bộ lọc đang áp dụng hiển thị dạng chip,
  xoá được từng chip và xoá tất cả; đổi bộ lọc về trang 1.
- **Pagination:** phân trang phía máy chủ, **mặc định 20 dòng/trang**, cho
  chọn 20/50/100; hiển thị tổng số bản ghi và khoảng đang xem. Trang, cỡ
  trang, bộ lọc và sắp xếp đồng bộ trên URL (web) để chia sẻ được link.
- **Drag and drop:** kéo-thả sắp xếp thứ tự hàng cho danh sách có thứ tự
  nghiệp vụ (chương trình học, thứ tự bài học, hàng đợi xử lý); có tay cầm
  kéo rõ ràng, lưu thứ tự mới lên máy chủ và hoàn tác được khi lưu lỗi.
  Bảng không có ý nghĩa thứ tự thì không bật kéo-thả để tránh sắp xếp nhầm.

**Tính năng tuỳ chọn (chỉ bật khi cần):**

- **Row hover event:** dùng khi rê chuột lên hàng cần xem trước nhanh (hồ sơ
  tóm tắt, ảnh chứng chỉ); không đặt hành động chính chỉ xuất hiện khi hover
  vì mobile không có hover.
- **Column span:** gộp cột cho hàng tổng cộng, hàng nhóm hoặc thông điệp
  trạng thái rỗng; không lạm dụng để trình bày dữ liệu thường.
- **Column pinning:** ghim cột định danh chính bên trái khi bảng rất nhiều
  cột (bảng lương, bảng điểm); số cột ghim tối thiểu, không ghim quá một
  phần ba chiều rộng màn hình.
- **Row pinning:** ghim hàng quan trọng lên đầu (lớp đang diễn ra, học viên
  cần xử lý gấp); hàng ghim phải có dấu hiệu nhận biết và bỏ ghim được.

**Quy tắc trình bày chung:**

- Cột số căn phải và dùng tabular numbers; cột trạng thái dùng badge kèm
  chữ; tiêu đề cột không viết tắt khó hiểu.
- Trên mobile, bảng chuyển thành danh sách thẻ hoặc giữ các cột quan trọng
  nhất; không ép cuộn ngang bảng nhiều cột trên màn hình hẹp. Row actions
  chuyển thành menu trên thẻ.
- Xuất Excel/PDF từ bảng phải xuất đúng tập đã lọc, không xuất toàn bộ dữ
  liệu ngoài bộ lọc mà không cảnh báo.
- Hàng bấm được để mở chi tiết phải phân biệt rõ với checkbox chọn hàng và
  menu hành động, tránh bấm nhầm khi chọn nhiều.

## 4. Biểu mẫu (form)

Quy tắc kiểm tra từng loại dữ liệu dùng chung với backend nằm ở
[`validation-rules.md`](../02-design-frontend/validation-rules.md).

- Nhãn trường luôn hiển thị phía trên ô nhập; placeholder không thay nhãn.
  Trường bắt buộc đánh dấu `*` và ghi chú ở đầu biểu mẫu.
- Kiểm tra dữ liệu khi rời trường (on blur) và khi gửi; lỗi hiển thị ngay
  dưới trường, bằng tiếng Việt dễ hiểu, nói rõ cách sửa. Lỗi từ máy chủ
  (mã lỗi tiếng Anh) phải ánh xạ sang thông điệp tiếng Việt theo mã.
- Biểu mẫu dài chia thành các mục có tiêu đề; biểu mẫu tạo/sửa dùng cùng
  một component. Giá trị mặc định phải an toàn (không mặc định chọn hành
  động nguy hiểm).
- Nút gửi bị khoá trong lúc đang gửi và hiển thị trạng thái đang xử lý để
  chống gửi trùng; gửi thành công có thông báo xác nhận và điều hướng rõ ràng.
- Rời trang khi biểu mẫu chưa lưu phải hỏi xác nhận.
- Ô nhập tiền, số điện thoại, ngày tháng dùng định dạng Việt Nam (mục 9) và
  mặt nạ nhập liệu phù hợp; giá trị gửi lên API luôn là số/ISO chuẩn.

## 5. Hành động và xác nhận

- Mỗi màn hình tối đa **một nút primary**; hành động phụ dùng nút outline/
  ghost; hành động phá huỷ (xoá, huỷ lớp, hoàn phí) dùng màu danger.
- Hành động phá huỷ hoặc không hoàn tác được phải qua hộp xác nhận nêu rõ
  đối tượng và hậu quả; xoá dữ liệu quan trọng yêu cầu gõ lại tên/mã xác nhận.
- Ưu tiên **hoàn tác (undo)** trong vài giây cho thao tác xoá mềm thay vì hỏi
  xác nhận cho mọi thao tác nhỏ.
- Thông báo kết quả dùng toast cho thành công/thông tin ngắn; lỗi cần người
  dùng xử lý thì hiển thị tại chỗ hoặc hộp thoại, không chỉ toast tự biến mất.

## 6. Hộp thoại, ngăn kéo và lớp phủ

- Modal chỉ cho tác vụ tập trung ngắn (xác nhận, tạo nhanh); tác vụ dài hoặc
  nhiều bước dùng trang riêng hoặc drawer toàn chiều cao.
- Modal đóng bằng Esc và nút đóng rõ ràng; bấm nền ngoài chỉ đóng khi không
  có dữ liệu chưa lưu.
- Không lồng modal trong modal quá một cấp.
- Drawer chi tiết (hồ sơ học viên 360°, chi tiết lớp) mở từ danh sách và giữ
  ngữ cảnh danh sách phía sau.

## 7. Trạng thái màn hình

Mọi màn hình dữ liệu bắt buộc có đủ bốn trạng thái, theo ADR-0007:

1. **Đang tải:** skeleton đúng hình dạng nội dung; không dùng vòng xoay
   toàn trang cho tải một phần.
2. **Rỗng:** biểu tượng + câu giải thích + hành động gợi ý (ví dụ "Chưa có
   lớp nào. Tạo lớp đầu tiên"). Phân biệt rỗng do chưa có dữ liệu và rỗng do
   bộ lọc không khớp.
3. **Lỗi:** thông điệp dễ hiểu + nút thử lại; lỗi quyền (403) hiển thị riêng,
   không giả dạng lỗi hệ thống.
4. **Có dữ liệu:** hiển thị đầy đủ; dữ liệu cũ đang làm mới thì giữ nội dung
   cũ kèm chỉ báo làm mới, không nhấp nháy về skeleton.

## 8. Màu sắc, chữ và mật độ

- Chỉ dùng token trong `DESIGN.md`; cấm hard-code mã màu trong component.
  Màu thương hiệu tuỳ biến của trung tâm chỉ thay token primary, vẫn phải
  đạt tương phản WCAG 2.1 AA.
- Hỗ trợ **sáng/tối** ngay từ đầu; mặc định theo hệ điều hành, người dùng
  đổi được và lựa chọn được ghi nhớ trên cả ba nền tảng.
- Cỡ chữ thân bài tối thiểu 14px trên web/desktop, 12px trên mobile; chữ
  trong bảng không nhỏ hơn 13px. Mã học viên/mã lớp/số tiền dùng font mono
  hoặc tabular numbers để thẳng cột.
- Mật độ thông tin: dashboard vận hành dùng mật độ cao vừa phải; cổng học
  viên/phụ huynh dùng mật độ thoáng, chữ lớn hơn, ít cột hơn.

## 9. Định dạng dữ liệu Việt Nam

- Ngày: `dd/MM/yyyy`; ngày giờ: `dd/MM/yyyy HH:mm`; múi giờ hiển thị
  Asia/Ho_Chi_Minh, lưu trữ UTC.
- Tiền: `1.500.000 ₫` (dấu chấm phân cách nghìn, không phần thập phân trừ
  khi cần). Số lượng/diện tích dùng dấu phẩy thập phân.
- Số điện thoại hiển thị nhóm `0901 234 567`; mã học viên/mã lớp giữ nguyên
  định dạng hệ thống cấp, không tự viết tắt.
- Tên người hiển thị đầy đủ dấu tiếng Việt; sắp xếp danh sách theo tên phải
  đúng thứ tự tiếng Việt, không sắp theo mã Unicode thô.

## 10. Responsive và đặc thù nền tảng

- Điểm ngắt theo Nuxt UI/Tailwind; thiết kế kiểm tra tối thiểu ở 360px
  (mobile), 768px (tablet), 1280px và 1920px (desktop).
- Vùng chạm tối thiểu 44×44pt trên mobile; không phụ thuộc hover cho hành
  động chính; tôn trọng safe area iOS/Android.
- Desktop: hỗ trợ phím tắt cho thao tác thường xuyên, menu ngữ cảnh chuột
  phải ở bảng dữ liệu, cửa sổ tối thiểu không vỡ bố cục dashboard.
- In ấn (chứng chỉ, phiếu điểm, danh sách lớp) dùng stylesheet in riêng:
  khổ A4, không in thanh điều hướng, số trang và tiêu đề lặp lại ở bảng dài.

## 11. Khả năng tiếp cận (accessibility)

- Tương phản tối thiểu WCAG 2.1 AA (4.5:1 chữ thường, 3:1 chữ lớn/biểu tượng).
- Mọi thao tác dùng được bằng bàn phím; thứ tự Tab logic; vòng focus luôn
  nhìn thấy, không xoá outline mà không thay thế.
- Biểu tượng nút bấm phải có nhãn truy cập (`aria-label`); ảnh nội dung có
  alt; biểu đồ có bảng số liệu hoặc mô tả thay thế.
- Không dùng chuyển động gây mất tập trung; tôn trọng
  `prefers-reduced-motion`.

## 12. Hiệu năng giao diện

- Trang dashboard tải lần đầu hướng tới LCP < 2,5s trên mạng 4G; danh sách
  dài dùng phân trang phía máy chủ, không tải toàn bộ rồi lọc ở client.
- Ảnh dùng định dạng hiện đại, kích thước theo khung hiển thị, tải lười
  (lazy) ngoài màn hình đầu.
- Component nặng (Monaco, biểu đồ, bảng trắng) tải theo nhu cầu, không nằm
  trong bundle của mọi trang.

## 13. Quy trình duyệt thiết kế

Trước khi merge một màn hình mới, kiểm tra theo checklist:

- [ ] Dùng component/token sẵn có trong `packages/ui` và `DESIGN.md`, không
      hard-code màu/chuỗi tiếng Việt.
- [ ] Đủ bốn trạng thái: tải, rỗng, lỗi, có dữ liệu.
- [ ] Kiểm tra quyền: vai trò không có quyền không thấy menu/hành động.
- [ ] Bảng dữ liệu đúng quy định mục 3 (20 dòng/trang mặc định, đủ tính năng bắt buộc).
- [ ] Biểu mẫu đúng mục 4; hành động phá huỷ có xác nhận theo mục 5.
- [ ] Kiểm tra sáng/tối, 360px/768px/1280px, bàn phím và tương phản.
- [ ] Định dạng ngày/tiền/số điện thoại đúng mục 9.
- [ ] Ảnh chụp màn hình đính kèm PR cho thay đổi giao diện đáng kể.

Thay đổi quy tắc trong tài liệu này phải qua PR và cập nhật `DESIGN.md` nếu
liên quan token; thay đổi quyết định nền tảng UI phải ghi ADR mới thay thế
ADR-0006/0007.

## 14. Quy tắc sử dụng component

Mục này quy định cách dùng các component nền tảng của Nuxt UI v4 trong
`packages/ui`. Component bọc (wrapper) của dự án phải giữ tên tiếng Anh và
không đổi hành vi mặc định của thư viện nếu không có lý do ghi trong PR.

### 14.1 Error

- Dùng trang lỗi toàn màn hình (`UError` hoặc tương đương) chỉ cho lỗi chặn
  toàn bộ trang: 404 không tìm thấy, 403 không có quyền, 500 lỗi hệ thống.
  Mỗi loại có tiêu đề, mô tả tiếng Việt và hành động thoát rõ ràng
  (về trang chủ, quay lại, thử lại).
- Lỗi của một khối dữ liệu trong trang không dùng trang lỗi toàn màn hình;
  dùng trạng thái lỗi tại khối theo mục 7, giữ phần còn lại của trang dùng
  được.
- Không hiển thị mã lỗi kỹ thuật, stack trace hay thông điệp thô từ máy chủ
  cho người dùng; mã lỗi tiếng Anh chỉ dùng để ánh xạ sang thông điệp tiếng
  Việt và ghi log hỗ trợ.
- Lỗi biểu mẫu hiển thị tại trường theo mục 4, không dùng Error toàn trang.

### 14.2 Alert

- Alert dùng cho thông tin quan trọng cần người dùng đọc và có thể cần hành
  động: cảnh báo sắp hết hạn học phí, lớp bị dời lịch, hệ thống bảo trì.
- Bốn mức theo màu token: thông tin (info), thành công (success), cảnh báo
  (warning), nguy hiểm (danger). Không dùng danger cho thông tin trung tính.
- Alert trong trang đặt ngay trên nội dung liên quan; alert toàn hệ thống
  (bảo trì, sự cố) đặt dạng banner trên cùng app shell.
- Alert có thể đóng được nếu chỉ là thông tin; alert yêu cầu hành động thì
  không cho đóng cho tới khi xử lý xong hoặc có nút hành động rõ ràng.
- Không xếp chồng nhiều alert cùng lúc; gộp các cảnh báo cùng loại thành một
  alert có danh sách. Nội dung ngắn: tiêu đề một dòng, mô tả tối đa hai dòng,
  chi tiết để ở trang liên kết.

### 14.3 Icon

- Chỉ dùng một bộ biểu tượng duy nhất của Nuxt UI (Iconify/Lucide) trên cả
  ba nền tảng; cấm trộn nhiều bộ icon và cấm dùng emoji thay icon trong giao
  diện vận hành.
- Icon đi kèm chữ cho hành động chính; icon đứng một mình chỉ cho hành động
  phổ biến (sửa, xoá, đóng, tìm kiếm) và bắt buộc có `aria-label` + tooltip.
- Kích thước chuẩn: 16px trong nút/bảng, 20px trong điều hướng, 24px cho
  trạng thái rỗng. Icon cùng hàng phải cùng kích thước và căn giữa theo chữ.
- Màu icon theo token chữ/trạng thái; không tô màu trang trí tuỳ tiện. Icon
  trạng thái luôn kèm chữ theo nguyên tắc mục 1.
- Tên icon trong code là định danh tiếng Anh của bộ icon; không đặt tên file
  icon tiếng Việt.

### 14.4 Kbd

- `Kbd` chỉ hiển thị phím tắt có thật và đang hoạt động trên nền tảng đó;
  không trang trí bằng phím tắt không dùng được.
- Phím tắt toàn cục chuẩn: Ctrl/Cmd+K tìm kiếm, Ctrl/Cmd+S lưu biểu mẫu
  (khi có), Esc đóng lớp phủ, `?` mở danh sách phím tắt trên web/desktop.
- Hiển thị đúng hệ điều hành: macOS dùng ký hiệu ⌘/⌥, Windows/Linux dùng
  Ctrl/Alt; mobile không hiển thị Kbd.
- Phím tắt không được chiếm phím trình duyệt/hệ điều hành quan trọng và
  không kích hoạt khi người dùng đang gõ trong ô nhập, trừ Esc và tổ hợp có
  Ctrl/Cmd đã đăng ký.

### 14.5 Skeleton

- Skeleton mô phỏng đúng hình dạng nội dung sắp tải: số dòng, cột bảng, thẻ
  thống kê. Không dùng skeleton hình chữ nhật chung chung cho mọi trang.
- Chỉ hiện skeleton khi tải lần đầu hoặc đổi ngữ cảnh (đổi lớp, đổi cơ sở);
  làm mới dữ liệu giữ nội dung cũ theo mục 7.
- Thời gian tải dưới khoảng 300ms thì không nhấp nháy skeleton; tải lâu hơn
  vài giây phải kèm thông điệp đang tải hoặc tiến độ nếu biết.
- Skeleton không chứa chữ giả đọc được như dữ liệu thật; tắt chuyển động
  shimmer khi người dùng bật giảm chuyển động.

### 14.6 Pagination

- Phân trang phía máy chủ cho mọi danh sách lớn; mặc định 20 dòng/trang,
  cho chọn 20/50/100 theo mục 3. Hiển thị tổng số bản ghi và khoảng đang xem
  (ví dụ "1–15 trong 342").
- Trang hiện tại, cỡ trang, bộ lọc và sắp xếp đồng bộ trên URL (web) để
  chia sẻ và quay lại đúng vị trí; đổi bộ lọc thì về trang 1.
- Nút Trước/Sau luôn hiển thị, disable ở biên; số trang rút gọn có dấu
  ellipsis khi nhiều trang; hỗ trợ nhảy tới trang khi tổng số trang lớn.
- Trên mobile ưu tiên nút Trước/Sau và thông tin trang hiện tại, không ép
  hiển thị dãy số trang dài. Cuộn vô hạn chỉ dùng cho dòng tin/thông báo,
  không dùng cho bảng quản trị cần đối chiếu số lượng.

### 14.7 Modal

- Tuân thủ mục 6: modal cho tác vụ tập trung ngắn; tác vụ dài dùng trang
  riêng hoặc drawer. Kích thước modal theo nội dung, tối đa không vượt quá
  chiều cao màn hình; nội dung dài cuộn trong thân modal, tiêu đề và nút
  hành động cố định.
- Tiêu đề modal là động từ + đối tượng ("Xoá lớp LMS-FE-01?", "Tạo mã giảm
  giá"); nút chính ghi rõ hành động ("Xoá lớp", "Tạo mã"), không ghi chung
  chung "OK/Đồng ý" cho hành động phá huỷ.
- Mở modal thì focus vào phần tử đầu tiên hợp lý; đóng modal trả focus về
  nút đã mở. Esc đóng, trừ khi đang gửi dữ liệu hoặc có thay đổi chưa lưu
  cần xác nhận.
- Modal xác nhận phá huỷ dùng màu danger cho nút chính và nêu hậu quả cụ thể
  (số bản ghi bị ảnh hưởng, khả năng hoàn tác).

### 14.8 Toast

- Toast cho phản hồi ngắn sau hành động: thành công, thông tin, cảnh báo
  nhẹ. Lỗi cần xử lý tiếp không chỉ dùng toast (xem mục 5).
- Vị trí thống nhất một góc màn hình trên mỗi nền tảng; tối đa 3 toast cùng
  lúc, toast mới thay thế/gộp toast trùng nội dung.
- Thời gian tự đóng khoảng 4 giây cho thành công, lâu hơn cho cảnh báo;
  toast có nút hoàn tác (undo) giữ tối thiểu 8 giây.
- Nội dung toast: một câu ngắn nêu kết quả và đối tượng ("Đã điểm danh lớp
  LMS-FE-01"), không chứa dữ liệu nhạy cảm. Toast quan trọng phải đọc được
  bởi trình đọc màn hình (live region).

### 14.9 Editor

- Phân biệt hai loại editor, không dùng lẫn:
  - **Editor văn bản giàu (rich text, Tiptap theo ADR-0007):** thông báo,
    mô tả khóa học, nhận xét, nội dung bài học. Thanh công cụ tối giản theo
    ngữ cảnh: định dạng cơ bản, danh sách, liên kết, ảnh; không mở toàn bộ
    tính năng như trình soạn thảo văn phòng.
  - **Editor mã nguồn (Monaco):** bài tập lập trình, chấm code. Giữ theme
    sáng/tối đồng bộ hệ thống, font mono theo `DESIGN.md`, số dòng và
    minimap tuỳ chọn theo vai trò.
- Nội dung rich text lưu dạng cấu trúc (JSON/HTML đã làm sạch); cấm lưu và
  hiển thị HTML thô chưa qua làm sạch (chống XSS). Ảnh chèn vào nội dung
  phải qua tải lên hệ thống, có giới hạn dung lượng và alt text.
- Editor phải có trạng thái lưu rõ ràng: chưa lưu, đang lưu, đã lưu lúc
  mấy giờ; tự lưu nháp cho nội dung dài và khôi phục nháp sau khi tải lại
  trang. Rời trang khi chưa lưu hỏi xác nhận theo mục 4.
- Trên mobile, thanh công cụ rich text thu gọn và không che nội dung khi bàn
  phím mở; Monaco trên mobile chỉ xem và sửa nhẹ, không ép trải nghiệm viết
  code dài.
- Giới hạn độ dài nội dung hiển thị bộ đếm khi gần chạm giới hạn; dán nội
  dung từ Word/web phải làm sạch định dạng thừa.

## 15. Bổ sung rà soát 16/12/2026 — accessibility, responsive, trạng thái, hiệu năng, tương thích, kiểm thử giao diện

Mục này bổ sung các khía cạnh còn thiếu/thiếu chi tiết ở các mục trên sau
rà soát đối chiếu thực hành thiết kế hệ thống và UX đa nền tảng; khi có
chồng chéo, quy định chi tiết hơn ở mục này được áp dụng.

### 15.1 Accessibility chi tiết (WCAG)

- **Mức đích:** WCAG 2.1 AA cho toàn bộ luồng chính; áp dụng thêm tiêu chí
  WCAG 2.2 AA không xung đột (tiêu điểm không bị che bởi thanh dính/banner,
  vùng chạm tối thiểu, xác thực không bắt ghi nhớ). Không tuyên bố đạt mức
  AAA toàn hệ thống.
- **Cấu trúc và điều hướng:** mỗi trang một `h1`, thứ tự tiêu đề không nhảy
  cấp, landmark (`header`/`nav`/`main`/`footer`) đúng vai trò, liên kết
  "Bỏ qua tới nội dung chính" (skip link) trên web/desktop, thuộc tính ngôn
  ngữ đúng (`vi` mặc định) để trình đọc màn hình phát âm đúng.
- **Bàn phím và tiêu điểm:** mọi thao tác dùng được bằng bàn phím theo thứ
  tự thị giác; vòng tiêu điểm 2–4px tương phản tối thiểu 3:1 với nền kề,
  không bị thanh dính/modal/banner che; modal/drawer giữ tiêu điểm bên
  trong khi mở và trả tiêu điểm về phần tử đã mở khi đóng; kéo-thả sắp xếp
  luôn có cách thay thế bằng nút di chuyển lên/xuống.
- **Biểu mẫu:** lỗi gắn với trường bằng `aria-describedby`, trường lỗi có
  `aria-invalid`, tóm tắt lỗi ở đầu biểu mẫu dài có liên kết tới từng
  trường; không chỉ báo lỗi bằng màu viền. Cho phép dán mật khẩu/OTP và
  dùng trình quản lý mật khẩu; không chặn dán.
- **Thông báo động:** toast, kết quả điểm danh, trạng thái thanh toán dùng
  live region lịch sự (`aria-live="polite"`), lỗi chặn việc dùng
  `role="alert"`; cập nhật số lượng (thông báo chưa đọc) đọc thành câu đầy
  đủ ngữ cảnh, không giật tiêu điểm của người dùng.
- **Nội dung đa phương tiện:** video bài giảng có phụ đề khi có bản ghi;
  ghi âm nhận xét/bài nói có bản chép chữ hoặc tóm tắt khi nghiệp vụ yêu
  cầu lưu trữ; biểu đồ có bảng số liệu/mô tả thay thế; ảnh trang trí ẩn khỏi
  cây accessibility, ảnh nội dung có alt mô tả thông tin, không lặp lại
  chú thích.
- **Phóng to và chữ:** giao diện dùng được khi phóng to 200% và khi tăng cỡ
  chữ hệ điều hành trên mobile mà không mất nội dung/hành động; không khoá
  phóng to trên web mobile. Chữ thân bài không nhỏ hơn quy định mục 8 kể cả
  ở mật độ cao.
- **Thời gian:** bài kiểm tra/phiên đăng nhập sắp hết hạn phải cảnh báo
  trước bằng chữ và cho gia hạn khi nghiệp vụ cho phép; không tự đăng xuất
  mất dữ liệu chưa lưu mà không cảnh báo.
- **Chuyển động và màu:** tôn trọng `prefers-reduced-motion` (tắt shimmer,
  giảm chuyển cảnh); trạng thái luôn kèm chữ/biểu tượng theo mục 1, kiểm tra
  thêm với mô phỏng mù màu cho badge/biểu đồ chính.

### 15.2 Responsive và điểm ngắt chi tiết

| Khoảng chiều ngang | Bố cục chuẩn | Kiểm tra bắt buộc |
| --- | --- | --- |
| < 640px (mobile) | Bottom navigation tối đa 5 mục, bảng thành thẻ, một cột, hành động chính dễ chạm một tay | 360px, safe area, bàn phím ảo không che nút gửi |
| 640–1023px (tablet/mobile ngang) | Sidebar thu gọn hoặc điều hướng trên, bảng giữ cột quan trọng, biểu mẫu hai cột khi đủ chỗ | 768px dọc và ngang |
| 1024–1439px (laptop/desktop nhỏ) | Sidebar đầy đủ, bảng đầy đủ cột chính, drawer chi tiết | 1280px, cửa sổ desktop tối thiểu |
| ≥ 1440px (desktop lớn) | Nội dung có chiều rộng tối đa theo loại trang, không kéo giãn bảng/biểu mẫu vô hạn | 1920px, phóng to 200% |

- Điểm ngắt là mốc kiểm tra, không phải thiết bị cụ thể: bố cục phải co giãn
  liên tục giữa các mốc, không cuộn ngang toàn trang, không chữ/nút bị cắt.
- Phân biệt nhập liệu chạm và chuột (`pointer: coarse/fine`): vùng chạm
  tối thiểu 44×44pt và khoảng cách chống chạm nhầm trên mobile/tablet;
  hành động chỉ hiện khi hover bị cấm trên mọi nền tảng.
- Bảng chuyển thẻ theo chiều ngang khả dụng của vùng chứa, không chỉ theo
  chiều ngang màn hình; cột hành động và trạng thái luôn nhìn thấy.
- Xoay màn hình, đổi kích thước cửa sổ desktop và mở bàn phím ảo không làm
  mất dữ liệu đang nhập hoặc vị trí cuộn quan trọng.

### 15.3 Ma trận trạng thái màn hình mở rộng

Ngoài bốn trạng thái mục 7, màn hình liên quan phải xử lý rõ các trạng thái
sau, mỗi trạng thái có thông điệp tiếng Việt và hành động tiếp theo:

| Trạng thái | Quy định hiển thị |
| --- | --- |
| Ngoại tuyến/mất mạng | Banner hoặc chỉ báo tại chỗ, nêu dữ liệu có thể cũ và thao tác nào tạm dừng; thử lại khi có mạng, không mất dữ liệu đang nhập |
| Đang làm mới dữ liệu cũ | Giữ nội dung cũ kèm chỉ báo làm mới, không nhấp nháy skeleton |
| Lỗi một phần | Khối lỗi tại chỗ kèm nút thử lại, phần còn lại của trang vẫn dùng được |
| Không có quyền (403) / phiên hết hạn (401) | Phân biệt rõ hai trường hợp; hết hạn phiên giữ ngữ cảnh để đăng nhập lại và quay về đúng trang khi an toàn |
| Vô hiệu hóa có lý do | Nút/trường mờ kèm lý do xem được bằng chạm, di chuột và bàn phím; không disable không giải thích |
| Đang gửi/đang xử lý nền | Khoá gửi trùng, tiến trình rõ ràng; việc nền dài (xuất file, nhập Excel) báo khi xong qua thông báo trong app |
| Bảo trì/ép nâng cấp app | Màn hình chặn theo quy định phát hành ứng dụng, nêu lý do, thời gian dự kiến nếu biết và kênh liên hệ |
| Dữ liệu biên | Tên dài, số tiền lớn, danh sách hàng nghìn bản ghi, ảnh hỏng/thiếu đều có cách hiển thị không vỡ bố cục |

### 15.4 Hiệu năng giao diện chi tiết

- **Chỉ số đích:** LCP < 2,5s như mục 12, đồng thời theo dõi INP (phản hồi
  tương tác) và CLS (dịch chuyển bố cục) cho trang chính; ngưỡng cụ thể và
  cách đo (phòng lab/ dữ liệu thật) do đội chốt khi có bản chạy đầu tiên,
  ghi vào quy trình phát hành. Không tối ưu theo cảm tính khi chưa đo.
- **Ngân sách bundle:** mỗi route có ngân sách dung lượng JavaScript/CSS đề
  xuất do đội chốt theo số đo bản đầu; component nặng (Monaco, biểu đồ,
  bảng trắng, editor) tải lười theo route/tính năng, không vào bundle trang
  đăng nhập/dashboard cơ bản. CI cảnh báo khi bundle tăng bất thường.
- **Ảnh và phông chữ:** ảnh WebP/AVIF khi trình duyệt hỗ trợ, nhiều kích
  thước theo khung hiển thị, `width`/`height` hoặc tỉ lệ khung để tránh
  CLS, lazy load ngoài màn hình đầu; phông chữ tải không chặn hiển thị chữ
  (font-display phù hợp) và dự phòng phông hệ thống.
- **Danh sách dài:** phân trang máy chủ 20 dòng/trang là mặc định; cuộn ảo
  (virtual scroll) chỉ cho danh sách đặc thù đã ghi rõ lý do, vẫn phải điều
  hướng bàn phím và đọc màn hình được.
- **Tương tác:** phản hồi thị giác ngay khi chạm/bấm (trạng thái pressed,
  loading trên nút), không chờ máy chủ mới báo đã nhận thao tác; debounce
  tìm kiếm/gợi ý khoảng 300ms, huỷ yêu cầu cũ khi gõ tiếp.
- **Đo và hồi quy:** kiểm tra hiệu năng trên thiết bị/mạng đại diện (4G,
  máy cấu hình thấp của trung tâm) trước phát hành lớn; suy giảm vượt
  ngưỡng đã chốt phải có issue theo dõi như lỗi chức năng.

### 15.5 Tương thích trình duyệt và thiết bị

- **Web:** hỗ trợ hai phiên bản chính gần nhất của Chrome, Cốc Cốc, Edge,
  Safari và Firefox tại thời điểm phát hành; Cốc Cốc dựa trên Chromium nên
  kiểm tra riêng các khác biệt thực tế (tiện ích chặn quảng cáo/dịch trang
  không được làm vỡ luồng chính). Không hỗ trợ Internet Explorer.
- **Desktop Tauri 2:** Windows (WebView2), macOS (WKWebView), Linux
  (WebKitGTK) — cùng giao diện Vue nhưng engine hiển thị khác nhau, phải
  kiểm tra bố cục/phông chữ/in ấn trên từng hệ điều hành trong diện hỗ trợ
  đã công bố. Phiên bản hệ điều hành tối thiểu chốt khi đóng gói bản đầu
  tiên và ghi trong ghi chú phát hành.
- **Mobile Tauri 2:** iOS/Android theo phiên bản tối thiểu chốt khi gửi
  store; kiểm tra safe area, bàn phím ảo, quyền camera/micro/thông báo,
  thiết bị cấu hình thấp còn phổ biến với học viên/phụ huynh.
- **Nguyên tắc kỹ thuật:** phát hiện tính năng (feature detection) thay vì
  dò tên trình duyệt; tính năng web mới phải có dự phòng suy giảm có kiểm
  soát; không dùng API chỉ một trình duyệt hỗ trợ cho luồng cốt lõi
  (đăng nhập, điểm danh, nộp bài, thanh toán) khi chưa có phương án thay thế.
- Ma trận tương thích chính thức (trình duyệt/hệ điều hành/phiên bản) công
  bố trong tài liệu hỗ trợ; ngoài ma trận thì hỗ trợ theo khả năng tốt nhất,
  không hứa hẹn.

### 15.6 Kiểm thử giao diện

- **Storybook:** mọi component dùng chung có story cho variant/state chính
  (mặc định, hover, focus, disabled, loading, lỗi, rỗng), sáng/tối và
  chiều ngang mobile/desktop; story là nơi duyệt thiết kế trước khi ghép
  vào màn hình nghiệp vụ.
- **Regression ảnh chụp (visual regression):** màn hình quan trọng theo vai
  trò có ảnh baseline sáng/tối, mobile/desktop; thay đổi ảnh baseline phải
  được người duyệt xem và chấp thuận tường minh, không tự động cập nhật để
  cho CI xanh.
- **Accessibility tự động + thủ công:** kiểm tra tự động (ví dụ axe) trong
  CI cho trang/component chính, cộng kiểm tra thủ công bàn phím và trình
  đọc màn hình cho luồng đăng nhập, điểm danh, nộp bài, thanh toán ở mỗi
  đợt phát hành lớn. Lỗi tự động không phát hiện hết lỗi thật nên không
  thay thế kiểm tra thủ công.
- **Thiết bị thật:** trước bản stable desktop/mobile và phát hành web lớn,
  kiểm tra trên thiết bị thật đại diện: điện thoại Android cấu hình thấp,
  iPhone còn trong diện hỗ trợ, máy Windows của trung tâm, macOS nếu có
  người dùng; gồm cài mới, cập nhật từ bản trước, ngoại tuyến, quyền thiết bị.
- **Trình duyệt thật:** luồng cốt lõi chạy kiểm thử trên Chrome/Cốc Cốc/
  Edge/Safari theo ma trận mục 15.5; lỗi chỉ xuất hiện trên một engine vẫn
  là lỗi phải sửa hoặc ghi rõ giới hạn hỗ trợ.
- **Dữ liệu kiểm thử giao diện:** tên tiếng Việt dài/có dấu, danh sách rỗng
  và rất dài, số tiền lớn, ảnh thiếu, vai trò không có quyền; không dùng dữ
  liệu học viên thật trong story/ảnh chụp kiểm thử.
