//! First-run bootstrap and opt-in demo seed data.
//!
//! A fresh deployment has roles, permissions and the four sample service
//! plans from migrations, but nobody who can sign in: the platform API
//! deliberately cannot create the first `PLATFORM_ADMIN`. This module
//! closes that gap at startup, driven only by environment configuration:
//!
//! * When `BOOTSTRAP_PLATFORM_ADMIN_EMAIL` and
//!   `BOOTSTRAP_PLATFORM_ADMIN_PASSWORD` are set and no platform admin
//!   exists yet, the first one is created with a temporary password that
//!   must be changed at first sign-in. Once any platform admin exists the
//!   variables are ignored, so leaving them set across restarts (or
//!   removing them after first boot, the recommended hygiene) is safe.
//!   There is no default account and no guessable password.
//! * When `SEED_DEMO_DATA=true`, a fictional demo center ("Trung tâm
//!   Ánh Dương") with two campuses, sample rooms and one sample account
//!   per in-center role is seeded
//!   idempotently for sales demos and local development. It is off by
//!   default and needs `SEED_DEMO_PASSWORD`; sample accounts also must
//!   change their temporary password at first sign-in.
//!
//! Both steps run in a transaction under an advisory lock so concurrent
//! replicas cannot race, and neither logs nor audits the passwords.

use sqlx::PgPool;

use crate::config::AppConfig;
use crate::modules::auth::password::{hash_password, validate_new_password};

/// Advisory-lock keys serializing the startup seed steps across replicas.
const BOOTSTRAP_LOCK_KEY: i64 = 8_641_001;
const DEMO_SEED_LOCK_KEY: i64 = 8_641_002;

/// Fictional demo center seeded only when `SEED_DEMO_DATA=true`.
pub const DEMO_CENTER_SLUG: &str = "anh-duong";
/// Display name of the fictional demo center.
pub const DEMO_CENTER_NAME: &str = "Trung tâm Ánh Dương";

/// One sample account of the demo seed: system role code, fictional
/// email and display name. Emails use the reserved `example.com` domain
/// so demo data can never collide with a real person's mailbox.
pub struct DemoAccount {
    pub role_code: &'static str,
    pub email: &'static str,
    pub full_name: &'static str,
}

/// Sample accounts covering the eight in-center roles.
pub const DEMO_ACCOUNTS: &[DemoAccount] = &[
    DemoAccount {
        role_code: "SUPER_ADMIN",
        email: "admin@anh-duong.example.com",
        full_name: "Quản trị Ánh Dương",
    },
    DemoAccount {
        role_code: "ACADEMIC_MANAGER",
        email: "manager@anh-duong.example.com",
        full_name: "Quản lý đào tạo Ánh Dương",
    },
    DemoAccount {
        role_code: "CLASS_COORDINATOR",
        email: "coordinator@anh-duong.example.com",
        full_name: "Điều phối lớp Ánh Dương",
    },
    DemoAccount {
        role_code: "TEACHER",
        email: "teacher@anh-duong.example.com",
        full_name: "Giáo viên Ánh Dương",
    },
    DemoAccount {
        role_code: "TA",
        email: "ta@anh-duong.example.com",
        full_name: "Trợ giảng Ánh Dương",
    },
    DemoAccount {
        role_code: "EXAMINER",
        email: "examiner@anh-duong.example.com",
        full_name: "Giám khảo Ánh Dương",
    },
    DemoAccount {
        role_code: "STUDENT",
        email: "student@anh-duong.example.com",
        full_name: "Học viên Ánh Dương",
    },
    DemoAccount {
        role_code: "PARENT",
        email: "parent@anh-duong.example.com",
        full_name: "Phụ huynh Ánh Dương",
    },
];

/// One sample room of the demo seed: operational code, display name,
/// seat capacity and room type (campus handler allowlist).
pub struct DemoRoom {
    pub code: &'static str,
    pub name: &'static str,
    pub capacity: i32,
    pub room_type: &'static str,
}

