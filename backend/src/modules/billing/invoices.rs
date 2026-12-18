//! Tuition invoices, installment debt and payment receipts
//! (phase 8, features 33/34, issue #12, migration 0069).
//!
//! Finance staff issue an invoice for one student, either
//! standalone (the staff member states the total, e.g.
//! tuition collected at the front desk) or from a course
//! order (the server takes the order's final amount
//! snapshot; a client-sent total is ignored then, and one
//! live invoice per order stops double billing). The total
//! is split server-side into 1..24 installments in integer
//! VND with the remainder on the last installment, each
//! with its own due date. Recording a collection is a
//! manual staff action after the money arrived (cash, bank
//! transfer or `VietQR` reference): every collection writes
//! an immutable receipt with its own code, partial payments
//! are allowed, overpaying an installment is refused, and
//! the paid amounts on the installment and invoice move in
//! the same transaction under row locks. The system never
//! moves money and stores no bank account. Voiding is only
//! possible before any collection (RBAC matrix 3.7);
//! overdue is derived from due dates at read time, never
//! stored.
//!
//! Explicit assumptions pending the owner's decision: no
//! late fee or interest on overdue debt, no e-invoice
//! provider submission yet (feature 34's tax integration is
//! a later slice; this is the in-app invoice/receipt
//! document), no automatic `VietQR` matching for
//! installment collections, and no reminder sending (the
//! debt summary feeds the coordinator reminder flow later).
//! Roles follow RBAC matrix 3.7: `invoices:create`
//! SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR,
//! `invoices:cancel` SUPER_ADMIN/ACADEMIC_MANAGER,
//! `invoices:read` additionally STUDENT (own) and PARENT
//! (linked child); recording a collection reuses
//! `payments:create` narrowed to SUPER_ADMIN and
//! CLASS_COORDINATOR so nobody marks their own debt paid.
//! Platform accounts are refused and anything outside the
//! caller's center or scope answers the same not-found as a
//! missing row.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::billing::handler::{fresh_prefixed_order_code, require_payments};
use crate::modules::teacher::handler::{audit_tx, has_role};

/// Roles that issue invoices (RBAC matrix 3.7,
/// `invoices:create`).
const CREATE_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that void an invoice (`invoices:cancel`).
const CANCEL_ROLES: [&str; 2] = ["SUPER_ADMIN", "ACADEMIC_MANAGER"];
/// Roles that record a collection (`payments:create`
/// narrowed to front-desk collection).
const COLLECT_ROLES: [&str; 2] = ["SUPER_ADMIN", "CLASS_COORDINATOR"];
/// Roles that read every invoice of the center; STUDENT and
/// PARENT are narrowed to own / linked-child rows.
const STAFF_READ_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const READ_ROLES: [&str; 5] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "STUDENT",
    "PARENT",
];
pub(crate) const INVOICE_STATUSES: [&str; 4] = ["unpaid", "partially_paid", "paid", "void"];
const PAYMENT_METHODS: [&str; 3] = ["cash", "bank_transfer", "vietqr"];
const MAX_INSTALLMENTS: i64 = 24;
const MAX_INTERVAL_DAYS: i64 = 366;
const MAX_AMOUNT_VND: i64 = 1_000_000_000_000;
const MAX_TITLE_CHARS: usize = 200;
const MAX_REFERENCE_CHARS: usize = 100;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// Issue an invoice. With `orderId` the server takes the
/// order's final amount and student/course from the order;
/// without it `studentId` and `totalAmountVnd` are required.
/// The installment split and due dates are computed by the
/// server from `installmentCount`, `firstDueDate` and
/// `intervalDays`.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct CreateInvoiceRequest {
    pub student_id: Option<String>,
    pub course_id: Option<String>,
    pub order_id: Option<String>,
    pub title: String,
    pub total_amount_vnd: Option<i64>,
    pub installment_count: i64,
    /// `YYYY-MM-DD` due date of the first installment.
    pub first_due_date: String,
    /// Days between installments (0 only for one
    /// installment).
    pub interval_days: i64,
}

/// Record one manual collection against an installment.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecordInvoicePaymentRequest {
    pub amount_vnd: i64,
    /// `cash`, `bank_transfer` or `vietqr`.
    pub method: String,
    /// Bank transaction reference or cash receipt note.
    pub reference: Option<String>,
}

/// One installment of an invoice; `overdue` is derived from
/// the due date at read time.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceInstallment {
    pub id: String,
    pub sequence: i64,
    pub amount_vnd: i64,
    pub paid_amount_vnd: i64,
    pub remaining_amount_vnd: i64,
    pub due_date: String,
    /// `unpaid`, `partially_paid`, `paid` or `overdue`.
    pub status: String,
}

