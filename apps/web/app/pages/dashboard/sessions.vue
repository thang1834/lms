<script setup lang="ts">
import type { DeviceSession } from '@lms/api-client';

// Own device sessions (one per device type), newest first, server
// pagination at the LMS default of 20 rows per page.
const api = useApi();
const toast = useToast();
const sessions = ref<DeviceSession[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const loading = ref(true);
const loadError = ref<string | null>(null);
const revokingId = ref<string | null>(null);

const DEVICE_LABELS: Record<string, string> = {
  pc: 'Máy tính',
  mobile: 'Điện thoại',
  tablet: 'Máy tính bảng',
};
const STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  expired: 'Đã hết hạn',
  revoked: 'Đã thu hồi',
};

function formatDate(value: string): string {
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    const result = await api.getPage<DeviceSession>(
      `/api/v1/auth/sessions?page=${page.value}&perPage=${perPage}`,
    );
    sessions.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function revoke(session: DeviceSession) {
  revokingId.value = session.id;
  try {
    await api.delete(`/api/v1/auth/sessions/${session.id}`);
    toast.add({ title: 'Đã thu hồi phiên đăng nhập.', color: 'success' });
    await load();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    revokingId.value = null;
  }
}

watch(page, load);
onMounted(load);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Phiên đăng nhập</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Mỗi loại thiết bị chỉ giữ một phiên. Thu hồi phiên lạ để bảo vệ tài khoản.
      </p>
    </div>

    <div v-if="loading" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UAlert
      v-else-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    />
    <UCard v-else-if="sessions.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-inbox" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Chưa có phiên đăng nhập nào</p>
      </div>
    </UCard>
    <template v-else>
      <UCard :ui="{ body: 'p-0 sm:p-0' }">
        <ul class="divide-y divide-neutral-200 dark:divide-neutral-800">
          <li
            v-for="session in sessions"
            :key="session.id"
            class="flex flex-wrap items-center justify-between gap-3 px-4 py-3 sm:px-6"
          >
            <div>
              <p class="font-medium">
                {{ DEVICE_LABELS[session.deviceType] ?? session.deviceType }}
                <UBadge v-if="session.current" color="primary" variant="subtle" class="ml-1">
                  Thiết bị này
                </UBadge>
              </p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ STATUS_LABELS[session.status] ?? session.status }} · Đăng nhập
                {{ formatDate(session.createdAt) }} · Hết hạn
                {{ formatDate(session.expiresAt) }}
              </p>
            </div>
            <UButton
              v-if="session.status === 'active' && !session.current"
              color="error"
              variant="soft"
              size="sm"
              :loading="revokingId === session.id"
              @click="revoke(session)"
            >
              Thu hồi
            </UButton>
          </li>
        </ul>
      </UCard>
      <div class="flex items-center justify-between">
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Tổng {{ total }} phiên · Trang {{ page }}
        </p>
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>
  </div>
</template>
