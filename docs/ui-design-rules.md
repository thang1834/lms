# Quy Tắc Thiết Kế UI — LMS Center Platform

> Tài liệu này quy định **cách thiết kế và xây dựng giao diện** cho cả ba nền tảng
> (web Nuxt 4, desktop Tauri 2, mobile Tauri 2). Giá trị cụ thể của màu sắc,
> typography, spacing và elevation nằm ở [`../DESIGN.md`](../DESIGN.md) (design
> tokens); quyết định nền tảng UI nằm ở ADR-0006 và ADR-0007. Tài liệu này
> không lặp lại token, chỉ quy định cách áp dụng chúng.
>
> Cập nhật: 16/12/2026. Requirement chi tiết từng component ở [`frontend-requirements.md`](frontend-requirements.md); quy tắc backend ở [`backend-rules.md`](backend-rules.md). Trạng thái: áp dụng từ khi bắt đầu code giao diện.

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
   `docs/conventions.md`. Cấm hard-code chuỗi tiếng Việt trong component.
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
