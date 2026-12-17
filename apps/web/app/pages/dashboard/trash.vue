<script setup lang="ts">
import { ApiClientError } from '@lms/api-client';
import type { TrashActionResult, TrashItem, TrashItemType } from '@lms/api-client';

// Trash and restore (phase 9, feature 97, issue #169):
// SUPER_ADMIN/ACADEMIC_MANAGER list the soft-deleted master
// data and question-bank records of their center and
// restore them one by one; only SUPER_ADMIN can purge
// permanently, after typing the record code/name back.
// The 90-day retention expiry is projected display only —
// nothing is auto-purged yet. History domains (enrollments,
// attendance, orders, contracts, ...) never appear here.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isSuperAdmin = computed(() => auth.roles.includes('SUPER_ADMIN'));

const TYPE_LABELS: Record<TrashItemType, string> = {
  campus: 'Cơ sở',
  room: 'Phòng học',
  subject: 'Môn học',
  course: 'Khoá học',
  class: 'Lớp học',
  question: 'Câu hỏi ngân hàng',
  quiz: 'Bài kiểm tra',
  'exam-matrix': 'Ma trận đề',
  'bank-folder': 'Thư mục ngân hàng',
  'bank-tag': 'Nhãn ngân hàng',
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

// --- Trash list -----------------------------------------------------------
const items = ref<TrashItem[]>([]);
const total = ref(0);
const page = ref(1);
const loading = ref(false);
const loadError = ref<string | null>(null);
const typeFilter = ref('');
const search = ref('');
const typeOptions = [
  { label: 'Mọi loại bản ghi', value: '' },
  ...Object.entries(TYPE_LABELS).map(([value, label]) => ({ label, value })),
];

async function loadTrash() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: '20',
    });
    if (typeFilter.value) params.set('type', typeFilter.value);
    if (search.value.trim()) params.set('q', search.value.trim());
    const result = await api.getPage<TrashItem>(`/api/v1/trash?${params.toString()}`);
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
watch([typeFilter, page], loadTrash);

function searchTrash() {
  page.value = 1;
  void loadTrash();
}

// --- Restore --------------------------------------------------------------
const restoreTarget = ref<TrashItem | null>(null);
const actionLoading = ref(false);

