<script setup lang="ts">
import type {
  BrandDomain,
  BrandProfile,
  BrandingSummary,
  BrandTemplate,
} from '@lms/api-client';

// Multi-center / multi-brand registry
// (feature 50): managers create brand profiles,
// register hostnames and write message
// templates; coordinators read the registry.
// No domain is bought, no DNS record is checked
// and no template is rendered or sent by this
// slice: verification is a staff-confirmed
// registry state. The backend stays the gate
// (permissions, lifecycles, placeholder rules).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const BRAND_STATUS_LABELS: Record<string, string> = {
  draft: 'Bản nháp',
  active: 'Đang hoạt động',
  archived: 'Đã lưu trữ',
};
const DOMAIN_STATUS_LABELS: Record<string, string> = {
  pending_verification: 'Chờ xác minh',
  verified: 'Đã xác minh',
  active: 'Đang hoạt động',
  disabled: 'Đã tắt',
};
const DOMAIN_KIND_LABELS: Record<string, string> = {
  subdomain: 'Tên miền phụ',
  custom_domain: 'Tên miền riêng',
};
const TEMPLATE_KIND_LABELS: Record<string, string> = {
  email: 'Email',
  certificate: 'Chứng chỉ',
  invoice: 'Hoá đơn',
  receipt: 'Biên lai',
};
const TEMPLATE_STATUS_LABELS: Record<string, string> = {
  draft: 'Bản nháp',
  active: 'Đang hoạt động',
  archived: 'Đã lưu trữ',
};

const summary = ref<BrandingSummary | null>(null);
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

const brands = useTable<BrandProfile>();
const domains = useTable<BrandDomain>();
const templates = useTable<BrandTemplate>();

const brandName = ref('');
const brandSlug = ref('');
const brandTagline = ref('');
const brandPrimaryColor = ref('#0f766e');
const brandAccentColor = ref('#f59e0b');
const brandLogoText = ref('');
const brandContactEmail = ref('');

const domainBrandId = ref('');
const domainHostname = ref('');
const domainKind = ref('custom_domain');

const templateBrandId = ref('');
const templateKind = ref('email');
const templateName = ref('');
const templateSubject = ref('');
const templateBody = ref('');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<BrandingSummary>('/api/v1/branding/summary');
  } catch {
    summary.value = null;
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

const loadBrands = () => loadTable(brands, '/api/v1/branding/brands');
const loadDomains = () => loadTable(domains, '/api/v1/branding/domains');
const loadTemplates = () => loadTable(templates, '/api/v1/branding/templates');

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadBrands(),
    loadDomains(),
    loadTemplates(),
  ]);
  const firstBrandId = brands.items.value[0]?.id ?? '';
  if (!domainBrandId.value) domainBrandId.value = firstBrandId;
  if (!templateBrandId.value) templateBrandId.value = firstBrandId;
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

const createBrand = () =>
  run(
    'create-brand',
    async () => {
      await api.post<BrandProfile>('/api/v1/branding/brands', {
        name: brandName.value.trim(),
        slug: brandSlug.value.trim() || undefined,
        tagline: brandTagline.value.trim() || undefined,
        primaryColor: brandPrimaryColor.value.trim() || undefined,
        accentColor: brandAccentColor.value.trim() || undefined,
        logoText: brandLogoText.value.trim() || undefined,
        contactEmail: brandContactEmail.value.trim() || undefined,
      });
      brandName.value = '';
      brandSlug.value = '';
      brandTagline.value = '';
      brandLogoText.value = '';
      brandContactEmail.value = '';
    },
    'Đã tạo thương hiệu (bản nháp). Kích hoạt để đặt mặc định và gắn tên miền.',
  );

