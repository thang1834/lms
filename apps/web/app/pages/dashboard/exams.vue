<script setup lang="ts">
import type {
  AttemptAnswer,
  BankQuestion,
  BankQuestionType,
  Class,
  GeneratedPaper,
  PaperQuestion,
  QuestionDifficulty,
  QuestionRequest,
  Quiz,
  QuizAttempt,
  QuizAttemptClientEventType,
  QuizAttemptEvent,
  QuizAttemptSummary,
  QuizKind,
  QuizStatus,
  Subject,
} from '@lms/api-client';

// Question bank, randomized quiz generation and auto-graded
// attempts (phase 7, issue #11, FR-QUIZ-01/02/03). Staff manage
// the bank and quiz definitions and can preview a generated
// paper with its answer key; a student starts an attempt, gets
// their own shuffled paper with the key scrubbed server-side,
// answers and submits for immediate grading, and the best
// submitted score lands in the class gradebook. While an
// attempt is in progress the page reports basic integrity
// signals (tab switch, window blur, fullscreen exit,
// copy/paste attempts) to the attempt log staff review; one
// live exam session per student is enforced server-side. The
// backend re-checks every scope on each request.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canReadBank = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'].some((role) =>
    auth.roles.includes(role),
  ),
);
const canWriteBank = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'].some((role) => auth.roles.includes(role)),
);
const isManager = computed(() => auth.roles.includes('ACADEMIC_MANAGER'));
const canWriteQuiz = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER'].some((role) => auth.roles.includes(role)),
);
const canGenerate = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER', 'EXAMINER'].some((role) => auth.roles.includes(role)),
);
const isStudent = computed(() => auth.roles.includes('STUDENT'));
const canSeeAttempts = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'].some((role) =>
    auth.roles.includes(role),
  ),
);

const DIFFICULTY_LABELS: Record<QuestionDifficulty, string> = {
  EASY: 'Dễ',
  MEDIUM: 'Trung bình',
  HARD: 'Khó',
};
const TYPE_LABELS: Record<BankQuestionType, string> = {
  SINGLE_CHOICE: 'Trắc nghiệm 1 đáp án',
  MULTIPLE_CHOICE: 'Trắc nghiệm nhiều đáp án',
  TRUE_FALSE: 'Đúng/Sai',
  SHORT_ANSWER: 'Điền từ ngắn',
};
const KIND_LABELS: Record<QuizKind, string> = {
  quick: 'Kiểm tra nhanh',
  midterm: 'Giữa kỳ',
  final_module: 'Cuối module',
};
const STATUS_LABELS: Record<QuizStatus, string> = {
  draft: 'Bản nháp',
  published: 'Đang mở cho học viên',
  closed: 'Đã đóng',
};
const EVENT_LABELS: Record<QuizAttemptEvent['eventType'], string> = {
  tab_hidden: 'Chuyển khỏi tab làm bài',
  window_blur: 'Rời cửa sổ làm bài',
  fullscreen_exit: 'Thoát toàn màn hình',
  copy_attempt: 'Thử sao chép nội dung',
  paste_attempt: 'Thử dán nội dung',
  late_submission: 'Nộp muộn trong thời gian ân hạn',
  late_submission_rejected: 'Nộp sau thời gian ân hạn (bị từ chối)',
};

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

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

// --- Subjects and classes -------------------------------------------
const subjects = ref<Subject[]>([]);
const classes = ref<Class[]>([]);
const subjectOptions = computed(() =>
  subjects.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);
const quizClassOptions = computed(() =>
  classes.value
    .filter(
      (item) =>
        item.status !== 'cancelled' &&
        (isManager.value || item.teacherId === auth.user?.id),
    )
    .map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);

async function loadSubjects() {
  try {
    const result = await api.getPage<Subject>('/api/v1/subjects?page=1&perPage=100');
    subjects.value = result.items;
  } catch {
    subjects.value = [];
  }
}

async function loadClasses() {
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
  } catch {
    classes.value = [];
  }
}

// --- Question bank ----------------------------------------------------
const questions = ref<BankQuestion[]>([]);
const questionTotal = ref(0);
const questionPage = ref(1);
const questionPerPage = 20;
const questionsLoading = ref(false);
const questionSearch = ref('');
const questionSubjectFilter = ref('');
const questionDifficultyFilter = ref<'all' | QuestionDifficulty>('all');
const questionTypeFilter = ref<'all' | BankQuestionType>('all');
const questionStatusFilter = ref<'all' | 'active' | 'archived'>('all');

interface OptionDraft {
  id: string;
  label: string;
  correct: boolean;
}

const questionForm = reactive({
  editingId: '',
  subjectId: '',
  topic: '',
  difficulty: 'EASY' as QuestionDifficulty,
  questionType: 'SINGLE_CHOICE' as BankQuestionType,
  content: '',
  options: [
    { id: 'a', label: '', correct: true },
    { id: 'b', label: '', correct: false },
    { id: 'c', label: '', correct: false },
    { id: 'd', label: '', correct: false },
  ] as OptionDraft[],
  acceptedAnswers: '',
  explanation: '',
  points: 1,
  status: 'active' as 'active' | 'archived',
});
const questionSaving = ref(false);

async function loadQuestions() {
  if (!canReadBank.value) return;
  questionsLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(questionPage.value),
      perPage: String(questionPerPage),
    });
    if (questionSubjectFilter.value) params.set('subjectId', questionSubjectFilter.value);
    if (questionDifficultyFilter.value !== 'all')
      params.set('difficulty', questionDifficultyFilter.value);
    if (questionTypeFilter.value !== 'all') params.set('questionType', questionTypeFilter.value);
    if (questionStatusFilter.value !== 'all') params.set('status', questionStatusFilter.value);
    if (questionSearch.value.trim()) params.set('q', questionSearch.value.trim());
    const result = await api.getPage<BankQuestion>(`/api/v1/question-bank?${params.toString()}`);
    questions.value = result.items;
    questionTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    questions.value = [];
    questionTotal.value = 0;
  } finally {
    questionsLoading.value = false;
  }
}

