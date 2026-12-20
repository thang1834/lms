//! HTTP handlers for standardised data import/export
//! (phase 2, feature 36). Managers export the center's
//! students, classes, enrollments, subjects and courses
//! as CSV that opens directly in Excel, download the
//! matching import template, and import subjects and
//! draft courses from CSV with a dry-run preview and
//! per-row errors. Every export and import run is
//! recorded in `data_exchange_jobs` and audit-logged, so
//! bulk data movement stays traceable.
//!
//! Boundary: the exported file is streamed in the
//! response and never stored (no object storage yet);
//! imports create subjects and draft courses only --
//! student accounts keep their dedicated bulk-import
//! flow with activation codes. No XLSX parsing,
//! scheduled exports or cross-center movement.
//!
//! Assumptions pending the owner's word: the per-run
//! row cap, SUPER_ADMIN/ACADEMIC_MANAGER-only access
//! (exports carry student email addresses), valid import
//! rows still land when sibling rows fail, and imported
//! courses always start as drafts.
//!
//! RBAC: `data-exchange:read` and `data-exchange:import`
//! go to `SUPER_ADMIN` and `ACADEMIC_MANAGER`. Every
//! handler additionally requires a matrix role plus a
//! center scope, so a custom role holding a permission
//! alone and a platform-level account reach nothing.
//! Audit metadata carries dataset and row counts only --
//! never names, email addresses or file contents.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};

/// Roles that may export data and view the job ledger.
const READER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that may import subjects and courses.
const IMPORTER_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Hard cap on rows in one synchronous export or import.
const MAX_ROWS: usize = 10_000;
/// Hard cap on the CSV text accepted by one import.
const MAX_CSV_BYTES: usize = 2 * 1024 * 1024;

/// One exportable/importable dataset definition.
struct Dataset {
    code: &'static str,
    columns: &'static [&'static str],
    importable: bool,
    example: &'static [&'static str],
}

const DATASETS: [Dataset; 5] = [
    Dataset {
        code: "students",
        columns: &["email", "fullName", "status", "createdAt"],
        importable: false,
        example: &["hocvien@example.com", "Nguyen Van A", "active", ""],
    },
    Dataset {
        code: "classes",
        columns: &[
            "code",
            "name",
            "courseCode",
            "campusCode",
            "status",
            "capacity",
            "startDate",
            "endDate",
        ],
        importable: false,
        example: &[
            "LOP-01", "Lop mau", "KHOA-01", "CS1", "planned", "20", "", "",
        ],
    },
    Dataset {
        code: "enrollments",
        columns: &[
            "classCode",
            "studentEmail",
            "studentName",
            "status",
            "enrolledAt",
        ],
        importable: false,
        example: &[
            "LOP-01",
            "hocvien@example.com",
            "Nguyen Van A",
            "active",
            "",
        ],
    },
    Dataset {
        code: "subjects",
        columns: &["code", "name", "description", "status"],
        importable: true,
        example: &["TOAN", "Toan hoc", "", "active"],
    },
    Dataset {
        code: "courses",
        columns: &[
            "code",
            "name",
            "subjectCode",
            "targetAudience",
            "totalSessions",
            "sessionDurationMinutes",
            "tuitionFeeVnd",
            "status",
        ],
        importable: true,
        example: &[
            "TOAN-01",
            "Toan co ban",
            "TOAN",
            "all",
            "12",
            "90",
            "0",
            "draft",
        ],
    },
];

fn dataset(code: &str) -> Option<&'static Dataset> {
    DATASETS.iter().find(|item| item.code == code)
}

/// Escapes one CSV cell. Cells starting with a formula
/// trigger are prefixed with an apostrophe so a student
/// name can never become a spreadsheet formula.
fn csv_cell(value: &str) -> String {
    let guarded = if value.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{value}")
    } else {
        value.to_string()
    };
    if guarded.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", guarded.replace('"', "\"\""))
    } else {
        guarded
    }
}

