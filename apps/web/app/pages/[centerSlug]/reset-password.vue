<script setup lang="ts">
import { useForm } from 'vee-validate';


// Set a new password with the one-time reset code.
definePageMeta({ layout: 'auth' });

const route = useRoute();
const api = useApi();
const centerSlug = computed(() => String(route.params.centerSlug ?? ''));
const done = ref(false);
const serverError = ref<string | null>(null);

const form = useForm({ validationSchema: toTypedSchema(resetPasswordSchema) });
const [code, codeAttrs] = form.defineField('code');
const [newPassword, newPasswordAttrs] = form.defineField('newPassword');
const [confirmPassword, confirmPasswordAttrs] = form.defineField('confirmPassword');

const submit = form.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await api.post('/api/v1/auth/reset-password', {
      code: values.code,
      newPassword: values.newPassword,
    });
    done.value = true;
  } catch (error) {
    serverError.value = errorMessage(error);
  }
});
</script>

<template>
  <AuthCard :center-slug="centerSlug" title="Đặt lại mật khẩu">
    <UAlert
      v-if="serverError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="serverError"
      class="mb-4"
    />
    <div v-if="done" class="space-y-4">
      <UAlert
        color="success"
        variant="soft"
        icon="i-lucide-circle-check"
        title="Đã đặt lại mật khẩu."
        description="Mọi phiên đăng nhập cũ đã bị đăng xuất."
      />
      <UButton :to="`/${centerSlug}/login`" block>Đăng nhập</UButton>
    </div>
    <form v-else class="space-y-4" @submit="submit">
      <UFormField label="Mã đặt lại mật khẩu" :error="form.errors.value.code" required>
        <UInput v-model="code" v-bind="codeAttrs" autocomplete="one-time-code" class="w-full" />
      </UFormField>
      <UFormField label="Mật khẩu mới" :error="form.errors.value.newPassword" required>
        <UInput
          v-model="newPassword"
          v-bind="newPasswordAttrs"
          type="password"
          autocomplete="new-password"
          class="w-full"
        />
      </UFormField>
      <UFormField
        label="Nhập lại mật khẩu mới"
        :error="form.errors.value.confirmPassword"
        required
      >
        <UInput
          v-model="confirmPassword"
          v-bind="confirmPasswordAttrs"
          type="password"
          autocomplete="new-password"
          class="w-full"
        />
      </UFormField>
      <UButton type="submit" block :loading="form.isSubmitting.value">
        Đặt lại mật khẩu
      </UButton>
    </form>
    <p class="mt-4 text-center text-sm">
      <ULink :to="`/${centerSlug}/login`" class="text-primary">Quay lại đăng nhập</ULink>
    </p>
  </AuthCard>
</template>
