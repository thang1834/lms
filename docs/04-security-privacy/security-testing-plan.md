# Kế Hoạch Kiểm Thử Bảo Mật — LMS Center Platform

> Kế hoạch kiểm thử bảo mật cho LMS Center Platform theo khung OWASP
> ASVS và OWASP API Security Top 10, áp dụng cho backend Rust
> (Axum/sqlx/PostgreSQL), web Nuxt 4 và desktop/mobile Tauri 2 với 8 vai
> trò RBAC. Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); kế hoạch
> này định nghĩa cách kiểm chứng các quy tắc trong
> [`security-rules.md`](../04-security-privacy/security-rules.md) ngay từ giai đoạn triển khai
> đầu tiên, và là một phần cổng nghiệm thu MVP trong
> [`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md).
>
> Cập nhật: 16/12/2026. Tài liệu liên quan:
> [`security-rules.md`](../04-security-privacy/security-rules.md) (quy tắc cần kiểm chứng),
> [`rbac-permission-matrix.md`](../04-security-privacy/rbac-permission-matrix.md) (ma trận quyền
> theo vai trò làm căn cứ kỳ vọng), [`test-plan.md`](../05-quality-process/test-plan.md) (chiến
> lược kiểm thử chung), [`backend-rules.md`](../03-backend-data/backend-rules.md),
> [`api-specification.md`](../03-backend-data/api-specification.md) (410 hàng endpoint (406 method+path duy nhất)),
> [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md),
> [`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md).

## 1. Phạm vi, nguyên tắc và môi trường kiểm thử

