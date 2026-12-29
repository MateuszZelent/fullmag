//! Physical nonmagnetic volume attached to an areal exchange operator.
//! Distances are measured between boundaries, never between voxel centres.
use crate::geometry::{extract_multilayer_geometry, shape_local_bounds, GeometryShape};
use crate::PlanError;
use fullmag_ir::{
    CouplingEndpointIR, CouplingIR, CouplingParametersIR, MagnetIR,
    MixedLayerTopologyCertificateV3IR, ProblemIR, ResolvedIecSpacerIR,
};

// SI, far below a monolayer. Do not silently round a gap to a grid pitch.
const TOL: f64 = 1.0e-15;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= TOL
}

struct Body {
    lo: [f64; 3],
    hi: [f64; 3],
    radii: Option<[f64; 2]>,
}

fn body(problem: &ProblemIR, name: &str) -> Result<Body, String> {
    let mut entries = problem.geometry.entries.iter().filter(|g| g.name() == name);
    let entry = entries
        .next()
        .ok_or_else(|| format!("unknown geometry '{name}'"))?;
    if entries.next().is_some() {
        return Err(format!("ambiguous geometry '{name}'"));
    }
    let g = extract_multilayer_geometry(entry)?;
    let (a, b) = shape_local_bounds(&g.shape).ok_or("missing geometry bounds")?;
    let lo = std::array::from_fn(|k| a[k] + g.translation[k]);
    let hi = std::array::from_fn(|k| b[k] + g.translation[k]);
    if (0..3).any(|k| !lo[k].is_finite() || !hi[k].is_finite() || hi[k] <= lo[k]) {
        return Err(format!("invalid dimensions of '{name}'"));
    }
    let radii = match g.shape {
        GeometryShape::Box { .. } => None,
        GeometryShape::Cylinder { radius, axis, .. } if axis == [0., 0., 1.] => Some([radius; 2]),
        GeometryShape::Cone {
            radius_bottom,
            radius_top,
            axis,
            ..
        } if axis == [0., 0., 1.] => Some([radius_bottom, radius_top]),
        _ => {
            return Err(format!(
                "'{name}': expected a box or a +z axial cylinder/frustum"
            ))
        }
    };
    Ok(Body { lo, hi, radii })
}

fn magnet_geometry<'a>(problem: &'a ProblemIR, magnet: &MagnetIR) -> Result<&'a str, String> {
    problem
        .regions
        .iter()
        .find(|r| r.name == magnet.region)
        .map(|r| r.geometry.as_str())
        .ok_or_else(|| format!("missing region '{}'", magnet.region))
}

fn id(magnet: &MagnetIR) -> &str {
    magnet.object_id.as_deref().unwrap_or(&magnet.name)
}

fn magnet<'a>(problem: &'a ProblemIR, key: &str) -> Result<(&'a MagnetIR, Body), String> {
    let mut candidates = problem
        .magnets
        .iter()
        .filter(|m| m.name == key || id(m) == key);
    let m = candidates
        .next()
        .ok_or_else(|| format!("unknown magnet '{key}'"))?;
    if candidates.next().is_some() {
        return Err(format!("ambiguous magnet '{key}'"));
    }
    Ok((m, body(problem, magnet_geometry(problem, m)?)?))
}

fn covers(lower: &Body, nm: &Body, upper: &Body) -> bool {
    match (lower.radii, nm.radii, upper.radii) {
        (None, None, None) => (0..2).all(|k| {
            close(nm.lo[k], lower.lo[k].max(upper.lo[k]))
                && close(nm.hi[k], lower.hi[k].min(upper.hi[k]))
        }),
        (Some(a), Some(n), Some(b)) => {
            (0..2).all(|k| {
                [lower, upper]
                    .iter()
                    .all(|fm| close((fm.lo[k] + fm.hi[k]) * 0.5, (nm.lo[k] + nm.hi[k]) * 0.5))
            }) && n[0] > 0.
                && n[1] > 0.
                && close(a[1], n[0])
                && close(n[1], b[0])
        }
        _ => false,
    }
}

type Certificate<'a> = (&'a MixedLayerTopologyCertificateV3IR, &'a str);

