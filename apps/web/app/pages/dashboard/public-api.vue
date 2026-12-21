<script setup lang="ts">
import type {
  ApiKey,
  IssuedApiKey,
  PublicApiSummary,
  RegisteredWebhookEndpoint,
  WebhookDelivery,
  WebhookEndpoint,
} from '@lms/api-client';

// Public API keys and outbound webhooks (feature
// 49): SUPER_ADMIN issues, rotates and revokes
// center API keys, registers HTTPS webhook
// endpoints and queues signed deliveries;
// ACADEMIC_MANAGER reads the registry. Full keys
// and signing secrets are shown exactly once.
// Nothing is sent to endpoints by this slice: the
// delivery queue records attempt outcomes until
// the delivery worker lands, and the backend
// stays the gate (permissions, scopes, event
// catalog, lifecycles).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(() => auth.roles.includes('SUPER_ADMIN'));

const SCOPE_OPTIONS = [
  { label: 'Đọc hồ sơ trung tâm (center:read)', value: 'center:read' },
  { label: 'Đọc học viên (students:read)', value: 'students:read' },
  { label: 'Đọc lớp học (classes:read)', value: 'classes:read' },
  { label: 'Đọc ghi danh (enrollments:read)', value: 'enrollments:read' },
  { label: 'Đọc học phí (billing:read)', value: 'billing:read' },
];
const EVENT_OPTIONS = [
  { label: 'Học viên mới (student.created)', value: 'student.created' },
  { label: 'Ghi danh mới (enrollment.created)', value: 'enrollment.created' },
  { label: 'Đã nhận thanh toán (payment.received)', value: 'payment.received' },
  {
    label: 'Buổi học kết thúc (class.session_completed)',
    value: 'class.session_completed',
  },
  { label: 'Chứng chỉ đã cấp (certificate.issued)', value: 'certificate.issued' },
  { label: 'Kiểm tra kết nối (test.ping)', value: 'test.ping' },
];
const KEY_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  revoked: 'Đã thu hồi',
  expired: 'Đã hết hạn',
};
const ENDPOINT_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  paused: 'Đang tạm dừng',
};
const DELIVERY_STATUS_LABELS: Record<string, string> = {
  queued: 'Đang xếp hàng',
  delivered: 'Đã gửi',
  failed: 'Thất bại',
  cancelled: 'Đã huỷ',
};

const summary = ref<PublicApiSummary | null>(null);
const busy = ref<string | null>(null);
const shownSecret = ref<{ title: string; secret: string } | null>(null);

const keys = ref<ApiKey[]>([]);
const keysTotal = ref(0);
const keysPage = ref(1);
const keysPerPage = ref(20);
const keysLoading = ref(true);
const keysError = ref<string | null>(null);
const keyStatusFilter = ref('all');
const keyName = ref('');
const keyScopes = ref<string[]>(['center:read']);
const keyExpiresInDays = ref<number | undefined>(undefined);

const endpoints = ref<WebhookEndpoint[]>([]);
const endpointsTotal = ref(0);
const endpointsPage = ref(1);
const endpointsPerPage = ref(20);
const endpointsLoading = ref(true);
const endpointsError = ref<string | null>(null);
const endpointStatusFilter = ref('all');
const endpointName = ref('');
const endpointUrl = ref('');
const endpointEvents = ref<string[]>(['test.ping']);

const deliveries = ref<WebhookDelivery[]>([]);
const deliveriesTotal = ref(0);
const deliveriesPage = ref(1);
const deliveriesPerPage = ref(20);
const deliveriesLoading = ref(true);
const deliveriesError = ref<string | null>(null);
const deliveryStatusFilter = ref('all');
const deliveryEndpointId = ref('');
const deliveryEventType = ref('test.ping');
const deliveryPayload = ref('{\n  "message": "Xin chào từ LMS"\n}');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<PublicApiSummary>('/api/v1/public-api/summary');
  } catch {
    summary.value = null;
  }
}

async function loadKeys() {
  keysLoading.value = true;
  keysError.value = null;
  const params = new URLSearchParams({
    page: String(keysPage.value),
    perPage: String(keysPerPage.value),
  });
  if (keyStatusFilter.value !== 'all') {
    params.set('status', keyStatusFilter.value);
  }
  try {
    const result = await api.getPage<ApiKey>(`/api/v1/public-api/api-keys?${params}`);
    keys.value = result.items;
    keysTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    keysError.value = errorMessage(error);
  } finally {
    keysLoading.value = false;
  }
}

