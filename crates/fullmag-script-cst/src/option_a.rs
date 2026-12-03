//! Option-A editability classification for Python CST expressions.
//!
//! Classifies any Python expression and enclosing control-flow context into one
//! of the 11 canonical [`EditabilityClass`] variants defined in ADR 0091.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;
use tree_sitter::Node;

use crate::{ByteRange, EditabilityClass, RuntimeStackClass};

/// Control-flow enclosure context at a CST node.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScopeContext {
    pub in_loop: bool,
    pub in_branch: bool,
    pub in_helper: bool,
}

/// Summary of one module-level constant used by the Option-A classifier.
#[derive(Debug, Clone, PartialEq)]
pub struct ConstSymbolInfo {
    pub name: String,
    pub def_span: ByteRange,
    pub value_span: ByteRange,
    pub usage_count: usize,
    pub numeric_value_si: Option<f64>,
    pub value_editability: EditabilityClass,
}

/// One handle-variable ownership interval in source byte order so sequential
/// reassignments (`m = study.geometry(..., name="A"); ...; m = study.geometry(..., name="B")`)
/// bind each statement strictly to the active entity at that offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandleEpoch {
    pub var_name: String,
    pub entity_id: String,
    pub decl_span: ByteRange,
    pub start_byte: usize,
    pub end_byte: usize,
}

/// Static symbol table built during the single-pass CST walk.
#[derive(Debug, Clone, Default)]
pub struct SymbolTable {
    pub fm_alias: String,
    pub study_var: Option<String>,
    /// Top-level single-assignment non-handle constants.
    pub constants: BTreeMap<String, ConstSymbolInfo>,
    /// Unit multipliers explicitly imported via `from fullmag[.units|.constants] import ...`.
    pub imported_units: BTreeMap<String, f64>,
    /// Module aliases explicitly proven to refer to `fullmag` (e.g. `import fullmag as fm`).
    pub imported_fullmag_aliases: BTreeSet<String>,
    /// Module aliases explicitly proven to refer to `fullmag.units` or `fullmag.constants`.
    pub imported_units_aliases: BTreeSet<String>,
    /// Symbols assigned inside `if`/`elif`/`else`/`match` branches.
    pub branch_bound_symbols: BTreeSet<String>,
    /// Symbols reassigned multiple times at module scope.
    pub reassigned_symbols: BTreeSet<String>,
    /// Symbols assigned inside loops.
    pub loop_bound_symbols: BTreeSet<String>,
    /// Handle variable -> latest inferred static `entity_id` (e.g. `"layer"` -> `"permalloy_layer"`).
    pub handle_entities: BTreeMap<String, String>,
    /// Position-aware handle ownership timeline for sequential reassignments.
    pub handle_epochs: Vec<HandleEpoch>,
    /// O(1) index from handle variable name -> indices into `handle_epochs`.
    pub handle_epochs_by_var: HashMap<String, Vec<usize>>,
    /// Stage builder variable -> inferred static scope (e.g. `"s1"` -> `"stage:relax_1"`).
    pub stage_handles: BTreeMap<String, String>,
}

impl SymbolTable {
    /// Appends a handle epoch and updates the O(1) variable lookup index.
    pub fn push_handle_epoch(&mut self, epoch: HandleEpoch) {
        let idx = self.handle_epochs.len();
        let var_name = epoch.var_name.clone();
        self.handle_epochs.push(epoch);
        self.handle_epochs_by_var
            .entry(var_name)
            .or_default()
            .push(idx);
    }

    /// Closes the latest open handle epoch for `var_name` at `end_byte` in O(1).
    pub fn close_open_handle_epoch(&mut self, var_name: &str, end_byte: usize) {
        if let Some(indices) = self.handle_epochs_by_var.get(var_name) {
            for &idx in indices.iter().rev() {
                if self.handle_epochs[idx].end_byte == usize::MAX {
                    self.handle_epochs[idx].end_byte = end_byte;
                    break;
                }
            }
        }
    }

