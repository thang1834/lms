//! HTTP handlers for the digital whiteboard of one class
//! session (phase 6, issue #10, FR-COCKPIT-03).
//!
//! The Excalidraw route stays deferred (ADR-0003, React through
//! an iframe bridge); this slice is the Vue-native answer the
//! requirements asked to wait for: a plain Canvas freehand
//! surface in the Nuxt cockpit (pen, color, width, eraser, undo)
//! with no extra frontend library. What persists is the stroke
//! scene -- the center's own `lms-whiteboard` version 1 JSON on
//! a logical 1600x900 canvas -- so an enrolled student replays
//! the exact board after class and a future PDF export renders
//! from the same scene instead of a stored image.
//!
//! One live board belongs to the session, not to a person: the
//! teacher, the TA and an academic manager edit the same scene.
//! Saves are whole-scene (the client debounces autosave a few
//! seconds after drawing stops) and carry `baseVersion`, the
//! `sceneVersion` the drawing started from; a stale base is
//! refused with `VERSION_CONFLICT` so two staff members drawing
//! at once never silently overwrite each other -- the loser
//! reloads and sees the newer board. Omitting `baseVersion`
//! keeps the documented last-write-wins behaviour for simple
//! clients. There is no WebSocket push in this slice: readers
//! poll the GET endpoint, and the response `sceneVersion` tells
//! them whether anything changed.
//!
//! Scope mirrors the cockpit: the caller's `center_id` scopes
//! every row, platform accounts are refused, and a session
//! outside the caller's scope answers `SESSION_NOT_FOUND`.
//! RBAC matrix section 3.3 (`whiteboard:read`/`whiteboard:write`):
//! writing goes to `ACADEMIC_MANAGER` for the whole center and
//! to `TEACHER`/`TA` for sessions they teach or assist; reading
//! additionally goes to `SUPER_ADMIN`/`CLASS_COORDINATOR` for
//! oversight and to `STUDENT` for sessions of classes they are
//! actively enrolled in, read-only. `PARENT`, `EXAMINER` and
//! `PLATFORM_ADMIN` receive neither permission.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use utoipa::ToSchema;

use crate::app::AppState;
use crate::http::{ApiError, Envelope, ErrorEnvelope};
use crate::modules::auth::rbac::{self, Authorized};
use crate::modules::teacher::handler::{
    audit_tx, caller_roles, has_role, permission_denied, require_center, session_not_found,
};

/// Roles that may read a session whiteboard (RBAC matrix 3.3).
/// The permission alone is not enough: a custom role granted
/// `whiteboard:read` without one of the matrix roles still
/// reaches nothing, the same precedence as the cockpit.
const READ_ROLES: [&str; 6] = [
    "SUPER_ADMIN",
    "ACADEMIC_MANAGER",
    "CLASS_COORDINATOR",
    "TEACHER",
    "TA",
    "STUDENT",
];
/// Roles that may draw: the academic manager for the whole
/// center, teaching staff for their own sessions.
const WRITE_ROLES: [&str; 3] = ["ACADEMIC_MANAGER", "TEACHER", "TA"];
/// Oversight readers who never draw through the manager route.
const OVERSIGHT_ROLES: [&str; 3] = ["SUPER_ADMIN", "ACADEMIC_MANAGER", "CLASS_COORDINATOR"];
const STAFF_ROLES: [&str; 2] = ["TEACHER", "TA"];

/// The only scene format this slice reads and writes. A future
/// shape change bumps `version` inside the scene instead of
/// silently reinterpreting stored strokes.
const SCENE_TYPE: &str = "lms-whiteboard";
const SCENE_VERSION: i64 = 1;
/// Logical canvas the web client draws on; coordinates are in
/// this space whatever the physical screen size is, so replay
/// scales cleanly. Other sizes inside the accepted range are
/// stored as declared (a future client may pick its own).
const DEFAULT_CANVAS_WIDTH: i64 = 1600;
const DEFAULT_CANVAS_HEIGHT: i64 = 900;
const MIN_CANVAS_WIDTH: i64 = 320;
const MAX_CANVAS_WIDTH: i64 = 3840;
const MIN_CANVAS_HEIGHT: i64 = 240;
const MAX_CANVAS_HEIGHT: i64 = 2160;
const DEFAULT_BACKGROUND: &str = "#ffffff";
/// Scene caps, mirrored by the CHECK constraint in migration
/// 0042 (serialized size). A dense lesson board is a few hundred
/// strokes; the caps only stop a pathological or hostile scene
/// from becoming an unbounded JSONB row every student downloads.
const MAX_SCENE_BYTES: usize = 1024 * 1024;
const MAX_STROKES: usize = 2000;
const MAX_POINTS_PER_STROKE: usize = 5000;
const MAX_TOTAL_POINTS: usize = 100_000;
const MIN_STROKE_WIDTH: f64 = 1.0;
const MAX_STROKE_WIDTH: f64 = 64.0;
const MAX_STROKE_ID_CHARS: usize = 64;
const MAX_TITLE_CHARS: usize = 200;

