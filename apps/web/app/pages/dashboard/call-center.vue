<script setup lang="ts">
import type {
  AdminUser,
  CallCenterSummary,
  CallLog,
  CallRecording,
  ConsultationAppointment,
  CrmLead,
} from '@lms/api-client';

// Call center and consultation recording
// registry (feature 73): per-center inbound and
// outbound consultation call logs with a
// logged/follow_up/closed lifecycle, callback
// times, phone numbers kept only as last four
// digits plus a hash, and recording references
// with SHA-256 hashes and retention purge. No
// telephone exchange is connected, no call is
// placed, no message is sent and no recording
// file is stored; staff log each call by hand.
// The backend stays the gate (permissions,
// lifecycle, retention).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER') ||
    auth.roles.includes('CLASS_COORDINATOR'),
);

const DIRECTION_LABELS: Record<string, string> = {
  inbound: 'Gọi vào',
  outbound: 'Gọi ra',
};
const PURPOSE_LABELS: Record<string, string> = {
  admissions: 'Tuyển sinh',
  course_info: 'Thông tin khoá học',
  tuition: 'Học phí',
  schedule: 'Lịch học',
  complaint: 'Khiếu nại',
  other: 'Khác',
};
const OUTCOME_LABELS: Record<string, string> = {
  connected: 'Đã trao đổi',
  no_answer: 'Không nghe máy',
  busy: 'Máy bận',
  wrong_number: 'Sai số',
  callback_requested: 'Hẹn gọi lại',
  other: 'Khác',
};
const STATUS_LABELS: Record<string, string> = {
  logged: 'Đã ghi',
  follow_up: 'Chờ gọi lại',
  closed: 'Đã đóng',
};
const RECORDING_STATUS_LABELS: Record<string, string> = {
  active: 'Đang lưu',
  purged: 'Đã xoá tham chiếu',
};

const summary = ref<CallCenterSummary | null>(null);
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

const calls = useTable<CallLog>();
const callRecordings = useTable<CallRecording>();
const recordings = useTable<CallRecording>();
const phoneSearch = ref('');
const appliedPhoneSearch = ref('');
const retentionDueOnly = ref(false);

const staffOptions = ref<{ label: string; value: string }[]>([]);
const leadOptions = ref<{ label: string; value: string }[]>([]);
const appointmentOptions = ref<{ label: string; value: string }[]>([]);

const callDirection = ref('inbound');
const callPurpose = ref('admissions');
const callContactName = ref('');
const callPhoneNumber = ref('');
const callStaffId = ref('');
const callLeadId = ref('');
const callAppointmentId = ref('');
const callStartedAt = ref('');
const callDurationSeconds = ref('0');
const callOutcome = ref('connected');
const callCallbackAt = ref('');
const callNote = ref('');
const editingCallId = ref<string | null>(null);

const selectedCallId = ref('');
const recordingReference = ref('');
const recordingHash = ref('');
const recordingDurationSeconds = ref('');
const recordingRetentionUntil = ref('');
const editingRecordingId = ref<string | null>(null);

const actionCallbackAt = ref('');
const actionNote = ref('');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function formatDate(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(`${value}T00:00:00`);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleDateString('vi-VN');
}

function formatDuration(seconds: number): string {
  if (seconds < 60) return `${seconds} giây`;
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return rest ? `${minutes} phút ${rest} giây` : `${minutes} phút`;
}

function shortHash(value?: string | null): string {
  if (!value) return '—';
  return `SHA-256 ${value.slice(0, 12)}…`;
}

// datetime-local value in Asia/Ho_Chi_Minh for
// editing, the same approach as appointments.
function toLocalInput(value: string): string {
  const parts = new Intl.DateTimeFormat('en-CA', {
    timeZone: 'Asia/Ho_Chi_Minh',
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
  }).formatToParts(new Date(value));
  const part = (type: string) =>
    parts.find((item) => item.type === type)?.value ?? '00';
  const hour = part('hour') === '24' ? '00' : part('hour');
  return `${part('year')}-${part('month')}-${part('day')}T${hour}:${part('minute')}`;
}

function toRfc3339(localValue: string): string {
  return localValue ? `${localValue}:00+07:00` : '';
}