    /// Resolves which `entity_id` a handle variable `var_name` owns at `byte_offset`.
    /// Respects sequential reassignments (`m = study.geometry(..., name="a") ... m = study.geometry(..., name="b")`).
    pub fn resolve_handle_entity(&self, var_name: &str, byte_offset: usize) -> Option<&str> {
        if let Some(indices) = self.handle_epochs_by_var.get(var_name) {
            for &idx in indices {
                let epoch = &self.handle_epochs[idx];
                if byte_offset >= epoch.start_byte && byte_offset < epoch.end_byte {
                    return Some(epoch.entity_id.as_str());
                }
            }
            return None;
        }
        // Fallback ONLY when callers populated `handle_epochs` directly without the index.
        if self.handle_epochs_by_var.is_empty() && !self.handle_epochs.is_empty() {
            let mut saw_var = false;
            for epoch in &self.handle_epochs {
                if epoch.var_name == var_name {
                    saw_var = true;
                    if byte_offset >= epoch.start_byte && byte_offset < epoch.end_byte {
                        return Some(epoch.entity_id.as_str());
                    }
                }
            }
            if saw_var {
                return None;
            }
        }
        self.handle_entities.get(var_name).map(String::as_str)
    }
}

/// Canonical SI scale factors exported by `packages/fullmag-py/src/fullmag/units.py`.
pub const FULLMAG_UNITS_SI: &[(&str, f64)] = &[
    ("nm", 1e-9),
    ("um", 1e-6),
    ("mm", 1e-3),
    ("mT", 1e-3),
    ("T", 1.0),
    ("GHz", 1e9),
    ("MHz", 1e6),
    ("ns", 1e-9),
    ("ps", 1e-12),
];

/// Common uppercase/SI unit multiplier conventions used in Fullmag scripts
/// (e.g. `NM = 1e-9`, `UM = 1e-6`, `NS = 1e-9`, `MT = 1e-3`, `GHZ = 1e9`).
/// Note: `MS` / `Ms` is deliberately excluded because `MS` denotes saturation
/// magnetization `Ms`, not milliseconds.
const WELL_KNOWN_UNIT_MULTIPLIERS: &[(&str, f64)] = &[
    ("nm", 1e-9),
    ("NM", 1e-9),
    ("um", 1e-6),
    ("UM", 1e-6),
    ("mm", 1e-3),
    ("MM", 1e-3),
    ("cm", 1e-2),
    ("CM", 1e-2),
    ("ns", 1e-9),
    ("NS", 1e-9),
    ("ps", 1e-12),
    ("PS", 1e-12),
    ("fs", 1e-15),
    ("FS", 1e-15),
    ("us", 1e-6),
    ("US", 1e-6),
    ("mT", 1e-3),
    ("MT", 1e-3),
    ("uT", 1e-6),
    ("UT", 1e-6),
    ("T", 1.0),
    ("GHz", 1e9),
    ("GHZ", 1e9),
    ("MHz", 1e6),
    ("MHZ", 1e6),
    ("kHz", 1e3),
    ("KHZ", 1e3),
    ("Hz", 1.0),
    ("HZ", 1.0),
];

/// Look up a canonical `fullmag.units` multiplier by attribute name.
pub fn lookup_fullmag_unit(name: &str) -> Option<f64> {
    FULLMAG_UNITS_SI
        .iter()
        .find(|&&(k, _)| k == name)
        .map(|&(_, v)| v)
}

/// Look up whether a bare identifier is a recognized unit multiplier name.
pub fn lookup_known_unit_name(name: &str) -> Option<f64> {
    WELL_KNOWN_UNIT_MULTIPLIERS
        .iter()
        .find(|&&(k, _)| k == name)
        .map(|&(_, v)| v)
}

