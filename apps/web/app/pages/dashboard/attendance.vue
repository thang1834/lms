<script setup lang="ts">
import type {
  AttendanceAlert,
  AttendanceQrCode,
  ChildAttendance,
  LinkedChild,
  Class,
  ClassSession,
  MarkAttendanceEntry,
  QrCheckinResult,
  SessionAttendance,
  SessionFeedbackSummary,
  SessionTimesheet,
  TeacherTimesheetEntry,
} from '@lms/api-client';

// Student attendance, session feedback, teacher/TA timesheet
// check-in and student QR self check-in (phase 3, issue #7).
// Staff pick a class and a session, mark the whole sheet in bulk
// (present/absent/excused/late with teacher/coordinator notes),
// open a short-lived rotating QR code for students to check
// themselves in, check themselves in/out of the teaching shift
// (a coordinator may record on behalf with a reason) and read
// anonymized session feedback; a student checks in with the QR
// code and rates a session they attended once. The backend
// scopes TEACHER/TA to assigned sessions and STUDENT to enrolled
// classes. A parent sees only linked children and their
// absence/late alerts; staff see alerts for their scope. Alerts
// are in-app only until a notification channel exists. No QR
// image library is bundled yet, so the code is shown as text
// plus a check-in link students open or type.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const STAFF_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'];
const isStaff = computed(() => STAFF_ROLES.some((role) => auth.roles.includes(role)));
const isStudent = computed(() => !isStaff.value && auth.roles.includes('STUDENT'));
const isParent = computed(() => auth.roles.includes('PARENT'));
// A parent without a staff/student role has no class list to load;
// their page is the linked-children and alert panels below.
const isParentOnly = computed(() => isParent.value && !isStaff.value && !isStudent.value);

const STATUS_OPTIONS = [
  { label: 'Có mặt', value: 'present' },
  { label: 'Vắng', value: 'absent' },
  { label: 'Vắng có phép', value: 'excused' },
  { label: 'Đi muộn', value: 'late' },
];
const STATUS_LABELS: Record<string, string> = {
  present: 'Có mặt',
  absent: 'Vắng',
  excused: 'Vắng có phép',
  late: 'Đi muộn',
  // Set only by confirming an attended makeup (phase 5); staff
  // cannot pick it on the sheet and saving leaves it untouched.
  made_up: 'Đã học bù',
};
const SESSION_STATUS_LABELS: Record<string, string> = {
  scheduled: 'Đã xếp lịch',
  completed: 'Đã học',
  cancelled: 'Đã huỷ',
};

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
function formatTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', { hour: '2-digit', minute: '2-digit' }).format(
    new Date(value),
  );
}
function stars(rating: number): string {
  return '★'.repeat(rating) + '☆'.repeat(5 - rating);
}

// --- Class and session pickers --------------------------------------
const classes = ref<Class[]>([]);
const selectedClassId = ref('');
const sessions = ref<ClassSession[]>([]);
const selectedSessionId = ref('');
const loading = ref(true);
const loadError = ref<string | null>(null);

const selectedClass = computed(
  () => classes.value.find((item) => item.id === selectedClassId.value) ?? null,
);
const selectedSession = computed(
  () => sessions.value.find((item) => item.id === selectedSessionId.value) ?? null,
);
const classOptions = computed(() =>
  classes.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);
const sessionOptions = computed(() =>
  sessions.value.map((item) => ({
    label: `${formatDateTime(item.startsAt)} – ${formatTime(item.endsAt)} · ${
      SESSION_STATUS_LABELS[item.status] ?? item.status
    }${item.topic ? ` · ${item.topic}` : ''}`,
    value: item.id,
  })),
);

