//! Background notification scheduler (phase 9, issue #13):
//! the time-driven half of the automatic triggers. The
//! business-event triggers in [`super::triggers`] fire inside
//! the transaction that caused them; reminders and
//! late-teacher alerts have no causing request, so a Tokio
//! worker scans on an interval and emits through the same
//! delivery path (per-recipient channel preferences,
//! external channels queued in the outbox — never sent to a
//! real provider here — `dedupe_key` idempotency, audit log,
//! WebSocket push after commit).
//!
//! Each scan covers every non-locked center in its own
//! transaction: a failure in one center rolls that center
//! back and is logged, the remaining centers still run, and
//! the worker itself never dies on a scan error. Running
//! several instances is safe for recipients — the dedupe
//! unique index lets exactly one scan insert each
//! (center, recipient, event) copy — although one instance
//! is the expected deployment, like the in-process
//! WebSocket hub.
//!
//! Events:
//!
//! - session reminder: a `scheduled` session of a live class
//!   starting within the configured lead window reminds its
//!   actively enrolled students plus the effective
//!   teacher/assistant (session assignment, else class
//!   assignment), once per recipient per session. A session
//!   created, or a student enrolled, inside the window is
//!   reminded on the next scan; a reschedule after the
//!   reminder does not re-remind (the dedupe key is the
//!   session), so the schedule page stays the source of
//!   truth for the new time.
//! - teacher late alert: a `scheduled` session whose
//!   effective teacher still has no teacher check-in once
//!   the configured threshold after the scheduled start is
//!   reached — the same rule and default threshold (10
//!   minutes) as the coordinator today-board watchdog
//!   (FR-COORD-SHIFT-02) — alerts the center coordinators
//!   (`SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`)
//!   and the teacher themselves, once per recipient per
//!   session. Sessions that started more than
//!   [`LATE_ALERT_LOOKBACK_HOURS`] ago are history, not
//!   alerts, so a worker that was down over a weekend does
//!   not spam stale warnings on Monday; the board flag and
//!   the missing timesheet still surface them.
//! - backup overdue alert: the computed backup/DR status
//!   (FR-BACKUP-01/02, module `backup`) judged from the
//!   recorded registry evidence on every scan; while it is
//!   `warning` or `critical` the center-less platform
//!   operators (system `PLATFORM_ADMIN` role holding
//!   `backup:read`, the same gate as the backup endpoints)
//!   are alerted in the platform scope (null center,
//!   migration 0067), at most once per recipient per status
//!   level per `Asia/Ho_Chi_Minh` day through the dedupe key
//!   `backup-overdue:{status}:{yyyymmdd}`. A healthy status
//!   sends nothing, an escalation from warning to critical
//!   inside one day alerts again under the new level, and a
//!   reason change inside the same level waits for the next
//!   day — the backup page stays the source of truth. This
//!   scan is platform-wide, not per center, and runs in its
//!   own transaction after the center scans; its failure is
//!   logged and counted separately, never starving them.
//! - headcount alert: a `scheduled` session of a live class
//!   with actively enrolled students whose attendance is
//!   still not fully marked once the configured threshold
//!   after the scheduled start is reached (default 15
//!   minutes) alerts the center coordinators plus the
//!   effective teacher/assistant, once per recipient per
//!   session, with the marked/enrolled counts. Fully
//!   marked sessions and classes with no active enrollment
//!   never alert; the same 24-hour lookback bound as the
//!   late alert keeps stale sessions history. The alert is
//!   a snapshot at the threshold: marking the rest later
//!   does not retract it, and the dedupe key stops a
//!   second copy even if attendance is edited afterwards.
//!
//! System events carry no sender: the notification sender
//! and audit actor stay null instead of attributing the
//! alert to a person. Recipients are re-verified as active
//! accounts of the same center inside the transaction by
//! the shared trigger delivery, exactly like the
//! business-event triggers.

use std::collections::HashMap;
use std::time::Duration;

use sqlx::Row;

use crate::app::AppState;
use crate::config::NotificationSchedulerConfig;
use crate::http::ApiError;
use crate::modules::backup::handler::{load_alert_snapshot_tx, BackupAlertSnapshot};
use crate::modules::notifications::handler::Notification;
use crate::modules::notifications::triggers::{self, TriggerBatch, TriggerDelivery};

/// Timezone session times are rendered in. Centers carry no
/// timezone column yet and the product operates in Vietnam,
/// the same assumption as the coordinator board date.
const DISPLAY_TIMEZONE: &str = "Asia/Ho_Chi_Minh";
/// Sessions of one kind handled per center per scan. The cap
/// only guards a pathological schedule; the next scan
/// continues where this one stopped because already
/// reminded sessions insert nothing through the dedupe key.
const MAX_SESSIONS_PER_SCAN: i64 = 500;
/// How far back a missing teacher check-in still raises a
/// late alert. Beyond this the session is history for the
/// board/timesheet surfaces, not a fresh warning.
const LATE_ALERT_LOOKBACK_HOURS: i64 = 24;

/// Outcome of one scan, for logging. Counts are
/// inbox-visible notifications actually inserted (a repeat
/// scan absorbed by the dedupe key inserts and counts
/// nothing); external-only deliveries queue outbox rows
/// without a WebSocket event and are not counted here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchedulerScanReport {
    pub centers_scanned: usize,
    pub centers_failed: usize,
    pub session_reminders: usize,
    pub teacher_late_alerts: usize,
    pub headcount_alerts: usize,
    pub backup_alerts: usize,
    pub platform_scan_failed: bool,
}

