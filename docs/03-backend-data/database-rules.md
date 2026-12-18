# Quy Tắc Cơ Sở Dữ Liệu (Database Rules)

> **Dự án:** LMS Center Platform. **Ngày tài liệu:** 16/12/2026.
> **Trạng thái:** đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026) và chưa có migration nào; kế hoạch ở GitHub Project #12/issues. Hệ thống đích: 103 tính năng, 410 hàng endpoint (406 method+path duy nhất) trong danh mục hiện tại, MVP GĐ0–GĐ3 + thông báo tối thiểu. Backend Rust (Axum + Tokio + sqlx) modular monolith Clean Architecture thực dụng theo ADR-0010, PostgreSQL là nguồn chân lý, web Nuxt 4 và desktop/mobile Tauri 2 dùng chung API `/api/v1`.

## Mục đích và phạm vi

Tài liệu này chốt quy tắc thiết kế và vận hành cơ sở dữ liệu (CSDL) PostgreSQL để mọi domain nhất quán: đặt tên, khóa chính/ngoại, trường kiểm toán và xóa mềm, migration sqlx, chỉ mục, transaction, ràng buộc nghiệp vụ, seed và dữ liệu thử. Thiết kế bảng đích (59 bảng trong [architecture.md](../03-backend-data/architecture.md)) được tạo dần theo từng giai đoạn bằng migration, không tạo toàn bộ ngay từ đầu và không tạo bảng cho tính năng chưa tới giai đoạn triển khai.

Tài liệu liên quan: [kiến trúc hệ thống](../03-backend-data/architecture.md) (ERD và từ điển dữ liệu), [quy tắc backend](../03-backend-data/backend-rules.md), [quy ước mã nguồn](../05-quality-process/conventions.md), [từ điển thuật ngữ](../01-product/glossary.md), [đặc tả API](../03-backend-data/api-specification.md), [ma trận phân quyền RBAC](../04-security-privacy/rbac-permission-matrix.md), [danh mục mã lỗi API](../03-backend-data/api-error-codes.md), [ADR-0005 trường kiểm toán và xóa mềm](../adr/0005-audit-fields-and-soft-delete-policy.md), [ADR-0008 backend Rust Axum/sqlx](../adr/0008-rust-backend-axum-sqlx.md), [ADR-0010 kiến trúc sạch thực dụng](../adr/0010-pragmatic-clean-architecture.md), [ADR-0011 quyết định sản phẩm/tích hợp](../adr/0011-product-and-integration-decisions.md).

## 1. Nguyên tắc chung

1. **PostgreSQL là nguồn chân lý** cho trạng thái nghiệp vụ; cache/bộ nhớ tiến trình chỉ tăng tốc đọc và luôn quay về CSDL được.
2. **Ràng buộc quan trọng đặt ở CSDL** khi có thể (duy nhất, kiểm tra miền giá trị, khóa ngoại, chống trùng khoảng thời gian) để lỗi logic ứng dụng hoặc yêu cầu đồng thời không phá vỡ dữ liệu. Kiểm tra ở service cho thông điệp lỗi tốt; ràng buộc CSDL là lớp phòng thủ cuối.
3. **Mọi thay đổi schema/dữ liệu nền đi qua migration sqlx** có đánh số, review trong PR và chạy được trên bản sao dữ liệu thật trước phát hành. Không sửa tay CSDL production ngoài migration/quy trình sự cố có ghi nhận.
4. **Không xóa cứng dữ liệu nghiệp vụ**; dùng xóa mềm + trường kiểm toán (mục 4). Nhật ký kiểm toán, giao dịch thanh toán và webhook log là bản ghi chỉ thêm (append-only) theo quy tắc riêng.
5. **Đa trung tâm (ADR-0011):** bảng nghiệp vụ thuộc một trung tâm mang `center_id` (tenant scope) ngay từ schema đầu; ràng buộc duy nhất nghiệp vụ xét trong phạm vi trung tâm khi phù hợp, chỉ mục truy vấn chính bắt đầu bằng `center_id`, và mọi truy vấn kiểm tra phạm vi trung tâm. MVP vận hành 1 trung tâm nhưng không giả định chỉ có một bản ghi trung tâm trong code.
6. **Tiền và thời gian không dùng float:** tiền là số nguyên VND hoặc `numeric` cố định; thời điểm là `timestamptz` lưu UTC, hiển thị Asia/Ho_Chi_Minh ở client.

