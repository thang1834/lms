//! Service layer for bulk printing (phase 9,
//! feature 72): batch validation, the
//! draft/queued/printing/completed-failed/
//! cancelled lifecycle, per-item outcomes and the
//! transactions that keep each write together
//! with its audit row. Handlers authenticate and
//! check the permission; this layer re-checks the
//! matrix role from the caller's roles, so a
//! custom role holding a permission alone reaches
//! nothing.
//!
//! Assumptions pending the owner's word: eight
//! document types, paper sizes
//! a4/a5/a3/letter/card, portrait/landscape,
//! color/grayscale, duplex flag, 1-20 copies per
//! item, priority normal/high/urgent, 1-500 items
//! per batch, 1-100 pages per item, lifecycle
//! draft -> queued -> printing -> completed (or
//! failed when any item failed at completion),
//! cancel from draft/queued/printing, item
//! outcomes only while queued/printing, completion
//! marks still-pending items printed, soft-delete
//! only a draft/completed/failed/cancelled batch,
//! and the roles in the migration. This slice
//! renders no document, stores no file, talks to
//! no printer and sends nothing.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::bulk_printing::repository::{
    self, BatchFields, BatchFilter, BatchRow, ItemFields, ItemRow, SummaryRow,
};

pub const DOCUMENT_TYPES: [&str; 8] = [
    "certificate",
    "student_card",
    "receipt",
    "report_card",
    "contract",
    "attendance_sheet",
    "exam_paper",
    "custom",
];
pub const PAPER_SIZES: [&str; 5] = ["a4", "a5", "a3", "letter", "card"];
pub const ORIENTATIONS: [&str; 2] = ["portrait", "landscape"];
pub const COLOR_MODES: [&str; 2] = ["color", "grayscale"];
pub const PRIORITIES: [&str; 3] = ["normal", "high", "urgent"];
pub const BATCH_STATUSES: [&str; 6] = [
    "draft",
    "queued",
    "printing",
    "completed",
    "failed",
    "cancelled",
];
pub const ITEM_STATUSES: [&str; 4] = ["pending", "printed", "failed", "skipped"];

/// Roles that may read and manage print batches;
/// printing is a daily front-office operation.
const OPERATOR_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];

/// Authenticated caller with matrix roles, built by
/// the handler after the permission check.
pub struct Caller {
    pub user_id: String,
    pub center_id: String,
    pub roles: Vec<String>,
}

impl Caller {
    fn is_operator(&self) -> bool {
        self.roles
            .iter()
            .any(|role| OPERATOR_ROLES.contains(&role.as_str()))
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

fn batch_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PRINT_BATCH_NOT_FOUND",
        "The requested print batch does not exist.",
    )
}

fn item_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "PRINT_ITEM_NOT_FOUND",
        "The requested print item does not exist in this batch.",
    )
}

fn invalid_transition(status: &str) -> ApiError {
    let mut error = ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "PRINT_BATCH_INVALID_TRANSITION",
        "The print batch is not in a status that allows this action.",
    );
    error.details = Some(serde_json::json!({ "status": status }));
    error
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

/// Whether `action` may run from `status`:
/// queue a draft, start a queued batch, complete
/// a printing batch, cancel an unfinished batch,
/// delete a batch that is not in the queue.
pub fn transition_allowed(action: &str, status: &str) -> bool {
    match action {
        "queue" => status == "draft",
        "start" => status == "queued",
        "complete" => status == "printing",
        "cancel" => matches!(status, "draft" | "queued" | "printing"),
        "delete" => matches!(status, "draft" | "completed" | "failed" | "cancelled"),
        "item_status" => matches!(status, "queued" | "printing"),
        _ => false,
    }
}

/// Final batch status at completion: any failed
/// item fails the batch so it is reprinted or
/// followed up instead of reading as done.
pub fn final_status(failed_items: i64) -> &'static str {
    if failed_items > 0 {
        "failed"
    } else {
        "completed"
    }
}

