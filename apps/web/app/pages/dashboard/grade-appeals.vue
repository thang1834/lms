<script setup lang="ts">
import type {
  EligibleGradeAppealTarget,
  GradeAppeal,
} from '@lms/api-client';

// Grade appeals (phase 7, feature 44): a student files
// an appeal for a published assignment grade or a
// submitted quiz attempt score within 14 days; the
// class teacher, an assigned examiner or a center
// manager adjusts the real score or upholds it with a
// reason. Parents read linked children's appeals. The
// backend stays the gate for every scope.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();

const STATUS_LABELS: Record<string, string> = {
  pending: 'Đang chờ xét',
  adjusted: 'Đã điều chỉnh điểm',
  upheld: 'Giữ nguyên điểm',
  withdrawn: 'Đã rút yêu cầu',
};
const TARGET_LABELS: Record<string, string> = {
  assignment_submission: 'Bài tập',
  quiz_attempt: 'Bài thi',
};

const isStudent = computed(() => auth.roles.includes('STUDENT'));
const canDecide = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'].some((role) =>
    auth.roles.includes(role),
  ),
);

const appeals = ref<GradeAppeal[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const loading = ref(true);
const loadError = ref<string | null>(null);
const busy = ref<string | null>(null);
const statusFilter = ref('all');
const targetFilter = ref('all');

const eligible = ref<EligibleGradeAppealTarget[]>([]);
const eligibleLoading = ref(false);
const formTargetKey = ref('');
const formReason = ref('');

const deciding = ref<GradeAppeal | null>(null);
const decision = ref('adjusted');
const newScore = ref<number | null>(null);
const decisionReason = ref('');

const eligibleOptions = computed(() =>
  eligible.value.map((target) => ({
    label:
      `${TARGET_LABELS[target.targetType] ?? target.targetType} · ` +
      `${target.targetTitle} (${target.classCode}) — ` +
      `${target.score}/${target.maxScore}` +
      (target.hasPendingAppeal ? ' · đang có phúc khảo mở' : ''),
    value: `${target.targetType}:${target.targetId}`,
    disabled: target.hasPendingAppeal,
  })),
);

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    dateStyle: 'short',
    timeStyle: 'short',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function load() {
  loading.value = true;
  loadError.value = null;
  const params = new URLSearchParams({
    page: String(page.value),
    perPage: String(perPage.value),
  });
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (targetFilter.value !== 'all') params.set('targetType', targetFilter.value);
  try {
    const result = await api.getPage<GradeAppeal>(`/api/v1/grade-appeals?${params}`);
    appeals.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function loadEligible() {
  if (!isStudent.value) return;
  eligibleLoading.value = true;
  try {
    eligible.value = await api.get<EligibleGradeAppealTarget[]>(
      '/api/v1/grade-appeals/eligible',
    );
    const firstOpen = eligible.value.find((target) => !target.hasPendingAppeal);
    formTargetKey.value = firstOpen
      ? `${firstOpen.targetType}:${firstOpen.targetId}`
      : '';
  } catch {
    eligible.value = [];
  } finally {
    eligibleLoading.value = false;
  }
}

async function submitAppeal() {
  const [targetType, targetId] = formTargetKey.value.split(':');
  if (!targetType || !targetId || !formReason.value.trim()) {
    toast.add({
      title: 'Chọn điểm cần phúc khảo và nhập lý do trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'create';
  try {
    await api.post<GradeAppeal>('/api/v1/grade-appeals', {
      targetType,
      targetId,
      reason: formReason.value.trim(),
    });
    toast.add({ title: 'Đã gửi yêu cầu phúc khảo.', color: 'success' });
    formReason.value = '';
    await Promise.all([load(), loadEligible()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function startDecide(appeal: GradeAppeal) {
  deciding.value = appeal;
  decision.value = 'adjusted';
  newScore.value = appeal.currentScore ?? appeal.originalScore;
  decisionReason.value = '';
}

async function submitDecision() {
  if (!deciding.value) return;
  if (!decisionReason.value.trim()) {
    toast.add({ title: 'Nhập lý do xét phúc khảo trước.', color: 'error' });
    return;
  }
  if (decision.value === 'adjusted' && newScore.value === null) {
    toast.add({ title: 'Nhập điểm mới khi điều chỉnh.', color: 'error' });
    return;
  }
  busy.value = 'decide';
  try {
    await api.post<GradeAppeal>(`/api/v1/grade-appeals/${deciding.value.id}/decide`, {
      decision: decision.value,
      newScore: decision.value === 'adjusted' ? newScore.value : undefined,
      decisionReason: decisionReason.value.trim(),
    });
    toast.add({ title: 'Đã xét xong yêu cầu phúc khảo.', color: 'success' });
    deciding.value = null;
    await Promise.all([load(), loadEligible()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function withdraw(appeal: GradeAppeal) {
  busy.value = `withdraw-${appeal.id}`;
  try {
    await api.post<GradeAppeal>(`/api/v1/grade-appeals/${appeal.id}/withdraw`, {});
    toast.add({ title: 'Đã rút yêu cầu phúc khảo.', color: 'success' });
    await Promise.all([load(), loadEligible()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function isOwn(appeal: GradeAppeal): boolean {
  return appeal.studentId === auth.user?.id;
}

watch([page, perPage, statusFilter, targetFilter], load);
onMounted(async () => {
  await Promise.all([load(), loadEligible()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Phúc khảo điểm</h1>
      <p class="text-sm text-muted">
        Học viên gửi yêu cầu phúc khảo điểm bài tập đã công bố hoặc điểm
        bài thi đã nộp trong 14 ngày; giáo viên phụ trách, giám khảo được
        phân công hoặc quản lý xét điều chỉnh hay giữ nguyên kèm lý do.
      </p>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      :title="loadError"
      :actions="[{ label: 'Thử lại', onClick: load }]"
    />

    <section v-if="isStudent" class="space-y-3">
      <h2 class="font-semibold">Gửi yêu cầu phúc khảo</h2>
      <div v-if="eligibleLoading" class="space-y-3">
        <USkeleton class="h-24 w-full" />
      </div>
      <div
        v-else-if="!eligible.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có điểm nào trong hạn phúc khảo (14 ngày sau khi công bố).
      </div>
      <div v-else class="flex flex-wrap items-end gap-3">
        <UFormField label="Điểm cần phúc khảo">
          <USelect v-model="formTargetKey" :items="eligibleOptions" class="w-96" />
        </UFormField>
        <UFormField label="Lý do phúc khảo">
          <UTextarea
            v-model="formReason"
            class="w-96"
            :rows="2"
            placeholder="Ví dụ: câu 2 đã làm đúng ý nhưng chưa được cộng điểm"
          />
        </UFormField>
        <UButton
          icon="i-lucide-send"
          :loading="busy === 'create'"
          @click="submitAppeal"
        >
          Gửi phúc khảo
        </UButton>
      </div>
    </section>

    <section v-if="canDecide && deciding" class="space-y-3 rounded-lg border p-4">
      <h2 class="font-semibold">
        Xét phúc khảo: {{ deciding.targetTitle }} — {{ deciding.studentName }}
        ({{ deciding.classCode }})
      </h2>
      <p class="text-sm text-muted">
        Điểm khi gửi: {{ deciding.originalScore }}/{{ deciding.maxScore }} ·
        Điểm hiện tại:
        {{ deciding.currentScore ?? '—' }}/{{ deciding.maxScore }} · Lý do của
        học viên: {{ deciding.reason }}
      </p>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Kết quả xét">
          <USelect
            v-model="decision"
            :items="[
              { label: 'Điều chỉnh điểm', value: 'adjusted' },
              { label: 'Giữ nguyên điểm', value: 'upheld' },
            ]"
            class="w-48"
          />
        </UFormField>
        <UFormField v-if="decision === 'adjusted'" label="Điểm mới">
          <UInput
            v-model="newScore"
            type="number"
            step="0.25"
            min="0"
            :max="deciding.maxScore"
            class="w-32"
          />
        </UFormField>
        <UFormField label="Lý do xét">
          <UTextarea v-model="decisionReason" class="w-96" :rows="2" />
        </UFormField>
        <UButton
          icon="i-lucide-scale"
          :loading="busy === 'decide'"
          @click="submitDecision"
        >
          Chốt kết quả
        </UButton>
        <UButton variant="soft" @click="deciding = null">Huỷ</UButton>
      </div>
    </section>

    <div class="flex flex-wrap items-end gap-3">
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
          class="w-48"
        />
      </UFormField>
      <UFormField label="Loại điểm">
        <USelect
          v-model="targetFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            ...Object.entries(TARGET_LABELS).map(([value, label]) => ({
              label,
              value,
            })),
          ]"
          class="w-40"
        />
      </UFormField>
      <USelect
        v-model="perPage"
        :items="[20, 50, 100]"
        class="w-24"
        aria-label="Số dòng mỗi trang"
      />
    </div>

    <div v-if="loading" class="space-y-3">
      <USkeleton class="h-64 w-full" />
    </div>
    <div
      v-else-if="!appeals.length"
      class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
    >
      Chưa có yêu cầu phúc khảo nào khớp bộ lọc.
    </div>
    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full text-sm">
        <thead class="bg-muted/50 text-left">
          <tr>
            <th class="px-4 py-3">Bài / Lớp</th>
            <th class="px-4 py-3">Học viên</th>
            <th class="px-4 py-3">Điểm</th>
            <th class="px-4 py-3">Lý do</th>
            <th class="px-4 py-3">Trạng thái</th>
            <th class="px-4 py-3">Gửi lúc</th>
            <th class="px-4 py-3 text-right">Thao tác</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="appeal in appeals" :key="appeal.id" class="border-t">
            <td class="px-4 py-3 font-medium">
              {{ TARGET_LABELS[appeal.targetType] ?? appeal.targetType }} ·
              {{ appeal.targetTitle }}
              <span class="block text-xs text-muted">
                {{ appeal.classCode }} · {{ appeal.className }}
              </span>
            </td>
            <td class="px-4 py-3">{{ appeal.studentName }}</td>
            <td class="px-4 py-3">
              {{ appeal.originalScore }}/{{ appeal.maxScore }}
              <span
                v-if="appeal.status === 'adjusted'"
                class="block text-xs font-semibold"
              >
                → {{ appeal.decidedScore }}/{{ appeal.maxScore }}
              </span>
              <span
                v-else-if="
                  appeal.currentScore !== null &&
                  appeal.currentScore !== undefined &&
                  appeal.currentScore !== appeal.originalScore
                "
                class="block text-xs text-muted"
              >
                hiện tại {{ appeal.currentScore }}/{{ appeal.maxScore }}
              </span>
            </td>
            <td class="px-4 py-3">
              {{ appeal.reason }}
              <span v-if="appeal.decisionReason" class="block text-xs text-muted">
                Xét: {{ appeal.decisionReason }}
                <template v-if="appeal.decidedByName">
                  ({{ appeal.decidedByName }})
                </template>
              </span>
            </td>
            <td class="px-4 py-3">
              {{ STATUS_LABELS[appeal.status] ?? appeal.status }}
            </td>
            <td class="px-4 py-3">{{ formatDateTime(appeal.createdAt) }}</td>
            <td class="px-4 py-3">
              <div class="flex justify-end gap-2">
                <UButton
                  v-if="canDecide && appeal.status === 'pending' && !isOwn(appeal)"
                  size="sm"
                  icon="i-lucide-scale"
                  @click="startDecide(appeal)"
                >
                  Xét
                </UButton>
                <UButton
                  v-if="isStudent && appeal.status === 'pending' && isOwn(appeal)"
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-undo-2"
                  :loading="busy === `withdraw-${appeal.id}`"
                  @click="withdraw(appeal)"
                >
                  Rút yêu cầu
                </UButton>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <UPagination
      v-if="total > perPage"
      v-model:page="page"
      :total="total"
      :items-per-page="perPage"
    />
  </div>
</template>
