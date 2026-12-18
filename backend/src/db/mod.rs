//! PostgreSQL connection pool and schema migrations.
//!
//! PostgreSQL is the source of truth (backend rules, section 1), so the
//! process connects and applies pending sqlx migrations before it starts
//! serving traffic; a database that cannot be reached fails startup fast
//! instead of surfacing as request errors later.

use std::borrow::Cow;
use std::time::Duration;

use sqlx::migrate::{Migration, MigrationType, Migrator};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

use crate::config::AppConfig;

/// Embedded migrations, in version order. Each entry mirrors one file in
/// `backend/migrations/` (version and description match the file name) and
/// embeds its SQL with `include_str!` so the binary is self-contained.
///
/// The list is explicit instead of using the `sqlx::migrate!` macro because
/// that macro's crate pulls the MySQL/SQLite drivers (and their vulnerable
/// transitive dependencies) into the lockfile even though this service only
/// uses PostgreSQL; the security audit scans the whole lockfile.
fn migrator() -> Migrator {
    Migrator::with_migrations(vec![
        Migration::new(
            1,
            Cow::Borrowed("init"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0001_init.sql")),
            false,
        ),
        Migration::new(
            2,
            Cow::Borrowed("refresh_token_rotation"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0002_refresh_token_rotation.sql"
            )),
            false,
        ),
        Migration::new(
            3,
            Cow::Borrowed("rbac_permissions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0003_rbac_permissions.sql")),
            false,
        ),
        Migration::new(
            4,
            Cow::Borrowed("login_lockout"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0004_login_lockout.sql")),
            false,
        ),
        Migration::new(
            5,
            Cow::Borrowed("must_change_password"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0005_must_change_password.sql"
            )),
            false,
        ),
        Migration::new(
            6,
            Cow::Borrowed("parent_student_links"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0006_parent_student_links.sql"
            )),
            false,
        ),
        Migration::new(
            7,
            Cow::Borrowed("account_invites"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0007_account_invites.sql")),
            false,
        ),
        Migration::new(
            8,
            Cow::Borrowed("password_reset_codes"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0008_password_reset_codes.sql"
            )),
            false,
        ),
        Migration::new(
            9,
            Cow::Borrowed("website_settings"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0009_website_settings.sql")),
            false,
        ),
        Migration::new(
            10,
            Cow::Borrowed("registration_otp_codes"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0010_registration_otp_codes.sql"
            )),
            false,
        ),
        Migration::new(
            11,
            Cow::Borrowed("two_factor_totp"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0011_two_factor_totp.sql")),
            false,
        ),
        Migration::new(
            12,
            Cow::Borrowed("login_history_index"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0012_login_history_index.sql"
            )),
            false,
        ),
        Migration::new(
            13,
            Cow::Borrowed("platform_admin_service_plans"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0013_platform_admin_service_plans.sql"
            )),
            false,
        ),
        Migration::new(
            14,
            Cow::Borrowed("campuses_rooms"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0014_campuses_rooms.sql")),
            false,
        ),
        Migration::new(
            15,
            Cow::Borrowed("subjects_courses"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0015_subjects_courses.sql")),
            false,
        ),
        Migration::new(
            16,
            Cow::Borrowed("classes_sessions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0016_classes_sessions.sql")),
            false,
        ),
        Migration::new(
            17,
            Cow::Borrowed("enrollments"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0017_enrollments.sql")),
            false,
        ),
        Migration::new(
            18,
            Cow::Borrowed("attendance_feedback"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0018_attendance_feedback.sql"
            )),
            false,
        ),
        Migration::new(
            19,
            Cow::Borrowed("teacher_attendance"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0019_teacher_attendance.sql")),
            false,
        ),
        Migration::new(
            20,
            Cow::Borrowed("attendance_qr_checkin"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0020_attendance_qr_checkin.sql"
            )),
            false,
        ),
        Migration::new(
            21,
            Cow::Borrowed("assignments_submissions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0021_assignments_submissions.sql"
            )),
            false,
        ),
        Migration::new(
            22,
            Cow::Borrowed("parent_attendance_read"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0022_parent_attendance_read.sql"
            )),
            false,
        ),
        Migration::new(
            23,
            Cow::Borrowed("class_discussions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0023_class_discussions.sql")),
            false,
        ),
        Migration::new(
            24,
            Cow::Borrowed("course_lessons_progress"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0024_course_lessons_progress.sql"
            )),
            false,
        ),
        Migration::new(
            25,
            Cow::Borrowed("assignment_rubrics"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0025_assignment_rubrics.sql")),
            false,
        ),
        Migration::new(
            26,
            Cow::Borrowed("qa_inbox_snippets"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0026_qa_inbox_snippets.sql")),
            false,
        ),
        Migration::new(
            27,
            Cow::Borrowed("assignment_weights_parent_gradebook"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0027_assignment_weights_parent_gradebook.sql"
            )),
            false,
        ),
        Migration::new(
            28,
            Cow::Borrowed("assignment_examiners"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0028_assignment_examiners.sql"
            )),
            false,
        ),
        Migration::new(
            29,
            Cow::Borrowed("gradebook_config_proposals"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0029_gradebook_config_proposals.sql"
            )),
            false,
        ),
        Migration::new(
            30,
            Cow::Borrowed("coordinator_today_board"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0030_coordinator_today_board.sql"
            )),
            false,
        ),
        Migration::new(
            31,
            Cow::Borrowed("class_broadcasts"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0031_class_broadcasts.sql")),
            false,
        ),
        Migration::new(
            32,
            Cow::Borrowed("student_care_logs"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0032_student_care_logs.sql")),
            false,
        ),
        Migration::new(
            33,
            Cow::Borrowed("transfer_requests"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0033_transfer_requests.sql")),
            false,
        ),
        Migration::new(
            34,
            Cow::Borrowed("makeup_sessions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0034_makeup_sessions.sql")),
            false,
        ),
        Migration::new(
            35,
            Cow::Borrowed("session_incidents"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0035_session_incidents.sql")),
            false,
        ),
        Migration::new(
            36,
            Cow::Borrowed("parent_digest_materials"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0036_parent_digest_materials.sql"
            )),
            false,
        ),
        Migration::new(
            37,
            Cow::Borrowed("live_cockpit_polls"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0037_live_cockpit_polls.sql")),
            false,
        ),
        Migration::new(
            38,
            Cow::Borrowed("substitute_requests"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0038_substitute_requests.sql"
            )),
            false,
        ),
        Migration::new(
            39,
            Cow::Borrowed("teacher_availability"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0039_teacher_availability.sql"
            )),
            false,
        ),
        Migration::new(
            40,
            Cow::Borrowed("pedagogy_notes_exercise_templates"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0040_pedagogy_notes_exercise_templates.sql"
            )),
            false,
        ),
        Migration::new(
            41,
            Cow::Borrowed("voice_feedback"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0041_voice_feedback.sql")),
            false,
        ),
        Migration::new(
            42,
            Cow::Borrowed("class_whiteboards"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0042_class_whiteboards.sql")),
            false,
        ),
        Migration::new(
            43,
            Cow::Borrowed("grading_suggestions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0043_grading_suggestions.sql"
            )),
            false,
        ),
        Migration::new(
            44,
            Cow::Borrowed("question_bank_quizzes"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0044_question_bank_quizzes.sql"
            )),
            false,
        ),
        Migration::new(
            45,
            Cow::Borrowed("exam_gradebook_anticheat"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0045_exam_gradebook_anticheat.sql"
            )),
            false,
        ),
        Migration::new(
            46,
            Cow::Borrowed("capstone_defense"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0046_capstone_defense.sql")),
            false,
        ),
        Migration::new(
            47,
            Cow::Borrowed("certificates"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0047_certificates.sql")),
            false,
        ),
        Migration::new(
            48,
            Cow::Borrowed("discount_codes"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0048_discount_codes.sql")),
            false,
        ),
        Migration::new(
            49,
            Cow::Borrowed("course_checkout"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0049_course_checkout.sql")),
            false,
        ),
        Migration::new(
            50,
            Cow::Borrowed("training_contracts"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0050_training_contracts.sql")),
            false,
        ),
        Migration::new(
            51,
            Cow::Borrowed("teacher_payroll"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0051_teacher_payroll.sql")),
            false,
        ),
        Migration::new(
            52,
            Cow::Borrowed("notification_center"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0052_notification_center.sql"
            )),
            false,
        ),
        Migration::new(
            53,
            Cow::Borrowed("exam_matrix_templates"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0053_exam_matrix_templates.sql"
            )),
            false,
        ),
        Migration::new(
            54,
            Cow::Borrowed("bank_folders_tags_shares"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0054_bank_folders_tags_shares.sql"
            )),
            false,
        ),
        Migration::new(
            55,
            Cow::Borrowed("trash_permissions"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0055_trash_permissions.sql")),
            false,
        ),
        Migration::new(
            56,
            Cow::Borrowed("teacher_groups_shared_classes"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0056_teacher_groups_shared_classes.sql"
            )),
            false,
        ),
        Migration::new(
            57,
            Cow::Borrowed("practice_packs"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0057_practice_packs.sql")),
            false,
        ),
        Migration::new(
            58,
            Cow::Borrowed("offline_exam_packages"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!(
                "../../migrations/0058_offline_exam_packages.sql"
            )),
            false,
        ),
        Migration::new(
            59,
            Cow::Borrowed("device_activation"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0059_device_activation.sql")),
            false,
        ),
        Migration::new(
            60,
            Cow::Borrowed("captcha_exam_otp"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0060_captcha_exam_otp.sql")),
            false,
        ),
        Migration::new(
            61,
            Cow::Borrowed("item_analysis"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0061_item_analysis.sql")),
            false,
        ),
        Migration::new(
            62,
            Cow::Borrowed("exam_proctoring"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0062_exam_proctoring.sql")),
            false,
        ),
        Migration::new(
            63,
            Cow::Borrowed("exam_client"),
            MigrationType::Simple,
            sqlx::SqlStr::from_static(include_str!("../../migrations/0063_exam_client.sql")),
            false,
        ),
    ])
}

/// Creates the connection pool and applies pending migrations.
///
/// The pool size is bounded by configuration
/// (`DATABASE_POOL_MAX_CONNECTIONS`) and acquiring a connection times out
/// after five seconds so a saturated pool fails visibly instead of hanging
/// requests indefinitely.
pub async fn connect(config: &AppConfig) -> Result<PgPool, sqlx::Error> {
    let pool = PgPoolOptions::new()
        .max_connections(config.database_pool_max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;
    migrator().run(&pool).await.map_err(sqlx::Error::from)?;
    Ok(pool)
}

/// Checks that the database answers a trivial query; used by the readiness
/// probe so it reflects real dependency health, not just process liveness.
pub async fn ping(pool: &PgPool) -> Result<(), sqlx::Error> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_version_ordered_and_nonempty() {
        let migrator = migrator();
        assert!(!migrator.migrations.is_empty());
        assert!(migrator
            .migrations
            .windows(2)
            .all(|pair| pair[0].version < pair[1].version));
    }

    #[test]
    fn every_migration_file_is_registered() {
        // The explicit list above once missed 0006/0007 while their files
        // and endpoints shipped, so a fresh database never got those
        // tables. Compare against the files on disk to keep that from
        // recurring silently.
        let migrations_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let mut file_versions: Vec<i64> = std::fs::read_dir(&migrations_dir)
            .expect("migrations directory must exist")
            .map(|entry| entry.expect("migration entry must be readable").file_name())
            .filter_map(|name| {
                let name = name.to_string_lossy();
                name.split('_').next()?.parse::<i64>().ok()
            })
            .collect();
        file_versions.sort_unstable();
        let registered_versions: Vec<i64> =
            migrator().migrations.iter().map(|m| m.version).collect();
        assert_eq!(registered_versions, file_versions);
    }
}
