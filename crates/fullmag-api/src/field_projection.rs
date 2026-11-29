//! Field projection utilities: component selection, projection, magnitude, and ETag keys.
//!
//! This module is part of the P1 data-plane effort. The handler calls these
//! utilities *outside* the long read-lock so the solver thread is never blocked
//! by serialisation or maths work.

use crate::error::ApiError;

// ── Component selection ──────────────────────────────────────────────────────

/// Canonical component selection parsed from the `component` query parameter.
///
/// Wire aliases:
/// - `"full"` or absent → [`ComponentSelection::Full`]
/// - `"magnitude"` → [`ComponentSelection::Magnitude`]
/// - `"magnitude_squared"` → derived scalar |v|²
/// - `"abs_x"`, `"abs_y"`, `"abs_z"` → derived scalar absolute component
/// - `"x"`, `"y"`, `"z"` → [`ComponentSelection::Index`] (0, 1, 2 respectively)
/// - `"cN"` (N ≥ 0) → [`ComponentSelection::Index(N)`]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentSelection {
    /// Return all components unchanged.
    Full,
    /// Return per-point L2 magnitude (scalar, `nComp=1`).
    Magnitude,
    /// Frobenius norm of an explicitly described flow-major tensor.
    Frobenius,
    /// Spatial flow vector for one explicitly selected spin polarization.
    SpinFlow(usize),
    /// Trace of a symmetric 6-component Voigt tensor (`xx + yy + zz`).
    Trace,
    /// Equivalent von Mises scalar invariant of a symmetric 6-component Voigt tensor:
    /// `sqrt(0.5 * ((xx-yy)^2 + (yy-zz)^2 + (zz-xx)^2 + 6*(yz^2 + xz^2 + xy^2)))`.
    VonMises,
    /// Return per-point squared L2 magnitude (scalar, `nComp=1`).
    MagnitudeSquared,
    /// Return the absolute value of a component by zero-based index.
    AbsIndex(usize),
    /// Return a single component by zero-based index (scalar, `nComp=1`).
    Index(usize),
}

/// Parse the optional `component` query string.
///
/// Returns an error if the alias is known but out of range for `n_comp`, or if
/// the string is completely unrecognised.
pub fn parse_component(input: Option<&str>, n_comp: usize) -> Result<ComponentSelection, ApiError> {
    let raw = match input {
        None | Some("full") => return Ok(ComponentSelection::Full),
        Some(s) => s,
    };

    match raw {
        "magnitude" => Ok(ComponentSelection::Magnitude),
        "magnitude_squared" | "expr:magnitude_squared" | "expr:m2" => {
            Ok(ComponentSelection::MagnitudeSquared)
        }
        "abs_x" | "expr:abs_x" => validate_abs_index(0, n_comp),
        "abs_y" | "expr:abs_y" => validate_abs_index(1, n_comp),
        "abs_z" | "expr:abs_z" => validate_abs_index(2, n_comp),
        "x" => validate_index(0, n_comp),
        "y" => validate_index(1, n_comp),
        "z" => validate_index(2, n_comp),
        other if other.starts_with('c') => {
            let idx_str = &other[1..];
            let idx: usize = idx_str.parse().map_err(|_| {
                ApiError::bad_request(format!(
                    "invalid_component: '{}' is not a valid component alias",
                    other
                ))
            })?;
            validate_index(idx, n_comp)
        }
        other => Err(ApiError::bad_request(format!(
            "invalid_component: '{}' is not a recognised component alias",
            other
        ))),
    }
}

