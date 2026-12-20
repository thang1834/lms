<script setup lang="ts">
import type {
  Course,
  PortfolioEndorsement,
  PortfolioEntry,
  PortfolioSummary,
} from '@lms/api-client';

// Digital competency portfolio (phase 7, feature
// 71): a student keeps skill, project, achievement
// and language entries, publishes the ones the
// center may see, and teachers endorse published
// entries. Staff read the center portfolio. Nothing
// is published outside the center and no file is
// stored; the backend stays the gate (permissions,
// lifecycle, one endorsement per endorser).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isStaff = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isTeacher = computed(() => auth.roles.includes('TEACHER'));
const isStudent = computed(() => auth.roles.includes('STUDENT'));
const canEndorse = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER'].some((role) =>
    auth.roles.includes(role),
  ),
);
const myUserId = computed(() => auth.user?.id ?? '');

const CATEGORY_LABELS: Record<string, string> = {
  skill: 'Kỹ năng',
  project: 'Dự án',
  achievement: 'Thành tích',
  language: 'Ngoại ngữ',
  other: 'Khác',
};
const LEVEL_LABELS: Record<string, string> = {
  beginner: 'Cơ bản',
  intermediate: 'Trung cấp',
  advanced: 'Nâng cao',
  expert: 'Chuyên gia',
};
const STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  published: 'Đã xuất bản',
  archived: 'Đã lưu trữ',
};

const summary = ref<PortfolioSummary | null>(null);
const busy = ref<string | null>(null);

const entries = ref<PortfolioEntry[]>([]);
const entriesTotal = ref(0);
const entriesPage = ref(1);
const entriesPerPage = ref(20);
const entriesLoading = ref(true);
const entriesError = ref<string | null>(null);
const entrySearch = ref('');
const statusFilter = ref('all');
const categoryFilter = ref('all');
const mineOnly = ref(false);
const selectedEntry = ref<PortfolioEntry | null>(null);

const endorsements = ref<PortfolioEndorsement[]>([]);
const endorsementsLoading = ref(false);
const endorseNote = ref('');

const editingEntryId = ref<string | null>(null);
const entryCategory = ref('skill');
const entryTitle = ref('');
const entryDescription = ref('');
const entryLevel = ref('');
const entryEvidenceUrl = ref('');
const entryOccurredOn = ref('');
const entryCourseId = ref('');
const courseOptions = ref<{ label: string; value: string }[]>([]);

function isMine(entry: PortfolioEntry): boolean {
  return isStudent.value && entry.studentId === myUserId.value;
}

async function loadSummary() {
  try {
    summary.value = await api.get<PortfolioSummary>('/api/v1/portfolio/summary');
  } catch {
    summary.value = null;
  }
}

async function loadEntries() {
  entriesLoading.value = true;
  entriesError.value = null;
  const params = new URLSearchParams({
    page: String(entriesPage.value),
    perPage: String(entriesPerPage.value),
  });
  if (entrySearch.value.trim()) params.set('search', entrySearch.value.trim());
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (categoryFilter.value !== 'all') {
    params.set('category', categoryFilter.value);
  }
  if (mineOnly.value && isStudent.value) params.set('mine', 'true');
  try {
    const result = await api.getPage<PortfolioEntry>(
      `/api/v1/portfolio/entries?${params}`,
    );
    entries.value = result.items;
    entriesTotal.value = result.meta?.total ?? result.items.length;
    if (selectedEntry.value) {
      selectedEntry.value =
        result.items.find((item) => item.id === selectedEntry.value?.id) ??
        selectedEntry.value;
    }
  } catch (error) {
    entriesError.value = errorMessage(error);
  } finally {
    entriesLoading.value = false;
  }
}

async function loadEndorsements(entry: PortfolioEntry) {
  endorsementsLoading.value = true;
  try {
    const result = await api.getPage<PortfolioEndorsement>(
      `/api/v1/portfolio/entries/${entry.id}/endorsements?page=1&perPage=100`,
    );
    endorsements.value = result.items;
  } catch (error) {
    endorsements.value = [];
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    endorsementsLoading.value = false;
  }
}

async function selectEntry(entry: PortfolioEntry) {
  selectedEntry.value = entry;
  endorseNote.value = '';
  await loadEndorsements(entry);
}

async function loadOptions() {
  if (!isStudent.value) return;
  try {
    const courses = await api.getPage<Course>('/api/v1/courses?page=1&perPage=100');
    courseOptions.value = courses.items.map((course) => ({
      label: course.name,
      value: course.id,
    }));
  } catch {
    courseOptions.value = [];
  }
}

