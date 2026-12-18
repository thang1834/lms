<script setup lang="ts">
import type {
  CreateInvoiceRequest,
  DebtSummary,
  InvoiceInstallment,
  InvoiceInstallmentStatus,
  Receipt,
  ReceiptMethod,
  TuitionInvoice,
  TuitionInvoiceStatus,
} from '@lms/api-client';

// Tuition invoices, installments and debt (phase 8):
// SUPER_ADMIN, ACADEMIC_MANAGER and CLASS_COORDINATOR issue
// invoices (optionally against a course order, whose final
// amount the server snapshots); SUPER_ADMIN and
// CLASS_COORDINATOR record collections per installment,
// which issue receipts; SUPER_ADMIN and ACADEMIC_MANAGER
// void an invoice only while nothing has been collected.
// Students and parents see their own invoices and receipts.
// The backend permission checks stay the final gate; buttons
// here only mirror them.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canView = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'STUDENT', 'PARENT'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isStaff = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const canCreate = isStaff;
const canCollect = computed(() =>
  ['SUPER_ADMIN', 'CLASS_COORDINATOR'].some((role) => auth.roles.includes(role)),
);
const canVoid = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

const STATUS_LABELS: Record<TuitionInvoiceStatus, string> = {
  unpaid: 'Chưa thu',
  partially_paid: 'Thu một phần',
  paid: 'Đã thu đủ',
  void: 'Đã huỷ',
};

const INSTALLMENT_STATUS_LABELS: Record<InvoiceInstallmentStatus, string> = {
  unpaid: 'Chưa thu',
  partially_paid: 'Thu một phần',
  paid: 'Đã thu đủ',
  overdue: 'Quá hạn',
};

const METHOD_LABELS: Record<ReceiptMethod, string> = {
  cash: 'Tiền mặt',
  bank_transfer: 'Chuyển khoản ngân hàng',
  vietqr: 'VietQR',
};
const methodOptions = Object.entries(METHOD_LABELS).map(([value, label]) => ({ label, value }));

function statusColor(
  status: TuitionInvoiceStatus | InvoiceInstallmentStatus,
): 'success' | 'warning' | 'error' | 'neutral' {
  if (status === 'paid') return 'success';
  if (status === 'overdue') return 'error';
  if (status === 'void') return 'neutral';
  return 'warning';
}

