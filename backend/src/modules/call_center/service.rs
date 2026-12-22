//! Service layer for the call center and
//! consultation recording registry (feature 73):
//! inbound and outbound consultation call logs
//! with a logged / `follow_up` / closed
//! lifecycle, callback times and recording
//! references with retention. Handlers
//! authenticate and check the permission; this
//! layer re-checks the matrix role from the
//! caller's roles, so a custom role holding a
//! permission alone reaches nothing.
//!
//! Boundary: the registry connects to no
//! telephone exchange, places no call, sends no
//! SMS or message and records no audio. Staff
//! log each call by hand; only the recording
//! reference and its SHA-256 hash are stored,
//! never a recording file. CRM leads keep the
//! admissions funnel and consultation
//! appointments keep scheduling; a call log may
//! link to either and moves neither.
//!
//! Phone minimisation: the full number is
//! stated once, normalised like a CRM lead
//! phone, and reduced to its last four digits
//! plus a SHA-256 hash of
//! `"<center_id>:<normalised digits>"`. The full
//! number is never stored, returned or audited.
//!
//! Assumptions pending the owner's word: the
//! direction, purpose and outcome lists, the
//! lifecycle (a callback time on create opens
//! the log as `follow_up`; close from
//! logged/`follow_up`; reopen from closed; edit
//! only while open; soft-delete only a logged
//! call with no recording), the phone
//! hash-plus-last-four model, a duration of
//! 0-14400 seconds that must be 0 for
//! `no_answer`/`busy`/`wrong_number`, the
//! recording retention model (date-only
//! `retention_until`, purge only after that
//! date, purge clears the reference and keeps
//! the hash) and the roles.

use axum::http::StatusCode;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::appointments::service::parse_rfc3339_seconds;
use crate::modules::call_center::repository::{
    self, CallFields, CallFilter, CallRow, RecordingFields, RecordingRow, SummaryRow,
};

pub const DIRECTIONS: [&str; 2] = ["inbound", "outbound"];
pub const PURPOSES: [&str; 6] = [
    "admissions",
    "course_info",
    "tuition",
    "schedule",
    "complaint",
    "other",
];
pub const OUTCOMES: [&str; 6] = [
    "connected",
    "no_answer",
    "busy",
    "wrong_number",
    "callback_requested",
    "other",
];
pub const CALL_STATUSES: [&str; 3] = ["logged", "follow_up", "closed"];
pub const RECORDING_STATUSES: [&str; 2] = ["active", "purged"];

/// Roles that may read and manage the registry.
/// Coordinators run the consultation calls, so
/// they manage as well as read.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    pub fn is_manager(&self) -> bool {
        self.roles
            .iter()
            .any(|role| MANAGER_ROLES.contains(&role.as_str()))
    }
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn call_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CALL_LOG_NOT_FOUND",
        "The requested call log does not exist.",
    )
}

fn recording_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CALL_RECORDING_NOT_FOUND",
        "The requested call recording does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CALL_CENTER_INVALID_TRANSITION",
        "The call log or recording cannot move to that state from its current state.",
    )
}

fn staff_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CALL_CENTER_STAFF_NOT_FOUND",
        "The staff member in charge is not an active staff account of this center.",
    )
}

fn lead_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CALL_CENTER_LEAD_NOT_FOUND",
        "The linked CRM lead does not exist in this center.",
    )
}

fn appointment_not_found() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CALL_CENTER_APPOINTMENT_NOT_FOUND",
        "The linked consultation appointment does not exist in this center.",
    )
}

fn link_mismatch() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CALL_CENTER_LINK_MISMATCH",
        "The linked appointment belongs to a different CRM lead than the one stated.",
    )
}

fn reference_taken() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "CALL_RECORDING_REFERENCE_ALREADY_EXISTS",
        "Another recording of this center already uses that reference.",
    )
}

fn retention_not_due() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "CALL_RECORDING_RETENTION_NOT_DUE",
        "The recording retention date has not passed yet, so its reference cannot be purged.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One consultation call stated by staff. The
/// full `phone_number` is reduced to its last
/// four digits plus a hash and never stored; on
/// update it may be omitted to keep the stored
/// tail and hash.
pub struct CallInput {
    pub lead_id: Option<String>,
    pub appointment_id: Option<String>,
    pub direction: Option<String>,
    pub purpose: Option<String>,
    pub contact_name: Option<String>,
    pub phone_number: Option<String>,
    pub staff_user_id: String,
    pub started_at: String,
    pub duration_seconds: Option<i32>,
    pub outcome: Option<String>,
    pub callback_at: Option<String>,
    pub note: Option<String>,
}

/// Schedule or move the callback of one open
/// call.
pub struct FollowUpInput {
    pub callback_at: String,
    pub note: Option<String>,
}

