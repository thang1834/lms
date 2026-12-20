<script setup lang="ts">
import type {
  DataMigrationBatch,
  DataMigrationMinute,
  DataMigrationReconciliationLine,
  DataMigrationSummary,
} from '@lms/api-client';

// Data migration and reconciliation (phase 2,
// feature 85): SUPER_ADMIN / ACADEMIC_MANAGER keep
// the batch ledger, record source-vs-target counts
// per dataset, run in parallel and sign off only
// when no discrepancy is unresolved. The backend
// stays the gate (permissions, four-eyes sign-off).
const api = useApi();
const toast = useToast();

const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  in_progress: 'Đang di trú',
  parallel_run: 'Chạy song song',
  signed_off: 'Đã chốt',
  rolled_back: 'Đã quay lui',
  cancelled: 'Đã huỷ',
};
const DATASET_LABELS: Record<string, string> = {
  students: 'Học viên',
  teachers: 'Giáo viên',
  classes: 'Lớp học',
  enrollments: 'Ghi danh',
  subjects: 'Môn học',
  courses: 'Khoá học',
  invoices: 'Hoá đơn',
  other: 'Khác',
};
const LINE_STATUS_LABELS: Record<string, string> = {
  matched: 'Khớp',
  unresolved: 'Còn chênh lệch',
  accepted: 'Đã chấp nhận chênh lệch',
};
const MINUTE_KIND_LABELS: Record<string, string> = {
  parallel_run: 'Chạy song song',
  sign_off: 'Chốt đợt',
  rollback: 'Quay lui',
  note: 'Ghi chú',
};
const OUTCOME_LABELS: Record<string, string> = {
  passed: 'Đạt',
  failed: 'Không đạt',
  not_applicable: '—',
};
const TERMINAL = ['signed_off', 'rolled_back', 'cancelled'];

