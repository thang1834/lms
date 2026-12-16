<script setup lang="ts">
import { useForm } from 'vee-validate';

import type { Campus, Room } from '@lms/api-client';

// Campus and room master data (phase 2, issue #5). Staff roles read;
// SUPER_ADMIN and ACADEMIC_MANAGER manage, campus delete is
// SUPER_ADMIN-only (RBAC matrix 3.3). The backend checks every
// endpoint again, so hiding buttons here is only presentation.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const CAMPUS_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  inactive: 'Tạm ngưng',
};
const ROOM_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  inactive: 'Tạm ngưng',
  maintenance: 'Bảo trì',
};
const ROOM_TYPE_LABELS: Record<string, string> = {
  classroom: 'Phòng học',
  computer_lab: 'Phòng máy tính',
  lab: 'Phòng thực hành',
  music: 'Phòng âm nhạc',
  art: 'Phòng mỹ thuật',
  meeting: 'Phòng họp',
  other: 'Khác',
};

const canRead = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'].some((role) =>
    auth.roles.includes(role),
  ),
);
const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);
const canDeleteCampus = computed(() => auth.roles.includes('SUPER_ADMIN'));

// --- Campuses -------------------------------------------------------
const campuses = ref<Campus[]>([]);
const campusTotal = ref(0);
const campusPage = ref(1);
const campusPerPage = ref(20);
const campusSearch = ref('');
const campusStatus = ref('all');
const campusesLoading = ref(true);
const campusesError = ref<string | null>(null);
/** Every live campus (for the room form/filter selects), capped at 100. */
const allCampuses = ref<Campus[]>([]);

async function loadCampuses() {
  if (!canRead.value) {
    campusesLoading.value = false;
    return;
  }
  campusesLoading.value = true;
  campusesError.value = null;
  const params = new URLSearchParams({
    page: String(campusPage.value),
    perPage: String(campusPerPage.value),
  });
  if (campusSearch.value.trim()) params.set('search', campusSearch.value.trim());
  if (campusStatus.value !== 'all') params.set('status', campusStatus.value);
  try {
    const result = await api.getPage<Campus>(`/api/v1/campuses?${params}`);
    campuses.value = result.items;
    campusTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    campusesError.value = errorMessage(error);
  } finally {
    campusesLoading.value = false;
  }
}

async function loadAllCampuses() {
  if (!canRead.value) return;
  try {
    const result = await api.getPage<Campus>('/api/v1/campuses?page=1&perPage=100');
    allCampuses.value = result.items;
  } catch {
    // Selects degrade to the current page of campuses; the tables
    // surface their own load errors.
    allCampuses.value = campuses.value;
  }
}

// --- Rooms ----------------------------------------------------------
const rooms = ref<Room[]>([]);
const roomTotal = ref(0);
const roomPage = ref(1);
const roomPerPage = ref(20);
const roomSearch = ref('');
const roomStatus = ref('all');
const roomCampusFilter = ref('all');
const roomTypeFilter = ref('all');
const roomsLoading = ref(true);
const roomsError = ref<string | null>(null);

async function loadRooms() {
  if (!canRead.value) {
    roomsLoading.value = false;
    return;
  }
  roomsLoading.value = true;
  roomsError.value = null;
  const params = new URLSearchParams({
    page: String(roomPage.value),
    perPage: String(roomPerPage.value),
  });
  if (roomSearch.value.trim()) params.set('search', roomSearch.value.trim());
  if (roomStatus.value !== 'all') params.set('status', roomStatus.value);
  if (roomCampusFilter.value !== 'all') params.set('campusId', roomCampusFilter.value);
  if (roomTypeFilter.value !== 'all') params.set('roomType', roomTypeFilter.value);
  try {
    const result = await api.getPage<Room>(`/api/v1/rooms?${params}`);
    rooms.value = result.items;
    roomTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    roomsError.value = errorMessage(error);
  } finally {
    roomsLoading.value = false;
  }
}

async function reloadAll() {
  await Promise.all([loadCampuses(), loadRooms()]);
  await loadAllCampuses();
}

function debounceLoad(search: Ref<string>, page: Ref<number>, load: () => Promise<void>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  watch(search, () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      page.value = 1;
      void load();
    }, 400);
  });
}
debounceLoad(campusSearch, campusPage, loadCampuses);
debounceLoad(roomSearch, roomPage, loadRooms);
watch([campusStatus, campusPerPage], () => {
  campusPage.value = 1;
  void loadCampuses();
});
watch([roomStatus, roomCampusFilter, roomTypeFilter, roomPerPage], () => {
  roomPage.value = 1;
  void loadRooms();
});
watch(campusPage, loadCampuses);
watch(roomPage, loadRooms);
onMounted(reloadAll);

