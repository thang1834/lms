<script setup lang="ts">
import type { ClassProfitDetail, ClassProfitReport, ClassProfitRow } from '@lms/api-client';

// Per-class management profit report (phase 9, feature 48,
// issue #61): the backend computes the month on read from
// collected tuition, paid refunds, payroll-traced teaching
// cost and the operating-cost ledger of the caller's
// center. Finance gate SUPER_ADMIN/ACADEMIC_MANAGER; the
// backend stays the authorization gate.
const api = useApi();

function currentPeriodMonth(): string {
  const parts = new Intl.DateTimeFormat('en-CA', {
    year: 'numeric',
    month: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).formatToParts(new Date());
  const year = parts.find((part) => part.type === 'year')?.value ?? '';
  const month = parts.find((part) => part.type === 'month')?.value ?? '';
  return `${year}-${month}`;
}

const periodMonth = ref(currentPeriodMonth());
const report = ref<ClassProfitReport | null>(null);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const loading = ref(true);
const loadError = ref<string | null>(null);

const detail = ref<ClassProfitDetail | null>(null);
const detailLoading = ref(false);
const detailError = ref<string | null>(null);

const STATUS_LABELS: Record<string, string> = {
  planned: 'Sắp mở',
  ongoing: 'Đang học',
  completed: 'Đã kết thúc',
  cancelled: 'Đã huỷ',
};

function formatNumber(value: number): string {
  return new Intl.NumberFormat('vi-VN').format(value);
}

function formatVnd(value: number): string {
  return `${formatNumber(value)} ₫`;
}

/** Basis points (10000 = 100%) as a Vietnamese percent label. */
function formatBasisPoints(value: number | null | undefined): string {
  if (value === null || value === undefined) return '—';
  return `${new Intl.NumberFormat('vi-VN', {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(value / 100)}%`;
}

function profitClass(value: number): string {
  return value < 0
    ? 'text-red-600 dark:text-red-400'
    : 'text-emerald-600 dark:text-emerald-400';
}

async function loadReport() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      periodMonth: periodMonth.value,
      page: String(page.value),
      perPage: String(perPage),
    });
    const result = await api.getWithMeta<ClassProfitReport>(
      `/api/v1/admin/analytics/class-profits?${params.toString()}`,
    );
    report.value = result.data;
    total.value = result.meta?.total ?? result.data.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
    report.value = null;
    total.value = 0;
  } finally {
    loading.value = false;
  }
}

async function openDetail(row: ClassProfitRow) {
  detailLoading.value = true;
  detailError.value = null;
  detail.value = null;
  try {
    detail.value = await api.get<ClassProfitDetail>(
      `/api/v1/admin/analytics/class-profits/${row.classId}?periodMonth=${periodMonth.value}`,
    );
  } catch (error) {
    detailError.value = errorMessage(error);
  } finally {
    detailLoading.value = false;
  }
}

