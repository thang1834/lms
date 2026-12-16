<script setup lang="ts">
import type {
  Course,
  CourseLesson,
  CourseLessons,
  HeartbeatResult,
  LinkedChild,
} from '@lms/api-client';

// Course video lessons with anti-skip progress (phase 4, issue
// #8). Students watch published lessons in sequence: the player
// blocks seeking past the watched frontier and sends a heartbeat
// every 5 seconds while playing; the server credits only real
// elapsed time, clamps jumps and completes a lesson at 95% of its
// duration, unlocking the next one. This is a deterrent, not DRM.
// Parents see the linked child's progress without video URLs;
// academic managers create/edit/delete lessons.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const MANAGER_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER'];
const canManage = computed(() => MANAGER_ROLES.some((role) => auth.roles.includes(role)));
const isStudent = computed(() => auth.roles.includes('STUDENT'));
const isParent = computed(
  () => auth.roles.includes('PARENT') && !isStudent.value && !canManage.value,
);

const STATUS_LABELS: Record<string, string> = {
  draft: 'Bản nháp',
  published: 'Đã xuất bản',
  archived: 'Đã lưu trữ',
};
function statusLabel(status: string): string {
  return STATUS_LABELS[status] ?? status;
}
function formatDuration(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return minutes > 0 ? `${minutes} phút ${rest} giây` : `${rest} giây`;
}
function formatClock(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds));
  const minutes = Math.floor(total / 60);
  const rest = total % 60;
  return `${minutes}:${String(rest).padStart(2, '0')}`;
}

// --- Course picker ---------------------------------------------------
const courses = ref<Course[]>([]);
const selectedCourseId = ref('');
const loading = ref(true);
const loadError = ref<string | null>(null);
const courseOptions = computed(() =>
  courses.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);

