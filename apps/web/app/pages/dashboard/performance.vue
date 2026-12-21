<script setup lang="ts">
import type {
  LoadTestRun,
  LoadTestScenario,
  PerformanceSummary,
} from '@lms/api-client';

// Performance and load-testing registry
// (feature 82): per-center load test scenarios
// with performance budgets, recorded run
// results with a deterministic budget verdict
// and regression comparison against the
// baseline run. No load is generated here and
// no external service is called; runs are
// results recorded after a load tool ran
// elsewhere (local, CI or staging). The
// backend stays the gate (permissions,
// budgets, verdicts).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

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
const SOURCE_LABELS: Record<string, string> = {
  manual: 'Ghi tay',
  ci: 'CI',
  import: 'Nhập dữ liệu',
};
const VERDICT_LABELS: Record<string, string> = {
  passed: 'Đạt ngân sách',
  failed: 'Vượt ngân sách',
};

const summary = ref<PerformanceSummary | null>(null);
const busy = ref<string | null>(null);
const lastRun = ref<LoadTestRun | null>(null);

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

const scenarios = useTable<LoadTestScenario>();
const scenarioRuns = useTable<LoadTestRun>();
const runs = useTable<LoadTestRun>();
const runRegression = ref('all');

const scenarioSlug = ref('');
const scenarioName = ref('');
const scenarioDescription = ref('');
const scenarioTarget = ref('api');
const scenarioEnvironment = ref('staging');
const scenarioUsers = ref('50');
const scenarioDuration = ref('300');
const scenarioRampUp = ref('60');
const scenarioP95 = ref('500');
const scenarioP99 = ref('');
const scenarioErrorRate = ref('1');
const scenarioThroughput = ref('');
const scenarioTolerance = ref('10');
const scenarioEnabled = ref(true);
const editingScenarioId = ref<string | null>(null);

const runScenarioId = ref('');
const runSource = ref('manual');
const runRequests = ref('');
const runErrors = ref('0');
const runThroughput = ref('');
const runAvg = ref('');
const runP50 = ref('');
const runP95 = ref('');
const runP99 = ref('');
const runMax = ref('');
const runCommit = ref('');
const runMarkBaseline = ref(false);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function formatMs(value?: number | null): string {
  if (value === null || value === undefined) return '—';
  return `${Math.round(value * 10) / 10} ms`;
}

