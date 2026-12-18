//! Automatic business-event notification triggers (phase 9,
//! issue #13): the events the notification center (#176) and
//! the real-time WebSocket push (feature 98) were built for.
//!
//! Wired events, each emitted inside the same transaction as
//! the business write so a rolled-back action never announces
//! itself and a committed one never loses its alert:
//!
//! - attendance marked `absent`/`late` (transition only) ->
//!   the student and every actively linked parent;
//! - a Q&A answer created (including from a snippet) -> the
//!   question author and the dispatched assignee, never the
//!   answering user themselves;
//! - grades published, or a grade/feedback updated while
//!   already published, or a voice-feedback note added while
//!   published -> the graded student and linked parents. The
//!   message never carries the score or the feedback text,
//!   and nothing fires while grades are unpublished, so an
//!   unpublished result cannot leak through a notification;
//! - a session incident reported -> center coordinators
//!   (`SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`)
//!   plus the effective teacher/assistant, excluding the
//!   reporter; resolved/closed -> the reporter and the
//!   effective teacher/assistant, excluding the handler;
//! - an urgent class broadcast -> the same recipient snapshot
//!   the broadcast itself stored, bridged into the unified
//!   inbox so badge/toast/external channels cover it too.
//!
//! The scheduler's backup overdue alert reuses this delivery
//! in the platform scope (migration 0067): the same batch
//! shape with a null center, addressed only to center-less
//! `PLATFORM_ADMIN` operators, because backup metadata is
//! platform operations and must never land in a tenant
//! inbox. [`emit_platform_system_trigger_tx`] is that entry
//! point; everything below the scope check is shared.
//!
//! Delivery reuses the center rules: every channel
//! (`IN_APP`/`EMAIL`/`ZALO`/`SMS`/`PUSH`) is requested and
//! each recipient's per-category preference decides what is
//! actually delivered (defaults in-app/email/Zalo/push on,
//! SMS opt-in); external channels queue outbox rows for the
//! provider workers of a later slice — nothing is sent to a
//! real provider here. Recipients are re-verified as active
//! accounts of the same center inside the transaction, so a
//! stale id or another tenant's user is skipped, never
//! notified. `dedupe_key` (migration 0064) makes every
//! trigger idempotent per recipient: retries and re-marks
//! insert nothing twice. Inbox-visible rows are returned as
//! real-time events for the caller to publish after commit.

use std::collections::{HashMap, HashSet};

use sqlx::Row;

use crate::app::AppState;
use crate::http::ApiError;
use crate::modules::notifications::handler::{Notification, NotificationPreference};
use crate::modules::notifications::realtime;

/// Channels every automatic trigger requests; preferences
/// narrow them per recipient (SMS stays opt-in by default).
const TRIGGER_CHANNELS: [&str; 5] = ["IN_APP", "EMAIL", "ZALO", "SMS", "PUSH"];
const EXTERNAL_CHANNELS: [&str; 4] = ["EMAIL", "ZALO", "SMS", "PUSH"];

/// One recipient's copy of a trigger message. The dedupe key
/// is per recipient in the unique index, so one event may
/// reuse the same key for every recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerDelivery {
    pub recipient_user_id: String,
    pub dedupe_key: String,
    pub title: String,
    pub body: String,
}

/// One automatic event: stable kind for audit, notification
/// category, in-app deep link and the per-recipient copies.
pub struct TriggerBatch {
    pub kind: &'static str,
    pub category: &'static str,
    pub link_path: Option<&'static str>,
    pub deliveries: Vec<TriggerDelivery>,
}

/// Drops repeated (recipient, dedupe key) pairs, keeping the
/// first copy, so a recipient reachable through two paths
/// (student and parent link, teacher and coordinator role)
/// is notified once.
fn dedupe_deliveries(deliveries: Vec<TriggerDelivery>) -> Vec<TriggerDelivery> {
    let mut seen: HashSet<(String, String)> = HashSet::new();
    deliveries
        .into_iter()
        .filter(|delivery| {
            seen.insert((
                delivery.recipient_user_id.clone(),
                delivery.dedupe_key.clone(),
            ))
        })
        .collect()
}

fn default_preference(category: &str) -> NotificationPreference {
    NotificationPreference {
        category: category.to_string(),
        in_app_enabled: true,
        email_enabled: true,
        zalo_enabled: true,
        sms_enabled: false,
        push_enabled: true,
    }
}

