<script setup lang="ts">
import type {
  Certificate,
  CertificateStatus,
  Class,
  ClassStudentsResponse,
  IssueCertificateRequest,
} from '@lms/api-client';

// Digital certificates (phase 7, issue #11, US-FRP-02):
// SUPER_ADMIN/ACADEMIC_MANAGER issue a certificate for a
// student whose enrollment in the class is completed or
// whose capstone passed, and may revoke it with an internal
// reason; students and linked parents see their own
// certificates with the public verification link. The
// backend re-checks eligibility and scope on every request
// and never exposes the revocation reason publicly.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

const STATUS_LABELS: Record<CertificateStatus, string> = {
  issued: 'Còn hiệu lực',
  revoked: 'Đã thu hồi',
};
const STATUS_COLORS: Record<CertificateStatus, 'success' | 'error'> = {
  issued: 'success',
  revoked: 'error',
};

function formatDate(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

function verifyUrl(certificate: Certificate): string {
  return `${window.location.origin}${certificate.verificationPath}`;
}

async function copyVerifyLink(certificate: Certificate) {
  try {
    await navigator.clipboard.writeText(verifyUrl(certificate));
    toast.add({ title: 'Đã sao chép link xác thực công khai.', color: 'success' });
  } catch {
    toast.add({ title: verifyUrl(certificate), color: 'info' });
  }
}

// --- Certificate list ---------------------------------------------------
const certificates = ref<Certificate[]>([]);
const total = ref(0);
const page = ref(1);
const loading = ref(false);
const statusFilter = ref('');
const search = ref('');
const statusOptions = [
  { label: 'Mọi trạng thái', value: '' },
  ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value })),
];

async function loadCertificates() {
  loading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: '20',
    });
    if (statusFilter.value) params.set('status', statusFilter.value);
    if (search.value.trim()) params.set('q', search.value.trim());
    const result = await api.getPage<Certificate>(
      `/api/v1/certificates?${params.toString()}`,
    );
    certificates.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    certificates.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}
watch([statusFilter, page], loadCertificates);

// --- Issue form (managers) ------------------------------------------------
const classes = ref<Class[]>([]);
const classOptions = computed(() =>
  classes.value
    .filter((item) => item.status !== 'cancelled')
    .map((item) => ({
      label: `${item.code} — ${item.name} (${item.courseName})`,
      value: item.id,
    })),
);
const classStudents = ref<{ label: string; value: string }[]>([]);
const issueForm = reactive({
  classId: '',
  studentId: '',
  gradeClassification: '',
});
const actionLoading = ref(false);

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
  issueForm.studentId = '';
  if (!issueForm.classId) return;
  try {
    const result = await api.get<ClassStudentsResponse>(
      `/api/v1/classes/${issueForm.classId}/students?page=1&perPage=100`,
    );
    classStudents.value = result.students
      .filter((student) => ['active', 'completed'].includes(student.status))
      .map((student) => ({
        label: `${student.studentName} (${student.studentEmail}) — ghi danh ${student.status === 'completed' ? 'đã hoàn thành' : 'đang học'}`,
        value: student.studentUserId,
      }));
  } catch (error) {
    notifyError(error);
  }
}
watch(() => issueForm.classId, loadClassStudents);

