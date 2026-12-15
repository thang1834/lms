# Rà Soát Liên Bộ Phận Và Cải Thiện — LMS Center Platform

> Rà soát bộ tài liệu dưới góc nhìn các vai trò/bộ phận trong một công ty
> ngày 16/12/2026. Mục đích: ghi nhận điểm cần cải thiện ngoài kỹ thuật thuần
> tuý (kinh doanh, người dùng thật, vận hành tổ chức, bằng chứng kiểm chứng)
> và biến chúng thành việc có chủ, có giai đoạn. Chưa chốt thì ghi câu hỏi
> mở, không tự suy diễn thành quy tắc code.

## 1. Ban giám đốc / Kinh doanh

- [ ] Mô hình giá/gói dịch vụ khi bán cho nhiều trung tâm: tính theo học
  viên, lớp, cơ sở hay gói cố định; giới hạn từng gói; dùng thử; nâng/hạ gói.
- [ ] Phân khúc học viên chính (trẻ em, học sinh, sinh viên, người đi làm)
  vì ảnh hưởng vai trò phụ huynh, điểm danh, học phí, nội dung và pháp lý.
- [ ] Chỉ số thành công kinh doanh: chuyển đổi học thử, giữ chân học viên,
  doanh thu/lớp, công nợ quá hạn, chi phí phục vụ mỗi trung tâm.

## 2. Sản phẩm (Product)

- [ ] Bằng chứng ưu tiên từ người dùng thật cho danh mục 90 tính năng để
  tránh MVP phình to; ghi nguồn bằng chứng vào issue tính năng.
- [ ] Persona và hành trình người dùng theo từng vai trò, kèm phỏng vấn/khảo
  sát trung tâm mẫu trước GĐ3.
- [ ] Tiêu chí loại bỏ/hoãn tính năng, không chỉ tiêu chí thêm vào.

## 3. Thiết kế UX/UI

- [ ] Prototype tương tác cho luồng chính (ghi danh, điểm danh, thu học phí,
  xem điểm) kiểm thử với giáo viên/phụ huynh/học viên trước khi code màn hình.
- [ ] Bộ microcopy chuẩn: thông báo, lỗi, trạng thái rỗng, xác nhận hành
  động nguy hiểm, nội dung Zalo/email.
- [ ] Kiểm thử khả dụng với phụ huynh/người dùng ít rành công nghệ.

## 4. Frontend

- [ ] Chốt thư viện quản lý state, form/schema validation và component
  catalog (Storybook hoặc tương đương) trong `packages/ui`.
- [ ] Component chuẩn mẫu cho bảng, biểu mẫu, trang chi tiết để sao chép một kiểu.
- [ ] Ngân sách hiệu năng đo được theo loại trang (Core Web Vitals, dung
  lượng bundle) trong CI.

## 5. Backend / Kiến trúc

- [ ] Catalog sự kiện domain và quy tắc đặt tên sự kiện cho outbox/job.
- [ ] Chính sách lưu trữ/xoá theo loại dữ liệu: audit, file, video, ghi âm,
  dữ liệu học viên đã thôi học.
- [ ] Ước lượng quy mô thật: số trung tâm, học viên, buổi học/ngày, QPS giờ
  điểm danh/ghi danh để chốt hạ tầng và chỉ tiêu NFR.

## 6. QA / Kiểm thử

- [ ] Chiến lược dữ liệu kiểm thử: dữ liệu mẫu ẩn danh, seed theo vai trò,
  dữ liệu biên; cấm dùng dữ liệu thật ở môi trường thấp.
- [ ] Môi trường staging giống production và quy tắc truy cập.
- [ ] Chốt mức OWASP ASVS mục tiêu và thời điểm kiểm thử xâm nhập độc lập.

## 7. Bảo mật / Pháp lý / Quyền riêng tư

- [ ] Threat model riêng cho tính năng nhạy cảm: thanh toán, điểm danh QR,
  video, AI, tài khoản phụ huynh, tạo hàng loạt tài khoản.
- [ ] Chính sách dữ liệu trẻ em/học viên, đồng ý phụ huynh, hợp đồng đào
  tạo, hoá đơn điện tử, hoàn tiền, bảo lưu/chuyển học phí.
- [ ] Chốt quyền TA còn lại và giới hạn phiên/thiết bị đồng thời trước GĐ1.

## 8. DevOps / Vận hành

- [ ] Ước lượng chi phí hạ tầng theo quy mô và ngưỡng cảnh báo chi phí.
- [ ] Người trực, kênh cảnh báo, thời gian phản hồi sự cố, lịch diễn tập
  khôi phục sao lưu.
- [ ] Tài khoản nhà phát triển và quy trình xét duyệt App Store/Google Play.

## 9. Dữ liệu / AI

- [ ] Bộ dữ liệu đánh giá chất lượng AI chấm code/tutor, giới hạn chi phí
  theo trung tâm, quy tắc dữ liệu được gửi ra nhà cung cấp.
- [ ] Từ điển chỉ số báo cáo thống nhất giữa các bộ phận.

## 10. Chăm sóc khách hàng / Đào tạo / Bán hàng

- [ ] Gói onboarding trung tâm mới: nhập dữ liệu, đào tạo, kiểm tra trước
  khai trương, người phụ trách.
- [ ] Tài liệu bán hàng/demo và kịch bản chuyển đổi từ Excel/phần mềm cũ.
- [ ] SLA hỗ trợ theo mức độ sự cố và kênh tiếp nhận.

## 11. Quản lý dự án

- [ ] Ước lượng effort, lịch mốc và người chịu trách nhiệm từng giai đoạn.
- [ ] RACI: quyết sản phẩm, duyệt bảo mật, duyệt phát hành, trực vận hành.
- [ ] Kiểm chứng trực tiếp Project #12 sau mỗi đợt bổ sung tính năng/API
  (số lượng, trạng thái, trường dữ liệu) trước khi báo hoàn thành.

## 12. Ưu tiên cao nhất

1. Phân khúc học viên và mô hình giá đa trung tâm.
2. Prototype kiểm thử người dùng cho luồng chính.
3. Ước lượng quy mô và chi phí hạ tầng.
4. Chính sách hoàn tiền, bảo lưu và dữ liệu trẻ em.
5. Gói onboarding và SLA hỗ trợ.
