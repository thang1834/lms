//! HTTP handlers for electronic training contracts
//! (phase 8, issue #12, FR-CONTRACT-01, US-CONTRACT-01).
//!
//! Center staff keep contract templates (training
//! commitment, tuition installment, job placement
//! guarantee) whose body may carry the placeholders
//! `{{studentName}}`, `{{courseName}}`, `{{className}}`,
//! `{{centerName}}` and `{{contractCode}}`. A draft
//! contract is created for one student from one active
//! template, optionally naming the course and class it
//! belongs to (a named class must belong to the named
//! course when both are given; the course is derived from
//! the class when only the class is given). Issuing
//! renders the placeholders into an immutable content
//! snapshot and stores its SHA-256 hex digest, so later
//! template edits never rewrite an issued contract. The
//! student themself or a linked parent then signs in the
//! app: signing is a conditional `issued -> signed`
//! transition under a row lock, so it happens exactly once
//! (a second attempt answers `409
//! CONTRACT_ALREADY_SIGNED`), the digest is recomputed
//! before signing so a tampered snapshot is refused
//! instead of signed, and the signer, their role, the
//! typed signer name, the time, the client IP and the user
//! agent are recorded. Staff never sign on a student's
//! behalf. Voiding a draft or issued contract keeps the
//! row and its snapshot for audit; a signed contract
//! cannot be voided or deleted in this slice (termination
//! of a signed contract is a later decision), and only
//! drafts can be soft-deleted.
//!
//! The printable document is rendered HTML the browser
//! can print or save as PDF, carrying the snapshot, the
//! digest and a hash-verified flag recomputed on every
//! read. Binary PDF generation with an electronic center
//! seal is the FR-PDF-01 engine and is not part of this
//! slice; likewise the stored signature method is
//! `in_app_confirmation` (authenticated confirmation with
//! a typed full name) and `otp_sms` /
//! `ca_digital_signature` are schema-ready extension
//! points waiting for the owner's provider decision.
//!
//! Scope mirrors the earlier slices: the caller's
//! `center_id` scopes every row, platform accounts are
//! refused, and a contract outside the caller's scope
//! answers the same `CONTRACT_NOT_FOUND` as a missing one.
//! Staff (`SUPER_ADMIN`/`ACADEMIC_MANAGER`/
//! `CLASS_COORDINATOR`) read the whole center, a student
//! only their own contracts, a parent only linked
//! children's. Templates are staff-only. Create goes to
//! the three staff roles, update (template edits, issue,
//! void) and delete to `SUPER_ADMIN`/`ACADEMIC_MANAGER`,
//! sign only to `STUDENT`/`PARENT`. `TEACHER`, `TA`,
//! `EXAMINER` and `PLATFORM_ADMIN` receive none of these
//! permissions. Every write records an audit entry in the
//! same transaction.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Extension;
use axum::Json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::discounts::handler::{normalize_code, verify_student};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Staff roles that read templates and every contract of
/// the center (RBAC matrix 3.7).
const STAFF_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that create templates and draft contracts.
const CREATE_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that edit templates, issue, void and delete.
const MANAGE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that read contracts in their own scope.
const READ_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
    "PARENT",
];
/// Roles that may sign; staff never sign for a student.
const SIGN_ROLES: [&str; 2] = ["STUDENT", "PARENT"];

const CONTRACT_TYPES: [&str; 3] = [
    "TRAINING_COMMITMENT",
    "TUITION_INSTALLMENT",
    "JOB_PLACEMENT_GUARANTEE",
];
const CONTRACT_STATUSES: [&str; 4] = ["draft", "issued", "signed", "voided"];
/// Placeholders a template body may use; anything else is
/// refused at template write time so an issued snapshot
/// never carries an unrendered marker by accident.
const PLACEHOLDERS: [&str; 5] = [
    "studentName",
    "courseName",
    "className",
    "centerName",
    "contractCode",
];
const MAX_NAME_CHARS: usize = 160;
const MAX_TITLE_CHARS: usize = 200;
const MIN_BODY_CHARS: usize = 20;
const MAX_BODY_CHARS: usize = 50_000;
const MAX_REASON_CHARS: usize = 1000;
const MAX_USER_AGENT_CHARS: usize = 512;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One contract template of the center. `bodyContent` may
/// carry `{{studentName}}`, `{{courseName}}`,
/// `{{className}}`, `{{centerName}}` and
/// `{{contractCode}}` placeholders, rendered once when a
/// contract is issued.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ContractTemplate {
    pub id: String,
    /// Code unique among live templates of the center.
    pub code: String,
    pub name: String,
    /// `TRAINING_COMMITMENT`, `TUITION_INSTALLMENT` or
    /// `JOB_PLACEMENT_GUARANTEE`.
    pub contract_type: String,
    pub title: String,
    pub body_content: String,
    pub is_active: bool,
    pub created_at: String,
    pub updated_at: String,
}

/// Create or fully update a contract template. On update
/// the code cannot change (omit it or send the same code).
/// Editing a template never rewrites contracts that were
/// already issued from it; their snapshot is frozen.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ContractTemplateRequest {
    /// Required on create; on update omit or repeat the
    /// current code. Normalized to upper-case.
    pub code: Option<String>,
    pub name: String,
    /// `TRAINING_COMMITMENT`, `TUITION_INSTALLMENT` or
    /// `JOB_PLACEMENT_GUARANTEE`.
    pub contract_type: String,
    pub title: String,
    /// 20-50000 characters; only the documented
    /// placeholders may appear inside `{{...}}`.
    pub body_content: String,
    pub is_active: Option<bool>,
}

/// One training contract. `contentSnapshot` and
/// `contentSha256` are null while the contract is a draft
/// and frozen from issue time on. The signer IP and user
/// agent are stored for audit but never exposed here.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Contract {
    pub id: String,
    /// Server-generated code, for example `HDDT-2026-8F3K2Q`.
    pub contract_code: String,
    pub template_id: String,
    pub template_code: String,
    pub template_name: String,
    pub student_id: String,
    pub student_name: String,
    pub course_id: Option<String>,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    pub class_id: Option<String>,
    pub class_code: Option<String>,
    pub class_name: Option<String>,
    /// Copied from the template at creation.
    pub contract_type: String,
    /// Copied from the template at creation.
    pub title: String,
    /// `draft`, `issued`, `signed` or `voided`.
    pub status: String,
    /// Immutable rendered content, frozen at issue time.
    pub content_snapshot: Option<String>,
    /// Lowercase hex SHA-256 of `contentSnapshot`.
    pub content_sha256: Option<String>,
    pub issued_at: Option<String>,
    pub signed_at: Option<String>,
    pub signed_by_id: Option<String>,
    /// `STUDENT` or `PARENT`.
    pub signer_role: Option<String>,
    pub signer_name: Option<String>,
    /// `in_app_confirmation` in this slice.
    pub signature_method: Option<String>,
    pub voided_at: Option<String>,
    pub void_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Create one draft contract for a student from an active
