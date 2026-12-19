//! Paper exam export and encrypted offline exam packages
//! (phase 9, feature 100, issue #172).
//!
//! Staff draw one paper from a quiz mix and fan it out into
//! several paper exam codes (ma de): every variant holds the
//! same questions, deterministically shuffled (question and
//! option order) from a server seed, so a printed code can be
//! reproduced and graded against its own snapshot. The
//! student paper and the answer key are separate documents:
//! the paper payload is built by scrubbing the key fields
//! exactly like an online attempt, and the key is only
//! served by its own staff endpoint.
//!
//! For a computer room without network the student papers
//! are sealed into an AES-256-GCM package (the `aes-gcm`
//! crate already used for TOTP secrets) under a fresh
//! per-package key. The key is returned to staff once at
//! creation so it can be provisioned to the room devices
//! through a separate channel; only its SHA-256 fingerprint
//! is stored, so the database alone cannot open a package.
//! The manifest carries the SHA-256 hash of the sealed
//! payload and an expiry. The sealed payload contains the
//! student papers only — no correct answers — so even a
//! decrypted package cannot leak the key; grading stays
//! server-side against the stored variant snapshot.
//!
//! Offline submissions sync back with a client-computed
//! SHA-256 hash over the canonical submission (package,
//! variant, student, client id, answers, finish time). The
//! server recomputes the hash and rejects a mismatch, so a
//! paper edited after finishing is refused; re-sending the
//! identical submission answers the stored result
//! idempotently, and a different submission for the same
//! student and package conflicts instead of overwriting the
//! first. The finish time must fall inside the package
//! validity window; syncing itself may happen after expiry
//! because the room only regains network later (assumption
//! recorded in the API specification).
//!
//! Scope mirrors quiz generation: `ACADEMIC_MANAGER` and
//! `EXAMINER` act center-wide, `TEACHER` only for quizzes of
//! their own classes, outside scope answers not-found.
//! `STUDENT` may only sync their own submission; staff sync
//! on behalf of a named student from the proctor device.

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::Row;
use utoipa::{IntoParams, ToSchema};

use crate::app::AppState;
use crate::http::{normalize_pagination, page_meta, ApiError, Envelope, ErrorEnvelope};
use crate::modules::exams::handler::{
    generate_paper, grade_answer, insufficient_error, load_candidates, paper_question,
    production_rng, require_exams, round_two_decimals, AttemptAnswer, KeyReveal, PaperQuestion,
    PaperRng, SnapshotQuestion,
};
use crate::modules::teacher::handler::{audit_tx, has_role};

/// Roles that create packages, print papers/keys, download
/// the sealed package, revoke and read synced submissions
/// (`offline-exams:manage`).
const MANAGE_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER"];
/// Roles that sync offline submissions
/// (`offline-exams:sync`); students only their own.
const SYNC_ROLES: [&str; 4] = ["ACADEMIC_MANAGER", "TEACHER", "EXAMINER", "STUDENT"];

const MAX_VARIANTS: i64 = 20;
const MAX_VALIDITY_HOURS: i64 = 24 * 30;
const NONCE_BYTES: usize = 12;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One offline/paper exam package with its manifest. The
/// sealed payload and the answer key are never part of this
/// shape; they have their own staff endpoints.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OfflineExamPackage {
    pub id: String,
    pub quiz_id: String,
    pub quiz_title: String,
    pub class_id: String,
    pub class_code: String,
    pub class_name: String,
    pub subject_id: String,
    pub subject_name: String,
    /// Human package code printed on the paper header.
    pub code: String,
    pub title: String,
    pub variant_count: i64,
    /// Paper exam codes (ma de) of this package.
    pub variant_codes: Vec<String>,
    pub total_questions: i64,
    pub max_score: f64,
    pub duration_minutes: i64,
    /// `sealed` (usable) or `revoked` (refused everywhere).
    pub status: String,
    /// SHA-256 hex of the sealed payload bytes.
    pub manifest_hash: String,
    /// SHA-256 hex fingerprint of the per-package key.
    pub key_fingerprint: String,
    pub expires_at: String,
    pub submission_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Create one package from a quiz: draws the paper from the
/// quiz mix and fans it into `variantCount` shuffled codes.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackageRequest {
    /// Package code, unique per center; generated when omitted.
    pub code: Option<String>,
    /// Printed title; defaults to the quiz title.
    pub title: Option<String>,
    /// Paper exam codes to generate, 1-20 (default 4).
    pub variant_count: Option<i64>,
    /// Package validity in hours, 1-720 (default 72).
    pub validity_hours: Option<i64>,
}

/// Creation result: the package plus the per-package key,
/// shown exactly once for provisioning the room devices.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackageCreated {
    pub package: OfflineExamPackage,
    /// Hex AES-256 key. Never stored server-side; losing it
    /// means creating a new package.
    pub package_key_hex: String,
}

/// The sealed package a room preloads before going offline.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackageDownload {
    pub package_id: String,
    pub code: String,
    pub title: String,
    pub variant_codes: Vec<String>,
    pub total_questions: i64,
    pub duration_minutes: i64,
    pub expires_at: String,
    /// Always `AES-256-GCM`.
    pub algorithm: String,
    /// Hex of nonce || ciphertext over the student papers.
    pub sealed_payload_hex: String,
    /// SHA-256 hex of the sealed payload bytes; the client
    /// verifies it before decrypting.
    pub manifest_hash: String,
    pub key_fingerprint: String,
}

/// One printable student paper (one ma de), answer key
/// scrubbed.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct PaperExamExport {
    pub package_id: String,
    pub package_code: String,
    pub title: String,
    pub variant_code: String,
    pub class_code: String,
    pub class_name: String,
    pub subject_name: String,
    pub duration_minutes: i64,
    pub total_questions: i64,
    pub max_score: f64,
    pub questions: Vec<PaperQuestion>,
}

/// One answer-key line of a variant, in printed order.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnswerKeyEntry {
    pub position: i64,
    pub question_id: String,
    pub question_type: String,
    /// Display labels of the correct options in this
    /// variant's shuffled order (for example `A`, `C`).
    pub correct_labels: Vec<String>,
    pub correct_option_ids: Vec<String>,
    pub accepted_answers: Vec<String>,
    pub explanation: Option<String>,
    pub points: f64,
}

