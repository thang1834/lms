<script setup lang="ts">
import type {
  AttendMakeupSessionRequest,
  CancelMakeupSessionRequest,
  Class,
  CreateMakeupSessionRequest,
  MakeupNeed,
  MakeupParallelSuggestion,
  MakeupSession,
  Room,
} from '@lms/api-client';

// Makeup sessions for absent students (phase 5, issue #9,
// FR-MAKEUP-01/02/03): the needs queue is computed from
// absent/excused attendance with parallel-class suggestions for
// the next 7 days; the coordinator schedules a parallel-class
// makeup in one click or a one-on-one tutoring window, then
// confirms attendance (which syncs the original attendance to
// made_up on the backend), a no-show, or cancels. No Zalo/SMS/
// push confirmation is sent yet (phase-9 channel).
const api = useApi();
const toast = useToast();

const needs = ref<MakeupNeed[]>([]);
const needsTotal = ref(0);
const needsPage = ref(1);
const needsLoading = ref(true);
const needsError = ref<string | null>(null);

const makeups = ref<MakeupSession[]>([]);
const makeupsTotal = ref(0);
const makeupsPage = ref(1);
const makeupsLoading = ref(true);
const makeupsError = ref<string | null>(null);
const statusFilter = ref('scheduled');
const perPage = 20;
const busyId = ref<string | null>(null);

const TYPE_LABELS: Record<string, string> = {
  parallel_class: 'Ghép lớp song song',
  tutor_1on1: 'Kèm 1-1',
};
const STATUS_LABELS: Record<string, string> = {
  scheduled: 'Đã xếp lịch',
  attended: 'Đã học bù',
  absent: 'Không đến',
  cancelled: 'Đã huỷ',
};
const STATUS_COLORS: Record<string, 'info' | 'success' | 'error' | 'neutral'> = {
  scheduled: 'info',
  attended: 'success',
  absent: 'error',
  cancelled: 'neutral',
};
const ATTENDANCE_LABELS: Record<string, string> = {
  absent: 'Vắng không phép',
  excused: 'Vắng có phép',
  made_up: 'Đã học bù',
};

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function loadNeeds() {
  needsLoading.value = true;
  needsError.value = null;
  try {
    const result = await api.getPage<MakeupNeed>(
      `/api/v1/makeup-sessions/needs?page=${needsPage.value}&perPage=${perPage}`,
    );
    needs.value = result.items;
    needsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    needsError.value = errorMessage(error);
    needs.value = [];
    needsTotal.value = 0;
  } finally {
    needsLoading.value = false;
  }
}

async function loadMakeups() {
  makeupsLoading.value = true;
  makeupsError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(makeupsPage.value),
      perPage: String(perPage),
    });
    if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
    const result = await api.getPage<MakeupSession>(
      `/api/v1/makeup-sessions?${params.toString()}`,
    );
    makeups.value = result.items;
    makeupsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    makeupsError.value = errorMessage(error);
    makeups.value = [];
    makeupsTotal.value = 0;
  } finally {
    makeupsLoading.value = false;
  }
}

async function refreshAll() {
  await Promise.all([loadNeeds(), loadMakeups()]);
}

// --- Scheduling -------------------------------------------------------
// Instructor picker derives from the teacher/assistant assignments
// of the class list (there is no staff directory endpoint for
// coordinators yet); the backend re-validates role and center.
const classes = ref<Class[]>([]);
const rooms = ref<Room[]>([]);
const selectedNeed = ref<MakeupNeed | null>(null);
const tutorForm = reactive({
  instructorId: '',
  date: '',
  startTime: '19:00',
  endTime: '20:30',
  roomId: '',
  meetUrl: '',
  coordinatorNotes: '',
});

const instructorOptions = computed(() => {
  const byId = new Map<string, string>();
  for (const cls of classes.value) {
    if (cls.teacherId && cls.teacherName) byId.set(cls.teacherId, cls.teacherName);
    if (cls.assistantId && cls.assistantName) {
      byId.set(cls.assistantId, cls.assistantName);
    }
  }
  return [...byId.entries()]
    .map(([value, label]) => ({ label, value }))
    .sort((a, b) => a.label.localeCompare(b.label, 'vi'));
});
const roomOptions = computed(() =>
  rooms.value
    .filter((room) => room.status === 'active')
    .map((room) => ({
      label: `${room.code} — ${room.name} (${room.campusName})`,
      value: room.id,
    })),
);

