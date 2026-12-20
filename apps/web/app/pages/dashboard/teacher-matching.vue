<script setup lang="ts">
import type {
  AdminUser,
  Campus,
  MatchableClass,
  MatchingAssignment,
  MatchingCandidate,
  MatchingSummary,
  Subject,
  TeacherCompetency,
} from '@lms/api-client';

// Teacher-class matching (phase 3, feature 65):
// competency profiles per teacher/subject, a ranked
// candidate list with explainable score reasons for a
// planned/ongoing class, and manager-confirmed
// assignment. CLASS_COORDINATOR reads the board;
// SUPER_ADMIN/ACADEMIC_MANAGER manage and assign. The
// backend stays the gate.
const api = useApi();
const toast = useToast();
const auth = useAuthStore();

const LEVEL_LABELS: Record<string, string> = {
  beginner: 'Cơ bản',
  intermediate: 'Trung cấp',
  advanced: 'Nâng cao',
  expert: 'Chuyên gia',
};
const ROLE_LABELS: Record<string, string> = {
  teacher: 'Giáo viên',
  assistant: 'Trợ giảng',
};
const CLASS_STATUS_LABELS: Record<string, string> = {
  planned: 'Đang lên kế hoạch',
  ongoing: 'Đang diễn ra',
};
const REASON_LABELS: Record<string, string> = {
  competency_expert: 'Năng lực môn học: chuyên gia',
  competency_advanced: 'Năng lực môn học: nâng cao',
  competency_intermediate: 'Năng lực môn học: trung cấp',
  competency_beginner: 'Năng lực môn học: cơ bản',
  competency_missing: 'Chưa có hồ sơ năng lực cho môn này',
  availability_coverage: 'Lịch rảnh khớp buổi học',
  weekly_load: 'Tải dạy trong tuần so với trần',
  campus_preferred_match: 'Cơ sở ưu tiên khớp cơ sở của lớp',
  campus_preferred_other: 'Cơ sở ưu tiên là cơ sở khác',
  campus_no_preference: 'Chưa khai cơ sở ưu tiên',
  prior_same_course: 'Đã dạy khoá học này trước đây',
  prior_same_subject: 'Đã dạy môn này ở khoá khác',
  prior_none: 'Chưa dạy khoá/môn này trước đây',
};
const EXCLUSION_LABELS: Record<string, string> = {
  inactive: 'Tài khoản không còn hoạt động',
  already_assigned: 'Đã được phân công vai trò này trong lớp',
  already_assigned_other_role: 'Đã giữ vai trò còn lại trong lớp',
  session_conflict: 'Trùng lịch buổi học',
  on_approved_leave: 'Nghỉ phép đã duyệt trùng buổi học',
};

const canManage = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) =>
    auth.roles.includes(role),
  ),
);

const summary = ref<MatchingSummary | null>(null);

const classes = ref<MatchableClass[]>([]);
const classesLoading = ref(true);
const classesError = ref<string | null>(null);
const selectedClassId = ref('');
const assignRole = ref('teacher');
const includeExcluded = ref(false);

const candidates = ref<MatchingCandidate[]>([]);
const candidateTotal = ref(0);
const candidatePage = ref(1);
const candidatePerPage = ref(20);
const candidatesLoading = ref(false);
const candidatesError = ref<string | null>(null);
const busy = ref<string | null>(null);

const confirming = ref<MatchingCandidate | null>(null);
const assignNote = ref('');

const competencies = ref<TeacherCompetency[]>([]);
const competencyTotal = ref(0);
const competencyPage = ref(1);
const competencyPerPage = ref(20);
const competenciesLoading = ref(true);
const competenciesError = ref<string | null>(null);
const competencySearch = ref('');

const assignments = ref<MatchingAssignment[]>([]);
const assignmentTotal = ref(0);
const assignmentPage = ref(1);
const assignmentsLoading = ref(true);
const assignmentsError = ref<string | null>(null);

const teachers = ref<AdminUser[]>([]);
const assistants = ref<AdminUser[]>([]);
const subjects = ref<Subject[]>([]);
const campuses = ref<Campus[]>([]);

