/**
 * Role labels and permission-aware navigation (ui-design-rules.md:
 * hide menu entries the account cannot use; the backend remains the
 * final authorization gate).
 */
export const ROLE_LABELS: Record<string, string> = {
  PLATFORM_ADMIN: 'Quản trị nền tảng',
  SUPER_ADMIN: 'Quản trị trung tâm',
  ACADEMIC_MANAGER: 'Quản lý đào tạo',
  CLASS_COORDINATOR: 'Chuyên viên vận hành lớp',
  TEACHER: 'Giáo viên',
  TA: 'Trợ giảng',
  EXAMINER: 'Giám khảo',
  STUDENT: 'Học viên',
  PARENT: 'Phụ huynh',
};

export function roleLabel(role: string): string {
  return ROLE_LABELS[role] ?? role;
}

export interface NavItem {
  label: string;
  icon: string;
  to: string;
  /** Empty means every signed-in account. */
  roles: string[];
}

const STAFF = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA', 'EXAMINER'];

export const NAV_ITEMS: NavItem[] = [
  { label: 'Tổng quan', icon: 'i-lucide-layout-dashboard', to: '/dashboard', roles: [] },
  {
    label: 'Quản trị nền tảng',
    icon: 'i-lucide-building-2',
    to: '/dashboard/platform',
    roles: ['PLATFORM_ADMIN'],
  },
  {
    label: 'Sao lưu & khôi phục',
    icon: 'i-lucide-database-backup',
    to: '/dashboard/backup',
    roles: ['PLATFORM_ADMIN'],
  },
  { label: 'Vận hành trung tâm', icon: 'i-lucide-school', to: '/dashboard', roles: STAFF },
  {
    label: 'Quản trị tài khoản',
    icon: 'i-lucide-users-round',
    to: '/dashboard/admin/users',
    roles: ['SUPER_ADMIN'],
  },
  {
    label: 'Nhật ký kiểm toán',
    icon: 'i-lucide-scroll-text',
    to: '/dashboard/admin/audit-logs',
    roles: ['SUPER_ADMIN'],
  },
  {
    label: 'Cơ sở & phòng học',
    icon: 'i-lucide-building',
    to: '/dashboard/campuses',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'],
  },
  {
    label: 'Môn học & khoá học',
    icon: 'i-lucide-book-open',
    to: '/dashboard/subjects',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Lớp học & lịch học',
    icon: 'i-lucide-calendar-days',
    to: '/dashboard/classes',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'],
  },
  {
    label: 'Ca học hôm nay',
    icon: 'i-lucide-alarm-clock',
    to: '/dashboard/coordinator-today',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Hồ sơ học viên 360°',
    icon: 'i-lucide-id-card',
    to: '/dashboard/student-profiles',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'],
  },
  {
    label: 'Chăm sóc học viên',
    icon: 'i-lucide-heart-handshake',
    to: '/dashboard/care',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Chuyển lớp & bảo lưu',
    icon: 'i-lucide-arrow-left-right',
    to: '/dashboard/transfers',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Học bù & dạy bù',
    icon: 'i-lucide-calendar-clock',
    to: '/dashboard/makeup',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Sự cố buổi học',
    icon: 'i-lucide-siren',
    to: '/dashboard/incidents',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'],
  },
  {
    label: 'Sổ liên lạc điện tử',
    icon: 'i-lucide-mail-open',
    to: '/dashboard/digests',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'PARENT'],
  },
  {
    label: 'Cấp phát học liệu',
    icon: 'i-lucide-backpack',
    to: '/dashboard/materials',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Khoang lái lớp học',
    icon: 'i-lucide-radio-tower',
    to: '/dashboard/cockpit',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA', 'STUDENT'],
  },
  {
    label: 'Chợ dạy thay',
    icon: 'i-lucide-repeat',
    to: '/dashboard/substitute',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'],
  },
  {
    label: 'Lịch rảnh giảng viên',
    icon: 'i-lucide-calendar-check',
    to: '/dashboard/availability',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'],
  },
  {
    label: 'Sổ sư phạm & bài tập mẫu',
    icon: 'i-lucide-notebook-pen',
    to: '/dashboard/pedagogy',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'TA'],
  },
  {
    label: 'Thông báo lớp học',
    icon: 'i-lucide-megaphone',
    to: '/dashboard/broadcasts',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Điểm danh & đánh giá',
    icon: 'i-lucide-clipboard-check',
    to: '/dashboard/attendance',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Bài tập & điểm',
    icon: 'i-lucide-notebook-pen',
    to: '/dashboard/assignments',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Khảo thí & ngân hàng câu hỏi',
    icon: 'i-lucide-file-question',
    to: '/dashboard/exams',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'EXAMINER',
      'STUDENT',
    ],
  },
  {
    label: 'Hội đồng đồ án',
    icon: 'i-lucide-graduation-cap',
    to: '/dashboard/capstone',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Chứng chỉ số',
    icon: 'i-lucide-award',
    to: '/dashboard/certificates',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Cửa hàng khoá học',
    icon: 'i-lucide-shopping-bag',
    to: '/dashboard/store',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'STUDENT', 'PARENT'],
  },
  {
    label: 'Gói luyện thi',
    icon: 'i-lucide-target',
    to: '/dashboard/practice-packs',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'STUDENT', 'PARENT'],
  },
  {
    label: 'Đề giấy & offline',
    icon: 'i-lucide-printer',
    to: '/dashboard/offline-exams',
    roles: ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'],
  },
  {
    label: 'Giám sát phòng thi',
    icon: 'i-lucide-radar',
    to: '/dashboard/exam-proctoring',
    roles: ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'],
  },
  {
    label: 'Ứng dụng thi an toàn',
    icon: 'i-lucide-shield-check',
    to: '/dashboard/exam-client',
    roles: ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER', 'STUDENT'],
  },
  {
    label: 'Phân tích câu hỏi sau thi',
    icon: 'i-lucide-list-checks',
    to: '/dashboard/item-analysis',
    roles: ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'],
  },
  {
    label: 'Thiết bị & phiên bản app',
    icon: 'i-lucide-smartphone',
    to: '/dashboard/devices',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Chống lạm dụng & OTP thi',
    icon: 'i-lucide-shield-check',
    to: '/dashboard/anti-abuse',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Mã giảm giá',
    icon: 'i-lucide-ticket-percent',
    to: '/dashboard/discounts',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Hoàn học phí',
    icon: 'i-lucide-undo-2',
    to: '/dashboard/refunds',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER'],
  },
  {
    label: 'Hoá đơn & công nợ',
    icon: 'i-lucide-receipt',
    to: '/dashboard/invoices',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'STUDENT', 'PARENT'],
  },
  {
    label: 'Hợp đồng đào tạo',
    icon: 'i-lucide-file-signature',
    to: '/dashboard/contracts',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'STUDENT', 'PARENT'],
  },
  {
    label: 'Bảng lương giáo viên',
    icon: 'i-lucide-wallet',
    to: '/dashboard/payroll',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'TA'],
  },
  {
    label: 'Thông báo',
    icon: 'i-lucide-bell',
    to: '/dashboard/notifications',
    roles: [
      'PLATFORM_ADMIN',
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Hỏi đáp lớp học',
    icon: 'i-lucide-messages-square',
    to: '/dashboard/discussions',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA', 'STUDENT'],
  },
  {
    label: 'Hộp thư hỏi đáp',
    icon: 'i-lucide-inbox',
    to: '/dashboard/qa-inbox',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'],
  },
  {
    label: 'Bài giảng & tiến độ',
    icon: 'i-lucide-monitor-play',
    to: '/dashboard/lessons',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Nhóm giáo viên & lớp dùng chung',
    icon: 'i-lucide-users-round',
    to: '/dashboard/teacher-groups',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER'],
  },
  {
    label: 'Lợi nhuận theo lớp',
    icon: 'i-lucide-chart-pie',
    to: '/dashboard/class-profits',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER'],
  },
  {
    label: 'Thiết bị & phòng lab',
    icon: 'i-lucide-monitor-cog',
    to: '/dashboard/equipment',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
    ],
  },
  {
    label: 'Phúc khảo điểm',
    icon: 'i-lucide-scale',
    to: '/dashboard/grade-appeals',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'EXAMINER',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Ghép giáo viên với lớp',
    icon: 'i-lucide-user-round-check',
    to: '/dashboard/teacher-matching',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Họp trực tuyến',
    icon: 'i-lucide-video',
    to: '/dashboard/meetings',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'TA',
      'STUDENT',
      'PARENT',
    ],
  },
  {
    label: 'Di trú dữ liệu & đối chiếu',
    icon: 'i-lucide-database-zap',
    to: '/dashboard/data-migration',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER'],
  },
  {
    label: 'Lịch hẹn tư vấn / học thử',
    icon: 'i-lucide-calendar-clock',
    to: '/dashboard/appointments',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
    ],
  },
  {
    label: 'Việc làm & cựu học viên',
    icon: 'i-lucide-briefcase',
    to: '/dashboard/careers',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'STUDENT',
    ],
  },
  {
    label: 'Hồ sơ năng lực số',
    icon: 'i-lucide-award',
    to: '/dashboard/portfolio',
    roles: [
      'SUPER_ADMIN',
      'ACADEMIC_MANAGER',
      'CLASS_COORDINATOR',
      'TEACHER',
      'STUDENT',
    ],
  },
  {
    label: 'Dự báo vận hành',
    icon: 'i-lucide-trending-up',
    to: '/dashboard/forecasts',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Cờ tính năng & trạng thái',
    icon: 'i-lucide-flag',
    to: '/dashboard/feature-flags',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Trang đích & biểu mẫu',
    icon: 'i-lucide-layout-template',
    to: '/dashboard/landing-pages',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Phát hành & quay lui',
    icon: 'i-lucide-rocket',
    to: '/dashboard/releases',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER'],
  },
  {
    label: 'Nhập / xuất dữ liệu',
    icon: 'i-lucide-arrow-up-down',
    to: '/dashboard/data-exchange',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER'],
  },
  {
    label: 'Chỉ số điều hành',
    icon: 'i-lucide-chart-column',
    to: '/dashboard/analytics',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'],
  },
  {
    label: 'Thùng rác',
    icon: 'i-lucide-trash-2',
    to: '/dashboard/trash',
    roles: ['SUPER_ADMIN', 'ACADEMIC_MANAGER'],
  },
  { label: 'Hồ sơ của tôi', icon: 'i-lucide-user-round', to: '/dashboard/me', roles: [] },
  { label: 'Phiên đăng nhập', icon: 'i-lucide-monitor-smartphone', to: '/dashboard/sessions', roles: [] },
  { label: 'Đổi mật khẩu', icon: 'i-lucide-key-round', to: '/dashboard/change-password', roles: [] },
];

export function visibleNavItems(roles: string[]): NavItem[] {
  return NAV_ITEMS.filter(
    (item) => item.roles.length === 0 || item.roles.some((role) => roles.includes(role)),
  );
}
