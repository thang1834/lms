<script setup lang="ts">
import type {
  BroadcastKind,
  Campus,
  ClassBroadcast,
  CoordinatorShift,
  CoordinatorTodayBoard,
} from '@lms/api-client';

// Coordinator today board (phase 5, issue #9, FR-COORD-SHIFT-01/02;
// the requirements name the screen /coordinator/today, it lives
// under the dashboard routing like every other staff screen).
// Managers and coordinators watch every shift of the center for
// the day; a red row means the teacher still has not checked in
// past the watchdog threshold and needs a call now. Each shift
// also carries the one-click urgent broadcast (FR-COORD-SHIFT-03):
// the panel snapshots recipients server-side (active students,
// linked parents, effective teacher/assistant) into their in-app
// inbox; Zalo/SMS/push delivery waits for the phase-9 channel.
// Substitute dispatch and care actions are later slices. The
// backend scope check is the final gate.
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


// --- Urgent class broadcast (FR-COORD-SHIFT-03) ---
const toast = useToast();
const broadcastShift = ref<CoordinatorShift | null>(null);
const broadcastKind = ref<BroadcastKind>('general');
const broadcastTitle = ref('');
const broadcastMessage = ref('');
const broadcastSending = ref(false);
const broadcastError = ref<string | null>(null);
const broadcastHistory = ref<ClassBroadcast[]>([]);
const broadcastHistoryLoading = ref(false);

const BROADCAST_KIND_OPTIONS: { label: string; value: BroadcastKind }[] = [
  { label: 'Đổi phòng học', value: 'room_change' },
  { label: 'Đổi link học trực tuyến', value: 'online_link' },
  { label: 'Giáo viên đến muộn', value: 'teacher_late' },
  { label: 'Đổi lịch học', value: 'schedule_change' },
  { label: 'Thông báo chung', value: 'general' },
];
const BROADCAST_KIND_LABELS: Record<string, string> = Object.fromEntries(
  BROADCAST_KIND_OPTIONS.map((option) => [option.value, option.label]),
);
function broadcastKindLabel(kind: string): string {
  return BROADCAST_KIND_LABELS[kind] ?? kind;
}

const broadcastValid = computed(
  () =>
    broadcastTitle.value.trim().length >= 1 &&
    broadcastTitle.value.trim().length <= 160 &&
    broadcastMessage.value.trim().length >= 1 &&
    broadcastMessage.value.trim().length <= 2000,
);

async function loadBroadcastHistory(sessionId: string) {
  broadcastHistoryLoading.value = true;
  try {
    const result = await api.getPage<ClassBroadcast>(
      `/api/v1/coordinator/sessions/${sessionId}/broadcasts?page=1&perPage=20`,
    );
    broadcastHistory.value = result.items;
  } catch (error) {
    broadcastError.value = errorMessage(error);
    broadcastHistory.value = [];
  } finally {
    broadcastHistoryLoading.value = false;
  }
}

function openBroadcast(shift: CoordinatorShift) {
  broadcastShift.value = shift;
  broadcastKind.value = shift.watchdogAlert ? 'teacher_late' : 'general';
  broadcastTitle.value = '';
  broadcastMessage.value = '';
  broadcastError.value = null;
  broadcastHistory.value = [];
  void loadBroadcastHistory(shift.sessionId);
}

function closeBroadcast() {
  broadcastShift.value = null;
}