fn channel_enabled(preference: &NotificationPreference, channel: &str) -> bool {
    match channel {
        "IN_APP" => preference.in_app_enabled,
        "EMAIL" => preference.email_enabled,
        "ZALO" => preference.zalo_enabled,
        "SMS" => preference.sms_enabled,
        "PUSH" => preference.push_enabled,
        _ => false,
    }
}

/// Writes one trigger batch inside the caller's transaction
/// and returns the inbox-visible rows as `(recipient,
/// notification)` real-time events to publish after commit
/// with [`publish_trigger_events`]. Inactive or other-center
/// recipients and recipients who disabled every channel are
/// skipped; an already-delivered dedupe key inserts nothing.
pub async fn emit_trigger_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    sender_user_id: &str,
    batch: TriggerBatch,
) -> Result<Vec<(String, Notification)>, ApiError> {
    emit_trigger_inner_tx(tx, Some(center_id), Some(sender_user_id), batch).await
}

/// Same delivery as [`emit_trigger_tx`] for events no user
/// caused — the background scheduler's session reminders and
/// late-teacher alerts. The notification sender, creator and
/// audit actor stay null (the schema allows it and the inbox
/// renders a missing sender as a system message), so a
/// system alert is never attributed to a person who did not
/// send it.
pub async fn emit_system_trigger_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    batch: TriggerBatch,
) -> Result<Vec<(String, Notification)>, ApiError> {
    emit_trigger_inner_tx(tx, Some(center_id), None, batch).await
}

/// Platform-scope variant of [`emit_system_trigger_tx`] for
/// system events that belong to no center (the backup
/// overdue alert): rows carry a null `center_id`, recipients
/// are re-verified as active center-less accounts, and the
/// dedupe/preference unique indexes treat the null center as
/// one scope (`NULLS NOT DISTINCT`, migration 0067), so the
/// idempotency and channel-preference behaviour is identical
/// to a tenant batch. Callers must resolve recipients
/// through the platform gate themselves (system
/// `PLATFORM_ADMIN` role plus the relevant permission); this
/// function only enforces the center-less scope.
pub async fn emit_platform_system_trigger_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    batch: TriggerBatch,
) -> Result<Vec<(String, Notification)>, ApiError> {
    emit_trigger_inner_tx(tx, None, None, batch).await
}

