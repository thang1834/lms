<script setup lang="ts">
import type {
  BackupRun,
  BackupStatus,
  RecordBackupRunRequest,
  RecordRestoreDrillRequest,
  RestoreDrill,
} from '@lms/api-client';

// Backup & DR status registry (phase 9, issue #13,
// FR-BACKUP-01/02). Registry only: this page records the
// evidence of the external backup job and shows the
// computed RPO/RTO/retention status; the application runs
// no pg_dump, upload or restore itself. Backup metadata
// covers the whole database, so the menu entry and this
// page are PLATFORM_ADMIN-only and the backend
// platform-permission check stays the final gate.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isPlatformAdmin = computed(() => auth.roles.includes('PLATFORM_ADMIN'));

const status = ref<BackupStatus | null>(null);
const statusLoading = ref(false);
const statusError = ref<string | null>(null);

const runs = ref<BackupRun[]>([]);
const runsTotal = ref(0);
const runsPage = ref(1);
const runsPerPage = 20;
const runsLoading = ref(false);
const runsError = ref<string | null>(null);

const STATUS_LABELS: Record<string, string> = {
  healthy: 'Ổn định',
  warning: 'Cảnh báo',
  critical: 'Nguy cấp',
  succeeded: 'Thành công',
  failed: 'Thất bại',
};

const REASON_LABELS: Record<string, string> = {
  NO_SUCCESSFUL_BACKUP: 'Chưa có bản sao lưu thành công nào được ghi nhận',
  BACKUP_STALE: 'Bản sao lưu thành công gần nhất đã quá 24 giờ (vượt RPO)',
  LATEST_BACKUP_FAILED: 'Lần sao lưu gần nhất thất bại',
  NO_RESTORE_DRILL: 'Chưa có lần diễn tập khôi phục thành công nào',
  RESTORE_DRILL_OVERDUE: 'Diễn tập khôi phục đã quá hạn theo chu kỳ quý',
  LATEST_RESTORE_DRILL_FAILED: 'Lần diễn tập khôi phục gần nhất thất bại',
  RTO_EXCEEDED: 'Diễn tập khôi phục gần nhất vượt quá 2 giờ (RTO)',
};

function statusColor(value: string): 'success' | 'warning' | 'error' | 'neutral' {
  if (value === 'healthy' || value === 'succeeded') return 'success';
  if (value === 'warning') return 'warning';
  if (value === 'critical' || value === 'failed') return 'error';
  return 'neutral';
}

function formatNumber(value: number): string {
  return new Intl.NumberFormat('vi-VN').format(value);
}

function formatDateTime(value: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat('vi-VN', {
        day: '2-digit',
        month: '2-digit',
        year: 'numeric',
        hour: '2-digit',
        minute: '2-digit',
        timeZone: 'Asia/Ho_Chi_Minh',
      }).format(date);
}

