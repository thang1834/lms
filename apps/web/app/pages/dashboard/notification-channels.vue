<script setup lang="ts">
import type {
  NotificationChannelConfig,
  NotificationChannelRoute,
  NotificationChannelTestRun,
  NotificationChannelsSummary,
} from '@lms/api-client';

// Notification channel configuration,
// routing and internal test registry
// (feature 35): per-center Zalo OA/SMS/email
// channel configurations with a
// draft/ready/disabled lifecycle, a
// configuration reference name (never a
// secret value), quiet hours and message
// limits; routing rules by notification
// category; internal dry-run tests against
// the existing outbox. This page calls no
// provider and sends nothing externally;
// templates, inbox, preferences and the
// outbox queue stay on the notifications
// page. The backend stays the gate
// (permissions, lifecycle, routing rules).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const KIND_LABELS: Record<string, string> = {
  zalo_oa: 'Zalo OA',
  sms: 'SMS',
  email: 'Email',
};
const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  ready: 'Sẵn sàng',
  disabled: 'Đã tắt',
};
const CATEGORY_LABELS: Record<string, string> = {
  GENERAL: 'Chung',
  SCHEDULE: 'Lịch học',
  ATTENDANCE: 'Điểm danh',
  LEARNING: 'Học tập',
  BILLING: 'Học phí',
  SYSTEM: 'Hệ thống',
};
const OUTCOME_LABELS: Record<string, string> = {
  passed: 'Đạt',
  blocked: 'Bị chặn',
};
const REASON_LABELS: Record<string, string> = {
  channel_not_ready: 'kênh chưa sẵn sàng',
  route_missing_or_disabled: 'chưa có định tuyến đang bật cho nhóm này',
  quiet_hours_active: 'đang trong giờ yên lặng',
  daily_limit_reached: 'đã chạm hạn mức ngày',
  per_minute_limit_reached: 'đã chạm hạn mức phút',
  outbox_channel_mismatch: 'lượt outbox không thuộc loại kênh này',
  outbox_not_queued: 'lượt outbox không còn ở trạng thái chờ',
};

const summary = ref<NotificationChannelsSummary | null>(null);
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

const channels = useTable<NotificationChannelConfig>();
const routes = useTable<NotificationChannelRoute>();
const testRuns = useTable<NotificationChannelTestRun>();

const channelCode = ref('');
const channelDisplayName = ref('');
const channelKind = ref('zalo_oa');
const channelSenderLabel = ref('');
const channelConfigReference = ref('');
const channelQuietStart = ref('');
const channelQuietEnd = ref('');
const channelDailyLimit = ref('');
const channelPerMinuteLimit = ref('');
const channelDescription = ref('');
const editingChannelId = ref<string | null>(null);

const routeChannelId = ref('');
const routeCategory = ref('SCHEDULE');
const routePriority = ref('100');
const routeEnabled = ref(true);
const editingRouteId = ref<string | null>(null);

const testChannelId = ref('');
const testCategory = ref('SCHEDULE');
const testOutboxId = ref('');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function channelOptions() {
  return channels.items.value.map((channel) => ({
    label: `${KIND_LABELS[channel.channelKind] ?? channel.channelKind} · ${channel.displayName} (${STATUS_LABELS[channel.status] ?? channel.status})`,
    value: channel.id,
  }));
}

