# Danh Mục Mã Lỗi API (API Error Codes)

> **Dự án:** LMS Center Platform. **Ngày tài liệu:** 16/12/2026.
> **Trạng thái:** đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); kế hoạch ở GitHub Project #12/issues. Hệ thống đích: 103 tính năng, 410 hàng endpoint (406 method+path duy nhất) trong danh mục hiện tại, MVP GĐ0–GĐ3 + thông báo tối thiểu, backend Rust Axum/sqlx/PostgreSQL, web Nuxt 4 và desktop/mobile Tauri 2 dùng chung API `/api/v1`.

## Mục đích và phạm vi

Tài liệu này chốt danh mục mã lỗi tiếng Anh ổn định cho toàn bộ API: mã lỗi, HTTP status, thông điệp tiếng Việt hiển thị cho người dùng và hướng xử lý phía client (web/desktop/mobile). Backend trả mã lỗi + mô tả kỹ thuật ngắn tiếng Anh cho log/debug; **client ánh xạ mã lỗi sang thông điệp tiếng Việt qua i18n**, không hiển thị nguyên văn mô tả kỹ thuật và không suy luận nghiệp vụ từ câu chữ. Mã lỗi đã phát hành không đổi nghĩa; muốn đổi nghĩa phải tạo mã mới và giữ mã cũ trong thời gian tương thích app cũ.

Tài liệu liên quan: [đặc tả API](../03-backend-data/api-specification.md) (envelope, phân trang mặc định 20 dòng/trang), [từ điển thuật ngữ](../01-product/glossary.md), [ma trận phân quyền RBAC](../04-security-privacy/rbac-permission-matrix.md), [quy tắc backend](../03-backend-data/backend-rules.md), [quy ước mã nguồn](../05-quality-process/conventions.md), [quy tắc cơ sở dữ liệu](../03-backend-data/database-rules.md).

## 1. Định dạng lỗi và nguyên tắc chung

Mọi phản hồi lỗi dùng envelope thống nhất:

```json
{
  "data": null,
  "error": {
    "code": "ROOM_SCHEDULE_CONFLICT",
    "message": "The classroom is already booked for the requested time range.",
    "details": { "field": "roomId" },
    "requestId": "req_..."
  }
}
```

- `code`: mã lỗi `SCREAMING_SNAKE_CASE` tiếng Anh trong danh mục này. Client quyết định hành vi theo `code` + HTTP status, không theo `message`.
- `message`: mô tả kỹ thuật ngắn tiếng Anh phục vụ debug/log. Không chứa SQL, stack trace, đường dẫn file, secret, token, mật khẩu hay dữ liệu cá nhân của người khác.
- `details`: tùy chọn, chỉ chứa thông tin client cần để sửa lỗi và người gọi có quyền thấy (trường sai, giới hạn cho phép, thời điểm thử lại). Không trả id/nội dung bản ghi ngoài phạm vi quyền trong `details`.
- `requestId`: mã truy vết để người dùng báo hỗ trợ và vận hành tra log; hiển thị khi lỗi hệ thống, không dùng làm bằng chứng quyền truy cập.

Nguyên tắc không lộ thông tin:

1. **Không phân biệt "không tồn tại" và "ngoài phạm vi quyền"** với bản ghi theo id: cùng trả 404 và mã `*_NOT_FOUND` tương ứng. Danh sách lọc theo phạm vi trước khi đếm tổng.
2. **Xác thực không lộ tài khoản tồn tại:** đăng nhập sai, quên mật khẩu, đăng ký trùng liên hệ dùng thông điệp chung; không nói rõ email/SĐT đã có tài khoản hay mật khẩu sai ở bước nào, trừ khi người dùng đã xác thực quyền sở hữu kênh liên hệ.
3. **Lỗi hệ thống chung chung:** 500 chỉ trả `INTERNAL_ERROR` + `requestId`; chi tiết nằm trong log máy chủ đã che dữ liệu nhạy cảm.
4. **Không lộ quy tắc chống gian lận:** giới hạn OTP/thử đăng nhập, kiểm tra trùng lịch và validate mã giảm giá chỉ nói kết quả cần thiết, không trả ngưỡng nội bộ hay dữ liệu của người khác gây xung đột.

Quy tắc thử lại (retry) phía client:

| Nhóm | Hành vi client |
| --- | --- |
| 400, 403, 404, 409, 422 | Không tự thử lại nguyên trạng; hiển thị thông điệp, để người dùng sửa dữ liệu/tải lại trạng thái mới rồi mới gửi lại. |
| 401 | Thử làm mới phiên một lần nếu mã cho phép; thất bại thì về màn hình đăng nhập, giữ nguyên dữ liệu biểu mẫu chưa gửi khi an toàn. |
| 429 | Chờ theo `Retry-After`/`details.retryAfterSeconds`, không gửi dồn; vô hiệu nút gửi trong thời gian chờ. |
| 5xx, mất mạng | Thử lại có giới hạn và giãn cách (backoff) chỉ với thao tác đọc hoặc thao tác ghi có `Idempotency-Key`; thao tác tiền/ghi danh không tự gửi lại nếu chưa rõ kết quả, phải kiểm tra trạng thái trước. |

## 2. Mã lỗi xác thực và phiên đăng nhập

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `INVALID_CREDENTIALS` | 401 | Thông tin đăng nhập không đúng. Vui lòng kiểm tra lại. | Giữ email/SĐT đã nhập, xóa mật khẩu, không gợi ý tài khoản có tồn tại. |
| `AUTHENTICATION_REQUIRED` | 401 | Bạn cần đăng nhập để tiếp tục. | Chuyển tới đăng nhập, quay lại màn hình đích sau khi đăng nhập. |
| `ACCESS_TOKEN_EXPIRED` | 401 | Phiên đăng nhập đã hết hạn. | Làm mới token một lần rồi gửi lại yêu cầu gốc; thất bại thì đăng nhập lại. |
| `ACCESS_TOKEN_INVALID` | 401 | Phiên đăng nhập không hợp lệ. Vui lòng đăng nhập lại. | Xóa token cục bộ, đăng nhập lại; không thử refresh vòng lặp. |
| `REFRESH_TOKEN_INVALID` | 401 | Phiên đăng nhập đã kết thúc. Vui lòng đăng nhập lại. | Xóa phiên cục bộ, đăng nhập lại. |
| `REFRESH_TOKEN_REUSED` | 401 | Phiên đăng nhập đã bị thu hồi vì lý do bảo mật. Vui lòng đăng nhập lại. | Đăng nhập lại; gợi ý kiểm tra thiết bị đăng nhập. Máy chủ thu hồi họ token liên quan. |
| `CENTER_LOCKED` | 403 | Trung tâm đang bị khóa. Vui lòng liên hệ đơn vị vận hành nền tảng. | Không thử đăng nhập tiếp; hiển thị kênh liên hệ vận hành. Chỉ trả sau khi mật khẩu đúng, mật khẩu sai vẫn `INVALID_CREDENTIALS`. |
| `ACCOUNT_INACTIVE` | 403 | Tài khoản chưa được kích hoạt hoặc đã bị khóa. Vui lòng liên hệ trung tâm. | Không cho thử mật khẩu tiếp; hiển thị kênh liên hệ trung tâm. |
| `ACCOUNT_LOCKED` | 429 | Tài khoản tạm thời bị khóa do đăng nhập sai nhiều lần. Vui lòng thử lại sau. | Đếm ngược theo `retryAfterSeconds`, gợi ý quên mật khẩu. |
| `OTP_INVALID` | 400 | Mã xác thực không đúng hoặc đã hết hạn. | Cho nhập lại trong giới hạn; không nói mã sai hay hết hạn. |
| `OTP_ATTEMPT_LIMIT_EXCEEDED` | 429 | Bạn đã nhập sai mã quá số lần cho phép. Vui lòng yêu cầu mã mới sau ít phút. | Khóa ô nhập theo thời gian chờ, cho gửi lại mã khi hết chờ. |
| `OTP_RESEND_TOO_SOON` | 429 | Vui lòng chờ trước khi yêu cầu gửi lại mã. | Đếm ngược theo `retryAfterSeconds`. |
| `ACTIVATION_CODE_INVALID` | 400 | Mã kích hoạt không đúng hoặc đã hết hạn. Vui lòng liên hệ trung tâm để được cấp lại. | Không phân biệt mã sai/hết hạn/đã dùng. |
| `PASSWORD_RESET_CODE_INVALID` | 400 | Mã đặt lại mật khẩu không đúng hoặc đã hết hạn. Vui lòng yêu cầu mã mới. | Quay về bước yêu cầu mã; không lộ tài khoản tồn tại. |
| `CURRENT_PASSWORD_INCORRECT` | 400 | Mật khẩu hiện tại không đúng. | Giữ biểu mẫu, yêu cầu nhập lại mật khẩu hiện tại. |
| `PASSWORD_CHANGE_REQUIRED` | 403 | Mật khẩu tạm do quản trị viên đặt phải được đổi trước khi tiếp tục. | Chuyển thẳng tới màn hình đổi mật khẩu, không thử lại thao tác cũ. |
| `PASSWORD_TOO_WEAK` | 422 | Mật khẩu chưa đáp ứng yêu cầu bảo mật. | Hiển thị yêu cầu mật khẩu từ `details` (độ dài/loại ký tự), không gửi lại tự động. |
| `TWO_FACTOR_REQUIRED` | 401 | Vui lòng nhập mã xác thực hai lớp để tiếp tục. | Hiện bước nhập mã 2FA, giữ ngữ cảnh đăng nhập tạm thời ngắn hạn. |
| `TWO_FACTOR_INVALID` | 400 | Mã xác thực hai lớp không đúng hoặc đã hết hạn. | Cho nhập lại trong giới hạn tần suất. |
| `TWO_FACTOR_ALREADY_ENABLED` | 409 | Xác thực hai lớp đã được bật cho tài khoản này. | Hiển thị trạng thái đã bật; muốn đổi ứng dụng xác thực thì tắt trước (mật khẩu + mã hiện tại) rồi bật lại. |
| `SESSION_NOT_FOUND` | 404 | Không tìm thấy phiên đăng nhập này. | Tải lại danh sách thiết bị/phiên. |
| `DEVICE_NOT_FOUND` | 404 | Không tìm thấy thiết bị này. | Tải lại danh sách thiết bị; thiết bị của tài khoản/trung tâm khác cũng trả mã này (tính năng 101). |
| `DEVICE_REVOKED` | 403 | Thiết bị này đã bị thu hồi khỏi tài khoản. | Không tự đăng ký lại; chính chủ hoặc SUPER_ADMIN kích hoạt lại trong trang thiết bị nếu là máy hợp lệ (tính năng 101). |
| `APP_VERSION_TOO_OLD` | 426 | Phiên bản ứng dụng đã quá cũ. Vui lòng cập nhật để tiếp tục sử dụng. | Chặn thao tác ghi, dẫn tới cập nhật app; dữ liệu chưa gửi giữ cục bộ nếu an toàn. Đã triển khai (tính năng 101): đăng ký thiết bị/kiểm tra phiên bản dưới tối thiểu bị ép (`forceUpdate`) trả mã này kèm chính sách (`minimumVersion`/`updateUrl`/`message`) trong `error.details`. |
| `CAPTCHA_REQUIRED` | 400 | Cần giải CAPTCHA để tiếp tục. | Lấy thử thách ở `POST /api/v1/auth/captcha/challenge`, hiện câu hỏi, gửi lại kèm `captchaChallengeId` + `captchaAnswer` (tính năng 102; đăng ký khi trung tâm bật, đăng nhập khi sai nhiều lần gần đây). |
| `CAPTCHA_INVALID` | 400 | Đáp án CAPTCHA chưa đúng hoặc thử thách đã hết hạn. | Lấy thử thách mới rồi trả lời lại; không tính là lần đăng nhập sai (tính năng 102). |
| `EXAM_OTP_REQUIRED` | 403 | Kỳ thi quan trọng cần xác minh OTP trước khi vào thi. | Yêu cầu mã ở `POST /api/v1/quizzes/{id}/exam-otp/request`, xác minh rồi bắt đầu lại; không tạo lượt thi (tính năng 102). |
| `EXAM_OTP_INVALID` | 400 | Mã OTP vào thi chưa đúng hoặc đã hết hạn. | Cho nhập lại trong giới hạn; không nói mã sai hay hết hạn (tính năng 102). |
| `EXAM_OTP_RATE_LIMITED` | 429 | Yêu cầu mã OTP vào thi quá nhanh. | Đếm ngược theo `retryAfterSeconds` rồi yêu cầu lại (tính năng 102). |

Lưu ý triển khai: token sai thuật toán/chữ ký/khóa, sai `iss`/`aud`/loại token, hết hạn và bị thu hồi đều quy về `ACCESS_TOKEN_INVALID` hoặc `ACCESS_TOKEN_EXPIRED` ở bề mặt API; lý do chi tiết chỉ ghi log máy chủ. Mã OTP/kích hoạt/đặt lại mật khẩu dùng một lần, gắn đúng tài khoản và mục đích, đếm số lần thử nguyên tử để gửi đồng thời không vượt giới hạn.

## 3. Mã lỗi phân quyền và phạm vi dữ liệu

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `PERMISSION_DENIED` | 403 | Bạn không có quyền thực hiện thao tác này. | Ẩn/vô hiệu chức năng sau khi tải lại quyền; không thử lại. |
| `RESOURCE_NOT_FOUND` | 404 | Không tìm thấy dữ liệu yêu cầu. | Quay về danh sách thuộc phạm vi của mình, tải lại dữ liệu. |
| `BACKUP_RUN_NOT_FOUND` | 404 | Không tìm thấy lần sao lưu này. | Tải lại danh sách sao lưu rồi chọn lại bản đã diễn tập khôi phục. |
| `METHOD_NOT_ALLOWED` | 405 | Thao tác không được hỗ trợ trên dữ liệu này. | Không thử lại; kiểm tra lại phiên bản ứng dụng/API. |
| `STUDENT_NOT_FOUND` | 404 | Không tìm thấy học viên. | Như `RESOURCE_NOT_FOUND`; không suy luận học viên thuộc lớp khác. |
| `CLASS_NOT_FOUND` | 404 | Không tìm thấy lớp học. | Tải lại danh sách lớp được phép xem. |
| `SESSION_NOT_FOUND` | 404 | Không tìm thấy buổi học. | Tải lại lịch học thuộc phạm vi. |
| `ENROLLMENT_NOT_FOUND` | 404 | Không tìm thấy ghi danh. | Tải lại danh sách ghi danh. |
| `INVOICE_NOT_FOUND` | 404 | Không tìm thấy hóa đơn học phí. | Tải lại danh sách hóa đơn của mình/con mình. |
| `ASSIGNMENT_NOT_FOUND` | 404 | Không tìm thấy bài tập. | Tải lại danh sách bài tập của lớp; bài tập trung tâm khác/lớp không phụ trách/bài nháp với học viên cũng trả mã này. |
| `SUBMISSION_NOT_FOUND` | 404 | Không tìm thấy bài nộp. | Tải lại danh sách bài tập/bài nộp; bài nộp trung tâm khác/lớp không phụ trách cũng trả mã này. |
| `EXAMINER_NOT_ASSIGNED` | 404 | Giám khảo chưa được phân công chấm bài tập này. | Tải lại danh sách giám khảo của bài tập; không suy luận phân công của bài tập khác. |
| `RUBRIC_NOT_FOUND` | 404 | Bài tập chưa có tiêu chí chấm (rubric). | Tạo rubric cho bài tập trước khi chấm theo tiêu chí; không suy luận rubric của bài tập khác. |
| `QUESTION_NOT_FOUND` | 404 | Không tìm thấy câu hỏi. | Tải lại danh sách câu hỏi của lớp; câu hỏi trung tâm khác/lớp không phụ trách/chưa ghi danh cũng trả mã này. |
| `ANSWER_NOT_FOUND` | 404 | Không tìm thấy câu trả lời. | Tải lại thảo luận; câu trả lời của câu hỏi khác/trung tâm khác cũng trả mã này. |
| `SNIPPET_NOT_FOUND` | 404 | Không tìm thấy câu trả lời mẫu. | Tải lại kho câu trả lời mẫu; mẫu của trung tâm khác/đã xoá cũng trả mã này. |
| `SNIPPET_TITLE_ALREADY_EXISTS` | 409 | Đã có câu trả lời mẫu trùng tiêu đề trong trung tâm. | Đổi tiêu đề khác rồi lưu lại. |
| `EXAMINER_ALREADY_ASSIGNED` | 409 | Giám khảo đã được phân công chấm bài tập này. | Không phân công lại; gỡ phân công hiện tại trước nếu cần đổi người. |
| `GRADEBOOK_CONFIG_PROPOSAL_NOT_FOUND` | 404 | Không tìm thấy đề xuất trọng số sổ điểm của khoá này. | Tải lại lịch sử đề xuất của khoá; không suy luận đề xuất của khoá khác. |
| `GRADEBOOK_CONFIG_PROPOSAL_PENDING` | 409 | Khoá đang có một đề xuất trọng số chờ duyệt. | Chờ quản lý duyệt/từ chối đề xuất hiện tại rồi mới đề xuất tiếp. |
| `GRADEBOOK_CONFIG_PROPOSAL_NOT_PENDING` | 409 | Đề xuất trọng số này đã được duyệt hoặc từ chối. | Tải lại lịch sử đề xuất để xem kết quả xử lý. |
| `GRADEBOOK_CONFIG_SELF_REVIEW` | 403 | Người đề xuất không tự duyệt/từ chối đề xuất trọng số của mình. | Nhờ một quản lý khác duyệt hoặc từ chối. |
| `LESSON_NOT_FOUND` | 404 | Không tìm thấy bài giảng. | Tải lại danh sách bài giảng của khoá; bài giảng trung tâm khác/chưa xuất bản với học viên cũng trả mã này. |
| `QUESTION_CLOSED` | 422 | Câu hỏi đã đóng. | Không trả lời/sửa/chấp nhận được nữa; liên hệ giáo viên nếu cần mở lại. |
| `FILE_NOT_FOUND` | 404 | Không tìm thấy tệp. | Tải lại danh sách tài liệu; không thử đoán đường dẫn file. |
| `CERTIFICATE_NOT_FOUND` | 404 | Không tìm thấy chứng chỉ với mã này. | Kiểm tra lại mã chứng chỉ đã nhập. |
| `ROLE_NOT_FOUND` | 404 | Không tìm thấy vai trò. | Tải lại danh mục vai trò. |
| `USER_NOT_FOUND` | 404 | Không tìm thấy người dùng. | Tải lại danh sách người dùng thuộc phạm vi quản trị. |
| `CENTER_NOT_FOUND` | 404 | Không tìm thấy trung tâm. | Chỉ quản trị nền tảng dùng; tải lại danh sách trung tâm. |
| `SERVICE_PLAN_NOT_FOUND` | 404 | Không tìm thấy gói dịch vụ. | Chỉ quản trị nền tảng dùng; tải lại danh sách gói. |
| `CAMPUS_NOT_FOUND` | 404 | Không tìm thấy cơ sở. | Tải lại danh sách cơ sở thuộc trung tâm của mình; cơ sở trung tâm khác cũng trả mã này. |
| `ROOM_NOT_FOUND` | 404 | Không tìm thấy phòng học. | Tải lại danh sách phòng thuộc trung tâm của mình; phòng trung tâm khác cũng trả mã này. |
| `SUBJECT_NOT_FOUND` | 404 | Không tìm thấy môn học. | Tải lại danh sách môn thuộc trung tâm của mình; môn trung tâm khác/môn tạm ngưng với vai trò ngoài nhân viên cũng trả mã này. |
| `COURSE_NOT_FOUND` | 404 | Không tìm thấy khoá học. | Tải lại danh sách khoá thuộc trung tâm của mình; khoá trung tâm khác/khoá chưa xuất bản với vai trò ngoài nhân viên cũng trả mã này. |
| `CLASS_NOT_FOUND` | 404 | Không tìm thấy lớp học. | Tải lại danh sách lớp thuộc trung tâm của mình; lớp trung tâm khác/lớp không phụ trách với giáo viên cũng trả mã này. |
| `SESSION_NOT_FOUND` | 404 | Không tìm thấy buổi học. | Tải lại lịch học của lớp; buổi trung tâm khác cũng trả mã này. |
| `BROADCAST_NOT_FOUND` | 404 | Không tìm thấy thông báo lớp học. | Tải lại hộp thư thông báo của mình; thông báo không gửi tới mình cũng trả mã này. |
| `TRANSFER_REQUEST_NOT_FOUND` | 404 | Không tìm thấy đơn chuyển lớp/bảo lưu. | Tải lại danh sách đơn chuyển lớp/bảo lưu; đơn trung tâm khác cũng trả mã này. |

