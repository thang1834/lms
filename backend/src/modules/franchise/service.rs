//! Service layer for the franchise partner
//! and white-label registry (feature 79):
//! per-center franchise partners, their
//! white-label brand packages and the
//! operational readiness checklist.
//! Handlers authenticate and check the
//! permission; this layer re-checks the
//! matrix role from the caller's roles, so a
//! custom role holding a permission alone
//! reaches nothing.
//!
//! Boundary: the registry records the
//! franchise relationship and the planned
//! white-label identity only. It stores no
//! fee, price or royalty, drafts no contract
//! and asserts no legal effect (feature 78),
//! resolves no domain and issues no
//! certificate (the domain is an unverified
//! reference string), creates no tenant, and
//! does not replace the live multi-brand
//! registry of feature 50 -- brand profiles,
//! hostname resolution and templates stay
//! there.
//!
//! Assumptions pending the owner's word: the
//! partner lifecycle and transitions,
//! activation requiring one active package
//! plus every required checklist item done or
//! waived, termination returning
//! active packages to draft (suspension
//! keeps the active package reserved), one active
//! package per partner, package activation
//! requiring a domain reference and a partner
//! in negotiating/active, the checklist kinds
//! and statuses, read+manage limited to
//! SUPER_ADMIN/ACADEMIC_MANAGER (no
//! CLASS_COORDINATOR, no PLATFORM_ADMIN).

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::franchise::repository::{
    self, ChecklistFields, ChecklistRow, PackageFields, PackageRow, PartnerFields, PartnerRow,
    SummaryRow,
};

pub const PARTNER_STATUSES: [&str; 5] = [
    "prospect",
    "negotiating",
    "active",
    "suspended",
    "terminated",
];
pub const PACKAGE_STATUSES: [&str; 2] = ["draft", "active"];
pub const CHECKLIST_KINDS: [&str; 6] = [
    "facility",
    "training",
    "branding",
    "technical",
    "operations",
    "other",
];
pub const CHECKLIST_STATUSES: [&str; 5] = ["pending", "in_progress", "done", "blocked", "waived"];

/// Roles that may read and manage the
/// registry. Partner records are commercially
/// sensitive, so CLASS_COORDINATOR is not a
/// reader here, and PLATFORM_ADMIN receives
/// nothing until the owner decides a
/// platform-level franchise view.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

/// Authenticated caller with matrix roles, built
/// by the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn has_role(&self, roles: &[&str]) -> bool {
        self.roles.iter().any(|role| roles.contains(&role.as_str()))
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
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

fn partner_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "FRANCHISE_PARTNER_NOT_FOUND",
        "The requested franchise partner does not exist.",
    )
}

fn package_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "FRANCHISE_PACKAGE_NOT_FOUND",
        "The requested white-label package does not exist.",
    )
}

fn checklist_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "FRANCHISE_CHECKLIST_ITEM_NOT_FOUND",
        "The requested franchise checklist item does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FRANCHISE_INVALID_TRANSITION",
        "The franchise record cannot move to that state from its current state.",
    )
}

fn partner_code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "FRANCHISE_PARTNER_CODE_ALREADY_EXISTS",
        "Another franchise partner of this center already uses that code.",
    )
}

fn package_code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "FRANCHISE_PACKAGE_CODE_ALREADY_EXISTS",
        "Another white-label package of this center already uses that code.",
    )
}

fn package_domain_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "FRANCHISE_PACKAGE_DOMAIN_ALREADY_EXISTS",
        "Another white-label package of this center already states that domain reference.",
    )
}

fn package_active_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "FRANCHISE_PACKAGE_ACTIVE_ALREADY_EXISTS",
        "This partner already has an active white-label package; return it to draft first.",
    )
}

fn partner_not_ready() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FRANCHISE_PARTNER_NOT_READY",
        "Activate one white-label package and finish or waive every required checklist item before activating the partner.",
    )
}

fn package_not_ready() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "FRANCHISE_PACKAGE_NOT_READY",
        "State a domain reference and move the partner to negotiating or active before activating the package. The domain reference is never verified here.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One franchise partner stated by staff. No
/// fee, price or contract term is stated.
pub struct PartnerInput {
    pub code: String,
    pub organization_name: String,
    pub region_label: Option<String>,
    pub description: Option<String>,
}

/// One white-label package stated by staff.
/// `domain_reference` is an unverified string;
/// `logo_reference` is a URL or text reference,
/// never an uploaded file.
pub struct PackageInput {
    pub partner_id: String,
    pub code: String,
    pub display_name: String,
    pub tagline: Option<String>,
    pub primary_color: Option<String>,
    pub accent_color: Option<String>,
    pub logo_reference: Option<String>,
    pub domain_reference: Option<String>,
}

/// One readiness checklist item stated by staff.
pub struct ChecklistInput {
    pub partner_id: String,
    pub package_id: Option<String>,
    pub kind: Option<String>,
    pub title: String,
    pub description: Option<String>,
    pub is_required: Option<bool>,
    pub due_date: Option<String>,
    pub sort_order: Option<i32>,
}

// ---------------------------------------------------------------------
// Validation helpers
// ---------------------------------------------------------------------

