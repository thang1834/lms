<script setup lang="ts">
import { useForm } from 'vee-validate';

import { ApiClientError } from '@lms/api-client';

// Sign-in for one center (`/{centerSlug}/login`), including the TOTP
// second step and the forced password change after an admin reset.
definePageMeta({ layout: 'auth' });

const route = useRoute();
const auth = useAuthStore();
const centerSlug = computed(() => String(route.params.centerSlug ?? ''));

const serverError = ref<string | null>(null);
const challengeToken = ref<string | null>(null);
// Feature 102: CAPTCHA appears only after repeated failures
// when the center policy requires it.
const captcha = useCaptchaChallenge('login');

const loginForm = useForm({ validationSchema: toTypedSchema(loginSchema) });
const [email, emailAttrs] = loginForm.defineField('email');
const [password, passwordAttrs] = loginForm.defineField('password');

const twoFactorForm = useForm({ validationSchema: toTypedSchema(twoFactorSchema) });
const [code, codeAttrs] = twoFactorForm.defineField('code');

async function afterSignIn() {
  await navigateTo(
    auth.user?.mustChangePassword ? '/dashboard/change-password' : '/dashboard',
  );
}

const submitLogin = loginForm.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    const solved = captcha.fields();
    await auth.login(
      values.email,
      values.password,
      centerSlug.value || null,
      solved.captchaChallengeId
        ? { challengeId: solved.captchaChallengeId, answer: solved.captchaAnswer ?? '' }
        : null,
    );
    await afterSignIn();
  } catch (error) {
    if (captcha.isCaptchaError(error)) {
      await captcha.refresh(values.email, centerSlug.value || null);
      serverError.value = errorMessage(error);
      return;
    }
    if (error instanceof ApiClientError && error.code === 'TWO_FACTOR_REQUIRED') {
      challengeToken.value = String(error.details?.challengeToken ?? '');
      serverError.value = null;
      return;
    }
    serverError.value = errorMessage(error);
  }
});

const submitTwoFactor = twoFactorForm.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await auth.verifyTwoFactor(challengeToken.value ?? '', values.code);
    await afterSignIn();
  } catch (error) {
    serverError.value = errorMessage(error);
  }
});
</script>

<template>
  <AuthCard :center-slug="centerSlug" title="Đăng nhập" subtitle="Chào mừng bạn quay lại">
    <UAlert
      v-if="serverError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="serverError"
      class="mb-4"
    />

    <form v-if="!challengeToken" class="space-y-4" @submit="submitLogin">
      <UFormField label="Email" :error="loginForm.errors.value.email" required>
        <UInput
          v-model="email"
          v-bind="emailAttrs"
          type="email"
          autocomplete="email"
          placeholder="ban@trungtam.vn"
          class="w-full"
        />
      </UFormField>
      <UFormField label="Mật khẩu" :error="loginForm.errors.value.password" required>
        <UInput
          v-model="password"
          v-bind="passwordAttrs"
          type="password"
          autocomplete="current-password"
          class="w-full"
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
      <UButton type="submit" block :loading="loginForm.isSubmitting.value">
        Đăng nhập
      </UButton>
      <div class="flex items-center justify-between text-sm">
        <ULink :to="`/${centerSlug}/forgot-password`" class="text-primary">
          Quên mật khẩu?
        </ULink>
        <ULink :to="`/${centerSlug}/register`" class="text-primary">Đăng ký tài khoản</ULink>
      </div>
      <p class="text-center text-sm text-neutral-500 dark:text-neutral-400">
        Có mã kích hoạt?
        <ULink :to="`/${centerSlug}/activate`" class="text-primary">Kích hoạt tài khoản</ULink>
      </p>
    </form>

    <form v-else class="space-y-4" @submit="submitTwoFactor">
      <p class="text-sm text-neutral-600 dark:text-neutral-300">
        Tài khoản đã bật xác thực hai lớp. Nhập mã 6 số từ ứng dụng xác thực của bạn.
      </p>
      <UFormField label="Mã xác thực" :error="twoFactorForm.errors.value.code" required>
        <UInput
          v-model="code"
          v-bind="codeAttrs"
          inputmode="numeric"
          autocomplete="one-time-code"
          placeholder="123456"
          class="w-full"
        />
      </UFormField>
      <UButton type="submit" block :loading="twoFactorForm.isSubmitting.value">
        Xác nhận
      </UButton>
      <UButton
        block
        color="neutral"
        variant="ghost"
        @click="challengeToken = null; serverError = null"
      >
        Quay lại đăng nhập
      </UButton>
    </form>
  </AuthCard>
</template>
