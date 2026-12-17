//! `OpenAPI` document generated from code with `utoipa` (ADR-0008).
//!
//! The generated document is the final source of truth for the API
//! contract of every implemented endpoint; `docs/03-backend-data/
//! api-specification.md` keeps the conventions and the planned catalog.
//! Coverage in this slice: health/readiness probes, the full auth group
//! (including TOTP two-factor), website settings, the admin account
//! endpoints, platform service plans/tenant lifecycle, campus/room master data,
//! the subject/course catalog, class scheduling with conflict guard, and class enrollment with seat capacity, student attendance, session feedback, teacher/TA timesheet check-in and student QR self check-in, parent linked-child attendance with computed absence/late alerts, class assignments with submissions, grading, the weighted gradebook with parent child-scope read, rubric criteria with per-criterion scores and examiner grading by assignment, class Q&A discussions with accepted answers, the centralized Q&A inbox with TA dispatch, two-hour SLA and answer snippets, and course video lessons with anti-skip watch progress. Endpoints of later phases join the document in the same
//! pull request that implements them (backend rules, section 3).
//!
//! Serving is opt-in through `OPENAPI_ENABLED`: the document contains
//! schema details only (never secrets or example credentials), but
//! security rules section 7 makes public `OpenAPI` an explicit owner
//! decision, so production keeps it off unless deliberately enabled.

use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi};

use crate::app;
use crate::http::{Envelope, ErrorBody, ErrorEnvelope, PageMeta};
use crate::modules::admin::handler as admin;
use crate::modules::assignments::handler as assignments;
use crate::modules::attendance::handler as attendance;
use crate::modules::auth::handler as auth;
use crate::modules::campus::handler as campus;
use crate::modules::catalog::handler as catalog;
use crate::modules::discussions::handler as discussions;
use crate::modules::lessons::handler as lessons;
use crate::modules::platform::handler as platform;
use crate::modules::scheduling::handler as scheduling;
use crate::modules::settings::handler as settings;

/// Registers the bearer access-token scheme referenced by protected
/// operations as `bearer_auth`.
struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearer_auth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("JWT")
                        .description(Some(
                            "Short-lived JWT access token from login, refresh or \
                             two-factor verify.",
                        ))
                        .build(),
                ),
            );
        }
    }
}