async fn emit_trigger_inner_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: Option<&str>,
    sender_user_id: Option<&str>,
    batch: TriggerBatch,
) -> Result<Vec<(String, Notification)>, ApiError> {
    let deliveries = dedupe_deliveries(batch.deliveries);
    if deliveries.is_empty() {
        return Ok(Vec::new());
    }
    let recipient_ids: Vec<String> = deliveries
        .iter()
        .map(|delivery| delivery.recipient_user_id.clone())
        .collect();
    // Scope + active re-verification inside the transaction:
    // a recipient of another center (or, in the platform
    // scope, any tenant account), or deactivated since the
    // business scope was loaded, is never notified.
    // `IS NOT DISTINCT FROM` makes the null platform scope
    // match only center-less accounts.
    let active: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT id::text FROM users \
         WHERE center_id IS NOT DISTINCT FROM $1::uuid \
           AND status = 'active' AND id::text = ANY($2)",
    )
    .bind(center_id)
    .bind(&recipient_ids)
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .collect();
    let preference_rows = sqlx::query(
        "SELECT user_id::text AS user_id, in_app_enabled, \
                email_enabled, zalo_enabled, sms_enabled, \
                push_enabled \
         FROM notification_preferences \
         WHERE center_id IS NOT DISTINCT FROM $1::uuid \
           AND category = $2 \
           AND user_id::text = ANY($3) AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(batch.category)
    .bind(&recipient_ids)
    .fetch_all(&mut **tx)
    .await?;
    let mut preferences: HashMap<String, NotificationPreference> = HashMap::new();
    for row in &preference_rows {
        preferences.insert(
            row.try_get("user_id")?,
            NotificationPreference {
                category: batch.category.to_string(),
                in_app_enabled: row.try_get("in_app_enabled")?,
                email_enabled: row.try_get("email_enabled")?,
                zalo_enabled: row.try_get("zalo_enabled")?,
                sms_enabled: row.try_get("sms_enabled")?,
                push_enabled: row.try_get("push_enabled")?,
            },
        );
    }
    let sender_name: Option<String> = match sender_user_id {
        Some(sender_user_id) => {
            sqlx::query_scalar("SELECT full_name FROM users WHERE id = $1::uuid")
                .bind(sender_user_id)
                .fetch_optional(&mut **tx)
                .await?
        }
        // System event: no sender name, matching the null
        // sender stored on the row.
        None => None,
    };

    let mut events: Vec<(String, Notification)> = Vec::new();
    let mut first_notification_id: Option<String> = None;
    for delivery in &deliveries {
        if !active.contains(&delivery.recipient_user_id) {
            continue;
        }
        let preference = preferences
            .get(&delivery.recipient_user_id)
            .cloned()
            .unwrap_or_else(|| default_preference(batch.category));
        let inbox_visible = TRIGGER_CHANNELS.contains(&"IN_APP") && preference.in_app_enabled;
        let queued_channels: Vec<&str> = TRIGGER_CHANNELS
            .iter()
            .copied()
            .filter(|channel| EXTERNAL_CHANNELS.contains(channel))
            .filter(|channel| channel_enabled(&preference, channel))
            .collect();
        if !inbox_visible && queued_channels.is_empty() {
            continue;
        }
        let inserted = sqlx::query(
            "INSERT INTO notifications \
                 (center_id, recipient_user_id, sender_user_id, \
                  category, title, body, link_path, \
                  inbox_visible, dedupe_key, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, $6, \
                     $7, $8, $9, $3::uuid, $3::uuid) \
             ON CONFLICT (center_id, recipient_user_id, dedupe_key) \
                 WHERE dedupe_key IS NOT NULL AND deleted_at IS NULL \
             DO NOTHING \
             RETURNING id::text AS id, created_at::text AS created_at",
        )
        .bind(center_id)
        .bind(&delivery.recipient_user_id)
        .bind(sender_user_id)
        .bind(batch.category)
        .bind(&delivery.title)
        .bind(&delivery.body)
        .bind(batch.link_path)
        .bind(inbox_visible)
        .bind(&delivery.dedupe_key)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(inserted) = inserted else {
            // Already delivered by an earlier attempt of the
            // same event; the dedupe key absorbed the retry.
            continue;
        };
        let notification_id: String = inserted.try_get("id")?;
        if first_notification_id.is_none() {
            first_notification_id = Some(notification_id.clone());
        }
        for channel in queued_channels {
            sqlx::query(
                "INSERT INTO notification_outbox \
                     (center_id, notification_id, \
                      recipient_user_id, channel, \
                      created_by, updated_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4, \
                         $5::uuid, $5::uuid)",
            )
            .bind(center_id)
            .bind(&notification_id)
            .bind(&delivery.recipient_user_id)
            .bind(channel)
            .bind(sender_user_id)
            .execute(&mut **tx)
            .await?;
        }
        if inbox_visible {
            events.push((
                delivery.recipient_user_id.clone(),
                Notification {
                    id: notification_id,
                    category: batch.category.to_string(),
                    title: delivery.title.clone(),
                    body: delivery.body.clone(),
                    link_path: batch.link_path.map(ToString::to_string),
                    is_read: false,
                    read_at: None,
                    sender_name: sender_name.clone(),
                    created_at: inserted.try_get("created_at")?,
                },
            ));
        }
    }
    if let Some(notification_id) = &first_notification_id {
        sqlx::query(
            "INSERT INTO audit_logs \
                 (center_id, actor_user_id, action, entity, entity_id) \
             VALUES ($1::uuid, $2::uuid, $3, 'notification', $4)",
        )
        .bind(center_id)
        .bind(sender_user_id)
        .bind(format!("notification.trigger.{}", batch.kind))
        .bind(notification_id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(events)
}

/// Pushes committed trigger events over the WebSocket hub,
/// scoped by (center, recipient) exactly like manual sends.
pub fn publish_trigger_events(
    state: &AppState,
    center_id: &str,
    events: &[(String, Notification)],
) {
    publish_scoped_trigger_events(state, Some(center_id), events);
}

/// Platform-scope variant of [`publish_trigger_events`] for
/// center-less operator inboxes (migration 0067).
pub fn publish_platform_trigger_events(state: &AppState, events: &[(String, Notification)]) {
    publish_scoped_trigger_events(state, None, events);
}

fn publish_scoped_trigger_events(
    state: &AppState,
    center_id: Option<&str>,
    events: &[(String, Notification)],
) {
    for (recipient_id, notification) in events {
        state.realtime.publish(
            center_id,
            recipient_id,
            &realtime::notification_created_event(notification),
        );
    }
}

/// Channels requested by triggers, exposed for documentation
/// tests so the requested set cannot drift silently.
#[cfg(test)]
fn trigger_channels() -> &'static [&'static str] {
    &TRIGGER_CHANNELS
}

// ---------------------------------------------------------------------
// Recipient resolution shared by the student-facing triggers
// ---------------------------------------------------------------------

/// Active linked parents of the given students, as
/// `(student_id, parent_id)` pairs, same center only.
async fn linked_parents_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    student_ids: &[String],
) -> Result<Vec<(String, String)>, ApiError> {
    let rows = sqlx::query(
        "SELECT l.student_user_id::text AS student_id, \
                l.parent_user_id::text AS parent_id \
         FROM parent_student_links l \
         JOIN users u ON u.id = l.parent_user_id \
         WHERE l.center_id = $1::uuid AND l.deleted_at IS NULL \
           AND l.student_user_id::text = ANY($2) \
           AND u.center_id = $1::uuid AND u.status = 'active'",
    )
    .bind(center_id)
    .bind(student_ids)
    .fetch_all(&mut **tx)
    .await?;
    let mut pairs = Vec::with_capacity(rows.len());
    for row in &rows {
        pairs.push((row.try_get("student_id")?, row.try_get("parent_id")?));
    }
    Ok(pairs)
}

