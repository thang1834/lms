<script setup lang="ts">
import type {
  ReleaseGateCheck,
  ReleaseMinute,
  ReleaseRecord,
  ReleaseSummary,
} from '@lms/api-client';

// Release management and rollback (phase 9,
// feature 87): SUPER_ADMIN / ACADEMIC_MANAGER keep
// the release ledger, record pre-release gate
// checks, approve only when the gate is green and a
// rollback plan is written, then record the release
// or its rollback. This page records decisions
// only; it deploys nothing. The backend stays the
// gate (permissions, four-eyes approval/rollback).
const api = useApi();
const toast = useToast();

const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  in_review: 'Chờ phê duyệt',
  approved: 'Đã phê duyệt',
  released: 'Đã phát hành',
  rolled_back: 'Đã quay lui',
  cancelled: 'Đã huỷ',
};
const ENVIRONMENT_LABELS: Record<string, string> = {
  production: 'Production',
  staging: 'Staging',
  desktop: 'Desktop',
  mobile: 'Mobile',
  other: 'Khác',
};
const CHECK_LABELS: Record<string, string> = {
  tests: 'Kiểm thử tự động',
  backup: 'Sao lưu trước phát hành',
  migration: 'Migration CSDL',
  security_review: 'Rà soát bảo mật',
  smoke_test: 'Smoke test',
  documentation: 'Tài liệu',
  rollback_plan: 'Kế hoạch quay lui',
  other: 'Khác',
};
const CHECK_STATUS_LABELS: Record<string, string> = {
  pending: 'Đang chờ',
  passed: 'Đạt',
  failed: 'Không đạt',
  waived: 'Đã miễn trừ',
};
const MINUTE_KIND_LABELS: Record<string, string> = {
  review: 'Rà soát',
  approval: 'Phê duyệt',
  release: 'Phát hành',
  rollback: 'Quay lui',
  note: 'Ghi chú',
};
const OUTCOME_LABELS: Record<string, string> = {
  passed: 'Đạt',
  failed: 'Không đạt',
  not_applicable: '—',
};

const summary = ref<ReleaseSummary | null>(null);
const releases = ref<ReleaseRecord[]>([]);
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
const formVersion = ref('');
const formTitle = ref('');
const formEnvironment = ref('production');
const formPlannedDate = ref('');
const formPreviousVersion = ref('');
const formRollbackPlan = ref('');
const formNote = ref('');

const selected = ref<ReleaseRecord | null>(null);
const checks = ref<ReleaseGateCheck[]>([]);
const checksLoading = ref(false);
const checksError = ref<string | null>(null);
const checkCode = ref('tests');
const checkStatus = ref('pending');
const checkEvidence = ref('');
const checkExplanation = ref('');

const minutes = ref<ReleaseMinute[]>([]);
const minuteTotal = ref(0);
const minutePage = ref(1);
const minutesLoading = ref(false);
const minutesError = ref<string | null>(null);
const minuteKind = ref('review');
const minuteTitle = ref('');
const minuteContent = ref('');
const minuteOutcome = ref('not_applicable');

const actionNote = ref('');
const rollbackReason = ref('');

