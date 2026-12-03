//! Non-executing `tree-sitter-python` CST analyzer, dual-provenance joiner,
//! and Option-A editability classifier for Fullmag Python authoring scripts.
//!
//! Per ADR 0091, this crate NEVER executes Python code and NEVER lowers user
//! scripts into `ProblemIR`. It operates purely on concrete syntax trees for
//! sub-2ms editor analysis, cursor-aware command inspection, Option-A custom-code
//! protection, and format-preserving surgical edits.

pub mod analyze;
pub mod anchors;
mod cursor;
mod format;
pub mod option_a;
pub mod patch;
pub mod provenance_join;
pub mod safe_delete;
pub mod schema;

use serde::{Deserialize, Serialize};

pub use analyze::{analyze_script, analyze_script_with_path, IncrementalCstSession};
pub use anchors::{
    format_fragment_at_anchor, resolve_insertion_anchor, try_resolve_insertion_anchor, AnchorKind,
    InsertionAnchor,
};
pub use patch::{
    apply_text_edits, compute_surgical_patch, compute_surgical_patch_with_schema,
    ConstEditStrategy, DomainFragmentProvider, NoopFragmentProvider, PatchMode, RebaseConflict,
    ScenePatchOp, SurgicalPatchResult, TextEdit, UnpatchableItem, MU0_SI,
};
pub use provenance_join::{extract_static_bindings, join_provenance, join_provenance_for_file};
pub use safe_delete::{
    scan_delete_references, DeleteImpactPreview, DeleteReferenceHit, DeleteReferenceSurface,
};
pub use schema::{
    AttributeSpec, CommandSpec, DslSchema, EnumSpec, ParamGroupSpec, ParamSpec,
    QuantitySchemaEntry,
};

/// Half-open UTF-8 byte range `[start, end)` within a Python script source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ByteRange {
    pub start: usize,
    pub end: usize,
}

impl ByteRange {
    pub const fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }

    pub const fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub const fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// Returns true if `byte` lies within `[start, end)` (or equals `start` when empty).
    pub const fn contains(&self, byte: usize) -> bool {
        if self.is_empty() {
            byte == self.start
        } else {
            byte >= self.start && byte < self.end
        }
    }

    /// Returns true if `byte` lies within `[start, end]` inclusive of both endpoints.
    pub const fn contains_inclusive(&self, byte: usize) -> bool {
        byte >= self.start && byte <= self.end
    }

    /// Returns true if two non-empty byte ranges share at least one byte, or if
    /// an empty range lies strictly inside a non-empty range.
    pub const fn overlaps(&self, other: &Self) -> bool {
        if self.is_empty() && other.is_empty() {
            self.start == other.start
        } else if self.is_empty() {
            self.start > other.start && self.start < other.end
        } else if other.is_empty() {
            other.start > self.start && other.start < self.end
        } else {
            self.start < other.end && other.start < self.end
        }
    }

    /// Safely slices `source` if both endpoints are in bounds and on UTF-8 char boundaries.
    pub fn slice<'a>(&self, source: &'a str) -> Option<&'a str> {
        if self.start <= self.end
            && self.end <= source.len()
            && source.is_char_boundary(self.start)
            && source.is_char_boundary(self.end)
        {
            Some(&source[self.start..self.end])
        } else {
            None
        }
    }
}

/// 1-based line and 1-based UTF-8 byte column within a Python script source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct LineCol {
    pub line: usize,
    pub column: usize,
}

impl LineCol {
    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }

    pub fn from_point(point: tree_sitter::Point) -> Self {
        Self {
            line: point.row + 1,
            column: point.column + 1,
        }
    }
}

