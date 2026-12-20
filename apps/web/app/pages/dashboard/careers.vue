<script setup lang="ts">
import type {
  AdminUser,
  AlumniProfile,
  CareersSummary,
  Course,
  JobApplication,
  JobPosting,
} from '@lms/api-client';

// Careers and alumni (phase 9, feature 46): staff
// keep the alumni registry with contact consent,
// publish employer job postings and track the
// application funnel; a student reads published
// postings, applies for themselves and follows their
// own applications. No external job board is
// connected and no CV file is stored; the backend
// stays the gate (permissions, lifecycles, deadline,
// one live application per posting).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const isStaff = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR'].some((role) =>
    auth.roles.includes(role),
  ),
);
const isStudent = computed(() => auth.roles.includes('STUDENT'));

const ALUMNI_STATUS_LABELS: Record<string, string> = {
  active: 'Đang hoạt động',
  inactive: 'Không còn hoạt động',
  opted_out: 'Từ chối liên hệ',
};
const JOB_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  published: 'Đang đăng',
  closed: 'Đã đóng',
};
const EMPLOYMENT_LABELS: Record<string, string> = {
  full_time: 'Toàn thời gian',
  part_time: 'Bán thời gian',
  internship: 'Thực tập',
  freelance: 'Freelance',
  contract: 'Hợp đồng',
};
const EXPERIENCE_LABELS: Record<string, string> = {
  entry: 'Mới ra trường',
  junior: 'Junior',
  mid: 'Mid-level',
  senior: 'Senior',
  any: 'Không yêu cầu',
};
const APPLICATION_STATUS_LABELS: Record<string, string> = {
  applied: 'Đã ứng tuyển',
  screening: 'Đang sàng lọc',
  interview: 'Phỏng vấn',
  offer: 'Đã có offer',
  hired: 'Đã nhận việc',
  rejected: 'Không phù hợp',
  withdrawn: 'Đã rút hồ sơ',
};

const tab = ref<'jobs' | 'alumni' | 'applications'>('jobs');
const summary = ref<CareersSummary | null>(null);
const busy = ref<string | null>(null);

// Jobs
const jobs = ref<JobPosting[]>([]);
const jobsTotal = ref(0);
const jobsPage = ref(1);
const jobsPerPage = ref(20);
const jobsLoading = ref(true);
const jobsError = ref<string | null>(null);
const jobSearch = ref('');
const jobStatusFilter = ref('all');
const selectedJob = ref<JobPosting | null>(null);
const coverNote = ref('');
const staffAlumniId = ref('');

const editingJobId = ref<string | null>(null);
const jobEmployer = ref('');
const jobTitle = ref('');
const jobDescription = ref('');
const jobLocation = ref('');
const jobEmployment = ref('full_time');
const jobExperience = ref('any');
const jobSalaryMin = ref('');
const jobSalaryMax = ref('');
const jobOpenings = ref('1');
const jobDeadline = ref('');
const jobContactEmail = ref('');
const jobApplicationUrl = ref('');

// Alumni
const alumni = ref<AlumniProfile[]>([]);
const alumniTotal = ref(0);
const alumniPage = ref(1);
const alumniPerPage = ref(20);
const alumniLoading = ref(false);
const alumniError = ref<string | null>(null);
const alumniSearch = ref('');
const alumniStatusFilter = ref('all');

const editingAlumniId = ref<string | null>(null);
const alumniUserId = ref('');
const alumniCourseId = ref('');
const alumniName = ref('');
const alumniEmail = ref('');
const alumniPhone = ref('');
const alumniYear = ref('');
const alumniCompany = ref('');
const alumniTitle = ref('');
const alumniIndustry = ref('');
const alumniCity = ref('');
const alumniStatus = ref('active');
const alumniConsent = ref(false);
const alumniNote = ref('');

const studentOptions = ref<{ label: string; value: string }[]>([]);
const courseOptions = ref<{ label: string; value: string }[]>([]);
const alumniOptions = ref<{ label: string; value: string }[]>([]);

// Applications
const applications = ref<JobApplication[]>([]);
const applicationsTotal = ref(0);
const applicationsPage = ref(1);
const applicationsPerPage = ref(20);
const applicationsLoading = ref(false);
const applicationsError = ref<string | null>(null);
const applicationSearch = ref('');
const applicationStatusFilter = ref('all');
const selectedApplication = ref<JobApplication | null>(null);
const nextStatus = ref('screening');
const statusNote = ref('');

function formatVnd(value: number): string {
  return `${new Intl.NumberFormat('vi-VN').format(value)} ₫`;
}