/// Renders rows as an Excel-friendly CSV document: UTF-8
/// BOM so Vietnamese text opens correctly, CRLF lines.
fn render_csv(columns: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = String::from("\u{feff}");
    out.push_str(
        &columns
            .iter()
            .map(|column| csv_cell(column))
            .collect::<Vec<_>>()
            .join(","),
    );
    out.push_str("\r\n");
    for row in rows {
        out.push_str(
            &row.iter()
                .map(|cell| csv_cell(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    out
}

/// Parses CSV text (quoted cells, embedded commas and
/// newlines, CRLF or LF, optional BOM). Returns rows of
/// trimmed cells; blank lines are skipped.
fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, ApiError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut chars = text.chars().peekable();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    in_quotes = false;
                }
            } else {
                cell.push(ch);
            }
        } else {
            match ch {
                '"' if cell.is_empty() => in_quotes = true,
                ',' => {
                    row.push(cell.trim().to_string());
                    cell = String::new();
                }
                '\n' => {
                    row.push(cell.trim().to_string());
                    cell = String::new();
                    if row.iter().any(|value| !value.is_empty()) {
                        rows.push(row);
                    }
                    row = Vec::new();
                }
                '\r' => {}
                _ => cell.push(ch),
            }
        }
    }
    if in_quotes {
        return Err(ApiError::validation("csv has an unterminated quoted cell."));
    }
    row.push(cell.trim().to_string());
    if row.iter().any(|value| !value.is_empty()) {
        rows.push(row);
    }
    Ok(rows)
}

/// Normalises a master-data code the same way the
/// catalog handlers do: trimmed and upper-cased.
fn normalize_code(raw: &str) -> String {
    raw.trim().to_uppercase()
}

fn valid_code(code: &str) -> bool {
    !code.is_empty()
        && code.chars().count() <= 20
        && code
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One dataset in the data-exchange catalog.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DatasetInfo {
    pub code: String,
    pub columns: Vec<String>,
    pub importable: bool,
    pub max_rows: usize,
}

/// Import subjects or draft courses from CSV text. The
/// first row must be the template header. With `dryRun`
/// nothing is created; the same per-row results come
/// back so the file can be fixed before it lands.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    /// `subjects` or `courses`.
    pub dataset: String,
    /// Whole CSV document as text (max 2 MiB, 10000 rows).
    pub csv: String,
    /// Preview only; defaults to false.
    pub dry_run: Option<bool>,
}

/// Outcome of one import data row (1-based, header
/// excluded).
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportRowResult {
    pub row: usize,
    pub code: String,
    /// `created`, `would_create` (dry run) or `error`.
    pub status: String,
    /// Stable machine-readable reason when `error`.
    pub error_code: Option<String>,
}

/// Summary of one import run.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub job_id: String,
    pub dataset: String,
    pub dry_run: bool,
    pub total_rows: usize,
    pub succeeded_rows: usize,
    pub failed_rows: usize,
    pub results: Vec<ImportRowResult>,
}

/// One recorded export/import run.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct DataExchangeJob {
    pub id: String,
    /// `export` or `import`.
    pub kind: String,
    pub dataset: String,
    pub dry_run: bool,
    pub total_rows: i32,
    pub succeeded_rows: i32,
    pub failed_rows: i32,
    pub truncated: bool,
    pub created_at: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListJobsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// Optional `export`/`import` filter.
    pub kind: Option<String>,
    /// Optional dataset filter.
    pub dataset: Option<String>,
}

// ---------------------------------------------------------------------
// Authorization and audit helpers
// ---------------------------------------------------------------------

struct Caller {
    authorized: Authorized,
    center_id: String,
}

fn permission_denied() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "PERMISSION_DENIED",
        "You do not have permission to perform this action.",
    )
}

/// Permission plus matrix role plus center scope: the
/// permission alone (custom role) reaches nothing.
async fn authorize(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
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
        .any(|role| allowed_roles.contains(&role.as_str()))
    {
        return Err(permission_denied());
    }
    Ok(Caller {
        authorized,
        center_id,
    })
}