Bản ghi ngoài phạm vi (học viên khác, lớp không phụ trách, con không liên kết, đồ án không được phân công) trả cùng mã `*_NOT_FOUND` như bản ghi không tồn tại, kể cả với thao tác sửa/xóa/tải file/xuất dữ liệu. Chỉ khi chức năng tự nó không thuộc vai trò mới trả `PERMISSION_DENIED`.

## 4. Mã lỗi kiểm tra dữ liệu (validation)

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `VALIDATION_FAILED` | 400 | Dữ liệu chưa hợp lệ. Vui lòng kiểm tra các trường được đánh dấu. | Gắn lỗi từng trường từ `details.fields`, đưa con trỏ tới trường đầu tiên. |
| `REQUIRED_FIELD_MISSING` | 400 | Vui lòng nhập đầy đủ thông tin bắt buộc. | Đánh dấu trường thiếu trong `details`. |
| `INVALID_EMAIL_FORMAT` | 400 | Địa chỉ email chưa đúng định dạng. | Sửa tại trường email. |
| `INVALID_PHONE_FORMAT` | 400 | Số điện thoại chưa đúng định dạng. | Sửa tại trường số điện thoại, giữ nguyên số đã nhập. |
| `INVALID_DATE_RANGE` | 422 | Khoảng thời gian chưa hợp lệ. Thời gian kết thúc phải sau thời gian bắt đầu. | Đánh dấu cả hai trường thời gian. |
| `INVALID_PAGINATION` | 400 | Tham số phân trang chưa hợp lệ. | Đặt lại `page=1`, `perPage=20` (chọn 20/50/100, tối đa 100). |
| `INVALID_SORT_FIELD` | 400 | Tiêu chí sắp xếp chưa được hỗ trợ. | Bỏ sắp xếp tùy chỉnh, tải lại mặc định. |
| `INVALID_FILTER` | 400 | Điều kiện lọc chưa hợp lệ. | Xóa bộ lọc sai, giữ các bộ lọc còn lại. |
| `EMAIL_ALREADY_EXISTS` | 409 | Email này đã được sử dụng. | Chỉ dùng khi người gọi có quyền quản trị/tạo tài khoản; luồng tự đăng ký dùng thông điệp chung kèm hướng dẫn đăng nhập/quên mật khẩu. |
| `PHONE_ALREADY_EXISTS` | 409 | Số điện thoại này đã được sử dụng. | Như `EMAIL_ALREADY_EXISTS`. |
| `STUDENT_CODE_ALREADY_EXISTS` | 409 | Mã học viên đã tồn tại. | Gợi ý mã khác hoặc tìm học viên hiện có trong phạm vi. |
| `DUPLICATE_RESOURCE` | 409 | Dữ liệu này đã tồn tại. | Tải lại danh sách, mở bản ghi hiện có nếu thuộc phạm vi. |
| `CENTER_SLUG_ALREADY_EXISTS` | 409 | Mã trung tâm (slug) đã được sử dụng. | Chọn slug khác; slug xuất hiện trong địa chỉ đăng nhập nên không trùng. |
| `SERVICE_PLAN_CODE_ALREADY_EXISTS` | 409 | Mã gói dịch vụ đã tồn tại. | Chọn mã gói khác hoặc sửa gói hiện có. |
| `CAMPUS_CODE_ALREADY_EXISTS` | 409 | Mã cơ sở đã tồn tại trong trung tâm. | Chọn mã khác hoặc sửa cơ sở hiện có; mã của cơ sở đã xoá mềm dùng lại được. |
| `ROOM_CODE_ALREADY_EXISTS` | 409 | Mã phòng đã tồn tại trong cơ sở. | Chọn mã khác, sửa phòng hiện có hoặc chuyển phòng sang cơ sở khác. |
| `CAMPUS_HAS_ROOMS` | 409 | Cơ sở vẫn còn phòng học. | Xoá hoặc chuyển các phòng sang cơ sở khác trước (`details.roomCount`). |
| `SUBJECT_CODE_ALREADY_EXISTS` | 409 | Mã môn học đã tồn tại trong trung tâm. | Chọn mã khác hoặc sửa môn hiện có; mã của môn đã xoá mềm dùng lại được. |
| `COURSE_CODE_ALREADY_EXISTS` | 409 | Mã khoá học đã tồn tại trong trung tâm. | Chọn mã khác hoặc sửa khoá hiện có; mã của khoá đã xoá mềm dùng lại được. |
| `SUBJECT_HAS_COURSES` | 409 | Môn học vẫn còn khoá học. | Xoá hoặc chuyển các khoá sang môn khác trước (`details.courseCount`). |
| `CLASS_CODE_ALREADY_EXISTS` | 409 | Mã lớp đã tồn tại trong trung tâm. | Chọn mã khác hoặc sửa lớp hiện có; mã của lớp đã xoá mềm dùng lại được. |
| `CLASS_HAS_SESSIONS` | 409 | Lớp vẫn còn buổi học. | Xoá các buổi học trước (`details.sessionCount`). |
| `CLASS_HAS_ENROLLMENTS` | 409 | Lớp vẫn còn học viên đang ghi danh. | Rút ghi danh trước khi xoá lớp (`details.enrolledCount`). |
| `SESSION_CONFLICT` | 409 | Phòng học, giáo viên hoặc trợ giảng đã có lịch trùng khung giờ. | Hiển thị danh sách buổi xung đột từ `details.conflicts` (lớp/phòng/giáo viên/loại xung đột), chọn giờ/phòng/giáo viên khác; sinh lịch lặp bị từ chối toàn bộ đợt. |
| `BULK_IMPORT_PARTIAL_FAILURE` | 422 | Một số dòng chưa được nhập. Vui lòng xem chi tiết lỗi từng dòng. | Hiển thị bảng lỗi từng dòng từ `details.rows`; dòng thành công không nhập lại. |
| `UNSUPPORTED_FIELD` | 400 | Dữ liệu gửi lên chứa trường không được hỗ trợ. | Client sửa payload theo OpenAPI; không hiển thị tên trường nhạy cảm cho người dùng cuối. |

Giá tiền, điểm, trạng thái, vai trò và cờ hoàn thành do client gửi không được máy chủ tin cậy: máy chủ tự tính/tự suy ra. Nếu client gửi số tiền âm, số lượng âm, điểm ngoài thang hoặc trạng thái nhảy cóc so với máy trạng thái, trả `VALIDATION_FAILED`/`INVALID_STATE_TRANSITION` tương ứng và không ghi dữ liệu.

## 5. Mã lỗi xung đột lịch, phòng và sĩ số

