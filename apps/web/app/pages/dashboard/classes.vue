<script setup lang="ts">
import { useForm } from 'vee-validate';

import type {
  AdminUser,
  BulkEnrollRowResult,
  BulkEnrollStudentsResponse,
  Campus,
  Class,
  ClassEnrollment,
  ClassSession,
  ClassStudentsResponse,
  Course,
  GenerateSessionsResponse,
  Room,
  SessionConflict,
} from '@lms/api-client';
import { ApiClientError } from '@lms/api-client';

// Classes, weekly scheduling and enrollment (phase 3, issue #6).
// Staff read the center schedule and rosters (backend narrows
// TEACHER to own classes); SUPER_ADMIN and ACADEMIC_MANAGER manage
// classes, sessions and enrollments. Conflict errors list the
// clashing sessions from details.conflicts; bulk enrollment reports
// per-row results with one-time activation codes.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const CLASS_STATUS_LABELS: Record<string, string> = {
  planned: 'Dự kiến mở',
  ongoing: 'Đang học',
  completed: 'Đã kết thúc',
  cancelled: 'Đã huỷ',
};
const SESSION_STATUS_LABELS: Record<string, string> = {
  scheduled: 'Đã xếp lịch',
  completed: 'Đã học',
  cancelled: 'Đã huỷ',
};
const ENROLLMENT_STATUS_LABELS: Record<string, string> = {
  active: 'Đang học',
  withdrawn: 'Đã rút ghi danh',
  completed: 'Đã hoàn thành',
  deferred: 'Đang bảo lưu',
};
const WEEKDAY_LABELS = ['Thứ 2', 'Thứ 3', 'Thứ 4', 'Thứ 5', 'Thứ 6', 'Thứ 7', 'Chủ nhật'];
const CONFLICT_LABELS: Record<string, string> = {
  room: 'trùng phòng',
  teacher: 'trùng giáo viên',
  assistant: 'trùng trợ giảng',
};

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    weekday: 'short',
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(new Date(value));
}
function formatDate(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN').format(new Date(`${value}T00:00:00`));
}

// --- Classes --------------------------------------------------------
const classes = ref<Class[]>([]);
const classTotal = ref(0);
const classPage = ref(1);
const classPerPage = ref(20);
const route = useRoute();
const classSearch = ref(String(route.query.search ?? ''));
const classStatus = ref('all');
const classesLoading = ref(true);
const classesError = ref<string | null>(null);
const selectedClass = ref<Class | null>(null);

async function loadClasses() {
  classesLoading.value = true;
  classesError.value = null;
  const params = new URLSearchParams({
    page: String(classPage.value),
    perPage: String(classPerPage.value),
  });
  if (classSearch.value.trim()) params.set('search', classSearch.value.trim());
  if (classStatus.value !== 'all') params.set('status', classStatus.value);
  try {
    const result = await api.getPage<Class>(`/api/v1/classes?${params}`);
    classes.value = result.items;
    classTotal.value = result.meta?.total ?? result.items.length;
    if (selectedClass.value) {
      selectedClass.value =
        classes.value.find((item) => item.id === selectedClass.value?.id) ??
        selectedClass.value;
    }
  } catch (error) {
    classesError.value = errorMessage(error);
  } finally {
    classesLoading.value = false;
  }
}

// --- Sessions of the selected class ---------------------------------
const sessions = ref<ClassSession[]>([]);
const sessionTotal = ref(0);
const sessionPage = ref(1);
const sessionPerPage = ref(20);
const sessionsLoading = ref(false);
const sessionsError = ref<string | null>(null);

async function loadSessions() {
  if (!selectedClass.value) return;
  sessionsLoading.value = true;
  sessionsError.value = null;
  const params = new URLSearchParams({
    page: String(sessionPage.value),
    perPage: String(sessionPerPage.value),
  });
  try {
    const result = await api.getPage<ClassSession>(
      `/api/v1/classes/${selectedClass.value.id}/sessions?${params}`,
    );
    sessions.value = result.items;
    sessionTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    sessionsError.value = errorMessage(error);
  } finally {
    sessionsLoading.value = false;
  }
}

async function selectClass(item: Class) {
  selectedClass.value = item;
  sessionPage.value = 1;
  enrollmentPage.value = 1;
  await Promise.all([loadSessions(), loadEnrollments()]);
}

// --- Enrollments of the selected class ------------------------------
const enrollments = ref<ClassEnrollment[]>([]);
const enrollmentTotal = ref(0);
const enrollmentPage = ref(1);
const enrollmentPerPage = ref(20);
const enrollmentSearch = ref('');
const enrollmentsLoading = ref(false);
const enrollmentsError = ref<string | null>(null);
const seatSummary = ref<{ capacity: number; enrolledCount: number; availableSeats: number } | null>(
  null,
);

async function loadEnrollments() {
  if (!selectedClass.value) return;
  enrollmentsLoading.value = true;
  enrollmentsError.value = null;
  const params = new URLSearchParams({
    page: String(enrollmentPage.value),
    perPage: String(enrollmentPerPage.value),
  });
  if (enrollmentSearch.value.trim()) params.set('search', enrollmentSearch.value.trim());
  try {
    const result = await api.getWithMeta<ClassStudentsResponse>(
      `/api/v1/classes/${selectedClass.value.id}/students?${params}`,
    );
    enrollments.value = result.data.students;
    enrollmentTotal.value = result.meta?.total ?? result.data.students.length;
    seatSummary.value = {
      capacity: result.data.capacity,
      enrolledCount: result.data.enrolledCount,
      availableSeats: result.data.availableSeats,
    };
  } catch (error) {
    enrollmentsError.value = errorMessage(error);
  } finally {
    enrollmentsLoading.value = false;
  }
}

// --- Reference data for selects -------------------------------------
const courses = ref<Course[]>([]);
const campuses = ref<Campus[]>([]);
const rooms = ref<Room[]>([]);
const teachers = ref<AdminUser[]>([]);
const assistants = ref<AdminUser[]>([]);
const studentAccounts = ref<AdminUser[]>([]);

