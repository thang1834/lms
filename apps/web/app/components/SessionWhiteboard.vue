<script setup lang="ts">
import type {
  SaveWhiteboardRequest,
  SessionWhiteboard,
  WhiteboardScene,
  WhiteboardStroke,
} from '@lms/api-client';

// Digital whiteboard of one class session (phase 6, issue #10,
// FR-COCKPIT-03): a plain Canvas freehand board -- pen, color,
// width, eraser, undo, clear -- with no drawing library, the
// Vue-native answer to the deferred Excalidraw route (ADR-0003).
// Strokes live on a logical 1600x900 canvas and replay in order,
// so the eraser (destination-out on replay) is exact and an
// enrolled student sees the same board read-only. Writers
// autosave a few seconds after drawing stops, sending the
// sceneVersion they based the drawing on; a VERSION_CONFLICT
// reloads the newer board instead of overwriting a colleague.
// Readers poll every 10 seconds: there is no WebSocket push yet.
const props = defineProps<{ sessionId: string }>();

const api = useApi();
const toast = useToast();

const board = ref<SessionWhiteboard | null>(null);
const loading = ref(true);
const loadError = ref<string | null>(null);
const titleInput = ref('');
const tool = ref<'pen' | 'eraser'>('pen');
const color = ref('#0f172a');
const strokeWidth = ref(3);
const dirty = ref(false);
const saving = ref(false);
const lastSavedAt = ref<string | null>(null);

const COLOR_PRESETS = ['#0f172a', '#dc2626', '#2563eb', '#16a34a', '#d97706', '#9333ea'];

const canWrite = computed(() => board.value?.canWrite ?? false);
const scene = computed<WhiteboardScene | null>(() => board.value?.scene ?? null);
const strokeCount = computed(() => scene.value?.strokes.length ?? 0);

const canvasRef = ref<HTMLCanvasElement | null>(null);
let drawingStroke: WhiteboardStroke | null = null;
// Snapshots of the stroke list before each change, for undo
// (including undoing a clear). Capped so a long lesson does not
// grow memory without bound.
const undoStack: WhiteboardStroke[][] = [];
let autosaveTimer: ReturnType<typeof setTimeout> | null = null;
let pollTimer: ReturnType<typeof setInterval> | null = null;
// Counts local edits so a save finishing late does not clear the
// dirty flag of strokes drawn while it was in flight.
let editCounter = 0;

function formatTime(value: string): string {
  return new Intl.DateTimeFormat('vi-VN', {
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    timeZone: 'Asia/Ho_Chi_Minh',
  }).format(new Date(value));
}

function applyBoard(next: SessionWhiteboard) {
  board.value = next;
  titleInput.value = next.title ?? '';
  lastSavedAt.value = next.updatedAt;
  dirty.value = false;
  undoStack.length = 0;
  nextTick(redraw);
}

async function loadBoard() {
  loading.value = true;
  loadError.value = null;
  try {
    applyBoard(
      await api.get<SessionWhiteboard>(
        `/api/v1/teacher/cockpit/${props.sessionId}/whiteboard`,
      ),
    );
  } catch (error) {
    board.value = null;
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
    // The canvas only enters the DOM once loading clears.
    nextTick(redraw);
  }
}

// Silent refresh for readers (and idle writers): only replaces
// the board when the server version moved and there is no local
// unsaved drawing to lose.
async function refreshQuietly() {
  if (!board.value || dirty.value || saving.value || drawingStroke) return;
  try {
    const next = await api.get<SessionWhiteboard>(
      `/api/v1/teacher/cockpit/${props.sessionId}/whiteboard`,
    );
    if (next.sceneVersion !== board.value.sceneVersion) {
      applyBoard(next);
    }
  } catch {
    // Keep showing the previous board; the next tick retries.
  }
}

function canvasContext(): CanvasRenderingContext2D | null {
  const canvas = canvasRef.value;
  const current = scene.value;
  if (!canvas || !current) return null;
  const dpr = Math.min(window.devicePixelRatio || 1, 2);
  const backingWidth = Math.round(current.width * dpr);
  const backingHeight = Math.round(current.height * dpr);
  if (canvas.width !== backingWidth || canvas.height !== backingHeight) {
    canvas.width = backingWidth;
    canvas.height = backingHeight;
  }
  const ctx = canvas.getContext('2d');
  if (!ctx) return null;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.lineCap = 'round';
  ctx.lineJoin = 'round';
  return ctx;
}

function drawStroke(ctx: CanvasRenderingContext2D, stroke: WhiteboardStroke) {
  if (stroke.points.length === 0) return;
  ctx.save();
  ctx.globalCompositeOperation = stroke.tool === 'eraser' ? 'destination-out' : 'source-over';
  ctx.strokeStyle = stroke.color;
  ctx.fillStyle = stroke.color;
  ctx.lineWidth = stroke.width;
  const first = stroke.points[0]!;
  if (stroke.points.length === 1) {
    ctx.beginPath();
    ctx.arc(first[0], first[1], stroke.width / 2, 0, Math.PI * 2);
    ctx.fill();
  } else {
    ctx.beginPath();
    ctx.moveTo(first[0], first[1]);
    for (const point of stroke.points.slice(1)) {
      ctx.lineTo(point[0], point[1]);
    }
    ctx.stroke();
  }
  ctx.restore();
}

