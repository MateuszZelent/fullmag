//! A fixed local IEC thickness field on the physical Ru reference interface.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(deny_unknown_fields)]
pub struct IecThicknessMapIR {
    pub version: String,
    pub interpolation: String,
    pub x_m: Vec<f64>,
    pub y_m: Vec<f64>,
    /// Global XY, one row per Y interval (piecewise_constant) or node (bilinear).
    pub values_m: Vec<Vec<f64>>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct IecSampleIR {
    pub thickness_m: f64,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
}

/// Compact provenance only. The resolved pair operator owns the sample arrays.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ResolvedIecMapIR {
    pub version: String,
    pub interpolation: String,
    pub shape_yx: [usize; 2],
    pub series_id: String,
    pub stack: String,
    pub source: String,
    pub conditions: String,
    pub temperature_k: Option<f64>,
    pub law_sha256: String,
    pub map_sha256: String,
    pub samples_sha256: String,
    pub sampling: String,
    pub sample_count: usize,
    pub thickness_range_m: [f64; 2],
    pub j1_range_j_per_m2: [f64; 2],
    pub j2_range_j_per_m2: [f64; 2],
    /// Coefficient envelopes over the calibrated thickness interval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness_uncertainty_m: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub j1_bounds_j_per_m2: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub j2_bounds_j_per_m2: Option<[f64; 2]>,
    #[serde(default)]
    pub clipped_at_domain_boundary: bool,
}

impl IecThicknessMapIR {
    // The map and the calibration are checked together once before sampling.
    pub fn validate(&self, law: &crate::IecTableIR) -> Result<(), String> {
        if self.version != "ru_thickness_map.v1" {
            return Err("unsupported Ru thickness map version".into());
        }
        let offset = match self.interpolation.as_str() {
            "piecewise_constant" => 1,
            "bilinear" => 0,
            _ => return Err("expected piecewise_constant or bilinear Ru thickness map".into()),
        };
        for axis in [&self.x_m, &self.y_m] {
            if axis.len() < 2
                || !axis.iter().all(|v| v.is_finite())
                || axis
                    .windows(2)
                    .any(|w| !((w[1] - w[0]).is_finite() && w[1] - w[0] > 2e-15))
            {
                return Err(
                    "Ru map axes must be finite and increasing with spacing > 2e-15 m".into(),
                );
            }
        }
        if self.values_m.len() != self.y_m.len() - offset
            || self
                .values_m
                .iter()
                .any(|r| r.len() != self.x_m.len() - offset)
        {
            return Err(
                "Ru map values_m must have shape [y][x] for the selected interpolation".into(),
            );
        }
        law.validate()?;
        for &d in self.values_m.iter().flatten() {
            if law.sample(d).is_none() {
                return Err(format!("Ru map thickness {d:e} m outside the IEC series"));
            }
        }
        Ok(())
    }

    /// Requires a validated grid. Only absorb coordinate roundoff at its outer edges.
    pub fn thickness_at(&self, xy: [f64; 2]) -> Option<f64> {
        fn bracket(axis: &[f64], x: f64) -> Option<(usize, f64)> {
            let (&lo, &hi) = (axis.first()?, axis.last()?);
            if !x.is_finite() || x < lo - 1e-15 || x > hi + 1e-15 {
                return None;
            }
            let x = x.clamp(lo, hi);
            let i = axis
                .partition_point(|v| *v <= x)
                .saturating_sub(1)
                .min(axis.len().checked_sub(2)?);
            Some((i, (x - axis[i]) / (axis[i + 1] - axis[i])))
        }
        let (i, u) = bracket(&self.x_m, xy[0])?;
        let (j, v) = bracket(&self.y_m, xy[1])?;
        let a = self.values_m.get(j)?;
        if self.interpolation == "piecewise_constant" {
            return a.get(i).copied();
        }
        let b = self.values_m.get(j + 1)?;
        // A uniform cell, even at a calibration endpoint, stays bitwise uniform.
        fn lerp(a: f64, b: f64, u: f64) -> f64 {
            if u == 1.0 {
                b
            } else {
                (a + u * (b - a)).clamp(a.min(b), a.max(b))
            }
        }
        let row = |r: &[f64]| -> Option<f64> { Some(lerp(*r.get(i)?, *r.get(i + 1)?, u)) };
        Some(lerp(row(a)?, row(b)?, v))
    }
}

/// Do not allow truncated or non-finite resolved carriers to select scalar execution.
pub fn validate_iec_samples(
    samples: &[IecSampleIR],
    spacer: Option<&crate::ResolvedIecSpacerIR>,
    pairs: usize,
    quadrature: usize,
) -> Result<(), String> {
    let Some(summary) = spacer.and_then(|s| s.spatial.as_ref()) else {
        return if samples.is_empty() {
            Ok(())
        } else {
            Err("IEC samples lack map provenance".into())
        };
    };
    if samples.is_empty()
        || Some(samples.len()) != pairs.checked_mul(quadrature)
        || summary.sample_count != samples.len()
        || samples.iter().any(|s| {
            !s.thickness_m.is_finite()
                || s.thickness_m <= 0.
                || !s.j1_j_per_m2.is_finite()
                || !s.j2_j_per_m2.is_finite()
        })
    {
        return Err("invalid IEC map sample count, thickness or coefficients".into());
    }
    Ok(())
}