async function loadReferences() {
  const [courseResult, campusResult, roomResult] = await Promise.allSettled([
    api.getPage<Course>('/api/v1/courses?page=1&perPage=100'),
    api.getPage<Campus>('/api/v1/campuses?page=1&perPage=100'),
    api.getPage<Room>('/api/v1/rooms?page=1&perPage=100'),
  ]);
  if (courseResult.status === 'fulfilled') courses.value = courseResult.value.items;
  if (campusResult.status === 'fulfilled') campuses.value = campusResult.value.items;
  if (roomResult.status === 'fulfilled') rooms.value = roomResult.value.items;
  // Staff pickers need the admin user list (SUPER_ADMIN); other
  // managers fall back to pasting the account id.
  const [teacherResult, assistantResult, studentResult] = await Promise.allSettled([
    api.getPage<AdminUser>('/api/v1/admin/users?page=1&perPage=100&role=TEACHER&status=active'),
    api.getPage<AdminUser>('/api/v1/admin/users?page=1&perPage=100&role=TA&status=active'),
    api.getPage<AdminUser>('/api/v1/admin/users?page=1&perPage=100&role=STUDENT&status=active'),
  ]);
  if (teacherResult.status === 'fulfilled') teachers.value = teacherResult.value.items;
  if (assistantResult.status === 'fulfilled') assistants.value = assistantResult.value.items;
  if (studentResult.status === 'fulfilled') studentAccounts.value = studentResult.value.items;
}

const courseOptions = computed(() =>
  courses.value.map((course) => ({ label: `${course.code} — ${course.name}`, value: course.id })),
);
const campusOptions = computed(() =>
  campuses.value.map((campus) => ({ label: `${campus.code} — ${campus.name}`, value: campus.id })),
);
const roomOptions = computed(() => [
  { label: 'Học trực tuyến (không phòng)', value: '' },
  ...rooms.value.map((room) => ({
    label: `${room.campusCode} · ${room.code} — ${room.name}`,
    value: room.id,
  })),
]);
const teacherOptions = computed(() => [
  { label: 'Chưa phân công', value: '' },
  ...teachers.value.map((user) => ({ label: `${user.fullName} (${user.email})`, value: user.id })),
]);
const assistantOptions = computed(() => [
  { label: 'Chưa phân công', value: '' },
  ...assistants.value.map((user) => ({
    label: `${user.fullName} (${user.email})`,
    value: user.id,
  })),
]);

const studentOptions = computed(() =>
  studentAccounts.value.map((user) => ({
    label: `${user.fullName} (${user.email})`,
    value: user.id,
  })),
);

let searchTimer: ReturnType<typeof setTimeout> | undefined;
watch(classSearch, () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    classPage.value = 1;
    void loadClasses();
  }, 400);
});
watch([classStatus, classPerPage], () => {
  classPage.value = 1;
  void loadClasses();
});
watch(classPage, loadClasses);
watch([sessionPage, sessionPerPage], loadSessions);
watch([enrollmentPage, enrollmentPerPage], loadEnrollments);
let enrollmentSearchTimer: ReturnType<typeof setTimeout> | undefined;
watch(enrollmentSearch, () => {
  clearTimeout(enrollmentSearchTimer);
  enrollmentSearchTimer = setTimeout(() => {
    enrollmentPage.value = 1;
    void loadEnrollments();
  }, 400);
});
onMounted(async () => {
  await Promise.all([loadClasses(), loadReferences()]);
});

// --- Panels ---------------------------------------------------------
type Panel =
  | { kind: 'create-class' }
  | { kind: 'edit-class'; class: Class }
  | { kind: 'delete-class'; class: Class }
  | { kind: 'generate'; class: Class }
  | { kind: 'create-session'; class: Class }
  | { kind: 'reschedule'; session: ClassSession }
  | { kind: 'delete-session'; session: ClassSession }
  | { kind: 'enroll'; class: Class }
  | { kind: 'bulk-enroll'; class: Class }
  | { kind: 'withdraw'; class: Class; enrollment: ClassEnrollment }
  | null;
const panel = ref<Panel>(null);
const panelError = ref<string | null>(null);
const panelConflicts = ref<SessionConflict[]>([]);
const busy = ref(false);

function showPanelError(error: unknown) {
  panelError.value = errorMessage(error);
  panelConflicts.value =
    error instanceof ApiClientError && Array.isArray(error.details?.conflicts)
      ? (error.details.conflicts as SessionConflict[])
      : [];
}

const classForm = useForm({
  validationSchema: toTypedSchema(classSchema),
  initialValues: {
    courseId: '',
    campusId: '',
    code: '',
    name: '',
    teacherId: '',
    assistantId: '',
    capacity: 20,
    startDate: '',
    endDate: '',
    status: 'planned' as 'planned' | 'ongoing' | 'completed' | 'cancelled',
  },
});
const [classCourseId] = classForm.defineField('courseId');
const [classCampusId] = classForm.defineField('campusId');
const [classCode, classCodeAttrs] = classForm.defineField('code');
const [className, classNameAttrs] = classForm.defineField('name');
const [classTeacherId] = classForm.defineField('teacherId');
const [classAssistantId] = classForm.defineField('assistantId');
const [classCapacity, classCapacityAttrs] = classForm.defineField('capacity');
const [classStartDate, classStartDateAttrs] = classForm.defineField('startDate');
const [classEndDate, classEndDateAttrs] = classForm.defineField('endDate');
const [classStatusField] = classForm.defineField('status');

const generateForm = useForm({
  validationSchema: toTypedSchema(generateSessionsSchema),
  initialValues: {
    weekdays: [1] as number[],
    startTime: '18:00',
    endTime: '19:30',
    roomId: '',
    fromDate: '',
    toDate: '',
    topic: '',
  },
});
const [genWeekdays] = generateForm.defineField('weekdays');
const [genStartTime, genStartTimeAttrs] = generateForm.defineField('startTime');
const [genEndTime, genEndTimeAttrs] = generateForm.defineField('endTime');
const [genRoomId] = generateForm.defineField('roomId');
const [genFromDate, genFromDateAttrs] = generateForm.defineField('fromDate');
const [genToDate, genToDateAttrs] = generateForm.defineField('toDate');
const [genTopic, genTopicAttrs] = generateForm.defineField('topic');