/// The generated `OpenAPI` document for the implemented API surface.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "LMS Center Platform API",
        version = "0.1.0",
        description = "Multi-tenant training center management API. Every JSON \
                       response uses the { data, meta?, error } envelope; errors \
                       carry a stable machine-readable code clients localize. \
                       List endpoints paginate with page/perPage (default 20, \
                       max 100). Generated from code with utoipa (ADR-0008)."
    ),
    paths(
        app::health,
        app::ready,
        auth::login,
        auth::register,
        auth::verify_otp,
        auth::activate,
        auth::forgot_password,
        auth::reset_password,
        auth::refresh,
        auth::two_factor_setup,
        auth::two_factor_confirm,
        auth::two_factor_disable,
        auth::two_factor_verify,
        auth::logout,
        auth::change_password,
        auth::me,
        auth::update_me,
        auth::list_sessions,
        auth::list_login_history,
        auth::revoke_session,
        admin::list_users,
        admin::create_user,
        admin::update_user_roles,
        admin::update_user_status,
        admin::reset_user_password,
        admin::invite_user,
        admin::list_user_sessions,
        admin::list_audit_logs,
        admin::create_student,
        admin::bulk_import_students,
        admin::link_parent_student,
        settings::get_website_settings,
        settings::update_website_settings,
        platform::list_service_plans,
        platform::create_service_plan,
        platform::update_service_plan,
        platform::list_centers,
        platform::create_center,
        platform::update_center,
        campus::list_campuses,
        campus::create_campus,
        campus::get_campus,
        campus::update_campus,
        campus::delete_campus,
        campus::list_rooms,
        campus::create_room,
        campus::get_room,
        campus::update_room,
        campus::delete_room,
        catalog::list_subjects,
        catalog::create_subject,
        catalog::get_subject,
        catalog::update_subject,
        catalog::delete_subject,
        catalog::list_courses,
        catalog::create_course,
        catalog::get_course,
        catalog::update_course,
        catalog::delete_course,
        scheduling::list_classes,
        scheduling::create_class,
        scheduling::get_class,
        scheduling::update_class,
        scheduling::delete_class,
        scheduling::list_sessions,
        scheduling::create_session,
        scheduling::generate_sessions,
        scheduling::update_session,
        scheduling::reschedule_session,
        scheduling::delete_session,
        scheduling::room_conflicts,
        scheduling::list_class_students,
        scheduling::create_enrollment,
        scheduling::delete_enrollment,
        scheduling::bulk_enroll_students,
        attendance::get_session_attendance,
        attendance::mark_session_attendance,
        attendance::create_session_feedback,
        attendance::get_session_feedback,
        attendance::teacher_checkin,
        attendance::teacher_checkout,
        attendance::get_session_timesheet,
        attendance::list_my_timesheet,
        attendance::create_attendance_qr_code,
        attendance::qr_checkin,
        attendance::list_my_children,
        attendance::get_child_attendance,
        attendance::list_attendance_alerts,
        assignments::list_assignments,
        assignments::create_assignment,
        assignments::update_assignment,
        assignments::submit_assignment,
        assignments::list_submissions,
        assignments::grade_submission,
        assignments::publish_grades,
        assignments::get_gradebook,
        assignments::get_rubric,
        assignments::upsert_rubric,
        assignments::delete_rubric,
        assignments::get_submission_rubric_grade,
        assignments::grade_submission_rubric,
        assignments::list_assignment_examiners,
        assignments::assign_examiner,
        assignments::remove_examiner,
        assignments::list_examiner_candidates,
        discussions::list_questions,
        discussions::create_question,
        discussions::get_question,
        discussions::update_question,
        discussions::delete_question,
        discussions::create_answer,
        discussions::accept_answer,
        discussions::update_answer,
        discussions::delete_answer,
        discussions::answer_from_snippet,
        discussions::list_inbox_questions,
        discussions::assign_question,
        discussions::update_handling_status,
        discussions::list_snippets,
        discussions::create_snippet,
        discussions::update_snippet,
        discussions::delete_snippet,
        lessons::list_course_lessons,
        lessons::create_lesson,
        lessons::update_lesson,
        lessons::delete_lesson,
        lessons::get_course_progress,
        lessons::lesson_heartbeat,
    ),
    components(schemas(
        Envelope<auth::TokenResponse>,
        Envelope<auth::UserProfile>,
        Envelope<auth::TwoFactorSetupResponse>,
        Envelope<Vec<auth::OwnSession>>,
        Envelope<Vec<auth::LoginHistoryEntry>>,
        Envelope<Vec<admin::AdminUser>>,
        Envelope<admin::AdminUser>,
        Envelope<admin::InviteResponse>,
        Envelope<admin::CreateStudentResponse>,
        Envelope<admin::BulkImportStudentsResponse>,
        Envelope<admin::LinkStudentResponse>,
        Envelope<Vec<admin::AuditLogEntry>>,
        Envelope<Vec<admin::AdminUserSession>>,
        Envelope<settings::WebsiteSettingsResponse>,
        Envelope<Vec<platform::ServicePlan>>,
        Envelope<platform::ServicePlan>,
        Envelope<Vec<platform::PlatformCenter>>,
        Envelope<platform::PlatformCenter>,
        Envelope<platform::CreateCenterResponse>,
        Envelope<Vec<campus::Campus>>,
        Envelope<campus::Campus>,
        Envelope<Vec<campus::Room>>,
        Envelope<campus::Room>,
        Envelope<Vec<catalog::Subject>>,
        Envelope<catalog::Subject>,
        Envelope<Vec<catalog::Course>>,
        Envelope<catalog::Course>,
        Envelope<Vec<scheduling::Class>>,
        Envelope<scheduling::Class>,
        Envelope<Vec<scheduling::ClassSession>>,
        Envelope<scheduling::ClassSession>,
        Envelope<scheduling::GenerateSessionsResponse>,
        Envelope<Vec<scheduling::SessionConflict>>,
        Envelope<scheduling::ClassStudentsResponse>,
        Envelope<scheduling::ClassEnrollment>,
        Envelope<scheduling::BulkEnrollStudentsResponse>,
        Envelope<attendance::SessionAttendance>,
        Envelope<attendance::SessionFeedback>,
        Envelope<attendance::SessionFeedbackSummary>,
        Envelope<attendance::TeacherTimesheetEntry>,
        Envelope<attendance::SessionTimesheet>,
        Envelope<Vec<attendance::TeacherTimesheetEntry>>,
        Envelope<attendance::AttendanceQrCode>,
        Envelope<attendance::QrCheckinResult>,
        Envelope<Vec<attendance::LinkedChild>>,
        Envelope<attendance::ChildAttendance>,
        Envelope<Vec<attendance::AttendanceAlert>>,
        Envelope<Vec<assignments::Assignment>>,
        Envelope<assignments::Assignment>,
        Envelope<assignments::AssignmentSubmissions>,
        Envelope<assignments::SubmissionEntry>,
        Envelope<assignments::ClassGradebook>,
        Envelope<assignments::AssignmentRubric>,
        Envelope<assignments::SubmissionRubricGrade>,
        Envelope<Vec<assignments::AssignmentExaminer>>,
        Envelope<assignments::AssignmentExaminer>,
        Envelope<Vec<assignments::ExaminerCandidate>>,
        Envelope<Vec<discussions::ClassQuestion>>,
        Envelope<discussions::ClassQuestion>,
        Envelope<discussions::QuestionDetail>,
        Envelope<Vec<discussions::AnswerSnippet>>,
        Envelope<discussions::AnswerSnippet>,
        Envelope<lessons::CourseLessons>,
        Envelope<lessons::CourseLesson>,
        Envelope<lessons::HeartbeatResult>,
        ErrorEnvelope,
        ErrorBody,
        PageMeta,
        app::HealthResponse,
        auth::LoginRequest,
        auth::RegisterRequest,
        auth::VerifyOtpRequest,
        auth::RefreshRequest,
        auth::ActivateRequest,
        auth::ForgotPasswordRequest,
        auth::ResetPasswordRequest,
        auth::ChangePasswordRequest,
        auth::TwoFactorSetupRequest,
        auth::TwoFactorSetupResponse,
        auth::TwoFactorConfirmRequest,
        auth::TwoFactorDisableRequest,
        auth::TwoFactorVerifyRequest,
        auth::UpdateProfileRequest,
        auth::UserProfile,
        auth::TokenResponse,
        auth::OwnSession,
        auth::LoginHistoryEntry,
        admin::CreateUserRequest,
        admin::CreateStudentRequest,
        admin::UpdateRolesRequest,
        admin::UpdateStatusRequest,
        admin::ResetPasswordRequest,
        admin::AdminUser,
        admin::InviteResponse,
        admin::CreateStudentResponse,
        admin::BulkImportStudentsRequest,
        admin::BulkImportRowResult,
        admin::BulkImportStudentsResponse,
        admin::AuditLogEntry,
        admin::AdminUserSession,
        admin::LinkStudentRequest,
        admin::ParentStudentLink,
        admin::LinkStudentResponse,
        settings::SocialLinks,
        settings::SeoMeta,
        settings::WebsiteSettingsResponse,
        settings::SocialLinksRequest,
        settings::SeoMetaRequest,
        settings::UpdateWebsiteSettingsRequest,
        platform::CreateServicePlanRequest,
        platform::UpdateServicePlanRequest,
        platform::ServicePlan,
        platform::CreateCenterRequest,
        platform::UpdateCenterRequest,
        platform::PlatformCenter,
        platform::CreateCenterResponse,
        campus::CreateCampusRequest,
        campus::UpdateCampusRequest,
        campus::Campus,
        campus::CreateRoomRequest,
        campus::UpdateRoomRequest,
        campus::Room,
        catalog::CreateSubjectRequest,
        catalog::UpdateSubjectRequest,
        catalog::Subject,
        catalog::CreateCourseRequest,
        catalog::UpdateCourseRequest,
        catalog::Course,
        scheduling::CreateClassRequest,
        scheduling::UpdateClassRequest,
        scheduling::Class,
        scheduling::CreateSessionRequest,
        scheduling::UpdateSessionRequest,
        scheduling::RescheduleSessionRequest,
        scheduling::GenerateSessionsRequest,
        scheduling::ClassSession,
        scheduling::GenerateSessionsResponse,
        scheduling::SessionConflict,
        scheduling::CreateEnrollmentRequest,
        scheduling::ClassEnrollment,
        scheduling::ClassStudentsResponse,
        scheduling::BulkEnrollRowResult,
        scheduling::BulkEnrollStudentsResponse,
        attendance::AttendanceEntry,
        attendance::AttendanceSummary,
        attendance::SessionAttendance,
        attendance::MarkAttendanceEntry,
        attendance::MarkAttendanceRequest,
        attendance::CreateSessionFeedbackRequest,
        attendance::SessionFeedback,
        attendance::FeedbackComment,
        attendance::SessionFeedbackSummary,
        attendance::TeacherCheckinRequest,
        attendance::TeacherTimesheetEntry,
        attendance::SessionTimesheet,
        attendance::AttendanceQrCode,
        attendance::QrCheckinRequest,
        attendance::QrCheckinResult,
        attendance::StudentAttendanceSummary,
        attendance::LinkedChild,
        attendance::ChildAttendanceEntry,
        attendance::ChildAttendance,
        attendance::AttendanceAlert,
        assignments::MySubmission,
        assignments::Assignment,
        assignments::CreateAssignmentRequest,
        assignments::UpdateAssignmentRequest,
        assignments::SubmitAssignmentRequest,
        assignments::SubmissionEntry,
        assignments::AssignmentSubmissions,
        assignments::GradeSubmissionRequest,
        assignments::PublishGradesRequest,
        assignments::GradebookAssignment,
        assignments::GradebookCell,
        assignments::GradebookRow,
        assignments::ClassGradebook,
        assignments::RubricCriterion,
        assignments::AssignmentRubric,
        assignments::RubricCriterionInput,
        assignments::UpsertRubricRequest,
        assignments::CriterionScoreInput,
        assignments::GradeRubricRequest,
        assignments::CriterionScoreEntry,
        assignments::SubmissionRubricGrade,
        assignments::AssignmentExaminer,
        assignments::AssignExaminerRequest,
        assignments::ExaminerCandidate,
        discussions::ClassQuestion,
        discussions::ClassAnswer,
        discussions::QuestionDetail,
        discussions::CreateQuestionRequest,
        discussions::UpdateQuestionRequest,
        discussions::CreateAnswerRequest,
        discussions::UpdateAnswerRequest,
        discussions::AcceptAnswerRequest,
        discussions::AssignQuestionRequest,
        discussions::UpdateHandlingStatusRequest,
        discussions::AnswerSnippet,
        discussions::SnippetRequest,
        discussions::AnswerFromSnippetRequest,
        lessons::CourseLesson,
        lessons::CourseLessons,
        lessons::CreateLessonRequest,
        lessons::UpdateLessonRequest,
        lessons::HeartbeatRequest,
        lessons::HeartbeatResult,
    )),
    tags(
        (name = "system", description = "Health and readiness probes"),
        (name = "auth", description = "Registration, sign-in, sessions and two-factor authentication"),
        (name = "admin", description = "Account administration; every operation names its RBAC permission"),
        (name = "settings", description = "Public website branding and its admin update"),
        (name = "platform", description = "Platform operator: service plans and tenant lifecycle, apart from tenant business data"),
        (name = "campus", description = "Campus and room master data, scoped to the caller's center"),
        (name = "catalog", description = "Subject and course master data, scoped to the caller's center"),
        (name = "scheduling", description = "Classes, weekly sessions, the room/teacher conflict guard and class enrollment"),
        (name = "attendance", description = "Student attendance sheets, session feedback, teacher/TA timesheets, QR self check-in, parent linked-child attendance and computed absence/late alerts"),
        (name = "assignments", description = "Class assignments, student submissions, grading, the weighted gradebook, rubric criteria and examiner assignment"),
        (name = "discussions", description = "Class Q&A: questions, answers, accepted-answer resolution, moderation, the staff inbox with TA dispatch and SLA, and answer snippets"),
        (name = "lessons", description = "Course video lessons, anti-skip watch heartbeat and learning progress")
    ),
    modifiers(&SecurityAddon)
)]
pub struct ApiDoc;

