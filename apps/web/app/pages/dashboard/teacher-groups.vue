<script setup lang="ts">
import type {
  SharedClass,
  SharedClassAccessLevel,
  SharedClassDetail,
  Subject,
  TeacherCandidate,
  TeacherGroup,
  TeacherGroupMember,
  TeacherGroupRequest,
  TeacherGroupRole,
} from '@lms/api-client';

// Teacher groups and shared classes (phase 9, feature 96,
// issue #168): subject groups with invitations decided by
// the invitee and join requests approved by group
// owners/admins, plus per-class view/grade/admin access
// granted to colleagues. Leaving a group keeps all class
// data and shared grants. SUPER_ADMIN reads only.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isManager = computed(() => auth.roles.includes('ACADEMIC_MANAGER'));
const canWrite = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER'].some((role) => auth.roles.includes(role)),
);
const myUserId = computed(() => auth.user?.id ?? '');

const ROLE_LABELS: Record<TeacherGroupRole, string> = {
  owner: 'Chủ nhóm',
  admin: 'Quản trị nhóm',
  member: 'Thành viên',
};
const ACCESS_LABELS: Record<SharedClassAccessLevel, string> = {
  view: 'Xem',
  grade: 'Chấm bài',
  admin: 'Quản trị lớp',
};
const roleOptions = Object.entries(ROLE_LABELS).map(([value, label]) => ({
  label,
  value,
}));
const accessOptions = Object.entries(ACCESS_LABELS).map(([value, label]) => ({
  label,
  value,
}));

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}
function notifyOk(title: string) {
  toast.add({ title, color: 'success' });
}
function canManageGroup(group: TeacherGroup): boolean {
  return (
    isManager.value ||
    group.myRoleInGroup === 'owner' ||
    group.myRoleInGroup === 'admin'
  );
}
function canManageShared(shared: SharedClass): boolean {
  return (
    isManager.value ||
    shared.myRelation === 'main_teacher' ||
    shared.myAccessLevel === 'admin'
  );
}

// --- Reference data -------------------------------------------------------
const subjects = ref<Subject[]>([]);
const candidates = ref<TeacherCandidate[]>([]);
const subjectOptions = computed(() => [
  { label: 'Không gắn môn học', value: '' },
  ...subjects.value.map((subject) => ({
    label: `${subject.code} · ${subject.name}`,
    value: subject.id,
  })),
]);
const candidateOptions = computed(() =>
  candidates.value.map((candidate) => ({
    label: `${candidate.fullName} (${candidate.email})`,
    value: candidate.userId,
  })),
);

async function loadReferenceData() {
  try {
    const [subjectPage, candidateList] = await Promise.all([
      api.getPage<Subject>('/api/v1/subjects?page=1&perPage=100'),
      api.get<TeacherCandidate[]>('/api/v1/teacher-group-candidates'),
    ]);
    subjects.value = subjectPage.items;
    candidates.value = candidateList;
  } catch (error) {
    notifyError(error);
  }
}

// --- My pending invitations / join requests -------------------------------
const myRequests = ref<TeacherGroupRequest[]>([]);
const myRequestsLoading = ref(false);
const myRequestsError = ref<string | null>(null);

async function loadMyRequests() {
  myRequestsLoading.value = true;
  myRequestsError.value = null;
  try {
    const result = await api.getPage<TeacherGroupRequest>(
      '/api/v1/teacher-group-requests?status=pending&page=1&perPage=20',
    );
    myRequests.value = result.items;
  } catch (error) {
    myRequestsError.value = errorMessage(error);
    myRequests.value = [];
  } finally {
    myRequestsLoading.value = false;
  }
}