/// template. `courseId` and `classId` are optional; when
/// only `classId` is given the course is derived from the
/// class, and when both are given the class must belong
/// to that course.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateContractRequest {
    pub template_id: String,
    pub student_id: String,
    pub course_id: Option<String>,
    pub class_id: Option<String>,
}

/// Sign one issued contract in the app. The signer must
/// explicitly accept the terms and type their full name;
/// the typed name is stored as the signature record
/// together with the time, client IP and user agent.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignContractRequest {
    pub accepted_terms: bool,
    pub signer_name: String,
}

/// Void one draft or issued contract, keeping the row and
/// its snapshot for audit.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct VoidContractRequest {
    pub reason: String,
}

/// The printable contract document: self-contained HTML
/// the browser can print or save as PDF, plus the stored
/// digest and whether recomputing it over the snapshot
/// still matches. Binary PDF with an electronic seal is
/// the later FR-PDF-01 engine.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PrintableContract {
    pub contract_id: String,
    pub contract_code: String,
    pub title: String,
    pub status: String,
    pub content_sha256: Option<String>,
    /// True when the snapshot still hashes to the stored
    /// digest; false for a draft (nothing frozen yet) or a
    /// tampered snapshot.
    pub hash_verified: bool,
    pub html_content: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListTemplatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub is_active: Option<bool>,
    /// One of the three contract types.
    pub contract_type: Option<String>,
    /// Case-insensitive substring over code, name and title.
    pub q: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListContractsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `draft`, `issued`, `signed` or `voided`.
    pub status: Option<String>,
    /// Staff may narrow to one student; a student only
    /// themself, a parent only a linked child.
    pub student_id: Option<String>,
    /// Case-insensitive substring over contract code,
    /// title and student name.
    pub q: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation, rendering and hashing
// ---------------------------------------------------------------------

/// Normalized, validated template fields ready to store.
#[derive(Clone, PartialEq, Eq, Debug)]
struct TemplateTerms {
    code: String,
    name: String,
    contract_type: String,
    title: String,
    body_content: String,
    is_active: bool,
}

fn trimmed_required(
    raw: &str,
    min_chars: usize,
    max_chars: usize,
    field: &'static str,
) -> Result<String, ApiError> {
    let value = raw.trim();
    let count = value.chars().count();
    if count < min_chars || count > max_chars {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

/// Every `{{...}}` marker in the body must name a known
/// placeholder; an unknown or unclosed marker is refused
/// so it can never reach a signed snapshot unrendered.
fn validate_placeholders(body: &str) -> Result<(), ApiError> {
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Err(ApiError::validation(
                "bodyContent has an unclosed {{placeholder}} marker.",
            ));
        };
        let name = after[..end].trim();
        if !PLACEHOLDERS.contains(&name) {
            return Err(ApiError::validation(
                "bodyContent may only use {{studentName}}, {{courseName}}, \
                 {{className}}, {{centerName}} and {{contractCode}} placeholders.",
            ));
        }
        rest = &after[end + 2..];
    }
    Ok(())
}

fn validate_template(
    body: &ContractTemplateRequest,
    current_code: Option<&str>,
) -> Result<TemplateTerms, ApiError> {
    let code = match (body.code.as_deref(), current_code) {
        (Some(raw), _) => normalize_code(raw).ok_or_else(|| {
            ApiError::validation(
                "code must be 3-50 characters of A-Z, 0-9, - or _, starting alphanumeric.",
            )
        })?,
        (None, Some(current)) => current.to_string(),
        (None, None) => {
            return Err(ApiError::validation(
                "code is required to create a template.",
            ));
        }
    };
    if let Some(current) = current_code {
        if code != current {
            return Err(ApiError::validation(
                "code cannot change after the template is created.",
            ));
        }
    }
    if !CONTRACT_TYPES.contains(&body.contract_type.as_str()) {
        return Err(ApiError::validation(
            "contractType must be TRAINING_COMMITMENT, TUITION_INSTALLMENT \
             or JOB_PLACEMENT_GUARANTEE.",
        ));
    }
    let body_content = trimmed_required(
        &body.body_content,
        MIN_BODY_CHARS,
        MAX_BODY_CHARS,
        "bodyContent must be 20-50000 characters.",
    )?;
    validate_placeholders(&body_content)?;
    Ok(TemplateTerms {
        code,
        name: trimmed_required(
            &body.name,
            2,
            MAX_NAME_CHARS,
            "name must be 2-160 characters.",
        )?,
        contract_type: body.contract_type.clone(),
        title: trimmed_required(
            &body.title,
            2,
            MAX_TITLE_CHARS,
            "title must be 2-200 characters.",
        )?,
        body_content,
        is_active: body.is_active.unwrap_or(true),
    })
}

/// Values substituted into a template body at issue time.
/// A missing course or class renders as an em dash so the
/// snapshot never carries an empty gap or a raw marker.
struct RenderValues<'a> {
    student_name: &'a str,
    course_name: Option<&'a str>,
    class_name: Option<&'a str>,
    center_name: &'a str,
    contract_code: &'a str,
}

fn render_content(body: &str, values: &RenderValues<'_>) -> String {
    body.replace("{{studentName}}", values.student_name)
        .replace("{{ studentName }}", values.student_name)
        .replace("{{courseName}}", values.course_name.unwrap_or("—"))
        .replace("{{ courseName }}", values.course_name.unwrap_or("—"))
        .replace("{{className}}", values.class_name.unwrap_or("—"))
        .replace("{{ className }}", values.class_name.unwrap_or("—"))
        .replace("{{centerName}}", values.center_name)
        .replace("{{ centerName }}", values.center_name)
        .replace("{{contractCode}}", values.contract_code)
        .replace("{{ contractCode }}", values.contract_code)
}

/// Lowercase hex SHA-256 of the frozen snapshot.
fn content_sha256_hex(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push(char::from_digit(u32::from(byte >> 4), 16).unwrap_or('0'));
        hex.push(char::from_digit(u32::from(byte & 0x0f), 16).unwrap_or('0'));
    }
    hex
}

/// Whether the stored snapshot still hashes to the stored
/// digest; both must be present.
fn hash_matches(snapshot: Option<&str>, stored: Option<&str>) -> bool {
    match (snapshot, stored) {
        (Some(content), Some(digest)) => content_sha256_hex(content) == digest,
        _ => false,
    }
}

/// One-way status transitions of this slice. A signed
/// contract is a legal record: it can neither be voided
/// nor deleted here.
fn can_issue(status: &str) -> bool {
    status == "draft"
}