Các lỗi nhóm này là 409 vì trạng thái hệ thống đã thay đổi so với lúc client đọc dữ liệu. Client phải tải lại lịch/sĩ số mới nhất trước khi cho người dùng chọn phương án khác; không tự gửi lại nguyên trạng, nhất là khi hai người tranh ghế cuối hoặc cùng đặt một phòng.

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `ROOM_SCHEDULE_CONFLICT` | 409 | Phòng học đã có lịch trong khoảng thời gian này. Vui lòng chọn phòng hoặc thời gian khác. | Tải lại lịch phòng, gợi ý khung trống nếu API cung cấp; không lộ lớp/học viên gây trùng ngoài phạm vi. |
| `TEACHER_SCHEDULE_CONFLICT` | 409 | Giảng viên đã có lịch dạy trùng thời gian này. | Tải lại lịch giảng viên trong phạm vi, chọn người/giờ khác. |
| `TA_SCHEDULE_CONFLICT` | 409 | Trợ giảng đã có lịch trùng thời gian này. | Như trên; chỉ dùng khi quyền/phân công TA đã được duyệt. |
| `STUDENT_SCHEDULE_CONFLICT` | 409 | Học viên đã có lịch học trùng thời gian này. | Hiện buổi trùng thuộc phạm vi người gọi, chọn lớp/buổi khác. |
| `CLASS_FULL` | 409 | Lớp đã đủ sĩ số. | Tải lại sĩ số (`details.capacity`/`enrolledCount`), gợi ý lớp khác/danh sách chờ nếu có. |
| `ENROLLMENT_ALREADY_EXISTS` | 409 | Học viên đã ghi danh lớp này. | Mở ghi danh hiện có nếu thuộc phạm vi. |
| `SESSION_ALREADY_COMPLETED` | 409 | Buổi học đã hoàn thành, không thể thay đổi lịch. | Tải lại buổi học, chỉ xem lịch sử. |
| `SESSION_CANCELLED` | 409 | Buổi học đã bị hủy. | Tải lại lịch, không điểm danh/nộp bài cho buổi này. |
| `ATTENDANCE_ALREADY_RECORDED` | 409 | Điểm danh cho buổi này đã được ghi nhận. | Tải lại bảng điểm danh; sửa qua luồng sửa có lý do nếu đủ quyền. |
| `ATTENDANCE_LOCKED` | 422 | Điểm danh đã khóa sổ. Vui lòng liên hệ quản lý đào tạo nếu cần điều chỉnh. | Chỉ xem; gửi yêu cầu điều chỉnh nếu có luồng. |
| `TEACHER_ALREADY_CHECKED_IN` | 409 | Ca dạy này đã được check-in. | Tải lại bảng chấm công để xem giờ vào đã ghi; không ghi đè giờ vào. |
| `TEACHER_NOT_CHECKED_IN` | 409 | Ca dạy này chưa check-in nên chưa check-out được. | Check-in trước, hoặc liên hệ điều phối lớp ghi hộ kèm lý do. |
| `TEACHER_ALREADY_CHECKED_OUT` | 409 | Ca dạy này đã check-out. | Tải lại bảng chấm công; một buổi là một ca dạy. |
| `ATTENDANCE_STUDENT_NOT_ENROLLED` | 422 | Không còn ghi danh lớp của buổi học này. | Tải lại bảng điểm danh; điểm danh hàng loạt kèm `details.studentUserIds` liệt kê học viên ngoài danh sách ghi danh đang hoạt động, tự điểm danh QR không kèm chi tiết. |
| `ATTENDANCE_QR_INVALID` | 422 | Mã điểm danh không đúng. | Kiểm tra lại mã đã quét/nhập; mã của trung tâm khác cũng trả mã này, không lộ mã đúng. |
| `ATTENDANCE_QR_EXPIRED` | 410 | Mã điểm danh đã hết hạn. | Nhờ giáo viên mở mã mới rồi quét lại; mã chỉ có hiệu lực 5 phút. |
| `ATTENDANCE_QR_REVOKED` | 410 | Mã điểm danh này đã bị thay bằng mã mới. | Quét mã mới nhất giáo viên đang hiển thị; mở mã mới thu hồi mã cũ ngay. |
| `SESSION_NOT_STARTED` | 422 | Buổi học chưa bắt đầu. | Chỉ đánh giá/nộp bài sau khi buổi học diễn ra. |
| `MAKEUP_SESSION_CONFLICT` | 409 | Lịch học bù bị trùng với lịch hiện có. | Chọn buổi bù khác sau khi tải lại lịch. |
| `MAKEUP_SESSION_NOT_FOUND` | 404 | Không tìm thấy buổi học bù. | Tải lại danh sách học bù; buổi trung tâm khác hoặc ngoài phạm vi cũng trả mã này. |
| `INTERNAL_TASK_NOT_FOUND` | 404 | Không tìm thấy công việc nội bộ. | Tải lại danh sách công việc; việc trung tâm khác hoặc ngoài phạm vi của giáo viên/trợ giảng cũng trả mã này. |
| `CRM_LEAD_NOT_FOUND` | 404 | Không tìm thấy lead CRM tuyển sinh. | Tải lại danh sách lead; lead trung tâm khác cũng trả mã này. |
| `CRM_LEAD_PHONE_DUPLICATE` | 409 | Số điện thoại đã có lead đang sống trong cùng trung tâm. | Mở lead cũ để chăm sóc tiếp; chỉ tạo mới khi lead cũ đã `lost`. |
| `SURVEY_NOT_FOUND` | 404 | Không tìm thấy khảo sát hài lòng. | Tải lại danh sách khảo sát; khảo sát trung tâm khác cũng trả mã này. |
| `SURVEY_RESPONSE_DUPLICATE` | 409 | Tài khoản đã trả lời khảo sát này. | Mỗi tài khoản chỉ trả lời một lần và không sửa được sau khi gửi; xem tổng hợp thay vì gửi lại. |
| `PRIVACY_CONSENT_NOT_FOUND` | 404 | Không tìm thấy bản ghi đồng ý dữ liệu. | Tải lại danh sách đồng ý; bản ghi trung tâm khác hoặc ngoài phạm vi (học viên khác/con chưa liên kết) cũng trả mã này. |
| `PRIVACY_CONSENT_ALREADY_GRANTED` | 409 | Học viên đã có đồng ý đang hiệu lực cho mục đích này. | Không ghi trùng; muốn ghi lại theo phiên bản chính sách mới thì rút bản cũ trước, bản mới thành dòng lịch sử riêng. |
| `PRIVACY_CONSENT_INVALID_TRANSITION` | 422 | Chỉ rút được đồng ý đang hiệu lực. | Bản ghi đã rút là lịch sử, không rút lại; đồng ý lại thì ghi bản ghi mới. |
| `HELP_ARTICLE_NOT_FOUND` | 404 | Không tìm thấy bài hướng dẫn. | Tải lại danh sách bài hướng dẫn; bài trung tâm khác cũng trả mã này. |
| `HELP_ARTICLE_SLUG_EXISTS` | 409 | Slug bài hướng dẫn đã có trong trung tâm. | Chọn slug khác; slug là khoá liên kết sâu nên không trùng trong các bài còn hiệu lực. |
| `SUPPORT_TICKET_NOT_FOUND` | 404 | Không tìm thấy phiếu hỗ trợ. | Tải lại danh sách phiếu; phiếu trung tâm khác hoặc của người khác cũng trả mã này. |
| `SUPPORT_TICKET_INVALID_TRANSITION` | 422 | Phiếu hỗ trợ không chuyển được sang trạng thái này. | Phiếu đã đóng phải mở lại trước khi trả lời; người mở phiếu chỉ đóng/mở lại phiếu của mình, các bước còn lại do nhân viên hỗ trợ chuyển. |
| `STAFF_WORK_RECORD_NOT_FOUND` | 404 | Không tìm thấy bản ghi chấm công ca hành chính. | Tải lại danh sách chấm công; bản ghi trung tâm khác cũng trả mã này. |
| `STAFF_ALREADY_CHECKED_IN` | 409 | Nhân viên đã có bản ghi ca hành chính trong ngày làm việc này. | Sửa bản ghi hiện có thay vì tạo trùng; mỗi nhân viên một bản ghi cho một ngày. |
| `STAFF_NOT_CHECKED_IN` | 409 | Hôm nay chưa có bản ghi ca hành chính đang mở để check-out. | Check-in trước, hoặc nhờ quản lý ghi hộ kèm lý do nếu quên chấm. |
| `STAFF_ALREADY_CHECKED_OUT` | 409 | Bản ghi ca hành chính hôm nay đã check-out. | Cần sửa giờ thì nhờ quản lý sửa bản ghi kèm lý do. |
| `STAFF_KPI_TARGET_NOT_FOUND` | 404 | Không tìm thấy mục tiêu KPI nhân sự. | Tải lại danh sách mục tiêu KPI; mục tiêu trung tâm khác cũng trả mã này. |
| `STAFF_KPI_TARGET_EXISTS` | 409 | Nhân viên đã có mục tiêu KPI cho tháng và chỉ số này. | Sửa mục tiêu hiện có thay vì tạo trùng. |
| `STAFF_KPI_TARGET_INVALID_TRANSITION` | 422 | Mục tiêu KPI không chuyển được sang trạng thái này. | Đánh giá cần có kết quả trước; mục tiêu đã đánh giá phải mở lại mới sửa số, đã huỷ chỉ mở lại được. |
| `TEACHER_CANDIDATE_NOT_FOUND` | 404 | Không tìm thấy ứng viên giáo viên. | Tải lại danh sách ứng viên; ứng viên trung tâm khác cũng trả mã này. |
| `TEACHER_CANDIDATE_EXISTS` | 409 | Trung tâm đã có ứng viên còn hiệu lực với email này. | Mở lại/sửa ứng viên hiện có thay vì tạo trùng. |
| `TEACHER_CANDIDATE_INVALID_TRANSITION` | 422 | Ứng viên không chuyển được sang giai đoạn này. | Giai đoạn chỉ tiến về phía trước; đã thoát chỉ mở lại về `applied`, đã nhận việc là trạng thái cuối và không đánh giá thêm. |
| `TEACHER_CANDIDATE_NOT_HIRED` | 422 | Ứng viên chưa được nhận việc nên chưa lập kế hoạch đào tạo. | Chuyển ứng viên sang `hired` trước khi thêm mục đào tạo hội nhập. |
| `TEACHER_TRAINING_ITEM_NOT_FOUND` | 404 | Không tìm thấy mục đào tạo hội nhập. | Tải lại kế hoạch đào tạo; mục trung tâm khác cũng trả mã này. |
| `LEARNING_PATH_NOT_FOUND` | 404 | Không tìm thấy lộ trình học cá nhân hóa. | Tải lại danh sách lộ trình; lộ trình trung tâm khác, hoặc của học viên khác khi người gọi là học viên, cũng trả mã này. |
| `LEARNING_PATH_EXISTS` | 409 | Học viên đã có lộ trình còn hiệu lực với tiêu đề này. | Sửa lộ trình hiện có thay vì tạo trùng. |
| `LEARNING_PATH_STEP_NOT_FOUND` | 404 | Không tìm thấy bước trong lộ trình học. | Tải lại các bước của lộ trình; bước trung tâm khác hoặc của học viên khác cũng trả mã này. |
| `LEARNING_PATH_STEP_EXISTS` | 409 | Lộ trình đã có bước còn hiệu lực ở vị trí này hoặc cho mục này. | Chọn vị trí khác hoặc sửa bước hiện có thay vì tạo trùng. |
| `LEARNING_PATH_INVALID_TRANSITION` | 422 | Lộ trình/bước không chuyển được sang trạng thái này. | Lộ trình đã lưu trữ là trạng thái cuối; bước đã hoàn thành chỉ mở lại về `in_progress`, bước đã bỏ qua bỏ qua lại về `not_started`/`in_progress`. |
| `LEARNING_PATH_REFERENCE_NOT_FOUND` | 422 | Không tìm thấy khoá học/môn/bài tập/bài kiểm tra được tham chiếu trong trung tâm. | Chọn mục còn hiệu lực của cùng trung tâm; mục trung tâm khác cũng trả mã này. |
| `COMMUNITY_THREAD_NOT_FOUND` | 404 | Không tìm thấy chủ đề cộng đồng. | Tải lại danh sách chủ đề; chủ đề trung tâm khác, hoặc chủ đề đã ẩn khi không phải người kiểm duyệt, cũng trả mã này. |
| `COMMUNITY_THREAD_LOCKED` | 422 | Chủ đề đã khoá hoặc đã ẩn nên không nhận trả lời/sửa nội dung. | Người kiểm duyệt mở lại chủ đề trước khi trả lời hoặc sửa. |
| `COMMUNITY_THREAD_INVALID_TRANSITION` | 422 | Chủ đề không chuyển được sang trạng thái này. | Chủ đề đã ẩn chỉ mở lại về `open` rồi mới khoá được. |
| `COMMUNITY_REPLY_NOT_FOUND` | 404 | Không tìm thấy trả lời cộng đồng. | Tải lại các trả lời của chủ đề; trả lời trung tâm khác, đã ẩn, hoặc của chủ đề đã ẩn khi không phải người kiểm duyệt cũng trả mã này. |
| `COMMUNITY_EVENT_NOT_FOUND` | 404 | Không tìm thấy sự kiện cộng đồng. | Tải lại danh sách sự kiện; sự kiện trung tâm khác, hoặc sự kiện nháp khi không phải người quản lý sự kiện, cũng trả mã này. |
| `COMMUNITY_EVENT_INVALID_TRANSITION` | 422 | Sự kiện không chuyển được sang trạng thái này. | Sự kiện đã huỷ/đã hoàn thành là trạng thái cuối; xuất bản chỉ trước khi kết thúc, hoàn thành chỉ sau khi bắt đầu. |
| `COMMUNITY_EVENT_NOT_OPEN` | 422 | Sự kiện chưa mở đăng ký. | Chỉ sự kiện `published` chưa kết thúc mới nhận đăng ký; sự kiện nháp/đã huỷ/đã hoàn thành/đã qua đều bị từ chối. |
| `COMMUNITY_EVENT_ALREADY_REGISTERED` | 409 | Bạn đã có đăng ký còn hiệu lực cho sự kiện này. | Huỷ đăng ký hiện tại trước nếu muốn đăng ký lại. |
| `COMMUNITY_EVENT_CAPACITY_TOO_SMALL` | 422 | Sức chứa không thể thấp hơn số ghế đã có người đăng ký. | Giữ sức chứa ít nhất bằng số ghế đã lấy, hoặc bỏ giới hạn sức chứa. |
| `COMMUNITY_REGISTRATION_NOT_FOUND` | 404 | Không tìm thấy đăng ký sự kiện. | Tải lại sự kiện; đăng ký trung tâm khác cũng trả mã này. |
| `COMMUNITY_REGISTRATION_INVALID_TRANSITION` | 422 | Đăng ký không chuyển được sang trạng thái này. | Chỉ huỷ đăng ký `registered`/`waitlisted` trước khi sự kiện kết thúc; điểm danh chỉ sau khi sự kiện bắt đầu. |
| `RETAIL_ITEM_NOT_FOUND` | 404 | Không tìm thấy mặt hàng bán lẻ. | Tải lại danh mục mặt hàng; mặt hàng trung tâm khác cũng trả mã này. |
| `RETAIL_SKU_EXISTS` | 409 | Trung tâm đã có mặt hàng còn hiệu lực với SKU này. | Dùng SKU khác hoặc sửa mặt hàng hiện có thay vì tạo trùng. |
| `RETAIL_ITEM_INACTIVE` | 422 | Mặt hàng đã ngừng bán nên không bán được. | Kích hoạt lại mặt hàng trước khi bán; nhập kho/điều chỉnh vẫn được khi ngừng bán. |
| `RETAIL_INSUFFICIENT_STOCK` | 422 | Tồn kho không đủ cho đơn bán này. | Nhập thêm kho hoặc giảm số lượng; không dòng nào được ghi khi thiếu tồn. |
| `RETAIL_STOCK_NEGATIVE` | 422 | Biến động kho này làm tồn âm hoặc vượt trần. | Kiểm tra lại số lượng điều chỉnh so với tồn hiện tại. |
| `RETAIL_SALE_NOT_FOUND` | 404 | Không tìm thấy đơn bán lẻ. | Tải lại danh sách đơn bán; đơn trung tâm khác cũng trả mã này. |
| `RETAIL_SALE_INVALID_TRANSITION` | 422 | Chỉ huỷ được đơn bán đã hoàn thành. | Đơn đã huỷ không huỷ lại được và kho chỉ hoàn đúng một lần. |
| `RETAIL_STUDENT_NOT_FOUND` | 422 | Không tìm thấy học viên được nêu trong trung tâm. | Chọn học viên còn hiệu lực của cùng trung tâm, hoặc bỏ trống cho khách vãng lai. |
| `STUDENT_CARD_NOT_FOUND` | 404 | Không tìm thấy thẻ học viên. | Tải lại danh sách thẻ; thẻ trung tâm khác cũng trả mã này. |
| `STUDENT_CARD_CODE_EXISTS` | 409 | Trung tâm đã có thẻ còn hiệu lực với mã này. | Dùng mã thẻ khác; mã thẻ mất/đã thay vẫn giữ chỗ, không cấp lại cho người khác. |
| `STUDENT_CARD_ACTIVE_EXISTS` | 409 | Học viên đã có một thẻ đang hoạt động. | Thu hồi/tạm khoá/báo mất thẻ hiện tại hoặc dùng luồng thay thẻ. |
| `STUDENT_CARD_INVALID_TRANSITION` | 422 | Thẻ không chuyển được sang trạng thái này. | Thẻ `replaced` là cuối và chỉ đọc; thay thẻ qua luồng thay thẻ, không đặt trực tiếp. |
| `STUDENT_CARD_STUDENT_NOT_FOUND` | 422 | Không tìm thấy học viên được nêu trong trung tâm. | Chọn học viên còn hiệu lực của cùng trung tâm. |
| `AI_TUTOR_SESSION_NOT_FOUND` | 404 | Không tìm thấy phiên AI tutor. | Tải lại danh sách phiên; phiên trung tâm khác hoặc của người khác (khi không thuộc vai giám sát) cũng trả mã này. |
| `AI_TUTOR_EXCHANGE_NOT_FOUND` | 404 | Không tìm thấy lượt hỏi đáp AI tutor. | Chỉ chấm hữu ích được câu trả lời trong phiên của chính mình. |
| `AI_TUTOR_SESSION_CLOSED` | 422 | Phiên AI tutor đã đóng. | Mở lại phiên trước khi hỏi tiếp, hoặc mở phiên mới. |
| `AI_TUTOR_COURSE_NOT_FOUND` | 422 | Không tìm thấy khoá học được nêu trong phạm vi của người gọi. | Chọn khoá đã xuất bản mà học viên đang ghi danh hoặc giáo viên/trợ giảng phụ trách lớp. |
| `AI_TUTOR_QUESTION_LIMIT` | 422 | Phiên AI tutor đã đạt giới hạn số câu hỏi. | Mở phiên mới để hỏi tiếp. |
| `APPROVAL_REQUEST_NOT_FOUND` | 404 | Không tìm thấy yêu cầu phê duyệt. | Tải lại danh sách yêu cầu; yêu cầu trung tâm khác hoặc của người khác (khi không phải người duyệt) cũng trả mã này. |
| `APPROVAL_REQUEST_INVALID_TRANSITION` | 422 | Chỉ quyết định/huỷ được yêu cầu đang chờ duyệt. | Yêu cầu đã duyệt/từ chối/huỷ là trạng thái cuối; cần thay đổi thì tạo yêu cầu mới. |
| `APPROVAL_SELF_DECISION` | 403 | Người tạo yêu cầu không tự quyết định yêu cầu của mình. | Nhờ một quản lý khác duyệt/từ chối (tách nhiệm vụ). |
| `BUSINESS_RULE_NOT_FOUND` | 404 | Không tìm thấy quy tắc nghiệp vụ. | Tải lại sổ quy tắc; quy tắc trung tâm khác cũng trả mã này, và tra hiệu lực theo khoá không có quy tắc đang bật (chưa tạo hoặc đang tắt) cũng trả mã này. |
| `BUSINESS_RULE_KEY_ALREADY_EXISTS` | 409 | Trung tâm đã có quy tắc còn hiệu lực với khoá này. | Sửa quy tắc hiện có theo khoá đó thay vì tạo trùng; khoá/nhóm/kiểu giá trị không đổi được sau khi tạo. |
| `LEAVE_REQUEST_NOT_FOUND` | 404 | Không tìm thấy đơn nghỉ phép. | Tải lại danh sách đơn nghỉ phép; đơn trung tâm khác hoặc của người khác (khi không phải người duyệt) cũng trả mã này. |
| `LEAVE_REQUEST_INVALID_TRANSITION` | 422 | Chỉ quyết định/huỷ được đơn nghỉ phép đang chờ duyệt. | Đơn đã duyệt/từ chối/huỷ là trạng thái cuối; cần thay đổi thì tạo đơn mới. |
| `LEAVE_REQUEST_SELF_DECISION` | 403 | Người xin nghỉ không tự quyết định đơn của mình. | Nhờ một quản lý khác duyệt/từ chối (tách nhiệm vụ). |
| `LEAVE_REQUEST_OVERLAP` | 409 | Khoảng nghỉ trùng với đơn đang chờ duyệt hoặc đã duyệt của cùng một người. | Chọn khoảng thời gian khác, hoặc huỷ đơn đang chờ trùng khoảng trước khi tạo đơn mới; hai khoảng chạm nhau thì được. |
| `DOCUMENT_NOT_FOUND` | 404 | Không tìm thấy tài liệu thư viện. | Tải lại thư viện; tài liệu trung tâm khác, còn nháp/đã lưu trữ (khi chỉ đọc) hoặc ngoài mức hiển thị của vai trò cũng trả mã này. |
| `DOCUMENT_INVALID_TRANSITION` | 422 | Vòng đời tài liệu không cho phép thao tác này. | Chỉ xuất bản được bản nháp; tài liệu đã lưu trữ là trạng thái cuối, không sửa/thêm phiên bản/lưu trữ lại được. |
| `STUDENT_PROFILE_NOTE_NOT_FOUND` | 404 | Không tìm thấy ghi chú hồ sơ học viên. | Tải lại hồ sơ học viên 360°; ghi chú trung tâm khác hoặc của học viên khác cũng trả mã này. |
| `INCIDENT_NOT_FOUND` | 404 | Không tìm thấy sự cố buổi học. | Tải lại danh sách sự cố; sự cố trung tâm khác cũng trả mã này. |
| `DIGEST_NOT_FOUND` | 404 | Không tìm thấy báo cáo buổi học. | Tải lại danh sách/hộp thư báo cáo; báo cáo trung tâm khác hoặc của con đã huỷ liên kết cũng trả mã này. |
| `DIGEST_NO_RECIPIENTS` | 422 | Chưa có phụ huynh liên kết nào nhận được báo cáo này. | Liên kết tài khoản phụ huynh với học viên trước rồi công bố lại; bản nháp được giữ nguyên. |
| `MATERIAL_NOT_FOUND` | 404 | Không tìm thấy phiếu cấp phát học liệu. | Tải lại danh sách cấp phát; phiếu trung tâm khác cũng trả mã này. |
| `POLL_NOT_FOUND` | 404 | Không tìm thấy bình chọn nhanh. | Tải lại khoang lái lớp học; bình chọn trung tâm khác hoặc của lớp không ghi danh cũng trả mã này. |
| `POLL_OPTION_NOT_FOUND` | 404 | Lựa chọn bình chọn không tồn tại. | Tải lại bình chọn rồi chọn một lựa chọn đang hiển thị. |
| `POLL_ALREADY_OPEN` | 409 | Buổi học đang có bình chọn đang mở. | Đóng bình chọn hiện tại (hoặc chờ hết thời gian) trước khi phát câu hỏi mới. |
| `POLL_CLOSED` | 409 | Bình chọn đã đóng hoặc đã hết thời gian. | Hiện kết quả cuối; không nhận phiếu nữa, kể cả đổi phiếu. |
| `WHITEBOARD_SCENE_TOO_LARGE` | 413 | Bảng trắng vượt quá dung lượng scene cho phép. | Hiện giới hạn từ `details.maxSizeBytes` (1 MiB), xoá bớt nét cũ hoặc chia sang buổi khác rồi lưu lại. |
| `SUBSTITUTE_REQUEST_NOT_FOUND` | 404 | Không tìm thấy yêu cầu dạy thay. | Tải lại chợ dạy thay; yêu cầu trung tâm khác hoặc của đồng nghiệp khi huỷ cũng trả mã này. |
| `SUBSTITUTE_REQUEST_ALREADY_EXISTS` | 409 | Buổi học đã có yêu cầu dạy thay đang mở/chờ duyệt. | Theo dõi yêu cầu hiện tại; chỉ đăng lại sau khi yêu cầu cũ bị từ chối hoặc huỷ. |
| `SUBSTITUTE_ALREADY_CLAIMED` | 409 | Yêu cầu dạy thay đã được đồng nghiệp khác nhận. | Tải lại chợ dạy thay để xem ca còn mở. |
| `SUBSTITUTE_SCHEDULE_CONFLICT` | 409 | Giáo viên dạy thay đã có buổi dạy/trợ giảng trùng giờ. | Đọc `details.conflicts` để biết buổi trùng; chọn ca khác hoặc quản lý xử lý trùng lịch trước khi duyệt. |
| `TEACHER_NOT_FOUND` | 404 | Không tìm thấy giáo viên. | Tải lại danh sách giáo viên; tài khoản không phải giáo viên active của trung tâm cũng trả mã này. |
| `AVAILABILITY_SLOT_OVERLAP` | 409 | Khung giờ rảnh/bận chồng lấn trong cùng một ngày. | Điều chỉnh giờ bắt đầu/kết thúc các khung cùng thứ (khung chạm nhau thì được) rồi lưu lại. |
| `PEDAGOGY_NOTE_NOT_FOUND` | 404 | Không tìm thấy ghi chú sư phạm. | Tải lại sổ sư phạm; ghi chú của người khác hoặc học viên không còn phụ trách cũng trả mã này. |
| `EXERCISE_TEMPLATE_NOT_FOUND` | 404 | Không tìm thấy bài tập mẫu. | Tải lại ngân hàng bài tập; mẫu của giáo viên khác cũng trả mã này. |
| `EXERCISE_TEMPLATE_TITLE_TAKEN` | 409 | Ngân hàng cá nhân đã có bài tập mẫu trùng tiêu đề. | Đổi tiêu đề khác (không phân biệt hoa thường) rồi lưu lại. |
| `MATERIAL_ALREADY_ISSUED` | 409 | Học viên đã được chuẩn bị hoặc đã nhận học liệu này. | Tải lại danh sách cấp phát; thu hồi trước nếu muốn cấp lại. |
| `VERSION_CONFLICT` | 409 | Dữ liệu đã được người khác cập nhật. Vui lòng tải lại trước khi lưu. | Tải bản mới, cho người dùng so sánh/gộp thay đổi; không ghi đè mù. |
| `INVALID_STATE_TRANSITION` | 422 | Thao tác không phù hợp với trạng thái hiện tại. | Tải lại trạng thái, ẩn thao tác không còn hợp lệ. |
| `TRANSFER_ALREADY_PROCESSED` | 409 | Yêu cầu chuyển lớp/bảo lưu đã được xử lý. | Tải lại yêu cầu, hiện kết quả xử lý. |
| `DEFERRAL_NOT_ALLOWED` | 422 | Học viên chưa đủ điều kiện bảo lưu theo quy định của trung tâm. | Hiện điều kiện còn thiếu thuộc phạm vi; liên hệ vận hành lớp. |
| `CLASS_TRANSFER_NOT_ALLOWED` | 422 | Chưa thể chuyển sang lớp này. Vui lòng kiểm tra sĩ số và điều kiện lớp đích. | Tải lại lớp đích, chọn lớp khác. |

Kiểm tra trùng lịch/sĩ số và ghi dữ liệu phải nguyên tử ở máy chủ (transaction + khóa/ràng buộc CSDL): hai yêu cầu đồng thời chỉ một thành công, yêu cầu còn lại nhận đúng mã 409 ở trên, không tạo dữ liệu trùng một phần.

