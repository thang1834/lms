<script setup lang="ts">
import type {
  RecoveryDrill,
  SecurityFinding,
  SecurityTestCampaign,
  SecurityTestingSummary,
} from '@lms/api-client';

// Security testing and recovery-drill
// registry (feature 84): per-center security
// test campaigns, findings with
// severity-based remediation deadlines and
// overdue tracking, and center-level recovery
// exercises with RTO targets and cadence. No
// penetration test is run here, nothing is
// scanned and no backup is restored; records
// are entered after testing or exercising
// elsewhere (local, CI or staging). The
// backend stays the gate (permissions,
// lifecycles, SLA derivation).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const CAMPAIGN_KIND_LABELS: Record<string, string> = {
  pentest: 'Kiểm thử xâm nhập (pentest)',
  vulnerability_scan: 'Quét lỗ hổng',
  asvs_review: 'Rà soát ASVS',
  rbac_idor: 'Kiểm thử phân quyền/IDOR',
  dependency_audit: 'Kiểm toán phụ thuộc',
  code_review: 'Rà soát mã nguồn',
};
const TARGET_LABELS: Record<string, string> = {
  api: 'API',
  web: 'Web',
  mobile: 'Ứng dụng di động',
  desktop: 'Ứng dụng máy tính',
  system: 'Toàn hệ thống',
};
const ENVIRONMENT_LABELS: Record<string, string> = {
  local: 'Máy cục bộ',
  ci: 'CI',
  staging: 'Staging',
};
const CAMPAIGN_STATUS_LABELS: Record<string, string> = {
  planned: 'Đã lên kế hoạch',
  in_progress: 'Đang thực hiện',
  completed: 'Đã hoàn thành',
  cancelled: 'Đã huỷ',
};
const CATEGORY_LABELS: Record<string, string> = {
  authentication: 'Xác thực',
  authorization: 'Phân quyền',
  idor: 'IDOR/BOLA',
  injection: 'Tiêm mã (injection)',
  xss: 'XSS',
  csrf: 'CSRF',
  secrets: 'Bí mật/khoá',
  dependency: 'Phụ thuộc',
  configuration: 'Cấu hình',
  crypto: 'Mã hoá',
  other: 'Khác',
};
const SEVERITY_LABELS: Record<string, string> = {
  critical: 'Nghiêm trọng',
  high: 'Cao',
  medium: 'Trung bình',
  low: 'Thấp',
  info: 'Thông tin',
};
const FINDING_STATUS_LABELS: Record<string, string> = {
  open: 'Đang mở',
  in_remediation: 'Đang khắc phục',
  resolved: 'Đã khắc phục',
  accepted_risk: 'Chấp nhận rủi ro',
  false_positive: 'Báo nhầm',
};
const DRILL_KIND_LABELS: Record<string, string> = {
  restore: 'Khôi phục sao lưu',
  tabletop: 'Diễn tập trên bàn',
  failover: 'Chuyển đổi dự phòng',
  backup_verify: 'Kiểm chứng sao lưu',
};
const DRILL_STATUS_LABELS: Record<string, string> = {
  planned: 'Đã lên kế hoạch',
  completed: 'Đã hoàn thành',
  failed: 'Không đạt',
  cancelled: 'Đã huỷ',
};

const summary = ref<SecurityTestingSummary | null>(null);
const busy = ref<string | null>(null);
const lastFinding = ref<SecurityFinding | null>(null);

function useTable<T>() {
  return {
    items: ref<T[]>([]),
    total: ref(0),
    page: ref(1),
    perPage: ref(20),
    loading: ref(true),
    error: ref<string | null>(null),
    status: ref('all'),
  };
}

const campaigns = useTable<SecurityTestCampaign>();
const campaignFindings = useTable<SecurityFinding>();
const findings = useTable<SecurityFinding>();
const drills = useTable<RecoveryDrill>();
const findingSeverity = ref('all');
const findingOverdue = ref('all');