async function loadEndpoints() {
  endpointsLoading.value = true;
  endpointsError.value = null;
  const params = new URLSearchParams({
    page: String(endpointsPage.value),
    perPage: String(endpointsPerPage.value),
  });
  if (endpointStatusFilter.value !== 'all') {
    params.set('status', endpointStatusFilter.value);
  }
  try {
    const result = await api.getPage<WebhookEndpoint>(
      `/api/v1/public-api/webhook-endpoints?${params}`,
    );
    endpoints.value = result.items;
    endpointsTotal.value = result.meta?.total ?? result.items.length;
    if (!deliveryEndpointId.value && result.items.length) {
      deliveryEndpointId.value = result.items[0]?.id ?? '';
    }
  } catch (error) {
    endpointsError.value = errorMessage(error);
  } finally {
    endpointsLoading.value = false;
  }
}

async function loadDeliveries() {
  deliveriesLoading.value = true;
  deliveriesError.value = null;
  const params = new URLSearchParams({
    page: String(deliveriesPage.value),
    perPage: String(deliveriesPerPage.value),
  });
  if (deliveryStatusFilter.value !== 'all') {
    params.set('status', deliveryStatusFilter.value);
  }
  try {
    const result = await api.getPage<WebhookDelivery>(
      `/api/v1/public-api/webhook-deliveries?${params}`,
    );
    deliveries.value = result.items;
    deliveriesTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    deliveriesError.value = errorMessage(error);
  } finally {
    deliveriesLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadSummary(), loadKeys(), loadEndpoints(), loadDeliveries()]);
}

