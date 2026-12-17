<script setup lang="ts">
import type {
  ApproveTransferRequest,
  Class,
  ClassEnrollment,
  ClassStudentsResponse,
  CreateTransferRequest,
  TransferRequest,
  TransferRequestType,
} from '@lms/api-client';

// Class transfers and deferrals (phase 5, issue #9,
// FR-COORD-TRANS-01): the coordinator proposes a transfer to
// another class or a deferral of at most 6 months for one active
// enrollment; an academic manager (or super admin) other than the
// proposer approves or rejects. Approval applies the move/pause
// to the enrollment on the backend in one transaction.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const items = ref<TransferRequest[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const loading = ref(true);
const loadError = ref<string | null>(null);
const statusFilter = ref('pending');
const typeFilter = ref('all');

const canReview = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

const TYPE_LABELS: Record<string, string> = {
  transfer: 'Chuyển lớp',
  deferral: 'Bảo lưu',
};
const STATUS_LABELS: Record<string, string> = {
  pending: 'Chờ duyệt',
  approved: 'Đã duyệt',
  rejected: 'Đã từ chối',
};
const STATUS_COLORS: Record<string, 'warning' | 'success' | 'error'> = {
  pending: 'warning',
  approved: 'success',
  rejected: 'error',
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

function formatDate(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(`${value}T00:00:00+07:00`));
}

function formatVnd(value: number): string {
  return new Intl.NumberFormat('vi-VN').format(value);
}