// --- Panels ---------------------------------------------------------
type Panel =
  | { kind: 'create-campus' }
  | { kind: 'edit-campus'; campus: Campus }
  | { kind: 'delete-campus'; campus: Campus }
  | { kind: 'create-room' }
  | { kind: 'edit-room'; room: Room }
  | { kind: 'delete-room'; room: Room }
  | null;
const panel = ref<Panel>(null);
const panelError = ref<string | null>(null);
const busy = ref(false);

const campusForm = useForm({
  validationSchema: toTypedSchema(campusSchema),
  initialValues: { code: '', name: '', address: '', phone: '', status: 'active' as 'active' | 'inactive' },
});
const [campusCode, campusCodeAttrs] = campusForm.defineField('code');
const [campusName, campusNameAttrs] = campusForm.defineField('name');
const [campusAddress, campusAddressAttrs] = campusForm.defineField('address');
const [campusPhone, campusPhoneAttrs] = campusForm.defineField('phone');
const [campusStatusField] = campusForm.defineField('status');

const roomForm = useForm({
  validationSchema: toTypedSchema(roomSchema),
  initialValues: {
    campusId: '',
    code: '',
    name: '',
    capacity: 30,
    roomType: 'classroom' as 'classroom' | 'computer_lab' | 'lab' | 'music' | 'art' | 'meeting' | 'other',
    status: 'active' as 'active' | 'inactive' | 'maintenance',
  },
});
const [roomCampusId] = roomForm.defineField('campusId');
const [roomCode, roomCodeAttrs] = roomForm.defineField('code');
const [roomName, roomNameAttrs] = roomForm.defineField('name');
const [roomCapacity, roomCapacityAttrs] = roomForm.defineField('capacity');
const [roomTypeField] = roomForm.defineField('roomType');
const [roomStatusField] = roomForm.defineField('status');

function openPanel(next: Panel) {
  panel.value = next;
  panelError.value = null;
  if (next?.kind === 'create-campus') {
    campusForm.resetForm({
      values: { code: '', name: '', address: '', phone: '', status: 'active' },
    });
  }
  if (next?.kind === 'edit-campus') {
    campusForm.resetForm({
      values: {
        code: next.campus.code,
        name: next.campus.name,
        address: next.campus.address ?? '',
        phone: next.campus.phone ?? '',
        status: next.campus.status === 'inactive' ? 'inactive' : 'active',
      },
    });
  }
  if (next?.kind === 'create-room') {
    roomForm.resetForm({
      values: {
        campusId: allCampuses.value[0]?.id ?? '',
        code: '',
        name: '',
        capacity: 30,
        roomType: 'classroom',
        status: 'active',
      },
    });
  }
  if (next?.kind === 'edit-room') {
    roomForm.resetForm({
      values: {
        campusId: next.room.campusId,
        code: next.room.code,
        name: next.room.name,
        capacity: next.room.capacity,
        roomType: next.room.roomType as 'classroom' | 'computer_lab' | 'lab' | 'music' | 'art' | 'meeting' | 'other',
        status: next.room.status as 'active' | 'inactive' | 'maintenance',
      },
    });
  }
}

function closePanel() {
  panel.value = null;
  panelError.value = null;
}

