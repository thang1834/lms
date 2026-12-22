<script setup lang="ts">
import type {
  OperationsAssistantRule,
  OperationsAssistantRun,
  OperationsAssistantSuggestion,
  OperationsAssistantSummary,
} from '@lms/api-client';

// Operations assistant suggestion ledger
// (feature 51): per-center deterministic
// rules over the center own data (class fill
// rate, sessions without a teacher, overdue
// internal tasks, stale CRM leads, overdue
// tuition invoices), suggestions raised by
// rule runs or proposed by hand, and a
// pending/approved/rejected/applied
// lifecycle. "Đã áp dụng" only records that
// a manager made the change by hand in the
// owning module; this page calls no external
// AI provider and applies nothing by itself.
// Forecasting, automatic scheduling, teacher
// matching, observability, internal tasks
// and the AI tutor keep their own pages. The
// backend stays the gate (permissions,
// lifecycle, dedupe).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManage = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);
const myUserId = computed(() => auth.user?.id ?? null);

const KIND_LABELS: Record<string, string> = {
  class_underfilled: 'Lớp chưa đủ sĩ số',
  class_nearly_full: 'Lớp sắp đầy sĩ số',
  sessions_without_teacher: 'Buổi học chưa có giáo viên',
  overdue_internal_tasks: 'Công việc nội bộ quá hạn SLA',
  stale_crm_leads: 'Khách tiềm năng quá hạn chăm sóc',
  overdue_tuition_invoices: 'Hoá đơn học phí quá hạn',
  other: 'Khác',
};
const STATUS_LABELS: Record<string, string> = {
  pending: 'Chờ duyệt',
  approved: 'Đã duyệt',
  rejected: 'Đã từ chối',
  applied: 'Đã áp dụng (ghi nhận)',
};
const PRIORITY_LABELS: Record<string, string> = {
  urgent: 'Khẩn cấp',
  high: 'Cao',
  normal: 'Thường',
  low: 'Thấp',
};
const SOURCE_LABELS: Record<string, string> = {
  rule: 'Quy tắc tự động',
  manual: 'Đề xuất thủ công',
};
const PERCENT_KINDS = ['class_underfilled', 'class_nearly_full'];
const WINDOW_KINDS = [
  'sessions_without_teacher',
  'stale_crm_leads',
  'overdue_tuition_invoices',
];

const summary = ref<OperationsAssistantSummary | null>(null);
const busy = ref<string | null>(null);

function useTable<T>() {
  return {
    items: ref<T[]>([]),
    total: ref(0),
    page: ref(1),
    perPage: ref(20),
    loading: ref(true),
    error: ref<string | null>(null),
    status: ref('all'),
    kind: ref('all'),
  };
}

const suggestions = useTable<OperationsAssistantSuggestion>();
const rules = useTable<OperationsAssistantRule>();
const runs = useTable<OperationsAssistantRun>();

const suggestionKind = ref('other');
const suggestionTitle = ref('');
const suggestionDetail = ref('');
const suggestionPriority = ref('normal');
const editingSuggestionId = ref<string | null>(null);

// Decision panel: rejecting needs a reason,
// recording applied takes an optional note.
const decision = ref<{
  suggestion: OperationsAssistantSuggestion;
  action: 'reject' | 'apply';
} | null>(null);
const decisionText = ref('');

const ruleCode = ref('');
const ruleDisplayName = ref('');
const ruleKind = ref('class_underfilled');
const ruleEnabled = ref(true);
const ruleThresholdPercent = ref('40');
const ruleThresholdCount = ref('1');
const ruleWindowDays = ref('7');
const rulePriority = ref('normal');
const ruleDescription = ref('');
const editingRuleId = ref<string | null>(null);

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

function kindOptions(includeOther: boolean) {
  return Object.entries(KIND_LABELS)
    .filter(([value]) => includeOther || value !== 'other')
    .map(([value, label]) => ({ label, value }));
}

function canEditSuggestion(suggestion: OperationsAssistantSuggestion) {
  return (
    suggestion.source === 'manual' &&
    suggestion.status === 'pending' &&
    (canManage.value || suggestion.createdById === myUserId.value)
  );
}

