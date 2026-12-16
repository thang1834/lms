<script setup lang="ts">
import type {
  Assignment,
  AssignmentSubmissions,
  Class,
  ClassGradebook,
} from '@lms/api-client';

// Class assignments, submissions, grading and the minimal gradebook
// (phase 4, issue #8). Staff create assignments for a class, read
// the submission sheet, grade with score + feedback and publish
// grades; a student submits text and/or a link and sees scores only
// after publishing. The backend scopes TEACHER/TA to assigned
// classes and STUDENT to enrolled classes. File upload, the code
// editor and video/Q&A are later slices of the same issue.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const STAFF_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'];
const isStaff = computed(() => STAFF_ROLES.some((role) => auth.roles.includes(role)));
const isStudent = computed(() => !isStaff.value && auth.roles.includes('STUDENT'));
const canWriteAssignments = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER'].some((role) => auth.roles.includes(role)),
);
const canGrade = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER', 'TA'].some((role) => auth.roles.includes(role)),
);
const canPublish = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER'].some((role) => auth.roles.includes(role)),
);

function formatDateTime(value: string | null): string {
  if (!value) return 'Không có hạn';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(new Date(value));
}
function formatScore(value: number | null): string {
  return value === null ? '—' : value.toLocaleString('vi-VN', { maximumFractionDigits: 2 });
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

// --- Assignment list -------------------------------------------------
const assignments = ref<Assignment[]>([]);
const assignmentPage = ref(1);
const assignmentPerPage = ref(20);
const assignmentTotal = ref(0);
const assignmentsLoading = ref(false);
const selectedAssignmentId = ref('');
const selectedAssignment = computed(
  () => assignments.value.find((item) => item.id === selectedAssignmentId.value) ?? null,
);

async function loadAssignments() {
  assignments.value = [];
  sheet.value = null;
  if (!selectedClassId.value) return;
  assignmentsLoading.value = true;
  try {
    const result = await api.getPage<Assignment>(
      `/api/v1/classes/${selectedClassId.value}/assignments?page=${assignmentPage.value}&perPage=${assignmentPerPage.value}`,
    );
    assignments.value = result.items;
    assignmentTotal.value = result.meta?.total ?? result.items.length;
    if (!assignments.value.some((item) => item.id === selectedAssignmentId.value)) {
      selectedAssignmentId.value = assignments.value[0]?.id ?? '';
    }
    prefillSubmission();
    if (isStaff.value) await loadSheet();
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    assignmentsLoading.value = false;
  }
}

// --- Create / edit assignment (staff writers) ------------------------
const formOpen = ref(false);
const editingId = ref('');
const savingAssignment = ref(false);
const form = reactive({
  title: '',
  description: '',
  maxScore: 10,
  dueAt: '',
  allowLate: true,
  status: 'published',
});
const STATUS_OPTIONS = [
  { label: 'Đã giao cho học viên', value: 'published' },
  { label: 'Nháp (học viên chưa thấy)', value: 'draft' },
];

function openCreateForm() {
  editingId.value = '';
  Object.assign(form, {
    title: '',
    description: '',
    maxScore: 10,
    dueAt: '',
    allowLate: true,
    status: 'published',
  });
  formOpen.value = true;
}
function openEditForm(assignment: Assignment) {
  editingId.value = assignment.id;
  Object.assign(form, {
    title: assignment.title,
    description: assignment.description ?? '',
    maxScore: assignment.maxScore,
    dueAt: assignment.dueAt ? assignment.dueAt.slice(0, 16) : '',
    allowLate: assignment.allowLate,
    status: assignment.status,
  });
  formOpen.value = true;
}
async function saveAssignment() {
  if (!selectedClassId.value) return;
  savingAssignment.value = true;
  try {
    const body = {
      title: form.title,
      description: form.description.trim() || null,
      maxScore: Number(form.maxScore),
      dueAt: form.dueAt ? new Date(form.dueAt).toISOString() : null,
      allowLate: form.allowLate,
      status: form.status,
    };
    if (editingId.value) {
      await api.put<Assignment>(`/api/v1/assignments/${editingId.value}`, body);
      toast.add({ title: 'Đã cập nhật bài tập.', color: 'success' });
    } else {
      await api.post<Assignment>(`/api/v1/classes/${selectedClassId.value}/assignments`, body);
      toast.add({ title: 'Đã giao bài tập cho lớp.', color: 'success' });
    }
    formOpen.value = false;
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingAssignment.value = false;
  }
}

// --- Student submission ----------------------------------------------
const submissionText = ref('');
const submissionUrl = ref('');
const submitting = ref(false);

function prefillSubmission() {
  submissionText.value = selectedAssignment.value?.mySubmission?.contentText ?? '';
  submissionUrl.value = selectedAssignment.value?.mySubmission?.contentUrl ?? '';
}
async function submitWork() {
  if (!selectedAssignment.value) return;
  submitting.value = true;
  try {
    const updated = await api.post<Assignment>(
      `/api/v1/assignments/${selectedAssignment.value.id}/submissions`,
      {
        contentText: submissionText.value.trim() || null,
        contentUrl: submissionUrl.value.trim() || null,
      },
    );
    toast.add({
      title: updated.mySubmission?.isLate
        ? 'Đã nộp bài (nộp muộn so với hạn).'
        : 'Đã nộp bài đúng hạn.',
      color: 'success',
    });
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

// --- Submission sheet + grading (staff) ------------------------------
const sheet = ref<AssignmentSubmissions | null>(null);
const sheetLoading = ref(false);
const entryPage = ref(1);
const entryPerPage = ref(20);
const gradeDraft = ref<Record<string, { score: string; feedback: string }>>({});
const gradingId = ref('');
const publishing = ref(false);

const pagedEntries = computed(() => {
  const entries = sheet.value?.entries ?? [];
  const start = (entryPage.value - 1) * entryPerPage.value;
  return entries.slice(start, start + entryPerPage.value);
});

async function loadSheet() {
  sheet.value = null;
  entryPage.value = 1;
  if (!selectedAssignmentId.value || !isStaff.value) return;
  sheetLoading.value = true;
  try {
    sheet.value = await api.get<AssignmentSubmissions>(
      `/api/v1/assignments/${selectedAssignmentId.value}/submissions`,
    );
    gradeDraft.value = Object.fromEntries(
      sheet.value.entries
        .filter((entry) => entry.submissionId)
        .map((entry) => [
          entry.submissionId!,
          {
            score: entry.score === null ? '' : String(entry.score),
            feedback: entry.feedback ?? '',
          },
        ]),
    );
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    sheetLoading.value = false;
  }
}

async function gradeEntry(submissionId: string) {
  const draft = gradeDraft.value[submissionId];
  if (!draft) return;
  gradingId.value = submissionId;
  try {
    await api.put(`/api/v1/submissions/${submissionId}/grade`, {
      score: Number(draft.score),
      feedback: draft.feedback.trim() || null,
    });
    toast.add({ title: 'Đã chấm bài.', color: 'success' });
    await loadSheet();
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    gradingId.value = '';
  }
}

async function togglePublish() {
  if (!selectedAssignment.value) return;
  publishing.value = true;
  try {
    const updated = await api.post<Assignment>(
      `/api/v1/assignments/${selectedAssignment.value.id}/publish-grades`,
      { published: !selectedAssignment.value.gradesPublished },
    );
    toast.add({
      title: updated.gradesPublished
        ? 'Đã công bố điểm cho học viên.'
        : 'Đã ẩn điểm khỏi học viên.',
      color: 'success',
    });
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    publishing.value = false;
  }
}

// --- Gradebook --------------------------------------------------------
const gradebook = ref<ClassGradebook | null>(null);
const gradebookLoading = ref(false);

async function loadGradebook() {
  gradebook.value = null;
  if (!selectedClassId.value) return;
  gradebookLoading.value = true;
  try {
    gradebook.value = await api.get<ClassGradebook>(
      `/api/v1/classes/${selectedClassId.value}/gradebook`,
    );
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    gradebookLoading.value = false;
  }
}

watch(selectedClassId, async () => {
  assignmentPage.value = 1;
  selectedAssignmentId.value = '';
  await loadAssignments();
  await loadGradebook();
});
watch([assignmentPage, assignmentPerPage], loadAssignments);
watch(selectedAssignmentId, async () => {
  prefillSubmission();
  if (isStaff.value) await loadSheet();
});
onMounted(loadClasses);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Bài tập &amp; điểm</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Giao bài theo lớp, học viên nộp bài dạng văn bản hoặc link, giáo viên chấm điểm và công
        bố điểm. Điểm chỉ hiện với học viên sau khi công bố.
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
        <UIcon name="i-lucide-notebook-pen" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Chưa có lớp học nào trong phạm vi của bạn</p>
      </div>
    </UCard>

    <template v-else>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Lớp học" class="min-w-72 flex-1">
          <USelect v-model="selectedClassId" :items="classOptions" class="w-full" />
        </UFormField>
        <UButton v-if="canWriteAssignments" icon="i-lucide-plus" @click="openCreateForm">
          Giao bài tập mới
        </UButton>
      </div>

      <!-- Create / edit form -->
      <UCard v-if="formOpen && canWriteAssignments">
        <form class="grid gap-4 sm:grid-cols-2" @submit.prevent="saveAssignment">
          <UFormField label="Tiêu đề bài tập" class="sm:col-span-2">
            <UInput v-model="form.title" required class="w-full" placeholder="Ví dụ: Bài tập tuần 3" />
          </UFormField>
          <UFormField label="Mô tả / yêu cầu" class="sm:col-span-2">
            <UTextarea v-model="form.description" class="w-full" :rows="3" />
          </UFormField>
          <UFormField label="Thang điểm tối đa">
            <UInput v-model="form.maxScore" type="number" min="0.25" step="0.25" class="w-full" />
          </UFormField>
          <UFormField label="Hạn nộp">
            <UInput v-model="form.dueAt" type="datetime-local" class="w-full" />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect v-model="form.status" :items="STATUS_OPTIONS" class="w-full" />
          </UFormField>
          <UFormField label="Nộp muộn">
            <USwitch v-model="form.allowLate" label="Cho phép nộp muộn (đánh dấu nộp muộn)" />
          </UFormField>
          <div class="flex gap-2 sm:col-span-2">
            <UButton type="submit" icon="i-lucide-save" :loading="savingAssignment">
              {{ editingId ? 'Lưu bài tập' : 'Giao bài tập' }}
            </UButton>
            <UButton variant="soft" color="neutral" @click="formOpen = false">Huỷ</UButton>
          </div>
        </form>
      </UCard>

      <!-- Assignment list -->
      <section class="space-y-3">
        <div class="flex flex-wrap items-end justify-between gap-3">
          <h2 class="text-lg font-semibold">Bài tập của lớp</h2>
          <UFormField label="Số dòng">
            <USelect
              v-model="assignmentPerPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>
        <div v-if="assignmentsLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UCard v-else-if="assignments.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-notebook-pen" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Lớp chưa có bài tập nào</p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Bài tập</th>
                    <th class="px-4 py-3 font-medium">Hạn nộp</th>
                    <th class="px-4 py-3 font-medium">Thang điểm</th>
                    <th v-if="isStaff" class="px-4 py-3 font-medium">Đã nộp / đã chấm</th>
                    <th v-if="isStudent" class="px-4 py-3 font-medium">Bài của tôi</th>
                    <th class="px-4 py-3 font-medium">Điểm</th>
                    <th class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="assignment in assignments"
                    :key="assignment.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                    :class="
                      assignment.id === selectedAssignmentId
                        ? 'bg-primary-50 dark:bg-primary-950/40'
                        : ''
                    "
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ assignment.title }}</div>
                      <div class="flex flex-wrap gap-1">
                        <UBadge
                          v-if="assignment.status === 'draft'"
                          color="warning"
                          variant="soft"
                        >
                          Nháp
                        </UBadge>
                        <UBadge v-if="!assignment.allowLate" color="neutral" variant="soft">
                          Không nhận nộp muộn
                        </UBadge>
                      </div>
                    </td>
                    <td class="px-4 py-3">{{ formatDateTime(assignment.dueAt) }}</td>
                    <td class="px-4 py-3">{{ formatScore(assignment.maxScore) }}</td>
                    <td v-if="isStaff" class="px-4 py-3">
                      {{ assignment.submissionCount }} nộp · {{ assignment.gradedCount }} chấm
                    </td>
                    <td v-if="isStudent" class="px-4 py-3">
                      <template v-if="assignment.mySubmission">
                        Đã nộp lần {{ assignment.mySubmission.version }} ·
                        {{ formatDateTime(assignment.mySubmission.submittedAt) }}
                        <UBadge
                          v-if="assignment.mySubmission.isLate"
                          color="warning"
                          variant="soft"
                          class="ml-1"
                        >
                          Nộp muộn
                        </UBadge>
                      </template>
                      <span v-else class="text-neutral-500 dark:text-neutral-400">Chưa nộp</span>
                    </td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="assignment.gradesPublished ? 'success' : 'neutral'"
                        variant="soft"
                      >
                        {{ assignment.gradesPublished ? 'Đã công bố' : 'Chưa công bố' }}
                      </UBadge>
                      <div
                        v-if="isStudent && assignment.mySubmission?.score !== null && assignment.mySubmission"
                        class="mt-1 font-medium"
                      >
                        {{ formatScore(assignment.mySubmission.score) }} /
                        {{ formatScore(assignment.maxScore) }}
                      </div>
                    </td>
                    <td class="px-4 py-3">
                      <div class="flex flex-wrap gap-1">
                        <UButton
                          size="sm"
                          variant="soft"
                          @click="selectedAssignmentId = assignment.id"
                        >
                          {{ isStudent ? 'Nộp bài' : 'Xem bài nộp' }}
                        </UButton>
                        <UButton
                          v-if="canWriteAssignments"
                          size="sm"
                          variant="ghost"
                          color="neutral"
                          icon="i-lucide-pencil"
                          aria-label="Sửa bài tập"
                          @click="openEditForm(assignment)"
                        />
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="assignmentPage"
              :total="assignmentTotal"
              :items-per-page="assignmentPerPage"
            />
          </div>
        </template>
      </section>

      <!-- Student submission -->
      <section v-if="isStudent && selectedAssignment" class="space-y-3">
        <h2 class="text-lg font-semibold">Nộp bài: {{ selectedAssignment.title }}</h2>
        <p v-if="selectedAssignment.description" class="text-sm text-neutral-500 dark:text-neutral-400">
          {{ selectedAssignment.description }}
        </p>
        <UAlert
          v-if="selectedAssignment.mySubmission?.score !== null && selectedAssignment.mySubmission"
          color="success"
          variant="soft"
          icon="i-lucide-award"
          :title="`Điểm của bạn: ${formatScore(selectedAssignment.mySubmission.score)} / ${formatScore(selectedAssignment.maxScore)}${selectedAssignment.mySubmission.feedback ? ` — Nhận xét: ${selectedAssignment.mySubmission.feedback}` : ''}`"
        />
        <form class="space-y-3" @submit.prevent="submitWork">
          <UFormField label="Nội dung bài làm">
            <UTextarea
              v-model="submissionText"
              class="w-full"
              :rows="6"
              placeholder="Nhập nội dung bài làm…"
            />
          </UFormField>
          <UFormField label="Link bài làm (nếu có)">
            <UInput
              v-model="submissionUrl"
              class="w-full"
              placeholder="https://…"
              type="url"
            />
          </UFormField>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Nộp lại sẽ thay nội dung cũ, tăng số lần nộp và xoá điểm đã chấm trước đó (giáo viên
            chấm lại bản mới).
          </p>
          <UButton type="submit" icon="i-lucide-send" :loading="submitting">
            {{ selectedAssignment.mySubmission ? 'Nộp lại' : 'Nộp bài' }}
          </UButton>
        </form>
      </section>

      <!-- Submission sheet + grading (staff) -->
      <section v-if="isStaff && selectedAssignment" class="space-y-3">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">Bài nộp: {{ selectedAssignment.title }}</h2>
            <p v-if="sheet" class="text-sm text-neutral-500 dark:text-neutral-400">
              Sĩ số {{ sheet.totalStudents }} · Đã nộp {{ sheet.submittedCount }} · Đã chấm
              {{ sheet.gradedCount }} · Nộp muộn {{ sheet.lateCount }} · Thang điểm
              {{ formatScore(sheet.maxScore) }}
            </p>
          </div>
          <UButton
            v-if="canPublish"
            :icon="selectedAssignment.gradesPublished ? 'i-lucide-eye-off' : 'i-lucide-megaphone'"
            :loading="publishing"
            @click="togglePublish"
          >
            {{ selectedAssignment.gradesPublished ? 'Ẩn điểm khỏi học viên' : 'Công bố điểm' }}
          </UButton>
        </div>
        <div v-if="sheetLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <template v-else-if="sheet">
          <div class="flex items-end gap-3">
            <UFormField label="Số dòng">
              <USelect
                v-model="entryPerPage"
                :items="[
                  { label: '20 / trang', value: 20 },
                  { label: '50 / trang', value: 50 },
                  { label: '100 / trang', value: 100 },
                ]"
                class="w-32"
              />
            </UFormField>
          </div>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Học viên</th>
                    <th class="px-4 py-3 font-medium">Bài nộp</th>
                    <th class="px-4 py-3 font-medium">Điểm</th>
                    <th class="px-4 py-3 font-medium">Nhận xét</th>
                    <th class="px-4 py-3 font-medium">Chấm bởi</th>
                    <th v-if="canGrade" class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="entry in pagedEntries"
                    :key="entry.studentUserId"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ entry.studentName }}</div>
                      <div class="text-neutral-500 dark:text-neutral-400">
                        {{ entry.studentEmail }}
                        <UBadge
                          v-if="entry.enrollmentStatus !== 'active'"
                          color="neutral"
                          variant="soft"
                          class="ml-1"
                        >
                          {{ entry.enrollmentStatus === 'completed' ? 'Đã hoàn thành' : 'Đã rút ghi danh' }}
                        </UBadge>
                      </div>
                    </td>
                    <td class="max-w-72 px-4 py-3">
                      <template v-if="entry.submissionId">
                        <div class="text-neutral-500 dark:text-neutral-400">
                          Lần {{ entry.version }} · {{ formatDateTime(entry.submittedAt) }}
                          <UBadge v-if="entry.isLate" color="warning" variant="soft" class="ml-1">
                            Nộp muộn
                          </UBadge>
                        </div>
                        <p v-if="entry.contentText" class="mt-1 line-clamp-3 whitespace-pre-wrap">
                          {{ entry.contentText }}
                        </p>
                        <a
                          v-if="entry.contentUrl"
                          :href="entry.contentUrl"
                          target="_blank"
                          rel="noopener noreferrer"
                          class="mt-1 block break-all text-primary-600 underline dark:text-primary-400"
                        >
                          {{ entry.contentUrl }}
                        </a>
                      </template>
                      <span v-else class="text-neutral-500 dark:text-neutral-400">Chưa nộp</span>
                    </td>
                    <td class="px-4 py-3">
                      <UInput
                        v-if="entry.submissionId && gradeDraft[entry.submissionId]"
                        v-model="gradeDraft[entry.submissionId]!.score"
                        type="number"
                        min="0"
                        :max="sheet.maxScore"
                        step="0.25"
                        class="w-24"
                        :disabled="!canGrade"
                        :placeholder="`0–${formatScore(sheet.maxScore)}`"
                      />
                    </td>
                    <td class="px-4 py-3">
                      <UInput
                        v-if="entry.submissionId && gradeDraft[entry.submissionId]"
                        v-model="gradeDraft[entry.submissionId]!.feedback"
                        class="w-52"
                        :disabled="!canGrade"
                        placeholder="Nhận xét cho học viên…"
                      />
                    </td>
                    <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                      {{ entry.gradedByName ?? '—' }}
                    </td>
                    <td v-if="canGrade" class="px-4 py-3">
                      <UButton
                        v-if="entry.submissionId"
                        size="sm"
                        variant="soft"
                        :loading="gradingId === entry.submissionId"
                        @click="gradeEntry(entry.submissionId)"
                      >
                        Chấm
                      </UButton>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="entryPage"
              :total="sheet.entries.length"
              :items-per-page="entryPerPage"
            />
          </div>
        </template>
      </section>

      <!-- Gradebook -->
      <section class="space-y-3">
        <h2 class="text-lg font-semibold">{{ isStudent ? 'Điểm của tôi' : 'Sổ điểm lớp' }}</h2>
        <div v-if="gradebookLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-24" />
        </div>
        <UCard v-else-if="gradebook && gradebook.assignments.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-award" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Chưa có bài tập đã giao để hiện sổ điểm</p>
          </div>
        </UCard>
        <UCard v-else-if="gradebook" :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium">Học viên</th>
                  <th
                    v-for="assignment in gradebook.assignments"
                    :key="assignment.id"
                    class="px-4 py-3 font-medium"
                  >
                    {{ assignment.title }}
                    <span class="block text-xs font-normal text-neutral-500 dark:text-neutral-400">
                      Thang {{ formatScore(assignment.maxScore) }} ·
                      {{ assignment.gradesPublished ? 'đã công bố' : 'chưa công bố' }}
                    </span>
                  </th>
                  <th class="px-4 py-3 font-medium">Trung bình</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="row in gradebook.rows"
                  :key="row.studentUserId"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                >
                  <td class="px-4 py-3">
                    <div class="font-medium">{{ row.studentName }}</div>
                    <div class="text-neutral-500 dark:text-neutral-400">{{ row.studentEmail }}</div>
                  </td>
                  <td v-for="cell in row.cells" :key="cell.assignmentId" class="px-4 py-3">
                    <template v-if="cell.score !== null">
                      <span class="font-medium">{{ formatScore(cell.score) }}</span>
                    </template>
                    <span v-else class="text-neutral-500 dark:text-neutral-400">
                      {{ cell.submitted ? 'Đã nộp' : 'Chưa nộp' }}
                    </span>
                    <UBadge v-if="cell.isLate" color="warning" variant="soft" class="ml-1">
                      Muộn
                    </UBadge>
                  </td>
                  <td class="px-4 py-3 font-medium">
                    {{
                      row.averagePercent === null
                        ? '—'
                        : `${formatScore(row.averagePercent)}%`
                    }}
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
      </section>
    </template>
  </div>
</template>
