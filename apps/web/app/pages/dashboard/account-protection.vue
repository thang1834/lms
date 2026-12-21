<script setup lang="ts">
import type {
  AccountProtectionSettings,
  AccountProtectionSummary,
  EnforcementAction,
  EvaluationResult,
  SharingEvent,
  WatermarkPreview,
} from '@lms/api-client';

// Account sharing protection and watermark
// (feature 67): managers state the device and
// concurrent-session caps, anomaly thresholds,
// enforcement mode and watermark; staff record
// or evaluate sharing anomalies and work the
// cases. Nothing here locks an account or
// revokes a real session: applying an action
// only stamps the registry. The backend stays
// the gate (permissions, lifecycles, scoring).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const EVENT_STATUS_LABELS: Record<string, string> = {
  open: 'Mới ghi nhận',
  reviewing: 'Đang xem xét',
  confirmed: 'Đã xác nhận chia sẻ',
  dismissed: 'Đã bỏ qua',
};
const EVENT_KIND_LABELS: Record<string, string> = {
  concurrent_sessions: 'Nhiều phiên đồng thời',
  many_devices: 'Nhiều thiết bị',
  rapid_location_change: 'Đổi vị trí nhanh',
  impossible_travel: 'Di chuyển bất khả thi',
  repeated_revoked_session: 'Dùng lại phiên đã thu hồi',
  manual_report: 'Báo cáo thủ công',
};
const SEVERITY_LABELS: Record<string, string> = {
  low: 'Thấp',
  medium: 'Trung bình',
  high: 'Cao',
};
const ACTION_LABELS: Record<string, string> = {
  warn: 'Cảnh báo',
  restrict_content: 'Hạn chế nội dung',
  revoke_sessions: 'Thu hồi phiên',
  monitor: 'Theo dõi',
};
const ACTION_STATUS_LABELS: Record<string, string> = {
  recorded: 'Đã ghi nhận',
  applied: 'Đã áp dụng (sổ đăng ký)',
  cancelled: 'Đã huỷ',
};
const MODE_LABELS: Record<string, string> = {
  observe: 'Chỉ quan sát',
  warn: 'Cảnh báo',
  restrict: 'Hạn chế',
};
const PATTERN_LABELS: Record<string, string> = {
  diagonal: 'Chéo',
  grid: 'Lưới',
  corner: 'Góc',
};

const summary = ref<AccountProtectionSummary | null>(null);
const settings = ref<AccountProtectionSettings | null>(null);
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

const events = useTable<SharingEvent>();
const actions = useTable<EnforcementAction>();

const formEnabled = ref(true);
const formMaxMobile = ref(1);
const formMaxTablet = ref(1);
const formMaxPc = ref(1);
const formMaxSessions = ref(3);
const formWindowHours = ref(24);
const formThreshold = ref(5);
const formMode = ref('observe');
const formWatermarkEnabled = ref(true);
const formShowName = ref(true);
const formShowCode = ref(true);
const formOpacity = ref(18);
const formPattern = ref('diagonal');

const evalLabel = ref('');
const evalCode = ref('');
const evalSessions = ref(1);
const evalDevices = ref(1);
const evalLocations = ref(1);
const evalReuses = ref(0);
const evaluation = ref<EvaluationResult | null>(null);

const eventLabel = ref('');
const eventCode = ref('');
const eventKind = ref('manual_report');
const eventSeverity = ref('medium');
const eventObserved = ref(1);
const eventThreshold = ref(1);
const eventNote = ref('');

const actionLabel = ref('');
const actionCode = ref('');
const actionKind = ref('warn');
const actionEventId = ref('');
const actionReason = ref('');

