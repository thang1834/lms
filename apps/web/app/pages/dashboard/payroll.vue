<script setup lang="ts">
import type {
  PayrollLine,
  PayrollRun,
  PayrollRunDetail,
  PayrollStatus,
  PrintablePayslip,
  SalaryGrade,
  SalaryGradeAssignment,
  SalaryGradeRequest,
} from '@lms/api-client';

// Teacher salary grades and monthly payroll (phase 8,
// issue #12, FR-PAYROLL-01/02): managers configure grades,
// assign one grade per teacher/TA and generate the monthly
// run from the timesheet; approval and payment are
// four-eyes (never the person who generated the run).
// Teachers/TAs see their own grade and, once a run is
// approved or paid, their own payslip with per-session
// traceability. The printable payslip is HTML to print or
// save as PDF; binary PDF is the later FR-PDF-01 engine.
// The backend re-checks scope on every request.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

const STATUS_LABELS: Record<PayrollStatus, string> = {
  draft: 'Bản nháp',
  approved: 'Đã duyệt',
  paid: 'Đã chi trả',
};
const STATUS_COLORS: Record<PayrollStatus, 'neutral' | 'success' | 'info'> = {
  draft: 'neutral',
  approved: 'info',
  paid: 'success',
};
const SKIPPED_LABELS: Record<string, string> = {
  missing_salary_grade: 'chưa được gán bậc lương đang bật',
  incomplete_check_out: 'có buổi chưa check-out',
};

function formatVnd(amount: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(amount)} đ`;
}

function formatDateTime(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

const actionLoading = ref(false);

// --- Salary grades ---------------------------------------------------------
const grades = ref<SalaryGrade[]>([]);
const editingGrade = ref<SalaryGrade | null>(null);
const gradeForm = reactive({
  code: '',
  name: '',
  baseHourlyRateVnd: 300000,
  overtimeMultiplierPercent: 150,
  kpiBonusPercent: 5,
  latePenaltyPerMinuteVnd: 2000,
  isActive: true,
});

async function loadGrades() {
  try {
    const result = await api.getPage<SalaryGrade>(
      '/api/v1/salary-grades?page=1&perPage=100',
    );
    grades.value = result.items;
  } catch (error) {
    notifyError(error);
    grades.value = [];
  }
}

function resetGradeForm() {
  editingGrade.value = null;
  gradeForm.code = '';
  gradeForm.name = '';
  gradeForm.baseHourlyRateVnd = 300000;
  gradeForm.overtimeMultiplierPercent = 150;
  gradeForm.kpiBonusPercent = 5;
  gradeForm.latePenaltyPerMinuteVnd = 2000;
  gradeForm.isActive = true;
}

function startEditGrade(grade: SalaryGrade) {
  editingGrade.value = grade;
  gradeForm.code = grade.code;
  gradeForm.name = grade.name;
  gradeForm.baseHourlyRateVnd = grade.baseHourlyRateVnd;
  gradeForm.overtimeMultiplierPercent = grade.overtimeMultiplierBp / 100;
  gradeForm.kpiBonusPercent = grade.kpiBonusRateBp / 100;
  gradeForm.latePenaltyPerMinuteVnd = grade.latePenaltyPerMinuteVnd;
  gradeForm.isActive = grade.isActive;
}

async function saveGrade() {
  actionLoading.value = true;
  try {
    const body: SalaryGradeRequest = {
      code: editingGrade.value ? undefined : gradeForm.code.trim(),
      name: gradeForm.name.trim(),
      baseHourlyRateVnd: Math.round(Number(gradeForm.baseHourlyRateVnd)),
      overtimeMultiplierBp: Math.round(
        Number(gradeForm.overtimeMultiplierPercent) * 100,
      ),
      kpiBonusRateBp: Math.round(Number(gradeForm.kpiBonusPercent) * 100),
      latePenaltyPerMinuteVnd: Math.round(
        Number(gradeForm.latePenaltyPerMinuteVnd),
      ),
      isActive: gradeForm.isActive,
    };
    if (editingGrade.value) {
      await api.put<SalaryGrade>(
        `/api/v1/salary-grades/${editingGrade.value.id}`,
        body,
      );
      toast.add({ title: 'Đã lưu bậc lương.', color: 'success' });
    } else {
      await api.post<SalaryGrade>('/api/v1/salary-grades', body);
      toast.add({ title: 'Đã tạo bậc lương.', color: 'success' });
    }
    resetGradeForm();
    await Promise.all([loadGrades(), loadAssignments()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function deleteGrade(grade: SalaryGrade) {
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/salary-grades/${grade.id}`);
    toast.add({ title: `Đã xoá bậc lương ${grade.code}.`, color: 'success' });
    if (editingGrade.value?.id === grade.id) resetGradeForm();
    await loadGrades();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Grade assignments -------------------------------------------------------
