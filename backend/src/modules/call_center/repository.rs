//! SQL repository for the call center and
//! consultation recording registry (feature 73):
//! every query is scoped by the caller's
//! `center_id`, and writes run inside the
//! service transaction together with their audit
//! rows. The full phone number never reaches
//! this layer: only the last four digits and a
//! SHA-256 hash are persisted.

use sqlx::{PgPool, Row};

use crate::http::ApiError;

type Tx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;

/// Whether a recording list is restricted to
/// references past their retention date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionFilter {
    All,
    DueOnly,
}

impl RetentionFilter {
    pub fn due_only(self) -> bool {
        matches!(self, Self::DueOnly)
    }
}

/// One consultation call log of a center, with
/// its recording rollups. `phone_masked` is the
/// display form built from the last four digits
/// only; the full number is never stored.
#[derive(Debug, Clone)]
pub struct CallRow {
    pub id: String,
    pub lead_id: Option<String>,
    pub lead_contact_name: Option<String>,
    pub appointment_id: Option<String>,
    pub direction: String,
    pub purpose: String,
    pub contact_name: Option<String>,
    pub phone_last4: String,
    pub phone_masked: String,
    pub staff_user_id: String,
    pub staff_name: Option<String>,
    pub started_at: String,
    pub duration_seconds: i32,
    pub outcome: String,
    pub status: String,
    pub callback_at: Option<String>,
    pub callback_overdue: bool,
    pub note: Option<String>,
    pub recordings_total: i64,
    pub recordings_active: i64,
    pub closed_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// One recording reference of a call log. Only
/// the reference and its SHA-256 hash are
/// registered, never the recording file; after
/// a retention purge the reference is cleared
/// and the hash stays as a tombstone.
#[derive(Debug, Clone)]
pub struct RecordingRow {
    pub id: String,
    pub call_log_id: String,
    pub call_direction: Option<String>,
    pub call_status: Option<String>,
    pub call_started_at: Option<String>,
    pub recording_reference: Option<String>,
    pub recording_hash_sha256: String,
    pub duration_seconds: Option<i32>,
    pub retention_until: String,
    pub retention_due: bool,
    pub status: String,
    pub purged_at: Option<String>,
    pub created_by_name: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Registry counts for the summary cards.
#[derive(Debug, Default)]
pub struct SummaryRow {
    pub calls_total: i64,
    pub calls_inbound: i64,
    pub calls_outbound: i64,
    pub calls_logged: i64,
    pub calls_follow_up: i64,
    pub calls_closed: i64,
    pub callbacks_overdue: i64,
    pub duration_seconds_total: i64,
    pub recordings_total: i64,
    pub recordings_active: i64,
    pub recordings_purged: i64,
    pub recordings_retention_due: i64,
}

const CALL_COLUMNS: &str = "c.id::text AS id, \
    c.lead_id::text AS lead_id, \
    l.contact_name AS lead_contact_name, \
    c.appointment_id::text AS appointment_id, \
    c.direction, c.purpose, c.contact_name, \
    c.phone_last4, \
    ('******' || c.phone_last4) AS phone_masked, \
    c.staff_user_id::text AS staff_user_id, \
    staff.full_name AS staff_name, \
    c.started_at::text AS started_at, \
    c.duration_seconds, c.outcome, c.status, \
    c.callback_at::text AS callback_at, \
    (c.status = 'follow_up' \
     AND c.callback_at IS NOT NULL \
     AND c.callback_at < now()) AS callback_overdue, \
    c.note, \
    (SELECT count(*) FROM call_recordings r \
     WHERE r.call_log_id = c.id \
       AND r.deleted_at IS NULL) AS recordings_total, \
    (SELECT count(*) FROM call_recordings r \
     WHERE r.call_log_id = c.id \
       AND r.deleted_at IS NULL \
       AND r.status = 'active') AS recordings_active, \
    c.closed_at::text AS closed_at, \
    u.full_name AS created_by_name, \
    c.created_at::text AS created_at, \
    c.updated_at::text AS updated_at";

const CALL_FROM: &str = "FROM call_logs c \
    LEFT JOIN crm_leads l ON l.id = c.lead_id \
    LEFT JOIN users staff ON staff.id = c.staff_user_id \
    LEFT JOIN users u ON u.id = c.created_by";

const RECORDING_COLUMNS: &str = "r.id::text AS id, \
    r.call_log_id::text AS call_log_id, \
    c.direction AS call_direction, \
    c.status AS call_status, \
    c.started_at::text AS call_started_at, \
    r.recording_reference, \
    r.recording_hash_sha256, \
    r.duration_seconds, \
    r.retention_until::text AS retention_until, \
    (r.status = 'active' \
     AND r.retention_until < CURRENT_DATE) \
        AS retention_due, \
    r.status, \
    r.purged_at::text AS purged_at, \
    u.full_name AS created_by_name, \
    r.created_at::text AS created_at, \
    r.updated_at::text AS updated_at";

const RECORDING_FROM: &str = "FROM call_recordings r \
    LEFT JOIN call_logs c ON c.id = r.call_log_id \
    LEFT JOIN users u ON u.id = r.created_by";

fn call_from_row(row: &sqlx::postgres::PgRow) -> Result<CallRow, ApiError> {
    Ok(CallRow {
        id: row.try_get("id")?,
        lead_id: row.try_get("lead_id")?,
        lead_contact_name: row.try_get("lead_contact_name")?,
        appointment_id: row.try_get("appointment_id")?,
        direction: row.try_get("direction")?,
        purpose: row.try_get("purpose")?,
        contact_name: row.try_get("contact_name")?,
        phone_last4: row.try_get("phone_last4")?,
        phone_masked: row.try_get("phone_masked")?,
        staff_user_id: row.try_get("staff_user_id")?,
        staff_name: row.try_get("staff_name")?,
        started_at: row.try_get("started_at")?,
        duration_seconds: row.try_get("duration_seconds")?,
        outcome: row.try_get("outcome")?,
        status: row.try_get("status")?,
        callback_at: row.try_get("callback_at")?,
        callback_overdue: row.try_get("callback_overdue")?,
        note: row.try_get("note")?,
        recordings_total: row.try_get("recordings_total")?,
        recordings_active: row.try_get("recordings_active")?,
        closed_at: row.try_get("closed_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn recording_from_row(row: &sqlx::postgres::PgRow) -> Result<RecordingRow, ApiError> {
    Ok(RecordingRow {
        id: row.try_get("id")?,
        call_log_id: row.try_get("call_log_id")?,
        call_direction: row.try_get("call_direction")?,
        call_status: row.try_get("call_status")?,
        call_started_at: row.try_get("call_started_at")?,
        recording_reference: row.try_get("recording_reference")?,
        recording_hash_sha256: row.try_get("recording_hash_sha256")?,
        duration_seconds: row.try_get("duration_seconds")?,
        retention_until: row.try_get("retention_until")?,
        retention_due: row.try_get("retention_due")?,
        status: row.try_get("status")?,
        purged_at: row.try_get("purged_at")?,
        created_by_name: row.try_get("created_by_name")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// Filters for the call log list. The phone
/// filter is the last four digits only, so a
/// full number never travels in a query string
/// or lands in a request log.
pub struct CallFilter<'a> {
    pub status: Option<&'a str>,
    pub direction: Option<&'a str>,
    pub outcome: Option<&'a str>,
    pub staff_user_id: Option<&'a str>,
    pub lead_id: Option<&'a str>,
    pub phone_last4: Option<&'a str>,
}

pub async fn list_calls(
    pool: &PgPool,
    center_id: &str,
    filter: &CallFilter<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CallRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM call_logs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR status = $2) \
           AND ($3::text IS NULL OR direction = $3) \
           AND ($4::text IS NULL OR outcome = $4) \
           AND ($5::text IS NULL \
                OR staff_user_id = $5::uuid) \
           AND ($6::text IS NULL OR lead_id = $6::uuid) \
           AND ($7::text IS NULL \
                OR phone_last4 = $7)",
    )
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.direction)
    .bind(filter.outcome)
    .bind(filter.staff_user_id)
    .bind(filter.lead_id)
    .bind(filter.phone_last4)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CALL_COLUMNS} {CALL_FROM} \
         WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR c.status = $2) \
           AND ($3::text IS NULL OR c.direction = $3) \
           AND ($4::text IS NULL OR c.outcome = $4) \
           AND ($5::text IS NULL \
                OR c.staff_user_id = $5::uuid) \
           AND ($6::text IS NULL OR c.lead_id = $6::uuid) \
           AND ($7::text IS NULL \
                OR c.phone_last4 = $7) \
         ORDER BY (c.status = 'follow_up') DESC, \
                  c.callback_at ASC NULLS LAST, \
                  c.started_at DESC, c.id DESC \
         LIMIT $8 OFFSET $9"
    )))
    .bind(center_id)
    .bind(filter.status)
    .bind(filter.direction)
    .bind(filter.outcome)
    .bind(filter.staff_user_id)
    .bind(filter.lead_id)
    .bind(filter.phone_last4)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut calls = Vec::with_capacity(rows.len());
    for row in &rows {
        calls.push(call_from_row(row)?);
    }
    Ok((calls, total))
}