## 2. Đặt tên

| Đối tượng | Quy tắc | Ví dụ |
| --- | --- | --- |
| Bảng | tiếng Anh `snake_case`, danh từ số nhiều, theo thuật ngữ [glossary.md](../01-product/glossary.md) | `students`/`student_profiles`, `class_sessions`, `tuition_invoices` |
| Cột | `snake_case`; khóa ngoại `<bảng_số_ít>_id` | `student_id`, `campus_id`, `assigned_teacher_id` |
| Khóa chính | `id` | `id uuid` |
| Cột boolean | tiền tố `is_`/`has_`/`can_` khi rõ nghĩa | `is_active`, `is_excused`, `allow_video_seeking` (tên đã thiết kế được giữ nếu nhất quán) |
| Thời điểm / ngày | hậu tố `_at` cho thời điểm, `_on` hoặc `_date` cho ngày | `enrolled_at`, `paid_at`, `session_date`, `due_date` |
| Tiền | kèm đơn vị khi dễ nhầm | `amount_vnd`, `tuition_fee_vnd`, `reserved_credit_vnd` |
| Trạng thái | cột `status` + kiểu enum/text có ràng buộc; giá trị `SCREAMING_SNAKE_CASE` tiếng Anh | `STUDYING`, `PARTIALLY_PAID`, `ROOM_SCHEDULE_CONFLICT` là mã lỗi, không phải trạng thái |
| Chỉ mục | `idx_<bảng>_<cột...>` | `idx_class_sessions_class_id_session_date` |
| Ràng buộc duy nhất | `uq_<bảng>_<cột...>` | `uq_student_attendance_session_student` |
| Khóa ngoại | `fk_<bảng>_<cột>_<bảng_đích>` | `fk_enrollments_student_id_student_profiles` |
| Ràng buộc kiểm tra | `ck_<bảng>_<ý_nghĩa>` | `ck_grade_feedbacks_score_range` |
| Migration | `<số_thứ_tự>_<mô_tả_snake_case>.sql` trong `backend/migrations/` | `0001_create_users_and_roles.sql` |

Không đặt tên bảng/cột tiếng Việt hoặc có dấu; không dùng từ khóa SQL làm tên (`class`, `user`, `order`): bảng lớp học là `classes`, người dùng là `users`, đơn hàng là `orders`. Tên trong JSON API chuyển sang `camelCase` ở DTO (`student_id` → `studentId`), không đổi tên cột theo API.

## 3. Khóa chính, khóa ngoại và quan hệ

