<script setup lang="ts">
import type {
  Class,
  ClassSession,
  ClassStudentsResponse,
  CreateDigestRequest,
  DigestTemplate,
  DigestTemplateKind,
  InboxDigest,
  LinkedChild,
  SessionDigest,
  StudentProgressReport,
} from '@lms/api-client';

// Electronic contact book (phase 5, issue #9, FR-COORD-DIGEST-01/02):
// coordinators draft a session digest from a built-in template
// (lesson summary, praise, homework reminder) for the whole class or
// one student, then publish it to the in-app inbox of the linked
// parents. Delivery is in-app only in this slice; no Zalo/email
// message is sent. Parents read only digests of their still-linked
// children, mark them read, and view the computed progress report
// (attendance percent, published homework average; quiz and tuition
// reminder stay unavailable until those modules exist).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isCoordinator = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isParent = computed(() => auth.roles.includes('PARENT'));

const TEMPLATE_LABELS: Record<string, string> = {
  lesson_summary: 'Tóm tắt bài học',
  praise: 'Tuyên dương',
  homework_reminder: 'Nhắc bài tập',
  custom: 'Tuỳ chỉnh',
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

function formatPercent(value: number | null): string {
  return value === null ? 'Chưa có dữ liệu' : `${value.toLocaleString('vi-VN')}%`;
}

// --- Coordinator: compose + list -------------------------------------
const templates = ref<DigestTemplate[]>([]);
const classes = ref<Class[]>([]);
const sessions = ref<ClassSession[]>([]);
const students = ref<{ label: string; value: string }[]>([]);
const sessionsLoading = ref(false);
const submitting = ref(false);
const editingId = ref<string | null>(null);

const form = reactive({
  classId: '',
  sessionId: '',
  studentId: '',
  templateKind: 'lesson_summary' as DigestTemplateKind,
  title: '',
  lessonSummary: '',
  praiseNote: '',
  homeworkReminder: '',
});

const classOptions = computed(() =>
  classes.value.map((cls) => ({ label: `${cls.code} — ${cls.name}`, value: cls.id })),
);
const sessionOptions = computed(() =>
  sessions.value
    .filter((session) => session.status !== 'cancelled')
    .map((session) => ({
      label: `${formatDateTime(session.startsAt)}${session.topic ? ` — ${session.topic}` : ''}`,
      value: session.id,
    })),
);
const studentOptions = computed(() => [
  { label: 'Cả lớp', value: '' },
  ...students.value,
]);
const templateOptions = computed(() =>
  templates.value.map((template) => ({
    label: TEMPLATE_LABELS[template.kind] ?? template.kind,
    value: template.kind,
  })),
);

function applyTemplate() {
  const template = templates.value.find((item) => item.kind === form.templateKind);
  if (!template) return;
  form.title = template.title;
  form.lessonSummary = template.lessonSummary;
  form.praiseNote = template.praiseNote ?? '';
  form.homeworkReminder = template.homeworkReminder ?? '';
}

async function loadTemplates() {
  try {
    templates.value = await api.get<DigestTemplate[]>('/api/v1/coordinator/digest-templates');
    if (!editingId.value && !form.title) applyTemplate();
  } catch {
    templates.value = [];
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

async function loadSessionsAndStudents() {
  sessions.value = [];
  students.value = [];
  form.sessionId = '';
  form.studentId = '';
  if (!form.classId) return;
  sessionsLoading.value = true;
  try {
    const [sessionPage, roster] = await Promise.all([
      api.getPage<ClassSession>(`/api/v1/classes/${form.classId}/sessions?page=1&perPage=100`),
      api.getWithMeta<ClassStudentsResponse>(
        `/api/v1/classes/${form.classId}/students?page=1&perPage=100&status=active`,
      ),
    ]);
    sessions.value = sessionPage.items;
    students.value = roster.data.students.map((student) => ({
      label: student.studentName,
      value: student.studentUserId,
    }));
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    sessionsLoading.value = false;
  }
}

const digests = ref<SessionDigest[]>([]);
const digestTotal = ref(0);
const digestPage = ref(1);
const digestStatus = ref('all');
const digestLoading = ref(false);
const publishingId = ref<string | null>(null);

async function loadDigests() {
  digestLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(digestPage.value),
      perPage: '20',
    });
    if (digestStatus.value !== 'all') params.set('status', digestStatus.value);
    const result = await api.getPage<SessionDigest>(
      `/api/v1/coordinator/digests?${params.toString()}`,
    );
    digests.value = result.items;
    digestTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    digests.value = [];
    digestTotal.value = 0;
  } finally {
    digestLoading.value = false;
  }
}

