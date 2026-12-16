# Quy ước mã nguồn (Code Conventions)

Quy ước này áp dụng cho toàn bộ mã nguồn của LMS Center Platform (backend Rust, web/desktop/mobile Vue/TypeScript), chốt ngày 15/12/2026. Đồng bộ 16/12/2026; quy tắc kiến trúc backend ở [`backend-rules.md`](../03-backend-data/backend-rules.md), quy tắc giao diện ở [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md), requirement component ở [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md). Mục tiêu: một codebase đọc như do một người viết, đặt tên thống nhất theo miền nghiệp vụ, comment có giá trị lâu dài.

## 1. Ngôn ngữ: tiếng Anh trong code, tiếng Việt cho người dùng

- **Mọi định danh viết tiếng Anh:** biến, hàm, type, trait, module, file, thư mục, bảng/cột cơ sở dữ liệu, trường API, tên sự kiện, mã lỗi.
- **Mọi comment trong code viết tiếng Anh chuyên nghiệp** (mục 3).
- **Ngoại lệ duy nhất:** chuỗi hiển thị cho người dùng cuối viết tiếng Việt và đi qua hệ thống i18n (không hard-code rải rác trong component), tài liệu nghiệp vụ và issue/PR có thể viết tiếng Việt.
- **Mã lỗi API viết tiếng Anh** dạng `SCREAMING_SNAKE_CASE` (ví dụ `STUDENT_NOT_FOUND`, `ROOM_SCHEDULE_CONFLICT`); thông điệp hiển thị cho người dùng được dịch ở frontend theo mã lỗi, backend không trả câu tiếng Việt cho UI.
- Thuật ngữ miền nghiệp vụ dịch theo bảng ở mục 5, không tự chế cách dịch khác cho cùng một khái niệm.

## 2. Đặt tên

### 2.1. Rust (backend và lõi Tauri)

- Biến, hàm, module, file: `snake_case` (`student_count`, `calculate_reserved_credit`, `class_schedule.rs`).
- Struct, enum, trait, type alias: `PascalCase` (`Enrollment`, `SessionStatus`, `AttendanceRepository`).
- Hằng số và static: `SCREAMING_SNAKE_CASE` (`MAX_CLASS_SIZE`, `DEFAULT_LATE_THRESHOLD_MINUTES`).
- Tên hàm bắt đầu bằng động từ, nói rõ hành động và đối tượng: `create_enrollment`, `find_sessions_by_class`, `mark_attendance`. Hàm trả `bool` bắt đầu bằng `is_`, `has_`, `can_`.
- Không viết tắt khó hiểu (`cfg`, `ctx`, `id`, `url` là các viết tắt thông dụng được phép); không dùng tên một chữ cái ngoài vòng lặp ngắn và closure hiển nhiên.
- Module tổ chức theo domain nghiệp vụ (`attendance`, `billing`, `coordinator`), không tổ chức theo loại file dùng chung mơ hồ (`utils`, `helpers`, `common` chỉ chứa thứ thật sự dùng chung và đặt tên cụ thể).

### 2.2. TypeScript và Vue (web, desktop, mobile)

- Biến, hàm, thuộc tính: `camelCase` (`studentCount`, `calculateReservedCredit`).
- Component Vue, type, interface, enum: `PascalCase`; file component `PascalCase.vue` (`AttendanceTable.vue`, `SessionCard.vue`).
- Composable bắt đầu bằng `use` (`useAttendance`, `useVietQrPayment`); file composable đặt tên trùng hàm (`useAttendance.ts`).
- Hằng số toàn cục: `SCREAMING_SNAKE_CASE`; biến môi trường công khai theo chuẩn Nuxt (`NUXT_PUBLIC_API_BASE`).
- Sự kiện emit dùng `kebab-case` (`update:model-value`, `session-selected`); prop dùng `camelCase` trong script và `kebab-case` trong template.
- Không đặt tên file/thư mục tiếng Việt hoặc có dấu; thư mục route theo chuẩn Nuxt nhưng segment vẫn tiếng Anh (`pages/coordinator/today.vue`).

### 2.3. Cơ sở dữ liệu và API

- Bảng và cột: `snake_case`, bảng dùng danh từ số nhiều (`students`, `class_sessions`, `student_care_logs`); khoá ngoại dạng `<bảng_số_ít>_id` (`student_id`, `class_id`).
- Mọi bảng có 6 audit fields theo ADR-0005: `created_at`, `created_by`, `updated_at`, `updated_by`, `deleted_at`, `deleted_by`.
- JSON API dùng `camelCase` (`studentId`, `reservedCredit`, `checkInTime`); endpoint REST dùng danh từ số nhiều `kebab-case` (`/api/v1/class-sessions`, `/api/v1/student-care-logs`).
- Quyền RBAC theo định dạng `resource:action` tiếng Anh (`attendance:create`, `grades:publish`, `classes:transfer`).
- Tiền lưu bằng số nguyên VND hoặc decimal, đặt tên kèm đơn vị khi dễ nhầm (`amount_vnd`, `tuition_fee_vnd`); thời gian lưu UTC, tên trường kết thúc bằng `_at` cho thời điểm và `_on` cho ngày.