fn can_sign(status: &str) -> bool {
    status == "issued"
}

fn can_void(status: &str) -> bool {
    matches!(status, "draft" | "issued")
}

fn can_delete(status: &str) -> bool {
    status == "draft"
}

fn escape_html(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Self-contained printable HTML for one contract. The
/// snapshot text is escaped and line breaks preserved;
/// signature and digest blocks appear once they exist.
fn render_printable_html(contract: &Contract, center_name: &str) -> String {
    let body = contract
        .content_snapshot
        .as_deref()
        .unwrap_or("Hợp đồng đang ở trạng thái bản nháp, chưa phát hành.");
    let mut signature = String::new();
    if contract.status == "signed" {
        signature = format!(
            "<section><h2>Xác nhận ký điện tử</h2>\
             <p>Người ký: {} ({})</p><p>Thời điểm ký: {}</p>\
             <p>Hình thức ký: xác nhận điện tử trong ứng dụng</p></section>",
            escape_html(contract.signer_name.as_deref().unwrap_or("—")),
            escape_html(contract.signer_role.as_deref().unwrap_or("—")),
            escape_html(contract.signed_at.as_deref().unwrap_or("—")),
        );
    }
    let digest = contract.content_sha256.as_deref().unwrap_or("—");
    format!(
        "<!DOCTYPE html><html lang=\"vi\"><head><meta charset=\"utf-8\">\
         <title>{title} — {code}</title>\
         <style>body{{font-family:serif;margin:40px;line-height:1.6;color:#111}}\
         h1{{font-size:20px;text-align:center}} .meta{{color:#444}}\
         .body{{white-space:pre-wrap;margin:24px 0}}\
         .digest{{font-family:monospace;font-size:12px;word-break:break-all}}\
         @media print{{body{{margin:16px}}}}</style></head><body>\
         <p class=\"meta\">{center}</p><h1>{title}</h1>\
         <p class=\"meta\">Mã hợp đồng: {code} · Học viên: {student} · \
         Trạng thái: {status}</p>\
         <div class=\"body\">{body}</div>{signature}\
         <p class=\"digest\">SHA-256: {digest}</p></body></html>",
        title = escape_html(&contract.title),
        code = escape_html(&contract.contract_code),
        center = escape_html(center_name),
        student = escape_html(&contract.student_name),
        status = escape_html(&contract.status),
        body = escape_html(body),
        signature = signature,
        digest = escape_html(digest),
    )
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn template_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CONTRACT_TEMPLATE_NOT_FOUND",
        "Contract template was not found.",
    )
}

fn contract_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CONTRACT_NOT_FOUND",
        "Training contract was not found.",
    )
}

fn course_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "COURSE_NOT_FOUND",
        "Course not found.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