async function issueCertificate() {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: IssueCertificateRequest = {
      classId: issueForm.classId,
      studentId: issueForm.studentId,
      gradeClassification: issueForm.gradeClassification.trim() || null,
    };
    const created = await api.post<Certificate>('/api/v1/certificates', body);
    toast.add({
      title: `Đã cấp chứng chỉ ${created.certificateCode} cho ${created.studentName}.`,
      color: 'success',
    });
    issueForm.studentId = '';
    issueForm.gradeClassification = '';
    page.value = 1;
    await loadCertificates();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Revoke (managers) ------------------------------------------------------
const revokeTarget = ref<Certificate | null>(null);
const revokeReason = ref('');

async function revokeCertificate() {
  if (!revokeTarget.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    const revoked = await api.post<Certificate>(
      `/api/v1/certificates/${revokeTarget.value.id}/revoke`,
      { reason: revokeReason.value.trim() },
    );
    toast.add({
      title: `Đã thu hồi chứng chỉ ${revoked.certificateCode}. Link xác thực công khai sẽ hiện trạng thái đã thu hồi.`,
      color: 'success',
    });
    revokeTarget.value = null;
    revokeReason.value = '';
    await loadCertificates();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

onMounted(() => {
  void loadCertificates();
  if (isManager.value) void loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Chứng chỉ số</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Chứng chỉ hoàn thành khoá học có mã duy nhất và link xác thực công khai
        <span class="font-mono">/verify/[mã chứng chỉ]</span> để nhà tuyển dụng kiểm
        chứng. Học viên đủ điều kiện khi ghi danh lớp đã hoàn thành hoặc đồ án tốt
        nghiệp đạt; chứng chỉ đã thu hồi vẫn xác thực được ở trạng thái đã thu hồi,
        lý do thu hồi chỉ quản lý trung tâm nhìn thấy.
      </p>
    </div>

    <UCard v-if="isManager">
      <template #header>
        <h2 class="font-semibold">Cấp chứng chỉ</h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField label="Lớp học" required>
          <USelect
            v-model="issueForm.classId"
            :items="classOptions"
            placeholder="Chọn lớp học"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Học viên" required>
          <USelect
            v-model="issueForm.studentId"
            :items="classStudents"
            placeholder="Chọn học viên của lớp"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Xếp loại (tuỳ chọn)">
          <UInput
            v-model="issueForm.gradeClassification"
            class="w-full"
            maxlength="100"
            placeholder="Ví dụ: Xuất sắc, Giỏi, Khá"
          />
        </UFormField>
      </div>
      <template #footer>
        <UButton
          icon="i-lucide-award"
          :loading="actionLoading"
          :disabled="!issueForm.classId || !issueForm.studentId"
          @click="issueCertificate"
        >
          Cấp chứng chỉ
        </UButton>
      </template>
    </UCard>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Trạng thái">
        <USelect v-model="statusFilter" :items="statusOptions" class="w-56" />
      </UFormField>
      <UFormField label="Tìm theo mã / học viên / khoá học">
        <UInput
          v-model="search"
          icon="i-lucide-search"
          class="w-72"
          @keyup.enter="page = 1; loadCertificates()"
        />
      </UFormField>
      <UButton
        icon="i-lucide-refresh-cw"
        variant="soft"
        :loading="loading"
        @click="loadCertificates"
      >
        Làm mới
      </UButton>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Danh sách chứng chỉ ({{ total }})</h2>
      </template>
      <div
        v-if="certificates.length === 0"
        class="py-8 text-center text-sm text-neutral-500"
      >
        Chưa có chứng chỉ nào trong phạm vi của bạn.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="certificate in certificates"
          :key="certificate.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              {{ certificate.studentName }} · {{ certificate.courseName }}
              <span v-if="certificate.gradeClassification">
                · xếp loại {{ certificate.gradeClassification }}
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              <span class="font-mono">{{ certificate.certificateCode }}</span>
              · lớp {{ certificate.classCode }} — {{ certificate.className }}
              · cấp ngày {{ formatDate(certificate.issuedAt) }} bởi
              {{ certificate.issuedByName }}
            </p>
            <p
              v-if="certificate.status === 'revoked'"
              class="text-sm text-neutral-500 dark:text-neutral-400"
            >
              Thu hồi ngày {{ formatDate(certificate.revokedAt) }}
              <span v-if="certificate.revokedByName">
                bởi {{ certificate.revokedByName }}
              </span>
              <span v-if="certificate.revokeReason">
                · lý do nội bộ: {{ certificate.revokeReason }}
              </span>
            </p>
          </div>
          <UBadge :color="STATUS_COLORS[certificate.status]" variant="soft">
            {{ STATUS_LABELS[certificate.status] }}
          </UBadge>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-link"
            @click="copyVerifyLink(certificate)"
          >
            Sao chép link xác thực
          </UButton>
          <UButton
            size="sm"
            variant="ghost"
            icon="i-lucide-external-link"
            :to="certificate.verificationPath"
            target="_blank"
          >
            Xem trang xác thực
          </UButton>
          <UButton
            v-if="isManager && certificate.status === 'issued'"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-ban"
            @click="revokeTarget = certificate"
          >
            Thu hồi
          </UButton>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="page" :total="total" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="revokeTarget">
      <template #header>
        <h2 class="font-semibold">
          Thu hồi chứng chỉ {{ revokeTarget.certificateCode }}
        </h2>
      </template>
      <p class="mb-3 text-sm text-neutral-500 dark:text-neutral-400">
        Chứng chỉ của {{ revokeTarget.studentName }} ({{ revokeTarget.courseName }})
        sẽ chuyển sang trạng thái đã thu hồi trên trang xác thực công khai. Lý do
        bên dưới là nội bộ, không hiển thị công khai. Học viên có thể được cấp lại
        chứng chỉ mới với mã mới sau khi thu hồi.
      </p>
      <UFormField label="Lý do thu hồi (nội bộ)" required>
        <UTextarea v-model="revokeReason" class="w-full" :rows="3" maxlength="1000" />
      </UFormField>
      <template #footer>
        <div class="flex gap-3">
          <UButton
            color="error"
            icon="i-lucide-ban"
            :loading="actionLoading"
            :disabled="!revokeReason.trim()"
            @click="revokeCertificate"
          >
            Xác nhận thu hồi
          </UButton>
          <UButton variant="soft" @click="revokeTarget = null; revokeReason = ''">
            Huỷ
          </UButton>
        </div>
      </template>
    </UCard>
  </div>
</template>