## 3. Comment chuyên nghiệp

Nguyên tắc cốt lõi: **comment giải thích vì sao (why), không nhắc lại code làm gì (what)**. Code tốt tự nói lên what; comment dành cho lý do nghiệp vụ, ràng buộc, đánh đổi và cảnh báo mà người đọc không suy ra được từ code.

- **Doc comment cho API công khai là bắt buộc:**
  - Rust: `///` cho hàm/type/module công khai, `//!` ở đầu module. Nội dung gồm một câu tóm tắt, tham số quan trọng, lỗi có thể trả (`# Errors`), điều kiện panic nếu có (`# Panics`) và ví dụ khi cách dùng không hiển nhiên.
  - TypeScript: JSDoc `/** ... */` cho hàm/type export dùng chung, gồm `@param`, `@returns`, `@throws` khi cần.
- **Comment nội dòng** chỉ khi có lý do: quy tắc nghiệp vụ (ví dụ ngưỡng cảnh báo vắng), workaround kèm link issue, ràng buộc hiệu năng/bảo mật, thứ tự thao tác không được đổi.
- **`TODO`/`FIXME` phải có chủ và ngữ cảnh:** `// TODO(owner): ... (#123)` hoặc `// FIXME: ... (issue #123)`. Không để `TODO` trống không biết ai làm, khi nào xong.
- **Không comment-out code.** Code không dùng thì xoá; lịch sử nằm trong git. Không để comment kiểu nhật ký thay đổi ("đã sửa ngày...", "code cũ") trong source.
- **Comment phải sống cùng code:** sửa hành vi thì sửa/xoá comment liên quan trong cùng PR; comment sai còn tệ hơn không có comment.
- Viết câu hoàn chỉnh, đúng ngữ pháp tiếng Anh, thuật ngữ theo bảng mục 5. Không dùng tiếng lóng, không đùa trong comment của code nghiệp vụ/tài chính/bảo mật.
- Không ghi secret, mật khẩu, dữ liệu cá nhân thật của học viên/phụ huynh vào comment, ví dụ hay test fixture.

Ví dụ đạt chuẩn:

```rust
/// Calculates the tuition credit reserved when a student defers a course.
///
/// The credit is prorated by attended sessions and rounded down to whole
/// VND so the center never reserves more than the amount actually paid.
///
/// # Errors
/// Returns [`BillingError::InvalidSessionCount`] when `attended_sessions`
/// exceeds `total_sessions`.
pub fn calculate_reserved_credit(
    tuition_fee_vnd: i64,
    attended_sessions: u32,
    total_sessions: u32,
) -> Result<i64, BillingError> {
    // Business rule: a deferral requested after half of the course keeps
    // only the remaining sessions; see requirements, subsystem 30.
    ...
}
```

Ví dụ không đạt chuẩn: `// tăng biến đếm lên 1`, `// TODO sửa sau`, `// code cũ, đừng xoá`.

## 4. Chuỗi hiển thị và i18n

- Mọi chuỗi người dùng nhìn thấy (nhãn, thông báo, email/SMS mẫu) nằm trong file ngôn ngữ i18n với khoá tiếng Anh (`attendance.absentWarning`), giá trị mặc định tiếng Việt.
- Không nối chuỗi hiển thị bằng cộng chuỗi; dùng placeholder có tên (`{studentName}`) để dịch được và đúng ngữ pháp.
- Định dạng ngày giờ, số tiền theo locale ở tầng hiển thị; backend trả dữ liệu thô (UTC, số nguyên VND).

## 5. Bảng thuật ngữ Việt → Anh

Dùng thống nhất cho định danh code, bảng/cột CSDL, trường API và comment:

