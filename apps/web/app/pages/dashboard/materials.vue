<script setup lang="ts">
import type {
  Class,
  ClassMaterials,
  CreateMaterialRequest,
  MaterialIssuance,
  MaterialItemType,
  NotReceivedMaterial,
} from '@lms/api-client';

// Student materials tracker (phase 5, issue #9, FR-COORD-MAT-01):
// the welcome kit per student (uniform with size S/M/L/XL, notebook,
// backpack, printed textbook kit) moves pending (prepared) -> issued
// (handed over) -> returned (taken back). The class roster shows
// every item state per student plus per-item counts, and the
// not-received list surfaces students still missing an item so
// nobody is skipped in the first week.
const api = useApi();
const toast = useToast();

const ITEM_LABELS: Record<string, string> = {
  uniform: 'Đồng phục',
  notebook: 'Sổ tay',
  backpack: 'Balo',
  textbook_kit: 'Giáo trình / welcome kit',
};
const STATUS_LABELS: Record<string, string> = {
  not_received: 'Chưa nhận',
  pending: 'Đã chuẩn bị',
  issued: 'Đã nhận',
  returned: 'Đã thu hồi',
};
const STATUS_COLORS: Record<string, 'error' | 'warning' | 'success' | 'neutral'> = {
  not_received: 'error',
  pending: 'warning',
  issued: 'success',
  returned: 'neutral',
};

const classes = ref<Class[]>([]);
const classId = ref('');
const roster = ref<ClassMaterials | null>(null);
const rosterTotal = ref(0);
const rosterPage = ref(1);
const rosterLoading = ref(false);
const actionId = ref<string | null>(null);
const preparingKey = ref<string | null>(null);

const classOptions = computed(() =>
  classes.value.map((cls) => ({ label: `${cls.code} — ${cls.name}`, value: cls.id })),
);

async function loadClasses() {
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
    if (result.items.length > 0 && !classId.value) {
      classId.value = result.items[0]?.id ?? '';
    }
  } catch {
    classes.value = [];
  }
}

async function loadRoster() {
  if (!classId.value) return;
  rosterLoading.value = true;
  try {
    const result = await api.getWithMeta<ClassMaterials>(
      `/api/v1/coordinator/classes/${classId.value}/materials?page=${rosterPage.value}&perPage=20`,
    );
    roster.value = result.data;
    rosterTotal.value = result.meta?.total ?? result.data.students.length;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    roster.value = null;
    rosterTotal.value = 0;
  } finally {
    rosterLoading.value = false;
  }
}

// Uniform size picked per student before preparing.
const uniformSizes = reactive<Record<string, string>>({});

