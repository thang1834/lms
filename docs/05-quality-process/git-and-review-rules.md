# Quy Tắc Git, Pull Request Và Review — LMS Center Platform

> Quy tắc làm việc với git, nhánh, commit, pull request (PR), CI và GitHub
> Project #12 cho LMS Center Platform. Repo hiện ở giai đoạn tài liệu,
> chưa có mã nguồn; quy tắc này áp dụng ngay cho thay đổi tài liệu và giữ
> nguyên khi bắt đầu code backend Rust (Axum/sqlx/PostgreSQL), web Nuxt 4
> và desktop/mobile Tauri 2. Kế hoạch theo dõi tại GitHub Project #12 và
> các issue của repo; MVP là GĐ0–GĐ3 cộng thông báo tối thiểu.
>
> Cập nhật: 16/12/2026. Tài liệu liên quan: [`conventions.md`](../05-quality-process/conventions.md)
> (định danh/comment tiếng Anh, thuật ngữ, commit), [`backend-rules.md`](../03-backend-data/backend-rules.md),
> [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md), [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md),
> [`security-rules.md`](../04-security-privacy/security-rules.md), [`test-plan.md`](../05-quality-process/test-plan.md),
> [`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md),
> [`adr/0010-pragmatic-clean-architecture.md`](../adr/0010-pragmatic-clean-architecture.md).

## 1. Nguyên tắc chung

1. **Một thay đổi logic, một PR.** PR nhỏ, đọc hết được trong một lượt;
   thay đổi lớn tách theo issue con hoặc theo lớp (migration, backend,
   frontend) nhưng mỗi PR vẫn phải tự đứng được và CI xanh.
2. **Không merge khi chưa kiểm chứng.** Chỉ merge từ kết quả CI đã kết
   thúc trên đúng commit đầu nhánh, được kiểm tra trực tiếp; báo cáo gián
   tiếp ("nghe nói xanh", ảnh chụp cũ, kết quả của commit trước) không
   phải bằng chứng merge.
3. **Tài liệu đi cùng code.** Đổi hành vi, API, quyền, quy tắc nghiệp vụ
   thì cập nhật tài liệu và CHANGELOG trong cùng PR; quyết định kiến trúc
   mới ghi ADR, không sửa lặng lẽ ADR đã chốt.
4. **Không xóa khi chưa được phép.** Xóa file, nhánh, issue, dữ liệu hay
   tính năng cần quyết định tường minh của chủ dự án, kể cả thứ trông như
   thừa. Thay vào đó ghi rõ đề xuất xóa và lý do trong PR/issue.
5. **Lịch sử git là hồ sơ.** Commit message, PR và issue phải đủ để người
   sau hiểu vì sao thay đổi, kiểm thử thế nào, còn nợ gì; không dựa vào
   trí nhớ hay đoạn chat ngoài repo.

## 2. Nhánh (branch)

- Nhánh chính là `main`: luôn ở trạng thái dùng được, CI xanh, tài liệu
  khớp code. Không commit trực tiếp lên `main` trừ quyết định tường minh
  của chủ dự án cho sửa tài liệu nhỏ; mặc định mọi thay đổi qua PR.
- Tên nhánh tiếng Anh `kebab-case` kèm loại việc theo
  [`conventions.md`](../05-quality-process/conventions.md) mục 6: `feat/qr-attendance`,
  `fix/webhook-idempotency`, `docs/security-rules`,
  `chore/ci-cache`, `refactor/attendance-service`. Khi gắn với issue,
  thêm số issue: `feat/123-qr-attendance`.
- Một nhánh cho một issue/một mục đích; không dùng lại nhánh đã merge cho
  việc mới, không dồn nhiều tính năng không liên quan vào một nhánh.
- Cập nhật nhánh bằng rebase hoặc merge `main` tùy tình huống, nhưng
  không viết lại lịch sử nhánh người khác đang review; xung đột giải
  quyết trên nhánh tính năng, không sửa `main` để né xung đột.
- Nhánh phát hành/nóng (hotfix) chỉ tạo khi đã có bản phát hành thật và
  quy trình phát hành được chốt; trước MVP không tạo nhánh phát hành
  song song gây lệch tài liệu.
- Xóa nhánh đã merge chỉ theo quyết định của chủ dự án hoặc chính sách
  tự động đã được chủ dự án bật tường minh trên GitHub.

## 3. Commit message

- Tiếng Anh, theo Conventional Commits như [`conventions.md`](../05-quality-process/conventions.md)
  mục 6: `feat(attendance): add QR check-in for class sessions`,
  `fix(billing): prevent duplicate webhook enrollment`,
  `docs(security): add security rules and testing plan`.
- Loại commit dùng thống nhất: `feat`, `fix`, `docs`, `refactor`, `test`,
  `chore`, `ci`, `perf`. Phạm vi (scope) là domain/module tiếng Anh:
  `attendance`, `billing`, `auth`, `coordinator`, `adr`.
- Tiêu đề ngắn, mệnh lệnh, không dấu chấm cuối; thân commit (khi cần)
  giải thích **vì sao**, đánh đổi và hệ quả, không nhắc lại diff. Thay
  đổi phá vỡ tương thích ghi `BREAKING CHANGE:` kèm cách chuyển đổi.
- Một commit một thay đổi logic, biên dịch/kiểm thử được độc lập khi có
  thể; không commit code dở dang, file sinh tự động không liên quan,
  file `.env`, bí mật, dữ liệu thật của học viên/phụ huynh.
- Không dùng commit message mơ hồ (`update`, `fix bug`, `wip`) trên nhánh
  đưa vào PR; dọn commit trước khi xin review nếu lịch sử rối.
- Ghi số issue trong thân commit hoặc PR (`Refs #123`, `Closes #123` khi
  PR thật sự hoàn thành issue) để truy vết hai chiều.