fn clean_label(
    value: &str,
    min: usize,
    max: usize,
    message: &'static str,
) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    let count = cleaned.chars().count();
    if count < min || count > max {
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
        Some(raw) => clean_required_choice(&raw, allowed, message),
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

/// Registry codes are stable slugs: lowercase
/// letters, digits, underscores and dashes,
/// starting with a letter or digit.
pub fn clean_code(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = (2..=80).contains(&cleaned.chars().count())
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
        && cleaned
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "code must be 2-80 lowercase letters, digits, underscores or dashes.",
        ))
    }
}

/// Brand colors are `#rrggbb` hex, normalized
/// to lowercase (same shape as feature 50).
pub fn clean_color(value: &str, message: &'static str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let valid = cleaned.len() == 7
        && cleaned.starts_with('#')
        && cleaned[1..].chars().all(|ch| ch.is_ascii_hexdigit());
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(message))
    }
}

/// A domain *reference* is hostname-shaped
/// text staff state for the planned
/// white-label identity. It is normalized to
/// lowercase and shape-checked only: nothing
/// resolves it, proves ownership, or issues a
/// certificate, and uniqueness is per center.
pub fn clean_domain_reference(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_ascii_lowercase();
    let labels: Vec<&str> = cleaned.split('.').collect();
    let valid = (4..=253).contains(&cleaned.len())
        && labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        })
        && labels
            .last()
            .is_some_and(|tld| tld.len() >= 2 && tld.chars().all(|ch| ch.is_ascii_lowercase()));
    if valid {
        Ok(cleaned)
    } else {
        Err(ApiError::validation(
            "domainReference must be a hostname-shaped reference such as hoc.example.com; it is stored unverified and never resolved here.",
        ))
    }
}

/// A real calendar date in `YYYY-MM-DD` form
/// (leap years included), or a validation
/// error.
pub fn clean_due_date(value: &str) -> Result<String, ApiError> {
    let cleaned = value.trim().to_string();
    let bytes = cleaned.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit());
    if !shape_ok {
        return Err(ApiError::validation(
            "dueDate must be a real date in YYYY-MM-DD form.",
        ));
    }
    let year: i32 = cleaned[0..4].parse().unwrap_or(0);
    let month: u32 = cleaned[5..7].parse().unwrap_or(0);
    let day: u32 = cleaned[8..10].parse().unwrap_or(0);
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if !(2000..=2100).contains(&year) || day == 0 || day > days_in_month {
        return Err(ApiError::validation(
            "dueDate must be a real date in YYYY-MM-DD form.",
        ));
    }
    Ok(cleaned)
}

/// Partner lifecycle: prospect negotiates or
/// ends; negotiating can fall back, activate
/// (gated) or end; active suspends or ends;
/// suspended resumes (gated) or ends;
/// terminated is final.
pub fn partner_can_transition(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("prospect", "negotiating")
            | ("prospect", "terminated")
            | ("negotiating", "prospect")
            | ("negotiating", "active")
            | ("negotiating", "terminated")
            | ("active", "suspended")
            | ("active", "terminated")
            | ("suspended", "active")
            | ("suspended", "terminated")
    )
}

/// Checklist lifecycle: work starts, blocks,
/// finishes or is waived; finished/waived
/// items can reopen to pending.
pub fn checklist_can_transition(from: &str, to: &str) -> bool {
    matches!(
        (from, to),
        ("pending", "in_progress")
            | ("pending", "done")
            | ("pending", "blocked")
            | ("pending", "waived")
            | ("in_progress", "pending")
            | ("in_progress", "done")
            | ("in_progress", "blocked")
            | ("in_progress", "waived")
            | ("blocked", "pending")
            | ("blocked", "in_progress")
            | ("blocked", "waived")
            | ("done", "pending")
            | ("waived", "pending")
    )
}

async fn validate_partner_fields(
    pool: &PgPool,
    caller: &Caller,
    input: PartnerInput,
    except_id: Option<&str>,
) -> Result<PartnerFields, ApiError> {
    let code = clean_code(&input.code)?;
    if repository::partner_code_taken(pool, &caller.center_id, &code, except_id).await? {
        return Err(partner_code_already_exists());
    }
    Ok(PartnerFields {
        code,
        organization_name: clean_label(
            &input.organization_name,
            2,
            200,
            "organizationName must be 2-200 characters.",
        )?,
        region_label: clean_optional(
            input.region_label,
            120,
            "regionLabel must be at most 120 characters.",
        )?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
    })
}