// ---------------------------------------------------------------------
// Attendance absence / late alerts
// ---------------------------------------------------------------------

/// Whether a marking transition raises an alert: entering
/// `absent` or `late` from anything else (including
/// unmarked). Re-marking the same status, `present` and
/// `excused` never alert.
pub fn attendance_alert_transition(previous: Option<&str>, next: &str) -> bool {
    matches!(next, "absent" | "late") && previous != Some(next)
}

fn attendance_message(
    student_name: &str,
    class_label: &str,
    starts_at: &str,
    status: &str,
) -> Option<(String, String)> {
    let (title, verb) = match status {
        "absent" => ("Cảnh báo vắng học", "vắng mặt"),
        "late" => ("Cảnh báo đi muộn", "đi muộn"),
        _ => return None,
    };
    Some((
        title.to_string(),
        format!(
            "Học viên {student_name} {verb} buổi học lớp {class_label} \
             bắt đầu lúc {starts_at}. Vui lòng liên hệ trung tâm nếu \
             thông tin chưa đúng."
        ),
    ))
}

/// Deliveries for the alerting transitions of one marked
/// session: each student plus their actively linked parents.
/// `transitions` holds `(student_id, new_status)` pairs the
/// caller already filtered with
/// [`attendance_alert_transition`].
pub async fn attendance_alert_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    session_id: &str,
    class_label: &str,
    starts_at: &str,
    transitions: &[(String, String)],
) -> Result<Vec<TriggerDelivery>, ApiError> {
    if transitions.is_empty() {
        return Ok(Vec::new());
    }
    let student_ids: Vec<String> = transitions
        .iter()
        .map(|(student_id, _)| student_id.clone())
        .collect();
    let name_rows = sqlx::query(
        "SELECT id::text AS id, full_name FROM users \
         WHERE center_id = $1::uuid AND id::text = ANY($2)",
    )
    .bind(center_id)
    .bind(&student_ids)
    .fetch_all(&mut **tx)
    .await?;
    let names: HashMap<String, String> = name_rows
        .iter()
        .map(|row| {
            Ok::<(String, String), ApiError>((row.try_get("id")?, row.try_get("full_name")?))
        })
        .collect::<Result<_, _>>()?;
    let parents = linked_parents_tx(tx, center_id, &student_ids).await?;
    let mut deliveries = Vec::new();
    for (student_id, status) in transitions {
        let Some(student_name) = names.get(student_id) else {
            continue;
        };
        let Some((title, body)) = attendance_message(student_name, class_label, starts_at, status)
        else {
            continue;
        };
        let dedupe_key = format!("attendance:{session_id}:{student_id}:{status}");
        deliveries.push(TriggerDelivery {
            recipient_user_id: student_id.clone(),
            dedupe_key: dedupe_key.clone(),
            title: title.clone(),
            body: body.clone(),
        });
        for (linked_student, parent_id) in &parents {
            if linked_student == student_id {
                deliveries.push(TriggerDelivery {
                    recipient_user_id: parent_id.clone(),
                    dedupe_key: dedupe_key.clone(),
                    title: title.clone(),
                    body: body.clone(),
                });
            }
        }
    }
    Ok(dedupe_deliveries(deliveries))
}