fn invalid_transition(message: &'static str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_STATE_TRANSITION",
        message,
    )
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; returns caller, center id and roles.
async fn require_contracts(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

const TEMPLATE_COLUMNS: &str = "t.id::text AS id, t.code, t.name, t.contract_type, \
     t.title, t.body_content, t.is_active, \
     t.created_at::text AS created_at, t.updated_at::text AS updated_at";

fn template_from_row(row: &sqlx::postgres::PgRow) -> Result<ContractTemplate, ApiError> {
    Ok(ContractTemplate {
        id: row.try_get("id")?,
        code: row.try_get("code")?,
        name: row.try_get("name")?,
        contract_type: row.try_get("contract_type")?,
        title: row.try_get("title")?,
        body_content: row.try_get("body_content")?,
        is_active: row.try_get("is_active")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_template(
    state: &AppState,
    center_id: &str,
    template_id: &str,
) -> Result<ContractTemplate, ApiError> {
    if uuid::Uuid::parse_str(template_id).is_err() {
        return Err(template_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEMPLATE_COLUMNS} FROM contract_templates t \
         WHERE t.id = $1::uuid AND t.center_id = $2::uuid \
           AND t.deleted_at IS NULL"
    )))
    .bind(template_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => template_from_row(&row),
        None => Err(template_not_found()),
    }
}

const CONTRACT_COLUMNS: &str = "c.id::text AS id, c.contract_code, \
     c.template_id::text AS template_id, t.code AS template_code, \
     t.name AS template_name, c.student_id::text AS student_id, \
     su.full_name AS student_name, c.course_id::text AS course_id, \
     co.code AS course_code, co.name AS course_name, \
     c.class_id::text AS class_id, cl.code AS class_code, \
     cl.name AS class_name, c.contract_type, c.title, c.status, \
     c.content_snapshot, c.content_sha256, \
     c.issued_at::text AS issued_at, \
     c.signed_at::text AS signed_at, \
     c.signed_by::text AS signed_by_id, c.signer_role, \
     c.signer_name, c.signature_method, \
     c.voided_at::text AS voided_at, c.void_reason, \
     c.created_at::text AS created_at, \
     c.updated_at::text AS updated_at";

const CONTRACT_FROM: &str = "FROM contracts c \
     JOIN contract_templates t ON t.id = c.template_id \
     JOIN users su ON su.id = c.student_id \
     LEFT JOIN courses co ON co.id = c.course_id \
     LEFT JOIN classes cl ON cl.id = c.class_id";

fn contract_from_row(row: &sqlx::postgres::PgRow) -> Result<Contract, ApiError> {
    Ok(Contract {
        id: row.try_get("id")?,
        contract_code: row.try_get("contract_code")?,
        template_id: row.try_get("template_id")?,
        template_code: row.try_get("template_code")?,
        template_name: row.try_get("template_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        contract_type: row.try_get("contract_type")?,
        title: row.try_get("title")?,
        status: row.try_get("status")?,
        content_snapshot: row.try_get("content_snapshot")?,
        content_sha256: row.try_get("content_sha256")?,
        issued_at: row.try_get("issued_at")?,
        signed_at: row.try_get("signed_at")?,
        signed_by_id: row.try_get("signed_by_id")?,
        signer_role: row.try_get("signer_role")?,
        signer_name: row.try_get("signer_name")?,
        signature_method: row.try_get("signature_method")?,
        voided_at: row.try_get("voided_at")?,
        void_reason: row.try_get("void_reason")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

async fn load_contract(
    state: &AppState,
    center_id: &str,
    contract_id: &str,
) -> Result<Contract, ApiError> {
    if uuid::Uuid::parse_str(contract_id).is_err() {
        return Err(contract_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CONTRACT_COLUMNS} {CONTRACT_FROM} \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL"
    )))
    .bind(contract_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => contract_from_row(&row),
        None => Err(contract_not_found()),
    }
}

/// Whether the caller may see one contract: staff the
/// whole center, a student their own, a parent a linked
/// child's. Outside scope answers `CONTRACT_NOT_FOUND` so
/// existence never leaks.
async fn ensure_contract_visible(
    state: &AppState,
    center_id: &str,
    caller: &Authorized,
    roles: &[String],
    contract: &Contract,
) -> Result<(), ApiError> {
    if has_role(roles, &STAFF_ROLES) {
        return Ok(());
    }
    if has_role(roles, &["STUDENT"]) && contract.student_id == caller.user_id() {
        return Ok(());
    }
    if has_role(roles, &["PARENT"]) {
        let linked: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM parent_student_links \
               WHERE parent_user_id = $1::uuid \
                 AND student_user_id = $2::uuid \
                 AND center_id = $3::uuid AND deleted_at IS NULL)",
        )
        .bind(caller.user_id())
        .bind(&contract.student_id)
        .bind(center_id)
        .fetch_one(&state.pool)
        .await?;
        if linked {
            return Ok(());
        }
    }
    Err(contract_not_found())
}

/// Read scope for the contract list: staff see the whole
/// center (optionally narrowed to one student), a student
/// only themself, a parent only linked children. Returns
/// the student filter and whether the parent-link join is
/// needed (mirrors billing read scope).
fn read_scope(
    roles: &[String],
    caller_id: &str,
    requested_student: Option<&str>,
) -> Result<(Option<String>, bool), ApiError> {
    let requested = requested_student
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if has_role(roles, &STAFF_ROLES) {
        if let Some(student) = requested {
            if uuid::Uuid::parse_str(student).is_err() {
                return Err(ApiError::new(
                    StatusCode::NOT_FOUND,
                    "USER_NOT_FOUND",
                    "User not found.",
                ));
            }
            return Ok((Some(student.to_string()), false));
        }
        return Ok((None, false));
    }
    if has_role(roles, &["STUDENT"]) {
        return match requested {
            None => Ok((Some(caller_id.to_string()), false)),
            Some(student) if student == caller_id => Ok((Some(student.to_string()), false)),
            Some(_) => Err(contract_not_found()),
        };
    }
    // Parent: linked children only; an explicit studentId
    // still has to pass the link join in the query.
    Ok((requested.map(str::to_string), true))
}

// ---------------------------------------------------------------------
// Endpoints: templates
// ---------------------------------------------------------------------

/// `GET /api/v1/contract-templates` — staff template list.
#[utoipa::path(
    get,
    path = "/api/v1/contract-templates",
    tag = "contracts",
    description = "List contract templates of the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by isActive, contractType and free-text q over code, name and title. Templates are staff-only (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR); students and parents read their contracts, not the templates. Requires permission contracts:read.",
    params(ListTemplatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of contract templates", body = Envelope<Vec<ContractTemplate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_contract_templates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListTemplatesQuery>,
) -> Result<Json<Envelope<Vec<ContractTemplate>>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:read", &STAFF_ROLES).await?;
    if let Some(contract_type) = query.contract_type.as_deref() {
        if !CONTRACT_TYPES.contains(&contract_type) {
            return Err(ApiError::validation(
                "contractType must be TRAINING_COMMITMENT, TUITION_INSTALLMENT \
                 or JOB_PLACEMENT_GUARANTEE.",
            ));
        }
    }
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "t.center_id = $1::uuid AND t.deleted_at IS NULL \
         AND ($2::boolean IS NULL OR t.is_active = $2) \
         AND ($3::text IS NULL OR t.contract_type = $3) \
         AND ($4::text IS NULL \
              OR t.code ILIKE '%' || $4 || '%' \
              OR t.name ILIKE '%' || $4 || '%' \
              OR t.title ILIKE '%' || $4 || '%')";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM contract_templates t WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(query.contract_type.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {TEMPLATE_COLUMNS} FROM contract_templates t \
         WHERE {scope} \
         ORDER BY t.created_at DESC, t.id DESC \
         LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.is_active)
    .bind(query.contract_type.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut templates = Vec::with_capacity(rows.len());
    for row in &rows {
        templates.push(template_from_row(row)?);
    }
    Ok(Envelope::paged(templates, page_meta(page, per_page, total)))
}

/// `POST /api/v1/contract-templates` — create one template.
#[utoipa::path(
    post,
    path = "/api/v1/contract-templates",
    tag = "contracts",
    description = "Create a contract template for the caller's center: code (3-50 characters, normalized to upper-case, unique among live templates of the center, a duplicate answers 409 CONTRACT_TEMPLATE_CODE_ALREADY_EXISTS), name, contractType (TRAINING_COMMITMENT/TUITION_INSTALLMENT/JOB_PLACEMENT_GUARANTEE), title, bodyContent 20-50000 characters that may only use the {{studentName}}, {{courseName}}, {{className}}, {{centerName}} and {{contractCode}} placeholders, and the isActive switch. Requires permission contracts:create (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = ContractTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created contract template", body = Envelope<ContractTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_contract_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<ContractTemplateRequest>,
) -> Result<(StatusCode, Json<Envelope<ContractTemplate>>), ApiError> {
    let (caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:create", &CREATE_ROLES).await?;
    let terms = validate_template(&body, None)?;
    let mut tx = state.pool.begin().await?;
    let inserted = sqlx::query_scalar(
        "INSERT INTO contract_templates \
             (center_id, code, name, contract_type, title, \
              body_content, is_active, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8::uuid, $8::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(&terms.code)
    .bind(&terms.name)
    .bind(&terms.contract_type)
    .bind(&terms.title)
    .bind(&terms.body_content)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await;
    let template_id: String = match inserted {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "CONTRACT_TEMPLATE_CODE_ALREADY_EXISTS",
                "A live contract template with this code already exists in the center.",
            ));
        }
        Err(error) => return Err(error.into()),
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract_template.created",
        "contract_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_template(&state, &center_id, &template_id).await?),
    ))
}

