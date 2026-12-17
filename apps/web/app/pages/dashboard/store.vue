<script setup lang="ts">
import type {
  Course,
  CourseEnrollment,
  CourseOrder,
  CourseOrderStatus,
  LinkedChild,
} from '@lms/api-client';
import QRCode from 'qrcode';

// Course store (phase 8, issue #12, FR-CRS-01..04): the
// published catalog split into free and paid courses. A
// student enrolls into a free course in one click or
// checks out a paid one (optional discount code, server
// computes every amount) and pays the dynamic VietQR code
// whose amount and transfer content the server fixed; the
// page polls the order until the bank webhook activates
// access. A parent buys for a linked child, front-desk
// staff (SUPER_ADMIN/CLASS_COORDINATOR) name the student,
// ACADEMIC_MANAGER only reads orders. Refunds and receipt
// email are later slices.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isStudent = computed(() => auth.roles.includes('STUDENT'));
const isParent = computed(
  () => auth.roles.includes('PARENT') && !auth.roles.includes('STUDENT'),
);
const isFrontDesk = computed(() =>
  ['SUPER_ADMIN', 'CLASS_COORDINATOR'].some((role) => auth.roles.includes(role)),
);
const canBuy = computed(() => isStudent.value || isParent.value || isFrontDesk.value);

const STATUS_LABELS: Record<CourseOrderStatus, string> = {
  pending: 'Chờ thanh toán',
  paid: 'Đã thanh toán',
  expired: 'Đã hết hạn',
  cancelled: 'Đã huỷ',
};
const STATUS_COLORS: Record<CourseOrderStatus, 'warning' | 'success' | 'neutral' | 'error'> = {
  pending: 'warning',
  paid: 'success',
  expired: 'neutral',
  cancelled: 'error',
};