const summary = ref<DataMigrationSummary | null>(null);
const batches = ref<DataMigrationBatch[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const loading = ref(true);
const loadError = ref<string | null>(null);
const busy = ref<string | null>(null);
const search = ref('');
const statusFilter = ref('all');

const editingId = ref<string | null>(null);
const formCode = ref('');
const formName = ref('');
const formSourceSystem = ref('');
const formCutoverDate = ref('');
const formNote = ref('');

const selected = ref<DataMigrationBatch | null>(null);
const lines = ref<DataMigrationReconciliationLine[]>([]);
const linesLoading = ref(false);
const linesError = ref<string | null>(null);
const lineDataset = ref('students');
const lineSourceCount = ref(0);
const lineTargetCount = ref(0);
const lineAccepted = ref(false);
const lineExplanation = ref('');

const minutes = ref<DataMigrationMinute[]>([]);
const minuteTotal = ref(0);
const minutePage = ref(1);
const minutesLoading = ref(false);
const minutesError = ref<string | null>(null);
const minuteKind = ref('parallel_run');
const minuteTitle = ref('');
const minuteContent = ref('');
const minuteOutcome = ref('not_applicable');

const actionNote = ref('');
const rollbackReason = ref('');

const selectedLocked = computed(
  () => !selected.value || TERMINAL.includes(selected.value.status),
);

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    dateStyle: 'short',
    timeStyle: 'short',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function loadSummary() {
  try {
    summary.value = await api.get<DataMigrationSummary>(
      '/api/v1/data-migrations/summary',
    );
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
  try {
    const result = await api.getPage<DataMigrationBatch>(
      `/api/v1/data-migrations?${params}`,
    );
    batches.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
    if (selected.value) {
      selected.value =
        result.items.find((batch) => batch.id === selected.value?.id) ??
        selected.value;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function loadLines() {
  if (!selected.value) return;
  linesLoading.value = true;
  linesError.value = null;
  try {
    lines.value = await api.get<DataMigrationReconciliationLine[]>(
      `/api/v1/data-migrations/${selected.value.id}/lines`,
    );
  } catch (error) {
    linesError.value = errorMessage(error);
  } finally {
    linesLoading.value = false;
  }
}

async function loadMinutes() {
  if (!selected.value) return;
  minutesLoading.value = true;
  minutesError.value = null;
  try {
    const result = await api.getPage<DataMigrationMinute>(
      `/api/v1/data-migrations/${selected.value.id}/minutes?page=${minutePage.value}&perPage=20`,
    );
    minutes.value = result.items;
    minuteTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    minutesError.value = errorMessage(error);
  } finally {
    minutesLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([load(), loadSummary(), loadLines(), loadMinutes()]);
}

async function selectBatch(batch: DataMigrationBatch) {
  selected.value = batch;
  minutePage.value = 1;
  actionNote.value = '';
  rollbackReason.value = '';
  await Promise.all([loadLines(), loadMinutes()]);
}

function resetForm() {
  editingId.value = null;
  formCode.value = '';
  formName.value = '';
  formSourceSystem.value = '';
  formCutoverDate.value = '';
  formNote.value = '';
}

function editBatch(batch: DataMigrationBatch) {
  editingId.value = batch.id;
  formCode.value = batch.code;
  formName.value = batch.name;
  formSourceSystem.value = batch.sourceSystem;
  formCutoverDate.value = batch.plannedCutoverDate ?? '';
  formNote.value = batch.note ?? '';
}

async function saveBatch() {
  if (!formCode.value.trim() || !formName.value.trim() || !formSourceSystem.value.trim()) {
    toast.add({
      title: 'Nhập mã đợt, tên đợt và hệ thống nguồn trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save';
  const body = {
    code: formCode.value.trim(),
    name: formName.value.trim(),
    sourceSystem: formSourceSystem.value.trim(),
    plannedCutoverDate: formCutoverDate.value || undefined,
    note: formNote.value.trim() || undefined,
  };
  try {
    if (editingId.value) {
      await api.put<DataMigrationBatch>(
        `/api/v1/data-migrations/${editingId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật đợt di trú.', color: 'success' });
    } else {
      const created = await api.post<DataMigrationBatch>(
        '/api/v1/data-migrations',
        body,
      );
      toast.add({ title: 'Đã tạo đợt di trú.', color: 'success' });
      selected.value = created;
    }
    resetForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeBatch(batch: DataMigrationBatch) {
  busy.value = `remove-${batch.id}`;
  try {
    await api.delete(`/api/v1/data-migrations/${batch.id}`);
    toast.add({ title: 'Đã xoá đợt di trú nháp.', color: 'success' });
    if (selected.value?.id === batch.id) selected.value = null;
    if (editingId.value === batch.id) resetForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function runAction(action: string, successTitle: string) {
  if (!selected.value) return;
  if (action === 'rollback' && !rollbackReason.value.trim()) {
    toast.add({ title: 'Nhập lý do quay lui trước.', color: 'error' });
    return;
  }
  busy.value = action;
  const body =
    action === 'rollback'
      ? { reason: rollbackReason.value.trim() }
      : action === 'start'
        ? undefined
        : { note: actionNote.value.trim() || undefined };
  try {
    selected.value = await api.post<DataMigrationBatch>(
      `/api/v1/data-migrations/${selected.value.id}/${action}`,
      body,
    );
    toast.add({ title: successTitle, color: 'success' });
    actionNote.value = '';
    rollbackReason.value = '';
    minutePage.value = 1;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function editLine(line: DataMigrationReconciliationLine) {
  lineDataset.value = line.datasetCode;
  lineSourceCount.value = line.sourceCount;
  lineTargetCount.value = line.targetCount;
  lineAccepted.value = line.acceptedDiscrepancy;
  lineExplanation.value = line.explanation ?? '';
}

async function saveLine() {
  if (!selected.value) return;
  if (lineAccepted.value && !lineExplanation.value.trim()) {
    toast.add({
      title: 'Chấp nhận chênh lệch phải kèm giải thích.',
      color: 'error',
    });
    return;
  }
  busy.value = 'line';
  try {
    await api.post<DataMigrationReconciliationLine>(
      `/api/v1/data-migrations/${selected.value.id}/lines`,
      {
        datasetCode: lineDataset.value,
        sourceCount: Number(lineSourceCount.value) || 0,
        targetCount: Number(lineTargetCount.value) || 0,
        acceptedDiscrepancy: lineAccepted.value,
        explanation: lineExplanation.value.trim() || undefined,
      },
    );
    toast.add({ title: 'Đã ghi dòng đối chiếu.', color: 'success' });
    lineAccepted.value = false;
    lineExplanation.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeLine(line: DataMigrationReconciliationLine) {
  if (!selected.value) return;
  busy.value = `line-remove-${line.id}`;
  try {
    await api.delete(
      `/api/v1/data-migrations/${selected.value.id}/lines/${line.id}`,
    );
    toast.add({ title: 'Đã xoá dòng đối chiếu.', color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function saveMinute() {
  if (!selected.value) return;
  if (!minuteTitle.value.trim() || !minuteContent.value.trim()) {
    toast.add({ title: 'Nhập tiêu đề và nội dung biên bản trước.', color: 'error' });
    return;
  }
  busy.value = 'minute';
  try {
    await api.post<DataMigrationMinute>(
      `/api/v1/data-migrations/${selected.value.id}/minutes`,
      {
        kind: minuteKind.value,
        title: minuteTitle.value.trim(),
        content: minuteContent.value.trim(),
        outcome: minuteOutcome.value,
      },
    );
    toast.add({ title: 'Đã ghi biên bản.', color: 'success' });
    minuteTitle.value = '';
    minuteContent.value = '';
    minuteOutcome.value = 'not_applicable';
    minutePage.value = 1;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([page, perPage, statusFilter], load);
watch(minutePage, loadMinutes);
onMounted(async () => {
  await Promise.all([load(), loadSummary()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Di trú dữ liệu & đối chiếu</h1>
      <p class="text-sm text-muted">
        Sổ đợt di trú từ hệ thống nguồn: đối chiếu số lượng nguồn–đích theo
        bộ dữ liệu, chạy song song, chốt đợt khi không còn chênh lệch chưa
        xử lý, kèm biên bản quay lui.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tổng đợt di trú</p>
        <p class="text-2xl font-bold">{{ summary.total }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đang di trú / Chạy song song</p>
        <p class="text-2xl font-bold">
          {{ summary.inProgress }} / {{ summary.parallelRun }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã chốt / Đã quay lui</p>
        <p class="text-2xl font-bold">
          {{ summary.signedOff }} / {{ summary.rolledBack }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Chênh lệch chưa xử lý</p>
        <p
          class="text-2xl font-bold"
          :class="summary.unresolvedDiscrepancies ? 'text-error' : ''"
        >
          {{ summary.unresolvedDiscrepancies }}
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

    <section class="space-y-3">
      <h2 class="font-semibold">
        {{ editingId ? 'Sửa đợt di trú' : 'Tạo đợt di trú' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã đợt">
          <UInput v-model="formCode" class="w-40" placeholder="MIG-2026-01" />
        </UFormField>
        <UFormField label="Tên đợt">
          <UInput v-model="formName" class="w-64" />
        </UFormField>
        <UFormField label="Hệ thống nguồn">
          <UInput v-model="formSourceSystem" class="w-56" />
        </UFormField>
        <UFormField label="Ngày cắt chuyển dự kiến">
          <UInput v-model="formCutoverDate" type="date" class="w-44" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNote" class="w-64" />
        </UFormField>
        <UButton icon="i-lucide-save" :loading="busy === 'save'" @click="saveBatch">
          {{ editingId ? 'Lưu thay đổi' : 'Tạo đợt' }}
        </UButton>
        <UButton v-if="editingId" variant="soft" @click="resetForm">
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tìm mã / tên / hệ thống nguồn">
        <UInput v-model="search" class="w-72" @keyup.enter="load" />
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
      v-else-if="!batches.length"
      class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
    >
      Chưa có đợt di trú nào khớp bộ lọc.
    </div>
    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full text-sm">
        <thead class="bg-muted/50 text-left">
          <tr>
            <th class="px-4 py-3">Mã · Tên đợt</th>
            <th class="px-4 py-3">Hệ thống nguồn</th>
            <th class="px-4 py-3">Trạng thái</th>
            <th class="px-4 py-3">Đối chiếu</th>
            <th class="px-4 py-3">Cắt chuyển dự kiến</th>
            <th class="px-4 py-3 text-right">Thao tác</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="batch in batches"
            :key="batch.id"
            class="border-t"
            :class="selected?.id === batch.id ? 'bg-muted/30' : ''"
          >
            <td class="px-4 py-3 font-medium">
              {{ batch.code }} · {{ batch.name }}
              <span v-if="batch.createdByName" class="block text-xs text-muted">
                Người tạo: {{ batch.createdByName }}
              </span>
            </td>
            <td class="px-4 py-3">{{ batch.sourceSystem }}</td>
            <td class="px-4 py-3">
              {{ STATUS_LABELS[batch.status] ?? batch.status }}
            </td>
            <td class="px-4 py-3">
              {{ batch.lineCount }} dòng
              <span
                v-if="batch.unresolvedDiscrepancies"
                class="font-semibold text-error"
              >
                · {{ batch.unresolvedDiscrepancies }} chênh lệch chưa xử lý
              </span>
              <span v-if="batch.acceptedDiscrepancies" class="text-muted">
                · {{ batch.acceptedDiscrepancies }} đã chấp nhận
              </span>
            </td>
            <td class="px-4 py-3">{{ batch.plannedCutoverDate ?? '—' }}</td>
            <td class="px-4 py-3">
              <div class="flex justify-end gap-2">
                <UButton
                  size="sm"
                  icon="i-lucide-list-checks"
                  @click="selectBatch(batch)"
                >
                  Đối chiếu
                </UButton>
                <UButton
                  v-if="!TERMINAL.includes(batch.status)"
                  size="sm"
                  variant="soft"
                  icon="i-lucide-pencil"
                  @click="editBatch(batch)"
                >
                  Sửa
                </UButton>
                <UButton
                  v-if="batch.status === 'draft'"
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-trash-2"
                  :loading="busy === `remove-${batch.id}`"
                  @click="removeBatch(batch)"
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

    <section v-if="selected" class="space-y-4 rounded-lg border p-4">
      <div>
        <h2 class="font-semibold">
          {{ selected.code }} · {{ selected.name }} —
          {{ STATUS_LABELS[selected.status] ?? selected.status }}
        </h2>
        <p class="text-sm text-muted">
          Nguồn: {{ selected.sourceSystem }}
          <span v-if="selected.signedOffAt">
            · Đã chốt {{ formatDateTime(selected.signedOffAt) }}
            <template v-if="selected.signedOffByName">
              bởi {{ selected.signedOffByName }}
            </template>
          </span>
          <span v-if="selected.rolledBackAt">
            · Đã quay lui {{ formatDateTime(selected.rolledBackAt) }}:
            {{ selected.rollbackReason }}
          </span>
        </p>
      </div>

      <div v-if="!selectedLocked" class="space-y-3">
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Ghi chú biên bản cho thao tác">
            <UInput v-model="actionNote" class="w-80" />
          </UFormField>
          <UButton
            v-if="selected.status === 'draft'"
            icon="i-lucide-play"
            :loading="busy === 'start'"
            @click="runAction('start', 'Đã bắt đầu đợt di trú.')"
          >
            Bắt đầu di trú
          </UButton>
          <UButton
            v-if="selected.status === 'in_progress'"
            icon="i-lucide-git-compare-arrows"
            :loading="busy === 'parallel-run'"
            @click="runAction('parallel-run', 'Đã chuyển sang chạy song song.')"
          >
            Chạy song song
          </UButton>
          <UButton
            v-if="['in_progress', 'parallel_run'].includes(selected.status)"
            icon="i-lucide-badge-check"
            :loading="busy === 'sign-off'"
            @click="runAction('sign-off', 'Đã chốt đợt di trú.')"
          >
            Chốt đợt
          </UButton>
          <UButton
            v-if="['draft', 'in_progress'].includes(selected.status)"
            color="error"
            variant="soft"
            icon="i-lucide-ban"
            :loading="busy === 'cancel'"
            @click="runAction('cancel', 'Đã huỷ đợt di trú.')"
          >
            Huỷ đợt
          </UButton>
        </div>
        <div
          v-if="['in_progress', 'parallel_run'].includes(selected.status)"
          class="flex flex-wrap items-end gap-3"
        >
          <UFormField label="Lý do quay lui (bắt buộc khi quay lui)">
            <UInput v-model="rollbackReason" class="w-96" />
          </UFormField>
          <UButton
            color="error"
            variant="soft"
            icon="i-lucide-undo-2"
            :loading="busy === 'rollback'"
            @click="runAction('rollback', 'Đã ghi nhận quay lui đợt di trú.')"
          >
            Quay lui
          </UButton>
        </div>
      </div>
      <div
        v-else-if="selected.status === 'signed_off'"
        class="flex flex-wrap items-end gap-3"
      >
        <UFormField label="Lý do quay lui sau chốt (bắt buộc)">
          <UInput v-model="rollbackReason" class="w-96" />
        </UFormField>
        <UButton
          color="error"
          variant="soft"
          icon="i-lucide-undo-2"
          :loading="busy === 'rollback'"
          @click="runAction('rollback', 'Đã ghi nhận quay lui đợt di trú.')"
        >
          Quay lui
        </UButton>
      </div>

      <div class="space-y-3">
        <h3 class="font-semibold">Đối chiếu số lượng nguồn – đích</h3>
        <UAlert
          v-if="linesError"
          color="error"
          variant="soft"
          :title="linesError"
          :actions="[{ label: 'Thử lại', onClick: loadLines }]"
        />
        <div v-if="!selectedLocked" class="flex flex-wrap items-end gap-3">
          <UFormField label="Bộ dữ liệu">
            <USelect
              v-model="lineDataset"
              :items="
                Object.entries(DATASET_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-44"
            />
          </UFormField>
          <UFormField label="Số lượng nguồn">
            <UInput v-model="lineSourceCount" type="number" min="0" class="w-36" />
          </UFormField>
          <UFormField label="Số lượng đích">
            <UInput v-model="lineTargetCount" type="number" min="0" class="w-36" />
          </UFormField>
          <UFormField label="Chấp nhận chênh lệch">
            <USwitch v-model="lineAccepted" />
          </UFormField>
          <UFormField label="Giải thích chênh lệch">
            <UInput v-model="lineExplanation" class="w-80" />
          </UFormField>
          <UButton icon="i-lucide-save" :loading="busy === 'line'" @click="saveLine">
            Ghi đối chiếu
          </UButton>
        </div>
        <div v-if="linesLoading" class="space-y-3">
          <USkeleton class="h-40 w-full" />
        </div>
        <div
          v-else-if="!lines.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có dòng đối chiếu nào cho đợt này.
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Bộ dữ liệu</th>
                <th class="px-4 py-3">Nguồn</th>
                <th class="px-4 py-3">Đích</th>
                <th class="px-4 py-3">Chênh lệch</th>
                <th class="px-4 py-3">Trạng thái</th>
                <th class="px-4 py-3">Giải thích</th>
                <th class="px-4 py-3 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="line in lines" :key="line.id" class="border-t">
                <td class="px-4 py-3 font-medium">
                  {{ DATASET_LABELS[line.datasetCode] ?? line.datasetCode }}
                </td>
                <td class="px-4 py-3">{{ line.sourceCount }}</td>
                <td class="px-4 py-3">{{ line.targetCount }}</td>
                <td
                  class="px-4 py-3"
                  :class="line.discrepancy ? 'font-semibold text-error' : ''"
                >
                  {{ line.discrepancy > 0 ? `+${line.discrepancy}` : line.discrepancy }}
                </td>
                <td class="px-4 py-3">
                  {{ LINE_STATUS_LABELS[line.status] ?? line.status }}
                </td>
                <td class="px-4 py-3">{{ line.explanation ?? '—' }}</td>
                <td class="px-4 py-3">
                  <div v-if="!selectedLocked" class="flex justify-end gap-2">
                    <UButton size="sm" variant="soft" icon="i-lucide-pencil" @click="editLine(line)">
                      Sửa
                    </UButton>
                    <UButton
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `line-remove-${line.id}`"
                      @click="removeLine(line)"
                    >
                      Xoá
                    </UButton>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </div>

      <div class="space-y-3">
        <h3 class="font-semibold">Biên bản chạy song song / quay lui</h3>
        <UAlert
          v-if="minutesError"
          color="error"
          variant="soft"
          :title="minutesError"
          :actions="[{ label: 'Thử lại', onClick: loadMinutes }]"
        />
        <div v-if="!selectedLocked" class="flex flex-wrap items-end gap-3">
          <UFormField label="Loại biên bản">
            <USelect
              v-model="minuteKind"
              :items="[
                { label: 'Chạy song song', value: 'parallel_run' },
                { label: 'Ghi chú', value: 'note' },
              ]"
              class="w-44"
            />
          </UFormField>
          <UFormField label="Tiêu đề">
            <UInput v-model="minuteTitle" class="w-64" />
          </UFormField>
          <UFormField label="Kết quả">
            <USelect
              v-model="minuteOutcome"
              :items="
                Object.entries(OUTCOME_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-36"
            />
          </UFormField>
          <UFormField label="Nội dung">
            <UTextarea v-model="minuteContent" class="w-96" :rows="2" />
          </UFormField>
          <UButton icon="i-lucide-file-plus-2" :loading="busy === 'minute'" @click="saveMinute">
            Ghi biên bản
          </UButton>
        </div>
        <div v-if="minutesLoading" class="space-y-3">
          <USkeleton class="h-40 w-full" />
        </div>
        <div
          v-else-if="!minutes.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có biên bản nào cho đợt này.
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Loại</th>
                <th class="px-4 py-3">Tiêu đề · Nội dung</th>
                <th class="px-4 py-3">Kết quả</th>
                <th class="px-4 py-3">Người ghi</th>
                <th class="px-4 py-3">Thời điểm</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="minute in minutes" :key="minute.id" class="border-t">
                <td class="px-4 py-3">
                  {{ MINUTE_KIND_LABELS[minute.kind] ?? minute.kind }}
                </td>
                <td class="px-4 py-3 font-medium">
                  {{ minute.title }}
                  <span class="block text-xs font-normal text-muted">
                    {{ minute.content }}
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ OUTCOME_LABELS[minute.outcome] ?? minute.outcome }}
                </td>
                <td class="px-4 py-3">{{ minute.createdByName ?? '—' }}</td>
                <td class="px-4 py-3">{{ formatDateTime(minute.createdAt) }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <UPagination
          v-if="minuteTotal > 20"
          v-model:page="minutePage"
          :total="minuteTotal"
          :items-per-page="20"
        />
      </div>
    </section>
  </div>
</template>
