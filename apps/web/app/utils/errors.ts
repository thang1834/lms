import { ApiClientError } from '@lms/api-client';

/**
 * Vietnamese user-facing text for stable backend error codes
 * (docs/03-backend-data/api-error-codes.md). Unknown codes fall back to
 * a generic message; the raw code stays available for support reports.
 */
const MESSAGES: Record<string, string> = {
  NETWORK_ERROR: 'Không kết nối được tới máy chủ. Kiểm tra mạng rồi thử lại.',
  INVALID_CREDENTIALS: 'Email hoặc mật khẩu không đúng.',
  ACCOUNT_LOCKED: 'Tài khoản tạm khoá do đăng nhập sai nhiều lần. Thử lại sau ít phút.',
  ACCOUNT_INACTIVE: 'Tài khoản chưa được kích hoạt hoặc đã bị khoá. Liên hệ trung tâm để được hỗ trợ.',
  CENTER_LOCKED: 'Trung tâm đang tạm khoá. Liên hệ quản trị viên để biết thêm.',
  TWO_FACTOR_REQUIRED: 'Nhập mã xác thực hai lớp để tiếp tục.',
  TWO_FACTOR_INVALID: 'Mã xác thực không đúng hoặc đã hết hạn.',
  PASSWORD_CHANGE_REQUIRED: 'Bạn cần đổi mật khẩu trước khi tiếp tục.',
  CURRENT_PASSWORD_INCORRECT: 'Mật khẩu hiện tại không đúng.',
  ACTIVATION_CODE_INVALID: 'Mã kích hoạt không đúng, đã hết hạn hoặc đã được dùng.',
  OTP_INVALID: 'Mã xác thực không đúng hoặc đã hết hạn.',
  EMAIL_ALREADY_EXISTS: 'Email này đã được đăng ký.',
  INVALID_EMAIL_FORMAT: 'Email không đúng định dạng.',
  VALIDATION_FAILED: 'Dữ liệu chưa hợp lệ. Kiểm tra lại các trường đã nhập.',
  RATE_LIMIT_EXCEEDED: 'Thao tác quá nhanh. Chờ một lát rồi thử lại.',
  PERMISSION_DENIED: 'Bạn không có quyền thực hiện thao tác này.',
  AUTHENTICATION_REQUIRED: 'Phiên đăng nhập đã hết hạn. Đăng nhập lại để tiếp tục.',
  ACCESS_TOKEN_EXPIRED: 'Phiên đăng nhập đã hết hạn. Đăng nhập lại để tiếp tục.',
  PLAN_LIMIT_EXCEEDED: 'Đã chạm giới hạn của gói dịch vụ.',
  USER_NOT_FOUND: 'Không tìm thấy tài khoản trong trung tâm của bạn.',
  CENTER_NOT_FOUND: 'Không tìm thấy trung tâm.',
  CENTER_SLUG_ALREADY_EXISTS: 'Mã trung tâm (slug) này đã được dùng. Chọn slug khác.',
  SERVICE_PLAN_NOT_FOUND: 'Không tìm thấy gói dịch vụ.',
  SERVICE_PLAN_CODE_ALREADY_EXISTS: 'Mã gói dịch vụ này đã được dùng. Chọn mã khác.',
  CAMPUS_NOT_FOUND: 'Không tìm thấy cơ sở trong trung tâm của bạn.',
  ROOM_NOT_FOUND: 'Không tìm thấy phòng học trong trung tâm của bạn.',
  CAMPUS_CODE_ALREADY_EXISTS: 'Mã cơ sở này đã được sử dụng.',
  ROOM_CODE_ALREADY_EXISTS: 'Mã phòng này đã được sử dụng trong cơ sở.',
  CAMPUS_HAS_ROOMS: 'Cơ sở vẫn còn phòng học. Xoá hoặc chuyển các phòng trước.',
  SUBJECT_NOT_FOUND: 'Không tìm thấy môn học trong trung tâm của bạn.',
  COURSE_NOT_FOUND: 'Không tìm thấy khoá học trong trung tâm của bạn.',
  SUBJECT_CODE_ALREADY_EXISTS: 'Mã môn học này đã được sử dụng.',
  COURSE_CODE_ALREADY_EXISTS: 'Mã khoá học này đã được sử dụng.',
  SUBJECT_HAS_COURSES: 'Môn học vẫn còn khoá học. Xoá hoặc chuyển các khoá trước.',
  CLASS_NOT_FOUND: 'Không tìm thấy lớp học trong trung tâm của bạn.',
  SESSION_NOT_FOUND: 'Không tìm thấy buổi học trong trung tâm của bạn.',
  BROADCAST_NOT_FOUND: 'Không tìm thấy thông báo lớp học trong hộp thư của bạn.',
  TRANSFER_REQUEST_NOT_FOUND: 'Không tìm thấy đơn chuyển lớp/bảo lưu trong trung tâm của bạn.',
  MAKEUP_SESSION_NOT_FOUND: 'Không tìm thấy buổi học bù trong trung tâm của bạn.',
  INCIDENT_NOT_FOUND: 'Không tìm thấy sự cố buổi học trong trung tâm của bạn.',
  DIGEST_NOT_FOUND: 'Không tìm thấy báo cáo buổi học trong trung tâm của bạn.',
  DIGEST_NO_RECIPIENTS:
    'Chưa có phụ huynh nào liên kết với học viên của lớp nên báo cáo chưa gửi được. Liên kết tài khoản phụ huynh trước rồi công bố lại.',
  MATERIAL_NOT_FOUND: 'Không tìm thấy phiếu cấp phát học liệu trong trung tâm của bạn.',
  POLL_NOT_FOUND: 'Không tìm thấy bình chọn nhanh trong buổi học của bạn.',
  POLL_OPTION_NOT_FOUND: 'Lựa chọn bình chọn không còn hợp lệ. Tải lại bình chọn rồi chọn lại.',
  POLL_ALREADY_OPEN:
    'Buổi học đang có một bình chọn đang mở. Đóng bình chọn hiện tại trước khi tạo câu hỏi mới.',
  POLL_CLOSED: 'Bình chọn đã đóng hoặc đã hết thời gian, không nhận phiếu nữa.',
  WHITEBOARD_SCENE_TOO_LARGE:
    'Bảng trắng đã quá lớn để lưu (tối đa 1 MB nét vẽ). Xoá bớt nét cũ hoặc chia sang buổi khác rồi lưu lại.',
  VERSION_CONFLICT:
    'Bảng trắng vừa được người khác cập nhật. Bản mới nhất đã được tải lại, kiểm tra rồi vẽ tiếp.',
  SUBSTITUTE_REQUEST_NOT_FOUND:
    'Không tìm thấy yêu cầu dạy thay trong trung tâm của bạn. Tải lại danh sách chợ dạy thay.',
  SUBSTITUTE_REQUEST_ALREADY_EXISTS:
    'Buổi học này đã có một yêu cầu dạy thay đang mở hoặc đang chờ duyệt.',
  SUBSTITUTE_ALREADY_CLAIMED:
    'Yêu cầu dạy thay này đã được đồng nghiệp khác nhận trước. Tải lại chợ dạy thay để xem ca còn mở.',
  SUBSTITUTE_SCHEDULE_CONFLICT:
    'Bạn đã có buổi dạy hoặc trợ giảng trùng giờ với ca này nên không nhận dạy thay được.',
  TEACHER_NOT_FOUND: 'Không tìm thấy giáo viên trong trung tâm của bạn.',
  AVAILABILITY_SLOT_OVERLAP:
    'Các khung giờ rảnh/bận bị chồng lấn trong cùng một ngày. Điều chỉnh lại giờ bắt đầu/kết thúc rồi lưu lại.',
  PEDAGOGY_NOTE_NOT_FOUND:
    'Không tìm thấy ghi chú sư phạm này, hoặc bạn không còn phụ trách học viên đó. Tải lại sổ sư phạm.',
  EXERCISE_TEMPLATE_NOT_FOUND: 'Không tìm thấy bài tập mẫu này trong ngân hàng của bạn.',
  EXERCISE_TEMPLATE_TITLE_TAKEN:
    'Ngân hàng bài tập của bạn đã có mẫu trùng tiêu đề. Đổi tiêu đề khác rồi lưu lại.',
  BANK_QUESTION_NOT_FOUND:
    'Không tìm thấy câu hỏi này trong ngân hàng câu hỏi. Tải lại danh sách câu hỏi.',
  QUIZ_NOT_FOUND: 'Không tìm thấy bài kiểm tra này. Tải lại danh sách bài kiểm tra.',
  QUIZ_ATTEMPT_NOT_FOUND:
    'Không tìm thấy lượt làm bài này. Tải lại danh sách bài kiểm tra.',
  QUIZ_QUESTION_BANK_INSUFFICIENT:
    'Ngân hàng câu hỏi chưa đủ câu cho cấu trúc đề này. Bổ sung câu hỏi ở độ khó còn thiếu hoặc giảm số câu rồi thử lại.',
  EXAM_MATRIX_NOT_FOUND:
    'Không tìm thấy mẫu ma trận đề này. Tải lại danh sách mẫu ma trận.',
  EXAM_MATRIX_BANK_INSUFFICIENT:
    'Ngân hàng câu hỏi chưa đủ câu cho một số ô của ma trận. Xem danh sách ô thiếu bên dưới, bổ sung câu hỏi đúng chương/chủ đề và mức độ hoặc giảm số câu của ô rồi thử lại.',
  BANK_FOLDER_NOT_FOUND:
    'Không tìm thấy thư mục này. Tải lại cây thư mục rồi thử lại.',
  BANK_TAG_NOT_FOUND: 'Không tìm thấy nhãn này. Tải lại danh sách nhãn rồi thử lại.',
  BANK_SHARE_NOT_FOUND:
    'Không tìm thấy lượt chia sẻ này. Tải lại danh sách chia sẻ rồi thử lại.',
  BANK_FOLDER_NAME_TAKEN:
    'Đã có thư mục cùng cấp trùng tên. Đổi tên thư mục khác rồi lưu lại.',
  BANK_TAG_NAME_TAKEN: 'Đã có nhãn trùng tên. Dùng nhãn có sẵn hoặc đổi tên khác.',
  BANK_FOLDER_NOT_EMPTY:
    'Thư mục còn thư mục con hoặc mục đã xếp vào. Chuyển hết ra ngoài trước khi xoá.',
  BANK_FOLDER_CYCLE:
    'Không thể chuyển thư mục vào chính nó hoặc thư mục con của nó.',
  BANK_FOLDER_TOO_DEEP: 'Thư mục chỉ được lồng tối đa 5 cấp.',
  EXAM_MATRIX_ARCHIVED:
    'Mẫu ma trận này đã lưu trữ nên không sinh đề được. Kích hoạt lại mẫu hoặc chọn mẫu khác.',
  QUIZ_NOT_OPEN:
    'Bài kiểm tra chưa mở hoặc đã đóng. Kiểm tra thời gian mở bài rồi thử lại sau.',
  QUIZ_ATTEMPT_LIMIT_REACHED:
    'Bạn đã hết lượt làm bài kiểm tra này. Xem lại kết quả lượt đã làm nếu bài cho phép.',
  QUIZ_ATTEMPT_ALREADY_SUBMITTED:
    'Lượt làm bài này đã được nộp rồi. Tải lại để xem kết quả.',
  QUIZ_ATTEMPT_IN_PROGRESS:
    'Bạn đang có một bài kiểm tra khác đang làm dở. Nộp hoặc chờ hết giờ bài đó rồi mới bắt đầu bài mới.',
  QUIZ_ATTEMPT_EXPIRED:
    'Đã hết thời gian làm bài nên lượt này không nộp được nữa. Liên hệ giáo viên nếu cần làm lại.',
  QUIZ_ATTEMPT_PAUSED:
    'Lượt thi đang bị giám thị tạm dừng. Chờ giám thị cho làm tiếp rồi mới nộp bài.',
  QUIZ_ATTEMPT_ALREADY_PAUSED: 'Lượt thi này đang tạm dừng rồi. Tải lại bảng giám sát.',
  QUIZ_ATTEMPT_NOT_PAUSED: 'Lượt thi này không ở trạng thái tạm dừng. Tải lại bảng giám sát.',
  QUIZ_ATTEMPT_NOT_IN_PROGRESS:
    'Lượt thi này không còn đang diễn ra nên không thao tác được nữa. Tải lại bảng giám sát.',
  QUIZ_ATTEMPT_VOIDED:
    'Lượt thi này đã bị giám thị huỷ để cấp lượt mới. Bắt đầu lượt thi mới nếu bài vẫn mở.',
  EXAM_CLIENT_SESSION_NOT_FOUND:
    'Không tìm thấy phiên thi an toàn này. Tải lại danh sách phiên thi.',
  EXAM_CLIENT_SESSION_NOT_ACTIVE:
    'Phiên thi an toàn này đã kết thúc rồi. Bắt đầu phiên mới nếu cần thi tiếp.',
  EXAM_CLIENT_SESSION_EXPIRED:
    'Phiên thi an toàn đã hết hạn. Bắt đầu phiên mới rồi vào thi lại.',
  CAPSTONE_PROJECT_NOT_FOUND:
    'Không tìm thấy đồ án này trong phạm vi của bạn. Tải lại danh sách đồ án.',
  CAPSTONE_PROJECT_EXISTS:
    'Học viên đã có một đồ án trong lớp này. Mở đồ án hiện có để cập nhật.',
  CAPSTONE_COUNCIL_ALREADY_ASSIGNED:
    'Người này đã ở trong hội đồng của vòng bảo vệ hiện tại.',
  CAPSTONE_COUNCIL_EMPTY:
    'Chưa có thành viên hội đồng nào. Phân công ít nhất một giám khảo trước khi xếp lịch bảo vệ.',
  CAPSTONE_DEFENSE_NOT_SCHEDULED:
    'Buổi bảo vệ chưa được xếp lịch nên chưa chấm được. Chờ quản lý xếp lịch bảo vệ.',
  CAPSTONE_ALREADY_EVALUATED:
    'Bạn đã nộp phiếu chấm cho đồ án này ở vòng bảo vệ hiện tại.',
  CERTIFICATE_NOT_FOUND:
    'Không tìm thấy chứng chỉ với mã này. Kiểm tra lại mã chứng chỉ đã nhập.',
  CERTIFICATE_NOT_ELIGIBLE:
    'Học viên chưa đủ điều kiện cấp chứng chỉ: cần ghi danh lớp ở trạng thái hoàn thành hoặc đồ án tốt nghiệp đạt.',
  CERTIFICATE_ALREADY_ISSUED:
    'Học viên đã có một chứng chỉ còn hiệu lực cho khoá học này. Thu hồi chứng chỉ hiện tại trước nếu cần cấp lại.',
  CERTIFICATE_REVOKED: 'Chứng chỉ này đã bị thu hồi nên không còn hiệu lực.',
  DISCOUNT_NOT_FOUND:
    'Không tìm thấy mã giảm giá này trong trung tâm của bạn. Tải lại danh sách mã giảm giá.',
  DISCOUNT_CODE_ALREADY_EXISTS:
    'Mã này đã được dùng cho một mã giảm giá còn hiệu lực trong trung tâm. Chọn mã khác.',
  DISCOUNT_CODE_INVALID:
    'Mã giảm giá không hợp lệ hoặc đã hết hạn. Kiểm tra lại mã đã nhập hoặc bỏ mã khỏi đơn.',
  DISCOUNT_NOT_APPLICABLE:
    'Mã giảm giá không áp dụng cho khoá học hoặc giá trị đơn này. Kiểm tra điều kiện áp dụng của mã.',
  DISCOUNT_USAGE_LIMIT_REACHED:
    'Mã giảm giá đã hết lượt sử dụng. Bỏ mã khỏi đơn hoặc chọn mã khác.',
  DISCOUNT_ALREADY_APPLIED:
    'Đơn này đã được áp một mã giảm giá rồi. Tải lại đơn để kiểm tra, không áp mã lần hai.',
  COURSE_REQUIRES_PAYMENT:
    'Khoá học này có học phí. Hãy mua khoá học và thanh toán VietQR để ghi danh.',
  COURSE_IS_FREE:
    'Khoá học này miễn phí. Hãy bấm đăng ký học ngay thay vì thanh toán.',
  COURSE_ALREADY_ENROLLED:
    'Học viên đã có quyền học khoá này rồi. Không cần mua lại.',
  ORDER_NOT_FOUND:
    'Không tìm thấy đơn mua khoá học này trong phạm vi của bạn. Tải lại danh sách đơn.',
  REFUND_NOT_FOUND:
    'Không tìm thấy yêu cầu hoàn học phí này trong trung tâm của bạn. Tải lại danh sách hoàn học phí.',
  REFUND_ORDER_NOT_PAID:
    'Đơn này chưa thanh toán nên không thể hoàn học phí. Chỉ đơn đã thanh toán mới tạo được yêu cầu hoàn.',
  REFUND_ALREADY_EXISTS:
    'Đơn này đã có yêu cầu hoàn học phí chưa bị từ chối. Kiểm tra danh sách hoàn học phí trước khi tạo thêm.',
  REFUND_AMOUNT_ZERO:
    'Số tiền hoàn tính ra bằng 0 (đã học hết buổi, đơn 0 đồng hoặc phí hành chính ăn hết phần hoàn). Kiểm tra lại số buổi đã học và phí hành chính.',
  REFUND_SESSIONS_EXCEEDED:
    'Số buổi đã học vượt quá tổng số buổi của khoá học. Kiểm tra lại số buổi đã học.',
  REFUND_SELF_APPROVAL:
    'Người tạo yêu cầu không được tự duyệt, từ chối hay ghi nhận chi trả yêu cầu hoàn của chính mình. Cần người thứ hai xử lý.',
  REFUND_INVALID_TRANSITION:
    'Yêu cầu hoàn học phí không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái mới nhất.',
  INVOICE_NOT_FOUND:
    'Không tìm thấy hoá đơn học phí này trong phạm vi của bạn. Tải lại danh sách hoá đơn.',
  INVOICE_ORDER_ALREADY_INVOICED:
    'Đơn mua khoá học này đã có hoá đơn còn hiệu lực. Huỷ hoá đơn cũ (khi chưa thu) rồi mới phát hành lại được.',
  INVOICE_ALREADY_VOID: 'Hoá đơn này đã bị huỷ rồi. Tải lại danh sách hoá đơn.',
  INVOICE_VOID: 'Hoá đơn này đã bị huỷ nên không ghi nhận thu được nữa. Phát hành hoá đơn mới thay thế.',
  INVOICE_HAS_PAYMENTS:
    'Hoá đơn đã có khoản thu nên không huỷ được. Chỉ hoá đơn chưa thu đồng nào mới huỷ được.',
  INVOICE_PAYMENT_EXCEEDS_REMAINING:
    'Số tiền thu vượt quá số còn lại của kỳ trả góp. Thu tối đa bằng số còn lại của kỳ, phần thừa ghi sang kỳ khác.',
  PAYMENT_NOT_CONFIGURED:
    'Thanh toán trực tuyến chưa được cấu hình. Liên hệ trung tâm để được hỗ trợ ghi danh.',
  IDEMPOTENCY_KEY_CONFLICT:
    'Yêu cầu này trùng khoá chống gửi lặp của một đơn khác. Tải lại trang rồi thử lại.',
  PRACTICE_PACK_NOT_FOUND:
    'Không tìm thấy gói luyện thi này trong trung tâm của bạn, hoặc gói chưa mở bán. Tải lại danh sách gói.',
  PRACTICE_PACK_CODE_EXISTS:
    'Mã này đã được dùng cho một gói luyện thi còn hiệu lực trong trung tâm. Chọn mã khác.',
  PRACTICE_PACK_ORDER_NOT_FOUND:
    'Không tìm thấy đơn mua gói luyện thi này trong phạm vi của bạn. Tải lại danh sách đơn.',
  PRACTICE_PACK_REQUIRED:
    'Bài luyện này cần gói luyện thi. Hãy mua gói ở trang Gói luyện thi rồi bắt đầu lại.',
  PRACTICE_PACK_EXPIRED:
    'Gói luyện thi của bạn đã hết hạn. Kết quả đã làm vẫn xem được; mua gói mới để luyện tiếp.',
  PRACTICE_PACK_CREDITS_EXHAUSTED:
    'Gói luyện thi của bạn đã hết lượt. Kết quả đã làm vẫn xem được; mua thêm gói để luyện tiếp.',
  OFFLINE_PACKAGE_NOT_FOUND:
    'Không tìm thấy gói đề giấy/offline này trong phạm vi của bạn. Tải lại danh sách gói đề.',
  OFFLINE_VARIANT_NOT_FOUND:
    'Mã đề này không thuộc gói đề đang chọn. Chọn lại mã đề trong danh sách.',
  OFFLINE_PACKAGE_CODE_TAKEN:
    'Mã gói đề này đã được dùng trong trung tâm. Chọn mã khác.',
  OFFLINE_PACKAGE_REVOKED:
    'Gói đề này đã bị thu hồi nên không in, tải hay đồng bộ bài được nữa. Tạo gói đề mới nếu cần thi lại.',
  OFFLINE_PACKAGE_EXPIRED:
    'Gói đề đã hết hạn hiệu lực. Tạo gói đề mới cho ca thi tiếp theo.',
  OFFLINE_SUBMISSION_HASH_MISMATCH:
    'Mã băm bài nộp không khớp nội dung bài làm, bài có thể đã bị sửa sau khi nộp. Kiểm tra lại thiết bị phòng máy.',
  OFFLINE_SUBMISSION_CONFLICT:
    'Học viên này đã có một bài nộp khác được đồng bộ cho gói đề. Bài đầu tiên được giữ nguyên.',
  OFFLINE_STUDENT_NOT_ENROLLED:
    'Học viên không còn ghi danh hoạt động trong lớp của gói đề nên bài chưa được nhận.',
  DEVICE_NOT_FOUND:
    'Không tìm thấy thiết bị này trong phạm vi của bạn. Tải lại danh sách thiết bị.',
  DEVICE_REVOKED:
    'Thiết bị này đã bị thu hồi khỏi tài khoản. Kích hoạt lại thiết bị trong trang Thiết bị & phiên bản app nếu đây là máy của bạn.',
  APP_VERSION_TOO_OLD:
    'Phiên bản ứng dụng đã quá cũ và bị buộc cập nhật vì bản vá bảo mật. Cập nhật ứng dụng rồi đăng nhập lại.',
  CAPTCHA_REQUIRED:
    'Trung tâm yêu cầu giải CAPTCHA để tiếp tục. Trả lời câu hỏi xác minh rồi thử lại.',
  CAPTCHA_INVALID:
    'Đáp án CAPTCHA chưa đúng hoặc thử thách đã hết hạn. Lấy thử thách mới rồi trả lời lại.',
  EXAM_OTP_REQUIRED:
    'Kỳ thi quan trọng này cần xác minh OTP trước khi vào thi. Yêu cầu mã OTP, nhập mã rồi bắt đầu lại.',
  EXAM_OTP_INVALID:
    'Mã OTP vào thi chưa đúng hoặc đã hết hạn. Kiểm tra lại mã hoặc yêu cầu mã mới.',
  EXAM_OTP_RATE_LIMITED:
    'Bạn yêu cầu mã OTP quá nhanh. Đợi một phút rồi yêu cầu lại.',
  CONTRACT_TEMPLATE_NOT_FOUND:
    'Không tìm thấy mẫu hợp đồng này trong trung tâm của bạn, hoặc mẫu đã bị tắt. Tải lại danh sách mẫu hợp đồng.',
  CONTRACT_TEMPLATE_CODE_ALREADY_EXISTS:
    'Mã này đã được dùng cho một mẫu hợp đồng còn hiệu lực trong trung tâm. Chọn mã khác.',
  CONTRACT_NOT_FOUND:
    'Không tìm thấy hợp đồng này trong phạm vi của bạn. Tải lại danh sách hợp đồng.',
  CONTRACT_ALREADY_SIGNED:
    'Hợp đồng này đã được ký rồi. Tải lại để xem thông tin người ký và thời điểm ký.',
  CONTRACT_CONTENT_TAMPERED:
    'Nội dung hợp đồng không còn khớp mã băm SHA-256 đã lưu nên không thể ký. Liên hệ trung tâm để kiểm tra.',
  CONTRACT_CODE_ALREADY_EXISTS:
    'Chưa tạo được mã hợp đồng duy nhất. Bấm tạo lại để thử mã mới.',
  SALARY_GRADE_NOT_FOUND:
    'Không tìm thấy bậc lương này trong trung tâm của bạn, hoặc bậc đã bị tắt. Tải lại danh sách bậc lương.',
  SALARY_GRADE_CODE_ALREADY_EXISTS:
    'Mã này đã được dùng cho một bậc lương còn hiệu lực trong trung tâm. Chọn mã khác.',
  SALARY_GRADE_IN_USE:
    'Bậc lương này đang được gán cho giáo viên nên chưa xoá được. Gán bậc khác cho các giáo viên đó trước.',
  PAYROLL_NOT_FOUND:
    'Không tìm thấy bảng lương này trong phạm vi của bạn. Tải lại danh sách bảng lương.',
  PAYROLL_ALREADY_GENERATED:
    'Tháng này đã có bảng lương rồi. Xoá bản nháp hiện tại nếu muốn tổng hợp lại từ đầu.',
  NOTIFICATION_TEMPLATE_NOT_FOUND:
    'Không tìm thấy mẫu thông báo này trong trung tâm của bạn. Tải lại danh sách mẫu thông báo.',
  NOTIFICATION_TEMPLATE_CODE_ALREADY_EXISTS:
    'Mã này đã được dùng cho một mẫu thông báo còn hiệu lực trong trung tâm. Chọn mã khác.',
  NOTIFICATION_NOT_FOUND:
    'Không tìm thấy thông báo này trong hộp thư của bạn. Tải lại hộp thư thông báo.',
  NOTIFICATION_OUTBOX_NOT_FOUND:
    'Không tìm thấy lượt gửi này trong hàng đợi. Tải lại hàng đợi gửi thông báo.',
  NOTIFICATION_WS_TICKET_INVALID:
    'Kết nối thông báo thời gian thực đã hết hạn. Hệ thống sẽ tự kết nối lại; hộp thư vẫn cập nhật bình thường.',
  PAYROLL_SELF_APPROVAL:
    'Người tổng hợp bảng lương không tự duyệt hoặc tự chi trả được. Nhờ một quản lý khác duyệt.',
  GRADING_SUGGESTION_NOT_FOUND:
    'Không tìm thấy gợi ý chấm này trong phạm vi của bạn. Tải lại danh sách bài nộp.',
  GRADING_SUGGESTION_NOT_DRAFT:
    'Gợi ý chấm này đã được duyệt hoặc từ chối rồi. Tải lại để xem trạng thái mới nhất.',
  GRADING_SUGGESTION_STALE:
    'Học viên đã nộp lại bài mới nên bản nháp cũ không duyệt được nữa. Tạo gợi ý mới cho bản nộp hiện tại.',
  VOICE_FEEDBACK_NOT_FOUND:
    'Không tìm thấy ghi âm nhận xét này, hoặc ghi âm đã hết thời hạn lưu trữ. Tải lại danh sách nhận xét.',
  FILE_TOO_LARGE: 'Tệp ghi âm vượt quá dung lượng cho phép (tối đa 8 MB). Ghi âm lại ngắn hơn rồi gửi.',
  FILE_TYPE_NOT_ALLOWED:
    'Định dạng ghi âm chưa được hỗ trợ. Hãy ghi âm trực tiếp trên trình duyệt rồi gửi lại.',
  STORAGE_UNAVAILABLE:
    'Kho lưu trữ ghi âm tạm thời chưa sẵn sàng. Giữ nguyên bản ghi và thử gửi lại sau.',
  MATERIAL_ALREADY_ISSUED:
    'Học viên đã được chuẩn bị hoặc đã nhận học liệu này. Tải lại danh sách cấp phát để kiểm tra.',
  MAKEUP_SESSION_CONFLICT:
    'Lịch học bù bị trùng với lịch hiện có của học viên, giáo viên hoặc phòng. Tải lại lịch rồi chọn buổi khác.',
  CLASS_CODE_ALREADY_EXISTS: 'Mã lớp này đã được sử dụng.',
  CLASS_HAS_SESSIONS: 'Lớp vẫn còn buổi học. Xoá các buổi học trước.',
  CLASS_FULL: 'Lớp đã đủ sĩ số. Tải lại sĩ số hoặc chọn lớp khác.',
  ENROLLMENT_ALREADY_EXISTS: 'Học viên đã ghi danh lớp này.',
  ENROLLMENT_NOT_FOUND: 'Không tìm thấy ghi danh trong lớp này.',
  STUDENT_NOT_FOUND: 'Không tìm thấy học viên trong trung tâm của bạn.',
  STUDENT_PROFILE_NOTE_NOT_FOUND:
    'Không tìm thấy ghi chú hồ sơ này. Tải lại hồ sơ học viên rồi chọn lại.',
  CLASS_HAS_ENROLLMENTS: 'Lớp vẫn còn học viên đang ghi danh. Rút ghi danh trước khi xoá lớp.',
  INVALID_STATE_TRANSITION: 'Thao tác không phù hợp với trạng thái hiện tại.',
  BULK_IMPORT_PARTIAL_FAILURE: 'Một số dòng chưa được xử lý. Xem kết quả từng dòng bên dưới.',
  SESSION_CANCELLED: 'Buổi học đã bị huỷ, không thể điểm danh hay đánh giá.',
  SESSION_NOT_STARTED: 'Buổi học chưa bắt đầu, chưa thể đánh giá.',
  ATTENDANCE_STUDENT_NOT_ENROLLED:
    'Không còn ghi danh lớp của buổi học này. Tải lại rồi thử lại.',
  ATTENDANCE_QR_INVALID: 'Mã điểm danh không đúng. Kiểm tra lại mã rồi thử lại.',
  ATTENDANCE_QR_EXPIRED: 'Mã điểm danh đã hết hạn. Nhờ giáo viên mở mã mới rồi quét lại.',
  ATTENDANCE_QR_REVOKED:
    'Mã điểm danh này đã bị thay bằng mã mới. Quét mã mới nhất giáo viên đang hiển thị.',
  ATTENDANCE_ALREADY_RECORDED:
    'Điểm danh buổi này đã được ghi nhận rồi. Liên hệ giáo viên nếu cần sửa.',
  FEEDBACK_ALREADY_SUBMITTED: 'Bạn đã đánh giá buổi học này rồi.',
  FEEDBACK_NOT_ATTENDED: 'Chỉ học viên có mặt trong buổi học mới đánh giá được buổi này.',
  TEACHER_ALREADY_CHECKED_IN: 'Ca dạy này đã được check-in rồi. Tải lại bảng chấm công để xem giờ vào.',
  TEACHER_NOT_CHECKED_IN: 'Ca dạy này chưa check-in nên chưa check-out được.',
  TEACHER_ALREADY_CHECKED_OUT: 'Ca dạy này đã check-out rồi.',
  ASSIGNMENT_NOT_FOUND: 'Không tìm thấy bài tập trong lớp của bạn.',
  SUBMISSION_NOT_FOUND: 'Không tìm thấy bài nộp này.',
  ASSIGNMENT_DEADLINE_PASSED: 'Đã qua hạn nộp và bài tập này không nhận nộp muộn.',
  GRADE_OUT_OF_RANGE: 'Điểm vượt quá thang điểm của bài tập. Kiểm tra lại điểm nhập.',
  RUBRIC_NOT_FOUND: 'Bài tập này chưa có tiêu chí chấm (rubric).',
  RUBRIC_TOTAL_MISMATCH:
    'Tổng điểm tối đa các tiêu chí phải bằng thang điểm của bài tập. Kiểm tra lại từng tiêu chí.',
  RUBRIC_CRITERION_IN_USE:
    'Tiêu chí đã có điểm chấm nên không xoá được. Chấm lại bài để thay đổi điểm theo tiêu chí.',
  QUESTION_NOT_FOUND: 'Không tìm thấy câu hỏi trong lớp của bạn.',
  ANSWER_NOT_FOUND: 'Không tìm thấy câu trả lời này.',
  QUESTION_CLOSED: 'Câu hỏi đã đóng, không trả lời hay sửa được nữa. Liên hệ giáo viên nếu cần mở lại.',
  SNIPPET_NOT_FOUND: 'Không tìm thấy câu trả lời mẫu này. Tải lại kho câu trả lời mẫu.',
  SNIPPET_TITLE_ALREADY_EXISTS:
    'Đã có câu trả lời mẫu trùng tiêu đề trong trung tâm. Đổi tiêu đề khác rồi lưu lại.',
  LESSON_NOT_FOUND: 'Không tìm thấy bài giảng trong khoá học của bạn.',
  LESSON_LOCKED: 'Bài giảng chưa được mở. Hoàn thành bài trước để mở bài này.',
  VIDEO_SEEK_NOT_ALLOWED:
    'Bạn cần xem hết phần đã học trước khi tua tới đoạn này. Trình phát đã đưa về mốc xem xa nhất.',
  SESSION_CONFLICT:
    'Phòng học, giáo viên hoặc trợ giảng đã có lịch trùng khung giờ này. Xem danh sách buổi xung đột bên dưới.',
  TRASH_ITEM_NOT_FOUND:
    'Không tìm thấy bản ghi này trong thùng rác của trung tâm. Tải lại danh sách thùng rác.',
  TRASH_RESTORE_CONFLICT:
    'Đã có bản ghi đang dùng trùng mã/tên này. Đổi mã/tên bản ghi đang dùng hoặc xoá nó trước rồi khôi phục lại.',
  TRASH_PARENT_DELETED:
    'Bản ghi cha (cơ sở/môn/khoá/lớp/thư mục) vẫn đang bị xoá. Khôi phục bản ghi cha trước.',
  TRASH_PURGE_BLOCKED:
    'Còn bản ghi khác liên quan nên chưa xoá vĩnh viễn được. Xem chi tiết bên dưới để xử lý các bản ghi đó trước.',
  TRASH_CONFIRMATION_MISMATCH:
    'Mã/tên xác nhận chưa khớp. Gõ lại chính xác mã/tên bản ghi để xoá vĩnh viễn.',
  TEACHER_GROUP_NOT_FOUND:
    'Không tìm thấy nhóm giáo viên này trong trung tâm. Tải lại danh sách nhóm.',
  TEACHER_GROUP_NAME_ALREADY_EXISTS:
    'Đã có nhóm giáo viên trùng tên trong trung tâm. Đổi tên khác rồi lưu lại.',
  TEACHER_GROUP_MEMBER_ALREADY_EXISTS:
    'Giáo viên này đã là thành viên của nhóm rồi.',
  TEACHER_GROUP_MEMBER_NOT_FOUND:
    'Giáo viên này không còn là thành viên của nhóm. Tải lại danh sách thành viên.',
  TEACHER_GROUP_REQUEST_ALREADY_PENDING:
    'Đã có lời mời hoặc yêu cầu tham gia đang chờ xử lý cho giáo viên này trong nhóm.',
  TEACHER_GROUP_REQUEST_NOT_FOUND:
    'Không tìm thấy lời mời/yêu cầu tham gia này. Tải lại danh sách.',
  TEACHER_GROUP_REQUEST_NOT_PENDING:
    'Lời mời/yêu cầu này đã được xử lý rồi. Tải lại danh sách để xem trạng thái mới nhất.',
  TEACHER_GROUP_LAST_OWNER:
    'Đây là chủ nhóm duy nhất nên chưa rời nhóm/hạ quyền được. Nâng một thành viên khác lên chủ nhóm trước.',
  SHARED_CLASS_NOT_FOUND:
    'Không tìm thấy lớp này, hoặc lớp chưa được chia sẻ với bạn. Tải lại danh sách lớp dùng chung.',
  SHARED_CLASS_TEACHER_NOT_FOUND:
    'Giáo viên này không còn quyền trong lớp. Tải lại danh sách giáo viên dùng chung.',
  SHARED_CLASS_MAIN_TEACHER:
    'Giáo viên chính của lớp đã có toàn quyền trong lớp, không cần cấp thêm quyền dùng chung.',
  BACKUP_RUN_NOT_FOUND:
    'Không tìm thấy lần sao lưu này. Tải lại danh sách sao lưu rồi chọn lại.',
  DATA_EXCHANGE_DATASET_NOT_FOUND:
    'Không tìm thấy bộ dữ liệu này. Tải lại danh sách bộ dữ liệu.',
  DATA_EXCHANGE_DATASET_NOT_IMPORTABLE:
    'Bộ dữ liệu này chỉ xuất được, không nhập được.',
  EQUIPMENT_NOT_FOUND:
    'Không tìm thấy thiết bị này. Tải lại danh sách thiết bị rồi thử lại.',
  EQUIPMENT_CODE_ALREADY_EXISTS:
    'Mã thiết bị đã được dùng trong trung tâm. Đổi mã khác rồi lưu lại.',
  EQUIPMENT_ON_LOAN:
    'Thiết bị đang được mượn. Ghi nhận trả thiết bị trước khi sửa trạng thái hoặc xoá.',
  EQUIPMENT_NOT_AVAILABLE:
    'Chỉ thiết bị đang sẵn sàng mới cho mượn được. Kiểm tra trạng thái thiết bị.',
  LOAN_NOT_FOUND:
    'Không tìm thấy lượt mượn này. Tải lại danh sách mượn rồi thử lại.',
  EQUIPMENT_LOAN_ALREADY_RETURNED:
    'Lượt mượn này đã được ghi nhận trả rồi. Tải lại danh sách mượn.',
  GRADE_APPEAL_NOT_FOUND:
    'Không tìm thấy yêu cầu phúc khảo này. Tải lại danh sách phúc khảo rồi thử lại.',
  GRADE_APPEAL_TARGET_NOT_FOUND:
    'Không tìm thấy điểm cần phúc khảo. Chỉ phúc khảo được điểm của chính mình.',
  GRADE_APPEAL_NOT_PUBLISHED:
    'Điểm này chưa được công bố nên chưa phúc khảo được.',
  GRADE_APPEAL_WINDOW_CLOSED:
    'Đã hết hạn phúc khảo cho điểm này (14 ngày sau khi công bố).',
  GRADE_APPEAL_ALREADY_OPEN:
    'Đã có một yêu cầu phúc khảo đang mở cho điểm này.',
  GRADE_APPEAL_INVALID_TRANSITION:
    'Yêu cầu phúc khảo này đã được xử lý hoặc đã rút, không thao tác tiếp được.',
  GRADE_APPEAL_SELF_REVIEW:
    'Bạn không thể tự xét yêu cầu phúc khảo của chính mình.',
  GRADE_APPEAL_TARGET_CHANGED:
    'Bài/điểm đã thay đổi từ khi gửi phúc khảo. Tải lại danh sách rồi kiểm tra.',
  TEACHER_MATCHING_COMPETENCY_NOT_FOUND:
    'Không tìm thấy hồ sơ năng lực này. Tải lại danh sách hồ sơ rồi thử lại.',
  TEACHER_MATCHING_COMPETENCY_ALREADY_EXISTS:
    'Giáo viên này đã có hồ sơ năng lực cho môn học đã chọn. Sửa hồ sơ có sẵn thay vì tạo mới.',
  TEACHER_MATCHING_CANDIDATE_NOT_FOUND:
    'Không tìm thấy giáo viên/trợ giảng này trong trung tâm. Tải lại danh sách ứng viên rồi thử lại.',
  TEACHER_MATCHING_CLASS_NOT_MATCHABLE:
    'Chỉ ghép giáo viên cho lớp đang lên kế hoạch hoặc đang diễn ra.',
  TEACHER_MATCHING_ALREADY_ASSIGNED:
    'Giáo viên này đã được phân công vào lớp ở vai trò đã chọn rồi.',
  TEACHER_MATCHING_CONFLICT:
    'Giáo viên này trùng lịch buổi học với lớp hoặc đã giữ vai trò còn lại trong lớp. Chọn ứng viên khác.',
  TEACHER_MATCHING_ON_LEAVE:
    'Giáo viên này đang có đơn nghỉ phép đã duyệt trùng thời gian buổi học của lớp. Chọn ứng viên khác.',
  TEACHER_MATCHING_ASSIGNMENT_NOT_FOUND:
    'Không tìm thấy lần phân công này. Tải lại lịch sử phân công rồi thử lại.',
  DATA_MIGRATION_BATCH_NOT_FOUND:
    'Không tìm thấy đợt di trú này. Tải lại danh sách đợt di trú rồi thử lại.',
  DATA_MIGRATION_CODE_ALREADY_EXISTS:
    'Mã đợt di trú đã được dùng trong trung tâm. Đổi mã khác rồi lưu lại.',
  DATA_MIGRATION_INVALID_TRANSITION:
    'Đợt di trú không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại.',
  DATA_MIGRATION_BATCH_LOCKED:
    'Đợt di trú đã chốt/quay lui/huỷ nên không sửa được nữa.',
  DATA_MIGRATION_NO_RECONCILIATION_LINES:
    'Chưa có dòng đối chiếu nào. Ghi số lượng nguồn–đích của ít nhất một bộ dữ liệu trước khi chốt đợt.',
  DATA_MIGRATION_HAS_UNRESOLVED_DISCREPANCIES:
    'Đợt di trú còn chênh lệch chưa xử lý. Đối chiếu lại hoặc chấp nhận chênh lệch kèm giải thích trước khi chốt.',
  DATA_MIGRATION_SELF_SIGN_OFF:
    'Người tạo đợt không tự chốt đợt được. Nhờ quản trị viên khác chốt (nguyên tắc bốn mắt).',
  DATA_MIGRATION_LINE_NOT_FOUND:
    'Không tìm thấy dòng đối chiếu này. Tải lại bảng đối chiếu rồi thử lại.',
  RELEASE_NOT_FOUND:
    'Không tìm thấy bản phát hành này. Tải lại danh sách bản phát hành rồi thử lại.',
  RELEASE_CODE_ALREADY_EXISTS:
    'Mã bản phát hành đã được dùng trong trung tâm. Đổi mã khác rồi lưu lại.',
  RELEASE_INVALID_TRANSITION:
    'Bản phát hành không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại.',
  RELEASE_LOCKED:
    'Bản phát hành đã phê duyệt/đã phát hành/đã quay lui/đã huỷ nên không sửa được nữa.',
  RELEASE_NO_GATE_CHECKS:
    'Chưa có kiểm tra cổng nào. Ghi ít nhất một kiểm tra trước phát hành trước khi phê duyệt.',
  RELEASE_GATE_CHECKS_BLOCKING:
    'Còn kiểm tra cổng đang chờ hoặc không đạt. Xử lý hết hoặc miễn trừ kèm giải thích trước khi phê duyệt.',
  RELEASE_ROLLBACK_PLAN_REQUIRED:
    'Chưa có kế hoạch quay lui. Viết kế hoạch quay lui trước khi phê duyệt.',
  RELEASE_SELF_APPROVAL:
    'Người tạo bản phát hành không tự phê duyệt được. Nhờ quản trị viên khác phê duyệt (nguyên tắc bốn mắt).',
  RELEASE_SELF_ROLLBACK:
    'Người đã ghi nhận phát hành không tự ghi nhận quay lui được. Nhờ quản trị viên khác ghi nhận (nguyên tắc bốn mắt).',
  RELEASE_CHECK_NOT_FOUND:
    'Không tìm thấy kiểm tra cổng này. Tải lại bảng kiểm tra rồi thử lại.',
  APPOINTMENT_NOT_FOUND:
    'Không tìm thấy lịch hẹn này. Tải lại danh sách lịch hẹn rồi thử lại.',
  APPOINTMENT_STAFF_CONFLICT:
    'Nhân viên phụ trách đã có lịch hẹn khác trùng giờ. Đổi giờ hoặc đổi người phụ trách rồi lưu lại.',
  APPOINTMENT_INVALID_TRANSITION:
    'Lịch hẹn không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại.',
  APPOINTMENT_LOCKED:
    'Lịch hẹn đã hoàn thành/không đến/đã huỷ nên không sửa được nữa. Tạo lịch hẹn mới nếu cần.',
  PORTFOLIO_ENTRY_NOT_FOUND:
    'Không tìm thấy mục hồ sơ năng lực này. Tải lại danh sách hồ sơ năng lực rồi thử lại.',
  PORTFOLIO_ENTRY_INVALID_TRANSITION:
    'Mục hồ sơ năng lực không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại.',
  PORTFOLIO_ENTRY_LOCKED:
    'Mục hồ sơ năng lực đã lưu trữ nên không sửa được nữa. Tạo mục mới nếu cần cập nhật.',
  PORTFOLIO_ENDORSEMENT_NOT_FOUND:
    'Không tìm thấy xác nhận năng lực này. Tải lại mục hồ sơ rồi thử lại.',
  PORTFOLIO_ENDORSEMENT_ALREADY_EXISTS:
    'Bạn đã xác nhận mục hồ sơ năng lực này rồi. Thu hồi xác nhận cũ nếu muốn xác nhận lại.',
  PORTFOLIO_ENDORSEMENT_SELF:
    'Bạn không thể tự xác nhận mục hồ sơ năng lực của chính mình.',
  FORECAST_RUN_NOT_FOUND:
    'Không tìm thấy lần dự báo này. Tải lại danh sách dự báo vận hành rồi thử lại.',
  FORECAST_RUN_INVALID_TRANSITION:
    'Lần dự báo không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại.',
  FORECAST_INSUFFICIENT_HISTORY:
    'Chưa đủ 3 tháng dữ liệu đã quan sát để dự báo chỉ số này. Chọn chỉ số khác hoặc chờ thêm dữ liệu rồi chạy lại.',
  FEATURE_FLAG_NOT_FOUND:
    'Không tìm thấy cờ tính năng này. Tải lại danh sách cờ tính năng rồi thử lại.',
  FEATURE_FLAG_KEY_ALREADY_EXISTS:
    'Đã có cờ tính năng đang dùng khoá này trong trung tâm. Chọn khoá khác hoặc xoá cờ cũ đã lưu trữ/nháp trước.',
  FEATURE_FLAG_INVALID_TRANSITION:
    'Cờ tính năng không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại (cờ đang bật cần tạm dừng trước khi lưu trữ/xoá).',
  STATUS_INCIDENT_NOT_FOUND:
    'Không tìm thấy sự cố trạng thái này. Tải lại danh sách sự cố rồi thử lại.',
  STATUS_INCIDENT_INVALID_TRANSITION:
    'Sự cố đã được xử lý xong nên không đổi trạng thái nữa. Mở sự cố mới nếu vấn đề tái diễn.',
  PRINT_BATCH_NOT_FOUND:
    'Không tìm thấy lô in này. Tải lại danh sách in ấn hàng loạt rồi thử lại.',
  PRINT_BATCH_INVALID_TRANSITION:
    'Lô in không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại (lô đang chờ/đang in cần huỷ hoặc in xong trước khi xoá).',
  PRINT_ITEM_NOT_FOUND:
    'Không tìm thấy mục in này trong lô. Tải lại chi tiết lô in rồi thử lại.',
  TRANSPORT_ROUTE_NOT_FOUND:
    'Không tìm thấy tuyến xe này. Tải lại danh sách xe đưa đón rồi thử lại.',
  TRANSPORT_ROUTE_INVALID_TRANSITION:
    'Tuyến xe không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại (tuyến đang chạy cần tạm dừng trước khi lưu trữ/xoá, ghi kết quả học sinh chỉ khi tuyến đang chạy).',
  TRANSPORT_PASSENGER_NOT_FOUND:
    'Không tìm thấy học sinh này trong tuyến xe. Tải lại chi tiết tuyến rồi thử lại.',
  TRANSPORT_PASSENGER_ALREADY_REGISTERED:
    'Học sinh đã có chỗ trên tuyến xe này. Kiểm tra lại danh sách học sinh của tuyến.',
  TRANSPORT_ROUTE_FULL:
    'Tuyến xe đã đủ số chỗ của xe. Tăng sức chứa, chuyển học sinh sang tuyến khác hoặc huỷ chỗ không dùng trước khi thêm.',
  BOARDING_RECORD_NOT_FOUND:
    'Không tìm thấy bản ghi bán trú này. Tải lại danh sách bán trú rồi thử lại.',
  BOARDING_RECORD_ALREADY_EXISTS:
    'Học sinh đã có bản ghi bán trú trong ngày này. Kiểm tra lại danh sách bán trú của ngày.',
  BOARDING_RECORD_INVALID_TRANSITION:
    'Bản ghi bán trú không chuyển được sang trạng thái này. Học sinh cần điểm danh có mặt trước khi kết thúc, ngày đã có mặt/hoàn thành/vắng/huỷ không đổi nữa.',
  MEDICAL_RECORD_NOT_FOUND:
    'Không tìm thấy hồ sơ y tế này. Tải lại danh sách y tế rồi thử lại.',
  MEDICAL_RECORD_INVALID_TRANSITION:
    'Hồ sơ y tế đã xử lý xong nên không đổi trạng thái nữa. Mở hồ sơ mới nếu vấn đề tái diễn.',
  LANDING_PAGE_NOT_FOUND:
    'Không tìm thấy trang đích này. Tải lại danh sách trang đích rồi thử lại (trang chưa xuất bản cũng trả lỗi này ở đường dẫn công khai).',
  LANDING_PAGE_SLUG_ALREADY_EXISTS:
    'Đã có trang đích đang dùng đường dẫn (slug) này trong trung tâm. Chọn slug khác hoặc xoá trang nháp/đã lưu trữ đang giữ slug trước.',
  LANDING_PAGE_INVALID_TRANSITION:
    'Trang đích không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại (trang đang xuất bản cần tạm dừng trước khi lưu trữ/xoá).',
  FORM_SUBMISSION_NOT_FOUND:
    'Không tìm thấy lượt gửi biểu mẫu này. Tải lại danh sách lượt gửi rồi thử lại.',
  FORM_SUBMISSION_INVALID_TRANSITION:
    'Lượt gửi không chuyển được sang trạng thái này. Lượt đã chuyển đổi/từ chối là trạng thái cuối; lượt mới cần liên hệ trước khi chuyển đổi.',
  ALUMNI_NOT_FOUND:
    'Không tìm thấy hồ sơ cựu học viên này. Tải lại danh sách cựu học viên rồi thử lại.',
  ALUMNI_ALREADY_EXISTS:
    'Đã có hồ sơ cựu học viên dùng email hoặc tài khoản học viên này. Kiểm tra lại danh sách trước khi tạo mới.',
  ALUMNI_INVALID_TRANSITION:
    'Chỉ xoá được hồ sơ cựu học viên không còn hoạt động hoặc đã từ chối liên hệ. Đổi trạng thái trước rồi xoá lại.',
  JOB_POSTING_NOT_FOUND:
    'Không tìm thấy tin tuyển dụng này. Tải lại danh sách việc làm rồi thử lại.',
  JOB_POSTING_INVALID_TRANSITION:
    'Tin tuyển dụng không ở trạng thái cho phép thao tác này. Tải lại danh sách để xem trạng thái hiện tại.',
  JOB_POSTING_LOCKED:
    'Tin tuyển dụng đã đóng nên không sửa được nữa. Tạo tin mới nếu cần đăng lại.',
  JOB_APPLICATION_NOT_FOUND:
    'Không tìm thấy hồ sơ ứng tuyển này. Tải lại danh sách ứng tuyển rồi thử lại.',
  JOB_APPLICATION_ALREADY_EXISTS:
    'Đã có hồ sơ ứng tuyển cho tin này rồi. Xem trạng thái trong danh sách ứng tuyển của bạn.',
  JOB_APPLICATION_INVALID_TRANSITION:
    'Hồ sơ ứng tuyển không chuyển được sang trạng thái này. Tải lại danh sách để xem trạng thái hiện tại.',
  JOB_APPLICATION_DEADLINE_PASSED:
    'Tin tuyển dụng này đã qua hạn ứng tuyển. Chọn tin còn hạn khác để ứng tuyển.',
  MEETING_NOT_FOUND:
    'Không tìm thấy liên kết họp của buổi này. Tải lại danh sách rồi thử lại.',
  MEETING_JOIN_URL_INVALID:
    'Liên kết tham gia phải là https của đúng nền tảng đã chọn (Zoom/Meet/Teams).',
  OFFLINE_SYNC_BATCH_NOT_FOUND:
    'Không tìm thấy lô đồng bộ ngoại tuyến này. Tải lại danh sách rồi thử lại.',
  OFFLINE_SYNC_BATCH_CONFLICT:
    'Mã lô đồng bộ này đã được đăng ký với nội dung khác. Tạo mã lô mới rồi đồng bộ lại.',
  OFFLINE_SYNC_BATCH_INVALID_OUTCOME:
    'Số lượng kết quả đồng bộ không khớp với lô này. Kiểm tra lại số mục đã áp dụng/thất bại rồi báo lại.',
  OFFLINE_SYNC_DISABLED:
    'Đồng bộ ngoại tuyến đang bị tắt cho trung tâm hoặc tài khoản của bạn. Liên hệ quản trị trung tâm nếu cần bật lại.',
  API_KEY_NOT_FOUND:
    'Không tìm thấy khoá API này. Tải lại danh sách rồi thử lại.',
  API_KEY_INVALID_TRANSITION:
    'Khoá API này không đổi trạng thái như vậy được (đã thu hồi hoặc đã hết hạn). Tải lại danh sách rồi thử lại.',
  API_KEY_INVALID:
    'Khoá API không hợp lệ, đã bị thu hồi hoặc đã hết hạn. Kiểm tra lại khoá rồi thử lại.',
  API_KEY_SCOPE_DENIED:
    'Khoá API không có phạm vi quyền cho thao tác này. Cấp khoá mới với phạm vi phù hợp.',
  WEBHOOK_ENDPOINT_NOT_FOUND:
    'Không tìm thấy điểm cuối webhook này. Tải lại danh sách rồi thử lại.',
  WEBHOOK_ENDPOINT_INVALID_TRANSITION:
    'Điểm cuối webhook này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  WEBHOOK_ENDPOINT_DISABLED:
    'Điểm cuối webhook đang tạm dừng. Tiếp tục điểm cuối trước khi xếp hàng gửi.',
  WEBHOOK_EVENT_NOT_SUBSCRIBED:
    'Điểm cuối webhook chưa đăng ký sự kiện này. Chọn sự kiện đã đăng ký hoặc đăng ký thêm.',
  WEBHOOK_DELIVERY_NOT_FOUND:
    'Không tìm thấy lượt gửi webhook này. Tải lại danh sách rồi thử lại.',
  WEBHOOK_DELIVERY_INVALID_TRANSITION:
    'Lượt gửi webhook này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  LOYALTY_PROGRAM_DISABLED:
    'Chương trình giới thiệu/điểm thưởng đang bị tắt cho trung tâm. Bật lại trong cài đặt chương trình trước khi thao tác.',
  REFERRAL_CODE_NOT_FOUND:
    'Không tìm thấy mã giới thiệu này. Tải lại danh sách rồi thử lại.',
  REFERRAL_CODE_ALREADY_EXISTS:
    'Mã giới thiệu này đã được cấp trong trung tâm. Chọn mã khác rồi thử lại.',
  REFERRAL_CODE_INVALID_TRANSITION:
    'Mã giới thiệu này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  REFERRAL_CODE_DISABLED:
    'Mã giới thiệu đang tạm dừng, đã thu hồi, hết hạn hoặc hết lượt dùng. Kiểm tra lại mã rồi thử lại.',
  REFERRAL_NOT_FOUND:
    'Không tìm thấy lượt giới thiệu này. Tải lại danh sách rồi thử lại.',
  REFERRAL_ALREADY_EXISTS:
    'Thành viên này đã có một lượt giới thiệu đang hiệu lực trong trung tâm.',
  REFERRAL_SELF_REFERRAL:
    'Thành viên không thể tự giới thiệu chính mình. Kiểm tra lại người được giới thiệu.',
  REFERRAL_MONTHLY_CAP_REACHED:
    'Mã giới thiệu đã đạt trần lượt giới thiệu trong tháng. Thử lại vào tháng sau hoặc nâng trần trong cài đặt.',
  REFERRAL_INVALID_TRANSITION:
    'Lượt giới thiệu này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  POINTS_INSUFFICIENT_BALANCE:
    'Số dư điểm không đủ cho thao tác này (kể cả phần đang chờ đổi). Kiểm tra lại số dư rồi thử lại.',
  POINT_REDEMPTION_NOT_FOUND:
    'Không tìm thấy yêu cầu đổi điểm này. Tải lại danh sách rồi thử lại.',
  POINT_REDEMPTION_INVALID_TRANSITION:
    'Yêu cầu đổi điểm này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  BRAND_NOT_FOUND:
    'Không tìm thấy thương hiệu này. Tải lại danh sách rồi thử lại.',
  BRAND_SLUG_ALREADY_EXISTS:
    'Slug thương hiệu này đã được dùng trong trung tâm. Chọn slug khác rồi thử lại.',
  BRAND_INVALID_TRANSITION:
    'Thương hiệu này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  BRAND_IS_DEFAULT:
    'Thương hiệu mặc định không thể lưu trữ hoặc xoá. Đặt thương hiệu khác làm mặc định trước.',
  BRAND_DOMAIN_NOT_FOUND:
    'Không tìm thấy tên miền thương hiệu này. Tải lại danh sách rồi thử lại.',
  BRAND_HOSTNAME_ALREADY_EXISTS:
    'Tên miền này đã được đăng ký trên hệ thống. Kiểm tra lại tên miền rồi thử lại.',
  BRAND_DOMAIN_INVALID_TRANSITION:
    'Tên miền này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  BRAND_TEMPLATE_NOT_FOUND:
    'Không tìm thấy mẫu nội dung này. Tải lại danh sách rồi thử lại.',
  BRAND_TEMPLATE_INVALID_TRANSITION:
    'Mẫu nội dung này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  BRAND_TEMPLATE_UNKNOWN_PLACEHOLDER:
    'Mẫu nội dung dùng biến ngoài danh sách cho phép. Kiểm tra lại các biến dạng {{...}} rồi thử lại.',
  BRAND_NOT_RESOLVED:
    'Chưa có thương hiệu đang hoạt động nào khớp tên miền này.',
  SCHEDULE_PLAN_NOT_FOUND:
    'Không tìm thấy phương án xếp lịch này. Tải lại danh sách rồi thử lại.',
  SCHEDULE_DEMAND_NOT_FOUND:
    'Không tìm thấy nhu cầu xếp lịch này. Tải lại danh sách rồi thử lại.',
  SCHEDULE_PLAN_INVALID_TRANSITION:
    'Phương án xếp lịch này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  SCHEDULE_PLAN_LOCKED:
    'Phương án đã duyệt/áp dụng nên không sửa thêm được. Lưu trữ phương án này và tạo phương án mới.',
  SCHEDULE_PLAN_NO_DEMANDS:
    'Phương án chưa có nhu cầu nào. Thêm ít nhất một nhu cầu lớp học rồi giải lại.',
  SCHEDULE_PLAN_NO_ROOMS:
    'Trung tâm chưa có phòng đang hoạt động để xếp lịch. Thêm/kích hoạt phòng trước.',
  SCHEDULE_TEACHER_NOT_FOUND:
    'Giáo viên liên kết không thuộc trung tâm hoặc chưa hoạt động. Kiểm tra lại mã giáo viên.',
  SHARING_EVENT_NOT_FOUND:
    'Không tìm thấy vụ việc chia sẻ tài khoản này. Tải lại danh sách rồi thử lại.',
  SHARING_EVENT_INVALID_TRANSITION:
    'Vụ việc này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  ENFORCEMENT_ACTION_NOT_FOUND:
    'Không tìm thấy biện pháp xử lý này. Tải lại danh sách rồi thử lại.',
  ENFORCEMENT_ACTION_INVALID_TRANSITION:
    'Biện pháp xử lý này không đổi trạng thái như vậy được. Tải lại danh sách rồi thử lại.',
  SHARING_MEMBER_NOT_FOUND:
    'Tài khoản liên kết không thuộc trung tâm này. Kiểm tra lại mã tài khoản.',
  ACCOUNT_PROTECTION_DISABLED:
    'Chống chia sẻ tài khoản đang tắt cho trung tâm. Bật lại trong cài đặt chính sách trước.',
  CAMPUS_MAP_POINT_NOT_FOUND:
    'Không tìm thấy điểm bản đồ này. Tải lại danh sách rồi thử lại.',
  CAMPUS_ROUTE_NOT_FOUND:
    'Chưa có tuyến chỉ đường đã xuất bản giữa hai điểm này, hoặc tuyến không tồn tại.',
  CAMPUS_MAP_INVALID_TRANSITION:
    'Điểm/tuyến này không đổi trạng thái như vậy được. Điểm/tuyến đã xuất bản phải lưu trữ trước khi xoá.',
  CAMPUS_MAP_CAMPUS_NOT_FOUND:
    'Cơ sở liên kết không thuộc trung tâm này. Chọn lại cơ sở.',
  CAMPUS_MAP_ROOM_NOT_FOUND:
    'Phòng liên kết không thuộc trung tâm này. Kiểm tra lại mã phòng.',
  CAMPUS_MAP_ROOM_MISMATCH:
    'Phòng liên kết thuộc cơ sở khác. Chọn phòng của đúng cơ sở.',
  CAMPUS_MAP_CODE_ALREADY_EXISTS:
    'Mã điểm này đã được dùng trong trung tâm. Chọn mã khác.',
  CAMPUS_MAP_NO_LOCATION:
    'Điểm này chưa có liên kết ngoài, toạ độ hay địa chỉ để mở bản đồ.',
  OBSERVABILITY_METRIC_NOT_FOUND:
    'Không tìm thấy chỉ số quan trắc này. Tải lại danh sách rồi thử lại.',
  OBSERVABILITY_INCIDENT_NOT_FOUND:
    'Không tìm thấy sự cố cảnh báo này. Tải lại danh sách rồi thử lại.',
  OBSERVABILITY_INVALID_TRANSITION:
    'Chỉ số/sự cố này không đổi trạng thái như vậy được. Chỉ số phải tắt và không còn sự cố đang mở mới xoá được.',
  OBSERVABILITY_SLUG_ALREADY_EXISTS:
    'Mã chỉ số này đã được dùng trong trung tâm. Chọn mã khác.',
  OBSERVABILITY_METRIC_DISABLED:
    'Chỉ số đang tắt nên không ghi mẫu được. Bật chỉ số trước.',
  PERFORMANCE_SCENARIO_NOT_FOUND:
    'Không tìm thấy kịch bản kiểm thử tải này. Tải lại danh sách rồi thử lại.',
  PERFORMANCE_RUN_NOT_FOUND:
    'Không tìm thấy lượt chạy kiểm thử này. Tải lại danh sách rồi thử lại.',
  PERFORMANCE_INVALID_TRANSITION:
    'Kịch bản/lượt chạy này không đổi trạng thái như vậy được. Kịch bản phải tắt mới xoá được; chỉ lượt đạt mới làm mốc so sánh được.',
  PERFORMANCE_SLUG_ALREADY_EXISTS:
    'Mã kịch bản này đã được dùng trong trung tâm. Chọn mã khác.',
  PERFORMANCE_SCENARIO_DISABLED:
    'Kịch bản đang tắt nên không ghi lượt chạy được. Bật kịch bản trước.',
  LEGAL_DOCUMENT_NOT_FOUND:
    'Không tìm thấy hồ sơ pháp lý này. Tải lại danh sách rồi thử lại.',
  LEGAL_SIGNER_NOT_FOUND:
    'Không tìm thấy bên ký này. Tải lại danh sách rồi thử lại.',
  LEGAL_SIGNING_INVALID_TRANSITION:
    'Hồ sơ/bên ký này không đổi trạng thái như vậy được. Hồ sơ đã gửi thì không sửa được; chỉ hồ sơ nháp hoặc đã huỷ mới xoá được.',
  LEGAL_DOCUMENT_CODE_ALREADY_EXISTS:
    'Mã hồ sơ này đã được dùng trong trung tâm. Chọn mã khác.',
  LEGAL_SIGNING_ORDER_ALREADY_EXISTS:
    'Bước ký này đã có bên ký khác trong hồ sơ. Chọn thứ tự khác.',
  LEGAL_DOCUMENT_NOT_READY:
    'Hồ sơ chưa đủ điều kiện gửi ký: cần tham chiếu tệp kèm mã băm SHA-256, ít nhất một bên ký và hạn ký chưa qua.',
  LEGAL_SIGNER_OUT_OF_ORDER:
    'Bước ký trước còn đang chờ. Ký theo đúng thứ tự đã khai.',
  ADMISSIONS_CHATBOT_FAQ_NOT_FOUND:
    'Không tìm thấy câu hỏi thường gặp này. Tải lại danh sách rồi thử lại.',
  ADMISSIONS_CHATBOT_CONVERSATION_NOT_FOUND:
    'Không tìm thấy hội thoại này. Tải lại danh sách rồi thử lại.',
  ADMISSIONS_CHATBOT_FAQ_QUESTION_ALREADY_EXISTS:
    'Trung tâm đã có câu hỏi này rồi. Sửa câu hỏi hiện có thay vì tạo mới.',
  ADMISSIONS_CHATBOT_FAQ_NOT_READY:
    'Câu hỏi cần ít nhất một từ khoá trước khi xuất bản để bot khớp được.',
  ADMISSIONS_CHATBOT_INVALID_TRANSITION:
    'Không đổi trạng thái như vậy được. Câu hỏi đã lưu trữ phải khôi phục nháp trước khi sửa; hội thoại đã đóng phải mở lại trước khi ghi tin nhắn.',
  CALL_LOG_NOT_FOUND:
    'Không tìm thấy nhật ký cuộc gọi này. Tải lại danh sách rồi thử lại.',
  CALL_RECORDING_NOT_FOUND:
    'Không tìm thấy bản ghi âm này. Tải lại danh sách rồi thử lại.',
  CALL_CENTER_INVALID_TRANSITION:
    'Cuộc gọi/bản ghi âm này không đổi trạng thái như vậy được. Cuộc gọi đã đóng phải mở lại trước khi sửa; chỉ cuộc gọi mới ghi và chưa có ghi âm mới xoá được.',
  CALL_CENTER_STAFF_NOT_FOUND:
    'Nhân viên phụ trách không phải tài khoản nhân viên đang hoạt động của trung tâm này. Chọn lại nhân viên.',
  CALL_CENTER_LEAD_NOT_FOUND:
    'Lead CRM liên kết không thuộc trung tâm này. Chọn lại lead.',
  CALL_CENTER_APPOINTMENT_NOT_FOUND:
    'Lịch hẹn tư vấn liên kết không thuộc trung tâm này. Chọn lại lịch hẹn.',
  CALL_CENTER_LINK_MISMATCH:
    'Lịch hẹn liên kết thuộc về lead khác với lead đã chọn. Chọn lại lead hoặc lịch hẹn cho khớp.',
  CALL_RECORDING_REFERENCE_ALREADY_EXISTS:
    'Tham chiếu ghi âm này đã được đăng ký trong trung tâm. Kiểm tra lại tham chiếu.',
  CALL_RECORDING_RETENTION_NOT_DUE:
    'Bản ghi âm chưa qua hạn lưu nên chưa xoá tham chiếu được. Đợi qua hạn lưu rồi xoá.',
  OCR_DOCUMENT_NOT_FOUND:
    'Không tìm thấy giấy tờ này. Tải lại danh sách rồi thử lại.',
  OCR_RUN_NOT_FOUND:
    'Không tìm thấy lượt OCR này. Tải lại danh sách rồi thử lại.',
  OCR_FIELD_NOT_FOUND:
    'Không tìm thấy trường trích xuất này. Tải lại danh sách rồi thử lại.',
  OCR_INVALID_TRANSITION:
    'Giấy tờ/lượt OCR/trường này không đổi trạng thái như vậy được. Giấy tờ đã có lượt OCR thì không sửa được; trường chỉ ghi khi lượt đã hoàn thành và chưa đóng duyệt.',
  OCR_DOCUMENT_CODE_ALREADY_EXISTS:
    'Mã giấy tờ này đã được dùng trong trung tâm. Chọn mã khác.',
  OCR_RUN_ALREADY_ACTIVE:
    'Giấy tờ này đang có lượt OCR chờ/đang xử lý. Hoàn thành hoặc ghi thất bại lượt đó trước.',
  OCR_RUN_NOT_READY:
    'Lượt OCR chưa đóng duyệt được: cần ít nhất một trường trích xuất và mọi trường đã có quyết định duyệt/sửa/từ chối.',
  OCR_FIELD_ALREADY_EXISTS:
    'Lượt OCR này đã có trường cùng tên. Sửa trường hiện có thay vì thêm mới.',
  NOTIFICATION_CHANNEL_NOT_FOUND:
    'Không tìm thấy kênh thông báo này. Tải lại danh sách rồi thử lại.',
  NOTIFICATION_CHANNEL_ROUTE_NOT_FOUND:
    'Không tìm thấy quy tắc định tuyến này. Tải lại danh sách rồi thử lại.',
  NOTIFICATION_CHANNEL_TEST_RUN_NOT_FOUND:
    'Không tìm thấy lượt thử kênh này. Tải lại danh sách rồi thử lại.',
  NOTIFICATION_CHANNEL_INVALID_TRANSITION:
    'Kênh thông báo không đổi trạng thái như vậy được. Kênh sẵn sàng phải tắt trước khi xoá; kênh nháp/đã tắt mới kích hoạt được.',
  NOTIFICATION_CHANNEL_CODE_ALREADY_EXISTS:
    'Mã kênh này đã được dùng trong trung tâm. Chọn mã khác.',
  NOTIFICATION_CHANNEL_ROUTE_ALREADY_EXISTS:
    'Nhóm thông báo này đã có quy tắc định tuyến tới kênh đó. Sửa quy tắc hiện có thay vì tạo mới.',
  NOTIFICATION_CHANNEL_ROUTE_PRIORITY_ALREADY_EXISTS:
    'Ưu tiên này đã có quy tắc khác cho cùng nhóm thông báo và loại kênh. Chọn ưu tiên khác.',
  NOTIFICATION_CHANNEL_NOT_READY:
    'Kênh chưa đủ điều kiện kích hoạt: cần nhãn người gửi và tên tham chiếu cấu hình (chỉ khai tên biến môi trường/khoá vault, không khai giá trị bí mật).',
  OPERATIONS_ASSISTANT_RULE_NOT_FOUND:
    'Không tìm thấy quy tắc trợ lý vận hành này. Tải lại danh sách rồi thử lại.',
  OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND:
    'Không tìm thấy đề xuất này. Tải lại danh sách rồi thử lại.',
  OPERATIONS_ASSISTANT_RUN_NOT_FOUND:
    'Không tìm thấy lượt chạy trợ lý này. Tải lại danh sách rồi thử lại.',
  OPERATIONS_ASSISTANT_RULE_CODE_ALREADY_EXISTS:
    'Mã quy tắc này đã được dùng trong trung tâm. Chọn mã khác.',
  OPERATIONS_ASSISTANT_INVALID_TRANSITION:
    'Đề xuất không đổi trạng thái như vậy được. Chỉ đề xuất chờ duyệt mới duyệt được, đã duyệt mới ghi nhận đã áp dụng được, chờ duyệt/đã duyệt mới từ chối được; đề xuất đã quyết không sửa/xoá được.',
  OPERATIONS_ASSISTANT_RULE_DISABLED:
    'Quy tắc đang tắt. Bật quy tắc rồi chạy lại.',
  SPEAKING_RUBRIC_NOT_FOUND:
    'Không tìm thấy thang chấm nói này. Tải lại danh sách rồi thử lại.',
  SPEAKING_CRITERION_NOT_FOUND:
    'Không tìm thấy tiêu chí chấm này. Tải lại danh sách tiêu chí rồi thử lại.',
  SPEAKING_SESSION_NOT_FOUND:
    'Không tìm thấy phiên chấm nói này. Tải lại danh sách rồi thử lại.',
  SPEAKING_SCORE_NOT_FOUND:
    'Không tìm thấy điểm tiêu chí này. Tải lại danh sách điểm rồi thử lại.',
  SPEAKING_REVIEW_INVALID_TRANSITION:
    'Thang chấm/tiêu chí/phiên chấm không đổi trạng thái như vậy được. Thang đã kích hoạt thì đóng băng tiêu chí; phiên đã gửi duyệt thì không sửa điểm được, trả lại mới sửa tiếp được.',
  SPEAKING_RUBRIC_CODE_ALREADY_EXISTS:
    'Mã thang chấm này đã được dùng trong trung tâm. Chọn mã khác.',
  SPEAKING_CRITERION_ORDER_ALREADY_EXISTS:
    'Thứ tự này đã có tiêu chí khác trong thang chấm. Chọn thứ tự khác.',
  SPEAKING_RUBRIC_NOT_READY:
    'Thang chấm chưa có tiêu chí nào. Thêm ít nhất một tiêu chí rồi kích hoạt.',
  SPEAKING_RUBRIC_NOT_ACTIVE:
    'Thang chấm chưa được kích hoạt hoặc đã bị tắt. Kích hoạt thang chấm trước khi tạo phiên chấm.',
  SPEAKING_SESSION_NOT_READY:
    'Phiên chấm chưa đủ điểm mọi tiêu chí. Chấm đủ các tiêu chí của thang rồi gửi duyệt.',
  SPEAKING_SCORE_OUT_OF_RANGE:
    'Điểm vượt quá điểm tối đa của tiêu chí. Nhập điểm trong khoảng cho phép.',
  FRANCHISE_PARTNER_NOT_FOUND:
    'Không tìm thấy đối tác nhượng quyền này. Tải lại danh sách rồi thử lại.',
  FRANCHISE_PACKAGE_NOT_FOUND:
    'Không tìm thấy gói thương hiệu white-label này. Tải lại danh sách rồi thử lại.',
  FRANCHISE_CHECKLIST_ITEM_NOT_FOUND:
    'Không tìm thấy mốc checklist này. Tải lại danh sách rồi thử lại.',
  FRANCHISE_INVALID_TRANSITION:
    'Không đổi trạng thái như vậy được. Kiểm tra vòng đời hiện tại: đối tác tiềm năng → đang đàm phán → đang hoạt động → tạm ngưng/chấm dứt; gói đang hoạt động phải về nháp trước khi xoá.',
  FRANCHISE_PARTNER_CODE_ALREADY_EXISTS:
    'Mã đối tác này đã được dùng trong trung tâm. Chọn mã khác.',
  FRANCHISE_PACKAGE_CODE_ALREADY_EXISTS:
    'Mã gói thương hiệu này đã được dùng trong trung tâm. Chọn mã khác.',
  FRANCHISE_PACKAGE_DOMAIN_ALREADY_EXISTS:
    'Tên miền tham chiếu này đã được khai cho gói khác trong trung tâm. Chọn tên miền tham chiếu khác (hệ thống không kiểm chứng DNS).',
  FRANCHISE_PACKAGE_ACTIVE_ALREADY_EXISTS:
    'Đối tác đã có một gói thương hiệu đang hoạt động. Đưa gói đó về nháp trước khi kích hoạt gói này.',
  FRANCHISE_PARTNER_NOT_READY:
    'Đối tác chưa đủ điều kiện hoạt động: cần một gói thương hiệu đang hoạt động và mọi mốc checklist bắt buộc đã xong hoặc được miễn.',
  FRANCHISE_PACKAGE_NOT_READY:
    'Gói chưa đủ điều kiện kích hoạt: cần khai tên miền tham chiếu và đối tác đang đàm phán hoặc đang hoạt động. Tên miền chỉ là chuỗi tham chiếu, hệ thống không kiểm chứng DNS/chứng chỉ.',
  SECURITY_CAMPAIGN_NOT_FOUND:
    'Không tìm thấy đợt kiểm thử bảo mật này. Tải lại danh sách rồi thử lại.',
  SECURITY_FINDING_NOT_FOUND:
    'Không tìm thấy phát hiện bảo mật này. Tải lại danh sách rồi thử lại.',
  SECURITY_DRILL_NOT_FOUND:
    'Không tìm thấy diễn tập khôi phục này. Tải lại danh sách rồi thử lại.',
  SECURITY_INVALID_TRANSITION:
    'Đợt kiểm thử/phát hiện/diễn tập này không đổi trạng thái như vậy được. Xem trạng thái hiện tại rồi chuyển đúng vòng đời.',
  SECURITY_SLUG_ALREADY_EXISTS:
    'Mã này đã được dùng trong trung tâm. Chọn mã khác.',
  SECURITY_CAMPAIGN_NOT_IN_PROGRESS:
    'Đợt kiểm thử chưa bắt đầu hoặc đã kết thúc nên không ghi phát hiện được. Bắt đầu đợt kiểm thử trước.',
  CLIENT_LOCALE_NOT_SUPPORTED:
    'Ngôn ngữ này chưa được bật cho trung tâm của bạn. Chọn ngôn ngữ khác hoặc liên hệ quản trị trung tâm.',
  PASSWORD_TOO_WEAK:
    'Mật khẩu chưa đạt chính sách: tối thiểu 8 ký tự, không dùng mật khẩu phổ biến hoặc trùng email/họ tên.',
};

export function errorMessageForCode(code: string | undefined): string {
  return (code && MESSAGES[code]) || 'Đã xảy ra lỗi. Thử lại sau hoặc liên hệ hỗ trợ.';
}

export function errorMessage(error: unknown): string {
  if (error instanceof ApiClientError) {
    return MESSAGES[error.code] ?? 'Đã xảy ra lỗi. Thử lại sau hoặc liên hệ hỗ trợ.';
  }
  return 'Đã xảy ra lỗi. Thử lại sau hoặc liên hệ hỗ trợ.';
}

export function errorCode(error: unknown): string | null {
  return error instanceof ApiClientError ? error.code : null;
}
