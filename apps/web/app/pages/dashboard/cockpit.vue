<script setup lang="ts">
import type {
  CockpitToday,
  CockpitTodaySession,
  CreatePollRequest,
  LiveCockpit,
  MiniPoll,
  StartCockpitRequest,
  StartCockpitResult,
  VotePollRequest,
} from '@lms/api-client';

// Live class cockpit (phase 6, issue #10, FR-COCKPIT-01/02):
// pick one of today's sessions, start it with one tap (the
// backend records the teacher check-in idempotently and returns
// the room/meeting link), watch the quick attendance summary,
// and run the two-minute mini poll. Students of the class open
// the same page to vote; result counts stay hidden from them
// until they vote or the poll closes. The digital whiteboard
// (FR-COCKPIT-03) sits below: teaching staff draw on a plain
// Canvas board, enrolled students replay it read-only. Results
// refresh by
// polling every few seconds in this slice: there is no
// WebSocket push yet, and the page says so instead of claiming
// realtime.
const api = useApi();
const toast = useToast();

const today = ref<CockpitToday | null>(null);
const selectedSessionId = ref('');
const cockpit = ref<LiveCockpit | null>(null);
const loadingToday = ref(true);
const loadingCockpit = ref(false);
const loadError = ref<string | null>(null);
const starting = ref(false);
const meetingUrlInput = ref('');

const BOARD_LABELS: Record<string, string> = {
  upcoming: 'Sắp diễn ra',
  in_progress: 'Đang diễn ra',
  ended: 'Đã kết thúc',
  cancelled: 'Đã huỷ',
};
const BOARD_COLORS: Record<string, 'info' | 'success' | 'neutral' | 'error'> = {
  upcoming: 'info',
  in_progress: 'success',
  ended: 'neutral',
  cancelled: 'error',
};
const RELATION_LABELS: Record<string, string> = {
  manager: 'Quản lý trung tâm',
  teacher: 'Giáo viên phụ trách',
  assistant: 'Trợ giảng',
  student: 'Học viên lớp',
};

const isStaff = computed(
  () => cockpit.value !== null && cockpit.value.callerRelation !== 'student',
);
const isStudent = computed(() => cockpit.value?.callerRelation === 'student');
const poll = computed<MiniPoll | null>(() => cockpit.value?.poll ?? null);
const pollOpen = computed(() => poll.value?.status === 'open');

function formatTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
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

const sessionOptions = computed(() =>
  (today.value?.sessions ?? []).map((session: CockpitTodaySession) => ({
    label: `${formatTime(session.startsAt)}–${formatTime(session.endsAt)} · ${session.classCode} — ${session.className} (${BOARD_LABELS[session.boardStatus] ?? session.boardStatus})${session.hasOpenPoll ? ' · đang có bình chọn' : ''}`,
    value: session.sessionId,
  })),
);

async function loadToday() {
  loadingToday.value = true;
  loadError.value = null;
  try {
    today.value = await api.get<CockpitToday>('/api/v1/teacher/cockpit/today');
    if (!selectedSessionId.value && today.value.sessions.length > 0) {
      // Prefer the session in progress, else the next upcoming
      // one, else the first of the day.
      const preferred =
        today.value.sessions.find((session) => session.boardStatus === 'in_progress') ??
        today.value.sessions.find((session) => session.boardStatus === 'upcoming') ??
        today.value.sessions[0];
      selectedSessionId.value = preferred?.sessionId ?? '';
    }
  } catch (error) {
    loadError.value = errorMessage(error);
    today.value = null;
  } finally {
    loadingToday.value = false;
  }
}

async function loadCockpit() {
  if (!selectedSessionId.value) {
    cockpit.value = null;
    return;
  }
  loadingCockpit.value = true;
  try {
    cockpit.value = await api.get<LiveCockpit>(
      `/api/v1/teacher/cockpit/${selectedSessionId.value}`,
    );
    meetingUrlInput.value = cockpit.value.meetingUrl ?? '';
  } catch (error) {
    cockpit.value = null;
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    loadingCockpit.value = false;
  }
}

