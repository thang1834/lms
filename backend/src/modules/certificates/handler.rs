//! HTTP handlers for digital certificates with public
//! verification (phase 7, issue #11, US-FRP-02).
//!
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER` issue a certificate for
//! a student of one class and may revoke it with a required
//! internal reason; re-issuing after a revocation creates a
//! new row with a fresh code and the revoked row stays
//! history. The certificate code is unique system-wide and
//! never reused, and at most one live (`issued`) certificate
//! exists per (student, course). Anyone can verify a code on
//! `GET /api/v1/verify/{certificateCode}` without signing
//! in; that endpoint returns only the minimal verification
//! fields (student name, course name, center name, issue
//! date, status) and never the revocation reason, the
//! student's email or any internal id.
//!
//! Eligibility is an explicit assumption recorded in the
//! docs for the owner to confirm, because the requirements
//! say only "course completion" (glossary: attendance,
//! scores and capstone depend on the course) without a
//! per-course rule: the student is eligible when their
//! enrollment in the class is `completed` OR their capstone
//! project in the class `passed`. Anything else answers 422
//! `CERTIFICATE_NOT_ELIGIBLE` with `details.missingConditions`
//! naming what is missing. Automatic issuance on completion
//! (the US-FRP-02 wording) is not wired yet: issuance is a
//! manager action in this slice, so a human still checks the
//! result before it becomes publicly verifiable. The PDF
//! certificate with a QR code (FR-PDF-01) is a later slice;
//! the verification path is returned so clients can render
//! the QR target today.
//!
//! Scope mirrors the earlier slices: the caller's
//! `center_id` scopes every authenticated row, platform
//! accounts are refused, and a certificate outside the
//! caller's scope answers the same `CERTIFICATE_NOT_FOUND`
//! as a missing one. RBAC matrix section 3.6:
//! `certificates:issue`/`certificates:revoke` for
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`, `certificates:read` for
//! `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`
//! (whole center), `TEACHER` (own class), `EXAMINER`
//! (council seat on the student's capstone in the class),
//! `STUDENT` (own certificates) and `PARENT` (linked
//! child). The revocation reason is internal: only the
//! oversight roles see it. `TA` and `PLATFORM_ADMIN`
//! receive none of these permissions. Issuance and
//! revocation write audit entries in the same transaction.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center,
};

/// Roles that read certificates; the handler narrows each
/// to its matrix scope (RBAC matrix 3.6).
const READ_ROLES: [&str; 7] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "EXAMINER",
    "STUDENT",
    "PARENT",
];
/// Roles that read every certificate of the center and see
/// the internal revocation reason.
const OVERSIGHT_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that issue and revoke certificates (RBAC 3.6).
const MANAGE_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];

const CERTIFICATE_STATUSES: [&str; 2] = ["issued", "revoked"];

const MAX_CLASSIFICATION_CHARS: usize = 100;
const MAX_REVOKE_REASON_CHARS: usize = 1000;
/// Crockford-style base32 alphabet (no I, L, O, U) for the
/// random suffix of a certificate code: unambiguous when a
/// human reads the code off a printed certificate.
const CODE_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Random suffix length; 10 base32 characters carry 50 bits
/// of entropy, so codes cannot be probed by enumeration.
const CODE_SUFFIX_CHARS: usize = 10;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One certificate as seen inside the center. `revokeReason`
/// is internal and only filled for the oversight roles;
/// everyone else receives `null` even on a revoked row.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Certificate {
    pub id: String,
    /// System-wide unique code, never reused
    /// (for example `CERT-2026-REACT-8F29KQ2M7X`).
    pub certificate_code: String,
    /// Public verification path for this code,
    /// `/verify/{certificateCode}`.
    pub verification_path: String,
    pub center_name: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub course_id: String,
    pub course_code: String,
    pub course_name: String,
    pub student_id: String,
    pub student_name: String,
    pub student_email: String,
    /// `issued` or `revoked`.
    pub status: String,
    /// Optional classification recorded at issuance
    /// (for example `Xuất sắc`, `Giỏi`, `Khá`).
    pub grade_classification: Option<String>,
    pub issued_at: String,
    pub issued_by_id: String,
    pub issued_by_name: String,
    pub revoked_at: Option<String>,
    pub revoked_by_id: Option<String>,
    pub revoked_by_name: Option<String>,
    /// Internal revocation reason; oversight roles only.
    pub revoke_reason: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Minimal public verification result: exactly the fields a