/// One sample campus of the demo seed with its rooms. Codes and names
/// are fictional, matching the two-campus sales-demo shape in the docs.
pub struct DemoCampus {
    pub code: &'static str,
    pub name: &'static str,
    pub address: &'static str,
    pub rooms: &'static [DemoRoom],
}

/// Two fictional campuses with sample rooms, seeded idempotently with
/// the demo center so the campus/room screens and later scheduling
/// demos have data from the first boot.
pub const DEMO_CAMPUSES: &[DemoCampus] = &[
    DemoCampus {
        code: "CS1",
        name: "Cơ sở 1 — Ánh Dương",
        address: "Số 1 đường Mẫu, phường Demo",
        rooms: &[
            DemoRoom {
                code: "P101",
                name: "Phòng học 101",
                capacity: 30,
                room_type: "classroom",
            },
            DemoRoom {
                code: "P102",
                name: "Phòng học 102",
                capacity: 24,
                room_type: "classroom",
            },
            DemoRoom {
                code: "LAB1",
                name: "Phòng máy tính 1",
                capacity: 20,
                room_type: "computer_lab",
            },
        ],
    },
    DemoCampus {
        code: "CS2",
        name: "Cơ sở 2 — Ánh Dương",
        address: "Số 2 đường Mẫu, phường Demo",
        rooms: &[
            DemoRoom {
                code: "P201",
                name: "Phòng học 201",
                capacity: 28,
                room_type: "classroom",
            },
            DemoRoom {
                code: "P202",
                name: "Phòng Robotics",
                capacity: 16,
                room_type: "lab",
            },
        ],
    },
];

/// One sample course of the demo seed. Fees are reference tuition in
/// integer VND matching the fictional sales-demo ranges in the docs.
pub struct DemoCourse {
    pub code: &'static str,
    pub name: &'static str,
    pub target_audience: &'static str,
    pub min_age: Option<i32>,
    pub max_age: Option<i32>,
    pub total_sessions: i32,
    pub session_duration_minutes: i32,
    pub tuition_fee_vnd: i64,
}

/// One sample subject of the demo seed with its courses.
pub struct DemoSubject {
    pub code: &'static str,
    pub name: &'static str,
    pub courses: &'static [DemoCourse],
}

/// Fictional catalog of the demo center: robotics and block coding for
/// children, web programming for students, data analysis for working
/// learners (the sales-demo shape in the docs). Seeded published so
/// student/parent demo accounts can see them.
pub const DEMO_SUBJECTS: &[DemoSubject] = &[
    DemoSubject {
        code: "ROBOTICS",
        name: "Robotics",
        courses: &[DemoCourse {
            code: "ROBO-101",
            name: "Robotics nhập môn",
            target_audience: "children",
            min_age: Some(6),
            max_age: Some(12),
            total_sessions: 24,
            session_duration_minutes: 90,
            tuition_fee_vnd: 7_200_000,
        }],
    },
    DemoSubject {
        code: "CODING",
        name: "Lập trình",
        courses: &[
            DemoCourse {
                code: "BLOCK-101",
                name: "Lập trình khối lệnh",
                target_audience: "children",
                min_age: Some(7),
                max_age: Some(13),
                total_sessions: 32,
                session_duration_minutes: 90,
                tuition_fee_vnd: 8_000_000,
            },
            DemoCourse {
                code: "WEB-201",
                name: "Lập trình Web",
                target_audience: "students",
                min_age: Some(14),
                max_age: None,
                total_sessions: 48,
                session_duration_minutes: 120,
                tuition_fee_vnd: 14_400_000,
            },
        ],
    },
    DemoSubject {
        code: "DATA",
        name: "Dữ liệu",
        courses: &[DemoCourse {
            code: "DATA-301",
            name: "Phân tích dữ liệu cho người đi làm",
            target_audience: "working_learners",
            min_age: Some(18),
            max_age: None,
            total_sessions: 36,
            session_duration_minutes: 120,
            tuition_fee_vnd: 24_000_000,
        }],
    },
];