- **Khóa chính:** UUID cho bảng nghiệp vụ, nhất quán toàn hệ thống theo thiết kế hiện tại. UUID khó đoán không thay thế kiểm tra phạm vi quyền ở service. Mã nghiệp vụ hiển thị (mã học viên, mã hóa đơn, mã chứng chỉ, mã cơ sở) là cột riêng có ràng buộc duy nhất, không dùng làm khóa chính/khóa ngoại.
- **Khóa ngoại:** mọi khóa ngoại khai báo tường minh tới bảng đích và có chỉ mục (mục 6). Hành vi khi xóa bản ghi đích mặc định `ON DELETE RESTRICT` vì dữ liệu nghiệp vụ xóa mềm; chỉ dùng `CASCADE` cho bảng con thuần túy không có ý nghĩa độc lập và phải ghi lý do trong migration. Không dùng khóa ngoại "mềm" chỉ lưu id mà không khai báo, trừ nhật ký kiểm toán/đối tượng đa hình có lý do rõ và kiểm tra ở service.
- **Bảng nối nhiều–nhiều** (`user_roles`, `role_permissions`, `parent_students`, `course_discounts`) có khóa chính riêng, ràng buộc duy nhất trên cặp khóa ngoại và trường kiểm toán như bảng nghiệp vụ.
- **Quan hệ một–một** (hồ sơ với tài khoản, phiếu chấm với bài nộp) đặt ràng buộc duy nhất trên khóa ngoại phía con.
- **Tự tham chiếu** (phản hồi thảo luận `parent_id`) khai báo khóa ngoại tới chính bảng và kiểm tra không tạo vòng lặp ở service.
- Xóa mềm bản ghi cha không tự động xóa mềm bản ghi con; service quyết định theo nghiệp vụ trong cùng transaction và ghi kiểm toán. Truy vấn nối bảng phải lọc `deleted_at IS NULL` ở mọi bảng nghiệp vụ tham gia, trừ truy vấn lịch sử/kiểm toán được phép rõ ràng.

## 4. Trường kiểm toán và xóa mềm (ADR-0005)

Mọi bảng nghiệp vụ bắt buộc có đủ 6 trường kiểm toán:

| Cột | Kiểu | Quy tắc |
| --- | --- | --- |
| `created_at` | `timestamptz NOT NULL DEFAULT now()` | Thời điểm tạo, máy chủ/CSDL sinh, client không gửi. |
| `created_by` | `uuid NULL` FK `users.id` | Người tạo; `NULL` cho seed/job hệ thống, kèm nguồn tạo trong nhật ký khi cần. |
| `updated_at` | `timestamptz NOT NULL DEFAULT now()` | Cập nhật mỗi lần sửa; service/repository đặt tường minh hoặc trigger thống nhất toàn hệ thống. |
| `updated_by` | `uuid NULL` FK `users.id` | Người sửa gần nhất. |
| `deleted_at` | `timestamptz NULL` | `NULL` là đang hoạt động; có giá trị là đã xóa mềm. |
| `deleted_by` | `uuid NULL` FK `users.id` | Người xóa mềm; bắt buộc có khi `deleted_at` có giá trị do người dùng thao tác. |

Quy tắc áp dụng:

- Cấm xóa vật lý (`DELETE`) bảng nghiệp vụ chính: người dùng, lớp, buổi học, khóa học, môn học, ghi danh, hóa đơn, bài tập, bài nộp, hồ sơ giảng viên, bậc lương, bảng lương, giảm giá và các bảng tương đương. Ngoại lệ chỉ cho dữ liệu tạm/token hết hạn/bảng kỹ thuật theo chính sách lưu trữ được duyệt, không áp dụng cho dữ liệu nghiệp vụ/tài chính/điểm.
- Mọi truy vấn nghiệp vụ mặc định lọc `deleted_at IS NULL`. Repository cung cấp truy vấn có phạm vi rõ ràng; không để handler tự viết SQL bỏ qua điều kiện này.
- Ràng buộc duy nhất phải tính tới xóa mềm: dùng chỉ mục duy nhất một phần `WHERE deleted_at IS NULL` khi nghiệp vụ cho phép tạo lại sau xóa mềm (ví dụ mã môn học), hoặc duy nhất toàn bảng khi không cho tái sử dụng (mã chứng chỉ, mã giao dịch). Quyết định ghi trong migration và tài liệu domain.
- Khôi phục bản ghi xóa mềm là thao tác nghiệp vụ riêng có quyền và kiểm toán, kiểm tra lại xung đột duy nhất/lịch/sĩ số tại thời điểm khôi phục.
- Trường kiểm toán không thay thế nhật ký kiểm toán (`system_audit_logs`) cho thao tác nhạy cảm: gán vai trò, khóa tài khoản, sửa điểm sau công bố, phê duyệt lương/hoàn tiền, cấp/thu hồi chứng chỉ, xuất dữ liệu phải ghi người thực hiện, đối tượng, giá trị trước/sau đã che dữ liệu nhạy cảm.
- Bảng chỉ thêm như `system_audit_logs`, `payment_transactions`, nhật ký webhook: không sửa/xóa dòng đã ghi; điều chỉnh bằng bản ghi bù/đảo mới liên kết bản ghi gốc.