/// The answer key of one variant, served separately from
/// the student paper so the two never travel together.
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct AnswerKeyExport {
    pub package_id: String,
    pub package_code: String,
    pub title: String,
    pub variant_code: String,
    pub total_questions: i64,
    pub max_score: f64,
    pub entries: Vec<AnswerKeyEntry>,
}

/// One synced offline submission with its graded result.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct OfflineExamSubmission {
    pub id: String,
    pub package_id: String,
    pub variant_code: String,
    pub student_id: String,
    pub student_name: String,
    pub client_submission_id: String,
    pub submission_hash: String,
    pub score: f64,
    pub max_score: f64,
    pub correct_count: i64,
    pub total_questions: i64,
    pub submitted_at: String,
    pub synced_at: String,
}

/// Sync one finished offline paper back. `submissionHash`
/// is the SHA-256 hex of the canonical string documented
/// in the API specification; the server recomputes it.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct OfflineSubmissionRequest {
    pub variant_code: String,
    /// Required when staff sync for a student; a student
    /// caller always syncs themself.
    pub student_id: Option<String>,
    pub client_submission_id: String,
    #[serde(default)]
    pub answers: Vec<AttemptAnswer>,
    /// RFC 3339 finish time on the offline device.
    pub submitted_at: String,
    pub submission_hash: String,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct OfflinePackagesQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
    pub quiz_id: Option<String>,
    /// `sealed` or `revoked`.
    pub status: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct VariantQuery {
    /// Paper exam code; defaults to the first variant.
    pub variant_code: Option<String>,
}

#[derive(Deserialize, ToSchema, IntoParams)]
#[into_params(parameter_in = Query, rename_all = "camelCase")]
#[serde(rename_all = "camelCase")]
pub struct OfflineSubmissionsQuery {
    pub page: Option<i64>,
    pub per_page: Option<i64>,
}

// ---------------------------------------------------------------------
// Pure logic: variants, sealing, hashes, grading
// ---------------------------------------------------------------------

/// One stored variant snapshot, answer key included. Server
/// side only; student payloads scrub the key fields.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct StoredVariant {
    code: String,
    questions: Vec<SnapshotQuestion>,
}

fn variant_code(index: usize) -> String {
    format!("{:03}", index + 1)
}

/// Fans one drawn paper into `count` variants: same
/// questions, question and option order deterministically
/// shuffled per variant from `seed`, so re-running with the
/// same seed reproduces every ma de exactly.
fn build_variants(base: &[SnapshotQuestion], count: usize, seed: u64) -> Vec<StoredVariant> {
    (0..count)
        .map(|index| {
            let mut rng = PaperRng(
                seed ^ u64::try_from(index)
                    .unwrap_or(0)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15),
            );
            let mut questions = base.to_vec();
            rng.shuffle(&mut questions);
            for question in &mut questions {
                rng.shuffle(&mut question.options);
            }
            StoredVariant {
                code: variant_code(index),
                questions,
            }
        })
        .collect()
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        encoded.push(char::from(HEX[usize::from(byte >> 4)]));
        encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    encoded
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// The student-paper payload that gets sealed: every
/// variant scrubbed of its answer key.
fn student_payload(
    package_code: &str,
    title: &str,
    variants: &[StoredVariant],
) -> serde_json::Value {
    serde_json::json!({
        "packageCode": package_code,
        "title": title,
        "variants": variants.iter().map(|variant| serde_json::json!({
            "code": variant.code,
            "questions": variant.questions.iter()
                .map(|question| paper_question(question, KeyReveal::Scrubbed, None, None))
                .collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

/// Seals `plaintext` under `key` (AES-256-GCM, package id as
/// additional authenticated data). Returns the stored bytes
/// `nonce || ciphertext`.
fn seal_package(key: &[u8; 32], package_id: &str, plaintext: &[u8]) -> Result<Vec<u8>, ApiError> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ApiError::internal())?;
    let nonce: [u8; NONCE_BYTES] = rand::random();
    let ciphertext = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plaintext,
                aad: package_id.as_bytes(),
            },
        )
        .map_err(|_| ApiError::internal())?;
    let mut sealed = nonce.to_vec();
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

/// Opens a sealed package; used by tests to prove the
/// round-trip and that tampering fails authentication. The
/// room client performs the same operation offline.
#[cfg(test)]
fn open_package(key: &[u8; 32], package_id: &str, sealed: &[u8]) -> Result<Vec<u8>, String> {
    if sealed.len() <= NONCE_BYTES {
        return Err("sealed payload is malformed".to_string());
    }
    let (nonce, ciphertext) = sealed.split_at(NONCE_BYTES);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|error| error.to_string())?;
    cipher
        .decrypt(
            &Nonce::try_from(nonce).expect("sealed nonce is exactly 12 bytes"),
            Payload {
                msg: ciphertext,
                aad: package_id.as_bytes(),
            },
        )
        .map_err(|_| "cannot open sealed package".to_string())
}

/// Canonical string a submission hash covers. Answers are
/// sorted by question id with sorted option ids, so the
/// hash does not depend on JSON field order.
fn canonical_submission(
    package_id: &str,
    variant_code: &str,
    student_id: &str,
    client_submission_id: &str,
    submitted_at: &str,
    answers: &[AttemptAnswer],
) -> String {
    let mut lines: Vec<String> = answers
        .iter()
        .map(|answer| {
            let mut selected: Vec<&str> = answer
                .selected_option_ids
                .iter()
                .map(|id| id.trim())
                .filter(|id| !id.is_empty())
                .collect();
            selected.sort_unstable();
            selected.dedup();
            format!(
                "{}={}|{}",
                answer.question_id.trim(),
                selected.join(","),
                answer.answer_text.as_deref().unwrap_or("").trim()
            )
        })
        .collect();
    lines.sort();
    format!(
        "offline-exam-submission/v1\n{package_id}\n{variant_code}\n{student_id}\n{client_submission_id}\n{submitted_at}\n{}",
        lines.join("\n")
    )
}

fn submission_hash(
    package_id: &str,
    variant_code: &str,
    student_id: &str,
    client_submission_id: &str,
    submitted_at: &str,
    answers: &[AttemptAnswer],
) -> String {
    sha256_hex(
        canonical_submission(
            package_id,
            variant_code,
            student_id,
            client_submission_id,
            submitted_at,
            answers,
        )
        .as_bytes(),
    )
}

/// Grades synced answers against one variant snapshot:
/// exact set match for choice questions, normalized text
/// for short answers, no partial credit — the same rules
/// as an online attempt.
fn grade_variant(variant: &StoredVariant, answers: &[AttemptAnswer]) -> (f64, f64, i64) {
    let mut score = 0.0;
    let mut max_score = 0.0;
    let mut correct_count = 0_i64;
    for question in &variant.questions {
        max_score += question.points;
        let answer = answers
            .iter()
            .find(|candidate| candidate.question_id == question.question_id);
        if grade_answer(question, answer) {
            score += question.points;
            correct_count += 1;
        }
    }
    (
        round_two_decimals(score),
        round_two_decimals(max_score),
        correct_count,
    )
}

fn package_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OFFLINE_PACKAGE_NOT_FOUND",
        "Offline exam package not found.",
    )
}

