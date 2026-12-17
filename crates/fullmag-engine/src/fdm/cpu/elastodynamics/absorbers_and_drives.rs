//! Displacement-form `ADE-CFS-PML`, per-object `SpongeAbl` damping profiles,
//! `AcousticDriveIR` evaluators (`IdtSurfaceTraction`, `PicosecondLaserStrain`,
//! `HarmonicSurfaceTraction`), and deterministic FDT Langevin thermal stress
//! bath (`03` §6, `0710` §4–§5).

use std::f64::consts::PI;

use fullmag_ir::{
    AbsorbingBoundaryCoordinate, AbsorbingBoundaryDirectionIR, AbsorbingBoundaryFaceIR,
    AbsorbingBoundaryFrameIR, AbsorbingBoundaryProfileIR, AcousticDriveIR, FdmElastodynamicsPlanIR,
    MechanicalBoundaryConditionIR, ResolvedAbsorbingBoundaryProfile, SpatialAbsorbingGeometryIR,
    SpatialAbsorbingLayerIR, TimeEnvelopeIR,
};

use crate::EngineError;

use super::boundary_closure::DynamicGhostTractions;
use super::staggered_grid::{object_cell_bounds, EdgeFamily, StaggeredVirieuxGrid};

/// Boltzmann constant [J / K].
pub const KB_J_PER_K: f64 = 1.380_649e-23;

/// Deterministic 64-bit SplitMix64 PRNG for reproducible FDT Langevin noise.
#[inline]
pub fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Deterministic Box–Muller standard normal pair `(z0, z1) ~ N(0, 1)` keyed by `(seed, step, index)`.
#[inline]
pub fn gaussian_pair(seed: u64, step: u64, index: u64) -> (f64, f64) {
    let key0 = seed
        ^ step.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ index.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let r0 = splitmix64(key0);
    let r1 = splitmix64(r0);
    // Map to (0, 1] strictly away from 0 to avoid ln(0).
    let u1 = (((r0 >> 11) as f64) + 0.5) * (1.0 / ((1u64 << 53) as f64));
    let u2 = ((r1 >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
    let mag = (-2.0 * u1.ln()).sqrt();
    let theta = 2.0 * PI * u2;
    (mag * theta.cos(), mag * theta.sin())
}

/// Compiled time envelope with materialized tabulated samples (if `Tabulated`).
#[derive(Debug, Clone)]
pub enum CompiledTimeEnvelope {
    Inline(TimeEnvelopeIR),
    Tabulated {
        points: Vec<(f64, f64)>,
        interpolation: fullmag_ir::TimeEnvelopeInterpolationIR,
        extrapolation: fullmag_ir::TimeEnvelopeExtrapolationIR,
    },
}

/// Minimal dependency-free JSON parser for materialized tabulated time envelopes.
/// Supports:
/// - `{"times_s": [...], "values": [...]}` (or `"times"`)
/// - `{"points": [[t, v], ...]}` or `{"points": [{"time_s": t, "value": v}, ...]}`
/// - `[[t, v], ...]` or `[{"time_s": t, "value": v}, ...]`
fn parse_tabulated_json_points(
    src: &str,
    artifact_ref: &str,
    out: &mut Vec<(f64, f64)>,
) -> Result<(), EngineError> {
    #[derive(Debug)]
    enum JVal {
        Num(f64),
        Arr(Vec<JVal>),
        Obj(Vec<(String, JVal)>),
        Other,
    }
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }
    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.bytes.get(self.pos).copied()
        }
        fn parse_str(&mut self) -> Result<String, String> {
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b'"') {
                return Err("expected '\"'".to_string());
            }
            self.pos += 1;
            let mut s = String::new();
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                self.pos += 1;
                if b == b'"' {
                    return Ok(s);
                }
                if b == b'\\' {
                    if self.pos >= self.bytes.len() {
                        return Err("unterminated escape".to_string());
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    s.push(esc as char);
                } else {
                    s.push(b as char);
                }
            }
            Err("unterminated string".to_string())
        }
        fn parse_val(&mut self) -> Result<JVal, String> {
            match self.peek().ok_or_else(|| "unexpected EOF".to_string())? {
                b'{' => {
                    self.pos += 1;
                    let mut entries = Vec::new();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        return Ok(JVal::Obj(entries));
                    }
                    loop {
                        let key = self.parse_str()?;
                        if self.peek() != Some(b':') {
                            return Err("expected ':'".to_string());
                        }
                        self.pos += 1;
                        let val = self.parse_val()?;
                        entries.push((key, val));
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b'}') => {
                                self.pos += 1;
                                return Ok(JVal::Obj(entries));
                            }
                            _ => return Err("expected ',' or '}'".to_string()),
                        }
                    }
                }
                b'[' => {
                    self.pos += 1;
                    let mut items = Vec::new();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        return Ok(JVal::Arr(items));
                    }
                    loop {
                        items.push(self.parse_val()?);
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b']') => {
                                self.pos += 1;
                                return Ok(JVal::Arr(items));
                            }
                            _ => return Err("expected ',' or ']'".to_string()),
                        }
                    }
                }
                b'"' => {
                    let _ = self.parse_str()?;
                    Ok(JVal::Other)
                }
                b't' | b'f' | b'n' => {
                    while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_alphabetic() {
                        self.pos += 1;
                    }
                    Ok(JVal::Other)
                }
                _ => {
                    let start = self.pos;
                    while self.pos < self.bytes.len() {
                        let b = self.bytes[self.pos];
                        if b.is_ascii_digit()
                            || matches!(b, b'-' | b'+' | b'.' | b'e' | b'E')
                        {
                            self.pos += 1;
                        } else {
                            break;
                        }
                    }
                    let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                        .map_err(|_| "invalid utf-8 number".to_string())?;
                    let v = slice
                        .parse::<f64>()
                        .map_err(|e| format!("invalid number '{slice}': {e}"))?;
                    Ok(JVal::Num(v))
                }
            }
        }
    }

    let mut parser = Parser {
        bytes: src.as_bytes(),
        pos: 0,
    };
    let root = parser.parse_val().map_err(|e| {
        EngineError::new(format!(
            "invalid JSON in tabulated time envelope '{artifact_ref}': {e}"
        ))
    })?;
    let extract_arr = |arr: &[JVal], dst: &mut Vec<(f64, f64)>| {
        for item in arr {
            match item {
                JVal::Arr(pair) if pair.len() >= 2 => {
                    if let (JVal::Num(t), JVal::Num(v)) = (&pair[0], &pair[1]) {
                        dst.push((*t, *v));
                    }
                }
                JVal::Obj(entries) => {
                    let t = entries
                        .iter()
                        .find(|(k, _)| k == "time_s" || k == "t")
                        .and_then(|(_, v)| match v {
                            JVal::Num(x) => Some(*x),
                            _ => None,
                        });
                    let v = entries
                        .iter()
                        .find(|(k, _)| k == "value" || k == "v")
                        .and_then(|(_, v)| match v {
                            JVal::Num(x) => Some(*x),
                            _ => None,
                        });
                    if let (Some(t), Some(v)) = (t, v) {
                        dst.push((t, v));
                    }
                }
                _ => {}
            }
        }
    };
    match &root {
        JVal::Arr(arr) => extract_arr(arr, out),
        JVal::Obj(entries) => {
            if let Some((_, JVal::Arr(arr))) = entries.iter().find(|(k, _)| k == "points") {
                extract_arr(arr, out);
            } else {
                let ts = entries
                    .iter()
                    .find(|(k, _)| k == "times_s" || k == "times")
                    .and_then(|(_, v)| match v {
                        JVal::Arr(a) => Some(a),
                        _ => None,
                    });
                let vs = entries
                    .iter()
                    .find(|(k, _)| k == "values")
                    .and_then(|(_, v)| match v {
                        JVal::Arr(a) => Some(a),
                        _ => None,
                    });
                match (ts, vs) {
                    (Some(ts), Some(vs)) => {
                        if ts.len() != vs.len() {
                            return Err(EngineError::new(format!(
                                "tabulated time envelope '{artifact_ref}' times_s ({}) and values ({}) lengths differ",
                                ts.len(),
                                vs.len()
                            )));
                        }
                        for (t_v, v_v) in ts.iter().zip(vs.iter()) {
                            if let (JVal::Num(t), JVal::Num(v)) = (t_v, v_v) {
                                out.push((*t, *v));
                            }
                        }
                    }
                    _ => {
                        return Err(EngineError::new(format!(
                            "tabulated time envelope '{artifact_ref}' must be a JSON array, object with 'points', or object with 'times_s'+'values'"
                        )));
                    }
                }
            }
        }
        _ => {
            return Err(EngineError::new(format!(
                "tabulated time envelope '{artifact_ref}' root JSON value must be an array or object"
            )));
        }
    }
    Ok(())
}

/// Load and validate a `TimeEnvelopeIR` into a `CompiledTimeEnvelope`.
/// Materializes `TimeEnvelopeIR::Tabulated` from JSON or two-column CSV on disk,
/// and fails closed if the artifact cannot be read or contains invalid data.
pub fn compile_time_envelope(env: &TimeEnvelopeIR) -> Result<CompiledTimeEnvelope, EngineError> {
    match env {
        TimeEnvelopeIR::Tabulated {
            artifact_ref,
            interpolation,
            extrapolation,
            ..
        } => {
            let path = std::path::Path::new(artifact_ref);
            let raw = std::fs::read_to_string(path).map_err(|e| {
                EngineError::new(format!(
                    "tabulated time envelope requires materialized artifact '{artifact_ref}': {e}"
                ))
            })?;
            let mut points: Vec<(f64, f64)> = Vec::new();
            let trimmed = raw.trim();
            if trimmed.starts_with('[') || trimmed.starts_with('{') {
                parse_tabulated_json_points(trimmed, artifact_ref, &mut points)?;
            } else {
                for line in trimmed.lines() {
                    let l = line.trim();
                    if l.is_empty() || l.starts_with('#') {
                        continue;
                    }
                    let cols: Vec<&str> = l
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if cols.len() >= 2 {
                        if let (Ok(t), Ok(v)) = (cols[0].parse::<f64>(), cols[1].parse::<f64>()) {
                            points.push((t, v));
                        }
                    }
                }
            }
            if points.is_empty() || points.iter().any(|(t, v)| !t.is_finite() || !v.is_finite()) {
                return Err(EngineError::new(format!(
                    "tabulated time envelope '{artifact_ref}' has no valid finite (time_s, value) rows"
                )));
            }
            for w in points.windows(2) {
                if w[1].0 <= w[0].0 {
                    return Err(EngineError::new(format!(
                        "tabulated time envelope '{artifact_ref}' times must be strictly increasing ({} <= {})",
                        w[1].0, w[0].0
                    )));
                }
            }
            Ok(CompiledTimeEnvelope::Tabulated {
                points,
                interpolation: *interpolation,
                extrapolation: *extrapolation,
            })
        }
        other => Ok(CompiledTimeEnvelope::Inline(other.clone())),
    }
}

