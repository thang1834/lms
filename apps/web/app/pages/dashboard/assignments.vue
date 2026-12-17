<script setup lang="ts">
import type {
  Assignment,
  AssignmentExaminer,
  AssignmentRubric,
  AssignmentSubmissions,
  Class,
  ClassGradebook,
  ExaminerCandidate,
  GradebookConfig,
  GradebookConfigProposal,
  GradingSuggestion,
  SubmissionEntry,
  SubmissionRubricGrade,
  VoiceFeedbackNote,
} from '@lms/api-client';

// Class assignments, submissions, grading and the weighted
// gradebook (phase 4, issue #8). Staff create assignments for a
// class with a gradebook weight coefficient, read the submission
// sheet, grade with score + feedback (or by rubric criteria
// summing to the assignment scale) and publish grades; a student
// submits text and/or a link and sees scores, including the
// per-criterion breakdown, only after publishing; a parent sees
// only the gradebook rows of linked, enrolled children with
// published scores. The backend scopes TEACHER/TA to assigned
// classes, STUDENT to enrolled classes and PARENT to linked
// children's classes; an examiner sees only assignments they are
// assigned to grade, grades them like a TA, and never publishes
// grades or reads the class gradebook. Whoever may update an
// assignment manages its examiners. Course gradebook component
// weights (attendance/homework/midterm/final project) follow the
// gradebook:configure flow: a teacher proposes weights for the
// course of a class they teach, a manager approves or rejects,
// and the proposer never reviews their own proposal. A grader
// also records voice-note feedback (30 seconds to 2 minutes in
// the browser) on a submission; the student listens next to
// the graded work after grades are published, like the written
// feedback. The grading assistant drafts feedback and a
// suggested score from a local analysis (no external AI
// provider yet); a grader approves, edits or rejects the
// draft, and only an approved suggestion reaches the student
// after grades are published. File upload and the code
// editor are later slices.
const api = useApi();
const auth = useAuthStore();
const toast = useToast();

const STAFF_ROLES = ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'CLASS_COORDINATOR', 'TEACHER', 'TA'];
const isStaff = computed(() => STAFF_ROLES.some((role) => auth.roles.includes(role)));
const isStudent = computed(() => !isStaff.value && auth.roles.includes('STUDENT'));
const isParent = computed(
  () => !isStaff.value && !isStudent.value && auth.roles.includes('PARENT'),
);
const isExaminer = computed(
  () =>
    !isStaff.value && !isStudent.value && !isParent.value && auth.roles.includes('EXAMINER'),
);
const canWriteAssignments = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER'].some((role) => auth.roles.includes(role)),
);
const canGrade = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER', 'TA', 'EXAMINER'].some((role) =>
    auth.roles.includes(role),
  ),
);
const canPublish = computed(() =>
  ['ACADEMIC_MANAGER', 'TEACHER'].some((role) => auth.roles.includes(role)),
);
// gradebook:configure (RBAC matrix 3.6): SUPER_ADMIN and
// ACADEMIC_MANAGER propose and review for the whole center,
// TEACHER proposes for courses of classes they teach or assist.
const canConfigureGradebook = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER', 'TEACHER'].some((role) =>
    auth.roles.includes(role),
  ),
);
const canReviewGradebookConfig = computed(() =>
  ['SUPER_ADMIN', 'ACADEMIC_MANAGER'].some((role) => auth.roles.includes(role)),
);

function formatDateTime(value: string | null): string {
  if (!value) return 'Không có hạn';
  return new Intl.DateTimeFormat('vi-VN', {
    day: '2-digit',
    month: '2-digit',
    year: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  }).format(new Date(value));
}
function formatScore(value: number | null): string {
  return value === null ? '—' : value.toLocaleString('vi-VN', { maximumFractionDigits: 2 });
}

// --- Class picker ----------------------------------------------------
const classes = ref<Class[]>([]);
const selectedClassId = ref('');
const loading = ref(true);
const loadError = ref<string | null>(null);
const classOptions = computed(() =>
  classes.value.map((item) => ({ label: `${item.code} — ${item.name}`, value: item.id })),
);

async function loadClasses() {
  loading.value = true;
  loadError.value = null;
  try {
    const result = await api.getPage<Class>('/api/v1/classes?page=1&perPage=100');
    classes.value = result.items;
    if (classes.value.length > 0 && !selectedClassId.value) {
      selectedClassId.value = classes.value[0]!.id;
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    loading.value = false;
  }
}

// --- Assignment list -------------------------------------------------
const assignments = ref<Assignment[]>([]);
const assignmentPage = ref(1);
const assignmentPerPage = ref(20);
const assignmentTotal = ref(0);
const assignmentsLoading = ref(false);
const selectedAssignmentId = ref('');
const selectedAssignment = computed(
  () => assignments.value.find((item) => item.id === selectedAssignmentId.value) ?? null,
);

async function loadAssignments() {
  assignments.value = [];
  sheet.value = null;
  // A parent reads only the gradebook of linked children; the
  // assignment list itself stays closed to parents.
  if (!selectedClassId.value || isParent.value) return;
  assignmentsLoading.value = true;
  try {
    const result = await api.getPage<Assignment>(
      `/api/v1/classes/${selectedClassId.value}/assignments?page=${assignmentPage.value}&perPage=${assignmentPerPage.value}`,
    );
    assignments.value = result.items;
    assignmentTotal.value = result.meta?.total ?? result.items.length;
    if (!assignments.value.some((item) => item.id === selectedAssignmentId.value)) {
      selectedAssignmentId.value = assignments.value[0]?.id ?? '';
    }
    prefillSubmission();
    if (isStaff.value || isExaminer.value) await loadSheet();
    await loadRubric();
    await loadExaminers();
    await loadMyVoiceNotes();
    await loadMySuggestions();
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    assignmentsLoading.value = false;
  }
}

// --- Create / edit assignment (staff writers) ------------------------
const formOpen = ref(false);
const editingId = ref('');
const savingAssignment = ref(false);
const form = reactive({
  title: '',
  description: '',
  maxScore: 10,
  weight: 1,
  dueAt: '',
  allowLate: true,
  status: 'published',
});
const STATUS_OPTIONS = [
  { label: 'Đã giao cho học viên', value: 'published' },
  { label: 'Nháp (học viên chưa thấy)', value: 'draft' },
];

function openCreateForm() {
  editingId.value = '';
  Object.assign(form, {
    title: '',
    description: '',
    maxScore: 10,
    weight: 1,
    dueAt: '',
    allowLate: true,
    status: 'published',
  });
  formOpen.value = true;
}
function openEditForm(assignment: Assignment) {
  editingId.value = assignment.id;
  Object.assign(form, {
    title: assignment.title,
    description: assignment.description ?? '',
    maxScore: assignment.maxScore,
    weight: assignment.weight,
    dueAt: assignment.dueAt ? assignment.dueAt.slice(0, 16) : '',
    allowLate: assignment.allowLate,
    status: assignment.status,
  });
  formOpen.value = true;
}
async function saveAssignment() {
  if (!selectedClassId.value) return;
  savingAssignment.value = true;
  try {
    const body = {
      title: form.title,
      description: form.description.trim() || null,
      maxScore: Number(form.maxScore),
      weight: Number(form.weight),
      dueAt: form.dueAt ? new Date(form.dueAt).toISOString() : null,
      allowLate: form.allowLate,
      status: form.status,
    };
    if (editingId.value) {
      await api.put<Assignment>(`/api/v1/assignments/${editingId.value}`, body);
      toast.add({ title: 'Đã cập nhật bài tập.', color: 'success' });
    } else {
      await api.post<Assignment>(`/api/v1/classes/${selectedClassId.value}/assignments`, body);
      toast.add({ title: 'Đã giao bài tập cho lớp.', color: 'success' });
    }
    formOpen.value = false;
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingAssignment.value = false;
  }
}

// --- Student submission ----------------------------------------------
const submissionText = ref('');
const submissionUrl = ref('');
const submitting = ref(false);

function prefillSubmission() {
  submissionText.value = selectedAssignment.value?.mySubmission?.contentText ?? '';
  submissionUrl.value = selectedAssignment.value?.mySubmission?.contentUrl ?? '';
}
async function submitWork() {
  if (!selectedAssignment.value) return;
  submitting.value = true;
  try {
    const updated = await api.post<Assignment>(
      `/api/v1/assignments/${selectedAssignment.value.id}/submissions`,
      {
        contentText: submissionText.value.trim() || null,
        contentUrl: submissionUrl.value.trim() || null,
      },
    );
    toast.add({
      title: updated.mySubmission?.isLate
        ? 'Đã nộp bài (nộp muộn so với hạn).'
        : 'Đã nộp bài đúng hạn.',
      color: 'success',
    });
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    submitting.value = false;
  }
}

// --- Submission sheet + grading (staff) ------------------------------
const sheet = ref<AssignmentSubmissions | null>(null);
const sheetLoading = ref(false);
const entryPage = ref(1);
const entryPerPage = ref(20);
const gradeDraft = ref<Record<string, { score: string; feedback: string }>>({});
const gradingId = ref('');
const publishing = ref(false);

const pagedEntries = computed(() => {
  const entries = sheet.value?.entries ?? [];
  const start = (entryPage.value - 1) * entryPerPage.value;
  return entries.slice(start, start + entryPerPage.value);
});

async function loadSheet() {
  sheet.value = null;
  entryPage.value = 1;
  if (!selectedAssignmentId.value || (!isStaff.value && !isExaminer.value)) return;
  sheetLoading.value = true;
  try {
    sheet.value = await api.get<AssignmentSubmissions>(
      `/api/v1/assignments/${selectedAssignmentId.value}/submissions`,
    );
    gradeDraft.value = Object.fromEntries(
      sheet.value.entries
        .filter((entry) => entry.submissionId)
        .map((entry) => [
          entry.submissionId!,
          {
            score: entry.score === null ? '' : String(entry.score),
            feedback: entry.feedback ?? '',
          },
        ]),
    );
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    sheetLoading.value = false;
  }
}

async function gradeEntry(submissionId: string) {
  const draft = gradeDraft.value[submissionId];
  if (!draft) return;
  gradingId.value = submissionId;
  try {
    await api.put(`/api/v1/submissions/${submissionId}/grade`, {
      score: Number(draft.score),
      feedback: draft.feedback.trim() || null,
    });
    toast.add({ title: 'Đã chấm bài.', color: 'success' });
    await loadSheet();
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    gradingId.value = '';
  }
}

async function togglePublish() {
  if (!selectedAssignment.value) return;
  publishing.value = true;
  try {
    const updated = await api.post<Assignment>(
      `/api/v1/assignments/${selectedAssignment.value.id}/publish-grades`,
      { published: !selectedAssignment.value.gradesPublished },
    );
    toast.add({
      title: updated.gradesPublished
        ? 'Đã công bố điểm cho học viên.'
        : 'Đã ẩn điểm khỏi học viên.',
      color: 'success',
    });
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    publishing.value = false;
  }
}

// --- Voice-note feedback (FR-AI-GRD-02) ------------------------------
// A grader records 30 seconds to 2 minutes in the browser and
// attaches it to one submission; the student hears it after
// grades are published. Playback fetches the audio as a blob
// through the permission-checked API (no public file URL).
const MIN_VOICE_SECONDS = 30;
const MAX_VOICE_SECONDS = 120;
const voiceTarget = ref<{ submissionId: string; studentName: string } | null>(null);
const voiceNotes = ref<VoiceFeedbackNote[]>([]);
const voiceNotesLoading = ref(false);
const myVoiceNotes = ref<VoiceFeedbackNote[]>([]);
const voiceAudioUrls = ref<Record<string, string>>({});
const recording = ref(false);
const recordingSeconds = ref(0);
const recordedBlob = ref<Blob | null>(null);
const recordedUrl = ref('');
const recordedSeconds = ref(0);
const sendingVoice = ref(false);
const deletingVoiceId = ref('');
let mediaRecorder: MediaRecorder | null = null;
let mediaStream: MediaStream | null = null;
let recordingTimer: ReturnType<typeof setInterval> | null = null;
let recordingStartedAt = 0;

function formatVoiceDuration(seconds: number): string {
  const minutes = Math.floor(seconds / 60);
  const rest = seconds % 60;
  return `${minutes}:${String(rest).padStart(2, '0')}`;
}

async function loadVoiceNotes(submissionId: string): Promise<VoiceFeedbackNote[]> {
  return api.get<VoiceFeedbackNote[]>(
    `/api/v1/submissions/${submissionId}/voice-feedback`,
  );
}

async function openVoicePanel(entry: SubmissionEntry) {
  if (!entry.submissionId) return;
  stopRecording();
  discardRecording();
  voiceTarget.value = { submissionId: entry.submissionId, studentName: entry.studentName };
  voiceNotes.value = [];
  voiceNotesLoading.value = true;
  try {
    voiceNotes.value = await loadVoiceNotes(entry.submissionId);
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    voiceNotesLoading.value = false;
  }
}

function closeVoicePanel() {
  stopRecording();
  discardRecording();
  voiceTarget.value = null;
  voiceNotes.value = [];
}

async function loadMyVoiceNotes() {
  myVoiceNotes.value = [];
  const mySubmission = selectedAssignment.value?.mySubmission;
  if (!isStudent.value || !mySubmission) return;
  try {
    // Empty until grades are published (backend masking rule).
    myVoiceNotes.value = await loadVoiceNotes(mySubmission.id);
  } catch {
    // The written feedback above stays usable if this fails.
    myVoiceNotes.value = [];
  }
}

async function playVoiceNote(note: VoiceFeedbackNote) {
  if (voiceAudioUrls.value[note.id]) return;
  try {
    const blob = await api.getBlob(`/api/v1/voice-feedback/${note.id}/audio`);
    voiceAudioUrls.value = {
      ...voiceAudioUrls.value,
      [note.id]: URL.createObjectURL(blob),
    };
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  }
}

async function startRecording() {
  if (recording.value) return;
  if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === 'undefined') {
    toast.add({
      title: 'Trình duyệt này chưa hỗ trợ ghi âm trực tiếp. Hãy dùng Chrome, Edge, Firefox hoặc Safari mới.',
      color: 'error',
    });
    return;
  }
  try {
    mediaStream = await navigator.mediaDevices.getUserMedia({ audio: true });
  } catch {
    toast.add({
      title: 'Chưa cấp quyền micro. Hãy cho phép trình duyệt dùng micro rồi ghi âm lại.',
      color: 'error',
    });
    return;
  }
  discardRecording();
  const chunks: Blob[] = [];
  mediaRecorder = new MediaRecorder(mediaStream);
  mediaRecorder.ondataavailable = (event) => {
    if (event.data.size > 0) chunks.push(event.data);
  };
  mediaRecorder.onstop = () => {
    const type = mediaRecorder?.mimeType || 'audio/webm';
    recordedBlob.value = new Blob(chunks, { type });
    recordedUrl.value = URL.createObjectURL(recordedBlob.value);
    recordedSeconds.value = Math.min(
      MAX_VOICE_SECONDS,
      Math.max(0, Math.round((Date.now() - recordingStartedAt) / 1000)),
    );
    mediaStream?.getTracks().forEach((track) => track.stop());
    mediaStream = null;
    mediaRecorder = null;
  };
  recordingStartedAt = Date.now();
  recordingSeconds.value = 0;
  recording.value = true;
  mediaRecorder.start();
  recordingTimer = setInterval(() => {
    recordingSeconds.value = Math.floor((Date.now() - recordingStartedAt) / 1000);
    if (recordingSeconds.value >= MAX_VOICE_SECONDS) stopRecording();
  }, 250);
}

