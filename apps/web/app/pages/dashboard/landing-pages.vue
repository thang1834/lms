<script setup lang="ts">
import type {
  FormSubmission,
  LandingFormField,
  LandingPage,
  LandingPageSummary,
} from '@lms/api-client';

// Landing pages and self-built forms (phase 9,
// feature 70): managers build pages with a
// self-defined form, publish them under an
// immutable slug and work the public submissions
// through the lead funnel; readers list pages and
// submissions. The public page itself is rendered
// by a client from the public API; the backend
// stays the gate (permissions, lifecycle, answer
// validation).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) =>
    auth.roles.includes(role),
  ),
);

const PAGE_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  published: 'Đang xuất bản',
  paused: 'Tạm dừng',
  archived: 'Đã lưu trữ',
};
const SUBMISSION_STATUS_LABELS: Record<string, string> = {
  new: 'Mới',
  contacted: 'Đã liên hệ',
  converted: 'Đã chuyển đổi',
  rejected: 'Đã từ chối',
};
const FIELD_TYPE_LABELS: Record<string, string> = {
  text: 'Văn bản ngắn',
  email: 'Email',
  phone: 'Số điện thoại',
  number: 'Số',
  textarea: 'Văn bản dài',
  select: 'Chọn một trong danh sách',
};

const summary = ref<LandingPageSummary | null>(null);
const busy = ref<string | null>(null);

const pages = ref<LandingPage[]>([]);
const pagesTotal = ref(0);
const pagesPage = ref(1);
const pagesPerPage = ref(20);
const pagesLoading = ref(true);
const pagesError = ref<string | null>(null);
const pageStatusFilter = ref('all');
const pageSearch = ref('');

const submissions = ref<FormSubmission[]>([]);
const submissionsTotal = ref(0);
const submissionsPage = ref(1);
const submissionsPerPage = ref(20);
const submissionsLoading = ref(true);
const submissionsError = ref<string | null>(null);
const submissionStatusFilter = ref('all');
const submissionPageFilter = ref('all');

interface FieldDraft {
  key: string;
  label: string;
  type: string;
  required: boolean;
  optionsText: string;
}

const editingPageId = ref<string | null>(null);
const formSlug = ref('');
const formTitle = ref('');
const formHeadline = ref('');
const formBody = ref('');
const formCallToActionLabel = ref('');
const formFields = ref<FieldDraft[]>([]);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleString('vi-VN');
}

function publicPath(page: LandingPage): string | null {
  if (page.status !== 'published' || !auth.centerSlug) return null;
  return `/api/v1/public/landing-pages/${auth.centerSlug}/${page.slug}`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<LandingPageSummary>(
      '/api/v1/landing-pages/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadPages() {
  pagesLoading.value = true;
  pagesError.value = null;
  const params = new URLSearchParams({
    page: String(pagesPage.value),
    perPage: String(pagesPerPage.value),
  });
  if (pageStatusFilter.value !== 'all') {
    params.set('status', pageStatusFilter.value);
  }
  if (pageSearch.value.trim()) params.set('search', pageSearch.value.trim());
  try {
    const result = await api.getPage<LandingPage>(
      `/api/v1/landing-pages?${params}`,
    );
    pages.value = result.items;
    pagesTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    pagesError.value = errorMessage(error);
  } finally {
    pagesLoading.value = false;
  }
}

async function loadSubmissions() {
  submissionsLoading.value = true;
  submissionsError.value = null;
  const params = new URLSearchParams({
    page: String(submissionsPage.value),
    perPage: String(submissionsPerPage.value),
  });
  if (submissionStatusFilter.value !== 'all') {
    params.set('status', submissionStatusFilter.value);
  }
  if (submissionPageFilter.value !== 'all') {
    params.set('landingPageId', submissionPageFilter.value);
  }
  try {
    const result = await api.getPage<FormSubmission>(
      `/api/v1/form-submissions?${params}`,
    );
    submissions.value = result.items;
    submissionsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    submissionsError.value = errorMessage(error);
  } finally {
    submissionsLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadPages(), loadSubmissions(), loadSummary()]);
}

function resetPageForm() {
  editingPageId.value = null;
  formSlug.value = '';
  formTitle.value = '';
  formHeadline.value = '';
  formBody.value = '';
  formCallToActionLabel.value = '';
  formFields.value = [];
}