## 6. Mã lỗi học phí, thanh toán và khuyến mãi

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `INVOICE_ALREADY_PAID` | 409 | Hóa đơn này đã được thanh toán đủ. | Tải lại hóa đơn, hiện biên lai nếu có quyền. |
| `INVOICE_CANCELLED` | 409 | Hóa đơn này đã bị hủy, không thể thanh toán. | Tải lại danh sách hóa đơn, liên hệ trung tâm nếu cần hóa đơn mới. |
| `TUITION_OVERDUE` | 422 | Học phí đã quá hạn. Vui lòng thanh toán hoặc liên hệ trung tâm để được hỗ trợ. | Hiện số còn phải đóng và hạn đóng thuộc phạm vi; dẫn tới thanh toán. |
| `PAYMENT_AMOUNT_MISMATCH` | 422 | Số tiền thanh toán chưa khớp với hóa đơn. Vui lòng kiểm tra lại. | Không tự sửa số tiền theo client; tải lại hóa đơn và mã thanh toán mới. |
| `PAYMENT_ALREADY_PROCESSED` | 409 | Giao dịch này đã được ghi nhận. | Tải lại hóa đơn/biên lai; không tạo giao dịch thứ hai. |
| `PAYMENT_WEBHOOK_INVALID_SIGNATURE` | 400 | Chữ ký webhook không hợp lệ. | Chỉ dành cho hệ thống gọi webhook; không hiển thị cho người dùng cuối, ghi log cảnh báo máy chủ. |
| `PAYMENT_PROVIDER_UNAVAILABLE` | 503 | Cổng thanh toán tạm thời chưa sẵn sàng. Vui lòng thử lại sau. | Giữ đơn/hóa đơn ở trạng thái chờ, thử lại có giãn cách với cùng khóa chống trùng. |
| `DISCOUNT_NOT_FOUND` | 404 | Không tìm thấy mã giảm giá này. | Chỉ dùng cho quản trị mã theo id; mã của trung tâm khác cũng trả mã này. Kiểm tra mã tại thanh toán dùng `DISCOUNT_CODE_INVALID`. |
| `DISCOUNT_CODE_ALREADY_EXISTS` | 409 | Mã này đã được dùng trong trung tâm. | Chọn mã khác; mã đã xoá mềm thì tạo lại được. |
| `DISCOUNT_CODE_INVALID` | 422 | Mã giảm giá không hợp lệ hoặc đã hết hạn. | Xóa mã khỏi đơn, tính lại tổng tiền ở máy chủ; không nói rõ mã không tồn tại, đang tắt, chưa bắt đầu hay hết hạn. |
| `DISCOUNT_NOT_APPLICABLE` | 422 | Mã giảm giá không áp dụng cho khóa học/đơn này. | Hiện điều kiện áp dụng công khai, chọn mã khác; đơn dưới tối thiểu kèm `details.minOrderAmountVnd`. |
| `DISCOUNT_USAGE_LIMIT_REACHED` | 409 | Mã giảm giá đã hết lượt sử dụng. | Tính lại đơn không có mã hoặc chọn mã khác; `details.limitScope` là `total` hoặc `perStudent`, không kèm số lượt còn lại. |
| `DISCOUNT_ALREADY_APPLIED` | 409 | Mã giảm giá đã được áp dụng cho đơn này. | Tải lại đơn, không áp mã lần hai; áp lại cùng `reference` của đơn/hoá đơn trả mã này thay vì trừ thêm lượt. |
| `COURSE_REQUIRES_PAYMENT` | 422 | Khóa học này có học phí, cần thanh toán để ghi danh. | Chuyển sang checkout VietQR; ghi danh 1-click chỉ cho khóa miễn phí. |
| `COURSE_IS_FREE` | 422 | Khóa học này miễn phí, đăng ký học ngay không cần thanh toán. | Gọi ghi danh 1-click thay vì checkout. |
| `COURSE_ALREADY_ENROLLED` | 409 | Học viên đã có quyền học khóa này. | Không tạo đơn mới; hiện trạng thái đã ghi danh. |
| `ORDER_NOT_FOUND` | 404 | Không tìm thấy đơn mua khóa học này. | Đơn ngoài phạm vi (học viên khác/con chưa liên kết/trung tâm khác) cũng trả mã này. |
| `PRACTICE_PACK_NOT_FOUND` | 404 | Không tìm thấy gói luyện thi này. | Gói nháp/lưu trữ (với người không quản trị), gói trung tâm khác hoặc đã xoá cũng trả mã này. |
| `PRACTICE_PACK_CODE_EXISTS` | 409 | Mã gói luyện thi đã được dùng trong trung tâm. | Chọn mã khác hoặc sửa gói hiện có; mã gói đã xoá mềm dùng lại được. |
| `PRACTICE_PACK_ORDER_NOT_FOUND` | 404 | Không tìm thấy đơn mua gói luyện thi này. | Đơn ngoài phạm vi (học viên khác/con chưa liên kết/trung tâm khác) cũng trả mã này. |
| `PRACTICE_PACK_REQUIRED` | 409 | Bài luyện này cần gói luyện thi. | Mua gói đang mở bán của môn học rồi bắt đầu lại; bài giữa kỳ/cuối kỳ không bị tính gói. |
| `PRACTICE_PACK_EXPIRED` | 409 | Gói luyện thi đã hết hạn. | Chỉ chặn lượt luyện mới; kết quả đã làm vẫn xem/nộp được, mua gói mới để luyện tiếp. |
| `PRACTICE_PACK_CREDITS_EXHAUSTED` | 409 | Gói luyện thi đã hết lượt. | Chỉ chặn lượt luyện mới; kết quả đã làm vẫn xem/nộp được, mua thêm gói để luyện tiếp. |
| `OFFLINE_PACKAGE_NOT_FOUND` | 404 | Không tìm thấy gói đề giấy/offline trong phạm vi của người gọi. | Tải lại danh sách gói đề; TEACHER chỉ thấy gói của lớp mình dạy. |
| `OFFLINE_VARIANT_NOT_FOUND` | 404 | Mã đề không thuộc gói đề đang chọn. | Chọn lại mã đề trong `variantCodes` của gói. |
| `OFFLINE_PACKAGE_CODE_TAKEN` | 409 | Mã gói đề đã được dùng trong trung tâm. | Chọn mã gói khác hoặc để hệ thống tự sinh. |
| `OFFLINE_PACKAGE_REVOKED` | 409 | Gói đề đã bị thu hồi. | Không in/tải/đồng bộ được nữa; tạo gói mới nếu cần thi lại, bài đã đồng bộ vẫn đọc được. |
| `OFFLINE_PACKAGE_EXPIRED` | 409 | Gói đề đã hết hạn hoặc thời điểm hoàn thành bài ngoài cửa sổ hiệu lực. | Tạo gói mới cho ca thi tiếp theo; đồng bộ sau hạn vẫn nhận nếu bài hoàn thành trong hạn. |
| `OFFLINE_SUBMISSION_HASH_MISMATCH` | 422 | Mã băm bài nộp không khớp nội dung bài làm. | Bài có thể đã bị sửa sau khi nộp; kiểm tra thiết bị phòng máy, không sửa tay mã băm. |
| `OFFLINE_SUBMISSION_CONFLICT` | 409 | Học viên đã có bài nộp khác được đồng bộ cho gói đề này. | Bài đầu tiên được giữ nguyên; liên hệ quản lý đào tạo nếu cần xử lý ngoại lệ. |
| `OFFLINE_STUDENT_NOT_ENROLLED` | 422 | Học viên không còn ghi danh hoạt động trong lớp của gói đề. | Kiểm tra ghi danh lớp trước khi đồng bộ lại. |
| `PAYMENT_NOT_CONFIGURED` | 503 | Thanh toán trực tuyến chưa được cấu hình. | Checkout trả phí và webhook trả mã này khi thiếu cấu hình ngân hàng/bí mật; ghi danh miễn phí vẫn chạy. |
| `REFUND_NOT_FOUND` | 404 | Không tìm thấy yêu cầu hoàn học phí này. | Yêu cầu ngoài trung tâm hoặc đã xoá cũng trả mã này. |
| `REFUND_ORDER_NOT_PAID` | 409 | Đơn chưa thanh toán nên không thể hoàn học phí. | Chỉ đơn `paid` mới tạo được yêu cầu hoàn; đơn chờ/hết hạn/huỷ xử lý theo luồng đơn. |
| `REFUND_ALREADY_EXISTS` | 409 | Đơn đã có yêu cầu hoàn chưa bị từ chối. | Một đơn chỉ một giao dịch hoàn; yêu cầu bị từ chối mới tạo lại được. |
| `REFUND_AMOUNT_ZERO` | 422 | Số tiền hoàn tính ra bằng 0. | Đã học hết buổi, đơn 0 đồng (giảm 100%) hoặc phí hành chính ăn hết phần hoàn; kiểm tra buổi đã học/phí. |
| `REFUND_SESSIONS_EXCEEDED` | 422 | Số buổi đã học vượt tổng số buổi của khoá. | Kiểm tra lại số buổi đã học theo tổng buổi khoá học. |
| `REFUND_SELF_APPROVAL` | 403 | Người tạo yêu cầu không tự duyệt/chi trả được. | ADR-0012 hai người: cần người thứ hai duyệt, từ chối hoặc ghi nhận chi trả. |
| `REFUND_INVALID_TRANSITION` | 409 | Yêu cầu hoàn không ở trạng thái cho phép thao tác này. | Chỉ `pending` mới duyệt/từ chối, chỉ `approved` mới ghi nhận chi trả; tải lại trạng thái. |
| `INVOICE_NOT_FOUND` | 404 | Không tìm thấy hoá đơn học phí này. | Hoá đơn ngoài trung tâm/phạm vi hoặc đã xoá cũng trả mã này. |
| `INVOICE_ORDER_ALREADY_INVOICED` | 409 | Đơn này đã có hoá đơn còn hiệu lực. | Một đơn một hoá đơn; huỷ hoá đơn cũ (khi chưa thu) mới phát hành lại được. |
| `INVOICE_HAS_PAYMENTS` | 409 | Hoá đơn đã có giao dịch thu nên không huỷ được. | Hoá đơn đã thu xử lý qua hoàn tiền/điều chỉnh theo ma trận RBAC 3.7. |
| `INVOICE_ALREADY_VOID` | 409 | Hoá đơn này đã huỷ rồi. | Tải lại trạng thái hoá đơn. |
| `INVOICE_VOID` | 409 | Hoá đơn đã huỷ không thu tiền được. | Phát hành hoá đơn mới thay thế. |
| `INVOICE_PAYMENT_EXCEEDS_REMAINING` | 422 | Số tiền thu vượt phần còn lại của kỳ. | Thu tối đa bằng số còn lại của kỳ; phần thừa ghi kỳ khác/hoàn lại. |
| `CONTRACT_TEMPLATE_NOT_FOUND` | 404 | Không tìm thấy mẫu hợp đồng này. | Mẫu ngoài trung tâm, đã xoá hoặc đã tắt khi tạo hợp đồng cũng trả mã này. |
| `CONTRACT_TEMPLATE_CODE_ALREADY_EXISTS` | 409 | Mã mẫu hợp đồng đã tồn tại trong trung tâm. | Chọn mã khác; mã của mẫu đã xoá mềm dùng lại được. |
| `CONTRACT_NOT_FOUND` | 404 | Không tìm thấy hợp đồng đào tạo này. | Hợp đồng ngoài phạm vi (học viên khác/con chưa liên kết/trung tâm khác) cũng trả mã này. |
| `CONTRACT_ALREADY_SIGNED` | 409 | Hợp đồng đã được ký. | Không ký lại; hiện người ký và thời điểm ký hiện tại. |
| `CONTRACT_CONTENT_TAMPERED` | 422 | Nội dung hợp đồng không khớp mã băm SHA-256 đã lưu. | Không cho ký; liên hệ trung tâm kiểm tra snapshot trước khi xử lý tiếp. |
| `CONTRACT_CODE_ALREADY_EXISTS` | 409 | Chưa sinh được mã hợp đồng duy nhất. | Thử tạo lại; mã do máy chủ sinh nên đây chỉ là chặn trùng hiếm gặp. |
| `CONTRACT_NOT_SIGNED` | 422 | Cần ký hợp đồng đào tạo trước khi tiếp tục. | Dẫn tới bước ký hợp đồng của đúng bên ký kết. |
| `SALARY_GRADE_NOT_FOUND` | 404 | Không tìm thấy bậc lương này. | Bậc ngoài trung tâm, đã xoá hoặc đã tắt khi gán cũng trả mã này. |
| `SALARY_GRADE_CODE_ALREADY_EXISTS` | 409 | Mã bậc lương này đã tồn tại trong trung tâm. | Chọn mã khác; mã của bậc đã xoá mềm dùng lại được. |
| `SALARY_GRADE_IN_USE` | 409 | Bậc lương đang được gán cho giáo viên nên chưa xoá được. | Gán bậc khác cho các giáo viên đó rồi xoá lại. |
| `PAYROLL_NOT_FOUND` | 404 | Không tìm thấy bảng lương này. | Bảng ngoài phạm vi (trung tâm khác, bản nháp với giáo viên, không có dòng của mình) cũng trả mã này. |
| `PAYROLL_ALREADY_GENERATED` | 409 | Tháng này đã có bảng lương. | Xem bảng hiện có; muốn tổng hợp lại thì xoá bản nháp trước. |
| `PAYROLL_SELF_APPROVAL` | 403 | Người tổng hợp bảng lương không tự duyệt hoặc tự chi trả được. | Nhờ một quản lý khác duyệt/chi trả (tách nhiệm vụ bốn mắt). |
| `NOTIFICATION_TEMPLATE_NOT_FOUND` | 404 | Không tìm thấy mẫu thông báo. | Mẫu của trung tâm khác hoặc đã xoá cũng trả mã này; tải lại danh sách mẫu. |
| `NOTIFICATION_TEMPLATE_CODE_ALREADY_EXISTS` | 409 | Mã mẫu thông báo đã được dùng trong trung tâm. | Chọn mã khác hoặc sửa mẫu hiện có. |
| `NOTIFICATION_NOT_FOUND` | 404 | Không tìm thấy thông báo trong hộp thư của bạn. | Thông báo gửi cho người khác cũng trả mã này; tải lại hộp thư. |
| `NOTIFICATION_OUTBOX_NOT_FOUND` | 404 | Không tìm thấy lượt gửi trong hàng đợi. | Lượt gửi của trung tâm khác cũng trả mã này; tải lại hàng đợi. |
| `NOTIFICATION_WS_TICKET_INVALID` | 401 | Vé kết nối thông báo thời gian thực không hợp lệ hoặc đã hết hạn. | Vé sai, hết hạn 30 giây hoặc đã dùng đều trả mã này; client cấp vé mới rồi kết nối lại, hộp thư REST vẫn dùng bình thường. |
| `IDEMPOTENCY_KEY_REQUIRED` | 400 | Yêu cầu thanh toán/ghi danh cần khóa chống trùng. | Client sinh `Idempotency-Key` cho thao tác và dùng lại khi gửi lại cùng ý định. |
| `IDEMPOTENCY_KEY_CONFLICT` | 409 | Khóa chống trùng đã dùng cho nội dung khác. Vui lòng tải lại và thử lại. | Không dùng lại khóa cho payload khác; kiểm tra kết quả thao tác trước. |

Máy chủ tự tính học phí, giảm giá và số thực thu từ dữ liệu niêm yết; số tiền client gửi chỉ để đối chiếu hiển thị. Webhook thanh toán phải xác thực chữ ký nhà cung cấp, chống phát lại và xử lý idempotent theo mã giao dịch: webhook gửi lại trả kết quả cũ, không kích hoạt ghi danh/thu tiền hai lần. Áp mã giảm giá lượt cuối và ghi danh tranh ghế xử lý nguyên tử như mục 5.