async fn validate_package_fields(
    pool: &PgPool,
    caller: &Caller,
    input: PackageInput,
    except_id: Option<&str>,
) -> Result<PackageFields, ApiError> {
    let partner_id = parse_id(&input.partner_id).map_err(|_| partner_not_found())?;
    let partner_status = repository::partner_status_of(pool, &caller.center_id, &partner_id)
        .await?
        .ok_or_else(partner_not_found)?;
    if partner_status == "terminated" {
        return Err(invalid_transition());
    }
    let code = clean_code(&input.code)?;
    if repository::package_code_taken(pool, &caller.center_id, &code, except_id).await? {
        return Err(package_code_already_exists());
    }
    let domain_reference = match clean_optional(
        input.domain_reference,
        253,
        "domainReference must be at most 253 characters.",
    )? {
        None => None,
        Some(raw) => Some(clean_domain_reference(&raw)?),
    };
    if let Some(domain) = &domain_reference {
        if repository::package_domain_taken(pool, &caller.center_id, domain, except_id).await? {
            return Err(package_domain_already_exists());
        }
    }
    Ok(PackageFields {
        partner_id,
        code,
        display_name: clean_label(
            &input.display_name,
            2,
            160,
            "displayName must be 2-160 characters.",
        )?,
        tagline: clean_optional(
            input.tagline,
            240,
            "tagline must be at most 240 characters.",
        )?,
        primary_color: match clean_optional(
            input.primary_color,
            7,
            "primaryColor must be a #rrggbb hex color.",
        )? {
            None => "#0f766e".to_string(),
            Some(raw) => clean_color(&raw, "primaryColor must be a #rrggbb hex color.")?,
        },
        accent_color: match clean_optional(
            input.accent_color,
            7,
            "accentColor must be a #rrggbb hex color.",
        )? {
            None => "#f59e0b".to_string(),
            Some(raw) => clean_color(&raw, "accentColor must be a #rrggbb hex color.")?,
        },
        logo_reference: clean_optional(
            input.logo_reference,
            500,
            "logoReference must be at most 500 characters.",
        )?,
        domain_reference,
    })
}

async fn validate_checklist_fields(
    pool: &PgPool,
    caller: &Caller,
    input: ChecklistInput,
) -> Result<ChecklistFields, ApiError> {
    let partner_id = parse_id(&input.partner_id).map_err(|_| partner_not_found())?;
    let partner_status = repository::partner_status_of(pool, &caller.center_id, &partner_id)
        .await?
        .ok_or_else(partner_not_found)?;
    if partner_status == "terminated" {
        return Err(invalid_transition());
    }
    let package_id = match clean_optional(input.package_id, 64, "packageId must be a UUID.")? {
        None => None,
        Some(raw) => {
            let package_id = parse_id(&raw).map_err(|_| package_not_found())?;
            let owner = repository::package_partner_of(pool, &caller.center_id, &package_id)
                .await?
                .ok_or_else(package_not_found)?;
            if owner != partner_id {
                return Err(ApiError::validation(
                    "packageId must belong to the stated partner.",
                ));
            }
            Some(package_id)
        }
    };
    let due_date = match clean_optional(input.due_date, 10, "dueDate must be YYYY-MM-DD.")? {
        None => None,
        Some(raw) => Some(clean_due_date(&raw)?),
    };
    let sort_order = input.sort_order.unwrap_or(100);
    if !(1..=1000).contains(&sort_order) {
        return Err(ApiError::validation(
            "sortOrder must be between 1 and 1000.",
        ));
    }
    Ok(ChecklistFields {
        partner_id,
        package_id,
        kind: clean_choice(
            input.kind,
            &CHECKLIST_KINDS,
            "operations",
            "kind must be facility, training, branding, technical, operations or other.",
        )?,
        title: clean_label(&input.title, 2, 200, "title must be 2-200 characters.")?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
        is_required: input.is_required.unwrap_or(true),
        due_date,
        sort_order,
    })
}

// ---------------------------------------------------------------------
// Partners
// ---------------------------------------------------------------------

pub async fn list_partners(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PartnerRow>, i64), ApiError> {
    require_manager(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &PARTNER_STATUSES,
            "status must be prospect, negotiating, active, suspended or terminated.",
        )?;
    }
    repository::list_partners(pool, &caller.center_id, status, limit, offset).await
}

pub async fn get_partner(
    pool: &PgPool,
    caller: &Caller,
    partner_id: &str,
) -> Result<PartnerRow, ApiError> {
    require_manager(caller)?;
    let partner_id = parse_id(partner_id).map_err(|_| partner_not_found())?;
    repository::get_partner(pool, &caller.center_id, &partner_id)
        .await?
        .ok_or_else(partner_not_found)
}