// ---------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------

/// One freehand stroke: a pen line or an eraser pass, as
/// `[x, y]` points in logical canvas coordinates. Strokes replay
/// in array order, which is what makes the eraser (drawn with
/// `destination-out` on replay) and undo (drop the last stroke)
/// exact.
#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WhiteboardStroke {
    /// Client-generated id, unique inside the scene.
    pub id: String,
    /// `pen` or `eraser`.
    pub tool: String,
    /// `#RRGGBB` hex color (kept for eraser strokes too, unused).
    pub color: String,
    /// Line width in logical pixels, 1-64.
    pub width: f64,
    /// `[x, y]` points inside the canvas, at least one (a dot).
    pub points: Vec<[f64; 2]>,
}

/// The stored whiteboard scene (`lms-whiteboard` version 1).
#[derive(Serialize, Deserialize, ToSchema, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WhiteboardScene {
    /// Always `lms-whiteboard`.
    #[serde(rename = "type")]
    pub scene_type: String,
    /// Scene format version, currently 1.
    pub version: i64,
    /// Logical canvas width the points are expressed in.
    pub width: i64,
    /// Logical canvas height the points are expressed in.
    pub height: i64,
    /// `#RRGGBB` canvas background.
    pub background: String,
    pub strokes: Vec<WhiteboardStroke>,
}

/// The whiteboard of one session. Before the first save `id`,
/// `title`, `updatedAt` and `updatedByName` are null,
/// `sceneVersion` is 0 and `scene` is the empty board, so the
/// client renders one shape whether or not anyone has drawn.
#[derive(Serialize, ToSchema, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionWhiteboard {
    pub id: Option<String>,
    pub session_id: String,
    pub class_id: String,
    pub title: Option<String>,
    pub scene: WhiteboardScene,
    /// Optimistic-concurrency counter, bumped on every save;
    /// send it back as `baseVersion` on the next save.
    pub scene_version: i64,
    /// Whether this caller may draw on this board right now
    /// (write scope and the session is not cancelled).
    pub can_write: bool,
    /// How the caller relates to the session: `manager`,
    /// `teacher`, `assistant` or `student`.
    pub caller_relation: String,
    /// PDF export URL once the export endpoint lands; null in
    /// this slice.
    pub export_pdf_url: Option<String>,
    pub updated_at: Option<String>,
    pub updated_by_name: Option<String>,
}

/// Save-whiteboard request body: the whole scene, replacing the
/// stored one.
#[derive(Deserialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct SaveWhiteboardRequest {
    /// Board title; omitted keeps the stored title, an empty
    /// string clears it, at most 200 characters.
    pub title: Option<String>,
    /// `sceneVersion` the drawing was based on (0 for a board
    /// that does not exist yet). A stale value answers
    /// `VERSION_CONFLICT`; omitted means last-write-wins.
    pub base_version: Option<i64>,
    pub scene: WhiteboardScene,
}

// ---------------------------------------------------------------------
// Pure decisions
// ---------------------------------------------------------------------

/// What one caller may do with one session's whiteboard.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct WhiteboardAccess {
    can_read: bool,
    can_write: bool,
    relation: &'static str,
}

/// Access from the caller's roles, the effective teacher/TA
/// assignment and their active enrollment. A teaching assignment
/// only counts with a TEACHER/TA role and enrollment only with
/// STUDENT, so a custom permission grant alone never widens
/// scope. The academic manager writes center-wide; the other
/// oversight roles only read unless they also teach the session.
/// Whether the caller is actively enrolled in the session's
/// class, as a two-variant enum instead of a bool flag.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Enrollment {
    Active,
    NotEnrolled,
}

