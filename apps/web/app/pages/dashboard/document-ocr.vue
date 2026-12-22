<script setup lang="ts">
import type {
  DocumentOcrSummary,
  OcrDocument,
  OcrField,
  OcrRun,
} from '@lms/api-client';

// Document OCR registry (feature 75):
// per-center scanned identity and credential
// documents with OCR runs (queued/processing/
// completed/failed/reviewed) and extracted
// fields awaiting staff review (approved/
// corrected/rejected). No OCR engine runs, no
// file is stored and no data leaves the center:
// the engine is a manually stated label and
// staff record each field and decision.
// Sensitive values are masked in lists; the
// full value is behind a manager-only read.
// The backend stays the gate (permissions,
// lifecycles, masking).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const KIND_LABELS: Record<string, string> = {
  identity_card: 'Căn cước công dân',
  passport: 'Hộ chiếu',
  birth_certificate: 'Giấy khai sinh',
  diploma: 'Bằng cấp',
  certificate: 'Chứng chỉ',
  transcript: 'Bảng điểm',
  other: 'Khác',
};
const DOCUMENT_STATUS_LABELS: Record<string, string> = {
  registered: 'Đã đăng ký',
  archived: 'Đã lưu trữ',
};
const RUN_STATUS_LABELS: Record<string, string> = {
  queued: 'Chờ xử lý',
  processing: 'Đang xử lý',
  completed: 'Hoàn thành, chờ duyệt',
  failed: 'Thất bại',
  reviewed: 'Đã duyệt xong',
};
const FIELD_STATUS_LABELS: Record<string, string> = {
  pending: 'Chờ duyệt',
  approved: 'Đã duyệt',
  corrected: 'Đã sửa',
  rejected: 'Đã từ chối',
};

const summary = ref<DocumentOcrSummary | null>(null);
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

const documents = useTable<OcrDocument>();
const documentRuns = useTable<OcrRun>();
const runFields = useTable<OcrField>();

const documentCode = ref('');
const documentTitle = ref('');
const documentDescription = ref('');
const documentKind = ref('identity_card');
const documentFileReference = ref('');
const documentFileHash = ref('');
const editingDocumentId = ref<string | null>(null);

const selectedDocumentId = ref('');
const engineLabel = ref('manual');
const failureReason = ref('');

const selectedRunId = ref('');
const fieldName = ref('');
const fieldValue = ref('');
const fieldConfidence = ref('');
const fieldSensitive = ref(false);
const editingFieldId = ref<string | null>(null);
const correctedValue = ref('');
const reviewNote = ref('');
const revealedValues = ref<Record<string, string>>({});

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function shortHash(value?: string | null): string {
  if (!value) return 'chưa đăng ký tệp';
  return `SHA-256 ${value.slice(0, 12)}…`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<DocumentOcrSummary>(
      '/api/v1/document-ocr/summary',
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
    '/api/v1/document-ocr/documents',
    documents.status.value === 'all'
      ? undefined
      : { status: documents.status.value },
  );

async function loadDocumentRuns() {
  if (!selectedDocumentId.value) {
    documentRuns.items.value = [];
    documentRuns.total.value = 0;
    documentRuns.loading.value = false;
    documentRuns.error.value = null;
    return;
  }
  await loadTable(
    documentRuns,
    `/api/v1/document-ocr/documents/${selectedDocumentId.value}/runs`,
  );
}

async function loadRunFields() {
  if (!selectedRunId.value) {
    runFields.items.value = [];
    runFields.total.value = 0;
    runFields.loading.value = false;
    runFields.error.value = null;
    return;
  }
  await loadTable(
    runFields,
    `/api/v1/document-ocr/runs/${selectedRunId.value}/fields`,
    runFields.status.value === 'all'
      ? undefined
      : { status: runFields.status.value },
  );
}

async function reloadAll() {
  await Promise.all([loadSummary(), loadDocuments()]);
  if (!selectedDocumentId.value && documents.items.value.length) {
    selectedDocumentId.value = documents.items.value[0]?.id ?? '';
  }
  await loadDocumentRuns();
  if (
    !documentRuns.items.value.some((run) => run.id === selectedRunId.value)
  ) {
    selectedRunId.value = documentRuns.items.value[0]?.id ?? '';
  }
  await loadRunFields();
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
  documentKind.value = 'identity_card';
  documentFileReference.value = '';
  documentFileHash.value = '';
}

function editDocument(document: OcrDocument) {
  editingDocumentId.value = document.id;
  documentCode.value = document.code;
  documentTitle.value = document.title;
  documentDescription.value = document.description ?? '';
  documentKind.value = document.documentKind;
  documentFileReference.value = document.fileReference;
  documentFileHash.value = document.fileHashSha256;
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
        fileReference: documentFileReference.value.trim(),
        fileHashSha256: documentFileHash.value.trim(),
      };
      if (editingDocumentId.value) {
        await api.put<OcrDocument>(
          `/api/v1/document-ocr/documents/${editingDocumentId.value}`,
          body,
        );
      } else {
        const created = await api.post<OcrDocument>(
          '/api/v1/document-ocr/documents',
          body,
        );
        selectedDocumentId.value = created.id;
        selectedRunId.value = '';
      }
      resetDocumentForm();
    },
    'Đã lưu giấy tờ.',
  );