/// Records one job row plus its audit entry in the
/// caller's transaction. Metadata carries dataset and
/// counts only.
/// One job-ledger entry to record.
struct JobRecord<'a> {
    kind: &'a str,
    dataset_code: &'a str,
    dry_run: bool,
    total_rows: usize,
    succeeded_rows: usize,
    failed_rows: usize,
    truncated: bool,
}

async fn record_job_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    record: JobRecord<'_>,
) -> Result<String, ApiError> {
    let JobRecord {
        kind,
        dataset_code,
        dry_run,
        total_rows,
        succeeded_rows,
        failed_rows,
        truncated,
    } = record;
    let job_id = sqlx::query_scalar::<_, String>(
        "INSERT INTO data_exchange_jobs \
             (center_id, kind, dataset, dry_run, total_rows, \
              succeeded_rows, failed_rows, truncated, created_by) \
         VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&caller.center_id)
    .bind(kind)
    .bind(dataset_code)
    .bind(dry_run)
    .bind(i32::try_from(total_rows).unwrap_or(i32::MAX))
    .bind(i32::try_from(succeeded_rows).unwrap_or(i32::MAX))
    .bind(i32::try_from(failed_rows).unwrap_or(i32::MAX))
    .bind(truncated)
    .bind(caller.authorized.user_id())
    .fetch_one(&mut **tx)
    .await?;
    let metadata = serde_json::json!({
        "dataset": dataset_code,
        "dryRun": dry_run,
        "totalRows": total_rows,
        "succeededRows": succeeded_rows,
        "failedRows": failed_rows,
        "truncated": truncated,
    });
    sqlx::query(
        "INSERT INTO audit_logs \
             (center_id, actor_user_id, action, entity, entity_id, metadata) \
         VALUES ($1::uuid, $2::uuid, $3, 'data_exchange_job', $4, $5::jsonb)",
    )
    .bind(&caller.center_id)
    .bind(caller.authorized.user_id())
    .bind(format!("data_exchange.{kind}"))
    .bind(&job_id)
    .bind(metadata.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(job_id)
}

fn dataset_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "DATA_EXCHANGE_DATASET_NOT_FOUND",
        "The requested dataset does not exist.",
    )
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

/// `GET /api/v1/admin/data-exchange/datasets` — the
/// export/import catalog with columns and limits.
#[utoipa::path(
    get,
    path = "/api/v1/admin/data-exchange/datasets",
    tag = "data-exchange",
    description = "List the standardised import/export datasets (feature 36) with their CSV columns, whether each accepts imports, and the per-run row cap. Requires permission data-exchange:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    responses((status = 200, description = "Dataset catalog", body = Envelope<Vec<DatasetInfo>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_datasets(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<Vec<DatasetInfo>>>, ApiError> {
    authorize(&state, &headers, "data-exchange:read", &READER_ROLES).await?;
    Ok(Envelope::ok(
        DATASETS
            .iter()
            .map(|item| DatasetInfo {
                code: item.code.to_string(),
                columns: item.columns.iter().map(|c| (*c).to_string()).collect(),
                importable: item.importable,
                max_rows: MAX_ROWS,
            })
            .collect(),
    ))
}