/// Starts the scheduler worker when enabled. The first scan
/// runs immediately (a restart should not wait a whole
/// interval to remind about a session starting soon), then
/// every configured interval; a scan that overruns its
/// interval delays the next one instead of bursting to
/// catch up, because every scan is idempotent anyway.
pub fn spawn_notification_scheduler(state: AppState) {
    let settings = state.config.notification_scheduler.clone();
    if !settings.enabled {
        tracing::info!("notification scheduler disabled by configuration");
        return;
    }
    tracing::info!(
        interval_seconds = settings.interval_seconds,
        reminder_lead_minutes = settings.reminder_lead_minutes,
        teacher_late_threshold_minutes = settings.teacher_late_threshold_minutes,
        headcount_threshold_minutes = settings.headcount_threshold_minutes,
        backup_alert_enabled = settings.backup_alert_enabled,
        "starting notification scheduler"
    );
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(settings.interval_seconds));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            match run_scheduler_scan(&state).await {
                Ok(report) => {
                    if report.session_reminders > 0
                        || report.teacher_late_alerts > 0
                        || report.headcount_alerts > 0
                        || report.backup_alerts > 0
                        || report.centers_failed > 0
                        || report.platform_scan_failed
                    {
                        tracing::info!(?report, "notification scheduler scan finished");
                    }
                }
                Err(error) => {
                    // Only listing the centers can fail the
                    // whole scan; per-center failures are
                    // counted in the report instead. Either
                    // way the worker stays alive for the
                    // next tick.
                    tracing::error!(
                        error_code = error.code,
                        "notification scheduler scan failed"
                    );
                }
            }
        }
    });
}

/// One full scan over every non-locked center. Each center
/// runs in its own transaction and its WebSocket events are
/// published only after that center commits.
pub async fn run_scheduler_scan(state: &AppState) -> Result<SchedulerScanReport, ApiError> {
    let settings = &state.config.notification_scheduler;
    let center_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id::text FROM centers \
         WHERE status IN ('trial', 'active') \
         ORDER BY created_at, id",
    )
    .fetch_all(&state.pool)
    .await?;
    let mut report = SchedulerScanReport::default();
    for center_id in &center_ids {
        match scan_center(state, center_id, settings).await {
            Ok((reminders, late_alerts, headcount_alerts)) => {
                report.centers_scanned += 1;
                report.session_reminders += reminders;
                report.teacher_late_alerts += late_alerts;
                report.headcount_alerts += headcount_alerts;
            }
            Err(error) => {
                // One center's failure (a constraint, a
                // dropped connection mid-transaction) must
                // not starve the others or kill the worker.
                report.centers_failed += 1;
                tracing::error!(
                    error_code = error.code,
                    center_id,
                    "notification scheduler scan failed for one center; continuing"
                );
            }
        }
    }
    // Platform-wide backup scan, independent of the center
    // scans above: one transaction, one failure domain.
    if settings.backup_alert_enabled {
        match scan_platform_backup(state).await {
            Ok(alerts) => report.backup_alerts = alerts,
            Err(error) => {
                report.platform_scan_failed = true;
                tracing::error!(
                    error_code = error.code,
                    "notification scheduler backup scan failed; continuing"
                );
            }
        }
    }
    Ok(report)
}

/// Scans one center in one transaction, commits, then
/// publishes the inserted inbox rows over the WebSocket
/// hub. Returns `(session_reminders, teacher_late_alerts,
/// headcount_alerts)` inbox-visible insert counts.
async fn scan_center(
    state: &AppState,
    center_id: &str,
    settings: &NotificationSchedulerConfig,
) -> Result<(usize, usize, usize), ApiError> {
    let mut tx = state.pool.begin().await?;
    let reminder_events = emit_session_reminders_tx(&mut tx, center_id, settings).await?;
    let late_events = emit_teacher_late_alerts_tx(&mut tx, center_id, settings).await?;
    let headcount_events = emit_headcount_alerts_tx(&mut tx, center_id, settings).await?;
    let counts = (
        reminder_events.len(),
        late_events.len(),
        headcount_events.len(),
    );
    tx.commit().await?;
    triggers::publish_trigger_events(state, center_id, &reminder_events);
    triggers::publish_trigger_events(state, center_id, &late_events);
    triggers::publish_trigger_events(state, center_id, &headcount_events);
    Ok(counts)
}

// ---------------------------------------------------------------------
// Session reminders
// ---------------------------------------------------------------------

/// One upcoming session with everything its reminder needs.
struct ReminderSession {
    session_id: String,
    class_id: String,
    class_label: String,
    starts_at_label: String,
    room_label: Option<String>,
    teacher_id: Option<String>,
    assistant_id: Option<String>,
}

/// Whether a session starting in `seconds_until_start` is
/// inside the reminder window: still in the future and at
/// most the lead time away. The scan query applies the same
/// bounds; this pure form pins the boundary semantics.
fn reminder_due(seconds_until_start: i64, lead_minutes: i64) -> bool {
    seconds_until_start > 0 && seconds_until_start <= lead_minutes * 60
}

fn session_reminder_message(
    class_label: &str,
    starts_at_label: &str,
    room_label: Option<&str>,
) -> (String, String) {
    let room = match room_label {
        Some(room_label) => format!(" tại phòng {room_label}"),
        None => String::new(),
    };
    (
        "Nhắc lịch học sắp tới".to_string(),
        format!(
            "Buổi học lớp {class_label} bắt đầu lúc {starts_at_label}{room}. \
             Vui lòng có mặt đúng giờ; mở trang lịch buổi học để xem chi tiết."
        ),
    )
}

/// Reminder copies for one session: actively enrolled
/// students plus the effective teacher/assistant. A teacher
/// who is also enrolled (or also the assistant) is
/// deduplicated by the shared delivery.
fn session_reminder_deliveries(
    session: &ReminderSession,
    student_ids: &[String],
) -> Vec<TriggerDelivery> {
    let (title, body) = session_reminder_message(
        &session.class_label,
        &session.starts_at_label,
        session.room_label.as_deref(),
    );
    let dedupe_key = format!("session-reminder:{}", session.session_id);
    let mut recipients: Vec<String> = student_ids.to_vec();
    recipients.extend(session.teacher_id.clone());
    recipients.extend(session.assistant_id.clone());
    recipients
        .into_iter()
        .map(|recipient_user_id| TriggerDelivery {
            recipient_user_id,
            dedupe_key: dedupe_key.clone(),
            title: title.clone(),
            body: body.clone(),
        })
        .collect()
}

