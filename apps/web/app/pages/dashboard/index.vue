<script setup lang="ts">
// Portal home: real account data from /auth/me, role-aware summary
// cards. Domains without an API yet show an explicit empty state
// instead of invented numbers (four-state rule).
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

const roleCards = computed(() => {
  const cards: { title: string; icon: string; description: string }[] = [];
  const roles = auth.roles;
  if (roles.includes('PLATFORM_ADMIN')) {
    cards.push({
      title: 'Trung tâm khách hàng & gói dịch vụ',
      icon: 'i-lucide-building-2',
      description: 'Quản lý tenant, gói dịch vụ, dùng thử và khoá/mở trung tâm.',
    });
  }
  if (roles.some((role) => ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].includes(role))) {
    cards.push({
      title: 'Vận hành trung tâm',
      icon: 'i-lucide-school',
      description: 'Lớp học, lịch học, ghi danh và học phí của trung tâm.',
    });
  }
  if (roles.some((role) => ['CLASS_COORDINATOR', 'TEACHER', 'TA', 'EXAMINER'].includes(role))) {
    cards.push({
      title: 'Lớp phụ trách',
      icon: 'i-lucide-users-round',
      description: 'Lịch dạy, điểm danh và học viên trong lớp bạn phụ trách.',
    });
  }
  if (roles.includes('STUDENT')) {
    cards.push({
      title: 'Học tập của tôi',
      icon: 'i-lucide-book-open',
      description: 'Lịch học, bài tập và kết quả học tập của bạn.',
    });
  }
  if (roles.includes('PARENT')) {
    cards.push({
      title: 'Con của tôi',
      icon: 'i-lucide-heart-handshake',
      description: 'Lịch học, điểm danh và thông báo về con bạn.',
    });
  }
  return cards;
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Tổng quan</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Xin chào {{ auth.user?.fullName }} — {{ auth.roles.map(roleLabel).join(', ') }}
      </p>
    </div>

    <div v-if="loading" class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-32" />
    </div>

    <UAlert
      v-else-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    />

    <template v-else>
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <UCard>
          <div class="flex items-start gap-3">
            <UIcon name="i-lucide-shield-check" class="mt-0.5 size-5 text-primary" />
            <div>
              <p class="font-medium">Bảo mật tài khoản</p>
              <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                Xác thực hai lớp:
                <strong>{{ auth.user?.twoFactorEnabled ? 'đã bật' : 'chưa bật' }}</strong>
              </p>
              <UButton to="/dashboard/me" size="sm" variant="soft" class="mt-3">
                Xem hồ sơ
              </UButton>
            </div>
          </div>
        </UCard>

        <UCard v-for="card in roleCards" :key="card.title">
          <div class="flex items-start gap-3">
            <UIcon :name="card.icon" class="mt-0.5 size-5 text-primary" />
            <div>
              <p class="font-medium">{{ card.title }}</p>
              <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                {{ card.description }}
              </p>
              <UBadge color="neutral" variant="subtle" class="mt-3">Sắp ra mắt</UBadge>
            </div>
          </div>
        </UCard>
      </div>

      <UCard v-if="roleCards.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-inbox" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Chưa có nội dung cho vai trò của bạn</p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Liên hệ quản trị viên trung tâm nếu bạn cần được gán vai trò.
          </p>
        </div>
      </UCard>
    </template>
  </div>
</template>
