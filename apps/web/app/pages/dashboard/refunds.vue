<script setup lang="ts">
import type {
  CourseOrder,
  CourseRefund,
  RefundPolicy,
  RefundStatus,
} from '@lms/api-client';

// Tuition refunds (phase 8, ADR-0012): SUPER_ADMIN and
// ACADEMIC_MANAGER create refund requests on paid course
// orders, decide each other's requests (the requester
// never approves, rejects or pays out their own) and
// record the manual payout, which withdraws the course
// enrollment. SUPER_ADMIN alone sets the per-center
// administrative fee deducted from a partial-study
// refund; a before-start refund is always 100%. The
// backend permission and four-eyes checks stay the final
// gate; buttons here only mirror them.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isFinance = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const isSuperAdmin = computed(() => auth.roles.includes('SUPER_ADMIN'));

const STATUS_LABELS: Record<RefundStatus, string> = {
  pending: 'Chờ duyệt',
  approved: 'Đã duyệt, chờ chi trả',
  rejected: 'Đã từ chối',
  paid: 'Đã chi trả',
};

function statusColor(status: RefundStatus): 'success' | 'warning' | 'error' | 'neutral' {
  if (status === 'paid') return 'success';
  if (status === 'pending') return 'warning';
  if (status === 'rejected') return 'error';
  return 'neutral';
}