## 5. Kiểu dữ liệu và ràng buộc miền giá trị

| Loại dữ liệu | Kiểu khuyến nghị | Quy tắc |
| --- | --- | --- |
| Định danh | `uuid` | Khóa chính/khóa ngoại; sinh ở ứng dụng hoặc CSDL nhất quán một cách. |
| Văn bản ngắn | `text` kèm ràng buộc độ dài khi cần | Không dùng `varchar(n)` tùy tiện; mã nghiệp vụ có định dạng kiểm tra ở DTO + ràng buộc khi ổn định. |
| Tiền VND | `bigint` (số nguyên VND) hoặc `numeric(precision, scale)` cố định | Không `float`/`double`; tiền không âm bằng `CHECK`, trừ giao dịch đảo/hoàn có cột loại giao dịch rõ ràng. |
| Điểm/tỷ lệ | `numeric` cố định hoặc số nguyên theo thang | `CHECK` trong thang điểm/trọng số; tổng trọng số sổ điểm = 100 kiểm tra ở service + ràng buộc khi biểu diễn được. |
| Thời điểm | `timestamptz` | Lưu UTC; khoảng buổi học lưu ngày + giờ hoặc hai thời điểm bắt đầu/kết thúc nhất quán theo domain, kèm múi giờ trung tâm khi suy ra lịch lặp. |
| Ngày | `date` | Ngày sinh, ngày buổi học, hạn đóng; không lưu ngày dạng chuỗi. |
| Trạng thái/loại | enum PostgreSQL hoặc `text` + `CHECK IN (...)` | Chọn một cách nhất quán theo domain; thêm giá trị mới bằng migration, không sửa giá trị cũ đã dùng. |
| JSON | `jsonb` | Chỉ cho cấu hình/lịch lặp/payload nhật ký có cấu trúc linh hoạt thật; trường truy vấn/lọc thường xuyên phải tách cột. JSON có schema kiểm tra ở DTO. |
| Mật khẩu/token | `text` chứa băm | Mật khẩu băm Argon2id; refresh token/OTP/mã kích hoạt lưu băm, không lưu bản rõ; không ghi secret vào log/seed. |

Ràng buộc nghiệp vụ tối thiểu phải có ở CSDL khi biểu diễn được: email/mã học viên/mã hóa đơn/mã chứng chỉ duy nhất theo phạm vi; điểm danh duy nhất theo (buổi học, học viên); bài nộp duy nhất theo (bài tập, học viên) nếu không có phiên bản nộp lại; phiếu chấm đồ án duy nhất theo (đồ án, giám khảo); mã giao dịch thanh toán duy nhất theo nhà cung cấp; thời gian kết thúc sau bắt đầu; sĩ số/sức chứa không âm; số tiền đã đóng không vượt số thực thu trừ khi chính sách đóng thừa được chốt.

Chống trùng lịch phòng/giảng viên dùng ràng buộc loại trừ khoảng thời gian (exclusion constraint) khi mô hình thời gian cho phép, hoặc khóa tư vấn/khóa dòng trong transaction (mục 7) khi điều kiện phức tạp (chỉ buổi chưa hủy, phòng tùy chọn, hybrid). Không dựa duy nhất vào kiểm tra "đọc rồi ghi" ở ứng dụng.

## 6. Chỉ mục