## 7. Mã lỗi học tập, bài tập, khảo thí và chứng chỉ

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `NOT_ENROLLED_IN_CLASS` | 403 | Bạn chưa ghi danh lớp này. | Quay về danh sách lớp của mình; không lộ nội dung lớp. |
| `LESSON_LOCKED` | 422 | Bài học chưa được mở. Vui lòng hoàn thành bài trước. | Hiện điều kiện mở bài thuộc tiến độ của mình. |
| `ASSIGNMENT_DEADLINE_PASSED` | 422 | Đã quá hạn nộp bài. | Hiện hạn nộp và chính sách nộp muộn nếu có. |
| `SUBMISSION_ALREADY_GRADED` | 409 | Bài nộp đã được chấm, không thể sửa. | Xem điểm/nhận xét đã công bố; liên hệ giảng viên nếu cần nộp lại. |
| `RESUBMISSION_NOT_ALLOWED` | 422 | Bài tập này không cho phép nộp lại. | Giữ bài hiện tại, xem nhận xét. |
| `GRADE_NOT_PUBLISHED` | 404 | Điểm chưa được công bố. | Hiện trạng thái chờ công bố, không suy luận điểm. |
| `GRADE_OUT_OF_RANGE` | 422 | Điểm chưa nằm trong thang điểm cho phép. | Đánh dấu trường điểm, hiện thang điểm. |
| `RUBRIC_TOTAL_MISMATCH` | 422 | Tổng điểm tối đa các tiêu chí phải bằng thang điểm của bài tập. | Hiện tổng hiện tại so thang điểm, sửa điểm tối đa từng tiêu chí. |
| `RUBRIC_CRITERION_IN_USE` | 422 | Tiêu chí đã có điểm chấm nên không xoá được. | Giữ tiêu chí đó, hoặc chấm lại bài để thay đổi điểm theo tiêu chí. |
| `GRADEBOOK_CONFIG_WEIGHTS_TOTAL_MISMATCH` | 422 | Tổng bốn trọng số thành phần phải đúng 100%. | Hiện tổng hiện tại, sửa từng trọng số cho đủ 100%. |
| `QUIZ_NOT_OPEN` | 422 | Bài kiểm tra chưa mở hoặc đã đóng. | Hiện thời gian mở/đóng thuộc phạm vi. |
| `QUIZ_ATTEMPT_LIMIT_REACHED` | 409 | Bạn đã hết lượt làm bài kiểm tra này. | Xem kết quả lượt đã làm nếu đã công bố. |
| `QUIZ_ATTEMPT_ALREADY_SUBMITTED` | 409 | Lượt làm bài đã được nộp. | Tải lại kết quả/trạng thái lượt làm. |
| `BANK_QUESTION_NOT_FOUND` | 404 | Không tìm thấy câu hỏi trong ngân hàng câu hỏi. | Tải lại danh sách câu hỏi; câu hỏi trung tâm khác/của giáo viên khác khi sửa cũng trả mã này. |
| `QUIZ_NOT_FOUND` | 404 | Không tìm thấy bài kiểm tra. | Tải lại danh sách bài kiểm tra; bài nháp/đã đóng/lớp không ghi danh với học viên cũng trả mã này. |
| `QUIZ_ATTEMPT_NOT_FOUND` | 404 | Không tìm thấy lượt làm bài. | Tải lại danh sách bài kiểm tra; không phân biệt không tồn tại và ngoài phạm vi quyền. |
| `QUIZ_QUESTION_BANK_INSUFFICIENT` | 422 | Ngân hàng câu hỏi chưa đủ câu cho cấu trúc đề. | Đọc `details.shortages` (độ khó, số cần, số đang có), bổ sung câu hỏi hoặc giảm số câu rồi thử lại. |
| `EXAM_MATRIX_NOT_FOUND` | 404 | Không tìm thấy mẫu ma trận đề trong phạm vi của bạn. | Tải lại danh sách mẫu ma trận; mẫu trung tâm khác/của giáo viên khác khi sửa cũng trả mã này. |
| `EXAM_MATRIX_BANK_INSUFFICIENT` | 422 | Ngân hàng câu hỏi chưa đủ câu cho một số ô của ma trận. | Đọc `details.shortages` (chủ đề, mức độ, dạng câu, số cần, số đang có, số thiếu), bổ sung câu hỏi đúng ô hoặc giảm số câu của ô rồi sinh lại. |
| `BANK_FOLDER_NOT_FOUND` | 404 | Không tìm thấy thư mục ngân hàng câu hỏi trong phạm vi của bạn. | Tải lại cây thư mục; thư mục trung tâm khác/loại khác cũng trả mã này. |
| `BANK_TAG_NOT_FOUND` | 404 | Không tìm thấy nhãn trong phạm vi của bạn. | Tải lại danh sách nhãn; nhãn của trung tâm khác cũng trả mã này. |
| `BANK_SHARE_NOT_FOUND` | 404 | Không tìm thấy lượt chia sẻ trong phạm vi của bạn. | Tải lại danh sách chia sẻ; chỉ người tạo chia sẻ hoặc quản lý đào tạo mới thu hồi được. |
| `BANK_FOLDER_NAME_TAKEN` | 409 | Đã có thư mục cùng cấp trùng tên. | Đổi tên thư mục khác rồi lưu lại. |
| `BANK_TAG_NAME_TAKEN` | 409 | Đã có nhãn trùng tên (không phân biệt hoa thường). | Dùng nhãn có sẵn hoặc đổi tên khác. |
| `BANK_FOLDER_NOT_EMPTY` | 422 | Thư mục còn thư mục con hoặc mục đã xếp vào. | Chuyển thư mục con và mục ra ngoài trước khi xoá. |
| `BANK_FOLDER_CYCLE` | 422 | Không thể chuyển thư mục vào chính nó hoặc thư mục con của nó. | Chọn thư mục cha khác ngoài cây con của thư mục. |
| `BANK_FOLDER_TOO_DEEP` | 422 | Thư mục chỉ được lồng tối đa 5 cấp. | Chọn thư mục cha nông hơn hoặc tách cây. |
| `TRASH_ITEM_NOT_FOUND` | 404 | Không tìm thấy bản ghi trong thùng rác của trung tâm. | Bản ghi trung tâm khác, đã khôi phục/xoá vĩnh viễn hoặc loại không hỗ trợ cũng trả mã này; tải lại thùng rác. |
| `TRASH_RESTORE_CONFLICT` | 409 | Mã/tên đã bị bản ghi đang sống dùng lại. | Đổi mã/tên bản ghi đang sống hoặc xoá nó trước rồi khôi phục lại. |
| `TRASH_PARENT_DELETED` | 409 | Bản ghi cha vẫn đang bị xoá mềm. | Khôi phục cơ sở/môn/khoá/lớp/thư mục cha trước. |
| `TRASH_PURGE_BLOCKED` | 409 | Còn bản ghi khác tham chiếu nên chưa xoá vĩnh viễn được. | Đọc `details.references` (bảng, số đang sống, số đã xoá mềm), xử lý các bản ghi đó trước. |
| `TRASH_CONFIRMATION_MISMATCH` | 422 | Mã/tên xác nhận gõ lại chưa khớp. | Gõ lại chính xác `confirmationText` của bản ghi. |
| `DATA_EXCHANGE_DATASET_NOT_FOUND` | 404 | Bộ dữ liệu nhập/xuất không tồn tại. | Tải lại danh mục bộ dữ liệu rồi chọn lại. |
| `DATA_EXCHANGE_DATASET_NOT_IMPORTABLE` | 422 | Bộ dữ liệu này chỉ xuất được, không nhập được. | Chỉ nhập môn học/khoá học; học viên dùng luồng tạo hàng loạt. |
| `EQUIPMENT_NOT_FOUND` | 404 | Thiết bị không tồn tại trong trung tâm. | Tải lại danh mục thiết bị; thiết bị trung tâm khác/đã xoá cũng trả mã này. |
| `EQUIPMENT_CODE_ALREADY_EXISTS` | 409 | Đã có thiết bị đang sống trùng mã trong trung tâm. | Đổi mã thiết bị khác rồi lưu lại. |
| `EQUIPMENT_ON_LOAN` | 409 | Thiết bị đang có lượt mượn mở. | Ghi nhận trả thiết bị trước khi đổi trạng thái hoặc xoá. |
| `EQUIPMENT_NOT_AVAILABLE` | 409 | Thiết bị không ở trạng thái sẵn sàng để cho mượn. | Chỉ cho mượn thiết bị `available`; kiểm tra trạng thái hiện tại. |
| `LOAN_NOT_FOUND` | 404 | Lượt mượn không tồn tại trong trung tâm. | Tải lại sổ lượt mượn; lượt trung tâm khác/đã xoá cũng trả mã này. |
| `EQUIPMENT_LOAN_ALREADY_RETURNED` | 409 | Lượt mượn đã được ghi nhận trả. | Tải lại sổ lượt mượn, không ghi nhận trả lần hai. |
| `GRADE_APPEAL_NOT_FOUND` | 404 | Yêu cầu phúc khảo không tồn tại hoặc ngoài phạm vi người gọi. | Tải lại danh sách phúc khảo; yêu cầu trung tâm khác/của học viên khác cũng trả mã này. |
| `GRADE_APPEAL_TARGET_NOT_FOUND` | 404 | Điểm cần phúc khảo không tồn tại hoặc không phải của học viên. | Chỉ phúc khảo điểm của chính mình; chọn lại từ danh sách điểm còn hạn. |
| `GRADE_APPEAL_NOT_PUBLISHED` | 422 | Điểm chưa được công bố (bài tập chưa công bố/chưa chấm, lượt thi chưa nộp) nên chưa phúc khảo được. | Chờ giáo viên công bố điểm rồi gửi lại. |
| `GRADE_APPEAL_WINDOW_CLOSED` | 422 | Đã hết hạn phúc khảo (14 ngày sau khi công bố điểm). | Liên hệ giáo viên/quản lý học thuật nếu có lý do đặc biệt. |
| `GRADE_APPEAL_ALREADY_OPEN` | 409 | Đã có một yêu cầu phúc khảo đang mở cho điểm này. | Chờ kết quả xét yêu cầu hiện tại hoặc rút yêu cầu đó trước. |
| `GRADE_APPEAL_INVALID_TRANSITION` | 422 | Yêu cầu phúc khảo không còn ở trạng thái chờ xét. | Tải lại danh sách; yêu cầu đã xét/đã rút không thao tác tiếp được. |
| `GRADE_APPEAL_SELF_REVIEW` | 403 | Người xét là chính học viên gửi phúc khảo. | Chuyển yêu cầu cho giáo viên/giám khảo/quản lý khác xét. |
| `GRADE_APPEAL_TARGET_CHANGED` | 409 | Bài/điểm đã thay đổi từ khi gửi phúc khảo (nộp lại, huỷ lượt thi). | Tải lại danh sách và kiểm tra trạng thái bài/điểm hiện tại. |
| `TEACHER_MATCHING_COMPETENCY_NOT_FOUND` | 404 | Hồ sơ năng lực giáo viên không tồn tại trong trung tâm. | Tải lại danh sách hồ sơ năng lực; hồ sơ trung tâm khác/đã xoá cũng trả mã này. |
| `TEACHER_MATCHING_COMPETENCY_ALREADY_EXISTS` | 409 | Giáo viên/trợ giảng đã có hồ sơ năng lực đang sống cho môn học này. | Sửa hồ sơ có sẵn thay vì tạo mới cho cùng cặp giáo viên–môn. |
| `TEACHER_MATCHING_CANDIDATE_NOT_FOUND` | 404 | Ứng viên không phải giáo viên/trợ giảng đang hoạt động của trung tâm ở vai trò đã chọn. | Tải lại danh sách ứng viên; ứng viên trung tâm khác/sai vai trò cũng trả mã này. |
| `TEACHER_MATCHING_CLASS_NOT_MATCHABLE` | 422 | Lớp không còn ở trạng thái đang lên kế hoạch/đang diễn ra nên không ghép giáo viên được. | Đọc `details.classStatus`; chỉ ghép cho lớp `planned`/`ongoing`. |
| `TEACHER_MATCHING_ALREADY_ASSIGNED` | 409 | Giáo viên/trợ giảng đã được phân công vào lớp ở vai trò đã chọn. | Không phân công lại cùng người cùng vai trò; chọn ứng viên khác nếu muốn thay. |
| `TEACHER_MATCHING_CONFLICT` | 409 | Ứng viên bị loại cứng: không hoạt động, đã giữ vai trò còn lại trong lớp hoặc trùng lịch buổi học. | Đọc `details.exclusionReasons` rồi chọn ứng viên khác hoặc đổi lịch buổi học. |
| `TEACHER_MATCHING_ON_LEAVE` | 409 | Ứng viên có nghỉ phép đã duyệt trùng buổi học của lớp. | Chọn ứng viên khác hoặc chờ hết kỳ nghỉ phép. |
| `TEACHER_MATCHING_ASSIGNMENT_NOT_FOUND` | 404 | Lần phân công qua ghép giáo viên không tồn tại trong trung tâm. | Tải lại lịch sử phân công; bản ghi trung tâm khác cũng trả mã này. |
| `DATA_MIGRATION_BATCH_NOT_FOUND` | 404 | Đợt di trú không tồn tại trong trung tâm. | Tải lại danh sách đợt; đợt trung tâm khác/đã xoá cũng trả mã này. |
| `DATA_MIGRATION_CODE_ALREADY_EXISTS` | 409 | Mã đợt di trú đã được dùng trong trung tâm. | Đổi mã đợt khác rồi lưu lại. |
| `DATA_MIGRATION_INVALID_TRANSITION` | 422 | Đợt di trú không ở trạng thái cho phép thao tác này. | Đọc `details.status`; tải lại danh sách để xem trạng thái hiện tại. |
| `DATA_MIGRATION_BATCH_LOCKED` | 422 | Đợt di trú đã chốt/quay lui/huỷ nên không sửa được. | Đợt đã đóng là sổ bất biến; tạo đợt mới nếu cần di trú tiếp. |
| `DATA_MIGRATION_NO_RECONCILIATION_LINES` | 422 | Chưa có dòng đối chiếu nào để chốt đợt. | Ghi số lượng nguồn–đích của ít nhất một bộ dữ liệu trước khi chốt. |
| `DATA_MIGRATION_HAS_UNRESOLVED_DISCREPANCIES` | 422 | Đợt còn chênh lệch nguồn–đích chưa xử lý. | Đọc `details.unresolvedDiscrepancies`; đối chiếu lại hoặc chấp nhận chênh lệch kèm giải thích. |
| `DATA_MIGRATION_SELF_SIGN_OFF` | 403 | Người tạo đợt tự chốt đợt của mình. | Nhờ quản trị viên khác chốt (nguyên tắc bốn mắt). |
| `DATA_MIGRATION_LINE_NOT_FOUND` | 404 | Dòng đối chiếu không tồn tại trong đợt/trung tâm. | Tải lại bảng đối chiếu; dòng trung tâm khác cũng trả mã này. |
| `RELEASE_NOT_FOUND` | 404 | Bản phát hành không tồn tại trong trung tâm. | Tải lại danh sách bản; bản trung tâm khác/đã xoá cũng trả mã này. |
| `RELEASE_CODE_ALREADY_EXISTS` | 409 | Mã bản phát hành đã được dùng trong trung tâm. | Đổi mã bản khác rồi lưu lại. |
| `RELEASE_INVALID_TRANSITION` | 422 | Bản phát hành không ở trạng thái cho phép thao tác này. | Đọc `details.status`; tải lại danh sách để xem trạng thái hiện tại. |
| `RELEASE_LOCKED` | 422 | Bản phát hành đã phê duyệt trở đi nên không sửa được. | Bằng chứng cổng đã đóng băng; tạo bản mới nếu cần phát hành tiếp. |
| `RELEASE_NO_GATE_CHECKS` | 422 | Chưa có kiểm tra cổng nào để phê duyệt. | Ghi ít nhất một kiểm tra trước phát hành trước khi phê duyệt. |
| `RELEASE_GATE_CHECKS_BLOCKING` | 422 | Còn kiểm tra cổng đang chờ hoặc không đạt. | Đọc `details.blockingChecks`; xử lý hết hoặc miễn trừ kèm giải thích trước khi phê duyệt. |
| `RELEASE_ROLLBACK_PLAN_REQUIRED` | 422 | Chưa viết kế hoạch quay lui. | Viết kế hoạch quay lui vào bản phát hành trước khi phê duyệt. |
| `RELEASE_SELF_APPROVAL` | 403 | Người tạo bản phát hành tự phê duyệt. | Nhờ quản trị viên khác phê duyệt (nguyên tắc bốn mắt). |
| `RELEASE_SELF_ROLLBACK` | 403 | Người ghi nhận phát hành tự ghi nhận quay lui. | Nhờ quản trị viên khác ghi nhận quay lui (nguyên tắc bốn mắt). |
| `RELEASE_CHECK_NOT_FOUND` | 404 | Kiểm tra cổng không tồn tại trong bản/trung tâm. | Tải lại bảng kiểm tra; kiểm tra trung tâm khác cũng trả mã này. |
| `APPOINTMENT_NOT_FOUND` | 404 | Lịch hẹn không tồn tại trong trung tâm/phạm vi phân công. | Tải lại danh sách lịch hẹn; lịch trung tâm khác/đã xoá cũng trả mã này. |
| `APPOINTMENT_STAFF_CONFLICT` | 409 | Nhân viên phụ trách đã có lịch mở trùng giờ. | Đổi giờ hoặc đổi người phụ trách rồi lưu lại. |
| `APPOINTMENT_INVALID_TRANSITION` | 422 | Lịch hẹn không ở trạng thái cho phép thao tác này. | Đọc `details.status`; tải lại danh sách để xem trạng thái hiện tại. |
| `APPOINTMENT_LOCKED` | 422 | Lịch hẹn đã đóng nên không sửa được. | Tạo lịch hẹn mới nếu cần hẹn lại. |
| `ALUMNI_NOT_FOUND` | 404 | Hồ sơ cựu học viên không tồn tại trong trung tâm. | Tải lại danh sách cựu học viên; hồ sơ trung tâm khác/đã xoá cũng trả mã này. |
| `ALUMNI_ALREADY_EXISTS` | 409 | Đã có hồ sơ cựu học viên dùng email/tài khoản học viên này. | Kiểm tra danh sách trước khi tạo mới. |
| `ALUMNI_INVALID_TRANSITION` | 422 | Xoá hồ sơ cựu học viên đang hoạt động. | Đổi trạng thái sang không còn hoạt động/từ chối liên hệ trước khi xoá. |
| `JOB_POSTING_NOT_FOUND` | 404 | Tin tuyển dụng không tồn tại trong trung tâm/phạm vi đọc. | Tải lại danh sách việc làm; tin trung tâm khác, đã xoá hoặc nháp đọc bởi học viên cũng trả mã này. |
| `JOB_POSTING_INVALID_TRANSITION` | 422 | Tin tuyển dụng không ở trạng thái cho phép thao tác này. | Đọc `details.status`; tải lại danh sách để xem trạng thái hiện tại. |
| `JOB_POSTING_LOCKED` | 422 | Tin tuyển dụng đã đóng nên không sửa được. | Tạo tin mới nếu cần đăng lại. |
| `JOB_APPLICATION_NOT_FOUND` | 404 | Hồ sơ ứng tuyển không tồn tại trong trung tâm/phạm vi của người gọi. | Tải lại danh sách ứng tuyển; hồ sơ của người khác/trung tâm khác cũng trả mã này. |
| `JOB_APPLICATION_ALREADY_EXISTS` | 409 | Đã có hồ sơ ứng tuyển sống cho tin này. | Xem trạng thái hồ sơ hiện có; rút hồ sơ rồi mới ứng tuyển lại được. |
| `JOB_APPLICATION_INVALID_TRANSITION` | 422 | Hồ sơ ứng tuyển không chuyển được sang trạng thái yêu cầu. | Đọc `details.status`; phễu chỉ tiến, không lùi. |
| `JOB_APPLICATION_DEADLINE_PASSED` | 422 | Tin tuyển dụng đã qua hạn ứng tuyển. | Chọn tin còn hạn khác. |
| `PORTFOLIO_ENTRY_NOT_FOUND` | 404 | Mục hồ sơ năng lực không tồn tại trong trung tâm/phạm vi đọc. | Tải lại danh sách hồ sơ năng lực; mục của người khác/trung tâm khác/đã xoá hoặc nháp đọc bởi giáo viên/bạn học cũng trả mã này. |
| `PORTFOLIO_ENTRY_INVALID_TRANSITION` | 422 | Mục hồ sơ năng lực không ở trạng thái cho phép thao tác này. | Đọc `details.status`; tải lại danh sách để xem trạng thái hiện tại. |
| `PORTFOLIO_ENTRY_LOCKED` | 422 | Mục hồ sơ năng lực đã lưu trữ nên không sửa được. | Tạo mục mới nếu cần cập nhật. |
| `PORTFOLIO_ENDORSEMENT_NOT_FOUND` | 404 | Xác nhận năng lực không tồn tại trong trung tâm/phạm vi của người gọi. | Tải lại mục hồ sơ; xác nhận của người khác cũng trả mã này. |
| `PORTFOLIO_ENDORSEMENT_ALREADY_EXISTS` | 409 | Đã có xác nhận sống của người gọi cho mục này. | Thu hồi xác nhận cũ nếu muốn xác nhận lại. |
| `PORTFOLIO_ENDORSEMENT_SELF` | 422 | Tự xác nhận mục hồ sơ năng lực của chính mình. | Nhờ giáo viên khác xác nhận. |
| `FORECAST_RUN_NOT_FOUND` | 404 | Lần dự báo vận hành không tồn tại trong trung tâm. | Tải lại danh sách dự báo; lần chạy của trung tâm khác/đã xoá cũng trả mã này. |
| `FORECAST_RUN_INVALID_TRANSITION` | 422 | Lần dự báo không ở trạng thái cho phép thao tác này. | Đọc `details.status`; đã lưu trữ thì không đối chiếu/lưu trữ lại, chưa lưu trữ thì chưa xoá được. |
| `FORECAST_INSUFFICIENT_HISTORY` | 422 | Dưới 3 tháng lịch sử có số liệu quan sát cho chỉ số đã chọn. | Đọc `details.sampleCount`; chọn chỉ số khác hoặc chờ thêm dữ liệu rồi chạy lại. |
| `FEATURE_FLAG_NOT_FOUND` | 404 | Cờ tính năng không tồn tại trong trung tâm (theo id hoặc khoá khi đánh giá). | Tải lại danh sách cờ; cờ của trung tâm khác/đã xoá cũng trả mã này. |
| `FEATURE_FLAG_KEY_ALREADY_EXISTS` | 409 | Đã có cờ còn sống của trung tâm dùng khoá này. | Chọn khoá khác, hoặc xoá cờ nháp/đã lưu trữ đang giữ khoá trước. |
| `FEATURE_FLAG_INVALID_TRANSITION` | 422 | Cờ tính năng không ở trạng thái cho phép thao tác này. | Đọc `details.status`; cờ đang bật cần tạm dừng trước khi lưu trữ/xoá, cờ đã lưu trữ khoá sửa. |
| `STATUS_INCIDENT_NOT_FOUND` | 404 | Sự cố trạng thái không tồn tại trong trung tâm. | Tải lại danh sách sự cố; sự cố của trung tâm khác cũng trả mã này. |
| `STATUS_INCIDENT_INVALID_TRANSITION` | 422 | Sự cố đã xử lý xong (hoặc đã ở đúng trạng thái đích). | Đọc `details.status`; mở sự cố mới nếu vấn đề tái diễn. |
| `PRINT_BATCH_NOT_FOUND` | 404 | Lô in hàng loạt không tồn tại trong trung tâm. | Tải lại danh sách lô in; lô của trung tâm khác/đã xoá cũng trả mã này. |
| `PRINT_BATCH_INVALID_TRANSITION` | 422 | Lô in không ở trạng thái cho phép thao tác này. | Đọc `details.status`; lô đang chờ/đang in cần huỷ hoặc in xong trước khi xoá, ghi kết quả mục chỉ khi đang chờ/đang in. |
| `PRINT_ITEM_NOT_FOUND` | 404 | Mục in không tồn tại trong lô đã nêu. | Tải lại chi tiết lô in; mục của lô/trung tâm khác cũng trả mã này. |
| `TRANSPORT_ROUTE_NOT_FOUND` | 404 | Tuyến xe đưa đón không tồn tại trong trung tâm. | Tải lại danh sách tuyến xe; tuyến của trung tâm khác/đã xoá cũng trả mã này. |
| `TRANSPORT_ROUTE_INVALID_TRANSITION` | 422 | Tuyến xe không ở trạng thái cho phép thao tác này. | Đọc `details.status`; tuyến đang chạy cần tạm dừng trước khi lưu trữ/xoá, ghi kết quả học sinh chỉ khi đang chạy, thêm học sinh chỉ khi nháp/đang chạy. |
| `TRANSPORT_PASSENGER_NOT_FOUND` | 404 | Học sinh không tồn tại trong tuyến xe đã nêu. | Tải lại chi tiết tuyến; học sinh của tuyến/trung tâm khác cũng trả mã này. |
| `TRANSPORT_PASSENGER_ALREADY_REGISTERED` | 409 | Học sinh đã có chỗ trên tuyến xe này. | Kiểm tra lại danh sách học sinh của tuyến; huỷ chỗ cũ trước khi đăng ký lại. |
| `TRANSPORT_ROUTE_FULL` | 422 | Danh sách học sinh vượt sức chứa của xe. | Tăng sức chứa, chuyển học sinh sang tuyến khác hoặc huỷ chỗ không dùng. |
| `BOARDING_RECORD_NOT_FOUND` | 404 | Bản ghi bán trú không tồn tại trong trung tâm. | Tải lại danh sách bán trú; bản ghi của trung tâm khác/đã xoá cũng trả mã này. |
| `BOARDING_RECORD_ALREADY_EXISTS` | 409 | Học sinh đã có bản ghi bán trú còn sống trong ngày này. | Kiểm tra lại danh sách bán trú của ngày; huỷ bản ghi cũ trước khi tạo lại. |
| `BOARDING_RECORD_INVALID_TRANSITION` | 422 | Bản ghi bán trú không chuyển được sang trạng thái này. | Đọc `details.status`; cần có mặt trước khi kết thúc, ngày đã có mặt/hoàn thành/vắng/huỷ giữ làm lịch sử. |
| `MEDICAL_RECORD_NOT_FOUND` | 404 | Hồ sơ y tế không tồn tại trong trung tâm. | Tải lại danh sách y tế; hồ sơ của trung tâm khác cũng trả mã này. |
| `MEDICAL_RECORD_INVALID_TRANSITION` | 422 | Hồ sơ y tế đã xử lý xong (hoặc đã ở đúng trạng thái đích). | Đọc `details.status`; mở hồ sơ mới nếu vấn đề tái diễn. |
| `LANDING_PAGE_NOT_FOUND` | 404 | Trang đích không tồn tại trong trung tâm; ở endpoint công khai cũng trả mã này khi trung tâm/slug không tồn tại hoặc trang chưa xuất bản. | Tải lại danh sách trang; kiểm tra slug và trạng thái xuất bản. |
| `LANDING_PAGE_SLUG_ALREADY_EXISTS` | 409 | Đã có trang còn sống của trung tâm dùng slug này. | Chọn slug khác, hoặc xoá trang nháp/đã lưu trữ đang giữ slug trước. |
| `LANDING_PAGE_INVALID_TRANSITION` | 422 | Trang đích không ở trạng thái cho phép thao tác này. | Đọc `details.status`; trang đang xuất bản cần tạm dừng trước khi lưu trữ/xoá, trang đã lưu trữ khoá sửa. |
| `FORM_SUBMISSION_NOT_FOUND` | 404 | Lượt gửi biểu mẫu không tồn tại trong trung tâm. | Tải lại danh sách lượt gửi; lượt gửi của trung tâm khác cũng trả mã này. |
| `FORM_SUBMISSION_INVALID_TRANSITION` | 422 | Lượt gửi không chuyển được sang trạng thái đích từ trạng thái hiện tại. | Đọc `details.status`; lượt mới cần liên hệ trước khi chuyển đổi, đã chuyển đổi/từ chối là cuối. |
| `OFFLINE_SYNC_BATCH_NOT_FOUND` | 404 | Lô đồng bộ ngoại tuyến không tồn tại trong phạm vi người gọi. | Tải lại danh sách lô; lô của người khác/trung tâm khác cũng trả mã này trừ quản lý trung tâm. |
| `OFFLINE_SYNC_BATCH_CONFLICT` | 409 | `clientBatchId` đã đăng ký với nền tảng/số mục khác. | Tạo mã lô mới cho lần đồng bộ này; không sửa mã đã dùng. |
| `OFFLINE_SYNC_BATCH_INVALID_OUTCOME` | 422 | Số mục áp dụng/thất bại giảm, vượt số mục xếp hàng, hoặc lô đã kết thúc mà báo khác kết quả cũ. | Đọc `details.status`; báo số tích luỹ đúng, lô đã kết thúc chỉ báo lại y hệt. |
| `OFFLINE_SYNC_DISABLED` | 422 | PWA/đệm ngoại tuyến của trung tâm hoặc tuỳ chọn ngoại tuyến của người dùng đang tắt. | Bật lại ở cài đặt trung tâm/tuỳ chọn cá nhân rồi đăng ký lô mới; lô đã đăng ký vẫn đọc/báo kết quả được. |
| `API_KEY_NOT_FOUND` | 404 | Không tìm thấy khoá API, hoặc khoá ngoài phạm vi người gọi. | Khoá của trung tâm khác cũng trả mã này; tải lại danh sách khoá (tính năng 49). |
| `API_KEY_INVALID_TRANSITION` | 422 | Khoá API đã thu hồi hoặc đã hết hạn nên không thu hồi/xoay được nữa. | Cấp khoá mới thay thế; `details.status` cho biết trạng thái hiện tại (tính năng 49). |
| `API_KEY_INVALID` | 401 | Khoá API thiếu, không rõ, đã thu hồi hoặc đã hết hạn trên đường đọc công khai. | Kiểm tra header `X-Api-Key`/Bearer và trạng thái khoá; không phân biệt nguyên nhân để tránh lộ thông tin (tính năng 49). |
| `API_KEY_SCOPE_DENIED` | 403 | Khoá API không mang phạm vi quyền mà thao tác đọc yêu cầu. | Cấp khoá mới với phạm vi phù hợp; `details.scope` nêu phạm vi còn thiếu (tính năng 49). |
| `WEBHOOK_ENDPOINT_NOT_FOUND` | 404 | Không tìm thấy điểm cuối webhook, hoặc điểm cuối ngoài phạm vi người gọi. | Điểm cuối của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 49). |
| `WEBHOOK_ENDPOINT_INVALID_TRANSITION` | 422 | Điểm cuối webhook đã ở trạng thái đích (tạm dừng điểm cuối đang tạm dừng, tiếp tục điểm cuối đang hoạt động). | Tải lại trạng thái điểm cuối rồi thử lại (tính năng 49). |
| `WEBHOOK_ENDPOINT_DISABLED` | 422 | Điểm cuối webhook đang tạm dừng nên không xếp hàng lượt gửi mới được. | Tiếp tục điểm cuối trước, hoặc chọn điểm cuối đang hoạt động (tính năng 49). |
| `WEBHOOK_EVENT_NOT_SUBSCRIBED` | 422 | Điểm cuối webhook chưa đăng ký sự kiện được xếp hàng. | Chọn sự kiện đã đăng ký hoặc đăng ký thêm sự kiện cho điểm cuối (tính năng 49). |
| `WEBHOOK_DELIVERY_NOT_FOUND` | 404 | Không tìm thấy lượt gửi webhook, hoặc lượt gửi ngoài phạm vi người gọi. | Lượt gửi của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 49). |
| `WEBHOOK_DELIVERY_INVALID_TRANSITION` | 422 | Lượt gửi webhook không ở trạng thái cho phép thao tác (ghi kết quả/huỷ chỉ khi đang xếp hàng, thử lại chỉ khi thất bại). | Tải lại trạng thái lượt gửi; `details.status` cho biết trạng thái hiện tại (tính năng 49). |
| `LOYALTY_PROGRAM_DISABLED` | 422 | Chương trình giới thiệu/điểm thưởng của trung tâm đang tắt. | Bật lại trong cài đặt chương trình rồi thao tác lại (tính năng 68). |
| `REFERRAL_CODE_NOT_FOUND` | 404 | Không tìm thấy mã giới thiệu, hoặc mã ngoài phạm vi người gọi. | Mã của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 68). |
| `REFERRAL_CODE_ALREADY_EXISTS` | 409 | Mã giới thiệu đã được cấp trong trung tâm. | Chọn mã khác hoặc để hệ thống tự sinh (tính năng 68). |
| `REFERRAL_CODE_INVALID_TRANSITION` | 422 | Mã giới thiệu không ở trạng thái cho phép thao tác (tạm dừng/tiếp tục/thu hồi). | Tải lại trạng thái mã; `details.status` cho biết trạng thái hiện tại (tính năng 68). |
| `REFERRAL_CODE_DISABLED` | 422 | Mã giới thiệu đang tạm dừng, đã thu hồi, hết hạn hoặc hết lượt dùng. | Tiếp tục mã hoặc cấp mã mới; `details.status` nêu lý do (tính năng 68). |
| `REFERRAL_NOT_FOUND` | 404 | Không tìm thấy lượt giới thiệu, hoặc lượt ngoài phạm vi người gọi. | Lượt của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 68). |
| `REFERRAL_ALREADY_EXISTS` | 409 | Người được giới thiệu đã có một lượt còn hiệu lực trong trung tâm. | Xử lý lượt hiện tại trước; lượt bị từ chối/huỷ không chặn lượt mới (tính năng 68). |
| `REFERRAL_SELF_REFERRAL` | 422 | Người giới thiệu và người được giới thiệu là cùng một thành viên. | Kiểm tra lại tên/mã thành viên của người được giới thiệu (tính năng 68). |
| `REFERRAL_MONTHLY_CAP_REACHED` | 422 | Mã giới thiệu đã đạt trần lượt giới thiệu trong tháng. | Chờ tháng sau hoặc nâng trần trong cài đặt chương trình (tính năng 68). |
| `REFERRAL_INVALID_TRANSITION` | 422 | Lượt giới thiệu không ở trạng thái cho phép thao tác (đủ điều kiện/thưởng/từ chối/huỷ). | Tải lại trạng thái lượt; chỉ lượt đủ điều kiện mới thưởng được (tính năng 68). |
| `POINTS_INSUFFICIENT_BALANCE` | 422 | Số dư điểm khả dụng không đủ (đã trừ phần đang chờ đổi). | Kiểm tra số dư và các yêu cầu đổi đang chờ; `details` nêu số dư/yêu cầu (tính năng 68). |
| `POINT_REDEMPTION_NOT_FOUND` | 404 | Không tìm thấy yêu cầu đổi điểm, hoặc yêu cầu ngoài phạm vi người gọi. | Yêu cầu của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 68). |
| `POINT_REDEMPTION_INVALID_TRANSITION` | 422 | Yêu cầu đổi điểm không ở trạng thái cho phép thao tác (duyệt/áp dụng/từ chối/huỷ). | Tải lại trạng thái yêu cầu; `details.status` cho biết trạng thái hiện tại (tính năng 68). |
| `BRAND_NOT_FOUND` | 404 | Không tìm thấy thương hiệu, hoặc thương hiệu ngoài phạm vi người gọi. | Thương hiệu của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 50). |
| `BRAND_SLUG_ALREADY_EXISTS` | 409 | Slug thương hiệu đã được dùng trong trung tâm. | Chọn slug khác hoặc để hệ thống tự sinh từ tên (tính năng 50). |
| `BRAND_INVALID_TRANSITION` | 422 | Thương hiệu không ở trạng thái cho phép thao tác (kích hoạt/lưu trữ/khôi phục/đặt mặc định/xoá/sửa). | Tải lại trạng thái thương hiệu; `details.status` cho biết trạng thái hiện tại (tính năng 50). |
| `BRAND_IS_DEFAULT` | 422 | Thương hiệu đang là mặc định của trung tâm nên không lưu trữ/xoá được. | Đặt thương hiệu khác làm mặc định trước (tính năng 50). |
| `BRAND_DOMAIN_NOT_FOUND` | 404 | Không tìm thấy tên miền thương hiệu, hoặc tên miền ngoài phạm vi người gọi. | Tên miền của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 50). |
| `BRAND_HOSTNAME_ALREADY_EXISTS` | 409 | Tên miền đã được đăng ký ở một thương hiệu/trung tâm khác trên hệ thống. | Kiểm tra lại tên miền; một tên miền chỉ thuộc một thương hiệu (tính năng 50). |
| `BRAND_DOMAIN_INVALID_TRANSITION` | 422 | Tên miền không ở trạng thái cho phép thao tác (xác minh/kích hoạt/tắt/đặt chính/xoá). | Tải lại trạng thái tên miền; `details.status` cho biết trạng thái hiện tại (tính năng 50). |
| `BRAND_TEMPLATE_NOT_FOUND` | 404 | Không tìm thấy mẫu nội dung, hoặc mẫu ngoài phạm vi người gọi. | Mẫu của trung tâm khác cũng trả mã này; tải lại danh sách (tính năng 50). |
| `BRAND_TEMPLATE_INVALID_TRANSITION` | 422 | Mẫu nội dung không ở trạng thái cho phép thao tác (kích hoạt/lưu trữ/khôi phục/đặt mặc định/xoá/sửa). | Tải lại trạng thái mẫu; `details.status` cho biết trạng thái hiện tại (tính năng 50). |
| `BRAND_TEMPLATE_UNKNOWN_PLACEHOLDER` | 422 | Mẫu dùng biến `{{...}}` ngoài allowlist cố định. | Sửa biến theo danh sách ở mục 2.59; `details.placeholder` nêu biến sai (tính năng 50). |
| `BRAND_NOT_RESOLVED` | 404 | Không có thương hiệu đang hoạt động nào sau tên miền đang hoạt động này. | Kiểm tra tên miền đã xác minh/kích hoạt và thương hiệu đang hoạt động (tính năng 50). |
| `SCHEDULE_PLAN_NOT_FOUND` | 404 | Phương án xếp lịch không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách phương án (tính năng 64). |
| `SCHEDULE_DEMAND_NOT_FOUND` | 404 | Nhu cầu xếp lịch không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách nhu cầu của phương án. |
| `SCHEDULE_PLAN_INVALID_TRANSITION` | 422 | Phương án không đổi trạng thái như vậy được (ví dụ áp dụng trước khi duyệt). | Giải rồi duyệt trước khi áp dụng; xem trạng thái hiện tại trong chi tiết lỗi. |
| `SCHEDULE_PLAN_LOCKED` | 422 | Phương án đã duyệt/áp dụng/lưu trữ không sửa thêm được. | Lưu trữ phương án này và tạo phương án mới. |
| `SCHEDULE_PLAN_NO_DEMANDS` | 422 | Phương án chưa có nhu cầu nào để giải. | Thêm ít nhất một nhu cầu lớp học rồi giải lại. |
| `SCHEDULE_PLAN_NO_ROOMS` | 422 | Trung tâm không có phòng đang hoạt động để xếp lịch. | Thêm hoặc kích hoạt phòng trước khi giải. |
| `SCHEDULE_TEACHER_NOT_FOUND` | 422 | Giáo viên liên kết không phải tài khoản giáo viên đang hoạt động của trung tâm. | Kiểm tra mã giáo viên hoặc bỏ liên kết, chỉ dùng tên giáo viên. |
| `SHARING_EVENT_NOT_FOUND` | 404 | Vụ việc chia sẻ tài khoản không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách vụ việc (tính năng 67). |
| `SHARING_EVENT_INVALID_TRANSITION` | 422 | Vụ việc không đổi trạng thái như vậy được (đã xác nhận/bỏ qua là cuối). | Xem trạng thái hiện tại, chỉ vụ việc đang mở/đang xem xét mới chuyển tiếp được. |
| `ENFORCEMENT_ACTION_NOT_FOUND` | 404 | Biện pháp xử lý không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách biện pháp. |
| `ENFORCEMENT_ACTION_INVALID_TRANSITION` | 422 | Biện pháp đã áp dụng/huỷ không đổi trạng thái thêm được. | Ghi nhận biện pháp mới nếu cần xử lý tiếp. |
| `SHARING_MEMBER_NOT_FOUND` | 422 | Tài khoản liên kết không thuộc trung tâm này. | Kiểm tra mã tài khoản hoặc bỏ liên kết, chỉ dùng tên/mã học viên. |
| `ACCOUNT_PROTECTION_DISABLED` | 422 | Chống chia sẻ tài khoản đang tắt cho trung tâm. | Bật lại trong cài đặt chính sách trước khi đánh giá. |
| `CAMPUS_MAP_POINT_NOT_FOUND` | 404 | Điểm bản đồ cơ sở không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách điểm (tính năng 76). |
| `CAMPUS_ROUTE_NOT_FOUND` | 404 | Tuyến chỉ đường không tồn tại, thuộc trung tâm khác, hoặc chưa có tuyến đã xuất bản giữa hai điểm. | Xuất bản tuyến trước khi tra cứu chỉ đường. |
| `CAMPUS_MAP_INVALID_TRANSITION` | 422 | Điểm/tuyến không đổi trạng thái như vậy được (nháp → đã xuất bản → đã lưu trữ → nháp; đã xuất bản phải lưu trữ trước khi xoá). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `CAMPUS_MAP_CAMPUS_NOT_FOUND` | 422 | Cơ sở liên kết không thuộc trung tâm này. | Chọn lại cơ sở của trung tâm. |
| `CAMPUS_MAP_ROOM_NOT_FOUND` | 422 | Phòng liên kết không thuộc trung tâm này. | Kiểm tra mã phòng hoặc bỏ liên kết phòng. |
| `CAMPUS_MAP_ROOM_MISMATCH` | 422 | Phòng liên kết thuộc cơ sở khác với điểm bản đồ. | Chọn phòng của đúng cơ sở. |
| `CAMPUS_MAP_CODE_ALREADY_EXISTS` | 409 | Mã điểm đã được dùng bởi điểm còn sống khác trong trung tâm. | Chọn mã điểm khác. |
| `CAMPUS_MAP_NO_LOCATION` | 422 | Điểm chưa có liên kết ngoài, toạ độ hay địa chỉ để tạo liên kết bản đồ. | Bổ sung một trong ba thông tin vị trí. |
| `OBSERVABILITY_METRIC_NOT_FOUND` | 404 | Chỉ số quan trắc không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách chỉ số (tính năng 83). |
| `OBSERVABILITY_INCIDENT_NOT_FOUND` | 404 | Sự cố cảnh báo không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách sự cố. |
| `OBSERVABILITY_INVALID_TRANSITION` | 422 | Chỉ số/sự cố không đổi trạng thái như vậy được (bật/tắt đúng chiều; xoá cần đang tắt và không còn sự cố đang sống; sự cố open → acknowledged → resolved, resolved là cuối). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `OBSERVABILITY_SLUG_ALREADY_EXISTS` | 409 | Mã chỉ số đã được dùng bởi chỉ số còn sống khác trong trung tâm. | Chọn mã chỉ số khác. |
| `OBSERVABILITY_METRIC_DISABLED` | 422 | Chỉ số đang tắt nên không ghi mẫu được. | Bật chỉ số trước khi ghi mẫu. |
| `PERFORMANCE_SCENARIO_NOT_FOUND` | 404 | Kịch bản kiểm thử tải không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách kịch bản (tính năng 82). |
| `PERFORMANCE_RUN_NOT_FOUND` | 404 | Lượt chạy kiểm thử không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách lượt chạy. |
| `PERFORMANCE_INVALID_TRANSITION` | 422 | Kịch bản/lượt chạy không đổi trạng thái như vậy được (bật/tắt đúng chiều; xoá cần đang tắt; chỉ lượt đạt ngân sách và chưa phải mốc mới đặt làm mốc được). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `PERFORMANCE_SLUG_ALREADY_EXISTS` | 409 | Mã kịch bản đã được dùng bởi kịch bản còn sống khác trong trung tâm. | Chọn mã kịch bản khác. |
| `PERFORMANCE_SCENARIO_DISABLED` | 422 | Kịch bản đang tắt nên không ghi lượt chạy được. | Bật kịch bản trước khi ghi lượt chạy. |
| `LEGAL_DOCUMENT_NOT_FOUND` | 404 | Hồ sơ pháp lý không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách hồ sơ (tính năng 78). |
| `LEGAL_SIGNER_NOT_FOUND` | 404 | Bên ký không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách bên ký. |
| `LEGAL_SIGNING_INVALID_TRANSITION` | 422 | Hồ sơ/bên ký không đổi trạng thái như vậy được (hồ sơ draft → pending_signature → signed/rejected/expired/cancelled; sửa hồ sơ/bên ký chỉ khi draft; xoá hồ sơ chỉ draft/cancelled; hết hạn chỉ khi pending_signature đã qua hạn ký). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `LEGAL_DOCUMENT_CODE_ALREADY_EXISTS` | 409 | Mã hồ sơ đã được dùng bởi hồ sơ còn sống khác trong trung tâm. | Chọn mã hồ sơ khác. |
| `LEGAL_SIGNING_ORDER_ALREADY_EXISTS` | 409 | Bước ký đã có bên ký còn sống khác trong cùng hồ sơ. | Chọn thứ tự ký khác. |
| `LEGAL_DOCUMENT_NOT_READY` | 422 | Hồ sơ chưa đủ điều kiện gửi ký (thiếu tham chiếu tệp + mã băm SHA-256, chưa có bên ký, hoặc hạn ký đã qua). | Bổ sung phần còn thiếu rồi gửi lại. |
| `LEGAL_SIGNER_OUT_OF_ORDER` | 422 | Bước ký trước còn đang chờ nên chưa ghi kết quả cho bước này được (ký tuần tự theo thứ tự). | Ghi kết quả cho bước ký trước trước. |
| `NOTIFICATION_CHANNEL_NOT_FOUND` | 404 | Kênh thông báo không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách kênh (tính năng 35). |
| `NOTIFICATION_CHANNEL_ROUTE_NOT_FOUND` | 404 | Quy tắc định tuyến kênh không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách định tuyến. |
| `NOTIFICATION_CHANNEL_TEST_RUN_NOT_FOUND` | 404 | Lượt thử kênh nội bộ không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách lượt thử. |
| `NOTIFICATION_CHANNEL_INVALID_TRANSITION` | 422 | Kênh không đổi trạng thái như vậy được (draft → ready → disabled → ready; xoá chỉ draft/disabled). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `NOTIFICATION_CHANNEL_CODE_ALREADY_EXISTS` | 409 | Mã kênh đã được dùng bởi kênh còn sống khác trong trung tâm. | Chọn mã kênh khác. |
| `NOTIFICATION_CHANNEL_ROUTE_ALREADY_EXISTS` | 409 | Nhóm thông báo đã có quy tắc định tuyến tới kênh đó. | Sửa quy tắc hiện có thay vì tạo mới. |
| `NOTIFICATION_CHANNEL_ROUTE_PRIORITY_ALREADY_EXISTS` | 409 | Ưu tiên đã có quy tắc khác cho cùng nhóm thông báo và loại kênh. | Chọn ưu tiên khác. |
| `NOTIFICATION_CHANNEL_NOT_READY` | 422 | Kênh chưa đủ điều kiện kích hoạt/giữ trạng thái sẵn sàng (thiếu nhãn người gửi hoặc tên tham chiếu cấu hình). | Bổ sung nhãn + tên tham chiếu (chỉ tên, không khai secret) rồi thử lại. |
| `OPERATIONS_ASSISTANT_RULE_NOT_FOUND` | 404 | Quy tắc trợ lý vận hành không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách quy tắc (tính năng 51). |
| `OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND` | 404 | Đề xuất trợ lý vận hành không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách đề xuất. |
| `OPERATIONS_ASSISTANT_RUN_NOT_FOUND` | 404 | Lượt chạy trợ lý vận hành không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách lượt chạy. |
| `OPERATIONS_ASSISTANT_RULE_CODE_ALREADY_EXISTS` | 409 | Mã quy tắc đã được dùng bởi quy tắc còn sống khác trong trung tâm. | Chọn mã quy tắc khác. |
| `OPERATIONS_ASSISTANT_INVALID_TRANSITION` | 422 | Đề xuất không đổi trạng thái như vậy được (pending → approved → applied; pending/approved → rejected; sửa/xoá chỉ pending thủ công/chưa quyết). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `OPERATIONS_ASSISTANT_RULE_DISABLED` | 422 | Quy tắc đang tắt nên không chạy riêng được. | Bật quy tắc rồi chạy lại. |
| `SPEAKING_RUBRIC_NOT_FOUND` | 404 | Thang chấm nói không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách thang chấm (tính năng 63). |
| `SPEAKING_CRITERION_NOT_FOUND` | 404 | Tiêu chí chấm không tồn tại, thuộc trung tâm khác hoặc không thuộc thang của phiên. | Tải lại danh sách tiêu chí. |
| `SPEAKING_SESSION_NOT_FOUND` | 404 | Phiên chấm nói không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách phiên chấm. |
| `SPEAKING_SCORE_NOT_FOUND` | 404 | Điểm tiêu chí không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách điểm. |
| `SPEAKING_REVIEW_INVALID_TRANSITION` | 422 | Thang/tiêu chí/phiên không đổi trạng thái như vậy được (thang draft → active → disabled, sửa thang/tiêu chí chỉ khi draft; phiên draft → submitted → reviewed/returned/cancelled, sửa/ghi điểm chỉ draft/returned). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `SPEAKING_RUBRIC_CODE_ALREADY_EXISTS` | 409 | Mã thang chấm đã được dùng bởi thang còn sống khác trong trung tâm. | Chọn mã thang khác. |
| `SPEAKING_CRITERION_ORDER_ALREADY_EXISTS` | 409 | Thứ tự đã có tiêu chí còn sống khác trong cùng thang. | Chọn thứ tự khác. |
| `SPEAKING_RUBRIC_NOT_READY` | 422 | Thang chưa có tiêu chí nào nên chưa kích hoạt được. | Thêm ít nhất một tiêu chí rồi kích hoạt. |
| `SPEAKING_RUBRIC_NOT_ACTIVE` | 422 | Thang chưa kích hoạt hoặc đã tắt nên không tạo phiên chấm được. | Kích hoạt thang trước khi tạo phiên. |
| `SPEAKING_SESSION_NOT_READY` | 422 | Phiên chưa chấm đủ mọi tiêu chí của thang nên chưa gửi duyệt được. | Chấm đủ các tiêu chí rồi gửi duyệt. |
| `SPEAKING_SCORE_OUT_OF_RANGE` | 422 | Điểm nằm ngoài khoảng 0..điểm tối đa của tiêu chí. | Nhập điểm trong khoảng cho phép. |
| `ADMISSIONS_CHATBOT_FAQ_NOT_FOUND` | 404 | Câu hỏi thường gặp của chatbot tuyển sinh không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách câu hỏi (tính năng 69). |
| `ADMISSIONS_CHATBOT_CONVERSATION_NOT_FOUND` | 404 | Hội thoại chatbot tuyển sinh không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách hội thoại. |
| `ADMISSIONS_CHATBOT_FAQ_QUESTION_ALREADY_EXISTS` | 409 | Trung tâm đã có câu hỏi thường gặp còn sống khác với cùng nội dung câu hỏi (không phân biệt hoa thường). | Sửa câu hỏi hiện có thay vì tạo mới. |
| `ADMISSIONS_CHATBOT_FAQ_NOT_READY` | 422 | Câu hỏi chưa đủ điều kiện xuất bản/giữ trạng thái đã xuất bản (chưa có từ khoá nào để bot khớp). | Thêm ít nhất một từ khoá rồi thử lại. |
| `ADMISSIONS_CHATBOT_INVALID_TRANSITION` | 422 | Câu hỏi/hội thoại không đổi trạng thái như vậy được (câu hỏi đã lưu trữ đóng băng, đã xuất bản phải gỡ/lưu trữ trước khi xoá; hội thoại đã đóng phải mở lại trước khi ghi tin). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `CALL_LOG_NOT_FOUND` | 404 | Nhật ký cuộc gọi không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách cuộc gọi (tính năng 73). |
| `CALL_RECORDING_NOT_FOUND` | 404 | Tham chiếu ghi âm không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách ghi âm. |
| `CALL_CENTER_INVALID_TRANSITION` | 422 | Cuộc gọi/ghi âm không đổi trạng thái như vậy được (cuộc gọi logged → follow_up → closed, mở lại từ closed; sửa chỉ khi chưa đóng; xoá chỉ logged chưa có ghi âm; ghi âm đã xoá tham chiếu không sửa được). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `CALL_CENTER_STAFF_NOT_FOUND` | 422 | Nhân viên phụ trách không phải tài khoản nhân viên đang hoạt động của trung tâm. | Chọn lại nhân viên phụ trách. |
| `CALL_CENTER_LEAD_NOT_FOUND` | 422 | Lead CRM liên kết không tồn tại trong trung tâm. | Chọn lại lead hoặc bỏ liên kết. |
| `CALL_CENTER_APPOINTMENT_NOT_FOUND` | 422 | Lịch hẹn tư vấn liên kết không tồn tại trong trung tâm. | Chọn lại lịch hẹn hoặc bỏ liên kết. |
| `CALL_CENTER_LINK_MISMATCH` | 422 | Lịch hẹn liên kết thuộc về lead khác với lead đã khai. | Chọn lead/lịch hẹn cho khớp. |
| `CALL_RECORDING_REFERENCE_ALREADY_EXISTS` | 409 | Tham chiếu ghi âm đã được đăng ký bởi bản ghi còn sống khác trong trung tâm. | Kiểm tra lại tham chiếu ghi âm. |
| `CALL_RECORDING_RETENTION_NOT_DUE` | 422 | Ghi âm chưa qua hạn lưu nên chưa xoá tham chiếu được. | Đợi qua hạn lưu rồi xoá tham chiếu. |
| `OCR_DOCUMENT_NOT_FOUND` | 404 | Giấy tờ quét không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách giấy tờ (tính năng 75). |
| `OCR_RUN_NOT_FOUND` | 404 | Lượt OCR không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách lượt OCR. |
| `OCR_FIELD_NOT_FOUND` | 404 | Trường trích xuất không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách trường. |
| `OCR_INVALID_TRANSITION` | 422 | Giấy tờ/lượt OCR/trường không đổi trạng thái như vậy được (giấy tờ registered → archived → registered, sửa chỉ khi chưa có lượt, lưu trữ chặn khi còn lượt đang chờ/xử lý hoặc trường chờ duyệt, xoá chỉ đã lưu trữ hoặc chưa có lượt; lượt queued → processing → completed/failed, failed → queued, completed → reviewed; trường chỉ ghi/sửa/xoá/duyệt khi lượt completed và trường pending). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `OCR_DOCUMENT_CODE_ALREADY_EXISTS` | 409 | Mã giấy tờ đã được dùng bởi giấy tờ còn sống khác trong trung tâm. | Chọn mã giấy tờ khác. |
| `OCR_RUN_ALREADY_ACTIVE` | 409 | Giấy tờ đã có lượt OCR đang chờ hoặc đang xử lý. | Hoàn thành hoặc ghi thất bại lượt đang hoạt động trước. |
| `OCR_RUN_NOT_READY` | 422 | Lượt OCR chưa đóng duyệt được (chưa có trường trích xuất nào, hoặc còn trường chờ duyệt). | Ghi trường và duyệt/sửa/từ chối mọi trường rồi đóng duyệt lại. |
| `OCR_FIELD_ALREADY_EXISTS` | 409 | Tên trường đã có trường còn sống khác trong cùng lượt OCR. | Sửa trường hiện có thay vì thêm mới. |
| `FRANCHISE_PARTNER_NOT_FOUND` | 404 | Đối tác nhượng quyền không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách đối tác (tính năng 79). |
| `FRANCHISE_PACKAGE_NOT_FOUND` | 404 | Gói white-label không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách gói. |
| `FRANCHISE_CHECKLIST_ITEM_NOT_FOUND` | 404 | Mốc checklist vận hành không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách mốc. |
| `FRANCHISE_INVALID_TRANSITION` | 422 | Không đổi trạng thái như vậy được (vòng đời đối tác/gói/mốc; đối tác đã chấm dứt đóng băng; xoá đối tác chỉ tiềm năng/đã chấm dứt, xoá gói chỉ nháp). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `FRANCHISE_PARTNER_CODE_ALREADY_EXISTS` | 409 | Mã đối tác đã được dùng bởi đối tác còn sống khác trong trung tâm. | Chọn mã đối tác khác. |
| `FRANCHISE_PACKAGE_CODE_ALREADY_EXISTS` | 409 | Mã gói đã được dùng bởi gói còn sống khác trong trung tâm. | Chọn mã gói khác. |
| `FRANCHISE_PACKAGE_DOMAIN_ALREADY_EXISTS` | 409 | Tên miền tham chiếu đã được khai cho gói còn sống khác trong trung tâm (chỉ duy nhất trong trung tâm, chưa kiểm chứng DNS). | Chọn tên miền tham chiếu khác. |
| `FRANCHISE_PACKAGE_ACTIVE_ALREADY_EXISTS` | 409 | Đối tác đã có một gói white-label đang hoạt động. | Đưa gói đang hoạt động về nháp trước. |
| `FRANCHISE_PARTNER_NOT_READY` | 422 | Đối tác chưa đủ điều kiện hoạt động/khôi phục (chưa có gói đang hoạt động hoặc còn mốc bắt buộc chưa xong/chưa miễn). | Kích hoạt một gói và hoàn thành/miễn mọi mốc bắt buộc. |
| `FRANCHISE_PACKAGE_NOT_READY` | 422 | Gói chưa đủ điều kiện kích hoạt/giữ hoạt động (thiếu tên miền tham chiếu hoặc đối tác chưa đàm phán/hoạt động). | Khai tên miền tham chiếu và chuyển đối tác sang đàm phán/hoạt động. |
| `SECURITY_CAMPAIGN_NOT_FOUND` | 404 | Đợt kiểm thử bảo mật không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách đợt kiểm thử (tính năng 84). |
| `SECURITY_FINDING_NOT_FOUND` | 404 | Phát hiện bảo mật không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách phát hiện. |
| `SECURITY_DRILL_NOT_FOUND` | 404 | Diễn tập khôi phục không tồn tại hoặc thuộc trung tâm khác. | Tải lại danh sách diễn tập. |
| `SECURITY_INVALID_TRANSITION` | 422 | Đợt kiểm thử/phát hiện/diễn tập không đổi trạng thái như vậy được (đợt planned → in_progress → completed/cancelled, sửa chỉ planned/in_progress, xoá chỉ planned/cancelled; phát hiện open → in_remediation/resolved/accepted_risk/false_positive, đóng rồi chỉ mở lại; diễn tập chỉ ghi kết quả/huỷ khi planned, xoá chỉ planned/cancelled). | Xem trạng thái hiện tại rồi chuyển đúng vòng đời. |
| `SECURITY_SLUG_ALREADY_EXISTS` | 409 | Mã đợt kiểm thử/diễn tập đã được dùng bởi bản ghi còn sống khác trong trung tâm. | Chọn mã khác. |
| `SECURITY_CAMPAIGN_NOT_IN_PROGRESS` | 422 | Đợt kiểm thử chưa bắt đầu hoặc đã kết thúc nên không ghi phát hiện được. | Bắt đầu đợt kiểm thử trước khi ghi phát hiện. |
| `CLIENT_LOCALE_NOT_SUPPORTED` | 422 | Ngôn ngữ English chưa được bật cho trung tâm (mặc định hoặc tuỳ chọn cá nhân). | Chọn tiếng Việt hoặc bật English ở cài đặt trung tâm trước. |
| `MEETING_NOT_FOUND` | 404 | Buổi học không có liên kết họp hoặc ngoài phạm vi người gọi. | Tải lại danh sách họp; buổi trung tâm khác/đã huỷ cũng trả mã này. |
| `MEETING_JOIN_URL_INVALID` | 422 | Liên kết tham gia không phải https của đúng nền tảng. | Dán liên kết Zoom/Meet/Teams gốc từ ứng dụng họp. |
| `TEACHER_GROUP_NOT_FOUND` | 404 | Không tìm thấy nhóm giáo viên trong trung tâm. | Nhóm trung tâm khác/đã xoá cũng trả mã này; tải lại danh sách nhóm. |
| `TEACHER_GROUP_NAME_ALREADY_EXISTS` | 409 | Đã có nhóm giáo viên đang sống trùng tên trong trung tâm. | Đổi tên khác rồi lưu lại. |
| `TEACHER_GROUP_MEMBER_ALREADY_EXISTS` | 409 | Giáo viên đã là thành viên đang hoạt động của nhóm. | Không mời/xin tham gia lại; xem danh sách thành viên. |
| `TEACHER_GROUP_MEMBER_NOT_FOUND` | 404 | Giáo viên không còn là thành viên của nhóm. | Tải lại danh sách thành viên. |
| `TEACHER_GROUP_REQUEST_ALREADY_PENDING` | 409 | Đã có lời mời/yêu cầu tham gia đang chờ cho cặp nhóm–giáo viên này. | Chờ xử lý yêu cầu hiện tại hoặc rút/từ chối trước. |
| `TEACHER_GROUP_REQUEST_NOT_FOUND` | 404 | Không tìm thấy lời mời/yêu cầu tham gia trong trung tâm. | Yêu cầu trung tâm khác/người khác cũng trả mã này; tải lại danh sách. |
| `TEACHER_GROUP_REQUEST_NOT_PENDING` | 409 | Lời mời/yêu cầu đã được xử lý rồi. | Tải lại để xem trạng thái mới nhất, không xử lý lại. |
| `TEACHER_GROUP_LAST_OWNER` | 409 | Đây là chủ nhóm duy nhất. | Nâng một thành viên khác lên chủ nhóm trước khi rời/hạ quyền/đưa ra, hoặc xoá nhóm. |
| `SHARED_CLASS_NOT_FOUND` | 404 | Không tìm thấy lớp, hoặc lớp chưa chia sẻ với người gọi. | Lớp trung tâm khác cũng trả mã này; tải lại danh sách lớp dùng chung. |
| `SHARED_CLASS_TEACHER_NOT_FOUND` | 404 | Giáo viên không còn quyền trong lớp. | Tải lại danh sách giáo viên dùng chung. |
| `SHARED_CLASS_MAIN_TEACHER` | 409 | Giáo viên chính đã có toàn quyền trong lớp. | Không cấp quyền dùng chung cho giáo viên chính. |
| `EXAM_MATRIX_ARCHIVED` | 422 | Mẫu ma trận đã lưu trữ nên không sinh đề được. | Kích hoạt lại mẫu (đưa trạng thái về `active`) hoặc chọn mẫu khác. |
| `QUIZ_ATTEMPT_EXPIRED` | 422 | Đã hết thời gian làm bài. | Lượt đã chuyển `expired`; học viên bắt đầu lượt mới nếu còn lượt, hoặc liên hệ giáo viên. |
| `QUIZ_ATTEMPT_IN_PROGRESS` | 409 | Bạn đang có một bài kiểm tra khác đang làm dở. | Đọc `details` (phiên đang dở: lượt, bài, hạn nộp), nộp hoặc chờ hết giờ bài đó rồi mới bắt đầu bài mới; một học viên chỉ một phiên thi tại một thời điểm. |
| `QUIZ_ATTEMPT_PAUSED` | 409 | Lượt thi đang bị giám thị tạm dừng. | Học viên chờ giám thị cho làm tiếp rồi mới nộp; hạn nộp đóng băng trong lúc dừng (tính năng 93). |
| `QUIZ_ATTEMPT_ALREADY_PAUSED` | 409 | Lượt thi đã tạm dừng rồi. | Tải lại bảng giám sát; không tạm dừng lại (tính năng 93). |
| `QUIZ_ATTEMPT_NOT_PAUSED` | 409 | Lượt thi không ở trạng thái tạm dừng. | Tải lại bảng giám sát trước khi cho làm tiếp (tính năng 93). |
| `QUIZ_ATTEMPT_NOT_IN_PROGRESS` | 409 | Lượt thi không còn đang diễn ra. | Lượt đã nộp/hết giờ/đã huỷ thì không tạm dừng/giao lại/buộc nộp được nữa; tải lại bảng giám sát (tính năng 93). |
| `QUIZ_ATTEMPT_VOIDED` | 409 | Lượt thi đã bị giám thị huỷ để cấp lượt mới. | Học viên bắt đầu lượt mới nếu bài còn mở; lượt huỷ không tính vào số lượt tối đa (tính năng 93). |
| `EXAM_CLIENT_SESSION_NOT_FOUND` | 404 | Không tìm thấy phiên thi an toàn, hoặc phiên ngoài phạm vi người gọi. | Phiên của học viên khác/trung tâm khác cũng trả mã này; tải lại danh sách phiên (tính năng 92). |
| `EXAM_CLIENT_SESSION_NOT_ACTIVE` | 409 | Phiên thi an toàn đã kết thúc. | Heartbeat/báo sự kiện trên phiên đã đóng bị từ chối; bắt đầu phiên mới nếu cần thi tiếp (tính năng 92). |
| `EXAM_CLIENT_SESSION_EXPIRED` | 409 | Phiên thi an toàn đã quá hạn 12 giờ. | Phiên được đóng là `expired` kèm kiểm toán; học viên bắt đầu phiên mới (tính năng 92). |
| `CAPSTONE_ALREADY_EVALUATED` | 409 | Bạn đã nộp phiếu chấm cho đồ án này. | Xem phiếu của mình; sửa qua luồng điều chỉnh nếu đủ quyền và còn kỳ chấm. |
| `CAPSTONE_PROJECT_NOT_FOUND` | 404 | Không tìm thấy đồ án này trong phạm vi của bạn. | Tải lại danh sách đồ án; không phân biệt không tồn tại và ngoài phạm vi quyền. |
| `CAPSTONE_PROJECT_EXISTS` | 409 | Học viên đã có một đồ án trong lớp này. | Mở đồ án hiện có để cập nhật hoặc nộp lại sau khi cần chỉnh sửa. |
| `CAPSTONE_COUNCIL_ALREADY_ASSIGNED` | 409 | Người này đã ở trong hội đồng của vòng bảo vệ hiện tại. | Không phân công lại; gỡ ghế hiện tại trước nếu cần đổi người. |
| `CAPSTONE_COUNCIL_EMPTY` | 409 | Chưa có thành viên hội đồng nào cho vòng bảo vệ này. | Phân công ít nhất một giám khảo/giáo viên trước khi xếp lịch bảo vệ. |
| `CAPSTONE_DEFENSE_NOT_SCHEDULED` | 409 | Buổi bảo vệ chưa được xếp lịch nên chưa chấm được. | Chờ quản lý xếp lịch bảo vệ rồi mới nộp phiếu chấm. |
| `CERTIFICATE_NOT_ELIGIBLE` | 422 | Học viên chưa đủ điều kiện cấp chứng chỉ. | Đọc `details.missingConditions` (`completed_enrollment`/`passed_capstone`) cùng trạng thái ghi danh/đồ án hiện tại, hiện điều kiện còn thiếu thuộc phạm vi quản lý. |
| `CERTIFICATE_ALREADY_ISSUED` | 409 | Học viên đã có chứng chỉ còn hiệu lực cho khoá học này. | Đọc `details.certificateCode` của chứng chỉ hiện tại; thu hồi chứng chỉ đó trước nếu cần cấp lại. |
| `CERTIFICATE_REVOKED` | 422 | Chứng chỉ này đã bị thu hồi. | Thu hồi lần hai bị từ chối mã này; trang xác thực công khai vẫn trả 200 với trạng thái `revoked` tối thiểu, không lộ lý do nội bộ. |
| `VIDEO_SEEK_NOT_ALLOWED` | 422 | Bạn cần xem hết phần đã học trước khi tua tới đoạn này. | Đưa trình phát về mốc xem xa nhất máy chủ ghi nhận. |
| `FEEDBACK_ALREADY_SUBMITTED` | 409 | Bạn đã đánh giá buổi học này. | Hiện đánh giá đã gửi của mình. |
| `FEEDBACK_NOT_ATTENDED` | 422 | Chỉ học viên có mặt trong buổi học mới đánh giá được buổi này. | Hiện trạng thái điểm danh của chính học viên; liên hệ trung tâm nếu điểm danh chưa đúng. |

