<script setup lang="ts">
import type {
  BoardingRecord,
  MedicalRecord,
  StudentCareSummary,
  TransportRoute,
  TransportRouteDetail,
} from '@lms/api-client';

// Student care services (phase 9, feature 77):
// school-bus routes with a passenger roster and
// boarding/alighting outcomes, boarding (meal and
// nap) records per student per day, and medical
// records followed until resolved or referred.
// No vehicle is tracked, no fee is charged and no
// notification is sent; the backend stays the
// gate (permissions, lifecycles, capacity).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);

const DIRECTION_LABELS: Record<string, string> = {
  pickup: 'Đón học sinh',
  dropoff: 'Trả học sinh',
  round_trip: 'Đón và trả',
};
const ROUTE_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  active: 'Đang chạy',
  suspended: 'Tạm dừng',
  archived: 'Đã lưu trữ',
};
const PASSENGER_STATUS_LABELS: Record<string, string> = {
  registered: 'Đã đăng ký',
  boarded: 'Đã lên xe',
  dropped: 'Đã xuống xe',
  absent: 'Vắng',
  cancelled: 'Đã huỷ chỗ',
};
const MEAL_LABELS: Record<string, string> = {
  lunch: 'Ăn trưa',
  snack: 'Ăn nhẹ',
  lunch_and_snack: 'Ăn trưa + ăn nhẹ',
  none: 'Không ăn',
};
const BOARDING_STATUS_LABELS: Record<string, string> = {
  registered: 'Đã đăng ký',
  present: 'Đang bán trú',
  absent: 'Vắng',
  completed: 'Đã kết thúc',
  cancelled: 'Đã huỷ',
};
const MEDICAL_TYPE_LABELS: Record<string, string> = {
  health_check: 'Khám sức khoẻ',
  vaccination: 'Tiêm chủng',
  medication: 'Dùng thuốc',
  illness: 'Ốm / bệnh',
  injury: 'Chấn thương',
  other: 'Khác',
};
const SEVERITY_LABELS: Record<string, string> = {
  low: 'Nhẹ',
  medium: 'Trung bình',
  high: 'Nặng',
  critical: 'Nghiêm trọng',
};
const MEDICAL_STATUS_LABELS: Record<string, string> = {
  open: 'Đang mở',
  monitoring: 'Đang theo dõi',
  referred: 'Đã chuyển tuyến',
  resolved: 'Đã xử lý xong',
};

const tab = ref<'transport' | 'boarding' | 'medical'>('transport');
const summary = ref<StudentCareSummary | null>(null);
const busy = ref<string | null>(null);

function today() {
  return new Date().toLocaleDateString('en-CA', {
    timeZone: 'Asia/Ho_Chi_Minh',
  });
}

// ---------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------
const routes = ref<TransportRoute[]>([]);
const routesTotal = ref(0);
const routesPage = ref(1);
const routesPerPage = ref(20);
const routesLoading = ref(true);
const routesError = ref<string | null>(null);
const routeStatusFilter = ref('all');
const routeDirectionFilter = ref('all');
const routeSearch = ref('');
const selectedRoute = ref<TransportRouteDetail | null>(null);
const routeDetailLoading = ref(false);

const formRouteName = ref('');
const formDirection = ref('round_trip');
const formVehiclePlate = ref('');
const formDriverName = ref('');
const formDriverPhone = ref('');
const formCapacity = ref(16);
const formDepartureTime = ref('');
const formRouteNote = ref('');
const formPassengers = ref('');

const formPassengerName = ref('');
const formPassengerCode = ref('');
const formPickupPoint = ref('');
const formGuardianPhone = ref('');

// One passenger per line: name | pickup point,
// optionally | student code | guardian phone.
function parsePassengers() {
  return formPassengers.value
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .map((line) => {
      const [name, pickup, code, phone] = line
        .split('|')
        .map((part) => part.trim());
      return {
        studentName: name ?? '',
        pickupPoint: pickup ?? '',
        studentCode: code || undefined,
        guardianPhone: phone || undefined,
      };
    });
}

async function loadRoutes() {
  routesLoading.value = true;
  routesError.value = null;
  const params = new URLSearchParams({
    page: String(routesPage.value),
    perPage: String(routesPerPage.value),
  });
  if (routeStatusFilter.value !== 'all')
    params.set('status', routeStatusFilter.value);
  if (routeDirectionFilter.value !== 'all')
    params.set('direction', routeDirectionFilter.value);
  if (routeSearch.value.trim()) params.set('search', routeSearch.value.trim());
  try {
    const result = await api.getPage<TransportRoute>(
      `/api/v1/transport-routes?${params}`,
    );
    routes.value = result.items;
    routesTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    routesError.value = errorMessage(error);
  } finally {
    routesLoading.value = false;
  }
}

async function selectRoute(route: TransportRoute) {
  routeDetailLoading.value = true;
  try {
    selectedRoute.value = await api.get<TransportRouteDetail>(
      `/api/v1/transport-routes/${route.id}`,
    );
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    routeDetailLoading.value = false;
  }
}

