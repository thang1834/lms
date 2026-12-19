//! HTTP handlers for the business rule configuration
//! registry (phase 1, feature 53): a center records its
//! own named operational rules -- attendance, billing,
//! enrollment, grading, notification or general -- each
//! with a `snake_case` `ruleKey` unique among the center's
//! live rows, a fixed `valueType` (`boolean`, `integer`,
//! `decimal`, `string`, `json`), a value validated
//! against that type and stored in canonical text form, a
//! Vietnamese `description` and an `isActive` switch.
//! The effective lookup returns the active rule for one
//! key, which is the read other modules will use once
//! they are wired to the registry.
//!
//! Boundary: this is the registry only. No other module
//! reads these rules yet, so creating or changing a rule
//! changes no behaviour elsewhere; wiring each module to
//! its rules is a later slice per module. A rule value is
//! configuration, never a secret: credential-bearing
//! URLs and secret-looking text are refused, so tokens
//! and passwords stay in the secret store.
//!
//! Assumptions pending the owner's word: the six
//! categories, the five value types, the role grants
//! below, `ruleKey`/`category`/`valueType` being
//! immutable after creation (only value, description and
//! `isActive` change), and a required description.
//!
//! RBAC: `business-rules:read` (list, summary, effective
//! lookup) and `business-rules:manage` (create, update)
//! go to `SUPER_ADMIN` and `ACADEMIC_MANAGER` only.
//! Every handler additionally requires a matrix role
//! plus a center scope, so a custom role holding the
//! permission alone and a platform-level account reach
//! nothing; every query is locked to the caller's
//! `center_id`. A missing, other-center or inactive
//! (effective lookup) rule answers
//! `BUSINESS_RULE_NOT_FOUND`; a second live rule with
//! the same key answers
//! `409 BUSINESS_RULE_KEY_ALREADY_EXISTS`. Audit rows
//! carry the rule key, category, value type and active
//! state only -- never the value or the description.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Rule categories, in display order.
const CATEGORIES: [&str; 6] = [
    "attendance",
    "billing",
    "enrollment",
    "grading",
    "notification",
    "general",
];
/// Value types a rule value is validated against.
const VALUE_TYPES: [&str; 5] = ["boolean", "integer", "decimal", "string", "json"];
/// Roles that may read and manage the registry.
const MANAGER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Longest accepted string value, in characters.
const MAX_STRING_VALUE_CHARS: usize = 1000;
/// Longest accepted json value, in characters.
const MAX_JSON_VALUE_CHARS: usize = 4000;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Create one business rule.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateBusinessRuleRequest {
    /// Snake-case key, 3-64 characters, starting with a
    /// letter; unique among the center's live rules and
    /// immutable afterwards.
    pub rule_key: String,
    /// One of `attendance`, `billing`, `enrollment`,
    /// `grading`, `notification`, `general`.
    pub category: String,
    /// One of `boolean`, `integer`, `decimal`, `string`,
    /// `json`; immutable afterwards.
    pub value_type: String,
    /// The value as text, validated against `valueType`:
    /// `true`/`false`, an integer, a decimal, a string of
    /// at most 1000 characters, or parseable JSON of at
    /// most 4000 characters. Never a secret or a
    /// credential-bearing URL.
    pub value: String,
    /// Vietnamese explanation of what the rule controls,
    /// 1-500 characters.
    pub description: String,
    /// Whether the rule starts active; defaults to true.
    pub is_active: Option<bool>,
}

/// Update one business rule; at least one field is
/// required. `ruleKey`, `category` and `valueType` are
/// immutable, so a different key or type is a new rule.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateBusinessRuleRequest {
    /// New value as text, validated against the rule's
    /// existing `valueType`.
    pub value: Option<String>,
    /// New Vietnamese description, 1-500 characters.
    pub description: Option<String>,
    /// New active state; an inactive rule stays in the
    /// registry but the effective lookup skips it.
    pub is_active: Option<bool>,
}

/// One business rule of the center's registry.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BusinessRule {
    pub id: String,
    pub rule_key: String,
    pub category: String,
    pub value_type: String,
    /// Canonical text form of the value (json values are
    /// stored compact); parse it per `valueType`.
    pub value: String,
    pub description: String,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListBusinessRulesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub category: Option<String>,
    pub is_active: Option<bool>,
}