function redraw() {
  const ctx = canvasContext();
  const current = scene.value;
  if (!ctx || !current) return;
  ctx.clearRect(0, 0, current.width, current.height);
  for (const stroke of current.strokes) {
    drawStroke(ctx, stroke);
  }
}

function pointerPoint(event: PointerEvent): [number, number] | null {
  const canvas = canvasRef.value;
  const current = scene.value;
  if (!canvas || !current) return null;
  const rect = canvas.getBoundingClientRect();
  if (rect.width === 0 || rect.height === 0) return null;
  const x = ((event.clientX - rect.left) / rect.width) * current.width;
  const y = ((event.clientY - rect.top) / rect.height) * current.height;
  return [
    Math.min(Math.max(x, 0), current.width),
    Math.min(Math.max(y, 0), current.height),
  ];
}

function pushUndo() {
  if (!scene.value) return;
  undoStack.push(JSON.parse(JSON.stringify(scene.value.strokes)) as WhiteboardStroke[]);
  if (undoStack.length > 50) undoStack.shift();
}

function markDirty() {
  dirty.value = true;
  editCounter += 1;
  scheduleAutosave();
}

function scheduleAutosave() {
  if (autosaveTimer) clearTimeout(autosaveTimer);
  // Debounce 3s after drawing stops (architecture section 9):
  // a continuous stroke is one save, not one per pointer move.
  autosaveTimer = setTimeout(() => {
    void saveBoard();
  }, 3000);
}

function onPointerDown(event: PointerEvent) {
  if (!canWrite.value || !scene.value) return;
  const point = pointerPoint(event);
  if (!point) return;
  event.preventDefault();
  canvasRef.value?.setPointerCapture(event.pointerId);
  pushUndo();
  drawingStroke = {
    id: `s${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`,
    tool: tool.value,
    color: color.value,
    width: strokeWidth.value,
    points: [point],
  };
  scene.value.strokes.push(drawingStroke);
  const ctx = canvasContext();
  if (ctx) drawStroke(ctx, drawingStroke);
}

function onPointerMove(event: PointerEvent) {
  if (!drawingStroke) return;
  const point = pointerPoint(event);
  if (!point) return;
  const last = drawingStroke.points[drawingStroke.points.length - 1]!;
  // Skip sub-pixel jitter: fewer stored points, same line.
  if (Math.hypot(point[0] - last[0], point[1] - last[1]) < 2) return;
  drawingStroke.points.push(point);
  const ctx = canvasContext();
  if (ctx) {
    drawStroke(ctx, { ...drawingStroke, points: [last, point] });
  }
}

function onPointerUp() {
  if (!drawingStroke) return;
  drawingStroke = null;
  markDirty();
}

function undo() {
  if (!canWrite.value || !scene.value) return;
  const previous = undoStack.pop();
  if (!previous) return;
  scene.value.strokes = previous;
  redraw();
  markDirty();
}

function clearBoard() {
  if (!canWrite.value || !scene.value || scene.value.strokes.length === 0) return;
  pushUndo();
  scene.value.strokes = [];
  redraw();
  markDirty();
}

async function saveBoard() {
  if (!board.value || !scene.value || !canWrite.value || saving.value) return;
  if (!dirty.value && titleInput.value.trim() === (board.value.title ?? '')) return;
  saving.value = true;
  const savedEditCounter = editCounter;
  try {
    const body: SaveWhiteboardRequest = {
      title: titleInput.value.trim(),
      baseVersion: board.value.sceneVersion,
      scene: scene.value,
    };
    const saved = await api.post<SessionWhiteboard>(
      `/api/v1/teacher/cockpit/${props.sessionId}/whiteboard`,
      body,
    );
    board.value = saved;
    titleInput.value = saved.title ?? '';
    lastSavedAt.value = saved.updatedAt;
    if (editCounter === savedEditCounter) {
      dirty.value = false;
    } else {
      scheduleAutosave();
    }
  } catch (error) {
    if (errorCode(error) === 'VERSION_CONFLICT') {
      toast.add({ title: errorMessage(error), color: 'warning' });
      await loadBoard();
    } else {
      // Keep the local drawing dirty so the next autosave or
      // the manual save button retries it.
      toast.add({ title: errorMessage(error), color: 'error' });
    }
  } finally {
    saving.value = false;
  }
}

watch(
  () => props.sessionId,
  () => {
    void loadBoard();
  },
);