Tiến độ xem video, điểm tự động và trạng thái hoàn thành do máy chủ tính từ dữ liệu heartbeat/bài làm; client không tự khai hoàn thành. Nộp bài/làm bài đồng thời nhiều lần bị ràng buộc duy nhất chặn và trả mã 409 tương ứng, không tạo hai bản ghi hiệu lực.

## 8. Mã lỗi file và nội dung

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `FILE_TOO_LARGE` | 413 | Tệp vượt quá dung lượng cho phép. | Hiện giới hạn từ `details.maxSizeBytes`, chọn tệp nhỏ hơn/nén lại. |
| `FILE_TYPE_NOT_ALLOWED` | 415 | Định dạng tệp chưa được hỗ trợ. | Hiện định dạng cho phép; kiểm tra bằng nội dung thật ở máy chủ, không chỉ đuôi file. |
| `FILE_UPLOAD_INCOMPLETE` | 400 | Tải tệp lên chưa hoàn tất. Vui lòng thử lại. | Tải lại từ đầu hoặc tiếp tục theo cơ chế upload nếu hỗ trợ. |
| `FILE_SCAN_FAILED` | 422 | Tệp không đạt kiểm tra an toàn. Vui lòng chọn tệp khác. | Không cho tải xuống/chia sẻ tệp này. |
| `STORAGE_UNAVAILABLE` | 503 | Kho lưu trữ tạm thời chưa sẵn sàng. Vui lòng thử lại sau. | Giữ dữ liệu biểu mẫu, thử lại có giãn cách. |
| `DOWNLOAD_LINK_EXPIRED` | 410 | Liên kết tải xuống đã hết hạn. Vui lòng tải lại trang. | Xin URL ký mới sau khi máy chủ kiểm tra lại quyền. |
| `EXPORT_NOT_READY` | 409 | File xuất dữ liệu chưa sẵn sàng. | Chờ thông báo/trạng thái sẵn sàng, không tải file dở. |
| `EXPORT_EXPIRED` | 410 | File xuất dữ liệu đã hết hạn. Vui lòng xuất lại. | Tạo yêu cầu xuất mới trong đúng phạm vi quyền. |
| `GRADING_SUGGESTION_NOT_FOUND` | 404 | Không tìm thấy gợi ý chấm này. | Tải lại danh sách bài nộp; không phân biệt không tồn tại và ngoài phạm vi quyền. |
| `GRADING_SUGGESTION_NOT_DRAFT` | 409 | Gợi ý chấm này đã được duyệt hoặc từ chối rồi. | Tải lại để xem trạng thái mới nhất; muốn gợi ý khác thì tạo bản nháp mới. |
| `GRADING_SUGGESTION_STALE` | 409 | Học viên đã nộp lại bài mới nên bản nháp cũ không duyệt được nữa. | Tạo gợi ý mới cho bản nộp hiện tại rồi duyệt bản đó. |
| `VOICE_FEEDBACK_NOT_FOUND` | 404 | Không tìm thấy ghi âm nhận xét này, hoặc ghi âm đã hết thời hạn lưu trữ. | Tải lại danh sách nhận xét; không phân biệt không tồn tại, ngoài phạm vi quyền và đã hết hạn lưu trữ. |