/// Evaluate a compiled time envelope at time `t_s` [s].
/// Fails closed (`Err(EngineError)`) when a `Tabulated` envelope with
/// `TimeEnvelopeExtrapolationIR::Error` is evaluated outside `[t_first, t_last]`.
pub fn eval_compiled_time_envelope(
    env: Option<&CompiledTimeEnvelope>,
    t_s: f64,
) -> Result<f64, EngineError> {
    let Some(env) = env else {
        return Ok(1.0);
    };
    match env {
        CompiledTimeEnvelope::Inline(ir) => Ok(eval_time_envelope(Some(ir), t_s)),
        CompiledTimeEnvelope::Tabulated {
            points,
            interpolation,
            extrapolation,
        } => {
            if points.is_empty() {
                return Ok(0.0);
            }
            let first = points[0];
            let last = points[points.len() - 1];
            if t_s < first.0 {
                return match extrapolation {
                    fullmag_ir::TimeEnvelopeExtrapolationIR::Zero => Ok(0.0),
                    fullmag_ir::TimeEnvelopeExtrapolationIR::Hold => Ok(first.1),
                    fullmag_ir::TimeEnvelopeExtrapolationIR::Error => Err(EngineError::new(
                        format!(
                            "tabulated time envelope evaluated below domain: t_s={t_s:.6e} < {:.6e}",
                            first.0
                        ),
                    )),
                };
            }
            if t_s > last.0 {
                return match extrapolation {
                    fullmag_ir::TimeEnvelopeExtrapolationIR::Zero => Ok(0.0),
                    fullmag_ir::TimeEnvelopeExtrapolationIR::Hold => Ok(last.1),
                    fullmag_ir::TimeEnvelopeExtrapolationIR::Error => Err(EngineError::new(
                        format!(
                            "tabulated time envelope evaluated above domain: t_s={t_s:.6e} > {:.6e}",
                            last.0
                        ),
                    )),
                };
            }
            if t_s == first.0 {
                return Ok(first.1);
            }
            if t_s == last.0 {
                return Ok(last.1);
            }
            let upper = points
                .partition_point(|&(t, _)| t <= t_s)
                .min(points.len() - 1);
            let lower = upper.saturating_sub(1);
            let (t0, v0) = points[lower];
            let (t1, v1) = points[upper];
            match interpolation {
                fullmag_ir::TimeEnvelopeInterpolationIR::Previous => Ok(v0),
                fullmag_ir::TimeEnvelopeInterpolationIR::Linear => {
                    let dt = (t1 - t0).max(1.0e-300);
                    Ok(v0 + ((t_s - t0) / dt) * (v1 - v0))
                }
            }
        }
    }
}

/// Evaluate a `TimeEnvelopeIR` at simulation time `t_s`.
pub fn eval_time_envelope(env: Option<&TimeEnvelopeIR>, t_s: f64) -> f64 {
    let Some(env) = env else {
        return 1.0;
    };
    match env {
        TimeEnvelopeIR::Constant { value } => *value,
        TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => offset + amplitude * (2.0 * PI * frequency_hz * t_s + phase_rad).sin(),
        TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            if t_s >= *t_on_s && t_s <= *t_off_s {
                *amplitude
            } else {
                0.0
            }
        }
        TimeEnvelopeIR::PiecewiseLinear { points } => {
            if points.is_empty() {
                return 0.0;
            }
            if t_s <= points[0].time_s {
                return points[0].value;
            }
            let last = &points[points.len() - 1];
            if t_s >= last.time_s {
                return last.value;
            }
            let upper = points
                .partition_point(|p| p.time_s <= t_s)
                .min(points.len() - 1);
            let lower = upper.saturating_sub(1);
            let p0 = &points[lower];
            let p1 = &points[upper];
            let dt = (p1.time_s - p0.time_s).max(1.0e-300);
            let frac = (t_s - p0.time_s) / dt;
            p0.value + frac * (p1.value - p0.value)
        }
        TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            let x = 2.0 * PI * bandwidth_hz * (t_s - center_s);
            let s = if x.abs() < 1.0e-12 { 1.0 } else { x.sin() / x };
            offset + amplitude * s
        }
        TimeEnvelopeIR::Tabulated { .. } => 0.0,
    }
}

fn normalize_abl_axis(axis: [f64; 3]) -> Result<[f64; 3], EngineError> {
    let scale = axis.iter().map(|value| value.abs()).fold(0.0_f64, f64::max);
    if !axis.iter().all(|value| value.is_finite()) || !scale.is_finite() || scale == 0.0 {
        return Err(EngineError::new(
            "SpongeAbl geometry requires a finite nonzero axis",
        ));
    }
    let scaled = axis.map(|value| value / scale);
    let norm = scaled[0].hypot(scaled[1]).hypot(scaled[2]);
    Ok(scaled.map(|value| value / norm))
}

enum CompiledAblGeometry {
    Faces {
        faces: Vec<AbsorbingBoundaryFaceIR>,
        bounds: [f64; 6],
    },
    Plane {
        origin: [f64; 3],
        normal: [f64; 3],
    },
    Cylinder {
        center: [f64; 3],
        axis: [f64; 3],
        radius_m: f64,
        direction: AbsorbingBoundaryDirectionIR,
    },
    Sphere {
        center: [f64; 3],
        radius_m: f64,
        direction: AbsorbingBoundaryDirectionIR,
    },
    Expression(AbsorbingBoundaryCoordinate),
}

impl CompiledAblGeometry {
    fn compile(layer: &SpatialAbsorbingLayerIR, bounds: [f64; 6]) -> Result<Self, EngineError> {
        if layer.frame == AbsorbingBoundaryFrameIR::Object
            && !matches!(&layer.geometry, SpatialAbsorbingGeometryIR::Faces { .. })
        {
            return Err(EngineError::new(format!(
                "SpongeAbl layer '{}' uses non-face geometry in Object frame without an explicit translation",
                layer.layer_id
            )));
        }
        match &layer.geometry {
            SpatialAbsorbingGeometryIR::Faces { faces } if !faces.is_empty() => Ok(Self::Faces {
                faces: faces.clone(),
                bounds,
            }),
            SpatialAbsorbingGeometryIR::Faces { .. } => Err(EngineError::new(format!(
                "SpongeAbl layer '{}' must select at least one face",
                layer.layer_id
            ))),
            SpatialAbsorbingGeometryIR::Plane { origin, normal } => {
                if !origin.iter().all(|value| value.is_finite()) {
                    return Err(EngineError::new(format!(
                        "SpongeAbl layer '{}' plane origin must be finite",
                        layer.layer_id
                    )));
                }
                Ok(Self::Plane {
                    origin: *origin,
                    normal: normalize_abl_axis(*normal)?,
                })
            }
            SpatialAbsorbingGeometryIR::Cylinder {
                center,
                axis,
                radius_m,
                direction,
            } => {
                if !center.iter().all(|value| value.is_finite())
                    || !radius_m.is_finite()
                    || *radius_m <= 0.0
                {
                    return Err(EngineError::new(format!(
                        "SpongeAbl layer '{}' cylinder requires finite center and radius > 0",
                        layer.layer_id
                    )));
                }
                Ok(Self::Cylinder {
                    center: *center,
                    axis: normalize_abl_axis(*axis)?,
                    radius_m: *radius_m,
                    direction: *direction,
                })
            }
            SpatialAbsorbingGeometryIR::Sphere {
                center,
                radius_m,
                direction,
            } => {
                if !center.iter().all(|value| value.is_finite())
                    || !radius_m.is_finite()
                    || *radius_m <= 0.0
                {
                    return Err(EngineError::new(format!(
                        "SpongeAbl layer '{}' sphere requires finite center and radius > 0",
                        layer.layer_id
                    )));
                }
                Ok(Self::Sphere {
                    center: *center,
                    radius_m: *radius_m,
                    direction: *direction,
                })
            }
            SpatialAbsorbingGeometryIR::RegionBoundary { .. } => Err(EngineError::new(format!(
                "SpongeAbl layer '{}' region_boundary requires an exact region-distance evaluator",
                layer.layer_id
            ))),
            SpatialAbsorbingGeometryIR::Expression { expression }
                if layer.frame == AbsorbingBoundaryFrameIR::Universe =>
            {
                AbsorbingBoundaryCoordinate::compile(expression)
                    .map(Self::Expression)
                    .map_err(|error| {
                        EngineError::new(format!(
                            "SpongeAbl layer '{}' distance expression: {error}",
                            layer.layer_id
                        ))
                    })
            }
            SpatialAbsorbingGeometryIR::Expression { .. } => Err(EngineError::new(format!(
                "SpongeAbl layer '{}' distance expression requires Universe frame",
                layer.layer_id
            ))),
        }
    }

    fn inward_distance_m(&self, point: [f64; 3]) -> Result<f64, EngineError> {
        let distance = match self {
            Self::Faces { .. } => {
                return Err(EngineError::new(
                    "SpongeAbl faces must be sampled independently",
                ));
            }
            Self::Plane { origin, normal } => {
                let relative = [
                    point[0] - origin[0],
                    point[1] - origin[1],
                    point[2] - origin[2],
                ];
                -(relative[0] * normal[0] + relative[1] * normal[1] + relative[2] * normal[2])
            }
            Self::Cylinder {
                center,
                axis,
                radius_m,
                direction,
            } => {
                let relative = [
                    point[0] - center[0],
                    point[1] - center[1],
                    point[2] - center[2],
                ];
                let axial = relative[0] * axis[0] + relative[1] * axis[1] + relative[2] * axis[2];
                let radial = [
                    relative[0] - axial * axis[0],
                    relative[1] - axial * axis[1],
                    relative[2] - axial * axis[2],
                ]
                .into_iter()
                .fold(0.0_f64, f64::hypot);
                let residual = radial - radius_m;
                match direction {
                    AbsorbingBoundaryDirectionIR::Outward => -residual,
                    AbsorbingBoundaryDirectionIR::Inward => residual,
                }
            }
            Self::Sphere {
                center,
                radius_m,
                direction,
            } => {
                let relative = [
                    point[0] - center[0],
                    point[1] - center[1],
                    point[2] - center[2],
                ];
                let residual = relative.into_iter().fold(0.0_f64, f64::hypot) - radius_m;
                match direction {
                    AbsorbingBoundaryDirectionIR::Outward => -residual,
                    AbsorbingBoundaryDirectionIR::Inward => residual,
                }
            }
            Self::Expression(expression) => expression.evaluate(point).map_err(|error| {
                EngineError::new(format!("SpongeAbl distance expression: {error}"))
            })?,
        };
        if distance.is_finite() {
            Ok(distance)
        } else {
            Err(EngineError::new(
                "SpongeAbl geometry produced a non-finite distance",
            ))
        }
    }
}

fn face_inward_distance(
    face: AbsorbingBoundaryFaceIR,
    bounds: [f64; 6],
    point: [f64; 3],
) -> f64 {
    match face {
        AbsorbingBoundaryFaceIR::XMinus => point[0] - bounds[0],
        AbsorbingBoundaryFaceIR::XPlus => bounds[3] - point[0],
        AbsorbingBoundaryFaceIR::YMinus => point[1] - bounds[1],
        AbsorbingBoundaryFaceIR::YPlus => bounds[4] - point[1],
        AbsorbingBoundaryFaceIR::ZMinus => point[2] - bounds[2],
        AbsorbingBoundaryFaceIR::ZPlus => bounds[5] - point[2],
    }
}

fn abl_profile_weight(
    profile: &ResolvedAbsorbingBoundaryProfile,
    distance_m: f64,
    total_width_m: f64,
    ramp_width_m: f64,
) -> Result<f64, EngineError> {
    if !distance_m.is_finite() {
        return Err(EngineError::new("SpongeAbl distance must be finite"));
    }
    if distance_m < 0.0 || distance_m > total_width_m {
        return Ok(0.0);
    }
    if distance_m <= total_width_m - ramp_width_m {
        return Ok(1.0);
    }
    profile
        .evaluate((total_width_m - distance_m) / ramp_width_m)
        .map_err(|error| EngineError::new(format!("SpongeAbl profile evaluation: {error}")))
}

fn validate_abl_layer_contract(
    layer: &SpatialAbsorbingLayerIR,
    resolved_max_damping_per_s: f64,
) -> Result<(), EngineError> {
    if layer.region_id.is_some() {
        return Err(EngineError::new(format!(
            "SpongeAbl layer '{}' region_id requires a resolved region mask",
            layer.layer_id
        )));
    }
    if layer.profile == AbsorbingBoundaryProfileIR::Custom && layer.target_reflection.is_some() {
        return Err(EngineError::new(format!(
            "SpongeAbl layer '{}' cannot resolve custom profile target_reflection",
            layer.layer_id
        )));
    }
    if !layer.total_width_m.is_finite()
        || layer.total_width_m <= 0.0
        || !layer.ramp_width_m.is_finite()
        || layer.ramp_width_m <= 0.0
        || layer.ramp_width_m > layer.total_width_m
    {
        return Err(EngineError::new(format!(
            "SpongeAbl layer '{}' requires finite widths with 0 < ramp_width_m <= total_width_m",
            layer.layer_id
        )));
    }
    if !resolved_max_damping_per_s.is_finite() || resolved_max_damping_per_s <= 0.0 {
        return Err(EngineError::new(format!(
            "SpongeAbl layer '{}' requires finite resolved max damping > 0",
            layer.layer_id
        )));
    }
    Ok(())
}