watch(periodMonth, () => {
  page.value = 1;
  detail.value = null;
  void loadReport();
});
watch(page, loadReport);
onMounted(loadReport);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Lợi nhuận theo lớp</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Doanh thu thu trong tháng (phiếu thu học phí và đơn khoá học đã thanh toán
        chưa lập hoá đơn, trừ hoàn phí đã chi) phân bổ về các lớp của khoá mà học
        viên đang ghi danh; chi phí trực tiếp là lương giảng dạy đã truy vết theo
        buổi trên bảng lương đã duyệt/đã trả. Lợi nhuận gộp theo lớp là doanh thu
        trừ chi phí trực tiếp; lợi nhuận ròng trung tâm trừ thêm chi phí vận hành
        và thưởng KPI/phụ cấp chưa phân bổ được theo lớp.
      </p>
    </div>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tháng báo cáo">
        <UInput v-model="periodMonth" type="month" class="w-48" />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadReport">
        Làm mới
      </UButton>
    </div>

    <div v-if="loading" class="py-8 text-center text-sm text-neutral-500">
      Đang tải báo cáo lợi nhuận…
    </div>
    <div v-else-if="loadError" class="space-y-3 py-8 text-center">
      <p class="text-sm text-red-600 dark:text-red-400">{{ loadError }}</p>
      <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadReport">Thử lại</UButton>
    </div>

    <template v-else-if="report">
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Doanh thu tháng</p>
          <p class="mt-1 text-2xl font-semibold">
            {{ formatVnd(report.totals.totalRevenueVnd) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Theo lớp {{ formatVnd(report.totals.attributedRevenueVnd) }} · chưa phân bổ
            {{ formatVnd(report.totals.unattributedRevenueVnd) }} · gói luyện
            {{ formatVnd(report.totals.practicePackRevenueVnd) }}
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Chi phí giảng dạy</p>
          <p class="mt-1 text-2xl font-semibold">
            {{ formatVnd(report.totals.directCostVnd) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Giáo viên {{ formatVnd(report.totals.teacherCostVnd) }} · trợ giảng
            {{ formatVnd(report.totals.assistantCostVnd) }}
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Lợi nhuận gộp theo lớp</p>
          <p
            class="mt-1 text-2xl font-semibold"
            :class="profitClass(report.totals.grossProfitVnd)"
          >
            {{ formatVnd(report.totals.grossProfitVnd) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            {{ formatNumber(report.totals.classCount) }} lớp ·
            {{ formatNumber(report.totals.activeEnrollmentCount) }} ghi danh đang học
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Lợi nhuận ròng trung tâm</p>
          <p
            class="mt-1 text-2xl font-semibold"
            :class="profitClass(report.totals.netProfitVnd)"
          >
            {{ formatVnd(report.totals.netProfitVnd) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Biên {{ formatBasisPoints(report.totals.netMarginBasisPoints) }} · chi phí
            vận hành {{ formatVnd(report.totals.operatingCostVnd) }} · KPI/phụ cấp
            {{ formatVnd(report.totals.unallocatedPayrollAdjustmentVnd) }}
          </p>
        </UCard>
      </div>

      <UCard>
        <div class="overflow-x-auto">
          <table class="w-full text-sm">
            <thead>
              <tr class="border-b border-neutral-200 text-left dark:border-neutral-800">
                <th class="py-2 pr-3 font-medium">Lớp</th>
                <th class="py-2 pr-3 font-medium">Sĩ số</th>
                <th class="py-2 pr-3 text-right font-medium">Doanh thu</th>
                <th class="py-2 pr-3 text-right font-medium">Hoàn phí</th>
                <th class="py-2 pr-3 text-right font-medium">Chi phí dạy</th>
                <th class="py-2 pr-3 text-right font-medium">Lợi nhuận gộp</th>
                <th class="py-2 pr-3 text-right font-medium">Biên</th>
                <th class="py-2 font-medium" />
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="row in report.items"
                :key="row.classId"
                class="border-b border-neutral-100 dark:border-neutral-800/60"
              >
                <td class="py-2 pr-3">
                  <p class="font-medium">{{ row.classCode }} · {{ row.className }}</p>
                  <p class="text-neutral-500 dark:text-neutral-400">
                    {{ row.courseCode }} · {{ STATUS_LABELS[row.classStatus] ?? row.classStatus }}
                    <template v-if="row.teacherName">· {{ row.teacherName }}</template>
                  </p>
                </td>
                <td class="py-2 pr-3">
                  {{ formatNumber(row.activeEnrollmentCount) }}/{{
                    formatNumber(row.capacity)
                  }}
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ formatBasisPoints(row.fillRateBasisPoints) }})
                  </span>
                </td>
                <td class="py-2 pr-3 text-right">{{ formatVnd(row.revenueVnd) }}</td>
                <td class="py-2 pr-3 text-right">{{ formatVnd(row.refundVnd) }}</td>
                <td class="py-2 pr-3 text-right">{{ formatVnd(row.directCostVnd) }}</td>
                <td
                  class="py-2 pr-3 text-right font-medium"
                  :class="profitClass(row.grossProfitVnd)"
                >
                  {{ formatVnd(row.grossProfitVnd) }}
                </td>
                <td class="py-2 pr-3 text-right">
                  {{ formatBasisPoints(row.grossMarginBasisPoints) }}
                </td>
                <td class="py-2 text-right">
                  <UButton size="xs" variant="soft" @click="openDetail(row)">Chi tiết</UButton>
                </td>
              </tr>
              <tr v-if="report.items.length === 0">
                <td colspan="8" class="py-6 text-center text-neutral-500">
                  Trung tâm chưa có lớp nào trong tháng này.
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div v-if="total > perPage" class="mt-4 flex justify-center">
          <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
        </div>
      </UCard>

      <UCard v-if="detailLoading || detailError || detail">
        <div v-if="detailLoading" class="py-4 text-center text-sm text-neutral-500">
          Đang tải chi tiết lớp…
        </div>
        <p v-else-if="detailError" class="py-4 text-center text-sm text-red-600 dark:text-red-400">
          {{ detailError }}
        </p>
        <template v-else-if="detail">
          <h2 class="text-lg font-semibold">
            {{ detail.classProfit.classCode }} · {{ detail.classProfit.className }}
          </h2>
          <dl class="mt-3 grid gap-3 text-sm sm:grid-cols-2 lg:grid-cols-3">
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Doanh thu gộp</dt>
              <dd class="font-medium">
                {{ formatVnd(detail.classProfit.grossRevenueVnd) }}
                ({{ formatNumber(detail.revenueEventCount) }} khoản thu)
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Hoàn phí</dt>
              <dd class="font-medium">
                {{ formatVnd(detail.classProfit.refundVnd) }}
                ({{ formatNumber(detail.refundEventCount) }} khoản)
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Doanh thu/học viên đang học</dt>
              <dd class="font-medium">
                {{
                  detail.classProfit.revenuePerActiveStudentVnd === null ||
                  detail.classProfit.revenuePerActiveStudentVnd === undefined
                    ? '—'
                    : formatVnd(detail.classProfit.revenuePerActiveStudentVnd)
                }}
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Buổi học trong tháng</dt>
              <dd class="font-medium">
                {{ formatNumber(detail.classProfit.completedSessionCount) }}/
                {{ formatNumber(detail.classProfit.sessionCount) }} buổi hoàn thành
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Buổi đã tính lương</dt>
              <dd class="font-medium">
                {{ formatNumber(detail.classProfit.paidSessionCount) }} buổi ·
                {{ formatNumber(detail.classProfit.teachingMinutes) }} phút
              </dd>
            </div>
            <div>
              <dt class="text-neutral-500 dark:text-neutral-400">Lương giáo viên / trợ giảng</dt>
              <dd class="font-medium">
                {{ formatVnd(detail.classProfit.teacherCostVnd) }} /
                {{ formatVnd(detail.classProfit.assistantCostVnd) }}
              </dd>
            </div>
          </dl>
        </template>
      </UCard>
    </template>
  </div>
</template>