async function prepare(
  studentId: string,
  itemType: MaterialItemType,
  forClassId: string,
) {
  const key = `${studentId}-${itemType}`;
  if (preparingKey.value) return;
  if (itemType === 'uniform' && !uniformSizes[studentId]) {
    toast.add({ title: 'Chọn size đồng phục (S/M/L/XL) trước khi chuẩn bị.', color: 'error' });
    return;
  }
  preparingKey.value = key;
  try {
    const body: CreateMaterialRequest = {
      classId: forClassId,
      studentId,
      itemType,
      size: itemType === 'uniform' ? uniformSizes[studentId] : null,
    };
    await api.post<MaterialIssuance>('/api/v1/coordinator/materials', body);
    toast.add({
      title: `Đã chuẩn bị ${ITEM_LABELS[itemType] ?? itemType}; bấm Bàn giao khi trao cho học viên.`,
      color: 'success',
    });
    await Promise.all([loadRoster(), loadNotReceived()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    preparingKey.value = null;
  }
}

async function transition(issuanceId: string, action: 'deliver' | 'return') {
  if (actionId.value) return;
  actionId.value = issuanceId;
  try {
    await api.put<MaterialIssuance>(`/api/v1/coordinator/materials/${issuanceId}/${action}`);
    toast.add({
      title: action === 'deliver' ? 'Đã bàn giao học liệu cho học viên.' : 'Đã thu hồi học liệu.',
      color: 'success',
    });
    await Promise.all([loadRoster(), loadNotReceived()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    actionId.value = null;
  }
}

// --- Not-received list ------------------------------------------------
const notReceived = ref<NotReceivedMaterial[]>([]);
const notReceivedTotal = ref(0);
const notReceivedPage = ref(1);
const notReceivedLoading = ref(false);

async function loadNotReceived() {
  notReceivedLoading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(notReceivedPage.value),
      perPage: '20',
    });
    if (classId.value) params.set('classId', classId.value);
    const result = await api.getPage<NotReceivedMaterial>(
      `/api/v1/coordinator/materials/not-received?${params.toString()}`,
    );
    notReceived.value = result.items;
    notReceivedTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    notReceived.value = [];
    notReceivedTotal.value = 0;
  } finally {
    notReceivedLoading.value = false;
  }
}

watch(classId, () => {
  rosterPage.value = 1;
  notReceivedPage.value = 1;
  void loadRoster();
  void loadNotReceived();
});
watch(rosterPage, loadRoster);
watch(notReceivedPage, loadNotReceived);
onMounted(loadClasses);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Cấp phát học liệu</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Quản lý cấp phát đồng phục (size S/M/L/XL), sổ tay, balo và giáo trình/welcome kit theo
        từng học viên: chuẩn bị, bàn giao, thu hồi; danh sách chưa nhận giúp không bỏ sót học viên
        trong tuần đầu khai giảng.
      </p>
    </div>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Lớp học">
        <USelect
          v-model="classId"
          :items="classOptions"
          placeholder="Chọn lớp học"
          class="w-72"
        />
      </UFormField>
      <UButton
        icon="i-lucide-refresh-cw"
        variant="soft"
        :loading="rosterLoading"
        @click="loadRoster"
      >
        Làm mới
      </UButton>
      <UBadge color="neutral" variant="soft">{{ rosterTotal }} học viên</UBadge>
    </div>

    <div v-if="roster" class="grid gap-3 sm:grid-cols-4">
      <UCard v-for="slot in roster.summary" :key="slot.itemType">
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          {{ ITEM_LABELS[slot.itemType] ?? slot.itemType }}
        </p>
        <p class="mt-1 text-2xl font-semibold">
          {{ slot.issued }}<span class="text-base text-neutral-400">/{{ rosterTotal }} đã nhận</span>
        </p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Đã chuẩn bị {{ slot.pending }} · chưa nhận {{ slot.notReceived }}
        </p>
      </UCard>
    </div>

    <div v-if="rosterLoading && !roster" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-24" />
    </div>
    <UCard v-else-if="!roster || roster.students.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-backpack" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Lớp chưa có học viên đang ghi danh</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Học viên ghi danh vào lớp sẽ xuất hiện ở đây để cấp phát học liệu.
        </p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-3">
        <li v-for="student in roster.students" :key="student.studentId">
          <UCard>
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-medium">{{ student.studentName }}</span>
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ student.studentEmail }}
              </span>
            </div>
            <ul class="mt-3 space-y-2">
              <li
                v-for="item in student.items"
                :key="item.itemType"
                class="flex flex-wrap items-center gap-2"
              >
                <span class="w-44 text-sm">{{ ITEM_LABELS[item.itemType] ?? item.itemType }}</span>
                <UBadge :color="STATUS_COLORS[item.status] ?? 'neutral'" variant="soft">
                  {{ STATUS_LABELS[item.status] ?? item.status }}
                  <template v-if="item.size">· size {{ item.size }}</template>
                </UBadge>
                <USelect
                  v-if="item.itemType === 'uniform' && item.status !== 'issued' && item.status !== 'pending'"
                  v-model="uniformSizes[student.studentId]"
                  :items="[
                    { label: 'Size S', value: 'S' },
                    { label: 'Size M', value: 'M' },
                    { label: 'Size L', value: 'L' },
                    { label: 'Size XL', value: 'XL' },
                  ]"
                  placeholder="Chọn size"
                  class="w-32"
                />
                <UButton
                  v-if="item.status === 'not_received' || item.status === 'returned'"
                  size="sm"
                  variant="soft"
                  :loading="preparingKey === `${student.studentId}-${item.itemType}`"
                  @click="prepare(student.studentId, item.itemType, roster.classId)"
                >
                  Chuẩn bị
                </UButton>
                <UButton
                  v-if="item.status === 'pending' && item.issuanceId"
                  size="sm"
                  icon="i-lucide-package-check"
                  :loading="actionId === item.issuanceId"
                  @click="transition(item.issuanceId, 'deliver')"
                >
                  Bàn giao
                </UButton>
                <UButton
                  v-if="item.status === 'issued' && item.issuanceId"
                  size="sm"
                  variant="soft"
                  color="neutral"
                  :loading="actionId === item.issuanceId"
                  @click="transition(item.issuanceId, 'return')"
                >
                  Thu hồi
                </UButton>
              </li>
            </ul>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination v-model:page="rosterPage" :total="rosterTotal" :items-per-page="20" />
      </div>
    </template>

    <div class="flex flex-wrap items-end gap-3">
      <h2 class="text-lg font-semibold">Chưa nhận học liệu</h2>
      <UButton
        icon="i-lucide-refresh-cw"
        variant="soft"
        :loading="notReceivedLoading"
        @click="loadNotReceived"
      >
        Làm mới
      </UButton>
      <UBadge color="neutral" variant="soft">{{ notReceivedTotal }} mục chưa nhận</UBadge>
    </div>

    <UCard v-if="!notReceivedLoading && notReceived.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-package-check" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Mọi học viên đã nhận đủ học liệu</p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-2">
        <li v-for="item in notReceived" :key="`${item.studentId}-${item.itemType}`">
          <UCard>
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-medium">{{ item.studentName }}</span>
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ item.classCode }} — {{ item.className }}
              </span>
              <UBadge color="info" variant="soft">
                {{ ITEM_LABELS[item.itemType] ?? item.itemType }}
                <template v-if="item.size">· size {{ item.size }}</template>
              </UBadge>
              <UBadge :color="STATUS_COLORS[item.status] ?? 'neutral'" variant="soft">
                {{ STATUS_LABELS[item.status] ?? item.status }}
              </UBadge>
              <UButton
                v-if="item.status === 'pending' && item.issuanceId"
                size="sm"
                icon="i-lucide-package-check"
                :loading="actionId === item.issuanceId"
                @click="transition(item.issuanceId, 'deliver')"
              >
                Bàn giao
              </UButton>
            </div>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination
          v-model:page="notReceivedPage"
          :total="notReceivedTotal"
          :items-per-page="20"
        />
      </div>
    </template>
  </div>
</template>