struct CompiledAblLayer {
    object_id: String,
    material_id: u16,
    geometry: CompiledAblGeometry,
    profile: ResolvedAbsorbingBoundaryProfile,
    total_width_m: f64,
    ramp_width_m: f64,
    max_damping_per_s: f64,
}

impl CompiledAblLayer {
    fn evaluate(&self, point: [f64; 3]) -> Result<f64, EngineError> {
        let weight = match &self.geometry {
            CompiledAblGeometry::Faces { faces, bounds } => {
                let mut max_weight: f64 = 0.0;
                for face in faces {
                    max_weight = max_weight.max(abl_profile_weight(
                        &self.profile,
                        face_inward_distance(*face, *bounds, point),
                        self.total_width_m,
                        self.ramp_width_m,
                    )?);
                }
                max_weight
            }
            geometry => abl_profile_weight(
                &self.profile,
                geometry.inward_distance_m(point)?,
                self.total_width_m,
                self.ramp_width_m,
            )?,
        };
        let damping = self.max_damping_per_s * weight;
        if damping.is_finite() && damping >= 0.0 {
            Ok(damping)
        } else {
            Err(EngineError::new("SpongeAbl damping sample is invalid"))
        }
    }
}

/// Per-face extra mass-proportional damping rate `Delta eta_M(x)` [s^-1] from per-object `SpongeAbl`.
#[derive(Debug, Clone)]
pub struct PerObjectAblDamping {
    pub face_x: Vec<f64>,
    pub face_y: Vec<f64>,
    pub face_z: Vec<f64>,
    pub has_any: bool,
}

impl PerObjectAblDamping {
    pub fn build(
        plan: &FdmElastodynamicsPlanIR,
        grid: &StaggeredVirieuxGrid,
    ) -> Result<Self, EngineError> {
        let mut face_x = vec![0.0_f64; grid.n_fx];
        let mut face_y = vec![0.0_f64; grid.n_fy];
        let mut face_z = vec![0.0_f64; grid.n_fz];
        if plan.absorbing_layers.is_empty() {
            return Ok(Self {
                face_x,
                face_y,
                face_z,
                has_any: false,
            });
        }

        let obj_bounds = object_cell_bounds(grid);
        let universe_min = grid.origin;
        let universe_max = [
            grid.origin[0] + grid.nx as f64 * grid.cell_m[0],
            grid.origin[1] + grid.ny as f64 * grid.cell_m[1],
            grid.origin[2] + grid.nz as f64 * grid.cell_m[2],
        ];
        let universe_bounds = [
            universe_min[0],
            universe_min[1],
            universe_min[2],
            universe_max[0],
            universe_max[1],
            universe_max[2],
        ];

        let mut compiled = Vec::new();
        for resolved in &plan.absorbing_layers {
            let layer = &resolved.layer;
            if !layer.enabled {
                continue;
            }
            validate_abl_layer_contract(layer, resolved.resolved_max_damping_per_s)?;
            let object_id = resolved.object_id.as_deref().ok_or_else(|| {
                EngineError::new(format!(
                    "SpongeAbl layer '{}' has no resolved object id",
                    layer.layer_id
                ))
            })?;
            let material_id = grid
                .materials
                .iter()
                .find(|material| material.object_id == object_id)
                .map(|material| material.material_id)
                .ok_or_else(|| {
                    EngineError::new(format!(
                        "SpongeAbl layer '{}' references object '{}' without an FDM material",
                        layer.layer_id, object_id
                    ))
                })?;
            let (object_min, object_max) = obj_bounds.get(object_id).copied().ok_or_else(|| {
                EngineError::new(format!(
                    "SpongeAbl layer '{}' has no sampled cells for object '{}'",
                    layer.layer_id, object_id
                ))
            })?;
            let bounds = match layer.frame {
                AbsorbingBoundaryFrameIR::Object => [
                    object_min[0],
                    object_min[1],
                    object_min[2],
                    object_max[0],
                    object_max[1],
                    object_max[2],
                ],
                AbsorbingBoundaryFrameIR::Universe => universe_bounds,
            };
            let geometry = CompiledAblGeometry::compile(layer, bounds).map_err(|error| {
                EngineError::new(format!(
                    "SpongeAbl layer '{}' on '{}': {error}",
                    layer.layer_id, object_id
                ))
            })?;
            let profile = ResolvedAbsorbingBoundaryProfile::compile(
                layer.profile,
                layer.expression.as_deref(),
            )
            .map_err(|error| {
                EngineError::new(format!(
                    "SpongeAbl layer '{}' profile: {error}",
                    layer.layer_id
                ))
            })?;
            compiled.push(CompiledAblLayer {
                object_id: object_id.to_string(),
                material_id,
                geometry,
                profile,
                total_width_m: layer.total_width_m,
                ramp_width_m: layer.ramp_width_m,
                max_damping_per_s: resolved.resolved_max_damping_per_s,
            });
        }

        let mut has_any = false;
        for (f, info) in grid.faces_x.iter().enumerate() {
            if !info.active {
                continue;
            }
            let point = grid.face_position(0, f);
            for layer in &compiled {
                if !face_matches_material(info.c_minus, info.c_plus, layer.material_id, grid) {
                    continue;
                }
                let damping = layer.evaluate(point).map_err(|error| {
                    EngineError::new(format!(
                        "SpongeAbl layer on '{}' sampling x face {f}: {error}",
                        layer.object_id
                    ))
                })?;
                face_x[f] = face_x[f].max(damping);
                has_any |= damping > 0.0;
            }
        }
        for (f, info) in grid.faces_y.iter().enumerate() {
            if !info.active {
                continue;
            }
            let point = grid.face_position(1, f);
            for layer in &compiled {
                if !face_matches_material(info.c_minus, info.c_plus, layer.material_id, grid) {
                    continue;
                }
                let damping = layer.evaluate(point).map_err(|error| {
                    EngineError::new(format!(
                        "SpongeAbl layer on '{}' sampling y face {f}: {error}",
                        layer.object_id
                    ))
                })?;
                face_y[f] = face_y[f].max(damping);
                has_any |= damping > 0.0;
            }
        }
        for (f, info) in grid.faces_z.iter().enumerate() {
            if !info.active {
                continue;
            }
            let point = grid.face_position(2, f);
            for layer in &compiled {
                if !face_matches_material(info.c_minus, info.c_plus, layer.material_id, grid) {
                    continue;
                }
                let damping = layer.evaluate(point).map_err(|error| {
                    EngineError::new(format!(
                        "SpongeAbl layer on '{}' sampling z face {f}: {error}",
                        layer.object_id
                    ))
                })?;
                face_z[f] = face_z[f].max(damping);
                has_any |= damping > 0.0;
            }
        }

        Ok(Self {
            face_x,
            face_y,
            face_z,
            has_any,
        })
    }
}

fn face_matches_material(
    c_minus: usize,
    c_plus: usize,
    target_material_id: u16,
    grid: &StaggeredVirieuxGrid,
) -> bool {
    [c_minus, c_plus].into_iter().any(|cell| {
        cell != usize::MAX && grid.material_id_mask.get(cell) == Some(&target_material_id)
    })
}

#[cfg(test)]
mod magnetoelastic_abl_tests {
    use super::*;

    fn test_layer(
        geometry: SpatialAbsorbingGeometryIR,
        frame: AbsorbingBoundaryFrameIR,
        profile: AbsorbingBoundaryProfileIR,
        expression: Option<&str>,
    ) -> SpatialAbsorbingLayerIR {
        SpatialAbsorbingLayerIR {
            layer_id: "abl-test".into(),
            name: "ABL test".into(),
            enabled: true,
            region_id: None,
            frame,
            total_width_m: 2.0,
            ramp_width_m: 1.0,
            max_damping: 8.0,
            target_reflection: None,
            profile,
            expression: expression.map(str::to_owned),
            geometry,
        }
    }

    fn rate_for(
        layer: &SpatialAbsorbingLayerIR,
        bounds: [f64; 6],
        point: [f64; 3],
    ) -> Result<f64, EngineError> {
        let geometry = CompiledAblGeometry::compile(layer, bounds)?;
        let profile =
            ResolvedAbsorbingBoundaryProfile::compile(layer.profile, layer.expression.as_deref())
                .map_err(EngineError::new)?;
        CompiledAblLayer {
            object_id: "test-object".into(),
            material_id: 1,
            geometry,
            profile,
            total_width_m: layer.total_width_m,
            ramp_width_m: layer.ramp_width_m,
            max_damping_per_s: layer.max_damping,
        }
        .evaluate(point)
    }

    #[test]
    fn magnetoelastic_abl_profiles_and_distances_match_ir_contract() {
        let profiles = [
            (AbsorbingBoundaryProfileIR::Linear, None, 0.5),
            (AbsorbingBoundaryProfileIR::Quadratic, None, 0.25),
            (AbsorbingBoundaryProfileIR::Smootherstep, None, 0.5),
            (
                AbsorbingBoundaryProfileIR::Logarithmic,
                None,
                (5.5_f64).ln() / 10.0_f64.ln(),
            ),
            (AbsorbingBoundaryProfileIR::Tanh, None, 0.5),
            (AbsorbingBoundaryProfileIR::Custom, Some("u*u*u"), 0.125),
        ];
        for (kind, expression, expected) in profiles {
            let profile = ResolvedAbsorbingBoundaryProfile::compile(kind, expression).unwrap();
            assert_eq!(profile.evaluate(0.0).unwrap(), 0.0);
            assert!((profile.evaluate(0.5).unwrap() - expected).abs() < 1e-14);
            assert_eq!(profile.evaluate(1.0).unwrap(), 1.0);
        }

        let tanh = AbsorbingBoundaryProfileIR::Tanh;
        let bounds = [0.0, 0.0, 0.0, 10.0, 10.0, 10.0];
        let cases = [
            (
                test_layer(
                    SpatialAbsorbingGeometryIR::Faces {
                        faces: vec![AbsorbingBoundaryFaceIR::XPlus],
                    },
                    AbsorbingBoundaryFrameIR::Object,
                    tanh,
                    None,
                ),
                [8.5, 5.0, 5.0],
                [10.5, 5.0, 5.0],
            ),
            (
                test_layer(
                    SpatialAbsorbingGeometryIR::Plane {
                        origin: [10.0, 0.0, 0.0],
                        normal: [2.0, 0.0, 0.0],
                    },
                    AbsorbingBoundaryFrameIR::Universe,
                    tanh,
                    None,
                ),
                [8.5, 1000.0, -1000.0],
                [10.5, 0.0, 0.0],
            ),
            (
                test_layer(
                    SpatialAbsorbingGeometryIR::Cylinder {
                        center: [0.0, 0.0, 0.0],
                        axis: [0.0, 0.0, 100.0],
                        radius_m: 10.0,
                        direction: AbsorbingBoundaryDirectionIR::Outward,
                    },
                    AbsorbingBoundaryFrameIR::Universe,
                    tanh,
                    None,
                ),
                [8.5, 0.0, 10_000.0],
                [10.5, 0.0, 10_000.0],
            ),
            (
                test_layer(
                    SpatialAbsorbingGeometryIR::Sphere {
                        center: [0.0, 0.0, 0.0],
                        radius_m: 10.0,
                        direction: AbsorbingBoundaryDirectionIR::Outward,
                    },
                    AbsorbingBoundaryFrameIR::Universe,
                    tanh,
                    None,
                ),
                [8.5, 0.0, 0.0],
                [10.5, 0.0, 0.0],
            ),
            (
                test_layer(
                    SpatialAbsorbingGeometryIR::Expression {
                        expression: "10-x".into(),
                    },
                    AbsorbingBoundaryFrameIR::Universe,
                    tanh,
                    None,
                ),
                [8.5, 0.0, 0.0],
                [10.5, 0.0, 0.0],
            ),
        ];
        for (layer, inside_ramp, outside_band) in cases {
            assert_eq!(rate_for(&layer, bounds, inside_ramp).unwrap(), 4.0);
            assert_eq!(rate_for(&layer, bounds, outside_band).unwrap(), 0.0);
        }

        let custom = test_layer(
            SpatialAbsorbingGeometryIR::Faces {
                faces: vec![AbsorbingBoundaryFaceIR::XPlus],
            },
            AbsorbingBoundaryFrameIR::Object,
            AbsorbingBoundaryProfileIR::Custom,
            Some("u*u*u"),
        );
        assert_eq!(rate_for(&custom, bounds, [8.5, 5.0, 5.0]).unwrap(), 1.0);
    }