function resetQuestionForm() {
  questionForm.editingId = '';
  questionForm.topic = '';
  questionForm.content = '';
  questionForm.options = [
    { id: 'a', label: '', correct: true },
    { id: 'b', label: '', correct: false },
    { id: 'c', label: '', correct: false },
    { id: 'd', label: '', correct: false },
  ];
  questionForm.acceptedAnswers = '';
  questionForm.explanation = '';
  questionForm.points = 1;
  questionForm.status = 'active';
}

function editQuestion(question: BankQuestion) {
  questionForm.editingId = question.id;
  questionForm.subjectId = question.subjectId;
  questionForm.topic = question.topic ?? '';
  questionForm.difficulty = question.difficulty;
  questionForm.questionType = question.questionType;
  questionForm.content = question.content;
  questionForm.options = question.options.map((option) => ({
    id: option.id,
    label: option.label,
    correct: question.correctOptionIds.includes(option.id),
  }));
  questionForm.acceptedAnswers = question.acceptedAnswers.join('\n');
  questionForm.explanation = question.explanation ?? '';
  questionForm.points = question.points;
  questionForm.status = question.status;
}

function addOption() {
  const nextId = String.fromCharCode(97 + questionForm.options.length);
  questionForm.options.push({ id: nextId, label: '', correct: false });
}

function removeOption(index: number) {
  questionForm.options.splice(index, 1);
}

async function saveQuestion() {
  const isShortAnswer = questionForm.questionType === 'SHORT_ANSWER';
  const body: QuestionRequest = {
    subjectId: questionForm.subjectId,
    topic: questionForm.topic.trim() || null,
    difficulty: questionForm.difficulty,
    questionType: questionForm.questionType,
    content: questionForm.content,
    options: isShortAnswer
      ? []
      : questionForm.options.map((option) => ({ id: option.id, label: option.label })),
    correctOptionIds: isShortAnswer
      ? []
      : questionForm.options.filter((option) => option.correct).map((option) => option.id),
    acceptedAnswers: isShortAnswer
      ? questionForm.acceptedAnswers
          .split('\n')
          .map((line) => line.trim())
          .filter(Boolean)
      : [],
    explanation: questionForm.explanation.trim() || null,
    points: questionForm.points,
    status: questionForm.status,
  };
  questionSaving.value = true;
  try {
    if (questionForm.editingId) {
      await api.put<BankQuestion>(`/api/v1/question-bank/${questionForm.editingId}`, body);
      toast.add({ title: 'Đã cập nhật câu hỏi.', color: 'success' });
    } else {
      await api.post<BankQuestion>('/api/v1/question-bank', body);
      toast.add({ title: 'Đã thêm câu hỏi vào ngân hàng.', color: 'success' });
    }
    resetQuestionForm();
    await loadQuestions();
  } catch (error) {
    notifyError(error);
  } finally {
    questionSaving.value = false;
  }
}

async function deleteQuestion(question: BankQuestion) {
  try {
    await api.delete<BankQuestion>(`/api/v1/question-bank/${question.id}`);
    toast.add({ title: 'Đã xoá câu hỏi khỏi ngân hàng.', color: 'success' });
    await loadQuestions();
  } catch (error) {
    notifyError(error);
  }
}

// --- Quizzes ------------------------------------------------------------
const quizzes = ref<Quiz[]>([]);
const quizTotal = ref(0);
const quizPage = ref(1);
const quizPerPage = 20;
const quizzesLoading = ref(false);
const quizStatusFilter = ref<'all' | QuizStatus>('all');

const quizForm = reactive({
  editingId: '',
  classId: '',
  title: '',
  description: '',
  quizKind: 'quick' as QuizKind,
  durationMinutes: 15,
  easyCount: 5,
  mediumCount: 5,
  hardCount: 0,
  maxAttempts: 1,
  gradebookWeight: 1,
  showAnswersAfter: true,
  status: 'draft' as QuizStatus,
  opensAt: '',
  closesAt: '',
});
const quizSaving = ref(false);

async function loadQuizzes() {
  quizzesLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(quizPage.value),
      perPage: String(quizPerPage),
    });
    if (quizStatusFilter.value !== 'all') params.set('status', quizStatusFilter.value);
    const result = await api.getPage<Quiz>(`/api/v1/quizzes?${params.toString()}`);
    quizzes.value = result.items;
    quizTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    quizzes.value = [];
    quizTotal.value = 0;
  } finally {
    quizzesLoading.value = false;
  }
}

function resetQuizForm() {
  quizForm.editingId = '';
  quizForm.title = '';
  quizForm.description = '';
  quizForm.quizKind = 'quick';
  quizForm.durationMinutes = 15;
  quizForm.easyCount = 5;
  quizForm.mediumCount = 5;
  quizForm.hardCount = 0;
  quizForm.maxAttempts = 1;
  quizForm.gradebookWeight = 1;
  quizForm.showAnswersAfter = true;
  quizForm.status = 'draft';
  quizForm.opensAt = '';
  quizForm.closesAt = '';
}

