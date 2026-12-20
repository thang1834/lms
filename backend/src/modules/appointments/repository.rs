//! SQL repository for consultation and trial-lesson
//! appointments (phase 5, feature 74): every query is
//! scoped by the caller's `center_id`, a teacher-scoped
//! read narrows to appointments assigned to the caller,
//! and writes run inside the service transaction
//! together with their audit rows.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

/// One appointment with its linked names.
#[derive(Debug)]
pub struct AppointmentRow {
    pub id: String,
    pub lead_id: Option<String>,
    pub lead_contact_name: Option<String>,
    pub campus_id: Option<String>,
    pub campus_name: Option<String>,
    pub staff_user_id: String,
    pub staff_name: Option<String>,
    pub kind: String,
    pub channel: String,
    pub contact_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub learner_name: Option<String>,
    pub interest_text: Option<String>,
    pub location_note: Option<String>,
    pub note: Option<String>,
    pub scheduled_start: String,
    pub scheduled_end: String,
    pub status: String,
    pub outcome: Option<String>,
    pub outcome_note: Option<String>,
    pub cancel_reason: Option<String>,
    pub reschedule_count: i32,
    pub confirmed_at: Option<String>,
    pub completed_at: Option<String>,
    pub cancelled_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Appointment counts by status plus open pressure.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub total: i64,
    pub scheduled: i64,
    pub confirmed: i64,
    pub completed: i64,
    pub no_show: i64,
    pub cancelled: i64,
    pub upcoming: i64,
    pub overdue: i64,
}

/// Facts the service needs under the row lock.
pub struct LockedAppointment {
    pub status: String,
    pub staff_user_id: String,
    pub scheduled_start: String,
}

const APPOINTMENT_COLUMNS: &str = "a.id::text AS id, \
     a.lead_id::text AS lead_id, \
     lead.contact_name AS lead_contact_name, \
     a.campus_id::text AS campus_id, \
     campus.name AS campus_name, \
     a.staff_user_id::text AS staff_user_id, \
     staff.full_name AS staff_name, \
     a.kind, a.channel, a.contact_name, a.phone, \
     a.email, a.learner_name, a.interest_text, \
     a.location_note, a.note, \
     a.scheduled_start::text AS scheduled_start, \
     a.scheduled_end::text AS scheduled_end, \
     a.status, a.outcome, a.outcome_note, \
     a.cancel_reason, a.reschedule_count, \
     a.confirmed_at::text AS confirmed_at, \
     a.completed_at::text AS completed_at, \
     a.cancelled_at::text AS cancelled_at, \
     creator.full_name AS created_by_name, \
     a.created_at::text AS created_at, \
     a.updated_at::text AS updated_at";

const APPOINTMENT_FROM: &str = "FROM consultation_appointments a \
     LEFT JOIN crm_leads lead ON lead.id = a.lead_id \
     LEFT JOIN campuses campus ON campus.id = a.campus_id \
     LEFT JOIN users staff ON staff.id = a.staff_user_id \
     LEFT JOIN users creator ON creator.id = a.created_by";