async fn emit_session_reminders_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    settings: &NotificationSchedulerConfig,
) -> Result<Vec<(String, Notification)>, ApiError> {
    let rows = sqlx::query(
        "SELECT s.id::text AS session_id, s.class_id::text AS class_id, \
                c.name || ' (' || c.code || ')' AS class_label, \
                to_char(s.starts_at AT TIME ZONE $3, 'HH24:MI DD/MM/YYYY') \
                    AS starts_at_label, \
                CASE WHEN r.id IS NULL THEN NULL \
                     ELSE r.name || ' (' || r.code || ')' END AS room_label, \
                COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
                COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
                floor(extract(epoch FROM (s.starts_at - now())))::bigint \
                    AS seconds_until_start \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id AND c.center_id = s.center_id \
         LEFT JOIN rooms r ON r.id = s.room_id AND r.center_id = s.center_id \
                AND r.deleted_at IS NULL \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND s.status = 'scheduled' \
           AND c.deleted_at IS NULL AND c.status IN ('planned', 'ongoing') \
           AND s.starts_at > now() \
           AND s.starts_at <= now() + make_interval(mins => $2::int) \
         ORDER BY s.starts_at, s.id \
         LIMIT $4",
    )
    .bind(center_id)
    .bind(i32::try_from(settings.reminder_lead_minutes).unwrap_or(i32::MAX))
    .bind(DISPLAY_TIMEZONE)
    .bind(MAX_SESSIONS_PER_SCAN)
    .fetch_all(&mut **tx)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut sessions: Vec<ReminderSession> = Vec::with_capacity(rows.len());
    for row in &rows {
        // The query bounds the window; the pure rule is
        // re-checked here so the boundary semantics live in
        // one tested place, not only in SQL.
        if !reminder_due(
            row.try_get("seconds_until_start")?,
            settings.reminder_lead_minutes,
        ) {
            continue;
        }
        sessions.push(ReminderSession {
            session_id: row.try_get("session_id")?,
            class_id: row.try_get("class_id")?,
            class_label: row.try_get("class_label")?,
            starts_at_label: row.try_get("starts_at_label")?,
            room_label: row.try_get("room_label")?,
            teacher_id: row.try_get("teacher_id")?,
            assistant_id: row.try_get("assistant_id")?,
        });
    }
    // Actively enrolled students of the reminded classes in
    // one query, grouped in memory; withdrawn/completed
    // enrollments and other centers never appear.
    let class_ids: Vec<String> = sessions
        .iter()
        .map(|session| session.class_id.clone())
        .collect();
    let enrollment_rows = sqlx::query(
        "SELECT class_id::text AS class_id, student_id::text AS student_id \
         FROM enrollments \
         WHERE center_id = $1::uuid AND class_id::text = ANY($2) \
           AND status = 'active' AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(&class_ids)
    .fetch_all(&mut **tx)
    .await?;
    let mut students_by_class: HashMap<String, Vec<String>> = HashMap::new();
    for row in &enrollment_rows {
        students_by_class
            .entry(row.try_get("class_id")?)
            .or_default()
            .push(row.try_get("student_id")?);
    }
    let mut events = Vec::new();
    for session in &sessions {
        let student_ids = students_by_class
            .get(&session.class_id)
            .map_or(&[][..], Vec::as_slice);
        let deliveries = session_reminder_deliveries(session, student_ids);
        events.extend(
            triggers::emit_system_trigger_tx(
                tx,
                center_id,
                TriggerBatch {
                    kind: "session_reminder",
                    category: "SCHEDULE",
                    link_path: Some("/dashboard/sessions"),
                    deliveries,
                },
            )
            .await?,
        );
    }
    Ok(events)
}

// ---------------------------------------------------------------------
// Teacher late alerts
// ---------------------------------------------------------------------

/// One session whose teacher has not checked in past the
/// threshold.
struct LateSession {
    session_id: String,
    class_label: String,
    starts_at_label: String,
    teacher_id: String,
    teacher_name: String,
}

/// Whether the effective teacher has checked in, as a
/// two-variant enum instead of a bool flag (same pattern as
/// the coordinator board).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TeacherCheckIn {
    CheckedIn,
    NotCheckedIn,
}

/// Who a late-alert copy addresses, as an enum instead of a
/// bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LateAudience {
    Teacher,
    Coordinators,
}

/// Whether a session raises the late alert: the coordinator
/// watchdog rule (scheduled, teacher assigned, no check-in,
/// threshold reached) plus the scheduler's lookback bound
/// so stale sessions stay history. The scan query applies
/// the same bounds; this pure form pins the semantics.
fn teacher_late_due(
    session_status: &str,
    teacher_id: Option<&str>,
    check_in: TeacherCheckIn,
    seconds_since_start: i64,
    threshold_minutes: i64,
) -> bool {
    session_status == "scheduled"
        && teacher_id.is_some()
        && check_in == TeacherCheckIn::NotCheckedIn
        && seconds_since_start >= threshold_minutes * 60
        && seconds_since_start <= LATE_ALERT_LOOKBACK_HOURS * 3600
}

fn teacher_late_message(
    teacher_name: &str,
    class_label: &str,
    starts_at_label: &str,
    threshold_minutes: i64,
    audience: LateAudience,
) -> (String, String) {
    if audience == LateAudience::Teacher {
        (
            "Chưa ghi nhận check-in buổi học".to_string(),
            format!(
                "Buổi học lớp {class_label} bắt đầu lúc {starts_at_label} và \
                 hệ thống chưa ghi nhận check-in của bạn sau {threshold_minutes} \
                 phút. Vui lòng check-in ngay hoặc liên hệ điều phối viên."
            ),
        )
    } else {
        (
            "Giáo viên chưa check-in buổi học".to_string(),
            format!(
                "Giáo viên {teacher_name} chưa check-in buổi học lớp \
                 {class_label} bắt đầu lúc {starts_at_label} sau \
                 {threshold_minutes} phút. Mở bảng điều phối hôm nay để xử lý."
            ),
        )
    }
}

