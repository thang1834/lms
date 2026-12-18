import { z } from 'zod';

/**
 * Shared form schemas (validation-rules.md): the client validates for
 * fast feedback, the backend re-validates for safety and stays the
 * source of truth for password policy.
 *
 * Required string fields repeat their first rule message in the
 * `z.string({ message })` constructor: an untouched field is
 * `undefined`, which fails the type check before any chained rule
 * runs, and without the constructor message Zod would surface its
 * default English text instead of the Vietnamese field message.
 */
export const emailSchema = z
  .string({ message: 'Nhập email.' })
  .trim()
  .min(1, 'Nhập email.')
  .email('Email không đúng định dạng.');

export const passwordSchema = z
  .string({ message: 'Nhập mật khẩu.' })
  .min(8, 'Mật khẩu tối thiểu 8 ký tự.');

export const loginSchema = z.object({
  email: emailSchema,
  password: z.string({ message: 'Nhập mật khẩu.' }).min(1, 'Nhập mật khẩu.'),
});

export const twoFactorSchema = z.object({
  code: z.string({ message: 'Mã xác thực gồm 6 chữ số.' }).trim().regex(/^\d{6}$/, 'Mã xác thực gồm 6 chữ số.'),
});

export const forgotPasswordSchema = z.object({ email: emailSchema });