function digestBody(): CreateDigestRequest {
  return {
    templateKind: form.templateKind,
    title: form.title.trim(),
    lessonSummary: form.lessonSummary.trim(),
    praiseNote: form.praiseNote.trim() || null,
    homeworkReminder: form.homeworkReminder.trim() || null,
    studentId: form.studentId || null,
  };
}

async function submitDigest() {
  if (submitting.value) return;
  if (!editingId.value && !form.sessionId) {
    toast.add({ title: 'Chọn lớp và buổi học trước khi soạn báo cáo.', color: 'error' });
    return;
  }
  if (!form.title.trim() || !form.lessonSummary.trim()) {
    toast.add({ title: 'Nhập tiêu đề và tóm tắt nội dung buổi học.', color: 'error' });
    return;
  }
  submitting.value = true;
  try {
    if (editingId.value) {
      await api.put<SessionDigest>(`/api/v1/coordinator/digests/${editingId.value}`, digestBody());
      toast.add({ title: 'Đã lưu bản nháp báo cáo buổi học.', color: 'success' });
      editingId.value = null;
    } else {
      await api.post<SessionDigest>(
        `/api/v1/coordinator/sessions/${form.sessionId}/digest`,
        digestBody(),
      );
      toast.add({
        title: 'Đã soạn nháp. Công bố để phụ huynh xem trong hộp thư của ứng dụng.',
        color: 'success',
      });
    }
    digestStatus.value = 'all';
    digestPage.value = 1;
    await loadDigests();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

function editDigest(item: SessionDigest) {
  editingId.value = item.id;
  form.templateKind = item.templateKind;
  form.title = item.title;
  form.lessonSummary = item.lessonSummary;
  form.praiseNote = item.praiseNote ?? '';
  form.homeworkReminder = item.homeworkReminder ?? '';
  form.studentId = item.studentId ?? '';
  window.scrollTo({ top: 0, behavior: 'smooth' });
}

function cancelEdit() {
  editingId.value = null;
  applyTemplate();
}

async function publishDigest(item: SessionDigest) {
  if (publishingId.value) return;
  publishingId.value = item.id;
  try {
    const published = await api.post<SessionDigest>(
      `/api/v1/coordinator/digests/${item.id}/publish`,
    );
    toast.add({
      title: `Đã công bố tới ${published.recipientCount} phụ huynh trong hộp thư ứng dụng (chưa gửi Zalo/email).`,
      color: 'success',
    });
    await loadDigests();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    publishingId.value = null;
  }
}

// --- Parent: inbox + progress ----------------------------------------
const inbox = ref<InboxDigest[]>([]);
const inboxTotal = ref(0);
const inboxPage = ref(1);
const unreadOnly = ref(false);
const inboxLoading = ref(false);
const readingId = ref<string | null>(null);

async function loadInbox() {
  inboxLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(inboxPage.value),
      perPage: '20',
    });
    if (unreadOnly.value) params.set('unreadOnly', 'true');
    const result = await api.getPage<InboxDigest>(
      `/api/v1/coordinator/digests/inbox?${params.toString()}`,
    );
    inbox.value = result.items;
    inboxTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    inbox.value = [];
    inboxTotal.value = 0;
  } finally {
    inboxLoading.value = false;
  }
}

async function markRead(item: InboxDigest) {
  if (readingId.value || item.readAt) return;
  readingId.value = item.id;
  try {
    await api.put(`/api/v1/coordinator/digests/${item.id}/read`);
    await loadInbox();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    readingId.value = null;
  }
}

