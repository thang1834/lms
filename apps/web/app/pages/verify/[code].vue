<script setup lang="ts">
import type { PublicCertificateVerification } from '@lms/api-client';

// Public certificate verification (phase 7, issue #11,
// US-FRP-02): anyone holding the certificate code can
// confirm it without signing in. The backend returns only
// the minimal verification fields; a revoked certificate
// shows its revoked status and never the internal reason.
definePageMeta({ layout: false });

const route = useRoute();
const api = useApi();

const code = computed(() => String(route.params.code ?? ''));
const result = ref<PublicCertificateVerification | null>(null);
const loading = ref(true);
const notFound = ref(false);
const failed = ref(false);

function formatDate(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

onMounted(async () => {
  try {
    result.value = await api.get<PublicCertificateVerification>(
      `/api/v1/verify/${encodeURIComponent(code.value)}`,
    );
  } catch (error) {
    if (errorCode(error) === 'CERTIFICATE_NOT_FOUND') {
      notFound.value = true;
    } else {
      failed.value = true;
    }
  } finally {
    loading.value = false;
  }
});
</script>

<template>
  <div class="flex min-h-screen items-center justify-center px-4 py-10">
    <UCard class="w-full max-w-lg">
      <template #header>
        <div class="flex items-center gap-3">
          <UIcon name="i-lucide-award" class="size-8 text-primary-500" />
          <div>
            <h1 class="text-lg font-semibold">Xác thực chứng chỉ</h1>
            <p class="font-mono text-sm text-neutral-500 dark:text-neutral-400">
              {{ code }}
            </p>
          </div>
        </div>
      </template>

      <div v-if="loading" class="flex items-center gap-3 py-6 text-sm">
        <UIcon name="i-lucide-loader-circle" class="size-5 animate-spin" />
        Đang kiểm tra mã chứng chỉ…
      </div>

      <div v-else-if="notFound" class="space-y-2 py-2 text-sm">
        <UBadge color="error" variant="soft">Không tìm thấy chứng chỉ</UBadge>
        <p>
          Không có chứng chỉ nào với mã này. Kiểm tra lại mã in trên chứng chỉ
          (gồm cả dấu gạch ngang) rồi thử lại.
        </p>
      </div>

      <div v-else-if="failed" class="space-y-2 py-2 text-sm">
        <UBadge color="warning" variant="soft">Chưa kiểm tra được</UBadge>
        <p>Hệ thống chưa phản hồi. Tải lại trang sau ít phút.</p>
      </div>

      <div v-else-if="result" class="space-y-4 text-sm">
        <UBadge
          :color="result.status === 'issued' ? 'success' : 'error'"
          variant="soft"
          size="lg"
        >
          {{
            result.status === 'issued'
              ? 'Chứng chỉ còn hiệu lực'
              : 'Chứng chỉ đã bị thu hồi'
          }}
        </UBadge>
        <dl class="space-y-2">
          <div class="flex gap-2">
            <dt class="w-32 shrink-0 text-neutral-500">Học viên</dt>
            <dd class="font-medium">{{ result.studentName }}</dd>
          </div>
          <div class="flex gap-2">
            <dt class="w-32 shrink-0 text-neutral-500">Khoá học</dt>
            <dd class="font-medium">{{ result.courseName }}</dd>
          </div>
          <div class="flex gap-2">
            <dt class="w-32 shrink-0 text-neutral-500">Trung tâm cấp</dt>
            <dd class="font-medium">{{ result.centerName }}</dd>
          </div>
          <div class="flex gap-2">
            <dt class="w-32 shrink-0 text-neutral-500">Ngày cấp</dt>
            <dd class="font-medium">{{ formatDate(result.issuedAt) }}</dd>
          </div>
          <div class="flex gap-2">
            <dt class="w-32 shrink-0 text-neutral-500">Mã chứng chỉ</dt>
            <dd class="font-mono">{{ result.certificateCode }}</dd>
          </div>
        </dl>
        <p v-if="result.status === 'revoked'" class="text-neutral-500">
          Chứng chỉ này không còn hiệu lực. Liên hệ trung tâm cấp chứng chỉ nếu
          cần thêm thông tin.
        </p>
      </div>
    </UCard>
  </div>
</template>
