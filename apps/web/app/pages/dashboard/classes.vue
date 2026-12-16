<script setup lang="ts">
import { useForm } from 'vee-validate';

import type {
  AdminUser,
  Campus,
  Class,
  ClassSession,
  Course,
  GenerateSessionsResponse,
  Room,
  SessionConflict,
} from '@lms/api-client';
import { ApiClientError } from '@lms/api-client';

// Classes and weekly scheduling (phase 3, issue #6). Staff read the
// center schedule (backend narrows TEACHER to own classes);
// SUPER_ADMIN and ACADEMIC_MANAGER manage classes and sessions.
// Conflict errors list the clashing sessions from details.conflicts.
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
const classSearch = ref('');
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
  await loadSessions();
}

// --- Reference data for selects -------------------------------------
const courses = ref<Course[]>([]);
const campuses = ref<Campus[]>([]);
const rooms = ref<Room[]>([]);
const teachers = ref<AdminUser[]>([]);
const assistants = ref<AdminUser[]>([]);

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
  const [teacherResult, assistantResult] = await Promise.allSettled([
    api.getPage<AdminUser>('/api/v1/admin/users?page=1&perPage=100&role=TEACHER&status=active'),
    api.getPage<AdminUser>('/api/v1/admin/users?page=1&perPage=100&role=TA&status=active'),
  ]);
  if (teacherResult.status === 'fulfilled') teachers.value = teacherResult.value.items;
  if (assistantResult.status === 'fulfilled') assistants.value = assistantResult.value.items;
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

function openPanel(next: Panel) {
  panel.value = next;
  panelError.value = null;
  panelConflicts.value = [];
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
        Mở lớp từ khoá học, sinh lịch học theo tuần và chống trùng phòng/giáo viên.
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
          <template v-else>
            Bản ghi sẽ bị xoá mềm: không còn hiện trong danh sách, mã lớp có thể dùng lại sau.
          </template>
        </p>
        <div class="flex gap-2">
          <UButton
            color="error"
            :loading="busy"
            :disabled="panel.kind === 'delete-class' && panel.class.sessionCount > 0"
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
  </div>
</template>
