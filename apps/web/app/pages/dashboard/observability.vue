<script setup lang="ts">
import type {
  ObservabilityIncident,
  ObservabilityMetric,
  ObservabilitySample,
  ObservabilitySummary,
  RecordedObservabilitySample,
} from '@lms/api-client';

// Observability registry (feature 83):
// per-center metric definitions with
// warn/critical thresholds, samples recorded
// through the API and alert incidents that
// breaching samples open or dedupe into. This
// complements the process /metrics endpoint,
// health probes and audit log; no external
// observability service is called and no
// alert is sent anywhere. The backend stays
// the gate (permissions, thresholds,
// lifecycles).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const KIND_LABELS: Record<string, string> = {
  gauge: 'Giá trị tức thời (gauge)',
  counter: 'Bộ đếm (counter)',
  histogram: 'Phân bố (histogram)',
};
const DIRECTION_LABELS: Record<string, string> = {
  above: 'Vượt lên trên ngưỡng',
  below: 'Tụt xuống dưới ngưỡng',
};
const SOURCE_LABELS: Record<string, string> = {
  manual: 'Ghi tay',
  health: 'Kiểm tra sức khoẻ',
  metrics_endpoint: 'Endpoint /metrics',
  import: 'Nhập dữ liệu',
};
const STATUS_LABELS: Record<string, string> = {
  open: 'Đang mở',
  acknowledged: 'Đã ghi nhận',
  resolved: 'Đã xử lý',
};
const SEVERITY_LABELS: Record<string, string> = {
  warning: 'Cảnh báo',
  critical: 'Nghiêm trọng',
};

const summary = ref<ObservabilitySummary | null>(null);
const busy = ref<string | null>(null);
const lastRecorded = ref<RecordedObservabilitySample | null>(null);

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

const metrics = useTable<ObservabilityMetric>();
const samples = useTable<ObservabilitySample>();
const incidents = useTable<ObservabilityIncident>();

const metricSlug = ref('');
const metricName = ref('');
const metricDescription = ref('');
const metricKind = ref('gauge');
const metricUnit = ref('');
const metricWarn = ref('');
const metricCritical = ref('');
const metricDirection = ref('above');
const metricEnabled = ref(true);
const editingMetricId = ref<string | null>(null);

const sampleMetricId = ref('');
const sampleValue = ref('');
const sampleSource = ref('manual');
const incidentSeverity = ref('all');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function formatValue(value?: number | null, unit?: string | null): string {
  if (value === null || value === undefined) return '—';
  return unit ? `${value} ${unit}` : String(value);
}