pub async fn get_call(
    pool: &PgPool,
    center_id: &str,
    call_id: &str,
) -> Result<Option<CallRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CALL_COLUMNS} {CALL_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(call_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(call_from_row).transpose()
}

/// Validated call fields ready to persist. The
/// phone is already reduced to its last four
/// digits plus hash by the service.
pub struct CallFields {
    pub lead_id: Option<String>,
    pub appointment_id: Option<String>,
    pub direction: String,
    pub purpose: String,
    pub contact_name: Option<String>,
    pub phone_last4: String,
    pub phone_hash_sha256: String,
    pub staff_user_id: String,
    pub started_at: String,
    pub duration_seconds: i32,
    pub outcome: String,
    pub callback_at: Option<String>,
    pub note: Option<String>,
}

impl CallFields {
    /// A stated callback time opens the log as
    /// `follow_up`; without one it is `logged`.
    pub fn initial_status(&self) -> &'static str {
        if self.callback_at.is_some() {
            "follow_up"
        } else {
            "logged"
        }
    }
}

pub async fn insert_call_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    fields: &CallFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO call_logs \
             (center_id, lead_id, appointment_id, \
              direction, purpose, contact_name, \
              phone_last4, phone_hash_sha256, \
              staff_user_id, started_at, \
              duration_seconds, outcome, status, \
              callback_at, note, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5, \
                 $6, $7, $8, $9::uuid, $10::timestamptz, \
                 $11, $12, $13, $14::timestamptz, $15, \
                 $16::uuid, $16::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(&fields.lead_id)
    .bind(&fields.appointment_id)
    .bind(&fields.direction)
    .bind(&fields.purpose)
    .bind(&fields.contact_name)
    .bind(&fields.phone_last4)
    .bind(&fields.phone_hash_sha256)
    .bind(&fields.staff_user_id)
    .bind(&fields.started_at)
    .bind(fields.duration_seconds)
    .bind(&fields.outcome)
    .bind(fields.initial_status())
    .bind(&fields.callback_at)
    .bind(&fields.note)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_call_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    call_id: &str,
    fields: &CallFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_logs SET \
             lead_id = $3::uuid, \
             appointment_id = $4::uuid, \
             direction = $5, purpose = $6, \
             contact_name = $7, phone_last4 = $8, \
             phone_hash_sha256 = $9, \
             staff_user_id = $10::uuid, \
             started_at = $11::timestamptz, \
             duration_seconds = $12, outcome = $13, \
             status = $14, \
             callback_at = $15::timestamptz, \
             note = $16, \
             updated_at = now(), updated_by = $17::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(call_id)
    .bind(center_id)
    .bind(&fields.lead_id)
    .bind(&fields.appointment_id)
    .bind(&fields.direction)
    .bind(&fields.purpose)
    .bind(&fields.contact_name)
    .bind(&fields.phone_last4)
    .bind(&fields.phone_hash_sha256)
    .bind(&fields.staff_user_id)
    .bind(&fields.started_at)
    .bind(fields.duration_seconds)
    .bind(&fields.outcome)
    .bind(fields.initial_status())
    .bind(&fields.callback_at)
    .bind(&fields.note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one call row and returns the fields the
/// lifecycle transitions decide on, so concurrent
/// transitions serialize per call.
pub struct LockedCall {
    pub direction: String,
    pub purpose: String,
    pub outcome: String,
    pub status: String,
    pub phone_last4: String,
    pub phone_hash_sha256: String,
    pub duration_seconds: i32,
    pub recordings_total: i64,
}

pub async fn lock_call_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    call_id: &str,
) -> Result<Option<LockedCall>, ApiError> {
    let row = sqlx::query(
        "SELECT c.direction, c.purpose, c.outcome, \
                c.status, c.phone_last4, \
                c.phone_hash_sha256, c.duration_seconds, \
                (SELECT count(*) FROM call_recordings r \
                 WHERE r.call_log_id = c.id \
                   AND r.deleted_at IS NULL) \
                    AS recordings_total \
         FROM call_logs c \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL FOR UPDATE OF c",
    )
    .bind(call_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedCall {
            direction: row.try_get("direction")?,
            purpose: row.try_get("purpose")?,
            outcome: row.try_get("outcome")?,
            status: row.try_get("status")?,
            phone_last4: row.try_get("phone_last4")?,
            phone_hash_sha256: row.try_get("phone_hash_sha256")?,
            duration_seconds: row.try_get("duration_seconds")?,
            recordings_total: row.try_get("recordings_total")?,
        })
    })
    .transpose()
}