function toggleWeekday(day: number, checked: boolean) {
  const current = new Set(genWeekdays.value ?? []);
  if (checked) current.add(day);
  else current.delete(day);
  genWeekdays.value = [...current].sort((a, b) => a - b);
}

const sessionForm = useForm({
  validationSchema: toTypedSchema(sessionSchema),
  initialValues: { roomId: '', date: '', startTime: '18:00', endTime: '19:30', topic: '' },
});
const [sessionRoomId] = sessionForm.defineField('roomId');
const [sessionDate, sessionDateAttrs] = sessionForm.defineField('date');
const [sessionStartTime, sessionStartTimeAttrs] = sessionForm.defineField('startTime');
const [sessionEndTime, sessionEndTimeAttrs] = sessionForm.defineField('endTime');
const [sessionTopic, sessionTopicAttrs] = sessionForm.defineField('topic');

const enrollForm = useForm({
  validationSchema: toTypedSchema(enrollStudentSchema),
  initialValues: { studentUserId: '' },
});
const [enrollStudentUserId, enrollStudentUserIdAttrs] = enrollForm.defineField('studentUserId');

const bulkEnrollForm = useForm({
  validationSchema: toTypedSchema(bulkEnrollSchema),
  initialValues: { rowsText: '' },
});
const [bulkRowsText, bulkRowsTextAttrs] = bulkEnrollForm.defineField('rowsText');
// Per-row bulk results stay only in this panel: activation codes are
// shown once and dropped when the panel closes, never persisted.
const bulkResults = ref<BulkEnrollRowResult[] | null>(null);
const bulkSummary = ref<{ createdCount: number; failedCount: number } | null>(null);

function openPanel(next: Panel) {
  panel.value = next;
  panelError.value = null;
  panelConflicts.value = [];
  bulkResults.value = null;
  bulkSummary.value = null;
  if (next?.kind === 'enroll') {
    enrollForm.resetForm({ values: { studentUserId: '' } });
  }
  if (next?.kind === 'bulk-enroll') {
    bulkEnrollForm.resetForm({ values: { rowsText: '' } });
  }
  if (next?.kind === 'create-class') {
    classForm.resetForm({
      values: {
        courseId: courses.value[0]?.id ?? '',
        campusId: campuses.value[0]?.id ?? '',
        code: '',
        name: '',
        teacherId: '',
        assistantId: '',
        capacity: 20,
        startDate: '',
        endDate: '',
        status: 'planned',
      },
    });
  }
  if (next?.kind === 'edit-class') {
    classForm.resetForm({
      values: {
        courseId: next.class.courseId,
        campusId: next.class.campusId,
        code: next.class.code,
        name: next.class.name,
        teacherId: next.class.teacherId ?? '',
        assistantId: next.class.assistantId ?? '',
        capacity: next.class.capacity,
        startDate: next.class.startDate,
        endDate: next.class.endDate ?? '',
        status: next.class.status as 'planned' | 'ongoing' | 'completed' | 'cancelled',
      },
    });
  }
  if (next?.kind === 'generate') {
    generateForm.resetForm({
      values: {
        weekdays: [1],
        startTime: '18:00',
        endTime: '19:30',
        roomId: '',
        fromDate: next.class.startDate,
        toDate: next.class.endDate ?? '',
        topic: '',
      },
    });
  }
  if (next?.kind === 'create-session' || next?.kind === 'reschedule') {
    const current = next.kind === 'reschedule' ? next.session : null;
    const starts = current ? new Date(current.startsAt) : null;
    const ends = current ? new Date(current.endsAt) : null;
    const pad = (value: number) => String(value).padStart(2, '0');
    sessionForm.resetForm({
      values: {
        roomId: current?.roomId ?? '',
        date: starts
          ? `${starts.getFullYear()}-${pad(starts.getMonth() + 1)}-${pad(starts.getDate())}`
          : '',
        startTime: starts ? `${pad(starts.getHours())}:${pad(starts.getMinutes())}` : '18:00',
        endTime: ends ? `${pad(ends.getHours())}:${pad(ends.getMinutes())}` : '19:30',
        topic: current?.topic ?? '',
      },
    });
  }
}

function closePanel() {
  panel.value = null;
  panelError.value = null;
  panelConflicts.value = [];
  // Activation codes live only in the open panel.
  bulkResults.value = null;
  bulkSummary.value = null;
}

const submitClass = classForm.handleSubmit(async (values) => {
  panelError.value = null;
  const body = {
    courseId: values.courseId,
    campusId: values.campusId,
    name: values.name,
    teacherId: values.teacherId?.trim() ? values.teacherId.trim() : null,
    assistantId: values.assistantId?.trim() ? values.assistantId.trim() : null,
    capacity: values.capacity,
    startDate: values.startDate,
    endDate: values.endDate?.trim() ? values.endDate.trim() : null,
    status: values.status,
  };
  try {
    if (panel.value?.kind === 'edit-class') {
      await api.put<Class>(`/api/v1/classes/${panel.value.class.id}`, body);
      toast.add({ title: 'Đã cập nhật lớp học.', color: 'success' });
    } else {
      await api.post<Class>('/api/v1/classes', { code: values.code, ...body });
      toast.add({ title: 'Đã mở lớp học.', color: 'success' });
    }
    closePanel();
    await loadClasses();
  } catch (error) {
    showPanelError(error);
  }
});

const submitGenerate = generateForm.handleSubmit(async (values) => {
  if (panel.value?.kind !== 'generate') return;
  panelError.value = null;
  panelConflicts.value = [];
  try {
    const result = await api.post<GenerateSessionsResponse>(
      `/api/v1/classes/${panel.value.class.id}/sessions/generate`,
      {
        weekdays: values.weekdays,
        startTime: values.startTime,
        endTime: values.endTime,
        roomId: values.roomId?.trim() ? values.roomId.trim() : null,
        fromDate: values.fromDate?.trim() ? values.fromDate.trim() : null,
        toDate: values.toDate?.trim() ? values.toDate.trim() : null,
        topic: values.topic?.trim() ? values.topic.trim() : null,
      },
    );
    toast.add({ title: `Đã sinh ${result.createdCount} buổi học.`, color: 'success' });
    const target = panel.value.class;
    closePanel();
    await loadClasses();
    await selectClass(target);
  } catch (error) {
    showPanelError(error);
  }
});

