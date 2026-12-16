<script setup lang="ts">
// Own profile from /auth/me: identity, roles and two-factor status.
const auth = useAuthStore();
const loading = ref(true);
const loadError = ref<string | null>(null);

onMounted(async () => {
  try {
    await auth.fetchMe();
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
});
</script>

<template>
  <div class="space-y-6">
    <h1 class="text-2xl font-semibold tracking-tight">Hồ sơ của tôi</h1>

    <USkeleton v-if="loading" class="h-64" aria-busy="true" />
    <UAlert
      v-else-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    />
    <UCard v-else-if="auth.user">
      <dl class="grid gap-4 sm:grid-cols-2">
        <div>
          <dt class="text-sm text-neutral-500 dark:text-neutral-400">Họ tên</dt>
          <dd class="font-medium">{{ auth.user.fullName }}</dd>
        </div>
        <div>
          <dt class="text-sm text-neutral-500 dark:text-neutral-400">Email</dt>
          <dd class="font-medium">{{ auth.user.email }}</dd>
        </div>
        <div>
          <dt class="text-sm text-neutral-500 dark:text-neutral-400">Vai trò</dt>
          <dd class="mt-1 flex flex-wrap gap-1">
            <UBadge v-for="role in auth.roles" :key="role" color="neutral" variant="subtle">
              {{ roleLabel(role) }}
            </UBadge>
          </dd>
        </div>
        <div>
          <dt class="text-sm text-neutral-500 dark:text-neutral-400">Xác thực hai lớp</dt>
          <dd class="font-medium">
            {{ auth.user.twoFactorEnabled ? 'Đã bật' : 'Chưa bật' }}
          </dd>
        </div>
      </dl>
      <div class="mt-6 flex flex-wrap gap-2">
        <UButton to="/dashboard/change-password" icon="i-lucide-key-round" variant="soft">
          Đổi mật khẩu
        </UButton>
        <UButton
          to="/dashboard/sessions"
          icon="i-lucide-monitor-smartphone"
          color="neutral"
          variant="soft"
        >
          Phiên đăng nhập
        </UButton>
      </div>
    </UCard>
  </div>
</template>
