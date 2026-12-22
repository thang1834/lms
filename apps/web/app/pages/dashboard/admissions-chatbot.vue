<script setup lang="ts">
import type {
  AdmissionsChatbotConversation,
  AdmissionsChatbotFaq,
  AdmissionsChatbotMessage,
  AdmissionsChatbotMessageExchange,
  AdmissionsChatbotSummary,
} from '@lms/api-client';

// Admissions chatbot (feature 69): per-center
// FAQ knowledge base plus an internal
// conversation ledger. A visitor message is
// matched locally and deterministically
// against the published FAQs; the best match
// answers as the bot and no match escalates to
// staff. No external AI provider is called, no
// public widget is exposed, nothing is sent
// outside the system and no visitor name,
// phone number or email is collected. CRM
// leads keep the contact details and landing
// pages keep the public forms. The backend
// stays the gate (permissions, lifecycle,
// matching).
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const canManageFaqs = computed(
  () =>
    auth.roles.includes('SUPER_ADMIN') ||
    auth.roles.includes('ACADEMIC_MANAGER'),
);

const TOPIC_LABELS: Record<string, string> = {
  tuition: 'Học phí',
  schedule: 'Lịch học',
  courses: 'Khoá học',
  enrollment: 'Đăng ký / ghi danh',
  trial: 'Học thử',
  location: 'Địa điểm',
  policies: 'Chính sách',
  other: 'Khác',
};
const FAQ_STATUS_LABELS: Record<string, string> = {
  draft: 'Nháp',
  published: 'Đã xuất bản',
  archived: 'Đã lưu trữ',
};
const CHANNEL_LABELS: Record<string, string> = {
  internal: 'Nội bộ / thử nghiệm',
  website: 'Website',
  facebook: 'Facebook',
  zalo: 'Zalo',
  other: 'Khác',
};
const CONVERSATION_STATUS_LABELS: Record<string, string> = {
  open: 'Đang mở',
  escalated: 'Chờ nhân viên xử lý',
  closed: 'Đã đóng',
};
const SENDER_LABELS: Record<string, string> = {
  visitor: 'Khách',
  bot: 'Bot',
  staff: 'Nhân viên',
};

const summary = ref<AdmissionsChatbotSummary | null>(null);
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
  };
}

const faqs = useTable<AdmissionsChatbotFaq>();
const conversations = useTable<AdmissionsChatbotConversation>();
const messages = useTable<AdmissionsChatbotMessage>();

const faqTopic = ref('tuition');
const faqQuestion = ref('');
const faqAnswer = ref('');
const faqKeywords = ref('');
const faqPriority = ref('100');
const editingFaqId = ref<string | null>(null);

const conversationChannel = ref('internal');
const selectedConversationId = ref('');
const messageSender = ref('visitor');
const messageBody = ref('');

function formatDateTime(value?: string | null): string {
  if (!value) return '—';
  const date = new Date(value.replace(' ', 'T'));
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString('vi-VN');
}