/// Total printed pages of a batch: item pages
/// times the copies of each item.
pub fn total_pages(item_pages: i64, copies_per_item: i32) -> i64 {
    item_pages * i64::from(copies_per_item)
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

fn clean_choice(
    value: Option<&str>,
    allowed: &[&str],
    default: &str,
    message: &'static str,
) -> Result<String, ApiError> {
    let chosen = value
        .map(str::trim)
        .filter(|raw| !raw.is_empty())
        .unwrap_or(default)
        .to_string();
    if allowed.contains(&chosen.as_str()) {
        Ok(chosen)
    } else {
        Err(ApiError::validation(message))
    }
}

fn require_operator(caller: &Caller) -> Result<(), ApiError> {
    if caller.is_operator() {
        Ok(())
    } else {
        Err(permission_denied())
    }
}

// ---------------------------------------------------------------------
// Batches
// ---------------------------------------------------------------------

/// One recipient line of a new batch.
pub struct ItemInput {
    pub recipient_name: String,
    pub reference_code: Option<String>,
    pub page_count: Option<i32>,
    pub note: Option<String>,
}

/// Validated batch input from the handler DTO.
pub struct BatchInput {
    pub title: String,
    pub document_type: String,
    pub paper_size: Option<String>,
    pub orientation: Option<String>,
    pub color_mode: Option<String>,
    pub duplex: Option<bool>,
    pub copies_per_item: Option<i32>,
    pub priority: Option<String>,
    pub note: Option<String>,
    pub items: Vec<ItemInput>,
}

struct CleanedItem {
    recipient_name: String,
    reference_code: Option<String>,
    page_count: i32,
    note: Option<String>,
}

struct CleanedBatch {
    title: String,
    document_type: String,
    paper_size: String,
    orientation: String,
    color_mode: String,
    duplex: bool,
    copies_per_item: i32,
    priority: String,
    note: Option<String>,
    items: Vec<CleanedItem>,
}

fn clean_batch(input: BatchInput) -> Result<CleanedBatch, ApiError> {
    let document_type = input.document_type.trim().to_string();
    if !DOCUMENT_TYPES.contains(&document_type.as_str()) {
        return Err(ApiError::validation(
            "documentType must be certificate, student_card, receipt, report_card, contract, attendance_sheet, exam_paper or custom.",
        ));
    }
    let copies_per_item = input.copies_per_item.unwrap_or(1);
    if !(1..=20).contains(&copies_per_item) {
        return Err(ApiError::validation(
            "copiesPerItem must be between 1 and 20.",
        ));
    }
    if input.items.is_empty() || input.items.len() > 500 {
        return Err(ApiError::validation(
            "items must contain between 1 and 500 recipients.",
        ));
    }
    let mut items = Vec::with_capacity(input.items.len());
    for item in input.items {
        let page_count = item.page_count.unwrap_or(1);
        if !(1..=100).contains(&page_count) {
            return Err(ApiError::validation("pageCount must be between 1 and 100."));
        }
        items.push(CleanedItem {
            recipient_name: clean_required(
                &item.recipient_name,
                200,
                "recipientName is required and must be at most 200 characters.",
            )?,
            reference_code: clean_optional(
                item.reference_code,
                100,
                "referenceCode must be at most 100 characters.",
            )?,
            page_count,
            note: clean_optional(item.note, 500, "item note must be at most 500 characters.")?,
        });
    }
    Ok(CleanedBatch {
        title: clean_required(
            &input.title,
            200,
            "title is required and must be at most 200 characters.",
        )?,
        document_type,
        paper_size: clean_choice(
            input.paper_size.as_deref(),
            &PAPER_SIZES,
            "a4",
            "paperSize must be a4, a5, a3, letter or card.",
        )?,
        orientation: clean_choice(
            input.orientation.as_deref(),
            &ORIENTATIONS,
            "portrait",
            "orientation must be portrait or landscape.",
        )?,
        color_mode: clean_choice(
            input.color_mode.as_deref(),
            &COLOR_MODES,
            "grayscale",
            "colorMode must be color or grayscale.",
        )?,
        duplex: input.duplex.unwrap_or(false),
        copies_per_item,
        priority: clean_choice(
            input.priority.as_deref(),
            &PRIORITIES,
            "normal",
            "priority must be normal, high or urgent.",
        )?,
        note: clean_optional(input.note, 1000, "note must be at most 1000 characters.")?,
        items,
    })
}

/// Batch list query, already split by the handler.
pub struct BatchListQuery<'a> {
    pub status: Option<&'a str>,
    pub document_type: Option<&'a str>,
    pub search: Option<&'a str>,
}

