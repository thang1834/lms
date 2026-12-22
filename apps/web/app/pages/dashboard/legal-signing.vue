<script setup lang="ts">
import type {
  LegalDocument,
  LegalSigner,
  LegalSigningSummary,
} from '@lms/api-client';

// Legal document signing registry (feature
// 78): per-center legal documents with signing
// parties in sequential order, a
// draft/pending/signed/rejected/expired/
// cancelled lifecycle, signing deadlines and
// file references with SHA-256 hashes. No
// external signature provider is called, no
// notification is sent and no legal validity
// is asserted; staff record each outcome. The
// backend stays the gate (permissions,
// lifecycle, order).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const KIND_LABELS: Record<string, string> = {
  contract_addendum: 'Phụ lục hợp đồng',
  consent_form: 'Phiếu đồng ý',
  commitment: 'Cam kết',
  minutes: 'Biên bản',
  decision: 'Quyết định',
  authorization: 'Uỷ quyền',
  other: 'Khác',
};
const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  pending_signature: 'Chờ ký',
  signed: 'Đã ký đủ',
  rejected: 'Bị từ chối',
  expired: 'Hết hạn ký',
  cancelled: 'Đã huỷ',
};
const ROLE_LABELS: Record<string, string> = {
  center_representative: 'Đại diện trung tâm',
  student: 'Học viên',
  parent: 'Phụ huynh',
  teacher: 'Giáo viên',
  partner: 'Đối tác',
  witness: 'Người làm chứng',
  other: 'Khác',
};
const SIGNER_STATUS_LABELS: Record<string, string> = {
  pending: 'Chờ ký',
  signed: 'Đã ký',
  rejected: 'Đã từ chối',
  expired: 'Hết hạn',
  cancelled: 'Đã huỷ',
};

const summary = ref<LegalSigningSummary | null>(null);
const busy = ref<string | null>(null);

function useTable<T>() {
  return {
    items: ref<T[]>([]),
    total: ref(0),
    page: ref(1),
    perPage: ref(20),
    loading: ref(true),
    error: ref<string | null>(null),
    status: ref('all'),
  };
}

const documents = useTable<LegalDocument>();
const documentSigners = useTable<LegalSigner>();
const signers = useTable<LegalSigner>();

const documentCode = ref('');
const documentTitle = ref('');
const documentDescription = ref('');
const documentKind = ref('contract_addendum');
const documentFileReference = ref('');
const documentFileHash = ref('');
const documentDeadline = ref('');
const editingDocumentId = ref<string | null>(null);

const selectedDocumentId = ref('');
const signerName = ref('');
const signerRole = ref('parent');
const signerEmail = ref('');
const signerOrder = ref('1');
const editingSignerId = ref<string | null>(null);

const signatureReference = ref('');
const rejectionReason = ref('');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function formatDate(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(`${value}T00:00:00`);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleDateString('vi-VN');
}

function shortHash(value?: string | null): string {
  if (!value) return 'chưa đăng ký tệp';
  return `SHA-256 ${value.slice(0, 12)}…`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<LegalSigningSummary>(
      '/api/v1/legal-signing/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadTable<T>(
  table: ReturnType<typeof useTable<T>>,
  path: string,
  extra?: Record<string, string>,
) {
  table.loading.value = true;
  table.error.value = null;
  const params = new URLSearchParams({
    page: String(table.page.value),
    perPage: String(table.perPage.value),
    ...extra,
  });
  try {
    const result = await api.getPage<T>(`${path}?${params}`);
    table.items.value = result.items;
    table.total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    table.error.value = errorMessage(error);
  } finally {
    table.loading.value = false;
  }
}

const loadDocuments = () =>
  loadTable(
    documents,
    '/api/v1/legal-signing/documents',
    documents.status.value === 'all'
      ? undefined
      : { status: documents.status.value },
  );

async function loadDocumentSigners() {
  if (!selectedDocumentId.value) {
    documentSigners.items.value = [];
    documentSigners.total.value = 0;
    documentSigners.loading.value = false;
    documentSigners.error.value = null;
    return;
  }
  await loadTable(
    documentSigners,
    `/api/v1/legal-signing/documents/${selectedDocumentId.value}/signers`,
  );
}

const loadSigners = () =>
  loadTable(
    signers,
    '/api/v1/legal-signing/signers',
    signers.status.value === 'all'
      ? undefined
      : { status: signers.status.value },
  );

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadDocuments(),
    loadDocumentSigners(),
    loadSigners(),
  ]);
  if (!selectedDocumentId.value && documents.items.value.length) {
    selectedDocumentId.value = documents.items.value[0]?.id ?? '';
    await loadDocumentSigners();
  }
}

