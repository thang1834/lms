//! HTTP handlers for platform administration: service plans and tenant
//! (center) lifecycle (feature 91, issue #77).
//!
//! Separation of duties is the point of this module. The platform
//! operator manages plans and tenant lifecycle; it does not read tenant
//! business data (no `users:*`/`audit-logs:read` grant), and a center
//! admin cannot reach these endpoints (platform permissions are granted
//! only to the system `PLATFORM_ADMIN` role, and
//! `rbac::require_platform_permission` additionally requires a
//! center-less account holding that role). Plan limits are enforced in
//! the service layer, starting with the active-student cap on student
//! creation; campus/storage/feature limits join when those domains land.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::handler::{normalize_email, validate_full_name};
use crate::modules::auth::{password, rbac, token};

/// Activation codes for a new center's first admin stay valid 48 hours,
/// the same contract as admin invites.
const INVITE_TTL_HOURS: i32 = 48;
/// Tenant lifecycle states stored on `centers.status`.
const CENTER_STATUSES: [&str; 3] = ["trial", "active", "locked"];

/// Deserializes a field that may be absent, explicitly `null`, or a
/// value, so partial updates can clear a nullable column (for example
/// setting a plan limit back to unlimited) instead of only overwriting.
#[expect(
    clippy::option_option,
    reason = "tri-state PATCH field: absent vs explicit null vs value"
)]
fn double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::deserialize(deserializer).map(Some)
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListPlatformQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub search: Option<String>,
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateServicePlanRequest {
    pub code: String,
    pub name: String,
    /// Monthly price in VND; absent/`null` means "contact sales".
    pub monthly_price_vnd: Option<i64>,
    /// Absent/`null` means unlimited for that dimension.
    pub max_active_students: Option<i32>,
    pub max_campuses: Option<i32>,
    pub storage_limit_gb: Option<i32>,
    /// Flat object of feature flags, e.g. `{"crm": true}`.
    #[serde(default)]
    pub features: Option<serde_json::Value>,
    pub trial_days: Option<i32>,
    pub sort_order: Option<i32>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateServicePlanRequest {
    pub name: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub monthly_price_vnd: Option<Option<i64>>,
    #[serde(default, deserialize_with = "double_option")]
    pub max_active_students: Option<Option<i32>>,
    #[serde(default, deserialize_with = "double_option")]
    pub max_campuses: Option<Option<i32>>,
    #[serde(default, deserialize_with = "double_option")]
    pub storage_limit_gb: Option<Option<i32>>,
    pub features: Option<serde_json::Value>,
    pub trial_days: Option<i32>,
    pub is_active: Option<bool>,
    pub sort_order: Option<i32>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ServicePlan {
    pub id: String,
    pub code: String,
    pub name: String,
    pub monthly_price_vnd: Option<i64>,
    pub max_active_students: Option<i32>,
    pub max_campuses: Option<i32>,
    pub storage_limit_gb: Option<i32>,
    pub features: serde_json::Value,
    pub trial_days: i32,
    pub is_active: bool,
    pub sort_order: i32,
    pub center_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Plan row: id, code, name, price, student/campus/storage limits,
/// features, trial days, active, sort order, center count, timestamps.
type ServicePlanRow = (
    String,
    String,
    String,
    Option<i64>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
    String,
    i32,
    bool,
    i32,
    i64,
    String,
    String,
);

const SERVICE_PLAN_SELECT: &str = "SELECT sp.id::text, sp.code, sp.name, \
    sp.monthly_price_vnd, sp.max_active_students, sp.max_campuses, \
    sp.storage_limit_gb, sp.features::text, sp.trial_days, sp.is_active, \
    sp.sort_order, \
    (SELECT count(*) FROM centers c WHERE c.service_plan_id = sp.id), \
    sp.created_at::text, sp.updated_at::text \
    FROM service_plans sp";

fn to_service_plan(row: ServicePlanRow) -> ServicePlan {
    ServicePlan {
        id: row.0,
        code: row.1,
        name: row.2,
        monthly_price_vnd: row.3,
        max_active_students: row.4,
        max_campuses: row.5,
        storage_limit_gb: row.6,
        // Stored JSONB is written only through validated handlers; a
        // parse failure degrades to no flags instead of failing reads.
        features: serde_json::from_str(&row.7).unwrap_or_else(|_| serde_json::json!({})),
        trial_days: row.8,
        is_active: row.9,
        sort_order: row.10,
        center_count: row.11,
        created_at: row.12,
        updated_at: row.13,
    }
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCenterRequest {
    pub name: String,
    pub slug: String,
    pub service_plan_id: String,
    /// First `SUPER_ADMIN` of the new center; receives a one-time
    /// activation code and sets their own password.
    pub admin_email: String,
    pub admin_full_name: String,
    /// `trial` (default, deadline from the plan) or `active`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCenterRequest {
    pub name: Option<String>,
    /// `trial`, `active` or `locked`; locking revokes every session of
    /// the center's accounts and refuses new sign-ins.
    pub status: Option<String>,
    #[serde(default, deserialize_with = "double_option")]
    pub service_plan_id: Option<Option<String>>,
    /// Extends the subscription deadline by this many days from the
    /// later of now and the current deadline.
    pub renew_days: Option<i32>,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlatformCenter {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub status: String,
    pub service_plan_id: Option<String>,
    pub service_plan_code: Option<String>,
    pub service_plan_name: Option<String>,
    pub trial_ends_at: Option<String>,
    pub subscription_expires_at: Option<String>,
    /// Operational count only; the platform operator sees no tenant
    /// account list or business records through this API.
    pub active_student_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Center row: id, name, slug, status, plan id/code/name, deadlines,
/// active student count, timestamps.
type PlatformCenterRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
    String,
    String,
);

const PLATFORM_CENTER_SELECT: &str = "SELECT c.id::text, c.name, c.slug, \
    c.status, c.service_plan_id::text, sp.code, sp.name, \
    c.trial_ends_at::text, c.subscription_expires_at::text, \
    (SELECT count(*) FROM users u \
     JOIN user_roles ur ON ur.user_id = u.id \
     JOIN roles r ON r.id = ur.role_id \
     WHERE u.center_id = c.id AND r.code = 'STUDENT' \
       AND u.status = 'active'), \
    c.created_at::text, c.updated_at::text \
    FROM centers c \
    LEFT JOIN service_plans sp ON sp.id = c.service_plan_id";

fn to_platform_center(row: PlatformCenterRow) -> PlatformCenter {
    PlatformCenter {
        id: row.0,
        name: row.1,
        slug: row.2,
        status: row.3,
        service_plan_id: row.4,
        service_plan_code: row.5,
        service_plan_name: row.6,
        trial_ends_at: row.7,
        subscription_expires_at: row.8,
        active_student_count: row.9,
        created_at: row.10,
        updated_at: row.11,
    }
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateCenterResponse {
    #[serde(flatten)]
    pub center: PlatformCenter,
    pub admin_user_id: String,
    pub admin_email: String,
    /// Plain activation code for the first admin, returned exactly
    /// once; only its peppered hash is stored, never logged/audited.
    pub activation_code: String,
    pub activation_expires_at: String,
}

/// Slug/code shape shared by plan codes and center slugs: lowercase
/// letters, digits and single inner hyphens. The center slug appears in
/// sign-in URLs, so it stays URL-safe and unambiguous.
fn validate_slug(raw: &str, max_len: usize, field: &'static str) -> Result<String, ApiError> {
    let slug = raw.trim().to_lowercase();
    let valid = (2..=max_len).contains(&slug.len())
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !valid {
        return Err(ApiError::validation(field));
    }
    Ok(slug)
}

fn validate_display_name(
    raw: &str,
    max_len: usize,
    field: &'static str,
) -> Result<String, ApiError> {
    let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if !(2..=max_len).contains(&name.chars().count()) || name.chars().any(char::is_control) {
        return Err(ApiError::validation(field));
    }
    Ok(name)
}

fn validate_limit(
    value: Option<i32>,
    max: i32,
    field: &'static str,
) -> Result<Option<i32>, ApiError> {
    match value {
        Some(limit) if !(1..=max).contains(&limit) => Err(ApiError::validation(field)),
        other => Ok(other),
    }
}

/// Feature flags are a flat `{ "feature_code": true|false }` object;
/// anything nested or non-boolean is rejected so plan checks stay a
/// simple flag lookup in every domain.
fn validate_features(raw: Option<serde_json::Value>) -> Result<serde_json::Value, ApiError> {
    let Some(value) = raw else {
        return Ok(serde_json::json!({}));
    };
    let Some(object) = value.as_object() else {
        return Err(ApiError::validation(
            "features must be an object of boolean flags.",
        ));
    };
    if object.len() > 50 {
        return Err(ApiError::validation("features has too many flags."));
    }
    for (key, flag) in object {
        let key_valid = (1..=50).contains(&key.len())
            && key.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
            && key
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !key_valid || !flag.is_boolean() {
            return Err(ApiError::validation(
                "features keys must be snake_case codes with boolean values.",
            ));
        }
    }
    Ok(value)
}

/// Raw plan fields before validation; `features`, `trial_days` and
/// `sort_order` take defaults when absent.
struct PlanFields {
    name: String,
    monthly_price_vnd: Option<i64>,
    max_active_students: Option<i32>,
    max_campuses: Option<i32>,
    storage_limit_gb: Option<i32>,
    features: Option<serde_json::Value>,
    trial_days: Option<i32>,
    sort_order: Option<i32>,
}

struct ValidatedPlan {
    name: String,
    monthly_price_vnd: Option<i64>,
    max_active_students: Option<i32>,
    max_campuses: Option<i32>,
    storage_limit_gb: Option<i32>,
    features: serde_json::Value,
    trial_days: i32,
    sort_order: i32,
}

fn validate_plan_fields(fields: PlanFields) -> Result<ValidatedPlan, ApiError> {
    let PlanFields {
        name,
        monthly_price_vnd,
        max_active_students,
        max_campuses,
        storage_limit_gb,
        features,
        trial_days,
        sort_order,
    } = fields;
    if let Some(price) = monthly_price_vnd {
        if !(0..=1_000_000_000).contains(&price) {
            return Err(ApiError::validation(
                "monthlyPriceVnd must be between 0 and 1000000000.",
            ));
        }
    }
    let trial_days = trial_days.unwrap_or(14);
    if !(0..=365).contains(&trial_days) {
        return Err(ApiError::validation("trialDays must be between 0 and 365."));
    }
    Ok(ValidatedPlan {
        name: validate_display_name(&name, 100, "name must be 2-100 characters.")?,
        monthly_price_vnd,
        max_active_students: validate_limit(
            max_active_students,
            1_000_000,
            "maxActiveStudents must be a positive limit or null for unlimited.",
        )?,
        max_campuses: validate_limit(
            max_campuses,
            10_000,
            "maxCampuses must be a positive limit or null for unlimited.",
        )?,
        storage_limit_gb: validate_limit(
            storage_limit_gb,
            1_000_000,
            "storageLimitGb must be a positive limit or null for unlimited.",
        )?,
        features: validate_features(features)?,
        trial_days,
        sort_order: sort_order.unwrap_or(0),
    })
}

fn service_plan_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SERVICE_PLAN_NOT_FOUND",
        "Service plan was not found.",
    )
}

fn center_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CENTER_NOT_FOUND",
        "Center was not found.",
    )
}

async fn load_service_plan(pool: &sqlx::PgPool, plan_id: &str) -> Result<ServicePlan, ApiError> {
    if uuid::Uuid::parse_str(plan_id).is_err() {
        return Err(service_plan_not_found());
    }
    let row = sqlx::query_as::<_, ServicePlanRow>(sqlx::AssertSqlSafe(format!(
        "{SERVICE_PLAN_SELECT} WHERE sp.id = $1::uuid"
    )))
    .bind(plan_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_service_plan).ok_or_else(service_plan_not_found)
}

async fn load_platform_center(
    pool: &sqlx::PgPool,
    center_id: &str,
) -> Result<PlatformCenter, ApiError> {
    if uuid::Uuid::parse_str(center_id).is_err() {
        return Err(center_not_found());
    }
    let row = sqlx::query_as::<_, PlatformCenterRow>(sqlx::AssertSqlSafe(format!(
        "{PLATFORM_CENTER_SELECT} WHERE c.id = $1::uuid"
    )))
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    row.map(to_platform_center).ok_or_else(center_not_found)
}

/// Audit row inside the caller's transaction, so a platform change and
/// its audit record commit or roll back together. `center_id` is the
/// affected tenant (or `None` for plan-level changes).
async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: Option<&str>,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Pure plan-limit decision, unit-tested without a database: a `None`
/// limit is unlimited, otherwise the cap is reached at `current >= limit`
/// (creating one more would exceed it).
fn plan_limit_reached(limit: Option<i32>, current: i64) -> bool {
    limit.is_some_and(|limit| current >= i64::from(limit))
}

/// Enforces the center's active-student plan cap before a student
/// account is created (feature 91: limits are checked in the service,
/// never only hidden in the UI). A center without a plan, or a
/// platform-level account with no center, is not capped by this slice.
/// The count and the later insert are not one transaction, so two
/// concurrent creations at the boundary can overshoot by the number of
/// racing requests; the cap is a commercial limit, not a safety bound,
/// and the next creation is refused once the count is at the cap.
pub(crate) async fn ensure_student_capacity(
    pool: &sqlx::PgPool,
    center_id: Option<&str>,
) -> Result<(), ApiError> {
    let Some(center_id) = center_id else {
        return Ok(());
    };
    let row = sqlx::query_as::<_, (Option<i32>, i64)>(
        "SELECT sp.max_active_students, \
                (SELECT count(*) FROM users u \
                 JOIN user_roles ur ON ur.user_id = u.id \
                 JOIN roles r ON r.id = ur.role_id \
                 WHERE u.center_id = c.id AND r.code = 'STUDENT' \
                   AND u.status = 'active') \
         FROM centers c \
         LEFT JOIN service_plans sp ON sp.id = c.service_plan_id \
         WHERE c.id = $1::uuid",
    )
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some((limit, current)) = row else {
        return Ok(());
    };
    if plan_limit_reached(limit, current) {
        return Err(plan_limit_error(limit, current, "activeStudents"));
    }
    Ok(())
}

fn plan_limit_error(limit: Option<i32>, current: i64, resource: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::CONFLICT,
        "PLAN_LIMIT_EXCEEDED",
        "The center has reached its service plan limit.",
    );
    error.details = Some(serde_json::json!({
        "limit": limit,
        "current": current,
        "resource": resource,
    }));
    error
}

/// Enforces the center's campus plan cap before a campus is created
/// (phase 2 master data). Live (not soft-deleted) campuses count
/// whether active or inactive: an inactive campus still occupies the
/// plan slot until it is deleted. Same concurrency note as
/// [`ensure_student_capacity`]: the count and insert are not one
/// transaction, so racing creations at the boundary can overshoot by
/// the number of racing requests and the next creation is refused.
pub(crate) async fn ensure_campus_capacity(
    pool: &sqlx::PgPool,
    center_id: &str,
) -> Result<(), ApiError> {
    let row = sqlx::query_as::<_, (Option<i32>, i64)>(
        "SELECT sp.max_campuses, \
                (SELECT count(*) FROM campuses cp \
                 WHERE cp.center_id = c.id AND cp.deleted_at IS NULL) \
         FROM centers c \
         LEFT JOIN service_plans sp ON sp.id = c.service_plan_id \
         WHERE c.id = $1::uuid",
    )
    .bind(center_id)
    .fetch_optional(pool)
    .await?;
    let Some((limit, current)) = row else {
        return Ok(());
    };
    if plan_limit_reached(limit, current) {
        return Err(plan_limit_error(limit, current, "campuses"));
    }
    Ok(())
}

/// `GET /api/v1/platform/service-plans` — paginated, display order.
#[utoipa::path(
    get,
    path = "/api/v1/platform/service-plans",
    tag = "platform",
    description = "List service plans. Platform operator only; requires permission service-plans:read.",
    params(ListPlatformQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of service plans with meta", body = Envelope<Vec<ServicePlan>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_service_plans(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPlatformQuery>,
) -> Result<Json<Envelope<Vec<ServicePlan>>>, ApiError> {
    rbac::require_platform_permission(&state, &headers, "service-plans:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let filter = "WHERE ($1::text IS NULL OR sp.code ILIKE $1 OR sp.name ILIKE $1)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM service_plans sp {filter}"
    )))
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, ServicePlanRow>(sqlx::AssertSqlSafe(format!(
        "{SERVICE_PLAN_SELECT} {filter} \
         ORDER BY sp.sort_order, sp.monthly_price_vnd NULLS LAST, sp.code \
         LIMIT $2 OFFSET $3"
    )))
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_service_plan).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/platform/service-plans` — creates a plan the business
/// can assign to centers; nothing in code keys off the plan code.
#[utoipa::path(
    post,
    path = "/api/v1/platform/service-plans",
    tag = "platform",
    description = "Create a service plan. Platform operator only; requires permission service-plans:create.",
    request_body = CreateServicePlanRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<ServicePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_service_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateServicePlanRequest>,
) -> Result<(StatusCode, Json<Envelope<ServicePlan>>), ApiError> {
    let caller =
        rbac::require_platform_permission(&state, &headers, "service-plans:create").await?;
    let code = validate_slug(&request.code, 50, "code must be a lowercase slug.")?;
    let plan = validate_plan_fields(PlanFields {
        name: request.name,
        monthly_price_vnd: request.monthly_price_vnd,
        max_active_students: request.max_active_students,
        max_campuses: request.max_campuses,
        storage_limit_gb: request.storage_limit_gb,
        features: request.features,
        trial_days: request.trial_days,
        sort_order: request.sort_order,
    })?;

    let mut tx = state.pool.begin().await?;
    let plan_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO service_plans \
             (code, name, monthly_price_vnd, max_active_students, max_campuses, \
              storage_limit_gb, features, trial_days, sort_order) \
         VALUES ($1, $2, $3, $4, $5, $6, $7::jsonb, $8, $9) RETURNING id::text",
    )
    .bind(&code)
    .bind(&plan.name)
    .bind(plan.monthly_price_vnd)
    .bind(plan.max_active_students)
    .bind(plan.max_campuses)
    .bind(plan.storage_limit_gb)
    .bind(plan.features.to_string())
    .bind(plan.trial_days)
    .bind(plan.sort_order)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "SERVICE_PLAN_CODE_ALREADY_EXISTS",
            "Service plan code is already in use.",
        ),
        _ => ApiError::from(error),
    })?;
    audit_tx(
        &mut tx,
        None,
        caller.user_id(),
        "platform.service_plan_created",
        "service_plan",
        &plan_id,
    )
    .await?;
    tx.commit().await?;

    let created = load_service_plan(&state.pool, &plan_id).await?;
    Ok((StatusCode::CREATED, Envelope::ok(created)))
}

/// `PUT /api/v1/platform/service-plans/{id}` — partial update; absent
/// fields keep their value, explicit `null` clears price/limits back to
/// contact-sales/unlimited. The code is immutable (centers and reports
/// may reference it); retiring a plan is `isActive: false`, never a
/// delete, so assigned centers keep their terms.
#[utoipa::path(
    put,
    path = "/api/v1/platform/service-plans/{id}",
    tag = "platform",
    description = "Update a service plan (partial; null clears price/limits). Platform operator only; requires permission service-plans:update.",
    request_body = UpdateServicePlanRequest,
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<ServicePlan>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_service_plan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(plan_id): Path<String>,
    Json(request): Json<UpdateServicePlanRequest>,
) -> Result<Json<Envelope<ServicePlan>>, ApiError> {
    let caller =
        rbac::require_platform_permission(&state, &headers, "service-plans:update").await?;
    let current = load_service_plan(&state.pool, &plan_id).await?;
    let plan = validate_plan_fields(PlanFields {
        name: request.name.unwrap_or_else(|| current.name.clone()),
        monthly_price_vnd: request
            .monthly_price_vnd
            .unwrap_or(current.monthly_price_vnd),
        max_active_students: request
            .max_active_students
            .unwrap_or(current.max_active_students),
        max_campuses: request.max_campuses.unwrap_or(current.max_campuses),
        storage_limit_gb: request.storage_limit_gb.unwrap_or(current.storage_limit_gb),
        features: Some(request.features.unwrap_or(current.features.clone())),
        trial_days: Some(request.trial_days.unwrap_or(current.trial_days)),
        sort_order: Some(request.sort_order.unwrap_or(current.sort_order)),
    })?;
    let is_active = request.is_active.unwrap_or(current.is_active);

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE service_plans SET name = $2, monthly_price_vnd = $3, \
             max_active_students = $4, max_campuses = $5, \
             storage_limit_gb = $6, features = $7::jsonb, trial_days = $8, \
             is_active = $9, sort_order = $10, updated_at = now() \
         WHERE id = $1::uuid",
    )
    .bind(&plan_id)
    .bind(&plan.name)
    .bind(plan.monthly_price_vnd)
    .bind(plan.max_active_students)
    .bind(plan.max_campuses)
    .bind(plan.storage_limit_gb)
    .bind(plan.features.to_string())
    .bind(plan.trial_days)
    .bind(is_active)
    .bind(plan.sort_order)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        None,
        caller.user_id(),
        "platform.service_plan_updated",
        "service_plan",
        &plan_id,
    )
    .await?;
    tx.commit().await?;

    Ok(Envelope::ok(
        load_service_plan(&state.pool, &plan_id).await?,
    ))
}

/// `GET /api/v1/platform/centers` — tenant lifecycle overview:
/// operational fields and counts only, no tenant business records.
#[utoipa::path(
    get,
    path = "/api/v1/platform/centers",
    tag = "platform",
    description = "List tenant centers with plan, status, deadlines and active student count. Platform operator only; requires permission centers:read.",
    params(ListPlatformQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of centers with meta", body = Envelope<Vec<PlatformCenter>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_centers(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListPlatformQuery>,
) -> Result<Json<Envelope<Vec<PlatformCenter>>>, ApiError> {
    rbac::require_platform_permission(&state, &headers, "centers:read").await?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let search = query
        .search
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| format!("%{}%", value.replace('%', "\\%").replace('_', "\\_")));
    let status = query
        .status
        .as_deref()
        .map(|value| value.trim().to_lowercase())
        .filter(|value| !value.is_empty());
    if let Some(status) = &status {
        if !CENTER_STATUSES.contains(&status.as_str()) {
            return Err(ApiError::validation(
                "status must be trial, active or locked.",
            ));
        }
    }
    let filter = "WHERE ($1::text IS NULL OR c.name ILIKE $1 OR c.slug ILIKE $1) \
         AND ($2::text IS NULL OR c.status = $2)";
    let total = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM centers c {filter}"
    )))
    .bind(search.as_deref())
    .bind(status.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query_as::<_, PlatformCenterRow>(sqlx::AssertSqlSafe(format!(
        "{PLATFORM_CENTER_SELECT} {filter} \
         ORDER BY c.created_at DESC, c.id DESC LIMIT $3 OFFSET $4"
    )))
    .bind(search.as_deref())
    .bind(status.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    Ok(Envelope::paged(
        rows.into_iter().map(to_platform_center).collect(),
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/platform/centers` — onboards a tenant: center row on
/// the chosen plan (trial deadline from the plan), its first `SUPER_ADMIN`
/// account, and a one-time activation code, all in one transaction.
#[utoipa::path(
    post,
    path = "/api/v1/platform/centers",
    tag = "platform",
    description = "Create a tenant center with its first SUPER_ADMIN and one-time activation code. Platform operator only; requires permission centers:create.",
    request_body = CreateCenterRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created", body = Envelope<CreateCenterResponse>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_center(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<CreateCenterRequest>,
) -> Result<(StatusCode, Json<Envelope<CreateCenterResponse>>), ApiError> {
    let caller = rbac::require_platform_permission(&state, &headers, "centers:create").await?;
    let name = validate_display_name(&request.name, 150, "name must be 2-150 characters.")?;
    let slug = validate_slug(&request.slug, 63, "slug must be a lowercase slug.")?;
    let admin_email = normalize_email(&request.admin_email)?;
    let admin_full_name = validate_full_name(&request.admin_full_name)?;
    let status = request
        .status
        .as_deref()
        .map_or_else(|| "trial".to_string(), |value| value.trim().to_lowercase());
    if !["trial", "active"].contains(&status.as_str()) {
        return Err(ApiError::validation(
            "status must be trial or active when creating a center.",
        ));
    }
    let plan = load_service_plan(&state.pool, &request.service_plan_id).await?;
    if !plan.is_active {
        return Err(ApiError::validation(
            "servicePlanId refers to a retired plan.",
        ));
    }

    // Nobody knows this password until the admin activates, same as
    // student creation: an unusable random hash fills the column.
    let unusable_password = token::generate_one_time_code();
    let password_hash =
        tokio::task::spawn_blocking(move || password::hash_password(&unusable_password))
            .await
            .map_err(|_| ApiError::internal())?
            .map_err(|error| {
                tracing::error!(%error, "cannot hash placeholder center admin password");
                ApiError::internal()
            })?;
    let code = token::generate_one_time_code();
    let code_hash = token::hash_one_time_code(&state.config.refresh_token_pepper, "invite", &code);

    let mut tx = state.pool.begin().await?;
    let center_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO centers \
             (name, slug, status, service_plan_id, trial_ends_at, \
              subscription_expires_at) \
         VALUES ($1, $2, $3, $4::uuid, \
                 CASE WHEN $3 = 'trial' \
                      THEN now() + make_interval(days => $5) END, \
                 CASE WHEN $3 = 'trial' \
                      THEN now() + make_interval(days => $5) END) \
         RETURNING id::text",
    )
    .bind(&name)
    .bind(&slug)
    .bind(&status)
    .bind(&plan.id)
    .bind(plan.trial_days)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => ApiError::new(
            StatusCode::CONFLICT,
            "CENTER_SLUG_ALREADY_EXISTS",
            "Center slug is already in use.",
        ),
        _ => ApiError::from(error),
    })?;
    let admin_user_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO users \
             (center_id, email, password_hash, full_name, must_change_password) \
         VALUES ($1::uuid, $2, $3, $4, true) RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&admin_email)
    .bind(&password_hash)
    .bind(&admin_full_name)
    .fetch_one(&mut *tx)
    .await?;
    // The system SUPER_ADMIN role row (center_id IS NULL) is shared by
    // every center's admins; data scope comes from users.center_id.
    let assigned = sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) \
         SELECT $1::uuid, r.id FROM roles r \
         WHERE r.code = 'SUPER_ADMIN' AND r.center_id IS NULL",
    )
    .bind(&admin_user_id)
    .execute(&mut *tx)
    .await?;
    if assigned.rows_affected() != 1 {
        return Err(ApiError::internal());
    }
    let activation_expires_at = sqlx::query_scalar::<_, String>(
        "INSERT INTO account_invites (user_id, code_hash, expires_at, created_by) \
         VALUES ($1::uuid, $2, now() + make_interval(hours => $3), $4::uuid) \
         RETURNING expires_at::text",
    )
    .bind(&admin_user_id)
    .bind(&code_hash)
    .bind(INVITE_TTL_HOURS)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        Some(&center_id),
        caller.user_id(),
        "platform.center_created",
        "center",
        &center_id,
    )
    .await?;
    tx.commit().await?;

    let center = load_platform_center(&state.pool, &center_id).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(CreateCenterResponse {
            center,
            admin_user_id,
            admin_email,
            activation_code: code,
            activation_expires_at,
        }),
    ))
}

