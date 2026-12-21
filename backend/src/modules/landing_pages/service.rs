//! Service layer for landing pages and self-built
//! forms (phase 9, feature 70): page and form-field
//! validation, the page lifecycle, public answer
//! validation against the form definition, the
//! submission funnel and the transactions that keep
//! each write together with its audit row. Handlers
//! authenticate and check the permission; this layer
//! re-checks the matrix role from the caller's
//! roles, so a custom role holding a permission
//! alone reaches nothing. The public read/submit
//! functions take no caller at all: a published page
//! is public by design, and an unknown center, an
//! unknown slug and an unpublished page all answer
//! the same not-found.
//!
//! Assumptions pending the owner's word: page slugs
//! are immutable lowercase slugs unique among live
//! pages of a center, lifecycle `draft` ->
//! `published` <-> `paused` -> `archived` (a
//! published page is paused before archiving,
//! soft-delete only a draft or archived page,
//! archived is final and locked for edits), a form
//! holds at most 20 fields of type text, email,
//! phone, number, textarea or select (select fields
//! carry 2-20 options, other types carry none),
//! public submissions are accepted only while the
//! page is published and share the sensitive-endpoint
//! rate limit (no CAPTCHA is wired here; feature 102
//! exists separately), submissions move `new` ->
//! `contacted` -> `converted` or `new`/`contacted`
//! -> `rejected` (converted and rejected are final),
//! and the roles in the migration. This slice
//! renders no public web page by itself, sends
//! nothing and creates no lead, student or account
//! from a submission.

use std::collections::HashSet;

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::landing_pages::repository::{
    self, PageFields, PageFilter, PageRow, PublicPageRow, SubmissionFilter, SubmissionRow,
    SummaryRow,
};

pub const PAGE_STATUSES: [&str; 4] = ["draft", "published", "paused", "archived"];
pub const SUBMISSION_STATUSES: [&str; 4] = ["new", "contacted", "converted", "rejected"];
pub const FIELD_TYPES: [&str; 6] = ["text", "email", "phone", "number", "textarea", "select"];

/// A self-built form stays a lead form, not a
/// survey engine.
const MAX_FORM_FIELDS: usize = 20;
const MAX_SELECT_OPTIONS: usize = 20;

/// Roles that may read pages and submissions.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage pages and submissions.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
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

fn page_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "LANDING_PAGE_NOT_FOUND",
        "The requested landing page does not exist.",
    )
}

fn slug_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "LANDING_PAGE_SLUG_ALREADY_EXISTS",
        "Another live landing page of this center already uses this slug.",
    )
}

fn page_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "LANDING_PAGE_INVALID_TRANSITION",
        "The landing page is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

fn submission_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "FORM_SUBMISSION_NOT_FOUND",
        "The requested form submission does not exist.",
    )
}

fn submission_invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FORM_SUBMISSION_INVALID_TRANSITION",
        "The form submission cannot move to that status from its current status.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
}

/// Maps the live-slug unique-index race to the same
/// conflict the pre-check returns.
fn map_page_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => slug_already_exists(),
        other => ApiError::from(other),
    }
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

/// Page slugs are lowercase URL slugs of 2-64
/// characters starting with a letter, so a published
/// link stays readable and stable.
pub fn valid_page_slug(raw: &str) -> bool {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    (2..=64).contains(&raw.len())
        && !raw.ends_with('-')
        && !raw.contains("--")
        && raw
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
}

/// Form field keys are lowercase identifiers of
/// 2-40 characters starting with a letter; they key
/// the answers object of every submission.
pub fn valid_field_key(raw: &str) -> bool {
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {}
        _ => return false,
    }
    (2..=40).contains(&raw.len())
        && raw
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
}

/// One validated form field definition.
#[derive(Debug, Clone, PartialEq)]
pub struct FormField {
    pub key: String,
    pub label: String,
    pub field_type: String,
    pub required: bool,
    pub options: Vec<String>,
}

impl FormField {
    fn to_json(&self) -> serde_json::Value {
        let mut value = serde_json::json!({
            "key": self.key,
            "label": self.label,
            "type": self.field_type,
            "required": self.required,
        });
        if self.field_type == "select" {
            value["options"] = serde_json::json!(self.options);
        }
        value
    }

    /// Answer length cap by field type, in
    /// characters.
    fn max_answer_chars(&self) -> usize {
        match self.field_type.as_str() {
            "textarea" => 2000,
            "email" => 254,
            "phone" => 20,
            "number" => 32,
            _ => 500,
        }
    }
}

