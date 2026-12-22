<script setup lang="ts">
import type {
  FranchiseChecklistItem,
  FranchisePartner,
  FranchiseSummary,
  FranchiseWhiteLabelPackage,
} from '@lms/api-client';

// Franchise partner and white-label
// registry (feature 79): per-center
// franchise partners, their planned
// white-label brand packages and the
// operational readiness checklist. This page
// records no fee or contract term, resolves
// no domain (the domain is an unverified
// reference string) and creates no tenant;
// live multi-brand profiles and hostnames
// stay on the branding page. The backend
// stays the gate (permissions, lifecycles,
// activation rules).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const PARTNER_STATUS_LABELS: Record<string, string> = {
  prospect: 'Tiềm năng',
  negotiating: 'Đang đàm phán',
  active: 'Đang hoạt động',
  suspended: 'Tạm ngưng',
  terminated: 'Đã chấm dứt',
};
const PACKAGE_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  active: 'Đang hoạt động',
};
const KIND_LABELS: Record<string, string> = {
  facility: 'Mặt bằng/cơ sở',
  training: 'Đào tạo',
  branding: 'Thương hiệu',
  technical: 'Kỹ thuật',
  operations: 'Vận hành',
  other: 'Khác',
};
const CHECKLIST_STATUS_LABELS: Record<string, string> = {
  pending: 'Chưa làm',
  in_progress: 'Đang làm',
  done: 'Đã xong',
  blocked: 'Bị chặn',
  waived: 'Được miễn',
};
// Next states the backend lifecycle allows;
// the backend still rejects anything else.
const PARTNER_NEXT: Record<string, string[]> = {
  prospect: ['negotiating', 'terminated'],
  negotiating: ['prospect', 'active', 'terminated'],
  active: ['suspended', 'terminated'],
  suspended: ['active', 'terminated'],
  terminated: [],
};
const CHECKLIST_NEXT: Record<string, string[]> = {
  pending: ['in_progress', 'done', 'blocked', 'waived'],
  in_progress: ['pending', 'done', 'blocked', 'waived'],
  blocked: ['pending', 'in_progress', 'waived'],
  done: ['pending'],
  waived: ['pending'],
};

const summary = ref<FranchiseSummary | null>(null);
const busy = ref<string | null>(null);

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

const partners = useTable<FranchisePartner>();
const packages = useTable<FranchiseWhiteLabelPackage>();
const checklist = useTable<FranchiseChecklistItem>();

const partnerCode = ref('');
const partnerOrganizationName = ref('');
const partnerRegionLabel = ref('');
const partnerDescription = ref('');
const editingPartnerId = ref<string | null>(null);

const packagePartnerId = ref('');
const packageCode = ref('');
const packageDisplayName = ref('');
const packageTagline = ref('');
const packagePrimaryColor = ref('#0f766e');
const packageAccentColor = ref('#f59e0b');
const packageLogoReference = ref('');
const packageDomainReference = ref('');
const editingPackageId = ref<string | null>(null);

const itemPartnerId = ref('');
const itemPackageId = ref('');
const itemKind = ref('operations');
const itemTitle = ref('');
const itemDescription = ref('');
const itemRequired = ref(true);
const itemDueDate = ref('');
const itemSortOrder = ref('100');
const editingItemId = ref<string | null>(null);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function partnerOptions() {
  return partners.items.value.map((partner) => ({
    label: `${partner.organizationName} (${PARTNER_STATUS_LABELS[partner.status] ?? partner.status})`,
    value: partner.id,
  }));
}

function packageOptions() {
  return [
    { label: 'Không gắn gói cụ thể', value: '' },
    ...packages.items.value
      .filter((pkg) => !itemPartnerId.value || pkg.partnerId === itemPartnerId.value)
      .map((pkg) => ({
        label: `${pkg.displayName} (${PACKAGE_STATUS_LABELS[pkg.status] ?? pkg.status})`,
        value: pkg.id,
      })),
  ];
}

async function loadSummary() {
  try {
    summary.value = await api.get<FranchiseSummary>('/api/v1/franchise/summary');
  } catch {
    summary.value = null;
  }
}

