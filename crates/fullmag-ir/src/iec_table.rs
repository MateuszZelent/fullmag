//! Inline, versioned calibration of a static Ru interface. All quantities are SI.
use crate::IecBindingIR;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IecTablePointIR {
    pub d_m: f64,
    pub j1: f64,
    pub j2: f64,
    /// Absolute bounds in J/m². Missing is different from zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub j1_error: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub j2_error: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IecTableIR {
    pub version: String,
    pub series_id: String,
    pub material: String,
    pub stack: String,
    pub source: String,
    pub conditions: String,
    /// Omit when the source reports only qualitative temperature conditions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_k: Option<f64>,
    pub interpolation: String,
    pub thickness_unit: String,
    pub energy_unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_uncertainty_m: Option<f64>,
    pub points: Vec<IecTablePointIR>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedIecTableIR {
    pub version: String,
    pub series_id: String,
    pub source: String,
    pub stack: String,
    pub conditions: String,
    pub temperature_k: Option<f64>,
    pub law_sha256: String,
    pub interpolation: String,
    pub thickness_m: f64,
    pub bracket_m: [f64; 2],
    pub weights: [f64; 2],
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
    pub thickness_uncertainty_m: Option<f64>,
    /// Bounds cover the calibrated portion of the thickness interval.
    /// Missing coefficient or thickness uncertainty leaves the corresponding bounds unknown.
    #[serde(default)]
    pub clipped_at_domain_boundary: bool,
    pub j1_bounds_j_per_m2: Option<[f64; 2]>,
    pub j2_bounds_j_per_m2: Option<[f64; 2]>,
    pub j1_sign: String,
    pub j2_sign: String,
}

impl IecTableIR {
    /// Conservative field-sweep scale before resolving the physical gap.
    pub fn field_scale_bound(&self) -> f64 {
        self.points
            .iter()
            .map(|p| p.j1.abs() + 2. * p.j2.abs())
            .fold(0., f64::max)
    }

    pub fn validate_binding(
        &self,
        binding: &IecBindingIR,
        is_unique_conductor: impl FnOnce(&str) -> bool,
    ) -> Result<(), String> {
        if binding.version != "table_iec.v1" || binding.requested_kind != "interlayer_exchange" {
            return Err(
                "tabulated IEC requires the table_iec.v1 interlayer_exchange binding".into(),
            );
        }
        let spacer = binding
            .spacer
            .as_ref()
            .ok_or("tabulated IEC requires a physical spacer")?;
        if spacer.material != self.material {
            return Err("IEC series material must match the spacer material".into());
        }
        spacer.validate(is_unique_conductor)?;
        match &spacer.thickness_map {
            Some(map) => map.validate(self),
            None => self.validate(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != "iec_table.v1"
            || self.interpolation != "linear"
            || self.thickness_unit != "m"
            || self.energy_unit != "J/m2"
            || self.material != "Ru"
        {
            return Err("expected iec_table.v1 for Ru, linear interpolation, m and J/m2".into());
        }
        if [&self.series_id, &self.stack, &self.source, &self.conditions]
            .iter()
            .any(|s| s.trim().is_empty())
            || self.temperature_k.is_some_and(|t| !t.is_finite() || t < 0.)
            || self
                .thickness_uncertainty_m
                .is_some_and(|x| !x.is_finite() || x < 0.)
        {
            return Err(
                "invalid IEC series identity, conditions, temperature or thickness uncertainty"
                    .into(),
            );
        }
        if self.points.len() < 2 {
            return Err("at least two IEC thickness samples are required".into());
        }
        let mut previous = 0.0;
        for (i, p) in self.points.iter().enumerate() {
            if !p.d_m.is_finite()
                || p.d_m <= previous
                || (previous > 0. && p.d_m - previous <= 2. * snap_tolerance(p.d_m))
            {
                return Err(format!(
                    "IEC point {i}: expected positive, distinct, increasing thicknesses"
                ));
            }
            for (j, error) in [(p.j1, p.j1_error), (p.j2, p.j2_error)] {
                if !j.is_finite() || error.is_some_and(|e| e < 0. || !(j.abs() + e).is_finite()) {
                    return Err(format!("IEC point {i}: invalid coefficient or uncertainty"));
                }
            }
            previous = p.d_m;
        }
        Ok(())
    }

    /// The digest includes the whole typed input, including unused knots and conditions.
    pub fn resolve(&self, d: f64) -> Result<ResolvedIecTableIR, String> {
        self.validate()?;
        let (lo, hi, u) = self.bracket(d).ok_or_else(|| format!(
            "IEC thickness {d:e} m outside series '{}' domain [{:e}, {:e}] m; extrapolation forbidden",
            self.series_id, self.points[0].d_m, self.points.last().unwrap().d_m
        ))?;
        let a = &self.points[lo];
        let b = &self.points[hi];
        let j1 = lerp(a.j1, b.j1, u);
        let j2 = lerp(a.j2, b.j2, u);
        if !j1.is_finite() || !j2.is_finite() {
            return Err("nonfinite interpolated IEC coefficient".into());
        }
        let (bounds1, bounds2, clipped) = self.uncertainty_bounds([d, d]);
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        Ok(ResolvedIecTableIR {
            version: self.version.clone(),
            series_id: self.series_id.clone(),
            source: self.source.clone(),
            stack: self.stack.clone(),
            conditions: self.conditions.clone(),
            temperature_k: self.temperature_k,
            law_sha256: format!("{:x}", Sha256::digest(bytes)),
            interpolation: self.interpolation.clone(),
            thickness_m: d,
            bracket_m: [a.d_m, b.d_m],
            weights: [1. - u, u],
            j1_j_per_m2: j1,
            j2_j_per_m2: j2,
            thickness_uncertainty_m: self.thickness_uncertainty_m,
            clipped_at_domain_boundary: clipped,
            j1_bounds_j_per_m2: bounds1,
            j2_bounds_j_per_m2: bounds2,
            // The uncalibrated part cannot establish a sign.
            j1_sign: if clipped { "unknown" } else { sign(bounds1) }.into(),
            j2_sign: if clipped { "unknown" } else { sign(bounds2) }.into(),
        })
    }

    /// Interpolate one sample of an already validated series without rehashing the law.
    pub fn sample(&self, d: f64) -> Option<crate::IecSampleIR> {
        let (lo, hi, u) = self.bracket(d)?;
        let a = &self.points[lo];
        let b = &self.points[hi];
        let j1 = lerp(a.j1, b.j1, u);
        let j2 = lerp(a.j2, b.j2, u);
        (j1.is_finite() && j2.is_finite()).then_some(crate::IecSampleIR {
            thickness_m: d,
            j1_j_per_m2: j1,
            j2_j_per_m2: j2,
        })
    }

    fn bracket(&self, d: f64) -> Option<(usize, usize, f64)> {
        if !d.is_finite() || d <= 0. {
            return None;
        }
        if d < self.points.first()?.d_m || d > self.points.last()?.d_m {
            return None;
        }
        let hi = self.points.partition_point(|p| p.d_m < d);
        let lo = hi.saturating_sub(1);
        for i in [lo, hi] {
            if let Some(p) = self.points.get(i) {
                if (d - p.d_m).abs() <= snap_tolerance(p.d_m) {
                    return Some((i, i, 0.));
                }
            }
        }
        if hi == 0 || hi == self.points.len() {
            return None;
        }
        let x = self.points[lo].d_m;
        Some((lo, hi, (d - x) / (self.points[hi].d_m - x)))
    }

    /// Conservative coefficient envelopes over a nominal thickness range.
    /// Only the calibrated portion is evaluated, and clipping is reported.
    /// A missing uncertainty at any required knot leaves that coefficient unknown.
    pub fn uncertainty_bounds(
        &self,
        range: [f64; 2],
    ) -> (Option<[f64; 2]>, Option<[f64; 2]>, bool) {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return (None, None, false);
        };
        let Some(delta) = self.thickness_uncertainty_m else {
            return (None, None, false);
        };
        if !range.iter().all(|d| d.is_finite())
            || range[0] > range[1]
            || range[0] < first.d_m
            || range[1] > last.d_m
        {
            return (None, None, false);
        }
        // The query and the two knot abscissae each carry the same
        // independent absolute bound. At weight u, the error of the
        // interpolated abscissa is bounded by (1-u)*delta + u*delta.
        // Translating both knots together attains either extreme without
        // disturbing their order. The exact relative envelope is +/- 2 delta.
        let left = range[0] - 2. * delta;
        let right = range[1] + 2. * delta;
        let clipped = left < first.d_m || right > last.d_m;
        let interval = [left.max(first.d_m), right.min(last.d_m)];
        (
            self.bounds(interval, |p| (p.j1, p.j1_error)),
            self.bounds(interval, |p| (p.j2, p.j2_error)),
            clipped,
        )
    }

    // Extrema of a piecewise-linear envelope occur at interval ends or enclosed knots.
    fn bounds(
        &self,
        [left, right]: [f64; 2],
        get: impl Fn(&IecTablePointIR) -> (f64, Option<f64>),
    ) -> Option<[f64; 2]> {
        let mut lower = f64::INFINITY;
        let mut upper = f64::NEG_INFINITY;
        let mut include = |x: f64| -> Option<()> {
            // Do not snap interval endpoints to knots here. Even a small
            // interval can depend on an adjacent knot with missing errors.
            let hi = self.points.partition_point(|p| p.d_m < x);
            let (lo, hi, u) = if self.points.get(hi)?.d_m == x {
                (hi, hi, 0.)
            } else {
                let lo = hi.checked_sub(1)?;
                (
                    lo,
                    hi,
                    (x - self.points[lo].d_m) / (self.points[hi].d_m - self.points[lo].d_m),
                )
            };
            let (a, ea) = get(&self.points[lo]);
            let (b, eb) = get(&self.points[hi]);
            lower = lower.min(lerp(a - ea?, b - eb?, u));
            upper = upper.max(lerp(a + ea?, b + eb?, u));
            Some(())
        };
        include(left)?;
        include(right)?;
        for p in &self.points {
            if p.d_m > left && p.d_m < right {
                include(p.d_m)?;
            }
        }
        (lower.is_finite() && upper.is_finite()).then_some([lower, upper])
    }
}

fn snap_tolerance(d: f64) -> f64 {
    128. * f64::EPSILON * d.abs()
}

fn lerp(a: f64, b: f64, u: f64) -> f64 {
    (1. - u) * a + u * b
}

fn sign(bounds: Option<[f64; 2]>) -> &'static str {
    match bounds {
        Some([lo, _]) if lo > 0. => "positive",
        Some([_, hi]) if hi < 0. => "negative",
        Some(_) => "indeterminate",
        None => "unknown",
    }
}

impl crate::CouplingParametersIR {
    pub fn is_iec(&self) -> bool {
        matches!(
            self,
            Self::InterlayerExchange { .. } | Self::InterlayerExchangeTable { .. }
        )
    }
}
