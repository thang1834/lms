# Tiêu Chí Nghiệm Thu MVP — LMS Center Platform

> Tiêu chí nghiệm thu cho MVP của LMS Center Platform: GĐ0 (chuẩn hoá
> quyết định), GĐ1 (nền tảng, auth/RBAC), GĐ2 (dữ liệu nền), GĐ3 (lớp/
> lịch/ghi danh, điểm danh/đánh giá) cộng thông báo tối thiểu, trên web
> Nuxt 4 trước; desktop/mobile Tauri 2 ra mắt sau MVP. Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); tài liệu này định nghĩa "xong" để khi
> triển khai, mỗi giai đoạn được nghiệm thu bằng bằng chứng kiểm chứng
> được, không bằng cảm nhận.
>
> Cập nhật: 16/12/2026. Kế hoạch và trạng thái theo dõi tại GitHub
> Project #12 và các issue giai đoạn. Tài liệu liên quan:
> [`requirements.md`](../01-product/requirements.md), [`architecture.md`](../03-backend-data/architecture.md),
> [`api-specification.md`](../03-backend-data/api-specification.md) (410 hàng endpoint (406 method+path duy nhất)),
> [`backend-rules.md`](../03-backend-data/backend-rules.md), [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md),
> [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md),
> [`user-flows.md`](../01-product/user-flows.md), [`test-plan.md`](../05-quality-process/test-plan.md),
> [`security-rules.md`](../04-security-privacy/security-rules.md),
> [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md),
> [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md),
> [`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md).

## 1. Phạm vi MVP và nguyên tắc nghiệm thu

Phạm vi MVP giữ đúng GĐ0–GĐ3 cộng thông báo tối thiểu. Tính năng thuộc
103 mục trên Project chỉ vào MVP khi được đánh dấu ưu tiên P0 và thuộc
các giai đoạn trên; tính năng GĐ4 trở đi (học tập chuyên sâu, tài chính
đầy đủ, bảng lương, khảo thí, đồ án, AI, desktop/mobile) **không** là
điều kiện nghiệm thu MVP, kể cả khi đã có thiết kế trong tài liệu.

Nguyên tắc nghiệm thu:

1. **Nghiệm thu theo hành vi quan sát được**: mỗi tiêu chí viết dạng
   điều kiện kiểm chứng được (ai làm gì, dữ liệu nào, kết quả gì), kèm
   bằng chứng: kiểm thử tự động xanh trên đúng commit, kịch bản UAT chạy
   trên môi trường staging, ảnh chụp hoặc nhật ký hệ thống.
2. **Đúng commit, đúng môi trường**: kết quả nghiệm thu gắn với commit/
   bản dựng cụ thể trên staging giống production; đổi code sau nghiệm
   thu thì nghiệm thu lại phần bị chạm.
3. **Bảo mật và quyền riêng tư là cổng chặn**, không phải hạng mục cộng
   điểm: lỗi nghiêm trọng theo [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md)
   chặn phát hành dù tính năng chạy đúng.
4. **Không nghiệm thu bằng dữ liệu thật**: mọi kịch bản dùng bộ dữ liệu
   thử chuẩn mục 6; dữ liệu học viên/phụ huynh thật chỉ vào hệ thống sau
   khi MVP đạt cổng phát hành và có quy trình nhập liệu riêng.
5. **Phần chưa đạt ghi nợ tường minh**: hạng mục hoãn phải có issue, mức
   ưu tiên và quyết định của chủ dự án; không ghi "xong" cho phần mới
   làm một nửa.

Quy ước chung mọi giai đoạn: định danh/comment code tiếng Anh, chuỗi
hiển thị tiếng Việt qua i18n; bảng dữ liệu mặc định 20 dòng/trang, chọn
20/50/100; API `/api/v1` envelope thống nhất, mã lỗi tiếng Anh; 8 vai
trò RBAC kiểm quyền theo phạm vi dữ liệu; thời gian lưu UTC, hiển thị
Asia/Ho_Chi_Minh.

## 2. GĐ0 — Chuẩn hoá quyết định

Mục tiêu: khóa các quyết định nền để code không phải làm lại. GĐ0 đạt khi:

- [ ] ADR nền tảng đã chốt và nhất quán: backend Rust Axum/sqlx/
  PostgreSQL (ADR-0008), đa nền tảng web/desktop/mobile (ADR-0009),
  Clean Architecture thực dụng modular monolith (ADR-0010), RBAC 8 vai
  trò (ADR-0002), audit fields/soft delete (ADR-0005), Nuxt 4/Nuxt UI v4
  (ADR-0006), trạng thái UI/editor/phân trang (ADR-0007).
- [ ] Tài liệu lõi không mâu thuẫn nhau về số liệu chốt: 8 vai trò, 103
  tính năng, 410 hàng endpoint (406 method+path duy nhất), MVP GĐ0–GĐ3 + thông báo tối thiểu, bảng mặc
  định 20 dòng/trang; liên kết tương đối trong `docs/` trỏ đúng file.
- [ ] Project #12 phản ánh đúng kế hoạch: epic và issue GĐ0–GĐ9, item
  tính năng/API có giai đoạn, nền tảng, ưu tiên; tiêu đề item API là
  tiêu đề mô tả, method/path ở cột riêng.
- [ ] Quy tắc làm việc đã có văn bản: [`conventions.md`](../05-quality-process/conventions.md),
  [`backend-rules.md`](../03-backend-data/backend-rules.md), [`security-rules.md`](../04-security-privacy/security-rules.md),
  [`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md),
  [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md) và tài liệu này.
