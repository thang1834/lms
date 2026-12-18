# Checklist Sẵn Sàng Trước Khi Code — LMS Center Platform

> Cổng kiểm tra (gate) trước khi bắt đầu từng giai đoạn phát triển. Mục đích:
> không code khi quyết định nền tảng còn mở, tài liệu bắt buộc chưa đủ, hoặc
> môi trường/CI chưa sẵn sàng — tránh viết lại và tranh cãi phạm vi giữa chừng.
> Liên quan: [`requirements.md`](../01-product/requirements.md),
> [`architecture.md`](../03-backend-data/architecture.md), [`backend-rules.md`](../03-backend-data/backend-rules.md),
> [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md),
> [`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md),
> [`risk-register.md`](../06-operations-customers/risk-register.md). Kế hoạch và trạng thái theo dõi ở
> GitHub Project #12 và các issue của repo.
>
> Cập nhật: 16/12/2026. Trạng thái hiện tại: **chưa code**; chỉ bắt đầu khi
> chủ dự án yêu cầu và cổng của giai đoạn tương ứng đạt.

## 1. Nguyên tắc cổng giai đoạn

- Mỗi giai đoạn (GĐ0–GĐ9, desktop, mobile) có cổng bắt đầu riêng; không
  nhảy giai đoạn khi phụ thuộc chưa xong, trừ quyết định tường minh của
  chủ dự án ghi vào issue giai đoạn.
- Hạng mục "chặn" (blocking) chưa đạt thì không bắt đầu code giai đoạn;
  hạng mục "không chặn" được ghi thành việc theo dõi có chủ sở hữu và hạn.
- Mọi quyết định chốt tại cổng ghi thành ADR hoặc comment chốt trong issue
  giai đoạn, không chỉ trao đổi miệng/chat.

## 2. Quyết định còn mở phải chốt trước GĐ0/GĐ1

Đã chốt 16/12/2026 theo
[ADR-0011](../adr/0011-product-and-integration-decisions.md):

- [x] Đa trung tâm (multi-tenant): dữ liệu có `center_id`/tenant scope và
      cách ly giữa trung tâm ngay từ đầu; MVP vận hành 1 trung tâm.
- [x] Quyền TA đã chốt phần cốt lõi trong ma trận RBAC
      ([`rbac-permission-matrix.md`](../04-security-privacy/rbac-permission-matrix.md)): điểm danh
      thay giáo viên, chấm bài, xem điểm trong lớp phụ trách. Quyền TA khác
      vẫn chờ duyệt, không tự mở rộng.
- [x] Kênh thông báo thật đầu tiên cho MVP: email và Zalo OA; SMS/push sau.
- [x] Webhook thanh toán: Casso (hợp đồng idempotency/đối soát chốt sớm ở
      GĐ1, triển khai tài chính ở giai đoạn sau).
- [x] Video học tập: YouTube unlisted trước, tự host sau qua adapter nguồn
      video.
- [x] AI chấm code qua adapter đa nhà cung cấp Gemini/Muse/custom
      provider, cấu hình chọn provider, giới hạn chi phí và dữ liệu gửi ra
      ngoài.
- [ ] Đối tượng học viên chính (trẻ em, phổ thông, sinh viên/người đi làm,
      đào tạo nghề/IT) để lọc tính năng theo mô hình trung tâm.
- [ ] Lịch trình và nhân sự từng giai đoạn; người duyệt nghiệm thu MVP.

## 3. Tài liệu bắt buộc trước khi code

- [ ] SRS và tính năng bổ sung 32–103 đã đồng bộ số liệu
      ([`requirements.md`](../01-product/requirements.md)).
- [ ] Kiến trúc, ERD, ADR-0001–0010 còn hiệu lực và không mâu thuẫn
      ([`architecture.md`](../03-backend-data/architecture.md), [`adr/`](../adr/)).
- [ ] Danh mục 410 hàng endpoint (406 method+path duy nhất) và mã lỗi
      ([`api-specification.md`](../03-backend-data/api-specification.md),
      [`api-error-codes.md`](../03-backend-data/api-error-codes.md)).
- [ ] Quy tắc backend/frontend/UI, database, bảo mật, phân quyền
      ([`backend-rules.md`](../03-backend-data/backend-rules.md),
      [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md),
      [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md),
      [`database-rules.md`](../03-backend-data/database-rules.md),
      [`security-rules.md`](../04-security-privacy/security-rules.md),
      [`rbac-permission-matrix.md`](../04-security-privacy/rbac-permission-matrix.md)).
- [ ] Nguyên tắc thiết kế, truy vết functional requirement và NFR đo được
      ([`design-principles.md`](../02-design-frontend/design-principles.md),
      [`functional-requirements-index.md`](../01-product/functional-requirements-index.md),
      [`nonfunctional-requirements.md`](../05-quality-process/nonfunctional-requirements.md)).
- [ ] Thuật ngữ Việt→Anh thống nhất ([`glossary.md`](../01-product/glossary.md)).
- [ ] Tiêu chí nghiệm thu MVP và kịch bản UAT
      ([`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md)).