fn appointment_from_row(row: &sqlx::postgres::PgRow) -> Result<AppointmentRow, ApiError> {
    Ok(AppointmentRow {
        id: row.try_get("id")?,
        lead_id: row.try_get("lead_id")?,
        lead_contact_name: row.try_get("lead_contact_name")?,
        campus_id: row.try_get("campus_id")?,
        campus_name: row.try_get("campus_name")?,
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        kind: row.try_get("kind")?,
        channel: row.try_get("channel")?,
        contact_name: row.try_get("contact_name")?,
        phone: row.try_get("phone")?,
        email: row.try_get("email")?,
        learner_name: row.try_get("learner_name")?,
        interest_text: row.try_get("interest_text")?,
        location_note: row.try_get("location_note")?,
        note: row.try_get("note")?,
        scheduled_start: row.try_get("scheduled_start")?,
        scheduled_end: row.try_get("scheduled_end")?,
        status: row.try_get("status")?,
        outcome: row.try_get("outcome")?,
        outcome_note: row.try_get("outcome_note")?,
        cancel_reason: row.try_get("cancel_reason")?,
        reschedule_count: row.try_get("reschedule_count")?,
        confirmed_at: row.try_get("confirmed_at")?,
        completed_at: row.try_get("completed_at")?,
        cancelled_at: row.try_get("cancelled_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Escapes LIKE wildcards in a search keyword.
pub fn escape_like(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

/// List filters, already validated by the service.
/// `own_staff_id` narrows a teacher-scoped read to
/// appointments assigned to the caller.
pub struct ListFilter<'a> {
    pub status: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub staff_user_id: Option<&'a str>,
    pub own_staff_id: Option<&'a str>,
    pub search: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
}

const LIST_WHERE: &str = "a.center_id = $1::uuid \
     AND a.deleted_at IS NULL \
     AND ($2::text IS NULL OR a.status = $2) \
     AND ($3::text IS NULL OR a.kind = $3) \
     AND ($4::uuid IS NULL OR a.staff_user_id = $4::uuid) \
     AND ($5::uuid IS NULL OR a.staff_user_id = $5::uuid) \
     AND ($6::text IS NULL \
          OR a.contact_name ILIKE $6 ESCAPE '\\' \
          OR a.learner_name ILIKE $6 ESCAPE '\\' \
          OR a.phone ILIKE $6 ESCAPE '\\' \
          OR a.email ILIKE $6 ESCAPE '\\') \
     AND ($7::timestamptz IS NULL \
          OR a.scheduled_start >= $7::timestamptz) \
     AND ($8::timestamptz IS NULL \
          OR a.scheduled_start < $8::timestamptz)";

/// One page of appointments of the center, soonest
/// first. Returns rows plus total.
pub async fn list_appointments(
    pool: &PgPool,
    center_id: &str,
    filter: &ListFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<AppointmentRow>, i64), ApiError> {
    let pattern = filter
        .search
        .map(|raw| format!("%{}%", escape_like(raw.trim())));
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM consultation_appointments a \
         WHERE {LIST_WHERE}"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.kind)
    .bind(filter.staff_user_id)
    .bind(filter.own_staff_id)
    .bind(pattern.as_deref())
    .bind(filter.from)
    .bind(filter.to)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPOINTMENT_COLUMNS} {APPOINTMENT_FROM} \
         WHERE {LIST_WHERE} \
         ORDER BY a.scheduled_start, a.id \
         LIMIT $9 OFFSET $10"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.kind)
    .bind(filter.staff_user_id)
    .bind(filter.own_staff_id)
    .bind(pattern.as_deref())
    .bind(filter.from)
    .bind(filter.to)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let appointments = rows
        .iter()
        .map(appointment_from_row)
        .collect::<Result<_, _>>()?;
    Ok((appointments, total))
}

/// One live appointment of the center, optionally
/// narrowed to the caller's own assignments.
pub async fn fetch_appointment(
    pool: &PgPool,
    center_id: &str,
    appointment_id: &str,
    own_staff_id: Option<&str>,
) -> Result<Option<AppointmentRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {APPOINTMENT_COLUMNS} {APPOINTMENT_FROM} \
         WHERE a.id = $1::uuid AND a.center_id = $2::uuid \
           AND a.deleted_at IS NULL \
           AND ($3::uuid IS NULL \
                OR a.staff_user_id = $3::uuid)"
    )))
    .bind(appointment_id)
    .bind(center_id)
    .bind(own_staff_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(appointment_from_row).transpose()
}

/// Locks one live appointment row inside a transaction
/// so concurrent transitions serialize on the row.
pub async fn lock_appointment(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appointment_id: &str,
) -> Result<Option<LockedAppointment>, ApiError> {
    let row = sqlx::query(
        "SELECT status, \
                staff_user_id::text AS staff_user_id, \
                scheduled_start::text AS scheduled_start \
         FROM consultation_appointments \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(appointment_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some(row) => Ok(Some(LockedAppointment {
            status: row.try_get("status")?,
            staff_user_id: row.try_get("staff_user_id")?,
            scheduled_start: row.try_get("scheduled_start")?,
        })),
        None => Ok(None),
    }
}

