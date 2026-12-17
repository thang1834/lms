<script setup lang="ts">
import type {
  CourseOrderStatus,
  LinkedChild,
  PracticePack,
  PracticePackStatus,
  PracticePackOrder,
  StudentPracticePack,
  StudentPracticePackStatus,
  Subject,
} from '@lms/api-client';
import QRCode from 'qrcode';

// Paid practice-exam packs (feature 99, issue #171):
// SUPER_ADMIN/ACADEMIC_MANAGER configure the catalog, a
// student buys for themself, a parent for a linked child
// and front-desk staff name the student, all through the
// existing VietQR checkout whose webhook grants the
// entitlement. A published pack covering a subject gates
// that subject's quick quizzes; expiry or exhaustion
// blocks new attempts only, past results stay readable.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isStudent = computed(() => auth.roles.includes('STUDENT'));
const isParent = computed(
  () => auth.roles.includes('PARENT') && !auth.roles.includes('STUDENT'),
);
const isFrontDesk = computed(() =>
  ['SUPER_ADMIN', 'CLASS_COORDINATOR'].some((role) => auth.roles.includes(role)),
);
const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const canBuy = computed(() => isStudent.value || isParent.value || isFrontDesk.value);

const ORDER_STATUS_LABELS: Record<CourseOrderStatus, string> = {
  pending: 'Chờ thanh toán',
  paid: 'Đã thanh toán',
  expired: 'Đã hết hạn',
  cancelled: 'Đã huỷ',
};
const ORDER_STATUS_COLORS: Record<
  CourseOrderStatus,
  'warning' | 'success' | 'neutral' | 'error'
> = {
  pending: 'warning',
  paid: 'success',
  expired: 'neutral',
  cancelled: 'error',
};
const PACK_STATUS_LABELS: Record<PracticePackStatus, string> = {
  draft: 'Bản nháp',
  published: 'Đang mở bán',
  archived: 'Đã lưu trữ',
};
const ENTITLEMENT_STATUS_LABELS: Record<StudentPracticePackStatus, string> = {
  active: 'Đang dùng được',
  expired: 'Đã hết hạn',
  exhausted: 'Đã hết lượt',
  revoked: 'Đã thu hồi',
};
const ENTITLEMENT_STATUS_COLORS: Record<
  StudentPracticePackStatus,
  'success' | 'neutral' | 'warning' | 'error'
> = {
  active: 'success',
  expired: 'neutral',
  exhausted: 'warning',
  revoked: 'error',
};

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

