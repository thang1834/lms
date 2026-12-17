<script setup lang="ts">
import type {
  AnswerKeyExport,
  OfflineExamPackage,
  OfflineExamSubmission,
  OfflinePackageCreated,
  OfflinePackageDownload,
  PaperExamExport,
  Quiz,
} from '@lms/api-client';

// Paper exam export and encrypted offline packages
// (feature 100, issue #172): staff draw one paper from a
// quiz and fan it into shuffled paper exam codes (ma de),
// print the student paper and the answer key separately,
// and preload the sealed AES-256-GCM package into a
// computer room without network. The per-package key is
// shown once at creation; offline submissions sync back
// with a hash the server verifies before grading.
const api = useApi();
const toast = useToast();

const packages = ref<OfflineExamPackage[]>([]);
const quizzes = ref<Quiz[]>([]);
const loading = ref(true);
const creating = ref(false);
const form = reactive({
  quizId: '',
  code: '',
  title: '',
  variantCount: 4,
  validityHours: 72,
});
const created = ref<OfflinePackageCreated | null>(null);

const selected = ref<OfflineExamPackage | null>(null);
const variantCode = ref('');
const paper = ref<PaperExamExport | null>(null);
const answerKey = ref<AnswerKeyExport | null>(null);
const download = ref<OfflinePackageDownload | null>(null);
const submissions = ref<OfflineExamSubmission[]>([]);

function notifyError(error: unknown) {
  toast.add({ title: errorMessage(error), color: 'error' });
}

