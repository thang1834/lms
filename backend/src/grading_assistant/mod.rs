//! Grading-assistant provider adapter (FR-AI-GRD-01).
//!
//! ADR-0011 settles a multi-provider AI adapter (Gemini,
//! Claude or a custom provider) for code-grading assistance,
//! but the provider choice, the monthly cost ceiling and
//! what student code may leave the system are still owner
//! decisions. Until they are made this module defines the
//! narrow contract the handlers depend on and ships one
//! implementation: [`LocalHeuristicProvider`], a deterministic
//! local analyser (length, structure, comment density,
//! rubric-keyword coverage, leftover debug/TODO/placeholder
//! markers). It calls no external API and sends no student
//! data anywhere; the same input always yields the same
//! draft, which keeps the review flow testable end to end.
//!
//! The input deliberately carries no student identity (no
//! name, email or user id): a future external provider must
//! receive only the assignment brief, the rubric and the
//! submitted content, per the data-minimisation rule in
//! `docs/03-backend-data/external-integrations.md` section 6.
//! Wiring a real provider later means implementing
//! [`GradingSuggestionProvider`] once (with its cost/rate
//! limits and usage logging) and adding its `provider` value
//! to migration `0043`; the draft/review workflow, the
//! permissions and the student visibility rules do not
//! change. Whatever the provider, its output is a draft for
//! a grader to approve, edit or reject -- never a score or
//! a message sent to the student on its own.

/// One rubric criterion handed to the provider.
#[derive(Clone, Debug)]
pub struct RubricCriterionInput {
    pub title: String,
    pub description: Option<String>,
    pub max_score: f64,
}

/// Everything a provider may see about one submission.
/// No student identity, by design (see the module docs).
#[derive(Clone, Debug)]
pub struct SuggestionInput {
    pub assignment_title: String,
    pub assignment_description: Option<String>,
    /// Assignment scale the suggested score is expressed on.
    pub max_score: f64,
    pub rubric: Vec<RubricCriterionInput>,
    pub content_text: Option<String>,
    pub content_url: Option<String>,
}

/// How much a finding should weigh on the grader's attention.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FindingSeverity {
    Info,
    Warning,
}

impl FindingSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
        }
    }
}

/// One structured observation about the submission. `code` is
/// stable for clients/tests; `message` is the Vietnamese
/// user-facing text shown to the grader.
#[derive(Clone, Debug)]
pub struct SuggestionFinding {
    pub code: &'static str,
    pub severity: FindingSeverity,
    pub message: String,
    /// 1-based line the finding points at, when it has one.
    pub line: Option<i32>,
}

/// The draft a provider proposes. `suggested_score` is `None`
/// when the provider cannot judge the content (for example a
/// link-only submission the local analyser cannot read) --
/// no number is invented.
#[derive(Clone, Debug)]
pub struct SuggestionDraft {
    pub suggested_score: Option<f64>,
    pub draft_feedback: String,
    pub findings: Vec<SuggestionFinding>,
}

/// Why a provider could not produce a draft. Handlers map
/// every variant to the same error envelope, so provider
/// details never reach clients.
#[derive(Debug)]
pub enum ProviderError {
    /// The provider is not configured for this deployment.
    NotConfigured,
    /// The provider call failed; details stay in server logs.
    Unavailable(String),
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => {
                write!(formatter, "grading suggestion provider is not configured")
            }
            Self::Unavailable(detail) => {
                write!(formatter, "grading suggestion provider failed: {detail}")
            }
        }
    }
}

impl std::error::Error for ProviderError {}

/// The provider contract handlers depend on. The local
/// analyser is synchronous and infallible; an external
/// provider implements the same shape behind its own
/// timeout/cost guard and reports failures as
/// [`ProviderError`] instead of blocking grading.
pub trait GradingSuggestionProvider: Send + Sync {
    /// Adapter name stamped on suggestion rows
    /// (`local-heuristic` today; a real AI provider adds its
    /// own value in a later migration).
    fn provider_name(&self) -> &'static str;
    /// Analyses one submission and returns the draft.
    fn suggest(&self, input: &SuggestionInput) -> Result<SuggestionDraft, ProviderError>;
}