const submitSession = sessionForm.handleSubmit(async (values) => {
  panelError.value = null;
  panelConflicts.value = [];
  // Local wall-clock times are sent with the browser offset; the
  // backend stores timestamptz and checks overlaps in absolute time.
  const offsetMinutes = -new Date().getTimezoneOffset();
  const sign = offsetMinutes < 0 ? '-' : '+';
  const pad = (value: number) => String(value).padStart(2, '0');
  const offset = `${sign}${pad(Math.floor(Math.abs(offsetMinutes) / 60))}:${pad(Math.abs(offsetMinutes) % 60)}`;
  const startsAt = `${values.date}T${values.startTime}:00${offset}`;
  const endsAt = `${values.date}T${values.endTime}:00${offset}`;
  try {
    if (panel.value?.kind === 'reschedule') {
      await api.put<ClassSession>(`/api/v1/sessions/${panel.value.session.id}/reschedule`, {
        startsAt,
        endsAt,
        roomId: values.roomId?.trim() ? values.roomId.trim() : null,
      });
      toast.add({ title: 'Đã dời lịch buổi học.', color: 'success' });
    } else if (panel.value?.kind === 'create-session') {
      await api.post<ClassSession>(`/api/v1/classes/${panel.value.class.id}/sessions`, {
        startsAt,
        endsAt,
        roomId: values.roomId?.trim() ? values.roomId.trim() : null,
        topic: values.topic?.trim() ? values.topic.trim() : null,
      });
      toast.add({ title: 'Đã thêm buổi học.', color: 'success' });
    }
    closePanel();
    await loadClasses();
    await loadSessions();
  } catch (error) {
    showPanelError(error);
  }
});

const submitEnroll = enrollForm.handleSubmit(async (values) => {
  if (panel.value?.kind !== 'enroll') return;
  panelError.value = null;
  try {
    await api.post<ClassEnrollment>(`/api/v1/classes/${panel.value.class.id}/students`, {
      studentUserId: values.studentUserId.trim(),
    });
    toast.add({ title: 'Đã ghi danh học viên vào lớp.', color: 'success' });
    closePanel();
    await loadClasses();
    await loadEnrollments();
  } catch (error) {
    showPanelError(error);
  }
});

// One student per line: `email, Họ tên` (tab/semicolon also split).
// The server re-validates every row; unparseable lines are reported
// here before anything is sent.
function parseBulkRows(text: string): { students: { email: string; fullName: string }[]; invalidLines: number[] } {
  const students: { email: string; fullName: string }[] = [];
  const invalidLines: number[] = [];
  text.split(/\r?\n/).forEach((line, index) => {
    const trimmed = line.trim();
    if (!trimmed) return;
    const parts = trimmed.split(/[,;\t]/).map((part) => part.trim());
    if (parts.length < 2 || !parts[0] || !parts[1]) {
      invalidLines.push(index + 1);
      return;
    }
    students.push({ email: parts[0], fullName: parts.slice(1).join(' ') });
  });
  return { students, invalidLines };
}

const submitBulkEnroll = bulkEnrollForm.handleSubmit(async (values) => {
  if (panel.value?.kind !== 'bulk-enroll') return;
  panelError.value = null;
  const { students, invalidLines } = parseBulkRows(values.rowsText);
  if (invalidLines.length > 0 || students.length === 0) {
    panelError.value =
      invalidLines.length > 0
        ? `Dòng ${invalidLines.join(', ')} chưa đúng dạng "email, Họ tên".`
        : 'Chưa có dòng học viên nào.';
    return;
  }
  if (students.length > 50) {
    panelError.value = 'Mỗi lần gán tối đa 50 học viên. Chia danh sách thành nhiều lần.';
    return;
  }
  try {
    const result = await api.post<BulkEnrollStudentsResponse>(
      `/api/v1/admin/classes/${panel.value.class.id}/students/bulk`,
      { students },
    );
    bulkResults.value = result.results;
    bulkSummary.value = { createdCount: result.createdCount, failedCount: result.failedCount };
    toast.add({ title: `Đã tạo và ghi danh ${result.createdCount} học viên.`, color: 'success' });
  } catch (error) {
    // Partial failure still carries every row result, including the
    // activation codes of created rows: show them, do not re-submit.
    if (
      error instanceof ApiClientError &&
      error.code === 'BULK_IMPORT_PARTIAL_FAILURE' &&
      Array.isArray(error.details?.results)
    ) {
      bulkResults.value = error.details.results as BulkEnrollRowResult[];
      bulkSummary.value = {
        createdCount: Number(error.details.createdCount ?? 0),
        failedCount: Number(error.details.failedCount ?? 0),
      };
      panelError.value = errorMessage(error);
    } else {
      showPanelError(error);
    }
  }
  await loadClasses();
  await loadEnrollments();
});

async function confirmWithdraw() {
  if (panel.value?.kind !== 'withdraw') return;
  busy.value = true;
  panelError.value = null;
  try {
    await api.delete(
      `/api/v1/classes/${panel.value.class.id}/students/${panel.value.enrollment.studentUserId}`,
    );
    toast.add({ title: 'Đã rút ghi danh học viên.', color: 'success' });
    closePanel();
    await loadClasses();
    await loadEnrollments();
  } catch (error) {
    showPanelError(error);
  } finally {
    busy.value = false;
  }
}