/// `PUT /api/v1/platform/centers/{id}` — tenant lifecycle update:
/// rename, lock/unlock, plan change and renewal in one partial update.
/// Locking revokes every session of the center's accounts immediately
/// and sign-in refuses with `CENTER_LOCKED` until unlocked.
#[utoipa::path(
    put,
    path = "/api/v1/platform/centers/{id}",
    tag = "platform",
    description = "Update tenant lifecycle: rename, lock/unlock, change plan, renew. Platform operator only; requires permission centers:update.",
    request_body = UpdateCenterRequest,
    params(("id" = String, Path, description = "Resource id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Success envelope", body = Envelope<PlatformCenter>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_center(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(center_id): Path<String>,
    Json(request): Json<UpdateCenterRequest>,
) -> Result<Json<Envelope<PlatformCenter>>, ApiError> {
    let caller = rbac::require_platform_permission(&state, &headers, "centers:update").await?;
    let current = load_platform_center(&state.pool, &center_id).await?;

    let name = match &request.name {
        Some(raw) => validate_display_name(raw, 150, "name must be 2-150 characters.")?,
        None => current.name.clone(),
    };
    let status = match &request.status {
        Some(raw) => {
            let status = raw.trim().to_lowercase();
            if !CENTER_STATUSES.contains(&status.as_str()) {
                return Err(ApiError::validation(
                    "status must be trial, active or locked.",
                ));
            }
            status
        }
        None => current.status.clone(),
    };
    let service_plan_id = match &request.service_plan_id {
        Some(Some(plan_id)) => {
            let plan = load_service_plan(&state.pool, plan_id).await?;
            if !plan.is_active && current.service_plan_id.as_deref() != Some(plan.id.as_str()) {
                return Err(ApiError::validation(
                    "servicePlanId refers to a retired plan.",
                ));
            }
            Some(plan.id)
        }
        Some(None) => None,
        None => current.service_plan_id.clone(),
    };
    if let Some(days) = request.renew_days {
        if !(1..=3660).contains(&days) {
            return Err(ApiError::validation(
                "renewDays must be between 1 and 3660.",
            ));
        }
    }

    // One audit action names the most significant change in this update.
    let action = if status == "locked" && current.status != "locked" {
        "platform.center_locked"
    } else if current.status == "locked" && status != "locked" {
        "platform.center_unlocked"
    } else if request.renew_days.is_some() {
        "platform.center_renewed"
    } else if service_plan_id != current.service_plan_id {
        "platform.center_plan_changed"
    } else {
        "platform.center_updated"
    };

    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "UPDATE centers SET name = $2, status = $3, service_plan_id = $4::uuid, \
             subscription_expires_at = CASE \
                 WHEN $5::integer IS NULL THEN subscription_expires_at \
                 ELSE GREATEST(COALESCE(subscription_expires_at, now()), now()) \
                      + make_interval(days => $5) END, \
             updated_at = now() \
         WHERE id = $1::uuid",
    )
    .bind(&center_id)
    .bind(&name)
    .bind(&status)
    .bind(service_plan_id.as_deref())
    .bind(request.renew_days)
    .execute(&mut *tx)
    .await?;
    if status == "locked" && current.status != "locked" {
        // A locked tenant keeps its data but nobody stays signed in.
        sqlx::query(
            "UPDATE sessions SET revoked_at = now() \
             WHERE revoked_at IS NULL \
               AND user_id IN (SELECT id FROM users WHERE center_id = $1::uuid)",
        )
        .bind(&center_id)
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        Some(&center_id),
        caller.user_id(),
        action,
        "center",
        &center_id,
    )
    .await?;
    tx.commit().await?;

    Ok(Envelope::ok(
        load_platform_center(&state.pool, &center_id).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_validation_accepts_url_safe_codes_only() {
        assert_eq!(validate_slug(" Anh-Duong ", 63, "x").unwrap(), "anh-duong");
        assert_eq!(validate_slug("starter", 50, "x").unwrap(), "starter");
        for invalid in ["a", "-abc", "abc-", "a--b", "a b", "trung-tâm", "a_b"] {
            assert!(validate_slug(invalid, 63, "x").is_err(), "{invalid}");
        }
        assert!(validate_slug(&"a".repeat(64), 63, "x").is_err());
    }

    #[test]
    fn plan_fields_validate_price_limits_and_features() {
        fn fields() -> PlanFields {
            PlanFields {
                name: "  Gói   mẫu ".to_string(),
                monthly_price_vnd: Some(299_000),
                max_active_students: Some(100),
                max_campuses: None,
                storage_limit_gb: Some(5),
                features: Some(serde_json::json!({"core": true, "crm": false})),
                trial_days: None,
                sort_order: None,
            }
        }
        let plan = validate_plan_fields(fields()).unwrap();
        assert_eq!(plan.name, "Gói mẫu");
        assert_eq!(plan.trial_days, 14);

        let mut bad = fields();
        bad.monthly_price_vnd = Some(-1);
        assert!(validate_plan_fields(bad).is_err());
        let mut bad = fields();
        bad.max_active_students = Some(0);
        assert!(validate_plan_fields(bad).is_err());
        let mut bad = fields();
        bad.features = Some(serde_json::json!({"crm": "yes"}));
        assert!(validate_plan_fields(bad).is_err());
        let mut bad = fields();
        bad.features = Some(serde_json::json!(["crm"]));
        assert!(validate_plan_fields(bad).is_err());
        let mut bad = fields();
        bad.trial_days = Some(366);
        assert!(validate_plan_fields(bad).is_err());
    }

    #[test]
    fn plan_limit_decision_treats_null_as_unlimited() {
        assert!(!plan_limit_reached(None, 1_000_000));
        assert!(!plan_limit_reached(Some(100), 99));
        assert!(plan_limit_reached(Some(100), 100));
        assert!(plan_limit_reached(Some(100), 101));
    }

    #[test]
    fn double_option_distinguishes_absent_null_and_value() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Patch {
            #[serde(default, deserialize_with = "double_option")]
            #[expect(
                clippy::option_option,
                reason = "tri-state PATCH field: absent vs explicit null vs value"
            )]
            max_active_students: Option<Option<i32>>,
        }
        let absent: Patch = serde_json::from_str("{}").unwrap();
        assert_eq!(absent.max_active_students, None);
        let cleared: Patch = serde_json::from_str(r#"{"maxActiveStudents":null}"#).unwrap();
        assert_eq!(cleared.max_active_students, Some(None));
        let set: Patch = serde_json::from_str(r#"{"maxActiveStudents":300}"#).unwrap();
        assert_eq!(set.max_active_students, Some(Some(300)));
    }
}