const campaignSlug = ref('');
const campaignName = ref('');
const campaignDescription = ref('');
const campaignKind = ref('pentest');
const campaignTarget = ref('api');
const campaignEnvironment = ref('staging');
const campaignCriticalSla = ref('7');
const campaignHighSla = ref('30');
const campaignMediumSla = ref('90');
const campaignLowSla = ref('180');
const campaignPlannedAt = ref('');
const editingCampaignId = ref<string | null>(null);

const findingCampaignId = ref('');
const findingTitle = ref('');
const findingDescription = ref('');
const findingCategory = ref('idor');
const findingSeverityInput = ref('medium');

const drillSlug = ref('');
const drillName = ref('');
const drillDescription = ref('');
const drillKind = ref('restore');
const drillEnvironment = ref('staging');
const drillRto = ref('120');
const drillCadence = ref('92');
const drillPlannedAt = ref('');
const editingDrillId = ref<string | null>(null);
const drillActualMinutes = ref<Record<string, string>>({});

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<SecurityTestingSummary>(
      '/api/v1/security-testing/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadTable<T>(
  table: ReturnType<typeof useTable<T>>,
  path: string,
  extra?: Record<string, string>,
) {
  table.loading.value = true;
  table.error.value = null;
  const params = new URLSearchParams({
    page: String(table.page.value),
    perPage: String(table.perPage.value),
    ...extra,
  });
  try {
    const result = await api.getPage<T>(`${path}?${params}`);
    table.items.value = result.items;
    table.total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    table.error.value = errorMessage(error);
  } finally {
    table.loading.value = false;
  }
}

const loadCampaigns = () =>
  loadTable(
    campaigns,
    '/api/v1/security-testing/campaigns',
    campaigns.status.value === 'all'
      ? undefined
      : { status: campaigns.status.value },
  );

async function loadCampaignFindings() {
  if (!findingCampaignId.value) {
    campaignFindings.items.value = [];
    campaignFindings.total.value = 0;
    campaignFindings.loading.value = false;
    campaignFindings.error.value = null;
    return;
  }
  await loadTable(
    campaignFindings,
    `/api/v1/security-testing/campaigns/${findingCampaignId.value}/findings`,
  );
}

const loadFindings = () =>
  loadTable(findings, '/api/v1/security-testing/findings', {
    ...(findings.status.value === 'all'
      ? {}
      : { status: findings.status.value }),
    ...(findingSeverity.value === 'all'
      ? {}
      : { severity: findingSeverity.value }),
    ...(findingOverdue.value === 'all'
      ? {}
      : { overdue: findingOverdue.value }),
  });

const loadDrills = () =>
  loadTable(
    drills,
    '/api/v1/security-testing/drills',
    drills.status.value === 'all'
      ? undefined
      : { status: drills.status.value },
  );

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadCampaigns(),
    loadCampaignFindings(),
    loadFindings(),
    loadDrills(),
  ]);
  if (!findingCampaignId.value && campaigns.items.value.length) {
    findingCampaignId.value = campaigns.items.value[0]?.id ?? '';
    await loadCampaignFindings();
  }
}

