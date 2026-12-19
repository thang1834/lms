<script setup lang="ts">
import { useForm } from 'vee-validate';

import type { Course, Subject } from '@lms/api-client';

// Subject and course master data (phase 2, issue #5). Every center
// role reads (backend narrows non-staff to active subjects and
// published courses); SUPER_ADMIN and ACADEMIC_MANAGER manage and
// publish (RBAC matrix 3.2). Hiding buttons is only presentation.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const SUBJECT_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  inactive: 'Tạm ngưng',
};
const COURSE_STATUS_LABELS: Record<string, string> = {
  draft: 'Bản nháp',
  published: 'Đang mở',
  archived: 'Đã ngừng',
};
const AUDIENCE_LABELS: Record<string, string> = {
  children: 'Trẻ em',
  students: 'Học sinh/sinh viên',
  working_learners: 'Người đi làm',
  all: 'Mọi đối tượng',
};

const STAFF = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'];
const isStaff = computed(() => STAFF.some((role) => auth.roles.includes(role)));
const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

function formatVnd(value: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(value)} ₫`;
}
function ageLabel(course: Course): string {
  if (course.minAge != null && course.maxAge != null)
    return `${course.minAge}–${course.maxAge} tuổi`;
  if (course.minAge != null) return `Từ ${course.minAge} tuổi`;
  if (course.maxAge != null) return `Đến ${course.maxAge} tuổi`;
  return '—';
}

// --- Subjects -------------------------------------------------------
const subjects = ref<Subject[]>([]);
const subjectTotal = ref(0);
const subjectPage = ref(1);
const subjectPerPage = ref(20);
const route = useRoute();
const subjectSearch = ref(String(route.query.search ?? ''));
const subjectStatus = ref('all');
const subjectsLoading = ref(true);
const subjectsError = ref<string | null>(null);
const allSubjects = ref<Subject[]>([]);

async function loadSubjects() {
  subjectsLoading.value = true;
  subjectsError.value = null;
  const params = new URLSearchParams({
    page: String(subjectPage.value),
    perPage: String(subjectPerPage.value),
  });
  if (subjectSearch.value.trim()) params.set('search', subjectSearch.value.trim());
  if (isStaff.value && subjectStatus.value !== 'all') params.set('status', subjectStatus.value);
  try {
    const result = await api.getPage<Subject>(`/api/v1/subjects?${params}`);
    subjects.value = result.items;
    subjectTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    subjectsError.value = errorMessage(error);
  } finally {
    subjectsLoading.value = false;
  }
}

async function loadAllSubjects() {
  try {
    const result = await api.getPage<Subject>('/api/v1/subjects?page=1&perPage=100');
    allSubjects.value = result.items;
  } catch {
    allSubjects.value = subjects.value;
  }
}

// --- Courses --------------------------------------------------------
const courses = ref<Course[]>([]);
const courseTotal = ref(0);
const coursePage = ref(1);
const coursePerPage = ref(20);
const courseSearch = ref(String(route.query.courseSearch ?? ''));
const courseStatus = ref('all');
const courseSubjectFilter = ref('all');
const courseAudienceFilter = ref('all');
const coursesLoading = ref(true);
const coursesError = ref<string | null>(null);

async function loadCourses() {
  coursesLoading.value = true;
  coursesError.value = null;
  const params = new URLSearchParams({
    page: String(coursePage.value),
    perPage: String(coursePerPage.value),
  });
  if (courseSearch.value.trim()) params.set('search', courseSearch.value.trim());
  if (isStaff.value && courseStatus.value !== 'all') params.set('status', courseStatus.value);
  if (courseSubjectFilter.value !== 'all') params.set('subjectId', courseSubjectFilter.value);
  if (courseAudienceFilter.value !== 'all')
    params.set('targetAudience', courseAudienceFilter.value);
  try {
    const result = await api.getPage<Course>(`/api/v1/courses?${params}`);
    courses.value = result.items;
    courseTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    coursesError.value = errorMessage(error);
  } finally {
    coursesLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadSubjects(), loadCourses()]);
  await loadAllSubjects();
}

function debounceLoad(search: Ref<string>, page: Ref<number>, load: () => Promise<void>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  watch(search, () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      page.value = 1;
      void load();
    }, 400);
  });
}
debounceLoad(subjectSearch, subjectPage, loadSubjects);
debounceLoad(courseSearch, coursePage, loadCourses);
watch([subjectStatus, subjectPerPage], () => {
  subjectPage.value = 1;
  void loadSubjects();
});
watch([courseStatus, courseSubjectFilter, courseAudienceFilter, coursePerPage], () => {
  coursePage.value = 1;
  void loadCourses();
});
watch(subjectPage, loadSubjects);
watch(coursePage, loadCourses);
onMounted(reloadAll);

// --- Panels ---------------------------------------------------------
type Panel =
  | { kind: 'create-subject' }
  | { kind: 'edit-subject'; subject: Subject }
  | { kind: 'delete-subject'; subject: Subject }
  | { kind: 'create-course' }
  | { kind: 'edit-course'; course: Course }
  | { kind: 'delete-course'; course: Course }
  | null;
const panel = ref<Panel>(null);
const panelError = ref<string | null>(null);
const busy = ref(false);

const subjectForm = useForm({
  validationSchema: toTypedSchema(subjectSchema),
  initialValues: { code: '', name: '', description: '', status: 'active' as 'active' | 'inactive' },
});
const [subjectCode, subjectCodeAttrs] = subjectForm.defineField('code');
const [subjectName, subjectNameAttrs] = subjectForm.defineField('name');
const [subjectDescription, subjectDescriptionAttrs] = subjectForm.defineField('description');
const [subjectStatusField] = subjectForm.defineField('status');

const courseForm = useForm({
  validationSchema: toTypedSchema(courseSchema),
  initialValues: {
    subjectId: '',
    code: '',
    name: '',
    description: '',
    targetAudience: 'all' as 'children' | 'students' | 'working_learners' | 'all',
    minAge: null as number | null,
    maxAge: null as number | null,
    totalSessions: 24,
    sessionDurationMinutes: 90,
    tuitionFeeVnd: 0,
    status: 'draft' as 'draft' | 'published' | 'archived',
  },
});
const [courseSubjectId] = courseForm.defineField('subjectId');
const [courseCode, courseCodeAttrs] = courseForm.defineField('code');
const [courseName, courseNameAttrs] = courseForm.defineField('name');
const [courseDescription, courseDescriptionAttrs] = courseForm.defineField('description');
const [courseAudience] = courseForm.defineField('targetAudience');
const [courseMinAge, courseMinAgeAttrs] = courseForm.defineField('minAge');
const [courseMaxAge, courseMaxAgeAttrs] = courseForm.defineField('maxAge');
// The age bounds are nullable in the schema (null clears the bound on
// the server), while the number input models an empty value as
// undefined; bridge the two without changing the submitted payload.
const courseMinAgeModel = computed({
  get: () => courseMinAge.value ?? undefined,
  set: (value: number | undefined) => {
    courseMinAge.value = value ?? null;
  },
});
const courseMaxAgeModel = computed({
  get: () => courseMaxAge.value ?? undefined,
  set: (value: number | undefined) => {
    courseMaxAge.value = value ?? null;
  },
});
const [courseSessions, courseSessionsAttrs] = courseForm.defineField('totalSessions');
const [courseDuration, courseDurationAttrs] = courseForm.defineField('sessionDurationMinutes');
const [courseFee, courseFeeAttrs] = courseForm.defineField('tuitionFeeVnd');
const [courseStatusField] = courseForm.defineField('status');

function openPanel(next: Panel) {
  panel.value = next;
  panelError.value = null;
  if (next?.kind === 'create-subject') {
    subjectForm.resetForm({ values: { code: '', name: '', description: '', status: 'active' } });
  }
  if (next?.kind === 'edit-subject') {
    subjectForm.resetForm({
      values: {
        code: next.subject.code,
        name: next.subject.name,
        description: next.subject.description ?? '',
        status: next.subject.status === 'inactive' ? 'inactive' : 'active',
      },
    });
  }
  if (next?.kind === 'create-course') {
    courseForm.resetForm({
      values: {
        subjectId: allSubjects.value[0]?.id ?? '',
        code: '',
        name: '',
        description: '',
        targetAudience: 'all',
        minAge: null,
        maxAge: null,
        totalSessions: 24,
        sessionDurationMinutes: 90,
        tuitionFeeVnd: 0,
        status: 'draft',
      },
    });
  }
  if (next?.kind === 'edit-course') {
    courseForm.resetForm({
      values: {
        subjectId: next.course.subjectId,
        code: next.course.code,
        name: next.course.name,
        description: next.course.description ?? '',
        targetAudience: next.course.targetAudience as
          | 'children'
          | 'students'
          | 'working_learners'
          | 'all',
        minAge: next.course.minAge,
        maxAge: next.course.maxAge,
        totalSessions: next.course.totalSessions,
        sessionDurationMinutes: next.course.sessionDurationMinutes,
        tuitionFeeVnd: next.course.tuitionFeeVnd,
        status: next.course.status as 'draft' | 'published' | 'archived',
      },
    });
  }
}

function closePanel() {
  panel.value = null;
  panelError.value = null;
}

const submitSubject = subjectForm.handleSubmit(async (values) => {
  panelError.value = null;
  const body = {
    name: values.name,
    description: values.description?.trim() ? values.description.trim() : null,
    status: values.status,
  };
  try {
    if (panel.value?.kind === 'edit-subject') {
      await api.put<Subject>(`/api/v1/subjects/${panel.value.subject.id}`, body);
      toast.add({ title: 'Đã cập nhật môn học.', color: 'success' });
    } else {
      await api.post<Subject>('/api/v1/subjects', { code: values.code, ...body });
      toast.add({ title: 'Đã tạo môn học.', color: 'success' });
    }
    closePanel();
    await reloadAll();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

const submitCourse = courseForm.handleSubmit(async (values) => {
  panelError.value = null;
  const body = {
    subjectId: values.subjectId,
    name: values.name,
    description: values.description?.trim() ? values.description.trim() : null,
    targetAudience: values.targetAudience,
    minAge: values.minAge ?? null,
    maxAge: values.maxAge ?? null,
    totalSessions: values.totalSessions,
    sessionDurationMinutes: values.sessionDurationMinutes,
    tuitionFeeVnd: values.tuitionFeeVnd,
    status: values.status,
  };
  try {
    if (panel.value?.kind === 'edit-course') {
      await api.put<Course>(`/api/v1/courses/${panel.value.course.id}`, body);
      toast.add({ title: 'Đã cập nhật khoá học.', color: 'success' });
    } else {
      await api.post<Course>('/api/v1/courses', { code: values.code, ...body });
      toast.add({ title: 'Đã tạo khoá học.', color: 'success' });
    }
    closePanel();
    await reloadAll();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

async function confirmDelete() {
  if (panel.value?.kind !== 'delete-subject' && panel.value?.kind !== 'delete-course') return;
  busy.value = true;
  panelError.value = null;
  try {
    if (panel.value.kind === 'delete-subject') {
      await api.delete(`/api/v1/subjects/${panel.value.subject.id}`);
      toast.add({ title: 'Đã xoá môn học.', color: 'success' });
    } else {
      await api.delete(`/api/v1/courses/${panel.value.course.id}`);
      toast.add({ title: 'Đã xoá khoá học.', color: 'success' });
    }
    closePanel();
    await reloadAll();
  } catch (error) {
    panelError.value = errorMessage(error);
  } finally {
    busy.value = false;
  }
}

const subjectOptions = computed(() =>
  allSubjects.value.map((subject) => ({
    label: `${subject.code} — ${subject.name}`,
    value: subject.id,
  })),
);
</script>

<template>
  <div class="space-y-8">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Môn học &amp; khoá học</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Danh mục chương trình đào tạo của trung tâm.
      </p>
    </div>

    <UCard v-if="panel && canManage">
      <UAlert
        v-if="panelError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="panelError"
        class="mb-4"
      />

      <form
        v-if="panel.kind === 'create-subject' || panel.kind === 'edit-subject'"
        class="space-y-4"
        @submit="submitSubject"
      >
        <h2 class="font-semibold">
          {{ panel.kind === 'edit-subject' ? `Sửa môn ${panel.subject.code}` : 'Tạo môn học' }}
        </h2>
        <div class="grid gap-4 sm:grid-cols-2">
          <UFormField label="Mã môn" :error="subjectForm.errors.value.code" required>
            <UInput
              v-model="subjectCode"
              v-bind="subjectCodeAttrs"
              :disabled="panel.kind === 'edit-subject'"
              placeholder="CODING"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Tên môn" :error="subjectForm.errors.value.name" required>
            <UInput v-model="subjectName" v-bind="subjectNameAttrs" class="w-full" />
          </UFormField>
          <UFormField label="Mô tả" :error="subjectForm.errors.value.description">
            <UTextarea
              v-model="subjectDescription"
              v-bind="subjectDescriptionAttrs"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Trạng thái" :error="subjectForm.errors.value.status">
            <USelect
              v-model="subjectStatusField"
              :items="[
                { label: 'Đang hoạt động', value: 'active' },
                { label: 'Tạm ngưng', value: 'inactive' },
              ]"
              class="w-full"
            />
          </UFormField>
        </div>
        <div class="flex gap-2">
          <UButton type="submit" :loading="subjectForm.isSubmitting.value">
            {{ panel.kind === 'edit-subject' ? 'Lưu thay đổi' : 'Tạo môn học' }}
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </form>

      <form
        v-else-if="panel.kind === 'create-course' || panel.kind === 'edit-course'"
        class="space-y-4"
        @submit="submitCourse"
      >
        <h2 class="font-semibold">
          {{ panel.kind === 'edit-course' ? `Sửa khoá ${panel.course.code}` : 'Tạo khoá học' }}
        </h2>
        <div class="grid gap-4 sm:grid-cols-2">
          <UFormField label="Môn học" :error="courseForm.errors.value.subjectId" required>
            <USelect v-model="courseSubjectId" :items="subjectOptions" class="w-full" />
          </UFormField>
          <UFormField label="Mã khoá" :error="courseForm.errors.value.code" required>
            <UInput
              v-model="courseCode"
              v-bind="courseCodeAttrs"
              :disabled="panel.kind === 'edit-course'"
              placeholder="WEB-201"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Tên khoá" :error="courseForm.errors.value.name" required>
            <UInput v-model="courseName" v-bind="courseNameAttrs" class="w-full" />
          </UFormField>
          <UFormField label="Đối tượng" :error="courseForm.errors.value.targetAudience">
            <USelect
              v-model="courseAudience"
              :items="Object.entries(AUDIENCE_LABELS).map(([value, label]) => ({ label, value }))"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Tuổi tối thiểu" :error="courseForm.errors.value.minAge">
            <UInput
              v-model="courseMinAgeModel"
              v-bind="courseMinAgeAttrs"
              type="number"
              min="3"
              max="100"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Tuổi tối đa" :error="courseForm.errors.value.maxAge">
            <UInput
              v-model="courseMaxAgeModel"
              v-bind="courseMaxAgeAttrs"
              type="number"
              min="3"
              max="100"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Số buổi" :error="courseForm.errors.value.totalSessions" required>
            <UInput
              v-model="courseSessions"
              v-bind="courseSessionsAttrs"
              type="number"
              min="1"
              max="500"
              class="w-full"
            />
          </UFormField>
          <UFormField
            label="Thời lượng mỗi buổi (phút)"
            :error="courseForm.errors.value.sessionDurationMinutes"
            required
          >
            <UInput
              v-model="courseDuration"
              v-bind="courseDurationAttrs"
              type="number"
              min="15"
              max="480"
              class="w-full"
            />
          </UFormField>
          <UFormField
            label="Học phí tham chiếu (VND)"
            :error="courseForm.errors.value.tuitionFeeVnd"
            required
          >
            <UInput
              v-model="courseFee"
              v-bind="courseFeeAttrs"
              type="number"
              min="0"
              step="1000"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Trạng thái" :error="courseForm.errors.value.status">
            <USelect
              v-model="courseStatusField"
              :items="
                Object.entries(COURSE_STATUS_LABELS).map(([value, label]) => ({ label, value }))
              "
              class="w-full"
            />
          </UFormField>
          <UFormField label="Mô tả" :error="courseForm.errors.value.description">
            <UTextarea
              v-model="courseDescription"
              v-bind="courseDescriptionAttrs"
              class="w-full"
            />
          </UFormField>
        </div>
        <div class="flex gap-2">
          <UButton type="submit" :loading="courseForm.isSubmitting.value">
            {{ panel.kind === 'edit-course' ? 'Lưu thay đổi' : 'Tạo khoá học' }}
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </form>

      <div
        v-else-if="panel.kind === 'delete-subject' || panel.kind === 'delete-course'"
        class="space-y-4"
      >
        <h2 class="font-semibold">
          Xoá
          {{
            panel.kind === 'delete-subject'
              ? `môn ${panel.subject.code} — ${panel.subject.name}`
              : `khoá ${panel.course.code} — ${panel.course.name}`
          }}?
        </h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          <template v-if="panel.kind === 'delete-subject' && panel.subject.courseCount > 0">
            Môn vẫn còn {{ panel.subject.courseCount }} khoá học. Xoá hoặc chuyển các khoá sang
            môn khác trước.
          </template>
          <template v-else>
            Bản ghi sẽ bị xoá mềm: không còn hiện trong danh sách, mã có thể dùng lại sau.
          </template>
        </p>
        <div class="flex gap-2">
          <UButton
            color="error"
            :loading="busy"
            :disabled="panel.kind === 'delete-subject' && panel.subject.courseCount > 0"
            @click="confirmDelete"
          >
            Xoá
          </UButton>
          <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
        </div>
      </div>
    </UCard>

    <!-- Subjects -->
    <section class="space-y-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <h2 class="text-lg font-semibold">Môn học</h2>
        <UButton v-if="canManage" icon="i-lucide-plus" @click="openPanel({ kind: 'create-subject' })">
          Tạo môn học
        </UButton>
      </div>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm theo mã hoặc tên môn" class="min-w-56 flex-1">
          <UInput
            v-model="subjectSearch"
            icon="i-lucide-search"
            placeholder="Nhập mã hoặc tên môn…"
            class="w-full"
          />
        </UFormField>
        <UFormField v-if="isStaff" label="Trạng thái">
          <USelect
            v-model="subjectStatus"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Đang hoạt động', value: 'active' },
              { label: 'Tạm ngưng', value: 'inactive' },
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Số dòng">
          <USelect
            v-model="subjectPerPage"
            :items="[
              { label: '20 / trang', value: 20 },
              { label: '50 / trang', value: 50 },
              { label: '100 / trang', value: 100 },
            ]"
            class="w-32"
          />
        </UFormField>
      </div>

      <div v-if="subjectsLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="subjectsError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="subjectsError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadSubjects">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="subjects.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-book-open" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có môn học nào khớp bộ lọc</p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full min-w-[40rem] text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium sm:px-6">Môn học</th>
                  <th class="px-4 py-3 font-medium">Mô tả</th>
                  <th class="px-4 py-3 font-medium">Khoá học</th>
                  <th class="px-4 py-3 font-medium">Trạng thái</th>
                  <th v-if="canManage" class="px-4 py-3 text-right font-medium sm:px-6">
                    Thao tác
                  </th>
                </tr>
              </thead>
              <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                <tr v-for="subject in subjects" :key="subject.id">
                  <td class="px-4 py-3 sm:px-6">
                    <p class="font-medium">{{ subject.name }}</p>
                    <p class="text-neutral-500 dark:text-neutral-400">{{ subject.code }}</p>
                  </td>
                  <td class="px-4 py-3">{{ subject.description ?? '—' }}</td>
                  <td class="px-4 py-3">{{ subject.courseCount }}</td>
                  <td class="px-4 py-3">
                    <UBadge
                      :color="subject.status === 'active' ? 'success' : 'warning'"
                      variant="subtle"
                    >
                      {{ SUBJECT_STATUS_LABELS[subject.status] ?? subject.status }}
                    </UBadge>
                  </td>
                  <td v-if="canManage" class="px-4 py-3 sm:px-6">
                    <div class="flex flex-wrap justify-end gap-1">
                      <UButton
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        @click="openPanel({ kind: 'edit-subject', subject })"
                      >
                        Sửa
                      </UButton>
                      <UButton
                        size="sm"
                        color="error"
                        variant="ghost"
                        @click="openPanel({ kind: 'delete-subject', subject })"
                      >
                        Xoá
                      </UButton>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex flex-wrap items-center justify-between gap-3">
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Tổng {{ subjectTotal }} môn · Trang {{ subjectPage }}
          </p>
          <UPagination
            v-model:page="subjectPage"
            :total="subjectTotal"
            :items-per-page="subjectPerPage"
          />
        </div>
      </template>
    </section>

    <!-- Courses -->
    <section class="space-y-4">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <h2 class="text-lg font-semibold">Khoá học</h2>
        <UButton
          v-if="canManage"
          icon="i-lucide-plus"
          :disabled="allSubjects.length === 0"
          @click="openPanel({ kind: 'create-course' })"
        >
          Tạo khoá học
        </UButton>
      </div>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm theo mã hoặc tên khoá" class="min-w-56 flex-1">
          <UInput
            v-model="courseSearch"
            icon="i-lucide-search"
            placeholder="Nhập mã hoặc tên khoá…"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Môn học">
          <USelect
            v-model="courseSubjectFilter"
            :items="[{ label: 'Tất cả', value: 'all' }, ...subjectOptions]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Đối tượng">
          <USelect
            v-model="courseAudienceFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(AUDIENCE_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-48"
          />
        </UFormField>
        <UFormField v-if="isStaff" label="Trạng thái">
          <USelect
            v-model="courseStatus"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(COURSE_STATUS_LABELS).map(([value, label]) => ({ label, value })),
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Số dòng">
          <USelect
            v-model="coursePerPage"
            :items="[
              { label: '20 / trang', value: 20 },
              { label: '50 / trang', value: 50 },
              { label: '100 / trang', value: 100 },
            ]"
            class="w-32"
          />
        </UFormField>
      </div>

      <div v-if="coursesLoading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="coursesError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="coursesError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="loadCourses">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="courses.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-graduation-cap" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có khoá học nào khớp bộ lọc</p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full min-w-[56rem] text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium sm:px-6">Khoá học</th>
                  <th class="px-4 py-3 font-medium">Môn</th>
                  <th class="px-4 py-3 font-medium">Đối tượng</th>
                  <th class="px-4 py-3 font-medium">Lộ trình</th>
                  <th class="px-4 py-3 font-medium">Học phí tham chiếu</th>
                  <th class="px-4 py-3 font-medium">Trạng thái</th>
                  <th v-if="canManage" class="px-4 py-3 text-right font-medium sm:px-6">
                    Thao tác
                  </th>
                </tr>
              </thead>
              <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                <tr v-for="course in courses" :key="course.id">
                  <td class="px-4 py-3 sm:px-6">
                    <p class="font-medium">{{ course.name }}</p>
                    <p class="text-neutral-500 dark:text-neutral-400">{{ course.code }}</p>
                  </td>
                  <td class="px-4 py-3">{{ course.subjectCode }} — {{ course.subjectName }}</td>
                  <td class="px-4 py-3">
                    {{ AUDIENCE_LABELS[course.targetAudience] ?? course.targetAudience }}
                    <span class="block text-neutral-500 dark:text-neutral-400">
                      {{ ageLabel(course) }}
                    </span>
                  </td>
                  <td class="px-4 py-3 whitespace-nowrap">
                    {{ course.totalSessions }} buổi × {{ course.sessionDurationMinutes }} phút
                  </td>
                  <td class="px-4 py-3 whitespace-nowrap">{{ formatVnd(course.tuitionFeeVnd) }}</td>
                  <td class="px-4 py-3">
                    <UBadge
                      :color="
                        course.status === 'published'
                          ? 'success'
                          : course.status === 'draft'
                            ? 'warning'
                            : 'neutral'
                      "
                      variant="subtle"
                    >
                      {{ COURSE_STATUS_LABELS[course.status] ?? course.status }}
                    </UBadge>
                  </td>
                  <td v-if="canManage" class="px-4 py-3 sm:px-6">
                    <div class="flex flex-wrap justify-end gap-1">
                      <UButton
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        @click="openPanel({ kind: 'edit-course', course })"
                      >
                        Sửa
                      </UButton>
                      <UButton
                        size="sm"
                        color="error"
                        variant="ghost"
                        @click="openPanel({ kind: 'delete-course', course })"
                      >
                        Xoá
                      </UButton>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex flex-wrap items-center justify-between gap-3">
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Tổng {{ courseTotal }} khoá · Trang {{ coursePage }}
          </p>
          <UPagination
            v-model:page="coursePage"
            :total="courseTotal"
            :items-per-page="coursePerPage"
          />
        </div>
      </template>
    </section>
  </div>
</template>
