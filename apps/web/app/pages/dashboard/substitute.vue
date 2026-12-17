<script setup lang="ts">
import type {
  Class,
  ClassSession,
  CreateSubstituteRequest,
  DecideSubstituteRequest,
  SubstituteReasonCategory,
  SubstituteRequest,
} from '@lms/api-client';

// Substitute teacher marketplace (phase 6, issue #10,
// FR-SUB-02): a teacher posts a request for one of their future
// sessions with a reason and a handover note, a peer teacher
// claims it from the open marketplace (rows that would overlap
// the caller's own teaching are flagged and cannot be claimed),
// and a center manager approves or rejects the claim. Approval
// makes the substitute the session's teacher for that one
// session; the backend re-checks scope, state and schedule
// conflicts on every action.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const items = ref<SubstituteRequest[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const loading = ref(true);
const loadError = ref<string | null>(null);
const scope = ref<'open' | 'mine' | 'all'>('open');
const statusFilter = ref('all');

const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isTeacher = computed(() => auth.roles.includes('TEACHER'));

const REASON_LABELS: Record<string, string> = {
  sick: 'Ốm / sức khoẻ',
  business_trip: 'Công tác',
  family: 'Việc gia đình',
  other: 'Lý do khác',
};
const STATUS_LABELS: Record<string, string> = {
  open: 'Đang mở',
  claimed: 'Đã có người nhận, chờ duyệt',
  approved: 'Đã duyệt dạy thay',
  rejected: 'Đã từ chối',
  cancelled: 'Đã huỷ',
};
const STATUS_COLORS: Record<string, 'info' | 'warning' | 'success' | 'error' | 'neutral'> = {
  open: 'info',
  claimed: 'warning',
  approved: 'success',
  rejected: 'error',
  cancelled: 'neutral',
};
const RELATION_LABELS: Record<string, string> = {
  manager: 'Quản lý trung tâm',
  requester: 'Yêu cầu của bạn',
  substitute: 'Bạn nhận dạy thay',
  peer: 'Đồng nghiệp',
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

async function loadRequests() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      scope: scope.value,
      page: String(page.value),
      perPage: String(perPage),
    });
    if (scope.value !== 'open' && statusFilter.value !== 'all') {
      params.set('status', statusFilter.value);
    }
    const result = await api.getPage<SubstituteRequest>(
      `/api/v1/teacher/substitute-requests?${params.toString()}`,
    );
    items.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
    items.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}

// --- Post a request ---------------------------------------------------
// Class -> session picker like the incidents page; only future
// scheduled sessions are offered, the backend re-checks that the
// caller effectively teaches the picked session.
const classes = ref<Class[]>([]);
const sessions = ref<ClassSession[]>([]);
const sessionsLoading = ref(false);
const submitting = ref(false);

const form = reactive({
  classId: '',
  sessionId: '',
  reasonCategory: 'sick' as SubstituteReasonCategory,
  reasonNote: '',
  handoverNote: '',
});

const classOptions = computed(() =>
  classes.value.map((cls) => ({ label: `${cls.code} — ${cls.name}`, value: cls.id })),
);
const sessionOptions = computed(() =>
  sessions.value
    .filter(
      (session) =>
        session.status === 'scheduled' && new Date(session.startsAt).getTime() > Date.now(),
    )
    .map((session) => ({
      label: `${formatDateTime(session.startsAt)}${session.topic ? ` — ${session.topic}` : ''}${
        session.roomCode ? ` (${session.roomCode})` : ''
      }`,
      value: session.id,
    })),
);

async function loadClasses() {
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
  } catch {
    classes.value = [];
  }
}

async function loadSessions() {
  sessions.value = [];
  form.sessionId = '';
  if (!form.classId) return;
  sessionsLoading.value = true;
  try {
    const result = await api.getPage<ClassSession>(
      `/api/v1/classes/${form.classId}/sessions?page=1&perPage=100`,
    );
    sessions.value = result.items;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    sessionsLoading.value = false;
  }
}