fn whiteboard_access(
    roles: &[String],
    caller_id: &str,
    teacher_id: Option<&str>,
    assistant_id: Option<&str>,
    enrolled: Enrollment,
) -> WhiteboardAccess {
    let assigned_teacher = has_role(roles, &STAFF_ROLES) && teacher_id == Some(caller_id);
    let assigned_assistant = has_role(roles, &STAFF_ROLES) && assistant_id == Some(caller_id);
    let academic_manager = has_role(roles, &["ACADEMIC_MANAGER"]);
    let oversight = has_role(roles, &OVERSIGHT_ROLES);
    let enrolled_student = enrolled == Enrollment::Active && has_role(roles, &["STUDENT"]);
    let relation = if oversight {
        "manager"
    } else if assigned_teacher {
        "teacher"
    } else if assigned_assistant {
        "assistant"
    } else if enrolled_student {
        "student"
    } else {
        "none"
    };
    WhiteboardAccess {
        can_read: oversight || assigned_teacher || assigned_assistant || enrolled_student,
        can_write: academic_manager || assigned_teacher || assigned_assistant,
        relation,
    }
}

/// Whether a save may proceed against the stored version: an
/// omitted base always may (last-write-wins), a declared base
/// only when it still matches the stored counter.
fn version_accepted(base_version: Option<i64>, current_version: i64) -> bool {
    base_version.is_none_or(|base| base == current_version)
}

/// Title update carried by a save request.
#[derive(Clone, PartialEq, Eq, Debug)]
enum TitleUpdate {
    Keep,
    Clear,
    Set(String),
}

fn validate_title(raw: Option<&str>) -> Result<TitleUpdate, ApiError> {
    let Some(value) = raw else {
        return Ok(TitleUpdate::Keep);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(TitleUpdate::Clear);
    }
    if value.chars().count() > MAX_TITLE_CHARS {
        return Err(ApiError::validation(
            "title must be at most 200 characters.",
        ));
    }
    Ok(TitleUpdate::Set(value.to_string()))
}

