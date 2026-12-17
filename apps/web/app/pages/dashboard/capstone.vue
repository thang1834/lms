<script setup lang="ts">
import type {
  CapstoneCouncilCandidate,
  CapstoneProject,
  CapstoneProjectDetail,
  CapstoneProjectStatus,
  Class,
  ClassStudentsResponse,
  CreateCapstoneEvaluationRequest,
  CreateCapstoneProjectRequest,
  ScheduleDefenseRequest,
  UpdateCapstoneProjectRequest,
} from '@lms/api-client';

// Capstone defense council (phase 7, issue #11, FR-EXAM-01/02/03):
// a student submits one project per class with the links the
// council reviews; SUPER_ADMIN/ACADEMIC_MANAGER assign EXAMINER
// or TEACHER council members and schedule the defense; each
// member scores independently on the four rubric criteria
// (30/25/25/20) and the project finalizes when the whole
// council has submitted (passed at a council mean of 50+).
// The backend re-checks every scope on each request and hides
// evaluation sheets from the student until finalization.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const isAcademicManager = computed(() => auth.roles.includes('ACADEMIC_MANAGER'));
const isStudent = computed(() => auth.roles.includes('STUDENT'));
const canSubmit = computed(() => isStudent.value || isAcademicManager.value);

const STATUS_LABELS: Record<CapstoneProjectStatus, string> = {
  submitted: 'Đã nộp, chờ xếp lịch',
  defense_scheduled: 'Đã xếp lịch bảo vệ',
  passed: 'Đạt',
  revision_required: 'Cần chỉnh sửa, bảo vệ lại',
};
const STATUS_COLORS: Record<
  CapstoneProjectStatus,
  'info' | 'warning' | 'success' | 'error'
> = {
  submitted: 'info',
  defense_scheduled: 'warning',
  passed: 'success',
  revision_required: 'error',
};

function formatDateTime(value: string | null): string {
  if (!value) return '—';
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

// --- Project list -----------------------------------------------------
const projects = ref<CapstoneProject[]>([]);
const total = ref(0);
const page = ref(1);
const loading = ref(false);
const statusFilter = ref('');
const search = ref('');
const statusOptions = [
  { label: 'Mọi trạng thái', value: '' },
  ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value })),
];

async function loadProjects() {
  loading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: '20',
    });
    if (statusFilter.value) params.set('status', statusFilter.value);
    if (search.value.trim()) params.set('q', search.value.trim());
    const result = await api.getPage<CapstoneProject>(
      `/api/v1/capstone/projects?${params.toString()}`,
    );
    projects.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    projects.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}
watch([statusFilter, page], loadProjects);

// --- Detail -----------------------------------------------------------
const detail = ref<CapstoneProjectDetail | null>(null);
const detailLoading = ref(false);
const actionLoading = ref(false);

async function openProject(projectId: string) {
  detailLoading.value = true;
  try {
    detail.value = await api.get<CapstoneProjectDetail>(
      `/api/v1/capstone/projects/${projectId}`,
    );
    fillEditForm(detail.value);
    if (isManager.value) void loadCandidates();
  } catch (error) {
    notifyError(error);
  } finally {
    detailLoading.value = false;
  }
}

async function refreshDetail() {
  if (detail.value) await openProject(detail.value.id);
  await loadProjects();
}

const projectLinks = computed(() => {
  if (!detail.value) return [];
  return [
    { label: 'Kho mã nguồn (GitHub)', url: detail.value.githubUrl },
    { label: 'Demo trực tiếp', url: detail.value.demoUrl },
    { label: 'Slide thuyết trình', url: detail.value.slideUrl },
    { label: 'Video demo', url: detail.value.videoUrl },
  ].filter((link) => link.url);
});

const canEditProject = computed(() => {
  if (!detail.value) return false;
  if (!['submitted', 'revision_required'].includes(detail.value.status)) return false;
  return isAcademicManager.value || detail.value.studentId === auth.user?.id;
});
const canEvaluate = computed(() => {
  if (!detail.value) return false;
  return (
    detail.value.status === 'defense_scheduled' &&
    !detail.value.myEvaluationSubmitted &&
    detail.value.council.some((member) => member.examinerUserId === auth.user?.id)
  );
});

