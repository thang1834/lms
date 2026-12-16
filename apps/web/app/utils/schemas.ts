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