/// The provider this deployment runs: always the local
/// heuristic analyser until the owner picks a real AI
/// provider, its cost ceiling and the data rules (ADR-0011).
pub fn default_provider() -> LocalHeuristicProvider {
    LocalHeuristicProvider
}

// ---------------------------------------------------------------------
// Local deterministic analyser
// ---------------------------------------------------------------------

/// Draft feedback cap, mirrored by the CHECK in migration
/// 0043; the text also fits the 2000-character feedback field
/// of plain grading so a grader can copy it verbatim.
const MAX_DRAFT_FEEDBACK_CHARS: usize = 2000;
/// Findings cap so one pathological submission cannot flood
/// the review panel.
const MAX_FINDINGS: usize = 30;
/// Lines longer than this count as hard to read.
const LONG_LINE_CHARS: usize = 120;

/// Deterministic local analyser: no model, no network, no
/// randomness. It scores observable signals only (substance,
/// structure, comments, rubric-keyword coverage) minus
/// hygiene penalties, and says so in the draft -- the grader
/// still reads the work and owns the official score.
pub struct LocalHeuristicProvider;

impl GradingSuggestionProvider for LocalHeuristicProvider {
    fn provider_name(&self) -> &'static str {
        "local-heuristic"
    }

    fn suggest(&self, input: &SuggestionInput) -> Result<SuggestionDraft, ProviderError> {
        Ok(analyse(input))
    }
}

/// Observable signals of one text submission.
struct Metrics {
    non_empty_lines: usize,
    comment_lines: usize,
    function_count: usize,
    debug_lines: Vec<i32>,
    todo_lines: Vec<i32>,
    placeholder_lines: Vec<i32>,
    long_lines: Vec<i32>,
    unbalanced_braces: bool,
}

fn is_comment_line(trimmed: &str) -> bool {
    trimmed.starts_with("//")
        || trimmed.starts_with('#')
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
        || trimmed.starts_with("<!--")
}

/// Function-definition heuristics across the languages the
/// center teaches (JS/TS, Python, Rust, Java/C#, Go). This is
/// a structure signal, not a parser.
fn is_function_line(trimmed: &str) -> bool {
    let starts = [
        "fn ",
        "pub fn ",
        "async fn ",
        "def ",
        "function ",
        "func ",
        "void ",
        "public ",
        "private ",
        "protected ",
        "static ",
    ];
    if starts.iter().any(|prefix| trimmed.starts_with(prefix)) && trimmed.contains('(') {
        return true;
    }
    // Arrow-function assignment: `const solve = (x) => {`.
    trimmed.contains("=>") && trimmed.contains('(')
}

fn is_debug_line(lower: &str) -> bool {
    lower.contains("console.log")
        || lower.contains("println!")
        || lower.contains("system.out.print")
        || lower.trim_start().starts_with("print(")
        || lower.contains("debugger;")
}

fn is_placeholder_line(trimmed: &str, lower: &str) -> bool {
    trimmed == "pass"
        || trimmed == "..."
        || lower.contains("notimplemented")
        || lower.contains("chưa làm")
        || lower.contains("chua lam")
}

