<script setup lang="ts">
import type {
  ClassItemAnalysis,
  ItemAnalysisOverview,
  ItemQuestionStat,
  Quiz,
  QuizItemAnalysis,
} from '@lms/api-client';

// Post-exam item analysis (feature 103, issue #175):
// actual difficulty, discrimination, per-option selection
// rates and per-exam/per-class statistics over submitted
// attempts, with advisory revise/retire suggestions. The
// question bank is never changed from this page.
const api = useApi();
const toast = useToast();

const overview = ref<ItemAnalysisOverview | null>(null);
const questions = ref<ItemQuestionStat[]>([]);
const quizzes = ref<Quiz[]>([]);
const quizDetail = ref<QuizItemAnalysis | null>(null);
const classDetail = ref<ClassItemAnalysis | null>(null);
const loading = ref(true);
const detailLoading = ref(false);
const recommendationFilter = ref('all');
const selectedQuizId = ref('');
const classIdInput = ref('');

const recommendationOptions = [
  { label: 'Mọi gợi ý', value: 'all' },
  { label: 'Nên loại bỏ', value: 'retire_candidate' },
  { label: 'Nên sửa', value: 'revise' },
  { label: 'Giữ nguyên', value: 'keep' },
  { label: 'Chưa đủ dữ liệu', value: 'insufficient_data' },
];

const recommendationLabels: Record<string, string> = {
  keep: 'Giữ nguyên',
  revise: 'Nên sửa',
  retire_candidate: 'Nên loại bỏ',
  insufficient_data: 'Chưa đủ dữ liệu',
};

const flagLabels: Record<string, string> = {
  too_easy: 'Quá dễ',
  too_hard: 'Quá khó',
  negative_discrimination: 'Phân biệt ngược',
  low_discrimination: 'Phân biệt thấp',
  dead_distractor: 'Phương án nhiễu không ai chọn',
  distractor_outperforms_key: 'Phương án sai được chọn hơn đáp án đúng',
  high_unanswered: 'Nhiều lượt bỏ trống',
  difficulty_mismatch: 'Lệch độ khó khai báo',
};

const difficultyLabels: Record<string, string> = {
  EASY: 'Dễ',
  MEDIUM: 'Trung bình',
  HARD: 'Khó',
};

const quizOptions = computed(() =>
  quizzes.value.map((quiz) => ({
    label: `${quiz.title} · ${quiz.classCode} · ${quiz.subjectName}`,
    value: quiz.id,
  })),
);

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

function percent(value: number | null): string {
  return value === null ? '—' : `${(value * 100).toFixed(1)}%`;
}

function index3(value: number | null): string {
  return value === null ? '—' : value.toFixed(3);
}

function scorePercent(value: number | null): string {
  return value === null ? '—' : `${value.toFixed(1)}%`;
}

function recommendationColor(
  recommendation: string,
): 'error' | 'warning' | 'success' | 'neutral' {
  if (recommendation === 'retire_candidate') return 'error';
  if (recommendation === 'revise') return 'warning';
  if (recommendation === 'keep') return 'success';
  return 'neutral';
}

async function loadQuestions() {
  const params = new URLSearchParams({ page: '1', perPage: '20' });
  if (recommendationFilter.value !== 'all') {
    params.set('recommendation', recommendationFilter.value);
  }
  const result = await api.getPage<ItemQuestionStat>(
    `/api/v1/item-analysis/questions?${params.toString()}`,
  );
  questions.value = result.items;
}

async function loadAll() {
  loading.value = true;
  try {
    overview.value = await api.get<ItemAnalysisOverview>(
      '/api/v1/item-analysis/overview',
    );
    await loadQuestions();
    const quizPage = await api.getPage<Quiz>('/api/v1/quizzes?page=1&perPage=100');
    quizzes.value = quizPage.items;
  } catch (error) {
    notifyError(error);
  } finally {
    loading.value = false;
  }
}

async function applyFilter() {
  try {
    await loadQuestions();
  } catch (error) {
    notifyError(error);
  }
}

async function loadQuizDetail() {
  if (!selectedQuizId.value) return;
  detailLoading.value = true;
  try {
    quizDetail.value = await api.get<QuizItemAnalysis>(
      `/api/v1/item-analysis/quizzes/${selectedQuizId.value}`,
    );
  } catch (error) {
    notifyError(error);
  } finally {
    detailLoading.value = false;
  }
}