pub async fn list_batches(
    pool: &PgPool,
    caller: &Caller,
    query: BatchListQuery<'_>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<BatchRow>, i64), ApiError> {
    require_operator(caller)?;
    let status = match query.status {
        None => None,
        Some(raw) if BATCH_STATUSES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "status must be draft, queued, printing, completed, failed or cancelled.",
            ));
        }
    };
    let document_type = match query.document_type {
        None => None,
        Some(raw) if DOCUMENT_TYPES.contains(&raw) => Some(raw),
        Some(_) => {
            return Err(ApiError::validation(
                "documentType must be certificate, student_card, receipt, report_card, contract, attendance_sheet, exam_paper or custom.",
            ));
        }
    };
    let search = query.search.map(str::trim).filter(|raw| !raw.is_empty());
    repository::list_batches(
        pool,
        &caller.center_id,
        &BatchFilter {
            status,
            document_type,
            search,
        },
        limit,
        offset,
    )
    .await
}

async fn fetch_batch_or_404(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<BatchRow, ApiError> {
    require_operator(caller)?;
    if !valid_uuid(batch_id) {
        return Err(batch_not_found());
    }
    repository::fetch_batch(pool, &caller.center_id, batch_id)
        .await?
        .ok_or_else(batch_not_found)
}

/// One batch with all of its recipient items, in
/// print order.
pub async fn get_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    let batch = fetch_batch_or_404(pool, caller, batch_id).await?;
    let items = repository::list_items(pool, &caller.center_id, batch_id).await?;
    Ok((batch, items))
}

/// Creates a draft batch with its recipient items.
pub async fn create_batch(
    pool: &PgPool,
    caller: &Caller,
    input: BatchInput,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    require_operator(caller)?;
    let cleaned = clean_batch(input)?;
    let item_pages: i64 = cleaned
        .items
        .iter()
        .map(|item| i64::from(item.page_count))
        .sum();
    let pages = total_pages(item_pages, cleaned.copies_per_item);
    let item_count = i64::try_from(cleaned.items.len()).unwrap_or(500);

    let mut tx = pool.begin().await?;
    let batch_id = repository::insert_batch(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &BatchFields {
            title: &cleaned.title,
            document_type: &cleaned.document_type,
            paper_size: &cleaned.paper_size,
            orientation: &cleaned.orientation,
            color_mode: &cleaned.color_mode,
            duplex: cleaned.duplex,
            copies_per_item: cleaned.copies_per_item,
            priority: &cleaned.priority,
            note: cleaned.note.as_deref(),
        },
    )
    .await?;
    for (index, item) in cleaned.items.iter().enumerate() {
        repository::insert_item(
            &mut tx,
            &caller.center_id,
            &batch_id,
            &caller.user_id,
            &ItemFields {
                sequence: i32::try_from(index + 1).unwrap_or(500),
                recipient_name: &item.recipient_name,
                reference_code: item.reference_code.as_deref(),
                page_count: item.page_count,
                note: item.note.as_deref(),
            },
        )
        .await?;
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "print.batch_created",
        "print_batch",
        &batch_id,
        serde_json::json!({
            "documentType": cleaned.document_type,
            "paperSize": cleaned.paper_size,
            "copiesPerItem": cleaned.copies_per_item,
            "priority": cleaned.priority,
            "itemCount": item_count,
            "totalPages": pages,
        }),
    )
    .await?;
    tx.commit().await?;
    get_batch(pool, caller, &batch_id).await
}