async function loadRequests() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage),
    });
    if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
    if (typeFilter.value !== 'all') params.set('requestType', typeFilter.value);
    const result = await api.getPage<TransferRequest>(
      `/api/v1/coordinator/transfers?${params.toString()}`,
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

// --- Create form ------------------------------------------------------
// Source class -> active roster -> enrollment; target class from the
// same class list. Classes load one page of 100 like the other
// staff pickers; the backend re-checks seats and scope anyway.
const classes = ref<Class[]>([]);
const roster = ref<ClassEnrollment[]>([]);
const rosterLoading = ref(false);
const submitting = ref(false);

const form = reactive({
  requestType: 'transfer' as TransferRequestType,
  sourceClassId: '',
  sourceEnrollmentId: '',
  targetClassId: '',
  reason: '',
  deferralStartDate: '',
  deferralEndDate: '',
});

const classOptions = computed(() =>
  classes.value
    .filter((cls) => cls.status === 'planned' || cls.status === 'ongoing')
    .map((cls) => ({ label: `${cls.code} — ${cls.name}`, value: cls.id })),
);
const targetClassOptions = computed(() =>
  classOptions.value.filter((option) => option.value !== form.sourceClassId),
);
const rosterOptions = computed(() =>
  roster.value
    .filter((enrollment) => enrollment.status === 'active')
    .map((enrollment) => ({
      label: `${enrollment.studentName} (${enrollment.studentEmail})`,
      value: enrollment.id,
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

async function loadRoster() {
  roster.value = [];
  form.sourceEnrollmentId = '';
  if (!form.sourceClassId) return;
  rosterLoading.value = true;
  try {
    const result = await api.getWithMeta<ClassStudentsResponse>(
      `/api/v1/classes/${form.sourceClassId}/students?page=1&perPage=100&status=active`,
    );
    roster.value = result.data.students;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    rosterLoading.value = false;
  }
}

async function submitRequest() {
  if (submitting.value) return;
  if (!form.sourceEnrollmentId || !form.reason.trim()) {
    toast.add({
      title: 'Chọn học viên đang học và nhập lý do trước khi gửi đơn.',
      color: 'error',
    });
    return;
  }
  if (form.requestType === 'transfer' && !form.targetClassId) {
    toast.add({ title: 'Chọn lớp đích cho đơn chuyển lớp.', color: 'error' });
    return;
  }
  if (
    form.requestType === 'deferral' &&
    (!form.deferralStartDate || !form.deferralEndDate)
  ) {
    toast.add({ title: 'Chọn ngày bắt đầu và kết thúc bảo lưu (tối đa 6 tháng).', color: 'error' });
    return;
  }
  submitting.value = true;
  try {
    const body: CreateTransferRequest = {
      requestType: form.requestType,
      sourceEnrollmentId: form.sourceEnrollmentId,
      targetClassId: form.requestType === 'transfer' ? form.targetClassId : null,
      reason: form.reason.trim(),
      deferralStartDate: form.requestType === 'deferral' ? form.deferralStartDate : null,
      deferralEndDate: form.requestType === 'deferral' ? form.deferralEndDate : null,
    };
    await api.post<TransferRequest>('/api/v1/coordinator/transfers', body);
    toast.add({
      title: 'Đã tiếp nhận đơn, đang chờ quản lý đào tạo duyệt.',
      color: 'success',
    });
    form.reason = '';
    form.targetClassId = '';
    form.deferralStartDate = '';
    form.deferralEndDate = '';
    statusFilter.value = 'pending';
    page.value = 1;
    await loadRequests();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

// --- Review -----------------------------------------------------------
const reviewNotes = reactive<Record<string, string>>({});
const reviewingId = ref<string | null>(null);

function isOwnRequest(item: TransferRequest): boolean {
  return item.requestedBy !== null && item.requestedBy === auth.user?.id;
}

async function review(item: TransferRequest, decision: 'approve' | 'reject') {
  if (reviewingId.value) return;
  reviewingId.value = item.id;
  try {
    const body: ApproveTransferRequest = {
      decision,
      reviewNote: reviewNotes[item.id]?.trim() || null,
    };
    await api.put<TransferRequest>(
      `/api/v1/coordinator/transfers/${item.id}/approve`,
      body,
    );
    toast.add({
      title:
        decision === 'approve'
          ? item.requestType === 'transfer'
            ? 'Đã duyệt chuyển lớp, học viên đã sang lớp đích.'
            : 'Đã duyệt bảo lưu, ghi danh đã tạm dừng.'
          : 'Đã từ chối đơn.',
      color: 'success',
    });
    delete reviewNotes[item.id];
    await loadRequests();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    reviewingId.value = null;
  }
}

watch(page, loadRequests);
watch([statusFilter, typeFilter], () => {
  page.value = 1;
  void loadRequests();
});
watch(() => form.sourceClassId, loadRoster);
onMounted(() => {
  void loadRequests();
  void loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Chuyển lớp &amp; bảo lưu</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Tiếp nhận đơn chuyển lớp (sang ca/giảng viên khác) hoặc bảo lưu tối đa 6 tháng. Hệ thống tự
        tính số buổi đã học và học phí còn bảo lưu theo học phí tham chiếu của khoá; quản lý đào tạo
        (khác người đề xuất) duyệt ở cấp hai.
      </p>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Tiếp nhận đơn mới</h2>
      </template>
      <div class="space-y-4">
        <div class="grid gap-3 sm:grid-cols-2">
          <UFormField label="Loại đơn">
            <USelect
              v-model="form.requestType"
              :items="[
                { label: 'Chuyển lớp', value: 'transfer' },
                { label: 'Bảo lưu (tối đa 6 tháng)', value: 'deferral' },
              ]"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Lớp hiện tại">
            <USelect
              v-model="form.sourceClassId"
              :items="classOptions"
              placeholder="Chọn lớp đang học"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Học viên đang học">
            <USelect
              v-model="form.sourceEnrollmentId"
              :items="rosterOptions"
              :loading="rosterLoading"
              placeholder="Chọn học viên"
              class="w-full"
            />
          </UFormField>
          <UFormField v-if="form.requestType === 'transfer'" label="Lớp đích">
            <USelect
              v-model="form.targetClassId"
              :items="targetClassOptions"
              placeholder="Chọn lớp muốn chuyển tới"
              class="w-full"
            />
          </UFormField>
          <template v-else>
            <UFormField label="Bảo lưu từ ngày">
              <UInput v-model="form.deferralStartDate" type="date" class="w-full" />
            </UFormField>
            <UFormField label="Bảo lưu đến ngày">
              <UInput v-model="form.deferralEndDate" type="date" class="w-full" />
            </UFormField>
          </template>
        </div>
        <UFormField label="Lý do" hint="Tối đa 1000 ký tự">
          <UTextarea
            v-model="form.reason"
            class="w-full"
            :rows="2"
            placeholder="Ví dụ: Học viên đổi ca làm, xin chuyển sang lớp tối / xin bảo lưu vì lý do sức khoẻ."
          />
        </UFormField>
        <UButton icon="i-lucide-send" :loading="submitting" @click="submitRequest">
          Gửi đơn chờ duyệt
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
      <UFormField label="Trạng thái">
        <USelect
          v-model="statusFilter"
          :items="[
            { label: 'Chờ duyệt', value: 'pending' },
            { label: 'Đã duyệt', value: 'approved' },
            { label: 'Đã từ chối', value: 'rejected' },
            { label: 'Tất cả', value: 'all' },
          ]"
          class="w-44"
        />
      </UFormField>
      <UFormField label="Loại đơn">
        <USelect
          v-model="typeFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            { label: 'Chuyển lớp', value: 'transfer' },
            { label: 'Bảo lưu', value: 'deferral' },
          ]"
          class="w-44"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadRequests">
        Làm mới
      </UButton>
      <UBadge color="neutral" variant="soft">{{ total }} đơn</UBadge>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-24" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-arrow-left-right" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có đơn nào theo bộ lọc này</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Đơn chuyển lớp/bảo lưu mới tiếp nhận sẽ xuất hiện ở đây để duyệt.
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
                    {{ TYPE_LABELS[item.requestType] ?? item.requestType }}
                  </UBadge>
                  <UBadge :color="STATUS_COLORS[item.status] ?? 'neutral'" variant="soft">
                    {{ STATUS_LABELS[item.status] ?? item.status }}
                  </UBadge>
                  <span class="font-medium">{{ item.studentName }}</span>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  {{ item.sourceClassCode }} — {{ item.sourceClassName }}
                  <template v-if="item.requestType === 'transfer'">
                    → {{ item.targetClassCode }} — {{ item.targetClassName }}
                  </template>
                  <template
                    v-else-if="item.deferralStartDate && item.deferralEndDate"
                  >
                    · bảo lưu {{ formatDate(item.deferralStartDate) }} –
                    {{ formatDate(item.deferralEndDate) }}
                  </template>
                </p>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Đã học {{ item.sessionsAttended
                  }}<template v-if="item.totalSessions">/{{ item.totalSessions }}</template>
                  buổi
                  <template v-if="item.reservedCreditVnd !== null">
                    · học phí còn bảo lưu ước tính {{ formatVnd(item.reservedCreditVnd) }} ₫
                  </template>
                  <template v-else>· khoá chưa có học phí tham chiếu để tính bảo lưu</template>
                </p>
                <p class="mt-1 text-sm whitespace-pre-line">
                  <span class="font-medium">Lý do:</span> {{ item.reason }}
                </p>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Đề xuất {{ formatDateTime(item.createdAt) }}
                  <template v-if="item.requestedByName">bởi {{ item.requestedByName }}</template>
                  <template v-if="item.reviewedAt">
                    · {{ STATUS_LABELS[item.status] ?? item.status }}
                    {{ formatDateTime(item.reviewedAt) }}
                    <template v-if="item.reviewedByName">bởi {{ item.reviewedByName }}</template>
                  </template>
                </p>
                <p v-if="item.reviewNote" class="mt-1 text-sm">
                  <span class="font-medium">Ghi chú duyệt:</span> {{ item.reviewNote }}
                </p>
              </div>
              <div
                v-if="item.status === 'pending' && canReview && !isOwnRequest(item)"
                class="flex w-full flex-col gap-2 sm:w-64"
              >
                <UInput
                  v-model="reviewNotes[item.id]"
                  placeholder="Ghi chú duyệt (tuỳ chọn)"
                  class="w-full"
                />
                <div class="flex gap-2">
                  <UButton
                    size="sm"
                    icon="i-lucide-check"
                    :loading="reviewingId === item.id"
                    @click="review(item, 'approve')"
                  >
                    Duyệt
                  </UButton>
                  <UButton
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-x"
                    :loading="reviewingId === item.id"
                    @click="review(item, 'reject')"
                  >
                    Từ chối
                  </UButton>
                </div>
              </div>
              <UBadge
                v-else-if="item.status === 'pending' && isOwnRequest(item)"
                color="neutral"
                variant="soft"
              >
                Đơn của bạn — chờ người khác duyệt
              </UBadge>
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