function editQuiz(quiz: Quiz) {
  quizForm.editingId = quiz.id;
  quizForm.classId = quiz.classId;
  quizForm.title = quiz.title;
  quizForm.description = quiz.description ?? '';
  quizForm.quizKind = quiz.quizKind;
  quizForm.durationMinutes = quiz.durationMinutes;
  quizForm.easyCount = quiz.easyCount;
  quizForm.mediumCount = quiz.mediumCount;
  quizForm.hardCount = quiz.hardCount;
  quizForm.maxAttempts = quiz.maxAttempts;
  quizForm.gradebookWeight = quiz.gradebookWeight;
  quizForm.showAnswersAfter = quiz.showAnswersAfter;
  quizForm.status = quiz.status;
  quizForm.opensAt = quiz.opensAt ? quiz.opensAt.slice(0, 16) : '';
  quizForm.closesAt = quiz.closesAt ? quiz.closesAt.slice(0, 16) : '';
}

function toIsoOrNull(localValue: string): string | null {
  if (!localValue) return null;
  const date = new Date(localValue);
  return Number.isNaN(date.getTime()) ? null : date.toISOString();
}

async function saveQuiz() {
  quizSaving.value = true;
  try {
    if (quizForm.editingId) {
      await api.put<Quiz>(`/api/v1/quizzes/${quizForm.editingId}`, {
        title: quizForm.title,
        description: quizForm.description.trim() || null,
        quizKind: quizForm.quizKind,
        durationMinutes: quizForm.durationMinutes,
        easyCount: quizForm.easyCount,
        mediumCount: quizForm.mediumCount,
        hardCount: quizForm.hardCount,
        maxAttempts: quizForm.maxAttempts,
        gradebookWeight: quizForm.gradebookWeight,
        showAnswersAfter: quizForm.showAnswersAfter,
        status: quizForm.status,
        opensAt: toIsoOrNull(quizForm.opensAt),
        closesAt: toIsoOrNull(quizForm.closesAt),
      });
      toast.add({ title: 'Đã cập nhật bài kiểm tra.', color: 'success' });
    } else {
      await api.post<Quiz>('/api/v1/quizzes', {
        classId: quizForm.classId,
        title: quizForm.title,
        description: quizForm.description.trim() || null,
        quizKind: quizForm.quizKind,
        durationMinutes: quizForm.durationMinutes,
        easyCount: quizForm.easyCount,
        mediumCount: quizForm.mediumCount,
        hardCount: quizForm.hardCount,
        maxAttempts: quizForm.maxAttempts,
        gradebookWeight: quizForm.gradebookWeight,
        showAnswersAfter: quizForm.showAnswersAfter,
        status: quizForm.status === 'closed' ? 'draft' : quizForm.status,
        opensAt: toIsoOrNull(quizForm.opensAt),
        closesAt: toIsoOrNull(quizForm.closesAt),
      });
      toast.add({ title: 'Đã tạo bài kiểm tra.', color: 'success' });
    }
    resetQuizForm();
    await loadQuizzes();
  } catch (error) {
    notifyError(error);
  } finally {
    quizSaving.value = false;
  }
}

// --- Preview paper and staff attempt list --------------------------------
const preview = ref<GeneratedPaper | null>(null);
const previewQuizTitle = ref('');
const previewLoading = ref(false);

async function generatePreview(quiz: Quiz) {
  previewLoading.value = true;
  try {
    preview.value = await api.post<GeneratedPaper>(`/api/v1/quizzes/${quiz.id}/generate`);
    previewQuizTitle.value = quiz.title;
  } catch (error) {
    preview.value = null;
    notifyError(error);
  } finally {
    previewLoading.value = false;
  }
}

const attemptSummaries = ref<QuizAttemptSummary[]>([]);
const attemptSummaryTotal = ref(0);
const attemptSummaryPage = ref(1);
const attemptSummaryQuiz = ref<Quiz | null>(null);
const attemptSummariesLoading = ref(false);

async function loadAttemptSummaries(quiz: Quiz) {
  attemptSummaryQuiz.value = quiz;
  attemptSummariesLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(attemptSummaryPage.value),
      perPage: '20',
    });
    const result = await api.getPage<QuizAttemptSummary>(
      `/api/v1/quizzes/${quiz.id}/attempts?${params.toString()}`,
    );
    attemptSummaries.value = result.items;
    attemptSummaryTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    attemptSummaries.value = [];
    attemptSummaryTotal.value = 0;
  } finally {
    attemptSummariesLoading.value = false;
  }
}

const attemptEvents = ref<QuizAttemptEvent[]>([]);
const attemptEventsFor = ref<QuizAttemptSummary | null>(null);
const attemptEventsLoading = ref(false);

async function loadAttemptEvents(summary: QuizAttemptSummary) {
  attemptEventsFor.value = summary;
  attemptEventsLoading.value = true;
  try {
    const result = await api.getPage<QuizAttemptEvent>(
      `/api/v1/quiz-attempts/${summary.id}/events?page=1&perPage=100`,
    );
    attemptEvents.value = result.items;
  } catch (error) {
    attemptEvents.value = [];
    notifyError(error);
  } finally {
    attemptEventsLoading.value = false;
  }
}

// --- Student attempt ------------------------------------------------------
const attempt = ref<QuizAttempt | null>(null);
const attemptLoading = ref(false);
const submitting = ref(false);
const selected = reactive<Record<string, string[]>>({});
const answerTexts = reactive<Record<string, string>>({});

async function startAttempt(quiz: Quiz) {
  attemptLoading.value = true;
  try {
    const started = await api.post<QuizAttempt>(`/api/v1/quizzes/${quiz.id}/attempts`);
    attempt.value = started;
    for (const question of started.questions) {
      selected[question.questionId] = [];
      answerTexts[question.questionId] = '';
    }
    if (started.status === 'submitted') {
      toast.add({ title: 'Bạn đã nộp lượt này rồi, đây là kết quả.', color: 'info' });
    }
  } catch (error) {
    notifyError(error);
  } finally {
    attemptLoading.value = false;
  }
}