async function loadSummary() {
  try {
    summary.value = await api.get<NotificationChannelsSummary>(
      '/api/v1/notification-channels/summary',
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

const loadChannels = () =>
  loadTable(
    channels,
    '/api/v1/notification-channels',
    channels.status.value === 'all'
      ? undefined
      : { status: channels.status.value },
  );

const loadRoutes = () => loadTable(routes, '/api/v1/notification-channel-routes');

const loadTestRuns = () =>
  loadTable(
    testRuns,
    '/api/v1/notification-channel-test-runs',
    testRuns.status.value === 'all'
      ? undefined
      : { outcome: testRuns.status.value },
  );

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadChannels(),
    loadRoutes(),
    loadTestRuns(),
  ]);
  if (!routeChannelId.value && channels.items.value.length) {
    routeChannelId.value = channels.items.value[0]?.id ?? '';
  }
  if (!testChannelId.value && channels.items.value.length) {
    testChannelId.value = channels.items.value[0]?.id ?? '';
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

function resetChannelForm() {
  editingChannelId.value = null;
  channelCode.value = '';
  channelDisplayName.value = '';
  channelKind.value = 'zalo_oa';
  channelSenderLabel.value = '';
  channelConfigReference.value = '';
  channelQuietStart.value = '';
  channelQuietEnd.value = '';
  channelDailyLimit.value = '';
  channelPerMinuteLimit.value = '';
  channelDescription.value = '';
}

function editChannel(channel: NotificationChannelConfig) {
  editingChannelId.value = channel.id;
  channelCode.value = channel.code;
  channelDisplayName.value = channel.displayName;
  channelKind.value = channel.channelKind;
  channelSenderLabel.value = channel.senderLabel ?? '';
  channelConfigReference.value = channel.configReference ?? '';
  channelQuietStart.value = channel.quietHoursStart ?? '';
  channelQuietEnd.value = channel.quietHoursEnd ?? '';
  channelDailyLimit.value =
    channel.dailyMessageLimit == null
      ? ''
      : String(channel.dailyMessageLimit);
  channelPerMinuteLimit.value =
    channel.perMinuteLimit == null ? '' : String(channel.perMinuteLimit);
  channelDescription.value = channel.description ?? '';
}

const saveChannel = () =>
  run(
    'save-channel',
    async () => {
      const body = {
        code: channelCode.value.trim(),
        displayName: channelDisplayName.value.trim(),
        channelKind: channelKind.value,
        senderLabel: channelSenderLabel.value.trim() || undefined,
        configReference: channelConfigReference.value.trim() || undefined,
        quietHoursStart: channelQuietStart.value.trim() || undefined,
        quietHoursEnd: channelQuietEnd.value.trim() || undefined,
        dailyMessageLimit: channelDailyLimit.value.trim()
          ? Number(channelDailyLimit.value)
          : undefined,
        perMinuteLimit: channelPerMinuteLimit.value.trim()
          ? Number(channelPerMinuteLimit.value)
          : undefined,
        description: channelDescription.value.trim() || undefined,
      };
      if (editingChannelId.value) {
        await api.put<NotificationChannelConfig>(
          `/api/v1/notification-channels/${editingChannelId.value}`,
          body,
        );
      } else {
        const created = await api.post<NotificationChannelConfig>(
          '/api/v1/notification-channels',
          body,
        );
        routeChannelId.value = created.id;
        testChannelId.value = created.id;
      }
      resetChannelForm();
    },
    'Đã lưu cấu hình kênh.',
  );

const channelAction = (channel: NotificationChannelConfig, action: string) =>
  run(
    `${action}-channel-${channel.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<NotificationChannelConfig>(
          `/api/v1/notification-channels/${channel.id}`,
        );
      } else {
        await api.post<NotificationChannelConfig>(
          `/api/v1/notification-channels/${channel.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật kênh thông báo.',
  );

function resetRouteForm() {
  editingRouteId.value = null;
  routeCategory.value = 'SCHEDULE';
  routePriority.value = '100';
  routeEnabled.value = true;
}

function editRoute(route: NotificationChannelRoute) {
  editingRouteId.value = route.id;
  routeChannelId.value = route.channelConfigId;
  routeCategory.value = route.category;
  routePriority.value = String(route.priority);
  routeEnabled.value = route.isEnabled;
}

const saveRoute = () =>
  run(
    'save-route',
    async () => {
      const body = {
        channelConfigId: routeChannelId.value,
        category: routeCategory.value,
        priority: Number(routePriority.value),
        isEnabled: routeEnabled.value,
      };
      if (editingRouteId.value) {
        await api.put<NotificationChannelRoute>(
          `/api/v1/notification-channel-routes/${editingRouteId.value}`,
          body,
        );
      } else {
        await api.post<NotificationChannelRoute>(
          '/api/v1/notification-channel-routes',
          body,
        );
      }
      resetRouteForm();
    },
    'Đã lưu quy tắc định tuyến.',
  );

const deleteRoute = (route: NotificationChannelRoute) =>
  run(
    `delete-route-${route.id}`,
    async () => {
      await api.delete<NotificationChannelRoute>(
        `/api/v1/notification-channel-routes/${route.id}`,
      );
    },
    'Đã xoá quy tắc định tuyến.',
  );

const runTest = () =>
  run(
    'run-test',
    async () => {
      const result = await api.post<NotificationChannelTestRun>(
        `/api/v1/notification-channels/${testChannelId.value}/test`,
        {
          category: testOutboxId.value.trim()
            ? undefined
            : testCategory.value,
          outboxId: testOutboxId.value.trim() || undefined,
        },
      );
      if (result.outcome !== 'passed') {
        throw new Error(
          `Thử nội bộ bị chặn: ${result.reasonCodes
            .map((code) => REASON_LABELS[code] ?? code)
            .join(', ')}. Lượt thử đã được ghi lại, không có tin nào được gửi ra ngoài.`,
        );
      }
    },
    'Thử nội bộ đạt: kênh sẵn sàng nhận định tuyến này. Không có tin nào được gửi ra ngoài.',
  );

watch([channels.page, channels.perPage, channels.status], loadChannels);
watch([routes.page, routes.perPage], loadRoutes);
watch([testRuns.page, testRuns.perPage, testRuns.status], loadTestRuns);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Kênh Zalo OA · SMS · Email</h1>
      <p class="text-sm text-muted">
        Sổ cấu hình kênh theo trung tâm: loại kênh, trạng thái
        nháp/sẵn sàng/đã tắt, nhãn người gửi, tên tham chiếu cấu hình (chỉ
        khai tên biến môi trường/khoá vault — không bao giờ khai token, mật
        khẩu hay giá trị bí mật), giờ yên lặng và hạn mức ngày/phút. Quy tắc
        định tuyến gán từng nhóm thông báo tới một kênh theo ưu tiên; thử nội
        bộ đánh giá một nhóm hoặc một lượt outbox đang chờ mà không gửi thật,
        không gọi nhà cung cấp và không đổi trạng thái outbox. Mẫu tin, hộp
        thư, sở thích kênh và hàng đợi gửi vẫn ở trang Thông báo.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Kênh sẵn sàng / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.channelsReady }} / {{ summary.channelsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.channelsDraft }} · đã tắt
          {{ summary.channelsDisabled }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sẵn sàng theo loại kênh</p>
        <p class="text-2xl font-bold">
          {{ summary.channelsZaloOaReady }} ·
          {{ summary.channelsSmsReady }} ·
          {{ summary.channelsEmailReady }}
        </p>
        <span class="block text-xs text-muted">Zalo OA · SMS · Email</span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Định tuyến đang bật</p>
        <p class="text-2xl font-bold">
          {{ summary.routesEnabled }} / {{ summary.routesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Outbox Zalo/SMS/email đang chờ: {{ summary.outboxQueued }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Thử nội bộ đạt</p>
        <p class="text-2xl font-bold">
          {{ summary.testRunsPassed }} / {{ summary.testRunsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Bị chặn {{ summary.testRunsBlocked }} lượt
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Cấu hình kênh</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã kênh">
          <UInput
            v-model="channelCode"
            class="w-44"
            placeholder="Ví dụ: zalo-oa-chinh"
          />
        </UFormField>
        <UFormField label="Tên hiển thị">
          <UInput
            v-model="channelDisplayName"
            class="w-56"
            placeholder="Ví dụ: Zalo OA chính"
          />
        </UFormField>
        <UFormField label="Loại kênh">
          <USelect
            v-model="channelKind"
            :items="
              Object.entries(KIND_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Nhãn người gửi">
          <UInput
            v-model="channelSenderLabel"
            class="w-52"
            placeholder="Ví dụ: Tên OA / brandname SMS / tên gửi email"
          />
        </UFormField>
        <UFormField label="Tên tham chiếu cấu hình">
          <UInput
            v-model="channelConfigReference"
            class="w-64"
            placeholder="Ví dụ: ZALO_OA_CREDENTIALS (chỉ tên, không khai secret)"
          />
        </UFormField>
        <UFormField label="Giờ yên lặng từ">
          <UInput v-model="channelQuietStart" type="time" class="w-36" />
        </UFormField>
        <UFormField label="Giờ yên lặng đến">
          <UInput v-model="channelQuietEnd" type="time" class="w-36" />
        </UFormField>
        <UFormField label="Hạn mức tin/ngày">
          <UInput
            v-model="channelDailyLimit"
            type="number"
            class="w-40"
            placeholder="Để trống = không giới hạn"
          />
        </UFormField>
        <UFormField label="Hạn mức tin/phút">
          <UInput
            v-model="channelPerMinuteLimit"
            type="number"
            class="w-40"
            placeholder="Để trống = không giới hạn"
          />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="channelDescription"
            class="w-56"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-send"
          :loading="busy === 'save-channel'"
          @click="saveChannel"
        >
          {{ editingChannelId ? 'Lưu kênh' : 'Thêm kênh' }}
        </UButton>
        <UButton
          v-if="editingChannelId"
          variant="soft"
          color="neutral"
          @click="resetChannelForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="channels.error.value"
        color="error"
        variant="soft"
        :title="channels.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadChannels }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái kênh">
          <USelect
            v-model="channels.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <USelect
          v-model="channels.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="channels.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!channels.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có kênh Zalo OA/SMS/email nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Kênh</th>
              <th class="px-4 py-3">Giờ yên lặng · Hạn mức · Định tuyến</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="channel in channels.items.value"
              :key="channel.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ channel.displayName }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[channel.channelKind] ?? channel.channelKind }}
                  · {{ channel.code }}
                  <template v-if="channel.senderLabel">
                    · gửi từ {{ channel.senderLabel }}
                  </template>
                  <template v-if="channel.createdByName">
                    · tạo bởi {{ channel.createdByName }}
                  </template>
                </span>
                <span class="block text-xs font-normal text-muted">
                  Tham chiếu cấu hình:
                  {{ channel.configReference ?? 'chưa khai' }}
                </span>
                <span
                  v-if="channel.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ channel.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span v-if="channel.quietHoursStart">
                  Yên lặng {{ channel.quietHoursStart }}–{{
                    channel.quietHoursEnd
                  }}
                </span>
                <span v-else>Không có giờ yên lặng</span>
                <span class="block text-xs text-muted">
                  Hạn mức ngày {{ channel.dailyMessageLimit ?? '∞' }} · phút
                  {{ channel.perMinuteLimit ?? '∞' }} · định tuyến bật
                  {{ channel.routesEnabled }}/{{ channel.routesTotal }}
                </span>
                <span class="block text-xs text-muted">
                  Thử nội bộ {{ channel.testRunsTotal }} lượt
                  <template v-if="channel.lastTestOutcome">
                    · gần nhất
                    {{
                      OUTCOME_LABELS[channel.lastTestOutcome] ??
                      channel.lastTestOutcome
                    }}
                    lúc {{ formatDateTime(channel.lastTestedAt) }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[channel.status] ?? channel.status }}
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <template v-if="canManage">
                    <UButton
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editChannel(channel)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="channel.status !== 'ready'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `activate-channel-${channel.id}`"
                      @click="channelAction(channel, 'activate')"
                    >
                      Kích hoạt
                    </UButton>
                    <UButton
                      v-if="channel.status === 'ready'"
                      size="xs"
                      variant="soft"
                      color="warning"
                      :loading="busy === `disable-channel-${channel.id}`"
                      @click="channelAction(channel, 'disable')"
                    >
                      Tắt kênh
                    </UButton>
                    <UButton
                      v-if="channel.status !== 'ready'"
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-channel-${channel.id}`"
                      @click="channelAction(channel, 'delete')"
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
        v-if="channels.total.value > channels.perPage.value"
        v-model:page="channels.page.value"
        :total="channels.total.value"
        :items-per-page="channels.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Định tuyến theo nhóm thông báo</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Kênh nhận định tuyến">
          <USelect
            v-model="routeChannelId"
            :items="channelOptions()"
            class="w-72"
          />
        </UFormField>
        <UFormField label="Nhóm thông báo">
          <USelect
            v-model="routeCategory"
            :items="
              Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-48"
          />
        </UFormField>
        <UFormField label="Ưu tiên (nhỏ hơn thắng)">
          <UInput v-model="routePriority" type="number" class="w-44" />
        </UFormField>
        <UFormField label="Đang bật">
          <USwitch v-model="routeEnabled" />
        </UFormField>
        <UButton
          icon="i-lucide-route"
          :loading="busy === 'save-route'"
          @click="saveRoute"
        >
          {{ editingRouteId ? 'Lưu định tuyến' : 'Thêm định tuyến' }}
        </UButton>
        <UButton
          v-if="editingRouteId"
          variant="soft"
          color="neutral"
          @click="resetRouteForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="routes.error.value"
        color="error"
        variant="soft"
        :title="routes.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRoutes }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <USelect
          v-model="routes.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="routes.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!routes.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có quy tắc định tuyến nào. Thêm kênh rồi gán nhóm thông báo tới
        kênh đó.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Nhóm thông báo</th>
              <th class="px-4 py-3">Kênh</th>
              <th class="px-4 py-3">Ưu tiên · Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="route in routes.items.value" :key="route.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ CATEGORY_LABELS[route.category] ?? route.category }}
              </td>
              <td class="px-4 py-3">
                {{ route.channelDisplayName ?? route.channelCode ?? '—' }}
                <span class="block text-xs text-muted">
                  {{ KIND_LABELS[route.channelKind] ?? route.channelKind }} ·
                  kênh
                  {{
                    STATUS_LABELS[route.channelStatus ?? ''] ??
                    route.channelStatus ??
                    '—'
                  }}
                </span>
              </td>
              <td class="px-4 py-3">
                Ưu tiên {{ route.priority }} ·
                {{ route.isEnabled ? 'đang bật' : 'đang tắt' }}
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <template v-if="canManage">
                    <UButton
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editRoute(route)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-route-${route.id}`"
                      @click="deleteRoute(route)"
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
        v-if="routes.total.value > routes.perPage.value"
        v-model:page="routes.page.value"
        :total="routes.total.value"
        :items-per-page="routes.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Thử gửi nội bộ (không gửi thật)</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Kênh cần thử">
          <USelect
            v-model="testChannelId"
            :items="channelOptions()"
            class="w-72"
          />
        </UFormField>
        <UFormField label="Nhóm thông báo">
          <USelect
            v-model="testCategory"
            :items="
              Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-48"
          />
        </UFormField>
        <UFormField label="Mã lượt outbox (tuỳ chọn, thay cho nhóm)">
          <UInput
            v-model="testOutboxId"
            class="w-72"
            placeholder="Dán id lượt chờ trong hàng đợi Thông báo"
          />
        </UFormField>
        <UButton
          icon="i-lucide-flask-conical"
          :loading="busy === 'run-test'"
          @click="runTest"
        >
          Thử nội bộ
        </UButton>
      </div>
      <UAlert
        v-if="testRuns.error.value"
        color="error"
        variant="soft"
        :title="testRuns.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadTestRuns }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Kết quả thử">
          <USelect
            v-model="testRuns.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(OUTCOME_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <USelect
          v-model="testRuns.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="testRuns.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!testRuns.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lượt thử nội bộ nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Kênh · Nhóm</th>
              <th class="px-4 py-3">Kết quả</th>
              <th class="px-4 py-3">Khối lượng outbox lúc thử</th>
              <th class="px-4 py-3">Thời điểm</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="runRow in testRuns.items.value" :key="runRow.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ runRow.channelDisplayName ?? runRow.channelCode ?? '—' }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[runRow.channelKind] ?? runRow.channelKind }} ·
                  nhóm
                  {{ CATEGORY_LABELS[runRow.category] ?? runRow.category }}
                  <template v-if="runRow.outboxId">
                    · theo lượt outbox
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ OUTCOME_LABELS[runRow.outcome] ?? runRow.outcome }}
                <span
                  v-if="runRow.reasonCodes.length"
                  class="block text-xs text-error"
                >
                  {{
                    runRow.reasonCodes
                      .map((code) => REASON_LABELS[code] ?? code)
                      .join(', ')
                  }}
                </span>
              </td>
              <td class="px-4 py-3">
                Hôm nay {{ runRow.dailyOutboxCount }} · phút gần nhất
                {{ runRow.perMinuteOutboxCount }}
                <span v-if="runRow.quietHoursActive" class="block text-xs text-muted">
                  Đang trong giờ yên lặng lúc thử
                </span>
              </td>
              <td class="px-4 py-3">
                {{ formatDateTime(runRow.evaluatedAt) }}
                <span v-if="runRow.createdByName" class="block text-xs text-muted">
                  bởi {{ runRow.createdByName }}
                </span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="testRuns.total.value > testRuns.perPage.value"
        v-model:page="testRuns.page.value"
        :total="testRuns.total.value"
        :items-per-page="testRuns.perPage.value"
      />
    </section>
  </div>
</template>