/// One tuition invoice with its debt figures. The list
/// endpoint returns `installments` empty; the detail
/// endpoint fills it.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct TuitionInvoice {
    pub id: String,
    /// Unique invoice code (`INV...`).
    pub invoice_code: String,
    pub student_id: String,
    pub student_name: String,
    pub course_id: Option<String>,
    pub course_code: Option<String>,
    pub course_name: Option<String>,
    pub order_id: Option<String>,
    pub order_code: Option<String>,
    pub title: String,
    pub total_amount_vnd: i64,
    pub paid_amount_vnd: i64,
    pub remaining_amount_vnd: i64,
    /// `unpaid`, `partially_paid`, `paid` or `void`.
    pub status: String,
    /// Due date of the last installment.
    pub due_date: String,
    pub installment_count: i64,
    pub overdue_installments: i64,
    pub created_at: String,
    pub installments: Vec<InvoiceInstallment>,
}

/// One immutable collection receipt.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub id: String,
    /// Unique receipt code (`RCP...`).
    pub receipt_code: String,
    pub invoice_id: String,
    pub invoice_code: String,
    pub installment_id: String,
    pub student_id: String,
    pub student_name: String,
    pub amount_vnd: i64,
    /// `cash`, `bank_transfer` or `vietqr`.
    pub method: String,
    pub reference: Option<String>,
    pub received_by_name: String,
    pub created_at: String,
}

/// Center debt totals for the coordinator/finance view.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DebtSummary {
    pub total_outstanding_vnd: i64,
    pub overdue_amount_vnd: i64,
    pub overdue_invoices: i64,
    pub unpaid_invoices: i64,
    pub partially_paid_invoices: i64,
    pub paid_invoices: i64,
    pub collected_vnd: i64,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListInvoicesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    /// `unpaid`, `partially_paid`, `paid` or `void`.
    pub status: Option<String>,
    /// Staff only: narrow to one student.
    pub student_id: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct ListReceiptsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub invoice_id: Option<String>,
}

// ---------------------------------------------------------------------
// Pure decision logic (unit-tested without a database)
// ---------------------------------------------------------------------

/// Split `total` into `count` installments in integer VND:
/// equal parts rounded down, the remainder on the last
/// installment, so the parts always sum to the total and
/// every part is at least 1 when `total >= count` (the
/// handler refuses a smaller total).
pub(crate) fn split_installments(total_vnd: i64, count: i64) -> Vec<i64> {
    let base = total_vnd / count.max(1);
    let mut parts = vec![base; usize::try_from(count.max(1)).unwrap_or(1)];
    if let Some(last) = parts.last_mut() {
        *last = total_vnd - base * (count.max(1) - 1);
    }
    parts
}

/// The invoice status for a paid/total pair (void is a
/// separate explicit move, never derived here).
pub(crate) fn invoice_status(paid_vnd: i64, total_vnd: i64) -> &'static str {
    if paid_vnd >= total_vnd {
        "paid"
    } else if paid_vnd > 0 {
        "partially_paid"
    } else {
        "unpaid"
    }
}

/// Strict `YYYY-MM-DD` shape with real calendar ranges;
/// PostgreSQL re-validates the exact day when casting.
fn valid_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> { value.get(range)?.parse().ok() };
    match (digits(0..4), digits(5..7), digits(8..10)) {
        (Some(year), Some(month), Some(day)) => {
            (2000..=2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
        }
        _ => false,
    }
}

fn invoice_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "INVOICE_NOT_FOUND",
        "Invoice not found.",
    )
}