fn variant_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "OFFLINE_VARIANT_NOT_FOUND",
        "Paper exam code not found in this package.",
    )
}

// ---------------------------------------------------------------------
// Scope helpers
// ---------------------------------------------------------------------

/// Quiz fields package creation scopes on.
struct QuizForPackage {
    class_id: String,
    class_teacher_id: Option<String>,
    subject_id: String,
    title: String,
    duration_minutes: i64,
    easy_count: i64,
    medium_count: i64,
    hard_count: i64,
}

async fn load_quiz_for_package(
    state: &AppState,
    center_id: &str,
    quiz_id: &str,
) -> Result<QuizForPackage, ApiError> {
    if uuid::Uuid::parse_str(quiz_id).is_err() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "QUIZ_NOT_FOUND",
            "Quiz not found.",
        ));
    }
    let row = sqlx::query(
        "SELECT z.class_id::text AS class_id, \
             c.teacher_id::text AS class_teacher_id, \
             z.subject_id::text AS subject_id, z.title, \
             z.duration_minutes, z.easy_count, z.medium_count, \
             z.hard_count \
         FROM quizzes z JOIN classes c ON c.id = z.class_id \
         WHERE z.id = $1::uuid AND z.center_id = $2::uuid \
           AND z.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(quiz_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "QUIZ_NOT_FOUND",
            "Quiz not found.",
        ));
    };
    Ok(QuizForPackage {
        class_id: row.try_get("class_id")?,
        class_teacher_id: row.try_get("class_teacher_id")?,
        subject_id: row.try_get("subject_id")?,
        title: row.try_get("title")?,
        duration_minutes: row.try_get("duration_minutes")?,
        easy_count: row.try_get("easy_count")?,
        medium_count: row.try_get("medium_count")?,
        hard_count: row.try_get("hard_count")?,
    })
}

/// Staff scope for one quiz/package: academic manager and
/// examiner center-wide, teacher only their own classes —
/// the same narrowing as quiz generation.
fn ensure_staff_scope(
    class_teacher_id: Option<&str>,
    caller_id: &str,
    roles: &[String],
) -> Result<(), ApiError> {
    let allowed = has_role(roles, &["ACADEMIC_MANAGER", "EXAMINER"])
        || (has_role(roles, &["TEACHER"]) && class_teacher_id == Some(caller_id));
    if allowed {
        Ok(())
    } else {
        Err(package_not_found())
    }
}

const PACKAGE_COLUMNS: &str = "p.id::text AS id, p.quiz_id::text AS quiz_id, \
     z.title AS quiz_title, p.class_id::text AS class_id, \
     c.code AS class_code, c.name AS class_name, \
     c.teacher_id::text AS class_teacher_id, \
     p.subject_id::text AS subject_id, s.name AS subject_name, \
     p.code, p.title, p.variant_count, p.total_questions, \
     p.max_score::float8 AS max_score, p.duration_minutes, \
     p.status, p.manifest_hash, p.key_fingerprint, \
     p.expires_at::text AS expires_at, \
     (p.expires_at <= now()) AS expired, \
     (SELECT count(*) FROM offline_exam_submissions sub \
       WHERE sub.package_id = p.id AND sub.deleted_at IS NULL) \
       AS submission_count, \
     p.created_at::text AS created_at, \
     p.updated_at::text AS updated_at";

fn package_from_row(row: &sqlx::postgres::PgRow) -> Result<OfflineExamPackage, ApiError> {
    let variant_count: i64 = row.try_get("variant_count")?;
    Ok(OfflineExamPackage {
        id: row.try_get("id")?,
        quiz_id: row.try_get("quiz_id")?,
        quiz_title: row.try_get("quiz_title")?,
        class_id: row.try_get("class_id")?,
        class_code: row.try_get("class_code")?,
        class_name: row.try_get("class_name")?,
        subject_id: row.try_get("subject_id")?,
        subject_name: row.try_get("subject_name")?,
        code: row.try_get("code")?,
        title: row.try_get("title")?,
        variant_count,
        variant_codes: (0..usize::try_from(variant_count).unwrap_or(0))
            .map(variant_code)
            .collect(),
        total_questions: row.try_get("total_questions")?,
        max_score: row.try_get("max_score")?,
        duration_minutes: row.try_get("duration_minutes")?,
        status: row.try_get("status")?,
        manifest_hash: row.try_get("manifest_hash")?,
        key_fingerprint: row.try_get("key_fingerprint")?,
        expires_at: row.try_get("expires_at")?,
        submission_count: row.try_get("submission_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

/// A loaded package plus the server-only fields handlers
/// need (variants, sealed payload, expiry, teacher scope).
struct LoadedPackage {
    package: OfflineExamPackage,
    class_teacher_id: Option<String>,
    expired: bool,
    variants: Vec<StoredVariant>,
    sealed_payload_hex: String,
}

async fn load_package(
    state: &AppState,
    center_id: &str,
    package_id: &str,
) -> Result<LoadedPackage, ApiError> {
    if uuid::Uuid::parse_str(package_id).is_err() {
        return Err(package_not_found());
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLUMNS}, p.variants::text AS variants, \
             p.sealed_payload \
         FROM offline_exam_packages p \
         JOIN quizzes z ON z.id = p.quiz_id \
         JOIN classes c ON c.id = p.class_id \
         JOIN subjects s ON s.id = p.subject_id \
         WHERE p.id = $1::uuid AND p.center_id = $2::uuid \
           AND p.deleted_at IS NULL"
    )))
    .bind(package_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(package_not_found());
    };
    Ok(LoadedPackage {
        package: package_from_row(&row)?,
        class_teacher_id: row.try_get("class_teacher_id")?,
        expired: row.try_get("expired")?,
        variants: serde_json::from_str(&row.try_get::<String, _>("variants")?)
            .map_err(|_| ApiError::internal())?,
        sealed_payload_hex: row.try_get("sealed_payload")?,
    })
}

fn find_variant<'a>(
    loaded: &'a LoadedPackage,
    code: Option<&str>,
) -> Result<&'a StoredVariant, ApiError> {
    let wanted = code.map(str::trim).filter(|value| !value.is_empty());
    match wanted {
        None => loaded.variants.first().ok_or_else(variant_not_found),
        Some(code) => loaded
            .variants
            .iter()
            .find(|variant| variant.code == code)
            .ok_or_else(variant_not_found),
    }
}