- **Chỉ kiểm thử trên môi trường của dự án** (local, CI, staging) với
  **dữ liệu thử** dựng theo bộ dữ liệu chuẩn trong
  [`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md) mục 6.
  Không kiểm thử tấn công trên production, không dùng dữ liệu thật của
  học viên/phụ huynh, không thử trên hệ thống của bên thứ ba (nhà cung
  cấp thanh toán, Zalo/SMS/email, AI) ngoài môi trường sandbox của họ.
- Mỗi kịch bản tấn công có: vai trò/tài khoản thử, tiền điều kiện, bước
  thực hiện, kết quả kỳ vọng an toàn, bằng chứng cần lưu. Kịch bản chỉ
  coi là đạt khi hệ thống **chặn** hành vi tấn công và ghi audit/cảnh báo
  khi quy tắc yêu cầu, không chỉ khi giao diện không hiển thị nút bấm.
- Kiểm thử ở tầng API là chính: gọi thẳng endpoint bằng token của vai
  trò thử, bỏ qua giao diện, vì kẻ tấn công thật không bị giới hạn bởi
  giao diện. Kiểm thử giao diện bổ sung cho XSS, CSRF và lưu token.
- Ưu tiên tự động hóa trong CI cho kịch bản hồi quy (phân quyền, IDOR,
  rate limit, webhook, logic tiền/điểm); kiểm thử thủ công tập trung
  vào logic nghiệp vụ và chuỗi tấn công nhiều bước trước mỗi phát hành.
- Mức độ bao phủ tối thiểu: 100% endpoint nhạy cảm (dữ liệu cá nhân,
  tiền, điểm, quyền quản trị, file) có kiểm thử phân quyền và IDOR theo
  vai trò, khớp tiêu chuẩn trong [`test-plan.md`](../05-quality-process/test-plan.md).

## 2. Khung tham chiếu: ASVS và API Security Top 10

Kế hoạch ánh xạ hai khung để không bỏ sót nhóm lỗi:

| Nhóm rủi ro | Trọng tâm trong LMS | Mục kiểm chứng |
| --- | --- | --- |
| Broken Object Level Authorization (BOLA/IDOR) | Đổi id xem điểm, chuyên cần, phiếu lương, file của người khác | Mục 3 |
| Broken Authentication | Chiếm tài khoản, bỏ qua 2FA/OTP, phiên không thu hồi | Mục 4 |
| Broken Object Property Level Authorization | Mass assignment, lộ trường thừa (lương, ghi chú nội bộ) | Mục 3, 10 |
| Unrestricted Resource Consumption | Brute force, spam OTP/thông báo, tải file lớn, gọi AI tốn chi phí | Mục 5, 6 |
| Broken Function Level Authorization | Vai trò thấp gọi endpoint quản trị/duyệt lương | Mục 3 |
| Unrestricted Access to Sensitive Business Flows | Điểm danh hộ, gian lận giảm giá/thanh toán, ghi danh tranh ghế | Mục 7, 8 |
| Server Side Request Forgery (SSRF) | URL import/avatar/webhook trỏ vào mạng nội bộ | Mục 9 |
| Security Misconfiguration | CORS mở, header thiếu, OpenAPI/debug lộ ở production, bí mật trong repo | Mục 10 |
| Improper Inventory Management | Endpoint cũ/không tài liệu, API version cũ còn mở quyền | Mục 10 |
| Unsafe Consumption of APIs | Webhook giả mạo, dữ liệu bên thứ ba không kiểm tra | Mục 8, 9 |

Theo ASVS, các nhóm kiểm chứng tương ứng gồm: xác thực và quản lý phiên,
kiểm soát truy cập, kiểm tra dữ liệu đầu vào và mã hóa đầu ra, mật mã và
bí mật, xử lý lỗi và ghi nhật ký, bảo vệ dữ liệu, cấu hình và triển
khai. Mức ASVS mục tiêu cụ thể là câu hỏi mở mục 13; trước khi chốt,
áp dụng đầy đủ các kịch bản trong tài liệu này cho phạm vi MVP.

## 3. IDOR/BOLA, phân quyền chức năng và thuộc tính

Hệ thống đa trung tâm (ADR-0011): kiểm thử cách ly tenant là bắt buộc — tài
khoản trung tâm A không đọc/sửa/xóa/xuất/tải file dữ liệu trung tâm B qua bất
kỳ endpoint nào (kể cả bulk/export/download), dù biết đúng id. TA chỉ được
điểm danh thay, chấm bài và xem điểm trong lớp phụ trách; kiểm thử TA truy
cập lớp khác và quyền TA chưa duyệt đều bị chặn.

Chuẩn bị hai tài khoản cùng vai trò khác phạm vi cho mỗi vai trò nhạy
cảm (hai phụ huynh, hai giảng viên, hai vận hành hai cơ sở) và một tài
khoản vai trò thấp hơn. Với mỗi endpoint nhận id đối tượng:

- [ ] Tài khoản B đọc bản ghi của A bằng id trong đường dẫn, truy vấn và
  body: kỳ vọng 404, không lộ nội dung hay xác nhận bản ghi tồn tại.
- [ ] Tài khoản B sửa/xóa/duyệt/xuất file bản ghi của A bằng mọi phương
  thức ghi (POST/PUT/PATCH/DELETE) và thao tác hàng loạt: kỳ vọng bị
  chặn, dữ liệu A không đổi, audit ghi nhận khi là thao tác nhạy cảm.
- [ ] Danh sách và tìm kiếm của B không chứa bản ghi ngoài phạm vi kể cả
  khi truyền tham số lọc của A (lớp, cơ sở, học viên khác).
- [ ] Liên kết tải file/URL ký của A dùng bằng phiên B hoặc sau khi hết
  hạn/thu hồi quyền: kỳ vọng bị chặn.
- [ ] Vai trò thấp gọi endpoint quản trị (cấp quyền, duyệt lương, cấu
  hình hệ thống, xuất dữ liệu hàng loạt): kỳ vọng 403/404 theo quy ước,
  không thực thi một phần.
- [ ] **Mass assignment:** gửi thêm trường `role`, `campusId`,
  `tuitionFeeVnd`, `grade`, `paymentStatus`, `createdBy` trong request
  sửa hồ sơ/ghi danh: kỳ vọng trường bị bỏ qua hoặc request bị từ chối,
  giá trị máy chủ không đổi.
- [ ] **Excessive data exposure:** response cho học viên/phụ huynh không
  chứa ghi chú nội bộ, lương, cờ nguy cơ bỏ học, thông tin liên hệ của
  người khác; kiểm tra cả trường lồng nhau và endpoint danh sách.
- [ ] Đổi vai trò/cấp quyền xong, phiên cũ của người bị đổi không còn
  dùng được quyền cũ.

## 4. Xác thực, JWT, phiên và 2FA

- [ ] Đăng nhập sai tài khoản và sai mật khẩu cho cùng mã lỗi, không dò
  được tài khoản tồn tại qua thông điệp hay thời gian phản hồi; quên mật
  khẩu tương tự.
- [ ] Token bị sửa payload (đổi vai trò, đổi id người dùng), sửa chữ ký,
  `alg=none`, nhầm lẫn thuật toán khóa đối xứng/bất đối xứng, khóa ký
  sai, token hết hạn, sai issuer/audience: tất cả bị từ chối 401.
- [ ] Refresh token dùng lại sau rotation: bị từ chối và họ phiên của
  thiết bị bị thu hồi; đăng xuất, đổi mật khẩu, khóa tài khoản, đổi vai
  trò làm refresh token cũ hết hiệu lực.
- [ ] Bỏ qua bước 2FA/OTP bằng cách gọi thẳng endpoint nghiệp vụ với
  phiên chưa hoàn tất xác thực: bị chặn. OTP dùng lại, OTP hết hạn, OTP
  của tài khoản khác, thử OTP quá số lần: bị chặn.
- [ ] Đặt lại mật khẩu bằng liên kết/mã đã dùng, hết hạn hoặc của tài
  khoản khác: bị chặn; đặt lại xong phiên cũ bị thu hồi và chủ tài khoản
  nhận thông báo.
- [ ] Token không xuất hiện trong log, URL, thông báo lỗi; token
  desktop/mobile nằm trong kho bảo mật hệ điều hành, không nằm file
  thường. Cookie phiên có `HttpOnly`, `Secure`, `SameSite` đúng thiết kế.
- [ ] Thao tác nhạy cảm (tắt 2FA, đổi mật khẩu, duyệt lương, xuất dữ
  liệu) yêu cầu xác thực lại/2FA gần thời điểm thao tác khi quy tắc áp
  dụng.

## 5. Brute force, rate limit và lạm dụng tài nguyên

- [ ] Thử mật khẩu hàng loạt theo một tài khoản và theo nhiều tài khoản
  từ một IP: rate limit/khóa-chậm dần kích hoạt, trả 429 đúng quy ước,
  cảnh báo vận hành, người dùng thật vẫn có đường khôi phục.
- [ ] Gửi OTP/quên mật khẩu/đăng ký lặp lại: giới hạn theo tài khoản,
  số điện thoại/email và IP; không gửi được tin nhắn hàng loạt gây chi
  phí hoặc quấy rối.
- [ ] Xoay header `X-Forwarded-For` giả không né được rate limit khi
  proxy tin cậy chưa cấu hình cho header đó.
- [ ] Endpoint tốn chi phí (gửi thông báo, xuất file, AI, xác minh chứng
  chỉ công khai) có giới hạn riêng; vượt giới hạn không làm sập dịch vụ
  cho người dùng khác.
- [ ] Phân trang/lọc không cho tải toàn bộ dữ liệu một lần: `perPage`
  vượt tối đa bị chặn về giới hạn, sắp xếp/lọc ngoài allowlist bị từ chối.

## 6. Tải file lên và xử lý media

- [ ] Đổi đuôi file và `Content-Type` giả (script/HTML/SVG đội lốt ảnh,
  PDF): kiểm tra nội dung thật chặn hoặc xử lý an toàn, file không thực
  thi được, không XSS khi người khác mở.
- [ ] File quá dung lượng, quá nhiều file, zip chứa đường dẫn thoát thư
  mục (path traversal), zip giải nén phình to (zip bomb): bị chặn, không
  ghi ngoài thư mục lưu trữ.
- [ ] Tên file chứa ký tự đường dẫn, ký tự điều khiển, tên trùng: hệ
  thống sinh tên lưu trữ riêng, không ghi đè file người khác.
- [ ] Import Excel/CSV chứa công thức độc, dòng trùng, học viên ngoài
  phạm vi: báo lỗi từng dòng, không tạo dữ liệu vượt quyền; file xuất
  mở bằng Excel không thực thi công thức từ dữ liệu người dùng.
- [ ] Ảnh/video/ghi âm độc hại hoặc định dạng lạ không làm sập worker xử
  lý media; lỗi xử lý trả thông điệp an toàn, không lộ đường dẫn máy chủ.
- [ ] File cá nhân không truy cập được bằng đường dẫn đoán, không liệt
  kê được thư mục lưu trữ, URL ký hết hạn đúng thời hạn.

## 7. Logic nghiệp vụ và race condition

Kiểm chứng các luồng tiền, ghế, điểm danh và lương bằng yêu cầu song
song và bỏ qua bước giao diện:

- [ ] **Ghi danh tranh ghế cuối:** hai yêu cầu song song cho một ghế còn
  lại chỉ một thành công, sĩ số không vượt tối đa, người còn lại nhận
  lỗi rõ ràng.
- [ ] **Giảm giá:** áp mã nhiều lần song song, mã hết hạn, mã ngoài phạm
  vi khoá học, sửa giá trong request, số tiền âm/bằng không bất thường:
  máy chủ tính lại và chặn, lượt dùng mã không vượt giới hạn.
- [ ] **Thanh toán:** bỏ qua bước thanh toán gọi thẳng kích hoạt ghi
  danh, gửi lại yêu cầu tạo đơn cùng idempotency key, sửa số tiền/mã
  đơn: không kích hoạt hai lần, không kích hoạt khi chưa có webhook hợp lệ.
- [ ] **Điểm danh hộ:** dùng QR của học viên khác, quét lại QR cũ/hết
  hạn, điểm danh cho buổi không thuộc lớp, sửa điểm danh sau buổi không
  lý do: bị chặn hoặc ghi audit kèm người duyệt theo quy tắc.
- [ ] **Bảng lương:** sửa giờ dạy sau khi chốt kỳ, duyệt lương hai lần
  song song, giảng viên xem/sửa phiếu lương người khác: bị chặn, số
  tiền tính ở máy chủ từ dữ liệu chấm công đã duyệt.
- [ ] **Điểm số:** sửa điểm sau công bố không qua quy trình phúc khảo,
  gửi điểm ngoài thang, học viên tự gửi điểm cho mình: bị chặn và audit.
- [ ] **Chuyển lớp/bảo lưu:** yêu cầu song song hai lần, bảo lưu vượt số
  tiền đã đóng, chuyển tới lớp đã đầy: transaction giữ nhất quán, không
  nhân đôi học phí bảo lưu.
- [ ] Gửi lại mọi thao tác ghi quan trọng (bấm hai lần, job chạy lại,
  webhook gửi lại) không nhân đôi tác dụng phụ.

## 8. Webhook giả mạo và tích hợp bên ngoài

- [ ] Webhook thanh toán sai chữ ký, thiếu chữ ký, sửa số tiền/mã đơn,
  phát lại webhook cũ, webhook cho đơn không tồn tại: không kích hoạt
  ghi danh, ghi nhật ký và cảnh báo khi lặp lại.
- [ ] Webhook hợp lệ gửi hai lần chỉ xử lý một lần; đối soát phát hiện
  đơn treo, sai nội dung chuyển khoản, số tiền lệch.
- [ ] Phản hồi từ dịch vụ ngoài chứa dữ liệu bất thường (trường thừa,
  HTML/script, số âm, thời gian sai) không làm hỏng dữ liệu nội bộ hay
  mở quyền truy cập.
- [ ] Khóa API/webhook secret không xuất hiện trong log, lỗi trả về,
  OpenAPI hay tài liệu; luân chuyển khóa không làm gián đoạn xử lý hợp lệ.

## 9. SSRF, XSS, CSRF, SQLi và NoSQLi

- [ ] **SSRF:** URL người dùng cung cấp (import từ liên kết, ảnh từ URL,
  webhook đích, nhúng tài liệu) trỏ tới địa chỉ nội bộ, metadata máy
  chủ, giao thức lạ, chuyển hướng sang host nội bộ: bị chặn theo
  allowlist, giới hạn dung lượng và thời gian tải.
- [ ] **XSS:** nhập payload script vào nhận xét, tên, mô tả khoá học,
  nội dung trình soạn thảo, tên file: hiển thị cho vai trò khác không
  thực thi, kể cả qua thông báo email và file xuất HTML/PDF.
- [ ] **CSRF:** trang ngoài gửi yêu cầu ghi kèm cookie phiên tới đổi mật
  khẩu, cấp quyền, duyệt lương: bị chặn bởi SameSite/token CSRF/kiểm tra
  Origin theo thiết kế.
- [ ] **SQLi:** tham số lọc, tìm kiếm, sắp xếp, id chứa ký tự đặc biệt và
  payload chèn SQL: truy vấn sqlx tham số hóa, allowlist cột sắp xếp,
  lỗi trả về không lộ SQL/stack trace. Không có cơ sở dữ liệu NoSQL
  trong thiết kế hiện tại; nếu sau này thêm, áp dụng cùng nguyên tắc
  tham số hóa và kiểm tra kiểu dữ liệu cho truy vấn NoSQLi.
- [ ] **CORS/header:** origin ngoài allowlist không đọc được response có
  xác thực; header bảo mật có mặt trên web/API; trang quản trị không
  nhúng iframe từ origin lạ (clickjack).
- [ ] **Open redirect:** tham số chuyển hướng sau đăng nhập trỏ ra ngoài
  bị chặn về đường dẫn nội bộ.

## 10. Cấu hình sai, lộ thông tin và tồn kho endpoint

- [ ] Production không lộ stack trace, thông tin phiên bản chi tiết,
  endpoint debug/diagnostic, OpenAPI nội bộ ngoài quyết định đã chốt.
- [ ] Mọi endpoint trong OpenAPI khớp danh mục 410 hàng endpoint (406 method+path duy nhất) và issue giai
  đoạn; endpoint không tài liệu, version cũ, route thử nghiệm còn sót bị
  phát hiện và đóng hoặc ghi nhận có chủ đích.
- [ ] Bí mật không nằm trong repo, lịch sử git, ảnh chụp, log CI; kiểm tra
  rò rỉ bí mật trong CI chạy trên PR. Phụ thuộc có lỗ hổng đã biết được
  quét bằng `cargo audit`/`npm audit` và xử lý theo mức độ.
- [ ] Lỗi 401/403/404/429 nhất quán, không phân biệt "không tồn tại" và
  "không có quyền" theo cách dò được dữ liệu; mã lỗi tiếng Anh ổn định.
- [ ] Sao lưu và file xuất không nằm ở vị trí công khai; khôi phục sao
  lưu trên staging không làm sống lại tài khoản/phiên đã thu hồi ngoài ý
  muốn.

## 11. Mức độ nghiêm trọng và cổng phát hành

| Mức | Định nghĩa ví dụ | Điều kiện phát hành |
| --- | --- | --- |
| Nghiêm trọng | Chiếm tài khoản quản trị, xem/sửa dữ liệu trẻ em hàng loạt, giả mạo thanh toán, lộ bí mật hệ thống | Chặn phát hành; vá và kiểm tra lại trước mọi bản dựng phát hành |
| Cao | IDOR một bản ghi nhạy cảm, vượt quyền vai trò, bỏ qua 2FA, XSS lưu trữ ở trang quản trị | Chặn phát hành MVP/tính năng liên quan |
| Trung bình | Rate limit yếu, lộ trường dữ liệu ít nhạy cảm, CSRF thao tác ít quan trọng | Vá trước phát hành hoặc hoãn có quyết định chủ dự án, issue và biện pháp giảm thiểu |
| Thấp | Header thiếu, thông điệp lỗi thừa chi tiết không nhạy cảm | Ghi issue, xử lý theo ưu tiên, không chặn phát hành |

Không phát hành khi còn lỗi nghiêm trọng/cao chưa vá hoặc chưa kiểm tra
lại, khi kiểm thử bảo mật của phạm vi phát hành chưa chạy trên đúng
commit phát hành, hoặc khi bằng chứng kiểm thử gắn với bản dựng cũ.
Quyết định hoãn lỗi trung bình phải ghi người quyết định, lý do, biện
pháp giảm thiểu và hạn xử lý trong issue.

## 12. Ghi nhận, bằng chứng và sửa/kiểm tra lại

Quy trình cho mỗi lỗi bảo mật phát hiện được:

1. **Ghi nhận riêng tư:** tạo issue nội bộ/riêng tư hoặc kênh đã chốt,
   không đăng chi tiết khai thác nơi công khai trước khi vá. Ghi vai trò
   thử, endpoint, tiền điều kiện, bước tái hiện bằng dữ liệu thử, kết
   quả thực tế và kỳ vọng, mức độ nghiêm trọng đề xuất.
2. **Bằng chứng đã che dữ liệu nhạy cảm:** che token, cookie, mật khẩu,
   OTP, khóa bí mật, SĐT/email/địa chỉ và mọi dữ liệu học viên thật
   trong ảnh chụp, HAR, log đính kèm; chỉ giữ phần chứng minh lỗi
   (phương thức, đường dẫn, vai trò, mã trạng thái, id dữ liệu thử).
   Kiểm tra lại file đính kèm trước khi gửi.
3. **Phân loại và sửa:** xác nhận tái hiện được, tìm nguyên nhân gốc,
   rà soát endpoint/luồng tương tự, sửa theo
   [`security-rules.md`](../04-security-privacy/security-rules.md), bổ sung kiểm thử hồi quy tự
   động cho đúng kịch bản lỗi.
4. **Kiểm tra lại:** người kiểm thử chạy lại kịch bản gốc và biến thể
   gần (vai trò khác, phương thức khác, id khác) trên bản dựng đã vá;
   chỉ đóng issue khi bằng chứng kiểm tra lại gắn đúng commit.
5. **Hậu kiểm:** nếu lỗi từng chạm dữ liệu/bí mật thật, xử lý thu hồi/
   luân chuyển và thông báo theo [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md)
   mục 9; ghi bài học vào issue và cập nhật checklist kiểm thử nếu cần.

Nhịp kiểm thử: kiểm thử tự động phân quyền/IDOR/logic chạy trong CI mỗi
PR; rà soát thủ công theo tài liệu này trước nghiệm thu mỗi giai đoạn
GĐ1–GĐ3 và trước phát hành MVP; kiểm thử xâm nhập độc lập là câu hỏi mở
mục 13 khi hệ thống chuẩn bị dữ liệu thật.

## 13. Câu hỏi mở

- Mức ASVS mục tiêu chính thức (ví dụ L2 cho toàn hệ thống, cao hơn cho
  quản trị/tài chính) và công cụ quét tự động bổ sung ngoài CI hiện dự kiến.
- Có thuê kiểm thử xâm nhập độc lập trước khi nhập dữ liệu thật không,
  phạm vi và thời điểm.
- Kênh tiếp nhận báo cáo lỗ hổng từ người ngoài và chính sách công bố
  sau khi vá.
- Ngưỡng rate limit và cảnh báo cụ thể để kiểm thử đạt/không đạt đo được,
  chốt cùng cấu hình vận hành ở GĐ1.


## Bổ sung từ review liên phòng ban

Cần threat model riêng cho thanh toán, điểm danh QR, video, AI, tài khoản phụ huynh, tạo hàng loạt tài khoản; chốt mức OWASP ASVS mục tiêu và thời điểm kiểm thử xâm nhập độc lập.


## Mức ASVS và kiểm thử xâm nhập đã chốt (16/12/2026)

Mục tiêu **OWASP ASVS Level 3** cho hệ thống. Kiểm thử xâm nhập độc lập trước
khi bán cho trung tâm khách hàng đầu tiên, lặp lại hằng năm hoặc sau thay đổi
lớn về xác thực/thanh toán/dữ liệu trẻ em.

## Sổ đăng ký đợt kiểm thử & diễn tập (tính năng 84, 21/12/2026)

Đã triển khai sổ đăng ký theo trung tâm (migration
`0115_security_testing`, trang `/dashboard/security-testing`): đợt
kiểm thử bảo mật theo sáu loại (pentest, quét lỗ hổng, rà soát ASVS,
phân quyền/IDOR, kiểm toán phụ thuộc, rà soát mã), phát hiện kèm hạn
khắc phục theo mức độ (mặc định nghiêm trọng 7, cao 30, trung bình
90, thấp 180, thông tin 365 ngày) và theo dõi quá hạn, vòng đời khắc
phục, cùng diễn tập khôi phục cấp trung tâm (RTO mặc định 120 phút,
chu kỳ 92 ngày). Đây là sổ ghi kết quả sau khi kiểm thử/diễn tập ở
máy cục bộ/CI/staging — hệ thống không tự chạy pentest, không quét,
không khôi phục sao lưu thật và không kiểm thử trên production;
bằng chứng sao lưu/khôi phục toàn CSDL vẫn ở sổ cấp nền tảng
(migration `0066`). Hạn khắc phục, loại đợt/diễn tập và phân quyền
SA/AM là giả định chờ chủ dự án chốt.