fn clean_text(value: &str, max_chars: usize) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max_chars {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Scope predicate for invoice/receipt reads: staff see the
/// whole center, a student only their own rows, a parent
/// only linked children's rows. Returns the SQL fragment
/// (on alias `i` for invoices, `r` for receipts via
/// `student_column`) and binds caller id once.
fn scope_sql(roles: &[String], student_column: &str) -> String {
    if has_role(roles, &STAFF_READ_ROLES) {
        "TRUE".to_string()
    } else if has_role(roles, &["PARENT"]) && !has_role(roles, &["STUDENT"]) {
        format!(
            "EXISTS(SELECT 1 FROM parent_student_links l \
             WHERE l.parent_user_id = $SCOPE::uuid \
               AND l.student_user_id = {student_column} \
               AND l.deleted_at IS NULL)"
        )
    } else {
        format!("{student_column} = $SCOPE::uuid")
    }
}

const INVOICE_COLUMNS: &str = "i.id::text AS id, i.invoice_code, \
     i.student_id::text AS student_id, su.full_name AS student_name, \
     i.course_id::text AS course_id, co.code AS course_code, \
     co.name AS course_name, i.order_id::text AS order_id, \
     o.order_code, i.title, i.total_amount_vnd, i.paid_amount_vnd, \
     i.status, i.due_date::text AS due_date, i.installment_count, \
     (SELECT count(*) FROM invoice_installments x \
      WHERE x.invoice_id = i.id AND x.deleted_at IS NULL \
        AND x.paid_amount_vnd < x.amount_vnd \
        AND x.due_date < CURRENT_DATE) AS overdue_installments, \
     i.created_at::text AS created_at";

const INVOICE_JOINS: &str = "FROM tuition_invoices i \
     JOIN users su ON su.id = i.student_id \
     LEFT JOIN courses co ON co.id = i.course_id \
     LEFT JOIN course_orders o ON o.id = i.order_id";

fn invoice_from_row(row: &sqlx::postgres::PgRow) -> Result<TuitionInvoice, ApiError> {
    let total: i64 = row.try_get("total_amount_vnd")?;
    let paid: i64 = row.try_get("paid_amount_vnd")?;
    Ok(TuitionInvoice {
        id: row.try_get("id")?,
        invoice_code: row.try_get("invoice_code")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        course_id: row.try_get("course_id")?,
        course_code: row.try_get("course_code")?,
        course_name: row.try_get("course_name")?,
        order_id: row.try_get("order_id")?,
        order_code: row.try_get("order_code")?,
        title: row.try_get("title")?,
        total_amount_vnd: total,
        paid_amount_vnd: paid,
        remaining_amount_vnd: total - paid,
        status: row.try_get("status")?,
        due_date: row.try_get("due_date")?,
        installment_count: i64::from(row.try_get::<i32, _>("installment_count")?),
        overdue_installments: row.try_get("overdue_installments")?,
        created_at: row.try_get("created_at")?,
        installments: Vec::new(),
    })
}

async fn load_installments(
    pool: &sqlx::PgPool,
    center_id: &str,
    invoice_id: &str,
) -> Result<Vec<InvoiceInstallment>, ApiError> {
    let rows = sqlx::query(
        "SELECT id::text AS id, sequence, amount_vnd, \
             paid_amount_vnd, due_date::text AS due_date, \
             (due_date < CURRENT_DATE) AS overdue \
         FROM invoice_installments \
         WHERE invoice_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         ORDER BY sequence",
    )
    .bind(invoice_id)
    .bind(center_id)
    .fetch_all(pool)
    .await?;
    let mut installments = Vec::with_capacity(rows.len());
    for row in &rows {
        let amount: i64 = row.try_get("amount_vnd")?;
        let paid: i64 = row.try_get("paid_amount_vnd")?;
        let overdue: bool = row.try_get("overdue")?;
        let status = if paid >= amount {
            "paid"
        } else if overdue {
            "overdue"
        } else if paid > 0 {
            "partially_paid"
        } else {
            "unpaid"
        };
        installments.push(InvoiceInstallment {
            id: row.try_get("id")?,
            sequence: i64::from(row.try_get::<i32, _>("sequence")?),
            amount_vnd: amount,
            paid_amount_vnd: paid,
            remaining_amount_vnd: amount - paid,
            due_date: row.try_get("due_date")?,
            status: status.to_string(),
        });
    }
    Ok(installments)
}

async fn load_invoice(
    pool: &sqlx::PgPool,
    center_id: &str,
    invoice_id: &str,
    scope: &str,
    caller_id: &str,
) -> Result<TuitionInvoice, ApiError> {
    let scope = scope.replace("$SCOPE", "$3");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLUMNS} {INVOICE_JOINS} \
         WHERE i.id = $1::uuid AND i.center_id = $2::uuid \
           AND i.deleted_at IS NULL AND {scope}"
    )))
    .bind(invoice_id)
    .bind(center_id)
    .bind(caller_id)
    .fetch_optional(pool)
    .await?;
    match row {
        Some(row) => {
            let mut invoice = invoice_from_row(&row)?;
            invoice.installments = load_installments(pool, center_id, invoice_id).await?;
            Ok(invoice)
        }
        None => Err(invoice_not_found()),
    }
}

const RECEIPT_COLUMNS: &str = "r.id::text AS id, r.receipt_code, \
     r.invoice_id::text AS invoice_id, i.invoice_code, \
     r.installment_id::text AS installment_id, \
     r.student_id::text AS student_id, su.full_name AS student_name, \
     r.amount_vnd, r.method, r.reference, \
     ru.full_name AS received_by_name, \
     r.created_at::text AS created_at";

const RECEIPT_JOINS: &str = "FROM invoice_receipts r \
     JOIN tuition_invoices i ON i.id = r.invoice_id \
     JOIN users su ON su.id = r.student_id \
     JOIN users ru ON ru.id = r.received_by";

