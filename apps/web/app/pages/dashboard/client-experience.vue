<script setup lang="ts">
import type {
  ClientExperienceSummary,
  ClientPreferences,
  ClientSettings,
  OfflineSyncBatch,
} from '@lms/api-client';

// Offline/PWA, multilingual and accessibility
// foundation (feature 80): every signed-in user
// keeps their own locale and accessibility
// preferences and sees their offline sync
// batches; managers edit the center PWA/offline
// settings and see every batch. The service
// worker caches only the static shell, queued
// payloads are never stored on the server, and
// the backend stays the gate (permissions,
// locale allowance, batch lifecycle).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();
const clientExperience = useClientExperience();

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

const BATCH_STATUS_LABELS: Record<string, string> = {
  received: 'Đã nhận',
  in_progress: 'Đang đồng bộ',
  completed: 'Hoàn thành',
  completed_with_errors: 'Hoàn thành có lỗi',
  failed: 'Thất bại',
};
const PLATFORM_LABELS: Record<string, string> = {
  web: 'Web',
  desktop: 'Desktop',
  mobile: 'Mobile',
};

const summary = ref<ClientExperienceSummary | null>(null);
const settings = ref<ClientSettings | null>(null);
const busy = ref<string | null>(null);

const prefLocale = ref('vi');
const prefTextScale = ref(100);
const prefReducedMotion = ref(false);
const prefHighContrast = ref(false);
const prefOfflineEnabled = ref(true);

const formPwaEnabled = ref(true);
const formOfflineCacheEnabled = ref(true);
const formDefaultLocale = ref('vi');
const formAllowEnglish = ref(true);
const formCacheTtlHours = ref(24);
const formMaxQueueItems = ref(200);
const formAccessibilityStatement = ref('');

const batches = ref<OfflineSyncBatch[]>([]);
const batchesTotal = ref(0);
const batchesPage = ref(1);
const batchesPerPage = ref(20);
const batchesLoading = ref(true);
const batchesError = ref<string | null>(null);
const batchStatusFilter = ref('all');

const outcomeApplied = ref<Record<string, number>>({});
const outcomeFailed = ref<Record<string, number>>({});

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<ClientExperienceSummary>(
      '/api/v1/client-experience/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadSettings() {
  try {
    settings.value = await api.get<ClientSettings>(
      '/api/v1/client-experience/settings',
    );
    formPwaEnabled.value = settings.value.pwaEnabled;
    formOfflineCacheEnabled.value = settings.value.offlineCacheEnabled;
    formDefaultLocale.value = settings.value.defaultLocale;
    formAllowEnglish.value = settings.value.allowEnglish;
    formCacheTtlHours.value = settings.value.cacheTtlHours;
    formMaxQueueItems.value = settings.value.maxOfflineQueueItems;
    formAccessibilityStatement.value =
      settings.value.accessibilityStatement ?? '';
  } catch {
    settings.value = null;
  }
}

async function loadPreferences() {
  try {
    const preferences = await api.get<ClientPreferences>(
      '/api/v1/client-experience/preferences/me',
    );
    prefLocale.value = preferences.locale;
    prefTextScale.value = preferences.textScalePercent;
    prefReducedMotion.value = preferences.reducedMotion;
    prefHighContrast.value = preferences.highContrast;
    prefOfflineEnabled.value = preferences.offlineEnabled;
    clientExperience.apply(preferences);
  } catch {
    // The mirrored local preferences keep applying
    // when the API cannot be reached.
  }
}

async function loadBatches() {
  batchesLoading.value = true;
  batchesError.value = null;
  const params = new URLSearchParams({
    page: String(batchesPage.value),
    perPage: String(batchesPerPage.value),
  });
  if (batchStatusFilter.value !== 'all') {
    params.set('status', batchStatusFilter.value);
  }
  try {
    const result = await api.getPage<OfflineSyncBatch>(
      `/api/v1/client-experience/sync-batches?${params}`,
    );
    batches.value = result.items;
    batchesTotal.value = result.meta?.total ?? result.items.length;
    for (const batch of result.items) {
      outcomeApplied.value[batch.id] = batch.appliedCount;
      outcomeFailed.value[batch.id] = batch.failedCount;
    }
  } catch (error) {
    batchesError.value = errorMessage(error);
  } finally {
    batchesLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadSettings(),
    loadPreferences(),
    loadBatches(),
  ]);
}