const assignments = ref<SalaryGradeAssignment[]>([]);
const assignmentSearch = ref('');
const pendingGradeByStaff = reactive<Record<string, string>>({});

const activeGradeOptions = computed(() =>
  grades.value
    .filter((grade) => grade.isActive)
    .map((grade) => ({
      label: `${grade.code} — ${grade.name} (${formatVnd(grade.baseHourlyRateVnd)}/giờ)`,
      value: grade.id,
    })),
);

async function loadAssignments() {
  try {
    const params = new URLSearchParams({ page: '1', perPage: '100' });
    if (assignmentSearch.value.trim()) {
      params.set('q', assignmentSearch.value.trim());
    }
    const result = await api.getPage<SalaryGradeAssignment>(
      `/api/v1/salary-grades/assignments?${params.toString()}`,
    );
    assignments.value = result.items;
    for (const assignment of result.items) {
      pendingGradeByStaff[assignment.staffUserId] =
        assignment.salaryGradeId ?? '';
    }
  } catch (error) {
    notifyError(error);
    assignments.value = [];
  }
}

async function assignGrade(assignment: SalaryGradeAssignment) {
  const salaryGradeId = pendingGradeByStaff[assignment.staffUserId];
  if (!salaryGradeId) return;
  actionLoading.value = true;
  try {
    await api.put<SalaryGradeAssignment>(
      `/api/v1/salary-grades/assignments/${assignment.staffUserId}`,
      { salaryGradeId },
    );
    toast.add({
      title: `Đã gán bậc lương cho ${assignment.staffName}.`,
      color: 'success',
    });
    await Promise.all([loadAssignments(), loadGrades()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Payroll runs (managers) -------------------------------------------------
const runs = ref<PayrollRun[]>([]);
const runStatusFilter = ref('');
const detail = ref<PayrollRunDetail | null>(null);
const expandedLineId = ref<string | null>(null);
const allowanceDraft = reactive<Record<string, { amount: number; note: string }>>(
  {},
);

const nowVn = new Date(
  new Date().toLocaleString('en-US', { timeZone: 'Asia/Ho_Chi_Minh' }),
);
const generateForm = reactive({
  periodYear: nowVn.getFullYear(),
  periodMonth: nowVn.getMonth() + 1,
});

async function loadRuns() {
  if (!isManager.value) return;
  try {
    const params = new URLSearchParams({ page: '1', perPage: '20' });
    if (runStatusFilter.value) params.set('status', runStatusFilter.value);
    const result = await api.getPage<PayrollRun>(
      `/api/v1/payrolls?${params.toString()}`,
    );
    runs.value = result.items;
  } catch (error) {
    notifyError(error);
    runs.value = [];
  }
}
watch(runStatusFilter, loadRuns);

function applyDetail(next: PayrollRunDetail) {
  detail.value = next;
  for (const line of next.lines) {
    allowanceDraft[line.id] = {
      amount: line.allowanceVnd,
      note: line.allowanceNote ?? '',
    };
  }
}

async function openRun(runId: string) {
  try {
    applyDetail(await api.get<PayrollRunDetail>(`/api/v1/payrolls/${runId}`));
    expandedLineId.value = null;
  } catch (error) {
    notifyError(error);
  }
}

async function generateRun() {
  actionLoading.value = true;
  try {
    const created = await api.post<PayrollRunDetail>(
      '/api/v1/payrolls/generate',
      {
        periodYear: Math.round(Number(generateForm.periodYear)),
        periodMonth: Math.round(Number(generateForm.periodMonth)),
      },
    );
    applyDetail(created);
    toast.add({
      title: `Đã tổng hợp bảng lương ${created.run.periodMonth}/${created.run.periodYear}: ${created.run.teacherCount} giáo viên, thực lĩnh ${formatVnd(created.run.totalNetVnd)}.`,
      color: 'success',
    });
    await loadRuns();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

function draftFor(line: PayrollLine): { amount: number; note: string } {
  const existing = allowanceDraft[line.id];
  if (existing) return existing;
  const created = {
    amount: line.allowanceVnd,
    note: line.allowanceNote ?? '',
  };
  allowanceDraft[line.id] = created;
  return created;
}

async function saveAllowance(line: PayrollLine) {
  if (!detail.value) return;
  const draft = allowanceDraft[line.id];
  if (!draft) return;
  actionLoading.value = true;
  try {
    applyDetail(
      await api.put<PayrollRunDetail>(
        `/api/v1/payrolls/${detail.value.run.id}/lines/${line.id}/allowance`,
        {
          allowanceVnd: Math.round(Number(draft.amount)),
          allowanceNote: draft.note.trim() || null,
        },
      ),
    );
    toast.add({
      title: `Đã cập nhật phụ cấp cho ${line.staffName}.`,
      color: 'success',
    });
    await loadRuns();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function transitionRun(action: 'approve' | 'pay') {
  if (!detail.value) return;
  actionLoading.value = true;
  try {
    const run = await api.post<PayrollRun>(
      `/api/v1/payrolls/${detail.value.run.id}/${action}`,
      {},
    );
    detail.value = { ...detail.value, run };
    toast.add({
      title:
        action === 'approve'
          ? 'Đã duyệt bảng lương; giáo viên xem được phiếu lương của mình.'
          : 'Đã ghi nhận chi trả bảng lương.',
      color: 'success',
    });
    await loadRuns();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function deleteRun(run: PayrollRun) {
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/payrolls/${run.id}`);
    toast.add({
      title: `Đã xoá bản nháp bảng lương ${run.periodMonth}/${run.periodYear}; tổng hợp lại được.`,
      color: 'success',
    });
    if (detail.value?.run.id === run.id) detail.value = null;
    await loadRuns();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Own payslips (teacher/TA) ----------------------------------------------
const myPayslips = ref<PayrollLine[]>([]);

async function loadMyPayslips() {
  if (isManager.value) return;
  try {
    const result = await api.getPage<PayrollLine>(
      '/api/v1/payrolls/my-payslips?page=1&perPage=20',
    );
    myPayslips.value = result.items;
  } catch (error) {
    notifyError(error);
    myPayslips.value = [];
  }
}

async function printPayslip(runId: string, staffUserId: string) {
  try {
    const printable = await api.get<PrintablePayslip>(
      `/api/v1/payrolls/${runId}/payslip/${staffUserId}/print`,
    );
    const blob = new Blob([printable.htmlContent], { type: 'text/html' });
    const url = URL.createObjectURL(blob);
    window.open(url, '_blank');
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  } catch (error) {
    notifyError(error);
  }
}

onMounted(() => {
  loadGrades();
  loadAssignments();
  loadRuns();
  loadMyPayslips();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Bảng lương giáo viên</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Bậc lương theo đơn giá giờ dạy, hệ số ca tối/cuối tuần, thưởng KPI khi
        đánh giá học viên trung bình từ 4,5 sao và phạt đi muộn theo phút.
        Bảng lương tháng tổng hợp tự động từ chấm công ca dạy (kể cả buổi dạy
        thay), từng buổi truy vết được về bản ghi chấm công. Người tổng hợp
        không tự duyệt hoặc tự chi trả; giáo viên chỉ xem phiếu lương của mình
        sau khi bảng lương được duyệt. Phiếu lương in là HTML để in/lưu PDF;
        PDF nhị phân có dấu mộc điện tử sẽ bổ sung ở FR-PDF-01.
      </p>
    </div>

    <UCard v-if="isManager">
      <template #header>
        <h2 class="font-semibold">
          {{ editingGrade ? `Sửa bậc ${editingGrade.code}` : 'Tạo bậc lương' }}
        </h2>
      </template>
      <div class="grid gap-4 md:grid-cols-3">
        <UFormField label="Mã bậc" required>
          <UInput
            v-model="gradeForm.code"
            class="w-full uppercase"
            maxlength="50"
            placeholder="Ví dụ: GRADE_STANDARD"
            :disabled="!!editingGrade"
          />
        </UFormField>
        <UFormField label="Tên bậc" required>
          <UInput
            v-model="gradeForm.name"
            class="w-full"
            maxlength="160"
            placeholder="Ví dụ: Giảng viên chuẩn"
          />
        </UFormField>
        <UFormField label="Đơn giá giờ dạy (VNĐ)" required>
          <UInput
            v-model="gradeForm.baseHourlyRateVnd"
            type="number"
            min="1"
            step="1000"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Hệ số ca tối/cuối tuần (%)" required>
          <UInput
            v-model="gradeForm.overtimeMultiplierPercent"
            type="number"
            min="100"
            max="300"
            step="5"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Thưởng KPI (% lương buổi dạy)" required>
          <UInput
            v-model="gradeForm.kpiBonusPercent"
            type="number"
            min="0"
            max="100"
            step="1"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Phạt đi muộn (VNĐ/phút)" required>
          <UInput
            v-model="gradeForm.latePenaltyPerMinuteVnd"
            type="number"
            min="0"
            step="500"
            class="w-full"
          />
        </UFormField>
      </div>
      <div class="mt-4 flex flex-wrap items-center gap-3">
        <USwitch v-model="gradeForm.isActive" label="Đang bật" />
        <UButton
          icon="i-lucide-save"
          :loading="actionLoading"
          :disabled="
            !gradeForm.name.trim() ||
            Number(gradeForm.baseHourlyRateVnd) <= 0 ||
            (!editingGrade && !gradeForm.code.trim())
          "
          @click="saveGrade"
        >
          {{ editingGrade ? 'Lưu bậc lương' : 'Tạo bậc lương' }}
        </UButton>
        <UButton v-if="editingGrade" variant="soft" @click="resetGradeForm">
          Huỷ sửa
        </UButton>
      </div>
      <ul
        v-if="grades.length > 0"
        class="mt-6 divide-y divide-neutral-200 dark:divide-neutral-800"
      >
        <li
          v-for="grade in grades"
          :key="grade.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              {{ grade.name }}
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                · {{ formatVnd(grade.baseHourlyRateVnd) }}/giờ · ca tối/cuối
                tuần {{ grade.overtimeMultiplierBp / 100 }}% · KPI
                {{ grade.kpiBonusRateBp / 100 }}% · phạt muộn
                {{ formatVnd(grade.latePenaltyPerMinuteVnd) }}/phút ·
                {{ grade.assignedStaffCount }} giáo viên
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              <span class="font-mono">{{ grade.code }}</span>
            </p>
          </div>
          <UBadge :color="grade.isActive ? 'success' : 'neutral'" variant="soft">
            {{ grade.isActive ? 'Đang bật' : 'Đã tắt' }}
          </UBadge>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-pencil"
            @click="startEditGrade(grade)"
          >
            Sửa
          </UButton>
          <UButton
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-trash-2"
            :loading="actionLoading"
            @click="deleteGrade(grade)"
          >
            Xoá
          </UButton>
        </li>
      </ul>
      <p v-else class="mt-6 text-sm text-neutral-500 dark:text-neutral-400">
        Chưa có bậc lương nào. Tạo bậc đầu tiên (ví dụ GRADE_STANDARD) rồi gán
        cho giáo viên ở mục dưới.
      </p>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">
          {{ isManager ? 'Gán bậc lương cho giáo viên' : 'Bậc lương của tôi' }}
        </h2>
      </template>
      <div v-if="isManager" class="mb-4 flex flex-wrap items-end gap-3">
        <UFormField label="Tìm giáo viên" class="min-w-64 flex-1">
          <UInput
            v-model="assignmentSearch"
            class="w-full"
            placeholder="Tên hoặc email"
            @keyup.enter="loadAssignments"
          />
        </UFormField>
        <UButton variant="soft" icon="i-lucide-search" @click="loadAssignments">
          Tìm
        </UButton>
      </div>
      <ul
        v-if="assignments.length > 0"
        class="divide-y divide-neutral-200 dark:divide-neutral-800"
      >
        <li
          v-for="assignment in assignments"
          :key="assignment.staffUserId"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              {{ assignment.staffName }}
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                · {{ assignment.staffRoles.join(', ') }}
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              <template v-if="assignment.gradeCode">
                {{ assignment.gradeCode }} — {{ assignment.gradeName }} ·
                {{ formatVnd(assignment.baseHourlyRateVnd ?? 0) }}/giờ
              </template>
              <template v-else>Chưa được gán bậc lương</template>
            </p>
          </div>
          <template v-if="isManager">
            <USelect
              v-model="pendingGradeByStaff[assignment.staffUserId]"
              :items="activeGradeOptions"
              placeholder="Chọn bậc lương"
              class="min-w-64"
            />
            <UButton
              size="sm"
              variant="soft"
              icon="i-lucide-check"
              :loading="actionLoading"
              :disabled="
                !pendingGradeByStaff[assignment.staffUserId] ||
                pendingGradeByStaff[assignment.staffUserId] ===
                  assignment.salaryGradeId
              "
              @click="assignGrade(assignment)"
            >
              Gán bậc
            </UButton>
          </template>
        </li>
      </ul>
      <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
        {{
          isManager
            ? 'Không có giáo viên/trợ giảng nào khớp tìm kiếm.'
            : 'Tài khoản của bạn chưa có bậc lương; liên hệ quản lý đào tạo.'
        }}
      </p>
    </UCard>

    <UCard v-if="isManager">
      <template #header>
        <h2 class="font-semibold">Tổng hợp bảng lương tháng</h2>
      </template>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tháng" required>
          <UInput
            v-model="generateForm.periodMonth"
            type="number"
            min="1"
            max="12"
            class="w-28"
          />
        </UFormField>
        <UFormField label="Năm" required>
          <UInput
            v-model="generateForm.periodYear"
            type="number"
            min="2000"
            max="2100"
            class="w-32"
          />
        </UFormField>
        <UButton
          icon="i-lucide-calculator"
          :loading="actionLoading"
          @click="generateRun"
        >
          Tổng hợp bảng lương
        </UButton>
        <UFormField label="Lọc trạng thái">
          <USelect
            v-model="runStatusFilter"
            :items="[
              { label: 'Mọi trạng thái', value: '' },
              ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
      </div>
      <ul
        v-if="runs.length > 0"
        class="mt-6 divide-y divide-neutral-200 dark:divide-neutral-800"
      >
        <li
          v-for="run in runs"
          :key="run.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="font-medium">
              Tháng {{ run.periodMonth }}/{{ run.periodYear }}
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                · {{ run.teacherCount }} giáo viên · {{ run.sessionCount }} buổi
                · thực lĩnh {{ formatVnd(run.totalNetVnd) }}
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Tổng hợp bởi {{ run.generatedByName }} ·
              {{ formatDateTime(run.generatedAt) }}
              <template v-if="run.approvedByName">
                · duyệt bởi {{ run.approvedByName }}
              </template>
              <template v-if="run.paidByName">
                · chi trả bởi {{ run.paidByName }}
              </template>
            </p>
          </div>
          <UBadge :color="STATUS_COLORS[run.status]" variant="soft">
            {{ STATUS_LABELS[run.status] }}
          </UBadge>
          <UButton size="sm" variant="soft" icon="i-lucide-eye" @click="openRun(run.id)">
            Xem chi tiết
          </UButton>
          <UButton
            v-if="run.status === 'draft'"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-trash-2"
            :loading="actionLoading"
            @click="deleteRun(run)"
          >
            Xoá nháp
          </UButton>
        </li>
      </ul>
      <p v-else class="mt-6 text-sm text-neutral-500 dark:text-neutral-400">
        Chưa có bảng lương nào. Chọn tháng rồi bấm “Tổng hợp bảng lương”.
      </p>
    </UCard>

    <UCard v-if="detail">
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">
            Bảng lương tháng {{ detail.run.periodMonth }}/{{
              detail.run.periodYear
            }}
          </h2>
          <UBadge :color="STATUS_COLORS[detail.run.status]" variant="soft">
            {{ STATUS_LABELS[detail.run.status] }}
          </UBadge>
          <span class="text-sm text-neutral-500 dark:text-neutral-400">
            Tổng thực lĩnh {{ formatVnd(detail.run.totalNetVnd) }} ·
            {{ detail.run.teacherCount }} giáo viên ·
            {{ detail.run.sessionCount }} buổi
          </span>
        </div>
      </template>

      <div
        v-if="detail.run.skippedStaff.length > 0"
        class="mb-4 rounded-lg bg-amber-50 p-3 text-sm text-amber-800 dark:bg-amber-950 dark:text-amber-200"
      >
        <p class="font-medium">Chưa tính vào bảng lương:</p>
        <ul class="mt-1 list-inside list-disc">
          <li
            v-for="skipped in detail.run.skippedStaff"
            :key="`${skipped.staffUserId}-${skipped.reason}`"
          >
            {{ skipped.staffName }}: {{ skipped.sessionCount }} buổi
            {{ SKIPPED_LABELS[skipped.reason] ?? skipped.reason }}
          </li>
        </ul>
        <p v-if="detail.run.status === 'draft'" class="mt-1">
          Gán bậc lương/bổ sung check-out xong, xoá bản nháp rồi tổng hợp lại.
        </p>
      </div>

      <div v-if="isManager" class="mb-4 flex flex-wrap gap-3">
        <UButton
          v-if="detail.run.status === 'draft'"
          icon="i-lucide-badge-check"
          :loading="actionLoading"
          @click="transitionRun('approve')"
        >
          Duyệt bảng lương
        </UButton>
        <UButton
          v-if="detail.run.status === 'approved'"
          icon="i-lucide-banknote"
          :loading="actionLoading"
          @click="transitionRun('pay')"
        >
          Ghi nhận đã chi trả
        </UButton>
        <p
          v-if="detail.run.status === 'draft'"
          class="text-sm text-neutral-500 dark:text-neutral-400"
        >
          Người duyệt phải khác người tổng hợp ({{ detail.run.generatedByName }}).
        </p>
      </div>

      <ul class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li v-for="line in detail.lines" :key="line.id" class="py-4">
          <div class="flex flex-wrap items-center gap-3">
            <div class="min-w-0 flex-1">
              <p class="font-medium">
                {{ line.staffName }}
                <span class="text-sm text-neutral-500 dark:text-neutral-400">
                  · {{ line.gradeCode }} · {{ line.sessionCount }} buổi ·
                  {{ line.totalMinutes }} phút (ca tối/cuối tuần
                  {{ line.overtimeMinutes }} phút) · muộn
                  {{ line.lateMinutes }} phút
                  <template v-if="line.feedbackAverageX100 !== null">
                    · đánh giá {{ (line.feedbackAverageX100 / 100).toFixed(2) }}
                    sao ({{ line.feedbackCount }} lượt)
                  </template>
                </span>
              </p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                Lương buổi {{ formatVnd(line.baseAmountVnd) }} + KPI
                {{ formatVnd(line.kpiBonusVnd) }} − phạt muộn
                {{ formatVnd(line.latePenaltyVnd) }} + phụ cấp
                {{ formatVnd(line.allowanceVnd) }}
                <template v-if="line.allowanceNote">
                  ({{ line.allowanceNote }})
                </template>
                = <strong>{{ formatVnd(line.netAmountVnd) }}</strong>
              </p>
            </div>
            <UButton
              size="sm"
              variant="soft"
              :icon="
                expandedLineId === line.id
                  ? 'i-lucide-chevron-up'
                  : 'i-lucide-chevron-down'
              "
              @click="
                expandedLineId = expandedLineId === line.id ? null : line.id
              "
            >
              Từng buổi
            </UButton>
            <UButton
              size="sm"
              variant="soft"
              icon="i-lucide-printer"
              @click="printPayslip(detail.run.id, line.staffUserId)"
            >
              In phiếu lương
            </UButton>
          </div>

          <div
            v-if="isManager && detail.run.status === 'draft'"
            class="mt-3 flex flex-wrap items-end gap-3"
          >
            <UFormField label="Phụ cấp (VNĐ)">
              <UInput
                v-model="draftFor(line).amount"
                type="number"
                min="0"
                step="1000"
                class="w-44"
              />
            </UFormField>
            <UFormField label="Ghi chú phụ cấp" class="min-w-56 flex-1">
              <UInput
                v-model="draftFor(line).note"
                class="w-full"
                maxlength="500"
                placeholder="Ví dụ: phụ cấp chủ nhiệm lớp"
              />
            </UFormField>
            <UButton
              size="sm"
              variant="soft"
              icon="i-lucide-save"
              :loading="actionLoading"
              @click="saveAllowance(line)"
            >
              Lưu phụ cấp
            </UButton>
          </div>

          <div v-if="expandedLineId === line.id" class="mt-3 overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead>
                <tr class="border-b border-neutral-200 dark:border-neutral-800">
                  <th class="py-2 pr-3 font-medium">Buổi học</th>
                  <th class="py-2 pr-3 font-medium">Lớp</th>
                  <th class="py-2 pr-3 font-medium">Vai trò</th>
                  <th class="py-2 pr-3 text-right font-medium">Phút dạy</th>
                  <th class="py-2 pr-3 text-right font-medium">Phút muộn</th>
                  <th class="py-2 pr-3 text-right font-medium">Tiền buổi</th>
                  <th class="py-2 text-right font-medium">Phạt muộn</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="session in line.sessions"
                  :key="session.id"
                  class="border-b border-neutral-100 dark:border-neutral-900"
                >
                  <td class="py-2 pr-3">
                    {{ formatDateTime(session.sessionStartsAt) }}
                    <UBadge
                      v-if="session.isOvertime"
                      color="warning"
                      variant="soft"
                      size="sm"
                    >
                      Ca tối/cuối tuần
                    </UBadge>
                  </td>
                  <td class="py-2 pr-3">
                    {{ session.classCode }} — {{ session.className }}
                  </td>
                  <td class="py-2 pr-3">
                    {{
                      session.isSubstitute
                        ? 'Dạy thay'
                        : session.staffRole === 'assistant'
                          ? 'Trợ giảng'
                          : 'Giảng dạy'
                    }}
                  </td>
                  <td class="py-2 pr-3 text-right">{{ session.actualMinutes }}</td>
                  <td class="py-2 pr-3 text-right">{{ session.lateMinutes }}</td>
                  <td class="py-2 pr-3 text-right">
                    {{ formatVnd(session.amountVnd) }}
                  </td>
                  <td class="py-2 text-right">
                    {{ formatVnd(session.latePenaltyVnd) }}
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </li>
      </ul>
      <p
        v-if="detail.lines.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Tháng này chưa có buổi dạy nào đủ điều kiện tính lương.
      </p>
    </UCard>

    <UCard v-if="!isManager">
      <template #header>
        <h2 class="font-semibold">Phiếu lương của tôi</h2>
      </template>
      <ul
        v-if="myPayslips.length > 0"
        class="divide-y divide-neutral-200 dark:divide-neutral-800"
      >
        <li
          v-for="line in myPayslips"
          :key="line.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="font-medium">
              Tháng {{ line.periodMonth }}/{{ line.periodYear }}
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                · {{ line.sessionCount }} buổi · {{ line.totalMinutes }} phút ·
                thực lĩnh {{ formatVnd(line.netAmountVnd) }}
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Lương buổi {{ formatVnd(line.baseAmountVnd) }} + KPI
              {{ formatVnd(line.kpiBonusVnd) }} − phạt muộn
              {{ formatVnd(line.latePenaltyVnd) }} + phụ cấp
              {{ formatVnd(line.allowanceVnd) }}
            </p>
          </div>
          <UBadge :color="STATUS_COLORS[line.runStatus]" variant="soft">
            {{ STATUS_LABELS[line.runStatus] }}
          </UBadge>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-eye"
            @click="openRun(line.runId)"
          >
            Chi tiết từng buổi
          </UButton>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-printer"
            @click="printPayslip(line.runId, line.staffUserId)"
          >
            In phiếu lương
          </UButton>
        </li>
      </ul>
      <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
        Chưa có phiếu lương nào được duyệt. Phiếu lương xuất hiện tại đây sau
        khi quản lý duyệt bảng lương tháng.
      </p>
    </UCard>
  </div>
</template>