/// Active/inactive counts of one category.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BusinessRuleCategoryCount {
    pub category: String,
    pub total: i64,
    pub active: i64,
    pub inactive: i64,
}

/// Registry counts of the caller's center.
#[derive(Serialize, ToSchema, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct BusinessRuleSummary {
    pub total: i64,
    pub active: i64,
    pub inactive: i64,
    /// Zero-filled counts for all six categories, in
    /// category order.
    pub by_category: Vec<BusinessRuleCategoryCount>,
    pub generated_at: String,
}

// ---------------------------------------------------------------------
// Validation (pure, unit-tested without a database)
// ---------------------------------------------------------------------

fn validate_choice(
    message: &'static str,
    raw: Option<String>,
    allowed: &[&str],
    default: &str,
) -> Result<String, ApiError> {
    let Some(value) = raw else {
        return Ok(default.to_string());
    };
    let value = value.trim();
    if allowed.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

fn validate_required_text(
    message: &'static str,
    raw: &str,
    max_chars: usize,
) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(message));
    }
    Ok(value.to_string())
}

/// Snake-case rule key: a letter, then letters, digits
/// and underscores, 3-64 characters, no trailing or
/// doubled underscore so keys stay readable in lookups.
fn validate_rule_key(raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let valid = (3..=64).contains(&value.len())
        && value
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
        && value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !value.ends_with('_')
        && !value.contains("__");
    if valid {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(
            "ruleKey must be snake_case: 3-64 characters, starting with a letter, \
             lowercase letters, digits and single underscores only.",
        ))
    }
}

