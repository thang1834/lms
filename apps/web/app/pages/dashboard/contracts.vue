<script setup lang="ts">
import type {
  Class,
  ClassStudentsResponse,
  Contract,
  ContractStatus,
  ContractTemplate,
  ContractTemplateRequest,
  ContractType,
  CreateContractRequest,
  PrintableContract,
} from '@lms/api-client';

// Electronic training contracts (phase 8, issue #12,
// FR-CONTRACT-01): staff keep contract templates and create
// a draft contract for a student; issuing freezes the
// rendered content snapshot with its SHA-256 digest, then
// the student themself or a linked parent signs in the app
// (typed full name + explicit acceptance, exactly once).
// The printable document is HTML to print or save as PDF;
// binary PDF with an electronic seal is the later FR-PDF-01
// engine, and SMS OTP / CA signatures wait for a provider
// decision. The backend re-checks scope on every request.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isStaff = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const canSign = computed(() =>
  ['STUDENT', 'PARENT'].some((role) => auth.roles.includes(role)),
);

const TYPE_LABELS: Record<ContractType, string> = {
  TRAINING_COMMITMENT: 'Cam kết đào tạo',
  TUITION_INSTALLMENT: 'Trả góp học phí',
  JOB_PLACEMENT_GUARANTEE: 'Cam kết việc làm',
};
const STATUS_LABELS: Record<ContractStatus, string> = {
  draft: 'Bản nháp',
  issued: 'Chờ ký',
  signed: 'Đã ký',
  voided: 'Đã huỷ',
};
const STATUS_COLORS: Record<
  ContractStatus,
  'neutral' | 'warning' | 'success' | 'error'
> = {
  draft: 'neutral',
  issued: 'warning',
  signed: 'success',
  voided: 'error',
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

// --- Contract list ---------------------------------------------------------
const contracts = ref<Contract[]>([]);
const total = ref(0);
const page = ref(1);
const loading = ref(false);
const statusFilter = ref('');
const search = ref('');
const statusOptions = [
  { label: 'Mọi trạng thái', value: '' },
  ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value })),
];

async function loadContracts() {
  loading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: '20',
    });
    if (statusFilter.value) params.set('status', statusFilter.value);
    if (search.value.trim()) params.set('q', search.value.trim());
    const result = await api.getPage<Contract>(
      `/api/v1/contracts?${params.toString()}`,
    );
    contracts.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    contracts.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}
watch([statusFilter, page], loadContracts);

// --- Templates (staff) ------------------------------------------------------
const templates = ref<ContractTemplate[]>([]);
const templateOptions = computed(() =>
  templates.value
    .filter((template) => template.isActive)
    .map((template) => ({
      label: `${template.code} — ${template.name} (${TYPE_LABELS[template.contractType]})`,
      value: template.id,
    })),
);

async function loadTemplates() {
  if (!isStaff.value) return;
  try {
    const result = await api.getPage<ContractTemplate>(
      '/api/v1/contract-templates?page=1&perPage=100',
    );
    templates.value = result.items;
  } catch {
    templates.value = [];
  }
}

const editingTemplate = ref<ContractTemplate | null>(null);
const templateForm = reactive({
  code: '',
  name: '',
  contractType: 'TRAINING_COMMITMENT' as ContractType,
  title: '',
  bodyContent:
    'Học viên {{studentName}} cam kết tham gia khoá học {{courseName}} tại {{centerName}} theo đúng quy định đào tạo của trung tâm. Mã hợp đồng: {{contractCode}}.',
  isActive: true,
});
const actionLoading = ref(false);

function resetTemplateForm() {
  editingTemplate.value = null;
  templateForm.code = '';
  templateForm.name = '';
  templateForm.contractType = 'TRAINING_COMMITMENT';
  templateForm.title = '';
  templateForm.bodyContent =
    'Học viên {{studentName}} cam kết tham gia khoá học {{courseName}} tại {{centerName}} theo đúng quy định đào tạo của trung tâm. Mã hợp đồng: {{contractCode}}.';
  templateForm.isActive = true;
}

function startEditTemplate(template: ContractTemplate) {
  editingTemplate.value = template;
  templateForm.code = template.code;
  templateForm.name = template.name;
  templateForm.contractType = template.contractType;
  templateForm.title = template.title;
  templateForm.bodyContent = template.bodyContent;
  templateForm.isActive = template.isActive;
}

