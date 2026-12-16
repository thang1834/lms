<script setup lang="ts">
import type {
  Assignment,
  Class,
  ClassQuestion,
  CourseLessons,
  QuestionDetail,
} from '@lms/api-client';

// Class Q&A / discussions (phase 4, issue #8). Anyone in scope
// asks and answers; the question author or a moderator (manager
// center-wide, teacher own class) accepts an answer, pins and
// closes. A TA answers in the assisted class but never moderates:
// TA verify-answer is still an open owner decision, so the UI
// hides those actions and the backend refuses them. No realtime
// push or notification sending yet.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const MANAGER_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'];
const isManager = computed(() => MANAGER_ROLES.some((role) => auth.roles.includes(role)));
const isTeacher = computed(() => auth.roles.includes('TEACHER'));
// The backend also checks the teacher is assigned to this class;
// the buttons below may show for a teacher of another class only
// when they also hold a manager role, otherwise the class picker
// already limits them to their own classes.
const canModerate = computed(() => isManager.value || isTeacher.value);
const myUserId = computed(() => auth.user?.id ?? '');

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(new Date(value));
}

const STATUS_LABELS: Record<string, string> = {
  open: 'Đang mở',
  answered: 'Đã có câu trả lời được chấp nhận',
  closed: 'Đã đóng',
};
function statusLabel(status: string): string {
  return STATUS_LABELS[status] ?? status;
}
function statusColor(status: string): 'success' | 'neutral' | 'warning' {
  if (status === 'answered') return 'success';
  if (status === 'closed') return 'neutral';
  return 'warning';
}

// --- Class picker ----------------------------------------------------
const classes = ref<Class[]>([]);
const selectedClassId = ref('');
const loading = ref(true);
const loadError = ref<string | null>(null);
const classOptions = computed(() =>
  classes.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);

