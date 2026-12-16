<script setup lang="ts">
// Entry point: signed-in users go to the portal, everyone else to the
// login page of the last used center.
definePageMeta({ layout: false });

const auth = useAuthStore();
onMounted(async () => {
  await auth.restore();
  await navigateTo(
    auth.isSignedIn ? '/dashboard' : `/${auth.centerSlug ?? 'trung-tam'}/login`,
  );
});
</script>

<template>
  <div class="flex min-h-screen items-center justify-center">
    <UIcon name="i-lucide-loader-circle" class="size-6 animate-spin" aria-label="Đang tải" />
  </div>
</template>
