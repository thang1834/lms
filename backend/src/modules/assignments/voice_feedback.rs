//! HTTP handlers for voice-note feedback on a graded
//! submission (phase 6, issue #10, FR-AI-GRD-02).
//!
//! A grader records 30 seconds to 2 minutes of spoken
//! feedback in the browser (`MediaRecorder`) and attaches it
//! to one submission; the student listens next to the graded
//! work once grades are published, and a linked parent may
//! listen too -- the same visibility rule as the written
//! feedback. The AI code-grading half of the requirement
//! (FR-AI-GRD-01) is deliberately not here: it needs an owner
//! decision on the provider, the cost ceiling and what student
//! code may leave the system.
//!
//! Scope mirrors grading exactly: `ACADEMIC_MANAGER` for the
//! whole center, `TEACHER`/`TA` for classes they teach or
//! assist, `EXAMINER` only for assignments they are assigned
//! to grade. `SUPER_ADMIN`/`CLASS_COORDINATOR` do not grade,
//! so they neither record nor listen. Only the author deletes
//! their own note, and only while still in grading scope.
//! Anything outside the caller's scope answers the same
//! not-found as a missing record, and a student/parent before
//! grades are published sees an empty list (the score-masking
//! rule), never a hint that a note exists.
//!
//! Bytes never travel through JSON: recording is a raw audio
//! body (`audio/webm`, `audio/mp4` or `audio/ogg`, at most
//! 8 MiB) with the client-measured duration in the
//! `X-Voice-Duration-Seconds` header, and playback returns the
//! raw audio after the same permission check. The server
//! sniffs the container magic bytes and stores the sniffed
//! type; it does not decode or transcode audio in this slice,
//! so the 30-120 second window is enforced on the declared
//! duration plus the size cap. Storage goes through the
//! `crate::storage` adapter: no object storage (MinIO/S3)
//! exists yet and choosing one is an owner decision, so the
//! shipped local-directory adapter runs only when
//! `VOICE_FEEDBACK_STORAGE_DIR` is set and recording/playback
//! otherwise answer `503 STORAGE_UNAVAILABLE`. Each note
//! carries a `retentionUntil` stamped at creation
//! (`VOICE_FEEDBACK_RETENTION_DAYS`, default 180 days -- an
//! explicit assumption pending the center's media-retention
//! decision); past it the note is neither listed nor playable,
//! and the future retention job purges bytes and metadata.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::Row;
use utoipa::ToSchema;

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::notifications::handler::Notification;
use crate::modules::notifications::triggers;
use crate::storage::{self, StorageError};

/// Roles that record in grading scope. The permission alone is
/// not enough: a custom role granted `voice-feedback:*`
/// without one of the matrix roles still reaches nothing, the
/// same precedence as the other slices.
const GRADER_ROLES: [&str; 4] = ["ACADEMIC_MANAGER", "TEACHER", "TA", "EXAMINER"];
/// FR-AI-GRD-02 recording window, seconds.
const MIN_DURATION_SECONDS: i32 = 30;
const MAX_DURATION_SECONDS: i32 = 120;
/// Hard upload cap: two minutes of Opus/AAC speech is well
/// under 2 MiB; 8 MiB leaves headroom for high-bitrate
/// recorders while bounding abuse. Mirrored by the CHECK in
/// migration 0041 and the route body limit.
const MAX_AUDIO_BYTES: usize = 8 * 1024 * 1024;
/// Header carrying the client-measured recording length.
const DURATION_HEADER: &str = "x-voice-duration-seconds";

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One voice-note feedback recording on a submission. The
/// storage key is never exposed; clients play the note through
/// `GET /api/v1/voice-feedback/{id}/audio`.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct VoiceFeedbackNote {
    pub id: String,
    pub submission_id: String,
    pub assignment_id: String,
    pub class_id: String,
    pub student_id: String,
    pub author_id: String,
    pub author_name: String,
    /// True when the caller recorded this note (the only one
    /// they may delete).
    pub mine: bool,
    /// Sniffed container type: `audio/webm`, `audio/mp4` or
    /// `audio/ogg`.
    pub content_type: String,
    pub size_bytes: i64,
    /// Client-measured recording length, 30-120 seconds.
    pub duration_seconds: i32,
    /// When the note stops being listed/playable under the
    /// retention policy stamped at creation.
    pub retention_until: String,
    pub created_at: String,
}

// ---------------------------------------------------------------------
// Pure validation and scope decisions
// ---------------------------------------------------------------------

