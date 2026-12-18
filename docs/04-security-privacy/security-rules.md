# Quy Tắc Bảo Mật — LMS Center Platform

> Quy tắc bảo mật bắt buộc khi thiết kế và triển khai LMS Center Platform:
> backend Rust (Axum + Tokio + sqlx + PostgreSQL, modular monolith theo
> ADR-0010), web Nuxt 4, desktop/mobile Tauri 2, 8 vai trò RBAC, 103 tính
> năng và 410 hàng endpoint (406 method+path duy nhất) trong danh mục hiện tại. Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); tài liệu này là **quy tắc đích**, không mô tả một hệ thống đang vận hành.
>
> Cập nhật: 16/12/2026. Tài liệu liên quan: [`backend-rules.md`](../03-backend-data/backend-rules.md)
> (kiến trúc module, API, cơ sở dữ liệu), [`architecture.md`](../03-backend-data/architecture.md)
> (ma trận RBAC, ERD), [`api-specification.md`](../03-backend-data/api-specification.md) (hợp
> đồng API), [`requirements.md`](../01-product/requirements.md) (đặc tả yêu cầu),
> [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md) (quyền riêng tư,
> đồng ý, lưu trữ), [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md)
> (kiểm chứng các quy tắc này bằng kiểm thử tấn công có kiểm soát),
> [`adr/0002-dynamic-rbac-8-roles.md`](../adr/0002-dynamic-rbac-8-roles.md),
> [`adr/0005-audit-fields-and-soft-delete-policy.md`](../adr/0005-audit-fields-and-soft-delete-policy.md).

## 1. Nguyên tắc chung

1. **Backend là nơi quyết định quyền.** Ẩn nút, ẩn menu hay chặn route ở
   frontend chỉ là trải nghiệm người dùng; mọi kiểm tra xác thực, phân
   quyền và phạm vi dữ liệu đều thực thi lại ở backend cho từng yêu cầu.
2. **Mặc định từ chối (deny by default).** Endpoint, quyền, trường dữ liệu
   và loại file mới đều đóng cho tới khi được mở tường minh theo vai trò
   và phạm vi.
3. **Đặc quyền tối thiểu.** Mỗi vai trò, mỗi tài khoản dịch vụ, mỗi khóa
   API chỉ có quyền vừa đủ cho công việc của nó, trong phạm vi dữ liệu
   của nó (cơ sở, lớp phụ trách, con của phụ huynh).
4. **Phòng thủ nhiều lớp.** Kiểm tra ở DTO, ở service, bằng ràng buộc cơ
   sở dữ liệu và bằng audit log; một lớp sót không được thành lỗ hổng
   khai thác được.
5. **Không tin dữ liệu từ client.** Giá tiền, giảm giá, điểm, trạng thái
   thanh toán, vai trò, phạm vi dữ liệu luôn tính lại hoặc tra lại ở máy
   chủ; giá trị client gửi chỉ là đề xuất.
6. **Thất bại an toàn.** Khi không chắc chắn (token hỏng, quyền không tra
   được, dịch vụ ngoài lỗi), hệ thống từ chối thao tác nhạy cảm thay vì
   cho qua; lỗi trả về không lộ chi tiết nội bộ.