/// Whether the text looks like it carries a secret: a
/// URL with embedded credentials (`scheme://user:pass@`)
/// or a secret assignment / bearer token / private key
/// marker. Rule values are configuration other staff can
/// read, so secrets belong in the secret store instead.
fn contains_secret_like(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let credential_url = lower.split("://").skip(1).any(|rest| {
        rest.split(['/', '?', '#', ' ', '"', '\''])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    });
    credential_url
        || [
            "password=",
            "password:",
            "passwd=",
            "secret=",
            "secret:",
            "token=",
            "api_key",
            "apikey",
            "bearer ",
            "-----begin",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
}

/// Validates one value against its type and returns the
/// canonical text form that is stored: booleans
/// lowercased, integers without leading zeros or a plus
/// sign, decimals as written (trimmed), strings trimmed,
/// json re-serialised compact.
fn validate_value(value_type: &str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    let invalid = |message: &'static str| ApiError::validation(message);
    match value_type {
        "boolean" => match value.to_ascii_lowercase().as_str() {
            "true" => Ok("true".to_string()),
            "false" => Ok("false".to_string()),
            _ => Err(invalid("value must be true or false for a boolean rule.")),
        },
        "integer" => value
            .parse::<i64>()
            .map(|parsed| parsed.to_string())
            .map_err(|_| invalid("value must be an integer for an integer rule.")),
        "decimal" => {
            if is_decimal(value) {
                Ok(value.to_string())
            } else {
                Err(invalid(
                    "value must be a decimal number (for example 1.5) for a decimal rule.",
                ))
            }
        }
        "string" => {
            if value.is_empty() || value.chars().count() > MAX_STRING_VALUE_CHARS {
                return Err(invalid(
                    "value must be 1-1000 characters for a string rule.",
                ));
            }
            if contains_secret_like(value) {
                return Err(invalid(
                    "value must not contain a secret or a credential-bearing URL; \
                     secrets belong in the secret store, not a business rule.",
                ));
            }
            Ok(value.to_string())
        }
        "json" => {
            if value.is_empty() || value.chars().count() > MAX_JSON_VALUE_CHARS {
                return Err(invalid(
                    "value must be JSON of at most 4000 characters for a json rule.",
                ));
            }
            if contains_secret_like(value) {
                return Err(invalid(
                    "value must not contain a secret or a credential-bearing URL; \
                     secrets belong in the secret store, not a business rule.",
                ));
            }
            serde_json::from_str::<serde_json::Value>(value)
                .map(|parsed| parsed.to_string())
                .map_err(|_| invalid("value must be parseable JSON for a json rule."))
        }
        _ => Err(invalid(
            "valueType must be one of boolean, integer, decimal, string, json.",
        )),
    }
}

/// Plain decimal shape (`-12`, `0.5`, `12.25`): an
/// optional minus, digits, and at most one fractional
/// part. No exponent, no thousands separators, so the
/// stored text means the same in every locale.
fn is_decimal(value: &str) -> bool {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let (whole, fraction) = match digits.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (digits, None),
    };
    !whole.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && fraction.is_none_or(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

struct ValidatedCreate {
    rule_key: String,
    category: String,
    value_type: String,
    value: String,
    description: String,
    is_active: bool,
}

fn validate_create(request: CreateBusinessRuleRequest) -> Result<ValidatedCreate, ApiError> {
    let value_type = validate_choice(
        "valueType must be one of boolean, integer, decimal, string, json.",
        Some(request.value_type),
        &VALUE_TYPES,
        "string",
    )?;
    Ok(ValidatedCreate {
        rule_key: validate_rule_key(&request.rule_key)?,
        category: validate_choice(
            "category must be one of attendance, billing, enrollment, grading, \
             notification, general.",
            Some(request.category),
            &CATEGORIES,
            "general",
        )?,
        value: validate_value(&value_type, &request.value)?,
        value_type,
        description: validate_required_text(
            "description must be 1-500 characters.",
            &request.description,
            500,
        )?,
        is_active: request.is_active.unwrap_or(true),
    })
}

struct ValidatedUpdate {
    value: Option<String>,
    description: Option<String>,
    is_active: Option<bool>,
}

/// Validates an update against the rule's existing value
/// type; an empty update is a validation error so a
/// no-op never writes an audit row.
fn validate_update(
    value_type: &str,
    request: &UpdateBusinessRuleRequest,
) -> Result<ValidatedUpdate, ApiError> {
    if request.value.is_none() && request.description.is_none() && request.is_active.is_none() {
        return Err(ApiError::validation(
            "Provide at least one of value, description, isActive.",
        ));
    }
    Ok(ValidatedUpdate {
        value: request
            .value
            .as_deref()
            .map(|value| validate_value(value_type, value))
            .transpose()?,
        description: request
            .description
            .as_deref()
            .map(|value| {
                validate_required_text("description must be 1-500 characters.", value, 500)
            })
            .transpose()?,
        is_active: request.is_active,
    })
}

/// Builds the summary from raw aggregates, zero-filling
/// every category so the registry board renders the same
/// shape whether or not a category has rules yet.
fn summarize(by_category: &[(String, i64, i64)], generated_at: String) -> BusinessRuleSummary {
    let categories: Vec<BusinessRuleCategoryCount> = CATEGORIES
        .iter()
        .map(|category| {
            let (total, active) = by_category
                .iter()
                .find(|(name, _, _)| name == category)
                .map_or((0, 0), |(_, total, active)| (*total, *active));
            BusinessRuleCategoryCount {
                category: (*category).to_string(),
                total,
                active,
                inactive: total - active,
            }
        })
        .collect();
    BusinessRuleSummary {
        total: categories.iter().map(|row| row.total).sum(),
        active: categories.iter().map(|row| row.active).sum(),
        inactive: categories.iter().map(|row| row.inactive).sum(),
        by_category: categories,
        generated_at,
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

fn rule_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "BUSINESS_RULE_NOT_FOUND",
        "Business rule not found.",
    )
}

fn key_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "BUSINESS_RULE_KEY_ALREADY_EXISTS",
        "Another live business rule of this center already uses this rule key.",
    )
}

/// Maps the partial-unique-index race on the rule key to
/// the same 409 the pre-check returns.
fn map_write_error(error: sqlx::Error) -> ApiError {
    match error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => key_already_exists(),
        other => ApiError::from(other),
    }
}

struct Caller {
    authorized: Authorized,
    center_id: String,
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing, and
/// a platform-level account has no center to scope to.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
) -> Result<Caller, ApiError> {
    let authorized = rbac::require_permission(state, headers, permission).await?;
    let center_id = authorized
        .center_id()
        .map(str::to_string)
        .ok_or_else(permission_denied)?;
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(authorized.user_id())
    .fetch_all(&state.pool)
    .await?;
    if !roles
        .iter()
        .any(|role| MANAGER_ROLES.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
    })
}

