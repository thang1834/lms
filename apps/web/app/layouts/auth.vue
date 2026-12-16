<script setup lang="ts">
// Centered card layout for public auth pages, with a light/dark toggle.
const colorMode = useColorMode();
</script>

<template>
  <div class="flex min-h-screen flex-col bg-neutral-50 dark:bg-neutral-950">
    <header class="flex items-center justify-between px-4 py-3 sm:px-6">
      <span class="text-sm font-semibold tracking-tight">LMS Center Platform</span>
      <UButton
        :icon="colorMode.value === 'dark' ? 'i-lucide-sun' : 'i-lucide-moon'"
        color="neutral"
        variant="ghost"
        aria-label="Đổi giao diện sáng/tối"
        @click="colorMode.preference = colorMode.value === 'dark' ? 'light' : 'dark'"
      />
    </header>
    <main class="flex flex-1 items-start justify-center px-4 py-8 sm:items-center">
      <div class="w-full max-w-md">
        <slot />
      </div>
    </main>
  </div>
</template>