function canDeleteSuggestion(suggestion: OperationsAssistantSuggestion) {
  return (
    suggestion.status === 'pending' &&
    (canManage.value || suggestion.createdById === myUserId.value)
  );
}

async function loadSummary() {
  try {
    summary.value = await api.get<OperationsAssistantSummary>(
      '/api/v1/operations-assistant/summary',
    );
  } catch {
    summary.value = null;
  }
}

async function loadTable<T>(
  table: ReturnType<typeof useTable<T>>,
  path: string,
  extra?: Record<string, string>,
) {
  table.loading.value = true;
  table.error.value = null;
  const params = new URLSearchParams({
    page: String(table.page.value),
    perPage: String(table.perPage.value),
    ...extra,
  });
  try {
    const result = await api.getPage<T>(`${path}?${params}`);
    table.items.value = result.items;
    table.total.value = result.meta?.total ?? result.items.length;
  } catch (error) {
    table.error.value = errorMessage(error);
  } finally {
    table.loading.value = false;
  }
}

const loadSuggestions = () =>
  loadTable(suggestions, '/api/v1/operations-assistant/suggestions', {
    ...(suggestions.status.value === 'all'
      ? {}
      : { status: suggestions.status.value }),
    ...(suggestions.kind.value === 'all'
      ? {}
      : { kind: suggestions.kind.value }),
  });

const loadRules = () => loadTable(rules, '/api/v1/operations-assistant/rules');

const loadRuns = () => loadTable(runs, '/api/v1/operations-assistant/runs');

async function reloadAll() {
  await Promise.all([
    loadSummary(),
    loadSuggestions(),
    loadRules(),
    loadRuns(),
  ]);
}

async function run(key: string, action: () => Promise<void>, done: string) {
  busy.value = key;
  try {
    await action();
    toast.add({ title: done, color: 'success' });
    await reloadAll();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    busy.value = null;
  }
}

function resetSuggestionForm() {
  editingSuggestionId.value = null;
  suggestionKind.value = 'other';
  suggestionTitle.value = '';
  suggestionDetail.value = '';
  suggestionPriority.value = 'normal';
}

function editSuggestion(suggestion: OperationsAssistantSuggestion) {
  editingSuggestionId.value = suggestion.id;
  suggestionKind.value = suggestion.kind;
  suggestionTitle.value = suggestion.title;
  suggestionDetail.value = suggestion.detail ?? '';
  suggestionPriority.value = suggestion.priority;
}

const saveSuggestion = () =>
  run(
    'save-suggestion',
    async () => {
      const body = {
        kind: suggestionKind.value,
        title: suggestionTitle.value.trim(),
        detail: suggestionDetail.value.trim() || undefined,
        priority: suggestionPriority.value,
      };
      if (editingSuggestionId.value) {
        await api.put<OperationsAssistantSuggestion>(
          `/api/v1/operations-assistant/suggestions/${editingSuggestionId.value}`,
          body,
        );
      } else {
        await api.post<OperationsAssistantSuggestion>(
          '/api/v1/operations-assistant/suggestions',
          body,
        );
      }
      resetSuggestionForm();
    },
    'Đã lưu đề xuất. Quản lý sẽ duyệt trước khi thực hiện ở module gốc.',
  );

const approveSuggestion = (suggestion: OperationsAssistantSuggestion) =>
  run(
    `approve-${suggestion.id}`,
    async () => {
      await api.post<OperationsAssistantSuggestion>(
        `/api/v1/operations-assistant/suggestions/${suggestion.id}/approve`,
        {},
      );
    },
    'Đã duyệt đề xuất. Hãy thực hiện thay đổi ở module gốc rồi ghi nhận đã áp dụng tại đây.',
  );

const deleteSuggestion = (suggestion: OperationsAssistantSuggestion) =>
  run(
    `delete-suggestion-${suggestion.id}`,
    async () => {
      await api.delete<OperationsAssistantSuggestion>(
        `/api/v1/operations-assistant/suggestions/${suggestion.id}`,
      );
    },
    'Đã xoá đề xuất đang chờ duyệt.',
  );

function openDecision(
  suggestion: OperationsAssistantSuggestion,
  action: 'reject' | 'apply',
) {
  decision.value = { suggestion, action };
  decisionText.value = '';
}