function formatDateTime(value: string | null): string {
  if (!value) return '—';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

const quizOptions = computed(() =>
  quizzes.value.map((quiz) => ({
    label: `${quiz.title} · ${quiz.classCode} · ${quiz.subjectName} (${quiz.totalQuestions} câu)`,
    value: quiz.id,
  })),
);
const variantOptions = computed(() =>
  (selected.value?.variantCodes ?? []).map((code) => ({
    label: `Mã đề ${code}`,
    value: code,
  })),
);

async function loadPackages() {
  loading.value = true;
  try {
    const result = await api.getPage<OfflineExamPackage>(
      '/api/v1/offline-packages?page=1&perPage=100',
    );
    packages.value = result.items;
  } catch (error) {
    notifyError(error);
  } finally {
    loading.value = false;
  }
}

async function loadQuizzes() {
  try {
    const result = await api.getPage<Quiz>('/api/v1/quizzes?page=1&perPage=100');
    quizzes.value = result.items;
    form.quizId = result.items[0]?.id ?? '';
  } catch {
    quizzes.value = [];
  }
}

async function createPackage() {
  if (!form.quizId) return;
  creating.value = true;
  try {
    created.value = await api.post<OfflinePackageCreated>(
      `/api/v1/quizzes/${form.quizId}/offline-packages`,
      {
        code: form.code.trim() || null,
        title: form.title.trim() || null,
        variantCount: form.variantCount,
        validityHours: form.validityHours,
      },
    );
    toast.add({
      title: 'Đã tạo gói đề. Hãy lưu khoá gói đề ngay — khoá chỉ hiện một lần.',
      color: 'success',
    });
    await loadPackages();
    selectPackage(created.value.package);
  } catch (error) {
    notifyError(error);
  } finally {
    creating.value = false;
  }
}

function selectPackage(pkg: OfflineExamPackage) {
  selected.value = pkg;
  variantCode.value = pkg.variantCodes[0] ?? '';
  paper.value = null;
  answerKey.value = null;
  download.value = null;
  void loadSubmissions(pkg.id);
}

async function loadSubmissions(packageId: string) {
  try {
    const result = await api.getPage<OfflineExamSubmission>(
      `/api/v1/offline-packages/${packageId}/submissions?page=1&perPage=100`,
    );
    submissions.value = result.items;
  } catch {
    submissions.value = [];
  }
}

async function viewPaper() {
  if (!selected.value) return;
  try {
    paper.value = await api.get<PaperExamExport>(
      `/api/v1/offline-packages/${selected.value.id}/paper?variantCode=${variantCode.value}`,
    );
    answerKey.value = null;
  } catch (error) {
    notifyError(error);
  }
}

async function viewAnswerKey() {
  if (!selected.value) return;
  try {
    answerKey.value = await api.get<AnswerKeyExport>(
      `/api/v1/offline-packages/${selected.value.id}/answer-key?variantCode=${variantCode.value}`,
    );
    paper.value = null;
  } catch (error) {
    notifyError(error);
  }
}

async function viewDownload() {
  if (!selected.value) return;
  try {
    download.value = await api.get<OfflinePackageDownload>(
      `/api/v1/offline-packages/${selected.value.id}/download`,
    );
  } catch (error) {
    notifyError(error);
  }
}

async function revokePackage(pkg: OfflineExamPackage) {
  try {
    const revoked = await api.post<OfflineExamPackage>(
      `/api/v1/offline-packages/${pkg.id}/revoke`,
      {},
    );
    toast.add({ title: `Đã thu hồi gói đề ${revoked.code}.`, color: 'success' });
    await loadPackages();
    if (selected.value?.id === pkg.id) selectPackage(revoked);
  } catch (error) {
    notifyError(error);
  }
}

function printPaper() {
  window.print();
}

function optionLabel(index: number): string {
  return String.fromCharCode(65 + index);
}

onMounted(() => {
  void loadPackages();
  void loadQuizzes();
});
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Đề giấy &amp; gói đề offline</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Sinh nhiều mã đề xáo trộn từ một bài kiểm tra để in giấy, đáp án tách
        riêng khỏi đề học viên. Gói đề mã hoá AES-256-GCM tải trước cho phòng
        máy không mạng; bài làm offline đồng bộ về khi có mạng và được kiểm tra
        mã băm chống sửa bài sau nộp.
      </p>
    </div>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Tạo gói đề mới</h2>
      </template>
      <div class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        <UFormField label="Bài kiểm tra" required>
          <USelect
            v-model="form.quizId"
            :items="quizOptions"
            class="w-full"
            placeholder="Chọn bài kiểm tra"
          />
        </UFormField>
        <UFormField label="Mã gói đề" hint="Để trống để hệ thống tự sinh.">
          <UInput v-model="form.code" class="w-full" placeholder="VD: GK1-TOAN-2026" />
        </UFormField>
        <UFormField label="Tiêu đề in trên đề" hint="Để trống dùng tên bài kiểm tra.">
          <UInput v-model="form.title" class="w-full" placeholder="Kiểm tra giữa kỳ" />
        </UFormField>
        <UFormField label="Số mã đề (1–20)">
          <UInput v-model.number="form.variantCount" type="number" min="1" max="20" class="w-full" />
        </UFormField>
        <UFormField label="Hiệu lực gói (giờ, 1–720)">
          <UInput v-model.number="form.validityHours" type="number" min="1" max="720" class="w-full" />
        </UFormField>
        <div class="flex items-end">
          <UButton icon="i-lucide-package-plus" :loading="creating" :disabled="!form.quizId" @click="createPackage">
            Tạo gói đề
          </UButton>
        </div>
      </div>
      <UAlert
        v-if="created"
        class="mt-4"
        color="warning"
        variant="soft"
        icon="i-lucide-key-round"
        title="Khoá gói đề (chỉ hiện một lần)"
        :description="`Gói ${created.package.code} · khoá hex: ${created.packageKeyHex}. Cấp khoá cho máy phòng thi qua kênh riêng, không gửi kèm gói đề. Mất khoá phải tạo gói mới.`"
      />
    </UCard>

    <UCard>
      <template #header>
        <h2 class="font-semibold">Gói đề đã tạo</h2>
      </template>
      <p v-if="loading" class="text-sm text-neutral-500">Đang tải gói đề…</p>
      <p v-else-if="packages.length === 0" class="text-sm text-neutral-500 dark:text-neutral-400">
        Chưa có gói đề giấy/offline nào. Tạo gói đầu tiên từ một bài kiểm tra ở trên.
      </p>
      <div v-else class="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
        <div
          v-for="pkg in packages"
          :key="pkg.id"
          class="flex flex-col gap-2 rounded-lg border p-4"
          :class="selected?.id === pkg.id
            ? 'border-primary-500 dark:border-primary-400'
            : 'border-neutral-200 dark:border-neutral-800'"
        >
          <div class="flex items-start justify-between gap-2">
            <div>
              <p class="font-semibold">{{ pkg.title }}</p>
              <p class="text-xs text-neutral-500">
                {{ pkg.code }} · {{ pkg.classCode }} · {{ pkg.subjectName }}
              </p>
            </div>
            <UBadge :color="pkg.status === 'sealed' ? 'success' : 'error'" variant="soft">
              {{ pkg.status === 'sealed' ? 'Đang hiệu lực' : 'Đã thu hồi' }}
            </UBadge>
          </div>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            {{ pkg.variantCount }} mã đề ({{ pkg.variantCodes.join(', ') }}) ·
            {{ pkg.totalQuestions }} câu · {{ pkg.durationMinutes }} phút ·
            hết hạn {{ formatDateTime(pkg.expiresAt) }} ·
            {{ pkg.submissionCount }} bài đã đồng bộ
          </p>
          <div class="mt-auto flex gap-2 pt-2">
            <UButton size="sm" variant="soft" icon="i-lucide-eye" @click="selectPackage(pkg)">
              Xem chi tiết
            </UButton>
            <UButton
              v-if="pkg.status === 'sealed'"
              size="sm"
              color="error"
              variant="soft"
              icon="i-lucide-ban"
              @click="revokePackage(pkg)"
            >
              Thu hồi
            </UButton>
          </div>
        </div>
      </div>
    </UCard>

    <UCard v-if="selected">
      <template #header>
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="font-semibold">
            {{ selected.code }} — {{ selected.title }}
          </h2>
          <USelect v-model="variantCode" :items="variantOptions" class="ms-auto w-40" />
        </div>
      </template>
      <p class="text-sm text-neutral-500 dark:text-neutral-400">
        Mã băm gói (SHA-256): <code class="break-all">{{ selected.manifestHash }}</code><br />
        Vân tay khoá: <code class="break-all">{{ selected.keyFingerprint }}</code> ·
        hết hạn {{ formatDateTime(selected.expiresAt) }}
      </p>
      <div class="mt-4 flex flex-wrap gap-2">
        <UButton icon="i-lucide-printer" variant="soft" @click="viewPaper">
          Xem đề học viên (mã {{ variantCode }})
        </UButton>
        <UButton icon="i-lucide-list-checks" variant="soft" color="warning" @click="viewAnswerKey">
          Xem đáp án tách riêng
        </UButton>
        <UButton icon="i-lucide-download" variant="soft" @click="viewDownload">
          Tải gói mã hoá cho phòng máy
        </UButton>
      </div>

      <div v-if="paper" class="mt-6 space-y-4">
        <div class="flex items-center gap-3">
          <h3 class="font-semibold">
            Đề học viên — mã đề {{ paper.variantCode }} · {{ paper.className }} ·
            {{ paper.subjectName }} · {{ paper.durationMinutes }} phút
          </h3>
          <UButton size="sm" class="ms-auto" icon="i-lucide-printer" @click="printPaper">
            In đề
          </UButton>
        </div>
        <ol class="list-decimal space-y-4 ps-6">
          <li v-for="question in paper.questions" :key="question.questionId">
            <p class="whitespace-pre-wrap">{{ question.content }} ({{ question.points }} điểm)</p>
            <ul v-if="question.options.length" class="mt-1 space-y-1">
              <li v-for="(option, index) in question.options" :key="option.id">
                {{ optionLabel(index) }}. {{ option.label }}
              </li>
            </ul>
          </li>
        </ol>
      </div>

      <div v-if="answerKey" class="mt-6 space-y-3">
        <h3 class="font-semibold">
          Đáp án mã đề {{ answerKey.variantCode }} (không phát kèm đề học viên)
        </h3>
        <ol class="list-decimal space-y-1 ps-6">
          <li v-for="entry in answerKey.entries" :key="entry.questionId">
            <span v-if="entry.correctLabels.length">{{ entry.correctLabels.join(', ') }}</span>
            <span v-else>{{ entry.acceptedAnswers.join(' / ') }}</span>
            <span class="text-neutral-500"> · {{ entry.points }} điểm</span>
            <span v-if="entry.explanation" class="block text-sm text-neutral-500">
              {{ entry.explanation }}
            </span>
          </li>
        </ol>
      </div>

      <div v-if="download" class="mt-6 space-y-2">
        <h3 class="font-semibold">Gói mã hoá {{ download.algorithm }}</h3>
        <p class="text-sm text-neutral-500 dark:text-neutral-400">
          Kiểm tra mã băm SHA-256 trước khi giải mã:
          <code class="break-all">{{ download.manifestHash }}</code>
        </p>
        <UTextarea :model-value="download.sealedPayloadHex" readonly :rows="5" class="w-full font-mono text-xs" />
      </div>

      <div class="mt-6">
        <h3 class="font-semibold">Bài nộp đã đồng bộ ({{ submissions.length }})</h3>
        <p v-if="submissions.length === 0" class="mt-1 text-sm text-neutral-500">
          Chưa có bài offline nào đồng bộ về gói đề này.
        </p>
        <ul v-else class="mt-2 divide-y divide-neutral-200 dark:divide-neutral-800">
          <li v-for="submission in submissions" :key="submission.id" class="flex flex-wrap gap-2 py-2 text-sm">
            <span class="font-medium">{{ submission.studentName }}</span>
            <span class="text-neutral-500">mã đề {{ submission.variantCode }}</span>
            <span>{{ submission.score }}/{{ submission.maxScore }} điểm ({{ submission.correctCount }}/{{ submission.totalQuestions }} câu đúng)</span>
            <span class="ms-auto text-neutral-500">đồng bộ {{ formatDateTime(submission.syncedAt) }}</span>
          </li>
        </ul>
      </div>
    </UCard>
  </div>
</template>
