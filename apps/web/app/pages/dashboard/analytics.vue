<script setup lang="ts">
import type {
  AnalyticsChurnRiskItem,
  AnalyticsKpis,
  AnalyticsTeacherMatrix,
} from '@lms/api-client';

// Operations analytics (phase 9, issue #13): the executive
// KPI summary (FR-ANALYTICS-01), the churn risk radar
// (FR-ANALYTICS-02) and the teacher performance matrix
// (FR-ANALYTICS-03), read-only figures computed by the
// server from the caller's center source data. Enrollment,
// class and churn figures are current state (the radar does
// not follow the window selector, like the care queue);
// sessions, attendance, revenue, teacher load and every
// matrix column cover the selected window. The backend
// stays the authorization gate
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
const teacherMatrix = ref<AnalyticsTeacherMatrix | null>(null);
const matrixLoading = ref(false);
const matrixError = ref<string | null>(null);
const churnItems = ref<AnalyticsChurnRiskItem[]>([]);
const churnTotal = ref(0);
const churnPage = ref(1);
const churnPerPage = 20;
const churnLoading = ref(false);
const churnError = ref<string | null>(null);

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

/** Feedback average times 100 (467) as a 4,67/5 label. */
function formatFeedbackAverage(value: number | null): string {
  if (value === null) return '—';
  return `${new Intl.NumberFormat('vi-VN', {
    minimumFractionDigits: 2,
    maximumFractionDigits: 2,
  }).format(value / 100)}/5`;
}

/** Average score basis points (4950) as a 49,5/100 label. */
function formatAverageScore(value: number | null): string {
  if (value === null) return '—';
  return `${new Intl.NumberFormat('vi-VN', {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(value / 100)}/100`;
}

/** Vietnamese label of one radar reason with its metric. */
function churnReasonLabel(item: AnalyticsChurnRiskItem, reason: string): string {
  switch (reason) {
    case 'consecutive_absences':
      return `Nghỉ ${formatNumber(item.consecutiveAbsenceCount)} buổi liên tiếp gần nhất`;
    case 'missing_assignments':
      return `Thiếu ${formatNumber(item.missingAssignmentCount)} bài tập quá hạn`;
    case 'low_attendance':
      return `Chuyên cần lũy kế ${formatBasisPoints(item.attendanceRateBasisPoints)} (${formatNumber(item.attendanceAttendedCount)}/${formatNumber(item.attendanceMarkedCount)} buổi)`;
    case 'low_average_score':
      return `Điểm trung bình ${formatAverageScore(item.averageScoreBasisPoints)} (${formatNumber(item.gradedAssignmentCount)} bài đã chấm)`;
    default:
      return reason;
  }
}

/** Turnaround hours times 100 (1234) as a 12,34 giờ label. */
function formatTurnaroundHours(value: number | null): string {
  if (value === null) return '—';
  return `${new Intl.NumberFormat('vi-VN', {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(value / 100)} giờ`;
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
async function loadTeacherMatrix() {
  matrixLoading.value = true;
  matrixError.value = null;
  try {
    teacherMatrix.value = await api.get<AnalyticsTeacherMatrix>(
      `/api/v1/admin/analytics/teachers?windowDays=${windowDays.value}`,
    );
  } catch (error) {
    matrixError.value = errorMessage(error);
    teacherMatrix.value = null;
  } finally {
    matrixLoading.value = false;
  }
}

async function loadChurnRisk() {
  churnLoading.value = true;
  churnError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(churnPage.value),
      perPage: String(churnPerPage),
    });
    const result = await api.getPage<AnalyticsChurnRiskItem>(
      `/api/v1/admin/analytics/churn-risk?${params.toString()}`,
    );
    churnItems.value = result.items;
    churnTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    churnError.value = errorMessage(error);
    churnItems.value = [];
    churnTotal.value = 0;
  } finally {
    churnLoading.value = false;
  }
}