/// Audio containers a browser `MediaRecorder` produces:
/// WebM/Opus (Chrome/Edge), MP4/AAC (Safari), Ogg/Opus
/// (Firefox). Anything else is refused, whatever the client
/// declares.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AudioFormat {
    Webm,
    Mp4,
    Ogg,
}

impl AudioFormat {
    fn content_type(self) -> &'static str {
        match self {
            Self::Webm => "audio/webm",
            Self::Mp4 => "audio/mp4",
            Self::Ogg => "audio/ogg",
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Webm => "webm",
            Self::Mp4 => "m4a",
            Self::Ogg => "ogg",
        }
    }
}

/// Sniffs the container from magic bytes: EBML header for
/// `WebM`, an `ftyp` box for MP4, the `OggS` capture pattern for
/// Ogg. This is a container check, not a decode: a crafted
/// file with a valid header and junk after it is stored and
/// simply will not play, which the size cap and the
/// permission-checked playback keep harmless. A media worker
/// with real decoding/transcoding joins with object storage.
fn sniff_audio_format(bytes: &[u8]) -> Option<AudioFormat> {
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some(AudioFormat::Webm)
    } else if bytes.len() >= 8 && &bytes[4..8] == b"ftyp" {
        Some(AudioFormat::Mp4)
    } else if bytes.starts_with(b"OggS") {
        Some(AudioFormat::Ogg)
    } else {
        None
    }
}

/// Validates one recording body and returns its sniffed
/// format. Size is checked before sniffing so an oversized
/// body answers `413 FILE_TOO_LARGE` whatever it contains.
fn validate_audio(bytes: &[u8]) -> Result<AudioFormat, ApiError> {
    if bytes.is_empty() {
        return Err(ApiError::validation("audio body must not be empty."));
    }
    if bytes.len() > MAX_AUDIO_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "FILE_TOO_LARGE",
            "Voice note exceeds the 8 MiB limit.",
        ));
    }
    sniff_audio_format(bytes).ok_or_else(|| {
        ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "FILE_TYPE_NOT_ALLOWED",
            "Voice note must be a WebM, MP4 or Ogg audio recording.",
        )
    })
}

/// Parses the declared duration header into the FR-AI-GRD-02
/// window. The server does not decode audio yet, so this
/// declared value plus the size cap is the enforcement; the
/// client recorder stops at 120 seconds on its own.
fn validate_duration(raw: Option<&str>) -> Result<i32, ApiError> {
    let invalid =
        || ApiError::validation("X-Voice-Duration-Seconds must be an integer between 30 and 120.");
    let seconds: i32 = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    if !(MIN_DURATION_SECONDS..=MAX_DURATION_SECONDS).contains(&seconds) {
        return Err(invalid());
    }
    Ok(seconds)
}

/// How the caller relates to one submission for voice
/// feedback. Grading scope records and listens immediately;
/// the student and a linked parent only listen, and only
/// after grades are published.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VoiceViewer {
    Grader,
    Student,
    Parent,
    None,
}

/// Whether the caller is in grading scope for the submission
/// (manager center-wide, teacher/TA assigned class, examiner
/// assigned assignment), resolved by the scope query.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradingScope {
    InScope,
    OutOfScope,
}

/// Whether the submission is the caller's own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OwnSubmission {
    Own,
    NotOwn,
}

/// Whether the caller is a parent linked to the student.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ParentLink {
    Linked,
    NotLinked,
}

/// The caller's relation facts for one submission, loaded by
/// the scope query; the role check happens here so a custom
/// permission grant alone never widens scope.
struct SubmissionRelation {
    grading: GradingScope,
    own: OwnSubmission,
    parent: ParentLink,
}

fn voice_viewer(roles: &[String], relation: &SubmissionRelation) -> VoiceViewer {
    let has = |allowed: &[&str]| roles.iter().any(|role| allowed.contains(&role.as_str()));
    if relation.grading == GradingScope::InScope && has(&GRADER_ROLES) {
        VoiceViewer::Grader
    } else if relation.own == OwnSubmission::Own && has(&["STUDENT"]) {
        VoiceViewer::Student
    } else if relation.parent == ParentLink::Linked && has(&["PARENT"]) {
        VoiceViewer::Parent
    } else {
        VoiceViewer::None
    }
}

/// Whether the assignment's grades are published to students.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GradeVisibility {
    Published,
    Unpublished,
}

