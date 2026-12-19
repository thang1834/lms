<script setup lang="ts">
import { useForm } from 'vee-validate';

import type {
  AdminUser,
  AdminUserSession,
  CreateStudentResponse,
  InviteResponse,
} from '@lms/api-client';

// Center account administration (feature 1, API section 2.14). The menu
// entry is SUPER_ADMIN-only because the conditional grants for other
// roles wait on campus/class scope checks; the backend RBAC check on
// every endpoint stays the final gate either way.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const CENTER_ROLES = [
  'SUPER_ADMIN',
  'ACADEMIC_MANAGER',
  'CLASS_COORDINATOR',
  'TEACHER',
  'TA',
  'EXAMINER',
  'STUDENT',
  'PARENT',
];

const STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  locked: 'Đã khoá',
  pending_verification: 'Chờ xác thực',
};
const DEVICE_LABELS: Record<string, string> = {
  pc: 'Máy tính',
  mobile: 'Điện thoại',
  tablet: 'Máy tính bảng',
};
const SESSION_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  expired: 'Đã hết hạn',
  revoked: 'Đã thu hồi',
};

const isSuperAdmin = computed(() => auth.roles.includes('SUPER_ADMIN'));

const users = ref<AdminUser[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const route = useRoute();
const search = ref(String(route.query.search ?? ''));
const statusFilter = ref('all');
const roleFilter = ref('all');
const loading = ref(true);
const loadError = ref<string | null>(null);
const busyId = ref<string | null>(null);

type Panel =
  | { kind: 'create-staff' }
  | { kind: 'create-student' }
  | { kind: 'roles'; user: AdminUser }
  | { kind: 'reset-password'; user: AdminUser }
  | { kind: 'toggle-status'; user: AdminUser }
  | { kind: 'sessions'; user: AdminUser }
  | { kind: 'activation-code'; userName: string; code: string; expiresAt: string }
  | null;
const panel = ref<Panel>(null);
const panelError = ref<string | null>(null);
const selectedRoles = ref<string[]>([]);
const userSessions = ref<AdminUserSession[]>([]);
const sessionsLoading = ref(false);

function formatDate(value: string): string {
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function isSelf(user: AdminUser): boolean {
  return auth.user?.id === user.id;
}

async function load() {
  if (!isSuperAdmin.value) {
    loading.value = false;
    return;
  }
  loading.value = true;
  loadError.value = null;
  const params = new URLSearchParams({
    page: String(page.value),
    perPage: String(perPage.value),
  });
  if (search.value.trim()) params.set('search', search.value.trim());
  if (statusFilter.value !== 'all') params.set('status', statusFilter.value);
  if (roleFilter.value !== 'all') params.set('role', roleFilter.value);
  try {
    const result = await api.getPage<AdminUser>(`/api/v1/admin/users?${params}`);
    users.value = result.items;
    total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

let searchTimer: ReturnType<typeof setTimeout> | undefined;
watch(search, () => {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    page.value = 1;
    void load();
  }, 400);
});
watch([statusFilter, roleFilter, perPage], () => {
  page.value = 1;
  void load();
});
watch(page, load);
onMounted(load);

function openPanel(next: Panel) {
  panel.value = next;
  panelError.value = null;
  if (next?.kind === 'roles') selectedRoles.value = [...next.user.roles];
  if (next?.kind === 'sessions') void loadSessions(next.user);
}

function closePanel() {
  // An activation code is shown exactly once and never persisted;
  // closing the panel drops it from memory.
  panel.value = null;
  panelError.value = null;
  userSessions.value = [];
}

async function loadSessions(user: AdminUser) {
  sessionsLoading.value = true;
  try {
    const result = await api.getPage<AdminUserSession>(
      `/api/v1/admin/users/${user.id}/sessions?page=1&perPage=20`,
    );
    userSessions.value = result.items;
  } catch (error) {
    panelError.value = errorMessage(error);
  } finally {
    sessionsLoading.value = false;
  }
}

const staffForm = useForm({
  validationSchema: toTypedSchema(createStaffSchema),
  initialValues: { fullName: '', email: '', password: '', roles: ['TEACHER'] },
});
const [staffFullName, staffFullNameAttrs] = staffForm.defineField('fullName');
const [staffEmail, staffEmailAttrs] = staffForm.defineField('email');
const [staffPassword, staffPasswordAttrs] = staffForm.defineField('password');
const [staffRoles] = staffForm.defineField('roles');

const submitStaff = staffForm.handleSubmit(async (values) => {
  panelError.value = null;
  try {
    await api.post<AdminUser>('/api/v1/admin/users', values);
    toast.add({ title: 'Đã tạo tài khoản nhân sự.', color: 'success' });
    staffForm.resetForm();
    closePanel();
    await load();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

const studentForm = useForm({ validationSchema: toTypedSchema(createStudentSchema) });
const [studentFullName, studentFullNameAttrs] = studentForm.defineField('fullName');
const [studentEmail, studentEmailAttrs] = studentForm.defineField('email');

const submitStudent = studentForm.handleSubmit(async (values) => {
  panelError.value = null;
  try {
    const created = await api.post<CreateStudentResponse>('/api/v1/admin/students', values);
    studentForm.resetForm();
    openPanel({
      kind: 'activation-code',
      userName: created.fullName,
      code: created.activationCode,
      expiresAt: created.expiresAt,
    });
    await load();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

const resetForm = useForm({ validationSchema: toTypedSchema(resetUserPasswordSchema) });
const [resetNewPassword, resetNewPasswordAttrs] = resetForm.defineField('newPassword');
const [resetConfirmPassword, resetConfirmPasswordAttrs] =
  resetForm.defineField('confirmPassword');

const submitReset = resetForm.handleSubmit(async (values) => {
  if (panel.value?.kind !== 'reset-password') return;
  panelError.value = null;
  try {
    await api.post(`/api/v1/admin/users/${panel.value.user.id}/reset-password`, {
      newPassword: values.newPassword,
    });
    toast.add({
      title: 'Đã đặt lại mật khẩu. Người dùng phải đổi mật khẩu khi đăng nhập lần tới.',
      color: 'success',
    });
    resetForm.resetForm();
    closePanel();
    await load();
  } catch (error) {
    panelError.value = errorMessage(error);
  }
});

async function saveRoles() {
  if (panel.value?.kind !== 'roles') return;
  if (selectedRoles.value.length === 0) {
    panelError.value = 'Chọn ít nhất một vai trò.';
    return;
  }
  busyId.value = panel.value.user.id;
  panelError.value = null;
  try {
    await api.put(`/api/v1/admin/users/${panel.value.user.id}/roles`, {
      roles: selectedRoles.value,
    });
    toast.add({ title: 'Đã cập nhật vai trò.', color: 'success' });
    closePanel();
    await load();
  } catch (error) {
    panelError.value = errorMessage(error);
  } finally {
    busyId.value = null;
  }
}

async function toggleStatus() {
  if (panel.value?.kind !== 'toggle-status') return;
  const user = panel.value.user;
  busyId.value = user.id;
  panelError.value = null;
  try {
    await api.put(`/api/v1/admin/users/${user.id}/status`, {
      status: user.status === 'locked' ? 'active' : 'locked',
    });
    toast.add({
      title: user.status === 'locked' ? 'Đã mở khoá tài khoản.' : 'Đã khoá tài khoản.',
      color: 'success',
    });
    closePanel();
    await load();
  } catch (error) {
    panelError.value = errorMessage(error);
  } finally {
    busyId.value = null;
  }
}

async function issueInvite(user: AdminUser) {
  busyId.value = user.id;
  try {
    const invite = await api.post<InviteResponse>(`/api/v1/admin/users/${user.id}/invite`);
    openPanel({
      kind: 'activation-code',
      userName: user.fullName,
      code: invite.activationCode,
      expiresAt: invite.expiresAt,
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busyId.value = null;
  }
}

async function copyCode(code: string) {
  try {
    await navigator.clipboard.writeText(code);
    toast.add({ title: 'Đã sao chép mã kích hoạt.', color: 'success' });
  } catch {
    toast.add({ title: 'Không sao chép được. Hãy chép tay mã hiển thị.', color: 'error' });
  }
}
</script>

<template>
  <div class="space-y-6">
    <div class="flex flex-wrap items-start justify-between gap-3">
      <div>
        <h1 class="text-2xl font-semibold tracking-tight">Quản trị tài khoản</h1>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Tài khoản, vai trò và trạng thái trong trung tâm của bạn.
        </p>
      </div>
      <div v-if="isSuperAdmin" class="flex flex-wrap gap-2">
        <UButton icon="i-lucide-user-plus" variant="soft" @click="openPanel({ kind: 'create-student' })">
          Tạo học viên
        </UButton>
        <UButton icon="i-lucide-user-plus" @click="openPanel({ kind: 'create-staff' })">
          Tạo nhân sự
        </UButton>
      </div>
    </div>

    <UAlert
      v-if="!isSuperAdmin"
      color="warning"
      variant="soft"
      icon="i-lucide-shield-alert"
      title="Bạn không có quyền quản trị tài khoản."
      description="Chức năng này hiện dành cho quản trị trung tâm."
    />

    <template v-else>
      <UCard v-if="panel">
        <UAlert
          v-if="panelError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="panelError"
          class="mb-4"
        />

        <form v-if="panel.kind === 'create-staff'" class="space-y-4" @submit="submitStaff">
          <h2 class="font-semibold">Tạo tài khoản nhân sự</h2>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Họ tên" :error="staffForm.errors.value.fullName" required>
              <UInput v-model="staffFullName" v-bind="staffFullNameAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Email" :error="staffForm.errors.value.email" required>
              <UInput
                v-model="staffEmail"
                v-bind="staffEmailAttrs"
                type="email"
                autocomplete="off"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Mật khẩu ban đầu"
              :error="staffForm.errors.value.password"
              required
            >
              <UInput
                v-model="staffPassword"
                v-bind="staffPasswordAttrs"
                type="password"
                autocomplete="new-password"
                class="w-full"
              />
            </UFormField>
          </div>
          <UFormField label="Vai trò" :error="staffForm.errors.value.roles" required>
            <div class="flex flex-wrap gap-x-4 gap-y-2">
              <label v-for="role in CENTER_ROLES" :key="role" class="flex items-center gap-2 text-sm">
                <input v-model="staffRoles" type="checkbox" :value="role" class="size-4" />
                {{ roleLabel(role) }}
              </label>
            </div>
          </UFormField>
          <div class="flex gap-2">
            <UButton type="submit" :loading="staffForm.isSubmitting.value">Tạo tài khoản</UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <form v-else-if="panel.kind === 'create-student'" class="space-y-4" @submit="submitStudent">
          <h2 class="font-semibold">Tạo tài khoản học viên</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Học viên tự đặt mật khẩu bằng mã kích hoạt hiển thị một lần sau khi tạo.
          </p>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField label="Họ tên" :error="studentForm.errors.value.fullName" required>
              <UInput v-model="studentFullName" v-bind="studentFullNameAttrs" class="w-full" />
            </UFormField>
            <UFormField label="Email" :error="studentForm.errors.value.email" required>
              <UInput
                v-model="studentEmail"
                v-bind="studentEmailAttrs"
                type="email"
                autocomplete="off"
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" :loading="studentForm.isSubmitting.value">Tạo học viên</UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <div v-else-if="panel.kind === 'roles'" class="space-y-4">
          <h2 class="font-semibold">Vai trò của {{ panel.user.fullName }}</h2>
          <div class="flex flex-wrap gap-x-4 gap-y-2">
            <label v-for="role in CENTER_ROLES" :key="role" class="flex items-center gap-2 text-sm">
              <input v-model="selectedRoles" type="checkbox" :value="role" class="size-4" />
              {{ roleLabel(role) }}
            </label>
          </div>
          <div class="flex gap-2">
            <UButton :loading="busyId === panel.user.id" @click="saveRoles">Lưu vai trò</UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </div>

        <form v-else-if="panel.kind === 'reset-password'" class="space-y-4" @submit="submitReset">
          <h2 class="font-semibold">Đặt lại mật khẩu cho {{ panel.user.fullName }}</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Mọi phiên đăng nhập của tài khoản sẽ bị thu hồi và người dùng phải đổi mật khẩu khi
            đăng nhập lần tới.
          </p>
          <div class="grid gap-4 sm:grid-cols-2">
            <UFormField
              label="Mật khẩu tạm"
              :error="resetForm.errors.value.newPassword"
              required
            >
              <UInput
                v-model="resetNewPassword"
                v-bind="resetNewPasswordAttrs"
                type="password"
                autocomplete="new-password"
                class="w-full"
              />
            </UFormField>
            <UFormField
              label="Nhập lại mật khẩu tạm"
              :error="resetForm.errors.value.confirmPassword"
              required
            >
              <UInput
                v-model="resetConfirmPassword"
                v-bind="resetConfirmPasswordAttrs"
                type="password"
                autocomplete="new-password"
                class="w-full"
              />
            </UFormField>
          </div>
          <div class="flex gap-2">
            <UButton type="submit" :loading="resetForm.isSubmitting.value">
              Đặt lại mật khẩu
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </form>

        <div v-else-if="panel.kind === 'toggle-status'" class="space-y-4">
          <h2 class="font-semibold">
            {{ panel.user.status === 'locked' ? 'Mở khoá' : 'Khoá' }} tài khoản
            {{ panel.user.fullName }}?
          </h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{
              panel.user.status === 'locked'
                ? 'Tài khoản sẽ đăng nhập lại được bằng mật khẩu hiện tại.'
                : 'Mọi phiên đăng nhập sẽ bị thu hồi ngay và tài khoản không đăng nhập được nữa.'
            }}
          </p>
          <div class="flex gap-2">
            <UButton
              :color="panel.user.status === 'locked' ? 'primary' : 'error'"
              :loading="busyId === panel.user.id"
              @click="toggleStatus"
            >
              {{ panel.user.status === 'locked' ? 'Mở khoá' : 'Khoá tài khoản' }}
            </UButton>
            <UButton color="neutral" variant="ghost" @click="closePanel">Huỷ</UButton>
          </div>
        </div>

        <div v-else-if="panel.kind === 'sessions'" class="space-y-4">
          <h2 class="font-semibold">Phiên đăng nhập của {{ panel.user.fullName }}</h2>
          <USkeleton v-if="sessionsLoading" class="h-24" aria-busy="true" />
          <p
            v-else-if="userSessions.length === 0"
            class="text-sm text-neutral-500 dark:text-neutral-400"
          >
            Chưa có phiên đăng nhập nào.
          </p>
          <ul v-else class="divide-y divide-neutral-200 dark:divide-neutral-800">
            <li v-for="session in userSessions" :key="session.id" class="py-2 text-sm">
              <span class="font-medium">
                {{ DEVICE_LABELS[session.deviceType] ?? session.deviceType }}
              </span>
              · {{ SESSION_STATUS_LABELS[session.status] ?? session.status }} · Đăng nhập
              {{ formatDate(session.createdAt) }} · Hết hạn {{ formatDate(session.expiresAt) }}
            </li>
          </ul>
          <UButton color="neutral" variant="ghost" @click="closePanel">Đóng</UButton>
        </div>

        <div v-else-if="panel.kind === 'activation-code'" class="space-y-4">
          <h2 class="font-semibold">Mã kích hoạt của {{ panel.userName }}</h2>
          <UAlert
            color="warning"
            variant="soft"
            icon="i-lucide-triangle-alert"
            title="Mã chỉ hiển thị một lần. Bàn giao cho chủ tài khoản ngay."
            :description="`Mã hết hạn lúc ${formatDate(panel.expiresAt)}.`"
          />
          <div class="flex flex-wrap items-center gap-2">
            <code class="rounded bg-neutral-100 px-3 py-2 font-mono text-base dark:bg-neutral-800">
              {{ panel.code }}
            </code>
            <UButton icon="i-lucide-copy" variant="soft" @click="copyCode(panel.code)">
              Sao chép
            </UButton>
          </div>
          <UButton color="neutral" variant="ghost" @click="closePanel">Đóng</UButton>
        </div>
      </UCard>

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm theo tên hoặc email" class="min-w-56 flex-1">
          <UInput
            v-model="search"
            icon="i-lucide-search"
            placeholder="Nhập tên hoặc email…"
            class="w-full"
          />
        </UFormField>
        <UFormField label="Trạng thái">
          <USelect
            v-model="statusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              { label: 'Đang hoạt động', value: 'active' },
              { label: 'Đã khoá', value: 'locked' },
              { label: 'Chờ xác thực', value: 'pending_verification' },
            ]"
            class="w-44"
          />
        </UFormField>
        <UFormField label="Vai trò">
          <USelect
            v-model="roleFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...CENTER_ROLES.map((role) => ({ label: roleLabel(role), value: role })),
            ]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Số dòng">
          <USelect
            v-model="perPage"
            :items="[
              { label: '20 / trang', value: 20 },
              { label: '50 / trang', value: 50 },
              { label: '100 / trang', value: 100 },
            ]"
            class="w-32"
          />
        </UFormField>
      </div>

      <div v-if="loading" class="space-y-2" aria-busy="true">
        <USkeleton v-for="index in 3" :key="index" class="h-16" />
      </div>
      <UAlert
        v-else-if="loadError"
        color="error"
        variant="soft"
        icon="i-lucide-circle-alert"
        :title="loadError"
      >
        <template #actions>
          <UButton size="sm" variant="soft" @click="load">Thử lại</UButton>
        </template>
      </UAlert>
      <UCard v-else-if="users.length === 0">
        <div class="py-8 text-center">
          <UIcon name="i-lucide-inbox" class="mx-auto size-8 text-neutral-400" />
          <p class="mt-2 font-medium">Không có tài khoản nào khớp bộ lọc</p>
        </div>
      </UCard>
      <template v-else>
        <UCard :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full min-w-[52rem] text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium sm:px-6">Tài khoản</th>
                  <th class="px-4 py-3 font-medium">Vai trò</th>
                  <th class="px-4 py-3 font-medium">Trạng thái</th>
                  <th class="px-4 py-3 font-medium">Ngày tạo</th>
                  <th class="px-4 py-3 text-right font-medium sm:px-6">Thao tác</th>
                </tr>
              </thead>
              <tbody class="divide-y divide-neutral-200 dark:divide-neutral-800">
                <tr v-for="user in users" :key="user.id">
                  <td class="px-4 py-3 sm:px-6">
                    <p class="font-medium">
                      {{ user.fullName }}
                      <UBadge v-if="isSelf(user)" color="primary" variant="subtle" class="ml-1">
                        Bạn
                      </UBadge>
                      <UBadge
                        v-if="user.mustChangePassword"
                        color="warning"
                        variant="subtle"
                        class="ml-1"
                      >
                        Chờ đổi mật khẩu
                      </UBadge>
                    </p>
                    <p class="text-neutral-500 dark:text-neutral-400">{{ user.email }}</p>
                  </td>
                  <td class="px-4 py-3">
                    <div class="flex max-w-56 flex-wrap gap-1">
                      <UBadge
                        v-for="role in user.roles"
                        :key="role"
                        color="neutral"
                        variant="subtle"
                      >
                        {{ roleLabel(role) }}
                      </UBadge>
                      <span v-if="user.roles.length === 0" class="text-neutral-500">
                        Chưa có vai trò
                      </span>
                    </div>
                  </td>
                  <td class="px-4 py-3">
                    <UBadge
                      :color="
                        user.status === 'active'
                          ? 'success'
                          : user.status === 'locked'
                            ? 'error'
                            : 'warning'
                      "
                      variant="subtle"
                    >
                      {{ STATUS_LABELS[user.status] ?? user.status }}
                    </UBadge>
                  </td>
                  <td class="px-4 py-3 whitespace-nowrap">{{ formatDate(user.createdAt) }}</td>
                  <td class="px-4 py-3 sm:px-6">
                    <div class="flex flex-wrap justify-end gap-1">
                      <UButton
                        v-if="!isSelf(user)"
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        @click="openPanel({ kind: 'roles', user })"
                      >
                        Vai trò
                      </UButton>
                      <UButton
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        @click="openPanel({ kind: 'sessions', user })"
                      >
                        Phiên
                      </UButton>
                      <UButton
                        v-if="!isSelf(user) && user.status === 'active'"
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        :loading="busyId === user.id"
                        @click="issueInvite(user)"
                      >
                        Mã kích hoạt
                      </UButton>
                      <UButton
                        v-if="!isSelf(user)"
                        size="sm"
                        color="neutral"
                        variant="ghost"
                        @click="openPanel({ kind: 'reset-password', user })"
                      >
                        Đặt lại mật khẩu
                      </UButton>
                      <UButton
                        v-if="!isSelf(user) && user.status !== 'pending_verification'"
                        size="sm"
                        :color="user.status === 'locked' ? 'primary' : 'error'"
                        variant="ghost"
                        @click="openPanel({ kind: 'toggle-status', user })"
                      >
                        {{ user.status === 'locked' ? 'Mở khoá' : 'Khoá' }}
                      </UButton>
                    </div>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div class="flex flex-wrap items-center justify-between gap-3">
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Tổng {{ total }} tài khoản · Trang {{ page }}
          </p>
          <UPagination v-model:page="page" :total="total" :items-per-page="perPage" />
        </div>
      </template>
    </template>
  </div>
</template>