function toggleOption(question: PaperQuestion, optionId: string) {
  const current = selected[question.questionId] ?? [];
  if (question.questionType === 'MULTIPLE_CHOICE') {
    selected[question.questionId] = current.includes(optionId)
      ? current.filter((id) => id !== optionId)
      : [...current, optionId];
  } else {
    selected[question.questionId] = [optionId];
  }
}

async function submitAttempt() {
  if (!attempt.value) return;
  const answers: AttemptAnswer[] = attempt.value.questions.map((question) => ({
    questionId: question.questionId,
    selectedOptionIds: selected[question.questionId] ?? [],
    answerText: answerTexts[question.questionId]?.trim() || null,
  }));
  submitting.value = true;
  try {
    attempt.value = await api.post<QuizAttempt>(
      `/api/v1/quiz-attempts/${attempt.value.id}/submit`,
      { answers },
    );
    toast.add({ title: 'Đã nộp bài, hệ thống đã chấm điểm tự động.', color: 'success' });
    await loadQuizzes();
  } catch (error) {
    notifyError(error);
  } finally {
    submitting.value = false;
  }
}

function optionLabel(question: PaperQuestion, optionId: string): string {
  return question.options.find((option) => option.id === optionId)?.label ?? optionId;
}

// Basic integrity reporting while an attempt is in progress:
// tab switch, window blur, fullscreen exit and copy/paste
// attempts are appended to the attempt log for staff review.
// Fire-and-forget with a per-type throttle so one gesture
// (blur + visibilitychange together) does not flood the log;
// the server caps events per attempt and stamps receipt time.
const lastEventAt = new Map<QuizAttemptClientEventType, number>();

function reportIntegrityEvent(eventType: QuizAttemptClientEventType) {
  if (!attempt.value || attempt.value.status !== 'in_progress') return;
  const now = Date.now();
  if (now - (lastEventAt.get(eventType) ?? 0) < 3000) return;
  lastEventAt.set(eventType, now);
  void api
    .post<QuizAttemptEvent>(`/api/v1/quiz-attempts/${attempt.value.id}/events`, { eventType })
    .catch(() => undefined);
}

function onVisibilityChange() {
  if (document.hidden) reportIntegrityEvent('tab_hidden');
}
function onWindowBlur() {
  reportIntegrityEvent('window_blur');
}
function onFullscreenChange() {
  if (!document.fullscreenElement) reportIntegrityEvent('fullscreen_exit');
}
function onCopy() {
  reportIntegrityEvent('copy_attempt');
}
function onPaste() {
  reportIntegrityEvent('paste_attempt');
}

onBeforeUnmount(() => {
  document.removeEventListener('visibilitychange', onVisibilityChange);
  window.removeEventListener('blur', onWindowBlur);
  document.removeEventListener('fullscreenchange', onFullscreenChange);
  document.removeEventListener('copy', onCopy);
  document.removeEventListener('paste', onPaste);
});

