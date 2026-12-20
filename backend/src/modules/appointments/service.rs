//! Service layer for consultation and trial-lesson
//! appointments (phase 5, feature 74): appointment
//! validation, the staff overlap guard, the lifecycle
//! transitions and the transactions that keep the
//! appointment, the linked CRM lead move and the audit
//! row together. Handlers authenticate and check the
//! permission; this layer re-checks the matrix role
//! from the caller's roles, so a custom role holding a
//! permission alone reaches nothing. A teacher-scoped
//! read narrows to appointments assigned to the caller.
//!
//! Assumptions pending the owner's word: kinds
//! `consultation`/`trial_lesson`, channels
//! `in_person`/`online`/`phone`, lifecycle `scheduled`
//! -> `confirmed` -> `completed`/`no_show`/`cancelled`
//! (complete, no-show and cancel also from `scheduled`;
//! edit/reschedule only while `scheduled`/`confirmed`;
//! soft-delete only a cancelled appointment), duration
//! 15-480 minutes, one staff member may not hold two
//! overlapping open appointments, outcomes `enrolled`/
//! `follow_up`/`not_interested`/`other`, booking a
//! trial lesson moves a `new`/`contacted` lead to
//! `trial_scheduled`, and the roles in the migration.
//! This slice sends no reminder and enrolls nobody.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::appointments::repository::{
    self, AppointmentFields, AppointmentRow, ListFilter, LockedAppointment, SummaryRow,
};

pub const STATUSES: [&str; 5] = [
    "scheduled",
    "confirmed",
    "completed",
    "no_show",
    "cancelled",
];
pub const KINDS: [&str; 2] = ["consultation", "trial_lesson"];
pub const CHANNELS: [&str; 3] = ["in_person", "online", "phone"];
pub const OUTCOMES: [&str; 4] = ["enrolled", "follow_up", "not_interested", "other"];

/// Roles that manage appointments for the whole center.
const MANAGER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn is_manager(&self) -> bool {
        self.roles
            .iter()
            .any(|role| MANAGER_ROLES.contains(&role.as_str()))
    }

    fn is_teacher(&self) -> bool {
        self.roles.iter().any(|role| role == "TEACHER")
    }

    /// Managers read the whole center; a teacher who is
    /// not also a manager reads only their assignments.
    fn own_staff_scope(&self) -> Option<&str> {
        if self.is_manager() {
            None
        } else {
            Some(self.user_id.as_str())
        }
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

fn appointment_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "APPOINTMENT_NOT_FOUND",
        "The requested appointment does not exist.",
    )
}

fn invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "APPOINTMENT_INVALID_TRANSITION",
        "The appointment is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn appointment_locked(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "APPOINTMENT_LOCKED",
        "The appointment is closed and can no longer be edited.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn staff_conflict() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "APPOINTMENT_STAFF_CONFLICT",
        "The assigned staff member already has an open appointment overlapping this time.",
    )
}

// ---------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------

/// Canonical UUID text form, so a malformed id
/// answers the same not-found as a foreign one.
pub fn valid_uuid(raw: &str) -> bool {
    let parts: Vec<&str> = raw.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.chars().all(|ch| ch.is_ascii_hexdigit()))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Howard Hinnant's days-from-civil algorithm.
    let adjusted_year = if month <= 2 { year - 1 } else { year };
    let era = if adjusted_year >= 0 {
        adjusted_year
    } else {
        adjusted_year - 399
    } / 400;
    let year_of_era = adjusted_year - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_prime + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn valid_calendar_date(year: i64, month: i64, day: i64) -> bool {
    if !(1900..=2200).contains(&year) || !(1..=12).contains(&month) || day < 1 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        _ => 28,
    };
    day <= days_in_month
}