fn ensure_usable(loaded: &LoadedPackage) -> Result<(), ApiError> {
    if loaded.package.status == "revoked" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "OFFLINE_PACKAGE_REVOKED",
            "This offline exam package has been revoked.",
        ));
    }
    Ok(())
}

const SUBMISSION_COLUMNS: &str = "sub.id::text AS id, \
     sub.package_id::text AS package_id, sub.variant_code, \
     sub.student_id::text AS student_id, u.full_name AS student_name, \
     sub.client_submission_id, sub.submission_hash, \
     sub.score::float8 AS score, sub.max_score::float8 AS max_score, \
     sub.correct_count, sub.submitted_at::text AS submitted_at, \
     sub.synced_at::text AS synced_at";

fn submission_from_row(
    row: &sqlx::postgres::PgRow,
    total_questions: i64,
) -> Result<OfflineExamSubmission, ApiError> {
    Ok(OfflineExamSubmission {
        id: row.try_get("id")?,
        package_id: row.try_get("package_id")?,
        variant_code: row.try_get("variant_code")?,
        student_id: row.try_get("student_id")?,
        student_name: row.try_get("student_name")?,
        client_submission_id: row.try_get("client_submission_id")?,
        submission_hash: row.try_get("submission_hash")?,
        score: row.try_get("score")?,
        max_score: row.try_get("max_score")?,
        correct_count: row.try_get("correct_count")?,
        total_questions,
        submitted_at: row.try_get("submitted_at")?,
        synced_at: row.try_get("synced_at")?,
    })
}

async fn load_submission(
    state: &AppState,
    center_id: &str,
    submission_id: &str,
    total_questions: i64,
) -> Result<OfflineExamSubmission, ApiError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUBMISSION_COLUMNS} \
         FROM offline_exam_submissions sub \
         JOIN users u ON u.id = sub.student_id \
         WHERE sub.id = $1::uuid AND sub.center_id = $2::uuid \
           AND sub.deleted_at IS NULL"
    )))
    .bind(submission_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    match row {
        Some(row) => submission_from_row(&row, total_questions),
        None => Err(ApiError::internal()),
    }
}

// ---------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------