onMounted(() => {
  void loadBoard();
  pollTimer = setInterval(() => {
    void refreshQuietly();
  }, 10000);
});
onUnmounted(() => {
  if (autosaveTimer) clearTimeout(autosaveTimer);
  if (pollTimer) clearInterval(pollTimer);
});
</script>

<template>
  <UCard>
    <template #header>
      <div class="flex flex-wrap items-center gap-2">
        <h2 class="font-semibold">Bảng trắng kỹ thuật số</h2>
        <UBadge v-if="board" color="neutral" variant="soft">
          {{ canWrite ? 'Bạn vẽ được' : 'Chỉ xem' }}
        </UBadge>
        <UBadge v-if="dirty" color="warning" variant="soft">Chưa lưu</UBadge>
        <span class="text-xs text-neutral-500 dark:text-neutral-400">
          <template v-if="saving">Đang lưu…</template>
          <template v-else-if="lastSavedAt">
            Đã lưu lúc {{ formatTime(lastSavedAt)
            }}<template v-if="board?.updatedByName"> bởi {{ board.updatedByName }}</template>
            · {{ strokeCount }} nét
          </template>
          <template v-else>Buổi này chưa có bảng vẽ nào.</template>
        </span>
      </div>
    </template>

    <div v-if="loading" class="space-y-2">
      <USkeleton class="aspect-video w-full" />
    </div>
    <UAlert
      v-else-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadBoard">Thử lại</UButton>
      </template>
    </UAlert>
    <div v-else-if="board" class="space-y-3">
      <div v-if="canWrite" class="flex flex-wrap items-end gap-3">
        <div class="flex gap-1">
          <UButton
            icon="i-lucide-pencil"
            :variant="tool === 'pen' ? 'solid' : 'soft'"
            @click="tool = 'pen'"
          >
            Bút
          </UButton>
          <UButton
            icon="i-lucide-eraser"
            :variant="tool === 'eraser' ? 'solid' : 'soft'"
            @click="tool = 'eraser'"
          >
            Tẩy
          </UButton>
        </div>
        <div class="flex items-center gap-1" aria-label="Màu bút">
          <button
            v-for="preset in COLOR_PRESETS"
            :key="preset"
            type="button"
            class="h-7 w-7 rounded-full border-2"
            :class="color === preset ? 'border-primary' : 'border-neutral-300 dark:border-neutral-700'"
            :style="{ backgroundColor: preset }"
            :aria-label="`Màu ${preset}`"
            @click="color = preset"
          />
          <input
            v-model="color"
            type="color"
            class="h-7 w-10 cursor-pointer rounded border border-neutral-300 bg-transparent dark:border-neutral-700"
            aria-label="Chọn màu khác"
          />
        </div>
        <UFormField :label="`Độ dày nét: ${strokeWidth}`">
          <input
            v-model.number="strokeWidth"
            type="range"
            min="1"
            max="24"
            step="1"
            class="w-32 accent-primary"
          />
        </UFormField>
        <div class="flex gap-1">
          <UButton icon="i-lucide-undo-2" variant="soft" @click="undo">Hoàn tác</UButton>
          <UButton
            icon="i-lucide-trash-2"
            color="error"
            variant="soft"
            :disabled="strokeCount === 0"
            @click="clearBoard"
          >
            Xoá bảng
          </UButton>
        </div>
        <UFormField label="Tiêu đề bảng vẽ" class="min-w-56 flex-1">
          <UInput
            v-model="titleInput"
            placeholder="Ví dụ: Sơ đồ kiến trúc hệ thống"
            class="w-full"
            @update:model-value="markDirty"
          />
        </UFormField>
        <UButton icon="i-lucide-save" :loading="saving" @click="saveBoard">Lưu bảng</UButton>
      </div>

      <div
        class="overflow-hidden rounded-lg border border-neutral-200 dark:border-neutral-800"
        :style="{ backgroundColor: scene?.background ?? '#ffffff' }"
      >
        <canvas
          ref="canvasRef"
          class="block aspect-video w-full touch-none"
          :class="canWrite ? 'cursor-crosshair' : ''"
          @pointerdown="onPointerDown"
          @pointermove="onPointerMove"
          @pointerup="onPointerUp"
          @pointercancel="onPointerUp"
        />
      </div>
      <p class="text-xs text-neutral-500 dark:text-neutral-400">
        <template v-if="canWrite">
          Vẽ trực tiếp trên bảng; hệ thống tự lưu sau khoảng 3 giây ngừng vẽ (hoặc bấm Lưu
          bảng). Học viên lớp xem lại được bảng này, kể cả sau buổi học. Chưa đồng bộ realtime
          qua WebSocket: học viên thấy nét mới khi bảng tự tải lại mỗi 10 giây.
        </template>
        <template v-else>
          Bảng vẽ của giáo viên trong buổi học, bạn chỉ xem. Bảng tự cập nhật mỗi 10 giây khi
          giáo viên vẽ thêm; chưa phải realtime qua WebSocket.
        </template>
      </p>
    </div>
  </UCard>
</template>
