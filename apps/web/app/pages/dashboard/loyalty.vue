<script setup lang="ts">
import type {
  LoyaltySettings,
  LoyaltySummary,
  PointAccount,
  PointEntry,
  PointRedemption,
  Referral,
  ReferralCode,
} from '@lms/api-client';

// Referral and loyalty points (feature 68):
// managers configure the center program, issue
// referral codes, record and move referrals,
// adjust points and decide redemptions;
// coordinators read the registry. Points are
// never applied to a real invoice by this slice:
// an approved redemption records its VND value
// and applying it only stamps the registry row.
// The backend stays the gate (permissions,
// anti-fraud guards, lifecycles, balances).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const CODE_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  paused: 'Đang tạm dừng',
  revoked: 'Đã thu hồi',
};
const REFERRAL_STATUS_LABELS: Record<string, string> = {
  pending: 'Đang chờ',
  qualified: 'Đã đủ điều kiện',
  rewarded: 'Đã thưởng điểm',
  rejected: 'Đã từ chối',
  cancelled: 'Đã huỷ',
};
const ENTRY_TYPE_LABELS: Record<string, string> = {
  earn: 'Cộng điểm',
  redeem: 'Đổi điểm',
  adjust: 'Điều chỉnh',
  expire: 'Hết hạn',
};
const REDEMPTION_STATUS_LABELS: Record<string, string> = {
  requested: 'Đang chờ duyệt',
  approved: 'Đã duyệt',
  applied: 'Đã áp dụng',
  rejected: 'Đã từ chối',
  cancelled: 'Đã huỷ',
};

const summary = ref<LoyaltySummary | null>(null);
const settings = ref<LoyaltySettings | null>(null);
const busy = ref<string | null>(null);

const settingsForm = reactive({
  enabled: true,
  referrerPoints: 100,
  refereePoints: 50,
  pointValueVnd: 1000,
  minRedeemPoints: 100,
  maxRedeemPoints: 10000,
  pointsExpiryDays: 365 as number | undefined,
  monthlyReferralCap: 20,
});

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

const codes = useTable<ReferralCode>();
const referrals = useTable<Referral>();
const accounts = useTable<PointAccount>();
const entries = useTable<PointEntry>();
const redemptions = useTable<PointRedemption>();

const codeOwnerName = ref('');
const codeOwnerCode = ref('');
const codeValue = ref('');
const codeMaxUses = ref<number | undefined>(undefined);

const referralCodeId = ref('');
const refereeName = ref('');
const refereeCode = ref('');

const adjustMemberName = ref('');
const adjustMemberCode = ref('');
const adjustPoints = ref<number | undefined>(undefined);
const adjustReason = ref('');

const redeemMemberName = ref('');
const redeemMemberCode = ref('');
const redeemPoints = ref<number | undefined>(undefined);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function formatVnd(value: number): string {
  return `${value.toLocaleString('vi-VN')} ₫`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<LoyaltySummary>('/api/v1/loyalty/summary');
  } catch {
    summary.value = null;
  }
}

