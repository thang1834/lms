<script setup lang="ts">
import type {
  ForecastRun,
  ForecastRunDetail,
  ForecastSummary,
} from '@lms/api-client';

// Operations forecast (phase 9, feature 66):
// managers run a deterministic monthly forecast
// (linear trend or moving average) over data the
// center already holds and later compare forecast
// months with the actual values. No AI provider
// and no external service is called; the backend
// stays the gate (permissions, lifecycle, at
// least three observed history months).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) =>
    auth.roles.includes(role),
  ),
);

const METRIC_LABELS: Record<string, string> = {
  new_enrollments: 'Ghi danh mới',
  active_students: 'Học viên đang học',
  collected_revenue: 'Doanh thu học phí đã thu',
  attendance_rate: 'Tỷ lệ điểm danh (%)',
};
const METHOD_LABELS: Record<string, string> = {
  linear_trend: 'Xu hướng tuyến tính',
  moving_average: 'Trung bình trượt 3 tháng',
};
const STATUS_LABELS: Record<string, string> = {
  completed: 'Đã chạy',
  archived: 'Đã lưu trữ',
};

const summary = ref<ForecastSummary | null>(null);
const busy = ref<string | null>(null);

const runs = ref<ForecastRun[]>([]);
const runsTotal = ref(0);
const runsPage = ref(1);
const runsPerPage = ref(20);
const runsLoading = ref(true);
const runsError = ref<string | null>(null);
const statusFilter = ref('all');
const metricFilter = ref('all');
const selectedRun = ref<ForecastRunDetail | null>(null);
const detailLoading = ref(false);

const formMetric = ref('new_enrollments');
const formMethod = ref('linear_trend');
const formHistoryMonths = ref(12);
const formHorizonMonths = ref(6);
const formNote = ref('');

function formatValue(metric: string, value?: number | null): string {
  if (value === null || value === undefined) return '—';
  if (metric === 'collected_revenue') {
    return `${new Intl.NumberFormat('vi-VN').format(Math.round(value))} ₫`;
  }
  if (metric === 'attendance_rate') return `${value.toFixed(1)}%`;
  return new Intl.NumberFormat('vi-VN', {
    maximumFractionDigits: 1,
  }).format(value);
}

function formatPeriod(periodStart: string): string {
  const [year, month] = periodStart.split('-');
  return `Tháng ${Number(month)}/${year}`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<ForecastSummary>('/api/v1/forecasts/summary');
  } catch {
    summary.value = null;
  }
}

async function loadRuns() {
  runsLoading.value = true;
  runsError.value = null;
  const params = new URLSearchParams({
    page: String(runsPage.value),
    perPage: String(runsPerPage.value),
  });
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (metricFilter.value !== 'all') params.set('metric', metricFilter.value);
  try {
    const result = await api.getPage<ForecastRun>(`/api/v1/forecasts?${params}`);
    runs.value = result.items;
    runsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    runsError.value = errorMessage(error);
  } finally {
    runsLoading.value = false;
  }
}

async function selectRun(run: ForecastRun) {
  detailLoading.value = true;
  try {
    selectedRun.value = await api.get<ForecastRunDetail>(
      `/api/v1/forecasts/${run.id}`,
    );
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    detailLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadRuns(), loadSummary()]);
  if (selectedRun.value) {
    const current = runs.value.find((run) => run.id === selectedRun.value?.id);
    if (current) await selectRun(current);
  }
}

