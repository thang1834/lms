# Triển khai và Vận hành (Deployment and Operations)

Tài liệu này quy định cách đưa LMS Center Platform từ mã nguồn lên các môi
trường, cách quay lui khi phát hành lỗi, cách sao lưu/khôi phục và cách xử lý
sự cố thường gặp. Mục đích là để một lần phát hành luôn trả lời được bốn câu
hỏi: **đã phát hành đúng commit nào, artifact nào đang chạy, kiểm chứng bằng
gì, và quay lui bằng cách nào** — không tuyên bố "đã deploy xong" chỉ vì lệnh
deploy kết thúc không lỗi.

**Phạm vi.** Áp dụng cho backend Rust (Axum + Tokio + sqlx + PostgreSQL,
modular monolith theo [ADR-0010](../adr/0010-pragmatic-clean-architecture.md)),
web Nuxt 4, desktop/mobile Tauri 2 và các tiến trình worker. Tài liệu này là
thiết kế đích: đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026),
chưa có môi trường đang chạy; mọi tên biến, ngưỡng và quy trình dưới đây là
quy ước sẽ áp dụng từ GĐ0–GĐ1 của MVP (GĐ0–GĐ3 cộng thông báo tối thiểu),
không phải mô tả hệ thống hiện hữu. Kế hoạch và trạng thái theo dõi ở
[GitHub Project #12](https://github.com/users/thang1834/projects/12) và các
issue của repo.

**Tài liệu liên quan:** [kiến trúc](../03-backend-data/architecture.md),
[quy tắc backend](../03-backend-data/backend-rules.md), [đặc tả API](../03-backend-data/api-specification.md),
[quan trắc và SLO](../06-operations-customers/observability-and-slo.md),
[tích hợp bên ngoài](../03-backend-data/external-integrations.md),
[di trú và nhập dữ liệu](../06-operations-customers/data-migration-and-import.md),
[kế hoạch kiểm thử](../05-quality-process/test-plan.md), [quy ước mã nguồn](../05-quality-process/conventions.md).

> Nguyên tắc xuyên suốt: định danh và comment trong code viết tiếng Anh,
> chuỗi hiển thị cho người dùng viết tiếng Việt qua i18n (xem
> [conventions.md](../05-quality-process/conventions.md)). Tài liệu này chỉ nêu **tên** biến môi
> trường; không ghi giá trị thật hay bí mật ở bất kỳ đâu trong repo.

## 1. Môi trường

| Môi trường | Mục đích | Dữ liệu | Ai truy cập |
| --- | --- | --- | --- |
| `development` | Phát triển trên máy cá nhân, chạy backend + PostgreSQL + web cục bộ | Dữ liệu seed/factory hư cấu | Lập trình viên |
| `staging` | Kiểm chứng phát hành: giống production về cấu hình, migration, biến môi trường (khác giá trị), tích hợp ngoài ở chế độ sandbox | Bản sao đã ẩn danh hoặc dữ liệu kiểm thử dựng sẵn; **không** dùng dữ liệu thật của học viên/phụ huynh | Đội phát triển, kiểm thử, chủ dự án nghiệm thu |
| `production` | Vận hành thật cho trung tâm | Dữ liệu thật | 8 vai trò RBAC theo phạm vi; quản trị hệ thống giới hạn tối thiểu |

Quy tắc chung:

- Ba môi trường dùng **cùng một artifact** (cùng commit, cùng bản build);
  khác nhau chỉ ở cấu hình qua biến môi trường. Cấm build riêng cho staging
  rồi build lại cho production, vì khi đó kết quả kiểm chứng trên staging
  không còn là bằng chứng cho bản chạy thật.
- Staging phải chạy được migration trên bản sao dữ liệu có hình dạng giống
  production trước mỗi phát hành có thay đổi cơ sở dữ liệu (mục 5).
- Không kết nối staging/development vào kênh thông báo, thanh toán hay AI
  thật theo cách phát sinh chi phí hoặc gửi tin tới người thật; dùng sandbox,
  số/địa chỉ kiểm thử và cờ tắt tích hợp (mục 2). Webhook thanh toán trên
  staging chỉ nhận từ nhà cung cấp ở chế độ kiểm thử.
- Mỗi môi trường có cơ sở dữ liệu, object storage và bí mật riêng. Không dùng
  chung `DATABASE_URL` hay khóa ký token giữa các môi trường.
- Thời gian hệ thống lưu UTC, hiển thị Asia/Ho_Chi_Minh ở client; máy chủ
  đồng bộ NTP. Lệch giờ làm sai lệch lịch học, OTP và đối soát thanh toán nên
  là mục kiểm tra khi xử lý sự cố.

## 2. Biến môi trường

Cấu hình đọc từ biến môi trường, kiểm tra hợp lệ ngay khi khởi động và **dừng
khởi động** nếu thiếu biến bắt buộc hoặc giá trị không hợp lệ; không có bí mật
mặc định trong code. Danh sách dưới đây là quy ước tên biến dự kiến, bổ sung
khi thêm tích hợp; file mẫu (nếu có) chỉ chứa tên biến và mô tả, không chứa
giá trị thật, và `.env` thật không bao giờ commit.

### 2.1. Ứng dụng và cơ sở dữ liệu

| Tên biến | Bắt buộc | Ghi chú |
| --- | --- | --- |
| `APP_ENV` | Có | `development` / `staging` / `production`; quyết định mức log, cờ an toàn |
| `APP_BIND_ADDRESS`, `APP_PORT` | Có | Địa chỉ/cổng lắng nghe của backend |
| `APP_PUBLIC_BASE_URL` | Có | URL công khai để sinh link kích hoạt, đặt lại mật khẩu, xác thực chứng chỉ |
| `DATABASE_URL` | Có | Chuỗi kết nối PostgreSQL (chứa bí mật, chỉ ở kho bí mật của môi trường) |
| `DATABASE_POOL_MAX_CONNECTIONS` | Không | Giới hạn pool sqlx; đặt theo tải đo được, không để mặc định vô hạn |
| `DATABASE_STATEMENT_TIMEOUT_MS` | Không | Ngưỡng hủy truy vấn quá lâu, tránh một truy vấn giữ kết nối vô hạn |
| `OBJECT_STORAGE_ENDPOINT`, `OBJECT_STORAGE_BUCKET`, `OBJECT_STORAGE_ACCESS_KEY`, `OBJECT_STORAGE_SECRET_KEY`, `OBJECT_STORAGE_REGION` | Khi dùng file | MinIO/S3 cho tài liệu, bài nộp, PDF; khóa chỉ ở kho bí mật |
| `JWT_SIGNING_KEY` (hoặc cặp khóa tương ứng) | Có | Ký access token; xoay vòng theo mục 2.4 |
| `REFRESH_TOKEN_PEPPER` | Có | Băm refresh token lưu ở cơ sở dữ liệu |
| `PASSWORD_RESET_TOKEN_TTL_MINUTES`, `INVITE_TOKEN_TTL_HOURS`, `OTP_TTL_MINUTES` | Không | Thời hạn mã; giá trị chốt ở cấu hình, không hard-code rải rác |
| `CORS_ALLOWED_ORIGINS` | Có | Danh sách origin web được phép; không dùng `*` ở production |
| `BOOTSTRAP_PLATFORM_ADMIN_EMAIL`, `BOOTSTRAP_PLATFORM_ADMIN_PASSWORD` | Lần khởi động đầu | Tạo quản trị nền tảng đầu tiên khi chưa có; mật khẩu tạm ≥12 ký tự, buộc đổi lần đầu; xoá cả hai biến sau khi bootstrap xong; thiếu cả hai chỉ cảnh báo, thiếu một biến backend không khởi động |
| `SEED_DEMO_DATA`, `SEED_DEMO_PASSWORD` | Không | Seed demo hư cấu "Trung tâm Ánh Dương" cho demo bán hàng/dev; tắt mặc định, cấm bật ở production; bật thì bắt buộc mật khẩu tạm ≥12 ký tự |
| `RATE_LIMIT_*` | Không | Ngưỡng giới hạn đăng nhập/OTP/quên mật khẩu theo cửa sổ thời gian |
| `FEATURE_FLAG_*` | Không | Cờ tính năng theo môi trường; tắt cờ không mất dữ liệu |
| `MIN_SUPPORTED_APP_VERSION` | Khi có app | Phiên bản desktop/mobile tối thiểu; app cũ hơn nhận `APP_VERSION_TOO_OLD` |

### 2.2. Quan trắc và worker

| Tên biến | Bắt buộc | Ghi chú |
| --- | --- | --- |
| `LOG_LEVEL`, `LOG_FORMAT` | Không | Production dùng JSON; xem [observability-and-slo.md](../06-operations-customers/observability-and-slo.md) |
| `OTEL_SERVICE_NAME`, `OTEL_EXPORTER_OTLP_ENDPOINT`, `OTEL_TRACES_SAMPLER_ARG` | Khi bật tracing | Theo ADR-0004; tỉ lệ lấy mẫu đặt theo tải và chi phí lưu trữ |
| `WORKER_ENABLED`, `WORKER_CONCURRENCY`, `JOB_MAX_ATTEMPTS`, `JOB_BACKOFF_BASE_SECONDS` | Không | Worker gửi thông báo/xử lý outbox; tắt worker phải là quyết định có ghi lại, không phải trạng thái quên bật lại |
| `BACKUP_*` (đích lưu, lịch, số bản giữ) | Ở production | Chỉ tên biến; thông tin xác thực đích sao lưu ở kho bí mật. Tiến trình sao lưu bên ngoài (chưa chốt đích/lịch/khoá) ghi kết quả từng lần chạy và diễn tập khôi phục vào sổ đăng ký qua `POST /api/v1/admin/backup-runs` + `POST /api/v1/admin/restore-drills` bằng tài khoản PLATFORM_ADMIN; ứng dụng không tự chạy `pg_dump`/mã hoá/đẩy cloud/khôi phục và không đọc biến `BACKUP_*` nào — trạng thái RPO 24 giờ/RTO 2 giờ/lưu trữ xem ở `/dashboard/backup` |

### 2.3. Tích hợp bên ngoài

Tên biến theo nhà cung cấp được chốt trong
[external-integrations.md](../03-backend-data/external-integrations.md). Thanh toán
VietQR/Casso đã triển khai GĐ8 dùng `PAYMENT_BANK_BIN` (BIN Napas 6 số),
`PAYMENT_ACCOUNT_NUMBER`, `PAYMENT_ACCOUNT_NAME`, `PAYMENT_WEBHOOK_SECRET` (bốn
biến đi cùng nhau hoặc không đặt biến nào: chưa đặt thì checkout trả phí và
webhook trả `503 PAYMENT_NOT_CONFIGURED`, đặt nửa vời máy chủ từ chối khởi động)
và `PAYMENT_ORDER_TTL_MINUTES` tuỳ chọn (mặc định 30). Nhóm biến dự kiến còn lại:
`ZALO_OA_ACCESS_TOKEN`,
`ZALO_OA_SECRET_KEY`, `SMS_PROVIDER_API_KEY`, `SMTP_HOST`, `SMTP_PORT`,
`SMTP_USERNAME`, `SMTP_PASSWORD`, `SMTP_FROM_ADDRESS`, `FCM_*`, `APNS_*`,
`ZOOM_*` / `GOOGLE_*`, `EINVOICE_*`, `AI_PROVIDER_API_KEY`,
`AI_MONTHLY_BUDGET_VND`. Biến chứa khóa/mật khẩu chỉ tồn tại trong kho bí mật
của môi trường; biến phía client Nuxt chỉ dùng tiền tố công khai
(`NUXT_PUBLIC_*`, ví dụ `NUXT_PUBLIC_API_BASE`) và tuyệt đối không chứa bí mật.

### 2.4. Quản lý bí mật

- Bí mật lưu ở kho bí mật của nền tảng triển khai hoặc file quyền hạn chế trên
  máy chủ, không nằm trong repo, không in ra log, không gửi qua chat/ticket.
- Mỗi môi trường một bộ bí mật riêng; người rời dự án phải bị thu hồi quyền
  truy cập và xoay vòng bí mật họ từng biết.
- Xoay vòng khóa ký token theo kế hoạch: hỗ trợ giai đoạn chuyển tiếp để
  phiên đang đăng nhập không bị đăng xuất hàng loạt ngoài ý muốn, trừ khi sự
  cố bảo mật yêu cầu thu hồi ngay.
- Khi nghi ngờ lộ bí mật: coi như đã lộ, xoay vòng ngay, kiểm tra nhật ký truy
  cập, ghi sự cố theo mục 7. Không chờ chứng minh bị khai thác mới xử lý.

## 3. Phát hành (deploy)

### 3.1. Điều kiện trước khi phát hành

Một bản phát hành chỉ được đưa lên production khi đủ các bằng chứng sau, ghi
lại trong biên bản phát hành (issue/PR phát hành):

- [ ] **Commit đích xác định rõ:** SHA đầy đủ của commit sẽ phát hành, nhánh
      nguồn và commit nền. Mọi kết quả CI được trích dẫn phải thuộc đúng SHA
      này; CI xanh của commit cũ hơn không phải bằng chứng cho commit mới.
- [ ] **CI của đúng commit đó đã kết thúc và xanh** ở cổng kiểm thử đầy đủ
      trước phát hành (phân biệt với kiểm tra nhanh theo thay đổi trên PR).
      Run đang xếp hàng/đang chạy, hoặc xanh một phần job, không tính là xanh.
      Người phát hành tự mở run, đọc head commit và kết luận; báo cáo gián
      tiếp "đã xanh" chỉ là gợi ý để kiểm tra lại, không phải bằng chứng.
- [ ] Nếu môi trường CI thay đổi giữa chừng (ví dụ múi giờ cơ sở dữ liệu trên
      máy chạy CI), run đó bị coi là nhiễm bẩn: ghi rõ thay đổi và thời điểm,
      chạy lại sạch trước khi dùng làm bằng chứng.
- [ ] **Artifact tồn tại cho đúng commit và đúng kiến trúc đích** (backend
      binary/container, bản build web, gói desktop/mobile nếu phát hành app).
      Có workflow hay lệnh deploy thành công không chứng minh artifact đã được
      tạo; phải kiểm tra artifact thật và ghi mã băm (hash) của nó.
- [ ] Migration mới (nếu có) đã chạy thử trên staging với dữ liệu hình dạng
      giống production; migration đã phát hành không sửa lại, chỉ thêm
      migration mới (xem [backend-rules.md](../03-backend-data/backend-rules.md) mục 5).
- [ ] Thay đổi API tương thích ngược trong `/api/v1` hoặc đã có lộ trình
      phiên bản mới/deprecation cho app cũ (xem
      [api-specification.md](../03-backend-data/api-specification.md) mục 1.6).
- [ ] Kế hoạch quay lui viết sẵn trước khi phát hành (mục 4), gồm artifact/
      binary/cấu hình bản trước còn giữ được và điều kiện kích hoạt quay lui.
- [ ] Chủ dự án đã đồng ý phát hành production khi phát hành thuộc cổng cần
      phê duyệt; thay đổi code thường ngày không tự suy ra quyền deploy.

### 3.2. Trình tự phát hành

1. Ghi biên bản phát hành: SHA, run CI, hash artifact, migration kèm theo,
   thay đổi cấu hình/biến môi trường, cờ tính năng sẽ bật/tắt.
2. Sao lưu cơ sở dữ liệu ngay trước phát hành có migration (mục 6) và xác
   nhận bản sao lưu hoàn tất, đọc được.
3. Đưa artifact lên staging (nếu chưa), chạy kiểm tra khói (smoke test):
   đăng nhập, danh sách lớp, điểm danh thử, tạo đơn thử ở sandbox, gửi thông
   báo kiểm thử.
4. Phát hành production theo thứ tự tương thích ngược: migration tương thích
   với cả code cũ và code mới chạy trước (thêm bảng/cột nullable), sau đó mới
   thay code; bước thu hẹp schema (xóa cột, siết ràng buộc) để phát hành sau
   khi code mới ổn định.
5. Thay binary/container theo cơ chế giữ bản cũ sẵn sàng quay lui (ví dụ hai
   bản song song sau reverse proxy, hoặc giữ artifact cũ trên máy chủ); không
   ghi đè mất bản cũ trước khi kiểm chứng xong.
6. Kiểm chứng sau phát hành (mục 3.3) rồi mới tuyên bố hoàn tất và đóng biên
   bản phát hành.

Tránh phát hành thay đổi lớn ngay trước giờ cao điểm vận hành (đầu buổi học,
hạn đóng học phí) trừ khi là bản vá sự cố; nếu buộc phải phát hành, ghi rõ lý
do và người trực theo dõi.

### 3.3. Kiểm chứng sau phát hành

Lệnh deploy kết thúc thành công không đủ. Phải kiểm chứng từ hệ thống đang
chạy:

- [ ] **Binary/container đang chạy đúng artifact đã ghi:** phiên bản/build
      info endpoint hoặc lệnh `--version` trả về đúng SHA/phiên bản; thời gian
      tạo file/hash khớp artifact; tiến trình dịch vụ đang ở trạng thái chạy
      với bản mới, không âm thầm rơi về binary cũ hay chế độ rút gọn.
- [ ] **Chế độ runtime đúng dự kiến:** cờ tính năng, worker bật/tắt, tích hợp
      ngoài bật/tắt đúng biên bản phát hành. Một tính năng "đã deploy" nhưng
      cờ đang tắt hoặc worker không chạy là phát hành chưa hoàn tất.
- [ ] **Định tuyến đúng:** reverse proxy/load balancer đang trỏ tới bản mới;
      route nào dùng runtime mới, route nào còn ở đường cũ (nếu chuyển đổi
      dần) phải liệt kê được từ trạng thái thật, không suy đoán.
- [ ] Health check liveness/readiness xanh; readiness phải phản ánh được kết
      nối cơ sở dữ liệu và migration đã áp dụng, không chỉ "tiến trình còn
      sống".
- [ ] Kiểm tra khói trên production bằng tài khoản kiểm thử dành riêng:
      đăng nhập, đọc danh sách, một thao tác ghi không gây hại. Phân biệt rõ
      kiểm tra tổng hợp này với bằng chứng lưu lượng thật; health check xanh
      không chứng minh người dùng thật dùng được.
- [ ] Theo dõi log/metric trong khoảng thời gian đầu sau phát hành: tỉ lệ lỗi
      5xx, độ trễ p95, hàng đợi job, webhook thanh toán (nếu liên quan) không
      xấu đi so với trước phát hành; ngưỡng và cách đọc ở
      [observability-and-slo.md](../06-operations-customers/observability-and-slo.md).
- [ ] Ghi kết quả kiểm chứng vào biên bản: SHA, run CI, hash artifact, phiên
      bản binary đang chạy, chế độ runtime, phần chưa kiểm chứng được (nếu
      có) và ai chịu trách nhiệm kiểm tra tiếp.

### 3.4. Phát hành desktop/mobile

- Gói Tauri 2 ký số; kênh cập nhật tự động chỉ trỏ tới bản đã kiểm chứng trên
  staging. Giữ khả năng chặn một bản app lỗi bằng `MIN_SUPPORTED_APP_VERSION`
  và cờ tính năng phía máy chủ, vì app đã cài không thu hồi được ngay.
- Backend phải phục vụ tối thiểu hai phiên bản app gần nhất; xóa trường API
  hay đổi nghĩa trường phải chờ hết vòng đời app cũ hoặc lên `/api/v2`.

### 3.5. Kiểm chứng trên máy quản trị Windows (PowerShell 5.1)

Khi một kiểm chứng phải chạy trên máy quản trị Windows của chủ dự án, hướng
dẫn đưa ra phải là **chuỗi lệnh đầy đủ, sao chép được**, theo quy ước: một
lệnh mỗi dòng, không dùng `&&`, không giả định thư mục hay nhánh hiện tại,
chỉ chứa lệnh chạy được trong khối lệnh (không chèn dấu nhắc `PS ...>`, không
chèn kết quả kỳ vọng hay chữ giải thích vào khối), và nêu kết quả kỳ vọng ở
ngoài khối. Ví dụ dưới đây giả định repo đã clone tại `C:\lms`; nếu clone ở
nơi khác, chỉ sửa dòng đầu tiên trước khi chạy.

Kiểm chứng đang ở đúng commit và cây làm việc sạch trước khi kiểm thử:

```powershell
Set-Location C:\lms
git fetch
git branch --show-current
git status --short
git log -1 --oneline
```

Kết quả kỳ vọng (đọc để đối chiếu, không sao chép vào PowerShell): nhánh đúng
nhánh được chỉ định trong biên bản phát hành; `git status --short` không in
dòng nào (cây sạch — nếu có dòng, dừng lại và báo rõ thay vì tự xóa/sửa);
dòng `git log` hiện đúng SHA rút gọn của commit cần kiểm chứng. Nếu cần
chuyển nhánh, chèn `git checkout <tên-nhánh>` sau `git fetch` rồi
`git pull` và kiểm tra lại `git log -1 --oneline` để chắc chắn HEAD đã thật
sự di chuyển — pull thất bại mà không kiểm tra sẽ chạy lại code cũ và cho kết
quả sai.

Kiểm chứng binary vừa build là bản mới, không phải file cũ còn sót:

```powershell
Set-Location C:\lms\backend
cargo build --release
Get-Item .\target\release\lms-backend.exe | Select-Object FullName, LastWriteTime, Length
.\target\release\lms-backend.exe --version
```

Kết quả kỳ vọng: build kết thúc không lỗi; `LastWriteTime` là thời điểm vừa
build (không phải ngày cũ); `--version` in đúng phiên bản/commit dự kiến.
Tên binary `lms-backend.exe` là tên dự kiến khi bắt đầu code; nếu tên thật
khác, cập nhật tài liệu này trong cùng PR đặt tên. Biến môi trường cần cho
lần chạy phải khai lại trong cùng phiên PowerShell bằng các dòng
`$env:TEN_BIEN = "..."` (không ghi bí mật thật vào tài liệu hay lịch sử chat)
vì biến đặt ở cửa sổ cũ không còn tồn tại ở cửa sổ mới; thiếu biến có thể làm
kiểm thử bị bỏ qua lặng lẽ thay vì báo lỗi.

## 4. Quay lui (rollback)

- **Điều kiện kích hoạt** viết sẵn trong biên bản phát hành, ví dụ: tỉ lệ lỗi
  5xx vượt ngưỡng cảnh báo kéo dài, đăng nhập/điểm danh/thanh toán không dùng
  được, migration gây khóa bảng quá lâu, dữ liệu ghi sai. Khi chạm điều kiện,
  quay lui trước, điều tra sau; không "cố sửa nóng" trên production khi đã có
  đường quay lui an toàn.
- **Quay lui code:** trỏ định tuyến về artifact/binary bản trước còn giữ,
  xác nhận lại phiên bản đang chạy và health check như mục 3.3. Giữ bản trước
  ít nhất tới khi bản mới qua giai đoạn theo dõi sau phát hành.
- **Quay lui cấu hình/cờ tính năng:** tắt cờ tính năng lỗi là bước đầu tiên khi
  lỗi khu trú ở một tính năng; ghi lại cờ đã tắt và điều kiện bật lại.
- **Quay lui cơ sở dữ liệu:** ưu tiên thiết kế migration tương thích ngược để
  code cũ chạy được trên schema mới, tránh phải khôi phục dữ liệu. Chỉ khôi
  phục từ bản sao lưu khi dữ liệu đã bị ghi sai/hỏng và không sửa được bằng
  migration bù; quyết định này cần chủ dự án đồng ý vì sẽ mất các ghi hợp lệ
  sau thời điểm sao lưu — phải liệt kê khoảng mất mát đó trước khi thực hiện.
- Sau quay lui: giữ nguyên log/metric của bản lỗi để điều tra, tạo issue sự cố
  kèm SHA, run CI, hash artifact và dòng thời gian; bản vá đi qua quy trình
  phát hành đầy đủ, không vá trực tiếp trên máy chủ.

## 5. Migration cơ sở dữ liệu khi phát hành

- Migration sqlx đánh số tăng dần, không sửa migration đã phát hành; mỗi
  migration có chiều xuống khi khả thi, nhưng kế hoạch quay lui chính vẫn là
  tương thích ngược (mục 4).
- Migration dài (thêm chỉ mục trên bảng lớn, điền dữ liệu hàng loạt) dùng cách
  không khóa bảng lâu (ví dụ tạo chỉ mục đồng thời khi PostgreSQL hỗ trợ),
  chạy ngoài giờ cao điểm và đo thời gian trên staging trước.
- Trước migration production: sao lưu, ghi phiên bản schema hiện tại, xác nhận
  dung lượng đĩa đủ cho cả migration lẫn bản sao lưu.
- Sau migration: kiểm tra phiên bản schema đã áp dụng khớp biên bản phát hành
  và ứng dụng readiness xanh; không suy ra từ việc lệnh migration "không báo
  lỗi".

## 6. Sao lưu, khôi phục và diễn tập

### 6.1. Sao lưu

- Sao lưu tự động hằng ngày cho PostgreSQL production, cộng bản sao lưu thủ
  công ngay trước phát hành có migration và trước nhập dữ liệu hàng loạt (xem
  [data-migration-and-import.md](../06-operations-customers/data-migration-and-import.md)).
- Sao lưu cả object storage (tài liệu, bài nộp, PDF hợp đồng/chứng chỉ) hoặc
  đảm bảo cơ chế phiên bản hóa/sao chép của kho lưu trữ; chỉ sao lưu cơ sở dữ
  liệu mà mất file thì hồ sơ vẫn hỏng.
- Bản sao lưu lưu ở nơi tách khỏi máy chủ chính (khác máy/khác nhà cung cấp),
  mã hóa khi truyền và khi lưu, quyền truy cập tối thiểu. Bản sao lưu chứa dữ
  liệu cá nhân nên áp dụng cùng mức bảo vệ như production.
- Mỗi bản sao lưu ghi: thời điểm, phiên bản schema, dung lượng, hash kiểm tra
  toàn vẹn, kết quả. Sao lưu thất bại phải cảnh báo ngay (mục 7), không để
  phát hiện khi cần khôi phục.
- Thời gian giữ bản sao lưu và mục tiêu điểm khôi phục (RPO)/thời gian khôi
  phục (RTO) do chủ dự án chốt theo mức chấp nhận mất dữ liệu và thời gian
  gián đoạn của trung tâm; tài liệu này không tự đặt con số thay chủ dự án.
  Khi đã chốt, ghi vào đây kèm ngày chốt và cấu hình lịch sao lưu tương ứng.

### 6.2. Khôi phục

1. Xác định thời điểm đích và khoảng dữ liệu sẽ mất; thông báo cho chủ dự án
   trước khi khôi phục production.
2. Khôi phục vào môi trường tách biệt trước để kiểm tra (không ghi đè
   production khi chưa chắc chắn), kiểm tra số lượng bản ghi các bảng chính,
   đăng nhập thử, mở thử file đính kèm.
3. Khi khôi phục production: dừng ghi (bảo trì), khôi phục, chạy migration tới
   phiên bản schema của code sẽ chạy, kiểm chứng như mục 3.3, rồi mở lại.
4. Ghi biên bản khôi phục: lý do, bản sao lưu đã dùng, khoảng dữ liệu mất,
   cách bù dữ liệu (nhập lại, đối soát thanh toán/thông báo), người thực hiện.

### 6.3. Diễn tập khôi phục

- Diễn tập định kỳ trên staging/môi trường tách biệt: lấy bản sao lưu
  production mới nhất, khôi phục thật, đo thời gian thực tế, kiểm tra tính
  toàn vẹn và khả năng đăng nhập/đọc dữ liệu. Lịch diễn tập do chủ dự án chốt
  (đề xuất: ít nhất mỗi quý và sau mỗi thay đổi lớn về hạ tầng sao lưu).
- Diễn tập thất bại hoặc quá chậm so với RTO đã chốt là sự cố vận hành cần
  issue xử lý, không phải việc "để sau".
- Ghi kết quả diễn tập: ngày, bản sao lưu đã dùng, thời gian khôi phục đo
  được, vấn đề gặp phải, việc cần sửa. Con số chỉ ghi khi đã đo thật.

## 7. Runbook sự cố thường gặp

Nguyên tắc chung: xác định phạm vi ảnh hưởng (ai, tính năng nào, từ khi nào),
ổn định dịch vụ trước (quay lui/tắt cờ/giới hạn tải), giữ bằng chứng
(log/metric/`request_id`), thông báo cho chủ dự án bằng sự kiện đã kiểm chứng
kèm phần chưa rõ, và tạo issue theo dõi. Không sửa dữ liệu production bằng tay
khi chưa có bản sao lưu và biên bản.

| Sự cố | Dấu hiệu | Xử lý đầu tiên | Kiểm chứng lại |
| --- | --- | --- | --- |
| Backend không khởi động sau deploy | Readiness đỏ, log lỗi cấu hình/migration | Đọc log khởi động đầu tiên; kiểm tra biến môi trường bắt buộc và phiên bản schema; quay lui code nếu không rõ nguyên nhân | Phiên bản binary đang chạy, health check, kiểm tra khói |
| Tỉ lệ lỗi 5xx tăng | Cảnh báo tỉ lệ lỗi, người dùng báo lỗi | Xem log theo `request_id`/endpoint, so với thời điểm phát hành gần nhất; tắt cờ tính năng liên quan hoặc quay lui | Tỉ lệ lỗi trở về mức trước sự cố trong cửa sổ theo dõi |
| Cơ sở dữ liệu chậm/hết kết nối | Độ trễ p95 tăng, pool cạn, truy vấn chậm trong log | Xác định truy vấn/khóa bảng gây nghẽn; không tăng pool vô hạn để che giấu; cân nhắc giới hạn tính năng nặng (báo cáo, import) | Độ trễ và số kết nối về ngưỡng bình thường |
| Hàng đợi job tồn đọng | Thông báo chậm/không gửi, metric hàng đợi tăng | Kiểm tra worker có đang chạy đúng chế độ không, job chết (dead letter) và lỗi nhà cung cấp ngoài; không xóa job để "làm sạch" hàng đợi | Hàng đợi giảm dần, thông báo kiểm thử giao được |
| Webhook thanh toán không kích hoạt ghi danh | Học viên đã chuyển khoản nhưng đơn treo | Đối soát theo [external-integrations.md](../03-backend-data/external-integrations.md): nhật ký webhook thô, mã giao dịch, nội dung chuyển khoản; không kích hoạt tay khi chưa đối soát | Đơn chuyển trạng thái đúng một lần, không nhân đôi ghi danh |
| Zalo/SMS/email không gửi được | Nhật ký gửi lỗi, nhà cung cấp báo lỗi | Kiểm tra hạn mức/token hết hạn, chuyển kênh dự phòng theo thứ tự ưu tiên đã chốt, thông báo cho vận hành lớp | Tin kiểm thử giao được, nhật ký gửi ghi trạng thái |
| Đĩa đầy | Cảnh báo dung lượng, ghi file/log lỗi | Xác định thư mục tăng bất thường (log, file tải lên, bản sao lưu cũ); không xóa bản sao lưu duy nhất còn tốt | Dung lượng trống an toàn, sao lưu chạy lại thành công |
| Sao lưu thất bại | Cảnh báo sao lưu, bản mới nhất quá cũ | Kiểm tra đích lưu/quyền/dung lượng, chạy lại sao lưu thủ công và xác nhận đọc được | Bản sao lưu mới hoàn tất, hash khớp, ghi biên bản |
| Nghi ngờ lộ bí mật/tài khoản quản trị bị chiếm | Đăng nhập lạ, token bị dùng bất thường | Thu hồi phiên, xoay vòng bí mật liên quan, khóa tài khoản nghi ngờ, giữ nhật ký kiểm toán | Không còn phiên lạ, bí mật mới đã áp dụng mọi nơi |
| App cũ lỗi sau khi backend đổi API | Lỗi tập trung ở một phiên bản app | Kiểm tra tương thích `/api/v1`, bật lại trường/route đã gỡ nếu cần, dùng `MIN_SUPPORTED_APP_VERSION` khi buộc nâng cấp | App phiên bản cũ dùng lại được hoặc nhận thông báo nâng cấp rõ ràng |

Sau sự cố: viết tóm tắt nguyên nhân gốc, dòng thời gian, ảnh hưởng, biện pháp
đã làm và việc phòng ngừa thành issue; lỗi sản xuất phải có kiểm thử hồi quy
trước khi đóng (xem [test-plan.md](../05-quality-process/test-plan.md)).

## 8. Checklist vận hành định kỳ

- [ ] Hằng ngày (tự động + xem nhanh): sao lưu thành công, cảnh báo chưa xử lý,
      hàng đợi job, đơn thanh toán treo, dung lượng đĩa.
- [ ] Hằng tuần: rà soát nhật ký đăng nhập quản trị, tài khoản đặc quyền,
      chứng chỉ TLS sắp hết hạn, hạn mức/chi phí kênh thông báo và AI.
- [ ] Mỗi phát hành: biên bản phát hành đầy đủ mục 3.1 và kiểm chứng mục 3.3.
- [ ] Định kỳ theo lịch đã chốt: diễn tập khôi phục (mục 6.3), xoay vòng bí
      mật, rà soát quyền truy cập staging/production, cập nhật phụ thuộc có
      lỗ hổng bảo mật.
- [ ] Sau mỗi sự cố: issue nguyên nhân gốc + kiểm thử hồi quy + cập nhật
      runbook nếu cách xử lý mới khác tài liệu này.

## 9. Câu hỏi mở cần chủ dự án chốt

1. Hạ tầng production dự kiến (máy chủ riêng/VPS/cloud, reverse proxy, cách
   chạy container hay binary trực tiếp) và ai có quyền truy cập.
2. RPO/RTO chấp nhận được và thời gian giữ bản sao lưu; lịch diễn tập khôi
   phục chính thức.
3. Cổng phê duyệt phát hành production: ai đồng ý, khung giờ phát hành ưu tiên
   và khung giờ cấm phát hành thường lệ.
4. Kênh nhận cảnh báo vận hành (email/Zalo/ứng dụng chat) và người trực khi
   ngoài giờ học.


## Bổ sung từ review liên phòng ban

Cần ước lượng chi phí hạ tầng theo quy mô, người trực/kênh cảnh báo/SLA sự cố, diễn tập khôi phục định kỳ và quy trình xét duyệt App Store/Google Play.


## Trực vận hành, cảnh báo và SLA sự cố (chốt 16/12/2026)

- **DevOps trực vận hành** hệ thống production; kênh cảnh báo chính là kênh
  nhắn tin nội bộ của đội vận hành kèm email dự phòng cho sự cố nghiêm trọng.
- **SLA xử lý sự cố:** P1 (hệ thống không dùng được/mất dữ liệu) phản hồi
  30 phút, khắc phục hoặc phương án tạm trong 4 giờ; P2 (tính năng chính lỗi)
  phản hồi 4 giờ làm việc, khắc phục 1 ngày làm việc; P3 (lỗi nhỏ) phản hồi
  1 ngày làm việc, khắc phục theo đợt phát hành.
- Mọi sự cố P1/P2 có báo cáo nguyên nhân, ảnh hưởng, biện pháp phòng ngừa và
  cập nhật sổ rủi ro/runbook tương ứng.