async function submitRequest() {
  if (submitting.value) return;
  if (!form.sessionId) {
    toast.add({ title: 'Chọn buổi học cần nhờ dạy thay trước.', color: 'error' });
    return;
  }
  submitting.value = true;
  try {
    const body: CreateSubstituteRequest = {
      reasonCategory: form.reasonCategory,
      reasonNote: form.reasonNote.trim() || null,
      handoverNote: form.handoverNote.trim() || null,
    };
    await api.post<SubstituteRequest>(
      `/api/v1/teacher/sessions/${form.sessionId}/substitute-request`,
      body,
    );
    toast.add({
      title: 'Đã đăng yêu cầu dạy thay lên chợ. Đồng nghiệp rảnh ca có thể nhận dạy.',
      color: 'success',
    });
    form.reasonNote = '';
    form.handoverNote = '';
    scope.value = 'mine';
    statusFilter.value = 'all';
    page.value = 1;
    await loadRequests();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

// --- Claim / decide / cancel ------------------------------------------
const decisionNotes = reactive<Record<string, string>>({});
const actingId = ref<string | null>(null);

async function act(
  item: SubstituteRequest,
  action: 'accept' | 'approve' | 'reject' | 'cancel',
) {
  if (actingId.value) return;
  actingId.value = item.id;
  try {
    const body: DecideSubstituteRequest = {
      decisionNote: decisionNotes[item.id]?.trim() || null,
    };
    await api.put<SubstituteRequest>(
      `/api/v1/teacher/substitute-requests/${item.id}/${action}`,
      action === 'approve' || action === 'reject' ? body : undefined,
    );
    const titles: Record<string, string> = {
      accept: 'Đã nhận ca dạy thay, đang chờ quản lý duyệt.',
      approve: 'Đã duyệt: giáo viên dạy thay phụ trách buổi này.',
      reject: 'Đã từ chối yêu cầu dạy thay này.',
      cancel: 'Đã huỷ yêu cầu dạy thay.',
    };
    toast.add({ title: titles[action], color: 'success' });
    delete decisionNotes[item.id];
    await loadRequests();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    await loadRequests();
  } finally {
    actingId.value = null;
  }
}

function canClaim(item: SubstituteRequest): boolean {
  return (
    isTeacher.value &&
    item.status === 'open' &&
    item.callerRelation === 'peer' &&
    !item.callerHasConflict
  );
}
function canDecide(item: SubstituteRequest): boolean {
  return isManager.value && item.status === 'claimed';
}
function canCancel(item: SubstituteRequest): boolean {
  return (
    (item.status === 'open' || item.status === 'claimed') &&
    (isManager.value || item.callerRelation === 'requester')
  );
}

watch(page, loadRequests);
watch([scope, statusFilter], () => {
  page.value = 1;
  void loadRequests();
});
watch(() => form.classId, loadSessions);
onMounted(() => {
  void loadRequests();
  if (isTeacher.value) void loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Chợ dạy thay</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Giáo viên bận đột xuất đăng yêu cầu nhờ dạy thay kèm lý do và ghi chú bàn giao; đồng
        nghiệp cùng trung tâm đang rảnh ca nhận dạy, quản lý duyệt thì buổi học chuyển sang
        giáo viên dạy thay phụ trách (chỉ buổi đó, các buổi sau vẫn giáo viên chính). Ca trùng
        lịch dạy của bạn sẽ được đánh dấu và không nhận được.
      </p>
    </div>

    <UCard v-if="isTeacher">
      <template #header>
        <h2 class="font-semibold">Đề xuất nhờ dạy thay</h2>
      </template>
      <div class="space-y-4">
        <div class="grid gap-3 sm:grid-cols-2">
          <UFormField label="Lớp học">
            <USelect
              v-model="form.classId"
              :items="classOptions"
              placeholder="Chọn lớp học"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Buổi học của bạn">
            <USelect
              v-model="form.sessionId"
              :items="sessionOptions"
              :loading="sessionsLoading"
              placeholder="Chọn buổi sắp tới bạn phụ trách"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Lý do">
            <USelect
              v-model="form.reasonCategory"
              :items="[
                { label: 'Ốm / sức khoẻ', value: 'sick' },
                { label: 'Công tác', value: 'business_trip' },
                { label: 'Việc gia đình', value: 'family' },
                { label: 'Lý do khác', value: 'other' },
              ]"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Chi tiết lý do" hint="Tuỳ chọn, tối đa 500 ký tự">
            <UInput
              v-model="form.reasonNote"
              class="w-full"
              placeholder="Ví dụ: Sốt cao, bác sĩ dặn nghỉ 2 ngày."
            />
          </UFormField>
        </div>
        <UFormField label="Ghi chú bàn giao" hint="Tuỳ chọn, tối đa 2000 ký tự">
          <UTextarea
            v-model="form.handoverNote"
            class="w-full"
            :rows="2"
            placeholder="Ví dụ: Dạy tiếp bài Vòng lặp, giáo án ở thư mục lớp; lớp hay ồn đầu giờ, nhắc điểm danh QR."
          />
        </UFormField>
        <UButton icon="i-lucide-megaphone" :loading="submitting" @click="submitRequest">
          Đăng yêu cầu dạy thay
        </UButton>
      </div>
    </UCard>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadRequests">Thử lại</UButton>
      </template>
    </UAlert>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Phạm vi">
        <USelect
          v-model="scope"
          :items="[
            { label: 'Chợ đang mở', value: 'open' },
            { label: 'Của tôi', value: 'mine' },
            ...(isManager ? [{ label: 'Toàn trung tâm', value: 'all' }] : []),
          ]"
          class="w-44"
        />
      </UFormField>
      <UFormField v-if="scope !== 'open'" label="Trạng thái">
        <USelect
          v-model="statusFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            { label: 'Đang mở', value: 'open' },
            { label: 'Chờ duyệt', value: 'claimed' },
            { label: 'Đã duyệt', value: 'approved' },
            { label: 'Đã từ chối', value: 'rejected' },
            { label: 'Đã huỷ', value: 'cancelled' },
          ]"
          class="w-44"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadRequests">
        Làm mới
      </UButton>
      <UBadge color="neutral" variant="soft">{{ total }} yêu cầu</UBadge>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-24" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-repeat" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có yêu cầu dạy thay nào theo bộ lọc này</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Yêu cầu đang mở của đồng nghiệp sẽ xuất hiện ở chợ để bạn nhận dạy.
        </p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-3">
        <li v-for="item in items" :key="item.id">
          <UCard>
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <UBadge :color="STATUS_COLORS[item.status] ?? 'neutral'" variant="soft">
                    {{ STATUS_LABELS[item.status] ?? item.status }}
                  </UBadge>
                  <UBadge color="neutral" variant="soft">
                    {{ REASON_LABELS[item.reasonCategory] ?? item.reasonCategory }}
                  </UBadge>
                  <UBadge
                    v-if="item.status === 'open' && item.callerHasConflict"
                    color="error"
                    variant="soft"
                  >
                    Trùng lịch của bạn
                  </UBadge>
                  <UBadge
                    v-if="item.status === 'open' && item.callerRelation === 'peer'"
                    :color="
                      item.callerAvailability === 'available'
                        ? 'success'
                        : item.callerAvailability === 'busy'
                          ? 'warning'
                          : 'neutral'
                    "
                    variant="soft"
                  >
                    {{
                      item.callerAvailability === 'available'
                        ? 'Trong lịch rảnh của bạn'
                        : item.callerAvailability === 'busy'
                          ? 'Ngoài lịch rảnh của bạn'
                          : 'Bạn chưa khai lịch rảnh khung này'
                    }}
                  </UBadge>
                  <span class="font-medium">{{ item.classCode }} — {{ item.className }}</span>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Buổi {{ formatDateTime(item.sessionStartsAt) }} –
                  {{ formatDateTime(item.sessionEndsAt) }} · {{ item.courseName }} ·
                  {{ item.campusName }}
                  <template v-if="item.roomCode">
                    · phòng {{ item.roomCode
                    }}<template v-if="item.roomName"> ({{ item.roomName }})</template>
                  </template>
                  <template v-if="item.sessionTopic">· {{ item.sessionTopic }}</template>
                </p>
                <p class="mt-1 text-sm">
                  Giáo viên nhờ dạy thay:
                  <span class="font-medium">{{ item.requestingTeacherName ?? '—' }}</span>
                  <template v-if="item.substituteTeacherName">
                    · nhận dạy thay:
                    <span class="font-medium">{{ item.substituteTeacherName }}</span>
                  </template>
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ RELATION_LABELS[item.callerRelation] ?? item.callerRelation }})
                  </span>
                </p>
                <p v-if="item.reasonNote" class="mt-1 text-sm">{{ item.reasonNote }}</p>
                <p v-if="item.handoverNote" class="mt-1 text-sm whitespace-pre-line">
                  <span class="font-medium">Bàn giao:</span> {{ item.handoverNote }}
                </p>
                <p v-if="item.decisionNote" class="mt-1 text-sm">
                  <span class="font-medium">Ghi chú duyệt:</span> {{ item.decisionNote }}
                </p>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Đăng {{ formatDateTime(item.createdAt) }}
                  <template v-if="item.claimedAt">
                    · nhận ca {{ formatDateTime(item.claimedAt) }}
                  </template>
                  <template v-if="item.decidedAt">
                    · {{ STATUS_LABELS[item.status] ?? item.status }}
                    {{ formatDateTime(item.decidedAt) }}
                    <template v-if="item.decidedByName">bởi {{ item.decidedByName }}</template>
                  </template>
                  <template v-if="item.cancelledAt">
                    · huỷ {{ formatDateTime(item.cancelledAt) }}
                    <template v-if="item.cancelledByName">
                      bởi {{ item.cancelledByName }}
                    </template>
                  </template>
                </p>
              </div>
              <div
                v-if="canClaim(item) || canDecide(item) || canCancel(item)"
                class="flex w-full flex-col gap-2 sm:w-64"
              >
                <UInput
                  v-if="canDecide(item)"
                  v-model="decisionNotes[item.id]"
                  placeholder="Ghi chú duyệt / từ chối (tuỳ chọn)"
                  class="w-full"
                />
                <div class="flex flex-wrap gap-2">
                  <UButton
                    v-if="canClaim(item)"
                    size="sm"
                    icon="i-lucide-hand"
                    :loading="actingId === item.id"
                    @click="act(item, 'accept')"
                  >
                    Nhận ca dạy
                  </UButton>
                  <UButton
                    v-if="canDecide(item)"
                    size="sm"
                    color="success"
                    icon="i-lucide-check"
                    :loading="actingId === item.id"
                    @click="act(item, 'approve')"
                  >
                    Duyệt
                  </UButton>
                  <UButton
                    v-if="canDecide(item)"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-x"
                    :loading="actingId === item.id"
                    @click="act(item, 'reject')"
                  >
                    Từ chối
                  </UButton>
                  <UButton
                    v-if="canCancel(item)"
                    size="sm"
                    color="neutral"
                    variant="soft"
                    :loading="actingId === item.id"
                    @click="act(item, 'cancel')"
                  >
                    Huỷ yêu cầu
                  </UButton>
                </div>
              </div>
            </div>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>
  </div>
</template>
