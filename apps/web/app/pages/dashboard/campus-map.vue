<script setup lang="ts">
import type {
  Campus,
  CampusDirections,
  CampusMapPoint,
  CampusMapSummary,
  CampusRoute,
  ExternalMapLink,
} from '@lms/api-client';

// Campus map and directions (feature 76): map
// points on the existing campuses and rooms,
// routes between points with step-by-step
// directions, a directions lookup over
// published routes and an external reference
// link per point. No paid map API is called
// and nobody is tracked in real time. The
// backend stays the gate (permissions,
// lifecycles, validation).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const KIND_LABELS: Record<string, string> = {
  entrance: 'Cổng vào',
  reception: 'Lễ tân',
  classroom_block: 'Dãy phòng học',
  parking: 'Bãi xe',
  canteen: 'Căn tin',
  library: 'Thư viện',
  office: 'Văn phòng',
  sports: 'Khu thể thao',
  medical: 'Y tế',
  other: 'Khác',
};
const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  published: 'Đã xuất bản',
  archived: 'Đã lưu trữ',
};
const MODE_LABELS: Record<string, string> = {
  walk: 'Đi bộ',
  drive: 'Ô tô',
  bus: 'Xe đưa đón',
  bicycle: 'Xe đạp',
};

const summary = ref<CampusMapSummary | null>(null);
const campuses = ref<Campus[]>([]);
const busy = ref<string | null>(null);
const externalLinks = ref<Record<string, ExternalMapLink>>({});

function useTable<T>() {
  return {
    items: ref<T[]>([]),
    total: ref(0),
    page: ref(1),
    perPage: ref(20),
    loading: ref(true),
    error: ref<string | null>(null),
    status: ref('all'),
  };
}

const points = useTable<CampusMapPoint>();
const routes = useTable<CampusRoute>();

const pointCampusId = ref('');
const pointRoomId = ref('');
const pointCode = ref('');
const pointName = ref('');
const pointKind = ref('entrance');
const pointLatitude = ref('');
const pointLongitude = ref('');
const pointAddress = ref('');
const pointFloor = ref('');
const pointOpensAt = ref('');
const pointClosesAt = ref('');
const pointOpeningDays = ref('');
const pointDirections = ref('');
const pointExternalUrl = ref('');
const pointIsPublic = ref(false);
const editingPointId = ref<string | null>(null);

const routeFromId = ref('');
const routeToId = ref('');
const routeTitle = ref('');
const routeMode = ref('walk');
const routeDistance = ref<number | null>(null);
const routeDuration = ref<number | null>(null);
const routeSteps = ref('');
const editingRouteId = ref<string | null>(null);

const directionsFromId = ref('');
const directionsToId = ref('');
const directions = ref<CampusDirections | null>(null);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<CampusMapSummary>(
      '/api/v1/campus-map/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadCampuses() {
  try {
    const result = await api.getPage<Campus>(
      '/api/v1/campuses?page=1&perPage=100',
    );
    campuses.value = result.items;
    if (!pointCampusId.value && result.items.length) {
      pointCampusId.value = result.items[0]?.id ?? '';
    }
  } catch {
    campuses.value = [];
  }
}

async function loadTable<T>(
  table: ReturnType<typeof useTable<T>>,
  path: string,
) {
  table.loading.value = true;
  table.error.value = null;
  const params = new URLSearchParams({
    page: String(table.page.value),
    perPage: String(table.perPage.value),
  });
  if (table.status.value !== 'all') {
    params.set('status', table.status.value);
  }
  try {
    const result = await api.getPage<T>(`${path}?${params}`);
    table.items.value = result.items;
    table.total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    table.error.value = errorMessage(error);
  } finally {
    table.loading.value = false;
  }
}

const loadPoints = () => loadTable(points, '/api/v1/campus-map/points');
const loadRoutes = () => loadTable(routes, '/api/v1/campus-map/routes');

async function reloadAll() {
  await Promise.all([loadSummary(), loadCampuses(), loadPoints(), loadRoutes()]);
}