/// third party (for example an employer) needs to confirm a
/// certificate, and nothing internal. A revoked certificate
/// still answers with `status: "revoked"` so the holder of
/// the code learns it is no longer valid, without the
/// internal reason.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PublicCertificateVerification {
    pub certificate_code: String,
    pub student_name: String,
    pub course_name: String,
    pub center_name: String,
    pub issued_at: String,
    /// `issued` or `revoked`.
    pub status: String,
}

/// Issue a certificate for one student of one class. The
/// course is derived from the class; eligibility is checked
/// server-side (completed enrollment or passed capstone).
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct IssueCertificateRequest {
    pub class_id: String,
    pub student_id: String,
    pub grade_classification: Option<String>,
}

/// Revoke a certificate. The reason is required, stored for
/// oversight and audit, and never shown publicly.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RevokeCertificateRequest {
    pub reason: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListCertificatesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub class_id: Option<String>,
    /// `issued` or `revoked`.
    pub status: Option<String>,
    /// Case-insensitive substring over certificate code,
    /// student name and course name.
    pub q: Option<String>,
}

// ---------------------------------------------------------------------
// Pure validation, code generation and eligibility
// ---------------------------------------------------------------------

/// Builds a certificate code `CERT-{year}-{course}-{suffix}`
/// where the course segment is the sanitized course code
/// (upper-case alphanumerics, at most 12 characters) and the
/// suffix maps 10 entropy bytes onto the base32 alphabet
/// (256 is a multiple of 32, so the mapping is unbiased).
fn certificate_code(year: i32, course_code: &str, entropy: &[u8; CODE_SUFFIX_CHARS]) -> String {
    let segment: String = course_code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|ch| ch.to_ascii_uppercase())
        .take(12)
        .collect();
    let segment = if segment.is_empty() {
        "COURSE".to_string()
    } else {
        segment
    };
    let suffix: String = entropy
        .iter()
        .map(|byte| char::from(CODE_ALPHABET[usize::from(byte % 32)]))
        .collect();
    format!("CERT-{year}-{segment}-{suffix}")
}

/// Normalizes a code presented for public verification:
/// trimmed and upper-cased, then shape-checked so malformed
/// input answers the same not-found as an unknown code
/// instead of reaching the database as a free-form string.
fn normalize_certificate_code(raw: &str) -> Option<String> {
    let code = raw.trim().to_ascii_uppercase();
    if !(10..=64).contains(&code.len()) {
        return None;
    }
    if code
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
    {
        Some(code)
    } else {
        None
    }
}

/// Eligibility facts for one (class, student) pair and the
/// conditions still missing. Eligible means a `completed`
/// enrollment OR a `passed` capstone project in the class
/// (the documented assumption in the module docs); the
/// missing list names both routes so the manager sees what
/// would qualify the student.
fn missing_eligibility_conditions(
    enrollment_status: Option<&str>,
    capstone_status: Option<&str>,
) -> Vec<&'static str> {
    if enrollment_status == Some("completed") || capstone_status == Some("passed") {
        return Vec::new();
    }
    let mut missing = Vec::new();
    if enrollment_status != Some("completed") {
        missing.push("completed_enrollment");
    }
    if capstone_status != Some("passed") {
        missing.push("passed_capstone");
    }
    missing
}

fn trimmed_required(raw: &str, max_chars: usize, field: &'static str) -> Result<String, ApiError> {
    let value = raw.trim();
    if value.is_empty() || value.chars().count() > max_chars {
        return Err(ApiError::validation(field));
    }
    Ok(value.to_string())
}

fn trimmed_optional(
    raw: Option<&str>,
    max_chars: usize,
    field: &'static str,
) -> Result<Option<String>, ApiError> {
    match raw.map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) if value.chars().count() <= max_chars => Ok(Some(value.to_string())),
        Some(_) => Err(ApiError::validation(field)),
    }
}

/// How the caller relates to one certificate; decides read
/// scope and whether the internal revocation reason shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CertificateViewer {
    /// `SUPER_ADMIN`/`ACADEMIC_MANAGER`/`CLASS_COORDINATOR`,
    /// whole center.
    Oversight,
    /// Teacher of the certificate's class.
    ClassTeacher,
    /// Council seat on the student's capstone in the class.
    Examiner,
    /// The student the certificate was issued to.
    OwnStudent,
    /// Parent linked to the student.
    LinkedParent,
    None,
}

/// Relation facts for one certificate, loaded by the scope
/// query; the role half is checked in
/// [`certificate_viewer`] so a custom permission grant alone
/// never widens scope.
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent relation facts resolved by the scope query"
)]
struct CertificateRelation {
    class_teacher: bool,
    examiner_assigned: bool,
    own: bool,
    parent_linked: bool,
}