/// A grader hears a note as soon as it is recorded; the
/// student and parent hear it exactly when they may see the
/// score and written feedback.
fn note_visible(viewer: VoiceViewer, visibility: GradeVisibility) -> bool {
    match viewer {
        VoiceViewer::Grader => true,
        VoiceViewer::Student | VoiceViewer::Parent => visibility == GradeVisibility::Published,
        VoiceViewer::None => false,
    }
}

/// SHA-256 of the stored bytes as lowercase hex, stamped on
/// the metadata for integrity checks when the bytes later move
/// to object storage.
fn checksum_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        // Writing to a String never fails.
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

fn require_center(caller: &Authorized) -> Result<String, ApiError> {
    caller.center_id().map(str::to_string).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "PERMISSION_DENIED",
            "You do not have permission to perform this action.",
        )
    })
}

fn submission_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "SUBMISSION_NOT_FOUND",
        "Submission was not found.",
    )
}

fn voice_feedback_not_found() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "VOICE_FEEDBACK_NOT_FOUND",
        "Voice-note feedback was not found.",
    )
}

fn storage_unavailable() -> ApiError {
    ApiError::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "STORAGE_UNAVAILABLE",
        "Media storage is not available. Please try again later.",
    )
}

async fn caller_roles(state: &AppState, caller: &Authorized) -> Result<Vec<String>, ApiError> {
    let roles = sqlx::query_scalar::<_, String>(
        "SELECT r.code FROM user_roles ur \
         JOIN roles r ON r.id = ur.role_id \
         WHERE ur.user_id = $1::uuid",
    )
    .bind(caller.user_id())
    .fetch_all(&state.pool)
    .await?;
    Ok(roles)
}