async function saveTemplate() {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: ContractTemplateRequest = {
      code: editingTemplate.value ? null : templateForm.code.trim().toUpperCase(),
      name: templateForm.name.trim(),
      contractType: templateForm.contractType,
      title: templateForm.title.trim(),
      bodyContent: templateForm.bodyContent.trim(),
      isActive: templateForm.isActive,
    };
    if (editingTemplate.value) {
      await api.put<ContractTemplate>(
        `/api/v1/contract-templates/${editingTemplate.value.id}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật mẫu hợp đồng.', color: 'success' });
    } else {
      await api.post<ContractTemplate>('/api/v1/contract-templates', body);
      toast.add({ title: 'Đã tạo mẫu hợp đồng.', color: 'success' });
    }
    resetTemplateForm();
    await loadTemplates();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function deleteTemplate(template: ContractTemplate) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/contract-templates/${template.id}`);
    toast.add({ title: `Đã xoá mẫu ${template.code}.`, color: 'success' });
    if (editingTemplate.value?.id === template.id) resetTemplateForm();
    await loadTemplates();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Create draft contract (staff) -----------------------------------------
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
const createForm = reactive({
  templateId: '',
  classId: '',
  studentId: '',
});

async function loadClasses() {
  if (!isStaff.value) return;
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
  } catch {
    classes.value = [];
  }
}

async function loadClassStudents() {
  classStudents.value = [];
  createForm.studentId = '';
  if (!createForm.classId) return;
  try {
    const result = await api.get<ClassStudentsResponse>(
      `/api/v1/classes/${createForm.classId}/students?page=1&perPage=100`,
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
watch(() => createForm.classId, loadClassStudents);

async function createContract() {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: CreateContractRequest = {
      templateId: createForm.templateId,
      studentId: createForm.studentId,
      classId: createForm.classId || null,
    };
    const created = await api.post<Contract>('/api/v1/contracts', body);
    toast.add({
      title: `Đã tạo hợp đồng nháp ${created.contractCode} cho ${created.studentName}.`,
      color: 'success',
    });
    createForm.studentId = '';
    page.value = 1;
    await loadContracts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Contract actions --------------------------------------------------------
const expandedId = ref('');
const signTarget = ref<Contract | null>(null);
const signForm = reactive({ acceptedTerms: false, signerName: '' });
const voidTarget = ref<Contract | null>(null);
const voidReason = ref('');

async function issueContract(contract: Contract) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    const issued = await api.post<Contract>(
      `/api/v1/contracts/${contract.id}/issue`,
    );
    toast.add({
      title: `Đã phát hành hợp đồng ${issued.contractCode}; nội dung đã đóng băng kèm mã băm SHA-256.`,
      color: 'success',
    });
    await loadContracts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function signContract() {
  if (!signTarget.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    const signed = await api.post<Contract>(
      `/api/v1/contracts/${signTarget.value.id}/sign`,
      {
        acceptedTerms: signForm.acceptedTerms,
        signerName: signForm.signerName.trim(),
      },
    );
    toast.add({
      title: `Đã ký hợp đồng ${signed.contractCode}.`,
      color: 'success',
    });
    signTarget.value = null;
    signForm.acceptedTerms = false;
    signForm.signerName = '';
    await loadContracts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function voidContract() {
  if (!voidTarget.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    const voided = await api.post<Contract>(
      `/api/v1/contracts/${voidTarget.value.id}/void`,
      { reason: voidReason.value.trim() },
    );
    toast.add({
      title: `Đã huỷ hợp đồng ${voided.contractCode}.`,
      color: 'success',
    });
    voidTarget.value = null;
    voidReason.value = '';
    await loadContracts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function deleteContract(contract: Contract) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/contracts/${contract.id}`);
    toast.add({
      title: `Đã xoá hợp đồng nháp ${contract.contractCode}.`,
      color: 'success',
    });
    await loadContracts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function openPrintable(contract: Contract) {
  try {
    const printable = await api.get<PrintableContract>(
      `/api/v1/contracts/${contract.id}/print`,
    );
    if (printable.contentSha256 && !printable.hashVerified) {
      toast.add({
        title:
          'Cảnh báo: nội dung hợp đồng không còn khớp mã băm SHA-256 đã lưu. Liên hệ trung tâm để kiểm tra.',
        color: 'error',
      });
    }
    const blob = new Blob([printable.htmlContent], { type: 'text/html' });
    const url = URL.createObjectURL(blob);
    window.open(url, '_blank');
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  } catch (error) {
    notifyError(error);
  }
}

onMounted(() => {
  loadContracts();
  loadTemplates();
  loadClasses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Hợp đồng đào tạo</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Hợp đồng cam kết đào tạo điện tử theo mẫu của trung tâm. Khi phát hành,
        nội dung được đóng băng kèm mã băm SHA-256 chống chỉnh sửa; học viên
        hoặc phụ huynh đã liên kết ký xác nhận ngay trong ứng dụng (nhân viên
        không ký thay). Bản in là HTML để in hoặc lưu PDF từ trình duyệt; PDF
        nhị phân có dấu mộc điện tử và ký OTP/chữ ký số CA sẽ bổ sung khi chốt
        nhà cung cấp.
      </p>
    </div>

    <UCard v-if="isStaff">
      <template #header>
        <h2 class="font-semibold">
          {{ editingTemplate ? `Sửa mẫu ${editingTemplate.code}` : 'Tạo mẫu hợp đồng' }}
        </h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField label="Mã mẫu" required>
          <UInput
            v-model="templateForm.code"
            class="w-full uppercase"
            maxlength="50"
            placeholder="Ví dụ: CAM-KET-2026"
            :disabled="!!editingTemplate"
          />
        </UFormField>
        <UFormField label="Tên mẫu" required>
          <UInput
            v-model="templateForm.name"
            class="w-full"
            maxlength="160"
            placeholder="Ví dụ: Cam kết đào tạo khoá dài hạn"
          />
        </UFormField>
        <UFormField label="Loại hợp đồng" required>
          <USelect
            v-model="templateForm.contractType"
            :items="
              Object.entries(TYPE_LABELS).map(([value, label]) => ({ label, value }))
            "
            class="w-full"
          />
        </UFormField>
        <UFormField label="Tiêu đề hợp đồng" required>
          <UInput
            v-model="templateForm.title"
            class="w-full"
            maxlength="200"
            placeholder="Ví dụ: Hợp đồng cam kết đào tạo"
          />
        </UFormField>
      </div>
      <UFormField
        label="Nội dung điều khoản (dùng {{studentName}}, {{courseName}}, {{className}}, {{centerName}}, {{contractCode}})"
        required
        class="mt-4"
      >
        <UTextarea
          v-model="templateForm.bodyContent"
          class="w-full"
          :rows="8"
          maxlength="50000"
        />
      </UFormField>
      <div class="mt-4 flex flex-wrap items-center gap-3">
        <USwitch v-model="templateForm.isActive" label="Đang bật (tạo hợp đồng được)" />
        <UButton
          icon="i-lucide-save"
          :loading="actionLoading"
          :disabled="
            !templateForm.name.trim() ||
            !templateForm.title.trim() ||
            templateForm.bodyContent.trim().length < 20 ||
            (!editingTemplate && !templateForm.code.trim())
          "
          @click="saveTemplate"
        >
          {{ editingTemplate ? 'Lưu mẫu' : 'Tạo mẫu' }}
        </UButton>
        <UButton v-if="editingTemplate" variant="soft" @click="resetTemplateForm">
          Huỷ sửa
        </UButton>
      </div>
      <ul
        v-if="templates.length > 0"
        class="mt-6 divide-y divide-neutral-200 dark:divide-neutral-800"
      >
        <li
          v-for="template in templates"
          :key="template.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              {{ template.name }}
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                · {{ TYPE_LABELS[template.contractType] }}
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              <span class="font-mono">{{ template.code }}</span>
              · {{ template.title }}
            </p>
          </div>
          <UBadge :color="template.isActive ? 'success' : 'neutral'" variant="soft">
            {{ template.isActive ? 'Đang bật' : 'Đã tắt' }}
          </UBadge>
          <UButton
            v-if="isManager"
            size="sm"
            variant="soft"
            icon="i-lucide-pencil"
            @click="startEditTemplate(template)"
          >
            Sửa
          </UButton>
          <UButton
            v-if="isManager"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-trash-2"
            @click="deleteTemplate(template)"
          >
            Xoá
          </UButton>
        </li>
      </ul>
    </UCard>

    <UCard v-if="isStaff">
      <template #header>
        <h2 class="font-semibold">Tạo hợp đồng cho học viên</h2>
      </template>
      <div class="grid gap-4 md:grid-cols-3">
        <UFormField label="Mẫu hợp đồng" required>
          <USelect
            v-model="createForm.templateId"
            :items="templateOptions"
            placeholder="Chọn mẫu đang bật"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Lớp học" required>
          <USelect
            v-model="createForm.classId"
            :items="classOptions"
            placeholder="Chọn lớp để lấy danh sách học viên"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Học viên" required>
          <USelect
            v-model="createForm.studentId"
            :items="classStudents"
            placeholder="Chọn học viên trong lớp"
            class="w-full"
          />
        </UFormField>
      </div>
      <p class="mt-3 text-sm text-neutral-500 dark:text-neutral-400">
        Hợp đồng tạo ở trạng thái bản nháp gắn với lớp đã chọn (khoá học suy ra
        từ lớp). Bấm “Phát hành” ở danh sách bên dưới để đóng băng nội dung và
        mở cho học viên/phụ huynh ký.
      </p>
      <template #footer>
        <UButton
          icon="i-lucide-file-plus-2"
          :loading="actionLoading"
          :disabled="!createForm.templateId || !createForm.studentId"
          @click="createContract"
        >
          Tạo hợp đồng nháp
        </UButton>
      </template>
    </UCard>

    <UCard>
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="flex-1 font-semibold">Danh sách hợp đồng ({{ total }})</h2>
          <USelect v-model="statusFilter" :items="statusOptions" class="w-44" />
          <UInput
            v-model="search"
            icon="i-lucide-search"
            placeholder="Tìm mã, tiêu đề, học viên"
            class="w-64"
            @keyup.enter="page = 1; loadContracts()"
          />
        </div>
      </template>
      <div
        v-if="contracts.length === 0"
        class="py-8 text-center text-sm text-neutral-500"
      >
        {{ loading ? 'Đang tải hợp đồng…' : 'Chưa có hợp đồng nào trong phạm vi của bạn.' }}
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li v-for="contract in contracts" :key="contract.id" class="py-3">
          <div class="flex flex-wrap items-center gap-3">
            <div class="min-w-0 flex-1">
              <p class="truncate font-medium">
                {{ contract.title }} · {{ contract.studentName }}
              </p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                <span class="font-mono">{{ contract.contractCode }}</span>
                · {{ TYPE_LABELS[contract.contractType] }}
                <span v-if="contract.courseName">
                  · {{ contract.courseCode }} — {{ contract.courseName }}
                </span>
                <span v-if="contract.className">
                  · lớp {{ contract.classCode }} — {{ contract.className }}
                </span>
              </p>
              <p
                v-if="contract.status === 'signed'"
                class="text-sm text-neutral-500 dark:text-neutral-400"
              >
                Đã ký bởi {{ contract.signerName }} ({{ contract.signerRole }})
                lúc {{ formatDateTime(contract.signedAt) }}
              </p>
              <p
                v-if="contract.status === 'voided'"
                class="text-sm text-neutral-500 dark:text-neutral-400"
              >
                Huỷ lúc {{ formatDateTime(contract.voidedAt) }} · lý do:
                {{ contract.voidReason }}
              </p>
            </div>
            <UBadge :color="STATUS_COLORS[contract.status]" variant="soft">
              {{ STATUS_LABELS[contract.status] }}
            </UBadge>
            <UButton
              size="sm"
              variant="ghost"
              icon="i-lucide-eye"
              @click="expandedId = expandedId === contract.id ? '' : contract.id"
            >
              Nội dung
            </UButton>
            <UButton
              size="sm"
              variant="soft"
              icon="i-lucide-printer"
              @click="openPrintable(contract)"
            >
              Bản in
            </UButton>
            <UButton
              v-if="isManager && contract.status === 'draft'"
              size="sm"
              icon="i-lucide-send"
              :loading="actionLoading"
              @click="issueContract(contract)"
            >
              Phát hành
            </UButton>
            <UButton
              v-if="canSign && contract.status === 'issued'"
              size="sm"
              icon="i-lucide-file-signature"
              @click="signTarget = contract; expandedId = contract.id"
            >
              Ký hợp đồng
            </UButton>
            <UButton
              v-if="isManager && ['draft', 'issued'].includes(contract.status)"
              size="sm"
              color="error"
              variant="soft"
              icon="i-lucide-ban"
              @click="voidTarget = contract"
            >
              Huỷ
            </UButton>
            <UButton
              v-if="isManager && contract.status === 'draft'"
              size="sm"
              color="error"
              variant="ghost"
              icon="i-lucide-trash-2"
              @click="deleteContract(contract)"
            >
              Xoá nháp
            </UButton>
          </div>
          <div
            v-if="expandedId === contract.id"
            class="mt-3 rounded-lg bg-neutral-50 p-4 dark:bg-neutral-900"
          >
            <p
              v-if="contract.contentSnapshot"
              class="whitespace-pre-wrap text-sm leading-6"
            >
              {{ contract.contentSnapshot }}
            </p>
            <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
              Hợp đồng đang là bản nháp; nội dung sẽ được đóng băng khi phát
              hành từ mẫu {{ contract.templateCode }}.
            </p>
            <p
              v-if="contract.contentSha256"
              class="mt-3 break-all font-mono text-xs text-neutral-500 dark:text-neutral-400"
            >
              SHA-256: {{ contract.contentSha256 }}
            </p>
          </div>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="page" :total="total" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="signTarget">
      <template #header>
        <h2 class="font-semibold">Ký hợp đồng {{ signTarget.contractCode }}</h2>
      </template>
      <p class="mb-3 text-sm text-neutral-500 dark:text-neutral-400">
        Đọc kỹ nội dung hợp đồng ở trên trước khi ký. Ký xác nhận điện tử trong
        ứng dụng sẽ ghi lại họ tên bạn nhập, thời điểm ký, địa chỉ IP và trình
        duyệt; hợp đồng chỉ ký được một lần và nội dung đã đóng băng kèm mã băm
        SHA-256.
      </p>
      <UFormField label="Họ tên đầy đủ của người ký" required>
        <UInput
          v-model="signForm.signerName"
          class="w-full"
          maxlength="160"
          placeholder="Nhập họ tên đầy đủ để ký"
        />
      </UFormField>
      <UCheckbox
        v-model="signForm.acceptedTerms"
        class="mt-4"
        label="Tôi đã đọc và đồng ý với toàn bộ điều khoản của hợp đồng này."
      />
      <template #footer>
        <div class="flex gap-3">
          <UButton
            icon="i-lucide-file-signature"
            :loading="actionLoading"
            :disabled="!signForm.acceptedTerms || signForm.signerName.trim().length < 2"
            @click="signContract"
          >
            Xác nhận ký
          </UButton>
          <UButton variant="soft" @click="signTarget = null">Để sau</UButton>
        </div>
      </template>
    </UCard>

    <UCard v-if="voidTarget">
      <template #header>
        <h2 class="font-semibold">Huỷ hợp đồng {{ voidTarget.contractCode }}</h2>
      </template>
      <p class="mb-3 text-sm text-neutral-500 dark:text-neutral-400">
        Hợp đồng của {{ voidTarget.studentName }} sẽ chuyển sang trạng thái đã
        huỷ; bản ghi và nội dung đã đóng băng vẫn được giữ để kiểm toán. Hợp
        đồng đã ký không huỷ được ở bước này.
      </p>
      <UFormField label="Lý do huỷ" required>
        <UTextarea v-model="voidReason" class="w-full" :rows="3" maxlength="1000" />
      </UFormField>
      <template #footer>
        <div class="flex gap-3">
          <UButton
            color="error"
            icon="i-lucide-ban"
            :loading="actionLoading"
            :disabled="!voidReason.trim()"
            @click="voidContract"
          >
            Xác nhận huỷ
          </UButton>
          <UButton variant="soft" @click="voidTarget = null; voidReason = ''">
            Không huỷ
          </UButton>
        </div>
      </template>
    </UCard>
  </div>
</template>