async function restoreItem() {
  if (!restoreTarget.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    const result = await api.post<TrashActionResult>(
      `/api/v1/trash/${restoreTarget.value.type}/${restoreTarget.value.id}/restore`,
      {},
    );
    toast.add({
      title: `Đã khôi phục ${TYPE_LABELS[result.type].toLowerCase()} “${result.name}”.`,
      color: 'success',
    });
    restoreTarget.value = null;
    await loadTrash();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Permanent purge (SUPER_ADMIN only) ------------------------------------
const purgeTarget = ref<TrashItem | null>(null);
const confirmCode = ref('');
const purgeReferences = ref<string | null>(null);

function startPurge(item: TrashItem) {
  purgeTarget.value = item;
  confirmCode.value = '';
  purgeReferences.value = null;
}

function referenceSummary(error: unknown): string | null {
  if (!(error instanceof ApiClientError) || error.code !== 'TRASH_PURGE_BLOCKED') {
    return null;
  }
  const references = error.details?.references;
  if (!Array.isArray(references) || references.length === 0) return null;
  const parts = references.map((entry) => {
    const ref = entry as { table?: string; liveCount?: number; deletedCount?: number };
    const counts = [
      ref.liveCount ? `${ref.liveCount} đang dùng` : '',
      ref.deletedCount ? `${ref.deletedCount} đã xoá mềm` : '',
    ]
      .filter(Boolean)
      .join(', ');
    return `${ref.table ?? 'bản ghi liên quan'} (${counts})`;
  });
  return `Còn bản ghi liên quan: ${parts.join('; ')}. Xoá hoặc xoá vĩnh viễn các bản ghi đó trước.`;
}

async function purgeItem() {
  if (!purgeTarget.value || actionLoading.value) return;
  actionLoading.value = true;
  purgeReferences.value = null;
  try {
    const result = await api.post<TrashActionResult>(
      `/api/v1/trash/${purgeTarget.value.type}/${purgeTarget.value.id}/purge`,
      { confirmCode: confirmCode.value.trim() },
    );
    toast.add({
      title: `Đã xoá vĩnh viễn ${TYPE_LABELS[result.type].toLowerCase()} “${result.name}”.`,
      color: 'success',
    });
    purgeTarget.value = null;
    confirmCode.value = '';
    await loadTrash();
  } catch (error) {
    purgeReferences.value = referenceSummary(error);
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

onMounted(loadTrash);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Thùng rác</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Bản ghi đã xoá mềm của cơ sở, phòng học, môn học, khoá học, lớp học, câu hỏi,
        bài kiểm tra, ma trận đề, thư mục và nhãn ngân hàng. Khôi phục chỉ đưa đúng bản
        ghi đó trở lại, không kéo theo bản ghi con đã xoá; nếu mã/tên đã bị bản ghi đang
        dùng chiếm, hoặc bản ghi cha (cơ sở/môn/khoá/lớp/thư mục) vẫn đang bị xoá, hệ
        thống sẽ báo rõ để xử lý trước. Hạn lưu dự kiến 90 ngày kể từ ngày xoá chỉ để
        tham khảo — hệ thống chưa tự xoá vĩnh viễn khi quá hạn. Xoá vĩnh viễn chỉ dành
        cho quản trị trung tâm, phải gõ lại mã/tên bản ghi và không thực hiện được khi
        còn bản ghi khác liên quan.
      </p>
    </div>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Loại bản ghi">
        <USelect v-model="typeFilter" :items="typeOptions" class="w-56" />
      </UFormField>
      <UFormField label="Tìm theo mã / tên">
        <UInput
          v-model="search"
          icon="i-lucide-search"
          class="w-72"
          placeholder="Nhập mã hoặc tên rồi nhấn Enter"
          @keyup.enter="searchTrash"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadTrash">
        Làm mới
      </UButton>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Bản ghi đã xoá mềm ({{ total }})</h2>
      </template>

      <div v-if="loading" class="py-8 text-center text-sm text-neutral-500">
        Đang tải thùng rác…
      </div>
      <div v-else-if="loadError" class="space-y-3 py-8 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ loadError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadTrash">
          Thử lại
        </UButton>
      </div>
      <div
        v-else-if="items.length === 0"
        class="py-8 text-center text-sm text-neutral-500"
      >
        Thùng rác trống với bộ lọc hiện tại. Bản ghi xoá mềm sẽ xuất hiện tại đây để
        khôi phục khi cần.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="item in items"
          :key="`${item.type}-${item.id}`"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              <span v-if="item.code" class="font-mono">{{ item.code }} · </span>
              {{ item.name }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ TYPE_LABELS[item.type] }} · xoá lúc {{ formatDateTime(item.deletedAt) }}
              <span v-if="item.deletedByName">bởi {{ item.deletedByName }}</span>
              · hạn lưu dự kiến tới {{ formatDateTime(item.expiresAt) }}
              ({{ item.retentionDays }} ngày)
            </p>
          </div>
          <UBadge v-if="item.isExpired" color="warning" variant="soft">
            Quá hạn lưu dự kiến
          </UBadge>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-rotate-ccw"
            @click="restoreTarget = item"
          >
            Khôi phục
          </UButton>
          <UButton
            v-if="isSuperAdmin"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-trash-2"
            @click="startPurge(item)"
          >
            Xoá vĩnh viễn
          </UButton>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="page" :total="total" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="restoreTarget">
      <template #header>
        <h2 class="font-semibold">
          Khôi phục {{ TYPE_LABELS[restoreTarget.type].toLowerCase() }} “{{
            restoreTarget.name
          }}”?
        </h2>
      </template>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Chỉ bản ghi này được đưa trở lại danh sách đang dùng; các bản ghi con đã xoá mềm
        (nếu có) vẫn ở trong thùng rác và cần khôi phục riêng từng bản ghi.
      </p>
      <template #footer>
        <div class="flex gap-3">
          <UButton
            icon="i-lucide-rotate-ccw"
            :loading="actionLoading"
            @click="restoreItem"
          >
            Xác nhận khôi phục
          </UButton>
          <UButton variant="soft" @click="restoreTarget = null">Huỷ</UButton>
        </div>
      </template>
    </UCard>

    <UCard v-if="purgeTarget">
      <template #header>
        <h2 class="font-semibold">
          Xoá vĩnh viễn {{ TYPE_LABELS[purgeTarget.type].toLowerCase() }} “{{
            purgeTarget.name
          }}”?
        </h2>
      </template>
      <div class="space-y-3">
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Thao tác này không thể hoàn tác và được ghi vào nhật ký kiểm toán. Nếu còn bản
          ghi khác liên quan (đang dùng hoặc đã xoá mềm), hệ thống sẽ chặn và liệt kê rõ
          để xử lý trước. Gõ lại chính xác
          <span class="font-mono font-medium text-neutral-900 dark:text-neutral-100">
            {{ purgeTarget.confirmationText }}
          </span>
          để xác nhận.
        </p>
        <UFormField label="Mã/tên xác nhận" required>
          <UInput
            v-model="confirmCode"
            class="w-full max-w-md"
            :placeholder="purgeTarget.confirmationText"
          />
        </UFormField>
        <p v-if="purgeReferences" class="text-sm text-red-600 dark:text-red-400">
          {{ purgeReferences }}
        </p>
      </div>
      <template #footer>
        <div class="flex gap-3">
          <UButton
            color="error"
            icon="i-lucide-trash-2"
            :loading="actionLoading"
            :disabled="confirmCode.trim() !== purgeTarget.confirmationText"
            @click="purgeItem"
          >
            Xác nhận xoá vĩnh viễn
          </UButton>
          <UButton variant="soft" @click="purgeTarget = null">Huỷ</UButton>
        </div>
      </template>
    </UCard>
  </div>
</template>
