<script setup lang="ts">
import type {
  ExamClientEvent,
  ExamClientEventType,
  ExamClientPreflightReport,
  ExamClientSession,
  Quiz,
} from '@lms/api-client';

// Secure exam client (feature 92, issue #164): the web
// seam of the future Tauri desktop client. A student runs
// preflight checks (network, audio, font, display), starts
// a session bound to a quiz, enters fullscreen, and the
// page heartbeats the lock-down claim and reports
// integrity events (tab switch, focus loss, clipboard,
// shortcut, screenshot key) while the session is active.
// Staff supervise sessions of their scope. Everything the
// client claims is advisory: it never changes a score and
// never blocks the existing exam flow; real OS-level
// lock-down belongs to the Tauri client slice.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();
const isStudent = computed(() => auth.roles.includes('STUDENT'));
const isStaff = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'].some((role) => auth.roles.includes(role)),
);

// Web build version reported to the server; the Tauri
// client will report its own release version.
const WEB_CLIENT_VERSION = '1.0.0';
const HEARTBEAT_MS = 30_000;

const quizzes = ref<Quiz[]>([]);
const selectedQuizId = ref('');
const preflight = ref<ExamClientPreflightReport | null>(null);
const preflightRunning = ref(false);
const starting = ref(false);
const activeSession = ref<ExamClientSession | null>(null);
const ownSessions = ref<ExamClientSession[]>([]);
const ownTotal = ref(0);
const ownPage = ref(1);
const ownPerPage = ref('20');
const sessionEvents = ref<ExamClientEvent[]>([]);
const loading = ref(true);

const supervision = ref<ExamClientSession[]>([]);
const supervisionTotal = ref(0);
const supervisionPage = ref(1);
const supervisionPerPage = ref('20');
const supervisionState = ref('active');
const supervisionSearch = ref('');
const supervisionAlertOnly = ref(false);
const inspectedSession = ref<ExamClientSession | null>(null);
const inspectedEvents = ref<ExamClientEvent[]>([]);

const perPageOptions = [
  { label: '20 dòng', value: '20' },
  { label: '30 dòng', value: '30' },
  { label: '50 dòng', value: '50' },
  { label: '100 dòng', value: '100' },
];

const stateOptions = [
  { label: 'Đang hoạt động', value: 'active' },
  { label: 'Đã kết thúc', value: 'ended' },
  { label: 'Đã hết hạn', value: 'expired' },
  { label: 'Tất cả', value: 'all' },
];

const eventLabels: Record<string, string> = {
  app_switch: 'Chuyển ứng dụng',
  screenshot_attempt: 'Chụp màn hình',
  clipboard_copy: 'Sao chép',
  clipboard_paste: 'Dán',
  shortcut_attempt: 'Phím tắt hệ thống',
  focus_loss: 'Mất tiêu điểm',
  fullscreen_exit: 'Thoát toàn màn hình',
  tab_hidden: 'Chuyển tab',
  window_blur: 'Rời cửa sổ',
};

const quizOptions = computed(() =>
  quizzes.value
    .filter((quiz) => quiz.status === 'published')
    .map((quiz) => ({
      label: `${quiz.title} · ${quiz.classCode} · ${quiz.subjectName}`,
      value: quiz.id,
    })),
);