/// Locks the batch for an operator write; another
/// center's batch reads as missing.
async fn lock_batch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    caller: &Caller,
    batch_id: &str,
) -> Result<repository::LockedBatch, ApiError> {
    if !valid_uuid(batch_id) {
        return Err(batch_not_found());
    }
    repository::lock_batch(tx, &caller.center_id, batch_id)
        .await?
        .ok_or_else(batch_not_found)
}

/// Shared lifecycle step: queue, start or cancel.
async fn transition(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    action: &str,
    next_status: &str,
    audit_action: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    require_operator(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_batch(&mut tx, caller, batch_id).await?;
    if !transition_allowed(action, &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    repository::set_batch_status(
        &mut tx,
        &caller.center_id,
        batch_id,
        &caller.user_id,
        next_status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        audit_action,
        "print_batch",
        batch_id,
        serde_json::json!({
            "documentType": locked.document_type,
            "fromStatus": locked.status,
            "status": next_status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_batch(pool, caller, batch_id).await
}

pub async fn queue_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    transition(
        pool,
        caller,
        batch_id,
        "queue",
        "queued",
        "print.batch_queued",
    )
    .await
}

pub async fn start_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    transition(
        pool,
        caller,
        batch_id,
        "start",
        "printing",
        "print.batch_started",
    )
    .await
}

pub async fn cancel_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    transition(
        pool,
        caller,
        batch_id,
        "cancel",
        "cancelled",
        "print.batch_cancelled",
    )
    .await
}

/// Completes a printing batch: still-pending
/// items count as printed, and any failed item
/// fails the batch instead of completing it.
pub async fn complete_batch(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    require_operator(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_batch(&mut tx, caller, batch_id).await?;
    if !transition_allowed("complete", &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    let failed_items =
        repository::finish_items(&mut tx, &caller.center_id, batch_id, &caller.user_id).await?;
    let next_status = final_status(failed_items);
    repository::set_batch_status(
        &mut tx,
        &caller.center_id,
        batch_id,
        &caller.user_id,
        next_status,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "print.batch_finished",
        "print_batch",
        batch_id,
        serde_json::json!({
            "documentType": locked.document_type,
            "fromStatus": locked.status,
            "status": next_status,
            "failedItems": failed_items,
        }),
    )
    .await?;
    tx.commit().await?;
    get_batch(pool, caller, batch_id).await
}

/// Records one item outcome while its batch is
/// queued or printing.
pub async fn set_item_status(
    pool: &PgPool,
    caller: &Caller,
    batch_id: &str,
    item_id: &str,
    status: &str,
) -> Result<(BatchRow, Vec<ItemRow>), ApiError> {
    require_operator(caller)?;
    if !ITEM_STATUSES.contains(&status) {
        return Err(ApiError::validation(
            "status must be pending, printed, failed or skipped.",
        ));
    }
    if !valid_uuid(item_id) {
        return Err(item_not_found());
    }
    let mut tx = pool.begin().await?;
    let locked = lock_batch(&mut tx, caller, batch_id).await?;
    if !transition_allowed("item_status", &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    let updated = repository::set_item_status(
        &mut tx,
        &caller.center_id,
        batch_id,
        item_id,
        &caller.user_id,
        status,
    )
    .await?;
    if !updated {
        return Err(item_not_found());
    }
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "print.item_status_recorded",
        "print_batch",
        batch_id,
        serde_json::json!({
            "documentType": locked.document_type,
            "itemStatus": status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_batch(pool, caller, batch_id).await
}

/// Only a batch outside the queue may be removed,
/// together with its items.
pub async fn delete_batch(pool: &PgPool, caller: &Caller, batch_id: &str) -> Result<(), ApiError> {
    require_operator(caller)?;
    let mut tx = pool.begin().await?;
    let locked = lock_batch(&mut tx, caller, batch_id).await?;
    if !transition_allowed("delete", &locked.status) {
        return Err(invalid_transition(&locked.status));
    }
    repository::soft_delete_batch(&mut tx, &caller.center_id, batch_id, &caller.user_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "print.batch_deleted",
        "print_batch",
        batch_id,
        serde_json::json!({
            "documentType": locked.document_type,
            "status": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_operator(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str) -> ItemInput {
        ItemInput {
            recipient_name: name.to_string(),
            reference_code: None,
            page_count: None,
            note: None,
        }
    }

    fn input(items: Vec<ItemInput>) -> BatchInput {
        BatchInput {
            title: "Certificates".to_string(),
            document_type: "certificate".to_string(),
            paper_size: None,
            orientation: None,
            color_mode: None,
            duplex: None,
            copies_per_item: None,
            priority: None,
            note: None,
            items,
        }
    }

    #[test]
    fn lifecycle_rules_hold() {
        assert!(transition_allowed("queue", "draft"));
        assert!(!transition_allowed("queue", "queued"));
        assert!(transition_allowed("start", "queued"));
        assert!(!transition_allowed("start", "draft"));
        assert!(transition_allowed("complete", "printing"));
        assert!(!transition_allowed("complete", "queued"));
        assert!(transition_allowed("cancel", "printing"));
        assert!(!transition_allowed("cancel", "completed"));
        assert!(transition_allowed("delete", "failed"));
        assert!(!transition_allowed("delete", "printing"));
        assert!(transition_allowed("item_status", "queued"));
        assert!(!transition_allowed("item_status", "draft"));
        assert_eq!(final_status(0), "completed");
        assert_eq!(final_status(2), "failed");
        assert_eq!(total_pages(30, 2), 60);
    }

    #[test]
    fn batch_validation_rules_hold() {
        let cleaned = clean_batch(input(vec![item("An"), item("Binh")])).expect("defaults apply");
        assert_eq!(cleaned.paper_size, "a4");
        assert_eq!(cleaned.color_mode, "grayscale");
        assert_eq!(cleaned.copies_per_item, 1);
        assert_eq!(cleaned.items[0].page_count, 1);
        assert!(clean_batch(input(vec![])).is_err());
        assert!(clean_batch(input(vec![item("  ")])).is_err());
        let mut bad_type = input(vec![item("An")]);
        bad_type.document_type = "poster".to_string();
        assert!(clean_batch(bad_type).is_err());
        let mut bad_copies = input(vec![item("An")]);
        bad_copies.copies_per_item = Some(21);
        assert!(clean_batch(bad_copies).is_err());
        let mut bad_pages = input(vec![item("An")]);
        bad_pages.items[0].page_count = Some(0);
        assert!(clean_batch(bad_pages).is_err());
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
        let slug = format!("print-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Print Test', $1) RETURNING id::text",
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

    fn batch_input() -> BatchInput {
        BatchInput {
            title: "June certificates".to_string(),
            document_type: "certificate".to_string(),
            paper_size: Some("a4".to_string()),
            orientation: Some("landscape".to_string()),
            color_mode: Some("color".to_string()),
            duplex: Some(false),
            copies_per_item: Some(2),
            priority: Some("high".to_string()),
            note: None,
            items: vec![
                ItemInput {
                    recipient_name: "Student One".to_string(),
                    reference_code: Some("CERT-1".to_string()),
                    page_count: Some(1),
                    note: None,
                },
                ItemInput {
                    recipient_name: "Student Two".to_string(),
                    reference_code: Some("CERT-2".to_string()),
                    page_count: Some(2),
                    note: None,
                },
            ],
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn batch_lifecycle_and_item_outcomes() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");
        let teacher = caller(&fixture, &fixture.teacher_id, "TEACHER");

        // A teacher is outside the operator matrix.
        let denied = create_batch(&pool, &teacher, batch_input())
            .await
            .expect_err("teacher cannot create a print batch");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let (batch, items) = create_batch(&pool, &coordinator, batch_input())
            .await
            .expect("coordinator creates batch");
        assert_eq!(batch.status, "draft");
        assert_eq!(batch.item_count, 2);
        // (1 + 2) pages at two copies each.
        assert_eq!(batch.total_pages, 6);
        assert_eq!(items.len(), 2);

        // Item outcomes wait for the queue, and a
        // draft cannot start or complete directly.
        let early_item = set_item_status(&pool, &coordinator, &batch.id, &items[0].id, "printed")
            .await
            .expect_err("draft items take no outcome");
        assert_eq!(early_item.code, "PRINT_BATCH_INVALID_TRANSITION");
        let early_start = start_batch(&pool, &coordinator, &batch.id)
            .await
            .expect_err("draft must queue first");
        assert_eq!(early_start.code, "PRINT_BATCH_INVALID_TRANSITION");

        let (queued, _) = queue_batch(&pool, &coordinator, &batch.id)
            .await
            .expect("queue batch");
        assert_eq!(queued.status, "queued");
        assert!(queued.queued_at.is_some());
        let locked_delete = delete_batch(&pool, &coordinator, &batch.id)
            .await
            .expect_err("queued batch cannot be deleted");
        assert_eq!(locked_delete.code, "PRINT_BATCH_INVALID_TRANSITION");

        let (printing, _) = start_batch(&pool, &coordinator, &batch.id)
            .await
            .expect("start batch");
        assert_eq!(printing.status, "printing");

        // One item fails; the pending one counts as
        // printed at completion, so the batch fails.
        let (_, items) = set_item_status(&pool, &coordinator, &batch.id, &items[1].id, "failed")
            .await
            .expect("record failed item");
        assert_eq!(items[1].status, "failed");
        let (finished, items) = complete_batch(&pool, &coordinator, &batch.id)
            .await
            .expect("complete batch");
        assert_eq!(finished.status, "failed");
        assert_eq!(finished.printed_count, 1);
        assert_eq!(finished.failed_count, 1);
        assert_eq!(items[0].status, "printed");
        assert!(items[0].printed_at.is_some());

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.batches_failed, 1);
        assert_eq!(summary.items_printed, 1);
        assert_eq!(summary.pages_total, 6);

        let (batches, total) = list_batches(
            &pool,
            &coordinator,
            BatchListQuery {
                status: Some("failed"),
                document_type: Some("certificate"),
                search: Some("June"),
            },
            20,
            0,
        )
        .await
        .expect("list batches");
        assert_eq!(total, 1);
        assert_eq!(batches[0].id, batch.id);

        delete_batch(&pool, &coordinator, &batch.id)
            .await
            .expect("delete failed batch");
        let gone = get_batch(&pool, &coordinator, &batch.id)
            .await
            .expect_err("deleted batch reads as missing");
        assert_eq!(gone.code, "PRINT_BATCH_NOT_FOUND");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn cancel_and_foreign_center() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other_center = seed(&pool).await;
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        let (batch, _) = create_batch(&pool, &coordinator, batch_input())
            .await
            .expect("create batch");
        let (cancelled, _) = cancel_batch(&pool, &coordinator, &batch.id)
            .await
            .expect("cancel draft batch");
        assert_eq!(cancelled.status, "cancelled");
        assert!(cancelled.finished_at.is_some());
        let locked_queue = queue_batch(&pool, &coordinator, &batch.id)
            .await
            .expect_err("cancelled batch cannot queue");
        assert_eq!(locked_queue.code, "PRINT_BATCH_INVALID_TRANSITION");

        let foreign = Caller {
            user_id: other_center.coordinator_id.clone(),
            center_id: other_center.center_id.clone(),
            roles: vec!["CLASS_COORDINATOR".to_string()],
        };
        let hidden = get_batch(&pool, &foreign, &batch.id)
            .await
            .expect_err("foreign batch must read as missing");
        assert_eq!(hidden.code, "PRINT_BATCH_NOT_FOUND");
    }
}