/// Validates and normalizes a form definition from
/// the request JSON: at most 20 fields, unique slug
/// keys, a label per field, a known type, a boolean
/// required flag, and options only (and always) for
/// select fields. Unknown object keys are rejected
/// so a typo never silently drops a setting.
pub fn clean_form_fields(raw: &serde_json::Value) -> Result<Vec<FormField>, ApiError> {
    let Some(items) = raw.as_array() else {
        return Err(ApiError::validation("formFields must be an array."));
    };
    if items.len() > MAX_FORM_FIELDS {
        return Err(ApiError::validation(
            "formFields must hold at most 20 fields.",
        ));
    }
    let mut fields = Vec::with_capacity(items.len());
    let mut seen_keys = HashSet::new();
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(ApiError::validation(
                "each formFields entry must be an object.",
            ));
        };
        if object.keys().any(|key| {
            !matches!(
                key.as_str(),
                "key" | "label" | "type" | "required" | "options"
            )
        }) {
            return Err(ApiError::validation(
                "formFields entries may only carry key, label, type, required and options.",
            ));
        }
        let key = object
            .get("key")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| valid_field_key(value))
            .ok_or_else(|| {
                ApiError::validation(
                    "each form field key must be a lowercase identifier of 2-40 characters.",
                )
            })?
            .to_string();
        if !seen_keys.insert(key.clone()) {
            return Err(ApiError::validation(
                "form field keys must be unique within the form.",
            ));
        }
        let label = object
            .get("label")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.chars().count() <= 160)
            .ok_or_else(|| ApiError::validation("each form field label must be 1-160 characters."))?
            .to_string();
        let field_type = object
            .get("type")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| FIELD_TYPES.contains(value))
            .ok_or_else(|| {
                ApiError::validation(
                    "each form field type must be text, email, phone, number, textarea or select.",
                )
            })?
            .to_string();
        let required = match object.get("required") {
            None => false,
            Some(serde_json::Value::Bool(value)) => *value,
            Some(_) => {
                return Err(ApiError::validation(
                    "each form field required flag must be a boolean.",
                ));
            }
        };
        let options = clean_field_options(object.get("options"), &field_type)?;
        fields.push(FormField {
            key,
            label,
            field_type,
            required,
            options,
        });
    }
    Ok(fields)
}

fn clean_field_options(
    raw: Option<&serde_json::Value>,
    field_type: &str,
) -> Result<Vec<String>, ApiError> {
    if field_type != "select" {
        return match raw {
            None | Some(serde_json::Value::Null) => Ok(Vec::new()),
            Some(serde_json::Value::Array(items)) if items.is_empty() => Ok(Vec::new()),
            Some(_) => Err(ApiError::validation(
                "only select form fields may carry options.",
            )),
        };
    }
    let Some(items) = raw.and_then(serde_json::Value::as_array) else {
        return Err(ApiError::validation(
            "a select form field must carry an options array.",
        ));
    };
    if !(2..=MAX_SELECT_OPTIONS).contains(&items.len()) {
        return Err(ApiError::validation(
            "a select form field must carry 2-20 options.",
        ));
    }
    let mut options = Vec::with_capacity(items.len());
    let mut seen = HashSet::new();
    for item in items {
        let option = item
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty() && value.chars().count() <= 120)
            .ok_or_else(|| ApiError::validation("each select option must be 1-120 characters."))?
            .to_string();
        if !seen.insert(option.clone()) {
            return Err(ApiError::validation(
                "select options must be unique within the field.",
            ));
        }
        options.push(option);
    }
    Ok(options)
}

/// Parses a stored form definition back into
/// fields. Stored rows were validated on write, so
/// a parse failure means corrupt data and answers
/// a validation error rather than guessing.
pub fn parse_form_fields(raw: &serde_json::Value) -> Result<Vec<FormField>, ApiError> {
    clean_form_fields(raw)
}

fn valid_email_shape(raw: &str) -> bool {
    let mut parts = raw.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    !local.is_empty()
        && !local.starts_with('.')
        && !local.ends_with('.')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && raw
            .chars()
            .all(|ch| !ch.is_whitespace() && !ch.is_control())
}

fn valid_phone_shape(raw: &str) -> bool {
    let digits = raw.chars().filter(char::is_ascii_digit).count();
    (8..=15).contains(&digits)
        && raw
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '+' | ' ' | '.' | '-' | '(' | ')'))
        && raw.chars().filter(|ch| *ch == '+').count() <= 1
        && !raw[1..].contains('+')
}

fn valid_number_shape(raw: &str) -> bool {
    matches!(raw.parse::<f64>(), Ok(value) if value.is_finite())
}

