<script setup lang="ts">
import type {
  SpeakingCriterion,
  SpeakingReviewSummary,
  SpeakingRubric,
  SpeakingScore,
  SpeakingSession,
} from '@lms/api-client';

// Speaking grading / AI review registry
// (feature 63): per-center speaking rubrics
// with criteria and maximum scores, and
// grading sessions with an optional student
// and class reference, a recording reference
// plus SHA-256 hash, one staff-recorded score
// and comment per criterion, and a draft /
// submitted / reviewed / returned / cancelled
// lifecycle. No speech recognition or
// external AI provider is called and no audio
// file is stored; the backend stays the gate
// (permissions, lifecycle, score range).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER') ||
    auth.roles.includes('TEACHER') ||
    auth.roles.includes('EXAMINER'),
);

const LANGUAGE_LABELS: Record<string, string> = {
  en: 'Tiếng Anh',
  vi: 'Tiếng Việt',
  zh: 'Tiếng Trung',
  ja: 'Tiếng Nhật',
  ko: 'Tiếng Hàn',
  other: 'Khác',
};
const RUBRIC_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  active: 'Đang dùng',
  disabled: 'Đã tắt',
};
const SESSION_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  submitted: 'Chờ duyệt',
  reviewed: 'Đã duyệt',
  returned: 'Đã trả lại',
  cancelled: 'Đã huỷ',
};

const summary = ref<SpeakingReviewSummary | null>(null);
const busy = ref<string | null>(null);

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

const rubrics = useTable<SpeakingRubric>();
const criteria = useTable<SpeakingCriterion>();
const sessions = useTable<SpeakingSession>();
const scores = useTable<SpeakingScore>();

const rubricCode = ref('');
const rubricTitle = ref('');
const rubricDescription = ref('');
const rubricLanguage = ref('en');
const editingRubricId = ref<string | null>(null);

const selectedRubricId = ref('');
const criterionName = ref('');
const criterionDescription = ref('');
const criterionMaxScore = ref('25');
const criterionOrder = ref('1');
const editingCriterionId = ref<string | null>(null);

const sessionRubricId = ref('');
const sessionTitle = ref('');
const sessionPrompt = ref('');
const sessionStudentId = ref('');
const sessionStudentName = ref('');
const sessionClassId = ref('');
const sessionClassName = ref('');
const sessionRecordingReference = ref('');
const sessionRecordingHash = ref('');
const sessionDuration = ref('');
const editingSessionId = ref<string | null>(null);

const selectedSessionId = ref('');
const scoreCriterionId = ref('');
const scoreValue = ref('');
const scoreComment = ref('');

