<script setup lang="ts">
import type {
  DataExchangeDataset,
  DataExchangeImportResult,
  DataExchangeJob,
} from '@lms/api-client';

// Standardised data import/export (phase 2, feature 36):
// managers export center datasets as Excel-friendly CSV,
// download import templates and import subjects/draft
// courses with a dry-run preview. SUPER_ADMIN/
// ACADEMIC_MANAGER only; the backend stays the gate.
const api = useApi();
const toast = useToast();

const DATASET_LABELS: Record<string, string> = {
  students: 'Học viên',
  classes: 'Lớp học',
  enrollments: 'Ghi danh',
  subjects: 'Môn học',
  courses: 'Khoá học',
};

const datasets = ref<DataExchangeDataset[]>([]);
const jobs = ref<DataExchangeJob[]>([]);
const total = ref(0);
const page = ref(1);
const perPage = ref(20);
const loading = ref(true);
const loadError = ref<string | null>(null);
const busy = ref<string | null>(null);

const importDataset = ref('subjects');
const importCsv = ref('');
const importResult = ref<DataExchangeImportResult | null>(null);

const importableDatasets = computed(() =>
  datasets.value.filter((dataset) => dataset.importable),
);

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
    datasets.value = await api.get<DataExchangeDataset[]>(
      '/api/v1/admin/data-exchange/datasets',
    );
    const result = await api.getWithMeta<DataExchangeJob[]>(
      `/api/v1/admin/data-exchange/jobs?page=${page.value}&perPage=${perPage.value}`,
    );
    jobs.value = result.data;
    total.value = result.meta?.total ?? result.data.length;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

