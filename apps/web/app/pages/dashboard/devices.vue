<script setup lang="ts">
import type { AppVersionPolicy, DevicePlatform, UserDevice } from '@lms/api-client';

// Device activation and minimum app version (feature 101,
// issue #173): every account sees and revokes its own
// desktop/mobile installs; SUPER_ADMIN also lists every
// device of the center and configures the per-platform
// minimum-version policy (forced update for security
// patches). No policy means no enforcement.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();
const isAdmin = computed(() => auth.roles.includes('SUPER_ADMIN'));

const PLATFORM_LABELS: Record<string, string> = {
  windows: 'Windows',
  macos: 'macOS',
  linux: 'Linux',
  android: 'Android',
  ios: 'iOS',
};
const TYPE_LABELS: Record<string, string> = {
  mobile: 'Điện thoại',
  tablet: 'Máy tính bảng',
  pc: 'Máy tính',
};

const ownDevices = ref<UserDevice[]>([]);
const adminDevices = ref<UserDevice[]>([]);
const policies = ref<AppVersionPolicy[]>([]);
const loading = ref(true);
const adminStatus = ref('');
const savingPolicy = ref(false);
const policyForm = reactive({
  platform: 'android' as DevicePlatform,
  minimumVersion: '',
  latestVersion: '',
  forceUpdate: false,
  updateUrl: '',
  message: '',
});

const platformOptions = Object.entries(PLATFORM_LABELS).map(([value, label]) => ({
  label,
  value,
}));
const statusOptions = [
  { label: 'Mọi trạng thái', value: '' },
  { label: 'Đang hoạt động', value: 'active' },
  { label: 'Đã thu hồi', value: 'revoked' },
];

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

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

async function loadOwnDevices() {
  try {
    const result = await api.getPage<UserDevice>('/api/v1/devices?page=1&perPage=100');
    ownDevices.value = result.items;
  } catch (error) {
    notifyError(error);
  }
}

async function loadPolicies() {
  try {
    policies.value = await api.get<AppVersionPolicy[]>('/api/v1/app-version-policies');
    syncPolicyForm();
  } catch (error) {
    notifyError(error);
  }
}

async function loadAdminDevices() {
  if (!isAdmin.value) return;
  try {
    const query = adminStatus.value ? `&status=${adminStatus.value}` : '';
    const result = await api.getPage<UserDevice>(
      `/api/v1/admin/devices?page=1&perPage=100${query}`,
    );
    adminDevices.value = result.items;
  } catch (error) {
    notifyError(error);
  }
}

function syncPolicyForm() {
  const policy = policies.value.find((item) => item.platform === policyForm.platform);
  policyForm.minimumVersion = policy?.minimumVersion ?? '';
  policyForm.latestVersion = policy?.latestVersion ?? '';
  policyForm.forceUpdate = policy?.forceUpdate ?? false;
  policyForm.updateUrl = policy?.updateUrl ?? '';
  policyForm.message = policy?.message ?? '';
}

async function revokeDevice(device: UserDevice) {
  try {
    await api.post<UserDevice>(`/api/v1/devices/${device.id}/revoke`, {});
    toast.add({
      title: `Đã thu hồi thiết bị ${device.name}; phiên đăng nhập của thiết bị đã bị kết thúc.`,
      color: 'success',
    });
    await Promise.all([loadOwnDevices(), loadAdminDevices()]);
  } catch (error) {
    notifyError(error);
  }
}

async function activateDevice(device: UserDevice) {
  try {
    await api.post<UserDevice>(`/api/v1/devices/${device.id}/activate`, {});
    toast.add({ title: `Đã kích hoạt lại thiết bị ${device.name}.`, color: 'success' });
    await Promise.all([loadOwnDevices(), loadAdminDevices()]);
  } catch (error) {
    notifyError(error);
  }
}

