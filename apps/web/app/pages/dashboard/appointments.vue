<script setup lang="ts">
import type {
  AdminUser,
  AppointmentSummary,
  Campus,
  ConsultationAppointment,
  CrmLead,
} from '@lms/api-client';

// Consultation and trial-lesson appointments (phase
// 5, feature 74): admissions staff book consultations
// and trial lessons, optionally linked to a CRM lead
// and campus, confirm them with the family, and
// record completion with an outcome, no-show or
// cancellation. A teacher reads only appointments
// assigned to them. No reminder is sent from here;
// the backend stays the gate (permissions, staff
// overlap, lifecycle).
const api = useApi();
const toast = useToast();

const STATUS_LABELS: Record<string, string> = {
  scheduled: 'Đã đặt lịch',
  confirmed: 'Đã xác nhận',
  completed: 'Đã hoàn thành',
  no_show: 'Không đến',
  cancelled: 'Đã huỷ',
};
const KIND_LABELS: Record<string, string> = {
  consultation: 'Tư vấn',
  trial_lesson: 'Học thử',
};
const CHANNEL_LABELS: Record<string, string> = {
  in_person: 'Trực tiếp',
  online: 'Trực tuyến',
  phone: 'Điện thoại',
};
const OUTCOME_LABELS: Record<string, string> = {
  enrolled: 'Đã ghi danh',
  follow_up: 'Cần chăm sóc tiếp',
  not_interested: 'Không quan tâm',
  other: 'Khác',
};

const summary = ref<AppointmentSummary | null>(null);
const appointments = ref<ConsultationAppointment[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const loading = ref(true);
const loadError = ref<string | null>(null);
const busy = ref<string | null>(null);
const search = ref('');
const statusFilter = ref('all');
const kindFilter = ref('all');

const staffOptions = ref<{ label: string; value: string }[]>([]);
const leadOptions = ref<{ label: string; value: string }[]>([]);
const campusOptions = ref<{ label: string; value: string }[]>([]);

const editingId = ref<string | null>(null);
const formLeadId = ref('');
const formCampusId = ref('');
const formStaffId = ref('');
const formKind = ref('consultation');
const formChannel = ref('in_person');
const formContactName = ref('');
const formPhone = ref('');
const formEmail = ref('');
const formLearnerName = ref('');
const formInterest = ref('');
const formLocation = ref('');
const formNote = ref('');
const formStart = ref('');
const formEnd = ref('');

const selected = ref<ConsultationAppointment | null>(null);
const outcome = ref('follow_up');
const outcomeNote = ref('');
const cancelReason = ref('');

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    dateStyle: 'short',
    timeStyle: 'short',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

// datetime-local value in Asia/Ho_Chi_Minh for editing.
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
  return `${localValue}:00+07:00`;
}