/// Builds the `OpenAPI` document. Pure and deterministic, so tests and the
/// TypeScript client generator can rely on the same output the HTTP
/// endpoint serves.
pub fn document() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_covers_implemented_surface_without_secrets() {
        let json = serde_json::to_value(document()).expect("document serializes");
        assert_eq!(json["openapi"], "3.1.0");
        let paths = json["paths"].as_object().expect("paths object");
        // Health/ready + 18 auth + 11 admin + 2 settings operations.
        for expected in [
            "/health",
            "/ready",
            "/api/v1/auth/login",
            "/api/v1/auth/register",
            "/api/v1/auth/verify-otp",
            "/api/v1/auth/two-factor/verify",
            "/api/v1/auth/me",
            "/api/v1/auth/sessions/{id}",
            "/api/v1/auth/login-history",
            "/api/v1/admin/users",
            "/api/v1/admin/students/bulk-import",
            "/api/v1/admin/parents/link-student",
            "/api/v1/settings/website",
            "/api/v1/admin/settings/website",
            "/api/v1/platform/service-plans",
            "/api/v1/platform/service-plans/{id}",
            "/api/v1/platform/centers",
            "/api/v1/platform/centers/{id}",
            "/api/v1/campuses",
            "/api/v1/campuses/{id}",
            "/api/v1/rooms",
            "/api/v1/rooms/{id}",
            "/api/v1/subjects",
            "/api/v1/subjects/{id}",
            "/api/v1/courses",
            "/api/v1/courses/{id}",
            "/api/v1/classes",
            "/api/v1/classes/{id}",
            "/api/v1/classes/{id}/sessions",
            "/api/v1/classes/{id}/sessions/generate",
            "/api/v1/sessions/{id}",
            "/api/v1/sessions/{id}/reschedule",
            "/api/v1/rooms/conflicts",
            "/api/v1/classes/{id}/students",
            "/api/v1/classes/{id}/students/{studentId}",
            "/api/v1/admin/classes/{id}/students/bulk",
            "/api/v1/sessions/{id}/attendance",
            "/api/v1/sessions/{id}/feedback",
            "/api/v1/attendance/teacher-checkin",
            "/api/v1/attendance/teacher-checkout",
            "/api/v1/attendance/my-timesheet",
            "/api/v1/sessions/{id}/timesheet",
            "/api/v1/sessions/{id}/attendance/qr-code",
            "/api/v1/attendance/qr-checkin",
            "/api/v1/attendance/my-children",
            "/api/v1/attendance/children/{studentId}",
            "/api/v1/attendance/alerts",
            "/api/v1/classes/{id}/assignments",
            "/api/v1/assignments/{id}",
            "/api/v1/assignments/{id}/submissions",
            "/api/v1/submissions/{id}/grade",
            "/api/v1/assignments/{id}/publish-grades",
            "/api/v1/classes/{id}/gradebook",
            "/api/v1/assignments/{id}/rubric",
            "/api/v1/submissions/{id}/rubric-grade",
            "/api/v1/assignments/{id}/examiners",
            "/api/v1/assignments/{id}/examiners/{examinerUserId}",
            "/api/v1/assignments/{id}/examiner-candidates",
            "/api/v1/classes/{id}/questions",
            "/api/v1/questions/{id}",
            "/api/v1/questions/{id}/answers",
            "/api/v1/questions/{id}/accept-answer",
            "/api/v1/answers/{id}",
            "/api/v1/questions/{id}/answers/from-snippet",
            "/api/v1/qa-inbox/questions",
            "/api/v1/qa-inbox/questions/{id}/assign",
            "/api/v1/qa-inbox/questions/{id}/handling-status",
            "/api/v1/qa-snippets",
            "/api/v1/qa-snippets/{id}",
            "/api/v1/courses/{id}/lessons",
            "/api/v1/courses/{id}/progress",
            "/api/v1/lessons/{id}",
            "/api/v1/lessons/{id}/heartbeat",
        ] {
            assert!(paths.contains_key(expected), "missing path {expected}");
        }
        let operations: usize = paths
            .values()
            .map(|item| item.as_object().map_or(0, serde_json::Map::len))
            .sum();
        assert_eq!(operations, 128, "health/ready + 126 API operations");
        // The envelope and bearer scheme are part of the contract.
        let schemas = &json["components"]["schemas"];
        assert!(schemas.get("ErrorEnvelope").is_some());
        assert!(schemas.get("TokenResponse").is_some());
        assert!(json["components"]["securitySchemes"]
            .get("bearer_auth")
            .is_some());
        // Schema only: no example credentials or secret values anywhere.
        let text = json.to_string();
        for forbidden in [
            "dev-only",
            "JWT_SIGNING_KEY",
            "TOTP_ENCRYPTION_KEY",
            "REFRESH_TOKEN_PEPPER",
            "lms_dev_password",
        ] {
            assert!(!text.contains(forbidden), "document leaks {forbidden}");
        }
    }
}