7. **Bảo mật là tiêu chí nghiệm thu**, không phải việc làm sau: tính năng
   chạm tới dữ liệu cá nhân, tiền, điểm số hay quyền quản trị phải có
   kiểm thử phân quyền và chống IDOR trước khi merge (xem
   [`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md)).

## 2. Mô hình đe dọa (threat model)

Tài sản cần bảo vệ, xếp theo mức thiệt hại khi lộ hoặc bị sửa:

| Tài sản | Ví dụ | Thiệt hại chính |
| --- | --- | --- |
| Tài khoản quản trị/giáo vụ | `SUPER_ADMIN`, `ACADEMIC_MANAGER` | Chiếm toàn hệ thống, sửa điểm/lương, xuất dữ liệu hàng loạt |
| Dữ liệu trẻ em và phụ huynh | Họ tên, ngày sinh, SĐT, ảnh, ghi âm, chuyên cần, điểm | Lộ thông tin cá nhân của người chưa thành niên, mất niềm tin, rủi ro pháp lý |
| Dữ liệu tài chính | Học phí, công nợ, giảm giá, bảng lương giáo viên | Gian lận tiền, lộ lương, tranh chấp |
| Dữ liệu học tập | Bài nộp, điểm, nhận xét sư phạm, đề thi | Gian lận thi cử, sửa điểm, lộ đề |
| Bí mật hệ thống | Khóa ký token, khóa webhook, khóa API Zalo/SMS/email/AI, mật khẩu cơ sở dữ liệu | Giả mạo phiên, giả mạo thanh toán, chiếm hạ tầng |
| Tính sẵn sàng vận hành | Lịch học, điểm danh, thông báo khẩn | Gián đoạn buổi học, phụ huynh không nhận được cảnh báo |

Tác nhân đe dọa giả định:

- **Người ngoài chưa đăng nhập** dò endpoint, thử mật khẩu, giả mạo
  webhook thanh toán, tải file độc, khai thác trang công khai (giới
  thiệu khoá học, xác minh chứng chỉ).
- **Học viên/phụ huynh đã đăng nhập** cố xem dữ liệu của học viên khác
  (đổi id trên URL/API), điểm danh hộ, chia sẻ tài khoản, gian lận giảm
  giá/thanh toán, tua video hoặc sửa tiến độ học.
- **Nhân viên có quyền hạn chế** (giảng viên, trợ giảng, vận hành lớp,
  giám khảo) cố vượt phạm vi lớp/cơ sở được giao, xem lương người khác,
  xuất danh sách học viên ngoài phạm vi.
- **Tài khoản bị chiếm** do mật khẩu yếu, dùng lại mật khẩu, thiết bị
  mất; kẻ tấn công dùng phiên hợp lệ để thao tác như chủ tài khoản.
- **Bên thứ ba bị xâm nhập hoặc cấu hình sai**: nhà cung cấp thanh toán,
  Zalo/SMS/email, AI, object storage; webhook hoặc khóa API của họ bị lộ.
- **Lỗi nội bộ vô ý**: cấu hình CORS mở quá rộng, log chứa token, file
  học viên để công khai, migration sửa dữ liệu hàng loạt không kiểm tra.

Bề mặt tấn công phải rà soát mỗi khi thêm tính năng: endpoint API mới,
tham số id trong đường dẫn/truy vấn/body, trường dữ liệu client gửi lên
mà máy chủ nhận thẳng (mass assignment), file tải lên và file xuất ra,
webhook đến, liên kết công khai, thông báo gửi ra ngoài, tích hợp AI và
các thao tác chạy song song có thể đua nhau (race condition) như ghi
danh ghế cuối, áp mã giảm giá, xác nhận thanh toán.

## 3. Xác thực, phiên đăng nhập và 2FA

### 3.1. Mật khẩu và đăng nhập

- Mật khẩu băm bằng **Argon2id** với tham số theo khuyến nghị hiện hành
  của thư viện; không lưu mật khẩu gốc, không tự chế thuật toán băm,
  không dùng MD5/SHA cho mật khẩu.
- Chính sách mật khẩu: độ dài tối thiểu rõ ràng trong cấu hình, chặn mật
  khẩu quá phổ biến hoặc trùng thông tin cá nhân dễ đoán; không ép đổi
  mật khẩu định kỳ gây hại, nhưng bắt đổi khi nghi ngờ lộ hoặc khi quản
  trị đặt lại.
- Thông báo lỗi đăng nhập dùng chung một mã lỗi (`INVALID_CREDENTIALS`)
  cho cả sai tài khoản và sai mật khẩu, thời gian phản hồi không chênh
  lệch đủ để dò tài khoản tồn tại hay không. Tương tự, quên mật khẩu
  luôn trả cùng một thông điệp dù email/SĐT có tồn tại hay không.
- Khóa/chậm dần sau nhiều lần đăng nhập sai theo tài khoản **và** theo
  địa chỉ IP; ngưỡng và thời gian khóa là cấu hình, có kiểm thử. Không
  khóa vĩnh viễn khiến kẻ tấn công khóa tài khoản của người khác để
  quấy rối (denial of service theo tài khoản) mà không có đường mở khóa
  qua xác minh danh tính.
- OTP (kích hoạt, đặt lại mật khẩu, xác nhận nhạy cảm): mã ngẫu nhiên đủ
  dài, hết hạn ngắn, dùng một lần, giới hạn số lần thử và số lần gửi
  lại; mã chỉ lưu dạng băm; không ghi mã vào log.

### 3.2. Token và phiên

- **Access token JWT ngắn hạn** + **refresh token rotation**: mỗi lần
  làm mới cấp refresh token mới và vô hiệu hóa token cũ; phát hiện dùng
  lại refresh token cũ thì thu hồi toàn bộ họ phiên của thiết bị đó và
  ghi audit log.
- JWT ký bằng khóa mạnh lưu trong kho bí mật; máy chủ **cố định thuật
  toán chấp nhận** trong code, không tin trường `alg` trong token; cấm
  `alg=none`, cấm nhầm lẫn khóa đối xứng/bất đối xứng (RS256 → HS256),
  kiểm tra `exp`, `iss`, `aud` và thời gian cấp. Khóa ký có kế hoạch
  luân chuyển (rotation) và thu hồi khẩn cấp.
- Refresh token lưu phía máy chủ dạng băm, gắn với thiết bị/phiên, thu
  hồi được từng thiết bị và thu hồi tất cả khi đổi mật khẩu, đổi vai
  trò, khóa tài khoản hoặc nghi ngờ chiếm tài khoản.
- Web: ưu tiên cookie `HttpOnly`, `Secure`, `SameSite` phù hợp cho
  refresh token; access token không lưu ở `localStorage` nếu tránh được.
  Desktop/mobile Tauri: token lưu ở kho bảo mật hệ điều hành (keychain/
  credential manager), không lưu file thường, không ghi log.
- Phiên có thời hạn tuyệt đối và thời hạn không hoạt động; thao tác nhạy
  cảm (đổi mật khẩu, tắt 2FA, duyệt bảng lương, xuất dữ liệu hàng loạt,
  đổi quyền) yêu cầu xác thực lại hoặc 2FA gần thời điểm thao tác.
- Đăng xuất phải vô hiệu hóa refresh token phía máy chủ, không chỉ xóa
  token ở client.

### 3.3. Xác thực hai yếu tố (2FA)

- **Bắt buộc** cho `SUPER_ADMIN` và vai trò giáo vụ/quản lý đào tạo
  (`ACADEMIC_MANAGER`); khuyến khích/bắt buộc theo chính sách trung tâm
  cho `CLASS_COORDINATOR` khi có quyền xuất dữ liệu hoặc xử lý tiền.
- Ưu tiên TOTP (ứng dụng xác thực) hoặc khóa bảo mật; OTP qua SMS/email
  chỉ là phương án dự phòng vì rủi ro chiếm SIM/hộp thư. Mã khôi phục
  dùng một lần, lưu dạng băm, cấp lại phải xác thực lại và ghi audit.
- Bật/tắt/đặt lại 2FA là thao tác nhạy cảm: yêu cầu mật khẩu hiện tại
  (và 2FA hiện tại khi tắt), thông báo cho chủ tài khoản qua kênh đã
  đăng ký, ghi audit log. Quản trị đặt lại 2FA cho người khác phải có lý
  do ghi trong audit log.
- Bước kiểm tra 2FA không được bỏ qua bằng cách gọi thẳng endpoint sau
  đăng nhập: phiên chưa qua 2FA chỉ có quyền tối thiểu để hoàn tất 2FA,
  backend kiểm tra trạng thái này ở mọi endpoint còn lại.
- Đã triển khai GĐ1 (tính năng 40): TOTP HMAC-SHA1 6 số/30 giây, bật
  qua setup (xác thực lại mật khẩu, secret trả một lần) + confirm (mã
  đầu tiên mới kích hoạt), tắt cần mật khẩu + mã hiện tại, secret lưu
  mã hoá AES-256-GCM bằng `TOTP_ENCRYPTION_KEY` gắn tài khoản, chống
  phát lại mã theo chu kỳ đã dùng, đăng nhập đúng mật khẩu chỉ nhận
  challenge token một lần hạn 5 phút (giới hạn 5 lần đoán + giới hạn
  tần suất theo IP) chứ chưa có phiên/token nào để bỏ qua bước hai;
  bật/tắt/thất bại/xác minh đều ghi audit, secret/mã không ghi log.
  Chưa triển khai: ép bắt buộc theo vai trò, mã khôi phục, quản trị
  đặt lại 2FA cho người khác.

## 4. Phân quyền RBAC và chống IDOR/BOLA

- 8 vai trò: `SUPER_ADMIN`, `ACADEMIC_MANAGER`, `CLASS_COORDINATOR`,
  `TEACHER`, `TA`, `EXAMINER`, `STUDENT`, `PARENT`. Quyền dạng
  `resource:action` tiếng Anh (ví dụ `attendance:create`,
  `grades:publish`) theo ADR-0002 và ma trận trong
  [`architecture.md`](../03-backend-data/architecture.md).
- Kiểm tra quyền gồm **ba phần**: vai trò có quyền `resource:action`
  không, bản ghi có thuộc **phạm vi dữ liệu** của người dùng không (lớp
  phụ trách, cơ sở được giao, con của phụ huynh, bài thi được mời chấm),
  và trạng thái nghiệp vụ có cho phép thao tác không (ví dụ điểm đã công
  bố, kỳ lương đã chốt).
- **Chống IDOR/BOLA:** mọi truy cập theo id — trong đường dẫn, truy vấn,
  body, file đính kèm, liên kết tải xuống — đều kiểm tra phạm vi quyền ở
  service trước khi đọc/ghi. Bản ghi ngoài phạm vi trả **404** như không
  tồn tại, không trả 403 kèm thông tin xác nhận bản ghi có thật. Danh
  sách luôn lọc theo phạm vi ở máy chủ; tham số lọc từ client không được
  mở rộng phạm vi.
- Không dựa vào id khó đoán (UUID) thay cho kiểm tra quyền: UUID chỉ
  giảm dò quét, không phải cơ chế phân quyền.
- Kiểm tra đủ mọi phương thức: đọc được không có nghĩa sửa/xóa được;
  endpoint ghi (POST/PUT/PATCH/DELETE) kiểm tra quyền độc lập, kể cả
  thao tác hàng loạt và xuất file.
- **Mass assignment:** DTO request chỉ nhận trường cho phép sửa tường
  minh; trường như `role`, `campusId`, `tuitionFeeVnd`, `grade`,
  `paymentStatus`, `createdBy` từ client bị bỏ qua hoặc từ chối, không
  gán thẳng vào entity. Trường nhạy cảm chỉ đổi qua endpoint nghiệp vụ
  riêng có quyền và audit riêng.
- **Excessive data exposure:** response DTO chỉ chứa trường client cần;
  không trả thẳng hàng cơ sở dữ liệu, không kèm trường nội bộ (ghi chú
  sư phạm nội bộ, lương, cờ nguy cơ bỏ học) cho vai trò không được xem,
  kể cả khi frontend không hiển thị.
- Đổi vai trò/cấp quyền là thao tác nhạy cảm: chỉ `SUPER_ADMIN` (hoặc
  vai trò được ủy quyền tường minh), ghi audit log giá trị trước/sau,
  thu hồi phiên cũ của người bị đổi quyền khi cần.
- Mỗi endpoint nhạy cảm có kiểm thử phân quyền theo từng vai trò và
  kiểm thử IDOR hai tài khoản (tài khoản A tạo dữ liệu, tài khoản B cùng
  vai trò thử đọc/sửa/xóa) theo
  [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md).

## 5. XSS, CSRF và bảo vệ trình duyệt

- Mọi nội dung người dùng nhập (nhận xét, bài nộp, tên, mô tả khoá học,
  nội dung trình soạn thảo) đều coi là không tin cậy: frontend thoát
  (escape) khi hiển thị, không dùng `v-html`/chèn HTML thô trừ khi nội
  dung đã qua bộ lọc sanitize theo allowlist (thẻ, thuộc tính, giao thức
  liên kết) và có kiểm thử với payload XSS mẫu.
- File SVG, HTML, Markdown tải lên là vector XSS lưu trữ: hoặc cấm, hoặc
  sanitize và phục vụ với `Content-Type` an toàn kèm
  `Content-Disposition: attachment` khi tải xuống; không phục vụ file
  người dùng tải lên cùng origin với ứng dụng nếu tránh được.
- Cookie phiên dùng `HttpOnly`, `Secure`, `SameSite=Lax` hoặc `Strict`
  tùy luồng; thao tác ghi qua cookie phải có chống CSRF (token CSRF
  hoặc kiểm tra `Origin`/`Referer` kết hợp SameSite). API dùng Bearer
  token không dựa vào cookie thì vẫn kiểm tra CORS chặt (mục dưới).
- **CORS:** allowlist origin tường minh theo môi trường (web chính thức,
  app desktop/mobile khi áp dụng); cấm phản chiếu origin tùy ý kèm
  `Access-Control-Allow-Credentials: true`, cấm `*` cho API có xác thực.
- Header bảo mật cho web/API: `Content-Security-Policy` chặt dần theo
  khả năng của Nuxt, `X-Content-Type-Options: nosniff`,
  `Referrer-Policy`, `X-Frame-Options`/`frame-ancestors` chống clickjack
  trang quản trị, HSTS ở môi trường HTTPS thật.
- Liên kết mở từ nội dung người dùng dùng `rel="noopener noreferrer"`;
  chuyển hướng sau đăng nhập chỉ nhận đường dẫn nội bộ trong allowlist,
  chống open redirect.
- Trang công khai (xác minh chứng chỉ, giới thiệu khoá học) chỉ hiển thị
  dữ liệu tối thiểu đã được đồng ý công bố; mã xác minh đủ ngẫu nhiên,
  có rate limit chống dò mã.

## 6. Tải file lên, tải file xuống và nội dung

- Kiểm tra file bằng **nội dung thật** (magic bytes/định dạng phân tích
  được), không tin đuôi file hay `Content-Type` client khai. Allowlist
  loại file theo từng tính năng (ảnh, PDF, zip bài nộp, ghi âm, Excel
  import); cấm file thực thi, script, HTML/SVG thô trong luồng không
  cần chúng.
- Giới hạn dung lượng, số file và kích thước giải nén (chống zip bomb,
  path traversal trong tên file nén); tên file lưu trữ do hệ thống sinh,
  tên gốc chỉ là metadata đã làm sạch, không dùng làm đường dẫn.
- File lưu ngoài thư mục mã nguồn (object storage hoặc thư mục dữ liệu
  riêng), không thực thi được từ vị trí lưu; cơ sở dữ liệu chỉ lưu
  metadata. Ảnh/video/ghi âm xử lý (thu nhỏ, chuyển mã) trong worker
  cách ly, thư viện xử lý media cập nhật bản vá, không để payload media
  độc hại chạm tiến trình API chính.
- Truy cập file học viên, chứng chỉ, phiếu lương, hợp đồng qua URL ký
  hết hạn ngắn gắn với quyền của người yêu cầu; kiểm tra phạm vi quyền
  trước khi ký URL. Không để file cá nhân ở đường dẫn công khai đoán
  được. Liên kết chia sẻ ra ngoài (nếu có) phải hết hạn và thu hồi được.
- Import Excel/CSV: kiểm tra cấu trúc, giới hạn dòng, chống công thức
  độc (CSV/formula injection) khi xuất file mở bằng Excel; dữ liệu
  import đi qua cùng kiểm tra nghiệp vụ và phân quyền như nhập tay,
  không tạo tài khoản/ghi danh vượt phạm vi người import.
- Xuất dữ liệu (Excel/PDF) là thao tác nhạy cảm: kiểm tra quyền và phạm
  vi, ghi audit log ai xuất gì khi nào, file xuất hết hạn tải, không gửi
  file chứa dữ liệu cá nhân qua kênh không mã hóa.

## 7. Quản lý bí mật và cấu hình

- Bí mật (khóa ký JWT, mật khẩu cơ sở dữ liệu, khóa API thanh toán/Zalo/
  SMS/email/AI, khóa webhook, khóa object storage) chỉ nằm trong biến
  môi trường hoặc kho bí mật của môi trường triển khai; **không commit**
  `.env`, không hard-code trong code, không ghi vào tài liệu, issue, PR,
  ảnh chụp màn hình hay log.
- Repo chỉ chứa `.env.example` với tên biến và giá trị giả rõ ràng là
  giả. CI kiểm tra rò rỉ bí mật trong diff; bí mật đã lộ phải coi như đã
  bị xâm nhập: thu hồi/luân chuyển ngay, không chỉ xóa khỏi lịch sử git.
- Mỗi môi trường (dev, staging, production) dùng bí mật riêng; dữ liệu
  thật và bí mật production không dùng cho dev/kiểm thử. Tài khoản dịch
  vụ theo đặc quyền tối thiểu, tách theo chức năng (gửi thông báo, lưu
  file, sao lưu) để lộ một khóa không mở toàn hệ thống.
- Luân chuyển khóa định kỳ và khi nhân sự liên quan rời dự án; webhook
  secret và khóa API bên thứ ba có quy trình đổi không gián đoạn dịch
  vụ (chấp nhận hai khóa trong thời gian chuyển đổi khi nhà cung cấp hỗ
  trợ).
- Cấu hình production: tắt debug/stack trace trả về client, tắt endpoint
  quản trị/diagnostic không cần thiết, OpenAPI/Swagger công khai hay
  không là quyết định tường minh của chủ dự án (mặc định không mở ở
  production nếu chứa chi tiết nội bộ), thông báo lỗi 500 chỉ kèm mã lỗi
  chung và `request_id`.

## 8. Audit log và truy vết

- Ghi audit log cho thao tác nhạy cảm: đăng nhập thành công/thất bại,
  bật/tắt/đặt lại 2FA, đổi mật khẩu, cấp/thu hồi quyền và vai trò, xem/
  xuất dữ liệu cá nhân hàng loạt, sửa điểm sau công bố, duyệt/sửa bảng
  lương, hoàn tiền/giảm giá thủ công, xóa mềm/khôi phục bản ghi, thay
  đổi cấu hình hệ thống, truy cập file nhạy cảm.
- Mỗi bản ghi audit gồm: người thực hiện, vai trò, hành động, đối tượng
  và id đối tượng, thời gian UTC, địa chỉ IP/thiết bị khi phù hợp,
  `request_id`, giá trị trước/sau với trường quan trọng (đã che dữ liệu
  nhạy cảm). Audit log không chứa mật khẩu, token, OTP, khóa bí mật hay
  toàn văn dữ liệu cá nhân không cần thiết.
- Audit log **chỉ ghi thêm** (append-only) với quyền ứng dụng: tài khoản
  ứng dụng không sửa/xóa được audit log; việc xem audit log giới hạn cho
  vai trò quản trị và chính việc xem cũng được ghi lại.
- 6 audit fields (`created_at`, `created_by`, `updated_at`,
  `updated_by`, `deleted_at`, `deleted_by`) và soft delete theo ADR-0005
  áp dụng cho bảng nghiệp vụ; xóa cứng dữ liệu nghiệp vụ chỉ theo quy
  trình quyền riêng tư ở [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md).
- Cảnh báo vận hành khi có dấu hiệu bất thường: nhiều lần đăng nhập sai,
  dùng lại refresh token, xuất dữ liệu bất thường, webhook sai chữ ký
  lặp lại, tỉ lệ lỗi 401/403/429 tăng đột biến. Ngưỡng cảnh báo là cấu
  hình vận hành, rà soát sau khi có dữ liệu thật.

## 9. Dữ liệu trẻ em, học viên và phụ huynh

- Học viên có thể là trẻ em/người chưa thành niên: thu thập dữ liệu tối
  thiểu cho mục đích đào tạo, phân quyền chặt hơn dữ liệu người lớn,
  phụ huynh chỉ xem dữ liệu của con mình đã liên kết xác minh, học viên
  chỉ xem dữ liệu của mình và nội dung lớp mình thuộc về.
- Không hiển thị thông tin liên hệ cá nhân (SĐT, email, địa chỉ) của học
  viên/phụ huynh cho học viên khác, giảng viên ngoài lớp phụ trách hay
  giám khảo ngoài buổi chấm được mời. Danh sách lớp hiển thị tên tối
  thiểu cần cho vận hành.
- Ảnh, video, ghi âm của trẻ em: chỉ thu thập/phát hành khi có đồng ý
  của phụ huynh theo [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md);
  mặc định không công khai, không dùng cho quảng bá khi chưa có đồng ý
  riêng, liên kết truy cập hết hạn và kiểm tra quyền.
- Nhận xét sư phạm nội bộ, cờ nguy cơ bỏ học, ghi chú chăm sóc là dữ
  liệu nội bộ: không trả cho học viên/phụ huynh qua API, không đưa vào
  thông báo gửi ra ngoài, không gửi cho dịch vụ AI ngoài khi chưa loại
  bỏ định danh.
- Liên kết phụ huynh–học viên phải qua xác minh (mã mời, xác nhận của
  vận hành, hoặc quy trình tương đương đã chốt); gỡ liên kết là thao tác
  nhạy cảm có audit. Câu hỏi mở: quy trình xác minh quan hệ phụ huynh
  khi tranh chấp quyền nuôi dưỡng hoặc phụ huynh yêu cầu gỡ liên kết của
  người còn lại — cần chủ dự án chốt trước khi mở tính năng.
- Kênh nhắn tin học viên–giảng viên/trợ giảng nằm trong hệ thống, có
  lưu vết và quy tắc ứng xử; không khuyến khích trao đổi dữ liệu cá nhân
  qua kênh ngoài không kiểm soát.

## 10. Rate limit, chống lạm dụng và logic nghiệp vụ

- Rate limit theo tài khoản, IP và thiết bị cho: đăng nhập, quên mật
  khẩu, gửi/xác thực OTP, đăng ký, xác minh chứng chỉ công khai, gửi
  thông báo, tải file lên/xuất file, endpoint tốn chi phí (AI, gửi SMS/
  Zalo). Vượt giới hạn trả 429 kèm hướng dẫn thử lại; giới hạn không
  dựa duy nhất vào header client tự khai như `X-Forwarded-For` khi chưa
  có proxy tin cậy cấu hình đúng.
- Chống brute force kết hợp: rate limit, khóa/chậm dần, CAPTCHA hoặc
  thử thách tương đương khi có dấu hiệu tự động hóa, cảnh báo vận hành.
  Không để cơ chế chống lạm dụng khóa cứng người dùng thật trên mạng
  dùng chung (trường học, trung tâm) mà không có đường khôi phục.
- **Logic nghiệp vụ tính ở máy chủ:** học phí, giảm giá, công nợ, lương,
  điểm tổng kết, số ghế còn trống tính từ dữ liệu máy chủ trong
  transaction; client sửa giá, áp mã giảm giá nhiều lần, gửi số âm hoặc
  bỏ qua bước thanh toán đều bị từ chối. Mã giảm giá kiểm tra điều kiện,
  hạn, số lần dùng và phạm vi áp dụng tại thời điểm chốt đơn.
- **Race condition:** ghi danh ghế cuối, áp mã giảm giá giới hạn lượt,
  xác nhận thanh toán, điểm danh, chốt bảng lương dùng transaction,
  ràng buộc duy nhất, khóa hàng hoặc optimistic locking (`version`) để
  hai yêu cầu song song không tạo hai kết quả. Thao tác ghi quan trọng
  có idempotency key; gửi lại cùng khóa trả kết quả cũ.
- **Webhook thanh toán:** xác thực chữ ký nhà cung cấp, kiểm tra số tiền
  và mã đơn khớp dữ liệu máy chủ, xử lý idempotent theo mã giao dịch,
  ghi nhật ký thô không sửa, đối soát đơn treo/sai nội dung. Không kích
  hoạt ghi danh chỉ vì client báo "đã chuyển khoản".
- **Điểm danh:** QR điểm danh có thời hạn ngắn, gắn buổi học và học
  viên, dùng một lần; điểm danh hộ, quét lại mã cũ, sửa điểm danh sau
  buổi đều bị chặn hoặc ghi audit kèm lý do và người duyệt. Câu hỏi mở:
  mức kiểm chứng vị trí/thiết bị khi điểm danh online — cân bằng chống
  gian lận với quyền riêng tư, cần chốt trước GĐ3.
- Chống chia sẻ tài khoản/nội dung (giới hạn thiết bị/phiên đồng thời,
  watermark video) chỉ triển khai theo chính sách đã chốt, không tự ý
  khóa tài khoản học viên trả phí khi chưa có quy trình khiếu nại.

## 11. Tích hợp bên ngoài và AI

- Mọi gọi ra ngoài (thanh toán, Zalo, SMS, email, AI, lưu trữ) có
  timeout, giới hạn thử lại và backoff; lỗi bên thứ ba không làm treo
  request người dùng và không mở quyền truy cập.
- SSRF: URL do người dùng hoặc cấu hình cung cấp (webhook đích, ảnh đại
  diện từ URL, nhúng tài liệu, import từ liên kết) phải qua allowlist
  giao thức/host, chặn địa chỉ nội bộ/metadata máy chủ, giới hạn chuyển
  hướng và dung lượng tải về. Không để máy chủ fetch URL tùy ý từ client.
- Dữ liệu gửi cho AI/dịch vụ ngoài là tối thiểu cần thiết, loại bỏ định
  danh cá nhân khi không cần; kết quả AI là gợi ý, con người duyệt trước
  khi ghi vào điểm số, hồ sơ hay thông báo chính thức. Không gửi dữ liệu
  trẻ em cho dịch vụ ngoài khi chưa có cơ sở đồng ý và đánh giá nhà cung
  cấp.
- Nội dung nhận từ bên ngoài (webhook, file import, phản hồi API) đều
  kiểm tra chữ ký/định dạng/giới hạn kích thước trước khi xử lý; không
  thực thi mã, công thức hay template từ dữ liệu ngoài.

## 12. Báo cáo và xử lý lỗi bảo mật

- Lỗi bảo mật ghi nhận qua issue riêng tư hoặc kênh nội bộ đã chốt, không
  đăng chi tiết khai thác ở nơi công khai trước khi có bản vá. Mức độ
  nghiêm trọng và điều kiện chặn phát hành theo
  [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md).
- Bằng chứng kèm báo cáo phải **che dữ liệu nhạy cảm**: che token,
  cookie, mật khẩu, OTP, SĐT/email/địa chỉ, dữ liệu học viên thật; chỉ
  giữ phần chứng minh lỗi (endpoint, vai trò thử, mã trạng thái, id dữ
  liệu thử). File HAR/ảnh chụp màn hình rà soát trước khi đính kèm.
- Chỉ kiểm thử bảo mật trên môi trường của dự án với dữ liệu thử; không
  thử trên dữ liệu thật của học viên/phụ huynh, không thử trên hệ thống
  bên thứ ba.
- Sau khi vá: kiểm tra lại đúng kịch bản lỗi, bổ sung kiểm thử hồi quy,
  rà soát các endpoint tương tự, ghi nguyên nhân gốc và bài học vào
  issue. Bí mật hoặc dữ liệu đã lộ xử lý theo mục 7 và
  [`privacy-and-compliance.md`](../04-security-privacy/privacy-and-compliance.md).

## 13. Checklist bảo mật cho tính năng mới

- [ ] Endpoint có quyền `resource:action`, kiểm tra phạm vi dữ liệu và
  trạng thái nghiệp vụ ở service; ngoài phạm vi trả 404.
- [ ] DTO request/response là allowlist trường; không mass assignment,
  không excessive data exposure.
- [ ] Kiểm thử IDOR hai tài khoản và kiểm thử theo vai trò cho thao tác
  đọc/ghi/xóa/xuất file.
- [ ] Giá tiền, điểm, giảm giá, trạng thái tính ở máy chủ; thao tác song
  song và gửi lại (idempotency) đã xử lý.
- [ ] File tải lên kiểm tra nội dung thật, giới hạn dung lượng, lưu trữ
  và URL truy cập theo quyền; nội dung hiển thị đã escape/sanitize.
- [ ] Rate limit cho endpoint nhạy cảm/tốn chi phí; lỗi không lộ chi tiết
  nội bộ, log không chứa bí mật/dữ liệu nhạy cảm.
- [ ] Audit log cho thao tác nhạy cảm; dữ liệu trẻ em/phụ huynh đúng phạm
  vi liên kết đã xác minh.
- [ ] Không bí mật mới trong code/tài liệu; cấu hình CORS/header/cookie
  không mở rộng ngoài allowlist.

## 14. Câu hỏi mở

- Nhà cung cấp object storage, kênh OTP (SMS/Zalo/email) và chính sách
  giới hạn thiết bị/phiên đồng thời: chưa chốt, quyết định khi vào GĐ1.
- Ngưỡng rate limit/khóa đăng nhập cụ thể và công cụ CAPTCHA: chốt bằng
  số đo sau khi có môi trường staging, ghi vào cấu hình vận hành.
- Chính sách 2FA cho `CLASS_COORDINATOR` và `TEACHER` (bắt buộc hay
  khuyến khích) và quy trình đặt lại 2FA khi mất thiết bị.
- Mức kiểm chứng điểm danh online (QR một lần, vị trí, thiết bị) và quy
  trình xử lý khiếu nại điểm danh hộ.
- OpenAPI ở production mở cho ai, và kênh báo cáo lỗ hổng cho người
  ngoài (email/địa chỉ liên hệ bảo mật) khi hệ thống ra mắt.


## Giới hạn phiên theo loại thiết bị

Mỗi tài khoản tối đa đồng thời: mobile 1, tablet 1, PC 1. Đăng nhập mới cùng
loại thiết bị thu hồi phiên cũ cùng loại, ghi audit log và thông báo người dùng.
