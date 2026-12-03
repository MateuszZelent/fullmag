//! Format-preserving Python literal and numeric formatters for surgical patching.
//!
//! Preserves user quote conventions (`'` vs `"`), numeric notation (`800e3` vs
//! `50_000` vs `1e-04`), unit-scaled numeric factors (`20 * NM` -> `25 * NM`
//! without IEEE-754 float dust), and fails closed on non-finite floats.

use serde_json::Value;

use crate::DetectedStyle;

/// Formats `new_value` as valid Python syntax, inheriting quote and numeric style
/// from `old_text` when available, falling back to `style`.
pub(crate) fn format_value_preserving_style(
    old_text: &str,
    new_value: &Value,
    style: &DetectedStyle,
) -> Result<String, String> {
    let trimmed = old_text.trim();
    match new_value {
        Value::Null => Ok("None".to_string()),
        Value::Bool(b) => Ok(if *b { "True" } else { "False" }.to_string()),
        Value::String(s) => {
            let quote = detect_string_quote(trimmed).unwrap_or_else(|| style.quote_style.as_char());
            Ok(format_python_string(s, quote))
        }
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                format_number_preserving(trimmed, i as f64, Some(i))
            } else if let Some(u) = n.as_u64() {
                format_number_preserving(trimmed, u as f64, i64::try_from(u).ok())
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err("non-finite floating-point value cannot be formatted".to_string());
                }
                let exact_int = exact_i64_if_integral(f);
                format_number_preserving(trimmed, f, exact_int)
            } else {
                Err("unsupported JSON number".to_string())
            }
        }
        Value::Array(items) => {
            let is_list = trimmed.starts_with('[') && trimmed.ends_with(']');
            let (open, close) = if is_list { ("[", "]") } else { ("(", ")") };
            let mut rendered = Vec::with_capacity(items.len());
            for item in items {
                rendered.push(format_plain_value(item, style)?);
            }
            if !is_list && rendered.len() == 1 {
                Ok(format!("{open}{},{close}", rendered[0]))
            } else {
                Ok(format!("{open}{}{close}", rendered.join(", ")))
            }
        }
        Value::Object(_) => Err("object values require structured domain fragment rendering".to_string()),
    }
}

/// Formats `new_value` as valid Python syntax using the file's `DetectedStyle`.
pub(crate) fn format_plain_value(
    new_value: &Value,
    style: &DetectedStyle,
) -> Result<String, String> {
    format_value_preserving_style("", new_value, style)
}

/// Formats a numeric factor for a `UnitScaledLiteral` (`new_si / scale_si`),
/// eliminating IEEE-754 division dust when a shorter decimal round-trips cleanly
/// and preserving the old factor's integer/float/scientific style.
pub(crate) fn format_scaled_factor(
    old_factor_text: &str,
    new_si: f64,
    scale_si: f64,
) -> Result<String, String> {
    if !new_si.is_finite() || !scale_si.is_finite() || scale_si == 0.0 {
        return Err("non-finite or zero scale factor".to_string());
    }
    let scaled = clean_scaled_number(new_si, scale_si);
    let exact_int = exact_i64_if_integral(scaled);
    format_number_preserving(old_factor_text.trim(), scaled, exact_int)
}

/// Formats a finite `f64` cleanly for Python (normalizing `-0.0` to `0.0`,
/// using scientific notation for very small `< 1e-4` or large `>= 1e6` floats
/// rather than emitting long strings of zeros like `0.0000000000001`).
pub(crate) fn format_clean_float(value: f64, prefer_decimal: bool) -> Result<String, String> {
    if !value.is_finite() {
        return Err("non-finite float cannot be formatted".to_string());
    }
    let v = if value == 0.0 { 0.0 } else { value };
    if v == 0.0 {
        return Ok(if prefer_decimal { "0.0" } else { "0" }.to_string());
    }
    if !prefer_decimal {
        if let Some(i) = exact_i64_if_integral(v) {
            if v.abs() < 1e12 {
                return Ok(i.to_string());
            }
        }
    }
    let abs = v.abs();
    if abs < 1e-4 || abs >= 1e6 {
        return Ok(format!("{v:e}"));
    }
    let s = format!("{v}");
    if prefer_decimal && !s.contains('.') && !s.contains('e') && !s.contains('E') {
        Ok(format!("{s}.0"))
    } else {
        Ok(s)
    }
}

/// Formats a Python string literal with proper escaping using `quote_char` (`'` or `"`).
pub(crate) fn format_python_string(value: &str, quote_char: char) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote_char);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote_char => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote_char);
    out
}

/// Divides `new_si / scale_si` and strips IEEE-754 representation dust (such as
/// `2.9e-9 / 1e-9 == 2.9000000000000004`) when a 12-significant-digit value
/// round-trips identically within 2 ULPs.
pub(crate) fn clean_scaled_number(new_si: f64, scale_si: f64) -> f64 {
    let raw = new_si / scale_si;
    if raw == 0.0 || !raw.is_finite() {
        return 0.0;
    }
    let formatted_12 = format!("{raw:.11e}");
    if let Ok(candidate) = formatted_12.parse::<f64>() {
        let reconstructed = candidate * scale_si;
        let tol = 1e-14 * new_si.abs().max(scale_si.abs());
        if (reconstructed - new_si).abs() <= tol {
            return if candidate == 0.0 { 0.0 } else { candidate };
        }
    }
    raw
}

