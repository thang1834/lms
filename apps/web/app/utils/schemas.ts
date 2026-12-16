import { z } from 'zod';

/**
 * Shared form schemas (validation-rules.md): the client validates for
 * fast feedback, the backend re-validates for safety and stays the
 * source of truth for password policy.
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
  password: z.string().min(1, 'Nhập mật khẩu.'),
});

export const twoFactorSchema = z.object({
  code: z.string().trim().regex(/^\d{6}$/, 'Mã xác thực gồm 6 chữ số.'),
});

export const forgotPasswordSchema = z.object({ email: emailSchema });

export const resetPasswordSchema = z
  .object({
    code: z.string().trim().min(1, 'Nhập mã đặt lại mật khẩu.'),
    newPassword: passwordSchema,
    confirmPassword: z.string().min(1, 'Nhập lại mật khẩu mới.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  });

export const activateSchema = z
  .object({
    code: z.string().trim().min(1, 'Nhập mã kích hoạt.'),
    newPassword: passwordSchema,
    confirmPassword: z.string().min(1, 'Nhập lại mật khẩu.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  });

export const changePasswordSchema = z
  .object({
    currentPassword: z.string().min(1, 'Nhập mật khẩu hiện tại.'),
    newPassword: passwordSchema,
    confirmPassword: z.string().min(1, 'Nhập lại mật khẩu mới.'),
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
  fullName: z.string().trim().min(2, 'Nhập họ tên.'),
  email: emailSchema,
  password: passwordSchema,
  role: z.enum(['student', 'parent']),
});

export const verifyOtpSchema = z.object({
  code: z.string().trim().regex(/^\d{6}$/, 'Mã xác thực gồm 6 chữ số.'),
});

export const createStaffSchema = z.object({
  fullName: z.string().trim().min(2, 'Nhập họ tên.'),
  email: emailSchema,
  password: passwordSchema,
  roles: z.array(z.string()).min(1, 'Chọn ít nhất một vai trò.'),
});

export const createStudentSchema = z.object({
  fullName: z.string().trim().min(2, 'Nhập họ tên.'),
  email: emailSchema,
});

export const resetUserPasswordSchema = z
  .object({
    newPassword: passwordSchema,
    confirmPassword: z.string().min(1, 'Nhập lại mật khẩu tạm.'),
  })
  .refine((value) => value.newPassword === value.confirmPassword, {
    message: 'Mật khẩu nhập lại chưa khớp.',
    path: ['confirmPassword'],
  });

const codeSchema = z
  .string({ message: 'Nhập mã.' })
  .trim()
  .regex(/^[A-Za-z0-9_-]{1,20}$/, 'Mã gồm 1-20 ký tự chữ, số, dấu gạch ngang hoặc gạch dưới.');

export const campusSchema = z.object({
  code: codeSchema,
  name: z.string().trim().min(2, 'Nhập tên cơ sở.').max(120, 'Tên tối đa 120 ký tự.'),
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
  campusId: z.string().min(1, 'Chọn cơ sở.'),
  code: codeSchema,
  name: z.string().trim().min(2, 'Nhập tên phòng.').max(120, 'Tên tối đa 120 ký tự.'),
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
  name: z.string().trim().min(2, 'Nhập tên môn học.').max(160, 'Tên tối đa 160 ký tự.'),
  description: z.string().trim().max(2000, 'Mô tả tối đa 2000 ký tự.').optional(),
  status: z.enum(['active', 'inactive']),
});

export const courseSchema = z
  .object({
    subjectId: z.string().min(1, 'Chọn môn học.'),
    code: codeSchema,
    name: z.string().trim().min(2, 'Nhập tên khoá học.').max(160, 'Tên tối đa 160 ký tự.'),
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