async function loadSettings() {
  try {
    settings.value = await api.get<LoyaltySettings>('/api/v1/loyalty/settings');
    Object.assign(settingsForm, {
      enabled: settings.value.enabled,
      referrerPoints: settings.value.referrerPoints,
      refereePoints: settings.value.refereePoints,
      pointValueVnd: settings.value.pointValueVnd,
      minRedeemPoints: settings.value.minRedeemPoints,
      maxRedeemPoints: settings.value.maxRedeemPoints,
      pointsExpiryDays: settings.value.pointsExpiryDays ?? undefined,
      monthlyReferralCap: settings.value.monthlyReferralCap,
    });
  } catch {
    settings.value = null;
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

const loadCodes = () => loadTable(codes, '/api/v1/loyalty/referral-codes');
const loadReferrals = () => loadTable(referrals, '/api/v1/loyalty/referrals');
const loadAccounts = () => loadTable(accounts, '/api/v1/loyalty/accounts');
const loadEntries = () =>
  loadTable(entries, '/api/v1/loyalty/point-entries', {
    ...(entries.status.value !== 'all'
      ? { entryType: entries.status.value }
      : {}),
  });
const loadRedemptions = () =>
  loadTable(redemptions, '/api/v1/loyalty/redemptions');

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadSettings(),
    loadCodes(),
    loadReferrals(),
    loadAccounts(),
    loadEntries(),
    loadRedemptions(),
  ]);
  if (!referralCodeId.value && codes.items.value.length) {
    referralCodeId.value = codes.items.value[0]?.id ?? '';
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

const saveSettings = () =>
  run(
    'save-settings',
    async () => {
      await api.put<LoyaltySettings>('/api/v1/loyalty/settings', {
        ...settingsForm,
        pointsExpiryDays: settingsForm.pointsExpiryDays ?? null,
      });
    },
    'Đã lưu cài đặt chương trình giới thiệu/điểm thưởng.',
  );

const createCode = () =>
  run(
    'create-code',
    async () => {
      await api.post<ReferralCode>('/api/v1/loyalty/referral-codes', {
        ownerName: codeOwnerName.value.trim(),
        ownerCode: codeOwnerCode.value.trim() || undefined,
        code: codeValue.value.trim() || undefined,
        maxUses: codeMaxUses.value || undefined,
      });
      codeOwnerName.value = '';
      codeOwnerCode.value = '';
      codeValue.value = '';
      codeMaxUses.value = undefined;
    },
    'Đã cấp mã giới thiệu.',
  );

const codeAction = (code: ReferralCode, action: string) =>
  run(
    `${action}-code-${code.id}`,
    async () => {
      await api.post<ReferralCode>(
        `/api/v1/loyalty/referral-codes/${code.id}/${action}`,
        {},
      );
    },
    'Đã cập nhật mã giới thiệu.',
  );

const createReferral = () =>
  run(
    'create-referral',
    async () => {
      await api.post<Referral>('/api/v1/loyalty/referrals', {
        codeId: referralCodeId.value,
        refereeName: refereeName.value.trim(),
        refereeCode: refereeCode.value.trim() || undefined,
      });
      refereeName.value = '';
      refereeCode.value = '';
    },
    'Đã ghi nhận lượt giới thiệu.',
  );

const referralAction = (referral: Referral, action: string) =>
  run(
    `${action}-referral-${referral.id}`,
    async () => {
      await api.post<Referral>(
        `/api/v1/loyalty/referrals/${referral.id}/${action}`,
        {},
      );
    },
    action === 'reward'
      ? 'Đã thưởng điểm cho cả hai thành viên.'
      : 'Đã cập nhật lượt giới thiệu.',
  );

const submitAdjustment = () =>
  run(
    'adjust-points',
    async () => {
      await api.post<PointEntry>('/api/v1/loyalty/point-entries/adjust', {
        memberName: adjustMemberName.value.trim(),
        memberCode: adjustMemberCode.value.trim() || undefined,
        points: adjustPoints.value,
        reason: adjustReason.value.trim(),
      });
      adjustPoints.value = undefined;
      adjustReason.value = '';
    },
    'Đã ghi điều chỉnh điểm.',
  );

const createRedemption = () =>
  run(
    'create-redemption',
    async () => {
      await api.post<PointRedemption>('/api/v1/loyalty/redemptions', {
        memberName: redeemMemberName.value.trim(),
        memberCode: redeemMemberCode.value.trim() || undefined,
        points: redeemPoints.value,
      });
      redeemPoints.value = undefined;
    },
    'Đã tạo yêu cầu đổi điểm.',
  );

const redemptionAction = (redemption: PointRedemption, action: string) =>
  run(
    `${action}-redemption-${redemption.id}`,
    async () => {
      await api.post<PointRedemption>(
        `/api/v1/loyalty/redemptions/${redemption.id}/${action}`,
        {},
      );
    },
    'Đã cập nhật yêu cầu đổi điểm.',
  );

watch([codes.page, codes.perPage, codes.status], loadCodes);
watch([referrals.page, referrals.perPage, referrals.status], loadReferrals);
watch([accounts.page, accounts.perPage], loadAccounts);
watch([entries.page, entries.perPage, entries.status], loadEntries);
watch([redemptions.page, redemptions.perPage, redemptions.status], loadRedemptions);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Giới thiệu · Điểm thưởng</h1>
      <p class="text-sm text-muted">
        Chương trình giới thiệu theo trung tâm: cấp mã cho thành viên, ghi
        nhận lượt giới thiệu, thưởng điểm cho cả người giới thiệu và người
        được giới thiệu khi đủ điều kiện, theo dõi sổ điểm và yêu cầu đổi
        điểm. Điểm chưa áp trực tiếp vào hoá đơn thật: duyệt đổi điểm chỉ
        ghi nhận giá trị quy đổi theo cài đặt hiện tại.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Mã giới thiệu đang hoạt động / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.codesActive }} / {{ summary.codesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Lượt giới thiệu: chờ {{ summary.referralsPending }} · đủ điều kiện
          {{ summary.referralsQualified }} · đã thưởng
          {{ summary.referralsRewarded }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Điểm đang lưu hành</p>
        <p class="text-2xl font-bold">{{ summary.pointsOutstanding }}</p>
        <span class="block text-xs text-muted">
          {{ summary.accountsTotal }} tài khoản · đã cộng
          {{ summary.pointsEarnedTotal }} · đã đổi
          {{ summary.pointsRedeemedTotal }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Yêu cầu đổi điểm đang chờ / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.redemptionsRequested }} / {{ summary.redemptionsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đã duyệt {{ summary.redemptionsApproved }} · đã áp dụng
          {{ summary.redemptionsApplied }} · giá trị
          {{ formatVnd(summary.redeemedValueVnd) }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt giới thiệu gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestReferralAt) }}
        </p>
        <span v-if="settings" class="block text-xs text-muted">
          {{ settings.enabled ? 'Chương trình đang bật' : 'Chương trình đang tắt' }}
          · 1 điểm = {{ formatVnd(settings.pointValueVnd) }}
        </span>
      </div>
    </div>

    <section v-if="canManage" class="space-y-4">
      <h2 class="font-semibold">Cài đặt chương trình</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Bật chương trình">
          <USwitch v-model="settingsForm.enabled" />
        </UFormField>
        <UFormField label="Điểm cho người giới thiệu">
          <UInput v-model.number="settingsForm.referrerPoints" type="number" min="0" class="w-32" />
        </UFormField>
        <UFormField label="Điểm cho người được giới thiệu">
          <UInput v-model.number="settingsForm.refereePoints" type="number" min="0" class="w-36" />
        </UFormField>
        <UFormField label="Giá trị 1 điểm (₫)">
          <UInput v-model.number="settingsForm.pointValueVnd" type="number" min="1" class="w-32" />
        </UFormField>
        <UFormField label="Đổi tối thiểu (điểm)">
          <UInput v-model.number="settingsForm.minRedeemPoints" type="number" min="1" class="w-32" />
        </UFormField>
        <UFormField label="Đổi tối đa (điểm)">
          <UInput v-model.number="settingsForm.maxRedeemPoints" type="number" min="1" class="w-32" />
        </UFormField>
        <UFormField label="Hạn điểm (ngày, trống = không hạn)">
          <UInput v-model.number="settingsForm.pointsExpiryDays" type="number" min="30" class="w-40" />
        </UFormField>
        <UFormField label="Trần giới thiệu/mã/tháng">
          <UInput v-model.number="settingsForm.monthlyReferralCap" type="number" min="1" class="w-36" />
        </UFormField>
        <UButton icon="i-lucide-save" :loading="busy === 'save-settings'" @click="saveSettings">
          Lưu cài đặt
        </UButton>
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Mã giới thiệu</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Thành viên sở hữu">
          <UInput v-model="codeOwnerName" class="w-56" placeholder="Ví dụ: Nguyễn Văn A" />
        </UFormField>
        <UFormField label="Mã thành viên">
          <UInput v-model="codeOwnerCode" class="w-36" placeholder="Ví dụ: HV-001" />
        </UFormField>
        <UFormField label="Mã giới thiệu (trống = tự sinh)">
          <UInput v-model="codeValue" class="w-48" placeholder="Ví dụ: AN-2026" />
        </UFormField>
        <UFormField label="Giới hạn lượt dùng">
          <UInput v-model.number="codeMaxUses" type="number" min="1" class="w-36" />
        </UFormField>
        <UButton icon="i-lucide-ticket" :loading="busy === 'create-code'" @click="createCode">
          Cấp mã
        </UButton>
      </div>
      <UAlert v-if="codes.error.value" color="error" variant="soft" :title="codes.error.value" :actions="[{ label: 'Thử lại', onClick: loadCodes }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái mã">
          <USelect v-model="codes.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(CODE_STATUS_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="codes.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="codes.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!codes.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có mã giới thiệu nào khớp bộ lọc. Cấp mã cho thành viên để bắt đầu chương trình.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Mã giới thiệu</th><th class="px-4 py-3">Trạng thái</th><th class="px-4 py-3">Lượt giới thiệu</th><th class="px-4 py-3 text-right">Thao tác</th></tr>
          </thead>
          <tbody>
            <tr v-for="code in codes.items.value" :key="code.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ code.code }}
                <span class="block text-xs font-normal text-muted">
                  {{ code.ownerName }}<template v-if="code.ownerCode"> · {{ code.ownerCode }}</template>
                  · Cấp {{ formatDateTime(code.createdAt) }}
                  <template v-if="code.expiresAt"> · Hết hạn {{ formatDateTime(code.expiresAt) }}</template>
                </span>
              </td>
              <td class="px-4 py-3">{{ CODE_STATUS_LABELS[code.status] ?? code.status }}</td>
              <td class="px-4 py-3">
                {{ code.usageCount }}<template v-if="code.maxUses"> / {{ code.maxUses }}</template> lượt dùng
                <span class="block text-xs text-muted">{{ code.referralsRewarded }} đã thưởng / {{ code.referralsTotal }} tổng</span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage && code.status !== 'revoked'" class="flex justify-end gap-2">
                  <UButton size="sm" variant="soft" :icon="code.status === 'active' ? 'i-lucide-pause' : 'i-lucide-play'" :loading="busy === `${code.status === 'active' ? 'pause' : 'resume'}-code-${code.id}`" @click="codeAction(code, code.status === 'active' ? 'pause' : 'resume')">
                    {{ code.status === 'active' ? 'Tạm dừng' : 'Tiếp tục' }}
                  </UButton>
                  <UButton size="sm" color="error" variant="soft" icon="i-lucide-ban" :loading="busy === `revoke-code-${code.id}`" @click="codeAction(code, 'revoke')">
                    Thu hồi
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ codes.total.value }} mã</p>
        <UPagination v-model:page="codes.page.value" :total="codes.total.value" :items-per-page="codes.perPage.value" />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Lượt giới thiệu</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã giới thiệu">
          <USelect v-model="referralCodeId" :items="codes.items.value.map((code) => ({ label: `${code.code} · ${code.ownerName}`, value: code.id }))" class="w-64" />
        </UFormField>
        <UFormField label="Người được giới thiệu">
          <UInput v-model="refereeName" class="w-56" placeholder="Ví dụ: Trần Thị B" />
        </UFormField>
        <UFormField label="Mã thành viên">
          <UInput v-model="refereeCode" class="w-36" placeholder="Ví dụ: HV-002" />
        </UFormField>
        <UButton icon="i-lucide-user-plus" :loading="busy === 'create-referral'" @click="createReferral">
          Ghi nhận
        </UButton>
      </div>
      <UAlert v-if="referrals.error.value" color="error" variant="soft" :title="referrals.error.value" :actions="[{ label: 'Thử lại', onClick: loadReferrals }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái lượt giới thiệu">
          <USelect v-model="referrals.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(REFERRAL_STATUS_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="referrals.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="referrals.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!referrals.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có lượt giới thiệu nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Giới thiệu</th><th class="px-4 py-3">Trạng thái</th><th class="px-4 py-3">Điểm thưởng</th><th class="px-4 py-3 text-right">Thao tác</th></tr>
          </thead>
          <tbody>
            <tr v-for="referral in referrals.items.value" :key="referral.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ referral.referrerName }} → {{ referral.refereeName }}
                <span class="block text-xs font-normal text-muted">
                  Mã {{ referral.code ?? '—' }} · {{ formatDateTime(referral.createdAt) }}
                  <template v-if="referral.rewardedAt"> · Thưởng {{ formatDateTime(referral.rewardedAt) }}</template>
                </span>
              </td>
              <td class="px-4 py-3">{{ REFERRAL_STATUS_LABELS[referral.status] ?? referral.status }}</td>
              <td class="px-4 py-3">
                <template v-if="referral.status === 'rewarded'">
                  +{{ referral.referrerPoints }} / +{{ referral.refereePoints }} điểm
                </template>
                <span v-else class="text-muted">Chưa thưởng</span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton v-if="referral.status === 'pending'" size="sm" variant="soft" icon="i-lucide-check" :loading="busy === `qualify-referral-${referral.id}`" @click="referralAction(referral, 'qualify')">Đủ điều kiện</UButton>
                  <UButton v-if="referral.status === 'qualified'" size="sm" variant="soft" icon="i-lucide-gift" :loading="busy === `reward-referral-${referral.id}`" @click="referralAction(referral, 'reward')">Thưởng điểm</UButton>
                  <template v-if="referral.status === 'pending' || referral.status === 'qualified'">
                    <UButton size="sm" variant="soft" icon="i-lucide-x" :loading="busy === `reject-referral-${referral.id}`" @click="referralAction(referral, 'reject')">Từ chối</UButton>
                    <UButton size="sm" color="error" variant="soft" icon="i-lucide-ban" :loading="busy === `cancel-referral-${referral.id}`" @click="referralAction(referral, 'cancel')">Huỷ</UButton>
                  </template>
                  <span v-if="referral.status === 'rewarded' || referral.status === 'rejected' || referral.status === 'cancelled'" class="text-xs text-muted">Đã kết thúc</span>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ referrals.total.value }} lượt</p>
        <UPagination v-model:page="referrals.page.value" :total="referrals.total.value" :items-per-page="referrals.perPage.value" />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Số dư điểm thành viên</h2>
      <UAlert v-if="accounts.error.value" color="error" variant="soft" :title="accounts.error.value" :actions="[{ label: 'Thử lại', onClick: loadAccounts }]" />
      <div class="flex flex-wrap items-end gap-3">
        <USelect v-model="accounts.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="accounts.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!accounts.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có tài khoản điểm nào. Điểm xuất hiện khi lượt giới thiệu được thưởng hoặc điều chỉnh thủ công.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Thành viên</th><th class="px-4 py-3">Số dư</th><th class="px-4 py-3">Tổng cộng / Đã đổi</th><th class="px-4 py-3">Đang chờ đổi</th></tr>
          </thead>
          <tbody>
            <tr v-for="account in accounts.items.value" :key="account.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ account.memberName }}
                <span v-if="account.memberCode" class="block text-xs font-normal text-muted">{{ account.memberCode }}</span>
              </td>
              <td class="px-4 py-3 font-semibold">{{ account.balance }} điểm</td>
              <td class="px-4 py-3">{{ account.lifetimeEarned }} / {{ account.lifetimeRedeemed }}</td>
              <td class="px-4 py-3">{{ account.pendingRedemptionPoints }} điểm</td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ accounts.total.value }} tài khoản</p>
        <UPagination v-model:page="accounts.page.value" :total="accounts.total.value" :items-per-page="accounts.perPage.value" />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Sổ điểm</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Thành viên">
          <UInput v-model="adjustMemberName" class="w-56" placeholder="Ví dụ: Nguyễn Văn A" />
        </UFormField>
        <UFormField label="Mã thành viên">
          <UInput v-model="adjustMemberCode" class="w-36" placeholder="Ví dụ: HV-001" />
        </UFormField>
        <UFormField label="Điểm (+ cộng / − trừ)">
          <UInput v-model.number="adjustPoints" type="number" class="w-36" />
        </UFormField>
        <UFormField label="Lý do điều chỉnh">
          <UInput v-model="adjustReason" class="w-64" placeholder="Bắt buộc ghi lý do" />
        </UFormField>
        <UButton icon="i-lucide-scale" :loading="busy === 'adjust-points'" @click="submitAdjustment">
          Điều chỉnh
        </UButton>
      </div>
      <UAlert v-if="entries.error.value" color="error" variant="soft" :title="entries.error.value" :actions="[{ label: 'Thử lại', onClick: loadEntries }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Loại biến động">
          <USelect v-model="entries.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(ENTRY_TYPE_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="entries.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="entries.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!entries.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có biến động điểm nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Biến động</th><th class="px-4 py-3">Điểm</th><th class="px-4 py-3">Số dư sau</th><th class="px-4 py-3">Lý do · Hạn điểm</th></tr>
          </thead>
          <tbody>
            <tr v-for="entry in entries.items.value" :key="entry.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ ENTRY_TYPE_LABELS[entry.entryType] ?? entry.entryType }} · {{ entry.memberName }}
                <span class="block text-xs font-normal text-muted">{{ formatDateTime(entry.createdAt) }}</span>
              </td>
              <td class="px-4 py-3 font-semibold">{{ entry.points > 0 ? '+' : '' }}{{ entry.points }}</td>
              <td class="px-4 py-3">{{ entry.balanceAfter }} điểm</td>
              <td class="px-4 py-3">
                {{ entry.reason ?? '—' }}
                <span v-if="entry.expiresAt" class="block text-xs text-muted">Hết hạn {{ formatDateTime(entry.expiresAt) }}</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ entries.total.value }} biến động</p>
        <UPagination v-model:page="entries.page.value" :total="entries.total.value" :items-per-page="entries.perPage.value" />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Đổi điểm</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Thành viên">
          <UInput v-model="redeemMemberName" class="w-56" placeholder="Ví dụ: Nguyễn Văn A" />
        </UFormField>
        <UFormField label="Mã thành viên">
          <UInput v-model="redeemMemberCode" class="w-36" placeholder="Ví dụ: HV-001" />
        </UFormField>
        <UFormField label="Số điểm đổi">
          <UInput v-model.number="redeemPoints" type="number" min="1" class="w-36" />
        </UFormField>
        <UButton icon="i-lucide-coins" :loading="busy === 'create-redemption'" @click="createRedemption">
          Tạo yêu cầu
        </UButton>
      </div>
      <UAlert v-if="redemptions.error.value" color="error" variant="soft" :title="redemptions.error.value" :actions="[{ label: 'Thử lại', onClick: loadRedemptions }]" />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái đổi điểm">
          <USelect v-model="redemptions.status.value" :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(REDEMPTION_STATUS_LABELS).map(([value, label]) => ({ label, value }))]" class="w-52" />
        </UFormField>
        <USelect v-model="redemptions.perPage.value" :items="[20, 50, 100]" class="w-24" aria-label="Số dòng mỗi trang" />
      </div>
      <div v-if="redemptions.loading.value" class="space-y-3"><USkeleton class="h-64 w-full" /></div>
      <div v-else-if="!redemptions.items.value.length" class="rounded-lg border border-dashed p-6 text-center text-sm text-muted">
        Chưa có yêu cầu đổi điểm nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr><th class="px-4 py-3">Yêu cầu đổi điểm</th><th class="px-4 py-3">Trạng thái</th><th class="px-4 py-3">Giá trị quy đổi</th><th class="px-4 py-3 text-right">Thao tác</th></tr>
          </thead>
          <tbody>
            <tr v-for="redemption in redemptions.items.value" :key="redemption.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ redemption.memberName }} · {{ redemption.points }} điểm
                <span class="block text-xs font-normal text-muted">{{ formatDateTime(redemption.createdAt) }}</span>
              </td>
              <td class="px-4 py-3">{{ REDEMPTION_STATUS_LABELS[redemption.status] ?? redemption.status }}</td>
              <td class="px-4 py-3">
                <template v-if="redemption.valueVnd">{{ formatVnd(redemption.valueVnd) }}</template>
                <span v-else class="text-muted">Chốt khi duyệt</span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <template v-if="redemption.status === 'requested'">
                    <UButton size="sm" variant="soft" icon="i-lucide-check" :loading="busy === `approve-redemption-${redemption.id}`" @click="redemptionAction(redemption, 'approve')">Duyệt</UButton>
                    <UButton size="sm" variant="soft" icon="i-lucide-x" :loading="busy === `reject-redemption-${redemption.id}`" @click="redemptionAction(redemption, 'reject')">Từ chối</UButton>
                    <UButton size="sm" color="error" variant="soft" icon="i-lucide-ban" :loading="busy === `cancel-redemption-${redemption.id}`" @click="redemptionAction(redemption, 'cancel')">Huỷ</UButton>
                  </template>
                  <UButton v-else-if="redemption.status === 'approved'" size="sm" variant="soft" icon="i-lucide-badge-check" :loading="busy === `apply-redemption-${redemption.id}`" @click="redemptionAction(redemption, 'apply')">Đã áp dụng</UButton>
                  <span v-else class="text-xs text-muted">Đã kết thúc</span>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ redemptions.total.value }} yêu cầu</p>
        <UPagination v-model:page="redemptions.page.value" :total="redemptions.total.value" :items-per-page="redemptions.perPage.value" />
      </div>
    </section>
  </div>
</template>