const editingId = ref<string | null>(null);
const formTeacherId = ref('');
const formSubjectId = ref('');
const formLevel = ref('intermediate');
const formYears = ref<number | null>(null);
const formMaxSessions = ref(20);
const formMaxHours = ref(40);
const formCampusId = ref('none');
const formNote = ref('');

const selectedClass = computed(
  () => classes.value.find((item) => item.id === selectedClassId.value) ?? null,
);
const classOptions = computed(() =>
  classes.value.map((item) => ({
    label:
      `${item.code} · ${item.name} (${item.courseCode}) — ` +
      `${CLASS_STATUS_LABELS[item.status] ?? item.status}` +
      (item.teacherName ? ` · GV: ${item.teacherName}` : ' · chưa có GV'),
    value: item.id,
  })),
);
const staffOptions = computed(() => [
  ...teachers.value.map((user) => ({
    label: `${user.fullName} · Giáo viên`,
    value: user.id,
  })),
  ...assistants.value.map((user) => ({
    label: `${user.fullName} · Trợ giảng`,
    value: user.id,
  })),
]);

function formatDateTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    dateStyle: 'short',
    timeStyle: 'short',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

async function loadSummary() {
  try {
    summary.value = await api.get<MatchingSummary>(
      '/api/v1/teacher-matching/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadClasses() {
  classesLoading.value = true;
  classesError.value = null;
  try {
    const result = await api.getPage<MatchableClass>(
      '/api/v1/teacher-matching/classes?page=1&perPage=100',
    );
    classes.value = result.items;
    if (
      !classes.value.some((item) => item.id === selectedClassId.value) &&
      classes.value.length
    ) {
      selectedClassId.value =
        classes.value.find((item) => !item.teacherId)?.id ??
        classes.value[0]?.id ??
        '';
    }
  } catch (error) {
    classesError.value = errorMessage(error);
  } finally {
    classesLoading.value = false;
  }
}

async function loadCandidates() {
  if (!selectedClassId.value) {
    candidates.value = [];
    candidateTotal.value = 0;
    return;
  }
  candidatesLoading.value = true;
  candidatesError.value = null;
  const params = new URLSearchParams({
    page: String(candidatePage.value),
    perPage: String(candidatePerPage.value),
    role: assignRole.value,
    includeExcluded: String(includeExcluded.value),
  });
  try {
    const result = await api.getPage<MatchingCandidate>(
      `/api/v1/teacher-matching/classes/${selectedClassId.value}/candidates?${params}`,
    );
    candidates.value = result.items;
    candidateTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    candidatesError.value = errorMessage(error);
  } finally {
    candidatesLoading.value = false;
  }
}

async function loadCompetencies() {
  competenciesLoading.value = true;
  competenciesError.value = null;
  const params = new URLSearchParams({
    page: String(competencyPage.value),
    perPage: String(competencyPerPage.value),
  });
  if (competencySearch.value.trim()) {
    params.set('search', competencySearch.value.trim());
  }
  try {
    const result = await api.getPage<TeacherCompetency>(
      `/api/v1/teacher-matching/competencies?${params}`,
    );
    competencies.value = result.items;
    competencyTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    competenciesError.value = errorMessage(error);
  } finally {
    competenciesLoading.value = false;
  }
}

async function loadAssignments() {
  assignmentsLoading.value = true;
  assignmentsError.value = null;
  try {
    const result = await api.getPage<MatchingAssignment>(
      `/api/v1/teacher-matching/assignments?page=${assignmentPage.value}&perPage=20`,
    );
    assignments.value = result.items;
    assignmentTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    assignmentsError.value = errorMessage(error);
  } finally {
    assignmentsLoading.value = false;
  }
}

async function loadFormOptions() {
  if (!canManage.value) return;
  try {
    const [teacherResult, assistantResult, subjectResult, campusResult] =
      await Promise.all([
        api.getPage<AdminUser>(
          '/api/v1/admin/users?page=1&perPage=100&role=TEACHER&status=active',
        ),
        api.getPage<AdminUser>(
          '/api/v1/admin/users?page=1&perPage=100&role=TA&status=active',
        ),
        api.getPage<Subject>('/api/v1/subjects?page=1&perPage=100'),
        api.getPage<Campus>('/api/v1/campuses?page=1&perPage=100'),
      ]);
    teachers.value = teacherResult.items;
    assistants.value = assistantResult.items;
    subjects.value = subjectResult.items;
    campuses.value = campusResult.items;
    if (!formTeacherId.value && staffOptions.value.length) {
      formTeacherId.value = staffOptions.value[0]?.value ?? '';
    }
    if (!formSubjectId.value && subjects.value.length) {
      formSubjectId.value = subjects.value[0]?.id ?? '';
    }
  } catch {
    // Selects stay empty; saving surfaces the backend error.
  }
}

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadClasses(),
    loadCompetencies(),
    loadAssignments(),
  ]);
  await loadCandidates();
}