async function loadClassDetail() {
  const classId = classIdInput.value.trim();
  if (!classId) return;
  detailLoading.value = true;
  try {
    classDetail.value = await api.get<ClassItemAnalysis>(
      `/api/v1/item-analysis/classes/${classId}`,
    );
  } catch (error) {
    notifyError(error);
  } finally {
    detailLoading.value = false;
  }
}

onMounted(loadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Phân tích câu hỏi sau thi</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Độ khó thực tế, độ phân biệt, tỷ lệ chọn từng phương án và thống kê theo
        đề/lớp trên các lượt thi đã nộp. Gợi ý sửa/loại chỉ để tham khảo — hệ
        thống không tự sửa ngân hàng câu hỏi. Câu hỏi cần ít nhất 20 lượt xuất
        hiện mới được gắn cờ chất lượng.
      </p>
    </div>

    <p v-if="loading" class="text-sm text-neutral-500">Đang tải phân tích…</p>

    <template v-else-if="overview">
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Lượt thi đã nộp</p>
          <p class="mt-1 text-2xl font-semibold">{{ overview.summary.attemptCount }}</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{ overview.summary.studentCount }} học viên · {{ overview.quizCount }} đề ·
            {{ overview.classCount }} lớp
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Điểm trung bình</p>
          <p class="mt-1 text-2xl font-semibold">
            {{ scorePercent(overview.summary.meanScorePercent) }}
          </p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Trung vị {{ scorePercent(overview.summary.medianScorePercent) }} · độ lệch
            {{ scorePercent(overview.summary.stdDevScorePercent) }}
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Câu hỏi đã phân tích</p>
          <p class="mt-1 text-2xl font-semibold">{{ overview.questionCount }}</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{ overview.flaggedQuestionCount }} câu được gợi ý sửa/loại
          </p>
        </UCard>
        <UCard>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">Độ khó thực tế theo khai báo</p>
          <ul class="mt-1 space-y-1 text-sm">
            <li v-for="band in overview.difficultyBands" :key="band.declaredDifficulty">
              {{ difficultyLabels[band.declaredDifficulty] ?? band.declaredDifficulty }}:
              {{ percent(band.meanDifficultyIndex) }} đúng ({{ band.questionCount }} câu)
            </li>
          </ul>
        </UCard>
      </div>

      <UAlert
        v-if="overview.truncated"
        color="warning"
        variant="soft"
        title="Dữ liệu rất lớn: chỉ phân tích các lượt nộp gần nhất."
      />

      <UCard>
        <template #header>
          <div class="flex flex-wrap items-center justify-between gap-3">
            <h2 class="font-semibold">Câu hỏi cần chú ý nhất</h2>
            <div class="flex items-center gap-2">
              <USelect
                v-model="recommendationFilter"
                :items="recommendationOptions"
                class="w-48"
              />
              <UButton color="neutral" variant="soft" @click="applyFilter">Lọc</UButton>
            </div>
          </div>
        </template>
        <p v-if="questions.length === 0" class="text-sm text-neutral-500">
          Chưa có câu hỏi nào khớp bộ lọc (cần có lượt thi đã nộp).
        </p>
        <div v-else class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Câu hỏi</th>
                <th class="px-4 py-3 font-medium">Lượt</th>
                <th class="px-4 py-3 font-medium">Độ khó thực tế</th>
                <th class="px-4 py-3 font-medium">Độ phân biệt</th>
                <th class="px-4 py-3 font-medium">Phương án được chọn</th>
                <th class="px-4 py-3 font-medium">Gợi ý</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="question in questions"
                :key="question.questionId"
                class="border-b border-neutral-100 align-top dark:border-neutral-900"
              >
                <td class="max-w-sm px-4 py-3">
                  <p class="line-clamp-2">{{ question.content }}</p>
                  <p class="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
                    {{ question.subjectName }} · khai báo
                    {{ difficultyLabels[question.declaredDifficulty] ?? question.declaredDifficulty }}
                    <span v-if="question.bankStatus === 'archived'">· đã lưu trữ</span>
                  </p>
                  <p
                    v-if="question.qualityFlags.length"
                    class="mt-1 text-xs text-amber-600 dark:text-amber-400"
                  >
                    {{
                      question.qualityFlags
                        .map((flag) => flagLabels[flag] ?? flag)
                        .join(' · ')
                    }}
                  </p>
                </td>
                <td class="px-4 py-3">{{ question.presentedCount }}</td>
                <td class="px-4 py-3">{{ percent(question.difficultyIndex) }} đúng</td>
                <td class="px-4 py-3">
                  D {{ index3(question.discriminationIndex) }}
                  <span class="block text-xs text-neutral-500 dark:text-neutral-400">
                    r {{ index3(question.pointBiserial) }}
                  </span>
                </td>
                <td class="px-4 py-3">
                  <ul class="space-y-0.5 text-xs">
                    <li v-for="option in question.options" :key="option.optionId">
                      <span :class="option.isCorrect ? 'font-semibold' : ''">
                        {{ option.label }}: {{ percent(option.selectionRate) }}
                      </span>
                      <span v-if="option.isCorrect" class="text-emerald-600">(đáp án)</span>
                    </li>
                    <li v-if="question.options.length === 0" class="text-neutral-500">
                      Trả lời ngắn · bỏ trống {{ percent(question.unansweredRate) }}
                    </li>
                  </ul>
                </td>
                <td class="px-4 py-3">
                  <UBadge
                    :color="recommendationColor(question.recommendation)"
                    variant="soft"
                  >
                    {{ recommendationLabels[question.recommendation] ?? question.recommendation }}
                  </UBadge>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </UCard>

      <div class="grid gap-4 lg:grid-cols-2">
        <UCard>
          <template #header>
            <h2 class="font-semibold">Thống kê theo đề</h2>
          </template>
          <div class="flex flex-wrap items-center gap-2">
            <USelect
              v-model="selectedQuizId"
              :items="quizOptions"
              placeholder="Chọn đề thi"
              class="min-w-64 flex-1"
            />
            <UButton :loading="detailLoading" @click="loadQuizDetail">Xem</UButton>
          </div>
          <div v-if="quizDetail" class="mt-4 space-y-2 text-sm">
            <p class="font-medium">
              {{ quizDetail.title }} · {{ quizDetail.classCode }} ·
              {{ quizDetail.subjectName }}
            </p>
            <p class="text-neutral-500 dark:text-neutral-400">
              {{ quizDetail.summary.attemptCount }} lượt nộp ·
              {{ quizDetail.summary.studentCount }} học viên · điểm trung bình
              {{ scorePercent(quizDetail.summary.meanScorePercent) }} · trung vị
              {{ scorePercent(quizDetail.summary.medianScorePercent) }} · thấp nhất
              {{ scorePercent(quizDetail.summary.minScorePercent) }} · cao nhất
              {{ scorePercent(quizDetail.summary.maxScorePercent) }}
            </p>
            <p>
              Câu cần sửa/loại:
              {{
                quizDetail.questions.filter(
                  (question) =>
                    question.recommendation === 'revise' ||
                    question.recommendation === 'retire_candidate',
                ).length
              }}/{{ quizDetail.questions.length }}
            </p>
          </div>
        </UCard>

        <UCard>
          <template #header>
            <h2 class="font-semibold">Thống kê theo lớp</h2>
          </template>
          <div class="flex flex-wrap items-center gap-2">
            <UInput
              v-model="classIdInput"
              placeholder="Mã lớp (UUID)"
              class="min-w-64 flex-1"
            />
            <UButton :loading="detailLoading" @click="loadClassDetail">Xem</UButton>
          </div>
          <div v-if="classDetail" class="mt-4 space-y-2 text-sm">
            <p class="font-medium">{{ classDetail.classCode }} · {{ classDetail.className }}</p>
            <p class="text-neutral-500 dark:text-neutral-400">
              {{ classDetail.summary.attemptCount }} lượt nộp · điểm trung bình
              {{ scorePercent(classDetail.summary.meanScorePercent) }}
            </p>
            <ul class="space-y-1">
              <li v-for="quiz in classDetail.quizzes" :key="quiz.quizId">
                {{ quiz.title }}: {{ quiz.summary.attemptCount }} lượt · trung bình
                {{ scorePercent(quiz.summary.meanScorePercent) }} ·
                {{ quiz.flaggedQuestionCount }}/{{ quiz.questionCount }} câu cần sửa/loại
              </li>
            </ul>
          </div>
        </UCard>
      </div>
    </template>
  </div>
</template>
