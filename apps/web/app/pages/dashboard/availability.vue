<script setup lang="ts">
import type {
  AvailabilityKind,
  AvailabilitySlot,
  AvailabilityStatus,
  ReplaceAvailabilityRequest,
  TeacherAvailability,
  TeacherAvailabilitySummary,
} from '@lms/api-client';

// Weekly teacher availability (phase 6, issue #10, FR-SUB-01):
// a teacher declares recurring free/busy slots for the week so
// the training office can avoid busy hours when scheduling and
// the substitute marketplace can flag sessions inside their
// declared free time. Managers classify every teacher of the
// center for one concrete window and can open one teacher's
// declared week read-only; only the teacher edits their own
// declaration. The backend re-checks scope and overlap on save.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isManager = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isTeacher = computed(() => auth.roles.includes('TEACHER'));

const WEEKDAYS = [
  { weekday: 1, label: 'Thứ 2' },
  { weekday: 2, label: 'Thứ 3' },
  { weekday: 3, label: 'Thứ 4' },
  { weekday: 4, label: 'Thứ 5' },
  { weekday: 5, label: 'Thứ 6' },
  { weekday: 6, label: 'Thứ 7' },
  { weekday: 7, label: 'Chủ nhật' },
];
const KIND_LABELS: Record<AvailabilityKind, string> = {
  available: 'Rảnh dạy',
  unavailable: 'Bận',
};
const STATUS_LABELS: Record<AvailabilityStatus, string> = {
  available: 'Rảnh',
  busy: 'Bận',
  undeclared: 'Chưa khai',
};
const STATUS_COLORS: Record<AvailabilityStatus, 'success' | 'error' | 'neutral'> = {
  available: 'success',
  busy: 'error',
  undeclared: 'neutral',
};

interface EditableSlot {
  key: number;
  weekday: number;
  startTime: string;
  endTime: string;
  kind: AvailabilityKind;
  note: string;
}

let nextKey = 1;
function toEditable(slot: AvailabilitySlot): EditableSlot {
  return {
    key: nextKey++,
    weekday: slot.weekday,
    startTime: slot.startTime,
    endTime: slot.endTime,
    kind: slot.kind,
    note: slot.note ?? '',
  };
}

// --- Own week (teacher) -------------------------------------------
const mySlots = ref<EditableSlot[]>([]);
const myLoading = ref(true);
const myError = ref<string | null>(null);
const saving = ref(false);
const dirty = ref(false);

const addForm = reactive({
  weekday: 1,
  startTime: '18:00',
  endTime: '21:00',
  kind: 'available' as AvailabilityKind,
  note: '',
});

function slotsOfDay(slots: EditableSlot[], weekday: number): EditableSlot[] {
  return slots
    .filter((slot) => slot.weekday === weekday)
    .sort((a, b) => a.startTime.localeCompare(b.startTime));
}

async function loadMine() {
  myLoading.value = true;
  myError.value = null;
  try {
    const week = await api.get<TeacherAvailability>('/api/v1/teacher/availability/me');
    mySlots.value = week.slots.map(toEditable);
    dirty.value = false;
  } catch (error) {
    myError.value = errorMessage(error);
  } finally {
    myLoading.value = false;
  }
}

function addSlot() {
  if (!addForm.startTime || !addForm.endTime || addForm.startTime >= addForm.endTime) {
    toast.add({ title: 'Giờ kết thúc phải sau giờ bắt đầu.', color: 'error' });
    return;
  }
  mySlots.value.push({
    key: nextKey++,
    weekday: addForm.weekday,
    startTime: addForm.startTime,
    endTime: addForm.endTime,
    kind: addForm.kind,
    note: addForm.note.trim(),
  });
  addForm.note = '';
  dirty.value = true;
}

function removeSlot(key: number) {
  mySlots.value = mySlots.value.filter((slot) => slot.key !== key);
  dirty.value = true;
}