/// What the bootstrap step decided, kept pure so the rules are testable
/// without a database.
#[derive(Debug, PartialEq, Eq)]
pub enum BootstrapDecision {
    /// No bootstrap variables configured; startup continues without one.
    NotConfigured,
    /// A platform admin already exists; the variables are ignored.
    AlreadyBootstrapped,
    /// Create the first platform admin now.
    Create,
}

/// Decides the bootstrap action from configuration presence and the
/// current platform-admin count. Configuration alone never creates a
/// second admin, and an existing admin is never modified.
/// Whether the bootstrap environment variables are set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootstrapConfig {
    /// Both bootstrap variables are present.
    Configured,
    /// Bootstrap variables are absent (the normal state after setup).
    NotConfigured,
}

pub fn bootstrap_decision(
    config: BootstrapConfig,
    existing_platform_admins: i64,
) -> BootstrapDecision {
    if config == BootstrapConfig::NotConfigured {
        BootstrapDecision::NotConfigured
    } else if existing_platform_admins > 0 {
        BootstrapDecision::AlreadyBootstrapped
    } else {
        BootstrapDecision::Create
    }
}

/// Summary of the startup seed steps, for the startup log line.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SeedReport {
    pub platform_admin_created: bool,
    pub demo_center_created: bool,
    pub demo_accounts_created: usize,
    pub demo_campuses_created: usize,
    pub demo_rooms_created: usize,
    pub demo_subjects_created: usize,
    pub demo_courses_created: usize,
    pub demo_classes_created: usize,
    pub demo_sessions_created: usize,
    pub demo_enrollments_created: usize,
}

/// Runs the configured startup seed steps after migrations. Missing
/// bootstrap configuration only logs a warning (a deployment that
/// already has its admin must keep starting); a configured step that
/// fails is a startup error, so a half-seeded system never serves
/// traffic silently.
pub async fn run_startup_seeds(pool: &PgPool, config: &AppConfig) -> Result<SeedReport, String> {
    let mut report = SeedReport {
        platform_admin_created: bootstrap_platform_admin(pool, config).await?,
        ..SeedReport::default()
    };
    if config.seed_demo_data {
        let demo = seed_demo_data(pool, config).await?;
        report.demo_center_created = demo.center;
        report.demo_accounts_created = demo.accounts;
        report.demo_campuses_created = demo.campuses;
        report.demo_rooms_created = demo.rooms;
        report.demo_subjects_created = demo.subjects;
        report.demo_courses_created = demo.courses;
        report.demo_classes_created = demo.classes;
        report.demo_sessions_created = demo.sessions;
        report.demo_enrollments_created = demo.enrollments;
    }
    Ok(report)
}