/// Resolve once for both CPU and CUDA. A table cannot be evaluated from a nominal
/// thickness or used without a geometrically verified nonmagnetic volume.
pub(super) fn coefficients(
    problem: &ProblemIR,
    coupling: &CouplingIR,
    areas: &[f64],
    fem: Option<Certificate<'_>>,
    interface: crate::iec_spatial::Interface<'_>,
) -> Result<
    (
        f64,
        f64,
        Option<ResolvedIecSpacerIR>,
        Vec<fullmag_ir::IecSampleIR>,
    ),
    PlanError,
> {
    let mut spacer = resolve(problem, coupling, areas, fem)?;
    if let CouplingParametersIR::InterlayerExchangeTable { binding, law } = &coupling.parameters {
        if let Some(map) = binding
            .spacer
            .as_ref()
            .and_then(|s| s.thickness_map.as_ref())
        {
            let (summary, samples) = crate::iec_spatial::resolve_spatial(law, map, interface)
                .map_err(|why| PlanError {
                    reasons: vec![format!("IEC '{}': {why}", coupling.coupling_id)],
                })?;
            let physical = spacer.as_mut().ok_or_else(|| PlanError {
                reasons: vec!["local IEC requires a physical Ru volume".into()],
            })?;
            physical.spatial = Some(summary);
            // The local carrier replaces both scalar constants, even for an all-zero law.
            return Ok((0., 0., spacer, samples));
        }
    }
    match (
        &coupling.parameters,
        spacer.as_ref().and_then(|s| s.table.as_ref()),
    ) {
        (CouplingParametersIR::InterlayerExchange { j1, j2, .. }, None) => {
            Ok((*j1, j2.unwrap_or(0.), spacer, Vec::new()))
        }
        (CouplingParametersIR::InterlayerExchangeTable { .. }, Some(t)) => {
            Ok((t.j1_j_per_m2, t.j2_j_per_m2, spacer, Vec::new()))
        }
        _ => Err(PlanError {
            reasons: vec![format!(
                "IEC '{}': unresolved coefficients",
                coupling.coupling_id
            )],
        }),
    }
}