## 4. Pull request

Tiêu đề PR tiếng Anh ngắn gọn như commit chính. Nội dung PR có thể viết
tiếng Việt cho rõ nghiệp vụ, bắt buộc gồm:

- **Mục đích và phạm vi:** giải quyết issue nào, gồm gì, **không gồm gì**
  (phần để giai đoạn sau ghi rõ để tránh hiểu nhầm đã xong).
- **Thay đổi chính:** module/endpoint/màn hình/migration bị chạm; thay
  đổi quyền RBAC, hợp đồng API, dữ liệu hoặc cấu hình phải nêu riêng.
- **Cách kiểm thử:** lệnh đã chạy, kết quả, kịch bản tay đã thử, dữ liệu
  thử dùng; phần chưa kiểm thử được ghi rõ lý do và rủi ro còn lại.
- **Ảnh chụp/video** khi đổi giao diện (web/desktop/mobile), gồm trạng
  thái rỗng, tải, lỗi và bảng dữ liệu mặc định 20 dòng/trang khi liên
  quan.
- **Tài liệu đã cập nhật:** file tài liệu, CHANGELOG, ADR, OpenAPI; nếu
  không cập nhật, nêu lý do không cần.
- **Rủi ro và quay lui:** migration có quay lui được không, feature flag
  nào tắt được tính năng, dữ liệu nào bị ghi không đảo ngược được.

Quy tắc vận hành PR:

- PR ở trạng thái draft khi chưa sẵn sàng review/CI chưa chạy xong;
  chuyển sẵn sàng khi tác giả tự review diff một lượt và CI đã kết thúc
  trên commit đầu nhánh.
- Không tự merge PR của mình khi chưa có review theo mục 6, trừ thay đổi
  tài liệu nhỏ được chủ dự án cho phép tường minh.
- Nhận xét review giải quyết bằng sửa code hoặc trả lời có lý do; không
  đóng nhận xét lặng lẽ. Thay đổi sau review phải chạy lại CI liên quan.
- PR chạm nhiều domain hoặc quá lớn để review kỹ phải tách nhỏ; nếu
  không tách được, ghi lý do và hướng dẫn thứ tự đọc diff.

## 5. CI và cổng merge (merge gate)