// --- Submit / edit form ----------------------------------------------
const classes = ref<Class[]>([]);
const classOptions = computed(() =>
  classes.value
    .filter((item) => item.status !== 'cancelled')
    .map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);
const classStudents = ref<{ label: string; value: string }[]>([]);

const submitForm = reactive({
  classId: '',
  studentId: '',
  title: '',
  description: '',
  githubUrl: '',
  demoUrl: '',
  slideUrl: '',
  videoUrl: '',
});
const editForm = reactive({
  title: '',
  description: '',
  githubUrl: '',
  demoUrl: '',
  slideUrl: '',
  videoUrl: '',
});

function fillEditForm(project: CapstoneProjectDetail) {
  editForm.title = project.title;
  editForm.description = project.description ?? '';
  editForm.githubUrl = project.githubUrl ?? '';
  editForm.demoUrl = project.demoUrl ?? '';
  editForm.slideUrl = project.slideUrl ?? '';
  editForm.videoUrl = project.videoUrl ?? '';
}

async function loadClasses() {
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
  } catch {
    classes.value = [];
  }
}

async function loadClassStudents() {
  classStudents.value = [];
  submitForm.studentId = '';
  if (!submitForm.classId || !isAcademicManager.value) return;
  try {
    const result = await api.get<ClassStudentsResponse>(
      `/api/v1/classes/${submitForm.classId}/students?page=1&perPage=100`,
    );
    classStudents.value = result.students
      .filter((student) => ['active', 'completed'].includes(student.status))
      .map((student) => ({
        label: `${student.studentName} (${student.studentEmail})`,
        value: student.studentUserId,
      }));
  } catch (error) {
    notifyError(error);
  }
}
watch(() => submitForm.classId, loadClassStudents);

function nullable(value: string): string | null {
  return value.trim() ? value.trim() : null;
}