const actionLoading = ref(false);
async function decideMyRequest(
  request: TeacherGroupRequest,
  action: 'accept' | 'decline',
) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.post(`/api/v1/teacher-group-requests/${request.id}/${action}`, {});
    notifyOk(
      action === 'accept'
        ? `Đã tham gia nhóm “${request.groupName}”.`
        : request.kind === 'invite'
          ? `Đã từ chối lời mời vào nhóm “${request.groupName}”.`
          : `Đã rút yêu cầu tham gia nhóm “${request.groupName}”.`,
    );
    await Promise.all([loadMyRequests(), loadGroups()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Teacher groups -------------------------------------------------------
const groups = ref<TeacherGroup[]>([]);
const groupsTotal = ref(0);
const groupsPage = ref(1);
const groupsLoading = ref(false);
const groupsError = ref<string | null>(null);
const groupSearch = ref('');
const groupScope = ref('all');
const groupScopeOptions = [
  { label: 'Mọi nhóm trong trung tâm', value: 'all' },
  { label: 'Nhóm của tôi', value: 'mine' },
];

async function loadGroups() {
  groupsLoading.value = true;
  groupsError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(groupsPage.value),
      perPage: '20',
    });
    if (groupSearch.value.trim()) params.set('q', groupSearch.value.trim());
    if (groupScope.value === 'mine') params.set('mine', 'true');
    const result = await api.getPage<TeacherGroup>(
      `/api/v1/teacher-groups?${params.toString()}`,
    );
    groups.value = result.items;
    groupsTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    groupsError.value = errorMessage(error);
    groups.value = [];
    groupsTotal.value = 0;
  } finally {
    groupsLoading.value = false;
  }
}
watch([groupScope, groupsPage], loadGroups);

function searchGroups() {
  groupsPage.value = 1;
  void loadGroups();
}