- Mọi khóa ngoại có chỉ mục. Cột lọc/sắp xếp/tìm kiếm thường xuyên của danh sách chính có chỉ mục theo truy vấn thật; kiểm tra bằng `EXPLAIN (ANALYZE, BUFFERS)` trên dữ liệu có quy mô gần thật trước khi thêm.
- Chỉ mục tổng hợp đặt cột lọc đẳng thức trước, cột khoảng/sắp xếp sau; ví dụ lịch lớp theo `(class_id, session_date, start_time)`, điểm danh theo `(session_id, student_id)`, hóa đơn theo `(student_id, status, due_date)`.
- Chỉ mục một phần cho bản ghi đang hoạt động khi truy vấn luôn lọc xóa mềm và bảng lớn: `WHERE deleted_at IS NULL`. Chỉ mục duy nhất một phần theo mục 4.
- Tìm kiếm tên/mã: cân nhắc chỉ mục trigram (`pg_trgm`) khi đo được nhu cầu; không bật extension/trigram tràn lan từ đầu.
- Không tạo chỉ mục trùng lặp hoặc chỉ mục cho cột ít chọn lọc đơn lẻ mà không có truy vấn chứng minh. Migration thêm chỉ mục trên bảng lớn dùng `CREATE INDEX CONCURRENTLY` theo quy trình phát hành và ghi rõ không chạy trong transaction.
- Danh sách API phân trang phía máy chủ (`perPage` mặc định 20, tối đa 100), sắp xếp ổn định có cột phá hòa (thường `created_at`, `id`) để không nhảy/trùng bản ghi giữa các trang.

## 7. Transaction, khóa và tính đồng thời

- **Một use case một transaction** mở ở service: ghi danh + giữ chỗ + hóa đơn, chuyển lớp + chênh lệch học phí, điểm danh hàng loạt, phê duyệt + thông báo outbox phải thành công/thất bại cùng nhau. Không giữ transaction khi gọi dịch vụ ngoài (thanh toán, Zalo/SMS/email, AI); ghi outbox cùng transaction, worker gửi sau.
- **Chống tranh chấp trạng thái:** thao tác kiểm tra rồi ghi trên cùng tài nguyên (ghế cuối của lớp, lượt cuối mã giảm giá, trùng phòng/giảng viên, phê duyệt hai lần, dùng mã OTP/kích hoạt một lần) phải nguyên tử bằng một trong các cách: cập nhật có điều kiện (`UPDATE ... WHERE status = 'PENDING' RETURNING`), khóa dòng `SELECT ... FOR UPDATE` theo thứ tự khóa nhất quán để tránh deadlock, ràng buộc duy nhất/loại trừ ở CSDL. Yêu cầu thua cuộc nhận mã 409/422 trong [api-error-codes.md](../03-backend-data/api-error-codes.md), không ghi một phần.
- **Khóa lạc quan:** bản ghi nhiều người sửa (lịch, điểm, hồ sơ) có cột `version` tăng mỗi lần cập nhật; cập nhật kèm điều kiện version cũ, xung đột trả `VERSION_CONFLICT` 409 để client tải lại.
- **Idempotency:** thanh toán, ghi danh tự phục vụ, webhook và tạo hàng loạt lưu khóa chống trùng + kết quả/đối tượng đã tạo với ràng buộc duy nhất theo (người gọi/phạm vi, khóa). Gửi lại cùng khóa cùng nội dung trả kết quả cũ; cùng khóa khác nội dung trả `IDEMPOTENCY_KEY_CONFLICT`.
- **Thứ tự khóa nhất quán** khi transaction chạm nhiều bảng/dòng (ví dụ lớp → buổi học → phòng) để giảm deadlock; transaction ngắn, không chờ nhập liệu người dùng. Deadlock/timeout được thử lại nội bộ có giới hạn chỉ khi thao tác idempotent.
- **Phạm vi quyền trong truy vấn:** repository/service lọc theo phạm vi người gọi (lớp phụ trách, cơ sở, con liên kết, chính mình) ngay trong `WHERE`, không tải bản ghi rồi mới kiểm tra ở giao diện. Bản ghi ngoài phạm vi trả 404 như không tồn tại.
- Tránh N+1 bằng join/lateral/tải theo lô; không `SELECT *` cho danh sách lớn; chỉ lấy cột DTO cần. Truy vấn chậm ghi log kèm ngưỡng cảnh báo và `request_id`.