/// `GET /api/v1/contract-templates/{id}` — one template.
#[utoipa::path(
    get,
    path = "/api/v1/contract-templates/{id}",
    tag = "contracts",
    description = "One contract template of the caller's center. A template outside the center answers CONTRACT_TEMPLATE_NOT_FOUND. Staff only. Requires permission contracts:read.",
    params(("id" = String, Path, description = "Contract template id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Contract template", body = Envelope<ContractTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_contract_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<ContractTemplate>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:read", &STAFF_ROLES).await?;
    Ok(Envelope::ok(
        load_template(&state, &center_id, &template_id).await?,
    ))
}

/// `PUT /api/v1/contract-templates/{id}` — full update.
#[utoipa::path(
    put,
    path = "/api/v1/contract-templates/{id}",
    tag = "contracts",
    description = "Fully update a contract template, including the isActive switch (deactivating stops new contracts from the template immediately). The code cannot change. Editing a template never rewrites contracts already issued from it: their content snapshot and SHA-256 digest are frozen at issue time. Requires permission contracts:update (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Contract template id (UUID)")),
    request_body = ContractTemplateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Updated contract template", body = Envelope<ContractTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn update_contract_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
    Json(body): Json<ContractTemplateRequest>,
) -> Result<Json<Envelope<ContractTemplate>>, ApiError> {
    let (caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:update", &MANAGE_ROLES).await?;
    let current = load_template(&state, &center_id, &template_id).await?;
    let terms = validate_template(&body, Some(&current.code))?;
    let mut tx = state.pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE contract_templates \
         SET name = $3, contract_type = $4, title = $5, \
             body_content = $6, is_active = $7, \
             updated_at = now(), updated_by = $8::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&template_id)
    .bind(&center_id)
    .bind(&terms.name)
    .bind(&terms.contract_type)
    .bind(&terms.title)
    .bind(&terms.body_content)
    .bind(terms.is_active)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(template_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract_template.updated",
        "contract_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_template(&state, &center_id, &template_id).await?,
    ))
}

/// `DELETE /api/v1/contract-templates/{id}` — soft delete.
#[utoipa::path(
    delete,
    path = "/api/v1/contract-templates/{id}",
    tag = "contracts",
    description = "Soft-delete a contract template: it disappears from lists and can no longer create contracts, its code can be created again, and contracts already created from it keep their copied title, type and frozen snapshot. Requires permission contracts:delete (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Contract template id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted contract template", body = Envelope<ContractTemplate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_contract_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(template_id): Path<String>,
) -> Result<Json<Envelope<ContractTemplate>>, ApiError> {
    let (caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:delete", &MANAGE_ROLES).await?;
    let current = load_template(&state, &center_id, &template_id).await?;
    let mut tx = state.pool.begin().await?;
    let deleted = sqlx::query(
        "UPDATE contract_templates \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&template_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(template_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract_template.deleted",
        "contract_template",
        &template_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(current))
}

// ---------------------------------------------------------------------
// Endpoints: contracts
// ---------------------------------------------------------------------

/// `GET /api/v1/contracts` — scoped contract list.
#[utoipa::path(
    get,
    path = "/api/v1/contracts",
    tag = "contracts",
    description = "List training contracts in the caller's scope, newest first, paginated page/perPage (default 20, max 100), filtered by status (draft/issued/signed/voided), studentId and free-text q over contract code, title and student name. Staff see the whole center, a student only their own contracts, a parent only linked children's; rows outside scope never appear. Requires permission contracts:read.",
    params(ListContractsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of training contracts", body = Envelope<Vec<Contract>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_contracts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListContractsQuery>,
) -> Result<Json<Envelope<Vec<Contract>>>, ApiError> {
    let (caller, center_id, roles) =
        require_contracts(&state, &headers, "contracts:read", &READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !CONTRACT_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be draft, issued, signed or voided.",
            ));
        }
    }
    let (student_filter, parent_join) =
        read_scope(&roles, caller.user_id(), query.student_id.as_deref())?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = "c.center_id = $1::uuid AND c.deleted_at IS NULL \
         AND ($2::text IS NULL OR c.status = $2) \
         AND ($3::uuid IS NULL OR c.student_id = $3::uuid) \
         AND ($4::text IS NULL \
              OR c.contract_code ILIKE '%' || $4 || '%' \
              OR c.title ILIKE '%' || $4 || '%' \
              OR su.full_name ILIKE '%' || $4 || '%') \
         AND ($5::boolean = false OR EXISTS(SELECT 1 \
              FROM parent_student_links l \
              WHERE l.parent_user_id = $6::uuid \
                AND l.student_user_id = c.student_id \
                AND l.center_id = c.center_id \
                AND l.deleted_at IS NULL))";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {CONTRACT_FROM} WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter.as_deref())
    .bind(search.as_deref())
    .bind(parent_join)
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CONTRACT_COLUMNS} {CONTRACT_FROM} \
         WHERE {scope} \
         ORDER BY c.created_at DESC, c.id DESC \
         LIMIT $7 OFFSET $8"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter.as_deref())
    .bind(search.as_deref())
    .bind(parent_join)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut contracts = Vec::with_capacity(rows.len());
    for row in &rows {
        contracts.push(contract_from_row(row)?);
    }
    Ok(Envelope::paged(contracts, page_meta(page, per_page, total)))
}

/// `POST /api/v1/contracts` — create one draft contract.
#[utoipa::path(
    post,
    path = "/api/v1/contracts",
    tag = "contracts",
    description = "Create a draft training contract for one student of the center from an active template; the title and contract type are copied from the template and the server generates the contract code (HDDT-YYYY-XXXXXX, unique among live contracts of the center). courseId and classId are optional: only classId derives the course from the class, both together require the class to belong to that course (otherwise 422 INVALID_STATE_TRANSITION). An inactive or other-center template answers CONTRACT_TEMPLATE_NOT_FOUND, a student outside the center or without the STUDENT role USER_NOT_FOUND, an unknown course COURSE_NOT_FOUND, an unknown class CLASS_NOT_FOUND. The content snapshot is frozen later, at issue time. Requires permission contracts:create (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateContractRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Created draft contract", body = Envelope<Contract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateContractRequest>,
) -> Result<(StatusCode, Json<Envelope<Contract>>), ApiError> {
    let (caller, center_id, roles) =
        require_contracts(&state, &headers, "contracts:create", &CREATE_ROLES).await?;
    verify_student(&state, &center_id, &caller, &roles, body.student_id.trim()).await?;
    let template = load_template(&state, &center_id, body.template_id.trim()).await?;
    if !template.is_active {
        return Err(template_not_found());
    }
    let course_id = body
        .course_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let class_id = body
        .class_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let mut tx = state.pool.begin().await?;
    // Resolve course/class inside the center; a named class
    // derives its course, and both together must agree.
    let mut resolved_course = course_id.clone();
    if let Some(class) = class_id.as_deref() {
        if uuid::Uuid::parse_str(class).is_err() {
            return Err(class_not_found());
        }
        let class_course: Option<String> = sqlx::query_scalar(
            "SELECT course_id::text FROM classes \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL",
        )
        .bind(class)
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(class_course) = class_course else {
            return Err(class_not_found());
        };
        match &resolved_course {
            None => resolved_course = Some(class_course),
            Some(named) if *named != class_course => {
                return Err(invalid_transition(
                    "The named class does not belong to the named course.",
                ));
            }
            Some(_) => {}
        }
    }
    if let Some(course) = resolved_course.as_deref() {
        if uuid::Uuid::parse_str(course).is_err() {
            return Err(course_not_found());
        }
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM courses \
               WHERE id = $1::uuid AND center_id = $2::uuid \
                 AND deleted_at IS NULL)",
        )
        .bind(course)
        .bind(&center_id)
        .fetch_one(&mut *tx)
        .await?;
        if !known {
            return Err(course_not_found());
        }
    }
    let year: i32 = sqlx::query_scalar("SELECT extract(year FROM now())::int")
        .fetch_one(&mut *tx)
        .await?;
    // Server-generated code; retry a few times on the
    // (astronomically unlikely) live-code collision.
    let mut contract_id: Option<String> = None;
    for _ in 0..5 {
        let suffix: String = uuid::Uuid::new_v4()
            .simple()
            .to_string()
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase();
        let contract_code = format!("HDDT-{year}-{suffix}");
        let inserted = sqlx::query_scalar(
            "INSERT INTO contracts \
                 (center_id, contract_code, template_id, student_id, \
                  course_id, class_id, contract_type, title, \
                  created_by, updated_by) \
             VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5::uuid, \
                     $6::uuid, $7, $8, $9::uuid, $9::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&contract_code)
        .bind(&template.id)
        .bind(body.student_id.trim())
        .bind(resolved_course.as_deref())
        .bind(class_id.as_deref())
        .bind(&template.contract_type)
        .bind(&template.title)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await;
        match inserted {
            Ok(id) => {
                contract_id = Some(id);
                break;
            }
            Err(sqlx::Error::Database(db)) if db.code().as_deref() == Some("23505") => {}
            Err(error) => return Err(error.into()),
        }
    }
    let Some(contract_id) = contract_id else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CONTRACT_CODE_ALREADY_EXISTS",
            "Could not generate a unique contract code; please retry.",
        ));
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract.created",
        "contract",
        &contract_id,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(load_contract(&state, &center_id, &contract_id).await?),
    ))
}