/// Export query per dataset; every column is rendered as
/// text so one row shape serves all datasets.
fn export_sql(code: &str) -> Option<&'static str> {
    Some(match code {
        "students" => {
            "SELECT u.email, u.full_name, u.status, u.created_at::text \
             FROM users u \
             JOIN user_roles ur ON ur.user_id = u.id \
             JOIN roles r ON r.id = ur.role_id AND r.code = 'STUDENT' \
             WHERE u.center_id = $1::uuid \
             ORDER BY u.full_name, u.email LIMIT $2"
        }
        "classes" => {
            "SELECT c.code, c.name, co.code, ca.code, c.status, \
                    c.capacity::text, c.start_date::text, \
                    COALESCE(c.end_date::text, '') \
             FROM classes c \
             JOIN courses co ON co.id = c.course_id \
             JOIN campuses ca ON ca.id = c.campus_id \
             WHERE c.center_id = $1::uuid AND c.deleted_at IS NULL \
             ORDER BY c.code LIMIT $2"
        }
        "enrollments" => {
            "SELECT c.code, u.email, u.full_name, e.status, e.enrolled_at::text \
             FROM enrollments e \
             JOIN classes c ON c.id = e.class_id \
             JOIN users u ON u.id = e.student_id \
             WHERE e.center_id = $1::uuid AND e.deleted_at IS NULL \
             ORDER BY c.code, u.full_name LIMIT $2"
        }
        "subjects" => {
            "SELECT code, name, COALESCE(description, ''), status \
             FROM subjects \
             WHERE center_id = $1::uuid AND deleted_at IS NULL \
             ORDER BY code LIMIT $2"
        }
        "courses" => {
            "SELECT co.code, co.name, s.code, co.target_audience, \
                    co.total_sessions::text, \
                    co.session_duration_minutes::text, \
                    co.tuition_fee_vnd::text, co.status \
             FROM courses co \
             JOIN subjects s ON s.id = co.subject_id \
             WHERE co.center_id = $1::uuid AND co.deleted_at IS NULL \
             ORDER BY co.code LIMIT $2"
        }
        _ => return None,
    })
}

fn csv_response(filename: &str, body: String, rows: usize, truncated: &str) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/csv; charset=utf-8")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .header("x-data-exchange-rows", rows.to_string())
        .header("x-data-exchange-truncated", truncated)
        .body(axum::body::Body::from(body))
        .unwrap_or_else(|_| Response::new(axum::body::Body::empty()))
}