function startConfirm(candidate: MatchingCandidate) {
  confirming.value = candidate;
  assignNote.value = '';
}

async function submitAssign() {
  if (!confirming.value || !selectedClassId.value) return;
  busy.value = 'assign';
  try {
    await api.post<MatchingAssignment>(
      `/api/v1/teacher-matching/classes/${selectedClassId.value}/assign`,
      {
        userId: confirming.value.userId,
        role: assignRole.value,
        note: assignNote.value.trim() || undefined,
      },
    );
    toast.add({
      title: `Đã phân công ${confirming.value.fullName} làm ${ROLE_LABELS[assignRole.value]?.toLowerCase()} cho lớp.`,
      color: 'success',
    });
    confirming.value = null;
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function resetCompetencyForm() {
  editingId.value = null;
  formLevel.value = 'intermediate';
  formYears.value = null;
  formMaxSessions.value = 20;
  formMaxHours.value = 40;
  formCampusId.value = 'none';
  formNote.value = '';
}

function editCompetency(item: TeacherCompetency) {
  editingId.value = item.id;
  formTeacherId.value = item.teacherId;
  formSubjectId.value = item.subjectId;
  formLevel.value = item.proficiencyLevel;
  formYears.value = item.yearsExperience ?? null;
  formMaxSessions.value = item.maxWeeklySessions;
  formMaxHours.value = item.maxWeeklyHours;
  formCampusId.value = item.preferredCampusId ?? 'none';
  formNote.value = item.note ?? '';
}

async function saveCompetency() {
  if (!formTeacherId.value || !formSubjectId.value) {
    toast.add({
      title: 'Chọn giáo viên/trợ giảng và môn học trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save-competency';
  const body = {
    teacherId: formTeacherId.value,
    subjectId: formSubjectId.value,
    proficiencyLevel: formLevel.value,
    yearsExperience: formYears.value ?? undefined,
    maxWeeklySessions: formMaxSessions.value,
    maxWeeklyHours: formMaxHours.value,
    preferredCampusId:
      formCampusId.value === 'none' ? undefined : formCampusId.value,
    note: formNote.value.trim() || undefined,
  };
  try {
    if (editingId.value) {
      await api.put<TeacherCompetency>(
        `/api/v1/teacher-matching/competencies/${editingId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật hồ sơ năng lực.', color: 'success' });
    } else {
      await api.post<TeacherCompetency>(
        '/api/v1/teacher-matching/competencies',
        body,
      );
      toast.add({ title: 'Đã thêm hồ sơ năng lực.', color: 'success' });
    }
    resetCompetencyForm();
    await Promise.all([loadCompetencies(), loadSummary(), loadCandidates()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeCompetency(item: TeacherCompetency) {
  busy.value = `remove-${item.id}`;
  try {
    await api.delete(`/api/v1/teacher-matching/competencies/${item.id}`);
    toast.add({ title: 'Đã xoá hồ sơ năng lực.', color: 'success' });
    if (editingId.value === item.id) resetCompetencyForm();
    await Promise.all([loadCompetencies(), loadSummary(), loadCandidates()]);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([selectedClassId, assignRole, includeExcluded], () => {
  candidatePage.value = 1;
  confirming.value = null;
  loadCandidates();
});
watch([candidatePage, candidatePerPage], loadCandidates);
watch([competencyPage, competencyPerPage], loadCompetencies);
watch(assignmentPage, loadAssignments);
onMounted(async () => {
  await Promise.all([reloadAll(), loadFormOptions()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Ghép giáo viên với lớp</h1>
      <p class="text-sm text-muted">
        Xếp hạng giáo viên/trợ giảng cho lớp đang lên kế hoạch hoặc đang diễn
        ra theo năng lực môn học, lịch rảnh, tải dạy, cơ sở ưu tiên và kinh
        nghiệm dạy khoá/môn; người trùng lịch hoặc đang nghỉ phép đã duyệt bị
        loại khỏi danh sách.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lớp ghép được / chưa có giáo viên</p>
        <p class="text-2xl font-bold">
          {{ summary.matchableClasses }} / {{ summary.classesWithoutTeacher }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Chưa có trợ giảng</p>
        <p class="text-2xl font-bold">{{ summary.classesWithoutAssistant }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Giáo viên / trợ giảng đang hoạt động</p>
        <p class="text-2xl font-bold">
          {{ summary.totalTeachers }} / {{ summary.totalAssistants }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">
          Có hồ sơ năng lực / quá tải tuần tới
        </p>
        <p class="text-2xl font-bold">
          {{ summary.teachersWithCompetency }} /
          {{ summary.overloadedTeachers }}
        </p>
      </div>
    </div>

    <section class="space-y-3">
      <h2 class="font-semibold">Ứng viên theo lớp</h2>
      <UAlert
        v-if="classesError"
        color="error"
        variant="soft"
        :title="classesError"
        :actions="[{ label: 'Thử lại', onClick: loadClasses }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Lớp học">
          <USelect
            v-model="selectedClassId"
            :items="classOptions"
            class="w-96"
            :loading="classesLoading"
            placeholder="Chọn lớp"
          />
        </UFormField>
        <UFormField label="Vai trò cần ghép">
          <USelect
            v-model="assignRole"
            :items="[
              { label: 'Giáo viên', value: 'teacher' },
              { label: 'Trợ giảng', value: 'assistant' },
            ]"
            class="w-40"
          />
        </UFormField>
        <UCheckbox
          v-model="includeExcluded"
          label="Hiện cả người bị loại (trùng lịch/nghỉ phép)"
        />
        <USelect
          v-model="candidatePerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <p v-if="selectedClass" class="text-sm text-muted">
        {{ selectedClass.code }} · {{ selectedClass.name }} —
        {{ selectedClass.courseCode }} · {{ selectedClass.courseName }} (môn
        {{ selectedClass.subjectName }}), cơ sở {{ selectedClass.campusName }},
        {{ selectedClass.futureSessionCount }} buổi sắp tới,
        {{ selectedClass.enrolledCount }}/{{ selectedClass.capacity }} học
        viên. Giáo viên hiện tại:
        {{ selectedClass.teacherName ?? 'chưa có' }} · Trợ giảng:
        {{ selectedClass.assistantName ?? 'chưa có' }}.
      </p>

      <UAlert
        v-if="candidatesError"
        color="error"
        variant="soft"
        :title="candidatesError"
        :actions="[{ label: 'Thử lại', onClick: loadCandidates }]"
      />
      <div v-if="classesLoading || candidatesLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!classes.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lớp đang lên kế hoạch hoặc đang diễn ra để ghép giáo viên.
      </div>
      <div
        v-else-if="!candidates.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có ứng viên phù hợp cho lớp này. Kiểm tra hồ sơ năng lực, lịch
        rảnh và lịch dạy của giáo viên/trợ giảng trong trung tâm.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Ứng viên</th>
              <th class="px-4 py-3">Điểm</th>
              <th class="px-4 py-3">Lý do chấm điểm</th>
              <th class="px-4 py-3">Tải 7 ngày tới</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="candidate in candidates"
              :key="candidate.userId"
              class="border-t"
              :class="{ 'opacity-60': !candidate.eligible }"
            >
              <td class="px-4 py-3 font-medium">
                {{ candidate.fullName }}
                <span class="block text-xs text-muted">
                  {{
                    candidate.competencyLevel
                      ? `Năng lực môn: ${LEVEL_LABELS[candidate.competencyLevel] ?? candidate.competencyLevel}`
                      : 'Chưa có hồ sơ năng lực môn này'
                  }}
                </span>
                <span
                  v-for="reason in candidate.exclusionReasons"
                  :key="reason"
                  class="block text-xs font-semibold text-error"
                >
                  Bị loại: {{ EXCLUSION_LABELS[reason] ?? reason }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span class="text-lg font-bold">{{ candidate.score }}</span>
                <span class="text-muted">/100</span>
              </td>
              <td class="px-4 py-3">
                <ul class="space-y-1 text-xs">
                  <li v-for="reason in candidate.reasons" :key="reason.code">
                    {{ REASON_LABELS[reason.code] ?? reason.code }}:
                    <span class="font-semibold">
                      {{ reason.points }}/{{ reason.maxPoints }}
                    </span>
                  </li>
                </ul>
              </td>
              <td class="px-4 py-3">
                {{ candidate.currentWeeklySessions }}/{{
                  candidate.maxWeeklySessions
                }}
                buổi · {{ Math.round(candidate.currentWeeklyMinutes / 60) }}/{{
                  candidate.maxWeeklyHours
                }}
                giờ
                <span class="block text-xs text-muted">
                  Lịch rảnh khớp
                  {{ candidate.availabilityCoveredSessions }}/{{
                    candidate.targetSessionCount
                  }}
                  buổi của lớp
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end">
                  <UButton
                    size="sm"
                    icon="i-lucide-user-round-check"
                    :disabled="!candidate.eligible"
                    @click="startConfirm(candidate)"
                  >
                    Phân công
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="candidateTotal > candidatePerPage"
        v-model:page="candidatePage"
        :total="candidateTotal"
        :items-per-page="candidatePerPage"
      />

      <div
        v-if="canManage && confirming && selectedClass"
        class="space-y-3 rounded-lg border p-4"
      >
        <h3 class="font-semibold">
          Xác nhận phân công {{ confirming.fullName }} làm
          {{ ROLE_LABELS[assignRole]?.toLowerCase() }} cho lớp
          {{ selectedClass.code }} · {{ selectedClass.name }}
          (điểm {{ confirming.score }}/100)
        </h3>
        <p class="text-sm text-muted">
          Hệ thống kiểm tra lại trùng lịch và nghỉ phép ngay khi lưu, cập nhật
          giáo viên/trợ giảng của lớp và các buổi học sắp tới, đồng thời ghi
          lịch sử phân công kèm điểm tại thời điểm này.
        </p>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Ghi chú phân công">
            <UInput v-model="assignNote" class="w-80" />
          </UFormField>
          <UButton
            icon="i-lucide-check"
            :loading="busy === 'assign'"
            @click="submitAssign"
          >
            Xác nhận phân công
          </UButton>
          <UButton variant="soft" @click="confirming = null">Huỷ</UButton>
        </div>
      </div>
    </section>

    <section v-if="canManage" class="space-y-3">
      <h2 class="font-semibold">
        {{ editingId ? 'Sửa hồ sơ năng lực' : 'Thêm hồ sơ năng lực' }}
      </h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Giáo viên / trợ giảng">
          <USelect v-model="formTeacherId" :items="staffOptions" class="w-64" />
        </UFormField>
        <UFormField label="Môn học">
          <USelect
            v-model="formSubjectId"
            :items="
              subjects.map((subject) => ({
                label: `${subject.code} · ${subject.name}`,
                value: subject.id,
              }))
            "
            class="w-56"
          />
        </UFormField>
        <UFormField label="Mức năng lực">
          <USelect
            v-model="formLevel"
            :items="
              Object.entries(LEVEL_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Năm kinh nghiệm">
          <UInput v-model="formYears" type="number" class="w-32" />
        </UFormField>
        <UFormField label="Trần buổi/tuần">
          <UInput v-model="formMaxSessions" type="number" class="w-32" />
        </UFormField>
        <UFormField label="Trần giờ/tuần">
          <UInput v-model="formMaxHours" type="number" class="w-32" />
        </UFormField>
        <UFormField label="Cơ sở ưu tiên">
          <USelect
            v-model="formCampusId"
            :items="[
              { label: 'Không ưu tiên', value: 'none' },
              ...campuses.map((campus) => ({
                label: `${campus.code} · ${campus.name}`,
                value: campus.id,
              })),
            ]"
            class="w-56"
          />
        </UFormField>
        <UFormField label="Ghi chú">
          <UInput v-model="formNote" class="w-56" />
        </UFormField>
        <UButton
          icon="i-lucide-save"
          :loading="busy === 'save-competency'"
          @click="saveCompetency"
        >
          {{ editingId ? 'Lưu thay đổi' : 'Thêm hồ sơ' }}
        </UButton>
        <UButton v-if="editingId" variant="soft" @click="resetCompetencyForm">
          Huỷ sửa
        </UButton>
      </div>
    </section>

    <section class="space-y-3">
      <div class="flex flex-wrap items-end gap-3">
        <h2 class="font-semibold">Hồ sơ năng lực giáo viên</h2>
        <UFormField label="Tìm giáo viên / môn">
          <UInput
            v-model="competencySearch"
            class="w-64"
            @keyup.enter="loadCompetencies"
          />
        </UFormField>
        <UButton icon="i-lucide-search" variant="soft" @click="loadCompetencies">
          Tìm
        </UButton>
        <USelect
          v-model="competencyPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <UAlert
        v-if="competenciesError"
        color="error"
        variant="soft"
        :title="competenciesError"
        :actions="[{ label: 'Thử lại', onClick: loadCompetencies }]"
      />
      <div v-if="competenciesLoading" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!competencies.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có hồ sơ năng lực nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Giáo viên / trợ giảng</th>
              <th class="px-4 py-3">Môn học</th>
              <th class="px-4 py-3">Mức năng lực</th>
              <th class="px-4 py-3">Trần tải tuần</th>
              <th class="px-4 py-3">Cơ sở ưu tiên</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in competencies" :key="item.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ item.teacherName }}
                <span v-if="item.note" class="block text-xs text-muted">
                  {{ item.note }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ item.subjectCode }} · {{ item.subjectName }}
              </td>
              <td class="px-4 py-3">
                {{ LEVEL_LABELS[item.proficiencyLevel] ?? item.proficiencyLevel }}
                <span v-if="item.yearsExperience != null" class="text-muted">
                  ({{ item.yearsExperience }} năm)
                </span>
              </td>
              <td class="px-4 py-3">
                {{ item.maxWeeklySessions }} buổi ·
                {{ item.maxWeeklyHours }} giờ
              </td>
              <td class="px-4 py-3">{{ item.preferredCampusName ?? '—' }}</td>
              <td class="px-4 py-3">
                <div v-if="canManage" class="flex justify-end gap-2">
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pencil"
                    @click="editCompetency(item)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `remove-${item.id}`"
                    @click="removeCompetency(item)"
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
        v-if="competencyTotal > competencyPerPage"
        v-model:page="competencyPage"
        :total="competencyTotal"
        :items-per-page="competencyPerPage"
      />
    </section>

    <section class="space-y-3">
      <h2 class="font-semibold">Lịch sử phân công qua ghép giáo viên</h2>
      <UAlert
        v-if="assignmentsError"
        color="error"
        variant="soft"
        :title="assignmentsError"
        :actions="[{ label: 'Thử lại', onClick: loadAssignments }]"
      />
      <div v-if="assignmentsLoading" class="space-y-3">
        <USkeleton class="h-40 w-full" />
      </div>
      <div
        v-else-if="!assignments.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lần phân công nào qua ghép giáo viên.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Lớp</th>
              <th class="px-4 py-3">Người được phân công</th>
              <th class="px-4 py-3">Vai trò</th>
              <th class="px-4 py-3">Điểm khi phân công</th>
              <th class="px-4 py-3">Thời điểm / người phân công</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="item in assignments" :key="item.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ item.classCode }} · {{ item.className }}
              </td>
              <td class="px-4 py-3">
                {{ item.userName }}
                <span v-if="item.previousUserName" class="block text-xs text-muted">
                  Thay cho {{ item.previousUserName }}
                </span>
                <span v-if="item.note" class="block text-xs text-muted">
                  {{ item.note }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ ROLE_LABELS[item.assignmentRole] ?? item.assignmentRole }}
              </td>
              <td class="px-4 py-3">{{ item.score }}/100</td>
              <td class="px-4 py-3">
                {{ formatDateTime(item.createdAt) }}
                <span v-if="item.assignedByName" class="block text-xs text-muted">
                  bởi {{ item.assignedByName }}
                </span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="assignmentTotal > 20"
        v-model:page="assignmentPage"
        :total="assignmentTotal"
        :items-per-page="20"
      />
    </section>
  </div>
</template>