/// Validates public answers against the form
/// definition and returns the normalized answers
/// object to store: unknown keys are rejected,
/// required fields must be present and non-empty,
/// every answer is a trimmed string within its
/// type cap, email/phone/number answers keep their
/// shape, and a select answer must be one of the
/// field options. Optional fields left blank are
/// dropped instead of stored empty.
pub fn clean_answers(
    fields: &[FormField],
    raw: &serde_json::Value,
) -> Result<serde_json::Value, ApiError> {
    let Some(object) = raw.as_object() else {
        return Err(ApiError::validation("answers must be an object."));
    };
    if object
        .keys()
        .any(|key| !fields.iter().any(|field| &field.key == key))
    {
        return Err(ApiError::validation(
            "answers may only carry keys defined by the form.",
        ));
    }
    let mut answers = serde_json::Map::new();
    for field in fields {
        let value = match object.get(&field.key) {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(text)) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_string())
                }
            }
            Some(_) => {
                return Err(ApiError::validation("each answer must be a string."));
            }
        };
        let Some(value) = value else {
            if field.required {
                return Err(ApiError::validation(
                    "a required form field is missing its answer.",
                ));
            }
            continue;
        };
        if value.chars().count() > field.max_answer_chars() {
            return Err(ApiError::validation(
                "an answer exceeds the length allowed for its field.",
            ));
        }
        let shape_ok = match field.field_type.as_str() {
            "email" => valid_email_shape(&value),
            "phone" => valid_phone_shape(&value),
            "number" => valid_number_shape(&value),
            "select" => field.options.contains(&value),
            _ => true,
        };
        if !shape_ok {
            return Err(ApiError::validation(
                "an answer does not match the format of its field.",
            ));
        }
        answers.insert(field.key.clone(), serde_json::Value::String(value));
    }
    Ok(serde_json::Value::Object(answers))
}

/// The submission funnel: `new` -> `contacted` ->
/// `converted`, or `new`/`contacted` -> `rejected`.
/// Converted and rejected are final.
pub fn valid_submission_transition(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("new", "contacted" | "rejected") | ("contacted", "converted" | "rejected")
    )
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

fn require_reader(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_reader() {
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

// ---------------------------------------------------------------------
// Pages (staff)
// ---------------------------------------------------------------------

/// Validated page input from the handler DTO. The
/// slug is only read at creation.
pub struct PageInput {
    pub slug: Option<String>,
    pub title: String,
    pub headline: Option<String>,
    pub body: Option<String>,
    pub call_to_action_label: Option<String>,
    pub form_fields: Option<serde_json::Value>,
}

struct CleanedPage {
    title: String,
    headline: Option<String>,
    body: Option<String>,
    call_to_action_label: Option<String>,
    form_fields: Vec<FormField>,
    form_fields_json: serde_json::Value,
}

fn clean_page(input: PageInput) -> Result<CleanedPage, ApiError> {
    let form_fields = clean_form_fields(
        input
            .form_fields
            .as_ref()
            .unwrap_or(&serde_json::Value::Array(Vec::new())),
    )?;
    let form_fields_json =
        serde_json::Value::Array(form_fields.iter().map(FormField::to_json).collect());
    Ok(CleanedPage {
        title: clean_required(&input.title, 200, "title must be 1-200 characters.")?,
        headline: clean_optional(
            input.headline,
            300,
            "headline must be at most 300 characters.",
        )?,
        body: clean_optional(input.body, 10000, "body must be at most 10000 characters.")?,
        call_to_action_label: clean_optional(
            input.call_to_action_label,
            80,
            "callToActionLabel must be at most 80 characters.",
        )?,
        form_fields,
        form_fields_json,
    })
}

fn clean_page_slug(raw: Option<&str>) -> Result<String, ApiError> {
    let slug = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::validation(
                "slug is required and must be a lowercase slug of 2-64 characters.",
            )
        })?;
    if valid_page_slug(slug) {
        Ok(slug.to_string())
    } else {
        Err(ApiError::validation(
            "slug must be a lowercase slug of 2-64 characters starting with a letter.",
        ))
    }
}

/// Page list query, already split by the handler.
pub struct PageListQuery<'a> {
    pub status: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_pages(
    pool: &PgPool,
    caller: &Caller,
    query: PageListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PageRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if PAGE_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, published, paused or archived.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    if search.is_some_and(|raw| raw.chars().count() > 200) {
        return Err(ApiError::validation(
            "search must be at most 200 characters.",
        ));
    }
    repository::list_pages(
        pool,
        &caller.center_id,
        &PageFilter { status, search },
        limit,
        offset,
    )
    .await
}

async fn fetch_page_or_404(
    pool: &PgPool,
    caller: &Caller,
    page_id: &str,
) -> Result<PageRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(page_id) {
        return Err(page_not_found());
    }
    repository::fetch_page(pool, &caller.center_id, page_id)
        .await?
        .ok_or_else(page_not_found)
}

pub async fn get_page(pool: &PgPool, caller: &Caller, page_id: &str) -> Result<PageRow, ApiError> {
    fetch_page_or_404(pool, caller, page_id).await
}

