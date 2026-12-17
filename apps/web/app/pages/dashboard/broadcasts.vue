<script setup lang="ts">
import type { BroadcastReadReceipt, InboxBroadcast } from '@lms/api-client';

// Broadcast inbox (phase 5, issue #9, FR-COORD-SHIFT-03): urgent
// class broadcasts snapshotted to the caller as student, linked
// parent, teacher or assistant. Delivery is in-app only until the
// phase-9 notification channel (Zalo/SMS/push) exists. Opening an
// item marks it read; the backend keeps the first read time and
// only ever returns the caller's own recipient rows.
const api = useApi();
const toast = useToast();

const items = ref<InboxBroadcast[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const unreadOnly = ref(false);
const loading = ref(true);
const loadError = ref<string | null>(null);
const markingId = ref<string | null>(null);

const KIND_LABELS: Record<string, string> = {
  room_change: 'Đổi phòng học',
  online_link: 'Đổi link học trực tuyến',
  teacher_late: 'Giáo viên đến muộn',
  schedule_change: 'Đổi lịch học',
  general: 'Thông báo chung',
};
const RECIPIENT_LABELS: Record<string, string> = {
  student: 'Học viên của lớp',
  parent: 'Phụ huynh đã liên kết',
  teacher: 'Giáo viên của buổi',
  assistant: 'Trợ giảng của buổi',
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

async function loadInbox() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage),
    });
    if (unreadOnly.value) params.set('unreadOnly', 'true');
    const result = await api.getPage<InboxBroadcast>(
      `/api/v1/coordinator/broadcasts?${params.toString()}`,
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

async function markRead(item: InboxBroadcast) {
  if (item.readAt || markingId.value) return;
  markingId.value = item.id;
  try {
    const receipt = await api.put<BroadcastReadReceipt>(
      `/api/v1/coordinator/broadcasts/${item.id}/read`,
    );
    item.readAt = receipt.readAt;
    if (unreadOnly.value) await loadInbox();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    markingId.value = null;
  }
}

watch(page, loadInbox);
watch(unreadOnly, () => {
  page.value = 1;
  void loadInbox();
});
onMounted(loadInbox);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Thông báo lớp học</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Thông báo khẩn của các buổi học gửi tới bạn trong ứng dụng. Bấm “Đánh dấu đã đọc” sau khi
        xem để trung tâm biết bạn đã nhận được tin.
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
        <UButton size="sm" variant="soft" @click="loadInbox">Thử lại</UButton>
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
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadInbox">
        Làm mới
      </UButton>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-20" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-megaphone" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">
          {{ unreadOnly ? 'Không còn thông báo chưa đọc' : 'Chưa có thông báo lớp học nào' }}
        </p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Khi trung tâm phát thông báo khẩn cho buổi học của bạn, tin sẽ hiện ở đây.
        </p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-3">
        <li v-for="item in items" :key="item.id">
          <UCard :class="item.readAt ? '' : 'ring-1 ring-warning-400 dark:ring-warning-600'">
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <UBadge color="warning" variant="soft">
                    {{ KIND_LABELS[item.kind] ?? item.kind }}
                  </UBadge>
                  <UBadge v-if="!item.readAt" color="error" variant="soft">Chưa đọc</UBadge>
                  <span class="font-medium">{{ item.title }}</span>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  {{ item.classCode }} — {{ item.className }} · buổi
                  {{ formatDateTime(item.sessionStartsAt) }} · gửi
                  {{ formatDateTime(item.createdAt) }} bởi {{ item.senderName }} · bạn nhận với
                  tư cách {{ RECIPIENT_LABELS[item.recipientKind] ?? item.recipientKind }}
                </p>
                <p class="mt-2 text-sm whitespace-pre-line">{{ item.message }}</p>
              </div>
              <UButton
                v-if="!item.readAt"
                size="sm"
                variant="soft"
                icon="i-lucide-check"
                :loading="markingId === item.id"
                @click="markRead(item)"
              >
                Đánh dấu đã đọc
              </UButton>
              <span v-else class="text-sm text-neutral-500 dark:text-neutral-400">
                Đã đọc {{ formatDateTime(item.readAt) }}
              </span>
            </div>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>
  </div>
</template>