/// `GET /api/v1/admin/data-exchange/datasets/{dataset}/export`
/// — one dataset of the caller's center as CSV.
#[utoipa::path(
    get,
    path = "/api/v1/admin/data-exchange/datasets/{dataset}/export",
    tag = "data-exchange",
    description = "Export one dataset (students/classes/enrollments/subjects/courses) of the caller's center as an Excel-friendly CSV download, capped at 10000 rows with x-data-exchange-rows/x-data-exchange-truncated headers. The run is recorded in the job ledger and audit-logged. Requires permission data-exchange:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("dataset" = String, Path, description = "Dataset code")),
    responses((status = 200, description = "CSV document (UTF-8 with BOM)", content_type = "text/csv", body = String), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn export_dataset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(dataset_code): Path<String>,
) -> Result<Response, ApiError> {
    let caller = authorize(&state, &headers, "data-exchange:read", &READER_ROLES).await?;
    let item = dataset(&dataset_code).ok_or_else(dataset_not_found)?;
    let sql = export_sql(item.code).ok_or_else(dataset_not_found)?;
    let rows = sqlx::query(sql)
        .bind(&caller.center_id)
        .bind(i64::try_from(MAX_ROWS + 1).unwrap_or(i64::MAX))
        .fetch_all(&state.pool)
        .await?;
    let truncated = rows.len() > MAX_ROWS;
    let mut cells: Vec<Vec<String>> = Vec::new();
    for row in rows.iter().take(MAX_ROWS) {
        let mut line = Vec::with_capacity(item.columns.len());
        for index in 0..item.columns.len() {
            line.push(row.try_get::<Option<String>, _>(index)?.unwrap_or_default());
        }
        cells.push(line);
    }
    let exported = cells.len();
    // Record before streaming so a failed ledger write
    // fails the download (no untraceable bulk copy).
    let mut tx = state.pool.begin().await?;
    record_job_tx(
        &mut tx,
        &caller,
        JobRecord {
            kind: "export",
            dataset_code: item.code,
            dry_run: false,
            total_rows: exported,
            succeeded_rows: exported,
            failed_rows: 0,
            truncated,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(csv_response(
        &format!("{}.csv", item.code),
        render_csv(item.columns, &cells),
        exported,
        if truncated { "true" } else { "false" },
    ))
}

/// `GET /api/v1/admin/data-exchange/datasets/{dataset}/template`
/// — header plus one example row.
#[utoipa::path(
    get,
    path = "/api/v1/admin/data-exchange/datasets/{dataset}/template",
    tag = "data-exchange",
    description = "Download the CSV import template (header plus one example row) for one dataset. Requires permission data-exchange:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("dataset" = String, Path, description = "Dataset code")),
    responses((status = 200, description = "CSV template (UTF-8 with BOM)", content_type = "text/csv", body = String), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn download_template(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(dataset_code): Path<String>,
) -> Result<Response, ApiError> {
    authorize(&state, &headers, "data-exchange:read", &READER_ROLES).await?;
    let item = dataset(&dataset_code).ok_or_else(dataset_not_found)?;
    let example: Vec<String> = item.example.iter().map(|c| (*c).to_string()).collect();
    Ok(csv_response(
        &format!("{}-template.csv", item.code),
        render_csv(item.columns, &[example]),
        1,
        "false",
    ))
}

/// One validated import row ready to insert.
enum ImportRow {
    Subject {
        code: String,
        name: String,
        description: Option<String>,
    },
    Course {
        code: String,
        name: String,
        subject_code: String,
        target_audience: String,
        total_sessions: i32,
        session_duration_minutes: i32,
        tuition_fee_vnd: i64,
    },
}

fn cell(row: &[String], index: usize) -> &str {
    row.get(index).map_or("", String::as_str)
}

fn parse_subject_row(row: &[String]) -> Result<ImportRow, &'static str> {
    let code = normalize_code(cell(row, 0));
    if !valid_code(&code) {
        return Err("INVALID_CODE");
    }
    let name = cell(row, 1).trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err("INVALID_NAME");
    }
    let description = cell(row, 2).trim();
    if description.chars().count() > 2000 {
        return Err("INVALID_DESCRIPTION");
    }
    Ok(ImportRow::Subject {
        code,
        name: name.to_string(),
        description: (!description.is_empty()).then(|| description.to_string()),
    })
}

fn parse_course_row(row: &[String]) -> Result<ImportRow, &'static str> {
    let code = normalize_code(cell(row, 0));
    if !valid_code(&code) {
        return Err("INVALID_CODE");
    }
    let name = cell(row, 1).trim();
    if name.is_empty() || name.chars().count() > 200 {
        return Err("INVALID_NAME");
    }
    let subject_code = normalize_code(cell(row, 2));
    if !valid_code(&subject_code) {
        return Err("INVALID_SUBJECT_CODE");
    }
    let audience_raw = cell(row, 3).trim();
    let target_audience = if audience_raw.is_empty() {
        "all"
    } else {
        audience_raw
    };
    if !matches!(
        target_audience,
        "children" | "students" | "working_learners" | "all"
    ) {
        return Err("INVALID_TARGET_AUDIENCE");
    }
    let total_sessions: i32 = cell(row, 4).trim().parse().unwrap_or(0);
    if !(1..=500).contains(&total_sessions) {
        return Err("INVALID_TOTAL_SESSIONS");
    }
    let duration_raw = cell(row, 5).trim();
    let session_duration_minutes: i32 = if duration_raw.is_empty() {
        90
    } else {
        duration_raw.parse().unwrap_or(0)
    };
    if !(15..=480).contains(&session_duration_minutes) {
        return Err("INVALID_SESSION_DURATION");
    }
    let tuition_raw = cell(row, 6).trim();
    let tuition_fee_vnd: i64 = if tuition_raw.is_empty() {
        0
    } else {
        tuition_raw.parse().unwrap_or(-1)
    };
    if !(0..=1_000_000_000_000).contains(&tuition_fee_vnd) {
        return Err("INVALID_TUITION_FEE");
    }
    Ok(ImportRow::Course {
        code,
        name: name.to_string(),
        subject_code,
        target_audience: target_audience.to_string(),
        total_sessions,
        session_duration_minutes,
        tuition_fee_vnd,
    })
}