function formatVnd(value: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(value)} ₫`;
}

function formatDateTime(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

// --- Who the purchase is for ----------------------------------------------
const children = ref<LinkedChild[]>([]);
const childId = ref('');
const staffStudentId = ref('');

const studentId = computed<string | null>(() => {
  if (isStudent.value) return null;
  if (isParent.value) return childId.value || null;
  if (isFrontDesk.value) return staffStudentId.value.trim() || null;
  return null;
});
const buyerReady = computed(
  () => isStudent.value || studentId.value !== null,
);

async function loadChildren() {
  if (!isParent.value) return;
  try {
    const result = await api.getPage<LinkedChild>(
      '/api/v1/attendance/my-children?page=1&perPage=100',
    );
    children.value = result.items;
    childId.value = result.items[0]?.studentUserId ?? '';
  } catch {
    children.value = [];
  }
}
const childOptions = computed(() =>
  children.value.map((child) => ({
    label: child.studentName,
    value: child.studentUserId,
  })),
);

// --- Catalog, access and orders -------------------------------------------
const courses = ref<Course[]>([]);
const enrollments = ref<CourseEnrollment[]>([]);
const orders = ref<CourseOrder[]>([]);
const loading = ref(false);
const search = ref('');
const priceFilter = ref('');
const priceOptions = [
  { label: 'Mọi khoá học', value: '' },
  { label: 'Miễn phí', value: 'free' },
  { label: 'Có phí', value: 'paid' },
];

const visibleCourses = computed(() =>
  courses.value.filter((course) => {
    if (priceFilter.value === 'free' && course.tuitionFeeVnd > 0) return false;
    if (priceFilter.value === 'paid' && course.tuitionFeeVnd === 0) return false;
    const needle = search.value.trim().toLowerCase();
    if (!needle) return true;
    return (
      course.name.toLowerCase().includes(needle) ||
      course.code.toLowerCase().includes(needle) ||
      course.subjectName.toLowerCase().includes(needle)
    );
  }),
);

const enrolledCourseIds = computed(
  () =>
    new Set(
      enrollments.value
        .filter((enrollment) => enrollment.status === 'active')
        .filter(
          (enrollment) =>
            !studentId.value || enrollment.studentId === studentId.value,
        )
        .map((enrollment) => enrollment.courseId),
    ),
);
const pendingOrderByCourse = computed(() => {
  const map = new Map<string, CourseOrder>();
  for (const order of orders.value) {
    if (order.status !== 'pending') continue;
    if (studentId.value && order.studentId !== studentId.value) continue;
    map.set(order.courseId, order);
  }
  return map;
});

async function loadStore() {
  loading.value = true;
  try {
    const [coursePage, enrollmentPage, orderPage] = await Promise.all([
      api.getPage<Course>('/api/v1/courses?page=1&perPage=100&status=published'),
      api.getPage<CourseEnrollment>('/api/v1/course-enrollments?page=1&perPage=100'),
      api.getPage<CourseOrder>('/api/v1/course-orders?page=1&perPage=20'),
    ]);
    courses.value = coursePage.items.filter(
      (course) => course.status === 'published',
    );
    enrollments.value = enrollmentPage.items;
    orders.value = orderPage.items;
  } catch (error) {
    notifyError(error);
  } finally {
    loading.value = false;
  }
}

// --- Free enrollment --------------------------------------------------------
const enrollingId = ref('');

async function enrollFree(course: Course) {
  if (enrollingId.value) return;
  enrollingId.value = course.id;
  try {
    await api.post<CourseEnrollment>(`/api/v1/courses/${course.id}/enroll`, {
      studentId: studentId.value,
    });
    toast.add({
      title: `Đã ghi danh khoá ${course.name}. Chúc bạn học tốt!`,
      color: 'success',
    });
    await loadStore();
  } catch (error) {
    notifyError(error);
  } finally {
    enrollingId.value = '';
  }
}

// --- Paid checkout ----------------------------------------------------------
const checkoutCourse = ref<Course | null>(null);
const discountCode = ref('');
const checkingOut = ref(false);
const activeOrder = ref<CourseOrder | null>(null);
const qrImage = ref('');
let pollTimer: ReturnType<typeof setInterval> | null = null;

async function renderQr(order: CourseOrder) {
  qrImage.value = '';
  if (!order.vietqrPayload) return;
  try {
    qrImage.value = await QRCode.toDataURL(order.vietqrPayload, {
      width: 280,
      margin: 1,
    });
  } catch {
    // The payload text and bank details below stay usable
    // even if QR rendering fails on this device.
    qrImage.value = '';
  }
}

function stopPolling() {
  if (pollTimer) {
    clearInterval(pollTimer);
    pollTimer = null;
  }
}

function startPolling(order: CourseOrder) {
  stopPolling();
  if (order.status !== 'pending') return;
  pollTimer = setInterval(async () => {
    try {
      const fresh = await api.get<CourseOrder>(
        `/api/v1/course-orders/${order.id}`,
      );
      activeOrder.value = fresh;
      if (fresh.status !== 'pending') {
        stopPolling();
        if (fresh.status === 'paid') {
          toast.add({
            title: `Thanh toán thành công, đã mở khoá ${fresh.courseName}.`,
            color: 'success',
          });
        } else {
          toast.add({
            title: 'Đơn đã hết hạn thanh toán. Hãy tạo đơn mới nếu vẫn muốn mua.',
            color: 'warning',
          });
        }
        await loadStore();
      }
    } catch {
      // A transient poll failure keeps the QR on screen;
      // the next tick retries.
    }
  }, 5000);
}

async function openOrder(order: CourseOrder) {
  activeOrder.value = order;
  checkoutCourse.value = null;
  await renderQr(order);
  startPolling(order);
}

async function checkout() {
  const course = checkoutCourse.value;
  if (!course || checkingOut.value) return;
  checkingOut.value = true;
  try {
    const order = await api.post<CourseOrder>(
      `/api/v1/courses/${course.id}/checkout`,
      {
        studentId: studentId.value,
        discountCode: discountCode.value.trim().toUpperCase() || null,
      },
      { 'idempotency-key': crypto.randomUUID() },
    );
    discountCode.value = '';
    if (order.status === 'paid') {
      toast.add({
        title: `Mã giảm giá đã thanh toán toàn bộ khoá ${order.courseName}.`,
        color: 'success',
      });
      checkoutCourse.value = null;
      await loadStore();
      return;
    }
    await openOrder(order);
    await loadStore();
  } catch (error) {
    notifyError(error);
  } finally {
    checkingOut.value = false;
  }
}

async function copyText(value: string, label: string) {
  try {
    await navigator.clipboard.writeText(value);
    toast.add({ title: `Đã sao chép ${label}.`, color: 'success' });
  } catch {
    toast.add({ title: 'Không sao chép được trên thiết bị này.', color: 'warning' });
  }
}

onMounted(() => {
  void loadChildren();
  void loadStore();
});
onBeforeUnmount(stopPolling);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Cửa hàng khoá học</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Khoá miễn phí đăng ký học ngay một chạm. Khoá có phí thanh toán bằng mã
        VietQR động đúng số tiền sau giảm giá; hệ thống tự mở khoá ngay khi ngân
        hàng xác nhận chuyển khoản, không cần gửi biên lai.
      </p>
    </div>

    <UCard v-if="isParent || isFrontDesk">
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField v-if="isParent" label="Mua cho con" required>
          <USelect
            v-model="childId"
            :items="childOptions"
            class="w-full"
            placeholder="Chọn học viên"
          />
        </UFormField>
        <UFormField
          v-if="isFrontDesk"
          label="Mã học viên (UUID) mua hộ"
          required
          hint="Nhân viên quầy nhập mã học viên cần ghi danh/mua khoá."
        >
          <UInput v-model="staffStudentId" class="w-full" placeholder="UUID học viên" />
        </UFormField>
      </div>
    </UCard>

    <UCard>
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">Danh mục khoá học</h2>
          <div class="ms-auto flex flex-wrap gap-3">
            <UInput
              v-model="search"
              icon="i-lucide-search"
              placeholder="Tìm theo tên, mã, môn học"
            />
            <USelect v-model="priceFilter" :items="priceOptions" class="w-40" />
          </div>
        </div>
      </template>
      <p v-if="loading" class="text-sm text-neutral-500">Đang tải danh mục…</p>
      <p
        v-else-if="visibleCourses.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Chưa có khoá học nào đang mở bán khớp bộ lọc.
      </p>
      <div v-else class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        <div
          v-for="course in visibleCourses"
          :key="course.id"
          class="flex flex-col gap-2 rounded-lg border border-neutral-200 p-4 dark:border-neutral-800"
        >
          <div class="flex items-start justify-between gap-2">
            <div>
              <p class="font-semibold">{{ course.name }}</p>
              <p class="text-xs text-neutral-500">
                {{ course.code }} · {{ course.subjectName }} ·
                {{ course.totalSessions }} buổi
              </p>
            </div>
            <UBadge :color="course.tuitionFeeVnd === 0 ? 'success' : 'primary'" variant="soft">
              {{ course.tuitionFeeVnd === 0 ? 'Miễn phí' : formatVnd(course.tuitionFeeVnd) }}
            </UBadge>
          </div>
          <p
            v-if="course.description"
            class="line-clamp-3 text-sm text-neutral-500 dark:text-neutral-400"
          >
            {{ course.description }}
          </p>
          <div class="mt-auto pt-2">
            <UButton
              v-if="enrolledCourseIds.has(course.id)"
              color="neutral"
              variant="soft"
              icon="i-lucide-check"
              disabled
              block
            >
              Đã ghi danh
            </UButton>
            <UButton
              v-else-if="pendingOrderByCourse.has(course.id)"
              color="warning"
              variant="soft"
              icon="i-lucide-qr-code"
              block
              @click="openOrder(pendingOrderByCourse.get(course.id)!)"
            >
              Tiếp tục thanh toán đơn chờ
            </UButton>
            <UButton
              v-else-if="course.tuitionFeeVnd === 0"
              icon="i-lucide-play"
              :loading="enrollingId === course.id"
              :disabled="!canBuy || !buyerReady"
              block
              @click="enrollFree(course)"
            >
              Đăng ký học ngay (Free)
            </UButton>
            <UButton
              v-else
              icon="i-lucide-shopping-bag"
              :disabled="!canBuy || !buyerReady"
              block
              @click="checkoutCourse = course"
            >
              Mua khoá học
            </UButton>
          </div>
        </div>
      </div>
    </UCard>

    <UCard v-if="checkoutCourse">
      <template #header>
        <h2 class="font-semibold">Thanh toán khoá {{ checkoutCourse.name }}</h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2">
        <div class="space-y-2 text-sm">
          <p>
            Học phí niêm yết:
            <strong>{{ formatVnd(checkoutCourse.tuitionFeeVnd) }}</strong>
          </p>
          <p class="text-neutral-500 dark:text-neutral-400">
            Số tiền thực trả do máy chủ tính sau khi áp mã giảm giá (nếu có) và
            được ghi cố định vào mã VietQR. Đơn chờ thanh toán có thời hạn; quá
            hạn hệ thống tự huỷ hiệu lực mã QR của đơn.
          </p>
        </div>
        <UFormField label="Mã giảm giá (nếu có)">
          <UInput
            v-model="discountCode"
            class="w-full uppercase"
            maxlength="50"
            placeholder="Ví dụ: KHAIGIANG2026"
          />
        </UFormField>
      </div>
      <template #footer>
        <div class="flex gap-3">
          <UButton icon="i-lucide-qr-code" :loading="checkingOut" @click="checkout">
            Tạo mã VietQR thanh toán
          </UButton>
          <UButton color="neutral" variant="ghost" @click="checkoutCourse = null">
            Huỷ
          </UButton>
        </div>
      </template>
    </UCard>

    <UCard v-if="activeOrder">
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">
            Đơn {{ activeOrder.orderCode }} — {{ activeOrder.courseName }}
          </h2>
          <UBadge :color="STATUS_COLORS[activeOrder.status]" variant="soft">
            {{ STATUS_LABELS[activeOrder.status] }}
          </UBadge>
        </div>
      </template>
      <div class="grid gap-6 md:grid-cols-2">
        <div v-if="activeOrder.status === 'pending'" class="space-y-3 text-center">
          <img
            v-if="qrImage"
            :src="qrImage"
            alt="Mã VietQR thanh toán khoá học"
            class="mx-auto h-64 w-64"
          >
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Quét mã bằng ứng dụng ngân hàng. Trang tự kiểm tra mỗi 5 giây và mở
            khoá ngay khi ngân hàng xác nhận.
          </p>
          <p class="text-sm">
            Hết hạn thanh toán: <strong>{{ formatDateTime(activeOrder.expiresAt) }}</strong>
          </p>
        </div>
        <dl class="space-y-2 text-sm">
          <div class="flex justify-between gap-4">
            <dt class="text-neutral-500">Học viên</dt>
            <dd class="font-medium">{{ activeOrder.studentName }}</dd>
          </div>
          <div class="flex justify-between gap-4">
            <dt class="text-neutral-500">Học phí niêm yết</dt>
            <dd>{{ formatVnd(activeOrder.listAmountVnd) }}</dd>
          </div>
          <div v-if="activeOrder.discountAmountVnd > 0" class="flex justify-between gap-4">
            <dt class="text-neutral-500">
              Giảm giá {{ activeOrder.discountCode }}
            </dt>
            <dd>-{{ formatVnd(activeOrder.discountAmountVnd) }}</dd>
          </div>
          <div class="flex justify-between gap-4 text-base">
            <dt class="font-medium">Số tiền chuyển khoản</dt>
            <dd class="font-semibold">{{ formatVnd(activeOrder.finalAmountVnd) }}</dd>
          </div>
          <div v-if="activeOrder.bankAccountNumber" class="flex justify-between gap-4">
            <dt class="text-neutral-500">Tài khoản nhận</dt>
            <dd class="font-medium">
              {{ activeOrder.bankAccountNumber }}
              <span v-if="activeOrder.bankAccountName">
                ({{ activeOrder.bankAccountName }})
              </span>
            </dd>
          </div>
          <div class="flex items-center justify-between gap-4">
            <dt class="text-neutral-500">Nội dung chuyển khoản</dt>
            <dd class="flex items-center gap-2 font-mono font-semibold">
              {{ activeOrder.transferContent }}
              <UButton
                size="xs"
                color="neutral"
                variant="ghost"
                icon="i-lucide-copy"
                aria-label="Sao chép nội dung chuyển khoản"
                @click="copyText(activeOrder.transferContent, 'nội dung chuyển khoản')"
              />
            </dd>
          </div>
          <p
            v-if="activeOrder.status === 'pending'"
            class="rounded-md bg-amber-50 p-3 text-amber-800 dark:bg-amber-950 dark:text-amber-200"
          >
            Chuyển đúng số tiền và giữ nguyên nội dung chuyển khoản để hệ thống
            tự kích hoạt. Chuyển sai số tiền hoặc sai nội dung sẽ cần trung tâm
            đối soát thủ công.
          </p>
          <p
            v-else-if="activeOrder.status === 'paid'"
            class="rounded-md bg-emerald-50 p-3 text-emerald-800 dark:bg-emerald-950 dark:text-emerald-200"
          >
            Đã thanh toán {{ formatDateTime(activeOrder.paidAt) }}. Khoá học đã
            được mở cho học viên.
          </p>
        </dl>
      </div>
      <template #footer>
        <UButton
          color="neutral"
          variant="ghost"
          @click="stopPolling(); activeOrder = null"
        >
          Đóng
        </UButton>
      </template>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Đơn mua gần đây</h2>
      </template>
      <p
        v-if="orders.length === 0"
        class="text-sm text-neutral-500 dark:text-neutral-400"
      >
        Chưa có đơn mua khoá học nào trong phạm vi của bạn.
      </p>
      <div v-else class="overflow-x-auto">
        <table class="w-full text-left text-sm">
          <thead>
            <tr class="border-b border-neutral-200 dark:border-neutral-800">
              <th class="py-2 pe-4 font-medium">Mã đơn</th>
              <th class="py-2 pe-4 font-medium">Khoá học</th>
              <th class="py-2 pe-4 font-medium">Học viên</th>
              <th class="py-2 pe-4 font-medium">Số tiền</th>
              <th class="py-2 pe-4 font-medium">Trạng thái</th>
              <th class="py-2 font-medium">Ngày tạo</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="order in orders"
              :key="order.id"
              class="cursor-pointer border-b border-neutral-100 hover:bg-neutral-50 dark:border-neutral-900 dark:hover:bg-neutral-900"
              @click="openOrder(order)"
            >
              <td class="py-2 pe-4 font-mono">{{ order.orderCode }}</td>
              <td class="py-2 pe-4">{{ order.courseName }}</td>
              <td class="py-2 pe-4">{{ order.studentName }}</td>
              <td class="py-2 pe-4">{{ formatVnd(order.finalAmountVnd) }}</td>
              <td class="py-2 pe-4">
                <UBadge :color="STATUS_COLORS[order.status]" variant="soft">
                  {{ STATUS_LABELS[order.status] }}
                </UBadge>
              </td>
              <td class="py-2">{{ formatDateTime(order.createdAt) }}</td>
            </tr>
          </tbody>
        </table>
      </div>
    </UCard>
  </div>
</template>