function loadAll() {
  void loadKpis();
  void loadTeacherMatrix();
  void loadChurnRisk();
}
// The radar is current state like the care queue, so the
// window selector only reloads the windowed figures.
watch(windowDays, () => {
  void loadKpis();
  void loadTeacherMatrix();
});
watch(churnPage, loadChurnRisk);
onMounted(loadAll);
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
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadAll">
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
      <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadAll">Thử lại</UButton>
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

    <div class="space-y-3">
      <div>
        <h2 class="text-lg font-semibold tracking-tight">Radar nguy cơ bỏ học</h2>
        <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
          Trạng thái hiện tại (không theo khoảng thời gian đã chọn): học viên đang ghi
          danh bị gắn cờ khi nghỉ từ 2 buổi liên tiếp gần nhất, thiếu từ 3 bài tập quá
          hạn, chuyên cần lũy kế dưới 70% (từ 5 buổi đã điểm danh) hoặc điểm trung bình
          bài đã chấm dưới 50/100. Hai lý do đầu khớp hàng đợi chăm sóc; radar rộng hơn
          nên tổng có thể lớn hơn số nguy cơ ở thẻ KPI.
          <NuxtLink to="/dashboard/care" class="underline">
            Mở hàng đợi chăm sóc để can thiệp
          </NuxtLink>
        </p>
      </div>

      <div v-if="churnLoading" class="py-8 text-center text-sm text-neutral-500">
        Đang tải radar nguy cơ bỏ học…
      </div>
      <div v-else-if="churnError" class="space-y-3 py-8 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ churnError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadChurnRisk">
          Thử lại
        </UButton>
      </div>
      <UCard v-else :ui="{ body: 'p-0 sm:p-0' }">
        <div class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Học viên</th>
                <th class="px-4 py-3 font-medium">Mức cảnh báo</th>
                <th class="px-4 py-3 font-medium">Lý do gắn cờ</th>
                <th class="px-4 py-3 font-medium">Chăm sóc gần nhất</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="item in churnItems"
                :key="item.studentId"
                class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
              >
                <td class="px-4 py-3">
                  <p class="font-medium">{{ item.studentName }}</p>
                  <p class="text-neutral-500 dark:text-neutral-400">
                    {{ item.classes.map((cls) => cls.classCode).join(', ') }}
                  </p>
                </td>
                <td class="px-4 py-3">
                  <UBadge
                    :color="item.severity === 'CRITICAL' ? 'error' : 'warning'"
                    variant="soft"
                  >
                    {{ item.severity === 'CRITICAL' ? 'Nguy cơ cao' : 'Cần theo dõi' }}
                  </UBadge>
                </td>
                <td class="px-4 py-3">
                  <ul class="space-y-1">
                    <li v-for="reason in item.reasons" :key="reason">
                      {{ churnReasonLabel(item, reason) }}
                    </li>
                  </ul>
                </td>
                <td class="px-4 py-3">
                  <template v-if="item.lastCareLogAt">
                    {{ formatDateTime(item.lastCareLogAt) }}
                    <span
                      v-if="item.nextFollowUpAt"
                      :class="
                        item.followUpOverdue
                          ? 'text-red-600 dark:text-red-400'
                          : 'text-neutral-500 dark:text-neutral-400'
                      "
                    >
                      · hẹn lại {{ formatDateTime(item.nextFollowUpAt)
                      }}{{ item.followUpOverdue ? ' (quá hẹn)' : '' }}
                    </span>
                  </template>
                  <span v-else class="text-neutral-500 dark:text-neutral-400">
                    Chưa ghi nhận chăm sóc
                  </span>
                </td>
              </tr>
              <tr v-if="churnItems.length === 0">
                <td
                  colspan="4"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Không có học viên nào bị gắn cờ nguy cơ bỏ học.
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div
          v-if="churnTotal > churnPerPage"
          class="flex justify-end border-t border-neutral-200 px-4 py-3 dark:border-neutral-800"
        >
          <UPagination
            v-model:page="churnPage"
            :total="churnTotal"
            :items-per-page="churnPerPage"
          />
        </div>
      </UCard>
    </div>

    <div class="space-y-3">
      <div>
        <h2 class="text-lg font-semibold tracking-tight">Ma trận đánh giá giảng viên</h2>
        <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
          Xếp theo điểm hài lòng trung bình từ phản hồi của học viên trong kỳ đã chọn
          (giáo viên chưa có phản hồi xếp cuối). Đúng giờ tính trên số buổi đã check-in,
          buổi dạy chưa check-in ghi riêng; tốc độ chấm bài chỉ tính bài do chính giáo
          viên chấm; tỷ lệ đồ án đạt tính theo lớp giáo viên đang phụ trách và buổi bảo
          vệ trong kỳ.
        </p>
      </div>

      <div v-if="matrixLoading" class="py-8 text-center text-sm text-neutral-500">
        Đang tải ma trận giảng viên…
      </div>
      <div v-else-if="matrixError" class="space-y-3 py-8 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ matrixError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadTeacherMatrix">
          Thử lại
        </UButton>
      </div>
      <UCard v-else-if="teacherMatrix" :ui="{ body: 'p-0 sm:p-0' }">
        <div class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Giảng viên</th>
                <th class="px-4 py-3 font-medium">Buổi dạy</th>
                <th class="px-4 py-3 font-medium">Hài lòng</th>
                <th class="px-4 py-3 font-medium">Đúng giờ</th>
                <th class="px-4 py-3 font-medium">Chấm bài</th>
                <th class="px-4 py-3 font-medium">Chuyên cần lớp</th>
                <th class="px-4 py-3 font-medium">Đồ án đạt</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="teacher in teacherMatrix.teachers"
                :key="teacher.teacherId"
                class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
              >
                <td class="px-4 py-3 font-medium">{{ teacher.displayName }}</td>
                <td class="px-4 py-3">{{ formatNumber(teacher.sessionCount) }}</td>
                <td class="px-4 py-3">
                  {{ formatFeedbackAverage(teacher.feedbackAverageX100) }}
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ formatNumber(teacher.feedbackCount) }} phản hồi)
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ formatBasisPoints(teacher.punctualityRateBasisPoints) }}
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ formatNumber(teacher.onTimeCheckInCount) }}/{{
                      formatNumber(teacher.checkInCount)
                    }}
                    check-in<template v-if="teacher.missingCheckInCount > 0">
                      · {{ formatNumber(teacher.missingCheckInCount) }} buổi chưa
                      check-in</template
                    >)
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ formatTurnaroundHours(teacher.averageGradingTurnaroundHoursX100) }}
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ formatNumber(teacher.gradedSubmissionCount) }} bài)
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ formatBasisPoints(teacher.attendanceRateBasisPoints) }}
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ formatNumber(teacher.attendanceMarkedCount) }} lượt điểm danh)
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ formatBasisPoints(teacher.capstonePassRateBasisPoints) }}
                  <span class="text-neutral-500 dark:text-neutral-400">
                    ({{ formatNumber(teacher.capstonePassedCount) }}/{{
                      formatNumber(teacher.capstoneFinalizedCount)
                    }})
                  </span>
                </td>
              </tr>
              <tr v-if="teacherMatrix.teachers.length === 0">
                <td
                  colspan="7"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Chưa có giảng viên nào trong trung tâm.
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </UCard>
    </div>
  </div>
</template>
