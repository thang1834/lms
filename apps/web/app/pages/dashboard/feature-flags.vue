<script setup lang="ts">
import type {
  FeatureFlag,
  FlagEvaluation,
  StatusIncident,
  StatusPage,
} from '@lms/api-client';

// Feature flags, A/B assignment and status page
// (phase 9, feature 81): managers roll flags out
// per center and record status incidents, readers
// evaluate a flag for a subject and read the
// overall status. No external flag service is
// called and the status page stays behind the
// staff permission; the backend stays the gate
// (permissions, lifecycle, bucket assignment).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) =>
    auth.roles.includes(role),
  ),
);

const FLAG_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  active: 'Đang bật',
  paused: 'Tạm dừng',
  archived: 'Đã lưu trữ',
};
const VARIANT_LABELS: Record<string, string> = {
  off: 'Tắt (ngoài phạm vi triển khai)',
  control: 'Nhóm đối chứng (control)',
  treatment: 'Nhóm thử nghiệm (treatment)',
};
const OVERALL_LABELS: Record<string, string> = {
  operational: 'Hoạt động bình thường',
  degraded: 'Giảm chất lượng dịch vụ',
  outage: 'Gián đoạn dịch vụ',
};
const SEVERITY_LABELS: Record<string, string> = {
  minor: 'Nhẹ',
  major: 'Nặng',
  critical: 'Nghiêm trọng',
};
const INCIDENT_STATUS_LABELS: Record<string, string> = {
  investigating: 'Đang điều tra',
  identified: 'Đã xác định nguyên nhân',
  monitoring: 'Đang theo dõi',
  resolved: 'Đã xử lý xong',
};

const statusPage = ref<StatusPage | null>(null);
const busy = ref<string | null>(null);

const flags = ref<FeatureFlag[]>([]);
const flagsTotal = ref(0);
const flagsPage = ref(1);
const flagsPerPage = ref(20);
const flagsLoading = ref(true);
const flagsError = ref<string | null>(null);
const flagStatusFilter = ref('all');
const flagSearch = ref('');

const incidents = ref<StatusIncident[]>([]);
const incidentsTotal = ref(0);
const incidentsPage = ref(1);
const incidentsPerPage = ref(20);
const incidentsLoading = ref(true);
const incidentsError = ref<string | null>(null);
const incidentStatusFilter = ref('all');

const editingFlagId = ref<string | null>(null);
const formFlagKey = ref('');
const formName = ref('');
const formDescription = ref('');
const formRolloutPercent = ref(0);
const formTreatmentPercent = ref(50);

const evaluateKey = ref('');
const evaluateSubject = ref('');
const evaluation = ref<FlagEvaluation | null>(null);

const formIncidentTitle = ref('');
const formIncidentMessage = ref('');
const formIncidentSeverity = ref('minor');
const formIncidentStatus = ref('investigating');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleString('vi-VN');
}

async function loadStatusPage() {
  try {
    statusPage.value = await api.get<StatusPage>('/api/v1/status-page');
  } catch {
    statusPage.value = null;
  }
}

async function loadFlags() {
  flagsLoading.value = true;
  flagsError.value = null;
  const params = new URLSearchParams({
    page: String(flagsPage.value),
    perPage: String(flagsPerPage.value),
  });
  if (flagStatusFilter.value !== 'all') {
    params.set('status', flagStatusFilter.value);
  }
  if (flagSearch.value.trim()) params.set('search', flagSearch.value.trim());
  try {
    const result = await api.getPage<FeatureFlag>(
      `/api/v1/feature-flags?${params}`,
    );
    flags.value = result.items;
    flagsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    flagsError.value = errorMessage(error);
  } finally {
    flagsLoading.value = false;
  }
}

async function loadIncidents() {
  incidentsLoading.value = true;
  incidentsError.value = null;
  const params = new URLSearchParams({
    page: String(incidentsPage.value),
    perPage: String(incidentsPerPage.value),
  });
  if (incidentStatusFilter.value !== 'all') {
    params.set('status', incidentStatusFilter.value);
  }
  try {
    const result = await api.getPage<StatusIncident>(
      `/api/v1/status-incidents?${params}`,
    );
    incidents.value = result.items;
    incidentsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    incidentsError.value = errorMessage(error);
  } finally {
    incidentsLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadFlags(), loadIncidents(), loadStatusPage()]);
}