const brandAction = (brand: BrandProfile, action: string) =>
  run(
    `${action}-brand-${brand.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<BrandProfile>(`/api/v1/branding/brands/${brand.id}`);
      } else {
        await api.post<BrandProfile>(
          `/api/v1/branding/brands/${brand.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật thương hiệu.',
  );

const createDomain = () =>
  run(
    'create-domain',
    async () => {
      await api.post<BrandDomain>('/api/v1/branding/domains', {
        brandId: domainBrandId.value,
        hostname: domainHostname.value.trim(),
        kind: domainKind.value,
      });
      domainHostname.value = '';
    },
    'Đã đăng ký tên miền. Đăng bản ghi TXT xác minh rồi bấm Đã xác minh.',
  );

const domainAction = (domain: BrandDomain, action: string) =>
  run(
    `${action}-domain-${domain.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<BrandDomain>(`/api/v1/branding/domains/${domain.id}`);
      } else {
        await api.post<BrandDomain>(
          `/api/v1/branding/domains/${domain.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật tên miền.',
  );

const createTemplate = () =>
  run(
    'create-template',
    async () => {
      await api.post<BrandTemplate>('/api/v1/branding/templates', {
        brandId: templateBrandId.value,
        kind: templateKind.value,
        name: templateName.value.trim(),
        subject: templateSubject.value.trim() || undefined,
        body: templateBody.value.trim(),
      });
      templateName.value = '';
      templateSubject.value = '';
      templateBody.value = '';
    },
    'Đã tạo mẫu nội dung (bản nháp).',
  );

const templateAction = (template: BrandTemplate, action: string) =>
  run(
    `${action}-template-${template.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<BrandTemplate>(
          `/api/v1/branding/templates/${template.id}`,
        );
      } else {
        await api.post<BrandTemplate>(
          `/api/v1/branding/templates/${template.id}/${action}`,
          {},
        );
      }
    },
    'Đã cập nhật mẫu nội dung.',
  );

watch([brands.page, brands.perPage, brands.status], loadBrands);
watch([domains.page, domains.perPage, domains.status], loadDomains);
watch([templates.page, templates.perPage, templates.status], loadTemplates);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Đa thương hiệu · Tên miền</h1>
      <p class="text-sm text-muted">
        Một trung tâm vận hành nhiều thương hiệu: mỗi thương hiệu có tên
        hiển thị, màu sắc, logo chữ và liên hệ riêng; đăng ký tên miền để
        hệ thống nhận diện thương hiệu theo địa chỉ truy cập; mẫu email,
        chứng chỉ, hoá đơn và biên lai theo từng thương hiệu. Tên miền
        được đăng ký trong sổ và xác minh thủ công qua bản ghi TXT —
        hệ thống chưa tự kiểm tra DNS hay mua tên miền.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Thương hiệu đang hoạt động / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.brandsActive }} / {{ summary.brandsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.brandsDraft }} · lưu trữ
          {{ summary.brandsArchived }} ·
          {{ summary.hasDefaultBrand ? 'đã có mặc định' : 'chưa có mặc định' }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tên miền đang hoạt động / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.domainsActive }} / {{ summary.domainsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Chờ xác minh {{ summary.domainsPending }} · đã xác minh
          {{ summary.domainsVerified }} · đã tắt
          {{ summary.domainsDisabled }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mẫu nội dung đang hoạt động / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.templatesActive }} / {{ summary.templatesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.templatesDraft }} · lưu trữ
          {{ summary.templatesArchived }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Thương hiệu gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestBrandAt) }}
        </p>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Thương hiệu</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên thương hiệu">
          <UInput v-model="brandName" class="w-56" placeholder="Ví dụ: Ánh Dương Kids" />
        </UFormField>
        <UFormField label="Slug (trống = tự sinh)">
          <UInput v-model="brandSlug" class="w-48" placeholder="Ví dụ: anh-duong-kids" />
        </UFormField>
        <UFormField label="Khẩu hiệu">
          <UInput v-model="brandTagline" class="w-56" placeholder="Ví dụ: Học vui, tiến bộ mỗi ngày" />
        </UFormField>
        <UFormField label="Màu chính">
          <UInput v-model="brandPrimaryColor" class="w-28" placeholder="#0f766e" />
        </UFormField>
        <UFormField label="Màu nhấn">
          <UInput v-model="brandAccentColor" class="w-28" placeholder="#f59e0b" />
        </UFormField>
        <UFormField label="Logo chữ">
          <UInput v-model="brandLogoText" class="w-36" placeholder="Ví dụ: AD Kids" />
        </UFormField>
        <UFormField label="Email liên hệ">
          <UInput v-model="brandContactEmail" class="w-56" placeholder="Ví dụ: hello@example.edu.vn" />
        </UFormField>
        <UButton icon="i-lucide-palette" :loading="busy === 'create-brand'" @click="createBrand">
          Tạo thương hiệu
        </UButton>
      </div>
      <UAlert v-if="brands.error.value" color="error" variant="soft" :title="brands.error.value" :actions="[{ label: 'Thử lại', onClick: loadBrands }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái thương hiệu">
          <USelect v-model="brands.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(BRAND_STATUS_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="brands.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="brands.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!brands.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có thương hiệu nào khớp bộ lọc. Tạo thương hiệu đầu tiên cho trung tâm.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Thương hiệu</th><th class="px-4 py-3">Trạng thái</th><th class="px-4 py-3">Tên miền · Mẫu</th><th class="px-4 py-3 text-right">Thao tác</th></tr>
          </thead>
          <tbody>
            <tr v-for="brand in brands.items.value" :key="brand.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                <span class="mr-2 inline-block h-3 w-3 rounded-full align-middle" :style="{ backgroundColor: brand.primaryColor }" />
                {{ brand.displayName }}
                <span v-if="brand.isDefault" class="ml-2 text-xs font-semibold text-primary">Mặc định</span>
                <span class="block text-xs font-normal text-muted">
                  {{ brand.slug }} · {{ brand.primaryColor }} / {{ brand.accentColor }}
                  <template v-if="brand.tagline"> · {{ brand.tagline }}</template>
                </span>
              </td>
              <td class="px-4 py-3">{{ BRAND_STATUS_LABELS[brand.status] ?? brand.status }}</td>
              <td class="px-4 py-3">
                {{ brand.domainsActive }} / {{ brand.domainsTotal }} tên miền
                <span class="block text-xs text-muted">{{ brand.templatesTotal }} mẫu nội dung</span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton v-if="brand.status === 'draft'" size="sm" variant="soft" icon="i-lucide-play" :loading="busy === `activate-brand-${brand.id}`" @click="brandAction(brand, 'activate')">Kích hoạt</UButton>
                  <UButton v-if="brand.status === 'active' && !brand.isDefault" size="sm" variant="soft" icon="i-lucide-star" :loading="busy === `set-default-brand-${brand.id}`" @click="brandAction(brand, 'set-default')">Đặt mặc định</UButton>
                  <UButton v-if="brand.status === 'active'" size="sm" variant="soft" icon="i-lucide-archive" :loading="busy === `archive-brand-${brand.id}`" @click="brandAction(brand, 'archive')">Lưu trữ</UButton>
                  <UButton v-if="brand.status === 'archived'" size="sm" variant="soft" icon="i-lucide-rotate-ccw" :loading="busy === `restore-brand-${brand.id}`" @click="brandAction(brand, 'restore')">Khôi phục nháp</UButton>
                  <UButton v-if="brand.status !== 'active'" size="sm" color="error" variant="soft" icon="i-lucide-trash-2" :loading="busy === `delete-brand-${brand.id}`" @click="brandAction(brand, 'delete')">Xoá</UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ brands.total.value }} thương hiệu</p>
        <UPagination v-model:page="brands.page.value" :total="brands.total.value" :items-per-page="brands.perPage.value" />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Tên miền thương hiệu</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Thương hiệu">
          <USelect v-model="domainBrandId" :items="brands.items.value.map((brand) => ({ label: `${brand.displayName} · ${brand.slug}`, value: brand.id }))" class="w-64" />
        </UFormField>
        <UFormField label="Tên miền">
          <UInput v-model="domainHostname" class="w-64" placeholder="Ví dụ: hoc.anhduong.edu.vn" />
        </UFormField>
        <UFormField label="Loại">
          <USelect v-model="domainKind" :items="Object.entries(DOMAIN_KIND_LABELS).map(([value, label]) => ({ label, value }))" class="w-44" />
        </UFormField>
        <UButton icon="i-lucide-globe" :loading="busy === 'create-domain'" @click="createDomain">
          Đăng ký tên miền
        </UButton>
      </div>
      <UAlert v-if="domains.error.value" color="error" variant="soft" :title="domains.error.value" :actions="[{ label: 'Thử lại', onClick: loadDomains }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái tên miền">
          <USelect v-model="domains.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(DOMAIN_STATUS_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="domains.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="domains.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!domains.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có tên miền nào khớp bộ lọc. Đăng ký tên miền cho một thương hiệu để bắt đầu.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Tên miền</th><th class="px-4 py-3">Trạng thái</th><th class="px-4 py-3">Bản ghi TXT xác minh</th><th class="px-4 py-3 text-right">Thao tác</th></tr>
          </thead>
          <tbody>
            <tr v-for="domain in domains.items.value" :key="domain.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ domain.hostname }}
                <span v-if="domain.isPrimary" class="ml-2 text-xs font-semibold text-primary">Chính</span>
                <span class="block text-xs font-normal text-muted">
                  {{ DOMAIN_KIND_LABELS[domain.kind] ?? domain.kind }} · {{ domain.brandSlug ?? '—' }}
                  <template v-if="domain.activatedAt"> · Kích hoạt {{ formatDateTime(domain.activatedAt) }}</template>
                </span>
              </td>
              <td class="px-4 py-3">{{ DOMAIN_STATUS_LABELS[domain.status] ?? domain.status }}</td>
              <td class="px-4 py-3 font-mono text-xs">{{ domain.verificationCode }}</td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton v-if="domain.status === 'pending_verification' || domain.status === 'disabled'" size="sm" variant="soft" icon="i-lucide-badge-check" :loading="busy === `verify-domain-${domain.id}`" @click="domainAction(domain, 'verify')">Đã xác minh</UButton>
                  <UButton v-if="domain.status === 'verified'" size="sm" variant="soft" icon="i-lucide-play" :loading="busy === `activate-domain-${domain.id}`" @click="domainAction(domain, 'activate')">Kích hoạt</UButton>
                  <UButton v-if="domain.status === 'active' && !domain.isPrimary" size="sm" variant="soft" icon="i-lucide-star" :loading="busy === `set-primary-domain-${domain.id}`" @click="domainAction(domain, 'set-primary')">Đặt chính</UButton>
                  <UButton v-if="domain.status === 'active'" size="sm" variant="soft" icon="i-lucide-pause" :loading="busy === `disable-domain-${domain.id}`" @click="domainAction(domain, 'disable')">Tắt</UButton>
                  <UButton v-if="domain.status !== 'active'" size="sm" color="error" variant="soft" icon="i-lucide-trash-2" :loading="busy === `delete-domain-${domain.id}`" @click="domainAction(domain, 'delete')">Xoá</UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ domains.total.value }} tên miền</p>
        <UPagination v-model:page="domains.page.value" :total="domains.total.value" :items-per-page="domains.perPage.value" />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Mẫu nội dung theo thương hiệu</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Thương hiệu">
          <USelect v-model="templateBrandId" :items="brands.items.value.map((brand) => ({ label: `${brand.displayName} · ${brand.slug}`, value: brand.id }))" class="w-64" />
        </UFormField>
        <UFormField label="Loại mẫu">
          <USelect v-model="templateKind" :items="Object.entries(TEMPLATE_KIND_LABELS).map(([value, label]) => ({ label, value }))" class="w-40" />
        </UFormField>
        <UFormField label="Tên mẫu">
          <UInput v-model="templateName" class="w-56" placeholder="Ví dụ: Email chào mừng" />
        </UFormField>
        <UFormField label="Tiêu đề (bắt buộc với email)">
          <UInput v-model="templateSubject" class="w-64" placeholder="Ví dụ: Chào mừng đến {{brand_name}}" />
        </UFormField>
        <UFormField label="Nội dung mẫu">
          <UTextarea v-model="templateBody" class="w-80" :rows="3" placeholder="Ví dụ: Xin chào {{student_name}}, chào mừng bạn đến {{brand_name}}." />
        </UFormField>
        <UButton icon="i-lucide-file-text" :loading="busy === 'create-template'" @click="createTemplate">
          Tạo mẫu
        </UButton>
      </div>
      <p class="text-xs text-muted">
        Biến cho phép: brand_name, center_name, student_name, parent_name,
        course_name, class_name, teacher_name, amount_vnd, due_date,
        certificate_code, issue_date, support_email — viết dạng
        <span class="font-mono">&#123;&#123;student_name&#125;&#125;</span>.
      </p>
      <UAlert v-if="templates.error.value" color="error" variant="soft" :title="templates.error.value" :actions="[{ label: 'Thử lại', onClick: loadTemplates }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái mẫu">
          <USelect v-model="templates.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(TEMPLATE_STATUS_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="templates.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="templates.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!templates.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có mẫu nội dung nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Mẫu nội dung</th><th class="px-4 py-3">Trạng thái</th><th class="px-4 py-3">Tiêu đề</th><th class="px-4 py-3 text-right">Thao tác</th></tr>
          </thead>
          <tbody>
            <tr v-for="template in templates.items.value" :key="template.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ template.name }}
                <span v-if="template.isDefault" class="ml-2 text-xs font-semibold text-primary">Mặc định</span>
                <span class="block text-xs font-normal text-muted">
                  {{ TEMPLATE_KIND_LABELS[template.kind] ?? template.kind }} · {{ template.brandSlug ?? '—' }} · {{ formatDateTime(template.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">{{ TEMPLATE_STATUS_LABELS[template.status] ?? template.status }}</td>
              <td class="px-4 py-3">{{ template.subject ?? '—' }}</td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton v-if="template.status === 'draft'" size="sm" variant="soft" icon="i-lucide-play" :loading="busy === `activate-template-${template.id}`" @click="templateAction(template, 'activate')">Kích hoạt</UButton>
                  <UButton v-if="template.status === 'active' && !template.isDefault" size="sm" variant="soft" icon="i-lucide-star" :loading="busy === `set-default-template-${template.id}`" @click="templateAction(template, 'set-default')">Đặt mặc định</UButton>
                  <UButton v-if="template.status === 'active'" size="sm" variant="soft" icon="i-lucide-archive" :loading="busy === `archive-template-${template.id}`" @click="templateAction(template, 'archive')">Lưu trữ</UButton>
                  <UButton v-if="template.status === 'archived'" size="sm" variant="soft" icon="i-lucide-rotate-ccw" :loading="busy === `restore-template-${template.id}`" @click="templateAction(template, 'restore')">Khôi phục nháp</UButton>
                  <UButton v-if="template.status !== 'active'" size="sm" color="error" variant="soft" icon="i-lucide-trash-2" :loading="busy === `delete-template-${template.id}`" @click="templateAction(template, 'delete')">Xoá</UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ templates.total.value }} mẫu</p>
        <UPagination v-model:page="templates.page.value" :total="templates.total.value" :items-per-page="templates.perPage.value" />
      </div>
    </section>
  </div>
</template>