URL tải file là URL ký hết hạn ngắn cấp sau kiểm tra quyền trên đối tượng gốc; có URL không đồng nghĩa có quyền vĩnh viễn. Tên file hiển thị phải được làm sạch khi tải xuống để không phá vỡ header/trình duyệt.

## 9. Mã lỗi hệ thống, giới hạn và tích hợp ngoài

| Mã lỗi | HTTP | Thông điệp tiếng Việt | Hướng xử lý client |
| --- | :---: | --- | --- |
| `RATE_LIMIT_EXCEEDED` | 429 | Bạn thao tác quá nhanh. Vui lòng thử lại sau ít phút. | Chờ `Retry-After`, vô hiệu nút gửi, không gửi dồn. |
| `INTERNAL_ERROR` | 500 | Hệ thống gặp sự cố. Vui lòng thử lại sau và cung cấp mã truy vết nếu cần hỗ trợ. | Hiện `requestId`; thử lại giới hạn với thao tác đọc/idempotent. |
| `SERVICE_UNAVAILABLE` | 503 | Hệ thống tạm thời chưa sẵn sàng. Vui lòng thử lại sau. | Thử lại có giãn cách; hiện trạng thái bảo trì nếu có. |
| `DATABASE_UNAVAILABLE` | 503 | Hệ thống tạm thời chưa sẵn sàng. Vui lòng thử lại sau. | Như `SERVICE_UNAVAILABLE`; không lộ chi tiết CSDL cho client. |
| `REQUEST_TIMEOUT` | 504 | Yêu cầu mất quá nhiều thời gian. Vui lòng kiểm tra lại trạng thái trước khi thử lại. | Với thao tác ghi/tiền: kiểm tra trạng thái bằng khóa chống trùng trước khi gửi lại. |
| `EXTERNAL_SERVICE_ERROR` | 502 | Dịch vụ liên kết tạm thời gặp sự cố. Vui lòng thử lại sau. | Thử lại có giãn cách; không lộ tên/chi tiết nhà cung cấp ngoài cần thiết. |
| `NOTIFICATION_SEND_FAILED` | 502 | Chưa gửi được thông báo. Hệ thống sẽ thử gửi lại. | Không gửi lại thủ công dồn dập; theo dõi nhật ký gửi. |
| `AI_REVIEW_UNAVAILABLE` | 503 | Trợ lý chấm AI tạm thời chưa sẵn sàng. Giảng viên vẫn có thể chấm thủ công. | Chuyển sang chấm thủ công, không chặn công bố điểm. |
| `MAINTENANCE_MODE` | 503 | Hệ thống đang bảo trì. Vui lòng quay lại sau. | Hiện thời gian dự kiến nếu máy chủ cung cấp. |
| `FEATURE_NOT_ENABLED` | 403 | Tính năng này chưa được mở cho trung tâm/tài khoản của bạn. | Ẩn tính năng sau khi tải lại cấu hình; không thử lại. |
| `PLAN_LIMIT_EXCEEDED` | 409 | Trung tâm đã chạm giới hạn của gói dịch vụ. | Hiển thị giới hạn/hiện tại từ `details` (`limit`, `current`, `resource`) và hướng nâng gói; tạo hàng loạt báo lỗi từng dòng với mã này. |