// ---------------------------------------------------------------------
// Q&A answers
// ---------------------------------------------------------------------

/// Who hears about a new answer: the question author and the
/// dispatched assignee, deduplicated, never the answerer.
fn qa_answer_recipients(author_id: &str, assignee_id: Option<&str>, actor_id: &str) -> Vec<String> {
    let mut recipients = Vec::new();
    for candidate in [Some(author_id), assignee_id].into_iter().flatten() {
        if candidate != actor_id && !recipients.iter().any(|id: &String| id == candidate) {
            recipients.push(candidate.to_string());
        }
    }
    recipients
}

/// Deliveries for one created answer, resolved from the
/// question row inside the caller's transaction.
pub async fn qa_answer_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    question_id: &str,
    answer_id: &str,
    actor_id: &str,
) -> Result<Vec<TriggerDelivery>, ApiError> {
    let row = sqlx::query(
        "SELECT q.title, q.author_id::text AS author_id, \
                q.assignee_id::text AS assignee_id \
         FROM class_questions q \
         WHERE q.id = $1::uuid AND q.center_id = $2::uuid \
           AND q.deleted_at IS NULL",
    )
    .bind(question_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(Vec::new());
    };
    let title: String = row.try_get("title")?;
    let author_id: String = row.try_get("author_id")?;
    let assignee_id: Option<String> = row.try_get("assignee_id")?;
    Ok(
        qa_answer_recipients(&author_id, assignee_id.as_deref(), actor_id)
            .into_iter()
            .map(|recipient_user_id| TriggerDelivery {
                recipient_user_id,
                dedupe_key: format!("qa-answer:{answer_id}"),
                title: "Câu hỏi của bạn đã có trả lời".to_string(),
                body: format!(
                    "Câu hỏi \"{title}\" vừa nhận được một câu trả lời mới. \
                 Mở hỏi đáp của lớp để xem nội dung."
                ),
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------
// Published grades and feedback
// ---------------------------------------------------------------------

fn grade_message(assignment_title: &str, class_label: &str) -> (String, String) {
    (
        "Đã có điểm và nhận xét mới".to_string(),
        format!(
            "Bài tập \"{assignment_title}\" của lớp {class_label} đã công bố \
             điểm và nhận xét. Mở trang bài tập để xem chi tiết."
        ),
    )
}

/// Student + linked-parent deliveries for a set of graded
/// submissions of one assignment. The message deliberately
/// carries no score or feedback text.
async fn grade_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    assignment_title: &str,
    class_label: &str,
    graded: &[(String, String)],
    dedupe_prefix: &str,
) -> Result<Vec<TriggerDelivery>, ApiError> {
    if graded.is_empty() {
        return Ok(Vec::new());
    }
    let student_ids: Vec<String> = graded
        .iter()
        .map(|(student_id, _)| student_id.clone())
        .collect();
    let parents = linked_parents_tx(tx, center_id, &student_ids).await?;
    let (title, body) = grade_message(assignment_title, class_label);
    let mut deliveries = Vec::new();
    for (student_id, submission_id) in graded {
        let dedupe_key = format!("{dedupe_prefix}:{submission_id}");
        deliveries.push(TriggerDelivery {
            recipient_user_id: student_id.clone(),
            dedupe_key: dedupe_key.clone(),
            title: title.clone(),
            body: body.clone(),
        });
        for (linked_student, parent_id) in &parents {
            if linked_student == student_id {
                deliveries.push(TriggerDelivery {
                    recipient_user_id: parent_id.clone(),
                    dedupe_key: dedupe_key.clone(),
                    title: title.clone(),
                    body: body.clone(),
                });
            }
        }
    }
    Ok(dedupe_deliveries(deliveries))
}

/// Deliveries when an assignment's grades are published:
/// every graded submission's student and linked parents.
/// `published_at` stamps the dedupe key, so unpublishing and
/// publishing again is a new announcement while a retried
/// publish request is absorbed.
pub async fn grades_published_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    assignment_id: &str,
    published_at: &str,
) -> Result<Vec<TriggerDelivery>, ApiError> {
    let rows = sqlx::query(
        "SELECT a.title AS assignment_title, \
                c.code AS class_code, c.name AS class_name, \
                s.student_id::text AS student_id, \
                s.id::text AS submission_id \
         FROM assignments a \
         JOIN classes c ON c.id = a.class_id \
         JOIN assignment_submissions s \
           ON s.assignment_id = a.id \
          AND s.center_id = $2::uuid \
          AND s.deleted_at IS NULL \
          AND s.score IS NOT NULL \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL AND a.grades_published",
    )
    .bind(assignment_id)
    .bind(center_id)
    .fetch_all(&mut **tx)
    .await?;
    let Some(first) = rows.first() else {
        return Ok(Vec::new());
    };
    let assignment_title: String = first.try_get("assignment_title")?;
    let class_label = format!(
        "{} ({})",
        first.try_get::<String, _>("class_name")?,
        first.try_get::<String, _>("class_code")?
    );
    let graded: Vec<(String, String)> = rows
        .iter()
        .map(|row| {
            Ok::<(String, String), ApiError>((
                row.try_get("student_id")?,
                row.try_get("submission_id")?,
            ))
        })
        .collect::<Result<_, _>>()?;
    grade_deliveries_tx(
        tx,
        center_id,
        &assignment_title,
        &class_label,
        &graded,
        &format!("grades-published:{published_at}"),
    )
    .await
}

/// Deliveries when one submission's grade/feedback changes
/// while grades are already published, or a voice-feedback
/// note lands on a published submission. Returns nothing
/// while unpublished, so no result leaks early. `event_stamp`
/// (the grade time or the note id) makes each distinct
/// update announce once.
pub async fn grade_updated_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    submission_id: &str,
    event_stamp: &str,
) -> Result<Vec<TriggerDelivery>, ApiError> {
    let row = sqlx::query(
        "SELECT a.title AS assignment_title, \
                c.code AS class_code, c.name AS class_name, \
                s.student_id::text AS student_id \
         FROM assignment_submissions s \
         JOIN assignments a ON a.id = s.assignment_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND a.deleted_at IS NULL \
           AND a.grades_published",
    )
    .bind(submission_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(Vec::new());
    };
    let assignment_title: String = row.try_get("assignment_title")?;
    let class_label = format!(
        "{} ({})",
        row.try_get::<String, _>("class_name")?,
        row.try_get::<String, _>("class_code")?
    );
    let student_id: String = row.try_get("student_id")?;
    grade_deliveries_tx(
        tx,
        center_id,
        &assignment_title,
        &class_label,
        &[(student_id, submission_id.to_string())],
        &format!("grade-updated:{event_stamp}"),
    )
    .await
}

// ---------------------------------------------------------------------
// Session incidents
// ---------------------------------------------------------------------

/// Deduplicates incident recipients and removes the actor, so
/// nobody is notified about their own report or handling.
fn incident_recipients(candidates: Vec<String>, actor_id: &str) -> Vec<String> {
    let mut recipients: Vec<String> = Vec::new();
    for candidate in candidates {
        if candidate != actor_id && !recipients.contains(&candidate) {
            recipients.push(candidate);
        }
    }
    recipients
}

struct IncidentFacts {
    class_label: String,
    category: String,
    severity: String,
    reported_by: String,
    teacher_id: Option<String>,
    assistant_id: Option<String>,
}

async fn load_incident_facts_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    incident_id: &str,
) -> Result<Option<IncidentFacts>, ApiError> {
    let row = sqlx::query(
        "SELECT c.code AS class_code, c.name AS class_name, \
                i.category, i.severity, \
                i.reported_by::text AS reported_by, \
                COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
                COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id \
         FROM session_incidents i \
         JOIN class_sessions s ON s.id = i.session_id \
         JOIN classes c ON c.id = i.class_id \
         WHERE i.id = $1::uuid AND i.center_id = $2::uuid \
           AND i.deleted_at IS NULL",
    )
    .bind(incident_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(IncidentFacts {
        class_label: format!(
            "{} ({})",
            row.try_get::<String, _>("class_name")?,
            row.try_get::<String, _>("class_code")?
        ),
        category: row.try_get("category")?,
        severity: row.try_get("severity")?,
        reported_by: row.try_get("reported_by")?,
        teacher_id: row.try_get("teacher_id")?,
        assistant_id: row.try_get("assistant_id")?,
    }))
}