/// `#RRGGBB` hex color, the only color shape the scene stores
/// (no CSS color names or functions to reinterpret on replay).
fn is_hex_color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value[1..].bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn round_tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Validates one scene and returns it normalized: colors
/// lowercased, coordinates and widths rounded to one decimal so
/// a high-frequency pointer stream does not bloat the stored
/// JSON with float noise. Structure is checked field by field
/// because the scene is replayed by other clients: an unknown
/// tool, an out-of-canvas point or a duplicate stroke id is a
/// validation error, never stored.
fn validate_scene(scene: &WhiteboardScene) -> Result<WhiteboardScene, ApiError> {
    if scene.scene_type != SCENE_TYPE || scene.version != SCENE_VERSION {
        return Err(ApiError::validation(
            "scene must be type lms-whiteboard version 1.",
        ));
    }
    if !(MIN_CANVAS_WIDTH..=MAX_CANVAS_WIDTH).contains(&scene.width)
        || !(MIN_CANVAS_HEIGHT..=MAX_CANVAS_HEIGHT).contains(&scene.height)
    {
        return Err(ApiError::validation(
            "scene width/height are outside the accepted canvas range.",
        ));
    }
    if !is_hex_color(&scene.background) {
        return Err(ApiError::validation(
            "scene background must be a #RRGGBB hex color.",
        ));
    }
    if scene.strokes.len() > MAX_STROKES {
        return Err(ApiError::validation(
            "scene has too many strokes (at most 2000).",
        ));
    }
    let mut total_points = 0_usize;
    // Capacity is clamped to the validated stroke cap so the
    // allocation size never depends on unbounded client input.
    let mut seen_ids: Vec<&str> = Vec::with_capacity(scene.strokes.len().min(MAX_STROKES));
    let mut strokes = Vec::with_capacity(scene.strokes.len().min(MAX_STROKES));
    for stroke in &scene.strokes {
        if stroke.id.is_empty()
            || stroke.id.chars().count() > MAX_STROKE_ID_CHARS
            || !stroke
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(ApiError::validation(
                "each stroke id must be 1-64 characters of [A-Za-z0-9_-].",
            ));
        }
        if seen_ids.contains(&stroke.id.as_str()) {
            return Err(ApiError::validation("stroke ids must be unique."));
        }
        seen_ids.push(stroke.id.as_str());
        if stroke.tool != "pen" && stroke.tool != "eraser" {
            return Err(ApiError::validation("stroke tool must be pen or eraser."));
        }
        if !is_hex_color(&stroke.color) {
            return Err(ApiError::validation(
                "stroke color must be a #RRGGBB hex color.",
            ));
        }
        if !stroke.width.is_finite()
            || !(MIN_STROKE_WIDTH..=MAX_STROKE_WIDTH).contains(&stroke.width)
        {
            return Err(ApiError::validation(
                "stroke width must be between 1 and 64.",
            ));
        }
        if stroke.points.is_empty() || stroke.points.len() > MAX_POINTS_PER_STROKE {
            return Err(ApiError::validation(
                "each stroke must have between 1 and 5000 points.",
            ));
        }
        total_points += stroke.points.len();
        if total_points > MAX_TOTAL_POINTS {
            return Err(ApiError::validation(
                "scene has too many points (at most 100000).",
            ));
        }
        // Canvas bounds are range-checked above (<= 3840x2160),
        // so the i32 conversion cannot saturate in practice.
        let max_x = f64::from(i32::try_from(scene.width).unwrap_or(i32::MAX));
        let max_y = f64::from(i32::try_from(scene.height).unwrap_or(i32::MAX));
        let mut points = Vec::with_capacity(stroke.points.len());
        for point in &stroke.points {
            let [x, y] = *point;
            if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x > max_x || y > max_y {
                return Err(ApiError::validation(
                    "stroke points must lie inside the canvas.",
                ));
            }
            points.push([round_tenth(x), round_tenth(y)]);
        }
        strokes.push(WhiteboardStroke {
            id: stroke.id.clone(),
            tool: stroke.tool.clone(),
            color: stroke.color.to_ascii_lowercase(),
            width: round_tenth(stroke.width),
            points,
        });
    }
    let normalized = WhiteboardScene {
        scene_type: SCENE_TYPE.to_string(),
        version: SCENE_VERSION,
        width: scene.width,
        height: scene.height,
        background: scene.background.to_ascii_lowercase(),
        strokes,
    };
    // Serialized size is the hard cap (also a CHECK in 0042):
    // structure caps alone still allow ~100k points of JSON.
    let bytes = serde_json::to_vec(&normalized).map_err(|_| ApiError::internal())?;
    if bytes.len() > MAX_SCENE_BYTES {
        let mut error = ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "WHITEBOARD_SCENE_TOO_LARGE",
            "Whiteboard scene exceeds the maximum size.",
        );
        error.details = Some(serde_json::json!({
            "maxSizeBytes": MAX_SCENE_BYTES,
        }));
        return Err(error);
    }
    Ok(normalized)
}

/// The empty board a session starts with.
fn empty_scene() -> WhiteboardScene {
    WhiteboardScene {
        scene_type: SCENE_TYPE.to_string(),
        version: SCENE_VERSION,
        width: DEFAULT_CANVAS_WIDTH,
        height: DEFAULT_CANVAS_HEIGHT,
        background: DEFAULT_BACKGROUND.to_string(),
        strokes: Vec::new(),
    }
}

// ---------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------

/// Requires the given whiteboard permission, a center scope and
/// a matrix role; returns the caller, their center id and their
/// role codes (the scope check uses them again).
async fn require_whiteboard(
    state: &AppState,
    headers: &HeaderMap,
    permission: &str,
    allowed_roles: &[&str],
) -> Result<(Authorized, String, Vec<String>), ApiError> {
    let caller = rbac::require_permission(state, headers, permission).await?;
    let center_id = require_center(&caller)?;
    let roles = caller_roles(state, &caller).await?;
    if !has_role(&roles, allowed_roles) {
        return Err(permission_denied());
    }
    Ok((caller, center_id, roles))
}

/// Session fields the whiteboard endpoints scope on.
struct SessionScope {
    class_id: String,
    teacher_id: Option<String>,
    session_status: String,
    access: WhiteboardAccess,
}

