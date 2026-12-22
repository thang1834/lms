/**
 * Shared API client for the LMS backend (web, desktop and mobile).
 *
 * The backend answers every JSON request with the envelope
 * `{ data, error }`: `data` on success, `error: { code, message,
 * requestId, details? }` on failure. This client unwraps the envelope,
 * attaches the bearer access token, and retries exactly once after a
 * token refresh when the backend reports an expired access token.
 * Error codes are stable English identifiers; each app maps them to
 * localized user-facing text.
 */

export interface ApiErrorBody {
  code: string;
  message: string;
  requestId?: string;
  details?: Record<string, unknown>;
}

export class ApiClientError extends Error {
  readonly status: number;
  readonly code: string;
  readonly requestId?: string;
  readonly details?: Record<string, unknown>;

  constructor(status: number, body: ApiErrorBody) {
    super(body.message);
    this.name = 'ApiClientError';
    this.status = status;
    this.code = body.code;
    this.requestId = body.requestId;
    this.details = body.details;
  }
}

export interface UserProfile {
  id: string;
  email: string;
  fullName: string;
  centerId: string | null;
  roles: string[];
  mustChangePassword: boolean;
  twoFactorEnabled: boolean;
}

export interface TokenResponse {
  accessToken: string;
  refreshToken: string;
  tokenType: string;
  expiresIn: number;
  user: UserProfile;
}

export interface WebsiteSettings {
  centerSlug: string | null;
  siteTitle: string;
  siteTagline: string | null;
  logoUrl: string | null;
  primaryColor: string;
  contactEmail: string | null;
  contactPhone: string | null;
  hotline: string | null;
  address: string | null;
}

export interface DeviceSession {
  id: string;
  deviceType: string;
  status: string;
  current: boolean;
  createdAt: string;
  expiresAt: string;
  revokedAt: string | null;
}

export interface AdminUser {
  id: string;
  email: string;
  fullName: string;
  centerId: string | null;
  status: string;
  roles: string[];
  mustChangePassword: boolean;
  createdAt: string;
}

export interface InviteResponse {
  userId: string;
  /** Plain activation code, returned exactly once; never persist it. */
  activationCode: string;
  expiresAt: string;
}

export interface CreateStudentResponse extends AdminUser {
  /** Plain activation code, returned exactly once; never persist it. */
  activationCode: string;
  expiresAt: string;
}

export interface AuditLogEntry {
  id: number;
  centerId: string | null;
  actorUserId: string | null;
  actorEmail: string | null;
  actorFullName: string | null;
  action: string;
  entity: string;
  entityId: string | null;
  metadata: Record<string, unknown>;
  createdAt: string;
}

export interface AdminUserSession {
  id: string;
  deviceType: string;
  status: string;
  createdAt: string;
  expiresAt: string;
  revokedAt: string | null;
}