/// Creates the first `PLATFORM_ADMIN` account from environment
/// configuration when none exists yet. Returns whether it created one.
async fn bootstrap_platform_admin(pool: &PgPool, config: &AppConfig) -> Result<bool, String> {
    let Some(bootstrap) = &config.bootstrap_platform_admin else {
        tracing::warn!(
            "BOOTSTRAP_PLATFORM_ADMIN_EMAIL/PASSWORD not set; skipping first \
             platform admin bootstrap (expected once an admin exists)"
        );
        return Ok(false);
    };
    validate_new_password(&bootstrap.password, &bootstrap.email, &bootstrap.full_name)
        .map_err(|reason| format!("BOOTSTRAP_PLATFORM_ADMIN_PASSWORD is too weak: {reason}"))?;
    let password_hash = hash_password(&bootstrap.password)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("bootstrap transaction failed: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(BOOTSTRAP_LOCK_KEY)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("bootstrap lock failed: {error}"))?;

    let existing: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users u \
         JOIN user_roles ur ON ur.user_id = u.id \
         JOIN roles r ON r.id = ur.role_id \
         WHERE r.code = 'PLATFORM_ADMIN' AND r.center_id IS NULL \
           AND u.center_id IS NULL",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("bootstrap check failed: {error}"))?;

    match bootstrap_decision(BootstrapConfig::Configured, existing) {
        BootstrapDecision::AlreadyBootstrapped => {
            tracing::info!(
                "platform admin already exists; ignoring BOOTSTRAP_PLATFORM_ADMIN_* \
                 (remove them from the environment)"
            );
            return Ok(false);
        }
        BootstrapDecision::Create => {}
        BootstrapDecision::NotConfigured => unreachable!("configuration checked above"),
    }

    // A center-less account with this email but without the role is an
    // operator mistake to surface, not an account to silently promote.
    let email_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM users WHERE center_id IS NULL AND email = $1)",
    )
    .bind(&bootstrap.email)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("bootstrap check failed: {error}"))?;
    if email_taken {
        return Err(
            "BOOTSTRAP_PLATFORM_ADMIN_EMAIL already belongs to a center-less \
             account without the PLATFORM_ADMIN role; resolve it manually"
                .to_string(),
        );
    }

    let user_id: String = sqlx::query_scalar(
        "INSERT INTO users (center_id, email, password_hash, full_name, \
                            status, must_change_password) \
         VALUES (NULL, $1, $2, $3, 'active', true) RETURNING id::text",
    )
    .bind(&bootstrap.email)
    .bind(&password_hash)
    .bind(&bootstrap.full_name)
    .fetch_one(&mut *tx)
    .await
    .map_err(|error| format!("bootstrap insert failed: {error}"))?;
    assign_system_role(&mut tx, &user_id, "PLATFORM_ADMIN").await?;
    insert_audit(
        &mut tx,
        None,
        "platform_admin.bootstrapped",
        "user",
        &user_id,
    )
    .await?;
    tx.commit()
        .await
        .map_err(|error| format!("bootstrap commit failed: {error}"))?;
    tracing::info!(
        "bootstrapped the first platform admin from environment configuration; \
         the temporary password must be changed at first sign-in and the \
         BOOTSTRAP_PLATFORM_ADMIN_* variables should now be removed"
    );
    Ok(true)
}

/// What one demo-seed run created; existing rows are left untouched.
#[derive(Default)]
struct DemoSeedOutcome {
    center: bool,
    accounts: usize,
    campuses: usize,
    rooms: usize,
    subjects: usize,
    courses: usize,
    classes: usize,
    sessions: usize,
    enrollments: usize,
}