fn certificate_viewer(roles: &[String], relation: &CertificateRelation) -> CertificateViewer {
    if has_role(roles, &OVERSIGHT_ROLES) {
        CertificateViewer::Oversight
    } else if relation.class_teacher && has_role(roles, &["TEACHER"]) {
        CertificateViewer::ClassTeacher
    } else if relation.examiner_assigned && has_role(roles, &["EXAMINER"]) {
        CertificateViewer::Examiner
    } else if relation.own && has_role(roles, &["STUDENT"]) {
        CertificateViewer::OwnStudent
    } else if relation.parent_linked && has_role(roles, &["PARENT"]) {
        CertificateViewer::LinkedParent
    } else {
        CertificateViewer::None
    }
}

/// The revocation reason is internal (error-code catalog:
/// the public page and non-oversight readers never see it).
fn revoke_reason_visible(viewer: CertificateViewer) -> bool {
    viewer == CertificateViewer::Oversight
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn certificate_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "CERTIFICATE_NOT_FOUND",
        "Certificate was not found.",
    )
}

fn class_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "CLASS_NOT_FOUND", "Class not found.")
}

fn user_not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "USER_NOT_FOUND", "User not found.")
}

/// Requires the given permission, a center scope and one of
/// the matrix roles; returns caller, center id and roles.
async fn require_certificates(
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

/// Examiner relation shared by the list scope and the
/// detail scope: a live council seat on the student's
/// capstone project in the certificate's class. The caller
/// placeholder differs per query, so it is substituted.
const EXAMINER_RELATION: &str = "EXISTS(SELECT 1 \
     FROM capstone_council_members m \
     JOIN capstone_projects p ON p.id = m.project_id \
     WHERE p.class_id = cert.class_id \
       AND p.student_id = cert.student_id \
       AND p.center_id = cert.center_id \
       AND p.deleted_at IS NULL \
       AND m.examiner_user_id = $CALLER::uuid \
       AND m.deleted_at IS NULL)";

/// List scope predicate shared by the count and the page
/// queries: $1 center, $2 caller, $3..$7 role flags, $8
/// class, $9 status, $10 search.
fn certificate_list_scope() -> String {
    format!(
        "cert.center_id = $1::uuid AND cert.deleted_at IS NULL \
         AND c.deleted_at IS NULL AND co.deleted_at IS NULL \
         AND ($3 OR ($4 AND c.teacher_id = $2::uuid) \
              OR ($5 AND {}) \
              OR ($6 AND cert.student_id = $2::uuid) \
              OR ($7 AND EXISTS(SELECT 1 \
                    FROM parent_student_links psl \
                    WHERE psl.parent_user_id = $2::uuid \
                      AND psl.student_user_id = cert.student_id \
                      AND psl.center_id = $1::uuid \
                      AND psl.deleted_at IS NULL))) \
         AND ($8::uuid IS NULL OR cert.class_id = $8::uuid) \
         AND ($9::text IS NULL OR cert.status = $9) \
         AND ($10::text IS NULL \
              OR cert.certificate_code ILIKE '%' || $10 || '%' \
              OR su.full_name ILIKE '%' || $10 || '%' \
              OR co.name ILIKE '%' || $10 || '%')",
        EXAMINER_RELATION.replace("$CALLER", "$2")
    )
}

const CERTIFICATE_COLUMNS: &str = "cert.id::text AS id, cert.certificate_code, \
     ce.name AS center_name, \
     cert.class_id::text AS class_id, c.code AS class_code, \
     c.name AS class_name, \
     cert.course_id::text AS course_id, co.code AS course_code, \
     co.name AS course_name, \
     cert.student_id::text AS student_id, \
     su.full_name AS student_name, su.email AS student_email, \
     cert.status, cert.grade_classification, \
     cert.issued_at::text AS issued_at, \
     cert.issued_by::text AS issued_by_id, \
     iu.full_name AS issued_by_name, \
     cert.revoked_at::text AS revoked_at, \
     cert.revoked_by::text AS revoked_by_id, \
     ru.full_name AS revoked_by_name, cert.revoke_reason, \
     cert.created_at::text AS created_at, \
     cert.updated_at::text AS updated_at";

const CERTIFICATE_JOINS: &str = "FROM certificates cert \
     JOIN centers ce ON ce.id = cert.center_id \
     JOIN classes c ON c.id = cert.class_id \
     JOIN courses co ON co.id = cert.course_id \
     JOIN users su ON su.id = cert.student_id \
     JOIN users iu ON iu.id = cert.issued_by \
     LEFT JOIN users ru ON ru.id = cert.revoked_by";

#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the oversight masking flag is the single boolean input"
)]
fn certificate_from_row(
    row: &sqlx::postgres::PgRow,
    show_revoke_reason: bool,
) -> Result<Certificate, ApiError> {
    let certificate_code: String = row.try_get("certificate_code")?;
    Ok(Certificate {
        id: row.try_get("id")?,
        verification_path: format!("/verify/{certificate_code}"),
        certificate_code,
        center_name: row.try_get("center_name")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        student_email: row.try_get("student_email")?,
        status: row.try_get("status")?,
        grade_classification: row.try_get("grade_classification")?,
        issued_at: row.try_get("issued_at")?,
        issued_by_id: row.try_get("issued_by_id")?,
        issued_by_name: row.try_get("issued_by_name")?,
        revoked_at: row.try_get("revoked_at")?,
        revoked_by_id: row.try_get("revoked_by_id")?,
        revoked_by_name: row.try_get("revoked_by_name")?,
        revoke_reason: if show_revoke_reason {
            row.try_get("revoke_reason")?
        } else {
            None
        },
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// One live certificate plus the caller's relation facts.
struct CertificateScope {
    certificate: Certificate,
    relation: CertificateRelation,
}

/// Loads one live certificate of the center. A missing or
/// other-center certificate answers
/// `CERTIFICATE_NOT_FOUND`; callers then decide which
/// viewers their endpoint accepts, answering the same
/// not-found outside it. The revocation reason is masked
/// unless the viewer is oversight, so the row is loaded
/// unmasked and re-masked by the caller through
/// [`CertificateScope::masked`].
async fn load_certificate_scope(
    state: &AppState,
    center_id: &str,
    certificate_id: &str,
    caller: &Authorized,
) -> Result<CertificateScope, ApiError> {
    if uuid::Uuid::parse_str(certificate_id).is_err() {
        return Err(certificate_not_found());
    }
    let examiner = EXAMINER_RELATION.replace("$CALLER", "$3");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CERTIFICATE_COLUMNS}, \
             COALESCE(c.teacher_id = $3::uuid, false) \
                 AS caller_class_teacher, \
             {examiner} AS caller_examiner_assigned, \
             EXISTS(SELECT 1 FROM parent_student_links psl \
               WHERE psl.parent_user_id = $3::uuid \
                 AND psl.student_user_id = cert.student_id \
                 AND psl.center_id = $2::uuid \
                 AND psl.deleted_at IS NULL) \
                 AS caller_parent_linked \
         {CERTIFICATE_JOINS} \
         WHERE cert.id = $1::uuid AND cert.center_id = $2::uuid \
           AND cert.deleted_at IS NULL AND c.deleted_at IS NULL \
           AND co.deleted_at IS NULL"
    )))
    .bind(certificate_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(certificate_not_found());
    };
    let certificate = certificate_from_row(&row, true)?;
    Ok(CertificateScope {
        relation: CertificateRelation {
            class_teacher: row.try_get("caller_class_teacher")?,
            examiner_assigned: row.try_get("caller_examiner_assigned")?,
            own: certificate.student_id == caller.user_id(),
            parent_linked: row.try_get("caller_parent_linked")?,
        },
        certificate,
    })
}

