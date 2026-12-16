<script setup lang="ts">
import type {
  Class,
  ClassSession,
  MarkAttendanceEntry,
  SessionAttendance,
  SessionFeedbackSummary,
} from '@lms/api-client';

// Student attendance and session feedback (phase 3, issue #7).
// Staff pick a class and a session, mark the whole sheet in bulk
// (present/absent/excused/late with teacher/coordinator notes) and
// read anonymized session feedback; a student rates a session they
// attended once. The backend scopes TEACHER/TA to assigned
// sessions and STUDENT to enrolled classes.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const STAFF_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'];
const isStaff = computed(() => STAFF_ROLES.some((role) => auth.roles.includes(role)));
const isStudent = computed(() => !isStaff.value && auth.roles.includes('STUDENT'));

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
    .filter((entry) => draft.value[entry.studentUserId]?.status)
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

watch(selectedClassId, loadSessions);
watch(selectedSessionId, async () => {
  await Promise.all([loadSheet(), loadFeedback()]);
});
watch(entryPerPage, () => {
  entryPage.value = 1;
});
onMounted(loadClasses);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Điểm danh &amp; đánh giá buổi học</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        <template v-if="isStaff">
          Chọn lớp và buổi học để điểm danh cả lớp một lần; đánh giá của học viên hiển thị ẩn danh.
        </template>
        <template v-else>
          Chọn lớp và buổi học đã tham dự để đánh giá buổi học (mỗi buổi một lần).
        </template>
      </p>
    </div>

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
                      <USelect
                        v-if="draft[entry.studentUserId]"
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
  </div>
</template>
