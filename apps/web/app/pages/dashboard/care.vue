<script setup lang="ts">
import type {
  CareContactedParty,
  CareQueueItem,
  CareReasonCategory,
  CreateCareLogRequest,
  StudentCareLog,
} from '@lms/api-client';

// Student care queue (phase 5, issue #9, FR-COORD-CARE-01/02): the
// churn intervention queue is computed by the backend on read
// (2 consecutive unexcused absences and/or 3 missing overdue
// assignments flag CRITICAL). Selecting a student opens the care
// log form and their care history; recording outreach never sends
// Zalo/SMS yet, the follow-up appointment only surfaces here.
const api = useApi();
const toast = useToast();

const items = ref<CareQueueItem[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = 20;
const loading = ref(true);
const loadError = ref<string | null>(null);

const selected = ref<CareQueueItem | null>(null);
const history = ref<StudentCareLog[]>([]);
const historyTotal = ref(0);
const historyPage = ref(1);
const historyLoading = ref(false);
const historyError = ref<string | null>(null);
const submitting = ref(false);

const form = reactive({
  contactedParty: 'parent' as CareContactedParty,
  reasonCategory: 'other' as CareReasonCategory,
  note: '',
  agreedAction: '',
  nextFollowUpAt: '',
});

const CONTACTED_LABELS: Record<string, string> = {
  student: 'Học viên',
  parent: 'Phụ huynh',
};
const REASON_LABELS: Record<string, string> = {
  illness: 'Ốm đau',
  exam_busy: 'Bận thi cử ở trường',
  pace_too_fast: 'Kiến thức quá nhanh',
  work_shift: 'Đổi ca làm thêm',
  other: 'Lý do khác',
};

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function loadQueue() {
  loading.value = true;
  loadError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(page.value),
      perPage: String(perPage),
    });
    const result = await api.getPage<CareQueueItem>(
      `/api/v1/coordinator/care-queue?${params.toString()}`,
    );
    items.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
    // Keep the open panel in sync with the refreshed queue row.
    if (selected.value) {
      selected.value =
        items.value.find((item) => item.studentId === selected.value?.studentId) ??
        selected.value;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
    items.value = [];
    total.value = 0;
  } finally {
    loading.value = false;
  }
}

async function loadHistory() {
  if (!selected.value) return;
  historyLoading.value = true;
  historyError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(historyPage.value),
      perPage: String(perPage),
    });
    const result = await api.getPage<StudentCareLog>(
      `/api/v1/coordinator/students/${selected.value.studentId}/care-history?${params.toString()}`,
    );
    history.value = result.items;
    historyTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    historyError.value = errorMessage(error);
    history.value = [];
    historyTotal.value = 0;
  } finally {
    historyLoading.value = false;
  }
}

function selectStudent(item: CareQueueItem) {
  selected.value = item;
  historyPage.value = 1;
  form.note = '';
  form.agreedAction = '';
  form.nextFollowUpAt = '';
  void loadHistory();
}

