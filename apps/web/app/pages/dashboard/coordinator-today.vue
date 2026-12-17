<script setup lang="ts">
import type { Campus, CoordinatorShift, CoordinatorTodayBoard } from '@lms/api-client';

// Coordinator today board (phase 5, issue #9, FR-COORD-SHIFT-01/02;
// the requirements name the screen /coordinator/today, it lives
// under the dashboard routing like every other staff screen).
// Managers and coordinators watch every shift of the center for
// the day; a red row means the teacher still has not checked in
// past the watchdog threshold and needs a call now. Broadcast,
// substitute dispatch and care actions are later slices; this
// screen only watches. The backend scope check is the final gate.
const api = useApi();

const board = ref<CoordinatorTodayBoard | null>(null);
const loading = ref(true);
const loadError = ref<string | null>(null);
const campusFilter = ref('');
const statusFilter = ref('');
const dateFilter = ref('');

const campuses = ref<Campus[]>([]);
const campusOptions = computed(() => [
  { label: 'Tất cả cơ sở', value: '' },
  ...campuses.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
]);

const BOARD_LABELS: Record<string, string> = {
  upcoming: 'Sắp diễn ra',
  in_progress: 'Đang học',
  ended: 'Đã kết thúc',
  cancelled: 'Đã huỷ',
};
function boardLabel(status: string): string {
  return BOARD_LABELS[status] ?? status;
}
function boardColor(status: string): 'success' | 'neutral' | 'warning' | 'error' | 'info' {
  if (status === 'in_progress') return 'success';
  if (status === 'upcoming') return 'info';
  if (status === 'cancelled') return 'error';
  return 'neutral';
}
const STATUS_OPTIONS = [
  { label: 'Tất cả trạng thái', value: '' },
  { label: 'Chỉ ca cờ đỏ (GV chưa check-in)', value: 'watchdog' },
  ...Object.entries(BOARD_LABELS).map(([value, label]) => ({ label, value })),
];

function formatTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

/** Morning/afternoon/evening band of the shift start, board timezone. */
function shiftBand(shift: CoordinatorShift): string {
  const hour = Number(
    new Intl.DateTimeFormat('en-GB', {
      hour: '2-digit',
      hour12: false,
      timeZone: 'Asia/Ho_Chi_Minh',
    }).format(new Date(shift.startsAt)),
  );
  if (hour < 12) return 'Sáng';
  if (hour < 18) return 'Chiều';
  return 'Tối';
}

function checkInLabel(shift: CoordinatorShift): string {
  if (!shift.teacherId) return 'Chưa phân công GV';
  if (!shift.teacherCheckedIn) {
    return shift.minutesSinceStart < 0
      ? 'Chưa check-in'
      : `Chưa check-in · đã qua giờ ${shift.minutesSinceStart} phút`;
  }
  const at = shift.teacherCheckInAt ? formatTime(shift.teacherCheckInAt) : '';
  return shift.teacherCheckInStatus === 'late'
    ? `Đã check-in ${at} · muộn ${shift.teacherLateMinutes ?? 0} phút`
    : `Đã check-in ${at} · đúng giờ`;
}

async function loadCampuses() {
  try {
    const result = await api.getPage<Campus>('/api/v1/campuses?page=1&perPage=100');
    campuses.value = result.items;
  } catch {
    // The board still works without the campus picker.
    campuses.value = [];
  }
}

async function loadBoard() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams();
    if (dateFilter.value) params.set('date', dateFilter.value);
    if (campusFilter.value) params.set('campusId', campusFilter.value);
    if (statusFilter.value) params.set('status', statusFilter.value);
    const query = params.toString();
    board.value = await api.get<CoordinatorTodayBoard>(
      `/api/v1/coordinator/shifts/today${query ? `?${query}` : ''}`,
    );
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

watch([campusFilter, statusFilter, dateFilter], loadBoard);