function formatVnd(value: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(value)} ₫`;
}

function formatDateTime(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

// --- Refund policy (administrative fee) -----------------------------------
const policy = ref<RefundPolicy | null>(null);
const policyFee = ref(0);
const policySaving = ref(false);

async function loadPolicy() {
  try {
    policy.value = await api.get<RefundPolicy>('/api/v1/refund-policy');
    policyFee.value = policy.value.adminFeeVnd;
  } catch (error) {
    notifyError(error);
  }
}

async function savePolicy() {
  policySaving.value = true;
  try {
    policy.value = await api.put<RefundPolicy>('/api/v1/refund-policy', {
      adminFeeVnd: policyFee.value,
    });
    toast.add({ title: 'Đã lưu phí hành chính hoàn học phí.', color: 'success' });
  } catch (error) {
    notifyError(error);
  } finally {
    policySaving.value = false;
  }
}

// --- Paid orders for the create form --------------------------------------
const paidOrders = ref<CourseOrder[]>([]);
const orderOptions = computed(() =>
  paidOrders.value.map((order) => ({
    label: `${order.orderCode} — ${order.studentName} — ${order.courseCode} ${order.courseName} (${formatVnd(order.finalAmountVnd)})`,
    value: order.id,
  })),
);

async function loadPaidOrders() {
  try {
    const result = await api.getPage<CourseOrder>(
      '/api/v1/course-orders?status=paid&page=1&perPage=100',
    );
    paidOrders.value = result.items;
  } catch {
    paidOrders.value = [];
  }
}

// --- Create refund request -------------------------------------------------
const createForm = reactive({
  orderId: '',
  attendedSessions: 0,
  reason: '',
});
const creating = ref(false);

async function createRefund() {
  if (!createForm.orderId) {
    toast.add({ title: 'Hãy chọn đơn đã thanh toán cần hoàn.', color: 'error' });
    return;
  }
  creating.value = true;
  try {
    await api.post<CourseRefund>(
      `/api/v1/course-orders/${createForm.orderId}/refunds`,
      {
        attendedSessions: createForm.attendedSessions,
        reason: createForm.reason,
      },
    );
    toast.add({
      title: 'Đã tạo yêu cầu hoàn học phí, chờ người thứ hai duyệt.',
      color: 'success',
    });
    createForm.orderId = '';
    createForm.attendedSessions = 0;
    createForm.reason = '';
    page.value = 1;
    await loadRefunds();
  } catch (error) {
    notifyError(error);
  } finally {
    creating.value = false;
  }
}

// --- Refund list -----------------------------------------------------------
const refunds = ref<CourseRefund[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const perPageOptions = [
  { label: '20 dòng/trang', value: 20 },
  { label: '50 dòng/trang', value: 50 },
  { label: '100 dòng/trang', value: 100 },
];
const statusFilter = ref('');
const statusOptions = [
  { label: 'Mọi trạng thái', value: '' },
  ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value })),
];
const loading = ref(false);
const loadError = ref<string | null>(null);

async function loadRefunds() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage.value),
    });
    if (statusFilter.value) params.set('status', statusFilter.value);
    const result = await api.getPage<CourseRefund>(`/api/v1/refunds?${params.toString()}`);
    refunds.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
    refunds.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}
watch([statusFilter, perPage], () => {
  page.value = 1;
  loadRefunds();
});
watch(page, loadRefunds);

// --- Decide / pay out -------------------------------------------------------
const actingId = ref<string | null>(null);
const decisionNote = ref('');
const payoutMethod = ref<'bank_transfer' | 'cash'>('bank_transfer');
const payoutReference = ref('');
const payoutMethodOptions = [
  { label: 'Chuyển khoản ngân hàng', value: 'bank_transfer' },
  { label: 'Tiền mặt', value: 'cash' },
];

function isMine(refund: CourseRefund): boolean {
  return refund.requestedById === auth.user?.id;
}

async function decide(refund: CourseRefund, action: 'approve' | 'reject') {
  actingId.value = refund.id;
  try {
    await api.post<CourseRefund>(`/api/v1/refunds/${refund.id}/${action}`, {
      note: decisionNote.value.trim() || null,
    });
    toast.add({
      title: action === 'approve' ? 'Đã duyệt yêu cầu hoàn.' : 'Đã từ chối yêu cầu hoàn.',
      color: 'success',
    });
    decisionNote.value = '';
    await loadRefunds();
  } catch (error) {
    notifyError(error);
  } finally {
    actingId.value = null;
  }
}

async function markPaid(refund: CourseRefund) {
  actingId.value = refund.id;
  try {
    await api.post<CourseRefund>(`/api/v1/refunds/${refund.id}/mark-paid`, {
      payoutMethod: payoutMethod.value,
      payoutReference: payoutReference.value.trim() || null,
    });
    toast.add({
      title: 'Đã ghi nhận chi trả hoàn học phí, quyền học khoá đã thu hồi.',
      color: 'success',
    });
    payoutReference.value = '';
    await loadRefunds();
  } catch (error) {
    notifyError(error);
  } finally {
    actingId.value = null;
  }
}

onMounted(() => {
  if (!isFinance.value) return;
  loadPolicy();
  loadPaidOrders();
  loadRefunds();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hoàn học phí</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Trước khai giảng hoàn 100% học phí; đã học một phần hoàn theo buổi chưa học trừ phí
        hành chính của trung tâm. Người tạo yêu cầu không tự duyệt hay chi trả được — cần
        người thứ hai xử lý.
      </p>
    </div>

    <UAlert
      v-if="!isFinance"
      color="warning"
      variant="subtle"
      title="Không có quyền truy cập"
      description="Hoàn học phí chỉ dành cho quản trị trung tâm và quản lý học vụ."
    />

    <template v-else>
      <div class="grid gap-6 lg:grid-cols-2">
        <UCard>
          <h2 class="text-lg font-semibold tracking-tight">Tạo yêu cầu hoàn</h2>
          <div class="mt-4 space-y-4">
            <UFormField label="Đơn đã thanh toán">
              <USelect
                v-model="createForm.orderId"
                :items="orderOptions"
                placeholder="Chọn đơn cần hoàn"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Số buổi đã học"
              hint="0 = chưa khai giảng, hoàn 100% không trừ phí"
            >
              <UInput
                v-model.number="createForm.attendedSessions"
                type="number"
                min="0"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Lý do hoàn">
              <UTextarea v-model="createForm.reason" class="w-full" />
            </UFormField>
            <UButton :loading="creating" @click="createRefund">Tạo yêu cầu hoàn</UButton>
          </div>
        </UCard>

        <UCard>
          <h2 class="text-lg font-semibold tracking-tight">Phí hành chính</h2>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Trừ vào khoản hoàn khi học viên đã học một phần; không áp dụng khi chưa khai
            giảng. Yêu cầu đang chờ duyệt giữ mức phí tại thời điểm tạo.
          </p>
          <div class="mt-4 space-y-4">
            <UFormField label="Phí hành chính (VNĐ)">
              <UInput
                v-model.number="policyFee"
                type="number"
                min="0"
                :disabled="!isSuperAdmin"
                class="w-full"
              />
            </UFormField>
            <UButton v-if="isSuperAdmin" :loading="policySaving" @click="savePolicy">
              Lưu phí hành chính
            </UButton>
            <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
              Chỉ quản trị trung tâm mới sửa được phí này.
            </p>
          </div>
        </UCard>
      </div>

      <UCard :ui="{ body: 'p-0 sm:p-0' }">
        <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
          <h2 class="text-lg font-semibold tracking-tight">Yêu cầu hoàn học phí</h2>
          <div class="flex gap-2">
            <USelect v-model="statusFilter" :items="statusOptions" class="w-52" />
            <USelect v-model="perPage" :items="perPageOptions" class="w-40" />
          </div>
        </div>

        <div class="grid gap-3 px-4 pb-3 sm:grid-cols-3">
          <UFormField label="Ghi chú duyệt / lý do từ chối">
            <UInput v-model="decisionNote" class="w-full" />
          </UFormField>
          <UFormField label="Hình thức chi trả">
            <USelect v-model="payoutMethod" :items="payoutMethodOptions" class="w-full" />
          </UFormField>
          <UFormField label="Mã giao dịch / biên nhận chi trả">
            <UInput v-model="payoutReference" class="w-full" />
          </UFormField>
        </div>

        <UAlert
          v-if="loadError"
          class="mx-4 mb-4"
          color="error"
          variant="subtle"
          title="Không tải được danh sách hoàn học phí"
          :description="loadError"
        />
        <div v-else-if="loading" class="px-4 py-8 text-center text-sm text-neutral-500">
          Đang tải danh sách hoàn học phí…
        </div>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead>
              <tr class="border-y border-neutral-200 dark:border-neutral-800">
                <th class="px-4 py-2 font-medium">Mã hoàn / đơn</th>
                <th class="px-4 py-2 font-medium">Học viên / khoá</th>
                <th class="px-4 py-2 font-medium">Buổi đã học</th>
                <th class="px-4 py-2 font-medium">Số tiền hoàn</th>
                <th class="px-4 py-2 font-medium">Trạng thái</th>
                <th class="px-4 py-2 font-medium">Người tạo / duyệt / chi trả</th>
                <th class="px-4 py-2 font-medium">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="refunds.length === 0">
                <td
                  colspan="7"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Chưa có yêu cầu hoàn học phí nào.
                </td>
              </tr>
              <tr
                v-for="refund in refunds"
                :key="refund.id"
                class="border-b border-neutral-100 dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <div class="font-medium">{{ refund.refundCode }}</div>
                  <div class="text-neutral-500">Đơn {{ refund.orderCode }}</div>
                  <div class="text-neutral-500">{{ formatDateTime(refund.createdAt) }}</div>
                </td>
                <td class="px-4 py-3">
                  <div>{{ refund.studentName }}</div>
                  <div class="text-neutral-500">
                    {{ refund.courseCode }} — {{ refund.courseName }}
                  </div>
                  <div class="text-neutral-500">{{ refund.reason }}</div>
                </td>
                <td class="px-4 py-3">
                  {{ refund.attendedSessions }}/{{ refund.totalSessions }} buổi
                </td>
                <td class="px-4 py-3">
                  <div class="font-medium">{{ formatVnd(refund.refundAmountVnd) }}</div>
                  <div class="text-neutral-500">
                    Gốc {{ formatVnd(refund.grossRefundVnd) }} − phí
                    {{ formatVnd(refund.adminFeeVnd) }}
                  </div>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="statusColor(refund.status)" variant="subtle">
                    {{ STATUS_LABELS[refund.status] }}
                  </UBadge>
                  <div v-if="refund.decisionNote" class="mt-1 text-neutral-500">
                    {{ refund.decisionNote }}
                  </div>
                  <div v-if="refund.payoutReference" class="mt-1 text-neutral-500">
                    {{ refund.payoutReference }}
                  </div>
                </td>
                <td class="px-4 py-3">
                  <div>Tạo: {{ refund.requestedByName }}</div>
                  <div v-if="refund.decidedByName" class="text-neutral-500">
                    Duyệt: {{ refund.decidedByName }}
                  </div>
                  <div v-if="refund.paidByName" class="text-neutral-500">
                    Chi trả: {{ refund.paidByName }} · {{ formatDateTime(refund.paidAt) }}
                  </div>
                </td>
                <td class="px-4 py-3">
                  <div v-if="isMine(refund) && refund.status !== 'paid' && refund.status !== 'rejected'" class="text-neutral-500">
                    Chờ người thứ hai xử lý
                  </div>
                  <div v-else class="flex flex-wrap gap-2">
                    <UButton
                      v-if="refund.status === 'pending'"
                      size="sm"
                      :loading="actingId === refund.id"
                      @click="decide(refund, 'approve')"
                    >
                      Duyệt
                    </UButton>
                    <UButton
                      v-if="refund.status === 'pending'"
                      size="sm"
                      color="error"
                      variant="subtle"
                      :loading="actingId === refund.id"
                      @click="decide(refund, 'reject')"
                    >
                      Từ chối
                    </UButton>
                    <UButton
                      v-if="refund.status === 'approved'"
                      size="sm"
                      :loading="actingId === refund.id"
                      @click="markPaid(refund)"
                    >
                      Ghi nhận chi trả
                    </UButton>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div
          v-if="total > perPage"
          class="flex justify-end border-t border-neutral-200 px-4 py-3 dark:border-neutral-800"
        >
          <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
        </div>
      </UCard>
    </template>
  </div>
</template>