fn format_number_preserving(
    old_text: &str,
    value: f64,
    exact_int: Option<i64>,
) -> Result<String, String> {
    if !value.is_finite() {
        return Err("non-finite numeric value".to_string());
    }
    let v = if value == 0.0 { 0.0 } else { value };
    let raw_no_sign = old_text
        .trim_start_matches(['+', '-'])
        .trim_start();
    // Ignore non-numeric old text (e.g. identifier names like `MS_PY` or `MS_EDGE`
    // during `ConstEditStrategy::OverrideLocally`) so `_` or `E` in symbol names
    // never misleads numeric style detection.
    let old_no_sign = if is_numeric_literal_text(raw_no_sign) {
        raw_no_sign
    } else {
        ""
    };

    // 1. Underscore-grouped integer (`50_000` -> `75_000`).
    if old_no_sign.contains('_')
        && !old_no_sign.contains('.')
        && !old_no_sign.contains('e')
        && !old_no_sign.contains('E')
    {
        if let Some(i) = exact_int {
            return Ok(format_underscore_int(i));
        }
    }

    // 2. Scientific notation (`800e3`, `13e-12`, `1.6e6`, `1e-04`, `1E-9`).
    if let Some(exp_pos) = old_no_sign.find(['e', 'E']) {
        return format_scientific_preserving(old_no_sign, exp_pos, v);
    }

    // 3. Plain integer (`20`, `1`, `5000`).
    if !old_no_sign.is_empty() && !old_no_sign.contains('.') {
        if let Some(i) = exact_int {
            if v.abs() < 1e15 {
                return Ok(i.to_string());
            }
        }
    }

    // 4. Plain decimal or default float.
    let had_decimal = old_no_sign.contains('.');
    if !had_decimal && old_no_sign.is_empty() {
        if let Some(i) = exact_int {
            if v.abs() < 1e12 {
                return Ok(i.to_string());
            }
        }
    }
    format_clean_float(v, had_decimal)
}

fn format_scientific_preserving(
    old_no_sign: &str,
    exp_pos: usize,
    value: f64,
) -> Result<String, String> {
    let exp_char = old_no_sign.as_bytes()[exp_pos] as char;
    let old_mantissa = &old_no_sign[..exp_pos];
    let old_exp_raw = &old_no_sign[(exp_pos + 1)..];
    let had_dot = old_mantissa.contains('.');

    let (exp_neg, exp_plus, exp_digits) = if let Some(rest) = old_exp_raw.strip_prefix('-') {
        (true, false, rest)
    } else if let Some(rest) = old_exp_raw.strip_prefix('+') {
        (false, true, rest)
    } else {
        (false, false, old_exp_raw)
    };

    let exp_pad_width = if exp_digits.starts_with('0') && exp_digits.len() >= 2 {
        exp_digits.len()
    } else {
        0
    };

    let old_exp: i32 = exp_digits
        .replace('_', "")
        .parse::<i32>()
        .map(|e| if exp_neg { -e } else { e })
        .unwrap_or(0);

    if value == 0.0 {
        return Ok(if had_dot { "0.0" } else { "0" }.to_string());
    }

    // Prefer keeping the user's original engineering exponent (e.g. `800e3` -> `950e3`, `13e-12` -> `15e-12`)
    // whenever the rescaled mantissa stays clean and within `[0.1, 9999.0)`.
    let scale = 10f64.powi(old_exp);
    if scale.is_finite() && scale > 0.0 {
        let mantissa = clean_scaled_number(value, scale);
        let abs_m = mantissa.abs();
        if (0.1..9999.0).contains(&abs_m) {
            let m_str = format_mantissa(mantissa, had_dot);
            let e_str = format_exponent(old_exp, exp_plus, exp_pad_width);
            return Ok(format!("{m_str}{exp_char}{e_str}"));
        }
    }

    // Magnitude shifted far from old exponent: emit normalized scientific notation preserving `e`/`E`.
    let raw = format!("{value:e}");
    let (m_part, e_part) = raw.split_once('e').unwrap_or((raw.as_str(), "0"));
    let parsed_exp: i32 = e_part.parse().unwrap_or(0);
    let e_str = format_exponent(parsed_exp, exp_plus, exp_pad_width);
    Ok(format!("{m_part}{exp_char}{e_str}"))
}

fn format_mantissa(value: f64, prefer_dot: bool) -> String {
    if !prefer_dot {
        if let Some(i) = exact_i64_if_integral(value) {
            return i.to_string();
        }
    }
    let s = format!("{value}");
    if prefer_dot && !s.contains('.') && !s.contains('e') && !s.contains('E') {
        format!("{s}.0")
    } else {
        s
    }
}

fn format_exponent(exp: i32, explicit_plus: bool, pad_width: usize) -> String {
    let abs = exp.unsigned_abs();
    let digits = if pad_width > 0 {
        format!("{abs:0pad_width$}")
    } else {
        abs.to_string()
    };
    if exp < 0 {
        format!("-{digits}")
    } else if explicit_plus {
        format!("+{digits}")
    } else {
        digits
    }
}

fn format_underscore_int(value: i64) -> String {
    let neg = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    let len = digits.len();
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx) % 3 == 0 {
            out.push('_');
        }
        out.push(ch);
    }
    out
}

fn detect_string_quote(trimmed: &str) -> Option<char> {
    let body = trimmed.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    if body.starts_with('\'') {
        Some('\'')
    } else if body.starts_with('"') {
        Some('"')
    } else {
        None
    }
}

fn is_numeric_literal_text(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let bytes = s.as_bytes();
    if !(bytes[0].is_ascii_digit() || (bytes[0] == b'.' && bytes.len() > 1 && bytes[1].is_ascii_digit())) {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'e' | b'E' | b'+' | b'-'))
}

fn exact_i64_if_integral(v: f64) -> Option<i64> {
    if !v.is_finite() || v.fract() != 0.0 {
        return None;
    }
    if v >= (i64::MIN as f64) && v < (i64::MAX as f64) {
        let i = v as i64;
        if (i as f64) == v {
            return Some(i);
        }
    }
    None
}