/// Loads one live session of the center and resolves the
/// caller's whiteboard access to it. A missing or other-center
/// session answers `SESSION_NOT_FOUND`; callers then answer the
/// same not-found for access outside their endpoint so the
/// board's existence never leaks.
async fn load_session_scope(
    state: &AppState,
    center_id: &str,
    session_id: &str,
    caller: &Authorized,
    roles: &[String],
) -> Result<SessionScope, ApiError> {
    if uuid::Uuid::parse_str(session_id).is_err() {
        return Err(session_not_found());
    }
    let row = sqlx::query(
        "SELECT s.class_id::text AS class_id, s.status AS session_status, \
             COALESCE(s.teacher_id, c.teacher_id)::text AS teacher_id, \
             COALESCE(s.assistant_id, c.assistant_id)::text AS assistant_id, \
             EXISTS ( \
                 SELECT 1 FROM enrollments e \
                 WHERE e.class_id = s.class_id \
                   AND e.student_id = $3::uuid \
                   AND e.status = 'active' AND e.deleted_at IS NULL \
             ) AS enrolled \
         FROM class_sessions s \
         JOIN classes c ON c.id = s.class_id \
         WHERE s.id = $1::uuid AND s.center_id = $2::uuid \
           AND s.deleted_at IS NULL AND c.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .bind(caller.user_id())
    .fetch_optional(&state.pool)
    .await?;
    let Some(row) = row else {
        return Err(session_not_found());
    };
    let teacher_id: Option<String> = row.try_get("teacher_id")?;
    let assistant_id: Option<String> = row.try_get("assistant_id")?;
    let enrolled = if row.try_get::<bool, _>("enrolled")? {
        Enrollment::Active
    } else {
        Enrollment::NotEnrolled
    };
    let access = whiteboard_access(
        roles,
        caller.user_id(),
        teacher_id.as_deref(),
        assistant_id.as_deref(),
        enrolled,
    );
    Ok(SessionScope {
        class_id: row.try_get("class_id")?,
        teacher_id,
        session_status: row.try_get("session_status")?,
        access,
    })
}

/// Loads the stored board of one session the caller is already
/// scoped to, or the empty board when nobody has drawn yet.
async fn load_whiteboard(
    state: &AppState,
    center_id: &str,
    session_id: &str,
    scope: &SessionScope,
) -> Result<SessionWhiteboard, ApiError> {
    let row = sqlx::query(
        "SELECT w.id::text AS id, w.title, w.board_data::text AS board_data, \
             w.scene_version, w.export_pdf_url, \
             w.updated_at::text AS updated_at, \
             editor.full_name AS updated_by_name \
         FROM class_whiteboards w \
         LEFT JOIN users editor ON editor.id = w.updated_by \
         WHERE w.session_id = $1::uuid AND w.center_id = $2::uuid \
           AND w.deleted_at IS NULL",
    )
    .bind(session_id)
    .bind(center_id)
    .fetch_optional(&state.pool)
    .await?;
    let can_write = scope.access.can_write && scope.session_status != "cancelled";
    let Some(row) = row else {
        return Ok(SessionWhiteboard {
            id: None,
            session_id: session_id.to_string(),
            class_id: scope.class_id.clone(),
            title: None,
            scene: empty_scene(),
            scene_version: 0,
            can_write,
            caller_relation: scope.access.relation.to_string(),
            export_pdf_url: None,
            updated_at: None,
            updated_by_name: None,
        });
    };
    let board_data: String = row.try_get("board_data")?;
    // The stored scene was validated on save; a row that no
    // longer parses is data corruption, not a client error.
    let scene: WhiteboardScene =
        serde_json::from_str(&board_data).map_err(|_| ApiError::internal())?;
    Ok(SessionWhiteboard {
        id: row.try_get("id")?,
        session_id: session_id.to_string(),
        class_id: scope.class_id.clone(),
        title: row.try_get("title")?,
        scene,
        scene_version: row.try_get("scene_version")?,
        can_write,
        caller_relation: scope.access.relation.to_string(),
        export_pdf_url: row.try_get("export_pdf_url")?,
        updated_at: row.try_get("updated_at")?,
        updated_by_name: row.try_get("updated_by_name")?,
    })
}

// ---------------------------------------------------------------------
// Endpoints
// ---------------------------------------------------------------------

/// `GET /api/v1/teacher/cockpit/{sessionId}/whiteboard` — the
/// session's whiteboard scene, or the empty board before the
/// first save. Added next to the catalogued POST save endpoint,
/// which alone could not serve student replay or polling.
#[utoipa::path(
    get,
    path = "/api/v1/teacher/cockpit/{sessionId}/whiteboard",
    tag = "teacher",
    description = "The digital whiteboard of one class session (FR-COCKPIT-03, Vue-native Canvas board): the stored lms-whiteboard version 1 stroke scene on a logical canvas, its sceneVersion optimistic-concurrency counter, title, last editor and whether the caller may draw. Before the first save the scene is the empty board with sceneVersion 0 and a null id. Oversight managers read the whole center, TEACHER/TA sessions they teach or assist, and a STUDENT actively enrolled in the session's class reads read-only to replay the lesson; a session outside that scope answers SESSION_NOT_FOUND. There is no WebSocket push yet: poll this endpoint and compare sceneVersion. Requires permission whiteboard:read.",
    params(("sessionId" = String, Path, description = "Class session id")),
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Session whiteboard scene", body = Envelope<SessionWhiteboard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn get_whiteboard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Result<Json<Envelope<SessionWhiteboard>>, ApiError> {
    let (caller, center_id, roles) =
        require_whiteboard(&state, &headers, "whiteboard:read", &READ_ROLES).await?;
    let session_id = session_id.trim();
    let scope = load_session_scope(&state, &center_id, session_id, &caller, &roles).await?;
    if !scope.access.can_read {
        return Err(session_not_found());
    }
    let board = load_whiteboard(&state, &center_id, session_id, &scope).await?;
    Ok(Envelope::ok(board))
}