/// Parses a Python numeric literal (supporting `_` separators, scientific notation,
/// leading unary signs, and `0x`/`0o`/`0b` integer literals).
pub fn parse_python_number(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let (neg, rest) = if let Some(s) = trimmed.strip_prefix('-') {
        (true, s.trim_start())
    } else if let Some(s) = trimmed.strip_prefix('+') {
        (false, s.trim_start())
    } else {
        (false, trimmed)
    };

    if rest.is_empty() {
        return None;
    }

    let cleaned: String = rest.chars().filter(|&c| c != '_').collect();
    if cleaned.is_empty() {
        return None;
    }

    let value = if let Some(hex) = cleaned
        .strip_prefix("0x")
        .or_else(|| cleaned.strip_prefix("0X"))
    {
        i64::from_str_radix(hex, 16).ok()? as f64
    } else if let Some(oct) = cleaned
        .strip_prefix("0o")
        .or_else(|| cleaned.strip_prefix("0O"))
    {
        i64::from_str_radix(oct, 8).ok()? as f64
    } else if let Some(bin) = cleaned
        .strip_prefix("0b")
        .or_else(|| cleaned.strip_prefix("0B"))
    {
        i64::from_str_radix(bin, 2).ok()? as f64
    } else {
        cleaned.parse::<f64>().ok()?
    };

    if !value.is_finite() {
        return None;
    }
    Some(if neg { -value } else { value })
}

/// Extracts the unquoted string content of a non-interpolated Python string node.
/// Returns `None` for f-strings containing `{...}` interpolations or byte strings.
pub fn parse_python_string_node(node: Node<'_>, source: &str) -> Option<String> {
    match node.kind() {
        "string" => {
            if contains_kind(node, "interpolation") {
                return None;
            }
            let text = node_text(node, source);
            unquote_python_string(text)
        }
        "concatenated_string" => {
            if contains_kind(node, "interpolation") {
                return None;
            }
            let mut combined = String::new();
            let mut cursor = node.walk();
            let mut any = false;
            for child in node.named_children(&mut cursor) {
                if child.kind() == "string" {
                    combined.push_str(&parse_python_string_node(child, source)?);
                    any = true;
                }
            }
            any.then_some(combined)
        }
        _ => None,
    }
}

fn unquote_python_string(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut prefix_end = 0usize;
    let mut is_raw = false;
    while prefix_end < bytes.len() && bytes[prefix_end].is_ascii_alphabetic() {
        let ch = bytes[prefix_end].to_ascii_lowercase();
        match ch {
            b'r' => is_raw = true,
            b'u' | b'f' => {}
            b'b' => return None,
            _ => return None,
        }
        prefix_end += 1;
    }

    let body = &raw[prefix_end..];
    let inner = if let Some(s) = body
        .strip_prefix("\"\"\"")
        .and_then(|s| s.strip_suffix("\"\"\""))
    {
        s
    } else if let Some(s) = body.strip_prefix("'''").and_then(|s| s.strip_suffix("'''")) {
        s
    } else if let Some(s) = body.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        s
    } else if let Some(s) = body.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        s
    } else {
        return None;
    };

    if is_raw {
        return Some(inner.to_string());
    }

    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('\\') => out.push('\\'),
                Some('\'') => out.push('\''),
                Some('"') => out.push('"'),
                Some('\n') => {}
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Classifies a Python CST expression node into one of the 11 [`EditabilityClass`]
/// variants, taking both enclosing control-flow [`ScopeContext`] and optional
/// runtime [`RuntimeStackClass`] into account.
pub fn classify_expression(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
    scope: ScopeContext,
    runtime_stack: Option<RuntimeStackClass>,
) -> EditabilityClass {
    let expr = unwrap_parens(node);

    // 1. Dictionary splat (`**kwargs`) is always `UnpackedKwargs`.
    if expr.kind() == "dictionary_splat" {
        return EditabilityClass::UnpackedKwargs;
    }

    // 2. Runtime or static loop / comprehension context.
    if scope.in_loop
        || matches!(runtime_stack, Some(RuntimeStackClass::LoopOrComprehension))
        || matches!(
            expr.kind(),
            "list_comprehension"
                | "dictionary_comprehension"
                | "set_comprehension"
                | "generator_expression"
        )
    {
        return EditabilityClass::LoopGenerated;
    }

    // 3. Runtime or static helper-function indirection (excludes `def build()`).
    if scope.in_helper
        || matches!(runtime_stack, Some(RuntimeStackClass::HelperIndirected))
        || expr.kind() == "lambda"
    {
        return EditabilityClass::HelperIndirected;
    }

    // 4. Conditional branch enclosure or inline ternary (`a if cond else b`).
    if scope.in_branch || expr.kind() == "conditional_expression" {
        return EditabilityClass::BranchBound;
    }

    // Fast path for atomic scalar literals (cannot contain env reads or dict lookups).
    match expr.kind() {
        "integer" | "float" | "true" | "false" | "none" => return EditabilityClass::Literal,
        "identifier" => return classify_identifier(expr, source, symbols),
        _ => {}
    }

    // 5. Environment-variable read anywhere in the expression (e.g. `int(os.environ.get(...))`).
    if contains_env_read(expr, source) {
        return EditabilityClass::EnvRead;
    }

    // 6. Direct dictionary/sequence lookup (`d["key"]`, `arr[0]`, `d.get("k")`).
    if is_dict_lookup(expr, source) {
        return EditabilityClass::DictLookup;
    }

    // 7. Plain literal (signed number, non-interpolated string, literal tuple/list).
    if is_plain_literal(expr, source) {
        return EditabilityClass::Literal;
    }

    // 8. Unit-scaled literal (`20 * NM`, `NM * 20`, `-20 * NM`, `10 * fm.units.nm`,
    //    or homogeneous unit-scaled tuple `(2000 * NM, 600 * NM, 1.6 * NM)`).
    if let Some((factor_symbol, scale_si)) = extract_unit_scaled_literal(expr, source, symbols) {
        return EditabilityClass::UnitScaledLiteral {
            factor_symbol,
            scale_si,
        };
    }

    // 9. Everything else (arithmetic like `0.89 / MU0`, f-strings, calls, mixed containers).
    EditabilityClass::ComplexExpr
}

