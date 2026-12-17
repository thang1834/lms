<script setup lang="ts">
import type {
  Class,
  ClonedAssignment,
  ExerciseTemplate,
  ExerciseTemplateRequest,
  PedagogyAttentionLevel,
  PedagogyNote,
  PedagogyNoteCategory,
  PedagogyNoteRequest,
  PedagogyStudent,
} from '@lms/api-client';

// Internal pedagogy notebook + personal exercise template bank
// (phase 6, issue #10, FR-PEDAGOGY-01 + FR-ASG-BANK-01). The
// notebook is private: only staff responsible for a student
// (teaching/assisting a class with an active enrollment) read
// it, SUPER_ADMIN/ACADEMIC_MANAGER read center-wide without
// writing, and each author edits only their own notes. The
// template bank is personal; cloning creates a real assignment
// (draft by default) in a class the teacher teaches. The
// backend re-checks every scope on each request.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isOversight = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const isStaff = computed(() => ['TEACHER', 'TA'].some((role) => auth.roles.includes(role)));
const isTeacher = computed(() => auth.roles.includes('TEACHER'));

const CATEGORY_LABELS: Record<PedagogyNoteCategory, string> = {
  progress: 'Tiến trình nhận thức',
  habit: 'Thói quen học tập',
  difficulty: 'Khó khăn cần kèm',
  behavior: 'Thái độ / hành vi',
  other: 'Khác',
};
const ATTENTION_LABELS: Record<PedagogyAttentionLevel, string> = {
  normal: 'Bình thường',
  watch: 'Cần theo dõi',
  urgent: 'Khẩn cấp',
};
const ATTENTION_COLORS: Record<PedagogyAttentionLevel, 'neutral' | 'warning' | 'error'> = {
  normal: 'neutral',
  watch: 'warning',
  urgent: 'error',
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

// --- Classes (note context + clone target) -------------------------
const classes = ref<Class[]>([]);
const classOptions = computed(() =>
  classes.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);
const myTeachingClassOptions = computed(() =>
  classes.value
    .filter((item) => item.teacherId === auth.user?.id && item.status !== 'cancelled')
    .map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);

async function loadClasses() {
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
  } catch {
    classes.value = [];
  }
}

// --- Pedagogy notebook ---------------------------------------------
const students = ref<PedagogyStudent[]>([]);
const studentTotal = ref(0);
const studentPage = ref(1);
const studentPerPage = 20;
const studentSearch = ref('');
const studentsLoading = ref(true);
const studentsError = ref<string | null>(null);
const selectedStudent = ref<PedagogyStudent | null>(null);

const notes = ref<PedagogyNote[]>([]);
const noteTotal = ref(0);
const notePage = ref(1);
const notePerPage = 20;
const notesLoading = ref(false);
const categoryFilter = ref<'all' | PedagogyNoteCategory>('all');
const attentionFilter = ref<'all' | PedagogyAttentionLevel>('all');

const noteForm = reactive({
  editingId: '' as string,
  classId: '' as string,
  category: 'progress' as PedagogyNoteCategory,
  attentionLevel: 'normal' as PedagogyAttentionLevel,
  title: '',
  content: '',
  pinned: false,
});
const noteSaving = ref(false);

async function loadStudents() {
  studentsLoading.value = true;
  studentsError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(studentPage.value),
      perPage: String(studentPerPage),
    });
    if (studentSearch.value.trim()) params.set('q', studentSearch.value.trim());
    const result = await api.getPage<PedagogyStudent>(
      `/api/v1/teacher/pedagogy/students?${params.toString()}`,
    );
    students.value = result.items;
    studentTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    studentsError.value = errorMessage(error);
    students.value = [];
    studentTotal.value = 0;
  } finally {
    studentsLoading.value = false;
  }
}