const documentAction = (document: OcrDocument, action: string) =>
  run(
    `${action}-document-${document.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<OcrDocument>(
          `/api/v1/document-ocr/documents/${document.id}`,
        );
        if (selectedDocumentId.value === document.id) {
          selectedDocumentId.value = '';
          selectedRunId.value = '';
        }
      } else {
        await api.post<OcrDocument>(
          `/api/v1/document-ocr/documents/${document.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật giấy tờ.',
  );

const createRun = () =>
  run(
    'create-run',
    async () => {
      const created = await api.post<OcrRun>(
        `/api/v1/document-ocr/documents/${selectedDocumentId.value}/runs`,
        { engineLabel: engineLabel.value.trim() || undefined },
      );
      selectedRunId.value = created.id;
    },
    'Đã xếp lượt OCR vào hàng chờ.',
  );

const transitionRun = (ocrRun: OcrRun, toStatus: string) =>
  run(
    `transition-run-${ocrRun.id}-${toStatus}`,
    async () => {
      await api.post<OcrRun>(
        `/api/v1/document-ocr/runs/${ocrRun.id}/transition`,
        {
          toStatus,
          failureReason:
            toStatus === 'failed'
              ? failureReason.value.trim()
              : undefined,
        },
      );
      if (toStatus === 'failed') failureReason.value = '';
      selectedRunId.value = ocrRun.id;
    },
    'Đã cập nhật lượt OCR.',
  );

function resetFieldForm() {
  editingFieldId.value = null;
  fieldName.value = '';
  fieldValue.value = '';
  fieldConfidence.value = '';
  fieldSensitive.value = false;
}

function editField(field: OcrField) {
  editingFieldId.value = field.id;
  fieldName.value = field.fieldName;
  // A masked list value must never be saved back
  // as the extracted value: the manager retypes
  // it, or reveals it first.
  fieldValue.value = field.valueMasked
    ? (revealedValues.value[field.id] ?? '')
    : field.extractedValue;
  fieldConfidence.value =
    field.confidencePercent == null ? '' : String(field.confidencePercent);
  fieldSensitive.value = field.isSensitive;
}

const saveField = () =>
  run(
    'save-field',
    async () => {
      const body = {
        fieldName: fieldName.value.trim(),
        extractedValue: fieldValue.value.trim(),
        confidencePercent: fieldConfidence.value.trim()
          ? Number(fieldConfidence.value)
          : undefined,
        isSensitive: fieldSensitive.value,
      };
      if (editingFieldId.value) {
        await api.put<OcrField>(
          `/api/v1/document-ocr/fields/${editingFieldId.value}`,
          body,
        );
      } else {
        await api.post<OcrField>(
          `/api/v1/document-ocr/runs/${selectedRunId.value}/fields`,
          body,
        );
      }
      resetFieldForm();
    },
    'Đã lưu trường trích xuất.',
  );

const deleteField = (field: OcrField) =>
  run(
    `delete-field-${field.id}`,
    async () => {
      await api.delete<OcrField>(`/api/v1/document-ocr/fields/${field.id}`);
    },
    'Đã xoá trường trích xuất.',
  );

const reviewField = (field: OcrField, decision: string) =>
  run(
    `review-field-${field.id}-${decision}`,
    async () => {
      await api.post<OcrField>(
        `/api/v1/document-ocr/fields/${field.id}/review`,
        {
          decision,
          correctedValue:
            decision === 'corrected'
              ? correctedValue.value.trim()
              : undefined,
          reviewNote: reviewNote.value.trim() || undefined,
        },
      );
      if (decision === 'corrected') correctedValue.value = '';
      reviewNote.value = '';
    },
    'Đã ghi quyết định duyệt trường.',
  );

async function revealField(field: OcrField) {
  busy.value = `reveal-field-${field.id}`;
  try {
    const full = await api.get<OcrField>(
      `/api/v1/document-ocr/fields/${field.id}`,
    );
    revealedValues.value = {
      ...revealedValues.value,
      [field.id]: full.correctedValue ?? full.extractedValue,
    };
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([documents.page, documents.perPage, documents.status], loadDocuments);
watch([documentRuns.page, documentRuns.perPage, selectedDocumentId], async () => {
  await loadDocumentRuns();
  if (
    !documentRuns.items.value.some((run) => run.id === selectedRunId.value)
  ) {
    selectedRunId.value = documentRuns.items.value[0]?.id ?? '';
  }
});
watch(
  [runFields.page, runFields.perPage, runFields.status, selectedRunId],
  loadRunFields,
);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Quét OCR giấy tờ</h1>
      <p class="text-sm text-muted">
        Sổ giấy tờ quét theo trung tâm: loại giấy tờ, tham chiếu tệp kèm mã
        băm SHA-256 (chỉ lưu tham chiếu + mã băm, không lưu tệp), lượt OCR
        chờ/đang xử lý/hoàn thành/thất bại/đã duyệt xong và trường trích xuất
        chờ duyệt từng trường. Trang này không chạy engine OCR thật, không lưu
        tệp và không gửi dữ liệu ra ngoài; nhãn engine ghi tay (mặc định
        manual, not_run khi chưa chạy) và nhân viên ghi trường trích xuất cùng
        quyết định duyệt. Giá trị nhạy cảm (số giấy tờ…) được che ở danh sách;
        chỉ quản lý mới xem được giá trị đầy đủ. Thư viện tài liệu và hồ sơ
        pháp lý ký số vẫn ở trang riêng của chúng.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Giấy tờ đã đăng ký / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.documentsRegistered }} / {{ summary.documentsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đã lưu trữ {{ summary.documentsArchived }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt OCR chờ duyệt</p>
        <p class="text-2xl font-bold">{{ summary.runsCompleted }}</p>
        <span class="block text-xs text-muted">
          Chờ {{ summary.runsQueued }} · đang xử lý
          {{ summary.runsProcessing }} · thất bại {{ summary.runsFailed }} ·
          đã duyệt xong {{ summary.runsReviewed }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Trường chờ duyệt</p>
        <p class="text-2xl font-bold">{{ summary.fieldsPending }}</p>
        <span class="block text-xs text-muted">
          Trong đó nhạy cảm {{ summary.fieldsSensitivePending }} · trên tổng
          {{ summary.fieldsTotal }} trường
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Độ tin cậy trung bình</p>
        <p class="text-2xl font-bold">
          {{
            summary.averageConfidencePercent == null
              ? '—'
              : `${summary.averageConfidencePercent}%`
          }}
        </p>
        <span class="block text-xs text-muted">
          Đã duyệt {{ summary.fieldsApproved }} · đã sửa
          {{ summary.fieldsCorrected }} · đã từ chối
          {{ summary.fieldsRejected }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Giấy tờ quét</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã giấy tờ">
          <UInput
            v-model="documentCode"
            class="w-44"
            placeholder="Ví dụ: CCCD-2026-01"
          />
        </UFormField>
        <UFormField label="Tiêu đề">
          <UInput
            v-model="documentTitle"
            class="w-64"
            placeholder="Ví dụ: Căn cước công dân học viên"
          />
        </UFormField>
        <UFormField label="Loại giấy tờ">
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
            placeholder="Ví dụ: drive://ocr/cccd-2026-01.pdf"
          />
        </UFormField>
        <UFormField label="Mã băm SHA-256 của tệp">
          <UInput
            v-model="documentFileHash"
            class="w-72"
            placeholder="64 ký tự hex"
          />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="documentDescription"
            class="w-64"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-scan-text"
          :loading="busy === 'save-document'"
          @click="saveDocument"
        >
          {{ editingDocumentId ? 'Lưu giấy tờ' : 'Thêm giấy tờ' }}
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
        <UFormField label="Trạng thái giấy tờ">
          <USelect
            v-model="documents.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(DOCUMENT_STATUS_LABELS).map(([value, label]) => ({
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
        Chưa có giấy tờ nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Giấy tờ</th>
              <th class="px-4 py-3">Tệp · Lượt OCR</th>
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
                  {{ document.runsReviewed }}/{{ document.runsTotal }} lượt đã
                  duyệt xong · {{ document.runsActive }} đang chờ/xử lý ·
                  {{ document.fieldsPending }} trường chờ duyệt
                </span>
                <span class="block text-xs text-muted">
                  {{ document.fileReference }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  DOCUMENT_STATUS_LABELS[document.status] ?? document.status
                }}
                <span
                  v-if="document.archivedAt"
                  class="block text-xs text-muted"
                >
                  Lưu trữ {{ formatDateTime(document.archivedAt) }}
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
                    Lượt OCR
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="
                        document.status === 'registered' &&
                        document.runsTotal === 0
                      "
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editDocument(document)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="document.status === 'registered'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      :loading="busy === `archive-document-${document.id}`"
                      @click="documentAction(document, 'archive')"
                    >
                      Lưu trữ
                    </UButton>
                    <UButton
                      v-if="document.status === 'archived'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `restore-document-${document.id}`"
                      @click="documentAction(document, 'restore')"
                    >
                      Khôi phục
                    </UButton>
                    <UButton
                      v-if="
                        document.status === 'archived' ||
                        (document.status === 'registered' &&
                          document.runsTotal === 0)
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
      <h2 class="font-semibold">Lượt OCR của giấy tờ</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Giấy tờ">
          <USelect
            v-model="selectedDocumentId"
            :items="documents.items.value.map((item) => ({ label: `${item.code} · ${item.title}`, value: item.id }))"
            class="w-80"
          />
        </UFormField>
        <USelect
          v-model="documentRuns.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Nhãn engine (ghi tay)">
          <UInput
            v-model="engineLabel"
            class="w-52"
            placeholder="manual hoặc not_run"
          />
        </UFormField>
        <UButton
          icon="i-lucide-play"
          :loading="busy === 'create-run'"
          :disabled="!selectedDocumentId"
          @click="createRun"
        >
          Xếp lượt OCR
        </UButton>
        <UFormField label="Lý do thất bại (khi ghi thất bại)">
          <UInput
            v-model="failureReason"
            class="w-72"
            placeholder="Bắt buộc khi ghi thất bại"
          />
        </UFormField>
      </div>
      <UAlert
        v-if="documentRuns.error.value"
        color="error"
        variant="soft"
        :title="documentRuns.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadDocumentRuns }]"
      />
      <div v-if="documentRuns.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!documentRuns.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Giấy tờ này chưa có lượt OCR nào. Xếp một lượt, chuyển sang đang xử lý
        rồi hoàn thành để ghi trường trích xuất.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lượt OCR</th>
              <th class="px-4 py-3">Trường trích xuất</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="ocrRun in documentRuns.items.value"
              :key="ocrRun.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ ocrRun.engineLabel }}
                <span class="block text-xs font-normal text-muted">
                  Tạo {{ formatDateTime(ocrRun.createdAt) }}
                  <template v-if="ocrRun.startedAt">
                    · bắt đầu {{ formatDateTime(ocrRun.startedAt) }}
                  </template>
                  <template v-if="ocrRun.completedAt">
                    · hoàn thành {{ formatDateTime(ocrRun.completedAt) }}
                  </template>
                </span>
                <span
                  v-if="ocrRun.failureReason"
                  class="block text-xs font-normal text-error"
                >
                  {{ ocrRun.failureReason }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ ocrRun.fieldsPending }} chờ duyệt /
                {{ ocrRun.fieldsTotal }} trường
                <span class="block text-xs text-muted">
                  Đã duyệt {{ ocrRun.fieldsApproved }} · đã sửa
                  {{ ocrRun.fieldsCorrected }} · đã từ chối
                  {{ ocrRun.fieldsRejected }}
                  <template v-if="ocrRun.averageConfidencePercent != null">
                    · tin cậy TB {{ ocrRun.averageConfidencePercent }}%
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ RUN_STATUS_LABELS[ocrRun.status] ?? ocrRun.status }}
                <span
                  v-if="ocrRun.reviewedAt"
                  class="block text-xs text-muted"
                >
                  Đóng duyệt {{ formatDateTime(ocrRun.reviewedAt) }}
                  <template v-if="ocrRun.reviewedByName">
                    bởi {{ ocrRun.reviewedByName }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="selectedRunId = ocrRun.id"
                  >
                    Trường
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="ocrRun.status === 'queued'"
                      size="xs"
                      variant="soft"
                      :loading="
                        busy === `transition-run-${ocrRun.id}-processing`
                      "
                      @click="transitionRun(ocrRun, 'processing')"
                    >
                      Bắt đầu
                    </UButton>
                    <UButton
                      v-if="ocrRun.status === 'processing'"
                      size="xs"
                      variant="soft"
                      :loading="
                        busy === `transition-run-${ocrRun.id}-completed`
                      "
                      @click="transitionRun(ocrRun, 'completed')"
                    >
                      Hoàn thành
                    </UButton>
                    <UButton
                      v-if="
                        ocrRun.status === 'queued' ||
                        ocrRun.status === 'processing'
                      "
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `transition-run-${ocrRun.id}-failed`"
                      @click="transitionRun(ocrRun, 'failed')"
                    >
                      Ghi thất bại
                    </UButton>
                    <UButton
                      v-if="ocrRun.status === 'failed'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `transition-run-${ocrRun.id}-queued`"
                      @click="transitionRun(ocrRun, 'queued')"
                    >
                      Xếp lại
                    </UButton>
                    <UButton
                      v-if="ocrRun.status === 'completed'"
                      size="xs"
                      variant="soft"
                      :loading="
                        busy === `transition-run-${ocrRun.id}-reviewed`
                      "
                      @click="transitionRun(ocrRun, 'reviewed')"
                    >
                      Đóng duyệt
                    </UButton>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="documentRuns.total.value > documentRuns.perPage.value"
        v-model:page="documentRuns.page.value"
        :total="documentRuns.total.value"
        :items-per-page="documentRuns.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Trường trích xuất của lượt OCR</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Lượt OCR">
          <USelect
            v-model="selectedRunId"
            :items="documentRuns.items.value.map((item) => ({ label: `${item.engineLabel} · ${RUN_STATUS_LABELS[item.status] ?? item.status}`, value: item.id }))"
            class="w-80"
          />
        </UFormField>
        <UFormField label="Trạng thái trường">
          <USelect
            v-model="runFields.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(FIELD_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="runFields.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên trường">
          <UInput
            v-model="fieldName"
            class="w-52"
            placeholder="Ví dụ: document_number"
          />
        </UFormField>
        <UFormField label="Giá trị trích xuất">
          <UInput
            v-model="fieldValue"
            class="w-64"
            placeholder="Giá trị đọc từ giấy tờ"
          />
        </UFormField>
        <UFormField label="Độ tin cậy %">
          <UInput
            v-model="fieldConfidence"
            class="w-32"
            placeholder="0–100, tuỳ chọn"
          />
        </UFormField>
        <UFormField label="Nhạy cảm">
          <USwitch v-model="fieldSensitive" />
        </UFormField>
        <UButton
          icon="i-lucide-list-plus"
          :loading="busy === 'save-field'"
          :disabled="!selectedRunId"
          @click="saveField"
        >
          {{ editingFieldId ? 'Lưu trường' : 'Thêm trường' }}
        </UButton>
        <UButton
          v-if="editingFieldId"
          variant="soft"
          color="neutral"
          @click="resetFieldForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Giá trị sửa (khi duyệt sửa)">
          <UInput
            v-model="correctedValue"
            class="w-72"
            placeholder="Bắt buộc khi bấm Sửa & duyệt"
          />
        </UFormField>
        <UFormField label="Ghi chú duyệt">
          <UInput
            v-model="reviewNote"
            class="w-72"
            placeholder="Tuỳ chọn"
          />
        </UFormField>
      </div>
      <UAlert
        v-if="runFields.error.value"
        color="error"
        variant="soft"
        :title="runFields.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRunFields }]"
      />
      <div v-if="runFields.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!runFields.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Lượt OCR này chưa có trường trích xuất nào khớp bộ lọc. Trường chỉ ghi
        khi lượt đã hoàn thành.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Trường</th>
              <th class="px-4 py-3">Giá trị · Tin cậy</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="field in runFields.items.value"
              :key="field.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ field.fieldName }}
                <span class="block text-xs font-normal text-muted">
                  <template v-if="field.isSensitive">Nhạy cảm · </template>
                  {{ field.documentCode ?? 'Giấy tờ' }} ·
                  {{ field.engineLabel ?? 'manual' }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>
                  {{
                    revealedValues[field.id] ??
                    field.correctedValue ??
                    field.extractedValue
                  }}
                </span>
                <span class="block text-xs text-muted">
                  <template v-if="field.valueMasked && !revealedValues[field.id]">
                    Đã che giá trị nhạy cảm ·
                  </template>
                  <template v-if="field.correctedValue">
                    trích xuất: {{ field.extractedValue }} ·
                  </template>
                  tin cậy
                  {{
                    field.confidencePercent == null
                      ? 'chưa khai'
                      : `${field.confidencePercent}%`
                  }}
                </span>
                <span
                  v-if="field.reviewNote"
                  class="block text-xs text-muted"
                >
                  {{ field.reviewNote }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ FIELD_STATUS_LABELS[field.status] ?? field.status }}
                <span
                  v-if="field.reviewedAt"
                  class="block text-xs text-muted"
                >
                  {{ formatDateTime(field.reviewedAt) }}
                  <template v-if="field.reviewedByName">
                    bởi {{ field.reviewedByName }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="field.valueMasked && !revealedValues[field.id]"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `reveal-field-${field.id}`"
                    @click="revealField(field)"
                  >
                    Xem đầy đủ
                  </UButton>
                  <template
                    v-if="
                      field.runStatus === 'completed' &&
                      field.status === 'pending'
                    "
                  >
                    <UButton
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editField(field)"
                    >
                      Sửa trường
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      :loading="busy === `review-field-${field.id}-approved`"
                      @click="reviewField(field, 'approved')"
                    >
                      Duyệt
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="warning"
                      :loading="busy === `review-field-${field.id}-corrected`"
                      @click="reviewField(field, 'corrected')"
                    >
                      Sửa & duyệt
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `review-field-${field.id}-rejected`"
                      @click="reviewField(field, 'rejected')"
                    >
                      Từ chối
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-field-${field.id}`"
                      @click="deleteField(field)"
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
        v-if="runFields.total.value > runFields.perPage.value"
        v-model:page="runFields.page.value"
        :total="runFields.total.value"
        :items-per-page="runFields.perPage.value"
      />
    </section>
  </div>
</template>