async function savePreferences() {
  busy.value = 'save-preferences';
  try {
    const preferences = await api.put<ClientPreferences>(
      '/api/v1/client-experience/preferences/me',
      {
        locale: prefLocale.value,
        textScalePercent: prefTextScale.value,
        reducedMotion: prefReducedMotion.value,
        highContrast: prefHighContrast.value,
        offlineEnabled: prefOfflineEnabled.value,
      },
    );
    clientExperience.apply(preferences);
    toast.add({
      title: 'Đã lưu tuỳ chọn ngôn ngữ và trợ năng.',
      color: 'success',
    });
    await loadSummary();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function saveSettings() {
  busy.value = 'save-settings';
  try {
    settings.value = await api.put<ClientSettings>(
      '/api/v1/client-experience/settings',
      {
        pwaEnabled: formPwaEnabled.value,
        offlineCacheEnabled: formOfflineCacheEnabled.value,
        defaultLocale: formDefaultLocale.value,
        allowEnglish: formAllowEnglish.value,
        cacheTtlHours: formCacheTtlHours.value,
        maxOfflineQueueItems: formMaxQueueItems.value,
        accessibilityStatement:
          formAccessibilityStatement.value.trim() || undefined,
      },
    );
    toast.add({
      title: 'Đã lưu cài đặt ngoại tuyến của trung tâm.',
      color: 'success',
    });
    await loadPreferences();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function isFinal(batch: OfflineSyncBatch): boolean {
  return ['completed', 'completed_with_errors', 'failed'].includes(
    batch.status,
  );
}

async function reportOutcome(batch: OfflineSyncBatch) {
  busy.value = `outcome-${batch.id}`;
  try {
    await api.post<OfflineSyncBatch>(
      `/api/v1/client-experience/sync-batches/${batch.id}/outcome`,
      {
        appliedCount: outcomeApplied.value[batch.id] ?? batch.appliedCount,
        failedCount: outcomeFailed.value[batch.id] ?? batch.failedCount,
      },
    );
    toast.add({ title: 'Đã ghi kết quả đồng bộ.', color: 'success' });
    await Promise.all([loadBatches(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([batchesPage, batchesPerPage, batchStatusFilter], loadBatches);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">
        Ngoại tuyến · Ngôn ngữ · Trợ năng
      </h1>
      <p class="text-sm text-muted">
        Cài đặt ứng dụng web (PWA) và bộ nhớ đệm ngoại tuyến của trung tâm,
        tuỳ chọn ngôn ngữ/trợ năng của riêng bạn và các lô đồng bộ ngoại
        tuyến. Bộ nhớ đệm chỉ giữ khung ứng dụng tĩnh; dữ liệu trung tâm
        không được lưu trên thiết bị.
      </p>
      <p class="mt-1 text-sm">
        Trạng thái kết nối:
        <strong>
          {{ clientExperience.isOnline.value ? 'Đang có mạng' : 'Đang ngoại tuyến' }}
        </strong>
        <template v-if="settings">
          · PWA {{ settings.pwaEnabled ? 'đang bật' : 'đang tắt' }} · Đệm
          ngoại tuyến
          {{ settings.offlineCacheEnabled ? 'đang bật' : 'đang tắt' }} ·
          Ngôn ngữ mặc định
          {{ settings.defaultLocale === 'en' ? 'English' : 'Tiếng Việt' }}
        </template>
      </p>
      <p
        v-if="settings?.accessibilityStatement"
        class="mt-2 rounded-lg border p-3 text-sm"
      >
        {{ settings.accessibilityStatement }}
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lô đồng bộ đang mở / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.batchesOpen }} / {{ summary.batchesTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hoàn thành · Có lỗi · Thất bại</p>
        <p class="text-2xl font-bold">
          {{ summary.batchesCompleted }} ·
          {{ summary.batchesCompletedWithErrors }} ·
          {{ summary.batchesFailed }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mục đã áp dụng / Đã xếp hàng</p>
        <p class="text-2xl font-bold">
          {{ summary.appliedTotal }} / {{ summary.queuedTotal }}
        </p>
        <span class="block text-xs text-muted">
          Thất bại {{ summary.failedTotal }} mục
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">
          {{ canManage ? 'Người dùng đã đặt tuỳ chọn' : 'Tuỳ chọn của bạn' }}
        </p>
        <p class="text-2xl font-bold">{{ summary.preferencesConfigured }}</p>
        <span class="block text-xs text-muted">
          Lô gần nhất {{ formatDateTime(summary.latestBatchAt) }}
        </span>
      </div>
    </div>

    <section class="space-y-3">
      <h2 class="font-semibold">Tuỳ chọn của tôi</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Ngôn ngữ giao diện">
          <USelect
            v-model="prefLocale"
            :items="[
              { label: 'Tiếng Việt', value: 'vi' },
              { label: 'English', value: 'en' },
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Cỡ chữ (%)">
          <USelect
            v-model="prefTextScale"
            :items="[90, 100, 110, 125, 150]"
            class="w-28"
          />
        </UFormField>
        <UFormField label="Giảm chuyển động">
          <USwitch v-model="prefReducedMotion" aria-label="Giảm chuyển động" />
        </UFormField>
        <UFormField label="Tương phản cao">
          <USwitch v-model="prefHighContrast" aria-label="Tương phản cao" />
        </UFormField>
        <UFormField label="Bật ngoại tuyến cho tôi">
          <USwitch
            v-model="prefOfflineEnabled"
            aria-label="Bật ngoại tuyến cho tôi"
          />
        </UFormField>
        <UButton
          icon="i-lucide-accessibility"
          :loading="busy === 'save-preferences'"
          @click="savePreferences"
        >
          Lưu tuỳ chọn
        </UButton>
      </div>
      <p class="text-sm text-muted">
        Ngôn ngữ áp dụng ngay cho khung giao diện (điều hướng, lời chào,
        đăng xuất, thông báo ngoại tuyến); các màn hình nghiệp vụ vẫn
        tiếng Việt trong lát cắt này.
      </p>
    </section>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">Cài đặt trung tâm</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Bật PWA">
          <USwitch v-model="formPwaEnabled" aria-label="Bật PWA" />
        </UFormField>
        <UFormField label="Bật đệm ngoại tuyến">
          <USwitch
            v-model="formOfflineCacheEnabled"
            aria-label="Bật đệm ngoại tuyến"
          />
        </UFormField>
        <UFormField label="Ngôn ngữ mặc định">
          <USelect
            v-model="formDefaultLocale"
            :items="[
              { label: 'Tiếng Việt', value: 'vi' },
              { label: 'English', value: 'en' },
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Cho phép English">
          <USwitch v-model="formAllowEnglish" aria-label="Cho phép English" />
        </UFormField>
        <UFormField label="Hạn đệm khung (giờ)">
          <UInput
            v-model.number="formCacheTtlHours"
            type="number"
            min="1"
            max="168"
            class="w-28"
          />
        </UFormField>
        <UFormField label="Trần hàng đợi ngoại tuyến">
          <UInput
            v-model.number="formMaxQueueItems"
            type="number"
            min="10"
            max="1000"
            class="w-32"
          />
        </UFormField>
        <UFormField label="Tuyên bố trợ năng">
          <UInput v-model="formAccessibilityStatement" class="w-72" />
        </UFormField>
        <UButton
          icon="i-lucide-save"
          :loading="busy === 'save-settings'"
          @click="saveSettings"
        >
          Lưu cài đặt
        </UButton>
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">
        {{ canManage ? 'Lô đồng bộ ngoại tuyến của trung tâm' : 'Lô đồng bộ ngoại tuyến của tôi' }}
      </h2>
      <UAlert
        v-if="batchesError"
        color="error"
        variant="soft"
        :title="batchesError"
        :actions="[{ label: 'Thử lại', onClick: loadBatches }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái lô">
          <USelect
            v-model="batchStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(BATCH_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="batchesPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="batchesLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!batches.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lô đồng bộ ngoại tuyến nào khớp bộ lọc. Lô được ứng dụng
        đăng ký tự động khi đồng bộ các thao tác đã xếp hàng ngoại tuyến.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lô đồng bộ</th>
              <th class="px-4 py-3">Kết quả</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Báo kết quả</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="batch in batches" :key="batch.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ batch.clientBatchId }}
                <span class="block text-xs font-normal text-muted">
                  {{ PLATFORM_LABELS[batch.platform] ?? batch.platform }}
                  <template v-if="batch.deviceLabel">
                    · {{ batch.deviceLabel }}
                  </template>
                  <template v-if="batch.appVersion">
                    · v{{ batch.appVersion }}
                  </template>
                  <template v-if="canManage && batch.userName">
                    · {{ batch.userName }}
                  </template>
                  · {{ formatDateTime(batch.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                Đã áp dụng {{ batch.appliedCount }} · Thất bại
                {{ batch.failedCount }} / {{ batch.queuedCount }} mục
                <span
                  v-if="batch.completedAt"
                  class="block text-xs text-muted"
                >
                  Kết thúc {{ formatDateTime(batch.completedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ BATCH_STATUS_LABELS[batch.status] ?? batch.status }}
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="!isFinal(batch)"
                  class="flex items-end justify-end gap-2"
                >
                  <UFormField label="Đã áp dụng">
                    <UInput
                      v-model.number="outcomeApplied[batch.id]"
                      type="number"
                      min="0"
                      :max="batch.queuedCount"
                      class="w-24"
                    />
                  </UFormField>
                  <UFormField label="Thất bại">
                    <UInput
                      v-model.number="outcomeFailed[batch.id]"
                      type="number"
                      min="0"
                      :max="batch.queuedCount"
                      class="w-24"
                    />
                  </UFormField>
                  <UButton
                    size="sm"
                    icon="i-lucide-refresh-cw"
                    :loading="busy === `outcome-${batch.id}`"
                    @click="reportOutcome(batch)"
                  >
                    Báo kết quả
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">
                  Đã kết thúc
                </span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ batchesTotal }} lô</p>
        <UPagination
          v-model:page="batchesPage"
          :total="batchesTotal"
          :items-per-page="batchesPerPage"
        />
      </div>
    </section>
  </div>
</template>