impl CertificateScope {
    /// The certificate with the revocation reason kept only
    /// for oversight viewers.
    fn masked(mut self, viewer: CertificateViewer) -> Certificate {
        if !revoke_reason_visible(viewer) {
            self.certificate.revoke_reason = None;
        }
        self.certificate
    }
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/certificates` — certificates in the
/// caller's matrix scope, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/certificates",
    tag = "certificates",
    description = "List certificates in the caller's scope, newest first, paginated page/perPage (default 20, max 100), filtered by classId, status (issued/revoked) and free-text q over certificate code, student name and course name. SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR see the whole center (including the internal revocation reason), TEACHER their own classes, EXAMINER certificates of students whose capstone council they sat on, STUDENT their own certificates and PARENT a linked child's. Requires permission certificates:read.",
    params(ListCertificatesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of certificates", body = Envelope<Vec<Certificate>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_certificates(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListCertificatesQuery>,
) -> Result<Json<Envelope<Vec<Certificate>>>, ApiError> {
    let (caller, center_id, roles) =
        require_certificates(&state, &headers, "certificates:read", &READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !CERTIFICATE_STATUSES.contains(&status) {
            return Err(ApiError::validation("status must be issued or revoked."));
        }
    }
    let class_id = match query.class_id.as_deref() {
        Some(raw) if uuid::Uuid::parse_str(raw).is_ok() => Some(raw.to_string()),
        Some(_) => {
            return Ok(Envelope::paged(
                Vec::new(),
                page_meta(1, normalize_pagination(query.page, query.per_page).1, 0),
            ));
        }
        None => None,
    };
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let oversight = has_role(&roles, &OVERSIGHT_ROLES);
    let teacher = has_role(&roles, &["TEACHER"]);
    let examiner = has_role(&roles, &["EXAMINER"]);
    let student = has_role(&roles, &["STUDENT"]);
    let parent = has_role(&roles, &["PARENT"]);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let scope = certificate_list_scope();
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) {CERTIFICATE_JOINS} WHERE {scope}"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(oversight)
    .bind(teacher)
    .bind(examiner)
    .bind(student)
    .bind(parent)
    .bind(class_id.as_deref())
    .bind(query.status.as_deref())
    .bind(search.as_deref())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CERTIFICATE_COLUMNS} {CERTIFICATE_JOINS} \
         WHERE {scope} \
         ORDER BY cert.issued_at DESC, cert.id DESC \
         LIMIT $11 OFFSET $12"
    )))
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(oversight)
    .bind(teacher)
    .bind(examiner)
    .bind(student)
    .bind(parent)
    .bind(class_id.as_deref())
    .bind(query.status.as_deref())
    .bind(search.as_deref())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut certificates = Vec::with_capacity(rows.len());
    for row in &rows {
        certificates.push(certificate_from_row(row, oversight)?);
    }
    Ok(Envelope::paged(
        certificates,
        page_meta(page, per_page, total),
    ))
}

/// `POST /api/v1/certificates` — issue one certificate.
#[utoipa::path(
    post,
    path = "/api/v1/certificates",
    tag = "certificates",
    description = "Issue a digital certificate for one student of one class; the course is derived from the class and an optional gradeClassification (at most 100 characters) is recorded as given. Eligibility (documented assumption): the student's enrollment in the class is completed OR their capstone project in the class passed; otherwise 422 CERTIFICATE_NOT_ELIGIBLE with details.missingConditions naming the missing routes plus the current enrollment/capstone status. One live certificate per (student, course): a second answers 409 CERTIFICATE_ALREADY_ISSUED naming the existing code; re-issuing after a revocation creates a new certificate with a fresh, never-reused code. A class outside the center answers CLASS_NOT_FOUND, a cancelled class 422 INVALID_STATE_TRANSITION, a student outside the center or without the STUDENT role USER_NOT_FOUND. Requires permission certificates:issue (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = IssueCertificateRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Issued certificate", body = Envelope<Certificate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn issue_certificate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<IssueCertificateRequest>,
) -> Result<(StatusCode, Json<Envelope<Certificate>>), ApiError> {
    let (caller, center_id, roles) =
        require_certificates(&state, &headers, "certificates:issue", &MANAGE_ROLES).await?;
    let grade_classification = trimmed_optional(
        body.grade_classification.as_deref(),
        MAX_CLASSIFICATION_CHARS,
        "gradeClassification must be at most 100 characters.",
    )?;
    if uuid::Uuid::parse_str(&body.class_id).is_err() {
        return Err(class_not_found());
    }
    if uuid::Uuid::parse_str(&body.student_id).is_err() {
        return Err(user_not_found());
    }
    let mut tx = state.pool.begin().await?;
    // Serialize issuance per student so the eligibility and
    // one-live-certificate checks cannot race a second
    // issuance for another class of the same course; the
    // partial unique indexes remain the database backstop.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("lms-certificate:{}", body.student_id))
        .execute(&mut *tx)
        .await?;
    let class_row = sqlx::query(
        "SELECT c.course_id::text AS course_id, \
             co.code AS course_code, c.status AS class_status, \
             extract(year FROM now())::int AS issue_year \
         FROM classes c \
         JOIN courses co ON co.id = c.course_id \
         WHERE c.id = $1::uuid AND c.center_id = $2::uuid \
           AND c.deleted_at IS NULL AND co.deleted_at IS NULL",
    )
    .bind(&body.class_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(class_row) = class_row else {
        return Err(class_not_found());
    };
    let course_id: String = class_row.try_get("course_id")?;
    let course_code: String = class_row.try_get("course_code")?;
    let class_status: String = class_row.try_get("class_status")?;
    let issue_year: i32 = class_row.try_get("issue_year")?;
    if class_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_STATE_TRANSITION",
            "A cancelled class cannot issue certificates.",
        ));
    }
    let student_known: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users u \
           WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
             AND EXISTS(SELECT 1 FROM user_roles ur \
                   JOIN roles r ON r.id = ur.role_id \
                   WHERE ur.user_id = u.id AND r.code = 'STUDENT'))",
    )
    .bind(&body.student_id)
    .bind(&center_id)
    .fetch_one(&mut *tx)
    .await?;
    if !student_known {
        return Err(user_not_found());
    }
    let enrollment_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM enrollments \
         WHERE class_id = $1::uuid AND student_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(&body.class_id)
    .bind(&body.student_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let capstone_status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM capstone_projects \
         WHERE class_id = $1::uuid AND student_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL \
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(&body.class_id)
    .bind(&body.student_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let missing =
        missing_eligibility_conditions(enrollment_status.as_deref(), capstone_status.as_deref());
    if !missing.is_empty() {
        let mut error = ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CERTIFICATE_NOT_ELIGIBLE",
            "The student is not eligible for a certificate yet.",
        );
        error.details = Some(serde_json::json!({
            "missingConditions": missing,
            "enrollmentStatus": enrollment_status,
            "capstoneStatus": capstone_status,
        }));
        return Err(error);
    }
    let existing_code: Option<String> = sqlx::query_scalar(
        "SELECT certificate_code FROM certificates \
         WHERE student_id = $1::uuid AND course_id = $2::uuid \
           AND status = 'issued' AND deleted_at IS NULL \
         ORDER BY issued_at DESC, id DESC LIMIT 1",
    )
    .bind(&body.student_id)
    .bind(&course_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(existing_code) = existing_code {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "CERTIFICATE_ALREADY_ISSUED",
            "The student already holds a live certificate for this course.",
        );
        error.details = Some(serde_json::json!({
            "certificateCode": existing_code,
        }));
        return Err(error);
    }
    // Fresh code per issuance; the global unique index is
    // the backstop and a collision simply draws again.
    let mut certificate_id: Option<String> = None;
    for _ in 0..5 {
        let entropy = *uuid::Uuid::new_v4().as_bytes();
        let mut suffix_entropy = [0u8; CODE_SUFFIX_CHARS];
        suffix_entropy.copy_from_slice(&entropy[..CODE_SUFFIX_CHARS]);
        let code = certificate_code(issue_year, &course_code, &suffix_entropy);
        let code_taken: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM certificates \
               WHERE certificate_code = $1)",
        )
        .bind(&code)
        .fetch_one(&mut *tx)
        .await?;
        if code_taken {
            continue;
        }
        let inserted: String = sqlx::query_scalar(
            "INSERT INTO certificates \
                 (center_id, class_id, course_id, student_id, \
                  certificate_code, grade_classification, \
                  issued_by, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                     $5, $6, $7::uuid, $7::uuid, $7::uuid) \
             RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&body.class_id)
        .bind(&course_id)
        .bind(&body.student_id)
        .bind(&code)
        .bind(grade_classification.as_deref())
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
        certificate_id = Some(inserted);
        break;
    }
    let Some(certificate_id) = certificate_id else {
        return Err(ApiError::internal());
    };
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "certificate.issued",
        "certificate",
        &certificate_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_certificate_scope(&state, &center_id, &certificate_id, &caller).await?;
    let viewer = certificate_viewer(&roles, &scope.relation);
    Ok((StatusCode::CREATED, Envelope::ok(scope.masked(viewer))))
}

/// `GET /api/v1/certificates/{id}` — one certificate in
/// scope.
#[utoipa::path(
    get,
    path = "/api/v1/certificates/{id}",
    tag = "certificates",
    description = "One certificate in the caller's scope (same scopes as the list). The internal revocation reason is included only for SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR. A certificate outside the caller's scope answers CERTIFICATE_NOT_FOUND. Requires permission certificates:read.",
    params(("id" = String, Path, description = "Certificate id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Certificate", body = Envelope<Certificate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_certificate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(certificate_id): Path<String>,
) -> Result<Json<Envelope<Certificate>>, ApiError> {
    let (caller, center_id, roles) =
        require_certificates(&state, &headers, "certificates:read", &READ_ROLES).await?;
    let scope = load_certificate_scope(&state, &center_id, &certificate_id, &caller).await?;
    let viewer = certificate_viewer(&roles, &scope.relation);
    if viewer == CertificateViewer::None {
        return Err(certificate_not_found());
    }
    Ok(Envelope::ok(scope.masked(viewer)))
}

/// `POST /api/v1/certificates/{id}/revoke` — revoke with a
/// required internal reason.
#[utoipa::path(
    post,
    path = "/api/v1/certificates/{id}/revoke",
    tag = "certificates",
    description = "Revoke an issued certificate with a required internal reason (1-1000 characters) that is stored for oversight and audit and never shown on the public verification page. The public verification of the code then reports status revoked. Revoking an already revoked certificate answers 422 CERTIFICATE_REVOKED; the student can be issued a fresh certificate afterwards, the revoked row stays history. Requires permission certificates:revoke (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Certificate id (UUID)")),
    request_body = RevokeCertificateRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Revoked certificate", body = Envelope<Certificate>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_certificate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(certificate_id): Path<String>,
    Json(body): Json<RevokeCertificateRequest>,
) -> Result<Json<Envelope<Certificate>>, ApiError> {
    let (caller, center_id, roles) =
        require_certificates(&state, &headers, "certificates:revoke", &MANAGE_ROLES).await?;
    let reason = trimmed_required(
        &body.reason,
        MAX_REVOKE_REASON_CHARS,
        "reason must be between 1 and 1000 characters.",
    )?;
    if uuid::Uuid::parse_str(&certificate_id).is_err() {
        return Err(certificate_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let status: Option<String> = sqlx::query_scalar(
        "SELECT status FROM certificates \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&certificate_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(status) = status else {
        return Err(certificate_not_found());
    };
    if status == "revoked" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "CERTIFICATE_REVOKED",
            "This certificate has already been revoked.",
        ));
    }
    sqlx::query(
        "UPDATE certificates \
         SET status = 'revoked', revoked_at = now(), \
             revoked_by = $3::uuid, revoke_reason = $4, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL",
    )
    .bind(&certificate_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .bind(&reason)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "certificate.revoked",
        "certificate",
        &certificate_id,
    )
    .await?;
    tx.commit().await?;
    let scope = load_certificate_scope(&state, &center_id, &certificate_id, &caller).await?;
    let viewer = certificate_viewer(&roles, &scope.relation);
    Ok(Envelope::ok(scope.masked(viewer)))
}

/// `GET /api/v1/verify/{certificateCode}` — public
/// verification, no authentication.
#[utoipa::path(
    get,
    path = "/api/v1/verify/{certificateCode}",
    tag = "certificates",
    description = "Public certificate verification by code, without authentication. Returns only the minimal verification fields (certificate code, student name, course name, center name, issue date, status issued/revoked); a revoked certificate reports its revoked status without the internal reason. An unknown or malformed code answers 404 CERTIFICATE_NOT_FOUND.",
    params(("certificateCode" = String, Path, description = "Certificate code as printed on the certificate")),
    responses((status = 200, description = "Minimal public verification result", body = Envelope<PublicCertificateVerification>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn verify_certificate(
    State(state): State<AppState>,
    Path(certificate_code): Path<String>,
) -> Result<Json<Envelope<PublicCertificateVerification>>, ApiError> {
    let Some(code) = normalize_certificate_code(&certificate_code) else {
        return Err(certificate_not_found());
    };
    // Deliberately no center scoping and no soft-delete
    // filter on class/course: a certificate stays verifiable
    // as history even after the class or course is archived.
    // Only the certificate row itself must be live.
    let row = sqlx::query(
        "SELECT cert.certificate_code, su.full_name AS student_name, \
             co.name AS course_name, ce.name AS center_name, \
             cert.issued_at::text AS issued_at, cert.status \
         FROM certificates cert \
         JOIN users su ON su.id = cert.student_id \
         JOIN courses co ON co.id = cert.course_id \
         JOIN centers ce ON ce.id = cert.center_id \
         WHERE cert.certificate_code = $1 \
           AND cert.deleted_at IS NULL",
    )
    .bind(&code)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(certificate_not_found());
    };
    Ok(Envelope::ok(PublicCertificateVerification {
        certificate_code: row.try_get("certificate_code")?,
        student_name: row.try_get("student_name")?,
        course_name: row.try_get("course_name")?,
        center_name: row.try_get("center_name")?,
        issued_at: row.try_get("issued_at")?,
        status: row.try_get("status")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certificate_code_is_readable_and_deterministic() {
        let entropy = [0u8; CODE_SUFFIX_CHARS];
        assert_eq!(
            certificate_code(2026, "REACT", &entropy),
            "CERT-2026-REACT-0000000000"
        );
        // Course codes are sanitized to upper-case
        // alphanumerics and capped at 12 characters.
        assert_eq!(
            certificate_code(2026, "react-101", &entropy),
            "CERT-2026-REACT101-0000000000"
        );
        assert_eq!(
            certificate_code(2026, "ABCDEFGHIJKLMNOP", &entropy),
            "CERT-2026-ABCDEFGHIJKL-0000000000"
        );
        assert_eq!(
            certificate_code(2026, "---", &entropy),
            "CERT-2026-COURSE-0000000000"
        );
        // Entropy bytes map onto the unambiguous alphabet.
        let varied = [0, 1, 9, 10, 17, 18, 31, 32, 63, 255];
        let code = certificate_code(2026, "REACT", &varied);
        assert_eq!(code, "CERT-2026-REACT-019AHJZ0ZZ");
        assert!(!code.chars().any(|ch| "ILOU".contains(ch)));
    }

    #[test]
    fn presented_codes_normalize_or_answer_not_found() {
        assert_eq!(
            normalize_certificate_code(" cert-2026-react-8f29kq2m7x "),
            Some("CERT-2026-REACT-8F29KQ2M7X".to_string())
        );
        for bad in ["", "short", "CERT 2026 REACT", "CERT/2026/REACT/XXXX"] {
            assert_eq!(normalize_certificate_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn eligibility_needs_completed_enrollment_or_passed_capstone() {
        assert_eq!(
            missing_eligibility_conditions(Some("completed"), None),
            Vec::<&str>::new()
        );
        assert_eq!(
            missing_eligibility_conditions(Some("active"), Some("passed")),
            Vec::<&str>::new()
        );
        assert_eq!(
            missing_eligibility_conditions(None, Some("passed")),
            Vec::<&str>::new()
        );
        assert_eq!(
            missing_eligibility_conditions(Some("active"), Some("revision_required")),
            vec!["completed_enrollment", "passed_capstone"]
        );
        assert_eq!(
            missing_eligibility_conditions(None, None),
            vec!["completed_enrollment", "passed_capstone"]
        );
        assert_eq!(
            missing_eligibility_conditions(Some("withdrawn"), Some("submitted")),
            vec!["completed_enrollment", "passed_capstone"]
        );
    }

    #[test]
    fn viewer_scope_needs_both_role_and_relation() {
        let relation = CertificateRelation {
            class_teacher: true,
            examiner_assigned: true,
            own: true,
            parent_linked: true,
        };
        let roles = |codes: &[&str]| {
            codes
                .iter()
                .map(std::string::ToString::to_string)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            certificate_viewer(&roles(&["SUPER_ADMIN"]), &relation),
            CertificateViewer::Oversight
        );
        assert_eq!(
            certificate_viewer(&roles(&["CLASS_COORDINATOR"]), &relation),
            CertificateViewer::Oversight
        );
        assert_eq!(
            certificate_viewer(&roles(&["TEACHER"]), &relation),
            CertificateViewer::ClassTeacher
        );
        assert_eq!(
            certificate_viewer(&roles(&["EXAMINER"]), &relation),
            CertificateViewer::Examiner
        );
        assert_eq!(
            certificate_viewer(&roles(&["STUDENT"]), &relation),
            CertificateViewer::OwnStudent
        );
        assert_eq!(
            certificate_viewer(&roles(&["PARENT"]), &relation),
            CertificateViewer::LinkedParent
        );
        assert_eq!(
            certificate_viewer(&roles(&["CUSTOM", "TA"]), &relation),
            CertificateViewer::None
        );
        let unrelated = CertificateRelation {
            class_teacher: false,
            examiner_assigned: false,
            own: false,
            parent_linked: false,
        };
        assert_eq!(
            certificate_viewer(
                &roles(&["TEACHER", "EXAMINER", "STUDENT", "PARENT"]),
                &unrelated
            ),
            CertificateViewer::None
        );
    }

    #[test]
    fn revoke_reason_is_oversight_only() {
        assert!(revoke_reason_visible(CertificateViewer::Oversight));
        for viewer in [
            CertificateViewer::ClassTeacher,
            CertificateViewer::Examiner,
            CertificateViewer::OwnStudent,
            CertificateViewer::LinkedParent,
            CertificateViewer::None,
        ] {
            assert!(!revoke_reason_visible(viewer));
        }
    }

    #[test]
    fn revoke_reason_and_classification_are_bounded() {
        assert_eq!(
            trimmed_required("  cấp nhầm học viên  ", MAX_REVOKE_REASON_CHARS, "x")
                .expect("valid reason"),
            "cấp nhầm học viên"
        );
        assert!(trimmed_required("   ", MAX_REVOKE_REASON_CHARS, "x").is_err());
        assert_eq!(
            trimmed_optional(Some(" Giỏi "), MAX_CLASSIFICATION_CHARS, "x")
                .expect("valid classification"),
            Some("Giỏi".to_string())
        );
        assert_eq!(
            trimmed_optional(Some(""), MAX_CLASSIFICATION_CHARS, "x").expect("blank"),
            None
        );
        assert!(trimmed_optional(
            Some(&"x".repeat(MAX_CLASSIFICATION_CHARS + 1)),
            MAX_CLASSIFICATION_CHARS,
            "x"
        )
        .is_err());
    }
}