async function loadNotes() {
  if (!selectedStudent.value) return;
  notesLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(notePage.value),
      perPage: String(notePerPage),
    });
    if (categoryFilter.value !== 'all') params.set('category', categoryFilter.value);
    if (attentionFilter.value !== 'all') params.set('attentionLevel', attentionFilter.value);
    const result = await api.getPage<PedagogyNote>(
      `/api/v1/teacher/pedagogy/students/${selectedStudent.value.studentId}/notes?${params.toString()}`,
    );
    notes.value = result.items;
    noteTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    notes.value = [];
    noteTotal.value = 0;
  } finally {
    notesLoading.value = false;
  }
}

function selectStudent(student: PedagogyStudent) {
  selectedStudent.value = student;
  notePage.value = 1;
  resetNoteForm();
  void loadNotes();
}

function resetNoteForm() {
  noteForm.editingId = '';
  noteForm.classId = '';
  noteForm.category = 'progress';
  noteForm.attentionLevel = 'normal';
  noteForm.title = '';
  noteForm.content = '';
  noteForm.pinned = false;
}

function editNote(note: PedagogyNote) {
  noteForm.editingId = note.id;
  noteForm.classId = note.classId ?? '';
  noteForm.category = note.category;
  noteForm.attentionLevel = note.attentionLevel;
  noteForm.title = note.title ?? '';
  noteForm.content = note.content;
  noteForm.pinned = note.pinned;
}