/// Seeds the fictional demo center, its campuses/rooms and its sample
/// accounts. Idempotent: existing rows are left untouched, so restarts
/// and operator edits to the demo center survive.
async fn seed_demo_data(pool: &PgPool, config: &AppConfig) -> Result<DemoSeedOutcome, String> {
    let password = config
        .seed_demo_password
        .as_deref()
        .ok_or_else(|| "SEED_DEMO_PASSWORD is required when SEED_DEMO_DATA=true".to_string())?;
    let password_hash = hash_password(password)?;

    let mut tx = pool
        .begin()
        .await
        .map_err(|error| format!("demo seed transaction failed: {error}"))?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(DEMO_SEED_LOCK_KEY)
        .execute(&mut *tx)
        .await
        .map_err(|error| format!("demo seed lock failed: {error}"))?;

    // Attach the growth sample plan when the migration seed is present;
    // the demo still works if an operator removed it.
    let center_id: Option<String> = sqlx::query_scalar(
        "INSERT INTO centers (name, slug, status, service_plan_id) \
         VALUES ($1, $2, 'active', \
                 (SELECT id FROM service_plans WHERE code = 'growth')) \
         ON CONFLICT (slug) DO NOTHING RETURNING id::text",
    )
    .bind(DEMO_CENTER_NAME)
    .bind(DEMO_CENTER_SLUG)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("demo center seed failed: {error}"))?;
    let center_created = center_id.is_some();
    let center_id = match center_id {
        Some(id) => id,
        None => sqlx::query_scalar("SELECT id::text FROM centers WHERE slug = $1")
            .bind(DEMO_CENTER_SLUG)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo center lookup failed: {error}"))?,
    };

    let mut accounts_created = 0usize;
    for account in DEMO_ACCOUNTS {
        let user_id: Option<String> = sqlx::query_scalar(
            "INSERT INTO users (center_id, email, password_hash, full_name, \
                                status, must_change_password) \
             VALUES ($1::uuid, $2, $3, $4, 'active', true) \
             ON CONFLICT (center_id, email) DO NOTHING RETURNING id::text",
        )
        .bind(&center_id)
        .bind(account.email)
        .bind(&password_hash)
        .bind(account.full_name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo account seed failed: {error}"))?;
        let user_id = match user_id {
            Some(id) => {
                accounts_created += 1;
                id
            }
            None => sqlx::query_scalar(
                "SELECT id::text FROM users WHERE center_id = $1::uuid AND email = $2",
            )
            .bind(&center_id)
            .bind(account.email)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo account lookup failed: {error}"))?,
        };
        // Role assignment is also idempotent, so an account created by
        // an earlier partial run still ends up with its sample role.
        assign_system_role(&mut tx, &user_id, account.role_code).await?;
    }

    // Campuses and rooms follow the same idempotent shape: insert the
    // fictional rows that are missing, never overwrite operator edits.
    // A campus an operator soft-deleted is re-created by the next seed
    // run while SEED_DEMO_DATA stays on, which is the documented demo
    // behaviour; production never enables the seed.
    let mut campuses_created = 0usize;
    let mut rooms_created = 0usize;
    for campus in DEMO_CAMPUSES {
        let campus_id: Option<String> = sqlx::query_scalar(
            "INSERT INTO campuses (center_id, code, name, address, status) \
             VALUES ($1::uuid, $2, $3, $4, 'active') \
             ON CONFLICT (center_id, code) WHERE deleted_at IS NULL \
             DO NOTHING RETURNING id::text",
        )
        .bind(&center_id)
        .bind(campus.code)
        .bind(campus.name)
        .bind(campus.address)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo campus seed failed: {error}"))?;
        let campus_id = match campus_id {
            Some(id) => {
                campuses_created += 1;
                id
            }
            None => sqlx::query_scalar(
                "SELECT id::text FROM campuses \
                 WHERE center_id = $1::uuid AND code = $2 AND deleted_at IS NULL",
            )
            .bind(&center_id)
            .bind(campus.code)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo campus lookup failed: {error}"))?,
        };
        for room in campus.rooms {
            let room_id: Option<String> = sqlx::query_scalar(
                "INSERT INTO rooms \
                     (center_id, campus_id, code, name, capacity, room_type, status) \
                 VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, 'active') \
                 ON CONFLICT (campus_id, code) WHERE deleted_at IS NULL \
                 DO NOTHING RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&campus_id)
            .bind(room.code)
            .bind(room.name)
            .bind(room.capacity)
            .bind(room.room_type)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| format!("demo room seed failed: {error}"))?;
            if room_id.is_some() {
                rooms_created += 1;
            }
        }
    }

    // Subjects and courses follow the same idempotent shape.
    let mut subjects_created = 0usize;
    let mut courses_created = 0usize;
    for subject in DEMO_SUBJECTS {
        let subject_id: Option<String> = sqlx::query_scalar(
            "INSERT INTO subjects (center_id, code, name, status) \
             VALUES ($1::uuid, $2, $3, 'active') \
             ON CONFLICT (center_id, code) WHERE deleted_at IS NULL \
             DO NOTHING RETURNING id::text",
        )
        .bind(&center_id)
        .bind(subject.code)
        .bind(subject.name)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo subject seed failed: {error}"))?;
        let subject_id = match subject_id {
            Some(id) => {
                subjects_created += 1;
                id
            }
            None => sqlx::query_scalar(
                "SELECT id::text FROM subjects \
                 WHERE center_id = $1::uuid AND code = $2 AND deleted_at IS NULL",
            )
            .bind(&center_id)
            .bind(subject.code)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo subject lookup failed: {error}"))?,
        };
        for course in subject.courses {
            let course_id: Option<String> = sqlx::query_scalar(
                "INSERT INTO courses (center_id, subject_id, code, name, \
                     target_audience, min_age, max_age, total_sessions, \
                     session_duration_minutes, tuition_fee_vnd, status) \
                 VALUES ($1::uuid, $2::uuid, $3, $4, $5, $6, $7, $8, $9, $10, \
                         'published') \
                 ON CONFLICT (center_id, code) WHERE deleted_at IS NULL \
                 DO NOTHING RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&subject_id)
            .bind(course.code)
            .bind(course.name)
            .bind(course.target_audience)
            .bind(course.min_age)
            .bind(course.max_age)
            .bind(course.total_sessions)
            .bind(course.session_duration_minutes)
            .bind(course.tuition_fee_vnd)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| format!("demo course seed failed: {error}"))?;
            if course_id.is_some() {
                courses_created += 1;
            }
        }
    }

    // One sample class with a weekly schedule, so the scheduling
    // screens and the conflict guard have data from the first boot.
    // Fixed fictional dates keep the seed idempotent across restarts.
    let mut classes_created = 0usize;
    let mut sessions_created = 0usize;
    let mut enrollments_created = 0usize;
    let demo_course_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM courses          WHERE center_id = $1::uuid AND code = 'ROBO-101' AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("demo class course lookup failed: {error}"))?;
    let demo_campus_id: Option<String> = sqlx::query_scalar(
        "SELECT id::text FROM campuses          WHERE center_id = $1::uuid AND code = 'CS1' AND deleted_at IS NULL",
    )
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|error| format!("demo class campus lookup failed: {error}"))?;
    if let (Some(course_id), Some(campus_id)) = (demo_course_id, demo_campus_id) {
        let teacher_id: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM users              WHERE center_id = $1::uuid AND email = 'teacher@anh-duong.example.com'",
        )
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo class teacher lookup failed: {error}"))?;
        let assistant_id: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM users              WHERE center_id = $1::uuid AND email = 'ta@anh-duong.example.com'",
        )
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo class assistant lookup failed: {error}"))?;
        let class_id: Option<String> = sqlx::query_scalar(
            "INSERT INTO classes (center_id, course_id, campus_id, code, name,                  teacher_id, assistant_id, capacity, start_date, end_date, status)              VALUES ($1::uuid, $2::uuid, $3::uuid, 'ROBO-101-A',                      'Robotics nhập môn — lớp A', $4::uuid, $5::uuid, 16,                      DATE '2027-01-04', DATE '2027-02-22', 'planned')              ON CONFLICT (center_id, code) WHERE deleted_at IS NULL              DO NOTHING RETURNING id::text",
        )
        .bind(&center_id)
        .bind(&course_id)
        .bind(&campus_id)
        .bind(teacher_id.as_deref())
        .bind(assistant_id.as_deref())
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo class seed failed: {error}"))?;
        let class_id = match class_id {
            Some(id) => {
                classes_created += 1;
                id
            }
            None => sqlx::query_scalar(
                "SELECT id::text FROM classes                  WHERE center_id = $1::uuid AND code = 'ROBO-101-A'                    AND deleted_at IS NULL",
            )
            .bind(&center_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| format!("demo class lookup failed: {error}"))?,
        };
        let room_id: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM rooms              WHERE center_id = $1::uuid AND campus_id = $2::uuid                AND code = 'P101' AND deleted_at IS NULL",
        )
        .bind(&center_id)
        .bind(&campus_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo class room lookup failed: {error}"))?;
        // Eight Monday-evening sessions, 18:00-19:30 (+07:00).
        for week in 0..8 {
            let day_of_year = 4 + week * 7;
            let (month, day) = if day_of_year <= 31 {
                (1, day_of_year)
            } else {
                (2, day_of_year - 31)
            };
            let starts_at = format!("2027-{month:02}-{day:02}T18:00:00+07:00");
            let ends_at = starts_at.replace("T18:00", "T19:30");
            let session_id: Option<String> = sqlx::query_scalar(
                "INSERT INTO class_sessions (center_id, class_id, room_id,                      teacher_id, assistant_id, starts_at, ends_at, topic)                  VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid,                          $6::timestamptz, $7::timestamptz, 'Buổi học Robotics')                  ON CONFLICT (class_id, starts_at) WHERE deleted_at IS NULL                  DO NOTHING RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&class_id)
            .bind(room_id.as_deref())
            .bind(teacher_id.as_deref())
            .bind(assistant_id.as_deref())
            .bind(&starts_at)
            .bind(&ends_at)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| format!("demo session seed failed: {error}"))?;
            if session_id.is_some() {
                sessions_created += 1;
            }
        }
        // The demo student sits in the sample class, so the roster
        // and seat summary have data from the first boot.
        let student_id: Option<String> = sqlx::query_scalar(
            "SELECT id::text FROM users \
             WHERE center_id = $1::uuid \
               AND email = 'student@anh-duong.example.com'",
        )
        .bind(&center_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| format!("demo enrollment student lookup failed: {error}"))?;
        if let Some(student_id) = student_id {
            let enrollment_id: Option<String> = sqlx::query_scalar(
                "INSERT INTO enrollments (center_id, class_id, student_id) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid) \
                 ON CONFLICT (class_id, student_id) \
                     WHERE status = 'active' AND deleted_at IS NULL \
                 DO NOTHING RETURNING id::text",
            )
            .bind(&center_id)
            .bind(&class_id)
            .bind(&student_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| format!("demo enrollment seed failed: {error}"))?;
            if enrollment_id.is_some() {
                enrollments_created += 1;
            }
        }
    }

    if center_created
        || accounts_created > 0
        || campuses_created > 0
        || rooms_created > 0
        || subjects_created > 0
        || courses_created > 0
        || classes_created > 0
        || sessions_created > 0
        || enrollments_created > 0
    {
        insert_audit(
            &mut tx,
            Some(&center_id),
            "demo_data.seeded",
            "center",
            &center_id,
        )
        .await?;
    }
    tx.commit()
        .await
        .map_err(|error| format!("demo seed commit failed: {error}"))?;
    tracing::info!(
        center_created,
        accounts_created,
        campuses_created,
        rooms_created,
        subjects_created,
        courses_created,
        classes_created,
        sessions_created,
        enrollments_created,
        "demo seed data ensured (fictional center, sample accounts must \
         change their temporary password at first sign-in)"
    );
    Ok(DemoSeedOutcome {
        center: center_created,
        accounts: accounts_created,
        campuses: campuses_created,
        rooms: rooms_created,
        subjects: subjects_created,
        courses: courses_created,
        classes: classes_created,
        sessions: sessions_created,
        enrollments: enrollments_created,
    })
}

