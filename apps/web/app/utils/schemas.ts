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
  name: z.string().trim().min(2, 'Nhập tên trung tâm.').max(150, 'Tên trung tâm tối đa 150 ký tự.'),
  slug: slugSchema(63, 'Slug gồm chữ thường, số và dấu gạch nối đơn, dài 2–63 ký tự.'),
  servicePlanId: z.string().min(1, 'Chọn gói dịch vụ.'),
  adminFullName: z.string().trim().min(2, 'Nhập họ tên quản trị đầu tiên.'),
  adminEmail: emailSchema,
  status: z.enum(['trial', 'active']),
});

export const editCenterSchema = z.object({
  name: z.string().trim().min(2, 'Nhập tên trung tâm.').max(150, 'Tên trung tâm tối đa 150 ký tự.'),
  // `none` is the select sentinel for detaching the plan (sent as null).
  servicePlanId: z.string().min(1, 'Chọn gói dịch vụ.'),
  renewDays: optionalIntegerSchema(1, 3660, 'Số ngày gia hạn từ 1 đến 3660, hoặc để trống.'),
});

const servicePlanFields = {
  name: z.string().trim().min(2, 'Nhập tên gói.').max(100, 'Tên gói tối đa 100 ký tự.'),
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