async function loadTable<T>(
  table: ReturnType<typeof useTable<T>>,
  path: string,
  extra?: Record<string, string>,
) {
  table.loading.value = true;
  table.error.value = null;
  const params = new URLSearchParams({
    page: String(table.page.value),
    perPage: String(table.perPage.value),
    ...extra,
  });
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

const loadPartners = () =>
  loadTable(
    partners,
    '/api/v1/franchise/partners',
    partners.status.value === 'all' ? undefined : { status: partners.status.value },
  );

const loadPackages = () =>
  loadTable(
    packages,
    '/api/v1/franchise/white-label-packages',
    packages.status.value === 'all' ? undefined : { status: packages.status.value },
  );

const loadChecklist = () =>
  loadTable(
    checklist,
    '/api/v1/franchise/checklist-items',
    checklist.status.value === 'all' ? undefined : { status: checklist.status.value },
  );

async function reloadAll() {
  await Promise.all([loadSummary(), loadPartners(), loadPackages(), loadChecklist()]);
  if (!packagePartnerId.value && partners.items.value.length) {
    packagePartnerId.value = partners.items.value[0]?.id ?? '';
  }
  if (!itemPartnerId.value && partners.items.value.length) {
    itemPartnerId.value = partners.items.value[0]?.id ?? '';
  }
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

function resetPartnerForm() {
  editingPartnerId.value = null;
  partnerCode.value = '';
  partnerOrganizationName.value = '';
  partnerRegionLabel.value = '';
  partnerDescription.value = '';
}

function editPartner(partner: FranchisePartner) {
  editingPartnerId.value = partner.id;
  partnerCode.value = partner.code;
  partnerOrganizationName.value = partner.organizationName;
  partnerRegionLabel.value = partner.regionLabel ?? '';
  partnerDescription.value = partner.description ?? '';
}

const savePartner = () =>
  run(
    'save-partner',
    async () => {
      const body = {
        code: partnerCode.value.trim(),
        organizationName: partnerOrganizationName.value.trim(),
        regionLabel: partnerRegionLabel.value.trim() || undefined,
        description: partnerDescription.value.trim() || undefined,
      };
      if (editingPartnerId.value) {
        await api.put<FranchisePartner>(
          `/api/v1/franchise/partners/${editingPartnerId.value}`,
          body,
        );
      } else {
        const created = await api.post<FranchisePartner>('/api/v1/franchise/partners', body);
        packagePartnerId.value = created.id;
        itemPartnerId.value = created.id;
      }
      resetPartnerForm();
    },
    'Đã lưu đối tác nhượng quyền.',
  );

const transitionPartner = (partner: FranchisePartner, toStatus: string) =>
  run(
    `transition-partner-${partner.id}-${toStatus}`,
    async () => {
      await api.post<FranchisePartner>(`/api/v1/franchise/partners/${partner.id}/transition`, {
        toStatus,
      });
    },
    'Đã chuyển trạng thái đối tác.',
  );

const deletePartner = (partner: FranchisePartner) =>
  run(
    `delete-partner-${partner.id}`,
    async () => {
      await api.delete<FranchisePartner>(`/api/v1/franchise/partners/${partner.id}`);
    },
    'Đã xoá đối tác nhượng quyền.',
  );

function resetPackageForm() {
  editingPackageId.value = null;
  packageCode.value = '';
  packageDisplayName.value = '';
  packageTagline.value = '';
  packagePrimaryColor.value = '#0f766e';
  packageAccentColor.value = '#f59e0b';
  packageLogoReference.value = '';
  packageDomainReference.value = '';
}

function editPackage(pkg: FranchiseWhiteLabelPackage) {
  editingPackageId.value = pkg.id;
  packagePartnerId.value = pkg.partnerId;
  packageCode.value = pkg.code;
  packageDisplayName.value = pkg.displayName;
  packageTagline.value = pkg.tagline ?? '';
  packagePrimaryColor.value = pkg.primaryColor;
  packageAccentColor.value = pkg.accentColor;
  packageLogoReference.value = pkg.logoReference ?? '';
  packageDomainReference.value = pkg.domainReference ?? '';
}

const savePackage = () =>
  run(
    'save-package',
    async () => {
      const body = {
        partnerId: packagePartnerId.value,
        code: packageCode.value.trim(),
        displayName: packageDisplayName.value.trim(),
        tagline: packageTagline.value.trim() || undefined,
        primaryColor: packagePrimaryColor.value.trim() || undefined,
        accentColor: packageAccentColor.value.trim() || undefined,
        logoReference: packageLogoReference.value.trim() || undefined,
        domainReference: packageDomainReference.value.trim() || undefined,
      };
      if (editingPackageId.value) {
        await api.put<FranchiseWhiteLabelPackage>(
          `/api/v1/franchise/white-label-packages/${editingPackageId.value}`,
          body,
        );
      } else {
        await api.post<FranchiseWhiteLabelPackage>('/api/v1/franchise/white-label-packages', body);
      }
      resetPackageForm();
    },
    'Đã lưu gói thương hiệu white-label.',
  );

const packageAction = (pkg: FranchiseWhiteLabelPackage, action: string) =>
  run(
    `${action}-package-${pkg.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<FranchiseWhiteLabelPackage>(
          `/api/v1/franchise/white-label-packages/${pkg.id}`,
        );
      } else {
        await api.post<FranchiseWhiteLabelPackage>(
          `/api/v1/franchise/white-label-packages/${pkg.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật gói thương hiệu.',
  );

function resetItemForm() {
  editingItemId.value = null;
  itemPackageId.value = '';
  itemKind.value = 'operations';
  itemTitle.value = '';
  itemDescription.value = '';
  itemRequired.value = true;
  itemDueDate.value = '';
  itemSortOrder.value = '100';
}

function editItem(item: FranchiseChecklistItem) {
  editingItemId.value = item.id;
  itemPartnerId.value = item.partnerId;
  itemPackageId.value = item.packageId ?? '';
  itemKind.value = item.kind;
  itemTitle.value = item.title;
  itemDescription.value = item.description ?? '';
  itemRequired.value = item.isRequired;
  itemDueDate.value = item.dueDate ?? '';
  itemSortOrder.value = String(item.sortOrder);
}

const saveItem = () =>
  run(
    'save-item',
    async () => {
      const body = {
        partnerId: itemPartnerId.value,
        packageId: itemPackageId.value || undefined,
        kind: itemKind.value,
        title: itemTitle.value.trim(),
        description: itemDescription.value.trim() || undefined,
        isRequired: itemRequired.value,
        dueDate: itemDueDate.value.trim() || undefined,
        sortOrder: Number(itemSortOrder.value) || 100,
      };
      if (editingItemId.value) {
        await api.put<FranchiseChecklistItem>(
          `/api/v1/franchise/checklist-items/${editingItemId.value}`,
          body,
        );
      } else {
        await api.post<FranchiseChecklistItem>('/api/v1/franchise/checklist-items', body);
      }
      resetItemForm();
    },
    'Đã lưu mốc checklist vận hành.',
  );

const transitionItem = (item: FranchiseChecklistItem, toStatus: string) =>
  run(
    `transition-item-${item.id}-${toStatus}`,
    async () => {
      await api.post<FranchiseChecklistItem>(
        `/api/v1/franchise/checklist-items/${item.id}/transition`,
        { toStatus },
      );
    },
    'Đã chuyển trạng thái mốc checklist.',
  );

const deleteItem = (item: FranchiseChecklistItem) =>
  run(
    `delete-item-${item.id}`,
    async () => {
      await api.delete<FranchiseChecklistItem>(`/api/v1/franchise/checklist-items/${item.id}`);
    },
    'Đã xoá mốc checklist.',
  );

watch([partners.page, partners.perPage, partners.status], loadPartners);
watch([packages.page, packages.perPage, packages.status], loadPackages);
watch([checklist.page, checklist.perPage, checklist.status], loadChecklist);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Nhượng quyền &amp; white-label</h1>
      <p class="text-sm text-muted">
        Sổ đối tác nhượng quyền theo trung tâm: vòng đời tiềm năng → đang đàm
        phán → đang hoạt động → tạm ngưng/chấm dứt, gói thương hiệu
        white-label (tên hiển thị, màu, tham chiếu logo, tên miền dạng chuỗi
        tham chiếu chưa kiểm chứng DNS/chứng chỉ) và checklist mốc vận hành.
        Trang này không ghi phí nhượng quyền, không soạn hợp đồng, không tạo
        trung tâm/tenant thật; hồ sơ pháp lý vẫn ở trang Ký số &amp; hồ sơ
        pháp lý, thương hiệu đang chạy thật vẫn ở trang Thương hiệu đa trung
        tâm. Đối tác chỉ hoạt động khi có một gói đang hoạt động và mọi mốc
        bắt buộc đã xong hoặc được miễn.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đối tác đang hoạt động / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.partnersActive }} / {{ summary.partnersTotal }}
        </p>
        <span class="block text-xs text-muted">
          Tiềm năng {{ summary.partnersProspect }} · đàm phán
          {{ summary.partnersNegotiating }} · tạm ngưng
          {{ summary.partnersSuspended }} · chấm dứt
          {{ summary.partnersTerminated }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Gói white-label đang hoạt động</p>
        <p class="text-2xl font-bold">
          {{ summary.packagesActive }} / {{ summary.packagesTotal }}
        </p>
        <span class="block text-xs text-muted">Nháp {{ summary.packagesDraft }} gói</span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mốc checklist đã xong</p>
        <p class="text-2xl font-bold">
          {{ summary.checklistDone }} / {{ summary.checklistTotal }}
        </p>
        <span class="block text-xs text-muted">
          Chưa làm {{ summary.checklistPending }} · đang làm
          {{ summary.checklistInProgress }} · được miễn
          {{ summary.checklistWaived }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mốc bắt buộc còn mở</p>
        <p class="text-2xl font-bold">{{ summary.checklistRequiredOpen }}</p>
        <span class="block text-xs text-muted">
          Bị chặn {{ summary.checklistBlocked }} · quá hạn còn mở
          {{ summary.checklistOverdueOpen }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Đối tác nhượng quyền</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã đối tác">
          <UInput v-model="partnerCode" class="w-44" placeholder="Ví dụ: doi-tac-hn" />
        </UFormField>
        <UFormField label="Tên tổ chức">
          <UInput
            v-model="partnerOrganizationName"
            class="w-64"
            placeholder="Ví dụ: Công ty Đối tác Hà Nội"
          />
        </UFormField>
        <UFormField label="Khu vực">
          <UInput v-model="partnerRegionLabel" class="w-44" placeholder="Ví dụ: Hà Nội" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="partnerDescription"
            class="w-56"
            placeholder="Mô tả ngắn (tuỳ chọn, không ghi phí/hợp đồng)"
          />
        </UFormField>
        <UButton icon="i-lucide-store" :loading="busy === 'save-partner'" @click="savePartner">
          {{ editingPartnerId ? 'Lưu đối tác' : 'Thêm đối tác' }}
        </UButton>
        <UButton v-if="editingPartnerId" variant="soft" color="neutral" @click="resetPartnerForm">
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="partners.error.value"
        color="error"
        variant="soft"
        :title="partners.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPartners }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái đối tác">
          <USelect
            v-model="partners.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(PARTNER_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <USelect
          v-model="partners.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="partners.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!partners.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có đối tác nhượng quyền nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Đối tác</th>
              <th class="px-4 py-3">Gói · Checklist</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="partner in partners.items.value" :key="partner.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ partner.organizationName }}
                <span class="block text-xs font-normal text-muted">
                  {{ partner.code }}
                  <template v-if="partner.regionLabel"> · {{ partner.regionLabel }}</template>
                  <template v-if="partner.createdByName">
                    · tạo bởi {{ partner.createdByName }}
                  </template>
                </span>
                <span v-if="partner.description" class="block text-xs font-normal text-muted">
                  {{ partner.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                Gói hoạt động {{ partner.packagesActive }}/{{ partner.packagesTotal }}
                <span class="block text-xs text-muted">
                  Mốc bắt buộc xong {{ partner.checklistRequiredDone }}/{{
                    partner.checklistRequiredTotal
                  }}
                  · tổng {{ partner.checklistTotal }} mốc · bị chặn
                  {{ partner.checklistBlocked }} · quá hạn
                  {{ partner.checklistOverdueOpen }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ PARTNER_STATUS_LABELS[partner.status] ?? partner.status }}
                <span v-if="partner.statusChangedAt" class="block text-xs text-muted">
                  từ {{ formatDateTime(partner.statusChangedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <template v-if="canManage">
                    <UButton
                      v-if="partner.status !== 'terminated'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editPartner(partner)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-for="next in PARTNER_NEXT[partner.status] ?? []"
                      :key="next"
                      size="xs"
                      variant="soft"
                      :color="next === 'terminated' ? 'warning' : 'primary'"
                      :loading="busy === `transition-partner-${partner.id}-${next}`"
                      @click="transitionPartner(partner, next)"
                    >
                      {{ PARTNER_STATUS_LABELS[next] ?? next }}
                    </UButton>
                    <UButton
                      v-if="partner.status === 'prospect' || partner.status === 'terminated'"
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-partner-${partner.id}`"
                      @click="deletePartner(partner)"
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
        v-if="partners.total.value > partners.perPage.value"
        v-model:page="partners.page.value"
        :total="partners.total.value"
        :items-per-page="partners.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Gói thương hiệu white-label</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Đối tác">
          <USelect v-model="packagePartnerId" :items="partnerOptions()" class="w-72" />
        </UFormField>
        <UFormField label="Mã gói">
          <UInput v-model="packageCode" class="w-44" placeholder="Ví dụ: goi-chinh" />
        </UFormField>
        <UFormField label="Tên hiển thị">
          <UInput v-model="packageDisplayName" class="w-56" placeholder="Ví dụ: Học Viện Đối Tác" />
        </UFormField>
        <UFormField label="Khẩu hiệu">
          <UInput v-model="packageTagline" class="w-52" placeholder="Tuỳ chọn" />
        </UFormField>
        <UFormField label="Màu chính">
          <UInput v-model="packagePrimaryColor" class="w-28" placeholder="#0f766e" />
        </UFormField>
        <UFormField label="Màu nhấn">
          <UInput v-model="packageAccentColor" class="w-28" placeholder="#f59e0b" />
        </UFormField>
        <UFormField label="Tham chiếu logo">
          <UInput
            v-model="packageLogoReference"
            class="w-56"
            placeholder="URL/tên tệp tham chiếu, không tải tệp lên"
          />
        </UFormField>
        <UFormField label="Tên miền tham chiếu (chưa kiểm chứng)">
          <UInput
            v-model="packageDomainReference"
            class="w-64"
            placeholder="Ví dụ: hoc.doi-tac.example.com"
          />
        </UFormField>
        <UButton icon="i-lucide-palette" :loading="busy === 'save-package'" @click="savePackage">
          {{ editingPackageId ? 'Lưu gói' : 'Thêm gói' }}
        </UButton>
        <UButton v-if="editingPackageId" variant="soft" color="neutral" @click="resetPackageForm">
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="packages.error.value"
        color="error"
        variant="soft"
        :title="packages.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadPackages }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái gói">
          <USelect
            v-model="packages.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(PACKAGE_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <USelect
          v-model="packages.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="packages.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!packages.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có gói white-label nào khớp bộ lọc. Thêm đối tác rồi tạo gói cho đối tác đó.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Gói thương hiệu</th>
              <th class="px-4 py-3">Đối tác · Tên miền tham chiếu</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="pkg in packages.items.value" :key="pkg.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                <span
                  class="mr-2 inline-block h-3 w-3 rounded-full align-middle"
                  :style="{ backgroundColor: pkg.primaryColor }"
                />
                {{ pkg.displayName }}
                <span class="block text-xs font-normal text-muted">
                  {{ pkg.code }} · màu {{ pkg.primaryColor }} / {{ pkg.accentColor }}
                  <template v-if="pkg.tagline"> · {{ pkg.tagline }}</template>
                </span>
                <span class="block text-xs font-normal text-muted">
                  Logo: {{ pkg.logoReference ?? 'chưa khai' }} · checklist xong
                  {{ pkg.checklistDone }}/{{ pkg.checklistTotal }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ pkg.partnerOrganizationName ?? pkg.partnerCode ?? '—' }}
                <span class="block text-xs text-muted">
                  đối tác
                  {{
                    PARTNER_STATUS_LABELS[pkg.partnerStatus ?? ''] ?? pkg.partnerStatus ?? '—'
                  }}
                </span>
                <span class="block text-xs text-muted">
                  Tên miền tham chiếu: {{ pkg.domainReference ?? 'chưa khai' }} (chưa kiểm chứng
                  DNS)
                </span>
              </td>
              <td class="px-4 py-3">
                {{ PACKAGE_STATUS_LABELS[pkg.status] ?? pkg.status }}
                <span v-if="pkg.activatedAt" class="block text-xs text-muted">
                  từ {{ formatDateTime(pkg.activatedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <template v-if="canManage">
                    <UButton size="xs" variant="soft" color="neutral" @click="editPackage(pkg)">
                      Sửa
                    </UButton>
                    <UButton
                      v-if="pkg.status !== 'active'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `activate-package-${pkg.id}`"
                      @click="packageAction(pkg, 'activate')"
                    >
                      Kích hoạt
                    </UButton>
                    <UButton
                      v-if="pkg.status === 'active'"
                      size="xs"
                      variant="soft"
                      color="warning"
                      :loading="busy === `deactivate-package-${pkg.id}`"
                      @click="packageAction(pkg, 'deactivate')"
                    >
                      Về nháp
                    </UButton>
                    <UButton
                      v-if="pkg.status !== 'active'"
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-package-${pkg.id}`"
                      @click="packageAction(pkg, 'delete')"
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
        v-if="packages.total.value > packages.perPage.value"
        v-model:page="packages.page.value"
        :total="packages.total.value"
        :items-per-page="packages.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Checklist mốc vận hành</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Đối tác">
          <USelect v-model="itemPartnerId" :items="partnerOptions()" class="w-72" />
        </UFormField>
        <UFormField label="Gói (tuỳ chọn)">
          <USelect v-model="itemPackageId" :items="packageOptions()" class="w-64" />
        </UFormField>
        <UFormField label="Loại mốc">
          <USelect
            v-model="itemKind"
            :items="
              Object.entries(KIND_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-44"
          />
        </UFormField>
        <UFormField label="Tên mốc">
          <UInput v-model="itemTitle" class="w-64" placeholder="Ví dụ: Đào tạo vận hành" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput v-model="itemDescription" class="w-52" placeholder="Tuỳ chọn" />
        </UFormField>
        <UFormField label="Bắt buộc">
          <USwitch v-model="itemRequired" />
        </UFormField>
        <UFormField label="Hạn">
          <UInput v-model="itemDueDate" type="date" class="w-44" />
        </UFormField>
        <UFormField label="Thứ tự">
          <UInput v-model="itemSortOrder" type="number" class="w-28" />
        </UFormField>
        <UButton icon="i-lucide-list-checks" :loading="busy === 'save-item'" @click="saveItem">
          {{ editingItemId ? 'Lưu mốc' : 'Thêm mốc' }}
        </UButton>
        <UButton v-if="editingItemId" variant="soft" color="neutral" @click="resetItemForm">
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="checklist.error.value"
        color="error"
        variant="soft"
        :title="checklist.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadChecklist }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái mốc">
          <USelect
            v-model="checklist.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(CHECKLIST_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <USelect
          v-model="checklist.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="checklist.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!checklist.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có mốc checklist nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Mốc vận hành</th>
              <th class="px-4 py-3">Đối tác · Gói · Hạn</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in checklist.items.value" :key="item.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ item.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[item.kind] ?? item.kind }} ·
                  {{ item.isRequired ? 'bắt buộc' : 'tuỳ chọn' }} · thứ tự
                  {{ item.sortOrder }}
                </span>
                <span v-if="item.description" class="block text-xs font-normal text-muted">
                  {{ item.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ item.partnerOrganizationName ?? item.partnerCode ?? '—' }}
                <span class="block text-xs text-muted">
                  <template v-if="item.packageDisplayName">
                    gói {{ item.packageDisplayName }} ·
                  </template>
                  hạn {{ item.dueDate ?? 'chưa đặt' }}
                  <template v-if="item.isOverdue"> · đã quá hạn</template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ CHECKLIST_STATUS_LABELS[item.status] ?? item.status }}
                <span v-if="item.completedAt" class="block text-xs text-muted">
                  xong lúc {{ formatDateTime(item.completedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <template v-if="canManage">
                    <UButton size="xs" variant="soft" color="neutral" @click="editItem(item)">
                      Sửa
                    </UButton>
                    <UButton
                      v-for="next in CHECKLIST_NEXT[item.status] ?? []"
                      :key="next"
                      size="xs"
                      variant="soft"
                      :loading="busy === `transition-item-${item.id}-${next}`"
                      @click="transitionItem(item, next)"
                    >
                      {{ CHECKLIST_STATUS_LABELS[next] ?? next }}
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-item-${item.id}`"
                      @click="deleteItem(item)"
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
        v-if="checklist.total.value > checklist.perPage.value"
        v-model:page="checklist.page.value"
        :total="checklist.total.value"
        :items-per-page="checklist.perPage.value"
      />
    </section>
  </div>
</template>