/// Creates a draft page; publishing is a separate
/// audited step so a page never goes public by
/// accident at creation time.
pub async fn create_page(
    pool: &PgPool,
    caller: &Caller,
    input: PageInput,
) -> Result<PageRow, ApiError> {
    require_manager(caller)?;
    let slug = clean_page_slug(input.slug.as_deref())?;
    let cleaned = clean_page(input)?;
    if repository::fetch_page_by_slug(pool, &caller.center_id, &slug)
        .await?
        .is_some()
    {
        return Err(slug_already_exists());
    }
    let mut tx = pool.begin().await?;
    let page_id = repository::insert_page(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &slug,
        &PageFields {
            title: &cleaned.title,
            headline: cleaned.headline.as_deref(),
            body: cleaned.body.as_deref(),
            call_to_action_label: cleaned.call_to_action_label.as_deref(),
            form_fields: &cleaned.form_fields_json,
        },
    )
    .await
    .map_err(map_page_write_error)?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        Some(&caller.user_id),
        "landing_page.created",
        "landing_page",
        &page_id,
        serde_json::json!({
            "slug": slug,
            "status": "draft",
            "formFieldCount": cleaned.form_fields.len(),
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_page_or_404(pool, caller, &page_id).await
}

/// Locks the page for a manager write; another
/// center's page reads as missing.
async fn lock_page(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    page_id: &str,
) -> Result<repository::LockedPage, ApiError> {
    if !valid_uuid(page_id) {
        return Err(page_not_found());
    }
    repository::lock_page(tx, &caller.center_id, page_id)
        .await?
        .ok_or_else(page_not_found)
}

/// Replaces the editable fields, form definition
/// included. The slug never changes, and an
/// archived page is locked. Editing a published
/// page takes effect on the public view at once.
pub async fn update_page(
    pool: &PgPool,
    caller: &Caller,
    page_id: &str,
    input: PageInput,
) -> Result<PageRow, ApiError> {
    require_manager(caller)?;
    let cleaned = clean_page(input)?;
    let mut tx = pool.begin().await?;
    let locked = lock_page(&mut tx, caller, page_id).await?;
    if locked.status == "archived" {
        return Err(page_invalid_transition(&locked.status));
    }
    repository::update_page(
        &mut tx,
        &caller.center_id,
        page_id,
        &caller.user_id,
        &PageFields {
            title: &cleaned.title,
            headline: cleaned.headline.as_deref(),
            body: cleaned.body.as_deref(),
            call_to_action_label: cleaned.call_to_action_label.as_deref(),
            form_fields: &cleaned.form_fields_json,
        },
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        Some(&caller.user_id),
        "landing_page.updated",
        "landing_page",
        page_id,
        serde_json::json!({
            "slug": locked.slug,
            "status": locked.status,
            "formFieldCount": cleaned.form_fields.len(),
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_page_or_404(pool, caller, page_id).await
}

/// One lifecycle step of a page, with the statuses
/// it may start from.
async fn transition_page(
    pool: &PgPool,
    caller: &Caller,
    page_id: &str,
    action: &str,
    from: &[&str],
    to: &str,
) -> Result<PageRow, ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_page(&mut tx, caller, page_id).await?;
    if !from.contains(&locked.status.as_str()) {
        return Err(page_invalid_transition(&locked.status));
    }
    repository::set_page_status(&mut tx, &caller.center_id, page_id, &caller.user_id, to).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        Some(&caller.user_id),
        action,
        "landing_page",
        page_id,
        serde_json::json!({
            "slug": locked.slug,
            "fromStatus": locked.status,
            "status": to,
            "formFieldCount": locked.form_field_count,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_page_or_404(pool, caller, page_id).await
}

pub async fn publish_page(
    pool: &PgPool,
    caller: &Caller,
    page_id: &str,
) -> Result<PageRow, ApiError> {
    transition_page(
        pool,
        caller,
        page_id,
        "landing_page.published",
        &["draft", "paused"],
        "published",
    )
    .await
}

pub async fn pause_page(
    pool: &PgPool,
    caller: &Caller,
    page_id: &str,
) -> Result<PageRow, ApiError> {
    transition_page(
        pool,
        caller,
        page_id,
        "landing_page.paused",
        &["published"],
        "paused",
    )
    .await
}

pub async fn archive_page(
    pool: &PgPool,
    caller: &Caller,
    page_id: &str,
) -> Result<PageRow, ApiError> {
    transition_page(
        pool,
        caller,
        page_id,
        "landing_page.archived",
        &["draft", "paused"],
        "archived",
    )
    .await
}

/// Only a draft or archived page may be removed, so
/// a live public link is never deleted by mistake.
/// Submissions of the page are kept as history.
pub async fn delete_page(pool: &PgPool, caller: &Caller, page_id: &str) -> Result<(), ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_page(&mut tx, caller, page_id).await?;
    if !matches!(locked.status.as_str(), "draft" | "archived") {
        return Err(page_invalid_transition(&locked.status));
    }
    repository::soft_delete_page(&mut tx, &caller.center_id, page_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        Some(&caller.user_id),
        "landing_page.deleted",
        "landing_page",
        page_id,
        serde_json::json!({
            "slug": locked.slug,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

// ---------------------------------------------------------------------
// Public page and submission (no authentication)
// ---------------------------------------------------------------------

/// Reads the public view of one published page. An
/// unknown center slug, an unknown page slug and a
/// page that is not published all answer the same
/// not-found.
pub async fn public_page(
    pool: &PgPool,
    center_slug: &str,
    page_slug: &str,
) -> Result<PublicPageRow, ApiError> {
    let center_slug = center_slug.trim();
    let page_slug = page_slug.trim();
    if center_slug.is_empty() || center_slug.chars().count() > 64 || !valid_page_slug(page_slug) {
        return Err(page_not_found());
    }
    repository::fetch_public_page(pool, center_slug, page_slug)
        .await?
        .ok_or_else(page_not_found)
}

/// Accepts one public submission for a published
/// page: answers are validated against the form
/// definition, stored as submitted JSON with status
/// `new`, and audited with slug and answer count
/// only -- never the answers themselves. The insert
/// re-checks the page as still published, so a page
/// paused mid-request accepts nothing.
pub async fn submit_public(
    pool: &PgPool,
    center_slug: &str,
    page_slug: &str,
    answers: &serde_json::Value,
) -> Result<SubmissionRow, ApiError> {
    let page = public_page(pool, center_slug, page_slug).await?;
    let fields = parse_form_fields(&page.form_fields)?;
    let cleaned = clean_answers(&fields, answers)?;
    let answer_count = cleaned.as_object().map_or(0, serde_json::Map::len);
    let mut tx = pool.begin().await?;
    let submission_id =
        repository::insert_submission(&mut tx, &page.center_id, &page.page_id, &cleaned)
            .await?
            .ok_or_else(page_not_found)?;
    repository::audit_tx(
        &mut tx,
        &page.center_id,
        None,
        "form_submission.created",
        "form_submission",
        &submission_id,
        serde_json::json!({
            "slug": page.slug,
            "status": "new",
            "answerCount": answer_count,
        }),
    )
    .await?;
    tx.commit().await?;
    repository::fetch_submission(pool, &page.center_id, &submission_id)
        .await?
        .ok_or_else(submission_not_found)
}

// ---------------------------------------------------------------------
// Submissions (staff)
// ---------------------------------------------------------------------

/// Submission list query, already split by the
/// handler.
pub struct SubmissionListQuery<'a> {
    pub status: Option<&'a str>,
    pub landing_page_id: Option<&'a str>,
}

pub async fn list_submissions(
    pool: &PgPool,
    caller: &Caller,
    query: SubmissionListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SubmissionRow>, i64), ApiError> {
    require_reader(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if SUBMISSION_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be new, contacted, converted or rejected.",
            ));
        }
    };
    let landing_page_id = match query.landing_page_id {
        None => None,
        Some(raw) if valid_uuid(raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "landingPageId must be a landing page id.",
            ));
        }
    };
    repository::list_submissions(
        pool,
        &caller.center_id,
        &SubmissionFilter {
            status,
            landing_page_id,
        },
        limit,
        offset,
    )
    .await
}

async fn fetch_submission_or_404(
    pool: &PgPool,
    caller: &Caller,
    submission_id: &str,
) -> Result<SubmissionRow, ApiError> {
    require_reader(caller)?;
    if !valid_uuid(submission_id) {
        return Err(submission_not_found());
    }
    repository::fetch_submission(pool, &caller.center_id, submission_id)
        .await?
        .ok_or_else(submission_not_found)
}

pub async fn get_submission(
    pool: &PgPool,
    caller: &Caller,
    submission_id: &str,
) -> Result<SubmissionRow, ApiError> {
    fetch_submission_or_404(pool, caller, submission_id).await
}

/// Moves one submission through the lead funnel.
/// Converted and rejected are final.
pub async fn set_submission_status(
    pool: &PgPool,
    caller: &Caller,
    submission_id: &str,
    status: &str,
) -> Result<SubmissionRow, ApiError> {
    require_manager(caller)?;
    let status = status.trim();
    if !SUBMISSION_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be new, contacted, converted or rejected.",
        ));
    }
    let mut tx = pool.begin().await?;
    if !valid_uuid(submission_id) {
        return Err(submission_not_found());
    }
    let locked = repository::lock_submission(&mut tx, &caller.center_id, submission_id)
        .await?
        .ok_or_else(submission_not_found)?;
    if !valid_submission_transition(&locked.status, status) {
        return Err(submission_invalid_transition(&locked.status));
    }
    repository::set_submission_status(
        &mut tx,
        &caller.center_id,
        submission_id,
        &caller.user_id,
        status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        Some(&caller.user_id),
        "form_submission.status_changed",
        "form_submission",
        submission_id,
        serde_json::json!({
            "slug": locked.page_slug,
            "fromStatus": locked.status,
            "status": status,
        }),
    )
    .await?;
    tx.commit().await?;
    fetch_submission_or_404(pool, caller, submission_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_fields() -> Vec<FormField> {
        clean_form_fields(&serde_json::json!([
            { "key": "full_name", "label": "Họ tên", "type": "text", "required": true },
            { "key": "email", "label": "Email", "type": "email", "required": true },
            { "key": "phone", "label": "Số điện thoại", "type": "phone" },
            { "key": "age", "label": "Tuổi", "type": "number" },
            { "key": "note", "label": "Ghi chú", "type": "textarea" },
            {
                "key": "course",
                "label": "Khoá học",
                "type": "select",
                "required": true,
                "options": ["IELTS", "TOEIC"]
            }
        ]))
        .expect("sample form is valid")
    }

    #[test]
    fn page_slug_and_field_key_rules_hold() {
        assert!(valid_page_slug("tuyen-sinh-2026"));
        assert!(valid_page_slug("ielts"));
        assert!(!valid_page_slug("a"));
        assert!(!valid_page_slug("Tuyen-Sinh"));
        assert!(!valid_page_slug("1st-page"));
        assert!(!valid_page_slug("has space"));
        assert!(!valid_page_slug("trailing-"));
        assert!(!valid_page_slug("double--dash"));
        assert!(!valid_page_slug(&"a".repeat(65)));

        assert!(valid_field_key("full_name"));
        assert!(!valid_field_key("fullName"));
        assert!(!valid_field_key("full-name"));
        assert!(!valid_field_key("1st"));
    }

    #[test]
    fn form_field_validation_rules_hold() {
        let fields = sample_fields();
        assert_eq!(fields.len(), 6);
        assert!(fields[0].required);
        assert!(!fields[2].required);
        assert_eq!(fields[5].options, vec!["IELTS", "TOEIC"]);

        // Empty form is allowed; a page may publish
        // without collecting anything yet.
        assert_eq!(
            clean_form_fields(&serde_json::json!([]))
                .expect("empty form")
                .len(),
            0
        );

        // Not an array, too many fields, duplicate
        // keys, unknown type and unknown object keys.
        assert!(clean_form_fields(&serde_json::json!({})).is_err());
        let many: Vec<serde_json::Value> = (0..21)
            .map(|index| {
                serde_json::json!({
                    "key": format!("field_{index}"),
                    "label": "Field",
                    "type": "text"
                })
            })
            .collect();
        assert!(clean_form_fields(&serde_json::Value::Array(many)).is_err());
        assert!(clean_form_fields(&serde_json::json!([
            { "key": "email", "label": "Email", "type": "email" },
            { "key": "email", "label": "Email 2", "type": "email" }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            { "key": "when", "label": "When", "type": "date" }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            { "key": "name", "label": "Name", "type": "text", "placeholder": "x" }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            { "key": "name", "label": " ", "type": "text" }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            { "key": "name", "label": "Name", "type": "text", "required": "yes" }
        ]))
        .is_err());

        // Select needs 2-20 unique options; other
        // types must carry none.
        assert!(clean_form_fields(&serde_json::json!([
            { "key": "course", "label": "Course", "type": "select" }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            {
                "key": "course", "label": "Course", "type": "select",
                "options": ["IELTS"]
            }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            {
                "key": "course", "label": "Course", "type": "select",
                "options": ["IELTS", "IELTS"]
            }
        ]))
        .is_err());
        assert!(clean_form_fields(&serde_json::json!([
            {
                "key": "name", "label": "Name", "type": "text",
                "options": ["a", "b"]
            }
        ]))
        .is_err());
    }

    #[test]
    fn answer_validation_rules_hold() {
        let fields = sample_fields();
        let cleaned = clean_answers(
            &fields,
            &serde_json::json!({
                "full_name": "  Nguyễn Văn A  ",
                "email": "a@example.com",
                "phone": "+84 912 345 678",
                "age": "21",
                "note": "",
                "course": "IELTS"
            }),
        )
        .expect("valid answers");
        assert_eq!(cleaned["full_name"], "Nguyễn Văn A");
        // A blank optional answer is dropped, not
        // stored empty.
        assert!(cleaned.get("note").is_none());

        // Missing or blank required, unknown key,
        // non-string answer.
        assert!(clean_answers(
            &fields,
            &serde_json::json!({ "email": "a@example.com", "course": "IELTS" })
        )
        .is_err());
        assert!(clean_answers(
            &fields,
            &serde_json::json!({
                "full_name": "  ", "email": "a@example.com", "course": "IELTS"
            })
        )
        .is_err());
        assert!(clean_answers(
            &fields,
            &serde_json::json!({
                "full_name": "A", "email": "a@example.com",
                "course": "IELTS", "is_admin": "true"
            })
        )
        .is_err());
        assert!(clean_answers(
            &fields,
            &serde_json::json!({
                "full_name": "A", "email": "a@example.com",
                "course": "IELTS", "age": 21
            })
        )
        .is_err());
        assert!(clean_answers(&fields, &serde_json::json!([])).is_err());

        // Type shapes and select membership.
        for (key, bad) in [
            ("email", "not-an-email"),
            ("email", "a@b"),
            ("phone", "123"),
            ("phone", "call-me"),
            ("age", "twenty"),
            ("age", "NaN"),
            ("course", "SAT"),
        ] {
            let mut answers = serde_json::json!({
                "full_name": "A", "email": "a@example.com", "course": "IELTS"
            });
            answers[key] = serde_json::json!(bad);
            assert!(
                clean_answers(&fields, &answers).is_err(),
                "{key}={bad} must be rejected"
            );
        }

        // Length caps per type.
        let mut answers = serde_json::json!({
            "full_name": "A", "email": "a@example.com", "course": "IELTS"
        });
        answers["note"] = serde_json::json!("x".repeat(2001));
        assert!(clean_answers(&fields, &answers).is_err());
    }

    #[test]
    fn submission_funnel_rules_hold() {
        assert!(valid_submission_transition("new", "contacted"));
        assert!(valid_submission_transition("new", "rejected"));
        assert!(valid_submission_transition("contacted", "converted"));
        assert!(valid_submission_transition("contacted", "rejected"));
        // No skipping the contact step, no way back,
        // converted/rejected are final.
        assert!(!valid_submission_transition("new", "converted"));
        assert!(!valid_submission_transition("contacted", "new"));
        assert!(!valid_submission_transition("converted", "contacted"));
        assert!(!valid_submission_transition("rejected", "new"));
        assert!(!valid_submission_transition("new", "new"));
    }

    #[test]
    fn page_validation_rules_hold() {
        let input = |title: &str| PageInput {
            slug: Some("tuyen-sinh".to_string()),
            title: title.to_string(),
            headline: None,
            body: None,
            call_to_action_label: None,
            form_fields: None,
        };
        let cleaned = clean_page(input("Tuyển sinh")).expect("defaults apply");
        assert_eq!(cleaned.form_fields.len(), 0);
        assert!(clean_page(input("  ")).is_err());
        assert!(clean_page_slug(Some("Bad Slug")).is_err());
        assert!(clean_page_slug(None).is_err());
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

    struct Fixture {
        center_id: String,
        center_slug: String,
        manager_id: String,
        coordinator_id: String,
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
        let slug = format!("landing-pages-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Landing Pages Test', $1) RETURNING id::text",
            &[&slug],
        )
        .await;
        let mut user_ids = Vec::new();
        for (name, role) in [
            ("manager", "ACADEMIC_MANAGER"),
            ("coordinator", "CLASS_COORDINATOR"),
        ] {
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
            center_slug: slug,
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    fn page_input() -> PageInput {
        PageInput {
            slug: Some("tuyen-sinh-ielts".to_string()),
            title: "Tuyển sinh IELTS".to_string(),
            headline: Some("Học IELTS cùng trung tâm".to_string()),
            body: Some("Đăng ký để được tư vấn.".to_string()),
            call_to_action_label: Some("Đăng ký ngay".to_string()),
            form_fields: Some(serde_json::json!([
                {
                    "key": "full_name", "label": "Họ tên",
                    "type": "text", "required": true
                },
                {
                    "key": "email", "label": "Email",
                    "type": "email", "required": true
                },
                {
                    "key": "course", "label": "Khoá học",
                    "type": "select", "required": true,
                    "options": ["IELTS", "TOEIC"]
                }
            ])),
        }
    }

    fn valid_answers() -> serde_json::Value {
        serde_json::json!({
            "full_name": "Nguyễn Văn A",
            "email": "a@example.com",
            "course": "IELTS"
        })
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn page_lifecycle_public_submission_and_funnel() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // The coordinator reads but never manages.
        let denied = create_page(&pool, &coordinator, page_input())
            .await
            .expect_err("coordinator cannot create a page");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let created = create_page(&pool, &manager, page_input())
            .await
            .expect("manager creates page");
        assert_eq!(created.status, "draft");

        // The live slug is unique inside the center.
        let duplicate = create_page(&pool, &manager, page_input())
            .await
            .expect_err("duplicate live slug conflicts");
        assert_eq!(duplicate.code, "LANDING_PAGE_SLUG_ALREADY_EXISTS");

        // A draft page is invisible and unsubmittable
        // on the public surface.
        let hidden = public_page(&pool, &fixture.center_slug, "tuyen-sinh-ielts")
            .await
            .expect_err("draft page must read as missing");
        assert_eq!(hidden.code, "LANDING_PAGE_NOT_FOUND");
        let blocked = submit_public(
            &pool,
            &fixture.center_slug,
            "tuyen-sinh-ielts",
            &valid_answers(),
        )
        .await
        .expect_err("draft page accepts no submission");
        assert_eq!(blocked.code, "LANDING_PAGE_NOT_FOUND");

        let published = publish_page(&pool, &manager, &created.id)
            .await
            .expect("publish page");
        assert_eq!(published.status, "published");
        assert!(published.published_at.is_some());

        // The public view carries content and form,
        // and a valid submission lands as `new`.
        let public = public_page(&pool, &fixture.center_slug, "tuyen-sinh-ielts")
            .await
            .expect("read published page");
        assert_eq!(public.title, "Tuyển sinh IELTS");
        let submission = submit_public(
            &pool,
            &fixture.center_slug,
            "tuyen-sinh-ielts",
            &valid_answers(),
        )
        .await
        .expect("submit to published page");
        assert_eq!(submission.status, "new");
        assert_eq!(submission.answers["email"], "a@example.com");

        // Invalid answers are rejected before storing.
        let invalid = submit_public(
            &pool,
            &fixture.center_slug,
            "tuyen-sinh-ielts",
            &serde_json::json!({
                "full_name": "A", "email": "not-an-email", "course": "SAT"
            }),
        )
        .await
        .expect_err("invalid answers are rejected");
        assert_eq!(invalid.code, "VALIDATION_FAILED");

        // A published page cannot be archived or
        // deleted before it is paused.
        let blocked_archive = archive_page(&pool, &manager, &created.id)
            .await
            .expect_err("published page must pause first");
        assert_eq!(blocked_archive.code, "LANDING_PAGE_INVALID_TRANSITION");
        let blocked_delete = delete_page(&pool, &manager, &created.id)
            .await
            .expect_err("published page cannot be deleted");
        assert_eq!(blocked_delete.code, "LANDING_PAGE_INVALID_TRANSITION");

        // The funnel: new -> contacted -> converted,
        // and converted is final.
        let listed = list_submissions(
            &pool,
            &coordinator,
            SubmissionListQuery {
                status: Some("new"),
                landing_page_id: Some(&created.id),
            },
            20,
            0,
        )
        .await
        .expect("coordinator lists submissions");
        assert_eq!(listed.1, 1);
        let skipped = set_submission_status(&pool, &manager, &submission.id, "converted")
            .await
            .expect_err("funnel cannot skip contacted");
        assert_eq!(skipped.code, "FORM_SUBMISSION_INVALID_TRANSITION");
        let contacted = set_submission_status(&pool, &manager, &submission.id, "contacted")
            .await
            .expect("contact submission");
        assert_eq!(contacted.status, "contacted");
        let converted = set_submission_status(&pool, &manager, &submission.id, "converted")
            .await
            .expect("convert submission");
        assert_eq!(converted.status, "converted");
        let reopened = set_submission_status(&pool, &manager, &submission.id, "rejected")
            .await
            .expect_err("converted submission is final");
        assert_eq!(reopened.code, "FORM_SUBMISSION_INVALID_TRANSITION");

        // Pausing closes the public surface again;
        // archiving then locks edits.
        let paused = pause_page(&pool, &manager, &created.id)
            .await
            .expect("pause page");
        assert_eq!(paused.status, "paused");
        let hidden = public_page(&pool, &fixture.center_slug, "tuyen-sinh-ielts")
            .await
            .expect_err("paused page must read as missing");
        assert_eq!(hidden.code, "LANDING_PAGE_NOT_FOUND");
        let archived = archive_page(&pool, &manager, &created.id)
            .await
            .expect("archive paused page");
        assert_eq!(archived.status, "archived");
        let locked = update_page(&pool, &manager, &created.id, page_input())
            .await
            .expect_err("archived page is locked");
        assert_eq!(locked.code, "LANDING_PAGE_INVALID_TRANSITION");

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.pages_archived, 1);
        assert_eq!(summary.submissions_converted, 1);
        assert_eq!(summary.submissions_total, 1);

        // Deleting the archived page frees its slug;
        // the submission stays as history.
        delete_page(&pool, &manager, &created.id)
            .await
            .expect("delete archived page");
        let gone = get_page(&pool, &manager, &created.id)
            .await
            .expect_err("deleted page reads as missing");
        assert_eq!(gone.code, "LANDING_PAGE_NOT_FOUND");
        let recreated = create_page(&pool, &manager, page_input())
            .await
            .expect("slug is free after delete");
        assert_eq!(recreated.slug, "tuyen-sinh-ielts");
        let kept = get_submission(&pool, &manager, &submission.id)
            .await
            .expect("submission survives page delete");
        assert_eq!(kept.status, "converted");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn foreign_center_is_hidden() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let created = create_page(&pool, &manager, page_input())
            .await
            .expect("create page");
        publish_page(&pool, &manager, &created.id)
            .await
            .expect("publish page");

        let foreign = Caller {
            user_id: other.manager_id.clone(),
            center_id: other.center_id.clone(),
            roles: vec!["ACADEMIC_MANAGER".to_string()],
        };
        let hidden = get_page(&pool, &foreign, &created.id)
            .await
            .expect_err("foreign page must read as missing");
        assert_eq!(hidden.code, "LANDING_PAGE_NOT_FOUND");

        // The same slug in another center is its own
        // page, and the public surface keeps the two
        // centers apart by center slug.
        let own = create_page(&pool, &foreign, page_input())
            .await
            .expect("same slug in another center");
        assert_ne!(own.id, created.id);
        let public = public_page(&pool, &fixture.center_slug, "tuyen-sinh-ielts")
            .await
            .expect("published page of first center");
        assert_eq!(public.page_id, created.id);
        let unpublished = public_page(&pool, &other.center_slug, "tuyen-sinh-ielts")
            .await
            .expect_err("draft page of other center stays hidden");
        assert_eq!(unpublished.code, "LANDING_PAGE_NOT_FOUND");
        let unknown_center = public_page(&pool, "no-such-center", "tuyen-sinh-ielts")
            .await
            .expect_err("unknown center reads as missing");
        assert_eq!(unknown_center.code, "LANDING_PAGE_NOT_FOUND");
    }
}
