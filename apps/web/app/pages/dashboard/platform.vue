<script setup lang="ts">
import { useForm } from 'vee-validate';

import type { CreateCenterResponse, PlatformCenter, ServicePlan } from '@lms/api-client';

// Platform administration (feature 91): tenant centers and service
// plans. The menu entry and this page are PLATFORM_ADMIN-only; the
// backend platform-permission check stays the final gate either way.
// The operator sees operational fields and counts only, never tenant
// business records.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const CENTER_STATUS_LABELS: Record<string, string> = {
  trial: 'Dùng thử',
  active: 'Đang hoạt động',
  locked: 'Đã khoá',
};

const isPlatformAdmin = computed(() => auth.roles.includes('PLATFORM_ADMIN'));

const section = ref<'centers' | 'plans'>('centers');

const centers = ref<PlatformCenter[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const search = ref('');
const statusFilter = ref('all');
const loading = ref(true);
const loadError = ref<string | null>(null);

const plans = ref<ServicePlan[]>([]);
const plansLoading = ref(true);
const plansError = ref<string | null>(null);
const planSearch = ref('');

const busyId = ref<string | null>(null);

type Panel =
  | { kind: 'create-center' }
  | { kind: 'edit-center'; center: PlatformCenter }
  | { kind: 'toggle-lock'; center: PlatformCenter }
  | { kind: 'create-plan' }
  | { kind: 'edit-plan'; plan: ServicePlan }
  | {
      kind: 'activation-code';
      centerName: string;
      centerSlug: string;
      adminName: string;
      adminEmail: string;
      code: string;
      expiresAt: string;
    }
  | null;
const panel = ref<Panel>(null);
const panelError = ref<string | null>(null);
const unlockStatus = ref<'active' | 'trial'>('active');

const activePlans = computed(() => plans.value.filter((plan) => plan.isActive));
const visiblePlans = computed(() => {
  const keyword = planSearch.value.trim().toLowerCase();
  if (!keyword) return plans.value;
  return plans.value.filter(
    (plan) =>
      plan.name.toLowerCase().includes(keyword) || plan.code.toLowerCase().includes(keyword),
  );
});

function formatDate(value: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function formatPrice(plan: ServicePlan): string {
  if (plan.monthlyPriceVnd === null) return 'Liên hệ';
  return `${new Intl.NumberFormat('vi-VN').format(plan.monthlyPriceVnd)} ₫/tháng`;
}

function formatLimit(value: number | null, unit = ''): string {
  if (value === null) return 'Không giới hạn';
  return `${new Intl.NumberFormat('vi-VN').format(value)}${unit}`;
}

/** Empty form field means null (contact sales / unlimited / no renewal). */
function optionalNumber(value: string): number | null {
  return value.trim() === '' ? null : Number(value);
}

function planSelectItems(includePlanId?: string | null) {
  // A center may sit on a retired plan; keep that plan selectable so
  // editing the center does not silently move it to another plan.
  return plans.value
    .filter((plan) => plan.isActive || plan.id === includePlanId)
    .map((plan) => ({
      label: plan.isActive ? plan.name : `${plan.name} (đã ngừng bán)`,
      value: plan.id,
    }));
}

async function loadCenters() {
  if (!isPlatformAdmin.value) {
    loading.value = false;
    return;
  }
  loading.value = true;
  loadError.value = null;
  const params = new URLSearchParams({
    page: String(page.value),
    perPage: String(perPage.value),
  });
  if (search.value.trim()) params.set('search', search.value.trim());
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  try {
    const result = await api.getPage<PlatformCenter>(`/api/v1/platform/centers?${params}`);
    centers.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function loadPlans() {
  if (!isPlatformAdmin.value) {
    plansLoading.value = false;
    return;
  }
  plansLoading.value = true;
  plansError.value = null;
  try {
    // The plan list also feeds the center create/edit selects, so load
    // every page instead of only the first one.
    const items: ServicePlan[] = [];
    let planPage = 1;
    for (;;) {
      const result = await api.getPage<ServicePlan>(
        `/api/v1/platform/service-plans?page=${planPage}&perPage=100`,
      );
      items.push(...result.items);
      if (result.items.length === 0 || items.length >= (result.meta?.total ?? items.length)) {
        break;
      }
      planPage += 1;
    }
    plans.value = items;
  } catch (error) {
    plansError.value = errorMessage(error);
  } finally {
    plansLoading.value = false;
  }
}

let searchTimer: ReturnType<typeof setTimeout> | undefined;
watch(search, () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    page.value = 1;
    void loadCenters();
  }, 400);
});
watch([statusFilter, perPage], () => {
  page.value = 1;
  void loadCenters();
});
watch(page, loadCenters);
onMounted(() => {
  void loadCenters();
  void loadPlans();
});

function openPanel(next: Panel) {
  panel.value = next;
  panelError.value = null;
  if (next?.kind === 'create-center') {
    createCenterForm.resetForm({
      values: {
        name: '',
        slug: '',
        servicePlanId: activePlans.value[0]?.id ?? '',
        adminFullName: '',
        adminEmail: '',
        status: 'trial',
      },
    });
  }
  if (next?.kind === 'edit-center') {
    editCenterForm.resetForm({
      values: {
        name: next.center.name,
        servicePlanId: next.center.servicePlanId ?? 'none',
        renewDays: '',
      },
    });
  }
  if (next?.kind === 'toggle-lock') unlockStatus.value = 'active';
  if (next?.kind === 'create-plan') {
    createPlanForm.resetForm({
      values: {
        code: '',
        name: '',
        monthlyPriceVnd: '',
        maxActiveStudents: '',
        maxCampuses: '',
        storageLimitGb: '',
        trialDays: '14',
        sortOrder: '0',
      },
    });
  }
  if (next?.kind === 'edit-plan') {
    const plan = next.plan;
    editPlanForm.resetForm({
      values: {
        name: plan.name,
        monthlyPriceVnd: plan.monthlyPriceVnd?.toString() ?? '',
        maxActiveStudents: plan.maxActiveStudents?.toString() ?? '',
        maxCampuses: plan.maxCampuses?.toString() ?? '',
        storageLimitGb: plan.storageLimitGb?.toString() ?? '',
        trialDays: String(plan.trialDays),
        sortOrder: String(plan.sortOrder),
        isActive: plan.isActive,
      },
    });
  }
}

function closePanel() {
  // An activation code is shown exactly once and never persisted;
  // closing the panel drops it from memory.
  panel.value = null;
  panelError.value = null;
}

const createCenterForm = useForm({ validationSchema: toTypedSchema(createCenterSchema) });
const [centerName, centerNameAttrs] = createCenterForm.defineField('name');
const [centerSlug, centerSlugAttrs] = createCenterForm.defineField('slug');
const [centerPlanId] = createCenterForm.defineField('servicePlanId');
const [centerAdminName, centerAdminNameAttrs] = createCenterForm.defineField('adminFullName');
const [centerAdminEmail, centerAdminEmailAttrs] = createCenterForm.defineField('adminEmail');
const [centerStatus] = createCenterForm.defineField('status');

const submitCreateCenter = createCenterForm.handleSubmit(async (values) => {
  panelError.value = null;
  try {
    const created = await api.post<CreateCenterResponse>('/api/v1/platform/centers', values);
    createCenterForm.resetForm();
    openPanel({
      kind: 'activation-code',
      centerName: created.name,
      centerSlug: created.slug,
      adminName: values.adminFullName,
      adminEmail: created.adminEmail,
      code: created.activationCode,
      expiresAt: created.activationExpiresAt,
    });
    await Promise.all([loadCenters(), loadPlans()]);
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

const editCenterForm = useForm({ validationSchema: toTypedSchema(editCenterSchema) });
const [editCenterName, editCenterNameAttrs] = editCenterForm.defineField('name');
const [editCenterPlanId] = editCenterForm.defineField('servicePlanId');
const [editCenterRenewDays, editCenterRenewDaysAttrs] = editCenterForm.defineField('renewDays');

const submitEditCenter = editCenterForm.handleSubmit(async (values) => {
  if (panel.value?.kind !== 'edit-center') return;
  panelError.value = null;
  const renewDays = optionalNumber(values.renewDays);
  try {
    await api.put<PlatformCenter>(`/api/v1/platform/centers/${panel.value.center.id}`, {
      name: values.name,
      servicePlanId: values.servicePlanId === 'none' ? null : values.servicePlanId,
      ...(renewDays === null ? {} : { renewDays }),
    });
    toast.add({ title: 'Đã cập nhật trung tâm.', color: 'success' });
    closePanel();
    await Promise.all([loadCenters(), loadPlans()]);
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

async function toggleLock() {
  if (panel.value?.kind !== 'toggle-lock') return;
  const center = panel.value.center;
  const locking = center.status !== 'locked';
  busyId.value = center.id;
  panelError.value = null;
  try {
    await api.put<PlatformCenter>(`/api/v1/platform/centers/${center.id}`, {
      status: locking ? 'locked' : unlockStatus.value,
    });
    toast.add({
      title: locking ? 'Đã khoá trung tâm.' : 'Đã mở khoá trung tâm.',
      color: 'success',
    });
    closePanel();
    await loadCenters();
  } catch (error) {
    panelError.value = errorMessage(error);
  } finally {
    busyId.value = null;
  }
}

// The spread-built plan schemas lose VeeValidate's value inference, so
// read the validated fields defensively instead of trusting the type.
function planPayload(values: Record<string, unknown>) {
  return {
    name: String(values.name),
    monthlyPriceVnd: optionalNumber(String(values.monthlyPriceVnd ?? '')),
    maxActiveStudents: optionalNumber(String(values.maxActiveStudents ?? '')),
    maxCampuses: optionalNumber(String(values.maxCampuses ?? '')),
    storageLimitGb: optionalNumber(String(values.storageLimitGb ?? '')),
    trialDays: Number(values.trialDays),
    sortOrder: Number(values.sortOrder),
  };
}

const createPlanForm = useForm({ validationSchema: toTypedSchema(createServicePlanSchema) });
const [planCode, planCodeAttrs] = createPlanForm.defineField('code');
const [planName, planNameAttrs] = createPlanForm.defineField('name');
const [planPrice, planPriceAttrs] = createPlanForm.defineField('monthlyPriceVnd');
const [planMaxStudents, planMaxStudentsAttrs] = createPlanForm.defineField('maxActiveStudents');
const [planMaxCampuses, planMaxCampusesAttrs] = createPlanForm.defineField('maxCampuses');
const [planStorage, planStorageAttrs] = createPlanForm.defineField('storageLimitGb');
const [planTrialDays, planTrialDaysAttrs] = createPlanForm.defineField('trialDays');
const [planSortOrder, planSortOrderAttrs] = createPlanForm.defineField('sortOrder');

const submitCreatePlan = createPlanForm.handleSubmit(async (values) => {
  panelError.value = null;
  try {
    await api.post<ServicePlan>('/api/v1/platform/service-plans', {
      code: values.code,
      ...planPayload(values),
    });
    toast.add({ title: 'Đã tạo gói dịch vụ.', color: 'success' });
    createPlanForm.resetForm();
    closePanel();
    await loadPlans();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

const editPlanForm = useForm({ validationSchema: toTypedSchema(editServicePlanSchema) });
const [editPlanName, editPlanNameAttrs] = editPlanForm.defineField('name');
const [editPlanPrice, editPlanPriceAttrs] = editPlanForm.defineField('monthlyPriceVnd');
const [editPlanMaxStudents, editPlanMaxStudentsAttrs] =
  editPlanForm.defineField('maxActiveStudents');
const [editPlanMaxCampuses, editPlanMaxCampusesAttrs] = editPlanForm.defineField('maxCampuses');
const [editPlanStorage, editPlanStorageAttrs] = editPlanForm.defineField('storageLimitGb');
const [editPlanTrialDays, editPlanTrialDaysAttrs] = editPlanForm.defineField('trialDays');
const [editPlanSortOrder, editPlanSortOrderAttrs] = editPlanForm.defineField('sortOrder');
const [editPlanIsActive] = editPlanForm.defineField('isActive');

const submitEditPlan = editPlanForm.handleSubmit(async (values) => {
  if (panel.value?.kind !== 'edit-plan') return;
  panelError.value = null;
  try {
    await api.put<ServicePlan>(`/api/v1/platform/service-plans/${panel.value.plan.id}`, {
      ...planPayload(values),
      isActive: values.isActive,
    });
    toast.add({ title: 'Đã cập nhật gói dịch vụ.', color: 'success' });
    closePanel();
    await Promise.all([loadPlans(), loadCenters()]);
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

async function togglePlanActive(plan: ServicePlan) {
  busyId.value = plan.id;
  try {
    await api.put<ServicePlan>(`/api/v1/platform/service-plans/${plan.id}`, {
      isActive: !plan.isActive,
    });
    toast.add({
      title: plan.isActive ? 'Đã ngừng bán gói.' : 'Đã mở bán lại gói.',
      color: 'success',
    });
    await loadPlans();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busyId.value = null;
  }
}

async function copyCode(code: string) {
  try {
    await navigator.clipboard.writeText(code);
    toast.add({ title: 'Đã sao chép mã kích hoạt.', color: 'success' });
  } catch {
    toast.add({ title: 'Không sao chép được. Hãy chép tay mã hiển thị.', color: 'error' });
  }
}
</script>

<template>
  <div class="space-y-6">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h1 class="text-2xl font-semibold tracking-tight">Quản trị nền tảng</h1>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Trung tâm khách hàng và gói dịch vụ của nền tảng.
        </p>
      </div>
      <div v-if="isPlatformAdmin" class="flex flex-wrap gap-2">
        <UButton
          icon="i-lucide-building-2"
          variant="soft"
          @click="openPanel({ kind: 'create-center' })"
        >
          Tạo trung tâm
        </UButton>
        <UButton icon="i-lucide-package-plus" @click="openPanel({ kind: 'create-plan' })">
          Tạo gói dịch vụ
        </UButton>
      </div>
    </div>

    <UAlert
      v-if="!isPlatformAdmin"
      color="warning"
      variant="soft"
      icon="i-lucide-shield-alert"
      title="Bạn không có quyền quản trị nền tảng."
      description="Chức năng này chỉ dành cho quản trị nền tảng."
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
          v-if="panel.kind === 'create-center'"
          class="space-y-4"
          @submit="submitCreateCenter"
        >
          <h2 class="font-semibold">Tạo trung tâm</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Quản trị đầu tiên của trung tâm tự đặt mật khẩu bằng mã kích hoạt hiển thị một lần sau
            khi tạo.
          </p>
          <UAlert
            v-if="!plansLoading && activePlans.length === 0"
            color="warning"
            variant="soft"
            icon="i-lucide-triangle-alert"
            title="Chưa có gói dịch vụ đang bán. Tạo hoặc mở bán một gói trước khi tạo trung tâm."
          />
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Tên trung tâm" :error="createCenterForm.errors.value.name" required>
              <UInput v-model="centerName" v-bind="centerNameAttrs" class="w-full" />
            </UFormField>
            <UFormField
              label="Slug (mã trên đường dẫn đăng nhập)"
              :error="createCenterForm.errors.value.slug"
              required
            >
              <UInput
                v-model="centerSlug"
                v-bind="centerSlugAttrs"
                placeholder="anh-duong"
                autocomplete="off"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Gói dịch vụ"
              :error="createCenterForm.errors.value.servicePlanId"
              required
            >
              <USelect v-model="centerPlanId" :items="planSelectItems()" class="w-full" />
            </UFormField>
            <UFormField label="Trạng thái ban đầu" required>
              <USelect
                v-model="centerStatus"
                :items="[
                  { label: 'Dùng thử', value: 'trial' },
                  { label: 'Đang hoạt động', value: 'active' },
                ]"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Họ tên quản trị đầu tiên"
              :error="createCenterForm.errors.value.adminFullName"
              required
            >
              <UInput v-model="centerAdminName" v-bind="centerAdminNameAttrs" class="w-full" />
            </UFormField>
            <UFormField
              label="Email quản trị đầu tiên"
              :error="createCenterForm.errors.value.adminEmail"
              required
            >
              <UInput
                v-model="centerAdminEmail"
                v-bind="centerAdminEmailAttrs"
                type="email"
                autocomplete="off"
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton
              type="submit"
              :loading="createCenterForm.isSubmitting.value"
              :disabled="activePlans.length === 0"
            >
              Tạo trung tâm
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <form v-else-if="panel.kind === 'edit-center'" class="space-y-4" @submit="submitEditCenter">
          <h2 class="font-semibold">Sửa trung tâm {{ panel.center.name }}</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Slug {{ panel.center.slug }} không đổi được vì nằm trên đường dẫn đăng nhập.
          </p>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Tên trung tâm" :error="editCenterForm.errors.value.name" required>
              <UInput v-model="editCenterName" v-bind="editCenterNameAttrs" class="w-full" />
            </UFormField>
            <UFormField
              label="Gói dịch vụ"
              :error="editCenterForm.errors.value.servicePlanId"
              required
            >
              <USelect
                v-model="editCenterPlanId"
                :items="[
                  { label: 'Không gắn gói', value: 'none' },
                  ...planSelectItems(panel.center.servicePlanId),
                ]"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Gia hạn thêm (ngày, để trống nếu không gia hạn)"
              :error="editCenterForm.errors.value.renewDays"
            >
              <UInput
                v-model="editCenterRenewDays"
                v-bind="editCenterRenewDaysAttrs"
                type="number"
                min="1"
                max="3660"
                class="w-full"
              />
            </UFormField>
          </div>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Hạn gói hiện tại: {{ formatDate(panel.center.subscriptionExpiresAt) }}. Gia hạn cộng
            từ hạn hiện tại nếu còn hạn, hoặc từ hôm nay nếu đã hết hạn.
          </p>
          <div class="flex gap-2">
            <UButton type="submit" :loading="editCenterForm.isSubmitting.value">
              Lưu thay đổi
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <div v-else-if="panel.kind === 'toggle-lock'" class="space-y-4">
          <h2 class="font-semibold">
            {{ panel.center.status === 'locked' ? 'Mở khoá' : 'Khoá' }} trung tâm
            {{ panel.center.name }}?
          </h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{
              panel.center.status === 'locked'
                ? 'Tài khoản của trung tâm sẽ đăng nhập lại được bằng mật khẩu hiện tại.'
                : 'Mọi phiên đăng nhập của trung tâm sẽ bị thu hồi ngay và không ai trong trung tâm đăng nhập được nữa cho tới khi mở khoá. Dữ liệu của trung tâm được giữ nguyên.'
            }}
          </p>
          <UFormField v-if="panel.center.status === 'locked'" label="Trạng thái sau khi mở khoá">
            <USelect
              v-model="unlockStatus"
              :items="[
                { label: 'Đang hoạt động', value: 'active' },
                { label: 'Dùng thử', value: 'trial' },
              ]"
              class="w-56"
            />
          </UFormField>
          <div class="flex gap-2">
            <UButton
              :color="panel.center.status === 'locked' ? 'primary' : 'error'"
              :loading="busyId === panel.center.id"
              @click="toggleLock"
            >
              {{ panel.center.status === 'locked' ? 'Mở khoá' : 'Khoá trung tâm' }}
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </div>

        <form v-else-if="panel.kind === 'create-plan'" class="space-y-4" @submit="submitCreatePlan">
          <h2 class="font-semibold">Tạo gói dịch vụ</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Để trống giá nghĩa là “Liên hệ”; để trống giới hạn nghĩa là không giới hạn.
          </p>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Tên gói" :error="createPlanForm.errors.value.name" required>
              <UInput v-model="planName" v-bind="planNameAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Mã gói" :error="createPlanForm.errors.value.code" required>
              <UInput
                v-model="planCode"
                v-bind="planCodeAttrs"
                placeholder="tang-truong"
                autocomplete="off"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Giá tháng (VNĐ)" :error="createPlanForm.errors.value.monthlyPriceVnd">
              <UInput
                v-model="planPrice"
                v-bind="planPriceAttrs"
                type="number"
                min="0"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Giới hạn học viên hoạt động"
              :error="createPlanForm.errors.value.maxActiveStudents"
            >
              <UInput
                v-model="planMaxStudents"
                v-bind="planMaxStudentsAttrs"
                type="number"
                min="1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Giới hạn cơ sở" :error="createPlanForm.errors.value.maxCampuses">
              <UInput
                v-model="planMaxCampuses"
                v-bind="planMaxCampusesAttrs"
                type="number"
                min="1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Dung lượng (GB)" :error="createPlanForm.errors.value.storageLimitGb">
              <UInput
                v-model="planStorage"
                v-bind="planStorageAttrs"
                type="number"
                min="1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Ngày dùng thử" :error="createPlanForm.errors.value.trialDays" required>
              <UInput
                v-model="planTrialDays"
                v-bind="planTrialDaysAttrs"
                type="number"
                min="0"
                max="365"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Thứ tự hiển thị"
              :error="createPlanForm.errors.value.sortOrder"
              required
            >
              <UInput v-model="planSortOrder" v-bind="planSortOrderAttrs" type="number" class="w-full" />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" :loading="createPlanForm.isSubmitting.value">Tạo gói</UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <form v-else-if="panel.kind === 'edit-plan'" class="space-y-4" @submit="submitEditPlan">
          <h2 class="font-semibold">Sửa gói {{ panel.plan.name }}</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Mã gói {{ panel.plan.code }} không đổi được. Để trống giá nghĩa là “Liên hệ”; để trống
            giới hạn nghĩa là không giới hạn. Ngừng bán thay cho xoá để trung tâm đang dùng gói giữ
            nguyên điều khoản.
          </p>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Tên gói" :error="editPlanForm.errors.value.name" required>
              <UInput v-model="editPlanName" v-bind="editPlanNameAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Giá tháng (VNĐ)" :error="editPlanForm.errors.value.monthlyPriceVnd">
              <UInput
                v-model="editPlanPrice"
                v-bind="editPlanPriceAttrs"
                type="number"
                min="0"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Giới hạn học viên hoạt động"
              :error="editPlanForm.errors.value.maxActiveStudents"
            >
              <UInput
                v-model="editPlanMaxStudents"
                v-bind="editPlanMaxStudentsAttrs"
                type="number"
                min="1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Giới hạn cơ sở" :error="editPlanForm.errors.value.maxCampuses">
              <UInput
                v-model="editPlanMaxCampuses"
                v-bind="editPlanMaxCampusesAttrs"
                type="number"
                min="1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Dung lượng (GB)" :error="editPlanForm.errors.value.storageLimitGb">
              <UInput
                v-model="editPlanStorage"
                v-bind="editPlanStorageAttrs"
                type="number"
                min="1"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Ngày dùng thử" :error="editPlanForm.errors.value.trialDays" required>
              <UInput
                v-model="editPlanTrialDays"
                v-bind="editPlanTrialDaysAttrs"
                type="number"
                min="0"
                max="365"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Thứ tự hiển thị"
              :error="editPlanForm.errors.value.sortOrder"
              required
            >
              <UInput
                v-model="editPlanSortOrder"
                v-bind="editPlanSortOrderAttrs"
                type="number"
                class="w-full"
              />
            </UFormField>
          </div>
          <label class="flex items-center gap-2 text-sm">
            <input v-model="editPlanIsActive" type="checkbox" class="size-4" />
            Đang bán (trung tâm mới chọn được gói này)
          </label>
          <div class="flex gap-2">
            <UButton type="submit" :loading="editPlanForm.isSubmitting.value">
              Lưu thay đổi
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <div v-else-if="panel.kind === 'activation-code'" class="space-y-4">
          <h2 class="font-semibold">Mã kích hoạt quản trị của {{ panel.centerName }}</h2>
          <UAlert
            color="warning"
            variant="soft"
            icon="i-lucide-triangle-alert"
            title="Mã chỉ hiển thị một lần. Bàn giao cho quản trị đầu tiên của trung tâm ngay."
            :description="`Trung tâm ${panel.centerSlug} · ${panel.adminName} (${panel.adminEmail}) · Mã hết hạn lúc ${formatDate(panel.expiresAt)}.`"
          />
          <div class="flex flex-wrap items-center gap-2">
            <code class="rounded bg-neutral-100 px-3 py-2 font-mono text-base dark:bg-neutral-800">
              {{ panel.code }}
            </code>
            <UButton icon="i-lucide-copy" variant="soft" @click="copyCode(panel.code)">
              Sao chép
            </UButton>
          </div>
          <UButton color="neutral" variant="ghost" @click="closePanel">Đóng</UButton>
        </div>
      </UCard>

      <div class="flex flex-wrap gap-2" role="tablist" aria-label="Mục quản trị nền tảng">
        <UButton
          :variant="section === 'centers' ? 'solid' : 'soft'"
          color="neutral"
          @click="section = 'centers'"
        >
          Trung tâm
        </UButton>
        <UButton
          :variant="section === 'plans' ? 'solid' : 'soft'"
          color="neutral"
          @click="section = 'plans'"
        >
          Gói dịch vụ
        </UButton>
      </div>

      <template v-if="section === 'centers'">
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo tên hoặc slug" class="min-w-56 flex-1">
            <UInput
              v-model="search"
              icon="i-lucide-search"
              placeholder="Nhập tên hoặc slug…"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="statusFilter"
              :items="[
                { label: 'Tất cả', value: 'all' },
                { label: 'Dùng thử', value: 'trial' },
                { label: 'Đang hoạt động', value: 'active' },
                { label: 'Đã khoá', value: 'locked' },
              ]"
              class="w-44"
            />
          </UFormField>
          <UFormField label="Số dòng">
            <USelect
              v-model="perPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>

        <div v-if="loading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UAlert
          v-else-if="loadError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="loadError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadCenters">Thử lại</UButton>
          </template>
        </UAlert>
        <UCard v-else-if="centers.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-inbox" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Không có trung tâm nào khớp bộ lọc</p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full min-w-[56rem] text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium sm:px-6">Trung tâm</th>
                    <th class="px-4 py-3 font-medium">Trạng thái</th>
                    <th class="px-4 py-3 font-medium">Gói dịch vụ</th>
                    <th class="px-4 py-3 font-medium">Hạn dùng thử / hạn gói</th>
                    <th class="px-4 py-3 font-medium">Học viên hoạt động</th>
                    <th class="px-4 py-3 text-right font-medium sm:px-6">Thao tác</th>
                  </tr>
                </thead>
                <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                  <tr v-for="center in centers" :key="center.id">
                    <td class="px-4 py-3 sm:px-6">
                      <p class="font-medium">{{ center.name }}</p>
                      <p class="text-neutral-500 dark:text-neutral-400">{{ center.slug }}</p>
                    </td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="
                          center.status === 'active'
                            ? 'success'
                            : center.status === 'locked'
                              ? 'error'
                              : 'warning'
                        "
                        variant="subtle"
                      >
                        {{ CENTER_STATUS_LABELS[center.status] ?? center.status }}
                      </UBadge>
                    </td>
                    <td class="px-4 py-3">
                      {{ center.servicePlanName ?? 'Chưa gắn gói' }}
                    </td>
                    <td class="px-4 py-3 whitespace-nowrap">
                      <p v-if="center.trialEndsAt">
                        Dùng thử đến {{ formatDate(center.trialEndsAt) }}
                      </p>
                      <p v-if="center.subscriptionExpiresAt">
                        Hạn gói {{ formatDate(center.subscriptionExpiresAt) }}
                      </p>
                      <span
                        v-if="!center.trialEndsAt && !center.subscriptionExpiresAt"
                        class="text-neutral-500 dark:text-neutral-400"
                      >
                        —
                      </span>
                    </td>
                    <td class="px-4 py-3">
                      {{ new Intl.NumberFormat('vi-VN').format(center.activeStudentCount) }}
                    </td>
                    <td class="px-4 py-3 sm:px-6">
                      <div class="flex flex-wrap justify-end gap-1">
                        <UButton
                          size="sm"
                          color="neutral"
                          variant="ghost"
                          @click="openPanel({ kind: 'edit-center', center })"
                        >
                          Sửa
                        </UButton>
                        <UButton
                          size="sm"
                          :color="center.status === 'locked' ? 'primary' : 'error'"
                          variant="ghost"
                          @click="openPanel({ kind: 'toggle-lock', center })"
                        >
                          {{ center.status === 'locked' ? 'Mở khoá' : 'Khoá' }}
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
              Tổng {{ total }} trung tâm · Trang {{ page }}
            </p>
            <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
          </div>
        </template>
      </template>

      <template v-else>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Tìm theo tên hoặc mã gói" class="min-w-56 flex-1">
            <UInput
              v-model="planSearch"
              icon="i-lucide-search"
              placeholder="Nhập tên hoặc mã gói…"
              class="w-full"
            />
          </UFormField>
        </div>

        <div v-if="plansLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UAlert
          v-else-if="plansError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="plansError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadPlans">Thử lại</UButton>
          </template>
        </UAlert>
        <UCard v-else-if="visiblePlans.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-inbox" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Không có gói dịch vụ nào khớp tìm kiếm</p>
          </div>
        </UCard>
        <UCard v-else :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full min-w-[56rem] text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium sm:px-6">Gói dịch vụ</th>
                  <th class="px-4 py-3 font-medium">Giá</th>
                  <th class="px-4 py-3 font-medium">Giới hạn</th>
                  <th class="px-4 py-3 font-medium">Dùng thử</th>
                  <th class="px-4 py-3 font-medium">Trạng thái bán</th>
                  <th class="px-4 py-3 font-medium">Số trung tâm</th>
                  <th class="px-4 py-3 text-right font-medium sm:px-6">Thao tác</th>
                </tr>
              </thead>
              <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                <tr v-for="plan in visiblePlans" :key="plan.id">
                  <td class="px-4 py-3 sm:px-6">
                    <p class="font-medium">{{ plan.name }}</p>
                    <p class="text-neutral-500 dark:text-neutral-400">{{ plan.code }}</p>
                  </td>
                  <td class="px-4 py-3 whitespace-nowrap">{{ formatPrice(plan) }}</td>
                  <td class="px-4 py-3">
                    <p>Học viên: {{ formatLimit(plan.maxActiveStudents) }}</p>
                    <p>Cơ sở: {{ formatLimit(plan.maxCampuses) }}</p>
                    <p>Dung lượng: {{ formatLimit(plan.storageLimitGb, ' GB') }}</p>
                  </td>
                  <td class="px-4 py-3 whitespace-nowrap">{{ plan.trialDays }} ngày</td>
                  <td class="px-4 py-3">
                    <UBadge :color="plan.isActive ? 'success' : 'neutral'" variant="subtle">
                      {{ plan.isActive ? 'Đang bán' : 'Ngừng bán' }}
                    </UBadge>
                  </td>
                  <td class="px-4 py-3">
                    {{ new Intl.NumberFormat('vi-VN').format(plan.centerCount) }}
                  </td>
                  <td class="px-4 py-3 sm:px-6">
                    <div class="flex flex-wrap justify-end gap-1">
                      <UButton
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        @click="openPanel({ kind: 'edit-plan', plan })"
                      >
                        Sửa
                      </UButton>
                      <UButton
                        size="sm"
                        :color="plan.isActive ? 'error' : 'primary'"
                        variant="ghost"
                        :loading="busyId === plan.id"
                        @click="togglePlanActive(plan)"
                      >
                        {{ plan.isActive ? 'Ngừng bán' : 'Mở bán' }}
                      </UButton>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
      </template>
    </template>
  </div>
</template>