    #[test]
    fn magnetoelastic_abl_sampling_rejects_missing_frame_and_region_semantics() {
        let mut layer = test_layer(
            SpatialAbsorbingGeometryIR::Plane {
                origin: [0.0; 3],
                normal: [1.0, 0.0, 0.0],
            },
            AbsorbingBoundaryFrameIR::Object,
            AbsorbingBoundaryProfileIR::Linear,
            None,
        );
        assert!(CompiledAblGeometry::compile(&layer, [0.0; 6]).is_err());

        layer.frame = AbsorbingBoundaryFrameIR::Universe;
        layer.geometry = SpatialAbsorbingGeometryIR::RegionBoundary {
            region_id: "surface".into(),
        };
        assert!(CompiledAblGeometry::compile(&layer, [0.0; 6]).is_err());

        layer.geometry = SpatialAbsorbingGeometryIR::Faces {
            faces: vec![AbsorbingBoundaryFaceIR::XPlus],
        };
        layer.region_id = Some("mask".into());
        assert!(validate_abl_layer_contract(&layer, 8.0).is_err());

        layer.region_id = None;
        layer.profile = AbsorbingBoundaryProfileIR::Custom;
        layer.expression = Some("u*u".into());
        layer.target_reflection = Some(0.01);
        assert!(validate_abl_layer_contract(&layer, 8.0).is_err());
    }
}

// ============================================================================
// Displacement-Form ADE-CFS-PML (`03` §6.1, `0710` §5)
// ============================================================================

/// Exact complex frequency-domain stretched-coordinate factor `s^-1(omega)` for
/// `s(omega) = kappa + d / (alpha_cfs + i*omega)`.
/// Returns `(Re(1/s), Im(1/s))`.
#[inline]
pub fn ade_cfs_pml_inverse_s(d: f64, kappa: f64, alpha_cfs: f64, omega: f64) -> (f64, f64) {
    let denom_s = alpha_cfs * alpha_cfs + omega * omega;
    let s_re = kappa + d * alpha_cfs / denom_s;
    let s_im = -d * omega / denom_s;
    let s_mag2 = s_re * s_re + s_im * s_im;
    (s_re / s_mag2, -s_im / s_mag2)
}

/// Exact recursive ADE-CFS-PML exponential update coefficients `(b, c)` for step `dt`:
/// `psi^{n+1} = b * psi^n + c * dq`, so `d_tilde q = (1/kappa) * dq + psi`.
#[inline]
pub fn ade_cfs_pml_update_coeffs(d: f64, kappa: f64, alpha_cfs: f64, dt: f64) -> (f64, f64) {
    if d <= 0.0 || dt <= 0.0 {
        return (1.0, 0.0);
    }
    let lambda = d / kappa + alpha_cfs;
    let b = (-lambda * dt).exp();
    let c = if lambda > 1.0e-300 {
        (d / (kappa * (d + kappa * alpha_cfs))) * (b - 1.0)
    } else {
        -(d / (kappa * kappa)) * dt
    };
    (b, c)
}

#[derive(Debug, Clone)]
pub struct PmlFaceProfile {
    owner: u16,
    plus: bool,
    boundary: f64,
    width: f64,
    d_max: f64,
    alpha_max: f64,
}

#[derive(Debug, Clone, Default)]
pub struct PmlAxisProfile {
    profiles: Vec<PmlFaceProfile>,
}

impl PmlAxisProfile {
    pub fn active(&self, plus: bool) -> bool {
        self.profiles.iter().any(|p| p.plus == plus)
    }

    pub fn eval(&self, coord: f64, owners: &[u16]) -> (f64, f64, f64) {
        let mut damping = 0.0;
        let mut alpha = 0.0_f64;
        for p in &self.profiles {
            if p.owner != 0 && !owners.contains(&p.owner) { continue; }
            let inside = if p.plus { p.boundary - coord } else { coord - p.boundary };
            let xi = (1.0 - inside / p.width).clamp(0.0, 1.0);
            let d = p.d_max * xi.powi(3);
            let a = p.alpha_max * (1.0 - xi);
            if d > damping || (d > 0.0 && d == damping && a > alpha) {
                damping = d;
                alpha = a;
            }
        }
        (damping, 1.0, alpha)
    }
}

/// Sparse memory-variable state for displacement-form ADE-CFS-PML.
/// Stretches BOTH dynamic displacement gradients `d_alpha (u - u_ref)` entering strain
/// AND dynamic stress divergences `d_alpha (sigma - sigma_ref)` entering momentum!
#[derive(Debug, Clone, Default)]
pub struct AdeCfsPmlState {
    pub enabled: bool,
    /// Per-cell normal strain memory variables `[psi_xx, psi_yy, psi_zz]` (length `n_cells` if enabled).
    pub psi_cell_eps: Vec<[f64; 3]>,
    /// Per-edge shear derivative memory variables `[psi_dqup, psi_dpuq]` for `[Yz, Xz, Xy]`.
    pub psi_edge_gamma: [Vec<[f64; 2]>; 3],
    /// Per-face stress divergence memory variables `[psi_dx, psi_dy, psi_dz]` for `u_x, u_y, u_z`.
    pub psi_face_x: Vec<[f64; 3]>,
    pub psi_face_y: Vec<[f64; 3]>,
    pub psi_face_z: Vec<[f64; 3]>,
}

impl AdeCfsPmlState {
    pub fn zeros(grid: &StaggeredVirieuxGrid, enabled: bool) -> Self {
        if !enabled {
            return Self::default();
        }
        Self {
            enabled: true,
            psi_cell_eps: vec![[0.0; 3]; grid.cell_count()],
            psi_edge_gamma: [
                vec![[0.0; 2]; grid.edges[0].len()],
                vec![[0.0; 2]; grid.edges[1].len()],
                vec![[0.0; 2]; grid.edges[2].len()],
            ],
            psi_face_x: vec![[0.0; 3]; grid.n_fx],
            psi_face_y: vec![[0.0; 3]; grid.n_fy],
            psi_face_z: vec![[0.0; 3]; grid.n_fz],
        }
    }

    pub fn clear(&mut self) {
        if !self.enabled {
            return;
        }
        self.psi_cell_eps.fill([0.0; 3]);
        for fam in 0..3 {
            self.psi_edge_gamma[fam].fill([0.0; 2]);
        }
        self.psi_face_x.fill([0.0; 3]);
        self.psi_face_y.fill([0.0; 3]);
        self.psi_face_z.fill([0.0; 3]);
    }
}

/// Displacement-form ADE-CFS-PML operator built from `MechanicalBoundaryConditionIR::AdeCfsPml`.
#[derive(Debug, Clone)]
pub struct AdeCfsPmlEngine {
    pub enabled: bool,
    pub axes: [PmlAxisProfile; 3],
}

impl AdeCfsPmlEngine {
    pub fn build(
        plan: &FdmElastodynamicsPlanIR,
        grid: &StaggeredVirieuxGrid,
    ) -> Result<Self, EngineError> {
        let mut axes: [PmlAxisProfile; 3] = Default::default();
        let scoped = plan.boundary_conditions.iter().any(|bc| match &bc.bc {
            MechanicalBoundaryConditionIR::AdeCfsPml { faces, .. } =>
                bc.object_id.is_some() || faces.iter().any(|f| f.contains(':')),
            _ => false,
        });
        let mut bounds = vec![([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]); grid.materials.len() + 1];
        bounds[0] = (grid.origin, std::array::from_fn(|a| grid.origin[a]
            + [grid.nx, grid.ny, grid.nz][a] as f64 * grid.cell_m[a]));
        if scoped {
            for (c, &id) in grid.material_id_mask.iter().enumerate().filter(|(_, id)| **id != 0) {
                let pos = grid.cell_position(c);
                let (lo, hi) = &mut bounds[usize::from(id)];
                for a in 0..3 {
                    lo[a] = lo[a].min(pos[a] - grid.cell_m[a] * 0.5);
                    hi[a] = hi[a].max(pos[a] + grid.cell_m[a] * 0.5);
                }
            }
        }

        let v_max = grid
            .materials
            .iter()
            .map(|m| m.v_max)
            .fold(1.0_f64, f64::max);
        let mut enabled = false;

        for bc in &plan.boundary_conditions {
            if let MechanicalBoundaryConditionIR::AdeCfsPml {
                faces,
                width_m,
                target_reflection,
                f0_hz,
            } = &bc.bc
            {
                let width = width_m.max(1.0e-15);
                let r0 = target_reflection.clamp(1.0e-12, 0.5);
                let p = 3.0;
                let d_max = -(p + 1.0) * v_max * r0.ln() / (2.0 * width);
                let alpha_max = 2.0 * PI * f0_hz.max(0.0);


                for face in faces {
                    let (prefix, selector) = fullmag_ir::parse_mechanical_surface_spec(face).map_err(|err| {
                        EngineError::new(format!(
                            "invalid ADE-CFS-PML mechanical boundary face '{face}': {err}"
                        ))
                    })?;
                    let owner = match prefix.or(bc.object_id.as_deref()) {
                        Some(name) => grid.materials.iter().find(|m| m.object_id == name || m.geometry_name == name)
                            .map(|m| m.material_id)
                            .ok_or_else(|| EngineError::new(format!("Unknown PML object {name}")))?,
                        None => 0,
                    };
                    for fc in 0..6 {
                        if !selector.faces[fc] {
                            continue;
                        }
                        let axis = fc / 2;
                        if grid.periodic[axis] {
                            continue;
                        }
                        let is_plus = (fc % 2) == 1;
                        enabled = true;
                        let (lo, hi) = bounds[usize::from(owner)];
                        let boundary = if is_plus { hi[axis] } else { lo[axis] };
                        if !boundary.is_finite() {
                            return Err(EngineError::new(format!("Empty axis-aligned PML surface {face}")));
                        }
                        axes[axis].profiles.push(PmlFaceProfile {
                            owner, plus: is_plus, boundary, width, d_max, alpha_max,
                        });
                    }
                }
            }
        }

        Ok(Self { enabled, axes })
    }

    /// Apply ADE-CFS-PML coordinate stretching to cell normal strains `e_aa = d_a u_a`
    /// and advance `psi_cell_eps` by `dt`.
    pub fn stretch_cell_normal_strains(
        &self,
        grid: &StaggeredVirieuxGrid,
        cell_e_voigt: &mut [[f64; 6]],
        state: &mut AdeCfsPmlState,
        dt: f64,
        advance_memory: bool,
    ) {
        if !self.enabled || !state.enabled {
            return;
        }
        for c in 0..grid.cell_count() {
            if grid.material_id_mask[c] == 0 {
                continue;
            }
            let pos = grid.cell_position(c);
            for axis in 0..3 {
                let (d, kappa, alpha) = self.axes[axis].eval(pos[axis], &[grid.material_id_mask[c]]);
                if d <= 0.0 && (kappa - 1.0).abs() <= 1.0e-15 {
                    continue;
                }
                let raw = cell_e_voigt[c][axis];
                let psi = if advance_memory && dt > 0.0 {
                    let (b, coeff) = ade_cfs_pml_update_coeffs(d, kappa, alpha, dt);
                    let next = b * state.psi_cell_eps[c][axis] + coeff * raw;
                    state.psi_cell_eps[c][axis] = next;
                    next
                } else {
                    state.psi_cell_eps[c][axis]
                };
                cell_e_voigt[c][axis] = raw / kappa + psi;
            }
        }
    }