/// Parses an RFC 3339 timestamp with an explicit
/// offset into epoch seconds, so duration and ordering
/// rules stay pure and testable without a date crate.
/// Fractional seconds are accepted and truncated.
pub fn parse_rfc3339_seconds(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    // YYYY-MM-DDTHH:MM:SS plus Z or +/-HH:MM.
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || (bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let number = |start: usize, len: usize| -> Option<i64> {
        let slice = raw.get(start..start + len)?;
        if slice.chars().all(|ch| ch.is_ascii_digit()) {
            slice.parse().ok()
        } else {
            None
        }
    };
    let year = number(0, 4)?;
    let month = number(5, 2)?;
    let day = number(8, 2)?;
    let hour = number(11, 2)?;
    let minute = number(14, 2)?;
    let second = number(17, 2)?;
    if !valid_calendar_date(year, month, day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut index = 19;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }
    let offset_seconds = match bytes.get(index) {
        Some(b'Z' | b'z') if index + 1 == bytes.len() => 0,
        Some(sign @ (b'+' | b'-')) => {
            // RFC 3339 `+HH:MM`, plus the database text
            // forms `+HH` and `+HH:MM:SS` so stored
            // instants compare equal to submitted ones.
            let rest = raw.get(index + 1..)?;
            let mut parts = rest.split(':');
            let offset_hour: i64 = parts.next()?.parse().ok()?;
            let offset_minute: i64 = match parts.next() {
                Some(part) => part.parse().ok()?,
                None => 0,
            };
            let offset_second: i64 = match parts.next() {
                Some(part) => part.parse().ok()?,
                None => 0,
            };
            if parts.next().is_some()
                || offset_hour > 14
                || offset_minute > 59
                || offset_second > 59
            {
                return None;
            }
            let magnitude = offset_hour * 3600 + offset_minute * 60 + offset_second;
            if *sign == b'+' {
                magnitude
            } else {
                -magnitude
            }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset_seconds)
}

fn clean_required(
    value: &str,
    max_chars: usize,
    message: &'static str,
) -> Result<String, ApiError> {
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        Err(ApiError::validation(message))
    } else {
        Ok(trimmed)
    }
}

fn clean_optional(
    value: Option<String>,
    max_chars: usize,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    match value {
        None => Ok(None),
        Some(raw) => {
            let trimmed = raw.trim().to_string();
            if trimmed.is_empty() {
                Ok(None)
            } else if trimmed.chars().count() > max_chars {
                Err(ApiError::validation(message))
            } else {
                Ok(Some(trimmed))
            }
        }
    }
}

fn clean_optional_uuid(
    value: Option<String>,
    message: &'static str,
) -> Result<Option<String>, ApiError> {
    let cleaned = clean_optional(value, 36, message)?;
    match cleaned {
        Some(raw) if valid_uuid(&raw) => Ok(Some(raw)),
        Some(_) => Err(ApiError::validation(message)),
        None => Ok(None),
    }
}

/// Whether `action` may run from `status`.
fn transition_allowed(action: &str, status: &str) -> bool {
    match action {
        "confirm" => status == "scheduled",
        "complete" | "no_show" | "cancel" => {
            matches!(status, "scheduled" | "confirmed")
        }
        _ => false,
    }
}

/// Editable only while the appointment is still open.
fn is_locked(status: &str) -> bool {
    !matches!(status, "scheduled" | "confirmed")
}

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() || caller.is_teacher() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

fn require_manager(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_manager() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

/// Validated appointment input from the handler DTO.
pub struct AppointmentInput {
    pub lead_id: Option<String>,
    pub campus_id: Option<String>,
    pub staff_user_id: String,
    pub kind: Option<String>,
    pub channel: Option<String>,
    pub contact_name: String,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub learner_name: Option<String>,
    pub interest_text: Option<String>,
    pub location_note: Option<String>,
    pub note: Option<String>,
    pub scheduled_start: String,
    pub scheduled_end: String,
}

struct CleanedAppointment {
    lead_id: Option<String>,
    campus_id: Option<String>,
    staff_user_id: String,
    kind: String,
    channel: String,
    contact_name: String,
    phone: Option<String>,
    email: Option<String>,
    learner_name: Option<String>,
    interest_text: Option<String>,
    location_note: Option<String>,
    note: Option<String>,
    scheduled_start: String,
    scheduled_end: String,
}

fn clean_appointment(input: AppointmentInput) -> Result<CleanedAppointment, ApiError> {
    let kind = input
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("consultation")
        .to_string();
    if !KINDS.contains(&kind.as_str()) {
        return Err(ApiError::validation(
            "kind must be consultation or trial_lesson.",
        ));
    }
    let channel = input
        .channel
        .as_deref()
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or("in_person")
        .to_string();
    if !CHANNELS.contains(&channel.as_str()) {
        return Err(ApiError::validation(
            "channel must be in_person, online or phone.",
        ));
    }
    let staff_user_id = input.staff_user_id.trim().to_string();
    if !valid_uuid(&staff_user_id) {
        return Err(ApiError::validation(
            "staffUserId must be a staff account of this center.",
        ));
    }
    let phone = clean_optional(input.phone, 20, "phone must be at most 20 characters.")?;
    if phone
        .as_deref()
        .is_some_and(|raw| raw.chars().filter(char::is_ascii_digit).count() < 8)
    {
        return Err(ApiError::validation(
            "phone must contain at least 8 digits.",
        ));
    }
    let email = clean_optional(input.email, 254, "email must be at most 254 characters.")?;
    if email
        .as_deref()
        .is_some_and(|raw| !raw.contains('@') || raw.len() < 3)
    {
        return Err(ApiError::validation("email is invalid."));
    }
    if phone.is_none() && email.is_none() {
        return Err(ApiError::validation(
            "phone or email is required so the center can reach the contact.",
        ));
    }
    let scheduled_start = input.scheduled_start.trim().to_string();
    let scheduled_end = input.scheduled_end.trim().to_string();
    let start_seconds = parse_rfc3339_seconds(&scheduled_start).ok_or_else(|| {
        ApiError::validation("scheduledStart must be an RFC 3339 timestamp with offset.")
    })?;
    let end_seconds = parse_rfc3339_seconds(&scheduled_end).ok_or_else(|| {
        ApiError::validation("scheduledEnd must be an RFC 3339 timestamp with offset.")
    })?;
    let duration_minutes = (end_seconds - start_seconds) / 60;
    if end_seconds <= start_seconds || !(15..=480).contains(&duration_minutes) {
        return Err(ApiError::validation(
            "scheduledEnd must be 15-480 minutes after scheduledStart.",
        ));
    }
    Ok(CleanedAppointment {
        lead_id: clean_optional_uuid(input.lead_id, "leadId must be a CRM lead of this center.")?,
        campus_id: clean_optional_uuid(
            input.campus_id,
            "campusId must be a campus of this center.",
        )?,
        staff_user_id,
        kind,
        channel,
        contact_name: clean_required(
            &input.contact_name,
            200,
            "contactName must be 1-200 characters.",
        )?,
        phone,
        email,
        learner_name: clean_optional(
            input.learner_name,
            200,
            "learnerName must be at most 200 characters.",
        )?,
        interest_text: clean_optional(
            input.interest_text,
            200,
            "interestText must be at most 200 characters.",
        )?,
        location_note: clean_optional(
            input.location_note,
            500,
            "locationNote must be at most 500 characters.",
        )?,
        note: clean_optional(input.note, 2000, "note must be at most 2000 characters.")?,
        scheduled_start,
        scheduled_end,
    })
}

impl CleanedAppointment {
    fn fields(&self) -> AppointmentFields<'_> {
        AppointmentFields {
            lead_id: self.lead_id.as_deref(),
            campus_id: self.campus_id.as_deref(),
            staff_user_id: &self.staff_user_id,
            kind: &self.kind,
            channel: &self.channel,
            contact_name: &self.contact_name,
            phone: self.phone.as_deref(),
            email: self.email.as_deref(),
            learner_name: self.learner_name.as_deref(),
            interest_text: self.interest_text.as_deref(),
            location_note: self.location_note.as_deref(),
            note: self.note.as_deref(),
            scheduled_start: &self.scheduled_start,
            scheduled_end: &self.scheduled_end,
        }
    }
}

/// Linked lead/campus/staff must live in this center;
/// anything else is a validation error that leaks
/// nothing about other centers' records.
async fn require_links(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    cleaned: &CleanedAppointment,
) -> Result<(), ApiError> {
    if let Some(lead_id) = &cleaned.lead_id {
        if !repository::lead_exists(tx, &caller.center_id, lead_id).await? {
            return Err(ApiError::validation(
                "leadId must be a CRM lead of this center.",
            ));
        }
    }
    if let Some(campus_id) = &cleaned.campus_id {
        if !repository::campus_exists(tx, &caller.center_id, campus_id).await? {
            return Err(ApiError::validation(
                "campusId must be a campus of this center.",
            ));
        }
    }
    if !repository::staff_exists(tx, &caller.center_id, &cleaned.staff_user_id).await? {
        return Err(ApiError::validation(
            "staffUserId must be an active staff account of this center.",
        ));
    }
    Ok(())
}

async fn require_staff_free(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    cleaned: &CleanedAppointment,
    exclude_id: Option<&str>,
) -> Result<(), ApiError> {
    let overlap = repository::staff_has_overlap(
        tx,
        &caller.center_id,
        &cleaned.staff_user_id,
        &cleaned.scheduled_start,
        &cleaned.scheduled_end,
        exclude_id,
    )
    .await?;
    if overlap {
        Err(staff_conflict())
    } else {
        Ok(())
    }
}

async fn fetch_appointment_or_404(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
) -> Result<AppointmentRow, ApiError> {
    if !valid_uuid(appointment_id) {
        return Err(appointment_not_found());
    }
    repository::fetch_appointment(
        pool,
        &caller.center_id,
        appointment_id,
        caller.own_staff_scope(),
    )
    .await?
    .ok_or_else(appointment_not_found)
}

async fn lock_appointment_or_404(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    appointment_id: &str,
) -> Result<LockedAppointment, ApiError> {
    if !valid_uuid(appointment_id) {
        return Err(appointment_not_found());
    }
    repository::lock_appointment(tx, &caller.center_id, appointment_id)
        .await?
        .ok_or_else(appointment_not_found)
}

// ---------------------------------------------------------------------
// Appointments
// ---------------------------------------------------------------------

/// List query, already split by the handler.
pub struct ListQuery<'a> {
    pub status: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub staff_user_id: Option<&'a str>,
    pub search: Option<&'a str>,
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
}