async function loadSummary() {
  try {
    summary.value = await api.get<AppointmentSummary>(
      '/api/v1/appointments/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function load() {
  loading.value = true;
  loadError.value = null;
  const params = new URLSearchParams({
    page: String(page.value),
    perPage: String(perPage.value),
  });
  if (search.value.trim()) params.set('search', search.value.trim());
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (kindFilter.value !== 'all') params.set('kind', kindFilter.value);
  try {
    const result = await api.getPage<ConsultationAppointment>(
      `/api/v1/appointments?${params}`,
    );
    appointments.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
    if (selected.value) {
      selected.value =
        result.items.find((item) => item.id === selected.value?.id) ??
        selected.value;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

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
    leadOptions.value = leads.items.map((lead) => ({
      label: lead.contactName,
      value: lead.id,
    }));
  } catch {
    leadOptions.value = [];
  }
  try {
    const campuses = await api.getPage<Campus>(
      '/api/v1/campuses?page=1&perPage=100',
    );
    campusOptions.value = campuses.items.map((campus) => ({
      label: campus.name,
      value: campus.id,
    }));
  } catch {
    campusOptions.value = [];
  }
}

async function reloadAll() {
  await Promise.all([load(), loadSummary()]);
}

function resetForm() {
  editingId.value = null;
  formLeadId.value = '';
  formCampusId.value = '';
  formStaffId.value = '';
  formKind.value = 'consultation';
  formChannel.value = 'in_person';
  formContactName.value = '';
  formPhone.value = '';
  formEmail.value = '';
  formLearnerName.value = '';
  formInterest.value = '';
  formLocation.value = '';
  formNote.value = '';
  formStart.value = '';
  formEnd.value = '';
}

function editAppointment(appointment: ConsultationAppointment) {
  editingId.value = appointment.id;
  formLeadId.value = appointment.leadId ?? '';
  formCampusId.value = appointment.campusId ?? '';
  formStaffId.value = appointment.staffUserId;
  formKind.value = appointment.kind;
  formChannel.value = appointment.channel;
  formContactName.value = appointment.contactName;
  formPhone.value = appointment.phone ?? '';
  formEmail.value = appointment.email ?? '';
  formLearnerName.value = appointment.learnerName ?? '';
  formInterest.value = appointment.interestText ?? '';
  formLocation.value = appointment.locationNote ?? '';
  formNote.value = appointment.note ?? '';
  formStart.value = toLocalInput(appointment.scheduledStart);
  formEnd.value = toLocalInput(appointment.scheduledEnd);
}

async function saveAppointment() {
  if (
    !formStaffId.value ||
    !formContactName.value.trim() ||
    !formStart.value ||
    !formEnd.value
  ) {
    toast.add({
      title: 'Chọn người phụ trách, nhập người liên hệ và thời gian hẹn trước.',
      color: 'error',
    });
    return;
  }
  if (!formPhone.value.trim() && !formEmail.value.trim()) {
    toast.add({
      title: 'Nhập số điện thoại hoặc email để trung tâm liên hệ được.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save';
  const body = {
    leadId: formLeadId.value || undefined,
    campusId: formCampusId.value || undefined,
    staffUserId: formStaffId.value,
    kind: formKind.value,
    channel: formChannel.value,
    contactName: formContactName.value.trim(),
    phone: formPhone.value.trim() || undefined,
    email: formEmail.value.trim() || undefined,
    learnerName: formLearnerName.value.trim() || undefined,
    interestText: formInterest.value.trim() || undefined,
    locationNote: formLocation.value.trim() || undefined,
    note: formNote.value.trim() || undefined,
    scheduledStart: toRfc3339(formStart.value),
    scheduledEnd: toRfc3339(formEnd.value),
  };
  try {
    if (editingId.value) {
      await api.put<ConsultationAppointment>(
        `/api/v1/appointments/${editingId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật lịch hẹn.', color: 'success' });
    } else {
      const created = await api.post<ConsultationAppointment>(
        '/api/v1/appointments',
        body,
      );
      toast.add({ title: 'Đã đặt lịch hẹn.', color: 'success' });
      selected.value = created;
    }
    resetForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeAppointment(appointment: ConsultationAppointment) {
  busy.value = `remove-${appointment.id}`;
  try {
    await api.delete(`/api/v1/appointments/${appointment.id}`);
    toast.add({ title: 'Đã xoá lịch hẹn đã huỷ.', color: 'success' });
    if (selected.value?.id === appointment.id) selected.value = null;
    if (editingId.value === appointment.id) resetForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function runAction(action: string, successTitle: string) {
  if (!selected.value) return;
  if (action === 'cancel' && !cancelReason.value.trim()) {
    toast.add({ title: 'Nhập lý do huỷ lịch trước.', color: 'error' });
    return;
  }
  busy.value = action;
  const body =
    action === 'complete'
      ? {
          outcome: outcome.value,
          outcomeNote: outcomeNote.value.trim() || undefined,
        }
      : action === 'no-show'
        ? { outcomeNote: outcomeNote.value.trim() || undefined }
        : action === 'cancel'
          ? { reason: cancelReason.value.trim() }
          : {};
  try {
    selected.value = await api.post<ConsultationAppointment>(
      `/api/v1/appointments/${selected.value.id}/${action}`,
      body,
    );
    toast.add({ title: successTitle, color: 'success' });
    outcomeNote.value = '';
    cancelReason.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([page, perPage, statusFilter, kindFilter], load);
onMounted(async () => {
  await Promise.all([load(), loadSummary(), loadOptions()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Lịch hẹn tư vấn / học thử</h1>
      <p class="text-sm text-muted">
        Đặt lịch tư vấn và học thử cho phụ huynh/học viên, gắn lead CRM và
        cơ sở, phân công người phụ trách (chặn trùng giờ), xác nhận với gia
        đình, ghi kết quả sau buổi hẹn. Trang này không tự gửi nhắc lịch và
        không tự ghi danh học viên.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tổng lịch hẹn</p>
        <p class="text-2xl font-bold">{{ summary.total }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã đặt / Đã xác nhận</p>
        <p class="text-2xl font-bold">
          {{ summary.scheduled }} / {{ summary.confirmed }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hoàn thành / Không đến</p>
        <p class="text-2xl font-bold">
          {{ summary.completed }} / {{ summary.noShow }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Sắp tới / Quá giờ chưa xử lý</p>
        <p class="text-2xl font-bold">
          {{ summary.upcoming }} /
          <span :class="summary.overdue ? 'text-error' : ''">
            {{ summary.overdue }}
          </span>
        </p>
      </div>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      :title="loadError"
      :actions="[{ label: 'Thử lại', onClick: load }]"
    />

    <section class="space-y-3">
      <h2 class="font-semibold">
        {{ editingId ? 'Sửa / dời lịch hẹn' : 'Đặt lịch hẹn' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Loại lịch hẹn">
          <USelect
            v-model="formKind"
            :items="
              Object.entries(KIND_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-36"
          />
        </UFormField>
        <UFormField label="Hình thức">
          <USelect
            v-model="formChannel"
            :items="
              Object.entries(CHANNEL_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-36"
          />
        </UFormField>
        <UFormField label="Người phụ trách">
          <USelect
            v-model="formStaffId"
            :items="staffOptions"
            class="w-52"
            placeholder="Chọn nhân viên"
          />
        </UFormField>
        <UFormField label="Lead CRM (tuỳ chọn)">
          <USelect
            v-model="formLeadId"
            :items="[{ label: 'Không gắn lead', value: '' }, ...leadOptions]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Cơ sở (tuỳ chọn)">
          <USelect
            v-model="formCampusId"
            :items="[
              { label: 'Không chọn cơ sở', value: '' },
              ...campusOptions,
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Người liên hệ">
          <UInput v-model="formContactName" class="w-52" />
        </UFormField>
        <UFormField label="Số điện thoại">
          <UInput v-model="formPhone" class="w-40" />
        </UFormField>
        <UFormField label="Email">
          <UInput v-model="formEmail" class="w-52" />
        </UFormField>
        <UFormField label="Học viên (tuỳ chọn)">
          <UInput v-model="formLearnerName" class="w-44" />
        </UFormField>
        <UFormField label="Quan tâm">
          <UInput v-model="formInterest" class="w-44" />
        </UFormField>
        <UFormField label="Bắt đầu">
          <UInput v-model="formStart" type="datetime-local" class="w-56" />
        </UFormField>
        <UFormField label="Kết thúc">
          <UInput v-model="formEnd" type="datetime-local" class="w-56" />
        </UFormField>
        <UFormField label="Địa điểm / liên kết">
          <UInput v-model="formLocation" class="w-56" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNote" class="w-64" />
        </UFormField>
        <UButton
          icon="i-lucide-calendar-plus"
          :loading="busy === 'save'"
          @click="saveAppointment"
        >
          {{ editingId ? 'Lưu thay đổi' : 'Đặt lịch hẹn' }}
        </UButton>
        <UButton v-if="editingId" variant="soft" @click="resetForm">
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tìm người liên hệ / học viên / SĐT / email">
        <UInput v-model="search" class="w-72" @keyup.enter="load" />
      </UFormField>
      <UFormField label="Trạng thái">
        <USelect
          v-model="statusFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
              label,
              value,
            })),
          ]"
          class="w-44"
        />
      </UFormField>
      <UFormField label="Loại">
        <USelect
          v-model="kindFilter"
          :items="[
            { label: 'Tất cả', value: 'all' },
            ...Object.entries(KIND_LABELS).map(([value, label]) => ({
              label,
              value,
            })),
          ]"
          class="w-36"
        />
      </UFormField>
      <UButton icon="i-lucide-search" variant="soft" @click="load">Tìm</UButton>
      <USelect
        v-model="perPage"
        :items="[20, 50, 100]"
        class="w-24"
        aria-label="Số dòng mỗi trang"
      />
    </div>

    <div v-if="loading" class="space-y-3">
      <USkeleton class="h-64 w-full" />
    </div>
    <div
      v-else-if="!appointments.length"
      class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
    >
      Chưa có lịch hẹn nào khớp bộ lọc.
    </div>
    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full text-sm">
        <thead class="bg-muted/50 text-left">
          <tr>
            <th class="px-4 py-3">Thời gian</th>
            <th class="px-4 py-3">Người liên hệ · Học viên</th>
            <th class="px-4 py-3">Loại · Hình thức</th>
            <th class="px-4 py-3">Người phụ trách</th>
            <th class="px-4 py-3">Trạng thái</th>
            <th class="px-4 py-3 text-right">Thao tác</th>
          </tr>
        </thead>
        <tbody>
          <tr
            v-for="appointment in appointments"
            :key="appointment.id"
            class="border-t"
            :class="selected?.id === appointment.id ? 'bg-muted/30' : ''"
          >
            <td class="px-4 py-3 font-medium">
              {{ formatDateTime(appointment.scheduledStart) }}
              <span class="block text-xs font-normal text-muted">
                đến {{ formatDateTime(appointment.scheduledEnd) }}
                <template v-if="appointment.rescheduleCount">
                  · đã dời {{ appointment.rescheduleCount }} lần
                </template>
              </span>
            </td>
            <td class="px-4 py-3">
              {{ appointment.contactName }}
              <span
                v-if="appointment.learnerName"
                class="block text-xs text-muted"
              >
                Học viên: {{ appointment.learnerName }}
              </span>
              <span class="block text-xs text-muted">
                {{ appointment.phone ?? appointment.email ?? '' }}
              </span>
            </td>
            <td class="px-4 py-3">
              {{ KIND_LABELS[appointment.kind] ?? appointment.kind }} ·
              {{ CHANNEL_LABELS[appointment.channel] ?? appointment.channel }}
              <span v-if="appointment.campusName" class="block text-xs text-muted">
                {{ appointment.campusName }}
              </span>
            </td>
            <td class="px-4 py-3">{{ appointment.staffName ?? '—' }}</td>
            <td class="px-4 py-3">
              {{ STATUS_LABELS[appointment.status] ?? appointment.status }}
              <span v-if="appointment.outcome" class="block text-xs text-muted">
                {{ OUTCOME_LABELS[appointment.outcome] ?? appointment.outcome }}
              </span>
            </td>
            <td class="px-4 py-3">
              <div class="flex justify-end gap-2">
                <UButton
                  size="sm"
                  icon="i-lucide-calendar-check"
                  @click="selected = appointment"
                >
                  Xử lý
                </UButton>
                <UButton
                  v-if="['scheduled', 'confirmed'].includes(appointment.status)"
                  size="sm"
                  variant="soft"
                  icon="i-lucide-pencil"
                  @click="editAppointment(appointment)"
                >
                  Sửa / dời lịch
                </UButton>
                <UButton
                  v-if="appointment.status === 'cancelled'"
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-trash-2"
                  :loading="busy === `remove-${appointment.id}`"
                  @click="removeAppointment(appointment)"
                >
                  Xoá
                </UButton>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <UPagination
      v-if="total > perPage"
      v-model:page="page"
      :total="total"
      :items-per-page="perPage"
    />

    <section v-if="selected" class="space-y-4 rounded-lg border p-4">
      <div>
        <h2 class="font-semibold">
          {{ KIND_LABELS[selected.kind] ?? selected.kind }} ·
          {{ selected.contactName }} —
          {{ STATUS_LABELS[selected.status] ?? selected.status }}
        </h2>
        <p class="text-sm text-muted">
          {{ formatDateTime(selected.scheduledStart) }} đến
          {{ formatDateTime(selected.scheduledEnd) }}
          <span v-if="selected.staffName">
            · Phụ trách: {{ selected.staffName }}
          </span>
          <span v-if="selected.leadContactName">
            · Lead: {{ selected.leadContactName }}
          </span>
          <span v-if="selected.interestText">
            · Quan tâm: {{ selected.interestText }}
          </span>
          <span v-if="selected.locationNote">
            · {{ selected.locationNote }}
          </span>
          <span v-if="selected.outcome">
            · Kết quả:
            {{ OUTCOME_LABELS[selected.outcome] ?? selected.outcome }}
          </span>
          <span v-if="selected.outcomeNote">
            · {{ selected.outcomeNote }}
          </span>
          <span v-if="selected.cancelReason">
            · Lý do huỷ: {{ selected.cancelReason }}
          </span>
        </p>
      </div>

      <div
        v-if="['scheduled', 'confirmed'].includes(selected.status)"
        class="flex flex-wrap items-end gap-3"
      >
        <UButton
          v-if="selected.status === 'scheduled'"
          icon="i-lucide-badge-check"
          :loading="busy === 'confirm'"
          @click="runAction('confirm', 'Đã xác nhận lịch hẹn với gia đình.')"
        >
          Xác nhận với gia đình
        </UButton>
        <UFormField label="Kết quả buổi hẹn">
          <USelect
            v-model="outcome"
            :items="
              Object.entries(OUTCOME_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-48"
          />
        </UFormField>
        <UFormField label="Ghi chú kết quả">
          <UInput v-model="outcomeNote" class="w-80" />
        </UFormField>
        <UButton
          icon="i-lucide-check"
          :loading="busy === 'complete'"
          @click="runAction('complete', 'Đã ghi kết quả buổi hẹn.')"
        >
          Hoàn thành
        </UButton>
        <UButton
          variant="soft"
          icon="i-lucide-user-x"
          :loading="busy === 'no-show'"
          @click="runAction('no-show', 'Đã ghi nhận gia đình không đến.')"
        >
          Không đến
        </UButton>
        <UFormField label="Lý do huỷ (bắt buộc khi huỷ)">
          <UInput v-model="cancelReason" class="w-72" />
        </UFormField>
        <UButton
          color="error"
          variant="soft"
          icon="i-lucide-ban"
          :loading="busy === 'cancel'"
          @click="runAction('cancel', 'Đã huỷ lịch hẹn.')"
        >
          Huỷ lịch hẹn
        </UButton>
      </div>
    </section>
  </div>
</template>