const newGroup = reactive({ name: '', description: '', subjectId: '' });
async function createGroup() {
  if (actionLoading.value || newGroup.name.trim().length < 2) return;
  actionLoading.value = true;
  try {
    const created = await api.post<TeacherGroup>('/api/v1/teacher-groups', {
      name: newGroup.name.trim(),
      description: newGroup.description.trim() || null,
      subjectId: newGroup.subjectId || null,
    });
    notifyOk(`Đã tạo nhóm “${created.name}”, bạn là chủ nhóm.`);
    newGroup.name = '';
    newGroup.description = '';
    newGroup.subjectId = '';
    await loadGroups();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

const editGroup = ref<TeacherGroup | null>(null);
const editForm = reactive({ name: '', description: '', subjectId: '' });
function startEditGroup(group: TeacherGroup) {
  editGroup.value = group;
  editForm.name = group.name;
  editForm.description = group.description ?? '';
  editForm.subjectId = group.subjectId ?? '';
}
async function saveGroup() {
  if (!editGroup.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.put(`/api/v1/teacher-groups/${editGroup.value.id}`, {
      name: editForm.name.trim(),
      description: editForm.description.trim() || null,
      subjectId: editForm.subjectId || null,
    });
    notifyOk('Đã cập nhật nhóm giáo viên.');
    editGroup.value = null;
    await loadGroups();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function deleteGroup(group: TeacherGroup) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/teacher-groups/${group.id}`);
    notifyOk(
      `Đã xoá nhóm “${group.name}”. Dữ liệu lớp và quyền lớp dùng chung vẫn được giữ.`,
    );
    if (selectedGroup.value?.id === group.id) selectedGroup.value = null;
    await loadGroups();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function joinGroup(group: TeacherGroup) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.post(`/api/v1/teacher-groups/${group.id}/join-requests`, {
      message: null,
    });
    notifyOk(`Đã gửi yêu cầu tham gia nhóm “${group.name}”, chờ chủ nhóm duyệt.`);
    await Promise.all([loadGroups(), loadMyRequests()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function leaveGroup(group: TeacherGroup) {
  if (actionLoading.value || !myUserId.value) return;
  actionLoading.value = true;
  try {
    await api.delete(`/api/v1/teacher-groups/${group.id}/members/${myUserId.value}`);
    notifyOk(
      `Đã rời nhóm “${group.name}”. Dữ liệu lớp và quyền lớp dùng chung của bạn vẫn được giữ.`,
    );
    if (selectedGroup.value?.id === group.id) selectedGroup.value = null;
    await loadGroups();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Selected group: members, invitations, pending requests ---------------
const selectedGroup = ref<TeacherGroup | null>(null);
const members = ref<TeacherGroupMember[]>([]);
const groupRequests = ref<TeacherGroupRequest[]>([]);
const detailLoading = ref(false);
const detailError = ref<string | null>(null);
const inviteForm = reactive({ userId: '', message: '' });

async function loadGroupDetail(group: TeacherGroup) {
  selectedGroup.value = group;
  detailLoading.value = true;
  detailError.value = null;
  try {
    members.value = await api.get<TeacherGroupMember[]>(
      `/api/v1/teacher-groups/${group.id}/members`,
    );
    if (canManageGroup(group)) {
      const result = await api.getPage<TeacherGroupRequest>(
        `/api/v1/teacher-group-requests?groupId=${group.id}&status=pending&page=1&perPage=20`,
      );
      groupRequests.value = result.items;
    } else {
      groupRequests.value = [];
    }
  } catch (error) {
    detailError.value = errorMessage(error);
    members.value = [];
    groupRequests.value = [];
  } finally {
    detailLoading.value = false;
  }
}

async function refreshGroupDetail() {
  if (selectedGroup.value) await loadGroupDetail(selectedGroup.value);
}

async function inviteMember() {
  if (!selectedGroup.value || !inviteForm.userId || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.post(`/api/v1/teacher-groups/${selectedGroup.value.id}/invitations`, {
      userId: inviteForm.userId,
      message: inviteForm.message.trim() || null,
    });
    notifyOk('Đã gửi lời mời tham gia nhóm.');
    inviteForm.userId = '';
    inviteForm.message = '';
    await refreshGroupDetail();
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function decideGroupRequest(
  request: TeacherGroupRequest,
  action: 'approve' | 'reject',
) {
  if (actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.post(`/api/v1/teacher-group-requests/${request.id}/${action}`, {});
    notifyOk(
      action === 'approve'
        ? `Đã duyệt ${request.userName} vào nhóm.`
        : `Đã từ chối yêu cầu của ${request.userName}.`,
    );
    await Promise.all([refreshGroupDetail(), loadGroups()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function changeMemberRole(member: TeacherGroupMember, role: string) {
  if (!selectedGroup.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.put(
      `/api/v1/teacher-groups/${selectedGroup.value.id}/members/${member.userId}`,
      { roleInGroup: role },
    );
    notifyOk(`Đã đổi vai trò của ${member.fullName} trong nhóm.`);
    await Promise.all([refreshGroupDetail(), loadGroups()]);
  } catch (error) {
    notifyError(error);
    await refreshGroupDetail();
  } finally {
    actionLoading.value = false;
  }
}

async function removeMember(member: TeacherGroupMember) {
  if (!selectedGroup.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.delete(
      `/api/v1/teacher-groups/${selectedGroup.value.id}/members/${member.userId}`,
    );
    notifyOk(
      `Đã đưa ${member.fullName} ra khỏi nhóm. Dữ liệu lớp vẫn được giữ.`,
    );
    await Promise.all([refreshGroupDetail(), loadGroups()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

// --- Shared classes -------------------------------------------------------
const sharedClasses = ref<SharedClass[]>([]);
const sharedTotal = ref(0);
const sharedPage = ref(1);
const sharedLoading = ref(false);
const sharedError = ref<string | null>(null);
const sharedSearch = ref('');

async function loadSharedClasses() {
  sharedLoading.value = true;
  sharedError.value = null;
  try {
    const params = new URLSearchParams({
      page: String(sharedPage.value),
      perPage: '20',
    });
    if (sharedSearch.value.trim()) params.set('q', sharedSearch.value.trim());
    const result = await api.getPage<SharedClass>(
      `/api/v1/shared-classes?${params.toString()}`,
    );
    sharedClasses.value = result.items;
    sharedTotal.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    sharedError.value = errorMessage(error);
    sharedClasses.value = [];
    sharedTotal.value = 0;
  } finally {
    sharedLoading.value = false;
  }
}
watch(sharedPage, loadSharedClasses);

function searchShared() {
  sharedPage.value = 1;
  void loadSharedClasses();
}

const selectedClass = ref<SharedClassDetail | null>(null);
const classDetailLoading = ref(false);
const classDetailError = ref<string | null>(null);
const grantForm = reactive({ userId: '', accessLevel: 'view', groupId: '' });
const myGroupOptions = computed(() => [
  { label: 'Không qua nhóm', value: '' },
  ...groups.value
    .filter((group) => group.myRoleInGroup !== null)
    .map((group) => ({ label: group.name, value: group.id })),
]);

async function loadClassDetail(shared: SharedClass) {
  classDetailLoading.value = true;
  classDetailError.value = null;
  try {
    selectedClass.value = await api.get<SharedClassDetail>(
      `/api/v1/shared-classes/${shared.classId}`,
    );
  } catch (error) {
    classDetailError.value = errorMessage(error);
    selectedClass.value = null;
  } finally {
    classDetailLoading.value = false;
  }
}

async function grantTeacher() {
  if (!selectedClass.value || !grantForm.userId || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.post(
      `/api/v1/shared-classes/${selectedClass.value.classId}/teachers`,
      {
        userId: grantForm.userId,
        accessLevel: grantForm.accessLevel,
        groupId: grantForm.groupId || null,
      },
    );
    notifyOk('Đã cấp quyền trong lớp cho giáo viên.');
    grantForm.userId = '';
    await Promise.all([loadClassDetail(selectedClass.value), loadSharedClasses()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

async function changeAccess(userId: string, accessLevel: string) {
  if (!selectedClass.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.put(
      `/api/v1/shared-classes/${selectedClass.value.classId}/teachers/${userId}`,
      { accessLevel },
    );
    notifyOk('Đã đổi quyền trong lớp.');
    await loadClassDetail(selectedClass.value);
  } catch (error) {
    notifyError(error);
    await loadClassDetail(selectedClass.value);
  } finally {
    actionLoading.value = false;
  }
}

async function revokeTeacher(userId: string, fullName: string) {
  if (!selectedClass.value || actionLoading.value) return;
  actionLoading.value = true;
  try {
    await api.delete(
      `/api/v1/shared-classes/${selectedClass.value.classId}/teachers/${userId}`,
    );
    notifyOk(`Đã thu hồi quyền trong lớp của ${fullName}. Điểm đã chấm vẫn được giữ.`);
    await Promise.all([loadClassDetail(selectedClass.value), loadSharedClasses()]);
  } catch (error) {
    notifyError(error);
  } finally {
    actionLoading.value = false;
  }
}

function relationLabel(shared: SharedClass): string {
  if (shared.myRelation === 'manager') return 'Quản lý trung tâm';
  if (shared.myRelation === 'main_teacher') return 'Giáo viên chính';
  return shared.myAccessLevel
    ? `Được chia sẻ · ${ACCESS_LABELS[shared.myAccessLevel]}`
    : 'Được chia sẻ';
}

onMounted(async () => {
  await Promise.all([
    loadReferenceData(),
    loadMyRequests(),
    loadGroups(),
    loadSharedClasses(),
  ]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">
        Nhóm giáo viên &amp; lớp dùng chung
      </h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Nhóm bộ môn để mời đồng nghiệp hoặc duyệt yêu cầu tham gia; lớp dùng chung
        cấp quyền theo từng lớp: <strong>Xem</strong> mở lớp và danh sách bài tập,
        <strong>Chấm bài</strong> thêm xem bài nộp và chấm điểm, <strong>Quản trị
        lớp</strong> thêm quản lý giáo viên dùng chung của lớp đó. Quyền trong lớp
        không nâng quyền toàn trung tâm. Rời nhóm không làm mất dữ liệu lớp hay
        quyền lớp dùng chung đã được cấp.
      </p>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Lời mời &amp; yêu cầu của tôi đang chờ</h2>
      </template>
      <div v-if="myRequestsLoading" class="py-6 text-center text-sm text-neutral-500">
        Đang tải lời mời…
      </div>
      <div v-else-if="myRequestsError" class="space-y-3 py-6 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ myRequestsError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadMyRequests">
          Thử lại
        </UButton>
      </div>
      <div
        v-else-if="myRequests.length === 0"
        class="py-6 text-center text-sm text-neutral-500"
      >
        Không có lời mời hay yêu cầu tham gia nào đang chờ.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="request in myRequests"
          :key="request.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="font-medium">
              {{
                request.kind === 'invite'
                  ? `Lời mời vào nhóm “${request.groupName}”`
                  : `Yêu cầu tham gia nhóm “${request.groupName}”`
              }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              <span v-if="request.createdByName">
                Từ {{ request.createdByName }}
              </span>
              <span v-if="request.message"> · “{{ request.message }}”</span>
            </p>
          </div>
          <UButton
            v-if="request.kind === 'invite'"
            size="sm"
            icon="i-lucide-check"
            :loading="actionLoading"
            @click="decideMyRequest(request, 'accept')"
          >
            Chấp nhận
          </UButton>
          <UButton
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-x"
            :loading="actionLoading"
            @click="decideMyRequest(request, 'decline')"
          >
            {{ request.kind === 'invite' ? 'Từ chối' : 'Rút yêu cầu' }}
          </UButton>
        </li>
      </ul>
    </UCard>

    <UCard v-if="canWrite">
      <template #header>
        <h2 class="font-semibold">Tạo nhóm giáo viên</h2>
      </template>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên nhóm" required>
          <UInput v-model="newGroup.name" class="w-64" placeholder="Ví dụ: Tổ Toán" />
        </UFormField>
        <UFormField label="Môn học">
          <USelect v-model="newGroup.subjectId" :items="subjectOptions" class="w-56" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput v-model="newGroup.description" class="w-72" />
        </UFormField>
        <UButton
          icon="i-lucide-plus"
          :loading="actionLoading"
          :disabled="newGroup.name.trim().length < 2"
          @click="createGroup"
        >
          Tạo nhóm
        </UButton>
      </div>
    </UCard>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Phạm vi">
        <USelect v-model="groupScope" :items="groupScopeOptions" class="w-60" />
      </UFormField>
      <UFormField label="Tìm nhóm">
        <UInput
          v-model="groupSearch"
          icon="i-lucide-search"
          class="w-72"
          placeholder="Nhập tên nhóm rồi nhấn Enter"
          @keyup.enter="searchGroups"
        />
      </UFormField>
      <UButton icon="i-lucide-refresh-cw" variant="soft" :loading="groupsLoading" @click="loadGroups">
        Làm mới
      </UButton>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Nhóm giáo viên ({{ groupsTotal }})</h2>
      </template>
      <div v-if="groupsLoading" class="py-8 text-center text-sm text-neutral-500">
        Đang tải nhóm giáo viên…
      </div>
      <div v-else-if="groupsError" class="space-y-3 py-8 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ groupsError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadGroups">
          Thử lại
        </UButton>
      </div>
      <div
        v-else-if="groups.length === 0"
        class="py-8 text-center text-sm text-neutral-500"
      >
        Chưa có nhóm giáo viên nào với bộ lọc hiện tại.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="group in groups"
          :key="group.id"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">{{ group.name }}</p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ group.memberCount }} thành viên
              <span v-if="group.subjectName"> · {{ group.subjectName }}</span>
              <span v-if="group.description"> · {{ group.description }}</span>
            </p>
          </div>
          <UBadge v-if="group.myRoleInGroup" color="primary" variant="soft">
            {{ ROLE_LABELS[group.myRoleInGroup] }}
          </UBadge>
          <UBadge v-if="group.myPendingRequestKind" color="warning" variant="soft">
            {{
              group.myPendingRequestKind === 'invite'
                ? 'Có lời mời đang chờ'
                : 'Đã gửi yêu cầu, chờ duyệt'
            }}
          </UBadge>
          <UBadge v-if="group.pendingRequestCount > 0" color="warning" variant="soft">
            {{ group.pendingRequestCount }} yêu cầu chờ duyệt
          </UBadge>
          <UButton
            v-if="group.myRoleInGroup || isManager"
            size="sm"
            variant="soft"
            icon="i-lucide-users"
            @click="loadGroupDetail(group)"
          >
            Thành viên
          </UButton>
          <UButton
            v-if="canWrite && !group.myRoleInGroup && !group.myPendingRequestKind"
            size="sm"
            variant="soft"
            icon="i-lucide-user-plus"
            :loading="actionLoading"
            @click="joinGroup(group)"
          >
            Xin tham gia
          </UButton>
          <UButton
            v-if="canManageGroup(group)"
            size="sm"
            variant="soft"
            icon="i-lucide-pencil"
            @click="startEditGroup(group)"
          >
            Sửa
          </UButton>
          <UButton
            v-if="group.myRoleInGroup"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-log-out"
            :loading="actionLoading"
            @click="leaveGroup(group)"
          >
            Rời nhóm
          </UButton>
          <UButton
            v-if="isManager || group.myRoleInGroup === 'owner'"
            size="sm"
            color="error"
            variant="soft"
            icon="i-lucide-trash-2"
            :loading="actionLoading"
            @click="deleteGroup(group)"
          >
            Xoá nhóm
          </UButton>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="groupsPage" :total="groupsTotal" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="editGroup">
      <template #header>
        <h2 class="font-semibold">Sửa nhóm “{{ editGroup.name }}”</h2>
      </template>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tên nhóm" required>
          <UInput v-model="editForm.name" class="w-64" />
        </UFormField>
        <UFormField label="Môn học">
          <USelect v-model="editForm.subjectId" :items="subjectOptions" class="w-56" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput v-model="editForm.description" class="w-72" />
        </UFormField>
        <UButton icon="i-lucide-save" :loading="actionLoading" @click="saveGroup">
          Lưu
        </UButton>
        <UButton variant="soft" @click="editGroup = null">Huỷ</UButton>
      </div>
    </UCard>

    <UCard v-if="selectedGroup">
      <template #header>
        <h2 class="font-semibold">Thành viên nhóm “{{ selectedGroup.name }}”</h2>
      </template>
      <div v-if="detailLoading" class="py-6 text-center text-sm text-neutral-500">
        Đang tải thành viên…
      </div>
      <div v-else-if="detailError" class="space-y-3 py-6 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ detailError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="refreshGroupDetail">
          Thử lại
        </UButton>
      </div>
      <div v-else class="space-y-6">
        <div
          v-if="members.length === 0"
          class="py-4 text-center text-sm text-neutral-500"
        >
          Nhóm chưa có thành viên nào.
        </div>
        <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
          <li
            v-for="member in members"
            :key="member.id"
            class="flex flex-wrap items-center gap-3 py-3"
          >
            <div class="min-w-0 flex-1">
              <p class="truncate font-medium">{{ member.fullName }}</p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ member.email }}
              </p>
            </div>
            <USelect
              v-if="isManager || selectedGroup.myRoleInGroup === 'owner'"
              :model-value="member.roleInGroup"
              :items="roleOptions"
              class="w-44"
              @update:model-value="changeMemberRole(member, String($event))"
            />
            <UBadge v-else color="neutral" variant="soft">
              {{ ROLE_LABELS[member.roleInGroup] }}
            </UBadge>
            <UButton
              v-if="canManageGroup(selectedGroup) && member.userId !== myUserId"
              size="sm"
              color="error"
              variant="soft"
              icon="i-lucide-user-minus"
              :loading="actionLoading"
              @click="removeMember(member)"
            >
              Đưa ra khỏi nhóm
            </UButton>
          </li>
        </ul>

        <div v-if="canManageGroup(selectedGroup)" class="space-y-3">
          <h3 class="font-medium">Mời giáo viên vào nhóm</h3>
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Giáo viên" required>
              <USelect
                v-model="inviteForm.userId"
                :items="candidateOptions"
                class="w-80"
                placeholder="Chọn giáo viên"
              />
            </UFormField>
            <UFormField label="Lời nhắn">
              <UInput v-model="inviteForm.message" class="w-64" />
            </UFormField>
            <UButton
              icon="i-lucide-send"
              :loading="actionLoading"
              :disabled="!inviteForm.userId"
              @click="inviteMember"
            >
              Gửi lời mời
            </UButton>
          </div>

          <h3 class="font-medium">Yêu cầu tham gia đang chờ duyệt</h3>
          <div
            v-if="groupRequests.length === 0"
            class="py-3 text-sm text-neutral-500"
          >
            Không có yêu cầu nào đang chờ.
          </div>
          <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
            <li
              v-for="request in groupRequests"
              :key="request.id"
              class="flex flex-wrap items-center gap-3 py-3"
            >
              <div class="min-w-0 flex-1">
                <p class="font-medium">
                  {{
                    request.kind === 'join_request'
                      ? `${request.userName} xin tham gia`
                      : `Đã mời ${request.userName}, chờ chấp nhận`
                  }}
                </p>
                <p v-if="request.message" class="text-sm text-neutral-500">
                  “{{ request.message }}”
                </p>
              </div>
              <template v-if="request.kind === 'join_request'">
                <UButton
                  size="sm"
                  icon="i-lucide-check"
                  :loading="actionLoading"
                  @click="decideGroupRequest(request, 'approve')"
                >
                  Duyệt
                </UButton>
                <UButton
                  size="sm"
                  color="error"
                  variant="soft"
                  icon="i-lucide-x"
                  :loading="actionLoading"
                  @click="decideGroupRequest(request, 'reject')"
                >
                  Từ chối
                </UButton>
              </template>
            </li>
          </ul>
        </div>
      </div>
    </UCard>

    <div class="flex flex-wrap items-end gap-3">
      <UFormField label="Tìm lớp dùng chung">
        <UInput
          v-model="sharedSearch"
          icon="i-lucide-search"
          class="w-72"
          placeholder="Nhập mã/tên lớp rồi nhấn Enter"
          @keyup.enter="searchShared"
        />
      </UFormField>
      <UButton
        icon="i-lucide-refresh-cw"
        variant="soft"
        :loading="sharedLoading"
        @click="loadSharedClasses"
      >
        Làm mới
      </UButton>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Lớp dùng chung ({{ sharedTotal }})</h2>
      </template>
      <div v-if="sharedLoading" class="py-8 text-center text-sm text-neutral-500">
        Đang tải lớp dùng chung…
      </div>
      <div v-else-if="sharedError" class="space-y-3 py-8 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ sharedError }}</p>
        <UButton icon="i-lucide-refresh-cw" variant="soft" @click="loadSharedClasses">
          Thử lại
        </UButton>
      </div>
      <div
        v-else-if="sharedClasses.length === 0"
        class="py-8 text-center text-sm text-neutral-500"
      >
        Chưa có lớp nào bạn dạy chính hoặc được chia sẻ.
      </div>
      <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
        <li
          v-for="shared in sharedClasses"
          :key="shared.classId"
          class="flex flex-wrap items-center gap-3 py-3"
        >
          <div class="min-w-0 flex-1">
            <p class="truncate font-medium">
              <span class="font-mono">{{ shared.classCode }} · </span>
              {{ shared.className }}
            </p>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              {{ shared.courseName }}
              <span v-if="shared.teacherName">
                · giáo viên chính {{ shared.teacherName }}
              </span>
              · {{ shared.sharedTeacherCount }} giáo viên dùng chung
            </p>
          </div>
          <UBadge color="primary" variant="soft">{{ relationLabel(shared) }}</UBadge>
          <UButton
            size="sm"
            variant="soft"
            icon="i-lucide-users"
            @click="loadClassDetail(shared)"
          >
            Giáo viên dùng chung
          </UButton>
        </li>
      </ul>
      <template #footer>
        <UPagination v-model:page="sharedPage" :total="sharedTotal" :items-per-page="20" />
      </template>
    </UCard>

    <UCard v-if="selectedClass || classDetailLoading || classDetailError">
      <template #header>
        <h2 class="font-semibold">
          Giáo viên dùng chung
          <span v-if="selectedClass">
            · {{ selectedClass.classCode }} {{ selectedClass.className }}
          </span>
        </h2>
      </template>
      <div v-if="classDetailLoading" class="py-6 text-center text-sm text-neutral-500">
        Đang tải giáo viên dùng chung…
      </div>
      <div v-else-if="classDetailError" class="py-6 text-center">
        <p class="text-sm text-red-600 dark:text-red-400">{{ classDetailError }}</p>
      </div>
      <div v-else-if="selectedClass" class="space-y-6">
        <div
          v-if="selectedClass.teachers.length === 0"
          class="py-4 text-center text-sm text-neutral-500"
        >
          Lớp chưa chia sẻ cho giáo viên nào khác.
        </div>
        <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
          <li
            v-for="teacher in selectedClass.teachers"
            :key="teacher.id"
            class="flex flex-wrap items-center gap-3 py-3"
          >
            <div class="min-w-0 flex-1">
              <p class="truncate font-medium">{{ teacher.fullName }}</p>
              <p class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ teacher.email }}
                <span v-if="teacher.groupName"> · qua nhóm {{ teacher.groupName }}</span>
              </p>
            </div>
            <USelect
              v-if="canManageShared(selectedClass)"
              :model-value="teacher.accessLevel"
              :items="accessOptions"
              class="w-40"
              @update:model-value="changeAccess(teacher.userId, String($event))"
            />
            <UBadge v-else color="neutral" variant="soft">
              {{ ACCESS_LABELS[teacher.accessLevel] }}
            </UBadge>
            <UButton
              v-if="canManageShared(selectedClass)"
              size="sm"
              color="error"
              variant="soft"
              icon="i-lucide-user-minus"
              :loading="actionLoading"
              @click="revokeTeacher(teacher.userId, teacher.fullName)"
            >
              Thu hồi
            </UButton>
          </li>
        </ul>

        <div v-if="canManageShared(selectedClass)" class="space-y-3">
          <h3 class="font-medium">Cấp quyền trong lớp cho giáo viên</h3>
          <div class="flex flex-wrap items-end gap-3">
            <UFormField label="Giáo viên" required>
              <USelect
                v-model="grantForm.userId"
                :items="candidateOptions"
                class="w-80"
                placeholder="Chọn giáo viên"
              />
            </UFormField>
            <UFormField label="Quyền trong lớp" required>
              <USelect v-model="grantForm.accessLevel" :items="accessOptions" class="w-40" />
            </UFormField>
            <UFormField label="Qua nhóm">
              <USelect v-model="grantForm.groupId" :items="myGroupOptions" class="w-56" />
            </UFormField>
            <UButton
              icon="i-lucide-key-round"
              :loading="actionLoading"
              :disabled="!grantForm.userId"
              @click="grantTeacher"
            >
              Cấp quyền
            </UButton>
          </div>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Cấp lại cho giáo viên đã có quyền sẽ cập nhật mức quyền. Chọn nhóm chỉ
            để ghi nhận nguồn cấp quyền; giáo viên phải là thành viên của nhóm đó,
            và rời nhóm sau này không tự thu hồi quyền trong lớp.
          </p>
        </div>
      </div>
    </UCard>
  </div>
</template>