/// Late-alert copies for one session, split by audience so
/// each batch can deep-link to its own surface: the teacher
/// hears it about themselves, coordinators about the
/// teacher. A teacher who also holds a coordinator role
/// gets only the self copy, never both.
fn teacher_late_deliveries(
    session: &LateSession,
    coordinator_ids: &[String],
    threshold_minutes: i64,
) -> (Vec<TriggerDelivery>, Vec<TriggerDelivery>) {
    let dedupe_key = format!("teacher-late:{}", session.session_id);
    let (title, body) = teacher_late_message(
        &session.teacher_name,
        &session.class_label,
        &session.starts_at_label,
        threshold_minutes,
        LateAudience::Teacher,
    );
    let self_deliveries = vec![TriggerDelivery {
        recipient_user_id: session.teacher_id.clone(),
        dedupe_key: dedupe_key.clone(),
        title,
        body,
    }];
    let (title, body) = teacher_late_message(
        &session.teacher_name,
        &session.class_label,
        &session.starts_at_label,
        threshold_minutes,
        LateAudience::Coordinators,
    );
    let coordinator_deliveries = coordinator_ids
        .iter()
        .filter(|coordinator_id| *coordinator_id != &session.teacher_id)
        .map(|recipient_user_id| TriggerDelivery {
            recipient_user_id: recipient_user_id.clone(),
            dedupe_key: dedupe_key.clone(),
            title: title.clone(),
            body: body.clone(),
        })
        .collect();
    (self_deliveries, coordinator_deliveries)
}

async fn emit_teacher_late_alerts_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    settings: &NotificationSchedulerConfig,
) -> Result<Vec<(String, Notification)>, ApiError> {
    let rows = sqlx::query(
        "SELECT s.id::text AS session_id, \
                c.name || ' (' || c.code || ')' AS class_label, \
                to_char(s.starts_at AT TIME ZONE $4, 'HH24:MI DD/MM/YYYY') \
                    AS starts_at_label, \
                teacher.id::text AS teacher_id, \
                teacher.full_name AS teacher_name, \
                s.status AS session_status, \
                floor(extract(epoch FROM (now() - s.starts_at)))::bigint \
                    AS seconds_since_start, \
                EXISTS ( \
                    SELECT 1 FROM teacher_attendance ta \
                    WHERE ta.session_id = s.id \
                      AND ta.staff_user_id = teacher.id \
                      AND ta.center_id = s.center_id \
                      AND ta.deleted_at IS NULL \
                ) AS teacher_checked_in \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id AND c.center_id = s.center_id \
         JOIN users teacher \
           ON teacher.id = COALESCE(s.teacher_id, c.teacher_id) \
          AND teacher.center_id = s.center_id \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND s.status = 'scheduled' \
           AND c.deleted_at IS NULL AND c.status IN ('planned', 'ongoing') \
           AND s.starts_at <= now() - make_interval(mins => $2::int) \
           AND s.starts_at >= now() - make_interval(hours => $3::int) \
           AND NOT EXISTS ( \
               SELECT 1 FROM teacher_attendance ta \
               WHERE ta.session_id = s.id \
                 AND ta.staff_user_id = teacher.id \
                 AND ta.center_id = s.center_id \
                 AND ta.deleted_at IS NULL \
           ) \
         ORDER BY s.starts_at, s.id \
         LIMIT $5",
    )
    .bind(center_id)
    .bind(i32::try_from(settings.teacher_late_threshold_minutes).unwrap_or(i32::MAX))
    .bind(i32::try_from(LATE_ALERT_LOOKBACK_HOURS).unwrap_or(i32::MAX))
    .bind(DISPLAY_TIMEZONE)
    .bind(MAX_SESSIONS_PER_SCAN)
    .fetch_all(&mut **tx)
    .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut sessions: Vec<LateSession> = Vec::with_capacity(rows.len());
    for row in &rows {
        // Teacher assigned and not checked in are enforced
        // by the join/NOT EXISTS above; the pure rule
        // re-checks status, threshold and lookback so the
        // boundary semantics live in one tested place.
        if !teacher_late_due(
            &row.try_get::<String, _>("session_status")?,
            Some(&row.try_get::<String, _>("teacher_id")?),
            if row.try_get::<bool, _>("teacher_checked_in")? {
                TeacherCheckIn::CheckedIn
            } else {
                TeacherCheckIn::NotCheckedIn
            },
            row.try_get("seconds_since_start")?,
            settings.teacher_late_threshold_minutes,
        ) {
            continue;
        }
        sessions.push(LateSession {
            session_id: row.try_get("session_id")?,
            class_label: row.try_get("class_label")?,
            starts_at_label: row.try_get("starts_at_label")?,
            teacher_id: row.try_get("teacher_id")?,
            teacher_name: row.try_get("teacher_name")?,
        });
    }
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let coordinator_ids = coordinator_ids_tx(tx, center_id).await?;
    let mut events = Vec::new();
    for session in &sessions {
        let (self_deliveries, coordinator_deliveries) = teacher_late_deliveries(
            session,
            &coordinator_ids,
            settings.teacher_late_threshold_minutes,
        );
        events.extend(
            triggers::emit_system_trigger_tx(
                tx,
                center_id,
                TriggerBatch {
                    kind: "teacher_late_self",
                    category: "SCHEDULE",
                    link_path: Some("/dashboard/sessions"),
                    deliveries: self_deliveries,
                },
            )
            .await?,
        );
        events.extend(
            triggers::emit_system_trigger_tx(
                tx,
                center_id,
                TriggerBatch {
                    kind: "teacher_late",
                    category: "SCHEDULE",
                    link_path: Some("/dashboard/coordinator-today"),
                    deliveries: coordinator_deliveries,
                },
            )
            .await?,
        );
    }
    Ok(events)
}

// ---------------------------------------------------------------------
// Headcount alerts
// ---------------------------------------------------------------------

/// Coordinators of the center (`SUPER_ADMIN`/
/// `ACADEMIC_MANAGER`/`CLASS_COORDINATOR`), the same
/// audience as a newly reported session incident.
async fn coordinator_ids_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
) -> Result<Vec<String>, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT u.id::text FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', \
                          'CLASS_COORDINATOR')",
    )
    .bind(center_id)
    .fetch_all(&mut **tx)
    .await?)
}

/// One session whose attendance is not fully marked past
/// the headcount threshold.
struct HeadcountSession {
    session_id: String,
    class_label: String,
    starts_at_label: String,
    teacher_id: Option<String>,
    assistant_id: Option<String>,
    enrolled_count: i64,
    marked_count: i64,
}