async function loadClasses() {
  loading.value = true;
  loadError.value = null;
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
    if (classes.value.length > 0 && !selectedClassId.value) {
      selectedClassId.value = classes.value[0]!.id;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

// --- Question list ---------------------------------------------------
const questions = ref<ClassQuestion[]>([]);
const questionPage = ref(1);
const questionPerPage = ref(20);
const questionTotal = ref(0);
const statusFilter = ref('');
const questionsLoading = ref(false);
const STATUS_FILTER_OPTIONS = [
  { label: 'Tất cả trạng thái', value: '' },
  { label: 'Đang mở', value: 'open' },
  { label: 'Đã có câu trả lời được chấp nhận', value: 'answered' },
  { label: 'Đã đóng', value: 'closed' },
];

async function loadQuestions() {
  questions.value = [];
  if (!selectedClassId.value) return;
  questionsLoading.value = true;
  try {
    const status = statusFilter.value ? `&status=${statusFilter.value}` : '';
    const result = await api.getPage<ClassQuestion>(
      `/api/v1/classes/${selectedClassId.value}/questions?page=${questionPage.value}&perPage=${questionPerPage.value}${status}`,
    );
    questions.value = result.items;
    questionTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    questionsLoading.value = false;
  }
}

// --- Ask a question --------------------------------------------------
const askOpen = ref(false);
const asking = ref(false);
const askForm = reactive({
  title: '',
  body: '',
  lessonId: '',
  lessonTimestampSeconds: '',
  assignmentId: '',
});
// Optional question context for the staff inbox: a lesson of the
// class course (with video timestamp) and/or a class assignment.
const contextLessons = ref<{ label: string; value: string }[]>([]);
const contextAssignments = ref<{ label: string; value: string }[]>([]);

async function loadQuestionContext() {
  contextLessons.value = [];
  contextAssignments.value = [];
  const currentClass = classes.value.find((item) => item.id === selectedClassId.value);
  if (!currentClass) return;
  try {
    const [lessons, assignments] = await Promise.all([
      api.get<CourseLessons>(`/api/v1/courses/${currentClass.courseId}/lessons`),
      api.getPage<Assignment>(
        `/api/v1/classes/${currentClass.id}/assignments?page=1&perPage=100`,
      ),
    ]);
    contextLessons.value = lessons.lessons
      .filter((lesson) => lesson.status === 'published')
      .map((lesson) => ({ label: lesson.title, value: lesson.id }));
    contextAssignments.value = assignments.items
      .filter((assignment) => assignment.status === 'published')
      .map((assignment) => ({ label: assignment.title, value: assignment.id }));
  } catch {
    // Context is optional; asking without it still works.
  }
}

async function askQuestion() {
  if (!selectedClassId.value) return;
  asking.value = true;
  try {
    const timestamp = askForm.lessonTimestampSeconds.trim();
    const created = await api.post<ClassQuestion>(
      `/api/v1/classes/${selectedClassId.value}/questions`,
      {
        title: askForm.title,
        body: askForm.body,
        ...(askForm.lessonId ? { lessonId: askForm.lessonId } : {}),
        ...(askForm.lessonId && timestamp
          ? { lessonTimestampSeconds: Number(timestamp) }
          : {}),
        ...(askForm.assignmentId ? { assignmentId: askForm.assignmentId } : {}),
      },
    );
    toast.add({ title: 'Đã đăng câu hỏi cho lớp.', color: 'success' });
    askOpen.value = false;
    Object.assign(askForm, {
      title: '',
      body: '',
      lessonId: '',
      lessonTimestampSeconds: '',
      assignmentId: '',
    });
    questionPage.value = 1;
    await loadQuestions();
    await openQuestion(created.id);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    asking.value = false;
  }
}

// --- Question detail + answers ---------------------------------------
const detail = ref<QuestionDetail | null>(null);
const detailLoading = ref(false);
const answerBody = ref('');
const answering = ref(false);
const actingId = ref('');

const isQuestionAuthor = computed(
  () => detail.value !== null && detail.value.question.authorId === myUserId.value,
);
const canAccept = computed(() => isQuestionAuthor.value || canModerate.value);

async function openQuestion(questionId: string) {
  detailLoading.value = true;
  try {
    detail.value = await api.get<QuestionDetail>(`/api/v1/questions/${questionId}`);
    answerBody.value = '';
    cancelEditQuestion();
    editingAnswerId.value = '';
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    detailLoading.value = false;
  }
}

async function refreshDetail() {
  if (!detail.value) return;
  detail.value = await api.get<QuestionDetail>(`/api/v1/questions/${detail.value.question.id}`);
}

async function postAnswer() {
  if (!detail.value) return;
  answering.value = true;
  try {
    detail.value = await api.post<QuestionDetail>(
      `/api/v1/questions/${detail.value.question.id}/answers`,
      { body: answerBody.value },
    );
    answerBody.value = '';
    toast.add({ title: 'Đã đăng câu trả lời.', color: 'success' });
    await loadQuestions();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    answering.value = false;
  }
}

async function acceptAnswer(answerId: string | null) {
  if (!detail.value) return;
  actingId.value = answerId ?? 'unaccept';
  try {
    detail.value = await api.post<QuestionDetail>(
      `/api/v1/questions/${detail.value.question.id}/accept-answer`,
      { answerId },
    );
    toast.add({
      title: answerId
        ? 'Đã chấp nhận câu trả lời này.'
        : 'Đã bỏ chấp nhận câu trả lời, câu hỏi mở lại.',
      color: 'success',
    });
    await loadQuestions();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    actingId.value = '';
  }
}

// --- Edit own question / answer --------------------------------------
const editingQuestion = ref(false);
const editQuestionForm = reactive({ title: '', body: '' });
const savingQuestion = ref(false);

function startEditQuestion() {
  if (!detail.value) return;
  Object.assign(editQuestionForm, {
    title: detail.value.question.title,
    body: detail.value.question.body,
  });
  editingQuestion.value = true;
}
function cancelEditQuestion() {
  editingQuestion.value = false;
}
async function saveQuestion() {
  if (!detail.value) return;
  savingQuestion.value = true;
  try {
    await api.put<ClassQuestion>(`/api/v1/questions/${detail.value.question.id}`, {
      title: editQuestionForm.title,
      body: editQuestionForm.body,
    });
    toast.add({ title: 'Đã cập nhật câu hỏi.', color: 'success' });
    editingQuestion.value = false;
    await refreshDetail();
    await loadQuestions();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingQuestion.value = false;
  }
}

const editingAnswerId = ref('');
const editAnswerBody = ref('');
const savingAnswer = ref(false);

function startEditAnswer(answerId: string, body: string) {
  editingAnswerId.value = answerId;
  editAnswerBody.value = body;
}
async function saveAnswer() {
  if (!editingAnswerId.value) return;
  savingAnswer.value = true;
  try {
    detail.value = await api.put<QuestionDetail>(`/api/v1/answers/${editingAnswerId.value}`, {
      body: editAnswerBody.value,
    });
    toast.add({ title: 'Đã cập nhật câu trả lời.', color: 'success' });
    editingAnswerId.value = '';
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingAnswer.value = false;
  }
}

// --- Moderation + deletion -------------------------------------------
async function moderateQuestion(body: { isPinned?: boolean; status?: string }, message: string) {
  if (!detail.value) return;
  actingId.value = 'moderate';
  try {
    await api.put<ClassQuestion>(`/api/v1/questions/${detail.value.question.id}`, body);
    toast.add({ title: message, color: 'success' });
    await refreshDetail();
    await loadQuestions();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    actingId.value = '';
  }
}

async function deleteQuestion() {
  if (!detail.value) return;
  actingId.value = 'delete-question';
  try {
    await api.delete(`/api/v1/questions/${detail.value.question.id}`);
    toast.add({ title: 'Đã xoá câu hỏi.', color: 'success' });
    detail.value = null;
    await loadQuestions();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    actingId.value = '';
  }
}

async function deleteAnswer(answerId: string) {
  actingId.value = answerId;
  try {
    await api.delete(`/api/v1/answers/${answerId}`);
    toast.add({ title: 'Đã xoá câu trả lời.', color: 'success' });
    await refreshDetail();
    await loadQuestions();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    actingId.value = '';
  }
}

watch(selectedClassId, async () => {
  questionPage.value = 1;
  detail.value = null;
  askForm.lessonId = '';
  askForm.assignmentId = '';
  await Promise.all([loadQuestions(), loadQuestionContext()]);
});
watch([questionPage, questionPerPage], loadQuestions);
watch(statusFilter, async () => {
  questionPage.value = 1;
  await loadQuestions();
});
onMounted(loadClasses);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hỏi đáp lớp học</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Đặt câu hỏi trong lớp, trả lời cho nhau và chấp nhận câu trả lời đúng nhất. Câu hỏi ghim
        hiện đầu danh sách; giáo viên và quản lý có thể đóng câu hỏi đã giải quyết xong.
      </p>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadClasses">Thử lại</UButton>
      </template>
    </UAlert>

    <div v-if="loading" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UCard v-else-if="classes.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-messages-square" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Chưa có lớp học nào trong phạm vi của bạn</p>
      </div>
    </UCard>

    <template v-else>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Lớp học" class="min-w-72 flex-1">
          <USelect v-model="selectedClassId" :items="classOptions" class="w-full" />
        </UFormField>
        <UButton icon="i-lucide-plus" @click="askOpen = !askOpen">Đặt câu hỏi mới</UButton>
      </div>

      <!-- Ask form -->
      <UCard v-if="askOpen">
        <form class="grid gap-4" @submit.prevent="askQuestion">
          <UFormField label="Tiêu đề câu hỏi">
            <UInput
              v-model="askForm.title"
              required
              maxlength="200"
              class="w-full"
              placeholder="Ví dụ: Bài 3 phần vòng lặp chưa hiểu chỗ nào?"
            />
          </UFormField>
          <UFormField label="Nội dung chi tiết">
            <UTextarea
              v-model="askForm.body"
              required
              class="w-full"
              :rows="4"
              placeholder="Mô tả rõ chỗ chưa hiểu, đã thử cách nào rồi…"
            />
          </UFormField>
          <div class="grid gap-4 md:grid-cols-3">
            <UFormField label="Bài giảng liên quan (không bắt buộc)">
              <USelect
                v-model="askForm.lessonId"
                :items="[{ label: 'Không gắn bài giảng', value: '' }, ...contextLessons]"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Mốc video (giây)">
              <UInput
                v-model="askForm.lessonTimestampSeconds"
                type="number"
                min="0"
                class="w-full"
                placeholder="Ví dụ: 125"
                :disabled="!askForm.lessonId"
              />
            </UFormField>
            <UFormField label="Bài tập liên quan (không bắt buộc)">
              <USelect
                v-model="askForm.assignmentId"
                :items="[{ label: 'Không gắn bài tập', value: '' }, ...contextAssignments]"
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" icon="i-lucide-send" :loading="asking">Đăng câu hỏi</UButton>
            <UButton variant="soft" color="neutral" @click="askOpen = false">Huỷ</UButton>
          </div>
        </form>
      </UCard>

      <!-- Question list -->
      <section class="space-y-3">
        <div class="flex flex-wrap items-end justify-between gap-3">
          <h2 class="text-lg font-semibold">Câu hỏi của lớp</h2>
          <div class="flex items-end gap-3">
            <UFormField label="Trạng thái">
              <USelect v-model="statusFilter" :items="STATUS_FILTER_OPTIONS" class="w-64" />
            </UFormField>
            <UFormField label="Số dòng">
              <USelect
                v-model="questionPerPage"
                :items="[
                  { label: '20 / trang', value: 20 },
                  { label: '50 / trang', value: 50 },
                  { label: '100 / trang', value: 100 },
                ]"
                class="w-32"
              />
            </UFormField>
          </div>
        </div>
        <div v-if="questionsLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UCard v-else-if="questions.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-messages-square" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Lớp chưa có câu hỏi nào</p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Đặt câu hỏi đầu tiên cho lớp bằng nút phía trên.
            </p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Câu hỏi</th>
                    <th class="px-4 py-3 font-medium">Người hỏi</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th class="px-4 py-3 font-medium">Câu trả lời</th>
                    <th class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="question in questions"
                    :key="question.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                    :class="
                      detail?.question.id === question.id
                        ? 'bg-primary-50 dark:bg-primary-950/40'
                        : ''
                    "
                  >
                    <td class="px-4 py-3">
                      <div class="flex items-center gap-1 font-medium">
                        <UIcon
                          v-if="question.isPinned"
                          name="i-lucide-pin"
                          class="size-4 text-primary-600 dark:text-primary-400"
                          aria-label="Đã ghim"
                        />
                        {{ question.title }}
                      </div>
                      <div class="text-neutral-500 dark:text-neutral-400">
                        {{ formatDateTime(question.createdAt) }}
                      </div>
                    </td>
                    <td class="px-4 py-3">{{ question.authorName }}</td>
                    <td class="px-4 py-3">
                      <UBadge :color="statusColor(question.status)" variant="soft">
                        {{ statusLabel(question.status) }}
                      </UBadge>
                    </td>
                    <td class="px-4 py-3">{{ question.answerCount }}</td>
                    <td class="px-4 py-3">
                      <UButton size="sm" variant="soft" @click="openQuestion(question.id)">
                        Xem thảo luận
                      </UButton>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="questionPage"
              :total="questionTotal"
              :items-per-page="questionPerPage"
            />
          </div>
        </template>
      </section>

      <!-- Question detail -->
      <section v-if="detailLoading" class="space-y-2" aria-busy="true">
        <USkeleton class="h-32" />
      </section>
      <section v-else-if="detail" class="space-y-4">
        <UCard>
          <div class="space-y-3">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div>
                <h2 class="flex items-center gap-2 text-lg font-semibold">
                  <UIcon
                    v-if="detail.question.isPinned"
                    name="i-lucide-pin"
                    class="size-5 text-primary-600 dark:text-primary-400"
                    aria-label="Đã ghim"
                  />
                  {{ detail.question.title }}
                </h2>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  {{ detail.question.authorName }} ·
                  {{ formatDateTime(detail.question.createdAt) }} ·
                  {{ detail.question.classCode }} — {{ detail.question.className }}
                  <span v-if="detail.question.lessonTitle">
                    · Bài giảng {{ detail.question.lessonTitle }}
                    <span v-if="detail.question.lessonTimestampSeconds !== null">
                      tại {{ detail.question.lessonTimestampSeconds }} giây
                    </span>
                  </span>
                  <span v-if="detail.question.assignmentTitle">
                    · Bài tập {{ detail.question.assignmentTitle }}
                  </span>
                </p>
              </div>
              <UBadge :color="statusColor(detail.question.status)" variant="soft">
                {{ statusLabel(detail.question.status) }}
              </UBadge>
            </div>

            <form v-if="editingQuestion" class="grid gap-3" @submit.prevent="saveQuestion">
              <UFormField label="Tiêu đề câu hỏi">
                <UInput v-model="editQuestionForm.title" required maxlength="200" class="w-full" />
              </UFormField>
              <UFormField label="Nội dung chi tiết">
                <UTextarea v-model="editQuestionForm.body" required class="w-full" :rows="4" />
              </UFormField>
              <div class="flex gap-2">
                <UButton type="submit" icon="i-lucide-save" :loading="savingQuestion">
                  Lưu câu hỏi
                </UButton>
                <UButton variant="soft" color="neutral" @click="cancelEditQuestion">Huỷ</UButton>
              </div>
            </form>
            <p v-else class="whitespace-pre-wrap">{{ detail.question.body }}</p>

            <div class="flex flex-wrap gap-2">
              <UButton
                v-if="isQuestionAuthor && detail.question.status === 'open' && !editingQuestion"
                size="sm"
                variant="soft"
                color="neutral"
                icon="i-lucide-pencil"
                @click="startEditQuestion"
              >
                Sửa câu hỏi
              </UButton>
              <template v-if="canModerate">
                <UButton
                  size="sm"
                  variant="soft"
                  color="neutral"
                  :icon="detail.question.isPinned ? 'i-lucide-pin-off' : 'i-lucide-pin'"
                  :loading="actingId === 'moderate'"
                  @click="
                    moderateQuestion(
                      { isPinned: !detail.question.isPinned },
                      detail.question.isPinned ? 'Đã bỏ ghim câu hỏi.' : 'Đã ghim câu hỏi.',
                    )
                  "
                >
                  {{ detail.question.isPinned ? 'Bỏ ghim' : 'Ghim câu hỏi' }}
                </UButton>
                <UButton
                  v-if="detail.question.status !== 'closed'"
                  size="sm"
                  variant="soft"
                  color="neutral"
                  icon="i-lucide-lock"
                  :loading="actingId === 'moderate'"
                  @click="moderateQuestion({ status: 'closed' }, 'Đã đóng câu hỏi.')"
                >
                  Đóng câu hỏi
                </UButton>
                <UButton
                  v-else
                  size="sm"
                  variant="soft"
                  color="neutral"
                  icon="i-lucide-lock-open"
                  :loading="actingId === 'moderate'"
                  @click="moderateQuestion({ status: 'open' }, 'Đã mở lại câu hỏi.')"
                >
                  Mở lại câu hỏi
                </UButton>
              </template>
              <UButton
                v-if="isQuestionAuthor || canModerate"
                size="sm"
                variant="soft"
                color="error"
                icon="i-lucide-trash-2"
                :loading="actingId === 'delete-question'"
                @click="deleteQuestion"
              >
                Xoá câu hỏi
              </UButton>
            </div>
          </div>
        </UCard>

        <!-- Answers -->
        <div class="space-y-3">
          <h3 class="font-semibold">Câu trả lời ({{ detail.answers.length }})</h3>
          <UCard v-if="detail.answers.length === 0">
            <p class="py-4 text-center text-sm text-neutral-500 dark:text-neutral-400">
              Chưa có câu trả lời nào. Hãy là người đầu tiên giải đáp.
            </p>
          </UCard>
          <UCard
            v-for="answer in detail.answers"
            :key="answer.id"
            :class="answer.isAccepted ? 'ring-2 ring-success-500/60' : ''"
          >
            <div class="space-y-2">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <p class="text-sm">
                  <span class="font-medium">{{ answer.authorName }}</span>
                  <span class="text-neutral-500 dark:text-neutral-400">
                    · {{ formatDateTime(answer.createdAt) }}
                  </span>
                </p>
                <UBadge v-if="answer.isAccepted" color="success" variant="soft">
                  Câu trả lời được chấp nhận
                </UBadge>
              </div>
              <form
                v-if="editingAnswerId === answer.id"
                class="grid gap-3"
                @submit.prevent="saveAnswer"
              >
                <UFormField label="Nội dung câu trả lời">
                  <UTextarea v-model="editAnswerBody" required class="w-full" :rows="3" />
                </UFormField>
                <div class="flex gap-2">
                  <UButton type="submit" icon="i-lucide-save" :loading="savingAnswer">
                    Lưu câu trả lời
                  </UButton>
                  <UButton variant="soft" color="neutral" @click="editingAnswerId = ''">
                    Huỷ
                  </UButton>
                </div>
              </form>
              <p v-else class="whitespace-pre-wrap">{{ answer.body }}</p>
              <div class="flex flex-wrap gap-2">
                <UButton
                  v-if="canAccept && !answer.isAccepted && detail.question.status !== 'closed'"
                  size="sm"
                  variant="soft"
                  icon="i-lucide-check"
                  :loading="actingId === answer.id"
                  @click="acceptAnswer(answer.id)"
                >
                  Chấp nhận câu trả lời này
                </UButton>
                <UButton
                  v-if="canAccept && answer.isAccepted && detail.question.status !== 'closed'"
                  size="sm"
                  variant="soft"
                  color="neutral"
                  icon="i-lucide-undo-2"
                  :loading="actingId === 'unaccept'"
                  @click="acceptAnswer(null)"
                >
                  Bỏ chấp nhận
                </UButton>
                <UButton
                  v-if="
                    answer.authorId === myUserId &&
                    detail.question.status !== 'closed' &&
                    editingAnswerId !== answer.id
                  "
                  size="sm"
                  variant="ghost"
                  color="neutral"
                  icon="i-lucide-pencil"
                  @click="startEditAnswer(answer.id, answer.body)"
                >
                  Sửa
                </UButton>
                <UButton
                  v-if="answer.authorId === myUserId || canModerate"
                  size="sm"
                  variant="ghost"
                  color="error"
                  icon="i-lucide-trash-2"
                  :loading="actingId === answer.id"
                  @click="deleteAnswer(answer.id)"
                >
                  Xoá
                </UButton>
              </div>
            </div>
          </UCard>
        </div>

        <!-- Answer form -->
        <UAlert
          v-if="detail.question.status === 'closed'"
          color="neutral"
          variant="soft"
          icon="i-lucide-lock"
          title="Câu hỏi đã đóng, không trả lời thêm được nữa."
        />
        <form v-else class="space-y-3" @submit.prevent="postAnswer">
          <UFormField label="Câu trả lời của bạn">
            <UTextarea
              v-model="answerBody"
              required
              class="w-full"
              :rows="4"
              placeholder="Giải thích rõ ràng, kèm ví dụ nếu có…"
            />
          </UFormField>
          <UButton type="submit" icon="i-lucide-send" :loading="answering">
            Đăng câu trả lời
          </UButton>
        </form>
      </section>
    </template>
  </div>
</template>
