<script setup lang="ts">
import type {
  PrintBatch,
  PrintBatchDetail,
  PrintSummary,
} from '@lms/api-client';

// Bulk printing (phase 9, feature 72): staff
// assemble one print batch per document type
// with one item per recipient, shared paper
// settings and a tracked queue lifecycle, and
// record each item outcome while the batch
// prints. No document is rendered and no printer
// is contacted; the backend stays the gate
// (permissions, lifecycle, item limits).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);

const DOCUMENT_LABELS: Record<string, string> = {
  certificate: 'Chứng chỉ',
  student_card: 'Thẻ học viên',
  receipt: 'Biên lai',
  report_card: 'Bảng điểm / học bạ',
  contract: 'Hợp đồng',
  attendance_sheet: 'Bảng điểm danh',
  exam_paper: 'Đề thi giấy',
  custom: 'Tài liệu khác',
};
const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  queued: 'Đang chờ in',
  printing: 'Đang in',
  completed: 'Đã in xong',
  failed: 'Có mục lỗi',
  cancelled: 'Đã huỷ',
};
const ITEM_STATUS_LABELS: Record<string, string> = {
  pending: 'Chưa in',
  printed: 'Đã in',
  failed: 'Lỗi',
  skipped: 'Bỏ qua',
};
const PAPER_LABELS: Record<string, string> = {
  a4: 'A4',
  a5: 'A5',
  a3: 'A3',
  letter: 'Letter',
  card: 'Thẻ',
};
const PRIORITY_LABELS: Record<string, string> = {
  normal: 'Thường',
  high: 'Cao',
  urgent: 'Khẩn',
};

const summary = ref<PrintSummary | null>(null);
const busy = ref<string | null>(null);

const batches = ref<PrintBatch[]>([]);
const batchesTotal = ref(0);
const batchesPage = ref(1);
const batchesPerPage = ref(20);
const batchesLoading = ref(true);
const batchesError = ref<string | null>(null);
const statusFilter = ref('all');
const documentFilter = ref('all');
const search = ref('');
const selectedBatch = ref<PrintBatchDetail | null>(null);
const detailLoading = ref(false);

const formTitle = ref('');
const formDocumentType = ref('certificate');
const formPaperSize = ref('a4');
const formOrientation = ref('portrait');
const formColorMode = ref('grayscale');
const formDuplex = ref(false);
const formCopies = ref(1);
const formPriority = ref('normal');
const formNote = ref('');
const formItems = ref('');

// One recipient per line: name, optionally
// followed by | reference code | page count.
function parseItems() {
  return formItems.value
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .map((line) => {
      const [name, reference, pages] = line
        .split('|')
        .map((part) => part.trim());
      return {
        recipientName: name ?? '',
        referenceCode: reference || undefined,
        pageCount: pages ? Number(pages) : undefined,
      };
    });
}