/// Whether a session raises the headcount alert: scheduled,
/// threshold reached within the lookback bound, at least
/// one actively enrolled student, and fewer marked
/// attendance rows than active enrollments. The scan query
/// applies the same bounds; this pure form pins the
/// semantics.
fn headcount_due(
    session_status: &str,
    seconds_since_start: i64,
    threshold_minutes: i64,
    enrolled_count: i64,
    marked_count: i64,
) -> bool {
    session_status == "scheduled"
        && seconds_since_start >= threshold_minutes * 60
        && seconds_since_start <= LATE_ALERT_LOOKBACK_HOURS * 3600
        && enrolled_count > 0
        && marked_count < enrolled_count
}

fn headcount_message(
    class_label: &str,
    starts_at_label: &str,
    threshold_minutes: i64,
    enrolled_count: i64,
    marked_count: i64,
) -> (String, String) {
    let missing_count = enrolled_count - marked_count;
    (
        "Điểm danh chưa đủ sĩ số buổi học".to_string(),
        format!(
            "Buổi học lớp {class_label} bắt đầu lúc {starts_at_label} đã qua \
             {threshold_minutes} phút nhưng điểm danh mới ghi nhận \
             {marked_count}/{enrolled_count} học viên (còn thiếu \
             {missing_count}). Vui lòng bổ sung điểm danh hoặc kiểm tra \
             sĩ số thực tế của buổi học."
        ),
    )
}

/// Headcount-alert copies for one session: coordinators
/// plus the effective teacher/assistant, each exactly once
/// even when one person holds several of those roles.
fn headcount_deliveries(
    session: &HeadcountSession,
    coordinator_ids: &[String],
    threshold_minutes: i64,
) -> Vec<TriggerDelivery> {
    let (title, body) = headcount_message(
        &session.class_label,
        &session.starts_at_label,
        threshold_minutes,
        session.enrolled_count,
        session.marked_count,
    );
    let dedupe_key = format!("headcount:{}", session.session_id);
    let mut recipients: Vec<String> = coordinator_ids.to_vec();
    recipients.extend(session.teacher_id.clone());
    recipients.extend(session.assistant_id.clone());
    recipients.sort();
    recipients.dedup();
    recipients
        .into_iter()
        .map(|recipient_user_id| TriggerDelivery {
            recipient_user_id,
            dedupe_key: dedupe_key.clone(),
            title: title.clone(),
            body: body.clone(),
        })
        .collect()
}

async fn emit_headcount_alerts_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    settings: &NotificationSchedulerConfig,
) -> Result<Vec<(String, Notification)>, ApiError> {
    // Marked counts only attendance rows of actively
    // enrolled students, so a withdrawn student's old row
    // cannot mask a missing mark; both counts stay inside
    // the center through the enrollment/attendance
    // center_id filters.
    let rows = sqlx::query(
        "SELECT s.id::text AS session_id, \
                c.name || ' (' || c.code || ')' AS class_label, \
                to_char(s.starts_at AT TIME ZONE $4, 'HH24:MI DD/MM/YYYY') \
                    AS starts_at_label, \
                COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
                COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
                s.status AS session_status, \
                floor(extract(epoch FROM (now() - s.starts_at)))::bigint \
                    AS seconds_since_start, \
                (SELECT count(*) FROM enrollments e \
                 WHERE e.center_id = s.center_id \
                   AND e.class_id = s.class_id \
                   AND e.status = 'active' AND e.deleted_at IS NULL) \
                    AS enrolled_count, \
                (SELECT count(*) FROM student_attendance a \
                 JOIN enrollments e \
                   ON e.center_id = a.center_id \
                  AND e.class_id = a.class_id \
                  AND e.student_id = a.student_id \
                  AND e.status = 'active' AND e.deleted_at IS NULL \
                 WHERE a.center_id = s.center_id \
                   AND a.session_id = s.id AND a.deleted_at IS NULL) \
                    AS marked_count \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id AND c.center_id = s.center_id \
         WHERE s.center_id = $1::uuid AND s.deleted_at IS NULL \
           AND s.status = 'scheduled' \
           AND c.deleted_at IS NULL AND c.status IN ('planned', 'ongoing') \
           AND s.starts_at <= now() - make_interval(mins => $2::int) \
           AND s.starts_at >= now() - make_interval(hours => $3::int) \
         ORDER BY s.starts_at, s.id \
         LIMIT $5",
    )
    .bind(center_id)
    .bind(i32::try_from(settings.headcount_threshold_minutes).unwrap_or(i32::MAX))
    .bind(i32::try_from(LATE_ALERT_LOOKBACK_HOURS).unwrap_or(i32::MAX))
    .bind(DISPLAY_TIMEZONE)
    .bind(MAX_SESSIONS_PER_SCAN)
    .fetch_all(&mut **tx)
    .await?;
    let mut sessions: Vec<HeadcountSession> = Vec::with_capacity(rows.len());
    for row in &rows {
        // The pure rule decides: fully marked sessions and
        // classes without active enrollment are filtered
        // here so the boundary semantics live in one tested
        // place, not only in SQL.
        if !headcount_due(
            &row.try_get::<String, _>("session_status")?,
            row.try_get("seconds_since_start")?,
            settings.headcount_threshold_minutes,
            row.try_get("enrolled_count")?,
            row.try_get("marked_count")?,
        ) {
            continue;
        }
        sessions.push(HeadcountSession {
            session_id: row.try_get("session_id")?,
            class_label: row.try_get("class_label")?,
            starts_at_label: row.try_get("starts_at_label")?,
            teacher_id: row.try_get("teacher_id")?,
            assistant_id: row.try_get("assistant_id")?,
            enrolled_count: row.try_get("enrolled_count")?,
            marked_count: row.try_get("marked_count")?,
        });
    }
    if sessions.is_empty() {
        return Ok(Vec::new());
    }
    let coordinator_ids = coordinator_ids_tx(tx, center_id).await?;
    let mut events = Vec::new();
    for session in &sessions {
        let deliveries = headcount_deliveries(
            session,
            &coordinator_ids,
            settings.headcount_threshold_minutes,
        );
        events.extend(
            triggers::emit_system_trigger_tx(
                tx,
                center_id,
                TriggerBatch {
                    kind: "headcount",
                    category: "ATTENDANCE",
                    link_path: Some("/dashboard/attendance"),
                    deliveries,
                },
            )
            .await?,
        );
    }
    Ok(events)
}

