# Di trú và Nhập Dữ liệu (Data Migration and Import)

Tài liệu này quy định cách đưa dữ liệu học viên, phụ huynh, lớp học từ Excel
hoặc hệ thống cũ vào LMS Center Platform: mẫu file nhập, tạo hàng loạt theo
lớp, chống trùng số điện thoại/email, báo lỗi từng dòng, đối chiếu trước/sau,
chạy song song với hệ cũ và quay lui dữ liệu khi nhập sai. Mục tiêu là nhập
được dữ liệu thật của trung tâm mà không tạo tài khoản trùng, không ghi danh
nhầm lớp và không mất đường quay lui.

**Phạm vi.** Áp dụng cho nhập học viên/phụ huynh hàng loạt, tạo và gán học
viên vào một lớp, và di trú dữ liệu nền (khóa học, lớp, lịch, học phí) khi
chuyển từ hệ cũ/spreadsheet sang LMS. Endpoint liên quan trong danh mục 87
endpoint: `POST /api/v1/admin/students/bulk-import` và
`POST /api/v1/admin/classes/{id}/students/bulk` (xem
[api-specification.md](../03-backend-data/api-specification.md) mục 2.14). Đang triển khai theo giai đoạn, chưa deploy (đồng bộ 18/12/2026); mẫu cột và quy tắc dưới đây là thiết
kế đích để chốt trước khi code tính năng nhập, thuộc phạm vi MVP GĐ2–GĐ3
(dữ liệu nền, lớp/ghi danh). Kế hoạch theo dõi ở
[GitHub Project #12](https://github.com/users/thang1834/projects/12).

**Tài liệu liên quan:** [yêu cầu](../01-product/requirements.md),
[kiến trúc](../03-backend-data/architecture.md), [đặc tả API](../03-backend-data/api-specification.md),
[quy tắc backend](../03-backend-data/backend-rules.md),
[triển khai và vận hành](../06-operations-customers/deployment-and-operations.md) mục 6,
[quan trắc và SLO](../06-operations-customers/observability-and-slo.md),
[tích hợp bên ngoài](../03-backend-data/external-integrations.md) mục 3,
[kế hoạch kiểm thử](../05-quality-process/test-plan.md).

> Dữ liệu nhập chứa thông tin cá nhân của học viên/phụ huynh: file Excel gốc,
> file báo lỗi và bản sao lưu trước nhập đều phải được bảo vệ như dữ liệu
> production, không gửi qua kênh không an toàn, không đưa vào repo. Định danh
> cột trong file mẫu và mã lỗi viết tiếng Anh; tiêu đề hiển thị và thông điệp
> lỗi cho người dùng viết tiếng Việt.

## 1. Nguyên tắc nhập dữ liệu

1. **Kiểm tra trước, ghi sau.** Mọi đợt nhập đi qua bước kiểm tra (dry-run)
   báo lỗi từng dòng trước khi ghi thật; người nhập xem báo cáo kiểm tra rồi
   mới xác nhận ghi. Không ghi một phần lặng lẽ rồi mới báo lỗi.
2. **Idempotent theo đợt nhập.** Mỗi đợt nhập có mã đợt (`import_batch_id`) và
   khóa chống trùng phía client; bấm xác nhận hai lần hoặc gửi lại cùng file
   không tạo hai bộ tài khoản. Nhập lại file đã sửa chỉ xử lý dòng chưa thành
   công theo quy tắc mục 5.
3. **Không tự suy đoán danh tính.** Trùng SĐT/email, tên giống nhau, thiếu
   thông tin liên hệ là trường hợp cần người quyết định, không tự gộp tài
   khoản hay tự chọn bản ghi "có vẻ đúng".
4. **Quay lui được.** Trước đợt nhập lớn phải có sao lưu và danh sách bản ghi
   đợt nhập sẽ tạo/sửa; quay lui theo mục 8 không xóa cứng dữ liệu đã phát
   sinh nghiệp vụ thật.
5. **Phân quyền và kiểm toán.** Chỉ vai trò được cấp quyền nhập dữ liệu
   (dự kiến `SUPER_ADMIN`, `ACADEMIC_MANAGER` và vai trò giáo vụ được ủy
   quyền theo RBAC 8 vai trò) mới nhập được; mọi đợt nhập ghi audit log: ai
   nhập, file nào (mã băm file), bao nhiêu dòng, kết quả từng dòng.

## 2. Mẫu Excel nhập học viên

Hệ thống cung cấp file mẫu tải xuống (`.xlsx`) gồm sheet dữ liệu, sheet hướng
dẫn và sheet danh mục giá trị cho phép. Cột trong file dùng tên tiếng Anh ổn
định ở hàng tiêu đề kỹ thuật kèm tiêu đề tiếng Việt hiển thị; đổi tên cột
trong mẫu phải tăng phiên bản mẫu và hệ thống báo rõ khi nhận file mẫu cũ.

| Cột (tiếng Anh) | Bắt buộc | Quy tắc |
| --- | --- | --- |
| `student_code` | Không | Mã học viên hiện có của trung tâm; nếu có phải duy nhất, dùng để đối chiếu hệ cũ |
| `full_name` | Có | Họ tên học viên; chuẩn hóa khoảng trắng, giữ dấu tiếng Việt |
| `date_of_birth` | Không | Ngày sinh định dạng `YYYY-MM-DD`; không nhận ngày tương lai |
| `gender` | Không | Giá trị trong danh mục mẫu, không tự nhập văn bản tự do |
| `phone` | Có điều kiện | SĐT học viên; bắt buộc nếu không có email và không có phụ huynh liên kết |
| `email` | Có điều kiện | Email học viên; kiểm tra định dạng, chuẩn hóa chữ thường |
| `parent_full_name` | Không | Họ tên phụ huynh/người giám hộ |
| `parent_phone` | Không | SĐT phụ huynh; dùng liên kết tài khoản phụ huynh |
| `parent_email` | Không | Email phụ huynh |
| `parent_relationship` | Khi có phụ huynh | Quan hệ với học viên theo danh mục mẫu |
| `campus_code` | Không | Mã cơ sở; phải tồn tại trong hệ thống |
| `note` | Không | Ghi chú vận hành; không chứa mật khẩu hay dữ liệu nhạy cảm không cần thiết |

Quy tắc định dạng chung:

- SĐT lưu dạng văn bản để không mất số 0 đầu; hệ thống chuẩn hóa bỏ khoảng
  trắng/dấu chấm, quy về một định dạng duy nhất trước khi so trùng. File mẫu
  định dạng sẵn cột SĐT là văn bản và hướng dẫn không để Excel tự đổi thành
  số/dạng khoa học.
- Ngày tháng theo `YYYY-MM-DD`; không đoán định dạng ngày mơ hồ kiểu
  `01/02/2026` là ngày 1 tháng 2 hay 2 tháng 1 — dòng mơ hồ bị báo lỗi để sửa.
- Không gộp nhiều học viên trong một ô, không dùng ô gộp (merged cells) trong
  vùng dữ liệu, một dòng một học viên.
- Giới hạn kích thước file và số dòng mỗi đợt theo cấu hình; đợt lớn hơn giới
  hạn phải chia nhỏ hoặc chạy nền có báo tiến độ, không để request treo.

## 3. Mẫu nhập lớp và ghi danh

Nhập lớp học (khi di trú dữ liệu nền) dùng mẫu riêng: mã lớp, khóa học, cơ sở/
phòng, giáo viên chính/trợ giảng (theo mã hoặc email đã tồn tại), ngày khai
giảng/kết thúc, lịch lặp (thứ, giờ bắt đầu/kết thúc), sĩ số tối đa, trạng thái
lớp. Quy tắc:

- Giáo viên/phòng/khóa học tham chiếu phải tồn tại trước; dòng tham chiếu
  không tồn tại bị báo lỗi, không tự tạo giáo viên/phòng mới từ file lớp.
- Lịch nhập vào phải qua cùng kiểm tra chống trùng phòng/giáo viên như tạo lớp
  thủ công; xung đột báo theo dòng kèm buổi xung đột.
- Ghi danh hàng loạt vào lớp có sẵn dùng mẫu học viên mục 2 cộng cột tùy chọn
  `enrollment_status`, `tuition_fee_vnd` (số nguyên VND), `discount_code` nếu
  áp dụng. Số tiền trong file chỉ là dữ liệu di trú cần đối chiếu; học phí
  chính thức tính theo cấu hình khóa học/chính sách đã chốt, chênh lệch phải
  được báo trong bước kiểm tra chứ không lặng lẽ ghi đè.

## 4. Tạo hàng loạt theo lớp

Luồng dự kiến cho `POST /api/v1/admin/classes/{id}/students/bulk`:

1. Giáo vụ chọn lớp đích, tải mẫu, điền danh sách học viên của lớp.
2. Tải file lên → hệ thống kiểm tra (dry-run): định dạng từng dòng, trùng
   trong file, trùng với dữ liệu hiện có, sĩ số lớp còn trống, học viên đã
   ghi danh lớp này chưa.
3. Màn hình kết quả kiểm tra hiển thị: số dòng hợp lệ, số dòng lỗi, số dòng
   trùng cần quyết định, sĩ số sau khi nhập. Người nhập chọn cách xử lý dòng
   trùng theo mục 5 rồi xác nhận.
4. Hệ thống ghi trong transaction theo lô: tạo tài khoản học viên (trạng thái
   chờ kích hoạt), hồ sơ học viên, liên kết phụ huynh, ghi danh vào lớp; gửi
   mã kích hoạt qua kênh thông báo đã chốt bằng outbox (xem
   [external-integrations.md](../03-backend-data/external-integrations.md) mục 3), không gửi
   mật khẩu mặc định dùng chung.
5. Báo cáo kết quả đợt nhập tải xuống được: từng dòng thành công (mã học viên
   được tạo) hoặc lỗi (mã lỗi + thông điệp tiếng Việt + cách sửa).

Tạo hàng loạt không bỏ qua kiểm tra sĩ số và trạng thái lớp: lớp đã đóng/khóa
ghi danh hoặc vượt sĩ số tối đa thì báo lỗi rõ ràng, không tự mở rộng sĩ số.

## 5. Chống trùng SĐT/email và xử lý dòng trùng

### 5.1. Khóa nhận diện và phạm vi duy nhất

- Email chuẩn hóa (cắt khoảng trắng, chữ thường) duy nhất trong phạm vi tài
  khoản đăng nhập. SĐT chuẩn hóa duy nhất trong phạm vi tài khoản đăng nhập
  nếu SĐT được dùng làm tên đăng nhập/kênh OTP; nếu trung tâm cho phép anh chị
  em dùng chung SĐT phụ huynh, SĐT phụ huynh không phải khóa duy nhất của học
  viên mà là thuộc tính liên kết — quy tắc này phải chốt trước khi code và ghi
  lại tại đây.
- Ràng buộc duy nhất đặt ở cơ sở dữ liệu (unique index trên giá trị đã chuẩn
  hóa) làm lớp phòng thủ cuối; kiểm tra trong code chỉ để báo lỗi thân thiện.
  Hai đợt nhập đồng thời chứa cùng một email thì chỉ một đợt tạo được tài
  khoản, đợt còn lại nhận lỗi trùng theo dòng — không dựa vào kiểm tra-rồi-ghi
  tách rời.
- `student_code` (nếu dùng) duy nhất toàn hệ thống; trùng mã là lỗi cần xử lý,
  không tự sinh mã mới thay thế lặng lẽ.

### 5.2. Các loại trùng và cách xử lý

| Tình huống | Xử lý mặc định |
| --- | --- |
| Trùng ngay trong file (hai dòng cùng email/SĐT/mã) | Báo lỗi cả các dòng liên quan, không nhập dòng nào trong nhóm trùng cho tới khi sửa file |
| Trùng với học viên đã tồn tại, thông tin khớp | Đề xuất "dùng hồ sơ hiện có" (chỉ thêm ghi danh nếu nhập theo lớp), người nhập xác nhận |
| Trùng email/SĐT nhưng tên/ngày sinh khác | Chặn dòng, yêu cầu người có thẩm quyền quyết định: sửa file, dùng hồ sơ cũ, hay tạo hồ sơ riêng với liên hệ khác |
| SĐT phụ huynh trùng, học viên khác nhau | Liên kết cùng tài khoản phụ huynh với nhiều học viên sau khi xác nhận quan hệ |
| Học viên đã ghi danh lớp đích | Báo "đã ghi danh", không tạo ghi danh thứ hai; ràng buộc unique theo (lớp, học viên) ở cơ sở dữ liệu |
| Tài khoản đã bị khóa/xóa mềm | Không tự kích hoạt lại qua import; báo lỗi để xử lý theo quy trình tài khoản |

Không tự gộp hai hồ sơ học viên chỉ vì giống tên hoặc giống SĐT phụ huynh.
Gộp hồ sơ (nếu cần) là chức năng riêng có phê duyệt và audit log.

### 5.3. Nhập lại file đã sửa

Người nhập sửa các dòng lỗi và tải lại: hệ thống nhận diện dòng đã thành công
ở đợt trước theo mã học viên/email/SĐT đã chuẩn hóa và bỏ qua hoặc báo "đã
nhập" thay vì tạo trùng. Báo cáo đợt nhập mới liên kết tới đợt nhập gốc để
truy vết.

## 6. Báo lỗi từng dòng

- Mỗi dòng lỗi trả về: số dòng trong file, cột gây lỗi, mã lỗi tiếng Anh ổn
  định (ví dụ `IMPORT_DUPLICATE_EMAIL`, `IMPORT_INVALID_PHONE`,
  `IMPORT_CLASS_FULL`, `IMPORT_REFERENCE_NOT_FOUND`), thông điệp tiếng Việt
  giải thích cách sửa. Không trả lỗi chung chung "file không hợp lệ" khi lỗi
  xác định được theo dòng.
- File kết quả tải xuống giữ nguyên dữ liệu gốc cộng cột kết quả/mã lỗi để
  người nhập sửa trực tiếp trên file đó; file kết quả chứa dữ liệu cá nhân nên
  chỉ người nhập và vai trò được quyền mới tải được, link tải có thời hạn.
- Lỗi cấu trúc file (thiếu cột bắt buộc, sai phiên bản mẫu, file hỏng, quá
  giới hạn kích thước) báo ở cấp file trước khi kiểm tra dòng.
- Chế độ ghi: mặc định **toàn bộ hoặc không** cho một đợt nhỏ (một dòng lỗi
  thì không ghi dòng nào) để tránh trạng thái nửa vời; với đợt di trú lớn,
  chủ dự án có thể chọn ghi các dòng hợp lệ và giữ dòng lỗi để xử lý sau —
  lựa chọn này hiển thị rõ trước khi xác nhận và ghi vào biên bản đợt nhập,
  không tự thay đổi giữa các đợt.

## 7. Đối chiếu trước/sau và chạy song song hệ cũ

### 7.1. Đối chiếu trước khi nhập

- [ ] Đếm số dòng nguồn theo nhóm: học viên, phụ huynh, lớp, ghi danh; ghi số
      liệu vào biên bản di trú.
- [ ] Kiểm tra khóa đối chiếu (`student_code`, mã lớp) đầy đủ và duy nhất ở
      nguồn; dòng thiếu khóa được liệt kê để bổ sung trước.
- [ ] Sao lưu cơ sở dữ liệu đích ngay trước đợt nhập lớn và xác nhận bản sao
      lưu đọc được (xem [deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md)
      mục 6).
- [ ] Chạy dry-run trên staging với file thật đã ẩn danh hoặc file mẫu cùng
      cấu trúc khi đợt nhập là lần đầu/lớn.

### 7.2. Đối chiếu sau khi nhập

Báo cáo đối chiếu tự động sau mỗi đợt: số dòng nguồn, số tạo mới, số dùng hồ
sơ hiện có, số lỗi, số bỏ qua; tổng học viên/lớp/ghi danh trước và sau; kiểm
tra mẫu ngẫu nhiên một số hồ sơ (tên, liên hệ, lớp, học phí) với nguồn; kiểm
tra không có ghi danh trùng, không vượt sĩ số, không tài khoản thiếu kênh kích
hoạt. Chênh lệch chưa giải thích được thì chưa đóng đợt nhập.

### 7.3. Chạy song song với hệ cũ

Khi chuyển đổi từ hệ cũ/spreadsheet:

1. **Đóng băng cấu trúc, không đóng băng vận hành:** chốt thời điểm chụp dữ
   liệu nguồn; thay đổi phát sinh sau thời điểm chụp ghi vào danh sách bù
   (delta) để nhập bổ sung, tránh hai nơi cùng sửa một hồ sơ không kiểm soát.
2. **Nhập thử một phạm vi nhỏ** (một cơ sở hoặc một nhóm lớp) vào staging/
   production theo đúng quy trình, đối chiếu và cho giáo vụ dùng thử trước khi
   nhập toàn bộ.
3. **Chạy song song có thời hạn:** trong giai đoạn chuyển đổi, quy định rõ hệ
   nào là nguồn sự thật cho từng loại dữ liệu (ví dụ điểm danh ghi ở LMS, học
   phí vẫn đối soát ở hệ cũ tới ngày chốt). Không để hai hệ cùng là nguồn sự
   thật cho cùng một dữ liệu.
4. **Ngày chuyển đổi chính thức:** nhập delta cuối, đối chiếu tổng, khóa ghi
   ở hệ cũ (chỉ đọc), thông báo cho giáo viên/học viên/phụ huynh kênh đăng
   nhập và hỗ trợ.
5. **Giữ hệ cũ ở chế độ chỉ đọc** trong thời gian chủ dự án chốt để tra cứu và
   đối soát; xuất bản lưu trữ dữ liệu cũ kèm biên bản di trú trước khi tắt hẳn.

## 8. Quay lui dữ liệu

- **Trước khi ghi:** dry-run và xác nhận là đường quay lui rẻ nhất; hủy ở bước
  kiểm tra không để lại dữ liệu.
- **Sau khi ghi, chưa phát sinh nghiệp vụ:** quay lui theo mã đợt nhập — xóa
  mềm (soft delete theo ADR-0005) đúng các bản ghi đợt nhập đã tạo (tài khoản,
  hồ sơ, liên kết, ghi danh), thu hồi mã kích hoạt chưa dùng, ghi audit log lý
  do quay lui. Không xóa cứng để còn truy vết.
- **Đã phát sinh nghiệp vụ thật** (điểm danh, bài nộp, thanh toán trên hồ sơ
  nhập sai): không quay lui hàng loạt; xử lý từng hồ sơ theo quy trình sửa dữ
  liệu có phê duyệt (chuyển ghi danh, gộp hồ sơ, điều chỉnh học phí) để không
  mất lịch sử thật.
- **Khôi phục từ sao lưu** chỉ khi đợt nhập làm hỏng dữ liệu diện rộng và
  không sửa được theo đợt; quyết định cần chủ dự án đồng ý sau khi liệt kê dữ
  liệu hợp lệ sẽ mất kể từ bản sao lưu, theo
  [deployment-and-operations.md](../06-operations-customers/deployment-and-operations.md) mục 4 và 6.
- Mọi quay lui ghi biên bản: đợt nhập, lý do, phạm vi bản ghi, người thực hiện,
  kết quả đối chiếu sau quay lui.

## 9. Bảo mật và quyền riêng tư khi nhập

- File tải lên kiểm tra loại file theo nội dung thật, giới hạn dung lượng,
  lưu ngoài thư mục công khai, xóa file gốc theo lịch giữ dữ liệu đã chốt sau
  khi đợt nhập đóng.
- Không nhập mật khẩu từ Excel; tài khoản tạo hàng loạt kích hoạt bằng mã mời
  dùng một lần qua kênh đã xác thực. Không in danh sách mã kích hoạt ra file
  báo cáo dùng chung.
- Quyền nhập tách khỏi quyền xem báo cáo lỗi của đợt nhập người khác; nhật ký
  kiểm toán ghi mọi lần tải file kết quả chứa dữ liệu cá nhân.

## 10. Checklist một đợt nhập/di trú

- [ ] File đúng phiên bản mẫu, đã kiểm tra SĐT dạng văn bản và ngày `YYYY-MM-DD`.
- [ ] Dry-run xong, báo lỗi từng dòng đã được xử lý hoặc chấp nhận rõ ràng.
- [ ] Dòng trùng SĐT/email/mã đã có quyết định của người có thẩm quyền.
- [ ] Sao lưu trước đợt nhập lớn đã hoàn tất và đọc được.
- [ ] Chế độ ghi (toàn bộ hoặc không / ghi dòng hợp lệ) đã chọn và ghi biên bản.
- [ ] Sau ghi: báo cáo đối chiếu khớp số liệu nguồn, kiểm tra mẫu đạt.
- [ ] Mã kích hoạt đã gửi qua outbox, nhật ký gửi kiểm tra được; không gửi trùng.
- [ ] Biên bản đợt nhập đóng: mã đợt, mã băm file, số liệu, người nhập, kết quả.

## 11. Câu hỏi mở cần chủ dự án chốt

1. SĐT có phải khóa đăng nhập duy nhất không, hay anh chị em được dùng chung
   SĐT phụ huynh? Email có bắt buộc với học viên nhỏ tuổi không?
2. Mã học viên hiện tại (`student_code`) có tồn tại và duy nhất không; quy tắc
   sinh mã mới cho học viên nhập từ Excel?
3. Hệ cũ hiện tại là gì (spreadsheet/phần mềm), dữ liệu nào cần di trú ngoài
   học viên/lớp (điểm danh lịch sử, học phí/công nợ, điểm số) và thời gian chạy
   song song dự kiến?
4. Chế độ ghi mặc định cho đợt lớn: toàn bộ hoặc không, hay ghi dòng hợp lệ?
5. Thời gian giữ file Excel gốc/file báo lỗi và ai được quyền tải chúng?
