<script setup lang="ts">
import type { AnswerSnippet, Class, ClassQuestion, QuestionDetail } from '@lms/api-client';

// Centralized Q&A inbox (phase 4, issue #8, feature 25): staff
// dispatch across classes with a two-hour first-response SLA,
// handling workflow and a reusable answer-snippet library.
// Managers coordinate the whole center, a teacher dispatches their
// own class, and a TA works questions of assisted classes or
// questions assigned to them. The backend scope checks are the
// final gate; buttons here only mirror them. A TA still never
// moderates or accepts answers on behalf of others.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const MANAGER_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'];
const isManager = computed(() => MANAGER_ROLES.some((role) => auth.roles.includes(role)));
const isTeacher = computed(() => auth.roles.includes('TEACHER'));
const canAssign = computed(() => isManager.value || isTeacher.value);
const canCreateSnippet = computed(() => isManager.value || isTeacher.value);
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

function formatTimestamp(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${minutes}:${String(rest).padStart(2, '0')}`;
}

const HANDLING_LABELS: Record<string, string> = {
  open: 'Chưa phân công',
  assigned: 'Đã phân công',
  answered: 'Đã trả lời',
  resolved: 'Đã xử lý xong',
  escalated: 'Đã chuyển cấp trên',
};
function handlingLabel(status: string): string {
  return HANDLING_LABELS[status] ?? status;
}
function handlingColor(status: string): 'success' | 'neutral' | 'warning' | 'error' | 'info' {
  if (status === 'resolved') return 'success';
  if (status === 'escalated') return 'error';
  if (status === 'answered') return 'info';
  if (status === 'assigned') return 'warning';
  return 'neutral';
}
const HANDLING_OPTIONS = [
  { label: 'Tất cả trạng thái xử lý', value: '' },
  ...Object.entries(HANDLING_LABELS).map(([value, label]) => ({ label, value })),
];
const HANDLING_UPDATE_OPTIONS = Object.entries(HANDLING_LABELS).map(([value, label]) => ({
  label,
  value,
}));

// --- Filters + inbox list ---------------------------------------------
const questions = ref<ClassQuestion[]>([]);
const page = ref(1);
const perPage = ref(20);
const total = ref(0);
const loading = ref(true);
const loadError = ref<string | null>(null);
const handlingFilter = ref('');
const overdueFilter = ref('');
const assignedToMe = ref(false);
const classFilter = ref('');
const assigneeFilter = ref('');

const classes = ref<Class[]>([]);
const classOptions = computed(() => [
  { label: 'Tất cả lớp học', value: '' },
  ...classes.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
]);
// Dispatch candidates come from class staffing the caller can see
// (managers see every class); the backend accepts any active
// TEACHER/TA of the center and rejects anyone else.
const staffOptions = computed(() => {
  const byId = new Map<string, string>();
  for (const item of classes.value) {
    if (item.teacherId && item.teacherName) byId.set(item.teacherId, `${item.teacherName} (giáo viên)`);
    if (item.assistantId && item.assistantName) {
      byId.set(item.assistantId, `${item.assistantName} (trợ giảng)`);
    }
  }
  return [...byId.entries()]
    .map(([value, label]) => ({ label, value }))
    .sort((a, b) => a.label.localeCompare(b.label, 'vi'));
});
const assigneeFilterOptions = computed(() => [
  { label: 'Tất cả người xử lý', value: '' },
  ...staffOptions.value,
]);

async function loadClasses() {
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
  } catch {
    // The inbox still works without class/staff pickers.
    classes.value = [];
  }
}

async function loadInbox() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage.value),
    });
    if (handlingFilter.value) params.set('handlingStatus', handlingFilter.value);
    if (overdueFilter.value) params.set('overdue', overdueFilter.value);
    if (assignedToMe.value) params.set('assignedToMe', 'true');
    if (classFilter.value) params.set('classId', classFilter.value);
    if (assigneeFilter.value) params.set('assigneeId', assigneeFilter.value);
    const result = await api.getPage<ClassQuestion>(`/api/v1/qa-inbox/questions?${params}`);
    questions.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

const overdueCount = computed(() => questions.value.filter((item) => item.isOverdue).length);

// --- Selected question: dispatch, handling, snippet answer ------------
const selected = ref<ClassQuestion | null>(null);
const detail = ref<QuestionDetail | null>(null);
const acting = ref(false);
const assignTargetId = ref('');
const handlingTarget = ref('open');
const snippetId = ref('');
const snippetBodyOverride = ref('');

async function selectQuestion(question: ClassQuestion) {
  selected.value = question;
  assignTargetId.value = question.assigneeId ?? '';
  handlingTarget.value = question.handlingStatus;
  snippetId.value = '';
  snippetBodyOverride.value = '';
  try {
    detail.value = await api.get<QuestionDetail>(`/api/v1/questions/${question.id}`);
  } catch (error) {
    detail.value = null;
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

async function refreshSelected(updated: ClassQuestion) {
  selected.value = updated;
  assignTargetId.value = updated.assigneeId ?? '';
  handlingTarget.value = updated.handlingStatus;
  await loadInbox();
}

async function assignQuestion(assigneeId: string | null) {
  if (!selected.value) return;
  acting.value = true;
  try {
    const updated = await api.put<ClassQuestion>(
      `/api/v1/qa-inbox/questions/${selected.value.id}/assign`,
      { assigneeId },
    );
    toast.add({
      title: assigneeId ? 'Đã phân công câu hỏi.' : 'Đã bỏ phân công câu hỏi.',
      color: 'success',
    });
    await refreshSelected(updated);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    acting.value = false;
  }
}

async function updateHandling() {
  if (!selected.value) return;
  acting.value = true;
  try {
    const updated = await api.put<ClassQuestion>(
      `/api/v1/qa-inbox/questions/${selected.value.id}/handling-status`,
      { handlingStatus: handlingTarget.value },
    );
    toast.add({ title: 'Đã cập nhật trạng thái xử lý.', color: 'success' });
    await refreshSelected(updated);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    acting.value = false;
  }
}

const selectedSnippet = computed(
  () => snippets.value.find((item) => item.id === snippetId.value) ?? null,
);

async function answerFromSnippet() {
  if (!selected.value || !snippetId.value) return;
  acting.value = true;
  try {
    detail.value = await api.post<QuestionDetail>(
      `/api/v1/questions/${selected.value.id}/answers/from-snippet`,
      {
        snippetId: snippetId.value,
        ...(snippetBodyOverride.value.trim()
          ? { body: snippetBodyOverride.value.trim() }
          : {}),
      },
    );
    selected.value = detail.value.question;
    handlingTarget.value = detail.value.question.handlingStatus;
    snippetBodyOverride.value = '';
    toast.add({ title: 'Đã trả lời bằng câu trả lời mẫu.', color: 'success' });
    await loadInbox();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    acting.value = false;
  }
}

// --- Snippet library ----------------------------------------------------
const snippets = ref<AnswerSnippet[]>([]);
const snippetSearch = ref('');
const snippetsLoading = ref(false);
const snippetFormOpen = ref(false);
const editingSnippetId = ref('');
const snippetForm = reactive({ title: '', body: '' });
const savingSnippet = ref(false);

const snippetOptions = computed(() =>
  snippets.value.map((item) => ({ label: item.title, value: item.id })),
);

function canManageSnippet(snippet: AnswerSnippet): boolean {
  return isManager.value || (isTeacher.value && snippet.createdById === myUserId.value);
}

async function loadSnippets() {
  snippetsLoading.value = true;
  try {
    const params = new URLSearchParams({ page: '1', perPage: '100' });
    if (snippetSearch.value.trim()) params.set('search', snippetSearch.value.trim());
    const result = await api.getPage<AnswerSnippet>(`/api/v1/qa-snippets?${params}`);
    snippets.value = result.items;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    snippetsLoading.value = false;
  }
}

function startCreateSnippet() {
  editingSnippetId.value = '';
  Object.assign(snippetForm, { title: '', body: '' });
  snippetFormOpen.value = true;
}

function startEditSnippet(snippet: AnswerSnippet) {
  editingSnippetId.value = snippet.id;
  Object.assign(snippetForm, { title: snippet.title, body: snippet.body });
  snippetFormOpen.value = true;
}

async function saveSnippet() {
  savingSnippet.value = true;
  try {
    if (editingSnippetId.value) {
      await api.put<AnswerSnippet>(`/api/v1/qa-snippets/${editingSnippetId.value}`, {
        title: snippetForm.title,
        body: snippetForm.body,
      });
      toast.add({ title: 'Đã cập nhật câu trả lời mẫu.', color: 'success' });
    } else {
      await api.post<AnswerSnippet>('/api/v1/qa-snippets', {
        title: snippetForm.title,
        body: snippetForm.body,
      });
      toast.add({ title: 'Đã thêm câu trả lời mẫu.', color: 'success' });
    }
    snippetFormOpen.value = false;
    await loadSnippets();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingSnippet.value = false;
  }
}

async function deleteSnippet(snippet: AnswerSnippet) {
  acting.value = true;
  try {
    await api.delete(`/api/v1/qa-snippets/${snippet.id}`);
    toast.add({ title: 'Đã xoá câu trả lời mẫu.', color: 'success' });
    if (snippetId.value === snippet.id) snippetId.value = '';
    await loadSnippets();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    acting.value = false;
  }
}

watch([handlingFilter, overdueFilter, assignedToMe, classFilter, assigneeFilter], async () => {
  page.value = 1;
  await loadInbox();
});
watch([page, perPage], loadInbox);
let searchTimer: ReturnType<typeof setTimeout> | undefined;
watch(snippetSearch, () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(loadSnippets, 300);
});
onMounted(async () => {
  await Promise.all([loadClasses(), loadInbox(), loadSnippets()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hộp thư hỏi đáp</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Câu hỏi của mọi lớp trong phạm vi của bạn, câu quá hạn SLA 2 giờ hiện đầu danh sách.
        Phân công giáo viên/trợ giảng xử lý, theo dõi trạng thái và trả lời nhanh bằng kho câu trả
        lời mẫu.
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
        <UButton size="sm" variant="soft" @click="loadInbox">Thử lại</UButton>
      </template>
    </UAlert>

    <UAlert
      v-if="overdueCount > 0"
      color="error"
      variant="soft"
      icon="i-lucide-alarm-clock"
      :title="`${overdueCount} câu hỏi trên trang này đã quá hạn SLA 2 giờ chưa được trả lời`"
    />

    <!-- Filters -->
    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Trạng thái xử lý">
        <USelect v-model="handlingFilter" :items="HANDLING_OPTIONS" class="w-52" />
      </UFormField>
      <UFormField label="Hạn SLA">
        <USelect
          v-model="overdueFilter"
          :items="[
            { label: 'Tất cả', value: '' },
            { label: 'Chỉ câu quá hạn SLA', value: 'true' },
            { label: 'Chỉ câu chưa quá hạn', value: 'false' },
          ]"
          class="w-52"
        />
      </UFormField>
      <UFormField label="Lớp học">
        <USelect v-model="classFilter" :items="classOptions" class="w-64" />
      </UFormField>
      <UFormField label="Người xử lý">
        <USelect v-model="assigneeFilter" :items="assigneeFilterOptions" class="w-64" />
      </UFormField>
      <UFormField label="Số dòng">
        <USelect
          v-model="perPage"
          :items="[
            { label: '20 / trang', value: 20 },
            { label: '50 / trang', value: 50 },
            { label: '100 / trang', value: 100 },
          ]"
          class="w-32"
        />
      </UFormField>
      <label class="flex items-center gap-2 pb-2 text-sm">
        <UCheckbox v-model="assignedToMe" />
        Chỉ câu giao cho tôi
      </label>
    </div>

    <!-- Inbox list -->
    <div v-if="loading" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UCard v-else-if="questions.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-inbox" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có câu hỏi nào khớp bộ lọc</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Câu hỏi mới của học viên sẽ hiện ở đây để phân công xử lý.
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
                <th class="px-4 py-3 font-medium">Trạng thái xử lý</th>
                <th class="px-4 py-3 font-medium">Người xử lý</th>
                <th class="px-4 py-3 font-medium">Hạn SLA</th>
                <th class="px-4 py-3 font-medium">Câu trả lời</th>
                <th class="px-4 py-3 font-medium">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="question in questions"
                :key="question.id"
                class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                :class="[
                  question.isOverdue ? 'bg-error-50 dark:bg-error-950/40' : '',
                  selected?.id === question.id ? 'bg-primary-50 dark:bg-primary-950/40' : '',
                ]"
              >
                <td class="px-4 py-3">
                  <div class="font-medium">{{ question.title }}</div>
                  <div class="text-neutral-500 dark:text-neutral-400">
                    {{ question.classCode }} — {{ question.className }} · {{ question.authorName }}
                    · {{ formatDateTime(question.createdAt) }}
                  </div>
                  <div
                    v-if="question.lessonTitle || question.assignmentTitle"
                    class="text-neutral-500 dark:text-neutral-400"
                  >
                    <span v-if="question.lessonTitle">
                      Bài giảng: {{ question.lessonTitle }}
                      <span v-if="question.lessonTimestampSeconds !== null">
                        tại {{ formatTimestamp(question.lessonTimestampSeconds) }}
                      </span>
                    </span>
                    <span v-if="question.assignmentTitle">
                      Bài tập: {{ question.assignmentTitle }}
                    </span>
                  </div>
                </td>
                <td class="px-4 py-3">
                  <UBadge :color="handlingColor(question.handlingStatus)" variant="soft">
                    {{ handlingLabel(question.handlingStatus) }}
                  </UBadge>
                </td>
                <td class="px-4 py-3">{{ question.assigneeName ?? 'Chưa phân công' }}</td>
                <td class="px-4 py-3">
                  <div :class="question.isOverdue ? 'font-semibold text-error-600 dark:text-error-400' : ''">
                    {{ formatDateTime(question.slaDueAt) }}
                  </div>
                  <UBadge v-if="question.isOverdue" color="error" variant="soft">
                    Quá hạn SLA
                  </UBadge>
                </td>
                <td class="px-4 py-3">{{ question.answerCount }}</td>
                <td class="px-4 py-3">
                  <UButton size="sm" variant="soft" @click="selectQuestion(question)">
                    Xử lý
                  </UButton>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </UCard>
      <div class="flex justify-end">
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>

    <!-- Selected question handling -->
    <UCard v-if="selected">
      <div class="space-y-5">
        <div>
          <div class="flex flex-wrap items-center gap-2">
            <h2 class="text-lg font-semibold">{{ selected.title }}</h2>
            <UBadge :color="handlingColor(selected.handlingStatus)" variant="soft">
              {{ handlingLabel(selected.handlingStatus) }}
            </UBadge>
            <UBadge v-if="selected.isOverdue" color="error" variant="soft">Quá hạn SLA</UBadge>
          </div>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            {{ selected.classCode }} — {{ selected.className }} · {{ selected.authorName }} ·
            Hạn SLA {{ formatDateTime(selected.slaDueAt) }}
            <span v-if="selected.lessonTitle">
              · Bài giảng {{ selected.lessonTitle }}
              <span v-if="selected.lessonTimestampSeconds !== null">
                tại {{ formatTimestamp(selected.lessonTimestampSeconds) }}
              </span>
            </span>
            <span v-if="selected.assignmentTitle">· Bài tập {{ selected.assignmentTitle }}</span>
          </p>
          <p class="mt-3 whitespace-pre-line">{{ selected.body }}</p>
        </div>

        <div v-if="detail && detail.answers.length > 0" class="space-y-3">
          <h3 class="font-medium">Câu trả lời đã đăng</h3>
          <div
            v-for="answer in detail.answers"
            :key="answer.id"
            class="rounded-lg border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <div class="flex items-center gap-2 text-sm">
              <span class="font-medium">{{ answer.authorName }}</span>
              <span class="text-neutral-500 dark:text-neutral-400">
                {{ formatDateTime(answer.createdAt) }}
              </span>
              <UBadge v-if="answer.isAccepted" color="success" variant="soft">
                Được chấp nhận
              </UBadge>
            </div>
            <p class="mt-1 whitespace-pre-line">{{ answer.body }}</p>
          </div>
        </div>

        <div class="grid gap-4 md:grid-cols-2">
          <div v-if="canAssign" class="space-y-3">
            <h3 class="font-medium">Phân công xử lý</h3>
            <UFormField label="Giáo viên / trợ giảng">
              <USelect
                v-model="assignTargetId"
                :items="staffOptions"
                placeholder="Chọn người xử lý"
                class="w-full"
              />
            </UFormField>
            <div class="flex gap-2">
              <UButton
                icon="i-lucide-user-check"
                :loading="acting"
                :disabled="!assignTargetId"
                @click="assignQuestion(assignTargetId)"
              >
                Phân công
              </UButton>
              <UButton
                variant="soft"
                color="neutral"
                :loading="acting"
                :disabled="!selected.assigneeId"
                @click="assignQuestion(null)"
              >
                Bỏ phân công
              </UButton>
            </div>
          </div>

          <div class="space-y-3">
            <h3 class="font-medium">Trạng thái xử lý</h3>
            <UFormField label="Chuyển trạng thái">
              <USelect v-model="handlingTarget" :items="HANDLING_UPDATE_OPTIONS" class="w-full" />
            </UFormField>
            <UButton icon="i-lucide-refresh-cw" :loading="acting" @click="updateHandling">
              Cập nhật trạng thái
            </UButton>
          </div>
        </div>

        <div class="space-y-3">
          <h3 class="font-medium">Trả lời bằng câu trả lời mẫu</h3>
          <UFormField label="Câu trả lời mẫu">
            <USelect
              v-model="snippetId"
              :items="snippetOptions"
              placeholder="Chọn câu trả lời mẫu"
              class="w-full"
            />
          </UFormField>
          <p
            v-if="selectedSnippet"
            class="whitespace-pre-line rounded-lg bg-neutral-50 p-3 text-sm dark:bg-neutral-900"
          >
            {{ selectedSnippet.body }}
          </p>
          <UFormField label="Chỉnh nội dung cho lần trả lời này (không bắt buộc)">
            <UTextarea
              v-model="snippetBodyOverride"
              class="w-full"
              :rows="3"
              placeholder="Để trống để dùng nguyên văn câu trả lời mẫu…"
            />
          </UFormField>
          <UButton
            icon="i-lucide-send"
            :loading="acting"
            :disabled="!snippetId"
            @click="answerFromSnippet"
          >
            Gửi câu trả lời
          </UButton>
        </div>
      </div>
    </UCard>

    <!-- Snippet library -->
    <section class="space-y-3">
      <div class="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h2 class="text-lg font-semibold">Kho câu trả lời mẫu</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Câu trả lời dùng lại cho các câu hỏi thường gặp. Sửa mẫu không làm thay đổi câu trả lời
            đã gửi.
          </p>
        </div>
        <div class="flex items-end gap-3">
          <UFormField label="Tìm mẫu">
            <UInput v-model="snippetSearch" placeholder="Tiêu đề hoặc nội dung…" class="w-64" />
          </UFormField>
          <UButton v-if="canCreateSnippet" icon="i-lucide-plus" @click="startCreateSnippet">
            Thêm mẫu
          </UButton>
        </div>
      </div>

      <UCard v-if="snippetFormOpen">
        <form class="grid gap-4" @submit.prevent="saveSnippet">
          <UFormField label="Tiêu đề mẫu">
            <UInput
              v-model="snippetForm.title"
              required
              maxlength="200"
              class="w-full"
              placeholder="Ví dụ: Cách nộp bài tập trên hệ thống"
            />
          </UFormField>
          <UFormField label="Nội dung câu trả lời">
            <UTextarea
              v-model="snippetForm.body"
              required
              class="w-full"
              :rows="4"
              placeholder="Nội dung sẽ được gửi nguyên văn khi dùng mẫu này…"
            />
          </UFormField>
          <div class="flex gap-2">
            <UButton type="submit" icon="i-lucide-save" :loading="savingSnippet">
              {{ editingSnippetId ? 'Lưu thay đổi' : 'Thêm mẫu' }}
            </UButton>
            <UButton variant="soft" color="neutral" @click="snippetFormOpen = false">Huỷ</UButton>
          </div>
        </form>
      </UCard>

      <div v-if="snippetsLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 2" :key="index" class="h-16" />
      </div>
      <UCard v-else-if="snippets.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-book-marked" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có câu trả lời mẫu nào</p>
        </div>
      </UCard>
      <UCard v-else :ui="{ body: 'p-0 sm:p-0' }">
        <div class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead class="border-b border-neutral-200 dark:border-neutral-800">
              <tr>
                <th class="px-4 py-3 font-medium">Tiêu đề</th>
                <th class="px-4 py-3 font-medium">Nội dung</th>
                <th class="px-4 py-3 font-medium">Người tạo</th>
                <th class="px-4 py-3 font-medium">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="snippet in snippets"
                :key="snippet.id"
                class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
              >
                <td class="px-4 py-3 font-medium">{{ snippet.title }}</td>
                <td class="max-w-md px-4 py-3">
                  <span class="line-clamp-2 whitespace-pre-line">{{ snippet.body }}</span>
                </td>
                <td class="px-4 py-3">{{ snippet.createdByName ?? '—' }}</td>
                <td class="px-4 py-3">
                  <div v-if="canManageSnippet(snippet)" class="flex gap-2">
                    <UButton size="sm" variant="soft" @click="startEditSnippet(snippet)">
                      Sửa
                    </UButton>
                    <UButton
                      size="sm"
                      variant="soft"
                      color="error"
                      :loading="acting"
                      @click="deleteSnippet(snippet)"
                    >
                      Xoá
                    </UButton>
                  </div>
                  <span v-else class="text-neutral-500 dark:text-neutral-400">Chỉ dùng</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </UCard>
    </section>
  </div>
</template>