/// Whether the staff member already holds an open
/// appointment overlapping the window, ignoring one
/// appointment (the row being rescheduled).
pub async fn staff_has_overlap(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    staff_user_id: &str,
    start: &str,
    end: &str,
    exclude_id: Option<&str>,
) -> Result<bool, ApiError> {
    let overlap: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM consultation_appointments \
             WHERE center_id = $1::uuid \
               AND staff_user_id = $2::uuid \
               AND deleted_at IS NULL \
               AND status IN ('scheduled', 'confirmed') \
               AND scheduled_start < $4::timestamptz \
               AND scheduled_end > $3::timestamptz \
               AND ($5::uuid IS NULL OR id <> $5::uuid))",
    )
    .bind(center_id)
    .bind(staff_user_id)
    .bind(start)
    .bind(end)
    .bind(exclude_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(overlap)
}

/// Whether a live CRM lead exists in the center.
pub async fn lead_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    lead_id: &str,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM crm_leads \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(lead_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

/// Whether a live campus exists in the center.
pub async fn campus_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    campus_id: &str,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM campuses \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL)",
    )
    .bind(campus_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

/// Whether an active staff account exists in the center.
pub async fn staff_exists(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    staff_user_id: &str,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND u.status = 'active' \
               AND r.code IN ('SUPER_ADMIN', \
                   'ACADEMIC_MANAGER', \
                   'CLASS_COORDINATOR', 'TEACHER'))",
    )
    .bind(staff_user_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

/// Moves a lead still in `new`/`contacted` to
/// `trial_scheduled` when a trial lesson is booked.
pub async fn mark_lead_trial_scheduled(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    lead_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE crm_leads \
         SET status = 'trial_scheduled', \
             status_changed_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
           AND status IN ('new', 'contacted')",
    )
    .bind(lead_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Validated appointment fields, ready to bind.
pub struct AppointmentFields<'a> {
    pub lead_id: Option<&'a str>,
    pub campus_id: Option<&'a str>,
    pub staff_user_id: &'a str,
    pub kind: &'a str,
    pub channel: &'a str,
    pub contact_name: &'a str,
    pub phone: Option<&'a str>,
    pub email: Option<&'a str>,
    pub learner_name: Option<&'a str>,
    pub interest_text: Option<&'a str>,
    pub location_note: Option<&'a str>,
    pub note: Option<&'a str>,
    pub scheduled_start: &'a str,
    pub scheduled_end: &'a str,
}

pub async fn insert_appointment(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    fields: &AppointmentFields<'_>,
) -> Result<String, ApiError> {
    let id = sqlx::query_scalar::<_, String>(
        "INSERT INTO consultation_appointments \
             (center_id, lead_id, campus_id, staff_user_id, \
              kind, channel, contact_name, phone, email, \
              learner_name, interest_text, location_note, \
              note, scheduled_start, scheduled_end, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                 $5, $6, $7, $8, $9, $10, $11, $12, $13, \
                 $14::timestamptz, $15::timestamptz, \
                 $16::uuid, $16::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(fields.lead_id)
    .bind(fields.campus_id)
    .bind(fields.staff_user_id)
    .bind(fields.kind)
    .bind(fields.channel)
    .bind(fields.contact_name)
    .bind(fields.phone)
    .bind(fields.email)
    .bind(fields.learner_name)
    .bind(fields.interest_text)
    .bind(fields.location_note)
    .bind(fields.note)
    .bind(fields.scheduled_start)
    .bind(fields.scheduled_end)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

/// Replaces the editable fields; `rescheduled` bumps
/// the counter when the start time moved.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the rescheduled flag is the one boolean update fact"
)]
pub async fn update_appointment_fields(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appointment_id: &str,
    user_id: &str,
    fields: &AppointmentFields<'_>,
    rescheduled: bool,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE consultation_appointments \
         SET lead_id = $3::uuid, campus_id = $4::uuid, \
             staff_user_id = $5::uuid, kind = $6, \
             channel = $7, contact_name = $8, phone = $9, \
             email = $10, learner_name = $11, \
             interest_text = $12, location_note = $13, \
             note = $14, \
             scheduled_start = $15::timestamptz, \
             scheduled_end = $16::timestamptz, \
             reschedule_count = reschedule_count \
                 + CASE WHEN $17 THEN 1 ELSE 0 END, \
             updated_at = now(), updated_by = $18::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(appointment_id)
    .bind(center_id)
    .bind(fields.lead_id)
    .bind(fields.campus_id)
    .bind(fields.staff_user_id)
    .bind(fields.kind)
    .bind(fields.channel)
    .bind(fields.contact_name)
    .bind(fields.phone)
    .bind(fields.email)
    .bind(fields.learner_name)
    .bind(fields.interest_text)
    .bind(fields.location_note)
    .bind(fields.note)
    .bind(fields.scheduled_start)
    .bind(fields.scheduled_end)
    .bind(rescheduled)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn soft_delete_appointment(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appointment_id: &str,
    user_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE consultation_appointments \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(appointment_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Applies one lifecycle transition. `stamp` selects
/// the extra columns the transition closes:
/// `confirmed`, `completed`, `cancelled` or `none`
/// (no-show). The caller has already locked the row
/// and validated the move.
#[expect(
    clippy::too_many_arguments,
    reason = "one bind per transition column plus the transaction scope"
)]
pub async fn apply_transition(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appointment_id: &str,
    user_id: &str,
    status: &str,
    stamp: &str,
    outcome: Option<&str>,
    outcome_note: Option<&str>,
    cancel_reason: Option<&str>,
) -> Result<(), ApiError> {
    let stamp_sql = match stamp {
        "confirmed" => ", confirmed_by = $4::uuid, confirmed_at = now()",
        "completed" => {
            ", completed_by = $4::uuid, completed_at = now(), \
              outcome = $5, outcome_note = $6"
        }
        "cancelled" => {
            ", cancelled_by = $4::uuid, cancelled_at = now(), \
              cancel_reason = $7"
        }
        _ => "",
    };
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE consultation_appointments \
         SET status = $3, updated_at = now(), \
             updated_by = $4::uuid{stamp_sql} \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL"
    )))
    .bind(appointment_id)
    .bind(center_id)
    .bind(status)
    .bind(user_id)
    .bind(outcome)
    .bind(outcome_note)
    .bind(cancel_reason)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Center summary, optionally narrowed to the caller's