function editPage(page: LandingPage) {
  editingPageId.value = page.id;
  formSlug.value = page.slug;
  formTitle.value = page.title;
  formHeadline.value = page.headline ?? '';
  formBody.value = page.body ?? '';
  formCallToActionLabel.value = page.callToActionLabel ?? '';
  formFields.value = page.formFields.map((field) => ({
    key: field.key,
    label: field.label,
    type: field.type,
    required: field.required,
    optionsText: (field.options ?? []).join('\n'),
  }));
}

function addField() {
  formFields.value.push({
    key: '',
    label: '',
    type: 'text',
    required: false,
    optionsText: '',
  });
}

function removeField(index: number) {
  formFields.value.splice(index, 1);
}

function buildFormFields(): LandingFormField[] {
  return formFields.value.map((field) => {
    const built: LandingFormField = {
      key: field.key.trim(),
      label: field.label.trim(),
      type: field.type as LandingFormField['type'],
      required: field.required,
    };
    if (field.type === 'select') {
      built.options = field.optionsText
        .split('\n')
        .map((option) => option.trim())
        .filter(Boolean);
    }
    return built;
  });
}

async function savePage() {
  busy.value = 'save-page';
  const body = {
    slug: formSlug.value.trim() || undefined,
    title: formTitle.value.trim(),
    headline: formHeadline.value.trim() || undefined,
    body: formBody.value.trim() || undefined,
    callToActionLabel: formCallToActionLabel.value.trim() || undefined,
    formFields: buildFormFields(),
  };
  try {
    if (editingPageId.value) {
      await api.put<LandingPage>(
        `/api/v1/landing-pages/${editingPageId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật trang đích.', color: 'success' });
    } else {
      await api.post<LandingPage>('/api/v1/landing-pages', body);
      toast.add({
        title: 'Đã tạo trang đích ở trạng thái nháp.',
        color: 'success',
      });
    }
    resetPageForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function pageAction(page: LandingPage, action: string, message: string) {
  busy.value = `${action}-${page.id}`;
  try {
    if (action === 'delete') {
      await api.delete(`/api/v1/landing-pages/${page.id}`);
    } else {
      await api.post<LandingPage>(
        `/api/v1/landing-pages/${page.id}/${action}`,
        {},
      );
    }
    toast.add({ title: message, color: 'success' });
    if (editingPageId.value === page.id) resetPageForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function submissionStatus(submission: FormSubmission, status: string) {
  busy.value = `submission-${submission.id}`;
  try {
    await api.post<FormSubmission>(
      `/api/v1/form-submissions/${submission.id}/status`,
      { status },
    );
    toast.add({
      title: `Đã chuyển lượt gửi sang “${SUBMISSION_STATUS_LABELS[status]}”.`,
      color: 'success',
    });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([pagesPage, pagesPerPage, pageStatusFilter], loadPages);
watch(
  [submissionsPage, submissionsPerPage, submissionStatusFilter, submissionPageFilter],
  loadSubmissions,
);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Trang đích & biểu mẫu tự dựng</h1>
      <p class="text-sm text-muted">
        Tự dựng trang đích kèm biểu mẫu đăng ký cho trung tâm: xuất bản
        trang để khách truy cập gửi thông tin qua đường dẫn công khai,
        rồi xử lý từng lượt gửi theo phễu mới → đã liên hệ → đã chuyển
        đổi (hoặc từ chối).
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Trang đang xuất bản / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.pagesPublished }} / {{ summary.pagesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.pagesDraft }} · Tạm dừng
          {{ summary.pagesPaused }} · Lưu trữ {{ summary.pagesArchived }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt gửi mới</p>
        <p class="text-2xl font-bold">{{ summary.submissionsNew }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã liên hệ</p>
        <p class="text-2xl font-bold">{{ summary.submissionsContacted }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã chuyển đổi / Tổng lượt gửi</p>
        <p class="text-2xl font-bold">
          {{ summary.submissionsConverted }} /
          {{ summary.submissionsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đã từ chối {{ summary.submissionsRejected }}
          <template v-if="summary.latestSubmissionAt">
            · Gần nhất {{ formatDateTime(summary.latestSubmissionAt) }}
          </template>
        </span>
      </div>
    </div>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">
        {{ editingPageId ? 'Sửa trang đích' : 'Tạo trang đích' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Đường dẫn (slug, không đổi sau khi tạo)">
          <UInput
            v-model="formSlug"
            :disabled="Boolean(editingPageId)"
            placeholder="tuyen-sinh-ielts"
            class="w-56"
          />
        </UFormField>
        <UFormField label="Tiêu đề trang">
          <UInput v-model="formTitle" class="w-64" />
        </UFormField>
        <UFormField label="Dòng giới thiệu (headline)">
          <UInput v-model="formHeadline" class="w-72" />
        </UFormField>
        <UFormField label="Nhãn nút kêu gọi">
          <UInput
            v-model="formCallToActionLabel"
            placeholder="Đăng ký ngay"
            class="w-44"
          />
        </UFormField>
      </div>
      <UFormField label="Nội dung trang">
        <UTextarea v-model="formBody" :rows="4" class="w-full" />
      </UFormField>

      <div class="space-y-2">
        <div class="flex items-center gap-3">
          <h3 class="font-medium">Biểu mẫu tự dựng (tối đa 20 trường)</h3>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-plus"
            :disabled="formFields.length >= 20"
            @click="addField"
          >
            Thêm trường
          </UButton>
        </div>
        <p v-if="!formFields.length" class="text-sm text-muted">
          Chưa có trường nào. Thêm trường để khách điền khi gửi biểu mẫu.
        </p>
        <div
          v-for="(field, index) in formFields"
          :key="index"
          class="flex flex-wrap items-end gap-3 rounded-lg border p-3"
        >
          <UFormField label="Khoá trường">
            <UInput
              v-model="field.key"
              placeholder="full_name"
              class="w-40"
            />
          </UFormField>
          <UFormField label="Nhãn hiển thị">
            <UInput v-model="field.label" placeholder="Họ tên" class="w-48" />
          </UFormField>
          <UFormField label="Loại trường">
            <USelect
              v-model="field.type"
              :items="
                Object.entries(FIELD_TYPE_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-52"
            />
          </UFormField>
          <UFormField label="Bắt buộc">
            <USwitch v-model="field.required" />
          </UFormField>
          <UFormField
            v-if="field.type === 'select'"
            label="Lựa chọn (mỗi dòng một lựa chọn)"
          >
            <UTextarea
              v-model="field.optionsText"
              :rows="3"
              placeholder="IELTS&#10;TOEIC"
              class="w-52"
            />
          </UFormField>
          <UButton
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-trash-2"
            @click="removeField(index)"
          >
            Xoá trường
          </UButton>
        </div>
      </div>

      <div class="flex flex-wrap gap-3">
        <UButton
          icon="i-lucide-layout-template"
          :loading="busy === 'save-page'"
          @click="savePage"
        >
          {{ editingPageId ? 'Lưu thay đổi' : 'Tạo trang nháp' }}
        </UButton>
        <UButton
          v-if="editingPageId"
          variant="soft"
          icon="i-lucide-x"
          @click="resetPageForm"
        >
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <section class="space-y-4">
      <UAlert
        v-if="pagesError"
        color="error"
        variant="soft"
        :title="pagesError"
        :actions="[{ label: 'Thử lại', onClick: loadPages }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái trang">
          <USelect
            v-model="pageStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(PAGE_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Tìm slug/tiêu đề">
          <UInput v-model="pageSearch" class="w-52" @keyup.enter="loadPages" />
        </UFormField>
        <UButton variant="soft" icon="i-lucide-search" @click="loadPages">
          Tìm
        </UButton>
        <USelect
          v-model="pagesPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="pagesLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!pages.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có trang đích nào khớp bộ lọc.
        <template v-if="canManage">
          Tạo trang đầu tiên ở biểu mẫu phía trên.
        </template>
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Trang đích</th>
              <th class="px-4 py-3">Biểu mẫu · Lượt gửi</th>
              <th class="px-4 py-3">Trạng thái · Người tạo</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="page in pages"
              :key="page.id"
              class="border-t"
              :class="editingPageId === page.id ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                {{ page.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ page.slug }}
                  <template v-if="page.headline">
                    · {{ page.headline }}
                  </template>
                  <template v-if="publicPath(page)">
                    <span class="block">{{ publicPath(page) }}</span>
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ page.formFields.length }} trường
                <span class="block text-xs text-muted">
                  {{ page.submissionsCount }} lượt gửi
                </span>
              </td>
              <td class="px-4 py-3">
                {{ PAGE_STATUS_LABELS[page.status] ?? page.status }}
                <span class="block text-xs text-muted">
                  {{ page.createdByName ?? '—' }} ·
                  {{ formatDateTime(page.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    v-if="page.status !== 'archived'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pencil"
                    @click="editPage(page)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="page.status === 'draft' || page.status === 'paused'"
                    size="sm"
                    icon="i-lucide-globe"
                    :loading="busy === `publish-${page.id}`"
                    @click="pageAction(page, 'publish', 'Đã xuất bản trang đích.')"
                  >
                    Xuất bản
                  </UButton>
                  <UButton
                    v-if="page.status === 'published'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pause"
                    :loading="busy === `pause-${page.id}`"
                    @click="pageAction(page, 'pause', 'Đã tạm dừng trang đích.')"
                  >
                    Tạm dừng
                  </UButton>
                  <UButton
                    v-if="page.status === 'draft' || page.status === 'paused'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-archive"
                    :loading="busy === `archive-${page.id}`"
                    @click="pageAction(page, 'archive', 'Đã lưu trữ trang đích.')"
                  >
                    Lưu trữ
                  </UButton>
                  <UButton
                    v-if="page.status === 'draft' || page.status === 'archived'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `delete-${page.id}`"
                    @click="pageAction(page, 'delete', 'Đã xoá trang đích.')"
                  >
                    Xoá
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <UPagination
        v-if="pagesTotal > pagesPerPage"
        v-model:page="pagesPage"
        :total="pagesTotal"
        :items-per-page="pagesPerPage"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Lượt gửi biểu mẫu</h2>
      <UAlert
        v-if="submissionsError"
        color="error"
        variant="soft"
        :title="submissionsError"
        :actions="[{ label: 'Thử lại', onClick: loadSubmissions }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái lượt gửi">
          <USelect
            v-model="submissionStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(SUBMISSION_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Trang đích">
          <USelect
            v-model="submissionPageFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...pages.map((page) => ({
                label: page.title,
                value: page.id,
              })),
            ]"
            class="w-56"
          />
        </UFormField>
        <USelect
          v-model="submissionsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="submissionsLoading" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!submissions.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lượt gửi nào khớp bộ lọc. Lượt gửi xuất hiện khi khách
        gửi biểu mẫu của trang đang xuất bản.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Trang đích · Thời gian gửi</th>
              <th class="px-4 py-3">Câu trả lời</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="submission in submissions"
              :key="submission.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ submission.pageTitle }}
                <span class="block text-xs font-normal text-muted">
                  {{ submission.pageSlug }} ·
                  {{ formatDateTime(submission.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span
                  v-for="(value, key) in submission.answers"
                  :key="key"
                  class="block text-xs"
                >
                  <span class="text-muted">{{ key }}:</span> {{ value }}
                </span>
                <span
                  v-if="!Object.keys(submission.answers).length"
                  class="text-xs text-muted"
                >
                  (không có câu trả lời)
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  SUBMISSION_STATUS_LABELS[submission.status] ??
                  submission.status
                }}
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="
                    canManage &&
                    (submission.status === 'new' ||
                      submission.status === 'contacted')
                  "
                  class="flex justify-end gap-2"
                >
                  <UButton
                    v-if="submission.status === 'new'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-phone"
                    :loading="busy === `submission-${submission.id}`"
                    @click="submissionStatus(submission, 'contacted')"
                  >
                    Đã liên hệ
                  </UButton>
                  <UButton
                    v-if="submission.status === 'contacted'"
                    size="sm"
                    icon="i-lucide-circle-check"
                    :loading="busy === `submission-${submission.id}`"
                    @click="submissionStatus(submission, 'converted')"
                  >
                    Đã chuyển đổi
                  </UButton>
                  <UButton
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-x"
                    :loading="busy === `submission-${submission.id}`"
                    @click="submissionStatus(submission, 'rejected')"
                  >
                    Từ chối
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <UPagination
        v-if="submissionsTotal > submissionsPerPage"
        v-model:page="submissionsPage"
        :total="submissionsTotal"
        :items-per-page="submissionsPerPage"
      />
    </section>
  </div>
</template>