| Tiếng Việt | English | Ghi chú |
| --- | --- | --- |
| học viên | student | |
| phụ huynh | parent | |
| giảng viên | teacher | giảng viên chính: lead teacher |
| trợ giảng | teaching assistant | vai trò `TA` |
| chuyên viên vận hành lớp | class coordinator | vai trò `CLASS_COORDINATOR` |
| quản lý đào tạo / giáo vụ trưởng | academic manager | vai trò `ACADEMIC_MANAGER` |
| giám khảo / hội đồng chấm | examiner / examination board | vai trò `EXAMINER` |
| quản trị hệ thống | super admin | vai trò `SUPER_ADMIN` |
| môn học | subject | |
| lĩnh vực đào tạo | training field | |
| khoá học | course | |
| chương / bài giảng | chapter / lesson | |
| lớp học | class | tránh nhầm với từ khoá `class` trong code: dùng `course_class`, `class_id` |
| buổi học / ca học | session | ca dạy của giảng viên: teaching session |
| lịch học | schedule | quy tắc lặp: recurrence rule |
| ghi danh | enrollment | |
| bảo lưu | deferral | học phí bảo lưu: reserved credit |
| chuyển lớp | class transfer | |
| điểm danh | attendance | có mặt: present, vắng: absent, đi muộn: late |
| chấm công | timesheet | check-in/check-out ca dạy: teacher check-in |
| học phí | tuition | phí khoá học: tuition fee |
| giảm giá / mã khuyến mãi | discount / coupon | |
| thanh toán | payment | đơn hàng: order, hoá đơn: invoice |
| bảng lương | payroll | phiếu lương: payslip |
| bậc lương | salary grade | thù lao ca dạy: session pay |
| cơ sở / chi nhánh | campus | |
| phòng học | classroom | trùng lịch phòng: room schedule conflict |
| học bù | make-up session | dạy bù: make-up teaching |
| dạy thay | substitute teaching | yêu cầu dạy thay: substitute request |
| lịch rảnh | availability | |
| bài tập | assignment | bài tập về nhà: homework |
| bài nộp | submission | |
| chấm điểm | grading | tiêu chí chấm: rubric |
| sổ điểm | gradebook | |
| ngân hàng câu hỏi | question bank | đề thi: quiz/exam, lượt làm bài: attempt |
| đồ án tốt nghiệp | capstone project | bảo vệ đồ án: capstone defense |
| chứng chỉ | certificate | xác minh chứng chỉ: certificate verification |
| học liệu | learning material | giáo trình: textbook/curriculum |
| sổ liên lạc điện tử | parent digest | nhận xét gửi phụ huynh: coordinator note |
| hồ sơ chăm sóc học viên | student care log | nguy cơ bỏ học: churn risk |
| sự cố buổi học | session incident | |
| thông báo | notification | thông báo khẩn cả lớp: class broadcast |
| hợp đồng đào tạo | training contract | |
| đánh giá buổi học | session evaluation | |
| khoang lái lớp học | live class cockpit | |
| sổ tay sư phạm | pedagogical notes | |
| học kỳ / kỳ học | term | |
| sĩ số | class size | ghế ngồi còn trống: available seat |

Thuật ngữ mới phát sinh khi triển khai phải bổ sung vào bảng này trong cùng PR giới thiệu thuật ngữ đó.

## 6. Commit, branch, pull request, issue

- Commit message viết tiếng Anh theo Conventional Commits: `feat(attendance): add QR check-in for class sessions`, `fix(billing): prevent duplicate webhook enrollment`, `docs(adr): record Rust backend decision`. Một commit một thay đổi logic; không commit code chưa biên dịch được lên nhánh chính.
- Tên nhánh tiếng Anh `kebab-case` kèm loại việc: `feat/qr-attendance`, `fix/webhook-idempotency`, `docs/conventions`.
- Tiêu đề PR tiếng Anh ngắn gọn như commit; nội dung PR có thể tiếng Việt, bắt buộc có: mục đích, phạm vi thay đổi, cách kiểm thử, issue liên quan, ảnh chụp nếu đổi giao diện.
- Issue có thể viết tiếng Việt cho rõ nghiệp vụ; tiêu đề giữ tiền tố giai đoạn (`[GĐ3]`, `[App]`) như các issue hiện có.
- Không merge khi CI đỏ, trừ quyết định rõ ràng của chủ dự án kèm ghi nhận lý do trong PR.

## 7. Công cụ ép tuân thủ

- Rust: `rustfmt` (định dạng), `clippy --all-targets -- -D warnings` trong CI với cấu hình lint phỏng theo [BeautifulRust](https://github.com/morganlinton/BeautifulRust) (MIT) ở `backend/clippy.toml` + khối `[lints]` trong `backend/Cargo.toml` — cấm `unwrap()` ngoài test, tham số `bool`, cast `as` mất thông tin, `unsafe` thiếu `// SAFETY:`, suppress thiếu `reason`, `dbg!`/`todo!` sót; lint kiểu thư viện (`missing_docs` từng trường, `#[non_exhaustive]`) nới cho crate ứng dụng kèm lý do ghi tại chỗ, bật lại ở crate thư viện dùng chung. Quy tắc Rust idiomatic đầy đủ ở [`backend-rules.md`](../03-backend-data/backend-rules.md) mục 13.
- TypeScript/Vue: ESLint (quy tắc đặt tên, cấm biến không dùng) và Prettier; typecheck bắt buộc trong CI.
- Kiểm tra tự động trong CI cho cả ba bề mặt (web, desktop, mobile) và backend; PR không đạt định dạng/lint/test thì không merge.
- Checklist review PR gồm: đặt tên đúng thuật ngữ mục 5, comment giải thích vì sao, doc comment cho API công khai mới, không còn `TODO` vô chủ, chuỗi hiển thị đi qua i18n, mã lỗi tiếng Anh.