/// Option-A editability classification protecting custom user Python code from
/// silent overwriting during surgical UI -> script synchronization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EditabilityClass {
    /// Plain scalar, boolean, string, None, or literal tuple/list directly editable in place.
    Literal,
    /// Numeric literal scaled by a unit multiplier (e.g. `20 * NM`, `NM * 20`, `10 * fm.units.nm`).
    UnitScaledLiteral {
        factor_symbol: String,
        scale_si: f64,
    },
    /// Reference to a single editable top-level constant (e.g. `MS_PY = 800e3`).
    /// UI presents an explicit choice: edit the definition (affecting `usage_count` sites)
    /// vs override locally.
    SingleConstRef {
        symbol: String,
        def_span: ByteRange,
        usage_count: usize,
    },
    /// Computed expression (e.g. `0.89 / MU0`, f-string interpolation, helper arithmetic).
    ComplexExpr,
    /// Environment-variable read (e.g. `os.environ.get(...)`, `os.getenv(...)`, `os.environ[...]`).
    EnvRead,
    /// Dictionary or sequence subscript lookup (e.g. `body_mesh["maximum_element_size"]`).
    DictLookup,
    /// Value authored inside a `for`/`while` loop or comprehension.
    LoopGenerated,
    /// Value supplied via `**kwargs` dictionary unpacking (e.g. `**core_relaxation["params"]`).
    UnpackedKwargs,
    /// Value bound inside a conditional branch (`if`/`elif`/`else`/`match` or ternary).
    BranchBound,
    /// Value authored inside a user helper function (`def make_ring(...)`) or lambda.
    HelperIndirected,
    /// Runtime binding that could not be mapped onto a concrete CST value span.
    Unmapped,
}

impl EditabilityClass {
    /// Returns true if surgical in-place UI editing is directly permitted without
    /// breaking custom user expressions or requiring an explicit override prompt.
    pub fn is_directly_patchable(&self) -> bool {
        matches!(self, Self::Literal | Self::UnitScaledLiteral { .. })
    }

    /// Returns true if Option A protects this site from silent UI mutation.
    pub fn is_protected(&self) -> bool {
        !self.is_directly_patchable()
    }
}

/// Five Dynamic Command Inspector contexts resolved from cursor position in the script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CursorContextKind {
    Command,
    Incomplete,
    Constant,
    Cell,
    Document,
}

/// One parsed positional, keyword, or `**kwargs` argument inside a DSL call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ParsedCallArg {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positional_index: Option<usize>,
    pub span: ByteRange,
    pub value_span: ByteRange,
    pub value_text: String,
    pub is_kwargs_splat: bool,
    pub editability: EditabilityClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluated_value: Option<serde_json::Value>,
}

/// Resolved inspector context at the current cursor byte offset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct CursorContext {
    pub kind: CursorContextKind,
    pub cursor_byte: usize,
    pub position: LineCol,
    pub span: ByteRange,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_param: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parsed_args: Vec<ParsedCallArg>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub const_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editability: Option<EditabilityClass>,
}

/// A Jupyter / VS Code `# %%` percent-cell section discovered in the script.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct CellSection {
    pub index: usize,
    pub title: String,
    pub header_span: ByteRange,
    pub body_span: ByteRange,
    pub start_line: usize,
    pub end_line: usize,
    pub command_count: usize,
}

/// A top-level constant assignment with its definition span and cross-file usage count.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ConstDefinition {
    pub name: String,
    pub def_span: ByteRange,
    pub name_span: ByteRange,
    pub value_span: ByteRange,
    pub line: usize,
    pub value_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub numeric_value_si: Option<f64>,
    pub value_editability: EditabilityClass,
    pub usage_spans: Vec<ByteRange>,
    pub usage_count: usize,
}

/// Diagnostic severity level for static CST diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// A non-executing syntax or static-analysis diagnostic extracted from the CST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ScriptDiagnostic {
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
    pub span: ByteRange,
    pub start: LineCol,
    pub end: LineCol,
}

/// A parsed DSL call or handle attribute assignment surfaced for Outline & gutter markers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ParsedCommand {
    pub callee: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle_var: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribute_name: Option<String>,
    pub span: ByteRange,
    pub start: LineCol,
    pub end: LineCol,
    pub func_end_line: usize,
    pub is_incomplete: bool,
    pub has_kwargs_splat: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<ParsedCallArg>,
    pub editability: EditabilityClass,
}

/// Dual-provenance binding linking a `(scope, entity_id, field_path)` scene parameter
/// to its concrete CST span and Option-A editability class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ScriptEntityBinding {
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    pub field_path: String,
    pub span: ByteRange,
    pub value_span: ByteRange,
    pub editability: EditabilityClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluated_value: Option<serde_json::Value>,
    /// 0-based execution order index when confirmed by a Python `runtime_trace`
    /// record (`Some(idx)` = runtime-confirmed; `None` = static CST only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_trace_index: Option<usize>,
}

