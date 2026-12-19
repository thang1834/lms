<script setup lang="ts">
import type {
  CreateStudentProfileNoteRequest,
  StudentProfile360,
  StudentProfileNote,
  StudentProfileNoteCategory,
  StudentProfileSummary,
  UpdateStudentProfileNoteRequest,
} from '@lms/api-client';

// Student profile 360 (phase 5, feature 39, issue #23): the
// backend computes the profile on read (enrollments,
// attendance, assignments, tuition, care, certificates,
// guardians) and stores staff annotations. Notes are
// staff-only; students and parents have no view here.
const api = useApi();
const toast = useToast();

const items = ref<StudentProfileSummary[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const search = ref('');
const loading = ref(true);
const loadError = ref<string | null>(null);

const profile = ref<StudentProfile360 | null>(null);
const profileLoading = ref(false);
const profileError = ref<string | null>(null);
const submitting = ref(false);

const form = reactive({
  category: 'general' as StudentProfileNoteCategory,
  note: '',
  pinned: false,
});

const RISK_LABELS: Record<string, string> = {
  low_attendance: 'Chuyên cần thấp',
  outstanding_tuition: 'Còn công nợ học phí',
  overdue_tuition: 'Học phí quá hạn',
  care_follow_up_overdue: 'Quá hẹn chăm sóc',
  no_active_enrollment: 'Chưa ghi danh lớp nào',
};
const CATEGORY_LABELS: Record<string, string> = {
  goal: 'Mục tiêu',
  support: 'Cần hỗ trợ',
  risk: 'Nguy cơ',
  achievement: 'Thành tích',
  general: 'Chung',
};
const ENROLLMENT_LABELS: Record<string, string> = {
  active: 'Đang học',
  deferred: 'Bảo lưu',
  completed: 'Hoàn thành',
  withdrawn: 'Đã rút',
};
const RELATIONSHIP_LABELS: Record<string, string> = {
  father: 'Bố',
  mother: 'Mẹ',
  guardian: 'Người giám hộ',
  other: 'Khác',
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

function formatVnd(value: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(value)} ₫`;
}

async function loadList() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage),
    });
    if (search.value.trim()) params.set('q', search.value.trim());
    const result = await api.getPage<StudentProfileSummary>(
      `/api/v1/coordinator/student-profiles?${params.toString()}`,
    );
    items.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
    items.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}

async function openProfile(studentId: string) {
  profileLoading.value = true;
  profileError.value = null;
  try {
    profile.value = await api.get<StudentProfile360>(
      `/api/v1/coordinator/student-profiles/${studentId}`,
    );
  } catch (error) {
    profileError.value = errorMessage(error);
    profile.value = null;
  } finally {
    profileLoading.value = false;
  }
}

function applySearch() {
  page.value = 1;
  void loadList();
}

async function submitNote() {
  if (!profile.value || submitting.value) return;
  if (!form.note.trim()) {
    toast.add({ title: 'Nhập nội dung ghi chú hồ sơ trước khi lưu.', color: 'error' });
    return;
  }
  submitting.value = true;
  try {
    const body: CreateStudentProfileNoteRequest = {
      category: form.category,
      note: form.note.trim(),
      pinned: form.pinned,
    };
    await api.post<StudentProfileNote>(
      `/api/v1/coordinator/student-profiles/${profile.value.studentId}/notes`,
      body,
    );
    toast.add({ title: 'Đã thêm ghi chú hồ sơ học viên.', color: 'success' });
    form.note = '';
    form.pinned = false;
    await Promise.all([openProfile(profile.value.studentId), loadList()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

async function updateNote(note: StudentProfileNote, body: UpdateStudentProfileNoteRequest) {
  if (!profile.value || submitting.value) return;
  submitting.value = true;
  try {
    await api.put<StudentProfileNote>(
      `/api/v1/coordinator/student-profiles/${profile.value.studentId}/notes/${note.id}`,
      body,
    );
    await Promise.all([openProfile(profile.value.studentId), loadList()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

watch(page, loadList);
onMounted(loadList);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hồ sơ học viên 360°</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Một màn hình cho mỗi học viên: lớp đang học và lịch sử ghi danh, chuyên cần, bài tập,
        học phí/công nợ, chăm sóc, chứng chỉ, phụ huynh liên kết và ghi chú nội bộ của nhân viên.
        Ghi chú chỉ nhân viên xem được, học viên/phụ huynh không thấy.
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
        <UButton size="sm" variant="soft" @click="loadList">Thử lại</UButton>
      </template>
    </UAlert>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tìm học viên">
        <UInput
          v-model="search"
          icon="i-lucide-search"
          placeholder="Họ tên hoặc email"
          class="w-72"
          @keyup.enter="applySearch"
        />
      </UFormField>
      <UButton icon="i-lucide-search" variant="soft" :loading="loading" @click="applySearch">
        Tìm
      </UButton>
      <UBadge color="neutral" variant="soft">{{ total }} học viên</UBadge>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-20" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-user-round-search" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có học viên nào trong phạm vi của bạn</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Thử bỏ từ khoá tìm kiếm, hoặc kiểm tra lại lớp bạn phụ trách.
        </p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-3">
        <li v-for="item in items" :key="item.studentId">
          <UCard
            :class="
              profile?.studentId === item.studentId
                ? 'ring-1 ring-primary-400 dark:ring-primary-600'
                : ''
            "
          >
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="font-medium">{{ item.fullName }}</span>
                  <UBadge v-if="item.pinnedNoteCount > 0" color="primary" variant="soft">
                    {{ item.pinnedNoteCount }} ghi chú ghim
                  </UBadge>
                  <UBadge
                    v-for="flag in item.riskFlags"
                    :key="flag"
                    color="warning"
                    variant="soft"
                  >
                    {{ RISK_LABELS[flag] ?? flag }}
                  </UBadge>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  {{ item.email }} · {{ item.activeEnrollmentCount }} lớp đang học · chuyên cần
                  {{ item.attendanceRatePercent === null ? '—' : `${item.attendanceRatePercent}%` }}
                  · còn nợ {{ formatVnd(item.outstandingAmountVnd) }}
                  <template v-if="item.overdueInvoiceCount > 0">
                    ({{ item.overdueInvoiceCount }} hoá đơn quá hạn)
                  </template>
                </p>
              </div>
              <UButton
                size="sm"
                variant="soft"
                icon="i-lucide-id-card"
                @click="openProfile(item.studentId)"
              >
                Xem hồ sơ 360°
              </UButton>
            </div>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>

    <UAlert
      v-if="profileError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="profileError"
    />
    <div v-if="profileLoading" class="space-y-2" aria-busy="true">
      <USkeleton class="h-40" />
    </div>
    <UCard v-else-if="profile">
      <template #header>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h2 class="font-semibold">
            {{ profile.fullName }}
            <span class="text-sm font-normal text-neutral-500 dark:text-neutral-400">
              {{ profile.email }}
            </span>
          </h2>
          <UButton size="sm" variant="ghost" icon="i-lucide-x" @click="profile = null">
            Đóng
          </UButton>
        </div>
        <div v-if="profile.riskFlags.length > 0" class="mt-2 flex flex-wrap gap-2">
          <UBadge v-for="flag in profile.riskFlags" :key="flag" color="warning" variant="soft">
            {{ RISK_LABELS[flag] ?? flag }}
          </UBadge>
        </div>
      </template>

      <div class="grid gap-4 md:grid-cols-2">
        <section class="space-y-1 text-sm">
          <h3 class="font-medium">Phụ huynh liên kết</h3>
          <p v-if="profile.guardians.length === 0" class="text-neutral-500 dark:text-neutral-400">
            Chưa liên kết phụ huynh.
          </p>
          <p v-for="guardian in profile.guardians" :key="guardian.parentUserId">
            {{ guardian.fullName }}
            ({{ RELATIONSHIP_LABELS[guardian.relationship] ?? guardian.relationship }})
          </p>
        </section>
        <section class="space-y-1 text-sm">
          <h3 class="font-medium">Chuyên cần &amp; bài tập</h3>
          <p>
            Có mặt {{ profile.attendance.present }} · muộn {{ profile.attendance.late }} · vắng
            {{ profile.attendance.absent }} · vắng có phép {{ profile.attendance.excused }} ·
            tỷ lệ
            {{ profile.attendance.ratePercent === null ? '—' : `${profile.attendance.ratePercent}%` }}
          </p>
          <p>
            Bài đã nộp {{ profile.assignments.submittedCount }} · đã chấm
            {{ profile.assignments.gradedCount }} · nộp muộn {{ profile.assignments.lateCount }} ·
            điểm trung bình {{ profile.assignments.averageScore ?? '—' }}
          </p>
        </section>
        <section class="space-y-1 text-sm">
          <h3 class="font-medium">Học phí</h3>
          <p>
            {{ profile.tuition.invoiceCount }} hoá đơn · tổng
            {{ formatVnd(profile.tuition.totalAmountVnd) }} · đã thu
            {{ formatVnd(profile.tuition.paidAmountVnd) }} · còn nợ
            {{ formatVnd(profile.tuition.outstandingAmountVnd) }}
          </p>
          <p v-if="profile.tuition.nextDueDate">
            Hạn thu gần nhất: {{ profile.tuition.nextDueDate }}
            <template v-if="profile.tuition.overdueInvoiceCount > 0">
              ({{ profile.tuition.overdueInvoiceCount }} hoá đơn quá hạn)
            </template>
          </p>
        </section>
        <section class="space-y-1 text-sm">
          <h3 class="font-medium">Chăm sóc &amp; chứng chỉ</h3>
          <p>
            {{ profile.care.logCount }} nhật ký chăm sóc
            <template v-if="profile.care.lastLogAt">
              · gần nhất {{ formatDateTime(profile.care.lastLogAt) }}
            </template>
            <template v-if="profile.care.nextFollowUpAt">
              · hẹn gọi lại {{ formatDateTime(profile.care.nextFollowUpAt) }}
            </template>
          </p>
          <p v-if="profile.certificates.length === 0" class="text-neutral-500 dark:text-neutral-400">
            Chưa có chứng chỉ.
          </p>
          <p v-for="certificate in profile.certificates" :key="certificate.certificateCode">
            {{ certificate.certificateCode }} ·
            {{ certificate.status === 'issued' ? 'đã cấp' : 'đã thu hồi' }}
            <template v-if="certificate.gradeClassification">
              · {{ certificate.gradeClassification }}
            </template>
          </p>
        </section>
      </div>

      <section class="mt-4 space-y-2">
        <h3 class="font-medium">Lịch sử ghi danh</h3>
        <p
          v-if="profile.enrollments.length === 0"
          class="text-sm text-neutral-500 dark:text-neutral-400"
        >
          Chưa ghi danh lớp nào.
        </p>
        <ul v-else class="space-y-1 text-sm">
          <li v-for="enrollment in profile.enrollments" :key="enrollment.enrollmentId">
            <UBadge color="neutral" variant="soft">
              {{ ENROLLMENT_LABELS[enrollment.status] ?? enrollment.status }}
            </UBadge>
            {{ enrollment.classCode }} — {{ enrollment.className }} ({{
              enrollment.courseName
            }}) · ghi danh {{ formatDateTime(enrollment.enrolledAt) }}
          </li>
        </ul>
      </section>

      <template #footer>
        <div class="space-y-4">
          <h3 class="font-medium">Ghi chú nội bộ ({{ profile.activeNoteCount }})</h3>
          <p v-if="profile.notes.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
            Chưa có ghi chú nào cho học viên này.
          </p>
          <ul v-else class="space-y-3">
            <li
              v-for="note in profile.notes"
              :key="note.id"
              class="border-l-2 border-neutral-200 pl-3 dark:border-neutral-700"
            >
              <div class="flex flex-wrap items-center gap-2 text-sm">
                <UBadge v-if="note.pinned" color="primary" variant="soft">Đã ghim</UBadge>
                <UBadge color="neutral" variant="soft">
                  {{ CATEGORY_LABELS[note.category] ?? note.category }}
                </UBadge>
                <span class="text-neutral-500 dark:text-neutral-400">
                  {{ formatDateTime(note.createdAt) }}
                  <template v-if="note.createdByName">bởi {{ note.createdByName }}</template>
                </span>
                <UButton
                  size="xs"
                  variant="ghost"
                  :loading="submitting"
                  @click="updateNote(note, { pinned: !note.pinned })"
                >
                  {{ note.pinned ? 'Bỏ ghim' : 'Ghim' }}
                </UButton>
                <UButton
                  size="xs"
                  variant="ghost"
                  color="neutral"
                  :loading="submitting"
                  @click="updateNote(note, { status: 'archived' })"
                >
                  Lưu trữ
                </UButton>
              </div>
              <p class="mt-1 text-sm whitespace-pre-line">{{ note.note }}</p>
            </li>
          </ul>

          <div class="grid gap-3 sm:grid-cols-2">
            <UFormField label="Loại ghi chú">
              <USelect
                v-model="form.category"
                :items="[
                  { label: 'Mục tiêu', value: 'goal' },
                  { label: 'Cần hỗ trợ', value: 'support' },
                  { label: 'Nguy cơ', value: 'risk' },
                  { label: 'Thành tích', value: 'achievement' },
                  { label: 'Chung', value: 'general' },
                ]"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Ghim ghi chú">
              <USwitch v-model="form.pinned" label="Hiện trên cùng hồ sơ" />
            </UFormField>
          </div>
          <UFormField label="Nội dung ghi chú" hint="Tối đa 2000 ký tự, chỉ nhân viên xem">
            <UTextarea
              v-model="form.note"
              class="w-full"
              :rows="3"
              placeholder="Ví dụ: Mục tiêu đạt B2 cuối khoá; cần kèm thêm buổi tối thứ 5."
            />
          </UFormField>
          <UButton icon="i-lucide-save" :loading="submitting" @click="submitNote">
            Thêm ghi chú hồ sơ
          </UButton>
        </div>
      </template>
    </UCard>
  </div>
</template>