#[utoipa::path(
    post,
    path = "/api/v1/quizzes/{quizId}/offline-packages",
    tag = "exams",
    description = "Create a paper/offline exam package from a quiz: draws one paper from the quiz mix (a short bank answers QUIZ_QUESTION_BANK_INSUFFICIENT), fans it into variantCount deterministically shuffled paper exam codes (ma de, default 4, max 20) and seals the student papers (no correct answers) into an AES-256-GCM package valid validityHours (default 72, max 720). The per-package key is returned exactly once for provisioning the room devices; only its SHA-256 fingerprint is stored. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("quizId" = String, Path, description = "Quiz id")),
    request_body = OfflinePackageRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Package and one-time key", body = Envelope<OfflinePackageCreated>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_offline_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(quiz_id): Path<String>,
    Json(request): Json<OfflinePackageRequest>,
) -> Result<(StatusCode, Json<Envelope<OfflinePackageCreated>>), ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let quiz = load_quiz_for_package(&state, &center_id, &quiz_id).await?;
    ensure_staff_scope(quiz.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    let variant_count = request.variant_count.unwrap_or(4);
    if !(1..=MAX_VARIANTS).contains(&variant_count) {
        return Err(ApiError::validation("variantCount must be 1-20."));
    }
    let validity_hours = request.validity_hours.unwrap_or(72);
    if !(1..=MAX_VALIDITY_HOURS).contains(&validity_hours) {
        return Err(ApiError::validation("validityHours must be 1-720."));
    }
    let title = match request.title.as_deref().map(str::trim) {
        None | Some("") => quiz.title.clone(),
        Some(value) if value.chars().count() <= 200 => value.to_string(),
        Some(_) => {
            return Err(ApiError::validation(
                "title must be at most 200 characters.",
            ))
        }
    };
    let code = if let Some(raw) = request.code.as_deref() {
        crate::modules::discounts::handler::normalize_code(raw).ok_or_else(|| {
            ApiError::validation(
                "code must be 3-50 characters of A-Z, 0-9, '-' or '_', starting alphanumeric.",
            )
        })?
    } else {
        let mut bytes = [0_u8; 4];
        rand::fill(&mut bytes);
        format!("OFF-{}", hex_encode(&bytes).to_ascii_uppercase())
    };
    let candidates = load_candidates(&state, &center_id, &quiz.subject_id).await?;
    let mut rng = production_rng();
    let base = generate_paper(
        &candidates,
        quiz.easy_count,
        quiz.medium_count,
        quiz.hard_count,
        &mut rng,
    )
    .map_err(|shortages| insufficient_error(&shortages))?;
    let seed = rng.next_u64();
    let variants = build_variants(&base, usize::try_from(variant_count).unwrap_or(1), seed);
    let total_questions = i64::try_from(base.len()).unwrap_or(0);
    let max_score = round_two_decimals(base.iter().map(|question| question.points).sum());
    let package_id = uuid::Uuid::new_v4().to_string();
    let key: [u8; 32] = rand::random();
    let payload = student_payload(&code, &title, &variants);
    let plaintext = serde_json::to_vec(&payload).map_err(|_| ApiError::internal())?;
    let sealed = seal_package(&key, &package_id, &plaintext)?;
    let manifest_hash = sha256_hex(&sealed);
    let key_fingerprint = sha256_hex(&key);
    let variants_json = serde_json::to_string(&variants).map_err(|_| ApiError::internal())?;

    let mut tx = state.pool.begin().await?;
    let inserted = sqlx::query_scalar::<_, String>(
        "INSERT INTO offline_exam_packages (id, center_id, quiz_id, \
             class_id, subject_id, code, title, variant_count, \
             total_questions, max_score, duration_minutes, variants, \
             sealed_payload, manifest_hash, key_fingerprint, \
             expires_at, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
             $6, $7, $8, $9, $10::numeric, $11, $12::jsonb, $13, $14, \
             $15, now() + ($16::bigint * interval '1 hour'), \
             $17::uuid, $17::uuid) \
         ON CONFLICT (center_id, code) WHERE deleted_at IS NULL \
         DO NOTHING \
         RETURNING id::text",
    )
    .bind(&package_id)
    .bind(&center_id)
    .bind(&quiz_id)
    .bind(&quiz.class_id)
    .bind(&quiz.subject_id)
    .bind(&code)
    .bind(&title)
    .bind(variant_count)
    .bind(total_questions)
    .bind(max_score)
    .bind(quiz.duration_minutes)
    .bind(&variants_json)
    .bind(hex_encode(&sealed))
    .bind(&manifest_hash)
    .bind(&key_fingerprint)
    .bind(validity_hours)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if inserted.is_none() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "OFFLINE_PACKAGE_CODE_TAKEN",
            "An offline exam package with this code already exists in the center.",
        ));
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "offline_package.create",
        "offline_exam_package",
        &package_id,
    )
    .await?;
    tx.commit().await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    Ok((
        StatusCode::CREATED,
        Envelope::ok(OfflinePackageCreated {
            package: loaded.package,
            package_key_hex: hex_encode(&key),
        }),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/offline-packages",
    tag = "exams",
    description = "List paper/offline exam packages of the caller's center, newest first, paginated page/perPage (default 20, max 100), filtered by quizId and status (sealed/revoked). TEACHER sees only packages of their own classes. Requires permission offline-exams:manage (ACADEMIC_MANAGER/TEACHER/EXAMINER).",
    params(OfflinePackagesQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of offline exam packages", body = Envelope<Vec<OfflineExamPackage>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_offline_packages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<OfflinePackagesQuery>,
) -> Result<Json<Envelope<Vec<OfflineExamPackage>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    if let Some(status) = query.status.as_deref() {
        if !["sealed", "revoked"].contains(&status) {
            return Err(ApiError::validation("status must be sealed or revoked."));
        }
    }
    let quiz_id = match query.quiz_id.as_deref() {
        Some(raw) if uuid::Uuid::parse_str(raw).is_ok() => Some(raw.to_string()),
        Some(_) => {
            let (_, per_page) = normalize_pagination(query.page, query.per_page);
            return Ok(Envelope::paged(Vec::new(), page_meta(1, per_page, 0)));
        }
        None => None,
    };
    let teacher_only = !has_role(&roles, &["ACADEMIC_MANAGER", "EXAMINER"]);
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {PACKAGE_COLUMNS}, count(*) OVER () AS total_count \
         FROM offline_exam_packages p \
         JOIN quizzes z ON z.id = p.quiz_id \
         JOIN classes c ON c.id = p.class_id \
         JOIN subjects s ON s.id = p.subject_id \
         WHERE p.center_id = $1::uuid AND p.deleted_at IS NULL \
           AND ($2::uuid IS NULL OR p.quiz_id = $2::uuid) \
           AND ($3::text IS NULL OR p.status = $3) \
           AND (NOT $4 OR c.teacher_id = $5::uuid) \
         ORDER BY p.created_at DESC, p.id \
         LIMIT $6 OFFSET $7"
    )))
    .bind(&center_id)
    .bind(quiz_id.as_deref())
    .bind(query.status.as_deref())
    .bind(teacher_only)
    .bind(caller.user_id())
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let total = rows
        .first()
        .map(|row| row.try_get::<i64, _>("total_count"))
        .transpose()?
        .unwrap_or(0);
    let packages = rows
        .iter()
        .map(package_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(packages, page_meta(page, per_page, total)))
}

#[utoipa::path(
    get,
    path = "/api/v1/offline-packages/{id}",
    tag = "exams",
    description = "Read one paper/offline exam package manifest (variant codes, SHA-256 manifest hash, key fingerprint, expiry, submission count). The sealed payload and answer key are not included. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Offline exam package", body = Envelope<OfflineExamPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_offline_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<OfflineExamPackage>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    Ok(Envelope::ok(loaded.package))
}