/// Deliveries for a newly reported incident: coordinators of
/// the center plus the session's effective teacher/assistant.
pub async fn incident_created_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    incident_id: &str,
    actor_id: &str,
) -> Result<Vec<TriggerDelivery>, ApiError> {
    let Some(facts) = load_incident_facts_tx(tx, center_id, incident_id).await? else {
        return Ok(Vec::new());
    };
    let mut candidates: Vec<String> = sqlx::query_scalar::<_, String>(
        "SELECT DISTINCT u.id::text FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE u.center_id = $1::uuid AND u.status = 'active' \
           AND r.code IN ('SUPER_ADMIN', 'ACADEMIC_MANAGER', \
                          'CLASS_COORDINATOR')",
    )
    .bind(center_id)
    .fetch_all(&mut **tx)
    .await?;
    candidates.extend(facts.teacher_id);
    candidates.extend(facts.assistant_id);
    Ok(incident_recipients(candidates, actor_id)
        .into_iter()
        .map(|recipient_user_id| TriggerDelivery {
            recipient_user_id,
            dedupe_key: format!("incident:{incident_id}:created"),
            title: "Sự cố buổi học mới".to_string(),
            body: format!(
                "Buổi học lớp {} vừa ghi nhận sự cố {} (mức {}). \
                 Mở trang sự cố để xử lý.",
                facts.class_label, facts.category, facts.severity
            ),
        })
        .collect())
}