/// Grants a system role (`center_id IS NULL`) to a user, idempotently.
async fn assign_system_role(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: &str,
    role_code: &str,
) -> Result<(), String> {
    let inserted = sqlx::query(
        "INSERT INTO user_roles (user_id, role_id) \
         SELECT $1::uuid, r.id FROM roles r \
         WHERE r.code = $2 AND r.center_id IS NULL \
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(role_code)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("role assignment failed: {error}"))?;
    // Zero rows can mean "already assigned" or "role missing"; only the
    // latter is an error, and the seeded roles must always exist.
    if inserted.rows_affected() == 0 {
        let assigned: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM user_roles ur \
             JOIN roles r ON r.id = ur.role_id \
             WHERE ur.user_id = $1::uuid AND r.code = $2 AND r.center_id IS NULL)",
        )
        .bind(user_id)
        .bind(role_code)
        .fetch_one(&mut **tx)
        .await
        .map_err(|error| format!("role assignment check failed: {error}"))?;
        if !assigned {
            return Err(format!("system role {role_code} is not seeded"));
        }
    }
    Ok(())
}

/// Writes an audit row for a seed step. Metadata stays empty: the action
/// name is the record, and no email or password material is copied in.
async fn insert_audit(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: Option<&str>,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), String> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, NULL, $2, $3, $4)",
    )
    .bind(center_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await
    .map_err(|error| format!("seed audit failed: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn bootstrap_only_creates_the_first_platform_admin() {
        assert_eq!(
            bootstrap_decision(BootstrapConfig::NotConfigured, 0),
            BootstrapDecision::NotConfigured
        );
        assert_eq!(
            bootstrap_decision(BootstrapConfig::Configured, 0),
            BootstrapDecision::Create
        );
        assert_eq!(
            bootstrap_decision(BootstrapConfig::Configured, 1),
            BootstrapDecision::AlreadyBootstrapped
        );
        assert_eq!(
            bootstrap_decision(BootstrapConfig::Configured, 3),
            BootstrapDecision::AlreadyBootstrapped
        );
    }

    #[test]
    fn demo_seed_covers_every_in_center_role_once() {
        let roles: HashSet<&str> = DEMO_ACCOUNTS.iter().map(|a| a.role_code).collect();
        assert_eq!(
            roles,
            HashSet::from([
                "SUPER_ADMIN",
                "ACADEMIC_MANAGER",
                "CLASS_COORDINATOR",
                "TEACHER",
                "TA",
                "EXAMINER",
                "STUDENT",
                "PARENT",
            ])
        );
        let emails: HashSet<&str> = DEMO_ACCOUNTS.iter().map(|a| a.email).collect();
        assert_eq!(
            emails.len(),
            DEMO_ACCOUNTS.len(),
            "demo emails must be unique"
        );
        assert!(
            DEMO_ACCOUNTS
                .iter()
                .all(|a| a.email.ends_with("@anh-duong.example.com")),
            "demo accounts stay on the reserved fictional domain"
        );
    }

    #[test]
    fn demo_seed_has_two_campuses_with_unique_room_codes() {
        assert_eq!(DEMO_CAMPUSES.len(), 2, "sales demo shape is two campuses");
        let campus_codes: HashSet<&str> = DEMO_CAMPUSES.iter().map(|c| c.code).collect();
        assert_eq!(campus_codes.len(), DEMO_CAMPUSES.len());
        for campus in DEMO_CAMPUSES {
            assert!(!campus.rooms.is_empty(), "each demo campus has rooms");
            let room_codes: HashSet<&str> = campus.rooms.iter().map(|r| r.code).collect();
            assert_eq!(room_codes.len(), campus.rooms.len());
            assert!(campus
                .rooms
                .iter()
                .all(|r| (1..=1000).contains(&r.capacity)));
        }
    }
    #[test]
    fn demo_seed_catalog_has_unique_codes_and_valid_numbers() {
        let subject_codes: HashSet<&str> = DEMO_SUBJECTS.iter().map(|s| s.code).collect();
        assert_eq!(subject_codes.len(), DEMO_SUBJECTS.len());
        let courses: Vec<&DemoCourse> = DEMO_SUBJECTS
            .iter()
            .flat_map(|s| s.courses.iter())
            .collect();
        assert_eq!(courses.len(), 4, "sales demo shape is four courses");
        let course_codes: HashSet<&str> = courses.iter().map(|c| c.code).collect();
        assert_eq!(course_codes.len(), courses.len());
        assert!(courses.iter().all(|c| c.tuition_fee_vnd > 0
            && (1..=500).contains(&c.total_sessions)
            && (15..=480).contains(&c.session_duration_minutes)));
    }
}