- [ ] Quy trình Git/review/CI ([`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md)).
- [ ] Sơ đồ kiến trúc và luồng đăng nhập/ghi danh/thanh toán bằng Mermaid
      trong [`architecture.md`](../03-backend-data/architecture.md) và
      [`user-flows.md`](../01-product/user-flows.md) khớp với tài liệu chữ.

## 4. Môi trường và công cụ

- [ ] Phiên bản chốt: Rust toolchain, Node, PostgreSQL 16, trình quản lý gói
      frontend; ghi vào tài liệu môi trường và kiểm tra tự động khi khởi động.
- [ ] Monorepo khởi tạo đúng cấu trúc `backend/`, `apps/web|desktop|mobile`,
      `packages/ui|api-client|shared` (GĐ1), task runner `just` chạy được
      các lệnh dev/migrate/test/build.
- [ ] Docker Compose cho PostgreSQL và dịch vụ phụ trợ ở máy dev; biến môi
      trường mẫu `.env.example` chỉ chứa tên biến, không secret thật.
- [ ] Máy quản trị Windows: quy trình chạy tay bằng PowerShell 5.1 ghi đầy
      đủ một lệnh mỗi dòng, không giả định thư mục/branch hiện tại, nêu kết
      quả kỳ vọng (theo [`git-and-review-rules.md`](../05-quality-process/git-and-review-rules.md)).
- [ ] Kho bí mật cho staging/production; không dùng chung secret dev.

## 5. CI và kiểm chứng

- [ ] CI chạy fmt/clippy `--all-targets -- -D warnings` (cấu hình lint
      BeautifulRust ở `backend/clippy.toml` + `[lints]`, quy tắc mục 13
      backend-rules)/kiểm thử backend, type-check/lint/kiểm thử
      frontend theo khu vực thay đổi; kiểm thử đầy đủ trước phát hành.
- [ ] Chỉ tuyên bố CI xanh/merge được khi đã kiểm chứng trực tiếp run đã
      kết thúc, đúng commit đầu nhánh và kết luận của run đó — không dựa
      báo cáo gián tiếp.
- [ ] Kiểm thử tích hợp backend dùng PostgreSQL thật; dữ liệu thử dựng bằng
      seed/factory, không dùng dữ liệu học viên thật.
- [ ] Kiểm tra link tài liệu và đồng bộ OpenAPI/client trong CI khi đã có code.

## 6. Dữ liệu thử và nghiệm thu

- [ ] Bộ dữ liệu thử chuẩn: 1 trung tâm, 2 cơ sở, đủ 8 vai trò, lớp
      offline/online/hybrid, học viên có/không phụ huynh, ca trùng lịch để
      kiểm tra chống trùng.
- [ ] Kịch bản UAT theo vai trò chạy được trên dữ liệu thử
      ([`mvp-acceptance-criteria.md`](../01-product/mvp-acceptance-criteria.md)).
- [ ] Mẫu Excel import học viên/lớp và dữ liệu lỗi mẫu để kiểm tra báo lỗi
      từng dòng ([`data-migration-and-import.md`](../06-operations-customers/data-migration-and-import.md)).

## 7. Tiêu chí bắt đầu từng giai đoạn

| Giai đoạn | Điều kiện bắt đầu tối thiểu |
| --- | --- |
| GĐ0 | Quyết định mục 2 đã chốt hoặc ghi rõ hoãn kèm ảnh hưởng; docs mục 3 đủ |
| GĐ1 | Monorepo, CI, môi trường mục 4–5 sẵn sàng; ma trận RBAC và mã lỗi đã duyệt |
| GĐ2 | Auth/RBAC GĐ1 nghiệm thu; mẫu import và dữ liệu nền chốt |
| GĐ3 | Dữ liệu nền GĐ2 ổn định; quy tắc xếp lịch/chống trùng và điểm danh chốt |
| GĐ4–GĐ9 | Giai đoạn phụ thuộc nghiệm thu; tích hợp ngoài liên quan đã chọn nhà cung cấp |
| Desktop/Mobile | API MVP ổn định, spike Tauri 2 đạt tiêu chí (push/camera/ghi âm/token/build iOS) hoặc chốt Capacitor dự phòng |

## 8. Việc cấm trước khi qua cổng

- Không code tính năng ngoài phạm vi giai đoạn đã chốt.
- Không tự quyết các câu hỏi mở còn lại mục 2 trong code/migration; sáu
  quyết định ADR-0011 phải được tôn trọng trong schema/RBAC/tích hợp.
- Không đưa secret thật, dữ liệu học viên thật vào repo hoặc môi trường dev.
- Không tuyên bố hoàn thành giai đoạn khi chưa kiểm chứng trực tiếp kết quả
  kiểm thử/CI và nghiệm thu theo tiêu chí đã ghi.

## 9. Cổng chất lượng UI / Backend / Bảo mật

### 9.1 Trước khi code

- [ ] UI: design tokens, quy tắc component, accessibility và responsive đã
      chốt trong [`ui-design-rules.md`](../02-design-frontend/ui-design-rules.md) và
      [`frontend-requirements.md`](../02-design-frontend/frontend-requirements.md); danh sách
      trình duyệt/thiết bị hỗ trợ đã ghi rõ.
- [ ] Backend: kiến trúc module, hợp đồng API, quy tắc dữ liệu và hiệu năng
      mục tiêu đã chốt trong [`backend-rules.md`](../03-backend-data/backend-rules.md) và
      [`database-rules.md`](../03-backend-data/database-rules.md).
- [ ] Bảo mật: mô hình đe dọa, ma trận phân quyền và kế hoạch kiểm thử bảo
      mật đã có trong [`security-rules.md`](../04-security-privacy/security-rules.md),
      [`rbac-permission-matrix.md`](../04-security-privacy/rbac-permission-matrix.md) và
      [`security-testing-plan.md`](../04-security-privacy/security-testing-plan.md).

### 9.2 Trước phát hành mỗi giai đoạn

- [ ] UI: kiểm tra accessibility, responsive các điểm ngắt, trạng thái
      tải/rỗng/lỗi, hiệu năng giao diện và tương thích trình duyệt/thiết bị
      theo danh sách hỗ trợ; regression ảnh chụp màn hình quan trọng đạt.
- [ ] Backend: kiểm thử tải luồng cao điểm của giai đoạn, kiểm thử hợp đồng
      API/OpenAPI, diễn tập sao lưu/khôi phục, quan trắc và cảnh báo hoạt
      động trên staging.
- [ ] Bảo mật: chạy checklist kiểm thử bảo mật của giai đoạn trên môi
      trường thử với dữ liệu thử; không còn lỗi mức cao/nghiêm trọng chưa
      sửa; lỗi trung bình có kế hoạch sửa và chủ sở hữu rõ ràng.
- [ ] Chỉ tuyên bố đạt cổng khi có bằng chứng kiểm chứng trực tiếp: run CI
      đã kết thúc đúng commit, báo cáo kiểm thử, ảnh chụp/bản ghi nghiệm thu.


## Bổ sung từ review liên phòng ban

Trước khi mở rộng: chốt cắt MVP theo bằng chứng người dùng, ước lượng effort/lịch mốc/RACI, kiểm chứng Project #12, dữ liệu kiểm thử ẩn danh và môi trường staging giống production.


## Ước lượng, lịch mốc và RACI đã chốt (16/12/2026)

Ước lượng theo giai đoạn bằng điểm tương đối; chốt lịch mốc sau GĐ1 khi có
tốc độ thật, không hứa ngày phát hành trước dữ liệu tốc độ. RACI: chủ dự án
quyết sản phẩm/giá/phát hành, Tech Lead quyết kiến trúc, QA duyệt chất lượng,
DevOps trực vận hành, CS phụ trách onboarding/hỗ trợ.