async function saveNote() {
  if (!selectedStudent.value) return;
  if (!noteForm.content.trim()) {
    toast.add({ title: 'Nhập nội dung ghi chú sư phạm.', color: 'error' });
    return;
  }
  const body: PedagogyNoteRequest = {
    classId: noteForm.classId || null,
    category: noteForm.category,
    attentionLevel: noteForm.attentionLevel,
    title: noteForm.title.trim() || null,
    content: noteForm.content.trim(),
    pinned: noteForm.pinned,
  };
  noteSaving.value = true;
  try {
    if (noteForm.editingId) {
      await api.put<PedagogyNote>(`/api/v1/teacher/pedagogy/notes/${noteForm.editingId}`, body);
      toast.add({ title: 'Đã cập nhật ghi chú sư phạm.', color: 'success' });
    } else {
      await api.post<PedagogyNote>(
        `/api/v1/teacher/pedagogy/students/${selectedStudent.value.studentId}/notes`,
        body,
      );
      toast.add({ title: 'Đã thêm ghi chú sư phạm.', color: 'success' });
    }
    resetNoteForm();
    await Promise.all([loadNotes(), loadStudents()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    noteSaving.value = false;
  }
}

async function deleteNote(note: PedagogyNote) {
  try {
    await api.delete<void>(`/api/v1/teacher/pedagogy/notes/${note.id}`);
    toast.add({ title: 'Đã xoá ghi chú sư phạm.', color: 'success' });
    if (noteForm.editingId === note.id) resetNoteForm();
    await Promise.all([loadNotes(), loadStudents()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

// --- Exercise template bank ----------------------------------------
const templates = ref<ExerciseTemplate[]>([]);
const templateTotal = ref(0);
const templatePage = ref(1);
const templatePerPage = 20;
const templateSearch = ref('');
const templatesLoading = ref(true);
const templatesError = ref<string | null>(null);

const templateForm = reactive({
  editingId: '' as string,
  title: '',
  description: '',
  starterCode: '',
  testCases: '',
  category: '',
  maxScore: 10,
  weight: 1,
  allowLate: true,
});
const templateSaving = ref(false);

const cloneForm = reactive({
  templateId: '' as string,
  templateTitle: '',
  classId: '' as string,
  dueAt: '',
  status: 'draft' as 'draft' | 'published',
});
const cloning = ref(false);
const lastClone = ref<ClonedAssignment | null>(null);

async function loadTemplates() {
  if (!isStaff.value) {
    templatesLoading.value = false;
    return;
  }
  templatesLoading.value = true;
  templatesError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(templatePage.value),
      perPage: String(templatePerPage),
    });
    if (templateSearch.value.trim()) params.set('q', templateSearch.value.trim());
    const result = await api.getPage<ExerciseTemplate>(
      `/api/v1/teacher/exercise-templates?${params.toString()}`,
    );
    templates.value = result.items;
    templateTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    templatesError.value = errorMessage(error);
    templates.value = [];
    templateTotal.value = 0;
  } finally {
    templatesLoading.value = false;
  }
}

function resetTemplateForm() {
  templateForm.editingId = '';
  templateForm.title = '';
  templateForm.description = '';
  templateForm.starterCode = '';
  templateForm.testCases = '';
  templateForm.category = '';
  templateForm.maxScore = 10;
  templateForm.weight = 1;
  templateForm.allowLate = true;
}

function editTemplate(template: ExerciseTemplate) {
  templateForm.editingId = template.id;
  templateForm.title = template.title;
  templateForm.description = template.description ?? '';
  templateForm.starterCode = template.starterCode ?? '';
  templateForm.testCases = template.testCases ?? '';
  templateForm.category = template.category ?? '';
  templateForm.maxScore = template.maxScore;
  templateForm.weight = template.weight;
  templateForm.allowLate = template.allowLate;
}

async function saveTemplate() {
  if (!templateForm.title.trim()) {
    toast.add({ title: 'Nhập tiêu đề bài tập mẫu.', color: 'error' });
    return;
  }
  const body: ExerciseTemplateRequest = {
    title: templateForm.title.trim(),
    description: templateForm.description.trim() || null,
    starterCode: templateForm.starterCode.trim() || null,
    testCases: templateForm.testCases.trim() || null,
    category: templateForm.category.trim() || null,
    maxScore: templateForm.maxScore,
    weight: templateForm.weight,
    allowLate: templateForm.allowLate,
  };
  templateSaving.value = true;
  try {
    if (templateForm.editingId) {
      await api.put<ExerciseTemplate>(
        `/api/v1/teacher/exercise-templates/${templateForm.editingId}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật bài tập mẫu.', color: 'success' });
    } else {
      await api.post<ExerciseTemplate>('/api/v1/teacher/exercise-templates', body);
      toast.add({ title: 'Đã thêm bài tập mẫu vào ngân hàng.', color: 'success' });
    }
    resetTemplateForm();
    await loadTemplates();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    templateSaving.value = false;
  }
}

async function deleteTemplate(template: ExerciseTemplate) {
  try {
    await api.delete<void>(`/api/v1/teacher/exercise-templates/${template.id}`);
    toast.add({ title: 'Đã xoá bài tập mẫu.', color: 'success' });
    if (templateForm.editingId === template.id) resetTemplateForm();
    await loadTemplates();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

function startClone(template: ExerciseTemplate) {
  cloneForm.templateId = template.id;
  cloneForm.templateTitle = template.title;
  cloneForm.classId = myTeachingClassOptions.value[0]?.value ?? '';
  cloneForm.dueAt = '';
  cloneForm.status = 'draft';
  lastClone.value = null;
}

async function cloneTemplate() {
  if (!cloneForm.templateId || !cloneForm.classId) {
    toast.add({ title: 'Chọn lớp đích để nhân bản bài tập.', color: 'error' });
    return;
  }
  cloning.value = true;
  try {
    lastClone.value = await api.post<ClonedAssignment>(
      `/api/v1/teacher/exercise-templates/${cloneForm.templateId}/clone`,
      {
        classId: cloneForm.classId,
        dueAt: cloneForm.dueAt ? new Date(cloneForm.dueAt).toISOString() : null,
        status: cloneForm.status,
      },
    );
    toast.add({
      title: `Đã nhân bản thành bài tập lớp ${lastClone.value.classCode} (${lastClone.value.status === 'draft' ? 'bản nháp' : 'đã công bố'}).`,
      color: 'success',
    });
    cloneForm.templateId = '';
    await loadTemplates();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    cloning.value = false;
  }
}

watch(studentPage, loadStudents);
watch(notePage, loadNotes);
watch([categoryFilter, attentionFilter], () => {
  notePage.value = 1;
  void loadNotes();
});
watch(templatePage, loadTemplates);
onMounted(() => {
  void loadStudents();
  void loadTemplates();
  void loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Sổ sư phạm &amp; ngân hàng bài tập mẫu</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Ghi chú sư phạm nội bộ về từng học viên chỉ giáo viên/trợ giảng phụ trách xem được (học
        viên và phụ huynh không thấy); quản lý học thuật xem toàn trung tâm ở chế độ chỉ đọc.
        Ngân hàng bài tập mẫu là của riêng bạn, nhân bản một chạm sang lớp mới thành bài tập thật.
      </p>
    </div>

    <UCard>
      <template #header>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h2 class="font-semibold">Sổ sư phạm theo học viên</h2>
          <UBadge v-if="isOversight" color="neutral" variant="soft">
            Quản lý học thuật: chỉ đọc toàn trung tâm
          </UBadge>
        </div>
      </template>
      <div class="space-y-4">
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm học viên">
            <UInput
              v-model="studentSearch"
              class="w-64"
              placeholder="Tên hoặc email học viên"
              @keyup.enter="studentPage = 1; loadStudents()"
            />
          </UFormField>
          <UButton
            icon="i-lucide-search"
            variant="soft"
            :loading="studentsLoading"
            @click="studentPage = 1; loadStudents()"
          >
            Tìm
          </UButton>
          <UBadge color="neutral" variant="soft">{{ studentTotal }} học viên</UBadge>
        </div>

        <UAlert
          v-if="studentsError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="studentsError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadStudents">Thử lại</UButton>
          </template>
        </UAlert>
        <div v-else-if="studentsLoading && students.length === 0" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <p v-else-if="students.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
          Chưa có học viên nào bạn phụ trách trong phạm vi sổ sư phạm.
        </p>
        <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
          <li
            v-for="student in students"
            :key="student.studentId"
            class="flex flex-wrap items-center justify-between gap-2 py-3"
          >
            <div>
              <p class="font-medium">{{ student.studentName }}</p>
              <p class="text-xs text-neutral-500 dark:text-neutral-400">
                {{ student.studentEmail }}
                <span v-if="student.responsibleClassCodes.length">
                  · Lớp bạn phụ trách: {{ student.responsibleClassCodes.join(', ') }}
                </span>
                <span v-if="student.lastNoteAt">
                  · Ghi chú mới nhất {{ formatDateTime(student.lastNoteAt) }}
                </span>
              </p>
            </div>
            <div class="flex items-center gap-2">
              <UBadge color="neutral" variant="soft">{{ student.noteCount }} ghi chú</UBadge>
              <UBadge v-if="student.attentionNoteCount" color="warning" variant="soft">
                {{ student.attentionNoteCount }} cần theo dõi
              </UBadge>
              <UButton size="sm" variant="soft" @click="selectStudent(student)">Mở sổ</UButton>
            </div>
          </li>
        </ul>
        <UPagination
          v-if="studentTotal > studentPerPage"
          v-model:page="studentPage"
          :total="studentTotal"
          :items-per-page="studentPerPage"
        />

        <template v-if="selectedStudent">
          <div class="rounded-lg border border-neutral-200 p-4 dark:border-neutral-800">
            <h3 class="font-semibold">Sổ của {{ selectedStudent.studentName }}</h3>

            <div v-if="isStaff" class="mt-4 space-y-3">
              <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
                <UFormField label="Phân loại">
                  <USelect
                    v-model="noteForm.category"
                    :items="[
                      { label: 'Tiến trình nhận thức', value: 'progress' },
                      { label: 'Thói quen học tập', value: 'habit' },
                      { label: 'Khó khăn cần kèm', value: 'difficulty' },
                      { label: 'Thái độ / hành vi', value: 'behavior' },
                      { label: 'Khác', value: 'other' },
                    ]"
                    class="w-full"
                  />
                </UFormField>
                <UFormField label="Mức chú ý">
                  <USelect
                    v-model="noteForm.attentionLevel"
                    :items="[
                      { label: 'Bình thường', value: 'normal' },
                      { label: 'Cần theo dõi', value: 'watch' },
                      { label: 'Khẩn cấp', value: 'urgent' },
                    ]"
                    class="w-full"
                  />
                </UFormField>
                <UFormField label="Lớp quan sát" hint="Tuỳ chọn">
                  <USelect
                    v-model="noteForm.classId"
                    :items="[{ label: 'Không gắn lớp', value: '' }, ...classOptions]"
                    class="w-full"
                  />
                </UFormField>
                <UFormField label="Tiêu đề" hint="Tuỳ chọn, tối đa 200 ký tự">
                  <UInput v-model="noteForm.title" class="w-full" placeholder="Ví dụ: Tuần 3" />
                </UFormField>
              </div>
              <UFormField label="Nội dung ghi chú nội bộ" hint="Tối đa 5000 ký tự">
                <UTextarea
                  v-model="noteForm.content"
                  class="w-full"
                  :rows="3"
                  placeholder="Ví dụ: Hiểu vòng lặp nhưng còn yếu đệ quy, cần kèm riêng 15 phút sau buổi tới."
                />
              </UFormField>
              <div class="flex flex-wrap items-center gap-3">
                <USwitch v-model="noteForm.pinned" label="Ghim lên đầu sổ" />
                <UButton icon="i-lucide-notebook-pen" :loading="noteSaving" @click="saveNote">
                  {{ noteForm.editingId ? 'Cập nhật ghi chú' : 'Thêm ghi chú' }}
                </UButton>
                <UButton v-if="noteForm.editingId" variant="ghost" @click="resetNoteForm">
                  Huỷ sửa
                </UButton>
              </div>
            </div>
            <p v-else class="mt-2 text-sm text-neutral-500 dark:text-neutral-400">
              Bạn đang xem ở chế độ chỉ đọc của quản lý học thuật.
            </p>

            <div class="mt-4 flex flex-wrap items-end gap-3">
              <UFormField label="Lọc phân loại">
                <USelect
                  v-model="categoryFilter"
                  :items="[
                    { label: 'Tất cả', value: 'all' },
                    { label: 'Tiến trình nhận thức', value: 'progress' },
                    { label: 'Thói quen học tập', value: 'habit' },
                    { label: 'Khó khăn cần kèm', value: 'difficulty' },
                    { label: 'Thái độ / hành vi', value: 'behavior' },
                    { label: 'Khác', value: 'other' },
                  ]"
                  class="w-52"
                />
              </UFormField>
              <UFormField label="Lọc mức chú ý">
                <USelect
                  v-model="attentionFilter"
                  :items="[
                    { label: 'Tất cả', value: 'all' },
                    { label: 'Bình thường', value: 'normal' },
                    { label: 'Cần theo dõi', value: 'watch' },
                    { label: 'Khẩn cấp', value: 'urgent' },
                  ]"
                  class="w-44"
                />
              </UFormField>
              <UBadge color="neutral" variant="soft">{{ noteTotal }} ghi chú</UBadge>
            </div>

            <div v-if="notesLoading && notes.length === 0" class="mt-4 space-y-2" aria-busy="true">
              <USkeleton v-for="index in 2" :key="index" class="h-20" />
            </div>
            <p
              v-else-if="notes.length === 0"
              class="mt-4 text-sm text-neutral-500 dark:text-neutral-400"
            >
              Chưa có ghi chú nào cho học viên này.
            </p>
            <ul v-else class="mt-4 space-y-3">
              <li
                v-for="note in notes"
                :key="note.id"
                class="rounded-md border border-neutral-200 p-3 dark:border-neutral-800"
              >
                <div class="flex flex-wrap items-center gap-2">
                  <UBadge v-if="note.pinned" color="primary" variant="soft">Đã ghim</UBadge>
                  <UBadge color="neutral" variant="soft">{{ CATEGORY_LABELS[note.category] }}</UBadge>
                  <UBadge :color="ATTENTION_COLORS[note.attentionLevel]" variant="soft">
                    {{ ATTENTION_LABELS[note.attentionLevel] }}
                  </UBadge>
                  <span v-if="note.title" class="font-medium">{{ note.title }}</span>
                </div>
                <p class="mt-2 whitespace-pre-wrap text-sm">{{ note.content }}</p>
                <p class="mt-2 text-xs text-neutral-500 dark:text-neutral-400">
                  {{ note.authorName }} · {{ formatDateTime(note.createdAt) }}
                  <span v-if="note.classCode"> · Lớp {{ note.classCode }}</span>
                </p>
                <div v-if="note.mine && isStaff" class="mt-2 flex gap-2">
                  <UButton size="xs" variant="soft" icon="i-lucide-pencil" @click="editNote(note)">
                    Sửa
                  </UButton>
                  <UButton
                    size="xs"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    @click="deleteNote(note)"
                  >
                    Xoá
                  </UButton>
                </div>
              </li>
            </ul>
            <UPagination
              v-if="noteTotal > notePerPage"
              v-model:page="notePage"
              :total="noteTotal"
              :items-per-page="notePerPage"
              class="mt-4"
            />
          </div>
        </template>
      </div>
    </UCard>

    <UCard v-if="isStaff">
      <template #header>
        <h2 class="font-semibold">Ngân hàng bài tập mẫu cá nhân</h2>
      </template>
      <div class="space-y-4">
        <div class="grid gap-3 sm:grid-cols-2">
          <UFormField label="Tiêu đề bài tập mẫu" hint="Tối đa 200 ký tự, không trùng trong ngân hàng">
            <UInput v-model="templateForm.title" class="w-full" placeholder="Ví dụ: Vòng lặp lồng nhau" />
          </UFormField>
          <UFormField label="Nhóm / chủ đề" hint="Tuỳ chọn, tối đa 80 ký tự">
            <UInput v-model="templateForm.category" class="w-full" placeholder="Ví dụ: Python cơ bản" />
          </UFormField>
        </div>
        <UFormField label="Mô tả đề bài" hint="Tuỳ chọn, tối đa 5000 ký tự; học viên thấy khi công bố">
          <UTextarea v-model="templateForm.description" class="w-full" :rows="3" />
        </UFormField>
        <div class="grid gap-3 lg:grid-cols-2">
          <UFormField label="Starter code" hint="Lưu trong ngân hàng, chưa chép sang học viên">
            <UTextarea v-model="templateForm.starterCode" class="w-full font-mono" :rows="4" />
          </UFormField>
          <UFormField label="Bộ test case" hint="Chỉ giáo viên thấy, không lộ cho học viên">
            <UTextarea v-model="templateForm.testCases" class="w-full font-mono" :rows="4" />
          </UFormField>
        </div>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Điểm tối đa">
            <UInput v-model.number="templateForm.maxScore" type="number" class="w-32" />
          </UFormField>
          <UFormField label="Hệ số điểm">
            <UInput v-model.number="templateForm.weight" type="number" class="w-32" />
          </UFormField>
          <USwitch v-model="templateForm.allowLate" label="Cho phép nộp muộn" />
          <UButton icon="i-lucide-save" :loading="templateSaving" @click="saveTemplate">
            {{ templateForm.editingId ? 'Cập nhật mẫu' : 'Thêm vào ngân hàng' }}
          </UButton>
          <UButton v-if="templateForm.editingId" variant="ghost" @click="resetTemplateForm">
            Huỷ sửa
          </UButton>
        </div>

        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm trong ngân hàng">
            <UInput
              v-model="templateSearch"
              class="w-64"
              placeholder="Tiêu đề, mô tả hoặc nhóm"
              @keyup.enter="templatePage = 1; loadTemplates()"
            />
          </UFormField>
          <UButton
            icon="i-lucide-search"
            variant="soft"
            :loading="templatesLoading"
            @click="templatePage = 1; loadTemplates()"
          >
            Tìm
          </UButton>
          <UBadge color="neutral" variant="soft">{{ templateTotal }} mẫu</UBadge>
        </div>

        <UAlert
          v-if="templatesError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="templatesError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadTemplates">Thử lại</UButton>
          </template>
        </UAlert>
        <div
          v-else-if="templatesLoading && templates.length === 0"
          class="space-y-2"
          aria-busy="true"
        >
          <USkeleton v-for="index in 2" :key="index" class="h-20" />
        </div>
        <p
          v-else-if="templates.length === 0"
          class="text-sm text-neutral-500 dark:text-neutral-400"
        >
          Ngân hàng của bạn đang trống. Thêm bài tập mẫu đầu tiên ở biểu mẫu trên.
        </p>
        <ul v-else class="space-y-3">
          <li
            v-for="template in templates"
            :key="template.id"
            class="rounded-md border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div>
                <p class="font-medium">{{ template.title }}</p>
                <p class="text-xs text-neutral-500 dark:text-neutral-400">
                  <span v-if="template.category">{{ template.category }} · </span>
                  Điểm tối đa {{ template.maxScore }} · Hệ số {{ template.weight }} ·
                  Đã nhân bản {{ template.cloneCount }} lần
                  <span v-if="template.lastClonedAt">
                    · gần nhất {{ formatDateTime(template.lastClonedAt) }}
                  </span>
                </p>
              </div>
              <div class="flex flex-wrap gap-2">
                <UButton
                  v-if="isTeacher"
                  size="xs"
                  icon="i-lucide-copy-plus"
                  @click="startClone(template)"
                >
                  Nhân bản sang lớp
                </UButton>
                <UButton size="xs" variant="soft" icon="i-lucide-pencil" @click="editTemplate(template)">
                  Sửa
                </UButton>
                <UButton
                  size="xs"
                  color="error"
                  variant="soft"
                  icon="i-lucide-trash-2"
                  @click="deleteTemplate(template)"
                >
                  Xoá
                </UButton>
              </div>
            </div>
            <p v-if="template.description" class="mt-2 whitespace-pre-wrap text-sm">
              {{ template.description }}
            </p>
            <p class="mt-1 text-xs text-neutral-500 dark:text-neutral-400">
              <span v-if="template.starterCode">Có starter code. </span>
              <span v-if="template.testCases">Có bộ test case (chỉ bạn thấy).</span>
            </p>
          </li>
        </ul>
        <UPagination
          v-if="templateTotal > templatePerPage"
          v-model:page="templatePage"
          :total="templateTotal"
          :items-per-page="templatePerPage"
        />

        <div
          v-if="cloneForm.templateId"
          class="rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <h3 class="font-semibold">Nhân bản “{{ cloneForm.templateTitle }}” sang lớp mới</h3>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Tạo bài tập thật trong lớp đích. Mặc định là bản nháp để bạn rà lại trước khi công bố;
            starter code và test case ở lại trong ngân hàng, không lộ cho học viên.
          </p>
          <div class="mt-3 flex flex-wrap items-end gap-3">
            <UFormField label="Lớp đích (lớp bạn dạy)">
              <USelect
                v-model="cloneForm.classId"
                :items="myTeachingClassOptions"
                placeholder="Chọn lớp"
                class="w-64"
              />
            </UFormField>
            <UFormField label="Hạn nộp" hint="Tuỳ chọn">
              <UInput v-model="cloneForm.dueAt" type="datetime-local" class="w-56" />
            </UFormField>
            <UFormField label="Trạng thái">
              <USelect
                v-model="cloneForm.status"
                :items="[
                  { label: 'Bản nháp (chưa cho học viên thấy)', value: 'draft' },
                  { label: 'Công bố ngay', value: 'published' },
                ]"
                class="w-64"
              />
            </UFormField>
            <UButton icon="i-lucide-copy-plus" :loading="cloning" @click="cloneTemplate">
              Nhân bản
            </UButton>
            <UButton variant="ghost" @click="cloneForm.templateId = ''">Huỷ</UButton>
          </div>
        </div>
        <UAlert
          v-if="lastClone"
          color="success"
          variant="soft"
          icon="i-lucide-circle-check"
          :title="`Đã tạo bài tập “${lastClone.title}” cho lớp ${lastClone.classCode} (${lastClone.status === 'draft' ? 'bản nháp' : 'đã công bố'}). Mẫu đã nhân bản ${lastClone.templateCloneCount} lần.`"
        />
      </div>
    </UCard>
  </div>
</template>