    /// Apply ADE-CFS-PML coordinate stretching to edge shear gradients and advance `psi_edge_gamma`.
    pub fn stretch_edge_kinematics(
        &self,
        grid: &StaggeredVirieuxGrid,
        ux: &[f64],
        uy: &[f64],
        uz: &[f64],
        edge_eps: &mut [Vec<f64>; 3],
        edge_omega: &mut [Vec<f64>; 3],
        state: &mut AdeCfsPmlState,
        dt: f64,
        advance_memory: bool,
    ) {
        if !self.enabled || !state.enabled {
            return;
        }
        for (fam_idx, fam) in [EdgeFamily::Yz, EdgeFamily::Xz, EdgeFamily::Xy]
            .into_iter()
            .enumerate()
        {
            let (p, q) = fam.axes();
            let (ex, ey, ez) = grid.edge_dims(fam);
            for iz in 0..ez {
                for iy in 0..ey {
                    for ix in 0..ex {
                        let e_idx = grid.edge_idx(fam, ix, iy, iz);
                        let edge = &grid.edges[fam_idx][e_idx];
                        if edge.kind != super::staggered_grid::EdgeClosureKind::Interior {
                            continue;
                        }
                        // Edge center world coordinate
                        let pos = [
                            grid.origin[0]
                                + (ix as f64 + if fam == EdgeFamily::Yz { 0.5 } else { 0.0 })
                                    * grid.cell_m[0],
                            grid.origin[1]
                                + (iy as f64 + if fam == EdgeFamily::Xz { 0.5 } else { 0.0 })
                                    * grid.cell_m[1],
                            grid.origin[2]
                                + (iz as f64 + if fam == EdgeFamily::Xy { 0.5 } else { 0.0 })
                                    * grid.cell_m[2],
                        ];
                        let owners = edge.cells.map(|c| grid.material_id_mask.get(c).copied().unwrap_or(0));
                        let (dq, kq, aq) = self.axes[q].eval(pos[q], &owners[..usize::from(edge.n_mech)]);
                        let (dp, kp, ap) = self.axes[p].eval(pos[p], &owners[..usize::from(edge.n_mech)]);
                        if dq <= 0.0 && dp <= 0.0 && (kq - 1.0).abs() < 1e-15 && (kp - 1.0).abs() < 1e-15 {
                            continue;
                        }
                        let (g1_raw, g2_raw) = grid.edge_known_gammas(edge, ux, uy, uz, false);
                        let psi1 = if dq > 0.0 {
                            if advance_memory && dt > 0.0 {
                                let (b, c) = ade_cfs_pml_update_coeffs(dq, kq, aq, dt);
                                let next = b * state.psi_edge_gamma[fam_idx][e_idx][0] + c * g1_raw;
                                state.psi_edge_gamma[fam_idx][e_idx][0] = next;
                                next
                            } else {
                                state.psi_edge_gamma[fam_idx][e_idx][0]
                            }
                        } else {
                            0.0
                        };
                        let psi2 = if dp > 0.0 {
                            if advance_memory && dt > 0.0 {
                                let (b, c) = ade_cfs_pml_update_coeffs(dp, kp, ap, dt);
                                let next = b * state.psi_edge_gamma[fam_idx][e_idx][1] + c * g2_raw;
                                state.psi_edge_gamma[fam_idx][e_idx][1] = next;
                                next
                            } else {
                                state.psi_edge_gamma[fam_idx][e_idx][1]
                            }
                        } else {
                            0.0
                        };
                        let g1 = g1_raw / kq + psi1;
                        let g2 = g2_raw / kp + psi2;
                        edge_eps[fam_idx][e_idx] = 0.5 * (g1 + g2);
                        edge_omega[fam_idx][e_idx] = 0.5 * (g1 - g2);
                    }
                }
            }
        }
    }

    /// Assemble stretched stress-divergence forces inside PML regions.
    /// Replaces raw derivative `(s_plus - s_minus) / dx_a` on faces inside PML with
    /// `(1/kappa_a) * (s_plus - s_minus)/dx_a + psi_face_a`, preserving exact wave impedance!
    #[allow(clippy::too_many_arguments)]
    pub fn apply_stress_divergence_pml(
        &self,
        grid: &StaggeredVirieuxGrid,
        cell_sigma_norm: &[[f64; 3]],
        edge_sigma_sym: &[Vec<f64>; 3],
        edge_sigma_rot: &[Vec<f64>; 3],
        fx: &mut [f64],
        fy: &mut [f64],
        fz: &mut [f64],
        state: &mut AdeCfsPmlState,
        dt: f64,
        advance_memory: bool,
    ) {
        if !self.enabled || !state.enabled {
            return;
        }
        // For each face of each component, compute raw derivative contributions along axes 0,1,2
        // only at faces where at least one axis has active PML!
        let inv_dx = 1.0 / grid.cell_m[0];
        let inv_dy = 1.0 / grid.cell_m[1];
        let inv_dz = 1.0 / grid.cell_m[2];

        // x-faces: normal derivative d_x sigma_xx + shear derivatives d_y sigma_xy + d_z sigma_xz
        for iz in 0..grid.nz {
            for iy in 0..grid.ny {
                for ix in 0..grid.fx_nx {
                    let f = grid.fx_idx(ix, iy, iz);
                    let info = &grid.faces_x[f];
                    if !info.active || info.is_dirichlet {
                        continue;
                    }
                    let pos = grid.face_position(0, f);
                    let owners = [info.c_minus, info.c_plus].map(|c| grid.material_id_mask.get(c).copied().unwrap_or(0));
                    let (dx_d, dx_k, dx_a) = self.axes[0].eval(pos[0], &owners);
                    let (dy_d, dy_k, dy_a) = self.axes[1].eval(pos[1], &owners);
                    let (dz_d, dz_k, dz_a) = self.axes[2].eval(pos[2], &owners);
                    if dx_d <= 0.0 && dy_d <= 0.0 && dz_d <= 0.0 {
                        continue;
                    }
                    let vf = info.control_volume;
                    // Axis 0: d_x sigma_xx
                    if dx_d > 0.0 && info.c_minus != usize::MAX && info.c_plus != usize::MAX {
                        let d_raw =
                            (cell_sigma_norm[info.c_plus][0] - cell_sigma_norm[info.c_minus][0])
                                * inv_dx;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dx_d, dx_k, dx_a, dt);
                            let next = b * state.psi_face_x[f][0] + c * d_raw;
                            state.psi_face_x[f][0] = next;
                            next
                        } else {
                            state.psi_face_x[f][0]
                        };
                        fx[f] += vf * ((1.0 / dx_k - 1.0) * d_raw + psi);
                    }
                    // Axis 1: d_y sigma_xy (EdgeFamily::Xy = 2)
                    if dy_d > 0.0 && ix < grid.fx_nx {
                        let e_minus = grid.edge_idx(EdgeFamily::Xy, ix, iy, iz);
                        let iy_p = if grid.periodic[1] {
                            (iy + 1) % grid.ny
                        } else {
                            iy + 1
                        };
                        let e_plus = grid.edge_idx(EdgeFamily::Xy, ix, iy_p, iz);
                        let s_m = edge_sigma_sym[2][e_minus] + edge_sigma_rot[2][e_minus];
                        let s_p = edge_sigma_sym[2][e_plus] + edge_sigma_rot[2][e_plus];
                        let d_raw = (s_p - s_m) * inv_dy;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dy_d, dy_k, dy_a, dt);
                            let next = b * state.psi_face_x[f][1] + c * d_raw;
                            state.psi_face_x[f][1] = next;
                            next
                        } else {
                            state.psi_face_x[f][1]
                        };
                        fx[f] += vf * ((1.0 / dy_k - 1.0) * d_raw + psi);
                    }
                    // Axis 2: d_z sigma_xz (EdgeFamily::Xz = 1)
                    if dz_d > 0.0 && ix < grid.fx_nx {
                        let e_minus = grid.edge_idx(EdgeFamily::Xz, ix, iy, iz);
                        let iz_p = if grid.periodic[2] {
                            (iz + 1) % grid.nz
                        } else {
                            iz + 1
                        };
                        let e_plus = grid.edge_idx(EdgeFamily::Xz, ix, iy, iz_p);
                        let s_m = edge_sigma_sym[1][e_minus] + edge_sigma_rot[1][e_minus];
                        let s_p = edge_sigma_sym[1][e_plus] + edge_sigma_rot[1][e_plus];
                        let d_raw = (s_p - s_m) * inv_dz;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dz_d, dz_k, dz_a, dt);
                            let next = b * state.psi_face_x[f][2] + c * d_raw;
                            state.psi_face_x[f][2] = next;
                            next
                        } else {
                            state.psi_face_x[f][2]
                        };
                        fx[f] += vf * ((1.0 / dz_k - 1.0) * d_raw + psi);
                    }
                }
            }
        }

        // y-faces: d_x sigma_yx + d_y sigma_yy + d_z sigma_yz
        for iz in 0..grid.nz {
            for iy in 0..grid.fy_ny {
                for ix in 0..grid.nx {
                    let f = grid.fy_idx(ix, iy, iz);
                    let info = &grid.faces_y[f];
                    if !info.active || info.is_dirichlet {
                        continue;
                    }
                    let pos = grid.face_position(1, f);
                    let owners = [info.c_minus, info.c_plus].map(|c| grid.material_id_mask.get(c).copied().unwrap_or(0));
                    let (dx_d, dx_k, dx_a) = self.axes[0].eval(pos[0], &owners);
                    let (dy_d, dy_k, dy_a) = self.axes[1].eval(pos[1], &owners);
                    let (dz_d, dz_k, dz_a) = self.axes[2].eval(pos[2], &owners);
                    if dx_d <= 0.0 && dy_d <= 0.0 && dz_d <= 0.0 {
                        continue;
                    }
                    let vf = info.control_volume;
                    if dx_d > 0.0 {
                        let e_minus = grid.edge_idx(EdgeFamily::Xy, ix, iy, iz);
                        let ix_p = if grid.periodic[0] {
                            (ix + 1) % grid.nx
                        } else {
                            ix + 1
                        };
                        let e_plus = grid.edge_idx(EdgeFamily::Xy, ix_p, iy, iz);
                        let s_m = edge_sigma_sym[2][e_minus] - edge_sigma_rot[2][e_minus];
                        let s_p = edge_sigma_sym[2][e_plus] - edge_sigma_rot[2][e_plus];
                        let d_raw = (s_p - s_m) * inv_dx;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dx_d, dx_k, dx_a, dt);
                            let next = b * state.psi_face_y[f][0] + c * d_raw;
                            state.psi_face_y[f][0] = next;
                            next
                        } else {
                            state.psi_face_y[f][0]
                        };
                        fy[f] += vf * ((1.0 / dx_k - 1.0) * d_raw + psi);
                    }
                    if dy_d > 0.0 && info.c_minus != usize::MAX && info.c_plus != usize::MAX {
                        let d_raw =
                            (cell_sigma_norm[info.c_plus][1] - cell_sigma_norm[info.c_minus][1])
                                * inv_dy;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dy_d, dy_k, dy_a, dt);
                            let next = b * state.psi_face_y[f][1] + c * d_raw;
                            state.psi_face_y[f][1] = next;
                            next
                        } else {
                            state.psi_face_y[f][1]
                        };
                        fy[f] += vf * ((1.0 / dy_k - 1.0) * d_raw + psi);
                    }
                    if dz_d > 0.0 {
                        let e_minus = grid.edge_idx(EdgeFamily::Yz, ix, iy, iz);
                        let iz_p = if grid.periodic[2] {
                            (iz + 1) % grid.nz
                        } else {
                            iz + 1
                        };
                        let e_plus = grid.edge_idx(EdgeFamily::Yz, ix, iy, iz_p);
                        let s_m = edge_sigma_sym[0][e_minus] + edge_sigma_rot[0][e_minus];
                        let s_p = edge_sigma_sym[0][e_plus] + edge_sigma_rot[0][e_plus];
                        let d_raw = (s_p - s_m) * inv_dz;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dz_d, dz_k, dz_a, dt);
                            let next = b * state.psi_face_y[f][2] + c * d_raw;
                            state.psi_face_y[f][2] = next;
                            next
                        } else {
                            state.psi_face_y[f][2]
                        };
                        fy[f] += vf * ((1.0 / dz_k - 1.0) * d_raw + psi);
                    }
                }
            }
        }

        // z-faces: d_x sigma_zx + d_y sigma_zy + d_z sigma_zz
        for iz in 0..grid.fz_nz {
            for iy in 0..grid.ny {
                for ix in 0..grid.nx {
                    let f = grid.fz_idx(ix, iy, iz);
                    let info = &grid.faces_z[f];
                    if !info.active || info.is_dirichlet {
                        continue;
                    }
                    let pos = grid.face_position(2, f);
                    let owners = [info.c_minus, info.c_plus].map(|c| grid.material_id_mask.get(c).copied().unwrap_or(0));
                    let (dx_d, dx_k, dx_a) = self.axes[0].eval(pos[0], &owners);
                    let (dy_d, dy_k, dy_a) = self.axes[1].eval(pos[1], &owners);
                    let (dz_d, dz_k, dz_a) = self.axes[2].eval(pos[2], &owners);
                    if dx_d <= 0.0 && dy_d <= 0.0 && dz_d <= 0.0 {
                        continue;
                    }
                    let vf = info.control_volume;
                    if dx_d > 0.0 {
                        let e_minus = grid.edge_idx(EdgeFamily::Xz, ix, iy, iz);
                        let ix_p = if grid.periodic[0] {
                            (ix + 1) % grid.nx
                        } else {
                            ix + 1
                        };
                        let e_plus = grid.edge_idx(EdgeFamily::Xz, ix_p, iy, iz);
                        let s_m = edge_sigma_sym[1][e_minus] - edge_sigma_rot[1][e_minus];
                        let s_p = edge_sigma_sym[1][e_plus] - edge_sigma_rot[1][e_plus];
                        let d_raw = (s_p - s_m) * inv_dx;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dx_d, dx_k, dx_a, dt);
                            let next = b * state.psi_face_z[f][0] + c * d_raw;
                            state.psi_face_z[f][0] = next;
                            next
                        } else {
                            state.psi_face_z[f][0]
                        };
                        fz[f] += vf * ((1.0 / dx_k - 1.0) * d_raw + psi);
                    }
                    if dy_d > 0.0 {
                        let e_minus = grid.edge_idx(EdgeFamily::Yz, ix, iy, iz);
                        let iy_p = if grid.periodic[1] {
                            (iy + 1) % grid.ny
                        } else {
                            iy + 1
                        };
                        let e_plus = grid.edge_idx(EdgeFamily::Yz, ix, iy_p, iz);
                        let s_m = edge_sigma_sym[0][e_minus] - edge_sigma_rot[0][e_minus];
                        let s_p = edge_sigma_sym[0][e_plus] - edge_sigma_rot[0][e_plus];
                        let d_raw = (s_p - s_m) * inv_dy;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dy_d, dy_k, dy_a, dt);
                            let next = b * state.psi_face_z[f][1] + c * d_raw;
                            state.psi_face_z[f][1] = next;
                            next
                        } else {
                            state.psi_face_z[f][1]
                        };
                        fz[f] += vf * ((1.0 / dy_k - 1.0) * d_raw + psi);
                    }
                    if dz_d > 0.0 && info.c_minus != usize::MAX && info.c_plus != usize::MAX {
                        let d_raw =
                            (cell_sigma_norm[info.c_plus][2] - cell_sigma_norm[info.c_minus][2])
                                * inv_dz;
                        let psi = if advance_memory && dt > 0.0 {
                            let (b, c) = ade_cfs_pml_update_coeffs(dz_d, dz_k, dz_a, dt);
                            let next = b * state.psi_face_z[f][2] + c * d_raw;
                            state.psi_face_z[f][2] = next;
                            next
                        } else {
                            state.psi_face_z[f][2]
                        };
                        fz[f] += vf * ((1.0 / dz_k - 1.0) * d_raw + psi);
                    }
                }
            }
        }
    }
}