/// Audit row inside the caller's transaction, so a rule
/// change and its audit entry commit or roll back
/// together. Metadata carries the rule key, category,
/// value type and active state only -- never the value
/// or the description.
struct AuditEntry<'a> {
    action: &'a str,
    rule_key: &'a str,
    category: &'a str,
    value_type: &'a str,
    is_active: bool,
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    rule_id: &str,
    entry: AuditEntry<'_>,
) -> Result<(), ApiError> {
    let metadata = serde_json::json!({
        "ruleKey": entry.rule_key,
        "category": entry.category,
        "valueType": entry.value_type,
        "isActive": entry.is_active,
    })
    .to_string();
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'business_rule', $4, $5::jsonb)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(entry.action)
    .bind(rule_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

const RULE_SELECT: &str = "SELECT id::text AS id, rule_key, category, \
    value_type, value_text AS value, description, is_active, \
    created_at::text AS created_at, updated_at::text AS updated_at \
    FROM business_rules";

/// Maps one database row; manual because sqlx is built
/// without the derive feature.
fn rule_from_row(row: &sqlx::postgres::PgRow) -> Result<BusinessRule, ApiError> {
    use sqlx::Row;
    Ok(BusinessRule {
        id: row.try_get("id")?,
        rule_key: row.try_get("rule_key")?,
        category: row.try_get("category")?,
        value_type: row.try_get("value_type")?,
        value: row.try_get("value")?,
        description: row.try_get("description")?,
        is_active: row.try_get("is_active")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One live rule of the caller's center by id; a missing
/// or other-center rule answers the same not-found.
async fn fetch_rule(
    pool: &sqlx::PgPool,
    center_id: &str,
    rule_id: &str,
) -> Result<BusinessRule, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{RULE_SELECT} WHERE id = $1::uuid \
           AND center_id = $2::uuid AND deleted_at IS NULL"
    )))
    .bind(rule_id)
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => rule_from_row(&row),
        None => Err(rule_not_found()),
    }
}