async function createRun() {
  busy.value = 'create-run';
  try {
    selectedRun.value = await api.post<ForecastRunDetail>('/api/v1/forecasts', {
      metric: formMetric.value,
      method: formMethod.value,
      historyMonths: formHistoryMonths.value,
      horizonMonths: formHorizonMonths.value,
      note: formNote.value.trim() || undefined,
    });
    toast.add({ title: 'Đã chạy dự báo vận hành.', color: 'success' });
    formNote.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function refreshActuals(run: ForecastRun) {
  busy.value = `refresh-${run.id}`;
  try {
    selectedRun.value = await api.post<ForecastRunDetail>(
      `/api/v1/forecasts/${run.id}/refresh-actuals`,
      {},
    );
    toast.add({
      title: 'Đã đối chiếu số thực tế của các tháng đã kết thúc.',
      color: 'success',
    });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function archiveRun(run: ForecastRun) {
  busy.value = `archive-${run.id}`;
  try {
    selectedRun.value = await api.post<ForecastRunDetail>(
      `/api/v1/forecasts/${run.id}/archive`,
      {},
    );
    toast.add({ title: 'Đã lưu trữ lần dự báo.', color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeRun(run: ForecastRun) {
  busy.value = `remove-${run.id}`;
  try {
    await api.delete(`/api/v1/forecasts/${run.id}`);
    toast.add({ title: 'Đã xoá lần dự báo.', color: 'success' });
    if (selectedRun.value?.id === run.id) selectedRun.value = null;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

const maxPointValue = computed(() => {
  if (!selectedRun.value) return 0;
  return Math.max(
    0,
    ...selectedRun.value.points.map((point) =>
      Math.max(point.value, point.upperBound ?? 0, point.actualValue ?? 0),
    ),
  );
});

function barWidth(value: number): string {
  if (!maxPointValue.value) return '0%';
  return `${Math.min(100, (value / maxPointValue.value) * 100)}%`;
}

watch([runsPage, runsPerPage, statusFilter, metricFilter], loadRuns);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Dự báo vận hành</h1>
      <p class="text-sm text-muted">
        Dự báo theo tháng từ dữ liệu trung tâm đã có: ghi danh mới, học
        viên đang học, doanh thu học phí đã thu và tỷ lệ điểm danh. Mỗi
        lần chạy lưu lại số lịch sử, số dự báo kèm khoảng dao động để
        đối chiếu với thực tế khi tháng kết thúc. Dự báo là căn cứ lập
        kế hoạch, không phải cam kết kết quả.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lần dự báo đã chạy / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.runsCompleted }} / {{ summary.runsTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã lưu trữ</p>
        <p class="text-2xl font-bold">{{ summary.runsArchived }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sai số trung bình (MAPE)</p>
        <p class="text-2xl font-bold">
          {{
            summary.averageMapePercent === null ||
            summary.averageMapePercent === undefined
              ? '—'
              : `${summary.averageMapePercent.toFixed(1)}%`
          }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Dự báo doanh thu / ghi danh</p>
        <p class="text-2xl font-bold">
          {{ summary.collectedRevenueRuns }} /
          {{ summary.newEnrollmentsRuns }}
        </p>
      </div>
    </div>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">Chạy dự báo mới</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Chỉ số">
          <USelect
            v-model="formMetric"
            :items="
              Object.entries(METRIC_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-56"
          />
        </UFormField>
        <UFormField label="Phương pháp">
          <USelect
            v-model="formMethod"
            :items="
              Object.entries(METHOD_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-52"
          />
        </UFormField>
        <UFormField label="Tháng lịch sử (3–24)">
          <UInput
            v-model.number="formHistoryMonths"
            type="number"
            min="3"
            max="24"
            class="w-32"
          />
        </UFormField>
        <UFormField label="Tháng dự báo (1–12)">
          <UInput
            v-model.number="formHorizonMonths"
            type="number"
            min="1"
            max="12"
            class="w-32"
          />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNote" class="w-64" />
        </UFormField>
        <UButton
          icon="i-lucide-trending-up"
          :loading="busy === 'create-run'"
          @click="createRun"
        >
          Chạy dự báo
        </UButton>
      </div>
    </section>

    <section class="space-y-4">
      <UAlert
        v-if="runsError"
        color="error"
        variant="soft"
        :title="runsError"
        :actions="[{ label: 'Thử lại', onClick: loadRuns }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Chỉ số">
          <USelect
            v-model="metricFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(METRIC_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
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
          v-model="runsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="runsLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!runs.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lần dự báo nào khớp bộ lọc.
        <template v-if="canManage">
          Chạy dự báo đầu tiên ở biểu mẫu phía trên.
        </template>
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Chỉ số · Phương pháp</th>
              <th class="px-4 py-3">Lịch sử → Dự báo</th>
              <th class="px-4 py-3">Độ khớp · Sai số</th>
              <th class="px-4 py-3">Trạng thái · Người chạy</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="run in runs"
              :key="run.id"
              class="border-t"
              :class="selectedRun?.id === run.id ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                {{ METRIC_LABELS[run.metric] ?? run.metric }}
                <span class="block text-xs font-normal text-muted">
                  {{ METHOD_LABELS[run.method] ?? run.method }}
                  <template v-if="run.note"> · {{ run.note }}</template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ run.historyMonths }} tháng → {{ run.horizonMonths }} tháng
                <span class="block text-xs text-muted">
                  {{ run.sampleCount }} tháng có số liệu ·
                  {{ run.actualizedPointCount }}/{{ run.forecastPointCount }}
                  tháng đã đối chiếu
                </span>
              </td>
              <td class="px-4 py-3">
                <template v-if="run.rSquared !== null && run.rSquared !== undefined">
                  R² {{ run.rSquared.toFixed(2) }}
                </template>
                <template v-else>—</template>
                <span class="block text-xs text-muted">
                  MAPE
                  {{
                    run.mapePercent === null || run.mapePercent === undefined
                      ? 'chưa có'
                      : `${run.mapePercent.toFixed(1)}%`
                  }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[run.status] ?? run.status }}
                <span class="block text-xs text-muted">
                  {{ run.createdByName ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex justify-end gap-2">
                  <UButton size="sm" icon="i-lucide-eye" @click="selectRun(run)">
                    Xem
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="run.status === 'completed'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-scale"
                      :loading="busy === `refresh-${run.id}`"
                      @click="refreshActuals(run)"
                    >
                      Đối chiếu thực tế
                    </UButton>
                    <UButton
                      v-if="run.status === 'completed'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-archive"
                      :loading="busy === `archive-${run.id}`"
                      @click="archiveRun(run)"
                    >
                      Lưu trữ
                    </UButton>
                    <UButton
                      v-if="run.status === 'archived'"
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `remove-${run.id}`"
                      @click="removeRun(run)"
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
        v-if="runsTotal > runsPerPage"
        v-model:page="runsPage"
        :total="runsTotal"
        :items-per-page="runsPerPage"
      />

      <section v-if="detailLoading" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </section>
      <section
        v-else-if="selectedRun"
        class="space-y-4 rounded-lg border p-4"
      >
        <div>
          <h2 class="font-semibold">
            {{ METRIC_LABELS[selectedRun.metric] ?? selectedRun.metric }} —
            {{ METHOD_LABELS[selectedRun.method] ?? selectedRun.method }}
          </h2>
          <p class="text-sm text-muted">
            {{ selectedRun.historyMonths }} tháng lịch sử,
            {{ selectedRun.horizonMonths }} tháng dự báo từ tháng hiện tại
            <template
              v-if="
                selectedRun.rSquared !== null &&
                selectedRun.rSquared !== undefined
              "
            >
              · R² {{ selectedRun.rSquared.toFixed(2) }}
            </template>
            <template
              v-if="
                selectedRun.mapePercent !== null &&
                selectedRun.mapePercent !== undefined
              "
            >
              · MAPE {{ selectedRun.mapePercent.toFixed(1) }}%
            </template>
          </p>
          <p v-if="selectedRun.note" class="mt-1 text-sm">
            {{ selectedRun.note }}
          </p>
        </div>

        <div class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Tháng</th>
                <th class="px-4 py-3">Loại</th>
                <th class="px-4 py-3">Giá trị</th>
                <th class="px-4 py-3">Khoảng dao động</th>
                <th class="px-4 py-3">Thực tế</th>
                <th class="px-4 py-3">Biểu đồ</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="point in selectedRun.points"
                :key="point.id"
                class="border-t"
              >
                <td class="px-4 py-3">{{ formatPeriod(point.periodStart) }}</td>
                <td class="px-4 py-3">
                  {{ point.kind === 'history' ? 'Lịch sử' : 'Dự báo' }}
                </td>
                <td class="px-4 py-3 font-medium">
                  {{ formatValue(selectedRun.metric, point.value) }}
                </td>
                <td class="px-4 py-3 text-muted">
                  <template v-if="point.kind === 'forecast'">
                    {{ formatValue(selectedRun.metric, point.lowerBound) }} –
                    {{ formatValue(selectedRun.metric, point.upperBound) }}
                  </template>
                  <template v-else>—</template>
                </td>
                <td class="px-4 py-3">
                  {{ formatValue(selectedRun.metric, point.actualValue) }}
                </td>
                <td class="w-48 px-4 py-3">
                  <div class="h-2 rounded bg-muted">
                    <div
                      class="h-2 rounded"
                      :class="
                        point.kind === 'history'
                          ? 'bg-neutral-400'
                          : 'bg-primary'
                      "
                      :style="{ width: barWidth(point.value) }"
                    />
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>
    </section>
  </div>
</template>