- [ ] Câu hỏi mở chặn GĐ1 đã được chủ dự án chốt hoặc ghi thành issue có
  người quyết định: nhà cung cấp lưu trữ file, chính sách 2FA theo vai trò,
  môi trường staging/production. (Kênh thông báo tối thiểu đã chốt email +
  Zalo OA theo ADR-0011.)

Bằng chứng: repo tài liệu tại commit nghiệm thu, Project #12 tại thời
điểm nghiệm thu, danh sách câu hỏi mở còn lại kèm issue.

## 3. GĐ1 — Nền tảng, auth và RBAC

Mục tiêu: khung hệ thống chạy được an toàn trước khi có nghiệp vụ lớp học.

### 3.1. Nền tảng kỹ thuật

- [ ] Monorepo dựng theo cấu trúc đích: backend Rust modular monolith,
  web Nuxt 4, gói giao diện/API client dùng chung; desktop/mobile chưa
  bắt buộc trong MVP nhưng không có quyết định nào chặn Tauri 2 sau này.
- [ ] Backend có health check tách liveness/readiness, log cấu trúc kèm
  `request_id`, metric lỗi/độ trễ cơ bản, OpenAPI sinh từ code bằng
  `utoipa`, client TypeScript sinh từ OpenAPI.
- [ ] PostgreSQL + sqlx migration đánh số tăng dần; migration chạy được
  từ cơ sở dữ liệu trống và trên bản sao dữ liệu thử; sao lưu tự động và
  diễn tập khôi phục ít nhất một lần trên staging.