async function loadClasses() {
  loading.value = true;
  loadError.value = null;
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
    if (classes.value.length > 0 && !selectedClassId.value) {
      selectedClassId.value = classes.value[0]!.id;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function loadSessions() {
  sessions.value = [];
  selectedSessionId.value = '';
  sheet.value = null;
  feedback.value = null;
  timesheet.value = null;
  if (!selectedClassId.value) return;
  try {
    const result = await api.getPage<ClassSession>(
      `/api/v1/classes/${selectedClassId.value}/sessions?page=1&perPage=100`,
    );
    sessions.value = result.items;
    // Default to the most recent session that has started, else the
    // next upcoming one, so marking/feedback opens on today's sheet.
    const now = Date.now();
    const started = [...sessions.value]
      .reverse()
      .find((item) => new Date(item.startsAt).getTime() <= now && item.status !== 'cancelled');
    selectedSessionId.value = (started ?? sessions.value[0])?.id ?? '';
  } catch (error) {
    loadError.value = errorMessage(error);
  }
}

// --- Attendance sheet (staff) ---------------------------------------
interface DraftEntry {
  status: string;
  teacherNote: string;
  coordinatorNote: string;
}
const sheet = ref<SessionAttendance | null>(null);
const draft = ref<Record<string, DraftEntry>>({});
const sheetLoading = ref(false);
const sheetError = ref<string | null>(null);
const saving = ref(false);
const entryPage = ref(1);
const entryPerPage = ref(20);

const pagedEntries = computed(() => {
  const entries = sheet.value?.entries ?? [];
  const start = (entryPage.value - 1) * entryPerPage.value;
  return entries.slice(start, start + entryPerPage.value);
});
const unmarkedCount = computed(
  () =>
    (sheet.value?.entries ?? []).filter((entry) => !draft.value[entry.studentUserId]?.status)
      .length,
);
const sessionCancelled = computed(() => selectedSession.value?.status === 'cancelled');

async function loadSheet() {
  sheet.value = null;
  draft.value = {};
  entryPage.value = 1;
  if (!selectedSessionId.value || !isStaff.value) return;
  sheetLoading.value = true;
  sheetError.value = null;
  try {
    sheet.value = await api.get<SessionAttendance>(
      `/api/v1/sessions/${selectedSessionId.value}/attendance`,
    );
    draft.value = Object.fromEntries(
      sheet.value.entries.map((entry) => [
        entry.studentUserId,
        {
          status: entry.status ?? '',
          teacherNote: entry.teacherNote ?? '',
          coordinatorNote: entry.coordinatorNote ?? '',
        },
      ]),
    );
  } catch (error) {
    sheetError.value = errorMessage(error);
  } finally {
    sheetLoading.value = false;
  }
}

function markAllPresent() {
  for (const entry of sheet.value?.entries ?? []) {
    const current = draft.value[entry.studentUserId];
    if (current && !current.status) current.status = 'present';
  }
}

async function saveSheet() {
  if (!selectedSessionId.value || !sheet.value) return;
  const entries: MarkAttendanceEntry[] = sheet.value.entries
    .filter(
      (entry) =>
        draft.value[entry.studentUserId]?.status &&
        draft.value[entry.studentUserId]?.status !== 'made_up',
    )
    .map((entry) => {
      const current = draft.value[entry.studentUserId]!;
      return {
        studentUserId: entry.studentUserId,
        status: current.status,
        teacherNote: current.teacherNote.trim() ? current.teacherNote.trim() : null,
        coordinatorNote: current.coordinatorNote.trim() ? current.coordinatorNote.trim() : null,
      };
    });
  if (entries.length === 0) {
    toast.add({ title: 'Chưa chọn trạng thái điểm danh cho học viên nào.', color: 'warning' });
    return;
  }
  saving.value = true;
  try {
    sheet.value = await api.put<SessionAttendance>(
      `/api/v1/sessions/${selectedSessionId.value}/attendance`,
      { entries },
    );
    draft.value = Object.fromEntries(
      sheet.value.entries.map((entry) => [
        entry.studentUserId,
        {
          status: entry.status ?? '',
          teacherNote: entry.teacherNote ?? '',
          coordinatorNote: entry.coordinatorNote ?? '',
        },
      ]),
    );
    toast.add({
      title: `Đã lưu điểm danh ${entries.length} học viên${
        unmarkedCount.value > 0 ? `, còn ${unmarkedCount.value} chưa điểm danh` : ''
      }.`,
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    saving.value = false;
  }
}

// --- Teacher/TA timesheet -------------------------------------------
const timesheet = ref<SessionTimesheet | null>(null);
const timesheetLoading = ref(false);
const timesheetError = ref<string | null>(null);
const recordingTimesheet = ref(false);
const isCoordinator = computed(() => auth.roles.includes('CLASS_COORDINATOR'));
const isTeacherOrAssistant = computed(
  () => auth.roles.includes('TEACHER') || auth.roles.includes('TA'),
);
const myTimesheetEntry = computed(
  () =>
    timesheet.value?.entries.find((entry) => entry.staffUserId === auth.user?.id) ?? null,
);
// The caller has a shift in this session when assigned directly or
// through the class, mirroring the backend scope.
const assignedToSession = computed(() => {
  const myId = auth.user?.id;
  if (!myId || !selectedSession.value) return false;
  return (
    selectedSession.value.teacherId === myId ||
    selectedSession.value.assistantId === myId ||
    selectedClass.value?.teacherId === myId ||
    selectedClass.value?.assistantId === myId
  );
});

function timesheetStatusLabel(entry: TeacherTimesheetEntry): string {
  if (!entry.status) return 'Chưa check-in';
  const base = entry.status === 'late' ? `Đi muộn ${entry.lateMinutes ?? 0} phút` : 'Đúng giờ';
  return entry.checkOutAt ? `${base} · Đã kết thúc ca` : `${base} · Đang dạy`;
}

async function loadTimesheet() {
  timesheet.value = null;
  proxyTarget.value = null;
  proxyReason.value = '';
  if (!selectedSessionId.value || !isStaff.value) return;
  timesheetLoading.value = true;
  timesheetError.value = null;
  try {
    timesheet.value = await api.get<SessionTimesheet>(
      `/api/v1/sessions/${selectedSessionId.value}/timesheet`,
    );
  } catch (error) {
    timesheetError.value = errorMessage(error);
  } finally {
    timesheetLoading.value = false;
  }
}

async function recordTimesheet(action: 'checkin' | 'checkout', staffUserId?: string) {
  if (!selectedSessionId.value) return;
  recordingTimesheet.value = true;
  try {
    await api.post(`/api/v1/attendance/teacher-${action}`, {
      sessionId: selectedSessionId.value,
      staffUserId: staffUserId ?? null,
      note: staffUserId ? proxyReason.value.trim() : null,
    });
    toast.add({
      title: action === 'checkin' ? 'Đã check-in ca dạy.' : 'Đã check-out ca dạy.',
      color: 'success',
    });
    proxyTarget.value = null;
    proxyReason.value = '';
    await Promise.all([loadTimesheet(), loadMyTimesheet()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    recordingTimesheet.value = false;
  }
}

// Coordinator recording on behalf: pick the row, give the reason.
const proxyTarget = ref<{ staffUserId: string; staffName: string; action: 'checkin' | 'checkout' } | null>(
  null,
);
const proxyReason = ref('');

// Own shifts, server-paginated at the admin-table default of 20.
const myShifts = ref<TeacherTimesheetEntry[]>([]);
const myShiftPage = ref(1);
const myShiftTotal = ref(0);
const myShiftsLoading = ref(false);

async function loadMyTimesheet() {
  if (!isTeacherOrAssistant.value) return;
  myShiftsLoading.value = true;
  try {
    const result = await api.getPage<TeacherTimesheetEntry>(
      `/api/v1/attendance/my-timesheet?page=${myShiftPage.value}&perPage=20`,
    );
    myShifts.value = result.items;
    myShiftTotal.value = result.meta?.total ?? result.items.length;
  } catch {
    // The session timesheet above already surfaces load errors;
    // the own-shifts list simply stays as it was.
  } finally {
    myShiftsLoading.value = false;
  }
}

watch(myShiftPage, loadMyTimesheet);

// --- Student QR self check-in ----------------------------------------
// Staff side: the assigned teacher/TA or a coordinator opens a code
// for the selected session. The plain token is shown once, expires
// in five minutes, and opening a new code revokes the old one, so
// a forwarded screenshot stops working (anti-proxy).
const qrCode = ref<AttendanceQrCode | null>(null);
const qrCreating = ref(false);
const qrSecondsLeft = ref(0);
let qrTimer: ReturnType<typeof setInterval> | null = null;

const canCreateQrCode = computed(
  () => isCoordinator.value || (isTeacherOrAssistant.value && assignedToSession.value),
);
const qrCheckinLink = computed(() =>
  qrCode.value && import.meta.client
    ? `${window.location.origin}/dashboard/attendance?qrToken=${qrCode.value.token}`
    : '',
);
const qrCountdown = computed(() => {
  const minutes = Math.floor(qrSecondsLeft.value / 60);
  const seconds = qrSecondsLeft.value % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
});

function stopQrCountdown() {
  if (qrTimer) clearInterval(qrTimer);
  qrTimer = null;
}
function startQrCountdown() {
  stopQrCountdown();
  const tick = () => {
    qrSecondsLeft.value = qrCode.value
      ? Math.max(0, Math.ceil((new Date(qrCode.value.expiresAt).getTime() - Date.now()) / 1000))
      : 0;
    if (qrSecondsLeft.value <= 0) stopQrCountdown();
  };
  tick();
  qrTimer = setInterval(tick, 1000);
}

async function createQrCode() {
  if (!selectedSessionId.value) return;
  qrCreating.value = true;
  try {
    qrCode.value = await api.post<AttendanceQrCode>(
      `/api/v1/sessions/${selectedSessionId.value}/attendance/qr-code`,
    );
    startQrCountdown();
    toast.add({
      title: 'Đã mở mã điểm danh QR, mã có hiệu lực 5 phút. Mã cũ (nếu có) đã hết hiệu lực.',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    qrCreating.value = false;
  }
}

async function copyQrLink() {
  if (!qrCheckinLink.value) return;
  try {
    await navigator.clipboard.writeText(qrCheckinLink.value);
    toast.add({ title: 'Đã sao chép link điểm danh.', color: 'success' });
  } catch {
    toast.add({ title: 'Không sao chép được, hãy chọn và sao chép link thủ công.', color: 'warning' });
  }
}

// Student side: paste/scan the code (a pasted check-in link is
// unwrapped), or land here from the QR link with ?qrToken=... and
// check in right away. The student only ever checks in themselves.
const route = useRoute();
const router = useRouter();
const qrTokenInput = ref('');
const qrCheckingIn = ref(false);
const qrResult = ref<QrCheckinResult | null>(null);

function extractQrToken(raw: string): string {
  const value = raw.trim();
  const match = value.match(/[?&]qrToken=([^&#\s]+)/);
  return match ? decodeURIComponent(match[1]!) : value;
}

async function submitQrCheckin() {
  const token = extractQrToken(qrTokenInput.value);
  if (!token) {
    toast.add({ title: 'Nhập hoặc quét mã điểm danh trước đã.', color: 'warning' });
    return;
  }
  qrCheckingIn.value = true;
  try {
    qrResult.value = await api.post<QrCheckinResult>('/api/v1/attendance/qr-checkin', { token });
    qrTokenInput.value = '';
    toast.add({
      title:
        qrResult.value.status === 'late'
          ? `Đã điểm danh: đi muộn ${qrResult.value.lateMinutes} phút.`
          : 'Đã điểm danh: có mặt đúng giờ.',
      color: 'success',
    });
    await loadFeedback();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    qrCheckingIn.value = false;
  }
}

// --- Session feedback ------------------------------------------------
const feedback = ref<SessionFeedbackSummary | null>(null);
const feedbackLoading = ref(false);
const feedbackError = ref<string | null>(null);
const myRating = ref(5);
const myComment = ref('');
const submittingFeedback = ref(false);

const sessionStarted = computed(
  () =>
    selectedSession.value !== null &&
    new Date(selectedSession.value.startsAt).getTime() <= Date.now(),
);
const canSubmitFeedback = computed(
  () =>
    isStudent.value &&
    sessionStarted.value &&
    !sessionCancelled.value &&
    feedback.value !== null &&
    feedback.value.myFeedback === null &&
    feedback.value.myAttendanceStatus !== 'absent' &&
    feedback.value.myAttendanceStatus !== 'excused',
);

async function loadFeedback() {
  feedback.value = null;
  if (!selectedSessionId.value) return;
  feedbackLoading.value = true;
  feedbackError.value = null;
  try {
    feedback.value = await api.get<SessionFeedbackSummary>(
      `/api/v1/sessions/${selectedSessionId.value}/feedback`,
    );
  } catch (error) {
    feedbackError.value = errorMessage(error);
  } finally {
    feedbackLoading.value = false;
  }
}

async function submitFeedback() {
  if (!selectedSessionId.value) return;
  submittingFeedback.value = true;
  try {
    await api.post(`/api/v1/sessions/${selectedSessionId.value}/feedback`, {
      rating: myRating.value,
      comment: myComment.value.trim() ? myComment.value.trim() : null,
    });
    myComment.value = '';
    toast.add({ title: 'Đã gửi đánh giá buổi học. Cảm ơn bạn!', color: 'success' });
    await loadFeedback();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submittingFeedback.value = false;
  }
}


// --- Parent linked children and absence/late alerts ------------------
// A parent only ever sees students actively linked to their account
// (backend CHILD scope); staff see alerts for the whole center or
// their assigned classes. Alerts are computed by the backend from
// marked attendance and shown in-app only: no email/Zalo message is
// sent until a notification channel exists.
const RELATIONSHIP_LABELS: Record<string, string> = {
  father: 'Cha',
  mother: 'Mẹ',
  guardian: 'Người giám hộ',
  other: 'Quan hệ khác',
};
const ALERT_FILTER_OPTIONS = [
  { label: 'Tất cả cảnh báo', value: 'all' },
  { label: 'Vắng', value: 'absent' },
  { label: 'Đi muộn', value: 'late' },
];

const children = ref<LinkedChild[]>([]);
const selectedChildId = ref('');
const childrenLoading = ref(false);
const childrenError = ref<string | null>(null);
const childAttendance = ref<ChildAttendance | null>(null);
const childPage = ref(1);
const childTotal = ref(0);
const childLoading = ref(false);

const childOptions = computed(() =>
  children.value.map((child) => ({
    label: `${child.studentName} (${RELATIONSHIP_LABELS[child.relationship] ?? child.relationship})`,
    value: child.studentUserId,
  })),
);
const selectedChild = computed(
  () => children.value.find((child) => child.studentUserId === selectedChildId.value) ?? null,
);

async function loadChildren() {
  if (!isParent.value) return;
  childrenLoading.value = true;
  childrenError.value = null;
  try {
    const result = await api.getPage<LinkedChild>('/api/v1/attendance/my-children?page=1&perPage=20');
    children.value = result.items;
    if (children.value.length > 0 && !selectedChildId.value) {
      selectedChildId.value = children.value[0]!.studentUserId;
    }
  } catch (error) {
    childrenError.value = errorMessage(error);
  } finally {
    childrenLoading.value = false;
  }
}

async function loadChildAttendance() {
  childAttendance.value = null;
  if (!selectedChildId.value) return;
  childLoading.value = true;
  try {
    const result = await api.getWithMeta<ChildAttendance>(
      `/api/v1/attendance/children/${selectedChildId.value}?page=${childPage.value}&perPage=20`,
    );
    childAttendance.value = result.data;
    childTotal.value = result.meta?.total ?? result.data.entries.length;
  } catch (error) {
    childrenError.value = errorMessage(error);
  } finally {
    childLoading.value = false;
  }
}

const alerts = ref<AttendanceAlert[]>([]);
const alertPage = ref(1);
const alertTotal = ref(0);
const alertStatusFilter = ref('all');
const alertsLoading = ref(false);
const alertsError = ref<string | null>(null);

async function loadAlerts() {
  if (!isStaff.value && !isParent.value) return;
  alertsLoading.value = true;
  alertsError.value = null;
  try {
    const status = alertStatusFilter.value === 'all' ? '' : `&status=${alertStatusFilter.value}`;
    const result = await api.getPage<AttendanceAlert>(
      `/api/v1/attendance/alerts?page=${alertPage.value}&perPage=20${status}`,
    );
    alerts.value = result.items;
    alertTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    alertsError.value = errorMessage(error);
  } finally {
    alertsLoading.value = false;
  }
}

watch(selectedChildId, async () => {
  childPage.value = 1;
  await loadChildAttendance();
});
watch(childPage, loadChildAttendance);
watch(alertPage, loadAlerts);
watch(alertStatusFilter, async () => {
  alertPage.value = 1;
  await loadAlerts();
});

watch(selectedClassId, loadSessions);
watch(selectedSessionId, async () => {
  qrCode.value = null;
  qrSecondsLeft.value = 0;
  stopQrCountdown();
  await Promise.all([loadSheet(), loadFeedback(), loadTimesheet()]);
});
watch(entryPerPage, () => {
  entryPage.value = 1;
});
onMounted(async () => {
  if (isParentOnly.value) {
    loading.value = false;
    await Promise.all([loadChildren(), loadAlerts()]);
    return;
  }
  await loadClasses();
  await loadMyTimesheet();
  if (isParent.value) await loadChildren();
  await loadAlerts();
  // Landing from a scanned QR link: check in once, then strip the
  // token from the address bar so a refresh cannot resubmit it.
  const scanned = route.query.qrToken;
  if (isStudent.value && typeof scanned === 'string' && scanned) {
    qrTokenInput.value = scanned;
    await router.replace({ query: {} });
    await submitQrCheckin();
  }
});
onUnmounted(stopQrCountdown);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Điểm danh &amp; đánh giá buổi học</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        <template v-if="isStaff">
          Chọn lớp và buổi học để điểm danh cả lớp một lần; đánh giá của học viên hiển thị ẩn danh.
        </template>
        <template v-else-if="isParentOnly">
          Xem điểm danh và cảnh báo vắng/đi muộn của học viên đã liên kết với tài khoản của bạn.
        </template>
        <template v-else>
          Quét mã QR giáo viên hiển thị để tự điểm danh, chọn lớp và buổi học đã tham dự để đánh
          giá buổi học (mỗi buổi một lần).
        </template>
      </p>
    </div>

    <template v-if="!isParentOnly">
    <div v-if="loading" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UAlert
      v-else-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadClasses">Thử lại</UButton>
      </template>
    </UAlert>
    <UCard v-else-if="classes.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-clipboard-check" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">
          {{ isStudent ? 'Bạn chưa ghi danh lớp học nào' : 'Chưa có lớp học nào trong phạm vi của bạn' }}
        </p>
      </div>
    </UCard>
    <template v-else>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Lớp học" class="min-w-64 flex-1">
          <USelect v-model="selectedClassId" :items="classOptions" class="w-full" />
        </UFormField>
        <UFormField label="Buổi học" class="min-w-72 flex-1">
          <USelect
            v-model="selectedSessionId"
            :items="sessionOptions"
            :disabled="sessions.length === 0"
            class="w-full"
          />
        </UFormField>
      </div>
      <UCard v-if="selectedClass && sessions.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-calendar-x" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Lớp {{ selectedClass.code }} chưa có buổi học nào</p>
        </div>
      </UCard>

      <!-- Attendance sheet -->
      <section v-if="isStaff && selectedSession" class="space-y-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">
              Bảng điểm danh — {{ formatDateTime(selectedSession.startsAt) }}
            </h2>
            <p v-if="sheet" class="text-sm text-neutral-500 dark:text-neutral-400">
              Sĩ số {{ sheet.summary.totalStudents }} · Có mặt {{ sheet.summary.present }} · Vắng
              {{ sheet.summary.absent }} · Vắng có phép {{ sheet.summary.excused }} · Đi muộn
              {{ sheet.summary.late }} · Chưa điểm danh {{ sheet.summary.unmarked }}
            </p>
          </div>
          <div class="flex flex-wrap gap-2">
            <UButton
              variant="soft"
              icon="i-lucide-check-check"
              :disabled="!sheet || sessionCancelled"
              @click="markAllPresent"
            >
              Tất cả có mặt
            </UButton>
            <UButton
              icon="i-lucide-save"
              :loading="saving"
              :disabled="!sheet || sessionCancelled"
              @click="saveSheet"
            >
              Lưu điểm danh
            </UButton>
          </div>
        </div>
        <UAlert
          v-if="sessionCancelled"
          color="warning"
          variant="soft"
          icon="i-lucide-circle-alert"
          title="Buổi học đã bị huỷ, không thể điểm danh."
        />
        <div v-if="sheetLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UAlert
          v-else-if="sheetError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="sheetError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadSheet">Thử lại</UButton>
          </template>
        </UAlert>
        <UCard v-else-if="sheet && sheet.entries.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-users" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Lớp chưa có học viên ghi danh</p>
          </div>
        </UCard>
        <template v-else-if="sheet">
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Số dòng">
              <USelect
                v-model="entryPerPage"
                :items="[
                  { label: '20 / trang', value: 20 },
                  { label: '50 / trang', value: 50 },
                  { label: '100 / trang', value: 100 },
                ]"
                class="w-32"
              />
            </UFormField>
            <p v-if="unmarkedCount > 0" class="text-sm text-neutral-500 dark:text-neutral-400">
              Còn {{ unmarkedCount }} học viên chưa chọn trạng thái (lưu vẫn được, điểm danh bổ
              sung sau).
            </p>
          </div>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Học viên</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th class="px-4 py-3 font-medium">Nhận xét của giáo viên</th>
                    <th class="px-4 py-3 font-medium">Ghi chú vận hành</th>
                    <th class="px-4 py-3 font-medium">Điểm danh bởi</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="entry in pagedEntries"
                    :key="entry.studentUserId"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ entry.studentName }}</div>
                      <div class="text-neutral-500 dark:text-neutral-400">
                        {{ entry.studentEmail }}
                        <UBadge
                          v-if="entry.enrollmentStatus !== 'active'"
                          color="neutral"
                          variant="soft"
                          class="ml-1"
                        >
                          {{ entry.enrollmentStatus === 'completed' ? 'Đã hoàn thành' : 'Đã rút ghi danh' }}
                        </UBadge>
                      </div>
                    </td>
                    <td class="px-4 py-3">
                      <UBadge v-if="entry.status === 'made_up'" color="success" variant="soft">
                        Đã học bù
                      </UBadge>
                      <USelect
                        v-else-if="draft[entry.studentUserId]"
                        v-model="draft[entry.studentUserId]!.status"
                        :items="STATUS_OPTIONS"
                        placeholder="Chưa điểm danh"
                        :disabled="sessionCancelled"
                        class="w-40"
                      />
                    </td>
                    <td class="px-4 py-3">
                      <UInput
                        v-if="draft[entry.studentUserId]"
                        v-model="draft[entry.studentUserId]!.teacherNote"
                        placeholder="Nhận xét buổi học…"
                        :disabled="sessionCancelled"
                        class="w-52"
                      />
                    </td>
                    <td class="px-4 py-3">
                      <UInput
                        v-if="draft[entry.studentUserId]"
                        v-model="draft[entry.studentUserId]!.coordinatorNote"
                        placeholder="Ghi chú chăm sóc…"
                        :disabled="sessionCancelled"
                        class="w-52"
                      />
                    </td>
                    <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                      {{ entry.markedByName ?? '—' }}
                      <UBadge
                        v-if="entry.checkinSource === 'qr'"
                        color="success"
                        variant="soft"
                        class="ml-1"
                      >
                        Tự điểm danh QR
                      </UBadge>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="entryPage"
              :total="sheet.entries.length"
              :items-per-page="entryPerPage"
            />
          </div>
        </template>
      </section>

      <!-- Student QR self check-in (staff opens the code) -->
      <section v-if="isStaff && selectedSession && canCreateQrCode" class="space-y-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">Mã điểm danh QR cho học viên</h2>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Mở mã để học viên tự điểm danh bằng tài khoản của mình. Mã có hiệu lực 5 phút; mở mã
              mới thì mã cũ hết hiệu lực ngay, chống điểm danh hộ bằng ảnh chụp màn hình.
            </p>
          </div>
          <UButton
            icon="i-lucide-qr-code"
            :loading="qrCreating"
            :disabled="sessionCancelled"
            @click="createQrCode"
          >
            {{ qrCode ? 'Tạo mã mới (mã cũ hết hiệu lực)' : 'Mở mã điểm danh QR' }}
          </UButton>
        </div>
        <UAlert
          v-if="sessionCancelled"
          color="warning"
          variant="soft"
          icon="i-lucide-circle-alert"
          title="Buổi học đã bị huỷ, không mở mã điểm danh được."
        />
        <UCard v-else-if="qrCode">
          <div class="space-y-3">
            <div class="flex flex-wrap items-center gap-3">
              <UBadge :color="qrSecondsLeft > 0 ? 'success' : 'error'" variant="soft">
                {{
                  qrSecondsLeft > 0
                    ? `Còn hiệu lực ${qrCountdown}`
                    : 'Mã đã hết hạn, hãy tạo mã mới'
                }}
              </UBadge>
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                Hết hạn lúc {{ formatTime(qrCode.expiresAt) }}
              </span>
            </div>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Bản này chưa vẽ hình QR: học viên mở link điểm danh bên dưới (hoặc nhập mã) bằng
              điện thoại đã đăng nhập tài khoản của mình.
            </p>
            <div>
              <p class="text-sm font-medium">Link điểm danh</p>
              <div class="mt-1 flex flex-wrap items-center gap-2">
                <code class="min-w-0 flex-1 break-all rounded bg-neutral-100 px-3 py-2 text-sm dark:bg-neutral-900">
                  {{ qrCheckinLink }}
                </code>
                <UButton variant="soft" icon="i-lucide-copy" @click="copyQrLink">
                  Sao chép link
                </UButton>
              </div>
            </div>
            <div>
              <p class="text-sm font-medium">Mã điểm danh (nhập tay nếu không mở được link)</p>
              <code class="mt-1 block break-all rounded bg-neutral-100 px-3 py-2 font-mono text-sm dark:bg-neutral-900">
                {{ qrCode.token }}
              </code>
            </div>
          </div>
        </UCard>
      </section>

      <!-- Student QR self check-in (student scans/enters the code) -->
      <section v-if="isStudent" class="space-y-4">
        <div>
          <h2 class="text-lg font-semibold">Tự điểm danh bằng mã QR</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Quét mã QR giáo viên đang hiển thị, hoặc dán link/mã điểm danh vào đây. Bạn chỉ điểm
            danh được cho chính mình, mã hết hạn sau 5 phút.
          </p>
        </div>
        <UAlert
          v-if="qrResult"
          color="success"
          variant="soft"
          icon="i-lucide-clipboard-check"
          :title="`Đã điểm danh ${qrResult.classCode} — ${qrResult.className}: ${
            qrResult.status === 'late' ? `đi muộn ${qrResult.lateMinutes} phút` : 'có mặt đúng giờ'
          } (lúc ${formatTime(qrResult.checkedInAt)}).`"
        />
        <form class="flex flex-wrap items-end gap-3" @submit.prevent="submitQrCheckin">
          <UFormField label="Link hoặc mã điểm danh" class="min-w-72 flex-1">
            <UInput
              v-model="qrTokenInput"
              placeholder="Dán link điểm danh hoặc nhập mã giáo viên hiển thị…"
              class="w-full"
            />
          </UFormField>
          <UButton type="submit" icon="i-lucide-qr-code" :loading="qrCheckingIn">
            Điểm danh ngay
          </UButton>
        </form>
      </section>

      <!-- Teacher/TA timesheet -->
      <section v-if="isStaff && selectedSession" class="space-y-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">Chấm công ca dạy</h2>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Giáo viên/trợ giảng tự check-in, check-out; đi muộn tính từ giờ bắt đầu buổi học.
            </p>
          </div>
          <div v-if="isTeacherOrAssistant && assignedToSession" class="flex flex-wrap gap-2">
            <UButton
              v-if="!myTimesheetEntry?.status"
              icon="i-lucide-log-in"
              :loading="recordingTimesheet"
              :disabled="sessionCancelled"
              @click="recordTimesheet('checkin')"
            >
              Check-in ca dạy
            </UButton>
            <UButton
              v-else-if="!myTimesheetEntry.checkOutAt"
              icon="i-lucide-log-out"
              :loading="recordingTimesheet"
              :disabled="sessionCancelled"
              @click="recordTimesheet('checkout')"
            >
              Check-out ca dạy
            </UButton>
            <UBadge v-else color="success" variant="soft" class="self-center">
              Đã kết thúc ca · dạy thực tế {{ myTimesheetEntry.actualDurationMinutes ?? 0 }} phút
            </UBadge>
          </div>
        </div>
        <div v-if="timesheetLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-24" />
        </div>
        <UAlert
          v-else-if="timesheetError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="timesheetError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadTimesheet">Thử lại</UButton>
          </template>
        </UAlert>
        <UCard v-else-if="timesheet && timesheet.entries.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-clock" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Buổi học chưa phân công giáo viên/trợ giảng</p>
          </div>
        </UCard>
        <template v-else-if="timesheet">
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Nhân sự</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th class="px-4 py-3 font-medium">Giờ vào</th>
                    <th class="px-4 py-3 font-medium">Giờ ra</th>
                    <th class="px-4 py-3 font-medium">Phút dạy thực tế</th>
                    <th class="px-4 py-3 font-medium">Ghi nhận bởi</th>
                    <th v-if="isCoordinator" class="px-4 py-3 font-medium">Ghi hộ</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="entry in timesheet.entries"
                    :key="entry.staffUserId"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ entry.staffName }}</div>
                      <div class="text-neutral-500 dark:text-neutral-400">
                        {{ entry.staffRole === 'teacher' ? 'Giáo viên' : 'Trợ giảng' }} ·
                        {{ entry.staffEmail }}
                      </div>
                      <div v-if="entry.note || entry.checkOutNote" class="text-neutral-500 dark:text-neutral-400">
                        {{ [entry.note, entry.checkOutNote].filter(Boolean).join(' · ') }}
                      </div>
                    </td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="!entry.status ? 'neutral' : entry.status === 'late' ? 'warning' : 'success'"
                        variant="soft"
                      >
                        {{ timesheetStatusLabel(entry) }}
                      </UBadge>
                    </td>
                    <td class="px-4 py-3">
                      {{ entry.checkInAt ? formatTime(entry.checkInAt) : '—' }}
                    </td>
                    <td class="px-4 py-3">
                      {{ entry.checkOutAt ? formatTime(entry.checkOutAt) : '—' }}
                    </td>
                    <td class="px-4 py-3">{{ entry.actualDurationMinutes ?? '—' }}</td>
                    <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                      {{ entry.checkOutRecordedByName ?? entry.recordedByName ?? '—' }}
                    </td>
                    <td v-if="isCoordinator" class="px-4 py-3">
                      <UButton
                        v-if="!entry.status"
                        size="sm"
                        variant="soft"
                        :disabled="sessionCancelled"
                        @click="
                          proxyTarget = {
                            staffUserId: entry.staffUserId,
                            staffName: entry.staffName,
                            action: 'checkin',
                          }
                        "
                      >
                        Ghi hộ check-in
                      </UButton>
                      <UButton
                        v-else-if="!entry.checkOutAt"
                        size="sm"
                        variant="soft"
                        :disabled="sessionCancelled"
                        @click="
                          proxyTarget = {
                            staffUserId: entry.staffUserId,
                            staffName: entry.staffName,
                            action: 'checkout',
                          }
                        "
                      >
                        Ghi hộ check-out
                      </UButton>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <form
            v-if="isCoordinator && proxyTarget"
            class="flex flex-wrap items-end gap-3"
            @submit.prevent="recordTimesheet(proxyTarget.action, proxyTarget.staffUserId)"
          >
            <UFormField
              :label="`Lý do ghi hộ ${proxyTarget.action === 'checkin' ? 'check-in' : 'check-out'} cho ${proxyTarget.staffName}`"
              class="min-w-72 flex-1"
            >
              <UInput
                v-model="proxyReason"
                placeholder="Ví dụ: giáo viên quên điện thoại"
                class="w-full"
              />
            </UFormField>
            <UButton
              type="submit"
              icon="i-lucide-save"
              :loading="recordingTimesheet"
              :disabled="!proxyReason.trim()"
            >
              Ghi nhận hộ
            </UButton>
            <UButton variant="soft" @click="proxyTarget = null">Huỷ</UButton>
          </form>
        </template>

        <div v-if="isTeacherOrAssistant" class="space-y-3">
          <h3 class="font-semibold">Ca dạy của tôi</h3>
          <div v-if="myShiftsLoading" class="space-y-2" aria-busy="true">
            <USkeleton class="h-16" />
          </div>
          <p v-else-if="myShifts.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
            Bạn chưa có ca dạy nào được ghi nhận.
          </p>
          <template v-else>
            <UCard :ui="{ body: 'p-0 sm:p-0' }">
              <div class="overflow-x-auto">
                <table class="w-full text-left text-sm">
                  <thead class="border-b border-neutral-200 dark:border-neutral-800">
                    <tr>
                      <th class="px-4 py-3 font-medium">Buổi học</th>
                      <th class="px-4 py-3 font-medium">Trạng thái</th>
                      <th class="px-4 py-3 font-medium">Giờ vào – ra</th>
                      <th class="px-4 py-3 font-medium">Phút dạy thực tế</th>
                    </tr>
                  </thead>
                  <tbody>
                    <tr
                      v-for="entry in myShifts"
                      :key="entry.id ?? entry.sessionId"
                      class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                    >
                      <td class="px-4 py-3">
                        <div class="font-medium">{{ entry.classCode }} — {{ entry.className }}</div>
                        <div class="text-neutral-500 dark:text-neutral-400">
                          {{ formatDateTime(entry.startsAt) }}
                        </div>
                      </td>
                      <td class="px-4 py-3">{{ timesheetStatusLabel(entry) }}</td>
                      <td class="px-4 py-3">
                        {{ entry.checkInAt ? formatTime(entry.checkInAt) : '—' }} –
                        {{ entry.checkOutAt ? formatTime(entry.checkOutAt) : 'chưa ra' }}
                      </td>
                      <td class="px-4 py-3">{{ entry.actualDurationMinutes ?? '—' }}</td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </UCard>
            <div class="flex justify-end">
              <UPagination v-model:page="myShiftPage" :total="myShiftTotal" :items-per-page="20" />
            </div>
          </template>
        </div>
      </section>

      <!-- Session feedback -->
      <section v-if="selectedSession" class="space-y-4">
        <h2 class="text-lg font-semibold">Đánh giá buổi học</h2>
        <div v-if="feedbackLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-24" />
        </div>
        <UAlert
          v-else-if="feedbackError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="feedbackError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadFeedback">Thử lại</UButton>
          </template>
        </UAlert>
        <template v-else-if="feedback">
          <UCard v-if="isStaff">
            <p class="font-medium">
              <template v-if="feedback.feedbackCount">
                {{ stars(Math.round(feedback.averageRating ?? 0)) }}
                {{ (feedback.averageRating ?? 0).toFixed(1) }}/5 · {{ feedback.feedbackCount }}
                lượt đánh giá (ẩn danh)
              </template>
              <template v-else>Chưa có học viên nào đánh giá buổi này.</template>
            </p>
            <ul
              v-if="feedback.comments.length > 0"
              class="mt-3 space-y-2 text-sm text-neutral-600 dark:text-neutral-300"
            >
              <li v-for="(item, index) in feedback.comments" :key="index">
                <span class="font-medium">{{ stars(item.rating) }}</span>
                <span v-if="item.comment"> — {{ item.comment }}</span>
                <span class="text-neutral-400"> · {{ formatDateTime(item.createdAt) }}</span>
              </li>
            </ul>
          </UCard>
          <UCard v-else-if="isStudent">
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Điểm danh của bạn buổi này:
              <span class="font-medium text-neutral-700 dark:text-neutral-200">
                {{
                  feedback.myAttendanceStatus
                    ? (STATUS_LABELS[feedback.myAttendanceStatus] ?? feedback.myAttendanceStatus)
                    : 'Chưa điểm danh'
                }}
              </span>
            </p>
            <div v-if="feedback.myFeedback" class="mt-3">
              <p class="font-medium">Bạn đã đánh giá buổi này: {{ stars(feedback.myFeedback.rating) }}</p>
              <p v-if="feedback.myFeedback.comment" class="mt-1 text-sm">
                {{ feedback.myFeedback.comment }}
              </p>
            </div>
            <UAlert
              v-else-if="sessionCancelled"
              class="mt-3"
              color="warning"
              variant="soft"
              icon="i-lucide-circle-alert"
              title="Buổi học đã bị huỷ, không thể đánh giá."
            />
            <UAlert
              v-else-if="!sessionStarted"
              class="mt-3"
              color="neutral"
              variant="soft"
              icon="i-lucide-clock"
              title="Buổi học chưa bắt đầu. Bạn đánh giá được sau khi buổi học diễn ra."
            />
            <UAlert
              v-else-if="!canSubmitFeedback"
              class="mt-3"
              color="warning"
              variant="soft"
              icon="i-lucide-circle-alert"
              title="Bạn được ghi nhận vắng buổi này nên không đánh giá được. Liên hệ trung tâm nếu điểm danh chưa đúng."
            />
            <form v-else class="mt-3 space-y-3" @submit.prevent="submitFeedback">
              <UFormField label="Mức độ hài lòng">
                <div class="flex gap-1" role="radiogroup" aria-label="Chọn số sao">
                  <UButton
                    v-for="value in [1, 2, 3, 4, 5]"
                    :key="value"
                    type="button"
                    :variant="value <= myRating ? 'solid' : 'soft'"
                    color="warning"
                    icon="i-lucide-star"
                    :aria-label="`${value} sao`"
                    @click="myRating = value"
                  />
                </div>
              </UFormField>
              <UFormField label="Nhận xét (tuỳ chọn)">
                <UTextarea
                  v-model="myComment"
                  placeholder="Buổi học hôm nay thế nào? Điều gì giúp bạn học tốt hơn?"
                  :rows="3"
                  class="w-full"
                />
              </UFormField>
              <UButton type="submit" icon="i-lucide-send" :loading="submittingFeedback">
                Gửi đánh giá
              </UButton>
            </form>
          </UCard>
        </template>
      </section>
    </template>
    </template>

    <!-- Parent: linked children attendance -->
    <section v-if="isParent" class="space-y-4">
      <div>
        <h2 class="text-lg font-semibold">Điểm danh của con</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Chỉ hiển thị học viên đã được trung tâm liên kết với tài khoản phụ huynh của bạn.
        </p>
      </div>
      <div v-if="childrenLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 2" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="childrenError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="childrenError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadChildren">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="children.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-users" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có học viên nào được liên kết với tài khoản của bạn</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Vui lòng liên hệ trung tâm để xác thực quan hệ và liên kết tài khoản học viên.
          </p>
        </div>
      </UCard>
      <template v-else>
        <UFormField label="Học viên" class="max-w-md">
          <USelect v-model="selectedChildId" :items="childOptions" class="w-full" />
        </UFormField>
        <p v-if="selectedChild" class="text-sm text-neutral-500 dark:text-neutral-400">
          Đã điểm danh {{ selectedChild.summary.totalMarked }} buổi · Có mặt
          {{ selectedChild.summary.present }} · Vắng {{ selectedChild.summary.absent }} · Vắng có
          phép {{ selectedChild.summary.excused }} · Đi muộn {{ selectedChild.summary.late }} ·
          Cảnh báo vắng/muộn {{ selectedChild.summary.alertCount }}
        </p>
        <div v-if="childLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UCard v-else-if="childAttendance && childAttendance.entries.length === 0">
          <div class="py-8 text-center">
            <p class="font-medium">Chưa có buổi học nào được điểm danh</p>
          </div>
        </UCard>
        <template v-else-if="childAttendance">
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Buổi học</th>
                    <th class="px-4 py-3 font-medium">Lớp</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th class="px-4 py-3 font-medium">Nhận xét giáo viên</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="entry in childAttendance.entries"
                    :key="entry.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-800/60"
                  >
                    <td class="px-4 py-3">
                      {{ formatDateTime(entry.startsAt) }}
                      <span v-if="entry.topic" class="text-neutral-500 dark:text-neutral-400">
                        · {{ entry.topic }}
                      </span>
                    </td>
                    <td class="px-4 py-3">{{ entry.classCode }} — {{ entry.className }}</td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="
                          entry.status === 'absent'
                            ? 'error'
                            : entry.status === 'late'
                              ? 'warning'
                              : 'success'
                        "
                        variant="soft"
                      >
                        {{ STATUS_LABELS[entry.status] ?? entry.status }}
                      </UBadge>
                      <UBadge
                        v-if="entry.checkinSource === 'qr'"
                        color="neutral"
                        variant="soft"
                        class="ml-1"
                      >
                        Tự điểm danh QR
                      </UBadge>
                    </td>
                    <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                      {{ entry.teacherNote ?? '—' }}
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination v-model:page="childPage" :total="childTotal" :items-per-page="20" />
          </div>
        </template>
      </template>
    </section>

    <!-- Computed absence/late alerts (in-app only) -->
    <section v-if="isStaff || isParent" class="space-y-4">
      <div class="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h2 class="text-lg font-semibold">Cảnh báo vắng / đi muộn</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{
              isParent && !isStaff
                ? 'Các buổi con bạn bị ghi vắng hoặc đi muộn.'
                : 'Các buổi học viên bị ghi vắng hoặc đi muộn trong phạm vi của bạn.'
            }}
            Cảnh báo hiển thị trong ứng dụng; trung tâm chưa gửi qua email/Zalo.
          </p>
        </div>
        <UFormField label="Loại cảnh báo">
          <USelect v-model="alertStatusFilter" :items="ALERT_FILTER_OPTIONS" class="w-44" />
        </UFormField>
      </div>
      <div v-if="alertsLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 2" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="alertsError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="alertsError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadAlerts">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="alerts.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-bell-off" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có cảnh báo vắng hoặc đi muộn</p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium">Buổi học</th>
                  <th class="px-4 py-3 font-medium">Học viên</th>
                  <th class="px-4 py-3 font-medium">Lớp</th>
                  <th class="px-4 py-3 font-medium">Cảnh báo</th>
                  <th class="px-4 py-3 font-medium">Nhận xét giáo viên</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="alert in alerts"
                  :key="alert.id"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-800/60"
                >
                  <td class="px-4 py-3">
                    {{ formatDateTime(alert.startsAt) }}
                    <span v-if="alert.topic" class="text-neutral-500 dark:text-neutral-400">
                      · {{ alert.topic }}
                    </span>
                  </td>
                  <td class="px-4 py-3">{{ alert.studentName }}</td>
                  <td class="px-4 py-3">{{ alert.classCode }} — {{ alert.className }}</td>
                  <td class="px-4 py-3">
                    <UBadge :color="alert.kind === 'absent' ? 'error' : 'warning'" variant="soft">
                      {{ STATUS_LABELS[alert.kind] ?? alert.kind }}
                    </UBadge>
                  </td>
                  <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                    {{ alert.teacherNote ?? '—' }}
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex justify-end">
          <UPagination v-model:page="alertPage" :total="alertTotal" :items-per-page="20" />
        </div>
      </template>
    </section>
  </div>
</template>