/// Resolve tensor projections from canonical metadata, never from n_comp alone.
pub fn parse_quantity_component(
    input: Option<&str>,
    n_comp: usize,
    tensor: Option<&fullmag_quantities::QuantityTensorDescriptor>,
) -> Result<ComponentSelection, ApiError> {
    let raw = input.unwrap_or("full");
    let voigt_projection = matches!(
        raw,
        "xx" | "yy" | "zz" | "yz" | "xz" | "xy" | "trace" | "von_mises"
    );
    let flow_major_projection = raw == "frobenius" || raw.starts_with("spin_flow_");
    if flow_major_projection || voigt_projection || tensor.is_some() {
        let descriptor = tensor.ok_or_else(|| {
            ApiError::bad_request(
                "invalid_tensor_projection: canonical tensor metadata is required",
            )
        })?;
        if descriptor.supports_symmetric_voigt_6_projections() && n_comp == 6 {
            return match raw {
                "full" => Ok(ComponentSelection::Full),
                "xx" | "c0" => Ok(ComponentSelection::Index(0)),
                "yy" | "c1" => Ok(ComponentSelection::Index(1)),
                "zz" | "c2" => Ok(ComponentSelection::Index(2)),
                "yz" | "c3" => Ok(ComponentSelection::Index(3)),
                "xz" | "c4" => Ok(ComponentSelection::Index(4)),
                "xy" | "c5" => Ok(ComponentSelection::Index(5)),
                "trace" => Ok(ComponentSelection::Trace),
                "von_mises" | "magnitude" => Ok(ComponentSelection::VonMises),
                other => Err(ApiError::bad_request(format!(
                    "invalid_tensor_projection: unsupported SymmetricVoigt6 projection '{other}'; expected xx|yy|zz|yz|xz|xy|trace|von_mises|full"
                ))),
            };
        }
        if !descriptor.supports_flow_major_projections() || n_comp != 9 {
            return Err(ApiError::bad_request(
                "invalid_tensor_projection: unsupported tensor rank, shape, layout, or axes",
            ));
        }
        return match raw {
            "frobenius" | "magnitude" => Ok(ComponentSelection::Frobenius),
            "spin_flow_x" => Ok(ComponentSelection::SpinFlow(0)),
            "spin_flow_y" => Ok(ComponentSelection::SpinFlow(1)),
            "spin_flow_z" => Ok(ComponentSelection::SpinFlow(2)),
            "x" | "y" | "z" | "abs_x" | "abs_y" | "abs_z" => Err(ApiError::bad_request(
                "invalid_tensor_projection: select cN or a spin_flow polarization explicitly",
            )),
            _ => parse_component(input, n_comp),
        };
    }
    parse_component(input, n_comp)
}

fn validate_abs_index(idx: usize, n_comp: usize) -> Result<ComponentSelection, ApiError> {
    validate_index(idx, n_comp).map(|_| ComponentSelection::AbsIndex(idx))
}

fn validate_index(idx: usize, n_comp: usize) -> Result<ComponentSelection, ApiError> {
    if idx < n_comp {
        Ok(ComponentSelection::Index(idx))
    } else {
        Err(ApiError::bad_request(format!(
            "invalid_component: component index {} out of range for n_comp={}",
            idx, n_comp
        )))
    }
}

// ── Projection ───────────────────────────────────────────────────────────────

/// Project `values` (interleaved, `n_comp` floats per point) according to
/// `component`.
///
/// Returns `(result_n_comp, projected_values)`.
///
/// * `Full` → returns the original slice unchanged (`n_comp` unchanged).
/// * `Index(i)` → extracts every i-th value → `nComp=1`.
/// * `Magnitude` → computes L2 norm per point → `nComp=1`.
pub fn project_values(
    values: &[f64],
    n_comp: usize,
    component: &ComponentSelection,
) -> Result<(usize, Vec<f64>), ApiError> {
    if n_comp == 0 {
        return Err(ApiError::internal("field has n_comp=0"));
    }
    if values.len() % n_comp != 0 {
        return Err(ApiError::internal(format!(
            "value count {} is not divisible by n_comp={}",
            values.len(),
            n_comp
        )));
    }

    match component {
        ComponentSelection::Full => Ok((n_comp, values.to_vec())),
        ComponentSelection::Index(idx) => {
            let projected: Vec<f64> = values.iter().skip(*idx).step_by(n_comp).copied().collect();
            Ok((1, projected))
        }
        ComponentSelection::AbsIndex(idx) => {
            let projected: Vec<f64> = values
                .iter()
                .skip(*idx)
                .step_by(n_comp)
                .map(|value| value.abs())
                .collect();
            Ok((1, projected))
        }
        ComponentSelection::Magnitude => Ok((1, magnitude(values, n_comp))),
        ComponentSelection::Frobenius => Ok((
            1,
            values
                .chunks_exact(n_comp)
                .map(|point| point.iter().fold(0.0_f64, |norm, value| norm.hypot(*value)))
                .collect(),
        )),
        ComponentSelection::SpinFlow(spin) => {
            if n_comp != 9 || *spin >= 3 {
                return Err(ApiError::bad_request(
                    "invalid_tensor_projection: spin flow requires nine components",
                ));
            }
            Ok((
                3,
                values
                    .chunks_exact(9)
                    .flat_map(|point| [point[*spin], point[3 + *spin], point[6 + *spin]])
                    .collect(),
            ))
        }
        ComponentSelection::Trace => {
            if n_comp != 6 {
                return Err(ApiError::bad_request(
                    "invalid_tensor_projection: trace requires six SymmetricVoigt6 components",
                ));
            }
            Ok((
                1,
                values
                    .chunks_exact(6)
                    .map(|p| p[0] + p[1] + p[2])
                    .collect(),
            ))
        }
        ComponentSelection::VonMises => {
            if n_comp != 6 {
                return Err(ApiError::bad_request(
                    "invalid_tensor_projection: von_mises requires six SymmetricVoigt6 components",
                ));
            }
            Ok((
                1,
                values
                    .chunks_exact(6)
                    .map(symmetric_voigt6_von_mises)
                    .collect(),
            ))
        }
        ComponentSelection::MagnitudeSquared => Ok((
            1,
            values
                .chunks_exact(n_comp)
                .map(|chunk| chunk.iter().map(|v| v * v).sum::<f64>())
                .collect(),
        )),
    }
}

