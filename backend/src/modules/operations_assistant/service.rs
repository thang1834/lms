//! Service layer for the operations
//! assistant suggestion ledger (feature 51):
//! per-center deterministic rules over data
//! the center already holds, the suggestions
//! those rules (or staff, by hand) raise, and
//! the generation runs that evaluated the
//! rules. Handlers authenticate and check the
//! permission; this layer re-checks the
//! matrix role from the caller's roles, so a
//! custom role holding a permission alone
//! reaches nothing.
//!
//! Boundary: this is the proposal and
//! approval layer only. It calls no external
//! AI provider, sends no message and applies
//! no business change by itself. A suggestion
//! moves `pending` -> `approved` -> `applied`
//! (or `pending`/`approved` -> `rejected`
//! with a reason), and `applied` is only the
//! approver's record that the change was made
//! by hand in the owning module. The
//! operations forecast (feature 66) projects
//! future numbers and proposes nothing; the
//! automatic scheduler (64) and teacher
//! matching (65) solve placement and ranking
//! in their own registries; observability
//! (83) watches technical metrics; internal
//! tasks (54) own the work items and their
//! SLA; the AI tutor (62) answers learners
//! from curriculum excerpts. Generation reads
//! counts from classes, enrollments,
//! sessions, internal tasks, CRM leads and
//! tuition invoices and writes nothing back
//! into those tables.
//!
//! Coordinators may propose suggestions by
//! hand; rule management, generation runs and
//! approve/reject/apply decisions are
//! manager work. Assumptions pending the
//! owner's word: the six rule kinds and their
//! parameters, the lifecycle above, rejection
//! from pending or approved, no four-eyes
//! rule between proposer and approver, the
//! 200-finding cap per rule and run, and the
//! roles.

use axum::http::StatusCode;
use sqlx::PgPool;

use crate::http::ApiError;
use crate::modules::operations_assistant::repository::{
    self, ClassFillFinding, LockedRule, RuleFields, RuleRow, RunFields, RunRow, SuggestionFields,
    SuggestionRow, SummaryRow,
};

pub const RULE_KINDS: [&str; 6] = [
    "class_underfilled",
    "class_nearly_full",
    "sessions_without_teacher",
    "overdue_internal_tasks",
    "stale_crm_leads",
    "overdue_tuition_invoices",
];
pub const SUGGESTION_KINDS: [&str; 7] = [
    "class_underfilled",
    "class_nearly_full",
    "sessions_without_teacher",
    "overdue_internal_tasks",
    "stale_crm_leads",
    "overdue_tuition_invoices",
    "other",
];
pub const SUGGESTION_STATUSES: [&str; 4] = ["pending", "approved", "rejected", "applied"];
pub const SUGGESTION_SOURCES: [&str; 2] = ["rule", "manual"];
pub const PRIORITIES: [&str; 4] = ["urgent", "high", "normal", "low"];

/// Most findings one rule may raise in one
/// run, so a center with thousands of classes
/// still gets a bounded, reviewable batch.
const FINDINGS_CAP: i64 = 200;

/// Roles that may read the ledger and propose
/// suggestions by hand.
const READER_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
/// Roles that may manage rules, run
/// generation and decide suggestions.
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

    fn is_reader(&self) -> bool {
        self.has_role(&READER_ROLES)
    }

    pub fn is_manager(&self) -> bool {
        self.has_role(&MANAGER_ROLES)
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
// Errors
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
        "OPERATIONS_ASSISTANT_RULE_NOT_FOUND",
        "The requested operations assistant rule does not exist.",
    )
}

fn suggestion_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND",
        "The requested operations assistant suggestion does not exist.",
    )
}

fn run_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OPERATIONS_ASSISTANT_RUN_NOT_FOUND",
        "The requested operations assistant run does not exist.",
    )
}

fn invalid_transition() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OPERATIONS_ASSISTANT_INVALID_TRANSITION",
        "The suggestion cannot move to that state from its current state.",
    )
}

fn rule_code_already_exists() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "OPERATIONS_ASSISTANT_RULE_CODE_ALREADY_EXISTS",
        "Another operations assistant rule of this center already uses that code.",
    )
}

fn rule_disabled() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "OPERATIONS_ASSISTANT_RULE_DISABLED",
        "The rule is disabled; enable it before running it.",
    )
}

// ---------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------

/// One deterministic rule stated by a manager.
/// Only the parameters the kind uses may be
/// stated; the rest must stay empty.
pub struct RuleInput {
    pub code: String,
    pub display_name: String,
    pub rule_kind: String,
    pub is_enabled: Option<bool>,
    pub threshold_percent: Option<i32>,
    pub threshold_count: Option<i32>,
    pub window_days: Option<i32>,
    pub priority: Option<String>,
    pub description: Option<String>,
}