async function download(path: string, filename: string, key: string) {
  busy.value = key;
  try {
    const blob = await api.getBlob(path);
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = filename;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    toast.add({ title: `Đã tải ${filename}.`, color: 'success' });
    await load();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

async function onFileSelected(event: Event) {
  const input = event.target as HTMLInputElement;
  const file = input.files?.[0];
  if (!file) return;
  importCsv.value = await file.text();
  importResult.value = null;
}

async function runImport(dryRun: boolean) {
  if (!importCsv.value.trim()) {
    toast.add({
      title: 'Chọn file CSV hoặc dán nội dung CSV trước.',
      color: 'error',
    });
    return;
  }
  busy.value = dryRun ? 'dry-run' : 'import';
  try {
    importResult.value = await api.post<DataExchangeImportResult>(
      '/api/v1/admin/data-exchange/imports',
      { dataset: importDataset.value, csv: importCsv.value, dryRun },
    );
    toast.add({
      title: dryRun
        ? `Kiểm tra xong: ${importResult.value.succeededRows} dòng hợp lệ, ${importResult.value.failedRows} dòng lỗi.`
        : `Đã nhập ${importResult.value.succeededRows} dòng, ${importResult.value.failedRows} dòng lỗi.`,
      color: importResult.value.failedRows ? 'warning' : 'success',
    });
    await load();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

watch([page, perPage], load);
onMounted(load);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-bold">Nhập / xuất dữ liệu</h1>
      <p class="text-sm text-muted">
        Xuất dữ liệu trung tâm thành CSV mở bằng Excel, tải mẫu và nhập môn
        học / khoá học nháp. Mỗi lần xuất/nhập đều được ghi lịch sử.
      </p>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      :title="loadError"
      :actions="[{ label: 'Thử lại', onClick: load }]"
    />

    <div v-if="loading" class="space-y-3">
      <USkeleton class="h-32 w-full" />
      <USkeleton class="h-64 w-full" />
    </div>

    <template v-else>
      <section class="space-y-3">
        <h2 class="font-semibold">Bộ dữ liệu</h2>
        <div
          v-if="!datasets.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có bộ dữ liệu nào.
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Bộ dữ liệu</th>
                <th class="px-4 py-3">Cột CSV</th>
                <th class="px-4 py-3">Nhập được</th>
                <th class="px-4 py-3 text-right">Thao tác</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="dataset in datasets"
                :key="dataset.code"
                class="border-t"
              >
                <td class="px-4 py-3 font-medium">
                  {{ DATASET_LABELS[dataset.code] ?? dataset.code }}
                </td>
                <td class="px-4 py-3 font-mono text-xs">
                  {{ dataset.columns.join(', ') }}
                </td>
                <td class="px-4 py-3">
                  {{ dataset.importable ? 'Có' : 'Chỉ xuất' }}
                </td>
                <td class="px-4 py-3">
                  <div class="flex justify-end gap-2">
                    <UButton
                      size="sm"
                      variant="soft"
                      icon="i-lucide-file-down"
                      :loading="busy === `template-${dataset.code}`"
                      @click="
                        download(
                          `/api/v1/admin/data-exchange/datasets/${dataset.code}/template`,
                          `${dataset.code}-template.csv`,
                          `template-${dataset.code}`,
                        )
                      "
                    >
                      Mẫu
                    </UButton>
                    <UButton
                      size="sm"
                      icon="i-lucide-download"
                      :loading="busy === `export-${dataset.code}`"
                      @click="
                        download(
                          `/api/v1/admin/data-exchange/datasets/${dataset.code}/export`,
                          `${dataset.code}.csv`,
                          `export-${dataset.code}`,
                        )
                      "
                    >
                      Xuất CSV
                    </UButton>
                  </div>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>

      <section class="space-y-3">
        <h2 class="font-semibold">Nhập môn học / khoá học từ CSV</h2>
        <div class="flex flex-wrap items-end gap-3">
          <UFormField label="Bộ dữ liệu">
            <USelect
              v-model="importDataset"
              :items="
                importableDatasets.map((dataset) => ({
                  label: DATASET_LABELS[dataset.code] ?? dataset.code,
                  value: dataset.code,
                }))
              "
              class="w-48"
            />
          </UFormField>
          <UFormField label="File CSV">
            <input
              type="file"
              accept=".csv,text/csv"
              class="text-sm"
              @change="onFileSelected"
            >
          </UFormField>
        </div>
        <UTextarea
          v-model="importCsv"
          :rows="8"
          class="w-full font-mono text-xs"
          placeholder="code,name,description,status"
        />
        <div class="flex gap-2">
          <UButton
            variant="soft"
            icon="i-lucide-eye"
            :loading="busy === 'dry-run'"
            @click="runImport(true)"
          >
            Kiểm tra trước
          </UButton>
          <UButton
            icon="i-lucide-upload"
            :loading="busy === 'import'"
            @click="runImport(false)"
          >
            Nhập dữ liệu
          </UButton>
        </div>
        <div v-if="importResult" class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Dòng</th>
                <th class="px-4 py-3">Mã</th>
                <th class="px-4 py-3">Kết quả</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="row in importResult.results"
                :key="row.row"
                class="border-t"
              >
                <td class="px-4 py-3">{{ row.row }}</td>
                <td class="px-4 py-3 font-mono">{{ row.code }}</td>
                <td class="px-4 py-3">
                  <span v-if="row.status === 'created'">Đã tạo</span>
                  <span v-else-if="row.status === 'would_create'">
                    Hợp lệ (chưa nhập)
                  </span>
                  <span v-else class="text-red-600 dark:text-red-400">
                    Lỗi: {{ row.errorCode }}
                  </span>
                </td>
              </tr>
            </tbody>
          </table>
        </div>
      </section>

      <section class="space-y-3">
        <h2 class="font-semibold">Lịch sử xuất / nhập</h2>
        <div
          v-if="!jobs.length"
          class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
        >
          Chưa có lần xuất/nhập nào.
        </div>
        <div v-else class="overflow-x-auto rounded-lg border">
          <table class="w-full text-sm">
            <thead class="bg-muted/50 text-left">
              <tr>
                <th class="px-4 py-3">Thời gian</th>
                <th class="px-4 py-3">Loại</th>
                <th class="px-4 py-3">Bộ dữ liệu</th>
                <th class="px-4 py-3">Tổng dòng</th>
                <th class="px-4 py-3">Thành công</th>
                <th class="px-4 py-3">Lỗi</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="job in jobs" :key="job.id" class="border-t">
                <td class="px-4 py-3">{{ formatDateTime(job.createdAt) }}</td>
                <td class="px-4 py-3">
                  {{ job.kind === 'export' ? 'Xuất' : 'Nhập' }}
                  <span v-if="job.dryRun" class="text-muted">(kiểm tra)</span>
                </td>
                <td class="px-4 py-3">
                  {{ DATASET_LABELS[job.dataset] ?? job.dataset }}
                </td>
                <td class="px-4 py-3">{{ job.totalRows }}</td>
                <td class="px-4 py-3">{{ job.succeededRows }}</td>
                <td class="px-4 py-3">{{ job.failedRows }}</td>
              </tr>
            </tbody>
          </table>
        </div>
        <div class="flex items-center justify-between">
          <USelect
            v-model="perPage"
            :items="[20, 50, 100]"
            class="w-24"
            aria-label="Số dòng mỗi trang"
          />
          <UPagination
            v-model:page="page"
            :total="total"
            :items-per-page="perPage"
          />
        </div>
      </section>
    </template>
  </div>
</template>