/** Value times 100 (1250) as a 12,5 label. */
function formatX100(value: number | null): string {
  if (value === null) return '—';
  return new Intl.NumberFormat('vi-VN', {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(value / 100);
}

function formatSize(value: number | null): string {
  if (value === null) return '—';
  if (value < 1024) return `${formatNumber(value)} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let size = value / 1024;
  let unit = units[0];
  for (const next of units.slice(1)) {
    if (size < 1024) break;
    size /= 1024;
    unit = next;
  }
  return `${new Intl.NumberFormat('vi-VN', { maximumFractionDigits: 1 }).format(size)} ${unit}`;
}

async function loadStatus() {
  if (!isPlatformAdmin.value) return;
  statusLoading.value = true;
  statusError.value = null;
  try {
    status.value = await api.get<BackupStatus>('/api/v1/admin/backup-status');
  } catch (error) {
    statusError.value = errorMessage(error);
    status.value = null;
  } finally {
    statusLoading.value = false;
  }
}

async function loadRuns() {
  if (!isPlatformAdmin.value) return;
  runsLoading.value = true;
  runsError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(runsPage.value),
      perPage: String(runsPerPage),
    });
    const result = await api.getPage<BackupRun>(`/api/v1/admin/backup-runs?${params}`);
    runs.value = result.items;
    runsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    runsError.value = errorMessage(error);
    runs.value = [];
    runsTotal.value = 0;
  } finally {
    runsLoading.value = false;
  }
}

function loadAll() {
  void loadStatus();
  void loadRuns();
}
watch(runsPage, loadRuns);
onMounted(loadAll);

// Record forms. The external job normally records through
// the API; these forms are the operator's manual path.
const runForm = reactive({
  status: 'succeeded',
  startedAt: '',
  finishedAt: '',
  sizeBytes: '',
  sha256Checksum: '',
  schemaVersion: '',
  storageLabel: '',
  errorSummary: '',
});
const runSaving = ref(false);
const runFormError = ref<string | null>(null);

const drillForm = reactive({
  backupRunId: '',
  status: 'succeeded',
  startedAt: '',
  finishedAt: '',
  loginOk: true,
  coreTableCountsOk: true,
  attachmentOpenOk: true,
  notes: '',
});
const drillSaving = ref(false);
const drillFormError = ref<string | null>(null);

const statusOptions = [
  { label: 'Thành công', value: 'succeeded' },
  { label: 'Thất bại', value: 'failed' },
];

const succeededRunOptions = computed(() =>
  runs.value
    .filter((run) => run.status === 'succeeded')
    .map((run) => ({
      label: `${formatDateTime(run.finishedAt)} · ${run.storageLabel ?? run.id}`,
      value: run.id,
    })),
);

function optionalText(value: string): string | null {
  return value.trim() === '' ? null : value.trim();
}

async function submitRun() {
  runFormError.value = null;
  if (!runForm.startedAt || !runForm.finishedAt) {
    runFormError.value = 'Nhập thời gian bắt đầu và kết thúc.';
    return;
  }
  const payload: RecordBackupRunRequest = {
    status: runForm.status as RecordBackupRunRequest['status'],
    startedAt: new Date(runForm.startedAt).toISOString(),
    finishedAt: new Date(runForm.finishedAt).toISOString(),
    sizeBytes: runForm.sizeBytes.trim() === '' ? null : Number(runForm.sizeBytes),
    sha256Checksum: optionalText(runForm.sha256Checksum),
    schemaVersion: optionalText(runForm.schemaVersion),
    storageLabel: optionalText(runForm.storageLabel),
    errorSummary: optionalText(runForm.errorSummary),
  };
  runSaving.value = true;
  try {
    await api.post<BackupRun>('/api/v1/admin/backup-runs', payload);
    toast.add({ title: 'Đã ghi nhận lần sao lưu.', color: 'success' });
    runForm.sha256Checksum = '';
    runForm.errorSummary = '';
    runsPage.value = 1;
    loadAll();
  } catch (error) {
    runFormError.value = errorMessage(error);
  } finally {
    runSaving.value = false;
  }
}

async function submitDrill() {
  drillFormError.value = null;
  if (!drillForm.backupRunId) {
    drillFormError.value = 'Chọn bản sao lưu đã diễn tập khôi phục.';
    return;
  }
  if (!drillForm.startedAt || !drillForm.finishedAt) {
    drillFormError.value = 'Nhập thời gian bắt đầu và kết thúc diễn tập.';
    return;
  }
  const payload: RecordRestoreDrillRequest = {
    backupRunId: drillForm.backupRunId,
    status: drillForm.status as RecordRestoreDrillRequest['status'],
    startedAt: new Date(drillForm.startedAt).toISOString(),
    finishedAt: new Date(drillForm.finishedAt).toISOString(),
    loginOk: drillForm.loginOk,
    coreTableCountsOk: drillForm.coreTableCountsOk,
    attachmentOpenOk: drillForm.attachmentOpenOk,
    notes: optionalText(drillForm.notes),
  };
  drillSaving.value = true;
  try {
    await api.post<RestoreDrill>('/api/v1/admin/restore-drills', payload);
    toast.add({ title: 'Đã ghi nhận diễn tập khôi phục.', color: 'success' });
    drillForm.notes = '';
    loadAll();
  } catch (error) {
    drillFormError.value = errorMessage(error);
  } finally {
    drillSaving.value = false;
  }
}
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Sao lưu & khôi phục thảm họa</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Sổ ghi nhận các lần sao lưu và diễn tập khôi phục của tiến trình sao lưu bên
        ngoài, kèm đánh giá RPO (tối đa 24 giờ), RTO (tối đa 2 giờ) và chính sách lưu
        trữ. Hệ thống không tự chạy sao lưu tại đây; trạng thái ổn định nghĩa là bằng
        chứng đã ghi nhận còn mới.
      </p>
    </div>

    <UAlert
      v-if="!isPlatformAdmin"
      color="warning"
      variant="subtle"
      title="Chỉ quản trị nền tảng xem được trang này"
      description="Siêu dữ liệu sao lưu bao phủ toàn bộ cơ sở dữ liệu của mọi trung tâm nên không mở cho vai trò trong trung tâm."
    />

    <template v-else>
      <div class="flex flex-wrap items-end gap-3">
        <UButton
          icon="i-lucide-refresh-cw"
          variant="soft"
          :loading="statusLoading || runsLoading"
          @click="loadAll"
        >
          Làm mới
        </UButton>
        <p v-if="status" class="text-sm text-neutral-500 dark:text-neutral-400">
          Đánh giá lúc {{ formatDateTime(status.generatedAt) }}
        </p>
      </div>

      <UAlert
        v-if="statusError"
        color="error"
        variant="subtle"
        title="Không tải được trạng thái sao lưu"
        :description="statusError"
      />

      <UCard v-if="status">
        <div class="flex flex-wrap items-center gap-3">
          <span class="text-sm font-medium">Trạng thái tổng thể</span>
          <UBadge :color="statusColor(status.status)" variant="subtle" size="lg">
            {{ STATUS_LABELS[status.status] ?? status.status }}
          </UBadge>
          <span
            v-if="status.reasons.length === 0"
            class="text-sm text-neutral-500 dark:text-neutral-400"
          >
            Bằng chứng sao lưu và diễn tập đều còn trong hạn.
          </span>
        </div>
        <ul v-if="status.reasons.length > 0" class="mt-3 space-y-2">
          <li
            v-for="reason in status.reasons"
            :key="reason.code"
            class="flex flex-wrap items-center gap-2 text-sm"
          >
            <UBadge :color="statusColor(reason.severity)" variant="subtle">
              {{ STATUS_LABELS[reason.severity] ?? reason.severity }}
            </UBadge>
            <span>{{ REASON_LABELS[reason.code] ?? reason.code }}</span>
          </li>
        </ul>

        <div class="mt-5 grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
          <div>
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              Bản sao lưu thành công gần nhất
            </p>
            <p class="mt-1 font-medium">
              {{ formatDateTime(status.latestSuccessfulBackup?.finishedAt ?? null) }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Cách đây {{ formatX100(status.latestBackupAgeHoursX100) }} giờ (RPO
              {{ status.rpoHours }} giờ)
            </p>
          </div>
          <div>
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              Diễn tập khôi phục thành công gần nhất
            </p>
            <p class="mt-1 font-medium">
              {{ formatDateTime(status.latestSuccessfulDrill?.finishedAt ?? null) }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Kéo dài {{ formatX100(status.latestDrillDurationMinutesX100) }} phút (RTO
              {{ status.rtoMinutes }} phút), cách đây
              {{ status.daysSinceLatestSuccessfulDrill ?? '—' }} ngày
            </p>
          </div>
          <div>
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              Lưu trữ 30 ngày gần nhất
            </p>
            <p class="mt-1 font-medium">
              {{ formatNumber(status.retention.successfulLast30Days) }} bản thành công
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Chính sách giữ bản hàng ngày {{ status.retention.dailyRetentionDays }} ngày
            </p>
          </div>
          <div>
            <p class="text-xs text-neutral-500 dark:text-neutral-400">
              Bao phủ 12 tháng gần nhất
            </p>
            <p class="mt-1 font-medium">
              {{ formatNumber(status.retention.monthlyCoverageLast12Months) }} tháng có
              bản sao lưu
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Chính sách giữ bản hàng tháng
              {{ status.retention.monthlyRetentionMonths }} tháng
            </p>
          </div>
        </div>
      </UCard>

      <div class="grid gap-6 lg:grid-cols-2">
        <UCard>
          <h2 class="text-lg font-semibold tracking-tight">Ghi nhận lần sao lưu</h2>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Bản thành công bắt buộc có dung lượng, mã băm SHA-256, phiên bản schema và
            nhãn nơi lưu (chỉ nhãn, không nhập URL hay thông tin xác thực). Bản thất
            bại bắt buộc có tóm tắt lỗi.
          </p>
          <div class="mt-4 grid gap-3 sm:grid-cols-2">
            <UFormField label="Kết quả">
              <USelect v-model="runForm.status" :items="statusOptions" class="w-full" />
            </UFormField>
            <UFormField label="Dung lượng (byte)">
              <UInput v-model="runForm.sizeBytes" type="number" min="1" class="w-full" />
            </UFormField>
            <UFormField label="Bắt đầu">
              <UInput v-model="runForm.startedAt" type="datetime-local" class="w-full" />
            </UFormField>
            <UFormField label="Kết thúc">
              <UInput v-model="runForm.finishedAt" type="datetime-local" class="w-full" />
            </UFormField>
            <UFormField label="Mã băm SHA-256" class="sm:col-span-2">
              <UInput v-model="runForm.sha256Checksum" class="w-full" />
            </UFormField>
            <UFormField label="Phiên bản schema">
              <UInput v-model="runForm.schemaVersion" class="w-full" />
            </UFormField>
            <UFormField label="Nhãn nơi lưu">
              <UInput
                v-model="runForm.storageLabel"
                placeholder="s3-backups-prod"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Tóm tắt lỗi (khi thất bại)" class="sm:col-span-2">
              <UTextarea v-model="runForm.errorSummary" class="w-full" />
            </UFormField>
          </div>
          <UAlert
            v-if="runFormError"
            class="mt-3"
            color="error"
            variant="subtle"
            :description="runFormError"
          />
          <UButton class="mt-4" :loading="runSaving" @click="submitRun">
            Ghi nhận sao lưu
          </UButton>
        </UCard>

        <UCard>
          <h2 class="text-lg font-semibold tracking-tight">Ghi nhận diễn tập khôi phục</h2>
          <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
            Diễn tập thành công yêu cầu cả ba kiểm tra đạt: đăng nhập được, số lượng
            bảng cốt lõi khớp và mở được tệp đính kèm trên bản đã khôi phục.
          </p>
          <div class="mt-4 grid gap-3 sm:grid-cols-2">
            <UFormField label="Bản sao lưu đã khôi phục" class="sm:col-span-2">
              <USelect
                v-model="drillForm.backupRunId"
                :items="succeededRunOptions"
                placeholder="Chọn bản sao lưu thành công ở trang hiện tại"
                class="w-full"
              />
            </UFormField>
            <UFormField label="Kết quả">
              <USelect v-model="drillForm.status" :items="statusOptions" class="w-full" />
            </UFormField>
            <div class="space-y-2 pt-6">
              <UCheckbox v-model="drillForm.loginOk" label="Đăng nhập được" />
              <UCheckbox
                v-model="drillForm.coreTableCountsOk"
                label="Số lượng bảng cốt lõi khớp"
              />
              <UCheckbox
                v-model="drillForm.attachmentOpenOk"
                label="Mở được tệp đính kèm"
              />
            </div>
            <UFormField label="Bắt đầu">
              <UInput v-model="drillForm.startedAt" type="datetime-local" class="w-full" />
            </UFormField>
            <UFormField label="Kết thúc">
              <UInput v-model="drillForm.finishedAt" type="datetime-local" class="w-full" />
            </UFormField>
            <UFormField label="Ghi chú" class="sm:col-span-2">
              <UTextarea v-model="drillForm.notes" class="w-full" />
            </UFormField>
          </div>
          <UAlert
            v-if="drillFormError"
            class="mt-3"
            color="error"
            variant="subtle"
            :description="drillFormError"
          />
          <UButton class="mt-4" :loading="drillSaving" @click="submitDrill">
            Ghi nhận diễn tập
          </UButton>
        </UCard>
      </div>

      <UCard :ui="{ body: 'p-0 sm:p-0' }">
        <div class="px-4 py-3">
          <h2 class="text-lg font-semibold tracking-tight">Các lần sao lưu gần đây</h2>
        </div>
        <UAlert
          v-if="runsError"
          class="mx-4 mb-4"
          color="error"
          variant="subtle"
          title="Không tải được danh sách sao lưu"
          :description="runsError"
        />
        <div class="overflow-x-auto">
          <table class="w-full text-left text-sm">
            <thead>
              <tr class="border-y border-neutral-200 dark:border-neutral-800">
                <th class="px-4 py-2 font-medium">Kết thúc</th>
                <th class="px-4 py-2 font-medium">Kết quả</th>
                <th class="px-4 py-2 font-medium">Dung lượng</th>
                <th class="px-4 py-2 font-medium">Schema</th>
                <th class="px-4 py-2 font-medium">Nhãn nơi lưu</th>
                <th class="px-4 py-2 font-medium">Lỗi</th>
              </tr>
            </thead>
            <tbody>
              <tr v-if="runs.length === 0">
                <td
                  colspan="6"
                  class="px-4 py-8 text-center text-neutral-500 dark:text-neutral-400"
                >
                  Chưa có lần sao lưu nào được ghi nhận.
                </td>
              </tr>
              <tr
                v-for="run in runs"
                :key="run.id"
                class="border-b border-neutral-100 dark:border-neutral-900"
              >
                <td class="px-4 py-3">{{ formatDateTime(run.finishedAt) }}</td>
                <td class="px-4 py-3">
                  <UBadge :color="statusColor(run.status)" variant="subtle">
                    {{ STATUS_LABELS[run.status] ?? run.status }}
                  </UBadge>
                </td>
                <td class="px-4 py-3">{{ formatSize(run.sizeBytes) }}</td>
                <td class="px-4 py-3">{{ run.schemaVersion ?? '—' }}</td>
                <td class="px-4 py-3">{{ run.storageLabel ?? '—' }}</td>
                <td class="px-4 py-3">{{ run.errorSummary ?? '—' }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div
          v-if="runsTotal > runsPerPage"
          class="flex justify-end border-t border-neutral-200 px-4 py-3 dark:border-neutral-800"
        >
          <UPagination
            v-model:page="runsPage"
            :total="runsTotal"
            :items-per-page="runsPerPage"
          />
        </div>
      </UCard>
    </template>
  </div>
</template>