async function loadSummary() {
  try {
    summary.value = await api.get<ObservabilitySummary>(
      '/api/v1/observability/summary',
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

const loadMetrics = () =>
  loadTable(
    metrics,
    '/api/v1/observability/metrics',
    metrics.status.value === 'all'
      ? undefined
      : { enabled: metrics.status.value },
  );

async function loadSamples() {
  if (!sampleMetricId.value) {
    samples.items.value = [];
    samples.total.value = 0;
    samples.loading.value = false;
    samples.error.value = null;
    return;
  }
  await loadTable(
    samples,
    `/api/v1/observability/metrics/${sampleMetricId.value}/samples`,
  );
}

const loadIncidents = () =>
  loadTable(incidents, '/api/v1/observability/incidents', {
    ...(incidents.status.value === 'all'
      ? {}
      : { status: incidents.status.value }),
    ...(incidentSeverity.value === 'all'
      ? {}
      : { severity: incidentSeverity.value }),
  });

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadMetrics(),
    loadSamples(),
    loadIncidents(),
  ]);
  if (!sampleMetricId.value && metrics.items.value.length) {
    sampleMetricId.value = metrics.items.value[0]?.id ?? '';
    await loadSamples();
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

function parseThreshold(value: string): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number(trimmed);
  return Number.isNaN(parsed) ? undefined : parsed;
}

function resetMetricForm() {
  editingMetricId.value = null;
  metricSlug.value = '';
  metricName.value = '';
  metricDescription.value = '';
  metricKind.value = 'gauge';
  metricUnit.value = '';
  metricWarn.value = '';
  metricCritical.value = '';
  metricDirection.value = 'above';
  metricEnabled.value = true;
}

function editMetric(metric: ObservabilityMetric) {
  editingMetricId.value = metric.id;
  metricSlug.value = metric.slug;
  metricName.value = metric.name;
  metricDescription.value = metric.description ?? '';
  metricKind.value = metric.kind;
  metricUnit.value = metric.unit ?? '';
  metricWarn.value =
    metric.warnThreshold === null || metric.warnThreshold === undefined
      ? ''
      : String(metric.warnThreshold);
  metricCritical.value =
    metric.criticalThreshold === null ||
    metric.criticalThreshold === undefined
      ? ''
      : String(metric.criticalThreshold);
  metricDirection.value = metric.direction;
  metricEnabled.value = metric.enabled;
}

const saveMetric = () =>
  run(
    'save-metric',
    async () => {
      const body = {
        slug: metricSlug.value.trim(),
        name: metricName.value.trim(),
        description: metricDescription.value.trim() || undefined,
        kind: metricKind.value,
        unit: metricUnit.value.trim() || undefined,
        warnThreshold: parseThreshold(metricWarn.value),
        criticalThreshold: parseThreshold(metricCritical.value),
        direction: metricDirection.value,
        enabled: metricEnabled.value,
      };
      if (editingMetricId.value) {
        await api.put<ObservabilityMetric>(
          `/api/v1/observability/metrics/${editingMetricId.value}`,
          body,
        );
      } else {
        await api.post<ObservabilityMetric>(
          '/api/v1/observability/metrics',
          body,
        );
      }
      resetMetricForm();
    },
    'Đã lưu chỉ số quan trắc.',
  );

const metricAction = (metric: ObservabilityMetric, action: string) =>
  run(
    `${action}-metric-${metric.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<ObservabilityMetric>(
          `/api/v1/observability/metrics/${metric.id}`,
        );
      } else {
        await api.post<ObservabilityMetric>(
          `/api/v1/observability/metrics/${metric.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật chỉ số quan trắc.',
  );

const recordSample = () =>
  run(
    'record-sample',
    async () => {
      lastRecorded.value = await api.post<RecordedObservabilitySample>(
        `/api/v1/observability/metrics/${sampleMetricId.value}/samples`,
        {
          value: Number(sampleValue.value),
          source: sampleSource.value,
        },
      );
      sampleValue.value = '';
    },
    'Đã ghi mẫu quan trắc.',
  );

const incidentAction = (incident: ObservabilityIncident, action: string) =>
  run(
    `${action}-incident-${incident.id}`,
    async () => {
      await api.post<ObservabilityIncident>(
        `/api/v1/observability/incidents/${incident.id}/${action}`,
        {},
      );
    },
    'Đã cập nhật sự cố cảnh báo.',
  );

watch([metrics.page, metrics.perPage, metrics.status], loadMetrics);
watch([samples.page, samples.perPage, sampleMetricId], loadSamples);
watch(
  [incidents.page, incidents.perPage, incidents.status, incidentSeverity],
  loadIncidents,
);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Quan trắc · Cảnh báo</h1>
      <p class="text-sm text-muted">
        Sổ chỉ số quan trắc theo trung tâm: định nghĩa chỉ số kèm ngưỡng
        cảnh báo/nghiêm trọng, ghi mẫu qua API và xử lý sự cố cảnh báo khi
        mẫu vượt ngưỡng (lặp lại thì gộp vào sự cố đang mở). Sổ này bổ sung
        cho endpoint /metrics, kiểm tra sức khoẻ và nhật ký kiểm toán của hệ
        thống; không gọi dịch vụ quan trắc ngoài và không gửi cảnh báo ra
        ngoài.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Chỉ số đang bật / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.metricsEnabled }} / {{ summary.metricsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đang tắt {{ summary.metricsDisabled }} · {{ summary.samplesTotal }}
          mẫu đã ghi
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sự cố đang mở</p>
        <p class="text-2xl font-bold">{{ summary.incidentsOpen }}</p>
        <span class="block text-xs text-muted">
          Đã ghi nhận {{ summary.incidentsAcknowledged }} · đã xử lý
          {{ summary.incidentsResolved }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sự cố nghiêm trọng đang sống</p>
        <p class="text-2xl font-bold">{{ summary.incidentsCriticalLive }}</p>
        <span class="block text-xs text-muted">
          Gồm sự cố đang mở và đã ghi nhận ở mức nghiêm trọng
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mẫu gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestSampleAt) }}
        </p>
        <span class="block text-xs text-muted">
          Sự cố gần nhất {{ formatDateTime(summary.latestIncidentAt) }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Chỉ số quan trắc</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã chỉ số">
          <UInput
            v-model="metricSlug"
            class="w-52"
            placeholder="Ví dụ: http_error_rate"
          />
        </UFormField>
        <UFormField label="Tên chỉ số">
          <UInput
            v-model="metricName"
            class="w-52"
            placeholder="Ví dụ: Tỷ lệ lỗi HTTP"
          />
        </UFormField>
        <UFormField label="Loại chỉ số">
          <USelect
            v-model="metricKind"
            :items="Object.entries(KIND_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-56"
          />
        </UFormField>
        <UFormField label="Đơn vị">
          <UInput v-model="metricUnit" class="w-32" placeholder="Ví dụ: %" />
        </UFormField>
        <UFormField label="Ngưỡng cảnh báo">
          <UInput v-model="metricWarn" class="w-36" placeholder="Ví dụ: 5" />
        </UFormField>
        <UFormField label="Ngưỡng nghiêm trọng">
          <UInput
            v-model="metricCritical"
            class="w-40"
            placeholder="Ví dụ: 10"
          />
        </UFormField>
        <UFormField label="Chiều vượt ngưỡng">
          <USelect
            v-model="metricDirection"
            :items="Object.entries(DIRECTION_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="metricDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UFormField label="Đang bật">
          <USwitch v-model="metricEnabled" />
        </UFormField>
        <UButton
          icon="i-lucide-activity"
          :loading="busy === 'save-metric'"
          @click="saveMetric"
        >
          {{ editingMetricId ? 'Lưu chỉ số' : 'Thêm chỉ số' }}
        </UButton>
        <UButton
          v-if="editingMetricId"
          variant="soft"
          color="neutral"
          @click="resetMetricForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="metrics.error.value"
        color="error"
        variant="soft"
        :title="metrics.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadMetrics }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái chỉ số">
          <USelect
            v-model="metrics.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Đang bật', value: 'true' },
              { label: 'Đang tắt', value: 'false' },
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="metrics.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="metrics.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!metrics.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có chỉ số quan trắc nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Chỉ số</th>
              <th class="px-4 py-3">Ngưỡng · Giá trị gần nhất</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="metric in metrics.items.value"
              :key="metric.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ metric.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[metric.kind] ?? metric.kind }} ·
                  {{ metric.slug }} · {{ metric.samplesTotal }} mẫu ·
                  {{ metric.liveIncidents }} sự cố đang sống
                </span>
                <span
                  v-if="metric.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ metric.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  Cảnh báo
                  {{ formatValue(metric.warnThreshold, metric.unit) }} ·
                  nghiêm trọng
                  {{ formatValue(metric.criticalThreshold, metric.unit) }}
                </span>
                <span class="block text-xs text-muted">
                  {{ DIRECTION_LABELS[metric.direction] ?? metric.direction }}
                  · gần nhất
                  {{ formatValue(metric.latestValue, metric.unit) }}
                  ({{ formatDateTime(metric.latestSampleAt) }})
                </span>
              </td>
              <td class="px-4 py-3">
                {{ metric.enabled ? 'Đang bật' : 'Đang tắt' }}
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage"
                  class="flex flex-wrap justify-end gap-2"
                >
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editMetric(metric)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="!metric.enabled"
                    size="xs"
                    variant="soft"
                    :loading="busy === `enable-metric-${metric.id}`"
                    @click="metricAction(metric, 'enable')"
                  >
                    Bật
                  </UButton>
                  <UButton
                    v-if="metric.enabled"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `disable-metric-${metric.id}`"
                    @click="metricAction(metric, 'disable')"
                  >
                    Tắt
                  </UButton>
                  <UButton
                    v-if="!metric.enabled && !metric.liveIncidents"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-metric-${metric.id}`"
                    @click="metricAction(metric, 'delete')"
                  >
                    Xoá
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ metrics.total.value }} chỉ số</p>
        <UPagination
          v-model:page="metrics.page.value"
          :total="metrics.total.value"
          :items-per-page="metrics.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Ghi mẫu · Mẫu gần đây</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Chỉ số">
          <USelect
            v-model="sampleMetricId"
            :items="metrics.items.value.map((metric) => ({ label: `${metric.name} (${metric.slug})`, value: metric.id }))"
            class="w-72"
            placeholder="Chọn chỉ số"
          />
        </UFormField>
        <template v-if="canManage">
          <UFormField label="Giá trị">
            <UInput v-model="sampleValue" class="w-36" placeholder="Ví dụ: 7.5" />
          </UFormField>
          <UFormField label="Nguồn">
            <USelect
              v-model="sampleSource"
              :items="Object.entries(SOURCE_LABELS).map(([value, label]) => ({ label, value }))"
              class="w-52"
            />
          </UFormField>
          <UButton
            icon="i-lucide-plus"
            :loading="busy === 'record-sample'"
            @click="recordSample"
          >
            Ghi mẫu
          </UButton>
        </template>
        <USelect
          v-model="samples.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="lastRecorded" class="rounded-lg border p-4 text-sm">
        <p class="font-medium">
          Đã ghi giá trị {{ lastRecorded.sample.value }} ({{
            SOURCE_LABELS[lastRecorded.sample.source] ??
            lastRecorded.sample.source
          }})
          <template v-if="lastRecorded.incident">
            ·
            {{
              lastRecorded.incidentCreated
                ? 'mở sự cố mới'
                : 'gộp vào sự cố đang sống'
            }}
            mức
            {{
              SEVERITY_LABELS[lastRecorded.incident.severity] ??
              lastRecorded.incident.severity
            }}
            ({{ lastRecorded.incident.breachCount }} lần vượt ngưỡng)
          </template>
          <template v-else>· không vượt ngưỡng</template>
        </p>
      </div>
      <UAlert
        v-if="samples.error.value"
        color="error"
        variant="soft"
        :title="samples.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadSamples }]"
      />
      <div v-if="samples.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!samples.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có mẫu nào cho chỉ số đang chọn.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Giá trị</th>
              <th class="px-4 py-3">Nguồn</th>
              <th class="px-4 py-3">Thời điểm ghi</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="sample in samples.items.value"
              :key="sample.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ sample.value }}
                <span class="block text-xs font-normal text-muted">
                  {{ sample.metricSlug ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ SOURCE_LABELS[sample.source] ?? sample.source }}
              </td>
              <td class="px-4 py-3">
                {{ formatDateTime(sample.recordedAt) }}
                <span class="block text-xs text-muted">
                  {{ sample.recordedByName ?? '—' }}
                </span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ samples.total.value }} mẫu</p>
        <UPagination
          v-model:page="samples.page.value"
          :total="samples.total.value"
          :items-per-page="samples.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Sự cố cảnh báo</h2>
      <UAlert
        v-if="incidents.error.value"
        color="error"
        variant="soft"
        :title="incidents.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadIncidents }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái sự cố">
          <USelect
            v-model="incidents.status.value"
            :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value }))]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Mức độ">
          <USelect
            v-model="incidentSeverity"
            :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(SEVERITY_LABELS).map(([value, label]) => ({ label, value }))]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="incidents.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="incidents.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!incidents.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có sự cố cảnh báo nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Sự cố</th>
              <th class="px-4 py-3">Giá trị vượt ngưỡng</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="incident in incidents.items.value"
              :key="incident.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ incident.metricName ?? incident.metricSlug ?? '—' }}
                <span class="block text-xs font-normal text-muted">
                  {{ SEVERITY_LABELS[incident.severity] ?? incident.severity }}
                  · mở lúc {{ formatDateTime(incident.openedAt) }} ·
                  {{ incident.breachCount }} lần vượt ngưỡng
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  Đầu {{ incident.firstValue }} · gần nhất
                  {{ incident.lastValue }}
                </span>
                <span class="block text-xs text-muted">
                  Vượt gần nhất
                  {{ formatDateTime(incident.lastBreachedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[incident.status] ?? incident.status }}
                <span
                  v-if="incident.acknowledgedAt"
                  class="block text-xs text-muted"
                >
                  Ghi nhận {{ formatDateTime(incident.acknowledgedAt) }}
                  {{ incident.acknowledgedByName ?? '' }}
                </span>
                <span
                  v-if="incident.resolvedAt"
                  class="block text-xs text-muted"
                >
                  Xử lý {{ formatDateTime(incident.resolvedAt) }}
                  {{ incident.resolvedByName ?? '' }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && incident.status !== 'resolved'"
                  class="flex flex-wrap justify-end gap-2"
                >
                  <UButton
                    v-if="incident.status === 'open'"
                    size="xs"
                    variant="soft"
                    :loading="busy === `acknowledge-incident-${incident.id}`"
                    @click="incidentAction(incident, 'acknowledge')"
                  >
                    Ghi nhận
                  </UButton>
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `resolve-incident-${incident.id}`"
                    @click="incidentAction(incident, 'resolve')"
                  >
                    Đã xử lý
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">
          Tổng {{ incidents.total.value }} sự cố
        </p>
        <UPagination
          v-model:page="incidents.page.value"
          :total="incidents.total.value"
          :items-per-page="incidents.perPage.value"
        />
      </div>
    </section>
  </div>
</template>