/// `POST /api/v1/admin/data-exchange/imports` — import
/// subjects or draft courses from CSV text.
#[utoipa::path(
    post,
    path = "/api/v1/admin/data-exchange/imports",
    tag = "data-exchange",
    description = "Import subjects or draft courses from CSV text (feature 36): the first row must match the template header, at most 10000 data rows and 2 MiB. Each row is validated independently; valid rows land even when siblings fail, duplicates inside the file or against live codes answer per-row CODE_ALREADY_EXISTS, and dryRun previews without writing. Imported courses always start as drafts. The run is recorded in the job ledger and audit-logged. Requires permission data-exchange:import (SUPER_ADMIN/ACADEMIC_MANAGER).",
    request_body = ImportRequest,
    responses((status = 200, description = "Per-row import results", body = Envelope<ImportResult>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn import_dataset(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<ImportRequest>,
) -> Result<Json<Envelope<ImportResult>>, ApiError> {
    let caller = authorize(&state, &headers, "data-exchange:import", &IMPORTER_ROLES).await?;
    let item = dataset(&request.dataset).ok_or_else(dataset_not_found)?;
    if !item.importable {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "DATA_EXCHANGE_DATASET_NOT_IMPORTABLE",
            "This dataset cannot be imported.",
        ));
    }
    if request.csv.len() > MAX_CSV_BYTES {
        return Err(ApiError::validation("csv exceeds the 2 MiB import limit."));
    }
    let dry_run = request.dry_run.unwrap_or(false);
    let rows = parse_csv(&request.csv)?;
    let (header_row, data_rows) = rows
        .split_first()
        .ok_or_else(|| ApiError::validation("csv must contain a header row."))?;
    let header_matches = header_row.len() >= item.columns.len()
        && item
            .columns
            .iter()
            .zip(header_row.iter())
            .all(|(expected, actual)| expected.eq_ignore_ascii_case(actual.trim()));
    if !header_matches {
        return Err(ApiError::validation(
            "csv header does not match the dataset template.",
        ));
    }
    if data_rows.len() > MAX_ROWS {
        return Err(ApiError::validation(
            "csv exceeds the 10000 row import limit.",
        ));
    }

    // Live codes of the center, for duplicate reporting
    // identical in dry-run and real runs.
    let table = if item.code == "subjects" {
        "subjects"
    } else {
        "courses"
    };
    // `table` comes from the closed dataset list above,
    // never from caller input.
    let existing: HashSet<String> = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(format!(
        "SELECT code FROM {table} WHERE center_id = $1::uuid AND deleted_at IS NULL"
    )))
    .bind(&caller.center_id)
    .fetch_all(&state.pool)
    .await?
    .into_iter()
    .collect();

    let mut seen: HashSet<String> = HashSet::new();
    let mut results: Vec<ImportRowResult> = Vec::with_capacity(data_rows.len());
    let mut accepted: Vec<ImportRow> = Vec::new();
    for (index, row) in data_rows.iter().enumerate() {
        let parsed = if item.code == "subjects" {
            parse_subject_row(row)
        } else {
            parse_course_row(row)
        };
        let (code, status, error_code) = match parsed {
            Err(reason) => (
                normalize_code(cell(row, 0)),
                "error".to_string(),
                Some(reason.to_string()),
            ),
            Ok(import_row) => {
                let code = match &import_row {
                    ImportRow::Subject { code, .. } | ImportRow::Course { code, .. } => {
                        code.clone()
                    }
                };
                if existing.contains(&code) || !seen.insert(code.clone()) {
                    (
                        code,
                        "error".to_string(),
                        Some("CODE_ALREADY_EXISTS".to_string()),
                    )
                } else {
                    accepted.push(import_row);
                    (
                        code,
                        if dry_run {
                            "would_create".to_string()
                        } else {
                            "created".to_string()
                        },
                        None,
                    )
                }
            }
        };
        results.push(ImportRowResult {
            row: index + 1,
            code,
            status,
            error_code,
        });
    }

    let mut tx = state.pool.begin().await?;
    if !dry_run {
        for import_row in &accepted {
            match import_row {
                ImportRow::Subject {
                    code,
                    name,
                    description,
                } => {
                    sqlx::query(
                        "INSERT INTO subjects (center_id, code, name, description) \
                         VALUES ($1::uuid, $2, $3, $4)",
                    )
                    .bind(&caller.center_id)
                    .bind(code)
                    .bind(name)
                    .bind(description)
                    .execute(&mut *tx)
                    .await?;
                }
                ImportRow::Course {
                    code,
                    name,
                    subject_code,
                    target_audience,
                    total_sessions,
                    session_duration_minutes,
                    tuition_fee_vnd,
                } => {
                    // A missing subject fails the whole run
                    // only for that row: mark it and skip.
                    let subject_id = sqlx::query_scalar::<_, String>(
                        "SELECT id::text FROM subjects \
                         WHERE center_id = $1::uuid AND code = $2 \
                           AND deleted_at IS NULL",
                    )
                    .bind(&caller.center_id)
                    .bind(subject_code)
                    .fetch_optional(&mut *tx)
                    .await?;
                    let Some(subject_id) = subject_id else {
                        if let Some(result) = results
                            .iter_mut()
                            .find(|r| &r.code == code && r.status == "created")
                        {
                            result.status = "error".to_string();
                            result.error_code = Some("SUBJECT_NOT_FOUND".to_string());
                        }
                        continue;
                    };
                    sqlx::query(
                        "INSERT INTO courses \
                             (center_id, subject_id, code, name, target_audience, \
                              total_sessions, session_duration_minutes, \
                              tuition_fee_vnd, status) \
                         VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, 'draft')",
                    )
                    .bind(&caller.center_id)
                    .bind(&subject_id)
                    .bind(code)
                    .bind(name)
                    .bind(target_audience)
                    .bind(total_sessions)
                    .bind(session_duration_minutes)
                    .bind(tuition_fee_vnd)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }
    } else if item.code == "courses" {
        // Dry run must surface missing subjects too.
        for result in results.iter_mut().filter(|r| r.status == "would_create") {
            let subject_code = data_rows
                .get(result.row - 1)
                .map_or_else(String::new, |row| normalize_code(cell(row, 2)));
            let exists = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM subjects \
                 WHERE center_id = $1::uuid AND code = $2 AND deleted_at IS NULL)",
            )
            .bind(&caller.center_id)
            .bind(&subject_code)
            .fetch_one(&state.pool)
            .await?;
            if !exists {
                result.status = "error".to_string();
                result.error_code = Some("SUBJECT_NOT_FOUND".to_string());
            }
        }
    }

    let succeeded = results.iter().filter(|r| r.status != "error").count();
    let failed = results.len() - succeeded;
    let job_id = record_job_tx(
        &mut tx,
        &caller,
        JobRecord {
            kind: "import",
            dataset_code: item.code,
            dry_run,
            total_rows: results.len(),
            succeeded_rows: succeeded,
            failed_rows: failed,
            truncated: false,
        },
    )
    .await?;
    tx.commit().await?;

    Ok(Envelope::ok(ImportResult {
        job_id,
        dataset: item.code.to_string(),
        dry_run,
        total_rows: results.len(),
        succeeded_rows: succeeded,
        failed_rows: failed,
        results,
    }))
}