const children = ref<LinkedChild[]>([]);
const progressChildId = ref('');
const progress = ref<StudentProgressReport | null>(null);
const progressLoading = ref(false);

const childOptions = computed(() =>
  children.value.map((child) => ({ label: child.studentName, value: child.studentUserId })),
);

async function loadChildren() {
  try {
    const result = await api.getPage<LinkedChild>(
      '/api/v1/attendance/my-children?page=1&perPage=20',
    );
    children.value = result.items;
    if (result.items.length > 0 && !progressChildId.value) {
      progressChildId.value = result.items[0]?.studentUserId ?? '';
    }
  } catch {
    children.value = [];
  }
}

async function loadProgress() {
  if (!progressChildId.value) return;
  progressLoading.value = true;
  try {
    progress.value = await api.get<StudentProgressReport>(
      `/api/v1/coordinator/students/${progressChildId.value}/progress-report`,
    );
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    progress.value = null;
  } finally {
    progressLoading.value = false;
  }
}

watch(() => form.classId, loadSessionsAndStudents);
watch(digestPage, loadDigests);
watch(digestStatus, () => {
  digestPage.value = 1;
  void loadDigests();
});
watch(inboxPage, loadInbox);
watch(unreadOnly, () => {
  inboxPage.value = 1;
  void loadInbox();
});
watch(progressChildId, loadProgress);
onMounted(() => {
  if (isCoordinator.value) {
    void loadTemplates();
    void loadClasses();
    void loadDigests();
  }
  if (isParent.value) {
    void loadInbox();
    void loadChildren();
  }
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Sổ liên lạc điện tử</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Báo cáo buổi học gửi phụ huynh theo mẫu tóm tắt bài học, tuyên dương và nhắc bài tập.
        Báo cáo công bố vào hộp thư trong ứng dụng của phụ huynh đã liên kết với học viên; chưa gửi
        qua Zalo/email.
      </p>
    </div>

    <template v-if="isCoordinator">
      <UCard>
        <template #header>
          <h2 class="font-semibold">
            {{ editingId ? 'Sửa bản nháp báo cáo' : 'Soạn báo cáo buổi học' }}
          </h2>
        </template>
        <div class="space-y-4">
          <div class="grid gap-3 sm:grid-cols-2">
            <UFormField label="Lớp học">
              <USelect
                v-model="form.classId"
                :items="classOptions"
                :disabled="!!editingId"
                placeholder="Chọn lớp học"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Buổi học">
              <USelect
                v-model="form.sessionId"
                :items="sessionOptions"
                :loading="sessionsLoading"
                :disabled="!!editingId"
                placeholder="Chọn buổi học"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Mẫu báo cáo">
              <USelect
                v-model="form.templateKind"
                :items="templateOptions"
                class="w-full"
                @update:model-value="applyTemplate"
              />
            </UFormField>
            <UFormField label="Gửi tới">
              <USelect v-model="form.studentId" :items="studentOptions" class="w-full" />
            </UFormField>
          </div>
          <UFormField label="Tiêu đề" hint="Tối đa 160 ký tự">
            <UInput v-model="form.title" class="w-full" />
          </UFormField>
          <UFormField label="Tóm tắt nội dung bài học" hint="Tối đa 2000 ký tự">
            <UTextarea v-model="form.lessonSummary" class="w-full" :rows="3" />
          </UFormField>
          <div class="grid gap-3 sm:grid-cols-2">
            <UFormField label="Tuyên dương" hint="Tuỳ chọn, tối đa 1000 ký tự">
              <UTextarea v-model="form.praiseNote" class="w-full" :rows="2" />
            </UFormField>
            <UFormField label="Nhắc bài tập" hint="Tuỳ chọn, tối đa 1000 ký tự">
              <UTextarea v-model="form.homeworkReminder" class="w-full" :rows="2" />
            </UFormField>
          </div>
          <div class="flex flex-wrap gap-2">
            <UButton icon="i-lucide-mail-open" :loading="submitting" @click="submitDigest">
              {{ editingId ? 'Lưu bản nháp' : 'Soạn nháp' }}
            </UButton>
            <UButton v-if="editingId" variant="soft" color="neutral" @click="cancelEdit">
              Huỷ sửa
            </UButton>
          </div>
        </div>
      </UCard>

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái">
          <USelect
            v-model="digestStatus"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Bản nháp', value: 'draft' },
              { label: 'Đã công bố', value: 'published' },
            ]"
            class="w-44"
          />
        </UFormField>
        <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="digestLoading" @click="loadDigests">
          Làm mới
        </UButton>
        <UBadge color="neutral" variant="soft">{{ digestTotal }} báo cáo</UBadge>
      </div>

      <div v-if="digestLoading && digests.length === 0" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-24" />
      </div>
      <UCard v-else-if="digests.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-mail-open" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có báo cáo buổi học nào</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Soạn nháp theo mẫu ở trên rồi công bố tới phụ huynh.
          </p>
        </div>
      </UCard>
      <template v-else>
        <ul class="space-y-3">
          <li v-for="item in digests" :key="item.id">
            <UCard>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-2">
                    <UBadge color="info" variant="soft">
                      {{ TEMPLATE_LABELS[item.templateKind] ?? item.templateKind }}
                    </UBadge>
                    <UBadge
                      :color="item.status === 'published' ? 'success' : 'neutral'"
                      variant="soft"
                    >
                      {{ item.status === 'published' ? 'Đã công bố' : 'Bản nháp' }}
                    </UBadge>
                    <span class="font-medium">{{ item.title }}</span>
                  </div>
                  <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                    {{ item.classCode }} — {{ item.className }} · buổi
                    {{ formatDateTime(item.sessionStartsAt) }}
                    <template v-if="item.studentName">· gửi riêng cho {{ item.studentName }}</template>
                    <template v-else>· cả lớp</template>
                  </p>
                  <p class="mt-1 text-sm whitespace-pre-line">{{ item.lessonSummary }}</p>
                  <p v-if="item.praiseNote" class="mt-1 text-sm">
                    <span class="font-medium">Tuyên dương:</span> {{ item.praiseNote }}
                  </p>
                  <p v-if="item.homeworkReminder" class="mt-1 text-sm">
                    <span class="font-medium">Nhắc bài tập:</span> {{ item.homeworkReminder }}
                  </p>
                  <p
                    v-if="item.status === 'published'"
                    class="mt-1 text-sm text-neutral-500 dark:text-neutral-400"
                  >
                    Đã công bố {{ item.publishedAt ? formatDateTime(item.publishedAt) : '' }} ·
                    {{ item.readCount }}/{{ item.recipientCount }} phụ huynh đã đọc trong ứng dụng
                  </p>
                </div>
                <div v-if="item.status === 'draft'" class="flex flex-wrap gap-2">
                  <UButton size="sm" variant="soft" color="neutral" @click="editDigest(item)">
                    Sửa nháp
                  </UButton>
                  <UButton
                    size="sm"
                    icon="i-lucide-send"
                    :loading="publishingId === item.id"
                    @click="publishDigest(item)"
                  >
                    Công bố tới phụ huynh
                  </UButton>
                </div>
              </div>
            </UCard>
          </li>
        </ul>
        <div class="flex justify-end">
          <UPagination v-model:page="digestPage" :total="digestTotal" :items-per-page="20" />
        </div>
      </template>
    </template>

    <template v-if="isParent">
      <UCard>
        <template #header>
          <h2 class="font-semibold">Báo cáo tiến độ của con</h2>
        </template>
        <div class="space-y-4">
          <UFormField label="Học viên">
            <USelect
              v-model="progressChildId"
              :items="childOptions"
              placeholder="Chọn con đã liên kết"
              class="w-full sm:w-72"
            />
          </UFormField>
          <div v-if="progressLoading" class="space-y-2" aria-busy="true">
            <USkeleton class="h-20" />
          </div>
          <template v-else-if="progress">
            <div class="grid gap-3 sm:grid-cols-3">
              <div>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">Chuyên cần</p>
                <p class="mt-1 text-2xl font-semibold">
                  {{ formatPercent(progress.attendance.attendancePercent) }}
                </p>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">
                  Có mặt {{ progress.attendance.present }} · muộn {{ progress.attendance.late }} ·
                  học bù {{ progress.attendance.madeUp }} · vắng {{ progress.attendance.absent }} ·
                  vắng có phép {{ progress.attendance.excused }} /
                  {{ progress.attendance.markedSessions }} buổi đã điểm danh
                </p>
              </div>
              <div>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">Điểm bài tập trung bình</p>
                <p class="mt-1 text-2xl font-semibold">
                  {{ formatPercent(progress.assignments.averagePercent) }}
                </p>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">
                  Đã nộp {{ progress.assignments.submitted }}/{{
                    progress.assignments.totalAssignments
                  }}
                  bài · thiếu {{ progress.assignments.missing }} bài quá hạn ·
                  {{ progress.assignments.gradedPublished }} bài đã công bố điểm
                </p>
              </div>
              <div>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">Điểm quiz</p>
                <p class="mt-1 text-2xl font-semibold">Chưa có</p>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">
                  Trung tâm chưa mở phân hệ thi trắc nghiệm.
                </p>
              </div>
            </div>
            <ul class="list-disc space-y-1 pl-5 text-sm text-neutral-500 dark:text-neutral-400">
              <li v-for="note in progress.notes" :key="note">{{ note }}</li>
            </ul>
          </template>
          <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
            Chưa có học viên nào liên kết với tài khoản phụ huynh này.
          </p>
        </div>
      </UCard>

      <div class="flex flex-wrap items-end gap-3">
        <h2 class="text-lg font-semibold">Hộp thư báo cáo buổi học</h2>
        <UCheckbox v-model="unreadOnly" label="Chỉ chưa đọc" />
        <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="inboxLoading" @click="loadInbox">
          Làm mới
        </UButton>
        <UBadge color="neutral" variant="soft">{{ inboxTotal }} báo cáo</UBadge>
      </div>

      <div v-if="inboxLoading && inbox.length === 0" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-24" />
      </div>
      <UCard v-else-if="inbox.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-mail-open" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có báo cáo buổi học nào</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Báo cáo trung tâm công bố cho con sẽ xuất hiện ở đây.
          </p>
        </div>
      </UCard>
      <template v-else>
        <ul class="space-y-3">
          <li v-for="item in inbox" :key="`${item.id}-${item.studentId}`">
            <UCard>
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex flex-wrap items-center gap-2">
                    <UBadge color="info" variant="soft">
                      {{ TEMPLATE_LABELS[item.templateKind] ?? item.templateKind }}
                    </UBadge>
                    <UBadge :color="item.readAt ? 'neutral' : 'warning'" variant="soft">
                      {{ item.readAt ? 'Đã đọc' : 'Chưa đọc' }}
                    </UBadge>
                    <span class="font-medium">{{ item.title }}</span>
                  </div>
                  <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                    {{ item.studentName }} · {{ item.classCode }} — {{ item.className }} · buổi
                    {{ formatDateTime(item.sessionStartsAt) }}
                  </p>
                  <p class="mt-1 text-sm whitespace-pre-line">{{ item.lessonSummary }}</p>
                  <p v-if="item.praiseNote" class="mt-1 text-sm">
                    <span class="font-medium">Tuyên dương:</span> {{ item.praiseNote }}
                  </p>
                  <p v-if="item.homeworkReminder" class="mt-1 text-sm">
                    <span class="font-medium">Nhắc bài tập:</span> {{ item.homeworkReminder }}
                  </p>
                </div>
                <UButton
                  v-if="!item.readAt"
                  size="sm"
                  variant="soft"
                  :loading="readingId === item.id"
                  @click="markRead(item)"
                >
                  Đánh dấu đã đọc
                </UButton>
              </div>
            </UCard>
          </li>
        </ul>
        <div class="flex justify-end">
          <UPagination v-model:page="inboxPage" :total="inboxTotal" :items-per-page="20" />
        </div>
      </template>
    </template>
  </div>
</template>
