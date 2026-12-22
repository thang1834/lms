//! HTTP router assembly: health/readiness probes and domain routes as each
//! phase lands (auth first, in GĐ1).

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Serialize;
use sqlx::PgPool;
use utoipa::ToSchema;

use crate::config::AppConfig;
use crate::db;
use crate::http::metrics::{record_metrics, token_matches, HttpMetrics};
use crate::http::rate_limit::{auth_rate_limit, AuthRateLimiter};
use crate::http::{cors, request_context, request_timeout, ApiError};
use crate::modules::account_protection::handler as account_protection_handler;
use crate::modules::admin::handler as admin_handler;
use crate::modules::admissions_chatbot::handler as admissions_chatbot_handler;
use crate::modules::ai_tutor::handler as ai_tutor_handler;
use crate::modules::analytics::class_profit as class_profit_handler;
use crate::modules::analytics::handler as analytics_handler;
use crate::modules::analytics::operating_costs as operating_costs_handler;
use crate::modules::anti_abuse::handler as anti_abuse_handler;
use crate::modules::appointments::handler as appointments_handler;
use crate::modules::approvals::requests as approvals_handler;
use crate::modules::assignments::grading_suggestions as grading_suggestions_handler;
use crate::modules::assignments::handler as assignments_handler;
use crate::modules::assignments::voice_feedback as voice_feedback_handler;
use crate::modules::attendance::handler as attendance_handler;
use crate::modules::auth::handler as auth_handler;
use crate::modules::auto_scheduling::handler as auto_scheduling_handler;
use crate::modules::backup::handler as backup_handler;
use crate::modules::billing::handler as billing_handler;
use crate::modules::billing::invoices as invoices_handler;
use crate::modules::billing::practice_packs as practice_packs_handler;
use crate::modules::billing::refunds as refunds_handler;
use crate::modules::branding::handler as branding_handler;
use crate::modules::bulk_printing::handler as bulk_printing_handler;
use crate::modules::business_rules::rules as business_rules_handler;
use crate::modules::call_center::handler as call_center_handler;
use crate::modules::campus::handler as campus_handler;
use crate::modules::campus_map::handler as campus_map_handler;
use crate::modules::capstone::handler as capstone_handler;
use crate::modules::careers::handler as careers_handler;
use crate::modules::catalog::handler as catalog_handler;
use crate::modules::certificates::handler as certificates_handler;
use crate::modules::community::handler as community_handler;
use crate::modules::contracts::handler as contracts_handler;
use crate::modules::coordinator::crm_leads as crm_leads_handler;
use crate::modules::coordinator::handler as coordinator_handler;
use crate::modules::coordinator::internal_tasks as internal_tasks_handler;
use crate::modules::coordinator::student_profile as student_profile_handler;
use crate::modules::coordinator::surveys as surveys_handler;
use crate::modules::data_exchange::handler as data_exchange_handler;
use crate::modules::data_migration::handler as data_migration_handler;
use crate::modules::devices::handler as devices_handler;
use crate::modules::discounts::handler as discounts_handler;
use crate::modules::discussions::handler as discussions_handler;
use crate::modules::document_ocr::handler as document_ocr_handler;
use crate::modules::documents::library as documents_handler;
use crate::modules::equipment::handler as equipment_handler;
use crate::modules::exams::exam_client as exam_client_handler;
use crate::modules::exams::handler as exams_handler;
use crate::modules::exams::item_analysis as item_analysis_handler;
use crate::modules::exams::matrix as exam_matrix_handler;
use crate::modules::exams::offline as offline_exams_handler;
use crate::modules::exams::organization as bank_organization_handler;
use crate::modules::exams::proctoring as exam_proctoring_handler;
use crate::modules::feature_flags::handler as feature_flags_handler;
use crate::modules::forecast::handler as forecast_handler;
use crate::modules::franchise::handler as franchise_handler;
use crate::modules::grade_appeals::handler as grade_appeals_handler;
use crate::modules::landing_pages::handler as landing_pages_handler;
use crate::modules::learning_path::handler as learning_path_handler;
use crate::modules::legal_signing::handler as legal_signing_handler;
use crate::modules::lessons::handler as lessons_handler;
use crate::modules::loyalty::handler as loyalty_handler;
use crate::modules::meetings::handler as meetings_handler;
use crate::modules::notification_channels::handler as notification_channels_handler;
use crate::modules::notifications::handler as notifications_handler;
use crate::modules::notifications::realtime as notifications_realtime;
use crate::modules::observability::handler as observability_handler;
use crate::modules::offline_pwa::handler as offline_pwa_handler;
use crate::modules::operations_assistant::handler as operations_assistant_handler;
use crate::modules::payroll::handler as payroll_handler;
use crate::modules::performance::handler as performance_handler;
use crate::modules::platform::handler as platform_handler;
use crate::modules::portfolio::handler as portfolio_handler;
use crate::modules::privacy::consents as privacy_consents_handler;
use crate::modules::product_analytics::handler as product_analytics_handler;
use crate::modules::public_api::handler as public_api_handler;
use crate::modules::release_management::handler as release_handler;
use crate::modules::retail::handler as retail_handler;
use crate::modules::scheduling::handler as scheduling_handler;
use crate::modules::search::handler as search_handler;
use crate::modules::security_testing::handler as security_testing_handler;
use crate::modules::settings::handler as settings_handler;
use crate::modules::speaking_review::handler as speaking_review_handler;
use crate::modules::staff_kpi::handler as staff_kpi_handler;
use crate::modules::student_card::handler as student_card_handler;
use crate::modules::student_care::handler as student_care_handler;
use crate::modules::support::handler as support_handler;
use crate::modules::teacher::availability as availability_handler;
use crate::modules::teacher::handler as teacher_handler;
use crate::modules::teacher::leave_requests as leave_requests_handler;
use crate::modules::teacher::pedagogy as pedagogy_handler;
use crate::modules::teacher::substitute as substitute_handler;
use crate::modules::teacher::whiteboard as whiteboard_handler;
use crate::modules::teacher_group::handler as teacher_group_handler;
use crate::modules::teacher_matching::handler as teacher_matching_handler;
use crate::modules::teacher_recruitment::handler as teacher_recruitment_handler;
use crate::modules::trash::handler as trash_handler;

/// Shared state handed to every handler: the connection pool and the
/// validated runtime configuration (including auth secrets).
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<AppConfig>,
    /// RED metrics registry fed by the recording middleware and read by
    /// the `/metrics` handler.
    pub metrics: Arc<HttpMetrics>,
    /// Real-time notification hub (feature 98): pending
    /// WebSocket tickets and live sockets of this process.
    pub realtime: Arc<notifications_realtime::RealtimeHub>,
}

#[derive(Serialize, ToSchema)]
pub struct HealthResponse {
    pub status: &'static str,
    pub service: &'static str,
}

/// Liveness probe: the process is up and able to answer HTTP requests.
#[utoipa::path(
    get,
    path = "/health",
    tag = "system",
    description = "Liveness probe: the process is up and able to answer HTTP requests.",
    responses((status = 200, description = "Process is alive", body = HealthResponse))
)]
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok",
        service: "lms-backend",
    })
}

/// Readiness probe: the database is reachable. Migrations already ran at
/// startup before the server binds, so a successful ping also means the
/// schema is at the version this binary expects.
#[utoipa::path(
    get,
    path = "/ready",
    tag = "system",
    description = "Readiness probe: the database is reachable and migrations already ran at startup.",
    responses(
        (status = 200, description = "Ready to serve traffic", body = HealthResponse),
        (status = 503, description = "Database unreachable", body = HealthResponse)
    )
)]
pub async fn ready(State(state): State<AppState>) -> (StatusCode, Json<HealthResponse>) {
    match db::ping(&state.pool).await {
        Ok(()) => (
            StatusCode::OK,
            Json(HealthResponse {
                status: "ready",
                service: "lms-backend",
            }),
        ),
        Err(error) => {
            tracing::error!(%error, "readiness check failed: database unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "not_ready",
                    service: "lms-backend",
                }),
            )
        }
    }
}

/// Prometheus scrape endpoint (observability rules, section 3). Disabled
/// unless `METRICS_TOKEN` is configured — then it answers the same generic
/// 404 as an unknown route, so its existence is not advertised — and the
/// scraper must present that token as a bearer credential. The body is
/// Prometheus text, not the JSON envelope: scrapers do not speak envelope.
async fn metrics(State(state): State<AppState>, headers: HeaderMap) -> Result<Response, ApiError> {
    let Some(expected) = state.config.metrics_token.as_deref() else {
        return Err(ApiError::not_found());
    };
    let provided = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    match provided {
        Some(token) if token_matches(token, expected) => Ok(Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                "text/plain; version=0.0.4; charset=utf-8",
            )
            .body(axum::body::Body::from(
                state
                    .metrics
                    .render(state.pool.size(), state.pool.num_idle()),
            ))
            .expect("static metrics response must build")),
        _ => Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "AUTHENTICATION_REQUIRED",
            "A valid metrics token is required.",
        )),
    }
}

/// Generated `OpenAPI` document (ADR-0008). Opt-in per environment via
/// `OPENAPI_ENABLED` (security rules, section 7): when disabled it
/// answers the generic 404, so its existence is not advertised. The
/// document contains schema details only, never secrets.
async fn openapi_document(
    State(state): State<AppState>,
) -> Result<Json<utoipa::openapi::OpenApi>, ApiError> {
    if !state.config.openapi_enabled {
        return Err(ApiError::not_found());
    }
    Ok(Json(crate::openapi::document()))
}

/// Builds the application router with the shared state.
/// Builds the shared application state. Split from
/// [`router`] so `main` can hand the same state (pool,
/// configuration, real-time hub) to the background
/// notification scheduler before serving traffic.
pub fn build_state(pool: PgPool, config: AppConfig) -> AppState {
    AppState {
        pool,
        config: Arc::new(config),
        metrics: Arc::new(HttpMetrics::new()),
        realtime: Arc::new(notifications_realtime::RealtimeHub::new()),
    }
}

pub fn router(pool: PgPool, config: AppConfig) -> Router {
    router_with_state(build_state(pool, config))
}