async function createRoute() {
  if (!formRouteName.value.trim()) {
    toast.add({ title: 'Nhập tên tuyến xe.', color: 'error' });
    return;
  }
  busy.value = 'create-route';
  try {
    selectedRoute.value = await api.post<TransportRouteDetail>(
      '/api/v1/transport-routes',
      {
        name: formRouteName.value.trim(),
        direction: formDirection.value,
        vehiclePlate: formVehiclePlate.value.trim() || undefined,
        driverName: formDriverName.value.trim() || undefined,
        driverPhone: formDriverPhone.value.trim() || undefined,
        capacity: formCapacity.value,
        departureTime: formDepartureTime.value.trim() || undefined,
        note: formRouteNote.value.trim() || undefined,
        passengers: parsePassengers(),
      },
    );
    toast.add({ title: 'Đã tạo tuyến xe nháp.', color: 'success' });
    formRouteName.value = '';
    formRouteNote.value = '';
    formPassengers.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function routeTransition(
  route: TransportRoute,
  action: string,
  successTitle: string,
) {
  busy.value = `${action}-${route.id}`;
  try {
    selectedRoute.value = await api.post<TransportRouteDetail>(
      `/api/v1/transport-routes/${route.id}/${action}`,
      {},
    );
    toast.add({ title: successTitle, color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeRoute(route: TransportRoute) {
  busy.value = `remove-route-${route.id}`;
  try {
    await api.delete(`/api/v1/transport-routes/${route.id}`);
    toast.add({ title: 'Đã xoá tuyến xe.', color: 'success' });
    if (selectedRoute.value?.id === route.id) selectedRoute.value = null;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function addPassenger() {
  if (!selectedRoute.value) return;
  if (!formPassengerName.value.trim() || !formPickupPoint.value.trim()) {
    toast.add({
      title: 'Nhập họ tên học sinh và điểm đón/trả.',
      color: 'error',
    });
    return;
  }
  busy.value = 'add-passenger';
  try {
    selectedRoute.value = await api.post<TransportRouteDetail>(
      `/api/v1/transport-routes/${selectedRoute.value.id}/passengers`,
      {
        studentName: formPassengerName.value.trim(),
        studentCode: formPassengerCode.value.trim() || undefined,
        pickupPoint: formPickupPoint.value.trim(),
        guardianPhone: formGuardianPhone.value.trim() || undefined,
      },
    );
    toast.add({ title: 'Đã thêm học sinh vào tuyến.', color: 'success' });
    formPassengerName.value = '';
    formPassengerCode.value = '';
    formPickupPoint.value = '';
    formGuardianPhone.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function setPassengerStatus(passengerId: string, status: string) {
  if (!selectedRoute.value) return;
  busy.value = `passenger-${passengerId}`;
  try {
    selectedRoute.value = await api.post<TransportRouteDetail>(
      `/api/v1/transport-routes/${selectedRoute.value.id}/passengers/${passengerId}/status`,
      { status },
    );
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

// ---------------------------------------------------------------------
// Boarding
// ---------------------------------------------------------------------
const boarding = ref<BoardingRecord[]>([]);
const boardingTotal = ref(0);
const boardingPage = ref(1);
const boardingPerPage = ref(20);
const boardingLoading = ref(true);
const boardingError = ref<string | null>(null);
const boardingStatusFilter = ref('all');
const boardingDateFilter = ref('');
const boardingSearch = ref('');

const formBoardingName = ref('');
const formBoardingCode = ref('');
const formBoardingDate = ref(today());
const formMealType = ref('lunch');
const formNap = ref(true);
const formDietaryNote = ref('');
const formBoardingNote = ref('');

async function loadBoarding() {
  boardingLoading.value = true;
  boardingError.value = null;
  const params = new URLSearchParams({
    page: String(boardingPage.value),
    perPage: String(boardingPerPage.value),
  });
  if (boardingStatusFilter.value !== 'all')
    params.set('status', boardingStatusFilter.value);
  if (boardingDateFilter.value)
    params.set('serviceDate', boardingDateFilter.value);
  if (boardingSearch.value.trim())
    params.set('search', boardingSearch.value.trim());
  try {
    const result = await api.getPage<BoardingRecord>(
      `/api/v1/boarding-records?${params}`,
    );
    boarding.value = result.items;
    boardingTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    boardingError.value = errorMessage(error);
  } finally {
    boardingLoading.value = false;
  }
}

async function createBoarding() {
  if (!formBoardingName.value.trim() || !formBoardingDate.value) {
    toast.add({
      title: 'Nhập họ tên học sinh và ngày bán trú.',
      color: 'error',
    });
    return;
  }
  busy.value = 'create-boarding';
  try {
    await api.post<BoardingRecord>('/api/v1/boarding-records', {
      studentName: formBoardingName.value.trim(),
      studentCode: formBoardingCode.value.trim() || undefined,
      serviceDate: formBoardingDate.value,
      mealType: formMealType.value,
      nap: formNap.value,
      dietaryNote: formDietaryNote.value.trim() || undefined,
      note: formBoardingNote.value.trim() || undefined,
    });
    toast.add({ title: 'Đã đăng ký bán trú.', color: 'success' });
    formBoardingName.value = '';
    formBoardingCode.value = '';
    formDietaryNote.value = '';
    formBoardingNote.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function setBoardingStatus(record: BoardingRecord, status: string) {
  busy.value = `boarding-${record.id}`;
  try {
    await api.post<BoardingRecord>(
      `/api/v1/boarding-records/${record.id}/status`,
      { status },
    );
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeBoarding(record: BoardingRecord) {
  busy.value = `remove-boarding-${record.id}`;
  try {
    await api.delete(`/api/v1/boarding-records/${record.id}`);
    toast.add({ title: 'Đã xoá bản ghi bán trú.', color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

// ---------------------------------------------------------------------
// Medical
// ---------------------------------------------------------------------
const medical = ref<MedicalRecord[]>([]);
const medicalTotal = ref(0);
const medicalPage = ref(1);
const medicalPerPage = ref(20);
const medicalLoading = ref(true);
const medicalError = ref<string | null>(null);
const medicalStatusFilter = ref('all');
const medicalTypeFilter = ref('all');
const medicalSeverityFilter = ref('all');
const medicalSearch = ref('');

const formMedicalName = ref('');
const formMedicalCode = ref('');
const formMedicalType = ref('illness');
const formSeverity = ref('low');
const formOccurredOn = ref(today());
const formMedicalSummary = ref('');
const formActionTaken = ref('');
const formGuardianNotified = ref(false);
const formFollowUpDate = ref('');

async function loadMedical() {
  medicalLoading.value = true;
  medicalError.value = null;
  const params = new URLSearchParams({
    page: String(medicalPage.value),
    perPage: String(medicalPerPage.value),
  });
  if (medicalStatusFilter.value !== 'all')
    params.set('status', medicalStatusFilter.value);
  if (medicalTypeFilter.value !== 'all')
    params.set('recordType', medicalTypeFilter.value);
  if (medicalSeverityFilter.value !== 'all')
    params.set('severity', medicalSeverityFilter.value);
  if (medicalSearch.value.trim())
    params.set('search', medicalSearch.value.trim());
  try {
    const result = await api.getPage<MedicalRecord>(
      `/api/v1/medical-records?${params}`,
    );
    medical.value = result.items;
    medicalTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    medicalError.value = errorMessage(error);
  } finally {
    medicalLoading.value = false;
  }
}

async function createMedical() {
  if (
    !formMedicalName.value.trim() ||
    !formOccurredOn.value ||
    !formMedicalSummary.value.trim()
  ) {
    toast.add({
      title: 'Nhập họ tên học sinh, ngày xảy ra và nội dung y tế.',
      color: 'error',
    });
    return;
  }
  busy.value = 'create-medical';
  try {
    await api.post<MedicalRecord>('/api/v1/medical-records', {
      studentName: formMedicalName.value.trim(),
      studentCode: formMedicalCode.value.trim() || undefined,
      recordType: formMedicalType.value,
      severity: formSeverity.value,
      occurredOn: formOccurredOn.value,
      summary: formMedicalSummary.value.trim(),
      actionTaken: formActionTaken.value.trim() || undefined,
      guardianNotified: formGuardianNotified.value,
      followUpDate: formFollowUpDate.value || undefined,
    });
    toast.add({ title: 'Đã mở hồ sơ y tế.', color: 'success' });
    formMedicalName.value = '';
    formMedicalCode.value = '';
    formMedicalSummary.value = '';
    formActionTaken.value = '';
    formGuardianNotified.value = false;
    formFollowUpDate.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function setMedicalStatus(record: MedicalRecord, status: string) {
  busy.value = `medical-${record.id}`;
  try {
    await api.post<MedicalRecord>(
      `/api/v1/medical-records/${record.id}/status`,
      { status },
    );
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

// ---------------------------------------------------------------------
// Shared
// ---------------------------------------------------------------------
async function loadSummary() {
  try {
    summary.value = await api.get<StudentCareSummary>(
      '/api/v1/student-care/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function reloadAll() {
  await Promise.all([
    loadRoutes(),
    loadBoarding(),
    loadMedical(),
    loadSummary(),
  ]);
  if (selectedRoute.value) {
    const current = routes.value.find(
      (route) => route.id === selectedRoute.value?.id,
    );
    if (current) await selectRoute(current);
  }
}

watch(
  [routesPage, routesPerPage, routeStatusFilter, routeDirectionFilter],
  loadRoutes,
);
watch(
  [boardingPage, boardingPerPage, boardingStatusFilter, boardingDateFilter],
  loadBoarding,
);
watch(
  [
    medicalPage,
    medicalPerPage,
    medicalStatusFilter,
    medicalTypeFilter,
    medicalSeverityFilter,
  ],
  loadMedical,
);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Xe đưa đón · Bán trú · Y tế</h1>
      <p class="text-sm text-muted">
        Quản lý tuyến xe đưa đón kèm danh sách học sinh và ghi nhận
        lên/xuống xe, đăng ký bán trú (ăn, ngủ trưa) theo từng ngày, và
        hồ sơ y tế học sinh (khám, tiêm chủng, dùng thuốc, ốm, chấn
        thương) theo dõi tới khi xử lý xong hoặc chuyển tuyến. Hệ thống
        chỉ quản lý sổ đăng ký: không theo dõi vị trí xe, không thu phí
        và không tự gửi thông báo cho phụ huynh.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tuyến xe đang chạy / Tổng tuyến</p>
        <p class="text-2xl font-bold">
          {{ summary.routesActive }} / {{ summary.routesTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Học sinh đã lên xe / Tổng chỗ đăng ký</p>
        <p class="text-2xl font-bold">
          {{ summary.passengersBoarded }} / {{ summary.passengersTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Bán trú hôm nay: đang có mặt / đăng ký</p>
        <p class="text-2xl font-bold">
          {{ summary.boardingPresent }} / {{ summary.boardingToday }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hồ sơ y tế đang mở / nặng chưa xong</p>
        <p class="text-2xl font-bold">
          {{ summary.medicalOpen }} / {{ summary.medicalSevereOpen }}
        </p>
      </div>
    </div>

    <div class="flex flex-wrap gap-2">
      <UButton
        icon="i-lucide-bus"
        :variant="tab === 'transport' ? 'solid' : 'soft'"
        @click="tab = 'transport'"
      >
        Xe đưa đón
      </UButton>
      <UButton
        icon="i-lucide-utensils"
        :variant="tab === 'boarding' ? 'solid' : 'soft'"
        @click="tab = 'boarding'"
      >
        Bán trú
      </UButton>
      <UButton
        icon="i-lucide-heart-pulse"
        :variant="tab === 'medical' ? 'solid' : 'soft'"
        @click="tab = 'medical'"
      >
        Y tế
      </UButton>
    </div>

    <!-- Transport -->
    <section v-if="tab === 'transport'" class="space-y-6">
      <section v-if="canManage" class="space-y-3">
        <h2 class="font-semibold">Tạo tuyến xe mới</h2>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tên tuyến">
            <UInput v-model="formRouteName" class="w-64" />
          </UFormField>
          <UFormField label="Chiều tuyến">
            <USelect
              v-model="formDirection"
              :items="
                Object.entries(DIRECTION_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-40"
            />
          </UFormField>
          <UFormField label="Biển số xe">
            <UInput v-model="formVehiclePlate" class="w-36" />
          </UFormField>
          <UFormField label="Tài xế">
            <UInput v-model="formDriverName" class="w-48" />
          </UFormField>
          <UFormField label="Điện thoại tài xế">
            <UInput v-model="formDriverPhone" class="w-40" />
          </UFormField>
          <UFormField label="Số chỗ (1–100)">
            <UInput
              v-model.number="formCapacity"
              type="number"
              min="1"
              max="100"
              class="w-28"
            />
          </UFormField>
          <UFormField label="Giờ khởi hành (HH:MM)">
            <UInput v-model="formDepartureTime" placeholder="06:30" class="w-32" />
          </UFormField>
          <UFormField label="Ghi chú">
            <UInput v-model="formRouteNote" class="w-56" />
          </UFormField>
        </div>
        <UFormField
          label="Danh sách học sinh (mỗi dòng một học sinh: Họ tên | Điểm đón/trả | Mã học sinh | Điện thoại phụ huynh)"
        >
          <UTextarea
            v-model="formPassengers"
            :rows="5"
            class="w-full"
            placeholder="Nguyễn Văn An | Cổng trường | HS-001 | 0900000000"
          />
        </UFormField>
        <UButton
          icon="i-lucide-bus"
          :loading="busy === 'create-route'"
          @click="createRoute"
        >
          Tạo tuyến xe nháp
        </UButton>
      </section>

      <section class="space-y-4">
        <UAlert
          v-if="routesError"
          color="error"
          variant="soft"
          :title="routesError"
          :actions="[{ label: 'Thử lại', onClick: loadRoutes }]"
        />
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo tên tuyến">
            <UInput v-model="routeSearch" class="w-56" @keyup.enter="loadRoutes" />
          </UFormField>
          <UFormField label="Chiều tuyến">
            <USelect
              v-model="routeDirectionFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(DIRECTION_LABELS).map(([value, label]) => ({
                  label,
                  value,
                })),
              ]"
              class="w-40"
            />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="routeStatusFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(ROUTE_STATUS_LABELS).map(
                  ([value, label]) => ({ label, value }),
                ),
              ]"
              class="w-40"
            />
          </UFormField>
          <USelect
            v-model="routesPerPage"
            :items="[20, 50, 100]"
            class="w-24"
            aria-label="Số dòng mỗi trang"
          />
        </div>

        <div v-if="routesLoading" class="space-y-3">
          <USkeleton class="h-64 w-full" />
        </div>
        <div
          v-else-if="!routes.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có tuyến xe nào khớp bộ lọc.
          <template v-if="canManage">
            Tạo tuyến xe đầu tiên ở biểu mẫu phía trên.
          </template>
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Tuyến xe · Chiều tuyến</th>
                <th class="px-4 py-3">Xe · Tài xế</th>
                <th class="px-4 py-3">Học sinh / Số chỗ</th>
                <th class="px-4 py-3">Trạng thái · Người tạo</th>
                <th class="px-4 py-3 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="route in routes"
                :key="route.id"
                class="border-t"
                :class="selectedRoute?.id === route.id ? 'bg-muted/30' : ''"
              >
                <td class="px-4 py-3 font-medium">
                  {{ route.name }}
                  <span class="block text-xs font-normal text-muted">
                    {{ DIRECTION_LABELS[route.direction] ?? route.direction }}
                    <template v-if="route.departureTime">
                      · Khởi hành {{ route.departureTime }}
                    </template>
                    <template v-if="route.note"> · {{ route.note }}</template>
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ route.vehiclePlate ?? '—' }}
                  <span class="block text-xs text-muted">
                    {{ route.driverName ?? 'Chưa ghi tài xế' }}
                    <template v-if="route.driverPhone">
                      · {{ route.driverPhone }}
                    </template>
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ route.passengerCount }}/{{ route.capacity }} chỗ
                  <span class="block text-xs text-muted">
                    {{ route.boardedCount }} đã lên xe ·
                    {{ route.droppedCount }} đã xuống xe
                    <template v-if="route.absentCount">
                      · {{ route.absentCount }} vắng
                    </template>
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ ROUTE_STATUS_LABELS[route.status] ?? route.status }}
                  <span class="block text-xs text-muted">
                    {{ route.createdByName ?? '—' }}
                  </span>
                </td>
                <td class="px-4 py-3">
                  <div class="flex flex-wrap justify-end gap-2">
                    <UButton size="sm" icon="i-lucide-eye" @click="selectRoute(route)">
                      Xem
                    </UButton>
                    <template v-if="canManage">
                      <UButton
                        v-if="['draft', 'suspended'].includes(route.status)"
                        size="sm"
                        variant="soft"
                        icon="i-lucide-play"
                        :loading="busy === `activate-${route.id}`"
                        @click="routeTransition(route, 'activate', 'Đã kích hoạt tuyến xe.')"
                      >
                        Kích hoạt
                      </UButton>
                      <UButton
                        v-if="route.status === 'active'"
                        size="sm"
                        variant="soft"
                        icon="i-lucide-pause"
                        :loading="busy === `suspend-${route.id}`"
                        @click="routeTransition(route, 'suspend', 'Đã tạm dừng tuyến xe.')"
                      >
                        Tạm dừng
                      </UButton>
                      <UButton
                        v-if="['draft', 'suspended'].includes(route.status)"
                        size="sm"
                        variant="soft"
                        icon="i-lucide-archive"
                        :loading="busy === `archive-${route.id}`"
                        @click="routeTransition(route, 'archive', 'Đã lưu trữ tuyến xe.')"
                      >
                        Lưu trữ
                      </UButton>
                      <UButton
                        v-if="route.status !== 'active'"
                        size="sm"
                        color="error"
                        variant="soft"
                        icon="i-lucide-trash-2"
                        :loading="busy === `remove-route-${route.id}`"
                        @click="removeRoute(route)"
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

        <UPagination
          v-if="routesTotal > routesPerPage"
          v-model:page="routesPage"
          :total="routesTotal"
          :items-per-page="routesPerPage"
        />

        <section v-if="routeDetailLoading" class="space-y-3">
          <USkeleton class="h-48 w-full" />
        </section>
        <section
          v-else-if="selectedRoute"
          class="space-y-4 rounded-lg border p-4"
        >
          <div>
            <h2 class="font-semibold">{{ selectedRoute.name }}</h2>
            <p class="text-sm text-muted">
              {{ DIRECTION_LABELS[selectedRoute.direction] ?? selectedRoute.direction }}
              · {{ ROUTE_STATUS_LABELS[selectedRoute.status] ?? selectedRoute.status }}
              · {{ selectedRoute.passengerCount }}/{{ selectedRoute.capacity }}
              chỗ · {{ selectedRoute.boardedCount }} đã lên xe ·
              {{ selectedRoute.droppedCount }} đã xuống xe
            </p>
            <p v-if="selectedRoute.note" class="mt-1 text-sm">
              {{ selectedRoute.note }}
            </p>
          </div>

          <div
            v-if="canManage && ['draft', 'active'].includes(selectedRoute.status)"
            class="flex flex-wrap items-end gap-3"
          >
            <UFormField label="Họ tên học sinh">
              <UInput v-model="formPassengerName" class="w-56" />
            </UFormField>
            <UFormField label="Mã học sinh">
              <UInput v-model="formPassengerCode" class="w-32" />
            </UFormField>
            <UFormField label="Điểm đón/trả">
              <UInput v-model="formPickupPoint" class="w-56" />
            </UFormField>
            <UFormField label="Điện thoại phụ huynh">
              <UInput v-model="formGuardianPhone" class="w-40" />
            </UFormField>
            <UButton
              size="sm"
              icon="i-lucide-user-plus"
              :loading="busy === 'add-passenger'"
              @click="addPassenger"
            >
              Thêm học sinh
            </UButton>
          </div>

          <div
            v-if="!selectedRoute.passengers.length"
            class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
          >
            Tuyến chưa có học sinh nào.
          </div>
          <div v-else class="overflow-x-auto rounded-lg border">
            <table class="w-full text-sm">
              <thead class="bg-muted/50 text-left">
                <tr>
                  <th class="px-4 py-3">#</th>
                  <th class="px-4 py-3">Học sinh</th>
                  <th class="px-4 py-3">Điểm đón/trả</th>
                  <th class="px-4 py-3">Phụ huynh</th>
                  <th class="px-4 py-3">Trạng thái</th>
                  <th class="px-4 py-3 text-right">Ghi nhận</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="passenger in selectedRoute.passengers"
                  :key="passenger.id"
                  class="border-t"
                >
                  <td class="px-4 py-3">{{ passenger.sequence }}</td>
                  <td class="px-4 py-3 font-medium">
                    {{ passenger.studentName }}
                    <span
                      v-if="passenger.studentCode || passenger.note"
                      class="block text-xs font-normal text-muted"
                    >
                      {{ passenger.studentCode ?? '' }}
                      <template v-if="passenger.note">
                        · {{ passenger.note }}
                      </template>
                    </span>
                  </td>
                  <td class="px-4 py-3">{{ passenger.pickupPoint }}</td>
                  <td class="px-4 py-3">{{ passenger.guardianPhone ?? '—' }}</td>
                  <td class="px-4 py-3">
                    {{
                      PASSENGER_STATUS_LABELS[passenger.status] ??
                      passenger.status
                    }}
                  </td>
                  <td class="px-4 py-3">
                    <div
                      v-if="canManage && selectedRoute.status === 'active'"
                      class="flex flex-wrap justify-end gap-2"
                    >
                      <UButton
                        size="sm"
                        variant="soft"
                        icon="i-lucide-log-in"
                        :loading="busy === `passenger-${passenger.id}`"
                        @click="setPassengerStatus(passenger.id, 'boarded')"
                      >
                        Lên xe
                      </UButton>
                      <UButton
                        size="sm"
                        variant="soft"
                        icon="i-lucide-log-out"
                        :loading="busy === `passenger-${passenger.id}`"
                        @click="setPassengerStatus(passenger.id, 'dropped')"
                      >
                        Xuống xe
                      </UButton>
                      <UButton
                        size="sm"
                        variant="soft"
                        icon="i-lucide-user-x"
                        :loading="busy === `passenger-${passenger.id}`"
                        @click="setPassengerStatus(passenger.id, 'absent')"
                      >
                        Vắng
                      </UButton>
                      <UButton
                        size="sm"
                        variant="soft"
                        icon="i-lucide-rotate-ccw"
                        :loading="busy === `passenger-${passenger.id}`"
                        @click="setPassengerStatus(passenger.id, 'registered')"
                      >
                        Đặt lại
                      </UButton>
                      <UButton
                        v-if="passenger.status !== 'cancelled'"
                        size="sm"
                        variant="soft"
                        color="error"
                        icon="i-lucide-ban"
                        :loading="busy === `passenger-${passenger.id}`"
                        @click="setPassengerStatus(passenger.id, 'cancelled')"
                      >
                        Huỷ chỗ
                      </UButton>
                    </div>
                    <span v-else class="block text-right text-muted">—</span>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </section>
      </section>
    </section>

    <!-- Boarding -->
    <section v-else-if="tab === 'boarding'" class="space-y-6">
      <section v-if="canManage" class="space-y-3">
        <h2 class="font-semibold">Đăng ký bán trú</h2>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Họ tên học sinh">
            <UInput v-model="formBoardingName" class="w-56" />
          </UFormField>
          <UFormField label="Mã học sinh">
            <UInput v-model="formBoardingCode" class="w-32" />
          </UFormField>
          <UFormField label="Ngày bán trú">
            <UInput v-model="formBoardingDate" type="date" class="w-44" />
          </UFormField>
          <UFormField label="Bữa ăn">
            <USelect
              v-model="formMealType"
              :items="
                Object.entries(MEAL_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-48"
            />
          </UFormField>
          <UFormField label="Ngủ trưa">
            <USwitch v-model="formNap" />
          </UFormField>
          <UFormField label="Lưu ý ăn uống / dị ứng">
            <UInput v-model="formDietaryNote" class="w-56" />
          </UFormField>
          <UFormField label="Ghi chú">
            <UInput v-model="formBoardingNote" class="w-48" />
          </UFormField>
          <UButton
            icon="i-lucide-utensils"
            :loading="busy === 'create-boarding'"
            @click="createBoarding"
          >
            Đăng ký
          </UButton>
        </div>
      </section>

      <section class="space-y-4">
        <UAlert
          v-if="boardingError"
          color="error"
          variant="soft"
          :title="boardingError"
          :actions="[{ label: 'Thử lại', onClick: loadBoarding }]"
        />
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo học sinh">
            <UInput
              v-model="boardingSearch"
              class="w-56"
              @keyup.enter="loadBoarding"
            />
          </UFormField>
          <UFormField label="Ngày bán trú">
            <UInput v-model="boardingDateFilter" type="date" class="w-44" />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="boardingStatusFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(BOARDING_STATUS_LABELS).map(
                  ([value, label]) => ({ label, value }),
                ),
              ]"
              class="w-44"
            />
          </UFormField>
          <USelect
            v-model="boardingPerPage"
            :items="[20, 50, 100]"
            class="w-24"
            aria-label="Số dòng mỗi trang"
          />
        </div>

        <div v-if="boardingLoading" class="space-y-3">
          <USkeleton class="h-64 w-full" />
        </div>
        <div
          v-else-if="!boarding.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có bản ghi bán trú nào khớp bộ lọc.
          <template v-if="canManage">
            Đăng ký bán trú đầu tiên ở biểu mẫu phía trên.
          </template>
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Học sinh · Ngày</th>
                <th class="px-4 py-3">Bữa ăn · Ngủ trưa</th>
                <th class="px-4 py-3">Lưu ý ăn uống</th>
                <th class="px-4 py-3">Trạng thái · Người tạo</th>
                <th class="px-4 py-3 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="record in boarding" :key="record.id" class="border-t">
                <td class="px-4 py-3 font-medium">
                  {{ record.studentName }}
                  <span class="block text-xs font-normal text-muted">
                    {{ record.serviceDate }}
                    <template v-if="record.studentCode">
                      · {{ record.studentCode }}
                    </template>
                    <template v-if="record.note"> · {{ record.note }}</template>
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ MEAL_LABELS[record.mealType] ?? record.mealType }}
                  <span class="block text-xs text-muted">
                    {{ record.nap ? 'Có ngủ trưa' : 'Không ngủ trưa' }}
                  </span>
                </td>
                <td class="px-4 py-3">{{ record.dietaryNote ?? '—' }}</td>
                <td class="px-4 py-3">
                  {{ BOARDING_STATUS_LABELS[record.status] ?? record.status }}
                  <span class="block text-xs text-muted">
                    {{ record.createdByName ?? '—' }}
                  </span>
                </td>
                <td class="px-4 py-3">
                  <div
                    v-if="canManage"
                    class="flex flex-wrap justify-end gap-2"
                  >
                    <UButton
                      v-if="record.status === 'registered'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-check"
                      :loading="busy === `boarding-${record.id}`"
                      @click="setBoardingStatus(record, 'present')"
                    >
                      Có mặt
                    </UButton>
                    <UButton
                      v-if="record.status === 'present'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-flag"
                      :loading="busy === `boarding-${record.id}`"
                      @click="setBoardingStatus(record, 'completed')"
                    >
                      Kết thúc
                    </UButton>
                    <UButton
                      v-if="record.status === 'registered'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-user-x"
                      :loading="busy === `boarding-${record.id}`"
                      @click="setBoardingStatus(record, 'absent')"
                    >
                      Vắng
                    </UButton>
                    <UButton
                      v-if="record.status === 'registered'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-ban"
                      :loading="busy === `boarding-${record.id}`"
                      @click="setBoardingStatus(record, 'cancelled')"
                    >
                      Huỷ
                    </UButton>
                    <UButton
                      v-if="['registered', 'cancelled'].includes(record.status)"
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `remove-boarding-${record.id}`"
                      @click="removeBoarding(record)"
                    >
                      Xoá
                    </UButton>
                  </div>
                  <span v-else class="block text-right text-muted">—</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <UPagination
          v-if="boardingTotal > boardingPerPage"
          v-model:page="boardingPage"
          :total="boardingTotal"
          :items-per-page="boardingPerPage"
        />
      </section>
    </section>

    <!-- Medical -->
    <section v-else class="space-y-6">
      <section v-if="canManage" class="space-y-3">
        <h2 class="font-semibold">Mở hồ sơ y tế</h2>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Họ tên học sinh">
            <UInput v-model="formMedicalName" class="w-56" />
          </UFormField>
          <UFormField label="Mã học sinh">
            <UInput v-model="formMedicalCode" class="w-32" />
          </UFormField>
          <UFormField label="Loại hồ sơ">
            <USelect
              v-model="formMedicalType"
              :items="
                Object.entries(MEDICAL_TYPE_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-44"
            />
          </UFormField>
          <UFormField label="Mức độ">
            <USelect
              v-model="formSeverity"
              :items="
                Object.entries(SEVERITY_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-40"
            />
          </UFormField>
          <UFormField label="Ngày xảy ra">
            <UInput v-model="formOccurredOn" type="date" class="w-44" />
          </UFormField>
          <UFormField label="Ngày tái kiểm tra">
            <UInput v-model="formFollowUpDate" type="date" class="w-44" />
          </UFormField>
          <UFormField label="Đã báo phụ huynh">
            <USwitch v-model="formGuardianNotified" />
          </UFormField>
        </div>
        <UFormField label="Nội dung y tế">
          <UTextarea v-model="formMedicalSummary" :rows="3" class="w-full" />
        </UFormField>
        <UFormField label="Xử lý đã thực hiện">
          <UTextarea v-model="formActionTaken" :rows="2" class="w-full" />
        </UFormField>
        <UButton
          icon="i-lucide-heart-pulse"
          :loading="busy === 'create-medical'"
          @click="createMedical"
        >
          Mở hồ sơ y tế
        </UButton>
      </section>

      <section class="space-y-4">
        <UAlert
          v-if="medicalError"
          color="error"
          variant="soft"
          :title="medicalError"
          :actions="[{ label: 'Thử lại', onClick: loadMedical }]"
        />
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo học sinh">
            <UInput
              v-model="medicalSearch"
              class="w-56"
              @keyup.enter="loadMedical"
            />
          </UFormField>
          <UFormField label="Loại hồ sơ">
            <USelect
              v-model="medicalTypeFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(MEDICAL_TYPE_LABELS).map(
                  ([value, label]) => ({ label, value }),
                ),
              ]"
              class="w-44"
            />
          </UFormField>
          <UFormField label="Mức độ">
            <USelect
              v-model="medicalSeverityFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(SEVERITY_LABELS).map(([value, label]) => ({
                  label,
                  value,
                })),
              ]"
              class="w-40"
            />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="medicalStatusFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                ...Object.entries(MEDICAL_STATUS_LABELS).map(
                  ([value, label]) => ({ label, value }),
                ),
              ]"
              class="w-44"
            />
          </UFormField>
          <USelect
            v-model="medicalPerPage"
            :items="[20, 50, 100]"
            class="w-24"
            aria-label="Số dòng mỗi trang"
          />
        </div>

        <div v-if="medicalLoading" class="space-y-3">
          <USkeleton class="h-64 w-full" />
        </div>
        <div
          v-else-if="!medical.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có hồ sơ y tế nào khớp bộ lọc.
          <template v-if="canManage">
            Mở hồ sơ y tế đầu tiên ở biểu mẫu phía trên.
          </template>
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Học sinh · Ngày</th>
                <th class="px-4 py-3">Loại · Mức độ</th>
                <th class="px-4 py-3">Nội dung · Xử lý</th>
                <th class="px-4 py-3">Trạng thái · Người tạo</th>
                <th class="px-4 py-3 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="record in medical" :key="record.id" class="border-t">
                <td class="px-4 py-3 font-medium">
                  {{ record.studentName }}
                  <span class="block text-xs font-normal text-muted">
                    {{ record.occurredOn }}
                    <template v-if="record.studentCode">
                      · {{ record.studentCode }}
                    </template>
                    <template v-if="record.followUpDate">
                      · Tái kiểm tra {{ record.followUpDate }}
                    </template>
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ MEDICAL_TYPE_LABELS[record.recordType] ?? record.recordType }}
                  <span class="block text-xs text-muted">
                    {{ SEVERITY_LABELS[record.severity] ?? record.severity }}
                    <template v-if="record.guardianNotified">
                      · Đã báo phụ huynh
                    </template>
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ record.summary }}
                  <span
                    v-if="record.actionTaken"
                    class="block text-xs text-muted"
                  >
                    {{ record.actionTaken }}
                  </span>
                </td>
                <td class="px-4 py-3">
                  {{ MEDICAL_STATUS_LABELS[record.status] ?? record.status }}
                  <span class="block text-xs text-muted">
                    {{ record.createdByName ?? '—' }}
                  </span>
                </td>
                <td class="px-4 py-3">
                  <div
                    v-if="canManage && record.status !== 'resolved'"
                    class="flex flex-wrap justify-end gap-2"
                  >
                    <UButton
                      v-if="['open', 'referred'].includes(record.status)"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-eye"
                      :loading="busy === `medical-${record.id}`"
                      @click="setMedicalStatus(record, 'monitoring')"
                    >
                      Theo dõi
                    </UButton>
                    <UButton
                      v-if="['open', 'monitoring'].includes(record.status)"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-ambulance"
                      :loading="busy === `medical-${record.id}`"
                      @click="setMedicalStatus(record, 'referred')"
                    >
                      Chuyển tuyến
                    </UButton>
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-check"
                      :loading="busy === `medical-${record.id}`"
                      @click="setMedicalStatus(record, 'resolved')"
                    >
                      Xử lý xong
                    </UButton>
                  </div>
                  <span v-else class="block text-right text-muted">—</span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>

        <UPagination
          v-if="medicalTotal > medicalPerPage"
          v-model:page="medicalPage"
          :total="medicalTotal"
          :items-per-page="medicalPerPage"
        />
      </section>
    </section>
  </div>
</template>