// ============================================================================
// Acoustic Drives: IDT, Thomsen Picosecond Laser, Harmonic Surface Traction
// ============================================================================

/// Precomputed spatial weights for a single acoustic drive.
#[derive(Debug, Clone)]
pub enum CompiledAcousticDrive {
    /// Surface traction drive with precomputed per-face normal forces [N] per unit time-factor
    /// and per-ghost-edge tangential tractions [Pa] per unit time-factor.
    Idt {
        frequency_hz: f64,
        phase_rad: f64,
        envelope: Option<CompiledTimeEnvelope>,
        /// `(axis 0..3, face_idx, force_per_unit_factor_N)`
        face_forces: Vec<(u8, usize, f64)>,
        /// `(ghost_idx, t_p_on_q_Pa, t_q_on_p_Pa)`
        ghost_tractions: Vec<(usize, f64, f64)>,
    },
    /// Thomsen picosecond laser isotropic thermoelastic eigenstress `-sigma_peak * exp(-d/zeta) * g(t) I`.
    ThomsenLaser {
        t0_s: f64,
        tau_rise_s: f64,
        tau_cool_s: f64,
        /// `(cell_idx, peak_iso_stress_Pa)` (already negative `-sigma_peak * spatial_weight`).
        cell_stresses: Vec<(usize, f64)>,
    },
    /// Harmonic surface traction `Re(phasor * exp(i*omega*t))`.
    Harmonic {
        /// `(axis 0..3, face_idx, re_force_N, im_force_N)`
        face_forces: Vec<(u8, usize, f64, f64)>,
        /// `(ghost_idx, re_tp, im_tp, re_tq, im_tq)`
        ghost_tractions: Vec<(usize, f64, f64, f64, f64)>,
    },
}

/// Evaluates all `AcousticDriveIR` terms at simulation time `t_s`.
#[derive(Debug, Clone, Default)]
pub struct AcousticDriveEvaluator {
    pub drives: Vec<CompiledAcousticDrive>,
    pub has_cell_stresses: bool,
    pub has_ghost_tractions: bool,
    pub has_face_forces: bool,
}

/// 4-point Gauss–Legendre nodes & weights on `[-0.5, +0.5]`.
const GL4_NODES: [f64; 4] = [-0.430_568_155_797_026_3, -0.169_990_521_792_428_13, 0.169_990_521_792_428_13, 0.430_568_155_797_026_3];
const GL4_WEIGHTS: [f64; 4] = [0.173_927_422_568_726_92, 0.326_072_577_431_273_1, 0.326_072_577_431_273_1, 0.173_927_422_568_726_92];

/// Subcell-quadratured IDT finger polarity `in [-1, +1]` over a surface patch of size `(du, dv)`
/// centered at `pos` on a face with normal axis `norm_axis`.
#[allow(clippy::too_many_arguments)]
fn eval_idt_finger_patch_weight(
    pos: [f64; 3],
    norm_axis: usize,
    cell_m: [f64; 3],
    center_m: [f64; 3],
    direction: [f64; 3],
    pitch_m: f64,
    finger_pairs: u32,
    metallization_ratio: f64,
    aperture_m: f64,
) -> f64 {
    // Normalize propagation direction in-plane.
    let mut d = direction;
    d[norm_axis] = 0.0;
    let d_norm = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if d_norm <= 1.0e-30 || pitch_m <= 0.0 || finger_pairs == 0 {
        return 0.0;
    }
    let dir = [d[0] / d_norm, d[1] / d_norm, d[2] / d_norm];
    let n_vec = match norm_axis {
        0 => [1.0, 0.0, 0.0],
        1 => [0.0, 1.0, 0.0],
        _ => [0.0, 0.0, 1.0],
    };
    // Transverse in-plane unit vector t = n x dir.
    let trans = [
        n_vec[1] * dir[2] - n_vec[2] * dir[1],
        n_vec[2] * dir[0] - n_vec[0] * dir[2],
        n_vec[0] * dir[1] - n_vec[1] * dir[0],
    ];
    let (ax_u, ax_v) = match norm_axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let n_fingers = (2 * finger_pairs) as i32;
    let half_pitch = 0.5 * pitch_m;
    let half_finger_w = 0.5 * metallization_ratio.clamp(0.05, 0.95) * half_pitch;
    let half_ap = 0.5 * aperture_m;

    let mut integral = 0.0;
    for iu in 0..4 {
        for iv in 0..4 {
            let mut p = pos;
            p[ax_u] += GL4_NODES[iu] * cell_m[ax_u];
            p[ax_v] += GL4_NODES[iv] * cell_m[ax_v];
            let rel = [p[0] - center_m[0], p[1] - center_m[1], p[2] - center_m[2]];
            let s_long = rel[0] * dir[0] + rel[1] * dir[1] + rel[2] * dir[2];
            let s_trans = rel[0] * trans[0] + rel[1] * trans[1] + rel[2] * trans[2];
            if s_trans.abs() > half_ap {
                continue;
            }
            // Finger centers at `(k - (n_fingers - 1)/2) * half_pitch`, alternating polarity (-1)^k.
            let shifted = s_long / half_pitch + 0.5 * (n_fingers as f64 - 1.0);
            let k = shifted.round() as i32;
            if k < 0 || k >= n_fingers {
                continue;
            }
            let dist_from_center = (shifted - k as f64).abs() * half_pitch;
            if dist_from_center <= half_finger_w {
                let polarity = if k % 2 == 0 { 1.0 } else { -1.0 };
                integral += GL4_WEIGHTS[iu] * GL4_WEIGHTS[iv] * polarity;
            }
        }
    }
    integral
}