## 8. Migration sqlx

1. Migration nằm ở `backend/migrations/`, thuần SQL, đánh số tăng dần, một migration một thay đổi logic. Tên file mô tả rõ nội dung.
2. **Không sửa migration đã phát hành** (đã chạy trên môi trường dùng chung/production hoặc đã merge và người khác đã chạy). Sai sót sửa bằng migration mới. Chỉnh sửa migration chưa phát hành trong cùng PR còn đang review thì được, nhưng phải chạy lại từ CSDL trống để kiểm chứng.
3. Mỗi migration có chiều xuống (`.down.sql` hoặc quy ước sqlx tương ứng) khi khả thi an toàn; migration phá hủy dữ liệu (xóa cột/bảng) tách bước: ngừng dùng ở code → chờ một bản phát hành → migration xóa, kèm sao lưu và kế hoạch quay lui.
4. Thay đổi tương thích ngược trong thời gian phát hành: thêm cột nullable/có mặc định an toàn trước, điền dữ liệu bằng migration dữ liệu riêng có kiểm tra số dòng, rồi mới thêm ràng buộc `NOT NULL`/duy nhất. Migration chạy trước hoặc tương thích với code cũ đang chạy để quay lui được.
5. Migration dữ liệu (backfill) phải idempotent hoặc ghi rõ chạy một lần, có điều kiện lọc bản ghi chưa xử lý, chia lô khi bảng lớn và kiểm tra kết quả (số dòng, tổng tiền, số bản ghi mồ côi) trong cùng PR.
6. Không đưa secret, mật khẩu thật, dữ liệu cá nhân thật vào migration/seed. Cấu hình nhạy cảm qua biến môi trường/kho bí mật.
7. CI kiểm tra: chạy migration từ CSDL trống, chạy lại trên bản sao schema phiên bản trước, kiểm tra sqlx offline/compile-time query khớp schema, và kiểm thử tích hợp với PostgreSQL thật cho ràng buộc/transaction/phân quyền phạm vi.

## 9. Seed và dữ liệu thử

| Loại | Mục đích | Quy tắc |
| --- | --- | --- |
| Seed hệ thống | Dữ liệu nền bắt buộc vận hành: 8 vai trò, quyền theo ma trận đã duyệt, mẫu thông báo, cấu hình mặc định | Idempotent (chạy lại không nhân đôi), đánh dấu bản ghi hệ thống (`is_system`) không xóa tùy tiện; quyền TA chỉ seed sau khi chủ dự án duyệt ma trận RBAC. |
| Seed môi trường phát triển | Dữ liệu mẫu để dev/demo: cơ sở, phòng, khóa, lớp, tài khoản mẫu | Chỉ chạy ở môi trường dev/staging được chỉ định; tài khoản mẫu dùng mật khẩu do biến môi trường cấp, không hard-code mật khẩu dùng chung; không chạy seed demo trên production. |
| Dữ liệu kiểm thử | Fixture/factory cho unit/integration test | Dựng bằng factory tiếng Anh rõ nghĩa, mỗi test tự tạo dữ liệu và dọn/rollback; không dùng dữ liệu thật của học viên/phụ huynh; gồm trường hợp biên và đồng thời (tranh ghế, trùng phòng, webhook gửi lại). |
| Dữ liệu nhập ban đầu | Chuyển dữ liệu thật của trung tâm vào hệ thống | Qua quy trình nhập có đối soát số dòng/tổng tiền, báo lỗi từng dòng, sao lưu trước nhập; không viết thẳng vào migration. |