const overallComment = ref('');
const returnReason = ref('');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function shortHash(value?: string | null): string {
  if (!value) return 'chưa đăng ký ghi âm';
  return `SHA-256 ${value.slice(0, 12)}…`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<SpeakingReviewSummary>(
      '/api/v1/speaking-review/summary',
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

const loadRubrics = () =>
  loadTable(
    rubrics,
    '/api/v1/speaking-review/rubrics',
    rubrics.status.value === 'all'
      ? undefined
      : { status: rubrics.status.value },
  );

async function loadCriteria() {
  if (!selectedRubricId.value) {
    criteria.items.value = [];
    criteria.total.value = 0;
    criteria.loading.value = false;
    criteria.error.value = null;
    return;
  }
  await loadTable(
    criteria,
    `/api/v1/speaking-review/rubrics/${selectedRubricId.value}/criteria`,
  );
}

const loadSessions = () =>
  loadTable(
    sessions,
    '/api/v1/speaking-review/sessions',
    sessions.status.value === 'all'
      ? undefined
      : { status: sessions.status.value },
  );

async function loadScores() {
  if (!selectedSessionId.value) {
    scores.items.value = [];
    scores.total.value = 0;
    scores.loading.value = false;
    scores.error.value = null;
    return;
  }
  await loadTable(
    scores,
    `/api/v1/speaking-review/sessions/${selectedSessionId.value}/scores`,
  );
}

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadRubrics(),
    loadCriteria(),
    loadSessions(),
    loadScores(),
  ]);
  if (!selectedRubricId.value && rubrics.items.value.length) {
    selectedRubricId.value = rubrics.items.value[0]?.id ?? '';
    sessionRubricId.value = selectedRubricId.value;
    await loadCriteria();
  }
  if (!selectedSessionId.value && sessions.items.value.length) {
    selectedSessionId.value = sessions.items.value[0]?.id ?? '';
    await loadScores();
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

function resetRubricForm() {
  editingRubricId.value = null;
  rubricCode.value = '';
  rubricTitle.value = '';
  rubricDescription.value = '';
  rubricLanguage.value = 'en';
}

function editRubric(rubric: SpeakingRubric) {
  editingRubricId.value = rubric.id;
  rubricCode.value = rubric.code;
  rubricTitle.value = rubric.title;
  rubricDescription.value = rubric.description ?? '';
  rubricLanguage.value = rubric.languageCode;
}

const saveRubric = () =>
  run(
    'save-rubric',
    async () => {
      const body = {
        code: rubricCode.value.trim(),
        title: rubricTitle.value.trim(),
        description: rubricDescription.value.trim() || undefined,
        languageCode: rubricLanguage.value,
      };
      if (editingRubricId.value) {
        await api.put<SpeakingRubric>(
          `/api/v1/speaking-review/rubrics/${editingRubricId.value}`,
          body,
        );
      } else {
        const created = await api.post<SpeakingRubric>(
          '/api/v1/speaking-review/rubrics',
          body,
        );
        selectedRubricId.value = created.id;
      }
      resetRubricForm();
    },
    'Đã lưu thang chấm nói.',
  );

const rubricAction = (rubric: SpeakingRubric, action: string) =>
  run(
    `${action}-rubric-${rubric.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<SpeakingRubric>(
          `/api/v1/speaking-review/rubrics/${rubric.id}`,
        );
      } else {
        await api.post<SpeakingRubric>(
          `/api/v1/speaking-review/rubrics/${rubric.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật thang chấm nói.',
  );

function resetCriterionForm() {
  editingCriterionId.value = null;
  criterionName.value = '';
  criterionDescription.value = '';
  criterionMaxScore.value = '25';
  criterionOrder.value = '1';
}

function editCriterion(criterion: SpeakingCriterion) {
  editingCriterionId.value = criterion.id;
  criterionName.value = criterion.name;
  criterionDescription.value = criterion.description ?? '';
  criterionMaxScore.value = String(criterion.maxScore);
  criterionOrder.value = String(criterion.sortOrder);
}

const saveCriterion = () =>
  run(
    'save-criterion',
    async () => {
      const body = {
        name: criterionName.value.trim(),
        description: criterionDescription.value.trim() || undefined,
        maxScore: Number(criterionMaxScore.value),
        sortOrder: Number(criterionOrder.value),
      };
      if (editingCriterionId.value) {
        await api.put<SpeakingCriterion>(
          `/api/v1/speaking-review/criteria/${editingCriterionId.value}`,
          body,
        );
      } else {
        await api.post<SpeakingCriterion>(
          `/api/v1/speaking-review/rubrics/${selectedRubricId.value}/criteria`,
          body,
        );
      }
      resetCriterionForm();
    },
    'Đã lưu tiêu chí chấm.',
  );

const deleteCriterion = (criterion: SpeakingCriterion) =>
  run(
    `delete-criterion-${criterion.id}`,
    async () => {
      await api.delete<SpeakingCriterion>(
        `/api/v1/speaking-review/criteria/${criterion.id}`,
      );
    },
    'Đã xoá tiêu chí chấm.',
  );

function resetSessionForm() {
  editingSessionId.value = null;
  sessionTitle.value = '';
  sessionPrompt.value = '';
  sessionStudentId.value = '';
  sessionStudentName.value = '';
  sessionClassId.value = '';
  sessionClassName.value = '';
  sessionRecordingReference.value = '';
  sessionRecordingHash.value = '';
  sessionDuration.value = '';
}

function editSession(session: SpeakingSession) {
  editingSessionId.value = session.id;
  sessionRubricId.value = session.rubricId;
  sessionTitle.value = session.title;
  sessionPrompt.value = session.promptText ?? '';
  sessionStudentId.value = session.studentId ?? '';
  sessionStudentName.value = session.studentName ?? '';
  sessionClassId.value = session.classId ?? '';
  sessionClassName.value = session.className ?? '';
  sessionRecordingReference.value = session.recordingReference ?? '';
  sessionRecordingHash.value = session.recordingHashSha256 ?? '';
  sessionDuration.value =
    session.durationSeconds == null ? '' : String(session.durationSeconds);
}

const saveSession = () =>
  run(
    'save-session',
    async () => {
      const body = {
        rubricId: sessionRubricId.value,
        title: sessionTitle.value.trim(),
        promptText: sessionPrompt.value.trim() || undefined,
        studentId: sessionStudentId.value.trim() || undefined,
        studentName: sessionStudentName.value.trim() || undefined,
        classId: sessionClassId.value.trim() || undefined,
        className: sessionClassName.value.trim() || undefined,
        recordingReference:
          sessionRecordingReference.value.trim() || undefined,
        recordingHashSha256:
          sessionRecordingHash.value.trim() || undefined,
        durationSeconds: sessionDuration.value.trim()
          ? Number(sessionDuration.value)
          : undefined,
      };
      if (editingSessionId.value) {
        await api.put<SpeakingSession>(
          `/api/v1/speaking-review/sessions/${editingSessionId.value}`,
          body,
        );
      } else {
        const created = await api.post<SpeakingSession>(
          '/api/v1/speaking-review/sessions',
          body,
        );
        selectedSessionId.value = created.id;
      }
      resetSessionForm();
    },
    'Đã lưu phiên chấm nói.',
  );

const sessionAction = (session: SpeakingSession, action: string) =>
  run(
    `${action}-session-${session.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<SpeakingSession>(
          `/api/v1/speaking-review/sessions/${session.id}`,
        );
      } else if (action === 'review') {
        await api.post<SpeakingSession>(
          `/api/v1/speaking-review/sessions/${session.id}/review`,
          { overallComment: overallComment.value.trim() || undefined },
        );
        overallComment.value = '';
      } else if (action === 'return') {
        await api.post<SpeakingSession>(
          `/api/v1/speaking-review/sessions/${session.id}/return`,
          { returnReason: returnReason.value.trim() },
        );
        returnReason.value = '';
      } else {
        await api.post<SpeakingSession>(
          `/api/v1/speaking-review/sessions/${session.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật phiên chấm nói.',
  );

const saveScore = () =>
  run(
    'save-score',
    async () => {
      await api.put<SpeakingScore>(
        `/api/v1/speaking-review/sessions/${selectedSessionId.value}/scores/${scoreCriterionId.value}`,
        {
          score: Number(scoreValue.value),
          comment: scoreComment.value.trim() || undefined,
        },
      );
      scoreValue.value = '';
      scoreComment.value = '';
    },
    'Đã ghi điểm tiêu chí.',
  );

function editScore(score: SpeakingScore) {
  scoreCriterionId.value = score.criterionId;
  scoreValue.value = String(score.score);
  scoreComment.value = score.comment ?? '';
}

const deleteScore = (score: SpeakingScore) =>
  run(
    `delete-score-${score.id}`,
    async () => {
      await api.delete<SpeakingScore>(
        `/api/v1/speaking-review/scores/${score.id}`,
      );
    },
    'Đã xoá điểm tiêu chí.',
  );

watch([rubrics.page, rubrics.perPage, rubrics.status], loadRubrics);
watch([criteria.page, criteria.perPage, selectedRubricId], loadCriteria);
watch([sessions.page, sessions.perPage, sessions.status], loadSessions);
watch([scores.page, scores.perPage, selectedSessionId], loadScores);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Chấm nói · AI review</h1>
      <p class="text-sm text-muted">
        Sổ chấm nói theo trung tâm: thang chấm gồm các tiêu chí kèm điểm tối
        đa, phiên chấm gắn học viên/lớp tuỳ chọn, tham chiếu ghi âm kèm mã
        băm SHA-256 (chỉ lưu tham chiếu + mã băm, không lưu tệp ghi âm),
        điểm và nhận xét từng tiêu chí do nhân viên ghi, vòng đời nháp → chờ
        duyệt → đã duyệt/đã trả lại/đã huỷ. Trang này không nhận dạng giọng
        nói, không gọi AI ngoài và không tự chấm điểm.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Thang chấm đang dùng / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.rubricsActive }} / {{ summary.rubricsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.rubricsDraft }} · đã tắt
          {{ summary.rubricsDisabled }} · {{ summary.criteriaTotal }} tiêu
          chí
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phiên chờ duyệt</p>
        <p class="text-2xl font-bold">{{ summary.sessionsSubmitted }}</p>
        <span class="block text-xs text-muted">
          Trên tổng {{ summary.sessionsTotal }} phiên · nháp
          {{ summary.sessionsDraft }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Phiên đã duyệt</p>
        <p class="text-2xl font-bold">{{ summary.sessionsReviewed }}</p>
        <span class="block text-xs text-muted">
          Đã trả lại {{ summary.sessionsReturned }} · đã huỷ
          {{ summary.sessionsCancelled }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Điểm tiêu chí đã ghi</p>
        <p class="text-2xl font-bold">{{ summary.scoresTotal }}</p>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Thang chấm nói</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã thang chấm">
          <UInput
            v-model="rubricCode"
            class="w-44"
            placeholder="Ví dụ: SPK-IELTS-01"
          />
        </UFormField>
        <UFormField label="Tên thang chấm">
          <UInput
            v-model="rubricTitle"
            class="w-64"
            placeholder="Ví dụ: IELTS Speaking"
          />
        </UFormField>
        <UFormField label="Ngôn ngữ">
          <USelect
            v-model="rubricLanguage"
            :items="Object.entries(LANGUAGE_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="rubricDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-list-checks"
          :loading="busy === 'save-rubric'"
          @click="saveRubric"
        >
          {{ editingRubricId ? 'Lưu thang chấm' : 'Thêm thang chấm' }}
        </UButton>
        <UButton
          v-if="editingRubricId"
          variant="soft"
          color="neutral"
          @click="resetRubricForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="rubrics.error.value"
        color="error"
        variant="soft"
        :title="rubrics.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRubrics }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái thang chấm">
          <USelect
            v-model="rubrics.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(RUBRIC_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="rubrics.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="rubrics.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!rubrics.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có thang chấm nói nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Thang chấm</th>
              <th class="px-4 py-3">Tiêu chí · Điểm tối đa · Phiên</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="rubric in rubrics.items.value"
              :key="rubric.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ rubric.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ LANGUAGE_LABELS[rubric.languageCode] ?? rubric.languageCode }}
                  · {{ rubric.code }}
                  <template v-if="rubric.createdByName">
                    · tạo bởi {{ rubric.createdByName }}
                  </template>
                </span>
                <span
                  v-if="rubric.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ rubric.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ rubric.criteriaTotal }} tiêu chí · tối đa
                {{ rubric.maxTotalScore }} điểm
                <span class="block text-xs text-muted">
                  {{ rubric.sessionsTotal }} phiên chấm
                </span>
              </td>
              <td class="px-4 py-3">
                {{ RUBRIC_STATUS_LABELS[rubric.status] ?? rubric.status }}
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="selectedRubricId = rubric.id"
                  >
                    Tiêu chí
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="rubric.status === 'draft'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editRubric(rubric)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="rubric.status !== 'active'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `activate-rubric-${rubric.id}`"
                      @click="rubricAction(rubric, 'activate')"
                    >
                      Kích hoạt
                    </UButton>
                    <UButton
                      v-if="rubric.status === 'active'"
                      size="xs"
                      variant="soft"
                      color="warning"
                      :loading="busy === `disable-rubric-${rubric.id}`"
                      @click="rubricAction(rubric, 'disable')"
                    >
                      Tắt
                    </UButton>
                    <UButton
                      v-if="rubric.status !== 'active'"
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-rubric-${rubric.id}`"
                      @click="rubricAction(rubric, 'delete')"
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
        v-if="rubrics.total.value > rubrics.perPage.value"
        v-model:page="rubrics.page.value"
        :total="rubrics.total.value"
        :items-per-page="rubrics.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Tiêu chí của thang chấm</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Thang chấm">
          <USelect
            v-model="selectedRubricId"
            :items="rubrics.items.value.map((item) => ({ label: `${item.code} · ${item.title}`, value: item.id }))"
            class="w-80"
          />
        </UFormField>
        <USelect
          v-model="criteria.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên tiêu chí">
          <UInput
            v-model="criterionName"
            class="w-56"
            placeholder="Ví dụ: Độ trôi chảy"
          />
        </UFormField>
        <UFormField label="Điểm tối đa">
          <UInput v-model="criterionMaxScore" class="w-28" placeholder="25" />
        </UFormField>
        <UFormField label="Thứ tự">
          <UInput v-model="criterionOrder" class="w-28" placeholder="1" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="criterionDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-plus"
          :loading="busy === 'save-criterion'"
          :disabled="!selectedRubricId"
          @click="saveCriterion"
        >
          {{ editingCriterionId ? 'Lưu tiêu chí' : 'Thêm tiêu chí' }}
        </UButton>
        <UButton
          v-if="editingCriterionId"
          variant="soft"
          color="neutral"
          @click="resetCriterionForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="criteria.error.value"
        color="error"
        variant="soft"
        :title="criteria.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadCriteria }]"
      />
      <div v-if="criteria.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!criteria.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Thang chấm này chưa có tiêu chí nào. Thêm tiêu chí khi thang còn
        nháp, rồi kích hoạt.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Tiêu chí</th>
              <th class="px-4 py-3">Điểm tối đa</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="criterion in criteria.items.value"
              :key="criterion.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ criterion.sortOrder }}. {{ criterion.name }}
                <span
                  v-if="criterion.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ criterion.description }}
                </span>
              </td>
              <td class="px-4 py-3">{{ criterion.maxScore }}</td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && criterion.rubricStatus === 'draft'"
                  class="flex flex-wrap justify-end gap-2"
                >
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editCriterion(criterion)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-criterion-${criterion.id}`"
                    @click="deleteCriterion(criterion)"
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
        v-if="criteria.total.value > criteria.perPage.value"
        v-model:page="criteria.page.value"
        :total="criteria.total.value"
        :items-per-page="criteria.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Phiên chấm nói</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Thang chấm">
          <USelect
            v-model="sessionRubricId"
            :items="rubrics.items.value.map((item) => ({ label: `${item.code} · ${item.title}`, value: item.id }))"
            class="w-72"
          />
        </UFormField>
        <UFormField label="Tiêu đề phiên">
          <UInput
            v-model="sessionTitle"
            class="w-56"
            placeholder="Ví dụ: Speaking part 1"
          />
        </UFormField>
        <UFormField label="Đề bài">
          <UInput
            v-model="sessionPrompt"
            class="w-72"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Tên học viên">
          <UInput
            v-model="sessionStudentName"
            class="w-48"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Mã học viên (UUID)">
          <UInput
            v-model="sessionStudentId"
            class="w-64"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Tên lớp">
          <UInput
            v-model="sessionClassName"
            class="w-48"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Mã lớp (UUID)">
          <UInput v-model="sessionClassId" class="w-64" placeholder="Tuỳ chọn" />
        </UFormField>
        <UFormField label="Tham chiếu ghi âm">
          <UInput
            v-model="sessionRecordingReference"
            class="w-64"
            placeholder="Ví dụ: drive://speaking/a.m4a"
          />
        </UFormField>
        <UFormField label="Mã băm SHA-256 của ghi âm">
          <UInput
            v-model="sessionRecordingHash"
            class="w-72"
            placeholder="64 ký tự hex"
          />
        </UFormField>
        <UFormField label="Thời lượng (giây)">
          <UInput v-model="sessionDuration" class="w-32" placeholder="Tuỳ chọn" />
        </UFormField>
        <UButton
          icon="i-lucide-mic"
          :loading="busy === 'save-session'"
          :disabled="!sessionRubricId"
          @click="saveSession"
        >
          {{ editingSessionId ? 'Lưu phiên chấm' : 'Thêm phiên chấm' }}
        </UButton>
        <UButton
          v-if="editingSessionId"
          variant="soft"
          color="neutral"
          @click="resetSessionForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Nhận xét chung (khi duyệt)">
          <UInput
            v-model="overallComment"
            class="w-72"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Lý do trả lại (khi trả phiên)">
          <UInput
            v-model="returnReason"
            class="w-72"
            placeholder="Bắt buộc khi trả lại"
          />
        </UFormField>
      </div>
      <UAlert
        v-if="sessions.error.value"
        color="error"
        variant="soft"
        :title="sessions.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadSessions }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái phiên">
          <USelect
            v-model="sessions.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(SESSION_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="sessions.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="sessions.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!sessions.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có phiên chấm nói nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Phiên chấm</th>
              <th class="px-4 py-3">Điểm · Ghi âm</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="session in sessions.items.value"
              :key="session.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ session.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ session.rubricTitle ?? session.rubricCode ?? 'Thang chấm' }}
                  <template v-if="session.studentName">
                    · {{ session.studentName }}
                  </template>
                  <template v-if="session.className">
                    · {{ session.className }}
                  </template>
                </span>
                <span
                  v-if="session.promptText"
                  class="block text-xs font-normal text-muted"
                >
                  {{ session.promptText }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ session.totalScore }}/{{ session.maxTotalScore }} điểm ·
                {{ session.scoresTotal }}/{{ session.criteriaTotal }} tiêu
                chí đã chấm
                <span class="block text-xs text-muted">
                  {{ shortHash(session.recordingHashSha256) }}
                  <template v-if="session.durationSeconds">
                    · {{ session.durationSeconds }} giây
                  </template>
                </span>
                <span
                  v-if="session.recordingReference"
                  class="block text-xs text-muted"
                >
                  {{ session.recordingReference }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ SESSION_STATUS_LABELS[session.status] ?? session.status }}
                <span
                  v-if="session.returnReason"
                  class="block text-xs text-error"
                >
                  {{ session.returnReason }}
                </span>
                <span
                  v-if="session.overallComment"
                  class="block text-xs text-muted"
                >
                  {{ session.overallComment }}
                </span>
                <span
                  v-if="session.reviewedAt"
                  class="block text-xs text-muted"
                >
                  Duyệt lúc {{ formatDateTime(session.reviewedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="selectedSessionId = session.id"
                  >
                    Điểm
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="
                        session.status === 'draft' ||
                        session.status === 'returned'
                      "
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editSession(session)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="
                        session.status === 'draft' ||
                        session.status === 'returned'
                      "
                      size="xs"
                      variant="soft"
                      :loading="busy === `submit-session-${session.id}`"
                      @click="sessionAction(session, 'submit')"
                    >
                      Gửi duyệt
                    </UButton>
                    <UButton
                      v-if="session.status === 'submitted'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `review-session-${session.id}`"
                      @click="sessionAction(session, 'review')"
                    >
                      Duyệt
                    </UButton>
                    <UButton
                      v-if="session.status === 'submitted'"
                      size="xs"
                      variant="soft"
                      color="warning"
                      :loading="busy === `return-session-${session.id}`"
                      @click="sessionAction(session, 'return')"
                    >
                      Trả lại
                    </UButton>
                    <UButton
                      v-if="session.status !== 'reviewed' && session.status !== 'cancelled'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      :loading="busy === `cancel-session-${session.id}`"
                      @click="sessionAction(session, 'cancel')"
                    >
                      Huỷ
                    </UButton>
                    <UButton
                      v-if="
                        session.status === 'draft' ||
                        session.status === 'cancelled'
                      "
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-session-${session.id}`"
                      @click="sessionAction(session, 'delete')"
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
        v-if="sessions.total.value > sessions.perPage.value"
        v-model:page="sessions.page.value"
        :total="sessions.total.value"
        :items-per-page="sessions.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Điểm tiêu chí của phiên</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Phiên chấm">
          <USelect
            v-model="selectedSessionId"
            :items="sessions.items.value.map((item) => ({ label: `${item.title} · ${item.totalScore}/${item.maxTotalScore}`, value: item.id }))"
            class="w-80"
          />
        </UFormField>
        <USelect
          v-model="scores.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tiêu chí">
          <USelect
            v-model="scoreCriterionId"
            :items="criteria.items.value.map((item) => ({ label: `${item.sortOrder}. ${item.name} (tối đa ${item.maxScore})`, value: item.id }))"
            class="w-72"
          />
        </UFormField>
        <UFormField label="Điểm">
          <UInput v-model="scoreValue" class="w-28" placeholder="Ví dụ: 20" />
        </UFormField>
        <UFormField label="Nhận xét">
          <UInput
            v-model="scoreComment"
            class="w-72"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UButton
          icon="i-lucide-pen-line"
          :loading="busy === 'save-score'"
          :disabled="!selectedSessionId || !scoreCriterionId"
          @click="saveScore"
        >
          Ghi điểm
        </UButton>
      </div>
      <p class="text-xs text-muted">
        Danh sách tiêu chí ở form ghi điểm lấy từ thang chấm đang chọn ở mục
        tiêu chí; chọn đúng thang của phiên trước khi ghi điểm.
      </p>
      <UAlert
        v-if="scores.error.value"
        color="error"
        variant="soft"
        :title="scores.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadScores }]"
      />
      <div v-if="scores.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!scores.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Phiên này chưa có điểm tiêu chí nào.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Tiêu chí</th>
              <th class="px-4 py-3">Điểm · Nhận xét</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="score in scores.items.value"
              :key="score.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ score.criterionSortOrder ?? '—' }}.
                {{ score.criterionName ?? 'Tiêu chí' }}
              </td>
              <td class="px-4 py-3">
                {{ score.score }}/{{ score.criterionMaxScore ?? '—' }}
                <span v-if="score.comment" class="block text-xs text-muted">
                  {{ score.comment }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="
                    canManage &&
                    (score.sessionStatus === 'draft' ||
                      score.sessionStatus === 'returned')
                  "
                  class="flex flex-wrap justify-end gap-2"
                >
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editScore(score)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-score-${score.id}`"
                    @click="deleteScore(score)"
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
        v-if="scores.total.value > scores.perPage.value"
        v-model:page="scores.page.value"
        :total="scores.total.value"
        :items-per-page="scores.perPage.value"
      />
    </section>
  </div>
</template>
