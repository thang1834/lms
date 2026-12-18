<script setup lang="ts">
import type { AnalyticsKpis } from '@lms/api-client';

// Operations analytics KPI summary (phase 9, issue #13,
// FR-ANALYTICS-01): read-only executive figures computed by
// the server from the caller's center source data. Enrollment,
// class and churn figures are current state; sessions,
// attendance, revenue and teacher load cover the selected
// window. The backend stays the authorization gate
// (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).
const api = useApi();

const windowDays = ref(30);
const windowOptions = [
  { label: '7 ngày gần nhất', value: 7 },
  { label: '30 ngày gần nhất', value: 30 },
  { label: '90 ngày gần nhất', value: 90 },
  { label: '365 ngày gần nhất', value: 365 },
];

const kpis = ref<AnalyticsKpis | null>(null);
const loading = ref(false);
const loadError = ref<string | null>(null);

function formatNumber(value: number): string {
  return new Intl.NumberFormat('vi-VN').format(value);
}

function formatVnd(value: number): string {
  return `${formatNumber(value)} ₫`;
}

/** Basis points (10000 = 100%) as a Vietnamese percent label. */
function formatBasisPoints(value: number | null): string {
  if (value === null) return '—';
  return `${new Intl.NumberFormat('vi-VN', {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(value / 100)}%`;
}

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function loadKpis() {
  loading.value = true;
  loadError.value = null;
  try {
    kpis.value = await api.get<AnalyticsKpis>(
      `/api/v1/admin/analytics/kpis?windowDays=${windowDays.value}`,
    );
  } catch (error) {
    loadError.value = errorMessage(error);
    kpis.value = null;
  } finally {
    loading.value = false;
  }
}
watch(windowDays, loadKpis);
onMounted(loadKpis);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Chỉ số điều hành</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Tổng hợp vận hành của trung tâm tính trực tiếp từ dữ liệu gốc: học viên và lớp
        đang mở, chuyên cần, doanh thu đơn đã thanh toán, học viên nguy cơ bỏ học và
        tải giảng dạy. Số liệu ghi danh, lớp và nguy cơ bỏ học là trạng thái hiện tại;
        buổi học, điểm danh, doanh thu và tải giáo viên tính trong khoảng thời gian đã
        chọn.
      </p>
    </div>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Khoảng thời gian">
        <USelect v-model="windowDays" :items="windowOptions" class="w-56" />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadKpis">
        Làm mới
      </UButton>
      <p v-if="kpis" class="text-sm text-neutral-500 dark:text-neutral-400">
        Từ {{ formatDateTime(kpis.windowStartAt) }} đến
        {{ formatDateTime(kpis.generatedAt) }}
      </p>
    </div>

    <div v-if="loading" class="py-8 text-center text-sm text-neutral-500">
      Đang tải chỉ số điều hành…
    </div>
    <div v-else-if="loadError" class="space-y-3 py-8 text-center">
      <p class="text-sm text-red-600 dark:text-red-400">{{ loadError }}</p>
      <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadKpis">Thử lại</UButton>
    </div>

    <template v-else-if="kpis">
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Học viên đang học</p>
          <p class="mt-1 text-3xl font-semibold">
            {{ formatNumber(kpis.enrollments.activeStudentCount) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            {{ formatNumber(kpis.enrollments.activeEnrollmentCount) }} ghi danh đang hoạt
            động ·
            {{ formatNumber(kpis.enrollments.deferredEnrollmentCount) }} bảo lưu
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Lớp đang mở</p>
          <p class="mt-1 text-3xl font-semibold">
            {{ formatNumber(kpis.classes.openClassCount) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            {{ formatNumber(kpis.classes.ongoingClassCount) }} đang học ·
            {{ formatNumber(kpis.classes.plannedClassCount) }} sắp mở · lấp đầy
            {{ formatBasisPoints(kpis.classes.seatOccupancyBasisPoints) }} ({{
              formatNumber(kpis.classes.totalCapacity)
            }}
            chỗ)
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Tỷ lệ chuyên cần ({{ kpis.windowDays }} ngày)
          </p>
          <p class="mt-1 text-3xl font-semibold">
            {{ formatBasisPoints(kpis.attendance.attendanceRateBasisPoints) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            {{ formatNumber(kpis.attendance.presentCount) }} có mặt ·
            {{ formatNumber(kpis.attendance.lateCount) }} muộn ·
            {{ formatNumber(kpis.attendance.absentCount) }} vắng ·
            {{ formatNumber(kpis.attendance.excusedCount) }} có phép
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Doanh thu đã thanh toán ({{ kpis.windowDays }} ngày)
          </p>
          <p class="mt-1 text-3xl font-semibold">
            {{ formatVnd(kpis.revenue.paidRevenueVnd) }}
          </p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            {{ formatNumber(kpis.revenue.paidOrderCount) }} đơn · khoá học
            {{ formatVnd(kpis.revenue.courseRevenueVnd) }} · gói luyện
            {{ formatVnd(kpis.revenue.practicePackRevenueVnd) }}
          </p>
        </UCard>
      </div>

      <div class="grid gap-4 lg:grid-cols-3">
        <UCard>
          <template #header>
            <h2 class="font-semibold">Buổi học trong kỳ</h2>
          </template>
          <ul class="space-y-2 text-sm">
            <li class="flex justify-between">
              <span>Tổng buổi</span>
              <span class="font-medium">{{ formatNumber(kpis.sessions.sessionCount) }}</span>
            </li>
            <li class="flex justify-between">
              <span>Đã hoàn thành</span>
              <span class="font-medium">
                {{ formatNumber(kpis.sessions.completedSessionCount) }}
              </span>
            </li>
            <li class="flex justify-between">
              <span>Đã huỷ</span>
              <span class="font-medium">
                {{ formatNumber(kpis.sessions.cancelledSessionCount) }}
              </span>
            </li>
            <li class="flex justify-between">
              <span>Lượt điểm danh đã ghi</span>
              <span class="font-medium">
                {{ formatNumber(kpis.attendance.markedCount) }}
              </span>
            </li>
          </ul>
        </UCard>

        <UCard>
          <template #header>
            <h2 class="font-semibold">Nguy cơ bỏ học</h2>
          </template>
          <p class="text-3xl font-semibold">{{ formatNumber(kpis.churnRiskCount) }}</p>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Học viên đang trong hàng đợi chăm sóc (nghỉ 2 buổi liên tiếp gần nhất hoặc
            thiếu từ 3 bài tập quá hạn).
            <NuxtLink to="/dashboard/care" class="underline">Mở hàng đợi chăm sóc</NuxtLink>
          </p>
        </UCard>

        <UCard>
          <template #header>
            <h2 class="font-semibold">Tải giảng dạy trong kỳ</h2>
          </template>
          <ul class="space-y-2 text-sm">
            <li class="flex justify-between">
              <span>Giáo viên đang hoạt động</span>
              <span class="font-medium">
                {{ formatNumber(kpis.teachers.activeTeacherCount) }}
              </span>
            </li>
            <li class="flex justify-between">
              <span>Giáo viên có buổi dạy</span>
              <span class="font-medium">
                {{ formatNumber(kpis.teachers.teachersWithSessionsCount) }}
              </span>
            </li>
            <li class="flex justify-between">
              <span>Buổi có giáo viên phụ trách</span>
              <span class="font-medium">
                {{ formatNumber(kpis.teachers.teacherSessionCount) }}
              </span>
            </li>
            <li class="flex justify-between">
              <span>Trung bình buổi/giáo viên</span>
              <span class="font-medium">
                {{
                  kpis.teachers.averageTeacherSessionsX100 === null
                    ? '—'
                    : formatNumber(kpis.teachers.averageTeacherSessionsX100 / 100)
                }}
              </span>
            </li>
            <li class="flex justify-between">
              <span>Giáo viên nhiều buổi nhất</span>
              <span class="font-medium">
                {{ formatNumber(kpis.teachers.maxTeacherSessionCount) }} buổi
              </span>
            </li>
          </ul>
        </UCard>
      </div>
    </template>
  </div>
</template>