async function reloadAll() {
  await Promise.all([loadEntries(), loadSummary()]);
  if (selectedEntry.value) await loadEndorsements(selectedEntry.value);
}

function resetEntryForm() {
  editingEntryId.value = null;
  entryCategory.value = 'skill';
  entryTitle.value = '';
  entryDescription.value = '';
  entryLevel.value = '';
  entryEvidenceUrl.value = '';
  entryOccurredOn.value = '';
  entryCourseId.value = '';
}

function editEntry(entry: PortfolioEntry) {
  editingEntryId.value = entry.id;
  entryCategory.value = entry.category;
  entryTitle.value = entry.title;
  entryDescription.value = entry.description ?? '';
  entryLevel.value = entry.proficiencyLevel ?? '';
  entryEvidenceUrl.value = entry.evidenceUrl ?? '';
  entryOccurredOn.value = entry.occurredOn ?? '';
  entryCourseId.value = entry.courseId ?? '';
}

async function saveEntry() {
  if (!entryTitle.value.trim()) {
    toast.add({ title: 'Nhập tiêu đề mục hồ sơ năng lực trước.', color: 'error' });
    return;
  }
  busy.value = 'save-entry';
  const body = {
    courseId: entryCourseId.value || undefined,
    category: entryCategory.value,
    title: entryTitle.value.trim(),
    description: entryDescription.value.trim() || undefined,
    proficiencyLevel: entryLevel.value || undefined,
    evidenceUrl: entryEvidenceUrl.value.trim() || undefined,
    occurredOn: entryOccurredOn.value || undefined,
  };
  try {
    if (editingEntryId.value) {
      selectedEntry.value = await api.put<PortfolioEntry>(
        `/api/v1/portfolio/entries/${editingEntryId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật mục hồ sơ năng lực.', color: 'success' });
    } else {
      selectedEntry.value = await api.post<PortfolioEntry>(
        '/api/v1/portfolio/entries',
        body,
      );
      toast.add({
        title: 'Đã tạo mục nháp. Xuất bản để trung tâm nhìn thấy.',
        color: 'success',
      });
    }
    resetEntryForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function transitionEntry(entry: PortfolioEntry, action: 'publish' | 'archive') {
  busy.value = `${action}-${entry.id}`;
  try {
    selectedEntry.value = await api.post<PortfolioEntry>(
      `/api/v1/portfolio/entries/${entry.id}/${action}`,
      {},
    );
    toast.add({
      title:
        action === 'publish'
          ? 'Đã xuất bản mục hồ sơ trong trung tâm.'
          : 'Đã lưu trữ mục hồ sơ năng lực.',
      color: 'success',
    });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeEntry(entry: PortfolioEntry) {
  busy.value = `remove-${entry.id}`;
  try {
    await api.delete(`/api/v1/portfolio/entries/${entry.id}`);
    toast.add({ title: 'Đã xoá mục hồ sơ năng lực.', color: 'success' });
    if (selectedEntry.value?.id === entry.id) {
      selectedEntry.value = null;
      endorsements.value = [];
    }
    if (editingEntryId.value === entry.id) resetEntryForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function endorseEntry() {
  if (!selectedEntry.value) return;
  busy.value = 'endorse';
  try {
    await api.post<PortfolioEndorsement>(
      `/api/v1/portfolio/entries/${selectedEntry.value.id}/endorsements`,
      { note: endorseNote.value.trim() || undefined },
    );
    toast.add({ title: 'Đã xác nhận năng lực cho học viên.', color: 'success' });
    endorseNote.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function withdrawEndorsement(endorsement: PortfolioEndorsement) {
  if (!selectedEntry.value) return;
  busy.value = `withdraw-${endorsement.id}`;
  try {
    await api.delete(
      `/api/v1/portfolio/entries/${selectedEntry.value.id}/endorsements/${endorsement.id}`,
    );
    toast.add({ title: 'Đã thu hồi xác nhận năng lực.', color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([entriesPage, entriesPerPage, statusFilter, categoryFilter, mineOnly], loadEntries);
onMounted(async () => {
  await Promise.all([reloadAll(), loadOptions()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Hồ sơ năng lực số</h1>
      <p class="text-sm text-muted">
        <template v-if="isStudent">
          Ghi lại kỹ năng, dự án, thành tích và ngoại ngữ của bạn, xuất bản
          mục muốn trung tâm nhìn thấy và nhận xác nhận từ giáo viên.
        </template>
        <template v-else-if="isTeacher">
          Xem các mục hồ sơ năng lực học viên đã xuất bản trong trung tâm và
          xác nhận năng lực khi đã kiểm chứng.
        </template>
        <template v-else>
          Theo dõi hồ sơ năng lực số của học viên trong trung tâm: mục đã
          xuất bản, xác nhận của giáo viên và phân bố theo loại năng lực.
        </template>
        Hồ sơ chỉ hiển thị trong trung tâm, không có liên kết công khai và
        không lưu tệp đính kèm.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã xuất bản / Tổng số mục</p>
        <p class="text-2xl font-bold">
          {{ summary.entriesPublished }} / {{ summary.entriesTotal }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Nháp / Đã lưu trữ</p>
        <p class="text-2xl font-bold">
          {{ summary.entriesDraft }} / {{ summary.entriesArchived }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Xác nhận của giáo viên</p>
        <p class="text-2xl font-bold">{{ summary.endorsementsTotal }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Học viên có mục đã xuất bản</p>
        <p class="text-2xl font-bold">{{ summary.studentsWithPublished }}</p>
      </div>
    </div>

    <section v-if="isStudent" class="space-y-3">
      <h2 class="font-semibold">
        {{ editingEntryId ? 'Sửa mục hồ sơ năng lực' : 'Thêm mục hồ sơ năng lực (nháp)' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Loại năng lực">
          <USelect
            v-model="entryCategory"
            :items="
              Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Tiêu đề">
          <UInput v-model="entryTitle" class="w-64" />
        </UFormField>
        <UFormField label="Mức độ">
          <USelect
            v-model="entryLevel"
            :items="[
              { label: 'Không ghi', value: '' },
              ...Object.entries(LEVEL_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-40"
          />
        </UFormField>
        <UFormField label="Khoá học liên quan">
          <USelect
            v-model="entryCourseId"
            :items="[{ label: 'Không gắn khoá', value: '' }, ...courseOptions]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Ngày thực hiện">
          <UInput v-model="entryOccurredOn" type="date" class="w-44" />
        </UFormField>
        <UFormField label="Liên kết minh chứng (https)">
          <UInput v-model="entryEvidenceUrl" class="w-64" />
        </UFormField>
      </div>
      <UFormField label="Mô tả">
        <UTextarea v-model="entryDescription" class="w-full" :rows="3" />
      </UFormField>
      <div class="flex gap-2">
        <UButton icon="i-lucide-save" :loading="busy === 'save-entry'" @click="saveEntry">
          {{ editingEntryId ? 'Lưu thay đổi' : 'Tạo mục nháp' }}
        </UButton>
        <UButton v-if="editingEntryId" variant="soft" @click="resetEntryForm">
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <section class="space-y-4">
      <UAlert
        v-if="entriesError"
        color="error"
        variant="soft"
        :title="entriesError"
        :actions="[{ label: 'Thử lại', onClick: loadEntries }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm tiêu đề / mô tả / học viên">
          <UInput v-model="entrySearch" class="w-72" @keyup.enter="loadEntries" />
        </UFormField>
        <UFormField label="Loại năng lực">
          <USelect
            v-model="categoryFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(CATEGORY_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-40"
          />
        </UFormField>
        <UFormField v-if="isStaff || isStudent" label="Trạng thái">
          <USelect
            v-model="statusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-40"
          />
        </UFormField>
        <UFormField v-if="isStudent" label="Chỉ của tôi">
          <USwitch v-model="mineOnly" />
        </UFormField>
        <UButton icon="i-lucide-search" variant="soft" @click="loadEntries">
          Tìm
        </UButton>
        <USelect
          v-model="entriesPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="entriesLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!entries.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có mục hồ sơ năng lực nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Mục năng lực · Học viên</th>
              <th class="px-4 py-3">Loại · Mức độ</th>
              <th class="px-4 py-3">Khoá học · Ngày</th>
              <th class="px-4 py-3">Trạng thái · Xác nhận</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="entry in entries"
              :key="entry.id"
              class="border-t"
              :class="selectedEntry?.id === entry.id ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                {{ entry.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ entry.studentName ?? 'Học viên' }}
                  <template v-if="isMine(entry)"> · của bạn</template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ CATEGORY_LABELS[entry.category] ?? entry.category }}
                <span class="block text-xs text-muted">
                  {{
                    entry.proficiencyLevel
                      ? (LEVEL_LABELS[entry.proficiencyLevel] ??
                        entry.proficiencyLevel)
                      : '—'
                  }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ entry.courseName ?? '—' }}
                <span class="block text-xs text-muted">
                  {{ entry.occurredOn ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ STATUS_LABELS[entry.status] ?? entry.status }}
                <span class="block text-xs text-muted">
                  {{ entry.endorsementCount }} xác nhận
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex justify-end gap-2">
                  <UButton size="sm" icon="i-lucide-eye" @click="selectEntry(entry)">
                    Xem
                  </UButton>
                  <template v-if="isMine(entry)">
                    <UButton
                      v-if="entry.status !== 'archived'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-pencil"
                      @click="editEntry(entry)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="entry.status === 'draft'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-send"
                      :loading="busy === `publish-${entry.id}`"
                      @click="transitionEntry(entry, 'publish')"
                    >
                      Xuất bản
                    </UButton>
                    <UButton
                      v-if="entry.status !== 'archived'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-archive"
                      :loading="busy === `archive-${entry.id}`"
                      @click="transitionEntry(entry, 'archive')"
                    >
                      Lưu trữ
                    </UButton>
                    <UButton
                      v-if="entry.status !== 'published'"
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `remove-${entry.id}`"
                      @click="removeEntry(entry)"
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
        v-if="entriesTotal > entriesPerPage"
        v-model:page="entriesPage"
        :total="entriesTotal"
        :items-per-page="entriesPerPage"
      />

      <section v-if="selectedEntry" class="space-y-4 rounded-lg border p-4">
        <div>
          <h2 class="font-semibold">
            {{ selectedEntry.title }} —
            {{ STATUS_LABELS[selectedEntry.status] ?? selectedEntry.status }}
          </h2>
          <p class="text-sm text-muted">
            {{ selectedEntry.studentName ?? 'Học viên' }} ·
            {{ CATEGORY_LABELS[selectedEntry.category] ?? selectedEntry.category }}
            <template v-if="selectedEntry.proficiencyLevel">
              ·
              {{
                LEVEL_LABELS[selectedEntry.proficiencyLevel] ??
                selectedEntry.proficiencyLevel
              }}
            </template>
            <template v-if="selectedEntry.courseName">
              · {{ selectedEntry.courseName }}
            </template>
            <template v-if="selectedEntry.occurredOn">
              · {{ selectedEntry.occurredOn }}
            </template>
          </p>
          <p v-if="selectedEntry.description" class="mt-2 whitespace-pre-line text-sm">
            {{ selectedEntry.description }}
          </p>
          <a
            v-if="selectedEntry.evidenceUrl"
            :href="selectedEntry.evidenceUrl"
            target="_blank"
            rel="noopener noreferrer"
            class="text-sm text-primary underline"
          >
            Liên kết minh chứng của học viên
          </a>
        </div>

        <div class="space-y-2">
          <h3 class="font-medium">
            Xác nhận của giáo viên ({{ endorsements.length }})
          </h3>
          <USkeleton v-if="endorsementsLoading" class="h-16 w-full" />
          <p v-else-if="!endorsements.length" class="text-sm text-muted">
            Chưa có giáo viên nào xác nhận mục này.
          </p>
          <ul v-else class="space-y-2">
            <li
              v-for="endorsement in endorsements"
              :key="endorsement.id"
              class="flex flex-wrap items-start justify-between gap-2 rounded-lg border p-3"
            >
              <div class="text-sm">
                <span class="font-medium">
                  {{ endorsement.endorserName ?? 'Giáo viên' }}
                </span>
                <span v-if="endorsement.note" class="block text-muted">
                  {{ endorsement.note }}
                </span>
              </div>
              <UButton
                v-if="canEndorse && endorsement.endorserId === myUserId"
                size="sm"
                color="error"
                variant="soft"
                icon="i-lucide-undo-2"
                :loading="busy === `withdraw-${endorsement.id}`"
                @click="withdrawEndorsement(endorsement)"
              >
                Thu hồi
              </UButton>
            </li>
          </ul>
        </div>

        <div
          v-if="canEndorse && selectedEntry.status === 'published'"
          class="flex flex-wrap items-end gap-3"
        >
          <UFormField label="Nhận xét xác nhận (không bắt buộc)">
            <UInput v-model="endorseNote" class="w-80" />
          </UFormField>
          <UButton
            icon="i-lucide-badge-check"
            :loading="busy === 'endorse'"
            @click="endorseEntry"
          >
            Xác nhận năng lực
          </UButton>
        </div>
      </section>
    </section>
  </div>
</template>