const selectedLocked = computed(
  () =>
    !selected.value ||
    !['draft', 'in_review'].includes(selected.value.status),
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
    summary.value = await api.get<ReleaseSummary>('/api/v1/releases/summary');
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
    const result = await api.getPage<ReleaseRecord>(
      `/api/v1/releases?${params}`,
    );
    releases.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
    if (selected.value) {
      selected.value =
        result.items.find((release) => release.id === selected.value?.id) ??
        selected.value;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function loadChecks() {
  if (!selected.value) return;
  checksLoading.value = true;
  checksError.value = null;
  try {
    checks.value = await api.get<ReleaseGateCheck[]>(
      `/api/v1/releases/${selected.value.id}/checks`,
    );
  } catch (error) {
    checksError.value = errorMessage(error);
  } finally {
    checksLoading.value = false;
  }
}

async function loadMinutes() {
  if (!selected.value) return;
  minutesLoading.value = true;
  minutesError.value = null;
  try {
    const result = await api.getPage<ReleaseMinute>(
      `/api/v1/releases/${selected.value.id}/minutes?page=${minutePage.value}&perPage=20`,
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
  await Promise.all([load(), loadSummary(), loadChecks(), loadMinutes()]);
}

async function selectRelease(release: ReleaseRecord) {
  selected.value = release;
  minutePage.value = 1;
  actionNote.value = '';
  rollbackReason.value = '';
  await Promise.all([loadChecks(), loadMinutes()]);
}

function resetForm() {
  editingId.value = null;
  formCode.value = '';
  formVersion.value = '';
  formTitle.value = '';
  formEnvironment.value = 'production';
  formPlannedDate.value = '';
  formPreviousVersion.value = '';
  formRollbackPlan.value = '';
  formNote.value = '';
}

function editRelease(release: ReleaseRecord) {
  editingId.value = release.id;
  formCode.value = release.code;
  formVersion.value = release.versionLabel;
  formTitle.value = release.title;
  formEnvironment.value = release.environment;
  formPlannedDate.value = release.plannedReleaseDate ?? '';
  formPreviousVersion.value = release.previousVersionLabel ?? '';
  formRollbackPlan.value = release.rollbackPlan ?? '';
  formNote.value = release.note ?? '';
}

async function saveRelease() {
  if (!formCode.value.trim() || !formVersion.value.trim() || !formTitle.value.trim()) {
    toast.add({
      title: 'Nhập mã, phiên bản và tiêu đề bản phát hành trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save';
  const body = {
    code: formCode.value.trim(),
    versionLabel: formVersion.value.trim(),
    title: formTitle.value.trim(),
    environment: formEnvironment.value,
    plannedReleaseDate: formPlannedDate.value || undefined,
    previousVersionLabel: formPreviousVersion.value.trim() || undefined,
    rollbackPlan: formRollbackPlan.value.trim() || undefined,
    note: formNote.value.trim() || undefined,
  };
  try {
    if (editingId.value) {
      await api.put<ReleaseRecord>(`/api/v1/releases/${editingId.value}`, body);
      toast.add({ title: 'Đã cập nhật bản phát hành.', color: 'success' });
    } else {
      const created = await api.post<ReleaseRecord>('/api/v1/releases', body);
      toast.add({ title: 'Đã tạo bản phát hành.', color: 'success' });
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

async function removeRelease(release: ReleaseRecord) {
  busy.value = `remove-${release.id}`;
  try {
    await api.delete(`/api/v1/releases/${release.id}`);
    toast.add({ title: 'Đã xoá bản phát hành nháp.', color: 'success' });
    if (selected.value?.id === release.id) selected.value = null;
    if (editingId.value === release.id) resetForm();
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
      : { note: actionNote.value.trim() || undefined };
  try {
    selected.value = await api.post<ReleaseRecord>(
      `/api/v1/releases/${selected.value.id}/${action}`,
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

function editCheck(check: ReleaseGateCheck) {
  checkCode.value = check.checkCode;
  checkStatus.value = check.status;
  checkEvidence.value = check.evidenceNote ?? '';
  checkExplanation.value = check.explanation ?? '';
}

async function saveCheck() {
  if (!selected.value) return;
  if (checkStatus.value === 'passed' && !checkEvidence.value.trim()) {
    toast.add({ title: 'Kiểm tra đạt phải kèm bằng chứng.', color: 'error' });
    return;
  }
  if (checkStatus.value === 'waived' && !checkExplanation.value.trim()) {
    toast.add({ title: 'Miễn trừ kiểm tra phải kèm giải thích.', color: 'error' });
    return;
  }
  busy.value = 'check';
  try {
    await api.post<ReleaseGateCheck>(
      `/api/v1/releases/${selected.value.id}/checks`,
      {
        checkCode: checkCode.value,
        status: checkStatus.value,
        evidenceNote: checkEvidence.value.trim() || undefined,
        explanation: checkExplanation.value.trim() || undefined,
      },
    );
    toast.add({ title: 'Đã ghi kiểm tra cổng.', color: 'success' });
    checkEvidence.value = '';
    checkExplanation.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeCheck(check: ReleaseGateCheck) {
  if (!selected.value) return;
  busy.value = `check-remove-${check.id}`;
  try {
    await api.delete(`/api/v1/releases/${selected.value.id}/checks/${check.id}`);
    toast.add({ title: 'Đã xoá kiểm tra cổng.', color: 'success' });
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
    await api.post<ReleaseMinute>(`/api/v1/releases/${selected.value.id}/minutes`, {
      kind: minuteKind.value,
      title: minuteTitle.value.trim(),
      content: minuteContent.value.trim(),
      outcome: minuteOutcome.value,
    });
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
      <h1 class="text-2xl font-bold">Phát hành & quay lui</h1>
      <p class="text-sm text-muted">
        Sổ bản phát hành: kiểm tra cổng trước phát hành, phê duyệt bốn mắt
        khi cổng xanh và đã có kế hoạch quay lui, ghi nhận phát hành/quay
        lui kèm biên bản. Trang này chỉ ghi nhận quyết định, không tự
        deploy hay quay lui.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tổng bản phát hành</p>
        <p class="text-2xl font-bold">{{ summary.total }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Chờ phê duyệt / Đã phê duyệt</p>
        <p class="text-2xl font-bold">
          {{ summary.inReview }} / {{ summary.approved }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã phát hành / Đã quay lui</p>
        <p class="text-2xl font-bold">
          {{ summary.released }} / {{ summary.rolledBack }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Kiểm tra cổng đang chặn</p>
        <p
          class="text-2xl font-bold"
          :class="summary.blockingChecks ? 'text-error' : ''"
        >
          {{ summary.blockingChecks }}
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
        {{ editingId ? 'Sửa bản phát hành' : 'Tạo bản phát hành' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã bản phát hành">
          <UInput v-model="formCode" class="w-40" placeholder="REL-2026-01" />
        </UFormField>
        <UFormField label="Phiên bản">
          <UInput v-model="formVersion" class="w-36" placeholder="v1.2.3" />
        </UFormField>
        <UFormField label="Tiêu đề">
          <UInput v-model="formTitle" class="w-64" />
        </UFormField>
        <UFormField label="Môi trường">
          <USelect
            v-model="formEnvironment"
            :items="
              Object.entries(ENVIRONMENT_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Ngày phát hành dự kiến">
          <UInput v-model="formPlannedDate" type="date" class="w-44" />
        </UFormField>
        <UFormField label="Phiên bản trước">
          <UInput v-model="formPreviousVersion" class="w-36" placeholder="v1.2.2" />
        </UFormField>
        <UFormField label="Kế hoạch quay lui (bắt buộc để phê duyệt)">
          <UTextarea v-model="formRollbackPlan" class="w-96" :rows="2" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNote" class="w-64" />
        </UFormField>
        <UButton icon="i-lucide-save" :loading="busy === 'save'" @click="saveRelease">
          {{ editingId ? 'Lưu thay đổi' : 'Tạo bản phát hành' }}
        </UButton>
        <UButton v-if="editingId" variant="soft" @click="resetForm">
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tìm mã / phiên bản / tiêu đề">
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
      v-else-if="!releases.length"
      class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
    >
      Chưa có bản phát hành nào khớp bộ lọc.
    </div>
    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full text-sm">
        <thead class="bg-muted/50 text-left">
          <tr>
            <th class="px-4 py-3">Mã · Tiêu đề</th>
            <th class="px-4 py-3">Phiên bản · Môi trường</th>
            <th class="px-4 py-3">Trạng thái</th>
            <th class="px-4 py-3">Kiểm tra cổng</th>
            <th class="px-4 py-3">Dự kiến</th>
            <th class="px-4 py-3 text-right">Thao tác</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="release in releases"
            :key="release.id"
            class="border-t"
            :class="selected?.id === release.id ? 'bg-muted/30' : ''"
          >
            <td class="px-4 py-3 font-medium">
              {{ release.code }} · {{ release.title }}
              <span v-if="release.createdByName" class="block text-xs text-muted">
                Người tạo: {{ release.createdByName }}
              </span>
            </td>
            <td class="px-4 py-3">
              {{ release.versionLabel }} ·
              {{ ENVIRONMENT_LABELS[release.environment] ?? release.environment }}
            </td>
            <td class="px-4 py-3">
              {{ STATUS_LABELS[release.status] ?? release.status }}
            </td>
            <td class="px-4 py-3">
              {{ release.passedChecks }}/{{ release.checkCount }} đạt
              <span
                v-if="release.blockingChecks"
                class="font-semibold text-error"
              >
                · {{ release.blockingChecks }} đang chặn
              </span>
              <span v-if="release.waivedChecks" class="text-muted">
                · {{ release.waivedChecks }} miễn trừ
              </span>
            </td>
            <td class="px-4 py-3">{{ release.plannedReleaseDate ?? '—' }}</td>
            <td class="px-4 py-3">
              <div class="flex justify-end gap-2">
                <UButton
                  size="sm"
                  icon="i-lucide-list-checks"
                  @click="selectRelease(release)"
                >
                  Kiểm tra cổng
                </UButton>
                <UButton
                  v-if="['draft', 'in_review'].includes(release.status)"
                  size="sm"
                  variant="soft"
                  icon="i-lucide-pencil"
                  @click="editRelease(release)"
                >
                  Sửa
                </UButton>
                <UButton
                  v-if="release.status === 'draft'"
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-trash-2"
                  :loading="busy === `remove-${release.id}`"
                  @click="removeRelease(release)"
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
          {{ selected.code }} · {{ selected.versionLabel }} —
          {{ STATUS_LABELS[selected.status] ?? selected.status }}
        </h2>
        <p class="text-sm text-muted">
          {{ selected.title }}
          <span v-if="selected.previousVersionLabel">
            · Bản trước: {{ selected.previousVersionLabel }}
          </span>
          <span v-if="selected.approvedAt">
            · Đã phê duyệt {{ formatDateTime(selected.approvedAt) }}
            <template v-if="selected.approvedByName">
              bởi {{ selected.approvedByName }}
            </template>
          </span>
          <span v-if="selected.releasedAt">
            · Đã ghi nhận phát hành {{ formatDateTime(selected.releasedAt) }}
            <template v-if="selected.releasedByName">
              bởi {{ selected.releasedByName }}
            </template>
          </span>
          <span v-if="selected.rolledBackAt">
            · Đã quay lui {{ formatDateTime(selected.rolledBackAt) }}:
            {{ selected.rollbackReason }}
          </span>
        </p>
        <p v-if="selected.rollbackPlan" class="text-sm text-muted">
          Kế hoạch quay lui: {{ selected.rollbackPlan }}
        </p>
      </div>

      <div
        v-if="['draft', 'in_review', 'approved'].includes(selected.status)"
        class="flex flex-wrap items-end gap-3"
      >
        <UFormField label="Ghi chú biên bản cho thao tác">
          <UInput v-model="actionNote" class="w-80" />
        </UFormField>
        <UButton
          v-if="selected.status === 'draft'"
          icon="i-lucide-send"
          :loading="busy === 'submit'"
          @click="runAction('submit', 'Đã gửi bản phát hành chờ phê duyệt.')"
        >
          Gửi phê duyệt
        </UButton>
        <UButton
          v-if="selected.status === 'in_review'"
          icon="i-lucide-badge-check"
          :loading="busy === 'approve'"
          @click="runAction('approve', 'Đã phê duyệt bản phát hành.')"
        >
          Phê duyệt
        </UButton>
        <UButton
          v-if="selected.status === 'in_review'"
          variant="soft"
          icon="i-lucide-undo-2"
          :loading="busy === 'return'"
          @click="runAction('return', 'Đã trả bản phát hành về nháp.')"
        >
          Trả về nháp
        </UButton>
        <UButton
          v-if="selected.status === 'approved'"
          icon="i-lucide-rocket"
          :loading="busy === 'record-release'"
          @click="runAction('record-release', 'Đã ghi nhận phát hành.')"
        >
          Ghi nhận đã phát hành
        </UButton>
        <UButton
          color="error"
          variant="soft"
          icon="i-lucide-ban"
          :loading="busy === 'cancel'"
          @click="runAction('cancel', 'Đã huỷ bản phát hành.')"
        >
          Huỷ bản phát hành
        </UButton>
      </div>
      <div
        v-if="selected.status === 'released'"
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
          @click="runAction('rollback', 'Đã ghi nhận quay lui bản phát hành.')"
        >
          Ghi nhận quay lui
        </UButton>
      </div>

      <div class="space-y-3">
        <h3 class="font-semibold">Kiểm tra cổng trước phát hành</h3>
        <UAlert
          v-if="checksError"
          color="error"
          variant="soft"
          :title="checksError"
          :actions="[{ label: 'Thử lại', onClick: loadChecks }]"
        />
        <div v-if="!selectedLocked" class="flex flex-wrap items-end gap-3">
          <UFormField label="Kiểm tra">
            <USelect
              v-model="checkCode"
              :items="
                Object.entries(CHECK_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-52"
            />
          </UFormField>
          <UFormField label="Kết quả">
            <USelect
              v-model="checkStatus"
              :items="
                Object.entries(CHECK_STATUS_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-40"
            />
          </UFormField>
          <UFormField label="Bằng chứng (bắt buộc khi đạt)">
            <UInput v-model="checkEvidence" class="w-80" />
          </UFormField>
          <UFormField label="Giải thích (bắt buộc khi miễn trừ)">
            <UInput v-model="checkExplanation" class="w-80" />
          </UFormField>
          <UButton icon="i-lucide-save" :loading="busy === 'check'" @click="saveCheck">
            Ghi kiểm tra
          </UButton>
        </div>
        <div v-if="checksLoading" class="space-y-3">
          <USkeleton class="h-40 w-full" />
        </div>
        <div
          v-else-if="!checks.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có kiểm tra cổng nào cho bản phát hành này.
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Kiểm tra</th>
                <th class="px-4 py-3">Kết quả</th>
                <th class="px-4 py-3">Bằng chứng</th>
                <th class="px-4 py-3">Giải thích</th>
                <th class="px-4 py-3 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="check in checks" :key="check.id" class="border-t">
                <td class="px-4 py-3 font-medium">
                  {{ CHECK_LABELS[check.checkCode] ?? check.checkCode }}
                </td>
                <td
                  class="px-4 py-3"
                  :class="
                    ['pending', 'failed'].includes(check.status)
                      ? 'font-semibold text-error'
                      : ''
                  "
                >
                  {{ CHECK_STATUS_LABELS[check.status] ?? check.status }}
                </td>
                <td class="px-4 py-3">{{ check.evidenceNote ?? '—' }}</td>
                <td class="px-4 py-3">{{ check.explanation ?? '—' }}</td>
                <td class="px-4 py-3">
                  <div v-if="!selectedLocked" class="flex justify-end gap-2">
                    <UButton size="sm" variant="soft" icon="i-lucide-pencil" @click="editCheck(check)">
                      Sửa
                    </UButton>
                    <UButton
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `check-remove-${check.id}`"
                      @click="removeCheck(check)"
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
        <h3 class="font-semibold">Biên bản phê duyệt / phát hành / quay lui</h3>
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
                { label: 'Rà soát', value: 'review' },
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
          Chưa có biên bản nào cho bản phát hành này.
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