/// `GET /api/v1/admin/data-exchange/jobs` — export/import
/// history of the caller's center, newest first.
#[utoipa::path(
    get,
    path = "/api/v1/admin/data-exchange/jobs",
    tag = "data-exchange",
    description = "List recorded data-exchange export/import runs of the caller's center, newest first, optionally filtered by kind and dataset. Requires permission data-exchange:read (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(ListJobsQuery),
    responses((status = 200, description = "Job history page", body = Envelope<Vec<DataExchangeJob>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListJobsQuery>,
) -> Result<Json<Envelope<Vec<DataExchangeJob>>>, ApiError> {
    let caller = authorize(&state, &headers, "data-exchange:read", &READER_ROLES).await?;
    if let Some(kind) = &query.kind {
        if !matches!(kind.as_str(), "export" | "import") {
            return Err(ApiError::validation("kind must be export or import."));
        }
    }
    if let Some(code) = &query.dataset {
        if dataset(code).is_none() {
            return Err(dataset_not_found());
        }
    }
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let total = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM data_exchange_jobs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR kind = $2) \
           AND ($3::text IS NULL OR dataset = $3)",
    )
    .bind(&caller.center_id)
    .bind(&query.kind)
    .bind(&query.dataset)
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(
        "SELECT id::text AS id, kind, dataset, dry_run, total_rows, \
                succeeded_rows, failed_rows, truncated, created_at::text AS created_at \
         FROM data_exchange_jobs \
         WHERE center_id = $1::uuid AND deleted_at IS NULL \
           AND ($2::text IS NULL OR kind = $2) \
           AND ($3::text IS NULL OR dataset = $3) \
         ORDER BY created_at DESC, id DESC LIMIT $4 OFFSET $5",
    )
    .bind(&caller.center_id)
    .bind(&query.kind)
    .bind(&query.dataset)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let jobs = rows
        .iter()
        .map(|row| {
            Ok(DataExchangeJob {
                id: row.try_get("id")?,
                kind: row.try_get("kind")?,
                dataset: row.try_get("dataset")?,
                dry_run: row.try_get("dry_run")?,
                total_rows: row.try_get("total_rows")?,
                succeeded_rows: row.try_get("succeeded_rows")?,
                failed_rows: row.try_get("failed_rows")?,
                truncated: row.try_get("truncated")?,
                created_at: row.try_get("created_at")?,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Envelope::paged(jobs, page_meta(page, per_page, total)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_round_trip_with_quotes_and_vietnamese() {
        let rendered = render_csv(
            &["code", "name"],
            &[vec!["TOAN".into(), "Toán, \"cơ bản\"".into()]],
        );
        assert!(rendered.starts_with('\u{feff}'));
        let parsed = parse_csv(&rendered).expect("parse rendered csv");
        assert_eq!(parsed[0], vec!["code", "name"]);
        assert_eq!(parsed[1], vec!["TOAN", "Toán, \"cơ bản\""]);
    }

    #[test]
    fn csv_cells_neutralise_formula_injection() {
        assert_eq!(csv_cell("=SUM(A1:A2)"), "'=SUM(A1:A2)");
        assert_eq!(csv_cell("@cmd"), "'@cmd");
        assert_eq!(csv_cell("plain"), "plain");
    }

    #[test]
    fn parse_csv_rejects_unterminated_quote_and_skips_blank_lines() {
        assert!(parse_csv("code,name\n\"TOAN").is_err());
        let rows = parse_csv("code,name\r\n\r\nTOAN,Toan\r\n").expect("parse");
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn subject_and_course_row_validation() {
        assert!(parse_subject_row(&["toan".into(), "Toan".into()]).is_ok());
        assert!(matches!(
            parse_subject_row(&[String::new(), "Toan".into()]),
            Err("INVALID_CODE")
        ));
        assert!(parse_course_row(&[
            "TOAN-01".into(),
            "Toan".into(),
            "TOAN".into(),
            String::new(),
            "12".into(),
            String::new(),
            String::new(),
        ])
        .is_ok());
        assert!(matches!(
            parse_course_row(&[
                "TOAN-01".into(),
                "Toan".into(),
                "TOAN".into(),
                "all".into(),
                "0".into(),
            ]),
            Err("INVALID_TOTAL_SESSIONS")
        ));
    }
}