// Silent refresh for the poll countdown/results: failures keep
// the last good state instead of blanking the cockpit mid-class.
async function refreshCockpitQuietly() {
  if (!selectedSessionId.value || starting.value) return;
  try {
    cockpit.value = await api.get<LiveCockpit>(
      `/api/v1/teacher/cockpit/${selectedSessionId.value}`,
    );
  } catch {
    // Keep showing the previous snapshot; the next tick retries.
  }
}

let refreshTimer: ReturnType<typeof setInterval> | null = null;

function startPolling() {
  stopPolling();
  // Polling, not WebSocket realtime: 3s while a poll is open so
  // the countdown and results move, 15s otherwise for check-in
  // and attendance changes.
  refreshTimer = setInterval(
    () => {
      void refreshCockpitQuietly();
    },
    pollOpen.value ? 3000 : 15000,
  );
}

function stopPolling() {
  if (refreshTimer) {
    clearInterval(refreshTimer);
    refreshTimer = null;
  }
}

watch(pollOpen, startPolling);
watch(selectedSessionId, () => {
  void loadCockpit();
});

async function startSession() {
  if (!cockpit.value || starting.value) return;
  starting.value = true;
  try {
    const body: StartCockpitRequest = { meetingUrl: meetingUrlInput.value.trim() };
    const result = await api.post<StartCockpitResult>(
      `/api/v1/teacher/cockpit/${cockpit.value.sessionId}/start`,
      body,
    );
    cockpit.value = result.cockpit;
    meetingUrlInput.value = result.cockpit.meetingUrl ?? '';
    toast.add({
      title: result.alreadyStarted
        ? 'Buổi học đã được bắt đầu trước đó, check-in giữ nguyên.'
        : `Đã bắt đầu buổi học và check-in ${result.checkInStatus === 'late' ? `muộn ${result.lateMinutes} phút` : 'đúng giờ'}.`,
      color: 'success',
    });
    if (result.cockpit.meetingUrl) {
      window.open(result.cockpit.meetingUrl, '_blank', 'noopener');
    }
    void loadToday();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    starting.value = false;
  }
}

// --- Mini poll --------------------------------------------------------
const pollForm = reactive({
  question: '',
  options: ['', ''],
  durationSeconds: 120,
});
const creatingPoll = ref(false);
const closingPoll = ref(false);
const votingOptionId = ref<string | null>(null);

function addOption() {
  if (pollForm.options.length < 6) pollForm.options.push('');
}

function removeOption(index: number) {
  if (pollForm.options.length > 2) pollForm.options.splice(index, 1);
}