const watermarkLabel = ref('');
const watermarkCode = ref('');
const watermark = ref<WatermarkPreview | null>(null);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<AccountProtectionSummary>(
      '/api/v1/account-protection/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadSettings() {
  try {
    const loaded = await api.get<AccountProtectionSettings>(
      '/api/v1/account-protection/settings',
    );
    settings.value = loaded;
    formEnabled.value = loaded.enabled;
    formMaxMobile.value = loaded.maxMobileDevices;
    formMaxTablet.value = loaded.maxTabletDevices;
    formMaxPc.value = loaded.maxPcDevices;
    formMaxSessions.value = loaded.maxConcurrentSessions;
    formWindowHours.value = loaded.anomalyWindowHours;
    formThreshold.value = loaded.anomalyThreshold;
    formMode.value = loaded.enforcementMode;
    formWatermarkEnabled.value = loaded.watermarkEnabled;
    formShowName.value = loaded.watermarkShowName;
    formShowCode.value = loaded.watermarkShowCode;
    formOpacity.value = loaded.watermarkOpacityPercent;
    formPattern.value = loaded.watermarkPattern;
  } catch {
    settings.value = null;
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

const loadEvents = () => loadTable(events, '/api/v1/account-protection/events');
const loadActions = () =>
  loadTable(actions, '/api/v1/account-protection/actions');

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadSettings(),
    loadEvents(),
    loadActions(),
  ]);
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
      await api.put<AccountProtectionSettings>(
        '/api/v1/account-protection/settings',
        {
          enabled: formEnabled.value,
          maxMobileDevices: formMaxMobile.value,
          maxTabletDevices: formMaxTablet.value,
          maxPcDevices: formMaxPc.value,
          maxConcurrentSessions: formMaxSessions.value,
          anomalyWindowHours: formWindowHours.value,
          anomalyThreshold: formThreshold.value,
          enforcementMode: formMode.value,
          watermarkEnabled: formWatermarkEnabled.value,
          watermarkShowName: formShowName.value,
          watermarkShowCode: formShowCode.value,
          watermarkOpacityPercent: formOpacity.value,
          watermarkPattern: formPattern.value,
        },
      );
    },
    'Đã lưu chính sách chống chia sẻ tài khoản.',
  );

const runEvaluate = () =>
  run(
    'evaluate',
    async () => {
      evaluation.value = await api.post<EvaluationResult>(
        '/api/v1/account-protection/evaluate',
        {
          memberLabel: evalLabel.value.trim(),
          memberCode: evalCode.value.trim() || undefined,
          activeSessions: evalSessions.value,
          distinctDevices: evalDevices.value,
          distinctLocations: evalLocations.value,
          revokedSessionReuses: evalReuses.value,
        },
      );
    },
    'Đã đánh giá tín hiệu chia sẻ.',
  );

const createEvent = () =>
  run(
    'create-event',
    async () => {
      await api.post<SharingEvent>('/api/v1/account-protection/events', {
        memberLabel: eventLabel.value.trim(),
        memberCode: eventCode.value.trim() || undefined,
        kind: eventKind.value,
        severity: eventSeverity.value,
        observedCount: eventObserved.value,
        thresholdCount: eventThreshold.value,
        note: eventNote.value.trim() || undefined,
      });
      eventLabel.value = '';
      eventCode.value = '';
      eventNote.value = '';
    },
    'Đã ghi nhận vụ việc chia sẻ.',
  );

const eventAction = (event: SharingEvent, action: string) =>
  run(
    `${action}-event-${event.id}`,
    async () => {
      await api.post<SharingEvent>(
        `/api/v1/account-protection/events/${event.id}/${action}`,
        {},
      );
    },
    'Đã cập nhật vụ việc.',
  );

const createAction = () =>
  run(
    'create-action',
    async () => {
      await api.post<EnforcementAction>(
        '/api/v1/account-protection/actions',
        {
          eventId: actionEventId.value || undefined,
          memberLabel: actionLabel.value.trim(),
          memberCode: actionCode.value.trim() || undefined,
          action: actionKind.value,
          reason: actionReason.value.trim() || undefined,
        },
      );
      actionLabel.value = '';
      actionCode.value = '';
      actionReason.value = '';
    },
    'Đã ghi nhận biện pháp xử lý.',
  );

const actionAction = (action: EnforcementAction, verb: string) =>
  run(
    `${verb}-action-${action.id}`,
    async () => {
      await api.post<EnforcementAction>(
        `/api/v1/account-protection/actions/${action.id}/${verb}`,
        {},
      );
    },
    'Đã cập nhật biện pháp xử lý.',
  );

const loadWatermark = () =>
  run(
    'watermark',
    async () => {
      const params = new URLSearchParams({
        memberLabel: watermarkLabel.value.trim(),
      });
      if (watermarkCode.value.trim()) {
        params.set('memberCode', watermarkCode.value.trim());
      }
      watermark.value = await api.get<WatermarkPreview>(
        `/api/v1/account-protection/watermark?${params}`,
      );
    },
    'Đã tải bản xem trước watermark.',
  );

