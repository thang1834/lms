<script setup lang="ts">
import type { SessionMeeting } from '@lms/api-client';

// Online meeting links and calendar feed (phase 6,
// feature 42): one Zoom / Google Meet / Microsoft Teams
// link per class session, visible only to people tied
// to the session; staff and the session teacher manage
// links, everyone downloads their upcoming meetings as
// an .ics calendar file. The backend stays the gate.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();

const PROVIDER_LABELS: Record<string, string> = {
  zoom: 'Zoom',
  google_meet: 'Google Meet',
  microsoft_teams: 'Microsoft Teams',
  other: 'Khác',
};

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER'].some(
    (role) => auth.roles.includes(role),
  ),
);

const meetings = ref<SessionMeeting[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const loading = ref(true);
const loadError = ref<string | null>(null);
const busy = ref<string | null>(null);
const includePast = ref(false);

const formSessionId = ref('');
const formProvider = ref('google_meet');
const formJoinUrl = ref('');
const formMeetingCode = ref('');
const formPasscode = ref('');
const formNotes = ref('');

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    dateStyle: 'short',
    timeStyle: 'short',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function load() {
  loading.value = true;
  loadError.value = null;
  try {
    const result = await api.getWithMeta<SessionMeeting[]>(
      `/api/v1/meetings?page=${page.value}&perPage=${perPage.value}` +
        `&includePast=${includePast.value}`,
    );
    meetings.value = result.data;
    total.value = result.meta?.total ?? result.data.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function downloadCalendar() {
  busy.value = 'calendar';
  try {
    const blob = await api.getBlob('/api/v1/meetings/calendar.ics');
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = 'lms-meetings.ics';
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    toast.add({ title: 'Đã tải lịch họp (.ics).', color: 'success' });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function saveMeeting() {
  if (!formSessionId.value.trim() || !formJoinUrl.value.trim()) {
    toast.add({
      title: 'Nhập mã buổi học và liên kết tham gia trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save';
  try {
    await api.put<SessionMeeting>(
      `/api/v1/sessions/${formSessionId.value.trim()}/meeting`,
      {
        provider: formProvider.value,
        joinUrl: formJoinUrl.value.trim(),
        meetingCode: formMeetingCode.value.trim() || undefined,
        passcode: formPasscode.value.trim() || undefined,
        notes: formNotes.value.trim() || undefined,
      },
    );
    toast.add({ title: 'Đã lưu liên kết họp.', color: 'success' });
    formJoinUrl.value = '';
    formMeetingCode.value = '';
    formPasscode.value = '';
    formNotes.value = '';
    await load();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeMeeting(meeting: SessionMeeting) {
  busy.value = `remove-${meeting.id}`;
  try {
    await api.delete(`/api/v1/sessions/${meeting.classSessionId}/meeting`);
    toast.add({ title: 'Đã gỡ liên kết họp.', color: 'success' });
    await load();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([page, perPage, includePast], load);
onMounted(load);
</script>

<template>
  <div class="space-y-6">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h1 class="text-2xl font-bold">Họp trực tuyến</h1>
        <p class="text-sm text-muted">
          Liên kết Zoom / Google Meet / Microsoft Teams của các buổi học bạn
          tham gia. Tải lịch .ics để đưa vào Google/Apple/Outlook Calendar.
        </p>
      </div>
      <UButton
        icon="i-lucide-calendar-down"
        :loading="busy === 'calendar'"
        @click="downloadCalendar"
      >
        Tải lịch (.ics)
      </UButton>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      :title="loadError"
      :actions="[{ label: 'Thử lại', onClick: load }]"
    />

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">Gắn liên kết họp cho buổi học</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã buổi học">
          <UInput
            v-model="formSessionId"
            class="w-72"
            placeholder="UUID của buổi học"
          />
        </UFormField>
        <UFormField label="Nền tảng">
          <USelect
            v-model="formProvider"
            :items="
              Object.entries(PROVIDER_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-48"
          />
        </UFormField>
        <UFormField label="Liên kết tham gia (https)">
          <UInput
            v-model="formJoinUrl"
            class="w-96"
            placeholder="https://meet.google.com/abc-defg-hij"
          />
        </UFormField>
        <UFormField label="Mã cuộc họp">
          <UInput v-model="formMeetingCode" class="w-40" />
        </UFormField>
        <UFormField label="Mật mã">
          <UInput v-model="formPasscode" class="w-40" />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNotes" class="w-64" />
        </UFormField>
        <UButton
          icon="i-lucide-link"
          :loading="busy === 'save'"
          @click="saveMeeting"
        >
          Lưu liên kết
        </UButton>
      </div>
    </section>

    <div class="flex items-center gap-3">
      <UCheckbox v-model="includePast" label="Hiện cả buổi đã qua" />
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
      v-else-if="!meetings.length"
      class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
    >
      Chưa có buổi học trực tuyến nào.
    </div>
    <div v-else class="overflow-x-auto rounded-lg border">
      <table class="w-full text-sm">
        <thead class="bg-muted/50 text-left">
          <tr>
            <th class="px-4 py-3">Thời gian</th>
            <th class="px-4 py-3">Lớp</th>
            <th class="px-4 py-3">Chủ đề</th>
            <th class="px-4 py-3">Nền tảng</th>
            <th class="px-4 py-3">Mã / mật mã</th>
            <th class="px-4 py-3 text-right">Thao tác</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="meeting in meetings" :key="meeting.id" class="border-t">
            <td class="px-4 py-3">
              {{ formatDateTime(meeting.startsAt) }} –
              {{ formatDateTime(meeting.endsAt) }}
            </td>
            <td class="px-4 py-3 font-medium">
              {{ meeting.classCode }} · {{ meeting.className }}
            </td>
            <td class="px-4 py-3">{{ meeting.sessionTopic ?? '—' }}</td>
            <td class="px-4 py-3">
              {{ PROVIDER_LABELS[meeting.provider] ?? meeting.provider }}
            </td>
            <td class="px-4 py-3">
              {{ meeting.meetingCode ?? '—' }}
              <span v-if="meeting.passcode">/ {{ meeting.passcode }}</span>
            </td>
            <td class="px-4 py-3">
              <div class="flex justify-end gap-2">
                <UButton
                  size="sm"
                  icon="i-lucide-video"
                  :to="meeting.joinUrl"
                  target="_blank"
                >
                  Vào họp
                </UButton>
                <UButton
                  v-if="canManage"
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-trash-2"
                  :loading="busy === `remove-${meeting.id}`"
                  @click="removeMeeting(meeting)"
                >
                  Gỡ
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
  </div>
</template>