async function run(key: string, action: () => Promise<void>, done: string) {
  busy.value = key;
  try {
    await action();
    toast.add({ title: done, color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function parseCoordinate(value: string): number | undefined {
  const trimmed = value.trim();
  if (!trimmed) return undefined;
  const parsed = Number(trimmed);
  return Number.isNaN(parsed) ? undefined : parsed;
}

function resetPointForm() {
  editingPointId.value = null;
  pointRoomId.value = '';
  pointCode.value = '';
  pointName.value = '';
  pointKind.value = 'entrance';
  pointLatitude.value = '';
  pointLongitude.value = '';
  pointAddress.value = '';
  pointFloor.value = '';
  pointOpensAt.value = '';
  pointClosesAt.value = '';
  pointOpeningDays.value = '';
  pointDirections.value = '';
  pointExternalUrl.value = '';
  pointIsPublic.value = false;
}

function editPoint(point: CampusMapPoint) {
  editingPointId.value = point.id;
  pointCampusId.value = point.campusId;
  pointRoomId.value = point.roomId ?? '';
  pointCode.value = point.code;
  pointName.value = point.name;
  pointKind.value = point.kind;
  pointLatitude.value =
    point.latitude === null || point.latitude === undefined
      ? ''
      : String(point.latitude);
  pointLongitude.value =
    point.longitude === null || point.longitude === undefined
      ? ''
      : String(point.longitude);
  pointAddress.value = point.address ?? '';
  pointFloor.value = point.floorLabel ?? '';
  pointOpensAt.value = point.opensAt ?? '';
  pointClosesAt.value = point.closesAt ?? '';
  pointOpeningDays.value = point.openingDays ?? '';
  pointDirections.value = point.directionsNote ?? '';
  pointExternalUrl.value = point.externalMapUrl ?? '';
  pointIsPublic.value = point.isPublic;
}

const savePoint = () =>
  run(
    'save-point',
    async () => {
      const body = {
        campusId: pointCampusId.value,
        roomId: pointRoomId.value.trim() || undefined,
        code: pointCode.value.trim(),
        name: pointName.value.trim(),
        kind: pointKind.value,
        latitude: parseCoordinate(pointLatitude.value),
        longitude: parseCoordinate(pointLongitude.value),
        address: pointAddress.value.trim() || undefined,
        floorLabel: pointFloor.value.trim() || undefined,
        opensAt: pointOpensAt.value.trim() || undefined,
        closesAt: pointClosesAt.value.trim() || undefined,
        openingDays: pointOpeningDays.value.trim() || undefined,
        directionsNote: pointDirections.value.trim() || undefined,
        externalMapUrl: pointExternalUrl.value.trim() || undefined,
        isPublic: pointIsPublic.value,
      };
      if (editingPointId.value) {
        await api.put<CampusMapPoint>(
          `/api/v1/campus-map/points/${editingPointId.value}`,
          body,
        );
      } else {
        await api.post<CampusMapPoint>('/api/v1/campus-map/points', body);
      }
      resetPointForm();
    },
    'Đã lưu điểm bản đồ.',
  );

const pointAction = (point: CampusMapPoint, action: string) =>
  run(
    `${action}-point-${point.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<CampusMapPoint>(
          `/api/v1/campus-map/points/${point.id}`,
        );
      } else {
        await api.post<CampusMapPoint>(
          `/api/v1/campus-map/points/${point.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật điểm bản đồ.',
  );

const loadExternalLink = (point: CampusMapPoint) =>
  run(
    `link-point-${point.id}`,
    async () => {
      externalLinks.value[point.id] = await api.get<ExternalMapLink>(
        `/api/v1/campus-map/points/${point.id}/external-link`,
      );
    },
    'Đã tạo liên kết bản đồ ngoài.',
  );

function resetRouteForm() {
  editingRouteId.value = null;
  routeFromId.value = '';
  routeToId.value = '';
  routeTitle.value = '';
  routeMode.value = 'walk';
  routeDistance.value = null;
  routeDuration.value = null;
  routeSteps.value = '';
}

function editRoute(route: CampusRoute) {
  editingRouteId.value = route.id;
  routeFromId.value = route.fromPointId;
  routeToId.value = route.toPointId;
  routeTitle.value = route.title;
  routeMode.value = route.mode;
  routeDistance.value = route.distanceMeters ?? null;
  routeDuration.value = route.durationMinutes ?? null;
  routeSteps.value = route.steps ?? '';
}

const saveRoute = () =>
  run(
    'save-route',
    async () => {
      const body = {
        fromPointId: routeFromId.value,
        toPointId: routeToId.value,
        title: routeTitle.value.trim(),
        mode: routeMode.value,
        distanceMeters: routeDistance.value ?? undefined,
        durationMinutes: routeDuration.value ?? undefined,
        steps: routeSteps.value.trim() || undefined,
      };
      if (editingRouteId.value) {
        await api.put<CampusRoute>(
          `/api/v1/campus-map/routes/${editingRouteId.value}`,
          body,
        );
      } else {
        await api.post<CampusRoute>('/api/v1/campus-map/routes', body);
      }
      resetRouteForm();
    },
    'Đã lưu tuyến chỉ đường.',
  );

const routeAction = (route: CampusRoute, action: string) =>
  run(
    `${action}-route-${route.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<CampusRoute>(`/api/v1/campus-map/routes/${route.id}`);
      } else {
        await api.post<CampusRoute>(
          `/api/v1/campus-map/routes/${route.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật tuyến chỉ đường.',
  );

const lookupDirections = () =>
  run(
    'directions',
    async () => {
      const params = new URLSearchParams({
        fromPointId: directionsFromId.value,
        toPointId: directionsToId.value,
      });
      directions.value = await api.get<CampusDirections>(
        `/api/v1/campus-map/directions?${params}`,
      );
    },
    'Đã tìm thấy tuyến chỉ đường.',
  );

watch([points.page, points.perPage, points.status], loadPoints);
watch([routes.page, routes.perPage, routes.status], loadRoutes);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Bản đồ cơ sở · Chỉ đường</h1>
      <p class="text-sm text-muted">
        Điểm bản đồ theo cơ sở/phòng (toạ độ tuỳ chọn, địa chỉ, giờ mở
        cửa, chỉ dẫn), tuyến chỉ đường giữa hai điểm và liên kết bản đồ
        ngoài dạng tham chiếu. Hệ thống không gọi API bản đồ trả phí và
        không định vị thời gian thực.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Điểm đã xuất bản / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.pointsPublished }} / {{ summary.pointsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.pointsDraft }} · lưu trữ
          {{ summary.pointsArchived }} · công khai
          {{ summary.pointsPublic }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tuyến đã xuất bản / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.routesPublished }} / {{ summary.routesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Chỉ tuyến đã xuất bản mới trả lời tra cứu chỉ đường
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Cơ sở có điểm bản đồ</p>
        <p class="text-2xl font-bold">{{ summary.campusesWithPoints }}</p>
        <span class="block text-xs text-muted">
          {{ summary.pointsWithCoordinates }} điểm có toạ độ
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Điểm gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestPointAt) }}
        </p>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Tra cứu chỉ đường</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Từ điểm">
          <USelect
            v-model="directionsFromId"
            :items="points.items.value.map((point) => ({ label: `${point.name} (${point.code})`, value: point.id }))"
            class="w-64"
            placeholder="Chọn điểm đi"
          />
        </UFormField>
        <UFormField label="Đến điểm">
          <USelect
            v-model="directionsToId"
            :items="points.items.value.map((point) => ({ label: `${point.name} (${point.code})`, value: point.id }))"
            class="w-64"
            placeholder="Chọn điểm đến"
          />
        </UFormField>
        <UButton
          icon="i-lucide-route"
          :loading="busy === 'directions'"
          @click="lookupDirections"
        >
          Tìm đường
        </UButton>
      </div>
      <div v-if="directions" class="rounded-lg border p-4 text-sm">
        <p class="font-medium">
          {{ directions.route.title }} ·
          {{ MODE_LABELS[directions.route.mode] ?? directions.route.mode }}
          <span v-if="directions.route.distanceMeters" class="text-muted">
            · {{ directions.route.distanceMeters }} m
          </span>
          <span v-if="directions.route.durationMinutes" class="text-muted">
            · khoảng {{ directions.route.durationMinutes }} phút
          </span>
          <span v-if="directions.isReversed" class="text-muted">
            · tuyến lưu theo chiều ngược lại, các bước đọc như đã lưu
          </span>
        </p>
        <ol
          v-if="directions.route.steps"
          class="mt-2 list-decimal space-y-1 pl-5"
        >
          <li
            v-for="(step, index) in directions.route.steps.split('\n')"
            :key="index"
          >
            {{ step }}
          </li>
        </ol>
        <p
          v-if="directions.toPoint.directionsNote"
          class="mt-2 text-muted"
        >
          Chỉ dẫn tới {{ directions.toPoint.name }}:
          {{ directions.toPoint.directionsNote }}
        </p>
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Điểm bản đồ</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Cơ sở">
          <USelect
            v-model="pointCampusId"
            :items="campuses.map((campus) => ({ label: campus.name, value: campus.id }))"
            class="w-52"
            placeholder="Chọn cơ sở"
          />
        </UFormField>
        <UFormField label="Mã phòng (tuỳ chọn)">
          <UInput v-model="pointRoomId" class="w-52" placeholder="UUID phòng" />
        </UFormField>
        <UFormField label="Mã điểm">
          <UInput v-model="pointCode" class="w-40" placeholder="Ví dụ: cong-chinh" />
        </UFormField>
        <UFormField label="Tên điểm">
          <UInput v-model="pointName" class="w-52" placeholder="Ví dụ: Cổng chính" />
        </UFormField>
        <UFormField label="Loại điểm">
          <USelect
            v-model="pointKind"
            :items="Object.entries(KIND_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Vĩ độ">
          <UInput v-model="pointLatitude" class="w-36" placeholder="21.0285" />
        </UFormField>
        <UFormField label="Kinh độ">
          <UInput v-model="pointLongitude" class="w-36" placeholder="105.8542" />
        </UFormField>
        <UFormField label="Địa chỉ">
          <UInput v-model="pointAddress" class="w-64" placeholder="Số nhà, đường, phường" />
        </UFormField>
        <UFormField label="Tầng/khu">
          <UInput v-model="pointFloor" class="w-32" placeholder="Ví dụ: Tầng 2" />
        </UFormField>
        <UFormField label="Mở cửa">
          <UInput v-model="pointOpensAt" class="w-28" placeholder="06:30" />
        </UFormField>
        <UFormField label="Đóng cửa">
          <UInput v-model="pointClosesAt" class="w-28" placeholder="21:30" />
        </UFormField>
        <UFormField label="Ngày mở cửa">
          <UInput v-model="pointOpeningDays" class="w-44" placeholder="Thứ 2 - Thứ 7" />
        </UFormField>
        <UFormField label="Chỉ dẫn tới điểm">
          <UInput
            v-model="pointDirections"
            class="w-72"
            placeholder="Ví dụ: vào cổng chính, rẽ trái 50 m"
          />
        </UFormField>
        <UFormField label="Liên kết bản đồ ngoài (https)">
          <UInput
            v-model="pointExternalUrl"
            class="w-72"
            placeholder="https://maps.example.com/..."
          />
        </UFormField>
        <UFormField label="Hiển thị công khai">
          <USwitch v-model="pointIsPublic" />
        </UFormField>
        <UButton
          icon="i-lucide-map-pin"
          :loading="busy === 'save-point'"
          @click="savePoint"
        >
          {{ editingPointId ? 'Lưu điểm' : 'Thêm điểm' }}
        </UButton>
        <UButton
          v-if="editingPointId"
          variant="soft"
          color="neutral"
          @click="resetPointForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="points.error.value"
        color="error"
        variant="soft"
        :title="points.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPoints }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái điểm">
          <USelect
            v-model="points.status.value"
            :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value }))] "
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="points.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="points.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!points.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có điểm bản đồ nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Điểm</th>
              <th class="px-4 py-3">Vị trí · Giờ mở cửa</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="point in points.items.value"
              :key="point.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ point.name }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[point.kind] ?? point.kind }} ·
                  {{ point.code }} · {{ point.campusName ?? '—' }}
                  <template v-if="point.roomName">
                    · {{ point.roomName }}
                  </template>
                  · {{ point.routesTotal }} tuyến
                  <template v-if="point.isPublic"> · công khai</template>
                </span>
              </td>
              <td class="px-4 py-3">
                <span v-if="point.latitude !== null && point.latitude !== undefined">
                  {{ point.latitude }}, {{ point.longitude }}
                </span>
                <span v-else class="text-muted">Chưa có toạ độ</span>
                <span class="block text-xs text-muted">
                  {{ point.address ?? '—' }}
                  <template v-if="point.floorLabel">
                    · {{ point.floorLabel }}
                  </template>
                  <template v-if="point.opensAt">
                    · {{ point.opensAt }}–{{ point.closesAt }}
                    {{ point.openingDays ?? '' }}
                  </template>
                </span>
                <span
                  v-if="externalLinks[point.id]"
                  class="block text-xs"
                >
                  <a
                    :href="externalLinks[point.id]?.url"
                    target="_blank"
                    rel="noopener noreferrer"
                    class="underline"
                  >
                    Mở bản đồ ngoài
                  </a>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[point.status] ?? point.status }}
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-external-link"
                    :loading="busy === `link-point-${point.id}`"
                    @click="loadExternalLink(point)"
                  >
                    Liên kết ngoài
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-pencil"
                      @click="editPoint(point)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="point.status === 'draft'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-send"
                      :loading="busy === `publish-point-${point.id}`"
                      @click="pointAction(point, 'publish')"
                    >
                      Xuất bản
                    </UButton>
                    <UButton
                      v-if="point.status === 'published'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-archive"
                      :loading="busy === `archive-point-${point.id}`"
                      @click="pointAction(point, 'archive')"
                    >
                      Lưu trữ
                    </UButton>
                    <UButton
                      v-if="point.status === 'archived'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-rotate-ccw"
                      :loading="busy === `restore-point-${point.id}`"
                      @click="pointAction(point, 'restore')"
                    >
                      Khôi phục
                    </UButton>
                    <UButton
                      v-if="point.status !== 'published'"
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `delete-point-${point.id}`"
                      @click="pointAction(point, 'delete')"
                    >
                      Xoá
                    </UButton>
                  </template>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ points.total.value }} điểm</p>
        <UPagination
          v-model:page="points.page.value"
          :total="points.total.value"
          :items-per-page="points.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Tuyến chỉ đường</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Từ điểm">
          <USelect
            v-model="routeFromId"
            :items="points.items.value.map((point) => ({ label: `${point.name} (${point.code})`, value: point.id }))"
            class="w-64"
            placeholder="Chọn điểm đi"
          />
        </UFormField>
        <UFormField label="Đến điểm">
          <USelect
            v-model="routeToId"
            :items="points.items.value.map((point) => ({ label: `${point.name} (${point.code})`, value: point.id }))"
            class="w-64"
            placeholder="Chọn điểm đến"
          />
        </UFormField>
        <UFormField label="Tên tuyến">
          <UInput
            v-model="routeTitle"
            class="w-64"
            placeholder="Ví dụ: Cổng chính đến thư viện"
          />
        </UFormField>
        <UFormField label="Phương tiện">
          <USelect
            v-model="routeMode"
            :items="Object.entries(MODE_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-40"
          />
        </UFormField>
        <UFormField label="Khoảng cách (m)">
          <UInput v-model.number="routeDistance" type="number" class="w-32" />
        </UFormField>
        <UFormField label="Thời gian (phút)">
          <UInput v-model.number="routeDuration" type="number" class="w-32" />
        </UFormField>
        <UFormField label="Các bước chỉ đường (mỗi dòng một bước)">
          <UTextarea v-model="routeSteps" class="w-96" :rows="3" />
        </UFormField>
        <UButton
          icon="i-lucide-route"
          :loading="busy === 'save-route'"
          @click="saveRoute"
        >
          {{ editingRouteId ? 'Lưu tuyến' : 'Thêm tuyến' }}
        </UButton>
        <UButton
          v-if="editingRouteId"
          variant="soft"
          color="neutral"
          @click="resetRouteForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="routes.error.value"
        color="error"
        variant="soft"
        :title="routes.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRoutes }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái tuyến">
          <USelect
            v-model="routes.status.value"
            :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(STATUS_LABELS).map(([value, label]) => ({ label, value }))] "
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="routes.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="routes.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!routes.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có tuyến chỉ đường nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Tuyến</th>
              <th class="px-4 py-3">Chi tiết</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="route in routes.items.value"
              :key="route.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ route.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ route.fromPointName ?? '—' }} →
                  {{ route.toPointName ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ MODE_LABELS[route.mode] ?? route.mode }}
                <span class="block text-xs text-muted">
                  <template v-if="route.distanceMeters">
                    {{ route.distanceMeters }} m ·
                  </template>
                  <template v-if="route.durationMinutes">
                    khoảng {{ route.durationMinutes }} phút ·
                  </template>
                  {{ formatDateTime(route.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[route.status] ?? route.status }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pencil"
                    @click="editRoute(route)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="route.status === 'draft'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-send"
                    :loading="busy === `publish-route-${route.id}`"
                    @click="routeAction(route, 'publish')"
                  >
                    Xuất bản
                  </UButton>
                  <UButton
                    v-if="route.status === 'published'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-archive"
                    :loading="busy === `archive-route-${route.id}`"
                    @click="routeAction(route, 'archive')"
                  >
                    Lưu trữ
                  </UButton>
                  <UButton
                    v-if="route.status === 'archived'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-rotate-ccw"
                    :loading="busy === `restore-route-${route.id}`"
                    @click="routeAction(route, 'restore')"
                  >
                    Khôi phục
                  </UButton>
                  <UButton
                    v-if="route.status !== 'published'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `delete-route-${route.id}`"
                    @click="routeAction(route, 'delete')"
                  >
                    Xoá
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ routes.total.value }} tuyến</p>
        <UPagination
          v-model:page="routes.page.value"
          :total="routes.total.value"
          :items-per-page="routes.perPage.value"
        />
      </div>
    </section>
  </div>
</template>