async function loadCourses() {
  loading.value = true;
  loadError.value = null;
  try {
    const result = await api.getPage<Course>('/api/v1/courses?page=1&perPage=100');
    courses.value = result.items;
    if (courses.value.length > 0 && !selectedCourseId.value) {
      selectedCourseId.value = courses.value[0]!.id;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

// --- Parent child picker ---------------------------------------------
const children = ref<LinkedChild[]>([]);
const selectedChildId = ref('');
const childOptions = computed(() =>
  children.value.map((child) => ({ label: child.studentName, value: child.studentUserId })),
);

async function loadChildren() {
  if (!isParent.value) return;
  try {
    const result = await api.getPage<LinkedChild>(
      '/api/v1/attendance/my-children?page=1&perPage=20',
    );
    children.value = result.items;
    if (children.value.length > 0 && !selectedChildId.value) {
      selectedChildId.value = children.value[0]!.studentUserId;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  }
}

// --- Lesson list + progress ------------------------------------------
const courseLessons = ref<CourseLessons | null>(null);
const lessonsLoading = ref(false);
const lessonPage = ref(1);
const lessonPerPage = ref(20);
const pagedLessons = computed(() => {
  const all = courseLessons.value?.lessons ?? [];
  const start = (lessonPage.value - 1) * lessonPerPage.value;
  return all.slice(start, start + lessonPerPage.value);
});

async function loadLessons() {
  courseLessons.value = null;
  stopHeartbeat();
  playingLessonId.value = '';
  if (!selectedCourseId.value) return;
  if (isParent.value && !selectedChildId.value) return;
  lessonsLoading.value = true;
  try {
    courseLessons.value = isParent.value
      ? await api.get<CourseLessons>(
          `/api/v1/courses/${selectedCourseId.value}/progress?studentId=${selectedChildId.value}`,
        )
      : await api.get<CourseLessons>(`/api/v1/courses/${selectedCourseId.value}/lessons`);
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    lessonsLoading.value = false;
  }
}

function lessonState(lesson: CourseLesson): { label: string; color: 'success' | 'neutral' | 'warning' } {
  if (lesson.completed) return { label: 'Đã hoàn thành', color: 'success' };
  if (!lesson.unlocked) return { label: 'Chưa mở khoá', color: 'neutral' };
  if (lesson.maxWatchedSeconds > 0) return { label: 'Đang học', color: 'warning' };
  return { label: 'Chưa học', color: 'neutral' };
}

// --- Player with client-side anti-skip + heartbeat -------------------
const videoRef = ref<HTMLVideoElement | null>(null);
const playingLessonId = ref('');
const playingLesson = computed(
  () => courseLessons.value?.lessons.find((lesson) => lesson.id === playingLessonId.value) ?? null,
);
let heartbeatTimer: ReturnType<typeof setInterval> | null = null;
let heartbeatInFlight = false;

function openLesson(lesson: CourseLesson) {
  if (!lesson.unlocked || !lesson.videoUrl) return;
  stopHeartbeat();
  playingLessonId.value = lesson.id;
  nextTick(() => {
    const video = videoRef.value;
    if (video && lesson.lastPositionSeconds > 0) {
      video.currentTime = Math.min(lesson.lastPositionSeconds, lesson.maxWatchedSeconds);
    }
  });
}

async function sendHeartbeat() {
  const lesson = playingLesson.value;
  const video = videoRef.value;
  if (!lesson || !video || !isStudent.value || heartbeatInFlight) return;
  heartbeatInFlight = true;
  try {
    const result = await api.post<HeartbeatResult>(`/api/v1/lessons/${lesson.id}/heartbeat`, {
      positionSeconds: Math.floor(video.currentTime),
    });
    lesson.lastPositionSeconds = result.lastPositionSeconds;
    lesson.maxWatchedSeconds = result.maxWatchedSeconds;
    lesson.progressPercent = result.progressPercent;
    lesson.completed = result.completed;
    lesson.completedAt = result.completedAt;
    if (courseLessons.value) {
      courseLessons.value.completedLessons = result.completedLessons;
      courseLessons.value.totalLessons = result.totalLessons;
      courseLessons.value.progressPercent = result.courseProgressPercent;
    }
    if (result.clamped) {
      video.currentTime = result.allowedPositionSeconds;
      toast.add({
        title: 'Chưa tua tới đoạn này được — hãy xem hết phần đã học trước.',
        color: 'warning',
      });
    }
    if (result.nextLessonUnlocked) {
      toast.add({ title: 'Đã hoàn thành bài giảng, bài tiếp theo đã mở khoá.', color: 'success' });
      await loadLessons();
    }
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    stopHeartbeat();
  } finally {
    heartbeatInFlight = false;
  }
}

function startHeartbeat() {
  stopHeartbeat();
  heartbeatTimer = setInterval(() => {
    void sendHeartbeat();
  }, 5000);
}

function stopHeartbeat() {
  if (heartbeatTimer !== null) {
    clearInterval(heartbeatTimer);
    heartbeatTimer = null;
  }
}

function onVideoPlay() {
  if (isStudent.value) startHeartbeat();
}

function onVideoPause() {
  stopHeartbeat();
  void sendHeartbeat();
}

// Client-side deterrent mirroring the server rule: never seek
// past the watched frontier (plus the same small tolerance).
function onVideoSeeking() {
  const lesson = playingLesson.value;
  const video = videoRef.value;
  if (!lesson || !video || !isStudent.value || lesson.completed) return;
  const ceiling = lesson.maxWatchedSeconds + 5;
  if (video.currentTime > ceiling) {
    video.currentTime = ceiling;
    toast.add({
      title: 'Chưa tua tới đoạn này được — hãy xem hết phần đã học trước.',
      color: 'warning',
    });
  }
}

onUnmounted(stopHeartbeat);

// --- Lesson management (academic managers) ----------------------------
const formOpen = ref(false);
const editingId = ref('');
const saving = ref(false);
const form = reactive({
  title: '',
  videoUrl: '',
  durationSeconds: 600,
  sortOrder: 0,
  status: 'draft',
});
const STATUS_OPTIONS = [
  { label: 'Bản nháp', value: 'draft' },
  { label: 'Đã xuất bản', value: 'published' },
  { label: 'Đã lưu trữ', value: 'archived' },
];

function openCreate() {
  editingId.value = '';
  Object.assign(form, {
    title: '',
    videoUrl: '',
    durationSeconds: 600,
    sortOrder: (courseLessons.value?.lessons.length ?? 0) + 1,
    status: 'draft',
  });
  formOpen.value = true;
}

function openEdit(lesson: CourseLesson) {
  editingId.value = lesson.id;
  Object.assign(form, {
    title: lesson.title,
    videoUrl: lesson.videoUrl ?? '',
    durationSeconds: lesson.durationSeconds,
    sortOrder: lesson.sortOrder,
    status: lesson.status,
  });
  formOpen.value = true;
}

async function saveLesson() {
  if (!selectedCourseId.value) return;
  saving.value = true;
  try {
    const body = {
      title: form.title,
      videoUrl: form.videoUrl,
      durationSeconds: Number(form.durationSeconds),
      sortOrder: Number(form.sortOrder),
      status: form.status,
    };
    if (editingId.value) {
      await api.put<CourseLesson>(`/api/v1/lessons/${editingId.value}`, body);
      toast.add({ title: 'Đã cập nhật bài giảng.', color: 'success' });
    } else {
      await api.post<CourseLesson>(`/api/v1/courses/${selectedCourseId.value}/lessons`, body);
      toast.add({ title: 'Đã tạo bài giảng.', color: 'success' });
    }
    formOpen.value = false;
    await loadLessons();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    saving.value = false;
  }
}

const deletingId = ref('');
async function deleteLesson(lesson: CourseLesson) {
  deletingId.value = lesson.id;
  try {
    await api.delete(`/api/v1/lessons/${lesson.id}`);
    toast.add({ title: 'Đã xoá bài giảng.', color: 'success' });
    await loadLessons();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    deletingId.value = '';
  }
}

watch(selectedCourseId, async () => {
  lessonPage.value = 1;
  await loadLessons();
});
watch(selectedChildId, loadLessons);
onMounted(async () => {
  await loadChildren();
  await loadCourses();
  await loadLessons();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Bài giảng &amp; tiến độ</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Xem video bài giảng theo thứ tự: hoàn thành 95% một bài sẽ mở khoá bài tiếp theo, không
        tua vượt phần đã xem. Đây là biện pháp răn đe chống tua, không phải DRM.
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
        <UButton size="sm" variant="soft" @click="loadCourses">Thử lại</UButton>
      </template>
    </UAlert>

    <div v-if="loading" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UCard v-else-if="courses.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-monitor-play" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Chưa có khoá học nào trong phạm vi của bạn</p>
      </div>
    </UCard>

    <template v-else>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Khoá học" class="min-w-72 flex-1">
          <USelect v-model="selectedCourseId" :items="courseOptions" class="w-full" />
        </UFormField>
        <UFormField v-if="isParent" label="Học viên" class="min-w-56">
          <USelect v-model="selectedChildId" :items="childOptions" class="w-full" />
        </UFormField>
        <UButton v-if="canManage" icon="i-lucide-plus" @click="openCreate">
          Thêm bài giảng
        </UButton>
      </div>

      <!-- Create / edit form -->
      <UCard v-if="formOpen && canManage">
        <form class="grid gap-4" @submit.prevent="saveLesson">
          <UFormField label="Tiêu đề bài giảng">
            <UInput v-model="form.title" required maxlength="200" class="w-full" />
          </UFormField>
          <UFormField label="Link video (http/https)">
            <UInput
              v-model="form.videoUrl"
              required
              type="url"
              class="w-full"
              placeholder="https://cdn.example.com/bai-1.mp4"
            />
          </UFormField>
          <div class="grid gap-4 sm:grid-cols-3">
            <UFormField label="Thời lượng (giây)">
              <UInput v-model="form.durationSeconds" required type="number" min="1" class="w-full" />
            </UFormField>
            <UFormField label="Thứ tự">
              <UInput v-model="form.sortOrder" required type="number" min="0" class="w-full" />
            </UFormField>
            <UFormField label="Trạng thái">
              <USelect v-model="form.status" :items="STATUS_OPTIONS" class="w-full" />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" icon="i-lucide-save" :loading="saving">Lưu bài giảng</UButton>
            <UButton variant="soft" color="neutral" @click="formOpen = false">Huỷ</UButton>
          </div>
        </form>
      </UCard>

      <!-- Course progress -->
      <UCard v-if="courseLessons">
        <div class="space-y-2">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <p class="font-medium">
              Tiến độ khoá học<template v-if="courseLessons.studentName">
                — {{ courseLessons.studentName }}</template
              >
            </p>
            <UBadge color="primary" variant="soft">
              {{ courseLessons.completedLessons }}/{{ courseLessons.totalLessons }} bài ·
              {{ courseLessons.progressPercent }}%
            </UBadge>
          </div>
          <UProgress :model-value="courseLessons.progressPercent" />
        </div>
      </UCard>

      <!-- Player -->
      <UCard v-if="playingLesson">
        <div class="space-y-3">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <h2 class="text-lg font-semibold">{{ playingLesson.title }}</h2>
            <UBadge :color="lessonState(playingLesson).color" variant="soft">
              {{ lessonState(playingLesson).label }} · {{ playingLesson.progressPercent }}%
            </UBadge>
          </div>
          <video
            v-if="playingLesson.videoUrl"
            ref="videoRef"
            :src="playingLesson.videoUrl"
            controls
            class="aspect-video w-full rounded-lg bg-black"
            @play="onVideoPlay"
            @pause="onVideoPause"
            @seeking="onVideoSeeking"
            @ended="onVideoPause"
          />
          <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
            Bài giảng chưa mở khoá hoặc không có link video.
          </p>
          <UProgress :model-value="playingLesson.progressPercent" />
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Đã xem tới {{ formatClock(playingLesson.maxWatchedSeconds) }} /
            {{ formatClock(playingLesson.durationSeconds) }}. Hoàn thành khi xem đạt 95% thời
            lượng.
          </p>
        </div>
      </UCard>

      <!-- Lesson list -->
      <section class="space-y-3">
        <div class="flex flex-wrap items-end justify-between gap-3">
          <h2 class="text-lg font-semibold">Danh sách bài giảng</h2>
          <UFormField label="Số dòng">
            <USelect
              v-model="lessonPerPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>
        <div v-if="lessonsLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UCard v-else-if="!courseLessons || courseLessons.lessons.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-monitor-play" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Khoá học chưa có bài giảng nào</p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Bài giảng đã xuất bản sẽ hiện tại đây theo thứ tự học.
            </p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Bài giảng</th>
                    <th class="px-4 py-3 font-medium">Thời lượng</th>
                    <th class="px-4 py-3 font-medium">Tiến độ</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="lesson in pagedLessons"
                    :key="lesson.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                    :class="
                      playingLessonId === lesson.id ? 'bg-primary-50 dark:bg-primary-950/40' : ''
                    "
                  >
                    <td class="px-4 py-3">
                      <div class="flex items-center gap-1 font-medium">
                        <UIcon
                          v-if="!lesson.unlocked"
                          name="i-lucide-lock"
                          class="size-4 text-neutral-400"
                          aria-label="Chưa mở khoá"
                        />
                        <UIcon
                          v-else-if="lesson.completed"
                          name="i-lucide-circle-check"
                          class="size-4 text-success-600 dark:text-success-400"
                          aria-label="Đã hoàn thành"
                        />
                        {{ lesson.title }}
                      </div>
                      <div
                        v-if="canManage"
                        class="text-neutral-500 dark:text-neutral-400"
                      >
                        Thứ tự {{ lesson.sortOrder }} · {{ statusLabel(lesson.status) }}
                      </div>
                    </td>
                    <td class="px-4 py-3">{{ formatDuration(lesson.durationSeconds) }}</td>
                    <td class="min-w-40 px-4 py-3">
                      <UProgress :model-value="lesson.progressPercent" size="sm" />
                      <div class="mt-1 text-neutral-500 dark:text-neutral-400">
                        {{ lesson.progressPercent }}% · đã xem
                        {{ formatClock(lesson.maxWatchedSeconds) }}
                      </div>
                    </td>
                    <td class="px-4 py-3">
                      <UBadge :color="lessonState(lesson).color" variant="soft">
                        {{ lessonState(lesson).label }}
                      </UBadge>
                    </td>
                    <td class="px-4 py-3">
                      <div class="flex flex-wrap gap-2">
                        <UButton
                          v-if="lesson.unlocked && lesson.videoUrl"
                          size="sm"
                          variant="soft"
                          icon="i-lucide-play"
                          @click="openLesson(lesson)"
                        >
                          Xem
                        </UButton>
                        <template v-if="canManage">
                          <UButton size="sm" variant="soft" color="neutral" @click="openEdit(lesson)">
                            Sửa
                          </UButton>
                          <UButton
                            size="sm"
                            variant="soft"
                            color="error"
                            :loading="deletingId === lesson.id"
                            @click="deleteLesson(lesson)"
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
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="lessonPage"
              :total="courseLessons.lessons.length"
              :items-per-page="lessonPerPage"
            />
          </div>
        </template>
      </section>
    </template>
  </div>
</template>