pub async fn list_appointments(
    pool: &PgPool,
    caller: &Caller,
    query: ListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<AppointmentRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be scheduled, confirmed, completed, no_show or cancelled.",
            ));
        }
    };
    let kind = match query.kind {
        None => None,
        Some(raw) if KINDS.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "kind must be consultation or trial_lesson.",
            ));
        }
    };
    let staff_user_id = match query.staff_user_id {
        None => None,
        Some(raw) if valid_uuid(raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "staffUserId must be a staff account of this center.",
            ));
        }
    };
    for (value, message) in [
        (
            query.from,
            "from must be an RFC 3339 timestamp with offset.",
        ),
        (query.to, "to must be an RFC 3339 timestamp with offset."),
    ] {
        if value.is_some_and(|raw| parse_rfc3339_seconds(raw).is_none()) {
            return Err(ApiError::validation(message));
        }
    }
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_appointments(
        pool,
        &caller.center_id,
        &ListFilter {
            status,
            kind,
            staff_user_id,
            own_staff_id: caller.own_staff_scope(),
            search,
            from: query.from,
            to: query.to,
        },
        limit,
        offset,
    )
    .await
}

pub async fn get_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
) -> Result<AppointmentRow, ApiError> {
    require_reader(caller)?;
    fetch_appointment_or_404(pool, caller, appointment_id).await
}

