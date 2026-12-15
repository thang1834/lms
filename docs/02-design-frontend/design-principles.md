# Nguyên Tắc Thiết Kế Toàn Hệ Thống — LMS Center Platform

> Tài liệu này tập hợp các nguyên tắc thiết kế xuyên suốt sản phẩm, UI/UX,
> backend, dữ liệu, bảo mật và vận hành. Mỗi nguyên tắc kèm hệ quả thực tế
> và cách kiểm chứng, để quyết định thiết kế không dựa cảm tính. Chi tiết
> triển khai nằm ở [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md),
> [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md),
> [`backend-rules.md`](../03-backend-data/backend-rules.md),
> [`database-rules.md`](../03-backend-data/database-rules.md),
> [`security-rules.md`](../04-security-privacy/security-rules.md) và
> [`nonfunctional-requirements.md`](../05-quality-process/nonfunctional-requirements.md).
>
> Cập nhật: 16/12/2026. Trạng thái: áp dụng từ khi bắt đầu code; thay đổi
> nguyên tắc phải qua ADR hoặc quyết định ghi trong issue.

## 1. Nguyên tắc sản phẩm

| Nguyên tắc | Hệ quả thực tế | Kiểm chứng |
| --- | --- | --- |
| Giải quyết nỗi đau vận hành thật trước | MVP GĐ0–GĐ3 + thông báo tối thiểu; tính năng P2 không chen vào MVP | Phạm vi issue giai đoạn; nghiệm thu MVP |
| Một nguồn chân lý cho mỗi loại thông tin | Kế hoạch ở Project/issues, yêu cầu ở SRS, hợp đồng API ở OpenAPI khi có code, dữ liệu nghiệp vụ ở PostgreSQL | Không có bản sao roadmap/mẫu biểu mâu thuẫn trong repo |
| Không bịa dữ liệu, không giả lập thành công | Trạng thái rỗng/lỗi hiển thị đúng; số liệu mẫu ghi rõ là mẫu | Review UI/API; kiểm thử trạng thái |
| Tiếng Việt cho người dùng, tiếng Anh cho code | Chuỗi hiển thị qua i18n; định danh/comment/mã lỗi tiếng Anh | Lint/review; danh mục mã lỗi |
| Quyết định chưa chốt ghi câu hỏi mở; quyết định đã chốt ghi ADR | Đa trung tâm, email + Zalo OA, Casso, YouTube unlisted, AI đa nhà cung cấp, quyền TA cốt lõi đã chốt ở ADR-0011 và không tự đổi trong code; câu hỏi còn lại không tự quyết | ADR-0011; checklist sẵn sàng code mục 2 |

## 2. Nguyên tắc UI/UX

| Nguyên tắc | Hệ quả thực tế | Kiểm chứng |
| --- | --- | --- |
| Một design system, ba nền tảng | Component dùng chung `packages/ui`, khác biệt nền tảng qua lớp `platform` | Storybook; review component mới |
| Thao tác thường xuyên ≤ 3 cú nhấp | Điểm danh, chấm bài, duyệt đơn, thu tiền tới nhanh từ màn hình vai trò | Kịch bản UAT theo vai trò |
| Không dùng màu làm tín hiệu duy nhất | Trạng thái luôn kèm chữ/biểu tượng | Kiểm tra accessibility |
| Đủ bốn trạng thái màn hình | Tải, rỗng, lỗi, có dữ liệu cho mọi màn hình dữ liệu | Checklist duyệt thiết kế |
| Bảng quản trị nhất quán | Mặc định 20 dòng/trang, lọc/sắp xếp/chọn hàng/hành động theo quy tắc bảng | Kiểm thử component bảng |
| Accessibility là yêu cầu, không phải trang trí | WCAG 2.1 AA, bàn phím, focus rõ, giảm chuyển động | Kiểm tra tự động + thủ công luồng chính |

## 3. Nguyên tắc backend và kiến trúc