/// One suggestion proposed by hand.
pub struct SuggestionInput {
    pub kind: Option<String>,
    pub title: String,
    pub detail: Option<String>,
    pub priority: Option<String>,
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
    let length = cleaned.chars().count();
    if length < min || length > max {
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

/// Rule codes are stable registry slugs:
/// lowercase letters, digits, underscores and
/// dashes, starting with a letter or digit.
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

/// The parameters one rule kind uses, after
/// defaults. Stating a parameter the kind
/// does not use is rejected so the stored
/// rule never carries a misleading threshold.
pub struct RuleParams {
    pub threshold_percent: Option<i32>,
    pub threshold_count: Option<i32>,
    pub window_days: Option<i32>,
}

pub fn clean_rule_params(
    rule_kind: &str,
    threshold_percent: Option<i32>,
    threshold_count: Option<i32>,
    window_days: Option<i32>,
) -> Result<RuleParams, ApiError> {
    let reject_extra = |stated: bool, name: &'static str| -> Result<(), ApiError> {
        if stated {
            Err(ApiError::validation(match name {
                "thresholdPercent" => {
                    "thresholdPercent is only used by the class fill-rate rule kinds."
                }
                "thresholdCount" => "thresholdCount is not used by the class fill-rate rule kinds.",
                _ => "windowDays is not used by this rule kind.",
            }))
        } else {
            Ok(())
        }
    };
    match rule_kind {
        "class_underfilled" | "class_nearly_full" => {
            reject_extra(threshold_count.is_some(), "thresholdCount")?;
            reject_extra(window_days.is_some(), "windowDays")?;
            let percent = threshold_percent.ok_or_else(|| {
                ApiError::validation(
                    "thresholdPercent is required for the class fill-rate rule kinds.",
                )
            })?;
            let range = if rule_kind == "class_underfilled" {
                1..=99
            } else {
                50..=100
            };
            if !range.contains(&percent) {
                return Err(ApiError::validation(if rule_kind == "class_underfilled" {
                    "thresholdPercent must be between 1 and 99 for class_underfilled."
                } else {
                    "thresholdPercent must be between 50 and 100 for class_nearly_full."
                }));
            }
            Ok(RuleParams {
                threshold_percent: Some(percent),
                threshold_count: None,
                window_days: None,
            })
        }
        "sessions_without_teacher" | "stale_crm_leads" | "overdue_tuition_invoices" => {
            reject_extra(threshold_percent.is_some(), "thresholdPercent")?;
            // Default windows: stale leads 3 days;
            // sessions without teacher and overdue
            // invoices 7 days.
            let default_window = match rule_kind {
                "stale_crm_leads" => 3,
                _ => 7,
            };
            let window = window_days.unwrap_or(default_window);
            if !(1..=90).contains(&window) {
                return Err(ApiError::validation("windowDays must be between 1 and 90."));
            }
            let count = threshold_count.unwrap_or(1);
            if !(1..=100_000).contains(&count) {
                return Err(ApiError::validation(
                    "thresholdCount must be between 1 and 100000.",
                ));
            }
            Ok(RuleParams {
                threshold_percent: None,
                threshold_count: Some(count),
                window_days: Some(window),
            })
        }
        // overdue_internal_tasks
        _ => {
            reject_extra(threshold_percent.is_some(), "thresholdPercent")?;
            reject_extra(window_days.is_some(), "windowDays")?;
            let count = threshold_count.unwrap_or(1);
            if !(1..=100_000).contains(&count) {
                return Err(ApiError::validation(
                    "thresholdCount must be between 1 and 100000.",
                ));
            }
            Ok(RuleParams {
                threshold_percent: None,
                threshold_count: Some(count),
                window_days: None,
            })
        }
    }
}

async fn validate_rule_fields(
    pool: &PgPool,
    caller: &Caller,
    input: RuleInput,
    except_id: Option<&str>,
) -> Result<RuleFields, ApiError> {
    let code = clean_code(&input.code)?;
    if repository::code_taken(pool, &caller.center_id, &code, except_id).await? {
        return Err(rule_code_already_exists());
    }
    let rule_kind = clean_required_choice(
        &input.rule_kind,
        &RULE_KINDS,
        "ruleKind must be class_underfilled, class_nearly_full, sessions_without_teacher, overdue_internal_tasks, stale_crm_leads or overdue_tuition_invoices.",
    )?;
    let params = clean_rule_params(
        &rule_kind,
        input.threshold_percent,
        input.threshold_count,
        input.window_days,
    )?;
    Ok(RuleFields {
        code,
        display_name: clean_label(
            &input.display_name,
            2,
            160,
            "displayName must be 2-160 characters.",
        )?,
        rule_kind,
        is_enabled: input.is_enabled.unwrap_or(true),
        threshold_percent: params.threshold_percent,
        threshold_count: params.threshold_count,
        window_days: params.window_days,
        priority: clean_choice(
            input.priority,
            &PRIORITIES,
            "normal",
            "priority must be urgent, high, normal or low.",
        )?,
        description: clean_optional(
            input.description,
            500,
            "description must be at most 500 characters.",
        )?,
    })
}

fn validate_suggestion_fields(
    input: SuggestionInput,
) -> Result<(String, String, Option<String>, String), ApiError> {
    Ok((
        clean_choice(
            input.kind,
            &SUGGESTION_KINDS,
            "other",
            "kind must be class_underfilled, class_nearly_full, sessions_without_teacher, overdue_internal_tasks, stale_crm_leads, overdue_tuition_invoices or other.",
        )?,
        clean_label(&input.title, 2, 200, "title must be 2-200 characters.")?,
        clean_optional(input.detail, 2000, "detail must be at most 2000 characters.")?,
        clean_choice(
            input.priority,
            &PRIORITIES,
            "normal",
            "priority must be urgent, high, normal or low.",
        )?,
    ))
}

// ---------------------------------------------------------------------
// Suggestion text from findings
// ---------------------------------------------------------------------

/// Groups a VND amount the Vietnamese way:
/// `1234567` reads `1.234.567`.
pub fn format_vnd(amount: i64) -> String {
    let digits = amount.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(ch);
    }
    if amount < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

/// The dedupe key of one rule finding: the
/// rule plus its subject (a class, or the
/// center for count findings).
pub fn fingerprint(rule_id: &str, subject_id: Option<&str>) -> String {
    let subject = subject_id.unwrap_or("center");
    format!("{rule_id}:{subject}")
}

fn class_finding_fields(rule: &LockedRule, finding: &ClassFillFinding) -> SuggestionFields {
    let threshold = i64::from(rule.threshold_percent.unwrap_or_default());
    let (title, detail) = if rule.rule_kind == "class_underfilled" {
        (
            format!("Lớp {} chưa đủ sĩ số", finding.class_code),
            format!(
                "Lớp {} ({}) đang có {}/{} học viên ghi danh đang học ({}%), dưới ngưỡng {}% của quy tắc {}. Cân nhắc tuyển bổ sung, gộp lớp hoặc điều chỉnh lịch khai giảng ở module lớp học; trợ lý chỉ đề xuất, không tự thay đổi lớp.",
                finding.class_name,
                finding.class_code,
                finding.active_enrollments,
                finding.capacity,
                finding.fill_percent,
                threshold,
                rule.code,
            ),
        )
    } else {
        (
            format!("Lớp {} sắp đầy sĩ số", finding.class_code),
            format!(
                "Lớp {} ({}) đang có {}/{} học viên ghi danh đang học ({}%), chạm ngưỡng {}% của quy tắc {}. Cân nhắc mở lớp mới, tăng sức chứa hoặc chuẩn bị danh sách chờ ở module lớp học; trợ lý chỉ đề xuất, không tự thay đổi lớp.",
                finding.class_name,
                finding.class_code,
                finding.active_enrollments,
                finding.capacity,
                finding.fill_percent,
                threshold,
                rule.code,
            ),
        )
    };
    SuggestionFields {
        rule_id: Some(rule.id.clone()),
        source: "rule".to_string(),
        kind: rule.rule_kind.clone(),
        title,
        detail: Some(detail),
        priority: rule.priority.clone(),
        subject_kind: "class".to_string(),
        subject_id: Some(finding.class_id.clone()),
        subject_label: Some(finding.class_code.clone()),
        observed_value: Some(finding.fill_percent),
        threshold_value: Some(threshold),
        metric_unit: Some("percent".to_string()),
        fingerprint: Some(fingerprint(&rule.id, Some(&finding.class_id))),
    }
}

fn center_finding_fields(
    rule: &LockedRule,
    title: String,
    detail: String,
    observed: i64,
) -> SuggestionFields {
    SuggestionFields {
        rule_id: Some(rule.id.clone()),
        source: "rule".to_string(),
        kind: rule.rule_kind.clone(),
        title,
        detail: Some(detail),
        priority: rule.priority.clone(),
        subject_kind: "center".to_string(),
        subject_id: None,
        subject_label: None,
        observed_value: Some(observed),
        threshold_value: Some(i64::from(rule.threshold_count.unwrap_or(1))),
        metric_unit: Some("count".to_string()),
        fingerprint: Some(fingerprint(&rule.id, None)),
    }
}

// ---------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------

pub async fn list_rules(
    pool: &PgPool,
    caller: &Caller,
    rule_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RuleRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(rule_kind) = rule_kind {
        clean_required_choice(
            rule_kind,
            &RULE_KINDS,
            "ruleKind must be class_underfilled, class_nearly_full, sessions_without_teacher, overdue_internal_tasks, stale_crm_leads or overdue_tuition_invoices.",
        )?;
    }
    repository::list_rules(pool, &caller.center_id, rule_kind, limit, offset).await
}

pub async fn get_rule(pool: &PgPool, caller: &Caller, rule_id: &str) -> Result<RuleRow, ApiError> {
    require_reader(caller)?;
    let rule_id = parse_id(rule_id).map_err(|_| rule_not_found())?;
    repository::get_rule(pool, &caller.center_id, &rule_id)
        .await?
        .ok_or_else(rule_not_found)
}

pub async fn create_rule(
    pool: &PgPool,
    caller: &Caller,
    input: RuleInput,
) -> Result<RuleRow, ApiError> {
    require_manager(caller)?;
    let fields = validate_rule_fields(pool, caller, input, None).await?;
    let mut tx = pool.begin().await?;
    let rule_id =
        repository::insert_rule_tx(&mut tx, &caller.center_id, &caller.user_id, &fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.rule_created",
        "operations_assistant_rule",
        &rule_id,
        serde_json::json!({
            "ruleKind": fields.rule_kind,
            "isEnabled": fields.is_enabled,
            "priority": fields.priority,
            "thresholdPercent": fields.threshold_percent,
            "thresholdCount": fields.threshold_count,
            "windowDays": fields.window_days,
        }),
    )
    .await?;
    tx.commit().await?;
    get_rule(pool, caller, &rule_id).await
}

pub async fn update_rule(
    pool: &PgPool,
    caller: &Caller,
    rule_id: &str,
    input: RuleInput,
) -> Result<RuleRow, ApiError> {
    require_manager(caller)?;
    let rule_id = parse_id(rule_id).map_err(|_| rule_not_found())?;
    get_rule(pool, caller, &rule_id).await?;
    let fields = validate_rule_fields(pool, caller, input, Some(&rule_id)).await?;
    let mut tx = pool.begin().await?;
    repository::update_rule_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &rule_id,
        &fields,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.rule_updated",
        "operations_assistant_rule",
        &rule_id,
        serde_json::json!({
            "ruleKind": fields.rule_kind,
            "isEnabled": fields.is_enabled,
            "priority": fields.priority,
            "thresholdPercent": fields.threshold_percent,
            "thresholdCount": fields.threshold_count,
            "windowDays": fields.window_days,
        }),
    )
    .await?;
    tx.commit().await?;
    get_rule(pool, caller, &rule_id).await
}