#[utoipa::path(
    get,
    path = "/api/v1/offline-packages/{id}/paper",
    tag = "exams",
    description = "Export the printable student paper of one variant (?variantCode=001, default first). Correct answers, accepted answers and explanations are scrubbed; the answer key is a separate endpoint. A revoked package answers OFFLINE_PACKAGE_REVOKED. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id"), VariantQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Printable student paper", body = Envelope<PaperExamExport>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_offline_paper(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
    Query(query): Query<VariantQuery>,
) -> Result<Json<Envelope<PaperExamExport>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    ensure_usable(&loaded)?;
    let variant = find_variant(&loaded, query.variant_code.as_deref())?;
    Ok(Envelope::ok(PaperExamExport {
        package_id: loaded.package.id.clone(),
        package_code: loaded.package.code.clone(),
        title: loaded.package.title.clone(),
        variant_code: variant.code.clone(),
        class_code: loaded.package.class_code.clone(),
        class_name: loaded.package.class_name.clone(),
        subject_name: loaded.package.subject_name.clone(),
        duration_minutes: loaded.package.duration_minutes,
        total_questions: loaded.package.total_questions,
        max_score: loaded.package.max_score,
        questions: variant
            .questions
            .iter()
            .map(|question| paper_question(question, KeyReveal::Scrubbed, None, None))
            .collect(),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/offline-packages/{id}/answer-key",
    tag = "exams",
    description = "Export the answer key of one variant (?variantCode=001, default first) as a document separate from the student paper: correct option labels in the variant's shuffled order, accepted short answers and explanations. Every export is audit-logged. A revoked package answers OFFLINE_PACKAGE_REVOKED. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id"), VariantQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Answer key", body = Envelope<AnswerKeyExport>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_offline_answer_key(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
    Query(query): Query<VariantQuery>,
) -> Result<Json<Envelope<AnswerKeyExport>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    ensure_usable(&loaded)?;
    let variant = find_variant(&loaded, query.variant_code.as_deref())?;
    let entries = variant
        .questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let correct_labels = question
                .options
                .iter()
                .enumerate()
                .filter(|(_, option)| question.correct_option_ids.contains(&option.id))
                .map(|(position, _)| {
                    char::from(b'A' + u8::try_from(position).unwrap_or(25).min(25)).to_string()
                })
                .collect();
            AnswerKeyEntry {
                position: i64::try_from(index + 1).unwrap_or(0),
                question_id: question.question_id.clone(),
                question_type: question.question_type.clone(),
                correct_labels,
                correct_option_ids: question.correct_option_ids.clone(),
                accepted_answers: question.accepted_answers.clone(),
                explanation: question.explanation.clone(),
                points: question.points,
            }
        })
        .collect();
    let mut tx = state.pool.begin().await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "offline_package.answer_key_export",
        "offline_exam_package",
        &package_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(AnswerKeyExport {
        package_id: loaded.package.id.clone(),
        package_code: loaded.package.code.clone(),
        title: loaded.package.title.clone(),
        variant_code: variant.code.clone(),
        total_questions: loaded.package.total_questions,
        max_score: loaded.package.max_score,
        entries,
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/offline-packages/{id}/download",
    tag = "exams",
    description = "Download the sealed offline package (hex nonce || AES-256-GCM ciphertext over the student papers, SHA-256 manifest hash, expiry) for preloading a computer room without network. The decryption key is not part of the download; it was handed to staff once at creation. Expired packages answer OFFLINE_PACKAGE_EXPIRED, revoked ones OFFLINE_PACKAGE_REVOKED. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Sealed package download", body = Envelope<OfflinePackageDownload>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn download_offline_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<OfflinePackageDownload>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    ensure_usable(&loaded)?;
    if loaded.expired {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "OFFLINE_PACKAGE_EXPIRED",
            "This offline exam package has expired.",
        ));
    }
    let mut tx = state.pool.begin().await?;
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "offline_package.download",
        "offline_exam_package",
        &package_id,
    )
    .await?;
    tx.commit().await?;
    Ok(Envelope::ok(OfflinePackageDownload {
        package_id: loaded.package.id.clone(),
        code: loaded.package.code.clone(),
        title: loaded.package.title.clone(),
        variant_codes: loaded.package.variant_codes.clone(),
        total_questions: loaded.package.total_questions,
        duration_minutes: loaded.package.duration_minutes,
        expires_at: loaded.package.expires_at.clone(),
        algorithm: "AES-256-GCM".to_string(),
        sealed_payload_hex: loaded.sealed_payload_hex.clone(),
        manifest_hash: loaded.package.manifest_hash.clone(),
        key_fingerprint: loaded.package.key_fingerprint.clone(),
    }))
}

#[utoipa::path(
    post,
    path = "/api/v1/offline-packages/{id}/revoke",
    tag = "exams",
    description = "Revoke a package: paper/answer-key export, download and submission sync are refused from then on; already synced submissions stay readable. Revoking twice answers the revoked package. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Revoked package", body = Envelope<OfflineExamPackage>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn revoke_offline_package(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
) -> Result<Json<Envelope<OfflineExamPackage>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    if loaded.package.status != "revoked" {
        let mut tx = state.pool.begin().await?;
        sqlx::query(
            "UPDATE offline_exam_packages \
             SET status = 'revoked', revoked_at = now(), \
                 updated_at = now(), updated_by = $3::uuid \
             WHERE id = $1::uuid AND center_id = $2::uuid \
               AND deleted_at IS NULL AND status = 'sealed'",
        )
        .bind(&package_id)
        .bind(&center_id)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "offline_package.revoke",
            "offline_exam_package",
            &package_id,
        )
        .await?;
        tx.commit().await?;
    }
    let loaded = load_package(&state, &center_id, &package_id).await?;
    Ok(Envelope::ok(loaded.package))
}