export const resetPasswordSchema = z
  .object({
    code: z.string({ message: 'Nhập mã đặt lại mật khẩu.' }).trim().min(1, 'Nhập mã đặt lại mật khẩu.'),
    newPassword: passwordSchema,
    confirmPassword: z.string({ message: 'Nhập lại mật khẩu mới.' }).min(1, 'Nhập lại mật khẩu mới.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  });

export const activateSchema = z
  .object({
    code: z.string({ message: 'Nhập mã kích hoạt.' }).trim().min(1, 'Nhập mã kích hoạt.'),
    newPassword: passwordSchema,
    confirmPassword: z.string({ message: 'Nhập lại mật khẩu.' }).min(1, 'Nhập lại mật khẩu.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  });

export const changePasswordSchema = z
  .object({
    currentPassword: z.string({ message: 'Nhập mật khẩu hiện tại.' }).min(1, 'Nhập mật khẩu hiện tại.'),
    newPassword: passwordSchema,
    confirmPassword: z.string({ message: 'Nhập lại mật khẩu mới.' }).min(1, 'Nhập lại mật khẩu mới.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  })
  .refine((value) => value.newPassword !== value.currentPassword, {
    message: 'Mật khẩu mới phải khác mật khẩu hiện tại.',
    path: ['newPassword'],
  });

export const registerSchema = z.object({
  fullName: z.string({ message: 'Nhập họ tên.' }).trim().min(2, 'Nhập họ tên.'),
  email: emailSchema,
  password: passwordSchema,
  role: z.enum(['student', 'parent']),
});

export const verifyOtpSchema = z.object({
  code: z.string({ message: 'Mã xác thực gồm 6 chữ số.' }).trim().regex(/^\d{6}$/, 'Mã xác thực gồm 6 chữ số.'),
});

export const createStaffSchema = z.object({
  fullName: z.string({ message: 'Nhập họ tên.' }).trim().min(2, 'Nhập họ tên.'),
  email: emailSchema,
  password: passwordSchema,
  roles: z.array(z.string()).min(1, 'Chọn ít nhất một vai trò.'),
});

export const createStudentSchema = z.object({
  fullName: z.string({ message: 'Nhập họ tên.' }).trim().min(2, 'Nhập họ tên.'),
  email: emailSchema,
});

export const resetUserPasswordSchema = z
  .object({
    newPassword: passwordSchema,
    confirmPassword: z.string({ message: 'Nhập lại mật khẩu tạm.' }).min(1, 'Nhập lại mật khẩu tạm.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  });

// Platform administration forms. Numeric fields stay strings in the
// form (empty means null: "contact sales" for the price, unlimited for
// a limit) and the page converts them before sending; the ranges mirror
// the backend validation in the platform handler.
const slugSchema = (maxLength: number, message: string) =>
  z
    .string({ message })
    .trim()
    .toLowerCase()
    .min(2, message)
    .max(maxLength, message)
    .regex(/^[a-z0-9]+(?:-[a-z0-9]+)*$/, message);

const optionalIntegerSchema = (min: number, max: number, message: string) =>
  z
    .string()
    .trim()
    .refine(
      (value) =>
        value === '' ||
        (/^\d+$/.test(value) && Number(value) >= min && Number(value) <= max),
      message,
    );

const requiredIntegerSchema = (min: number, max: number, message: string) =>
  z
    .string({ message })
    .trim()
    .refine(
      (value) => /^\d+$/.test(value) && Number(value) >= min && Number(value) <= max,
      message,
    );

export const createCenterSchema = z.object({
  name: z.string({ message: 'Nhập tên trung tâm.' }).trim().min(2, 'Nhập tên trung tâm.').max(150, 'Tên trung tâm tối đa 150 ký tự.'),
  slug: slugSchema(63, 'Slug gồm chữ thường, số và dấu gạch nối đơn, dài 2–63 ký tự.'),
  servicePlanId: z.string({ message: 'Chọn gói dịch vụ.' }).min(1, 'Chọn gói dịch vụ.'),
  adminFullName: z.string({ message: 'Nhập họ tên quản trị đầu tiên.' }).trim().min(2, 'Nhập họ tên quản trị đầu tiên.'),
  adminEmail: emailSchema,
  status: z.enum(['trial', 'active']),
});

export const editCenterSchema = z.object({
  name: z.string({ message: 'Nhập tên trung tâm.' }).trim().min(2, 'Nhập tên trung tâm.').max(150, 'Tên trung tâm tối đa 150 ký tự.'),
  // `none` is the select sentinel for detaching the plan (sent as null).
  servicePlanId: z.string({ message: 'Chọn gói dịch vụ.' }).min(1, 'Chọn gói dịch vụ.'),
  renewDays: optionalIntegerSchema(1, 3660, 'Số ngày gia hạn từ 1 đến 3660, hoặc để trống.'),
});

const servicePlanFields = {
  name: z.string({ message: 'Nhập tên gói.' }).trim().min(2, 'Nhập tên gói.').max(100, 'Tên gói tối đa 100 ký tự.'),
  monthlyPriceVnd: optionalIntegerSchema(
    0,
    1_000_000_000,
    'Giá tháng từ 0 đến 1.000.000.000 ₫, hoặc để trống nếu liên hệ.',
  ),
  maxActiveStudents: optionalIntegerSchema(
    1,
    1_000_000,
    'Giới hạn học viên là số nguyên dương, hoặc để trống nếu không giới hạn.',
  ),
  maxCampuses: optionalIntegerSchema(
    1,
    10_000,
    'Giới hạn cơ sở là số nguyên dương, hoặc để trống nếu không giới hạn.',
  ),
  storageLimitGb: optionalIntegerSchema(
    1,
    1_000_000,
    'Dung lượng là số nguyên dương (GB), hoặc để trống nếu không giới hạn.',
  ),
  trialDays: requiredIntegerSchema(0, 365, 'Ngày dùng thử từ 0 đến 365.'),
  sortOrder: z
    .string()
    .trim()
    .regex(/^-?\d+$/, 'Thứ tự hiển thị là số nguyên.'),
};

export const createServicePlanSchema = z.object({
  code: slugSchema(50, 'Mã gói gồm chữ thường, số và dấu gạch nối đơn, dài 2–50 ký tự.'),
  ...servicePlanFields,
});

export const editServicePlanSchema = z.object({
  ...servicePlanFields,
  isActive: z.boolean(),
});

const codeSchema = z
  .string({ message: 'Nhập mã.' })
  .trim()
  .regex(/^[A-Za-z0-9_-]{1,20}$/, 'Mã gồm 1-20 ký tự chữ, số, dấu gạch ngang hoặc gạch dưới.');

export const campusSchema = z.object({
  code: codeSchema,
  name: z.string({ message: 'Nhập tên cơ sở.' }).trim().min(2, 'Nhập tên cơ sở.').max(120, 'Tên tối đa 120 ký tự.'),
  address: z.string().trim().max(300, 'Địa chỉ tối đa 300 ký tự.').optional(),
  phone: z
    .string()
    .trim()
    .regex(
      /^(\+84|0)[0-9 .()-]{8,14}$|^$/,
      'Số điện thoại Việt Nam chưa đúng định dạng.',
    )
    .optional(),
  status: z.enum(['active', 'inactive']),
});

export const roomSchema = z.object({
  campusId: z.string({ message: 'Chọn cơ sở.' }).min(1, 'Chọn cơ sở.'),
  code: codeSchema,
  name: z.string({ message: 'Nhập tên phòng.' }).trim().min(2, 'Nhập tên phòng.').max(120, 'Tên tối đa 120 ký tự.'),
  capacity: z.coerce
    .number({ message: 'Nhập sức chứa.' })
    .int('Sức chứa là số nguyên.')
    .min(1, 'Sức chứa tối thiểu 1 chỗ.')
    .max(1000, 'Sức chứa tối đa 1000 chỗ.'),
  roomType: z.enum(['classroom', 'computer_lab', 'lab', 'music', 'art', 'meeting', 'other']),
  status: z.enum(['active', 'inactive', 'maintenance']),
});

export const subjectSchema = z.object({
  code: codeSchema,
  name: z.string({ message: 'Nhập tên môn học.' }).trim().min(2, 'Nhập tên môn học.').max(160, 'Tên tối đa 160 ký tự.'),
  description: z.string().trim().max(2000, 'Mô tả tối đa 2000 ký tự.').optional(),
  status: z.enum(['active', 'inactive']),
});

export const courseSchema = z
  .object({
    subjectId: z.string({ message: 'Chọn môn học.' }).min(1, 'Chọn môn học.'),
    code: codeSchema,
    name: z.string({ message: 'Nhập tên khoá học.' }).trim().min(2, 'Nhập tên khoá học.').max(160, 'Tên tối đa 160 ký tự.'),
    description: z.string().trim().max(2000, 'Mô tả tối đa 2000 ký tự.').optional(),
    targetAudience: z.enum(['children', 'students', 'working_learners', 'all']),
    minAge: z.coerce.number().int().min(3, 'Tuổi tối thiểu từ 3.').max(100).nullable().optional(),
    maxAge: z.coerce.number().int().min(3).max(100, 'Tuổi tối đa 100.').nullable().optional(),
    totalSessions: z.coerce
      .number({ message: 'Nhập số buổi.' })
      .int('Số buổi là số nguyên.')
      .min(1, 'Tối thiểu 1 buổi.')
      .max(500, 'Tối đa 500 buổi.'),
    sessionDurationMinutes: z.coerce
      .number({ message: 'Nhập thời lượng buổi.' })
      .int('Thời lượng là số nguyên phút.')
      .min(15, 'Tối thiểu 15 phút/buổi.')
      .max(480, 'Tối đa 480 phút/buổi.'),
    tuitionFeeVnd: z.coerce
      .number({ message: 'Nhập học phí tham chiếu.' })
      .int('Học phí là số nguyên VND.')
      .min(0, 'Học phí không âm.'),
    status: z.enum(['draft', 'published', 'archived']),
  })
  .refine(
    (value) =>
      value.minAge == null || value.maxAge == null || value.minAge <= value.maxAge,
    { message: 'Tuổi tối thiểu không được lớn hơn tuổi tối đa.', path: ['maxAge'] },
  );

export const classSchema = z
  .object({
    courseId: z.string({ message: 'Chọn khoá học.' }).min(1, 'Chọn khoá học.'),
    campusId: z.string({ message: 'Chọn cơ sở.' }).min(1, 'Chọn cơ sở.'),
    code: codeSchema,
    name: z.string({ message: 'Nhập tên lớp.' }).trim().min(2, 'Nhập tên lớp.').max(160, 'Tên tối đa 160 ký tự.'),
    teacherId: z.string().trim().optional(),
    assistantId: z.string().trim().optional(),
    capacity: z.coerce
      .number({ message: 'Nhập sĩ số tối đa.' })
      .int('Sĩ số là số nguyên.')
      .min(1, 'Sĩ số tối thiểu 1.')
      .max(500, 'Sĩ số tối đa 500.'),
    startDate: z.string({ message: 'Chọn ngày khai giảng.' }).regex(/^\d{4}-\d{2}-\d{2}$/, 'Chọn ngày khai giảng.'),
    endDate: z
      .string()
      .regex(/^\d{4}-\d{2}-\d{2}$|^$/, 'Ngày kết thúc chưa đúng định dạng.')
      .optional(),
    status: z.enum(['planned', 'ongoing', 'completed', 'cancelled']),
  })
  .refine((value) => !value.endDate || value.endDate >= value.startDate, {
    message: 'Ngày kết thúc không được trước ngày khai giảng.',
    path: ['endDate'],
  });

export const generateSessionsSchema = z
  .object({
    weekdays: z
      .array(z.number().int().min(1).max(7))
      .min(1, 'Chọn ít nhất một thứ trong tuần.'),
    startTime: z.string({ message: 'Giờ bắt đầu dạng HH:MM.' }).regex(/^([01]\d|2[0-3]):[0-5]\d$/, 'Giờ bắt đầu dạng HH:MM.'),
    endTime: z.string({ message: 'Giờ kết thúc dạng HH:MM.' }).regex(/^([01]\d|2[0-3]):[0-5]\d$/, 'Giờ kết thúc dạng HH:MM.'),
    roomId: z.string().trim().optional(),
    fromDate: z
      .string()
      .regex(/^\d{4}-\d{2}-\d{2}$|^$/, 'Ngày bắt đầu chưa đúng định dạng.')
      .optional(),
    toDate: z
      .string()
      .regex(/^\d{4}-\d{2}-\d{2}$|^$/, 'Ngày kết thúc chưa đúng định dạng.')
      .optional(),
    topic: z.string().trim().max(300, 'Chủ đề tối đa 300 ký tự.').optional(),
  })
  .refine((value) => value.endTime > value.startTime, {
    message: 'Giờ kết thúc phải sau giờ bắt đầu.',
    path: ['endTime'],
  })
  .refine((value) => !value.fromDate || !value.toDate || value.toDate >= value.fromDate, {
    message: 'Ngày kết thúc không được trước ngày bắt đầu.',
    path: ['toDate'],
  });

export const sessionSchema = z
  .object({
    roomId: z.string().trim().optional(),
    date: z.string({ message: 'Chọn ngày học.' }).regex(/^\d{4}-\d{2}-\d{2}$/, 'Chọn ngày học.'),
    startTime: z.string({ message: 'Giờ bắt đầu dạng HH:MM.' }).regex(/^([01]\d|2[0-3]):[0-5]\d$/, 'Giờ bắt đầu dạng HH:MM.'),
    endTime: z.string({ message: 'Giờ kết thúc dạng HH:MM.' }).regex(/^([01]\d|2[0-3]):[0-5]\d$/, 'Giờ kết thúc dạng HH:MM.'),
    topic: z.string().trim().max(300, 'Chủ đề tối đa 300 ký tự.').optional(),
  })
  .refine((value) => value.endTime > value.startTime, {
    message: 'Giờ kết thúc phải sau giờ bắt đầu.',
    path: ['endTime'],
  });

export const enrollStudentSchema = z.object({
  studentUserId: z.string({ message: 'Chọn học viên hoặc nhập mã tài khoản học viên.' }).trim().min(1, 'Chọn học viên hoặc nhập mã tài khoản học viên.'),
});

export const bulkEnrollSchema = z.object({
  rowsText: z
    .string()
    .trim()
    .min(1, 'Nhập danh sách học viên, mỗi dòng một học viên: email, Họ tên.'),
});