Giới hạn tần suất đếm ở máy chủ theo tài khoản/IP/thiết bị phù hợp và đếm nguyên tử; client đổi header/IP giả lập không được làm tăng hạn mức. Lỗi 5xx ghi log đầy đủ kèm `requestId` ở máy chủ nhưng phản hồi không chứa chi tiết nội bộ.

## 10. Ánh xạ lỗi CSDL và lỗi miền sang mã API

- Vi phạm ràng buộc duy nhất (email, mã học viên, cặp buổi–học viên điểm danh, cặp bài tập–học viên nộp bài, mã giao dịch webhook) ánh xạ sang mã 409 cụ thể ở trên, không trả tên ràng buộc SQL.
- Vi phạm khóa ngoại do đối tượng đích không tồn tại/ngoài phạm vi ánh xạ sang `*_NOT_FOUND` 404 tương ứng.
- Xung đột khóa lạc quan (`version`) ánh xạ `VERSION_CONFLICT` 409. Deadlock/timeout transaction đã thử lại nội bộ mà vẫn thất bại ánh xạ `INTERNAL_ERROR` hoặc `REQUEST_TIMEOUT` tùy ngữ cảnh, kèm `requestId`.
- Lỗi domain trong Rust (`errors.rs` từng module) phải có mã ổn định trong danh mục này trước khi endpoint phát hành; OpenAPI của endpoint liệt kê mã lỗi có thể trả.

## 11. Câu hỏi mở cần chủ dự án chốt

- Chính sách hoàn tiền, bảo lưu hết hạn và điều kiện `DEFERRAL_NOT_ALLOWED`/`REFUND_NOT_ALLOWED` chi tiết.
- Ngưỡng khóa tài khoản, giới hạn OTP, thời gian khóa sổ điểm danh/điểm và giới hạn dung lượng/định dạng từng loại file.
- Học viên/phụ huynh có được xem lý do chi tiết khi chứng chỉ bị thu hồi hoặc hóa đơn bị hủy không.
- Mức độ chi tiết của lỗi nhập hàng loạt: hiện SĐT/email trùng của dòng nhập cho người nhập trong phạm vi nào.

## Checklist khi thêm mã lỗi mới

- [ ] Mã tiếng Anh `SCREAMING_SNAKE_CASE`, chưa trùng và không đổi nghĩa mã cũ; thuật ngữ khớp [glossary.md](../01-product/glossary.md).
- [ ] HTTP status đúng ngữ nghĩa; thông điệp tiếng Việt đưa vào i18n client, không hard-code trong component.
- [ ] `details` không lộ dữ liệu ngoài phạm vi, secret hay chi tiết nội bộ; lỗi xác thực/phạm vi tuân nguyên tắc không lộ thông tin mục 1.
- [ ] Ghi rõ client có thử lại hay không, có cần tải lại trạng thái/khóa chống trùng không.
- [ ] OpenAPI endpoint, kiểm thử hợp đồng API và kiểm thử đồng thời (nếu liên quan tranh chấp trạng thái) cập nhật trong cùng PR.
