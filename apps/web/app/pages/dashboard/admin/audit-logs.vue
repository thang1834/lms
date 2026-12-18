<script setup lang="ts">
import type { AuditLogEntry } from '@lms/api-client';

// Audit log viewer + CSV export (phase 9, issue #13; API section 2.14).
// The menu entry is SUPER_ADMIN-only because only that role holds
// `audit-logs:read` until the ACADEMIC_MANAGER conditional grant lands
// with campus/class scope checks; the backend RBAC check stays the
// final gate either way. The export applies exactly the filters shown
// here, is capped server-side at 10,000 newest rows, and is itself
// audit-logged by the backend.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isSuperAdmin = computed(() => auth.roles.includes('SUPER_ADMIN'));

const entries = ref<AuditLogEntry[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const actionFilter = ref('');
const entityFilter = ref('');
const fromFilter = ref('');
const toFilter = ref('');
const loading = ref(true);
const loadError = ref<string | null>(null);
const exporting = ref(false);

function formatDateTime(value: string): string {
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function filterParams(): URLSearchParams {
  const params = new URLSearchParams();
  if (actionFilter.value.trim()) params.set('action', actionFilter.value.trim());
  if (entityFilter.value.trim()) params.set('entity', entityFilter.value.trim());
  if (fromFilter.value) params.set('from', fromFilter.value);
  if (toFilter.value) params.set('to', toFilter.value);
  return params;
}

async function load() {
  if (!isSuperAdmin.value) {
    loading.value = false;
    return;
  }
  loading.value = true;
  loadError.value = null;
  const params = filterParams();
  params.set('page', String(page.value));
  params.set('perPage', String(perPage.value));
  try {
    const result = await api.getPage<AuditLogEntry>(`/api/v1/admin/audit-logs?${params}`);
    entries.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function exportCsv() {
  exporting.value = true;
  try {
    const params = filterParams();
    const query = params.toString();
    const blob = await api.getBlob(
      `/api/v1/admin/audit-logs/export${query ? `?${query}` : ''}`,
    );
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = 'audit-logs.csv';
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    toast.add({
      title:
        'Đã xuất nhật ký kiểm toán (tối đa 10.000 dòng mới nhất theo bộ lọc; lần xuất này cũng được ghi nhật ký).',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    exporting.value = false;
  }
}

function applyFilters() {
  page.value = 1;
  void load();
}

watch(page, load);
watch(perPage, () => {
  page.value = 1;
  void load();
});
onMounted(load);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Nhật ký kiểm toán</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Mọi thao tác nhạy cảm trong trung tâm của bạn, mới nhất trước. Lọc theo hành động,
        đối tượng và khoảng ngày (giờ Việt Nam), hoặc xuất CSV theo đúng bộ lọc đang chọn.
      </p>
    </div>

    <UAlert
      v-if="!isSuperAdmin"
      color="warning"
      variant="subtle"
      title="Chỉ quản trị trung tâm mới xem được nhật ký kiểm toán"
      description="Tài khoản của bạn không có quyền audit-logs:read."
    />

    <template v-else>
      <UCard>
        <div class="flex flex-wrap items-end gap-3">
          <label class="min-w-48 flex-1">
            <span class="mb-1 block text-sm font-medium">Hành động</span>
            <UInput
              v-model="actionFilter"
              placeholder="Ví dụ: admin.user_locked"
              class="w-full"
              @keyup.enter="applyFilters"
            />
          </label>
          <label class="min-w-40 flex-1">
            <span class="mb-1 block text-sm font-medium">Đối tượng</span>
            <UInput
              v-model="entityFilter"
              placeholder="Ví dụ: user"
              class="w-full"
              @keyup.enter="applyFilters"
            />
          </label>
          <label>
            <span class="mb-1 block text-sm font-medium">Từ ngày</span>
            <UInput v-model="fromFilter" type="date" />
          </label>
          <label>
            <span class="mb-1 block text-sm font-medium">Đến ngày</span>
            <UInput v-model="toFilter" type="date" />
          </label>
          <UButton icon="i-lucide-search" :loading="loading" @click="applyFilters">
            Lọc
          </UButton>
          <UButton
            icon="i-lucide-download"
            color="neutral"
            variant="outline"
            :loading="exporting"
            @click="exportCsv"
          >
            Xuất CSV
          </UButton>
        </div>
      </UCard>

      <UCard :ui="{ body: 'p-0 sm:p-0' }">
        <UAlert
          v-if="loadError"
          class="mx-4 mt-4"
          color="error"
          variant="subtle"
          title="Không tải được nhật ký kiểm toán"
          :description="loadError"
        />
        <div class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead>
              <tr class="border-y border-neutral-200 dark:border-neutral-800">
                <th class="px-4 py-2 font-medium">Thời gian</th>
                <th class="px-4 py-2 font-medium">Người thực hiện</th>
                <th class="px-4 py-2 font-medium">Hành động</th>
                <th class="px-4 py-2 font-medium">Đối tượng</th>
                <th class="px-4 py-2 font-medium">Siêu dữ liệu</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="loading">
                <td
                  colspan="5"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Đang tải…
                </td>
              </tr>
              <tr v-else-if="entries.length === 0">
                <td
                  colspan="5"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Không có dòng nhật ký nào khớp bộ lọc.
                </td>
              </tr>
              <tr
                v-for="entry in entries"
                :key="entry.id"
                class="border-b border-neutral-100 dark:border-neutral-900"
              >
                <td class="px-4 py-3 whitespace-nowrap">
                  {{ formatDateTime(entry.createdAt) }}
                </td>
                <td class="px-4 py-3">
                  <div>{{ entry.actorFullName ?? 'Hệ thống' }}</div>
                  <div class="text-neutral-500 dark:text-neutral-400">
                    {{ entry.actorEmail ?? '' }}
                  </div>
                </td>
                <td class="px-4 py-3 font-mono text-xs">{{ entry.action }}</td>
                <td class="px-4 py-3">
                  {{ entry.entity }}
                  <span v-if="entry.entityId" class="text-neutral-500 dark:text-neutral-400">
                    · {{ entry.entityId }}
                  </span>
                </td>
                <td class="max-w-72 truncate px-4 py-3 font-mono text-xs">
                  {{ JSON.stringify(entry.metadata) }}
                </td>
              </tr>
            </tbody>
          </table>
        </div>
        <div
          class="flex flex-wrap items-center justify-between gap-3 border-t border-neutral-200 px-4 py-3 dark:border-neutral-800"
        >
          <span class="text-sm text-neutral-500 dark:text-neutral-400">
            Tổng {{ total.toLocaleString('vi-VN') }} dòng
          </span>
          <div class="flex items-center gap-3">
            <USelect
              v-model="perPage"
              :items="[15, 20, 30, 50, 100]"
              aria-label="Số dòng mỗi trang"
            />
            <UPagination
              v-if="total > perPage"
              v-model:page="page"
              :total="total"
              :items-per-page="perPage"
            />
          </div>
        </div>
      </UCard>
    </template>
  </div>
</template>