function stopRecording() {
  if (recordingTimer) {
    clearInterval(recordingTimer);
    recordingTimer = null;
  }
  if (recording.value && mediaRecorder?.state === 'recording') {
    mediaRecorder.stop();
  }
  recording.value = false;
}

function discardRecording() {
  if (recordedUrl.value) URL.revokeObjectURL(recordedUrl.value);
  recordedUrl.value = '';
  recordedBlob.value = null;
  recordedSeconds.value = 0;
}

async function sendVoiceNote() {
  if (!voiceTarget.value || !recordedBlob.value) return;
  if (recordedSeconds.value < MIN_VOICE_SECONDS) {
    toast.add({
      title: `Ghi âm nhận xét cần tối thiểu ${MIN_VOICE_SECONDS} giây. Hãy ghi lại dài hơn.`,
      color: 'error',
    });
    return;
  }
  sendingVoice.value = true;
  try {
    const created = await api.postBinary<VoiceFeedbackNote>(
      `/api/v1/submissions/${voiceTarget.value.submissionId}/voice-feedback`,
      recordedBlob.value,
      { 'x-voice-duration-seconds': String(recordedSeconds.value) },
    );
    voiceNotes.value = [...voiceNotes.value, created];
    discardRecording();
    toast.add({
      title: 'Đã gửi ghi âm nhận xét. Học viên nghe được sau khi công bố điểm.',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    sendingVoice.value = false;
  }
}

async function deleteVoiceNote(note: VoiceFeedbackNote) {
  deletingVoiceId.value = note.id;
  try {
    await api.delete(`/api/v1/voice-feedback/${note.id}`);
    voiceNotes.value = voiceNotes.value.filter((item) => item.id !== note.id);
    myVoiceNotes.value = myVoiceNotes.value.filter((item) => item.id !== note.id);
    toast.add({ title: 'Đã xoá ghi âm nhận xét.', color: 'success' });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    deletingVoiceId.value = '';
  }
}

onUnmounted(() => {
  stopRecording();
  mediaStream?.getTracks().forEach((track) => track.stop());
  discardRecording();
  Object.values(voiceAudioUrls.value).forEach((url) => URL.revokeObjectURL(url));
});


// --- Grading-assistant suggestions (FR-AI-GRD-01) -------------------
// A grader generates a draft (feedback + findings + suggested
// score) from the local analyser, then approves it with edits
// or rejects it. Nothing reaches the student automatically:
// only an approved suggestion shows, after grades are
// published, and the official score still goes through the
// grading table (the draft can prefill it).
const suggestionTarget = ref<{ submissionId: string; studentName: string } | null>(null);
const suggestions = ref<GradingSuggestion[]>([]);
const suggestionsLoading = ref(false);
const generatingSuggestion = ref(false);
const reviewingSuggestionId = ref('');
const suggestionDraft = ref<
  Record<string, { feedback: string; score: string; reason: string }>
>({});
const mySuggestions = ref<GradingSuggestion[]>([]);

function suggestionStatusLabel(status: GradingSuggestion['status']): string {
  if (status === 'approved') return 'Đã duyệt';
  if (status === 'rejected') return 'Đã từ chối';
  return 'Bản nháp chờ duyệt';
}
function suggestionStatusColor(
  status: GradingSuggestion['status'],
): 'success' | 'error' | 'warning' {
  if (status === 'approved') return 'success';
  if (status === 'rejected') return 'error';
  return 'warning';
}

async function loadSuggestions(
  submissionId: string,
): Promise<GradingSuggestion[]> {
  return api.get<GradingSuggestion[]>(
    `/api/v1/submissions/${submissionId}/grading-suggestions`,
  );
}

function syncSuggestionDrafts() {
  suggestionDraft.value = Object.fromEntries(
    suggestions.value.map((item) => [
      item.id,
      {
        feedback: item.reviewedFeedback ?? item.draftFeedback,
        score:
          item.reviewedScore === null
            ? item.suggestedScore === null
              ? ''
              : String(item.suggestedScore)
            : String(item.reviewedScore),
        reason: '',
      },
    ]),
  );
}

async function openSuggestionPanel(entry: SubmissionEntry) {
  if (!entry.submissionId) return;
  suggestionTarget.value = {
    submissionId: entry.submissionId,
    studentName: entry.studentName,
  };
  suggestions.value = [];
  suggestionsLoading.value = true;
  try {
    suggestions.value = await loadSuggestions(entry.submissionId);
    syncSuggestionDrafts();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    suggestionsLoading.value = false;
  }
}

function closeSuggestionPanel() {
  suggestionTarget.value = null;
  suggestions.value = [];
}

async function generateSuggestion() {
  if (!suggestionTarget.value) return;
  generatingSuggestion.value = true;
  try {
    const created = await api.post<GradingSuggestion>(
      `/api/v1/submissions/${suggestionTarget.value.submissionId}/grading-suggestions`,
      {},
    );
    suggestions.value = [
      created,
      ...suggestions.value.filter((item) => item.id !== created.id),
    ];
    syncSuggestionDrafts();
    toast.add({
      title: 'Đã tạo bản nháp gợi ý. Kiểm tra, sửa nếu cần rồi duyệt hoặc từ chối.',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    generatingSuggestion.value = false;
  }
}

async function approveSuggestion(item: GradingSuggestion) {
  const draft = suggestionDraft.value[item.id];
  reviewingSuggestionId.value = item.id;
  try {
    const updated = await api.post<GradingSuggestion>(
      `/api/v1/grading-suggestions/${item.id}/approve`,
      {
        feedback: draft?.feedback.trim() || undefined,
        score: draft?.score === '' || draft === undefined ? undefined : Number(draft.score),
      },
    );
    suggestions.value = suggestions.value.map((entry) =>
      entry.id === updated.id ? updated : entry,
    );
    syncSuggestionDrafts();
    toast.add({
      title:
        'Đã duyệt nhận xét. Học viên thấy bản đã duyệt sau khi công bố điểm; điểm chính thức vẫn chấm ở bảng bài nộp.',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    reviewingSuggestionId.value = '';
  }
}

async function rejectSuggestion(item: GradingSuggestion) {
  const draft = suggestionDraft.value[item.id];
  reviewingSuggestionId.value = item.id;
  try {
    const updated = await api.post<GradingSuggestion>(
      `/api/v1/grading-suggestions/${item.id}/reject`,
      { reason: draft?.reason.trim() || undefined },
    );
    suggestions.value = suggestions.value.map((entry) =>
      entry.id === updated.id ? updated : entry,
    );
    syncSuggestionDrafts();
    toast.add({
      title: 'Đã từ chối bản nháp. Học viên không thấy gợi ý này.',
      color: 'success',
    });
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    reviewingSuggestionId.value = '';
  }
}

function applySuggestionToGrade(item: GradingSuggestion) {
  if (!suggestionTarget.value) return;
  const draft = suggestionDraft.value[item.id];
  gradeDraft.value = {
    ...gradeDraft.value,
    [suggestionTarget.value.submissionId]: {
      score: draft?.score ?? '',
      feedback: draft?.feedback ?? item.draftFeedback,
    },
  };
  toast.add({
    title: 'Đã điền điểm và nhận xét gợi ý vào bảng chấm. Kiểm tra lại rồi bấm Chấm.',
    color: 'success',
  });
}

async function loadMySuggestions() {
  mySuggestions.value = [];
  const mySubmission = selectedAssignment.value?.mySubmission;
  if (!isStudent.value || !mySubmission) return;
  try {
    // Only approved suggestions, and only after grades are
    // published (backend masking rule).
    mySuggestions.value = await loadSuggestions(mySubmission.id);
  } catch {
    // The written feedback above stays usable if this fails.
    mySuggestions.value = [];
  }
}

// --- Rubric criteria + per-criterion grading -------------------------
const rubric = ref<AssignmentRubric | null>(null);
const rubricLoading = ref(false);
const criteriaDraft = ref<
  { id: string | null; title: string; description: string; maxScore: string }[]
>([]);
const savingRubric = ref(false);
const deletingRubric = ref(false);
const myRubricGrade = ref<SubmissionRubricGrade | null>(null);
const rubricGradeTarget = ref<{ submissionId: string; studentName: string } | null>(null);
const criterionDraft = ref<Record<string, { score: string; comment: string }>>({});
const rubricFeedback = ref('');
const gradingRubric = ref(false);

const criteriaDraftTotal = computed(() =>
  criteriaDraft.value.reduce((sum, criterion) => sum + (Number(criterion.maxScore) || 0), 0),
);
const rubricGradeDraftTotal = computed(() =>
  Object.values(criterionDraft.value).reduce(
    (sum, draft) => sum + (Number(draft.score) || 0),
    0,
  ),
);

async function loadRubric() {
  rubric.value = null;
  myRubricGrade.value = null;
  if (!selectedAssignmentId.value || isParent.value) return;
  rubricLoading.value = true;
  try {
    rubric.value = await api.get<AssignmentRubric>(
      `/api/v1/assignments/${selectedAssignmentId.value}/rubric`,
    );
    criteriaDraft.value =
      rubric.value.criteria.length > 0
        ? rubric.value.criteria.map((criterion) => ({
            id: criterion.id,
            title: criterion.title,
            description: criterion.description ?? '',
            maxScore: String(criterion.maxScore),
          }))
        : [{ id: null, title: '', description: '', maxScore: '' }];
    const mySubmission = selectedAssignment.value?.mySubmission;
    if (isStudent.value && mySubmission && rubric.value.rubricId) {
      myRubricGrade.value = await api.get<SubmissionRubricGrade>(
        `/api/v1/submissions/${mySubmission.id}/rubric-grade`,
      );
    }
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    rubricLoading.value = false;
  }
}

function addCriterion() {
  criteriaDraft.value.push({ id: null, title: '', description: '', maxScore: '' });
}
function removeCriterion(index: number) {
  criteriaDraft.value.splice(index, 1);
}

async function saveRubric() {
  if (!selectedAssignment.value) return;
  savingRubric.value = true;
  try {
    await api.put<AssignmentRubric>(
      `/api/v1/assignments/${selectedAssignment.value.id}/rubric`,
      {
        criteria: criteriaDraft.value.map((criterion) => ({
          id: criterion.id,
          title: criterion.title,
          description: criterion.description.trim() || null,
          maxScore: Number(criterion.maxScore),
        })),
      },
    );
    toast.add({ title: 'Đã lưu tiêu chí chấm.', color: 'success' });
    await loadRubric();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    savingRubric.value = false;
  }
}

async function deleteRubric() {
  if (!selectedAssignment.value) return;
  deletingRubric.value = true;
  try {
    await api.delete<AssignmentRubric>(
      `/api/v1/assignments/${selectedAssignment.value.id}/rubric`,
    );
    rubricGradeTarget.value = null;
    toast.add({ title: 'Đã xoá tiêu chí chấm.', color: 'success' });
    await loadRubric();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    deletingRubric.value = false;
  }
}

async function openRubricGrading(entry: SubmissionEntry) {
  if (!entry.submissionId || !rubric.value?.rubricId) return;
  rubricGradeTarget.value = {
    submissionId: entry.submissionId,
    studentName: entry.studentName,
  };
  try {
    const breakdown = await api.get<SubmissionRubricGrade>(
      `/api/v1/submissions/${entry.submissionId}/rubric-grade`,
    );
    criterionDraft.value = Object.fromEntries(
      breakdown.criteria.map((criterion) => [
        criterion.criterionId,
        {
          score: criterion.score === null ? '' : String(criterion.score),
          comment: criterion.comment ?? '',
        },
      ]),
    );
    rubricFeedback.value = breakdown.feedback ?? '';
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
    rubricGradeTarget.value = null;
  }
}

async function saveRubricGrade() {
  if (!rubricGradeTarget.value || !rubric.value) return;
  gradingRubric.value = true;
  try {
    const breakdown = await api.put<SubmissionRubricGrade>(
      `/api/v1/submissions/${rubricGradeTarget.value.submissionId}/rubric-grade`,
      {
        criterionScores: rubric.value.criteria.map((criterion) => ({
          criterionId: criterion.id,
          score: Number(criterionDraft.value[criterion.id]?.score),
          comment: criterionDraft.value[criterion.id]?.comment.trim() || null,
        })),
        feedback: rubricFeedback.value.trim() || null,
      },
    );
    toast.add({
      title: `Đã chấm theo tiêu chí: ${formatScore(breakdown.totalScore)} / ${formatScore(breakdown.maxScore)}.`,
      color: 'success',
    });
    await loadSheet();
    await loadAssignments();
    await loadGradebook();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    gradingRubric.value = false;
  }
}

// --- Examiner assignment (assignment writers) -------------------------
const examiners = ref<AssignmentExaminer[]>([]);
const examinerCandidates = ref<ExaminerCandidate[]>([]);
const examinersLoading = ref(false);
const candidateSearch = ref('');
const selectedCandidateId = ref('');
const assigningExaminer = ref(false);
const removingExaminerId = ref('');
const candidateOptions = computed(() =>
  examinerCandidates.value.map((candidate) => ({
    label: `${candidate.fullName} — ${candidate.email}`,
    value: candidate.userId,
  })),
);

async function loadExaminers() {
  examiners.value = [];
  examinerCandidates.value = [];
  selectedCandidateId.value = '';
  if (!selectedAssignmentId.value || !canWriteAssignments.value) return;
  examinersLoading.value = true;
  try {
    const search = candidateSearch.value.trim();
    const [assigned, candidates] = await Promise.all([
      api.getPage<AssignmentExaminer>(
        `/api/v1/assignments/${selectedAssignmentId.value}/examiners?page=1&perPage=100`,
      ),
      api.getPage<ExaminerCandidate>(
        `/api/v1/assignments/${selectedAssignmentId.value}/examiner-candidates?page=1&perPage=100${
          search ? `&search=${encodeURIComponent(search)}` : ''
        }`,
      ),
    ]);
    examiners.value = assigned.items;
    examinerCandidates.value = candidates.items;
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    examinersLoading.value = false;
  }
}

async function assignExaminer() {
  if (!selectedAssignment.value || !selectedCandidateId.value) return;
  assigningExaminer.value = true;
  try {
    const assigned = await api.post<AssignmentExaminer>(
      `/api/v1/assignments/${selectedAssignment.value.id}/examiners`,
      { examinerUserId: selectedCandidateId.value },
    );
    toast.add({
      title: `Đã phân công ${assigned.examinerName} chấm bài tập này.`,
      color: 'success',
    });
    await loadExaminers();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    assigningExaminer.value = false;
  }
}

async function removeExaminer(examiner: AssignmentExaminer) {
  if (!selectedAssignment.value) return;
  removingExaminerId.value = examiner.examinerUserId;
  try {
    await api.delete<AssignmentExaminer>(
      `/api/v1/assignments/${selectedAssignment.value.id}/examiners/${examiner.examinerUserId}`,
    );
    toast.add({
      title: `Đã gỡ phân công chấm của ${examiner.examinerName}.`,
      color: 'success',
    });
    await loadExaminers();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    removingExaminerId.value = '';
  }
}

// --- Gradebook --------------------------------------------------------
const gradebook = ref<ClassGradebook | null>(null);
const gradebookLoading = ref(false);
const gradebookPage = ref(1);
const gradebookPerPage = ref(20);
const pagedGradebookRows = computed(() => {
  const rows = gradebook.value?.rows ?? [];
  const start = (gradebookPage.value - 1) * gradebookPerPage.value;
  return rows.slice(start, start + gradebookPerPage.value);
});

async function loadGradebook() {
  gradebook.value = null;
  gradebookPage.value = 1;
  // An examiner grades assigned assignments only and never reads
  // the class gradebook (the backend refuses it too).
  if (!selectedClassId.value || isExaminer.value) return;
  gradebookLoading.value = true;
  try {
    gradebook.value = await api.get<ClassGradebook>(
      `/api/v1/classes/${selectedClassId.value}/gradebook`,
    );
  } catch (error) {
    loadError.value = errorMessage(error);
  } finally {
    gradebookLoading.value = false;
  }
}

// --- Course gradebook weight configuration ---------------------------
const gradebookConfig = ref<GradebookConfig | null>(null);
const gradebookProposals = ref<GradebookConfigProposal[]>([]);
const gradebookConfigLoading = ref(false);
const gradebookConfigError = ref<string | null>(null);
const proposingWeights = ref(false);
const reviewingProposalId = ref('');
const rejectionReason = ref('');
const weightForm = reactive({
  attendanceWeight: 10,
  homeworkWeight: 30,
  midtermWeight: 20,
  finalProjectWeight: 40,
});
const selectedCourseId = computed(
  () => classes.value.find((item) => item.id === selectedClassId.value)?.courseId ?? '',
);
const pendingProposal = computed(
  () => gradebookProposals.value.find((proposal) => proposal.status === 'pending') ?? null,
);
const weightFormTotal = computed(
  () =>
    (Number(weightForm.attendanceWeight) || 0) +
    (Number(weightForm.homeworkWeight) || 0) +
    (Number(weightForm.midtermWeight) || 0) +
    (Number(weightForm.finalProjectWeight) || 0),
);
const weightFormValid = computed(
  () =>
    weightFormTotal.value === 100 &&
    [
      weightForm.attendanceWeight,
      weightForm.homeworkWeight,
      weightForm.midtermWeight,
      weightForm.finalProjectWeight,
    ].every((weight) => Number.isInteger(Number(weight)) && Number(weight) >= 0 && Number(weight) <= 100),
);

async function loadGradebookConfig() {
  gradebookConfig.value = null;
  gradebookProposals.value = [];
  gradebookConfigError.value = null;
  rejectionReason.value = '';
  if (!selectedCourseId.value || !canConfigureGradebook.value) return;
  gradebookConfigLoading.value = true;
  try {
    const [config, proposals] = await Promise.all([
      api.get<GradebookConfig>(
        `/api/v1/courses/${selectedCourseId.value}/gradebook-config`,
      ),
      api.getPage<GradebookConfigProposal>(
        `/api/v1/courses/${selectedCourseId.value}/gradebook-config/proposals?page=1&perPage=20`,
      ),
    ]);
    gradebookConfig.value = config;
    gradebookProposals.value = proposals.items;
    Object.assign(weightForm, {
      attendanceWeight: config.attendanceWeight,
      homeworkWeight: config.homeworkWeight,
      midtermWeight: config.midtermWeight,
      finalProjectWeight: config.finalProjectWeight,
    });
  } catch (error) {
    gradebookConfigError.value = errorMessage(error);
  } finally {
    gradebookConfigLoading.value = false;
  }
}

async function proposeWeights() {
  if (!selectedCourseId.value || !weightFormValid.value) return;
  proposingWeights.value = true;
  try {
    await api.post<GradebookConfigProposal>(
      `/api/v1/courses/${selectedCourseId.value}/gradebook-config/proposals`,
      {
        attendanceWeight: Number(weightForm.attendanceWeight),
        homeworkWeight: Number(weightForm.homeworkWeight),
        midtermWeight: Number(weightForm.midtermWeight),
        finalProjectWeight: Number(weightForm.finalProjectWeight),
      },
    );
    toast.add({
      title: 'Đã gửi đề xuất trọng số, chờ quản lý duyệt.',
      color: 'success',
    });
    await loadGradebookConfig();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    proposingWeights.value = false;
  }
}

async function reviewProposal(proposal: GradebookConfigProposal, approved: boolean) {
  if (!selectedCourseId.value) return;
  if (!approved && !rejectionReason.value.trim()) {
    toast.add({ title: 'Vui lòng nhập lý do từ chối.', color: 'error' });
    return;
  }
  reviewingProposalId.value = proposal.id;
  try {
    await api.post<GradebookConfigProposal>(
      `/api/v1/courses/${selectedCourseId.value}/gradebook-config/proposals/${proposal.id}/${
        approved ? 'approve' : 'reject'
      }`,
      approved ? {} : { reason: rejectionReason.value.trim() },
    );
    toast.add({
      title: approved
        ? 'Đã duyệt và áp dụng trọng số mới cho khoá học.'
        : 'Đã từ chối đề xuất, trọng số hiện hành không đổi.',
      color: 'success',
    });
    await loadGradebookConfig();
  } catch (error) {
    toast.add({ title: errorMessage(error), color: 'error' });
  } finally {
    reviewingProposalId.value = '';
  }
}

function proposalStatusLabel(status: string): string {
  if (status === 'pending') return 'Chờ duyệt';
  if (status === 'approved') return 'Đã duyệt';
  return 'Đã từ chối';
}

watch(selectedClassId, async () => {
  assignmentPage.value = 1;
  selectedAssignmentId.value = '';
  await loadAssignments();
  await loadGradebook();
  await loadGradebookConfig();
});
watch([assignmentPage, assignmentPerPage], loadAssignments);
watch(selectedAssignmentId, async () => {
  prefillSubmission();
  rubricGradeTarget.value = null;
  closeVoicePanel();
  if (isStaff.value || isExaminer.value) await loadSheet();
  await loadRubric();
  await loadExaminers();
  await loadMyVoiceNotes();
});
onMounted(loadClasses);
</script>

<template>
  <div class="space-y-6">
    <div>
      <h1 class="text-2xl font-semibold tracking-tight">Bài tập &amp; điểm</h1>
      <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
        Giao bài theo lớp, học viên nộp bài dạng văn bản hoặc link, giáo viên chấm điểm và công
        bố điểm. Điểm chỉ hiện với học viên và phụ huynh sau khi công bố; sổ điểm tính trung
        bình theo hệ số từng bài tập. Giám khảo chỉ thấy và chấm bài tập được phân công.
      </p>
    </div>

    <UAlert
      v-if="loadError"
      color="error"
      variant="soft"
      icon="i-lucide-circle-alert"
      :title="loadError"
    >
      <template #actions>
        <UButton size="sm" variant="soft" @click="loadClasses">Thử lại</UButton>
      </template>
    </UAlert>

    <div v-if="loading" class="space-y-2" aria-busy="true">
      <USkeleton v-for="index in 3" :key="index" class="h-16" />
    </div>
    <UCard v-else-if="classes.length === 0">
      <div class="py-8 text-center">
        <UIcon name="i-lucide-notebook-pen" class="mx-auto size-8 text-neutral-400" />
        <p class="mt-2 font-medium">Chưa có lớp học nào trong phạm vi của bạn</p>
      </div>
    </UCard>

    <template v-else>
      <div class="flex flex-wrap items-end gap-3">
        <UFormField label="Lớp học" class="min-w-72 flex-1">
          <USelect v-model="selectedClassId" :items="classOptions" class="w-full" />
        </UFormField>
        <UButton v-if="canWriteAssignments" icon="i-lucide-plus" @click="openCreateForm">
          Giao bài tập mới
        </UButton>
      </div>

      <!-- Create / edit form -->
      <UCard v-if="formOpen && canWriteAssignments">
        <form class="grid gap-4 sm:grid-cols-2" @submit.prevent="saveAssignment">
          <UFormField label="Tiêu đề bài tập" class="sm:col-span-2">
            <UInput v-model="form.title" required class="w-full" placeholder="Ví dụ: Bài tập tuần 3" />
          </UFormField>
          <UFormField label="Mô tả / yêu cầu" class="sm:col-span-2">
            <UTextarea v-model="form.description" class="w-full" :rows="3" />
          </UFormField>
          <UFormField label="Thang điểm tối đa">
            <UInput v-model="form.maxScore" type="number" min="0.25" step="0.25" class="w-full" />
          </UFormField>
          <UFormField label="Hệ số điểm (trọng số sổ điểm)">
            <UInput
              v-model="form.weight"
              type="number"
              min="0.25"
              max="100"
              step="0.25"
              class="w-full"
            />
          </UFormField>
          <UFormField label="Hạn nộp">
            <UInput v-model="form.dueAt" type="datetime-local" class="w-full" />
          </UFormField>
          <UFormField label="Trạng thái">
            <USelect v-model="form.status" :items="STATUS_OPTIONS" class="w-full" />
          </UFormField>
          <UFormField label="Nộp muộn">
            <USwitch v-model="form.allowLate" label="Cho phép nộp muộn (đánh dấu nộp muộn)" />
          </UFormField>
          <div class="flex gap-2 sm:col-span-2">
            <UButton type="submit" icon="i-lucide-save" :loading="savingAssignment">
              {{ editingId ? 'Lưu bài tập' : 'Giao bài tập' }}
            </UButton>
            <UButton variant="soft" color="neutral" @click="formOpen = false">Huỷ</UButton>
          </div>
        </form>
      </UCard>

      <!-- Assignment list -->
      <section v-if="!isParent" class="space-y-3">
        <div class="flex flex-wrap items-end justify-between gap-3">
          <h2 class="text-lg font-semibold">
            {{ isExaminer ? 'Bài tập được phân công chấm' : 'Bài tập của lớp' }}
          </h2>
          <UFormField label="Số dòng">
            <USelect
              v-model="assignmentPerPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>
        <div v-if="assignmentsLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <UCard v-else-if="assignments.length === 0">
          <div class="py-8 text-center">
            <UIcon name="i-lucide-notebook-pen" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">
              {{
                isExaminer
                  ? 'Chưa có bài tập nào được phân công cho bạn chấm'
                  : 'Lớp chưa có bài tập nào'
              }}
            </p>
          </div>
        </UCard>
        <template v-else>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Bài tập</th>
                    <th class="px-4 py-3 font-medium">Hạn nộp</th>
                    <th class="px-4 py-3 font-medium">Thang điểm</th>
                    <th class="px-4 py-3 font-medium">Hệ số</th>
                    <th v-if="isStaff || isExaminer" class="px-4 py-3 font-medium">Đã nộp / đã chấm</th>
                    <th v-if="isStudent" class="px-4 py-3 font-medium">Bài của tôi</th>
                    <th class="px-4 py-3 font-medium">Điểm</th>
                    <th class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="assignment in assignments"
                    :key="assignment.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                    :class="
                      assignment.id === selectedAssignmentId
                        ? 'bg-primary-50 dark:bg-primary-950/40'
                        : ''
                    "
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ assignment.title }}</div>
                      <div class="flex flex-wrap gap-1">
                        <UBadge
                          v-if="assignment.status === 'draft'"
                          color="warning"
                          variant="soft"
                        >
                          Nháp
                        </UBadge>
                        <UBadge v-if="!assignment.allowLate" color="neutral" variant="soft">
                          Không nhận nộp muộn
                        </UBadge>
                      </div>
                    </td>
                    <td class="px-4 py-3">{{ formatDateTime(assignment.dueAt) }}</td>
                    <td class="px-4 py-3">{{ formatScore(assignment.maxScore) }}</td>
                    <td class="px-4 py-3">{{ formatScore(assignment.weight) }}</td>
                    <td v-if="isStaff || isExaminer" class="px-4 py-3">
                      {{ assignment.submissionCount }} nộp · {{ assignment.gradedCount }} chấm
                    </td>
                    <td v-if="isStudent" class="px-4 py-3">
                      <template v-if="assignment.mySubmission">
                        Đã nộp lần {{ assignment.mySubmission.version }} ·
                        {{ formatDateTime(assignment.mySubmission.submittedAt) }}
                        <UBadge
                          v-if="assignment.mySubmission.isLate"
                          color="warning"
                          variant="soft"
                          class="ml-1"
                        >
                          Nộp muộn
                        </UBadge>
                      </template>
                      <span v-else class="text-neutral-500 dark:text-neutral-400">Chưa nộp</span>
                    </td>
                    <td class="px-4 py-3">
                      <UBadge
                        :color="assignment.gradesPublished ? 'success' : 'neutral'"
                        variant="soft"
                      >
                        {{ assignment.gradesPublished ? 'Đã công bố' : 'Chưa công bố' }}
                      </UBadge>
                      <div
                        v-if="isStudent && assignment.mySubmission?.score !== null && assignment.mySubmission"
                        class="mt-1 font-medium"
                      >
                        {{ formatScore(assignment.mySubmission.score) }} /
                        {{ formatScore(assignment.maxScore) }}
                      </div>
                    </td>
                    <td class="px-4 py-3">
                      <div class="flex flex-wrap gap-1">
                        <UButton
                          size="sm"
                          variant="soft"
                          @click="selectedAssignmentId = assignment.id"
                        >
                          {{ isStudent ? 'Nộp bài' : 'Xem bài nộp' }}
                        </UButton>
                        <UButton
                          v-if="canWriteAssignments"
                          size="sm"
                          variant="ghost"
                          color="neutral"
                          icon="i-lucide-pencil"
                          aria-label="Sửa bài tập"
                          @click="openEditForm(assignment)"
                        />
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="assignmentPage"
              :total="assignmentTotal"
              :items-per-page="assignmentPerPage"
            />
          </div>
        </template>
      </section>

      <!-- Examiner assignment panel (assignment writers) -->
      <section v-if="canWriteAssignments && selectedAssignment" class="space-y-3">
        <div>
          <h2 class="text-lg font-semibold">Giám khảo chấm bài: {{ selectedAssignment.title }}</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Giám khảo được phân công chỉ thấy bài tập này, chấm điểm + nhận xét + tiêu chí như
            trợ giảng; không công bố điểm, không sửa bài tập và không xem sổ điểm cả lớp.
          </p>
        </div>
        <div v-if="examinersLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-16" />
        </div>
        <template v-else>
          <UCard v-if="examiners.length === 0">
            <div class="py-6 text-center">
              <p class="font-medium">Chưa phân công giám khảo nào cho bài tập này</p>
            </div>
          </UCard>
          <UCard v-else :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Giám khảo</th>
                    <th class="px-4 py-3 font-medium">Người phân công</th>
                    <th class="px-4 py-3 font-medium">Ngày phân công</th>
                    <th class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="examiner in examiners"
                    :key="examiner.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ examiner.examinerName }}</div>
                      <div class="text-neutral-500 dark:text-neutral-400">
                        {{ examiner.examinerEmail }}
                      </div>
                    </td>
                    <td class="px-4 py-3">{{ examiner.assignedByName ?? '—' }}</td>
                    <td class="px-4 py-3">{{ formatDateTime(examiner.assignedAt) }}</td>
                    <td class="px-4 py-3">
                      <UButton
                        size="sm"
                        variant="soft"
                        color="error"
                        icon="i-lucide-user-minus"
                        :loading="removingExaminerId === examiner.examinerUserId"
                        @click="removeExaminer(examiner)"
                      >
                        Gỡ phân công
                      </UButton>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <form class="flex flex-wrap items-end gap-3" @submit.prevent="assignExaminer">
            <UFormField label="Tìm giám khảo" class="min-w-56">
              <UInput
                v-model="candidateSearch"
                class="w-full"
                placeholder="Tên hoặc email…"
                @change="loadExaminers"
              />
            </UFormField>
            <UFormField label="Giám khảo chưa được phân công" class="min-w-72 flex-1">
              <USelect
                v-model="selectedCandidateId"
                :items="candidateOptions"
                class="w-full"
                placeholder="Chọn giám khảo…"
              />
            </UFormField>
            <UButton
              type="submit"
              icon="i-lucide-user-plus"
              :loading="assigningExaminer"
              :disabled="!selectedCandidateId"
            >
              Phân công chấm
            </UButton>
          </form>
          <p
            v-if="examinerCandidates.length === 0"
            class="text-sm text-neutral-500 dark:text-neutral-400"
          >
            Không còn tài khoản giám khảo đang hoạt động nào chưa được phân công bài tập này.
          </p>
        </template>
      </section>

      <!-- Rubric criteria -->
      <section v-if="selectedAssignment" class="space-y-3">
        <div>
          <h2 class="text-lg font-semibold">
            Tiêu chí chấm (rubric): {{ selectedAssignment.title }}
          </h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Tổng điểm tối đa các tiêu chí bằng thang điểm
            {{ formatScore(selectedAssignment.maxScore) }} của bài tập. Chấm theo tiêu chí sẽ
            cộng thành điểm tổng trong sổ điểm.
          </p>
        </div>
        <div v-if="rubricLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-16" />
        </div>
        <template v-else-if="rubric">
          <UCard v-if="rubric.criteria.length === 0 && !canWriteAssignments">
            <div class="py-6 text-center">
              <p class="font-medium">Bài tập chưa có tiêu chí chấm</p>
            </div>
          </UCard>
          <UCard
            v-else-if="rubric.criteria.length > 0 && !canWriteAssignments"
            :ui="{ body: 'p-0 sm:p-0' }"
          >
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Tiêu chí</th>
                    <th class="px-4 py-3 font-medium">Mô tả</th>
                    <th class="px-4 py-3 font-medium">Điểm tối đa</th>
                    <th v-if="isStudent && myRubricGrade" class="px-4 py-3 font-medium">
                      Điểm của tôi
                    </th>
                    <th v-if="isStudent && myRubricGrade" class="px-4 py-3 font-medium">
                      Nhận xét
                    </th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="criterion in rubric.criteria"
                    :key="criterion.id"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  >
                    <td class="px-4 py-3 font-medium">{{ criterion.title }}</td>
                    <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                      {{ criterion.description ?? '—' }}
                    </td>
                    <td class="px-4 py-3">{{ formatScore(criterion.maxScore) }}</td>
                    <td v-if="isStudent && myRubricGrade" class="px-4 py-3">
                      {{
                        formatScore(
                          myRubricGrade.criteria.find(
                            (entry) => entry.criterionId === criterion.id,
                          )?.score ?? null,
                        )
                      }}
                    </td>
                    <td
                      v-if="isStudent && myRubricGrade"
                      class="px-4 py-3 text-neutral-500 dark:text-neutral-400"
                    >
                      {{
                        myRubricGrade.criteria.find(
                          (entry) => entry.criterionId === criterion.id,
                        )?.comment ?? '—'
                      }}
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <p
            v-if="isStudent && myRubricGrade && !myRubricGrade.gradesPublished"
            class="text-sm text-neutral-500 dark:text-neutral-400"
          >
            Điểm theo tiêu chí hiện sau khi giáo viên công bố điểm.
          </p>

          <!-- Rubric editor (assignment writers) -->
          <form v-if="canWriteAssignments" class="space-y-3" @submit.prevent="saveRubric">
            <div
              v-for="(criterion, index) in criteriaDraft"
              :key="criterion.id ?? `new-${index}`"
              class="grid gap-3 sm:grid-cols-[1fr_1fr_10rem_auto]"
            >
              <UFormField :label="`Tiêu chí ${index + 1}`">
                <UInput
                  v-model="criterion.title"
                  required
                  class="w-full"
                  placeholder="Ví dụ: Nội dung"
                />
              </UFormField>
              <UFormField label="Mô tả">
                <UInput v-model="criterion.description" class="w-full" />
              </UFormField>
              <UFormField label="Điểm tối đa">
                <UInput
                  v-model="criterion.maxScore"
                  type="number"
                  min="0.25"
                  step="0.25"
                  required
                  class="w-full"
                />
              </UFormField>
              <div class="flex items-end">
                <UButton
                  variant="ghost"
                  color="error"
                  icon="i-lucide-trash-2"
                  aria-label="Bỏ tiêu chí"
                  :disabled="criteriaDraft.length <= 1"
                  @click="removeCriterion(index)"
                />
              </div>
            </div>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Tổng điểm tối đa:
              <span
                :class="
                  criteriaDraftTotal === selectedAssignment.maxScore
                    ? 'font-medium text-success-600 dark:text-success-400'
                    : 'font-medium text-error-600 dark:text-error-400'
                "
              >
                {{ formatScore(criteriaDraftTotal) }} /
                {{ formatScore(selectedAssignment.maxScore) }}
              </span>
              (phải bằng thang điểm bài tập; tiêu chí đã có điểm chấm không bỏ được)
            </p>
            <div class="flex flex-wrap gap-2">
              <UButton type="submit" icon="i-lucide-save" :loading="savingRubric">
                Lưu tiêu chí
              </UButton>
              <UButton
                variant="soft"
                color="neutral"
                icon="i-lucide-plus"
                :disabled="criteriaDraft.length >= 20"
                @click="addCriterion"
              >
                Thêm tiêu chí
              </UButton>
              <UButton
                v-if="rubric.rubricId"
                variant="soft"
                color="error"
                icon="i-lucide-trash-2"
                :loading="deletingRubric"
                @click="deleteRubric"
              >
                Xoá rubric
              </UButton>
            </div>
          </form>
        </template>
      </section>

      <!-- Student submission -->
      <section v-if="isStudent && selectedAssignment" class="space-y-3">
        <h2 class="text-lg font-semibold">Nộp bài: {{ selectedAssignment.title }}</h2>
        <p v-if="selectedAssignment.description" class="text-sm text-neutral-500 dark:text-neutral-400">
          {{ selectedAssignment.description }}
        </p>
        <UAlert
          v-if="selectedAssignment.mySubmission?.score !== null && selectedAssignment.mySubmission"
          color="success"
          variant="soft"
          icon="i-lucide-award"
          :title="`Điểm của bạn: ${formatScore(selectedAssignment.mySubmission.score)} / ${formatScore(selectedAssignment.maxScore)}${selectedAssignment.mySubmission.feedback ? ` — Nhận xét: ${selectedAssignment.mySubmission.feedback}` : ''}`"
        />

        <div v-if="myVoiceNotes.length > 0" class="space-y-2">
          <h3 class="font-medium">Ghi âm nhận xét của giáo viên</h3>
          <div
            v-for="note in myVoiceNotes"
            :key="note.id"
            class="flex flex-wrap items-center gap-3 rounded-lg border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <div class="min-w-48 flex-1 text-sm">
              <span class="font-medium">{{ note.authorName }}</span>
              <span class="text-neutral-500 dark:text-neutral-400">
                · {{ formatVoiceDuration(note.durationSeconds) }} ·
                {{ formatDateTime(note.createdAt) }}
              </span>
            </div>
            <audio
              v-if="voiceAudioUrls[note.id]"
              :src="voiceAudioUrls[note.id]"
              controls
              class="h-10"
            />
            <UButton
              v-else
              size="sm"
              variant="soft"
              icon="i-lucide-play"
              @click="playVoiceNote(note)"
            >
              Nghe nhận xét
            </UButton>
          </div>
        </div>
        <div v-if="mySuggestions.length > 0" class="space-y-2">
          <h3 class="font-medium">Nhận xét đã duyệt của giáo viên</h3>
          <div
            v-for="item in mySuggestions"
            :key="item.id"
            class="rounded-lg border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <p class="whitespace-pre-wrap text-sm">
              {{ item.reviewedFeedback ?? item.draftFeedback }}
            </p>
            <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
              {{ item.reviewedByName ?? 'Giáo viên' }} ·
              {{ formatDateTime(item.reviewedAt) }}
            </p>
          </div>
        </div>
        <form class="space-y-3" @submit.prevent="submitWork">
          <UFormField label="Nội dung bài làm">
            <UTextarea
              v-model="submissionText"
              class="w-full"
              :rows="6"
              placeholder="Nhập nội dung bài làm…"
            />
          </UFormField>
          <UFormField label="Link bài làm (nếu có)">
            <UInput
              v-model="submissionUrl"
              class="w-full"
              placeholder="https://…"
              type="url"
            />
          </UFormField>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Nộp lại sẽ thay nội dung cũ, tăng số lần nộp và xoá điểm đã chấm trước đó (giáo viên
            chấm lại bản mới).
          </p>
          <UButton type="submit" icon="i-lucide-send" :loading="submitting">
            {{ selectedAssignment.mySubmission ? 'Nộp lại' : 'Nộp bài' }}
          </UButton>
        </form>
      </section>

      <!-- Submission sheet + grading (staff / assigned examiner) -->
      <section v-if="(isStaff || isExaminer) && selectedAssignment" class="space-y-3">
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">Bài nộp: {{ selectedAssignment.title }}</h2>
            <p v-if="sheet" class="text-sm text-neutral-500 dark:text-neutral-400">
              Sĩ số {{ sheet.totalStudents }} · Đã nộp {{ sheet.submittedCount }} · Đã chấm
              {{ sheet.gradedCount }} · Nộp muộn {{ sheet.lateCount }} · Thang điểm
              {{ formatScore(sheet.maxScore) }} · Hệ số {{ formatScore(sheet.weight) }}
            </p>
          </div>
          <UButton
            v-if="canPublish"
            :icon="selectedAssignment.gradesPublished ? 'i-lucide-eye-off' : 'i-lucide-megaphone'"
            :loading="publishing"
            @click="togglePublish"
          >
            {{ selectedAssignment.gradesPublished ? 'Ẩn điểm khỏi học viên' : 'Công bố điểm' }}
          </UButton>
        </div>
        <div v-if="sheetLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 3" :key="index" class="h-16" />
        </div>
        <template v-else-if="sheet">
          <div class="flex items-end gap-3">
            <UFormField label="Số dòng">
              <USelect
                v-model="entryPerPage"
                :items="[
                  { label: '20 / trang', value: 20 },
                  { label: '50 / trang', value: 50 },
                  { label: '100 / trang', value: 100 },
                ]"
                class="w-32"
              />
            </UFormField>
          </div>
          <UCard :ui="{ body: 'p-0 sm:p-0' }">
            <div class="overflow-x-auto">
              <table class="w-full text-left text-sm">
                <thead class="border-b border-neutral-200 dark:border-neutral-800">
                  <tr>
                    <th class="px-4 py-3 font-medium">Học viên</th>
                    <th class="px-4 py-3 font-medium">Bài nộp</th>
                    <th class="px-4 py-3 font-medium">Điểm</th>
                    <th class="px-4 py-3 font-medium">Nhận xét</th>
                    <th class="px-4 py-3 font-medium">Chấm bởi</th>
                    <th v-if="canGrade" class="px-4 py-3 font-medium">Thao tác</th>
                  </tr>
                </thead>
                <tbody>
                  <tr
                    v-for="entry in pagedEntries"
                    :key="entry.studentUserId"
                    class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                  >
                    <td class="px-4 py-3">
                      <div class="font-medium">{{ entry.studentName }}</div>
                      <div class="text-neutral-500 dark:text-neutral-400">
                        {{ entry.studentEmail }}
                        <UBadge
                          v-if="entry.enrollmentStatus !== 'active'"
                          color="neutral"
                          variant="soft"
                          class="ml-1"
                        >
                          {{ entry.enrollmentStatus === 'completed' ? 'Đã hoàn thành' : 'Đã rút ghi danh' }}
                        </UBadge>
                      </div>
                    </td>
                    <td class="max-w-72 px-4 py-3">
                      <template v-if="entry.submissionId">
                        <div class="text-neutral-500 dark:text-neutral-400">
                          Lần {{ entry.version }} · {{ formatDateTime(entry.submittedAt) }}
                          <UBadge v-if="entry.isLate" color="warning" variant="soft" class="ml-1">
                            Nộp muộn
                          </UBadge>
                        </div>
                        <p v-if="entry.contentText" class="mt-1 line-clamp-3 whitespace-pre-wrap">
                          {{ entry.contentText }}
                        </p>
                        <a
                          v-if="entry.contentUrl"
                          :href="entry.contentUrl"
                          target="_blank"
                          rel="noopener noreferrer"
                          class="mt-1 block break-all text-primary-600 underline dark:text-primary-400"
                        >
                          {{ entry.contentUrl }}
                        </a>
                      </template>
                      <span v-else class="text-neutral-500 dark:text-neutral-400">Chưa nộp</span>
                    </td>
                    <td class="px-4 py-3">
                      <UInput
                        v-if="entry.submissionId && gradeDraft[entry.submissionId]"
                        v-model="gradeDraft[entry.submissionId]!.score"
                        type="number"
                        min="0"
                        :max="sheet.maxScore"
                        step="0.25"
                        class="w-24"
                        :disabled="!canGrade"
                        :placeholder="`0–${formatScore(sheet.maxScore)}`"
                      />
                    </td>
                    <td class="px-4 py-3">
                      <UInput
                        v-if="entry.submissionId && gradeDraft[entry.submissionId]"
                        v-model="gradeDraft[entry.submissionId]!.feedback"
                        class="w-52"
                        :disabled="!canGrade"
                        placeholder="Nhận xét cho học viên…"
                      />
                    </td>
                    <td class="px-4 py-3 text-neutral-500 dark:text-neutral-400">
                      {{ entry.gradedByName ?? '—' }}
                    </td>
                    <td v-if="canGrade" class="px-4 py-3">
                      <div v-if="entry.submissionId" class="flex flex-wrap gap-1">
                        <UButton
                          size="sm"
                          variant="soft"
                          :loading="gradingId === entry.submissionId"
                          @click="gradeEntry(entry.submissionId)"
                        >
                          Chấm
                        </UButton>
                        <UButton
                          v-if="rubric?.rubricId"
                          size="sm"
                          variant="soft"
                          color="neutral"
                          @click="openRubricGrading(entry)"
                        >
                          Chấm rubric
                        </UButton>
                        <UButton
                          size="sm"
                          variant="soft"
                          color="neutral"
                          icon="i-lucide-mic"
                          @click="openVoicePanel(entry)"
                        >
                          Ghi âm nhận xét
                        </UButton>
                        <UButton
                          size="sm"
                          variant="soft"
                          color="neutral"
                          icon="i-lucide-sparkles"
                          @click="openSuggestionPanel(entry)"
                        >
                          Trợ lý chấm
                        </UButton>
                      </div>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </UCard>
          <div class="flex justify-end">
            <UPagination
              v-model:page="entryPage"
              :total="sheet.entries.length"
              :items-per-page="entryPerPage"
            />
          </div>
        </template>
      </section>


      <!-- Voice-note feedback panel (staff / assigned examiner) -->
      <section
        v-if="(isStaff || isExaminer) && canGrade && voiceTarget"
        class="space-y-3"
      >
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">
              Ghi âm nhận xét: {{ voiceTarget.studentName }}
            </h2>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Ghi âm trực tiếp trên trình duyệt, từ 30 giây đến 2 phút. Học viên và phụ
              huynh nghe được sau khi công bố điểm; chỉ người ghi mới xoá được ghi âm của
              mình.
            </p>
          </div>
          <UButton variant="soft" color="neutral" @click="closeVoicePanel">Đóng</UButton>
        </div>

        <div v-if="voiceNotesLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 2" :key="index" class="h-14" />
        </div>
        <div v-else-if="voiceNotes.length > 0" class="space-y-2">
          <div
            v-for="note in voiceNotes"
            :key="note.id"
            class="flex flex-wrap items-center gap-3 rounded-lg border border-neutral-200 p-3 dark:border-neutral-800"
          >
            <div class="min-w-48 flex-1 text-sm">
              <span class="font-medium">{{ note.authorName }}</span>
              <span class="text-neutral-500 dark:text-neutral-400">
                · {{ formatVoiceDuration(note.durationSeconds) }} ·
                {{ formatDateTime(note.createdAt) }} · lưu đến
                {{ formatDateTime(note.retentionUntil) }}
              </span>
            </div>
            <audio
              v-if="voiceAudioUrls[note.id]"
              :src="voiceAudioUrls[note.id]"
              controls
              class="h-10"
            />
            <UButton
              v-else
              size="sm"
              variant="soft"
              icon="i-lucide-play"
              @click="playVoiceNote(note)"
            >
              Nghe lại
            </UButton>
            <UButton
              v-if="note.mine"
              size="sm"
              variant="soft"
              color="error"
              icon="i-lucide-trash-2"
              :loading="deletingVoiceId === note.id"
              @click="deleteVoiceNote(note)"
            >
              Xoá
            </UButton>
          </div>
        </div>
        <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
          Bài nộp này chưa có ghi âm nhận xét nào.
        </p>

        <UCard>
          <div class="flex flex-wrap items-center gap-3">
            <UButton
              v-if="!recording"
              icon="i-lucide-mic"
              @click="startRecording"
            >
              Bắt đầu ghi âm
            </UButton>
            <UButton v-else color="error" icon="i-lucide-square" @click="stopRecording">
              Dừng ghi âm ({{ formatVoiceDuration(recordingSeconds) }} / 2:00)
            </UButton>
            <span v-if="recording" class="text-sm text-neutral-500 dark:text-neutral-400">
              Đang ghi… tối thiểu 30 giây, tự dừng ở 2 phút.
            </span>
            <template v-if="recordedBlob && !recording">
              <audio :src="recordedUrl" controls class="h-10" />
              <span class="text-sm text-neutral-500 dark:text-neutral-400">
                Bản ghi {{ formatVoiceDuration(recordedSeconds) }}
                <template v-if="recordedSeconds < MIN_VOICE_SECONDS">
                  — chưa đủ 30 giây, hãy ghi lại dài hơn.
                </template>
              </span>
              <UButton
                icon="i-lucide-send"
                :disabled="recordedSeconds < MIN_VOICE_SECONDS"
                :loading="sendingVoice"
                @click="sendVoiceNote"
              >
                Gửi ghi âm nhận xét
              </UButton>
              <UButton variant="soft" color="neutral" @click="discardRecording">
                Ghi lại
              </UButton>
            </template>
          </div>
        </UCard>
      </section>


      <!-- Grading-assistant panel (staff / assigned examiner) -->
      <section
        v-if="(isStaff || isExaminer) && canGrade && suggestionTarget"
        class="space-y-3"
      >
        <div class="flex flex-wrap items-start justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">
              Trợ lý chấm: {{ suggestionTarget.studentName }}
            </h2>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Bản nháp do bộ phân tích cục bộ tạo (độ dài, cấu trúc, chú thích, từ khoá
              tiêu chí) — không gửi dữ liệu ra ngoài và chưa kiểm chứng tính đúng đắn.
              Chỉ bản đã duyệt mới tới học viên, sau khi công bố điểm; điểm chính thức
              vẫn chấm ở bảng bài nộp.
            </p>
          </div>
          <div class="flex gap-2">
            <UButton
              icon="i-lucide-sparkles"
              :loading="generatingSuggestion"
              @click="generateSuggestion"
            >
              Tạo gợi ý nháp
            </UButton>
            <UButton variant="soft" color="neutral" @click="closeSuggestionPanel">
              Đóng
            </UButton>
          </div>
        </div>

        <div v-if="suggestionsLoading" class="space-y-2" aria-busy="true">
          <USkeleton v-for="index in 2" :key="index" class="h-14" />
        </div>
        <div v-else-if="suggestions.length > 0" class="space-y-3">
          <UCard v-for="item in suggestions" :key="item.id">
            <div class="space-y-3">
              <div class="flex flex-wrap items-center gap-2 text-sm">
                <UBadge :color="suggestionStatusColor(item.status)" variant="soft">
                  {{ suggestionStatusLabel(item.status) }}
                </UBadge>
                <UBadge v-if="item.stale" color="error" variant="soft">
                  Bài đã nộp lại — bản nháp cũ
                </UBadge>
                <span class="text-neutral-500 dark:text-neutral-400">
                  Điểm gợi ý:
                  {{
                    item.suggestedScore === null
                      ? 'chưa gợi ý (bài chỉ có liên kết)'
                      : `${formatScore(item.suggestedScore)} / ${formatScore(item.maxScore)}`
                  }}
                  · bản nộp lần {{ item.submissionVersion }} ·
                  {{ item.requestedByName }} · {{ formatDateTime(item.createdAt) }}
                </span>
              </div>

              <ul v-if="item.findings.length > 0" class="space-y-1 text-sm">
                <li
                  v-for="(finding, index) in item.findings"
                  :key="`${item.id}-${index}`"
                  class="flex gap-2"
                >
                  <UBadge
                    :color="finding.severity === 'warning' ? 'warning' : 'neutral'"
                    variant="soft"
                    size="sm"
                  >
                    {{ finding.severity === 'warning' ? 'Cần xem' : 'Thông tin' }}
                  </UBadge>
                  <span>{{ finding.message }}</span>
                </li>
              </ul>

              <template v-if="item.status === 'draft' && suggestionDraft[item.id]">
                <UFormField label="Nhận xét nháp (sửa trước khi duyệt)">
                  <UTextarea
                    v-model="suggestionDraft[item.id]!.feedback"
                    class="w-full"
                    :rows="6"
                  />
                </UFormField>
                <div class="flex flex-wrap items-end gap-2">
                  <UFormField label="Điểm duyệt">
                    <UInput
                      v-model="suggestionDraft[item.id]!.score"
                      type="number"
                      min="0"
                      :max="item.maxScore"
                      step="0.25"
                      class="w-28"
                      :placeholder="`0–${formatScore(item.maxScore)}`"
                    />
                  </UFormField>
                  <UButton
                    icon="i-lucide-check"
                    :disabled="item.stale"
                    :loading="reviewingSuggestionId === item.id"
                    @click="approveSuggestion(item)"
                  >
                    Duyệt nhận xét
                  </UButton>
                  <UButton
                    variant="soft"
                    color="neutral"
                    icon="i-lucide-clipboard-copy"
                    @click="applySuggestionToGrade(item)"
                  >
                    Điền vào bảng chấm
                  </UButton>
                </div>
                <div class="flex flex-wrap items-end gap-2">
                  <UFormField label="Lý do từ chối (chỉ giáo viên thấy)">
                    <UInput
                      v-model="suggestionDraft[item.id]!.reason"
                      class="w-72"
                      placeholder="Không bắt buộc…"
                    />
                  </UFormField>
                  <UButton
                    variant="soft"
                    color="error"
                    icon="i-lucide-x"
                    :loading="reviewingSuggestionId === item.id"
                    @click="rejectSuggestion(item)"
                  >
                    Từ chối bản nháp
                  </UButton>
                </div>
              </template>
              <template v-else>
                <p
                  v-if="item.status === 'approved'"
                  class="whitespace-pre-wrap text-sm"
                >
                  {{ item.reviewedFeedback }}
                </p>
                <p class="text-sm text-neutral-500 dark:text-neutral-400">
                  {{ item.reviewedByName ?? '—' }} ·
                  {{ formatDateTime(item.reviewedAt) }}
                  <template v-if="item.reviewedScore !== null">
                    · điểm duyệt {{ formatScore(item.reviewedScore) }} /
                    {{ formatScore(item.maxScore) }}
                  </template>
                  <template v-if="item.rejectionReason">
                    · lý do từ chối: {{ item.rejectionReason }}
                  </template>
                </p>
              </template>
            </div>
          </UCard>
        </div>
        <p v-else class="text-sm text-neutral-500 dark:text-neutral-400">
          Bài nộp này chưa có gợi ý nháp nào. Bấm “Tạo gợi ý nháp” để phân tích bản nộp
          hiện tại.
        </p>
      </section>

      <!-- Rubric grading panel (staff / assigned examiner) -->
      <section
        v-if="(isStaff || isExaminer) && canGrade && rubricGradeTarget && rubric?.rubricId"
        class="space-y-3"
      >
        <h2 class="text-lg font-semibold">
          Chấm theo tiêu chí: {{ rubricGradeTarget.studentName }}
        </h2>
        <form class="space-y-3" @submit.prevent="saveRubricGrade">
          <div
            v-for="criterion in rubric.criteria"
            :key="criterion.id"
            class="grid gap-3 sm:grid-cols-[1fr_10rem_1fr]"
          >
            <div>
              <div class="font-medium">{{ criterion.title }}</div>
              <div v-if="criterion.description" class="text-sm text-neutral-500 dark:text-neutral-400">
                {{ criterion.description }}
              </div>
            </div>
            <UFormField :label="`Điểm (0–${formatScore(criterion.maxScore)})`">
              <UInput
                v-if="criterionDraft[criterion.id]"
                v-model="criterionDraft[criterion.id]!.score"
                type="number"
                min="0"
                :max="criterion.maxScore"
                step="0.25"
                required
                class="w-full"
              />
            </UFormField>
            <UFormField label="Nhận xét tiêu chí">
              <UInput
                v-if="criterionDraft[criterion.id]"
                v-model="criterionDraft[criterion.id]!.comment"
                class="w-full"
                placeholder="Nhận xét cho tiêu chí này…"
              />
            </UFormField>
          </div>
          <UFormField label="Nhận xét chung">
            <UInput v-model="rubricFeedback" class="w-full" placeholder="Nhận xét cho học viên…" />
          </UFormField>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Điểm tổng:
            <span class="font-medium">
              {{ formatScore(rubricGradeDraftTotal) }} /
              {{ formatScore(selectedAssignment?.maxScore ?? null) }}
            </span>
          </p>
          <div class="flex gap-2">
            <UButton type="submit" icon="i-lucide-save" :loading="gradingRubric">
              Lưu điểm theo tiêu chí
            </UButton>
            <UButton variant="soft" color="neutral" @click="rubricGradeTarget = null">
              Đóng
            </UButton>
          </div>
        </form>
      </section>

      <!-- Gradebook (never for an examiner) -->
      <section v-if="!isExaminer" class="space-y-3">
        <div class="flex flex-wrap items-end justify-between gap-3">
          <div>
            <h2 class="text-lg font-semibold">
              {{ isStudent ? 'Điểm của tôi' : isParent ? 'Điểm của con' : 'Sổ điểm lớp' }}
            </h2>
            <p class="text-sm text-neutral-500 dark:text-neutral-400">
              Trung bình trọng số tính theo hệ số từng bài tập
              {{ isStaff ? '' : 'đã công bố ' }}và từng bài kiểm tra (điểm cao nhất trong các
              lượt đã nộp, thang phần trăm).
            </p>
          </div>
          <UFormField label="Số dòng">
            <USelect
              v-model="gradebookPerPage"
              :items="[
                { label: '20 / trang', value: 20 },
                { label: '50 / trang', value: 50 },
                { label: '100 / trang', value: 100 },
              ]"
              class="w-32"
            />
          </UFormField>
        </div>
        <div v-if="gradebookLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-24" />
        </div>
        <UCard
          v-else-if="
            gradebook && gradebook.assignments.length === 0 && gradebook.quizzes.length === 0
          "
        >
          <div class="py-8 text-center">
            <UIcon name="i-lucide-award" class="mx-auto size-8 text-neutral-400" />
            <p class="mt-2 font-medium">Chưa có bài tập hay bài kiểm tra để hiện sổ điểm</p>
          </div>
        </UCard>
        <UCard v-else-if="gradebook" :ui="{ body: 'p-0 sm:p-0' }">
          <div class="overflow-x-auto">
            <table class="w-full text-left text-sm">
              <thead class="border-b border-neutral-200 dark:border-neutral-800">
                <tr>
                  <th class="px-4 py-3 font-medium">Học viên</th>
                  <th
                    v-for="assignment in gradebook.assignments"
                    :key="assignment.id"
                    class="px-4 py-3 font-medium"
                  >
                    {{ assignment.title }}
                    <span class="block text-xs font-normal text-neutral-500 dark:text-neutral-400">
                      Thang {{ formatScore(assignment.maxScore) }} · hệ số
                      {{ formatScore(assignment.weight) }} ·
                      {{ assignment.gradesPublished ? 'đã công bố' : 'chưa công bố' }}
                    </span>
                  </th>
                  <th
                    v-for="quiz in gradebook.quizzes"
                    :key="quiz.id"
                    class="px-4 py-3 font-medium"
                  >
                    {{ quiz.title }}
                    <span class="block text-xs font-normal text-neutral-500 dark:text-neutral-400">
                      Bài kiểm tra · hệ số {{ formatScore(quiz.weight) }} ·
                      {{ quiz.status === 'closed' ? 'đã đóng' : 'đang mở' }}
                    </span>
                  </th>
                  <th class="px-4 py-3 font-medium">Trung bình</th>
                  <th class="px-4 py-3 font-medium">TB trọng số</th>
                </tr>
              </thead>
              <tbody>
                <tr
                  v-for="row in pagedGradebookRows"
                  :key="row.studentUserId"
                  class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                >
                  <td class="px-4 py-3">
                    <div class="font-medium">{{ row.studentName }}</div>
                    <div class="text-neutral-500 dark:text-neutral-400">{{ row.studentEmail }}</div>
                  </td>
                  <td v-for="cell in row.cells" :key="cell.assignmentId" class="px-4 py-3">
                    <template v-if="cell.score !== null">
                      <span class="font-medium">{{ formatScore(cell.score) }}</span>
                    </template>
                    <span v-else class="text-neutral-500 dark:text-neutral-400">
                      {{ cell.submitted ? 'Đã nộp' : 'Chưa nộp' }}
                    </span>
                    <UBadge v-if="cell.isLate" color="warning" variant="soft" class="ml-1">
                      Muộn
                    </UBadge>
                  </td>
                  <td v-for="cell in row.quizCells" :key="cell.quizId" class="px-4 py-3">
                    <template v-if="cell.score !== null">
                      <span class="font-medium">
                        {{ formatScore(cell.score) }}/{{ formatScore(cell.maxScore) }}
                      </span>
                      <span class="block text-xs text-neutral-500 dark:text-neutral-400">
                        {{ formatScore(cell.percent) }}% · {{ cell.attemptCount }} lượt đã nộp
                      </span>
                    </template>
                    <span v-else class="text-neutral-500 dark:text-neutral-400">Chưa nộp</span>
                  </td>
                  <td class="px-4 py-3 font-medium">
                    {{
                      row.averagePercent === null
                        ? '—'
                        : `${formatScore(row.averagePercent)}%`
                    }}
                  </td>
                  <td class="px-4 py-3 font-medium">
                    {{
                      row.weightedAveragePercent === null
                        ? '—'
                        : `${formatScore(row.weightedAveragePercent)}%`
                    }}
                    <span
                      v-if="row.weightedAveragePercent !== null"
                      class="block text-xs font-normal text-neutral-500 dark:text-neutral-400"
                    >
                      tổng hệ số {{ formatScore(row.gradedWeightTotal) }}
                    </span>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </UCard>
        <div v-if="gradebook && gradebook.rows.length > 0" class="flex justify-end">
          <UPagination
            v-model:page="gradebookPage"
            :total="gradebook.rows.length"
            :items-per-page="gradebookPerPage"
          />
        </div>
      </section>

      <!-- Course gradebook weight configuration (gradebook:configure) -->
      <section v-if="canConfigureGradebook" class="space-y-3">
        <div>
          <h2 class="text-lg font-semibold">Trọng số sổ điểm theo khoá học</h2>
          <p class="text-sm text-neutral-500 dark:text-neutral-400">
            Giáo viên đề xuất trọng số chuyên cần / bài tập / giữa kỳ / đồ án cuối kỳ cho
            khoá mình dạy, quản lý đào tạo duyệt mới áp dụng; người đề xuất không tự duyệt
            đề xuất của mình. Tổng bốn trọng số phải đúng 100%.
          </p>
        </div>
        <UAlert
          v-if="gradebookConfigError"
          color="error"
          variant="soft"
          icon="i-lucide-circle-alert"
          :title="gradebookConfigError"
        />
        <div v-else-if="gradebookConfigLoading" class="space-y-2" aria-busy="true">
          <USkeleton class="h-24" />
        </div>
        <template v-else-if="gradebookConfig">
          <UCard>
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-medium">
                {{ gradebookConfig.courseCode }} — {{ gradebookConfig.courseName }}
              </span>
              <UBadge v-if="gradebookConfig.isDefault" color="warning" variant="soft">
                Mặc định (chưa cấu hình)
              </UBadge>
              <UBadge v-else color="success" variant="soft">Đã cấu hình</UBadge>
            </div>
            <p class="mt-2 text-sm">
              Hiện hành: chuyên cần {{ gradebookConfig.attendanceWeight }}% · bài tập
              {{ gradebookConfig.homeworkWeight }}% · giữa kỳ
              {{ gradebookConfig.midtermWeight }}% · đồ án/cuối kỳ
              {{ gradebookConfig.finalProjectWeight }}% · tổng
              {{ gradebookConfig.totalWeight }}%
            </p>
            <p
              v-if="gradebookConfig.updatedByName"
              class="mt-1 text-sm text-neutral-500 dark:text-neutral-400"
            >
              Cập nhật bởi {{ gradebookConfig.updatedByName }} ·
              {{ formatDateTime(gradebookConfig.updatedAt) }}
            </p>
          </UCard>

          <UCard v-if="pendingProposal">
            <div class="flex flex-wrap items-center gap-2">
              <span class="font-medium">Đề xuất đang chờ duyệt</span>
              <UBadge color="warning" variant="soft">Chờ duyệt</UBadge>
            </div>
            <p class="mt-2 text-sm">
              Chuyên cần {{ pendingProposal.attendanceWeight }}% · bài tập
              {{ pendingProposal.homeworkWeight }}% · giữa kỳ
              {{ pendingProposal.midtermWeight }}% · đồ án/cuối kỳ
              {{ pendingProposal.finalProjectWeight }}% · tổng
              {{ pendingProposal.totalWeight }}%
            </p>
            <p class="mt-1 text-sm text-neutral-500 dark:text-neutral-400">
              {{ pendingProposal.proposedByName }} đề xuất ·
              {{ formatDateTime(pendingProposal.proposedAt) }}
            </p>
            <template
              v-if="canReviewGradebookConfig && pendingProposal.proposedByUserId !== auth.user?.id"
            >
              <div class="mt-3 flex flex-wrap items-end gap-3">
                <UButton
                  icon="i-lucide-check"
                  :loading="reviewingProposalId === pendingProposal.id"
                  @click="reviewProposal(pendingProposal, true)"
                >
                  Duyệt và áp dụng
                </UButton>
                <UFormField label="Lý do từ chối (bắt buộc khi từ chối)" class="min-w-64 flex-1">
                  <UInput v-model="rejectionReason" class="w-full" />
                </UFormField>
                <UButton
                  color="error"
                  variant="soft"
                  icon="i-lucide-x"
                  :loading="reviewingProposalId === pendingProposal.id"
                  @click="reviewProposal(pendingProposal, false)"
                >
                  Từ chối
                </UButton>
              </div>
            </template>
            <p
              v-else-if="canReviewGradebookConfig"
              class="mt-2 text-sm text-neutral-500 dark:text-neutral-400"
            >
              Đây là đề xuất của bạn nên cần một quản lý khác duyệt.
            </p>
          </UCard>

          <form v-else class="space-y-3" @submit.prevent="proposeWeights">
            <div class="grid gap-3 sm:grid-cols-4">
              <UFormField label="Chuyên cần (%)">
                <UInput
                  v-model="weightForm.attendanceWeight"
                  type="number"
                  min="0"
                  max="100"
                  step="1"
                  required
                  class="w-full"
                />
              </UFormField>
              <UFormField label="Bài tập (%)">
                <UInput
                  v-model="weightForm.homeworkWeight"
                  type="number"
                  min="0"
                  max="100"
                  step="1"
                  required
                  class="w-full"
                />
              </UFormField>
              <UFormField label="Giữa kỳ (%)">
                <UInput
                  v-model="weightForm.midtermWeight"
                  type="number"
                  min="0"
                  max="100"
                  step="1"
                  required
                  class="w-full"
                />
              </UFormField>
              <UFormField label="Đồ án / cuối kỳ (%)">
                <UInput
                  v-model="weightForm.finalProjectWeight"
                  type="number"
                  min="0"
                  max="100"
                  step="1"
                  required
                  class="w-full"
                />
              </UFormField>
            </div>
            <p
              class="text-sm"
              :class="
                weightFormValid
                  ? 'text-neutral-500 dark:text-neutral-400'
                  : 'text-error-600 dark:text-error-400'
              "
            >
              Tổng trọng số: {{ weightFormTotal }}%{{ weightFormValid ? '' : ' — cần đúng 100%, mỗi trọng số là số nguyên 0–100' }}
            </p>
            <UButton
              type="submit"
              icon="i-lucide-send"
              :disabled="!weightFormValid"
              :loading="proposingWeights"
            >
              Gửi đề xuất trọng số
            </UButton>
          </form>

          <div v-if="gradebookProposals.length > 0" class="space-y-2">
            <h3 class="font-medium">Lịch sử đề xuất</h3>
            <UCard :ui="{ body: 'p-0 sm:p-0' }">
              <div class="overflow-x-auto">
                <table class="w-full text-left text-sm">
                  <thead class="border-b border-neutral-200 dark:border-neutral-800">
                    <tr>
                      <th class="px-4 py-3 font-medium">Trọng số (CC / BT / GK / CK)</th>
                      <th class="px-4 py-3 font-medium">Người đề xuất</th>
                      <th class="px-4 py-3 font-medium">Trạng thái</th>
                      <th class="px-4 py-3 font-medium">Người duyệt / lý do</th>
                    </tr>
                  </thead>
                  <tbody>
                    <tr
                      v-for="proposal in gradebookProposals"
                      :key="proposal.id"
                      class="border-b border-neutral-100 last:border-0 dark:border-neutral-900"
                    >
                      <td class="px-4 py-3">
                        {{ proposal.attendanceWeight }} / {{ proposal.homeworkWeight }} /
                        {{ proposal.midtermWeight }} / {{ proposal.finalProjectWeight }}
                      </td>
                      <td class="px-4 py-3">
                        {{ proposal.proposedByName }}
                        <span class="block text-neutral-500 dark:text-neutral-400">
                          {{ formatDateTime(proposal.proposedAt) }}
                        </span>
                      </td>
                      <td class="px-4 py-3">
                        <UBadge
                          :color="
                            proposal.status === 'approved'
                              ? 'success'
                              : proposal.status === 'rejected'
                                ? 'error'
                                : 'warning'
                          "
                          variant="soft"
                        >
                          {{ proposalStatusLabel(proposal.status) }}
                        </UBadge>
                      </td>
                      <td class="px-4 py-3">
                        <template v-if="proposal.reviewedByName">
                          {{ proposal.reviewedByName }} ·
                          {{ formatDateTime(proposal.reviewedAt) }}
                        </template>
                        <span v-else>—</span>
                        <span
                          v-if="proposal.rejectionReason"
                          class="block text-neutral-500 dark:text-neutral-400"
                        >
                          Lý do: {{ proposal.rejectionReason }}
                        </span>
                      </td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </UCard>
          </div>
        </template>
      </section>
    </template>
  </div>
</template>