// ---------------------------------------------------------------------
// Backup overdue alerts (platform scope)
// ---------------------------------------------------------------------

/// Whether a computed backup status raises the proactive
/// alert: anything but healthy. An unknown status string
/// never alerts — the status vocabulary is closed
/// (`healthy`/`warning`/`critical` in module `backup`), so
/// a new value must opt in here deliberately.
fn backup_alert_due(status: &str) -> bool {
    matches!(status, "warning" | "critical")
}

/// One alert per recipient per status level per
/// `Asia/Ho_Chi_Minh` day: repeat scans inside the day insert
/// nothing through the dedupe key, an escalation to a worse
/// level the same day still alerts, and a problem that
/// persists re-alerts the next day instead of going silent
/// forever.
fn backup_alert_dedupe_key(status: &str, day_label: &str) -> String {
    format!("backup-overdue:{status}:{day_label}")
}

/// Vietnamese label of one backup status reason code (the
/// codes module `backup` computes). An unknown code is
/// shown raw so a new reason is visible in the alert
/// instead of silently dropped.
fn backup_reason_label(code: &str) -> &str {
    match code {
        "NO_SUCCESSFUL_BACKUP" => "chưa có bản sao lưu thành công nào được ghi nhận",
        "BACKUP_STALE" => "bản sao lưu thành công gần nhất đã quá hạn RPO 24 giờ",
        "LATEST_BACKUP_FAILED" => "lần sao lưu gần nhất thất bại",
        "NO_RESTORE_DRILL" => "chưa có diễn tập khôi phục thành công nào được ghi nhận",
        "RESTORE_DRILL_OVERDUE" => "diễn tập khôi phục đã quá hạn định kỳ",
        "LATEST_RESTORE_DRILL_FAILED" => "diễn tập khôi phục gần nhất thất bại",
        "RTO_EXCEEDED" => "diễn tập khôi phục gần nhất vượt mục tiêu RTO 2 giờ",
        other => other,
    }
}

fn backup_alert_message(snapshot: &BackupAlertSnapshot) -> (String, String) {
    let title = if snapshot.status == "critical" {
        "Cảnh báo nghiêm trọng: sao lưu quá hạn".to_string()
    } else {
        "Cảnh báo sao lưu cần chú ý".to_string()
    };
    let reasons = snapshot
        .reasons
        .iter()
        .map(|reason| backup_reason_label(&reason.code))
        .collect::<Vec<_>>()
        .join("; ");
    let backup_age = match snapshot.latest_backup_age_hours {
        Some(hours) => format!(" Bản sao lưu thành công gần nhất cách đây {hours} giờ."),
        None => String::new(),
    };
    let drill_age = match snapshot.days_since_latest_successful_drill {
        Some(days) => format!(" Diễn tập khôi phục thành công gần nhất cách đây {days} ngày."),
        None => String::new(),
    };
    (
        title,
        format!(
            "Trạng thái sao lưu & khôi phục hiện ở mức {}: {reasons}.{backup_age}{drill_age} \
             Mở trang Sao lưu & khôi phục để xem bằng chứng và xử lý; cảnh báo này \
             lặp lại tối đa một lần mỗi ngày cho mỗi mức cảnh báo.",
            snapshot.status
        ),
    )
}

/// Backup-alert copies for the platform operators, each
/// exactly once even if an account somehow resolves twice.
fn backup_alert_deliveries(
    snapshot: &BackupAlertSnapshot,
    operator_ids: &[String],
    day_label: &str,
) -> Vec<TriggerDelivery> {
    let (title, body) = backup_alert_message(snapshot);
    let dedupe_key = backup_alert_dedupe_key(&snapshot.status, day_label);
    let mut recipients: Vec<String> = operator_ids.to_vec();
    recipients.sort();
    recipients.dedup();
    recipients
        .into_iter()
        .map(|recipient_user_id| TriggerDelivery {
            recipient_user_id,
            dedupe_key: dedupe_key.clone(),
            title: title.clone(),
            body: body.clone(),
        })
        .collect()
}

/// Platform operators allowed to see backup metadata: active
/// center-less accounts holding the system `PLATFORM_ADMIN`
/// role and the `backup:read` permission — the same gate
/// `require_platform_permission` applies to the backup
/// endpoints, so the alert can never reach a tenant account
/// or a custom role holding the permission alone.
async fn platform_operator_ids_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> Result<Vec<String>, ApiError> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT u.id::text FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         JOIN role_permissions rp ON rp.role_id = r.id \
         JOIN permissions p ON p.id = rp.permission_id \
         WHERE u.center_id IS NULL AND u.status = 'active' \
           AND r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL \
           AND p.code = 'backup:read'",
    )
    .fetch_all(&mut **tx)
    .await?)
}

