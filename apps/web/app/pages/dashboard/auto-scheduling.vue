<script setup lang="ts">
import type {
  AutoSchedulingSummary,
  ScheduleConflict,
  ScheduleDemand,
  SchedulePlacement,
  SchedulePlan,
} from '@lms/api-client';

// Automatic schedule planning (feature 64):
// managers state a week plan and its demands,
// run the deterministic solver, then approve
// and apply the result. Applying only stamps
// the registry in this slice -- it never writes
// real class sessions. The backend stays the
// gate (permissions, lifecycles, solver rules).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const PLAN_STATUS_LABELS: Record<string, string> = {
  draft: 'Bản nháp',
  solved: 'Đã giải',
  approved: 'Đã duyệt',
  applied: 'Đã áp dụng (sổ)',
  archived: 'Đã lưu trữ',
};
const CONFLICT_LABELS: Record<string, string> = {
  no_room_capacity: 'Không phòng nào đủ sức chứa',
  no_room_type: 'Không có phòng đúng loại yêu cầu',
  no_slot_available: 'Không còn khung giờ trống phù hợp',
};
const WEEKDAY_LABELS: Record<number, string> = {
  1: 'Thứ 2',
  2: 'Thứ 3',
  3: 'Thứ 4',
  4: 'Thứ 5',
  5: 'Thứ 6',
  6: 'Thứ 7',
  7: 'Chủ nhật',
};

const summary = ref<AutoSchedulingSummary | null>(null);
const busy = ref<string | null>(null);
const selectedPlanId = ref('');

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

const plans = useTable<SchedulePlan>();
const demands = useTable<ScheduleDemand>();
const placements = useTable<SchedulePlacement>();
const conflicts = useTable<ScheduleConflict>();

const planName = ref('');
const planWeekStart = ref('');
const planWorkingDays = ref('1,2,3,4,5,6');

const demandClass = ref('');
const demandTeacher = ref('');
const demandSessions = ref(2);
const demandDuration = ref(90);
const demandGroupSize = ref(20);
const demandPreferredDays = ref('');
const demandPriority = ref(3);

function formatMinute(minute: number): string {
  const hours = Math.floor(minute / 60);
  const rest = minute % 60;
  return `${String(hours).padStart(2, '0')}:${String(rest).padStart(2, '0')}`;
}

