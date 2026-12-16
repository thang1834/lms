<script setup lang="ts">
import { useForm } from 'vee-validate';


// Request a one-time password reset code. The backend always answers
// the same way whether the account exists or not, so the confirmation
// text must not promise that a code was sent to a real account.
definePageMeta({ layout: 'auth' });

const route = useRoute();
const api = useApi();
const centerSlug = computed(() => String(route.params.centerSlug ?? ''));
const sent = ref(false);
const serverError = ref<string | null>(null);

const form = useForm({ validationSchema: toTypedSchema(forgotPasswordSchema) });
const [email, emailAttrs] = form.defineField('email');

const submit = form.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await api.post('/api/v1/auth/forgot-password', {
      email: values.email,
      centerSlug: centerSlug.value || undefined,
    });
    sent.value = true;
  } catch (error) {
    serverError.value = errorMessage(error);
  }
});
</script>

<template>
  <AuthCard :center-slug="centerSlug" title="Quên mật khẩu">
    <UAlert
      v-if="serverError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="serverError"
      class="mb-4"
    />
    <div v-if="sent" class="space-y-4">
      <UAlert
        color="success"
        variant="soft"
        icon="i-lucide-mail-check"
        title="Nếu email thuộc một tài khoản, mã đặt lại mật khẩu đã được gửi."
        description="Mã có hiệu lực 30 phút. Kiểm tra hộp thư hoặc tin nhắn của bạn."
      />
      <UButton :to="`/${centerSlug}/reset-password`" block>Nhập mã đặt lại mật khẩu</UButton>
    </div>
    <form v-else class="space-y-4" @submit="submit">
      <p class="text-sm text-neutral-600 dark:text-neutral-300">
        Nhập email đã đăng ký, chúng tôi sẽ gửi mã đặt lại mật khẩu.
      </p>
      <UFormField label="Email" :error="form.errors.value.email" required>
        <UInput
          v-model="email"
          v-bind="emailAttrs"
          type="email"
          autocomplete="email"
          class="w-full"
        />
      </UFormField>
      <UButton type="submit" block :loading="form.isSubmitting.value">Gửi mã</UButton>
    </form>
    <p class="mt-4 text-center text-sm">
      <ULink :to="`/${centerSlug}/login`" class="text-primary">Quay lại đăng nhập</ULink>
    </p>
  </AuthCard>
</template>
