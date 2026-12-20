<script setup lang="ts">
import type {
  Campus,
  EquipmentItem,
  EquipmentLoan,
  EquipmentSummary,
  Room,
} from '@lms/api-client';

// Equipment and lab room management (phase 6,
// feature 47): the center register of physical
// equipment pinned to a campus/room, lending to
// active center users and recording returns. Staff
// (SA/AM/CC) manage and lend; TEACHER/TA read. The
// backend stays the gate.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();

const CATEGORY_LABELS: Record<string, string> = {
  computer: 'Máy tính',
  projector: 'Máy chiếu',
  audio: 'Âm thanh',
  network: 'Mạng',
  furniture: 'Nội thất',
  lab_kit: 'Bộ thí nghiệm',
  other: 'Khác',
};
const STATUS_LABELS: Record<string, string> = {
  available: 'Sẵn sàng',
  in_use: 'Đang mượn',
  maintenance: 'Bảo trì',
  broken: 'Hỏng',
  retired: 'Đã thanh lý',
};
const CONDITION_LABELS: Record<string, string> = {
  good: 'Tốt',
  worn: 'Hao mòn nhẹ',
  damaged: 'Hư hỏng',
  broken: 'Hỏng hẳn',
};

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);

const summary = ref<EquipmentSummary | null>(null);
const items = ref<EquipmentItem[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const loading = ref(true);
const loadError = ref<string | null>(null);
const busy = ref<string | null>(null);
const search = ref('');
const statusFilter = ref('all');
const categoryFilter = ref('all');

const campuses = ref<Campus[]>([]);
const rooms = ref<Room[]>([]);

const editingId = ref<string | null>(null);
const formCampusId = ref('');
const formRoomId = ref('none');
const formCode = ref('');
const formName = ref('');
const formCategory = ref('computer');
const formSerial = ref('');
const formStatus = ref('available');
const formConditionNote = ref('');
const formPurchasedAt = ref('');
const formWarrantyUntil = ref('');

const loanItem = ref<EquipmentItem | null>(null);
const loanBorrowerId = ref('');
const loanPurpose = ref('');
const loanDueAt = ref('');

const loans = ref<EquipmentLoan[]>([]);
const loanTotal = ref(0);
const loanPage = ref(1);
const loanFilter = ref('open');
const loansLoading = ref(true);
const loansError = ref<string | null>(null);
const returnConditions = ref<Record<string, string>>({});

const roomOptions = computed(() => [
  { label: 'Không gắn phòng', value: 'none' },
  ...rooms.value
    .filter((room) => room.campusId === formCampusId.value)
    .map((room) => ({ label: `${room.code} · ${room.name}`, value: room.id })),
]);

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    dateStyle: 'short',
    timeStyle: 'short',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function loadSummary() {
  try {
    summary.value = await api.get<EquipmentSummary>('/api/v1/equipment/summary');
  } catch {
    summary.value = null;
  }
}

async function load() {
  loading.value = true;
  loadError.value = null;
  const params = new URLSearchParams({
    page: String(page.value),
    perPage: String(perPage.value),
  });
  if (search.value.trim()) params.set('search', search.value.trim());
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (categoryFilter.value !== 'all') params.set('category', categoryFilter.value);
  try {
    const result = await api.getPage<EquipmentItem>(`/api/v1/equipment?${params}`);
    items.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function loadLoans() {
  loansLoading.value = true;
  loansError.value = null;
  const params = new URLSearchParams({
    page: String(loanPage.value),
    perPage: '20',
  });
  if (loanFilter.value === 'open') params.set('open', 'true');
  if (loanFilter.value === 'overdue') params.set('overdue', 'true');
  if (loanFilter.value === 'returned') params.set('open', 'false');
  try {
    const result = await api.getPage<EquipmentLoan>(
      `/api/v1/equipment/loans?${params}`,
    );
    loans.value = result.items;
    loanTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loansError.value = errorMessage(error);
  } finally {
    loansLoading.value = false;
  }
}

async function loadLocations() {
  if (!canManage.value) return;
  try {
    const [campusResult, roomResult] = await Promise.all([
      api.getPage<Campus>('/api/v1/campuses?page=1&perPage=100'),
      api.getPage<Room>('/api/v1/rooms?page=1&perPage=100'),
    ]);
    campuses.value = campusResult.items;
    rooms.value = roomResult.items;
    if (!formCampusId.value && campuses.value.length) {
      formCampusId.value = campuses.value[0]?.id ?? '';
    }
  } catch {
    // Selects stay empty; saving surfaces the backend error.
  }
}

async function reloadAll() {
  await Promise.all([load(), loadLoans(), loadSummary()]);
}

function resetForm() {
  editingId.value = null;
  formRoomId.value = 'none';
  formCode.value = '';
  formName.value = '';
  formCategory.value = 'computer';
  formSerial.value = '';
  formStatus.value = 'available';
  formConditionNote.value = '';
  formPurchasedAt.value = '';
  formWarrantyUntil.value = '';
}

function editItem(item: EquipmentItem) {
  editingId.value = item.id;
  formCampusId.value = item.campusId;
  formRoomId.value = item.roomId ?? 'none';
  formCode.value = item.code;
  formName.value = item.name;
  formCategory.value = item.category;
  formSerial.value = item.serialNumber ?? '';
  formStatus.value = item.status;
  formConditionNote.value = item.conditionNote ?? '';
  formPurchasedAt.value = item.purchasedAt ?? '';
  formWarrantyUntil.value = item.warrantyUntil ?? '';
}

async function saveItem() {
  if (!formCampusId.value || !formCode.value.trim() || !formName.value.trim()) {
    toast.add({
      title: 'Chọn cơ sở và nhập mã, tên thiết bị trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save';
  const body = {
    campusId: formCampusId.value,
    roomId: formRoomId.value === 'none' ? undefined : formRoomId.value,
    code: formCode.value.trim(),
    name: formName.value.trim(),
    category: formCategory.value,
    serialNumber: formSerial.value.trim() || undefined,
    status: formStatus.value,
    conditionNote: formConditionNote.value.trim() || undefined,
    purchasedAt: formPurchasedAt.value || undefined,
    warrantyUntil: formWarrantyUntil.value || undefined,
  };
  try {
    if (editingId.value) {
      await api.put<EquipmentItem>(`/api/v1/equipment/${editingId.value}`, body);
      toast.add({ title: 'Đã cập nhật thiết bị.', color: 'success' });
    } else {
      await api.post<EquipmentItem>('/api/v1/equipment', body);
      toast.add({ title: 'Đã thêm thiết bị.', color: 'success' });
    }
    resetForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeItem(item: EquipmentItem) {
  busy.value = `remove-${item.id}`;
  try {
    await api.delete(`/api/v1/equipment/${item.id}`);
    toast.add({ title: 'Đã xoá thiết bị khỏi danh mục.', color: 'success' });
    if (editingId.value === item.id) resetForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function startLoan(item: EquipmentItem) {
  loanItem.value = item;
  loanBorrowerId.value = '';
  loanPurpose.value = '';
  const due = new Date(Date.now() + 7 * 24 * 60 * 60 * 1000);
  loanDueAt.value = due.toISOString().slice(0, 16);
}

async function submitLoan() {
  if (!loanItem.value) return;
  if (!loanBorrowerId.value.trim() || !loanDueAt.value) {
    toast.add({
      title: 'Nhập mã người mượn và hạn trả trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'loan';
  try {
    await api.post<EquipmentLoan>(`/api/v1/equipment/${loanItem.value.id}/loans`, {
      borrowerUserId: loanBorrowerId.value.trim(),
      purpose: loanPurpose.value.trim() || undefined,
      dueAt: new Date(loanDueAt.value).toISOString(),
    });
    toast.add({ title: 'Đã ghi nhận cho mượn thiết bị.', color: 'success' });
    loanItem.value = null;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function returnLoan(loan: EquipmentLoan) {
  busy.value = `return-${loan.id}`;
  try {
    await api.post<EquipmentLoan>(`/api/v1/equipment/loans/${loan.id}/return`, {
      returnCondition: returnConditions.value[loan.id] ?? 'good',
    });
    toast.add({ title: 'Đã ghi nhận trả thiết bị.', color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([page, perPage, statusFilter, categoryFilter], load);
watch([loanPage, loanFilter], loadLoans);
onMounted(async () => {
  await Promise.all([reloadAll(), loadLocations()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Thiết bị & phòng lab</h1>
      <p class="text-sm text-muted">
        Danh mục thiết bị của trung tâm theo cơ sở/phòng, cho mượn và ghi
        nhận trả kèm tình trạng.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tổng thiết bị</p>
        <p class="text-2xl font-bold">{{ summary.total }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sẵn sàng / Đang mượn</p>
        <p class="text-2xl font-bold">
          {{ summary.available }} / {{ summary.inUse }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Bảo trì / Hỏng</p>
        <p class="text-2xl font-bold">
          {{ summary.maintenance }} / {{ summary.broken }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt mượn mở / quá hạn</p>
        <p class="text-2xl font-bold">
          {{ summary.openLoans }} / {{ summary.overdueLoans }}
        </p>
      </div>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      :title="loadError"
      :actions="[{ label: 'Thử lại', onClick: load }]"
    />

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">
        {{ editingId ? 'Sửa thiết bị' : 'Thêm thiết bị' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Cơ sở">
          <USelect
            v-model="formCampusId"
            :items="
              campuses.map((campus) => ({
                label: `${campus.code} · ${campus.name}`,
                value: campus.id,
              }))
            "
            class="w-56"
          />
        </UFormField>
        <UFormField label="Phòng">
          <USelect v-model="formRoomId" :items="roomOptions" class="w-56" />
        </UFormField>
        <UFormField label="Mã thiết bị">
          <UInput v-model="formCode" class="w-36" placeholder="PC-01" />
        </UFormField>
        <UFormField label="Tên thiết bị">
          <UInput v-model="formName" class="w-64" />
        </UFormField>
        <UFormField label="Loại">
          <USelect
            v-model="formCategory"
            :items="
              Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-44"
          />
        </UFormField>
        <UFormField label="Số sê-ri">
          <UInput v-model="formSerial" class="w-44" />
        </UFormField>
        <UFormField label="Trạng thái">
          <USelect
            v-model="formStatus"
            :items="
              Object.entries(STATUS_LABELS)
                .filter(([value]) => value !== 'in_use' || formStatus === 'in_use')
                .map(([value, label]) => ({ label, value }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Ghi chú tình trạng">
          <UInput v-model="formConditionNote" class="w-56" />
        </UFormField>
        <UFormField label="Ngày mua">
          <UInput v-model="formPurchasedAt" type="date" class="w-40" />
        </UFormField>
        <UFormField label="Bảo hành đến">
          <UInput v-model="formWarrantyUntil" type="date" class="w-40" />
        </UFormField>
        <UButton
          icon="i-lucide-save"
          :loading="busy === 'save'"
          @click="saveItem"
        >
          {{ editingId ? 'Lưu thay đổi' : 'Thêm thiết bị' }}
        </UButton>
        <UButton v-if="editingId" variant="soft" @click="resetForm">
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <section v-if="canManage && loanItem" class="space-y-3 rounded-lg border p-4">
      <h2 class="font-semibold">
        Cho mượn {{ loanItem.code }} · {{ loanItem.name }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã người mượn">
          <UInput
            v-model="loanBorrowerId"
            class="w-72"
            placeholder="UUID người dùng trong trung tâm"
          />
        </UFormField>
        <UFormField label="Mục đích">
          <UInput v-model="loanPurpose" class="w-64" />
        </UFormField>
        <UFormField label="Hạn trả">
          <UInput v-model="loanDueAt" type="datetime-local" class="w-56" />
        </UFormField>
        <UButton
          icon="i-lucide-hand-helping"
          :loading="busy === 'loan'"
          @click="submitLoan"
        >
          Ghi nhận cho mượn
        </UButton>
        <UButton variant="soft" @click="loanItem = null">Huỷ</UButton>
      </div>
    </section>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tìm mã / tên / sê-ri">
        <UInput v-model="search" class="w-64" @keyup.enter="load" />
      </UFormField>
      <UFormField label="Trạng thái">
        <USelect
          v-model="statusFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
              label,
              value,
            })),
          ]"
          class="w-40"
        />
      </UFormField>
      <UFormField label="Loại">
        <USelect
          v-model="categoryFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            ...Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
              label,
              value,
            })),
          ]"
          class="w-44"
        />
      </UFormField>
      <UButton icon="i-lucide-search" variant="soft" @click="load">Tìm</UButton>
      <USelect
        v-model="perPage"
        :items="[20, 50, 100]"
        class="w-24"
        aria-label="Số dòng mỗi trang"
      />
    </div>

    <div v-if="loading" class="space-y-3">
      <USkeleton class="h-64 w-full" />
    </div>
    <div
      v-else-if="!items.length"
      class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
    >
      Chưa có thiết bị nào khớp bộ lọc.
    </div>
    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full text-sm">
        <thead class="bg-muted/50 text-left">
          <tr>
            <th class="px-4 py-3">Mã · Tên</th>
            <th class="px-4 py-3">Loại</th>
            <th class="px-4 py-3">Vị trí</th>
            <th class="px-4 py-3">Sê-ri</th>
            <th class="px-4 py-3">Trạng thái</th>
            <th class="px-4 py-3 text-right">Thao tác</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="item in items" :key="item.id" class="border-t">
            <td class="px-4 py-3 font-medium">
              {{ item.code }} · {{ item.name }}
              <span v-if="item.conditionNote" class="block text-xs text-muted">
                {{ item.conditionNote }}
              </span>
            </td>
            <td class="px-4 py-3">
              {{ CATEGORY_LABELS[item.category] ?? item.category }}
            </td>
            <td class="px-4 py-3">
              {{ item.campusName }}
              <span v-if="item.roomName">/ {{ item.roomName }}</span>
            </td>
            <td class="px-4 py-3">{{ item.serialNumber ?? '—' }}</td>
            <td class="px-4 py-3">
              {{ STATUS_LABELS[item.status] ?? item.status }}
            </td>
            <td class="px-4 py-3">
              <div v-if="canManage" class="flex justify-end gap-2">
                <UButton
                  v-if="item.status === 'available'"
                  size="sm"
                  icon="i-lucide-hand-helping"
                  @click="startLoan(item)"
                >
                  Cho mượn
                </UButton>
                <UButton
                  size="sm"
                  variant="soft"
                  icon="i-lucide-pencil"
                  @click="editItem(item)"
                >
                  Sửa
                </UButton>
                <UButton
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-trash-2"
                  :loading="busy === `remove-${item.id}`"
                  @click="removeItem(item)"
                >
                  Xoá
                </UButton>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <UPagination
      v-if="total > perPage"
      v-model:page="page"
      :total="total"
      :items-per-page="perPage"
    />

    <section class="space-y-3">
      <div class="flex flex-wrap items-end gap-3">
        <h2 class="font-semibold">Lượt mượn thiết bị</h2>
        <USelect
          v-model="loanFilter"
          :items="[
            { label: 'Đang mượn', value: 'open' },
            { label: 'Quá hạn', value: 'overdue' },
            { label: 'Đã trả', value: 'returned' },
            { label: 'Tất cả', value: 'all' },
          ]"
          class="w-40"
          aria-label="Lọc lượt mượn"
        />
      </div>
      <UAlert
        v-if="loansError"
        color="error"
        variant="soft"
        :title="loansError"
        :actions="[{ label: 'Thử lại', onClick: loadLoans }]"
      />
      <div v-if="loansLoading" class="space-y-3">
        <USkeleton class="h-40 w-full" />
      </div>
      <div
        v-else-if="!loans.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lượt mượn nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Thiết bị</th>
              <th class="px-4 py-3">Người mượn</th>
              <th class="px-4 py-3">Mượn lúc</th>
              <th class="px-4 py-3">Hạn trả</th>
              <th class="px-4 py-3">Trả lúc / tình trạng</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="loan in loans" :key="loan.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ loan.equipmentCode }} · {{ loan.equipmentName }}
                <span v-if="loan.purpose" class="block text-xs text-muted">
                  {{ loan.purpose }}
                </span>
              </td>
              <td class="px-4 py-3">{{ loan.borrowerName }}</td>
              <td class="px-4 py-3">{{ formatDateTime(loan.borrowedAt) }}</td>
              <td class="px-4 py-3">
                {{ formatDateTime(loan.dueAt) }}
                <span v-if="loan.overdue" class="font-semibold text-error">
                  (quá hạn)
                </span>
              </td>
              <td class="px-4 py-3">
                <template v-if="loan.returnedAt">
                  {{ formatDateTime(loan.returnedAt) }} ·
                  {{
                    CONDITION_LABELS[loan.returnCondition ?? ''] ??
                    loan.returnCondition
                  }}
                </template>
                <span v-else>Chưa trả</span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && !loan.returnedAt"
                  class="flex justify-end gap-2"
                >
                  <USelect
                    :model-value="returnConditions[loan.id] ?? 'good'"
                    :items="
                      Object.entries(CONDITION_LABELS).map(([value, label]) => ({
                        label,
                        value,
                      }))
                    "
                    class="w-36"
                    aria-label="Tình trạng khi trả"
                    @update:model-value="
                      (value: string) => (returnConditions[loan.id] = value)
                    "
                  />
                  <UButton
                    size="sm"
                    icon="i-lucide-undo-2"
                    :loading="busy === `return-${loan.id}`"
                    @click="returnLoan(loan)"
                  >
                    Ghi nhận trả
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="loanTotal > 20"
        v-model:page="loanPage"
        :total="loanTotal"
        :items-per-page="20"
      />
    </section>
  </div>
</template>