fn measure(content: &str) -> Metrics {
    let mut metrics = Metrics {
        non_empty_lines: 0,
        comment_lines: 0,
        function_count: 0,
        debug_lines: Vec::new(),
        todo_lines: Vec::new(),
        placeholder_lines: Vec::new(),
        long_lines: Vec::new(),
        unbalanced_braces: false,
    };
    let mut brace_balance: i64 = 0;
    for (index, raw_line) in content.lines().enumerate() {
        let line_number = i32::try_from(index + 1).unwrap_or(i32::MAX);
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        metrics.non_empty_lines += 1;
        let lower = trimmed.to_lowercase();
        if is_comment_line(trimmed) {
            metrics.comment_lines += 1;
        }
        if is_function_line(trimmed) {
            metrics.function_count += 1;
        }
        if is_debug_line(&lower) {
            metrics.debug_lines.push(line_number);
        }
        if lower.contains("todo") || lower.contains("fixme") {
            metrics.todo_lines.push(line_number);
        }
        if is_placeholder_line(trimmed, &lower) {
            metrics.placeholder_lines.push(line_number);
        }
        if raw_line.chars().count() > LONG_LINE_CHARS {
            metrics.long_lines.push(line_number);
        }
        for ch in trimmed.chars() {
            match ch {
                '{' => brace_balance += 1,
                '}' => brace_balance -= 1,
                _ => {}
            }
        }
    }
    metrics.unbalanced_braces = brace_balance != 0;
    metrics
}

/// Keywords of one rubric criterion: words of at least four
/// characters from the title and description, lowercased,
/// deduplicated, minus a small Vietnamese/English stopword
/// list. Coverage is a presence signal for the grader, not a
/// correctness judgement.
fn criterion_keywords(criterion: &RubricCriterionInput) -> Vec<String> {
    const STOPWORDS: [&str; 24] = [
        "của", "và", "các", "cho", "với", "được", "trong", "theo", "tiêu", "chí", "điểm", "bài",
        "làm", "học", "viên", "sinh", "the", "and", "for", "with", "that", "this", "from", "code",
    ];
    let mut keywords: Vec<String> = Vec::new();
    let text = format!(
        "{} {}",
        criterion.title,
        criterion.description.as_deref().unwrap_or_default()
    );
    for word in text.split(|ch: char| !ch.is_alphanumeric()) {
        let word = word.to_lowercase();
        if word.chars().count() >= 4
            && !STOPWORDS.contains(&word.as_str())
            && !keywords.contains(&word)
        {
            keywords.push(word);
        }
    }
    keywords
}

/// Share of the criterion's keywords present in the content,
/// weighted by the criterion's max score across the rubric.
/// Criteria without usable keywords count as fully covered so
/// they never drag the estimate down on a wording accident.
fn rubric_coverage(input: &SuggestionInput, content_lower: &str) -> Option<f64> {
    if input.rubric.is_empty() {
        return None;
    }
    let mut weighted = 0.0;
    let mut total = 0.0;
    for criterion in &input.rubric {
        let keywords = criterion_keywords(criterion);
        let share = if keywords.is_empty() {
            1.0
        } else {
            let present = keywords
                .iter()
                .filter(|keyword| content_lower.contains(keyword.as_str()))
                .count();
            f64::from(u32::try_from(present).unwrap_or(u32::MAX))
                / f64::from(u32::try_from(keywords.len()).unwrap_or(u32::MAX))
        };
        weighted += share * criterion.max_score;
        total += criterion.max_score;
    }
    if total <= 0.0 {
        return None;
    }
    Some((weighted / total).clamp(0.0, 1.0))
}