async function loadPickers() {
  try {
    const [classResult, roomResult] = await Promise.all([
      api.getPage<Class>('/api/v1/classes?page=1&perPage=100'),
      api.getPage<Room>('/api/v1/rooms?page=1&perPage=100'),
    ]);
    classes.value = classResult.items;
    rooms.value = roomResult.items;
  } catch {
    classes.value = [];
    rooms.value = [];
  }
}

async function scheduleParallel(need: MakeupNeed, suggestion: MakeupParallelSuggestion) {
  if (busyId.value) return;
  busyId.value = suggestion.targetSessionId;
  try {
    const body: CreateMakeupSessionRequest = {
      originalSessionId: need.originalSessionId,
      studentId: need.studentId,
      makeupType: 'parallel_class',
      targetSessionId: suggestion.targetSessionId,
    };
    await api.post<MakeupSession>('/api/v1/makeup-sessions', body);
    toast.add({
      title: `Đã xếp ${need.studentName} học bù ghép lớp ${suggestion.targetClassCode}.`,
      color: 'success',
    });
    if (selectedNeed.value?.attendanceId === need.attendanceId) {
      selectedNeed.value = null;
    }
    statusFilter.value = 'scheduled';
    makeupsPage.value = 1;
    await refreshAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busyId.value = null;
  }
}

function openTutorForm(need: MakeupNeed) {
  selectedNeed.value =
    selectedNeed.value?.attendanceId === need.attendanceId ? null : need;
}

async function submitTutor() {
  const need = selectedNeed.value;
  if (!need || busyId.value) return;
  if (!tutorForm.instructorId || !tutorForm.date) {
    toast.add({
      title: 'Chọn giáo viên/trợ giảng kèm và ngày học bù trước khi xếp lịch.',
      color: 'error',
    });
    return;
  }
  if (!tutorForm.roomId && !tutorForm.meetUrl.trim()) {
    toast.add({
      title: 'Chọn phòng học hoặc nhập link Meet/Zoom cho buổi kèm 1-1.',
      color: 'error',
    });
    return;
  }
  busyId.value = need.attendanceId;
  try {
    const body: CreateMakeupSessionRequest = {
      originalSessionId: need.originalSessionId,
      studentId: need.studentId,
      makeupType: 'tutor_1on1',
      instructorId: tutorForm.instructorId,
      startsAt: `${tutorForm.date}T${tutorForm.startTime}:00+07:00`,
      endsAt: `${tutorForm.date}T${tutorForm.endTime}:00+07:00`,
      roomId: tutorForm.roomId || null,
      meetUrl: tutorForm.meetUrl.trim() || null,
      coordinatorNotes: tutorForm.coordinatorNotes.trim() || null,
    };
    await api.post<MakeupSession>('/api/v1/makeup-sessions', body);
    toast.add({
      title: `Đã xếp lịch kèm 1-1 cho ${need.studentName}.`,
      color: 'success',
    });
    selectedNeed.value = null;
    tutorForm.coordinatorNotes = '';
    statusFilter.value = 'scheduled';
    makeupsPage.value = 1;
    await refreshAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busyId.value = null;
  }
}

// --- Outcome ----------------------------------------------------------
const outcomeNotes = reactive<Record<string, string>>({});

async function resolveMakeup(makeup: MakeupSession, outcome: 'attended' | 'absent') {
  if (busyId.value) return;
  busyId.value = makeup.id;
  try {
    const body: AttendMakeupSessionRequest = {
      outcome,
      note: outcomeNotes[makeup.id]?.trim() || null,
    };
    await api.put<MakeupSession>(`/api/v1/makeup-sessions/${makeup.id}/attend`, body);
    toast.add({
      title:
        outcome === 'attended'
          ? `Đã xác nhận ${makeup.studentName} học bù; chuyên cần buổi gốc đã đồng bộ.`
          : `${makeup.studentName} không đến buổi bù; học viên trở lại hàng đợi cần xếp bù.`,
      color: 'success',
    });
    delete outcomeNotes[makeup.id];
    await refreshAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busyId.value = null;
  }
}