const submitCampus = campusForm.handleSubmit(async (values) => {
  panelError.value = null;
  const body = {
    name: values.name,
    address: values.address?.trim() ? values.address.trim() : null,
    phone: values.phone?.trim() ? values.phone.trim() : null,
    status: values.status,
  };
  try {
    if (panel.value?.kind === 'edit-campus') {
      await api.put<Campus>(`/api/v1/campuses/${panel.value.campus.id}`, body);
      toast.add({ title: 'Đã cập nhật cơ sở.', color: 'success' });
    } else {
      await api.post<Campus>('/api/v1/campuses', { code: values.code, ...body });
      toast.add({ title: 'Đã tạo cơ sở.', color: 'success' });
    }
    closePanel();
    await reloadAll();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

const submitRoom = roomForm.handleSubmit(async (values) => {
  panelError.value = null;
  const body = {
    campusId: values.campusId,
    name: values.name,
    capacity: values.capacity,
    roomType: values.roomType,
    status: values.status,
  };
  try {
    if (panel.value?.kind === 'edit-room') {
      await api.put<Room>(`/api/v1/rooms/${panel.value.room.id}`, body);
      toast.add({ title: 'Đã cập nhật phòng học.', color: 'success' });
    } else {
      await api.post<Room>('/api/v1/rooms', { code: values.code, ...body });
      toast.add({ title: 'Đã tạo phòng học.', color: 'success' });
    }
    closePanel();
    await reloadAll();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

async function confirmDelete() {
  if (panel.value?.kind !== 'delete-campus' && panel.value?.kind !== 'delete-room') return;
  busy.value = true;
  panelError.value = null;
  try {
    if (panel.value.kind === 'delete-campus') {
      await api.delete(`/api/v1/campuses/${panel.value.campus.id}`);
      toast.add({ title: 'Đã xoá cơ sở.', color: 'success' });
    } else {
      await api.delete(`/api/v1/rooms/${panel.value.room.id}`);
      toast.add({ title: 'Đã xoá phòng học.', color: 'success' });
    }
    closePanel();
    await reloadAll();
  } catch (error) {
    panelError.value = errorMessage(error);
  } finally {
    busy.value = false;
  }
}

const campusOptions = computed(() =>
  allCampuses.value.map((campus) => ({
    label: `${campus.code} — ${campus.name}`,
    value: campus.id,
  })),
);
</script>

<template>
  <div class="space-y-8">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Cơ sở &amp; phòng học</h1>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Dữ liệu nền về địa điểm đào tạo của trung tâm.
      </p>
    </div>

    <UAlert
      v-if="!canRead"
      color="warning"
      variant="soft"
      icon="i-lucide-shield-alert"
      title="Bạn không có quyền xem cơ sở và phòng học."
      description="Chức năng này hiện dành cho nhân viên của trung tâm."
    />

    <template v-else>
      <UCard v-if="panel">
        <UAlert
          v-if="panelError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="panelError"
          class="mb-4"
        />

        <form
          v-if="panel.kind === 'create-campus' || panel.kind === 'edit-campus'"
          class="space-y-4"
          @submit="submitCampus"
        >
          <h2 class="font-semibold">
            {{ panel.kind === 'edit-campus' ? `Sửa cơ sở ${panel.campus.code}` : 'Tạo cơ sở' }}
          </h2>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Mã cơ sở" :error="campusForm.errors.value.code" required>
              <UInput
                v-model="campusCode"
                v-bind="campusCodeAttrs"
                :disabled="panel.kind === 'edit-campus'"
                placeholder="CS1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Tên cơ sở" :error="campusForm.errors.value.name" required>
              <UInput v-model="campusName" v-bind="campusNameAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Địa chỉ" :error="campusForm.errors.value.address">
              <UInput v-model="campusAddress" v-bind="campusAddressAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Số điện thoại" :error="campusForm.errors.value.phone">
              <UInput
                v-model="campusPhone"
                v-bind="campusPhoneAttrs"
                inputmode="tel"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Trạng thái" :error="campusForm.errors.value.status">
              <USelect
                v-model="campusStatusField"
                :items="[
                  { label: 'Đang hoạt động', value: 'active' },
                  { label: 'Tạm ngưng', value: 'inactive' },
                ]"
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" :loading="campusForm.isSubmitting.value">
              {{ panel.kind === 'edit-campus' ? 'Lưu thay đổi' : 'Tạo cơ sở' }}
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <form
          v-else-if="panel.kind === 'create-room' || panel.kind === 'edit-room'"
          class="space-y-4"
          @submit="submitRoom"
        >
          <h2 class="font-semibold">
            {{ panel.kind === 'edit-room' ? `Sửa phòng ${panel.room.code}` : 'Tạo phòng học' }}
          </h2>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Cơ sở" :error="roomForm.errors.value.campusId" required>
              <USelect v-model="roomCampusId" :items="campusOptions" class="w-full" />
            </UFormField>
            <UFormField label="Mã phòng" :error="roomForm.errors.value.code" required>
              <UInput
                v-model="roomCode"
                v-bind="roomCodeAttrs"
                :disabled="panel.kind === 'edit-room'"
                placeholder="P101"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Tên phòng" :error="roomForm.errors.value.name" required>
              <UInput v-model="roomName" v-bind="roomNameAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Sức chứa (chỗ)" :error="roomForm.errors.value.capacity" required>
              <UInput
                v-model="roomCapacity"
                v-bind="roomCapacityAttrs"
                type="number"
                min="1"
                max="1000"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Loại phòng" :error="roomForm.errors.value.roomType">
              <USelect
                v-model="roomTypeField"
                :items="
                  Object.entries(ROOM_TYPE_LABELS).map(([value, label]) => ({ label, value }))
                "
                class="w-full"
              />
            </UFormField>
            <UFormField label="Trạng thái" :error="roomForm.errors.value.status">
              <USelect
                v-model="roomStatusField"
                :items="
                  Object.entries(ROOM_STATUS_LABELS).map(([value, label]) => ({ label, value }))
                "
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" :loading="roomForm.isSubmitting.value">
              {{ panel.kind === 'edit-room' ? 'Lưu thay đổi' : 'Tạo phòng' }}
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <div
          v-else-if="panel.kind === 'delete-campus' || panel.kind === 'delete-room'"
          class="space-y-4"
        >
          <h2 class="font-semibold">
            Xoá
            {{
              panel.kind === 'delete-campus'
                ? `cơ sở ${panel.campus.code} — ${panel.campus.name}`
                : `phòng ${panel.room.code} — ${panel.room.name}`
            }}?
          </h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            <template v-if="panel.kind === 'delete-campus' && panel.campus.roomCount > 0">
              Cơ sở vẫn còn {{ panel.campus.roomCount }} phòng học. Xoá hoặc chuyển các phòng
              sang cơ sở khác trước.
            </template>
            <template v-else>
              Bản ghi sẽ bị xoá mềm: không còn hiện trong danh sách và không xếp lịch được nữa,
              mã có thể dùng lại sau.
            </template>
          </p>
          <div class="flex gap-2">
            <UButton
              color="error"
              :loading="busy"
              :disabled="panel.kind === 'delete-campus' && panel.campus.roomCount > 0"
              @click="confirmDelete"
            >
              Xoá
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </div>
      </UCard>

      <!-- Campuses -->
      <section class="space-y-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <h2 class="text-lg font-semibold">Cơ sở đào tạo</h2>
          <UButton
            v-if="canManage"
            icon="i-lucide-plus"
            @click="openPanel({ kind: 'create-campus' })"
          >
            Tạo cơ sở
          </UButton>
        </div>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo mã, tên hoặc địa chỉ" class="min-w-56 flex-1">
            <UInput
              v-model="campusSearch"
              icon="i-lucide-search"
              placeholder="Nhập mã hoặc tên cơ sở…"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="campusStatus"
              :items="[
                { label: 'Tất cả', value: 'all' },
                { label: 'Đang hoạt động', value: 'active' },
                { label: 'Tạm ngưng', value: 'inactive' },
              ]"
              class="w-44"
            />
          </UFormField>
          <UFormField label="Số dòng">
            <USelect
              v-model="campusPerPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>

        <div v-if="campusesLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UAlert
          v-else-if="campusesError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="campusesError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadCampuses">Thử lại</UButton>
          </template>
        </UAlert>
        <UCard v-else-if="campuses.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-building" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Chưa có cơ sở nào khớp bộ lọc</p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full min-w-[48rem] text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium sm:px-6">Cơ sở</th>
                    <th class="px-4 py-3 font-medium">Địa chỉ</th>
                    <th class="px-4 py-3 font-medium">Điện thoại</th>
                    <th class="px-4 py-3 font-medium">Phòng</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th v-if="canManage" class="px-4 py-3 text-right font-medium sm:px-6">
                      Thao tác
                    </th>
                  </tr>
                </thead>
                <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                  <tr v-for="campus in campuses" :key="campus.id">
                    <td class="px-4 py-3 sm:px-6">
                      <p class="font-medium">{{ campus.name }}</p>
                      <p class="text-neutral-500 dark:text-neutral-400">{{ campus.code }}</p>
                    </td>
                    <td class="px-4 py-3">{{ campus.address ?? '—' }}</td>
                    <td class="px-4 py-3 whitespace-nowrap">{{ campus.phone ?? '—' }}</td>
                    <td class="px-4 py-3">{{ campus.roomCount }}</td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="campus.status === 'active' ? 'success' : 'warning'"
                        variant="subtle"
                      >
                        {{ CAMPUS_STATUS_LABELS[campus.status] ?? campus.status }}
                      </UBadge>
                    </td>
                    <td v-if="canManage" class="px-4 py-3 sm:px-6">
                      <div class="flex flex-wrap justify-end gap-1">
                        <UButton
                          size="sm"
                          color="neutral"
                          variant="ghost"
                          @click="openPanel({ kind: 'edit-campus', campus })"
                        >
                          Sửa
                        </UButton>
                        <UButton
                          v-if="canDeleteCampus"
                          size="sm"
                          color="error"
                          variant="ghost"
                          @click="openPanel({ kind: 'delete-campus', campus })"
                        >
                          Xoá
                        </UButton>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex flex-wrap items-center justify-between gap-3">
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Tổng {{ campusTotal }} cơ sở · Trang {{ campusPage }}
            </p>
            <UPagination
              v-model:page="campusPage"
              :total="campusTotal"
              :items-per-page="campusPerPage"
            />
          </div>
        </template>
      </section>

      <!-- Rooms -->
      <section class="space-y-4">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <h2 class="text-lg font-semibold">Phòng học</h2>
          <UButton
            v-if="canManage"
            icon="i-lucide-plus"
            :disabled="allCampuses.length === 0"
            @click="openPanel({ kind: 'create-room' })"
          >
            Tạo phòng
          </UButton>
        </div>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo mã hoặc tên phòng" class="min-w-56 flex-1">
            <UInput
              v-model="roomSearch"
              icon="i-lucide-search"
              placeholder="Nhập mã hoặc tên phòng…"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Cơ sở">
            <USelect
              v-model="roomCampusFilter"
              :items="[{ label: 'Tất cả', value: 'all' }, ...campusOptions]"
              class="w-52"
            />
          </UFormField>
          <UFormField label="Loại phòng">
            <USelect
              v-model="roomTypeFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(ROOM_TYPE_LABELS).map(([value, label]) => ({ label, value })),
              ]"
              class="w-44"
            />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="roomStatus"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(ROOM_STATUS_LABELS).map(([value, label]) => ({ label, value })),
              ]"
              class="w-44"
            />
          </UFormField>
          <UFormField label="Số dòng">
            <USelect
              v-model="roomPerPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>

        <div v-if="roomsLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UAlert
          v-else-if="roomsError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="roomsError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadRooms">Thử lại</UButton>
          </template>
        </UAlert>
        <UCard v-else-if="rooms.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-door-open" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Chưa có phòng học nào khớp bộ lọc</p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full min-w-[48rem] text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium sm:px-6">Phòng</th>
                    <th class="px-4 py-3 font-medium">Cơ sở</th>
                    <th class="px-4 py-3 font-medium">Loại</th>
                    <th class="px-4 py-3 font-medium">Sức chứa</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th v-if="canManage" class="px-4 py-3 text-right font-medium sm:px-6">
                      Thao tác
                    </th>
                  </tr>
                </thead>
                <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                  <tr v-for="room in rooms" :key="room.id">
                    <td class="px-4 py-3 sm:px-6">
                      <p class="font-medium">{{ room.name }}</p>
                      <p class="text-neutral-500 dark:text-neutral-400">{{ room.code }}</p>
                    </td>
                    <td class="px-4 py-3">{{ room.campusCode }} — {{ room.campusName }}</td>
                    <td class="px-4 py-3">
                      {{ ROOM_TYPE_LABELS[room.roomType] ?? room.roomType }}
                    </td>
                    <td class="px-4 py-3">{{ room.capacity }} chỗ</td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="
                          room.status === 'active'
                            ? 'success'
                            : room.status === 'maintenance'
                              ? 'warning'
                              : 'neutral'
                        "
                        variant="subtle"
                      >
                        {{ ROOM_STATUS_LABELS[room.status] ?? room.status }}
                      </UBadge>
                    </td>
                    <td v-if="canManage" class="px-4 py-3 sm:px-6">
                      <div class="flex flex-wrap justify-end gap-1">
                        <UButton
                          size="sm"
                          color="neutral"
                          variant="ghost"
                          @click="openPanel({ kind: 'edit-room', room })"
                        >
                          Sửa
                        </UButton>
                        <UButton
                          size="sm"
                          color="error"
                          variant="ghost"
                          @click="openPanel({ kind: 'delete-room', room })"
                        >
                          Xoá
                        </UButton>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex flex-wrap items-center justify-between gap-3">
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Tổng {{ roomTotal }} phòng · Trang {{ roomPage }}
            </p>
            <UPagination
              v-model:page="roomPage"
              :total="roomTotal"
              :items-per-page="roomPerPage"
            />
          </div>
        </template>
      </section>
    </template>
  </div>
</template>