pub async fn create_appointment(
    pool: &PgPool,
    caller: &Caller,
    input: AppointmentInput,
) -> Result<AppointmentRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_appointment(input)?;
    let mut tx = pool.begin().await?;
    require_links(&mut tx, caller, &cleaned).await?;
    require_staff_free(&mut tx, caller, &cleaned, None).await?;
    let appointment_id = repository::insert_appointment(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &cleaned.fields(),
    )
    .await?;
    if cleaned.kind == "trial_lesson" {
        if let Some(lead_id) = &cleaned.lead_id {
            repository::mark_lead_trial_scheduled(
                &mut tx,
                &caller.center_id,
                lead_id,
                &caller.user_id,
            )
            .await?;
        }
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "appointment.created",
        &appointment_id,
        serde_json::json!({
            "kind": cleaned.kind,
            "channel": cleaned.channel,
            "status": "scheduled",
            "hasLead": cleaned.lead_id.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_appointment_or_404(pool, caller, &appointment_id).await
}

pub async fn update_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
    input: AppointmentInput,
) -> Result<AppointmentRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_appointment(input)?;
    let mut tx = pool.begin().await?;
    let locked = lock_appointment_or_404(&mut tx, caller, appointment_id).await?;
    if is_locked(&locked.status) {
        return Err(appointment_locked(&locked.status));
    }
    require_links(&mut tx, caller, &cleaned).await?;
    require_staff_free(&mut tx, caller, &cleaned, Some(appointment_id)).await?;
    // The stored start text carries the database offset
    // form, so compare instants, not strings.
    let rescheduled = parse_rfc3339_seconds(&locked.scheduled_start).is_none_or(|stored| {
        parse_rfc3339_seconds(&cleaned.scheduled_start).is_some_and(|next| next != stored)
    });
    repository::update_appointment_fields(
        &mut tx,
        &caller.center_id,
        appointment_id,
        &caller.user_id,
        &cleaned.fields(),
        rescheduled,
    )
    .await?;
    if cleaned.kind == "trial_lesson" {
        if let Some(lead_id) = &cleaned.lead_id {
            repository::mark_lead_trial_scheduled(
                &mut tx,
                &caller.center_id,
                lead_id,
                &caller.user_id,
            )
            .await?;
        }
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "appointment.updated",
        appointment_id,
        serde_json::json!({
            "kind": cleaned.kind,
            "channel": cleaned.channel,
            "status": locked.status,
            "rescheduled": rescheduled,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_appointment_or_404(pool, caller, appointment_id).await
}

/// Only a cancelled appointment may be removed; open
/// and closed appointments stay in the schedule record.
pub async fn delete_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
) -> Result<(), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_appointment_or_404(&mut tx, caller, appointment_id).await?;
    if locked.status != "cancelled" {
        return Err(invalid_transition(&locked.status));
    }
    repository::soft_delete_appointment(
        &mut tx,
        &caller.center_id,
        appointment_id,
        &caller.user_id,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "appointment.deleted",
        appointment_id,
        serde_json::json!({ "status": locked.status }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id, caller.own_staff_scope()).await
}

// ---------------------------------------------------------------------
// Lifecycle transitions
// ---------------------------------------------------------------------

struct Transition {
    action: &'static str,
    status: &'static str,
    stamp: &'static str,
    outcome: Option<String>,
    outcome_note: Option<String>,
    cancel_reason: Option<String>,
}

async fn run_transition(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
    transition: Transition,
) -> Result<AppointmentRow, ApiError> {
    let mut tx = pool.begin().await?;
    let locked = lock_appointment_or_404(&mut tx, caller, appointment_id).await?;
    if !transition_allowed(transition.action, &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    repository::apply_transition(
        &mut tx,
        &caller.center_id,
        appointment_id,
        &caller.user_id,
        transition.status,
        transition.stamp,
        transition.outcome.as_deref(),
        transition.outcome_note.as_deref(),
        transition.cancel_reason.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        match transition.action {
            "confirm" => "appointment.confirmed",
            "complete" => "appointment.completed",
            "no_show" => "appointment.no_show",
            _ => "appointment.cancelled",
        },
        appointment_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "status": transition.status,
            "outcome": transition.outcome,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_appointment_or_404(pool, caller, appointment_id).await
}

pub async fn confirm_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
) -> Result<AppointmentRow, ApiError> {
    require_manager(caller)?;
    run_transition(
        pool,
        caller,
        appointment_id,
        Transition {
            action: "confirm",
            status: "confirmed",
            stamp: "confirmed",
            outcome: None,
            outcome_note: None,
            cancel_reason: None,
        },
    )
    .await
}

/// Completes an appointment with its recorded outcome.
/// Completing never enrolls the learner by itself.
pub async fn complete_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
    outcome: &str,
    outcome_note: Option<String>,
) -> Result<AppointmentRow, ApiError> {
    require_manager(caller)?;
    if !OUTCOMES.contains(&outcome) {
        return Err(ApiError::validation(
            "outcome must be enrolled, follow_up, not_interested or other.",
        ));
    }
    let outcome_note = clean_optional(
        outcome_note,
        2000,
        "outcomeNote must be at most 2000 characters.",
    )?;
    run_transition(
        pool,
        caller,
        appointment_id,
        Transition {
            action: "complete",
            status: "completed",
            stamp: "completed",
            outcome: Some(outcome.to_string()),
            outcome_note,
            cancel_reason: None,
        },
    )
    .await
}

pub async fn no_show_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
    outcome_note: Option<String>,
) -> Result<AppointmentRow, ApiError> {
    require_manager(caller)?;
    let outcome_note = clean_optional(
        outcome_note,
        2000,
        "outcomeNote must be at most 2000 characters.",
    )?;
    // The note rides the completed stamp columns only
    // through outcome_note; status stays no_show.
    let mut tx = pool.begin().await?;
    let locked = lock_appointment_or_404(&mut tx, caller, appointment_id).await?;
    if !transition_allowed("no_show", &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    repository::apply_transition(
        &mut tx,
        &caller.center_id,
        appointment_id,
        &caller.user_id,
        "no_show",
        "none",
        None,
        None,
        None,
    )
    .await?;
    if let Some(note) = &outcome_note {
        repository::set_outcome_note(&mut tx, &caller.center_id, appointment_id, note).await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "appointment.no_show",
        appointment_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "status": "no_show",
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_appointment_or_404(pool, caller, appointment_id).await
}

pub async fn cancel_appointment(
    pool: &PgPool,
    caller: &Caller,
    appointment_id: &str,
    reason: &str,
) -> Result<AppointmentRow, ApiError> {
    require_manager(caller)?;
    let reason = clean_required(reason, 500, "reason must be 1-500 characters.")?;
    run_transition(
        pool,
        caller,
        appointment_id,
        Transition {
            action: "cancel",
            status: "cancelled",
            stamp: "cancelled",
            outcome: None,
            outcome_note: None,
            cancel_reason: Some(reason),
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339_timestamps_parse_with_offsets() {
        let vietnam =
            parse_rfc3339_seconds("2027-01-15T09:00:00+07:00").expect("vietnam offset parses");
        let utc = parse_rfc3339_seconds("2027-01-15T02:00:00Z").expect("utc parses");
        assert_eq!(vietnam, utc);
        assert!(parse_rfc3339_seconds("2027-01-15T09:00:00.500+07:00").is_some());
        assert!(parse_rfc3339_seconds("2027-01-15 09:00:00").is_none());
        assert!(parse_rfc3339_seconds("2027-02-29T09:00:00+07:00").is_none());
        assert!(parse_rfc3339_seconds("2028-02-29T09:00:00+07:00").is_some());
        assert!(parse_rfc3339_seconds("2027-01-15T25:00:00+07:00").is_none());
    }

    #[test]
    fn lifecycle_transitions_are_gated() {
        assert!(transition_allowed("confirm", "scheduled"));
        assert!(!transition_allowed("confirm", "confirmed"));
        assert!(transition_allowed("complete", "confirmed"));
        assert!(transition_allowed("complete", "scheduled"));
        assert!(!transition_allowed("complete", "completed"));
        assert!(transition_allowed("no_show", "confirmed"));
        assert!(transition_allowed("cancel", "scheduled"));
        assert!(!transition_allowed("cancel", "completed"));
        assert!(is_locked("completed"));
        assert!(is_locked("cancelled"));
        assert!(!is_locked("confirmed"));
    }

    fn input(start: &str, end: &str) -> AppointmentInput {
        AppointmentInput {
            lead_id: None,
            campus_id: None,
            staff_user_id: "11111111-1111-1111-1111-111111111111".to_string(),
            kind: Some("trial_lesson".to_string()),
            channel: None,
            contact_name: "Parent Example".to_string(),
            phone: Some("0901234567".to_string()),
            email: None,
            learner_name: None,
            interest_text: None,
            location_note: None,
            note: None,
            scheduled_start: start.to_string(),
            scheduled_end: end.to_string(),
        }
    }

    #[test]
    fn duration_and_contact_rules_hold() {
        clean_appointment(input(
            "2027-01-15T09:00:00+07:00",
            "2027-01-15T10:00:00+07:00",
        ))
        .expect("one hour trial lesson is valid");
        let too_short = clean_appointment(input(
            "2027-01-15T09:00:00+07:00",
            "2027-01-15T09:10:00+07:00",
        ));
        assert!(matches!(
            too_short,
            Err(error) if error.code == "VALIDATION_FAILED"
        ));
        let mut no_contact = input("2027-01-15T09:00:00+07:00", "2027-01-15T10:00:00+07:00");
        no_contact.phone = None;
        assert!(clean_appointment(no_contact).is_err());
    }
}

/// Database-backed scenario tests. They are ignored
/// in the plain unit run and executed by the CI
/// `Integration (real PostgreSQL)` job against its
/// ephemeral database (`DATABASE_URL`), where startup
/// has already applied every migration. Each test
/// seeds its own center so tests stay parallel-safe.
#[cfg(test)]
mod integration_tests {
    use super::*;

    #[expect(
        clippy::struct_field_names,
        reason = "every fixture field is the id of the seeded row it names"
    )]
    struct Fixture {
        center_id: String,
        manager_id: String,
        teacher_id: String,
        lead_id: String,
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
        let slug = format!("appointment-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Appointment Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [("manager", "CLASS_COORDINATOR"), ("teacher", "TEACHER")] {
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
        let lead_id = insert_id(
            pool,
            "INSERT INTO crm_leads \
                 (center_id, contact_name, phone, status) \
             VALUES ($1::uuid, 'Parent Example', '0901234567', 'new') \
             RETURNING id::text",
            &[&center_id],
        )
        .await;
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            teacher_id: user_ids[1].clone(),
            lead_id,
        }
    }

    fn manager(fixture: &Fixture) -> Caller {
        Caller {
            user_id: fixture.manager_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["CLASS_COORDINATOR".to_string()],
        }
    }

    fn teacher(fixture: &Fixture) -> Caller {
        Caller {
            user_id: fixture.teacher_id.clone(),
            center_id: fixture.center_id.clone(),
            roles: vec!["TEACHER".to_string()],
        }
    }

    fn trial_input(fixture: &Fixture, start: &str, end: &str) -> AppointmentInput {
        AppointmentInput {
            lead_id: Some(fixture.lead_id.clone()),
            campus_id: None,
            staff_user_id: fixture.teacher_id.clone(),
            kind: Some("trial_lesson".to_string()),
            channel: Some("in_person".to_string()),
            contact_name: "Parent Example".to_string(),
            phone: Some("0901234567".to_string()),
            email: None,
            learner_name: Some("Learner Example".to_string()),
            interest_text: Some("Programming".to_string()),
            location_note: None,
            note: None,
            scheduled_start: start.to_string(),
            scheduled_end: end.to_string(),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn trial_lesson_lifecycle_and_overlap_guard() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = manager(&fixture);

        let appointment = create_appointment(
            &pool,
            &manager,
            trial_input(
                &fixture,
                "2027-01-15T09:00:00+07:00",
                "2027-01-15T10:00:00+07:00",
            ),
        )
        .await
        .expect("create trial lesson");
        assert_eq!(appointment.status, "scheduled");
        assert_eq!(appointment.kind, "trial_lesson");

        // Booking the trial lesson moved the lead.
        let lead_status: String =
            sqlx::query_scalar("SELECT status FROM crm_leads WHERE id = $1::uuid")
                .bind(&fixture.lead_id)
                .fetch_one(&pool)
                .await
                .expect("lead status");
        assert_eq!(lead_status, "trial_scheduled");

        // The same teacher cannot take an overlapping
        // open appointment.
        let conflict = create_appointment(
            &pool,
            &manager,
            trial_input(
                &fixture,
                "2027-01-15T09:30:00+07:00",
                "2027-01-15T10:30:00+07:00",
            ),
        )
        .await
        .expect_err("overlapping appointment must be refused");
        assert_eq!(conflict.code, "APPOINTMENT_STAFF_CONFLICT");

        // Back-to-back is fine, then cancel frees it.
        let second = create_appointment(
            &pool,
            &manager,
            trial_input(
                &fixture,
                "2027-01-15T10:00:00+07:00",
                "2027-01-15T11:00:00+07:00",
            ),
        )
        .await
        .expect("back-to-back appointment");
        let cancelled =
            cancel_appointment(&pool, &manager, &second.id, "Family rescheduled by phone.")
                .await
                .expect("cancel second appointment");
        assert_eq!(cancelled.status, "cancelled");
        delete_appointment(&pool, &manager, &second.id)
            .await
            .expect("delete cancelled appointment");

        let confirmed = confirm_appointment(&pool, &manager, &appointment.id)
            .await
            .expect("confirm appointment");
        assert_eq!(confirmed.status, "confirmed");
        assert!(confirmed.confirmed_at.is_some());

        let completed = complete_appointment(
            &pool,
            &manager,
            &appointment.id,
            "follow_up",
            Some("Parent asked for the fee table.".to_string()),
        )
        .await
        .expect("complete appointment");
        assert_eq!(completed.status, "completed");
        assert_eq!(completed.outcome.as_deref(), Some("follow_up"));

        let locked = update_appointment(
            &pool,
            &manager,
            &appointment.id,
            trial_input(
                &fixture,
                "2027-01-16T09:00:00+07:00",
                "2027-01-16T10:00:00+07:00",
            ),
        )
        .await
        .expect_err("completed appointment is locked");
        assert_eq!(locked.code, "APPOINTMENT_LOCKED");

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.total, 1);
        assert_eq!(summary.completed, 1);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn teacher_reads_only_own_and_foreign_center_is_hidden() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = manager(&fixture);
        let teacher = teacher(&fixture);

        let own = create_appointment(
            &pool,
            &manager,
            trial_input(
                &fixture,
                "2027-02-01T09:00:00+07:00",
                "2027-02-01T10:00:00+07:00",
            ),
        )
        .await
        .expect("create own appointment");

        let mut manager_input = trial_input(
            &fixture,
            "2027-02-01T11:00:00+07:00",
            "2027-02-01T12:00:00+07:00",
        );
        manager_input.staff_user_id = fixture.manager_id.clone();
        manager_input.kind = Some("consultation".to_string());
        manager_input.lead_id = None;
        create_appointment(&pool, &manager, manager_input)
            .await
            .expect("create manager appointment");

        let (visible, total) = list_appointments(
            &pool,
            &teacher,
            ListQuery {
                status: None,
                kind: None,
                staff_user_id: None,
                search: None,
                from: None,
                to: None,
            },
            20,
            0,
        )
        .await
        .expect("teacher list");
        assert_eq!(total, 1);
        assert_eq!(visible[0].id, own.id);

        let denied = create_appointment(
            &pool,
            &teacher,
            trial_input(
                &fixture,
                "2027-02-02T09:00:00+07:00",
                "2027-02-02T10:00:00+07:00",
            ),
        )
        .await
        .expect_err("teacher cannot manage appointments");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let foreign = Caller {
            user_id: other.manager_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["CLASS_COORDINATOR".to_string()],
        };
        let hidden = get_appointment(&pool, &foreign, &own.id)
            .await
            .expect_err("foreign appointment must read as missing");
        assert_eq!(hidden.code, "APPOINTMENT_NOT_FOUND");

        let no_show = no_show_appointment(
            &pool,
            &manager,
            &own.id,
            Some("Family did not arrive.".to_string()),
        )
        .await
        .expect("mark no-show");
        assert_eq!(no_show.status, "no_show");
        assert_eq!(
            no_show.outcome_note.as_deref(),
            Some("Family did not arrive.")
        );
    }
}