async function createPoll() {
  if (!cockpit.value || creatingPoll.value) return;
  const options = pollForm.options.map((option) => option.trim()).filter(Boolean);
  if (!pollForm.question.trim() || options.length < 2) {
    toast.add({
      title: 'Nhập câu hỏi và ít nhất 2 lựa chọn trước khi phát bình chọn.',
      color: 'error',
    });
    return;
  }
  creatingPoll.value = true;
  try {
    const body: CreatePollRequest = {
      question: pollForm.question.trim(),
      options,
      durationSeconds: pollForm.durationSeconds,
    };
    const created = await api.post<MiniPoll>(
      `/api/v1/teacher/cockpit/${cockpit.value.sessionId}/quick-poll`,
      body,
    );
    cockpit.value = { ...cockpit.value, poll: created };
    pollForm.question = '';
    pollForm.options = ['', ''];
    toast.add({
      title: `Đã phát bình chọn, học viên có ${created.durationSeconds} giây để trả lời.`,
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    creatingPoll.value = false;
  }
}

async function closePoll() {
  if (!poll.value || closingPoll.value) return;
  closingPoll.value = true;
  try {
    const closed = await api.put<MiniPoll>(
      `/api/v1/teacher/cockpit/polls/${poll.value.id}/close`,
    );
    if (cockpit.value) cockpit.value = { ...cockpit.value, poll: closed };
    toast.add({ title: 'Đã đóng bình chọn, kết quả là kết quả cuối.', color: 'success' });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    closingPoll.value = false;
  }
}

async function vote(optionId: string) {
  if (!poll.value || votingOptionId.value) return;
  votingOptionId.value = optionId;
  try {
    const body: VotePollRequest = { optionId };
    const updated = await api.post<MiniPoll>(
      `/api/v1/teacher/cockpit/polls/${poll.value.id}/vote`,
      body,
    );
    if (cockpit.value) cockpit.value = { ...cockpit.value, poll: updated };
    toast.add({
      title: 'Đã ghi nhận phiếu của bạn. Bạn đổi lựa chọn được khi bình chọn còn mở.',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    void refreshCockpitQuietly();
  } finally {
    votingOptionId.value = null;
  }
}

onMounted(() => {
  void loadToday().then(loadCockpit);
  startPolling();
});
onUnmounted(stopPolling);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Khoang lái lớp học</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Điều hành buổi học trực tiếp: bắt đầu ca một chạm kèm check-in giáo viên tự động, xem
        sĩ số và điểm danh nhanh, phát bình chọn nhanh 2 phút kiểm tra độ hiểu bài, vẽ bảng
        trắng kỹ thuật số cho học viên xem lại. Kết quả bình chọn và bảng vẽ cập nhật bằng cách
        tải lại mỗi vài giây, chưa phải realtime qua WebSocket.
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
        <UButton size="sm" variant="soft" @click="loadToday">Thử lại</UButton>
      </template>
    </UAlert>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Buổi học hôm nay{{ today ? ` (${today.date})` : '' }}</h2>
      </template>
      <div v-if="loadingToday" class="space-y-2">
        <USkeleton class="h-10 w-full" />
      </div>
      <p
        v-else-if="!today || today.sessions.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Hôm nay bạn không có buổi học nào trong phạm vi khoang lái. Giáo viên/trợ giảng thấy buổi
        mình phụ trách, học viên thấy buổi của lớp đang ghi danh, quản lý thấy toàn trung tâm.
      </p>
      <UFormField v-else label="Chọn buổi học">
        <USelect
          v-model="selectedSessionId"
          :items="sessionOptions"
          placeholder="Chọn buổi học hôm nay"
          class="w-full"
        />
      </UFormField>
    </UCard>

    <div v-if="loadingCockpit" class="space-y-2">
      <USkeleton class="h-40 w-full" />
    </div>

    <template v-else-if="cockpit">
      <UCard>
        <template #header>
          <div class="flex flex-wrap items-center gap-2">
            <h2 class="font-semibold">
              {{ cockpit.classCode }} — {{ cockpit.className }}
            </h2>
            <UBadge :color="BOARD_COLORS[cockpit.boardStatus] ?? 'neutral'" variant="soft">
              {{ BOARD_LABELS[cockpit.boardStatus] ?? cockpit.boardStatus }}
            </UBadge>
            <UBadge color="neutral" variant="soft">
              {{ RELATION_LABELS[cockpit.callerRelation] ?? cockpit.callerRelation }}
            </UBadge>
            <UBadge v-if="pollOpen" color="warning" variant="soft">Đang bình chọn</UBadge>
          </div>
        </template>
        <div class="space-y-4">
          <dl class="grid gap-3 text-sm sm:grid-cols-2 lg:grid-cols-4">
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Khoá học</dt>
              <dd class="font-medium">{{ cockpit.courseName }}</dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Thời gian</dt>
              <dd class="font-medium">
                {{ formatTime(cockpit.startsAt) }}–{{ formatTime(cockpit.endsAt) }}
                <span v-if="cockpit.topic">· {{ cockpit.topic }}</span>
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Cơ sở / phòng</dt>
              <dd class="font-medium">
                {{ cockpit.campusName
                }}<span v-if="cockpit.roomCode">
                  · {{ cockpit.roomCode }}{{ cockpit.roomName ? ` (${cockpit.roomName})` : '' }}</span
                >
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Giáo viên / trợ giảng</dt>
              <dd class="font-medium">
                {{ cockpit.teacherName ?? 'Chưa phân công'
                }}<span v-if="cockpit.assistantName"> / {{ cockpit.assistantName }}</span>
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Check-in giáo viên</dt>
              <dd class="font-medium">
                <template v-if="cockpit.teacherCheckedIn">
                  Đã check-in {{ formatDateTime(cockpit.teacherCheckInAt ?? '') }}
                  <span v-if="cockpit.teacherCheckInStatus === 'late'">
                    (muộn {{ cockpit.teacherLateMinutes }} phút)</span
                  >
                </template>
                <template v-else>Chưa check-in</template>
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Check-in trợ giảng</dt>
              <dd class="font-medium">
                {{
                  cockpit.assistantCheckedIn
                    ? `Đã check-in ${formatDateTime(cockpit.assistantCheckInAt ?? '')}`
                    : 'Chưa check-in'
                }}
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Sĩ số</dt>
              <dd class="font-medium">
                {{ cockpit.enrolledCount }}/{{ cockpit.capacity }} học viên ghi danh
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Link học trực tuyến</dt>
              <dd class="font-medium">
                <a
                  v-if="cockpit.meetingUrl"
                  :href="cockpit.meetingUrl"
                  target="_blank"
                  rel="noopener"
                  class="text-primary underline"
                >
                  Mở phòng học trực tuyến
                </a>
                <span v-else>Chưa có link (học tại phòng hoặc chưa dán link)</span>
              </dd>
            </div>
          </dl>

          <div v-if="isStaff" class="flex flex-wrap items-end gap-3">
            <UFormField
              label="Link Meet/Zoom của buổi (tuỳ chọn)"
              hint="Dán một lần, các lần bắt đầu sau tự dùng lại. Xoá trống rồi bắt đầu để gỡ link."
              class="min-w-72 flex-1"
            >
              <UInput
                v-model="meetingUrlInput"
                placeholder="https://meet.google.com/..."
                class="w-full"
              />
            </UFormField>
            <UButton
              icon="i-lucide-play"
              :loading="starting"
              :disabled="cockpit.sessionStatus === 'cancelled'"
              @click="startSession"
            >
              {{ cockpit.teacherCheckedIn ? 'Bắt đầu lại / mở link học' : 'Bắt đầu buổi học' }}
            </UButton>
            <UButton
              icon="i-lucide-clipboard-check"
              variant="soft"
              to="/dashboard/attendance"
            >
              Điểm danh chi tiết
            </UButton>
          </div>
          <p v-if="isStaff" class="text-xs text-neutral-500 dark:text-neutral-400">
            Nút bắt đầu tự ghi check-in ca dạy (bấm lại không ghi trùng). Quản lý bắt đầu thay sẽ
            check-in cho giáo viên phụ trách và ghi rõ người bấm trong nhật ký kiểm toán.
          </p>
        </div>
      </UCard>

      <div class="grid gap-6 lg:grid-cols-2">
        <UCard>
          <template #header>
            <h2 class="font-semibold">Điểm danh nhanh</h2>
          </template>
          <dl class="grid grid-cols-2 gap-3 text-sm sm:grid-cols-3">
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Có mặt</dt>
              <dd class="text-xl font-semibold text-success">
                {{ cockpit.attendance.presentCount }}
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Đi muộn</dt>
              <dd class="text-xl font-semibold text-warning">
                {{ cockpit.attendance.lateCount }}
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Vắng</dt>
              <dd class="text-xl font-semibold text-error">
                {{ cockpit.attendance.absentCount }}
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Vắng có phép</dt>
              <dd class="text-xl font-semibold">{{ cockpit.attendance.excusedCount }}</dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Chưa điểm danh</dt>
              <dd class="text-xl font-semibold">{{ cockpit.attendance.unmarkedCount }}</dd>
            </div>
          </dl>
          <p class="mt-3 text-xs text-neutral-500 dark:text-neutral-400">
            Chỉ hiện số lượng tổng hợp, không hiện danh sách tên. Điểm danh từng học viên ở trang
            Điểm danh &amp; đánh giá.
          </p>
        </UCard>

        <UCard>
          <template #header>
            <div class="flex flex-wrap items-center gap-2">
              <h2 class="font-semibold">Bình chọn nhanh</h2>
              <UBadge v-if="pollOpen" color="warning" variant="soft">
                Còn {{ poll?.secondsRemaining }} giây
              </UBadge>
              <UBadge v-else-if="poll" color="neutral" variant="soft">
                {{ poll.expired ? 'Đã hết thời gian' : 'Đã đóng' }}
              </UBadge>
            </div>
          </template>

          <div v-if="poll" class="space-y-3">
            <p class="font-medium">{{ poll.question }}</p>
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              <template v-if="poll.resultsVisible">
                {{ poll.totalVotes }} phiếu<template v-if="poll.createdByName">
                  · phát bởi {{ poll.createdByName }}</template
                >
              </template>
              <template v-else>
                Kết quả hiện sau khi bạn bình chọn hoặc khi bình chọn đóng, để phiếu đầu không
                kéo theo cả lớp.
              </template>
            </p>
            <div v-for="option in poll.options" :key="option.id" class="space-y-1">
              <div class="flex items-center gap-2">
                <UButton
                  v-if="isStudent && pollOpen"
                  size="sm"
                  :variant="poll.myOptionId === option.id ? 'solid' : 'soft'"
                  :loading="votingOptionId === option.id"
                  @click="vote(option.id)"
                >
                  {{ poll.myOptionId === option.id ? 'Phiếu của bạn' : 'Chọn' }}
                </UButton>
                <span class="flex-1 text-sm">{{ option.label }}</span>
                <span v-if="poll.resultsVisible" class="text-sm font-medium">
                  {{ option.voteCount }} phiếu · {{ option.percent }}%
                </span>
              </div>
              <UProgress
                v-if="poll.resultsVisible"
                :model-value="option.percent ?? 0"
                :max="100"
                size="sm"
              />
            </div>
            <UButton
              v-if="isStaff && pollOpen"
              icon="i-lucide-octagon-x"
              color="warning"
              variant="soft"
              :loading="closingPoll"
              @click="closePoll"
            >
              Đóng bình chọn sớm
            </UButton>
          </div>
          <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
            Buổi này chưa có bình chọn nào.
            {{
              isStudent
                ? 'Khi giáo viên phát câu hỏi, lựa chọn sẽ hiện ở đây để bạn trả lời.'
                : 'Phát câu hỏi đầu tiên ở biểu mẫu bên dưới.'
            }}
          </p>

          <div v-if="isStaff && !pollOpen" class="mt-5 space-y-3 border-t pt-4 dark:border-neutral-800">
            <h3 class="text-sm font-semibold">Phát bình chọn mới</h3>
            <UFormField label="Câu hỏi" hint="Tối đa 300 ký tự">
              <UInput
                v-model="pollForm.question"
                placeholder="Ví dụ: Đã hiểu phần vòng lặp chưa?"
                class="w-full"
              />
            </UFormField>
            <UFormField
              v-for="(option, index) in pollForm.options"
              :key="index"
              :label="`Lựa chọn ${index + 1}`"
            >
              <div class="flex gap-2">
                <UInput v-model="pollForm.options[index]" class="w-full" />
                <UButton
                  v-if="pollForm.options.length > 2"
                  icon="i-lucide-trash-2"
                  color="error"
                  variant="soft"
                  @click="removeOption(index)"
                />
              </div>
            </UFormField>
            <div class="flex flex-wrap items-end gap-3">
              <UButton
                v-if="pollForm.options.length < 6"
                icon="i-lucide-plus"
                variant="soft"
                @click="addOption"
              >
                Thêm lựa chọn
              </UButton>
              <UFormField label="Thời gian (giây)" hint="10–1800, mặc định 120">
                <UInput
                  v-model.number="pollForm.durationSeconds"
                  type="number"
                  :min="10"
                  :max="1800"
                  class="w-32"
                />
              </UFormField>
              <UButton icon="i-lucide-vote" :loading="creatingPoll" @click="createPoll">
                Phát bình chọn
              </UButton>
            </div>
          </div>
        </UCard>
      </div>

      <SessionWhiteboard :session-id="cockpit.sessionId" />
    </template>
  </div>
</template>
