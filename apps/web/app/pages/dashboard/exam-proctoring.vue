<script setup lang="ts">
import type {
  ProctoredAttempt,
  ProctoringReassignment,
  ProctoringSummary,
  Quiz,
} from '@lms/api-client';

// Real-time exam proctoring board (feature 93, issue
// #165): live attempts by class/quiz with integrity-event
// alerts, refreshed by polling (no extra WebSocket channel
// for this slice), plus pause/resume/reassign/force-submit
// actions. Every action is audit-logged server-side;
// reassign and force-submit require a reason.
const api = useApi();
const toast = useToast();

const summary = ref<ProctoringSummary | null>(null);
const attempts = ref<ProctoredAttempt[]>([]);
const quizzes = ref<Quiz[]>([]);
const loading = ref(true);
const refreshing = ref(false);
const lastUpdatedAt = ref<Date | null>(null);
const autoRefresh = ref(true);

const stateFilter = ref('live');
const quizFilter = ref('all');
const classFilter = ref('all');
const search = ref('');
const alertOnly = ref(false);
const page = ref(1);
const perPage = ref('20');
const total = ref(0);

// Seconds since the board data was loaded, so remaining
// time counts down locally between polls. Paused attempts
// stay frozen, exactly like the server deadline.
const loadedAtMs = ref(Date.now());
const nowMs = ref(Date.now());

type ProctorActionKind = 'pause' | 'resume' | 'reassign' | 'force-submit';
const pendingAction = ref<{ attempt: ProctoredAttempt; kind: ProctorActionKind } | null>(
  null,
);
const actionReason = ref('');
const actionLoading = ref(false);

const stateOptions = [
  { label: 'Đang thi (gồm tạm dừng)', value: 'live' },
  { label: 'Đang làm bài', value: 'running' },
  { label: 'Đang tạm dừng', value: 'paused' },
  { label: 'Đã nộp', value: 'submitted' },
  { label: 'Hết giờ', value: 'expired' },
  { label: 'Đã huỷ cấp lượt mới', value: 'voided' },
  { label: 'Tất cả', value: 'all' },
];

const perPageOptions = [
  { label: '20 dòng', value: '20' },
  { label: '30 dòng', value: '30' },
  { label: '50 dòng', value: '50' },
  { label: '100 dòng', value: '100' },
];

const actionLabels: Record<ProctorActionKind, string> = {
  pause: 'Tạm dừng lượt thi',
  resume: 'Cho làm tiếp',
  reassign: 'Huỷ lượt và cấp lượt mới',
  'force-submit': 'Buộc nộp bài',
};

const eventLabels: Record<string, string> = {
  tab_hidden: 'Chuyển tab',
  window_blur: 'Rời cửa sổ',
  fullscreen_exit: 'Thoát toàn màn hình',
  copy_attempt: 'Sao chép',
  paste_attempt: 'Dán',
  late_submission: 'Nộp muộn trong ân hạn',
  late_submission_rejected: 'Nộp sau ân hạn',
};

const quizKindLabels: Record<string, string> = {
  quick: 'Luyện nhanh',
  midterm: 'Giữa kỳ',
  final_module: 'Cuối kỳ',
};

const quizOptions = computed(() => [
  { label: 'Mọi đề thi', value: 'all' },
  ...quizzes.value.map((quiz) => ({
    label: `${quiz.title} · ${quiz.classCode} · ${quiz.subjectName}`,
    value: quiz.id,
  })),
]);

const classOptions = computed(() => {
  const byId = new Map<string, string>();
  for (const quiz of quizzes.value) {
    byId.set(quiz.classId, `${quiz.classCode} · ${quiz.className}`);
  }
  return [
    { label: 'Mọi lớp', value: 'all' },
    ...[...byId.entries()].map(([value, label]) => ({ label, value })),
  ];
});

const totalPages = computed(() =>
  Math.max(1, Math.ceil(total.value / Number(perPage.value))),
);

const reasonRequired = computed(
  () =>
    pendingAction.value?.kind === 'reassign' ||
    pendingAction.value?.kind === 'force-submit',
);

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