function formatVnd(value: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(value)} ₫`;
}

// Due dates arrive as YYYY-MM-DD calendar dates; anchor them
// to Vietnam time so the rendered day never shifts.
function formatDate(value: string | null): string {
  if (!value) return '—';
  const date = /^\d{4}-\d{2}-\d{2}$/.test(value)
    ? new Date(`${value}T00:00:00+07:00`)
    : new Date(value);
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(date);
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

function todayInVietnam(): string {
  // en-CA renders YYYY-MM-DD, matching the date input value.
  return new Intl.DateTimeFormat('en-CA', { timeZone: 'Asia/Ho_Chi_Minh' }).format(new Date());
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

// --- Debt summary (staff only) ---------------------------------------------
const summary = ref<DebtSummary | null>(null);
const summaryLoading = ref(false);
const summaryError = ref<string | null>(null);

async function loadSummary() {
  summaryLoading.value = true;
  summaryError.value = null;
  try {
    summary.value = await api.get<DebtSummary>('/api/v1/invoices/debt-summary');
  } catch (error) {
    summaryError.value = errorMessage(error);
    summary.value = null;
  } finally {
    summaryLoading.value = false;
  }
}

// --- Create invoice ----------------------------------------------------------
const createForm = reactive({
  studentId: '',
  courseId: '',
  orderId: '',
  title: '',
  totalAmountVnd: 0,
  installmentCount: 1,
  firstDueDate: todayInVietnam(),
  intervalDays: 30,
});
const creating = ref(false);

async function createInvoice() {
  if (!createForm.studentId.trim() || !createForm.title.trim() || !createForm.firstDueDate) {
    toast.add({ title: 'Hãy nhập mã học viên, tiêu đề và hạn kỳ đầu tiên.', color: 'error' });
    return;
  }
  if (createForm.installmentCount < 1 || createForm.installmentCount > 24) {
    toast.add({ title: 'Số kỳ trả góp phải từ 1 đến 24 kỳ.', color: 'error' });
    return;
  }
  if (createForm.intervalDays < 1) {
    toast.add({ title: 'Khoảng cách giữa các kỳ phải ít nhất 1 ngày.', color: 'error' });
    return;
  }
  const orderId = createForm.orderId.trim();
  if (!orderId && createForm.totalAmountVnd <= 0) {
    toast.add({
      title: 'Hoá đơn không gắn đơn mua khoá học cần tổng tiền lớn hơn 0.',
      color: 'error',
    });
    return;
  }
  const body: CreateInvoiceRequest = {
    studentId: createForm.studentId.trim(),
    courseId: createForm.courseId.trim() || null,
    orderId: orderId || null,
    title: createForm.title.trim(),
    // With an order the server snapshots its final amount
    // unless an explicit total overrides it.
    totalAmountVnd: createForm.totalAmountVnd > 0 ? createForm.totalAmountVnd : null,
    installmentCount: createForm.installmentCount,
    firstDueDate: createForm.firstDueDate,
    intervalDays: createForm.intervalDays,
  };
  creating.value = true;
  try {
    const created = await api.post<TuitionInvoice>('/api/v1/invoices', body);
    toast.add({ title: `Đã tạo hoá đơn ${created.invoiceCode}.`, color: 'success' });
    createForm.studentId = '';
    createForm.courseId = '';
    createForm.orderId = '';
    createForm.title = '';
    createForm.totalAmountVnd = 0;
    createForm.installmentCount = 1;
    createForm.intervalDays = 30;
    page.value = 1;
    await Promise.all([loadInvoices(), loadSummary()]);
    await openInvoice(created.id);
  } catch (error) {
    notifyError(error);
  } finally {
    creating.value = false;
  }
}

// --- Invoice list -------------------------------------------------------------
const invoices = ref<TuitionInvoice[]>([]);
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

async function loadInvoices() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage.value),
    });
    if (statusFilter.value) params.set('status', statusFilter.value);
    const result = await api.getPage<TuitionInvoice>(`/api/v1/invoices?${params.toString()}`);
    invoices.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
    invoices.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}
watch([statusFilter, perPage], () => {
  if (page.value === 1) {
    loadInvoices();
  } else {
    page.value = 1;
  }
});
watch(page, loadInvoices);

// --- Invoice detail, collections and voiding ---------------------------------
const selected = ref<TuitionInvoice | null>(null);
const detailLoading = ref(false);
const detailError = ref<string | null>(null);

async function openInvoice(id: string) {
  detailLoading.value = true;
  detailError.value = null;
  payingInstallmentId.value = null;
  confirmingVoid.value = false;
  try {
    selected.value = await api.get<TuitionInvoice>(`/api/v1/invoices/${id}`);
  } catch (error) {
    detailError.value = errorMessage(error);
    selected.value = null;
  } finally {
    detailLoading.value = false;
  }
}

const payingInstallmentId = ref<string | null>(null);
const paymentForm = reactive({
  amountVnd: 0,
  method: 'cash' as ReceiptMethod,
  reference: '',
});
const recording = ref(false);

function startPayment(installment: InvoiceInstallment) {
  payingInstallmentId.value = installment.id;
  paymentForm.amountVnd = installment.remainingAmountVnd;
  paymentForm.method = 'cash';
  paymentForm.reference = '';
}

async function recordPayment(installment: InvoiceInstallment) {
  if (!selected.value) return;
  if (paymentForm.amountVnd <= 0) {
    toast.add({ title: 'Số tiền thu phải lớn hơn 0.', color: 'error' });
    return;
  }
  if (paymentForm.amountVnd > installment.remainingAmountVnd) {
    toast.add({
      title: `Số tiền thu vượt quá số còn lại của kỳ (${formatVnd(installment.remainingAmountVnd)}).`,
      color: 'error',
    });
    return;
  }
  recording.value = true;
  try {
    const receipt = await api.post<Receipt>(
      `/api/v1/invoices/${selected.value.id}/installments/${installment.id}/payments`,
      {
        amountVnd: paymentForm.amountVnd,
        method: paymentForm.method,
        reference: paymentForm.reference.trim() || null,
      },
    );
    toast.add({
      title: `Đã ghi nhận thu ${formatVnd(receipt.amountVnd)}, biên lai ${receipt.receiptCode}.`,
      color: 'success',
    });
    payingInstallmentId.value = null;
    await Promise.all([openInvoice(selected.value.id), loadInvoices(), loadReceipts()]);
    if (isStaff.value) await loadSummary();
  } catch (error) {
    notifyError(error);
  } finally {
    recording.value = false;
  }
}

const confirmingVoid = ref(false);
const voiding = ref(false);

async function voidInvoice() {
  if (!selected.value) return;
  voiding.value = true;
  try {
    const voided = await api.post<TuitionInvoice>(`/api/v1/invoices/${selected.value.id}/void`);
    toast.add({ title: `Đã huỷ hoá đơn ${voided.invoiceCode}.`, color: 'success' });
    confirmingVoid.value = false;
    await Promise.all([openInvoice(voided.id), loadInvoices()]);
    if (isStaff.value) await loadSummary();
  } catch (error) {
    notifyError(error);
  } finally {
    voiding.value = false;
  }
}

// --- Recent receipts -----------------------------------------------------------
const receipts = ref<Receipt[]>([]);
const receiptsLoading = ref(false);
const receiptsError = ref<string | null>(null);

async function loadReceipts() {
  receiptsLoading.value = true;
  receiptsError.value = null;
  try {
    const result = await api.getPage<Receipt>('/api/v1/receipts?page=1&perPage=20');
    receipts.value = result.items;
  } catch (error) {
    receiptsError.value = errorMessage(error);
    receipts.value = [];
  } finally {
    receiptsLoading.value = false;
  }
}

onMounted(() => {
  if (!canView.value) return;
  if (isStaff.value) loadSummary();
  loadInvoices();
  loadReceipts();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hoá đơn & công nợ</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Hoá đơn học phí có thể chia thành nhiều kỳ trả góp; mỗi lần ghi nhận thu một kỳ sẽ
        phát hành một biên lai. Hoá đơn chỉ huỷ được khi chưa thu đồng nào.
      </p>
    </div>

    <UAlert
      v-if="!canView"
      color="warning"
      variant="subtle"
      title="Không có quyền truy cập"
      description="Hoá đơn & công nợ dành cho nhân sự trung tâm, học viên và phụ huynh."
    />

    <template v-else>
      <!-- Debt summary cards (staff only) -->
      <template v-if="isStaff">
        <UAlert
          v-if="summaryError"
          color="error"
          variant="subtle"
          title="Không tải được tổng công nợ"
          :description="summaryError"
        />
        <div v-else-if="summaryLoading" class="text-sm text-neutral-500">
          Đang tải tổng công nợ…
        </div>
        <div v-else-if="summary" class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <UCard>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">Tổng công nợ còn lại</p>
            <p class="mt-1 text-xl font-semibold">{{ formatVnd(summary.totalOutstandingVnd) }}</p>
            <p class="mt-1 text-sm text-neutral-500">
              {{ summary.unpaidInvoices }} hoá đơn chưa thu ·
              {{ summary.partiallyPaidInvoices }} thu một phần
            </p>
          </UCard>
          <UCard>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">Công nợ quá hạn</p>
            <p class="mt-1 text-xl font-semibold text-error">
              {{ formatVnd(summary.overdueAmountVnd) }}
            </p>
            <p class="mt-1 text-sm text-neutral-500">
              {{ summary.overdueInvoices }} hoá đơn có kỳ quá hạn
            </p>
          </UCard>
          <UCard>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">Đã thu</p>
            <p class="mt-1 text-xl font-semibold text-success">
              {{ formatVnd(summary.collectedVnd) }}
            </p>
            <p class="mt-1 text-sm text-neutral-500">
              {{ summary.paidInvoices }} hoá đơn đã thu đủ
            </p>
          </UCard>
          <UCard>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">Hoá đơn đang mở</p>
            <p class="mt-1 text-xl font-semibold">
              {{ summary.unpaidInvoices + summary.partiallyPaidInvoices }}
            </p>
            <p class="mt-1 text-sm text-neutral-500">Chưa thu đủ, chưa huỷ</p>
          </UCard>
        </div>
      </template>

      <!-- Create invoice -->
      <UCard v-if="canCreate">
        <h2 class="text-lg font-semibold tracking-tight">Tạo hoá đơn học phí</h2>
        <div class="mt-4 grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
          <UFormField label="Mã học viên" hint="Mã định danh của học viên">
            <UInput v-model="createForm.studentId" class="w-full" />
          </UFormField>
          <UFormField label="Tiêu đề hoá đơn">
            <UInput v-model="createForm.title" class="w-full" />
          </UFormField>
          <UFormField
            label="Tổng tiền (VNĐ)"
            hint="Bắt buộc nếu không gắn đơn; gắn đơn thì để 0 để lấy theo đơn"
          >
            <UInput v-model.number="createForm.totalAmountVnd" type="number" min="0" class="w-full" />
          </UFormField>
          <UFormField label="Số kỳ trả góp" hint="1-24 kỳ">
            <UInput
              v-model.number="createForm.installmentCount"
              type="number"
              min="1"
              max="24"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Hạn kỳ đầu tiên">
            <UInput v-model="createForm.firstDueDate" type="date" class="w-full" />
          </UFormField>
          <UFormField label="Khoảng cách giữa các kỳ (ngày)">
            <UInput v-model.number="createForm.intervalDays" type="number" min="1" class="w-full" />
          </UFormField>
          <UFormField label="Mã khoá học (tuỳ chọn)">
            <UInput v-model="createForm.courseId" class="w-full" />
          </UFormField>
          <UFormField label="Mã đơn mua khoá học (tuỳ chọn)">
            <UInput v-model="createForm.orderId" class="w-full" />
          </UFormField>
        </div>
        <UButton class="mt-4" :loading="creating" @click="createInvoice">Tạo hoá đơn</UButton>
      </UCard>

      <!-- Invoice list -->
      <UCard :ui="{ body: 'p-0 sm:p-0' }">
        <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
          <h2 class="text-lg font-semibold tracking-tight">
            {{ isStaff ? 'Hoá đơn học phí' : 'Hoá đơn của tôi' }}
          </h2>
          <div class="flex gap-2">
            <USelect v-model="statusFilter" :items="statusOptions" class="w-52" />
            <USelect v-model="perPage" :items="perPageOptions" class="w-40" />
          </div>
        </div>

        <UAlert
          v-if="loadError"
          class="mx-4 mb-4"
          color="error"
          variant="subtle"
          title="Không tải được danh sách hoá đơn"
          :description="loadError"
        />
        <div v-else-if="loading" class="px-4 py-8 text-center text-sm text-neutral-500">
          Đang tải danh sách hoá đơn…
        </div>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead>
              <tr class="border-y border-neutral-200 dark:border-neutral-800">
                <th class="px-4 py-2 font-medium">Mã hoá đơn / tiêu đề</th>
                <th class="px-4 py-2 font-medium">Học viên / khoá</th>
                <th class="px-4 py-2 font-medium">Tổng / đã thu / còn lại</th>
                <th class="px-4 py-2 font-medium">Kỳ trả góp</th>
                <th class="px-4 py-2 font-medium">Hạn</th>
                <th class="px-4 py-2 font-medium">Trạng thái</th>
                <th class="px-4 py-2 font-medium">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="invoices.length === 0">
                <td
                  colspan="7"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Chưa có hoá đơn nào.
                </td>
              </tr>
              <tr
                v-for="invoice in invoices"
                :key="invoice.id"
                class="border-b border-neutral-100 dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <div class="font-medium">{{ invoice.invoiceCode }}</div>
                  <div class="text-neutral-500">{{ invoice.title }}</div>
                  <div class="text-neutral-500">{{ formatDateTime(invoice.createdAt) }}</div>
                </td>
                <td class="px-4 py-3">
                  <div>{{ invoice.studentName }}</div>
                  <div v-if="invoice.courseName" class="text-neutral-500">
                    {{ invoice.courseCode }} — {{ invoice.courseName }}
                  </div>
                  <div v-if="invoice.orderCode" class="text-neutral-500">
                    Đơn {{ invoice.orderCode }}
                  </div>
                </td>
                <td class="px-4 py-3">
                  <div class="font-medium">{{ formatVnd(invoice.totalAmountVnd) }}</div>
                  <div class="text-neutral-500">
                    Đã thu {{ formatVnd(invoice.paidAmountVnd) }} · còn
                    {{ formatVnd(invoice.remainingAmountVnd) }}
                  </div>
                </td>
                <td class="px-4 py-3">
                  <div>{{ invoice.installmentCount }} kỳ</div>
                  <UBadge
                    v-if="invoice.overdueInstallments > 0"
                    color="error"
                    variant="subtle"
                    class="mt-1"
                  >
                    {{ invoice.overdueInstallments }} kỳ quá hạn
                  </UBadge>
                </td>
                <td class="px-4 py-3">{{ formatDate(invoice.dueDate) }}</td>
                <td class="px-4 py-3">
                  <UBadge :color="statusColor(invoice.status)" variant="subtle">
                    {{ STATUS_LABELS[invoice.status] }}
                  </UBadge>
                </td>
                <td class="px-4 py-3">
                  <UButton size="sm" variant="subtle" @click="openInvoice(invoice.id)">
                    Xem chi tiết
                  </UButton>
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

      <!-- Invoice detail with installments -->
      <UCard v-if="detailLoading || detailError || selected" :ui="{ body: 'p-0 sm:p-0' }">
        <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-3">
          <h2 class="text-lg font-semibold tracking-tight">
            <template v-if="selected">
              Chi tiết hoá đơn {{ selected.invoiceCode }} — {{ selected.title }}
            </template>
            <template v-else>Chi tiết hoá đơn</template>
          </h2>
          <div v-if="selected" class="flex flex-wrap items-center gap-2">
            <UBadge :color="statusColor(selected.status)" variant="subtle">
              {{ STATUS_LABELS[selected.status] }}
            </UBadge>
            <template
              v-if="canVoid && selected.status !== 'void' && selected.paidAmountVnd === 0"
            >
              <template v-if="confirmingVoid">
                <span class="text-sm text-neutral-500">Huỷ hoá đơn này?</span>
                <UButton size="sm" color="error" :loading="voiding" @click="voidInvoice">
                  Xác nhận huỷ
                </UButton>
                <UButton size="sm" variant="subtle" @click="confirmingVoid = false">
                  Không huỷ
                </UButton>
              </template>
              <UButton
                v-else
                size="sm"
                color="error"
                variant="subtle"
                @click="confirmingVoid = true"
              >
                Huỷ hoá đơn
              </UButton>
            </template>
          </div>
        </div>

        <UAlert
          v-if="detailError"
          class="mx-4 mb-4"
          color="error"
          variant="subtle"
          title="Không tải được chi tiết hoá đơn"
          :description="detailError"
        />
        <div v-else-if="detailLoading" class="px-4 py-8 text-center text-sm text-neutral-500">
          Đang tải chi tiết hoá đơn…
        </div>
        <template v-else-if="selected">
          <div class="grid gap-3 px-4 pb-3 text-sm sm:grid-cols-2 lg:grid-cols-4">
            <div>
              <span class="text-neutral-500">Học viên:</span> {{ selected.studentName }}
            </div>
            <div v-if="selected.courseName">
              <span class="text-neutral-500">Khoá:</span>
              {{ selected.courseCode }} — {{ selected.courseName }}
            </div>
            <div v-if="selected.orderCode">
              <span class="text-neutral-500">Đơn:</span> {{ selected.orderCode }}
            </div>
            <div>
              <span class="text-neutral-500">Tổng:</span>
              {{ formatVnd(selected.totalAmountVnd) }} · đã thu
              {{ formatVnd(selected.paidAmountVnd) }} · còn
              {{ formatVnd(selected.remainingAmountVnd) }}
            </div>
          </div>
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead>
                <tr class="border-y border-neutral-200 dark:border-neutral-800">
                  <th class="px-4 py-2 font-medium">Kỳ</th>
                  <th class="px-4 py-2 font-medium">Số tiền kỳ</th>
                  <th class="px-4 py-2 font-medium">Đã thu / còn lại</th>
                  <th class="px-4 py-2 font-medium">Hạn nộp</th>
                  <th class="px-4 py-2 font-medium">Trạng thái</th>
                  <th class="px-4 py-2 font-medium">Thao tác</th>
                </tr>
              </thead>
              <tbody>
                <tr v-if="selected.installments.length === 0">
                  <td
                    colspan="6"
                    class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                  >
                    Hoá đơn này chưa có kỳ trả góp nào.
                  </td>
                </tr>
                <template v-for="installment in selected.installments" :key="installment.id">
                  <tr class="border-b border-neutral-100 dark:border-neutral-900">
                    <td class="px-4 py-3 font-medium">Kỳ {{ installment.sequence }}</td>
                    <td class="px-4 py-3">{{ formatVnd(installment.amountVnd) }}</td>
                    <td class="px-4 py-3">
                      Đã thu {{ formatVnd(installment.paidAmountVnd) }} · còn
                      {{ formatVnd(installment.remainingAmountVnd) }}
                    </td>
                    <td class="px-4 py-3">{{ formatDate(installment.dueDate) }}</td>
                    <td class="px-4 py-3">
                      <UBadge :color="statusColor(installment.status)" variant="subtle">
                        {{ INSTALLMENT_STATUS_LABELS[installment.status] }}
                      </UBadge>
                    </td>
                    <td class="px-4 py-3">
                      <UButton
                        v-if="
                          canCollect &&
                          selected.status !== 'void' &&
                          installment.remainingAmountVnd > 0 &&
                          payingInstallmentId !== installment.id
                        "
                        size="sm"
                        @click="startPayment(installment)"
                      >
                        Ghi nhận thu
                      </UButton>
                    </td>
                  </tr>
                  <tr
                    v-if="payingInstallmentId === installment.id"
                    class="border-b border-neutral-100 bg-neutral-50 dark:border-neutral-900 dark:bg-neutral-900/50"
                  >
                    <td colspan="6" class="px-4 py-3">
                      <div class="grid gap-3 sm:grid-cols-3">
                        <UFormField label="Số tiền thu (VNĐ)">
                          <UInput
                            v-model.number="paymentForm.amountVnd"
                            type="number"
                            min="0"
                            class="w-full"
                          />
                        </UFormField>
                        <UFormField label="Hình thức thu">
                          <USelect v-model="paymentForm.method" :items="methodOptions" class="w-full" />
                        </UFormField>
                        <UFormField label="Mã giao dịch / tham chiếu">
                          <UInput v-model="paymentForm.reference" class="w-full" />
                        </UFormField>
                      </div>
                      <div class="mt-3 flex gap-2">
                        <UButton size="sm" :loading="recording" @click="recordPayment(installment)">
                          Xác nhận thu kỳ {{ installment.sequence }}
                        </UButton>
                        <UButton
                          size="sm"
                          variant="subtle"
                          @click="payingInstallmentId = null"
                        >
                          Bỏ qua
                        </UButton>
                      </div>
                    </td>
                  </tr>
                </template>
              </tbody>
            </table>
          </div>
        </template>
      </UCard>

      <!-- Recent receipts -->
      <UCard :ui="{ body: 'p-0 sm:p-0' }">
        <div class="px-4 py-3">
          <h2 class="text-lg font-semibold tracking-tight">Biên lai gần đây</h2>
        </div>
        <UAlert
          v-if="receiptsError"
          class="mx-4 mb-4"
          color="error"
          variant="subtle"
          title="Không tải được danh sách biên lai"
          :description="receiptsError"
        />
        <div v-else-if="receiptsLoading" class="px-4 py-8 text-center text-sm text-neutral-500">
          Đang tải danh sách biên lai…
        </div>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead>
              <tr class="border-y border-neutral-200 dark:border-neutral-800">
                <th class="px-4 py-2 font-medium">Mã biên lai / hoá đơn</th>
                <th class="px-4 py-2 font-medium">Học viên</th>
                <th class="px-4 py-2 font-medium">Số tiền</th>
                <th class="px-4 py-2 font-medium">Hình thức</th>
                <th class="px-4 py-2 font-medium">Người thu</th>
                <th class="px-4 py-2 font-medium">Thời gian</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="receipts.length === 0">
                <td
                  colspan="6"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Chưa có biên lai nào.
                </td>
              </tr>
              <tr
                v-for="receipt in receipts"
                :key="receipt.id"
                class="border-b border-neutral-100 dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <div class="font-medium">{{ receipt.receiptCode }}</div>
                  <div class="text-neutral-500">Hoá đơn {{ receipt.invoiceCode }}</div>
                </td>
                <td class="px-4 py-3">{{ receipt.studentName }}</td>
                <td class="px-4 py-3 font-medium">{{ formatVnd(receipt.amountVnd) }}</td>
                <td class="px-4 py-3">
                  <div>{{ METHOD_LABELS[receipt.method] }}</div>
                  <div v-if="receipt.reference" class="text-neutral-500">
                    {{ receipt.reference }}
                  </div>
                </td>
                <td class="px-4 py-3">{{ receipt.receivedByName }}</td>
                <td class="px-4 py-3">{{ formatDateTime(receipt.createdAt) }}</td>
              </tr>
            </tbody>
          </table>
        </div>
      </UCard>
    </template>
  </div>
</template>