/// Moves one open call to `follow_up` with its
/// callback time, optionally replacing the note.
pub async fn set_follow_up_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    call_id: &str,
    callback_at: &str,
    note: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_logs SET \
             status = 'follow_up', \
             callback_at = $3::timestamptz, \
             note = COALESCE($4, note), \
             closed_at = NULL, closed_by = NULL, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(call_id)
    .bind(center_id)
    .bind(callback_at)
    .bind(note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Closes one open call, optionally restating
/// the outcome and note. The callback time is
/// kept as history.
pub async fn close_call_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    call_id: &str,
    outcome: Option<&str>,
    note: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_logs SET \
             status = 'closed', \
             outcome = COALESCE($3, outcome), \
             note = COALESCE($4, note), \
             closed_at = now(), closed_by = $5::uuid, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(call_id)
    .bind(center_id)
    .bind(outcome)
    .bind(note)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Reopens one closed call as `logged`, or as
/// `follow_up` when a callback time is stated.
pub async fn reopen_call_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    call_id: &str,
    callback_at: Option<&str>,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_logs SET \
             status = CASE WHEN $3::text IS NULL \
                           THEN 'logged' \
                           ELSE 'follow_up' END, \
             callback_at = $3::timestamptz, \
             closed_at = NULL, closed_by = NULL, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(call_id)
    .bind(center_id)
    .bind(callback_at)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn delete_call_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    call_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_logs SET deleted_at = now(), \
             deleted_by = $3::uuid, updated_at = now(), \
             updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(call_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Whether an active staff account of this
/// center exists (same rule as appointments).
pub async fn staff_exists_tx(
    tx: &mut Tx<'_>,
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

/// Whether a live CRM lead of this center
/// exists.
pub async fn lead_exists_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    lead_id: &str,
) -> Result<bool, ApiError> {
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS ( \
             SELECT 1 FROM crm_leads \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL)",
    )
    .bind(lead_id)
    .bind(center_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(exists)
}

/// The lead linked to one live appointment of
/// this center: `None` when the appointment does
/// not exist here, `Some(None)` when it exists
/// without a lead.
pub async fn appointment_lead_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    appointment_id: &str,
) -> Result<Option<Option<String>>, ApiError> {
    let row = sqlx::query(
        "SELECT lead_id::text AS lead_id \
         FROM consultation_appointments \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(appointment_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        row.try_get::<Option<String>, _>("lead_id")
            .map_err(ApiError::from)
    })
    .transpose()
}