async function submitProject() {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: CreateCapstoneProjectRequest = {
      classId: submitForm.classId,
      studentId: isAcademicManager.value ? submitForm.studentId : null,
      title: submitForm.title,
      description: nullable(submitForm.description),
      githubUrl: nullable(submitForm.githubUrl),
      demoUrl: nullable(submitForm.demoUrl),
      slideUrl: nullable(submitForm.slideUrl),
      videoUrl: nullable(submitForm.videoUrl),
    };
    const created = await api.post<CapstoneProjectDetail>(
      '/api/v1/capstone/projects',
      body,
    );
    toast.add({ title: 'Đã nộp đồ án, chờ phân công hội đồng và xếp lịch bảo vệ.', color: 'success' });
    submitForm.title = '';
    submitForm.description = '';
    submitForm.githubUrl = '';
    submitForm.demoUrl = '';
    submitForm.slideUrl = '';
    submitForm.videoUrl = '';
    await loadProjects();
    await openProject(created.id);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function updateProject() {
  if (!detail.value || actionLoading.value) return;
  const wasRevision = detail.value.status === 'revision_required';
  actionLoading.value = true;
  try {
    const body: UpdateCapstoneProjectRequest = {
      title: editForm.title,
      description: nullable(editForm.description),
      githubUrl: nullable(editForm.githubUrl),
      demoUrl: nullable(editForm.demoUrl),
      slideUrl: nullable(editForm.slideUrl),
      videoUrl: nullable(editForm.videoUrl),
    };
    detail.value = await api.put<CapstoneProjectDetail>(
      `/api/v1/capstone/projects/${detail.value.id}`,
      body,
    );
    toast.add({
      title: wasRevision
        ? 'Đã nộp lại đồ án, vòng bảo vệ mới bắt đầu.'
        : 'Đã cập nhật đồ án.',
      color: 'success',
    });
    await loadProjects();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Council management ------------------------------------------------
const candidates = ref<CapstoneCouncilCandidate[]>([]);
const candidateId = ref('');
const candidateOptions = computed(() =>
  candidates.value
    .filter(
      (candidate) =>
        !detail.value?.council.some(
          (member) => member.examinerUserId === candidate.userId,
        ) && candidate.userId !== detail.value?.studentId,
    )
    .map((candidate) => ({
      label: `${candidate.fullName} (${candidate.roles.join('/')}) — ${candidate.email}`,
      value: candidate.userId,
    })),
);

async function loadCandidates() {
  try {
    const result = await api.getPage<CapstoneCouncilCandidate>(
      '/api/v1/capstone/council-candidates?page=1&perPage=100',
    );
    candidates.value = result.items;
  } catch {
    candidates.value = [];
  }
}

async function assignMember() {
  if (!detail.value || !candidateId.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    detail.value = await api.post<CapstoneProjectDetail>(
      `/api/v1/capstone/projects/${detail.value.id}/council`,
      { examinerUserId: candidateId.value },
    );
    candidateId.value = '';
    toast.add({ title: 'Đã phân công thành viên hội đồng.', color: 'success' });
    await loadProjects();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function removeMember(examinerUserId: string) {
  if (!detail.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    detail.value = await api.delete<CapstoneProjectDetail>(
      `/api/v1/capstone/projects/${detail.value.id}/council/${examinerUserId}`,
    );
    toast.add({ title: 'Đã gỡ thành viên khỏi hội đồng.', color: 'success' });
    await loadProjects();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Defense schedule ---------------------------------------------------
const scheduleForm = reactive({ defenseAt: '', location: '', onlineUrl: '' });

async function scheduleDefense() {
  if (!detail.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: ScheduleDefenseRequest = {
      defenseAt: new Date(scheduleForm.defenseAt).toISOString(),
      defenseLocation: nullable(scheduleForm.location),
      defenseOnlineUrl: nullable(scheduleForm.onlineUrl),
    };
    detail.value = await api.post<CapstoneProjectDetail>(
      `/api/v1/capstone/projects/${detail.value.id}/schedule`,
      body,
    );
    toast.add({ title: 'Đã xếp lịch bảo vệ đồ án.', color: 'success' });
    await loadProjects();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Council evaluation --------------------------------------------------
const evaluationForm = reactive({
  scoreCompletion: 0,
  scoreArchitecture: 0,
  scorePresentation: 0,
  scoreCreativity: 0,
  comment: '',
});
const weightedPreview = computed(
  () =>
    Math.round(
      (evaluationForm.scoreCompletion * 0.3 +
        evaluationForm.scoreArchitecture * 0.25 +
        evaluationForm.scorePresentation * 0.25 +
        evaluationForm.scoreCreativity * 0.2) *
        100,
    ) / 100,
);

async function submitEvaluation() {
  if (!detail.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: CreateCapstoneEvaluationRequest = { ...evaluationForm };
    detail.value = await api.post<CapstoneProjectDetail>(
      `/api/v1/capstone/projects/${detail.value.id}/evaluations`,
      body,
    );
    evaluationForm.comment = '';
    toast.add({
      title:
        detail.value.status === 'passed'
          ? `Đã nộp phiếu chấm. Hội đồng kết luận: Đạt (${detail.value.finalScore}/100).`
          : detail.value.status === 'revision_required'
            ? `Đã nộp phiếu chấm. Hội đồng kết luận: cần chỉnh sửa (${detail.value.finalScore}/100).`
            : 'Đã nộp phiếu chấm, chờ các thành viên còn lại.',
      color: 'success',
    });
    await loadProjects();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

onMounted(() => {
  void loadProjects();
  if (canSubmit.value) void loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hội đồng đồ án tốt nghiệp</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Học viên nộp đồ án kèm link mã nguồn, demo, slide và video; quản lý phân công hội
        đồng giám khảo và xếp lịch bảo vệ; từng thành viên chấm độc lập theo 4 tiêu chí
        (hoàn thiện 30%, kiến trúc &amp; code 25%, thuyết trình &amp; phản biện 25%, sáng
        tạo 20%). Đủ phiếu của hội đồng, hệ thống tính điểm trung bình: từ 50 đạt, dưới
        50 cần chỉnh sửa và bảo vệ lại.
      </p>
    </div>

    <UCard v-if="canSubmit">
      <template #header>
        <h2 class="font-semibold">Nộp đồ án</h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField label="Lớp học" required>
          <USelect
            v-model="submitForm.classId"
            :items="classOptions"
            placeholder="Chọn lớp học"
            class="w-full"
          />
        </UFormField>
        <UFormField v-if="isAcademicManager" label="Học viên" required>
          <USelect
            v-model="submitForm.studentId"
            :items="classStudents"
            placeholder="Chọn học viên của lớp"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Tên đề tài" required class="md:col-span-2">
          <UInput v-model="submitForm.title" class="w-full" maxlength="300" />
        </UFormField>
        <UFormField label="Tóm tắt đồ án" class="md:col-span-2">
          <UTextarea v-model="submitForm.description" class="w-full" :rows="3" />
        </UFormField>
        <UFormField label="Link kho mã nguồn (GitHub)">
          <UInput v-model="submitForm.githubUrl" class="w-full" placeholder="https://…" />
        </UFormField>
        <UFormField label="Link demo trực tiếp">
          <UInput v-model="submitForm.demoUrl" class="w-full" placeholder="https://…" />
        </UFormField>
        <UFormField label="Link slide thuyết trình">
          <UInput v-model="submitForm.slideUrl" class="w-full" placeholder="https://…" />
        </UFormField>
        <UFormField label="Link video demo">
          <UInput v-model="submitForm.videoUrl" class="w-full" placeholder="https://…" />
        </UFormField>
      </div>
      <template #footer>
        <UButton
          icon="i-lucide-upload"
          :loading="actionLoading"
          :disabled="!submitForm.classId || !submitForm.title.trim() || (isAcademicManager && !submitForm.studentId)"
          @click="submitProject"
        >
          Nộp đồ án
        </UButton>
      </template>
    </UCard>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Trạng thái">
        <USelect v-model="statusFilter" :items="statusOptions" class="w-56" />
      </UFormField>
      <UFormField label="Tìm theo đề tài / học viên">
        <UInput
          v-model="search"
          icon="i-lucide-search"
          class="w-72"
          @keyup.enter="page = 1; loadProjects()"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadProjects">
        Làm mới
      </UButton>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Danh sách đồ án ({{ total }})</h2>
      </template>
      <div v-if="projects.length === 0" class="py-8 text-center text-sm text-neutral-500">
        Chưa có đồ án nào trong phạm vi của bạn.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="project in projects"
          :key="project.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">{{ project.title }}</p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ project.studentName }} · {{ project.classCode }} — {{ project.className }}
              · vòng {{ project.defenseRound }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Hội đồng {{ project.evaluationCount }}/{{ project.councilCount }} phiếu
              <span v-if="project.defenseAt">
                · bảo vệ {{ formatDateTime(project.defenseAt) }}
              </span>
              <span v-if="project.finalScore !== null">
                · điểm hội đồng {{ project.finalScore }}/100
              </span>
            </p>
          </div>
          <UBadge :color="STATUS_COLORS[project.status]" variant="soft">
            {{ STATUS_LABELS[project.status] }}
          </UBadge>
          <UButton size="sm" variant="soft" @click="openProject(project.id)">Chi tiết</UButton>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="page" :total="total" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="detail">
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="min-w-0 flex-1 truncate font-semibold">{{ detail.title }}</h2>
          <UBadge :color="STATUS_COLORS[detail.status]" variant="soft">
            {{ STATUS_LABELS[detail.status] }}
          </UBadge>
          <UButton
            size="sm"
            variant="ghost"
            icon="i-lucide-refresh-cw"
            :loading="detailLoading"
            @click="refreshDetail"
          />
        </div>
      </template>

      <div class="space-y-5">
        <div class="text-sm">
          <p>
            <span class="text-neutral-500">Học viên:</span> {{ detail.studentName }}
            ({{ detail.studentEmail }})
          </p>
          <p>
            <span class="text-neutral-500">Lớp:</span> {{ detail.classCode }} —
            {{ detail.className }} · {{ detail.courseName }} · vòng bảo vệ
            {{ detail.defenseRound }}
          </p>
          <p v-if="detail.description" class="mt-2 whitespace-pre-line">
            {{ detail.description }}
          </p>
          <ul v-if="projectLinks.length" class="mt-2 space-y-1">
            <li v-for="link in projectLinks" :key="link.label">
              <span class="text-neutral-500">{{ link.label }}:</span>
              <a
                :href="link.url ?? undefined"
                target="_blank"
                rel="noopener noreferrer"
                class="text-primary-600 hover:underline dark:text-primary-400"
              >
                {{ link.url }}
              </a>
            </li>
          </ul>
          <p v-if="detail.defenseAt" class="mt-2">
            <span class="text-neutral-500">Lịch bảo vệ:</span>
            {{ formatDateTime(detail.defenseAt) }}
            <span v-if="detail.defenseLocation">· {{ detail.defenseLocation }}</span>
            <a
              v-if="detail.defenseOnlineUrl"
              :href="detail.defenseOnlineUrl"
              target="_blank"
              rel="noopener noreferrer"
              class="text-primary-600 hover:underline dark:text-primary-400"
            >
              · link họp trực tuyến
            </a>
          </p>
          <p v-if="detail.finalScore !== null" class="mt-2 font-medium">
            Điểm trung bình hội đồng: {{ detail.finalScore }}/100
          </p>
        </div>

        <div>
          <h3 class="mb-2 font-semibold">
            Hội đồng vòng {{ detail.defenseRound }} ({{ detail.evaluationCount }}/{{
              detail.councilCount
            }}
            phiếu)
          </h3>
          <p v-if="detail.council.length === 0" class="text-sm text-neutral-500">
            Chưa phân công thành viên hội đồng.
          </p>
          <ul v-else class="space-y-2">
            <li
              v-for="member in detail.council"
              :key="member.examinerUserId"
              class="flex flex-wrap items-center gap-2 text-sm"
            >
              <span class="flex-1">
                {{ member.examinerName }} ({{ member.roles.join('/') }}) —
                {{ member.examinerEmail }}
              </span>
              <UBadge :color="member.evaluated ? 'success' : 'neutral'" variant="soft">
                {{ member.evaluated ? 'Đã chấm' : 'Chưa chấm' }}
              </UBadge>
              <UButton
                v-if="isManager && !member.evaluated && ['submitted', 'defense_scheduled'].includes(detail.status)"
                size="xs"
                color="error"
                variant="soft"
                :loading="actionLoading"
                @click="removeMember(member.examinerUserId)"
              >
                Gỡ
              </UButton>
            </li>
          </ul>
          <div
            v-if="isManager && ['submitted', 'defense_scheduled'].includes(detail.status)"
            class="mt-3 flex flex-wrap items-end gap-3"
          >
            <UFormField label="Thêm thành viên hội đồng (giám khảo / giáo viên)">
              <USelect
                v-model="candidateId"
                :items="candidateOptions"
                placeholder="Chọn người chấm"
                class="w-96 max-w-full"
              />
            </UFormField>
            <UButton
              icon="i-lucide-user-plus"
              :loading="actionLoading"
              :disabled="!candidateId"
              @click="assignMember"
            >
              Phân công
            </UButton>
          </div>
        </div>

        <div
          v-if="isManager && ['submitted', 'defense_scheduled'].includes(detail.status) && detail.evaluationCount === 0"
        >
          <h3 class="mb-2 font-semibold">Xếp lịch bảo vệ</h3>
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Thời gian bảo vệ" required>
              <UInput v-model="scheduleForm.defenseAt" type="datetime-local" />
            </UFormField>
            <UFormField label="Phòng / địa điểm">
              <UInput v-model="scheduleForm.location" placeholder="Ví dụ: Phòng 301" />
            </UFormField>
            <UFormField label="Hoặc link họp trực tuyến">
              <UInput v-model="scheduleForm.onlineUrl" placeholder="https://…" />
            </UFormField>
            <UButton
              icon="i-lucide-calendar-clock"
              :loading="actionLoading"
              :disabled="!scheduleForm.defenseAt || (!scheduleForm.location.trim() && !scheduleForm.onlineUrl.trim())"
              @click="scheduleDefense"
            >
              Xếp lịch
            </UButton>
          </div>
        </div>

        <div v-if="canEvaluate">
          <h3 class="mb-2 font-semibold">Phiếu chấm của bạn</h3>
          <div class="grid gap-4 md:grid-cols-2">
            <UFormField label="Hoàn thiện sản phẩm & chức năng (30%)" required>
              <UInput
                v-model.number="evaluationForm.scoreCompletion"
                type="number"
                min="0"
                max="100"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Kiến trúc kỹ thuật & chất lượng code (25%)" required>
              <UInput
                v-model.number="evaluationForm.scoreArchitecture"
                type="number"
                min="0"
                max="100"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Thuyết trình & trả lời phản biện (25%)" required>
              <UInput
                v-model.number="evaluationForm.scorePresentation"
                type="number"
                min="0"
                max="100"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Sáng tạo & ứng dụng thực tế (20%)" required>
              <UInput
                v-model.number="evaluationForm.scoreCreativity"
                type="number"
                min="0"
                max="100"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Nhận xét (điểm mạnh, điểm cần cải thiện, định hướng)"
              required
              class="md:col-span-2"
            >
              <UTextarea v-model="evaluationForm.comment" class="w-full" :rows="4" />
            </UFormField>
          </div>
          <div class="mt-3 flex items-center gap-3">
            <UButton
              icon="i-lucide-send"
              :loading="actionLoading"
              :disabled="!evaluationForm.comment.trim()"
              @click="submitEvaluation"
            >
              Nộp phiếu chấm
            </UButton>
            <span class="text-sm text-neutral-500">
              Điểm tổng hợp dự kiến: {{ weightedPreview }}/100 (máy chủ tính chính thức)
            </span>
          </div>
        </div>
        <p
          v-else-if="detail.myEvaluationSubmitted && detail.status === 'defense_scheduled'"
          class="text-sm text-neutral-500"
        >
          Bạn đã nộp phiếu chấm cho vòng này, đang chờ các thành viên còn lại.
        </p>

        <div v-if="detail.evaluations.length">
          <h3 class="mb-2 font-semibold">Phiếu chấm</h3>
          <ul class="space-y-3">
            <li
              v-for="evaluation in detail.evaluations"
              :key="evaluation.id"
              class="rounded-lg border border-neutral-200 p-3 text-sm dark:border-neutral-800"
            >
              <p class="font-medium">
                {{ evaluation.examinerName }} · vòng {{ evaluation.defenseRound }} ·
                {{ evaluation.finalScore }}/100
              </p>
              <p class="text-neutral-500 dark:text-neutral-400">
                Hoàn thiện {{ evaluation.scoreCompletion }} · Kiến trúc
                {{ evaluation.scoreArchitecture }} · Thuyết trình
                {{ evaluation.scorePresentation }} · Sáng tạo
                {{ evaluation.scoreCreativity }}
              </p>
              <p class="mt-1 whitespace-pre-line">{{ evaluation.comment }}</p>
            </li>
          </ul>
        </div>

        <div v-if="canEditProject">
          <h3 class="mb-2 font-semibold">
            {{
              detail.status === 'revision_required'
                ? 'Chỉnh sửa và nộp lại (mở vòng bảo vệ mới)'
                : 'Cập nhật đồ án'
            }}
          </h3>
          <div class="grid gap-4 md:grid-cols-2">
            <UFormField label="Tên đề tài" required class="md:col-span-2">
              <UInput v-model="editForm.title" class="w-full" maxlength="300" />
            </UFormField>
            <UFormField label="Tóm tắt đồ án" class="md:col-span-2">
              <UTextarea v-model="editForm.description" class="w-full" :rows="3" />
            </UFormField>
            <UFormField label="Link kho mã nguồn (GitHub)">
              <UInput v-model="editForm.githubUrl" class="w-full" placeholder="https://…" />
            </UFormField>
            <UFormField label="Link demo trực tiếp">
              <UInput v-model="editForm.demoUrl" class="w-full" placeholder="https://…" />
            </UFormField>
            <UFormField label="Link slide thuyết trình">
              <UInput v-model="editForm.slideUrl" class="w-full" placeholder="https://…" />
            </UFormField>
            <UFormField label="Link video demo">
              <UInput v-model="editForm.videoUrl" class="w-full" placeholder="https://…" />
            </UFormField>
          </div>
          <UButton
            class="mt-3"
            icon="i-lucide-save"
            :loading="actionLoading"
            :disabled="!editForm.title.trim()"
            @click="updateProject"
          >
            {{ detail.status === 'revision_required' ? 'Nộp lại đồ án' : 'Lưu cập nhật' }}
          </UButton>
        </div>
      </div>
    </UCard>
  </div>
</template>