function resetFlagForm() {
  editingFlagId.value = null;
  formFlagKey.value = '';
  formName.value = '';
  formDescription.value = '';
  formRolloutPercent.value = 0;
  formTreatmentPercent.value = 50;
}

function editFlag(flag: FeatureFlag) {
  editingFlagId.value = flag.id;
  formFlagKey.value = flag.flagKey;
  formName.value = flag.name;
  formDescription.value = flag.description ?? '';
  formRolloutPercent.value = flag.rolloutPercent;
  formTreatmentPercent.value = flag.treatmentPercent;
}

async function saveFlag() {
  busy.value = 'save-flag';
  const body = {
    flagKey: formFlagKey.value.trim() || undefined,
    name: formName.value.trim(),
    description: formDescription.value.trim() || undefined,
    rolloutPercent: formRolloutPercent.value,
    treatmentPercent: formTreatmentPercent.value,
  };
  try {
    if (editingFlagId.value) {
      await api.put<FeatureFlag>(
        `/api/v1/feature-flags/${editingFlagId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật cờ tính năng.', color: 'success' });
    } else {
      await api.post<FeatureFlag>('/api/v1/feature-flags', body);
      toast.add({
        title: 'Đã tạo cờ tính năng ở trạng thái nháp.',
        color: 'success',
      });
    }
    resetFlagForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function flagAction(flag: FeatureFlag, action: string, message: string) {
  busy.value = `${action}-${flag.id}`;
  try {
    if (action === 'delete') {
      await api.delete(`/api/v1/feature-flags/${flag.id}`);
    } else {
      await api.post<FeatureFlag>(
        `/api/v1/feature-flags/${flag.id}/${action}`,
        {},
      );
    }
    toast.add({ title: message, color: 'success' });
    if (editingFlagId.value === flag.id) resetFlagForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function evaluateFlag() {
  busy.value = 'evaluate';
  try {
    evaluation.value = await api.post<FlagEvaluation>(
      '/api/v1/feature-flags/evaluate',
      {
        flagKey: evaluateKey.value.trim(),
        subjectId: evaluateSubject.value.trim(),
      },
    );
  } catch (error) {
    evaluation.value = null;
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function createIncident() {
  busy.value = 'create-incident';
  try {
    await api.post<StatusIncident>('/api/v1/status-incidents', {
      title: formIncidentTitle.value.trim(),
      message: formIncidentMessage.value.trim() || undefined,
      severity: formIncidentSeverity.value,
      status: formIncidentStatus.value,
    });
    toast.add({ title: 'Đã mở sự cố trạng thái.', color: 'success' });
    formIncidentTitle.value = '';
    formIncidentMessage.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function incidentStatus(incident: StatusIncident, status: string) {
  busy.value = `incident-${incident.id}`;
  try {
    await api.post<StatusIncident>(
      `/api/v1/status-incidents/${incident.id}/status`,
      { status },
    );
    toast.add({
      title: `Đã chuyển sự cố sang “${INCIDENT_STATUS_LABELS[status]}”.`,
      color: 'success',
    });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([flagsPage, flagsPerPage, flagStatusFilter], loadFlags);
watch([incidentsPage, incidentsPerPage, incidentStatusFilter], loadIncidents);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Cờ tính năng & trạng thái</h1>
      <p class="text-sm text-muted">
        Bật tính năng theo từng trung tâm với tỷ lệ triển khai và chia
        nhóm A/B (đối chứng/thử nghiệm) ổn định theo đối tượng: cùng một
        đối tượng luôn vào cùng một nhóm. Sự cố trạng thái đang mở quyết
        định trạng thái chung của trung tâm.
      </p>
    </div>

    <div v-if="statusPage" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Trạng thái chung</p>
        <p class="text-2xl font-bold">
          {{ OVERALL_LABELS[statusPage.overallStatus] ?? statusPage.overallStatus }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Cờ đang bật / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ statusPage.flagsActive }} / {{ statusPage.flagsTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sự cố đang mở</p>
        <p class="text-2xl font-bold">{{ statusPage.incidentsOpen }}</p>
        <span class="block text-xs text-muted">
          Nhẹ {{ statusPage.incidentsOpenMinor }} · Nặng
          {{ statusPage.incidentsOpenMajor }} · Nghiêm trọng
          {{ statusPage.incidentsOpenCritical }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sự cố đã xử lý xong</p>
        <p class="text-2xl font-bold">{{ statusPage.incidentsResolved }}</p>
      </div>
    </div>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">
        {{ editingFlagId ? 'Sửa cờ tính năng' : 'Tạo cờ tính năng' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Khoá cờ (không đổi sau khi tạo)">
          <UInput
            v-model="formFlagKey"
            :disabled="Boolean(editingFlagId)"
            placeholder="new_dashboard"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Tên cờ">
          <UInput v-model="formName" class="w-56" />
        </UFormField>
        <UFormField label="Triển khai (%)">
          <UInput
            v-model.number="formRolloutPercent"
            type="number"
            min="0"
            max="100"
            class="w-28"
          />
        </UFormField>
        <UFormField label="Nhóm thử nghiệm (%)">
          <UInput
            v-model.number="formTreatmentPercent"
            type="number"
            min="0"
            max="100"
            class="w-32"
          />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput v-model="formDescription" class="w-64" />
        </UFormField>
        <UButton
          icon="i-lucide-flag"
          :loading="busy === 'save-flag'"
          @click="saveFlag"
        >
          {{ editingFlagId ? 'Lưu thay đổi' : 'Tạo cờ nháp' }}
        </UButton>
        <UButton
          v-if="editingFlagId"
          variant="soft"
          icon="i-lucide-x"
          @click="resetFlagForm"
        >
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <section class="space-y-3">
      <h2 class="font-semibold">Kiểm tra phân nhóm A/B</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Khoá cờ">
          <UInput
            v-model="evaluateKey"
            placeholder="new_dashboard"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Mã đối tượng (không lưu lại)">
          <UInput v-model="evaluateSubject" class="w-56" />
        </UFormField>
        <UButton
          icon="i-lucide-flask-conical"
          :loading="busy === 'evaluate'"
          @click="evaluateFlag"
        >
          Kiểm tra
        </UButton>
      </div>
      <p v-if="evaluation" class="text-sm">
        Cờ <strong>{{ evaluation.flagKey }}</strong> ({{
          FLAG_STATUS_LABELS[evaluation.status] ?? evaluation.status
        }}): {{ evaluation.enabled ? 'được bật' : 'không được bật' }} ·
        {{ VARIANT_LABELS[evaluation.variant] ?? evaluation.variant }} ·
        triển khai {{ evaluation.rolloutPercent }}%, nhóm thử nghiệm
        {{ evaluation.treatmentPercent }}%.
      </p>
    </section>

    <section class="space-y-4">
      <UAlert
        v-if="flagsError"
        color="error"
        variant="soft"
        :title="flagsError"
        :actions="[{ label: 'Thử lại', onClick: loadFlags }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái cờ">
          <USelect
            v-model="flagStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(FLAG_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Tìm khoá/tên cờ">
          <UInput v-model="flagSearch" class="w-52" @keyup.enter="loadFlags" />
        </UFormField>
        <UButton variant="soft" icon="i-lucide-search" @click="loadFlags">
          Tìm
        </UButton>
        <USelect
          v-model="flagsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="flagsLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!flags.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có cờ tính năng nào khớp bộ lọc.
        <template v-if="canManage">
          Tạo cờ đầu tiên ở biểu mẫu phía trên.
        </template>
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Cờ tính năng</th>
              <th class="px-4 py-3">Triển khai · A/B</th>
              <th class="px-4 py-3">Trạng thái · Người tạo</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="flag in flags"
              :key="flag.id"
              class="border-t"
              :class="editingFlagId === flag.id ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                {{ flag.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ flag.flagKey }}
                  <template v-if="flag.description">
                    · {{ flag.description }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                Triển khai {{ flag.rolloutPercent }}%
                <span class="block text-xs text-muted">
                  Nhóm thử nghiệm {{ flag.treatmentPercent }}% · đối chứng
                  {{ 100 - flag.treatmentPercent }}%
                </span>
              </td>
              <td class="px-4 py-3">
                {{ FLAG_STATUS_LABELS[flag.status] ?? flag.status }}
                <span class="block text-xs text-muted">
                  {{ flag.createdByName ?? '—' }} ·
                  {{ formatDateTime(flag.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    v-if="flag.status !== 'archived'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pencil"
                    @click="editFlag(flag)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="flag.status === 'draft' || flag.status === 'paused'"
                    size="sm"
                    icon="i-lucide-play"
                    :loading="busy === `activate-${flag.id}`"
                    @click="flagAction(flag, 'activate', 'Đã bật cờ tính năng.')"
                  >
                    Bật
                  </UButton>
                  <UButton
                    v-if="flag.status === 'active'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pause"
                    :loading="busy === `pause-${flag.id}`"
                    @click="flagAction(flag, 'pause', 'Đã tạm dừng cờ tính năng.')"
                  >
                    Tạm dừng
                  </UButton>
                  <UButton
                    v-if="flag.status === 'draft' || flag.status === 'paused'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-archive"
                    :loading="busy === `archive-${flag.id}`"
                    @click="flagAction(flag, 'archive', 'Đã lưu trữ cờ tính năng.')"
                  >
                    Lưu trữ
                  </UButton>
                  <UButton
                    v-if="flag.status === 'draft' || flag.status === 'archived'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `delete-${flag.id}`"
                    @click="flagAction(flag, 'delete', 'Đã xoá cờ tính năng.')"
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
        v-if="flagsTotal > flagsPerPage"
        v-model:page="flagsPage"
        :total="flagsTotal"
        :items-per-page="flagsPerPage"
      />
    </section>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">Mở sự cố trạng thái</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tiêu đề sự cố">
          <UInput v-model="formIncidentTitle" class="w-64" />
        </UFormField>
        <UFormField label="Mức độ">
          <USelect
            v-model="formIncidentSeverity"
            :items="
              Object.entries(SEVERITY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Trạng thái ban đầu">
          <USelect
            v-model="formIncidentStatus"
            :items="
              Object.entries(INCIDENT_STATUS_LABELS)
                .filter(([value]) => value !== 'resolved')
                .map(([value, label]) => ({ label, value }))
            "
            class="w-56"
          />
        </UFormField>
        <UFormField label="Thông điệp">
          <UInput v-model="formIncidentMessage" class="w-72" />
        </UFormField>
        <UButton
          icon="i-lucide-siren"
          :loading="busy === 'create-incident'"
          @click="createIncident"
        >
          Mở sự cố
        </UButton>
      </div>
    </section>

    <section class="space-y-4">
      <UAlert
        v-if="incidentsError"
        color="error"
        variant="soft"
        :title="incidentsError"
        :actions="[{ label: 'Thử lại', onClick: loadIncidents }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái sự cố">
          <USelect
            v-model="incidentStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(INCIDENT_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-56"
          />
        </UFormField>
        <USelect
          v-model="incidentsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="incidentsLoading" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!incidents.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có sự cố trạng thái nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Sự cố</th>
              <th class="px-4 py-3">Mức độ · Trạng thái</th>
              <th class="px-4 py-3">Bắt đầu · Kết thúc</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="incident in incidents" :key="incident.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ incident.title }}
                <span
                  v-if="incident.message"
                  class="block text-xs font-normal text-muted"
                >
                  {{ incident.message }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ SEVERITY_LABELS[incident.severity] ?? incident.severity }}
                <span class="block text-xs text-muted">
                  {{
                    INCIDENT_STATUS_LABELS[incident.status] ?? incident.status
                  }}
                  · {{ incident.createdByName ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ formatDateTime(incident.startedAt) }}
                <span class="block text-xs text-muted">
                  {{
                    incident.resolvedAt
                      ? `Xong ${formatDateTime(incident.resolvedAt)}`
                      : 'Đang mở'
                  }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && incident.status !== 'resolved'"
                  class="flex justify-end gap-2"
                >
                  <UButton
                    v-if="incident.status !== 'monitoring'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-eye"
                    :loading="busy === `incident-${incident.id}`"
                    @click="incidentStatus(incident, 'monitoring')"
                  >
                    Theo dõi
                  </UButton>
                  <UButton
                    size="sm"
                    icon="i-lucide-circle-check"
                    :loading="busy === `incident-${incident.id}`"
                    @click="incidentStatus(incident, 'resolved')"
                  >
                    Đã xử lý xong
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <UPagination
        v-if="incidentsTotal > incidentsPerPage"
        v-model:page="incidentsPage"
        :total="incidentsTotal"
        :items-per-page="incidentsPerPage"
      />
    </section>
  </div>
</template>
