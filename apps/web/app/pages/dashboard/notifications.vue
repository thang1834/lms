<script setup lang="ts">
import type {
  AppNotification,
  NotificationCategory,
  NotificationChannel,
  NotificationOutboxEntry,
  NotificationPreference,
  NotificationTemplate,
  SendNotificationResult,
} from '@lms/api-client';

// Notification center (phase 9, issue #13): unified in-app
// inbox and per-category channel preferences for every role;
// template management, sending and the external-delivery
// outbox for staff. External channels only queue in the
// outbox in this slice — provider workers (Zalo/email/SMS/
// push) land later, so nothing here claims a message was
// delivered outside the app.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();
const notificationsStore = useNotificationsStore();

const canManageTemplates = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const canSend = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'].some((role) =>
    auth.roles.includes(role),
  ),
);
const canSeeOutbox = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);

const CATEGORY_LABELS: Record<NotificationCategory, string> = {
  GENERAL: 'Chung',
  SCHEDULE: 'Lịch học',
  ATTENDANCE: 'Điểm danh',
  LEARNING: 'Học tập',
  BILLING: 'Học phí',
  SYSTEM: 'Hệ thống',
};
const CHANNEL_LABELS: Record<NotificationChannel, string> = {
  IN_APP: 'Trong ứng dụng',
  EMAIL: 'Email',
  ZALO: 'Zalo',
  SMS: 'SMS',
  PUSH: 'Đẩy (push)',
};
const categoryItems = Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
  value: value as NotificationCategory,
  label,
}));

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