/// `GET /api/v1/contracts/{id}` — one contract in scope.
#[utoipa::path(
    get,
    path = "/api/v1/contracts/{id}",
    tag = "contracts",
    description = "One training contract in the caller's scope (staff whole center, student own, parent linked child), including the frozen content snapshot and SHA-256 digest once issued. Outside scope answers CONTRACT_NOT_FOUND. Requires permission contracts:read.",
    params(("id" = String, Path, description = "Contract id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Training contract", body = Envelope<Contract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(contract_id): Path<String>,
) -> Result<Json<Envelope<Contract>>, ApiError> {
    let (caller, center_id, roles) =
        require_contracts(&state, &headers, "contracts:read", &READ_ROLES).await?;
    let contract = load_contract(&state, &center_id, &contract_id).await?;
    ensure_contract_visible(&state, &center_id, &caller, &roles, &contract).await?;
    Ok(Envelope::ok(contract))
}

/// Locks one live contract row of the center for a status
/// transition and returns its current status.
async fn lock_contract_status(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    contract_id: &str,
) -> Result<String, ApiError> {
    if uuid::Uuid::parse_str(contract_id).is_err() {
        return Err(contract_not_found());
    }
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM contracts \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(contract_id)
    .bind(center_id)
    .fetch_optional(&mut **tx)
    .await?;
    status.ok_or_else(contract_not_found)
}

/// `POST /api/v1/contracts/{id}/issue` — freeze and issue.
#[utoipa::path(
    post,
    path = "/api/v1/contracts/{id}/issue",
    tag = "contracts",
    description = "Issue a draft contract: render the template placeholders (student, course, class, center, contract code) into an immutable content snapshot, store its SHA-256 hex digest and move draft -> issued under a row lock. Later template edits never rewrite the issued snapshot. Issuing a non-draft answers 422 INVALID_STATE_TRANSITION. Requires permission contracts:update (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Contract id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Issued contract with frozen snapshot and digest", body = Envelope<Contract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn issue_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(contract_id): Path<String>,
) -> Result<Json<Envelope<Contract>>, ApiError> {
    let (caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:update", &MANAGE_ROLES).await?;
    let mut tx = state.pool.begin().await?;
    let status = lock_contract_status(&mut tx, &center_id, &contract_id).await?;
    if !can_issue(&status) {
        return Err(invalid_transition("Only a draft contract can be issued."));
    }
    let row = sqlx::query(
        "SELECT t.body_content, c.contract_code, \
             su.full_name AS student_name, co.name AS course_name, \
             cl.name AS class_name, ce.name AS center_name \
         FROM contracts c \
         JOIN contract_templates t ON t.id = c.template_id \
         JOIN users su ON su.id = c.student_id \
         JOIN centers ce ON ce.id = c.center_id \
         LEFT JOIN courses co ON co.id = c.course_id \
         LEFT JOIN classes cl ON cl.id = c.class_id \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid",
    )
    .bind(&contract_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    let body_content: String = row.try_get("body_content")?;
    let contract_code: String = row.try_get("contract_code")?;
    let student_name: String = row.try_get("student_name")?;
    let course_name: Option<String> = row.try_get("course_name")?;
    let class_name: Option<String> = row.try_get("class_name")?;
    let center_name: String = row.try_get("center_name")?;
    let snapshot = render_content(
        &body_content,
        &RenderValues {
            student_name: &student_name,
            course_name: course_name.as_deref(),
            class_name: class_name.as_deref(),
            center_name: &center_name,
            contract_code: &contract_code,
        },
    );
    let digest = content_sha256_hex(&snapshot);
    let updated = sqlx::query(
        "UPDATE contracts \
         SET status = 'issued', content_snapshot = $3, \
             content_sha256 = $4, issued_at = now(), \
             issued_by = $5::uuid, updated_at = now(), \
             updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'draft' AND deleted_at IS NULL",
    )
    .bind(&contract_id)
    .bind(&center_id)
    .bind(&snapshot)
    .bind(&digest)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(invalid_transition("Only a draft contract can be issued."));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract.issued",
        "contract",
        &contract_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_contract(&state, &center_id, &contract_id).await?,
    ))
}

