<script setup lang="ts">
// Portal shell: permission-aware sidebar, current center/user header,
// light/dark toggle and sign-out (ui-design-rules.md app shell).
const auth = useAuthStore();
const notifications = useNotificationsStore();
const route = useRoute();
const colorMode = useColorMode();
const toast = useToast();
const platform = usePlatform();
const clientExperience = useClientExperience();

// Real-time notifications (feature 98): the socket + badge
// live for the whole signed-in portal session, across pages.
watch(
  () => auth.isSignedIn,
  (signedIn) => {
    if (signedIn) notifications.start();
    else notifications.stop();
  },
  { immediate: true },
);
watch(
  () => notifications.lastCreated,
  (created) => {
    if (!created || route.path === '/dashboard/notifications') return;
    toast.add({
      title: created.title,
      description: created.body,
      color: 'info',
      actions: [
        {
          label: 'Xem thông báo',
          onClick: () => navigateTo('/dashboard/notifications'),
        },
      ],
    });
  },
);
const unreadLabel = computed(() =>
  notifications.unreadCount > 99 ? '99+' : String(notifications.unreadCount),
);

const items = computed(() => visibleNavItems(auth.roles));
const centerLabel = computed(() =>
  auth.roles.includes('PLATFORM_ADMIN')
    ? 'Nền tảng'
    : (auth.centerSlug ?? 'Trung tâm của bạn'),
);

async function signOut() {
  const slug = auth.centerSlug ?? 'trung-tam';
  await auth.logout();
  await navigateTo(`/${slug}/login`);
}
</script>

<template>
  <a
    href="#main-content"
    class="sr-only focus:not-sr-only focus:absolute focus:top-2 focus:left-2 focus:z-50 focus:rounded-md focus:bg-white focus:px-3 focus:py-2 focus:text-sm focus:font-medium dark:focus:bg-neutral-900"
  >
    {{ clientExperience.t('skipToContent') }}
  </a>
  <div class="flex min-h-screen bg-neutral-50 dark:bg-neutral-950">
    <aside
      class="sticky top-0 hidden h-screen w-64 shrink-0 flex-col border-r border-neutral-200 bg-white md:flex dark:border-neutral-800 dark:bg-neutral-900"
    >
      <div class="px-5 py-4">
        <p class="text-base font-semibold tracking-tight">LMS Center Platform</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">{{ centerLabel }}</p>
      </div>
      <nav class="flex-1 space-y-1 px-3" :aria-label="clientExperience.t('mainNavigation')">
        <UButton
          v-for="item in items"
          :key="item.label"
          :to="item.to"
          :icon="item.icon"
          :color="route.path === item.to ? 'primary' : 'neutral'"
          :variant="route.path === item.to ? 'soft' : 'ghost'"
          block
          class="justify-start"
        >
          {{ item.label }}
        </UButton>
      </nav>
      <div class="border-t border-neutral-200 px-5 py-4 dark:border-neutral-800">
        <p class="truncate text-sm font-medium">{{ auth.user?.fullName }}</p>
        <p class="truncate text-xs text-neutral-500 dark:text-neutral-400">
          {{ auth.user?.email }}
        </p>
        <p class="truncate text-xs text-neutral-500 dark:text-neutral-400">
          {{ platform.labelVi }}
        </p>
        <div class="mt-2 flex flex-wrap gap-1">
          <UBadge v-for="role in auth.roles" :key="role" color="neutral" variant="subtle">
            {{ roleLabel(role) }}
          </UBadge>
        </div>
      </div>
    </aside>

    <div class="flex min-w-0 flex-1 flex-col">
      <header
        class="sticky top-0 z-10 flex items-center justify-between gap-2 border-b border-neutral-200 bg-white/90 px-4 py-3 backdrop-blur sm:px-6 dark:border-neutral-800 dark:bg-neutral-900/90"
      >
        <div class="min-w-0">
          <p class="truncate text-sm font-semibold md:hidden">{{ centerLabel }}</p>
          <p class="hidden text-sm text-neutral-500 md:block dark:text-neutral-400">
            {{ clientExperience.t('greeting') }}, {{ auth.user?.fullName }}
          </p>
        </div>
        <div class="flex items-center gap-1">
          <GlobalSearch v-if="!auth.roles.includes('PLATFORM_ADMIN')" />
          <div v-if="notifications.eligible()" class="relative">
            <UButton
              icon="i-lucide-bell"
              color="neutral"
              variant="ghost"
              to="/dashboard/notifications"
              :aria-label="`Thông báo, ${notifications.unreadCount} chưa đọc`"
            />
            <UBadge
              v-if="notifications.unreadCount > 0"
              color="error"
              variant="solid"
              size="sm"
              class="pointer-events-none absolute -top-1 -right-1"
            >
              {{ unreadLabel }}
            </UBadge>
          </div>
          <UButton
            :icon="colorMode.value === 'dark' ? 'i-lucide-sun' : 'i-lucide-moon'"
            color="neutral"
            variant="ghost"
            :aria-label="clientExperience.t('toggleTheme')"
            @click="colorMode.preference = colorMode.value === 'dark' ? 'light' : 'dark'"
          />
          <UButton icon="i-lucide-log-out" color="neutral" variant="ghost" @click="signOut">
            {{ clientExperience.t('signOut') }}
          </UButton>
        </div>
      </header>

      <nav
        class="flex gap-1 overflow-x-auto px-4 py-2 md:hidden"
        :aria-label="clientExperience.t('mainNavigation')"
      >
        <UButton
          v-for="item in items"
          :key="item.label"
          :to="item.to"
          :icon="item.icon"
          size="sm"
          :color="route.path === item.to ? 'primary' : 'neutral'"
          :variant="route.path === item.to ? 'soft' : 'ghost'"
        >
          {{ item.label }}
        </UButton>
      </nav>

      <div
        v-if="!clientExperience.isOnline.value"
        role="status"
        class="border-b border-amber-200 bg-amber-50 px-4 py-2 text-sm text-amber-900 sm:px-6 dark:border-amber-900 dark:bg-amber-950 dark:text-amber-100"
      >
        {{ clientExperience.t('offline') }}
      </div>
      <main id="main-content" class="mx-auto w-full max-w-6xl flex-1 px-4 py-6 sm:px-6">
        <slot />
      </main>
    </div>
  </div>
</template>
