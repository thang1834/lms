<script setup lang="ts">
// Global search & quick actions (feature 61): header
// button + Ctrl/Cmd+K command palette over
// GET /api/v1/search. Results arrive grouped by type
// and already scoped by center and role on the server;
// this component only renders and navigates.
import type { GlobalSearchGroup, GlobalSearchHit, GlobalSearchResult } from '@lms/api-client';

const api = useApi();

const open = ref(false);
const keyword = ref('');
const groups = ref<GlobalSearchGroup[]>([]);
const loading = ref(false);
const errorMessage = ref('');
const searched = ref(false);
const activeIndex = ref(0);
const inputRef = ref<HTMLInputElement | null>(null);

const TYPE_LABELS: Record<string, string> = {
  student: 'Học viên',
  parent: 'Phụ huynh',
  staff: 'Giảng viên & nhân sự',
  class: 'Lớp học',
  course: 'Khoá học',
  subject: 'Môn học',
  assignment: 'Bài tập',
  invoice: 'Hoá đơn',
};
const TYPE_ICONS: Record<string, string> = {
  student: 'i-lucide-graduation-cap',
  parent: 'i-lucide-users',
  staff: 'i-lucide-id-card',
  class: 'i-lucide-school',
  course: 'i-lucide-book-open',
  subject: 'i-lucide-library',
  assignment: 'i-lucide-clipboard-list',
  invoice: 'i-lucide-receipt',
};

const flatItems = computed<GlobalSearchHit[]>(() =>
  groups.value.flatMap((group) => group.items),
);

let debounceTimer: ReturnType<typeof setTimeout> | undefined;
let requestSeq = 0;

async function runSearch() {
  const q = keyword.value.trim();
  if (q.length < 2) {
    groups.value = [];
    searched.value = false;
    errorMessage.value = '';
    loading.value = false;
    return;
  }
  const seq = ++requestSeq;
  loading.value = true;
  errorMessage.value = '';
  try {
    const params = new URLSearchParams({ q, limit: '5' });
    const result = await api.get<GlobalSearchResult>(`/api/v1/search?${params.toString()}`);
    if (seq !== requestSeq) return;
    groups.value = result.groups;
    searched.value = true;
    activeIndex.value = 0;
  } catch {
    if (seq !== requestSeq) return;
    groups.value = [];
    searched.value = true;
    errorMessage.value = 'Không tìm kiếm được lúc này. Vui lòng thử lại.';
  } finally {
    if (seq === requestSeq) loading.value = false;
  }
}

watch(keyword, () => {
  if (debounceTimer) clearTimeout(debounceTimer);
  debounceTimer = setTimeout(runSearch, 250);
});

function openPalette() {
  open.value = true;
  nextTick(() => inputRef.value?.focus());
}

function closePalette() {
  open.value = false;
}

async function choose(hit: GlobalSearchHit) {
  closePalette();
  await navigateTo(hit.path);
}

function onPaletteKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape') {
    event.preventDefault();
    closePalette();
  } else if (event.key === 'ArrowDown') {
    event.preventDefault();
    activeIndex.value = Math.min(activeIndex.value + 1, Math.max(flatItems.value.length - 1, 0));
  } else if (event.key === 'ArrowUp') {
    event.preventDefault();
    activeIndex.value = Math.max(activeIndex.value - 1, 0);
  } else if (event.key === 'Enter') {
    const hit = flatItems.value[activeIndex.value];
    if (hit) {
      event.preventDefault();
      void choose(hit);
    }
  }
}

function onGlobalKeydown(event: KeyboardEvent) {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
    event.preventDefault();
    if (open.value) closePalette();
    else openPalette();
  }
}

onMounted(() => window.addEventListener('keydown', onGlobalKeydown));
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onGlobalKeydown);
  if (debounceTimer) clearTimeout(debounceTimer);
});
</script>