watch([events.page, events.perPage, events.status], loadEvents);
watch([actions.page, actions.perPage, actions.status], loadActions);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Chống chia sẻ tài khoản · Watermark</h1>
      <p class="text-sm text-muted">
        Giới hạn thiết bị và phiên đồng thời theo trung tâm, ghi nhận vụ
        việc chia sẻ bất thường và biện pháp xử lý, cấu hình watermark
        hiển thị tên/mã học viên trên nội dung. Hệ thống chưa tự khoá tài
        khoản hay thu hồi phiên thật — áp dụng biện pháp chỉ đóng dấu sổ
        đăng ký, ngưỡng xử lý chờ quyết định của trung tâm.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Vụ việc đang mở / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.eventsOpen + summary.eventsReviewing }} /
          {{ summary.eventsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Mức cao đang mở {{ summary.eventsHighSeverityOpen }} · đã xác
          nhận {{ summary.eventsConfirmed }} · đã bỏ qua
          {{ summary.eventsDismissed }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Biện pháp đã áp dụng / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.actionsApplied }} / {{ summary.actionsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Đang chờ áp dụng {{ summary.actionsRecorded }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Chính sách hiện tại</p>
        <p class="text-lg font-bold">
          {{
            settings
              ? settings.enabled
                ? MODE_LABELS[settings.enforcementMode]
                : 'Đang tắt'
              : '—'
          }}
        </p>
        <span class="block text-xs text-muted">
          <template v-if="settings">
            Tối đa {{ settings.maxConcurrentSessions }} phiên đồng thời ·
            ngưỡng {{ settings.anomalyThreshold }} tín hiệu /
            {{ settings.anomalyWindowHours }} giờ
          </template>
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Vụ việc gần nhất</p>
        <p class="text-lg font-bold">
          {{ formatDateTime(summary.latestEventAt) }}
        </p>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Chính sách theo trung tâm</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Bật chống chia sẻ">
          <USwitch v-model="formEnabled" />
        </UFormField>
        <UFormField label="Thiết bị di động tối đa">
          <UInput v-model.number="formMaxMobile" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Máy tính bảng tối đa">
          <UInput v-model.number="formMaxTablet" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Máy tính tối đa">
          <UInput v-model.number="formMaxPc" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Phiên đồng thời tối đa">
          <UInput v-model.number="formMaxSessions" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Cửa sổ bất thường (giờ)">
          <UInput v-model.number="formWindowHours" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Ngưỡng tín hiệu">
          <UInput v-model.number="formThreshold" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Chế độ xử lý">
          <USelect
            v-model="formMode"
            :items="Object.entries(MODE_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Bật watermark">
          <USwitch v-model="formWatermarkEnabled" />
        </UFormField>
        <UFormField label="Hiện tên học viên">
          <USwitch v-model="formShowName" />
        </UFormField>
        <UFormField label="Hiện mã học viên">
          <USwitch v-model="formShowCode" />
        </UFormField>
        <UFormField label="Độ mờ watermark (%)">
          <UInput v-model.number="formOpacity" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Kiểu watermark">
          <USelect
            v-model="formPattern"
            :items="Object.entries(PATTERN_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-36"
          />
        </UFormField>
        <UButton
          icon="i-lucide-shield-check"
          :loading="busy === 'save-settings'"
          @click="saveSettings"
        >
          Lưu chính sách
        </UButton>
      </div>
      <p v-else class="text-sm text-muted">
        Bạn chỉ xem được chính sách; quản trị trung tâm mới sửa được.
      </p>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên học viên xem trước watermark">
          <UInput
            v-model="watermarkLabel"
            class="w-56"
            placeholder="Ví dụ: Nguyễn Văn A"
          />
        </UFormField>
        <UFormField label="Mã học viên">
          <UInput v-model="watermarkCode" class="w-36" placeholder="Ví dụ: HV001" />
        </UFormField>
        <UButton
          variant="soft"
          icon="i-lucide-eye"
          :loading="busy === 'watermark'"
          @click="loadWatermark"
        >
          Xem trước watermark
        </UButton>
        <div v-if="watermark" class="text-sm">
          <template v-if="watermark.enabled && watermark.lines.length">
            <span class="text-muted">
              {{ PATTERN_LABELS[watermark.pattern] }} ·
              {{ watermark.opacityPercent }}%:
            </span>
            <span
              v-for="(line, index) in watermark.lines"
              :key="index"
              class="ml-2 font-medium"
            >
              {{ line }}
            </span>
          </template>
          <span v-else class="text-muted">Watermark đang tắt.</span>
        </div>
      </div>
    </section>

    <section v-if="canManage" class="space-y-4">
      <h2 class="font-semibold">Đánh giá tín hiệu chia sẻ</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên học viên">
          <UInput v-model="evalLabel" class="w-56" placeholder="Ví dụ: Nguyễn Văn A" />
        </UFormField>
        <UFormField label="Mã học viên">
          <UInput v-model="evalCode" class="w-36" placeholder="Ví dụ: HV001" />
        </UFormField>
        <UFormField label="Phiên đang hoạt động">
          <UInput v-model.number="evalSessions" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Thiết bị khác nhau">
          <UInput v-model.number="evalDevices" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Vị trí khác nhau">
          <UInput v-model.number="evalLocations" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Dùng lại phiên đã thu hồi">
          <UInput v-model.number="evalReuses" type="number" class="w-24" />
        </UFormField>
        <UButton
          icon="i-lucide-radar"
          :loading="busy === 'evaluate'"
          @click="runEvaluate"
        >
          Đánh giá
        </UButton>
      </div>
      <p v-if="evaluation" class="text-sm">
        Điểm rủi ro <strong>{{ evaluation.riskScore }}/100</strong> (mức
        {{ SEVERITY_LABELS[evaluation.severity] }}) ·
        {{
          evaluation.isAnomalous
            ? 'bất thường, đã ghi nhận vụ việc'
            : 'trong giới hạn cho phép'
        }}
        · đề xuất: {{ ACTION_LABELS[evaluation.suggestedAction] }}
        <template v-if="evaluation.reasons.length">
          · lý do:
          {{
            evaluation.reasons
              .map((reason) => EVENT_KIND_LABELS[reason] ?? reason)
              .join(', ')
          }}
        </template>
      </p>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Vụ việc chia sẻ bất thường</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên học viên">
          <UInput v-model="eventLabel" class="w-56" placeholder="Ví dụ: Nguyễn Văn A" />
        </UFormField>
        <UFormField label="Mã học viên">
          <UInput v-model="eventCode" class="w-36" placeholder="Ví dụ: HV001" />
        </UFormField>
        <UFormField label="Loại bất thường">
          <USelect
            v-model="eventKind"
            :items="Object.entries(EVENT_KIND_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-56"
          />
        </UFormField>
        <UFormField label="Mức độ">
          <USelect
            v-model="eventSeverity"
            :items="Object.entries(SEVERITY_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-36"
          />
        </UFormField>
        <UFormField label="Số quan sát">
          <UInput v-model.number="eventObserved" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Ngưỡng">
          <UInput v-model.number="eventThreshold" type="number" class="w-24" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="eventNote" class="w-64" placeholder="Ví dụ: phụ huynh báo dùng chung" />
        </UFormField>
        <UButton
          icon="i-lucide-flag"
          :loading="busy === 'create-event'"
          @click="createEvent"
        >
          Ghi nhận vụ việc
        </UButton>
      </div>
      <UAlert
        v-if="events.error.value"
        color="error"
        variant="soft"
        :title="events.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadEvents }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái vụ việc">
          <USelect
            v-model="events.status.value"
            :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(EVENT_STATUS_LABELS).map(([value, label]) => ({ label, value }))]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="events.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="events.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!events.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có vụ việc nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Học viên</th>
              <th class="px-4 py-3">Bất thường</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="event in events.items.value" :key="event.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ event.memberLabel }}
                <span class="block text-xs font-normal text-muted">
                  {{ event.memberCode ?? '—' }} ·
                  {{ formatDateTime(event.detectedAt) }} ·
                  {{ event.actionsTotal }} biện pháp
                </span>
              </td>
              <td class="px-4 py-3">
                {{ EVENT_KIND_LABELS[event.kind] ?? event.kind }}
                <span class="block text-xs text-muted">
                  Mức {{ SEVERITY_LABELS[event.severity] }} · quan sát
                  {{ event.observedCount }}/ngưỡng {{ event.thresholdCount }}
                  · điểm rủi ro {{ event.riskScore }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ EVENT_STATUS_LABELS[event.status] ?? event.status }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="event.status === 'open'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-search"
                    :loading="busy === `review-event-${event.id}`"
                    @click="eventAction(event, 'review')"
                  >
                    Xem xét
                  </UButton>
                  <UButton
                    v-if="event.status === 'open' || event.status === 'reviewing'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-badge-check"
                    :loading="busy === `confirm-event-${event.id}`"
                    @click="eventAction(event, 'confirm')"
                  >
                    Xác nhận
                  </UButton>
                  <UButton
                    v-if="event.status === 'open' || event.status === 'reviewing'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-x"
                    :loading="busy === `dismiss-event-${event.id}`"
                    @click="eventAction(event, 'dismiss')"
                  >
                    Bỏ qua
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ events.total.value }} vụ việc</p>
        <UPagination
          v-model:page="events.page.value"
          :total="events.total.value"
          :items-per-page="events.perPage.value"
        />
      </div>
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Biện pháp xử lý</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên học viên">
          <UInput v-model="actionLabel" class="w-56" placeholder="Ví dụ: Nguyễn Văn A" />
        </UFormField>
        <UFormField label="Mã học viên">
          <UInput v-model="actionCode" class="w-36" placeholder="Ví dụ: HV001" />
        </UFormField>
        <UFormField label="Vụ việc liên quan (tuỳ chọn)">
          <USelect
            v-model="actionEventId"
            :items="[{ label: 'Không gắn vụ việc', value: '' }, ...events.items.value.map((event) => ({ label: `${event.memberLabel} · ${EVENT_KIND_LABELS[event.kind] ?? event.kind}`, value: event.id }))]"
            class="w-64"
          />
        </UFormField>
        <UFormField label="Biện pháp">
          <USelect
            v-model="actionKind"
            :items="Object.entries(ACTION_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Lý do">
          <UInput v-model="actionReason" class="w-64" placeholder="Ví dụ: đã nhắc phụ huynh" />
        </UFormField>
        <UButton
          icon="i-lucide-gavel"
          :loading="busy === 'create-action'"
          @click="createAction"
        >
          Ghi nhận biện pháp
        </UButton>
      </div>
      <UAlert
        v-if="actions.error.value"
        color="error"
        variant="soft"
        :title="actions.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadActions }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái biện pháp">
          <USelect
            v-model="actions.status.value"
            :items="[{ label: 'Tất cả', value: 'all' }, ...Object.entries(ACTION_STATUS_LABELS).map(([value, label]) => ({ label, value }))]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="actions.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="actions.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!actions.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có biện pháp xử lý nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Học viên</th>
              <th class="px-4 py-3">Biện pháp</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="action in actions.items.value"
              :key="action.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ action.memberLabel }}
                <span class="block text-xs font-normal text-muted">
                  {{ action.memberCode ?? '—' }} ·
                  {{ formatDateTime(action.createdAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ ACTION_LABELS[action.action] ?? action.action }}
                <span v-if="action.reason" class="block text-xs text-muted">
                  {{ action.reason }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ ACTION_STATUS_LABELS[action.status] ?? action.status }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="action.status === 'recorded'"
                    size="sm"
                    variant="soft"
                    icon="i-lucide-play"
                    :loading="busy === `apply-action-${action.id}`"
                    @click="actionAction(action, 'apply')"
                  >
                    Áp dụng
                  </UButton>
                  <UButton
                    v-if="action.status === 'recorded'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-x"
                    :loading="busy === `cancel-action-${action.id}`"
                    @click="actionAction(action, 'cancel')"
                  >
                    Huỷ
                  </UButton>
                </div>
                <span v-else class="block text-right text-xs text-muted">—</span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <div class="flex items-center justify-between">
        <p class="text-sm text-muted">Tổng {{ actions.total.value }} biện pháp</p>
        <UPagination
          v-model:page="actions.page.value"
          :total="actions.total.value"
          :items-per-page="actions.perPage.value"
        />
      </div>
    </section>
  </div>
</template>
