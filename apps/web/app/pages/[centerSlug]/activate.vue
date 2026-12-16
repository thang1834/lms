<script setup lang="ts">
import { useForm } from 'vee-validate';


// Activate an invited account: the owner sets the first password with
// the one-time activation code handed over by the center admin.
definePageMeta({ layout: 'auth' });

const route = useRoute();
const api = useApi();
const centerSlug = computed(() => String(route.params.centerSlug ?? ''));
const done = ref(false);
const serverError = ref<string | null>(null);

const form = useForm({ validationSchema: toTypedSchema(activateSchema) });
const [code, codeAttrs] = form.defineField('code');
const [newPassword, newPasswordAttrs] = form.defineField('newPassword');
const [confirmPassword, confirmPasswordAttrs] = form.defineField('confirmPassword');

const submit = form.handleSubmit(async (values) => {
  serverError.value = null;
  try {
    await api.post('/api/v1/auth/activate', {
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
  <AuthCard
    :center-slug="centerSlug"
    title="Kích hoạt tài khoản"
    subtitle="Nhập mã kích hoạt trung tâm đã gửi và đặt mật khẩu của bạn"
  >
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
        title="Tài khoản đã được kích hoạt."
      />
      <UButton :to="`/${centerSlug}/login`" block>Đăng nhập</UButton>
    </div>
    <form v-else class="space-y-4" @submit="submit">
      <UFormField label="Mã kích hoạt" :error="form.errors.value.code" required>
        <UInput v-model="code" v-bind="codeAttrs" autocomplete="one-time-code" class="w-full" />
      </UFormField>
      <UFormField label="Mật khẩu" :error="form.errors.value.newPassword" required>
        <UInput
          v-model="newPassword"
          v-bind="newPasswordAttrs"
          type="password"
          autocomplete="new-password"
          class="w-full"
        />
      </UFormField>
      <UFormField label="Nhập lại mật khẩu" :error="form.errors.value.confirmPassword" required>
        <UInput
          v-model="confirmPassword"
          v-bind="confirmPasswordAttrs"
          type="password"
          autocomplete="new-password"
          class="w-full"
        />
      </UFormField>
      <UButton type="submit" block :loading="form.isSubmitting.value">
        Kích hoạt tài khoản
      </UButton>
    </form>
    <p class="mt-4 text-center text-sm">
      <ULink :to="`/${centerSlug}/login`" class="text-primary">Quay lại đăng nhập</ULink>
    </p>
  </AuthCard>
</template>