async function sendBroadcast() {
  if (!broadcastShift.value || !broadcastValid.value) return;
  broadcastSending.value = true;
  broadcastError.value = null;
  try {
    const sent = await api.post<ClassBroadcast>(
      `/api/v1/coordinator/sessions/${broadcastShift.value.sessionId}/broadcast`,
      {
        kind: broadcastKind.value,
        title: broadcastTitle.value.trim(),
        message: broadcastMessage.value.trim(),
      },
    );
    toast.add({
      title: `Đã phát thông báo tới ${sent.recipientCount} người nhận trong ứng dụng.`,
      description:
        sent.recipientCount === 0
          ? 'Lớp chưa có học viên đang ghi danh/phụ huynh liên kết/GV hiệu lực nên chưa ai nhận được.'
          : 'Học viên, phụ huynh liên kết và GV/TA đọc trong hộp thư thông báo lớp.',
      color: sent.recipientCount === 0 ? 'warning' : 'success',
    });
    broadcastTitle.value = '';
    broadcastMessage.value = '';
    await loadBroadcastHistory(broadcastShift.value.sessionId);
  } catch (error) {
    broadcastError.value = errorMessage(error);
  } finally {
    broadcastSending.value = false;
  }
}

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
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


    <!-- Urgent broadcast panel for the selected shift -->
    <UCard v-if="broadcastShift">
      <template #header>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 class="font-semibold">
              Phát thông báo khẩn — {{ broadcastShift.classCode }}
              {{ broadcastShift.className }}
            </h2>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Ca {{ formatTime(broadcastShift.startsAt) }} –
              {{ formatTime(broadcastShift.endsAt) }} · gửi tới học viên đang ghi danh, phụ
              huynh đã liên kết và giáo viên/trợ giảng của buổi, đọc trong ứng dụng (chưa gửi
              Zalo/SMS).
            </p>
          </div>
          <UButton size="sm" variant="ghost" icon="i-lucide-x" @click="closeBroadcast">
            Đóng
          </UButton>
        </div>
      </template>

      <UAlert
        v-if="broadcastError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="broadcastError"
        class="mb-4"
      />

      <div class="grid gap-4 md:grid-cols-[14rem_1fr]">
        <UFormField label="Loại thông báo">
          <USelect v-model="broadcastKind" :items="BROADCAST_KIND_OPTIONS" class="w-full" />
        </UFormField>
        <UFormField label="Tiêu đề" :hint="`${broadcastTitle.trim().length}/160`">
          <UInput
            v-model="broadcastTitle"
            class="w-full"
            placeholder="Ví dụ: Lớp chuyển sang phòng 302"
          />
        </UFormField>
      </div>
      <UFormField
        label="Nội dung"
        :hint="`${broadcastMessage.trim().length}/2000`"
        class="mt-4"
      >
        <UTextarea
          v-model="broadcastMessage"
          class="w-full"
          :rows="3"
          placeholder="Nội dung cần cả lớp biết ngay…"
        />
      </UFormField>
      <div class="mt-4 flex justify-end">
        <UButton
          icon="i-lucide-megaphone"
          :loading="broadcastSending"
          :disabled="!broadcastValid"
          @click="sendBroadcast"
        >
          Gửi ngay tới cả lớp
        </UButton>
      </div>

      <div class="mt-6 border-t border-neutral-200 pt-4 dark:border-neutral-800">
        <h3 class="font-medium">Thông báo đã phát cho buổi này</h3>
        <div v-if="broadcastHistoryLoading" class="mt-3 space-y-2" aria-busy="true">
          <USkeleton v-for="index in 2" :key="index" class="h-12" />
        </div>
        <p
          v-else-if="broadcastHistory.length === 0"
          class="mt-2 text-sm text-neutral-500 dark:text-neutral-400"
        >
          Chưa phát thông báo nào cho buổi học này.
        </p>
        <ul v-else class="mt-3 space-y-3">
          <li
            v-for="item in broadcastHistory"
            :key="item.id"
            class="rounded-lg bg-neutral-50 p-3 dark:bg-neutral-900"
          >
            <div class="flex flex-wrap items-center gap-2">
              <UBadge color="warning" variant="soft">{{ broadcastKindLabel(item.kind) }}</UBadge>
              <span class="font-medium">{{ item.title }}</span>
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ formatDateTime(item.createdAt) }} · {{ item.senderName }} · đã đọc
                {{ item.readCount }}/{{ item.recipientCount }}
              </span>
            </div>
            <p class="mt-1 text-sm whitespace-pre-line">{{ item.message }}</p>
          </li>
        </ul>
      </div>
    </UCard>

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
              <th class="px-4 py-3 font-medium">Thông báo khẩn</th>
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
              <td class="px-4 py-3">
                <UButton
                  size="sm"
                  variant="soft"
                  color="warning"
                  icon="i-lucide-megaphone"
                  :disabled="shift.sessionStatus === 'cancelled'"
                  @click="openBroadcast(shift)"
                >
                  Phát thông báo
                </UButton>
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