impl AcousticDriveEvaluator {
    pub fn build(plan: &FdmElastodynamicsPlanIR, grid: &StaggeredVirieuxGrid) -> Result<Self, EngineError> {
        let mut drives = Vec::new();
        let mut has_cell_stresses = false;
        let mut has_ghost_tractions = false;
        let mut has_face_forces = false;
        let obj_bounds = object_cell_bounds(grid);

        for resolved in &plan.acoustic_drives {
            let mat_id = grid
                .materials
                .iter()
                .find(|m| m.object_id == resolved.object_id)
                .map(|m| m.material_id);

            match &resolved.drive {
                AcousticDriveIR::IdtSurfaceTraction {
                    surface,
                    center_m,
                    direction,
                    pitch_m,
                    finger_pairs,
                    metallization_ratio,
                    aperture_m,
                    traction_amplitude_pa,
                    frequency_hz,
                    phase_rad,
                    envelope,
                    ..
                } => {
                    let (norm_axis, sign) = fullmag_ir::fdm_surface_face_code(surface).ok_or_else(|| {
                        EngineError::new(format!("unsupported IDT surface '{surface}'"))
                    })?;
                    let area_f = grid.vc / grid.cell_m[norm_axis];
                    let mut face_forces = Vec::new();
                    let mut ghost_tractions = Vec::new();

                    // Normal component on matching boundary faces
                    let faces = match norm_axis {
                        0 => &grid.faces_x,
                        1 => &grid.faces_y,
                        _ => &grid.faces_z,
                    };
                    let t_norm = traction_amplitude_pa[norm_axis];
                    if t_norm.abs() > 0.0 {
                        for (f, info) in faces.iter().enumerate() {
                            if !info.active || info.is_dirichlet || info.outward_sign != sign {
                                continue;
                            }
                            if let Some(mid) = mat_id {
                                let c = if sign > 0 { info.c_minus } else { info.c_plus };
                                if c == usize::MAX || grid.material_id_mask[c] != mid {
                                    continue;
                                }
                            }
                            let pos = grid.face_position(norm_axis, f);
                            let w = eval_idt_finger_patch_weight(
                                pos,
                                norm_axis,
                                grid.cell_m,
                                *center_m,
                                *direction,
                                *pitch_m,
                                *finger_pairs,
                                *metallization_ratio,
                                *aperture_m,
                            );
                            if w.abs() > 1.0e-15 {
                                face_forces.push((norm_axis as u8, f, area_f * t_norm * w));
                                has_face_forces = true;
                            }
                        }
                    }

                    // Tangential components on ghost edges lying on `(norm_axis, sign)`
                    for (g_idx, &(fam_idx, e_idx)) in grid.ghost_edges.iter().enumerate() {
                        let edge = &grid.edges[fam_idx][e_idx];
                        let (p, q) = edge.family.axes();
                        let matches_q = q == norm_axis && edge.sign_q == sign;
                        let matches_p = p == norm_axis && edge.sign_p == sign;
                        if !matches_q && !matches_p {
                            continue;
                        }
                        if let Some(mid) = mat_id {
                            let mut has_obj = false;
                            for k in 0..edge.n_mech as usize {
                                if grid.material_id_mask[edge.cells[k]] == mid {
                                    has_obj = true;
                                }
                            }
                            if !has_obj {
                                continue;
                            }
                        }
                        // Approximate edge position from incident cell centers
                        let mut pos = [0.0; 3];
                        for k in 0..edge.n_mech as usize {
                            let cp = grid.cell_position(edge.cells[k]);
                            for a in 0..3 {
                                pos[a] += cp[a] / edge.n_mech as f64;
                            }
                        }
                        let w = eval_idt_finger_patch_weight(
                            pos,
                            norm_axis,
                            grid.cell_m,
                            *center_m,
                            *direction,
                            *pitch_m,
                            *finger_pairs,
                            *metallization_ratio,
                            *aperture_m,
                        );
                        if w.abs() > 1.0e-15 {
                            let tp = if matches_q {
                                traction_amplitude_pa[p] * w
                            } else {
                                0.0
                            };
                            let tq = if matches_p {
                                traction_amplitude_pa[q] * w
                            } else {
                                0.0
                            };
                            if tp.abs() > 0.0 || tq.abs() > 0.0 {
                                ghost_tractions.push((g_idx, tp, tq));
                                has_ghost_tractions = true;
                            }
                        }
                    }

                    let compiled_env = match envelope.as_ref() {
                        Some(env) => Some(compile_time_envelope(env)?),
                        None => None,
                    };
                    drives.push(CompiledAcousticDrive::Idt {
                        frequency_hz: *frequency_hz,
                        phase_rad: *phase_rad,
                        envelope: compiled_env,
                        face_forces,
                        ghost_tractions,
                    });
                }
                AcousticDriveIR::PicosecondLaserStrain {
                    surface,
                    sigma_peak_pa,
                    absorption_depth_m,
                    spot_radius_m,
                    t0_s,
                    tau_rise_s,
                    tau_cool_s,
                    ..
                } => {
                    let (norm_axis, sign) = fullmag_ir::fdm_surface_face_code(surface).ok_or_else(|| {
                        EngineError::new(format!("unsupported laser surface '{surface}'"))
                    })?;
                    let (bmin, bmax) = obj_bounds
                        .get(&resolved.object_id)
                        .copied()
                        .unwrap_or((
                            grid.origin,
                            [
                                grid.origin[0] + grid.nx as f64 * grid.cell_m[0],
                                grid.origin[1] + grid.ny as f64 * grid.cell_m[1],
                                grid.origin[2] + grid.nz as f64 * grid.cell_m[2],
                            ],
                        ));
                    let profile = fullmag_ir::FdmThomsenProfile::new(
                        norm_axis, sign, bmin, bmax, *absorption_depth_m, *spot_radius_m,
                    );
                    let mut cell_stresses = Vec::new();
                    for c in 0..grid.cell_count() {
                        if grid.material_id_mask[c] == 0 {
                            continue;
                        }
                        if let Some(mid) = mat_id {
                            if grid.material_id_mask[c] != mid {
                                continue;
                            }
                        }
                        if let Some(weight) = profile.weight(grid.cell_position(c)) {
                            // Compressive thermoelastic eigenstress: sigma_laser = -sigma_peak * exp(-d/zeta) * I
                            cell_stresses.push((c, -sigma_peak_pa * weight));
                            has_cell_stresses = true;
                        }
                    }
                    drives.push(CompiledAcousticDrive::ThomsenLaser {
                        t0_s: *t0_s,
                        tau_rise_s: tau_rise_s.max(1.0e-30),
                        tau_cool_s: tau_cool_s.max(1.0e-30),
                        cell_stresses,
                    });
                }
                AcousticDriveIR::HarmonicSurfaceTraction {
                    surface,
                    traction_phasor_pa,
                    ..
                } => {
                    let (norm_axis, sign) = fullmag_ir::fdm_surface_face_code(surface).ok_or_else(|| {
                        EngineError::new(format!("unsupported harmonic surface '{surface}'"))
                    })?;
                    let area_f = grid.vc / grid.cell_m[norm_axis];
                    let mut face_forces = Vec::new();
                    let mut ghost_tractions = Vec::new();

                    let faces = match norm_axis {
                        0 => &grid.faces_x,
                        1 => &grid.faces_y,
                        _ => &grid.faces_z,
                    };
                    let [re_n, im_n] = traction_phasor_pa[norm_axis];
                    if re_n.abs() > 0.0 || im_n.abs() > 0.0 {
                        for (f, info) in faces.iter().enumerate() {
                            if !info.active || info.is_dirichlet || info.outward_sign != sign {
                                continue;
                            }
                            if let Some(mid) = mat_id {
                                let c = if sign > 0 { info.c_minus } else { info.c_plus };
                                if c == usize::MAX || grid.material_id_mask[c] != mid {
                                    continue;
                                }
                            }
                            face_forces.push((norm_axis as u8, f, area_f * re_n, area_f * im_n));
                            has_face_forces = true;
                        }
                    }

                    for (g_idx, &(fam_idx, e_idx)) in grid.ghost_edges.iter().enumerate() {
                        let edge = &grid.edges[fam_idx][e_idx];
                        let (p, q) = edge.family.axes();
                        let matches_q = q == norm_axis && edge.sign_q == sign;
                        let matches_p = p == norm_axis && edge.sign_p == sign;
                        if !matches_q && !matches_p {
                            continue;
                        }
                        if let Some(mid) = mat_id {
                            let mut has_obj = false;
                            for k in 0..edge.n_mech as usize {
                                if grid.material_id_mask[edge.cells[k]] == mid {
                                    has_obj = true;
                                }
                            }
                            if !has_obj {
                                continue;
                            }
                        }
                        let [re_tp, im_tp] = if matches_q {
                            traction_phasor_pa[p]
                        } else {
                            [0.0, 0.0]
                        };
                        let [re_tq, im_tq] = if matches_p {
                            traction_phasor_pa[q]
                        } else {
                            [0.0, 0.0]
                        };
                        if re_tp != 0.0 || im_tp != 0.0 || re_tq != 0.0 || im_tq != 0.0 {
                            ghost_tractions.push((g_idx, re_tp, im_tp, re_tq, im_tq));
                            has_ghost_tractions = true;
                        }
                    }

                    drives.push(CompiledAcousticDrive::Harmonic {
                        face_forces,
                        ghost_tractions,
                    });
                }
            }
        }

        Ok(Self {
            drives,
            has_cell_stresses,
            has_ghost_tractions,
            has_face_forces,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.drives.is_empty()
    }

    /// Potential of the normal face forces applied by the compiled drives at `t_s`.
    /// This mirrors `add_normal_face_forces`: split-face loads remain on the face DOF.
    pub fn face_load_potential_j(
        &self,
        grid: &StaggeredVirieuxGrid,
        t_s: f64,
        ux: &[f64],
        uy: &[f64],
        uz: &[f64],
    ) -> Result<f64, EngineError> {
        if !self.has_face_forces {
            return Ok(0.0);
        }
        let mut potential = 0.0;
        let mut add_force = |axis: u8, face_idx: usize, force_n: f64| {
            let (face, displacement) = match axis {
                0 => (grid.faces_x.get(face_idx), ux.get(face_idx)),
                1 => (grid.faces_y.get(face_idx), uy.get(face_idx)),
                _ => (grid.faces_z.get(face_idx), uz.get(face_idx)),
            };
            if face.is_some_and(|f| f.active && !f.is_dirichlet) {
                potential -= force_n * displacement.copied().unwrap_or(0.0);
            }
        };
        for drive in &self.drives {
            match drive {
                CompiledAcousticDrive::Idt {
                    frequency_hz,
                    phase_rad,
                    envelope,
                    face_forces,
                    ..
                } => {
                    let fac = (2.0 * PI * frequency_hz * t_s + phase_rad).cos()
                        * eval_compiled_time_envelope(envelope.as_ref(), t_s)?;
                    if fac != 0.0 {
                        for &(axis, face_idx, force_unit) in face_forces {
                            add_force(axis, face_idx, fac * force_unit);
                        }
                    }
                }
                CompiledAcousticDrive::Harmonic { face_forces, .. } => {
                    for &(axis, face_idx, re_force, _im_force) in face_forces {
                        add_force(axis, face_idx, re_force);
                    }
                }
                CompiledAcousticDrive::ThomsenLaser { .. } => {}
            }
        }
        Ok(potential)
    }

    /// Evaluate cell thermoelastic drive stresses `sigma_drive(t)` and ghost-edge tangential
    /// tractions at time `t_s`.
    pub fn eval_stresses_and_tractions(
        &self,
        t_s: f64,
        n_cells: usize,
        n_ghosts: usize,
        cell_drive_stress: &mut Vec<[f64; 6]>,
        ghost_tractions: &mut DynamicGhostTractions,
    ) -> Result<(), EngineError> {
        if self.has_cell_stresses {
            cell_drive_stress.resize(n_cells, [0.0; 6]);
            cell_drive_stress.fill([0.0; 6]);
        } else {
            cell_drive_stress.clear();
        }
        if self.has_ghost_tractions {
            ghost_tractions.t_p_on_q.resize(n_ghosts, 0.0);
            ghost_tractions.t_q_on_p.resize(n_ghosts, 0.0);
            ghost_tractions.t_p_on_q.fill(0.0);
            ghost_tractions.t_q_on_p.fill(0.0);
        } else {
            ghost_tractions.t_p_on_q.clear();
            ghost_tractions.t_q_on_p.clear();
        }

        for drive in &self.drives {
            match drive {
                CompiledAcousticDrive::Idt {
                    frequency_hz,
                    phase_rad,
                    envelope,
                    ghost_tractions: gts,
                    ..
                } => {
                    // Per 0700-shared-magnetoelastic-semantics.md:257: cos(2*pi*f*t + phi) * envelope(t)
                    let fac = (2.0 * PI * frequency_hz * t_s + phase_rad).cos()
                        * eval_compiled_time_envelope(envelope.as_ref(), t_s)?;
                    if fac != 0.0 && !gts.is_empty() {
                        for &(g_idx, tp, tq) in gts {
                            ghost_tractions.t_p_on_q[g_idx] += fac * tp;
                            ghost_tractions.t_q_on_p[g_idx] += fac * tq;
                        }
                    }
                }
                CompiledAcousticDrive::ThomsenLaser {
                    t0_s,
                    tau_rise_s,
                    tau_cool_s,
                    cell_stresses,
                } => {
                    if t_s >= *t0_s {
                        let dt = t_s - t0_s;
                        let g = (1.0 - (-dt / tau_rise_s).exp()) * (-dt / tau_cool_s).exp();
                        if g != 0.0 {
                            for &(c, s_peak) in cell_stresses {
                                let s = g * s_peak;
                                cell_drive_stress[c][0] += s;
                                cell_drive_stress[c][1] += s;
                                cell_drive_stress[c][2] += s;
                            }
                        }
                    }
                }
                CompiledAcousticDrive::Harmonic {
                    ghost_tractions: gts,
                    ..
                } => {
                    for &(g_idx, re_tp, _im_tp, re_tq, _im_tq) in gts {
                        ghost_tractions.t_p_on_q[g_idx] += re_tp;
                        ghost_tractions.t_q_on_p[g_idx] += re_tq;
                    }
                }
            }
        }
        Ok(())
    }

    /// Add only the normal forces when the residual already includes ghost-edge work.
    pub(super) fn add_normal_face_forces(
        &self,
        t_s: f64,
        fx: &mut [f64],
        fy: &mut [f64],
        fz: &mut [f64],
    ) -> Result<(), EngineError> {
        if self.has_face_forces {
            for drive in &self.drives {
                match drive {
                    CompiledAcousticDrive::Idt {
                        frequency_hz,
                        phase_rad,
                        envelope,
                        face_forces,
                        ..
                    } => {
                        let fac = (2.0 * PI * frequency_hz * t_s + phase_rad).cos()
                            * eval_compiled_time_envelope(envelope.as_ref(), t_s)?;
                        if fac == 0.0 {
                            continue;
                        }
                        for &(axis, f_idx, force_unit) in face_forces {
                            match axis {
                                0 => fx[f_idx] += fac * force_unit,
                                1 => fy[f_idx] += fac * force_unit,
                                _ => fz[f_idx] += fac * force_unit,
                            }
                        }
                    }
                    CompiledAcousticDrive::Harmonic { face_forces, .. } => {
                        for &(axis, f_idx, re_f, _im_f) in face_forces {
                            match axis {
                                0 => fx[f_idx] += re_f,
                                1 => fy[f_idx] += re_f,
                                _ => fz[f_idx] += re_f,
                            }
                        }
                    }
                    CompiledAcousticDrive::ThomsenLaser { .. } => {}
                }
            }
        }
        Ok(())
    }

    /// Add dynamic normal surface traction forces AND tangential ghost-edge traction work
    /// at time `t_s` onto `(fx, fy, fz)`.
    pub fn add_face_forces(
        &self,
        grid: &StaggeredVirieuxGrid,
        ghost_tractions: &DynamicGhostTractions,
        t_s: f64,
        fx: &mut [f64],
        fy: &mut [f64],
        fz: &mut [f64],
    ) -> Result<(), EngineError> {
        self.add_normal_face_forces(t_s, fx, fy, fz)?;
        if self.has_ghost_tractions
            && ghost_tractions.t_p_on_q.len() == grid.ghost_edges.len()
            && ghost_tractions.t_q_on_p.len() == grid.ghost_edges.len()
        {
            let add_f = |axis: usize, idx: usize, val: f64, fx: &mut [f64], fy: &mut [f64], fz: &mut [f64]| {
                match axis {
                    0 => {
                        if grid.faces_x[idx].active && !grid.faces_x[idx].is_dirichlet {
                            fx[idx] += val;
                        }
                    }
                    1 => {
                        if grid.faces_y[idx].active && !grid.faces_y[idx].is_dirichlet {
                            fy[idx] += val;
                        }
                    }
                    _ => {
                        if grid.faces_z[idx].active && !grid.faces_z[idx].is_dirichlet {
                            fz[idx] += val;
                        }
                    }
                }
            };
            for (g_idx, &(fam_idx, e_idx)) in grid.ghost_edges.iter().enumerate() {
                let tp = ghost_tractions.t_p_on_q[g_idx];
                let tq = ghost_tractions.t_q_on_p[g_idx];
                if tp == 0.0 && tq == 0.0 {
                    continue;
                }
                let e = &grid.edges[fam_idx][e_idx];
                let (p, q) = e.family.axes();
                if tp != 0.0 {
                    let area_q = 2.0 * e.volume / grid.cell_m[q];
                    let fp_in = if e.fp_minus != usize::MAX { e.fp_minus } else { e.fp_plus };
                    if fp_in != usize::MAX {
                        add_f(p, fp_in, area_q * tp, fx, fy, fz);
                    }
                }
                if tq != 0.0 {
                    let area_p = 2.0 * e.volume / grid.cell_m[p];
                    let fq_in = if e.fq_minus != usize::MAX { e.fq_minus } else { e.fq_plus };
                    if fq_in != usize::MAX {
                        add_f(q, fq_in, area_p * tq, fx, fy, fz);
                    }
                }
            }
        }
        Ok(())
    }
}

// ============================================================================
// Deterministic FDT Langevin Thermal Stress & Body-Force Bath (`03` §6.3)
// ============================================================================

/// Cholesky factor `L` (`L L^T = A`, with zero columns for null modes) of a 6x6 PSD matrix.
pub fn cholesky_6x6_psd(a: &[[f64; 6]; 6]) -> [[f64; 6]; 6] {
    let mut l = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..=i {
            let mut sum = a[i][j];
            for k in 0..j {
                sum -= l[i][k] * l[j][k];
            }
            if i == j {
                l[i][j] = if sum > 1.0e-30 { sum.sqrt() } else { 0.0 };
            } else if l[j][j] > 1.0e-30 {
                l[i][j] = sum / l[j][j];
            }
        }
    }
    l
}

/// FDT Langevin thermal bath for mass-proportional and Kelvin–Voigt mechanical damping.
#[derive(Debug, Clone, Default)]
pub struct ThermalMechanicalBath {
    pub enabled: bool,
    pub temperature_k: f64,
    pub seed: u64,
    /// Per-material Cholesky factor `L_eta` of 6x6 Kelvin–Voigt viscosity [Pa^0.5 s^0.5].
    pub mat_eta_cholesky: Vec<[[f64; 6]; 6]>,
    pub has_kv_noise: bool,
}

impl ThermalMechanicalBath {
    /// Native Virieux shear viscosity acts on edges, whereas the tensor load is cell-centered.
    /// A checkerboard edge shear is dissipative and orthogonal to every averaged cell stress.
    /// Accept the matched cell-normal bath; defer a shear bath until the discrete edge
    /// factor, including material interfaces and free-boundary condensation, is implemented.
    pub(crate) fn check_staggered_stress_covariance(&self, grid: &StaggeredVirieuxGrid) -> Result<(), EngineError> {
        if !self.has_kv_noise { return Ok(()); }
        for (index, mat) in grid.materials.iter().enumerate() {
            if !mat.thermal_bath_enabled || !mat.has_viscosity { continue; }
            let shear = if let Some(ps) = &mat.plane_stress {
                ps.eta_tilde_aa[2].iter().any(|&v| v != 0.0)
            } else {
                mat.eta_lab[3..].iter().flatten().any(|&v| v != 0.0)
            };
            if shear && grid.material_id_mask.contains(&((index + 1) as u16)) {
                return Err(EngineError::new("UnsupportedCapability(\"fdm_reference_thermal_shear_covariance_unsupported\"): the edge shear viscosity needs a stochastic edge stress with matching discrete covariance"));
            }
        }
        Ok(())
    }