/// `POST /api/v1/contracts/{id}/sign` — sign in the app.
#[utoipa::path(
    post,
    path = "/api/v1/contracts/{id}/sign",
    tag = "contracts",
    description = "Sign an issued contract in the app as the student themself or a linked parent (staff never sign on a student's behalf). The signer must send acceptedTerms=true and type their full name in signerName; the server records the signer, role, typed name, time, client IP and user agent with signatureMethod in_app_confirmation (SMS OTP and CA digital signature wait for a provider decision). Signing is a conditional issued -> signed transition under a row lock: a second attempt answers 409 CONTRACT_ALREADY_SIGNED, signing a draft or voided contract 422 INVALID_STATE_TRANSITION, and a snapshot whose recomputed SHA-256 no longer matches the stored digest 422 CONTRACT_CONTENT_TAMPERED. A contract of another student answers CONTRACT_NOT_FOUND. Requires permission contracts:sign (STUDENT/PARENT).",
    params(("id" = String, Path, description = "Contract id (UUID)")),
    request_body = SignContractRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Signed contract", body = Envelope<Contract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn sign_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    Path(contract_id): Path<String>,
    Json(body): Json<SignContractRequest>,
) -> Result<Json<Envelope<Contract>>, ApiError> {
    let (caller, center_id, roles) =
        require_contracts(&state, &headers, "contracts:sign", &SIGN_ROLES).await?;
    if !body.accepted_terms {
        return Err(ApiError::validation(
            "acceptedTerms must be true to sign the contract.",
        ));
    }
    let signer_name = trimmed_required(
        &body.signer_name,
        2,
        MAX_NAME_CHARS,
        "signerName must be 2-160 characters.",
    )?;
    let contract = load_contract(&state, &center_id, &contract_id).await?;
    ensure_contract_visible(&state, &center_id, &caller, &roles, &contract).await?;
    let signer_role = if has_role(&roles, &["STUDENT"]) && contract.student_id == caller.user_id() {
        "STUDENT"
    } else {
        "PARENT"
    };
    let signer_ip = connect_info.map(|info| info.0 .0.ip().to_string());
    let signer_user_agent = headers
        .get(axum::http::header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(MAX_USER_AGENT_CHARS).collect::<String>());
    let mut tx = state.pool.begin().await?;
    let status = lock_contract_status(&mut tx, &center_id, &contract_id).await?;
    if status == "signed" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CONTRACT_ALREADY_SIGNED",
            "This contract has already been signed.",
        ));
    }
    if !can_sign(&status) {
        return Err(invalid_transition("Only an issued contract can be signed."));
    }
    // Recompute the digest under the row lock: a snapshot
    // that no longer matches its stored hash is refused
    // instead of signed.
    let row = sqlx::query(
        "SELECT content_snapshot, content_sha256 FROM contracts \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&contract_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    let snapshot: Option<String> = row.try_get("content_snapshot")?;
    let stored_digest: Option<String> = row.try_get("content_sha256")?;
    if !hash_matches(snapshot.as_deref(), stored_digest.as_deref()) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CONTRACT_CONTENT_TAMPERED",
            "The contract content no longer matches its stored SHA-256 digest.",
        ));
    }
    let updated = sqlx::query(
        "UPDATE contracts \
         SET status = 'signed', signed_at = now(), \
             signed_by = $3::uuid, signer_role = $4, \
             signer_name = $5, signer_ip = $6, \
             signer_user_agent = $7, \
             signature_method = 'in_app_confirmation', \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'issued' AND deleted_at IS NULL",
    )
    .bind(&contract_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(signer_role)
    .bind(&signer_name)
    .bind(signer_ip.as_deref())
    .bind(signer_user_agent.as_deref())
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "CONTRACT_ALREADY_SIGNED",
            "This contract has already been signed.",
        ));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract.signed",
        "contract",
        &contract_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_contract(&state, &center_id, &contract_id).await?,
    ))
}

/// `POST /api/v1/contracts/{id}/void` — void with a reason.
#[utoipa::path(
    post,
    path = "/api/v1/contracts/{id}/void",
    tag = "contracts",
    description = "Void a draft or issued contract with a reason (1-1000 characters), keeping the row and its frozen snapshot for audit. A signed contract is a legal record and cannot be voided here (422 INVALID_STATE_TRANSITION), and voiding twice answers the same. Requires permission contracts:update (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Contract id (UUID)")),
    request_body = VoidContractRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Voided contract", body = Envelope<Contract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn void_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(contract_id): Path<String>,
    Json(body): Json<VoidContractRequest>,
) -> Result<Json<Envelope<Contract>>, ApiError> {
    let (caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:update", &MANAGE_ROLES).await?;
    let reason = trimmed_required(
        &body.reason,
        1,
        MAX_REASON_CHARS,
        "reason must be 1-1000 characters.",
    )?;
    let mut tx = state.pool.begin().await?;
    let status = lock_contract_status(&mut tx, &center_id, &contract_id).await?;
    if !can_void(&status) {
        return Err(invalid_transition(
            "Only a draft or issued contract can be voided.",
        ));
    }
    let updated = sqlx::query(
        "UPDATE contracts \
         SET status = 'voided', voided_at = now(), \
             voided_by = $3::uuid, void_reason = $4, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status IN ('draft', 'issued') \
           AND deleted_at IS NULL",
    )
    .bind(&contract_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&reason)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(invalid_transition(
            "Only a draft or issued contract can be voided.",
        ));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract.voided",
        "contract",
        &contract_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_contract(&state, &center_id, &contract_id).await?,
    ))
}