- CI chạy trên mọi PR theo khu vực thay đổi để phản hồi nhanh (backend,
  frontend, tài liệu), và chạy **kiểm tra đầy đủ** trước khi merge vào
  `main` cho thay đổi code và trước mọi lần phát hành. Bộ kiểm tra dự
  kiến theo [`test-plan.md`](../05-quality-process/test-plan.md) và [`backend-rules.md`](../03-backend-data/backend-rules.md)
  mục 12–13: `cargo fmt`, `clippy` không cảnh báo, kiểm thử Rust;
  ESLint/Prettier/typecheck và kiểm thử frontend; kiểm thử hợp đồng API;
  quét phụ thuộc (`cargo audit`, `npm audit`) và kiểm tra rò rỉ bí mật.
- **Cổng merge:** CI của commit đầu nhánh hiện tại đã **kết thúc** với
  kết luận thành công, review đạt yêu cầu mục 6, không còn xung đột với
  `main`, tài liệu/CHANGELOG đã cập nhật. Thiếu một điều kiện thì chưa
  merge.
- Kiểm chứng CI phải đúng ba điểm: đúng PR/nhánh, đúng **head commit**
  đang xét merge, và run đã kết thúc (không phải đang xếp hàng/đang
  chạy/bị hủy). Kết quả xanh của commit trước không áp dụng cho commit
  mới đẩy lên sau đó.
- Không tin báo cáo gián tiếp về CI: người đề xuất merge kiểm tra trực
  tiếp trang run/log hoặc đầu ra công cụ, ghi vào PR run nào, head commit
  nào, kết luận gì. Ảnh chụp màn hình không thay được liên kết run.
- CI đỏ: đọc log gốc, phân loại lỗi thật hay flake (chạy lại không nhất
  quán). Lỗi thật sửa trên nhánh; flake tạo/cập nhật issue ghi bằng chứng
  (run, test, tần suất) và chỉ merge qua CI đỏ khi chủ dự án quyết định
  tường minh kèm ghi lý do trong PR. Không chạy lại CI liên tục để "cầu
  xanh" mà không ghi nhận.
- CI bị hủy, xếp hàng lâu hoặc runner ngoại tuyến không phải là xanh;
  báo trạng thái thật (đang chờ/đang chạy/bị hủy) kèm thời điểm bắt đầu
  run thay vì suy đoán sắp xong.
- Thay đổi chỉ tài liệu vẫn phải qua kiểm tra liên kết/định dạng khi CI
  tài liệu tồn tại; liên kết tương đối trong `docs/` phải trỏ đúng file.

## 6. Review: vai trò và checklist

- Ít nhất một người review không phải tác giả cho thay đổi code; thay đổi
  chạm bảo mật, tiền, điểm số, quyền RBAC, migration hoặc dữ liệu trẻ em
  cần review kỹ theo [`security-rules.md`](../04-security-privacy/security-rules.md) và checklist
  mục 8–9. Khi dự án chỉ có một người code, chủ dự án là người duyệt cuối
  và checklist vẫn áp dụng cho tự review.
- Review kiểm tra tính đúng nghiệp vụ trước, phong cách sau: đọc issue,
  tiêu chí nghiệm thu và tài liệu liên quan trước khi đọc diff.
- Người review không sửa hộ lặng lẽ trên nhánh tác giả; đề xuất thay đổi
  qua nhận xét hoặc commit đề xuất để tác giả quyết định.
- Tranh luận kỹ thuật chốt bằng bằng chứng (kiểm thử, số đo, ADR) hoặc
  quyết định của chủ dự án ghi vào PR/ADR; không để PR treo vì ý kiến
  không có người chốt.

## 7. Cập nhật GitHub Project #12 và issue

- Project #12 là bảng kế hoạch duy nhất: tính năng (90 mục), endpoint API
  (87 mục), giai đoạn GĐ0–GĐ9, nền tảng, ưu tiên và trạng thái. Không duy
  trì bảng kế hoạch song song trong tài liệu; tài liệu chỉ liên kết tới
  Project.