fn receipt_from_row(row: &sqlx::postgres::PgRow) -> Result<Receipt, ApiError> {
    Ok(Receipt {
        id: row.try_get("id")?,
        receipt_code: row.try_get("receipt_code")?,
        invoice_id: row.try_get("invoice_id")?,
        invoice_code: row.try_get("invoice_code")?,
        installment_id: row.try_get("installment_id")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        amount_vnd: row.try_get("amount_vnd")?,
        method: row.try_get("method")?,
        reference: row.try_get("reference")?,
        received_by_name: row.try_get("received_by_name")?,
        created_at: row.try_get("created_at")?,
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/invoices` — issue an invoice with its
/// installment schedule.
#[utoipa::path(
    post,
    path = "/api/v1/invoices",
    tag = "billing",
    description = "Issue a tuition invoice with a server-computed installment schedule (integer VND, remainder on the last installment, 1..24 installments). With orderId the total, student and course come from the course order snapshot and a second live invoice for the same order answers 409 INVOICE_ORDER_ALREADY_INVOICED; without it studentId and totalAmountVnd are required and the student must be a STUDENT of the center (else USER_NOT_FOUND). Requires permission invoices:create (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR).",
    request_body = CreateInvoiceRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Issued invoice with installments", body = Envelope<TuitionInvoice>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_invoice(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<CreateInvoiceRequest>,
) -> Result<(StatusCode, Json<Envelope<TuitionInvoice>>), ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "invoices:create", &CREATE_ROLES).await?;
    let title = clean_text(&body.title, MAX_TITLE_CHARS)
        .ok_or_else(|| ApiError::validation("title must be 1 to 200 characters."))?;
    if !(1..=MAX_INSTALLMENTS).contains(&body.installment_count) {
        return Err(ApiError::validation(
            "installmentCount must be between 1 and 24.",
        ));
    }
    if !(0..=MAX_INTERVAL_DAYS).contains(&body.interval_days)
        || (body.installment_count > 1 && body.interval_days == 0)
    {
        return Err(ApiError::validation(
            "intervalDays must be 1 to 366 when there is more than one installment.",
        ));
    }
    if !valid_date(&body.first_due_date) {
        return Err(ApiError::validation(
            "firstDueDate must be a YYYY-MM-DD date.",
        ));
    }

    let mut tx = state.pool.begin().await?;
    let (student_id, course_id, order_id, total_vnd) = if let Some(order_id) = body
        .order_id
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        if uuid::Uuid::parse_str(order_id).is_err() {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "ORDER_NOT_FOUND",
                "Course order not found.",
            ));
        }
        let order = sqlx::query(
            "SELECT student_id::text AS student_id, \
                 course_id::text AS course_id, final_amount_vnd \
             FROM course_orders \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL \
             FOR UPDATE",
        )
        .bind(order_id)
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(order) = order else {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "ORDER_NOT_FOUND",
                "Course order not found.",
            ));
        };
        let existing: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM tuition_invoices \
             WHERE order_id = $1::uuid AND status <> 'void' \
               AND deleted_at IS NULL)",
        )
        .bind(order_id)
        .fetch_one(&mut *tx)
        .await?;
        if existing {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "INVOICE_ORDER_ALREADY_INVOICED",
                "This order already has a live invoice.",
            ));
        }
        (
            order.try_get::<String, _>("student_id")?,
            Some(order.try_get::<String, _>("course_id")?),
            Some(order_id.to_string()),
            order.try_get::<i64, _>("final_amount_vnd")?,
        )
    } else {
        let student_id = body
            .student_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| ApiError::validation("studentId is required without orderId."))?;
        if uuid::Uuid::parse_str(student_id).is_err() {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "USER_NOT_FOUND",
                "User not found.",
            ));
        }
        let known: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM users u \
             WHERE u.id = $1::uuid AND u.center_id = $2::uuid \
               AND EXISTS(SELECT 1 FROM user_roles ur \
                     JOIN roles r ON r.id = ur.role_id \
                     WHERE ur.user_id = u.id AND r.code = 'STUDENT'))",
        )
        .bind(student_id)
        .bind(&center_id)
        .fetch_one(&mut *tx)
        .await?;
        if !known {
            return Err(ApiError::new(
                StatusCode::NOT_FOUND,
                "USER_NOT_FOUND",
                "User not found.",
            ));
        }
        let course_id = match body
            .course_id
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            Some(course_id) => {
                if uuid::Uuid::parse_str(course_id).is_err() {
                    return Err(ApiError::new(
                        StatusCode::NOT_FOUND,
                        "COURSE_NOT_FOUND",
                        "Course not found.",
                    ));
                }
                let known: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM courses \
                     WHERE id = $1::uuid AND center_id = $2::uuid \
                       AND deleted_at IS NULL)",
                )
                .bind(course_id)
                .bind(&center_id)
                .fetch_one(&mut *tx)
                .await?;
                if !known {
                    return Err(ApiError::new(
                        StatusCode::NOT_FOUND,
                        "COURSE_NOT_FOUND",
                        "Course not found.",
                    ));
                }
                Some(course_id.to_string())
            }
            None => None,
        };
        let total_vnd = body
            .total_amount_vnd
            .ok_or_else(|| ApiError::validation("totalAmountVnd is required without orderId."))?;
        (student_id.to_string(), course_id, None, total_vnd)
    };
    if !(1..=MAX_AMOUNT_VND).contains(&total_vnd) || total_vnd < body.installment_count {
        return Err(ApiError::validation(
            "totalAmountVnd must be at least the installment count and at most 1000000000000.",
        ));
    }

    let invoice_id: String = sqlx::query_scalar(
        "INSERT INTO tuition_invoices \
             (center_id, invoice_code, student_id, course_id, \
              order_id, title, total_amount_vnd, due_date, \
              installment_count, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5::uuid, \
                 $6, $7, $8::date + ($9 - 1) * $10::int, $9, \
                 $11::uuid, $11::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(fresh_prefixed_order_code("INV"))
    .bind(&student_id)
    .bind(course_id.as_deref())
    .bind(order_id.as_deref())
    .bind(&title)
    .bind(total_vnd)
    .bind(&body.first_due_date)
    .bind(i32::try_from(body.installment_count).unwrap_or(1))
    .bind(i32::try_from(body.interval_days).unwrap_or(0))
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    for (index, amount) in split_installments(total_vnd, body.installment_count)
        .into_iter()
        .enumerate()
    {
        let sequence = i64::try_from(index).unwrap_or(0) + 1;
        sqlx::query(
            "INSERT INTO invoice_installments \
                 (center_id, invoice_id, sequence, amount_vnd, \
                  due_date, created_by, updated_by) \
             VALUES ($1::uuid, $2::uuid, $3, $4, \
                     $5::date + ($3 - 1) * $6::int, \
                     $7::uuid, $7::uuid)",
        )
        .bind(&center_id)
        .bind(&invoice_id)
        .bind(i32::try_from(sequence).unwrap_or(1))
        .bind(amount)
        .bind(&body.first_due_date)
        .bind(i32::try_from(body.interval_days).unwrap_or(0))
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "billing.invoice_issued",
        "tuition_invoice",
        &invoice_id,
    )
    .await?;
    tx.commit().await?;
    let invoice = load_invoice(
        &state.pool,
        &center_id,
        &invoice_id,
        "TRUE",
        caller.user_id(),
    )
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(invoice)))
}

/// `GET /api/v1/invoices` — scoped invoice list, newest
/// first.
#[utoipa::path(
    get,
    path = "/api/v1/invoices",
    tag = "billing",
    description = "List tuition invoices newest first, paginated page/perPage (default 20, max 100), optionally filtered by status and (staff only) studentId. Staff see the whole center, a student their own, a parent linked children's. Requires permission invoices:read.",
    params(ListInvoicesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of invoices with meta", body = Envelope<Vec<TuitionInvoice>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_invoices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListInvoicesQuery>,
) -> Result<Json<Envelope<Vec<TuitionInvoice>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "invoices:read", &READ_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !INVOICE_STATUSES.contains(&status) {
            return Err(ApiError::validation(
                "status must be unpaid, partially_paid, paid or void.",
            ));
        }
    }
    let student_filter = match query.student_id.as_deref() {
        Some(student_id) if has_role(&roles, &STAFF_READ_ROLES) => {
            if uuid::Uuid::parse_str(student_id).is_err() {
                return Err(ApiError::validation("studentId must be a user id."));
            }
            Some(student_id)
        }
        _ => None,
    };
    let scope = scope_sql(&roles, "i.student_id").replace("$SCOPE", "$4");
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let where_sql = format!(
        "i.center_id = $1::uuid AND i.deleted_at IS NULL \
         AND ($2::text IS NULL OR i.status = $2) \
         AND ($3::uuid IS NULL OR i.student_id = $3::uuid) \
         AND {scope}"
    );
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM tuition_invoices i WHERE {where_sql}"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter)
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INVOICE_COLUMNS} {INVOICE_JOINS} WHERE {where_sql} \
         ORDER BY i.created_at DESC, i.id DESC LIMIT $5 OFFSET $6"
    )))
    .bind(&center_id)
    .bind(query.status.as_deref())
    .bind(student_filter)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut invoices = Vec::with_capacity(rows.len());
    for row in &rows {
        invoices.push(invoice_from_row(row)?);
    }
    Ok(Envelope::paged(invoices, page_meta(page, per_page, total)))
}

/// `GET /api/v1/invoices/debt-summary` — center debt totals
/// (staff only).
#[utoipa::path(
    get,
    path = "/api/v1/invoices/debt-summary",
    tag = "billing",
    description = "Center debt totals: outstanding, overdue amount and invoice counts by status, and total collected. Staff only (SUPER_ADMIN/ACADEMIC_MANAGER/CLASS_COORDINATOR) with permission invoices:read.",
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Debt summary", body = Envelope<DebtSummary>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn debt_summary(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Envelope<DebtSummary>>, ApiError> {
    let (_caller, center_id, _roles) =
        require_payments(&state, &headers, "invoices:read", &STAFF_READ_ROLES).await?;
    let row = sqlx::query(
        "SELECT \
             COALESCE(sum(total_amount_vnd - paid_amount_vnd) \
                 FILTER (WHERE status IN ('unpaid', 'partially_paid')), 0)::bigint \
                 AS total_outstanding_vnd, \
             count(*) FILTER (WHERE status = 'unpaid') AS unpaid_invoices, \
             count(*) FILTER (WHERE status = 'partially_paid') \
                 AS partially_paid_invoices, \
             count(*) FILTER (WHERE status = 'paid') AS paid_invoices, \
             COALESCE(sum(paid_amount_vnd) \
                 FILTER (WHERE status <> 'void'), 0)::bigint AS collected_vnd \
         FROM tuition_invoices \
         WHERE center_id = $1::uuid AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    let overdue = sqlx::query(
        "SELECT COALESCE(sum(x.amount_vnd - x.paid_amount_vnd), 0)::bigint \
                 AS overdue_amount_vnd, \
             count(DISTINCT x.invoice_id) AS overdue_invoices \
         FROM invoice_installments x \
         JOIN tuition_invoices i ON i.id = x.invoice_id \
         WHERE x.center_id = $1::uuid AND x.deleted_at IS NULL \
           AND i.deleted_at IS NULL AND i.status <> 'void' \
           AND x.paid_amount_vnd < x.amount_vnd \
           AND x.due_date < CURRENT_DATE",
    )
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok(Envelope::ok(DebtSummary {
        total_outstanding_vnd: row.try_get("total_outstanding_vnd")?,
        overdue_amount_vnd: overdue.try_get("overdue_amount_vnd")?,
        overdue_invoices: overdue.try_get("overdue_invoices")?,
        unpaid_invoices: row.try_get("unpaid_invoices")?,
        partially_paid_invoices: row.try_get("partially_paid_invoices")?,
        paid_invoices: row.try_get("paid_invoices")?,
        collected_vnd: row.try_get("collected_vnd")?,
    }))
}

/// `GET /api/v1/invoices/{id}` — one invoice with its
/// installments, scoped.
#[utoipa::path(
    get,
    path = "/api/v1/invoices/{id}",
    tag = "billing",
    description = "Read one tuition invoice with its installment schedule; outside the center or the caller's scope answers INVOICE_NOT_FOUND. Requires permission invoices:read.",
    params(("id" = String, Path, description = "Invoice id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Invoice with installments", body = Envelope<TuitionInvoice>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_invoice(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(invoice_id): Path<String>,
) -> Result<Json<Envelope<TuitionInvoice>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "invoices:read", &READ_ROLES).await?;
    if uuid::Uuid::parse_str(&invoice_id).is_err() {
        return Err(invoice_not_found());
    }
    let scope = scope_sql(&roles, "i.student_id");
    Ok(Envelope::ok(
        load_invoice(
            &state.pool,
            &center_id,
            &invoice_id,
            &scope,
            caller.user_id(),
        )
        .await?,
    ))
}

/// `POST /api/v1/invoices/{id}/void` — void before any
/// collection.
#[utoipa::path(
    post,
    path = "/api/v1/invoices/{id}/void",
    tag = "billing",
    description = "Void a tuition invoice that has no collection yet; an invoice with any recorded payment answers 409 INVOICE_HAS_PAYMENTS (correct it through refund/adjustment), an already void one 409 INVOICE_ALREADY_VOID, outside the center INVOICE_NOT_FOUND. Requires permission invoices:cancel (SUPER_ADMIN/ACADEMIC_MANAGER).",
    params(("id" = String, Path, description = "Invoice id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Voided invoice", body = Envelope<TuitionInvoice>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn void_invoice(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(invoice_id): Path<String>,
) -> Result<Json<Envelope<TuitionInvoice>>, ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "invoices:cancel", &CANCEL_ROLES).await?;
    if uuid::Uuid::parse_str(&invoice_id).is_err() {
        return Err(invoice_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let row = sqlx::query(
        "SELECT status, paid_amount_vnd FROM tuition_invoices \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&invoice_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Err(invoice_not_found());
    };
    let status: String = row.try_get("status")?;
    if status == "void" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVOICE_ALREADY_VOID",
            "This invoice is already void.",
        ));
    }
    let paid: i64 = row.try_get("paid_amount_vnd")?;
    if paid > 0 {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVOICE_HAS_PAYMENTS",
            "An invoice with recorded payments cannot be voided.",
        ));
    }
    sqlx::query(
        "UPDATE tuition_invoices SET status = 'void', \
             voided_by = $3::uuid, voided_at = now(), \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&invoice_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "billing.invoice_voided",
        "tuition_invoice",
        &invoice_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(
        load_invoice(
            &state.pool,
            &center_id,
            &invoice_id,
            "TRUE",
            caller.user_id(),
        )
        .await?,
    ))
}

/// `POST /api/v1/invoices/{id}/installments/{installmentId}/payments`
/// — record one manual collection, returns its receipt.
#[utoipa::path(
    post,
    path = "/api/v1/invoices/{id}/installments/{installmentId}/payments",
    tag = "billing",
    description = "Record a manual collection (cash, bank_transfer or vietqr reference) against one installment and return the immutable receipt. Partial payments are allowed; paying more than the installment remainder answers 422 INVOICE_PAYMENT_EXCEEDS_REMAINING, a void invoice 409 INVOICE_VOID, outside the center INVOICE_NOT_FOUND. The system moves no money. Requires permission payments:create narrowed to SUPER_ADMIN/CLASS_COORDINATOR.",
    params(("id" = String, Path, description = "Invoice id"), ("installmentId" = String, Path, description = "Installment id")),
    request_body = RecordInvoicePaymentRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Collection receipt", body = Envelope<Receipt>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn record_installment_payment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((invoice_id, installment_id)): Path<(String, String)>,
    Json(body): Json<RecordInvoicePaymentRequest>,
) -> Result<(StatusCode, Json<Envelope<Receipt>>), ApiError> {
    let (caller, center_id, _roles) =
        require_payments(&state, &headers, "payments:create", &COLLECT_ROLES).await?;
    if uuid::Uuid::parse_str(&invoice_id).is_err()
        || uuid::Uuid::parse_str(&installment_id).is_err()
    {
        return Err(invoice_not_found());
    }
    if !(1..=MAX_AMOUNT_VND).contains(&body.amount_vnd) {
        return Err(ApiError::validation(
            "amountVnd must be between 1 and 1000000000000.",
        ));
    }
    if !PAYMENT_METHODS.contains(&body.method.as_str()) {
        return Err(ApiError::validation(
            "method must be cash, bank_transfer or vietqr.",
        ));
    }
    let reference = match body.reference.as_deref() {
        Some(value) => Some(clean_text(value, MAX_REFERENCE_CHARS).ok_or_else(|| {
            ApiError::validation("reference must be 1 to 100 characters when present.")
        })?),
        None => None,
    };
    let mut tx = state.pool.begin().await?;
    // Lock invoice then installment (consistent order) so
    // concurrent collections serialize and the remainder
    // check below cannot be raced.
    let invoice = sqlx::query(
        "SELECT status, student_id::text AS student_id, \
             total_amount_vnd, paid_amount_vnd \
         FROM tuition_invoices \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&invoice_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(invoice) = invoice else {
        return Err(invoice_not_found());
    };
    let status: String = invoice.try_get("status")?;
    if status == "void" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "INVOICE_VOID",
            "A void invoice cannot receive payments.",
        ));
    }
    let installment = sqlx::query(
        "SELECT amount_vnd, paid_amount_vnd \
         FROM invoice_installments \
         WHERE id = $1::uuid AND invoice_id = $2::uuid \
           AND center_id = $3::uuid AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(&installment_id)
    .bind(&invoice_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(installment) = installment else {
        return Err(invoice_not_found());
    };
    let installment_amount: i64 = installment.try_get("amount_vnd")?;
    let installment_paid: i64 = installment.try_get("paid_amount_vnd")?;
    if body.amount_vnd > installment_amount - installment_paid {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVOICE_PAYMENT_EXCEEDS_REMAINING",
            "The payment exceeds the installment remainder.",
        ));
    }
    let student_id: String = invoice.try_get("student_id")?;
    let receipt_id: String = sqlx::query_scalar(
        "INSERT INTO invoice_receipts \
             (center_id, receipt_code, invoice_id, \
              installment_id, student_id, amount_vnd, method, \
              reference, received_by, created_by, updated_by) \
         VALUES ($1::uuid, $2, $3::uuid, $4::uuid, $5::uuid, \
                 $6, $7, $8, $9::uuid, $9::uuid, $9::uuid) \
         RETURNING id::text",
    )
    .bind(&center_id)
    .bind(fresh_prefixed_order_code("RCP"))
    .bind(&invoice_id)
    .bind(&installment_id)
    .bind(&student_id)
    .bind(body.amount_vnd)
    .bind(&body.method)
    .bind(reference.as_deref())
    .bind(caller.user_id())
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE invoice_installments \
         SET paid_amount_vnd = paid_amount_vnd + $3, \
             updated_at = now(), updated_by = $4::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&installment_id)
    .bind(&center_id)
    .bind(body.amount_vnd)
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    let total_vnd: i64 = invoice.try_get("total_amount_vnd")?;
    let new_paid: i64 = invoice.try_get::<i64, _>("paid_amount_vnd")? + body.amount_vnd;
    sqlx::query(
        "UPDATE tuition_invoices \
         SET paid_amount_vnd = $3, status = $4, \
             updated_at = now(), updated_by = $5::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid",
    )
    .bind(&invoice_id)
    .bind(&center_id)
    .bind(new_paid)
    .bind(invoice_status(new_paid, total_vnd))
    .bind(caller.user_id())
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "billing.invoice_payment_recorded",
        "invoice_receipt",
        &receipt_id,
    )
    .await?;
    tx.commit().await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RECEIPT_COLUMNS} {RECEIPT_JOINS} \
         WHERE r.id = $1::uuid AND r.center_id = $2::uuid"
    )))
    .bind(&receipt_id)
    .bind(&center_id)
    .fetch_one(&state.pool)
    .await?;
    Ok((StatusCode::CREATED, Envelope::ok(receipt_from_row(&row)?)))
}

/// `GET /api/v1/receipts` — scoped receipt list, newest
/// first.
#[utoipa::path(
    get,
    path = "/api/v1/receipts",
    tag = "billing",
    description = "List collection receipts newest first, paginated page/perPage (default 20, max 100), optionally filtered by invoiceId. Staff see the whole center, a student their own, a parent linked children's. Requires permission invoices:read.",
    params(ListReceiptsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of receipts with meta", body = Envelope<Vec<Receipt>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_receipts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ListReceiptsQuery>,
) -> Result<Json<Envelope<Vec<Receipt>>>, ApiError> {
    let (caller, center_id, roles) =
        require_payments(&state, &headers, "invoices:read", &READ_ROLES).await?;
    let invoice_filter = match query.invoice_id.as_deref() {
        Some(invoice_id) => {
            if uuid::Uuid::parse_str(invoice_id).is_err() {
                return Err(ApiError::validation("invoiceId must be an invoice id."));
            }
            Some(invoice_id)
        }
        None => None,
    };
    let scope = scope_sql(&roles, "r.student_id").replace("$SCOPE", "$3");
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let where_sql = format!(
        "r.center_id = $1::uuid AND r.deleted_at IS NULL \
         AND ($2::uuid IS NULL OR r.invoice_id = $2::uuid) \
         AND {scope}"
    );
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM invoice_receipts r WHERE {where_sql}"
    )))
    .bind(&center_id)
    .bind(invoice_filter)
    .bind(caller.user_id())
    .fetch_one(&state.pool)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {RECEIPT_COLUMNS} {RECEIPT_JOINS} WHERE {where_sql} \
         ORDER BY r.created_at DESC, r.id DESC LIMIT $4 OFFSET $5"
    )))
    .bind(&center_id)
    .bind(invoice_filter)
    .bind(caller.user_id())
    .bind(per_page)
    .bind((page - 1) * per_page)
    .fetch_all(&state.pool)
    .await?;
    let mut receipts = Vec::with_capacity(rows.len());
    for row in &rows {
        receipts.push(receipt_from_row(row)?);
    }
    Ok(Envelope::paged(receipts, page_meta(page, per_page, total)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_sums_to_total_with_remainder_on_last() {
        assert_eq!(split_installments(3_000_000, 3), vec![1_000_000; 3]);
        assert_eq!(
            split_installments(1_000_000, 3),
            vec![333_333, 333_333, 333_334]
        );
        assert_eq!(split_installments(500_000, 1), vec![500_000]);
        // Smallest legal case: total equals the count.
        assert_eq!(split_installments(24, 24), vec![1; 24]);
        let parts = split_installments(9_999_999, 7);
        assert_eq!(parts.iter().sum::<i64>(), 9_999_999);
        assert!(parts.iter().all(|part| *part >= 1));
    }

    #[test]
    fn status_derives_from_paid_share() {
        assert_eq!(invoice_status(0, 100), "unpaid");
        assert_eq!(invoice_status(1, 100), "partially_paid");
        assert_eq!(invoice_status(99, 100), "partially_paid");
        assert_eq!(invoice_status(100, 100), "paid");
    }

    #[test]
    fn date_shape_is_strict() {
        assert!(valid_date("2026-12-18"));
        assert!(valid_date("2027-01-31"));
        for bad in [
            "2026-13-01",
            "2026-00-10",
            "2026-12-32",
            "18/12/2026",
            "2026-12-8",
            "1999-12-31",
            "",
        ] {
            assert!(!valid_date(bad), "{bad}");
        }
    }

    #[test]
    fn roles_follow_matrix_3_7() {
        assert_eq!(
            CREATE_ROLES,
            ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"]
        );
        assert_eq!(CANCEL_ROLES, ["SUPER_ADMIN", "ACADEMIC_MANAGER"]);
        // Front-desk collection only: a student or parent can
        // never mark their own debt paid.
        assert_eq!(COLLECT_ROLES, ["SUPER_ADMIN", "CLASS_COORDINATOR"]);
        assert_eq!(
            INVOICE_STATUSES,
            ["unpaid", "partially_paid", "paid", "void"]
        );
        assert_eq!(PAYMENT_METHODS, ["cash", "bank_transfer", "vietqr"]);
    }
}