/// Assembles the HTTP router around already-built state.
pub fn router_with_state(state: AppState) -> Router {
    let config = &state.config;
    let cors_allowed_origins = Arc::new(config.cors_allowed_origins.clone());
    let auth_rate_limiter = Arc::new(AuthRateLimiter::new(
        config.auth_rate_limit_max_requests,
        config.auth_rate_limit_window_seconds,
    ));
    let metrics_registry = Arc::clone(&state.metrics);
    let request_timeout_budget = std::time::Duration::from_secs(config.request_timeout_seconds);
    let hsts_max_age_seconds = config.hsts_max_age_seconds;
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/api/v1/openapi.json", get(openapi_document))
        .route("/api/v1/auth/login", post(auth_handler::login))
        .route("/api/v1/auth/register", post(auth_handler::register))
        .route("/api/v1/auth/verify-otp", post(auth_handler::verify_otp))
        .route("/api/v1/auth/activate", post(auth_handler::activate))
        .route(
            "/api/v1/auth/forgot-password",
            post(auth_handler::forgot_password),
        )
        .route(
            "/api/v1/auth/reset-password",
            post(auth_handler::reset_password),
        )
        .route("/api/v1/auth/refresh", post(auth_handler::refresh))
        .route(
            "/api/v1/auth/two-factor/setup",
            post(auth_handler::two_factor_setup),
        )
        .route(
            "/api/v1/auth/two-factor/confirm",
            post(auth_handler::two_factor_confirm),
        )
        .route(
            "/api/v1/auth/two-factor/disable",
            post(auth_handler::two_factor_disable),
        )
        .route(
            "/api/v1/auth/two-factor/verify",
            post(auth_handler::two_factor_verify),
        )
        .route("/api/v1/auth/logout", post(auth_handler::logout))
        .route(
            "/api/v1/auth/change-password",
            post(auth_handler::change_password),
        )
        .route(
            "/api/v1/auth/me",
            get(auth_handler::me).put(auth_handler::update_me),
        )
        .route("/api/v1/auth/sessions", get(auth_handler::list_sessions))
        .route(
            "/api/v1/auth/login-history",
            get(auth_handler::list_login_history),
        )
        .route(
            "/api/v1/auth/sessions/{id}",
            delete(auth_handler::revoke_session),
        )
        .route(
            "/api/v1/devices/register",
            post(devices_handler::register_device),
        )
        .route(
            "/api/v1/devices/version-check",
            post(devices_handler::check_app_version),
        )
        .route("/api/v1/devices", get(devices_handler::list_own_devices))
        .route(
            "/api/v1/devices/{id}/revoke",
            post(devices_handler::revoke_device),
        )
        .route(
            "/api/v1/devices/{id}/activate",
            post(devices_handler::activate_device),
        )
        .route(
            "/api/v1/admin/devices",
            get(devices_handler::list_admin_devices),
        )
        .route(
            "/api/v1/app-version-policies",
            get(devices_handler::list_app_version_policies),
        )
        .route(
            "/api/v1/admin/app-version-policies/{platform}",
            put(devices_handler::upsert_app_version_policy),
        )
        .route(
            "/api/v1/auth/captcha/challenge",
            post(anti_abuse_handler::issue_captcha_challenge),
        )
        .route(
            "/api/v1/anti-abuse/policy",
            get(anti_abuse_handler::get_anti_abuse_policy),
        )
        .route(
            "/api/v1/admin/anti-abuse/policy",
            put(anti_abuse_handler::upsert_anti_abuse_policy),
        )
        .route(
            "/api/v1/quizzes/{id}/exam-otp/request",
            post(anti_abuse_handler::request_exam_otp),
        )
        .route(
            "/api/v1/quizzes/{id}/exam-otp/verify",
            post(anti_abuse_handler::verify_exam_otp),
        )
        .route(
            "/api/v1/item-analysis/overview",
            get(item_analysis_handler::get_item_analysis_overview),
        )
        .route(
            "/api/v1/item-analysis/questions",
            get(item_analysis_handler::list_item_analysis_questions),
        )
        .route(
            "/api/v1/item-analysis/quizzes/{quizId}",
            get(item_analysis_handler::get_quiz_item_analysis),
        )
        .route(
            "/api/v1/item-analysis/classes/{classId}",
            get(item_analysis_handler::get_class_item_analysis),
        )
        .route(
            "/api/v1/exam-proctoring/board",
            get(exam_proctoring_handler::get_proctoring_board),
        )
        .route(
            "/api/v1/exam-proctoring/summary",
            get(exam_proctoring_handler::get_proctoring_summary),
        )
        .route(
            "/api/v1/exam-proctoring/attempts/{id}/pause",
            post(exam_proctoring_handler::pause_attempt),
        )
        .route(
            "/api/v1/exam-proctoring/attempts/{id}/resume",
            post(exam_proctoring_handler::resume_attempt),
        )
        .route(
            "/api/v1/exam-proctoring/attempts/{id}/reassign",
            post(exam_proctoring_handler::reassign_attempt),
        )
        .route(
            "/api/v1/exam-proctoring/attempts/{id}/force-submit",
            post(exam_proctoring_handler::force_submit_attempt),
        )
        .route(
            "/api/v1/exam-client/sessions",
            get(exam_client_handler::list_own_exam_client_sessions)
                .post(exam_client_handler::start_exam_client_session),
        )
        .route(
            "/api/v1/exam-client/supervision",
            get(exam_client_handler::list_exam_client_supervision),
        )
        .route(
            "/api/v1/exam-client/sessions/{id}",
            get(exam_client_handler::get_exam_client_session),
        )
        .route(
            "/api/v1/exam-client/sessions/{id}/heartbeat",
            post(exam_client_handler::heartbeat_exam_client_session),
        )
        .route(
            "/api/v1/exam-client/sessions/{id}/events",
            get(exam_client_handler::list_exam_client_events)
                .post(exam_client_handler::report_exam_client_event),
        )
        .route(
            "/api/v1/exam-client/sessions/{id}/end",
            post(exam_client_handler::end_exam_client_session),
        )
        .route(
            "/api/v1/admin/users",
            get(admin_handler::list_users).post(admin_handler::create_user),
        )
        .route(
            "/api/v1/admin/users/{id}/roles",
            put(admin_handler::update_user_roles),
        )
        .route(
            "/api/v1/admin/users/{id}/status",
            put(admin_handler::update_user_status),
        )
        .route(
            "/api/v1/admin/users/{id}/reset-password",
            post(admin_handler::reset_user_password),
        )
        .route(
            "/api/v1/admin/users/{id}/invite",
            post(admin_handler::invite_user),
        )
        .route(
            "/api/v1/admin/users/{id}/sessions",
            get(admin_handler::list_user_sessions),
        )
        .route(
            "/api/v1/admin/audit-logs",
            get(admin_handler::list_audit_logs),
        )
        .route(
            "/api/v1/admin/audit-logs/export",
            get(admin_handler::export_audit_logs),
        )
        .route(
            "/api/v1/admin/students",
            post(admin_handler::create_student),
        )
        .route(
            "/api/v1/admin/students/bulk-import",
            post(admin_handler::bulk_import_students),
        )
        .route(
            "/api/v1/admin/parents/link-student",
            post(admin_handler::link_parent_student),
        )
        .route(
            "/api/v1/platform/service-plans",
            get(platform_handler::list_service_plans).post(platform_handler::create_service_plan),
        )
        .route(
            "/api/v1/platform/service-plans/{id}",
            put(platform_handler::update_service_plan),
        )
        .route(
            "/api/v1/platform/centers",
            get(platform_handler::list_centers).post(platform_handler::create_center),
        )
        .route(
            "/api/v1/platform/centers/{id}",
            put(platform_handler::update_center),
        )
        .route(
            "/api/v1/campuses",
            get(campus_handler::list_campuses).post(campus_handler::create_campus),
        )
        .route(
            "/api/v1/campuses/{id}",
            get(campus_handler::get_campus)
                .put(campus_handler::update_campus)
                .delete(campus_handler::delete_campus),
        )
        .route(
            "/api/v1/rooms",
            get(campus_handler::list_rooms).post(campus_handler::create_room),
        )
        .route(
            "/api/v1/rooms/{id}",
            get(campus_handler::get_room)
                .put(campus_handler::update_room)
                .delete(campus_handler::delete_room),
        )
        .route(
            "/api/v1/subjects",
            get(catalog_handler::list_subjects).post(catalog_handler::create_subject),
        )
        .route(
            "/api/v1/subjects/{id}",
            get(catalog_handler::get_subject)
                .put(catalog_handler::update_subject)
                .delete(catalog_handler::delete_subject),
        )
        .route(
            "/api/v1/courses",
            get(catalog_handler::list_courses).post(catalog_handler::create_course),
        )
        .route(
            "/api/v1/courses/{id}",
            get(catalog_handler::get_course)
                .put(catalog_handler::update_course)
                .delete(catalog_handler::delete_course),
        )
        .route(
            "/api/v1/classes",
            get(scheduling_handler::list_classes).post(scheduling_handler::create_class),
        )
        .route(
            "/api/v1/classes/{id}",
            get(scheduling_handler::get_class)
                .put(scheduling_handler::update_class)
                .delete(scheduling_handler::delete_class),
        )
        .route(
            "/api/v1/classes/{id}/sessions",
            get(scheduling_handler::list_sessions).post(scheduling_handler::create_session),
        )
        .route(
            "/api/v1/classes/{id}/sessions/generate",
            post(scheduling_handler::generate_sessions),
        )
        .route(
            "/api/v1/sessions/{id}",
            put(scheduling_handler::update_session).delete(scheduling_handler::delete_session),
        )
        .route(
            "/api/v1/sessions/{id}/reschedule",
            put(scheduling_handler::reschedule_session),
        )
        .route(
            "/api/v1/rooms/conflicts",
            get(scheduling_handler::room_conflicts),
        )
        .route(
            "/api/v1/classes/{id}/students",
            get(scheduling_handler::list_class_students)
                .post(scheduling_handler::create_enrollment),
        )
        .route(
            "/api/v1/classes/{id}/students/{studentId}",
            delete(scheduling_handler::delete_enrollment),
        )
        .route(
            "/api/v1/admin/classes/{id}/students/bulk",
            post(scheduling_handler::bulk_enroll_students),
        )
        .route(
            "/api/v1/sessions/{id}/attendance",
            get(attendance_handler::get_session_attendance)
                .put(attendance_handler::mark_session_attendance),
        )
        .route(
            "/api/v1/sessions/{id}/feedback",
            get(attendance_handler::get_session_feedback)
                .post(attendance_handler::create_session_feedback),
        )
        .route(
            "/api/v1/attendance/teacher-checkin",
            post(attendance_handler::teacher_checkin),
        )
        .route(
            "/api/v1/attendance/teacher-checkout",
            post(attendance_handler::teacher_checkout),
        )
        .route(
            "/api/v1/attendance/my-timesheet",
            get(attendance_handler::list_my_timesheet),
        )
        .route(
            "/api/v1/sessions/{id}/timesheet",
            get(attendance_handler::get_session_timesheet),
        )
        .route(
            "/api/v1/sessions/{id}/attendance/qr-code",
            post(attendance_handler::create_attendance_qr_code),
        )
        .route(
            "/api/v1/attendance/qr-checkin",
            post(attendance_handler::qr_checkin),
        )
        .route(
            "/api/v1/attendance/my-children",
            get(attendance_handler::list_my_children),
        )
        .route(
            "/api/v1/attendance/children/{studentId}",
            get(attendance_handler::get_child_attendance),
        )
        .route(
            "/api/v1/attendance/alerts",
            get(attendance_handler::list_attendance_alerts),
        )
        .route(
            "/api/v1/admin/analytics/kpis",
            get(analytics_handler::analytics_kpis),
        )
        .route(
            "/api/v1/admin/analytics/teachers",
            get(analytics_handler::analytics_teachers),
        )
        .route(
            "/api/v1/admin/analytics/churn-risk",
            get(analytics_handler::analytics_churn_risk),
        )
        .route(
            "/api/v1/admin/analytics/operating-costs",
            get(operating_costs_handler::list_operating_costs)
                .post(operating_costs_handler::record_operating_cost),
        )
        .route(
            "/api/v1/admin/analytics/operating-costs/budgets",
            put(operating_costs_handler::set_operating_cost_budget),
        )
        .route(
            "/api/v1/admin/analytics/operating-costs/summary",
            get(operating_costs_handler::operating_cost_summary),
        )
        .route(
            "/api/v1/admin/analytics/class-profits",
            get(class_profit_handler::class_profit_report),
        )
        .route(
            "/api/v1/admin/analytics/class-profits/{classId}",
            get(class_profit_handler::class_profit_detail),
        )
        .route(
            "/api/v1/admin/backup-runs",
            get(backup_handler::list_backup_runs).post(backup_handler::record_backup_run),
        )
        .route(
            "/api/v1/admin/restore-drills",
            post(backup_handler::record_restore_drill),
        )
        .route(
            "/api/v1/admin/backup-status",
            get(backup_handler::backup_status),
        )
        .route("/api/v1/search", get(search_handler::global_search))
        .route(
            "/api/v1/coordinator/internal-tasks",
            get(internal_tasks_handler::list_internal_tasks)
                .post(internal_tasks_handler::create_internal_task),
        )
        .route(
            "/api/v1/coordinator/internal-tasks/summary",
            get(internal_tasks_handler::internal_task_summary),
        )
        .route(
            "/api/v1/coordinator/internal-tasks/{id}",
            put(internal_tasks_handler::update_internal_task),
        )
        .route(
            "/api/v1/coordinator/internal-tasks/{id}/status",
            post(internal_tasks_handler::update_internal_task_status),
        )
        .route(
            "/api/v1/coordinator/crm-leads",
            get(crm_leads_handler::list_crm_leads).post(crm_leads_handler::create_crm_lead),
        )
        .route(
            "/api/v1/coordinator/crm-leads/summary",
            get(crm_leads_handler::crm_lead_summary),
        )
        .route(
            "/api/v1/coordinator/crm-leads/{id}",
            get(crm_leads_handler::get_crm_lead).put(crm_leads_handler::update_crm_lead),
        )
        .route(
            "/api/v1/coordinator/crm-leads/{id}/status",
            post(crm_leads_handler::update_crm_lead_status),
        )
        .route(
            "/api/v1/coordinator/surveys",
            get(surveys_handler::list_surveys).post(surveys_handler::create_survey),
        )
        .route(
            "/api/v1/coordinator/surveys/{id}",
            get(surveys_handler::get_survey).put(surveys_handler::update_survey),
        )
        .route(
            "/api/v1/coordinator/surveys/{id}/status",
            post(surveys_handler::update_survey_status),
        )
        .route(
            "/api/v1/coordinator/surveys/{id}/responses",
            post(surveys_handler::submit_survey_response),
        )
        .route(
            "/api/v1/coordinator/surveys/{id}/summary",
            get(surveys_handler::survey_summary),
        )
        .route(
            "/api/v1/coordinator/student-profiles",
            get(student_profile_handler::list_student_profiles),
        )
        .route(
            "/api/v1/coordinator/student-profiles/{studentId}",
            get(student_profile_handler::get_student_profile),
        )
        .route(
            "/api/v1/coordinator/student-profiles/{studentId}/notes",
            post(student_profile_handler::create_student_profile_note),
        )
        .route(
            "/api/v1/coordinator/student-profiles/{studentId}/notes/{noteId}",
            put(student_profile_handler::update_student_profile_note),
        )
        .route(
            "/api/v1/privacy/consents",
            get(privacy_consents_handler::list_privacy_consents)
                .post(privacy_consents_handler::create_privacy_consent),
        )
        .route(
            "/api/v1/privacy/consents/summary",
            get(privacy_consents_handler::privacy_consent_summary),
        )
        .route(
            "/api/v1/privacy/consents/{id}/revoke",
            post(privacy_consents_handler::revoke_privacy_consent),
        )
        .route(
            "/api/v1/support/articles",
            get(support_handler::list_help_articles).post(support_handler::create_help_article),
        )
        .route(
            "/api/v1/support/articles/{id}",
            put(support_handler::update_help_article),
        )
        .route(
            "/api/v1/support/tickets",
            get(support_handler::list_support_tickets).post(support_handler::create_support_ticket),
        )
        .route(
            "/api/v1/support/tickets/{id}",
            get(support_handler::get_support_ticket),
        )
        .route(
            "/api/v1/support/tickets/{id}/messages",
            post(support_handler::create_support_ticket_message),
        )
        .route(
            "/api/v1/support/tickets/{id}/status",
            put(support_handler::update_support_ticket_status),
        )
        .route(
            "/api/v1/support/summary",
            get(support_handler::support_summary),
        )
        .route(
            "/api/v1/product-analytics/events",
            post(product_analytics_handler::record_product_analytics_events),
        )
        .route(
            "/api/v1/product-analytics/catalog",
            get(product_analytics_handler::product_analytics_catalog),
        )
        .route(
            "/api/v1/product-analytics/summary",
            get(product_analytics_handler::product_analytics_summary),
        )
        .route(
            "/api/v1/product-analytics/funnels",
            get(product_analytics_handler::product_analytics_funnels),
        )
        .route(
            "/api/v1/staff-attendance/check-in",
            post(staff_kpi_handler::staff_check_in),
        )
        .route(
            "/api/v1/staff-attendance/check-out",
            post(staff_kpi_handler::staff_check_out),
        )
        .route(
            "/api/v1/staff-attendance/records",
            get(staff_kpi_handler::list_staff_work_records)
                .post(staff_kpi_handler::create_staff_work_record),
        )
        .route(
            "/api/v1/staff-attendance/records/{id}",
            put(staff_kpi_handler::update_staff_work_record),
        )
        .route(
            "/api/v1/staff-kpi/targets",
            get(staff_kpi_handler::list_staff_kpi_targets)
                .post(staff_kpi_handler::create_staff_kpi_target),
        )
        .route(
            "/api/v1/staff-kpi/targets/{id}",
            put(staff_kpi_handler::update_staff_kpi_target),
        )
        .route(
            "/api/v1/staff-kpi/summary",
            get(staff_kpi_handler::staff_kpi_summary),
        )
        .route(
            "/api/v1/learning-paths",
            get(learning_path_handler::list_learning_paths)
                .post(learning_path_handler::create_learning_path),
        )
        .route(
            "/api/v1/learning-paths/summary",
            get(learning_path_handler::learning_path_summary),
        )
        .route(
            "/api/v1/learning-paths/{id}",
            get(learning_path_handler::get_learning_path)
                .put(learning_path_handler::update_learning_path),
        )
        .route(
            "/api/v1/learning-paths/{id}/steps",
            get(learning_path_handler::list_learning_path_steps)
                .post(learning_path_handler::create_learning_path_step),
        )
        .route(
            "/api/v1/learning-paths/{id}/next",
            get(learning_path_handler::learning_path_next_step),
        )
        .route(
            "/api/v1/learning-paths/steps/{id}",
            put(learning_path_handler::update_learning_path_step),
        )
        .route(
            "/api/v1/community/threads",
            get(community_handler::list_community_threads)
                .post(community_handler::create_community_thread),
        )
        .route(
            "/api/v1/community/threads/{id}",
            get(community_handler::get_community_thread)
                .put(community_handler::update_community_thread),
        )
        .route(
            "/api/v1/community/threads/{id}/replies",
            get(community_handler::list_community_replies)
                .post(community_handler::create_community_reply),
        )
        .route(
            "/api/v1/community/replies/{id}",
            put(community_handler::update_community_reply),
        )
        .route(
            "/api/v1/community/events",
            get(community_handler::list_community_events)
                .post(community_handler::create_community_event),
        )
        .route(
            "/api/v1/community/events/{id}",
            get(community_handler::get_community_event)
                .put(community_handler::update_community_event),
        )
        .route(
            "/api/v1/community/events/{id}/register",
            post(community_handler::register_community_event),
        )
        .route(
            "/api/v1/community/events/{id}/cancel-registration",
            post(community_handler::cancel_community_event_registration),
        )
        .route(
            "/api/v1/community/events/{id}/registrations",
            get(community_handler::list_community_event_registrations),
        )
        .route(
            "/api/v1/community/registrations/{id}",
            put(community_handler::update_community_registration),
        )
        .route(
            "/api/v1/community/summary",
            get(community_handler::community_summary),
        )
        .route(
            "/api/v1/retail/items",
            get(retail_handler::list_retail_items).post(retail_handler::create_retail_item),
        )
        .route(
            "/api/v1/retail/items/{id}",
            get(retail_handler::get_retail_item).put(retail_handler::update_retail_item),
        )
        .route(
            "/api/v1/retail/items/{id}/stock-movements",
            get(retail_handler::list_retail_stock_movements)
                .post(retail_handler::create_retail_stock_movement),
        )
        .route(
            "/api/v1/retail/sales",
            get(retail_handler::list_retail_sales).post(retail_handler::create_retail_sale),
        )
        .route(
            "/api/v1/retail/sales/{id}",
            get(retail_handler::get_retail_sale),
        )
        .route(
            "/api/v1/retail/sales/{id}/cancel",
            post(retail_handler::cancel_retail_sale),
        )
        .route(
            "/api/v1/retail/summary",
            get(retail_handler::retail_summary),
        )
        .route(
            "/api/v1/student-cards",
            get(student_card_handler::list_student_cards)
                .post(student_card_handler::create_student_card),
        )
        .route(
            "/api/v1/student-cards/summary",
            get(student_card_handler::access_summary),
        )
        .route(
            "/api/v1/student-cards/{id}",
            get(student_card_handler::get_student_card)
                .put(student_card_handler::update_student_card),
        )
        .route(
            "/api/v1/student-cards/{id}/replace",
            post(student_card_handler::replace_student_card),
        )
        .route(
            "/api/v1/student-cards/{id}/access-events",
            get(student_card_handler::list_student_card_access_events),
        )
        .route(
            "/api/v1/access-events",
            get(student_card_handler::list_access_events)
                .post(student_card_handler::create_access_event),
        )
        .route(
            "/api/v1/equipment",
            get(equipment_handler::list_equipment).post(equipment_handler::create_equipment),
        )
        .route(
            "/api/v1/equipment/summary",
            get(equipment_handler::equipment_summary),
        )
        .route(
            "/api/v1/equipment/loans",
            get(equipment_handler::list_loans),
        )
        .route(
            "/api/v1/equipment/loans/{loanId}/return",
            post(equipment_handler::return_loan),
        )
        .route(
            "/api/v1/equipment/{id}",
            get(equipment_handler::get_equipment)
                .put(equipment_handler::update_equipment)
                .delete(equipment_handler::delete_equipment),
        )
        .route(
            "/api/v1/equipment/{id}/loans",
            post(equipment_handler::create_loan),
        )
        .route(
            "/api/v1/grade-appeals",
            get(grade_appeals_handler::list_grade_appeals)
                .post(grade_appeals_handler::create_grade_appeal),
        )
        .route(
            "/api/v1/grade-appeals/eligible",
            get(grade_appeals_handler::list_eligible_grade_appeal_targets),
        )
        .route(
            "/api/v1/grade-appeals/{id}",
            get(grade_appeals_handler::get_grade_appeal),
        )
        .route(
            "/api/v1/grade-appeals/{id}/decide",
            post(grade_appeals_handler::decide_grade_appeal),
        )
        .route(
            "/api/v1/grade-appeals/{id}/withdraw",
            post(grade_appeals_handler::withdraw_grade_appeal),
        )
        .route(
            "/api/v1/teacher-matching/competencies",
            get(teacher_matching_handler::list_competencies)
                .post(teacher_matching_handler::create_competency),
        )
        .route(
            "/api/v1/teacher-matching/competencies/{id}",
            put(teacher_matching_handler::update_competency)
                .delete(teacher_matching_handler::delete_competency),
        )
        .route(
            "/api/v1/teacher-matching/classes",
            get(teacher_matching_handler::list_matchable_classes),
        )
        .route(
            "/api/v1/teacher-matching/classes/{classId}/candidates",
            get(teacher_matching_handler::list_candidates),
        )
        .route(
            "/api/v1/teacher-matching/classes/{classId}/assign",
            post(teacher_matching_handler::assign_teacher),
        )
        .route(
            "/api/v1/teacher-matching/assignments",
            get(teacher_matching_handler::list_assignments),
        )
        .route(
            "/api/v1/teacher-matching/summary",
            get(teacher_matching_handler::matching_summary),
        )
        .route(
            "/api/v1/data-migrations",
            get(data_migration_handler::list_data_migration_batches)
                .post(data_migration_handler::create_data_migration_batch),
        )
        .route(
            "/api/v1/data-migrations/summary",
            get(data_migration_handler::data_migration_summary),
        )
        .route(
            "/api/v1/data-migrations/{id}",
            get(data_migration_handler::get_data_migration_batch)
                .put(data_migration_handler::update_data_migration_batch)
                .delete(data_migration_handler::delete_data_migration_batch),
        )
        .route(
            "/api/v1/data-migrations/{id}/start",
            post(data_migration_handler::start_data_migration_batch),
        )
        .route(
            "/api/v1/data-migrations/{id}/parallel-run",
            post(data_migration_handler::start_data_migration_parallel_run),
        )
        .route(
            "/api/v1/data-migrations/{id}/sign-off",
            post(data_migration_handler::sign_off_data_migration_batch),
        )
        .route(
            "/api/v1/data-migrations/{id}/rollback",
            post(data_migration_handler::rollback_data_migration_batch),
        )
        .route(
            "/api/v1/data-migrations/{id}/cancel",
            post(data_migration_handler::cancel_data_migration_batch),
        )
        .route(
            "/api/v1/data-migrations/{id}/lines",
            get(data_migration_handler::list_data_migration_lines)
                .post(data_migration_handler::upsert_data_migration_line),
        )
        .route(
            "/api/v1/data-migrations/{id}/lines/{lineId}",
            delete(data_migration_handler::delete_data_migration_line),
        )
        .route(
            "/api/v1/data-migrations/{id}/minutes",
            get(data_migration_handler::list_data_migration_minutes)
                .post(data_migration_handler::create_data_migration_minute),
        )
        .route(
            "/api/v1/releases",
            get(release_handler::list_releases).post(release_handler::create_release),
        )
        .route(
            "/api/v1/releases/summary",
            get(release_handler::release_summary),
        )
        .route(
            "/api/v1/releases/{id}",
            get(release_handler::get_release)
                .put(release_handler::update_release)
                .delete(release_handler::delete_release),
        )
        .route(
            "/api/v1/releases/{id}/submit",
            post(release_handler::submit_release),
        )
        .route(
            "/api/v1/releases/{id}/approve",
            post(release_handler::approve_release),
        )
        .route(
            "/api/v1/releases/{id}/return",
            post(release_handler::return_release),
        )
        .route(
            "/api/v1/releases/{id}/record-release",
            post(release_handler::record_release),
        )
        .route(
            "/api/v1/releases/{id}/rollback",
            post(release_handler::rollback_release),
        )
        .route(
            "/api/v1/releases/{id}/cancel",
            post(release_handler::cancel_release),
        )
        .route(
            "/api/v1/releases/{id}/checks",
            get(release_handler::list_release_checks).post(release_handler::upsert_release_check),
        )
        .route(
            "/api/v1/releases/{id}/checks/{checkId}",
            delete(release_handler::delete_release_check),
        )
        .route(
            "/api/v1/releases/{id}/minutes",
            get(release_handler::list_release_minutes).post(release_handler::create_release_minute),
        )
        .route(
            "/api/v1/appointments",
            get(appointments_handler::list_appointments)
                .post(appointments_handler::create_appointment),
        )
        .route(
            "/api/v1/appointments/summary",
            get(appointments_handler::appointment_summary),
        )
        .route(
            "/api/v1/appointments/{id}",
            get(appointments_handler::get_appointment)
                .put(appointments_handler::update_appointment)
                .delete(appointments_handler::delete_appointment),
        )
        .route(
            "/api/v1/appointments/{id}/confirm",
            post(appointments_handler::confirm_appointment),
        )
        .route(
            "/api/v1/appointments/{id}/complete",
            post(appointments_handler::complete_appointment),
        )
        .route(
            "/api/v1/appointments/{id}/no-show",
            post(appointments_handler::no_show_appointment),
        )
        .route(
            "/api/v1/appointments/{id}/cancel",
            post(appointments_handler::cancel_appointment),
        )
        .route(
            "/api/v1/careers/alumni",
            get(careers_handler::list_alumni).post(careers_handler::create_alumni),
        )
        .route(
            "/api/v1/careers/alumni/{id}",
            get(careers_handler::get_alumni)
                .put(careers_handler::update_alumni)
                .delete(careers_handler::delete_alumni),
        )
        .route(
            "/api/v1/careers/jobs",
            get(careers_handler::list_jobs).post(careers_handler::create_job),
        )
        .route(
            "/api/v1/careers/jobs/{id}",
            get(careers_handler::get_job)
                .put(careers_handler::update_job)
                .delete(careers_handler::delete_job),
        )
        .route(
            "/api/v1/careers/jobs/{id}/publish",
            post(careers_handler::publish_job),
        )
        .route(
            "/api/v1/careers/jobs/{id}/close",
            post(careers_handler::close_job),
        )
        .route(
            "/api/v1/careers/applications",
            get(careers_handler::list_applications).post(careers_handler::create_application),
        )
        .route(
            "/api/v1/careers/applications/{id}/status",
            put(careers_handler::update_application_status),
        )
        .route(
            "/api/v1/careers/summary",
            get(careers_handler::careers_summary),
        )
        .route(
            "/api/v1/portfolio/entries",
            get(portfolio_handler::list_entries).post(portfolio_handler::create_entry),
        )
        .route(
            "/api/v1/portfolio/entries/{id}",
            get(portfolio_handler::get_entry)
                .put(portfolio_handler::update_entry)
                .delete(portfolio_handler::delete_entry),
        )
        .route(
            "/api/v1/portfolio/entries/{id}/publish",
            post(portfolio_handler::publish_entry),
        )
        .route(
            "/api/v1/portfolio/entries/{id}/archive",
            post(portfolio_handler::archive_entry),
        )
        .route(
            "/api/v1/portfolio/entries/{id}/endorsements",
            get(portfolio_handler::list_endorsements).post(portfolio_handler::create_endorsement),
        )
        .route(
            "/api/v1/portfolio/entries/{id}/endorsements/{endorsementId}",
            delete(portfolio_handler::delete_endorsement),
        )
        .route(
            "/api/v1/portfolio/summary",
            get(portfolio_handler::portfolio_summary),
        )
        .route(
            "/api/v1/forecasts",
            get(forecast_handler::list_runs).post(forecast_handler::create_run),
        )
        .route(
            "/api/v1/forecasts/summary",
            get(forecast_handler::forecast_summary),
        )
        .route(
            "/api/v1/forecasts/{id}",
            get(forecast_handler::get_run).delete(forecast_handler::delete_run),
        )
        .route(
            "/api/v1/forecasts/{id}/refresh-actuals",
            post(forecast_handler::refresh_actuals),
        )
        .route(
            "/api/v1/forecasts/{id}/archive",
            post(forecast_handler::archive_run),
        )
        .route(
            "/api/v1/print-batches",
            get(bulk_printing_handler::list_batches).post(bulk_printing_handler::create_batch),
        )
        .route(
            "/api/v1/print-batches/summary",
            get(bulk_printing_handler::print_summary),
        )
        .route(
            "/api/v1/print-batches/{id}",
            get(bulk_printing_handler::get_batch).delete(bulk_printing_handler::delete_batch),
        )
        .route(
            "/api/v1/print-batches/{id}/queue",
            post(bulk_printing_handler::queue_batch),
        )
        .route(
            "/api/v1/print-batches/{id}/start",
            post(bulk_printing_handler::start_batch),
        )
        .route(
            "/api/v1/print-batches/{id}/complete",
            post(bulk_printing_handler::complete_batch),
        )
        .route(
            "/api/v1/print-batches/{id}/cancel",
            post(bulk_printing_handler::cancel_batch),
        )
        .route(
            "/api/v1/print-batches/{id}/items/{itemId}/status",
            post(bulk_printing_handler::set_item_status),
        )
        .route(
            "/api/v1/transport-routes",
            get(student_care_handler::list_routes).post(student_care_handler::create_route),
        )
        .route(
            "/api/v1/transport-routes/{id}",
            get(student_care_handler::get_route).delete(student_care_handler::delete_route),
        )
        .route(
            "/api/v1/transport-routes/{id}/activate",
            post(student_care_handler::activate_route),
        )
        .route(
            "/api/v1/transport-routes/{id}/suspend",
            post(student_care_handler::suspend_route),
        )
        .route(
            "/api/v1/transport-routes/{id}/archive",
            post(student_care_handler::archive_route),
        )
        .route(
            "/api/v1/transport-routes/{id}/passengers",
            post(student_care_handler::add_passenger),
        )
        .route(
            "/api/v1/transport-routes/{id}/passengers/{passengerId}/status",
            post(student_care_handler::set_passenger_status),
        )
        .route(
            "/api/v1/boarding-records",
            get(student_care_handler::list_boarding).post(student_care_handler::create_boarding),
        )
        .route(
            "/api/v1/boarding-records/{id}",
            delete(student_care_handler::delete_boarding),
        )
        .route(
            "/api/v1/boarding-records/{id}/status",
            post(student_care_handler::set_boarding_status),
        )
        .route(
            "/api/v1/medical-records",
            get(student_care_handler::list_medical).post(student_care_handler::create_medical),
        )
        .route(
            "/api/v1/medical-records/{id}/status",
            post(student_care_handler::set_medical_status),
        )
        .route(
            "/api/v1/student-care/summary",
            get(student_care_handler::care_summary),
        )
        .route(
            "/api/v1/client-experience/settings",
            get(offline_pwa_handler::get_settings).put(offline_pwa_handler::update_settings),
        )
        .route(
            "/api/v1/client-experience/preferences/me",
            get(offline_pwa_handler::get_preferences).put(offline_pwa_handler::update_preferences),
        )
        .route(
            "/api/v1/client-experience/sync-batches",
            get(offline_pwa_handler::list_sync_batches)
                .post(offline_pwa_handler::register_sync_batch),
        )
        .route(
            "/api/v1/client-experience/sync-batches/{id}",
            get(offline_pwa_handler::get_sync_batch),
        )
        .route(
            "/api/v1/client-experience/sync-batches/{id}/outcome",
            post(offline_pwa_handler::report_sync_batch_outcome),
        )
        .route(
            "/api/v1/client-experience/summary",
            get(offline_pwa_handler::client_experience_summary),
        )
        .route(
            "/api/v1/public-api/api-keys",
            get(public_api_handler::list_api_keys).post(public_api_handler::create_api_key),
        )
        .route(
            "/api/v1/public-api/api-keys/{id}",
            get(public_api_handler::get_api_key),
        )
        .route(
            "/api/v1/public-api/api-keys/{id}/revoke",
            post(public_api_handler::revoke_api_key),
        )
        .route(
            "/api/v1/public-api/api-keys/{id}/rotate",
            post(public_api_handler::rotate_api_key),
        )
        .route(
            "/api/v1/public-api/webhook-endpoints",
            get(public_api_handler::list_webhook_endpoints)
                .post(public_api_handler::create_webhook_endpoint),
        )
        .route(
            "/api/v1/public-api/webhook-endpoints/{id}",
            get(public_api_handler::get_webhook_endpoint),
        )
        .route(
            "/api/v1/public-api/webhook-endpoints/{id}/pause",
            post(public_api_handler::pause_webhook_endpoint),
        )
        .route(
            "/api/v1/public-api/webhook-endpoints/{id}/resume",
            post(public_api_handler::resume_webhook_endpoint),
        )
        .route(
            "/api/v1/public-api/webhook-endpoints/{id}/rotate-secret",
            post(public_api_handler::rotate_webhook_secret),
        )
        .route(
            "/api/v1/public-api/webhook-deliveries",
            get(public_api_handler::list_webhook_deliveries)
                .post(public_api_handler::enqueue_webhook_delivery),
        )
        .route(
            "/api/v1/public-api/webhook-deliveries/{id}",
            get(public_api_handler::get_webhook_delivery),
        )
        .route(
            "/api/v1/public-api/webhook-deliveries/{id}/attempt",
            post(public_api_handler::record_webhook_delivery_attempt),
        )
        .route(
            "/api/v1/public-api/webhook-deliveries/{id}/cancel",
            post(public_api_handler::cancel_webhook_delivery),
        )
        .route(
            "/api/v1/public-api/webhook-deliveries/{id}/retry",
            post(public_api_handler::retry_webhook_delivery),
        )
        .route(
            "/api/v1/loyalty/settings",
            get(loyalty_handler::get_settings).put(loyalty_handler::update_settings),
        )
        .route(
            "/api/v1/loyalty/referral-codes",
            get(loyalty_handler::list_referral_codes).post(loyalty_handler::create_referral_code),
        )
        .route(
            "/api/v1/loyalty/referral-codes/{id}",
            get(loyalty_handler::get_referral_code),
        )
        .route(
            "/api/v1/loyalty/referral-codes/{id}/pause",
            post(loyalty_handler::pause_referral_code),
        )
        .route(
            "/api/v1/loyalty/referral-codes/{id}/resume",
            post(loyalty_handler::resume_referral_code),
        )
        .route(
            "/api/v1/loyalty/referral-codes/{id}/revoke",
            post(loyalty_handler::revoke_referral_code),
        )
        .route(
            "/api/v1/loyalty/referrals",
            get(loyalty_handler::list_referrals).post(loyalty_handler::create_referral),
        )
        .route(
            "/api/v1/loyalty/referrals/{id}",
            get(loyalty_handler::get_referral),
        )
        .route(
            "/api/v1/loyalty/referrals/{id}/qualify",
            post(loyalty_handler::qualify_referral),
        )
        .route(
            "/api/v1/loyalty/referrals/{id}/reward",
            post(loyalty_handler::reward_referral),
        )
        .route(
            "/api/v1/loyalty/referrals/{id}/reject",
            post(loyalty_handler::reject_referral),
        )
        .route(
            "/api/v1/loyalty/referrals/{id}/cancel",
            post(loyalty_handler::cancel_referral),
        )
        .route(
            "/api/v1/loyalty/accounts",
            get(loyalty_handler::list_point_accounts),
        )
        .route(
            "/api/v1/loyalty/point-entries",
            get(loyalty_handler::list_point_entries),
        )
        .route(
            "/api/v1/loyalty/point-entries/adjust",
            post(loyalty_handler::adjust_points),
        )
        .route(
            "/api/v1/loyalty/redemptions",
            get(loyalty_handler::list_point_redemptions)
                .post(loyalty_handler::create_point_redemption),
        )
        .route(
            "/api/v1/loyalty/redemptions/{id}",
            get(loyalty_handler::get_point_redemption),
        )
        .route(
            "/api/v1/loyalty/redemptions/{id}/approve",
            post(loyalty_handler::approve_point_redemption),
        )
        .route(
            "/api/v1/loyalty/redemptions/{id}/apply",
            post(loyalty_handler::apply_point_redemption),
        )
        .route(
            "/api/v1/loyalty/redemptions/{id}/reject",
            post(loyalty_handler::reject_point_redemption),
        )
        .route(
            "/api/v1/loyalty/redemptions/{id}/cancel",
            post(loyalty_handler::cancel_point_redemption),
        )
        .route(
            "/api/v1/loyalty/summary",
            get(loyalty_handler::loyalty_summary),
        )
        .route(
            "/api/v1/branding/brands",
            get(branding_handler::list_brands).post(branding_handler::create_brand),
        )
        .route(
            "/api/v1/branding/brands/{id}",
            get(branding_handler::get_brand)
                .put(branding_handler::update_brand)
                .delete(branding_handler::delete_brand),
        )
        .route(
            "/api/v1/branding/brands/{id}/activate",
            post(branding_handler::activate_brand),
        )
        .route(
            "/api/v1/branding/brands/{id}/archive",
            post(branding_handler::archive_brand),
        )
        .route(
            "/api/v1/branding/brands/{id}/restore",
            post(branding_handler::restore_brand),
        )
        .route(
            "/api/v1/branding/brands/{id}/set-default",
            post(branding_handler::set_default_brand),
        )
        .route(
            "/api/v1/branding/domains",
            get(branding_handler::list_domains).post(branding_handler::create_domain),
        )
        .route(
            "/api/v1/branding/domains/{id}",
            get(branding_handler::get_domain).delete(branding_handler::delete_domain),
        )
        .route(
            "/api/v1/branding/domains/{id}/verify",
            post(branding_handler::verify_domain),
        )
        .route(
            "/api/v1/branding/domains/{id}/activate",
            post(branding_handler::activate_domain),
        )
        .route(
            "/api/v1/branding/domains/{id}/disable",
            post(branding_handler::disable_domain),
        )
        .route(
            "/api/v1/branding/domains/{id}/set-primary",
            post(branding_handler::set_primary_domain),
        )
        .route(
            "/api/v1/branding/templates",
            get(branding_handler::list_templates).post(branding_handler::create_template),
        )
        .route(
            "/api/v1/branding/templates/{id}",
            get(branding_handler::get_template)
                .put(branding_handler::update_template)
                .delete(branding_handler::delete_template),
        )
        .route(
            "/api/v1/branding/templates/{id}/activate",
            post(branding_handler::activate_template),
        )
        .route(
            "/api/v1/branding/templates/{id}/archive",
            post(branding_handler::archive_template),
        )
        .route(
            "/api/v1/branding/templates/{id}/restore",
            post(branding_handler::restore_template),
        )
        .route(
            "/api/v1/branding/templates/{id}/set-default",
            post(branding_handler::set_default_template),
        )
        .route(
            "/api/v1/branding/summary",
            get(branding_handler::branding_summary),
        )
        .route(
            "/api/v1/public/branding",
            get(branding_handler::resolve_brand),
        )
        .route(
            "/api/v1/auto-scheduling/plans",
            get(auto_scheduling_handler::list_plans).post(auto_scheduling_handler::create_plan),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}",
            get(auto_scheduling_handler::get_plan)
                .put(auto_scheduling_handler::update_plan)
                .delete(auto_scheduling_handler::delete_plan),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/solve",
            post(auto_scheduling_handler::solve_plan),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/approve",
            post(auto_scheduling_handler::approve_plan),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/apply",
            post(auto_scheduling_handler::apply_plan),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/archive",
            post(auto_scheduling_handler::archive_plan),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/demands",
            get(auto_scheduling_handler::list_demands).post(auto_scheduling_handler::create_demand),
        )
        .route(
            "/api/v1/auto-scheduling/demands/{id}",
            delete(auto_scheduling_handler::delete_demand),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/placements",
            get(auto_scheduling_handler::list_placements),
        )
        .route(
            "/api/v1/auto-scheduling/plans/{id}/conflicts",
            get(auto_scheduling_handler::list_conflicts),
        )
        .route(
            "/api/v1/auto-scheduling/summary",
            get(auto_scheduling_handler::auto_scheduling_summary),
        )
        .route(
            "/api/v1/account-protection/settings",
            get(account_protection_handler::get_settings)
                .put(account_protection_handler::update_settings),
        )
        .route(
            "/api/v1/account-protection/watermark",
            get(account_protection_handler::get_watermark),
        )
        .route(
            "/api/v1/account-protection/evaluate",
            post(account_protection_handler::evaluate),
        )
        .route(
            "/api/v1/account-protection/events",
            get(account_protection_handler::list_events)
                .post(account_protection_handler::create_event),
        )
        .route(
            "/api/v1/account-protection/events/{id}",
            get(account_protection_handler::get_event),
        )
        .route(
            "/api/v1/account-protection/events/{id}/review",
            post(account_protection_handler::review_event),
        )
        .route(
            "/api/v1/account-protection/events/{id}/confirm",
            post(account_protection_handler::confirm_event),
        )
        .route(
            "/api/v1/account-protection/events/{id}/dismiss",
            post(account_protection_handler::dismiss_event),
        )
        .route(
            "/api/v1/account-protection/actions",
            get(account_protection_handler::list_actions)
                .post(account_protection_handler::create_action),
        )
        .route(
            "/api/v1/account-protection/actions/{id}/apply",
            post(account_protection_handler::apply_action),
        )
        .route(
            "/api/v1/account-protection/actions/{id}/cancel",
            post(account_protection_handler::cancel_action),
        )
        .route(
            "/api/v1/account-protection/summary",
            get(account_protection_handler::account_protection_summary),
        )
        .route(
            "/api/v1/campus-map/points",
            get(campus_map_handler::list_points).post(campus_map_handler::create_point),
        )
        .route(
            "/api/v1/campus-map/points/{id}",
            get(campus_map_handler::get_point)
                .put(campus_map_handler::update_point)
                .delete(campus_map_handler::delete_point),
        )
        .route(
            "/api/v1/campus-map/points/{id}/publish",
            post(campus_map_handler::publish_point),
        )
        .route(
            "/api/v1/campus-map/points/{id}/archive",
            post(campus_map_handler::archive_point),
        )
        .route(
            "/api/v1/campus-map/points/{id}/restore",
            post(campus_map_handler::restore_point),
        )
        .route(
            "/api/v1/campus-map/points/{id}/external-link",
            get(campus_map_handler::external_link),
        )
        .route(
            "/api/v1/campus-map/routes",
            get(campus_map_handler::list_routes).post(campus_map_handler::create_route),
        )
        .route(
            "/api/v1/campus-map/routes/{id}",
            get(campus_map_handler::get_route)
                .put(campus_map_handler::update_route)
                .delete(campus_map_handler::delete_route),
        )
        .route(
            "/api/v1/campus-map/routes/{id}/publish",
            post(campus_map_handler::publish_route),
        )
        .route(
            "/api/v1/campus-map/routes/{id}/archive",
            post(campus_map_handler::archive_route),
        )
        .route(
            "/api/v1/campus-map/routes/{id}/restore",
            post(campus_map_handler::restore_route),
        )
        .route(
            "/api/v1/campus-map/directions",
            get(campus_map_handler::directions),
        )
        .route(
            "/api/v1/campus-map/summary",
            get(campus_map_handler::campus_map_summary),
        )
        .route(
            "/api/v1/observability/metrics",
            get(observability_handler::list_metrics).post(observability_handler::create_metric),
        )
        .route(
            "/api/v1/observability/metrics/{id}",
            get(observability_handler::get_metric)
                .put(observability_handler::update_metric)
                .delete(observability_handler::delete_metric),
        )
        .route(
            "/api/v1/observability/metrics/{id}/enable",
            post(observability_handler::enable_metric),
        )
        .route(
            "/api/v1/observability/metrics/{id}/disable",
            post(observability_handler::disable_metric),
        )
        .route(
            "/api/v1/observability/metrics/{id}/samples",
            get(observability_handler::list_samples).post(observability_handler::record_sample),
        )
        .route(
            "/api/v1/observability/incidents",
            get(observability_handler::list_incidents),
        )
        .route(
            "/api/v1/observability/incidents/{id}",
            get(observability_handler::get_incident),
        )
        .route(
            "/api/v1/observability/incidents/{id}/acknowledge",
            post(observability_handler::acknowledge_incident),
        )
        .route(
            "/api/v1/observability/incidents/{id}/resolve",
            post(observability_handler::resolve_incident),
        )
        .route(
            "/api/v1/observability/summary",
            get(observability_handler::observability_summary),
        )
        .route(
            "/api/v1/performance/scenarios",
            get(performance_handler::list_scenarios).post(performance_handler::create_scenario),
        )
        .route(
            "/api/v1/performance/scenarios/{id}",
            get(performance_handler::get_scenario)
                .put(performance_handler::update_scenario)
                .delete(performance_handler::delete_scenario),
        )
        .route(
            "/api/v1/performance/scenarios/{id}/enable",
            post(performance_handler::enable_scenario),
        )
        .route(
            "/api/v1/performance/scenarios/{id}/disable",
            post(performance_handler::disable_scenario),
        )
        .route(
            "/api/v1/performance/scenarios/{id}/runs",
            get(performance_handler::list_scenario_runs).post(performance_handler::record_run),
        )
        .route(
            "/api/v1/performance/runs",
            get(performance_handler::list_runs),
        )
        .route(
            "/api/v1/performance/runs/{id}",
            get(performance_handler::get_run),
        )
        .route(
            "/api/v1/performance/runs/{id}/baseline",
            post(performance_handler::mark_baseline),
        )
        .route(
            "/api/v1/performance/summary",
            get(performance_handler::performance_summary),
        )
        .route(
            "/api/v1/legal-signing/documents",
            get(legal_signing_handler::list_documents).post(legal_signing_handler::create_document),
        )
        .route(
            "/api/v1/legal-signing/documents/{id}",
            get(legal_signing_handler::get_document)
                .put(legal_signing_handler::update_document)
                .delete(legal_signing_handler::delete_document),
        )
        .route(
            "/api/v1/legal-signing/documents/{id}/send",
            post(legal_signing_handler::send_document),
        )
        .route(
            "/api/v1/legal-signing/documents/{id}/cancel",
            post(legal_signing_handler::cancel_document),
        )
        .route(
            "/api/v1/legal-signing/documents/{id}/expire",
            post(legal_signing_handler::expire_document),
        )
        .route(
            "/api/v1/legal-signing/documents/{id}/signers",
            get(legal_signing_handler::list_document_signers)
                .post(legal_signing_handler::create_signer),
        )
        .route(
            "/api/v1/legal-signing/signers",
            get(legal_signing_handler::list_signers),
        )
        .route(
            "/api/v1/legal-signing/signers/{id}",
            put(legal_signing_handler::update_signer).delete(legal_signing_handler::delete_signer),
        )
        .route(
            "/api/v1/legal-signing/signers/{id}/sign",
            post(legal_signing_handler::sign_signer),
        )
        .route(
            "/api/v1/legal-signing/signers/{id}/reject",
            post(legal_signing_handler::reject_signer),
        )
        .route(
            "/api/v1/legal-signing/summary",
            get(legal_signing_handler::legal_signing_summary),
        )
        .route(
            "/api/v1/call-center/calls",
            get(call_center_handler::list_calls).post(call_center_handler::create_call),
        )
        .route(
            "/api/v1/call-center/calls/{id}",
            get(call_center_handler::get_call)
                .put(call_center_handler::update_call)
                .delete(call_center_handler::delete_call),
        )
        .route(
            "/api/v1/call-center/calls/{id}/follow-up",
            post(call_center_handler::follow_up_call),
        )
        .route(
            "/api/v1/call-center/calls/{id}/close",
            post(call_center_handler::close_call),
        )
        .route(
            "/api/v1/call-center/calls/{id}/reopen",
            post(call_center_handler::reopen_call),
        )
        .route(
            "/api/v1/call-center/calls/{id}/recordings",
            get(call_center_handler::list_call_recordings)
                .post(call_center_handler::create_recording),
        )
        .route(
            "/api/v1/call-center/recordings",
            get(call_center_handler::list_recordings),
        )
        .route(
            "/api/v1/call-center/recordings/{id}",
            get(call_center_handler::get_recording).put(call_center_handler::update_recording),
        )
        .route(
            "/api/v1/call-center/recordings/{id}/purge",
            post(call_center_handler::purge_recording),
        )
        .route(
            "/api/v1/call-center/summary",
            get(call_center_handler::call_center_summary),
        )
        .route(
            "/api/v1/document-ocr/documents",
            get(document_ocr_handler::list_documents).post(document_ocr_handler::create_document),
        )
        .route(
            "/api/v1/document-ocr/documents/{id}",
            get(document_ocr_handler::get_document)
                .put(document_ocr_handler::update_document)
                .delete(document_ocr_handler::delete_document),
        )
        .route(
            "/api/v1/document-ocr/documents/{id}/archive",
            post(document_ocr_handler::archive_document),
        )
        .route(
            "/api/v1/document-ocr/documents/{id}/restore",
            post(document_ocr_handler::restore_document),
        )
        .route(
            "/api/v1/document-ocr/documents/{id}/runs",
            get(document_ocr_handler::list_document_runs).post(document_ocr_handler::create_run),
        )
        .route(
            "/api/v1/document-ocr/runs",
            get(document_ocr_handler::list_runs),
        )
        .route(
            "/api/v1/document-ocr/runs/{id}",
            get(document_ocr_handler::get_run),
        )
        .route(
            "/api/v1/document-ocr/runs/{id}/transition",
            post(document_ocr_handler::transition_run),
        )
        .route(
            "/api/v1/document-ocr/runs/{id}/fields",
            get(document_ocr_handler::list_run_fields).post(document_ocr_handler::create_field),
        )
        .route(
            "/api/v1/document-ocr/fields",
            get(document_ocr_handler::list_fields),
        )
        .route(
            "/api/v1/document-ocr/fields/{id}",
            get(document_ocr_handler::get_field)
                .put(document_ocr_handler::update_field)
                .delete(document_ocr_handler::delete_field),
        )
        .route(
            "/api/v1/document-ocr/fields/{id}/review",
            post(document_ocr_handler::review_field),
        )
        .route(
            "/api/v1/document-ocr/summary",
            get(document_ocr_handler::document_ocr_summary),
        )
        .route(
            "/api/v1/notification-channels",
            get(notification_channels_handler::list_channels)
                .post(notification_channels_handler::create_channel),
        )
        .route(
            "/api/v1/notification-channels/summary",
            get(notification_channels_handler::notification_channels_summary),
        )
        .route(
            "/api/v1/notification-channels/{id}",
            get(notification_channels_handler::get_channel)
                .put(notification_channels_handler::update_channel)
                .delete(notification_channels_handler::delete_channel),
        )
        .route(
            "/api/v1/notification-channels/{id}/activate",
            post(notification_channels_handler::activate_channel),
        )
        .route(
            "/api/v1/notification-channels/{id}/disable",
            post(notification_channels_handler::disable_channel),
        )
        .route(
            "/api/v1/notification-channels/{id}/test",
            post(notification_channels_handler::run_channel_test),
        )
        .route(
            "/api/v1/notification-channels/{id}/test-runs",
            get(notification_channels_handler::list_channel_test_runs),
        )
        .route(
            "/api/v1/notification-channel-routes",
            get(notification_channels_handler::list_routes)
                .post(notification_channels_handler::create_route),
        )
        .route(
            "/api/v1/notification-channel-routes/{id}",
            put(notification_channels_handler::update_route)
                .delete(notification_channels_handler::delete_route),
        )
        .route(
            "/api/v1/notification-channel-test-runs",
            get(notification_channels_handler::list_test_runs),
        )
        .route(
            "/api/v1/notification-channel-test-runs/{id}",
            get(notification_channels_handler::get_test_run),
        )
        .route(
            "/api/v1/operations-assistant/rules",
            get(operations_assistant_handler::list_rules)
                .post(operations_assistant_handler::create_rule),
        )
        .route(
            "/api/v1/operations-assistant/rules/{id}",
            get(operations_assistant_handler::get_rule)
                .put(operations_assistant_handler::update_rule)
                .delete(operations_assistant_handler::delete_rule),
        )
        .route(
            "/api/v1/operations-assistant/rules/{id}/run",
            post(operations_assistant_handler::run_rule),
        )
        .route(
            "/api/v1/operations-assistant/suggestions",
            get(operations_assistant_handler::list_suggestions)
                .post(operations_assistant_handler::create_suggestion),
        )
        .route(
            "/api/v1/operations-assistant/suggestions/{id}",
            get(operations_assistant_handler::get_suggestion)
                .put(operations_assistant_handler::update_suggestion)
                .delete(operations_assistant_handler::delete_suggestion),
        )
        .route(
            "/api/v1/operations-assistant/suggestions/{id}/approve",
            post(operations_assistant_handler::approve_suggestion),
        )
        .route(
            "/api/v1/operations-assistant/suggestions/{id}/reject",
            post(operations_assistant_handler::reject_suggestion),
        )
        .route(
            "/api/v1/operations-assistant/suggestions/{id}/apply",
            post(operations_assistant_handler::apply_suggestion),
        )
        .route(
            "/api/v1/operations-assistant/runs",
            get(operations_assistant_handler::list_runs)
                .post(operations_assistant_handler::create_run),
        )
        .route(
            "/api/v1/operations-assistant/runs/{id}",
            get(operations_assistant_handler::get_run),
        )
        .route(
            "/api/v1/operations-assistant/summary",
            get(operations_assistant_handler::operations_assistant_summary),
        )
        .route(
            "/api/v1/speaking-review/rubrics",
            get(speaking_review_handler::list_rubrics).post(speaking_review_handler::create_rubric),
        )
        .route(
            "/api/v1/speaking-review/rubrics/{id}",
            get(speaking_review_handler::get_rubric)
                .put(speaking_review_handler::update_rubric)
                .delete(speaking_review_handler::delete_rubric),
        )
        .route(
            "/api/v1/speaking-review/rubrics/{id}/activate",
            post(speaking_review_handler::activate_rubric),
        )
        .route(
            "/api/v1/speaking-review/rubrics/{id}/disable",
            post(speaking_review_handler::disable_rubric),
        )
        .route(
            "/api/v1/speaking-review/rubrics/{id}/criteria",
            get(speaking_review_handler::list_criteria)
                .post(speaking_review_handler::create_criterion),
        )
        .route(
            "/api/v1/speaking-review/criteria/{id}",
            put(speaking_review_handler::update_criterion)
                .delete(speaking_review_handler::delete_criterion),
        )
        .route(
            "/api/v1/speaking-review/sessions",
            get(speaking_review_handler::list_sessions)
                .post(speaking_review_handler::create_session),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}",
            get(speaking_review_handler::get_session)
                .put(speaking_review_handler::update_session)
                .delete(speaking_review_handler::delete_session),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}/submit",
            post(speaking_review_handler::submit_session),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}/review",
            post(speaking_review_handler::review_session),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}/return",
            post(speaking_review_handler::return_session),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}/cancel",
            post(speaking_review_handler::cancel_session),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}/scores",
            get(speaking_review_handler::list_scores),
        )
        .route(
            "/api/v1/speaking-review/sessions/{id}/scores/{criterionId}",
            put(speaking_review_handler::upsert_score),
        )
        .route(
            "/api/v1/speaking-review/scores/{id}",
            delete(speaking_review_handler::delete_score),
        )
        .route(
            "/api/v1/speaking-review/summary",
            get(speaking_review_handler::speaking_review_summary),
        )
        .route(
            "/api/v1/admissions-chatbot/faqs",
            get(admissions_chatbot_handler::list_faqs).post(admissions_chatbot_handler::create_faq),
        )
        .route(
            "/api/v1/admissions-chatbot/faqs/{id}",
            get(admissions_chatbot_handler::get_faq)
                .put(admissions_chatbot_handler::update_faq)
                .delete(admissions_chatbot_handler::delete_faq),
        )
        .route(
            "/api/v1/admissions-chatbot/faqs/{id}/status",
            post(admissions_chatbot_handler::set_faq_status),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations",
            get(admissions_chatbot_handler::list_conversations)
                .post(admissions_chatbot_handler::create_conversation),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations/summary",
            get(admissions_chatbot_handler::admissions_chatbot_summary),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations/{id}",
            get(admissions_chatbot_handler::get_conversation),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations/{id}/messages",
            get(admissions_chatbot_handler::list_messages)
                .post(admissions_chatbot_handler::record_message),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations/{id}/escalate",
            post(admissions_chatbot_handler::escalate_conversation),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations/{id}/close",
            post(admissions_chatbot_handler::close_conversation),
        )
        .route(
            "/api/v1/admissions-chatbot/conversations/{id}/reopen",
            post(admissions_chatbot_handler::reopen_conversation),
        )
        .route(
            "/api/v1/franchise/partners",
            get(franchise_handler::list_partners).post(franchise_handler::create_partner),
        )
        .route(
            "/api/v1/franchise/summary",
            get(franchise_handler::franchise_summary),
        )
        .route(
            "/api/v1/franchise/partners/{id}",
            get(franchise_handler::get_partner)
                .put(franchise_handler::update_partner)
                .delete(franchise_handler::delete_partner),
        )
        .route(
            "/api/v1/franchise/partners/{id}/transition",
            post(franchise_handler::transition_partner),
        )
        .route(
            "/api/v1/franchise/white-label-packages",
            get(franchise_handler::list_packages).post(franchise_handler::create_package),
        )
        .route(
            "/api/v1/franchise/white-label-packages/{id}",
            get(franchise_handler::get_package)
                .put(franchise_handler::update_package)
                .delete(franchise_handler::delete_package),
        )
        .route(
            "/api/v1/franchise/white-label-packages/{id}/activate",
            post(franchise_handler::activate_package),
        )
        .route(
            "/api/v1/franchise/white-label-packages/{id}/deactivate",
            post(franchise_handler::deactivate_package),
        )
        .route(
            "/api/v1/franchise/checklist-items",
            get(franchise_handler::list_checklist_items)
                .post(franchise_handler::create_checklist_item),
        )
        .route(
            "/api/v1/franchise/checklist-items/{id}",
            get(franchise_handler::get_checklist_item)
                .put(franchise_handler::update_checklist_item)
                .delete(franchise_handler::delete_checklist_item),
        )
        .route(
            "/api/v1/franchise/checklist-items/{id}/transition",
            post(franchise_handler::transition_checklist_item),
        )
        .route(
            "/api/v1/security-testing/campaigns",
            get(security_testing_handler::list_campaigns)
                .post(security_testing_handler::create_campaign),
        )
        .route(
            "/api/v1/security-testing/campaigns/{id}",
            get(security_testing_handler::get_campaign)
                .put(security_testing_handler::update_campaign)
                .delete(security_testing_handler::delete_campaign),
        )
        .route(
            "/api/v1/security-testing/campaigns/{id}/start",
            post(security_testing_handler::start_campaign),
        )
        .route(
            "/api/v1/security-testing/campaigns/{id}/complete",
            post(security_testing_handler::complete_campaign),
        )
        .route(
            "/api/v1/security-testing/campaigns/{id}/cancel",
            post(security_testing_handler::cancel_campaign),
        )
        .route(
            "/api/v1/security-testing/campaigns/{id}/findings",
            get(security_testing_handler::list_campaign_findings)
                .post(security_testing_handler::create_finding),
        )
        .route(
            "/api/v1/security-testing/findings",
            get(security_testing_handler::list_findings),
        )
        .route(
            "/api/v1/security-testing/findings/{id}",
            get(security_testing_handler::get_finding),
        )
        .route(
            "/api/v1/security-testing/findings/{id}/status",
            post(security_testing_handler::set_finding_status),
        )
        .route(
            "/api/v1/security-testing/drills",
            get(security_testing_handler::list_drills).post(security_testing_handler::create_drill),
        )
        .route(
            "/api/v1/security-testing/drills/{id}",
            get(security_testing_handler::get_drill)
                .put(security_testing_handler::update_drill)
                .delete(security_testing_handler::delete_drill),
        )
        .route(
            "/api/v1/security-testing/drills/{id}/complete",
            post(security_testing_handler::complete_drill),
        )
        .route(
            "/api/v1/security-testing/drills/{id}/cancel",
            post(security_testing_handler::cancel_drill),
        )
        .route(
            "/api/v1/security-testing/summary",
            get(security_testing_handler::security_testing_summary),
        )
        .route(
            "/api/v1/public-api/summary",
            get(public_api_handler::public_api_summary),
        )
        .route("/api/v1/public/ping", get(public_api_handler::public_ping))
        .route(
            "/api/v1/public/center",
            get(public_api_handler::public_center),
        )
        .route(
            "/api/v1/feature-flags",
            get(feature_flags_handler::list_flags).post(feature_flags_handler::create_flag),
        )
        .route(
            "/api/v1/feature-flags/summary",
            get(feature_flags_handler::flag_summary),
        )
        .route(
            "/api/v1/feature-flags/evaluate",
            post(feature_flags_handler::evaluate_flag),
        )
        .route(
            "/api/v1/feature-flags/{id}",
            get(feature_flags_handler::get_flag)
                .put(feature_flags_handler::update_flag)
                .delete(feature_flags_handler::delete_flag),
        )
        .route(
            "/api/v1/feature-flags/{id}/activate",
            post(feature_flags_handler::activate_flag),
        )
        .route(
            "/api/v1/feature-flags/{id}/pause",
            post(feature_flags_handler::pause_flag),
        )
        .route(
            "/api/v1/feature-flags/{id}/archive",
            post(feature_flags_handler::archive_flag),
        )
        .route(
            "/api/v1/status-incidents",
            get(feature_flags_handler::list_incidents).post(feature_flags_handler::create_incident),
        )
        .route(
            "/api/v1/status-incidents/{id}/status",
            post(feature_flags_handler::set_incident_status),
        )
        .route(
            "/api/v1/status-page",
            get(feature_flags_handler::status_page),
        )
        .route(
            "/api/v1/landing-pages",
            get(landing_pages_handler::list_pages).post(landing_pages_handler::create_page),
        )
        .route(
            "/api/v1/landing-pages/summary",
            get(landing_pages_handler::page_summary),
        )
        .route(
            "/api/v1/landing-pages/{id}",
            get(landing_pages_handler::get_page)
                .put(landing_pages_handler::update_page)
                .delete(landing_pages_handler::delete_page),
        )
        .route(
            "/api/v1/landing-pages/{id}/publish",
            post(landing_pages_handler::publish_page),
        )
        .route(
            "/api/v1/landing-pages/{id}/pause",
            post(landing_pages_handler::pause_page),
        )
        .route(
            "/api/v1/landing-pages/{id}/archive",
            post(landing_pages_handler::archive_page),
        )
        .route(
            "/api/v1/form-submissions",
            get(landing_pages_handler::list_submissions),
        )
        .route(
            "/api/v1/form-submissions/{id}",
            get(landing_pages_handler::get_submission),
        )
        .route(
            "/api/v1/form-submissions/{id}/status",
            post(landing_pages_handler::set_submission_status),
        )
        // Public landing page (feature 70): no authentication by
        // design, only a published page resolves, and the submit
        // route shares the sensitive-endpoint rate limit.
        .route(
            "/api/v1/public/landing-pages/{centerSlug}/{pageSlug}",
            get(landing_pages_handler::public_page),
        )
        .route(
            "/api/v1/public/landing-pages/{centerSlug}/{pageSlug}/submissions",
            post(landing_pages_handler::submit_public),
        )
        .route("/api/v1/meetings", get(meetings_handler::list_meetings))
        .route(
            "/api/v1/meetings/calendar.ics",
            get(meetings_handler::download_meeting_calendar),
        )
        .route(
            "/api/v1/sessions/{id}/meeting",
            get(meetings_handler::get_session_meeting)
                .put(meetings_handler::upsert_session_meeting)
                .delete(meetings_handler::delete_session_meeting),
        )
        .route(
            "/api/v1/admin/data-exchange/datasets",
            get(data_exchange_handler::list_datasets),
        )
        .route(
            "/api/v1/admin/data-exchange/datasets/{dataset}/export",
            get(data_exchange_handler::export_dataset),
        )
        .route(
            "/api/v1/admin/data-exchange/datasets/{dataset}/template",
            get(data_exchange_handler::download_template),
        )
        .route(
            "/api/v1/admin/data-exchange/imports",
            post(data_exchange_handler::import_dataset),
        )
        .route(
            "/api/v1/admin/data-exchange/jobs",
            get(data_exchange_handler::list_jobs),
        )
        .route(
            "/api/v1/ai-tutor/sessions",
            get(ai_tutor_handler::list_ai_tutor_sessions)
                .post(ai_tutor_handler::create_ai_tutor_session),
        )
        .route(
            "/api/v1/ai-tutor/summary",
            get(ai_tutor_handler::ai_tutor_summary),
        )
        .route(
            "/api/v1/ai-tutor/sessions/{id}",
            get(ai_tutor_handler::get_ai_tutor_session)
                .put(ai_tutor_handler::update_ai_tutor_session),
        )
        .route(
            "/api/v1/ai-tutor/sessions/{id}/questions",
            post(ai_tutor_handler::ask_ai_tutor_question),
        )
        .route(
            "/api/v1/ai-tutor/sessions/{id}/exchanges",
            get(ai_tutor_handler::list_ai_tutor_exchanges),
        )
        .route(
            "/api/v1/ai-tutor/exchanges/{id}/feedback",
            post(ai_tutor_handler::rate_ai_tutor_exchange),
        )
        .route(
            "/api/v1/teacher-recruitment/candidates",
            get(teacher_recruitment_handler::list_teacher_candidates)
                .post(teacher_recruitment_handler::create_teacher_candidate),
        )
        .route(
            "/api/v1/teacher-recruitment/candidates/{id}",
            get(teacher_recruitment_handler::get_teacher_candidate)
                .put(teacher_recruitment_handler::update_teacher_candidate),
        )
        .route(
            "/api/v1/teacher-recruitment/candidates/{id}/evaluations",
            get(teacher_recruitment_handler::list_teacher_candidate_evaluations)
                .post(teacher_recruitment_handler::create_teacher_candidate_evaluation),
        )
        .route(
            "/api/v1/teacher-recruitment/candidates/{id}/training-items",
            get(teacher_recruitment_handler::list_teacher_training_items)
                .post(teacher_recruitment_handler::create_teacher_training_item),
        )
        .route(
            "/api/v1/teacher-recruitment/training-items/{id}",
            put(teacher_recruitment_handler::update_teacher_training_item),
        )
        .route(
            "/api/v1/teacher-recruitment/summary",
            get(teacher_recruitment_handler::teacher_recruitment_summary),
        )
        .route(
            "/api/v1/approvals/requests",
            get(approvals_handler::list_approval_requests)
                .post(approvals_handler::create_approval_request),
        )
        .route(
            "/api/v1/approvals/requests/summary",
            get(approvals_handler::approval_request_summary),
        )
        .route(
            "/api/v1/approvals/requests/{id}",
            get(approvals_handler::get_approval_request),
        )
        .route(
            "/api/v1/approvals/requests/{id}/decide",
            post(approvals_handler::decide_approval_request),
        )
        .route(
            "/api/v1/approvals/requests/{id}/cancel",
            post(approvals_handler::cancel_approval_request),
        )
        .route(
            "/api/v1/admin/business-rules",
            get(business_rules_handler::list_business_rules)
                .post(business_rules_handler::create_business_rule),
        )
        .route(
            "/api/v1/admin/business-rules/summary",
            get(business_rules_handler::business_rule_summary),
        )
        .route(
            "/api/v1/admin/business-rules/effective/{ruleKey}",
            get(business_rules_handler::get_effective_business_rule),
        )
        .route(
            "/api/v1/admin/business-rules/{id}",
            put(business_rules_handler::update_business_rule),
        )
        .route(
            "/api/v1/documents",
            get(documents_handler::list_documents).post(documents_handler::create_document),
        )
        .route(
            "/api/v1/documents/{id}",
            get(documents_handler::get_document).put(documents_handler::update_document),
        )
        .route(
            "/api/v1/documents/{id}/versions",
            post(documents_handler::add_document_version),
        )
        .route(
            "/api/v1/documents/{id}/publish",
            post(documents_handler::publish_document),
        )
        .route(
            "/api/v1/documents/{id}/archive",
            post(documents_handler::archive_document),
        )
        .route(
            "/api/v1/coordinator/shifts/today",
            get(coordinator_handler::today_board),
        )
        .route(
            "/api/v1/coordinator/sessions/{id}/broadcast",
            post(coordinator_handler::send_broadcast),
        )
        .route(
            "/api/v1/coordinator/sessions/{id}/broadcasts",
            get(coordinator_handler::list_session_broadcasts),
        )
        .route(
            "/api/v1/coordinator/broadcasts",
            get(coordinator_handler::list_broadcast_inbox),
        )
        .route(
            "/api/v1/coordinator/broadcasts/{id}/read",
            put(coordinator_handler::mark_broadcast_read),
        )
        .route(
            "/api/v1/coordinator/care-queue",
            get(coordinator_handler::list_care_queue),
        )
        .route(
            "/api/v1/coordinator/care-logs",
            post(coordinator_handler::create_care_log),
        )
        .route(
            "/api/v1/coordinator/students/{id}/care-history",
            get(coordinator_handler::list_care_history),
        )
        .route(
            "/api/v1/coordinator/transfers",
            post(coordinator_handler::create_transfer_request)
                .get(coordinator_handler::list_transfer_requests),
        )
        .route(
            "/api/v1/coordinator/transfers/{id}/approve",
            put(coordinator_handler::approve_transfer_request),
        )
        .route(
            "/api/v1/coordinator/sessions/{id}/incidents",
            post(coordinator_handler::create_session_incident),
        )
        .route(
            "/api/v1/coordinator/incidents",
            get(coordinator_handler::list_session_incidents),
        )
        .route(
            "/api/v1/coordinator/incidents/summary",
            get(coordinator_handler::incident_summary),
        )
        .route(
            "/api/v1/coordinator/incidents/{id}",
            put(coordinator_handler::update_session_incident),
        )
        .route(
            "/api/v1/coordinator/digest-templates",
            get(coordinator_handler::list_digest_templates),
        )
        .route(
            "/api/v1/coordinator/sessions/{id}/digest",
            post(coordinator_handler::create_session_digest),
        )
        .route(
            "/api/v1/coordinator/digests",
            get(coordinator_handler::list_session_digests),
        )
        .route(
            "/api/v1/coordinator/digests/inbox",
            get(coordinator_handler::list_digest_inbox),
        )
        .route(
            "/api/v1/coordinator/digests/{id}",
            put(coordinator_handler::update_session_digest),
        )
        .route(
            "/api/v1/coordinator/digests/{id}/publish",
            post(coordinator_handler::publish_session_digest),
        )
        .route(
            "/api/v1/coordinator/digests/{id}/read",
            put(coordinator_handler::mark_digest_read),
        )
        .route(
            "/api/v1/coordinator/students/{id}/progress-report",
            get(coordinator_handler::student_progress_report),
        )
        .route(
            "/api/v1/coordinator/classes/{id}/materials",
            get(coordinator_handler::list_class_materials),
        )
        .route(
            "/api/v1/coordinator/materials",
            post(coordinator_handler::create_material_issuance),
        )
        .route(
            "/api/v1/coordinator/materials/not-received",
            get(coordinator_handler::list_materials_not_received),
        )
        .route(
            "/api/v1/coordinator/materials/{id}/deliver",
            put(coordinator_handler::deliver_material),
        )
        .route(
            "/api/v1/coordinator/materials/{id}/return",
            put(coordinator_handler::return_material),
        )
        .route(
            "/api/v1/makeup-sessions/needs",
            get(coordinator_handler::list_makeup_needs),
        )
        .route(
            "/api/v1/makeup-sessions",
            post(coordinator_handler::create_makeup_session)
                .get(coordinator_handler::list_makeup_sessions),
        )
        .route(
            "/api/v1/makeup-sessions/{id}/attend",
            put(coordinator_handler::attend_makeup_session),
        )
        .route(
            "/api/v1/makeup-sessions/{id}/cancel",
            put(coordinator_handler::cancel_makeup_session),
        )
        .route(
            "/api/v1/teacher/cockpit/today",
            get(teacher_handler::cockpit_today),
        )
        .route(
            "/api/v1/teacher/cockpit/{sessionId}",
            get(teacher_handler::get_cockpit),
        )
        .route(
            "/api/v1/teacher/cockpit/{sessionId}/start",
            post(teacher_handler::start_cockpit),
        )
        .route(
            "/api/v1/teacher/cockpit/{sessionId}/quick-poll",
            post(teacher_handler::create_poll),
        )
        .route(
            "/api/v1/teacher/cockpit/polls/{pollId}",
            get(teacher_handler::get_poll),
        )
        .route(
            "/api/v1/teacher/cockpit/polls/{pollId}/vote",
            post(teacher_handler::vote_poll),
        )
        .route(
            "/api/v1/teacher/cockpit/polls/{pollId}/close",
            put(teacher_handler::close_poll),
        )
        .route(
            "/api/v1/teacher/cockpit/{sessionId}/whiteboard",
            get(whiteboard_handler::get_whiteboard).post(whiteboard_handler::save_whiteboard),
        )
        .route(
            "/api/v1/teacher/sessions/{sessionId}/substitute-request",
            post(substitute_handler::create_substitute_request),
        )
        .route(
            "/api/v1/teacher/substitute-requests",
            get(substitute_handler::list_substitute_requests),
        )
        .route(
            "/api/v1/teacher/substitute-requests/{id}/accept",
            put(substitute_handler::claim_substitute_request),
        )
        .route(
            "/api/v1/teacher/substitute-requests/{id}/approve",
            put(substitute_handler::approve_substitute_request),
        )
        .route(
            "/api/v1/teacher/substitute-requests/{id}/reject",
            put(substitute_handler::reject_substitute_request),
        )
        .route(
            "/api/v1/teacher/substitute-requests/{id}/cancel",
            put(substitute_handler::cancel_substitute_request),
        )
        .route(
            "/api/v1/teacher/availability/me",
            get(availability_handler::get_my_availability)
                .put(availability_handler::replace_my_availability),
        )
        .route(
            "/api/v1/teacher/availability/teachers",
            get(availability_handler::list_teachers_availability),
        )
        .route(
            "/api/v1/teacher/availability/teachers/{teacherId}",
            get(availability_handler::get_teacher_availability),
        )
        .route(
            "/api/v1/teacher/leave-requests",
            get(leave_requests_handler::list_leave_requests)
                .post(leave_requests_handler::create_leave_request),
        )
        .route(
            "/api/v1/teacher/leave-requests/summary",
            get(leave_requests_handler::leave_request_summary),
        )
        .route(
            "/api/v1/teacher/leave-requests/{id}",
            get(leave_requests_handler::get_leave_request),
        )
        .route(
            "/api/v1/teacher/leave-requests/{id}/decide",
            post(leave_requests_handler::decide_leave_request),
        )
        .route(
            "/api/v1/teacher/leave-requests/{id}/cancel",
            post(leave_requests_handler::cancel_leave_request),
        )
        .route(
            "/api/v1/teacher/pedagogy/students",
            get(pedagogy_handler::list_pedagogy_students),
        )
        .route(
            "/api/v1/teacher/pedagogy/students/{studentId}/notes",
            get(pedagogy_handler::list_pedagogy_notes).post(pedagogy_handler::create_pedagogy_note),
        )
        .route(
            "/api/v1/teacher/pedagogy/notes/{id}",
            put(pedagogy_handler::update_pedagogy_note)
                .delete(pedagogy_handler::delete_pedagogy_note),
        )
        .route(
            "/api/v1/teacher/exercise-templates",
            get(pedagogy_handler::list_exercise_templates)
                .post(pedagogy_handler::create_exercise_template),
        )
        .route(
            "/api/v1/teacher/exercise-templates/{id}",
            get(pedagogy_handler::get_exercise_template)
                .put(pedagogy_handler::update_exercise_template)
                .delete(pedagogy_handler::delete_exercise_template),
        )
        .route(
            "/api/v1/teacher/exercise-templates/{id}/clone",
            post(pedagogy_handler::clone_exercise_template),
        )
        .route(
            "/api/v1/classes/{id}/assignments",
            get(assignments_handler::list_assignments).post(assignments_handler::create_assignment),
        )
        .route(
            "/api/v1/assignments/{id}",
            put(assignments_handler::update_assignment),
        )
        .route(
            "/api/v1/assignments/{id}/submissions",
            get(assignments_handler::list_submissions).post(assignments_handler::submit_assignment),
        )
        .route(
            "/api/v1/submissions/{id}/grade",
            put(assignments_handler::grade_submission),
        )
        .route(
            "/api/v1/submissions/{id}/voice-feedback",
            // Raw audio body: raise the default 2 MiB extractor
            // limit past the 8 MiB voice-note cap, so a
            // realistic oversize reaches the handler and
            // answers the FILE_TOO_LARGE envelope instead of a
            // bare extractor 413.
            post(voice_feedback_handler::create_voice_feedback)
                .layer(axum::extract::DefaultBodyLimit::max(9 * 1024 * 1024))
                .get(voice_feedback_handler::list_voice_feedback),
        )
        .route(
            "/api/v1/voice-feedback/{id}/audio",
            get(voice_feedback_handler::get_voice_feedback_audio),
        )
        .route(
            "/api/v1/voice-feedback/{id}",
            delete(voice_feedback_handler::delete_voice_feedback),
        )
        .route(
            "/api/v1/submissions/{id}/grading-suggestions",
            post(grading_suggestions_handler::create_grading_suggestion)
                .get(grading_suggestions_handler::list_grading_suggestions),
        )
        .route(
            "/api/v1/grading-suggestions/{id}/approve",
            post(grading_suggestions_handler::approve_grading_suggestion),
        )
        .route(
            "/api/v1/grading-suggestions/{id}/reject",
            post(grading_suggestions_handler::reject_grading_suggestion),
        )
        .route(
            "/api/v1/question-bank",
            get(exams_handler::list_questions).post(exams_handler::create_question),
        )
        .route(
            "/api/v1/question-bank/{id}",
            get(exams_handler::get_question)
                .put(exams_handler::update_question)
                .delete(exams_handler::delete_question),
        )
        .route(
            "/api/v1/exam-matrices",
            get(exam_matrix_handler::list_exam_matrices)
                .post(exam_matrix_handler::create_exam_matrix),
        )
        .route(
            "/api/v1/exam-matrices/{id}",
            get(exam_matrix_handler::get_exam_matrix)
                .put(exam_matrix_handler::update_exam_matrix)
                .delete(exam_matrix_handler::delete_exam_matrix),
        )
        .route(
            "/api/v1/exam-matrices/{id}/generate",
            post(exam_matrix_handler::generate_matrix_paper_handler),
        )
        .route(
            "/api/v1/bank-folders",
            get(bank_organization_handler::list_bank_folders)
                .post(bank_organization_handler::create_bank_folder),
        )
        .route(
            "/api/v1/bank-folders/{id}",
            put(bank_organization_handler::update_bank_folder)
                .delete(bank_organization_handler::delete_bank_folder),
        )
        .route(
            "/api/v1/bank-tags",
            get(bank_organization_handler::list_bank_tags)
                .post(bank_organization_handler::create_bank_tag),
        )
        .route(
            "/api/v1/bank-tags/{id}",
            delete(bank_organization_handler::delete_bank_tag),
        )
        .route(
            "/api/v1/bank-organization",
            put(bank_organization_handler::update_bank_organization),
        )
        .route(
            "/api/v1/bank-shares",
            get(bank_organization_handler::list_bank_shares)
                .post(bank_organization_handler::create_bank_share),
        )
        .route(
            "/api/v1/bank-shares/{id}",
            delete(bank_organization_handler::delete_bank_share),
        )
        .route(
            "/api/v1/bank-share-candidates",
            get(bank_organization_handler::list_bank_share_candidates),
        )
        .route(
            "/api/v1/quizzes",
            get(exams_handler::list_quizzes).post(exams_handler::create_quiz),
        )
        .route(
            "/api/v1/quizzes/{id}",
            get(exams_handler::get_quiz).put(exams_handler::update_quiz),
        )
        .route(
            "/api/v1/quizzes/{id}/generate",
            post(exams_handler::generate_quiz_paper),
        )
        .route(
            "/api/v1/quizzes/{id}/attempts",
            get(exams_handler::list_quiz_attempts).post(exams_handler::start_attempt),
        )
        .route(
            "/api/v1/quiz-attempts/{id}",
            get(exams_handler::get_attempt),
        )
        .route(
            "/api/v1/quiz-attempts/{id}/submit",
            post(exams_handler::submit_attempt),
        )
        .route(
            "/api/v1/quiz-attempts/{id}/events",
            post(exams_handler::report_attempt_event).get(exams_handler::list_attempt_events),
        )
        .route(
            "/api/v1/capstone/projects",
            get(capstone_handler::list_capstone_projects)
                .post(capstone_handler::create_capstone_project),
        )
        .route(
            "/api/v1/capstone/council-candidates",
            get(capstone_handler::list_council_candidates),
        )
        .route(
            "/api/v1/capstone/projects/{id}",
            get(capstone_handler::get_capstone_project)
                .put(capstone_handler::update_capstone_project),
        )
        .route(
            "/api/v1/capstone/projects/{id}/council",
            post(capstone_handler::assign_council_member),
        )
        .route(
            "/api/v1/capstone/projects/{id}/council/{examinerUserId}",
            delete(capstone_handler::remove_council_member),
        )
        .route(
            "/api/v1/capstone/projects/{id}/schedule",
            post(capstone_handler::schedule_defense),
        )
        .route(
            "/api/v1/capstone/projects/{id}/evaluations",
            post(capstone_handler::create_capstone_evaluation),
        )
        .route(
            "/api/v1/certificates",
            get(certificates_handler::list_certificates)
                .post(certificates_handler::issue_certificate),
        )
        .route(
            "/api/v1/certificates/{id}",
            get(certificates_handler::get_certificate),
        )
        .route(
            "/api/v1/certificates/{id}/revoke",
            post(certificates_handler::revoke_certificate),
        )
        .route(
            "/api/v1/verify/{certificateCode}",
            get(certificates_handler::verify_certificate),
        )
        .route(
            "/api/v1/discounts",
            get(discounts_handler::list_discounts).post(discounts_handler::create_discount),
        )
        .route(
            "/api/v1/discounts/validate",
            post(discounts_handler::validate_discount),
        )
        .route(
            "/api/v1/discounts/redeem",
            post(discounts_handler::redeem_discount),
        )
        .route(
            "/api/v1/discounts/{id}",
            get(discounts_handler::get_discount)
                .put(discounts_handler::update_discount)
                .delete(discounts_handler::delete_discount),
        )
        .route(
            "/api/v1/discounts/{id}/redemptions",
            get(discounts_handler::list_discount_redemptions),
        )
        .route(
            "/api/v1/courses/{id}/enroll",
            post(billing_handler::enroll_free_course),
        )
        .route(
            "/api/v1/courses/{id}/checkout",
            post(billing_handler::checkout_course),
        )
        .route(
            "/api/v1/course-orders",
            get(billing_handler::list_course_orders),
        )
        .route(
            "/api/v1/course-orders/{id}",
            get(billing_handler::get_course_order),
        )
        .route(
            "/api/v1/course-orders/{id}/refunds",
            post(refunds_handler::create_refund),
        )
        .route("/api/v1/refunds", get(refunds_handler::list_refunds))
        .route("/api/v1/refunds/{id}", get(refunds_handler::get_refund))
        .route(
            "/api/v1/refunds/{id}/approve",
            post(refunds_handler::approve_refund),
        )
        .route(
            "/api/v1/refunds/{id}/reject",
            post(refunds_handler::reject_refund),
        )
        .route(
            "/api/v1/refunds/{id}/mark-paid",
            post(refunds_handler::mark_refund_paid),
        )
        .route(
            "/api/v1/invoices",
            get(invoices_handler::list_invoices).post(invoices_handler::create_invoice),
        )
        .route(
            "/api/v1/invoices/debt-summary",
            get(invoices_handler::debt_summary),
        )
        .route("/api/v1/invoices/{id}", get(invoices_handler::get_invoice))
        .route(
            "/api/v1/invoices/{id}/void",
            post(invoices_handler::void_invoice),
        )
        .route(
            "/api/v1/invoices/{id}/installments/{installmentId}/payments",
            post(invoices_handler::record_installment_payment),
        )
        .route("/api/v1/receipts", get(invoices_handler::list_receipts))
        .route(
            "/api/v1/refund-policy",
            get(refunds_handler::get_refund_policy).put(refunds_handler::update_refund_policy),
        )
        .route(
            "/api/v1/course-enrollments",
            get(billing_handler::list_course_enrollments),
        )
        .route(
            "/api/v1/practice-packs",
            get(practice_packs_handler::list_practice_packs)
                .post(practice_packs_handler::create_practice_pack),
        )
        .route(
            "/api/v1/practice-packs/{id}",
            get(practice_packs_handler::get_practice_pack)
                .put(practice_packs_handler::update_practice_pack)
                .delete(practice_packs_handler::delete_practice_pack),
        )
        .route(
            "/api/v1/practice-packs/{id}/checkout",
            post(practice_packs_handler::checkout_practice_pack),
        )
        .route(
            "/api/v1/practice-pack-orders",
            get(practice_packs_handler::list_practice_pack_orders),
        )
        .route(
            "/api/v1/practice-pack-orders/{id}",
            get(practice_packs_handler::get_practice_pack_order),
        )
        .route(
            "/api/v1/student-practice-packs",
            get(practice_packs_handler::list_student_practice_packs),
        )
        .route(
            "/api/v1/quizzes/{quizId}/offline-packages",
            post(offline_exams_handler::create_offline_package),
        )
        .route(
            "/api/v1/offline-packages",
            get(offline_exams_handler::list_offline_packages),
        )
        .route(
            "/api/v1/offline-packages/{id}",
            get(offline_exams_handler::get_offline_package),
        )
        .route(
            "/api/v1/offline-packages/{id}/paper",
            get(offline_exams_handler::get_offline_paper),
        )
        .route(
            "/api/v1/offline-packages/{id}/answer-key",
            get(offline_exams_handler::get_offline_answer_key),
        )
        .route(
            "/api/v1/offline-packages/{id}/download",
            get(offline_exams_handler::download_offline_package),
        )
        .route(
            "/api/v1/offline-packages/{id}/revoke",
            post(offline_exams_handler::revoke_offline_package),
        )
        .route(
            "/api/v1/offline-packages/{id}/submissions",
            get(offline_exams_handler::list_offline_submissions)
                .post(offline_exams_handler::sync_offline_submission),
        )
        .route(
            "/api/v1/webhooks/payment",
            post(billing_handler::payment_webhook),
        )
        .route(
            "/api/v1/contract-templates",
            get(contracts_handler::list_contract_templates)
                .post(contracts_handler::create_contract_template),
        )
        .route(
            "/api/v1/contract-templates/{id}",
            get(contracts_handler::get_contract_template)
                .put(contracts_handler::update_contract_template)
                .delete(contracts_handler::delete_contract_template),
        )
        .route(
            "/api/v1/contracts",
            get(contracts_handler::list_contracts).post(contracts_handler::create_contract),
        )
        .route(
            "/api/v1/contracts/{id}",
            get(contracts_handler::get_contract).delete(contracts_handler::delete_contract),
        )
        .route(
            "/api/v1/contracts/{id}/issue",
            post(contracts_handler::issue_contract),
        )
        .route(
            "/api/v1/contracts/{id}/sign",
            post(contracts_handler::sign_contract),
        )
        .route(
            "/api/v1/contracts/{id}/void",
            post(contracts_handler::void_contract),
        )
        .route(
            "/api/v1/contracts/{id}/print",
            get(contracts_handler::print_contract),
        )
        .route(
            "/api/v1/notification-templates",
            get(notifications_handler::list_notification_templates)
                .post(notifications_handler::create_notification_template),
        )
        .route(
            "/api/v1/notification-templates/{id}",
            get(notifications_handler::get_notification_template)
                .put(notifications_handler::update_notification_template)
                .delete(notifications_handler::delete_notification_template),
        )
        .route(
            "/api/v1/notifications/send",
            post(notifications_handler::send_notification),
        )
        .route(
            "/api/v1/notifications",
            get(notifications_handler::list_notifications),
        )
        .route(
            "/api/v1/notifications/read-all",
            put(notifications_handler::mark_all_notifications_read),
        )
        .route(
            "/api/v1/notifications/preferences",
            get(notifications_handler::get_notification_preferences)
                .put(notifications_handler::update_notification_preferences),
        )
        .route(
            "/api/v1/notifications/outbox",
            get(notifications_handler::list_notification_outbox),
        )
        .route(
            "/api/v1/notifications/outbox/{id}/retry",
            put(notifications_handler::retry_notification_outbox),
        )
        .route(
            "/api/v1/notifications/{id}/read",
            put(notifications_handler::mark_notification_read),
        )
        .route(
            "/api/v1/notifications/ws-ticket",
            post(notifications_realtime::create_notification_ws_ticket),
        )
        .route(
            "/api/v1/notifications/ws",
            get(notifications_realtime::notification_ws),
        )
        .route(
            "/api/v1/teacher-groups",
            get(teacher_group_handler::list_teacher_groups)
                .post(teacher_group_handler::create_teacher_group),
        )
        .route(
            "/api/v1/teacher-groups/{id}",
            put(teacher_group_handler::update_teacher_group)
                .delete(teacher_group_handler::delete_teacher_group),
        )
        .route(
            "/api/v1/teacher-groups/{id}/members",
            get(teacher_group_handler::list_teacher_group_members),
        )
        .route(
            "/api/v1/teacher-groups/{id}/members/{userId}",
            put(teacher_group_handler::update_teacher_group_member)
                .delete(teacher_group_handler::remove_teacher_group_member),
        )
        .route(
            "/api/v1/teacher-groups/{id}/invitations",
            post(teacher_group_handler::invite_to_teacher_group),
        )
        .route(
            "/api/v1/teacher-groups/{id}/join-requests",
            post(teacher_group_handler::request_join_teacher_group),
        )
        .route(
            "/api/v1/teacher-group-requests",
            get(teacher_group_handler::list_teacher_group_requests),
        )
        .route(
            "/api/v1/teacher-group-requests/{id}/accept",
            post(teacher_group_handler::accept_teacher_group_request),
        )
        .route(
            "/api/v1/teacher-group-requests/{id}/decline",
            post(teacher_group_handler::decline_teacher_group_request),
        )
        .route(
            "/api/v1/teacher-group-requests/{id}/approve",
            post(teacher_group_handler::approve_teacher_group_request),
        )
        .route(
            "/api/v1/teacher-group-requests/{id}/reject",
            post(teacher_group_handler::reject_teacher_group_request),
        )
        .route(
            "/api/v1/teacher-group-candidates",
            get(teacher_group_handler::list_teacher_candidates),
        )
        .route(
            "/api/v1/shared-classes",
            get(teacher_group_handler::list_shared_classes),
        )
        .route(
            "/api/v1/shared-classes/{classId}",
            get(teacher_group_handler::get_shared_class),
        )
        .route(
            "/api/v1/shared-classes/{classId}/teachers",
            post(teacher_group_handler::grant_shared_class_teacher),
        )
        .route(
            "/api/v1/shared-classes/{classId}/teachers/{userId}",
            put(teacher_group_handler::update_shared_class_teacher)
                .delete(teacher_group_handler::revoke_shared_class_teacher),
        )
        .route("/api/v1/trash", get(trash_handler::list_trash))
        .route(
            "/api/v1/trash/{type}/{id}/restore",
            post(trash_handler::restore_trash_item),
        )
        .route(
            "/api/v1/trash/{type}/{id}/purge",
            post(trash_handler::purge_trash_item),
        )
        .route(
            "/api/v1/salary-grades",
            get(payroll_handler::list_salary_grades).post(payroll_handler::create_salary_grade),
        )
        .route(
            "/api/v1/salary-grades/assignments",
            get(payroll_handler::list_salary_grade_assignments),
        )
        .route(
            "/api/v1/salary-grades/assignments/{staffUserId}",
            put(payroll_handler::assign_salary_grade),
        )
        .route(
            "/api/v1/salary-grades/{id}",
            put(payroll_handler::update_salary_grade).delete(payroll_handler::delete_salary_grade),
        )
        .route(
            "/api/v1/payrolls/generate",
            post(payroll_handler::generate_payroll),
        )
        .route("/api/v1/payrolls", get(payroll_handler::list_payrolls))
        .route(
            "/api/v1/payrolls/my-payslips",
            get(payroll_handler::list_my_payslips),
        )
        .route(
            "/api/v1/payrolls/{id}",
            get(payroll_handler::get_payroll).delete(payroll_handler::delete_payroll),
        )
        .route(
            "/api/v1/payrolls/{id}/lines/{lineId}/allowance",
            put(payroll_handler::adjust_payroll_allowance),
        )
        .route(
            "/api/v1/payrolls/{id}/approve",
            post(payroll_handler::approve_payroll),
        )
        .route(
            "/api/v1/payrolls/{id}/pay",
            post(payroll_handler::pay_payroll),
        )
        .route(
            "/api/v1/payrolls/{id}/payslip/{staffUserId}/print",
            get(payroll_handler::print_payslip),
        )
        .route(
            "/api/v1/assignments/{id}/publish-grades",
            post(assignments_handler::publish_grades),
        )
        .route(
            "/api/v1/classes/{id}/gradebook",
            get(assignments_handler::get_gradebook),
        )
        .route(
            "/api/v1/assignments/{id}/rubric",
            get(assignments_handler::get_rubric)
                .put(assignments_handler::upsert_rubric)
                .delete(assignments_handler::delete_rubric),
        )
        .route(
            "/api/v1/submissions/{id}/rubric-grade",
            get(assignments_handler::get_submission_rubric_grade)
                .put(assignments_handler::grade_submission_rubric),
        )
        .route(
            "/api/v1/assignments/{id}/examiners",
            get(assignments_handler::list_assignment_examiners)
                .post(assignments_handler::assign_examiner),
        )
        .route(
            "/api/v1/assignments/{id}/examiners/{examinerUserId}",
            delete(assignments_handler::remove_examiner),
        )
        .route(
            "/api/v1/assignments/{id}/examiner-candidates",
            get(assignments_handler::list_examiner_candidates),
        )
        .route(
            "/api/v1/courses/{id}/gradebook-config",
            get(assignments_handler::get_gradebook_config),
        )
        .route(
            "/api/v1/courses/{id}/gradebook-config/proposals",
            get(assignments_handler::list_gradebook_config_proposals)
                .post(assignments_handler::create_gradebook_config_proposal),
        )
        .route(
            "/api/v1/courses/{id}/gradebook-config/proposals/{proposalId}/approve",
            post(assignments_handler::approve_gradebook_config_proposal),
        )
        .route(
            "/api/v1/courses/{id}/gradebook-config/proposals/{proposalId}/reject",
            post(assignments_handler::reject_gradebook_config_proposal),
        )
        .route(
            "/api/v1/classes/{id}/questions",
            get(discussions_handler::list_questions).post(discussions_handler::create_question),
        )
        .route(
            "/api/v1/questions/{id}",
            get(discussions_handler::get_question)
                .put(discussions_handler::update_question)
                .delete(discussions_handler::delete_question),
        )
        .route(
            "/api/v1/questions/{id}/answers",
            post(discussions_handler::create_answer),
        )
        .route(
            "/api/v1/questions/{id}/accept-answer",
            post(discussions_handler::accept_answer),
        )
        .route(
            "/api/v1/answers/{id}",
            put(discussions_handler::update_answer).delete(discussions_handler::delete_answer),
        )
        .route(
            "/api/v1/questions/{id}/answers/from-snippet",
            post(discussions_handler::answer_from_snippet),
        )
        .route(
            "/api/v1/qa-inbox/questions",
            get(discussions_handler::list_inbox_questions),
        )
        .route(
            "/api/v1/qa-inbox/questions/{id}/assign",
            put(discussions_handler::assign_question),
        )
        .route(
            "/api/v1/qa-inbox/questions/{id}/handling-status",
            put(discussions_handler::update_handling_status),
        )
        .route(
            "/api/v1/qa-snippets",
            get(discussions_handler::list_snippets).post(discussions_handler::create_snippet),
        )
        .route(
            "/api/v1/qa-snippets/{id}",
            put(discussions_handler::update_snippet).delete(discussions_handler::delete_snippet),
        )
        .route(
            "/api/v1/courses/{id}/lessons",
            get(lessons_handler::list_course_lessons).post(lessons_handler::create_lesson),
        )
        .route(
            "/api/v1/courses/{id}/progress",
            get(lessons_handler::get_course_progress),
        )
        .route(
            "/api/v1/lessons/{id}",
            put(lessons_handler::update_lesson).delete(lessons_handler::delete_lesson),
        )
        .route(
            "/api/v1/lessons/{id}/heartbeat",
            post(lessons_handler::lesson_heartbeat),
        )
        .route(
            "/api/v1/settings/website",
            get(settings_handler::get_website_settings),
        )
        .route(
            "/api/v1/admin/settings/website",
            put(settings_handler::update_website_settings),
        )
        // Unknown paths and unsupported methods answer with the standard
        // error envelope too, never the framework default body.
        .fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() })
        // The hard request timeout sits innermost, directly around the
        // handlers: its 504 still passes out through the rate limiter,
        // CORS and request-context layers, so it carries the trace id,
        // security headers and readable CORS headers, and the metrics
        // layer records it as a 504 sample.
        .layer(axum::middleware::from_fn_with_state(
            request_timeout_budget,
            request_timeout,
        ))
        // The auth rate limiter sits innermost of the three shared
        // layers: CORS answers preflights before it (preflights are
        // never counted) and stamps readable CORS headers on its 429s,
        // while the request-context layer still covers those 429s with
        // the trace id, security headers and a log line.
        .layer(axum::middleware::from_fn_with_state(
            auth_rate_limiter,
            auth_rate_limit,
        ))
        // CORS sits inside the request-context layer so preflight answers
        // still carry the trace id, security headers and a log line.
        .layer(axum::middleware::from_fn_with_state(
            cors_allowed_origins,
            cors,
        ))
        // Trace id, security headers and one structured log line cover
        // every response, including the fallbacks above.
        .layer(axum::middleware::from_fn_with_state(
            hsts_max_age_seconds,
            request_context,
        ))
        // Metrics recording wraps everything, so status and duration cover
        // rate-limit/CORS rejections too; `/metrics` scrapes themselves
        // are not counted.
        .layer(axum::middleware::from_fn_with_state(
            metrics_registry,
            record_metrics,
        ))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    /// Router over a lazy pool: `/health` and the fallbacks never touch
    /// the database, so no PostgreSQL is needed for these tests.
    fn test_router() -> Router {
        test_router_with_rate_limit(30, 60)
    }

    fn test_router_with_rate_limit(max_requests: u32, window_seconds: u64) -> Router {
        test_router_with_metrics(
            max_requests,
            window_seconds,
            Some("test-metrics-token-0123456789".to_string()),
            true,
        )
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "test helper mirroring AppConfig flags"
    )]
    fn test_router_with_metrics(
        max_requests: u32,
        window_seconds: u64,
        metrics_token: Option<String>,
        openapi_enabled: bool,
    ) -> Router {
        test_router_with_hsts(
            max_requests,
            window_seconds,
            metrics_token,
            openapi_enabled,
            0,
        )
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "test helper mirroring AppConfig flags"
    )]
    fn test_router_with_hsts(
        max_requests: u32,
        window_seconds: u64,
        metrics_token: Option<String>,
        openapi_enabled: bool,
        hsts_max_age_seconds: u64,
    ) -> Router {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://lms:lms@localhost:5432/lms")
            .unwrap();
        let config = AppConfig {
            database_url: "postgres://lms:lms@localhost:5432/lms".to_string(),
            port: 8080,
            database_pool_max_connections: 1,
            jwt_signing_key: format!(
                "{:032x}{:032x}",
                rand::random::<u128>(),
                rand::random::<u128>()
            ),
            refresh_token_pepper: format!("{:032x}", rand::random::<u128>()),
            totp_encryption_key: format!(
                "{:032x}{:032x}",
                rand::random::<u128>(),
                rand::random::<u128>()
            ),
            access_token_ttl_minutes: 15,
            refresh_token_ttl_days: 30,
            login_max_failed_attempts: 5,
            login_lockout_minutes: 15,
            cors_allowed_origins: vec![
                "http://localhost:3000".to_string(),
                "https://app.example.com".to_string(),
            ],
            auth_rate_limit_max_requests: max_requests,
            auth_rate_limit_window_seconds: window_seconds,
            metrics_token,
            request_timeout_seconds: 30,
            openapi_enabled,
            hsts_max_age_seconds,
            bootstrap_platform_admin: None,
            seed_demo_data: false,
            seed_demo_password: None,
            voice_feedback_storage_dir: None,
            voice_feedback_retention_days: 180,
            payment: None,
            captcha_provider_secret: None,
            notification_scheduler: crate::config::NotificationSchedulerConfig {
                enabled: false,
                interval_seconds: 60,
                reminder_lead_minutes: 60,
                teacher_late_threshold_minutes: 10,
                headcount_threshold_minutes: 15,
                backup_alert_enabled: true,
            },
        };
        router(pool, config)
    }

    async fn body_json(response: axum::response::Response) -> serde_json::Value {
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[tokio::test]
    async fn health_echoes_client_request_id_and_security_headers() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("x-request-id", "req_client-42")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers["x-request-id"], "req_client-42");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["x-frame-options"], "DENY");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(headers["cache-control"], "no-store");
        assert_eq!(
            headers["content-security-policy"],
            "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
        );
        assert_eq!(
            headers["permissions-policy"],
            "accelerometer=(), camera=(), geolocation=(), gyroscope=(), \
             magnetometer=(), microphone=(), payment=(), usb=()"
        );
        assert_eq!(headers["cross-origin-opener-policy"], "same-origin");
        assert_eq!(headers["cross-origin-resource-policy"], "same-site");
        assert_eq!(headers["x-permitted-cross-domain-policies"], "none");
        // HSTS stays absent until the operator opts in for HTTPS.
        assert!(!headers.contains_key("strict-transport-security"));
    }

    #[tokio::test]
    async fn hsts_header_appears_only_when_configured() {
        let response = test_router_with_hsts(30, 60, None, true, 31_536_000)
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.headers()["strict-transport-security"],
            "max-age=31536000"
        );
    }

    #[tokio::test]
    async fn invalid_client_request_id_is_replaced_not_echoed() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("x-request-id", "bad id with spaces")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let request_id = response.headers()["x-request-id"].to_str().unwrap();
        assert!(request_id.starts_with("req_"), "got {request_id}");
        assert_ne!(request_id, "bad id with spaces");
    }

    #[tokio::test]
    async fn unknown_route_returns_envelope_with_matching_request_id() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/does-not-exist")
                    .header("x-request-id", "req_probe-1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers()["x-request-id"], "req_probe-1");
        let json = body_json(response).await;
        assert!(json["data"].is_null());
        assert_eq!(json["error"]["code"], "RESOURCE_NOT_FOUND");
        assert_eq!(json["error"]["requestId"], "req_probe-1");
    }

    #[tokio::test]
    async fn unsupported_method_returns_envelope() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "METHOD_NOT_ALLOWED");
        assert!(json["error"]["requestId"]
            .as_str()
            .unwrap()
            .starts_with("req_"));
    }

    #[tokio::test]
    async fn allowed_origin_reads_response_cross_origin() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("origin", "http://localhost:3000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(
            headers["access-control-allow-origin"],
            "http://localhost:3000"
        );
        assert_eq!(
            headers["access-control-expose-headers"],
            "x-request-id, retry-after"
        );
        assert_eq!(headers["vary"], "Origin");
        assert!(!headers.contains_key("access-control-allow-credentials"));
    }

    #[tokio::test]
    async fn unlisted_origin_gets_no_cors_headers() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .header("origin", "https://evil.example.com")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        // The request itself still runs (CORS is a browser read barrier,
        // not authentication), but no header lets that origin read it.
        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert!(!headers.contains_key("access-control-allow-origin"));
        assert_eq!(headers["vary"], "Origin");
    }

    #[tokio::test]
    async fn request_without_origin_is_untouched() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response
            .headers()
            .contains_key("access-control-allow-origin"));
    }

    #[tokio::test]
    async fn preflight_from_allowed_origin_is_answered() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/api/v1/auth/login")
                    .header("origin", "https://app.example.com")
                    .header("access-control-request-method", "POST")
                    .header(
                        "access-control-request-headers",
                        "authorization, content-type, x-request-id",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        let headers = response.headers();
        assert_eq!(
            headers["access-control-allow-origin"],
            "https://app.example.com"
        );
        assert!(headers["access-control-allow-methods"]
            .to_str()
            .unwrap()
            .contains("POST"));
        assert!(headers["access-control-allow-headers"]
            .to_str()
            .unwrap()
            .contains("authorization"));
        assert_eq!(headers["access-control-max-age"], "600");
        assert!(!headers.contains_key("access-control-allow-credentials"));
        // Outer request-context layer still stamps the trace id.
        assert!(headers["x-request-id"]
            .to_str()
            .unwrap()
            .starts_with("req_"));
    }

    #[tokio::test]
    async fn preflight_outside_allowlist_is_not_answered() {
        for (origin, method, request_headers) in [
            ("https://evil.example.com", "POST", "authorization"),
            ("https://app.example.com", "TRACE", "authorization"),
            ("https://app.example.com", "POST", "x-custom-header"),
        ] {
            let response = test_router()
                .oneshot(
                    Request::builder()
                        .method("OPTIONS")
                        .uri("/api/v1/auth/login")
                        .header("origin", origin)
                        .header("access-control-request-method", method)
                        .header("access-control-request-headers", request_headers)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_ne!(response.status(), StatusCode::NO_CONTENT);
            assert!(
                !response
                    .headers()
                    .contains_key("access-control-allow-origin"),
                "origin {origin} method {method} headers {request_headers}"
            );
        }
    }

    /// POSTs to an auth endpoint from a peer address. The body is
    /// deliberately incomplete, so the handler answers a validation
    /// error without touching the database; only the rate limiter can
    /// turn these into a 429.
    async fn post_auth(
        router: &Router,
        uri: &str,
        peer: [u8; 4],
        forwarded_for: Option<&str>,
    ) -> axum::response::Response {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                peer, 12345,
            ))));
        if let Some(forwarded_for) = forwarded_for {
            builder = builder.header("x-forwarded-for", forwarded_for);
        }
        router
            .clone()
            .oneshot(builder.body(Body::from("{}")).unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn sensitive_auth_endpoint_returns_429_over_the_limit() {
        let router = test_router_with_rate_limit(3, 60);
        for _ in 0..3 {
            let response = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
            assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
        let response = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let headers = response.headers();
        let retry_after: u64 = headers["retry-after"].to_str().unwrap().parse().unwrap();
        assert!((1..=60).contains(&retry_after), "retry-after {retry_after}");
        // The outer request-context layer still covers the 429.
        assert!(headers["x-request-id"]
            .to_str()
            .unwrap()
            .starts_with("req_"));
        assert_eq!(headers["x-content-type-options"], "nosniff");
        let json = body_json(response).await;
        assert!(json["data"].is_null());
        assert_eq!(json["error"]["code"], "RATE_LIMIT_EXCEEDED");
        assert_eq!(
            json["error"]["details"]["retryAfterSeconds"],
            serde_json::json!(retry_after)
        );
        // The message must not hand the configured threshold back.
        assert!(!json["error"]["message"].as_str().unwrap().contains('3'));
    }

    #[tokio::test]
    async fn another_peer_ip_is_not_affected_by_the_limit() {
        let router = test_router_with_rate_limit(1, 60);
        let first = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_ne!(first.status(), StatusCode::TOO_MANY_REQUESTS);
        let blocked = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
        let other_peer = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 2], None).await;
        assert_ne!(other_peer.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn forged_forwarded_for_does_not_change_the_bucket() {
        let router = test_router_with_rate_limit(1, 60);
        let first = post_auth(
            &router,
            "/api/v1/auth/login",
            [203, 0, 113, 1],
            Some("198.51.100.9"),
        )
        .await;
        assert_ne!(first.status(), StatusCode::TOO_MANY_REQUESTS);
        // Same real peer, fresh forged header: still the same bucket.
        let forged = post_auth(
            &router,
            "/api/v1/auth/login",
            [203, 0, 113, 1],
            Some("198.51.100.10"),
        )
        .await;
        assert_eq!(forged.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn non_sensitive_endpoints_are_not_rate_limited() {
        let router = test_router_with_rate_limit(1, 60);
        let first = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_ne!(first.status(), StatusCode::TOO_MANY_REQUESTS);
        let blocked = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
        for _ in 0..3 {
            let health = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/health")
                        .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                            [203, 0, 113, 1],
                            12345,
                        ))))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(health.status(), StatusCode::OK);
        }
        // Public website settings reads are outside the sensitive group
        // (the lazy pool may fail the read itself, but never with a 429).
        // Checked once: without a database the read waits out the pool
        // acquire timeout, so looping it would slow every test run.
        let settings = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/settings/website")
                    .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                        [203, 0, 113, 1],
                        12345,
                    ))))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(settings.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn cors_preflight_is_not_counted() {
        let router = test_router_with_rate_limit(1, 60);
        let preflight = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("OPTIONS")
                    .uri("/api/v1/auth/login")
                    .header("origin", "https://app.example.com")
                    .header("access-control-request-method", "POST")
                    .extension(axum::extract::ConnectInfo(std::net::SocketAddr::from((
                        [203, 0, 113, 1],
                        12345,
                    ))))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
        // The single allowed POST is still available after the preflight.
        let first = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_ne!(first.status(), StatusCode::TOO_MANY_REQUESTS);
        let blocked = post_auth(&router, "/api/v1/auth/login", [203, 0, 113, 1], None).await;
        assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn forgot_password_limit_is_generic_for_every_email() {
        // The bucket is keyed by peer IP and endpoint only, so the 429
        // cannot distinguish an existing account from an unknown one.
        let router = test_router_with_rate_limit(2, 60);
        for _ in 0..2 {
            let response = post_auth(
                &router,
                "/api/v1/auth/forgot-password",
                [203, 0, 113, 1],
                None,
            )
            .await;
            assert_ne!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        }
        let response = post_auth(
            &router,
            "/api/v1/auth/forgot-password",
            [203, 0, 113, 1],
            None,
        )
        .await;
        assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "RATE_LIMIT_EXCEEDED");
    }

    #[tokio::test]
    async fn register_and_verify_otp_are_rate_limited() {
        // Both registration endpoints joined the sensitive auth group:
        // each has its own per-peer bucket, so exhausting one does not
        // block the other, and the 429 is keyed by IP + endpoint only.
        let router = test_router_with_rate_limit(1, 60);
        for uri in ["/api/v1/auth/register", "/api/v1/auth/verify-otp"] {
            let first = post_auth(&router, uri, [203, 0, 113, 1], None).await;
            assert_ne!(first.status(), StatusCode::TOO_MANY_REQUESTS, "{uri}");
            let blocked = post_auth(&router, uri, [203, 0, 113, 1], None).await;
            assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS, "{uri}");
            let json = body_json(blocked).await;
            assert_eq!(json["error"]["code"], "RATE_LIMIT_EXCEEDED");
        }
    }

    async fn body_text(response: axum::response::Response) -> String {
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn metrics_requires_token_and_renders_red_series() {
        let router = test_router();
        for uri in ["/health", "/api/v1/does-not-exist"] {
            let response = router
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert!(response.status().is_success() || response.status() == StatusCode::NOT_FOUND);
        }

        // No token and wrong token are both refused, without rendering.
        for authorization in [None, Some("Bearer wrong-token-0123456789")] {
            let mut request = Request::builder().uri("/metrics");
            if let Some(value) = authorization {
                request = request.header("authorization", value);
            }
            let response = router
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            let json = body_json(response).await;
            assert_eq!(json["error"]["code"], "AUTHENTICATION_REQUIRED");
        }

        let scrape = |router: Router| async move {
            router
                .oneshot(
                    Request::builder()
                        .uri("/metrics")
                        .header("authorization", "Bearer test-metrics-token-0123456789")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
        };
        let response = scrape(router.clone()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()["content-type"],
            "text/plain; version=0.0.4; charset=utf-8"
        );
        let body = body_text(response).await;
        assert!(
            body.contains(
                "http_server_requests_total{method=\"GET\",route=\"/health\",status=\"200\"} 1"
            ),
            "{body}"
        );
        assert!(
            body.contains("route=\"unmatched\",status=\"404\"} 1"),
            "{body}"
        );
        assert!(
            body.contains("http_server_request_duration_seconds_bucket"),
            "{body}"
        );
        assert!(
            body.contains("lms_db_pool_connections{state=\"total\"}"),
            "{body}"
        );
        assert!(
            body.contains("lms_build_info{service=\"lms-backend\""),
            "{body}"
        );

        // Scraping does not count itself: a second scrape is unchanged.
        let second = body_text(scrape(router).await).await;
        assert!(!second.contains("route=\"/metrics\""), "{second}");
        assert!(
            second.contains("route=\"/health\",status=\"200\"} 1"),
            "{second}"
        );
    }

    #[tokio::test]
    async fn metrics_disabled_without_token_looks_like_unknown_route() {
        let router = test_router_with_metrics(30, 60, None, true);
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/metrics")
                    .header("authorization", "Bearer anything-0123456789")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "RESOURCE_NOT_FOUND");
    }
    #[tokio::test]
    async fn openapi_document_serves_generated_contract_when_enabled() {
        let response = test_router()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let json = body_json(response).await;
        assert_eq!(json["openapi"], "3.1.0");
        let paths = json["paths"].as_object().unwrap();
        for expected in [
            "/health",
            "/api/v1/auth/login",
            "/api/v1/auth/two-factor/verify",
            "/api/v1/admin/users",
            "/api/v1/settings/website",
        ] {
            assert!(paths.contains_key(expected), "missing {expected}");
        }
        let text = json.to_string();
        assert!(!text.contains("test-jwt-signing-key"));
        assert!(!text.contains("test-refresh-pepper"));
    }

    #[tokio::test]
    async fn openapi_document_is_hidden_when_disabled() {
        let router = test_router_with_metrics(30, 60, None, false);
        let response = router
            .oneshot(
                Request::builder()
                    .uri("/api/v1/openapi.json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let json = body_json(response).await;
        assert_eq!(json["error"]["code"], "RESOURCE_NOT_FOUND");
    }
}