function salaryText(job: JobPosting): string {
  if (job.salaryMinVnd != null && job.salaryMaxVnd != null) {
    return `${formatVnd(job.salaryMinVnd)} – ${formatVnd(job.salaryMaxVnd)}`;
  }
  if (job.salaryMinVnd != null) return `Từ ${formatVnd(job.salaryMinVnd)}`;
  if (job.salaryMaxVnd != null) return `Tới ${formatVnd(job.salaryMaxVnd)}`;
  return 'Thoả thuận';
}

async function loadSummary() {
  if (!isStaff.value) return;
  try {
    summary.value = await api.get<CareersSummary>('/api/v1/careers/summary');
  } catch {
    summary.value = null;
  }
}

async function loadJobs() {
  jobsLoading.value = true;
  jobsError.value = null;
  const params = new URLSearchParams({
    page: String(jobsPage.value),
    perPage: String(jobsPerPage.value),
  });
  if (jobSearch.value.trim()) params.set('search', jobSearch.value.trim());
  if (jobStatusFilter.value !== 'all') params.set('status', jobStatusFilter.value);
  try {
    const result = await api.getPage<JobPosting>(`/api/v1/careers/jobs?${params}`);
    jobs.value = result.items;
    jobsTotal.value = result.meta?.total ?? result.items.length;
    if (selectedJob.value) {
      selectedJob.value =
        result.items.find((item) => item.id === selectedJob.value?.id) ??
        selectedJob.value;
    }
  } catch (error) {
    jobsError.value = errorMessage(error);
  } finally {
    jobsLoading.value = false;
  }
}

async function loadAlumni() {
  if (!isStaff.value) return;
  alumniLoading.value = true;
  alumniError.value = null;
  const params = new URLSearchParams({
    page: String(alumniPage.value),
    perPage: String(alumniPerPage.value),
  });
  if (alumniSearch.value.trim()) params.set('search', alumniSearch.value.trim());
  if (alumniStatusFilter.value !== 'all') {
    params.set('status', alumniStatusFilter.value);
  }
  try {
    const result = await api.getPage<AlumniProfile>(
      `/api/v1/careers/alumni?${params}`,
    );
    alumni.value = result.items;
    alumniTotal.value = result.meta?.total ?? result.items.length;
    alumniOptions.value = result.items.map((item) => ({
      label: item.fullName,
      value: item.id,
    }));
  } catch (error) {
    alumniError.value = errorMessage(error);
  } finally {
    alumniLoading.value = false;
  }
}

async function loadApplications() {
  applicationsLoading.value = true;
  applicationsError.value = null;
  const params = new URLSearchParams({
    page: String(applicationsPage.value),
    perPage: String(applicationsPerPage.value),
  });
  if (applicationSearch.value.trim()) {
    params.set('search', applicationSearch.value.trim());
  }
  if (applicationStatusFilter.value !== 'all') {
    params.set('status', applicationStatusFilter.value);
  }
  try {
    const result = await api.getPage<JobApplication>(
      `/api/v1/careers/applications?${params}`,
    );
    applications.value = result.items;
    applicationsTotal.value = result.meta?.total ?? result.items.length;
    if (selectedApplication.value) {
      selectedApplication.value =
        result.items.find((item) => item.id === selectedApplication.value?.id) ??
        selectedApplication.value;
    }
  } catch (error) {
    applicationsError.value = errorMessage(error);
  } finally {
    applicationsLoading.value = false;
  }
}

async function loadOptions() {
  if (!isStaff.value) return;
  try {
    const students = await api.getPage<AdminUser>(
      '/api/v1/admin/users?page=1&perPage=100&role=STUDENT&status=active',
    );
    studentOptions.value = students.items.map((user) => ({
      label: user.fullName,
      value: user.id,
    }));
  } catch {
    studentOptions.value = [];
  }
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
  await Promise.all([
    loadJobs(),
    loadSummary(),
    loadAlumni(),
    loadApplications(),
  ]);
}

// --- Job form -------------------------------------------------------

function resetJobForm() {
  editingJobId.value = null;
  jobEmployer.value = '';
  jobTitle.value = '';
  jobDescription.value = '';
  jobLocation.value = '';
  jobEmployment.value = 'full_time';
  jobExperience.value = 'any';
  jobSalaryMin.value = '';
  jobSalaryMax.value = '';
  jobOpenings.value = '1';
  jobDeadline.value = '';
  jobContactEmail.value = '';
  jobApplicationUrl.value = '';
}