async function loadSummary() {
  try {
    summary.value = await api.get<PrintSummary>(
      '/api/v1/print-batches/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadBatches() {
  batchesLoading.value = true;
  batchesError.value = null;
  const params = new URLSearchParams({
    page: String(batchesPage.value),
    perPage: String(batchesPerPage.value),
  });
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (documentFilter.value !== 'all')
    params.set('documentType', documentFilter.value);
  if (search.value.trim()) params.set('search', search.value.trim());
  try {
    const result = await api.getPage<PrintBatch>(
      `/api/v1/print-batches?${params}`,
    );
    batches.value = result.items;
    batchesTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    batchesError.value = errorMessage(error);
  } finally {
    batchesLoading.value = false;
  }
}

async function selectBatch(batch: PrintBatch) {
  detailLoading.value = true;
  try {
    selectedBatch.value = await api.get<PrintBatchDetail>(
      `/api/v1/print-batches/${batch.id}`,
    );
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    detailLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadBatches(), loadSummary()]);
  if (selectedBatch.value) {
    const current = batches.value.find(
      (batch) => batch.id === selectedBatch.value?.id,
    );
    if (current) await selectBatch(current);
  }
}

async function createBatch() {
  const items = parseItems();
  if (!formTitle.value.trim() || !items.length) {
    toast.add({
      title: 'Nhập tiêu đề lô in và ít nhất một người nhận.',
      color: 'error',
    });
    return;
  }
  busy.value = 'create-batch';
  try {
    selectedBatch.value = await api.post<PrintBatchDetail>(
      '/api/v1/print-batches',
      {
        title: formTitle.value.trim(),
        documentType: formDocumentType.value,
        paperSize: formPaperSize.value,
        orientation: formOrientation.value,
        colorMode: formColorMode.value,
        duplex: formDuplex.value,
        copiesPerItem: formCopies.value,
        priority: formPriority.value,
        note: formNote.value.trim() || undefined,
        items,
      },
    );
    toast.add({ title: 'Đã tạo lô in nháp.', color: 'success' });
    formTitle.value = '';
    formNote.value = '';
    formItems.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function transition(
  batch: PrintBatch,
  action: string,
  successTitle: string,
) {
  busy.value = `${action}-${batch.id}`;
  try {
    selectedBatch.value = await api.post<PrintBatchDetail>(
      `/api/v1/print-batches/${batch.id}/${action}`,
      {},
    );
    toast.add({ title: successTitle, color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeBatch(batch: PrintBatch) {
  busy.value = `remove-${batch.id}`;
  try {
    await api.delete(`/api/v1/print-batches/${batch.id}`);
    toast.add({ title: 'Đã xoá lô in.', color: 'success' });
    if (selectedBatch.value?.id === batch.id) selectedBatch.value = null;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function setItemStatus(itemId: string, status: string) {
  if (!selectedBatch.value) return;
  busy.value = `item-${itemId}`;
  try {
    selectedBatch.value = await api.post<PrintBatchDetail>(
      `/api/v1/print-batches/${selectedBatch.value.id}/items/${itemId}/status`,
      { status },
    );
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([batchesPage, batchesPerPage, statusFilter, documentFilter], loadBatches);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">In ấn hàng loạt</h1>
      <p class="text-sm text-muted">
        Gom một lô in theo loại tài liệu (chứng chỉ, thẻ học viên, biên
        lai, bảng điểm, hợp đồng, bảng điểm danh, đề thi giấy) với danh
        sách người nhận, khổ giấy và số bản chung, rồi theo dõi hàng đợi
        và kết quả từng mục. Hệ thống chỉ quản lý lô và hàng đợi: in từ
        màn hình nguồn rồi ghi lại kết quả từng mục tại đây.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đang chờ / Đang in</p>
        <p class="text-2xl font-bold">
          {{ summary.batchesQueued }} / {{ summary.batchesPrinting }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã in xong / Có mục lỗi</p>
        <p class="text-2xl font-bold">
          {{ summary.batchesCompleted }} / {{ summary.batchesFailed }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mục đã in / Tổng số mục</p>
        <p class="text-2xl font-bold">
          {{ summary.itemsPrinted }} / {{ summary.itemsTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tổng số trang (kèm bản sao)</p>
        <p class="text-2xl font-bold">{{ summary.pagesTotal }}</p>
      </div>
    </div>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">Tạo lô in mới</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tiêu đề lô in">
          <UInput v-model="formTitle" class="w-64" />
        </UFormField>
        <UFormField label="Loại tài liệu">
          <USelect
            v-model="formDocumentType"
            :items="
              Object.entries(DOCUMENT_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-48"
          />
        </UFormField>
        <UFormField label="Khổ giấy">
          <USelect
            v-model="formPaperSize"
            :items="
              Object.entries(PAPER_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-28"
          />
        </UFormField>
        <UFormField label="Hướng giấy">
          <USelect
            v-model="formOrientation"
            :items="[
              { label: 'Dọc', value: 'portrait' },
              { label: 'Ngang', value: 'landscape' },
            ]"
            class="w-28"
          />
        </UFormField>
        <UFormField label="Màu in">
          <USelect
            v-model="formColorMode"
            :items="[
              { label: 'Đen trắng', value: 'grayscale' },
              { label: 'Màu', value: 'color' },
            ]"
            class="w-32"
          />
        </UFormField>
        <UFormField label="Bản mỗi mục (1–20)">
          <UInput
            v-model.number="formCopies"
            type="number"
            min="1"
            max="20"
            class="w-28"
          />
        </UFormField>
        <UFormField label="Ưu tiên">
          <USelect
            v-model="formPriority"
            :items="
              Object.entries(PRIORITY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-28"
          />
        </UFormField>
        <UFormField label="In hai mặt">
          <USwitch v-model="formDuplex" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNote" class="w-56" />
        </UFormField>
      </div>
      <UFormField
        label="Danh sách người nhận (mỗi dòng một người: Họ tên | Mã tham chiếu | Số trang)"
      >
        <UTextarea
          v-model="formItems"
          :rows="5"
          class="w-full"
          placeholder="Nguyễn Văn An | CERT-001 | 1"
        />
      </UFormField>
      <UButton
        icon="i-lucide-printer"
        :loading="busy === 'create-batch'"
        @click="createBatch"
      >
        Tạo lô in nháp
      </UButton>
    </section>

    <section class="space-y-4">
      <UAlert
        v-if="batchesError"
        color="error"
        variant="soft"
        :title="batchesError"
        :actions="[{ label: 'Thử lại', onClick: loadBatches }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm theo tiêu đề">
          <UInput v-model="search" class="w-56" @keyup.enter="loadBatches" />
        </UFormField>
        <UFormField label="Loại tài liệu">
          <USelect
            v-model="documentFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(DOCUMENT_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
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
        <USelect
          v-model="batchesPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="batchesLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!batches.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lô in nào khớp bộ lọc.
        <template v-if="canManage">
          Tạo lô in đầu tiên ở biểu mẫu phía trên.
        </template>
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lô in · Loại tài liệu</th>
              <th class="px-4 py-3">Giấy · Bản sao</th>
              <th class="px-4 py-3">Mục · Trang</th>
              <th class="px-4 py-3">Trạng thái · Người tạo</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="batch in batches"
              :key="batch.id"
              class="border-t"
              :class="selectedBatch?.id === batch.id ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                {{ batch.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ DOCUMENT_LABELS[batch.documentType] ?? batch.documentType }}
                  · Ưu tiên {{ PRIORITY_LABELS[batch.priority] ?? batch.priority }}
                  <template v-if="batch.note"> · {{ batch.note }}</template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ PAPER_LABELS[batch.paperSize] ?? batch.paperSize }}
                {{ batch.orientation === 'landscape' ? 'ngang' : 'dọc' }}
                <span class="block text-xs text-muted">
                  {{ batch.colorMode === 'color' ? 'Màu' : 'Đen trắng' }}
                  <template v-if="batch.duplex"> · Hai mặt</template>
                  · {{ batch.copiesPerItem }} bản/mục
                </span>
              </td>
              <td class="px-4 py-3">
                {{ batch.printedCount }}/{{ batch.itemCount }} mục đã in
                <span class="block text-xs text-muted">
                  {{ batch.totalPages }} trang
                  <template v-if="batch.failedCount">
                    · {{ batch.failedCount }} lỗi
                  </template>
                  <template v-if="batch.skippedCount">
                    · {{ batch.skippedCount }} bỏ qua
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[batch.status] ?? batch.status }}
                <span class="block text-xs text-muted">
                  {{ batch.createdByName ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton size="sm" icon="i-lucide-eye" @click="selectBatch(batch)">
                    Xem
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="batch.status === 'draft'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-list-ordered"
                      :loading="busy === `queue-${batch.id}`"
                      @click="transition(batch, 'queue', 'Đã đưa lô in vào hàng đợi.')"
                    >
                      Vào hàng đợi
                    </UButton>
                    <UButton
                      v-if="batch.status === 'queued'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-play"
                      :loading="busy === `start-${batch.id}`"
                      @click="transition(batch, 'start', 'Đã bắt đầu in lô.')"
                    >
                      Bắt đầu in
                    </UButton>
                    <UButton
                      v-if="batch.status === 'printing'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-check"
                      :loading="busy === `complete-${batch.id}`"
                      @click="transition(batch, 'complete', 'Đã kết thúc lô in.')"
                    >
                      Kết thúc
                    </UButton>
                    <UButton
                      v-if="['draft', 'queued', 'printing'].includes(batch.status)"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-ban"
                      :loading="busy === `cancel-${batch.id}`"
                      @click="transition(batch, 'cancel', 'Đã huỷ lô in.')"
                    >
                      Huỷ
                    </UButton>
                    <UButton
                      v-if="!['queued', 'printing'].includes(batch.status)"
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `remove-${batch.id}`"
                      @click="removeBatch(batch)"
                    >
                      Xoá
                    </UButton>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <UPagination
        v-if="batchesTotal > batchesPerPage"
        v-model:page="batchesPage"
        :total="batchesTotal"
        :items-per-page="batchesPerPage"
      />

      <section v-if="detailLoading" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </section>
      <section
        v-else-if="selectedBatch"
        class="space-y-4 rounded-lg border p-4"
      >
        <div>
          <h2 class="font-semibold">{{ selectedBatch.title }}</h2>
          <p class="text-sm text-muted">
            {{ DOCUMENT_LABELS[selectedBatch.documentType] ?? selectedBatch.documentType }}
            · {{ STATUS_LABELS[selectedBatch.status] ?? selectedBatch.status }}
            · {{ selectedBatch.printedCount }}/{{ selectedBatch.itemCount }}
            mục đã in · {{ selectedBatch.totalPages }} trang
          </p>
          <p v-if="selectedBatch.note" class="mt-1 text-sm">
            {{ selectedBatch.note }}
          </p>
        </div>

        <div class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">#</th>
                <th class="px-4 py-3">Người nhận</th>
                <th class="px-4 py-3">Mã tham chiếu</th>
                <th class="px-4 py-3">Số trang</th>
                <th class="px-4 py-3">Trạng thái</th>
                <th class="px-4 py-3 text-right">Ghi kết quả</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="item in selectedBatch.items"
                :key="item.id"
                class="border-t"
              >
                <td class="px-4 py-3">{{ item.sequence }}</td>
                <td class="px-4 py-3 font-medium">
                  {{ item.recipientName }}
                  <span v-if="item.note" class="block text-xs font-normal text-muted">
                    {{ item.note }}
                  </span>
                </td>
                <td class="px-4 py-3">{{ item.referenceCode ?? '—' }}</td>
                <td class="px-4 py-3">{{ item.pageCount }}</td>
                <td class="px-4 py-3">
                  {{ ITEM_STATUS_LABELS[item.status] ?? item.status }}
                </td>
                <td class="px-4 py-3">
                  <div
                    v-if="
                      canManage &&
                      ['queued', 'printing'].includes(selectedBatch.status)
                    "
                    class="flex justify-end gap-2"
                  >
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-check"
                      :loading="busy === `item-${item.id}`"
                      @click="setItemStatus(item.id, 'printed')"
                    >
                      Đã in
                    </UButton>
                    <UButton
                      size="sm"
                      variant="soft"
                      color="error"
                      icon="i-lucide-x"
                      :loading="busy === `item-${item.id}`"
                      @click="setItemStatus(item.id, 'failed')"
                    >
                      Lỗi
                    </UButton>
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-skip-forward"
                      :loading="busy === `item-${item.id}`"
                      @click="setItemStatus(item.id, 'skipped')"
                    >
                      Bỏ qua
                    </UButton>
                  </div>
                  <span v-else class="block text-right text-muted">—</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>
    </section>
  </div>
</template>