async function run(key: string, action: () => Promise<void>, done: string) {
  busy.value = key;
  try {
    await action();
    toast.add({ title: done, color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function parseNumber(value: string): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number(trimmed);
  return Number.isNaN(parsed) ? undefined : parsed;
}

function plannedAtIso(value: string): string | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const date = new Date(trimmed);
  return Number.isNaN(date.getTime()) ? trimmed : date.toISOString();
}

function resetCampaignForm() {
  editingCampaignId.value = null;
  campaignSlug.value = '';
  campaignName.value = '';
  campaignDescription.value = '';
  campaignKind.value = 'pentest';
  campaignTarget.value = 'api';
  campaignEnvironment.value = 'staging';
  campaignCriticalSla.value = '7';
  campaignHighSla.value = '30';
  campaignMediumSla.value = '90';
  campaignLowSla.value = '180';
  campaignPlannedAt.value = '';
}

function editCampaign(campaign: SecurityTestCampaign) {
  editingCampaignId.value = campaign.id;
  campaignSlug.value = campaign.slug;
  campaignName.value = campaign.name;
  campaignDescription.value = campaign.description ?? '';
  campaignKind.value = campaign.kind;
  campaignTarget.value = campaign.targetKind;
  campaignEnvironment.value = campaign.environment;
  campaignCriticalSla.value = String(campaign.criticalSlaDays);
  campaignHighSla.value = String(campaign.highSlaDays);
  campaignMediumSla.value = String(campaign.mediumSlaDays);
  campaignLowSla.value = String(campaign.lowSlaDays);
  campaignPlannedAt.value = campaign.plannedAt
    ? campaign.plannedAt.replace(' ', 'T').slice(0, 16)
    : '';
}

const saveCampaign = () =>
  run(
    'save-campaign',
    async () => {
      const body = {
        slug: campaignSlug.value.trim(),
        name: campaignName.value.trim(),
        description: campaignDescription.value.trim() || undefined,
        kind: campaignKind.value,
        targetKind: campaignTarget.value,
        environment: campaignEnvironment.value,
        criticalSlaDays: parseNumber(campaignCriticalSla.value),
        highSlaDays: parseNumber(campaignHighSla.value),
        mediumSlaDays: parseNumber(campaignMediumSla.value),
        lowSlaDays: parseNumber(campaignLowSla.value),
        plannedAt: plannedAtIso(campaignPlannedAt.value),
      };
      if (editingCampaignId.value) {
        await api.put<SecurityTestCampaign>(
          `/api/v1/security-testing/campaigns/${editingCampaignId.value}`,
          body,
        );
      } else {
        await api.post<SecurityTestCampaign>(
          '/api/v1/security-testing/campaigns',
          body,
        );
      }
      resetCampaignForm();
    },
    'Đã lưu đợt kiểm thử bảo mật.',
  );

const campaignAction = (campaign: SecurityTestCampaign, action: string) =>
  run(
    `${action}-campaign-${campaign.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<SecurityTestCampaign>(
          `/api/v1/security-testing/campaigns/${campaign.id}`,
        );
      } else {
        await api.post<SecurityTestCampaign>(
          `/api/v1/security-testing/campaigns/${campaign.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật đợt kiểm thử bảo mật.',
  );

const createFinding = () =>
  run(
    'create-finding',
    async () => {
      lastFinding.value = await api.post<SecurityFinding>(
        `/api/v1/security-testing/campaigns/${findingCampaignId.value}/findings`,
        {
          title: findingTitle.value.trim(),
          description: findingDescription.value.trim() || undefined,
          category: findingCategory.value,
          severity: findingSeverityInput.value,
        },
      );
      findingTitle.value = '';
      findingDescription.value = '';
    },
    'Đã ghi phát hiện bảo mật.',
  );

const findingAction = (finding: SecurityFinding, status: string) =>
  run(
    `${status}-finding-${finding.id}`,
    async () => {
      await api.post<SecurityFinding>(
        `/api/v1/security-testing/findings/${finding.id}/status`,
        { status },
      );
    },
    'Đã cập nhật phát hiện bảo mật.',
  );

function resetDrillForm() {
  editingDrillId.value = null;
  drillSlug.value = '';
  drillName.value = '';
  drillDescription.value = '';
  drillKind.value = 'restore';
  drillEnvironment.value = 'staging';
  drillRto.value = '120';
  drillCadence.value = '92';
  drillPlannedAt.value = '';
}

function editDrill(drill: RecoveryDrill) {
  editingDrillId.value = drill.id;
  drillSlug.value = drill.slug;
  drillName.value = drill.name;
  drillDescription.value = drill.description ?? '';
  drillKind.value = drill.kind;
  drillEnvironment.value = drill.environment;
  drillRto.value = String(drill.rtoTargetMinutes);
  drillCadence.value = String(drill.cadenceDays);
  drillPlannedAt.value = drill.plannedAt
    ? drill.plannedAt.replace(' ', 'T').slice(0, 16)
    : '';
}

const saveDrill = () =>
  run(
    'save-drill',
    async () => {
      const body = {
        slug: drillSlug.value.trim(),
        name: drillName.value.trim(),
        description: drillDescription.value.trim() || undefined,
        kind: drillKind.value,
        environment: drillEnvironment.value,
        rtoTargetMinutes: parseNumber(drillRto.value),
        cadenceDays: parseNumber(drillCadence.value),
        plannedAt: plannedAtIso(drillPlannedAt.value),
      };
      if (editingDrillId.value) {
        await api.put<RecoveryDrill>(
          `/api/v1/security-testing/drills/${editingDrillId.value}`,
          body,
        );
      } else {
        await api.post<RecoveryDrill>('/api/v1/security-testing/drills', body);
      }
      resetDrillForm();
    },
    'Đã lưu diễn tập khôi phục.',
  );

const drillAction = (drill: RecoveryDrill, action: string) =>
  run(
    `${action}-drill-${drill.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<RecoveryDrill>(
          `/api/v1/security-testing/drills/${drill.id}`,
        );
      } else {
        await api.post<RecoveryDrill>(
          `/api/v1/security-testing/drills/${drill.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật diễn tập khôi phục.',
  );

const completeDrill = (drill: RecoveryDrill, outcome: string) =>
  run(
    `complete-drill-${drill.id}`,
    async () => {
      await api.post<RecoveryDrill>(
        `/api/v1/security-testing/drills/${drill.id}/complete`,
        {
          outcome,
          actualMinutes: parseNumber(drillActualMinutes.value[drill.id] ?? ''),
        },
      );
    },
    'Đã ghi kết quả diễn tập khôi phục.',
  );

watch([campaigns.page, campaigns.perPage, campaigns.status], loadCampaigns);
watch(
  [campaignFindings.page, campaignFindings.perPage, findingCampaignId],
  loadCampaignFindings,
);
watch(
  [findings.page, findings.perPage, findings.status, findingSeverity, findingOverdue],
  loadFindings,
);
watch([drills.page, drills.perPage, drills.status], loadDrills);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">
        Kiểm thử bảo mật · Diễn tập khôi phục
      </h1>
      <p class="text-sm text-muted">
        Sổ đợt kiểm thử bảo mật theo trung tâm: phát hiện kèm hạn khắc phục
        theo mức độ (nghiêm trọng 7 ngày, cao 30, trung bình 90, thấp 180
        theo mặc định của đợt), theo dõi quá hạn và vòng đời khắc phục;
        diễn tập khôi phục cấp trung tâm kèm mục tiêu RTO và chu kỳ. Trang
        này không chạy pentest, không quét và không khôi phục sao lưu thật;
        chỉ ghi kết quả kiểm thử/diễn tập ở máy cục bộ/CI/staging, không
        kiểm thử trên production.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đợt kiểm thử đang thực hiện / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.campaignsInProgress }} / {{ summary.campaignsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đã lên kế hoạch {{ summary.campaignsPlanned }} · đã hoàn thành
          {{ summary.campaignsCompleted }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phát hiện đang mở / Đang khắc phục</p>
        <p class="text-2xl font-bold">
          {{ summary.findingsOpen }} / {{ summary.findingsInRemediation }}
        </p>
        <span class="block text-xs text-muted">
          Đã khắc phục {{ summary.findingsResolved }} /
          {{ summary.findingsTotal }} phát hiện
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phát hiện quá hạn khắc phục</p>
        <p class="text-2xl font-bold">{{ summary.findingsOverdue }}</p>
        <span class="block text-xs text-muted">
          Trong đó nghiêm trọng/cao
          {{ summary.findingsOverdueCriticalHigh }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Diễn tập đạt / Không đạt</p>
        <p class="text-2xl font-bold">
          {{ summary.drillsPassed }} / {{ summary.drillsFailed }}
        </p>
        <span class="block text-xs text-muted">
          Đã lên kế hoạch {{ summary.drillsPlanned }} (quá hạn
          {{ summary.drillsOverdue }}) · gần nhất
          {{ formatDateTime(summary.latestDrillAt) }} · hạn chu kỳ tới
          {{ formatDateTime(summary.nextDrillDueAt) }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Đợt kiểm thử bảo mật</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã đợt">
          <UInput
            v-model="campaignSlug"
            class="w-52"
            placeholder="Ví dụ: pentest_q4"
          />
        </UFormField>
        <UFormField label="Tên đợt">
          <UInput
            v-model="campaignName"
            class="w-52"
            placeholder="Ví dụ: Pentest quý 4"
          />
        </UFormField>
        <UFormField label="Loại kiểm thử">
          <USelect
            v-model="campaignKind"
            :items="Object.entries(CAMPAIGN_KIND_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-56"
          />
        </UFormField>
        <UFormField label="Đối tượng">
          <USelect
            v-model="campaignTarget"
            :items="Object.entries(TARGET_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Môi trường">
          <USelect
            v-model="campaignEnvironment"
            :items="Object.entries(ENVIRONMENT_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Hạn nghiêm trọng (ngày)">
          <UInput v-model="campaignCriticalSla" class="w-40" placeholder="7" />
        </UFormField>
        <UFormField label="Hạn cao (ngày)">
          <UInput v-model="campaignHighSla" class="w-36" placeholder="30" />
        </UFormField>
        <UFormField label="Hạn trung bình (ngày)">
          <UInput v-model="campaignMediumSla" class="w-44" placeholder="90" />
        </UFormField>
        <UFormField label="Hạn thấp (ngày)">
          <UInput v-model="campaignLowSla" class="w-36" placeholder="180" />
        </UFormField>
        <UFormField label="Thời gian dự kiến">
          <UInput v-model="campaignPlannedAt" type="datetime-local" class="w-56" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="campaignDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-shield-check"
          :loading="busy === 'save-campaign'"
          @click="saveCampaign"
        >
          {{ editingCampaignId ? 'Lưu đợt kiểm thử' : 'Thêm đợt kiểm thử' }}
        </UButton>
        <UButton
          v-if="editingCampaignId"
          variant="soft"
          color="neutral"
          @click="resetCampaignForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="campaigns.error.value"
        color="error"
        variant="soft"
        :title="campaigns.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadCampaigns }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái đợt">
          <USelect
            v-model="campaigns.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(CAMPAIGN_STATUS_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="campaigns.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="campaigns.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!campaigns.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có đợt kiểm thử bảo mật nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Đợt kiểm thử</th>
              <th class="px-4 py-3">Hạn khắc phục · Phát hiện</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="campaign in campaigns.items.value"
              :key="campaign.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ campaign.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ CAMPAIGN_KIND_LABELS[campaign.kind] ?? campaign.kind }}
                  ·
                  {{ TARGET_LABELS[campaign.targetKind] ?? campaign.targetKind }}
                  ·
                  {{
                    ENVIRONMENT_LABELS[campaign.environment] ??
                    campaign.environment
                  }}
                  · {{ campaign.slug }}
                </span>
                <span
                  v-if="campaign.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ campaign.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  Nghiêm trọng {{ campaign.criticalSlaDays }} ngày · cao
                  {{ campaign.highSlaDays }} · trung bình
                  {{ campaign.mediumSlaDays }} · thấp
                  {{ campaign.lowSlaDays }}
                </span>
                <span class="block text-xs text-muted">
                  {{ campaign.findingsOpen }} đang mở ·
                  {{ campaign.findingsOverdue }} quá hạn ·
                  {{ campaign.findingsResolved }} đã khắc phục /
                  {{ campaign.findingsTotal }} phát hiện
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  CAMPAIGN_STATUS_LABELS[campaign.status] ?? campaign.status
                }}
                <span class="block text-xs text-muted">
                  Dự kiến {{ formatDateTime(campaign.plannedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    v-if="['planned', 'in_progress'].includes(campaign.status)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editCampaign(campaign)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="campaign.status === 'planned'"
                    size="xs"
                    variant="soft"
                    :loading="busy === `start-campaign-${campaign.id}`"
                    @click="campaignAction(campaign, 'start')"
                  >
                    Bắt đầu
                  </UButton>
                  <UButton
                    v-if="campaign.status === 'in_progress'"
                    size="xs"
                    variant="soft"
                    :loading="busy === `complete-campaign-${campaign.id}`"
                    @click="campaignAction(campaign, 'complete')"
                  >
                    Hoàn thành
                  </UButton>
                  <UButton
                    v-if="['planned', 'in_progress'].includes(campaign.status)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `cancel-campaign-${campaign.id}`"
                    @click="campaignAction(campaign, 'cancel')"
                  >
                    Huỷ
                  </UButton>
                  <UButton
                    v-if="['planned', 'cancelled'].includes(campaign.status)"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-campaign-${campaign.id}`"
                    @click="campaignAction(campaign, 'delete')"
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
        v-if="campaigns.total.value > campaigns.perPage.value"
        v-model:page="campaigns.page.value"
        :total="campaigns.total.value"
        :items-per-page="campaigns.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Ghi phát hiện của đợt</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Đợt kiểm thử">
          <USelect
            v-model="findingCampaignId"
            :items="campaigns.items.value.map((item) => ({ label: item.name, value: item.id }))"
            class="w-64"
          />
        </UFormField>
        <UFormField label="Tiêu đề phát hiện">
          <UInput
            v-model="findingTitle"
            class="w-72"
            placeholder="Ví dụ: IDOR ở xuất sổ điểm"
          />
        </UFormField>
        <UFormField label="Nhóm">
          <USelect
            v-model="findingCategory"
            :items="Object.entries(CATEGORY_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Mức độ">
          <USelect
            v-model="findingSeverityInput"
            :items="Object.entries(SEVERITY_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="findingDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-bug"
          :loading="busy === 'create-finding'"
          :disabled="!findingCampaignId"
          @click="createFinding"
        >
          Ghi phát hiện
        </UButton>
      </div>
      <UAlert
        v-if="lastFinding"
        color="warning"
        variant="soft"
        :title="`Phát hiện vừa ghi: ${SEVERITY_LABELS[lastFinding.severity] ?? lastFinding.severity} · hạn khắc phục ${lastFinding.slaDays} ngày`"
        :description="`Hạn chót ${formatDateTime(lastFinding.dueAt)}. Quá hạn sẽ được đánh dấu trong danh sách và tổng hợp.`"
      />
      <UAlert
        v-if="campaignFindings.error.value"
        color="error"
        variant="soft"
        :title="campaignFindings.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadCampaignFindings }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Đợt xem phát hiện">
          <USelect
            v-model="findingCampaignId"
            :items="campaigns.items.value.map((item) => ({ label: item.name, value: item.id }))"
            class="w-64"
          />
        </UFormField>
        <USelect
          v-model="campaignFindings.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="campaignFindings.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!campaignFindings.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Đợt này chưa có phát hiện nào được ghi.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Phát hiện</th>
              <th class="px-4 py-3">Hạn khắc phục</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="finding in campaignFindings.items.value"
              :key="finding.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ finding.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ CATEGORY_LABELS[finding.category] ?? finding.category }}
                  ·
                  {{ SEVERITY_LABELS[finding.severity] ?? finding.severity }}
                  · phát hiện {{ formatDateTime(finding.discoveredAt) }}
                </span>
                <span
                  v-if="finding.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ finding.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  {{ finding.slaDays }} ngày · hạn
                  {{ formatDateTime(finding.dueAt) }}
                </span>
                <span v-if="finding.overdue" class="block text-xs text-error">
                  Quá hạn {{ finding.daysOverdue }} ngày
                </span>
              </td>
              <td class="px-4 py-3">
                {{ FINDING_STATUS_LABELS[finding.status] ?? finding.status }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    v-if="finding.status === 'open'"
                    size="xs"
                    variant="soft"
                    :loading="busy === `in_remediation-finding-${finding.id}`"
                    @click="findingAction(finding, 'in_remediation')"
                  >
                    Khắc phục
                  </UButton>
                  <UButton
                    v-if="['open', 'in_remediation'].includes(finding.status)"
                    size="xs"
                    variant="soft"
                    :loading="busy === `resolved-finding-${finding.id}`"
                    @click="findingAction(finding, 'resolved')"
                  >
                    Đã khắc phục
                  </UButton>
                  <UButton
                    v-if="['open', 'in_remediation'].includes(finding.status)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `accepted_risk-finding-${finding.id}`"
                    @click="findingAction(finding, 'accepted_risk')"
                  >
                    Chấp nhận rủi ro
                  </UButton>
                  <UButton
                    v-if="['open', 'in_remediation'].includes(finding.status)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `false_positive-finding-${finding.id}`"
                    @click="findingAction(finding, 'false_positive')"
                  >
                    Báo nhầm
                  </UButton>
                  <UButton
                    v-if="['resolved', 'accepted_risk', 'false_positive'].includes(finding.status)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `open-finding-${finding.id}`"
                    @click="findingAction(finding, 'open')"
                  >
                    Mở lại
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="campaignFindings.total.value > campaignFindings.perPage.value"
        v-model:page="campaignFindings.page.value"
        :total="campaignFindings.total.value"
        :items-per-page="campaignFindings.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Mọi phát hiện</h2>
      <UAlert
        v-if="findings.error.value"
        color="error"
        variant="soft"
        :title="findings.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadFindings }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái">
          <USelect
            v-model="findings.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(FINDING_STATUS_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Mức độ">
          <USelect
            v-model="findingSeverity"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(SEVERITY_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Quá hạn">
          <USelect
            v-model="findingOverdue"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Đang quá hạn', value: 'true' },
              { label: 'Chưa quá hạn', value: 'false' },
            ]"
            class="w-44"
          />
        </UFormField>
        <USelect
          v-model="findings.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="findings.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!findings.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có phát hiện nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Đợt · Phát hiện</th>
              <th class="px-4 py-3">Hạn khắc phục</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="finding in findings.items.value" :key="finding.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ finding.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ finding.campaignName ?? finding.campaignSlug ?? 'Đợt kiểm thử' }}
                  ·
                  {{ SEVERITY_LABELS[finding.severity] ?? finding.severity }}
                  ·
                  {{ CATEGORY_LABELS[finding.category] ?? finding.category }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>Hạn {{ formatDateTime(finding.dueAt) }}</span>
                <span v-if="finding.overdue" class="block text-xs text-error">
                  Quá hạn {{ finding.daysOverdue }} ngày
                </span>
              </td>
              <td class="px-4 py-3">
                {{ FINDING_STATUS_LABELS[finding.status] ?? finding.status }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    v-if="['open', 'in_remediation'].includes(finding.status)"
                    size="xs"
                    variant="soft"
                    :loading="busy === `resolved-finding-${finding.id}`"
                    @click="findingAction(finding, 'resolved')"
                  >
                    Đã khắc phục
                  </UButton>
                  <UButton
                    v-if="['resolved', 'accepted_risk', 'false_positive'].includes(finding.status)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `open-finding-${finding.id}`"
                    @click="findingAction(finding, 'open')"
                  >
                    Mở lại
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="findings.total.value > findings.perPage.value"
        v-model:page="findings.page.value"
        :total="findings.total.value"
        :items-per-page="findings.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Diễn tập khôi phục</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã diễn tập">
          <UInput
            v-model="drillSlug"
            class="w-52"
            placeholder="Ví dụ: restore_q4"
          />
        </UFormField>
        <UFormField label="Tên diễn tập">
          <UInput
            v-model="drillName"
            class="w-52"
            placeholder="Ví dụ: Khôi phục sao lưu quý 4"
          />
        </UFormField>
        <UFormField label="Loại diễn tập">
          <USelect
            v-model="drillKind"
            :items="Object.entries(DRILL_KIND_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Môi trường">
          <USelect
            v-model="drillEnvironment"
            :items="Object.entries(ENVIRONMENT_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Mục tiêu RTO (phút)">
          <UInput v-model="drillRto" class="w-44" placeholder="120" />
        </UFormField>
        <UFormField label="Chu kỳ (ngày)">
          <UInput v-model="drillCadence" class="w-36" placeholder="92" />
        </UFormField>
        <UFormField label="Thời gian dự kiến">
          <UInput v-model="drillPlannedAt" type="datetime-local" class="w-56" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="drillDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-life-buoy"
          :loading="busy === 'save-drill'"
          @click="saveDrill"
        >
          {{ editingDrillId ? 'Lưu diễn tập' : 'Thêm diễn tập' }}
        </UButton>
        <UButton
          v-if="editingDrillId"
          variant="soft"
          color="neutral"
          @click="resetDrillForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="drills.error.value"
        color="error"
        variant="soft"
        :title="drills.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadDrills }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái diễn tập">
          <USelect
            v-model="drills.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(DRILL_STATUS_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="drills.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="drills.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!drills.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có diễn tập khôi phục nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Diễn tập</th>
              <th class="px-4 py-3">RTO · Chu kỳ</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="drill in drills.items.value" :key="drill.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ drill.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ DRILL_KIND_LABELS[drill.kind] ?? drill.kind }}
                  ·
                  {{ ENVIRONMENT_LABELS[drill.environment] ?? drill.environment }}
                  · {{ drill.slug }} · dự kiến
                  {{ formatDateTime(drill.plannedAt) }}
                </span>
                <span
                  v-if="drill.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ drill.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  Mục tiêu {{ drill.rtoTargetMinutes }} phút
                  <template v-if="drill.actualMinutes">
                    · thực tế {{ drill.actualMinutes }} phút
                    ({{ drill.withinRto ? 'trong RTO' : 'vượt RTO' }})
                  </template>
                </span>
                <span class="block text-xs text-muted">
                  Chu kỳ {{ drill.cadenceDays }} ngày · hạn chu kỳ tới
                  {{ formatDateTime(drill.nextDueAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ DRILL_STATUS_LABELS[drill.status] ?? drill.status }}
                <span v-if="drill.overdue" class="block text-xs text-error">
                  Quá hạn dự kiến
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UInput
                    v-if="drill.status === 'planned'"
                    v-model="drillActualMinutes[drill.id]"
                    class="w-28"
                    placeholder="Phút thực tế"
                    aria-label="Thời gian thực tế (phút)"
                  />
                  <UButton
                    v-if="drill.status === 'planned'"
                    size="xs"
                    variant="soft"
                    :loading="busy === `complete-drill-${drill.id}`"
                    @click="completeDrill(drill, 'passed')"
                  >
                    Đạt
                  </UButton>
                  <UButton
                    v-if="drill.status === 'planned'"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `complete-drill-${drill.id}`"
                    @click="completeDrill(drill, 'failed')"
                  >
                    Không đạt
                  </UButton>
                  <UButton
                    v-if="drill.status === 'planned'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editDrill(drill)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="drill.status === 'planned'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `cancel-drill-${drill.id}`"
                    @click="drillAction(drill, 'cancel')"
                  >
                    Huỷ
                  </UButton>
                  <UButton
                    v-if="['planned', 'cancelled'].includes(drill.status)"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-drill-${drill.id}`"
                    @click="drillAction(drill, 'delete')"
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
        v-if="drills.total.value > drills.perPage.value"
        v-model:page="drills.page.value"
        :total="drills.total.value"
        :items-per-page="drills.perPage.value"
      />
    </section>
  </div>
</template>