const confirmDecision = () =>
  run(
    'confirm-decision',
    async () => {
      if (!decision.value) return;
      const { suggestion, action } = decision.value;
      if (action === 'reject') {
        await api.post<OperationsAssistantSuggestion>(
          `/api/v1/operations-assistant/suggestions/${suggestion.id}/reject`,
          { reason: decisionText.value.trim() },
        );
      } else {
        await api.post<OperationsAssistantSuggestion>(
          `/api/v1/operations-assistant/suggestions/${suggestion.id}/apply`,
          { note: decisionText.value.trim() || undefined },
        );
      }
      decision.value = null;
      decisionText.value = '';
    },
    decision.value?.action === 'reject'
      ? 'Đã từ chối đề xuất kèm lý do.'
      : 'Đã ghi nhận đề xuất đã được thực hiện ở module gốc.',
  );

function resetRuleForm() {
  editingRuleId.value = null;
  ruleCode.value = '';
  ruleDisplayName.value = '';
  ruleKind.value = 'class_underfilled';
  ruleEnabled.value = true;
  ruleThresholdPercent.value = '40';
  ruleThresholdCount.value = '1';
  ruleWindowDays.value = '7';
  rulePriority.value = 'normal';
  ruleDescription.value = '';
}

function editRule(rule: OperationsAssistantRule) {
  editingRuleId.value = rule.id;
  ruleCode.value = rule.code;
  ruleDisplayName.value = rule.displayName;
  ruleKind.value = rule.ruleKind;
  ruleEnabled.value = rule.isEnabled;
  ruleThresholdPercent.value =
    rule.thresholdPercent == null ? '40' : String(rule.thresholdPercent);
  ruleThresholdCount.value =
    rule.thresholdCount == null ? '1' : String(rule.thresholdCount);
  ruleWindowDays.value =
    rule.windowDays == null ? '7' : String(rule.windowDays);
  rulePriority.value = rule.priority;
  ruleDescription.value = rule.description ?? '';
}

const saveRule = () =>
  run(
    'save-rule',
    async () => {
      const body = {
        code: ruleCode.value.trim(),
        displayName: ruleDisplayName.value.trim(),
        ruleKind: ruleKind.value,
        isEnabled: ruleEnabled.value,
        thresholdPercent: PERCENT_KINDS.includes(ruleKind.value)
          ? Number(ruleThresholdPercent.value)
          : undefined,
        thresholdCount: PERCENT_KINDS.includes(ruleKind.value)
          ? undefined
          : Number(ruleThresholdCount.value),
        windowDays: WINDOW_KINDS.includes(ruleKind.value)
          ? Number(ruleWindowDays.value)
          : undefined,
        priority: rulePriority.value,
        description: ruleDescription.value.trim() || undefined,
      };
      if (editingRuleId.value) {
        await api.put<OperationsAssistantRule>(
          `/api/v1/operations-assistant/rules/${editingRuleId.value}`,
          body,
        );
      } else {
        await api.post<OperationsAssistantRule>(
          '/api/v1/operations-assistant/rules',
          body,
        );
      }
      resetRuleForm();
    },
    'Đã lưu quy tắc trợ lý vận hành.',
  );

const deleteRule = (rule: OperationsAssistantRule) =>
  run(
    `delete-rule-${rule.id}`,
    async () => {
      await api.delete<OperationsAssistantRule>(
        `/api/v1/operations-assistant/rules/${rule.id}`,
      );
    },
    'Đã xoá quy tắc. Đề xuất đã sinh vẫn giữ trong sổ.',
  );

const runAllRules = () =>
  run(
    'run-all',
    async () => {
      const result = await api.post<OperationsAssistantRun>(
        '/api/v1/operations-assistant/runs',
        {},
      );
      if (result.rulesEvaluated === 0) {
        throw new Error(
          'Chưa có quy tắc nào đang bật. Thêm hoặc bật quy tắc rồi chạy lại; lượt chạy vẫn được ghi lại.',
        );
      }
      toast.add({
        title: `Đã chạy ${result.rulesEvaluated} quy tắc: ${result.suggestionsCreated} đề xuất mới, ${result.suggestionsSkipped} phát hiện đã có đề xuất đang mở nên bỏ qua.`,
        color: 'success',
      });
    },
    'Đã chạy trợ lý vận hành trên dữ liệu nội bộ của trung tâm.',
  );