function formatDateTime(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

function remainingSeconds(attempt: ProctoredAttempt): number {
  if (attempt.status !== 'in_progress' || attempt.isPaused) {
    return attempt.remainingSeconds;
  }
  const elapsed = Math.floor((nowMs.value - loadedAtMs.value) / 1000);
  return attempt.remainingSeconds - elapsed;
}

function formatRemaining(attempt: ProctoredAttempt): string {
  const seconds = remainingSeconds(attempt);
  const sign = seconds < 0 ? '-' : '';
  const absolute = Math.abs(seconds);
  const minutes = Math.floor(absolute / 60);
  const rest = absolute % 60;
  return `${sign}${minutes}:${String(rest).padStart(2, '0')}`;
}

function statusBadge(attempt: ProctoredAttempt): {
  label: string;
  color: 'success' | 'warning' | 'neutral' | 'error' | 'info';
} {
  if (attempt.status === 'in_progress' && attempt.isPaused) {
    return { label: 'Đang tạm dừng', color: 'warning' };
  }
  if (attempt.status === 'in_progress') return { label: 'Đang thi', color: 'success' };
  if (attempt.status === 'submitted') {
    return {
      label: attempt.forceSubmitReason ? 'Đã buộc nộp' : 'Đã nộp',
      color: 'info',
    };
  }
  if (attempt.status === 'voided') return { label: 'Đã huỷ cấp lượt mới', color: 'error' };
  return { label: 'Hết giờ', color: 'neutral' };
}

function alertColor(attempt: ProctoredAttempt): 'error' | 'warning' | 'neutral' {
  if (attempt.alertLevel === 'alert') return 'error';
  if (attempt.alertLevel === 'watch') return 'warning';
  return 'neutral';
}

async function loadBoard() {
  const params = new URLSearchParams({
    page: String(page.value),
    perPage: perPage.value,
    state: stateFilter.value,
  });
  if (quizFilter.value !== 'all') params.set('quizId', quizFilter.value);
  if (classFilter.value !== 'all') params.set('classId', classFilter.value);
  if (search.value.trim()) params.set('q', search.value.trim());
  if (alertOnly.value) params.set('alertOnly', 'true');
  const result = await api.getPage<ProctoredAttempt>(
    `/api/v1/exam-proctoring/board?${params.toString()}`,
  );
  attempts.value = result.items;
  total.value = result.meta?.total ?? result.items.length;
  loadedAtMs.value = Date.now();
  nowMs.value = loadedAtMs.value;
}

async function loadSummary() {
  const params = new URLSearchParams();
  if (quizFilter.value !== 'all') params.set('quizId', quizFilter.value);
  if (classFilter.value !== 'all') params.set('classId', classFilter.value);
  const suffix = params.toString() ? `?${params.toString()}` : '';
  summary.value = await api.get<ProctoringSummary>(
    `/api/v1/exam-proctoring/summary${suffix}`,
  );
}

async function refresh() {
  refreshing.value = true;
  try {
    await Promise.all([loadSummary(), loadBoard()]);
    lastUpdatedAt.value = new Date();
  } catch (error) {
    notifyError(error);
  } finally {
    refreshing.value = false;
    loading.value = false;
  }
}

async function applyFilters() {
  page.value = 1;
  await refresh();
}

async function changePage(next: number) {
  page.value = Math.min(Math.max(1, next), totalPages.value);
  try {
    await loadBoard();
  } catch (error) {
    notifyError(error);
  }
}

function openAction(attempt: ProctoredAttempt, kind: ProctorActionKind) {
  pendingAction.value = { attempt, kind };
  actionReason.value = '';
}

async function confirmAction() {
  if (!pendingAction.value) return;
  const { attempt, kind } = pendingAction.value;
  const reason = actionReason.value.trim();
  if (reasonRequired.value && !reason) {
    toast.add({ title: 'Nhập lý do trước khi xác nhận thao tác này.', color: 'error' });
    return;
  }
  actionLoading.value = true;
  try {
    const body = { reason: reason || null };
    if (kind === 'reassign') {
      const result = await api.post<ProctoringReassignment>(
        `/api/v1/exam-proctoring/attempts/${attempt.id}/reassign`,
        body,
      );
      toast.add({
        title: `Đã huỷ lượt của ${attempt.studentName} và cấp lượt mới (còn ${result.remainingAttempts}/${result.maxAttempts} lượt). Học viên bắt đầu lượt mới khi bài còn mở.`,
        color: 'success',
      });
    } else {
      await api.post<ProctoredAttempt>(
        `/api/v1/exam-proctoring/attempts/${attempt.id}/${kind}`,
        body,
      );
      toast.add({
        title: `${actionLabels[kind]}: ${attempt.studentName} — đã ghi kiểm toán.`,
        color: 'success',
      });
    }
    pendingAction.value = null;
    actionReason.value = '';
    await refresh();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

let pollTimer: ReturnType<typeof setInterval> | null = null;
let tickTimer: ReturnType<typeof setInterval> | null = null;

onMounted(async () => {
  try {
    const quizPage = await api.getPage<Quiz>('/api/v1/quizzes?page=1&perPage=100');
    quizzes.value = quizPage.items;
  } catch {
    // Filter options are best-effort; the board itself is
    // loaded below and reports its own errors.
  }
  await refresh();
  // Polling refresh for the live board; the countdown
  // between polls is local (paused attempts stay frozen).
  pollTimer = setInterval(() => {
    if (autoRefresh.value && !document.hidden && !actionLoading.value) {
      void refresh();
    }
  }, 10_000);
  tickTimer = setInterval(() => {
    nowMs.value = Date.now();
  }, 1_000);
});

onBeforeUnmount(() => {
  if (pollTimer) clearInterval(pollTimer);
  if (tickTimer) clearInterval(tickTimer);
});
</script>

<template>
  <div class="space-y-6">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h1 class="text-2xl font-semibold tracking-tight">Giám sát phòng thi</h1>
        <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
          Lượt thi đang diễn ra theo lớp/đề, cảnh báo sự kiện toàn vẹn và thao tác
          tạm dừng, cho làm tiếp, huỷ cấp lượt mới, buộc nộp kèm lý do. Bảng tự làm
          mới mỗi 10 giây; mọi thao tác đều ghi kiểm toán. Thời gian tạm dừng không
          tính vào thời gian làm bài.
        </p>
      </div>
      <div class="flex items-center gap-3">
        <label class="flex items-center gap-2 text-sm">
          <USwitch v-model="autoRefresh" />
          Tự làm mới
        </label>
        <UButton
          color="neutral"
          variant="soft"
          icon="i-lucide-refresh-cw"
          :loading="refreshing"
          @click="refresh"
        >
          Làm mới
        </UButton>
      </div>
    </div>

    <p v-if="loading" class="text-sm text-neutral-500">Đang tải bảng giám sát…</p>

    <template v-else>
      <div v-if="summary" class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Đang thi</p>
          <p class="mt-1 text-2xl font-semibold">{{ summary.liveAttemptCount }}</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{ summary.runningAttemptCount }} đang làm · {{ summary.pausedAttemptCount }}
            tạm dừng · {{ summary.quizCount }} đề · {{ summary.classCount }} lớp
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Cảnh báo toàn vẹn</p>
          <p class="mt-1 text-2xl font-semibold">{{ summary.alertAttemptCount }}</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            lượt có sự kiện · {{ summary.integrityEventCount }} sự kiện ·
            {{ summary.recentIntegrityEventCount }} trong 15 phút gần nhất
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Đã nộp 24 giờ qua</p>
          <p class="mt-1 text-2xl font-semibold">{{ summary.submittedLast24hCount }}</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            trong phạm vi giám sát của bạn
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Cập nhật lúc</p>
          <p class="mt-1 text-lg font-semibold">
            {{ lastUpdatedAt ? formatDateTime(lastUpdatedAt.toISOString()) : '—' }}
          </p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{ autoRefresh ? 'Tự làm mới mỗi 10 giây' : 'Đang tắt tự làm mới' }}
          </p>
        </UCard>
      </div>

      <UCard v-if="summary && summary.groups.length">
        <template #header>
          <h2 class="font-semibold">Phòng thi đang diễn ra theo đề/lớp</h2>
        </template>
        <div class="flex flex-wrap gap-2">
          <UBadge
            v-for="group in summary.groups"
            :key="group.quizId"
            :color="group.alertAttemptCount > 0 ? 'warning' : 'neutral'"
            variant="soft"
          >
            {{ group.quizTitle }} · {{ group.classCode }}:
            {{ group.liveAttemptCount }} đang thi
            <template v-if="group.pausedAttemptCount">
              · {{ group.pausedAttemptCount }} tạm dừng
            </template>
            <template v-if="group.alertAttemptCount">
              · {{ group.alertAttemptCount }} cảnh báo
            </template>
          </UBadge>
        </div>
      </UCard>

      <UCard>
        <template #header>
          <div class="flex flex-wrap items-center gap-2">
            <USelect v-model="stateFilter" :items="stateOptions" class="w-52" />
            <USelect v-model="quizFilter" :items="quizOptions" class="min-w-56 flex-1" />
            <USelect v-model="classFilter" :items="classOptions" class="w-52" />
            <UInput
              v-model="search"
              placeholder="Tìm theo tên học viên"
              class="w-52"
              @keyup.enter="applyFilters"
            />
            <label class="flex items-center gap-2 text-sm">
              <USwitch v-model="alertOnly" />
              Chỉ lượt có cảnh báo
            </label>
            <USelect v-model="perPage" :items="perPageOptions" class="w-28" />
            <UButton @click="applyFilters">Lọc</UButton>
          </div>
        </template>

        <p v-if="attempts.length === 0" class="text-sm text-neutral-500">
          Không có lượt thi nào khớp bộ lọc.
        </p>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Học viên</th>
                <th class="px-4 py-3 font-medium">Đề / lớp</th>
                <th class="px-4 py-3 font-medium">Trạng thái</th>
                <th class="px-4 py-3 font-medium">Thời gian còn lại</th>
                <th class="px-4 py-3 font-medium">Cảnh báo toàn vẹn</th>
                <th class="px-4 py-3 font-medium">Thao tác giám thị</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="attempt in attempts"
                :key="attempt.id"
                class="border-b border-neutral-100 align-top dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <p class="font-medium">{{ attempt.studentName }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    Lượt {{ attempt.attemptNumber }} · bắt đầu
                    {{ formatDateTime(attempt.startedAt) }}
                  </p>
                  <p
                    v-if="attempt.score !== null"
                    class="text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    Điểm {{ attempt.score }}/{{ attempt.maxScore }} · đúng
                    {{ attempt.correctCount }}/{{ attempt.totalQuestions }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <p>{{ attempt.quizTitle }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    {{ quizKindLabels[attempt.quizKind] ?? attempt.quizKind }} ·
                    {{ attempt.classCode }} · {{ attempt.className }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="statusBadge(attempt).color" variant="soft">
                    {{ statusBadge(attempt).label }}
                  </UBadge>
                  <p
                    v-if="attempt.isPaused && attempt.pauseReason"
                    class="mt-1 text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    Lý do dừng: {{ attempt.pauseReason }}
                  </p>
                  <p
                    v-if="attempt.voidReason"
                    class="mt-1 text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    Lý do huỷ: {{ attempt.voidReason }}
                  </p>
                  <p
                    v-if="attempt.forceSubmitReason"
                    class="mt-1 text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    Lý do buộc nộp: {{ attempt.forceSubmitReason }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <p
                    class="font-mono font-semibold"
                    :class="
                      attempt.status === 'in_progress' && remainingSeconds(attempt) < 0
                        ? 'text-error'
                        : ''
                    "
                  >
                    {{ formatRemaining(attempt) }}
                  </p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    Hạn nộp {{ formatDateTime(attempt.deadlineAt) }}
                    <template v-if="attempt.pausedTotalSeconds > 0">
                      · đã dừng {{ Math.round(attempt.pausedTotalSeconds / 60) }} phút
                    </template>
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="alertColor(attempt)" variant="soft">
                    {{ attempt.integrityEventCount }} sự kiện
                  </UBadge>
                  <p
                    v-if="attempt.integrityEventCount > 0"
                    class="mt-1 text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    {{
                      attempt.integrityEventsByType
                        .map(
                          (entry) =>
                            `${eventLabels[entry.eventType] ?? entry.eventType}: ${entry.count}`,
                        )
                        .join(' · ')
                    }}
                  </p>
                  <p
                    v-if="attempt.lastIntegrityEventType"
                    class="text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    Gần nhất:
                    {{
                      eventLabels[attempt.lastIntegrityEventType] ??
                      attempt.lastIntegrityEventType
                    }}
                    lúc {{ formatDateTime(attempt.lastIntegrityEventAt) }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <div
                    v-if="attempt.status === 'in_progress'"
                    class="flex flex-wrap gap-1"
                  >
                    <UButton
                      v-if="!attempt.isPaused"
                      size="xs"
                      color="warning"
                      variant="soft"
                      icon="i-lucide-pause"
                      @click="openAction(attempt, 'pause')"
                    >
                      Tạm dừng
                    </UButton>
                    <UButton
                      v-else
                      size="xs"
                      color="success"
                      variant="soft"
                      icon="i-lucide-play"
                      @click="openAction(attempt, 'resume')"
                    >
                      Cho làm tiếp
                    </UButton>
                    <UButton
                      size="xs"
                      color="neutral"
                      variant="soft"
                      icon="i-lucide-rotate-ccw"
                      @click="openAction(attempt, 'reassign')"
                    >
                      Cấp lượt mới
                    </UButton>
                    <UButton
                      size="xs"
                      color="error"
                      variant="soft"
                      icon="i-lucide-send"
                      @click="openAction(attempt, 'force-submit')"
                    >
                      Buộc nộp
                    </UButton>
                  </div>
                  <span v-else class="text-xs text-neutral-500">—</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <template #footer>
          <div class="flex flex-wrap items-center justify-between gap-2 text-sm">
            <p class="text-neutral-500 dark:text-neutral-400">
              Tổng {{ total }} lượt · trang {{ page }}/{{ totalPages }}
            </p>
            <div class="flex gap-2">
              <UButton
                color="neutral"
                variant="soft"
                :disabled="page <= 1"
                @click="changePage(page - 1)"
              >
                Trang trước
              </UButton>
              <UButton
                color="neutral"
                variant="soft"
                :disabled="page >= totalPages"
                @click="changePage(page + 1)"
              >
                Trang sau
              </UButton>
            </div>
          </div>
        </template>
      </UCard>

      <UCard v-if="pendingAction">
        <template #header>
          <h2 class="font-semibold">
            {{ actionLabels[pendingAction.kind] }} — {{ pendingAction.attempt.studentName }}
          </h2>
        </template>
        <div class="space-y-3">
          <UAlert
            v-if="pendingAction.kind === 'reassign'"
            color="warning"
            variant="soft"
            title="Lượt hiện tại sẽ bị huỷ và không tính vào số lượt tối đa. Học viên tự bắt đầu lượt mới (đề xáo trộn mới) khi bài còn mở; bài đã đóng thì hệ thống từ chối huỷ."
          />
          <UAlert
            v-else-if="pendingAction.kind === 'force-submit'"
            color="error"
            variant="soft"
            title="Bài sẽ được chấm ngay theo đáp án đã lưu trên hệ thống (học viên chưa từng nộp thì tính như bài trống) và điểm vào sổ điểm lớp."
          />
          <UAlert
            v-else-if="pendingAction.kind === 'pause'"
            color="warning"
            variant="soft"
            title="Học viên không nộp được bài trong lúc tạm dừng và thời gian làm bài được đóng băng cho tới khi cho làm tiếp."
          />
          <UFormField
            :label="reasonRequired ? 'Lý do (bắt buộc, ghi kiểm toán)' : 'Lý do (không bắt buộc, ghi kiểm toán)'"
          >
            <UTextarea
              v-model="actionReason"
              :rows="3"
              :maxlength="500"
              placeholder="Ví dụ: máy học viên mất mạng, nghi ngờ chuyển tab nhiều lần…"
              class="w-full"
            />
          </UFormField>
          <div class="flex gap-2">
            <UButton :loading="actionLoading" @click="confirmAction">Xác nhận</UButton>
            <UButton
              color="neutral"
              variant="ghost"
              :disabled="actionLoading"
              @click="pendingAction = null"
            >
              Huỷ bỏ
            </UButton>
          </div>
        </div>
      </UCard>
    </template>
  </div>
</template>