/// Deliveries when an incident is resolved or closed: the
/// reporter and the effective teacher/assistant hear the
/// outcome; `resolved_at` stamps the dedupe key so a reopen
/// followed by a new resolution announces again.
pub async fn incident_resolved_deliveries_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    incident_id: &str,
    actor_id: &str,
    resolved_at: &str,
) -> Result<Vec<TriggerDelivery>, ApiError> {
    let Some(facts) = load_incident_facts_tx(tx, center_id, incident_id).await? else {
        return Ok(Vec::new());
    };
    let mut candidates = vec![facts.reported_by];
    candidates.extend(facts.teacher_id);
    candidates.extend(facts.assistant_id);
    Ok(incident_recipients(candidates, actor_id)
        .into_iter()
        .map(|recipient_user_id| TriggerDelivery {
            recipient_user_id,
            dedupe_key: format!("incident:{incident_id}:resolved:{resolved_at}"),
            title: "Sự cố buổi học đã xử lý".to_string(),
            body: format!(
                "Sự cố {} của buổi học lớp {} đã được xử lý. \
                 Mở trang sự cố để xem ghi chú xử lý.",
                facts.category, facts.class_label
            ),
        })
        .collect())
}

// ---------------------------------------------------------------------
// Urgent class broadcasts
// ---------------------------------------------------------------------