- [ ] CI chạy trên PR và cổng merge theo
  [`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md): format, lint,
  typecheck, kiểm thử, quét phụ thuộc và rò rỉ bí mật; chỉ merge từ run
  đã kết thúc xanh trên đúng head commit.
- [ ] Cấu hình theo môi trường bằng biến môi trường/kho bí mật; không bí
  mật trong repo; staging tách dữ liệu và bí mật khỏi production.

### 3.2. Tài khoản, xác thực, phân quyền

- [ ] Đăng ký, xác thực OTP, kích hoạt bằng mã mời, đăng nhập, quên/đặt
  lại/đổi mật khẩu, làm mới phiên (refresh rotation), đăng xuất thu hồi
  phiên phía máy chủ, xem/thu hồi phiên theo thiết bị.
- [ ] Tạo tài khoản học viên lẻ và tạo hàng loạt theo lớp từ Excel với
  kiểm tra trùng, báo lỗi từng dòng, không tạo vượt phạm vi người tạo;
  liên kết phụ huynh–học viên qua xác minh đã chốt.
- [ ] Mật khẩu Argon2id; JWT access token ngắn hạn, cố định thuật toán,
  kiểm tra hạn/issuer/audience; khóa/chậm dần và rate limit đăng nhập,
  OTP, quên mật khẩu theo [`security-rules.md`](../04-security-privacy/security-rules.md).
- [ ] 2FA bắt buộc cho `SUPER_ADMIN` và `ACADEMIC_MANAGER`; phiên chưa
  qua 2FA không gọi được endpoint nghiệp vụ; bật/tắt/đặt lại 2FA có xác
  thực lại và audit log.
- [ ] Dynamic RBAC 8 vai trò, quyền `resource:action`, kiểm tra ở backend
  theo phạm vi dữ liệu; ngoài phạm vi trả 404; ma trận quyền khớp
  [`architecture.md`](../03-backend-data/architecture.md) và có kiểm thử IDOR hai tài khoản
  cho endpoint nhạy cảm của giai đoạn.
- [ ] Audit log cho đăng nhập, đổi mật khẩu, 2FA, cấp/thu hồi quyền;
  6 audit fields và soft delete trên bảng đã tạo.

## 4. GĐ2 — Dữ liệu nền

Mục tiêu: dữ liệu gốc để xếp lớp được, quản trị được theo phạm vi cơ sở.

- [ ] Quản lý môn học/lĩnh vực đào tạo, khoá học/chương/bài giảng/tài
  liệu ở mức dữ liệu nền: tạo, sửa, xóa mềm, tìm kiếm, phân trang 20
  dòng/trang, lọc/sắp xếp theo allowlist.
- [ ] Quản lý cơ sở và phòng học (loại phòng, sức chứa) với chống trùng
  lịch phòng ở mức dữ liệu nền; xóa mềm không phá vỡ lịch sử lớp đã xếp.
- [ ] Hồ sơ người dùng theo vai trò (giảng viên, trợ giảng, vận hành,
  giám khảo, học viên, phụ huynh) đúng phạm vi xem/sửa; không lộ thông
  tin liên hệ ngoài phạm vi.
- [ ] Tải tài liệu/ảnh lên theo quy tắc file: kiểm tra nội dung thật,
  giới hạn dung lượng, URL truy cập ký hết hạn theo quyền; file không
  công khai đoán được.
- [ ] Import/export Excel cho dữ liệu nền thuộc phạm vi giai đoạn: mẫu
  file rõ ràng, báo lỗi từng dòng, chống công thức độc khi xuất, ghi
  audit cho xuất dữ liệu cá nhân.
- [ ] Cấu hình hệ thống tối thiểu cho vận hành (thông tin trung tâm,
  kênh thông báo) chỉ `SUPER_ADMIN` sửa, có audit; bí mật tích hợp
  không hiển thị lại sau khi lưu.

## 5. GĐ3 — Lớp, lịch, ghi danh, điểm danh, đánh giá và thông báo tối thiểu

### 5.1. Lớp học, lịch học, ghi danh

- [ ] Tạo lớp từ khoá học: giảng viên chính, trợ giảng tùy chọn, vận
  hành lớp phụ trách, cơ sở/phòng hoặc liên kết học online, sĩ số tối đa.
- [ ] Lịch lặp linh hoạt (một hoặc nhiều buổi/tuần) sinh đúng số buổi
  học; dời buổi, đổi phòng/liên kết, hủy buổi kèm lý do; chống trùng
  phòng và trùng giảng viên/trợ giảng trong cùng khung giờ.
- [ ] Ghi danh học viên vào lớp kiểm tra sĩ số và trùng ghi danh trong
  transaction; hai yêu cầu song song tranh ghế cuối chỉ một thành công.
  Chuyển lớp/bảo lưu chỉ thuộc MVP nếu được đánh dấu P0 trên Project,
  khi đó phải có tính lại học phí bảo lưu ở máy chủ và audit.
- [ ] Học viên/phụ huynh xem lịch học của mình/con mình; giảng viên/trợ
  giảng/vận hành xem lịch trong phạm vi phụ trách; ngoài phạm vi trả 404.

### 5.2. Điểm danh và đánh giá

- [ ] Giảng viên/trợ giảng điểm danh buổi học (có mặt, vắng, đi muộn)
  cho lớp phụ trách; sửa điểm danh sau buổi cần lý do và ghi audit;
  điểm danh QR (nếu thuộc P0) dùng mã một lần hết hạn ngắn gắn buổi học.
- [ ] Chấm công giảng viên check-in/check-out ca dạy; cảnh báo giảng
  viên chưa check-in sau ngưỡng cấu hình gửi cho vận hành/quản lý.
- [ ] Nhận xét buổi học của giảng viên và ghi chú chăm sóc của vận hành
  gửi tới phụ huynh đúng phạm vi; ghi chú nội bộ không lộ cho phụ huynh/
  học viên qua API.
- [ ] Đánh giá buổi học/giảng viên ở mức tối thiểu thuộc giai đoạn: học
  viên đánh giá sau buổi theo quy tắc ẩn danh đã chốt, quản lý xem tổng
  hợp trong phạm vi; điểm đánh giá không sửa được sau khi gửi trừ quy
  trình phúc khảo đã chốt.

### 5.3. Thông báo tối thiểu

Thông báo tối thiểu của MVP gồm các sự kiện vận hành không thể thiếu,
gửi qua kênh đã chốt ở GĐ0 (trong ứng dụng và ít nhất một kênh ngoài
như email/Zalo/SMS tùy quyết định), có nhật ký gửi và trạng thái giao:

- [ ] Nhắc lịch học trước buổi và thông báo dời/hủy buổi, đổi phòng/
  liên kết tới học viên, phụ huynh, giảng viên liên quan.
- [ ] Báo vắng/đi muộn sau điểm danh tới phụ huynh của học viên vắng và
  vận hành lớp; không gửi danh sách vắng của cả lớp cho phụ huynh.
- [ ] Nhận xét buổi học gửi phụ huynh/học viên sau khi giảng viên lưu.
- [ ] Cảnh báo giảng viên muộn/chưa check-in tới vận hành và quản lý.
- [ ] Thông báo tài khoản: kích hoạt, đặt lại mật khẩu, thay đổi 2FA/
  quyền; nội dung không chứa mật khẩu, OTP dùng lại được hay dữ liệu
  của người khác.
- [ ] Gửi thông báo qua hàng đợi bền vững (outbox/job), thử lại có giới
  hạn và backoff, không gửi trùng khi job chạy lại; lỗi kênh ngoài
  không làm hỏng thao tác nghiệp vụ gốc.

## 6. Dữ liệu thử chuẩn

Bộ dữ liệu thử dựng bằng seed/factory, dùng chung cho kiểm thử tự động,
UAT và diễn tập khôi phục; không dùng dữ liệu thật của học viên/phụ huynh:

- **Tổ chức:** ít nhất 2 cơ sở, mỗi cơ sở có phòng lý thuyết và phòng
  lab với sức chứa khác nhau, để kiểm chứng phạm vi theo cơ sở và chống
  trùng phòng.
- **Tài khoản:** đủ 8 vai trò; mỗi vai trò nhạy cảm có ít nhất 2 tài
  khoản cùng vai trò khác phạm vi (hai giảng viên hai lớp, hai phụ
  huynh hai con, hai vận hành hai cơ sở) để kiểm thử IDOR hai tài khoản.
- **Đào tạo:** ít nhất 2 lĩnh vực/môn, khoá học có chương/bài giảng/tài
  liệu, lớp offline, lớp online và lớp hybrid; lớp có trợ giảng và lớp
  không trợ giảng; lớp gần đầy để thử tranh ghế cuối.
- **Lịch:** lịch một buổi/tuần, lịch nhiều buổi/tuần, buổi đã dời, buổi
  đã hủy, buổi trùng phòng/trùng giảng viên cố ý để kiểm tra chặn lưu.
- **Con người:** học viên chưa thành niên có phụ huynh liên kết, học
  viên trưởng thành không phụ huynh, phụ huynh có hai con, học viên
  thuộc hai lớp; tên/SĐT/email đều là dữ liệu giả rõ ràng.
- **Điểm danh/đánh giá:** buổi đã điểm danh đủ trạng thái có mặt/vắng/
  đi muộn, buổi chưa điểm danh, giảng viên check-in muộn, nhận xét buổi
  học và ghi chú nội bộ để kiểm chứng không lộ ghi chú nội bộ.
- **Biên và lỗi:** tài khoản bị khóa, phiên hết hạn, mã mời hết hạn,
  file import có dòng lỗi/trùng, mã giảm giá không thuộc MVP thì không
  đưa vào dữ liệu nghiệm thu MVP.

Seed phải chạy lại được từ cơ sở dữ liệu trống, cho kết quả xác định
(id/tên cố định hoặc tra cứu được), và có hướng dẫn đặt lại dữ liệu thử
trên staging mà không chạm production.

## 7. Kịch bản UAT theo vai trò

Mỗi kịch bản chạy trên staging bằng dữ liệu thử chuẩn, ghi kết quả đạt/
không đạt, bằng chứng và lỗi phát sinh thành issue. Kịch bản âm (cố làm
sai quyền) bắt buộc ngang kịch bản dương.

| Vai trò | Kịch bản đạt tối thiểu |
| --- | --- |
| `SUPER_ADMIN` | Tạo cơ sở/phòng, cấp vai trò, bật 2FA, xem audit log; không xem được mật khẩu/token của bất kỳ ai; xuất dữ liệu có audit |
| `ACADEMIC_MANAGER` | Tạo khoá học/lớp/lịch nhiều buổi/tuần, phân công giảng viên/trợ giảng, dời buổi; bị chặn khi trùng phòng/giảng viên; không sửa được bảng lương (ngoài MVP) |
| `CLASS_COORDINATOR` | Xem bảng ca học hôm nay trong cơ sở phụ trách, nhận cảnh báo giảng viên muộn, ghi chú chăm sóc gửi phụ huynh; không xem lớp cơ sở khác |
| `TEACHER` | Check-in ca dạy, điểm danh lớp phụ trách, lưu nhận xét buổi học; không điểm danh/sửa điểm lớp không phụ trách (404) |
| `TA` | Hỗ trợ điểm danh/xem lịch lớp được phân công; không có quyền của giảng viên chính ngoài phân công |
| `EXAMINER` | Chỉ truy cập phạm vi được mời; trong MVP nếu chưa có đồ án thì tài khoản đăng nhập được nhưng không thấy dữ liệu lớp học không liên quan |
| `STUDENT` | Kích hoạt tài khoản, xem lịch/buổi học của mình, nhận thông báo; đổi id xem lớp/học viên khác bị 404; không tự sửa điểm danh/điểm |
| `PARENT` | Xem chuyên cần, nhận xét, lịch của con đã liên kết; không xem được con của phụ huynh khác; gỡ liên kết sai quy trình bị chặn |

Kịch bản xuyên vai trò bắt buộc: dời buổi học thì học viên/phụ huynh/
giảng viên nhận thông báo; học viên vắng thì phụ huynh nhận báo vắng
của riêng con mình; giảng viên chưa check-in thì vận hành nhận cảnh
báo; hai ghi danh song song tranh ghế cuối chỉ một thành công; phiên
hết hạn/thu hồi thì API trả 401 và giao diện đưa về đăng nhập.

## 8. Điều kiện chặn phát hành MVP

MVP **không phát hành** khi còn bất kỳ điều kiện nào sau đây:

1. Lỗi bảo mật mức nghiêm trọng/cao chưa vá hoặc chưa kiểm tra lại theo
   [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md), gồm IDOR xem/
   sửa dữ liệu người khác, vượt quyền vai trò, giả mạo webhook, lộ bí
   mật, file cá nhân công khai.
2. Kiểm thử tự động của phạm vi MVP đỏ trên commit phát hành, hoặc CI
   chưa kết thúc/không đúng head commit; merge qua CI đỏ không có quyết
   định tường minh của chủ dự án.
3. Kịch bản UAT mục 7 còn kịch bản bắt buộc không đạt mà chưa có quyết
   định hoãn kèm issue và đánh giá rủi ro của chủ dự án.
4. Migration không chạy được từ trống hoặc trên bản sao dữ liệu thử,
   không có sao lưu/khôi phục đã diễn tập, hoặc migration đã phát hành
   bị sửa ngược.
5. Dữ liệu trẻ em/phụ huynh hiển thị ngoài phạm vi liên kết, thông báo
   gửi nhầm người nhận, hoặc chưa có văn bản đồng ý/điều khoản tối thiểu
   theo [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md).
6. Thông báo tối thiểu gửi trùng hàng loạt, mất thông báo dời/hủy buổi,
   hoặc nhật ký gửi không truy vết được người nhận/nội dung/thời gian.
7. Không có đường quay lui/ tắt tính năng khi phát hành lỗi, không có
   người chịu trách nhiệm vận hành và kênh tiếp nhận sự cố trong những
   ngày đầu.

Điều kiện không chặn nhưng phải ghi nợ: lỗi giao diện nhỏ không ảnh
hưởng nghiệp vụ, tính năng P1/P2 chưa làm, tối ưu hiệu năng chưa đạt
mục tiêu nhưng không ảnh hưởng vận hành buổi học; tất cả có issue và ưu
tiên trên Project #12.

## 9. Biên bản nghiệm thu

Mỗi giai đoạn và MVP tổng thể có biên bản ngắn ghi trong issue giai đoạn
hoặc tài liệu phát hành: commit/bản dựng, môi trường, bộ dữ liệu thử,
kịch bản đã chạy và kết quả, lỗi còn mở theo mức độ, quyết định đạt/
hoãn của chủ dự án, việc phải làm trước phát hành. Không có biên bản thì
chưa coi là nghiệm thu, kể cả khi hệ thống "trông chạy được".

## 10. Câu hỏi mở

- Chi phí và giới hạn gửi email/Zalo OA (kênh MVP đã chốt theo ADR-0011)
  cần chốt ở GĐ0; SMS/push để sau MVP.
- Điểm danh QR và chuyển lớp/bảo lưu có thuộc P0 của GĐ3 hay để giai
  đoạn sau; quyết định ghi trên Project #12.
- Ngưỡng cảnh báo giảng viên muộn, thời điểm báo vắng sau điểm danh và
  thời điểm nhắc lịch: cấu hình mặc định cần chủ dự án chốt.
- Tiêu chí hiệu năng nghiệm thu trên staging (số lớp/học viên đồng thời
  giả định) để kiểm thử tải đúng quy mô trung tâm dự kiến.


## Phạm vi MVP chốt 16/12/2026

MVP gồm đầy đủ tính năng cốt lõi vận hành trung tâm và quản lý tenant/gói
dịch vụ cho công ty chủ quản. Tính năng nâng cao dùng AI chuyển phase sau,
không phải điều kiện nghiệm thu MVP.