// The watchdog only helps while the board is fresh: reload every
// minute while the screen is open.
let refreshTimer: ReturnType<typeof setInterval> | null = null;
onMounted(async () => {
  await Promise.all([loadCampuses(), loadBoard()]);
  refreshTimer = setInterval(loadBoard, 60_000);
});
onBeforeUnmount(() => {
  if (refreshTimer) clearInterval(refreshTimer);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Ca học hôm nay</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Toàn bộ ca dạy của trung tâm trong ngày, tự làm mới mỗi phút. Ca tô đỏ là giáo viên chưa
        check-in quá {{ board?.watchdogThresholdMinutes ?? 10 }} phút sau giờ bắt đầu — cần liên
        hệ kiểm tra ngay.
      </p>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadBoard">Thử lại</UButton>
      </template>
    </UAlert>

    <UAlert
      v-if="board && board.summary.watchdogAlerts > 0"
      color="error"
      variant="soft"
      icon="i-lucide-alarm-clock"
      :title="`${board.summary.watchdogAlerts} ca giáo viên chưa check-in quá ${board.watchdogThresholdMinutes} phút`"
      description="Kiểm tra các ca tô đỏ bên dưới và liên hệ giáo viên ngay."
    />

    <!-- Summary -->
    <div v-if="board" class="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-6">
      <UCard>
        <div class="text-2xl font-semibold">{{ board.summary.total }}</div>
        <div class="text-sm text-neutral-500 dark:text-neutral-400">Tổng ca {{ board.date }}</div>
      </UCard>
      <UCard>
        <div class="text-2xl font-semibold">{{ board.summary.upcoming }}</div>
        <div class="text-sm text-neutral-500 dark:text-neutral-400">Sắp diễn ra</div>
      </UCard>
      <UCard>
        <div class="text-2xl font-semibold">{{ board.summary.inProgress }}</div>
        <div class="text-sm text-neutral-500 dark:text-neutral-400">Đang học</div>
      </UCard>
      <UCard>
        <div class="text-2xl font-semibold">{{ board.summary.ended }}</div>
        <div class="text-sm text-neutral-500 dark:text-neutral-400">Đã kết thúc</div>
      </UCard>
      <UCard>
        <div class="text-2xl font-semibold">{{ board.summary.cancelled }}</div>
        <div class="text-sm text-neutral-500 dark:text-neutral-400">Đã huỷ</div>
      </UCard>
      <UCard>
        <div class="text-2xl font-semibold text-error-600 dark:text-error-400">
          {{ board.summary.watchdogAlerts }}
        </div>
        <div class="text-sm text-neutral-500 dark:text-neutral-400">Cờ đỏ check-in</div>
      </UCard>
    </div>

    <!-- Filters -->
    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Ngày">
        <UInput v-model="dateFilter" type="date" class="w-44" />
      </UFormField>
      <UFormField label="Cơ sở">
        <USelect v-model="campusFilter" :items="campusOptions" class="w-64" />
      </UFormField>
      <UFormField label="Trạng thái">
        <USelect v-model="statusFilter" :items="STATUS_OPTIONS" class="w-72" />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadBoard">
        Làm mới
      </UButton>
    </div>

    <!-- Board -->
    <div v-if="loading && !board" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UCard v-else-if="board && board.shifts.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-calendar-days" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có ca học nào khớp bộ lọc</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Ca học của ngày sẽ hiện ở đây theo thứ tự giờ bắt đầu.
        </p>
      </div>
    </UCard>
    <UCard v-else-if="board" :ui="{ body: 'p-0 sm:p-0' }">
      <div class="overflow-x-auto">
        <table class="w-full text-left text-sm">
          <thead class="border-b border-neutral-200 dark:border-neutral-800">
            <tr>
              <th class="px-4 py-3 font-medium">Giờ học</th>
              <th class="px-4 py-3 font-medium">Lớp học</th>
              <th class="px-4 py-3 font-medium">Cơ sở · Phòng</th>
              <th class="px-4 py-3 font-medium">Giáo viên · Check-in</th>
              <th class="px-4 py-3 font-medium">Sĩ số đã điểm danh</th>
              <th class="px-4 py-3 font-medium">Trạng thái</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="shift in board.shifts"
              :key="shift.sessionId"
              class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
              :class="shift.watchdogAlert ? 'bg-error-50 dark:bg-error-950/40' : ''"
            >
              <td class="px-4 py-3 whitespace-nowrap">
                <div class="font-medium">
                  {{ formatTime(shift.startsAt) }} – {{ formatTime(shift.endsAt) }}
                </div>
                <div class="text-neutral-500 dark:text-neutral-400">Ca {{ shiftBand(shift) }}</div>
              </td>
              <td class="px-4 py-3">
                <div class="font-medium">{{ shift.classCode }} — {{ shift.className }}</div>
                <div class="text-neutral-500 dark:text-neutral-400">
                  {{ shift.courseName }}<span v-if="shift.topic"> · {{ shift.topic }}</span>
                </div>
              </td>
              <td class="px-4 py-3">
                <div>{{ shift.campusName }}</div>
                <div class="text-neutral-500 dark:text-neutral-400">
                  {{ shift.roomName ? `${shift.roomCode} — ${shift.roomName}` : 'Học trực tuyến' }}
                </div>
              </td>
              <td class="px-4 py-3">
                <div :class="shift.watchdogAlert ? 'font-semibold text-error-600 dark:text-error-400' : ''">
                  {{ shift.teacherName ?? 'Chưa phân công' }}
                </div>
                <div class="text-neutral-500 dark:text-neutral-400">
                  {{ checkInLabel(shift) }}
                  <span v-if="shift.assistantName">
                    · TA {{ shift.assistantName }}
                    {{ shift.assistantCheckedIn ? '(đã check-in)' : '(chưa check-in)' }}
                  </span>
                </div>
                <UBadge v-if="shift.watchdogAlert" color="error" variant="soft" class="mt-1">
                  Cờ đỏ: GV chưa check-in
                </UBadge>
              </td>
              <td class="px-4 py-3 whitespace-nowrap">
                Có mặt {{ shift.presentCount }} · Muộn {{ shift.lateCount }} · Vắng
                {{ shift.absentCount }} · Có phép {{ shift.excusedCount }}
              </td>
              <td class="px-4 py-3">
                <UBadge :color="boardColor(shift.boardStatus)" variant="soft">
                  {{ boardLabel(shift.boardStatus) }}
                </UBadge>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <p v-if="board.truncated" class="px-4 py-3 text-sm text-warning-600 dark:text-warning-400">
        Ngày này có nhiều ca hơn giới hạn hiển thị của bảng; hãy lọc theo cơ sở để xem đủ.
      </p>
    </UCard>
  </div>
</template>