pub async fn create_partner(
    pool: &PgPool,
    caller: &Caller,
    input: PartnerInput,
) -> Result<PartnerRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_partner_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let partner_id =
        repository::insert_partner_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.partner_created",
        "franchise_partner",
        &partner_id,
        serde_json::json!({
            "status": "prospect",
            "hasRegionLabel": fields.region_label.is_some(),
            "hasDescription": fields.description.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_partner(pool, caller, &partner_id).await
}

/// Replaces one partner record. A terminated
/// partner is frozen history.
pub async fn update_partner(
    pool: &PgPool,
    caller: &Caller,
    partner_id: &str,
    input: PartnerInput,
) -> Result<PartnerRow, ApiError> {
    require_manager(caller)?;
    let partner_id = parse_id(partner_id).map_err(|_| partner_not_found())?;
    let fields = validate_partner_fields(pool, caller, input, Some(&partner_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_partner_tx(&mut tx, &caller.center_id, &partner_id)
        .await?
        .ok_or_else(partner_not_found)?;
    if locked.status == "terminated" {
        return Err(invalid_transition());
    }
    repository::update_partner_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &partner_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.partner_updated",
        "franchise_partner",
        &partner_id,
        serde_json::json!({
            "status": locked.status,
            "hasRegionLabel": fields.region_label.is_some(),
            "hasDescription": fields.description.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_partner(pool, caller, &partner_id).await
}

/// Moves one partner along its lifecycle.
/// Activation (including resuming from
/// suspended) needs one active white-label
/// package and every required checklist item
/// done or waived; termination returns
/// active packages to draft in the same
/// transaction, while suspension keeps the
/// active package reserved so the partner
/// can resume. Nothing here creates a
/// tenant or asserts a contract.
pub async fn transition_partner(
    pool: &PgPool,
    caller: &Caller,
    partner_id: &str,
    to_status: &str,
) -> Result<PartnerRow, ApiError> {
    require_manager(caller)?;
    let partner_id = parse_id(partner_id).map_err(|_| partner_not_found())?;
    let to_status = clean_required_choice(
        to_status,
        &PARTNER_STATUSES,
        "toStatus must be prospect, negotiating, active, suspended or terminated.",
    )?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_partner_tx(&mut tx, &caller.center_id, &partner_id)
        .await?
        .ok_or_else(partner_not_found)?;
    if !partner_can_transition(&locked.status, &to_status) {
        return Err(invalid_transition());
    }
    if to_status == "active" && (locked.packages_active == 0 || locked.checklist_required_open > 0)
    {
        return Err(partner_not_ready());
    }
    let mut packages_deactivated = 0_u64;
    if to_status == "terminated" {
        packages_deactivated = repository::deactivate_partner_packages_tx(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            &partner_id,
        )
        .await?;
    }
    repository::set_partner_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &partner_id,
        &to_status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.partner_transitioned",
        "franchise_partner",
        &partner_id,
        serde_json::json!({
            "fromStatus": locked.status,
            "toStatus": to_status,
            "packagesActive": locked.packages_active,
            "packagesDeactivated": packages_deactivated,
            "checklistRequiredOpen": locked.checklist_required_open,
        }),
    )
    .await?;
    tx.commit().await?;
    get_partner(pool, caller, &partner_id).await
}

/// Soft-deletes one prospect or terminated
/// partner together with its packages and
/// checklist items.
pub async fn delete_partner(
    pool: &PgPool,
    caller: &Caller,
    partner_id: &str,
) -> Result<PartnerRow, ApiError> {
    require_manager(caller)?;
    let partner_id = parse_id(partner_id).map_err(|_| partner_not_found())?;
    let partner = get_partner(pool, caller, &partner_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_partner_tx(&mut tx, &caller.center_id, &partner_id)
        .await?
        .ok_or_else(partner_not_found)?;
    if locked.status != "prospect" && locked.status != "terminated" {
        return Err(invalid_transition());
    }
    let (packages_closed, items_closed) =
        repository::delete_partner_tx(&mut tx, &caller.center_id, &caller.user_id, &partner_id)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.partner_deleted",
        "franchise_partner",
        &partner_id,
        serde_json::json!({
            "status": locked.status,
            "packagesClosed": packages_closed,
            "checklistItemsClosed": items_closed,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(partner)
}

// ---------------------------------------------------------------------
// White-label packages
// ---------------------------------------------------------------------

pub async fn list_packages(
    pool: &PgPool,
    caller: &Caller,
    partner_id: Option<&str>,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<PackageRow>, i64), ApiError> {
    require_manager(caller)?;
    let partner_id = match partner_id {
        None => None,
        Some(raw) => Some(parse_id(raw).map_err(|_| partner_not_found())?),
    };
    if let Some(status) = status {
        clean_required_choice(status, &PACKAGE_STATUSES, "status must be draft or active.")?;
    }
    repository::list_packages(
        pool,
        &caller.center_id,
        partner_id.as_deref(),
        status,
        limit,
        offset,
    )
    .await
}

pub async fn get_package(
    pool: &PgPool,
    caller: &Caller,
    package_id: &str,
) -> Result<PackageRow, ApiError> {
    require_manager(caller)?;
    let package_id = parse_id(package_id).map_err(|_| package_not_found())?;
    repository::get_package(pool, &caller.center_id, &package_id)
        .await?
        .ok_or_else(package_not_found)
}

pub async fn create_package(
    pool: &PgPool,
    caller: &Caller,
    input: PackageInput,
) -> Result<PackageRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_package_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let package_id =
        repository::insert_package_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.package_created",
        "franchise_white_label_package",
        &package_id,
        serde_json::json!({
            "status": "draft",
            "hasTagline": fields.tagline.is_some(),
            "hasLogoReference": fields.logo_reference.is_some(),
            "hasDomainReference": fields.domain_reference.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_package(pool, caller, &package_id).await
}

/// Replaces one package. An active package
/// must keep its domain reference, and a
/// package cannot move to another partner
/// while it is active.
pub async fn update_package(
    pool: &PgPool,
    caller: &Caller,
    package_id: &str,
    input: PackageInput,
) -> Result<PackageRow, ApiError> {
    require_manager(caller)?;
    let package_id = parse_id(package_id).map_err(|_| package_not_found())?;
    let fields = validate_package_fields(pool, caller, input, Some(&package_id)).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_package_tx(&mut tx, &caller.center_id, &package_id)
        .await?
        .ok_or_else(package_not_found)?;
    if locked.status == "active" && fields.domain_reference.is_none() {
        return Err(package_not_ready());
    }
    if locked.status == "active" && fields.partner_id != locked.partner_id {
        return Err(invalid_transition());
    }
    repository::update_package_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &package_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.package_updated",
        "franchise_white_label_package",
        &package_id,
        serde_json::json!({
            "status": locked.status,
            "partnerStatus": locked.partner_status,
            "hasTagline": fields.tagline.is_some(),
            "hasLogoReference": fields.logo_reference.is_some(),
            "hasDomainReference": fields.domain_reference.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_package(pool, caller, &package_id).await
}

/// Activates one draft package: it needs a
/// stated domain reference and a partner in
/// negotiating or active, and the partner may
/// hold only one active package. Activation
/// proves nothing about the domain.
pub async fn activate_package(
    pool: &PgPool,
    caller: &Caller,
    package_id: &str,
) -> Result<PackageRow, ApiError> {
    require_manager(caller)?;
    let package_id = parse_id(package_id).map_err(|_| package_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_package_tx(&mut tx, &caller.center_id, &package_id)
        .await?
        .ok_or_else(package_not_found)?;
    if locked.status == "active" {
        return Err(invalid_transition());
    }
    if !locked.has_domain_reference
        || (locked.partner_status != "negotiating" && locked.partner_status != "active")
    {
        return Err(package_not_ready());
    }
    if locked.partner_has_other_active {
        return Err(package_active_already_exists());
    }
    repository::set_package_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &package_id,
        "active",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.package_activated",
        "franchise_white_label_package",
        &package_id,
        serde_json::json!({
            "status": "active",
            "partnerStatus": locked.partner_status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_package(pool, caller, &package_id).await
}

/// Returns one active package to draft.
pub async fn deactivate_package(
    pool: &PgPool,
    caller: &Caller,
    package_id: &str,
) -> Result<PackageRow, ApiError> {
    require_manager(caller)?;
    let package_id = parse_id(package_id).map_err(|_| package_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_package_tx(&mut tx, &caller.center_id, &package_id)
        .await?
        .ok_or_else(package_not_found)?;
    if locked.status != "active" {
        return Err(invalid_transition());
    }
    repository::set_package_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &package_id,
        "draft",
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.package_deactivated",
        "franchise_white_label_package",
        &package_id,
        serde_json::json!({
            "status": "draft",
            "partnerStatus": locked.partner_status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_package(pool, caller, &package_id).await
}

/// Soft-deletes one draft package; checklist
/// items keep their partner and lose the
/// package link. An active package must
/// return to draft first.
pub async fn delete_package(
    pool: &PgPool,
    caller: &Caller,
    package_id: &str,
) -> Result<PackageRow, ApiError> {
    require_manager(caller)?;
    let package_id = parse_id(package_id).map_err(|_| package_not_found())?;
    let package = get_package(pool, caller, &package_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_package_tx(&mut tx, &caller.center_id, &package_id)
        .await?
        .ok_or_else(package_not_found)?;
    if locked.status == "active" {
        return Err(invalid_transition());
    }
    let items_unlinked =
        repository::delete_package_tx(&mut tx, &caller.center_id, &caller.user_id, &package_id)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.package_deleted",
        "franchise_white_label_package",
        &package_id,
        serde_json::json!({
            "status": locked.status,
            "partnerStatus": locked.partner_status,
            "checklistItemsUnlinked": items_unlinked,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(package)
}

// ---------------------------------------------------------------------
// Checklist items
// ---------------------------------------------------------------------

pub async fn list_checklist_items(
    pool: &PgPool,
    caller: &Caller,
    partner_id: Option<&str>,
    status: Option<&str>,
    kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ChecklistRow>, i64), ApiError> {
    require_manager(caller)?;
    let partner_id = match partner_id {
        None => None,
        Some(raw) => Some(parse_id(raw).map_err(|_| partner_not_found())?),
    };
    if let Some(status) = status {
        clean_required_choice(
            status,
            &CHECKLIST_STATUSES,
            "status must be pending, in_progress, done, blocked or waived.",
        )?;
    }
    if let Some(kind) = kind {
        clean_required_choice(
            kind,
            &CHECKLIST_KINDS,
            "kind must be facility, training, branding, technical, operations or other.",
        )?;
    }
    repository::list_checklist_items(
        pool,
        &caller.center_id,
        partner_id.as_deref(),
        status,
        kind,
        limit,
        offset,
    )
    .await
}

pub async fn get_checklist_item(
    pool: &PgPool,
    caller: &Caller,
    item_id: &str,
) -> Result<ChecklistRow, ApiError> {
    require_manager(caller)?;
    let item_id = parse_id(item_id).map_err(|_| checklist_not_found())?;
    repository::get_checklist_item(pool, &caller.center_id, &item_id)
        .await?
        .ok_or_else(checklist_not_found)
}

pub async fn create_checklist_item(
    pool: &PgPool,
    caller: &Caller,
    input: ChecklistInput,
) -> Result<ChecklistRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_checklist_fields(pool, caller, input).await?;
    let mut tx = pool.begin().await?;
    let item_id =
        repository::insert_checklist_item_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.checklist_item_created",
        "franchise_checklist_item",
        &item_id,
        serde_json::json!({
            "kind": fields.kind,
            "status": "pending",
            "isRequired": fields.is_required,
            "hasPackage": fields.package_id.is_some(),
            "hasDueDate": fields.due_date.is_some(),
            "sortOrder": fields.sort_order,
        }),
    )
    .await?;
    tx.commit().await?;
    get_checklist_item(pool, caller, &item_id).await
}

pub async fn update_checklist_item(
    pool: &PgPool,
    caller: &Caller,
    item_id: &str,
    input: ChecklistInput,
) -> Result<ChecklistRow, ApiError> {
    require_manager(caller)?;
    let item_id = parse_id(item_id).map_err(|_| checklist_not_found())?;
    repository::get_checklist_item(pool, &caller.center_id, &item_id)
        .await?
        .ok_or_else(checklist_not_found)?;
    let fields = validate_checklist_fields(pool, caller, input).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_checklist_item_tx(&mut tx, &caller.center_id, &item_id)
        .await?
        .ok_or_else(checklist_not_found)?;
    repository::update_checklist_item_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &item_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.checklist_item_updated",
        "franchise_checklist_item",
        &item_id,
        serde_json::json!({
            "kind": fields.kind,
            "status": locked.status,
            "isRequired": fields.is_required,
            "hasPackage": fields.package_id.is_some(),
            "hasDueDate": fields.due_date.is_some(),
            "sortOrder": fields.sort_order,
        }),
    )
    .await?;
    tx.commit().await?;
    get_checklist_item(pool, caller, &item_id).await
}

pub async fn transition_checklist_item(
    pool: &PgPool,
    caller: &Caller,
    item_id: &str,
    to_status: &str,
) -> Result<ChecklistRow, ApiError> {
    require_manager(caller)?;
    let item_id = parse_id(item_id).map_err(|_| checklist_not_found())?;
    let to_status = clean_required_choice(
        to_status,
        &CHECKLIST_STATUSES,
        "toStatus must be pending, in_progress, done, blocked or waived.",
    )?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_checklist_item_tx(&mut tx, &caller.center_id, &item_id)
        .await?
        .ok_or_else(checklist_not_found)?;
    if !checklist_can_transition(&locked.status, &to_status) {
        return Err(invalid_transition());
    }
    repository::set_checklist_status_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &item_id,
        &to_status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.checklist_item_transitioned",
        "franchise_checklist_item",
        &item_id,
        serde_json::json!({
            "kind": locked.kind,
            "fromStatus": locked.status,
            "toStatus": to_status,
            "isRequired": locked.is_required,
        }),
    )
    .await?;
    tx.commit().await?;
    get_checklist_item(pool, caller, &item_id).await
}

pub async fn delete_checklist_item(
    pool: &PgPool,
    caller: &Caller,
    item_id: &str,
) -> Result<ChecklistRow, ApiError> {
    require_manager(caller)?;
    let item_id = parse_id(item_id).map_err(|_| checklist_not_found())?;
    let item = get_checklist_item(pool, caller, &item_id).await?;
    let mut tx = pool.begin().await?;
    repository::delete_checklist_item_tx(&mut tx, &caller.center_id, &caller.user_id, &item_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "franchise.checklist_item_deleted",
        "franchise_checklist_item",
        &item_id,
        serde_json::json!({
            "kind": item.kind,
            "status": item.status,
            "isRequired": item.is_required,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(item)
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_manager(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_validation() {
        assert_eq!(clean_code(" Doi-Tac_HN1 ").unwrap(), "doi-tac_hn1");
        assert!(clean_code("-leading").is_err());
        assert!(clean_code("có dấu").is_err());
        assert!(clean_code("x").is_err());
        assert!(clean_code("has space").is_err());
    }

    #[test]
    fn color_validation() {
        assert_eq!(
            clean_color(" #0F766E ", "bad").unwrap(),
            "#0f766e".to_string()
        );
        assert!(clean_color("0f766e", "bad").is_err());
        assert!(clean_color("#0f76", "bad").is_err());
        assert!(clean_color("#0f766g", "bad").is_err());
        assert!(clean_color("red", "bad").is_err());
    }

    #[test]
    fn domain_reference_is_shape_only() {
        assert_eq!(
            clean_domain_reference(" Hoc.Doi-Tac.example.com ").unwrap(),
            "hoc.doi-tac.example.com".to_string()
        );
        assert!(clean_domain_reference("example").is_err());
        assert!(clean_domain_reference("https://example.com").is_err());
        assert!(clean_domain_reference("-bad.example.com").is_err());
        assert!(clean_domain_reference("bad-.example.com").is_err());
        assert!(clean_domain_reference("example.c").is_err());
        assert!(clean_domain_reference("example.123").is_err());
        assert!(clean_domain_reference("a..example.com").is_err());
    }

    #[test]
    fn due_date_must_be_real() {
        assert_eq!(clean_due_date("2028-02-29").unwrap(), "2028-02-29");
        assert!(clean_due_date("2027-02-29").is_err());
        assert!(clean_due_date("2027-13-01").is_err());
        assert!(clean_due_date("2027-04-31").is_err());
        assert!(clean_due_date("29/02/2028").is_err());
        assert!(clean_due_date("1999-01-01").is_err());
    }

    #[test]
    fn partner_lifecycle_matrix() {
        assert!(partner_can_transition("prospect", "negotiating"));
        assert!(partner_can_transition("negotiating", "active"));
        assert!(partner_can_transition("negotiating", "prospect"));
        assert!(partner_can_transition("active", "suspended"));
        assert!(partner_can_transition("suspended", "active"));
        assert!(partner_can_transition("active", "terminated"));
        assert!(!partner_can_transition("prospect", "active"));
        assert!(!partner_can_transition("prospect", "suspended"));
        assert!(!partner_can_transition("active", "negotiating"));
        assert!(!partner_can_transition("terminated", "prospect"));
        assert!(!partner_can_transition("active", "active"));
    }

    #[test]
    fn checklist_lifecycle_matrix() {
        assert!(checklist_can_transition("pending", "in_progress"));
        assert!(checklist_can_transition("in_progress", "done"));
        assert!(checklist_can_transition("blocked", "in_progress"));
        assert!(checklist_can_transition("done", "pending"));
        assert!(checklist_can_transition("waived", "pending"));
        assert!(!checklist_can_transition("done", "blocked"));
        assert!(!checklist_can_transition("blocked", "done"));
        assert!(!checklist_can_transition("pending", "pending"));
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
        let slug = format!("franchise-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Franchise Test', $1) RETURNING id::text",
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

    fn partner_input(code: &str) -> PartnerInput {
        PartnerInput {
            code: code.to_string(),
            organization_name: "Công ty Đối tác Hà Nội".to_string(),
            region_label: Some("Hà Nội".to_string()),
            description: None,
        }
    }

    fn package_input(partner_id: &str, code: &str, domain: Option<&str>) -> PackageInput {
        PackageInput {
            partner_id: partner_id.to_string(),
            code: code.to_string(),
            display_name: "Thương hiệu Đối tác".to_string(),
            tagline: None,
            primary_color: Some("#123ABC".to_string()),
            accent_color: None,
            logo_reference: Some("logo-doi-tac.svg".to_string()),
            domain_reference: domain.map(str::to_string),
        }
    }

    fn checklist_input(partner_id: &str, package_id: Option<&str>, title: &str) -> ChecklistInput {
        ChecklistInput {
            partner_id: partner_id.to_string(),
            package_id: package_id.map(str::to_string),
            kind: Some("training".to_string()),
            title: title.to_string(),
            description: None,
            is_required: Some(true),
            due_date: None,
            sort_order: Some(10),
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn partner_package_and_checklist_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // Coordinators neither read nor manage:
        // partner records are commercially
        // sensitive.
        let denied = create_partner(&pool, &coordinator, partner_input("doi-tac-1"))
            .await
            .expect_err("coordinator cannot manage partners");
        assert_eq!(denied.code, "PERMISSION_DENIED");
        let denied = summary(&pool, &coordinator)
            .await
            .expect_err("coordinator cannot read the registry");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let partner = create_partner(&pool, &manager, partner_input("doi-tac-1"))
            .await
            .expect("create partner");
        assert_eq!(partner.status, "prospect");
        let duplicate = create_partner(&pool, &manager, partner_input("doi-tac-1"))
            .await
            .expect_err("duplicate partner code rejected");
        assert_eq!(duplicate.code, "FRANCHISE_PARTNER_CODE_ALREADY_EXISTS");

        // A prospect cannot jump straight to
        // active.
        let jump = transition_partner(&pool, &manager, &partner.id, "active")
            .await
            .expect_err("prospect cannot activate directly");
        assert_eq!(jump.code, "FRANCHISE_INVALID_TRANSITION");

        // A package without a domain reference
        // cannot activate, and neither can one
        // whose partner is still a prospect.
        let bare = create_package(
            &pool,
            &manager,
            package_input(&partner.id, "goi-nhap", None),
        )
        .await
        .expect("create bare package");
        let not_ready = activate_package(&pool, &manager, &bare.id)
            .await
            .expect_err("bare package cannot activate");
        assert_eq!(not_ready.code, "FRANCHISE_PACKAGE_NOT_READY");
        delete_package(&pool, &manager, &bare.id)
            .await
            .expect("delete draft package");

        let package = create_package(
            &pool,
            &manager,
            package_input(&partner.id, "goi-chinh", Some("Hoc.DoiTac.example.com")),
        )
        .await
        .expect("create package");
        assert_eq!(
            package.domain_reference.as_deref(),
            Some("hoc.doitac.example.com")
        );
        assert_eq!(package.primary_color, "#123abc");
        let still_prospect = activate_package(&pool, &manager, &package.id)
            .await
            .expect_err("prospect partner package cannot activate");
        assert_eq!(still_prospect.code, "FRANCHISE_PACKAGE_NOT_READY");

        let item = create_checklist_item(
            &pool,
            &manager,
            checklist_input(&partner.id, Some(&package.id), "Đào tạo vận hành"),
        )
        .await
        .expect("create checklist item");
        assert_eq!(item.status, "pending");

        transition_partner(&pool, &manager, &partner.id, "negotiating")
            .await
            .expect("start negotiating");
        let active_package = activate_package(&pool, &manager, &package.id)
            .await
            .expect("activate package while negotiating");
        assert_eq!(active_package.status, "active");
        assert!(active_package.activated_at.is_some());

        // A second package cannot take the active
        // slot, nor reuse the domain reference.
        let second = create_package(
            &pool,
            &manager,
            package_input(&partner.id, "goi-phu", Some("phu.example.com")),
        )
        .await
        .expect("create second package");
        let slot = activate_package(&pool, &manager, &second.id)
            .await
            .expect_err("one active package per partner");
        assert_eq!(slot.code, "FRANCHISE_PACKAGE_ACTIVE_ALREADY_EXISTS");
        let domain = create_package(
            &pool,
            &manager,
            package_input(&partner.id, "goi-trung", Some("hoc.doitac.example.com")),
        )
        .await
        .expect_err("duplicate domain reference rejected");
        assert_eq!(domain.code, "FRANCHISE_PACKAGE_DOMAIN_ALREADY_EXISTS");
        delete_package(&pool, &manager, &second.id)
            .await
            .expect("delete second draft package");

        // The required checklist item still gates
        // partner activation.
        let gated = transition_partner(&pool, &manager, &partner.id, "active")
            .await
            .expect_err("required checklist item gates activation");
        assert_eq!(gated.code, "FRANCHISE_PARTNER_NOT_READY");
        transition_checklist_item(&pool, &manager, &item.id, "in_progress")
            .await
            .expect("start checklist item");
        let done = transition_checklist_item(&pool, &manager, &item.id, "done")
            .await
            .expect("finish checklist item");
        assert!(done.completed_at.is_some());

        let active = transition_partner(&pool, &manager, &partner.id, "active")
            .await
            .expect("activate partner");
        assert_eq!(active.status, "active");
        assert_eq!(active.packages_active, 1);
        assert_eq!(active.checklist_required_done, 1);

        // Suspension keeps the active package
        // reserved, so resuming passes the same
        // gate without re-activating anything.
        let suspended = transition_partner(&pool, &manager, &partner.id, "suspended")
            .await
            .expect("suspend partner");
        assert_eq!(suspended.packages_active, 1);
        let resumed = transition_partner(&pool, &manager, &partner.id, "active")
            .await
            .expect("resume partner");
        assert_eq!(resumed.status, "active");
        transition_partner(&pool, &manager, &partner.id, "suspended")
            .await
            .expect("suspend partner again");

        // Termination is final and freezes the
        // record; then it can be deleted with its
        // packages and checklist.
        transition_partner(&pool, &manager, &partner.id, "terminated")
            .await
            .expect("terminate partner");
        let frozen = update_partner(&pool, &manager, &partner.id, partner_input("doi-tac-1"))
            .await
            .expect_err("terminated partner is frozen");
        assert_eq!(frozen.code, "FRANCHISE_INVALID_TRANSITION");

        let summary = summary(&pool, &manager).await.expect("summary");
        assert_eq!(summary.partners_total, 1);
        assert_eq!(summary.partners_terminated, 1);
        assert_eq!(summary.packages_total, 1);
        assert_eq!(summary.packages_draft, 1);
        assert_eq!(summary.checklist_done, 1);
        assert_eq!(summary.checklist_required_open, 0);

        delete_partner(&pool, &manager, &partner.id)
            .await
            .expect("delete terminated partner");
        let gone = get_partner(&pool, &manager, &partner.id)
            .await
            .expect_err("deleted partner hidden");
        assert_eq!(gone.code, "FRANCHISE_PARTNER_NOT_FOUND");
        let (_, total) = list_packages(&pool, &manager, None, None, 20, 0)
            .await
            .expect("packages after partner delete");
        assert_eq!(total, 0);
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let partner = create_partner(&pool, &manager, partner_input("doi-tac-1"))
            .await
            .expect("create partner");
        let package = create_package(
            &pool,
            &manager,
            package_input(&partner.id, "goi-chinh", Some("hoc.example.com")),
        )
        .await
        .expect("create package");
        let item = create_checklist_item(
            &pool,
            &manager,
            checklist_input(&partner.id, Some(&package.id), "Chuẩn bị mặt bằng"),
        )
        .await
        .expect("create checklist item");

        let hidden = get_partner(&pool, &other_manager, &partner.id)
            .await
            .expect_err("other center cannot see the partner");
        assert_eq!(hidden.code, "FRANCHISE_PARTNER_NOT_FOUND");
        let hidden = get_package(&pool, &other_manager, &package.id)
            .await
            .expect_err("other center cannot see the package");
        assert_eq!(hidden.code, "FRANCHISE_PACKAGE_NOT_FOUND");
        let hidden = delete_checklist_item(&pool, &other_manager, &item.id)
            .await
            .expect_err("other center cannot delete the item");
        assert_eq!(hidden.code, "FRANCHISE_CHECKLIST_ITEM_NOT_FOUND");

        // The same codes and domain reference are
        // free in the other center: the domain is
        // an unverified per-center reference, not
        // a platform hostname claim.
        let other_partner = create_partner(&pool, &other_manager, partner_input("doi-tac-1"))
            .await
            .expect("same partner code in other center");
        create_package(
            &pool,
            &other_manager,
            package_input(&other_partner.id, "goi-chinh", Some("hoc.example.com")),
        )
        .await
        .expect("same package code and domain in other center");

        // A checklist item cannot point at a
        // package of another partner.
        let second_partner = create_partner(&pool, &manager, partner_input("doi-tac-2"))
            .await
            .expect("create second partner");
        let mismatched = create_checklist_item(
            &pool,
            &manager,
            checklist_input(&second_partner.id, Some(&package.id), "Mốc lệch đối tác"),
        )
        .await
        .expect_err("package of another partner rejected");
        assert_eq!(mismatched.code, "VALIDATION_FAILED");
    }
}