async function loadSummary() {
  try {
    summary.value = await api.get<AdmissionsChatbotSummary>(
      '/api/v1/admissions-chatbot/conversations/summary',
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

const loadFaqs = () =>
  loadTable(
    faqs,
    '/api/v1/admissions-chatbot/faqs',
    faqs.status.value === 'all' ? undefined : { status: faqs.status.value },
  );

const loadConversations = () =>
  loadTable(
    conversations,
    '/api/v1/admissions-chatbot/conversations',
    conversations.status.value === 'all'
      ? undefined
      : { status: conversations.status.value },
  );

async function loadMessages() {
  if (!selectedConversationId.value) {
    messages.items.value = [];
    messages.total.value = 0;
    messages.loading.value = false;
    messages.error.value = null;
    return;
  }
  await loadTable(
    messages,
    `/api/v1/admissions-chatbot/conversations/${selectedConversationId.value}/messages`,
  );
}

async function reloadAll() {
  await Promise.all([loadSummary(), loadFaqs(), loadConversations()]);
  if (!selectedConversationId.value && conversations.items.value.length) {
    selectedConversationId.value = conversations.items.value[0]?.id ?? '';
  }
  await loadMessages();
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

function resetFaqForm() {
  editingFaqId.value = null;
  faqTopic.value = 'tuition';
  faqQuestion.value = '';
  faqAnswer.value = '';
  faqKeywords.value = '';
  faqPriority.value = '100';
}

function editFaq(faq: AdmissionsChatbotFaq) {
  editingFaqId.value = faq.id;
  faqTopic.value = faq.topic;
  faqQuestion.value = faq.question;
  faqAnswer.value = faq.answer;
  faqKeywords.value = faq.keywords.join(', ');
  faqPriority.value = String(faq.priority);
}

const saveFaq = () =>
  run(
    'save-faq',
    async () => {
      const body = {
        topic: faqTopic.value,
        question: faqQuestion.value.trim(),
        answer: faqAnswer.value.trim(),
        keywords: faqKeywords.value
          .split(',')
          .map((keyword) => keyword.trim())
          .filter(Boolean),
        priority: Number(faqPriority.value),
      };
      if (editingFaqId.value) {
        await api.put<AdmissionsChatbotFaq>(
          `/api/v1/admissions-chatbot/faqs/${editingFaqId.value}`,
          body,
        );
      } else {
        await api.post<AdmissionsChatbotFaq>(
          '/api/v1/admissions-chatbot/faqs',
          body,
        );
      }
      resetFaqForm();
    },
    'Đã lưu câu hỏi thường gặp.',
  );

const faqStatus = (faq: AdmissionsChatbotFaq, status: string) =>
  run(
    `status-faq-${faq.id}`,
    async () => {
      await api.post<AdmissionsChatbotFaq>(
        `/api/v1/admissions-chatbot/faqs/${faq.id}/status`,
        { status },
      );
    },
    'Đã cập nhật trạng thái câu hỏi.',
  );

const deleteFaq = (faq: AdmissionsChatbotFaq) =>
  run(
    `delete-faq-${faq.id}`,
    async () => {
      await api.delete<AdmissionsChatbotFaq>(
        `/api/v1/admissions-chatbot/faqs/${faq.id}`,
      );
    },
    'Đã xoá câu hỏi thường gặp.',
  );

const createConversation = () =>
  run(
    'create-conversation',
    async () => {
      const created = await api.post<AdmissionsChatbotConversation>(
        '/api/v1/admissions-chatbot/conversations',
        { channel: conversationChannel.value },
      );
      selectedConversationId.value = created.id;
    },
    'Đã mở hội thoại nội bộ.',
  );

const conversationAction = (
  conversation: AdmissionsChatbotConversation,
  action: string,
) =>
  run(
    `${action}-conversation-${conversation.id}`,
    async () => {
      await api.post<AdmissionsChatbotConversation>(
        `/api/v1/admissions-chatbot/conversations/${conversation.id}/${action}`,
        {},
      );
      selectedConversationId.value = conversation.id;
    },
    'Đã cập nhật hội thoại.',
  );

const sendMessage = () =>
  run(
    'send-message',
    async () => {
      const exchange = await api.post<AdmissionsChatbotMessageExchange>(
        `/api/v1/admissions-chatbot/conversations/${selectedConversationId.value}/messages`,
        { senderKind: messageSender.value, body: messageBody.value.trim() },
      );
      messageBody.value = '';
      if (exchange.botMessage) {
        toast.add({
          title: 'Bot đã trả lời theo câu hỏi thường gặp khớp nhất.',
          color: 'success',
        });
      } else if (exchange.escalated) {
        toast.add({
          title: 'Chưa có câu trả lời khớp: hội thoại đã chuyển nhân viên.',
          color: 'warning',
        });
      }
    },
    'Đã ghi tin nhắn vào sổ hội thoại.',
  );

watch([faqs.page, faqs.perPage, faqs.status], loadFaqs);
watch(
  [conversations.page, conversations.perPage, conversations.status],
  loadConversations,
);
watch([messages.page, messages.perPage, selectedConversationId], loadMessages);
onMounted(reloadAll);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-xl font-semibold">Chatbot tư vấn tuyển sinh</h1>
      <p class="text-sm text-muted">
        Kho câu hỏi thường gặp theo trung tâm và sổ hội thoại nội bộ: tin
        nhắn của khách được khớp cục bộ theo từ khoá với câu hỏi đã xuất
        bản (không cần gõ dấu), khớp nhất thì bot trả lời ngay, không khớp
        thì chuyển nhân viên xử lý. Trang này không gọi AI bên ngoài,
        không có widget công khai, không gửi tin ra ngoài và không thu
        thập tên/số điện thoại/email của khách; khách để lại thông tin
        liên hệ thì nhân viên tạo lead ở CRM tuyển sinh như cũ.
      </p>
    </div>

    <div v-if="summary" class="grid grid-cols-2 gap-3 md:grid-cols-4">
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Câu hỏi đã xuất bản / Tổng số</p>
        <p class="text-2xl font-bold">
          {{ summary.faqsPublished }} / {{ summary.faqsTotal }}
        </p>
        <span class="block text-xs text-muted">
          Nháp {{ summary.faqsDraft }} · lưu trữ {{ summary.faqsArchived }} ·
          đã khớp {{ summary.faqMatchesTotal }} lượt
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Hội thoại chờ nhân viên</p>
        <p class="text-2xl font-bold">{{ summary.conversationsEscalated }}</p>
        <span class="block text-xs text-muted">
          Đang mở {{ summary.conversationsOpen }} · đã đóng
          {{ summary.conversationsClosed }} / tổng
          {{ summary.conversationsTotal }}
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tỉ lệ bot tự trả lời</p>
        <p class="text-2xl font-bold">{{ summary.botAnswerRatePercent }}%</p>
        <span class="block text-xs text-muted">
          {{ summary.botMessages }} lượt bot trả lời trên
          {{ summary.visitorMessages }} tin của khách
        </span>
      </div>
      <div class="rounded-lg border p-4">
        <p class="text-sm text-muted">Tin nhắn nhân viên đã trả lời</p>
        <p class="text-2xl font-bold">{{ summary.staffMessages }}</p>
        <span class="block text-xs text-muted">
          Tổng {{ summary.messagesTotal }} tin trong sổ hội thoại
        </span>
      </div>
    </div>

    <section class="space-y-4">
      <h2 class="font-semibold">Câu hỏi thường gặp</h2>
      <div v-if="canManageFaqs" class="flex flex-wrap items-end gap-3">
        <UFormField label="Chủ đề">
          <USelect
            v-model="faqTopic"
            :items="Object.entries(TOPIC_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-48"
          />
        </UFormField>
        <UFormField label="Câu hỏi">
          <UInput
            v-model="faqQuestion"
            class="w-80"
            placeholder="Ví dụ: Học phí khóa IELTS là bao nhiêu?"
          />
        </UFormField>
        <UFormField label="Câu trả lời của bot">
          <UInput
            v-model="faqAnswer"
            class="w-96"
            placeholder="Ví dụ: Học phí khóa IELTS là 6.000.000 đồng một khóa."
          />
        </UFormField>
        <UFormField label="Từ khoá (cách nhau bằng dấu phẩy)">
          <UInput
            v-model="faqKeywords"
            class="w-80"
            placeholder="Ví dụ: học phí, học phí khóa ielts"
          />
        </UFormField>
        <UFormField label="Ưu tiên (nhỏ thắng khi hoà)">
          <UInput v-model="faqPriority" class="w-28" placeholder="100" />
        </UFormField>
        <UButton
          icon="i-lucide-file-question"
          :loading="busy === 'save-faq'"
          @click="saveFaq"
        >
          {{ editingFaqId ? 'Lưu câu hỏi' : 'Thêm câu hỏi' }}
        </UButton>
        <UButton
          v-if="editingFaqId"
          variant="soft"
          color="neutral"
          @click="resetFaqForm"
        >
          Huỷ sửa
        </UButton>
      </div>
      <UAlert
        v-if="faqs.error.value"
        color="error"
        variant="soft"
        :title="faqs.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadFaqs }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái câu hỏi">
          <USelect
            v-model="faqs.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(FAQ_STATUS_LABELS).map(([value, label]) => ({
                label,
                value,
              })),
            ]"
            class="w-52"
          />
        </UFormField>
        <USelect
          v-model="faqs.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="faqs.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!faqs.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có câu hỏi thường gặp nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Câu hỏi · Câu trả lời</th>
              <th class="px-4 py-3">Từ khoá · Lượt khớp</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="faq in faqs.items.value" :key="faq.id" class="border-t">
              <td class="px-4 py-3 font-medium">
                {{ faq.question }}
                <span class="block text-xs font-normal text-muted">
                  {{ TOPIC_LABELS[faq.topic] ?? faq.topic }} · ưu tiên
                  {{ faq.priority }}
                  <template v-if="faq.createdByName">
                    · tạo bởi {{ faq.createdByName }}
                  </template>
                </span>
                <span class="block text-xs font-normal text-muted">
                  {{ faq.answer }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>{{ faq.keywords.join(', ') || 'chưa có từ khoá' }}</span>
                <span class="block text-xs text-muted">
                  Đã khớp {{ faq.matchCount }} lượt
                  <template v-if="faq.lastMatchedAt">
                    · gần nhất {{ formatDateTime(faq.lastMatchedAt) }}
                  </template>
                </span>
              </td>
              <td class="px-4 py-3">
                {{ FAQ_STATUS_LABELS[faq.status] ?? faq.status }}
                <span
                  v-if="faq.publishedAt"
                  class="block text-xs text-muted"
                >
                  Xuất bản {{ formatDateTime(faq.publishedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div v-if="canManageFaqs" class="flex flex-wrap justify-end gap-2">
                  <UButton
                    v-if="faq.status !== 'archived'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="editFaq(faq)"
                  >
                    Sửa
                  </UButton>
                  <UButton
                    v-if="faq.status === 'draft'"
                    size="xs"
                    variant="soft"
                    :loading="busy === `status-faq-${faq.id}`"
                    @click="faqStatus(faq, 'published')"
                  >
                    Xuất bản
                  </UButton>
                  <UButton
                    v-if="faq.status === 'published'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `status-faq-${faq.id}`"
                    @click="faqStatus(faq, 'draft')"
                  >
                    Gỡ xuất bản
                  </UButton>
                  <UButton
                    v-if="faq.status !== 'archived'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `status-faq-${faq.id}`"
                    @click="faqStatus(faq, 'archived')"
                  >
                    Lưu trữ
                  </UButton>
                  <UButton
                    v-if="faq.status === 'archived'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `status-faq-${faq.id}`"
                    @click="faqStatus(faq, 'draft')"
                  >
                    Khôi phục nháp
                  </UButton>
                  <UButton
                    v-if="faq.status !== 'published'"
                    size="xs"
                    variant="soft"
                    color="error"
                    :loading="busy === `delete-faq-${faq.id}`"
                    @click="deleteFaq(faq)"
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
        v-if="faqs.total.value > faqs.perPage.value"
        v-model:page="faqs.page.value"
        :total="faqs.total.value"
        :items-per-page="faqs.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Sổ hội thoại nội bộ</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Kênh (chỉ là nhãn, không gửi ra ngoài)">
          <USelect
            v-model="conversationChannel"
            :items="Object.entries(CHANNEL_LABELS).map(([value, label]) => ({ label, value }))"
            class="w-56"
          />
        </UFormField>
        <UButton
          icon="i-lucide-messages-square"
          :loading="busy === 'create-conversation'"
          @click="createConversation"
        >
          Mở hội thoại
        </UButton>
      </div>
      <UAlert
        v-if="conversations.error.value"
        color="error"
        variant="soft"
        :title="conversations.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadConversations }]"
      />
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Trạng thái hội thoại">
          <USelect
            v-model="conversations.status.value"
            :items="[
              { label: 'Tất cả', value: 'all' },
              ...Object.entries(CONVERSATION_STATUS_LABELS).map(
                ([value, label]) => ({ label, value }),
              ),
            ]"
            class="w-56"
          />
        </UFormField>
        <USelect
          v-model="conversations.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="conversations.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!conversations.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Chưa có hội thoại nào khớp bộ lọc.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Hội thoại</th>
              <th class="px-4 py-3">Tin nhắn</th>
              <th class="px-4 py-3">Trạng thái</th>
              <th class="px-4 py-3 text-right">Thao tác</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="conversation in conversations.items.value"
              :key="conversation.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ CHANNEL_LABELS[conversation.channel] ?? conversation.channel }}
                <span class="block text-xs font-normal text-muted">
                  Mở {{ formatDateTime(conversation.createdAt) }}
                  <template v-if="conversation.assignedToName">
                    · phụ trách {{ conversation.assignedToName }}
                  </template>
                  <template v-else-if="conversation.createdByName">
                    · mở bởi {{ conversation.createdByName }}
                  </template>
                </span>
                <span
                  v-if="conversation.lastMessageAt"
                  class="block text-xs font-normal text-muted"
                >
                  Tin gần nhất {{ formatDateTime(conversation.lastMessageAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>{{ conversation.messagesTotal }} tin</span>
                <span class="block text-xs text-muted">
                  Khách {{ conversation.visitorMessages }} · bot
                  {{ conversation.botMessages }} · nhân viên
                  {{ conversation.staffMessages }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{
                  CONVERSATION_STATUS_LABELS[conversation.status] ??
                  conversation.status
                }}
                <span
                  v-if="conversation.escalatedAt"
                  class="block text-xs text-muted"
                >
                  Chuyển nhân viên
                  {{ formatDateTime(conversation.escalatedAt) }}
                </span>
                <span
                  v-if="conversation.closedAt"
                  class="block text-xs text-muted"
                >
                  Đóng {{ formatDateTime(conversation.closedAt) }}
                </span>
              </td>
              <td class="px-4 py-3">
                <div class="flex flex-wrap justify-end gap-2">
                  <UButton
                    size="xs"
                    variant="soft"
                    color="neutral"
                    @click="selectedConversationId = conversation.id"
                  >
                    Xem tin
                  </UButton>
                  <UButton
                    v-if="conversation.status === 'open'"
                    size="xs"
                    variant="soft"
                    color="warning"
                    :loading="busy === `escalate-conversation-${conversation.id}`"
                    @click="conversationAction(conversation, 'escalate')"
                  >
                    Chuyển nhân viên
                  </UButton>
                  <UButton
                    v-if="conversation.status !== 'closed'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `close-conversation-${conversation.id}`"
                    @click="conversationAction(conversation, 'close')"
                  >
                    Đóng
                  </UButton>
                  <UButton
                    v-if="conversation.status === 'closed'"
                    size="xs"
                    variant="soft"
                    color="neutral"
                    :loading="busy === `reopen-conversation-${conversation.id}`"
                    @click="conversationAction(conversation, 'reopen')"
                  >
                    Mở lại
                  </UButton>
                </div>
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="conversations.total.value > conversations.perPage.value"
        v-model:page="conversations.page.value"
        :total="conversations.total.value"
        :items-per-page="conversations.perPage.value"
      />
    </section>

    <section class="space-y-4">
      <h2 class="font-semibold">Tin nhắn của hội thoại</h2>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Hội thoại">
          <USelect
            v-model="selectedConversationId"
            :items="conversations.items.value.map((item) => ({ label: `${CHANNEL_LABELS[item.channel] ?? item.channel} · ${CONVERSATION_STATUS_LABELS[item.status] ?? item.status} · ${item.messagesTotal} tin`, value: item.id }))"
            class="w-96"
          />
        </UFormField>
        <USelect
          v-model="messages.perPage.value"
          :items="[20, 50, 100]"
          class="w-24"
          aria-label="Số dòng mỗi trang"
        />
      </div>
      <div v-if="selectedConversationId" class="flex flex-wrap items-end gap-3">
        <UFormField label="Người gửi">
          <USelect
            v-model="messageSender"
            :items="[
              { label: 'Khách (bot tự khớp câu trả lời)', value: 'visitor' },
              { label: 'Nhân viên trả lời', value: 'staff' },
            ]"
            class="w-72"
          />
        </UFormField>
        <UFormField label="Nội dung tin nhắn">
          <UInput
            v-model="messageBody"
            class="w-96"
            placeholder="Ví dụ: Cho em hỏi học phí khóa IELTS ạ"
          />
        </UFormField>
        <UButton
          icon="i-lucide-send"
          :loading="busy === 'send-message'"
          @click="sendMessage"
        >
          Ghi tin nhắn
        </UButton>
      </div>
      <UAlert
        v-if="messages.error.value"
        color="error"
        variant="soft"
        :title="messages.error.value"
        :actions="[{ label: 'Thử lại', onClick: loadMessages }]"
      />
      <div v-if="messages.loading.value" class="space-y-3">
        <USkeleton class="h-64 w-full" />
      </div>
      <div
        v-else-if="!messages.items.value.length"
        class="rounded-lg border border-dashed p-6 text-center text-sm text-muted"
      >
        Hội thoại chưa có tin nhắn nào.
      </div>
      <div v-else class="overflow-x-auto rounded-lg border">
        <table class="w-full text-sm">
          <thead class="bg-muted/50 text-left">
            <tr>
              <th class="px-4 py-3">Người gửi</th>
              <th class="px-4 py-3">Nội dung</th>
              <th class="px-4 py-3">Thời gian</th>
            </tr>
          </thead>
          <tbody>
            <tr
              v-for="message in messages.items.value"
              :key="message.id"
              class="border-t"
            >
              <td class="px-4 py-3 font-medium">
                {{ SENDER_LABELS[message.senderKind] ?? message.senderKind }}
                <span
                  v-if="message.staffUserName"
                  class="block text-xs font-normal text-muted"
                >
                  {{ message.staffUserName }}
                </span>
                <span class="block text-xs font-normal text-muted">
                  #{{ message.sequenceNo }}
                </span>
              </td>
              <td class="px-4 py-3">
                <span>{{ message.body }}</span>
                <span
                  v-if="message.matchedQuestion"
                  class="block text-xs text-muted"
                >
                  Khớp câu hỏi: {{ message.matchedQuestion }} · điểm
                  {{ message.matchScore }}
                </span>
              </td>
              <td class="px-4 py-3">
                {{ formatDateTime(message.createdAt) }}
              </td>
            </tr>
          </tbody>
        </table>
      </div>
      <UPagination
        v-if="messages.total.value > messages.perPage.value"
        v-model:page="messages.page.value"
        :total="messages.total.value"
        :items-per-page="messages.perPage.value"
      />
    </section>
  </div>
</template>