/// Close one open call, optionally restating the
/// outcome and note.
pub struct CloseInput {
    pub outcome: Option<String>,
    pub note: Option<String>,
}

/// Reopen one closed call, optionally straight
/// into `follow_up` with a callback time.
pub struct ReopenInput {
    pub callback_at: Option<String>,
}

/// One recording reference stated by staff. The
/// recording file itself is never uploaded
/// here: only its reference, SHA-256 hash and
/// retention date are registered.
pub struct RecordingInput {
    pub recording_reference: String,
    pub recording_hash_sha256: String,
    pub duration_seconds: Option<i32>,
    pub retention_until: String,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(value: &str, max: usize, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if cleaned.is_empty() || cleaned.chars().count() > max {
        return Err(ApiError::validation(message));
    }
    Ok(cleaned)
}

fn clean_optional(
    value: Option<String>,
    max: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else if cleaned.chars().count() > max {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(cleaned))
            }
        }
    }
}

fn clean_choice(
    value: Option<String>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    match value {
        None => Ok(default.to_string()),
        Some(raw) => {
            let cleaned = raw.trim().to_string();
            if allowed.contains(&cleaned.as_str()) {
                Ok(cleaned)
            } else {
                Err(ApiError::validation(message))
            }
        }
    }
}

fn clean_required_choice(
    value: &str,
    allowed: &[&str],
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if allowed.contains(&cleaned.as_str()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn parse_id(value: &str) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation("The id must be a UUID."))
    }
}

fn clean_optional_id(
    value: Option<String>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 36, message)? {
        None => Ok(None),
        Some(cleaned) if uuid::Uuid::parse_str(&cleaned).is_ok() => Ok(Some(cleaned)),
        Some(_) => Err(ApiError::validation(message)),
    }
}

/// Normalises a stated phone number the same way
/// CRM leads do: separators stripped, a leading
/// `+84`/`84` country code folded to the
/// domestic `0` form, 8-15 digits accepted. The
/// result is only ever hashed and tailed; it is
/// never stored.
pub fn normalize_phone(value: &str) -> Result<String, ApiError> {
    let invalid = || ApiError::validation("phoneNumber must be 8-15 digits.");
    let display = value.trim();
    if display.is_empty() || display.chars().count() > 20 {
        return Err(invalid());
    }
    let mut digits = String::new();
    for (index, ch) in display.chars().enumerate() {
        match ch {
            '0'..='9' => digits.push(ch),
            '+' if index == 0 => {}
            ' ' | '.' | '-' | '(' | ')' => {}
            _ => return Err(invalid()),
        }
    }
    let normalized = match digits.strip_prefix("84") {
        Some(rest) if rest.len() == 9 => format!("0{rest}"),
        _ => digits,
    };
    if !(8..=15).contains(&normalized.len()) {
        return Err(invalid());
    }
    Ok(normalized)
}

/// SHA-256 of `"<center_id>:<normalised digits>"`
/// as lowercase hex. The center prefix keeps the
/// same number from correlating across centers;
/// the hash is still personal data (a phone
/// number has a small search space) and only
/// avoids storing or showing the full number.
pub fn phone_hash(center_id: &str, normalized_phone: &str) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(format!("{center_id}:{normalized_phone}").as_bytes());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Reduces a stated phone number to the stored
/// pair: last four digits plus hash.
pub fn reduce_phone(center_id: &str, value: &str) -> Result<(String, String), ApiError> {
    let normalized = normalize_phone(value)?;
    let last4 = normalized[normalized.len() - 4..].to_string();
    Ok((last4, phone_hash(center_id, &normalized)))
}

/// A SHA-256 hash is exactly 64 hexadecimal
/// characters; it is normalized to lowercase so
/// the same recording always registers
/// identically.
pub fn clean_sha256(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    if cleaned.len() == 64 && cleaned.chars().all(|ch| ch.is_ascii_hexdigit()) {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "recordingHashSha256 must be 64 hexadecimal characters.",
        ))
    }
}

/// Whether a `YYYY-MM-DD` string is a real
/// calendar date, leap years included. The
/// retention date is date-only by design, so no
/// timezone conversion can shift it.
pub fn is_valid_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<u32> { value[range].parse().ok() };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let month_days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    day <= month_days
}