pub(super) fn resolve(
    problem: &ProblemIR,
    coupling: &CouplingIR,
    areas: &[f64],
    fem: Option<Certificate<'_>>,
) -> Result<Option<ResolvedIecSpacerIR>, PlanError> {
    let err = |message: String| PlanError {
        reasons: vec![format!(
            "IEC '{}' {:?} / {:?}: {message}",
            coupling.coupling_id, coupling.source, coupling.target
        )],
    };
    let (binding, table) = match &coupling.parameters {
        CouplingParametersIR::InterlayerExchange {
            binding: Some(binding),
            j2,
            ..
        } => {
            binding
                .validate(*j2, &problem.physics_objects)
                .map_err(err)?;
            (binding, None)
        }
        CouplingParametersIR::InterlayerExchangeTable { binding, law } => {
            law.validate_binding(binding, |id| {
                let mut candidates = problem.physics_objects.iter().filter(|o| o.object_id == id);
                matches!(candidates.next(), Some(obj) if obj.object_type == fullmag_ir::PhysicsObjectTypeIR::Conductor)
                    && candidates.next().is_none()
            }).map_err(err)?;
            if let (Some(bath), Some(series)) = (problem.temperature, law.temperature_k) {
                if bath > 0. && (bath - series).abs() > 1e-9 {
                    return Err(err(format!(
                        "IEC series temperature {series} K disagrees with bath {bath} K"
                    )));
                }
            }
            (binding, Some(law))
        }
        _ => return Ok(None),
    };
    let Some(spacer) = &binding.spacer else {
        return Ok(None);
    };
    let (
        CouplingEndpointIR::Surface { object: a, .. },
        CouplingEndpointIR::Surface { object: b, .. },
    ) = (&coupling.source, &coupling.target)
    else {
        return Err(err("surface endpoints required".into()));
    };
    let obj = problem
        .physics_objects
        .iter()
        .find(|o| o.object_id == spacer.object_id)
        .ok_or_else(|| err("missing conductor".into()))?;
    if problem
        .physics_objects
        .iter()
        .any(|o| o.geometry_id == obj.geometry_id && o.object_id != obj.object_id)
        || problem.magnets.iter().any(|m| {
            id(m) == obj.object_id
                || magnet_geometry(problem, m).ok() == Some(obj.geometry_id.as_str())
        })
        || problem
            .materials
            .iter()
            .any(|m| m.name == spacer.material && m.saturation_magnetisation > 0.)
    {
        return Err(err(
            "ambiguous conductor, magnetic geometry or magnetic spacer material".into(),
        ));
    }
    let nm = body(problem, &obj.geometry_id).map_err(err)?;
    let mut lower = magnet(problem, a).map_err(err)?;
    let mut upper = magnet(problem, b).map_err(err)?;
    if lower.1.lo[2] > upper.1.lo[2] {
        std::mem::swap(&mut lower, &mut upper);
    }
    let z = [lower.1.hi[2], upper.1.lo[2]];
    let d = z[1] - z[0];
    if d <= 0.
        || !close(z[0], nm.lo[2])
        || !close(z[1], nm.hi[2])
        || !close(nm.hi[2] - nm.lo[2], d)
        || spacer.thickness_m.is_some_and(|nominal| !close(d, nominal))
        || !covers(&lower.1, &nm, &upper.1)
    {
        return Err(err(format!(
            "spacer '{}' must fill the facing footprint and gap {d:e} m",
            obj.object_id
        )));
    }
    let low = id(lower.0);
    let high = id(upper.0);
    for other in problem
        .magnets
        .iter()
        .filter(|m| id(m) != low && id(m) != high)
    {
        let bounds = body(problem, magnet_geometry(problem, other).map_err(err)?).map_err(err)?;
        if (0..3).all(|k| bounds.lo[k] < nm.hi[k] - TOL && nm.lo[k] < bounds.hi[k] - TOL) {
            return Err(err(format!("intervening magnetic object '{}'", id(other))));
        }
    }
    let area = areas.iter().sum::<f64>();
    if areas.is_empty() || !area.is_finite() || areas.iter().any(|a| !a.is_finite() || *a <= 0.) {
        return Err(err("invalid active IEC coverage".into()));
    }
    let prism_count = if let Some((cert, marker)) = fem {
        let mut matches = cert
            .spacer_regions
            .iter()
            .filter(|r| r.spacer_id == obj.object_id);
        let region = matches
            .next()
            .ok_or_else(|| err(format!("no certified volume for '{}'", obj.object_id)))?;
        let mut contacts = cert.body_separation_pairs.iter().filter(|p| {
            (p.body_a == low && p.body_b == high) || (p.body_b == low && p.body_a == high)
        });
        let contact = contacts
            .next()
            .ok_or_else(|| err("missing body-pair contact".into()))?;
        if matches.next().is_some()
            || contacts.next().is_some()
            || region.spacer_kind != "metallic_ohmic"
            || region.lower_object_id != low
            || region.upper_object_id != high
            || region.interface_marker_name != marker
            || !close(region.thickness_m, d)
            || !(0..2).all(|k| close(region.z_bounds_m[k], z[k]))
            || region.prism_element_count == 0
            || !region.volume_m3.is_finite()
            || region.volume_m3 <= 0.
            || contact.contact_state != "spacer_coupled"
            || contact.shared_node_count != 0
            || contact.spacer_id.as_deref() != Some(&obj.object_id)
            || contact.interface_marker_name.as_deref() != Some(marker)
            || !close(contact.min_gap_m, d)
        {
            return Err(err(format!(
                "spacer '{}' disagrees with v3 geometry, marker or contact",
                obj.object_id
            )));
        }
        region.prism_element_count
    } else {
        0
    };
    let table = table
        .filter(|_| spacer.thickness_map.is_none())
        .map(|law| {
            // Subtracting translated face coordinates loses precision at the
            // coordinate scale. Only absorb a few ulps at calibration edges.
            let scale = z[0].abs().max(z[1].abs()).max(d);
            let tolerance = (4. * f64::EPSILON * scale).min(TOL);
            let first = law.points.first().ok_or("empty IEC series")?.d_m;
            let last = law.points.last().ok_or("empty IEC series")?.d_m;
            let sample_d = if (d - first).abs() <= tolerance {
                first
            } else if (d - last).abs() <= tolerance {
                last
            } else {
                d
            };
            law.resolve(sample_d)
        })
        .transpose()
        .map_err(err)?;
    Ok(Some(ResolvedIecSpacerIR {
        spatial: None,
        table,
        object_id: obj.object_id.clone(),
        geometry_id: obj.geometry_id.clone(),
        material: spacer.material.clone(),
        lower_object_id: low.into(),
        upper_object_id: high.into(),
        z_bounds_m: z,
        thickness_m: d,
        active_area_m2: area,
        pair_count: areas.len(),
        prism_count,
    }))
}