/// `DELETE /api/v1/contracts/{id}` — soft-delete a draft.
#[utoipa::path(
    delete,
    path = "/api/v1/contracts/{id}",
    tag = "contracts",
    description = "Soft-delete a draft contract. Issued, signed and voided contracts are records and cannot be deleted (422 INVALID_STATE_TRANSITION); void an issued contract instead. Requires permission contracts:delete (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Contract id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Deleted draft contract", body = Envelope<Contract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(contract_id): Path<String>,
) -> Result<Json<Envelope<Contract>>, ApiError> {
    let (caller, center_id, _roles) =
        require_contracts(&state, &headers, "contracts:delete", &MANAGE_ROLES).await?;
    let current = load_contract(&state, &center_id, &contract_id).await?;
    let mut tx = state.pool.begin().await?;
    let status = lock_contract_status(&mut tx, &center_id, &contract_id).await?;
    if !can_delete(&status) {
        return Err(invalid_transition("Only a draft contract can be deleted."));
    }
    let deleted = sqlx::query(
        "UPDATE contracts \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND status = 'draft' AND deleted_at IS NULL",
    )
    .bind(&contract_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    if deleted.rows_affected() == 0 {
        return Err(invalid_transition("Only a draft contract can be deleted."));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "contract.deleted",
        "contract",
        &contract_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(current))
}

/// `GET /api/v1/contracts/{id}/print` — printable document.
#[utoipa::path(
    get,
    path = "/api/v1/contracts/{id}/print",
    tag = "contracts",
    description = "The printable contract document in the caller's scope: self-contained HTML the browser can print or save as PDF, carrying the frozen snapshot, the signature record once signed, the stored SHA-256 digest and hashVerified recomputed over the snapshot on every read. A draft renders a not-yet-issued notice with hashVerified=false. Binary PDF with an electronic center seal is the later FR-PDF-01 engine. Outside scope answers CONTRACT_NOT_FOUND. Requires permission contracts:read.",
    params(("id" = String, Path, description = "Contract id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Printable contract document", body = Envelope<PrintableContract>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn print_contract(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(contract_id): Path<String>,
) -> Result<Json<Envelope<PrintableContract>>, ApiError> {
    let (caller, center_id, roles) =
        require_contracts(&state, &headers, "contracts:read", &READ_ROLES).await?;
    let contract = load_contract(&state, &center_id, &contract_id).await?;
    ensure_contract_visible(&state, &center_id, &caller, &roles, &contract).await?;
    let center_name: String = sqlx::query_scalar("SELECT name FROM centers WHERE id = $1::uuid")
        .bind(&center_id)
        .fetch_one(&state.pool)
        .await?;
    Ok(Envelope::ok(PrintableContract {
        contract_id: contract.id.clone(),
        contract_code: contract.contract_code.clone(),
        title: contract.title.clone(),
        status: contract.status.clone(),
        content_sha256: contract.content_sha256.clone(),
        hash_verified: hash_matches(
            contract.content_snapshot.as_deref(),
            contract.content_sha256.as_deref(),
        ),
        html_content: render_printable_html(&contract, &center_name),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template_request(body: &str) -> ContractTemplateRequest {
        ContractTemplateRequest {
            code: Some("cam-ket-2026".to_string()),
            name: "Cam kết đào tạo".to_string(),
            contract_type: "TRAINING_COMMITMENT".to_string(),
            title: "Hợp đồng cam kết đào tạo".to_string(),
            body_content: body.to_string(),
            is_active: None,
        }
    }

    #[test]
    fn template_validation_normalizes_code_and_defaults_active() {
        let terms = validate_template(
            &template_request("Học viên {{studentName}} cam kết học tập tại {{centerName}}."),
            None,
        )
        .expect("valid template");
        assert_eq!(terms.code, "CAM-KET-2026");
        assert!(terms.is_active);
    }

    #[test]
    fn template_validation_refuses_unknown_or_unclosed_placeholders() {
        assert!(validate_template(
            &template_request("Điều khoản cho {{guardianName}} của học viên này."),
            None,
        )
        .is_err());
        assert!(validate_template(
            &template_request("Điều khoản cho {{studentName} của học viên này."),
            None,
        )
        .is_err());
    }

    #[test]
    fn template_code_cannot_change_on_update() {
        let mut request = template_request("Nội dung mẫu hợp đồng đủ dài để kiểm tra.");
        request.code = Some("MA-KHAC".to_string());
        assert!(validate_template(&request, Some("CAM-KET-2026")).is_err());
        request.code = None;
        let terms = validate_template(&request, Some("CAM-KET-2026"))
            .expect("omitted code keeps the current one");
        assert_eq!(terms.code, "CAM-KET-2026");
    }

    #[test]
    fn rendering_substitutes_known_placeholders_and_dashes_missing() {
        let rendered = render_content(
            "{{studentName}} học {{courseName}} tại {{ centerName }} ({{contractCode}}), lớp {{className}}.",
            &RenderValues {
                student_name: "Nguyễn Văn A",
                course_name: Some("React cơ bản"),
                class_name: None,
                center_name: "Trung tâm Bá Nin",
                contract_code: "HDDT-2026-8F3K2Q",
            },
        );
        assert_eq!(
            rendered,
            "Nguyễn Văn A học React cơ bản tại Trung tâm Bá Nin (HDDT-2026-8F3K2Q), lớp —."
        );
        assert!(!rendered.contains("{{"));
    }

    #[test]
    fn sha256_digest_is_lowercase_hex_and_detects_tampering() {
        // Well-known SHA-256 of "abc".
        let digest = content_sha256_hex("abc");
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(hash_matches(Some("abc"), Some(&digest)));
        assert!(!hash_matches(Some("abd"), Some(&digest)));
        assert!(!hash_matches(None, Some(&digest)));
        assert!(!hash_matches(Some("abc"), None));
    }

    #[test]
    fn status_transitions_are_one_way() {
        assert!(can_issue("draft"));
        assert!(!can_issue("issued"));
        assert!(can_sign("issued"));
        assert!(!can_sign("draft"));
        assert!(!can_sign("signed"));
        assert!(can_void("draft"));
        assert!(can_void("issued"));
        assert!(!can_void("signed"));
        assert!(!can_void("voided"));
        assert!(can_delete("draft"));
        assert!(!can_delete("issued"));
        assert!(!can_delete("signed"));
    }

    #[test]
    fn printable_html_escapes_snapshot_and_carries_digest() {
        let contract = Contract {
            id: "contract-1".to_string(),
            contract_code: "HDDT-2026-8F3K2Q".to_string(),
            template_id: "template-1".to_string(),
            template_code: "CAM-KET".to_string(),
            template_name: "Cam kết".to_string(),
            student_id: "student-1".to_string(),
            student_name: "Nguyễn <Văn> A".to_string(),
            course_id: None,
            course_code: None,
            course_name: None,
            class_id: None,
            class_code: None,
            class_name: None,
            contract_type: "TRAINING_COMMITMENT".to_string(),
            title: "Hợp đồng cam kết".to_string(),
            status: "signed".to_string(),
            content_snapshot: Some("Điều khoản <script>alert(1)</script>".to_string()),
            content_sha256: Some("a".repeat(64)),
            issued_at: Some("2026-12-17T10:00:00Z".to_string()),
            signed_at: Some("2026-12-17T11:00:00Z".to_string()),
            signed_by_id: Some("student-1".to_string()),
            signer_role: Some("STUDENT".to_string()),
            signer_name: Some("Nguyễn Văn A".to_string()),
            signature_method: Some("in_app_confirmation".to_string()),
            voided_at: None,
            void_reason: None,
            created_at: "2026-12-17T09:00:00Z".to_string(),
            updated_at: "2026-12-17T11:00:00Z".to_string(),
        };
        let html = render_printable_html(&contract, "Trung tâm Bá Nin");
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("HDDT-2026-8F3K2Q"));
        assert!(html.contains(&"a".repeat(64)));
        assert!(html.contains("Xác nhận ký điện tử"));
    }

    #[test]
    fn read_scope_narrows_student_and_parent() {
        let staff = vec!["ACADEMIC_MANAGER".to_string()];
        assert_eq!(
            read_scope(&staff, "staff-1", None).expect("staff scope"),
            (None, false)
        );
        let student = vec!["STUDENT".to_string()];
        assert_eq!(
            read_scope(&student, "student-1", None).expect("student scope"),
            (Some("student-1".to_string()), false)
        );
        assert!(read_scope(&student, "student-1", Some("student-2")).is_err());
        let parent = vec!["PARENT".to_string()];
        assert_eq!(
            read_scope(&parent, "parent-1", None).expect("parent scope"),
            (None, true)
        );
    }
}