async function saveMine() {
  saving.value = true;
  try {
    const body: ReplaceAvailabilityRequest = {
      slots: mySlots.value.map((slot) => ({
        weekday: slot.weekday,
        startTime: slot.startTime,
        endTime: slot.endTime,
        kind: slot.kind,
        note: slot.note.trim() || null,
      })),
    };
    const week = await api.put<TeacherAvailability>('/api/v1/teacher/availability/me', body);
    mySlots.value = week.slots.map(toEditable);
    dirty.value = false;
    toast.add({ title: 'Đã lưu lịch rảnh/bận hàng tuần.', color: 'success' });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    saving.value = false;
  }
}

// --- Manager window view ------------------------------------------
function localInputValue(date: Date): string {
  const pad = (value: number) => String(value).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

const today = new Date();
const windowFrom = ref(localInputValue(new Date(today.getFullYear(), today.getMonth(), today.getDate(), 18, 0)));
const windowTo = ref(localInputValue(new Date(today.getFullYear(), today.getMonth(), today.getDate(), 20, 0)));
const summaries = ref<TeacherAvailabilitySummary[]>([]);
const summaryTotal = ref(0);
const summaryPage = ref(1);
const summaryPerPage = 20;
const summaryLoading = ref(false);
const summaryError = ref<string | null>(null);
const viewedTeacher = ref<TeacherAvailability | null>(null);
const viewedLoading = ref(false);

async function loadSummaries() {
  if (!windowFrom.value || !windowTo.value) {
    toast.add({ title: 'Chọn khung giờ bắt đầu và kết thúc.', color: 'error' });
    return;
  }
  summaryLoading.value = true;
  summaryError.value = null;
  try {
    const params = new URLSearchParams({
      from: new Date(windowFrom.value).toISOString(),
      to: new Date(windowTo.value).toISOString(),
      page: String(summaryPage.value),
      perPage: String(summaryPerPage),
    });
    const result = await api.getPage<TeacherAvailabilitySummary>(
      `/api/v1/teacher/availability/teachers?${params.toString()}`,
    );
    summaries.value = result.items;
    summaryTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    summaryError.value = errorMessage(error);
    summaries.value = [];
    summaryTotal.value = 0;
  } finally {
    summaryLoading.value = false;
  }
}

async function viewTeacher(teacherId: string) {
  viewedLoading.value = true;
  try {
    viewedTeacher.value = await api.get<TeacherAvailability>(
      `/api/v1/teacher/availability/teachers/${teacherId}`,
    );
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    viewedLoading.value = false;
  }
}

function readOnlySlotsOfDay(week: TeacherAvailability, weekday: number): AvailabilitySlot[] {
  return week.slots.filter((slot) => slot.weekday === weekday);
}

watch(summaryPage, loadSummaries);
onMounted(() => {
  if (isTeacher.value) void loadMine();
  else myLoading.value = false;
  if (isManager.value) void loadSummaries();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Lịch rảnh giảng viên</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Giáo viên khai khung giờ rảnh/bận định kỳ hàng tuần để phòng đào tạo né giờ bận khi xếp
        lớp; chợ dạy thay cũng đánh dấu ca nằm trong lịch rảnh của bạn. Khung giờ theo giờ Việt
        Nam, lặp lại mỗi tuần.
      </p>
    </div>

    <UCard v-if="isTeacher">
      <template #header>
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h2 class="font-semibold">Lịch rảnh/bận của tôi</h2>
          <UBadge v-if="dirty" color="warning" variant="soft">Chưa lưu thay đổi</UBadge>
        </div>
      </template>
      <div class="space-y-4">
        <UAlert
          v-if="myError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="myError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadMine">Thử lại</UButton>
          </template>
        </UAlert>
        <div v-else-if="myLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 2" :key="index" class="h-20" />
        </div>
        <template v-else>
          <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4 xl:grid-cols-7">
            <div
              v-for="day in WEEKDAYS"
              :key="day.weekday"
              class="rounded-lg border border-neutral-200 p-3 dark:border-neutral-800"
            >
              <p class="mb-2 text-sm font-medium">{{ day.label }}</p>
              <p
                v-if="slotsOfDay(mySlots, day.weekday).length === 0"
                class="text-xs text-neutral-500 dark:text-neutral-400"
              >
                Chưa khai
              </p>
              <ul class="space-y-2">
                <li
                  v-for="slot in slotsOfDay(mySlots, day.weekday)"
                  :key="slot.key"
                  class="rounded-md px-2 py-1.5 text-xs"
                  :class="
                    slot.kind === 'available'
                      ? 'bg-success-50 text-success-700 dark:bg-success-950 dark:text-success-300'
                      : 'bg-error-50 text-error-700 dark:bg-error-950 dark:text-error-300'
                  "
                >
                  <div class="flex items-start justify-between gap-1">
                    <span class="font-medium">
                      {{ slot.startTime }}–{{ slot.endTime }} · {{ KIND_LABELS[slot.kind] }}
                    </span>
                    <UButton
                      size="xs"
                      color="neutral"
                      variant="ghost"
                      icon="i-lucide-x"
                      aria-label="Xoá khung giờ"
                      @click="removeSlot(slot.key)"
                    />
                  </div>
                  <p v-if="slot.note">{{ slot.note }}</p>
                </li>
              </ul>
            </div>
          </div>

          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Thứ">
              <USelect
                v-model="addForm.weekday"
                :items="WEEKDAYS.map((day) => ({ label: day.label, value: day.weekday }))"
                class="w-32"
              />
            </UFormField>
            <UFormField label="Loại">
              <USelect
                v-model="addForm.kind"
                :items="[
                  { label: 'Rảnh dạy', value: 'available' },
                  { label: 'Bận', value: 'unavailable' },
                ]"
                class="w-32"
              />
            </UFormField>
            <UFormField label="Từ giờ">
              <UInput v-model="addForm.startTime" type="time" class="w-32" />
            </UFormField>
            <UFormField label="Đến giờ">
              <UInput v-model="addForm.endTime" type="time" class="w-32" />
            </UFormField>
            <UFormField label="Ghi chú" hint="Tuỳ chọn, tối đa 200 ký tự">
              <UInput
                v-model="addForm.note"
                class="w-56"
                placeholder="Ví dụ: Bận dạy trường ngoài"
              />
            </UFormField>
            <UButton icon="i-lucide-plus" variant="soft" @click="addSlot">Thêm khung</UButton>
          </div>
          <p class="text-xs text-neutral-500 dark:text-neutral-400">
            Các khung trong cùng một ngày không được chồng lấn nhau, kể cả rảnh với bận. Bấm lưu
            để áp dụng toàn bộ lịch tuần; xoá hết khung rồi lưu sẽ huỷ khai báo.
          </p>
          <UButton icon="i-lucide-save" :loading="saving" :disabled="!dirty" @click="saveMine">
            Lưu lịch tuần
          </UButton>
        </template>
      </div>
    </UCard>

    <UCard v-if="isManager">
      <template #header>
        <h2 class="font-semibold">Giáo viên theo khung giờ</h2>
      </template>
      <div class="space-y-4">
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Từ">
            <UInput v-model="windowFrom" type="datetime-local" class="w-56" />
          </UFormField>
          <UFormField label="Đến">
            <UInput v-model="windowTo" type="datetime-local" class="w-56" />
          </UFormField>
          <UButton
            icon="i-lucide-search"
            variant="soft"
            :loading="summaryLoading"
            @click="
              summaryPage = 1;
              loadSummaries();
            "
          >
            Kiểm tra
          </UButton>
          <UBadge color="neutral" variant="soft">{{ summaryTotal }} giáo viên</UBadge>
        </div>
        <p class="text-xs text-neutral-500 dark:text-neutral-400">
          Khung giờ phải nằm trong một ngày. “Bận” gồm khung bận đã khai chồng lấn và buổi đang
          dạy/trợ giảng trùng giờ; “Rảnh” là có khung rảnh bao trọn khung giờ.
        </p>
        <UAlert
          v-if="summaryError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="summaryError"
        >
          <template #actions>
            <UButton size="sm" variant="soft" @click="loadSummaries">Thử lại</UButton>
          </template>
        </UAlert>
        <div v-else-if="summaryLoading && summaries.length === 0" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UCard v-else-if="summaries.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-calendar-check" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Chưa có giáo viên nào trong trung tâm</p>
          </div>
        </UCard>
        <template v-else>
          <ul class="space-y-3">
            <li v-for="item in summaries" :key="item.teacherId">
              <UCard>
                <div class="flex flex-wrap items-center justify-between gap-3">
                  <div class="min-w-0">
                    <div class="flex flex-wrap items-center gap-2">
                      <UBadge :color="STATUS_COLORS[item.status]" variant="soft">
                        {{ STATUS_LABELS[item.status] }}
                      </UBadge>
                      <UBadge v-if="item.hasTeachingConflict" color="warning" variant="soft">
                        Đang có buổi trùng giờ
                      </UBadge>
                      <span class="font-medium">{{ item.teacherName }}</span>
                    </div>
                    <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
                      <template v-if="item.declaredSlotCount === 0">
                        Chưa khai lịch rảnh hàng tuần.
                      </template>
                      <template v-else>
                        Đã khai {{ item.declaredSlotCount }} khung/tuần
                        <template v-if="item.windowSlots.length > 0">
                          · khung liên quan:
                          {{
                            item.windowSlots
                              .map(
                                (slot) =>
                                  `${slot.startTime}–${slot.endTime} ${KIND_LABELS[slot.kind].toLowerCase()}`,
                              )
                              .join(', ')
                          }}
                        </template>
                      </template>
                    </p>
                  </div>
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-calendar-days"
                    :loading="viewedLoading"
                    @click="viewTeacher(item.teacherId)"
                  >
                    Xem lịch tuần
                  </UButton>
                </div>
              </UCard>
            </li>
          </ul>
          <div class="flex justify-end">
            <UPagination
              v-model:page="summaryPage"
              :total="summaryTotal"
              :items-per-page="summaryPerPage"
            />
          </div>
        </template>

        <div v-if="viewedTeacher" class="space-y-3">
          <h3 class="font-medium">
            Lịch tuần của {{ viewedTeacher.teacherName ?? 'giáo viên' }}
          </h3>
          <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4 xl:grid-cols-7">
            <div
              v-for="day in WEEKDAYS"
              :key="day.weekday"
              class="rounded-lg border border-neutral-200 p-3 dark:border-neutral-800"
            >
              <p class="mb-2 text-sm font-medium">{{ day.label }}</p>
              <p
                v-if="readOnlySlotsOfDay(viewedTeacher, day.weekday).length === 0"
                class="text-xs text-neutral-500 dark:text-neutral-400"
              >
                Chưa khai
              </p>
              <ul class="space-y-2">
                <li
                  v-for="slot in readOnlySlotsOfDay(viewedTeacher, day.weekday)"
                  :key="slot.id"
                  class="rounded-md px-2 py-1.5 text-xs"
                  :class="
                    slot.kind === 'available'
                      ? 'bg-success-50 text-success-700 dark:bg-success-950 dark:text-success-300'
                      : 'bg-error-50 text-error-700 dark:bg-error-950 dark:text-error-300'
                  "
                >
                  <span class="font-medium">
                    {{ slot.startTime }}–{{ slot.endTime }} · {{ KIND_LABELS[slot.kind] }}
                  </span>
                  <p v-if="slot.note">{{ slot.note }}</p>
                </li>
              </ul>
            </div>
          </div>
        </div>
      </div>
    </UCard>
  </div>
</template>