#[utoipa::path(
    post,
    path = "/api/v1/offline-packages/{id}/submissions",
    tag = "exams",
    description = "Sync one finished offline paper back. The server recomputes the SHA-256 submission hash over the canonical string (see api-specification.md) and rejects a mismatch with OFFLINE_SUBMISSION_HASH_MISMATCH, so a paper edited after finishing is refused. Re-sending the identical submission answers the stored result idempotently; a different submission for the same student answers OFFLINE_SUBMISSION_CONFLICT. The finish time must fall inside the package validity window (OFFLINE_PACKAGE_EXPIRED otherwise); syncing after expiry is allowed. Grading reads the variant snapshot. Requires permission offline-exams:sync (STUDENT own submission only; ACADEMIC_MANAGER/EXAMINER/TEACHER name the student, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id")),
    request_body = OfflineSubmissionRequest,
    security(("bearer_auth" = [])),
    responses((status = 201, description = "Synced and graded submission", body = Envelope<OfflineExamSubmission>), (status = 200, description = "Identical submission already synced (idempotent)", body = Envelope<OfflineExamSubmission>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn sync_offline_submission(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
    Json(request): Json<OfflineSubmissionRequest>,
) -> Result<(StatusCode, Json<Envelope<OfflineExamSubmission>>), ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:sync", &SYNC_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    let staff = has_role(&roles, &MANAGE_ROLES);
    if staff {
        ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    }
    ensure_usable(&loaded)?;
    let student_id = if staff {
        match request.student_id.as_deref().map(str::trim) {
            Some(value) if !value.is_empty() => value.to_string(),
            _ => {
                return Err(ApiError::validation(
                    "studentId is required when staff sync a submission.",
                ))
            }
        }
    } else {
        caller.user_id().to_string()
    };
    if uuid::Uuid::parse_str(&student_id).is_err() {
        return Err(ApiError::validation("studentId must be a student id."));
    }
    let client_id = request.client_submission_id.trim();
    if !(8..=100).contains(&client_id.chars().count()) {
        return Err(ApiError::validation(
            "clientSubmissionId must be 8-100 characters.",
        ));
    }
    let variant = find_variant(&loaded, Some(request.variant_code.trim()))?;
    let submitted_at = request.submitted_at.trim();
    if submitted_at.len() < 20 || !submitted_at.contains('T') {
        return Err(ApiError::validation(
            "submittedAt must be an RFC 3339 timestamp.",
        ));
    }
    let expected_hash = submission_hash(
        &package_id,
        &variant.code,
        &student_id,
        client_id,
        submitted_at,
        &request.answers,
    );
    if expected_hash != request.submission_hash.trim().to_ascii_lowercase() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "OFFLINE_SUBMISSION_HASH_MISMATCH",
            "The submission hash does not match the submitted answers.",
        ));
    }
    // The student must be actively enrolled in the package
    // class, and the finish time inside the validity window.
    let checks = sqlx::query(
        "SELECT EXISTS(SELECT 1 FROM enrollments e \
             WHERE e.class_id = $1::uuid AND e.student_id = $2::uuid \
               AND e.center_id = $3::uuid AND e.status = 'active' \
               AND e.deleted_at IS NULL) AS enrolled, \
           ($4::timestamptz <= p.expires_at \
             AND $4::timestamptz >= p.created_at - interval '1 day') \
             AS inside_window \
         FROM offline_exam_packages p WHERE p.id = $5::uuid",
    )
    .bind(&loaded.package.class_id)
    .bind(&student_id)
    .bind(&center_id)
    .bind(submitted_at)
    .bind(&package_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|_| ApiError::validation("submittedAt must be an RFC 3339 timestamp."))?;
    if !checks.try_get::<bool, _>("enrolled")? {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "OFFLINE_STUDENT_NOT_ENROLLED",
            "The student is not actively enrolled in this package's class.",
        ));
    }
    if !checks.try_get::<bool, _>("inside_window")? {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "OFFLINE_PACKAGE_EXPIRED",
            "The submission finish time is outside the package validity window.",
        ));
    }
    let (score, max_score, correct_count) = grade_variant(variant, &request.answers);
    let answers_json = serde_json::to_string(&request.answers).map_err(|_| ApiError::internal())?;
    let submission_id = uuid::Uuid::new_v4().to_string();
    let mut tx = state.pool.begin().await?;
    let inserted = sqlx::query_scalar::<_, String>(
        "INSERT INTO offline_exam_submissions (id, center_id, \
             package_id, variant_code, student_id, \
             client_submission_id, answers, submission_hash, \
             score, max_score, correct_count, submitted_at, \
             created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, $6, \
             $7::jsonb, $8, $9::numeric, $10::numeric, $11, \
             $12::timestamptz, $13::uuid, $13::uuid) \
         ON CONFLICT DO NOTHING \
         RETURNING id::text",
    )
    .bind(&submission_id)
    .bind(&center_id)
    .bind(&package_id)
    .bind(&variant.code)
    .bind(&student_id)
    .bind(client_id)
    .bind(&answers_json)
    .bind(&expected_hash)
    .bind(score)
    .bind(max_score)
    .bind(correct_count)
    .bind(submitted_at)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = inserted {
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "offline_submission.sync",
            "offline_exam_submission",
            &id,
        )
        .await?;
        tx.commit().await?;
        let submission =
            load_submission(&state, &center_id, &id, loaded.package.total_questions).await?;
        return Ok((StatusCode::CREATED, Envelope::ok(submission)));
    }
    tx.rollback().await?;
    // Duplicate: identical hash answers the stored result,
    // anything else conflicts and never overwrites.
    let existing = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUBMISSION_COLUMNS} \
         FROM offline_exam_submissions sub \
         JOIN users u ON u.id = sub.student_id \
         WHERE sub.package_id = $1::uuid AND sub.center_id = $2::uuid \
           AND sub.deleted_at IS NULL \
           AND (sub.client_submission_id = $3 OR sub.student_id = $4::uuid) \
         ORDER BY sub.synced_at LIMIT 1"
    )))
    .bind(&package_id)
    .bind(&center_id)
    .bind(client_id)
    .bind(&student_id)
    .fetch_optional(&state.pool)
    .await?;
    match existing {
        Some(row) if row.try_get::<String, _>("submission_hash")? == expected_hash => Ok((
            StatusCode::OK,
            Envelope::ok(submission_from_row(&row, loaded.package.total_questions)?),
        )),
        _ => Err(ApiError::new(
            StatusCode::CONFLICT,
            "OFFLINE_SUBMISSION_CONFLICT",
            "A different submission for this student and package was already synced.",
        )),
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/offline-packages/{id}/submissions",
    tag = "exams",
    description = "List synced offline submissions of one package, newest sync first, paginated page/perPage (default 20, max 100), with graded scores. Requires permission offline-exams:manage (ACADEMIC_MANAGER/EXAMINER center-wide, TEACHER own classes).",
    params(("id" = String, Path, description = "Package id"), OfflineSubmissionsQuery),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Page of synced submissions", body = Envelope<Vec<OfflineExamSubmission>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_offline_submissions(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(package_id): Path<String>,
    Query(query): Query<OfflineSubmissionsQuery>,
) -> Result<Json<Envelope<Vec<OfflineExamSubmission>>>, ApiError> {
    let (caller, center_id, roles) =
        require_exams(&state, &headers, "offline-exams:manage", &MANAGE_ROLES).await?;
    let loaded = load_package(&state, &center_id, &package_id).await?;
    ensure_staff_scope(loaded.class_teacher_id.as_deref(), caller.user_id(), &roles)?;
    let (page, per_page) = normalize_pagination(query.page, query.per_page);
    let offset = (page - 1) * per_page;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {SUBMISSION_COLUMNS}, count(*) OVER () AS total_count \
         FROM offline_exam_submissions sub \
         JOIN users u ON u.id = sub.student_id \
         WHERE sub.package_id = $1::uuid AND sub.center_id = $2::uuid \
           AND sub.deleted_at IS NULL \
         ORDER BY sub.synced_at DESC, sub.id \
         LIMIT $3 OFFSET $4"
    )))
    .bind(&package_id)
    .bind(&center_id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&state.pool)
    .await?;
    let total = rows
        .first()
        .map(|row| row.try_get::<i64, _>("total_count"))
        .transpose()?
        .unwrap_or(0);
    let submissions = rows
        .iter()
        .map(|row| submission_from_row(row, loaded.package.total_questions))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Envelope::paged(
        submissions,
        page_meta(page, per_page, total),
    ))
}