function editJob(job: JobPosting) {
  editingJobId.value = job.id;
  jobEmployer.value = job.employerName;
  jobTitle.value = job.title;
  jobDescription.value = job.description;
  jobLocation.value = job.location ?? '';
  jobEmployment.value = job.employmentType;
  jobExperience.value = job.experienceLevel;
  jobSalaryMin.value = job.salaryMinVnd?.toString() ?? '';
  jobSalaryMax.value = job.salaryMaxVnd?.toString() ?? '';
  jobOpenings.value = String(job.openings);
  jobDeadline.value = job.applicationDeadline ?? '';
  jobContactEmail.value = job.contactEmail ?? '';
  jobApplicationUrl.value = job.applicationUrl ?? '';
}

async function saveJob() {
  if (!jobEmployer.value.trim() || !jobTitle.value.trim() || !jobDescription.value.trim()) {
    toast.add({
      title: 'Nhập nhà tuyển dụng, vị trí và mô tả công việc trước.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save-job';
  const body = {
    employerName: jobEmployer.value.trim(),
    title: jobTitle.value.trim(),
    description: jobDescription.value.trim(),
    location: jobLocation.value.trim() || undefined,
    employmentType: jobEmployment.value,
    experienceLevel: jobExperience.value,
    salaryMinVnd: jobSalaryMin.value ? Number(jobSalaryMin.value) : undefined,
    salaryMaxVnd: jobSalaryMax.value ? Number(jobSalaryMax.value) : undefined,
    openings: jobOpenings.value ? Number(jobOpenings.value) : undefined,
    applicationDeadline: jobDeadline.value || undefined,
    contactEmail: jobContactEmail.value.trim() || undefined,
    applicationUrl: jobApplicationUrl.value.trim() || undefined,
  };
  try {
    if (editingJobId.value) {
      await api.put<JobPosting>(`/api/v1/careers/jobs/${editingJobId.value}`, body);
      toast.add({ title: 'Đã cập nhật tin tuyển dụng.', color: 'success' });
    } else {
      const created = await api.post<JobPosting>('/api/v1/careers/jobs', body);
      toast.add({
        title: 'Đã tạo tin nháp. Đăng tin để học viên nhìn thấy.',
        color: 'success',
      });
      selectedJob.value = created;
    }
    resetJobForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function transitionJob(job: JobPosting, action: 'publish' | 'close') {
  busy.value = `${action}-${job.id}`;
  try {
    selectedJob.value = await api.post<JobPosting>(
      `/api/v1/careers/jobs/${job.id}/${action}`,
      {},
    );
    toast.add({
      title:
        action === 'publish'
          ? 'Đã đăng tin tuyển dụng cho học viên.'
          : 'Đã đóng tin tuyển dụng.',
      color: 'success',
    });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeJob(job: JobPosting) {
  busy.value = `remove-job-${job.id}`;
  try {
    await api.delete(`/api/v1/careers/jobs/${job.id}`);
    toast.add({ title: 'Đã xoá tin nháp.', color: 'success' });
    if (selectedJob.value?.id === job.id) selectedJob.value = null;
    if (editingJobId.value === job.id) resetJobForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function applyToJob() {
  if (!selectedJob.value) return;
  if (isStaff.value && !staffAlumniId.value) {
    toast.add({
      title: 'Chọn cựu học viên để ghi nhận hồ sơ ứng tuyển.',
      color: 'error',
    });
    return;
  }
  busy.value = 'apply';
  try {
    await api.post<JobApplication>('/api/v1/careers/applications', {
      jobId: selectedJob.value.id,
      alumniId: isStaff.value ? staffAlumniId.value : undefined,
      coverNote: coverNote.value.trim() || undefined,
    });
    toast.add({
      title: isStaff.value
        ? 'Đã ghi nhận hồ sơ ứng tuyển cho cựu học viên.'
        : 'Đã gửi hồ sơ ứng tuyển. Theo dõi trạng thái ở mục Hồ sơ ứng tuyển.',
      color: 'success',
    });
    coverNote.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

// --- Alumni form ----------------------------------------------------

function resetAlumniForm() {
  editingAlumniId.value = null;
  alumniUserId.value = '';
  alumniCourseId.value = '';
  alumniName.value = '';
  alumniEmail.value = '';
  alumniPhone.value = '';
  alumniYear.value = '';
  alumniCompany.value = '';
  alumniTitle.value = '';
  alumniIndustry.value = '';
  alumniCity.value = '';
  alumniStatus.value = 'active';
  alumniConsent.value = false;
  alumniNote.value = '';
}

function editAlumni(profile: AlumniProfile) {
  editingAlumniId.value = profile.id;
  alumniUserId.value = profile.userId ?? '';
  alumniCourseId.value = profile.courseId ?? '';
  alumniName.value = profile.fullName;
  alumniEmail.value = profile.email ?? '';
  alumniPhone.value = profile.phone ?? '';
  alumniYear.value = profile.graduationYear?.toString() ?? '';
  alumniCompany.value = profile.currentCompany ?? '';
  alumniTitle.value = profile.currentTitle ?? '';
  alumniIndustry.value = profile.industry ?? '';
  alumniCity.value = profile.city ?? '';
  alumniStatus.value = profile.status;
  alumniConsent.value = profile.contactConsent;
  alumniNote.value = profile.note ?? '';
}

async function saveAlumni() {
  if (!alumniName.value.trim()) {
    toast.add({ title: 'Nhập họ tên cựu học viên trước.', color: 'error' });
    return;
  }
  if (!alumniEmail.value.trim() && !alumniPhone.value.trim()) {
    toast.add({
      title: 'Nhập email hoặc số điện thoại để trung tâm liên hệ được.',
      color: 'error',
    });
    return;
  }
  busy.value = 'save-alumni';
  const body = {
    userId: alumniUserId.value || undefined,
    courseId: alumniCourseId.value || undefined,
    fullName: alumniName.value.trim(),
    email: alumniEmail.value.trim() || undefined,
    phone: alumniPhone.value.trim() || undefined,
    graduationYear: alumniYear.value ? Number(alumniYear.value) : undefined,
    currentCompany: alumniCompany.value.trim() || undefined,
    currentTitle: alumniTitle.value.trim() || undefined,
    industry: alumniIndustry.value.trim() || undefined,
    city: alumniCity.value.trim() || undefined,
    status: alumniStatus.value,
    contactConsent: alumniConsent.value,
    note: alumniNote.value.trim() || undefined,
  };
  try {
    if (editingAlumniId.value) {
      await api.put<AlumniProfile>(
        `/api/v1/careers/alumni/${editingAlumniId.value}`,
        body,
      );
      toast.add({ title: 'Đã cập nhật hồ sơ cựu học viên.', color: 'success' });
    } else {
      await api.post<AlumniProfile>('/api/v1/careers/alumni', body);
      toast.add({ title: 'Đã thêm cựu học viên.', color: 'success' });
    }
    resetAlumniForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function removeAlumni(profile: AlumniProfile) {
  busy.value = `remove-alumni-${profile.id}`;
  try {
    await api.delete(`/api/v1/careers/alumni/${profile.id}`);
    toast.add({ title: 'Đã xoá hồ sơ cựu học viên.', color: 'success' });
    if (editingAlumniId.value === profile.id) resetAlumniForm();
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

// --- Applications ---------------------------------------------------

async function moveApplication() {
  if (!selectedApplication.value) return;
  busy.value = 'move-application';
  try {
    selectedApplication.value = await api.put<JobApplication>(
      `/api/v1/careers/applications/${selectedApplication.value.id}/status`,
      {
        status: nextStatus.value,
        statusNote: statusNote.value.trim() || undefined,
      },
    );
    toast.add({ title: 'Đã cập nhật trạng thái hồ sơ.', color: 'success' });
    statusNote.value = '';
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function withdrawApplication(application: JobApplication) {
  busy.value = `withdraw-${application.id}`;
  try {
    await api.put<JobApplication>(
      `/api/v1/careers/applications/${application.id}/status`,
      { status: 'withdrawn' },
    );
    toast.add({ title: 'Đã rút hồ sơ ứng tuyển.', color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([jobsPage, jobsPerPage, jobStatusFilter], loadJobs);
watch([alumniPage, alumniPerPage, alumniStatusFilter], loadAlumni);
watch(
  [applicationsPage, applicationsPerPage, applicationStatusFilter],
  loadApplications,
);
onMounted(async () => {
  await Promise.all([reloadAll(), loadOptions()]);
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Việc làm & cựu học viên</h1>
      <p class="text-sm text-muted">
        <template v-if="isStaff">
          Quản lý hồ sơ cựu học viên (kèm đồng ý liên hệ), đăng tin tuyển
          dụng của doanh nghiệp đối tác cho học viên và theo dõi hồ sơ ứng
          tuyển tới khi nhận việc.
        </template>
        <template v-else>
          Xem tin tuyển dụng đang đăng của trung tâm, ứng tuyển và theo dõi
          trạng thái hồ sơ của bạn.
        </template>
        Trang này không nối sàn việc làm bên ngoài và không lưu tệp CV.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Cựu học viên / Đang có việc</p>
        <p class="text-2xl font-bold">
          {{ summary.alumniTotal }} / {{ summary.alumniEmployed }}
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tin đang đăng / Sắp hết hạn</p>
        <p class="text-2xl font-bold">
          {{ summary.jobsPublished }} /
          <span :class="summary.jobsClosingSoon ? 'text-error' : ''">
            {{ summary.jobsClosingSoon }}
          </span>
        </p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hồ sơ đang xử lý</p>
        <p class="text-2xl font-bold">{{ summary.applicationsOpen }}</p>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã nhận việc</p>
        <p class="text-2xl font-bold">{{ summary.applicationsHired }}</p>
      </div>
    </div>

    <div class="flex flex-wrap gap-2">
      <UButton
        :variant="tab === 'jobs' ? 'solid' : 'soft'"
        icon="i-lucide-briefcase"
        @click="tab = 'jobs'"
      >
        Tin tuyển dụng
      </UButton>
      <UButton
        v-if="isStaff"
        :variant="tab === 'alumni' ? 'solid' : 'soft'"
        icon="i-lucide-graduation-cap"
        @click="tab = 'alumni'"
      >
        Cựu học viên
      </UButton>
      <UButton
        :variant="tab === 'applications' ? 'solid' : 'soft'"
        icon="i-lucide-file-text"
        @click="tab = 'applications'"
      >
        Hồ sơ ứng tuyển
      </UButton>
    </div>

    <!-- Jobs tab -->
    <section v-if="tab === 'jobs'" class="space-y-4">
      <UAlert
        v-if="jobsError"
        color="error"
        variant="soft"
        :title="jobsError"
        :actions="[{ label: 'Thử lại', onClick: loadJobs }]"
      />

      <div v-if="isStaff" class="space-y-3">
        <h2 class="font-semibold">
          {{ editingJobId ? 'Sửa tin tuyển dụng' : 'Tạo tin tuyển dụng (nháp)' }}
        </h2>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Nhà tuyển dụng">
            <UInput v-model="jobEmployer" class="w-52" />
          </UFormField>
          <UFormField label="Vị trí">
            <UInput v-model="jobTitle" class="w-52" />
          </UFormField>
          <UFormField label="Địa điểm">
            <UInput v-model="jobLocation" class="w-44" />
          </UFormField>
          <UFormField label="Hình thức">
            <USelect
              v-model="jobEmployment"
              :items="
                Object.entries(EMPLOYMENT_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-40"
            />
          </UFormField>
          <UFormField label="Kinh nghiệm">
            <USelect
              v-model="jobExperience"
              :items="
                Object.entries(EXPERIENCE_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-40"
            />
          </UFormField>
          <UFormField label="Lương từ (VNĐ/tháng)">
            <UInput v-model="jobSalaryMin" type="number" class="w-40" />
          </UFormField>
          <UFormField label="Lương tới (VNĐ/tháng)">
            <UInput v-model="jobSalaryMax" type="number" class="w-40" />
          </UFormField>
          <UFormField label="Số lượng tuyển">
            <UInput v-model="jobOpenings" type="number" class="w-28" />
          </UFormField>
          <UFormField label="Hạn ứng tuyển">
            <UInput v-model="jobDeadline" type="date" class="w-44" />
          </UFormField>
          <UFormField label="Email liên hệ">
            <UInput v-model="jobContactEmail" class="w-52" />
          </UFormField>
          <UFormField label="Liên kết ứng tuyển (https)">
            <UInput v-model="jobApplicationUrl" class="w-64" />
          </UFormField>
          <UFormField label="Mô tả công việc" class="w-full">
            <UTextarea v-model="jobDescription" class="w-full" :rows="4" />
          </UFormField>
          <UButton
            icon="i-lucide-briefcase"
            :loading="busy === 'save-job'"
            @click="saveJob"
          >
            {{ editingJobId ? 'Lưu thay đổi' : 'Tạo tin nháp' }}
          </UButton>
          <UButton v-if="editingJobId" variant="soft" @click="resetJobForm">
            Huỷ sửa
          </UButton>
        </div>
      </div>

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm vị trí / nhà tuyển dụng / địa điểm">
          <UInput v-model="jobSearch" class="w-72" @keyup.enter="loadJobs" />
        </UFormField>
        <UFormField v-if="isStaff" label="Trạng thái">
          <USelect
            v-model="jobStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(JOB_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-40"
          />
        </UFormField>
        <UButton icon="i-lucide-search" variant="soft" @click="loadJobs">
          Tìm
        </UButton>
        <USelect
          v-model="jobsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="jobsLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!jobs.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có tin tuyển dụng nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Vị trí · Nhà tuyển dụng</th>
              <th class="px-4 py-3">Địa điểm · Hình thức</th>
              <th class="px-4 py-3">Mức lương</th>
              <th class="px-4 py-3">Hạn ứng tuyển</th>
              <th class="px-4 py-3">Trạng thái · Hồ sơ</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="job in jobs"
              :key="job.id"
              class="border-t"
              :class="selectedJob?.id === job.id ? 'bg-muted/30' : ''"
            >
              <td class="px-4 py-3 font-medium">
                {{ job.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ job.employerName }} · tuyển {{ job.openings }} người ·
                  {{ EXPERIENCE_LABELS[job.experienceLevel] ?? job.experienceLevel }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ job.location ?? '—' }}
                <span class="block text-xs text-muted">
                  {{ EMPLOYMENT_LABELS[job.employmentType] ?? job.employmentType }}
                </span>
              </td>
              <td class="px-4 py-3">{{ salaryText(job) }}</td>
              <td class="px-4 py-3">{{ job.applicationDeadline ?? '—' }}</td>
              <td class="px-4 py-3">
                {{ JOB_STATUS_LABELS[job.status] ?? job.status }}
                <span class="block text-xs text-muted">
                  {{ job.applicationCount }} hồ sơ
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex justify-end gap-2">
                  <UButton
                    size="sm"
                    icon="i-lucide-eye"
                    @click="selectedJob = job"
                  >
                    Xem / ứng tuyển
                  </UButton>
                  <template v-if="isStaff">
                    <UButton
                      v-if="job.status !== 'closed'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-pencil"
                      @click="editJob(job)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="job.status === 'draft'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-send"
                      :loading="busy === `publish-${job.id}`"
                      @click="transitionJob(job, 'publish')"
                    >
                      Đăng tin
                    </UButton>
                    <UButton
                      v-if="job.status === 'published'"
                      size="sm"
                      variant="soft"
                      icon="i-lucide-ban"
                      :loading="busy === `close-${job.id}`"
                      @click="transitionJob(job, 'close')"
                    >
                      Đóng tin
                    </UButton>
                    <UButton
                      v-if="job.status === 'draft'"
                      size="sm"
                      color="error"
                      variant="soft"
                      icon="i-lucide-trash-2"
                      :loading="busy === `remove-job-${job.id}`"
                      @click="removeJob(job)"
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
        v-if="jobsTotal > jobsPerPage"
        v-model:page="jobsPage"
        :total="jobsTotal"
        :items-per-page="jobsPerPage"
      />

      <section v-if="selectedJob" class="space-y-4 rounded-lg border p-4">
        <div>
          <h2 class="font-semibold">
            {{ selectedJob.title }} · {{ selectedJob.employerName }} —
            {{ JOB_STATUS_LABELS[selectedJob.status] ?? selectedJob.status }}
          </h2>
          <p class="text-sm text-muted">
            {{ selectedJob.location ?? '—' }} ·
            {{ EMPLOYMENT_LABELS[selectedJob.employmentType] }} ·
            {{ EXPERIENCE_LABELS[selectedJob.experienceLevel] }} ·
            {{ salaryText(selectedJob) }} · tuyển {{ selectedJob.openings }}
            người
            <span v-if="selectedJob.applicationDeadline">
              · hạn {{ selectedJob.applicationDeadline }}
            </span>
            <span v-if="selectedJob.contactEmail">
              · {{ selectedJob.contactEmail }}
            </span>
          </p>
          <p class="mt-2 whitespace-pre-line text-sm">
            {{ selectedJob.description }}
          </p>
          <a
            v-if="selectedJob.applicationUrl"
            :href="selectedJob.applicationUrl"
            target="_blank"
            rel="noopener noreferrer"
            class="text-sm text-primary underline"
          >
            Liên kết ứng tuyển của nhà tuyển dụng
          </a>
        </div>
        <div
          v-if="selectedJob.status === 'published' && (isStudent || isStaff)"
          class="flex flex-wrap items-end gap-3"
        >
          <UFormField v-if="isStaff" label="Cựu học viên ứng tuyển">
            <USelect
              v-model="staffAlumniId"
              :items="alumniOptions"
              class="w-56"
              placeholder="Chọn cựu học viên"
            />
          </UFormField>
          <UFormField label="Thư giới thiệu ngắn (tuỳ chọn)">
            <UInput v-model="coverNote" class="w-96" />
          </UFormField>
          <UButton
            icon="i-lucide-send"
            :loading="busy === 'apply'"
            @click="applyToJob"
          >
            {{ isStaff ? 'Ghi nhận hồ sơ' : 'Ứng tuyển' }}
          </UButton>
        </div>
      </section>
    </section>

    <!-- Alumni tab -->
    <section v-if="tab === 'alumni' && isStaff" class="space-y-4">
      <UAlert
        v-if="alumniError"
        color="error"
        variant="soft"
        :title="alumniError"
        :actions="[{ label: 'Thử lại', onClick: loadAlumni }]"
      />

      <div class="space-y-3">
        <h2 class="font-semibold">
          {{ editingAlumniId ? 'Sửa hồ sơ cựu học viên' : 'Thêm cựu học viên' }}
        </h2>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Họ tên">
            <UInput v-model="alumniName" class="w-52" />
          </UFormField>
          <UFormField label="Email">
            <UInput v-model="alumniEmail" class="w-52" />
          </UFormField>
          <UFormField label="Số điện thoại">
            <UInput v-model="alumniPhone" class="w-40" />
          </UFormField>
          <UFormField label="Tài khoản học viên (tuỳ chọn)">
            <USelect
              v-model="alumniUserId"
              :items="[{ label: 'Không gắn tài khoản', value: '' }, ...studentOptions]"
              class="w-52"
            />
          </UFormField>
          <UFormField label="Khoá đã học (tuỳ chọn)">
            <USelect
              v-model="alumniCourseId"
              :items="[{ label: 'Không chọn khoá', value: '' }, ...courseOptions]"
              class="w-52"
            />
          </UFormField>
          <UFormField label="Năm tốt nghiệp">
            <UInput v-model="alumniYear" type="number" class="w-32" />
          </UFormField>
          <UFormField label="Công ty hiện tại">
            <UInput v-model="alumniCompany" class="w-52" />
          </UFormField>
          <UFormField label="Chức danh hiện tại">
            <UInput v-model="alumniTitle" class="w-44" />
          </UFormField>
          <UFormField label="Ngành">
            <UInput v-model="alumniIndustry" class="w-40" />
          </UFormField>
          <UFormField label="Thành phố">
            <UInput v-model="alumniCity" class="w-40" />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect
              v-model="alumniStatus"
              :items="
                Object.entries(ALUMNI_STATUS_LABELS).map(([value, label]) => ({
                  label,
                  value,
                }))
              "
              class="w-48"
            />
          </UFormField>
          <UFormField label="Đồng ý cho trung tâm liên hệ">
            <USwitch v-model="alumniConsent" />
          </UFormField>
          <UFormField label="Ghi chú">
            <UInput v-model="alumniNote" class="w-64" />
          </UFormField>
          <UButton
            icon="i-lucide-graduation-cap"
            :loading="busy === 'save-alumni'"
            @click="saveAlumni"
          >
            {{ editingAlumniId ? 'Lưu thay đổi' : 'Thêm cựu học viên' }}
          </UButton>
          <UButton v-if="editingAlumniId" variant="soft" @click="resetAlumniForm">
            Huỷ sửa
          </UButton>
        </div>
      </div>

      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Tìm tên / email / SĐT / công ty / chức danh">
          <UInput v-model="alumniSearch" class="w-80" @keyup.enter="loadAlumni" />
        </UFormField>
        <UFormField label="Trạng thái">
          <USelect
            v-model="alumniStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(ALUMNI_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-48"
          />
        </UFormField>
        <UButton icon="i-lucide-search" variant="soft" @click="loadAlumni">
          Tìm
        </UButton>
        <USelect
          v-model="alumniPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="alumniLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!alumni.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có cựu học viên nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Cựu học viên</th>
              <th class="px-4 py-3">Khoá · Năm tốt nghiệp</th>
              <th class="px-4 py-3">Công việc hiện tại</th>
              <th class="px-4 py-3">Trạng thái · Liên hệ</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="profile in alumni" :key="profile.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ profile.fullName }}
                <span class="block text-xs font-normal text-muted">
                  {{ profile.email ?? profile.phone ?? '' }}
                  <template v-if="profile.applicationCount">
                    · {{ profile.applicationCount }} hồ sơ ứng tuyển
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ profile.courseName ?? '—' }}
                <span class="block text-xs text-muted">
                  {{ profile.graduationYear ?? '—' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ profile.currentTitle ?? '—' }}
                <span class="block text-xs text-muted">
                  {{ profile.currentCompany ?? '' }}
                  <template v-if="profile.city">· {{ profile.city }}</template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ ALUMNI_STATUS_LABELS[profile.status] ?? profile.status }}
                <span class="block text-xs text-muted">
                  {{ profile.contactConsent ? 'Đồng ý liên hệ' : 'Chưa đồng ý liên hệ' }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex justify-end gap-2">
                  <UButton
                    size="sm"
                    variant="soft"
                    icon="i-lucide-pencil"
                    @click="editAlumni(profile)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="profile.status !== 'active'"
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-trash-2"
                    :loading="busy === `remove-alumni-${profile.id}`"
                    @click="removeAlumni(profile)"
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
        v-if="alumniTotal > alumniPerPage"
        v-model:page="alumniPage"
        :total="alumniTotal"
        :items-per-page="alumniPerPage"
      />
    </section>

    <!-- Applications tab -->
    <section v-if="tab === 'applications'" class="space-y-4">
      <UAlert
        v-if="applicationsError"
        color="error"
        variant="soft"
        :title="applicationsError"
        :actions="[{ label: 'Thử lại', onClick: loadApplications }]"
      />

      <div class="flex flex-wrap items-end gap-3">
        <UFormField v-if="isStaff" label="Tìm người ứng tuyển / email">
          <UInput
            v-model="applicationSearch"
            class="w-72"
            @keyup.enter="loadApplications"
          />
        </UFormField>
        <UFormField label="Trạng thái">
          <USelect
            v-model="applicationStatusFilter"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(APPLICATION_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-48"
          />
        </UFormField>
        <UButton icon="i-lucide-search" variant="soft" @click="loadApplications">
          Tìm
        </UButton>
        <USelect
          v-model="applicationsPerPage"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>

      <div v-if="applicationsLoading" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!applications.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có hồ sơ ứng tuyển nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Người ứng tuyển</th>
              <th class="px-4 py-3">Vị trí · Nhà tuyển dụng</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="application in applications"
              :key="application.id"
              class="border-t"
              :class="
                selectedApplication?.id === application.id ? 'bg-muted/30' : ''
              "
            >
              <td class="px-4 py-3 font-medium">
                {{ application.applicantName }}
                <span class="block text-xs font-normal text-muted">
                  {{ application.applicantEmail ?? '' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ application.jobTitle ?? '—' }}
                <span class="block text-xs text-muted">
                  {{ application.employerName ?? '' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  APPLICATION_STATUS_LABELS[application.status] ??
                  application.status
                }}
                <span v-if="application.statusNote" class="block text-xs text-muted">
                  {{ application.statusNote }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex justify-end gap-2">
                  <UButton
                    v-if="isStaff"
                    size="sm"
                    icon="i-lucide-list-checks"
                    @click="selectedApplication = application"
                  >
                    Xử lý
                  </UButton>
                  <UButton
                    v-if="
                      isStudent &&
                      !['hired', 'rejected', 'withdrawn'].includes(
                        application.status,
                      )
                    "
                    size="sm"
                    color="error"
                    variant="soft"
                    icon="i-lucide-undo-2"
                    :loading="busy === `withdraw-${application.id}`"
                    @click="withdrawApplication(application)"
                  >
                    Rút hồ sơ
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>

      <UPagination
        v-if="applicationsTotal > applicationsPerPage"
        v-model:page="applicationsPage"
        :total="applicationsTotal"
        :items-per-page="applicationsPerPage"
      />

      <section
        v-if="selectedApplication && isStaff"
        class="space-y-4 rounded-lg border p-4"
      >
        <div>
          <h2 class="font-semibold">
            {{ selectedApplication.applicantName }} ·
            {{ selectedApplication.jobTitle ?? '—' }} —
            {{
              APPLICATION_STATUS_LABELS[selectedApplication.status] ??
              selectedApplication.status
            }}
          </h2>
          <p v-if="selectedApplication.coverNote" class="text-sm text-muted">
            Thư giới thiệu: {{ selectedApplication.coverNote }}
          </p>
        </div>
        <div
          v-if="
            !['hired', 'rejected', 'withdrawn'].includes(
              selectedApplication.status,
            )
          "
          class="flex flex-wrap items-end gap-3"
        >
          <UFormField label="Chuyển trạng thái">
            <USelect
              v-model="nextStatus"
              :items="
                ['screening', 'interview', 'offer', 'hired', 'rejected'].map(
                  (value) => ({
                    label: APPLICATION_STATUS_LABELS[value],
                    value,
                  }),
                )
              "
              class="w-48"
            />
          </UFormField>
          <UFormField label="Ghi chú trạng thái">
            <UInput v-model="statusNote" class="w-80" />
          </UFormField>
          <UButton
            icon="i-lucide-check"
            :loading="busy === 'move-application'"
            @click="moveApplication"
          >
            Cập nhật trạng thái
          </UButton>
        </div>
      </section>
    </section>
  </div>
</template>
