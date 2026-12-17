<script setup lang="ts">
import type { AntiAbusePolicy, CaptchaProvider } from '@lms/api-client';

// CAPTCHA and exam-entry OTP anti-abuse policy (feature
// 102, issue #174): every tenant role sees the center
// policy; SUPER_ADMIN configures the switches. Everything
// defaults off, and an unavailable external CAPTCHA
// provider falls back to the local challenge instead of
// blocking real users (fail-open).
const api = useApi();
const toast = useToast();
const auth = useAuthStore();
const isAdmin = computed(() => auth.roles.includes('SUPER_ADMIN'));
const isStudent = computed(() => auth.roles.includes('STUDENT'));

const policy = ref<AntiAbusePolicy | null>(null);
const loading = ref(true);
const saving = ref(false);
const form = reactive({
  captchaEnabled: false,
  captchaProvider: 'local' as CaptchaProvider,
  captchaOnRegister: false,
  captchaLoginFailureThreshold: 3,
  examOtpEnabled: false,
});

const providerOptions = [
  { label: 'Nội bộ (câu hỏi tính toán)', value: 'local' },
  { label: 'Nhà cung cấp ngoài (chưa cấu hình — tự dự phòng nội bộ)', value: 'external' },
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

function syncForm() {
  if (!policy.value) return;
  form.captchaEnabled = policy.value.captchaEnabled;
  form.captchaProvider = policy.value.captchaProvider;
  form.captchaOnRegister = policy.value.captchaOnRegister;
  form.captchaLoginFailureThreshold = policy.value.captchaLoginFailureThreshold;
  form.examOtpEnabled = policy.value.examOtpEnabled;
}

async function loadPolicy() {
  try {
    policy.value = await api.get<AntiAbusePolicy>('/api/v1/anti-abuse/policy');
    syncForm();
  } catch (error) {
    notifyError(error);
  }
}

async function savePolicy() {
  saving.value = true;
  try {
    policy.value = await api.put<AntiAbusePolicy>('/api/v1/admin/anti-abuse/policy', {
      captchaEnabled: form.captchaEnabled,
      captchaProvider: form.captchaProvider,
      captchaOnRegister: form.captchaOnRegister,
      captchaLoginFailureThreshold: form.captchaLoginFailureThreshold,
      examOtpEnabled: form.examOtpEnabled,
    });
    syncForm();
    toast.add({ title: 'Đã lưu chính sách chống lạm dụng.', color: 'success' });
  } catch (error) {
    notifyError(error);
  } finally {
    saving.value = false;
  }
}

onMounted(async () => {
  await loadPolicy();
  loading.value = false;
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Chống lạm dụng &amp; OTP thi</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        CAPTCHA cho đăng ký và đăng nhập bất thường (sai mật khẩu nhiều lần), OTP
        xác minh khi vào kỳ thi quan trọng (giữa kỳ/cuối kỳ). Mọi công tắc mặc
        định tắt; nhà cung cấp CAPTCHA ngoài lỗi thì hệ thống tự chuyển sang câu
        hỏi nội bộ, không chặn người dùng thật.
      </p>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Chính sách hiện tại của trung tâm</h2>
      </template>
      <p v-if="loading" class="text-sm text-neutral-500">Đang tải chính sách…</p>
      <div v-else-if="policy" class="space-y-3 text-sm">
        <div class="flex flex-wrap items-center gap-3">
          <span class="font-medium">CAPTCHA</span>
          <UBadge :color="policy.captchaEnabled ? 'success' : 'neutral'" variant="soft">
            {{ policy.captchaEnabled ? 'Đang bật' : 'Đang tắt' }}
          </UBadge>
          <span class="text-neutral-500 dark:text-neutral-400">
            Nhà cung cấp:
            {{ policy.captchaProvider === 'external' ? 'ngoài (dự phòng nội bộ)' : 'nội bộ' }}
            · đăng ký: {{ policy.captchaOnRegister ? 'yêu cầu' : 'không yêu cầu' }}
            · đăng nhập: yêu cầu sau
            {{ policy.captchaLoginFailureThreshold }} lần sai gần đây
          </span>
        </div>
        <div class="flex flex-wrap items-center gap-3">
          <span class="font-medium">OTP vào thi quan trọng</span>
          <UBadge :color="policy.examOtpEnabled ? 'success' : 'neutral'" variant="soft">
            {{ policy.examOtpEnabled ? 'Đang bật' : 'Đang tắt' }}
          </UBadge>
          <span class="text-neutral-500 dark:text-neutral-400">
            Áp dụng cho bài giữa kỳ/cuối kỳ; bài luyện nhanh không bị chặn.
          </span>
        </div>
        <p class="text-neutral-500 dark:text-neutral-400">
          Cập nhật lần cuối: {{ formatDateTime(policy.updatedAt) }}
        </p>
        <p v-if="isStudent && policy.examOtpEnabled" class="text-neutral-600 dark:text-neutral-300">
          Khi bắt đầu bài giữa kỳ/cuối kỳ, hệ thống sẽ yêu cầu mã OTP 6 số gửi
          qua kênh liên lạc của bạn; xác minh xong mới vào thi được, mã đã xác
          minh dùng được trong 15 phút.
        </p>
      </div>

      <div v-if="isAdmin" class="mt-6 border-t border-neutral-200 pt-6 dark:border-neutral-800">
        <h3 class="font-semibold">Cấu hình chính sách (quản trị trung tâm)</h3>
        <div class="mt-4 grid gap-4 md:grid-cols-2">
          <USwitch v-model="form.captchaEnabled" label="Bật CAPTCHA chống lạm dụng" />
          <USwitch
            v-model="form.captchaOnRegister"
            label="Yêu cầu CAPTCHA khi đăng ký tài khoản"
            :disabled="!form.captchaEnabled"
          />
          <UFormField label="Nhà cung cấp CAPTCHA">
            <USelect
              v-model="form.captchaProvider"
              :items="providerOptions"
              class="w-full"
              :disabled="!form.captchaEnabled"
            />
          </UFormField>
          <UFormField
            label="Ngưỡng đăng nhập bất thường"
            hint="Số lần sai mật khẩu gần đây trước khi yêu cầu CAPTCHA (1–20)."
          >
            <UInput
              v-model.number="form.captchaLoginFailureThreshold"
              type="number"
              min="1"
              max="20"
              class="w-full"
              :disabled="!form.captchaEnabled"
            />
          </UFormField>
          <USwitch
            v-model="form.examOtpEnabled"
            label="Yêu cầu OTP khi vào thi giữa kỳ/cuối kỳ"
          />
        </div>
        <UAlert
          v-if="form.captchaProvider === 'external'"
          class="mt-4"
          color="warning"
          variant="soft"
          icon="i-lucide-triangle-alert"
          title="Chưa có thông tin nhà cung cấp CAPTCHA ngoài."
          description="Hệ thống sẽ tự dùng câu hỏi nội bộ thay thế (không chặn người dùng) cho tới khi chủ dự án chọn nhà cung cấp và cấp khóa."
        />
        <UButton class="mt-4" icon="i-lucide-save" :loading="saving" @click="savePolicy">
          Lưu chính sách
        </UButton>
      </div>
    </UCard>
  </div>
</template>