fn classify_identifier(expr: Node<'_>, source: &str, symbols: &SymbolTable) -> EditabilityClass {
    let sym = node_text(expr, source);
    if symbols.loop_bound_symbols.contains(sym) {
        return EditabilityClass::LoopGenerated;
    }
    if symbols.branch_bound_symbols.contains(sym) {
        return EditabilityClass::BranchBound;
    }
    if symbols.reassigned_symbols.contains(sym) {
        return EditabilityClass::ComplexExpr;
    }
    if let Some(info) = symbols.constants.get(sym) {
        return match &info.value_editability {
            EditabilityClass::Literal | EditabilityClass::UnitScaledLiteral { .. } => {
                EditabilityClass::SingleConstRef {
                    symbol: info.name.clone(),
                    def_span: info.def_span,
                    usage_count: info.usage_count,
                }
            }
            EditabilityClass::EnvRead => EditabilityClass::EnvRead,
            EditabilityClass::DictLookup => EditabilityClass::DictLookup,
            EditabilityClass::BranchBound => EditabilityClass::BranchBound,
            EditabilityClass::LoopGenerated => EditabilityClass::LoopGenerated,
            EditabilityClass::HelperIndirected => EditabilityClass::HelperIndirected,
            _ => EditabilityClass::ComplexExpr,
        };
    }
    // Unresolved non-literal identifier (e.g. parameter, imported object, external symbol).
    EditabilityClass::ComplexExpr
}