async function confirmDelete() {
  if (panel.value?.kind !== 'delete-class' && panel.value?.kind !== 'delete-session') return;
  busy.value = true;
  panelError.value = null;
  try {
    if (panel.value.kind === 'delete-class') {
      await api.delete(`/api/v1/classes/${panel.value.class.id}`);
      toast.add({ title: 'Đã xoá lớp học.', color: 'success' });
      if (selectedClass.value?.id === panel.value.class.id) selectedClass.value = null;
    } else {
      await api.delete(`/api/v1/sessions/${panel.value.session.id}`);
      toast.add({ title: 'Đã xoá buổi học.', color: 'success' });
    }
    closePanel();
    await loadClasses();
    await loadSessions();
    await loadEnrollments();
  } catch (error) {
    showPanelError(error);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <div class="space-y-8">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Lớp học &amp; lịch học</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Mở lớp từ khoá học, sinh lịch học theo tuần, chống trùng phòng/giáo viên và ghi danh học viên theo sĩ số.
      </p>
    </div>

    <UCard v-if="panel && canManage">
      <UAlert
        v-if="panelError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="panelError"
        class="mb-4"
      >
        <template v-if="panelConflicts.length > 0" #description>
          <ul class="mt-1 list-disc space-y-1 pl-5 text-sm">
            <li v-for="conflict in panelConflicts" :key="conflict.sessionId">
              Lớp {{ conflict.classCode }} — {{ conflict.className }},
              {{ formatDateTime(conflict.startsAt) }}
              <span v-if="conflict.roomCode">· phòng {{ conflict.roomCode }}</span>
              <span v-if="conflict.teacherName">· {{ conflict.teacherName }}</span>
              ({{
                conflict.conflictTypes.map((type) => CONFLICT_LABELS[type] ?? type).join(', ')
              }})
            </li>
          </ul>
        </template>
      </UAlert>

      <form
        v-if="panel.kind === 'create-class' || panel.kind === 'edit-class'"
        class="space-y-4"
        @submit="submitClass"
      >
        <h2 class="font-semibold">
          {{ panel.kind === 'edit-class' ? `Sửa lớp ${panel.class.code}` : 'Mở lớp học' }}
        </h2>
        <div class="grid gap-4 sm:grid-cols-2">
          <UFormField label="Khoá học" :error="classForm.errors.value.courseId" required>
            <USelect v-model="classCourseId" :items="courseOptions" class="w-full" />
          </UFormField>
          <UFormField label="Cơ sở" :error="classForm.errors.value.campusId" required>
            <USelect v-model="classCampusId" :items="campusOptions" class="w-full" />
          </UFormField>
          <UFormField label="Mã lớp" :error="classForm.errors.value.code" required>
            <UInput
              v-model="classCode"
              v-bind="classCodeAttrs"
              :disabled="panel.kind === 'edit-class'"
              placeholder="ROBO-101-A"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Tên lớp" :error="classForm.errors.value.name" required>
            <UInput v-model="className" v-bind="classNameAttrs" class="w-full" />
          </UFormField>
          <UFormField label="Giáo viên chính" :error="classForm.errors.value.teacherId">
            <USelect
              v-if="teachers.length > 0"
              v-model="classTeacherId"
              :items="teacherOptions"
              class="w-full"
            />
            <UInput
              v-else
              v-model="classTeacherId"
              placeholder="Mã tài khoản giáo viên (để trống nếu chưa phân công)"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Trợ giảng" :error="classForm.errors.value.assistantId">
            <USelect
              v-if="assistants.length > 0"
              v-model="classAssistantId"
              :items="assistantOptions"
              class="w-full"
            />
            <UInput
              v-else
              v-model="classAssistantId"
              placeholder="Mã tài khoản trợ giảng (để trống nếu chưa phân công)"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Sĩ số tối đa" :error="classForm.errors.value.capacity" required>
            <UInput
              v-model="classCapacity"
              v-bind="classCapacityAttrs"
              type="number"
              min="1"
              max="500"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Trạng thái" :error="classForm.errors.value.status">
            <USelect
              v-model="classStatusField"
              :items="
                Object.entries(CLASS_STATUS_LABELS).map(([value, label]) => ({ label, value }))
              "
              class="w-full"
            />
          </UFormField>
          <UFormField label="Ngày khai giảng" :error="classForm.errors.value.startDate" required>
            <UInput
              v-model="classStartDate"
              v-bind="classStartDateAttrs"
              type="date"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Ngày kết thúc" :error="classForm.errors.value.endDate">
            <UInput v-model="classEndDate" v-bind="classEndDateAttrs" type="date" class="w-full" />
          </UFormField>
        </div>
        <div class="flex gap-2">
          <UButton type="submit" :loading="classForm.isSubmitting.value">
            {{ panel.kind === 'edit-class' ? 'Lưu thay đổi' : 'Mở lớp' }}
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </form>

      <form v-else-if="panel.kind === 'generate'" class="space-y-4" @submit="submitGenerate">
        <h2 class="font-semibold">Sinh lịch học cho lớp {{ panel.class.code }}</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Lịch lặp theo tuần; nếu bất kỳ buổi nào trùng phòng/giáo viên/trợ giảng, toàn bộ đợt
          sinh lịch bị từ chối và danh sách buổi xung đột được liệt kê.
        </p>
        <UFormField label="Thứ trong tuần" :error="generateForm.errors.value.weekdays" required>
          <div class="flex flex-wrap gap-3">
            <UCheckbox
              v-for="(label, index) in WEEKDAY_LABELS"
              :key="label"
              :label="label"
              :model-value="(genWeekdays ?? []).includes(index + 1)"
              @update:model-value="(checked) => toggleWeekday(index + 1, checked === true)"
            />
          </div>
        </UFormField>
        <div class="grid gap-4 sm:grid-cols-2">
          <UFormField label="Giờ bắt đầu" :error="generateForm.errors.value.startTime" required>
            <UInput v-model="genStartTime" v-bind="genStartTimeAttrs" type="time" class="w-full" />
          </UFormField>
          <UFormField label="Giờ kết thúc" :error="generateForm.errors.value.endTime" required>
            <UInput v-model="genEndTime" v-bind="genEndTimeAttrs" type="time" class="w-full" />
          </UFormField>
          <UFormField label="Phòng học" :error="generateForm.errors.value.roomId">
            <USelect v-model="genRoomId" :items="roomOptions" class="w-full" />
          </UFormField>
          <UFormField label="Chủ đề buổi học" :error="generateForm.errors.value.topic">
            <UInput v-model="genTopic" v-bind="genTopicAttrs" class="w-full" />
          </UFormField>
          <UFormField label="Từ ngày" :error="generateForm.errors.value.fromDate">
            <UInput v-model="genFromDate" v-bind="genFromDateAttrs" type="date" class="w-full" />
          </UFormField>
          <UFormField label="Đến ngày" :error="generateForm.errors.value.toDate">
            <UInput v-model="genToDate" v-bind="genToDateAttrs" type="date" class="w-full" />
          </UFormField>
        </div>
        <div class="flex gap-2">
          <UButton type="submit" :loading="generateForm.isSubmitting.value">Sinh lịch</UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </form>

      <form
        v-else-if="panel.kind === 'create-session' || panel.kind === 'reschedule'"
        class="space-y-4"
        @submit="submitSession"
      >
        <h2 class="font-semibold">
          {{
            panel.kind === 'reschedule'
              ? `Dời lịch buổi ${formatDateTime(panel.session.startsAt)}`
              : `Thêm buổi học cho lớp ${panel.class.code}`
          }}
        </h2>
        <div class="grid gap-4 sm:grid-cols-2">
          <UFormField label="Ngày học" :error="sessionForm.errors.value.date" required>
            <UInput v-model="sessionDate" v-bind="sessionDateAttrs" type="date" class="w-full" />
          </UFormField>
          <UFormField label="Phòng học" :error="sessionForm.errors.value.roomId">
            <USelect v-model="sessionRoomId" :items="roomOptions" class="w-full" />
          </UFormField>
          <UFormField label="Giờ bắt đầu" :error="sessionForm.errors.value.startTime" required>
            <UInput
              v-model="sessionStartTime"
              v-bind="sessionStartTimeAttrs"
              type="time"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Giờ kết thúc" :error="sessionForm.errors.value.endTime" required>
            <UInput
              v-model="sessionEndTime"
              v-bind="sessionEndTimeAttrs"
              type="time"
              class="w-full"
            />
          </UFormField>
          <UFormField
            v-if="panel.kind === 'create-session'"
            label="Chủ đề buổi học"
            :error="sessionForm.errors.value.topic"
          >
            <UInput v-model="sessionTopic" v-bind="sessionTopicAttrs" class="w-full" />
          </UFormField>
        </div>
        <div class="flex gap-2">
          <UButton type="submit" :loading="sessionForm.isSubmitting.value">
            {{ panel.kind === 'reschedule' ? 'Dời lịch' : 'Thêm buổi' }}
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </form>

      <form v-else-if="panel.kind === 'enroll'" class="space-y-4" @submit="submitEnroll">
        <h2 class="font-semibold">Ghi danh học viên vào lớp {{ panel.class.code }}</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Sĩ số hiện tại {{ panel.class.enrolledCount }}/{{ panel.class.capacity }}. Học viên phải
          là tài khoản đang hoạt động thuộc trung tâm.
        </p>
        <UFormField label="Học viên" :error="enrollForm.errors.value.studentUserId" required>
          <USelect
            v-if="studentOptions.length > 0"
            v-model="enrollStudentUserId"
            :items="studentOptions"
            placeholder="Chọn học viên"
            class="w-full"
          />
          <UInput
            v-else
            v-model="enrollStudentUserId"
            v-bind="enrollStudentUserIdAttrs"
            placeholder="Mã tài khoản học viên"
            class="w-full"
          />
        </UFormField>
        <div class="flex gap-2">
          <UButton type="submit" :loading="enrollForm.isSubmitting.value">Ghi danh</UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </form>

      <form
        v-else-if="panel.kind === 'bulk-enroll'"
        class="space-y-4"
        @submit="submitBulkEnroll"
      >
        <h2 class="font-semibold">Gán hàng loạt học viên vào lớp {{ panel.class.code }}</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Mỗi dòng một học viên theo dạng <code>email, Họ tên</code>, tối đa 50 dòng/lần. Hệ thống
          tạo tài khoản, ghi danh vào lớp và trả mã kích hoạt từng dòng; dòng lỗi (trùng email, lớp
          đủ sĩ số…) không chặn các dòng hợp lệ. Sĩ số hiện tại
          {{ panel.class.enrolledCount }}/{{ panel.class.capacity }}.
        </p>
        <UFormField label="Danh sách học viên" :error="bulkEnrollForm.errors.value.rowsText" required>
          <UTextarea
            v-model="bulkRowsText"
            v-bind="bulkRowsTextAttrs"
            :rows="8"
            placeholder="hocvien1@example.com, Nguyễn Văn A&#10;hocvien2@example.com, Trần Thị B"
            class="w-full"
          />
        </UFormField>
        <div v-if="bulkResults" class="space-y-2">
          <p class="text-sm font-medium">
            Kết quả: {{ bulkSummary?.createdCount ?? 0 }} dòng thành công,
            {{ bulkSummary?.failedCount ?? 0 }} dòng lỗi. Mã kích hoạt chỉ hiển thị một lần tại
            đây — sao chép lại trước khi đóng.
          </p>
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-3 py-2 font-medium">Dòng</th>
                  <th class="px-3 py-2 font-medium">Email</th>
                  <th class="px-3 py-2 font-medium">Kết quả</th>
                  <th class="px-3 py-2 font-medium">Mã kích hoạt</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="result in bulkResults"
                  :key="result.row"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                >
                  <td class="px-3 py-2">{{ result.row }}</td>
                  <td class="px-3 py-2">{{ result.email }}</td>
                  <td class="px-3 py-2">
                    <UBadge :color="result.status === 'created' ? 'success' : 'error'" variant="soft">
                      {{
                        result.status === 'created'
                          ? 'Đã tạo & ghi danh'
                          : errorMessageForCode(result.errorCode)
                      }}
                    </UBadge>
                  </td>
                  <td class="px-3 py-2 font-mono">{{ result.activationCode ?? '—' }}</td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
        <div class="flex gap-2">
          <UButton type="submit" :loading="bulkEnrollForm.isSubmitting.value">
            Tạo và ghi danh
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Đóng</UButton>
        </div>
      </form>

      <div v-else-if="panel.kind === 'withdraw'" class="space-y-4">
        <h2 class="font-semibold">
          Rút ghi danh {{ panel.enrollment.studentName }} khỏi lớp {{ panel.class.code }}?
        </h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Ghi danh sẽ bị xoá mềm và giải phóng một chỗ trong sĩ số; học viên có thể được ghi danh
          lại sau.
        </p>
        <div class="flex gap-2">
          <UButton color="error" :loading="busy" @click="confirmWithdraw">Rút ghi danh</UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </div>

      <div
        v-else-if="panel.kind === 'delete-class' || panel.kind === 'delete-session'"
        class="space-y-4"
      >
        <h2 class="font-semibold">
          Xoá
          {{
            panel.kind === 'delete-class'
              ? `lớp ${panel.class.code} — ${panel.class.name}`
              : `buổi học ${formatDateTime(panel.session.startsAt)}`
          }}?
        </h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          <template v-if="panel.kind === 'delete-class' && panel.class.sessionCount > 0">
            Lớp vẫn còn {{ panel.class.sessionCount }} buổi học. Xoá các buổi học trước.
          </template>
          <template v-else-if="panel.kind === 'delete-class' && panel.class.enrolledCount > 0">
            Lớp vẫn còn {{ panel.class.enrolledCount }} học viên đang ghi danh. Rút ghi danh
            trước.
          </template>
          <template v-else>
            Bản ghi sẽ bị xoá mềm: không còn hiện trong danh sách, mã lớp có thể dùng lại sau.
          </template>
        </p>
        <div class="flex gap-2">
          <UButton
            color="error"
            :loading="busy"
            :disabled="
            panel.kind === 'delete-class' &&
            (panel.class.sessionCount > 0 || panel.class.enrolledCount > 0)
          "
            @click="confirmDelete"
          >
            Xoá
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </div>
    </UCard>

    <!-- Classes -->
    <section class="space-y-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <h2 class="text-lg font-semibold">Lớp học</h2>
        <UButton v-if="canManage" icon="i-lucide-plus" @click="openPanel({ kind: 'create-class' })">
          Mở lớp
        </UButton>
      </div>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm theo mã hoặc tên lớp" class="min-w-56 flex-1">
          <UInput
            v-model="classSearch"
            icon="i-lucide-search"
            placeholder="Nhập mã hoặc tên lớp…"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Trạng thái">
          <USelect
            v-model="classStatus"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(CLASS_STATUS_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Số dòng">
          <USelect
            v-model="classPerPage"
            :items="[
              { label: '20 / trang', value: 20 },
              { label: '50 / trang', value: 50 },
              { label: '100 / trang', value: 100 },
            ]"
            class="w-32"
          />
        </UFormField>
      </div>

      <div v-if="classesLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="classesError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="classesError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadClasses">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="classes.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-calendar-days" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có lớp học nào khớp bộ lọc</p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium">Lớp</th>
                  <th class="px-4 py-3 font-medium">Khoá học</th>
                  <th class="px-4 py-3 font-medium">Cơ sở</th>
                  <th class="px-4 py-3 font-medium">Giáo viên</th>
                  <th class="px-4 py-3 font-medium">Khai giảng</th>
                  <th class="px-4 py-3 font-medium">Buổi học</th>
                  <th class="px-4 py-3 font-medium">Sĩ số</th>
                  <th class="px-4 py-3 font-medium">Trạng thái</th>
                  <th class="px-4 py-3 text-right font-medium">Thao tác</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="item in classes"
                  :key="item.id"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  :class="
                    selectedClass?.id === item.id ? 'bg-neutral-50 dark:bg-neutral-900' : ''
                  "
                >
                  <td class="px-4 py-3">
                    <div class="font-medium">{{ item.code }}</div>
                    <div class="text-neutral-500 dark:text-neutral-400">{{ item.name }}</div>
                  </td>
                  <td class="px-4 py-3">{{ item.courseCode }} — {{ item.courseName }}</td>
                  <td class="px-4 py-3">{{ item.campusCode }}</td>
                  <td class="px-4 py-3">{{ item.teacherName ?? 'Chưa phân công' }}</td>
                  <td class="px-4 py-3">
                    {{ formatDate(item.startDate) }}
                    <span v-if="item.endDate">– {{ formatDate(item.endDate) }}</span>
                  </td>
                  <td class="px-4 py-3">{{ item.sessionCount }}</td>
                  <td class="px-4 py-3">{{ item.enrolledCount }}/{{ item.capacity }}</td>
                  <td class="px-4 py-3">
                    <UBadge color="neutral" variant="soft">
                      {{ CLASS_STATUS_LABELS[item.status] ?? item.status }}
                    </UBadge>
                  </td>
                  <td class="px-4 py-3">
                    <div class="flex justify-end gap-1">
                      <UButton size="xs" variant="soft" @click="selectClass(item)">
                        Lịch học
                      </UButton>
                      <template v-if="canManage">
                        <UButton
                          size="xs"
                          variant="ghost"
                          icon="i-lucide-calendar-plus"
                          aria-label="Sinh lịch học"
                          @click="openPanel({ kind: 'generate', class: item })"
                        />
                        <UButton
                          size="xs"
                          variant="ghost"
                          icon="i-lucide-pencil"
                          aria-label="Sửa lớp"
                          @click="openPanel({ kind: 'edit-class', class: item })"
                        />
                        <UButton
                          size="xs"
                          variant="ghost"
                          color="error"
                          icon="i-lucide-trash-2"
                          aria-label="Xoá lớp"
                          @click="openPanel({ kind: 'delete-class', class: item })"
                        />
                      </template>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex justify-end">
          <UPagination
            v-model:page="classPage"
            :total="classTotal"
            :items-per-page="classPerPage"
          />
        </div>
      </template>
    </section>

    <!-- Sessions -->
    <section v-if="selectedClass" class="space-y-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <h2 class="text-lg font-semibold">
          Lịch học lớp {{ selectedClass.code }} — {{ selectedClass.name }}
        </h2>
        <UButton
          v-if="canManage"
          icon="i-lucide-plus"
          @click="openPanel({ kind: 'create-session', class: selectedClass })"
        >
          Thêm buổi
        </UButton>
      </div>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Số dòng">
          <USelect
            v-model="sessionPerPage"
            :items="[
              { label: '20 / trang', value: 20 },
              { label: '50 / trang', value: 50 },
              { label: '100 / trang', value: 100 },
            ]"
            class="w-32"
          />
        </UFormField>
      </div>
      <div v-if="sessionsLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="sessionsError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="sessionsError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadSessions">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="sessions.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-calendar-x" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Lớp chưa có buổi học nào</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Dùng nút sinh lịch trên bảng lớp để tạo lịch lặp theo tuần.
          </p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium">Thời gian</th>
                  <th class="px-4 py-3 font-medium">Phòng</th>
                  <th class="px-4 py-3 font-medium">Giáo viên</th>
                  <th class="px-4 py-3 font-medium">Chủ đề</th>
                  <th class="px-4 py-3 font-medium">Trạng thái</th>
                  <th class="px-4 py-3 text-right font-medium">Thao tác</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="session in sessions"
                  :key="session.id"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                >
                  <td class="px-4 py-3">
                    {{ formatDateTime(session.startsAt) }} –
                    {{
                      new Intl.DateTimeFormat('vi-VN', {
                        hour: '2-digit',
                        minute: '2-digit',
                      }).format(new Date(session.endsAt))
                    }}
                  </td>
                  <td class="px-4 py-3">
                    {{ session.roomCode ? `${session.roomCode} — ${session.roomName}` : 'Trực tuyến' }}
                  </td>
                  <td class="px-4 py-3">{{ session.teacherName ?? 'Chưa phân công' }}</td>
                  <td class="px-4 py-3">{{ session.topic ?? '—' }}</td>
                  <td class="px-4 py-3">
                    <UBadge color="neutral" variant="soft">
                      {{ SESSION_STATUS_LABELS[session.status] ?? session.status }}
                    </UBadge>
                  </td>
                  <td class="px-4 py-3">
                    <div v-if="canManage" class="flex justify-end gap-1">
                      <UButton
                        size="xs"
                        variant="ghost"
                        icon="i-lucide-calendar-clock"
                        aria-label="Dời lịch buổi học"
                        :disabled="session.status !== 'scheduled'"
                        @click="openPanel({ kind: 'reschedule', session })"
                      />
                      <UButton
                        size="xs"
                        variant="ghost"
                        color="error"
                        icon="i-lucide-trash-2"
                        aria-label="Xoá buổi học"
                        @click="openPanel({ kind: 'delete-session', session })"
                      />
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex justify-end">
          <UPagination
            v-model:page="sessionPage"
            :total="sessionTotal"
            :items-per-page="sessionPerPage"
          />
        </div>
      </template>
    </section>
    <!-- Enrollments -->
    <section v-if="selectedClass" class="space-y-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div>
          <h2 class="text-lg font-semibold">
            Học viên lớp {{ selectedClass.code }} — {{ selectedClass.name }}
          </h2>
          <p v-if="seatSummary" class="text-sm text-neutral-500 dark:text-neutral-400">
            Sĩ số {{ seatSummary.enrolledCount }}/{{ seatSummary.capacity }} · còn
            {{ seatSummary.availableSeats }} chỗ
          </p>
        </div>
        <div v-if="canManage" class="flex gap-2">
          <UButton
            icon="i-lucide-user-plus"
            :disabled="selectedClass.status === 'completed' || selectedClass.status === 'cancelled'"
            @click="openPanel({ kind: 'enroll', class: selectedClass })"
          >
            Ghi danh
          </UButton>
          <UButton
            variant="soft"
            icon="i-lucide-users"
            :disabled="selectedClass.status === 'completed' || selectedClass.status === 'cancelled'"
            @click="openPanel({ kind: 'bulk-enroll', class: selectedClass })"
          >
            Gán hàng loạt
          </UButton>
        </div>
      </div>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm theo tên hoặc email" class="min-w-56 flex-1">
          <UInput
            v-model="enrollmentSearch"
            icon="i-lucide-search"
            placeholder="Nhập tên hoặc email học viên…"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Số dòng">
          <USelect
            v-model="enrollmentPerPage"
            :items="[
              { label: '20 / trang', value: 20 },
              { label: '50 / trang', value: 50 },
              { label: '100 / trang', value: 100 },
            ]"
            class="w-32"
          />
        </UFormField>
      </div>
      <div v-if="enrollmentsLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="enrollmentsError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="enrollmentsError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadEnrollments">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="enrollments.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-users" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Lớp chưa có học viên nào khớp bộ lọc</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Ghi danh học viên đã có tài khoản hoặc gán hàng loạt từ danh sách email.
          </p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium">Học viên</th>
                  <th class="px-4 py-3 font-medium">Email</th>
                  <th class="px-4 py-3 font-medium">Ngày ghi danh</th>
                  <th class="px-4 py-3 font-medium">Trạng thái</th>
                  <th class="px-4 py-3 text-right font-medium">Thao tác</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="enrollment in enrollments"
                  :key="enrollment.id"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                >
                  <td class="px-4 py-3 font-medium">{{ enrollment.studentName }}</td>
                  <td class="px-4 py-3">{{ enrollment.studentEmail }}</td>
                  <td class="px-4 py-3">{{ formatDateTime(enrollment.enrolledAt) }}</td>
                  <td class="px-4 py-3">
                    <UBadge color="neutral" variant="soft">
                      {{ ENROLLMENT_STATUS_LABELS[enrollment.status] ?? enrollment.status }}
                    </UBadge>
                  </td>
                  <td class="px-4 py-3">
                    <div v-if="canManage && enrollment.status === 'active'" class="flex justify-end">
                      <UButton
                        size="xs"
                        variant="ghost"
                        color="error"
                        icon="i-lucide-user-minus"
                        aria-label="Rút ghi danh"
                        @click="
                          openPanel({
                            kind: 'withdraw',
                            class: selectedClass,
                            enrollment,
                          })
                        "
                      />
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex justify-end">
          <UPagination
            v-model:page="enrollmentPage"
            :total="enrollmentTotal"
            :items-per-page="enrollmentPerPage"
          />
        </div>
      </template>
    </section>
  </div>
</template>