async function submitCareLog() {
  if (!selected.value || submitting.value) return;
  if (!form.note.trim() || !form.agreedAction.trim()) {
    toast.add({
      title: 'Nhập ghi chú chăm sóc và giải pháp đã cam kết trước khi lưu.',
      color: 'error',
    });
    return;
  }
  submitting.value = true;
  try {
    const body: CreateCareLogRequest = {
      studentId: selected.value.studentId,
      contactedParty: form.contactedParty,
      reasonCategory: form.reasonCategory,
      note: form.note.trim(),
      agreedAction: form.agreedAction.trim(),
      nextFollowUpAt: form.nextFollowUpAt
        ? new Date(form.nextFollowUpAt).toISOString()
        : null,
    };
    await api.post<StudentCareLog>('/api/v1/coordinator/care-logs', body);
    toast.add({ title: 'Đã ghi nhật ký chăm sóc học viên.', color: 'success' });
    form.note = '';
    form.agreedAction = '';
    form.nextFollowUpAt = '';
    historyPage.value = 1;
    await Promise.all([loadQueue(), loadHistory()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

watch(page, loadQueue);
watch(historyPage, loadHistory);
onMounted(loadQueue);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Chăm sóc học viên</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Hàng đợi can thiệp nguy cơ thôi học: học viên vắng không phép 2 buổi liên tiếp gần nhất
        hoặc thiếu từ 3 bài tập đã quá hạn sẽ được gắn cờ đỏ CRITICAL. Chọn học viên để gọi điện
        chăm sóc, ghi nhật ký và xem lịch sử. Lịch hẹn gọi lại hiện chưa gửi nhắc qua Zalo/SMS.
      </p>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadQueue">Thử lại</UButton>
      </template>
    </UAlert>

    <div class="flex flex-wrap items-end gap-3">
      <UBadge color="error" variant="soft">CRITICAL: {{ total }} học viên cần chăm sóc</UBadge>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="loading" @click="loadQueue">
        Làm mới
      </UButton>
    </div>

    <div v-if="loading && items.length === 0" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-20" />
    </div>
    <UCard v-else-if="items.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-heart-handshake" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Không có học viên nào trong hàng đợi chăm sóc</p>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Khi học viên vắng không phép 2 buổi liên tiếp hoặc thiếu từ 3 bài tập quá hạn, học viên
          sẽ xuất hiện ở đây.
        </p>
      </div>
    </UCard>
    <template v-else>
      <ul class="space-y-3">
        <li v-for="item in items" :key="item.studentId">
          <UCard
            :class="
              selected?.studentId === item.studentId
                ? 'ring-1 ring-primary-400 dark:ring-primary-600'
                : ''
            "
          >
            <div class="flex flex-wrap items-start justify-between gap-3">
              <div class="min-w-0">
                <div class="flex flex-wrap items-center gap-2">
                  <UBadge color="error" variant="soft">{{ item.severity }}</UBadge>
                  <UBadge
                    v-if="item.reasons.includes('consecutive_absences')"
                    color="warning"
                    variant="soft"
                  >
                    Vắng không phép {{ item.consecutiveAbsenceCount }} buổi liên tiếp
                  </UBadge>
                  <UBadge
                    v-if="item.reasons.includes('missing_assignments')"
                    color="warning"
                    variant="soft"
                  >
                    Thiếu {{ item.missingAssignmentCount }} bài tập quá hạn
                  </UBadge>
                  <UBadge v-if="item.followUpOverdue" color="error" variant="soft">
                    Quá hẹn gọi lại
                  </UBadge>
                  <span class="font-medium">{{ item.studentName }}</span>
                </div>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  {{ item.studentEmail }}
                  <template v-if="item.classes.length > 0">
                    · {{ item.classes.map((cls) => cls.classCode).join(', ') }}
                  </template>
                  <template v-if="item.lastAbsentSessionAt">
                    · vắng gần nhất {{ formatDateTime(item.lastAbsentSessionAt) }}
                  </template>
                  <template v-if="item.oldestMissingAssignmentDueAt">
                    · bài thiếu cũ nhất hạn
                    {{ formatDateTime(item.oldestMissingAssignmentDueAt) }}
                  </template>
                </p>
                <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  <template v-if="item.lastCareLogAt">
                    Chăm sóc gần nhất {{ formatDateTime(item.lastCareLogAt) }} (liên hệ
                    {{ CONTACTED_LABELS[item.lastContactedParty ?? ''] ?? '—' }},
                    {{ REASON_LABELS[item.lastReasonCategory ?? ''] ?? '—' }})
                    <template v-if="item.nextFollowUpAt">
                      · hẹn gọi lại {{ formatDateTime(item.nextFollowUpAt) }}
                    </template>
                  </template>
                  <template v-else>Chưa có nhật ký chăm sóc nào.</template>
                </p>
              </div>
              <UButton
                size="sm"
                variant="soft"
                icon="i-lucide-phone-call"
                @click="selectStudent(item)"
              >
                Gọi điện chăm sóc
              </UButton>
            </div>
          </UCard>
        </li>
      </ul>
      <div class="flex justify-end">
        <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
      </div>
    </template>

    <UCard v-if="selected">
      <template #header>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h2 class="font-semibold">Nhật ký chăm sóc: {{ selected.studentName }}</h2>
          <UButton size="sm" variant="ghost" icon="i-lucide-x" @click="selected = null">
            Đóng
          </UButton>
        </div>
      </template>

      <div class="space-y-4">
        <div class="grid gap-3 sm:grid-cols-2">
          <UFormField label="Đối tượng liên hệ">
            <USelect
              v-model="form.contactedParty"
              :items="[
                { label: 'Phụ huynh', value: 'parent' },
                { label: 'Học viên', value: 'student' },
              ]"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Phân loại nguyên nhân">
            <USelect
              v-model="form.reasonCategory"
              :items="[
                { label: 'Ốm đau', value: 'illness' },
                { label: 'Bận thi cử ở trường', value: 'exam_busy' },
                { label: 'Kiến thức quá nhanh', value: 'pace_too_fast' },
                { label: 'Đổi ca làm thêm', value: 'work_shift' },
                { label: 'Lý do khác', value: 'other' },
              ]"
              class="w-full"
            />
          </UFormField>
        </div>
        <UFormField label="Ghi chú chăm sóc" hint="Tối đa 2000 ký tự">
          <UTextarea
            v-model="form.note"
            class="w-full"
            :rows="3"
            placeholder="Ví dụ: Mẹ báo bé sốt, xin nghỉ thêm một buổi."
          />
        </UFormField>
        <UFormField label="Giải pháp đã cam kết" hint="Tối đa 1000 ký tự">
          <UTextarea
            v-model="form.agreedAction"
            class="w-full"
            :rows="2"
            placeholder="Ví dụ: Đã xếp lịch học bù / gia hạn deadline / phân công TA kèm 30 phút."
          />
        </UFormField>
        <UFormField label="Hẹn gọi lại (tuỳ chọn)">
          <UInput v-model="form.nextFollowUpAt" type="datetime-local" class="w-full sm:w-64" />
        </UFormField>
        <UButton icon="i-lucide-save" :loading="submitting" @click="submitCareLog">
          Lưu nhật ký chăm sóc
        </UButton>
      </div>

      <template #footer>
        <div class="space-y-3">
          <h3 class="font-medium">Lịch sử chăm sóc</h3>
          <UAlert
            v-if="historyError"
            color="error"
            variant="soft"
            icon="i-lucide-circle-alert"
            :title="historyError"
          >
            <template #actions>
              <UButton size="sm" variant="soft" @click="loadHistory">Thử lại</UButton>
            </template>
          </UAlert>
          <div v-else-if="historyLoading && history.length === 0" class="space-y-2" aria-busy="true">
            <USkeleton v-for="index in 2" :key="index" class="h-16" />
          </div>
          <p v-else-if="history.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
            Chưa có nhật ký chăm sóc nào cho học viên này.
          </p>
          <template v-else>
            <ul class="space-y-3">
              <li v-for="log in history" :key="log.id" class="border-l-2 border-neutral-200 pl-3 dark:border-neutral-700">
                <div class="flex flex-wrap items-center gap-2 text-sm">
                  <UBadge color="neutral" variant="soft">
                    {{ CONTACTED_LABELS[log.contactedParty] ?? log.contactedParty }}
                  </UBadge>
                  <UBadge color="warning" variant="soft">
                    {{ REASON_LABELS[log.reasonCategory] ?? log.reasonCategory }}
                  </UBadge>
                  <span class="text-neutral-500 dark:text-neutral-400">
                    {{ formatDateTime(log.createdAt) }}
                    <template v-if="log.createdByName">bởi {{ log.createdByName }}</template>
                  </span>
                </div>
                <p class="mt-1 text-sm whitespace-pre-line">{{ log.note }}</p>
                <p class="mt-1 text-sm">
                  <span class="font-medium">Đã cam kết:</span> {{ log.agreedAction }}
                </p>
                <p v-if="log.nextFollowUpAt" class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                  Hẹn gọi lại {{ formatDateTime(log.nextFollowUpAt) }}
                </p>
              </li>
            </ul>
            <div class="flex justify-end">
              <UPagination
                v-model:page="historyPage"
                :total="historyTotal"
                :items-per-page="perPage"
              />
            </div>
          </template>
        </div>
      </template>
    </UCard>
  </div>
</template>