/// Python runtime call-stack classification produced by `fullmag.runtime.provenance`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStackClass {
    #[default]
    DirectModule,
    DirectBuild,
    HelperIndirected,
    LoopOrComprehension,
}

/// One user stack frame from Python `CallSiteRecord.user_stack`.
///
/// Accepts both Python's JSON tuple representation `["file.py", 42, "func"]`
/// and structured objects `{"file": "file.py", "lineno": 42, "function": "func"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct StackFrameRef {
    pub file: String,
    pub lineno: usize,
    pub function: String,
}

impl StackFrameRef {
    pub fn new(file: impl Into<String>, lineno: usize, function: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            lineno,
            function: function.into(),
        }
    }
}

impl<'de> Deserialize<'de> for StackFrameRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Tuple(String, usize, String),
            Object {
                file: String,
                lineno: usize,
                function: String,
            },
        }

        match Wire::deserialize(deserializer)? {
            Wire::Tuple(file, lineno, function) => Ok(Self {
                file,
                lineno,
                function,
            }),
            Wire::Object {
                file,
                lineno,
                function,
            } => Ok(Self {
                file,
                lineno,
                function,
            }),
        }
    }
}

/// Runtime call-site provenance event emitted by `fullmag.runtime.provenance`
/// (`export-scene-document --with-provenance`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct RuntimeCallSite {
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_id: Option<String>,
    pub field_path: String,
    #[serde(default)]
    pub file: String,
    pub f_lineno: usize,
    pub callee_name: String,
    #[serde(default)]
    pub line_ordinal: usize,
    #[serde(default)]
    pub stack_class: RuntimeStackClass,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_stack: Vec<StackFrameRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evaluated_value: Option<serde_json::Value>,
}

/// Line ending style detected from the script source.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }
}

/// String quotation preference detected from non-docstring string literals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum QuoteStyle {
    #[default]
    Double,
    Single,
}

impl QuoteStyle {
    pub const fn as_char(self) -> char {
        match self {
            Self::Double => '"',
            Self::Single => '\'',
        }
    }
}

/// Formatting and naming conventions detected from the script for lossless patching
/// and aligned `StatementIR` fragment rendering (`StyleHints`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct DetectedStyle {
    pub line_ending: LineEnding,
    pub quote_style: QuoteStyle,
    pub indent_width: usize,
    pub uses_tabs: bool,
    pub trailing_comma: bool,
    pub fm_alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub study_var: Option<String>,
    pub has_bom: bool,
}

impl Default for DetectedStyle {
    fn default() -> Self {
        Self {
            line_ending: LineEnding::Lf,
            quote_style: QuoteStyle::Double,
            indent_width: 4,
            uses_tabs: false,
            trailing_comma: true,
            fm_alias: "fm".to_string(),
            study_var: None,
            has_bom: false,
        }
    }
}

impl DetectedStyle {
    /// Returns the single-level indentation string compatible with Python `StyleHints.indent`.
    pub fn indent_unit(&self) -> String {
        if self.uses_tabs {
            "\t".to_string()
        } else {
            " ".repeat(self.indent_width.max(1))
        }
    }
}

/// Top-level Fullmag Python authoring surface detected in the script.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum ScriptSurface {
    #[default]
    StudyBuilder,
    FlatModule,
    DefBuild,
}

impl ScriptSurface {
    /// Returns the `SurfaceKind` identifier expected by `fullmag.runtime.script_builder.render`.
    pub const fn as_statement_ir_str(self) -> &'static str {
        match self {
            Self::StudyBuilder => "study",
            Self::FlatModule => "flat",
            Self::DefBuild => "build_fn",
        }
    }
}

/// Complete non-executing CST analysis output returned by [`analyze_script`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ScriptAnalysis {
    pub surface: ScriptSurface,
    pub style: DetectedStyle,
    pub cells: Vec<CellSection>,
    pub constants: Vec<ConstDefinition>,
    pub commands: Vec<ParsedCommand>,
    pub diagnostics: Vec<ScriptDiagnostic>,
    pub bindings: Vec<ScriptEntityBinding>,
    pub cursor_context: CursorContext,
    pub has_syntax_errors: bool,
    pub line_count: usize,
}