function formatBp(value?: number | null): string {
  if (value === null || value === undefined) return '—';
  const sign = value > 0 ? '+' : '';
  return `${sign}${value / 100}%`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<PerformanceSummary>(
      '/api/v1/performance/summary',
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

const loadScenarios = () =>
  loadTable(
    scenarios,
    '/api/v1/performance/scenarios',
    scenarios.status.value === 'all'
      ? undefined
      : { enabled: scenarios.status.value },
  );

async function loadScenarioRuns() {
  if (!runScenarioId.value) {
    scenarioRuns.items.value = [];
    scenarioRuns.total.value = 0;
    scenarioRuns.loading.value = false;
    scenarioRuns.error.value = null;
    return;
  }
  await loadTable(
    scenarioRuns,
    `/api/v1/performance/scenarios/${runScenarioId.value}/runs`,
  );
}

const loadRuns = () =>
  loadTable(runs, '/api/v1/performance/runs', {
    ...(runs.status.value === 'all' ? {} : { verdict: runs.status.value }),
    ...(runRegression.value === 'all'
      ? {}
      : { regression: runRegression.value }),
  });

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadScenarios(),
    loadScenarioRuns(),
    loadRuns(),
  ]);
  if (!runScenarioId.value && scenarios.items.value.length) {
    runScenarioId.value = scenarios.items.value[0]?.id ?? '';
    await loadScenarioRuns();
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

function parsePercentBp(value: string): number | undefined {
  const parsed = parseNumber(value);
  return parsed === undefined ? undefined : Math.round(parsed * 100);
}

function resetScenarioForm() {
  editingScenarioId.value = null;
  scenarioSlug.value = '';
  scenarioName.value = '';
  scenarioDescription.value = '';
  scenarioTarget.value = 'api';
  scenarioEnvironment.value = 'staging';
  scenarioUsers.value = '50';
  scenarioDuration.value = '300';
  scenarioRampUp.value = '60';
  scenarioP95.value = '500';
  scenarioP99.value = '';
  scenarioErrorRate.value = '1';
  scenarioThroughput.value = '';
  scenarioTolerance.value = '10';
  scenarioEnabled.value = true;
}

function editScenario(scenario: LoadTestScenario) {
  editingScenarioId.value = scenario.id;
  scenarioSlug.value = scenario.slug;
  scenarioName.value = scenario.name;
  scenarioDescription.value = scenario.description ?? '';
  scenarioTarget.value = scenario.targetKind;
  scenarioEnvironment.value = scenario.environment;
  scenarioUsers.value = String(scenario.virtualUsers);
  scenarioDuration.value = String(scenario.durationSeconds);
  scenarioRampUp.value = String(scenario.rampUpSeconds);
  scenarioP95.value = String(scenario.p95BudgetMs);
  scenarioP99.value =
    scenario.p99BudgetMs === null || scenario.p99BudgetMs === undefined
      ? ''
      : String(scenario.p99BudgetMs);
  scenarioErrorRate.value = String(scenario.maxErrorRateBp / 100);
  scenarioThroughput.value =
    scenario.minThroughputRps === null ||
    scenario.minThroughputRps === undefined
      ? ''
      : String(scenario.minThroughputRps);
  scenarioTolerance.value = String(scenario.regressionToleranceBp / 100);
  scenarioEnabled.value = scenario.enabled;
}

const saveScenario = () =>
  run(
    'save-scenario',
    async () => {
      const body = {
        slug: scenarioSlug.value.trim(),
        name: scenarioName.value.trim(),
        description: scenarioDescription.value.trim() || undefined,
        targetKind: scenarioTarget.value,
        environment: scenarioEnvironment.value,
        virtualUsers: parseNumber(scenarioUsers.value),
        durationSeconds: parseNumber(scenarioDuration.value),
        rampUpSeconds: parseNumber(scenarioRampUp.value),
        p95BudgetMs: parseNumber(scenarioP95.value),
        p99BudgetMs: parseNumber(scenarioP99.value),
        maxErrorRateBp: parsePercentBp(scenarioErrorRate.value),
        minThroughputRps: parseNumber(scenarioThroughput.value),
        regressionToleranceBp: parsePercentBp(scenarioTolerance.value),
        enabled: scenarioEnabled.value,
      };
      if (editingScenarioId.value) {
        await api.put<LoadTestScenario>(
          `/api/v1/performance/scenarios/${editingScenarioId.value}`,
          body,
        );
      } else {
        await api.post<LoadTestScenario>('/api/v1/performance/scenarios', body);
      }
      resetScenarioForm();
    },
    'Đã lưu kịch bản kiểm thử tải.',
  );

const scenarioAction = (scenario: LoadTestScenario, action: string) =>
  run(
    `${action}-scenario-${scenario.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<LoadTestScenario>(
          `/api/v1/performance/scenarios/${scenario.id}`,
        );
      } else {
        await api.post<LoadTestScenario>(
          `/api/v1/performance/scenarios/${scenario.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật kịch bản kiểm thử tải.',
  );

const recordRun = () =>
  run(
    'record-run',
    async () => {
      lastRun.value = await api.post<LoadTestRun>(
        `/api/v1/performance/scenarios/${runScenarioId.value}/runs`,
        {
          source: runSource.value,
          requestsTotal: Number(runRequests.value),
          errorsTotal: Number(runErrors.value || '0'),
          throughputRps: Number(runThroughput.value),
          avgLatencyMs: Number(runAvg.value),
          p50LatencyMs: Number(runP50.value),
          p95LatencyMs: Number(runP95.value),
          p99LatencyMs: Number(runP99.value),
          maxLatencyMs: Number(runMax.value),
          commitSha: runCommit.value.trim() || undefined,
          markBaseline: runMarkBaseline.value,
        },
      );
    },
    'Đã ghi lượt chạy kiểm thử.',
  );

const markBaseline = (item: LoadTestRun) =>
  run(
    `baseline-run-${item.id}`,
    async () => {
      await api.post<LoadTestRun>(
        `/api/v1/performance/runs/${item.id}/baseline`,
        {},
      );
    },
    'Đã đặt lượt chạy làm mốc so sánh.',
  );

watch([scenarios.page, scenarios.perPage, scenarios.status], loadScenarios);
watch([scenarioRuns.page, scenarioRuns.perPage, runScenarioId], loadScenarioRuns);
watch([runs.page, runs.perPage, runs.status, runRegression], loadRuns);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Hiệu năng · Kiểm thử tải</h1>
      <p class="text-sm text-muted">
        Sổ kịch bản kiểm thử tải theo trung tâm: ngân sách hiệu năng
        (p95/p99, tỷ lệ lỗi, thông lượng tối thiểu), ghi kết quả lượt chạy
        từ máy cục bộ/CI/staging, máy chủ tự chấm đạt/vượt ngân sách và so
        sánh hồi quy với lượt mốc. Trang này không tự tạo tải và không gọi
        dịch vụ ngoài; không chạy tải lên production.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Kịch bản đang bật / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.scenariosEnabled }} / {{ summary.scenariosTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đang tắt {{ summary.scenariosDisabled }} ·
          {{ summary.baselinesTotal }} lượt mốc
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt chạy đạt ngân sách</p>
        <p class="text-2xl font-bold">{{ summary.runsPassed }}</p>
        <span class="block text-xs text-muted">
          Vượt ngân sách {{ summary.runsFailed }} / {{ summary.runsTotal }}
          lượt
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt hồi quy so với mốc</p>
        <p class="text-2xl font-bold">{{ summary.regressionsTotal }}</p>
        <span class="block text-xs text-muted">
          p95/tỷ lệ lỗi/thông lượng xấu đi quá dung sai của kịch bản
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt chạy gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestRunAt) }}
        </p>
        <span class="block text-xs text-muted">
          Kết quả ghi qua API từ máy cục bộ/CI/staging
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Kịch bản kiểm thử tải</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã kịch bản">
          <UInput
            v-model="scenarioSlug"
            class="w-52"
            placeholder="Ví dụ: login_load"
          />
        </UFormField>
        <UFormField label="Tên kịch bản">
          <UInput
            v-model="scenarioName"
            class="w-52"
            placeholder="Ví dụ: Tải đăng nhập giờ cao điểm"
          />
        </UFormField>
        <UFormField label="Đối tượng">
          <USelect
            v-model="scenarioTarget"
            :items="Object.entries(TARGET_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Môi trường chạy">
          <USelect
            v-model="scenarioEnvironment"
            :items="Object.entries(ENVIRONMENT_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Người dùng ảo">
          <UInput v-model="scenarioUsers" class="w-32" placeholder="50" />
        </UFormField>
        <UFormField label="Thời lượng (giây)">
          <UInput v-model="scenarioDuration" class="w-36" placeholder="300" />
        </UFormField>
        <UFormField label="Tăng tải dần (giây)">
          <UInput v-model="scenarioRampUp" class="w-40" placeholder="60" />
        </UFormField>
        <UFormField label="Ngân sách p95 (ms)">
          <UInput v-model="scenarioP95" class="w-40" placeholder="500" />
        </UFormField>
        <UFormField label="Ngân sách p99 (ms)">
          <UInput
            v-model="scenarioP99"
            class="w-40"
            placeholder="Tuỳ chọn, ví dụ: 1000"
          />
        </UFormField>
        <UFormField label="Tỷ lệ lỗi tối đa (%)">
          <UInput v-model="scenarioErrorRate" class="w-40" placeholder="1" />
        </UFormField>
        <UFormField label="Thông lượng tối thiểu (req/s)">
          <UInput
            v-model="scenarioThroughput"
            class="w-48"
            placeholder="Tuỳ chọn, ví dụ: 100"
          />
        </UFormField>
        <UFormField label="Dung sai hồi quy (%)">
          <UInput v-model="scenarioTolerance" class="w-40" placeholder="10" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="scenarioDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UFormField label="Đang bật">
          <USwitch v-model="scenarioEnabled" />
        </UFormField>
        <UButton
          icon="i-lucide-gauge"
          :loading="busy === 'save-scenario'"
          @click="saveScenario"
        >
          {{ editingScenarioId ? 'Lưu kịch bản' : 'Thêm kịch bản' }}
        </UButton>
        <UButton
          v-if="editingScenarioId"
          variant="soft"
          color="neutral"
          @click="resetScenarioForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="scenarios.error.value"
        color="error"
        variant="soft"
        :title="scenarios.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadScenarios }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái kịch bản">
          <USelect
            v-model="scenarios.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Đang bật', value: 'true' },
              { label: 'Đang tắt', value: 'false' },
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="scenarios.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="scenarios.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!scenarios.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có kịch bản kiểm thử tải nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Kịch bản</th>
              <th class="px-4 py-3">Ngân sách · Lượt gần nhất</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="scenario in scenarios.items.value"
              :key="scenario.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ scenario.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ TARGET_LABELS[scenario.targetKind] ?? scenario.targetKind }}
                  ·
                  {{
                    ENVIRONMENT_LABELS[scenario.environment] ??
                    scenario.environment
                  }}
                  · {{ scenario.slug }} · {{ scenario.virtualUsers }} người
                  dùng ảo · {{ scenario.durationSeconds }} giây
                </span>
                <span
                  v-if="scenario.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ scenario.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  p95 ≤ {{ scenario.p95BudgetMs }} ms
                  <template v-if="scenario.p99BudgetMs">
                    · p99 ≤ {{ scenario.p99BudgetMs }} ms
                  </template>
                  · lỗi ≤ {{ scenario.maxErrorRateBp / 100 }}%
                </span>
                <span class="block text-xs text-muted">
                  {{ scenario.runsPassed }} đạt · {{ scenario.runsFailed }}
                  vượt · {{ scenario.regressionsTotal }} hồi quy · gần nhất
                  {{
                    scenario.latestVerdict
                      ? (VERDICT_LABELS[scenario.latestVerdict] ??
                        scenario.latestVerdict)
                      : 'chưa chạy'
                  }}
                  p95 {{ formatMs(scenario.latestP95LatencyMs) }}
                  ({{ formatDateTime(scenario.latestRunAt) }})
                </span>
              </td>
              <td class="px-4 py-3">
                {{ scenario.enabled ? 'Đang bật' : 'Đang tắt' }}
                <span
                  v-if="scenario.baselineRunId"
                  class="block text-xs text-muted"
                >
                  Đã có lượt mốc
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editScenario(scenario)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="!scenario.enabled"
                    size="xs"
                    variant="soft"
                    :loading="busy === `enable-scenario-${scenario.id}`"
                    @click="scenarioAction(scenario, 'enable')"
                  >
                    Bật
                  </UButton>
                  <UButton
                    v-if="scenario.enabled"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `disable-scenario-${scenario.id}`"
                    @click="scenarioAction(scenario, 'disable')"
                  >
                    Tắt
                  </UButton>
                  <UButton
                    v-if="!scenario.enabled"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-scenario-${scenario.id}`"
                    @click="scenarioAction(scenario, 'delete')"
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
        v-if="scenarios.total.value > scenarios.perPage.value"
        v-model:page="scenarios.page.value"
        :total="scenarios.total.value"
        :items-per-page="scenarios.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Ghi kết quả lượt chạy</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Kịch bản">
          <USelect
            v-model="runScenarioId"
            :items="scenarios.items.value.map((item) => ({ label: item.name, value: item.id }))"
            class="w-64"
          />
        </UFormField>
        <UFormField label="Nguồn kết quả">
          <USelect
            v-model="runSource"
            :items="Object.entries(SOURCE_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Tổng yêu cầu">
          <UInput v-model="runRequests" class="w-36" placeholder="Ví dụ: 10000" />
        </UFormField>
        <UFormField label="Yêu cầu lỗi">
          <UInput v-model="runErrors" class="w-32" placeholder="0" />
        </UFormField>
        <UFormField label="Thông lượng (req/s)">
          <UInput v-model="runThroughput" class="w-40" placeholder="Ví dụ: 120" />
        </UFormField>
        <UFormField label="Trung bình (ms)">
          <UInput v-model="runAvg" class="w-36" placeholder="Ví dụ: 100" />
        </UFormField>
        <UFormField label="p50 (ms)">
          <UInput v-model="runP50" class="w-32" placeholder="Ví dụ: 120" />
        </UFormField>
        <UFormField label="p95 (ms)">
          <UInput v-model="runP95" class="w-32" placeholder="Ví dụ: 400" />
        </UFormField>
        <UFormField label="p99 (ms)">
          <UInput v-model="runP99" class="w-32" placeholder="Ví dụ: 800" />
        </UFormField>
        <UFormField label="Tối đa (ms)">
          <UInput v-model="runMax" class="w-36" placeholder="Ví dụ: 2000" />
        </UFormField>
        <UFormField label="Commit">
          <UInput
            v-model="runCommit"
            class="w-40"
            placeholder="Tuỳ chọn, ví dụ: abc1234"
          />
        </UFormField>
        <UFormField label="Đặt làm mốc">
          <USwitch v-model="runMarkBaseline" />
        </UFormField>
        <UButton
          icon="i-lucide-play"
          :loading="busy === 'record-run'"
          :disabled="!runScenarioId"
          @click="recordRun"
        >
          Ghi lượt chạy
        </UButton>
      </div>
      <UAlert
        v-if="lastRun"
        :color="lastRun.verdict === 'passed' && !lastRun.regression ? 'success' : 'warning'"
        variant="soft"
        :title="`Lượt vừa ghi: ${VERDICT_LABELS[lastRun.verdict] ?? lastRun.verdict}${lastRun.regression ? ' · hồi quy so với mốc' : ''}`"
        :description="`p95 ${formatMs(lastRun.p95LatencyMs)} (lệch mốc ${formatBp(lastRun.p95DeltaBp)}), tỷ lệ lỗi ${lastRun.errorRateBp / 100}%, thông lượng ${lastRun.throughputRps} req/s.`"
      />
      <UAlert
        v-if="scenarioRuns.error.value"
        color="error"
        variant="soft"
        :title="scenarioRuns.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadScenarioRuns }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Kịch bản xem lượt chạy">
          <USelect
            v-model="runScenarioId"
            :items="scenarios.items.value.map((item) => ({ label: item.name, value: item.id }))"
            class="w-64"
          />
        </UFormField>
        <USelect
          v-model="scenarioRuns.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="scenarioRuns.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!scenarioRuns.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Kịch bản này chưa có lượt chạy nào được ghi.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lượt chạy</th>
              <th class="px-4 py-3">Độ trễ · Thông lượng</th>
              <th class="px-4 py-3">Kết luận</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="item in scenarioRuns.items.value"
              :key="item.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ formatDateTime(item.recordedAt) }}
                <span class="block text-xs font-normal text-muted">
                  {{ SOURCE_LABELS[item.source] ?? item.source }} ·
                  {{ item.requestsTotal }} yêu cầu · {{ item.errorsTotal }}
                  lỗi ({{ item.errorRateBp / 100 }}%)
                  <template v-if="item.commitSha">
                    · commit {{ item.commitSha }}
                  </template>
                  <template v-if="item.isBaseline"> · lượt mốc</template>
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  p95 {{ formatMs(item.p95LatencyMs) }} · p99
                  {{ formatMs(item.p99LatencyMs) }} ·
                  {{ item.throughputRps }} req/s
                </span>
                <span class="block text-xs text-muted">
                  Lệch mốc: p95 {{ formatBp(item.p95DeltaBp) }} · thông lượng
                  {{ formatBp(item.throughputDeltaBp) }} · lỗi
                  {{ formatBp(item.errorRateDeltaBp) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ VERDICT_LABELS[item.verdict] ?? item.verdict }}
                <span v-if="item.regression" class="block text-xs text-error">
                  Hồi quy so với mốc
                </span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && !item.isBaseline && item.verdict === 'passed'"
                  class="flex justify-end"
                >
                  <UButton
                    size="xs"
                    variant="soft"
                    :loading="busy === `baseline-run-${item.id}`"
                    @click="markBaseline(item)"
                  >
                    Đặt làm mốc
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="scenarioRuns.total.value > scenarioRuns.perPage.value"
        v-model:page="scenarioRuns.page.value"
        :total="scenarioRuns.total.value"
        :items-per-page="scenarioRuns.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Mọi lượt chạy</h2>
      <UAlert
        v-if="runs.error.value"
        color="error"
        variant="soft"
        :title="runs.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRuns }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Kết luận">
          <USelect
            v-model="runs.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Đạt ngân sách', value: 'passed' },
              { label: 'Vượt ngân sách', value: 'failed' },
            ]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Hồi quy">
          <USelect
            v-model="runRegression"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Có hồi quy', value: 'true' },
              { label: 'Không hồi quy', value: 'false' },
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="runs.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="runs.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!runs.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lượt chạy nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Kịch bản · Lượt chạy</th>
              <th class="px-4 py-3">Độ trễ · Thông lượng</th>
              <th class="px-4 py-3">Kết luận</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in runs.items.value" :key="item.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ item.scenarioName ?? item.scenarioSlug ?? 'Kịch bản' }}
                <span class="block text-xs font-normal text-muted">
                  {{ formatDateTime(item.recordedAt) }} ·
                  {{ SOURCE_LABELS[item.source] ?? item.source }} ·
                  {{ item.requestsTotal }} yêu cầu
                  <template v-if="item.isBaseline"> · lượt mốc</template>
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  p95 {{ formatMs(item.p95LatencyMs) }} ·
                  {{ item.throughputRps }} req/s · lỗi
                  {{ item.errorRateBp / 100 }}%
                </span>
                <span class="block text-xs text-muted">
                  Lệch mốc: p95 {{ formatBp(item.p95DeltaBp) }} · thông lượng
                  {{ formatBp(item.throughputDeltaBp) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ VERDICT_LABELS[item.verdict] ?? item.verdict }}
                <span v-if="item.regression" class="block text-xs text-error">
                  Hồi quy so với mốc
                </span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && !item.isBaseline && item.verdict === 'passed'"
                  class="flex justify-end"
                >
                  <UButton
                    size="xs"
                    variant="soft"
                    :loading="busy === `baseline-run-${item.id}`"
                    @click="markBaseline(item)"
                  >
                    Đặt làm mốc
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="runs.total.value > runs.perPage.value"
        v-model:page="runs.page.value"
        :total="runs.total.value"
        :items-per-page="runs.perPage.value"
      />
    </section>
  </div>
</template>