fn validate_uuid(message: &'static str, raw: &str) -> Result<String, ApiError> {
    let value = raw.trim();
    if uuid::Uuid::parse_str(value).is_ok() {
        Ok(value.to_string())
    } else {
        Err(ApiError::validation(message))
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/admin/business-rules` — creates one
/// business rule in the caller's center registry.
#[utoipa::path(
    post,
    path = "/api/v1/admin/business-rules",
    tag = "business-rules",
    description = "Create one business rule (phase 1, feature 53): ruleKey snake_case 3-64 characters and unique among the center's live rules (a second live rule with the same key answers 409 BUSINESS_RULE_KEY_ALREADY_EXISTS), category one of attendance/billing/enrollment/grading/notification/general, valueType one of boolean/integer/decimal/string/json, value as text validated against valueType (true/false, an integer, a plain decimal, a string up to 1000 characters, or parseable JSON up to 4000 characters; secrets and credential-bearing URLs are refused), description 1-500 characters (Vietnamese explanation), isActive defaulting to true. ruleKey/category/valueType are immutable afterwards. Registry only: no other module reads the rule to change its behaviour yet. Requires permission business-rules:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = CreateBusinessRuleRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created business rule", body = Envelope<BusinessRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_business_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateBusinessRuleRequest>,
) -> Result<(StatusCode, Json<Envelope<BusinessRule>>), ApiError> {
    let caller = authorize(&state, &headers, "business-rules:manage").await?;
    let create = validate_create(request)?;

    let mut tx = state.pool.begin().await?;
    let duplicate = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM business_rules \
         WHERE center_id = $1::uuid AND rule_key = $2 \
           AND deleted_at IS NULL)",
    )
    .bind(&caller.center_id)
    .bind(&create.rule_key)
    .fetch_one(&mut *tx)
    .await?;
    if duplicate {
        return Err(key_already_exists());
    }
    let rule_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO business_rules \
             (center_id, rule_key, category, value_type, \
              value_text, description, is_active, \
              created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, \
              $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(&create.rule_key)
    .bind(&create.category)
    .bind(&create.value_type)
    .bind(&create.value)
    .bind(&create.description)
    .bind(create.is_active)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut *tx)
    .await
    .map_err(map_write_error)?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &rule_id,
        AuditEntry {
            action: "business_rules.rule_created",
            rule_key: &create.rule_key,
            category: &create.category,
            value_type: &create.value_type,
            is_active: create.is_active,
        },
    )
    .await?;
    tx.commit().await?;

    let created = fetch_rule(&state.pool, &caller.center_id, &rule_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `GET /api/v1/admin/business-rules` — the center's
/// registry, category then key order.
#[utoipa::path(
    get,
    path = "/api/v1/admin/business-rules",
    tag = "business-rules",
    description = "List the center's business rules (phase 1, feature 53), ordered by category then ruleKey, paginated (page/perPage, default 20, max 100), optionally filtered by category (attendance/billing/enrollment/grading/notification/general) and isActive. Inactive rules stay listed; only the effective lookup skips them. Requires permission business-rules:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ListBusinessRulesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of business rules with meta", body = Envelope<Vec<BusinessRule>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_business_rules(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListBusinessRulesQuery>,
) -> Result<Json<Envelope<Vec<BusinessRule>>>, ApiError> {
    let caller = authorize(&state, &headers, "business-rules:read").await?;
    let category = query
        .category
        .map(|value| {
            validate_choice(
                "category must be one of attendance, billing, enrollment, grading, \
                 notification, general.",
                Some(value),
                &CATEGORIES,
                "general",
            )
        })
        .transpose()?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);

    let filters = "center_id = $1::uuid AND deleted_at IS NULL \
        AND ($2::text IS NULL OR category = $2) \
        AND ($3::boolean IS NULL OR is_active = $3)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM business_rules WHERE {filters}"
    )))
    .bind(&caller.center_id)
    .bind(category.as_deref())
    .bind(query.is_active)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{RULE_SELECT} WHERE {filters} \
         ORDER BY category, rule_key LIMIT $4 OFFSET $5"
    )))
    .bind(&caller.center_id)
    .bind(category.as_deref())
    .bind(query.is_active)
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.iter()
            .map(rule_from_row)
            .collect::<Result<Vec<_>, _>>()?,
        page_meta(page, per_page, total),
    ))
}

/// `GET /api/v1/admin/business-rules/summary` — registry
/// counts by category and active state.
#[utoipa::path(
    get,
    path = "/api/v1/admin/business-rules/summary",
    tag = "business-rules",
    description = "Business rule registry counts (phase 1, feature 53): total, active and inactive rules of the caller's center, plus zero-filled counts for all six categories (attendance/billing/enrollment/grading/notification/general), each with its active and inactive part. Requires permission business-rules:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The registry summary", body = Envelope<BusinessRuleSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn business_rule_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<BusinessRuleSummary>>, ApiError> {
    let caller = authorize(&state, &headers, "business-rules:read").await?;

    let by_category = sqlx::query_as::<_, (String, i64, i64)>(
        "SELECT category, count(*), \
           count(*) FILTER (WHERE is_active) \
         FROM business_rules \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
         GROUP BY category",
    )
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?;
    let generated_at = sqlx::query_scalar::<_, String>("SELECT now()::text")
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(summarize(&by_category, generated_at)))
}

/// `GET /api/v1/admin/business-rules/effective/{ruleKey}`
/// — the active rule for one key in the caller's center.
#[utoipa::path(
    get,
    path = "/api/v1/admin/business-rules/effective/{ruleKey}",
    tag = "business-rules",
    description = "The effective (active) business rule for one ruleKey in the caller's center (phase 1, feature 53) -- the lookup other modules will use once they are wired to the registry. A key with no rule, or whose rule is inactive, answers BUSINESS_RULE_NOT_FOUND, as does a malformed key. Requires permission business-rules:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("ruleKey" = String, Path, description = "Snake_case rule key")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The active business rule for the key", body = Envelope<BusinessRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_effective_business_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rule_key): Path<String>,
) -> Result<Json<Envelope<BusinessRule>>, ApiError> {
    let caller = authorize(&state, &headers, "business-rules:read").await?;
    let rule_key = validate_rule_key(&rule_key).map_err(|_| rule_not_found())?;

    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "{RULE_SELECT} WHERE center_id = $1::uuid \
           AND rule_key = $2 AND is_active \
           AND deleted_at IS NULL"
    )))
    .bind(&caller.center_id)
    .bind(&rule_key)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => Ok(Envelope::ok(rule_from_row(&row)?)),
        None => Err(rule_not_found()),
    }
}

/// `PUT /api/v1/admin/business-rules/{id}` — updates the
/// value, description and/or active state of one rule.
#[utoipa::path(
    put,
    path = "/api/v1/admin/business-rules/{id}",
    tag = "business-rules",
    description = "Update one business rule (phase 1, feature 53): any of value (validated against the rule's existing valueType), description (1-500 characters) and isActive; at least one field is required. ruleKey, category and valueType are immutable -- a different key or type is a new rule. Turning a rule inactive keeps it in the registry but the effective lookup skips it. A missing or other-center rule answers BUSINESS_RULE_NOT_FOUND. Requires permission business-rules:manage (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Business rule id")),
    request_body = UpdateBusinessRuleRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "The business rule after the update", body = Envelope<BusinessRule>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_business_rule(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(rule_id): Path<String>,
    Json(request): Json<UpdateBusinessRuleRequest>,
) -> Result<Json<Envelope<BusinessRule>>, ApiError> {
    let caller = authorize(&state, &headers, "business-rules:manage").await?;
    let rule_id =
        validate_uuid("id must be a business rule id.", &rule_id).map_err(|_| rule_not_found())?;

    let mut tx = state.pool.begin().await?;
    // Lock the row first: the value validation needs the
    // rule's existing value type, and the audit entry
    // needs its key/category/active state after the
    // update, all under the same lock.
    let current = sqlx::query_as::<_, (String, String, String, bool)>(
        "SELECT rule_key, category, value_type, is_active \
         FROM business_rules \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&rule_id)
    .bind(&caller.center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (rule_key, category, value_type, current_active) = current.ok_or_else(rule_not_found)?;
    let update = validate_update(&value_type, &request)?;
    let is_active = update.is_active.unwrap_or(current_active);
    sqlx::query(
        "UPDATE business_rules \
         SET value_text = COALESCE($3, value_text), \
             description = COALESCE($4, description), \
             is_active = $5, \
             updated_at = now(), updated_by = $6::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&rule_id)
    .bind(&caller.center_id)
    .bind(update.value.as_deref())
    .bind(update.description.as_deref())
    .bind(is_active)
    .bind(caller.authorized.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &caller.center_id,
        caller.authorized.user_id(),
        &rule_id,
        AuditEntry {
            action: "business_rules.rule_updated",
            rule_key: &rule_key,
            category: &category,
            value_type: &value_type,
            is_active,
        },
    )
    .await?;
    tx.commit().await?;

    let updated = fetch_rule(&state.pool, &caller.center_id, &rule_id).await?;
    Ok(Envelope::ok(updated))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_request() -> CreateBusinessRuleRequest {
        CreateBusinessRuleRequest {
            rule_key: "attendance_late_grace_minutes".to_string(),
            category: "attendance".to_string(),
            value_type: "integer".to_string(),
            value: "10".to_string(),
            description: "Số phút ân hạn trước khi tính đi muộn".to_string(),
            is_active: None,
        }
    }

    #[test]
    fn create_validation_trims_and_defaults_active() {
        let mut request = create_request();
        request.value = "  010  ".to_string();
        request.description = "  Ân hạn đi muộn  ".to_string();
        let validated = validate_create(request).expect("valid create");
        assert_eq!(validated.rule_key, "attendance_late_grace_minutes");
        // Integers are stored canonical: no leading zeros.
        assert_eq!(validated.value, "10");
        assert_eq!(validated.description, "Ân hạn đi muộn");
        assert!(validated.is_active);
    }

    #[test]
    fn create_validation_accepts_every_category_and_type() {
        for category in CATEGORIES {
            let mut request = create_request();
            request.category = category.to_string();
            assert!(validate_create(request).is_ok(), "{category}");
        }
        for (value_type, value) in [
            ("boolean", "true"),
            ("integer", "-3"),
            ("decimal", "1.5"),
            ("string", "Asia/Ho_Chi_Minh"),
            ("json", "{\"days\":[1,2,3]}"),
        ] {
            let mut request = create_request();
            request.value_type = value_type.to_string();
            request.value = value.to_string();
            assert!(validate_create(request).is_ok(), "{value_type}");
        }
    }

    #[test]
    fn rule_key_must_be_snake_case() {
        assert!(validate_rule_key("late_grace_minutes").is_ok());
        assert!(validate_rule_key("rule_2").is_ok());
        for bad in [
            "ab",
            "LateGrace",
            "late-grace",
            "1late",
            "_late",
            "late_",
            "late__grace",
            "late grace",
            "",
        ] {
            assert!(validate_rule_key(bad).is_err(), "{bad}");
        }
        assert!(validate_rule_key(&"a".repeat(65)).is_err());
    }

    #[test]
    fn value_validation_matches_the_declared_type() {
        // Boolean canonicalises case, rejects anything else.
        assert_eq!(validate_value("boolean", " TRUE ").expect("bool"), "true");
        assert!(validate_value("boolean", "yes").is_err());
        assert!(validate_value("boolean", "1").is_err());
        // Integer parses and canonicalises, rejects decimals.
        assert_eq!(validate_value("integer", "+7").expect("int"), "7");
        assert!(validate_value("integer", "1.5").is_err());
        assert!(validate_value("integer", "ten").is_err());
        // Decimal is a plain locale-free shape.
        assert_eq!(validate_value("decimal", "-0.25").expect("dec"), "-0.25");
        assert_eq!(validate_value("decimal", "12").expect("dec"), "12");
        for bad in ["1,5", "1e3", ".5", "1.", "--1", "1.2.3", ""] {
            assert!(validate_value("decimal", bad).is_err(), "{bad}");
        }
        // String is bounded and non-empty.
        assert!(validate_value("string", "  ").is_err());
        assert!(validate_value("string", &"a".repeat(1001)).is_err());
        // Json must parse and is stored compact.
        assert_eq!(
            validate_value("json", "{ \"a\" : 1 }").expect("json"),
            "{\"a\":1}"
        );
        assert!(validate_value("json", "{not json}").is_err());
        assert!(validate_value("json", &"1".repeat(4001)).is_err());
    }

    #[test]
    fn secret_like_values_are_refused() {
        for bad in [
            "https://user:pass@example.com/hook",
            "postgres://lms:secret@db.internal/lms",
            "token=abc123",
            "api_key: xyz",
            "Bearer abc123",
            "-----BEGIN PRIVATE KEY-----",
        ] {
            assert!(validate_value("string", bad).is_err(), "{bad}");
        }
        assert!(validate_value("json", "{\"webhook\":\"https://u:p@h.example/x\"}").is_err());
        // A plain URL without credentials is fine.
        assert!(validate_value("string", "https://example.com/help").is_ok());
    }

    #[test]
    fn create_validation_rejects_bad_input() {
        let mut bad_category = create_request();
        bad_category.category = "finance".to_string();
        assert!(validate_create(bad_category).is_err());

        let mut bad_type = create_request();
        bad_type.value_type = "float".to_string();
        assert!(validate_create(bad_type).is_err());

        let mut blank_description = create_request();
        blank_description.description = "   ".to_string();
        assert!(validate_create(blank_description).is_err());

        let mut long_description = create_request();
        long_description.description = "a".repeat(501);
        assert!(validate_create(long_description).is_err());
    }

    #[test]
    fn update_validation_needs_a_field_and_matches_type() {
        let empty = UpdateBusinessRuleRequest {
            value: None,
            description: None,
            is_active: None,
        };
        assert!(validate_update("integer", &empty).is_err());

        let toggle = UpdateBusinessRuleRequest {
            value: None,
            description: None,
            is_active: Some(false),
        };
        let validated = validate_update("integer", &toggle).expect("toggle only");
        assert_eq!(validated.is_active, Some(false));
        assert!(validated.value.is_none());

        // The new value must fit the rule's existing type.
        let wrong_type = UpdateBusinessRuleRequest {
            value: Some("not-a-number".to_string()),
            description: None,
            is_active: None,
        };
        assert!(validate_update("integer", &wrong_type).is_err());
    }

    #[test]
    fn summary_zero_fills_categories() {
        let summary = summarize(
            &[
                ("attendance".to_string(), 3, 2),
                ("billing".to_string(), 1, 1),
            ],
            "2026-12-19T00:00:00Z".to_string(),
        );
        assert_eq!(summary.total, 4);
        assert_eq!(summary.active, 3);
        assert_eq!(summary.inactive, 1);
        assert_eq!(summary.by_category.len(), 6);
        assert_eq!(summary.by_category[0].category, "attendance");
        assert_eq!(summary.by_category[0].inactive, 1);
        // A category with no rules at all is zero-filled.
        assert_eq!(summary.by_category[5].category, "general");
        assert_eq!(summary.by_category[5].total, 0);
    }
}