function formatQuality(plan: SchedulePlan): string {
  if (plan.qualityScoreBp == null) return '—';
  return `${(plan.qualityScoreBp / 100).toFixed(1)}%`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<AutoSchedulingSummary>(
      '/api/v1/auto-scheduling/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadTable<T>(
  table: ReturnType<typeof useTable<T>>,
  path: string,
  withStatus = false,
) {
  table.loading.value = true;
  table.error.value = null;
  const params = new URLSearchParams({
    page: String(table.page.value),
    perPage: String(table.perPage.value),
  });
  if (withStatus && table.status.value !== 'all') {
    params.set('status', table.status.value);
  }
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

const loadPlans = () =>
  loadTable(plans, '/api/v1/auto-scheduling/plans', true);

async function loadPlanChildren() {
  if (!selectedPlanId.value) {
    demands.items.value = [];
    placements.items.value = [];
    conflicts.items.value = [];
    demands.loading.value = false;
    placements.loading.value = false;
    conflicts.loading.value = false;
    return;
  }
  await Promise.all([
    loadTable(
      demands,
      `/api/v1/auto-scheduling/plans/${selectedPlanId.value}/demands`,
    ),
    loadTable(
      placements,
      `/api/v1/auto-scheduling/plans/${selectedPlanId.value}/placements`,
    ),
    loadTable(
      conflicts,
      `/api/v1/auto-scheduling/plans/${selectedPlanId.value}/conflicts`,
    ),
  ]);
}

async function reloadAll() {
  await Promise.all([loadSummary(), loadPlans()]);
  if (
    !selectedPlanId.value ||
    !plans.items.value.some((plan) => plan.id === selectedPlanId.value)
  ) {
    selectedPlanId.value = plans.items.value[0]?.id ?? '';
  }
  await loadPlanChildren();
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

const createPlan = () =>
  run(
    'create-plan',
    async () => {
      const plan = await api.post<SchedulePlan>(
        '/api/v1/auto-scheduling/plans',
        {
          name: planName.value.trim(),
          weekStart: planWeekStart.value.trim(),
          workingDays: planWorkingDays.value.trim() || undefined,
        },
      );
      selectedPlanId.value = plan.id;
      planName.value = '';
    },
    'Đã tạo phương án xếp lịch (bản nháp). Thêm nhu cầu lớp học rồi bấm Giải.',
  );

const planAction = (plan: SchedulePlan, action: string) =>
  run(
    `${action}-plan-${plan.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<SchedulePlan>(
          `/api/v1/auto-scheduling/plans/${plan.id}`,
        );
        if (selectedPlanId.value === plan.id) selectedPlanId.value = '';
      } else {
        await api.post<SchedulePlan>(
          `/api/v1/auto-scheduling/plans/${plan.id}/${action}`,
          {},
        );
        selectedPlanId.value = plan.id;
      }
    },
    action === 'solve'
      ? 'Đã giải phương án. Xem buổi đã xếp và xung đột bên dưới.'
      : 'Đã cập nhật phương án xếp lịch.',
  );

const createDemand = () =>
  run(
    'create-demand',
    async () => {
      await api.post<ScheduleDemand>(
        `/api/v1/auto-scheduling/plans/${selectedPlanId.value}/demands`,
        {
          classLabel: demandClass.value.trim(),
          teacherLabel: demandTeacher.value.trim(),
          sessionsPerWeek: demandSessions.value,
          durationMinutes: demandDuration.value,
          groupSize: demandGroupSize.value,
          preferredDays: demandPreferredDays.value.trim() || undefined,
          priority: demandPriority.value,
        },
      );
      demandClass.value = '';
    },
    'Đã thêm nhu cầu. Bấm Giải trên phương án để xếp lịch.',
  );

const deleteDemand = (demand: ScheduleDemand) =>
  run(
    `delete-demand-${demand.id}`,
    async () => {
      await api.delete(`/api/v1/auto-scheduling/demands/${demand.id}`);
    },
    'Đã xoá nhu cầu xếp lịch.',
  );

watch([plans.page, plans.perPage, plans.status], loadPlans);
watch([demands.page, demands.perPage], loadPlanChildren);
watch([placements.page, placements.perPage], loadPlanChildren);
watch([conflicts.page, conflicts.perPage], loadPlanChildren);
watch(selectedPlanId, loadPlanChildren);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Xếp lịch tự động</h1>
      <p class="text-sm text-muted">
        Tạo phương án theo tuần, khai nhu cầu từng lớp (giáo viên, số buổi,
        thời lượng, sĩ số, ngày ưu tiên), rồi bộ giải tự xếp vào phòng đang
        hoạt động của trung tâm, tránh trùng giáo viên/lớp/phòng và giờ bận
        giáo viên đã khai. Kết quả kèm điểm chất lượng và danh sách buổi
        chưa xếp được. Áp dụng phương án hiện chỉ đóng dấu sổ đăng ký —
        chưa ghi đè lịch học thật.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phương án đã duyệt/áp dụng · Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.plansApproved + summary.plansApplied }} /
          {{ summary.plansTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.plansDraft }} · đã giải {{ summary.plansSolved }} ·
          lưu trữ {{ summary.plansArchived }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Nhu cầu · Buổi đã xếp</p>
        <p class="text-2xl font-bold">
          {{ summary.demandsTotal }} · {{ summary.placementsTotal }}
        </p>
        <span class="block text-xs text-muted">
          {{ summary.conflictsTotal }} nhóm xung đột chưa xếp được
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phòng đang hoạt động</p>
        <p class="text-2xl font-bold">{{ summary.roomsActive }}</p>
        <span class="block text-xs text-muted">
          Bộ giải chỉ xếp vào phòng đang hoạt động đủ sức chứa
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phương án gần nhất</p>
        <p class="text-lg font-bold">
          {{
            summary.latestPlanAt
              ? new Date(summary.latestPlanAt.replace(' ', 'T')).toLocaleString(
                  'vi-VN',
                )
              : '—'
          }}
        </p>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Phương án theo tuần</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên phương án">
          <UInput v-model="planName" class="w-56" placeholder="Ví dụ: Tuần 22/12" />
        </UFormField>
        <UFormField label="Thứ 2 đầu tuần (YYYY-MM-DD)">
          <UInput v-model="planWeekStart" class="w-44" placeholder="2026-12-21" />
        </UFormField>
        <UFormField label="Ngày làm việc (1=Thứ 2 … 7=CN)">
          <UInput v-model="planWorkingDays" class="w-44" placeholder="1,2,3,4,5,6" />
        </UFormField>
        <UButton
          icon="i-lucide-calendar-cog"
          :loading="busy === 'create-plan'"
          @click="createPlan"
        >
          Tạo phương án
        </UButton>
      </div>
      <UAlert
        v-if="plans.error.value"
        color="error"
        variant="soft"
        :title="plans.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPlans }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái phương án">
          <USelect
            v-model="plans.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(PLAN_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="plans.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="plans.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!plans.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có phương án nào khớp bộ lọc. Tạo phương án tuần đầu tiên để bắt
        đầu xếp lịch tự động.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Phương án</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3">Chất lượng · Buổi xếp</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="plan in plans.items.value"
              :key="plan.id"
              class="border-t"
              :class="plan.id === selectedPlanId ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                <button
                  type="button"
                  class="text-left font-medium hover:underline"
                  @click="selectedPlanId = plan.id"
                >
                  {{ plan.name }}
                </button>
                <span class="block text-xs font-normal text-muted">
                  Tuần {{ plan.weekStart }} · ngày {{ plan.workingDays }} ·
                  {{ formatMinute(plan.dayStartMinute) }}–{{
                    formatMinute(plan.dayEndMinute)
                  }}
                  · {{ plan.demandsTotal }} nhu cầu
                </span>
              </td>
              <td class="px-4 py-3">
                {{ PLAN_STATUS_LABELS[plan.status] ?? plan.status }}
              </td>
              <td class="px-4 py-3">
                {{ formatQuality(plan) }} · {{ plan.placedSessions }} đã xếp /
                {{ plan.unplacedSessions }} chưa xếp
                <span class="block text-xs text-muted">
                  {{ plan.conflictsTotal }} nhóm xung đột
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="plan.status === 'draft' || plan.status === 'solved'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-wand-sparkles"
                    :loading="busy === `solve-plan-${plan.id}`"
                    @click="planAction(plan, 'solve')"
                  >
                    Giải
                  </UButton>
                  <UButton
                    v-if="plan.status === 'solved'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-badge-check"
                    :loading="busy === `approve-plan-${plan.id}`"
                    @click="planAction(plan, 'approve')"
                  >
                    Duyệt
                  </UButton>
                  <UButton
                    v-if="plan.status === 'approved'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-stamp"
                    :loading="busy === `apply-plan-${plan.id}`"
                    @click="planAction(plan, 'apply')"
                  >
                    Áp dụng (sổ)
                  </UButton>
                  <UButton
                    v-if="plan.status !== 'applied' && plan.status !== 'archived'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-archive"
                    :loading="busy === `archive-plan-${plan.id}`"
                    @click="planAction(plan, 'archive')"
                  >
                    Lưu trữ
                  </UButton>
                  <UButton
                    v-if="plan.status === 'draft' || plan.status === 'archived'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `delete-plan-${plan.id}`"
                    @click="planAction(plan, 'delete')"
                  >
                    Xoá
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ plans.total.value }} phương án</p>
        <UPagination
          v-model:page="plans.page.value"
          :total="plans.total.value"
          :items-per-page="plans.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Nhu cầu của phương án đang chọn</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Lớp">
          <UInput v-model="demandClass" class="w-44" placeholder="Ví dụ: Kids A1" />
        </UFormField>
        <UFormField label="Giáo viên">
          <UInput
            v-model="demandTeacher"
            class="w-44"
            placeholder="Ví dụ: Nguyễn Văn A"
          />
        </UFormField>
        <UFormField label="Buổi/tuần">
          <UInput v-model.number="demandSessions" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Thời lượng (phút)">
          <UInput v-model.number="demandDuration" type="number" class="w-28" />
        </UFormField>
        <UFormField label="Sĩ số">
          <UInput v-model.number="demandGroupSize" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Ngày ưu tiên (1=Thứ 2)">
          <UInput
            v-model="demandPreferredDays"
            class="w-36"
            placeholder="Ví dụ: 2,4,6"
          />
        </UFormField>
        <UFormField label="Ưu tiên 1–5">
          <UInput v-model.number="demandPriority" type="number" class="w-24" />
        </UFormField>
        <UButton
          icon="i-lucide-plus"
          :disabled="!selectedPlanId"
          :loading="busy === 'create-demand'"
          @click="createDemand"
        >
          Thêm nhu cầu
        </UButton>
      </div>
      <UAlert
        v-if="demands.error.value"
        color="error"
        variant="soft"
        :title="demands.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPlanChildren }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <USelect
          v-model="demands.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="demands.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!demands.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Phương án đang chọn chưa có nhu cầu nào. Thêm nhu cầu từng lớp rồi
        bấm Giải.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lớp · Giáo viên</th>
              <th class="px-4 py-3">Nhu cầu</th>
              <th class="px-4 py-3">Đã xếp</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="demand in demands.items.value" :key="demand.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ demand.classLabel }}
                <span class="block text-xs font-normal text-muted">
                  {{ demand.teacherLabel }}
                  <template v-if="demand.subjectLabel">
                    · {{ demand.subjectLabel }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ demand.sessionsPerWeek }} buổi ×
                {{ demand.durationMinutes }} phút · sĩ số
                {{ demand.groupSize }}
                <span class="block text-xs text-muted">
                  Ưu tiên {{ demand.priority }}
                  <template v-if="demand.preferredDays">
                    · ngày ưu tiên {{ demand.preferredDays }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ demand.placedSessions }} / {{ demand.sessionsPerWeek }} buổi
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end">
                  <UButton
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `delete-demand-${demand.id}`"
                    @click="deleteDemand(demand)"
                  >
                    Xoá
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ demands.total.value }} nhu cầu</p>
        <UPagination
          v-model:page="demands.page.value"
          :total="demands.total.value"
          :items-per-page="demands.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Buổi đã xếp</h2>
      <UAlert
        v-if="placements.error.value"
        color="error"
        variant="soft"
        :title="placements.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPlanChildren }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <USelect
          v-model="placements.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="placements.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!placements.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có buổi nào được xếp. Bấm Giải trên phương án để bộ giải xếp
        lịch.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Thời gian</th>
              <th class="px-4 py-3">Lớp · Giáo viên</th>
              <th class="px-4 py-3">Phòng</th>
              <th class="px-4 py-3">Chi phí mềm</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="placement in placements.items.value"
              :key="placement.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ WEEKDAY_LABELS[placement.weekday] ?? placement.weekday }}
                {{ formatMinute(placement.startMinute) }}–{{
                  formatMinute(placement.endMinute)
                }}
              </td>
              <td class="px-4 py-3">
                {{ placement.classLabel }}
                <span class="block text-xs text-muted">
                  {{ placement.teacherLabel }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ placement.roomLabel }}
                <span class="block text-xs text-muted">
                  Sức chứa {{ placement.roomCapacity }}
                </span>
              </td>
              <td class="px-4 py-3">{{ placement.cost }}</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">
          Tổng {{ placements.total.value }} buổi đã xếp
        </p>
        <UPagination
          v-model:page="placements.page.value"
          :total="placements.total.value"
          :items-per-page="placements.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Xung đột chưa xếp được</h2>
      <UAlert
        v-if="conflicts.error.value"
        color="error"
        variant="soft"
        :title="conflicts.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPlanChildren }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <USelect
          v-model="conflicts.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="conflicts.loading.value" class="space-y-3">
        <USkeleton class="h-32 w-full" />
      </div>
      <div
        v-else-if="!conflicts.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Không có xung đột nào. Mọi buổi của phương án đang chọn đều xếp được
        (hoặc phương án chưa giải).
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lớp · Giáo viên</th>
              <th class="px-4 py-3">Lý do</th>
              <th class="px-4 py-3">Buổi thiếu</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="conflict in conflicts.items.value"
              :key="conflict.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ conflict.classLabel ?? '—' }}
                <span class="block text-xs font-normal text-muted">
                  {{ conflict.teacherLabel ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ CONFLICT_LABELS[conflict.kind] ?? conflict.kind }}
              </td>
              <td class="px-4 py-3">{{ conflict.missingSessions }} buổi</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">
          Tổng {{ conflicts.total.value }} nhóm xung đột
        </p>
        <UPagination
          v-model:page="conflicts.page.value"
          :total="conflicts.total.value"
          :items-per-page="conflicts.perPage.value"
        />
      </div>
    </section>
  </div>
</template>
