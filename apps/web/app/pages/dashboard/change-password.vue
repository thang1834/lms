<script setup lang="ts">
import { useForm } from 'vee-validate';


// Change password, including the forced change after an admin reset.
// The backend revokes every session, so the user signs in again.
const auth = useAuthStore();
const api = useApi();
const serverError = ref<string | null>(null);
const forced = computed(() => auth.user?.mustChangePassword === true);

const form = useForm({ validationSchema: toTypedSchema(changePasswordSchema) });
const [currentPassword, currentPasswordAttrs] = form.defineField('currentPassword');
const [newPassword, newPasswordAttrs] = form.defineField('newPassword');
const [confirmPassword, confirmPasswordAttrs] = form.defineField('confirmPassword');

const submit = form.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await api.post('/api/v1/auth/change-password', {
      currentPassword: values.currentPassword,
      newPassword: values.newPassword,
    });
    const slug = auth.centerSlug ?? 'trung-tam';
    auth.clearSession();
    await navigateTo(`/${slug}/login`);
  } catch (error) {
    serverError.value = errorMessage(error);
  }
});
</script>

<template>
  <div class="mx-auto max-w-md space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Đổi mật khẩu</h1>
      <p v-if="forced" class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Quản trị viên đã đặt mật khẩu tạm cho bạn. Hãy đặt mật khẩu mới để tiếp tục.
      </p>
    </div>

    <UAlert
      v-if="serverError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="serverError"
    />

    <UCard>
      <form class="space-y-4" @submit="submit">
        <UFormField
          label="Mật khẩu hiện tại"
          :error="form.errors.value.currentPassword"
          required
        >
          <UInput
            v-model="currentPassword"
            v-bind="currentPasswordAttrs"
            type="password"
            autocomplete="current-password"
            class="w-full"
          />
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
          Đổi mật khẩu
        </UButton>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Sau khi đổi, mọi phiên đăng nhập sẽ bị đăng xuất và bạn cần đăng nhập lại.
        </p>
      </form>
    </UCard>
  </div>
</template>