/// Soft-deletes one rule. Suggestions it
/// raised stay in the ledger as history.
pub async fn delete_rule(
    pool: &PgPool,
    caller: &Caller,
    rule_id: &str,
) -> Result<RuleRow, ApiError> {
    require_manager(caller)?;
    let rule_id = parse_id(rule_id).map_err(|_| rule_not_found())?;
    let rule = get_rule(pool, caller, &rule_id).await?;
    let mut tx = pool.begin().await?;
    repository::delete_rule_tx(&mut tx, &caller.center_id, &caller.user_id, &rule_id).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.rule_deleted",
        "operations_assistant_rule",
        &rule_id,
        serde_json::json!({
            "ruleKind": rule.rule_kind,
            "isEnabled": rule.is_enabled,
            "suggestionsTotal": rule.suggestions_total,
            "suggestionsPending": rule.suggestions_pending,
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(rule)
}

// ---------------------------------------------------------------------
// Generation runs
// ---------------------------------------------------------------------

/// Evaluates one locked rule against the
/// center's own data and returns the findings
/// as suggestion fields. Reads only; the
/// source tables are never written.
async fn evaluate_rule(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    rule: &LockedRule,
) -> Result<Vec<SuggestionFields>, ApiError> {
    let threshold_count = i64::from(rule.threshold_count.unwrap_or(1));
    let window_days = rule.window_days.unwrap_or(7);
    match rule.rule_kind.as_str() {
        "class_underfilled" | "class_nearly_full" => {
            let findings = repository::class_fill_findings_tx(
                tx,
                center_id,
                &rule.rule_kind,
                rule.threshold_percent.unwrap_or_default(),
                FINDINGS_CAP,
            )
            .await?;
            Ok(findings
                .iter()
                .map(|finding| class_finding_fields(rule, finding))
                .collect())
        }
        "sessions_without_teacher" => {
            let count =
                repository::count_sessions_without_teacher_tx(tx, center_id, window_days).await?;
            if count < threshold_count {
                return Ok(Vec::new());
            }
            Ok(vec![center_finding_fields(
                rule,
                format!("Còn {count} buổi học chưa có giáo viên trong {window_days} ngày tới"),
                format!(
                    "Có {count} buổi học đã lên lịch trong {window_days} ngày tới chưa được phân công giáo viên (ngưỡng {} buổi của quy tắc {}). Phân công ở module lịch học hoặc ghép giáo viên với lớp; trợ lý chỉ đề xuất, không tự xếp lịch hay gán giáo viên.",
                    threshold_count, rule.code,
                ),
                count,
            )])
        }
        "overdue_internal_tasks" => {
            let count = repository::count_overdue_internal_tasks_tx(tx, center_id).await?;
            if count < threshold_count {
                return Ok(Vec::new());
            }
            Ok(vec![center_finding_fields(
                rule,
                format!("{count} công việc nội bộ đã quá hạn SLA"),
                format!(
                    "Có {count} công việc nội bộ đang mở đã qua hạn SLA (ngưỡng {} việc của quy tắc {}). Rà soát và xử lý ở module công việc nội bộ; trợ lý chỉ đề xuất, không tự đổi trạng thái hay hạn của công việc.",
                    threshold_count, rule.code,
                ),
                count,
            )])
        }
        "stale_crm_leads" => {
            let count = repository::count_stale_crm_leads_tx(tx, center_id, window_days).await?;
            if count < threshold_count {
                return Ok(Vec::new());
            }
            Ok(vec![center_finding_fields(
                rule,
                format!("{count} khách hàng tiềm năng quá hạn chăm sóc"),
                format!(
                    "Có {count} khách hàng tiềm năng đang ở bước mới/đã liên hệ mà lịch chăm sóc tiếp theo đã quá hạn ít nhất {window_days} ngày (ngưỡng {} khách của quy tắc {}). Liên hệ lại ở module CRM tuyển sinh; trợ lý chỉ đề xuất, không tự gửi tin nhắn cho khách.",
                    threshold_count, rule.code,
                ),
                count,
            )])
        }
        // overdue_tuition_invoices
        _ => {
            let overdue =
                repository::overdue_tuition_invoices_tx(tx, center_id, window_days).await?;
            if overdue.count < threshold_count {
                return Ok(Vec::new());
            }
            Ok(vec![center_finding_fields(
                rule,
                format!(
                    "{} hoá đơn học phí quá hạn thanh toán",
                    overdue.count
                ),
                format!(
                    "Có {} hoá đơn học phí chưa thu đủ đã quá hạn ít nhất {window_days} ngày, tổng còn phải thu {} đồng (ngưỡng {} hoá đơn của quy tắc {}). Nhắc phí ở module học phí; trợ lý chỉ đề xuất, không tự gửi nhắc nợ hay ghi nhận thu tiền.",
                    overdue.count,
                    format_vnd(overdue.outstanding_vnd),
                    threshold_count,
                    rule.code,
                ),
                overdue.count,
            )])
        }
    }
}

/// Runs generation: every enabled rule of the
/// center, or one named rule (which must be
/// enabled). Findings whose fingerprint
/// already has a pending or approved
/// suggestion are skipped, so re-running
/// never duplicates an open proposal. The run
/// record, the new suggestions, the rule
/// stamps and the audit rows commit together.
pub async fn run_generation(
    pool: &PgPool,
    caller: &Caller,
    rule_id: Option<&str>,
) -> Result<RunRow, ApiError> {
    require_manager(caller)?;
    let mut tx = pool.begin().await?;
    let rules = match rule_id {
        Some(rule_id) => {
            let rule_id = parse_id(rule_id).map_err(|_| rule_not_found())?;
            let rule = repository::lock_rule_tx(&mut tx, &caller.center_id, &rule_id)
                .await?
                .ok_or_else(rule_not_found)?;
            if !rule.is_enabled {
                return Err(rule_disabled());
            }
            vec![rule]
        }
        None => repository::lock_enabled_rules_tx(&mut tx, &caller.center_id).await?,
    };

    let mut findings_total: i32 = 0;
    let mut suggestions_created: i32 = 0;
    let mut suggestions_skipped: i32 = 0;
    for rule in &rules {
        let findings = evaluate_rule(&mut tx, &caller.center_id, rule).await?;
        let mut created_for_rule: i32 = 0;
        for fields in &findings {
            findings_total += 1;
            let inserted = repository::insert_suggestion_tx(
                &mut tx,
                &caller.center_id,
                &caller.user_id,
                fields,
            )
            .await?;
            match inserted {
                Some(suggestion_id) => {
                    suggestions_created += 1;
                    created_for_rule += 1;
                    repository::audit_tx(
                        &mut tx,
                        &caller.center_id,
                        &caller.user_id,
                        "operations_assistant.suggestion_created",
                        "operations_assistant_suggestion",
                        &suggestion_id,
                        serde_json::json!({
                            "kind": fields.kind,
                            "source": "rule",
                            "priority": fields.priority,
                            "status": "pending",
                            "subjectKind": fields.subject_kind,
                            "observedValue": fields.observed_value,
                            "thresholdValue": fields.threshold_value,
                            "metricUnit": fields.metric_unit,
                        }),
                    )
                    .await?;
                }
                None => suggestions_skipped += 1,
            }
        }
        repository::stamp_rule_run_tx(
            &mut tx,
            &caller.center_id,
            &caller.user_id,
            &rule.id,
            created_for_rule,
        )
        .await?;
    }

    let run_fields = RunFields {
        rule_id: rule_id.map(str::to_string),
        rules_evaluated: i32::try_from(rules.len()).unwrap_or(i32::MAX),
        findings_total,
        suggestions_created,
        suggestions_skipped,
    };
    let run_id =
        repository::insert_run_tx(&mut tx, &caller.center_id, &caller.user_id, &run_fields).await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.run_completed",
        "operations_assistant_run",
        &run_id,
        serde_json::json!({
            "scope": if rule_id.is_some() { "single_rule" } else { "all_enabled_rules" },
            "rulesEvaluated": run_fields.rules_evaluated,
            "findingsTotal": findings_total,
            "suggestionsCreated": suggestions_created,
            "suggestionsSkipped": suggestions_skipped,
        }),
    )
    .await?;
    tx.commit().await?;
    get_run(pool, caller, &run_id).await
}

pub async fn list_runs(
    pool: &PgPool,
    caller: &Caller,
    limit: i64,
    offset: i64,
) -> Result<(Vec<RunRow>, i64), ApiError> {
    require_reader(caller)?;
    repository::list_runs(pool, &caller.center_id, limit, offset).await
}

pub async fn get_run(pool: &PgPool, caller: &Caller, run_id: &str) -> Result<RunRow, ApiError> {
    require_reader(caller)?;
    let run_id = parse_id(run_id).map_err(|_| run_not_found())?;
    repository::get_run(pool, &caller.center_id, &run_id)
        .await?
        .ok_or_else(run_not_found)
}

// ---------------------------------------------------------------------
// Suggestions
// ---------------------------------------------------------------------

#[expect(
    clippy::too_many_arguments,
    reason = "one argument per list filter plus pagination, mirroring the query parameters"
)]
pub async fn list_suggestions(
    pool: &PgPool,
    caller: &Caller,
    status: Option<&str>,
    kind: Option<&str>,
    priority: Option<&str>,
    source: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<SuggestionRow>, i64), ApiError> {
    require_reader(caller)?;
    if let Some(status) = status {
        clean_required_choice(
            status,
            &SUGGESTION_STATUSES,
            "status must be pending, approved, rejected or applied.",
        )?;
    }
    if let Some(kind) = kind {
        clean_required_choice(
            kind,
            &SUGGESTION_KINDS,
            "kind must be class_underfilled, class_nearly_full, sessions_without_teacher, overdue_internal_tasks, stale_crm_leads, overdue_tuition_invoices or other.",
        )?;
    }
    if let Some(priority) = priority {
        clean_required_choice(
            priority,
            &PRIORITIES,
            "priority must be urgent, high, normal or low.",
        )?;
    }
    if let Some(source) = source {
        clean_required_choice(
            source,
            &SUGGESTION_SOURCES,
            "source must be rule or manual.",
        )?;
    }
    repository::list_suggestions(
        pool,
        &caller.center_id,
        status,
        kind,
        priority,
        source,
        limit,
        offset,
    )
    .await
}