async function run(key: string, action: () => Promise<void>, done: string) {
  busy.value = key;
  try {
    await action();
    toast.add({ title: done, color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function resetDocumentForm() {
  editingDocumentId.value = null;
  documentCode.value = '';
  documentTitle.value = '';
  documentDescription.value = '';
  documentKind.value = 'contract_addendum';
  documentFileReference.value = '';
  documentFileHash.value = '';
  documentDeadline.value = '';
}

function editDocument(document: LegalDocument) {
  editingDocumentId.value = document.id;
  documentCode.value = document.code;
  documentTitle.value = document.title;
  documentDescription.value = document.description ?? '';
  documentKind.value = document.documentKind;
  documentFileReference.value = document.fileReference ?? '';
  documentFileHash.value = document.fileHashSha256 ?? '';
  documentDeadline.value = document.signingDeadline ?? '';
}

const saveDocument = () =>
  run(
    'save-document',
    async () => {
      const body = {
        code: documentCode.value.trim(),
        title: documentTitle.value.trim(),
        description: documentDescription.value.trim() || undefined,
        documentKind: documentKind.value,
        fileReference: documentFileReference.value.trim() || undefined,
        fileHashSha256: documentFileHash.value.trim() || undefined,
        signingDeadline: documentDeadline.value.trim() || undefined,
      };
      if (editingDocumentId.value) {
        await api.put<LegalDocument>(
          `/api/v1/legal-signing/documents/${editingDocumentId.value}`,
          body,
        );
      } else {
        const created = await api.post<LegalDocument>(
          '/api/v1/legal-signing/documents',
          body,
        );
        selectedDocumentId.value = created.id;
      }
      resetDocumentForm();
    },
    'Đã lưu hồ sơ pháp lý.',
  );

const documentAction = (document: LegalDocument, action: string) =>
  run(
    `${action}-document-${document.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<LegalDocument>(
          `/api/v1/legal-signing/documents/${document.id}`,
        );
      } else {
        await api.post<LegalDocument>(
          `/api/v1/legal-signing/documents/${document.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật hồ sơ pháp lý.',
  );

function resetSignerForm() {
  editingSignerId.value = null;
  signerName.value = '';
  signerRole.value = 'parent';
  signerEmail.value = '';
  signerOrder.value = '1';
}

function editSigner(signer: LegalSigner) {
  editingSignerId.value = signer.id;
  signerName.value = signer.signerName;
  signerRole.value = signer.signerRole;
  signerEmail.value = signer.signerEmail ?? '';
  signerOrder.value = String(signer.signingOrder);
}

const saveSigner = () =>
  run(
    'save-signer',
    async () => {
      const body = {
        signerName: signerName.value.trim(),
        signerRole: signerRole.value,
        signerEmail: signerEmail.value.trim() || undefined,
        signingOrder: Number(signerOrder.value),
      };
      if (editingSignerId.value) {
        await api.put<LegalSigner>(
          `/api/v1/legal-signing/signers/${editingSignerId.value}`,
          body,
        );
      } else {
        await api.post<LegalSigner>(
          `/api/v1/legal-signing/documents/${selectedDocumentId.value}/signers`,
          body,
        );
      }
      resetSignerForm();
    },
    'Đã lưu bên ký.',
  );

const deleteSigner = (signer: LegalSigner) =>
  run(
    `delete-signer-${signer.id}`,
    async () => {
      await api.delete<LegalSigner>(
        `/api/v1/legal-signing/signers/${signer.id}`,
      );
    },
    'Đã xoá bên ký.',
  );

const signSigner = (signer: LegalSigner) =>
  run(
    `sign-signer-${signer.id}`,
    async () => {
      await api.post<LegalSigner>(
        `/api/v1/legal-signing/signers/${signer.id}/sign`,
        {
          signatureReference: signatureReference.value.trim() || undefined,
        },
      );
      signatureReference.value = '';
    },
    'Đã ghi nhận bên ký đã ký.',
  );

const rejectSigner = (signer: LegalSigner) =>
  run(
    `reject-signer-${signer.id}`,
    async () => {
      await api.post<LegalSigner>(
        `/api/v1/legal-signing/signers/${signer.id}/reject`,
        { rejectionReason: rejectionReason.value.trim() },
      );
      rejectionReason.value = '';
    },
    'Đã ghi nhận bên ký từ chối; hồ sơ đã đóng.',
  );

watch([documents.page, documents.perPage, documents.status], loadDocuments);
watch(
  [documentSigners.page, documentSigners.perPage, selectedDocumentId],
  loadDocumentSigners,
);
watch([signers.page, signers.perPage, signers.status], loadSigners);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Ký số · Hồ sơ pháp lý</h1>
      <p class="text-sm text-muted">
        Sổ hồ sơ pháp lý theo trung tâm: loại hồ sơ, các bên ký theo thứ tự,
        vòng đời chờ ký/đã ký/từ chối/hết hạn/huỷ, hạn ký và tham chiếu tệp
        kèm mã băm SHA-256 (chỉ lưu tham chiếu + mã băm, không lưu tệp).
        Trang này không gọi nhà cung cấp ký số ngoài, không gửi thông báo và
        không tự khẳng định giá trị pháp lý; nhân viên ghi nhận kết quả ký.
        Hợp đồng đào tạo và chứng chỉ số vẫn ở trang riêng của chúng.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hồ sơ chờ ký / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.documentsPending }} / {{ summary.documentsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.documentsDraft }} · quá hạn
          {{ summary.documentsOverdue }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hồ sơ đã ký đủ</p>
        <p class="text-2xl font-bold">{{ summary.documentsSigned }}</p>
        <span class="block text-xs text-muted">
          Từ chối {{ summary.documentsRejected }} · hết hạn
          {{ summary.documentsExpired }} · huỷ
          {{ summary.documentsCancelled }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Bên ký đang chờ</p>
        <p class="text-2xl font-bold">{{ summary.signersPending }}</p>
        <span class="block text-xs text-muted">
          Trên tổng {{ summary.signersTotal }} bên ký
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Bên ký đã ký</p>
        <p class="text-2xl font-bold">{{ summary.signersSigned }}</p>
        <span class="block text-xs text-muted">
          Đã từ chối {{ summary.signersRejected }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Hồ sơ pháp lý</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã hồ sơ">
          <UInput
            v-model="documentCode"
            class="w-44"
            placeholder="Ví dụ: PL-2026-01"
          />
        </UFormField>
        <UFormField label="Tiêu đề">
          <UInput
            v-model="documentTitle"
            class="w-64"
            placeholder="Ví dụ: Phụ lục hợp đồng đào tạo"
          />
        </UFormField>
        <UFormField label="Loại hồ sơ">
          <USelect
            v-model="documentKind"
            :items="Object.entries(KIND_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Tham chiếu tệp">
          <UInput
            v-model="documentFileReference"
            class="w-64"
            placeholder="Ví dụ: drive://legal/pl-2026-01.pdf"
          />
        </UFormField>
        <UFormField label="Mã băm SHA-256 của tệp">
          <UInput
            v-model="documentFileHash"
            class="w-72"
            placeholder="64 ký tự hex"
          />
        </UFormField>
        <UFormField label="Hạn ký">
          <UInput v-model="documentDeadline" type="date" class="w-44" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="documentDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-file-signature"
          :loading="busy === 'save-document'"
          @click="saveDocument"
        >
          {{ editingDocumentId ? 'Lưu hồ sơ' : 'Thêm hồ sơ' }}
        </UButton>
        <UButton
          v-if="editingDocumentId"
          variant="soft"
          color="neutral"
          @click="resetDocumentForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="documents.error.value"
        color="error"
        variant="soft"
        :title="documents.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadDocuments }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái hồ sơ">
          <USelect
            v-model="documents.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="documents.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="documents.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!documents.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có hồ sơ pháp lý nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Hồ sơ</th>
              <th class="px-4 py-3">Tệp · Hạn ký · Bên ký</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="document in documents.items.value"
              :key="document.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ document.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[document.documentKind] ?? document.documentKind }}
                  · {{ document.code }}
                  <template v-if="document.createdByName">
                    · tạo bởi {{ document.createdByName }}
                  </template>
                </span>
                <span
                  v-if="document.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ document.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>{{ shortHash(document.fileHashSha256) }}</span>
                <span class="block text-xs text-muted">
                  Hạn ký {{ formatDate(document.signingDeadline) }} ·
                  {{ document.signersSigned }}/{{ document.signersTotal }}
                  bên đã ký · {{ document.signersPending }} đang chờ
                </span>
                <span
                  v-if="document.fileReference"
                  class="block text-xs text-muted"
                >
                  {{ document.fileReference }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[document.status] ?? document.status }}
                <span v-if="document.overdue" class="block text-xs text-error">
                  Đã quá hạn ký
                </span>
                <span
                  v-if="document.completedAt"
                  class="block text-xs text-muted"
                >
                  Kết thúc {{ formatDateTime(document.completedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="selectedDocumentId = document.id"
                  >
                    Bên ký
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="document.status === 'draft'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editDocument(document)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="document.status === 'draft'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `send-document-${document.id}`"
                      @click="documentAction(document, 'send')"
                    >
                      Gửi ký
                    </UButton>
                    <UButton
                      v-if="document.overdue"
                      size="xs"
                      variant="soft"
                      color="warning"
                      :loading="busy === `expire-document-${document.id}`"
                      @click="documentAction(document, 'expire')"
                    >
                      Hết hạn
                    </UButton>
                    <UButton
                      v-if="
                        document.status === 'draft' ||
                        document.status === 'pending_signature'
                      "
                      size="xs"
                      variant="soft"
                      color="neutral"
                      :loading="busy === `cancel-document-${document.id}`"
                      @click="documentAction(document, 'cancel')"
                    >
                      Huỷ
                    </UButton>
                    <UButton
                      v-if="
                        document.status === 'draft' ||
                        document.status === 'cancelled'
                      "
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-document-${document.id}`"
                      @click="documentAction(document, 'delete')"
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
      <UPagination
        v-if="documents.total.value > documents.perPage.value"
        v-model:page="documents.page.value"
        :total="documents.total.value"
        :items-per-page="documents.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Bên ký của hồ sơ</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Hồ sơ">
          <USelect
            v-model="selectedDocumentId"
            :items="documents.items.value.map((item) => ({ label: `${item.code} · ${item.title}`, value: item.id }))"
            class="w-80"
          />
        </UFormField>
        <USelect
          v-model="documentSigners.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên bên ký">
          <UInput
            v-model="signerName"
            class="w-56"
            placeholder="Ví dụ: Nguyễn Văn A"
          />
        </UFormField>
        <UFormField label="Vai trò ký">
          <USelect
            v-model="signerRole"
            :items="Object.entries(ROLE_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Email bên ký">
          <UInput
            v-model="signerEmail"
            class="w-56"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Thứ tự ký">
          <UInput v-model="signerOrder" class="w-28" placeholder="1" />
        </UFormField>
        <UButton
          icon="i-lucide-pen-line"
          :loading="busy === 'save-signer'"
          :disabled="!selectedDocumentId"
          @click="saveSigner"
        >
          {{ editingSignerId ? 'Lưu bên ký' : 'Thêm bên ký' }}
        </UButton>
        <UButton
          v-if="editingSignerId"
          variant="soft"
          color="neutral"
          @click="resetSignerForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tham chiếu chữ ký (khi ghi đã ký)">
          <UInput
            v-model="signatureReference"
            class="w-72"
            placeholder="Tuỳ chọn, ví dụ: sig://pl-2026-01/1"
          />
        </UFormField>
        <UFormField label="Lý do từ chối (khi ghi từ chối)">
          <UInput
            v-model="rejectionReason"
            class="w-72"
            placeholder="Bắt buộc khi từ chối"
          />
        </UFormField>
      </div>
      <UAlert
        v-if="documentSigners.error.value"
        color="error"
        variant="soft"
        :title="documentSigners.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadDocumentSigners }]"
      />
      <div v-if="documentSigners.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!documentSigners.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Hồ sơ này chưa có bên ký nào. Thêm bên ký khi hồ sơ còn nháp, rồi gửi
        ký.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Bên ký</th>
              <th class="px-4 py-3">Kết quả</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="signer in documentSigners.items.value"
              :key="signer.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ signer.signingOrder }}. {{ signer.signerName }}
                <span class="block text-xs font-normal text-muted">
                  {{ ROLE_LABELS[signer.signerRole] ?? signer.signerRole }}
                  <template v-if="signer.signerEmail">
                    · {{ signer.signerEmail }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                <span v-if="signer.signedAt">
                  Ký lúc {{ formatDateTime(signer.signedAt) }}
                </span>
                <span v-else-if="signer.rejectionReason">
                  {{ signer.rejectionReason }}
                </span>
                <span v-else>—</span>
                <span
                  v-if="signer.signatureReference"
                  class="block text-xs text-muted"
                >
                  {{ signer.signatureReference }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  SIGNER_STATUS_LABELS[signer.status] ?? signer.status
                }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <template v-if="signer.documentStatus === 'draft'">
                    <UButton
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editSigner(signer)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-signer-${signer.id}`"
                      @click="deleteSigner(signer)"
                    >
                      Xoá
                    </UButton>
                  </template>
                  <template
                    v-if="
                      signer.documentStatus === 'pending_signature' &&
                      signer.status === 'pending'
                    "
                  >
                    <UButton
                      size="xs"
                      variant="soft"
                      :loading="busy === `sign-signer-${signer.id}`"
                      @click="signSigner(signer)"
                    >
                      Ghi đã ký
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `reject-signer-${signer.id}`"
                      @click="rejectSigner(signer)"
                    >
                      Ghi từ chối
                    </UButton>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="documentSigners.total.value > documentSigners.perPage.value"
        v-model:page="documentSigners.page.value"
        :total="documentSigners.total.value"
        :items-per-page="documentSigners.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Mọi bên ký</h2>
      <UAlert
        v-if="signers.error.value"
        color="error"
        variant="soft"
        :title="signers.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadSigners }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái bên ký">
          <USelect
            v-model="signers.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(SIGNER_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="signers.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="signers.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!signers.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có bên ký nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Hồ sơ · Bên ký</th>
              <th class="px-4 py-3">Kết quả</th>
              <th class="px-4 py-3">Trạng thái</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="signer in signers.items.value" :key="signer.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ signer.documentTitle ?? signer.documentCode ?? 'Hồ sơ' }}
                <span class="block text-xs font-normal text-muted">
                  {{ signer.signingOrder }}. {{ signer.signerName }} ·
                  {{ ROLE_LABELS[signer.signerRole] ?? signer.signerRole }}
                  <template v-if="signer.documentCode">
                    · {{ signer.documentCode }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                <span v-if="signer.signedAt">
                  Ký lúc {{ formatDateTime(signer.signedAt) }}
                </span>
                <span v-else-if="signer.rejectionReason">
                  {{ signer.rejectionReason }}
                </span>
                <span v-else>—</span>
              </td>
              <td class="px-4 py-3">
                {{
                  SIGNER_STATUS_LABELS[signer.status] ?? signer.status
                }}
                <span class="block text-xs text-muted">
                  Hồ sơ:
                  {{
                    signer.documentStatus
                      ? (STATUS_LABELS[signer.documentStatus] ??
                        signer.documentStatus)
                      : '—'
                  }}
                </span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="signers.total.value > signers.perPage.value"
        v-model:page="signers.page.value"
        :total="signers.total.value"
        :items-per-page="signers.perPage.value"
      />
    </section>
  </div>
</template>