// ---------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::exams::handler::QuestionOption;

    fn snapshot(id: &str) -> SnapshotQuestion {
        SnapshotQuestion {
            question_id: id.to_string(),
            difficulty: "EASY".to_string(),
            question_type: "SINGLE_CHOICE".to_string(),
            topic: None,
            content: format!("Question {id}"),
            options: ["a", "b", "c", "d"]
                .iter()
                .map(|option| QuestionOption {
                    id: format!("{id}-{option}"),
                    label: format!("Option {option}"),
                })
                .collect(),
            correct_option_ids: vec![format!("{id}-a")],
            accepted_answers: Vec::new(),
            explanation: Some("Because a.".to_string()),
            points: 2.0,
        }
    }

    fn base_paper() -> Vec<SnapshotQuestion> {
        (0..10)
            .map(|index| snapshot(&format!("q{index}")))
            .collect()
    }

    #[test]
    fn variants_are_deterministic_and_hold_the_same_questions() {
        let base = base_paper();
        let first = build_variants(&base, 4, 42);
        let second = build_variants(&base, 4, 42);
        assert_eq!(first.len(), 4);
        for (left, right) in first.iter().zip(&second) {
            assert_eq!(left.code, right.code);
            let left_ids: Vec<&str> = left
                .questions
                .iter()
                .map(|question| question.question_id.as_str())
                .collect();
            let right_ids: Vec<&str> = right
                .questions
                .iter()
                .map(|question| question.question_id.as_str())
                .collect();
            assert_eq!(left_ids, right_ids);
            let mut sorted = left_ids.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), base.len());
        }
        assert_eq!(first[0].code, "001");
        assert_eq!(first[3].code, "004");
        // Different codes shuffle differently.
        let orders: Vec<Vec<&str>> = first
            .iter()
            .map(|variant| {
                variant
                    .questions
                    .iter()
                    .map(|question| question.question_id.as_str())
                    .collect()
            })
            .collect();
        assert!(orders.windows(2).any(|pair| pair[0] != pair[1]));
    }

    #[test]
    fn student_payload_never_carries_the_answer_key() {
        let variants = build_variants(&base_paper(), 2, 7);
        let payload = student_payload("OFF-1", "Midterm", &variants);
        let text = payload.to_string();
        assert!(!text.contains("correctOptionIds\":[\""));
        assert!(!text.contains("Because a."));
        assert!(text.contains("\"correctOptionIds\":null"));
    }

    #[test]
    fn sealed_package_round_trips_and_rejects_tampering() {
        let key: [u8; 32] = rand::random();
        let sealed = seal_package(&key, "pkg-1", b"student papers").expect("seal");
        assert_eq!(sha256_hex(&sealed).len(), 64);
        let opened = open_package(&key, "pkg-1", &sealed).expect("open");
        assert_eq!(opened, b"student papers");
        let mut tampered = sealed.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(open_package(&key, "pkg-1", &tampered).is_err());
        let wrong_key: [u8; 32] = rand::random();
        assert!(open_package(&wrong_key, "pkg-1", &sealed).is_err());
        assert!(open_package(&key, "pkg-2", &sealed).is_err());
    }

    fn answer(question_id: &str, selected: &str) -> AttemptAnswer {
        AttemptAnswer {
            question_id: question_id.to_string(),
            selected_option_ids: vec![selected.to_string()],
            answer_text: None,
        }
    }

    #[test]
    fn submission_hash_is_order_independent_and_tamper_evident() {
        let answers = vec![answer("q1", "q1-a"), answer("q0", "q0-b")];
        let reordered = vec![answer("q0", "q0-b"), answer("q1", "q1-a")];
        let hash = submission_hash(
            "pkg",
            "001",
            "stu",
            "client-1",
            "2026-12-18T10:00:00Z",
            &answers,
        );
        assert_eq!(
            hash,
            submission_hash(
                "pkg",
                "001",
                "stu",
                "client-1",
                "2026-12-18T10:00:00Z",
                &reordered
            )
        );
        let edited = vec![answer("q1", "q1-a"), answer("q0", "q0-a")];
        assert_ne!(
            hash,
            submission_hash(
                "pkg",
                "001",
                "stu",
                "client-1",
                "2026-12-18T10:00:00Z",
                &edited
            )
        );
        assert_ne!(
            hash,
            submission_hash(
                "pkg",
                "002",
                "stu",
                "client-1",
                "2026-12-18T10:00:00Z",
                &answers
            )
        );
    }

    #[test]
    fn grading_uses_the_variant_snapshot() {
        let variants = build_variants(&base_paper(), 1, 3);
        let answers: Vec<AttemptAnswer> = variants[0]
            .questions
            .iter()
            .take(6)
            .map(|question| answer(&question.question_id, &question.correct_option_ids[0]))
            .collect();
        let (score, max_score, correct) = grade_variant(&variants[0], &answers);
        assert_eq!(correct, 6);
        assert!((score - 12.0).abs() < f64::EPSILON);
        assert!((max_score - 20.0).abs() < f64::EPSILON);
    }
}