Seed không được ghi đè dữ liệu vận hành đã sửa: dùng khóa nghiệp vụ duy nhất và chỉ tạo khi chưa tồn tại, hoặc cập nhật có điều kiện ghi rõ trường nào được đồng bộ. Mọi seed chạy trên môi trường dùng chung phải ghi nhật ký người chạy/thời điểm.

## 10. Sao lưu, lưu trữ và bảo mật dữ liệu

- Sao lưu tự động hằng ngày và diễn tập khôi phục định kỳ; kiểm tra khôi phục được tới thời điểm trước migration lớn. Thời gian lưu trữ bản sao lưu và nhật ký (kiểm toán, thông báo, webhook) theo chính sách chủ dự án chốt, ghi ở tài liệu vận hành khi triển khai GĐ9.
- File (tài liệu, bài nộp, audio, PDF hợp đồng/chứng chỉ) lưu object storage MinIO/S3 hoặc thư mục dữ liệu ngoài mã nguồn; CSDL chỉ lưu metadata, khóa đối tượng và quyền liên quan. Truy cập qua URL ký hết hạn sau kiểm tra quyền.
- Dữ liệu cá nhân tối thiểu hóa: chỉ thu trường cần cho nghiệp vụ, che SĐT/email một phần trong log, không đưa dữ liệu thật vào test/seed/comment. Xuất dữ liệu áp dụng đúng phạm vi quyền, ghi kiểm toán và file hết hạn.
- Tài khoản CSDL ứng dụng dùng quyền tối thiểu (không superuser), tách tài khoản migration khi vận hành production; kết nối mã hóa khi qua mạng không tin cậy.

## 11. Câu hỏi mở cần chủ dự án chốt

- Khóa chính UUID sinh ở ứng dụng hay CSDL; có cần mã nghiệp vụ tuần tự hiển thị cho học viên/hóa đơn ngoài mã duy nhất hiện thiết kế không.
- Enum PostgreSQL hay `text` + `CHECK` cho trạng thái; chính sách thêm giá trị trạng thái mới.
- Thời gian lưu trữ nhật ký kiểm toán/thông báo/webhook và bản sao lưu; quy trình xóa dữ liệu cá nhân theo yêu cầu.
- Chính sách đóng thừa học phí, hoàn tiền và tái sử dụng mã nghiệp vụ sau xóa mềm từng loại.
- Ngưỡng quy mô để bật chỉ mục trigram/tìm kiếm toàn văn và tách worker/đọc replica.

## Checklist duyệt thay đổi CSDL

- [ ] Tên bảng/cột/ràng buộc/chỉ mục đúng mục 2 và thuật ngữ [glossary.md](../01-product/glossary.md).
- [ ] Khóa chính/khóa ngoại khai báo tường minh, khóa ngoại có chỉ mục, hành vi xóa có lý do.
- [ ] Đủ 6 trường kiểm toán; xóa mềm và ràng buộc duy nhất tính tới `deleted_at`.
- [ ] Kiểu tiền/thời gian/trạng thái đúng mục 5; ràng buộc miền giá trị đặt ở CSDL khi biểu diễn được.
- [ ] Chỉ mục theo truy vấn thật, đã xem `EXPLAIN` cho danh sách chính; phân trang ổn định.
- [ ] Transaction bao trọn use case; tranh chấp trạng thái nguyên tử; idempotency/optimistic locking đúng chỗ.
- [ ] Migration mới không sửa migration đã phát hành, tương thích ngược, có chiều xuống khi khả thi và kiểm tra trên bản sao dữ liệu.
- [ ] Seed idempotent, không secret/dữ liệu thật; dữ liệu kiểm thử bằng factory, có test đồng thời và phân quyền phạm vi.
