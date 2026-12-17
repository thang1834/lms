<script setup lang="ts">
import { useForm } from 'vee-validate';


// Self-registration for students/parents with OTP verification. The
// backend answers uniformly whether the email is new or already
// registered, so the OTP step shows either way.
definePageMeta({ layout: 'auth' });

const route = useRoute();
const api = useApi();
const centerSlug = computed(() => String(route.params.centerSlug ?? ''));
const step = ref<'register' | 'otp' | 'done'>('register');
const registeredEmail = ref('');
const serverError = ref<string | null>(null);
// Feature 102: CAPTCHA appears only when the center policy
// requires it for registration.
const captcha = useCaptchaChallenge('register');

const form = useForm({
  validationSchema: toTypedSchema(registerSchema),
  initialValues: { fullName: '', email: '', password: '', role: 'student' as const },
});
const [fullName, fullNameAttrs] = form.defineField('fullName');
const [email, emailAttrs] = form.defineField('email');
const [password, passwordAttrs] = form.defineField('password');
const [role] = form.defineField('role');

const otpForm = useForm({ validationSchema: toTypedSchema(verifyOtpSchema) });
const [otpCode, otpCodeAttrs] = otpForm.defineField('code');

const submitRegister = form.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await api.post('/api/v1/auth/register', {
      email: values.email,
      fullName: values.fullName,
      password: values.password,
      role: values.role,
      centerSlug: centerSlug.value || undefined,
      ...captcha.fields(),
    });
    registeredEmail.value = values.email;
    step.value = 'otp';
  } catch (error) {
    if (captcha.isCaptchaError(error)) {
      await captcha.refresh(values.email, centerSlug.value || null);
    }
    serverError.value = errorMessage(error);
  }
});

const submitOtp = otpForm.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await api.post('/api/v1/auth/verify-otp', {
      email: registeredEmail.value,
      code: values.code,
      centerSlug: centerSlug.value || undefined,
    });
    step.value = 'done';
  } catch (error) {
    serverError.value = errorMessage(error);
  }
});
</script>

<template>
  <AuthCard :center-slug="centerSlug" title="Đăng ký tài khoản">
    <UAlert
      v-if="serverError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="serverError"
      class="mb-4"
    />

    <form v-if="step === 'register'" class="space-y-4" @submit="submitRegister">
      <UFormField label="Họ tên" :error="form.errors.value.fullName" required>
        <UInput v-model="fullName" v-bind="fullNameAttrs" autocomplete="name" class="w-full" />
      </UFormField>
      <UFormField label="Email" :error="form.errors.value.email" required>
        <UInput
          v-model="email"
          v-bind="emailAttrs"
          type="email"
          autocomplete="email"
          class="w-full"
        />
      </UFormField>
      <UFormField label="Mật khẩu" :error="form.errors.value.password" required>
        <UInput
          v-model="password"
          v-bind="passwordAttrs"
          type="password"
          autocomplete="new-password"
          class="w-full"
        />
      </UFormField>
      <UFormField label="Bạn đăng ký với vai trò" :error="form.errors.value.role">
        <URadioGroup
          v-model="role"
          :items="[
            { label: 'Học viên', value: 'student' },
            { label: 'Phụ huynh', value: 'parent' },
          ]"
        />
      </UFormField>
      <UFormField
        v-if="captcha.visible.value"
        :label="`Xác minh chống lạm dụng: ${captcha.challenge.value?.prompt ?? ''}`"
        required
      >
        <UInput
          v-model="captcha.answer.value"
          inputmode="numeric"
          autocomplete="off"
          placeholder="Đáp án"
          class="w-full"
        />
      </UFormField>
      <UButton type="submit" block :loading="form.isSubmitting.value">Đăng ký</UButton>
    </form>

    <form v-else-if="step === 'otp'" class="space-y-4" @submit="submitOtp">
      <p class="text-sm text-neutral-600 dark:text-neutral-300">
        Nhập mã xác thực 6 số đã gửi tới <strong>{{ registeredEmail }}</strong>.
      </p>
      <UFormField label="Mã xác thực" :error="otpForm.errors.value.code" required>
        <UInput
          v-model="otpCode"
          v-bind="otpCodeAttrs"
          inputmode="numeric"
          autocomplete="one-time-code"
          placeholder="123456"
          class="w-full"
        />
      </UFormField>
      <UButton type="submit" block :loading="otpForm.isSubmitting.value">
        Xác thực tài khoản
      </UButton>
    </form>

    <div v-else class="space-y-4">
      <UAlert
        color="success"
        variant="soft"
        icon="i-lucide-circle-check"
        title="Đăng ký thành công."
        description="Tài khoản của bạn đã sẵn sàng."
      />
      <UButton :to="`/${centerSlug}/login`" block>Đăng nhập</UButton>
    </div>

    <p class="mt-4 text-center text-sm">
      Đã có tài khoản?
      <ULink :to="`/${centerSlug}/login`" class="text-primary">Đăng nhập</ULink>
    </p>
  </AuthCard>
</template>