function packTerms(pack: {
  attemptCredits: number | null;
  validityDays: number;
  subjectName: string | null;
}): string {
  const credits =
    pack.attemptCredits === null
      ? 'Không giới hạn lượt'
      : `${pack.attemptCredits} lượt thi`;
  const scope = pack.subjectName ?? 'Mọi môn học';
  return `${credits} · ${pack.validityDays} ngày · ${scope}`;
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

// --- Who the purchase is for ----------------------------------------------
const children = ref<LinkedChild[]>([]);
const childId = ref('');
const staffStudentId = ref('');

const studentId = computed<string | null>(() => {
  if (isStudent.value) return null;
  if (isParent.value) return childId.value || null;
  if (isFrontDesk.value) return staffStudentId.value.trim() || null;
  return null;
});
const buyerReady = computed(() => isStudent.value || studentId.value !== null);

async function loadChildren() {
  if (!isParent.value) return;
  try {
    const result = await api.getPage<LinkedChild>(
      '/api/v1/attendance/my-children?page=1&perPage=100',
    );
    children.value = result.items;
    childId.value = result.items[0]?.studentUserId ?? '';
  } catch {
    children.value = [];
  }
}
const childOptions = computed(() =>
  children.value.map((child) => ({
    label: child.studentName,
    value: child.studentUserId,
  })),
);

// --- Catalog, entitlements and orders --------------------------------------
const packs = ref<PracticePack[]>([]);
const entitlements = ref<StudentPracticePack[]>([]);
const orders = ref<PracticePackOrder[]>([]);
const loading = ref(false);

const pendingOrderByPack = computed(() => {
  const map = new Map<string, PracticePackOrder>();
  for (const order of orders.value) {
    if (order.status !== 'pending') continue;
    if (studentId.value && order.studentId !== studentId.value) continue;
    map.set(order.packId, order);
  }
  return map;
});

async function loadPacks() {
  loading.value = true;
  try {
    const [packPage, entitlementPage, orderPage] = await Promise.all([
      api.getPage<PracticePack>('/api/v1/practice-packs?page=1&perPage=100'),
      api.getPage<StudentPracticePack>(
        '/api/v1/student-practice-packs?page=1&perPage=100',
      ),
      api.getPage<PracticePackOrder>(
        '/api/v1/practice-pack-orders?page=1&perPage=20',
      ),
    ]);
    packs.value = packPage.items;
    entitlements.value = entitlementPage.items;
    orders.value = orderPage.items;
  } catch (error) {
    notifyError(error);
  } finally {
    loading.value = false;
  }
}

// --- Checkout with VietQR polling -------------------------------------------
const buyingId = ref('');
const activeOrder = ref<PracticePackOrder | null>(null);
const qrImage = ref('');
let pollTimer: ReturnType<typeof setInterval> | null = null;

async function renderQr(order: PracticePackOrder) {
  qrImage.value = '';
  if (!order.vietqrPayload) return;
  try {
    qrImage.value = await QRCode.toDataURL(order.vietqrPayload, {
      width: 280,
      margin: 1,
    });
  } catch {
    qrImage.value = '';
  }
}

function stopPolling() {
  if (pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

function startPolling(order: PracticePackOrder) {
  stopPolling();
  if (order.status !== 'pending') return;
  pollTimer = setInterval(async () => {
    try {
      const fresh = await api.get<PracticePackOrder>(
        `/api/v1/practice-pack-orders/${order.id}`,
      );
      activeOrder.value = fresh;
      if (fresh.status !== 'pending') {
        stopPolling();
        if (fresh.status === 'paid') {
          toast.add({
            title: `Thanh toán thành công, gói ${fresh.packName} đã được kích hoạt.`,
            color: 'success',
          });
        } else {
          toast.add({
            title: 'Đơn đã hết hạn thanh toán. Hãy tạo đơn mới nếu vẫn muốn mua.',
            color: 'warning',
          });
        }
        await loadPacks();
      }
    } catch {
      // A transient poll failure keeps the QR on screen.
    }
  }, 5000);
}

async function openOrder(order: PracticePackOrder) {
  activeOrder.value = order;
  await renderQr(order);
  startPolling(order);
}

async function buy(pack: PracticePack) {
  if (buyingId.value) return;
  buyingId.value = pack.id;
  try {
    const order = await api.post<PracticePackOrder>(
      `/api/v1/practice-packs/${pack.id}/checkout`,
      { studentId: studentId.value },
      { 'idempotency-key': crypto.randomUUID() },
    );
    if (order.status === 'paid') {
      toast.add({
        title: `Gói ${order.packName} đã được kích hoạt. Chúc bạn luyện thi tốt!`,
        color: 'success',
      });
      await loadPacks();
      return;
    }
    await openOrder(order);
    await loadPacks();
  } catch (error) {
    notifyError(error);
  } finally {
    buyingId.value = '';
  }
}

async function copyText(value: string, label: string) {
  try {
    await navigator.clipboard.writeText(value);
    toast.add({ title: `Đã sao chép ${label}.`, color: 'success' });
  } catch {
    toast.add({ title: 'Không sao chép được trên thiết bị này.', color: 'warning' });
  }
}

// --- Catalog administration (SUPER_ADMIN / ACADEMIC_MANAGER) ----------------
const subjects = ref<Subject[]>([]);
const editingPack = ref<PracticePack | null>(null);
const showForm = ref(false);
const saving = ref(false);
const deletingId = ref('');
const form = reactive({
  code: '',
  name: '',
  description: '',
  subjectId: '',
  priceVnd: 0,
  unlimited: false,
  attemptCredits: 50,
  validityDays: 90,
  status: 'draft' as PracticePackStatus,
});
const subjectOptions = computed(() => [
  { label: 'Mọi môn học', value: '' },
  ...subjects.value.map((subject) => ({
    label: subject.name,
    value: subject.id,
  })),
]);
const statusOptions = [
  { label: 'Bản nháp', value: 'draft' },
  { label: 'Đang mở bán', value: 'published' },
  { label: 'Đã lưu trữ', value: 'archived' },
];

async function loadSubjects() {
  if (!isManager.value) return;
  try {
    const result = await api.getPage<Subject>(
      '/api/v1/subjects?page=1&perPage=100',
    );
    subjects.value = result.items;
  } catch {
    subjects.value = [];
  }
}

function openCreate() {
  editingPack.value = null;
  Object.assign(form, {
    code: '',
    name: '',
    description: '',
    subjectId: '',
    priceVnd: 0,
    unlimited: false,
    attemptCredits: 50,
    validityDays: 90,
    status: 'draft',
  });
  showForm.value = true;
}

function openEdit(pack: PracticePack) {
  editingPack.value = pack;
  Object.assign(form, {
    code: pack.code,
    name: pack.name,
    description: pack.description ?? '',
    subjectId: pack.subjectId ?? '',
    priceVnd: pack.priceVnd,
    unlimited: pack.attemptCredits === null,
    attemptCredits: pack.attemptCredits ?? 50,
    validityDays: pack.validityDays,
    status: pack.status,
  });
  showForm.value = true;
}

async function savePack() {
  if (saving.value) return;
  saving.value = true;
  try {
    const body = {
      code: editingPack.value ? editingPack.value.code : form.code.trim(),
      name: form.name.trim(),
      description: form.description.trim() || null,
      subjectId: form.subjectId || null,
      priceVnd: form.priceVnd,
      attemptCredits: form.unlimited ? null : form.attemptCredits,
      validityDays: form.validityDays,
      status: form.status,
    };
    if (editingPack.value) {
      await api.put<PracticePack>(
        `/api/v1/practice-packs/${editingPack.value.id}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật gói luyện thi.', color: 'success' });
    } else {
      await api.post<PracticePack>('/api/v1/practice-packs', body);
      toast.add({ title: 'Đã tạo gói luyện thi.', color: 'success' });
    }
    showForm.value = false;
    await loadPacks();
  } catch (error) {
    notifyError(error);
  } finally {
    saving.value = false;
  }
}

async function deletePack(pack: PracticePack) {
  if (deletingId.value) return;
  deletingId.value = pack.id;
  try {
    await api.delete(`/api/v1/practice-packs/${pack.id}`);
    toast.add({
      title: `Đã xoá gói ${pack.name} khỏi danh mục. Gói đã mua vẫn dùng được tới khi hết hạn/hết lượt.`,
      color: 'success',
    });
    await loadPacks();
  } catch (error) {
    notifyError(error);
  } finally {
    deletingId.value = '';
  }
}

onMounted(() => {
  void loadChildren();
  void loadSubjects();
  void loadPacks();
});
onBeforeUnmount(stopPolling);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Gói luyện thi</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Mua gói lượt thi hoặc gói theo thời hạn để luyện đề của môn học. Thanh
        toán bằng mã VietQR động; hệ thống tự kích hoạt gói ngay khi ngân hàng
        xác nhận. Gói hết hạn hoặc hết lượt chỉ chặn lượt luyện mới — kết quả
        đã làm vẫn xem được bình thường.
      </p>
    </div>

    <UCard v-if="isParent || isFrontDesk">
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField v-if="isParent" label="Mua cho con" required>
          <USelect
            v-model="childId"
            :items="childOptions"
            class="w-full"
            placeholder="Chọn học viên"
          />
        </UFormField>
        <UFormField
          v-if="isFrontDesk"
          label="Mã học viên (UUID) mua hộ"
          required
          hint="Nhân viên quầy nhập mã học viên cần mua gói."
        >
          <UInput v-model="staffStudentId" class="w-full" placeholder="UUID học viên" />
        </UFormField>
      </div>
    </UCard>

    <UCard>
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">Danh mục gói luyện thi</h2>
          <UButton
            v-if="isManager"
            class="ms-auto"
            icon="i-lucide-plus"
            size="sm"
            @click="openCreate"
          >
            Tạo gói mới
          </UButton>
        </div>
      </template>
      <p v-if="loading" class="text-sm text-neutral-500">Đang tải danh mục…</p>
      <p
        v-else-if="packs.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Trung tâm chưa mở bán gói luyện thi nào.
      </p>
      <div v-else class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        <div
          v-for="pack in packs"
          :key="pack.id"
          class="flex flex-col gap-2 rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <div class="flex items-start justify-between gap-2">
            <div>
              <p class="font-semibold">{{ pack.name }}</p>
              <p class="text-xs text-neutral-500">
                {{ pack.code }} · {{ packTerms(pack) }}
              </p>
            </div>
            <UBadge
              :color="pack.priceVnd === 0 ? 'success' : 'primary'"
              variant="soft"
            >
              {{ pack.priceVnd === 0 ? 'Miễn phí' : formatVnd(pack.priceVnd) }}
            </UBadge>
          </div>
          <UBadge
            v-if="isManager && pack.status !== 'published'"
            color="neutral"
            variant="soft"
            class="w-fit"
          >
            {{ PACK_STATUS_LABELS[pack.status] }}
          </UBadge>
          <p
            v-if="pack.description"
            class="line-clamp-3 text-sm text-neutral-500 dark:text-neutral-400"
          >
            {{ pack.description }}
          </p>
          <div class="mt-auto space-y-2 pt-2">
            <UButton
              v-if="pendingOrderByPack.has(pack.id)"
              color="warning"
              variant="soft"
              icon="i-lucide-qr-code"
              block
              @click="openOrder(pendingOrderByPack.get(pack.id)!)"
            >
              Tiếp tục thanh toán đơn chờ
            </UButton>
            <UButton
              v-else-if="pack.status === 'published'"
              icon="i-lucide-shopping-bag"
              :loading="buyingId === pack.id"
              :disabled="!canBuy || !buyerReady"
              block
              @click="buy(pack)"
            >
              {{ pack.priceVnd === 0 ? 'Nhận gói miễn phí' : 'Mua gói luyện thi' }}
            </UButton>
            <div v-if="isManager" class="flex gap-2">
              <UButton
                color="neutral"
                variant="soft"
                icon="i-lucide-pencil"
                size="sm"
                @click="openEdit(pack)"
              >
                Sửa
              </UButton>
              <UButton
                color="error"
                variant="soft"
                icon="i-lucide-trash-2"
                size="sm"
                :loading="deletingId === pack.id"
                @click="deletePack(pack)"
              >
                Xoá khỏi danh mục
              </UButton>
            </div>
          </div>
        </div>
      </div>
    </UCard>

    <UCard v-if="isManager && showForm">
      <template #header>
        <h2 class="font-semibold">
          {{ editingPack ? `Sửa gói ${editingPack.name}` : 'Tạo gói luyện thi mới' }}
        </h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField label="Mã gói" required hint="3-50 ký tự A-Z, 0-9, - hoặc _; không đổi sau khi tạo.">
          <UInput
            v-model="form.code"
            class="w-full uppercase"
            maxlength="50"
            :disabled="editingPack !== null"
            placeholder="Ví dụ: LUYEN-TOAN-50"
          />
        </UFormField>
        <UFormField label="Tên gói" required>
          <UInput v-model="form.name" class="w-full" maxlength="200" />
        </UFormField>
        <UFormField label="Môn học áp dụng" hint="Để trống nghĩa là áp dụng mọi môn.">
          <USelect v-model="form.subjectId" :items="subjectOptions" class="w-full" />
        </UFormField>
        <UFormField label="Trạng thái">
          <USelect v-model="form.status" :items="statusOptions" class="w-full" />
        </UFormField>
        <UFormField label="Giá (VNĐ)" required hint="0 là gói miễn phí, kích hoạt ngay khi nhận.">
          <UInput v-model.number="form.priceVnd" type="number" min="0" class="w-full" />
        </UFormField>
        <UFormField label="Thời hạn dùng (ngày)" required>
          <UInput
            v-model.number="form.validityDays"
            type="number"
            min="1"
            max="3650"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Số lượt thi" hint="Bật không giới hạn để bán theo thời hạn.">
          <div class="flex items-center gap-3">
            <UInput
              v-model.number="form.attemptCredits"
              type="number"
              min="1"
              class="w-full"
              :disabled="form.unlimited"
            />
            <USwitch v-model="form.unlimited" label="Không giới hạn lượt" />
          </div>
        </UFormField>
        <UFormField label="Mô tả">
          <UTextarea v-model="form.description" class="w-full" maxlength="2000" />
        </UFormField>
      </div>
      <template #footer>
        <div class="flex gap-3">
          <UButton icon="i-lucide-save" :loading="saving" @click="savePack">
            {{ editingPack ? 'Lưu thay đổi' : 'Tạo gói' }}
          </UButton>
          <UButton color="neutral" variant="ghost" @click="showForm = false">
            Huỷ
          </UButton>
        </div>
      </template>
    </UCard>

    <UCard v-if="activeOrder">
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">
            Đơn {{ activeOrder.orderCode }} — {{ activeOrder.packName }}
          </h2>
          <UBadge :color="ORDER_STATUS_COLORS[activeOrder.status]" variant="soft">
            {{ ORDER_STATUS_LABELS[activeOrder.status] }}
          </UBadge>
        </div>
      </template>
      <div class="grid gap-6 md:grid-cols-2">
        <div v-if="activeOrder.status === 'pending'" class="space-y-3 text-center">
          <img
            v-if="qrImage"
            :src="qrImage"
            alt="Mã VietQR thanh toán gói luyện thi"
            class="mx-auto h-64 w-64"
          >
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Quét mã bằng ứng dụng ngân hàng. Trang tự kiểm tra mỗi 5 giây và
            kích hoạt gói ngay khi ngân hàng xác nhận.
          </p>
          <p class="text-sm">
            Hết hạn thanh toán:
            <strong>{{ formatDateTime(activeOrder.expiresAt) }}</strong>
          </p>
        </div>
        <dl class="space-y-2 text-sm">
          <div class="flex justify-between gap-4">
            <dt class="text-neutral-500">Học viên</dt>
            <dd class="font-medium">{{ activeOrder.studentName }}</dd>
          </div>
          <div class="flex justify-between gap-4">
            <dt class="text-neutral-500">Điều khoản gói</dt>
            <dd>{{ packTerms(activeOrder) }}</dd>
          </div>
          <div class="flex justify-between gap-4 text-base">
            <dt class="font-medium">Số tiền chuyển khoản</dt>
            <dd class="font-semibold">{{ formatVnd(activeOrder.amountVnd) }}</dd>
          </div>
          <div v-if="activeOrder.bankAccountNumber" class="flex justify-between gap-4">
            <dt class="text-neutral-500">Tài khoản nhận</dt>
            <dd class="font-medium">
              {{ activeOrder.bankAccountNumber }}
              <span v-if="activeOrder.bankAccountName">
                ({{ activeOrder.bankAccountName }})
              </span>
            </dd>
          </div>
          <div class="flex items-center justify-between gap-4">
            <dt class="text-neutral-500">Nội dung chuyển khoản</dt>
            <dd class="flex items-center gap-2 font-medium">
              {{ activeOrder.transferContent }}
              <UButton
                color="neutral"
                variant="ghost"
                icon="i-lucide-copy"
                size="xs"
                @click="copyText(activeOrder.transferContent, 'nội dung chuyển khoản')"
              />
            </dd>
          </div>
        </dl>
      </div>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">
          {{ isStudent ? 'Gói luyện thi của tôi' : 'Gói luyện thi đã cấp' }}
        </h2>
      </template>
      <p
        v-if="entitlements.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Chưa có gói nào được cấp. Mua gói ở danh mục phía trên để bắt đầu luyện.
      </p>
      <div v-else class="space-y-3">
        <div
          v-for="entitlement in entitlements"
          :key="entitlement.id"
          class="flex flex-wrap items-center gap-3 rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <div class="min-w-48">
            <p class="font-semibold">{{ entitlement.packName }}</p>
            <p class="text-xs text-neutral-500">
              {{ entitlement.studentName }} ·
              {{ entitlement.subjectName ?? 'Mọi môn học' }}
            </p>
          </div>
          <p class="text-sm">
            <template v-if="entitlement.remainingCredits === null">
              Không giới hạn lượt
            </template>
            <template v-else>
              Còn
              <strong>{{ entitlement.remainingCredits }}</strong>
              / {{ entitlement.totalCredits }} lượt
            </template>
          </p>
          <p class="text-sm text-neutral-500">
            Hết hạn {{ formatDateTime(entitlement.expiresAt) }}
          </p>
          <UBadge
            :color="ENTITLEMENT_STATUS_COLORS[entitlement.status]"
            variant="soft"
            class="ms-auto"
          >
            {{ ENTITLEMENT_STATUS_LABELS[entitlement.status] }}
          </UBadge>
        </div>
      </div>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Đơn mua gói gần đây</h2>
      </template>
      <p
        v-if="orders.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Chưa có đơn mua gói nào.
      </p>
      <div v-else class="space-y-3">
        <div
          v-for="order in orders"
          :key="order.id"
          class="flex flex-wrap items-center gap-3 rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <div class="min-w-48">
            <p class="font-semibold">{{ order.packName }}</p>
            <p class="text-xs text-neutral-500">
              {{ order.orderCode }} · {{ order.studentName }} ·
              {{ formatDateTime(order.createdAt) }}
            </p>
          </div>
          <p class="text-sm font-medium">{{ formatVnd(order.amountVnd) }}</p>
          <UBadge :color="ORDER_STATUS_COLORS[order.status]" variant="soft">
            {{ ORDER_STATUS_LABELS[order.status] }}
          </UBadge>
          <UButton
            v-if="order.status === 'pending'"
            color="warning"
            variant="soft"
            icon="i-lucide-qr-code"
            size="sm"
            class="ms-auto"
            @click="openOrder(order)"
          >
            Tiếp tục thanh toán
          </UButton>
        </div>
      </div>
    </UCard>
  </div>
</template>