const ownTotalPages = computed(() =>
  Math.max(1, Math.ceil(ownTotal.value / Number(ownPerPage.value))),
);
const supervisionTotalPages = computed(() =>
  Math.max(1, Math.ceil(supervisionTotal.value / Number(supervisionPerPage.value))),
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

function statusBadge(session: ExamClientSession): {
  label: string;
  color: 'success' | 'warning' | 'neutral' | 'error' | 'info';
} {
  if (session.status === 'active' && session.isStale) {
    return { label: 'Mất heartbeat', color: 'warning' };
  }
  if (session.status === 'active') return { label: 'Đang hoạt động', color: 'success' };
  if (session.status === 'expired') return { label: 'Đã hết hạn', color: 'neutral' };
  return {
    label: session.endReason === 'submitted' ? 'Đã nộp bài' : 'Đã rời phiên',
    color: 'info',
  };
}

function preflightBadge(session: ExamClientSession): {
  label: string;
  color: 'success' | 'warning' | 'error';
} {
  if (session.preflight.status === 'passed') {
    return { label: 'Kiểm tra đạt', color: 'success' };
  }
  if (session.preflight.status === 'failed') {
    return { label: 'Kiểm tra không đạt', color: 'error' };
  }
  return { label: 'Kiểm tra có cảnh báo', color: 'warning' };
}

function severityColor(event: ExamClientEvent): 'error' | 'warning' | 'neutral' {
  if (event.severity === 'critical') return 'error';
  if (event.severity === 'warning') return 'warning';
  return 'neutral';
}

function checkLabel(value: boolean | null | undefined): string {
  if (value === true) return 'Đạt';
  if (value === false) return 'Không đạt';
  return 'Chưa kiểm tra';
}

// Preflight checks the browser can honestly run: a timed
// authenticated round-trip for the network, an AudioContext
// for audio output, font loading for Vietnamese text, and
// a minimum display size for the exam paper.
async function runPreflight() {
  preflightRunning.value = true;
  try {
    let networkOk = false;
    let networkLatencyMs: number | null = null;
    const startedAt = performance.now();
    try {
      await api.getPage<ExamClientSession>('/api/v1/exam-client/sessions?page=1&perPage=1');
      networkLatencyMs = Math.round(performance.now() - startedAt);
      networkOk = navigator.onLine;
    } catch {
      networkOk = false;
    }
    let audioOk = false;
    try {
      const context = new AudioContext();
      audioOk = context.state !== 'closed';
      await context.close();
    } catch {
      audioOk = false;
    }
    let fontOk = false;
    try {
      fontOk = document.fonts.check('16px sans-serif', 'Tiếng Việt');
    } catch {
      fontOk = false;
    }
    const displayOk = window.screen.width >= 1024 && window.screen.height >= 600;
    preflight.value = { networkOk, networkLatencyMs, audioOk, fontOk, displayOk };
    toast.add({
      title: networkOk
        ? 'Đã kiểm tra trước giờ thi. Xem kết quả từng mục bên dưới.'
        : 'Kiểm tra mạng không đạt. Kiểm tra kết nối rồi chạy lại kiểm tra.',
      color: networkOk ? 'success' : 'error',
    });
  } finally {
    preflightRunning.value = false;
  }
}

async function loadOwnSessions() {
  const params = new URLSearchParams({
    page: String(ownPage.value),
    perPage: ownPerPage.value,
  });
  const result = await api.getPage<ExamClientSession>(
    `/api/v1/exam-client/sessions?${params.toString()}`,
  );
  ownSessions.value = result.items;
  ownTotal.value = result.meta?.total ?? result.items.length;
  const active = result.items.find((session) => session.status === 'active');
  if (active && !activeSession.value) {
    activeSession.value = active;
    await loadSessionEvents(active.id);
    startHeartbeat();
    attachListeners();
  }
}

async function loadSessionEvents(sessionId: string) {
  const result = await api.getPage<ExamClientEvent>(
    `/api/v1/exam-client/sessions/${sessionId}/events?page=1&perPage=100`,
  );
  sessionEvents.value = result.items;
}

async function loadSupervision() {
  const params = new URLSearchParams({
    page: String(supervisionPage.value),
    perPage: supervisionPerPage.value,
    state: supervisionState.value,
  });
  if (supervisionSearch.value.trim()) params.set('q', supervisionSearch.value.trim());
  if (supervisionAlertOnly.value) params.set('alertOnly', 'true');
  const result = await api.getPage<ExamClientSession>(
    `/api/v1/exam-client/supervision?${params.toString()}`,
  );
  supervision.value = result.items;
  supervisionTotal.value = result.meta?.total ?? result.items.length;
}

async function inspectSession(session: ExamClientSession) {
  try {
    inspectedSession.value = session;
    const result = await api.getPage<ExamClientEvent>(
      `/api/v1/exam-client/sessions/${session.id}/events?page=1&perPage=100`,
    );
    inspectedEvents.value = result.items;
  } catch (error) {
    notifyError(error);
  }
}

async function startSession() {
  if (!selectedQuizId.value) {
    toast.add({ title: 'Chọn bài kiểm tra trước khi bắt đầu phiên thi an toàn.', color: 'error' });
    return;
  }
  starting.value = true;
  try {
    if (!preflight.value) await runPreflight();
    // Fullscreen is the browser lock-down claim; the Tauri
    // client will claim kiosk instead. A refused request
    // still starts the session with the claim off.
    try {
      await document.documentElement.requestFullscreen();
    } catch {
      // Fullscreen refused; the claim below stays false.
    }
    const session = await api.post<ExamClientSession>('/api/v1/exam-client/sessions', {
      quizId: selectedQuizId.value,
      platform: 'web',
      clientKind: 'web',
      appVersion: WEB_CLIENT_VERSION,
      deviceName: navigator.userAgent.slice(0, 120),
      preflight: preflight.value,
      fullscreenActive: Boolean(document.fullscreenElement),
      kioskActive: false,
    });
    activeSession.value = session;
    sessionEvents.value = [];
    startHeartbeat();
    attachListeners();
    toast.add({
      title:
        session.preflight.status === 'passed'
          ? 'Đã bắt đầu phiên thi an toàn, kiểm tra trước giờ thi đạt.'
          : 'Đã bắt đầu phiên thi an toàn. Kiểm tra trước giờ thi có mục chưa đạt, xem chi tiết bên dưới.',
      color: session.preflight.status === 'passed' ? 'success' : 'warning',
    });
    await loadOwnSessions();
  } catch (error) {
    notifyError(error);
  } finally {
    starting.value = false;
  }
}

async function heartbeat() {
  if (!activeSession.value) return;
  try {
    activeSession.value = await api.post<ExamClientSession>(
      `/api/v1/exam-client/sessions/${activeSession.value.id}/heartbeat`,
      { fullscreenActive: Boolean(document.fullscreenElement), kioskActive: false },
    );
  } catch (error) {
    stopHeartbeat();
    detachListeners();
    activeSession.value = null;
    notifyError(error);
    await loadOwnSessions().catch(() => undefined);
  }
}

async function reportEvent(eventType: ExamClientEventType, detail?: string) {
  if (!activeSession.value) return;
  try {
    const event = await api.post<ExamClientEvent>(
      `/api/v1/exam-client/sessions/${activeSession.value.id}/events`,
      { eventType, detail: detail ?? null },
    );
    sessionEvents.value = [...sessionEvents.value, event];
  } catch {
    // A failed report must not interrupt the exam; the
    // next heartbeat surfaces a dead session.
  }
}

async function endSession(reason: 'submitted' | 'abandoned') {
  if (!activeSession.value) return;
  try {
    const session = await api.post<ExamClientSession>(
      `/api/v1/exam-client/sessions/${activeSession.value.id}/end`,
      { reason },
    );
    stopHeartbeat();
    detachListeners();
    activeSession.value = null;
    if (document.fullscreenElement) await document.exitFullscreen().catch(() => undefined);
    toast.add({
      title:
        reason === 'submitted'
          ? `Đã kết thúc phiên thi an toàn cho bài ${session.quizTitle} (đã nộp).`
          : `Đã rời phiên thi an toàn cho bài ${session.quizTitle}.`,
      color: 'success',
    });
    await loadOwnSessions();
  } catch (error) {
    notifyError(error);
  }
}

let heartbeatTimer: ReturnType<typeof setInterval> | null = null;

function startHeartbeat() {
  stopHeartbeat();
  heartbeatTimer = setInterval(() => {
    void heartbeat();
  }, HEARTBEAT_MS);
}

function stopHeartbeat() {
  if (heartbeatTimer) clearInterval(heartbeatTimer);
  heartbeatTimer = null;
}

// Integrity listeners of the web seam: they report, they
// cannot block. Blocking app switching, screenshots,
// clipboard and system shortcuts is the Tauri client's job.
function onVisibilityChange() {
  if (document.hidden) void reportEvent('tab_hidden');
}

function onWindowBlur() {
  void reportEvent('window_blur');
}

function onFullscreenChange() {
  if (!document.fullscreenElement && activeSession.value) {
    void reportEvent('fullscreen_exit');
    void heartbeat();
  }
}

function onCopy() {
  void reportEvent('clipboard_copy');
}

function onPaste() {
  void reportEvent('clipboard_paste');
}

function onKeydown(event: KeyboardEvent) {
  if (event.key === 'PrintScreen') {
    void reportEvent('screenshot_attempt', 'PrintScreen');
    return;
  }
  const key = event.key.toLowerCase();
  const shortcut =
    event.key === 'F12' ||
    event.key === 'Meta' ||
    ((event.ctrlKey || event.metaKey) && ['t', 'w', 'n'].includes(key)) ||
    ((event.ctrlKey || event.metaKey) && event.shiftKey && ['i', 'j', 'c'].includes(key));
  if (shortcut) void reportEvent('shortcut_attempt', event.key);
}

let listenersAttached = false;

function attachListeners() {
  if (listenersAttached) return;
  listenersAttached = true;
  document.addEventListener('visibilitychange', onVisibilityChange);
  document.addEventListener('fullscreenchange', onFullscreenChange);
  document.addEventListener('copy', onCopy);
  document.addEventListener('paste', onPaste);
  window.addEventListener('blur', onWindowBlur);
  window.addEventListener('keydown', onKeydown);
}

function detachListeners() {
  if (!listenersAttached) return;
  listenersAttached = false;
  document.removeEventListener('visibilitychange', onVisibilityChange);
  document.removeEventListener('fullscreenchange', onFullscreenChange);
  document.removeEventListener('copy', onCopy);
  document.removeEventListener('paste', onPaste);
  window.removeEventListener('blur', onWindowBlur);
  window.removeEventListener('keydown', onKeydown);
}

async function changeOwnPage(next: number) {
  ownPage.value = Math.min(Math.max(1, next), ownTotalPages.value);
  try {
    await loadOwnSessions();
  } catch (error) {
    notifyError(error);
  }
}

async function applySupervisionFilters() {
  supervisionPage.value = 1;
  try {
    await loadSupervision();
  } catch (error) {
    notifyError(error);
  }
}

async function changeSupervisionPage(next: number) {
  supervisionPage.value = Math.min(Math.max(1, next), supervisionTotalPages.value);
  try {
    await loadSupervision();
  } catch (error) {
    notifyError(error);
  }
}

onMounted(async () => {
  try {
    if (isStudent.value) {
      const quizPage = await api.getPage<Quiz>('/api/v1/quizzes?page=1&perPage=100');
      quizzes.value = quizPage.items;
      if (quizOptions.value.length) selectedQuizId.value = quizOptions.value[0]!.value;
      await loadOwnSessions();
    }
    if (isStaff.value) await loadSupervision();
  } catch (error) {
    notifyError(error);
  } finally {
    loading.value = false;
  }
});

onBeforeUnmount(() => {
  stopHeartbeat();
  detachListeners();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Ứng dụng thi an toàn</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Kiểm tra trước giờ thi (mạng, âm thanh, phông chữ, màn hình, phiên bản ứng
        dụng), phiên thi toàn màn hình có heartbeat và nhật ký sự kiện toàn vẹn gửi
        về máy chủ. Đây là bản web của ứng dụng thi desktop: trang chỉ ghi nhận sự
        kiện, không tự trừ điểm và không chặn luồng thi hiện tại; khoá máy thật
        (chặn chuyển ứng dụng, chụp màn hình, clipboard, phím tắt) thuộc ứng dụng
        desktop sắp tới.
      </p>
    </div>

    <p v-if="loading" class="text-sm text-neutral-500">Đang tải phiên thi an toàn…</p>

    <template v-else>
      <UCard v-if="isStudent">
        <template #header>
          <h2 class="font-semibold">Phiên thi an toàn của tôi</h2>
        </template>

        <div v-if="activeSession" class="space-y-4">
          <div class="flex flex-wrap items-center gap-2">
            <UBadge :color="statusBadge(activeSession).color" variant="soft">
              {{ statusBadge(activeSession).label }}
            </UBadge>
            <UBadge :color="preflightBadge(activeSession).color" variant="soft">
              {{ preflightBadge(activeSession).label }}
            </UBadge>
            <span class="text-sm">
              {{ activeSession.quizTitle }} · {{ activeSession.classCode }} ·
              {{ activeSession.platform }}/{{ activeSession.clientKind }}
              {{ activeSession.appVersion }}
            </span>
          </div>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Bắt đầu {{ formatDateTime(activeSession.startedAt) }} · heartbeat
            {{ activeSession.heartbeatCount }} lần, gần nhất
            {{ formatDateTime(activeSession.lastHeartbeatAt) }} · toàn màn hình:
            {{ activeSession.fullscreenActive ? 'đang bật' : 'đang tắt' }} · hết hạn
            {{ formatDateTime(activeSession.expiresAt) }}
          </p>
          <div class="flex flex-wrap gap-2">
            <UButton color="success" @click="endSession('submitted')">
              Kết thúc — đã nộp bài
            </UButton>
            <UButton color="neutral" variant="soft" @click="endSession('abandoned')">
              Rời phiên thi
            </UButton>
          </div>
          <div>
            <h3 class="font-medium">Sự kiện toàn vẹn của phiên này</h3>
            <p v-if="sessionEvents.length === 0" class="mt-1 text-sm text-neutral-500">
              Chưa có sự kiện nào được ghi nhận.
            </p>
            <ul v-else class="mt-2 space-y-1 text-sm">
              <li
                v-for="event in sessionEvents"
                :key="event.id"
                class="flex flex-wrap items-center gap-2"
              >
                <UBadge :color="severityColor(event)" variant="soft">
                  {{ eventLabels[event.eventType] ?? event.eventType }}
                </UBadge>
                <span class="text-neutral-500 dark:text-neutral-400">
                  {{ formatDateTime(event.occurredAt) }}
                  <template v-if="event.detail">· {{ event.detail }}</template>
                </span>
              </li>
            </ul>
          </div>
        </div>

        <div v-else class="space-y-4">
          <div class="flex flex-wrap items-end gap-2">
            <USelect
              v-model="selectedQuizId"
              :items="quizOptions"
              placeholder="Chọn bài kiểm tra"
              class="min-w-64 flex-1"
            />
            <UButton
              color="neutral"
              variant="soft"
              :loading="preflightRunning"
              @click="runPreflight"
            >
              Kiểm tra trước giờ thi
            </UButton>
            <UButton :loading="starting" @click="startSession">
              Bắt đầu phiên thi an toàn
            </UButton>
          </div>
          <p v-if="quizOptions.length === 0" class="text-sm text-neutral-500">
            Chưa có bài kiểm tra nào đã công bố trong lớp bạn ghi danh.
          </p>
          <div v-if="preflight" class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
            <UCard>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">Mạng</p>
              <p class="mt-1 font-semibold">{{ checkLabel(preflight.networkOk) }}</p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                <template v-if="preflight.networkLatencyMs !== null">
                  Độ trễ {{ preflight.networkLatencyMs }} ms
                </template>
                <template v-else>Không đo được độ trễ</template>
              </p>
            </UCard>
            <UCard>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">Âm thanh</p>
              <p class="mt-1 font-semibold">{{ checkLabel(preflight.audioOk) }}</p>
            </UCard>
            <UCard>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                Phông chữ tiếng Việt
              </p>
              <p class="mt-1 font-semibold">{{ checkLabel(preflight.fontOk) }}</p>
            </UCard>
            <UCard>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">Màn hình</p>
              <p class="mt-1 font-semibold">{{ checkLabel(preflight.displayOk) }}</p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                Yêu cầu tối thiểu 1024×600
              </p>
            </UCard>
          </div>
        </div>
      </UCard>

      <UCard v-if="isStudent">
        <template #header>
          <div class="flex flex-wrap items-center gap-2">
            <h2 class="font-semibold">Lịch sử phiên thi của tôi</h2>
            <USelect v-model="ownPerPage" :items="perPageOptions" class="ml-auto w-28" />
            <UButton color="neutral" variant="soft" @click="changeOwnPage(1)">
              Làm mới
            </UButton>
          </div>
        </template>
        <p v-if="ownSessions.length === 0" class="text-sm text-neutral-500">
          Bạn chưa có phiên thi an toàn nào.
        </p>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Bài kiểm tra</th>
                <th class="px-4 py-3 font-medium">Trạng thái</th>
                <th class="px-4 py-3 font-medium">Kiểm tra trước giờ thi</th>
                <th class="px-4 py-3 font-medium">Sự kiện</th>
                <th class="px-4 py-3 font-medium">Bắt đầu</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="session in ownSessions"
                :key="session.id"
                class="border-b border-neutral-100 align-top dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <p class="font-medium">{{ session.quizTitle }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    {{ session.classCode }} · {{ session.platform }}/{{
                      session.clientKind
                    }}
                    {{ session.appVersion }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="statusBadge(session).color" variant="soft">
                    {{ statusBadge(session).label }}
                  </UBadge>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="preflightBadge(session).color" variant="soft">
                    {{ preflightBadge(session).label }}
                  </UBadge>
                  <p class="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                    Mạng {{ checkLabel(session.preflight.networkOk) }} · âm thanh
                    {{ checkLabel(session.preflight.audioOk) }} · phông
                    {{ checkLabel(session.preflight.fontOk) }} · màn hình
                    {{ checkLabel(session.preflight.displayOk) }} · phiên bản
                    {{ session.preflight.versionOk ? 'đạt' : 'cũ hơn tối thiểu' }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  {{ session.eventCount }} sự kiện
                  <template v-if="session.criticalEventCount">
                    · {{ session.criticalEventCount }} nghiêm trọng
                  </template>
                </td>
                <td class="px-4 py-3">{{ formatDateTime(session.startedAt) }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="mt-3 flex items-center gap-2 text-sm">
          <UButton
            color="neutral"
            variant="soft"
            :disabled="ownPage <= 1"
            @click="changeOwnPage(ownPage - 1)"
          >
            Trang trước
          </UButton>
          <span>Trang {{ ownPage }}/{{ ownTotalPages }} · {{ ownTotal }} phiên</span>
          <UButton
            color="neutral"
            variant="soft"
            :disabled="ownPage >= ownTotalPages"
            @click="changeOwnPage(ownPage + 1)"
          >
            Trang sau
          </UButton>
        </div>
      </UCard>

      <UCard v-if="isStaff">
        <template #header>
          <div class="flex flex-wrap items-center gap-2">
            <h2 class="font-semibold">Giám sát phiên thi an toàn</h2>
            <USelect v-model="supervisionState" :items="stateOptions" class="w-44" />
            <UInput
              v-model="supervisionSearch"
              placeholder="Tìm theo tên học viên"
              class="w-52"
              @keyup.enter="applySupervisionFilters"
            />
            <label class="flex items-center gap-2 text-sm">
              <USwitch v-model="supervisionAlertOnly" />
              Chỉ phiên có sự kiện
            </label>
            <USelect
              v-model="supervisionPerPage"
              :items="perPageOptions"
              class="w-28"
            />
            <UButton @click="applySupervisionFilters">Lọc</UButton>
          </div>
        </template>
        <p v-if="supervision.length === 0" class="text-sm text-neutral-500">
          Không có phiên thi an toàn nào khớp bộ lọc trong phạm vi của bạn.
        </p>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Học viên</th>
                <th class="px-4 py-3 font-medium">Bài / lớp</th>
                <th class="px-4 py-3 font-medium">Trạng thái</th>
                <th class="px-4 py-3 font-medium">Kiểm tra / khoá máy</th>
                <th class="px-4 py-3 font-medium">Sự kiện</th>
                <th class="px-4 py-3 font-medium">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="session in supervision"
                :key="session.id"
                class="border-b border-neutral-100 align-top dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <p class="font-medium">{{ session.studentName }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    {{ session.platform }}/{{ session.clientKind }}
                    {{ session.appVersion }}
                    <template v-if="session.deviceName">
                      · {{ session.deviceName }}
                    </template>
                  </p>
                </td>
                <td class="px-4 py-3">
                  <p>{{ session.quizTitle }}</p>
                  <p class="text-xs text-neutral-500 dark:text-neutral-400">
                    {{ session.classCode }} · {{ session.className }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="statusBadge(session).color" variant="soft">
                    {{ statusBadge(session).label }}
                  </UBadge>
                  <p class="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                    Heartbeat {{ formatDateTime(session.lastHeartbeatAt) }} ({{
                      session.heartbeatCount
                    }}
                    lần)
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="preflightBadge(session).color" variant="soft">
                    {{ preflightBadge(session).label }}
                  </UBadge>
                  <p class="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                    Toàn màn hình {{ session.fullscreenActive ? 'bật' : 'tắt' }} ·
                    kiosk {{ session.kioskActive ? 'bật' : 'tắt' }} · phiên bản
                    {{ session.preflight.versionOk ? 'đạt' : 'cũ hơn tối thiểu' }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge
                    :color="
                      session.criticalEventCount > 0
                        ? 'error'
                        : session.eventCount > 0
                          ? 'warning'
                          : 'neutral'
                    "
                    variant="soft"
                  >
                    {{ session.eventCount }} sự kiện
                  </UBadge>
                  <p
                    v-if="session.lastEventType"
                    class="mt-1 text-xs text-neutral-500 dark:text-neutral-400"
                  >
                    Gần nhất:
                    {{ eventLabels[session.lastEventType] ?? session.lastEventType }}
                    · {{ formatDateTime(session.lastEventAt) }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UButton
                    color="neutral"
                    variant="soft"
                    size="sm"
                    @click="inspectSession(session)"
                  >
                    Xem sự kiện
                  </UButton>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="mt-3 flex items-center gap-2 text-sm">
          <UButton
            color="neutral"
            variant="soft"
            :disabled="supervisionPage <= 1"
            @click="changeSupervisionPage(supervisionPage - 1)"
          >
            Trang trước
          </UButton>
          <span>
            Trang {{ supervisionPage }}/{{ supervisionTotalPages }} ·
            {{ supervisionTotal }} phiên
          </span>
          <UButton
            color="neutral"
            variant="soft"
            :disabled="supervisionPage >= supervisionTotalPages"
            @click="changeSupervisionPage(supervisionPage + 1)"
          >
            Trang sau
          </UButton>
        </div>

        <div v-if="inspectedSession" class="mt-6">
          <h3 class="font-medium">
            Sự kiện của {{ inspectedSession.studentName }} ·
            {{ inspectedSession.quizTitle }}
          </h3>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Mở nhật ký này đã được ghi kiểm toán.
          </p>
          <p v-if="inspectedEvents.length === 0" class="mt-2 text-sm text-neutral-500">
            Phiên này chưa có sự kiện toàn vẹn nào.
          </p>
          <ul v-else class="mt-2 space-y-1 text-sm">
            <li
              v-for="event in inspectedEvents"
              :key="event.id"
              class="flex flex-wrap items-center gap-2"
            >
              <UBadge :color="severityColor(event)" variant="soft">
                {{ eventLabels[event.eventType] ?? event.eventType }}
              </UBadge>
              <span class="text-neutral-500 dark:text-neutral-400">
                {{ formatDateTime(event.occurredAt) }}
                <template v-if="event.detail">· {{ event.detail }}</template>
              </span>
            </li>
          </ul>
        </div>
      </UCard>
    </template>
  </div>
</template>