<template>
  <div>
    <UButton
      icon="i-lucide-search"
      color="neutral"
      variant="ghost"
      aria-label="Tìm kiếm toàn cục (Ctrl+K)"
      @click="openPalette"
    >
      <span class="hidden lg:inline">Tìm kiếm</span>
      <UKbd class="hidden lg:inline-flex">Ctrl K</UKbd>
    </UButton>

    <div
      v-if="open"
      class="fixed inset-0 z-50 flex items-start justify-center bg-neutral-950/50 px-4 pt-16 sm:pt-24"
      role="dialog"
      aria-modal="true"
      aria-label="Tìm kiếm toàn cục"
      @click.self="closePalette"
    >
      <div
        class="w-full max-w-xl overflow-hidden rounded-xl border border-neutral-200 bg-white shadow-xl dark:border-neutral-800 dark:bg-neutral-900"
        @keydown="onPaletteKeydown"
      >
        <div class="flex items-center gap-2 border-b border-neutral-200 px-4 py-3 dark:border-neutral-800">
          <UIcon name="i-lucide-search" class="size-5 shrink-0 text-neutral-400" />
          <input
            ref="inputRef"
            v-model="keyword"
            type="text"
            class="w-full bg-transparent text-base outline-none placeholder:text-neutral-400"
            placeholder="Tìm học viên, lớp, khoá học, mã hoá đơn…"
            aria-label="Từ khoá tìm kiếm"
          >
          <UButton
            icon="i-lucide-x"
            color="neutral"
            variant="ghost"
            size="sm"
            aria-label="Đóng tìm kiếm"
            @click="closePalette"
          />
        </div>

        <div class="max-h-[60vh] overflow-y-auto p-2">
          <p v-if="keyword.trim().length < 2" class="px-3 py-6 text-center text-sm text-neutral-500 dark:text-neutral-400">
            Nhập ít nhất 2 ký tự. Tìm không dấu vẫn ra kết quả có dấu.
          </p>
          <p v-else-if="loading" class="px-3 py-6 text-center text-sm text-neutral-500 dark:text-neutral-400" role="status">
            Đang tìm kiếm…
          </p>
          <p v-else-if="errorMessage" class="px-3 py-6 text-center text-sm text-red-600 dark:text-red-400" role="alert">
            {{ errorMessage }}
          </p>
          <p
            v-else-if="searched && groups.length === 0"
            class="px-3 py-6 text-center text-sm text-neutral-500 dark:text-neutral-400"
          >
            Không có kết quả phù hợp trong phạm vi của bạn.
          </p>
          <template v-else>
            <div v-for="group in groups" :key="group.type" class="mb-2 last:mb-0">
              <p class="px-3 pt-2 pb-1 text-xs font-semibold tracking-wide text-neutral-500 uppercase dark:text-neutral-400">
                {{ TYPE_LABELS[group.type] ?? group.type }}
              </p>
              <button
                v-for="hit in group.items"
                :key="`${hit.type}-${hit.id}`"
                type="button"
                class="flex w-full items-center gap-3 rounded-lg px-3 py-2 text-left"
                :class="
                  flatItems[activeIndex]?.id === hit.id && flatItems[activeIndex]?.type === hit.type
                    ? 'bg-neutral-100 dark:bg-neutral-800'
                    : 'hover:bg-neutral-50 dark:hover:bg-neutral-800/60'
                "
                @click="choose(hit)"
                @mouseenter="activeIndex = flatItems.findIndex((item) => item.id === hit.id && item.type === hit.type)"
              >
                <UIcon :name="TYPE_ICONS[hit.type] ?? 'i-lucide-search'" class="size-5 shrink-0 text-neutral-400" />
                <span class="min-w-0">
                  <span class="block truncate text-sm font-medium">{{ hit.title }}</span>
                  <span v-if="hit.subtitle" class="block truncate text-xs text-neutral-500 dark:text-neutral-400">
                    {{ hit.subtitle }}
                  </span>
                </span>
              </button>
              <p v-if="group.hasMore" class="px-3 py-1 text-xs text-neutral-500 dark:text-neutral-400">
                Còn kết quả khác — gõ thêm để thu hẹp.
              </p>
            </div>
          </template>
        </div>

        <div class="border-t border-neutral-200 px-4 py-2 text-xs text-neutral-500 dark:border-neutral-800 dark:text-neutral-400">
          ↑↓ chọn · Enter mở · Esc đóng
        </div>
      </div>
    </div>
  </div>
</template>
</template>
</atem:invoke>
</atem:function_calls>