/// `POST /api/v1/teacher/cockpit/{sessionId}/whiteboard` — save
/// the whole scene of the session's whiteboard (the catalogued
/// endpoint of section 2.19).
#[utoipa::path(
    post,
    path = "/api/v1/teacher/cockpit/{sessionId}/whiteboard",
    tag = "teacher",
    description = "Save the digital whiteboard scene of one class session (FR-COCKPIT-03): the whole lms-whiteboard version 1 stroke scene replaces the stored one and sceneVersion increments. Send baseVersion (the sceneVersion the drawing started from, 0 before the first save) to be refused with 409 VERSION_CONFLICT instead of overwriting a colleague's newer board; omitting it is last-write-wins. The scene is validated server-side (pen/eraser strokes, #RRGGBB colors, width 1-64, points inside the canvas, at most 2000 strokes / 100000 points / 1 MiB serialized, oversize answers 413 WHITEBOARD_SCENE_TOO_LARGE). Title omitted keeps the stored title, an empty string clears it. A cancelled session answers SESSION_CANCELLED; a completed session may still be annotated for student replay. ACADEMIC_MANAGER draws center-wide, TEACHER/TA only in sessions they teach or assist; a session outside that scope answers SESSION_NOT_FOUND. Requires permission whiteboard:write.",
    params(("sessionId" = String, Path, description = "Class session id")),
    request_body = SaveWhiteboardRequest,
    security(("bearer_auth" = [])),
    responses((status = 200, description = "Saved session whiteboard with the new sceneVersion", body = Envelope<SessionWhiteboard>), (status = "4XX", description = "Error envelope with a stable machine-readable code (see api-error-codes.md)", body = ErrorEnvelope), (status = 500, description = "INTERNAL_ERROR", body = ErrorEnvelope))
)]
pub async fn save_whiteboard(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
    Json(body): Json<SaveWhiteboardRequest>,
) -> Result<Json<Envelope<SessionWhiteboard>>, ApiError> {
    let (caller, center_id, roles) =
        require_whiteboard(&state, &headers, "whiteboard:write", &WRITE_ROLES).await?;
    if body.base_version.is_some_and(|base| base < 0) {
        return Err(ApiError::validation("baseVersion must be zero or greater."));
    }
    let title = validate_title(body.title.as_deref())?;
    let scene = validate_scene(&body.scene)?;
    let session_id = session_id.trim();
    let scope = load_session_scope(&state, &center_id, session_id, &caller, &roles).await?;
    if !scope.access.can_write {
        return Err(session_not_found());
    }
    let scene_json = serde_json::to_string(&scene).map_err(|_| ApiError::internal())?;
    let mut tx = state.pool.begin().await?;
    // Lock the session row so concurrent saves serialize: the
    // version check and the upsert below are one atomic step,
    // and the partial unique index on live boards is the
    // backstop against a duplicate first save.
    let live = sqlx::query(
        "SELECT status FROM class_sessions \
         WHERE id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(live) = live else {
        return Err(session_not_found());
    };
    let live_status: String = live.try_get("status")?;
    if live_status == "cancelled" {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "SESSION_CANCELLED",
            "Class session has been cancelled.",
        ));
    }
    let existing = sqlx::query(
        "SELECT id::text AS id, title, scene_version \
         FROM class_whiteboards \
         WHERE session_id = $1::uuid AND center_id = $2::uuid \
           AND deleted_at IS NULL \
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(&center_id)
    .fetch_optional(&mut *tx)
    .await?;
    let current_version: i64 = match &existing {
        Some(row) => row.try_get("scene_version")?,
        None => 0,
    };
    if !version_accepted(body.base_version, current_version) {
        let mut error = ApiError::new(
            StatusCode::CONFLICT,
            "VERSION_CONFLICT",
            "Whiteboard was updated by someone else. Reload before saving.",
        );
        error.details = Some(serde_json::json!({
            "currentVersion": current_version,
        }));
        return Err(error);
    }
    let stored_title: Option<String> = match &existing {
        Some(row) => row.try_get("title")?,
        None => None,
    };
    let next_title = match &title {
        TitleUpdate::Keep => stored_title,
        TitleUpdate::Clear => None,
        TitleUpdate::Set(value) => Some(value.clone()),
    };
    if let Some(row) = &existing {
        let board_id: String = row.try_get("id")?;
        sqlx::query(
            "UPDATE class_whiteboards \
                 SET title = $3, board_data = $4::jsonb, \
                     scene_version = scene_version + 1, \
                     updated_at = now(), updated_by = $5::uuid \
                 WHERE id = $1::uuid AND center_id = $2::uuid \
                   AND deleted_at IS NULL",
        )
        .bind(&board_id)
        .bind(&center_id)
        .bind(&next_title)
        .bind(&scene_json)
        .bind(caller.user_id())
        .execute(&mut *tx)
        .await?;
    } else {
        let board_id: String = sqlx::query_scalar(
            "INSERT INTO class_whiteboards ( \
                     center_id, session_id, class_id, teacher_id, \
                     title, board_data, scene_version, \
                     created_by, updated_by) \
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, \
                     $5, $6::jsonb, 1, $7::uuid, $7::uuid) \
                 RETURNING id::text",
        )
        .bind(&center_id)
        .bind(session_id)
        .bind(&scope.class_id)
        .bind(&scope.teacher_id)
        .bind(&next_title)
        .bind(&scene_json)
        .bind(caller.user_id())
        .fetch_one(&mut *tx)
        .await?;
        // Audit the board's creation only: autosave fires
        // every few seconds while drawing, so auditing every
        // save would flood the log; the last editor and the
        // version counter track later saves.
        audit_tx(
            &mut tx,
            &center_id,
            caller.user_id(),
            "teacher_cockpit.whiteboard_created",
            "class_whiteboard",
            &board_id,
        )
        .await?;
    }
    tx.commit().await?;
    // Reload outside the transaction so the response carries
    // exactly what was stored, editor name included.
    let scope = SessionScope {
        session_status: live_status,
        ..scope
    };
    let board = load_whiteboard(&state, &center_id, session_id, &scope).await?;
    Ok(Envelope::ok(board))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roles(codes: &[&str]) -> Vec<String> {
        codes.iter().map(ToString::to_string).collect()
    }

    fn stroke(id: &str) -> WhiteboardStroke {
        WhiteboardStroke {
            id: id.to_string(),
            tool: "pen".to_string(),
            color: "#0F172A".to_string(),
            width: 3.0,
            points: vec![[10.04, 20.06], [30.0, 40.0]],
        }
    }

    fn scene() -> WhiteboardScene {
        WhiteboardScene {
            strokes: vec![stroke("s1")],
            ..empty_scene()
        }
    }

    #[test]
    fn access_follows_matrix_roles_and_assignment() {
        // Academic manager draws center-wide.
        let access = whiteboard_access(
            &roles(&["ACADEMIC_MANAGER"]),
            "u1",
            Some("t1"),
            None,
            Enrollment::NotEnrolled,
        );
        assert!(access.can_read && access.can_write);
        assert_eq!(access.relation, "manager");
        // Other oversight roles read but do not draw.
        for role in ["SUPER_ADMIN", "CLASS_COORDINATOR"] {
            let access = whiteboard_access(
                &roles(&[role]),
                "u1",
                Some("t1"),
                None,
                Enrollment::NotEnrolled,
            );
            assert!(access.can_read && !access.can_write, "{role}");
        }
        // Teacher/TA only in their own session.
        let access = whiteboard_access(
            &roles(&["TEACHER"]),
            "t1",
            Some("t1"),
            None,
            Enrollment::NotEnrolled,
        );
        assert!(access.can_read && access.can_write);
        assert_eq!(access.relation, "teacher");
        let access = whiteboard_access(
            &roles(&["TEACHER"]),
            "t2",
            Some("t1"),
            None,
            Enrollment::NotEnrolled,
        );
        assert!(!access.can_read && !access.can_write);
        let access = whiteboard_access(
            &roles(&["TA"]),
            "a1",
            Some("t1"),
            Some("a1"),
            Enrollment::NotEnrolled,
        );
        assert!(access.can_write);
        assert_eq!(access.relation, "assistant");
        // Enrolled student reads only; enrollment without the
        // STUDENT role (or the role without enrollment) is none.
        let access = whiteboard_access(
            &roles(&["STUDENT"]),
            "s1",
            Some("t1"),
            None,
            Enrollment::Active,
        );
        assert!(access.can_read && !access.can_write);
        assert_eq!(access.relation, "student");
        let access = whiteboard_access(
            &roles(&["STUDENT"]),
            "s1",
            Some("t1"),
            None,
            Enrollment::NotEnrolled,
        );
        assert!(!access.can_read);
        let access = whiteboard_access(
            &roles(&["PARENT"]),
            "p1",
            Some("t1"),
            None,
            Enrollment::Active,
        );
        assert!(!access.can_read && !access.can_write);
    }

    #[test]
    fn version_check_refuses_stale_base_only() {
        assert!(version_accepted(None, 7));
        assert!(version_accepted(Some(0), 0));
        assert!(version_accepted(Some(7), 7));
        assert!(!version_accepted(Some(6), 7));
        assert!(!version_accepted(Some(1), 0));
    }

    #[test]
    fn title_keep_clear_set_and_cap() {
        assert_eq!(validate_title(None).unwrap(), TitleUpdate::Keep);
        assert_eq!(validate_title(Some("  ")).unwrap(), TitleUpdate::Clear);
        assert_eq!(
            validate_title(Some("  Sơ đồ  ")).unwrap(),
            TitleUpdate::Set("Sơ đồ".to_string())
        );
        assert!(validate_title(Some(&"x".repeat(201))).is_err());
    }

    #[test]
    fn scene_normalizes_colors_and_coordinates() {
        let normalized = validate_scene(&scene()).unwrap();
        assert_eq!(normalized.strokes[0].color, "#0f172a");
        assert_eq!(normalized.strokes[0].points[0], [10.0, 20.1]);
        assert_eq!(normalized.background, "#ffffff");
        // Empty board is valid (clearing the board saves it).
        assert!(validate_scene(&empty_scene()).is_ok());
    }

    #[test]
    fn scene_rejects_unknown_format_and_bad_strokes() {
        let mut bad = scene();
        bad.scene_type = "excalidraw".to_string();
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.version = 2;
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.width = 100;
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.background = "white".to_string();
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].tool = "rectangle".to_string();
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].color = "red".to_string();
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].width = 0.5;
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].points = vec![];
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].points = vec![[1600.1, 10.0]];
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].points = vec![[f64::NAN, 10.0]];
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes.push(stroke("s1"));
        assert!(validate_scene(&bad).is_err());
        let mut bad = scene();
        bad.strokes[0].id = "có dấu".to_string();
        assert!(validate_scene(&bad).is_err());
    }

    #[test]
    fn scene_caps_strokes_points_and_serialized_size() {
        let mut many = empty_scene();
        many.strokes = (0..=MAX_STROKES)
            .map(|i| stroke(&format!("s{i}")))
            .collect();
        assert!(validate_scene(&many).is_err());
        let mut dense = scene();
        dense.strokes[0].points = vec![[1.0, 1.0]; MAX_POINTS_PER_STROKE + 1];
        assert!(validate_scene(&dense).is_err());
        // 100k points pass the count caps but not the 1 MiB
        // serialized cap: the answer is the dedicated 413.
        let mut huge = empty_scene();
        huge.strokes = (0..20)
            .map(|i| WhiteboardStroke {
                points: vec![[1234.5, 876.5]; MAX_POINTS_PER_STROKE],
                ..stroke(&format!("s{i}"))
            })
            .collect();
        let error = validate_scene(&huge).unwrap_err();
        assert_eq!(error.code, "WHITEBOARD_SCENE_TOO_LARGE");
        assert_eq!(error.status, StatusCode::PAYLOAD_TOO_LARGE);
    }
}