fn round_two_decimals(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

/// The deterministic estimate: substance 35, structure 20,
/// comments 10 and rubric coverage 35 (when a rubric exists)
/// out of the reachable total, minus hygiene penalties.
/// Documented here and in the draft text so a grader can see
/// exactly what the number is -- and is not.
fn estimate_ratio(metrics: &Metrics, coverage: Option<f64>) -> f64 {
    let substance = match metrics.non_empty_lines {
        50.. => 35.0,
        25..=49 => 30.0,
        10..=24 => 22.0,
        4..=9 => 12.0,
        1..=3 => 5.0,
        0 => 0.0,
    };
    let structure = match metrics.function_count {
        3.. => 20.0,
        1..=2 => 14.0,
        0 if metrics.non_empty_lines >= 10 => 5.0,
        0 => 0.0,
    };
    let comment_share = if metrics.non_empty_lines == 0 {
        0.0
    } else {
        f64::from(u32::try_from(metrics.comment_lines).unwrap_or(u32::MAX))
            / f64::from(u32::try_from(metrics.non_empty_lines).unwrap_or(u32::MAX))
    };
    let comments = if comment_share >= 0.05 {
        10.0
    } else if metrics.comment_lines > 0 {
        6.0
    } else {
        0.0
    };
    let (rubric_points, reachable) = match coverage {
        Some(share) => (share * 35.0, 100.0),
        None => (0.0, 65.0),
    };
    let mut penalties = 0.0;
    if !metrics.debug_lines.is_empty() {
        penalties += 3.0;
    }
    if !metrics.todo_lines.is_empty() {
        penalties += 3.0;
    }
    if !metrics.long_lines.is_empty() {
        penalties += 2.0;
    }
    if metrics.unbalanced_braces {
        penalties += 5.0;
    }
    if !metrics.placeholder_lines.is_empty() {
        penalties += 5.0;
    }
    ((substance + structure + comments + rubric_points - penalties) / reachable).clamp(0.0, 1.0)
}

fn line_list(lines: &[i32]) -> String {
    lines
        .iter()
        .take(5)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn analyse(input: &SuggestionInput) -> SuggestionDraft {
    let content = input
        .content_text
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let Some(content) = content else {
        // Link-only (or empty) submission: the local analyser
        // cannot fetch the link -- and must not, since student
        // data stays inside the system -- so it proposes no
        // score and tells the grader to read the work.
        let message = if input.content_url.is_some() {
            "Bài nộp chỉ có liên kết; bộ phân tích cục bộ không đọc được nội dung bên ngoài nên chưa gợi ý điểm. Giáo viên mở liên kết để chấm trực tiếp."
        } else {
            "Bài nộp không có nội dung văn bản để phân tích; chưa gợi ý điểm."
        };
        return SuggestionDraft {
            suggested_score: None,
            draft_feedback: format!(
                "Nhận xét nháp (phân tích cục bộ, giáo viên duyệt trước khi gửi): {message}"
            ),
            findings: vec![SuggestionFinding {
                code: "LINK_ONLY_SUBMISSION",
                severity: FindingSeverity::Warning,
                message: message.to_string(),
                line: None,
            }],
        };
    };

    let metrics = measure(content);
    let content_lower = content.to_lowercase();
    let coverage = rubric_coverage(input, &content_lower);
    let ratio = estimate_ratio(&metrics, coverage);
    let suggested_score = Some(round_two_decimals(input.max_score * ratio));

    let mut strengths: Vec<String> = Vec::new();
    let mut improvements: Vec<String> = Vec::new();
    let mut findings: Vec<SuggestionFinding> = Vec::new();
    let push = |findings: &mut Vec<SuggestionFinding>,
                code: &'static str,
                severity: FindingSeverity,
                message: String,
                line: Option<i32>| {
        if findings.len() < MAX_FINDINGS {
            findings.push(SuggestionFinding {
                code,
                severity,
                message,
                line,
            });
        }
    };

    if metrics.non_empty_lines >= 25 {
        strengths.push(format!(
            "Bài làm có độ dài đáng kể ({} dòng nội dung).",
            metrics.non_empty_lines
        ));
        push(
            &mut findings,
            "SUBSTANTIAL_SUBMISSION",
            FindingSeverity::Info,
            format!("Bài nộp có {} dòng nội dung.", metrics.non_empty_lines),
            None,
        );
    } else if metrics.non_empty_lines < 4 {
        improvements.push(
            "Bài làm còn rất ngắn; hãy bổ sung phần triển khai và giải thích cách làm.".to_string(),
        );
        push(
            &mut findings,
            "SHORT_SUBMISSION",
            FindingSeverity::Warning,
            format!("Bài nộp chỉ có {} dòng nội dung.", metrics.non_empty_lines),
            None,
        );
    }
    if metrics.function_count >= 1 {
        strengths.push(format!(
            "Có chia hàm/chương trình con ({} hàm) nên cấu trúc dễ đọc.",
            metrics.function_count
        ));
        push(
            &mut findings,
            "STRUCTURE_PRESENT",
            FindingSeverity::Info,
            format!("Phát hiện {} hàm/chương trình con.", metrics.function_count),
            None,
        );
    } else if metrics.non_empty_lines >= 10 {
        improvements.push(
            "Chưa thấy chia hàm; tách các bước xử lý thành hàm riêng sẽ dễ kiểm tra và tái sử dụng hơn."
                .to_string(),
        );
        push(
            &mut findings,
            "NO_FUNCTIONS",
            FindingSeverity::Warning,
            "Không phát hiện hàm/chương trình con nào.".to_string(),
            None,
        );
    }
    if metrics.comment_lines > 0 {
        strengths.push(format!(
            "Có {} dòng chú thích giải thích cách làm.",
            metrics.comment_lines
        ));
    } else if metrics.non_empty_lines >= 10 {
        improvements.push(
            "Chưa có chú thích; thêm chú thích cho các đoạn xử lý chính để người đọc theo dõi được ý tưởng."
                .to_string(),
        );
        push(
            &mut findings,
            "NO_COMMENTS",
            FindingSeverity::Warning,
            "Không có dòng chú thích nào.".to_string(),
            None,
        );
    }
    if !metrics.debug_lines.is_empty() {
        improvements.push(format!(
            "Còn lệnh in gỡ lỗi ở dòng {}; hãy xoá trước khi nộp bản cuối.",
            line_list(&metrics.debug_lines)
        ));
        push(
            &mut findings,
            "DEBUG_OUTPUT_LEFT",
            FindingSeverity::Warning,
            format!(
                "Còn lệnh in gỡ lỗi ở dòng {}.",
                line_list(&metrics.debug_lines)
            ),
            metrics.debug_lines.first().copied(),
        );
    }
    if !metrics.todo_lines.is_empty() {
        improvements.push(format!(
            "Còn ghi chú TODO/FIXME ở dòng {}; phần việc đó có thể chưa hoàn thành.",
            line_list(&metrics.todo_lines)
        ));
        push(
            &mut findings,
            "TODO_LEFT",
            FindingSeverity::Warning,
            format!("Còn TODO/FIXME ở dòng {}.", line_list(&metrics.todo_lines)),
            metrics.todo_lines.first().copied(),
        );
    }
    if !metrics.placeholder_lines.is_empty() {
        improvements.push(format!(
            "Còn đoạn giữ chỗ/chưa triển khai ở dòng {}.",
            line_list(&metrics.placeholder_lines)
        ));
        push(
            &mut findings,
            "PLACEHOLDER_CODE",
            FindingSeverity::Warning,
            format!(
                "Còn đoạn giữ chỗ ở dòng {}.",
                line_list(&metrics.placeholder_lines)
            ),
            metrics.placeholder_lines.first().copied(),
        );
    }
    if metrics.unbalanced_braces {
        improvements.push(
            "Số dấu ngoặc nhọn mở/đóng chưa cân bằng; kiểm tra lại các khối lệnh.".to_string(),
        );
        push(
            &mut findings,
            "UNBALANCED_BRACES",
            FindingSeverity::Warning,
            "Dấu ngoặc nhọn mở/đóng không cân bằng.".to_string(),
            None,
        );
    }
    if !metrics.long_lines.is_empty() {
        improvements.push(format!(
            "Có dòng quá dài (trên {LONG_LINE_CHARS} ký tự) ở dòng {}; xuống dòng sẽ dễ đọc hơn.",
            line_list(&metrics.long_lines)
        ));
        push(
            &mut findings,
            "LONG_LINES",
            FindingSeverity::Warning,
            format!("Dòng quá dài ở dòng {}.", line_list(&metrics.long_lines)),
            metrics.long_lines.first().copied(),
        );
    }

    // Per-criterion keyword coverage, so the grader sees which
    // rubric parts the submission never mentions.
    let mut rubric_notes: Vec<String> = Vec::new();
    for criterion in &input.rubric {
        let keywords = criterion_keywords(criterion);
        if keywords.is_empty() {
            continue;
        }
        let missing: Vec<&String> = keywords
            .iter()
            .filter(|keyword| !content_lower.contains(keyword.as_str()))
            .collect();
        if missing.is_empty() {
            rubric_notes.push(format!(
                "Tiêu chí \"{}\" có nhắc tới các ý chính trong bài.",
                criterion.title
            ));
        } else {
            let missing_text = missing
                .iter()
                .take(5)
                .map(|keyword| keyword.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            rubric_notes.push(format!(
                "Tiêu chí \"{}\" chưa thấy nhắc tới: {missing_text}.",
                criterion.title
            ));
            push(
                &mut findings,
                "RUBRIC_KEYWORD_MISSING",
                FindingSeverity::Warning,
                format!(
                    "Tiêu chí \"{}\" chưa thấy từ khoá: {missing_text}.",
                    criterion.title
                ),
                None,
            );
        }
    }

    let mut draft =
        String::from("Nhận xét nháp (phân tích cục bộ, giáo viên duyệt/sửa trước khi gửi):\n");
    if !strengths.is_empty() {
        draft.push_str("Điểm làm tốt:\n");
        for item in &strengths {
            draft.push_str("- ");
            draft.push_str(item);
            draft.push('\n');
        }
    }
    if !improvements.is_empty() {
        draft.push_str("Cần cải thiện:\n");
        for item in &improvements {
            draft.push_str("- ");
            draft.push_str(item);
            draft.push('\n');
        }
    }
    if !rubric_notes.is_empty() {
        draft.push_str("Theo tiêu chí chấm:\n");
        for item in &rubric_notes {
            draft.push_str("- ");
            draft.push_str(item);
            draft.push('\n');
        }
    }
    if strengths.is_empty() && improvements.is_empty() && rubric_notes.is_empty() {
        draft.push_str(
            "Chưa phát hiện vấn đề rõ ràng từ các tín hiệu bề mặt; giáo viên đọc kỹ nội dung để chấm chính thức.\n",
        );
    }
    draft.push_str(
        "Lưu ý: gợi ý này chỉ dựa trên tín hiệu bề mặt (độ dài, cấu trúc, chú thích, từ khoá tiêu chí), chưa kiểm chứng tính đúng đắn của bài làm.",
    );
    if draft.chars().count() > MAX_DRAFT_FEEDBACK_CHARS {
        draft = draft.chars().take(MAX_DRAFT_FEEDBACK_CHARS).collect();
    }

    SuggestionDraft {
        suggested_score,
        draft_feedback: draft,
        findings,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        analyse, criterion_keywords, default_provider, GradingSuggestionProvider,
        RubricCriterionInput, SuggestionInput,
    };

    fn input(content: Option<&str>, rubric: Vec<RubricCriterionInput>) -> SuggestionInput {
        SuggestionInput {
            assignment_title: "Bài tập vòng lặp".to_string(),
            assignment_description: None,
            max_score: 10.0,
            rubric,
            content_text: content.map(ToString::to_string),
            content_url: None,
        }
    }

    fn good_code() -> String {
        use std::fmt::Write as _;
        let mut code = String::from(
            "// Tính tổng các số chẵn\nfn tong_chan(n: i32) -> i32 {\n    let mut tong = 0;\n",
        );
        for index in 0..24 {
            let _ = writeln!(code, "    tong += {index}; // cộng dồn bước {index}");
        }
        code.push_str("    tong\n}\nfn main() {\n    let ket_qua = tong_chan(10);\n}\n");
        code
    }

    #[test]
    fn provider_is_the_local_heuristic() {
        assert_eq!(default_provider().provider_name(), "local-heuristic");
    }

    #[test]
    fn analysis_is_deterministic() {
        let first = analyse(&input(Some(&good_code()), Vec::new()));
        let second = analyse(&input(Some(&good_code()), Vec::new()));
        assert_eq!(first.suggested_score, second.suggested_score);
        assert_eq!(first.draft_feedback, second.draft_feedback);
        assert_eq!(first.findings.len(), second.findings.len());
    }

    #[test]
    fn structured_commented_code_scores_above_a_stub() {
        let good = analyse(&input(Some(&good_code()), Vec::new()));
        let stub = analyse(&input(Some("pass\n# TODO làm sau\n"), Vec::new()));
        let good_score = good.suggested_score.expect("text scores");
        let stub_score = stub.suggested_score.expect("text scores");
        assert!(good_score > stub_score, "{good_score} > {stub_score}");
        assert!((0.0..=10.0).contains(&good_score));
        assert!(stub
            .findings
            .iter()
            .any(|finding| finding.code == "PLACEHOLDER_CODE"));
        assert!(stub
            .findings
            .iter()
            .any(|finding| finding.code == "TODO_LEFT"));
    }

    #[test]
    fn link_only_submission_gets_no_invented_score() {
        let mut link_only = input(None, Vec::new());
        link_only.content_url = Some("https://example.invalid/repo".to_string());
        let draft = analyse(&link_only);
        assert_eq!(draft.suggested_score, None);
        assert_eq!(draft.findings.len(), 1);
        assert_eq!(draft.findings[0].code, "LINK_ONLY_SUBMISSION");
    }

    #[test]
    fn rubric_keyword_coverage_moves_the_estimate() {
        let rubric = vec![RubricCriterionInput {
            title: "Xử lý vòng lặp và mảng".to_string(),
            description: Some("Dùng vòng lặp duyệt mảng, tính tổng".to_string()),
            max_score: 10.0,
        }];
        let covered = analyse(&input(
            Some("// vòng lặp duyệt mảng\nfn tinh_tong(mang: &[i32]) -> i32 {\n    let mut tong = 0;\n    tong\n}\n"),
            rubric.clone(),
        ));
        let missing = analyse(&input(
            Some("// bài làm\nfn tinh() -> i32 {\n    let x = 1;\n    x\n}\n"),
            rubric,
        ));
        assert!(covered.suggested_score.expect("score") > missing.suggested_score.expect("score"));
        assert!(missing
            .findings
            .iter()
            .any(|finding| finding.code == "RUBRIC_KEYWORD_MISSING"));
    }

    #[test]
    fn hygiene_problems_are_reported_with_lines() {
        let draft = analyse(&input(
            Some("fn main() {\n    console.log(\"debug\");\n    if true {\n}\n"),
            Vec::new(),
        ));
        let debug = draft
            .findings
            .iter()
            .find(|finding| finding.code == "DEBUG_OUTPUT_LEFT")
            .expect("debug finding");
        assert_eq!(debug.line, Some(2));
        assert!(draft
            .findings
            .iter()
            .any(|finding| finding.code == "UNBALANCED_BRACES"));
    }

    #[test]
    fn keywords_skip_stopwords_and_short_words() {
        let keywords = criterion_keywords(&RubricCriterionInput {
            title: "Tiêu chí của bài: vòng lặp".to_string(),
            description: None,
            max_score: 5.0,
        });
        assert!(keywords.contains(&"vòng".to_string()));
        assert!(!keywords.contains(&"của".to_string()));
        assert!(!keywords.contains(&"tiêu".to_string()));
    }

    #[test]
    fn draft_feedback_fits_the_feedback_field() {
        let draft = analyse(&input(Some(&good_code()), Vec::new()));
        assert!(draft.draft_feedback.chars().count() <= 2000);
        assert!(draft.draft_feedback.contains("giáo viên duyệt"));
    }
}