async function createKey() {
  busy.value = 'create-key';
  try {
    const issued = await api.post<IssuedApiKey>('/api/v1/public-api/api-keys', {
      name: keyName.value.trim(),
      scopes: keyScopes.value,
      expiresInDays: keyExpiresInDays.value || undefined,
    });
    shownSecret.value = {
      title: `Khoá API “${issued.apiKey.name}” — sao chép ngay, chỉ hiển thị một lần`,
      secret: issued.secret,
    };
    keyName.value = '';
    toast.add({ title: 'Đã cấp khoá API mới.', color: 'success' });
    await Promise.all([loadKeys(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function rotateKey(key: ApiKey) {
  busy.value = `rotate-key-${key.id}`;
  try {
    const issued = await api.post<IssuedApiKey>(
      `/api/v1/public-api/api-keys/${key.id}/rotate`,
      {},
    );
    shownSecret.value = {
      title: `Khoá API “${issued.apiKey.name}” đã xoay — khoá cũ ngừng hoạt động ngay`,
      secret: issued.secret,
    };
    toast.add({ title: 'Đã xoay khoá API.', color: 'success' });
    await loadKeys();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function revokeKey(key: ApiKey) {
  busy.value = `revoke-key-${key.id}`;
  try {
    await api.post<ApiKey>(`/api/v1/public-api/api-keys/${key.id}/revoke`, {});
    toast.add({ title: 'Đã thu hồi khoá API.', color: 'success' });
    await Promise.all([loadKeys(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function createEndpoint() {
  busy.value = 'create-endpoint';
  try {
    const registered = await api.post<RegisteredWebhookEndpoint>(
      '/api/v1/public-api/webhook-endpoints',
      {
        name: endpointName.value.trim(),
        url: endpointUrl.value.trim(),
        events: endpointEvents.value,
      },
    );
    shownSecret.value = {
      title: `Bí mật ký webhook “${registered.endpoint.name}” — sao chép ngay, chỉ hiển thị một lần`,
      secret: registered.secret,
    };
    endpointName.value = '';
    endpointUrl.value = '';
    toast.add({ title: 'Đã đăng ký điểm cuối webhook.', color: 'success' });
    await Promise.all([loadEndpoints(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function toggleEndpoint(endpoint: WebhookEndpoint) {
  const action = endpoint.status === 'active' ? 'pause' : 'resume';
  busy.value = `${action}-endpoint-${endpoint.id}`;
  try {
    await api.post<WebhookEndpoint>(
      `/api/v1/public-api/webhook-endpoints/${endpoint.id}/${action}`,
      {},
    );
    toast.add({
      title:
        action === 'pause'
          ? 'Đã tạm dừng điểm cuối webhook.'
          : 'Đã tiếp tục điểm cuối webhook.',
      color: 'success',
    });
    await Promise.all([loadEndpoints(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function rotateEndpointSecret(endpoint: WebhookEndpoint) {
  busy.value = `rotate-secret-${endpoint.id}`;
  try {
    const registered = await api.post<RegisteredWebhookEndpoint>(
      `/api/v1/public-api/webhook-endpoints/${endpoint.id}/rotate-secret`,
      {},
    );
    shownSecret.value = {
      title: `Bí mật ký webhook “${registered.endpoint.name}” đã xoay — dùng cho các lượt gửi tiếp theo`,
      secret: registered.secret,
    };
    toast.add({ title: 'Đã xoay bí mật ký webhook.', color: 'success' });
    await loadEndpoints();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function enqueueDelivery() {
  busy.value = 'enqueue-delivery';
  let payload: Record<string, unknown>;
  try {
    payload = JSON.parse(deliveryPayload.value) as Record<string, unknown>;
  } catch {
    toast.add({ title: 'Nội dung gửi phải là JSON hợp lệ.', color: 'error' });
    busy.value = null;
    return;
  }
  try {
    await api.post<WebhookDelivery>('/api/v1/public-api/webhook-deliveries', {
      endpointId: deliveryEndpointId.value,
      eventType: deliveryEventType.value,
      payload,
    });
    toast.add({ title: 'Đã xếp hàng lượt gửi webhook.', color: 'success' });
    await Promise.all([loadDeliveries(), loadEndpoints(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function deliveryAction(delivery: WebhookDelivery, action: string) {
  busy.value = `${action}-delivery-${delivery.id}`;
  try {
    if (action === 'delivered' || action === 'failed') {
      await api.post<WebhookDelivery>(
        `/api/v1/public-api/webhook-deliveries/${delivery.id}/attempt`,
        { outcome: action, statusCode: action === 'delivered' ? 200 : 500 },
      );
    } else {
      await api.post<WebhookDelivery>(
        `/api/v1/public-api/webhook-deliveries/${delivery.id}/${action}`,
        {},
      );
    }
    toast.add({ title: 'Đã cập nhật lượt gửi webhook.', color: 'success' });
    await Promise.all([loadDeliveries(), loadEndpoints(), loadSummary()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([keysPage, keysPerPage, keyStatusFilter], loadKeys);
watch([endpointsPage, endpointsPerPage, endpointStatusFilter], loadEndpoints);
watch([deliveriesPage, deliveriesPerPage, deliveryStatusFilter], loadDeliveries);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">API công khai · Webhook</h1>
      <p class="text-sm text-muted">
        Khoá API cho hệ thống tích hợp của trung tâm (chỉ lưu bản băm, khoá
        đầy đủ chỉ hiển thị một lần khi cấp/xoay), điểm cuối webhook HTTPS
        đăng ký sự kiện và hàng đợi lượt gửi đã ký HMAC-SHA256. Lát cắt này
        chưa gửi HTTP ra ngoài và chưa tự phát sự kiện nghiệp vụ: lượt gửi
        nằm trong hàng đợi và kết quả từng lần thử được ghi nhận tại đây.
      </p>
    </div>

    <UAlert
      v-if="shownSecret"
      color="warning"
      variant="soft"
      :title="shownSecret.title"
      :description="shownSecret.secret"
      :actions="[{ label: 'Đã sao chép, đóng lại', onClick: () => (shownSecret = null) }]"
    />

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Khoá API đang hoạt động / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.keysActive }} / {{ summary.keysTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đã thu hồi {{ summary.keysRevoked }} · Hết hạn
          {{ summary.keysExpired }} · {{ summary.keyUsageTotal }} lượt gọi
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Điểm cuối webhook đang hoạt động</p>
        <p class="text-2xl font-bold">
          {{ summary.endpointsActive }} / {{ summary.endpointsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đang tạm dừng {{ summary.endpointsPaused }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt gửi đang xếp hàng / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.deliveriesQueued }} / {{ summary.deliveriesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đã gửi {{ summary.deliveriesDelivered }} · Thất bại
          {{ summary.deliveriesFailed }} · Đã huỷ
          {{ summary.deliveriesCancelled }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt gửi gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestDeliveryAt) }}
        </p>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Khoá API</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên khoá">
          <UInput v-model="keyName" class="w-56" placeholder="Ví dụ: Website tuyển sinh" />
        </UFormField>
        <UFormField label="Phạm vi quyền">
          <USelect
            v-model="keyScopes"
            :items="SCOPE_OPTIONS"
            multiple
            class="w-72"
          />
        </UFormField>
        <UFormField label="Hạn dùng (ngày, để trống = không hạn)">
          <UInput
            v-model.number="keyExpiresInDays"
            type="number"
            min="1"
            max="365"
            class="w-36"
          />
        </UFormField>
        <UButton
          icon="i-lucide-key-round"
          :loading="busy === 'create-key'"
          @click="createKey"
        >
          Cấp khoá
        </UButton>
      </div>
      <UAlert
        v-if="keysError"
        color="error"
        variant="soft"
        :title="keysError"
        :actions="[{ label: 'Thử lại', onClick: loadKeys }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái khoá">
          <USelect
            v-model="keyStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(KEY_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="keysPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="keysLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!keys.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có khoá API nào khớp bộ lọc. Cấp khoá cho hệ thống tích hợp của
        trung tâm để bắt đầu.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Khoá API</th>
              <th class="px-4 py-3">Phạm vi</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3">Sử dụng</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="key in keys" :key="key.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ key.name }}
                <span class="block text-xs font-normal text-muted">
                  Tiền tố {{ key.keyPrefix }} · Cấp
                  {{ formatDateTime(key.createdAt) }}
                  <template v-if="key.createdByName">
                    · {{ key.createdByName }}
                  </template>
                  <template v-if="key.expiresAt">
                    · Hết hạn {{ formatDateTime(key.expiresAt) }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">{{ key.scopes.join(', ') }}</td>
              <td class="px-4 py-3">
                {{ KEY_STATUS_LABELS[key.status] ?? key.status }}
              </td>
              <td class="px-4 py-3">
                {{ key.usageCount }} lượt gọi
                <span class="block text-xs text-muted">
                  Gần nhất {{ formatDateTime(key.lastUsedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div
                  v-if="canManage && key.status === 'active'"
                  class="flex justify-end gap-2"
                >
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-refresh-cw"
                    :loading="busy === `rotate-key-${key.id}`"
                    @click="rotateKey(key)"
                  >
                    Xoay khoá
                  </UButton>
                  <UButton
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-ban"
                    :loading="busy === `revoke-key-${key.id}`"
                    @click="revokeKey(key)"
                  >
                    Thu hồi
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ keysTotal }} khoá</p>
        <UPagination
          v-model:page="keysPage"
          :total="keysTotal"
          :items-per-page="keysPerPage"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Điểm cuối webhook</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên điểm cuối">
          <UInput v-model="endpointName" class="w-56" placeholder="Ví dụ: CRM tuyển sinh" />
        </UFormField>
        <UFormField label="URL HTTPS">
          <UInput
            v-model="endpointUrl"
            class="w-80"
            placeholder="https://hooks.example.com/lms"
          />
        </UFormField>
        <UFormField label="Sự kiện đăng ký">
          <USelect
            v-model="endpointEvents"
            :items="EVENT_OPTIONS"
            multiple
            class="w-72"
          />
        </UFormField>
        <UButton
          icon="i-lucide-webhook"
          :loading="busy === 'create-endpoint'"
          @click="createEndpoint"
        >
          Đăng ký
        </UButton>
      </div>
      <UAlert
        v-if="endpointsError"
        color="error"
        variant="soft"
        :title="endpointsError"
        :actions="[{ label: 'Thử lại', onClick: loadEndpoints }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái điểm cuối">
          <USelect
            v-model="endpointStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(ENDPOINT_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="endpointsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="endpointsLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!endpoints.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có điểm cuối webhook nào khớp bộ lọc. Đăng ký URL HTTPS của hệ
        thống nhận sự kiện để bắt đầu.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Điểm cuối</th>
              <th class="px-4 py-3">Sự kiện</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3">Lượt gửi</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="endpoint in endpoints" :key="endpoint.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ endpoint.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ endpoint.url }} · Đăng ký
                  {{ formatDateTime(endpoint.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">{{ endpoint.events.join(', ') }}</td>
              <td class="px-4 py-3">
                {{ ENDPOINT_STATUS_LABELS[endpoint.status] ?? endpoint.status }}
              </td>
              <td class="px-4 py-3">
                {{ endpoint.deliveriesQueued }} đang xếp hàng /
                {{ endpoint.deliveriesTotal }} tổng
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    size="sm"
                    variant="soft"
                    :icon="
                      endpoint.status === 'active'
                        ? 'i-lucide-pause'
                        : 'i-lucide-play'
                    "
                    :loading="busy === `${endpoint.status === 'active' ? 'pause' : 'resume'}-endpoint-${endpoint.id}`"
                    @click="toggleEndpoint(endpoint)"
                  >
                    {{ endpoint.status === 'active' ? 'Tạm dừng' : 'Tiếp tục' }}
                  </UButton>
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-refresh-cw"
                    :loading="busy === `rotate-secret-${endpoint.id}`"
                    @click="rotateEndpointSecret(endpoint)"
                  >
                    Xoay bí mật
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ endpointsTotal }} điểm cuối</p>
        <UPagination
          v-model:page="endpointsPage"
          :total="endpointsTotal"
          :items-per-page="endpointsPerPage"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Hàng đợi lượt gửi webhook</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Điểm cuối">
          <USelect
            v-model="deliveryEndpointId"
            :items="
              endpoints.map((endpoint) => ({
                label: endpoint.name,
                value: endpoint.id,
              }))
            "
            class="w-56"
          />
        </UFormField>
        <UFormField label="Sự kiện">
          <USelect v-model="deliveryEventType" :items="EVENT_OPTIONS" class="w-72" />
        </UFormField>
        <UFormField label="Nội dung JSON">
          <UTextarea v-model="deliveryPayload" class="w-80" :rows="3" />
        </UFormField>
        <UButton
          icon="i-lucide-send"
          :loading="busy === 'enqueue-delivery'"
          @click="enqueueDelivery"
        >
          Xếp hàng gửi
        </UButton>
      </div>
      <UAlert
        v-if="deliveriesError"
        color="error"
        variant="soft"
        :title="deliveriesError"
        :actions="[{ label: 'Thử lại', onClick: loadDeliveries }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái lượt gửi">
          <USelect
            v-model="deliveryStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(DELIVERY_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="deliveriesPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="deliveriesLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!deliveries.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lượt gửi webhook nào khớp bộ lọc. Xếp hàng một sự kiện kiểm
        tra để xem chữ ký và vòng đời lượt gửi.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lượt gửi</th>
              <th class="px-4 py-3">Nội dung · Chữ ký</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="delivery in deliveries" :key="delivery.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ delivery.eventType }}
                <span class="block text-xs font-normal text-muted">
                  {{ delivery.endpointName ?? '—' }} ·
                  {{ formatDateTime(delivery.createdAt) }} ·
                  {{ delivery.attemptCount }} lần thử
                  <template v-if="delivery.lastStatusCode">
                    · HTTP {{ delivery.lastStatusCode }}
                  </template>
                  <template v-if="delivery.lastError">
                    · {{ delivery.lastError }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                <code class="block max-w-md truncate text-xs">
                  {{ JSON.stringify(delivery.payload) }}
                </code>
                <code class="block max-w-md truncate text-xs text-muted">
                  {{ delivery.signature }}
                </code>
              </td>
              <td class="px-4 py-3">
                {{ DELIVERY_STATUS_LABELS[delivery.status] ?? delivery.status }}
                <span
                  v-if="delivery.deliveredAt"
                  class="block text-xs text-muted"
                >
                  {{ formatDateTime(delivery.deliveredAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <template v-if="delivery.status === 'queued'">
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-check"
                      :loading="busy === `delivered-delivery-${delivery.id}`"
                      @click="deliveryAction(delivery, 'delivered')"
                    >
                      Ghi đã gửi
                    </UButton>
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-x"
                      :loading="busy === `failed-delivery-${delivery.id}`"
                      @click="deliveryAction(delivery, 'failed')"
                    >
                      Ghi thất bại
                    </UButton>
                    <UButton
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-ban"
                      :loading="busy === `cancel-delivery-${delivery.id}`"
                      @click="deliveryAction(delivery, 'cancel')"
                    >
                      Huỷ
                    </UButton>
                  </template>
                  <UButton
                    v-else-if="delivery.status === 'failed'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-refresh-cw"
                    :loading="busy === `retry-delivery-${delivery.id}`"
                    @click="deliveryAction(delivery, 'retry')"
                  >
                    Thử lại
                  </UButton>
                  <span v-else class="text-xs text-muted">Đã kết thúc</span>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ deliveriesTotal }} lượt gửi</p>
        <UPagination
          v-model:page="deliveriesPage"
          :total="deliveriesTotal"
          :items-per-page="deliveriesPerPage"
        />
      </div>
    </section>
  </div>
</template>