/// Bridges one urgent broadcast into the unified inbox for
/// exactly the recipient snapshot the broadcast stored.
pub fn broadcast_deliveries(
    broadcast_id: &str,
    title: &str,
    message: &str,
    recipient_ids: &[String],
) -> Vec<TriggerDelivery> {
    dedupe_deliveries(
        recipient_ids
            .iter()
            .map(|recipient_user_id| TriggerDelivery {
                recipient_user_id: recipient_user_id.clone(),
                dedupe_key: format!("broadcast:{broadcast_id}"),
                title: title.to_string(),
                body: message.to_string(),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn delivery(recipient: &str, key: &str) -> TriggerDelivery {
        TriggerDelivery {
            recipient_user_id: recipient.to_string(),
            dedupe_key: key.to_string(),
            title: "Tiêu đề".to_string(),
            body: "Nội dung".to_string(),
        }
    }

    #[test]
    fn dedupe_drops_repeated_recipient_and_key_pairs() {
        let deliveries = dedupe_deliveries(vec![
            delivery("u1", "k1"),
            delivery("u1", "k1"),
            delivery("u2", "k1"),
            delivery("u1", "k2"),
        ]);
        assert_eq!(deliveries.len(), 3);
        assert_eq!(deliveries[0].recipient_user_id, "u1");
        assert_eq!(deliveries[1].recipient_user_id, "u2");
        assert_eq!(deliveries[2].dedupe_key, "k2");
    }

    #[test]
    fn attendance_alerts_only_on_entering_absent_or_late() {
        assert!(attendance_alert_transition(None, "absent"));
        assert!(attendance_alert_transition(Some("present"), "late"));
        assert!(attendance_alert_transition(Some("late"), "absent"));
        assert!(!attendance_alert_transition(Some("absent"), "absent"));
        assert!(!attendance_alert_transition(Some("late"), "late"));
        assert!(!attendance_alert_transition(None, "present"));
        assert!(!attendance_alert_transition(Some("absent"), "excused"));
        assert!(!attendance_alert_transition(Some("absent"), "present"));
    }

    #[test]
    fn attendance_message_names_student_and_status() {
        let (title, body) = attendance_message(
            "Nguyễn Văn A",
            "Robotics (ROBO-101)",
            "2026-12-18",
            "absent",
        )
        .unwrap();
        assert_eq!(title, "Cảnh báo vắng học");
        assert!(body.contains("Nguyễn Văn A"));
        assert!(body.contains("vắng mặt"));
        let (title, _) = attendance_message("A", "Lớp", "2026-12-18", "late").unwrap();
        assert_eq!(title, "Cảnh báo đi muộn");
        assert!(attendance_message("A", "Lớp", "2026-12-18", "present").is_none());
        assert!(attendance_message("A", "Lớp", "2026-12-18", "excused").is_none());
    }

    #[test]
    fn qa_recipients_exclude_answerer_and_deduplicate() {
        assert_eq!(
            qa_answer_recipients("author", Some("assignee"), "teacher"),
            vec!["author".to_string(), "assignee".to_string()]
        );
        // Self-answer: the author hears nothing.
        assert_eq!(
            qa_answer_recipients("author", None, "author"),
            Vec::<String>::new()
        );
        // Assignee answering: only the author is notified.
        assert_eq!(
            qa_answer_recipients("author", Some("assignee"), "assignee"),
            vec!["author".to_string()]
        );
        // Author is also the assignee: one copy.
        assert_eq!(
            qa_answer_recipients("author", Some("author"), "teacher"),
            vec!["author".to_string()]
        );
    }

    #[test]
    fn grade_message_never_carries_score_or_feedback() {
        let (title, body) = grade_message("Bài tập 1", "Web (WEB-101)");
        assert!(title.contains("điểm"));
        assert!(body.contains("Bài tập 1"));
        assert!(!body.contains('/'));
    }

    #[test]
    fn incident_recipients_exclude_actor_and_deduplicate() {
        assert_eq!(
            incident_recipients(
                vec![
                    "coord".to_string(),
                    "teacher".to_string(),
                    "teacher".to_string(),
                    "reporter".to_string(),
                ],
                "reporter",
            ),
            vec!["coord".to_string(), "teacher".to_string()]
        );
    }

    #[test]
    fn broadcast_deliveries_dedupe_recipients() {
        let deliveries = broadcast_deliveries(
            "b1",
            "Khẩn",
            "Đổi phòng",
            &["u1".to_string(), "u1".to_string(), "u2".to_string()],
        );
        assert_eq!(deliveries.len(), 2);
        assert!(deliveries
            .iter()
            .all(|delivery| delivery.dedupe_key == "broadcast:b1"));
    }

    #[test]
    fn triggers_request_every_channel_and_preferences_narrow() {
        assert_eq!(trigger_channels(), &TRIGGER_CHANNELS);
        let preference = default_preference("ATTENDANCE");
        assert!(channel_enabled(&preference, "IN_APP"));
        assert!(channel_enabled(&preference, "EMAIL"));
        assert!(channel_enabled(&preference, "ZALO"));
        assert!(!channel_enabled(&preference, "SMS"));
        assert!(channel_enabled(&preference, "PUSH"));
    }
}