/// Whether another live recording of this center
/// already uses the reference.
pub async fn recording_reference_taken(
    pool: &PgPool,
    center_id: &str,
    reference: &str,
    except_id: Option<&str>,
) -> Result<bool, ApiError> {
    let found: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM call_recordings \
         WHERE center_id = $1::uuid \
           AND recording_reference = $2 \
           AND deleted_at IS NULL \
           AND ($3::text IS NULL OR id <> $3::uuid)",
    )
    .bind(center_id)
    .bind(reference)
    .bind(except_id)
    .fetch_optional(pool)
    .await?;
    Ok(found.is_some())
}

pub async fn list_call_recordings(
    pool: &PgPool,
    center_id: &str,
    call_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RecordingRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM call_recordings \
         WHERE center_id = $1::uuid \
           AND call_log_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(center_id)
    .bind(call_id)
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RECORDING_COLUMNS} {RECORDING_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.call_log_id = $2::uuid \
           AND r.deleted_at IS NULL \
         ORDER BY r.retention_until ASC, \
                  r.created_at DESC, r.id DESC \
         LIMIT $3 OFFSET $4"
    )))
    .bind(center_id)
    .bind(call_id)
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut recordings = Vec::with_capacity(rows.len());
    for row in &rows {
        recordings.push(recording_from_row(row)?);
    }
    Ok((recordings, total))
}

