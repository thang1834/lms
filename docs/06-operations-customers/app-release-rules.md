# Quy Tắc Phát Hành Ứng Dụng Desktop/Mobile — LMS Center Platform

> **Mục đích:** quy định cách đóng gói, ký số, phát hành, cập nhật và quay lui
> ứng dụng desktop/mobile Tauri 2 để người dùng luôn nhận bản an toàn, kiểm
> chứng được nguồn gốc, và không bị kẹt ở phiên bản không còn tương thích với
> API. **Phạm vi:** desktop (Windows/macOS/Linux) và mobile (iOS/Android);
> web Nuxt 4 phát hành theo quy trình triển khai máy chủ, không thuộc tài
> liệu này trừ điểm giao về tương thích API. **Trạng thái:** thiết kế đích,
> đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); repo đã
> có mã nguồn web/backend và lát chuẩn bị/spike vỏ Tauri (`apps/desktop`,
> `apps/mobile`, lớp `platform` ở `packages/shared`, issue #14/#15) nhưng
> **chưa build thiết bị thật, chưa ký số, chưa auto-update/push, chưa lưu
> token ở kho bảo mật hệ điều hành**; quy tắc dưới đây áp dụng từ khi bắt
> đầu đóng gói app thật. Cập nhật: 18/12/2026.
>
> Tài liệu liên quan: [README](../README.md) ·
> [ADR-0009 đa nền tảng](../adr/0009-multi-platform-web-desktop-mobile.md) ·
> [ADR-0010 Clean Architecture thực dụng](../adr/0010-pragmatic-clean-architecture.md) ·
> [quy tắc backend](../03-backend-data/backend-rules.md) ·
> [đặc tả API](../03-backend-data/api-specification.md) ·
> [quy ước mã nguồn](../05-quality-process/conventions.md) ·
> [kế hoạch kiểm thử](../05-quality-process/test-plan.md) ·
> [quy tắc nền tảng dùng chung](../03-backend-data/platform-rules.md) ·
> [sổ rủi ro](../06-operations-customers/risk-register.md). Kế hoạch và giai đoạn theo dõi ở
> GitHub Project #12 và các issue của repo; MVP là GĐ0–GĐ3 cộng thông báo
> tối thiểu, desktop/mobile ra sau web.

## 1. Nguyên tắc chung

1. **Một codebase giao diện, hai vỏ Tauri.** Web, desktop, mobile dùng chung
   giao diện Vue và API `/api/v1` (danh mục hiện tại 410 hàng endpoint (406 method+path duy nhất)). Khác biệt
   nền tảng (thông báo hệ thống, in ấn, QR, ghi âm, lưu token) nằm ở lớp vỏ
   Tauri và plugin, không tạo API riêng trừ khi hành vi nghiệp vụ thật sự
   khác.
2. **Mọi bản phát hành đều ký số và kiểm chứng được.** Không phát hành bản
   chưa ký cho người dùng thật, kể cả bản nội bộ gửi qua kênh chat/email.
3. **Cập nhật là mặc định, ép nâng cấp là ngoại lệ có kiểm soát** (mục 6).
4. **API tương thích ngược là điều kiện để app cũ sống được** (mục 7); phá
   tương thích phải có kế hoạch ép nâng cấp đi kèm.
5. **Mỗi bản phát hành truy vết được** về commit, changelog và người phê
   duyệt; không phát hành từ máy cá nhân không qua CI.
6. Định danh, tên file, khóa cấu hình trong code viết tiếng Anh; chuỗi hiển
   thị tiếng Việt theo i18n, đúng [quy ước mã nguồn](../05-quality-process/conventions.md).

## 2. Đánh số phiên bản và kênh phát hành

- Phiên bản theo SemVer `MAJOR.MINOR.PATCH` cho cả desktop và mobile, dùng
  chung một số phiên bản sản phẩm; build number tăng đơn điệu theo từng nền
  tảng (bắt buộc với App Store/Google Play) và ghi trong thông tin bản dựng.
- `MAJOR` tăng khi thay đổi phá tương thích phía client (bỏ tính năng, đổi
  luồng bắt buộc); `MINOR` khi thêm tính năng; `PATCH` khi sửa lỗi.
- Ba kênh: `internal` (đội phát triển/QA), `beta` (trung tâm thí điểm, nhóm
  người dùng được mời), `stable` (toàn bộ người dùng). Bản chỉ đi lên kênh
  cao hơn sau khi qua kiểm thử ở kênh thấp hơn; không nhảy thẳng từ máy
  build lên `stable`.
- Mỗi kênh có endpoint cập nhật và cấu hình phiên bản tối thiểu riêng
  (mục 5, 6), để thử bản mới mà không ảnh hưởng người dùng thật.
- Changelog tiếng Việt cho người dùng (thay đổi nhìn thấy được) tách khỏi
  ghi chú kỹ thuật; changelog đi kèm bản cập nhật và trang tải xuống.

## 3. Ký số (code signing)

### 3.1. Desktop

| Nền tảng | Yêu cầu ký | Ghi chú vận hành |
| --- | --- | --- |
| Windows | Chứng chỉ Authenticode (OV hoặc EV) ký file cài đặt và binary | EV giúp giảm cảnh báo SmartScreen sớm hơn; nếu dùng OV, chấp nhận giai đoạn tích lũy uy tín và thông báo trước cho người dùng |
| macOS | Developer ID Application + notarization của Apple, hardened runtime | Không notarize thì Gatekeeper chặn; phải kiểm tra trên máy sạch trước mỗi bản `stable` |
| Linux | Ký gói (`.deb`/`.rpm` nếu phân phối qua repo riêng) và checksum SHA-256 công bố kèm bản tải | AppImage ký kèm chữ ký tách rời khi phân phối trực tiếp |

### 3.2. Mobile

- iOS: chứng chỉ phân phối và provisioning profile của Apple Developer
  Program, ký tự động trong CI; bản gửi App Store và TestFlight dùng cùng
  một pipeline.
- Android: keystore phát hành (upload key) đăng ký với Google Play App
  Signing; khóa ký cuối do Google quản lý, upload key do đội giữ.
- Tauri updater ký gói cập nhật bằng cặp khóa riêng của updater, độc lập
  với chứng chỉ nền tảng; client chỉ cài gói có chữ ký hợp lệ.

### 3.3. Quản lý khóa ký

- Khóa riêng và mật khẩu keystore/chứng chỉ **không** nằm trong repo, không
  gửi qua chat/email; chỉ lưu trong kho bí mật của CI và bản sao lưu ngoại
  tuyến có kiểm soát truy cập, do chủ dự án giữ.
- Quyền truy cập khóa ký giới hạn ở pipeline phát hành và người được chỉ
  định; mọi lần dùng qua CI đều có log.
- Có quy trình thu hồi/thay khóa khi lộ hoặc nhân sự rời đội: thu hồi chứng
  chỉ, phát hành bản mới ký bằng khóa mới, thông báo cho người dùng nếu bản
  cũ bị ảnh hưởng. Mất upload key Android hoặc khóa updater là sự cố nghiêm
  trọng — phải có bản sao lưu và diễn tập khôi phục trước bản `stable` đầu
  tiên (xem [sổ rủi ro](../06-operations-customers/risk-register.md)).
- Chứng chỉ có hạn: lịch nhắc gia hạn trước khi hết hạn, kiểm tra trong
  checklist phát hành (mục 9).

## 4. Đóng gói và CI phát hành

- Build chạy trên CI từ tag phiên bản, không build tay trên máy cá nhân để
  phát hành. Tag, commit và số phiên bản trong app phải khớp nhau.
- Pipeline tối thiểu: kiểm thử (đơn vị + tích hợp liên quan), build từng nền
  tảng, ký số, tạo checksum, tải lên kênh `internal`, sinh ghi chú phát
  hành từ changelog.
- Kiểm tra khói (smoke test) trên thiết bị/máy thật hoặc máy ảo sạch cho mỗi
  nền tảng trước khi lên `beta`: cài mới, đăng nhập, luồng chính theo vai
  trò, cập nhật từ bản trước, gỡ cài đặt.
- Artifact lưu kèm metadata: phiên bản, commit, kênh, thời gian build,
  checksum; giữ lại các bản `stable` gần nhất để quay lui (mục 8).
- Không nhúng secret phía máy chủ (khóa API nhà cung cấp, webhook secret)
  vào app; app chỉ chứa cấu hình công khai (địa chỉ API, khóa công khai của
  updater). Token đăng nhập lưu ở kho bảo mật hệ điều hành theo
  [quy tắc backend](../03-backend-data/backend-rules.md) mục 6.

## 5. Tự động cập nhật (auto-update)

- Desktop dùng Tauri updater: app kiểm tra bản mới khi khởi động và định kỳ
  trong phiên làm việc dài; tải nền, kiểm chứng chữ ký, cài khi người dùng
  xác nhận hoặc khi đóng app, không tự khởi động lại giữa thao tác đang dở
  (đang điểm danh, đang chấm bài, đang nhập liệu chưa lưu).
- Mobile cập nhật qua App Store/Google Play; trong app hiển thị thông báo
  có bản mới kèm liên kết tới store khi bản hiện tại thấp hơn phiên bản
  khuyến nghị.
- Phát hành theo đợt (staged rollout) khi kênh hỗ trợ: mở cho một phần
  người dùng trước, theo dõi lỗi/crash và phản hồi, rồi mở rộng. Tỉ lệ từng
  đợt do người phát hành quyết định theo mức thay đổi, ghi trong ghi chú
  phát hành.
- Bản cập nhật không được làm mất dữ liệu cục bộ hợp lệ (bản nháp, hàng đợi
  thao tác ngoại tuyến nếu có); migration dữ liệu cục bộ phải chạy được từ
  hai phiên bản `stable` gần nhất và có đường quay lui an toàn (mục 8).
- Khi máy chủ cập nhật không truy cập được, app vẫn dùng được bình thường
  với bản hiện tại, trừ trường hợp bị ép nâng cấp (mục 6); lỗi kiểm tra cập
  nhật không chặn đăng nhập.

## 6. Phiên bản tối thiểu và ép nâng cấp (forced upgrade)

- Máy chủ công bố cấu hình phiên bản theo nền tảng/kênh: phiên bản mới
  nhất, phiên bản khuyến nghị, **phiên bản tối thiểu còn được hỗ trợ**
  (`min_supported_version`) và thông điệp hiển thị. App đọc cấu hình này
  khi khởi động và khi đăng nhập.
- Ba mức xử lý:
  1. **Đủ mới:** dùng bình thường.
  2. **Dưới khuyến nghị:** banner nhắc cập nhật, đóng được, không chặn việc.
  3. **Dưới tối thiểu:** màn hình chặn toàn bộ (trừ đăng xuất và liên kết
     cập nhật), giải thích lý do bằng tiếng Việt rõ ràng, nút mở trang tải/
     store. Không xóa dữ liệu cục bộ khi chặn.
- Chỉ ép nâng cấp khi có lý do thật: lỗ hổng bảo mật, thay đổi API không
  tương thích ngược được, lỗi dữ liệu nghiêm trọng. Không ép nâng cấp chỉ
  để đẩy tính năng mới.
- Trước khi nâng `min_supported_version`: thông báo trước cho trung tâm qua
  kênh hỗ trợ (xem [hỗ trợ và đào tạo](../06-operations-customers/support-and-training.md)), đảm bảo
  bản mới đã có trên mọi kênh/store và cài được trên thiết bị cấu hình thấp
  còn trong diện hỗ trợ.
- Cấu hình phiên bản tối thiểu thay đổi được từ máy chủ mà không cần phát
  hành app mới; thay đổi phải qua phê duyệt và ghi nhật ký, vì đây là công
  tắc có thể khóa toàn bộ người dùng của một nền tảng.

## 7. Tương thích API ngược

Quy tắc phía máy chủ đã nêu ở [quy tắc backend](../03-backend-data/backend-rules.md) mục 4;
phía app bổ sung:

- Trong `/api/v1` chỉ thêm trường tuỳ chọn; đổi/xóa trường hoặc đổi nghĩa
  phải lên phiên bản API mới và có giai đoạn chạy song song.
- App desktop/mobile cũ phải dùng được tối thiểu **hai phiên bản phát hành
  gần nhất** so với API hiện tại; kiểm thử hợp đồng (contract test) chạy với
  payload của các bản app còn hỗ trợ trước khi phát hành API.
- Client phải bỏ qua trường lạ trong phản hồi, xử lý được mã lỗi mới bằng
  thông điệp chung kèm `request_id`, và không sập khi máy chủ thêm giá trị
  enum mới (hiển thị nhãn dự phòng).
- App gửi kèm phiên bản app, nền tảng và kênh trong header để máy chủ đo
  mức sử dụng theo phiên bản, quyết định thời điểm bỏ hỗ trợ dựa trên số đo
  thật, không đoán. Dữ liệu này tuân thủ nguyên tắc tối thiểu ở
  [danh mục sự kiện đo lường](../06-operations-customers/analytics-events.md).
- Tính năng mới cần API mới phải ẩn sau feature flag phía máy chủ
  (xem [quy tắc nền tảng](../03-backend-data/platform-rules.md) mục 5) để app cũ không gọi tới
  endpoint chưa tồn tại trên môi trường của nó.
- Khi buộc phải phá tương thích: phát hành app mới trước, chờ tỉ lệ cập
  nhật đạt mức đội chấp nhận được, nâng phiên bản tối thiểu (mục 6), rồi mới
  gỡ hành vi cũ ở máy chủ.

## 8. Quay lui bản lỗi (rollback)

- **Desktop:** giữ artifact và kênh cập nhật của bản `stable` trước; khi bản
  mới lỗi nghiêm trọng, trỏ endpoint cập nhật về bản trước và phát hành bản
  `PATCH` mới (số phiên bản cao hơn) chứa nội dung đã sửa hoặc quay lui —
  updater không hạ cấp tại chỗ, nên "quay lui" thực chất là phát hành tiến
  với nội dung an toàn. Người dùng đã cài bản lỗi nhận bản sửa qua cùng cơ
  chế cập nhật.
- **Mobile:** store không cho hạ cấp; xử lý bằng cách dừng staged rollout,
  gỡ bản lỗi khỏi phát hành theo đợt, và gửi bản sửa khẩn cấp (expedited
  review của Apple khi đủ điều kiện). Vì vậy bản mobile phải qua `beta`/
  TestFlight kỹ hơn desktop.
- **Máy chủ:** API quay lui được độc lập với app; migration cơ sở dữ liệu
  tương thích ngược để bản API trước vẫn chạy được trên schema mới trong
  cửa sổ quay lui (theo [quy tắc backend](../03-backend-data/backend-rules.md) mục 5, 11).
- Tiêu chí kích hoạt quay lui: lỗi đăng nhập diện rộng, mất/hỏng dữ liệu,
  crash lặp ở luồng chính, sự cố bảo mật. Người quyết định: chủ dự án hoặc
  người trực phát hành được ủy quyền; quyết định và lý do ghi vào ghi chú
  phát hành và sổ sự cố hỗ trợ.
- Sau quay lui: thông báo cho người dùng bị ảnh hưởng bằng tiếng Việt (đã
  xảy ra gì, cần làm gì, dữ liệu có an toàn không), mở issue lỗi kèm kiểm
  thử hồi quy trước khi phát hành lại.

## 9. Quy trình store iOS/Android

- Tài khoản nhà phát triển đứng tên pháp nhân/chủ dự án, không đứng tên cá
  nhân nhân viên; quyền truy cập App Store Connect/Google Play Console phân
  theo vai trò, bật xác thực hai lớp.
- Chuẩn bị trước lần gửi đầu tiên: mô tả ứng dụng tiếng Việt, ảnh chụp màn
  hình đúng bản thật, chính sách quyền riêng tư công khai, khai báo thu thập
  dữ liệu khớp thực tế (đối chiếu [danh mục sự kiện đo lường](../06-operations-customers/analytics-events.md)),
  tài khoản demo cho đội duyệt store, thông tin liên hệ hỗ trợ.
- Mỗi lần gửi duyệt: ghi chú cho người duyệt nêu thay đổi và cách kiểm tra
  luồng chính; không giấu tính năng sau cờ mà người duyệt không thấy được
  nếu tính năng đó là nội dung chính của bản.
- Tuân thủ quy định thanh toán của store: học phí/khóa học là dịch vụ ngoài
  ứng dụng thì dùng VietQR qua Casso theo thiết kế (ADR-0011); nếu sau này bán nội dung số trong
  app phải đánh giá lại quy định in-app purchase trước khi triển khai —
  ghi thành câu hỏi mở ở [sổ rủi ro](../06-operations-customers/risk-register.md).
- Quyền truy cập thiết bị (camera quét QR, micro ghi âm, thông báo) chỉ xin
  khi người dùng dùng tính năng tương ứng, kèm giải thích tiếng Việt; từ
  chối quyền không làm sập luồng còn lại.
- Theo dõi thời gian duyệt và phản hồi từ chối: sửa đúng điểm bị từ chối,
  không gửi lại nguyên trạng; lịch phát hành chừa thời gian duyệt, không cam
  kết ngày ra mắt mobile trước khi bản được duyệt.

## 10. Nhất quán giao diện và trạng thái đa nền tảng

Desktop/mobile dùng chung design system với web (token ngữ nghĩa trong
`DESIGN.md` và `packages/ui` dự kiến), không tự chế màu/khoảng cách riêng
theo nền tảng:

- Màu, chữ, khoảng cách, bo góc, đổ bóng lấy từ token dùng chung; sáng/tối
  thiết kế và kiểm tra tương phản riêng từng chế độ, chữ thường đạt tối
  thiểu 4.5:1, chữ lớn 3:1. Không truyền đạt trạng thái chỉ bằng màu —
  luôn kèm biểu tượng hoặc chữ (ví dụ "Đã cập nhật", "Cần cập nhật").
- Cùng một hành động có cùng tên gọi, biểu tượng và vị trí tương đối trên
  web/desktop/mobile; khác biệt chỉ ở điều hướng theo thói quen nền tảng
  (phím tắt desktop, cử chỉ vuốt mobile) và vùng an toàn (tai thỏ, thanh
  cử chỉ). Vùng chạm mobile tối thiểu 44×44pt, khoảng cách giữa các nút
  kề nhau đủ tránh chạm nhầm.
- Mọi màn hình có đủ trạng thái: đang tải (khung xương cho thao tác trên
  khoảng 1 giây, không spinner chặn toàn màn hình vô hạn), rỗng (giải thích
  + hành động tiếp theo), lỗi (thông điệp tiếng Việt gần vị trí lỗi, nút
  thử lại, `request_id` khi cần hỗ trợ), ngoại tuyến (báo rõ dữ liệu có thể
  cũ, thao tác nào bị tạm dừng), và vô hiệu hóa (nút mờ kèm lý do khi người
  dùng chạm/giữ hoặc di chuột).
- Màn hình cập nhật/ép nâng cấp (mục 5, 6) là một phần của design system:
  cùng bố cục, nút chính duy nhất, tiến trình tải hiển thị phần trăm và
  trạng thái rõ ràng, không tự khởi động lại khi đang nhập liệu; đọc được
  bằng trình đọc màn hình, thứ tự tiêu điểm logic, vòng tiêu điểm nhìn thấy
  khi dùng bàn phím trên desktop.
- Bảng dữ liệu trong app giữ mặc định 20 dòng/trang như web (chọn
  20/50/100 theo [quy tắc UI](../02-design-frontend/ui-design-rules.md)); trên mobile chuyển
  thành danh sách thẻ khi không đủ chiều ngang, không ép cuộn ngang bảng.

Luồng phát hành tổng quát (mũi tên liền: đường chính; mũi tên đứt: quay lui
khi bản lỗi):

```mermaid
flowchart LR
    A[Tag phiên bản] --> B[CI: kiểm thử + build]
    B --> C[Ký số + checksum]
    C --> D[Kênh internal]
    D --> E[Kênh beta / TestFlight]
    E --> F{Đạt tiêu chí?}
    F -->|Đạt| G[Stable theo đợt]
    F -->|Chưa đạt| H[Sửa lỗi, bản PATCH mới]
    H --> B
    G -.->|Bản lỗi nghiêm trọng| I[Dừng đợt, phát hành bản sửa]
    I --> B
```

## 11. Checklist phát hành

- [ ] Tag, số phiên bản, build number và changelog khớp nhau; ghi chú phát
      hành tiếng Việt đã duyệt.
- [ ] CI xanh: kiểm thử, build, ký số, checksum cho mọi nền tảng trong đợt.
- [ ] Chứng chỉ/khóa ký còn hạn; notarization macOS thành công; gói updater
      kiểm chứng chữ ký được.
- [ ] Smoke test cài mới + cập nhật từ bản trước trên từng nền tảng.
- [ ] Tương thích API: contract test với hai phiên bản app gần nhất xanh;
      feature flag cho tính năng mới đã cấu hình.
- [ ] Phiên bản tối thiểu/khuyến nghị trên máy chủ đúng ý định; thông báo
      trước nếu ép nâng cấp.
- [ ] Kênh đích và tỉ lệ staged rollout đã chốt; artifact bản trước sẵn
      sàng cho quay lui.
- [ ] Store: metadata, khai báo quyền riêng tư, tài khoản demo, ghi chú
      duyệt cập nhật nếu gửi bản mobile.
- [ ] Sau phát hành: theo dõi lỗi/crash, tỉ lệ cập nhật, phản hồi hỗ trợ
      trong cửa sổ theo dõi đã định; ghi kết quả vào ghi chú phát hành.