/// Combined single-pass classification + static evaluation for hot CST argument walks.
pub(crate) fn classify_and_eval_expression(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
    scope: ScopeContext,
) -> (EditabilityClass, Option<Value>) {
    let expr = unwrap_parens(node);
    let context_protected = scope.in_loop || scope.in_helper || scope.in_branch;

    if !context_protected {
        match expr.kind() {
            "integer" => {
                let raw = node_text(expr, source).trim();
                let val = if !raw.contains('_') {
                    raw.parse::<i64>()
                        .ok()
                        .map(Value::from)
                        .or_else(|| parse_python_number(raw).and_then(json_f64))
                } else {
                    let cleaned: String = raw.chars().filter(|&c| c != '_').collect();
                    cleaned
                        .parse::<i64>()
                        .ok()
                        .map(Value::from)
                        .or_else(|| parse_python_number(raw).and_then(json_f64))
                };
                return (EditabilityClass::Literal, val);
            }
            "float" => {
                let val = parse_python_number(node_text(expr, source)).and_then(json_f64);
                return (EditabilityClass::Literal, val);
            }
            "true" => return (EditabilityClass::Literal, Some(Value::Bool(true))),
            "false" => return (EditabilityClass::Literal, Some(Value::Bool(false))),
            "none" => return (EditabilityClass::Literal, Some(Value::Null)),
            "string" | "concatenated_string" => {
                if let Some(s) = parse_python_string_node(expr, source) {
                    return (EditabilityClass::Literal, Some(Value::String(s)));
                }
                if contains_env_read(expr, source) {
                    return (EditabilityClass::EnvRead, None);
                }
                return (EditabilityClass::ComplexExpr, None);
            }
            "identifier" => {
                let class = classify_identifier(expr, source, symbols);
                let val = symbols
                    .constants
                    .get(node_text(expr, source))
                    .and_then(|info| info.numeric_value_si)
                    .and_then(json_f64);
                return (class, val);
            }
            "binary_operator" => {
                if !contains_env_read(expr, source) {
                    if let Some((factor_symbol, scale_si, si_val)) =
                        extract_single_unit_scaled_value(expr, source, symbols)
                    {
                        return (
                            EditabilityClass::UnitScaledLiteral {
                                factor_symbol,
                                scale_si,
                            },
                            json_f64(si_val),
                        );
                    }
                    return (EditabilityClass::ComplexExpr, None);
                }
                return (EditabilityClass::EnvRead, None);
            }
            _ => {}
        }
    }

    let class = classify_expression(expr, source, symbols, scope, None);
    let val = evaluate_static_value(expr, source, symbols);
    (class, val)
}

/// Statically evaluates simple literal, unit-scaled literal, or editable constant-ref
/// expressions to a JSON value for UI display when runtime provenance is absent.
pub fn evaluate_static_value(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
) -> Option<Value> {
    let expr = unwrap_parens(node);

    match expr.kind() {
        "integer" => {
            let cleaned: String = node_text(expr, source)
                .trim()
                .chars()
                .filter(|&c| c != '_')
                .collect();
            if let Ok(i) = cleaned.parse::<i64>() {
                return Some(Value::from(i));
            }
            parse_python_number(node_text(expr, source)).and_then(json_f64)
        }
        "float" => parse_python_number(node_text(expr, source)).and_then(json_f64),
        "true" => Some(Value::Bool(true)),
        "false" => Some(Value::Bool(false)),
        "none" => Some(Value::Null),
        "string" | "concatenated_string" => {
            parse_python_string_node(expr, source).map(Value::String)
        }
        "unary_operator" => {
            let op = expr
                .child_by_field_name("operator")
                .map(|n| node_text(n, source))?;
            let arg = expr.child_by_field_name("argument")?;
            if op != "-" && op != "+" {
                return None;
            }
            let sign = if op == "-" { -1.0 } else { 1.0 };
            if let Some(num) = eval_numeric_or_unit_scaled(arg, source, symbols) {
                return json_f64(sign * num);
            }
            None
        }
        "binary_operator" => eval_numeric_or_unit_scaled(expr, source, symbols).and_then(json_f64),
        "tuple" | "list" => {
            let mut items = Vec::new();
            let mut cursor = expr.walk();
            for child in expr.named_children(&mut cursor) {
                if child.kind() == "comment" {
                    continue;
                }
                items.push(evaluate_static_value(child, source, symbols)?);
            }
            Some(Value::Array(items))
        }
        "identifier" => {
            let sym = node_text(expr, source);
            if let Some(info) = symbols.constants.get(sym) {
                if let Some(num) = info.numeric_value_si {
                    return json_f64(num);
                }
            }
            None
        }
        _ => None,
    }
}

/// Evaluates a plain numeric literal or `num * UNIT` / `UNIT * num` expression to SI `f64`.
pub fn eval_numeric_or_unit_scaled(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
) -> Option<f64> {
    let expr = unwrap_parens(node);
    if let Some(v) = extract_numeric_literal(expr, source) {
        return Some(v);
    }
    extract_single_unit_scaled_value(expr, source, symbols).map(|(_, _, si)| si)
}

