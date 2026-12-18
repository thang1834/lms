# Yêu Cầu Phi Chức Năng (NFR) — LMS Center Platform

> Yêu cầu phi chức năng đo được cho toàn hệ thống. Mỗi mục có chỉ tiêu, cách
> đo và giai đoạn áp dụng; chỉ tiêu là mục tiêu thiết kế để kiểm chứng, không
> phải số liệu vận hành thật (hệ thống chưa deploy, chưa có số đo vận hành thật). Liên quan:
> [`design-principles.md`](../02-design-frontend/design-principles.md),
> [`backend-rules.md`](../03-backend-data/backend-rules.md),
> [`security-rules.md`](../04-security-privacy/security-rules.md),
> [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md),
> [`observability-and-slo.md`](../06-operations-customers/observability-and-slo.md),
> [`coding-readiness-checklist.md`](../05-quality-process/coding-readiness-checklist.md).
>
> Cập nhật: 16/12/2026.

## 1. Hiệu năng

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| API đọc p95 < 300ms, API ghi p95 < 800ms ở tải trung tâm điển hình | Metric độ trễ theo endpoint trên staging/production | GĐ1 trở đi |
| Điểm danh một lớp 40 học viên hoàn tất một lần gửi < 2 giây | Kiểm thử tải luồng điểm danh giờ cao điểm | GĐ3 |
| Tạo hàng loạt 500 học viên từ Excel có báo lỗi từng dòng, không treo request | Kiểm thử import lớn, xử lý nền khi vượt ngưỡng | GĐ2 |
| Dashboard LCP < 2,5s trên mạng 4G | Đo hiệu năng giao diện trang chính | MVP |
| Danh sách lớn phân trang phía máy chủ, mặc định 20 dòng/trang | Review API/UI; kiểm thử danh sách hàng nghìn bản ghi | Mọi giai đoạn |

## 2. Khả dụng và độ tin cậy

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| Sẵn sàng mục tiêu 99,5% giờ vận hành trung tâm (MVP), nâng dần theo SLO | Theo dõi uptime và trang trạng thái | MVP trở đi |
| Lỗi gọi dịch vụ ngoài không làm sập luồng chính | Timeout/retry/circuit breaker; kiểm thử giả lập lỗi nhà cung cấp | Khi tích hợp |
| Job nền thất bại được thử lại và cảnh báo, không mất việc | Hàng đợi bền vững, dead letter, metric tồn đọng | GĐ1 trở đi |
| Webhook thanh toán xử lý lại không nhân đôi tác dụng | Kiểm thử idempotency và đối soát | GĐ8, hợp đồng chốt GĐ1 |

## 3. Khả năng mở rộng

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| Tiến trình backend không trạng thái, chạy nhiều bản sao sau load balancer khi cần | Kiểm tra phiên/job dựa cơ sở dữ liệu | GĐ1 thiết kế |
| Truy vấn danh sách chính có chỉ mục, không N+1 | `EXPLAIN` truy vấn chính; log truy vấn chậm | Mọi giai đoạn |
| Cách ly dữ liệu đa trung tâm (ADR-0011) | Mọi truy vấn/xuất dữ liệu kiểm tra `center_id`; kiểm thử hai trung tâm không truy cập chéo được dữ liệu, kể cả qua IDOR/export/bulk | GĐ1 thiết kế, mọi giai đoạn kiểm thử |

## 4. Bảo mật

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| Không còn lỗi bảo mật mức cao/nghiêm trọng khi phát hành | Checklist [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md) trên môi trường thử | Mọi phát hành |
| 2FA cho SUPER_ADMIN/Giáo vụ; rate limit đăng nhập/OTP/quên mật khẩu | Kiểm thử auth/brute force | GĐ1 |
| Mọi truy cập bản ghi theo id kiểm tra phạm vi quyền | Kiểm thử IDOR/BOLA theo vai trò | Mọi giai đoạn |
| Bí mật không nằm trong repo/log; quét secret trong CI | Quét tự động + review | GĐ1 trở đi |

## 5. Accessibility và tương thích

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| WCAG 2.1 AA cho luồng chính | Kiểm tra tự động + bàn phím/trình đọc màn hình | MVP trở đi |
| Responsive 360/768/1280/1920px không vỡ bố cục | Kiểm tra điểm ngắt + regression ảnh chụp | Mọi màn hình |
| Trình duyệt/thiết bị hỗ trợ ghi rõ và kiểm thử | Danh sách hỗ trợ trong tài liệu UI; kiểm thử thiết bị thật cho mobile | MVP trở đi |
| App desktop/mobile cũ dùng API tối thiểu hai bản phát hành gần nhất | Kiểm thử tương thích ngược hợp đồng API | Khi có app |

## 6. Sao lưu, khôi phục và dữ liệu

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| Sao lưu cơ sở dữ liệu hằng ngày, giữ bản theo chính sách lưu trữ | Nhật ký sao lưu tự động | Trước vận hành thật |
| Diễn tập khôi phục định kỳ trên staging, đo thời gian khôi phục | Biên bản diễn tập | Trước vận hành thật, lặp lại định kỳ |
| Xuất dữ liệu cá nhân và xoá theo yêu cầu đúng quy trình riêng tư | Kịch bản kiểm tra privacy | Khi có dữ liệu thật |

## 7. Quan trắc và chi phí

| Chỉ tiêu | Cách đo | Giai đoạn |
| --- | --- | --- |
| Mọi request truy vết được bằng request-id xuyên log/metric/trace | Kiểm tra mẫu request trên staging | GĐ1 trở đi |
| Cảnh báo khi tỉ lệ lỗi, độ trễ, tồn đọng job vượt ngưỡng | Diễn tập cảnh báo | Trước vận hành thật |
| Chi phí máy chủ/SMS/Zalo/AI/lưu trữ có ngân sách và cảnh báo vượt | Báo cáo chi phí hằng tháng | Khi tích hợp dịch vụ trả phí |

## 8. Kiểm chứng NFR

- NFR của giai đoạn nào phải có bằng chứng kiểm chứng trong nghiệm thu giai
  đoạn đó: báo cáo kiểm thử tải, kết quả kiểm thử bảo mật, biên bản diễn
  tập khôi phục, ảnh chụp responsive/accessibility.
- Chỉ tiêu không đạt phải ghi thành rủi ro/việc theo dõi có chủ sở hữu trong
  [`risk-register.md`](../06-operations-customers/risk-register.md), không hạ chỉ tiêu lặng lẽ.