/// Canonical von Mises equivalent scalar for a 6-component symmetric Voigt tensor
/// ordered `[xx, yy, zz, yz, xz, xy]`.
#[inline]
pub fn symmetric_voigt6_von_mises(p: &[f64]) -> f64 {
    let d01 = p[0] - p[1];
    let d12 = p[1] - p[2];
    let d20 = p[2] - p[0];
    let shear_sq = p[3] * p[3] + p[4] * p[4] + p[5] * p[5];
    (0.5 * (d01 * d01 + d12 * d12 + d20 * d20 + 6.0 * shear_sq))
        .max(0.0)
        .sqrt()
}

/// Compute per-point L2 magnitude from interleaved values.
pub fn magnitude(values: &[f64], n_comp: usize) -> Vec<f64> {
    if n_comp == 0 || values.is_empty() {
        return Vec::new();
    }
    values
        .chunks_exact(n_comp)
        .map(|chunk| chunk.iter().map(|v| v * v).sum::<f64>().sqrt())
        .collect()
}

// ── ETag key ─────────────────────────────────────────────────────────────────

/// Build the raw token (before quoting) for the field vector ETag.
///
/// Format: `fmvp:{quantity_id}:{session_id}:{field_revision}:{domain_generation_id}:{component}:v3`
pub fn component_etag_token(
    quantity_id: &str,
    session_id: &str,
    field_revision: u64,
    domain_generation_id: u64,
    component: &ComponentSelection,
) -> String {
    let comp_str = match component {
        ComponentSelection::Full => "full".to_string(),
        ComponentSelection::Magnitude => "magnitude".to_string(),
        ComponentSelection::Frobenius => "frobenius".to_string(),
        ComponentSelection::SpinFlow(spin) => format!("spin_flow_{}", ["x", "y", "z"][*spin]),
        ComponentSelection::Trace => "trace".to_string(),
        ComponentSelection::VonMises => "von_mises".to_string(),
        ComponentSelection::MagnitudeSquared => "magnitude_squared".to_string(),
        ComponentSelection::AbsIndex(i) => format!("abs_c{}", i),
        ComponentSelection::Index(i) => format!("c{}", i),
    };
    format!("fmvp:{quantity_id}:{session_id}:{field_revision}:{domain_generation_id}:{comp_str}:v3")
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_values() -> Vec<f64> {
        // 4 points, nComp=3
        // p0=[1,0,0], p1=[0,1,0], p2=[0,0,1], p3=[1,2,2]
        vec![
            1.0, 0.0, 0.0, // p0
            0.0, 1.0, 0.0, // p1
            0.0, 0.0, 1.0, // p2
            1.0, 2.0, 2.0, // p3
        ]
    }

    #[test]
    fn parse_full_explicit() {
        let sel = parse_component(Some("full"), 3).unwrap();
        assert_eq!(sel, ComponentSelection::Full);
    }

    #[test]
    fn parse_full_absent() {
        let sel = parse_component(None, 3).unwrap();
        assert_eq!(sel, ComponentSelection::Full);
    }

    #[test]
    fn parse_magnitude() {
        let sel = parse_component(Some("magnitude"), 3).unwrap();
        assert_eq!(sel, ComponentSelection::Magnitude);
    }

    #[test]
    fn parse_derived_component_aliases() {
        assert_eq!(
            parse_component(Some("magnitude_squared"), 3).unwrap(),
            ComponentSelection::MagnitudeSquared
        );
        assert_eq!(
            parse_component(Some("expr:m2"), 3).unwrap(),
            ComponentSelection::MagnitudeSquared
        );
        assert_eq!(
            parse_component(Some("abs_y"), 3).unwrap(),
            ComponentSelection::AbsIndex(1)
        );
    }

    #[test]
    fn parse_x_y_z() {
        assert_eq!(
            parse_component(Some("x"), 3).unwrap(),
            ComponentSelection::Index(0)
        );
        assert_eq!(
            parse_component(Some("y"), 3).unwrap(),
            ComponentSelection::Index(1)
        );
        assert_eq!(
            parse_component(Some("z"), 3).unwrap(),
            ComponentSelection::Index(2)
        );
    }

    #[test]
    fn parse_c_alias() {
        assert_eq!(
            parse_component(Some("c0"), 3).unwrap(),
            ComponentSelection::Index(0)
        );
        assert_eq!(
            parse_component(Some("c1"), 3).unwrap(),
            ComponentSelection::Index(1)
        );
        assert_eq!(
            parse_component(Some("c2"), 3).unwrap(),
            ComponentSelection::Index(2)
        );
    }

    #[test]
    fn parse_c_out_of_range() {
        let err = parse_component(Some("c3"), 3).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn parse_xyz_out_of_range_for_scalar() {
        // scalar field nComp=1 rejects x/y/z that map to index>=1
        let err = parse_component(Some("y"), 1).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn parse_unknown_alias() {
        let err = parse_component(Some("theta"), 3).unwrap_err();
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn project_full() {
        let vals = mock_values();
        let (n, out) = project_values(&vals, 3, &ComponentSelection::Full).unwrap();
        assert_eq!(n, 3);
        assert_eq!(out, vals);
    }

    #[test]
    fn project_x() {
        let vals = mock_values();
        let (n, out) = project_values(&vals, 3, &ComponentSelection::Index(0)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, vec![1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn project_y() {
        let vals = mock_values();
        let (n, out) = project_values(&vals, 3, &ComponentSelection::Index(1)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, vec![0.0, 1.0, 0.0, 2.0]);
    }

    #[test]
    fn project_z() {
        let vals = mock_values();
        let (n, out) = project_values(&vals, 3, &ComponentSelection::Index(2)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, vec![0.0, 0.0, 1.0, 2.0]);
    }

    #[test]
    fn project_magnitude() {
        let vals = mock_values();
        let (n, out) = project_values(&vals, 3, &ComponentSelection::Magnitude).unwrap();
        assert_eq!(n, 1);
        // p0=(1,0,0)->1, p1=(0,1,0)->1, p2=(0,0,1)->1, p3=(1,2,2)->3
        assert!((out[0] - 1.0).abs() < 1e-12);
        assert!((out[1] - 1.0).abs() < 1e-12);
        assert!((out[2] - 1.0).abs() < 1e-12);
        assert!((out[3] - 3.0).abs() < 1e-12);
    }

    #[test]
    fn project_derived_components() {
        let vals = mock_values();
        let (n, out) = project_values(&vals, 3, &ComponentSelection::MagnitudeSquared).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, vec![1.0, 1.0, 1.0, 9.0]);

        let (n, out) = project_values(&vals, 3, &ComponentSelection::AbsIndex(1)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(out, vec![0.0, 1.0, 0.0, 2.0]);
    }

    #[test]
    fn etag_token_format() {
        let tok = component_etag_token("m", "session-17", 91, 42, &ComponentSelection::Magnitude);
        assert_eq!(tok, "fmvp:m:session-17:91:42:magnitude:v3");
    }

    #[test]
    fn etag_token_index() {
        let tok = component_etag_token("H_eff", "session-17", 5, 1, &ComponentSelection::Index(2));
        assert_eq!(tok, "fmvp:H_eff:session-17:5:1:c2:v3");
    }
}