    pub fn build(plan: &FdmElastodynamicsPlanIR, grid: &StaggeredVirieuxGrid) -> Self {
        let any_mat_thermal = grid.materials.iter().any(|m| m.thermal_bath_enabled);
        let enabled = plan.thermal_temperature_k > 0.0 && any_mat_thermal;
        let mut mat_eta_cholesky = Vec::with_capacity(grid.materials.len());
        let mut has_kv_noise = false;
        for m in &grid.materials {
            if enabled && m.thermal_bath_enabled && m.has_viscosity {
                mat_eta_cholesky.push(cholesky_6x6_psd(&m.eta_lab));
                has_kv_noise = true;
            } else {
                mat_eta_cholesky.push([[0.0; 6]; 6]);
            }
        }
        Self {
            enabled,
            temperature_k: plan.thermal_temperature_k.max(0.0),
            seed: plan.thermal_rng_seed,
            mat_eta_cholesky,
            has_kv_noise,
        }
    }

    /// Generate Kelvin–Voigt stochastic thermal stresses `sigma^th_c = sqrt(2 kB T / (Vc dt)) L_eta xi`
    /// and add into `cell_drive_stress` (when Kelvin–Voigt damping & thermal bath are active).
    pub fn add_kelvin_voigt_thermal_stress(
        &self,
        grid: &StaggeredVirieuxGrid,
        step_id: u64,
        dt: f64,
        cell_stress_out: &mut Vec<[f64; 6]>,
    ) {
        if !self.enabled || !self.has_kv_noise || dt <= 0.0 {
            return;
        }
        let n_cells = grid.cell_count();
        if cell_stress_out.len() != n_cells {
            cell_stress_out.resize(n_cells, [0.0; 6]);
        }
        let pre = (2.0 * KB_J_PER_K * self.temperature_k / (grid.vc * dt)).sqrt();
        for c in 0..n_cells {
            let mid = grid.material_id_mask[c];
            if mid == 0 {
                continue;
            }
            let mat = &grid.materials[(mid - 1) as usize];
            if !mat.thermal_bath_enabled || !mat.has_viscosity {
                continue;
            }
            let l = &self.mat_eta_cholesky[(mid - 1) as usize];
            let base = (c as u64) * 3;
            let (z0, z1) = gaussian_pair(self.seed ^ 0x4b56_5448, step_id, base);
            let (z2, z3) = gaussian_pair(self.seed ^ 0x4b56_5448, step_id, base + 1);
            let (z4, z5) = gaussian_pair(self.seed ^ 0x4b56_5448, step_id, base + 2);
            let z = [z0, z1, z2, z3, z4, z5];
            for i in 0..6 {
                let mut s = 0.0;
                for j in 0..=i {
                    s += l[i][j] * z[j];
                }
                cell_stress_out[c][i] += pre * s;
            }
        }
    }

    /// Scatter the cell-normal stress sample through the transpose of the same
    /// engineering strain operator as the dissipative force. HHT needs the
    /// resulting interval force independently of its deterministic acceleration history.
    pub(crate) fn add_normal_stress_force(&self, grid: &StaggeredVirieuxGrid, step_id: u64, dt: f64,
        mut forces: [&mut [f64]; 3]) {
        if !self.has_kv_noise { return; }
        let mut stress = Vec::new();
        self.add_kelvin_voigt_thermal_stress(grid, step_id, dt, &mut stress);
        for (c, sample) in stress.into_iter().enumerate() {
            let Some(mat) = grid.cell_material(c) else { continue };
            let mut normal = [sample[0], sample[1], sample[2]];
            let dimensions = if let Some(ps) = &mat.plane_stress {
                let transverse = [sample[2], sample[3], sample[4]];
                for a in 0..2 {
                    normal[a] -= (0..3).map(|j| ps.c_ab_c_bb_inv[a][j]*transverse[j]).sum::<f64>();
                }
                2
            } else { 3 };
            let (ix, iy, iz) = (c % grid.nx, (c / grid.nx) % grid.ny, c / (grid.nx*grid.ny));
            for (a, component) in forces.iter_mut().enumerate().take(dimensions) {
                let (lo, hi) = grid.cell_normal_faces(a, ix, iy, iz);
                let force = grid.vc / grid.cell_m[a] * normal[a];
                component[lo] += force;
                component[hi] -= force;
            }
        }
    }

    /// Exact discrete Crank–Nicolson half-kick mass-damping velocity noise impulse
    /// `sigma_half * xi = sqrt(kB T * eta_M * dt / M_f) * xi` for a face DOF.
    /// Dividing by `(1 + 0.25 * eta_M * dt)` in the Crank–Nicolson update yields EXACT
    /// discrete equipartition `<0.5 M_f v^2> = 0.5 kB T` for ANY `dt`!
    #[inline]
    pub fn half_kick_velocity_impulse(
        &self,
        eta_m: f64,
        mass: f64,
        dt: f64,
        step_id: u64,
        half_tag: u64,
        face_global_id: u64,
    ) -> f64 {
        if !self.enabled || eta_m <= 0.0 || mass <= 0.0 || dt <= 0.0 {
            return 0.0;
        }
        let (z, _) = gaussian_pair(
            self.seed ^ (half_tag.wrapping_mul(0x517c_c1b7_2722_0a95)),
            step_id,
            face_global_id,
        );
        (KB_J_PER_K * self.temperature_k * eta_m * dt / mass).sqrt() * z
    }
}