async function savePolicy() {
  savingPolicy.value = true;
  try {
    await api.put<AppVersionPolicy>(
      `/api/v1/admin/app-version-policies/${policyForm.platform}`,
      {
        minimumVersion: policyForm.minimumVersion.trim() || null,
        latestVersion: policyForm.latestVersion.trim() || null,
        forceUpdate: policyForm.forceUpdate,
        updateUrl: policyForm.updateUrl.trim() || null,
        message: policyForm.message.trim() || null,
      },
    );
    toast.add({
      title: `Đã lưu chính sách phiên bản ${PLATFORM_LABELS[policyForm.platform]}.`,
      color: 'success',
    });
    await loadPolicies();
  } catch (error) {
    notifyError(error);
  } finally {
    savingPolicy.value = false;
  }
}

watch(adminStatus, () => void loadAdminDevices());
watch(
  () => policyForm.platform,
  () => syncPolicyForm(),
);

onMounted(async () => {
  await Promise.all([loadOwnDevices(), loadPolicies(), loadAdminDevices()]);
  loading.value = false;
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Thiết bị &amp; phiên bản app</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Ứng dụng desktop/mobile tự đăng ký thiết bị vào tài khoản sau khi đăng
        nhập. Thu hồi thiết bị lạ sẽ kết thúc ngay phiên đăng nhập của thiết bị
        đó; thiết bị đã thu hồi không tự kích hoạt lại được.
      </p>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Thiết bị của tôi</h2>
      </template>
      <p v-if="loading" class="text-sm text-neutral-500">Đang tải thiết bị…</p>
      <p
        v-else-if="ownDevices.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Chưa có thiết bị desktop/mobile nào đăng ký vào tài khoản. Mở ứng dụng
        và đăng nhập để thiết bị xuất hiện tại đây.
      </p>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="device in ownDevices"
          :key="device.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0">
            <p class="font-medium">{{ device.name }}</p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ PLATFORM_LABELS[device.platform] ?? device.platform }} ·
              {{ TYPE_LABELS[device.deviceType] ?? device.deviceType }} · app
              {{ device.appVersion }}
              <span v-if="device.osVersion">· {{ device.osVersion }}</span>
              · thấy lần cuối {{ formatDateTime(device.lastSeenAt) }}
            </p>
          </div>
          <UBadge
            :color="device.status === 'active' ? 'success' : 'error'"
            variant="soft"
            class="ms-auto"
          >
            {{ device.status === 'active' ? 'Đang hoạt động' : 'Đã thu hồi' }}
          </UBadge>
          <UButton
            v-if="device.status === 'active'"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-ban"
            @click="revokeDevice(device)"
          >
            Thu hồi
          </UButton>
          <UButton
            v-else
            size="sm"
            variant="soft"
            icon="i-lucide-rotate-ccw"
            @click="activateDevice(device)"
          >
            Kích hoạt lại
          </UButton>
        </li>
      </ul>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Phiên bản app tối thiểu theo nền tảng</h2>
      </template>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Chưa cấu hình phiên bản tối thiểu thì không thiết bị nào bị chặn. Bật
        cập nhật bắt buộc khi có bản vá bảo mật: app cũ hơn phiên bản tối thiểu
        sẽ bị yêu cầu cập nhật trước khi tiếp tục.
      </p>
      <div class="mt-4 grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        <div
          v-for="policy in policies"
          :key="policy.platform"
          class="rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <div class="flex items-center justify-between gap-2">
            <p class="font-semibold">
              {{ PLATFORM_LABELS[policy.platform] ?? policy.platform }}
            </p>
            <UBadge v-if="policy.forceUpdate" color="error" variant="soft">
              Cập nhật bắt buộc
            </UBadge>
            <UBadge v-else-if="policy.minimumVersion" color="warning" variant="soft">
              Nhắc cập nhật
            </UBadge>
            <UBadge v-else color="neutral" variant="soft">Không ép phiên bản</UBadge>
          </div>
          <p class="mt-2 text-sm text-neutral-500 dark:text-neutral-400">
            Tối thiểu: {{ policy.minimumVersion ?? '—' }} · Mới nhất:
            {{ policy.latestVersion ?? '—' }}
            <span v-if="policy.updatedAt">
              · cập nhật {{ formatDateTime(policy.updatedAt) }}
            </span>
          </p>
          <p v-if="policy.message" class="mt-1 text-sm">{{ policy.message }}</p>
          <a
            v-if="policy.updateUrl"
            :href="policy.updateUrl"
            target="_blank"
            rel="noopener noreferrer"
            class="mt-1 inline-block text-sm text-primary-600 hover:underline dark:text-primary-400"
          >
            Liên kết cập nhật
          </a>
        </div>
      </div>

      <div v-if="isAdmin" class="mt-6 border-t border-neutral-200 pt-6 dark:border-neutral-800">
        <h3 class="font-semibold">Cấu hình chính sách (quản trị trung tâm)</h3>
        <div class="mt-4 grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          <UFormField label="Nền tảng">
            <USelect v-model="policyForm.platform" :items="platformOptions" class="w-full" />
          </UFormField>
          <UFormField label="Phiên bản tối thiểu" hint="Để trống để tắt ép phiên bản. VD: 2.0.0">
            <UInput v-model="policyForm.minimumVersion" class="w-full" placeholder="2.0.0" />
          </UFormField>
          <UFormField label="Phiên bản mới nhất" hint="VD: 2.1.0">
            <UInput v-model="policyForm.latestVersion" class="w-full" placeholder="2.1.0" />
          </UFormField>
          <UFormField label="Liên kết cập nhật (https)">
            <UInput
              v-model="policyForm.updateUrl"
              class="w-full"
              placeholder="https://…"
            />
          </UFormField>
          <UFormField label="Thông điệp hiển thị cho người dùng">
            <UInput
              v-model="policyForm.message"
              class="w-full"
              placeholder="Bản vá bảo mật, vui lòng cập nhật…"
            />
          </UFormField>
          <div class="flex items-end gap-4">
            <USwitch
              v-model="policyForm.forceUpdate"
              label="Cập nhật bắt buộc (bản vá bảo mật)"
            />
          </div>
        </div>
        <UButton
          class="mt-4"
          icon="i-lucide-save"
          :loading="savingPolicy"
          @click="savePolicy"
        >
          Lưu chính sách
        </UButton>
      </div>
    </UCard>

    <UCard v-if="isAdmin">
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">Thiết bị toàn trung tâm</h2>
          <USelect v-model="adminStatus" :items="statusOptions" class="ms-auto w-48" />
        </div>
      </template>
      <p
        v-if="adminDevices.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Chưa có thiết bị nào khớp bộ lọc.
      </p>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="device in adminDevices"
          :key="device.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0">
            <p class="font-medium">
              {{ device.name }}
              <span class="font-normal text-neutral-500">
                · {{ device.userName }} ({{ device.userEmail }})
              </span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ PLATFORM_LABELS[device.platform] ?? device.platform }} ·
              {{ TYPE_LABELS[device.deviceType] ?? device.deviceType }} · app
              {{ device.appVersion }} · thấy lần cuối
              {{ formatDateTime(device.lastSeenAt) }}
            </p>
          </div>
          <UBadge
            :color="device.status === 'active' ? 'success' : 'error'"
            variant="soft"
            class="ms-auto"
          >
            {{ device.status === 'active' ? 'Đang hoạt động' : 'Đã thu hồi' }}
          </UBadge>
          <UButton
            v-if="device.status === 'active'"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-ban"
            @click="revokeDevice(device)"
          >
            Thu hồi
          </UButton>
          <UButton
            v-else
            size="sm"
            variant="soft"
            icon="i-lucide-rotate-ccw"
            @click="activateDevice(device)"
          >
            Kích hoạt lại
          </UButton>
        </li>
      </ul>
    </UCard>
  </div>
</template>