async fn audit_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    center_id: &str,
    actor_user_id: &str,
    action: &str,
    entity: &str,
    entity_id: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO audit_logs (center_id, actor_user_id, action, entity, entity_id) \
         VALUES ($1::uuid, $2::uuid, $3, $4, $5)",
    )
    .bind(center_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One live submission with everything the voice endpoints
/// scope on. `grading_in_scope` folds the three grading
/// relations into one fact (academic manager is decided by
/// role in [`voice_viewer`], so the query reports the class
/// assignment and examiner assignment; a manager passes
/// through the role check below).
struct SubmissionScope {
    submission_id: String,
    assignment_id: String,
    class_id: String,
    student_id: String,
    visibility: GradeVisibility,
    relation: SubmissionRelation,
}

/// Loads one live submission of the center and the caller's
/// relation facts. A missing or other-center submission
/// answers `SUBMISSION_NOT_FOUND`; callers then decide which
/// viewers their endpoint accepts, answering the same
/// not-found for viewers outside it.
async fn load_submission_scope(
    state: &AppState,
    center_id: &str,
    submission_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<SubmissionScope, ApiError> {
    if uuid::Uuid::parse_str(submission_id).is_err() {
        return Err(submission_not_found());
    }
    let row = sqlx::query(
        "SELECT s.id::text AS submission_id, \
             s.assignment_id::text AS assignment_id, \
             s.class_id::text AS class_id, \
             s.student_id::text AS student_id, \
             a.grades_published, \
             COALESCE(c.teacher_id = $3::uuid \
                 OR c.assistant_id = $3::uuid, false) \
                 AS caller_assigned, \
             EXISTS( \
                 SELECT 1 FROM assignment_examiners ae \
                 WHERE ae.assignment_id = a.id \
                   AND ae.examiner_user_id = $3::uuid \
                   AND ae.deleted_at IS NULL) \
                 AS caller_examiner_assigned, \
             EXISTS( \
                 SELECT 1 FROM parent_student_links psl \
                 WHERE psl.parent_user_id = $3::uuid \
                   AND psl.student_user_id = s.student_id \
                   AND psl.center_id = $2::uuid \
                   AND psl.deleted_at IS NULL) \
                 AS caller_parent_linked \
         FROM assignment_submissions s \
         JOIN assignments a ON a.id = s.assignment_id \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND a.deleted_at IS NULL \
           AND c.deleted_at IS NULL",
    )
    .bind(submission_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(submission_not_found());
    };
    let student_id: String = row.try_get("student_id")?;
    // Grading scope mirrors the assignments module: an
    // academic manager reaches the whole center, a teacher/TA
    // their assigned class, an examiner their assigned
    // assignment. The role half is checked again in
    // voice_viewer so the facts alone never grant access.
    let manager = roles.iter().any(|role| role == "ACADEMIC_MANAGER");
    let assigned: bool = row.try_get("caller_assigned")?;
    let examiner_assigned: bool = row.try_get("caller_examiner_assigned")?;
    let grading = if manager || assigned || examiner_assigned {
        GradingScope::InScope
    } else {
        GradingScope::OutOfScope
    };
    Ok(SubmissionScope {
        submission_id: row.try_get("submission_id")?,
        assignment_id: row.try_get("assignment_id")?,
        class_id: row.try_get("class_id")?,
        student_id: student_id.clone(),
        visibility: if row.try_get::<bool, _>("grades_published")? {
            GradeVisibility::Published
        } else {
            GradeVisibility::Unpublished
        },
        relation: SubmissionRelation {
            grading,
            own: if student_id == caller.user_id() {
                OwnSubmission::Own
            } else {
                OwnSubmission::NotOwn
            },
            parent: if row.try_get::<bool, _>("caller_parent_linked")? {
                ParentLink::Linked
            } else {
                ParentLink::NotLinked
            },
        },
    })
}

fn row_to_note(
    row: &sqlx::postgres::PgRow,
    caller_user_id: &str,
) -> Result<VoiceFeedbackNote, ApiError> {
    let author_id: String = row.try_get("author_id")?;
    Ok(VoiceFeedbackNote {
        id: row.try_get("id")?,
        submission_id: row.try_get("submission_id")?,
        assignment_id: row.try_get("assignment_id")?,
        class_id: row.try_get("class_id")?,
        student_id: row.try_get("student_id")?,
        mine: author_id == caller_user_id,
        author_id,
        author_name: row.try_get("author_name")?,
        content_type: row.try_get("content_type")?,
        size_bytes: row.try_get("size_bytes")?,
        duration_seconds: row.try_get("duration_seconds")?,
        retention_until: row.try_get("retention_until")?,
        created_at: row.try_get("created_at")?,
    })
}

/// Loads one live, unexpired note in response shape.
async fn load_note(
    state: &AppState,
    center_id: &str,
    note_id: &str,
    caller_user_id: &str,
) -> Result<VoiceFeedbackNote, ApiError> {
    let row = sqlx::query(
        "SELECT v.id::text AS id, \
             v.submission_id::text AS submission_id, \
             v.assignment_id::text AS assignment_id, \
             v.class_id::text AS class_id, \
             v.student_id::text AS student_id, \
             v.author_id::text AS author_id, \
             u.full_name AS author_name, \
             v.content_type, v.size_bytes, v.duration_seconds, \
             v.retention_until::text AS retention_until, \
             v.created_at::text AS created_at \
         FROM submission_voice_feedback v \
         JOIN users u ON u.id = v.author_id \
         WHERE v.id = $1::uuid AND v.center_id = $2::uuid \
           AND v.deleted_at IS NULL AND v.retention_until > now()",
    )
    .bind(note_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(voice_feedback_not_found());
    };
    row_to_note(&row, caller_user_id)
}

/// One live note plus its submission scope, for playback and
/// deletion. Expired notes still load here so the author can
/// delete one (purging its bytes); playback re-checks expiry
/// and answers not-found.
struct NoteScope {
    submission: SubmissionScope,
    storage_key: String,
    content_type: String,
    author_id: String,
    expired: bool,
}

async fn load_note_scope(
    state: &AppState,
    center_id: &str,
    note_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<NoteScope, ApiError> {
    if uuid::Uuid::parse_str(note_id).is_err() {
        return Err(voice_feedback_not_found());
    }
    let row = sqlx::query(
        "SELECT v.submission_id::text AS submission_id, \
             v.storage_key, v.content_type, \
             v.author_id::text AS author_id, \
             (v.retention_until <= now()) AS expired \
         FROM submission_voice_feedback v \
         WHERE v.id = $1::uuid AND v.center_id = $2::uuid \
           AND v.deleted_at IS NULL",
    )
    .bind(note_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(voice_feedback_not_found());
    };
    let submission_id: String = row.try_get("submission_id")?;
    // A note whose submission was deleted answers the same
    // not-found as a missing note.
    let submission = load_submission_scope(state, center_id, &submission_id, caller, roles)
        .await
        .map_err(|_| voice_feedback_not_found())?;
    Ok(NoteScope {
        submission,
        storage_key: row.try_get("storage_key")?,
        content_type: row.try_get("content_type")?,
        author_id: row.try_get("author_id")?,
        expired: row.try_get("expired")?,
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `POST /api/v1/submissions/{id}/voice-feedback` — record one
/// voice note on a submission in grading scope.
#[utoipa::path(
    post,
    path = "/api/v1/submissions/{id}/voice-feedback",
    tag = "assignments",
    description = "Record voice-note feedback (FR-AI-GRD-02) on one submission: raw audio body (audio/webm, audio/mp4 or audio/ogg by container sniffing, at most 8 MiB) plus the X-Voice-Duration-Seconds header (30-120). ACADEMIC_MANAGER whole center, TEACHER/TA assigned classes, EXAMINER assignments they are assigned to grade; anyone else answers 404 SUBMISSION_NOT_FOUND. The student and a linked parent hear the note only after grades are published. Answers 503 STORAGE_UNAVAILABLE while no media storage is configured (the MinIO/S3 choice is pending; a local-directory adapter serves development/trials). Requires permission voice-feedback:create.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Recorded voice-note feedback", body = Envelope<VoiceFeedbackNote>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 503, description = "STORAGE_UNAVAILABLE", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn create_voice_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
    body: Bytes,
) -> Result<Json<Envelope<VoiceFeedbackNote>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "voice-feedback:create").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let scope = load_submission_scope(&state, &center_id, &submission_id, &caller, &roles).await?;
    if voice_viewer(&roles, &scope.relation) != VoiceViewer::Grader {
        return Err(submission_not_found());
    }
    let duration_seconds = validate_duration(
        headers
            .get(DURATION_HEADER)
            .and_then(|value| value.to_str().ok()),
    )?;
    let format = validate_audio(&body)?;
    let Some(adapter) = storage::from_config(state.config.voice_feedback_storage_dir.as_deref())
    else {
        return Err(storage_unavailable());
    };
    let note_id = uuid::Uuid::new_v4().to_string();
    // Opaque key: no student name, never returned to clients.
    let storage_key = format!(
        "voice-feedback/{center_id}/{note_id}.{}",
        format.extension()
    );
    adapter.put(&storage_key, &body).map_err(|error| {
        tracing::error!(%error, "voice feedback storage write failed");
        storage_unavailable()
    })?;
    // Bytes first, metadata second: a failed insert removes
    // the bytes again, so storage never holds audio no row
    // points at (the reverse order could leave a playable row
    // with missing bytes).
    let inserted = insert_note(
        &state,
        &center_id,
        &scope,
        &caller,
        &note_id,
        &storage_key,
        adapter.backend_name(),
        format,
        &body,
        duration_seconds,
    )
    .await;
    let trigger_events = match inserted {
        Ok(events) => events,
        Err(error) => {
            if let Err(cleanup) = adapter.delete(&storage_key) {
                tracing::error!(
                    %cleanup,
                    "voice feedback cleanup after failed insert also failed"
                );
            }
            return Err(error);
        }
    };
    triggers::publish_trigger_events(&state, &center_id, &trigger_events);
    Ok(Envelope::ok(
        load_note(&state, &center_id, &note_id, caller.user_id()).await?,
    ))
}

/// Inserts the metadata row and its audit entry in one
/// transaction. Split out so the caller can remove the stored
/// bytes when this fails.
#[expect(
    clippy::too_many_arguments,
    reason = "one metadata row, fields grouped by the caller"
)]
async fn insert_note(
    state: &AppState,
    center_id: &str,
    scope: &SubmissionScope,
    caller: &Authorized,
    note_id: &str,
    storage_key: &str,
    storage_backend: &str,
    format: AudioFormat,
    body: &[u8],
    duration_seconds: i32,
) -> Result<Vec<(String, Notification)>, ApiError> {
    let size_bytes = i64::try_from(body.len()).unwrap_or(i64::MAX);
    let mut tx = state.pool.begin().await?;
    sqlx::query(
        "INSERT INTO submission_voice_feedback ( \
             id, center_id, class_id, assignment_id, submission_id, \
             student_id, author_id, storage_key, storage_backend, \
             content_type, size_bytes, duration_seconds, \
             checksum_sha256, retention_until, created_by, updated_by) \
         VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, \
                 $6::uuid, $7::uuid, $8, $9, $10, $11, $12, $13, \
                 now() + make_interval(days => $14), $7::uuid, $7::uuid)",
    )
    .bind(note_id)
    .bind(center_id)
    .bind(&scope.class_id)
    .bind(&scope.assignment_id)
    .bind(&scope.submission_id)
    .bind(&scope.student_id)
    .bind(caller.user_id())
    .bind(storage_key)
    .bind(storage_backend)
    .bind(format.content_type())
    .bind(size_bytes)
    .bind(duration_seconds)
    .bind(checksum_hex(body))
    .bind(state.config.voice_feedback_retention_days)
    .execute(&mut *tx)
    .await?;
    audit_tx(
        &mut tx,
        center_id,
        caller.user_id(),
        "voice_feedback.created",
        "submission_voice_feedback",
        note_id,
    )
    .await?;
    // Announce only when grades are already published, like
    // a grade update; the note id stamps the dedupe key.
    let deliveries =
        triggers::grade_updated_deliveries_tx(&mut tx, center_id, &scope.submission_id, note_id)
            .await?;
    let trigger_events = triggers::emit_trigger_tx(
        &mut tx,
        center_id,
        caller.user_id(),
        triggers::TriggerBatch {
            kind: "voice_feedback",
            category: "LEARNING",
            link_path: Some("/dashboard/assignments"),
            deliveries,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(trigger_events)
}

/// `GET /api/v1/submissions/{id}/voice-feedback` — live,
/// unexpired notes of one submission, oldest first.
#[utoipa::path(
    get,
    path = "/api/v1/submissions/{id}/voice-feedback",
    tag = "assignments",
    description = "Voice-note feedback of one submission (FR-AI-GRD-02), oldest first, expired notes excluded. Graders (ACADEMIC_MANAGER whole center, TEACHER/TA assigned classes, EXAMINER assigned assignments) see notes immediately; the student and a linked parent see them only after grades are published and an empty list before, like the masked score. Anyone else answers 404 SUBMISSION_NOT_FOUND. Requires permission voice-feedback:read.",
    params(("id" = String, Path, description = "Submission id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Voice-note feedback of the submission", body = Envelope<Vec<VoiceFeedbackNote>>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn list_voice_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(submission_id): Path<String>,
) -> Result<Json<Envelope<Vec<VoiceFeedbackNote>>>, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "voice-feedback:read").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let scope = load_submission_scope(&state, &center_id, &submission_id, &caller, &roles).await?;
    let viewer = voice_viewer(&roles, &scope.relation);
    if viewer == VoiceViewer::None {
        return Err(submission_not_found());
    }
    if !note_visible(viewer, scope.visibility) {
        // Score-masking rule: before publishing, the student
        // and parent cannot tell whether a note exists.
        return Ok(Envelope::ok(Vec::new()));
    }
    let rows = sqlx::query(
        "SELECT v.id::text AS id, \
             v.submission_id::text AS submission_id, \
             v.assignment_id::text AS assignment_id, \
             v.class_id::text AS class_id, \
             v.student_id::text AS student_id, \
             v.author_id::text AS author_id, \
             u.full_name AS author_name, \
             v.content_type, v.size_bytes, v.duration_seconds, \
             v.retention_until::text AS retention_until, \
             v.created_at::text AS created_at \
         FROM submission_voice_feedback v \
         JOIN users u ON u.id = v.author_id \
         WHERE v.submission_id = $1::uuid AND v.center_id = $2::uuid \
           AND v.deleted_at IS NULL AND v.retention_until > now() \
         ORDER BY v.created_at, v.id",
    )
    .bind(&scope.submission_id)
    .bind(&center_id)
    .fetch_all(&state.pool)
    .await?;
    let mut notes = Vec::with_capacity(rows.len());
    for row in &rows {
        notes.push(row_to_note(row, caller.user_id())?);
    }
    Ok(Envelope::ok(notes))
}

/// `GET /api/v1/voice-feedback/{id}/audio` — the raw audio of
/// one note, after the same scope check as the list.
#[utoipa::path(
    get,
    path = "/api/v1/voice-feedback/{id}/audio",
    tag = "assignments",
    description = "Raw audio of one voice-note feedback recording (FR-AI-GRD-02), served only after the list scope check: graders immediately, the student and a linked parent only after grades are published. Expired, deleted, missing and out-of-scope notes all answer 404 VOICE_FEEDBACK_NOT_FOUND. No range streaming in this slice (notes are at most 8 MiB). Requires permission voice-feedback:read.",
    params(("id" = String, Path, description = "Voice-note feedback id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Audio bytes (audio/webm, audio/mp4 or audio/ogg)"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 503, description = "STORAGE_UNAVAILABLE", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_voice_feedback_audio(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(note_id): Path<String>,
) -> Result<Response, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "voice-feedback:read").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let note = load_note_scope(&state, &center_id, &note_id, &caller, &roles).await?;
    let viewer = voice_viewer(&roles, &note.submission.relation);
    if note.expired || !note_visible(viewer, note.submission.visibility) {
        return Err(voice_feedback_not_found());
    }
    let Some(adapter) = storage::from_config(state.config.voice_feedback_storage_dir.as_deref())
    else {
        return Err(storage_unavailable());
    };
    let bytes = adapter
        .get(&note.storage_key)
        .map_err(|error| match error {
            StorageError::NotFound => voice_feedback_not_found(),
            other => {
                tracing::error!(%other, "voice feedback storage read failed");
                storage_unavailable()
            }
        })?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, note.content_type)
        .header(header::CONTENT_LENGTH, bytes.len())
        .header(
            header::CONTENT_DISPOSITION,
            "inline; filename=\"voice-feedback\"",
        )
        .body(axum::body::Body::from(bytes))
        .map_err(|_| ApiError::internal())
}

/// `DELETE /api/v1/voice-feedback/{id}` — the author deletes
/// their own note: metadata soft-deleted with audit, bytes
/// removed immediately.
#[utoipa::path(
    delete,
    path = "/api/v1/voice-feedback/{id}",
    tag = "assignments",
    description = "Delete one of the caller's own voice-note feedback recordings (FR-AI-GRD-02): metadata is soft-deleted with an audit entry and the audio bytes are removed immediately. Only the author may delete, and only while still in grading scope for the submission; another author's note, an out-of-scope note and a missing note all answer 404 VOICE_FEEDBACK_NOT_FOUND. An expired note may still be deleted by its author to purge the bytes. Requires permission voice-feedback:delete.",
    params(("id" = String, Path, description = "Voice-note feedback id (UUID)")),
    security(("bearer_auth" = [])),
    responses((status = 204, description = "Deleted"), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn delete_voice_feedback(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(note_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let caller = rbac::require_permission(&state, &headers, "voice-feedback:delete").await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(&state, &caller).await?;
    let note = load_note_scope(&state, &center_id, &note_id, &caller, &roles).await?;
    let viewer = voice_viewer(&roles, &note.submission.relation);
    if viewer != VoiceViewer::Grader || note.author_id != caller.user_id() {
        return Err(voice_feedback_not_found());
    }
    let mut tx = state.pool.begin().await?;
    let deleted: Option<String> = sqlx::query_scalar(
        "UPDATE submission_voice_feedback \
         SET deleted_at = now(), deleted_by = $3::uuid, \
             updated_at = now(), updated_by = $3::uuid \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND author_id = $3::uuid AND deleted_at IS NULL \
         RETURNING id::text",
    )
    .bind(&note_id)
    .bind(&center_id)
    .bind(caller.user_id())
    .fetch_optional(&mut *tx)
    .await?;
    if deleted.is_none() {
        return Err(voice_feedback_not_found());
    }
    audit_tx(
        &mut tx,
        &center_id,
        caller.user_id(),
        "voice_feedback.deleted",
        "submission_voice_feedback",
        &note_id,
    )
    .await?;
    tx.commit().await?;
    // Bytes go after the metadata commit: if removal fails the
    // note is already unplayable and the retention purge owns
    // the orphaned object; failing the request would invite a
    // retry that can no longer find the note.
    match storage::from_config(state.config.voice_feedback_storage_dir.as_deref()) {
        Some(adapter) => {
            if let Err(error) = adapter.delete(&note.storage_key) {
                tracing::error!(
                    %error,
                    "voice feedback bytes could not be removed after delete"
                );
            }
        }
        None => {
            tracing::warn!(
                "voice feedback deleted while storage is unconfigured; bytes await the retention purge"
            );
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::{
        checksum_hex, note_visible, sniff_audio_format, validate_audio, validate_duration,
        voice_viewer, AudioFormat, GradeVisibility, GradingScope, OwnSubmission, ParentLink,
        SubmissionRelation, VoiceViewer, MAX_AUDIO_BYTES,
    };

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    fn relation(
        grading: GradingScope,
        own: OwnSubmission,
        parent: ParentLink,
    ) -> SubmissionRelation {
        SubmissionRelation {
            grading,
            own,
            parent,
        }
    }

    #[test]
    fn sniffing_accepts_browser_containers_only() {
        assert_eq!(
            sniff_audio_format(&[0x1A, 0x45, 0xDF, 0xA3, 0x93, 0x42]),
            Some(AudioFormat::Webm)
        );
        assert_eq!(
            sniff_audio_format(b"\x00\x00\x00\x18ftypM4A "),
            Some(AudioFormat::Mp4)
        );
        assert_eq!(sniff_audio_format(b"OggS\x00\x02"), Some(AudioFormat::Ogg));
        // Declared type never rescues a foreign container.
        assert_eq!(sniff_audio_format(b"ID3\x03\x00"), None);
        assert_eq!(sniff_audio_format(b"RIFF....WAVE"), None);
        assert_eq!(sniff_audio_format(b""), None);
        assert_eq!(sniff_audio_format(&[0x1A, 0x45]), None);
    }

    #[test]
    fn audio_validation_orders_size_before_type() {
        assert_eq!(
            validate_audio(&[0x1A, 0x45, 0xDF, 0xA3]).unwrap(),
            AudioFormat::Webm
        );
        assert_eq!(validate_audio(b"").unwrap_err().code, "VALIDATION_FAILED");
        assert_eq!(
            validate_audio(b"not audio").unwrap_err().code,
            "FILE_TYPE_NOT_ALLOWED"
        );
        let oversized = vec![0u8; MAX_AUDIO_BYTES + 1];
        assert_eq!(
            validate_audio(&oversized).unwrap_err().code,
            "FILE_TOO_LARGE"
        );
    }

    #[test]
    fn duration_window_is_30_to_120_seconds() {
        assert_eq!(validate_duration(Some("30")).unwrap(), 30);
        assert_eq!(validate_duration(Some(" 120 ")).unwrap(), 120);
        assert_eq!(validate_duration(Some("45")).unwrap(), 45);
        for raw in [
            None,
            Some(""),
            Some("29"),
            Some("121"),
            Some("1.5"),
            Some("soon"),
        ] {
            assert_eq!(
                validate_duration(raw).unwrap_err().code,
                "VALIDATION_FAILED",
                "{raw:?} must be rejected"
            );
        }
    }

    #[test]
    fn viewer_needs_role_and_relation() {
        let grading = relation(
            GradingScope::InScope,
            OwnSubmission::NotOwn,
            ParentLink::NotLinked,
        );
        for code in ["ACADEMIC_MANAGER", "TEACHER", "TA", "EXAMINER"] {
            assert_eq!(voice_viewer(&roles(&[code]), &grading), VoiceViewer::Grader);
        }
        // Managers who do not grade never record or listen,
        // even with a custom permission grant.
        for code in ["SUPER_ADMIN", "CLASS_COORDINATOR", "STUDENT", "PARENT"] {
            assert_eq!(voice_viewer(&roles(&[code]), &grading), VoiceViewer::None);
        }
        // The relation facts alone grant nothing out of scope.
        let outside = relation(
            GradingScope::OutOfScope,
            OwnSubmission::NotOwn,
            ParentLink::NotLinked,
        );
        assert_eq!(
            voice_viewer(&roles(&["TEACHER"]), &outside),
            VoiceViewer::None
        );
        assert_eq!(
            voice_viewer(&roles(&["EXAMINER"]), &outside),
            VoiceViewer::None
        );
    }

    #[test]
    fn student_and_parent_listen_only_after_publishing() {
        let own = relation(
            GradingScope::OutOfScope,
            OwnSubmission::Own,
            ParentLink::NotLinked,
        );
        assert_eq!(
            voice_viewer(&roles(&["STUDENT"]), &own),
            VoiceViewer::Student
        );
        // Another student's submission is not the caller's.
        let other = relation(
            GradingScope::OutOfScope,
            OwnSubmission::NotOwn,
            ParentLink::NotLinked,
        );
        assert_eq!(
            voice_viewer(&roles(&["STUDENT"]), &other),
            VoiceViewer::None
        );

        let linked = relation(
            GradingScope::OutOfScope,
            OwnSubmission::NotOwn,
            ParentLink::Linked,
        );
        assert_eq!(
            voice_viewer(&roles(&["PARENT"]), &linked),
            VoiceViewer::Parent
        );
        assert_eq!(voice_viewer(&roles(&["PARENT"]), &other), VoiceViewer::None);

        assert!(note_visible(
            VoiceViewer::Grader,
            GradeVisibility::Unpublished
        ));
        assert!(!note_visible(
            VoiceViewer::Student,
            GradeVisibility::Unpublished
        ));
        assert!(note_visible(
            VoiceViewer::Student,
            GradeVisibility::Published
        ));
        assert!(!note_visible(
            VoiceViewer::Parent,
            GradeVisibility::Unpublished
        ));
        assert!(note_visible(
            VoiceViewer::Parent,
            GradeVisibility::Published
        ));
        assert!(!note_visible(VoiceViewer::None, GradeVisibility::Published));
    }

    #[test]
    fn checksum_is_lowercase_sha256_hex() {
        assert_eq!(
            checksum_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