/// One platform backup scan in its own transaction: judge
/// the recorded evidence, alert the operators while the
/// status is warning/critical, commit, then push over the
/// WebSocket hub. Returns the inbox-visible insert count
/// (repeat scans inside the day insert and count nothing).
async fn scan_platform_backup(state: &AppState) -> Result<usize, ApiError> {
    let mut tx = state.pool.begin().await?;
    let snapshot = load_alert_snapshot_tx(&mut tx).await?;
    if !backup_alert_due(&snapshot.status) {
        // Healthy: send nothing. The read-only transaction
        // still commits cleanly; nothing was written.
        tx.commit().await?;
        return Ok(0);
    }
    let operator_ids = platform_operator_ids_tx(&mut tx).await?;
    if operator_ids.is_empty() {
        // No operator account exists yet (bootstrap pending):
        // nothing to alert, and no row is parked anywhere a
        // tenant could read it.
        tx.commit().await?;
        return Ok(0);
    }
    let day_label: String = sqlx::query_scalar("SELECT to_char(now() AT TIME ZONE $1, 'YYYYMMDD')")
        .bind(DISPLAY_TIMEZONE)
        .fetch_one(&mut *tx)
        .await?;
    let deliveries = backup_alert_deliveries(&snapshot, &operator_ids, &day_label);
    let events = triggers::emit_platform_system_trigger_tx(
        &mut tx,
        TriggerBatch {
            kind: "backup_overdue",
            category: "SYSTEM",
            link_path: Some("/dashboard/backup"),
            deliveries,
        },
    )
    .await?;
    let count = events.len();
    tx.commit().await?;
    triggers::publish_platform_trigger_events(state, &events);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::backup::handler::BackupStatusReason;
    use crate::modules::coordinator::handler::WATCHDOG_THRESHOLD_MINUTES;

    fn reminder_session() -> ReminderSession {
        ReminderSession {
            session_id: "s1".to_string(),
            class_id: "c1".to_string(),
            class_label: "Robotics (ROBO-101)".to_string(),
            starts_at_label: "18:00 18/12/2026".to_string(),
            room_label: Some("Phòng 2 (P2)".to_string()),
            teacher_id: Some("teacher".to_string()),
            assistant_id: Some("assistant".to_string()),
        }
    }

    #[test]
    fn reminder_window_is_future_and_lead_bounded() {
        assert!(reminder_due(1, 60));
        assert!(reminder_due(60 * 60, 60));
        assert!(!reminder_due(0, 60));
        assert!(!reminder_due(-60, 60));
        assert!(!reminder_due(60 * 60 + 1, 60));
    }

    #[test]
    fn reminder_covers_students_teacher_and_assistant_once_per_session() {
        let deliveries = session_reminder_deliveries(
            &reminder_session(),
            &["student-1".to_string(), "student-2".to_string()],
        );
        let recipients: Vec<&str> = deliveries
            .iter()
            .map(|delivery| delivery.recipient_user_id.as_str())
            .collect();
        assert_eq!(
            recipients,
            vec!["student-1", "student-2", "teacher", "assistant"]
        );
        assert!(deliveries
            .iter()
            .all(|delivery| delivery.dedupe_key == "session-reminder:s1"));
        assert!(deliveries[0].body.contains("Robotics (ROBO-101)"));
        assert!(deliveries[0].body.contains("18:00 18/12/2026"));
        assert!(deliveries[0].body.contains("phòng Phòng 2 (P2)"));
    }

    #[test]
    fn reminder_without_room_or_staff_still_reaches_students() {
        let mut session = reminder_session();
        session.room_label = None;
        session.teacher_id = None;
        session.assistant_id = None;
        let deliveries = session_reminder_deliveries(&session, &["student-1".to_string()]);
        assert_eq!(deliveries.len(), 1);
        assert!(!deliveries[0].body.contains("tại phòng"));
    }

    #[test]
    fn late_alert_matches_the_watchdog_rule_within_the_lookback() {
        // Default threshold stays in sync with the board.
        assert_eq!(WATCHDOG_THRESHOLD_MINUTES, 10);
        assert!(teacher_late_due(
            "scheduled",
            Some("teacher"),
            TeacherCheckIn::NotCheckedIn,
            10 * 60,
            10
        ));
        assert!(teacher_late_due(
            "scheduled",
            Some("teacher"),
            TeacherCheckIn::NotCheckedIn,
            LATE_ALERT_LOOKBACK_HOURS * 3600,
            10
        ));
        assert!(!teacher_late_due(
            "scheduled",
            Some("teacher"),
            TeacherCheckIn::NotCheckedIn,
            10 * 60 - 1,
            10
        ));
        assert!(!teacher_late_due(
            "scheduled",
            Some("teacher"),
            TeacherCheckIn::CheckedIn,
            30 * 60,
            10,
        ));
        assert!(!teacher_late_due(
            "scheduled",
            None,
            TeacherCheckIn::NotCheckedIn,
            30 * 60,
            10,
        ));
        assert!(!teacher_late_due(
            "cancelled",
            Some("teacher"),
            TeacherCheckIn::NotCheckedIn,
            30 * 60,
            10,
        ));
        assert!(!teacher_late_due(
            "completed",
            Some("teacher"),
            TeacherCheckIn::NotCheckedIn,
            30 * 60,
            10,
        ));
        // Stale sessions are history, not fresh alerts.
        assert!(!teacher_late_due(
            "scheduled",
            Some("teacher"),
            TeacherCheckIn::NotCheckedIn,
            LATE_ALERT_LOOKBACK_HOURS * 3600 + 1,
            10
        ));
    }

    #[test]
    fn late_alert_splits_teacher_and_coordinator_audiences() {
        let session = LateSession {
            session_id: "s9".to_string(),
            class_label: "Web (WEB-101)".to_string(),
            starts_at_label: "09:00 18/12/2026".to_string(),
            teacher_id: "teacher".to_string(),
            teacher_name: "Nguyễn Văn A".to_string(),
        };
        // The teacher also holds a coordinator role: only the
        // self copy, never both.
        let (self_deliveries, coordinator_deliveries) = teacher_late_deliveries(
            &session,
            &[
                "coordinator".to_string(),
                "teacher".to_string(),
                "manager".to_string(),
            ],
            10,
        );
        assert_eq!(self_deliveries.len(), 1);
        assert_eq!(self_deliveries[0].recipient_user_id, "teacher");
        assert!(self_deliveries[0].body.contains("check-in của bạn"));
        let coordinators: Vec<&str> = coordinator_deliveries
            .iter()
            .map(|delivery| delivery.recipient_user_id.as_str())
            .collect();
        assert_eq!(coordinators, vec!["coordinator", "manager"]);
        assert!(coordinator_deliveries[0].body.contains("Nguyễn Văn A"));
        assert!(self_deliveries
            .iter()
            .chain(coordinator_deliveries.iter())
            .all(|delivery| delivery.dedupe_key == "teacher-late:s9"));
    }

    #[test]
    fn headcount_alert_fires_only_when_marking_is_incomplete() {
        // Threshold reached, some students unmarked.
        assert!(headcount_due("scheduled", 15 * 60, 15, 20, 12));
        assert!(headcount_due("scheduled", 15 * 60, 15, 20, 0));
        assert!(headcount_due(
            "scheduled",
            LATE_ALERT_LOOKBACK_HOURS * 3600,
            15,
            20,
            19
        ));
        // Before the threshold: still time to mark.
        assert!(!headcount_due("scheduled", 15 * 60 - 1, 15, 20, 0));
        // Fully marked: no alert.
        assert!(!headcount_due("scheduled", 30 * 60, 15, 20, 20));
        // No active enrollment: nothing to mark.
        assert!(!headcount_due("scheduled", 30 * 60, 15, 0, 0));
        // Cancelled/completed sessions never alert.
        assert!(!headcount_due("cancelled", 30 * 60, 15, 20, 0));
        assert!(!headcount_due("completed", 30 * 60, 15, 20, 0));
        // Stale sessions are history, not fresh alerts.
        assert!(!headcount_due(
            "scheduled",
            LATE_ALERT_LOOKBACK_HOURS * 3600 + 1,
            15,
            20,
            0
        ));
    }

    #[test]
    fn headcount_alert_covers_coordinators_and_staff_once() {
        let session = HeadcountSession {
            session_id: "s7".to_string(),
            class_label: "Robotics (ROBO-101)".to_string(),
            starts_at_label: "18:00 18/12/2026".to_string(),
            teacher_id: Some("teacher".to_string()),
            assistant_id: Some("assistant".to_string()),
            enrolled_count: 20,
            marked_count: 12,
        };
        // The teacher also coordinates: exactly one copy.
        let deliveries = headcount_deliveries(
            &session,
            &["coordinator".to_string(), "teacher".to_string()],
            15,
        );
        let recipients: Vec<&str> = deliveries
            .iter()
            .map(|delivery| delivery.recipient_user_id.as_str())
            .collect();
        assert_eq!(recipients, vec!["assistant", "coordinator", "teacher"]);
        assert!(deliveries
            .iter()
            .all(|delivery| delivery.dedupe_key == "headcount:s7"));
        assert!(deliveries[0].body.contains("12/20"));
        assert!(deliveries[0].body.contains("còn thiếu 8"));
        assert!(deliveries[0].body.contains("15 phút"));
    }

    fn backup_snapshot(status: &str, codes: &[&str]) -> BackupAlertSnapshot {
        BackupAlertSnapshot {
            status: status.to_string(),
            reasons: codes
                .iter()
                .map(|code| BackupStatusReason {
                    code: code.to_string(),
                    severity: if status == "critical" {
                        "critical".to_string()
                    } else {
                        "warning".to_string()
                    },
                })
                .collect(),
            latest_backup_age_hours: Some(31),
            days_since_latest_successful_drill: Some(10),
        }
    }

    #[test]
    fn backup_alert_fires_only_for_warning_and_critical() {
        assert!(backup_alert_due("warning"));
        assert!(backup_alert_due("critical"));
        // Healthy sends nothing, and an unknown status never
        // alerts until it opts in deliberately.
        assert!(!backup_alert_due("healthy"));
        assert!(!backup_alert_due(""));
        assert!(!backup_alert_due("unknown"));
    }

    #[test]
    fn backup_alert_dedupes_per_status_level_per_day() {
        // Same level, same day: repeat scans insert nothing.
        assert_eq!(
            backup_alert_dedupe_key("critical", "20261218"),
            "backup-overdue:critical:20261218"
        );
        // Escalation inside the day is a new key, so the
        // worse level still alerts; the next day re-alerts a
        // persisting problem instead of going silent.
        assert_ne!(
            backup_alert_dedupe_key("warning", "20261218"),
            backup_alert_dedupe_key("critical", "20261218")
        );
        assert_ne!(
            backup_alert_dedupe_key("critical", "20261218"),
            backup_alert_dedupe_key("critical", "20261219")
        );
    }

    #[test]
    fn backup_alert_covers_each_operator_once_with_reason_labels() {
        let snapshot = backup_snapshot("critical", &["BACKUP_STALE", "LATEST_BACKUP_FAILED"]);
        let deliveries = backup_alert_deliveries(
            &snapshot,
            &[
                "operator-2".to_string(),
                "operator-1".to_string(),
                "operator-1".to_string(),
            ],
            "20261218",
        );
        let recipients: Vec<&str> = deliveries
            .iter()
            .map(|delivery| delivery.recipient_user_id.as_str())
            .collect();
        assert_eq!(recipients, vec!["operator-1", "operator-2"]);
        assert!(deliveries
            .iter()
            .all(|delivery| delivery.dedupe_key == "backup-overdue:critical:20261218"));
        assert!(deliveries[0].title.contains("nghiêm trọng"));
        assert!(deliveries[0].body.contains("quá hạn RPO 24 giờ"));
        assert!(deliveries[0].body.contains("lần sao lưu gần nhất thất bại"));
        assert!(deliveries[0].body.contains("cách đây 31 giờ"));
        assert!(deliveries[0].body.contains("cách đây 10 ngày"));
    }

    #[test]
    fn backup_alert_warning_wording_and_unknown_reason_stays_visible() {
        let mut snapshot = backup_snapshot("warning", &["NO_RESTORE_DRILL", "FUTURE_REASON"]);
        snapshot.latest_backup_age_hours = None;
        snapshot.days_since_latest_successful_drill = None;
        let (title, body) = backup_alert_message(&snapshot);
        assert!(title.contains("cần chú ý"));
        assert!(body.contains("chưa có diễn tập khôi phục"));
        // Unknown codes are shown raw, never dropped, and
        // missing evidence ages are omitted, not invented.
        assert!(body.contains("FUTURE_REASON"));
        assert!(!body.contains("cách đây"));
        // Every reason code module `backup` computes today
        // has a Vietnamese label.
        for code in [
            "NO_SUCCESSFUL_BACKUP",
            "BACKUP_STALE",
            "LATEST_BACKUP_FAILED",
            "NO_RESTORE_DRILL",
            "RESTORE_DRILL_OVERDUE",
            "LATEST_RESTORE_DRILL_FAILED",
            "RTO_EXCEEDED",
        ] {
            assert_ne!(backup_reason_label(code), code, "{code} needs a label");
        }
    }
}