async function cancelMakeup(makeup: MakeupSession) {
  if (busyId.value) return;
  busyId.value = makeup.id;
  try {
    const body: CancelMakeupSessionRequest = {
      note: outcomeNotes[makeup.id]?.trim() || null,
    };
    await api.put<MakeupSession>(`/api/v1/makeup-sessions/${makeup.id}/cancel`, body);
    toast.add({
      title: `Đã huỷ buổi bù của ${makeup.studentName}; học viên trở lại hàng đợi cần xếp bù.`,
      color: 'success',
    });
    delete outcomeNotes[makeup.id];
    await refreshAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busyId.value = null;
  }
}

watch(needsPage, loadNeeds);
watch(makeupsPage, loadMakeups);
watch(statusFilter, () => {
  makeupsPage.value = 1;
  void loadMakeups();
});
onMounted(() => {
  void refreshAll();
  void loadPickers();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Học bù &amp; dạy bù</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Học viên vắng buổi học tự vào hàng đợi cần xếp bù kèm gợi ý ghép lớp song song cùng khoá
        trong 7 ngày tới còn chỗ. Xếp ghép lớp một chạm hoặc kèm 1-1 với giáo viên/trợ giảng tại
        phòng hoặc qua Meet; xác nhận đã học bù sẽ đồng bộ chuyên cần buổi gốc. Chưa gửi xác nhận
        qua Zalo/SMS — học viên và phụ huynh xem lịch trong ứng dụng.
      </p>
    </div>

    <section class="space-y-3">
      <div class="flex flex-wrap items-center gap-3">
        <h2 class="text-lg font-semibold">Cần xếp học bù</h2>
        <UBadge color="warning" variant="soft">{{ needsTotal }} buổi vắng chưa xếp bù</UBadge>
        <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="needsLoading" @click="loadNeeds">
          Làm mới
        </UButton>
      </div>

      <UAlert
        v-if="needsError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="needsError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadNeeds">Thử lại</UButton>
        </template>
      </UAlert>
      <div v-else-if="needsLoading && needs.length === 0" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-28" />
      </div>
      <UCard v-else-if="needs.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-calendar-check" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Không còn buổi vắng nào chờ xếp bù</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Học viên được điểm danh vắng hoặc vắng có phép sẽ xuất hiện ở đây.
          </p>
        </div>
      </UCard>
      <template v-else>
        <ul class="space-y-3">
          <li v-for="need in needs" :key="need.attendanceId">
            <UCard>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-2">
                    <UBadge color="warning" variant="soft">
                      {{ ATTENDANCE_LABELS[need.attendanceStatus] ?? need.attendanceStatus }}
                    </UBadge>
                    <span class="font-medium">{{ need.studentName }}</span>
                    <span class="text-sm text-neutral-500 dark:text-neutral-400">
                      {{ need.studentEmail }}
                    </span>
                  </div>
                  <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                    {{ need.classCode }} — {{ need.className }} ({{ need.courseCode }}) · buổi
                    {{ formatDateTime(need.originalSessionStartsAt) }}
                    <template v-if="need.originalSessionTopic">
                      · {{ need.originalSessionTopic }}
                    </template>
                  </p>
                </div>
                <UButton
                  size="sm"
                  variant="soft"
                  icon="i-lucide-user-round-check"
                  @click="openTutorForm(need)"
                >
                  Kèm 1-1
                </UButton>
              </div>

              <div v-if="need.suggestions.length > 0" class="mt-3 space-y-2">
                <p class="text-sm font-medium">Gợi ý ghép lớp song song (7 ngày tới)</p>
                <ul class="space-y-2">
                  <li
                    v-for="suggestion in need.suggestions"
                    :key="suggestion.targetSessionId"
                    class="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-neutral-200 px-3 py-2 dark:border-neutral-800"
                  >
                    <div class="min-w-0 text-sm">
                      <span class="font-medium">
                        {{ suggestion.targetClassCode }} — {{ suggestion.targetClassName }}
                      </span>
                      <UBadge v-if="suggestion.sameTopic" color="success" variant="soft" class="ml-2">
                        Cùng chủ đề
                      </UBadge>
                      <p class="text-neutral-500 dark:text-neutral-400">
                        {{ formatDateTime(suggestion.startsAt) }}
                        <template v-if="suggestion.topic">· {{ suggestion.topic }}</template>
                        <template v-if="suggestion.roomCode">
                          · phòng {{ suggestion.roomCode }}
                        </template>
                        <template v-if="suggestion.teacherName">
                          · {{ suggestion.teacherName }}
                        </template>
                        · còn {{ suggestion.availableSeats }}/{{ suggestion.capacity }} chỗ
                      </p>
                    </div>
                    <UButton
                      size="sm"
                      icon="i-lucide-calendar-plus"
                      :loading="busyId === suggestion.targetSessionId"
                      @click="scheduleParallel(need, suggestion)"
                    >
                      Xếp ghép lớp
                    </UButton>
                  </li>
                </ul>
              </div>
              <p v-else class="mt-3 text-sm text-neutral-500 dark:text-neutral-400">
                Chưa có lớp song song cùng khoá còn chỗ trong 7 ngày tới — xếp kèm 1-1 hoặc chờ
                lịch lớp song song mới.
              </p>

              <div
                v-if="selectedNeed?.attendanceId === need.attendanceId"
                class="mt-4 space-y-3 border-t border-neutral-200 pt-4 dark:border-neutral-800"
              >
                <p class="text-sm font-medium">Xếp kèm 1-1 cho {{ need.studentName }}</p>
                <div class="grid gap-3 sm:grid-cols-2">
                  <UFormField label="Giáo viên / trợ giảng kèm">
                    <USelect
                      v-model="tutorForm.instructorId"
                      :items="instructorOptions"
                      placeholder="Chọn người kèm"
                      class="w-full"
                    />
                  </UFormField>
                  <UFormField label="Ngày học bù">
                    <UInput v-model="tutorForm.date" type="date" class="w-full" />
                  </UFormField>
                  <UFormField label="Giờ bắt đầu">
                    <UInput v-model="tutorForm.startTime" type="time" class="w-full" />
                  </UFormField>
                  <UFormField label="Giờ kết thúc">
                    <UInput v-model="tutorForm.endTime" type="time" class="w-full" />
                  </UFormField>
                  <UFormField label="Phòng học (nếu học trực tiếp)">
                    <USelect
                      v-model="tutorForm.roomId"
                      :items="roomOptions"
                      placeholder="Chọn phòng"
                      class="w-full"
                    />
                  </UFormField>
                  <UFormField label="Link Meet/Zoom (nếu học trực tuyến)">
                    <UInput
                      v-model="tutorForm.meetUrl"
                      placeholder="https://meet.google.com/..."
                      class="w-full"
                    />
                  </UFormField>
                </div>
                <UFormField label="Ghi chú điều phối" hint="Tối đa 1000 ký tự">
                  <UTextarea v-model="tutorForm.coordinatorNotes" class="w-full" :rows="2" />
                </UFormField>
                <UButton
                  icon="i-lucide-calendar-plus"
                  :loading="busyId === need.attendanceId"
                  @click="submitTutor"
                >
                  Xếp lịch kèm 1-1
                </UButton>
              </div>
            </UCard>
          </li>
        </ul>
        <div class="flex justify-end">
          <UPagination v-model:page="needsPage" :total="needsTotal" :items-per-page="perPage" />
        </div>
      </template>
    </section>

    <section class="space-y-3">
      <div class="flex flex-wrap items-end gap-3">
        <h2 class="text-lg font-semibold">Lịch học bù</h2>
        <UFormField label="Trạng thái">
          <USelect
            v-model="statusFilter"
            :items="[
              { label: 'Đã xếp lịch', value: 'scheduled' },
              { label: 'Đã học bù', value: 'attended' },
              { label: 'Không đến', value: 'absent' },
              { label: 'Đã huỷ', value: 'cancelled' },
              { label: 'Tất cả', value: 'all' },
            ]"
            class="w-44"
          />
        </UFormField>
        <UButton
          icon="i-lucide-refresh-cw"
          variant="soft"
          :loading="makeupsLoading"
          @click="loadMakeups"
        >
          Làm mới
        </UButton>
        <UBadge color="neutral" variant="soft">{{ makeupsTotal }} buổi bù</UBadge>
      </div>

      <UAlert
        v-if="makeupsError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="makeupsError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadMakeups">Thử lại</UButton>
        </template>
      </UAlert>
      <div v-else-if="makeupsLoading && makeups.length === 0" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-24" />
      </div>
      <UCard v-else-if="makeups.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-calendar-clock" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Không có buổi bù nào theo bộ lọc này</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Buổi bù mới xếp từ hàng đợi phía trên sẽ xuất hiện ở đây.
          </p>
        </div>
      </UCard>
      <template v-else>
        <ul class="space-y-3">
          <li v-for="makeup in makeups" :key="makeup.id">
            <UCard>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-2">
                    <UBadge color="info" variant="soft">
                      {{ TYPE_LABELS[makeup.makeupType] ?? makeup.makeupType }}
                    </UBadge>
                    <UBadge :color="STATUS_COLORS[makeup.status] ?? 'neutral'" variant="soft">
                      {{ STATUS_LABELS[makeup.status] ?? makeup.status }}
                    </UBadge>
                    <span class="font-medium">{{ makeup.studentName }}</span>
                  </div>
                  <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                    Vắng buổi {{ makeup.originalClassCode }} —
                    {{ makeup.originalClassName }} ngày
                    {{ formatDateTime(makeup.originalSessionStartsAt) }}
                    <template v-if="makeup.originalAttendanceStatus">
                      · chuyên cần buổi gốc:
                      {{
                        ATTENDANCE_LABELS[makeup.originalAttendanceStatus] ??
                        makeup.originalAttendanceStatus
                      }}
                    </template>
                  </p>
                  <p class="mt-1 text-sm">
                    Học bù {{ formatDateTime(makeup.startsAt) }} –
                    {{ formatDateTime(makeup.endsAt) }}
                    <template v-if="makeup.makeupType === 'parallel_class'">
                      · ghép lớp {{ makeup.targetClassCode }} — {{ makeup.targetClassName }}
                    </template>
                    <template v-else-if="makeup.instructorName">
                      · kèm bởi {{ makeup.instructorName }}
                    </template>
                    <template v-if="makeup.roomCode">· phòng {{ makeup.roomCode }}</template>
                    <template v-if="makeup.meetUrl">
                      ·
                      <a
                        :href="makeup.meetUrl"
                        target="_blank"
                        rel="noopener noreferrer"
                        class="text-primary underline"
                      >
                        Link học trực tuyến
                      </a>
                    </template>
                  </p>
                  <p v-if="makeup.coordinatorNotes" class="mt-1 text-sm">
                    <span class="font-medium">Ghi chú:</span> {{ makeup.coordinatorNotes }}
                  </p>
                  <p v-if="makeup.outcomeNote" class="mt-1 text-sm">
                    <span class="font-medium">Ghi chú kết quả:</span> {{ makeup.outcomeNote }}
                    <template v-if="makeup.resolvedByName">
                      ({{ makeup.resolvedByName }})
                    </template>
                  </p>
                </div>
                <div v-if="makeup.status === 'scheduled'" class="flex w-full flex-col gap-2 sm:w-64">
                  <UInput
                    v-model="outcomeNotes[makeup.id]"
                    placeholder="Ghi chú kết quả (tuỳ chọn)"
                    class="w-full"
                  />
                  <div class="flex flex-wrap gap-2">
                    <UButton
                      size="sm"
                      icon="i-lucide-check"
                      :loading="busyId === makeup.id"
                      @click="resolveMakeup(makeup, 'attended')"
                    >
                      Đã học bù
                    </UButton>
                    <UButton
                      size="sm"
                      color="warning"
                      variant="soft"
                      icon="i-lucide-user-x"
                      :loading="busyId === makeup.id"
                      @click="resolveMakeup(makeup, 'absent')"
                    >
                      Không đến
                    </UButton>
                    <UButton
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-x"
                      :loading="busyId === makeup.id"
                      @click="cancelMakeup(makeup)"
                    >
                      Huỷ lịch
                    </UButton>
                  </div>
                </div>
              </div>
            </UCard>
          </li>
        </ul>
        <div class="flex justify-end">
          <UPagination
            v-model:page="makeupsPage"
            :total="makeupsTotal"
            :items-per-page="perPage"
          />
        </div>
      </template>
    </section>
  </div>
</template>