async function loadSummary() {
  try {
    summary.value = await api.get<CallCenterSummary>(
      '/api/v1/call-center/summary',
    );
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

const loadCalls = () =>
  loadTable(calls, '/api/v1/call-center/calls', {
    ...(calls.status.value === 'all'
      ? {}
      : { status: calls.status.value }),
    ...(appliedPhoneSearch.value
      ? { phoneLast4: appliedPhoneSearch.value }
      : {}),
  });

async function loadCallRecordings() {
  if (!selectedCallId.value) {
    callRecordings.items.value = [];
    callRecordings.total.value = 0;
    callRecordings.loading.value = false;
    callRecordings.error.value = null;
    return;
  }
  await loadTable(
    callRecordings,
    `/api/v1/call-center/calls/${selectedCallId.value}/recordings`,
  );
}

const loadRecordings = () =>
  loadTable(recordings, '/api/v1/call-center/recordings', {
    ...(recordings.status.value === 'all'
      ? {}
      : { status: recordings.status.value }),
    ...(retentionDueOnly.value ? { retentionDue: 'true' } : {}),
  });

async function loadOptions() {
  const staffRoles = [
    'SUPER_ADMIN',
    'ACADEMIC_MANAGER',
    'CLASS_COORDINATOR',
    'TEACHER',
  ];
  try {
    const pages = await Promise.all(
      staffRoles.map((role) =>
        api.getPage<AdminUser>(
          `/api/v1/admin/users?page=1&perPage=100&role=${role}&status=active`,
        ),
      ),
    );
    const seen = new Map<string, string>();
    for (const result of pages) {
      for (const user of result.items) seen.set(user.id, user.fullName);
    }
    staffOptions.value = [...seen.entries()].map(([value, label]) => ({
      label,
      value,
    }));
  } catch {
    staffOptions.value = [];
  }
  try {
    const leads = await api.getPage<CrmLead>(
      '/api/v1/coordinator/crm-leads?page=1&perPage=100',
    );
    leadOptions.value = [
      { label: 'Không liên kết lead', value: '' },
      ...leads.items.map((lead) => ({
        label: lead.contactName,
        value: lead.id,
      })),
    ];
  } catch {
    leadOptions.value = [{ label: 'Không liên kết lead', value: '' }];
  }
  try {
    const appointments = await api.getPage<ConsultationAppointment>(
      '/api/v1/appointments?page=1&perPage=100',
    );
    appointmentOptions.value = [
      { label: 'Không liên kết lịch hẹn', value: '' },
      ...appointments.items.map((appointment) => ({
        label: `${appointment.contactName} · ${formatDateTime(appointment.scheduledStart)}`,
        value: appointment.id,
      })),
    ];
  } catch {
    appointmentOptions.value = [
      { label: 'Không liên kết lịch hẹn', value: '' },
    ];
  }
}

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadCalls(),
    loadCallRecordings(),
    loadRecordings(),
  ]);
  if (!selectedCallId.value && calls.items.value.length) {
    selectedCallId.value = calls.items.value[0]?.id ?? '';
    await loadCallRecordings();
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

function resetCallForm() {
  editingCallId.value = null;
  callDirection.value = 'inbound';
  callPurpose.value = 'admissions';
  callContactName.value = '';
  callPhoneNumber.value = '';
  callStaffId.value = '';
  callLeadId.value = '';
  callAppointmentId.value = '';
  callStartedAt.value = toLocalInput(new Date().toISOString());
  callDurationSeconds.value = '0';
  callOutcome.value = 'connected';
  callCallbackAt.value = '';
  callNote.value = '';
}

function editCall(call: CallLog) {
  editingCallId.value = call.id;
  callDirection.value = call.direction;
  callPurpose.value = call.purpose;
  callContactName.value = call.contactName ?? '';
  // The full number is never stored, so the
  // field stays blank: leaving it blank keeps
  // the stored tail and hash.
  callPhoneNumber.value = '';
  callStaffId.value = call.staffUserId;
  callLeadId.value = call.leadId ?? '';
  callAppointmentId.value = call.appointmentId ?? '';
  callStartedAt.value = toLocalInput(call.startedAt);
  callDurationSeconds.value = String(call.durationSeconds);
  callOutcome.value = call.outcome;
  callCallbackAt.value = call.callbackAt
    ? toLocalInput(call.callbackAt)
    : '';
  callNote.value = call.note ?? '';
}

const saveCall = () =>
  run(
    'save-call',
    async () => {
      const body = {
        leadId: callLeadId.value || undefined,
        appointmentId: callAppointmentId.value || undefined,
        direction: callDirection.value,
        purpose: callPurpose.value,
        contactName: callContactName.value.trim() || undefined,
        phoneNumber: callPhoneNumber.value.trim() || undefined,
        staffUserId: callStaffId.value,
        startedAt: toRfc3339(callStartedAt.value),
        durationSeconds: Number(callDurationSeconds.value || 0),
        outcome: callOutcome.value,
        callbackAt: callCallbackAt.value
          ? toRfc3339(callCallbackAt.value)
          : undefined,
        note: callNote.value.trim() || undefined,
      };
      if (editingCallId.value) {
        await api.put<CallLog>(
          `/api/v1/call-center/calls/${editingCallId.value}`,
          body,
        );
      } else {
        const created = await api.post<CallLog>(
          '/api/v1/call-center/calls',
          body,
        );
        selectedCallId.value = created.id;
      }
      resetCallForm();
    },
    'Đã lưu nhật ký cuộc gọi.',
  );

const callAction = (call: CallLog, action: string) =>
  run(
    `${action}-call-${call.id}`,
    async () => {
      if (action === 'delete') {
        await api.delete<CallLog>(`/api/v1/call-center/calls/${call.id}`);
      } else if (action === 'follow-up') {
        await api.post<CallLog>(
          `/api/v1/call-center/calls/${call.id}/follow-up`,
          {
            callbackAt: toRfc3339(actionCallbackAt.value),
            note: actionNote.value.trim() || undefined,
          },
        );
      } else if (action === 'close') {
        await api.post<CallLog>(`/api/v1/call-center/calls/${call.id}/close`, {
          note: actionNote.value.trim() || undefined,
        });
      } else if (action === 'reopen') {
        await api.post<CallLog>(
          `/api/v1/call-center/calls/${call.id}/reopen`,
          {
            callbackAt: actionCallbackAt.value
              ? toRfc3339(actionCallbackAt.value)
              : undefined,
          },
        );
      }
      actionNote.value = '';
    },
    'Đã cập nhật cuộc gọi.',
  );

function resetRecordingForm() {
  editingRecordingId.value = null;
  recordingReference.value = '';
  recordingHash.value = '';
  recordingDurationSeconds.value = '';
  recordingRetentionUntil.value = '';
}

function editRecording(recording: CallRecording) {
  editingRecordingId.value = recording.id;
  recordingReference.value = recording.recordingReference ?? '';
  recordingHash.value = recording.recordingHashSha256;
  recordingDurationSeconds.value =
    recording.durationSeconds == null
      ? ''
      : String(recording.durationSeconds);
  recordingRetentionUntil.value = recording.retentionUntil;
}

const saveRecording = () =>
  run(
    'save-recording',
    async () => {
      const body = {
        recordingReference: recordingReference.value.trim(),
        recordingHashSha256: recordingHash.value.trim(),
        durationSeconds: recordingDurationSeconds.value
          ? Number(recordingDurationSeconds.value)
          : undefined,
        retentionUntil: recordingRetentionUntil.value,
      };
      if (editingRecordingId.value) {
        await api.put<CallRecording>(
          `/api/v1/call-center/recordings/${editingRecordingId.value}`,
          body,
        );
      } else {
        await api.post<CallRecording>(
          `/api/v1/call-center/calls/${selectedCallId.value}/recordings`,
          body,
        );
      }
      resetRecordingForm();
    },
    'Đã lưu tham chiếu ghi âm.',
  );

const purgeRecording = (recording: CallRecording) =>
  run(
    `purge-recording-${recording.id}`,
    async () => {
      await api.post<CallRecording>(
        `/api/v1/call-center/recordings/${recording.id}/purge`,
        {},
      );
    },
    'Đã xoá tham chiếu ghi âm quá hạn lưu.',
  );

function applyPhoneSearch() {
  appliedPhoneSearch.value = phoneSearch.value.trim();
  calls.page.value = 1;
  void loadCalls();
}

watch([calls.page, calls.perPage, calls.status], loadCalls);
watch(
  [callRecordings.page, callRecordings.perPage, selectedCallId],
  loadCallRecordings,
);
watch(
  [recordings.page, recordings.perPage, recordings.status, retentionDueOnly],
  loadRecordings,
);
onMounted(async () => {
  resetCallForm();
  await loadOptions();
  await reloadAll();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Tổng đài · Ghi âm tư vấn</h1>
      <p class="text-sm text-muted">
        Sổ cuộc gọi tư vấn theo trung tâm: gọi vào/gọi ra, mục đích, kết quả,
        thời lượng, nhân viên phụ trách, hẹn gọi lại và tham chiếu ghi âm kèm
        mã băm SHA-256 + hạn lưu (chỉ lưu tham chiếu + mã băm, không lưu tệp
        ghi âm). Số điện thoại chỉ lưu 4 số cuối kèm mã băm, không lưu số đầy
        đủ. Trang này không nối tổng đài, không tự gọi ra, không gửi tin nhắn
        và không ghi âm; nhân viên ghi nhật ký thủ công. Lead CRM và lịch hẹn
        tư vấn vẫn ở trang riêng, cuộc gọi chỉ liên kết tới chúng.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Chờ gọi lại / Tổng số cuộc gọi</p>
        <p class="text-2xl font-bold">
          {{ summary.callsFollowUp }} / {{ summary.callsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Gọi vào {{ summary.callsInbound }} · gọi ra
          {{ summary.callsOutbound }} · quá hẹn gọi lại
          {{ summary.callbacksOverdue }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã đóng</p>
        <p class="text-2xl font-bold">{{ summary.callsClosed }}</p>
        <span class="block text-xs text-muted">
          Mới ghi {{ summary.callsLogged }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tổng thời lượng gọi</p>
        <p class="text-2xl font-bold">
          {{ formatDuration(summary.durationSecondsTotal) }}
        </p>
        <span class="block text-xs text-muted">Trên mọi cuộc gọi đã ghi</span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Ghi âm đang lưu</p>
        <p class="text-2xl font-bold">{{ summary.recordingsActive }}</p>
        <span class="block text-xs text-muted">
          Quá hạn lưu {{ summary.recordingsRetentionDue }} · đã xoá tham chiếu
          {{ summary.recordingsPurged }} / tổng
          {{ summary.recordingsTotal }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Nhật ký cuộc gọi</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Hướng gọi">
          <USelect
            v-model="callDirection"
            :items="Object.entries(DIRECTION_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-36"
          />
        </UFormField>
        <UFormField label="Mục đích">
          <USelect
            v-model="callPurpose"
            :items="Object.entries(PURPOSE_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Tên người liên hệ">
          <UInput
            v-model="callContactName"
            class="w-56"
            placeholder="Ví dụ: Nguyễn Văn A"
          />
        </UFormField>
        <UFormField
          :label="
            editingCallId
              ? 'Số điện thoại (để trống giữ số cũ)'
              : 'Số điện thoại'
          "
        >
          <UInput
            v-model="callPhoneNumber"
            class="w-48"
            placeholder="Ví dụ: 0901 234 567"
          />
        </UFormField>
        <UFormField label="Nhân viên phụ trách">
          <USelect
            v-model="callStaffId"
            :items="staffOptions"
            class="w-56"
            placeholder="Chọn nhân viên"
          />
        </UFormField>
        <UFormField label="Lead CRM (tuỳ chọn)">
          <USelect v-model="callLeadId" :items="leadOptions" class="w-56" />
        </UFormField>
        <UFormField label="Lịch hẹn (tuỳ chọn)">
          <USelect
            v-model="callAppointmentId"
            :items="appointmentOptions"
            class="w-64"
          />
        </UFormField>
        <UFormField label="Bắt đầu lúc">
          <UInput v-model="callStartedAt" type="datetime-local" class="w-56" />
        </UFormField>
        <UFormField label="Thời lượng (giây)">
          <UInput v-model="callDurationSeconds" type="number" class="w-32" />
        </UFormField>
        <UFormField label="Kết quả">
          <USelect
            v-model="callOutcome"
            :items="Object.entries(OUTCOME_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Hẹn gọi lại (tuỳ chọn)">
          <UInput v-model="callCallbackAt" type="datetime-local" class="w-56" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput
            v-model="callNote"
            class="w-64"
            placeholder="Nội dung trao đổi ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-phone-call"
          :loading="busy === 'save-call'"
          @click="saveCall"
        >
          {{ editingCallId ? 'Lưu cuộc gọi' : 'Ghi cuộc gọi' }}
        </UButton>
        <UButton
          v-if="editingCallId"
          variant="soft"
          color="neutral"
          @click="resetCallForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Hẹn gọi lại (khi bấm Chờ gọi lại/Mở lại)">
          <UInput
            v-model="actionCallbackAt"
            type="datetime-local"
            class="w-56"
          />
        </UFormField>
        <UFormField label="Ghi chú (khi bấm Chờ gọi lại/Đóng)">
          <UInput v-model="actionNote" class="w-64" placeholder="Tuỳ chọn" />
        </UFormField>
      </div>
      <UAlert
        v-if="calls.error.value"
        color="error"
        variant="soft"
        :title="calls.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadCalls }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái cuộc gọi">
          <USelect
            v-model="calls.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Tìm theo 4 số cuối">
          <UInput
            v-model="phoneSearch"
            class="w-48"
            placeholder="Ví dụ: 4567"
          />
        </UFormField>
        <UButton variant="soft" color="neutral" @click="applyPhoneSearch">
          Tìm
        </UButton>
        <USelect
          v-model="calls.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="calls.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!calls.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có cuộc gọi nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Cuộc gọi</th>
              <th class="px-4 py-3">Kết quả · Hẹn gọi lại</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="call in calls.items.value"
              :key="call.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ DIRECTION_LABELS[call.direction] ?? call.direction }} ·
                {{ call.phoneMasked }}
                <span class="block text-xs font-normal text-muted">
                  {{ PURPOSE_LABELS[call.purpose] ?? call.purpose }}
                  <template v-if="call.contactName">
                    · {{ call.contactName }}
                  </template>
                  <template v-if="call.leadContactName">
                    · lead {{ call.leadContactName }}
                  </template>
                </span>
                <span class="block text-xs font-normal text-muted">
                  {{ formatDateTime(call.startedAt) }} ·
                  {{ formatDuration(call.durationSeconds) }}
                  <template v-if="call.staffName">
                    · phụ trách {{ call.staffName }}
                  </template>
                  · {{ call.recordingsActive }}/{{ call.recordingsTotal }}
                  ghi âm đang lưu
                </span>
                <span
                  v-if="call.note"
                  class="block text-xs font-normal text-muted"
                >
                  {{ call.note }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ OUTCOME_LABELS[call.outcome] ?? call.outcome }}
                <span
                  v-if="call.callbackAt"
                  class="block text-xs text-muted"
                >
                  Hẹn gọi lại {{ formatDateTime(call.callbackAt) }}
                </span>
                <span
                  v-if="call.callbackOverdue"
                  class="block text-xs text-error"
                >
                  Đã quá hẹn gọi lại
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[call.status] ?? call.status }}
                <span
                  v-if="call.closedAt"
                  class="block text-xs text-muted"
                >
                  Đóng lúc {{ formatDateTime(call.closedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="selectedCallId = call.id"
                  >
                    Ghi âm
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="call.status !== 'closed'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editCall(call)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="call.status !== 'closed'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `follow-up-call-${call.id}`"
                      @click="callAction(call, 'follow-up')"
                    >
                      Chờ gọi lại
                    </UButton>
                    <UButton
                      v-if="call.status !== 'closed'"
                      size="xs"
                      variant="soft"
                      color="neutral"
                      :loading="busy === `close-call-${call.id}`"
                      @click="callAction(call, 'close')"
                    >
                      Đóng
                    </UButton>
                    <UButton
                      v-if="call.status === 'closed'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `reopen-call-${call.id}`"
                      @click="callAction(call, 'reopen')"
                    >
                      Mở lại
                    </UButton>
                    <UButton
                      v-if="
                        call.status === 'logged' && !call.recordingsTotal
                      "
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-call-${call.id}`"
                      @click="callAction(call, 'delete')"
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
        v-if="calls.total.value > calls.perPage.value"
        v-model:page="calls.page.value"
        :total="calls.total.value"
        :items-per-page="calls.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Ghi âm của cuộc gọi</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Cuộc gọi">
          <USelect
            v-model="selectedCallId"
            :items="calls.items.value.map((item) => ({ label: `${DIRECTION_LABELS[item.direction] ?? item.direction} · ${item.phoneMasked} · ${formatDateTime(item.startedAt)}`, value: item.id }))"
            class="w-96"
          />
        </UFormField>
        <USelect
          v-model="callRecordings.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Tham chiếu ghi âm">
          <UInput
            v-model="recordingReference"
            class="w-72"
            placeholder="Ví dụ: pbx://rec/2026-12-22/001.wav"
          />
        </UFormField>
        <UFormField label="Mã băm SHA-256 của ghi âm">
          <UInput
            v-model="recordingHash"
            class="w-72"
            placeholder="64 ký tự hex"
          />
        </UFormField>
        <UFormField label="Thời lượng (giây, tuỳ chọn)">
          <UInput
            v-model="recordingDurationSeconds"
            type="number"
            class="w-40"
          />
        </UFormField>
        <UFormField label="Hạn lưu tới">
          <UInput
            v-model="recordingRetentionUntil"
            type="date"
            class="w-44"
          />
        </UFormField>
        <UButton
          icon="i-lucide-file-audio"
          :loading="busy === 'save-recording'"
          :disabled="!selectedCallId && !editingRecordingId"
          @click="saveRecording"
        >
          {{ editingRecordingId ? 'Lưu ghi âm' : 'Đăng ký ghi âm' }}
        </UButton>
        <UButton
          v-if="editingRecordingId"
          variant="soft"
          color="neutral"
          @click="resetRecordingForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="callRecordings.error.value"
        color="error"
        variant="soft"
        :title="callRecordings.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadCallRecordings }]"
      />
      <div v-if="callRecordings.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!callRecordings.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Cuộc gọi này chưa có tham chiếu ghi âm nào.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Tham chiếu ghi âm</th>
              <th class="px-4 py-3">Hạn lưu</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="recording in callRecordings.items.value"
              :key="recording.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ recording.recordingReference ?? 'Đã xoá tham chiếu' }}
                <span class="block text-xs font-normal text-muted">
                  {{ shortHash(recording.recordingHashSha256) }}
                  <template v-if="recording.durationSeconds != null">
                    · {{ formatDuration(recording.durationSeconds) }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ formatDate(recording.retentionUntil) }}
                <span
                  v-if="recording.retentionDue"
                  class="block text-xs text-error"
                >
                  Đã quá hạn lưu, cần xoá tham chiếu
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  RECORDING_STATUS_LABELS[recording.status] ??
                  recording.status
                }}
                <span
                  v-if="recording.purgedAt"
                  class="block text-xs text-muted"
                >
                  Xoá lúc {{ formatDateTime(recording.purgedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="recording.status === 'active'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editRecording(recording)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="recording.retentionDue"
                    size="xs"
                    variant="soft"
                    color="warning"
                    :loading="busy === `purge-recording-${recording.id}`"
                    @click="purgeRecording(recording)"
                  >
                    Xoá tham chiếu
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="callRecordings.total.value > callRecordings.perPage.value"
        v-model:page="callRecordings.page.value"
        :total="callRecordings.total.value"
        :items-per-page="callRecordings.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Mọi ghi âm</h2>
      <UAlert
        v-if="recordings.error.value"
        color="error"
        variant="soft"
        :title="recordings.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRecordings }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái ghi âm">
          <USelect
            v-model="recordings.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(RECORDING_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Chỉ quá hạn lưu">
          <USwitch v-model="retentionDueOnly" />
        </UFormField>
        <USelect
          v-model="recordings.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="recordings.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!recordings.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có ghi âm nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Cuộc gọi · Tham chiếu</th>
              <th class="px-4 py-3">Hạn lưu</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="recording in recordings.items.value"
              :key="recording.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{
                  recording.callDirection
                    ? (DIRECTION_LABELS[recording.callDirection] ??
                      recording.callDirection)
                    : 'Cuộc gọi'
                }}
                · {{ formatDateTime(recording.callStartedAt) }}
                <span class="block text-xs font-normal text-muted">
                  {{ recording.recordingReference ?? 'Đã xoá tham chiếu' }} ·
                  {{ shortHash(recording.recordingHashSha256) }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ formatDate(recording.retentionUntil) }}
                <span
                  v-if="recording.retentionDue"
                  class="block text-xs text-error"
                >
                  Đã quá hạn lưu
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  RECORDING_STATUS_LABELS[recording.status] ??
                  recording.status
                }}
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="recording.status === 'active'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editRecording(recording)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="recording.retentionDue"
                    size="xs"
                    variant="soft"
                    color="warning"
                    :loading="busy === `purge-recording-${recording.id}`"
                    @click="purgeRecording(recording)"
                  >
                    Xoá tham chiếu
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="recordings.total.value > recordings.perPage.value"
        v-model:page="recordings.page.value"
        :total="recordings.total.value"
        :items-per-page="recordings.perPage.value"
      />
    </section>
  </div>
</template>