- Khi bắt đầu việc: issue chuyển trạng thái đang làm, gắn giai đoạn,
  nền tảng, ưu tiên và loại việc đúng trường trên Project; tiêu đề item
  API là tiêu đề mô tả tính năng, method/path nằm ở cột riêng.
- Khi mở PR: liên kết PR với issue; khi merge: cập nhật trạng thái issue
  và item Project trong cùng lượt, ghi commit/PR đã merge. Issue chỉ đóng
  khi tiêu chí nghiệm thu đạt, không đóng vì "đã code xong" khi chưa kiểm
  chứng.
- Phát sinh việc mới, lỗi, flake CI, nợ kỹ thuật: tạo issue riêng có ngữ
  cảnh, bằng chứng và mức ưu tiên; lỗi tái diễn bình luận vào issue cũ
  thay vì mở issue trùng. Kết quả xử lý ghi bình luận vào issue hoặc
  trong PR liên kết khi bình luận riêng không cần thiết.
- Đồng bộ Project theo thay đổi thật: chỉ đồng bộ issue/PR mở và thay đổi
  trạng thái gần nhất, không nạp hàng loạt PR đã merge cũ làm nhiễu bảng.
- Thay đổi phạm vi MVP (GĐ0–GĐ3 + thông báo tối thiểu) phải cập nhật cả
  Project, issue giai đoạn và [`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md)
  trong cùng lượt quyết định.

## 8. Migration và dữ liệu

- Migration sqlx đánh số tăng dần; **không sửa migration đã phát hành**
  (đã merge vào `main` và/hoặc đã chạy trên môi trường dùng chung). Cần
  sửa thì viết migration mới sửa tiếp, kể cả khi migration cũ sai.
- Migration kèm: mục đích, bảng/cột/ràng buộc/chỉ mục mới, ảnh hưởng dữ
  liệu hiện có, cách quay lui hoặc lý do không quay lui được, kiểm thử
  chạy migration trên bản sao dữ liệu thử có hình dạng giống thật.
- Thay đổi dữ liệu hàng loạt (backfill) tách migration dữ liệu riêng, có
  điều kiện lọc rõ, chạy lại được an toàn (idempotent) và kiểm tra số
  dòng trước/sau.
- Không tạo cả 59 bảng thiết kế đích ngay từ đầu; bảng tạo dần theo issue
  giai đoạn như ghi trong [`architecture.md`](../03-backend-data/architecture.md). Mọi bảng
  nghiệp vụ có 6 audit fields và soft delete theo ADR-0005.
- PR migration phải được review cùng code dùng nó: truy vấn sqlx, DTO,
  kiểm thử tích hợp với PostgreSQL thật và kế hoạch triển khai (migration
  chạy trước, code tương thích ngược trong thời gian chuyển đổi).

## 9. Checklist review backend (BE)

- [ ] Module đúng cấu trúc lớp và ranh giới domain theo
  [`backend-rules.md`](../03-backend-data/backend-rules.md) mục 2 và ADR-0010; handler không
  chứa nghiệp vụ, service không biết HTTP.
- [ ] Định danh, comment, mã lỗi tiếng Anh theo
  [`conventions.md`](../05-quality-process/conventions.md); doc comment cho API công khai mới;
  không `TODO` vô chủ.
- [ ] Endpoint có OpenAPI, envelope, mã lỗi ổn định, phân trang mặc định
  20 (chọn 20/50/100), lọc/sắp xếp theo allowlist.
- [ ] Quyền `resource:action` + phạm vi dữ liệu + chống IDOR có kiểm thử;
  DTO là allowlist, không mass assignment, không lộ trường thừa.
- [ ] Transaction, idempotency, optimistic locking đúng chỗ; giá/điểm/
  giảm giá tính ở máy chủ; race condition đã cân nhắc.
- [ ] Migration mới, không sửa migration đã phát hành; ràng buộc, chỉ mục
  và audit fields đầy đủ.
- [ ] Log/metric/`request_id` đầy đủ; không bí mật/dữ liệu nhạy cảm trong
  log, lỗi trả về hay kiểm thử fixture.
- [ ] Kiểm thử đơn vị + tích hợp cho nghiệp vụ, lỗi biên, phân quyền;
  `cargo fmt`, `clippy`, kiểm thử xanh trên đúng head commit.

## 10. Checklist review frontend (FE)

- [ ] Chuỗi hiển thị tiếng Việt qua i18n, khóa tiếng Anh; không hard-code
  chuỗi rải rác, không nối chuỗi hiển thị.
- [ ] Bảng dữ liệu mặc định 20 dòng/trang, chọn 20/50/100; trạng thái
  tải/rỗng/lỗi/thành công đầy đủ theo [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md)
  và [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md).
- [ ] Client API sinh từ OpenAPI, không viết tay lệch hợp đồng; mã lỗi
  backend ánh xạ sang thông điệp tiếng Việt rõ hành động tiếp theo.
- [ ] Không quyết định quyền ở frontend thay backend; ẩn/hiện theo quyền
  chỉ là trải nghiệm, lỗi 401/403/404 xử lý đúng.
- [ ] Nội dung người dùng escape/sanitize, không `v-html` thô; token lưu
  đúng kho bảo mật theo nền tảng, không ghi log.
- [ ] Biểu mẫu kiểm tra phía client khớp kiểm tra máy chủ, lỗi từng trường
  hiển thị tại chỗ, chống gửi trùng khi đang xử lý.
- [ ] Kiểm tra trên bề mặt liên quan: web responsive, desktop Tauri,
  mobile Tauri khi tính năng thuộc nền tảng đó; ảnh chụp kèm PR.
- [ ] ESLint/Prettier/typecheck và kiểm thử frontend xanh trên đúng head
  commit.

## 11. Khi phải chạy tay trên máy quản trị Windows

Một số kiểm chứng (build desktop Tauri, kiểm thử trên Windows, chạy bộ
kiểm thử nặng) có thể phải chạy trên máy quản trị Windows của chủ dự án.
Khi nhờ chạy tay, người yêu cầu phải đưa **chuỗi lệnh đầy đủ, sao chép
được**, không đưa lệnh rời rạc:

- Mỗi lệnh một dòng riêng cho PowerShell 5.1; không dùng `&&`, không kèm
  dấu nhắc `PS ...>`, không kèm đầu ra mẫu trong khối lệnh sao chép.
- Chuỗi lệnh gồm đủ: chuyển tới thư mục repo, kiểm tra nhánh hiện tại,
  chuyển nhánh cần kiểm chứng, cập nhật mã mới nhất, kiểm tra công cụ/
  biến môi trường cần thiết, lệnh build/kiểm thử theo đúng thứ tự, và
  cách quay lại thư mục/nhánh ban đầu khi cần.
- Nêu rõ đầu ra kỳ vọng (phiên bản, dòng kết luận kiểm thử, mã thoát) và
  phần nào cần gửi lại để đối chiếu; không yêu cầu gửi bí mật, token hay
  dữ liệu thật.
- Kết quả chạy tay chỉ có giá trị cho đúng commit đã kiểm chứng: ghi lại
  nhánh và commit ngắn trong báo cáo; đổi commit là kiểm chứng lại.
- Ưu tiên tự động hóa trong CI; chạy tay là ngoại lệ có lý do, và việc
  lặp lại nhiều lần phải chuyển thành issue tự động hóa.

## 12. Câu hỏi mở

- Số người review tối thiểu và quy tắc tự merge tài liệu nhỏ khi đội ngũ
  mở rộng ngoài chủ dự án.
- Chiến lược merge (squash/merge commit/rebase) và chính sách tự động xóa
  nhánh đã merge trên GitHub.
- Ngưỡng kích thước PR và thời gian CI tối đa chấp nhận được cho từng khu
  vực thay đổi, chốt sau khi có CI thật.
- Quy trình phát hành và hotfix sau MVP (nhánh, thẻ phiên bản, changelog
  phát hành) — chốt ở issue quản lý phát hành riêng.