fn clean_timestamp(value: &str, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    if parse_rfc3339_seconds(&cleaned).is_some() {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

fn clean_optional_timestamp(
    value: Option<String>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match clean_optional(value, 40, message)? {
        None => Ok(None),
        Some(cleaned) => Ok(Some(clean_timestamp(&cleaned, message)?)),
    }
}

fn clean_duration(value: Option<i32>, outcome: &str) -> Result<i32, ApiError> {
    let duration = value.unwrap_or(0);
    if !(0..=14400).contains(&duration) {
        return Err(ApiError::validation(
            "durationSeconds must be between 0 and 14400.",
        ));
    }
    if matches!(outcome, "no_answer" | "busy" | "wrong_number") && duration != 0 {
        return Err(ApiError::validation(
            "durationSeconds must be 0 when the call was not answered.",
        ));
    }
    Ok(duration)
}

/// Validates the stated links inside the write
/// transaction: the staff member is an active
/// staff account of this center, a stated lead
/// and appointment exist here, and a stated lead
/// matches the appointment's lead when both are
/// stated.
async fn validate_links_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    fields: &CallFields,
) -> Result<(), ApiError> {
    if !repository::staff_exists_tx(tx, &caller.center_id, &fields.staff_user_id).await? {
        return Err(staff_not_found());
    }
    if let Some(lead_id) = &fields.lead_id {
        if !repository::lead_exists_tx(tx, &caller.center_id, lead_id).await? {
            return Err(lead_not_found());
        }
    }
    if let Some(appointment_id) = &fields.appointment_id {
        let appointment_lead =
            repository::appointment_lead_tx(tx, &caller.center_id, appointment_id)
                .await?
                .ok_or_else(appointment_not_found)?;
        if let (Some(stated), Some(linked)) = (&fields.lead_id, &appointment_lead) {
            if stated != linked {
                return Err(link_mismatch());
            }
        }
    }
    Ok(())
}

/// Validates one stated call. `existing_phone`
/// carries the stored tail and hash on update so
/// an edit may omit the full number; on create
/// the number is required.
fn validate_call_fields(
    caller: &Caller,
    input: CallInput,
    existing_phone: Option<(String, String)>,
) -> Result<CallFields, ApiError> {
    let outcome = clean_choice(
        input.outcome,
        &OUTCOMES,
        "connected",
        "outcome must be connected, no_answer, busy, wrong_number, callback_requested or other.",
    )?;
    let (phone_last4, phone_hash_sha256) =
        match clean_optional(input.phone_number, 20, "phoneNumber must be 8-15 digits.")? {
            Some(stated) => reduce_phone(&caller.center_id, &stated)?,
            None => existing_phone.ok_or_else(|| {
                ApiError::validation("phoneNumber is required when logging a call.")
            })?,
        };
    Ok(CallFields {
        lead_id: clean_optional_id(input.lead_id, "leadId must be a CRM lead id.")?,
        appointment_id: clean_optional_id(
            input.appointment_id,
            "appointmentId must be a consultation appointment id.",
        )?,
        direction: clean_choice(
            input.direction,
            &DIRECTIONS,
            "inbound",
            "direction must be inbound or outbound.",
        )?,
        purpose: clean_choice(
            input.purpose,
            &PURPOSES,
            "other",
            "purpose must be admissions, course_info, tuition, schedule, complaint or other.",
        )?,
        contact_name: clean_optional(
            input.contact_name,
            200,
            "contactName must be at most 200 characters.",
        )?,
        phone_last4,
        phone_hash_sha256,
        staff_user_id: parse_id(input.staff_user_id.trim())
            .map_err(|_| ApiError::validation("staffUserId must be a user id."))?,
        started_at: clean_timestamp(
            &input.started_at,
            "startedAt must be an RFC 3339 timestamp with an offset.",
        )?,
        duration_seconds: clean_duration(input.duration_seconds, &outcome)?,
        outcome,
        callback_at: clean_optional_timestamp(
            input.callback_at,
            "callbackAt must be an RFC 3339 timestamp with an offset.",
        )?,
        note: clean_optional(input.note, 2000, "note must be at most 2000 characters.")?,
    })
}

async fn validate_recording_fields(
    pool: &PgPool,
    caller: &Caller,
    input: RecordingInput,
    except_id: Option<&str>,
) -> Result<RecordingFields, ApiError> {
    let recording_reference = clean_label(
        &input.recording_reference,
        500,
        "recordingReference must be 1-500 characters.",
    )?;
    if repository::recording_reference_taken(
        pool,
        &caller.center_id,
        &recording_reference,
        except_id,
    )
    .await?
    {
        return Err(reference_taken());
    }
    let retention_until = clean_label(
        &input.retention_until,
        10,
        "retentionUntil must be a YYYY-MM-DD date.",
    )?;
    if !is_valid_date(&retention_until) {
        return Err(ApiError::validation(
            "retentionUntil must be a real YYYY-MM-DD date.",
        ));
    }
    let duration_seconds = match input.duration_seconds {
        None => None,
        Some(duration) if (0..=14400).contains(&duration) => Some(duration),
        Some(_) => {
            return Err(ApiError::validation(
                "durationSeconds must be between 0 and 14400.",
            ))
        }
    };
    Ok(RecordingFields {
        recording_reference,
        recording_hash_sha256: clean_sha256(&input.recording_hash_sha256)?,
        duration_seconds,
        retention_until,
    })
}

/// Audit metadata for one call: kinds and status
/// only -- never a phone number or its tail, a
/// contact name or a note.
fn call_audit(fields: &CallFields, status: &str) -> serde_json::Value {
    serde_json::json!({
        "direction": fields.direction,
        "purpose": fields.purpose,
        "outcome": fields.outcome,
        "status": status,
        "durationSeconds": fields.duration_seconds,
        "hasLead": fields.lead_id.is_some(),
        "hasAppointment": fields.appointment_id.is_some(),
        "hasCallback": fields.callback_at.is_some(),
    })
}

// ---------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------

/// List filters stated by the handler. The
/// phone filter is the last four digits only:
/// a full number in a query string would land
/// in request logs, which the hash-plus-tail
/// model exists to avoid.
pub struct CallListFilter {
    pub status: Option<String>,
    pub direction: Option<String>,
    pub outcome: Option<String>,
    pub staff_user_id: Option<String>,
    pub lead_id: Option<String>,
    pub phone_last4: Option<String>,
}

pub async fn list_calls(
    pool: &PgPool,
    caller: &Caller,
    filter: CallListFilter,
    limit: i64,
    offset: i64,
) -> Result<(Vec<CallRow>, i64), ApiError> {
    require_manager(caller)?;
    let status = filter
        .status
        .as_deref()
        .map(|value| {
            clean_required_choice(
                value,
                &CALL_STATUSES,
                "status must be logged, follow_up or closed.",
            )
        })
        .transpose()?;
    let direction = filter
        .direction
        .as_deref()
        .map(|value| {
            clean_required_choice(value, &DIRECTIONS, "direction must be inbound or outbound.")
        })
        .transpose()?;
    let outcome = filter
        .outcome
        .as_deref()
        .map(|value| {
            clean_required_choice(
                value,
                &OUTCOMES,
                "outcome must be connected, no_answer, busy, wrong_number, callback_requested or other.",
            )
        })
        .transpose()?;
    let staff_user_id = clean_optional_id(filter.staff_user_id, "staffUserId must be a user id.")?;
    let lead_id = clean_optional_id(filter.lead_id, "leadId must be a CRM lead id.")?;
    let phone_last4 = match clean_optional(
        filter.phone_last4,
        4,
        "phoneLast4 must be the last four digits.",
    )? {
        None => None,
        Some(stated) if stated.len() == 4 && stated.chars().all(|ch| ch.is_ascii_digit()) => {
            Some(stated)
        }
        Some(_) => {
            return Err(ApiError::validation(
                "phoneLast4 must be the last four digits.",
            ))
        }
    };
    repository::list_calls(
        pool,
        &caller.center_id,
        &CallFilter {
            status: status.as_deref(),
            direction: direction.as_deref(),
            outcome: outcome.as_deref(),
            staff_user_id: staff_user_id.as_deref(),
            lead_id: lead_id.as_deref(),
            phone_last4: phone_last4.as_deref(),
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_call(pool: &PgPool, caller: &Caller, call_id: &str) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    repository::get_call(pool, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)
}

pub async fn create_call(
    pool: &PgPool,
    caller: &Caller,
    input: CallInput,
) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_call_fields(caller, input, None)?;
    let mut tx = pool.begin().await?;
    validate_links_tx(&mut tx, caller, &fields).await?;
    let call_id =
        repository::insert_call_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.call_logged",
        "call_log",
        &call_id,
        call_audit(&fields, fields.initial_status()),
    )
    .await?;
    tx.commit().await?;
    get_call(pool, caller, &call_id).await
}

/// Replaces one open call. A closed call is
/// history and must be reopened before it can
/// be edited; the phone number may be omitted
/// to keep the stored tail and hash.
pub async fn update_call(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
    input: CallInput,
) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_call_tx(&mut tx, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)?;
    if locked.status == "closed" {
        return Err(invalid_transition());
    }
    let fields = validate_call_fields(
        caller,
        input,
        Some((locked.phone_last4, locked.phone_hash_sha256)),
    )?;
    validate_links_tx(&mut tx, caller, &fields).await?;
    repository::update_call_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &call_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.call_updated",
        "call_log",
        &call_id,
        call_audit(&fields, fields.initial_status()),
    )
    .await?;
    tx.commit().await?;
    get_call(pool, caller, &call_id).await
}

