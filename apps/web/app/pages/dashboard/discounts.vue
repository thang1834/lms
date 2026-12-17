<script setup lang="ts">
import type {
  Course,
  Discount,
  DiscountQuote,
  DiscountRedemption,
  DiscountRequest,
  DiscountType,
} from '@lms/api-client';

// Discount codes and promotions (phase 8, issue #12,
// feature 13, FR-DISC-01/02): SUPER_ADMIN/ACADEMIC_MANAGER
// manage the codes of their center (percent or fixed VND,
// cap, minimum order, validity window, total/per-student
// limits, course scope, active switch), CLASS_COORDINATOR
// reads the list and redemption history. The validate
// checker below prices an order server-side without
// consuming a use; redeeming happens at checkout, which is
// a later phase-8 slice. A code that already has
// redemptions keeps its value terms on the server.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

const TYPE_LABELS: Record<DiscountType, string> = {
  PERCENT: 'Giảm theo phần trăm',
  FIXED: 'Giảm số tiền cố định',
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

function valueLabel(discount: Discount): string {
  if (discount.discountType === 'PERCENT') {
    const cap = discount.maxDiscountAmountVnd
      ? `, tối đa ${formatVnd(discount.maxDiscountAmountVnd)}`
      : '';
    return `Giảm ${discount.discountValue}%${cap}`;
  }
  return `Giảm ${formatVnd(discount.discountValue)}`;
}

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

// --- Discount list --------------------------------------------------------
const discounts = ref<Discount[]>([]);
const total = ref(0);
const page = ref(1);
const loading = ref(false);
const activeFilter = ref('');
const typeFilter = ref('');
const search = ref('');
const activeOptions = [
  { label: 'Mọi trạng thái', value: '' },
  { label: 'Đang bật', value: 'true' },
  { label: 'Đã tắt', value: 'false' },
];
const typeOptions = [
  { label: 'Mọi loại giảm', value: '' },
  ...Object.entries(TYPE_LABELS).map(([value, label]) => ({ label, value })),
];

async function loadDiscounts() {
  loading.value = true;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: '20',
    });
    if (activeFilter.value) params.set('isActive', activeFilter.value);
    if (typeFilter.value) params.set('discountType', typeFilter.value);
    if (search.value.trim()) params.set('q', search.value.trim());
    const result = await api.getPage<Discount>(
      `/api/v1/discounts?${params.toString()}`,
    );
    discounts.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    discounts.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}
watch([activeFilter, typeFilter, page], loadDiscounts);

// --- Courses for the scope picker and the checker -------------------------
const courses = ref<Course[]>([]);
const courseOptions = computed(() =>
  courses.value.map((course) => ({
    label: `${course.code} — ${course.name} (${formatVnd(course.tuitionFeeVnd)})`,
    value: course.id,
  })),
);

async function loadCourses() {
  try {
    const result = await api.getPage<Course>('/api/v1/courses?page=1&perPage=100');
    courses.value = result.items;
  } catch {
    courses.value = [];
  }
}

// --- Create / edit form (managers) ----------------------------------------
const editing = ref<Discount | null>(null);
const form = reactive({
  code: '',
  name: '',
  description: '',
  discountType: 'PERCENT' as DiscountType,
  discountValue: 20,
  maxDiscountAmountVnd: null as number | null,
  minOrderAmountVnd: 0,
  startsAt: '',
  endsAt: '',
  usageLimit: null as number | null,
  perStudentLimit: null as number | null,
  isActive: true,
  courseIds: [] as string[],
});
const actionLoading = ref(false);

function resetForm() {
  editing.value = null;
  form.code = '';
  form.name = '';
  form.description = '';
  form.discountType = 'PERCENT';
  form.discountValue = 20;
  form.maxDiscountAmountVnd = null;
  form.minOrderAmountVnd = 0;
  form.startsAt = '';
  form.endsAt = '';
  form.usageLimit = null;
  form.perStudentLimit = null;
  form.isActive = true;
  form.courseIds = [];
}