// --- Inbox -------------------------------------------------
const items = ref<AppNotification[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const unreadOnly = ref(false);
const loading = ref(true);
const loadError = ref<string | null>(null);
const markingId = ref<string | null>(null);
const markingAll = ref(false);

async function loadInbox(silent = false) {
  if (!silent) loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage),
    });
    if (unreadOnly.value) params.set('unreadOnly', 'true');
    const result = await api.getPage<AppNotification>(
      `/api/v1/notifications?${params.toString()}`,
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

async function markRead(item: AppNotification) {
  if (item.isRead || markingId.value) return;
  markingId.value = item.id;
  try {
    const updated = await api.put<AppNotification>(`/api/v1/notifications/${item.id}/read`);
    item.isRead = updated.isRead;
    item.readAt = updated.readAt;
    void notificationsStore.refreshUnreadCount();
    if (unreadOnly.value) await loadInbox();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    markingId.value = null;
  }
}

async function markAllRead() {
  markingAll.value = true;
  try {
    const result = await api.put<{ markedCount: number }>('/api/v1/notifications/read-all');
    toast.add({
      title: `Đã đánh dấu ${result.markedCount} thông báo là đã đọc.`,
      color: 'success',
    });
    void notificationsStore.refreshUnreadCount();
    await loadInbox();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    markingAll.value = false;
  }
}

// --- Preferences -------------------------------------------
const preferences = ref<NotificationPreference[]>([]);
const savingPreferences = ref(false);

async function loadPreferences() {
  try {
    preferences.value = await api.get<NotificationPreference[]>(
      '/api/v1/notifications/preferences',
    );
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

async function savePreferences() {
  savingPreferences.value = true;
  try {
    preferences.value = await api.put<NotificationPreference[]>(
      '/api/v1/notifications/preferences',
      { preferences: preferences.value },
    );
    toast.add({ title: 'Đã lưu sở thích nhận thông báo.', color: 'success' });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingPreferences.value = false;
  }
}

// --- Templates, sending, outbox (staff) --------------------
const templates = ref<NotificationTemplate[]>([]);
const templateForm = reactive({
  code: '',
  name: '',
  category: 'GENERAL' as NotificationCategory,
  titleTemplate: '',
  bodyTemplate: '',
  channels: ['IN_APP'] as NotificationChannel[],
});
const creatingTemplate = ref(false);

async function loadTemplates() {
  if (!canManageTemplates.value) return;
  try {
    const result = await api.getPage<NotificationTemplate>(
      '/api/v1/notification-templates?page=1&perPage=100',
    );
    templates.value = result.items;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

async function createTemplate() {
  creatingTemplate.value = true;
  try {
    await api.post<NotificationTemplate>('/api/v1/notification-templates', {
      code: templateForm.code,
      name: templateForm.name,
      category: templateForm.category,
      titleTemplate: templateForm.titleTemplate,
      bodyTemplate: templateForm.bodyTemplate,
      defaultChannels: templateForm.channels,
      isActive: true,
    });
    toast.add({ title: 'Đã tạo mẫu thông báo.', color: 'success' });
    templateForm.code = '';
    templateForm.name = '';
    templateForm.titleTemplate = '';
    templateForm.bodyTemplate = '';
    await loadTemplates();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    creatingTemplate.value = false;
  }
}

const sendForm = reactive({
  title: '',
  body: '',
  category: 'GENERAL' as NotificationCategory,
  recipientIds: '',
  channels: ['IN_APP'] as NotificationChannel[],
});
const sending = ref(false);
const lastSend = ref<SendNotificationResult | null>(null);

async function sendNotification() {
  const recipientUserIds = sendForm.recipientIds
    .split(/[\s,;]+/)
    .map((value) => value.trim())
    .filter(Boolean);
  sending.value = true;
  try {
    lastSend.value = await api.post<SendNotificationResult>('/api/v1/notifications/send', {
      title: sendForm.title,
      body: sendForm.body,
      category: sendForm.category,
      channels: sendForm.channels,
      recipientUserIds,
    });
    toast.add({
      title: `Đã gửi tới ${lastSend.value.inboxCount} hộp thư, xếp hàng ${lastSend.value.queuedCount} lượt gửi ngoài, bỏ qua ${lastSend.value.skippedCount} người đã tắt kênh.`,
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    sending.value = false;
  }
}

const outbox = ref<NotificationOutboxEntry[]>([]);
const retryingId = ref<string | null>(null);

async function loadOutbox() {
  if (!canSeeOutbox.value) return;
  try {
    const result = await api.getPage<NotificationOutboxEntry>(
      '/api/v1/notifications/outbox?page=1&perPage=20',
    );
    outbox.value = result.items;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

async function retryOutbox(entry: NotificationOutboxEntry) {
  retryingId.value = entry.id;
  try {
    const updated = await api.put<NotificationOutboxEntry>(
      `/api/v1/notifications/outbox/${entry.id}/retry`,
    );
    entry.status = updated.status;
    entry.lastError = updated.lastError;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    retryingId.value = null;
  }
}

function toggleChannel(list: NotificationChannel[], channel: NotificationChannel) {
  const index = list.indexOf(channel);
  if (index >= 0) list.splice(index, 1);
  else list.push(channel);
}

watch(page, () => loadInbox());
// Real-time push (feature 98): a notification created or read
// in another tab/device reloads the inbox silently; when the
// socket is down the page simply behaves as before.
watch(
  () => notificationsStore.revision,
  () => {
    void loadInbox(true);
  },
);
watch(unreadOnly, () => {
  page.value = 1;
  void loadInbox();
});
onMounted(() => {
  void loadInbox();
  void loadPreferences();
  void loadTemplates();
  void loadOutbox();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Thông báo</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Hộp thư thông báo trong ứng dụng của bạn.
        <span v-if="notificationsStore.connected">
          Đang kết nối thời gian thực: thông báo mới hiện ngay không cần tải lại trang.
        </span>
        <span v-else>
          Mất kết nối thời gian thực: hộp thư tự cập nhật định kỳ, tải lại trang để xem ngay.
        </span>
        Kênh Zalo/Email/SMS/push hiện mới xếp hàng chờ gửi, chưa gửi ra ngoài.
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
        <UButton size="sm" variant="soft" @click="() => loadInbox()">Thử lại</UButton>
      </template>
    </UAlert>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Lọc">
        <USelect
          v-model="unreadOnly"
          :items="[
            { label: 'Tất cả thông báo', value: false },
            { label: 'Chỉ chưa đọc', value: true },
          ]"
          class="w-52"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="() => loadInbox()">
        Làm mới
      </UButton>
      <UButton
        icon="i-lucide-check-check"
        variant="soft"
        :loading="markingAll"
        @click="markAllRead"
      >
        Đánh dấu tất cả đã đọc
      </UButton>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-20" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-bell" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">
          {{ unreadOnly ? 'Không còn thông báo chưa đọc' : 'Chưa có thông báo nào' }}
        </p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Thông báo trung tâm gửi tới bạn sẽ hiện ở đây.
        </p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-3">
        <li v-for="item in items" :key="item.id">
          <UCard :class="item.isRead ? '' : 'ring-1 ring-warning-400 dark:ring-warning-600'">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <UBadge color="neutral" variant="soft">
                    {{ CATEGORY_LABELS[item.category] ?? item.category }}
                  </UBadge>
                  <UBadge v-if="!item.isRead" color="error" variant="soft">Chưa đọc</UBadge>
                  <span class="font-medium">{{ item.title }}</span>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  {{ formatDateTime(item.createdAt) }}
                  <template v-if="item.senderName">· gửi bởi {{ item.senderName }}</template>
                </p>
                <p class="mt-2 text-sm whitespace-pre-line">{{ item.body }}</p>
                <NuxtLink
                  v-if="item.linkPath"
                  :to="item.linkPath"
                  class="mt-2 inline-block text-sm text-primary-600 hover:underline dark:text-primary-400"
                >
                  Mở nội dung liên quan
                </NuxtLink>
              </div>
              <UButton
                v-if="!item.isRead"
                size="sm"
                variant="soft"
                icon="i-lucide-check"
                :loading="markingId === item.id"
                @click="markRead(item)"
              >
                Đánh dấu đã đọc
              </UButton>
            </div>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Sở thích nhận thông báo</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Chọn kênh nhận theo từng nhóm thông báo. SMS mặc định tắt vì tốn phí từng tin.
        </p>
      </template>
      <div class="space-y-3">
        <div
          v-for="preference in preferences"
          :key="preference.category"
          class="flex flex-wrap items-center gap-x-5 gap-y-2"
        >
          <span class="w-28 font-medium">
            {{ CATEGORY_LABELS[preference.category] ?? preference.category }}
          </span>
          <UCheckbox v-model="preference.inAppEnabled" label="Trong ứng dụng" />
          <UCheckbox v-model="preference.emailEnabled" label="Email" />
          <UCheckbox v-model="preference.zaloEnabled" label="Zalo" />
          <UCheckbox v-model="preference.smsEnabled" label="SMS" />
          <UCheckbox v-model="preference.pushEnabled" label="Đẩy (push)" />
        </div>
        <UButton :loading="savingPreferences" @click="savePreferences">Lưu sở thích</UButton>
      </div>
    </UCard>

    <UCard v-if="canSend">
      <template #header>
        <h2 class="font-semibold">Gửi thông báo</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Nhập mã người dùng (UUID) của người nhận, cách nhau bằng dấu phẩy hoặc xuống dòng, tối
          đa 200 người. Giáo viên chỉ gửi được cho học viên lớp mình dạy và phụ huynh đã liên kết.
        </p>
      </template>
      <div class="space-y-3">
        <UFormField label="Tiêu đề">
          <UInput v-model="sendForm.title" class="w-full" maxlength="200" />
        </UFormField>
        <UFormField label="Nội dung">
          <UTextarea v-model="sendForm.body" class="w-full" :rows="4" maxlength="4000" />
        </UFormField>
        <UFormField label="Nhóm thông báo">
          <USelect v-model="sendForm.category" :items="categoryItems" class="w-52" />
        </UFormField>
        <UFormField label="Kênh gửi">
          <div class="flex flex-wrap gap-x-5 gap-y-2">
            <UCheckbox
              v-for="(label, channel) in CHANNEL_LABELS"
              :key="channel"
              :model-value="sendForm.channels.includes(channel)"
              :label="label"
              @update:model-value="toggleChannel(sendForm.channels, channel)"
            />
          </div>
        </UFormField>
        <UFormField label="Người nhận (UUID)">
          <UTextarea v-model="sendForm.recipientIds" class="w-full" :rows="3" />
        </UFormField>
        <UButton icon="i-lucide-send" :loading="sending" @click="sendNotification">
          Gửi thông báo
        </UButton>
      </div>
    </UCard>

    <UCard v-if="canManageTemplates">
      <template #header>
        <h2 class="font-semibold">Mẫu thông báo</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Mẫu dùng biến dạng <code v-pre>{{tenBien}}</code> được thay khi gửi. Hiện có
          {{ templates.length }} mẫu.
        </p>
      </template>
      <ul v-if="templates.length" class="mb-4 space-y-2">
        <li v-for="template in templates" :key="template.id" class="text-sm">
          <UBadge color="neutral" variant="soft">{{ template.code }}</UBadge>
          <span class="ml-2 font-medium">{{ template.name }}</span>
          <span class="text-neutral-500 dark:text-neutral-400">
            · {{ CATEGORY_LABELS[template.category] ?? template.category }} ·
            {{ template.defaultChannels.map((channel) => CHANNEL_LABELS[channel]).join(', ') }}
            <template v-if="!template.isActive">· đang tắt</template>
          </span>
        </li>
      </ul>
      <div class="space-y-3">
        <div class="grid gap-3 md:grid-cols-2">
          <UFormField label="Mã mẫu">
            <UInput v-model="templateForm.code" class="w-full" placeholder="NHAC-LICH-HOC" />
          </UFormField>
          <UFormField label="Tên mẫu">
            <UInput v-model="templateForm.name" class="w-full" />
          </UFormField>
        </div>
        <UFormField label="Nhóm thông báo">
          <USelect v-model="templateForm.category" :items="categoryItems" class="w-52" />
        </UFormField>
        <UFormField label="Tiêu đề mẫu">
          <UInput v-model="templateForm.titleTemplate" class="w-full" maxlength="200" />
        </UFormField>
        <UFormField label="Nội dung mẫu">
          <UTextarea v-model="templateForm.bodyTemplate" class="w-full" :rows="4" maxlength="4000" />
        </UFormField>
        <UFormField label="Kênh mặc định">
          <div class="flex flex-wrap gap-x-5 gap-y-2">
            <UCheckbox
              v-for="(label, channel) in CHANNEL_LABELS"
              :key="channel"
              :model-value="templateForm.channels.includes(channel)"
              :label="label"
              @update:model-value="toggleChannel(templateForm.channels, channel)"
            />
          </div>
        </UFormField>
        <UButton icon="i-lucide-plus" :loading="creatingTemplate" @click="createTemplate">
          Tạo mẫu
        </UButton>
      </div>
    </UCard>

    <UCard v-if="canSeeOutbox">
      <template #header>
        <h2 class="font-semibold">Hàng đợi gửi ra ngoài</h2>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Lượt gửi Email/Zalo/SMS/push đang chờ nhà cung cấp; giai đoạn này chưa gửi thật ra ngoài.
        </p>
      </template>
      <p v-if="outbox.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
        Chưa có lượt gửi nào trong hàng đợi.
      </p>
      <ul v-else class="space-y-2">
        <li
          v-for="entry in outbox"
          :key="entry.id"
          class="flex flex-wrap items-center justify-between gap-3 text-sm"
        >
          <span>
            <UBadge color="neutral" variant="soft">{{ CHANNEL_LABELS[entry.channel] }}</UBadge>
            <UBadge color="warning" variant="soft" class="ml-2">{{ entry.status }}</UBadge>
            <span class="ml-2 font-medium">{{ entry.title }}</span>
            <span class="text-neutral-500 dark:text-neutral-400">
              · {{ entry.recipientName }} · {{ formatDateTime(entry.createdAt) }}
            </span>
          </span>
          <UButton
            v-if="entry.status === 'FAILED' || entry.status === 'QUEUED'"
            size="sm"
            variant="soft"
            icon="i-lucide-rotate-ccw"
            :loading="retryingId === entry.id"
            @click="retryOutbox(entry)"
          >
            Xếp hàng lại
          </UButton>
        </li>
      </ul>
    </UCard>
  </div>
</template>