onMounted(() => {
  document.addEventListener('visibilitychange', onVisibilityChange);
  window.addEventListener('blur', onWindowBlur);
  document.addEventListener('fullscreenchange', onFullscreenChange);
  document.addEventListener('copy', onCopy);
  document.addEventListener('paste', onPaste);
  void loadSubjects();
  void loadClasses();
  void loadQuestions();
  void loadQuizzes();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Khảo thí & ngân hàng câu hỏi</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Ngân hàng câu hỏi theo môn và độ khó; bài kiểm tra sinh đề ngẫu nhiên đúng cấu trúc
        Dễ/Trung bình/Khó, xáo trộn thứ tự câu và đáp án cho từng học viên, nộp bài chấm điểm
        tự động ngay.
      </p>
    </div>

    <UCard v-if="canReadBank">
      <template #header>
        <h2 class="font-semibold">Ngân hàng câu hỏi</h2>
      </template>
      <div class="space-y-4">
        <div v-if="canWriteBank" class="space-y-3">
          <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
            <UFormField label="Môn học">
              <USelect v-model="questionForm.subjectId" :items="subjectOptions" class="w-full" />
            </UFormField>
            <UFormField label="Chủ đề" hint="Tuỳ chọn">
              <UInput v-model="questionForm.topic" class="w-full" placeholder="Ví dụ: Vòng lặp" />
            </UFormField>
            <UFormField label="Độ khó">
              <USelect
                v-model="questionForm.difficulty"
                :items="[
                  { label: 'Dễ', value: 'EASY' },
                  { label: 'Trung bình', value: 'MEDIUM' },
                  { label: 'Khó', value: 'HARD' },
                ]"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Dạng câu hỏi">
              <USelect
                v-model="questionForm.questionType"
                :items="[
                  { label: 'Trắc nghiệm 1 đáp án', value: 'SINGLE_CHOICE' },
                  { label: 'Trắc nghiệm nhiều đáp án', value: 'MULTIPLE_CHOICE' },
                  { label: 'Đúng/Sai', value: 'TRUE_FALSE' },
                  { label: 'Điền từ ngắn', value: 'SHORT_ANSWER' },
                ]"
                class="w-full"
              />
            </UFormField>
          </div>
          <UFormField
            label="Nội dung câu hỏi"
            hint="Tối đa 5000 ký tự; chèn được công thức LaTeX và đoạn mã dạng văn bản"
          >
            <UTextarea v-model="questionForm.content" class="w-full" :rows="3" />
          </UFormField>
          <div v-if="questionForm.questionType !== 'SHORT_ANSWER'" class="space-y-2">
            <p class="text-sm font-medium">Đáp án (tích ô Đúng cho đáp án đúng)</p>
            <div
              v-for="(option, index) in questionForm.options"
              :key="option.id"
              class="flex items-center gap-2"
            >
              <UBadge color="neutral" variant="soft">{{ option.id.toUpperCase() }}</UBadge>
              <UInput v-model="option.label" class="flex-1" placeholder="Nội dung đáp án" />
              <UCheckbox v-model="option.correct" label="Đúng" />
              <UButton
                v-if="questionForm.options.length > 2"
                size="xs"
                color="error"
                variant="ghost"
                icon="i-lucide-trash-2"
                @click="removeOption(index)"
              />
            </div>
            <UButton
              v-if="questionForm.options.length < 8 && questionForm.questionType !== 'TRUE_FALSE'"
              size="sm"
              variant="soft"
              icon="i-lucide-plus"
              @click="addOption"
            >
              Thêm đáp án
            </UButton>
          </div>
          <UFormField
            v-else
            label="Đáp án chấp nhận"
            hint="Mỗi đáp án một dòng; khi chấm không phân biệt hoa thường và khoảng trắng thừa"
          >
            <UTextarea v-model="questionForm.acceptedAnswers" class="w-full" :rows="3" />
          </UFormField>
          <UFormField label="Lời giải" hint="Tuỳ chọn; hiện cho học viên sau khi nộp nếu bài cho phép xem đáp án">
            <UTextarea v-model="questionForm.explanation" class="w-full" :rows="2" />
          </UFormField>
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Điểm">
              <UInput v-model.number="questionForm.points" type="number" class="w-28" />
            </UFormField>
            <UFormField label="Trạng thái">
              <USelect
                v-model="questionForm.status"
                :items="[
                  { label: 'Đang dùng', value: 'active' },
                  { label: 'Đã lưu trữ (không rút vào đề)', value: 'archived' },
                ]"
                class="w-64"
              />
            </UFormField>
            <UButton icon="i-lucide-save" :loading="questionSaving" @click="saveQuestion">
              {{ questionForm.editingId ? 'Cập nhật câu hỏi' : 'Thêm vào ngân hàng' }}
            </UButton>
            <UButton v-if="questionForm.editingId" variant="ghost" @click="resetQuestionForm">
              Huỷ sửa
            </UButton>
          </div>
        </div>
        <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
          Bạn đang xem ngân hàng ở chế độ chỉ đọc của quản trị trung tâm.
        </p>

        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm câu hỏi">
            <UInput
              v-model="questionSearch"
              class="w-64"
              placeholder="Nội dung hoặc chủ đề"
              @keyup.enter="questionPage = 1; loadQuestions()"
            />
          </UFormField>
          <UFormField label="Môn học">
            <USelect
              v-model="questionSubjectFilter"
              :items="[{ label: 'Tất cả môn', value: '' }, ...subjectOptions]"
              class="w-56"
              @update:model-value="questionPage = 1; loadQuestions()"
            />
          </UFormField>
          <UFormField label="Độ khó">
            <USelect
              v-model="questionDifficultyFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                { label: 'Dễ', value: 'EASY' },
                { label: 'Trung bình', value: 'MEDIUM' },
                { label: 'Khó', value: 'HARD' },
              ]"
              class="w-40"
              @update:model-value="questionPage = 1; loadQuestions()"
            />
          </UFormField>
          <UFormField label="Dạng">
            <USelect
              v-model="questionTypeFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                { label: 'Trắc nghiệm 1 đáp án', value: 'SINGLE_CHOICE' },
                { label: 'Trắc nghiệm nhiều đáp án', value: 'MULTIPLE_CHOICE' },
                { label: 'Đúng/Sai', value: 'TRUE_FALSE' },
                { label: 'Điền từ ngắn', value: 'SHORT_ANSWER' },
              ]"
              class="w-56"
              @update:model-value="questionPage = 1; loadQuestions()"
            />
          </UFormField>
          <UBadge color="neutral" variant="soft">{{ questionTotal }} câu hỏi</UBadge>
        </div>

        <div v-if="questionsLoading && questions.length === 0" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 2" :key="index" class="h-20" />
        </div>
        <p v-else-if="questions.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
          Chưa có câu hỏi nào khớp bộ lọc.
        </p>
        <ul v-else class="space-y-3">
          <li
            v-for="question in questions"
            :key="question.id"
            class="rounded-md border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <div class="flex flex-wrap items-center gap-2">
              <UBadge color="primary" variant="soft">
                {{ DIFFICULTY_LABELS[question.difficulty] }}
              </UBadge>
              <UBadge color="neutral" variant="soft">
                {{ TYPE_LABELS[question.questionType] }}
              </UBadge>
              <UBadge v-if="question.status === 'archived'" color="warning" variant="soft">
                Đã lưu trữ
              </UBadge>
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ question.subjectName }}<span v-if="question.topic"> · {{ question.topic }}</span>
                · {{ question.points }} điểm
              </span>
            </div>
            <p class="mt-2 whitespace-pre-wrap text-sm font-medium">{{ question.content }}</p>
            <ul v-if="question.options.length" class="mt-1 space-y-0.5 text-sm">
              <li v-for="option in question.options" :key="option.id">
                <span
                  :class="
                    question.correctOptionIds.includes(option.id)
                      ? 'font-semibold text-success'
                      : ''
                  "
                >
                  {{ option.id.toUpperCase() }}. {{ option.label }}
                  <span v-if="question.correctOptionIds.includes(option.id)">✓</span>
                </span>
              </li>
            </ul>
            <p v-if="question.acceptedAnswers.length" class="mt-1 text-sm">
              Đáp án chấp nhận: {{ question.acceptedAnswers.join(' / ') }}
            </p>
            <div v-if="canWriteBank && (isManager || question.mine)" class="mt-2 flex gap-2">
              <UButton size="xs" variant="soft" icon="i-lucide-pencil" @click="editQuestion(question)">
                Sửa
              </UButton>
              <UButton
                size="xs"
                color="error"
                variant="soft"
                icon="i-lucide-trash-2"
                @click="deleteQuestion(question)"
              >
                Xoá
              </UButton>
            </div>
          </li>
        </ul>
        <UPagination
          v-if="questionTotal > questionPerPage"
          v-model:page="questionPage"
          :total="questionTotal"
          :items-per-page="questionPerPage"
          @update:page="loadQuestions"
        />
      </div>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Bài kiểm tra</h2>
      </template>
      <div class="space-y-4">
        <div v-if="canWriteQuiz" class="space-y-3">
          <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
            <UFormField label="Lớp học" hint="Môn lấy theo khoá học của lớp">
              <USelect
                v-model="quizForm.classId"
                :items="quizClassOptions"
                class="w-full"
                :disabled="Boolean(quizForm.editingId)"
              />
            </UFormField>
            <UFormField label="Tiêu đề">
              <UInput v-model="quizForm.title" class="w-full" placeholder="Ví dụ: Kiểm tra 15 phút vòng lặp" />
            </UFormField>
            <UFormField label="Loại bài">
              <USelect
                v-model="quizForm.quizKind"
                :items="[
                  { label: 'Kiểm tra nhanh', value: 'quick' },
                  { label: 'Giữa kỳ', value: 'midterm' },
                  { label: 'Cuối module', value: 'final_module' },
                ]"
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Số câu Dễ">
              <UInput v-model.number="quizForm.easyCount" type="number" class="w-24" />
            </UFormField>
            <UFormField label="Số câu Trung bình">
              <UInput v-model.number="quizForm.mediumCount" type="number" class="w-28" />
            </UFormField>
            <UFormField label="Số câu Khó">
              <UInput v-model.number="quizForm.hardCount" type="number" class="w-24" />
            </UFormField>
            <UFormField label="Thời gian (phút)">
              <UInput v-model.number="quizForm.durationMinutes" type="number" class="w-28" />
            </UFormField>
            <UFormField label="Số lượt làm tối đa">
              <UInput v-model.number="quizForm.maxAttempts" type="number" class="w-28" />
            </UFormField>
            <UFormField label="Hệ số sổ điểm" hint="Trọng số trong sổ điểm lớp">
              <UInput v-model.number="quizForm.gradebookWeight" type="number" class="w-28" />
            </UFormField>
            <UFormField label="Trạng thái">
              <USelect
                v-model="quizForm.status"
                :items="[
                  { label: 'Bản nháp', value: 'draft' },
                  { label: 'Đang mở cho học viên', value: 'published' },
                  { label: 'Đã đóng', value: 'closed' },
                ]"
                class="w-56"
              />
            </UFormField>
            <USwitch
              v-model="quizForm.showAnswersAfter"
              label="Cho xem đáp án và lời giải sau khi nộp"
            />
          </div>
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Mở từ" hint="Tuỳ chọn">
              <UInput v-model="quizForm.opensAt" type="datetime-local" class="w-56" />
            </UFormField>
            <UFormField label="Đóng lúc" hint="Tuỳ chọn">
              <UInput v-model="quizForm.closesAt" type="datetime-local" class="w-56" />
            </UFormField>
            <UButton icon="i-lucide-save" :loading="quizSaving" @click="saveQuiz">
              {{ quizForm.editingId ? 'Cập nhật bài kiểm tra' : 'Tạo bài kiểm tra' }}
            </UButton>
            <UButton v-if="quizForm.editingId" variant="ghost" @click="resetQuizForm">
              Huỷ sửa
            </UButton>
          </div>
        </div>

        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Lọc trạng thái">
            <USelect
              v-model="quizStatusFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                { label: 'Bản nháp', value: 'draft' },
                { label: 'Đang mở cho học viên', value: 'published' },
                { label: 'Đã đóng', value: 'closed' },
              ]"
              class="w-56"
              @update:model-value="quizPage = 1; loadQuizzes()"
            />
          </UFormField>
          <UBadge color="neutral" variant="soft">{{ quizTotal }} bài kiểm tra</UBadge>
        </div>

        <div v-if="quizzesLoading && quizzes.length === 0" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 2" :key="index" class="h-20" />
        </div>
        <p v-else-if="quizzes.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
          Chưa có bài kiểm tra nào.
        </p>
        <ul v-else class="space-y-3">
          <li
            v-for="quiz in quizzes"
            :key="quiz.id"
            class="rounded-md border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-medium">{{ quiz.title }}</span>
              <UBadge color="primary" variant="soft">{{ KIND_LABELS[quiz.quizKind] }}</UBadge>
              <UBadge
                :color="quiz.status === 'published' ? 'success' : 'neutral'"
                variant="soft"
              >
                {{ STATUS_LABELS[quiz.status] }}
              </UBadge>
            </div>
            <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
              Lớp {{ quiz.classCode }} · {{ quiz.subjectName }} · {{ quiz.totalQuestions }} câu
              ({{ quiz.easyCount }} Dễ / {{ quiz.mediumCount }} Trung bình / {{ quiz.hardCount }}
              Khó) · {{ quiz.durationMinutes }} phút · tối đa {{ quiz.maxAttempts }} lượt · hệ số
              sổ điểm {{ quiz.gradebookWeight }}
              <span v-if="quiz.opensAt"> · mở {{ formatDateTime(quiz.opensAt) }}</span>
              <span v-if="quiz.closesAt"> · đóng {{ formatDateTime(quiz.closesAt) }}</span>
              <span v-if="!isStudent"> · {{ quiz.attemptCount }} lượt đã bắt đầu</span>
              <span v-if="isStudent"> · bạn đã dùng {{ quiz.myAttemptCount }}/{{ quiz.maxAttempts }} lượt</span>
            </p>
            <div class="mt-2 flex flex-wrap gap-2">
              <UButton
                v-if="canWriteQuiz"
                size="xs"
                variant="soft"
                icon="i-lucide-pencil"
                @click="editQuiz(quiz)"
              >
                Sửa
              </UButton>
              <UButton
                v-if="canGenerate"
                size="xs"
                variant="soft"
                icon="i-lucide-dices"
                :loading="previewLoading"
                @click="generatePreview(quiz)"
              >
                Sinh đề mẫu
              </UButton>
              <UButton
                v-if="canSeeAttempts"
                size="xs"
                variant="soft"
                icon="i-lucide-list-checks"
                @click="attemptSummaryPage = 1; loadAttemptSummaries(quiz)"
              >
                Lượt làm bài
              </UButton>
              <UButton
                v-if="isStudent"
                size="xs"
                icon="i-lucide-play"
                :loading="attemptLoading"
                @click="startAttempt(quiz)"
              >
                Vào làm bài
              </UButton>
            </div>
          </li>
        </ul>
        <UPagination
          v-if="quizTotal > quizPerPage"
          v-model:page="quizPage"
          :total="quizTotal"
          :items-per-page="quizPerPage"
          @update:page="loadQuizzes"
        />

        <div
          v-if="preview"
          class="rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <h3 class="font-semibold">
            Đề mẫu: {{ previewQuizTitle }} ({{ preview.totalQuestions }} câu, tối đa
            {{ preview.maxScore }} điểm)
          </h3>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Mỗi lần sinh là một đề ngẫu nhiên khác nhau; đề của từng học viên cũng được xáo trộn
            riêng khi bắt đầu lượt làm bài.
          </p>
          <ol class="mt-3 space-y-3">
            <li v-for="(question, index) in preview.questions" :key="question.questionId">
              <p class="text-sm font-medium">
                Câu {{ index + 1 }} ({{ DIFFICULTY_LABELS[question.difficulty] }},
                {{ question.points }} điểm): {{ question.content }}
              </p>
              <ul class="mt-1 space-y-0.5 text-sm">
                <li v-for="option in question.options" :key="option.id">
                  <span
                    :class="
                      question.correctOptionIds?.includes(option.id)
                        ? 'font-semibold text-success'
                        : ''
                    "
                  >
                    {{ option.label }}
                    <span v-if="question.correctOptionIds?.includes(option.id)">✓</span>
                  </span>
                </li>
              </ul>
              <p v-if="question.acceptedAnswers?.length" class="mt-1 text-sm">
                Đáp án chấp nhận: {{ question.acceptedAnswers.join(' / ') }}
              </p>
            </li>
          </ol>
        </div>

        <div
          v-if="attemptSummaryQuiz"
          class="rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <h3 class="font-semibold">Lượt làm bài: {{ attemptSummaryQuiz.title }}</h3>
          <div v-if="attemptSummariesLoading" class="mt-3 space-y-2" aria-busy="true">
            <USkeleton class="h-16" />
          </div>
          <p
            v-else-if="attemptSummaries.length === 0"
            class="mt-2 text-sm text-neutral-500 dark:text-neutral-400"
          >
            Chưa có học viên nào bắt đầu làm bài này.
          </p>
          <ul v-else class="mt-3 space-y-2">
            <li
              v-for="summary in attemptSummaries"
              :key="summary.id"
              class="flex flex-wrap items-center gap-2 text-sm"
            >
              <span class="font-medium">{{ summary.studentName }}</span>
              <UBadge color="neutral" variant="soft">Lượt {{ summary.attemptNumber }}</UBadge>
              <UBadge
                :color="summary.status === 'submitted' ? 'success' : 'warning'"
                variant="soft"
              >
                {{
                  summary.status === 'submitted'
                    ? 'Đã nộp'
                    : summary.status === 'expired'
                      ? 'Hết giờ'
                      : 'Đang làm'
                }}
              </UBadge>
              <span v-if="summary.score !== null">
                {{ summary.score }}/{{ summary.maxScore }} điểm · đúng
                {{ summary.correctCount }}/{{ summary.totalQuestions }} câu
              </span>
              <UBadge v-if="summary.submittedLate" color="warning" variant="soft">
                Nộp muộn
              </UBadge>
              <UBadge v-if="summary.tabSwitchCount > 0" color="error" variant="soft">
                Chuyển tab {{ summary.tabSwitchCount }} lần
              </UBadge>
              <span class="text-neutral-500 dark:text-neutral-400">
                bắt đầu {{ formatDateTime(summary.startedAt) }}
              </span>
              <UButton
                v-if="summary.integrityEventCount > 0"
                size="xs"
                variant="soft"
                icon="i-lucide-scroll-text"
                @click="loadAttemptEvents(summary)"
              >
                Nhật ký ({{ summary.integrityEventCount }})
              </UButton>
            </li>
          </ul>
          <UPagination
            v-if="attemptSummaryTotal > 20"
            v-model:page="attemptSummaryPage"
            :total="attemptSummaryTotal"
            :items-per-page="20"
            class="mt-3"
            @update:page="attemptSummaryQuiz && loadAttemptSummaries(attemptSummaryQuiz)"
          />
          <div
            v-if="attemptEventsFor"
            class="mt-4 rounded-md border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <h4 class="text-sm font-semibold">
              Nhật ký toàn vẹn — {{ attemptEventsFor.studentName }} (lượt
              {{ attemptEventsFor.attemptNumber }})
            </h4>
            <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
              Nhật ký chỉ ghi nhận để giáo viên xem xét, không tự trừ điểm.
            </p>
            <div v-if="attemptEventsLoading" class="mt-2 space-y-2" aria-busy="true">
              <USkeleton class="h-12" />
            </div>
            <ul v-else class="mt-2 space-y-1 text-sm">
              <li v-for="event in attemptEvents" :key="event.id" class="flex flex-wrap gap-2">
                <UBadge :color="event.source === 'server' ? 'warning' : 'error'" variant="soft">
                  {{ EVENT_LABELS[event.eventType] }}
                </UBadge>
                <span class="text-neutral-500 dark:text-neutral-400">
                  {{ formatDateTime(event.occurredAt) }}
                </span>
                <span v-if="event.detail">{{ event.detail }}</span>
              </li>
            </ul>
          </div>
        </div>
      </div>
    </UCard>

    <UCard v-if="attempt">
      <template #header>
        <h2 class="font-semibold">{{ attempt.quizTitle }} — lượt {{ attempt.attemptNumber }}</h2>
      </template>
      <div class="space-y-4">
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          {{ attempt.totalQuestions }} câu · tối đa {{ attempt.maxScore }} điểm · hạn nộp
          {{ formatDateTime(attempt.deadlineAt) }}
        </p>
        <UAlert
          v-if="attempt.status === 'in_progress'"
          color="warning"
          variant="soft"
          icon="i-lucide-shield-alert"
          title="Đang ghi nhận toàn vẹn bài thi"
          description="Hệ thống ghi lại việc chuyển tab, rời cửa sổ, thoát toàn màn hình và sao chép/dán trong lúc làm bài để giáo viên xem xét. Mỗi học viên chỉ làm một bài kiểm tra tại một thời điểm."
        />
        <div
          v-if="attempt.status === 'submitted'"
          class="rounded-md border border-success/40 bg-success/10 p-3"
        >
          <p class="font-semibold">
            Kết quả: {{ attempt.score }}/{{ attempt.maxScore }} điểm · đúng
            {{ attempt.correctCount }}/{{ attempt.totalQuestions }} câu
          </p>
          <p v-if="attempt.submittedLate" class="mt-1 text-sm">
            Bạn đã nộp muộn {{ attempt.lateSeconds }} giây sau hạn (trong thời gian ân hạn);
            điểm vẫn được ghi vào sổ điểm lớp.
          </p>
          <p v-if="!attempt.showAnswersAfter" class="mt-1 text-sm">
            Bài này không cho xem đáp án sau khi nộp.
          </p>
        </div>
        <ol class="space-y-4">
          <li v-for="(question, index) in attempt.questions" :key="question.questionId">
            <p class="font-medium">
              Câu {{ index + 1 }} ({{ DIFFICULTY_LABELS[question.difficulty] }},
              {{ question.points }} điểm): {{ question.content }}
              <UBadge
                v-if="question.correct !== null"
                :color="question.correct ? 'success' : 'error'"
                variant="soft"
                class="ml-2"
              >
                {{ question.correct ? 'Đúng' : 'Sai' }}
              </UBadge>
            </p>
            <div v-if="question.options.length" class="mt-2 space-y-1">
              <label
                v-for="option in question.options"
                :key="option.id"
                class="flex cursor-pointer items-center gap-2 text-sm"
              >
                <input
                  :type="question.questionType === 'MULTIPLE_CHOICE' ? 'checkbox' : 'radio'"
                  :name="`question-${question.questionId}`"
                  :checked="
                    attempt.status === 'submitted'
                      ? (question.selectedOptionIds ?? []).includes(option.id)
                      : (selected[question.questionId] ?? []).includes(option.id)
                  "
                  :disabled="attempt.status !== 'in_progress'"
                  @change="toggleOption(question, option.id)"
                />
                <span
                  :class="
                    question.correctOptionIds?.includes(option.id)
                      ? 'font-semibold text-success'
                      : ''
                  "
                >
                  {{ option.label }}
                  <span v-if="question.correctOptionIds?.includes(option.id)">✓ đáp án đúng</span>
                </span>
              </label>
            </div>
            <UInput
              v-else
              v-model="answerTexts[question.questionId]"
              class="mt-2 w-full max-w-md"
              placeholder="Nhập câu trả lời ngắn"
              :disabled="attempt.status !== 'in_progress'"
            />
            <p
              v-if="attempt.status === 'submitted' && question.acceptedAnswers?.length"
              class="mt-1 text-sm"
            >
              Đáp án đúng: {{ question.acceptedAnswers.join(' / ') }}
            </p>
            <p
              v-if="attempt.status === 'submitted' && question.correctOptionIds?.length"
              class="mt-1 text-sm text-neutral-500 dark:text-neutral-400"
            >
              Bạn đã chọn:
              {{
                (question.selectedOptionIds ?? [])
                  .map((id) => optionLabel(question, id))
                  .join(', ') || '(bỏ trống)'
              }}
            </p>
            <p v-if="question.explanation" class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
              Lời giải: {{ question.explanation }}
            </p>
          </li>
        </ol>
        <UButton
          v-if="attempt.status === 'in_progress'"
          icon="i-lucide-send"
          :loading="submitting"
          @click="submitAttempt"
        >
          Nộp bài và chấm điểm
        </UButton>
      </div>
    </UCard>
  </div>
</template>