/// own assignments for a teacher-scoped read.
pub async fn summary(
    pool: &PgPool,
    center_id: &str,
    own_staff_id: Option<&str>,
) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT count(*) AS total, \
                count(*) FILTER (WHERE status = 'scheduled') \
                    AS scheduled, \
                count(*) FILTER (WHERE status = 'confirmed') \
                    AS confirmed, \
                count(*) FILTER (WHERE status = 'completed') \
                    AS completed, \
                count(*) FILTER (WHERE status = 'no_show') \
                    AS no_show, \
                count(*) FILTER (WHERE status = 'cancelled') \
                    AS cancelled, \
                count(*) FILTER ( \
                    WHERE status IN ('scheduled', 'confirmed') \
                      AND scheduled_end >= now()) AS upcoming, \
                count(*) FILTER ( \
                    WHERE status IN ('scheduled', 'confirmed') \
                      AND scheduled_end < now()) AS overdue \
         FROM consultation_appointments \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::uuid IS NULL OR staff_user_id = $2::uuid)",
    )
    .bind(center_id)
    .bind(own_staff_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        total: row.try_get("total")?,
        scheduled: row.try_get("scheduled")?,
        confirmed: row.try_get("confirmed")?,
        completed: row.try_get("completed")?,
        no_show: row.try_get("no_show")?,
        cancelled: row.try_get("cancelled")?,
        upcoming: row.try_get("upcoming")?,
        overdue: row.try_get("overdue")?,
    })
}

/// Audit one write inside its transaction. Metadata is
/// kind/channel/status/outcome only -- never the
/// contact name, phone, email, learner name, note,
/// outcome note or cancel reason.
pub async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    user_id: &str,
    action: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'consultation_appointment', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(action)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Records the free-text note of a no-show appointment.
pub async fn set_outcome_note(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    appointment_id: &str,
    outcome_note: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE consultation_appointments \
         SET outcome_note = $3 \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(appointment_id)
    .bind(center_id)
    .bind(outcome_note)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
