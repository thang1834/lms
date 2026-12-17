<script setup lang="ts">
import type {
  Class,
  ClassSession,
  CreateIncidentRequest,
  IncidentCategory,
  IncidentSeverity,
  IncidentStatus,
  IncidentSummary,
  SessionIncident,
  UpdateIncidentRequest,
} from '@lms/api-client';

// Session incident reports (phase 5, issue #9,
// FR-COORD-INCIDENT-01): staff log facility/operations incidents
// of one session (power/network outage, broken equipment, teacher
// ill mid-session, emergency room/link change) with the immediate
// action taken and a severity assessment; coordinators then move
// each incident open -> in_progress -> resolved -> closed. The
// summary cards feed the board/technical report. TEACHER/TA only
// see and report incidents of sessions they teach or assist; the
// backend narrows the scope either way.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const items = ref<SessionIncident[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const loading = ref(true);
const loadError = ref<string | null>(null);
const statusFilter = ref('all');
const severityFilter = ref('all');
const categoryFilter = ref('all');
const summary = ref<IncidentSummary | null>(null);

const canHandle = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);

const CATEGORY_LABELS: Record<string, string> = {
  power_outage: 'Mất điện',
  network_outage: 'Rớt mạng',
  equipment_failure: 'Hỏng thiết bị',
  facility_issue: 'Cơ sở vật chất',
  teacher_unavailable: 'Giáo viên không dạy được',
  room_or_link_change: 'Đổi phòng / link học',
  other: 'Khác',
};
const SEVERITY_LABELS: Record<string, string> = {
  low: 'Thấp',
  medium: 'Trung bình',
  high: 'Cao',
  critical: 'Nghiêm trọng',
};
const SEVERITY_COLORS: Record<string, 'neutral' | 'info' | 'warning' | 'error'> = {
  low: 'neutral',
  medium: 'info',
  high: 'warning',
  critical: 'error',
};
const STATUS_LABELS: Record<string, string> = {
  open: 'Mới ghi nhận',
  in_progress: 'Đang xử lý',
  resolved: 'Đã xử lý',
  closed: 'Đã đóng',
};
const STATUS_COLORS: Record<string, 'error' | 'warning' | 'success' | 'neutral'> = {
  open: 'error',
  in_progress: 'warning',
  resolved: 'success',
  closed: 'neutral',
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

async function loadIncidents() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage),
    });
    if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
    if (severityFilter.value !== 'all') params.set('severity', severityFilter.value);
    if (categoryFilter.value !== 'all') params.set('category', categoryFilter.value);
    const result = await api.getPage<SessionIncident>(
      `/api/v1/coordinator/incidents?${params.toString()}`,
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

async function loadSummary() {
  try {
    summary.value = await api.get<IncidentSummary>(
      '/api/v1/coordinator/incidents/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function reload() {
  await Promise.all([loadIncidents(), loadSummary()]);
}

// --- Report form ------------------------------------------------------
// Class -> session picker like the attendance page; classes and
// sessions load one page of 100, the backend re-checks scope.
const classes = ref<Class[]>([]);
const sessions = ref<ClassSession[]>([]);
const sessionsLoading = ref(false);
const submitting = ref(false);

const form = reactive({
  classId: '',
  sessionId: '',
  category: 'power_outage' as IncidentCategory,
  severity: 'medium' as IncidentSeverity,
  description: '',
  immediateAction: '',
});

const classOptions = computed(() =>
  classes.value.map((cls) => ({ label: `${cls.code} — ${cls.name}`, value: cls.id })),
);
const sessionOptions = computed(() =>
  sessions.value
    .filter((session) => session.status !== 'cancelled')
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

async function submitIncident() {
  if (submitting.value) return;
  if (!form.sessionId || !form.description.trim()) {
    toast.add({
      title: 'Chọn buổi học và mô tả sự cố trước khi ghi nhận.',
      color: 'error',
    });
    return;
  }
  submitting.value = true;
  try {
    const body: CreateIncidentRequest = {
      category: form.category,
      severity: form.severity,
      description: form.description.trim(),
      immediateAction: form.immediateAction.trim() || null,
    };
    await api.post<SessionIncident>(
      `/api/v1/coordinator/sessions/${form.sessionId}/incidents`,
      body,
    );
    toast.add({
      title: 'Đã ghi nhận sự cố, đang chờ bộ phận vận hành xử lý.',
      color: 'success',
    });
    form.description = '';
    form.immediateAction = '';
    statusFilter.value = 'all';
    page.value = 1;
    await reload();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

// --- Handling ---------------------------------------------------------
const resolutionNotes = reactive<Record<string, string>>({});
const handlingId = ref<string | null>(null);

const NEXT_STATUSES: Record<string, { label: string; value: IncidentStatus }[]> = {
  open: [
    { label: 'Nhận xử lý', value: 'in_progress' },
    { label: 'Đã xử lý', value: 'resolved' },
  ],
  in_progress: [{ label: 'Đã xử lý', value: 'resolved' }],
  resolved: [
    { label: 'Đóng sự cố', value: 'closed' },
    { label: 'Mở lại', value: 'in_progress' },
  ],
  closed: [],
};

async function handle(item: SessionIncident, status: IncidentStatus) {
  if (handlingId.value) return;
  handlingId.value = item.id;
  try {
    const body: UpdateIncidentRequest = {
      status,
      resolutionNote: resolutionNotes[item.id]?.trim() || null,
    };
    await api.put<SessionIncident>(`/api/v1/coordinator/incidents/${item.id}`, body);
    toast.add({
      title: `Sự cố đã chuyển sang trạng thái ${STATUS_LABELS[status] ?? status}.`,
      color: 'success',
    });
    delete resolutionNotes[item.id];
    await reload();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    handlingId.value = null;
  }
}

watch(page, loadIncidents);
watch([statusFilter, severityFilter, categoryFilter], () => {
  page.value = 1;
  void loadIncidents();
});
watch(() => form.classId, loadSessions);
onMounted(() => {
  void reload();
  void loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Sự cố buổi học</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Nhật ký sự cố vận hành từng buổi học: mất điện, rớt mạng, hỏng thiết bị, giáo viên ốm
        giữa buổi, đổi phòng/link học khẩn. Ghi kèm giải pháp xử lý tức thời và mức độ nghiêm
        trọng để báo cáo Ban Giám đốc và bộ phận Kỹ thuật; thông báo đổi phòng/link cho cả lớp
        vẫn phát bằng broadcast khẩn ở bảng ca học hôm nay.
      </p>
    </div>

    <div v-if="summary" class="grid gap-3 sm:grid-cols-3">
      <UCard>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">Tổng số sự cố</p>
        <p class="mt-1 text-2xl font-semibold">{{ summary.total }}</p>
      </UCard>
      <UCard>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">Chưa xử lý xong</p>
        <p class="mt-1 text-2xl font-semibold">{{ summary.unresolved }}</p>
      </UCard>
      <UCard>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Nghiêm trọng chưa xử lý xong
        </p>
        <p class="mt-1 text-2xl font-semibold text-error">
          {{ summary.criticalUnresolved }}
        </p>
      </UCard>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Ghi nhận sự cố mới</h2>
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
          <UFormField label="Buổi học">
            <USelect
              v-model="form.sessionId"
              :items="sessionOptions"
              :loading="sessionsLoading"
              placeholder="Chọn buổi học xảy ra sự cố"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Loại sự cố">
            <USelect
              v-model="form.category"
              :items="[
                { label: 'Mất điện', value: 'power_outage' },
                { label: 'Rớt mạng', value: 'network_outage' },
                { label: 'Hỏng thiết bị', value: 'equipment_failure' },
                { label: 'Cơ sở vật chất', value: 'facility_issue' },
                { label: 'Giáo viên không dạy được', value: 'teacher_unavailable' },
                { label: 'Đổi phòng / link học', value: 'room_or_link_change' },
                { label: 'Khác', value: 'other' },
              ]"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Mức độ nghiêm trọng">
            <USelect
              v-model="form.severity"
              :items="[
                { label: 'Thấp', value: 'low' },
                { label: 'Trung bình', value: 'medium' },
                { label: 'Cao', value: 'high' },
                { label: 'Nghiêm trọng', value: 'critical' },
              ]"
              class="w-full"
            />
          </UFormField>
        </div>
        <UFormField label="Mô tả sự cố" hint="Tối đa 2000 ký tự">
          <UTextarea
            v-model="form.description"
            class="w-full"
            :rows="2"
            placeholder="Ví dụ: Mất điện toàn bộ tầng 2 lúc 19:15, lớp phải dừng 20 phút."
          />
        </UFormField>
        <UFormField label="Giải pháp xử lý tức thời" hint="Tuỳ chọn, tối đa 1000 ký tự">
          <UTextarea
            v-model="form.immediateAction"
            class="w-full"
            :rows="2"
            placeholder="Ví dụ: Chuyển lớp sang phòng 301 và phát broadcast đổi phòng cho học viên."
          />
        </UFormField>
        <UButton icon="i-lucide-siren" :loading="submitting" @click="submitIncident">
          Ghi nhận sự cố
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
        <UButton size="sm" variant="soft" @click="reload">Thử lại</UButton>
      </template>
    </UAlert>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Trạng thái">
        <USelect
          v-model="statusFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            { label: 'Mới ghi nhận', value: 'open' },
            { label: 'Đang xử lý', value: 'in_progress' },
            { label: 'Đã xử lý', value: 'resolved' },
            { label: 'Đã đóng', value: 'closed' },
          ]"
          class="w-44"
        />
      </UFormField>
      <UFormField label="Mức độ">
        <USelect
          v-model="severityFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            { label: 'Thấp', value: 'low' },
            { label: 'Trung bình', value: 'medium' },
            { label: 'Cao', value: 'high' },
            { label: 'Nghiêm trọng', value: 'critical' },
          ]"
          class="w-44"
        />
      </UFormField>
      <UFormField label="Loại sự cố">
        <USelect
          v-model="categoryFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            { label: 'Mất điện', value: 'power_outage' },
            { label: 'Rớt mạng', value: 'network_outage' },
            { label: 'Hỏng thiết bị', value: 'equipment_failure' },
            { label: 'Cơ sở vật chất', value: 'facility_issue' },
            { label: 'Giáo viên không dạy được', value: 'teacher_unavailable' },
            { label: 'Đổi phòng / link học', value: 'room_or_link_change' },
            { label: 'Khác', value: 'other' },
          ]"
          class="w-52"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="reload">
        Làm mới
      </UButton>
      <UBadge color="neutral" variant="soft">{{ total }} sự cố</UBadge>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-24" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-siren" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có sự cố nào theo bộ lọc này</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Sự cố buổi học mới ghi nhận sẽ xuất hiện ở đây để vận hành xử lý.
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
                  <UBadge color="info" variant="soft">
                    {{ CATEGORY_LABELS[item.category] ?? item.category }}
                  </UBadge>
                  <UBadge :color="SEVERITY_COLORS[item.severity] ?? 'neutral'" variant="soft">
                    {{ SEVERITY_LABELS[item.severity] ?? item.severity }}
                  </UBadge>
                  <UBadge :color="STATUS_COLORS[item.status] ?? 'neutral'" variant="soft">
                    {{ STATUS_LABELS[item.status] ?? item.status }}
                  </UBadge>
                  <span class="font-medium">{{ item.classCode }} — {{ item.className }}</span>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Buổi {{ formatDateTime(item.sessionStartsAt) }}
                  <template v-if="item.sessionTopic">· {{ item.sessionTopic }}</template>
                  <template v-if="item.roomCode">
                    · phòng {{ item.roomCode
                    }}<template v-if="item.roomName"> ({{ item.roomName }})</template>
                  </template>
                </p>
                <p class="mt-1 text-sm whitespace-pre-line">{{ item.description }}</p>
                <p v-if="item.immediateAction" class="mt-1 text-sm">
                  <span class="font-medium">Xử lý tức thời:</span> {{ item.immediateAction }}
                </p>
                <p v-if="item.resolutionNote" class="mt-1 text-sm">
                  <span class="font-medium">Kết quả xử lý:</span> {{ item.resolutionNote }}
                </p>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Xảy ra {{ formatDateTime(item.occurredAt) }}
                  <template v-if="item.reportedByName">
                    · ghi nhận bởi {{ item.reportedByName }}
                  </template>
                  <template v-if="item.resolvedAt">
                    · {{ STATUS_LABELS[item.status] ?? item.status }}
                    {{ formatDateTime(item.resolvedAt) }}
                    <template v-if="item.resolvedByName">bởi {{ item.resolvedByName }}</template>
                  </template>
                </p>
              </div>
              <div
                v-if="canHandle && (NEXT_STATUSES[item.status]?.length ?? 0) > 0"
                class="flex w-full flex-col gap-2 sm:w-64"
              >
                <UInput
                  v-model="resolutionNotes[item.id]"
                  placeholder="Ghi chú xử lý (bắt buộc khi đã xử lý/đóng)"
                  class="w-full"
                />
                <div class="flex flex-wrap gap-2">
                  <UButton
                    v-for="next in NEXT_STATUSES[item.status]"
                    :key="next.value"
                    size="sm"
                    variant="soft"
                    :loading="handlingId === item.id"
                    @click="handle(item, next.value)"
                  >
                    {{ next.label }}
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