pub async fn list_recordings(
    pool: &PgPool,
    center_id: &str,
    status: Option<&str>,
    retention_filter: RetentionFilter,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RecordingRow>, i64), ApiError> {
    let total: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM call_recordings r \
         JOIN call_logs c ON c.id = r.call_log_id \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND (NOT $3 OR (r.status = 'active' \
                AND r.retention_until < CURRENT_DATE))",
    )
    .bind(center_id)
    .bind(status)
    .bind(retention_filter.due_only())
    .fetch_one(pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RECORDING_COLUMNS} {RECORDING_FROM} \
         WHERE r.center_id = $1::uuid \
           AND r.deleted_at IS NULL \
           AND c.deleted_at IS NULL \
           AND ($2::text IS NULL OR r.status = $2) \
           AND (NOT $3 OR (r.status = 'active' \
                AND r.retention_until < CURRENT_DATE)) \
         ORDER BY (r.status = 'active') DESC, \
                  r.retention_until ASC, r.id DESC \
         LIMIT $4 OFFSET $5"
    )))
    .bind(center_id)
    .bind(status)
    .bind(retention_filter.due_only())
    .bind(limit)
    .bind(offset)
    .fetch_all(pool)
    .await?;
    let mut recordings = Vec::with_capacity(rows.len());
    for row in &rows {
        recordings.push(recording_from_row(row)?);
    }
    Ok((recordings, total))
}

pub async fn get_recording(
    pool: &PgPool,
    center_id: &str,
    recording_id: &str,
) -> Result<Option<RecordingRow>, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RECORDING_COLUMNS} {RECORDING_FROM} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid \
           AND r.deleted_at IS NULL"
    )))
    .bind(recording_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.as_ref().map(recording_from_row).transpose()
}

/// Validated recording fields ready to persist.
/// Only the reference and hash are registered,
/// never the recording file.
pub struct RecordingFields {
    pub recording_reference: String,
    pub recording_hash_sha256: String,
    pub duration_seconds: Option<i32>,
    pub retention_until: String,
}

pub async fn insert_recording_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    call_id: &str,
    fields: &RecordingFields,
) -> Result<String, ApiError> {
    let id: String = sqlx::query_scalar(
        "INSERT INTO call_recordings \
             (center_id, call_log_id, \
              recording_reference, \
              recording_hash_sha256, \
              duration_seconds, retention_until, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, \
                 $6::date, $7::uuid, $7::uuid) \
         RETURNING id::text",
    )
    .bind(center_id)
    .bind(call_id)
    .bind(&fields.recording_reference)
    .bind(&fields.recording_hash_sha256)
    .bind(fields.duration_seconds)
    .bind(&fields.retention_until)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(id)
}

pub async fn update_recording_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    recording_id: &str,
    fields: &RecordingFields,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_recordings SET \
             recording_reference = $3, \
             recording_hash_sha256 = $4, \
             duration_seconds = $5, \
             retention_until = $6::date, \
             updated_at = now(), updated_by = $7::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(recording_id)
    .bind(center_id)
    .bind(&fields.recording_reference)
    .bind(&fields.recording_hash_sha256)
    .bind(fields.duration_seconds)
    .bind(&fields.retention_until)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Locks one recording row and returns its call
