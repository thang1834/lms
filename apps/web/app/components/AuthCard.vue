<script setup lang="ts">
import type { WebsiteSettings } from '@lms/api-client';

/**
 * Auth page card with center branding from the public website
 * settings. Branding failure never blocks sign-in: the card falls
 * back to the platform name (loading / empty / error states collapse
 * into the fallback, per the four-state rule for decorative data).
 */
const props = defineProps<{ centerSlug: string; title: string; subtitle?: string }>();

const api = useApi();
const settings = ref<WebsiteSettings | null>(null);

onMounted(async () => {
  try {
    settings.value = await api.get<WebsiteSettings>(
      `/api/v1/settings/website?centerSlug=${encodeURIComponent(props.centerSlug)}`,
    );
  } catch {
    settings.value = null;
  }
});
</script>

<template>
  <UCard>
    <div class="mb-6 text-center">
      <img
        v-if="settings?.logoUrl"
        :src="settings.logoUrl"
        :alt="settings.siteTitle"
        class="mx-auto mb-3 h-12 object-contain"
      >
      <p class="text-sm font-medium text-neutral-500 dark:text-neutral-400">
        {{ settings?.siteTitle ?? 'LMS Center Platform' }}
      </p>
      <h1 class="mt-1 text-xl font-semibold tracking-tight">{{ title }}</h1>
      <p v-if="subtitle" class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        {{ subtitle }}
      </p>
    </div>
    <slot />
  </UCard>
</template>