pub async fn get_suggestion(
    pool: &PgPool,
    caller: &Caller,
    suggestion_id: &str,
) -> Result<SuggestionRow, ApiError> {
    require_reader(caller)?;
    let suggestion_id = parse_id(suggestion_id).map_err(|_| suggestion_not_found())?;
    repository::get_suggestion(pool, &caller.center_id, &suggestion_id)
        .await?
        .ok_or_else(suggestion_not_found)
}

/// Proposes one suggestion by hand. Any
/// reader role may propose; deciding it is
/// manager work.
pub async fn create_suggestion(
    pool: &PgPool,
    caller: &Caller,
    input: SuggestionInput,
) -> Result<SuggestionRow, ApiError> {
    require_reader(caller)?;
    let (kind, title, detail, priority) = validate_suggestion_fields(input)?;
    let fields = SuggestionFields {
        rule_id: None,
        source: "manual".to_string(),
        kind,
        title,
        detail,
        priority,
        subject_kind: "other".to_string(),
        subject_id: None,
        subject_label: None,
        observed_value: None,
        threshold_value: None,
        metric_unit: None,
        fingerprint: None,
    };
    let mut tx = pool.begin().await?;
    let suggestion_id =
        repository::insert_suggestion_tx(&mut tx, &caller.center_id, &caller.user_id, &fields)
            .await?
            .ok_or_else(invalid_transition)?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.suggestion_created",
        "operations_assistant_suggestion",
        &suggestion_id,
        serde_json::json!({
            "kind": fields.kind,
            "source": "manual",
            "priority": fields.priority,
            "status": "pending",
            "subjectKind": "other",
            "hasDetail": fields.detail.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_suggestion(pool, caller, &suggestion_id).await
}

/// Replaces the stated fields of one manual
/// suggestion that is still pending. Only its
/// proposer or a manager may edit it;
/// rule-generated suggestions carry measured
/// evidence and are never edited.
pub async fn update_suggestion(
    pool: &PgPool,
    caller: &Caller,
    suggestion_id: &str,
    input: SuggestionInput,
) -> Result<SuggestionRow, ApiError> {
    require_reader(caller)?;
    let suggestion_id = parse_id(suggestion_id).map_err(|_| suggestion_not_found())?;
    let (kind, title, detail, priority) = validate_suggestion_fields(input)?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_suggestion_tx(&mut tx, &caller.center_id, &suggestion_id)
        .await?
        .ok_or_else(suggestion_not_found)?;
    if locked.source != "manual" || locked.status != "pending" {
        return Err(invalid_transition());
    }
    if !caller.is_manager() && locked.created_by_id.as_deref() != Some(caller.user_id.as_str()) {
        return Err(permission_denied());
    }
    repository::update_manual_suggestion_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &suggestion_id,
        &kind,
        &title,
        detail.as_deref(),
        &priority,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.suggestion_updated",
        "operations_assistant_suggestion",
        &suggestion_id,
        serde_json::json!({
            "kind": kind,
            "source": "manual",
            "priority": priority,
            "status": "pending",
            "hasDetail": detail.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_suggestion(pool, caller, &suggestion_id).await
}

/// Approves one pending suggestion. Approval
/// changes nothing in the owning module; it
/// only records that a manager agreed the
/// change should be made by hand there.
pub async fn approve_suggestion(
    pool: &PgPool,
    caller: &Caller,
    suggestion_id: &str,
) -> Result<SuggestionRow, ApiError> {
    require_manager(caller)?;
    let suggestion_id = parse_id(suggestion_id).map_err(|_| suggestion_not_found())?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_suggestion_tx(&mut tx, &caller.center_id, &suggestion_id)
        .await?
        .ok_or_else(suggestion_not_found)?;
    if locked.status != "pending" {
        return Err(invalid_transition());
    }
    repository::approve_suggestion_tx(&mut tx, &caller.center_id, &caller.user_id, &suggestion_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.suggestion_approved",
        "operations_assistant_suggestion",
        &suggestion_id,
        serde_json::json!({
            "kind": locked.kind,
            "source": locked.source,
            "priority": locked.priority,
            "status": "approved",
        }),
    )
    .await?;
    tx.commit().await?;
    get_suggestion(pool, caller, &suggestion_id).await
}

/// Rejects one pending or approved suggestion
/// with a stated reason, so the proposer and
/// the next run can see why.
pub async fn reject_suggestion(
    pool: &PgPool,
    caller: &Caller,
    suggestion_id: &str,
    reason: &str,
) -> Result<SuggestionRow, ApiError> {
    require_manager(caller)?;
    let suggestion_id = parse_id(suggestion_id).map_err(|_| suggestion_not_found())?;
    let reason = clean_label(reason, 2, 1000, "reason must be 2-1000 characters.")?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_suggestion_tx(&mut tx, &caller.center_id, &suggestion_id)
        .await?
        .ok_or_else(suggestion_not_found)?;
    if locked.status != "pending" && locked.status != "approved" {
        return Err(invalid_transition());
    }
    repository::reject_suggestion_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &suggestion_id,
        &reason,
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.suggestion_rejected",
        "operations_assistant_suggestion",
        &suggestion_id,
        serde_json::json!({
            "kind": locked.kind,
            "source": locked.source,
            "priority": locked.priority,
            "status": "rejected",
            "fromStatus": locked.status,
        }),
    )
    .await?;
    tx.commit().await?;
    get_suggestion(pool, caller, &suggestion_id).await
}

/// Records that one approved suggestion was
/// carried out by hand in the owning module.
/// This is a ledger stamp only: nothing in
/// that module is changed here.
pub async fn apply_suggestion(
    pool: &PgPool,
    caller: &Caller,
    suggestion_id: &str,
    note: Option<String>,
) -> Result<SuggestionRow, ApiError> {
    require_manager(caller)?;
    let suggestion_id = parse_id(suggestion_id).map_err(|_| suggestion_not_found())?;
    let note = clean_optional(note, 1000, "note must be at most 1000 characters.")?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_suggestion_tx(&mut tx, &caller.center_id, &suggestion_id)
        .await?
        .ok_or_else(suggestion_not_found)?;
    if locked.status != "approved" {
        return Err(invalid_transition());
    }
    repository::apply_suggestion_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        &suggestion_id,
        note.as_deref(),
    )
    .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.suggestion_applied",
        "operations_assistant_suggestion",
        &suggestion_id,
        serde_json::json!({
            "kind": locked.kind,
            "source": locked.source,
            "priority": locked.priority,
            "status": "applied",
            "hasNote": note.is_some(),
        }),
    )
    .await?;
    tx.commit().await?;
    get_suggestion(pool, caller, &suggestion_id).await
}

/// Soft-deletes one pending suggestion: its
/// proposer (manual) or a manager. Decided
/// suggestions are history and stay.
pub async fn delete_suggestion(
    pool: &PgPool,
    caller: &Caller,
    suggestion_id: &str,
) -> Result<SuggestionRow, ApiError> {
    require_reader(caller)?;
    let suggestion_id = parse_id(suggestion_id).map_err(|_| suggestion_not_found())?;
    let suggestion = get_suggestion(pool, caller, &suggestion_id).await?;
    let mut tx = pool.begin().await?;
    let locked = repository::lock_suggestion_tx(&mut tx, &caller.center_id, &suggestion_id)
        .await?
        .ok_or_else(suggestion_not_found)?;
    if locked.status != "pending" {
        return Err(invalid_transition());
    }
    if !caller.is_manager() && locked.created_by_id.as_deref() != Some(caller.user_id.as_str()) {
        return Err(permission_denied());
    }
    repository::delete_suggestion_tx(&mut tx, &caller.center_id, &caller.user_id, &suggestion_id)
        .await?;
    repository::audit_tx(
        &mut tx,
        &caller.center_id,
        &caller.user_id,
        "operations_assistant.suggestion_deleted",
        "operations_assistant_suggestion",
        &suggestion_id,
        serde_json::json!({
            "kind": locked.kind,
            "source": locked.source,
            "priority": locked.priority,
            "status": "pending",
        }),
    )
    .await?;
    tx.commit().await?;
    Ok(suggestion)
}

pub async fn summary(pool: &PgPool, caller: &Caller) -> Result<SummaryRow, ApiError> {
    require_reader(caller)?;
    repository::summary(pool, &caller.center_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_validation() {
        assert_eq!(clean_code(" Lop-Chua-Du ").unwrap(), "lop-chua-du");
        assert_eq!(clean_code("qua_han_sla_1").unwrap(), "qua_han_sla_1");
        assert!(clean_code("-leading").is_err());
        assert!(clean_code("có dấu").is_err());
        assert!(clean_code("x").is_err());
        assert!(clean_code("has space").is_err());
    }

    #[test]
    fn rule_params_follow_the_kind() {
        let underfilled = clean_rule_params("class_underfilled", Some(40), None, None).unwrap();
        assert_eq!(underfilled.threshold_percent, Some(40));
        assert_eq!(underfilled.threshold_count, None);
        // Fill-rate kinds need the percent and
        // reject the other parameters.
        assert!(clean_rule_params("class_underfilled", None, None, None).is_err());
        assert!(clean_rule_params("class_underfilled", Some(100), None, None).is_err());
        assert!(clean_rule_params("class_underfilled", Some(40), Some(2), None).is_err());
        assert!(clean_rule_params("class_nearly_full", Some(49), None, None).is_err());
        assert!(clean_rule_params("class_nearly_full", Some(90), None, Some(7)).is_err());
        // Count kinds default their thresholds.
        let sessions = clean_rule_params("sessions_without_teacher", None, None, None).unwrap();
        assert_eq!(sessions.threshold_count, Some(1));
        assert_eq!(sessions.window_days, Some(7));
        let leads = clean_rule_params("stale_crm_leads", None, Some(5), None).unwrap();
        assert_eq!(leads.threshold_count, Some(5));
        assert_eq!(leads.window_days, Some(3));
        assert!(clean_rule_params("stale_crm_leads", Some(50), None, None).is_err());
        assert!(clean_rule_params("overdue_tuition_invoices", None, None, Some(0)).is_err());
        assert!(clean_rule_params("overdue_tuition_invoices", None, None, Some(91)).is_err());
        let tasks = clean_rule_params("overdue_internal_tasks", None, None, None).unwrap();
        assert_eq!(tasks.threshold_count, Some(1));
        assert_eq!(tasks.window_days, None);
        assert!(clean_rule_params("overdue_internal_tasks", None, None, Some(7)).is_err());
    }

    #[test]
    fn vnd_grouping_and_fingerprint() {
        assert_eq!(format_vnd(0), "0");
        assert_eq!(format_vnd(999), "999");
        assert_eq!(format_vnd(1_234_567), "1.234.567");
        assert_eq!(format_vnd(12_000_000), "12.000.000");
        assert_eq!(fingerprint("rule-1", Some("class-9")), "rule-1:class-9");
        assert_eq!(fingerprint("rule-1", None), "rule-1:center");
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
        course_id: String,
        campus_id: String,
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
        let slug = format!("operations-assistant-test-{suffix}");
        let center_id = insert_id(
            pool,
            "INSERT INTO centers (name, slug) \
             VALUES ('Operations Assistant Test', $1) RETURNING id::text",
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
        let campus_id = insert_id(
            pool,
            "INSERT INTO campuses (center_id, code, name) \
             VALUES ($1::uuid, 'CS1', 'Campus') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let subject_id = insert_id(
            pool,
            "INSERT INTO subjects (center_id, code, name) \
             VALUES ($1::uuid, 'MATH', 'Math') RETURNING id::text",
            &[&center_id],
        )
        .await;
        let course_id = insert_id(
            pool,
            "INSERT INTO courses (center_id, subject_id, code, name) \
             VALUES ($1::uuid, $2::uuid, 'MATH-1', 'Math 1') \
             RETURNING id::text",
            &[&center_id, &subject_id],
        )
        .await;
        Fixture {
            center_id,
            manager_id: user_ids[0].clone(),
            coordinator_id: user_ids[1].clone(),
            course_id,
            campus_id,
        }
    }

    fn caller(fixture: &Fixture, user_id: &str, role: &str) -> Caller {
        Caller {
            user_id: user_id.to_string(),
            center_id: fixture.center_id.clone(),
            roles: vec![role.to_string()],
        }
    }

    async fn seed_class(
        pool: &PgPool,
        fixture: &Fixture,
        code: &str,
        capacity: i32,
        active_students: i32,
    ) -> String {
        let class_id = insert_id(
            pool,
            "INSERT INTO classes (center_id, course_id, campus_id, \
                                  code, name, capacity, start_date, status) \
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $4, $5::integer, \
                     '2026-01-01', 'ongoing') \
             RETURNING id::text",
            &[
                &fixture.center_id,
                &fixture.course_id,
                &fixture.campus_id,
                code,
                &capacity.to_string(),
            ],
        )
        .await;
        for _ in 0..active_students {
            let suffix = uuid::Uuid::new_v4().simple().to_string();
            let email = format!("student-{suffix}@example.com");
            let student_id = insert_id(
                pool,
                "INSERT INTO users \
                     (center_id, email, password_hash, full_name) \
                 VALUES ($1::uuid, $2, 'test-only', 'student') \
                 RETURNING id::text",
                &[&fixture.center_id, &email],
            )
            .await;
            sqlx::query(
                "INSERT INTO enrollments (center_id, class_id, student_id) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid)",
            )
            .bind(&fixture.center_id)
            .bind(&class_id)
            .bind(&student_id)
            .execute(pool)
            .await
            .expect("seed enrollment");
        }
        class_id
    }

    fn rule_input(code: &str, kind: &str) -> RuleInput {
        RuleInput {
            code: code.to_string(),
            display_name: "Quy tắc kiểm thử".to_string(),
            rule_kind: kind.to_string(),
            is_enabled: None,
            threshold_percent: None,
            threshold_count: None,
            window_days: None,
            priority: None,
            description: None,
        }
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn generation_lifecycle_and_dedupe_flow() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // One underfilled class (2/20 = 10%), one
        // nearly full (9/10 = 90%), sessions
        // without a teacher, overdue tasks, stale
        // leads and overdue invoices.
        seed_class(&pool, &fixture, "MATH-A", 20, 2).await;
        let full_class = seed_class(&pool, &fixture, "MATH-B", 10, 9).await;
        for day in [1, 2] {
            sqlx::query(
                "INSERT INTO class_sessions \
                     (center_id, class_id, starts_at, ends_at) \
                 VALUES ($1::uuid, $2::uuid, \
                         now() + make_interval(days => $3), \
                         now() + make_interval(days => $3, hours => 2))",
            )
            .bind(&fixture.center_id)
            .bind(&full_class)
            .bind(day)
            .execute(&pool)
            .await
            .expect("seed session without teacher");
        }
        for title in ["Việc quá hạn một", "Việc quá hạn hai"] {
            sqlx::query(
                "INSERT INTO internal_tasks \
                     (center_id, title, assignee_user_id, due_at) \
                 VALUES ($1::uuid, $2, $3::uuid, \
                         now() - interval '1 day')",
            )
            .bind(&fixture.center_id)
            .bind(title)
            .bind(&fixture.manager_id)
            .execute(&pool)
            .await
            .expect("seed overdue task");
        }
        for phone in ["0900000001", "0900000002"] {
            sqlx::query(
                "INSERT INTO crm_leads \
                     (center_id, contact_name, phone, status, \
                      next_follow_up_at) \
                 VALUES ($1::uuid, 'Phụ huynh', $2, 'new', \
                         now() - interval '10 days')",
            )
            .bind(&fixture.center_id)
            .bind(phone)
            .execute(&pool)
            .await
            .expect("seed stale lead");
        }
        for _ in 0..2 {
            let suffix = uuid::Uuid::new_v4().simple().to_string();
            let invoice_code = format!("INV{}", suffix[..10].to_uppercase());
            sqlx::query(
                "INSERT INTO tuition_invoices \
                     (center_id, invoice_code, student_id, title, \
                      total_amount_vnd, due_date, installment_count) \
                 VALUES ($1::uuid, $2, $3::uuid, 'Học phí', \
                         2000000, \
                         (now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date \
                             - 30, 1)",
            )
            .bind(&fixture.center_id)
            .bind(&invoice_code)
            .bind(&fixture.manager_id)
            .execute(&pool)
            .await
            .expect("seed overdue invoice");
        }

        // Coordinators propose by hand but never
        // manage rules, run generation or decide.
        let denied = create_rule(
            &pool,
            &coordinator,
            rule_input("lop-vang", "class_underfilled"),
        )
        .await
        .expect_err("coordinator cannot manage rules");
        assert_eq!(denied.code, "PERMISSION_DENIED");
        let denied = run_generation(&pool, &coordinator, None)
            .await
            .expect_err("coordinator cannot run generation");
        assert_eq!(denied.code, "PERMISSION_DENIED");

        let mut underfilled = rule_input("lop-vang", "class_underfilled");
        underfilled.threshold_percent = Some(40);
        underfilled.priority = Some("high".to_string());
        let underfilled_rule = create_rule(&pool, &manager, underfilled)
            .await
            .expect("create underfilled rule");
        let duplicate = create_rule(&pool, &manager, rule_input("lop-vang", "stale_crm_leads"))
            .await
            .expect_err("duplicate rule code rejected");
        assert_eq!(
            duplicate.code,
            "OPERATIONS_ASSISTANT_RULE_CODE_ALREADY_EXISTS"
        );
        let mut nearly_full = rule_input("lop-day", "class_nearly_full");
        nearly_full.threshold_percent = Some(85);
        create_rule(&pool, &manager, nearly_full)
            .await
            .expect("create nearly full rule");
        for (code, kind) in [
            ("buoi-thieu-gv", "sessions_without_teacher"),
            ("viec-qua-han", "overdue_internal_tasks"),
            ("lead-qua-han", "stale_crm_leads"),
            ("hoa-don-qua-han", "overdue_tuition_invoices"),
        ] {
            create_rule(&pool, &manager, rule_input(code, kind))
                .await
                .expect("create count rule");
        }

        // Six rules, six findings: one per kind.
        let run = run_generation(&pool, &manager, None)
            .await
            .expect("run all rules");
        assert_eq!(run.rules_evaluated, 6);
        assert_eq!(run.findings_total, 6);
        assert_eq!(run.suggestions_created, 6);
        assert_eq!(run.suggestions_skipped, 0);
        assert_eq!(run.rule_id, None);

        // Re-running skips every open fingerprint
        // instead of duplicating proposals.
        let rerun = run_generation(&pool, &manager, None)
            .await
            .expect("re-run all rules");
        assert_eq!(rerun.findings_total, 6);
        assert_eq!(rerun.suggestions_created, 0);
        assert_eq!(rerun.suggestions_skipped, 6);

        let (pending, total) = list_suggestions(
            &pool,
            &coordinator,
            Some("pending"),
            None,
            None,
            None,
            20,
            0,
        )
        .await
        .expect("list pending suggestions");
        assert_eq!(total, 6);
        let underfilled_suggestion = pending
            .iter()
            .find(|s| s.kind == "class_underfilled")
            .expect("underfilled suggestion");
        assert_eq!(
            underfilled_suggestion.subject_label.as_deref(),
            Some("MATH-A")
        );
        assert_eq!(underfilled_suggestion.observed_value, Some(10));
        assert_eq!(underfilled_suggestion.threshold_value, Some(40));
        assert_eq!(underfilled_suggestion.priority, "high");
        assert_eq!(
            underfilled_suggestion.rule_id.as_deref(),
            Some(underfilled_rule.id.as_str())
        );
        let invoice_suggestion = pending
            .iter()
            .find(|s| s.kind == "overdue_tuition_invoices")
            .expect("invoice suggestion");
        assert_eq!(invoice_suggestion.observed_value, Some(2));
        assert!(invoice_suggestion
            .detail
            .as_deref()
            .is_some_and(|detail| detail.contains("4.000.000")));

        // The coordinator cannot approve; the
        // manager approves, then records the
        // change as applied by hand.
        let denied = approve_suggestion(&pool, &coordinator, &underfilled_suggestion.id)
            .await
            .expect_err("coordinator cannot approve");
        assert_eq!(denied.code, "PERMISSION_DENIED");
        let too_early = apply_suggestion(&pool, &manager, &underfilled_suggestion.id, None)
            .await
            .expect_err("pending suggestion cannot be applied");
        assert_eq!(too_early.code, "OPERATIONS_ASSISTANT_INVALID_TRANSITION");
        let approved = approve_suggestion(&pool, &manager, &underfilled_suggestion.id)
            .await
            .expect("approve suggestion");
        assert_eq!(approved.status, "approved");
        assert!(approved.decided_at.is_some());
        let applied = apply_suggestion(
            &pool,
            &manager,
            &underfilled_suggestion.id,
            Some("Đã gộp vào lớp MATH-B ở module lớp học.".to_string()),
        )
        .await
        .expect("record applied");
        assert_eq!(applied.status, "applied");
        assert!(applied.applied_at.is_some());

        // Rejecting needs a reason and closes the
        // suggestion; a later run may raise the
        // same finding again.
        let task_suggestion = pending
            .iter()
            .find(|s| s.kind == "overdue_internal_tasks")
            .expect("task suggestion");
        let no_reason = reject_suggestion(&pool, &manager, &task_suggestion.id, " ")
            .await
            .expect_err("rejection needs a reason");
        assert_eq!(no_reason.code, "VALIDATION_FAILED");
        let rejected = reject_suggestion(
            &pool,
            &manager,
            &task_suggestion.id,
            "Đã xử lý trực tiếp với người phụ trách.",
        )
        .await
        .expect("reject suggestion");
        assert_eq!(rejected.status, "rejected");
        assert!(rejected.rejection_reason.is_some());

        let summary = summary(&pool, &coordinator).await.expect("summary");
        assert_eq!(summary.rules_total, 6);
        assert_eq!(summary.rules_enabled, 6);
        assert_eq!(summary.suggestions_total, 6);
        assert_eq!(summary.suggestions_pending, 4);
        assert_eq!(summary.suggestions_applied, 1);
        assert_eq!(summary.suggestions_rejected, 1);
        assert_eq!(summary.suggestions_pending_high_priority, 0);
        assert_eq!(summary.runs_total, 2);
        assert!(summary.last_run_at.is_some());
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn manual_suggestions_and_single_rule_runs() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let coordinator = caller(&fixture, &fixture.coordinator_id, "CLASS_COORDINATOR");

        // The coordinator proposes by hand, edits
        // their own pending suggestion, and the
        // manager decides it.
        let manual = create_suggestion(
            &pool,
            &coordinator,
            SuggestionInput {
                kind: Some("other".to_string()),
                title: "Kiểm tra lại lịch phòng lab".to_string(),
                detail: Some("Phòng lab trùng lịch hai lớp tối thứ sáu.".to_string()),
                priority: Some("high".to_string()),
            },
        )
        .await
        .expect("coordinator proposes by hand");
        assert_eq!(manual.source, "manual");
        assert_eq!(manual.status, "pending");
        let edited = update_suggestion(
            &pool,
            &coordinator,
            &manual.id,
            SuggestionInput {
                kind: Some("other".to_string()),
                title: "Kiểm tra lại lịch phòng lab tuần này".to_string(),
                detail: None,
                priority: Some("urgent".to_string()),
            },
        )
        .await
        .expect("proposer edits own suggestion");
        assert_eq!(edited.priority, "urgent");

        // A disabled rule refuses a single-rule
        // run; enabling it lets the run through
        // even with no findings.
        let mut disabled = rule_input("viec-qua-han", "overdue_internal_tasks");
        disabled.is_enabled = Some(false);
        let rule = create_rule(&pool, &manager, disabled)
            .await
            .expect("create disabled rule");
        let refused = run_generation(&pool, &manager, Some(&rule.id))
            .await
            .expect_err("disabled rule cannot run");
        assert_eq!(refused.code, "OPERATIONS_ASSISTANT_RULE_DISABLED");
        let mut enabled = rule_input("viec-qua-han", "overdue_internal_tasks");
        enabled.is_enabled = Some(true);
        update_rule(&pool, &manager, &rule.id, enabled)
            .await
            .expect("enable rule");
        let run = run_generation(&pool, &manager, Some(&rule.id))
            .await
            .expect("run single rule");
        assert_eq!(run.rules_evaluated, 1);
        assert_eq!(run.findings_total, 0);
        assert_eq!(run.rule_id.as_deref(), Some(rule.id.as_str()));
        let stamped = get_rule(&pool, &manager, &rule.id).await.expect("rule");
        assert!(stamped.last_run_at.is_some());
        assert_eq!(stamped.last_suggestions_created, Some(0));

        // Decided suggestions are history: no
        // edit, no delete, no second decision.
        approve_suggestion(&pool, &manager, &manual.id)
            .await
            .expect("approve manual suggestion");
        let edit_decided = update_suggestion(
            &pool,
            &manager,
            &manual.id,
            SuggestionInput {
                kind: None,
                title: "Tiêu đề khác".to_string(),
                detail: None,
                priority: None,
            },
        )
        .await
        .expect_err("approved suggestion cannot be edited");
        assert_eq!(edit_decided.code, "OPERATIONS_ASSISTANT_INVALID_TRANSITION");
        let delete_decided = delete_suggestion(&pool, &manager, &manual.id)
            .await
            .expect_err("approved suggestion cannot be deleted");
        assert_eq!(
            delete_decided.code,
            "OPERATIONS_ASSISTANT_INVALID_TRANSITION"
        );
        // Rejecting from approved is allowed and
        // records the reason.
        let rejected = reject_suggestion(
            &pool,
            &manager,
            &manual.id,
            "Phòng lab đã được xếp lại, không cần nữa.",
        )
        .await
        .expect("reject approved suggestion");
        assert_eq!(rejected.status, "rejected");
        let again = approve_suggestion(&pool, &manager, &manual.id)
            .await
            .expect_err("rejected suggestion cannot be approved");
        assert_eq!(again.code, "OPERATIONS_ASSISTANT_INVALID_TRANSITION");

        // A pending manual suggestion can be
        // deleted by its proposer.
        let draft = create_suggestion(
            &pool,
            &coordinator,
            SuggestionInput {
                kind: None,
                title: "Đề xuất nháp sẽ xoá".to_string(),
                detail: None,
                priority: None,
            },
        )
        .await
        .expect("create draft suggestion");
        delete_suggestion(&pool, &coordinator, &draft.id)
            .await
            .expect("proposer deletes own pending suggestion");
        let gone = get_suggestion(&pool, &manager, &draft.id)
            .await
            .expect_err("deleted suggestion hidden");
        assert_eq!(gone.code, "OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND");
    }

    #[tokio::test]
    #[ignore = "needs DATABASE_URL PostgreSQL (CI integration job)"]
    async fn other_center_is_isolated() {
        let pool = pool().await;
        let fixture = seed(&pool).await;
        let other = seed(&pool).await;
        let manager = caller(&fixture, &fixture.manager_id, "ACADEMIC_MANAGER");
        let other_manager = caller(&other, &other.manager_id, "ACADEMIC_MANAGER");

        let rule = create_rule(
            &pool,
            &manager,
            rule_input("viec-qua-han", "overdue_internal_tasks"),
        )
        .await
        .expect("create rule");
        let manual = create_suggestion(
            &pool,
            &manager,
            SuggestionInput {
                kind: None,
                title: "Đề xuất của trung tâm một".to_string(),
                detail: None,
                priority: None,
            },
        )
        .await
        .expect("create manual suggestion");
        let run = run_generation(&pool, &manager, None)
            .await
            .expect("run generation");

        let hidden = get_rule(&pool, &other_manager, &rule.id)
            .await
            .expect_err("other center cannot see the rule");
        assert_eq!(hidden.code, "OPERATIONS_ASSISTANT_RULE_NOT_FOUND");
        let hidden = get_suggestion(&pool, &other_manager, &manual.id)
            .await
            .expect_err("other center cannot see the suggestion");
        assert_eq!(hidden.code, "OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND");
        let hidden = get_run(&pool, &other_manager, &run.id)
            .await
            .expect_err("other center cannot see the run");
        assert_eq!(hidden.code, "OPERATIONS_ASSISTANT_RUN_NOT_FOUND");
        let hidden = approve_suggestion(&pool, &other_manager, &manual.id)
            .await
            .expect_err("other center cannot decide the suggestion");
        assert_eq!(hidden.code, "OPERATIONS_ASSISTANT_SUGGESTION_NOT_FOUND");

        // The same rule code is free in the other
        // center, and its summary stays empty.
        create_rule(
            &pool,
            &other_manager,
            rule_input("viec-qua-han", "overdue_internal_tasks"),
        )
        .await
        .expect("same code in other center");
        let other_summary = summary(&pool, &other_manager).await.expect("summary");
        assert_eq!(other_summary.rules_total, 1);
        assert_eq!(other_summary.suggestions_total, 0);
        assert_eq!(other_summary.runs_total, 0);
    }
}