function toLocalInput(value: string | null): string {
  if (!value) return '';
  const date = new Date(value);
  const pad = (part: number) => String(part).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function startEdit(discount: Discount) {
  editing.value = discount;
  form.code = discount.code;
  form.name = discount.name;
  form.description = discount.description ?? '';
  form.discountType = discount.discountType;
  form.discountValue = discount.discountValue;
  form.maxDiscountAmountVnd = discount.maxDiscountAmountVnd;
  form.minOrderAmountVnd = discount.minOrderAmountVnd;
  form.startsAt = toLocalInput(discount.startsAt);
  form.endsAt = toLocalInput(discount.endsAt);
  form.usageLimit = discount.usageLimit;
  form.perStudentLimit = discount.perStudentLimit;
  form.isActive = discount.isActive;
  form.courseIds = discount.courses.map((course) => course.id);
}

function toggleCourse(courseId: string, checked: boolean) {
  form.courseIds = checked
    ? [...form.courseIds, courseId]
    : form.courseIds.filter((id) => id !== courseId);
}

function formBody(): DiscountRequest {
  return {
    code: editing.value ? null : form.code.trim().toUpperCase(),
    name: form.name.trim(),
    description: form.description.trim() || null,
    discountType: form.discountType,
    discountValue: Number(form.discountValue),
    maxDiscountAmountVnd:
      form.discountType === 'PERCENT' && form.maxDiscountAmountVnd
        ? Number(form.maxDiscountAmountVnd)
        : null,
    minOrderAmountVnd: Number(form.minOrderAmountVnd) || 0,
    startsAt: form.startsAt ? new Date(form.startsAt).toISOString() : null,
    endsAt: form.endsAt ? new Date(form.endsAt).toISOString() : null,
    usageLimit: form.usageLimit ? Number(form.usageLimit) : null,
    perStudentLimit: form.perStudentLimit ? Number(form.perStudentLimit) : null,
    isActive: form.isActive,
    courseIds: form.courseIds,
  };
}

async function saveDiscount() {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    if (editing.value) {
      const updated = await api.put<Discount>(
        `/api/v1/discounts/${editing.value.id}`,
        formBody(),
      );
      toast.add({ title: `Đã cập nhật mã ${updated.code}.`, color: 'success' });
    } else {
      const created = await api.post<Discount>('/api/v1/discounts', formBody());
      toast.add({ title: `Đã tạo mã giảm giá ${created.code}.`, color: 'success' });
    }
    resetForm();
    page.value = 1;
    await loadDiscounts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function toggleActive(discount: Discount) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    const body: DiscountRequest = {
      code: null,
      name: discount.name,
      description: discount.description,
      discountType: discount.discountType,
      discountValue: discount.discountValue,
      maxDiscountAmountVnd: discount.maxDiscountAmountVnd,
      minOrderAmountVnd: discount.minOrderAmountVnd,
      // The API returns PostgreSQL timestamp text; resend
      // it as RFC 3339 so the update validation accepts it.
      startsAt: discount.startsAt ? new Date(discount.startsAt).toISOString() : null,
      endsAt: discount.endsAt ? new Date(discount.endsAt).toISOString() : null,
      usageLimit: discount.usageLimit,
      perStudentLimit: discount.perStudentLimit,
      isActive: !discount.isActive,
      courseIds: discount.courses.map((course) => course.id),
    };
    const updated = await api.put<Discount>(`/api/v1/discounts/${discount.id}`, body);
    toast.add({
      title: updated.isActive
        ? `Đã bật mã ${updated.code}.`
        : `Đã tắt mã ${updated.code}; mã không áp dụng được nữa, lịch sử lượt dùng vẫn giữ.`,
      color: 'success',
    });
    await loadDiscounts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

const deleteTarget = ref<Discount | null>(null);

async function deleteDiscount() {
  if (!deleteTarget.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/discounts/${deleteTarget.value.id}`);
    toast.add({
      title: `Đã xoá mã ${deleteTarget.value.code}. Lịch sử lượt dùng vẫn được giữ.`,
      color: 'success',
    });
    deleteTarget.value = null;
    await loadDiscounts();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Validate checker (no use consumed) -----------------------------------
const checkForm = reactive({
  code: '',
  orderAmountVnd: null as number | null,
  courseId: '',
});
const quote = ref<DiscountQuote | null>(null);
const checking = ref(false);

async function checkCode() {
  if (checking.value) return;
  checking.value = true;
  quote.value = null;
  try {
    quote.value = await api.post<DiscountQuote>('/api/v1/discounts/validate', {
      code: checkForm.code.trim().toUpperCase(),
      orderAmountVnd: checkForm.courseId
        ? null
        : checkForm.orderAmountVnd
          ? Number(checkForm.orderAmountVnd)
          : null,
      courseId: checkForm.courseId || null,
    });
  } catch (error) {
    notifyError(error);
  } finally {
    checking.value = false;
  }
}

// --- Redemption history -----------------------------------------------------
const historyTarget = ref<Discount | null>(null);
const redemptions = ref<DiscountRedemption[]>([]);
const historyTotal = ref(0);
const historyPage = ref(1);

async function loadRedemptions() {
  if (!historyTarget.value) return;
  try {
    const result = await api.getPage<DiscountRedemption>(
      `/api/v1/discounts/${historyTarget.value.id}/redemptions?page=${historyPage.value}&perPage=20`,
    );
    redemptions.value = result.items;
    historyTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    notifyError(error);
    redemptions.value = [];
    historyTotal.value = 0;
  }
}

function showHistory(discount: Discount) {
  historyTarget.value = discount;
  historyPage.value = 1;
  void loadRedemptions();
}
watch(historyPage, loadRedemptions);

onMounted(() => {
  void loadDiscounts();
  void loadCourses();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Mã giảm giá</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Mã khuyến mãi theo phần trăm (có trần giảm tối đa) hoặc số tiền cố định,
        kèm đơn tối thiểu, thời gian hiệu lực, giới hạn tổng lượt và lượt mỗi học
        viên, phạm vi khoá học (không chọn khoá nào nghĩa là áp dụng mọi đơn của
        trung tâm). Kiểm tra mã không trừ lượt; lượt chỉ bị trừ khi học viên áp mã
        thật lúc thanh toán. Mã đã có lượt dùng sẽ giữ nguyên giá trị giảm, chỉ sửa
        được tên, thời hạn, giới hạn, phạm vi và bật/tắt.
      </p>
    </div>

    <UCard v-if="isManager">
      <template #header>
        <h2 class="font-semibold">
          {{ editing ? `Sửa mã ${editing.code}` : 'Tạo mã giảm giá' }}
        </h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2">
        <UFormField label="Mã giảm giá" required>
          <UInput
            v-model="form.code"
            class="w-full uppercase"
            maxlength="50"
            placeholder="Ví dụ: KHAIGIANG2026"
            :disabled="!!editing"
          />
        </UFormField>
        <UFormField label="Tên chương trình" required>
          <UInput
            v-model="form.name"
            class="w-full"
            maxlength="160"
            placeholder="Ví dụ: Ưu đãi khai giảng 2026"
          />
        </UFormField>
        <UFormField label="Loại giảm" required>
          <USelect
            v-model="form.discountType"
            :items="
              Object.entries(TYPE_LABELS).map(([value, label]) => ({ label, value }))
            "
            class="w-full"
          />
        </UFormField>
        <UFormField
          :label="form.discountType === 'PERCENT' ? 'Phần trăm giảm (%)' : 'Số tiền giảm (VNĐ)'"
          required
        >
          <UInput v-model.number="form.discountValue" type="number" min="1" class="w-full" />
        </UFormField>
        <UFormField v-if="form.discountType === 'PERCENT'" label="Giảm tối đa (VNĐ, để trống = không trần)">
          <UInput v-model.number="form.maxDiscountAmountVnd" type="number" min="1" class="w-full" />
        </UFormField>
        <UFormField label="Đơn tối thiểu (VNĐ)">
          <UInput v-model.number="form.minOrderAmountVnd" type="number" min="0" class="w-full" />
        </UFormField>
        <UFormField label="Bắt đầu hiệu lực (để trống = ngay)">
          <UInput v-model="form.startsAt" type="datetime-local" class="w-full" />
        </UFormField>
        <UFormField label="Kết thúc hiệu lực (để trống = không hết hạn)">
          <UInput v-model="form.endsAt" type="datetime-local" class="w-full" />
        </UFormField>
        <UFormField label="Giới hạn tổng lượt (để trống = không giới hạn)">
          <UInput v-model.number="form.usageLimit" type="number" min="1" class="w-full" />
        </UFormField>
        <UFormField label="Giới hạn lượt mỗi học viên (để trống = không giới hạn)">
          <UInput v-model.number="form.perStudentLimit" type="number" min="1" class="w-full" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput v-model="form.description" class="w-full" maxlength="1000" />
        </UFormField>
        <UFormField label="Trạng thái">
          <USwitch v-model="form.isActive" label="Đang bật (áp dụng được)" />
        </UFormField>
      </div>
      <UFormField
        label="Phạm vi khoá học (không chọn khoá nào = mọi khoá/đơn của trung tâm)"
        class="mt-4"
      >
        <div
          v-if="courses.length"
          class="max-h-48 space-y-2 overflow-y-auto rounded-md border border-neutral-200 p-3 dark:border-neutral-800"
        >
          <UCheckbox
            v-for="course in courses"
            :key="course.id"
            :model-value="form.courseIds.includes(course.id)"
            :label="`${course.code} — ${course.name} (${formatVnd(course.tuitionFeeVnd)})`"
            @update:model-value="toggleCourse(course.id, $event === true)"
          />
        </div>
        <p v-else class="text-sm text-neutral-500">Chưa có khoá học nào để giới hạn phạm vi.</p>
      </UFormField>
      <template #footer>
        <div class="flex gap-3">
          <UButton
            icon="i-lucide-ticket-percent"
            :loading="actionLoading"
            :disabled="!form.name.trim() || (!editing && !form.code.trim()) || !form.discountValue"
            @click="saveDiscount"
          >
            {{ editing ? 'Lưu thay đổi' : 'Tạo mã giảm giá' }}
          </UButton>
          <UButton v-if="editing" variant="soft" @click="resetForm">Huỷ sửa</UButton>
        </div>
      </template>
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Kiểm tra mã (không trừ lượt)</h2>
      </template>
      <div class="grid gap-4 md:grid-cols-3">
        <UFormField label="Mã giảm giá" required>
          <UInput v-model="checkForm.code" class="w-full uppercase" placeholder="Nhập mã cần kiểm tra" />
        </UFormField>
        <UFormField label="Khoá học (giá lấy theo học phí niêm yết)">
          <USelect
            v-model="checkForm.courseId"
            :items="[{ label: 'Không chọn khoá — nhập số tiền đơn', value: '' }, ...courseOptions]"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Số tiền đơn (VNĐ)">
          <UInput
            v-model.number="checkForm.orderAmountVnd"
            type="number"
            min="1"
            class="w-full"
            :disabled="!!checkForm.courseId"
          />
        </UFormField>
      </div>
      <p v-if="quote" class="mt-4 text-sm">
        Mã <span class="font-mono font-medium">{{ quote.code }}</span> áp dụng được:
        đơn {{ formatVnd(quote.orderAmountVnd) }} giảm
        <span class="font-medium">{{ formatVnd(quote.discountAmountVnd) }}</span>, còn phải
        trả <span class="font-medium">{{ formatVnd(quote.finalAmountVnd) }}</span>.
      </p>
      <template #footer>
        <UButton
          icon="i-lucide-badge-check"
          variant="soft"
          :loading="checking"
          :disabled="!checkForm.code.trim() || (!checkForm.courseId && !checkForm.orderAmountVnd)"
          @click="checkCode"
        >
          Kiểm tra mã
        </UButton>
      </template>
    </UCard>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Trạng thái">
        <USelect v-model="activeFilter" :items="activeOptions" class="w-48" />
      </UFormField>
      <UFormField label="Loại giảm">
        <USelect v-model="typeFilter" :items="typeOptions" class="w-56" />
      </UFormField>
      <UFormField label="Tìm theo mã / tên chương trình">
        <UInput
          v-model="search"
          icon="i-lucide-search"
          class="w-72"
          @keyup.enter="page = 1; loadDiscounts()"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadDiscounts">
        Làm mới
      </UButton>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Danh sách mã giảm giá ({{ total }})</h2>
      </template>
      <div v-if="discounts.length === 0" class="py-8 text-center text-sm text-neutral-500">
        Chưa có mã giảm giá nào trong trung tâm.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="discount in discounts"
          :key="discount.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              <span class="font-mono">{{ discount.code }}</span> · {{ discount.name }} ·
              {{ valueLabel(discount) }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Đơn tối thiểu {{ formatVnd(discount.minOrderAmountVnd) }} · hiệu lực
              {{ formatDateTime(discount.startsAt) }} → {{ formatDateTime(discount.endsAt) }}
              · đã dùng {{ discount.usedCount }}<span v-if="discount.usageLimit">/{{ discount.usageLimit }}</span>
              lượt<span v-if="discount.perStudentLimit"> · tối đa {{ discount.perStudentLimit }} lượt/học viên</span>
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Phạm vi:
              {{
                discount.courses.length
                  ? discount.courses.map((course) => `${course.code} — ${course.name}`).join(', ')
                  : 'mọi khoá học/đơn của trung tâm'
              }}
            </p>
            <p v-if="discount.description" class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ discount.description }}
            </p>
          </div>
          <UBadge :color="discount.isActive ? 'success' : 'neutral'" variant="soft">
            {{ discount.isActive ? 'Đang bật' : 'Đã tắt' }}
          </UBadge>
          <UButton size="sm" variant="soft" icon="i-lucide-history" @click="showHistory(discount)">
            Lịch sử lượt dùng
          </UButton>
          <template v-if="isManager">
            <UButton size="sm" variant="soft" icon="i-lucide-pencil" @click="startEdit(discount)">
              Sửa
            </UButton>
            <UButton
              size="sm"
              variant="soft"
              :icon="discount.isActive ? 'i-lucide-pause' : 'i-lucide-play'"
              :loading="actionLoading"
              @click="toggleActive(discount)"
            >
              {{ discount.isActive ? 'Tắt mã' : 'Bật mã' }}
            </UButton>
            <UButton
              size="sm"
              color="error"
              variant="soft"
              icon="i-lucide-trash-2"
              @click="deleteTarget = discount"
            >
              Xoá
            </UButton>
          </template>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="page" :total="total" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="historyTarget">
      <template #header>
        <h2 class="font-semibold">
          Lịch sử lượt dùng mã {{ historyTarget.code }} ({{ historyTotal }})
        </h2>
      </template>
      <div v-if="redemptions.length === 0" class="py-6 text-center text-sm text-neutral-500">
        Mã này chưa được áp dụng lần nào.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li v-for="redemption in redemptions" :key="redemption.id" class="py-3">
          <p class="font-medium">
            {{ redemption.studentName }}
            <span v-if="redemption.courseName">· {{ redemption.courseName }}</span>
          </p>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Đơn {{ formatVnd(redemption.orderAmountVnd) }} giảm
            {{ formatVnd(redemption.discountAmountVnd) }}, còn
            {{ formatVnd(redemption.finalAmountVnd) }} · áp lúc
            {{ formatDateTime(redemption.redeemedAt) }} bởi {{ redemption.redeemedByName }}
            <span v-if="redemption.reference">· tham chiếu {{ redemption.reference }}</span>
          </p>
        </li>
      </ul>
      <template #footer>
        <div class="flex items-center gap-3">
          <UPagination v-model:page="historyPage" :total="historyTotal" :items-per-page="20" />
          <UButton variant="soft" @click="historyTarget = null">Đóng</UButton>
        </div>
      </template>
    </UCard>

    <UCard v-if="deleteTarget">
      <template #header>
        <h2 class="font-semibold">Xoá mã {{ deleteTarget.code }}?</h2>
      </template>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Mã sẽ không áp dụng được nữa ngay lập tức. Lịch sử {{ deleteTarget.usedCount }} lượt
        dùng vẫn được giữ để đối soát, và mã này có thể được tạo lại sau khi xoá. Nếu chỉ muốn
        tạm dừng chương trình, hãy dùng nút tắt mã thay vì xoá.
      </p>
      <template #footer>
        <div class="flex gap-3">
          <UButton color="error" icon="i-lucide-trash-2" :loading="actionLoading" @click="deleteDiscount">
            Xác nhận xoá
          </UButton>
          <UButton variant="soft" @click="deleteTarget = null">Huỷ</UButton>
        </div>
      </template>
    </UCard>
  </div>
</template>