export interface ServicePlan {
  id: string;
  code: string;
  name: string;
  /** Monthly price in VND; null means "contact sales". */
  monthlyPriceVnd: number | null;
  /** Null means unlimited for that dimension. */
  maxActiveStudents: number | null;
  maxCampuses: number | null;
  storageLimitGb: number | null;
  features: Record<string, boolean>;
  trialDays: number;
  isActive: boolean;
  sortOrder: number;
  centerCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface PlatformCenter {
  id: string;
  name: string;
  slug: string;
  /** Tenant lifecycle state: `trial`, `active` or `locked`. */
  status: string;
  servicePlanId: string | null;
  servicePlanCode: string | null;
  servicePlanName: string | null;
  trialEndsAt: string | null;
  subscriptionExpiresAt: string | null;
  activeStudentCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface Campus {
  id: string;
  centerId: string;
  code: string;
  name: string;
  address: string | null;
  phone: string | null;
  status: string;
  roomCount: number;
  createdAt: string;
  updatedAt: string;
}

/** The created center (flattened) plus its first admin's invite. */
export interface CreateCenterResponse extends PlatformCenter {
  adminUserId: string;
  adminEmail: string;
  /** Plain activation code, returned exactly once; never persist it. */
  activationCode: string;
  activationExpiresAt: string;
}

export interface Room {
  id: string;
  centerId: string;
  campusId: string;
  campusCode: string;
  campusName: string;
  code: string;
  name: string;
  capacity: number;
  roomType: string;
  status: string;
  createdAt: string;
  updatedAt: string;
}

export interface Subject {
  id: string;
  centerId: string;
  code: string;
  name: string;
  description: string | null;
  status: string;
  courseCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface Course {
  id: string;
  centerId: string;
  subjectId: string;
  subjectCode: string;
  subjectName: string;
  code: string;
  name: string;
  description: string | null;
  targetAudience: string;
  minAge: number | null;
  maxAge: number | null;
  totalSessions: number;
  sessionDurationMinutes: number;
  /** Reference tuition in integer VND. */
  tuitionFeeVnd: number;
  status: string;
  createdAt: string;
  updatedAt: string;
}

export interface Class {
  id: string;
  centerId: string;
  courseId: string;
  courseCode: string;
  courseName: string;
  campusId: string;
  campusCode: string;
  campusName: string;
  code: string;
  name: string;
  teacherId: string | null;
  teacherName: string | null;
  assistantId: string | null;
  assistantName: string | null;
  capacity: number;
  startDate: string;
  endDate: string | null;
  status: string;
  sessionCount: number;
  /** Active enrollments occupying seats. */
  enrolledCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface ClassEnrollment {
  id: string;
  classId: string;
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  /** `active`, `withdrawn`, `completed` or `deferred`; only `active` occupies a seat. */
  status: string;
  enrolledAt: string;
  withdrawnAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Roster page payload with the seat summary (`enrolledCount/capacity`). */
export interface ClassStudentsResponse {
  classId: string;
  classCode: string;
  capacity: number;
  enrolledCount: number;
  availableSeats: number;
  students: ClassEnrollment[];
}

export interface BulkEnrollRowResult {
  /** 1-based row position in the request. */
  row: number;
  email: string;
  /** `created` (account created and enrolled) or `failed`. */
  status: string;
  userId?: string;
  enrollmentId?: string;
  /** Plain activation code for a created row, returned exactly once. */
  activationCode?: string;
  expiresAt?: string;
  errorCode?: string;
}

export interface BulkEnrollStudentsResponse {
  createdCount: number;
  failedCount: number;
  capacity: number;
  enrolledCount: number;
  results: BulkEnrollRowResult[];
}

export interface ClassSession {
  id: string;
  centerId: string;
  classId: string;
  classCode: string;
  className: string;
  roomId: string | null;
  roomCode: string | null;
  roomName: string | null;
  teacherId: string | null;
  teacherName: string | null;
  assistantId: string | null;
  assistantName: string | null;
  startsAt: string;
  endsAt: string;
  status: string;
  topic: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface GenerateSessionsResponse {
  createdCount: number;
  sessions: ClassSession[];
}

export interface SessionConflict {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  roomCode: string | null;
  teacherName: string | null;
  startsAt: string;
  endsAt: string;
  conflictTypes: string[];
}

/** One student row of a session attendance sheet. */
export interface AttendanceEntry {
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  /** `active`, `completed` or `withdrawn` enrollment state. */
  enrollmentStatus: string;
  /** `present`, `absent`, `excused`, `late` or `made_up`; null when unmarked. */
  status: string | null;
  /** `staff` (marked on the sheet) or `qr` (self check-in); null when unmarked. */
  checkinSource: string | null;
  teacherNote: string | null;
  coordinatorNote: string | null;
  markedByName: string | null;
  markedAt: string | null;
  updatedAt: string | null;
}

export interface AttendanceSummary {
  totalStudents: number;
  present: number;
  absent: number;
  excused: number;
  late: number;
  unmarked: number;
}

/** Full attendance sheet of one session (unpaginated marking unit). */
export interface SessionAttendance {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  startsAt: string;
  endsAt: string;
  /** `scheduled`, `completed` or `cancelled`. */
  sessionStatus: string;
  topic: string | null;
  summary: AttendanceSummary;
  entries: AttendanceEntry[];
}

export interface MarkAttendanceEntry {
  studentUserId: string;
  /** `present`, `absent`, `excused` or `late`. */
  status: string;
  /** Omit to keep the stored note; null clears it. */
  teacherNote?: string | null;
  /** Omit to keep the stored note; null clears it. */
  coordinatorNote?: string | null;
}

/** The caller's own feedback for a session. */
export interface SessionFeedback {
  id: string;
  rating: number;
  comment: string | null;
  createdAt: string;
}

/** Anonymized feedback comment for staff reads (no student identity). */
export interface FeedbackComment {
  rating: number;
  comment: string | null;
  createdAt: string;
}

/**
 * Feedback view of one session: staff receive the aggregate and
 * anonymized comments; a student only their own feedback and
 * attendance status (aggregate null, comments empty).
 */
export interface SessionFeedbackSummary {
  sessionId: string;
  feedbackCount: number | null;
  averageRating: number | null;
  myFeedback: SessionFeedback | null;
  myAttendanceStatus: string | null;
  comments: FeedbackComment[];
}

/**
 * Teacher/TA check-in or check-out request. Omit `staffUserId` to
 * record your own shift; a class coordinator naming another staff
 * member must give the reason in `note`.
 */
export interface TeacherCheckinRequest {
  sessionId: string;
  staffUserId?: string | null;
  note?: string | null;
}

/**
 * One teacher/TA timesheet row. On the session sheet an expected
 * staff member who has not checked in yet has `id`, `status` and
 * the time fields null.
 */
export interface TeacherTimesheetEntry {
  id: string | null;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  startsAt: string;
  endsAt: string;
  /** `scheduled`, `completed` or `cancelled`. */
  sessionStatus: string;
  topic: string | null;
  staffUserId: string;
  staffName: string;
  staffEmail: string;
  /** `teacher` or `assistant` for this session. */
  staffRole: string;
  /** `on_time` or `late`; null before check-in. */
  status: string | null;
  checkInAt: string | null;
  checkOutAt: string | null;
  lateMinutes: number | null;
  actualDurationMinutes: number | null;
  note: string | null;
  checkOutNote: string | null;
  recordedByName: string | null;
  checkOutRecordedByName: string | null;
}

/** Expected and recorded teacher/TA shifts of one session. */
export interface SessionTimesheet {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  startsAt: string;
  endsAt: string;
  sessionStatus: string;
  topic: string | null;
  entries: TeacherTimesheetEntry[];
}

/**
 * A freshly opened QR check-in code for one session. `token` is the
 * plain code returned exactly once for display; only its hash is
 * stored server-side, and opening a new code revokes this one.
 */
export interface AttendanceQrCode {
  sessionId: string;
  classId: string;
  token: string;
  expiresAt: string;
  /** Code lifetime in seconds from creation (300). */
  expiresInSeconds: number;
}

/** Student QR self check-in request: the code from the QR scan. */
export interface QrCheckinRequest {
  token: string;
}

/**
 * The recorded QR self check-in; `status` is `present` at or before
 * the scheduled start, `late` afterwards with `lateMinutes` counted
 * from that start.
 */
export interface QrCheckinResult {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  startsAt: string;
  endsAt: string;
  status: string;
  checkedInAt: string;
  lateMinutes: number;
}

/** Attendance counts of one student; alertCount = absent + late. */
export interface StudentAttendanceSummary {
  totalMarked: number;
  present: number;
  absent: number;
  excused: number;
  late: number;
  alertCount: number;
}

/** One student actively linked to the calling parent account. */
export interface LinkedChild {
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  /** `father`, `mother`, `guardian` or `other`. */
  relationship: string;
  summary: StudentAttendanceSummary;
}

/** One marked attendance row of a linked child (no coordinator note). */
export interface ChildAttendanceEntry {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  startsAt: string;
  endsAt: string;
  sessionStatus: string;
  topic: string | null;
  /** `present`, `absent`, `excused`, `late` or `made_up`. */
  status: string;
  checkinSource: string | null;
  teacherNote: string | null;
  markedAt: string;
  updatedAt: string;
}

/** Attendance history page of one linked child with its summary. */
export interface ChildAttendance {
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  relationship: string;
  summary: StudentAttendanceSummary;
  entries: ChildAttendanceEntry[];
}

/**
 * One computed absence/late alert. Derived on read from marked
 * attendance; no email/Zalo message is sent until a notification
 * channel exists.
 */
export interface AttendanceAlert {
  id: string;
  /** `absent` or `late`. */
  kind: string;
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  startsAt: string;
  endsAt: string;
  topic: string | null;
  teacherNote: string | null;
  markedAt: string;
}

/**
 * One shift of the coordinator today board (phase 5, issue #9).
 * `boardStatus` and `watchdogAlert` are derived on read; the red
 * flag fires when a scheduled session's teacher still has not
 * checked in `watchdogThresholdMinutes` after the scheduled start.
 */
export interface CoordinatorShift {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  courseName: string;
  campusId: string;
  campusName: string;
  /** Null for online sessions without a room. */
  roomId: string | null;
  roomCode: string | null;
  roomName: string | null;
  /** Effective teacher (session, else class); null when unassigned. */
  teacherId: string | null;
  teacherName: string | null;
  assistantId: string | null;
  assistantName: string | null;
  startsAt: string;
  endsAt: string;
  topic: string | null;
  /** Stored session status: `scheduled`, `completed` or `cancelled`. */
  sessionStatus: string;
  /** Derived: `upcoming`, `in_progress`, `ended` or `cancelled`. */
  boardStatus: string;
  teacherCheckedIn: boolean;
  teacherCheckInAt: string | null;
  /** `on_time` or `late`; null until the teacher checks in. */
  teacherCheckInStatus: string | null;
  teacherLateMinutes: number | null;
  assistantCheckedIn: boolean;
  assistantCheckInAt: string | null;
  watchdogAlert: boolean;
  /** Signed minutes from the scheduled start; negative while upcoming. */
  minutesSinceStart: number;
  presentCount: number;
  absentCount: number;
  lateCount: number;
  excusedCount: number;
}

/** Day counts before the board-status filter. */
export interface CoordinatorBoardSummary {
  total: number;
  upcoming: number;
  inProgress: number;
  ended: number;
  cancelled: number;
  watchdogAlerts: number;
}

/** The today shift board of the caller's center, shifts in start order. */
export interface CoordinatorTodayBoard {
  /** Board date `YYYY-MM-DD` in `timezone`. */
  date: string;
  timezone: string;
  watchdogThresholdMinutes: number;
  summary: CoordinatorBoardSummary;
  shifts: CoordinatorShift[];
  /** True when the day exceeded the board cap and the tail was cut. */
  truncated: boolean;
}

/** Urgent class broadcast kinds (phase 5, issue #9). */
export type BroadcastKind =
  | 'room_change'
  | 'online_link'
  | 'teacher_late'
  | 'schedule_change'
  | 'general';

/** Send-broadcast request body. */
export interface SendBroadcastRequest {
  kind: BroadcastKind;
  /** 1-160 characters after trimming. */
  title: string;
  /** 1-2000 characters after trimming. */
  message: string;
}

/**
 * One sent class broadcast as the sender side sees it; recipients
 * are snapshotted at send time and delivery is the in-app inbox
 * until the phase-9 notification channel exists.
 */
export interface ClassBroadcast {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  kind: BroadcastKind;
  title: string;
  message: string;
  senderId: string;
  senderName: string;
  recipientCount: number;
  readCount: number;
  createdAt: string;
}

/** One broadcast in the caller's own inbox. */
export interface InboxBroadcast {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  sessionStartsAt: string;
  kind: BroadcastKind;
  title: string;
  message: string;
  senderName: string;
  /** Why the caller received it. */
  recipientKind: 'student' | 'parent' | 'teacher' | 'assistant';
  /** First in-app read; null while unread. */
  readAt: string | null;
  createdAt: string;
}

/** Mark-read receipt; marking twice keeps the first read time. */
export interface BroadcastReadReceipt {
  id: string;
  readAt: string;
}

/** Who the coordinator reached during care outreach (phase 5, issue #9). */
export type CareContactedParty = 'student' | 'parent';

/** Classified churn reason reported during care outreach. */
export type CareReasonCategory =
  | 'illness'
  | 'exam_busy'
  | 'pace_too_fast'
  | 'work_shift'
  | 'other';

/** Record-care-log request body. */
export interface CreateCareLogRequest {
  studentId: string;
  contactedParty: CareContactedParty;
  reasonCategory: CareReasonCategory;
  /** 1-2000 characters after trimming. */
  note: string;
  /** 1-1000 characters after trimming. */
  agreedAction: string;
  /** Optional follow-up appointment, ISO-8601 with offset. */
  nextFollowUpAt?: string | null;
}

/** One recorded student care log (append-only history). */
export interface StudentCareLog {
  id: string;
  studentId: string;
  studentName: string;
  contactedParty: CareContactedParty;
  reasonCategory: CareReasonCategory;
  note: string;
  agreedAction: string;
  /** Follow-up appointment; null when none was agreed. */
  nextFollowUpAt: string | null;
  createdBy: string | null;
  createdByName: string | null;
  createdAt: string;
}

/** One actively enrolled class of a care-queue student. */
export interface CareQueueClass {
  classId: string;
  classCode: string;
  className: string;
}

/**
 * One student in the churn intervention queue, computed on read:
 * CRITICAL when consecutive unexcused absences reach 2 and/or
 * missing overdue assignments reach 3. No queue state is stored
 * and no Zalo/SMS follow-up reminder is sent yet.
 */
export interface CareQueueItem {
  studentId: string;
  studentName: string;
  studentEmail: string;
  classes: CareQueueClass[];
  severity: 'CRITICAL';
  reasons: Array<'consecutive_absences' | 'missing_assignments'>;
  consecutiveAbsenceCount: number;
  missingAssignmentCount: number;
  lastAbsentSessionAt: string | null;
  oldestMissingAssignmentDueAt: string | null;
  lastCareLogAt: string | null;
  lastContactedParty: CareContactedParty | null;
  lastReasonCategory: CareReasonCategory | null;
  nextFollowUpAt: string | null;
  followUpOverdue: boolean;
}

/** What a transfer request asks for (phase 5, issue #9). */
export type TransferRequestType = 'transfer' | 'deferral';

/** Review state of a transfer/deferral request. */
export type TransferRequestStatus = 'pending' | 'approved' | 'rejected';

/**
 * Propose a class transfer or course deferral. The student is
 * derived from the active source enrollment; a transfer names the
 * target class, a deferral names a window of at most 6 months.
 */
export interface CreateTransferRequest {
  requestType: TransferRequestType;
  sourceEnrollmentId: string;
  targetClassId?: string | null;
  /** 1-1000 characters after trimming. */
  reason: string;
  /** Deferral window start `YYYY-MM-DD` (deferral only). */
  deferralStartDate?: string | null;
  /** Deferral window end `YYYY-MM-DD` (deferral only). */
  deferralEndDate?: string | null;
}

/** Second-level approval decision; the reviewer differs from the proposer. */
export interface ApproveTransferRequest {
  decision: 'approve' | 'reject';
  /** Optional reviewer note, at most 1000 characters. */
  reviewNote?: string | null;
}

/**
 * One class transfer/deferral request with its proposal snapshot
 * (sessions attended/total and the reserved-credit estimate from
 * the course reference tuition, null when the course carries none)
 * and its review outcome.
 */
export interface TransferRequest {
  id: string;
  requestType: TransferRequestType;
  status: TransferRequestStatus;
  studentId: string;
  studentName: string;
  sourceEnrollmentId: string;
  sourceClassId: string;
  sourceClassCode: string;
  sourceClassName: string;
  targetClassId: string | null;
  targetClassCode: string | null;
  targetClassName: string | null;
  reason: string;
  sessionsAttended: number;
  totalSessions: number | null;
  reservedCreditVnd: number | null;
  deferralStartDate: string | null;
  deferralEndDate: string | null;
  requestedBy: string | null;
  requestedByName: string | null;
  reviewedBy: string | null;
  reviewedByName: string | null;
  reviewedAt: string | null;
  reviewNote: string | null;
  /** Enrollment created in the target class on transfer approval. */
  resultingEnrollmentId: string | null;
  createdAt: string;
  updatedAt: string;
}

/** How an absent student makes a session up (phase 5, issue #9). */
export type MakeupType = 'parallel_class' | 'tutor_1on1';

/** Lifecycle of one makeup session. */
export type MakeupStatus = 'scheduled' | 'attended' | 'absent' | 'cancelled';

/**
 * Schedule a makeup for a student marked absent/excused in the
 * original session. parallel_class names only the target session
 * (window and room are inherited); tutor_1on1 names the
 * instructor, an explicit future window and a room and/or meet URL.
 */
export interface CreateMakeupSessionRequest {
  originalSessionId: string;
  studentId: string;
  makeupType: MakeupType;
  targetSessionId?: string | null;
  instructorId?: string | null;
  /** ISO-8601 with offset (tutor_1on1 only). */
  startsAt?: string | null;
  /** ISO-8601 with offset (tutor_1on1 only). */
  endsAt?: string | null;
  roomId?: string | null;
  meetUrl?: string | null;
  /** At most 1000 characters. */
  coordinatorNotes?: string | null;
}

/** Confirm outcome; omitting outcome confirms attendance. */
export interface AttendMakeupSessionRequest {
  outcome?: 'attended' | 'absent' | null;
  /** At most 1000 characters. */
  note?: string | null;
}

export interface CancelMakeupSessionRequest {
  /** At most 1000 characters. */
  note?: string | null;
}

/**
 * One makeup session with its original absence and its parallel
 * target or one-on-one instructor resolved for display.
 * originalAttendanceStatus reads `made_up` once attended.
 */
export interface MakeupSession {
  id: string;
  makeupType: MakeupType;
  status: MakeupStatus;
  studentId: string;
  studentName: string;
  originalSessionId: string;
  originalClassId: string;
  originalClassCode: string;
  originalClassName: string;
  originalSessionStartsAt: string;
  originalSessionTopic: string | null;
  originalAttendanceStatus: string | null;
  targetClassId: string | null;
  targetClassCode: string | null;
  targetClassName: string | null;
  targetSessionId: string | null;
  targetSessionTopic: string | null;
  instructorId: string | null;
  instructorName: string | null;
  startsAt: string;
  endsAt: string;
  roomId: string | null;
  roomCode: string | null;
  roomName: string | null;
  meetUrl: string | null;
  coordinatorNotes: string | null;
  outcomeNote: string | null;
  resolvedAt: string | null;
  resolvedBy: string | null;
  resolvedByName: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One suggested parallel-class session for a needs-queue row. */
export interface MakeupParallelSuggestion {
  targetClassId: string;
  targetClassCode: string;
  targetClassName: string;
  targetSessionId: string;
  startsAt: string;
  endsAt: string;
  topic: string | null;
  sameTopic: boolean;
  roomCode: string | null;
  roomName: string | null;
  teacherName: string | null;
  enrolledCount: number;
  capacity: number;
  availableSeats: number;
}

/**
 * One absent/excused attendance still waiting for a makeup, with
 * parallel-class suggestions for the next 7 days.
 */
export interface MakeupNeed {
  attendanceId: string;
  studentId: string;
  studentName: string;
  studentEmail: string;
  classId: string;
  classCode: string;
  className: string;
  courseId: string;
  courseCode: string;
  courseName: string;
  originalSessionId: string;
  originalSessionStartsAt: string;
  originalSessionEndsAt: string;
  originalSessionTopic: string | null;
  /** `absent` or `excused`. */
  attendanceStatus: string;
  suggestions: MakeupParallelSuggestion[];
}

/** Classified operational incident kind (phase 5, issue #9). */
export type IncidentCategory =
  | 'power_outage'
  | 'network_outage'
  | 'equipment_failure'
  | 'facility_issue'
  | 'teacher_unavailable'
  | 'room_or_link_change'
  | 'other';

/** Reporter-assessed incident severity. */
export type IncidentSeverity = 'low' | 'medium' | 'high' | 'critical';

/** Incident handling lifecycle; closed is terminal. */
export type IncidentStatus = 'open' | 'in_progress' | 'resolved' | 'closed';

/** Report an incident for the session named in the path. */
export interface CreateIncidentRequest {
  category: IncidentCategory;
  /** Defaults to medium on the backend. */
  severity?: IncidentSeverity | null;
  /** 1-2000 characters. */
  description: string;
  /** Immediate action taken on the spot, at most 1000 characters. */
  immediateAction?: string | null;
  /** ISO-8601 with offset; defaults to now. */
  occurredAt?: string | null;
}

/** Coordinator handling update; resolving/closing needs a note. */
export interface UpdateIncidentRequest {
  status: IncidentStatus;
  /** At most 1000 characters. */
  resolutionNote?: string | null;
  severity?: IncidentSeverity | null;
}

/** One session incident report with its session/class resolved. */
export interface SessionIncident {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  sessionStartsAt: string;
  sessionEndsAt: string;
  sessionTopic: string | null;
  roomCode: string | null;
  roomName: string | null;
  category: IncidentCategory;
  severity: IncidentSeverity;
  status: IncidentStatus;
  description: string;
  immediateAction: string | null;
  resolutionNote: string | null;
  occurredAt: string;
  reportedBy: string | null;
  reportedByName: string | null;
  resolvedAt: string | null;
  resolvedBy: string | null;
  resolvedByName: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One labelled count of the incident summary. */
export interface IncidentCount {
  key: string;
  count: number;
}

/**
 * Incident totals for the board/technical report; every
 * category/severity/status key is present, zero counts included.
 */
export interface IncidentSummary {
  total: number;
  /** Still needing handling (open + in_progress). */
  unresolved: number;
  criticalUnresolved: number;
  byCategory: IncidentCount[];
  bySeverity: IncidentCount[];
  byStatus: IncidentCount[];
}

/** Built-in session digest template kind (phase 5, issue #9). */
export type DigestTemplateKind =
  | 'lesson_summary'
  | 'praise'
  | 'homework_reminder'
  | 'custom';

/** One built-in digest template with prefilled text to edit. */
export interface DigestTemplate {
  kind: DigestTemplateKind;
  title: string;
  lessonSummary: string;
  praiseNote: string | null;
  homeworkReminder: string | null;
}

/**
 * Draft a session digest; without studentId it addresses the whole
 * class, with studentId only that student's linked parents.
 */
export interface CreateDigestRequest {
  templateKind?: DigestTemplateKind | null;
  /** 1-160 characters. */
  title: string;
  /** 1-2000 characters. */
  lessonSummary: string;
  /** At most 1000 characters. */
  praiseNote?: string | null;
  /** At most 1000 characters. */
  homeworkReminder?: string | null;
  studentId?: string | null;
}

/** Edit a draft digest (full replacement; published is immutable). */
export type UpdateDigestRequest = CreateDigestRequest;

/** One session digest with recipient/read counts once published. */
export interface SessionDigest {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  sessionStartsAt: string;
  sessionTopic: string | null;
  studentId: string | null;
  studentName: string | null;
  templateKind: DigestTemplateKind;
  title: string;
  lessonSummary: string;
  praiseNote: string | null;
  homeworkReminder: string | null;
  status: 'draft' | 'published';
  publishedAt: string | null;
  publishedByName: string | null;
  recipientCount: number;
  readCount: number;
  createdAt: string;
  updatedAt: string;
}

/** One published digest in the calling parent's in-app inbox. */
export interface InboxDigest {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  sessionStartsAt: string;
  studentId: string;
  studentName: string;
  templateKind: DigestTemplateKind;
  title: string;
  lessonSummary: string;
  praiseNote: string | null;
  homeworkReminder: string | null;
  publishedAt: string | null;
  readAt: string | null;
}

/** Read receipt of one inbox digest. */
export interface DigestReadReceipt {
  id: string;
  readAt: string;
}

/** Attendance part of the periodic progress report. */
export interface AttendanceProgress {
  markedSessions: number;
  present: number;
  late: number;
  madeUp: number;
  absent: number;
  excused: number;
  /** Null when nothing was marked in the window. */
  attendancePercent: number | null;
}

/** Homework part of the periodic progress report. */
export interface AssignmentProgress {
  totalAssignments: number;
  submitted: number;
  missing: number;
  gradedPublished: number;
  /** Mean published score percent; null until a grade publishes. */
  averagePercent: number | null;
}

/**
 * Periodic progress report computed on read. Quiz and tuition
 * parts stay explicitly unavailable until those modules exist.
 */
export interface StudentProgressReport {
  studentId: string;
  studentName: string;
  from: string | null;
  to: string | null;
  attendance: AttendanceProgress;
  assignments: AssignmentProgress;
  quizAvailable: boolean;
  quizAveragePercent: number | null;
  tuitionReminderAvailable: boolean;
  notes: string[];
}

/** Welcome-kit item kind; only the uniform carries a size. */
export type MaterialItemType = 'uniform' | 'notebook' | 'backpack' | 'textbook_kit';

/** Prepare one material for one actively enrolled student. */
export interface CreateMaterialRequest {
  classId: string;
  studentId: string;
  itemType: MaterialItemType;
  /** S/M/L/XL, required for the uniform only. */
  size?: string | null;
  /** At most 500 characters. */
  note?: string | null;
}

/** One material issuance: pending -> issued -> returned. */
export interface MaterialIssuance {
  id: string;
  classId: string;
  classCode: string;
  className: string;
  studentId: string;
  studentName: string;
  itemType: MaterialItemType;
  size: string | null;
  status: 'pending' | 'issued' | 'returned';
  note: string | null;
  issuedAt: string | null;
  issuedByName: string | null;
  returnedAt: string | null;
  returnedByName: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One welcome-kit item state of one student. */
export interface StudentMaterialItem {
  itemType: MaterialItemType;
  status: 'not_received' | 'pending' | 'issued' | 'returned';
  size: string | null;
  issuanceId: string | null;
  issuedAt: string | null;
  returnedAt: string | null;
}

/** One roster student with every item state. */
export interface ClassMaterialStudent {
  studentId: string;
  studentName: string;
  studentEmail: string;
  items: StudentMaterialItem[];
}

/** Per-item counts over the whole class roster. */
export interface MaterialItemSummary {
  itemType: MaterialItemType;
  issued: number;
  pending: number;
  notReceived: number;
}

/** Class materials roster page payload (meta carries paging). */
export interface ClassMaterials {
  classId: string;
  classCode: string;
  className: string;
  summary: MaterialItemSummary[];
  students: ClassMaterialStudent[];
}

/** One student still missing one welcome-kit item. */
export interface NotReceivedMaterial {
  studentId: string;
  studentName: string;
  studentEmail: string;
  classId: string;
  classCode: string;
  className: string;
  itemType: MaterialItemType;
  status: 'not_received' | 'pending';
  size: string | null;
  issuanceId: string | null;
}

/** How the caller relates to a cockpit session. */
export type CockpitRelation = 'manager' | 'teacher' | 'assistant' | 'student';

/** One row of the cockpit today list. */
export interface CockpitTodaySession {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  courseName: string;
  campusName: string;
  roomCode: string | null;
  roomName: string | null;
  teacherName: string | null;
  assistantName: string | null;
  startsAt: string;
  endsAt: string;
  topic: string | null;
  /** `scheduled`, `completed` or `cancelled`. */
  sessionStatus: string;
  /** `upcoming`, `in_progress`, `ended` or `cancelled`. */
  boardStatus: string;
  callerRelation: CockpitRelation;
  teacherCheckedIn: boolean;
  hasOpenPoll: boolean;
}

/** The caller's sessions for one day, in start order. */
export interface CockpitToday {
  /** `YYYY-MM-DD` in `timezone`. */
  date: string;
  timezone: string;
  sessions: CockpitTodaySession[];
}

/** Quick attendance counts of one session (no student names). */
export interface CockpitAttendanceSummary {
  presentCount: number;
  absentCount: number;
  lateCount: number;
  excusedCount: number;
  unmarkedCount: number;
}

/** One mini-poll option; counts null while results are hidden. */
export interface MiniPollOption {
  id: string;
  label: string;
  sortOrder: number;
  voteCount: number | null;
  /** Share of all votes, 0-100 with one decimal. */
  percent: number | null;
}

/**
 * One mini poll of a class session. Staff always see results; a
 * student only after voting or once the poll closes
 * (`resultsVisible` false keeps counts null until then).
 */
export interface MiniPoll {
  id: string;
  sessionId: string;
  classId: string;
  question: string;
  /** Effective status: `open` accepts votes, `closed` is final. */
  status: 'open' | 'closed';
  /** True when the poll closed by running out of time. */
  expired: boolean;
  durationSeconds: number;
  expiresAt: string;
  secondsRemaining: number;
  closedAt: string | null;
  createdAt: string;
  createdByName: string | null;
  resultsVisible: boolean;
  totalVotes: number | null;
  myOptionId: string | null;
  options: MiniPollOption[];
}

/** The live cockpit of one session. */
export interface LiveCockpit {
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  courseName: string;
  campusName: string;
  roomId: string | null;
  roomCode: string | null;
  roomName: string | null;
  meetingUrl: string | null;
  teacherId: string | null;
  teacherName: string | null;
  assistantId: string | null;
  assistantName: string | null;
  startsAt: string;
  endsAt: string;
  topic: string | null;
  sessionStatus: string;
  boardStatus: string;
  callerRelation: CockpitRelation;
  capacity: number;
  enrolledCount: number;
  attendance: CockpitAttendanceSummary;
  teacherCheckedIn: boolean;
  teacherCheckInAt: string | null;
  /** `on_time` or `late`; null until check-in. */
  teacherCheckInStatus: string | null;
  teacherLateMinutes: number | null;
  assistantCheckedIn: boolean;
  assistantCheckInAt: string | null;
  /** Latest mini poll of the session, open or closed. */
  poll: MiniPoll | null;
}

/** Start request: omitted keeps the link, empty clears it. */
export interface StartCockpitRequest {
  meetingUrl?: string | null;
}

/** One-click start result with the recorded check-in. */
export interface StartCockpitResult {
  alreadyStarted: boolean;
  checkedInStaffUserId: string;
  /** `teacher` or `assistant`. */
  checkedInStaffRole: string;
  checkInAt: string;
  /** `on_time` or `late`. */
  checkInStatus: string;
  lateMinutes: number;
  cockpit: LiveCockpit;
}

export interface CreatePollRequest {
  question: string;
  /** 2-6 distinct labels. */
  options: string[];
  /** 10-1800 seconds; defaults to 120. */
  durationSeconds?: number | null;
}

export interface VotePollRequest {
  optionId: string;
}

/** One freehand whiteboard stroke (FR-COCKPIT-03). */
export interface WhiteboardStroke {
  /** Client-generated id, unique inside the scene. */
  id: string;
  tool: 'pen' | 'eraser';
  /** `#RRGGBB` hex color. */
  color: string;
  /** Line width in logical pixels, 1-64. */
  width: number;
  /** `[x, y]` points inside the logical canvas, replayed in order. */
  points: [number, number][];
}

/**
 * Stored whiteboard scene (`lms-whiteboard` version 1): strokes
 * on a logical canvas (1600x900 from the web client), replayed
 * in array order so eraser passes and undo are exact.
 */
export interface WhiteboardScene {
  type: 'lms-whiteboard';
  version: 1;
  width: number;
  height: number;
  /** `#RRGGBB` canvas background. */
  background: string;
  strokes: WhiteboardStroke[];
}

/**
 * The whiteboard of one session. Before the first save `id` is
 * null, `sceneVersion` is 0 and `scene` is the empty board.
 */
export interface SessionWhiteboard {
  id: string | null;
  sessionId: string;
  classId: string;
  title: string | null;
  scene: WhiteboardScene;
  /** Optimistic-concurrency counter; send back as `baseVersion`. */
  sceneVersion: number;
  /** Whether the caller may draw right now (students never). */
  canWrite: boolean;
  callerRelation: CockpitRelation;
  /** Null until the PDF export endpoint lands. */
  exportPdfUrl: string | null;
  updatedAt: string | null;
  updatedByName: string | null;
}

export interface SaveWhiteboardRequest {
  /** Omitted keeps the stored title, empty string clears it. */
  title?: string | null;
  /**
   * `sceneVersion` the drawing was based on (0 before the first
   * save); stale answers `VERSION_CONFLICT`, omitted is
   * last-write-wins.
   */
  baseVersion?: number | null;
  scene: WhiteboardScene;
}

/** Why a teacher asks for a substitute (FR-SUB-02). */
export type SubstituteReasonCategory = 'sick' | 'business_trip' | 'family' | 'other';

/** Substitute request lifecycle. */
export type SubstituteRequestStatus =
  | 'open'
  | 'claimed'
  | 'approved'
  | 'rejected'
  | 'cancelled';

/** How the caller relates to a substitute request. */
export type SubstituteCallerRelation = 'manager' | 'requester' | 'substitute' | 'peer';

/** One substitute teacher request with its session context. */
export interface SubstituteRequest {
  id: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  courseName: string;
  campusName: string;
  roomCode: string | null;
  roomName: string | null;
  sessionStartsAt: string;
  sessionEndsAt: string;
  sessionTopic: string | null;
  /** Stored session status: `scheduled`, `completed` or `cancelled`. */
  sessionStatus: string;
  requestingTeacherId: string;
  requestingTeacherName: string | null;
  substituteTeacherId: string | null;
  substituteTeacherName: string | null;
  reasonCategory: SubstituteReasonCategory;
  reasonNote: string | null;
  handoverNote: string | null;
  status: SubstituteRequestStatus;
  claimedAt: string | null;
  decidedByName: string | null;
  decidedAt: string | null;
  decisionNote: string | null;
  cancelledByName: string | null;
  cancelledAt: string | null;
  callerRelation: SubstituteCallerRelation;
  /** Claiming would overlap a session the caller teaches/assists. */
  callerHasConflict: boolean;
  /**
   * Caller's declared weekly availability (FR-SUB-01) for the
   * session window; warning only, never blocks claiming.
   */
  callerAvailability: AvailabilityStatus;
  createdAt: string;
  updatedAt: string;
}

/** Declared weekly slot kind (FR-SUB-01). */
export type AvailabilityKind = 'available' | 'unavailable';

/** Classification of a teacher for one concrete time window. */
export type AvailabilityStatus = 'available' | 'busy' | 'undeclared';

/** One recurring weekly availability slot, local HH:MM times. */
export interface AvailabilitySlot {
  id: string;
  /** ISO weekday, 1 = Monday .. 7 = Sunday. */
  weekday: number;
  startTime: string;
  endTime: string;
  kind: AvailabilityKind;
  note: string | null;
}

/** One teacher's declared week; empty slots = not declared yet. */
export interface TeacherAvailability {
  teacherId: string;
  teacherName: string | null;
  /** Timezone the slot wall-clock times resolve in. */
  timezone: string;
  slots: AvailabilitySlot[];
}

export interface AvailabilitySlotInput {
  /** ISO weekday, 1 = Monday .. 7 = Sunday. */
  weekday: number;
  /** Local start time HH:MM. */
  startTime: string;
  /** Local end time HH:MM after the start; 24:00 ends the day. */
  endTime: string;
  kind: AvailabilityKind;
  /** At most 200 characters. */
  note?: string | null;
}

/** Replace-whole-week body; an empty list clears the declaration. */
export interface ReplaceAvailabilityRequest {
  slots: AvailabilitySlotInput[];
}

/** One teacher classified for a queried window (manager view). */
export interface TeacherAvailabilitySummary {
  teacherId: string;
  teacherName: string;
  status: AvailabilityStatus;
  /** An overlapping teaching/assisting session makes them busy. */
  hasTeachingConflict: boolean;
  /** Declared slots in the whole week; 0 = not declared yet. */
  declaredSlotCount: number;
  /** Declared slots overlapping the window. */
  windowSlots: AvailabilitySlot[];
}

/** Pedagogy note category (internal notebook). */
export type PedagogyNoteCategory = 'progress' | 'habit' | 'difficulty' | 'behavior' | 'other';

/** Pedagogy note attention level. */
export type PedagogyAttentionLevel = 'normal' | 'watch' | 'urgent';

/** One student whose pedagogy notebook the caller may open. */
export interface PedagogyStudent {
  studentId: string;
  studentName: string;
  studentEmail: string;
  noteCount: number;
  attentionNoteCount: number;
  lastNoteAt: string | null;
  responsibleClassCodes: string[];
}

/** One internal pedagogy note; mine = editable by the caller. */
export interface PedagogyNote {
  id: string;
  studentId: string;
  studentName: string;
  authorId: string;
  authorName: string;
  classId: string | null;
  classCode: string | null;
  category: PedagogyNoteCategory;
  attentionLevel: PedagogyAttentionLevel;
  title: string | null;
  content: string;
  pinned: boolean;
  mine: boolean;
  createdAt: string;
  updatedAt: string;
}

/** Create/update pedagogy note body; update replaces the note. */
export interface PedagogyNoteRequest {
  classId?: string | null;
  category?: PedagogyNoteCategory;
  attentionLevel?: PedagogyAttentionLevel;
  /** At most 200 characters. */
  title?: string | null;
  /** 1-5000 characters, internal only. */
  content: string;
  pinned?: boolean;
}

/** One personal exercise template of the caller. */
export interface ExerciseTemplate {
  id: string;
  title: string;
  description: string | null;
  /** Kept in the bank; not copied to students yet. */
  starterCode: string | null;
  /** Kept in the bank; never shown to students. */
  testCases: string | null;
  category: string | null;
  maxScore: number;
  weight: number;
  allowLate: boolean;
  cloneCount: number;
  lastClonedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Create/update exercise template body; update replaces it. */
export interface ExerciseTemplateRequest {
  /** 1-200 characters, unique in the owner's bank. */
  title: string;
  description?: string | null;
  starterCode?: string | null;
  testCases?: string | null;
  category?: string | null;
  maxScore?: number;
  weight?: number;
  allowLate?: boolean;
}

/** Clone a template into a class the caller teaches. */
export interface CloneExerciseTemplateRequest {
  classId: string;
  dueAt?: string | null;
  /** Default draft. */
  status?: 'draft' | 'published';
  title?: string | null;
}

/** The assignment created by cloning a template. */
export interface ClonedAssignment {
  assignmentId: string;
  classId: string;
  classCode: string;
  className: string;
  title: string;
  status: 'draft' | 'published';
  maxScore: number;
  weight: number;
  dueAt: string | null;
  allowLate: boolean;
  sourceTemplateId: string;
  templateCloneCount: number;
}

/** One voice-note feedback recording on a submission. */
export interface VoiceFeedbackNote {
  id: string;
  submissionId: string;
  assignmentId: string;
  classId: string;
  studentId: string;
  authorId: string;
  authorName: string;
  /** True when the caller recorded this note (deletable by them). */
  mine: boolean;
  /** Sniffed container: audio/webm, audio/mp4 or audio/ogg. */
  contentType: string;
  sizeBytes: number;
  /** Client-measured recording length, 30-120 seconds. */
  durationSeconds: number;
  /** When the note stops being listed/playable (retention). */
  retentionUntil: string;
  createdAt: string;
}

/** One structured observation in a grading-assistant draft. */
export interface GradingSuggestionFinding {
  code: string;
  severity: 'info' | 'warning';
  /** Vietnamese text shown to the grader. */
  message: string;
  /** 1-based line the finding points at, when it has one. */
  line: number | null;
}

/**
 * One grading-assistant suggestion on a submission. Graders see the
 * full draft and its review; the student and a linked parent only
 * ever receive approved suggestions after grades are published,
 * with the unreviewed draft fields scrubbed.
 */
export interface GradingSuggestion {
  id: string;
  submissionId: string;
  assignmentId: string;
  classId: string;
  studentId: string;
  /** Adapter that produced the draft (`local-heuristic` today). */
  provider: string;
  status: 'draft' | 'approved' | 'rejected';
  /** Submission version the draft analysed. */
  submissionVersion: number;
  /** True when the student resubmitted since; cannot be approved. */
  stale: boolean;
  /** Suggested score on maxScore; null for a link-only submission. */
  suggestedScore: number | null;
  maxScore: number;
  draftFeedback: string;
  findings: GradingSuggestionFinding[];
  reviewedFeedback: string | null;
  reviewedScore: number | null;
  rejectionReason: string | null;
  requestedBy: string;
  requestedByName: string;
  reviewedBy: string | null;
  reviewedByName: string | null;
  reviewedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface ApproveGradingSuggestionRequest {
  /** Final feedback text, 1-2000 characters; omit keeps the draft. */
  feedback?: string;
  /** Final score on the assignment scale; omit keeps the suggestion. */
  score?: number;
}

export interface RejectGradingSuggestionRequest {
  /** Grader-only reason, at most 1000 characters. */
  reason?: string;
}

export type QuestionDifficulty = 'EASY' | 'MEDIUM' | 'HARD';
export type BankQuestionType =
  | 'SINGLE_CHOICE'
  | 'MULTIPLE_CHOICE'
  | 'TRUE_FALSE'
  | 'SHORT_ANSWER';
export type QuizKind = 'quick' | 'midterm' | 'final_module';
export type QuizStatus = 'draft' | 'published' | 'closed';
export type QuizAttemptStatus = 'in_progress' | 'submitted' | 'expired' | 'voided';
/** Integrity signals a student client reports while in progress. */
export type QuizAttemptClientEventType =
  | 'tab_hidden'
  | 'window_blur'
  | 'fullscreen_exit'
  | 'copy_attempt'
  | 'paste_attempt';
/** Client signals plus server-recorded late submissions. */
export type QuizAttemptEventType =
  | QuizAttemptClientEventType
  | 'late_submission'
  | 'late_submission_rejected';

/** One answer option; the id is stable within its question. */
export interface QuestionOption {
  id: string;
  label: string;
}

/** One question-bank entry, answer key included (staff only). */
export interface BankQuestion {
  id: string;
  subjectId: string;
  subjectName: string;
  topic: string | null;
  difficulty: QuestionDifficulty;
  questionType: BankQuestionType;
  content: string;
  options: QuestionOption[];
  /** Correct option ids; empty for SHORT_ANSWER. */
  correctOptionIds: string[];
  /** Accepted free-text answers; only for SHORT_ANSWER. */
  acceptedAnswers: string[];
  explanation: string | null;
  points: number;
  status: 'active' | 'archived';
  /** Folder the question is filed in (feature 95). */
  folderId: string | null;
  tags: BankTagSummary[];
  /** True when the caller authored the question. */
  mine: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface QuestionRequest {
  subjectId: string;
  topic?: string | null;
  difficulty: QuestionDifficulty;
  questionType: BankQuestionType;
  content: string;
  options?: QuestionOption[];
  correctOptionIds?: string[];
  acceptedAnswers?: string[];
  explanation?: string | null;
  /** Greater than 0, at most 100; default 1. */
  points?: number;
  status?: 'active' | 'archived';
}

/** One quiz definition for a class; subject derived from the course. */
export interface Quiz {
  id: string;
  classId: string;
  classCode: string;
  className: string;
  subjectId: string;
  subjectName: string;
  title: string;
  description: string | null;
  quizKind: QuizKind;
  durationMinutes: number;
  easyCount: number;
  mediumCount: number;
  hardCount: number;
  totalQuestions: number;
  maxAttempts: number;
  /** Gradebook coefficient in the weighted class gradebook; default 1. */
  gradebookWeight: number;
  showAnswersAfter: boolean;
  status: QuizStatus;
  opensAt: string | null;
  closesAt: string | null;
  attemptCount: number;
  myAttemptCount: number;
  /** Folder the quiz is filed in (feature 95). */
  folderId: string | null;
  tags: BankTagSummary[];
  createdAt: string;
  updatedAt: string;
}

export interface CreateQuizRequest {
  classId: string;
  title: string;
  description?: string | null;
  quizKind?: QuizKind;
  durationMinutes?: number;
  easyCount?: number;
  mediumCount?: number;
  hardCount?: number;
  maxAttempts?: number;
  /** Gradebook coefficient, greater than 0 and at most 100; default 1. */
  gradebookWeight?: number;
  showAnswersAfter?: boolean;
  status?: 'draft' | 'published';
  opensAt?: string | null;
  closesAt?: string | null;
}

export interface UpdateQuizRequest {
  title?: string;
  description?: string | null;
  quizKind?: QuizKind;
  durationMinutes?: number;
  easyCount?: number;
  mediumCount?: number;
  hardCount?: number;
  maxAttempts?: number;
  /** Gradebook coefficient, greater than 0 and at most 100. */
  gradebookWeight?: number;
  showAnswersAfter?: boolean;
  status?: QuizStatus;
  opensAt?: string | null;
  closesAt?: string | null;
}

/**
 * One question of a generated paper. Key fields are null in a
 * student's live paper and after submitting when the quiz
 * hides answers; staff previews/results carry them.
 */
export interface PaperQuestion {
  questionId: string;
  difficulty: QuestionDifficulty;
  questionType: BankQuestionType;
  topic: string | null;
  content: string;
  options: QuestionOption[];
  points: number;
  correctOptionIds: string[] | null;
  acceptedAnswers: string[] | null;
  explanation: string | null;
  selectedOptionIds: string[] | null;
  answerText: string | null;
  correct: boolean | null;
}

/** Staff preview paper with the answer key, not persisted. */
export interface GeneratedPaper {
  quizId: string;
  totalQuestions: number;
  easyCount: number;
  mediumCount: number;
  hardCount: number;
  maxScore: number;
  questions: PaperQuestion[];
}

/** Folder tree kinds, one per item type (feature 95). */
export type BankFolderKind = 'question' | 'quiz' | 'matrix';

/** Shareable target types (feature 95). */
export type BankTargetType = 'folder' | BankFolderKind;

/** Share access levels, weakest to strongest. */
export type BankShareAccessLevel = 'read' | 'use' | 'edit';

/** One folder of a question/quiz/matrix tree, depth 1-5. */
export interface BankFolder {
  id: string;
  kind: BankFolderKind;
  parentId: string | null;
  name: string;
  depth: number;
  itemCount: number;
  childCount: number;
  mine: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface BankFolderRequest {
  kind: BankFolderKind;
  parentId?: string | null;
  name: string;
}

/** One center-wide tag label with its live usage count. */
export interface BankTag {
  id: string;
  name: string;
  usageCount: number;
  mine: boolean;
  createdAt: string;
  updatedAt: string;
}

/** Tag summary embedded in question/quiz/matrix payloads. */
export interface BankTagSummary {
  id: string;
  name: string;
}

/** File one item into a folder and replace its tag set. */
export interface BankOrganizationRequest {
  targetType: BankFolderKind;
  targetId: string;
  folderId: string | null;
  tagIds: string[];
}

export interface BankOrganization {
  targetType: BankFolderKind;
  targetId: string;
  folderId: string | null;
  tags: BankTagSummary[];
}

/** One share grant to a colleague of the same center. */
export interface BankShare {
  id: string;
  targetType: BankTargetType;
  targetId: string;
  targetLabel: string;
  sharedWithUserId: string;
  sharedWithName: string;
  accessLevel: BankShareAccessLevel;
  mine: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface BankShareRequest {
  targetType: BankTargetType;
  targetId: string;
  sharedWithUserId: string;
  accessLevel: BankShareAccessLevel;
}

/** One colleague a share can be granted to. */
export interface BankShareCandidate {
  userId: string;
  fullName: string;
  email: string;
  roles: string[];
}

/** One exam-matrix cell: topic x difficulty x optional shape. */
export interface ExamMatrixCell {
  topic: string;
  difficulty: QuestionDifficulty;
  /** Null draws any question shape. */
  questionType: BankQuestionType | null;
  questionCount: number;
  pointsPerQuestion: number;
}

/** One reusable exam matrix template with its cells and totals. */
export interface ExamMatrixTemplate {
  id: string;
  subjectId: string;
  subjectName: string;
  courseId: string | null;
  courseName: string | null;
  name: string;
  description: string | null;
  status: 'active' | 'archived';
  cells: ExamMatrixCell[];
  /** Folder the template is filed in (feature 95). */
  folderId: string | null;
  tags: BankTagSummary[];
  totalQuestions: number;
  totalPoints: number;
  /** True when the caller authored the template. */
  mine: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface ExamMatrixCellRequest {
  topic: string;
  difficulty: QuestionDifficulty;
  questionType?: BankQuestionType | null;
  questionCount: number;
  /** Greater than 0, at most 100; default 1. */
  pointsPerQuestion?: number;
}

export interface ExamMatrixTemplateRequest {
  subjectId: string;
  courseId?: string | null;
  name: string;
  description?: string | null;
  status?: 'active' | 'archived';
  cells: ExamMatrixCellRequest[];
}

/** Per-cell breakdown of a paper generated from a matrix. */
export interface MatrixCellSummary {
  topic: string;
  difficulty: QuestionDifficulty;
  questionType: BankQuestionType | null;
  questionCount: number;
  pointsPerQuestion: number;
  subtotalPoints: number;
}

/** Paper generated from a matrix template, key included, not persisted. */
export interface MatrixGeneratedPaper {
  templateId: string;
  templateName: string;
  subjectId: string;
  totalQuestions: number;
  maxScore: number;
  cells: MatrixCellSummary[];
  questions: PaperQuestion[];
}

/** One short matrix cell in EXAM_MATRIX_BANK_INSUFFICIENT details. */
export interface MatrixShortage {
  topic: string;
  difficulty: QuestionDifficulty;
  questionType: BankQuestionType | null;
  requested: number;
  available: number;
  missing: number;
}

/** One student attempt with its paper snapshot and result. */
export interface QuizAttempt {
  id: string;
  quizId: string;
  quizTitle: string;
  classId: string;
  studentId: string;
  studentName: string;
  attemptNumber: number;
  status: QuizAttemptStatus;
  durationMinutes: number;
  startedAt: string;
  /** Effective deadline including all paused time (feature 93). */
  deadlineAt: string;
  /** True while a proctor pause holds this attempt. */
  isPaused: boolean;
  pausedAt: string | null;
  /** Completed pause time folded into the deadline, seconds. */
  pausedTotalSeconds: number;
  pauseReason: string | null;
  /** Set when a proctor voided this attempt to grant a fresh one. */
  voidedAt: string | null;
  voidReason: string | null;
  /** Set when this submitted attempt was force-submitted. */
  forceSubmitReason: string | null;
  submittedAt: string | null;
  score: number | null;
  maxScore: number;
  correctCount: number | null;
  totalQuestions: number;
  /** Submitted after the nominal deadline but inside the grace period. */
  submittedLate: boolean;
  /** Seconds past the nominal deadline; null unless submittedLate. */
  lateSeconds: number | null;
  /** Integrity events logged on this attempt. */
  integrityEventCount: number;
  /** How often the student left the exam tab (tab_hidden events). */
  tabSwitchCount: number;
  showAnswersAfter: boolean;
  questions: PaperQuestion[];
}

export interface QuizAttemptSummary {
  id: string;
  studentId: string;
  studentName: string;
  attemptNumber: number;
  status: QuizAttemptStatus;
  isPaused: boolean;
  pausedAt: string | null;
  pausedTotalSeconds: number;
  /** Effective deadline including paused time. */
  deadlineAt: string;
  startedAt: string;
  submittedAt: string | null;
  score: number | null;
  maxScore: number;
  correctCount: number | null;
  totalQuestions: number;
  /** Submitted after the nominal deadline but inside the grace period. */
  submittedLate: boolean;
  /** Integrity events logged on this attempt. */
  integrityEventCount: number;
  /** tab_hidden events on this attempt. */
  tabSwitchCount: number;
}

/** One integrity-log entry; occurredAt is the server receipt time. */
export interface QuizAttemptEvent {
  id: string;
  attemptId: string;
  eventType: QuizAttemptEventType;
  source: 'client' | 'server';
  detail: string | null;
  occurredAt: string;
}

export interface ReportAttemptEventRequest {
  eventType: QuizAttemptClientEventType;
  /** Optional context, at most 500 characters. */
  detail?: string | null;
}

export interface AttemptAnswer {
  questionId: string;
  selectedOptionIds?: string[];
  answerText?: string | null;
}

export interface SubmitAttemptRequest {
  answers: AttemptAnswer[];
}

export type CapstoneProjectStatus =
  | 'submitted'
  | 'defense_scheduled'
  | 'passed'
  | 'revision_required';

/** One capstone project with its defense state. */
export interface CapstoneProject {
  id: string;
  classId: string;
  classCode: string;
  className: string;
  courseName: string;
  studentId: string;
  studentName: string;
  studentEmail: string;
  title: string;
  description: string | null;
  githubUrl: string | null;
  demoUrl: string | null;
  slideUrl: string | null;
  videoUrl: string | null;
  status: CapstoneProjectStatus;
  /** Current defense round, starting at 1. */
  defenseRound: number;
  defenseAt: string | null;
  defenseLocation: string | null;
  defenseOnlineUrl: string | null;
  /** Council aggregate once the round finalized; null before. */
  finalScore: number | null;
  councilCount: number;
  evaluationCount: number;
  myEvaluationSubmitted: boolean;
  submittedAt: string;
  createdAt: string;
  updatedAt: string;
}

/** One council seat of the current defense round. */
export interface CapstoneCouncilMember {
  examinerUserId: string;
  examinerName: string;
  examinerEmail: string;
  roles: string[];
  assignedAt: string;
  evaluated: boolean;
}

/**
 * One member's independent rubric evaluation (0-100 per
 * criterion; finalScore weighted 30/25/25/20 by the server).
 */
export interface CapstoneEvaluation {
  id: string;
  projectId: string;
  defenseRound: number;
  examinerUserId: string;
  examinerName: string;
  scoreCompletion: number;
  scoreArchitecture: number;
  scorePresentation: number;
  scoreCreativity: number;
  finalScore: number;
  comment: string;
  createdAt: string;
}

/** Project plus current council and visible evaluations. */
export interface CapstoneProjectDetail extends CapstoneProject {
  council: CapstoneCouncilMember[];
  evaluations: CapstoneEvaluation[];
}

export interface CreateCapstoneProjectRequest {
  classId: string;
  /** Required when a manager submits on behalf of a student. */
  studentId?: string | null;
  title: string;
  description?: string | null;
  githubUrl?: string | null;
  demoUrl?: string | null;
  slideUrl?: string | null;
  videoUrl?: string | null;
}

export interface UpdateCapstoneProjectRequest {
  title: string;
  description?: string | null;
  githubUrl?: string | null;
  demoUrl?: string | null;
  slideUrl?: string | null;
  videoUrl?: string | null;
}

/** One active EXAMINER/TEACHER account offered for a seat. */
export interface CapstoneCouncilCandidate {
  userId: string;
  fullName: string;
  email: string;
  roles: string[];
}

export interface ScheduleDefenseRequest {
  defenseAt: string;
  defenseLocation?: string | null;
  defenseOnlineUrl?: string | null;
}

export interface CreateCapstoneEvaluationRequest {
  scoreCompletion: number;
  scoreArchitecture: number;
  scorePresentation: number;
  scoreCreativity: number;
  comment: string;
}

export type CertificateStatus = 'issued' | 'revoked';

/**
 * One digital certificate as seen inside the center.
 * `revokeReason` is internal: only oversight roles receive
 * it, everyone else gets null even on a revoked row.
 */
export interface Certificate {
  id: string;
  /** System-wide unique code, never reused. */
  certificateCode: string;
  /** Public verification path, `/verify/{certificateCode}`. */
  verificationPath: string;
  centerName: string;
  classId: string;
  classCode: string;
  className: string;
  courseId: string;
  courseCode: string;
  courseName: string;
  studentId: string;
  studentName: string;
  studentEmail: string;
  status: CertificateStatus;
  gradeClassification: string | null;
  issuedAt: string;
  issuedById: string;
  issuedByName: string;
  revokedAt: string | null;
  revokedById: string | null;
  revokedByName: string | null;
  revokeReason: string | null;
  createdAt: string;
  updatedAt: string;
}

/**
 * Minimal public verification result (no authentication):
 * exactly what a third party needs to confirm a
 * certificate, never the internal revocation reason.
 */
export interface PublicCertificateVerification {
  certificateCode: string;
  studentName: string;
  courseName: string;
  centerName: string;
  issuedAt: string;
  status: CertificateStatus;
}

export interface IssueCertificateRequest {
  classId: string;
  studentId: string;
  gradeClassification?: string | null;
}

export interface RevokeCertificateRequest {
  /** Required internal reason, 1-1000 characters. */
  reason: string;
}

export type DiscountType = 'PERCENT' | 'FIXED';

/** One course a discount code is restricted to. */
export interface DiscountCourse {
  id: string;
  code: string;
  name: string;
}

/**
 * One discount code as seen by center staff. `courses`
 * empty means the code applies to every course/order of
 * the center; `remainingUses` is null when unlimited and
 * never appears in a validate answer.
 */
export interface Discount {
  id: string;
  /** Upper-case code, unique among live codes of the center. */
  code: string;
  name: string;
  description: string | null;
  discountType: DiscountType;
  /** Whole percent 1-100 for PERCENT, integer VND for FIXED. */
  discountValue: number;
  /** Cap for PERCENT codes; always null for FIXED. */
  maxDiscountAmountVnd: number | null;
  minOrderAmountVnd: number;
  startsAt: string | null;
  endsAt: string | null;
  usageLimit: number | null;
  perStudentLimit: number | null;
  usedCount: number;
  remainingUses: number | null;
  isActive: boolean;
  courses: DiscountCourse[];
  createdAt: string;
  updatedAt: string;
}

/**
 * Create or fully update a discount code. On update omit
 * `code` or repeat the current one; once the code has
 * redemptions its value terms are frozen server-side.
 */
export interface DiscountRequest {
  code?: string | null;
  name: string;
  description?: string | null;
  discountType: DiscountType;
  discountValue: number;
  maxDiscountAmountVnd?: number | null;
  minOrderAmountVnd?: number | null;
  /** RFC 3339 timestamp; null means no lower bound. */
  startsAt?: string | null;
  /** RFC 3339 timestamp, exclusive; null means no expiry. */
  endsAt?: string | null;
  usageLimit?: number | null;
  perStudentLimit?: number | null;
  isActive?: boolean;
  /** Course scope; omitted or empty means every course/order. */
  courseIds?: string[];
}

/**
 * Validate or redeem one code for one order. With a
 * `courseId` the server prices the order from the course
 * tuition and ignores `orderAmountVnd`.
 */
export interface ApplyDiscountRequest {
  code: string;
  orderAmountVnd?: number | null;
  courseId?: string | null;
  studentId?: string | null;
  /** Redeem only: caller order/invoice reference, unique per center. */
  reference?: string | null;
}

/** Server-computed amounts; no internal limits are exposed. */
export interface DiscountQuote {
  code: string;
  name: string;
  discountType: DiscountType;
  discountValue: number;
  courseId: string | null;
  studentId: string | null;
  orderAmountVnd: number;
  discountAmountVnd: number;
  finalAmountVnd: number;
}

/** One spent use of a code with its amount snapshot. */
export interface DiscountRedemption {
  id: string;
  discountId: string;
  code: string;
  studentId: string;
  studentName: string;
  courseId: string | null;
  courseName: string | null;
  orderAmountVnd: number;
  discountAmountVnd: number;
  finalAmountVnd: number;
  reference: string | null;
  redeemedById: string;
  redeemedByName: string;
  redeemedAt: string;
}

export type CourseOrderStatus = 'pending' | 'paid' | 'expired' | 'cancelled';

/** Enroll into a free course; parent/staff name the student. */
export interface EnrollCourseRequest {
  studentId?: string | null;
}

/**
 * Check out a paid course. Amounts are computed by the
 * server from the listed tuition and the optional discount
 * code; the client never states a price.
 */
export interface CheckoutCourseRequest {
  studentId?: string | null;
  discountCode?: string | null;
}

/** Course access from a free enrollment or a paid order. */
export interface CourseEnrollment {
  id: string;
  courseId: string;
  courseCode: string;
  courseName: string;
  studentId: string;
  studentName: string;
  source: 'free' | 'paid';
  orderId: string | null;
  status: 'active' | 'withdrawn' | 'completed';
  enrolledAt: string;
  createdAt: string;
}

/**
 * One course order with its server-computed amount
 * snapshot. While pending, `vietqrPayload` is the dynamic
 * Napas247 payload (exact final amount, transfer content
 * carrying the order code) for the payer's bank app.
 */
export interface CourseOrder {
  id: string;
  orderCode: string;
  courseId: string;
  courseCode: string;
  courseName: string;
  studentId: string;
  studentName: string;
  status: CourseOrderStatus;
  listAmountVnd: number;
  discountCode: string | null;
  discountAmountVnd: number;
  finalAmountVnd: number;
  transferContent: string;
  bankBin: string | null;
  bankAccountNumber: string | null;
  bankAccountName: string | null;
  vietqrPayload: string | null;
  expiresAt: string;
  paidAt: string | null;
  createdAt: string;
}

export type RefundStatus = 'pending' | 'approved' | 'rejected' | 'paid';

/** Create a refund request; the server computes the amount. */
export interface CreateRefundRequest {
  /** Sessions already attended; 0 refunds 100% (ADR-0012). */
  attendedSessions: number;
  reason: string;
}

/** Approve or reject a pending refund (note required to reject). */
export interface DecideRefundRequest {
  note?: string | null;
}

/** Record the manual payout of an approved refund. */
export interface MarkRefundPaidRequest {
  payoutMethod: 'bank_transfer' | 'cash';
  payoutReference?: string | null;
}

/** Per-center refund policy: partial-study administrative fee. */
export interface RefundPolicy {
  adminFeeVnd: number;
}

/**
 * One tuition refund transaction (ADR-0012): its own record
 * with an amount snapshot and a two-person trail; the
 * requester never decides or pays out their own refund.
 */
export interface CourseRefund {
  id: string;
  refundCode: string;
  orderId: string;
  orderCode: string;
  courseId: string;
  courseCode: string;
  courseName: string;
  studentId: string;
  studentName: string;
  status: RefundStatus;
  orderFinalAmountVnd: number;
  totalSessions: number;
  attendedSessions: number;
  grossRefundVnd: number;
  adminFeeVnd: number;
  refundAmountVnd: number;
  reason: string;
  requestedById: string;
  requestedByName: string;
  decidedByName: string | null;
  decidedAt: string | null;
  decisionNote: string | null;
  payoutMethod: 'bank_transfer' | 'cash' | null;
  payoutReference: string | null;
  paidByName: string | null;
  paidAt: string | null;
  createdAt: string;
}

export type TuitionInvoiceStatus = 'unpaid' | 'partially_paid' | 'paid' | 'void';

export type InvoiceInstallmentStatus = 'unpaid' | 'partially_paid' | 'paid' | 'overdue';

export type ReceiptMethod = 'cash' | 'bank_transfer' | 'vietqr';

/**
 * Create a tuition invoice split into installments. When
 * `orderId` names a course order the server snapshots its
 * final amount, so `totalAmountVnd` may be omitted; without
 * an order the total is required.
 */
export interface CreateInvoiceRequest {
  studentId: string;
  courseId?: string | null;
  orderId?: string | null;
  title: string;
  totalAmountVnd?: number | null;
  /** Number of installments, 1-24. */
  installmentCount: number;
  /** First installment due date, YYYY-MM-DD. */
  firstDueDate: string;
  /** Days between consecutive installment due dates. */
  intervalDays: number;
}

/** Record a collection against one installment; issues a receipt. */
export interface RecordInvoicePaymentRequest {
  amountVnd: number;
  method: ReceiptMethod;
  reference?: string | null;
}

/** One scheduled installment of a tuition invoice. */
export interface InvoiceInstallment {
  id: string;
  sequence: number;
  amountVnd: number;
  paidAmountVnd: number;
  remainingAmountVnd: number;
  dueDate: string;
  status: InvoiceInstallmentStatus;
}

/**
 * One tuition invoice with its debt position. List responses
 * carry an empty `installments` array; the detail response
 * carries every installment.
 */
export interface TuitionInvoice {
  id: string;
  invoiceCode: string;
  studentId: string;
  studentName: string;
  courseId: string | null;
  courseCode: string | null;
  courseName: string | null;
  orderId: string | null;
  orderCode: string | null;
  title: string;
  totalAmountVnd: number;
  paidAmountVnd: number;
  remainingAmountVnd: number;
  status: TuitionInvoiceStatus;
  dueDate: string;
  installmentCount: number;
  overdueInstallments: number;
  createdAt: string;
  installments: InvoiceInstallment[];
}

/** One receipt issued for an installment collection. */
export interface Receipt {
  id: string;
  receiptCode: string;
  invoiceId: string;
  invoiceCode: string;
  installmentId: string;
  studentId: string;
  studentName: string;
  amountVnd: number;
  method: ReceiptMethod;
  reference: string | null;
  receivedByName: string;
  createdAt: string;
}

/** Center-wide tuition debt position (staff only). */
export interface DebtSummary {
  totalOutstandingVnd: number;
  overdueAmountVnd: number;
  overdueInvoices: number;
  unpaidInvoices: number;
  partiallyPaidInvoices: number;
  paidInvoices: number;
  collectedVnd: number;
}

export type PracticePackStatus = 'draft' | 'published' | 'archived';

/**
 * One practice-exam pack (feature 99). `subjectId` null
 * covers every subject; `attemptCredits` null means
 * unlimited attempts inside `validityDays`.
 */
export interface PracticePack {
  id: string;
  code: string;
  name: string;
  description: string | null;
  subjectId: string | null;
  subjectName: string | null;
  priceVnd: number;
  attemptCredits: number | null;
  validityDays: number;
  status: PracticePackStatus;
  createdAt: string;
  updatedAt: string;
}

/** Create or fully update a pack; code is immutable. */
export interface PracticePackRequest {
  code?: string | null;
  name: string;
  description?: string | null;
  subjectId?: string | null;
  priceVnd: number;
  attemptCredits?: number | null;
  validityDays: number;
  status?: PracticePackStatus | null;
}

/** Buy a pack; parent/staff name the student. */
export interface CheckoutPracticePackRequest {
  studentId?: string | null;
}

/**
 * One pack order with its terms snapshot. While pending,
 * `vietqrPayload` is the dynamic Napas247 payload whose
 * transfer content carries the PCK order code.
 */
export interface PracticePackOrder {
  id: string;
  orderCode: string;
  packId: string;
  packCode: string;
  packName: string;
  subjectId: string | null;
  subjectName: string | null;
  studentId: string;
  studentName: string;
  status: CourseOrderStatus;
  amountVnd: number;
  attemptCredits: number | null;
  validityDays: number;
  transferContent: string;
  bankBin: string | null;
  bankAccountNumber: string | null;
  bankAccountName: string | null;
  vietqrPayload: string | null;
  expiresAt: string;
  paidAt: string | null;
  createdAt: string;
}

export type StudentPracticePackStatus =
  | 'active'
  | 'expired'
  | 'exhausted'
  | 'revoked';

/**
 * One granted pack entitlement. `remainingCredits` null
 * means unlimited inside the validity period; expiry or
 * exhaustion blocks new attempts only, never past results.
 */
export interface StudentPracticePack {
  id: string;
  packId: string;
  packCode: string;
  packName: string;
  orderId: string;
  studentId: string;
  studentName: string;
  subjectId: string | null;
  subjectName: string | null;
  totalCredits: number | null;
  remainingCredits: number | null;
  status: StudentPracticePackStatus;
  startsAt: string;
  expiresAt: string;
  createdAt: string;
}

export type OfflinePackageStatus = 'sealed' | 'revoked';

/**
 * One paper/offline exam package (feature 100): several
 * shuffled paper exam codes (ma de) drawn from one quiz,
 * sealed for a computer room without network. The sealed
 * payload and answer key have their own endpoints.
 */
export interface OfflineExamPackage {
  id: string;
  quizId: string;
  quizTitle: string;
  classId: string;
  classCode: string;
  className: string;
  subjectId: string;
  subjectName: string;
  code: string;
  title: string;
  variantCount: number;
  variantCodes: string[];
  totalQuestions: number;
  maxScore: number;
  durationMinutes: number;
  status: OfflinePackageStatus;
  /** SHA-256 hex of the sealed payload bytes. */
  manifestHash: string;
  /** SHA-256 hex fingerprint of the per-package key. */
  keyFingerprint: string;
  expiresAt: string;
  submissionCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface OfflinePackageRequest {
  code?: string | null;
  title?: string | null;
  /** Paper exam codes to generate, 1-20 (default 4). */
  variantCount?: number | null;
  /** Package validity in hours, 1-720 (default 72). */
  validityHours?: number | null;
}

/** Creation result; the key is shown exactly once. */
export interface OfflinePackageCreated {
  package: OfflineExamPackage;
  packageKeyHex: string;
}

/** Sealed package a room preloads before going offline. */
export interface OfflinePackageDownload {
  packageId: string;
  code: string;
  title: string;
  variantCodes: string[];
  totalQuestions: number;
  durationMinutes: number;
  expiresAt: string;
  algorithm: string;
  sealedPayloadHex: string;
  manifestHash: string;
  keyFingerprint: string;
}

/** Printable student paper of one variant, key scrubbed. */
export interface PaperExamExport {
  packageId: string;
  packageCode: string;
  title: string;
  variantCode: string;
  classCode: string;
  className: string;
  subjectName: string;
  durationMinutes: number;
  totalQuestions: number;
  maxScore: number;
  questions: PaperQuestion[];
}

export interface AnswerKeyEntry {
  position: number;
  questionId: string;
  questionType: string;
  correctLabels: string[];
  correctOptionIds: string[];
  acceptedAnswers: string[];
  explanation: string | null;
  points: number;
}

/** Answer key of one variant, separate from the paper. */
export interface AnswerKeyExport {
  packageId: string;
  packageCode: string;
  title: string;
  variantCode: string;
  totalQuestions: number;
  maxScore: number;
  entries: AnswerKeyEntry[];
}

/** One synced offline submission with its graded result. */
export interface OfflineExamSubmission {
  id: string;
  packageId: string;
  variantCode: string;
  studentId: string;
  studentName: string;
  clientSubmissionId: string;
  submissionHash: string;
  score: number;
  maxScore: number;
  correctCount: number;
  totalQuestions: number;
  submittedAt: string;
  syncedAt: string;
}

export type DevicePlatform = 'windows' | 'macos' | 'linux' | 'android' | 'ios';
export type DeviceCategory = 'mobile' | 'tablet' | 'pc';
export type UserDeviceStatus = 'active' | 'revoked';

/**
 * One registered desktop/mobile install of an account
 * (feature 101). The raw client device id and its hash are
 * never exposed.
 */
export interface UserDevice {
  id: string;
  userId: string;
  userName: string;
  userEmail: string;
  platform: DevicePlatform;
  deviceType: DeviceCategory;
  name: string;
  appVersion: string;
  osVersion: string | null;
  status: UserDeviceStatus;
  firstSeenAt: string;
  lastSeenAt: string;
  revokedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Register/heartbeat body; deviceId is stable per install. */
export interface RegisterDeviceRequest {
  deviceId: string;
  platform: DevicePlatform;
  deviceType: DeviceCategory;
  name: string;
  appVersion: string;
  osVersion?: string | null;
}

/** Minimum-version policy of one platform (null = not enforced). */
export interface AppVersionPolicy {
  platform: DevicePlatform;
  minimumVersion: string | null;
  latestVersion: string | null;
  forceUpdate: boolean;
  updateUrl: string | null;
  message: string | null;
  updatedAt: string | null;
}

export interface AppVersionPolicyRequest {
  minimumVersion?: string | null;
  latestVersion?: string | null;
  forceUpdate?: boolean | null;
  updateUrl?: string | null;
  message?: string | null;
}

/** How one client version stands against the policy. */
export interface VersionEvaluation {
  platform: DevicePlatform;
  appVersion: string;
  minimumVersion: string | null;
  latestVersion: string | null;
  updateRequired: boolean;
  updateAvailable: boolean;
  forceUpdate: boolean;
  updateUrl: string | null;
  message: string | null;
}

/** Registration result: device plus version evaluation. */
export interface DeviceRegistration {
  device: UserDevice;
  version: VersionEvaluation;
}

export type CaptchaProvider = 'local' | 'external';
export type CaptchaPurpose = 'register' | 'login';

/**
 * Center CAPTCHA/exam OTP anti-abuse policy (feature 102).
 * Every switch defaults off; nothing is enforced until a
 * SUPER_ADMIN opts in.
 */
export interface AntiAbusePolicy {
  captchaEnabled: boolean;
  captchaProvider: CaptchaProvider;
  captchaOnRegister: boolean;
  /** Recent sign-in failures triggering the challenge. */
  captchaLoginFailureThreshold: number;
  /** OTP step before midterm/final_module exams. */
  examOtpEnabled: boolean;
  updatedAt: string | null;
}

export interface AntiAbusePolicyRequest {
  captchaEnabled: boolean;
  captchaProvider: CaptchaProvider;
  captchaOnRegister: boolean;
  captchaLoginFailureThreshold?: number | null;
  examOtpEnabled: boolean;
}

/**
 * Whether the next register/sign-in attempt needs a CAPTCHA.
 * `required: false` means proceed without one (policy off,
 * risk below threshold, or fail-open when the external
 * provider is unavailable — then `providerFallback` is true
 * and a local challenge is issued instead of blocking).
 */
export interface CaptchaChallenge {
  required: boolean;
  provider: CaptchaProvider;
  providerFallback: boolean;
  challengeId: string | null;
  /** Local arithmetic prompt, e.g. `7 + 5 = ?`. */
  prompt: string | null;
  expiresInSeconds: number;
}

/** Result of requesting an exam-entry OTP (code never included). */
export interface ExamOtpIssued {
  required: boolean;
  channel: string;
  expiresInSeconds: number;
  resendAfterSeconds: number;
}

/** Result of proving an exam-entry OTP. */
export interface ExamOtpVerified {
  required: boolean;
  verified: boolean;
  validForSeconds: number;
}

/** Advisory recommendation for one analyzed question (feature 103). */
export type ItemRecommendation =
  | 'keep'
  | 'revise'
  | 'retire_candidate'
  | 'insufficient_data';

/** How often one option was picked in item analysis. */
export interface ItemOptionStat {
  optionId: string;
  label: string;
  isCorrect: boolean;
  selectedCount: number;
  /** Share of presentations selecting it (0..1). */
  selectionRate: number;
}

/**
 * Post-exam statistics of one bank question (feature 103):
 * actual difficulty, discrimination, per-option rates,
 * quality flags and an advisory recommendation. The bank
 * is never changed automatically.
 */
export interface ItemQuestionStat {
  questionId: string;
  subjectId: string;
  subjectName: string;
  content: string;
  topic: string | null;
  declaredDifficulty: 'EASY' | 'MEDIUM' | 'HARD';
  questionType: string;
  bankStatus: string | null;
  quizCount: number;
  classCount: number;
  presentedCount: number;
  answeredCount: number;
  unansweredCount: number;
  unansweredRate: number;
  correctCount: number;
  /** Actual difficulty p: correct share (0..1). */
  difficultyIndex: number | null;
  /** Upper/lower-27% discrimination D (-1..1). */
  discriminationIndex: number | null;
  pointBiserial: number | null;
  options: ItemOptionStat[];
  qualityFlags: string[];
  recommendation: ItemRecommendation;
}

/** Score distribution of submitted attempts, in percent. */
export interface ScoreSummary {
  attemptCount: number;
  studentCount: number;
  meanScorePercent: number | null;
  medianScorePercent: number | null;
  stdDevScorePercent: number | null;
  minScorePercent: number | null;
  maxScorePercent: number | null;
}

/** Item analysis of one quiz (exam), questions worst first. */
export interface QuizItemAnalysis {
  quizId: string;
  title: string;
  quizKind: string;
  status: string;
  classId: string;
  classCode: string;
  className: string;
  subjectId: string;
  subjectName: string;
  summary: ScoreSummary;
  questions: ItemQuestionStat[];
  attemptsAnalyzed: number;
  truncated: boolean;
}

/** One quiz row inside the per-class item analysis. */
export interface QuizAnalysisSummary {
  quizId: string;
  title: string;
  quizKind: string;
  status: string;
  summary: ScoreSummary;
  questionCount: number;
  flaggedQuestionCount: number;
}

/** Item analysis of one class. */
export interface ClassItemAnalysis {
  classId: string;
  classCode: string;
  className: string;
  summary: ScoreSummary;
  quizzes: QuizAnalysisSummary[];
  worstQuestions: ItemQuestionStat[];
  attemptsAnalyzed: number;
  truncated: boolean;
}

export interface CountByKey {
  key: string;
  count: number;
}

/** Declared-difficulty band versus actual performance. */
export interface DeclaredDifficultyStat {
  declaredDifficulty: string;
  questionCount: number;
  presentedCount: number;
  meanDifficultyIndex: number | null;
}

/** Center item-analysis overview (feature 103). */
export interface ItemAnalysisOverview {
  summary: ScoreSummary;
  quizCount: number;
  classCount: number;
  questionCount: number;
  flaggedQuestionCount: number;
  recommendationCounts: CountByKey[];
  flagCounts: CountByKey[];
  difficultyBands: DeclaredDifficultyStat[];
  worstQuestions: ItemQuestionStat[];
  attemptsAnalyzed: number;
  truncated: boolean;
}

/** Integrity events of one type on one attempt (feature 93). */
export interface ProctoringEventCount {
  eventType: string;
  count: number;
}

/**
 * One row of the real-time proctoring board (feature 93):
 * who is sitting which quiz, effective time left (frozen
 * while paused) and integrity alerts. No paper/answer key.
 */
export interface ProctoredAttempt {
  id: string;
  quizId: string;
  quizTitle: string;
  quizKind: QuizKind;
  classId: string;
  classCode: string;
  className: string;
  studentId: string;
  studentName: string;
  attemptNumber: number;
  status: QuizAttemptStatus;
  isPaused: boolean;
  pausedAt: string | null;
  pausedTotalSeconds: number;
  pauseReason: string | null;
  startedAt: string;
  /** Effective deadline including all paused time. */
  deadlineAt: string;
  /** Seconds to the effective deadline; negative when past. */
  remainingSeconds: number;
  submittedAt: string | null;
  score: number | null;
  maxScore: number;
  correctCount: number | null;
  totalQuestions: number;
  submittedLate: boolean;
  lateSeconds: number | null;
  voidedAt: string | null;
  voidReason: string | null;
  forceSubmitReason: string | null;
  integrityEventCount: number;
  tabSwitchCount: number;
  lastIntegrityEventType: string | null;
  lastIntegrityEventAt: string | null;
  integrityEventsByType: ProctoringEventCount[];
  /** Advisory only; never changes a score. */
  alertLevel: 'none' | 'watch' | 'alert';
}

/** One quiz row of the proctoring summary. */
export interface ProctoringGroupSummary {
  quizId: string;
  quizTitle: string;
  quizKind: QuizKind;
  classId: string;
  classCode: string;
  className: string;
  liveAttemptCount: number;
  pausedAttemptCount: number;
  alertAttemptCount: number;
  integrityEventCount: number;
  lastIntegrityEventAt: string | null;
}

/** Live proctoring totals plus per-quiz groups (feature 93). */
export interface ProctoringSummary {
  liveAttemptCount: number;
  runningAttemptCount: number;
  pausedAttemptCount: number;
  alertAttemptCount: number;
  integrityEventCount: number;
  /** Integrity events on live attempts in the last 15 minutes. */
  recentIntegrityEventCount: number;
  quizCount: number;
  classCount: number;
  submittedLast24hCount: number;
  groups: ProctoringGroupSummary[];
}

/**
 * Proctor action body: reason required for reassign and
 * force-submit, optional for pause/resume, max 500 chars.
 */
export interface ProctoringActionRequest {
  reason?: string | null;
}

/** Reassign result: voided attempt plus the fresh grant. */
export interface ProctoringReassignment {
  attempt: ProctoredAttempt;
  freshAttemptGranted: boolean;
  remainingAttempts: number;
  maxAttempts: number;
}

/** Exam-client platform; `web` is the browser seam (feature 92). */
export type ExamClientPlatform =
  | 'windows'
  | 'macos'
  | 'linux'
  | 'android'
  | 'ios'
  | 'web';

/** `tauri` is the future desktop client, `web` the browser seam. */
export type ExamClientKind = 'tauri' | 'web';

export type ExamClientSessionStatus = 'active' | 'ended' | 'expired';

export type ExamClientEndReason = 'submitted' | 'abandoned' | 'expired';

/** Client-reported integrity event types (feature 92). */
export type ExamClientEventType =
  | 'app_switch'
  | 'screenshot_attempt'
  | 'clipboard_copy'
  | 'clipboard_paste'
  | 'shortcut_attempt'
  | 'focus_loss'
  | 'fullscreen_exit'
  | 'tab_hidden'
  | 'window_blur';

/**
 * Preflight snapshot of one exam-client session. Booleans
 * are client-reported (null = not run); `versionOk` and
 * `minimumVersion` are evaluated by the server against the
 * feature-101 policy. Advisory only.
 */
export interface ExamClientPreflight {
  networkOk: boolean | null;
  networkLatencyMs: number | null;
  audioOk: boolean | null;
  fontOk: boolean | null;
  displayOk: boolean | null;
  versionOk: boolean;
  minimumVersion: string | null;
  status: 'passed' | 'warning' | 'failed';
}

/**
 * One secure exam-client session (feature 92). Lock-down
 * flags are client claims; `status` is the effective state
 * (an active session past its lifetime reads `expired`).
 */
export interface ExamClientSession {
  id: string;
  studentId: string;
  studentName: string;
  quizId: string;
  quizTitle: string;
  quizKind: QuizKind;
  classId: string;
  classCode: string;
  className: string;
  attemptId: string | null;
  platform: ExamClientPlatform;
  clientKind: ExamClientKind;
  appVersion: string;
  deviceName: string | null;
  osVersion: string | null;
  status: ExamClientSessionStatus;
  endReason: ExamClientEndReason | null;
  preflight: ExamClientPreflight;
  fullscreenActive: boolean;
  kioskActive: boolean;
  startedAt: string;
  lastHeartbeatAt: string;
  heartbeatCount: number;
  isStale: boolean;
  expiresAt: string;
  endedAt: string | null;
  eventCount: number;
  criticalEventCount: number;
  lastEventType: string | null;
  lastEventAt: string | null;
}

/** One integrity event with its server-derived severity. */
export interface ExamClientEvent {
  id: string;
  sessionId: string;
  attemptId: string | null;
  eventType: ExamClientEventType;
  severity: 'info' | 'warning' | 'critical';
  detail: string | null;
  occurredAt: string;
}

/** Preflight checks the client ran; absent = not run. */
export interface ExamClientPreflightReport {
  networkOk?: boolean | null;
  networkLatencyMs?: number | null;
  audioOk?: boolean | null;
  fontOk?: boolean | null;
  displayOk?: boolean | null;
}

/**
 * Start one exam-client session, bound to the caller's own
 * in-progress `attemptId` or a published enrolled `quizId`.
 */
export interface StartExamClientSessionRequest {
  quizId?: string | null;
  attemptId?: string | null;
  platform: ExamClientPlatform;
  clientKind: ExamClientKind;
  appVersion: string;
  deviceName?: string | null;
  osVersion?: string | null;
  preflight?: ExamClientPreflightReport | null;
  fullscreenActive?: boolean | null;
  kioskActive?: boolean | null;
}

export type ContractType =
  | 'TRAINING_COMMITMENT'
  | 'TUITION_INSTALLMENT'
  | 'JOB_PLACEMENT_GUARANTEE';

export type ContractStatus = 'draft' | 'issued' | 'signed' | 'voided';

/**
 * One contract template. `bodyContent` may carry
 * {{studentName}}, {{courseName}}, {{className}},
 * {{centerName}} and {{contractCode}} placeholders,
 * rendered once when a contract is issued.
 */
export interface ContractTemplate {
  id: string;
  code: string;
  name: string;
  contractType: ContractType;
  title: string;
  bodyContent: string;
  isActive: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface ContractTemplateRequest {
  /** Required on create; omit or repeat on update. */
  code?: string | null;
  name: string;
  contractType: ContractType;
  title: string;
  bodyContent: string;
  isActive?: boolean | null;
}

/**
 * One training contract. `contentSnapshot` and
 * `contentSha256` are null while draft and frozen from
 * issue time on; the signer IP/user agent stay server-side.
 */
export interface Contract {
  id: string;
  contractCode: string;
  templateId: string;
  templateCode: string;
  templateName: string;
  studentId: string;
  studentName: string;
  courseId: string | null;
  courseCode: string | null;
  courseName: string | null;
  classId: string | null;
  classCode: string | null;
  className: string | null;
  contractType: ContractType;
  title: string;
  status: ContractStatus;
  contentSnapshot: string | null;
  contentSha256: string | null;
  issuedAt: string | null;
  signedAt: string | null;
  signedById: string | null;
  signerRole: 'STUDENT' | 'PARENT' | null;
  signerName: string | null;
  signatureMethod: string | null;
  voidedAt: string | null;
  voidReason: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateContractRequest {
  templateId: string;
  studentId: string;
  courseId?: string | null;
  classId?: string | null;
}

export interface SignContractRequest {
  acceptedTerms: boolean;
  signerName: string;
}

export interface VoidContractRequest {
  reason: string;
}

/**
 * Printable contract document: self-contained HTML to
 * print or save as PDF, with the stored SHA-256 digest
 * and whether recomputing it still matches.
 */
export interface PrintableContract {
  contractId: string;
  contractCode: string;
  title: string;
  status: ContractStatus;
  contentSha256: string | null;
  hashVerified: boolean;
  htmlContent: string;
}

export type PayrollStatus = 'draft' | 'approved' | 'paid';

/**
 * One salary grade. Money is integer VND;
 * overtimeMultiplierBp/kpiBonusRateBp are basis points
 * (10000 = 1.0x / 100%).
 */
export interface SalaryGrade {
  id: string;
  code: string;
  name: string;
  baseHourlyRateVnd: number;
  overtimeMultiplierBp: number;
  kpiBonusRateBp: number;
  latePenaltyPerMinuteVnd: number;
  isActive: boolean;
  assignedStaffCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface SalaryGradeRequest {
  /** Required on create; omit or repeat on update. */
  code?: string | null;
  name: string;
  baseHourlyRateVnd: number;
  overtimeMultiplierBp?: number | null;
  kpiBonusRateBp?: number | null;
  latePenaltyPerMinuteVnd?: number | null;
  isActive?: boolean | null;
}

/** One teacher/TA and their assigned grade (null fields
 * while unassigned). */
export interface SalaryGradeAssignment {
  staffUserId: string;
  staffName: string;
  staffRoles: string[];
  salaryGradeId: string | null;
  gradeCode: string | null;
  gradeName: string | null;
  baseHourlyRateVnd: number | null;
  updatedAt: string | null;
}

export interface AssignSalaryGradeRequest {
  salaryGradeId: string;
}

/** Staff/sessions a generation left out, with the reason. */
export interface SkippedStaff {
  staffUserId: string;
  staffName: string;
  reason: 'missing_salary_grade' | 'incomplete_check_out' | string;
  sessionCount: number;
}

/** One monthly payroll run; totals are integer VND. */
export interface PayrollRun {
  id: string;
  periodYear: number;
  periodMonth: number;
  status: PayrollStatus;
  generatedById: string;
  generatedByName: string;
  generatedAt: string;
  approvedById: string | null;
  approvedByName: string | null;
  approvedAt: string | null;
  paidById: string | null;
  paidByName: string | null;
  paidAt: string | null;
  teacherCount: number;
  sessionCount: number;
  totalBaseVnd: number;
  totalKpiBonusVnd: number;
  totalLatePenaltyVnd: number;
  totalAllowanceVnd: number;
  totalNetVnd: number;
  skippedStaff: SkippedStaff[];
  createdAt: string;
  updatedAt: string;
}

/** One paid session behind a payslip line. */
export interface PayrollSessionLine {
  id: string;
  teacherAttendanceId: string;
  sessionId: string;
  classId: string;
  classCode: string;
  className: string;
  staffRole: 'teacher' | 'assistant' | string;
  isSubstitute: boolean;
  sessionStartsAt: string;
  sessionEndsAt: string;
  checkInAt: string;
  checkOutAt: string;
  actualMinutes: number;
  isOvertime: boolean;
  lateMinutes: number;
  amountVnd: number;
  latePenaltyVnd: number;
}

/**
 * One payslip line with grade terms snapshotted at
 * generation. netAmountVnd = baseAmountVnd + kpiBonusVnd
 * - latePenaltyVnd + allowanceVnd. `sessions` is filled
 * on the run detail, empty on list reads.
 */
export interface PayrollLine {
  id: string;
  runId: string;
  periodYear: number;
  periodMonth: number;
  runStatus: PayrollStatus;
  staffUserId: string;
  staffName: string;
  salaryGradeId: string | null;
  gradeCode: string;
  gradeName: string;
  baseHourlyRateVnd: number;
  overtimeMultiplierBp: number;
  kpiBonusRateBp: number;
  latePenaltyPerMinuteVnd: number;
  sessionCount: number;
  totalMinutes: number;
  overtimeMinutes: number;
  lateMinutes: number;
  /** Hundredths of a star (450 = 4.50); null if unrated. */
  feedbackAverageX100: number | null;
  feedbackCount: number;
  baseAmountVnd: number;
  kpiBonusVnd: number;
  latePenaltyVnd: number;
  allowanceVnd: number;
  allowanceNote: string | null;
  netAmountVnd: number;
  sessions: PayrollSessionLine[];
}

export interface PayrollRunDetail {
  run: PayrollRun;
  lines: PayrollLine[];
}

export interface GeneratePayrollRequest {
  periodYear: number;
  periodMonth: number;
}

export interface AdjustAllowanceRequest {
  allowanceVnd: number;
  allowanceNote?: string | null;
}

/** Printable payslip HTML (print / save as PDF). */
export interface PrintablePayslip {
  runId: string;
  periodYear: number;
  periodMonth: number;
  status: PayrollStatus;
  staffUserId: string;
  staffName: string;
  netAmountVnd: number;
  htmlContent: string;
}

export interface CreateSubstituteRequest {
  reasonCategory: SubstituteReasonCategory;
  /** At most 500 characters. */
  reasonNote?: string | null;
  /** Handover note for the substitute, at most 2000 characters. */
  handoverNote?: string | null;
}

export interface DecideSubstituteRequest {
  /** At most 500 characters, shown to both teachers. */
  decisionNote?: string | null;
}

/** The caller's own submission; score/feedback null until published. */
export interface MySubmission {
  id: string;
  contentText: string | null;
  contentUrl: string | null;
  /** 1 for the first submission, incremented on every resubmit. */
  version: number;
  isLate: boolean;
  submittedAt: string;
  score: number | null;
  feedback: string | null;
  gradedAt: string | null;
}

/** One class assignment; counts are staff-only, mySubmission student-only. */
export interface Assignment {
  id: string;
  classId: string;
  classCode: string;
  className: string;
  title: string;
  description: string | null;
  /** `draft` (staff only) or `published`. */
  status: string;
  maxScore: number;
  /** Gradebook coefficient; default 1. */
  weight: number;
  dueAt: string | null;
  allowLate: boolean;
  gradesPublished: boolean;
  gradesPublishedAt: string | null;
  submissionCount: number;
  gradedCount: number;
  mySubmission: MySubmission | null;
  createdByName: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateAssignmentRequest {
  title: string;
  description?: string | null;
  maxScore?: number;
  /** Gradebook coefficient, greater than 0 and at most 100; default 1. */
  weight?: number;
  dueAt?: string | null;
  allowLate?: boolean;
  status?: string;
}

export interface UpdateAssignmentRequest {
  title?: string;
  description?: string | null;
  maxScore?: number;
  /** Gradebook coefficient, greater than 0 and at most 100. */
  weight?: number;
  dueAt?: string | null;
  allowLate?: boolean;
  status?: string;
}

export interface SubmitAssignmentRequest {
  contentText?: string | null;
  contentUrl?: string | null;
}

/** One student row of an assignment submission sheet (staff view). */
export interface SubmissionEntry {
  submissionId: string | null;
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  enrollmentStatus: string;
  contentText: string | null;
  contentUrl: string | null;
  version: number | null;
  isLate: boolean | null;
  submittedAt: string | null;
  score: number | null;
  feedback: string | null;
  gradedByName: string | null;
  gradedAt: string | null;
}

/** Submission sheet of one assignment with submitted/graded/late counts. */
export interface AssignmentSubmissions {
  assignmentId: string;
  classId: string;
  classCode: string;
  className: string;
  title: string;
  status: string;
  maxScore: number;
  /** Gradebook coefficient; default 1. */
  weight: number;
  dueAt: string | null;
  gradesPublished: boolean;
  totalStudents: number;
  submittedCount: number;
  gradedCount: number;
  lateCount: number;
  entries: SubmissionEntry[];
}

export interface GradeSubmissionRequest {
  score: number;
  feedback?: string | null;
}

export interface GradebookAssignment {
  id: string;
  title: string;
  maxScore: number;
  /** Gradebook coefficient of this column; default 1. */
  weight: number;
  dueAt: string | null;
  gradesPublished: boolean;
}

export interface GradebookCell {
  assignmentId: string;
  submitted: boolean;
  isLate: boolean | null;
  /** Null when ungraded or not yet published (student view). */
  score: number | null;
}

/** One quiz column of the gradebook (published/closed quizzes). */
export interface GradebookQuiz {
  id: string;
  title: string;
  quizKind: QuizKind;
  /** Gradebook coefficient of this column; default 1. */
  weight: number;
  status: 'published' | 'closed';
}

/** Best submitted attempt of the student on one quiz, by percent. */
export interface GradebookQuizCell {
  quizId: string;
  submitted: boolean;
  /** Submitted attempts behind this cell. */
  attemptCount: number;
  score: number | null;
  maxScore: number | null;
  /** Best attempt percent 0-100; included in the row averages. */
  percent: number | null;
}

export interface GradebookRow {
  studentUserId: string;
  studentName: string;
  studentEmail: string;
  cells: GradebookCell[];
  /** Exam cells aligned with ClassGradebook.quizzes. */
  quizCells: GradebookQuizCell[];
  /** Plain mean over visible graded cells, percent 0-100. */
  averagePercent: number | null;
  /**
   * Weighted mean over the same cells (each normalized by its
   * assignment maxScore, weighted by assignment weight), percent
   * 0-100; null when nothing visible is graded.
   */
  weightedAveragePercent: number | null;
  /** Summed weights behind weightedAveragePercent; 0 when none. */
  gradedWeightTotal: number;
}

/** Class gradebook; a student receives only their own row, a parent only linked children's rows. */
export interface ClassGradebook {
  classId: string;
  classCode: string;
  className: string;
  assignments: GradebookAssignment[];
  quizzes: GradebookQuiz[];
  rows: GradebookRow[];
}

/** One grading criterion of an assignment rubric. */
export interface RubricCriterion {
  id: string;
  title: string;
  description: string | null;
  maxScore: number;
  sortOrder: number;
}

/**
 * Live rubric of one assignment; rubricId null and no criteria when
 * none exists. Criteria max scores sum to the assignment maxScore.
 */
export interface AssignmentRubric {
  assignmentId: string;
  classId: string;
  title: string;
  maxScore: number;
  gradesPublished: boolean;
  rubricId: string | null;
  criteriaTotal: number;
  criteria: RubricCriterion[];
}

/** One criterion of a rubric replacement; id keeps an existing criterion. */
export interface RubricCriterionInput {
  id?: string | null;
  title: string;
  description?: string | null;
  maxScore: number;
}

export interface UpsertRubricRequest {
  criteria: RubricCriterionInput[];
}

/** One awarded criterion score of a rubric grading. */
export interface CriterionScoreInput {
  criterionId: string;
  score: number;
  comment?: string | null;
}

/** One examiner assigned to grade an assignment. */
export interface AssignmentExaminer {
  id: string;
  assignmentId: string;
  examinerUserId: string;
  examinerName: string;
  examinerEmail: string;
  assignedByName: string | null;
  assignedAt: string;
}

export interface AssignExaminerRequest {
  examinerUserId: string;
}

/** Active EXAMINER account not yet assigned to the assignment. */
export interface ExaminerCandidate {
  userId: string;
  fullName: string;
  email: string;
}

/**
 * Approved gradebook component weights of one course (integer
 * percents summing to 100); isDefault true means the built-in
 * 10/30/20/40 defaults, never configured by an approved proposal.
 */
export interface GradebookConfig {
  courseId: string;
  courseCode: string;
  courseName: string;
  attendanceWeight: number;
  homeworkWeight: number;
  midtermWeight: number;
  finalProjectWeight: number;
  /** Always 100. */
  totalWeight: number;
  isDefault: boolean;
  updatedByName: string | null;
  updatedAt: string | null;
}

/** One proposed set of course gradebook component weights. */
export interface GradebookConfigProposal {
  id: string;
  courseId: string;
  attendanceWeight: number;
  homeworkWeight: number;
  midtermWeight: number;
  finalProjectWeight: number;
  /** Always 100. */
  totalWeight: number;
  /** `pending`, `approved` or `rejected`. */
  status: string;
  proposedByUserId: string;
  proposedByName: string;
  proposedAt: string;
  reviewedByName: string | null;
  reviewedAt: string | null;
  rejectionReason: string | null;
}

export interface CreateGradebookConfigProposalRequest {
  attendanceWeight: number;
  homeworkWeight: number;
  midtermWeight: number;
  finalProjectWeight: number;
}

export interface RejectGradebookConfigProposalRequest {
  reason: string;
}

export interface GradeRubricRequest {
  criterionScores: CriterionScoreInput[];
  feedback?: string | null;
}

/** One criterion with the awarded score; null until published (student/parent). */
export interface CriterionScoreEntry {
  criterionId: string;
  title: string;
  description: string | null;
  maxScore: number;
  sortOrder: number;
  score: number | null;
  comment: string | null;
}

/** Rubric breakdown of one submission; criteria empty without a rubric. */
export interface SubmissionRubricGrade {
  submissionId: string;
  assignmentId: string;
  studentUserId: string;
  studentName: string;
  maxScore: number;
  gradesPublished: boolean;
  totalScore: number | null;
  feedback: string | null;
  gradedByName: string | null;
  gradedAt: string | null;
  criteria: CriterionScoreEntry[];
}

/** One class question; status open, answered or closed. */
export interface ClassQuestion {
  id: string;
  classId: string;
  classCode: string;
  className: string;
  authorId: string;
  authorName: string;
  title: string;
  body: string;
  /** `open`, `answered` (an answer is accepted) or `closed`. */
  status: string;
  isPinned: boolean;
  acceptedAnswerId: string | null;
  answerCount: number;
  /** Course lesson the question is about, when linked. */
  lessonId: string | null;
  lessonTitle: string | null;
  /** Video position in seconds the question refers to. */
  lessonTimestampSeconds: number | null;
  /** Assignment of the same class the question is about. */
  assignmentId: string | null;
  assignmentTitle: string | null;
  /** Staff member dispatched to handle the question. */
  assigneeId: string | null;
  assigneeName: string | null;
  /** Staff handling workflow, separate from `status`. */
  handlingStatus: 'open' | 'assigned' | 'answered' | 'resolved' | 'escalated' | string;
  /** First-response deadline: creation time plus two hours. */
  slaDueAt: string;
  /** Past the SLA deadline and not yet answered/resolved. */
  isOverdue: boolean;
  assignedAt: string | null;
  resolvedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** One answer in a question thread. */
export interface ClassAnswer {
  id: string;
  questionId: string;
  authorId: string;
  authorName: string;
  body: string;
  isAccepted: boolean;
  createdAt: string;
  updatedAt: string;
}

/** One question with answers, accepted first then chronological. */
export interface QuestionDetail {
  question: ClassQuestion;
  answers: ClassAnswer[];
}

export interface CreateQuestionRequest {
  title: string;
  body: string;
  /** Optional lesson of the class course the question is about. */
  lessonId?: string;
  /** Video position in seconds; requires `lessonId`. */
  lessonTimestampSeconds?: number;
  /** Optional assignment of the same class. */
  assignmentId?: string;
}

/** Explicit null unassigns; omitting the field is rejected. */
export interface AssignQuestionRequest {
  assigneeId: string | null;
}

export interface UpdateHandlingStatusRequest {
  handlingStatus: 'open' | 'assigned' | 'answered' | 'resolved' | 'escalated';
}

/** One reusable answer snippet of the center library. */
export interface AnswerSnippet {
  id: string;
  title: string;
  body: string;
  createdById: string | null;
  createdByName: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SnippetRequest {
  title: string;
  body: string;
}

/** Answer from a snippet; `body` overrides the text for this answer only. */
export interface AnswerFromSnippetRequest {
  snippetId: string;
  body?: string;
}

/** Author edits title/body while open; moderator pins/closes. */
export interface UpdateQuestionRequest {
  title?: string;
  body?: string;
  isPinned?: boolean;
  /** `closed` or `open` (reopen). */
  status?: string;
}

export interface CreateAnswerRequest {
  body: string;
}

export interface UpdateAnswerRequest {
  body: string;
}

/** Explicit null unaccepts; omitting the field is rejected. */
export interface AcceptAnswerRequest {
  answerId: string | null;
}

/** One course video lesson with the subject student's progress. */
export interface CourseLesson {
  id: string;
  courseId: string;
  title: string;
  /** Null while locked for the subject, and in parent views. */
  videoUrl: string | null;
  durationSeconds: number;
  sortOrder: number;
  /** `draft`, `published` or `archived`. */
  status: string;
  unlocked: boolean;
  completed: boolean;
  lastPositionSeconds: number;
  maxWatchedSeconds: number;
  /** Watched percent of this lesson, 0-100. */
  progressPercent: number;
  completedAt: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Ordered lessons of a course with course-level progress. */
export interface CourseLessons {
  courseId: string;
  courseCode: string;
  courseName: string;
  courseStatus: string;
  /** Null in staff preview without a subject student. */
  studentUserId: string | null;
  studentName: string | null;
  totalLessons: number;
  completedLessons: number;
  /** Completed lessons over total lessons, 0-100. */
  progressPercent: number;
  lessons: CourseLesson[];
}

export interface CreateLessonRequest {
  title: string;
  videoUrl: string;
  durationSeconds: number;
  sortOrder?: number;
  status?: string;
}

export interface UpdateLessonRequest {
  title?: string;
  videoUrl?: string;
  durationSeconds?: number;
  sortOrder?: number;
  status?: string;
}

export interface HeartbeatRequest {
  positionSeconds: number;
}

/** Server-computed progress after one anti-skip heartbeat. */
export interface HeartbeatResult {
  lessonId: string;
  lastPositionSeconds: number;
  maxWatchedSeconds: number;
  allowedPositionSeconds: number;
  /** True when the report jumped past the frontier and was clamped. */
  clamped: boolean;
  completed: boolean;
  completedAt: string | null;
  progressPercent: number;
  totalLessons: number;
  completedLessons: number;
  courseProgressPercent: number;
  nextLessonUnlocked: boolean;
}

export interface PageMeta {
  page: number;
  perPage: number;
  total: number;
  totalPages: number;
}

export interface ApiClientOptions {
  baseUrl: string;
  /** Current access token, or null when signed out. */
  getAccessToken: () => string | null;
  /**
   * Refresh the session after an expired access token. Resolves true
   * when a fresh access token is available for one retry.
   */
  refreshSession: () => Promise<boolean>;
  /** Injectable fetch for tests and non-browser runtimes. */
  fetchFn?: typeof fetch;
}

interface Envelope<T> {
  data: T | null;
  error: ApiErrorBody | null;
  meta?: PageMeta;
}


/** Notification category (phase 9, issue #13). */
export type NotificationCategory =
  | 'GENERAL'
  | 'SCHEDULE'
  | 'ATTENDANCE'
  | 'LEARNING'
  | 'BILLING'
  | 'SYSTEM';

/** Delivery channel; external channels queue in the outbox. */
export type NotificationChannel = 'IN_APP' | 'EMAIL' | 'ZALO' | 'SMS' | 'PUSH';

/** One centrally managed message template. */
export interface NotificationTemplate {
  id: string;
  code: string;
  name: string;
  category: NotificationCategory;
  titleTemplate: string;
  bodyTemplate: string;
  defaultChannels: NotificationChannel[];
  isActive: boolean;
  createdAt: string;
  updatedAt: string;
}

/** Create or fully update a template. */
export interface NotificationTemplateRequest {
  code?: string | null;
  name: string;
  category?: NotificationCategory | null;
  titleTemplate: string;
  bodyTemplate: string;
  defaultChannels?: NotificationChannel[] | null;
  isActive?: boolean | null;
}

/** One inbox notification of the caller. */
export interface AppNotification {
  id: string;
  category: NotificationCategory;
  title: string;
  body: string;
  linkPath: string | null;
  isRead: boolean;
  readAt: string | null;
  senderName: string | null;
  createdAt: string;
}

/** Send one message from a template or ad-hoc title/body. */
export interface SendNotificationRequest {
  templateId?: string | null;
  title?: string | null;
  body?: string | null;
  category?: NotificationCategory | null;
  linkPath?: string | null;
  channels?: NotificationChannel[] | null;
  recipientUserIds: string[];
  variables?: Record<string, string> | null;
}

/** Outcome counts of one send. */
export interface SendNotificationResult {
  category: NotificationCategory;
  title: string;
  recipientCount: number;
  inboxCount: number;
  queuedCount: number;
  skippedCount: number;
}

/** Channel switches for one category. */
export interface NotificationPreference {
  category: NotificationCategory;
  inAppEnabled: boolean;
  emailEnabled: boolean;
  zaloEnabled: boolean;
  smsEnabled: boolean;
  pushEnabled: boolean;
}

/** One queued external delivery. */
export interface NotificationOutboxEntry {
  id: string;
  notificationId: string;
  recipientUserId: string;
  recipientName: string;
  channel: Exclude<NotificationChannel, 'IN_APP'>;
  status: 'QUEUED' | 'SENDING' | 'SENT' | 'FAILED';
  attempts: number;
  lastError: string | null;
  title: string;
  createdAt: string;
  sentAt: string | null;
}

/**
 * Single-use ticket for the real-time notification WebSocket
 * (feature 98). Open `wsPath?ticket=<ticket>` against the API
 * base URL within `expiresInSeconds`; the ticket is bound to
 * the caller's center, user and login session and is consumed
 * by the first handshake, so the access token itself never
 * travels in a URL.
 */
export interface NotificationWsTicket {
  ticket: string;
  expiresInSeconds: number;
  wsPath: string;
}

/**
 * One JSON frame from the real-time notification socket.
 * `connected` carries the current unread count so the badge
 * resynchronizes on every (re)connect; `notification.created`
 * carries the same inbox row the REST list returns;
 * `notification.read`/`notification.read_all` sync read state
 * across the caller's own tabs/devices. Unknown frame types
 * must be ignored by clients (forward compatibility).
 */
export type NotificationRealtimeEvent =
  | {
      type: 'connected';
      unreadCount: number;
      heartbeatSeconds: number;
      maxConnectionSeconds: number;
    }
  | { type: 'notification.created'; notification: AppNotification }
  | { type: 'notification.read'; notificationId: string }
  | { type: 'notification.read_all'; markedCount: number }
  | { type: 'pong' };

/**
 * Builds the WebSocket URL for a minted ticket from the HTTP
 * API base URL (`http` -> `ws`, `https` -> `wss`). Shared by
 * web/desktop/mobile so every client connects the same way.
 */
/**
 * Removes trailing slashes without a regular expression, so a
 * hostile or accidental run of slashes cannot trigger
 * polynomial backtracking (ReDoS) on the base URL.
 */
function stripTrailingSlashes(value: string): string {
  let end = value.length;
  while (end > 0 && value[end - 1] === '/') {
    end -= 1;
  }
  return value.slice(0, end);
}

export function notificationWsUrl(
  apiBaseUrl: string,
  ticket: NotificationWsTicket,
): string {
  const base = stripTrailingSlashes(apiBaseUrl).replace(/^http/, 'ws');
  return `${base}${ticket.wsPath}?ticket=${encodeURIComponent(ticket.ticket)}`;
}

/** Enrollment state of planned/ongoing classes (FR-ANALYTICS-01). */
export interface AnalyticsEnrollmentKpis {
  activeStudentCount: number;
  activeEnrollmentCount: number;
  deferredEnrollmentCount: number;
}

/** Class state and seat occupancy in basis points (10000 = 100%). */
export interface AnalyticsClassKpis {
  plannedClassCount: number;
  ongoingClassCount: number;
  openClassCount: number;
  totalCapacity: number;
  seatOccupancyBasisPoints: number | null;
}

/** Sessions starting inside the reporting window. */
export interface AnalyticsSessionKpis {
  sessionCount: number;
  completedSessionCount: number;
  cancelledSessionCount: number;
}

/** Marked attendance in the window; rate is (present+late)/marked in basis points. */
export interface AnalyticsAttendanceKpis {
  markedCount: number;
  presentCount: number;
  lateCount: number;
  absentCount: number;
  excusedCount: number;
  attendanceRateBasisPoints: number | null;
}

/** Orders settled in the window, integer VND. */
export interface AnalyticsRevenueKpis {
  paidOrderCount: number;
  courseRevenueVnd: number;
  practicePackRevenueVnd: number;
  paidRevenueVnd: number;
}

/** Teacher load over non-cancelled window sessions by effective teacher. */
export interface AnalyticsTeacherKpis {
  activeTeacherCount: number;
  teachersWithSessionsCount: number;
  teacherSessionCount: number;
  maxTeacherSessionCount: number;
  /** Sessions per teaching teacher times 100 (250 = 2.5). */
  averageTeacherSessionsX100: number | null;
}

/** Operations KPI summary of the caller's center, computed on read. */
export interface AnalyticsKpis {
  windowDays: number;
  windowStartAt: string;
  generatedAt: string;
  enrollments: AnalyticsEnrollmentKpis;
  classes: AnalyticsClassKpis;
  sessions: AnalyticsSessionKpis;
  attendance: AnalyticsAttendanceKpis;
  churnRiskCount: number;
  revenue: AnalyticsRevenueKpis;
  teachers: AnalyticsTeacherKpis;
}

/**
 * One teacher row of the performance matrix (FR-ANALYTICS-03).
 * Rates are basis points (10000 = 100%) and null when the
 * denominator is empty; session figures use the effective
 * teacher of non-cancelled window sessions.
 */
export interface AnalyticsTeacherMatrixRow {
  teacherId: string;
  displayName: string;
  sessionCount: number;
  feedbackCount: number;
  /** Mean feedback rating times 100 (467 = 4.67/5). */
  feedbackAverageX100: number | null;
  checkInCount: number;
  onTimeCheckInCount: number;
  lateCheckInCount: number;
  /** On-time / checked-in; null when never checked in. */
  punctualityRateBasisPoints: number | null;
  /** Window sessions taught with no teacher check-in row. */
  missingCheckInCount: number;
  /** Submissions personally graded in the window (graded_by). */
  gradedSubmissionCount: number;
  /** Mean submitted-to-graded hours times 100 (1234 = 12.34h). */
  averageGradingTurnaroundHoursX100: number | null;
  attendanceMarkedCount: number;
  /** (present + late) / marked on the teacher's sessions. */
  attendanceRateBasisPoints: number | null;
  capstoneFinalizedCount: number;
  capstonePassedCount: number;
  /** Passed / finalized capstone defenses in the window. */
  capstonePassRateBasisPoints: number | null;
}

/**
 * Teacher performance matrix of the caller's center, computed
 * on read and sorted by feedback average descending with
 * unrated teachers last.
 */
export interface AnalyticsTeacherMatrix {
  windowDays: number;
  windowStartAt: string;
  generatedAt: string;
  teachers: AnalyticsTeacherMatrixRow[];
}

/** Why a student is on the churn risk radar (FR-ANALYTICS-02). */
export type AnalyticsChurnRiskReason =
  | 'consecutive_absences'
  | 'missing_assignments'
  | 'low_attendance'
  | 'low_average_score';

/**
 * One flagged student of the churn risk radar, computed on
 * read as current state. The first two reasons and metrics
 * match the coordinator care queue exactly; low_attendance
 * (cumulative rate below 70% over at least 5 marks) and
 * low_average_score (weighted average below 50/100) widen
 * the net, so the radar total can exceed the care queue.
 */
export interface AnalyticsChurnRiskItem {
  studentId: string;
  studentName: string;
  studentEmail: string;
  classes: CareQueueClass[];
  /** CRITICAL with 2+ reasons or a care-queue reason, else WARNING. */
  severity: 'CRITICAL' | 'WARNING';
  reasons: AnalyticsChurnRiskReason[];
  consecutiveAbsenceCount: number;
  missingAssignmentCount: number;
  lastAbsentSessionAt: string | null;
  oldestMissingAssignmentDueAt: string | null;
  attendanceMarkedCount: number;
  attendanceAttendedCount: number;
  /** Cumulative (present + late) / marked, basis points; null when unmarked. */
  attendanceRateBasisPoints: number | null;
  gradedAssignmentCount: number;
  /** Weighted average score, basis points of scale (5000 = 50/100); null when ungraded. */
  averageScoreBasisPoints: number | null;
  lastCareLogAt: string | null;
  lastContactedParty: CareContactedParty | null;
  lastReasonCategory: CareReasonCategory | null;
  nextFollowUpAt: string | null;
  followUpOverdue: boolean;
}

/**
 * Backup & DR status registry (FR-BACKUP-01/02): recorded
 * evidence of the external backup job, judged against
 * RPO 24h / RTO 2h. The registry runs no backup itself.
 */
export type BackupRunStatus = 'succeeded' | 'failed';

/** One recorded backup run; storageLabel is a label only. */
export interface BackupRun {
  id: string;
  status: BackupRunStatus;
  startedAt: string;
  finishedAt: string;
  durationSeconds: number;
  sizeBytes: number | null;
  sha256Checksum: string | null;
  schemaVersion: string | null;
  storageLabel: string | null;
  errorSummary: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Record one finished run; success needs full evidence. */
export interface RecordBackupRunRequest {
  status: BackupRunStatus;
  /** RFC 3339 with offset. */
  startedAt: string;
  finishedAt: string;
  sizeBytes?: number | null;
  sha256Checksum?: string | null;
  schemaVersion?: string | null;
  storageLabel?: string | null;
  errorSummary?: string | null;
}

/** One recorded restore drill with its TC-BACKUP-02 checks. */
export interface RestoreDrill {
  id: string;
  backupRunId: string;
  status: BackupRunStatus;
  startedAt: string;
  finishedAt: string;
  durationSeconds: number;
  loginOk: boolean;
  coreTableCountsOk: boolean;
  attachmentOpenOk: boolean;
  notes: string | null;
  createdAt: string;
  updatedAt: string;
}

/** Record one drill; success requires every check true. */
export interface RecordRestoreDrillRequest {
  backupRunId: string;
  status: BackupRunStatus;
  startedAt: string;
  finishedAt: string;
  loginOk: boolean;
  coreTableCountsOk: boolean;
  attachmentOpenOk: boolean;
  notes?: string | null;
}

/**
 * Operating cost management (phase 9, feature 89, issue #54):
 * the manual monthly cost ledger of observability-and-slo.md
 * section 8. Amounts are integer VND from real provider
 * invoices; no provider billing API is called.
 */
export type OperatingCostCategory =
  | 'infrastructure'
  | 'observability'
  | 'notification'
  | 'payment'
  | 'video'
  | 'ai'
  | 'einvoice'
  | 'other';

export interface OperatingCostEntry {
  id: string;
  category: OperatingCostCategory;
  /** Billing month, YYYY-MM. */
  periodMonth: string;
  amountVnd: number;
  provider?: string | null;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface OperatingCostBudget {
  id: string;
  category: OperatingCostCategory;
  /** Billing month, YYYY-MM. */
  periodMonth: string;
  budgetAmountVnd: number;
  createdAt: string;
  updatedAt: string;
}

export interface OperatingCostCategorySummary {
  category: OperatingCostCategory;
  entryCount: number;
  totalAmountVnd: number;
  /** Null when no budget row exists (no threshold). */
  budgetAmountVnd?: number | null;
  remainingAmountVnd?: number | null;
  /** Share of budget in basis points; null without a budget or with a zero budget. */
  usageBasisPoints?: number | null;
  overBudget: boolean;
  alertLevel: 'ok' | 'warning' | 'over_budget';
}

export interface OperatingCostSummary {
  /** Billing month summarized, YYYY-MM. */
  periodMonth: string;
  categories: OperatingCostCategorySummary[];
  totalAmountVnd: number;
  /** Null when no group has a budget this month. */
  totalBudgetAmountVnd?: number | null;
  anyOverBudget: boolean;
  generatedAt: string;
}

/**
 * Per-class management profit report (phase 9, feature 48,
 * issue #61): computed on read for one reporting month.
 * Revenue is cash collected in the month (invoice receipts
 * plus paid course orders without a live invoice, minus
 * paid refunds) attributed to the live classes of the
 * course the student is enrolled in, split equally;
 * direct cost is payroll-traced teaching cost of
 * approved/paid runs. Amounts are integer VND, rates are
 * basis points (10000 = 100%) and null on an empty or
 * non-positive denominator.
 */
export interface ClassProfitRow {
  classId: string;
  classCode: string;
  className: string;
  classStatus: 'planned' | 'ongoing' | 'completed' | 'cancelled';
  courseId: string;
  courseCode: string;
  courseName: string;
  teacherName?: string | null;
  capacity: number;
  activeEnrollmentCount: number;
  deferredEnrollmentCount: number;
  fillRateBasisPoints?: number | null;
  sessionCount: number;
  completedSessionCount: number;
  paidSessionCount: number;
  teachingMinutes: number;
  grossRevenueVnd: number;
  refundVnd: number;
  revenueVnd: number;
  teacherCostVnd: number;
  assistantCostVnd: number;
  directCostVnd: number;
  grossProfitVnd: number;
  grossMarginBasisPoints?: number | null;
  revenuePerActiveStudentVnd?: number | null;
}

/** Center totals; class rows sum to the attributed figures. */
export interface ClassProfitTotals {
  classCount: number;
  capacity: number;
  activeEnrollmentCount: number;
  attributedRevenueVnd: number;
  unattributedRevenueVnd: number;
  practicePackRevenueVnd: number;
  totalRevenueVnd: number;
  refundVnd: number;
  teacherCostVnd: number;
  assistantCostVnd: number;
  directCostVnd: number;
  grossProfitVnd: number;
  operatingCostVnd: number;
  unallocatedPayrollAdjustmentVnd: number;
  netProfitVnd: number;
  netMarginBasisPoints?: number | null;
}

/** One page of class rows plus totals over every class. */
export interface ClassProfitReport {
  /** Reporting month, YYYY-MM. */
  periodMonth: string;
  generatedAt: string;
  totals: ClassProfitTotals;
  items: ClassProfitRow[];
}

/** One class row plus the event counts behind its money. */
export interface ClassProfitDetail {
  /** Reporting month, YYYY-MM. */
  periodMonth: string;
  generatedAt: string;
  classProfit: ClassProfitRow;
  revenueEventCount: number;
  refundEventCount: number;
}

/** Internal tasks & SLA (phase 5, feature 54). */
export type InternalTaskCategory =
  | 'operations' | 'academic' | 'admissions' | 'finance'
  | 'facility' | 'technical' | 'other';
export type InternalTaskPriority = 'urgent' | 'high' | 'normal' | 'low';
export type InternalTaskStatus =
  | 'open' | 'in_progress' | 'blocked' | 'done' | 'cancelled';

export interface InternalTask {
  id: string;
  title: string;
  description?: string | null;
  category: InternalTaskCategory;
  priority: InternalTaskPriority;
  status: InternalTaskStatus;
  assigneeUserId: string;
  assigneeName: string;
  /** SLA deadline. */
  dueAt: string;
  /** True when unfinished past the deadline. */
  overdue: boolean;
  completedAt?: string | null;
  completionNote?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface InternalTaskStatusCount {
  status: InternalTaskStatus;
  count: number;
}

export interface InternalTaskSummary {
  total: number;
  unfinished: number;
  overdue: number;
  /** Unfinished due within 24 hours, not yet overdue. */
  dueSoon: number;
  completedLate: number;
  completedOnTime: number;
  byStatus: InternalTaskStatusCount[];
  generatedAt: string;
}

/** CRM admissions leads & funnel (phase 5, feature 32). */
export type CrmLeadSource =
  | 'walk_in' | 'referral' | 'facebook' | 'zalo'
  | 'website' | 'hotline' | 'school' | 'other';
export type CrmLeadStatus =
  | 'new' | 'contacted' | 'trial_scheduled' | 'enrolled' | 'lost';

export interface CrmLead {
  id: string;
  /** Contact name: parent/guardian or the learner. */
  contactName: string;
  phone?: string | null;
  email?: string | null;
  source: CrmLeadSource;
  status: CrmLeadStatus;
  assigneeUserId?: string | null;
  assigneeName?: string | null;
  interestSubjectId?: string | null;
  interestSubjectName?: string | null;
  interestCourseId?: string | null;
  interestCourseName?: string | null;
  interestText?: string | null;
  note?: string | null;
  nextFollowUpAt?: string | null;
  /** True when still active past the follow-up time. */
  followUpOverdue: boolean;
  statusChangedAt: string;
  enrolledAt?: string | null;
  lostReason?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CrmLeadStatusCount {
  status: CrmLeadStatus;
  count: number;
}

export interface CrmLeadSourceCount {
  source: CrmLeadSource;
  count: number;
}

export interface CrmLeadSummary {
  total: number;
  /** new + contacted + trial_scheduled. */
  active: number;
  enrolled: number;
  lost: number;
  /** Enrolled share of all leads, percent, one decimal. */
  conversionRatePercent: number;
  /** Active leads past their next follow-up time. */
  followUpOverdue: number;
  /** Active leads with no assignee yet. */
  unassigned: number;
  byStatus: CrmLeadStatusCount[];
  bySource: CrmLeadSourceCount[];
  generatedAt: string;
}

/** Satisfaction surveys & NPS (phase 5, feature 45, FR-EVAL-02). */
export type SurveyStatus = 'draft' | 'open' | 'closed';

export interface Survey {
  id: string;
  title: string;
  description?: string | null;
  courseId?: string | null;
  courseName?: string | null;
  classId?: string | null;
  className?: string | null;
  status: SurveyStatus;
  opensAt?: string | null;
  closesAt?: string | null;
  /** Live responses received so far. */
  responseCount: number;
  /** True when the caller already answered this survey. */
  hasResponded: boolean;
  statusChangedAt: string;
  createdAt: string;
  updatedAt: string;
}

/** The caller's own submitted response; respondent identity is never returned. */
export interface SurveyResponse {
  id: string;
  surveyId: string;
  /** NPS score 0-10. */
  npsScore: number;
  /** Star rating 1-5. */
  rating: number;
  comment?: string | null;
  createdAt: string;
}

export interface SurveyRatingCount {
  rating: number;
  count: number;
}

export interface SurveySummary {
  surveyId: string;
  status: SurveyStatus;
  responseCount: number;
  /** %promoter(9-10) - %detractor(0-6), one decimal. */
  npsScore: number;
  /** Mean star rating, two decimals. */
  averageRating: number;
  promoters: number;
  passives: number;
  detractors: number;
  promoterPercent: number;
  passivePercent: number;
  detractorPercent: number;
  byRating: SurveyRatingCount[];
  commentCount: number;
  /** Latest anonymous comments, newest first, at most 50. */
  comments: string[];
  generatedAt: string;
}

/** Privacy consent registry (phase 1, feature 41). */
export type PrivacyConsentPurpose =
  | 'training_operations' | 'notifications' | 'media'
  | 'marketing' | 'ai_processing' | 'third_party_sharing';

export type PrivacyConsentSource =
  | 'in_app' | 'paper_form' | 'contract' | 'import_record';

export type PrivacyConsentStatus = 'granted' | 'revoked';

export interface PrivacyConsent {
  id: string;
  studentUserId: string;
  studentName: string;
  guardianUserId?: string | null;
  guardianName?: string | null;
  purpose: PrivacyConsentPurpose;
  status: PrivacyConsentStatus;
  source: PrivacyConsentSource;
  /** Published policy version the consent was given against. */
  policyVersion: string;
  grantedAt: string;
  revokedAt?: string | null;
  revokeReason?: string | null;
  /** Staff account that recorded the grant. */
  recordedBy?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface PrivacyConsentPurposeCount {
  purpose: PrivacyConsentPurpose;
  /** Currently granted rows (one per student at most). */
  granted: number;
  /** Revoked history rows. */
  revoked: number;
  studentsWithoutGrant: number;
}

export interface PrivacyConsentSummary {
  /** Active STUDENT accounts of the center. */
  totalStudents: number;
  /** Zero-filled counts for all six purposes, in purpose order. */
  byPurpose: PrivacyConsentPurposeCount[];
  studentsWithoutMediaConsent: number;
  studentsWithoutMarketingConsent: number;
  generatedAt: string;
}

/** User training, role guides and in-app support (phase 9, feature 86). */
export type HelpArticleCategory =
  | 'getting_started' | 'account' | 'classes'
  | 'learning' | 'payments' | 'other';

export type HelpArticleAudienceRole =
  | 'all' | 'SUPER_ADMIN' | 'ACADEMIC_MANAGER' | 'CLASS_COORDINATOR'
  | 'TEACHER' | 'TA' | 'EXAMINER' | 'STUDENT' | 'PARENT';

export type HelpArticleStatus = 'draft' | 'published' | 'archived';

export interface HelpArticle {
  id: string;
  slug: string;
  title: string;
  body: string;
  category: HelpArticleCategory;
  audienceRole: HelpArticleAudienceRole;
  status: HelpArticleStatus;
  publishedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export type SupportTicketCategory =
  | 'account' | 'classes' | 'learning' | 'payments' | 'technical' | 'other';

export type SupportTicketPriority = 'low' | 'normal' | 'high' | 'urgent';

export type SupportTicketStatus =
  | 'open' | 'in_progress' | 'waiting_requester' | 'resolved' | 'closed';

export interface SupportTicket {
  id: string;
  requesterUserId: string;
  requesterName: string;
  assigneeUserId?: string | null;
  assigneeName?: string | null;
  category: SupportTicketCategory;
  priority: SupportTicketPriority;
  subject: string;
  status: SupportTicketStatus;
  /** Visible messages; internal notes count for managers only. */
  messageCount: number;
  resolvedAt?: string | null;
  closedAt?: string | null;
  lastMessageAt: string;
  createdAt: string;
  updatedAt: string;
}

export interface SupportTicketMessage {
  id: string;
  authorUserId: string;
  authorName: string;
  body: string;
  /** Staff internal note; returned to support managers only. */
  internalNote: boolean;
  createdAt: string;
}

export interface SupportTicketDetail extends SupportTicket {
  messages: SupportTicketMessage[];
}

export interface SupportCount {
  key: string;
  count: number;
}

export interface SupportSummary {
  byStatus: SupportCount[];
  byPriority: SupportCount[];
  byCategory: SupportCount[];
  unassignedActive: number;
  articlesByStatus: SupportCount[];
  generatedAt: string;
}

/** Product measurement (phase 9, feature 88): closed
 * client event catalog, pseudonymous recording, manager
 * aggregates only -- no free text anywhere. */
export type ProductAnalyticsEventName =
  | 'app_opened' | 'feature_used' | 'search_performed'
  | 'lesson_started' | 'lesson_completed' | 'course_viewed'
  | 'checkout_started' | 'notification_opened'
  | 'update_prompt_shown' | 'update_completed' | 'client_error';

export type ProductAnalyticsPlatform = 'web' | 'desktop' | 'mobile';

export type ProductAnalyticsOsFamily =
  | 'windows' | 'macos' | 'linux' | 'ios' | 'android' | 'web';

export type ProductAnalyticsFeatureCode =
  | 'dashboard' | 'classes' | 'attendance' | 'assignments'
  | 'exams' | 'billing' | 'notifications' | 'documents'
  | 'search' | 'support' | 'analytics' | 'other';

export interface ProductAnalyticsEventInput {
  /** Client-generated idempotency key (UUID). */
  clientEventId: string;
  eventName: ProductAnalyticsEventName;
  /** App usage session token, not the login session. */
  sessionId: string;
  platform: ProductAnalyticsPlatform;
  appVersion: string;
  osFamily: ProductAnalyticsOsFamily;
  /** Must be one of the caller's own roles. */
  role: string;
  locale?: 'vi-VN' | 'en-US';
  schemaVersion?: number;
  /** Required for feature_used only. */
  featureCode?: ProductAnalyticsFeatureCode;
  /** client_error only. */
  screenCode?: ProductAnalyticsFeatureCode;
  /** client_error only: stable machine code, no message. */
  errorCode?: string;
  /** search_performed only; query text is never sent. */
  resultCountBucket?: '0' | '1_5' | '6_20' | '21_plus';
  occurredAt?: string;
}

export interface RecordProductAnalyticsEventsResult {
  accepted: number;
  duplicates: number;
}

export interface ProductAnalyticsCatalogEvent {
  eventName: ProductAnalyticsEventName;
  properties: string[];
}

export interface ProductAnalyticsCatalog {
  schemaVersion: number;
  maxBatchEvents: number;
  events: ProductAnalyticsCatalogEvent[];
  platforms: ProductAnalyticsPlatform[];
  osFamilies: ProductAnalyticsOsFamily[];
  featureCodes: ProductAnalyticsFeatureCode[];
  resultCountBuckets: string[];
}

export interface ProductAnalyticsCount {
  key: string;
  count: number;
}

export interface ProductAnalyticsSummary {
  windowDays: number;
  totalEvents: number;
  uniqueUsers: number;
  uniqueSessions: number;
  byEvent: ProductAnalyticsCount[];
  byPlatform: ProductAnalyticsCount[];
  byRole: ProductAnalyticsCount[];
  byFeature: ProductAnalyticsCount[];
  generatedAt: string;
}

export interface ProductAnalyticsFunnelStep {
  eventName: ProductAnalyticsEventName;
  count: number;
  conversionFromPreviousBp?: number | null;
  conversionFromFirstBp?: number | null;
}

export interface ProductAnalyticsFunnel {
  key: string;
  steps: ProductAnalyticsFunnelStep[];
}

export interface ProductAnalyticsFunnels {
  windowDays: number;
  funnels: ProductAnalyticsFunnel[];
  generatedAt: string;
}

/** Staff attendance and KPI (phase 8, feature 55):
 * office-shift work records plus monthly KPI targets;
 * teaching timesheets and the payroll KPI bonus stay in
 * their own modules and are only joined by the summary. */
export type StaffKpiMetricCode =
  | 'attendance_days' | 'teaching_sessions' | 'student_care'
  | 'enrollment' | 'revenue_vnd' | 'task_completion'
  | 'quality_score' | 'other';

/** Scaled-integer units: percent in basis points, score
 * in hundredths, never floats. */
export type StaffKpiUnit = 'count' | 'percent_bp' | 'vnd' | 'score_x100';

export type StaffKpiTargetStatus = 'open' | 'evaluated' | 'cancelled';

export interface StaffWorkRecord {
  id: string;
  staffUserId: string;
  staffName: string;
  /** YYYY-MM-DD in Asia/Ho_Chi_Minh. */
  workDate: string;
  checkInAt: string;
  checkOutAt?: string | null;
  /** Floored minutes; null while still checked in. */
  workedMinutes?: number | null;
  source: 'self' | 'manager';
  note?: string | null;
  recordedBy?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface StaffKpiTarget {
  id: string;
  staffUserId: string;
  staffName: string;
  /** YYYY-MM. */
  periodMonth: string;
  metricCode: StaffKpiMetricCode;
  title: string;
  unit: StaffKpiUnit;
  targetValue: number;
  actualValue?: number | null;
  weightBp: number;
  status: StaffKpiTargetStatus;
  /** Capped at 15000 (150%) once evaluated. */
  achievementBp?: number | null;
  evaluatedBy?: string | null;
  evaluatedAt?: string | null;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface StaffKpiSummaryRow {
  staffUserId: string;
  staffName: string;
  workDays: number;
  workedMinutes: number;
  missingCheckOutDays: number;
  teachingSessions: number;
  teachingMinutes: number;
  teachingLateMinutes: number;
  kpiTargetCount: number;
  kpiEvaluatedCount: number;
  weightedAchievementBp?: number | null;
  /** Approved/paid payroll run of the month, whole VND. */
  payrollKpiBonusVnd: number;
}

export interface StaffKpiSummary {
  periodMonth: string;
  rows: StaffKpiSummaryRow[];
  generatedAt: string;
}

/** Teacher recruitment and training (phase 9,
 * feature 56): candidate pipeline, scored evaluations
 * and onboarding training for hired candidates. Hiring
 * creates no account and sets no pay. */
export type TeacherCandidateStage =
  | 'applied' | 'screening' | 'interview' | 'demo_lesson'
  | 'offer' | 'hired' | 'rejected' | 'withdrawn';

export type TeacherCandidateTargetRole =
  | 'teacher' | 'teaching_assistant' | 'examiner';

export type TeacherCandidateSource =
  | 'referral' | 'job_board' | 'website' | 'walk_in'
  | 'agency' | 'other';

export interface TeacherCandidate {
  id: string;
  fullName: string;
  email: string;
  phone?: string | null;
  subject: string;
  targetRole: TeacherCandidateTargetRole;
  source: TeacherCandidateSource;
  stage: TeacherCandidateStage;
  note?: string | null;
  evaluationCount: number;
  /** Mean score in hundredths (8500 = 85.00). */
  averageScoreX100?: number | null;
  trainingOpenCount: number;
  trainingCompletedCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface TeacherCandidateEvaluation {
  id: string;
  candidateId: string;
  kind: 'interview' | 'demo_lesson' | 'document_review';
  /** Whole score 0-100. */
  score: number;
  recommendation: 'advance' | 'hold' | 'reject';
  note?: string | null;
  evaluatorUserId?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface TeacherTrainingItem {
  id: string;
  candidateId: string;
  title: string;
  category: 'onboarding' | 'pedagogy' | 'product' | 'safety' | 'other';
  /** YYYY-MM-DD. */
  dueDate?: string | null;
  status: 'open' | 'completed' | 'cancelled';
  overdue: boolean;
  completedBy?: string | null;
  completedAt?: string | null;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface TeacherRecruitmentStageCount {
  stage: TeacherCandidateStage;
  count: number;
}

export interface TeacherRecruitmentSummary {
  totalCandidates: number;
  byStage: TeacherRecruitmentStageCount[];
  evaluationCount: number;
  averageScoreX100?: number | null;
  trainingOpenCount: number;
  trainingOverdueCount: number;
  trainingCompletedCount: number;
  generatedAt: string;
}

/** Personalized learning paths (phase 4, feature 57):
 * ordered per-student plan referencing course/subject/
 * assignment/quiz steps, per-step progress and a
 * deterministic next-step recommendation. No external
 * AI provider generates the plan. */
export type LearningPathStatus =
  | 'draft' | 'active' | 'completed' | 'archived';

export type LearningPathStepKind =
  | 'course' | 'subject' | 'assignment' | 'quiz' | 'custom';

export type LearningPathStepStatus =
  | 'not_started' | 'in_progress' | 'completed' | 'skipped';

export interface LearningPath {
  id: string;
  studentUserId: string;
  subjectId?: string | null;
  title: string;
  goal?: string | null;
  status: LearningPathStatus;
  /** YYYY-MM-DD. */
  targetDate?: string | null;
  note?: string | null;
  stepCount: number;
  completedStepCount: number;
  skippedStepCount: number;
  overdueStepCount: number;
  /** Completed share in basis points (10000 = 100%). */
  progressBp: number;
  createdAt: string;
  updatedAt: string;
}

export interface LearningPathStep {
  id: string;
  pathId: string;
  position: number;
  kind: LearningPathStepKind;
  referenceId?: string | null;
  title: string;
  description?: string | null;
  status: LearningPathStepStatus;
  /** Whole mastery score 0-100. */
  masteryScore?: number | null;
  /** YYYY-MM-DD. */
  dueDate?: string | null;
  overdue: boolean;
  completedBy?: string | null;
  completedAt?: string | null;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface LearningPathNextStep {
  pathId: string;
  recommendation:
    | 'review_overdue' | 'continue' | 'start_next'
    | 'no_steps' | 'path_completed';
  nextStep?: LearningPathStep | null;
  stepCount: number;
  completedStepCount: number;
  skippedStepCount: number;
  overdueStepCount: number;
  progressBp: number;
  generatedAt: string;
}

export interface LearningPathStatusCount {
  status: LearningPathStatus;
  count: number;
}

export interface LearningPathSummary {
  totalPaths: number;
  byStatus: LearningPathStatusCount[];
  studentCount: number;
  stepCount: number;
  completedStepCount: number;
  skippedStepCount: number;
  overdueStepCount: number;
  progressBp: number;
  generatedAt: string;
}

/** Student community, forum and events/workshops
 * (phase 4, feature 58, issue #37): center-wide forum
 * threads with moderation, plus events with capacity,
 * a waitlist and attendance marking. Backend only; no
 * notifications, attachments, reactions or mentions
 * yet. */
export type CommunityThreadCategory =
  | 'general' | 'study' | 'career' | 'announcement';

export type CommunityThreadStatus =
  | 'open' | 'locked' | 'hidden';

export type CommunityReplyStatus = 'visible' | 'hidden';

export type CommunityEventStatus =
  | 'draft' | 'published' | 'cancelled' | 'completed';

export type CommunityRegistrationStatus =
  | 'registered' | 'waitlisted' | 'cancelled'
  | 'attended' | 'no_show';

export interface CommunityThread {
  id: string;
  authorUserId: string;
  authorName: string;
  category: CommunityThreadCategory;
  title: string;
  body: string;
  status: CommunityThreadStatus;
  pinned: boolean;
  /** Visible replies only. */
  replyCount: number;
  lastActivityAt: string;
  createdAt: string;
  updatedAt: string;
}

export interface CommunityReply {
  id: string;
  threadId: string;
  authorUserId: string;
  authorName: string;
  body: string;
  status: CommunityReplyStatus;
  createdAt: string;
  updatedAt: string;
}

export interface CommunityEvent {
  id: string;
  organizerUserId: string;
  organizerName: string;
  title: string;
  description?: string | null;
  location?: string | null;
  startsAt: string;
  endsAt: string;
  /** Seat cap; null means unlimited. */
  capacity?: number | null;
  status: CommunityEventStatus;
  registeredCount: number;
  waitlistedCount: number;
  attendedCount: number;
  noShowCount: number;
  /** Free seats under the cap; null when unlimited. */
  seatsRemaining?: number | null;
  myRegistrationId?: string | null;
  myRegistrationStatus?: CommunityRegistrationStatus | null;
  createdAt: string;
  updatedAt: string;
}

export interface CommunityEventRegistration {
  id: string;
  eventId: string;
  userId: string;
  userName: string;
  status: CommunityRegistrationStatus;
  /** 1-based waitlist place; null unless waitlisted. */
  waitlistPosition?: number | null;
  registeredAt: string;
  cancelledAt?: string | null;
  attendanceMarkedBy?: string | null;
  attendanceMarkedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CommunityStatusCount {
  status: string;
  count: number;
}

export interface CommunityCategoryCount {
  category: CommunityThreadCategory;
  count: number;
}

export interface CommunitySummary {
  totalThreads: number;
  threadsByStatus: CommunityStatusCount[];
  threadsByCategory: CommunityCategoryCount[];
  totalReplies: number;
  hiddenReplyCount: number;
  totalEvents: number;
  eventsByStatus: CommunityStatusCount[];
  upcomingEventCount: number;
  registrationsByStatus: CommunityStatusCount[];
  generatedAt: string;
}

/** Retail sales and inventory (phase 8, feature 59,
 * issue #38): per-center books/uniforms/supplies with
 * an append-only stock ledger and counter sales that
 * deduct stock atomically. Backend only; a sale records
 * no payment and creates no invoice or order. */
export type RetailItemCategory =
  | 'book' | 'uniform' | 'supply' | 'other';

export type RetailStockMovementKind =
  | 'receipt' | 'adjustment' | 'sale' | 'cancellation';

export type RetailSaleStatus = 'completed' | 'cancelled';

export interface RetailItem {
  id: string;
  sku: string;
  name: string;
  category: RetailItemCategory;
  /** Whole VND. */
  unitPriceVnd: number;
  stockQuantity: number;
  reorderThreshold: number;
  /** Stock at or below the reorder threshold. */
  lowStock: boolean;
  active: boolean;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RetailStockMovement {
  id: string;
  itemId: string;
  /** Set for sale/cancellation rows only. */
  saleId?: string | null;
  kind: RetailStockMovementKind;
  delta: number;
  quantityAfter: number;
  reason?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RetailSaleLine {
  id: string;
  itemId: string;
  sku: string;
  name: string;
  /** Snapshot at sale time, whole VND. */
  unitPriceVnd: number;
  quantity: number;
  lineTotalVnd: number;
}

export interface RetailSale {
  id: string;
  studentUserId?: string | null;
  studentName?: string | null;
  buyerName?: string | null;
  status: RetailSaleStatus;
  /** Server-computed total, whole VND. */
  totalVnd: number;
  totalQuantity: number;
  lines: RetailSaleLine[];
  note?: string | null;
  cancelledAt?: string | null;
  cancelledBy?: string | null;
  cancelReason?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RetailCategorySummary {
  category: RetailItemCategory;
  itemCount: number;
  stockQuantity: number;
  stockValueVnd: number;
}

export interface RetailSummary {
  totalItems: number;
  activeItemCount: number;
  inactiveItemCount: number;
  totalStockQuantity: number;
  /** Stock valued at current unit prices, whole VND. */
  stockValueVnd: number;
  lowStockCount: number;
  /** Lowest-stock items first, at most 20. */
  lowStockItems: RetailItem[];
  byCategory: RetailCategorySummary[];
  completedSaleCount: number;
  cancelledSaleCount: number;
  /** Completed sales only, whole VND. */
  salesTotalVnd: number;
  soldQuantity: number;
  generatedAt: string;
}

/** Student cards and access control (phase 3,
 * feature 60): per-center cards for a STUDENT and an
 * append-only entry/exit log by card code, granted or
 * denied with a reason. Backend only; an access event
 * is not class attendance. */
export type StudentCardStatus =
  | 'active' | 'suspended' | 'lost' | 'replaced';

export type AccessDirection = 'entry' | 'exit';

export type AccessResult = 'granted' | 'denied';

export type AccessReason =
  | 'granted' | 'unknown_card' | 'card_suspended'
  | 'card_lost' | 'card_replaced' | 'card_expired'
  | 'card_not_yet_valid';

export interface StudentCard {
  id: string;
  studentUserId: string;
  studentName?: string | null;
  cardCode: string;
  status: StudentCardStatus;
  /** Issued date YYYY-MM-DD. */
  issuedOn: string;
  /** Expiry date YYYY-MM-DD, null for no expiry. */
  expiresOn?: string | null;
  /** Past the expiry date in Asia/Ho_Chi_Minh. */
  expired: boolean;
  replacedByCardId?: string | null;
  accessEventCount: number;
  lastAccessAt?: string | null;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface AccessEvent {
  id: string;
  /** Null only for an unknown card code. */
  cardId?: string | null;
  studentUserId?: string | null;
  studentName?: string | null;
  /** Code as presented, stored upper-cased. */
  cardCode: string;
  direction: AccessDirection;
  result: AccessResult;
  reason: AccessReason;
  gateLabel?: string | null;
  occurredAt: string;
  createdAt: string;
  updatedAt: string;
}

export interface StudentCardStatusCount {
  status: StudentCardStatus;
  count: number;
}

export interface AccessSummary {
  /** Today in Asia/Ho_Chi_Minh, YYYY-MM-DD. */
  date: string;
  totalCards: number;
  byStatus: StudentCardStatusCount[];
  expiredActiveCount: number;
  studentsWithActiveCard: number;
  todayGrantedEntries: number;
  todayGrantedExits: number;
  todayDenied: number;
  todayUnknownCard: number;
  totalAccessEvents: number;
  generatedAt: string;
}

/** AI tutor by curriculum (phase 4, feature 62):
 * tutor sessions answered locally and extractively
 * from the center's own published lessons, courses,
 * subjects and visible library documents, quoted
 * verbatim with citations. No external AI provider
 * is called; an unmatched question is `no_answer`
 * with a fixed refusal, never an invented answer. */
export type AiTutorSessionStatus = 'active' | 'closed';

export type AiTutorAnswerStatus = 'answered' | 'no_answer';

export type AiTutorFeedback = 'helpful' | 'not_helpful';

export type AiTutorSourceType =
  | 'lesson' | 'course' | 'subject' | 'document';

export interface AiTutorSession {
  id: string;
  ownerUserId: string;
  ownerName?: string | null;
  courseId?: string | null;
  courseName?: string | null;
  title: string;
  status: AiTutorSessionStatus;
  questionCount: number;
  answeredCount: number;
  noAnswerCount: number;
  lastQuestionAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface AiTutorCitation {
  /** 1-based rank inside the answer. */
  rank: number;
  sourceType: AiTutorSourceType;
  sourceId: string;
  sourceTitle: string;
  /** Verbatim excerpt of the source at answer time. */
  excerpt: string;
  /** Keyword confidence of this source, 0-100. */
  scorePercent: number;
}

export interface AiTutorExchange {
  id: string;
  sessionId: string;
  question: string;
  answer: string;
  answerStatus: AiTutorAnswerStatus;
  /** Best source keyword confidence, 0-100. */
  confidencePercent: number;
  feedback?: AiTutorFeedback | null;
  feedbackAt?: string | null;
  /** Cited sources; empty exactly when `no_answer`. */
  citations: AiTutorCitation[];
  createdAt: string;
  updatedAt: string;
}

export interface AiTutorSummary {
  /** Today in Asia/Ho_Chi_Minh, YYYY-MM-DD. */
  date: string;
  totalSessions: number;
  activeSessions: number;
  closedSessions: number;
  distinctOwners: number;
  totalQuestions: number;
  answeredQuestions: number;
  noAnswerQuestions: number;
  /** Answered over total questions, 0-100. */
  answerRatePercent: number;
  helpfulCount: number;
  notHelpfulCount: number;
  todayQuestions: number;
  generatedAt: string;
}

/** Equipment and lab room management (phase 6, feature 47). */
export type EquipmentCategory =
  | 'computer' | 'projector' | 'audio' | 'network'
  | 'furniture' | 'lab_kit' | 'other';

export type EquipmentStatus =
  | 'available' | 'in_use' | 'maintenance' | 'broken' | 'retired';

export type EquipmentReturnCondition =
  | 'good' | 'worn' | 'damaged' | 'broken';

export interface EquipmentItem {
  id: string;
  campusId: string;
  campusName: string;
  roomId?: string | null;
  roomName?: string | null;
  code: string;
  name: string;
  category: EquipmentCategory;
  serialNumber?: string | null;
  status: EquipmentStatus;
  conditionNote?: string | null;
  purchasedAt?: string | null;
  warrantyUntil?: string | null;
  onLoan: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface EquipmentLoan {
  id: string;
  equipmentId: string;
  equipmentCode: string;
  equipmentName: string;
  borrowerUserId: string;
  borrowerName: string;
  purpose?: string | null;
  borrowedAt: string;
  dueAt: string;
  returnedAt?: string | null;
  returnCondition?: EquipmentReturnCondition | null;
  overdue: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface EquipmentSummary {
  total: number;
  available: number;
  inUse: number;
  maintenance: number;
  broken: number;
  retired: number;
  openLoans: number;
  overdueLoans: number;
}

/** Grade appeals (phase 7, feature 44). */
export type GradeAppealTargetType =
  | 'assignment_submission' | 'quiz_attempt';

export type GradeAppealStatus =
  | 'pending' | 'adjusted' | 'upheld' | 'withdrawn';

export interface GradeAppeal {
  id: string;
  targetType: GradeAppealTargetType;
  targetId: string;
  targetTitle: string;
  classId: string;
  classCode: string;
  className: string;
  studentId: string;
  studentName: string;
  reason: string;
  status: GradeAppealStatus;
  originalScore: number;
  maxScore: number;
  currentScore?: number | null;
  decidedScore?: number | null;
  decisionReason?: string | null;
  decidedByName?: string | null;
  decidedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface EligibleGradeAppealTarget {
  targetType: GradeAppealTargetType;
  targetId: string;
  targetTitle: string;
  classCode: string;
  className: string;
  score: number;
  maxScore: number;
  publishedAt: string;
  appealDeadlineAt: string;
  hasPendingAppeal: boolean;
}

export interface CreateGradeAppealRequest {
  targetType: GradeAppealTargetType;
  targetId: string;
  reason: string;
}

export interface DecideGradeAppealRequest {
  decision: 'adjusted' | 'upheld';
  newScore?: number;
  decisionReason: string;
}

/** Teacher-class matching (phase 3, feature 65). */
export type TeacherProficiencyLevel =
  | 'beginner' | 'intermediate' | 'advanced' | 'expert';

export type TeacherAssignmentRole = 'teacher' | 'assistant';

export interface TeacherCompetency {
  id: string;
  teacherId: string;
  teacherName: string;
  subjectId: string;
  subjectCode: string;
  subjectName: string;
  proficiencyLevel: TeacherProficiencyLevel;
  yearsExperience?: number | null;
  maxWeeklySessions: number;
  maxWeeklyHours: number;
  preferredCampusId?: string | null;
  preferredCampusName?: string | null;
  note?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertTeacherCompetencyRequest {
  teacherId: string;
  subjectId: string;
  proficiencyLevel: TeacherProficiencyLevel;
  yearsExperience?: number;
  maxWeeklySessions?: number;
  maxWeeklyHours?: number;
  preferredCampusId?: string;
  note?: string;
}

export interface MatchableClass {
  id: string;
  code: string;
  name: string;
  status: 'planned' | 'ongoing';
  courseId: string;
  courseCode: string;
  courseName: string;
  subjectId: string;
  subjectCode: string;
  subjectName: string;
  campusId: string;
  campusName: string;
  teacherId?: string | null;
  teacherName?: string | null;
  assistantId?: string | null;
  assistantName?: string | null;
  capacity: number;
  startDate: string;
  endDate?: string | null;
  futureSessionCount: number;
  enrolledCount: number;
}

export interface TeacherScoreBreakdown {
  competency: number;
  availability: number;
  load: number;
  campusPreference: number;
  priorExperience: number;
}

export interface TeacherScoreReason {
  code: string;
  points: number;
  maxPoints: number;
  detail: string;
}

export interface MatchingCandidate {
  userId: string;
  fullName: string;
  role: TeacherAssignmentRole;
  score: number;
  breakdown: TeacherScoreBreakdown;
  reasons: TeacherScoreReason[];
  eligible: boolean;
  exclusionReasons: string[];
  competencyLevel?: TeacherProficiencyLevel | null;
  maxWeeklySessions: number;
  maxWeeklyHours: number;
  currentWeeklySessions: number;
  currentWeeklyMinutes: number;
  availabilityCoveredSessions: number;
  targetSessionCount: number;
  priorSameCourseClasses: number;
  priorSameSubjectClasses: number;
  preferredCampusMatch?: boolean | null;
}

export interface AssignTeacherRequest {
  userId: string;
  role: TeacherAssignmentRole;
  note?: string;
}

export interface MatchingAssignment {
  id: string;
  classId: string;
  classCode: string;
  className: string;
  userId: string;
  userName: string;
  assignmentRole: TeacherAssignmentRole;
  previousUserId?: string | null;
  previousUserName?: string | null;
  score: number;
  scoreBreakdown: TeacherScoreBreakdown;
  note?: string | null;
  assignedByName?: string | null;
  createdAt: string;
}

export interface OverloadedTeacher {
  userId: string;
  fullName: string;
  role: TeacherAssignmentRole;
  currentWeeklySessions: number;
  maxWeeklySessions: number;
  currentWeeklyMinutes: number;
  maxWeeklyHours: number;
}

export interface MatchingSummary {
  matchableClasses: number;
  classesWithoutTeacher: number;
  classesWithoutAssistant: number;
  totalTeachers: number;
  totalAssistants: number;
  teachersWithCompetency: number;
  overloadedTeachers: number;
  assignmentsLast30Days: number;
  unassignedClasses: MatchableClass[];
  overloaded: OverloadedTeacher[];
}

/** Data migration and reconciliation (phase 2, feature 85). */
export type DataMigrationBatchStatus =
  | 'draft' | 'in_progress' | 'parallel_run'
  | 'signed_off' | 'rolled_back' | 'cancelled';

export type DataMigrationDatasetCode =
  | 'students' | 'teachers' | 'classes' | 'enrollments'
  | 'subjects' | 'courses' | 'invoices' | 'other';

export type DataMigrationLineStatus =
  | 'matched' | 'unresolved' | 'accepted';

export type DataMigrationMinuteKind =
  | 'parallel_run' | 'sign_off' | 'rollback' | 'note';

export type DataMigrationMinuteOutcome =
  | 'passed' | 'failed' | 'not_applicable';

export interface DataMigrationBatch {
  id: string;
  code: string;
  name: string;
  sourceSystem: string;
  status: DataMigrationBatchStatus;
  plannedCutoverDate?: string | null;
  note?: string | null;
  startedAt?: string | null;
  parallelRunStartedAt?: string | null;
  signedOffByName?: string | null;
  signedOffAt?: string | null;
  rolledBackByName?: string | null;
  rolledBackAt?: string | null;
  rollbackReason?: string | null;
  createdByName?: string | null;
  lineCount: number;
  unresolvedDiscrepancies: number;
  acceptedDiscrepancies: number;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertDataMigrationBatchRequest {
  code: string;
  name: string;
  sourceSystem: string;
  plannedCutoverDate?: string;
  note?: string;
}

export interface DataMigrationReconciliationLine {
  id: string;
  batchId: string;
  datasetCode: DataMigrationDatasetCode;
  sourceCount: number;
  targetCount: number;
  discrepancy: number;
  status: DataMigrationLineStatus;
  acceptedDiscrepancy: boolean;
  explanation?: string | null;
  updatedByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertDataMigrationLineRequest {
  datasetCode: DataMigrationDatasetCode;
  sourceCount: number;
  targetCount: number;
  acceptedDiscrepancy?: boolean;
  explanation?: string;
}

export interface DataMigrationMinute {
  id: string;
  batchId: string;
  kind: DataMigrationMinuteKind;
  title: string;
  content: string;
  outcome: DataMigrationMinuteOutcome;
  createdByName?: string | null;
  createdAt: string;
}

export interface CreateDataMigrationMinuteRequest {
  kind: 'parallel_run' | 'note';
  title: string;
  content: string;
  outcome?: DataMigrationMinuteOutcome;
}

export interface DataMigrationSummary {
  total: number;
  draft: number;
  inProgress: number;
  parallelRun: number;
  signedOff: number;
  rolledBack: number;
  cancelled: number;
  unresolvedDiscrepancies: number;
}

/** Release management and rollback (phase 9, feature 87). */
export type ReleaseStatus =
  | 'draft' | 'in_review' | 'approved'
  | 'released' | 'rolled_back' | 'cancelled';

export type ReleaseEnvironment =
  | 'production' | 'staging' | 'desktop' | 'mobile' | 'other';

export type ReleaseCheckCode =
  | 'tests' | 'backup' | 'migration' | 'security_review'
  | 'smoke_test' | 'documentation' | 'rollback_plan' | 'other';

export type ReleaseCheckStatus =
  | 'pending' | 'passed' | 'failed' | 'waived';

export type ReleaseMinuteKind =
  | 'review' | 'approval' | 'release' | 'rollback' | 'note';

export type ReleaseMinuteOutcome =
  | 'passed' | 'failed' | 'not_applicable';

export interface ReleaseRecord {
  id: string;
  code: string;
  versionLabel: string;
  title: string;
  environment: ReleaseEnvironment;
  status: ReleaseStatus;
  plannedReleaseDate?: string | null;
  previousVersionLabel?: string | null;
  rollbackPlan?: string | null;
  note?: string | null;
  submittedAt?: string | null;
  approvedByName?: string | null;
  approvedAt?: string | null;
  releasedByName?: string | null;
  releasedAt?: string | null;
  rolledBackByName?: string | null;
  rolledBackAt?: string | null;
  rollbackReason?: string | null;
  createdByName?: string | null;
  checkCount: number;
  passedChecks: number;
  blockingChecks: number;
  waivedChecks: number;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertReleaseRequest {
  code: string;
  versionLabel: string;
  title: string;
  environment?: ReleaseEnvironment;
  plannedReleaseDate?: string;
  previousVersionLabel?: string;
  rollbackPlan?: string;
  note?: string;
}

export interface ReleaseGateCheck {
  id: string;
  releaseId: string;
  checkCode: ReleaseCheckCode;
  status: ReleaseCheckStatus;
  evidenceNote?: string | null;
  explanation?: string | null;
  updatedByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertReleaseCheckRequest {
  checkCode: ReleaseCheckCode;
  status: ReleaseCheckStatus;
  evidenceNote?: string;
  explanation?: string;
}

export interface ReleaseMinute {
  id: string;
  releaseId: string;
  kind: ReleaseMinuteKind;
  title: string;
  content: string;
  outcome: ReleaseMinuteOutcome;
  createdByName?: string | null;
  createdAt: string;
}

export interface CreateReleaseMinuteRequest {
  kind: 'review' | 'note';
  title: string;
  content: string;
  outcome?: ReleaseMinuteOutcome;
}

export interface ReleaseSummary {
  total: number;
  draft: number;
  inReview: number;
  approved: number;
  released: number;
  rolledBack: number;
  cancelled: number;
  blockingChecks: number;
}

/** Consultation and trial-lesson appointments (phase 5, feature 74). */
export type AppointmentKind = 'consultation' | 'trial_lesson';

export type AppointmentChannel = 'in_person' | 'online' | 'phone';

export type AppointmentStatus =
  | 'scheduled' | 'confirmed' | 'completed'
  | 'no_show' | 'cancelled';

export type AppointmentOutcome =
  | 'enrolled' | 'follow_up' | 'not_interested' | 'other';

export interface ConsultationAppointment {
  id: string;
  leadId?: string | null;
  leadContactName?: string | null;
  campusId?: string | null;
  campusName?: string | null;
  staffUserId: string;
  staffName?: string | null;
  kind: AppointmentKind;
  channel: AppointmentChannel;
  contactName: string;
  phone?: string | null;
  email?: string | null;
  learnerName?: string | null;
  interestText?: string | null;
  locationNote?: string | null;
  note?: string | null;
  scheduledStart: string;
  scheduledEnd: string;
  status: AppointmentStatus;
  outcome?: AppointmentOutcome | null;
  outcomeNote?: string | null;
  cancelReason?: string | null;
  rescheduleCount: number;
  confirmedAt?: string | null;
  completedAt?: string | null;
  cancelledAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertAppointmentRequest {
  leadId?: string;
  campusId?: string;
  staffUserId: string;
  kind?: AppointmentKind;
  channel?: AppointmentChannel;
  contactName: string;
  phone?: string;
  email?: string;
  learnerName?: string;
  interestText?: string;
  locationNote?: string;
  note?: string;
  scheduledStart: string;
  scheduledEnd: string;
}

export interface AppointmentSummary {
  total: number;
  scheduled: number;
  confirmed: number;
  completed: number;
  noShow: number;
  cancelled: number;
  upcoming: number;
  overdue: number;
}

/** Careers and alumni (phase 9, feature 46). */
export type AlumniStatus = 'active' | 'inactive' | 'opted_out';

export type JobPostingStatus = 'draft' | 'published' | 'closed';

export type EmploymentType =
  | 'full_time' | 'part_time' | 'internship'
  | 'freelance' | 'contract';

export type ExperienceLevel =
  | 'entry' | 'junior' | 'mid' | 'senior' | 'any';

export type JobApplicationStatus =
  | 'applied' | 'screening' | 'interview' | 'offer'
  | 'hired' | 'rejected' | 'withdrawn';

export interface AlumniProfile {
  id: string;
  userId?: string | null;
  userName?: string | null;
  courseId?: string | null;
  courseName?: string | null;
  fullName: string;
  email?: string | null;
  phone?: string | null;
  graduationYear?: number | null;
  currentCompany?: string | null;
  currentTitle?: string | null;
  industry?: string | null;
  city?: string | null;
  status: AlumniStatus;
  contactConsent: boolean;
  note?: string | null;
  applicationCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertAlumniRequest {
  userId?: string;
  courseId?: string;
  fullName: string;
  email?: string;
  phone?: string;
  graduationYear?: number;
  currentCompany?: string;
  currentTitle?: string;
  industry?: string;
  city?: string;
  status?: AlumniStatus;
  contactConsent?: boolean;
  note?: string;
}

export interface JobPosting {
  id: string;
  employerName: string;
  title: string;
  description: string;
  location?: string | null;
  employmentType: EmploymentType;
  experienceLevel: ExperienceLevel;
  salaryMinVnd?: number | null;
  salaryMaxVnd?: number | null;
  openings: number;
  applicationDeadline?: string | null;
  contactEmail?: string | null;
  applicationUrl?: string | null;
  status: JobPostingStatus;
  publishedAt?: string | null;
  closedAt?: string | null;
  applicationCount: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertJobRequest {
  employerName: string;
  title: string;
  description: string;
  location?: string;
  employmentType?: EmploymentType;
  experienceLevel?: ExperienceLevel;
  salaryMinVnd?: number;
  salaryMaxVnd?: number;
  openings?: number;
  applicationDeadline?: string;
  contactEmail?: string;
  applicationUrl?: string;
}

export interface JobApplication {
  id: string;
  jobId: string;
  jobTitle?: string | null;
  employerName?: string | null;
  alumniId?: string | null;
  applicantUserId?: string | null;
  applicantName: string;
  applicantEmail?: string | null;
  coverNote?: string | null;
  status: JobApplicationStatus;
  statusNote?: string | null;
  decidedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CareersSummary {
  alumniTotal: number;
  alumniActive: number;
  alumniEmployed: number;
  jobsDraft: number;
  jobsPublished: number;
  jobsClosed: number;
  jobsClosingSoon: number;
  applicationsTotal: number;
  applicationsOpen: number;
  applicationsHired: number;
}

/**
 * Digital competency portfolio (phase 7, feature 71):
 * learner entries published inside the center and
 * teacher endorsements. No file storage, no public
 * link.
 */
export type PortfolioCategory =
  | 'skill' | 'project' | 'achievement' | 'language' | 'other';

export type PortfolioProficiencyLevel =
  | 'beginner' | 'intermediate' | 'advanced' | 'expert';

export type PortfolioEntryStatus = 'draft' | 'published' | 'archived';

export interface PortfolioEntry {
  id: string;
  studentId: string;
  studentName?: string | null;
  courseId?: string | null;
  courseName?: string | null;
  category: PortfolioCategory;
  title: string;
  description?: string | null;
  proficiencyLevel?: PortfolioProficiencyLevel | null;
  evidenceUrl?: string | null;
  occurredOn?: string | null;
  status: PortfolioEntryStatus;
  publishedAt?: string | null;
  archivedAt?: string | null;
  endorsementCount: number;
  createdAt: string;
  updatedAt: string;
}

export interface UpsertPortfolioEntryRequest {
  courseId?: string;
  category?: PortfolioCategory;
  title: string;
  description?: string;
  proficiencyLevel?: PortfolioProficiencyLevel;
  evidenceUrl?: string;
  occurredOn?: string;
}

export interface PortfolioEndorsement {
  id: string;
  entryId: string;
  endorserId: string;
  endorserName?: string | null;
  note?: string | null;
  createdAt: string;
}

export interface PortfolioSummary {
  entriesTotal: number;
  entriesDraft: number;
  entriesPublished: number;
  entriesArchived: number;
  endorsementsTotal: number;
  studentsWithPublished: number;
  skillCount: number;
  projectCount: number;
  achievementCount: number;
  languageCount: number;
  otherCount: number;
}

/**
 * Operations forecast (phase 9, feature 66):
 * deterministic monthly forecasts over existing
 * center data with actual-value comparison. No AI
 * provider, no external service.
 */
export type ForecastMetric =
  | 'new_enrollments'
  | 'active_students'
  | 'collected_revenue'
  | 'attendance_rate';

export type ForecastMethod = 'linear_trend' | 'moving_average';

export type ForecastRunStatus = 'completed' | 'archived';

export interface ForecastRun {
  id: string;
  metric: ForecastMetric;
  method: ForecastMethod;
  historyMonths: number;
  horizonMonths: number;
  status: ForecastRunStatus;
  sampleCount: number;
  slope: number;
  intercept: number;
  rSquared?: number | null;
  mapePercent?: number | null;
  note?: string | null;
  forecastPointCount: number;
  actualizedPointCount: number;
  createdByName?: string | null;
  archivedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface ForecastPoint {
  id: string;
  kind: 'history' | 'forecast';
  periodStart: string;
  sequence: number;
  value: number;
  lowerBound?: number | null;
  upperBound?: number | null;
  actualValue?: number | null;
}

export interface ForecastRunDetail extends ForecastRun {
  points: ForecastPoint[];
}

export interface CreateForecastRunRequest {
  metric: ForecastMetric;
  method?: ForecastMethod;
  historyMonths?: number;
  horizonMonths?: number;
  note?: string;
}

export interface ForecastSummary {
  runsTotal: number;
  runsCompleted: number;
  runsArchived: number;
  newEnrollmentsRuns: number;
  activeStudentsRuns: number;
  collectedRevenueRuns: number;
  attendanceRateRuns: number;
  averageMapePercent?: number | null;
  latestRunAt?: string | null;
}

/**
 * Bulk printing (phase 9, feature 72): per-center
 * print batches per document type with one item
 * per recipient, shared paper settings, a queue
 * lifecycle and per-item outcomes. No document
 * rendering, no file storage, no printer link.
 */
export type PrintDocumentType =
  | 'certificate'
  | 'student_card'
  | 'receipt'
  | 'report_card'
  | 'contract'
  | 'attendance_sheet'
  | 'exam_paper'
  | 'custom';

export type PrintBatchStatus =
  | 'draft'
  | 'queued'
  | 'printing'
  | 'completed'
  | 'failed'
  | 'cancelled';

export type PrintItemStatus =
  | 'pending'
  | 'printed'
  | 'failed'
  | 'skipped';

export interface PrintBatch {
  id: string;
  title: string;
  documentType: PrintDocumentType;
  paperSize: string;
  orientation: string;
  colorMode: string;
  duplex: boolean;
  copiesPerItem: number;
  priority: string;
  status: PrintBatchStatus;
  note?: string | null;
  itemCount: number;
  printedCount: number;
  failedCount: number;
  skippedCount: number;
  totalPages: number;
  createdByName?: string | null;
  queuedAt?: string | null;
  startedAt?: string | null;
  finishedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface PrintBatchItem {
  id: string;
  sequence: number;
  recipientName: string;
  referenceCode?: string | null;
  pageCount: number;
  status: PrintItemStatus;
  note?: string | null;
  printedAt?: string | null;
}

export interface PrintBatchDetail extends PrintBatch {
  items: PrintBatchItem[];
}

export interface PrintItemRequest {
  recipientName: string;
  referenceCode?: string;
  pageCount?: number;
  note?: string;
}

export interface CreatePrintBatchRequest {
  title: string;
  documentType: PrintDocumentType;
  paperSize?: string;
  orientation?: string;
  colorMode?: string;
  duplex?: boolean;
  copiesPerItem?: number;
  priority?: string;
  note?: string;
  items: PrintItemRequest[];
}

export interface PrintSummary {
  batchesTotal: number;
  batchesDraft: number;
  batchesQueued: number;
  batchesPrinting: number;
  batchesCompleted: number;
  batchesFailed: number;
  batchesCancelled: number;
  itemsTotal: number;
  itemsPrinted: number;
  pagesTotal: number;
  latestBatchAt?: string | null;
}

/**
 * Student care services (phase 9, feature 77):
 * per-center school-bus routes with passenger
 * rosters and boarding/alighting outcomes,
 * boarding meal and nap records per student per
 * day, and medical records followed until
 * resolved or referred. No vehicle tracking, no
 * fee charging, no guardian notification, no
 * medical file storage.
 */
export type TransportDirection =
  | 'pickup'
  | 'dropoff'
  | 'round_trip';

export type TransportRouteStatus =
  | 'draft'
  | 'active'
  | 'suspended'
  | 'archived';

export type TransportPassengerStatus =
  | 'registered'
  | 'boarded'
  | 'dropped'
  | 'absent'
  | 'cancelled';

export interface TransportRoute {
  id: string;
  name: string;
  direction: TransportDirection;
  vehiclePlate?: string | null;
  driverName?: string | null;
  driverPhone?: string | null;
  capacity: number;
  departureTime?: string | null;
  status: TransportRouteStatus;
  note?: string | null;
  passengerCount: number;
  boardedCount: number;
  droppedCount: number;
  absentCount: number;
  createdByName?: string | null;
  activatedAt?: string | null;
  archivedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface TransportPassenger {
  id: string;
  sequence: number;
  studentName: string;
  studentCode?: string | null;
  pickupPoint: string;
  guardianPhone?: string | null;
  status: TransportPassengerStatus;
  note?: string | null;
  boardedAt?: string | null;
  droppedAt?: string | null;
}

export interface TransportRouteDetail extends TransportRoute {
  passengers: TransportPassenger[];
}

export interface PassengerRequest {
  studentName: string;
  studentCode?: string;
  pickupPoint: string;
  guardianPhone?: string;
  note?: string;
}

export interface CreateRouteRequest {
  name: string;
  direction?: TransportDirection;
  vehiclePlate?: string;
  driverName?: string;
  driverPhone?: string;
  capacity?: number;
  departureTime?: string;
  note?: string;
  passengers?: PassengerRequest[];
}

export type BoardingMealType =
  | 'lunch'
  | 'snack'
  | 'lunch_and_snack'
  | 'none';

export type BoardingRecordStatus =
  | 'registered'
  | 'present'
  | 'absent'
  | 'completed'
  | 'cancelled';

export interface BoardingRecord {
  id: string;
  studentName: string;
  studentCode?: string | null;
  serviceDate: string;
  mealType: BoardingMealType;
  nap: boolean;
  dietaryNote?: string | null;
  status: BoardingRecordStatus;
  note?: string | null;
  checkedInAt?: string | null;
  checkedOutAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateBoardingRequest {
  studentName: string;
  studentCode?: string;
  serviceDate: string;
  mealType?: BoardingMealType;
  nap?: boolean;
  dietaryNote?: string;
  note?: string;
}

export type MedicalRecordType =
  | 'health_check'
  | 'vaccination'
  | 'medication'
  | 'illness'
  | 'injury'
  | 'other';

export type MedicalSeverity =
  | 'low'
  | 'medium'
  | 'high'
  | 'critical';

export type MedicalRecordStatus =
  | 'open'
  | 'monitoring'
  | 'referred'
  | 'resolved';

export interface MedicalRecord {
  id: string;
  studentName: string;
  studentCode?: string | null;
  recordType: MedicalRecordType;
  severity: MedicalSeverity;
  occurredOn: string;
  summary: string;
  actionTaken?: string | null;
  guardianNotified: boolean;
  followUpDate?: string | null;
  status: MedicalRecordStatus;
  resolvedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateMedicalRequest {
  studentName: string;
  studentCode?: string;
  recordType: MedicalRecordType;
  severity?: MedicalSeverity;
  occurredOn: string;
  summary: string;
  actionTaken?: string;
  guardianNotified?: boolean;
  followUpDate?: string;
}

export interface StudentCareSummary {
  routesTotal: number;
  routesActive: number;
  routesSuspended: number;
  passengersTotal: number;
  passengersBoarded: number;
  boardingToday: number;
  boardingPresent: number;
  medicalOpen: number;
  medicalMonitoring: number;
  medicalReferred: number;
  medicalSevereOpen: number;
  latestRecordAt?: string | null;
}

/**
 * Feature flags, A/B assignment and status page
 * (phase 9, feature 81): per-center flags with
 * rollout and treatment percentages, deterministic
 * bucket evaluation and status incidents. No
 * external flag service, no public status page.
 */
export type FeatureFlagStatus =
  | 'draft'
  | 'active'
  | 'paused'
  | 'archived';

export interface FeatureFlag {
  id: string;
  flagKey: string;
  name: string;
  description?: string | null;
  status: FeatureFlagStatus;
  rolloutPercent: number;
  treatmentPercent: number;
  createdByName?: string | null;
  activatedAt?: string | null;
  archivedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface FeatureFlagRequest {
  flagKey?: string;
  name: string;
  description?: string;
  rolloutPercent?: number;
  treatmentPercent?: number;
}

export type FlagVariant = 'off' | 'control' | 'treatment';

export interface FlagEvaluation {
  flagKey: string;
  status: FeatureFlagStatus;
  enabled: boolean;
  variant: FlagVariant;
  rolloutPercent: number;
  treatmentPercent: number;
  bucketBasisPoints: number;
  variantBucketBasisPoints: number;
}

export interface FeatureFlagSummary {
  flagsTotal: number;
  flagsDraft: number;
  flagsActive: number;
  flagsPaused: number;
  flagsArchived: number;
  incidentsOpen: number;
  incidentsOpenMinor: number;
  incidentsOpenMajor: number;
  incidentsOpenCritical: number;
  incidentsResolved: number;
  latestIncidentAt?: string | null;
}

export type OverallStatus = 'operational' | 'degraded' | 'outage';

export interface StatusPage extends FeatureFlagSummary {
  overallStatus: OverallStatus;
}

export type StatusIncidentSeverity = 'minor' | 'major' | 'critical';

export type StatusIncidentStatus =
  | 'investigating'
  | 'identified'
  | 'monitoring'
  | 'resolved';

export interface StatusIncident {
  id: string;
  title: string;
  message?: string | null;
  severity: StatusIncidentSeverity;
  status: StatusIncidentStatus;
  createdByName?: string | null;
  startedAt: string;
  resolvedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

/**
 * Offline/PWA, multilingual and accessibility
 * foundation (feature 80): per-center PWA and
 * offline-shell settings, per-user locale and
 * accessibility preferences, and an idempotent
 * offline sync batch registry (counts only, never
 * queued payloads).
 */
export type ClientLocale = 'vi' | 'en';

export interface ClientSettings {
  isConfigured: boolean;
  pwaEnabled: boolean;
  offlineCacheEnabled: boolean;
  defaultLocale: ClientLocale;
  allowEnglish: boolean;
  cacheTtlHours: number;
  maxOfflineQueueItems: number;
  accessibilityStatement?: string | null;
  updatedByName?: string | null;
  updatedAt?: string | null;
}

export interface ClientSettingsRequest {
  pwaEnabled?: boolean;
  offlineCacheEnabled?: boolean;
  defaultLocale?: ClientLocale;
  allowEnglish?: boolean;
  cacheTtlHours?: number;
  maxOfflineQueueItems?: number;
  accessibilityStatement?: string;
}

export interface ClientPreferences {
  isConfigured: boolean;
  locale: ClientLocale;
  textScalePercent: number;
  reducedMotion: boolean;
  highContrast: boolean;
  offlineEnabled: boolean;
  updatedAt?: string | null;
}

export interface ClientPreferencesRequest {
  locale?: ClientLocale;
  textScalePercent?: number;
  reducedMotion?: boolean;
  highContrast?: boolean;
  offlineEnabled?: boolean;
}

export type OfflineSyncPlatform = 'web' | 'desktop' | 'mobile';

export type OfflineSyncBatchStatus =
  | 'received'
  | 'in_progress'
  | 'completed'
  | 'completed_with_errors'
  | 'failed';

export interface OfflineSyncBatch {
  id: string;
  clientBatchId: string;
  platform: OfflineSyncPlatform;
  deviceLabel?: string | null;
  appVersion?: string | null;
  queuedCount: number;
  appliedCount: number;
  failedCount: number;
  status: OfflineSyncBatchStatus;
  userName?: string | null;
  completedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RegisterSyncBatchRequest {
  clientBatchId: string;
  platform?: OfflineSyncPlatform;
  deviceLabel?: string;
  appVersion?: string;
  queuedCount: number;
}

export interface SyncBatchOutcomeRequest {
  appliedCount: number;
  failedCount: number;
}

/**
 * Public API keys and outbound webhooks (phase 9,
 * feature 49): per-center API keys stored as
 * SHA-256 hashes with a fixed scope allowlist and
 * shown-once secrets, HTTPS webhook endpoints
 * subscribed to a fixed event catalog, and a
 * signed delivery queue with recorded attempt
 * outcomes. No outbound HTTP call is made and no
 * domain event is emitted automatically yet.
 */
export type ApiKeyScope =
  | 'center:read'
  | 'students:read'
  | 'classes:read'
  | 'enrollments:read'
  | 'billing:read';

export type ApiKeyStatus = 'active' | 'revoked' | 'expired';

export interface ApiKey {
  id: string;
  name: string;
  keyPrefix: string;
  scopes: ApiKeyScope[];
  status: ApiKeyStatus;
  expiresAt?: string | null;
  revokedAt?: string | null;
  lastUsedAt?: string | null;
  usageCount: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateApiKeyRequest {
  name: string;
  scopes: ApiKeyScope[];
  expiresInDays?: number;
}

/** The issued key with its full secret, shown once. */
export interface IssuedApiKey {
  apiKey: ApiKey;
  secret: string;
}

export type WebhookEventType =
  | 'student.created'
  | 'enrollment.created'
  | 'payment.received'
  | 'class.session_completed'
  | 'certificate.issued'
  | 'test.ping';

export type WebhookEndpointStatus = 'active' | 'paused';

export interface WebhookEndpoint {
  id: string;
  name: string;
  url: string;
  events: WebhookEventType[];
  status: WebhookEndpointStatus;
  deliveriesTotal: number;
  deliveriesQueued: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateWebhookEndpointRequest {
  name: string;
  url: string;
  events: WebhookEventType[];
}

/** The registered endpoint with its signing secret, shown once. */
export interface RegisteredWebhookEndpoint {
  endpoint: WebhookEndpoint;
  secret: string;
}

export type WebhookDeliveryStatus =
  | 'queued'
  | 'delivered'
  | 'failed'
  | 'cancelled';

export interface WebhookDelivery {
  id: string;
  endpointId: string;
  endpointName?: string | null;
  eventType: WebhookEventType;
  payload: Record<string, unknown>;
  signature: string;
  status: WebhookDeliveryStatus;
  attemptCount: number;
  lastStatusCode?: number | null;
  lastError?: string | null;
  deliveredAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface EnqueueWebhookDeliveryRequest {
  endpointId: string;
  eventType: WebhookEventType;
  payload: Record<string, unknown>;
}

export interface RecordDeliveryAttemptRequest {
  outcome: 'delivered' | 'failed';
  statusCode?: number;
  error?: string;
}

export interface PublicApiSummary {
  keysTotal: number;
  keysActive: number;
  keysRevoked: number;
  keysExpired: number;
  keyUsageTotal: number;
  endpointsTotal: number;
  endpointsActive: number;
  endpointsPaused: number;
  deliveriesTotal: number;
  deliveriesQueued: number;
  deliveriesDelivered: number;
  deliveriesFailed: number;
  deliveriesCancelled: number;
  latestDeliveryAt?: string | null;
}

export interface PublicPing {
  centerId: string;
  scopes: ApiKeyScope[];
}

export interface PublicCenterProfile {
  id: string;
  name: string;
  slug: string;
  status: string;
}

/**
 * Referral and loyalty points (feature 68):
 * per-center program settings, referral codes,
 * a pending/qualified/rewarded referral
 * lifecycle awarding points to both members, a
 * points ledger with balances, and a redemption
 * registry. Points are never applied to a real
 * invoice by this slice.
 */
export interface LoyaltySettings {
  isConfigured: boolean;
  enabled: boolean;
  referrerPoints: number;
  refereePoints: number;
  pointValueVnd: number;
  minRedeemPoints: number;
  maxRedeemPoints: number;
  pointsExpiryDays?: number | null;
  monthlyReferralCap: number;
  updatedAt?: string | null;
}

export interface UpdateLoyaltySettingsRequest {
  enabled?: boolean;
  referrerPoints?: number;
  refereePoints?: number;
  pointValueVnd?: number;
  minRedeemPoints?: number;
  maxRedeemPoints?: number;
  pointsExpiryDays?: number | null;
  monthlyReferralCap?: number;
}

export type ReferralCodeStatus = 'active' | 'paused' | 'revoked';

export interface ReferralCode {
  id: string;
  ownerName: string;
  ownerCode?: string | null;
  code: string;
  status: ReferralCodeStatus;
  maxUses?: number | null;
  usageCount: number;
  referralsTotal: number;
  referralsRewarded: number;
  expiresAt?: string | null;
  revokedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateReferralCodeRequest {
  ownerName: string;
  ownerCode?: string;
  code?: string;
  maxUses?: number;
  expiresInDays?: number;
}

export type ReferralStatus =
  | 'pending'
  | 'qualified'
  | 'rewarded'
  | 'rejected'
  | 'cancelled';

export interface Referral {
  id: string;
  codeId: string;
  code?: string | null;
  referrerName: string;
  referrerCode?: string | null;
  refereeName: string;
  refereeCode?: string | null;
  status: ReferralStatus;
  referrerPoints: number;
  refereePoints: number;
  note?: string | null;
  qualifiedAt?: string | null;
  rewardedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateReferralRequest {
  codeId: string;
  refereeName: string;
  refereeCode?: string;
  note?: string;
}

export interface PointAccount {
  id: string;
  memberName: string;
  memberCode?: string | null;
  balance: number;
  lifetimeEarned: number;
  lifetimeRedeemed: number;
  pendingRedemptionPoints: number;
  createdAt: string;
  updatedAt: string;
}

export type PointEntryType = 'earn' | 'redeem' | 'adjust' | 'expire';

export interface PointEntry {
  id: string;
  accountId: string;
  memberName: string;
  memberCode?: string | null;
  entryType: PointEntryType;
  points: number;
  balanceAfter: number;
  sourceType: 'referral' | 'manual' | 'redemption';
  sourceId?: string | null;
  reason?: string | null;
  expiresAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
}

export interface AdjustPointsRequest {
  memberName: string;
  memberCode?: string;
  points: number;
  reason: string;
}

export type PointRedemptionStatus =
  | 'requested'
  | 'approved'
  | 'applied'
  | 'rejected'
  | 'cancelled';

export interface PointRedemption {
  id: string;
  accountId: string;
  memberName: string;
  memberCode?: string | null;
  points: number;
  valueVnd: number;
  status: PointRedemptionStatus;
  note?: string | null;
  decidedAt?: string | null;
  appliedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreatePointRedemptionRequest {
  memberName: string;
  memberCode?: string;
  points: number;
  note?: string;
}

export interface LoyaltySummary {
  codesTotal: number;
  codesActive: number;
  referralsTotal: number;
  referralsPending: number;
  referralsQualified: number;
  referralsRewarded: number;
  referralsRejected: number;
  referralsCancelled: number;
  accountsTotal: number;
  pointsOutstanding: number;
  pointsEarnedTotal: number;
  pointsRedeemedTotal: number;
  redemptionsTotal: number;
  redemptionsRequested: number;
  redemptionsApproved: number;
  redemptionsApplied: number;
  redeemedValueVnd: number;
  latestReferralAt?: string | null;
}

/**
 * Multi-center / multi-brand registry
 * (feature 50): several brand profiles per
 * center with display fields and one default,
 * registered hostnames unique platform-wide
 * with a verification lifecycle and one primary
 * per brand, message templates with a
 * placeholder allowlist and one default per
 * brand and kind, plus a public hostname
 * resolve endpoint. No domain is bought, no
 * DNS record is checked and no template is
 * rendered or sent by this slice.
 */
export type BrandStatus = 'draft' | 'active' | 'archived';

export interface BrandProfile {
  id: string;
  name: string;
  slug: string;
  displayName: string;
  tagline?: string | null;
  primaryColor: string;
  accentColor: string;
  logoUrl?: string | null;
  logoText?: string | null;
  faviconUrl?: string | null;
  contactEmail?: string | null;
  contactPhone?: string | null;
  status: BrandStatus;
  isDefault: boolean;
  domainsTotal: number;
  domainsActive: number;
  templatesTotal: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface BrandProfileRequest {
  name: string;
  slug?: string;
  displayName?: string;
  tagline?: string;
  primaryColor?: string;
  accentColor?: string;
  logoUrl?: string;
  logoText?: string;
  faviconUrl?: string;
  contactEmail?: string;
  contactPhone?: string;
}

export type BrandDomainKind = 'subdomain' | 'custom_domain';
export type BrandDomainStatus =
  | 'pending_verification'
  | 'verified'
  | 'active'
  | 'disabled';

export interface BrandDomain {
  id: string;
  brandId: string;
  brandSlug?: string | null;
  hostname: string;
  kind: BrandDomainKind;
  status: BrandDomainStatus;
  verificationCode: string;
  isPrimary: boolean;
  verifiedAt?: string | null;
  activatedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateBrandDomainRequest {
  brandId: string;
  hostname: string;
  kind?: BrandDomainKind;
}

export type BrandTemplateKind = 'email' | 'certificate' | 'invoice' | 'receipt';
export type BrandTemplateStatus = 'draft' | 'active' | 'archived';

export interface BrandTemplate {
  id: string;
  brandId: string;
  brandSlug?: string | null;
  kind: BrandTemplateKind;
  name: string;
  subject?: string | null;
  body: string;
  status: BrandTemplateStatus;
  isDefault: boolean;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface BrandTemplateRequest {
  brandId: string;
  kind: BrandTemplateKind;
  name: string;
  subject?: string;
  body: string;
}

export interface BrandingSummary {
  brandsTotal: number;
  brandsDraft: number;
  brandsActive: number;
  brandsArchived: number;
  hasDefaultBrand: boolean;
  domainsTotal: number;
  domainsPending: number;
  domainsVerified: number;
  domainsActive: number;
  domainsDisabled: number;
  templatesTotal: number;
  templatesDraft: number;
  templatesActive: number;
  templatesArchived: number;
  latestBrandAt?: string | null;
}

export interface ResolvedBrand {
  centerSlug: string;
  brandSlug: string;
  displayName: string;
  tagline?: string | null;
  primaryColor: string;
  accentColor: string;
  logoUrl?: string | null;
  logoText?: string | null;
  faviconUrl?: string | null;
  contactEmail?: string | null;
  contactPhone?: string | null;
  hostname: string;
}

/**
 * Automatic schedule planning (feature 64): a
 * deterministic in-center solver over week
 * plans and demands. Applying an approved plan
 * only stamps the registry; it never writes
 * real class sessions in this slice.
 */
export type SchedulePlanStatus =
  | 'draft'
  | 'solved'
  | 'approved'
  | 'applied'
  | 'archived';

export interface SchedulePlan {
  id: string;
  name: string;
  weekStart: string;
  status: SchedulePlanStatus;
  workingDays: string;
  dayStartMinute: number;
  dayEndMinute: number;
  slotMinutes: number;
  weightPreferredDay: number;
  weightRoomFit: number;
  weightTeacherBalance: number;
  weightSpread: number;
  qualityScoreBp?: number | null;
  placedSessions: number;
  unplacedSessions: number;
  demandsTotal: number;
  conflictsTotal: number;
  solvedAt?: string | null;
  approvedAt?: string | null;
  appliedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SchedulePlanRequest {
  name: string;
  weekStart: string;
  workingDays?: string;
  dayStartMinute?: number;
  dayEndMinute?: number;
  slotMinutes?: number;
  weightPreferredDay?: number;
  weightRoomFit?: number;
  weightTeacherBalance?: number;
  weightSpread?: number;
}

export interface ScheduleDemand {
  id: string;
  planId: string;
  classLabel: string;
  subjectLabel?: string | null;
  teacherLabel: string;
  teacherId?: string | null;
  sessionsPerWeek: number;
  durationMinutes: number;
  groupSize: number;
  preferredDays?: string | null;
  preferredStartMinute?: number | null;
  roomType?: string | null;
  priority: number;
  placedSessions: number;
  createdAt: string;
  updatedAt: string;
}

export interface ScheduleDemandRequest {
  classLabel: string;
  subjectLabel?: string;
  teacherLabel: string;
  teacherId?: string;
  sessionsPerWeek?: number;
  durationMinutes?: number;
  groupSize?: number;
  preferredDays?: string;
  preferredStartMinute?: number;
  roomType?: string;
  priority?: number;
}

export interface SchedulePlacement {
  id: string;
  planId: string;
  demandId: string;
  classLabel: string;
  teacherLabel: string;
  weekday: number;
  startMinute: number;
  endMinute: number;
  roomId?: string | null;
  roomLabel: string;
  roomCapacity: number;
  cost: number;
  createdAt: string;
}

export type ScheduleConflictKind =
  | 'no_room_capacity'
  | 'no_room_type'
  | 'no_slot_available';

export interface ScheduleConflict {
  id: string;
  planId: string;
  demandId?: string | null;
  classLabel?: string | null;
  teacherLabel?: string | null;
  kind: ScheduleConflictKind;
  missingSessions: number;
  createdAt: string;
}

export interface AutoSchedulingSummary {
  plansTotal: number;
  plansDraft: number;
  plansSolved: number;
  plansApproved: number;
  plansApplied: number;
  plansArchived: number;
  demandsTotal: number;
  placementsTotal: number;
  conflictsTotal: number;
  roomsActive: number;
  latestPlanAt?: string | null;
}

// Account sharing protection and watermark
// (feature 67): per-center policy, anomaly
// cases, enforcement actions and watermark
// preview. Applying an action only stamps the
// registry; no account is locked by this slice.
export interface AccountProtectionSettings {
  isConfigured: boolean;
  enabled: boolean;
  maxMobileDevices: number;
  maxTabletDevices: number;
  maxPcDevices: number;
  maxConcurrentSessions: number;
  anomalyWindowHours: number;
  anomalyThreshold: number;
  enforcementMode: string;
  watermarkEnabled: boolean;
  watermarkShowName: boolean;
  watermarkShowCode: boolean;
  watermarkOpacityPercent: number;
  watermarkPattern: string;
  updatedAt?: string | null;
}

export interface WatermarkPreview {
  enabled: boolean;
  opacityPercent: number;
  pattern: string;
  lines: string[];
}

export interface SharingEvent {
  id: string;
  memberLabel: string;
  memberCode?: string | null;
  userId?: string | null;
  kind: string;
  severity: string;
  deviceType?: string | null;
  observedCount: number;
  thresholdCount: number;
  riskScore: number;
  status: string;
  note?: string | null;
  actionsTotal: number;
  detectedAt: string;
  reviewedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface EvaluationResult {
  riskScore: number;
  severity: string;
  isAnomalous: boolean;
  suggestedAction: string;
  reasons: string[];
  event?: SharingEvent | null;
}

export interface EnforcementAction {
  id: string;
  eventId?: string | null;
  memberLabel: string;
  memberCode?: string | null;
  userId?: string | null;
  action: string;
  status: string;
  reason?: string | null;
  appliedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface AccountProtectionSummary {
  eventsTotal: number;
  eventsOpen: number;
  eventsReviewing: number;
  eventsConfirmed: number;
  eventsDismissed: number;
  eventsHighSeverityOpen: number;
  actionsTotal: number;
  actionsRecorded: number;
  actionsApplied: number;
  latestEventAt?: string | null;
}

// Campus map and directions (feature 76):
// per-center map points on campuses and rooms,
// routes between points and the directions
// lookup. No paid map API is called; the
// external link is a plain reference URL.
export interface CampusMapPoint {
  id: string;
  campusId: string;
  campusName?: string | null;
  roomId?: string | null;
  roomName?: string | null;
  code: string;
  name: string;
  kind: string;
  latitude?: number | null;
  longitude?: number | null;
  address?: string | null;
  floorLabel?: string | null;
  opensAt?: string | null;
  closesAt?: string | null;
  openingDays?: string | null;
  directionsNote?: string | null;
  externalMapUrl?: string | null;
  isPublic: boolean;
  sortOrder: number;
  status: string;
  routesTotal: number;
  publishedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CampusRoute {
  id: string;
  fromPointId: string;
  fromPointName?: string | null;
  toPointId: string;
  toPointName?: string | null;
  title: string;
  mode: string;
  distanceMeters?: number | null;
  durationMinutes?: number | null;
  steps?: string | null;
  status: string;
  publishedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CampusDirections {
  route: CampusRoute;
  isReversed: boolean;
  fromPoint: CampusMapPoint;
  toPoint: CampusMapPoint;
}

export interface ExternalMapLink {
  pointId: string;
  url: string;
  source: string;
}

export interface CampusMapSummary {
  pointsTotal: number;
  pointsPublished: number;
  pointsDraft: number;
  pointsArchived: number;
  pointsPublic: number;
  pointsWithCoordinates: number;
  routesTotal: number;
  routesPublished: number;
  campusesWithPoints: number;
  latestPointAt?: string | null;
}

// Observability registry (feature 83):
// per-center metric definitions with
// warn/critical thresholds, samples recorded
// through the API and alert incidents that
// breaching samples open or dedupe into. No
// external observability service is called
// and no alert is sent anywhere.
export interface ObservabilityMetric {
  id: string;
  slug: string;
  name: string;
  description?: string | null;
  kind: string;
  unit?: string | null;
  warnThreshold?: number | null;
  criticalThreshold?: number | null;
  direction: string;
  enabled: boolean;
  samplesTotal: number;
  liveIncidents: number;
  latestValue?: number | null;
  latestSampleAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface ObservabilitySample {
  id: string;
  metricId: string;
  metricSlug?: string | null;
  value: number;
  source: string;
  recordedAt: string;
  recordedByName?: string | null;
  createdAt: string;
}

export interface ObservabilityIncident {
  id: string;
  metricId: string;
  metricSlug?: string | null;
  metricName?: string | null;
  severity: string;
  status: string;
  breachCount: number;
  firstValue: number;
  lastValue: number;
  openedAt: string;
  lastBreachedAt: string;
  acknowledgedAt?: string | null;
  acknowledgedByName?: string | null;
  resolvedAt?: string | null;
  resolvedByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RecordedObservabilitySample {
  sample: ObservabilitySample;
  incident?: ObservabilityIncident | null;
  incidentCreated: boolean;
}

export interface ObservabilitySummary {
  metricsTotal: number;
  metricsEnabled: number;
  metricsDisabled: number;
  samplesTotal: number;
  incidentsOpen: number;
  incidentsAcknowledged: number;
  incidentsResolved: number;
  incidentsCriticalLive: number;
  latestSampleAt?: string | null;
  latestIncidentAt?: string | null;
}

// Performance and load-testing registry
// (feature 82): per-center load test scenarios
// with performance budgets, recorded run
// results with a deterministic budget verdict
// and regression comparison against the
// baseline run. No load is generated and no
// external service is called.
export interface LoadTestScenario {
  id: string;
  slug: string;
  name: string;
  description?: string | null;
  targetKind: string;
  environment: string;
  virtualUsers: number;
  durationSeconds: number;
  rampUpSeconds: number;
  p95BudgetMs: number;
  p99BudgetMs?: number | null;
  maxErrorRateBp: number;
  minThroughputRps?: number | null;
  regressionToleranceBp: number;
  enabled: boolean;
  runsTotal: number;
  runsPassed: number;
  runsFailed: number;
  regressionsTotal: number;
  baselineRunId?: string | null;
  latestVerdict?: string | null;
  latestP95LatencyMs?: number | null;
  latestRunAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface LoadTestRun {
  id: string;
  scenarioId: string;
  scenarioSlug?: string | null;
  scenarioName?: string | null;
  source: string;
  verdict: string;
  isBaseline: boolean;
  baselineRunId?: string | null;
  regression: boolean;
  requestsTotal: number;
  errorsTotal: number;
  errorRateBp: number;
  throughputRps: number;
  avgLatencyMs: number;
  p50LatencyMs: number;
  p95LatencyMs: number;
  p99LatencyMs: number;
  maxLatencyMs: number;
  durationSeconds: number;
  virtualUsers: number;
  commitSha?: string | null;
  p95DeltaBp?: number | null;
  throughputDeltaBp?: number | null;
  errorRateDeltaBp?: number | null;
  recordedAt: string;
  recordedByName?: string | null;
  createdAt: string;
}

export interface PerformanceSummary {
  scenariosTotal: number;
  scenariosEnabled: number;
  scenariosDisabled: number;
  runsTotal: number;
  runsPassed: number;
  runsFailed: number;
  regressionsTotal: number;
  baselinesTotal: number;
  latestRunAt?: string | null;
}

// Legal document signing registry (feature
// 78): per-center legal documents with signing
// parties in sequential order, a
// draft/pending/signed/rejected/expired/
// cancelled lifecycle, signing deadlines and
// file references with SHA-256 hashes. No
// external signature provider is called, no
// notification is sent and no legal validity
// is asserted.
export interface LegalDocument {
  id: string;
  code: string;
  title: string;
  description?: string | null;
  documentKind: string;
  status: string;
  fileReference?: string | null;
  fileHashSha256?: string | null;
  signingDeadline?: string | null;
  overdue: boolean;
  signersTotal: number;
  signersSigned: number;
  signersPending: number;
  sentAt?: string | null;
  completedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface LegalSigner {
  id: string;
  documentId: string;
  documentCode?: string | null;
  documentTitle?: string | null;
  documentStatus?: string | null;
  signerName: string;
  signerRole: string;
  signerEmail?: string | null;
  signingOrder: number;
  status: string;
  signedAt?: string | null;
  signatureReference?: string | null;
  rejectionReason?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface LegalSigningSummary {
  documentsTotal: number;
  documentsDraft: number;
  documentsPending: number;
  documentsSigned: number;
  documentsRejected: number;
  documentsExpired: number;
  documentsCancelled: number;
  documentsOverdue: number;
  signersTotal: number;
  signersPending: number;
  signersSigned: number;
  signersRejected: number;
}

// Call center and consultation recording
// registry (feature 73): per-center inbound
// and outbound consultation call logs with a
// logged/follow_up/closed lifecycle, callback
// times, phone numbers kept only as last four
// digits plus a hash, and recording references
// with SHA-256 hashes and retention purge. No
// telephone exchange is connected, no call is
// placed, no message is sent and no recording
// file is stored.
export interface CallLog {
  id: string;
  leadId?: string | null;
  leadContactName?: string | null;
  appointmentId?: string | null;
  direction: string;
  purpose: string;
  contactName?: string | null;
  phoneLast4: string;
  phoneMasked: string;
  staffUserId: string;
  staffName?: string | null;
  startedAt: string;
  durationSeconds: number;
  outcome: string;
  status: string;
  callbackAt?: string | null;
  callbackOverdue: boolean;
  note?: string | null;
  recordingsTotal: number;
  recordingsActive: number;
  closedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

// Document OCR registry (feature 75):
// per-center scanned identity and credential
// documents with OCR runs (queued/processing/
// completed/failed/reviewed) and extracted
// fields awaiting staff review (approved/
// corrected/rejected). Only the file reference
// and its SHA-256 hash are registered; no OCR
// engine runs, no file is stored and no data
// leaves the center. Sensitive values are
// masked in list reads (valueMasked).
export interface OcrDocument {
  id: string;
  code: string;
  title: string;
  description?: string | null;
  documentKind: string;
  status: string;
  fileReference: string;
  fileHashSha256: string;
  runsTotal: number;
  runsActive: number;
  runsReviewed: number;
  fieldsPending: number;
  archivedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CallRecording {
  id: string;
  callLogId: string;
  callDirection?: string | null;
  callStatus?: string | null;
  callStartedAt?: string | null;
  recordingReference?: string | null;
  recordingHashSha256: string;
  durationSeconds?: number | null;
  retentionUntil: string;
  retentionDue: boolean;
  status: string;
  purgedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface OcrRun {
  id: string;
  documentId: string;
  documentCode?: string | null;
  documentTitle?: string | null;
  documentKind?: string | null;
  documentStatus?: string | null;
  engineLabel: string;
  status: string;
  failureReason?: string | null;
  fieldsTotal: number;
  fieldsPending: number;
  fieldsApproved: number;
  fieldsCorrected: number;
  fieldsRejected: number;
  averageConfidencePercent?: number | null;
  startedAt?: string | null;
  completedAt?: string | null;
  reviewedAt?: string | null;
  reviewedByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CallCenterSummary {
  callsTotal: number;
  callsInbound: number;
  callsOutbound: number;
  callsLogged: number;
  callsFollowUp: number;
  callsClosed: number;
  callbacksOverdue: number;
  durationSecondsTotal: number;
  recordingsTotal: number;
  recordingsActive: number;
  recordingsPurged: number;
  recordingsRetentionDue: number;
}

export interface OcrField {
  id: string;
  runId: string;
  documentId?: string | null;
  documentCode?: string | null;
  documentTitle?: string | null;
  runStatus?: string | null;
  engineLabel?: string | null;
  fieldName: string;
  extractedValue: string;
  correctedValue?: string | null;
  valueMasked: boolean;
  confidencePercent?: number | null;
  isSensitive: boolean;
  status: string;
  reviewNote?: string | null;
  reviewedAt?: string | null;
  reviewedByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface DocumentOcrSummary {
  documentsTotal: number;
  documentsRegistered: number;
  documentsArchived: number;
  runsTotal: number;
  runsQueued: number;
  runsProcessing: number;
  runsCompleted: number;
  runsFailed: number;
  runsReviewed: number;
  fieldsTotal: number;
  fieldsPending: number;
  fieldsApproved: number;
  fieldsCorrected: number;
  fieldsRejected: number;
  fieldsSensitivePending: number;
  averageConfidencePercent?: number | null;
}

// Notification channel configuration,
// routing and internal test registry
// (feature 35): per-center Zalo OA/SMS/email
// channel configurations with a
// draft/ready/disabled lifecycle, a
// configuration reference name (never a
// secret value), quiet hours and message
// limits; routing rules by notification
// category; internal dry-run test records
// against the existing outbox. No provider
// is called and nothing is sent externally.
export interface NotificationChannelConfig {
  id: string;
  code: string;
  displayName: string;
  channelKind: string;
  status: string;
  senderLabel?: string | null;
  configReference?: string | null;
  quietHoursStart?: string | null;
  quietHoursEnd?: string | null;
  dailyMessageLimit?: number | null;
  perMinuteLimit?: number | null;
  description?: string | null;
  routesTotal: number;
  routesEnabled: number;
  testRunsTotal: number;
  lastTestedAt?: string | null;
  lastTestOutcome?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface NotificationChannelRoute {
  id: string;
  channelConfigId: string;
  channelCode?: string | null;
  channelDisplayName?: string | null;
  channelKind: string;
  channelStatus?: string | null;
  category: string;
  priority: number;
  isEnabled: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface NotificationChannelTestRun {
  id: string;
  channelConfigId: string;
  channelCode?: string | null;
  channelDisplayName?: string | null;
  channelKind: string;
  outboxId?: string | null;
  category: string;
  outcome: string;
  reasonCodes: string[];
  quietHoursActive: boolean;
  dailyOutboxCount: number;
  perMinuteOutboxCount: number;
  evaluatedAt: string;
  createdByName?: string | null;
  createdAt: string;
}

export interface NotificationChannelsSummary {
  channelsTotal: number;
  channelsDraft: number;
  channelsReady: number;
  channelsDisabled: number;
  channelsZaloOaReady: number;
  channelsSmsReady: number;
  channelsEmailReady: number;
  routesTotal: number;
  routesEnabled: number;
  testRunsTotal: number;
  testRunsPassed: number;
  testRunsBlocked: number;
  outboxQueued: number;
}

// Operations assistant suggestion ledger
// (feature 51): per-center deterministic
// rules over the center own data, suggestions
// raised by rule runs or proposed by hand,
// and a pending/approved/rejected/applied
// lifecycle where applied only records a
// change made by hand in the owning module.
// No external AI provider is called and
// nothing is applied automatically.
export interface OperationsAssistantRule {
  id: string;
  code: string;
  displayName: string;
  ruleKind: string;
  isEnabled: boolean;
  thresholdPercent?: number | null;
  thresholdCount?: number | null;
  windowDays?: number | null;
  priority: string;
  description?: string | null;
  suggestionsTotal: number;
  suggestionsPending: number;
  lastRunAt?: string | null;
  lastSuggestionsCreated?: number | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

// Franchise partner and white-label
// registry (feature 79): per-center
// franchise partners with a prospect /
// negotiating / active / suspended /
// terminated lifecycle, white-label brand
// packages (display name, colors, logo
// reference, unverified domain reference,
// draft / active) and an operational
// readiness checklist. No fee or contract
// term is stored, no domain is resolved and
// no tenant is created.
export interface FranchisePartner {
  id: string;
  code: string;
  organizationName: string;
  regionLabel?: string | null;
  description?: string | null;
  status: string;
  statusChangedAt?: string | null;
  packagesTotal: number;
  packagesActive: number;
  checklistTotal: number;
  checklistRequiredTotal: number;
  checklistRequiredDone: number;
  checklistBlocked: number;
  checklistOverdueOpen: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface FranchiseWhiteLabelPackage {
  id: string;
  partnerId: string;
  partnerCode?: string | null;
  partnerOrganizationName?: string | null;
  partnerStatus?: string | null;
  code: string;
  displayName: string;
  tagline?: string | null;
  primaryColor: string;
  accentColor: string;
  logoReference?: string | null;
  domainReference?: string | null;
  status: string;
  activatedAt?: string | null;
  checklistTotal: number;
  checklistDone: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface OperationsAssistantSuggestion {
  id: string;
  ruleId?: string | null;
  ruleCode?: string | null;
  ruleDisplayName?: string | null;
  source: string;
  kind: string;
  title: string;
  detail?: string | null;
  priority: string;
  status: string;
  subjectKind: string;
  subjectId?: string | null;
  subjectLabel?: string | null;
  observedValue?: number | null;
  thresholdValue?: number | null;
  metricUnit?: string | null;
  decidedByName?: string | null;
  decidedAt?: string | null;
  rejectionReason?: string | null;
  appliedByName?: string | null;
  appliedAt?: string | null;
  appliedNote?: string | null;
  createdById?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

// Admissions chatbot (feature 69): per-center
// FAQ knowledge base with a
// draft/published/archived lifecycle plus an
// internal conversation ledger
// (open/escalated/closed). Visitor messages
// are matched locally and deterministically
// against the published FAQs; no external AI
// is called, no public widget is exposed,
// nothing is sent outside the system and no
// visitor contact details are collected.
export interface AdmissionsChatbotFaq {
  id: string;
  topic: string;
  question: string;
  answer: string;
  keywords: string[];
  status: string;
  priority: number;
  matchCount: number;
  lastMatchedAt?: string | null;
  publishedAt?: string | null;
  archivedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

// Speaking grading / AI review registry
// (feature 63): per-center speaking rubrics
// with criteria and maximum scores, and
// grading sessions with an optional student
// and class reference, a recording reference
// plus SHA-256 hash (never the recording
// itself), one staff-recorded score and
// comment per criterion, and a draft /
// submitted / reviewed / returned / cancelled
// lifecycle. No speech recognition or
// external AI provider is called.
export interface SpeakingRubric {
  id: string;
  code: string;
  title: string;
  description?: string | null;
  languageCode: string;
  status: string;
  criteriaTotal: number;
  maxTotalScore: number;
  sessionsTotal: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface AdmissionsChatbotConversation {
  id: string;
  channel: string;
  status: string;
  assignedTo?: string | null;
  assignedToName?: string | null;
  messagesTotal: number;
  visitorMessages: number;
  botMessages: number;
  staffMessages: number;
  escalatedAt?: string | null;
  closedAt?: string | null;
  lastMessageAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface OperationsAssistantRun {
  id: string;
  ruleId?: string | null;
  ruleCode?: string | null;
  ruleDisplayName?: string | null;
  rulesEvaluated: number;
  findingsTotal: number;
  suggestionsCreated: number;
  suggestionsSkipped: number;
  evaluatedAt: string;
  createdByName?: string | null;
  createdAt: string;
}

export interface OperationsAssistantSummary {
  rulesTotal: number;
  rulesEnabled: number;
  suggestionsTotal: number;
  suggestionsPending: number;
  suggestionsApproved: number;
  suggestionsRejected: number;
  suggestionsApplied: number;
  suggestionsPendingHighPriority: number;
  runsTotal: number;
  lastRunAt?: string | null;
}

export interface SpeakingCriterion {
  id: string;
  rubricId: string;
  rubricCode?: string | null;
  rubricTitle?: string | null;
  rubricStatus?: string | null;
  name: string;
  description?: string | null;
  maxScore: number;
  sortOrder: number;
  createdAt: string;
  updatedAt: string;
}

export interface SpeakingSession {
  id: string;
  rubricId: string;
  rubricCode?: string | null;
  rubricTitle?: string | null;
  title: string;
  promptText?: string | null;
  studentId?: string | null;
  studentName?: string | null;
  classId?: string | null;
  className?: string | null;
  recordingReference?: string | null;
  recordingHashSha256?: string | null;
  durationSeconds?: number | null;
  status: string;
  overallComment?: string | null;
  returnReason?: string | null;
  criteriaTotal: number;
  scoresTotal: number;
  totalScore: number;
  maxTotalScore: number;
  submittedAt?: string | null;
  reviewedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface FranchiseChecklistItem {
  id: string;
  partnerId: string;
  partnerCode?: string | null;
  partnerOrganizationName?: string | null;
  packageId?: string | null;
  packageCode?: string | null;
  packageDisplayName?: string | null;
  kind: string;
  title: string;
  description?: string | null;
  isRequired: boolean;
  dueDate?: string | null;
  isOverdue: boolean;
  sortOrder: number;
  status: string;
  completedAt?: string | null;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SpeakingScore {
  id: string;
  sessionId: string;
  criterionId: string;
  criterionName?: string | null;
  criterionMaxScore?: number | null;
  criterionSortOrder?: number | null;
  sessionStatus?: string | null;
  score: number;
  comment?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SpeakingReviewSummary {
  rubricsTotal: number;
  rubricsDraft: number;
  rubricsActive: number;
  rubricsDisabled: number;
  criteriaTotal: number;
  sessionsTotal: number;
  sessionsDraft: number;
  sessionsSubmitted: number;
  sessionsReviewed: number;
  sessionsReturned: number;
  sessionsCancelled: number;
  scoresTotal: number;
}

export interface AdmissionsChatbotMessage {
  id: string;
  conversationId: string;
  sequenceNo: number;
  senderKind: string;
  body: string;
  matchedFaqId?: string | null;
  matchedQuestion?: string | null;
  matchScore?: number | null;
  staffUserName?: string | null;
  createdAt: string;
}

export interface AdmissionsChatbotMessageExchange {
  conversation: AdmissionsChatbotConversation;
  message: AdmissionsChatbotMessage;
  botMessage?: AdmissionsChatbotMessage | null;
  escalated: boolean;
}

export interface AdmissionsChatbotSummary {
  faqsTotal: number;
  faqsDraft: number;
  faqsPublished: number;
  faqsArchived: number;
  faqMatchesTotal: number;
  conversationsTotal: number;
  conversationsOpen: number;
  conversationsEscalated: number;
  conversationsClosed: number;
  messagesTotal: number;
  visitorMessages: number;
  botMessages: number;
  staffMessages: number;
  botAnswerRatePercent: number;
}

export interface FranchiseSummary {
  partnersTotal: number;
  partnersProspect: number;
  partnersNegotiating: number;
  partnersActive: number;
  partnersSuspended: number;
  partnersTerminated: number;
  packagesTotal: number;
  packagesDraft: number;
  packagesActive: number;
  checklistTotal: number;
  checklistPending: number;
  checklistInProgress: number;
  checklistDone: number;
  checklistBlocked: number;
  checklistWaived: number;
  checklistRequiredOpen: number;
  checklistOverdueOpen: number;
}

// Security testing and recovery-drill
// registry (feature 84): per-center security
// test campaigns, findings with
// severity-based remediation deadlines and
// overdue tracking, and center-level recovery
// exercises with RTO targets and cadence. No
// penetration test is run and no backup is
// restored.
export interface SecurityTestCampaign {
  id: string;
  slug: string;
  name: string;
  description?: string | null;
  kind: string;
  targetKind: string;
  environment: string;
  status: string;
  criticalSlaDays: number;
  highSlaDays: number;
  mediumSlaDays: number;
  lowSlaDays: number;
  plannedAt?: string | null;
  startedAt?: string | null;
  completedAt?: string | null;
  findingsTotal: number;
  findingsOpen: number;
  findingsOverdue: number;
  findingsResolved: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SecurityFinding {
  id: string;
  campaignId: string;
  campaignSlug?: string | null;
  campaignName?: string | null;
  title: string;
  description?: string | null;
  category: string;
  severity: string;
  status: string;
  slaDays: number;
  discoveredAt: string;
  dueAt: string;
  resolvedAt?: string | null;
  overdue: boolean;
  daysOverdue: number;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface RecoveryDrill {
  id: string;
  slug: string;
  name: string;
  description?: string | null;
  kind: string;
  environment: string;
  status: string;
  rtoTargetMinutes: number;
  cadenceDays: number;
  plannedAt?: string | null;
  completedAt?: string | null;
  actualMinutes?: number | null;
  outcome?: string | null;
  withinRto?: boolean | null;
  nextDueAt?: string | null;
  overdue: boolean;
  createdByName?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface SecurityTestingSummary {
  campaignsTotal: number;
  campaignsPlanned: number;
  campaignsInProgress: number;
  campaignsCompleted: number;
  findingsTotal: number;
  findingsOpen: number;
  findingsInRemediation: number;
  findingsOverdue: number;
  findingsOverdueCriticalHigh: number;
  findingsResolved: number;
  drillsTotal: number;
  drillsPlanned: number;
  drillsOverdue: number;
  drillsPassed: number;
  drillsFailed: number;
  latestDrillAt?: string | null;
  nextDrillDueAt?: string | null;
}

export interface ClientExperienceSummary {
  batchesTotal: number;
  batchesOpen: number;
  batchesCompleted: number;
  batchesCompletedWithErrors: number;
  batchesFailed: number;
  queuedTotal: number;
  appliedTotal: number;
  failedTotal: number;
  preferencesConfigured: number;
  latestBatchAt?: string | null;
}

/**
 * Landing pages and self-built forms (phase 9,
 * feature 70): per-center pages with an immutable
 * slug and a self-defined form, a
 * draft/published/paused/archived lifecycle, public
 * read/submission for published pages without
 * authentication, and a staff lead funnel over the
 * submissions. No public web rendering, no
 * notification, no lead or account creation.
 */
export type LandingPageStatus =
  | 'draft'
  | 'published'
  | 'paused'
  | 'archived';

export type LandingFormFieldType =
  | 'text'
  | 'email'
  | 'phone'
  | 'number'
  | 'textarea'
  | 'select';

export interface LandingFormField {
  key: string;
  label: string;
  type: LandingFormFieldType;
  required: boolean;
  /** Only for select fields. */
  options?: string[];
}

export interface LandingPage {
  id: string;
  slug: string;
  title: string;
  headline?: string | null;
  body?: string | null;
  callToActionLabel?: string | null;
  status: LandingPageStatus;
  formFields: LandingFormField[];
  submissionsCount: number;
  createdByName?: string | null;
  publishedAt?: string | null;
  archivedAt?: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface LandingPageRequest {
  slug?: string;
  title: string;
  headline?: string;
  body?: string;
  callToActionLabel?: string;
  formFields?: LandingFormField[];
}

export interface LandingPageSummary {
  pagesTotal: number;
  pagesDraft: number;
  pagesPublished: number;
  pagesPaused: number;
  pagesArchived: number;
  submissionsTotal: number;
  submissionsNew: number;
  submissionsContacted: number;
  submissionsConverted: number;
  submissionsRejected: number;
  latestSubmissionAt?: string | null;
}

export interface PublicLandingPage {
  centerName: string;
  centerSlug: string;
  slug: string;
  title: string;
  headline?: string | null;
  body?: string | null;
  callToActionLabel?: string | null;
  formFields: LandingFormField[];
  publishedAt?: string | null;
}

export type FormSubmissionStatus =
  | 'new'
  | 'contacted'
  | 'converted'
  | 'rejected';

export interface FormSubmission {
  id: string;
  landingPageId: string;
  pageSlug: string;
  pageTitle: string;
  answers: Record<string, string>;
  status: FormSubmissionStatus;
  createdAt: string;
  updatedAt: string;
}

export interface FormSubmissionReceipt {
  id: string;
  pageSlug: string;
  status: FormSubmissionStatus;
  createdAt: string;
}

/** Online meeting links and calendar feed (phase 6, feature 42). */
export type MeetingProvider =
  | 'zoom' | 'google_meet' | 'microsoft_teams' | 'other';

export interface SessionMeeting {
  id: string;
  classSessionId: string;
  classId: string;
  classCode: string;
  className: string;
  sessionTopic?: string | null;
  startsAt: string;
  endsAt: string;
  provider: MeetingProvider;
  joinUrl: string;
  meetingCode?: string | null;
  passcode?: string | null;
  notes?: string | null;
  updatedAt: string;
}

/** Standardised data import/export (phase 2, feature 36). */
export interface DataExchangeDataset {
  code: string;
  columns: string[];
  importable: boolean;
  maxRows: number;
}

export interface DataExchangeImportRowResult {
  row: number;
  code: string;
  status: 'created' | 'would_create' | 'error';
  errorCode?: string | null;
}

export interface DataExchangeImportResult {
  jobId: string;
  dataset: string;
  dryRun: boolean;
  totalRows: number;
  succeededRows: number;
  failedRows: number;
  results: DataExchangeImportRowResult[];
}

export interface DataExchangeJob {
  id: string;
  kind: 'export' | 'import';
  dataset: string;
  dryRun: boolean;
  totalRows: number;
  succeededRows: number;
  failedRows: number;
  truncated: boolean;
  createdAt: string;
}

/** Generic approval workflow (phase 1, feature 52). */
export type ApprovalRequestType =
  | 'class_transfer' | 'enrollment_deferral' | 'tuition_refund'
  | 'discount' | 'payroll_adjustment' | 'leave_request' | 'other';

export type ApprovalRequestStatus =
  | 'pending' | 'approved' | 'rejected' | 'cancelled';

export interface ApprovalRequest {
  id: string;
  requestType: ApprovalRequestType;
  /** Generic subject id, never resolved by the workflow. */
  subjectId?: string | null;
  title: string;
  description?: string | null;
  /** Non-negative amount in minor units. */
  amountMinor?: number | null;
  requestedBy: string;
  requestedByName: string;
  status: ApprovalRequestStatus;
  decidedBy?: string | null;
  decidedByName?: string | null;
  decidedAt?: string | null;
  decisionNote?: string | null;
  dueAt?: string | null;
  /** Still pending past dueAt. */
  isOverdue: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface ApprovalStatusCount {
  status: ApprovalRequestStatus;
  count: number;
}

export interface ApprovalTypeCount {
  requestType: ApprovalRequestType;
  count: number;
  pending: number;
}

export interface ApprovalRequestSummary {
  total: number;
  /** Pending requests past their due time. */
  overduePending: number;
  /** Zero-filled counts for all four statuses. */
  byStatus: ApprovalStatusCount[];
  /** Zero-filled counts for all seven request types. */
  byType: ApprovalTypeCount[];
  generatedAt: string;
}

/** Business rule configuration registry (phase 1, feature 53). */
export type BusinessRuleCategory =
  | 'attendance' | 'billing' | 'enrollment'
  | 'grading' | 'notification' | 'general';

export type BusinessRuleValueType =
  | 'boolean' | 'integer' | 'decimal' | 'string' | 'json';

export interface BusinessRule {
  id: string;
  /** Snake-case key, unique among the center's live rules. */
  ruleKey: string;
  category: BusinessRuleCategory;
  valueType: BusinessRuleValueType;
  /** Canonical text form of the value; parse per valueType. */
  value: string;
  /** Vietnamese explanation of what the rule controls. */
  description: string;
  isActive: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface BusinessRuleCategoryCount {
  category: BusinessRuleCategory;
  total: number;
  active: number;
  inactive: number;
}

export interface BusinessRuleSummary {
  total: number;
  active: number;
  inactive: number;
  /** Zero-filled counts for all six categories. */
  byCategory: BusinessRuleCategoryCount[];
  generatedAt: string;
}

/** Teacher/TA leave requests (phase 3, feature 37). */
export type LeaveType =
  | 'annual' | 'sick' | 'personal' | 'unpaid' | 'other';

export type LeaveRequestStatus =
  | 'pending' | 'approved' | 'rejected' | 'cancelled';

export interface LeaveRequest {
  id: string;
  requestedBy: string;
  requestedByName: string;
  leaveType: LeaveType;
  /** ISO-8601 leave window start. */
  startsAt: string;
  /** ISO-8601 leave window end (exclusive). */
  endsAt: string;
  reason: string;
  status: LeaveRequestStatus;
  decidedBy: string | null;
  decidedByName: string | null;
  decidedAt: string | null;
  decisionNote: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface LeaveStatusCount {
  status: LeaveRequestStatus;
  count: number;
}

export interface LeaveTypeCount {
  leaveType: LeaveType;
  count: number;
  pending: number;
}

export interface LeaveRequestSummary {
  total: number;
  /** Approved leaves whose window has not ended yet. */
  upcomingApproved: number;
  /** Zero-filled counts for all four statuses. */
  byStatus: LeaveStatusCount[];
  /** Zero-filled counts for all five leave types. */
  byType: LeaveTypeCount[];
  generatedAt: string;
}

/** Document library with versions (phase 4, feature 43). */
export type DocumentCategory =
  | 'policy' | 'curriculum' | 'form'
  | 'guide' | 'announcement' | 'other';

export type DocumentVisibility =
  | 'staff' | 'teachers' | 'students' | 'parents' | 'everyone';

export type LibraryDocumentStatus =
  | 'draft' | 'published' | 'archived';

export interface DocumentVersion {
  id: string;
  versionNumber: number;
  changeNote: string;
  fileName: string | null;
  /** URL or object-storage key; bytes are not served yet. */
  storageRef: string;
  /** Hex digest of the file, when recorded. */
  checksum: string | null;
  contentType: string | null;
  sizeBytes: number | null;
  createdBy: string | null;
  createdByName: string | null;
  createdAt: string;
}

export interface LibraryDocument {
  id: string;
  title: string;
  description: string | null;
  category: DocumentCategory;
  visibility: DocumentVisibility;
  status: LibraryDocumentStatus;
  currentVersion: number;
  publishedAt: string | null;
  archivedAt: string | null;
  createdBy: string | null;
  createdAt: string;
  updatedAt: string;
  /** The current revision's file reference. */
  current: DocumentVersion;
}

export interface LibraryDocumentDetail extends LibraryDocument {
  /** Full version history, newest first. */
  versions: DocumentVersion[];
}

/** Student profile 360 (phase 5, feature 39). */
export type StudentProfileRiskFlag =
  | 'low_attendance' | 'outstanding_tuition' | 'overdue_tuition'
  | 'care_follow_up_overdue' | 'no_active_enrollment';

export type StudentProfileNoteCategory =
  | 'goal' | 'support' | 'risk' | 'achievement' | 'general';

export interface StudentProfileSummary {
  studentId: string;
  fullName: string;
  email: string;
  status: string;
  activeEnrollmentCount: number;
  /** (present + late) / marked, whole percent; null when unmarked. */
  attendanceRatePercent: number | null;
  outstandingAmountVnd: number;
  overdueInvoiceCount: number;
  pinnedNoteCount: number;
  riskFlags: StudentProfileRiskFlag[];
}

export interface StudentProfileGuardian {
  parentUserId: string;
  fullName: string;
  relationship: 'father' | 'mother' | 'guardian' | 'other';
}

export interface StudentProfileEnrollment {
  enrollmentId: string;
  classId: string;
  classCode: string;
  className: string;
  courseCode: string;
  courseName: string;
  status: 'active' | 'deferred' | 'completed' | 'withdrawn';
  enrolledAt: string;
  withdrawnAt: string | null;
}

export interface StudentProfileNote {
  id: string;
  studentId: string;
  category: StudentProfileNoteCategory;
  /** Staff-only working note. */
  note: string;
  pinned: boolean;
  status: 'active' | 'archived';
  archivedAt: string | null;
  createdBy: string | null;
  createdByName: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface StudentProfile360 {
  studentId: string;
  fullName: string;
  email: string;
  status: string;
  createdAt: string;
  guardians: StudentProfileGuardian[];
  enrollments: StudentProfileEnrollment[];
  attendance: {
    present: number;
    absent: number;
    excused: number;
    late: number;
    marked: number;
    ratePercent: number | null;
  };
  assignments: {
    submittedCount: number;
    gradedCount: number;
    lateCount: number;
    averageScore: number | null;
  };
  tuition: {
    invoiceCount: number;
    totalAmountVnd: number;
    paidAmountVnd: number;
    outstandingAmountVnd: number;
    overdueInvoiceCount: number;
    nextDueDate: string | null;
  };
  care: {
    logCount: number;
    lastLogAt: string | null;
    nextFollowUpAt: string | null;
    followUpOverdue: boolean;
  };
  certificates: {
    certificateCode: string;
    status: 'issued' | 'revoked';
    gradeClassification: string | null;
    issuedAt: string;
  }[];
  /** Active staff notes, pinned first. */
  notes: StudentProfileNote[];
  activeNoteCount: number;
  riskFlags: StudentProfileRiskFlag[];
}

export interface CreateStudentProfileNoteRequest {
  category: StudentProfileNoteCategory;
  note: string;
  pinned?: boolean;
}

export interface UpdateStudentProfileNoteRequest {
  category?: StudentProfileNoteCategory;
  note?: string;
  pinned?: boolean;
  status?: 'active' | 'archived';
}

/** Global search & quick actions (phase 1, feature 61). */
export type GlobalSearchType =
  | 'student' | 'parent' | 'staff' | 'class'
  | 'course' | 'subject' | 'assignment' | 'invoice';

export interface GlobalSearchHit {
  id: string;
  type: GlobalSearchType;
  title: string;
  /** Code/status line; email appears masked, managers only. */
  subtitle: string;
  /** In-app navigation path for the caller's role. */
  path: string;
}

export interface GlobalSearchGroup {
  type: GlobalSearchType;
  items: GlobalSearchHit[];
  /** True when the group was truncated at the limit. */
  hasMore: boolean;
}

export interface GlobalSearchResult {
  query: string;
  groups: GlobalSearchGroup[];
  totalReturned: number;
}

export type BackupStatusLevel = 'healthy' | 'warning' | 'critical';

export type BackupStatusReasonCode =
  | 'NO_SUCCESSFUL_BACKUP'
  | 'BACKUP_STALE'
  | 'LATEST_BACKUP_FAILED'
  | 'NO_RESTORE_DRILL'
  | 'RESTORE_DRILL_OVERDUE'
  | 'LATEST_RESTORE_DRILL_FAILED'
  | 'RTO_EXCEEDED';

export interface BackupStatusReason {
  code: BackupStatusReasonCode;
  severity: 'critical' | 'warning';
}

/** Retention evidence; reported, not enforced by the app. */
export interface BackupRetention {
  successfulLast30Days: number;
  monthlyCoverageLast12Months: number;
  dailyRetentionDays: number;
  monthlyRetentionMonths: number;
}

/** Computed backup & DR status over the recorded evidence. */
export interface BackupStatus {
  status: BackupStatusLevel;
  reasons: BackupStatusReason[];
  generatedAt: string;
  rpoHours: number;
  rtoMinutes: number;
  /** Assumed quarterly drill cadence, in days. */
  drillIntervalDays: number;
  latestRun: BackupRun | null;
  latestSuccessfulBackup: BackupRun | null;
  /** Age in hours times 100 (1250 = 12.5 hours). */
  latestBackupAgeHoursX100: number | null;
  latestSuccessfulDrill: RestoreDrill | null;
  /** Drill duration in minutes times 100. */
  latestDrillDurationMinutesX100: number | null;
  daysSinceLatestSuccessfulDrill: number | null;
  retention: BackupRetention;
}

/** Trash domains whose soft-deleted records can be restored. */
export type TrashItemType =
  | 'campus'
  | 'room'
  | 'subject'
  | 'course'
  | 'class'
  | 'question'
  | 'quiz'
  | 'exam-matrix'
  | 'bank-folder'
  | 'bank-tag';

/** One soft-deleted record in the center trash. */
export interface TrashItem {
  type: TrashItemType;
  id: string;
  code: string | null;
  name: string;
  deletedAt: string;
  deletedByName: string | null;
  /** Projected retention expiry; display-only, no auto-purge yet. */
  expiresAt: string;
  isExpired: boolean;
  retentionDays: number;
  /** Text a permanent purge must type back exactly. */
  confirmationText: string;
}

/** Permanent purge confirmation (typed code/name, or id). */
export interface PurgeTrashRequest {
  confirmCode: string;
}

/** Outcome of a restore or a permanent purge. */
export interface TrashActionResult {
  type: TrashItemType;
  id: string;
  code: string | null;
  name: string;
  action: 'restored' | 'purged';
}

/** Role of one member inside a teacher group. */
export type TeacherGroupRole = 'owner' | 'admin' | 'member';

/** One teacher group of the caller's center (feature 96). */
export interface TeacherGroup {
  id: string;
  subjectId: string | null;
  subjectName: string | null;
  name: string;
  description: string | null;
  memberCount: number;
  /** Caller's role in the group, or null when not a member. */
  myRoleInGroup: TeacherGroupRole | null;
  /** Pending invite/join_request of the caller, or null. */
  myPendingRequestKind: 'invite' | 'join_request' | null;
  /** Pending requests; only populated for owners/admins/manager. */
  pendingRequestCount: number;
  createdByName: string | null;
  createdAt: string;
  updatedAt: string;
}

export interface CreateTeacherGroupRequest {
  name: string;
  description?: string | null;
  subjectId?: string | null;
}

export interface UpdateTeacherGroupRequest {
  name?: string;
  description?: string | null;
  subjectId?: string | null;
}

/** One active member of a teacher group. */
export interface TeacherGroupMember {
  id: string;
  userId: string;
  fullName: string;
  email: string;
  roleInGroup: TeacherGroupRole;
  joinedAt: string;
}

export interface UpdateGroupMemberRequest {
  roleInGroup: TeacherGroupRole;
}

export interface InviteToGroupRequest {
  userId: string;
  message?: string | null;
}

export interface JoinGroupRequest {
  message?: string | null;
}

/** One invitation or join request with its lifecycle state. */
export interface TeacherGroupRequest {
  id: string;
  groupId: string;
  groupName: string;
  userId: string;
  userName: string;
  kind: 'invite' | 'join_request';
  status: 'pending' | 'accepted' | 'approved' | 'rejected' | 'declined';
  message: string | null;
  createdByName: string | null;
  decidedByName: string | null;
  decidedAt: string | null;
  createdAt: string;
}

/** One colleague who can be invited or granted class access. */
export interface TeacherCandidate {
  userId: string;
  fullName: string;
  email: string;
  roles: string[];
}

/** In-class access level of a shared teacher. */
export type SharedClassAccessLevel = 'view' | 'grade' | 'admin';

/** One class the caller manages, teaches or is shared into. */
export interface SharedClass {
  classId: string;
  classCode: string;
  className: string;
  classStatus: string;
  courseName: string;
  teacherId: string | null;
  teacherName: string | null;
  myRelation: 'manager' | 'main_teacher' | 'shared';
  /** Access level for a shared teacher, else null. */
  myAccessLevel: SharedClassAccessLevel | null;
  sharedTeacherCount: number;
}

/** One colleague granted in-class access to a shared class. */
export interface SharedClassTeacher {
  id: string;
  userId: string;
  fullName: string;
  email: string;
  accessLevel: SharedClassAccessLevel;
  groupId: string | null;
  groupName: string | null;
  createdAt: string;
  updatedAt: string;
}

/** A shared class with every granted colleague. */
export interface SharedClassDetail extends SharedClass {
  teachers: SharedClassTeacher[];
}

export interface GrantSharedTeacherRequest {
  userId: string;
  accessLevel: SharedClassAccessLevel;
  groupId?: string | null;
}

export interface UpdateSharedTeacherRequest {
  accessLevel: SharedClassAccessLevel;
}

export class ApiClient {
  private readonly baseUrl: string;
  private readonly getAccessToken: () => string | null;
  private readonly refreshSession: () => Promise<boolean>;
  private readonly fetchFn: typeof fetch;
  private refreshInFlight: Promise<boolean> | null = null;

  constructor(options: ApiClientOptions) {
    this.baseUrl = stripTrailingSlashes(options.baseUrl);
    this.getAccessToken = options.getAccessToken;
    this.refreshSession = options.refreshSession;
    this.fetchFn = options.fetchFn ?? ((...args) => fetch(...args));
  }

  async get<T>(path: string): Promise<T> {
    return (await this.request<T>('GET', path)).data;
  }

  async getPage<T>(path: string): Promise<{ items: T[]; meta: PageMeta | null }> {
    const envelope = await this.request<T[]>('GET', path);
    return { items: envelope.data, meta: envelope.meta ?? null };
  }

  /** Paginated payload that is not a bare array (for example a class
   * roster carrying its seat summary next to the page of students). */
  async getWithMeta<T>(path: string): Promise<{ data: T; meta: PageMeta | null }> {
    const envelope = await this.request<T>('GET', path);
    return { data: envelope.data, meta: envelope.meta ?? null };
  }

  async post<T>(
    path: string,
    body?: unknown,
    headers: Record<string, string> = {},
  ): Promise<T> {
    return (await this.request<T>('POST', path, body, false, headers)).data;
  }

  async put<T>(path: string, body?: unknown): Promise<T> {
    return (await this.request<T>('PUT', path, body)).data;
  }

  async delete<T>(path: string): Promise<T> {
    return (await this.request<T>('DELETE', path)).data;
  }

  /**
   * Uploads a raw binary body (voice-note recording) and
   * unwraps the JSON envelope like the other verbs. Extra
   * headers carry metadata the body cannot (for example the
   * measured recording duration).
   */
  async postBinary<T>(
    path: string,
    body: Blob,
    headers: Record<string, string> = {},
  ): Promise<T> {
    const response = await this.rawRequest('POST', path, body, headers);
    const envelope = (await response.json().catch(() => null)) as Envelope<T> | null;
    if (!envelope) {
      throw new ApiClientError(response.status, {
        code: 'INTERNAL_ERROR',
        message: 'Unexpected response from the server.',
      });
    }
    if (envelope.error) {
      throw new ApiClientError(response.status, envelope.error);
    }
    return envelope.data as T;
  }

  /** Downloads a raw binary body (voice-note playback). */
  async getBlob(path: string): Promise<Blob> {
    const response = await this.rawRequest('GET', path);
    if (!response.ok) {
      const envelope = (await response.json().catch(() => null)) as Envelope<null> | null;
      throw new ApiClientError(
        response.status,
        envelope?.error ?? {
          code: 'INTERNAL_ERROR',
          message: 'Unexpected response from the server.',
        },
      );
    }
    return response.blob();
  }

  /**
   * One raw (non-JSON) request with the bearer token and the
   * same single refresh-and-retry on an expired access token
   * as the JSON path. Error envelopes are left for the caller
   * to read, except the expired-token shape this retry keys
   * on, which is peeked from a clone.
   */
  private async rawRequest(
    method: string,
    path: string,
    body?: Blob,
    extraHeaders: Record<string, string> = {},
    retried = false,
  ): Promise<Response> {
    const headers: Record<string, string> = { ...extraHeaders };
    const accessToken = this.getAccessToken();
    if (accessToken) headers.authorization = `Bearer ${accessToken}`;
    if (body) headers['content-type'] = body.type || 'application/octet-stream';
    let response: Response;
    try {
      response = await this.fetchFn(`${this.baseUrl}${path}`, {
        method,
        headers,
        body,
      });
    } catch {
      throw new ApiClientError(0, {
        code: 'NETWORK_ERROR',
        message: 'Network request failed.',
      });
    }
    if (response.status === 401 && accessToken && !retried) {
      const envelope = (await response
        .clone()
        .json()
        .catch(() => null)) as Envelope<null> | null;
      const code = envelope?.error?.code;
      if (code === 'ACCESS_TOKEN_EXPIRED' || code === 'AUTHENTICATION_REQUIRED') {
        if (await this.refreshOnce()) {
          return this.rawRequest(method, path, body, extraHeaders, true);
        }
      }
    }
    return response;
  }

  private async request<T>(
    method: string,
    path: string,
    body?: unknown,
    retried = false,
    extraHeaders: Record<string, string> = {},
  ): Promise<{ data: T; meta?: PageMeta }> {
    const headers: Record<string, string> = {
      accept: 'application/json',
      ...extraHeaders,
    };
    const accessToken = this.getAccessToken();
    if (accessToken) headers.authorization = `Bearer ${accessToken}`;
    if (body !== undefined) headers['content-type'] = 'application/json';

    let response: Response;
    try {
      response = await this.fetchFn(`${this.baseUrl}${path}`, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
      });
    } catch {
      throw new ApiClientError(0, {
        code: 'NETWORK_ERROR',
        message: 'Network request failed.',
      });
    }

    if (response.status === 204) return { data: null as T };

    const envelope = (await response.json().catch(() => null)) as Envelope<T> | null;
    if (!envelope) {
      throw new ApiClientError(response.status, {
        code: 'INTERNAL_ERROR',
        message: 'Unexpected response from the server.',
      });
    }

    if (envelope.error) {
      const expired =
        response.status === 401 &&
        (envelope.error.code === 'ACCESS_TOKEN_EXPIRED' ||
          envelope.error.code === 'AUTHENTICATION_REQUIRED');
      // One refresh + one retry, and never for the refresh call itself.
      if (expired && accessToken && !retried && !path.includes('/auth/refresh')) {
        if (await this.refreshOnce()) {
          return this.request<T>(method, path, body, true, extraHeaders);
        }
      }
      throw new ApiClientError(response.status, envelope.error);
    }

    return { data: envelope.data as T, meta: envelope.meta };
  }

  /** Concurrent 401s share a single refresh round-trip. */
  private refreshOnce(): Promise<boolean> {
    this.refreshInFlight ??= this.refreshSession().finally(() => {
      this.refreshInFlight = null;
    });
    return this.refreshInFlight;
  }
}