/// Unwraps any surrounding `parenthesized_expression` nodes.
pub fn unwrap_parens(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        let mut cursor = node.walk();
        let inner = node
            .named_children(&mut cursor)
            .find(|c| c.kind() != "comment");
        match inner {
            Some(child) => node = child,
            None => break,
        }
    }
    node
}

/// Returns true if `node` or any descendant is an environment read
/// (`os.environ.get(...)`, `os.getenv(...)`, `os.environ[...]`, `environ.get(...)`, `getenv(...)`).
pub fn contains_env_read(node: Node<'_>, source: &str) -> bool {
    if !node_text(node, source).contains("env") {
        return false;
    }
    contains_env_read_walk(node, source)
}

fn contains_env_read_walk(node: Node<'_>, source: &str) -> bool {
    if is_direct_env_read(node, source) {
        return true;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if contains_env_read_walk(child, source) {
            return true;
        }
    }
    false
}

fn is_direct_env_read(node: Node<'_>, source: &str) -> bool {
    match node.kind() {
        "call" => {
            if let Some(func) = node.child_by_field_name("function") {
                let text = compact_dotted_text(func, source);
                matches!(
                    text.as_str(),
                    "os.environ.get" | "os.getenv" | "environ.get" | "getenv"
                )
            } else {
                false
            }
        }
        "subscript" => {
            if let Some(val) = node.child_by_field_name("value") {
                let text = compact_dotted_text(val, source);
                matches!(text.as_str(), "os.environ" | "environ")
            } else {
                false
            }
        }
        _ => false,
    }
}

fn is_dict_lookup(node: Node<'_>, source: &str) -> bool {
    match node.kind() {
        "subscript" => !is_direct_env_read(node, source),
        "call" => {
            if is_direct_env_read(node, source) {
                return false;
            }
            if let Some(func) = node.child_by_field_name("function") {
                if func.kind() == "attribute" {
                    let attr = func
                        .child_by_field_name("attribute")
                        .map(|n| node_text(n, source));
                    if attr == Some("get") {
                        if let Some(obj) = func.child_by_field_name("object") {
                            let obj_text = compact_dotted_text(obj, source);
                            return obj_text != "os.environ"
                                && obj_text != "environ"
                                && matches!(obj.kind(), "identifier" | "subscript" | "attribute");
                        }
                    }
                }
            }
            false
        }
        _ => false,
    }
}

fn is_plain_string_node(node: Node<'_>, source: &str) -> bool {
    match node.kind() {
        "string" => {
            let raw = node_text(node, source);
            let bytes = raw.as_bytes();
            let mut prefix_end = 0usize;
            let mut is_f = false;
            while prefix_end < bytes.len() && bytes[prefix_end].is_ascii_alphabetic() {
                match bytes[prefix_end].to_ascii_lowercase() {
                    b'r' | b'u' => {}
                    b'f' => is_f = true,
                    _ => return false, // rejects byte strings `b"..."` etc.
                }
                prefix_end += 1;
            }
            let body = &raw[prefix_end..];
            let valid_quotes = (body.len() >= 6 && body.starts_with("\"\"\"") && body.ends_with("\"\"\""))
                || (body.len() >= 6 && body.starts_with("'''") && body.ends_with("'''"))
                || (body.len() >= 2 && body.starts_with('"') && body.ends_with('"'))
                || (body.len() >= 2 && body.starts_with('\'') && body.ends_with('\''));
            if !valid_quotes {
                return false;
            }
            !is_f || !contains_kind(node, "interpolation")
        }
        "concatenated_string" => {
            let mut cursor = node.walk();
            let mut any = false;
            for child in node.named_children(&mut cursor) {
                if child.kind() == "string" {
                    if !is_plain_string_node(child, source) {
                        return false;
                    }
                    any = true;
                }
            }
            any
        }
        _ => false,
    }
}