/// Schedules or moves the callback of one open
/// call, moving it to `follow_up`.
pub async fn follow_up_call(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
    input: FollowUpInput,
) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let callback_at = clean_timestamp(
        &input.callback_at,
        "callbackAt must be an RFC 3339 timestamp with an offset.",
    )?;
    let note = clean_optional(input.note, 2000, "note must be at most 2000 characters.")?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_call_tx(&mut tx, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)?;
    if locked.status == "closed" {
        return Err(invalid_transition());
    }
    repository::set_follow_up_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &call_id,
        &callback_at,
        note.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.call_follow_up",
        "call_log",
        &call_id,
        serde_json::json!({
            "direction": locked.direction,
            "purpose": locked.purpose,
            "outcome": locked.outcome,
            "status": "follow_up",
            "hasNote": note.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_call(pool, caller, &call_id).await
}

/// Closes one open call, optionally restating
/// its outcome and note.
pub async fn close_call(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
    input: CloseInput,
) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let outcome = input
        .outcome
        .as_deref()
        .map(|value| {
            clean_required_choice(
                value,
                &OUTCOMES,
                "outcome must be connected, no_answer, busy, wrong_number, callback_requested or other.",
            )
        })
        .transpose()?;
    let note = clean_optional(input.note, 2000, "note must be at most 2000 characters.")?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_call_tx(&mut tx, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)?;
    if locked.status == "closed" {
        return Err(invalid_transition());
    }
    if let Some(outcome) = &outcome {
        // Restating the outcome as unanswered
        // would break the duration rule the
        // create/edit path enforces.
        clean_duration(Some(locked.duration_seconds), outcome)?;
    }
    repository::close_call_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &call_id,
        outcome.as_deref(),
        note.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.call_closed",
        "call_log",
        &call_id,
        serde_json::json!({
            "direction": locked.direction,
            "purpose": locked.purpose,
            "outcome": outcome.as_deref().unwrap_or(&locked.outcome),
            "status": "closed",
            "hasNote": note.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_call(pool, caller, &call_id).await
}

/// Reopens one closed call as `logged`, or as
/// `follow_up` when a callback time is stated.
pub async fn reopen_call(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
    input: ReopenInput,
) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let callback_at = clean_optional_timestamp(
        input.callback_at,
        "callbackAt must be an RFC 3339 timestamp with an offset.",
    )?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_call_tx(&mut tx, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)?;
    if locked.status != "closed" {
        return Err(invalid_transition());
    }
    let status = if callback_at.is_some() {
        "follow_up"
    } else {
        "logged"
    };
    repository::reopen_call_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &call_id,
        callback_at.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.call_reopened",
        "call_log",
        &call_id,
        serde_json::json!({
            "direction": locked.direction,
            "purpose": locked.purpose,
            "outcome": locked.outcome,
            "status": status,
            "hasCallback": callback_at.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_call(pool, caller, &call_id).await
}

/// Soft-deletes one logged call that has no
/// recording yet; a call that entered follow-up
/// or was closed stays as history.
pub async fn delete_call(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
) -> Result<CallRow, ApiError> {
    require_manager(caller)?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    let call = get_call(pool, caller, &call_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_call_tx(&mut tx, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)?;
    if locked.status != "logged" || locked.recordings_total > 0 {
        return Err(invalid_transition());
    }
    repository::delete_call_tx(&mut tx, &caller.center_id, &caller.user_id, &call_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.call_deleted",
        "call_log",
        &call_id,
        serde_json::json!({
            "direction": locked.direction,
            "purpose": locked.purpose,
            "outcome": locked.outcome,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(call)
}

// ---------------------------------------------------------------------
// Recordings
// ---------------------------------------------------------------------

pub async fn list_call_recordings(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RecordingRow>, i64), ApiError> {
    require_manager(caller)?;
    let call = get_call(pool, caller, call_id).await?;
    repository::list_call_recordings(pool, &caller.center_id, &call.id, limit, offset).await
}

pub async fn list_recordings(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    retention_filter: repository::RetentionFilter,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RecordingRow>, i64), ApiError> {
    require_manager(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &RECORDING_STATUSES,
            "status must be active or purged.",
        )?;
    }
    repository::list_recordings(
        pool,
        &caller.center_id,
        status,
        retention_filter,
        limit,
        offset,
    )
    .await
}

pub async fn get_recording(
    pool: &PgPool,
    caller: &Caller,
    recording_id: &str,
) -> Result<RecordingRow, ApiError> {
    require_manager(caller)?;
    let recording_id = parse_id(recording_id).map_err(|_| recording_not_found())?;
    repository::get_recording(pool, &caller.center_id, &recording_id)
        .await?
        .ok_or_else(recording_not_found)
}

/// Registers one recording reference on a call.
/// Only the reference and hash are stored, never
/// the recording file.
pub async fn create_recording(
    pool: &PgPool,
    caller: &Caller,
    call_id: &str,
    input: RecordingInput,
) -> Result<RecordingRow, ApiError> {
    require_manager(caller)?;
    let call_id = parse_id(call_id).map_err(|_| call_not_found())?;
    let fields = validate_recording_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_call_tx(&mut tx, &caller.center_id, &call_id)
        .await?
        .ok_or_else(call_not_found)?;
    let recording_id = repository::insert_recording_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &call_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.recording_registered",
        "call_recording",
        &recording_id,
        serde_json::json!({
            "direction": locked.direction,
            "callStatus": locked.status,
            "status": "active",
            "hasDuration": fields.duration_seconds.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_recording(pool, caller, &recording_id).await
}

/// Replaces one active recording reference. A
/// purged recording is a tombstone and cannot
/// be edited back to life.
pub async fn update_recording(
    pool: &PgPool,
    caller: &Caller,
    recording_id: &str,
    input: RecordingInput,
) -> Result<RecordingRow, ApiError> {
    require_manager(caller)?;
    let recording_id = parse_id(recording_id).map_err(|_| recording_not_found())?;
    let fields = validate_recording_fields(pool, caller, input, Some(&recording_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_recording_tx(&mut tx, &caller.center_id, &recording_id)
        .await?
        .ok_or_else(recording_not_found)?;
    if locked.status != "active" {
        return Err(invalid_transition());
    }
    repository::update_recording_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &recording_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.recording_updated",
        "call_recording",
        &recording_id,
        serde_json::json!({
            "status": "active",
            "hasDuration": fields.duration_seconds.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_recording(pool, caller, &recording_id).await
}

/// Purges one recording reference whose
/// retention date has passed: the reference is
/// cleared and the hash stays as a tombstone.
/// Deleting the recording held elsewhere stays
/// with whoever holds it.
pub async fn purge_recording(
    pool: &PgPool,
    caller: &Caller,
    recording_id: &str,
) -> Result<RecordingRow, ApiError> {
    require_manager(caller)?;
    let recording_id = parse_id(recording_id).map_err(|_| recording_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_recording_tx(&mut tx, &caller.center_id, &recording_id)
        .await?
        .ok_or_else(recording_not_found)?;
    if locked.status != "active" {
        return Err(invalid_transition());
    }
    if !locked.retention_due {
        return Err(retention_not_due());
    }
    repository::purge_recording_tx(&mut tx, &caller.center_id, &caller.user_id, &recording_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "call_center.recording_purged",
        "call_recording",
        &recording_id,
        serde_json::json!({
            "status": "purged",
        }),
    )
    .await?;
    tx.commit().await?;
    get_recording(pool, caller, &recording_id).await
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_manager(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_normalization_matches_crm_rule() {
        assert_eq!(normalize_phone("0901 234 567").unwrap(), "0901234567");
        assert_eq!(normalize_phone("+84 901.234.567").unwrap(), "0901234567");
        assert_eq!(normalize_phone("84901234567").unwrap(), "0901234567");
        assert_eq!(normalize_phone("(090) 123-4567").unwrap(), "0901234567");
        assert!(normalize_phone("12345").is_err());
        assert!(normalize_phone("0901-abc-567").is_err());
        assert!(normalize_phone("").is_err());
        assert!(normalize_phone("+1 202 555 0123 45678").is_err());
    }

    #[test]
    fn phone_reduction_keeps_only_tail_and_hash() {
        let (last4, hash) = reduce_phone("center-1", "+84 901 234 567").unwrap();
        assert_eq!(last4, "4567");
        assert_eq!(hash.len(), 64);
        assert!(hash.chars().all(|ch| ch.is_ascii_hexdigit()));
        // The same number in domestic form reduces
        // identically inside one center...
        let (last4_again, hash_again) = reduce_phone("center-1", "0901234567").unwrap();
        assert_eq!(last4_again, last4);
        assert_eq!(hash_again, hash);
        // ...but does not correlate across centers.
        let (_, other_hash) = reduce_phone("center-2", "0901234567").unwrap();
        assert_ne!(other_hash, hash);
    }

    #[test]
    fn sha256_validation() {
        let hash = "a".repeat(64);
        assert_eq!(clean_sha256(&hash.to_ascii_uppercase()).unwrap(), hash);
        assert!(clean_sha256(&"a".repeat(63)).is_err());
        assert!(clean_sha256(&"g".repeat(64)).is_err());
        assert!(clean_sha256("").is_err());
    }

    #[test]
    fn date_validation() {
        assert!(is_valid_date("2026-12-22"));
        assert!(is_valid_date("2024-02-29"));
        assert!(!is_valid_date("2026-02-29"));
        assert!(!is_valid_date("2026-13-01"));
        assert!(!is_valid_date("2026-04-31"));
        assert!(!is_valid_date("22/12/2026"));
        assert!(!is_valid_date("2026-1-1"));
    }

    #[test]
    fn duration_rules() {
        assert_eq!(clean_duration(None, "connected").unwrap(), 0);
        assert_eq!(clean_duration(Some(600), "connected").unwrap(), 600);
        assert!(clean_duration(Some(-1), "connected").is_err());
        assert!(clean_duration(Some(14401), "connected").is_err());
        assert!(clean_duration(Some(30), "no_answer").is_err());
        assert_eq!(clean_duration(Some(0), "busy").unwrap(), 0);
    }
}

/// Database-backed scenario tests. They are
/// ignored in the plain unit run and executed by
/// the CI `Integration (real PostgreSQL)` job
/// against its ephemeral database
/// (`DATABASE_URL`), where startup has already
/// applied every migration. Each test seeds its
/// own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        coordinator_id: String,
        teacher_id: String,
    }

    async fn pool() -> PgPool {
        let url = std::env::var("DATABASE_URL")
            .expect("DATABASE_URL must point at the CI PostgreSQL service");
        PgPool::connect(&url).await.expect("connect test database")
    }

    async fn insert_id(pool: &PgPool, sql: &str, binds: &[&str]) -> String {
        let mut query = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_string()));
        for bind in binds {
            query = query.bind(*bind);
        }
        query.fetch_one(pool).await.expect("seed insert")
    }

    async fn seed(pool: &PgPool) -> Fixture {
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("call-center-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Call Center Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [("coordinator", "CLASS_COORDINATOR"), ("teacher", "TEACHER")] {
            let email = format!("{name}-{suffix}@example.com");
            let user_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', $3) \
                 RETURNING id::text",
                &[&center_id, &email, name],
            )
            .await;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id) \
                 SELECT $1::uuid, id FROM roles WHERE code = $2",
            )
            .bind(&user_id)
            .bind(role)
            .execute(pool)
            .await
            .expect("seed role");
            user_ids.push(user_id);
        }
        Fixture {
            center_id,
            coordinator_id: user_ids[0].clone(),
            teacher_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn call_input(staff_user_id: &str) -> CallInput {
        CallInput {
            lead_id: None,
            appointment_id: None,
            direction: Some("outbound".to_string()),
            purpose: Some("admissions".to_string()),
            contact_name: Some("Nguyễn Văn A".to_string()),
            phone_number: Some("+84 901 234 567".to_string()),
            staff_user_id: staff_user_id.to_string(),
            started_at: "2026-12-22T09:00:00+07:00".to_string(),
            duration_seconds: Some(420),
            outcome: Some("connected".to_string()),
            callback_at: None,
            note: Some("Hỏi học phí khoá hè".to_string()),
        }
    }

    fn recording_input(reference: &str, retention_until: &str) -> RecordingInput {
        RecordingInput {
            recording_reference: reference.to_string(),
            recording_hash_sha256: "b".repeat(64),
            duration_seconds: Some(420),
            retention_until: retention_until.to_string(),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn call_lifecycle_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // Teachers neither read nor manage the
        // registry, even as the staff in charge.
        let denied = create_call(&pool, &teacher, call_input(&fixture.teacher_id))
            .await
            .expect_err("teacher cannot log calls");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let call = create_call(&pool, &coordinator, call_input(&fixture.coordinator_id))
            .await
            .expect("log call");
        assert_eq!(call.status, "logged");
        // Only the tail is kept and shown.
        assert_eq!(call.phone_last4, "4567");
        assert_eq!(call.phone_masked, "******4567");

        // Earlier calls are findable by the last
        // four digits, never by a full number in
        // a query string.
        let (found, total) = list_calls(
            &pool,
            &coordinator,
            CallListFilter {
                status: None,
                direction: None,
                outcome: None,
                staff_user_id: None,
                lead_id: None,
                phone_last4: Some("4567".to_string()),
            },
            20,
            0,
        )
        .await
        .expect("find by phone");
        assert_eq!(total, 1);
        assert_eq!(
            found.first().map(|row| row.id.as_str()),
            Some(call.id.as_str())
        );

        // Follow-up, then close, then reopen.
        let follow_up = follow_up_call(
            &pool,
            &coordinator,
            &call.id,
            FollowUpInput {
                callback_at: "2099-01-01T09:00:00+07:00".to_string(),
                note: None,
            },
        )
        .await
        .expect("schedule callback");
        assert_eq!(follow_up.status, "follow_up");
        assert!(!follow_up.callback_overdue);
        let blocked = delete_call(&pool, &coordinator, &call.id)
            .await
            .expect_err("follow-up call cannot be deleted");
        assert_eq!(blocked.code, "CALL_CENTER_INVALID_TRANSITION");

        let closed = close_call(
            &pool,
            &coordinator,
            &call.id,
            CloseInput {
                outcome: Some("callback_requested".to_string()),
                note: None,
            },
        )
        .await
        .expect("close call");
        assert_eq!(closed.status, "closed");
        assert!(closed.closed_at.is_some());
        let blocked = update_call(
            &pool,
            &coordinator,
            &call.id,
            call_input(&fixture.coordinator_id),
        )
        .await
        .expect_err("closed call cannot be edited");
        assert_eq!(blocked.code, "CALL_CENTER_INVALID_TRANSITION");

        let reopened = reopen_call(
            &pool,
            &coordinator,
            &call.id,
            ReopenInput { callback_at: None },
        )
        .await
        .expect("reopen call");
        assert_eq!(reopened.status, "logged");
        assert!(reopened.closed_at.is_none());

        // Editing without restating the number
        // keeps the stored tail and hash.
        let mut edit = call_input(&fixture.coordinator_id);
        edit.phone_number = None;
        edit.duration_seconds = Some(480);
        let edited = update_call(&pool, &coordinator, &call.id, edit)
            .await
            .expect("edit call without phone");
        assert_eq!(edited.phone_last4, "4567");
        assert_eq!(edited.duration_seconds, 480);

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.calls_total, 1);
        assert_eq!(summary.calls_outbound, 1);
        assert_eq!(summary.calls_logged, 1);
        assert_eq!(summary.duration_seconds_total, 480);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn recording_retention_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");
        let call = create_call(&pool, &coordinator, call_input(&fixture.coordinator_id))
            .await
            .expect("log call");

        let recording = create_recording(
            &pool,
            &coordinator,
            &call.id,
            recording_input("pbx://rec/2026-12-22/001.wav", "2099-12-31"),
        )
        .await
        .expect("register recording");
        assert_eq!(recording.status, "active");
        assert!(!recording.retention_due);

        let duplicate = create_recording(
            &pool,
            &coordinator,
            &call.id,
            recording_input("pbx://rec/2026-12-22/001.wav", "2099-12-31"),
        )
        .await
        .expect_err("duplicate reference rejected");
        assert_eq!(duplicate.code, "CALL_RECORDING_REFERENCE_ALREADY_EXISTS");

        // A logged call with a recording is history
        // and cannot be deleted.
        let blocked = delete_call(&pool, &coordinator, &call.id)
            .await
            .expect_err("call with recording cannot be deleted");
        assert_eq!(blocked.code, "CALL_CENTER_INVALID_TRANSITION");

        // Purge waits for the retention date.
        let early = purge_recording(&pool, &coordinator, &recording.id)
            .await
            .expect_err("purge before retention rejected");
        assert_eq!(early.code, "CALL_RECORDING_RETENTION_NOT_DUE");

        sqlx::query(
            "UPDATE call_recordings \
             SET retention_until = CURRENT_DATE - 1 \
             WHERE id = $1::uuid",
        )
        .bind(&recording.id)
        .execute(&pool)
        .await
        .expect("move retention into the past");
        let due = get_recording(&pool, &coordinator, &recording.id)
            .await
            .expect("recording due");
        assert!(due.retention_due);

        let purged = purge_recording(&pool, &coordinator, &recording.id)
            .await
            .expect("purge recording");
        assert_eq!(purged.status, "purged");
        assert!(purged.recording_reference.is_none());
        assert_eq!(purged.recording_hash_sha256, "b".repeat(64));
        assert!(purged.purged_at.is_some());

        let blocked = update_recording(
            &pool,
            &coordinator,
            &recording.id,
            recording_input("pbx://rec/other.wav", "2099-12-31"),
        )
        .await
        .expect_err("purged recording cannot be edited");
        assert_eq!(blocked.code, "CALL_CENTER_INVALID_TRANSITION");

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.recordings_total, 1);
        assert_eq!(summary.recordings_purged, 1);
        assert_eq!(summary.recordings_retention_due, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");
        let other_coordinator = caller(&other, &other.coordinator_id, "CLASS_COORDINATOR");

        let call = create_call(&pool, &coordinator, call_input(&fixture.coordinator_id))
            .await
            .expect("log call");
        let recording = create_recording(
            &pool,
            &coordinator,
            &call.id,
            recording_input("pbx://rec/001.wav", "2099-12-31"),
        )
        .await
        .expect("register recording");

        let hidden = get_call(&pool, &other_coordinator, &call.id)
            .await
            .expect_err("other center cannot see the call");
        assert_eq!(hidden.code, "CALL_LOG_NOT_FOUND");
        let hidden = get_recording(&pool, &other_coordinator, &recording.id)
            .await
            .expect_err("other center cannot see the recording");
        assert_eq!(hidden.code, "CALL_RECORDING_NOT_FOUND");

        // Staff of another center cannot be put in
        // charge here.
        let foreign_staff = create_call(&pool, &coordinator, call_input(&other.coordinator_id))
            .await
            .expect_err("foreign staff rejected");
        assert_eq!(foreign_staff.code, "CALL_CENTER_STAFF_NOT_FOUND");

        // The same recording reference is free in
        // the other center.
        let other_call = create_call(&pool, &other_coordinator, call_input(&other.coordinator_id))
            .await
            .expect("log call in other center");
        create_recording(
            &pool,
            &other_coordinator,
            &other_call.id,
            recording_input("pbx://rec/001.wav", "2099-12-31"),
        )
        .await
        .expect("same reference in other center");
    }
}