| Nguyên tắc | Hệ quả thực tế | Kiểm chứng |
| --- | --- | --- |
| Modular monolith, Clean Architecture thực dụng (ADR-0010) | Vertical slice theo domain, phụ thuộc hướng vào trong, không lớp thừa | Review ranh giới module |
| Một API cho web/desktop/mobile | `/api/v1` tương thích ngược, app cũ dùng được tối thiểu hai bản phát hành | Kiểm thử hợp đồng API |
| Thiết kế cho lỗi và xử lý lại | Idempotency cho thanh toán/ghi danh/webhook/job; transaction theo use case | Kiểm thử race/idempotency |
| Đo được mới tối ưu | Log/metric/tracing từ GĐ1; tối ưu dựa số đo | Dashboard quan trắc, kiểm thử tải |
| Không tách dịch vụ vì phong trào | Chỉ tách khi có bằng chứng tải hoặc nhu cầu triển khai độc lập | ADR khi đề xuất tách |

## 4. Nguyên tắc dữ liệu

| Nguyên tắc | Hệ quả thực tế | Kiểm chứng |
| --- | --- | --- |
| PostgreSQL là nguồn chân lý | Cache chỉ tăng tốc đọc; trạng thái nghiệp vụ không nằm ở bộ nhớ tiến trình | Review thiết kế; kiểm thử khôi phục |
| Ràng buộc ở cơ sở dữ liệu khi có thể | Unique/check/exclusion cho trùng lịch, tiền, điểm | Kiểm thử tích hợp với PostgreSQL thật |
| Audit và soft delete mặc định | Mọi bảng nghiệp vụ có audit fields, không xoá cứng dữ liệu nghiệp vụ | Kiểm tra migration/schema |
| Tiền và thời gian không mơ hồ | Tiền số nguyên/`numeric`, thời gian UTC hiển thị Asia/Ho_Chi_Minh | Kiểm thử biên tiền/giờ |
| Migration không sửa bản đã phát hành | Thay đổi bằng migration mới, chạy thử trên bản sao dữ liệu | CI và quy trình phát hành |

## 5. Bảo mật theo thiết kế (security by design)

| Nguyên tắc | Hệ quả thực tế | Kiểm chứng |
| --- | --- | --- |
| Quyền tối thiểu và theo phạm vi | RBAC resource × action × phạm vi dữ liệu; chống IDOR trả 404 ngoài phạm vi | Ma trận phân quyền; kiểm thử IDOR |
| Không tin dữ liệu từ client | Kiểm tra hình thức ở DTO, nghiệp vụ ở service, ràng buộc ở DB | Kiểm thử validation/mass assignment |
| Bí mật không nằm trong repo/log | Biến môi trường/kho bí mật; log che dữ liệu nhạy cảm | Quét secret trong CI; review log |
| Hành động nhạy cảm có dấu vết | Audit log cho phân quyền, học phí, lương, xuất dữ liệu | Kiểm tra audit trong UAT |
| Kiểm thử bảo mật là cổng phát hành | Checklist OWASP/hunt-* chạy trên môi trường thử, lỗi cao chặn phát hành | [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md) |

## 6. Nguyên tắc vận hành

| Nguyên tắc | Hệ quả thực tế | Kiểm chứng |
| --- | --- | --- |
| Kiểm chứng trực tiếp trước khi tuyên bố | CI xanh/deploy xong chỉ khi kiểm tra đúng commit/run/artifact đã kết thúc | Quy trình git/review và deployment |
| Sao lưu chưa diễn tập coi như chưa có | Diễn tập khôi phục định kỳ trên staging | Biên bản diễn tập |
| Chi phí là yêu cầu thiết kế | Ngân sách máy chủ, SMS/Zalo, AI, lưu trữ; cảnh báo vượt ngưỡng | Báo cáo chi phí vận hành |
| Hỗ trợ được khi có sự cố | Runbook, trang trạng thái, nhật ký đủ truy vết bằng request-id | Diễn tập sự cố |