const runOneRule = (rule: OperationsAssistantRule) =>
  run(
    `run-rule-${rule.id}`,
    async () => {
      const result = await api.post<OperationsAssistantRun>(
        `/api/v1/operations-assistant/rules/${rule.id}/run`,
        {},
      );
      toast.add({
        title: `Quy tắc ${rule.code}: ${result.suggestionsCreated} đề xuất mới, ${result.suggestionsSkipped} phát hiện đã có đề xuất đang mở nên bỏ qua.`,
        color: 'success',
      });
    },
    'Đã chạy quy tắc trên dữ liệu nội bộ của trung tâm.',
  );

watch(
  [
    suggestions.page,
    suggestions.perPage,
    suggestions.status,
    suggestions.kind,
  ],
  loadSuggestions,
);
watch([rules.page, rules.perPage], loadRules);
watch([runs.page, runs.perPage], loadRuns);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Trợ lý vận hành</h1>
      <p class="text-sm text-muted">
        Sổ đề xuất vận hành theo trung tâm: quy tắc tất định trên dữ liệu nội
        bộ đã có (sĩ số lớp, buổi học chưa có giáo viên, công việc quá hạn
        SLA, khách tiềm năng quá hạn chăm sóc, hoá đơn quá hạn) sinh đề xuất
        chờ quản lý duyệt; nhân viên cũng đề xuất thủ công được. Trợ lý không
        gọi AI bên ngoài, không gửi tin nhắn và không tự thay đổi nghiệp vụ —
        “đã áp dụng” chỉ là ghi nhận của quản lý sau khi đã làm tay ở module
        gốc. Dự báo vận hành, xếp lịch tự động, ghép giáo viên, quan trắc,
        công việc nội bộ và AI tutor vẫn ở các trang riêng.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đề xuất chờ duyệt</p>
        <p class="text-2xl font-bold">{{ summary.suggestionsPending }}</p>
        <span class="block text-xs text-muted">
          Trong đó ưu tiên cao/khẩn cấp:
          {{ summary.suggestionsPendingHighPriority }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Đã duyệt / Đã áp dụng</p>
        <p class="text-2xl font-bold">
          {{ summary.suggestionsApproved }} ·
          {{ summary.suggestionsApplied }}
        </p>
        <span class="block text-xs text-muted">
          Đã từ chối {{ summary.suggestionsRejected }} · tổng
          {{ summary.suggestionsTotal }} đề xuất
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Quy tắc đang bật</p>
        <p class="text-2xl font-bold">
          {{ summary.rulesEnabled }} / {{ summary.rulesTotal }}
        </p>
        <span class="block text-xs text-muted">
          Quy tắc tắt không sinh đề xuất khi chạy toàn bộ
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Lượt chạy trợ lý</p>
        <p class="text-2xl font-bold">{{ summary.runsTotal }}</p>
        <span class="block text-xs text-muted">
          Gần nhất: {{ formatDateTime(summary.lastRunAt) }}
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Đề xuất vận hành</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Loại đề xuất">
          <USelect
            v-model="suggestionKind"
            :items="kindOptions(true)"
            class="w-64"
          />
        </UFormField>
        <UFormField label="Tiêu đề đề xuất">
          <UInput
            v-model="suggestionTitle"
            class="w-72"
            placeholder="Ví dụ: Rà soát lớp tối thứ bảy chưa đủ sĩ số"
          />
        </UFormField>
        <UFormField label="Chi tiết (tuỳ chọn)">
          <UInput
            v-model="suggestionDetail"
            class="w-72"
            placeholder="Bối cảnh, số liệu, việc cần làm ở module gốc"
          />
        </UFormField>
        <UFormField label="Ưu tiên">
          <USelect
            v-model="suggestionPriority"
            :items="
              Object.entries(PRIORITY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UButton
          icon="i-lucide-lightbulb"
          :loading="busy === 'save-suggestion'"
          @click="saveSuggestion"
        >
          {{ editingSuggestionId ? 'Lưu đề xuất' : 'Đề xuất thủ công' }}
        </UButton>
        <UButton
          v-if="editingSuggestionId"
          variant="soft"
          color="neutral"
          @click="resetSuggestionForm"
        >
          Huỷ sửa
        </UButton>
      </div>

      <div
        v-if="decision"
        class="flex flex-wrap items-end gap-3 rounded-lg border p-4"
      >
        <UFormField
          :label="
            decision.action === 'reject'
              ? 'Lý do từ chối (bắt buộc)'
              : 'Ghi chú đã làm ở module gốc (tuỳ chọn)'
          "
        >
          <UInput
            v-model="decisionText"
            class="w-96"
            :placeholder="
              decision.action === 'reject'
                ? 'Ví dụ: Đã xử lý trực tiếp, không cần nữa'
                : 'Ví dụ: Đã gộp lớp ở module lớp học ngày…'
            "
          />
        </UFormField>
        <UButton
          :color="decision.action === 'reject' ? 'error' : 'primary'"
          :loading="busy === 'confirm-decision'"
          @click="confirmDecision"
        >
          {{
            decision.action === 'reject'
              ? 'Xác nhận từ chối'
              : 'Xác nhận đã áp dụng'
          }}
        </UButton>
        <UButton variant="soft" color="neutral" @click="decision = null">
          Huỷ
        </UButton>
        <span class="text-sm text-muted">
          Đề xuất: {{ decision.suggestion.title }}
        </span>
      </div>

      <UAlert
        v-if="suggestions.error.value"
        color="error"
        variant="soft"
        :title="suggestions.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadSuggestions }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái">
          <USelect
            v-model="suggestions.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <UFormField label="Loại đề xuất">
          <USelect
            v-model="suggestions.kind.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...kindOptions(true),
            ]"
            class="w-64"
          />
        </UFormField>
        <USelect
          v-model="suggestions.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="suggestions.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!suggestions.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có đề xuất nào khớp bộ lọc. Chạy trợ lý với các quy tắc đang bật
        hoặc đề xuất thủ công ở trên.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Đề xuất</th>
              <th class="px-4 py-3">Ưu tiên · Trạng thái</th>
              <th class="px-4 py-3">Quyết định</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="suggestion in suggestions.items.value"
              :key="suggestion.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ suggestion.title }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[suggestion.kind] ?? suggestion.kind }} ·
                  {{ SOURCE_LABELS[suggestion.source] ?? suggestion.source }}
                  <template v-if="suggestion.ruleCode">
                    · quy tắc {{ suggestion.ruleCode }}
                  </template>
                  <template v-if="suggestion.createdByName">
                    · đề xuất bởi {{ suggestion.createdByName }}
                  </template>
                  · {{ formatDateTime(suggestion.createdAt) }}
                </span>
                <span
                  v-if="suggestion.detail"
                  class="block text-xs font-normal text-muted"
                >
                  {{ suggestion.detail }}
                </span>
                <span
                  v-if="suggestion.observedValue != null"
                  class="block text-xs font-normal text-muted"
                >
                  Số đo lúc sinh: {{ suggestion.observedValue
                  }}{{
                    suggestion.metricUnit === 'percent' ? '%' : ''
                  }}
                  / ngưỡng {{ suggestion.thresholdValue
                  }}{{ suggestion.metricUnit === 'percent' ? '%' : '' }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ PRIORITY_LABELS[suggestion.priority] ?? suggestion.priority }}
                <span class="block text-xs text-muted">
                  {{ STATUS_LABELS[suggestion.status] ?? suggestion.status }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span v-if="suggestion.decidedByName">
                  {{ suggestion.decidedByName }} ·
                  {{ formatDateTime(suggestion.decidedAt) }}
                </span>
                <span
                  v-if="suggestion.rejectionReason"
                  class="block text-xs text-error"
                >
                  Lý do từ chối: {{ suggestion.rejectionReason }}
                </span>
                <span
                  v-if="suggestion.appliedByName"
                  class="block text-xs text-muted"
                >
                  Ghi nhận đã áp dụng: {{ suggestion.appliedByName }} ·
                  {{ formatDateTime(suggestion.appliedAt) }}
                  <template v-if="suggestion.appliedNote">
                    · {{ suggestion.appliedNote }}
                  </template>
                </span>
                <span
                  v-if="!suggestion.decidedByName"
                  class="text-muted"
                >
                  Chưa có quyết định
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="canEditSuggestion(suggestion)"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editSuggestion(suggestion)"
                  >
                    Sửa
                  </UButton>
                  <template v-if="canManage">
                    <UButton
                      v-if="suggestion.status === 'pending'"
                      size="xs"
                      variant="soft"
                      :loading="busy === `approve-${suggestion.id}`"
                      @click="approveSuggestion(suggestion)"
                    >
                      Duyệt
                    </UButton>
                    <UButton
                      v-if="suggestion.status === 'approved'"
                      size="xs"
                      variant="soft"
                      @click="openDecision(suggestion, 'apply')"
                    >
                      Ghi nhận đã áp dụng
                    </UButton>
                    <UButton
                      v-if="
                        suggestion.status === 'pending' ||
                        suggestion.status === 'approved'
                      "
                      size="xs"
                      variant="soft"
                      color="error"
                      @click="openDecision(suggestion, 'reject')"
                    >
                      Từ chối
                    </UButton>
                  </template>
                  <UButton
                    v-if="canDeleteSuggestion(suggestion)"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-suggestion-${suggestion.id}`"
                    @click="deleteSuggestion(suggestion)"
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
        v-if="suggestions.total.value > suggestions.perPage.value"
        v-model:page="suggestions.page.value"
        :total="suggestions.total.value"
        :items-per-page="suggestions.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Quy tắc tất định</h2>
      <div v-if="canManage" class="flex flex-wrap items-end gap-3">
        <UFormField label="Mã quy tắc">
          <UInput
            v-model="ruleCode"
            class="w-44"
            placeholder="Ví dụ: lop-chua-du-si-so"
          />
        </UFormField>
        <UFormField label="Tên hiển thị">
          <UInput
            v-model="ruleDisplayName"
            class="w-56"
            placeholder="Ví dụ: Lớp chưa đủ 40% sĩ số"
          />
        </UFormField>
        <UFormField label="Loại quy tắc">
          <USelect
            v-model="ruleKind"
            :items="kindOptions(false)"
            class="w-64"
          />
        </UFormField>
        <UFormField
          v-if="PERCENT_KINDS.includes(ruleKind)"
          label="Ngưỡng sĩ số (%)"
        >
          <UInput
            v-model="ruleThresholdPercent"
            type="number"
            class="w-40"
            placeholder="Ví dụ: 40"
          />
        </UFormField>
        <UFormField v-else label="Ngưỡng số lượng">
          <UInput
            v-model="ruleThresholdCount"
            type="number"
            class="w-40"
            placeholder="Ví dụ: 1"
          />
        </UFormField>
        <UFormField
          v-if="WINDOW_KINDS.includes(ruleKind)"
          label="Cửa sổ (ngày)"
        >
          <UInput
            v-model="ruleWindowDays"
            type="number"
            class="w-36"
            placeholder="Ví dụ: 7"
          />
        </UFormField>
        <UFormField label="Ưu tiên đề xuất">
          <USelect
            v-model="rulePriority"
            :items="
              Object.entries(PRIORITY_LABELS).map(([value, label]) => ({
                label,
                value,
              }))
            "
            class="w-40"
          />
        </UFormField>
        <UFormField label="Đang bật">
          <USwitch v-model="ruleEnabled" />
        </UFormField>
        <UFormField label="Mô tả">
          <UInput
            v-model="ruleDescription"
            class="w-56"
            placeholder="Mô tả ngắn (tuỳ chọn)"
          />
        </UFormField>
        <UButton
          icon="i-lucide-sliders-horizontal"
          :loading="busy === 'save-rule'"
          @click="saveRule"
        >
          {{ editingRuleId ? 'Lưu quy tắc' : 'Thêm quy tắc' }}
        </UButton>
        <UButton
          v-if="editingRuleId"
          variant="soft"
          color="neutral"
          @click="resetRuleForm"
        >
          Huỷ sửa
        </UButton>
        <UButton
          icon="i-lucide-sparkles"
          color="primary"
          :loading="busy === 'run-all'"
          @click="runAllRules"
        >
          Chạy trợ lý (mọi quy tắc đang bật)
        </UButton>
      </div>
      <UAlert
        v-if="rules.error.value"
        color="error"
        variant="soft"
        :title="rules.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRules }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <USelect
          v-model="rules.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="rules.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!rules.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có quy tắc nào. Quản lý thêm quy tắc rồi chạy trợ lý để sinh đề
        xuất từ dữ liệu nội bộ.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Quy tắc</th>
              <th class="px-4 py-3">Ngưỡng · Đề xuất đã sinh</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="rule in rules.items.value" :key="rule.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ rule.displayName }}
                <span class="block text-xs font-normal text-muted">
                  {{ KIND_LABELS[rule.ruleKind] ?? rule.ruleKind }} ·
                  {{ rule.code }} · ưu tiên
                  {{ PRIORITY_LABELS[rule.priority] ?? rule.priority }}
                  <template v-if="rule.createdByName">
                    · tạo bởi {{ rule.createdByName }}
                  </template>
                </span>
                <span
                  v-if="rule.description"
                  class="block text-xs font-normal text-muted"
                >
                  {{ rule.description }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span v-if="rule.thresholdPercent != null">
                  Sĩ số {{ rule.thresholdPercent }}%
                </span>
                <span v-else>
                  Từ {{ rule.thresholdCount ?? 1 }} trường hợp
                  <template v-if="rule.windowDays != null">
                    · cửa sổ {{ rule.windowDays }} ngày
                  </template>
                </span>
                <span class="block text-xs text-muted">
                  Đề xuất chờ duyệt {{ rule.suggestionsPending }} / tổng
                  {{ rule.suggestionsTotal }}
                  <template v-if="rule.lastRunAt">
                    · chạy gần nhất {{ formatDateTime(rule.lastRunAt) }} sinh
                    {{ rule.lastSuggestionsCreated ?? 0 }} đề xuất
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ rule.isEnabled ? 'Đang bật' : 'Đã tắt' }}
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <template v-if="canManage">
                    <UButton
                      size="xs"
                      variant="soft"
                      color="neutral"
                      @click="editRule(rule)"
                    >
                      Sửa
                    </UButton>
                    <UButton
                      v-if="rule.isEnabled"
                      size="xs"
                      variant="soft"
                      :loading="busy === `run-rule-${rule.id}`"
                      @click="runOneRule(rule)"
                    >
                      Chạy quy tắc
                    </UButton>
                    <UButton
                      size="xs"
                      variant="soft"
                      color="error"
                      :loading="busy === `delete-rule-${rule.id}`"
                      @click="deleteRule(rule)"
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
        v-if="rules.total.value > rules.perPage.value"
        v-model:page="rules.page.value"
        :total="rules.total.value"
        :items-per-page="rules.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Lượt chạy trợ lý</h2>
      <UAlert
        v-if="runs.error.value"
        color="error"
        variant="soft"
        :title="runs.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadRuns }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <USelect
          v-model="runs.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="runs.loading.value" class="space-y-3">
        <USkeleton class="h-48 w-full" />
      </div>
      <div
        v-else-if="!runs.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có lượt chạy nào. Quản lý chạy trợ lý để sinh đề xuất từ dữ liệu
        nội bộ của trung tâm.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Phạm vi chạy</th>
              <th class="px-4 py-3">Kết quả</th>
              <th class="px-4 py-3">Thời điểm</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="runRow in runs.items.value" :key="runRow.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{
                  runRow.ruleDisplayName ??
                  runRow.ruleCode ??
                  'Mọi quy tắc đang bật'
                }}
                <span class="block text-xs font-normal text-muted">
                  Đã đánh giá {{ runRow.rulesEvaluated }} quy tắc
                </span>
              </td>
              <td class="px-4 py-3">
                {{ runRow.findingsTotal }} phát hiện ·
                {{ runRow.suggestionsCreated }} đề xuất mới
                <span class="block text-xs text-muted">
                  Bỏ qua {{ runRow.suggestionsSkipped }} phát hiện đã có đề
                  xuất đang mở
                </span>
              </td>
              <td class="px-4 py-3">
                {{ formatDateTime(runRow.evaluatedAt) }}
                <span v-if="runRow.createdByName" class="block text-xs text-muted">
                  bởi {{ runRow.createdByName }}
                </span>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="runs.total.value > runs.perPage.value"
        v-model:page="runs.page.value"
        :total="runs.total.value"
        :items-per-page="runs.perPage.value"
      />
    </section>
  </div>
</template>