fn is_plain_literal(node: Node<'_>, source: &str) -> bool {
    let expr = unwrap_parens(node);
    match expr.kind() {
        "integer" | "float" | "true" | "false" | "none" => true,
        "string" | "concatenated_string" => is_plain_string_node(expr, source),
        "unary_operator" => extract_numeric_literal(expr, source).is_some(),
        "tuple" | "list" => {
            let mut cursor = expr.walk();
            for child in expr.named_children(&mut cursor) {
                if child.kind() == "comment" {
                    continue;
                }
                if !is_plain_literal(child, source) {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Extracts a plain signed/unsigned numeric literal value from a CST node.
pub fn extract_numeric_literal(node: Node<'_>, source: &str) -> Option<f64> {
    let expr = unwrap_parens(node);
    match expr.kind() {
        "integer" | "float" => parse_python_number(node_text(expr, source)),
        "unary_operator" => {
            let op = expr
                .child_by_field_name("operator")
                .map(|n| node_text(n, source))?;
            let arg = expr.child_by_field_name("argument")?;
            if op != "-" && op != "+" {
                return None;
            }
            let inner = extract_numeric_literal(arg, source)?;
            Some(if op == "-" { -inner } else { inner })
        }
        _ => None,
    }
}

/// Extracts `(factor_symbol, scale_si)` from a single unit-scaled expression
/// (`20 * NM`, `NM * 20`, `-20 * NM`, `10 * fm.units.nm`) or a homogeneous
/// unit-scaled tuple/list (`(2000 * NM, 600 * NM, 1.6 * NM)`, `(0.0, 0.0, 100 * NM)`).
pub fn extract_unit_scaled_literal(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
) -> Option<(String, f64)> {
    let expr = unwrap_parens(node);
    if let Some((sym, scale, _)) = extract_single_unit_scaled_value(expr, source, symbols) {
        return Some((sym, scale));
    }

    if matches!(expr.kind(), "tuple" | "list") {
        let mut cursor = expr.walk();
        let mut shared_unit: Option<(String, f64)> = None;
        for child in expr.named_children(&mut cursor) {
            if child.kind() == "comment" {
                continue;
            }
            if let Some((sym, scale, _)) = extract_single_unit_scaled_value(child, source, symbols) {
                match &shared_unit {
                    None => shared_unit = Some((sym, scale)),
                    Some((prev_sym, prev_scale)) => {
                        if prev_sym != &sym || (prev_scale - scale).abs() > 0.0 {
                            return None;
                        }
                    }
                }
            } else if let Some(val) = extract_numeric_literal(child, source) {
                // Allow exact zero components alongside a uniform unit factor, e.g. `(0.0, 0.0, 100 * NM)`.
                if val != 0.0 {
                    return None;
                }
            } else {
                return None;
            }
        }
        return shared_unit;
    }

    None
}

/// Extracts `(factor_symbol, scale_si, evaluated_si_value)` from a scalar unit-scaled expression.
fn extract_single_unit_scaled_value(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
) -> Option<(String, f64, f64)> {
    let expr = unwrap_parens(node);

    // Handle unary `-` or `+` wrapping a product, e.g. `-20 * NM` (parses as `-(20 * NM)`).
    if expr.kind() == "unary_operator" {
        let op = expr
            .child_by_field_name("operator")
            .map(|n| node_text(n, source))?;
        let arg = expr.child_by_field_name("argument")?;
        if op == "-" || op == "+" {
            let (sym, scale, val) = extract_single_unit_scaled_value(arg, source, symbols)?;
            return Some((sym, scale, if op == "-" { -val } else { val }));
        }
        return None;
    }

    if expr.kind() != "binary_operator" {
        return None;
    }

    let op = expr
        .child_by_field_name("operator")
        .map(|n| node_text(n, source))?;
    if op != "*" {
        return None;
    }

    let left = expr.child_by_field_name("left")?;
    let right = expr.child_by_field_name("right")?;

    // Form A: `20 * NM` / `10 * fm.units.nm` / `(-20) * NM`
    if let Some(num) = extract_numeric_literal(left, source) {
        if let Some((sym, scale)) = resolve_unit_factor(right, source, symbols) {
            return Some((sym, scale, num * scale));
        }
    }

    // Form B: `NM * 20` / `fm.units.nm * 10`
    if let Some(num) = extract_numeric_literal(right, source) {
        if let Some((sym, scale)) = resolve_unit_factor(left, source, symbols) {
            return Some((sym, scale, num * scale));
        }
    }

    None
}

/// Resolves whether a CST node is a valid SI unit factor (`NM`, `nm`, `fm.units.nm`, `fm.nm`, ...)
/// strictly by **proven origin**: either explicitly imported from `fullmag` / `fullmag.units` /
/// `fullmag.constants`, or defined locally at module scope as the exact canonical SI numeric literal.
/// Never guesses by bare symbol name alone (e.g. `from calibration import NM` returns `None`).
pub fn resolve_unit_factor(
    node: Node<'_>,
    source: &str,
    symbols: &SymbolTable,
) -> Option<(String, f64)> {
    let expr = unwrap_parens(node);
    match expr.kind() {
        "identifier" => {
            let sym = node_text(expr, source);
            // Never treat branch-bound, loop-bound, or reassigned variables as unit multipliers.
            if symbols.branch_bound_symbols.contains(sym)
                || symbols.loop_bound_symbols.contains(sym)
                || symbols.reassigned_symbols.contains(sym)
            {
                return None;
            }
            // Local script definitions shadow imported unit names (e.g.
            // `from fullmag.units import nm; nm = 42.0` must NOT resolve `nm` as `1e-9`).
            if let Some(info) = symbols.constants.get(sym) {
                // Only treat script-defined constants as unit factors if their name is a
                // recognized SI unit name AND their numeric value matches the canonical SI scale
                // (so `T = 300.0` temperature or `T = 1e-9` period is NEVER treated as Tesla!).
                if let Some(expected_scale) = lookup_known_unit_name(sym) {
                    if let Some(val) = info.numeric_value_si {
                        let tol = 1e-9 * expected_scale.abs().max(1e-30);
                        if val.is_finite() && (val - expected_scale).abs() <= tol {
                            return Some((sym.to_string(), val));
                        }
                    }
                }
                return None;
            }
            if let Some(&scale) = symbols.imported_units.get(sym) {
                return Some((sym.to_string(), scale));
            }
            // No bare-name fallback: unproven symbols (e.g. `from calibration import NM`
            // or undefined names) are NOT safe for unit-scale conversion.
            None
        }
        "attribute" => {
            let text = compact_dotted_text(expr, source);
            let parts: Vec<&str> = text.split('.').collect();
            let leaf = *parts.last()?;
            let scale = lookup_fullmag_unit(leaf)?;
            let valid_prefix = match parts.as_slice() {
                [p0, _] => {
                    symbols.imported_fullmag_aliases.contains(*p0)
                        || symbols.imported_units_aliases.contains(*p0)
                }
                [p0, p1, _] => {
                    symbols.imported_fullmag_aliases.contains(*p0)
                        && (*p1 == "units" || *p1 == "constants")
                }
                _ => false,
            };
            valid_prefix.then_some((text, scale))
        }
        _ => None,
    }
}

pub(crate) fn node_text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    let start = node.start_byte();
    let end = node.end_byte();
    if start <= end
        && end <= source.len()
        && source.is_char_boundary(start)
        && source.is_char_boundary(end)
    {
        &source[start..end]
    } else {
        ""
    }
}

pub(crate) fn compact_dotted_text(node: Node<'_>, source: &str) -> String {
    let raw = node_text(node, source);
    if !raw.bytes().any(|b| b.is_ascii_whitespace()) {
        raw.to_string()
    } else {
        raw.chars().filter(|c| !c.is_whitespace()).collect()
    }
}

fn contains_kind(node: Node<'_>, target_kind: &str) -> bool {
    if node.kind() == target_kind {
        return true;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if contains_kind(child, target_kind) {
            return true;
        }
    }
    false
}

fn json_f64(value: f64) -> Option<Value> {
    serde_json::Number::from_f64(value).map(Value::Number)
}