/// id, status and whether its retention date
/// has passed.
pub struct LockedRecording {
    pub call_log_id: String,
    pub status: String,
    pub retention_due: bool,
}

pub async fn lock_recording_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    recording_id: &str,
) -> Result<Option<LockedRecording>, ApiError> {
    let row = sqlx::query(
        "SELECT call_log_id::text AS call_log_id, \
                status, \
                (retention_until < CURRENT_DATE) \
                    AS retention_due \
         FROM call_recordings \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(recording_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    row.map(|row| {
        Ok::<_, ApiError>(LockedRecording {
            call_log_id: row.try_get("call_log_id")?,
            status: row.try_get("status")?,
            retention_due: row.try_get("retention_due")?,
        })
    })
    .transpose()
}

/// Purges one recording reference after its
/// retention date: the reference is cleared and
/// the hash stays as a tombstone. Deleting the
/// recording held elsewhere stays with whoever
/// holds it; nothing here reaches it.
pub async fn purge_recording_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    recording_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "UPDATE call_recordings SET \
             status = 'purged', \
             recording_reference = NULL, \
             purged_at = now(), purged_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(recording_id)
    .bind(center_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, center_id: &str) -> Result<SummaryRow, ApiError> {
    let row = sqlx::query(
        "SELECT \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) AS calls_total, \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND direction = 'inbound') \
               AS calls_inbound, \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND direction = 'outbound') \
               AS calls_outbound, \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'logged') AS calls_logged, \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'follow_up') \
               AS calls_follow_up, \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'closed') AS calls_closed, \
           (SELECT count(*) FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL \
              AND status = 'follow_up' \
              AND callback_at IS NOT NULL \
              AND callback_at < now()) \
               AS callbacks_overdue, \
           (SELECT COALESCE( \
                sum(duration_seconds::bigint), 0)::bigint \
            FROM call_logs \
            WHERE center_id = $1::uuid \
              AND deleted_at IS NULL) \
               AS duration_seconds_total, \
           (SELECT count(*) FROM call_recordings r \
            JOIN call_logs c ON c.id = r.call_log_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND c.deleted_at IS NULL) \
               AS recordings_total, \
           (SELECT count(*) FROM call_recordings r \
            JOIN call_logs c ON c.id = r.call_log_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND c.deleted_at IS NULL \
              AND r.status = 'active') \
               AS recordings_active, \
           (SELECT count(*) FROM call_recordings r \
            JOIN call_logs c ON c.id = r.call_log_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND c.deleted_at IS NULL \
              AND r.status = 'purged') \
               AS recordings_purged, \
           (SELECT count(*) FROM call_recordings r \
            JOIN call_logs c ON c.id = r.call_log_id \
            WHERE r.center_id = $1::uuid \
              AND r.deleted_at IS NULL \
              AND c.deleted_at IS NULL \
              AND r.status = 'active' \
              AND r.retention_until < CURRENT_DATE) \
               AS recordings_retention_due",
    )
    .bind(center_id)
    .fetch_one(pool)
    .await?;
    Ok(SummaryRow {
        calls_total: row.try_get("calls_total")?,
        calls_inbound: row.try_get("calls_inbound")?,
        calls_outbound: row.try_get("calls_outbound")?,
        calls_logged: row.try_get("calls_logged")?,
        calls_follow_up: row.try_get("calls_follow_up")?,
        calls_closed: row.try_get("calls_closed")?,
        callbacks_overdue: row.try_get("callbacks_overdue")?,
        duration_seconds_total: row.try_get("duration_seconds_total")?,
        recordings_total: row.try_get("recordings_total")?,
        recordings_active: row.try_get("recordings_active")?,
        recordings_purged: row.try_get("recordings_purged")?,
        recordings_retention_due: row.try_get("recordings_retention_due")?,
    })
}

pub async fn audit_tx(
    tx: &mut Tx<'_>,
    center_id: &str,
    user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
    metadata: serde_json::Value,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb)",
    )
    .bind(center_id)
    .bind(user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}
