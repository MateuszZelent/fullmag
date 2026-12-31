//! Estimated stability limit of a fixed time step for the explicit FEM steppers.
//!
//! Section 3.4.1 of
//! `docs/physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md`
//! gives the model, the proof for the exchange part and what the estimate leaves out.

use fullmag_ir::{
    ExecutionMode, FemCellTypeIR, FemPlanIR, IntegratorChoice, ProblemIR, ProvenancePlanIR,
    SettlePipelineIR, SettleStepIR, StudyIR, HYSTERESIS_SETTLE_STEP_DT_SECONDS,
};

use crate::error::PlanError;
use crate::util::MU0;

/// Largest stable `rate * dt` of every solver, rounded down: with precession (`None`: it depends
/// on the damping), and without precession.
const LIMITS: [(IntegratorChoice, &str, Option<f64>, f64); 4] = [
    (IntegratorChoice::Heun, "heun", None, 2.0),
    (IntegratorChoice::Rk23, "rk23", Some(1.7320508), 2.5127),
    (IntegratorChoice::Rk4, "rk4", Some(2.8284271), 2.7852),
    (IntegratorChoice::Rk45, "rk45", None, 3.3065),
];

/// Amplification polynomial of the accepted Dormand-Prince solution, constant term first.
const RK45: [f64; 7] = [
    1.0,
    1.0,
    1.0 / 2.0,
    1.0 / 6.0,
    1.0 / 24.0,
    1.0 / 120.0,
    1.0 / 600.0,
];

/// Passes of the weight iteration. The bound holds after every pass and gets sharper.
const PASSES: usize = 32;

const UNUSABLE: &str = "the magnetic cells or their material values are not usable";
const MISFIT: &str = "a material field does not fit the mesh";

/// Explicit LLG step of fixed size.
#[derive(Debug, PartialEq)]
struct FixedStep {
    size_s: f64,
    /// Damping of a settle step. `None` keeps the damping of the material.
    damping: Option<f64>,
    precession: bool,
}

/// Fastest linear wave of the resolved mesh.
struct FastestWave {
    /// Angular rate in 1/s: exchange alone (a proven bound except for distorted prisms), and all
    /// fields together (an estimate).
    exchange_rate: f64,
    rate: f64,
    /// Damping of every magnetic node.
    damping: Vec<f64>,
}

/// Compare the fixed steps of a plan with the estimated stability limit of linear waves.
///
/// Strict mode refuses a step above the limit. The other modes go on with a warning.
pub(crate) fn check_fixed_step(
    problem: &ProblemIR,
    plan: &FemPlanIR,
    notes: &mut Vec<String>,
) -> Result<(), PlanError> {
    let steps = fixed_steps(&problem.study, plan);
    if steps.is_empty() {
        return Ok(());
    }
    let warning = ProvenancePlanIR::WARNING;
    let known = if sweep_can_replace_solver(&problem.study, plan) {
        Err("a tunnel barrier sweep can use another solver or keep the precession".to_string())
    } else {
        LIMITS
            .iter()
            .position(|limit| plan.integrator == Some(limit.0))
            .ok_or_else(|| "no limit is known for this solver".to_string())
            .and_then(|solver| Ok((solver, fastest_wave(plan)?)))
    };
    let (solver, wave) = match known {
        Ok(known) => known,
        Err(reason) => {
            notes.push(format!(
                "{warning}FEM-CPU-NUM-002 the fixed timestep is not checked against a stability limit: {reason}"
            ));
            return Ok(());
        }
    };
    for step in steps {
        let own = step.damping.map(|damping| vec![damping]);
        let damping = own.as_ref().unwrap_or(&wave.damping);
        let lowest = damping.iter().copied().fold(f64::INFINITY, f64::min);
        // Without precession a wave only decays, with a / (1 + a²) of its angular rate.
        let decay = damping
            .iter()
            .map(|a| a / (1.0 + a * a))
            .fold(0.0, f64::max);
        if !step.precession && decay <= 0.0 {
            notes.push(format!(
                "{warning}FEM-CPU-NUM-002 the fixed timestep {:.6e} s is not checked against a stability limit: without precession and damping the magnetization does not change",
                step.size_s
            ));
            continue;
        }
        // The damping that sets the limits below.
        let (which, governing) = if step.precession {
            ("lowest damping", lowest)
        } else {
            let fastest = damping
                .iter()
                .copied()
                .find(|a| a / (1.0 + a * a) == decay)
                .unwrap_or(lowest);
            ("damping with the fastest decay", fastest)
        };
        let limits = LIMITS.map(|(integrator, name, any_damping, overdamped)| {
            let limit = if step.precession {
                any_damping.unwrap_or_else(|| product_at(integrator, lowest)) / wave.rate
            } else {
                overdamped / (decay * wave.rate)
            };
            (name, limit)
        });
        let (name, limit) = limits[solver];
        let stable = step.size_s <= limit;
        let side = if stable { "inside" } else { "above" };
        let advice = if stable {
            ""
        } else if limit > 0.0 {
            "Use a smaller fixed timestep or another solver. "
        } else {
            "Without damping this solver has no stable step, use another one. "
        };
        // The factor rounds the printed limits down, so a script can use them.
        let list = limits
            .map(|(name, limit)| {
                if limit > 0.0 {
                    format!("{name} {:.3e} s", 0.9995 * limit)
                } else {
                    format!("{name} none")
                }
            })
            .join(", ");
        let text = format!(
            "FEM-CPU-NUM-002 the fixed timestep {:.6e} s is {side} the estimated stability limit of {name} on this mesh. {advice}Estimated limits: {list} ({which} {governing:.1e}). The estimate is for linear spin waves with exchange ({:.3e} 1/s, a proven bound except for distorted prisms), the uniform applied field, the demagnetizing field and anisotropy (all together {:.3e} 1/s). It leaves out regional and time-dependent drives, the field of a hysteresis loop, DMI, spin torques, thermal noise and the thermal steps of a hysteresis supervisor. It says nothing about accuracy, thermal statistics or transient growth",
            step.size_s, wave.exchange_rate, wave.rate,
        );
        if stable {
            notes.push(text);
        } else if problem.validation_profile.execution_mode == ExecutionMode::Strict {
            return Err(PlanError {
                reasons: vec![format!(
                    "{text}. Strict mode refuses this step, extended and hybrid mode go on with a warning"
                )],
            });
        } else {
            notes.push(format!("{warning}{text}"));
        }
    }
    Ok(())
}

/// The sweep session of a tunnel barrier replaces every solver except Heun, RK4 and RK23, and it
/// keeps the precession in some settle steps. See `PersistentFemMtjSession::create`.
fn sweep_can_replace_solver(study: &StudyIR, plan: &FemPlanIR) -> bool {
    let barrier = plan
        .mtj_interfaces
        .as_ref()
        .is_some_and(|interfaces| interfaces.tunnel_transport.is_some());
    let kept = matches!(
        plan.integrator,
        Some(IntegratorChoice::Heun | IntegratorChoice::Rk4 | IntegratorChoice::Rk23)
    );
    barrier && (!kept || matches!(study, StudyIR::Hysteresis { .. }))
}

/// Fixed LLG steps of the plan. Adaptive runs, energy minimizers and static probes have none.
fn fixed_steps(study: &StudyIR, plan: &FemPlanIR) -> Vec<FixedStep> {
    if plan.time_stage.static_field_probe.is_some() {
        return Vec::new();
    }
    let StudyIR::Hysteresis {
        settle_pipeline, ..
    } = study
    else {
        let step = plan.fixed_timestep.map(|size_s| FixedStep {
            size_s,
            damping: None,
            precession: plan.relaxation.is_none(),
        });
        return step.into_iter().collect();
    };
    // Settle steps run without precession and with their own damping. Without any time step the
    // runner uses its default.
    let default_s = plan
        .adaptive_timestep
        .is_none()
        .then_some(HYSTERESIS_SETTLE_STEP_DT_SECONDS);
    let settle = |size_s: Option<f64>, damping: f64| {
        size_s.or(plan.fixed_timestep).or(default_s).map(|size_s| FixedStep {
            size_s,
            damping: Some(damping),
            precession: false,
        })
    };
    let from_step = |step: &SettleStepIR| match step {
        SettleStepIR::Relax {
            method,
            alpha: damping,
            timestep_s,
            ..
        }
        | SettleStepIR::DynamicsSettle {
            method,
            damping,
            timestep_s,
            ..
        } if matches!(method.as_str(), "llg_overdamped" | "heun_dynamics_settle") => {
            settle(*timestep_s, *damping)
        }
        _ => None,
    };
    match settle_pipeline {
        // The runner uses one overdamped relaxation with damping 1.
        None => settle(None, 1.0).into_iter().collect(),
        Some(SettlePipelineIR::Sequence { steps }) => steps.iter().filter_map(from_step).collect(),
        Some(SettlePipelineIR::Tree { default, branches }) => std::iter::once(default)
            .chain(branches.iter().map(|branch| &branch.run))
            .filter_map(from_step)
            .collect(),
    }
}

/// Largest stable `rate * dt` with precession for Heun or RK45. It grows with the damping, so the
/// lowest damping gives the limit of the whole magnet.
fn product_at(integrator: IntegratorChoice, damping: f64) -> f64 {
    let a = damping;
    let grows = |x: f64| match integrator {
        // |R|² > 1 for Heun without its common factor: exact for weak damping.
        IntegratorChoice::Heun => ((x - 4.0 * a) * x + 8.0 * a * a) * x > 8.0 * a * (1.0 + a * a),
        _ => amplification(&RK45, a, x) > 1.0,
    };
    // Both limits are unique and lie below 3.5 (1 + a). `stable` never grows.
    let (mut stable, mut unstable) = (0.0, 3.5 * (1.0 + a));
    for _ in 0..60 {
        let middle = 0.5 * (stable + unstable);
        if grows(middle) {
            unstable = middle;
        } else {
            stable = middle;
        }
    }
    stable
}

/// |R(z)| of one step for a precessing wave, z = x (i - a) / (1 + a²).
fn amplification(polynomial: &[f64], a: f64, x: f64) -> f64 {
    let (re, im) = (-a * x / (1.0 + a * a), x / (1.0 + a * a));
    let (sum_re, sum_im) = polynomial.iter().rev().fold((0.0, 0.0), |(p, q), c| {
        (p * re - q * im + c, p * im + q * re)
    });
    f64::hypot(sum_re, sum_im)
}

/// One finite value for every node or every cell.
fn fits(field: &[f64], count: usize) -> bool {
    field.len() == count && field.iter().all(|value| value.is_finite())
}

/// Rate of the fastest linear wave, or the reason why it is not known.
fn fastest_wave(plan: &FemPlanIR) -> Result<FastestWave, String> {
    let material = &plan.material;
    let nodal = [
        &material.ms_field,
        &material.a_field,
        &material.a_perp_field,
        &material.alpha_field,
        &material.ku_field,
        &material.ku2_field,
        &material.kc1_field,
        &material.kc2_field,
        &material.kc3_field,
    ];
    let reason = if !plan.enable_exchange {
        "exchange is off"
    } else if plan.llb.is_some() {
        "the LLB equation is not covered"
    } else if plan.is_p2_magnetization() || plan.mesh.quadratic_geometry.is_some() {
        "only first-order cells are covered"
    } else if plan.use_consistent_mass == Some(true) {
        "only the lumped mass matrix is covered"
    } else if nodal
        .into_iter()
        .flatten()
        .any(|field| !fits(field, plan.mesh.nodes.len()))
    {
        MISFIT
    } else {
        ""
    };
    if !reason.is_empty() {
        return Err(reason.to_string());
    }
    let (_, magnetic) = crate::nonlinear_auto_oscillator_magnetic_masks(plan)
        .map_err(|_| "the magnetic cells are unknown".to_string())?;
    let exchange = ExchangeOperator::assemble(plan, &magnetic)?;

    let at = |field: &Option<Vec<f64>>, scalar: Option<f64>, node: usize| {
        field
            .as_ref()
            .map_or(scalar.unwrap_or(0.0), |values| values[node])
            .abs()
    };
    let (mut saturation, mut anisotropy) = (0.0_f64, 0.0_f64);
    let mut damping = Vec::new();
    for (node, (moment, volume)) in exchange.moment.iter().zip(&exchange.volume).enumerate() {
        if *moment > 0.0 {
            let ms = moment / volume;
            let constants = at(&material.ku_field, material.uniaxial_anisotropy, node)
                + 2.0 * at(&material.ku2_field, material.uniaxial_anisotropy_k2, node)
                + at(&material.kc1_field, material.cubic_anisotropy_kc1, node)
                + at(&material.kc2_field, material.cubic_anisotropy_kc2, node)
                + at(&material.kc3_field, material.cubic_anisotropy_kc3, node);
            saturation = saturation.max(ms);
            anisotropy = anisotropy.max(2.0 * constants / (MU0 * ms));
            damping.push(at(&material.alpha_field, Some(material.damping), node));
        }
    }
    let applied = plan.external_field.map_or(0.0, |field| {
        field.iter().map(|value| value * value).sum::<f64>().sqrt()
    });
    // Ms for the field of the wave, which is a bound, and Ms for the static field, which is an
    // estimate: near edges and corners the static field can be larger.
    let demag = if plan.enable_demag {
        2.0 * saturation
    } else {
        0.0
    };
    let exchange_rate = plan.gyromagnetic_ratio * exchange.field_bound();
    let rate = exchange_rate + plan.gyromagnetic_ratio * (applied + demag + anisotropy);
    if !(exchange_rate > 0.0 && rate.is_finite()) {
        return Err(UNUSABLE.to_string());
    }
    Ok(FastestWave {
        exchange_rate,
        rate,
        damping,
    })
}

/// Exchange stiffness and lumped mass of the magnetic nodes.
struct ExchangeOperator {
    /// Magnetic moment in A m² and volume in m³ of every node.
    moment: Vec<f64>,
    volume: Vec<f64>,
    /// Stiffness in J: diagonal, and one entry for every pair of connected nodes.
    diagonal: Vec<f64>,
    pairs: Vec<(u32, u32, f64)>,
}

impl ExchangeOperator {
    fn assemble(plan: &FemPlanIR, magnetic: &[bool]) -> Result<Self, String> {
        let (mesh, material) = (&plan.mesh, &plan.material);
        // The same choice of cell values as in the native runner.
        let interfaces = plan.mtj_interfaces.as_ref();
        let cell_ms = plan.ms_element_field.as_deref().or_else(|| {
            interfaces
                .filter(|_| material.ms_field.is_none())
                .and_then(|mtj| mtj.ms_element_field.as_deref())
        });
        let cell_a = plan.a_element_field.as_deref().or_else(|| {
            interfaces
                .filter(|_| material.a_field.is_none())
                .and_then(|mtj| mtj.a_element_field.as_deref())
        });
        let mut cell_fields = [cell_ms, cell_a].into_iter().flatten();
        if cell_fields.any(|field| !fits(field, mesh.cells.len())) {
            return Err(MISFIT.to_string());
        }
        let across = material.exchange_stiffness_perp.unwrap_or(0.0);
        let (tet, prism) = (tet_points(), prism_points());
        let count = mesh.nodes.len();
        let mut operator = Self {
            moment: vec![0.0; count],
            volume: vec![0.0; count],
            diagonal: vec![0.0; count],
            pairs: Vec::new(),
        };
        for (cell, cell_type) in mesh.cells.types.iter().enumerate() {
            if !magnetic[cell] {
                continue;
            }
            let nodes = mesh
                .cells
                .item_nodes(cell)
                .filter(|nodes| nodes.len() == cell_type.arity())
                .ok_or("a magnetic cell has a wrong number of nodes")?;
            let value = |cells: Option<&[f64]>, field: &Option<Vec<f64>>, scalar, node: u32| match (
                cells, field,
            ) {
                (Some(values), _) => values[cell],
                (None, Some(values)) => values[node as usize],
                (None, None) => scalar,
            };
            let corners: Vec<[f64; 3]> = nodes
                .iter()
                .map(|node| mesh.nodes[*node as usize])
                .collect();
            let constants = nodes.iter().map(|node| {
                let a = value(
                    cell_a,
                    &material.a_field,
                    material.exchange_stiffness,
                    *node,
                );
                a.max(value(None, &material.a_perp_field, across, *node))
            });
            let (points, constant) = match cell_type {
                // The mean is exact, the gradients do not change inside a tetrahedron.
                FemCellTypeIR::Tet4 => (&tet, constants.sum::<f64>() / 4.0),
                // The six points are exact only for a constant value. The largest value of the
                // nodes can only raise the bound.
                FemCellTypeIR::Prism6 => (&prism, constants.fold(0.0, f64::max)),
                _ => return Err("only magnetic tetrahedra and prisms are covered".to_string()),
            };
            let (stiffness, volumes) = cell_matrices(points, &corners);
            for (i, node) in nodes.iter().enumerate() {
                let scalar = material.saturation_magnetisation;
                let ms = value(cell_ms, &material.ms_field, scalar, *node);
                let row = *node as usize;
                operator.volume[row] += volumes[i];
                operator.moment[row] += volumes[i] * ms;
                operator.diagonal[row] += constant * stiffness[i][i];
                for (j, other) in nodes[..i].iter().enumerate() {
                    let entry = constant * stiffness[i][j];
                    operator
                        .pairs
                        .push((*node.min(other), *node.max(other), entry));
                }
            }
        }
        if !operator
            .moment
            .iter()
            .chain(&operator.diagonal)
            .all(|value| value.is_finite() && *value >= 0.0)
        {
            return Err(UNUSABLE.to_string());
        }
        operator.pairs.sort_unstable_by_key(|pair| (pair.0, pair.1));
        operator.pairs.dedup_by(|next, kept| {
            let same = (next.0, next.1) == (kept.0, kept.1);
            if same {
                kept.2 += next.2;
            }
            same
        });
        Ok(operator)
    }

    /// Upper bound in A/m of the exchange field per unit deviation of `m`.
    ///
    /// For all positive weights v, max_i sum_j |K_ij| v_j / (W_i v_i) is not below the largest
    /// eigenvalue. The iteration moves v to the best weights.
    fn field_bound(&self) -> f64 {
        let mut weights: Vec<f64> = self
            .moment
            .iter()
            .map(|moment| {
                if *moment > 0.0 {
                    1.0 / moment.sqrt()
                } else {
                    0.0
                }
            })
            .collect();
        let mut bound = f64::INFINITY;
        for _ in 0..PASSES {
            let mut image: Vec<f64> = self
                .diagonal
                .iter()
                .zip(&weights)
                .map(|(k, v)| k * v)
                .collect();
            for &(first, second, k) in &self.pairs {
                let (first, second) = (first as usize, second as usize);
                image[first] += k.abs() * weights[second];
                image[second] += k.abs() * weights[first];
            }
            let mut largest = (0.0_f64, 0.0_f64);
            for ((value, weight), moment) in image.iter_mut().zip(&weights).zip(&self.moment) {
                if *moment > 0.0 {
                    *value /= moment;
                    largest = (largest.0.max(*value / weight), largest.1.max(*value));
                }
            }
            bound = bound.min(largest.0);
            for (weight, value) in weights.iter_mut().zip(&image) {
                if *weight > 0.0 {
                    // The floor keeps every weight positive.
                    *weight = (value / largest.1).max(1e-12);
                }
            }
        }
        2.0 * bound / MU0
    }
}

/// Integration point of a reference cell.
struct Point {
    weight: f64,
    shape: Vec<f64>,
    /// Derivatives of the shape functions along the reference axes.
    slope: Vec<[f64; 3]>,
}

fn tet_points() -> Vec<Point> {
    vec![Point {
        weight: 1.0 / 6.0,
        shape: vec![0.25; 4],
        slope: vec![[-1.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    }]
}

fn prism_points() -> Vec<Point> {
    let q = 1.0 / 3.0_f64.sqrt();
    let triangle = [
        (1.0 / 6.0, 1.0 / 6.0),
        (2.0 / 3.0, 1.0 / 6.0),
        (1.0 / 6.0, 2.0 / 3.0),
    ];
    [-q, q]
        .into_iter()
        .flat_map(|t| triangle.map(|(r, s)| (r, s, t)))
        .map(|(r, s, t)| {
            let (u, low, high) = (1.0 - r - s, 0.5 * (1.0 - t), 0.5 * (1.0 + t));
            Point {
                weight: 1.0 / 6.0,
                shape: vec![u * low, r * low, s * low, u * high, r * high, s * high],
                slope: vec![
                    [-low, -low, -0.5 * u],
                    [low, 0.0, -0.5 * r],
                    [0.0, low, -0.5 * s],
                    [-high, -high, 0.5 * u],
                    [high, 0.0, 0.5 * r],
                    [0.0, high, 0.5 * s],
                ],
            }
        })
        .collect()
}

/// Stiffness in m for the exchange constant 1, and node volumes in m³ of one cell.
fn cell_matrices(points: &[Point], corners: &[[f64; 3]]) -> ([[f64; 6]; 6], [f64; 6]) {
    let (mut stiffness, mut volumes) = ([[0.0; 6]; 6], [0.0; 6]);
    for point in points {
        let mut rows = [[0.0; 3]; 3];
        for (corner, slope) in corners.iter().zip(&point.slope) {
            for (row, slope) in rows.iter_mut().zip(slope) {
                for (entry, position) in row.iter_mut().zip(corner) {
                    *entry += slope * position;
                }
            }
        }
        let faces = [
            cross(rows[1], rows[2]),
            cross(rows[2], rows[0]),
            cross(rows[0], rows[1]),
        ];
        let determinant = dot(rows[0], faces[0]);
        let volume = point.weight * determinant.abs();
        let gradients: Vec<[f64; 3]> = point
            .slope
            .iter()
            .map(|slope| {
                let along = |axis: usize| dot(*slope, faces.map(|face| face[axis])) / determinant;
                [along(0), along(1), along(2)]
            })
            .collect();
        for (i, first) in gradients.iter().enumerate() {
            volumes[i] += volume * point.shape[i];
            for (j, second) in gradients[..=i].iter().enumerate() {
                stiffness[i][j] += volume * dot(*first, *second);
            }
        }
    }
    (stiffness, volumes)
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[cfg(test)]
mod tests {
    use fullmag_ir::{
        FemConnectivityIR, MaterialIR, MeshIR, RelaxStopIR, RelaxationAlgorithmIR,
        RelaxationControlIR,
    };

    use super::*;

    const HEUN: [f64; 3] = [1.0, 1.0, 1.0 / 2.0];
    const RK4: [f64; 5] = [1.0, 1.0, 1.0 / 2.0, 1.0 / 6.0, 1.0 / 24.0];

    /// One right tetrahedron with weak damping. Its fastest exchange wave has the eigenvalue
    /// 16 / edge². An edge of 13.136 nm gives 149.4 GHz, the value of a garnet mesh with 16 nm.
    fn tetrahedron(edge: f64) -> FemPlanIR {
        FemPlanIR {
            mesh: MeshIR {
                nodes: vec![
                    [0.0; 3],
                    [edge, 0.0, 0.0],
                    [0.0, edge, 0.0],
                    [0.0, 0.0, edge],
                ],
                cells: FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
                element_markers: vec![1],
                ..MeshIR::default()
            },
            material: MaterialIR {
                saturation_magnetisation: 139e3,
                exchange_stiffness: 4e-12,
                damping: 1e-3,
                ..MaterialIR::default()
            },
            enable_exchange: true,
            gyromagnetic_ratio: 2.211e5,
            integrator: Some(IntegratorChoice::Heun),
            ..FemPlanIR::default()
        }
    }

    /// The same tetrahedron with the demagnetizing field and 15 mT.
    fn garnet(integrator: IntegratorChoice, damping: f64) -> FemPlanIR {
        let mut plan = tetrahedron(13.136e-9);
        plan.integrator = Some(integrator);
        plan.material.damping = damping;
        plan.enable_demag = true;
        plan.external_field = Some([0.0, -0.015 / MU0, 0.0]);
        plan
    }

    /// One straight prism over a right triangle.
    fn prism(edge: f64, height: f64) -> FemPlanIR {
        let mut plan = tetrahedron(edge);
        plan.mesh.nodes = [0.0, height]
            .into_iter()
            .flat_map(|z| [[0.0, 0.0, z], [edge, 0.0, z], [0.0, edge, z]])
            .collect();
        plan.mesh.cells = FemConnectivityIR {
            types: vec![FemCellTypeIR::Prism6],
            offsets: vec![0, 6],
            nodes: (0..6).collect(),
            global_ordinals: vec![0],
            mesh_parts: Vec::new(),
        };
        plan
    }

    fn check(mode: ExecutionMode, plan: &FemPlanIR, step_s: f64) -> Result<Vec<String>, PlanError> {
        let mut problem = ProblemIR::bootstrap_example();
        problem.validation_profile.execution_mode = mode;
        let mut plan = plan.clone();
        plan.fixed_timestep = Some(step_s);
        let mut notes = Vec::new();
        check_fixed_step(&problem, &plan, &mut notes)?;
        Ok(notes)
    }

    fn strict_accepts(plan: &FemPlanIR, step_s: f64) -> bool {
        check(ExecutionMode::Strict, plan, step_s).is_ok()
    }

    fn close(value: f64, expected: f64, tolerance: f64) -> bool {
        (value - expected).abs() <= tolerance * expected.abs()
    }

    #[test]
    fn heun_and_rk45_limits_match_the_exact_roots() {
        for (damping, heun, rk45) in [
            (0.0, 0.0, 0.99718900863),
            (1e-4, 0.09296501433, 1.11311882869),
            (1e-3, 0.20132890617, 1.38090840650),
            (1e-2, 0.44401770398, 1.87220988794),
            (0.1, 1.05288599463, 2.69266275501),
            (0.5, 2.15091108434, 3.78499496218),
        ] {
            assert!(close(
                product_at(IntegratorChoice::Heun, damping),
                heun,
                1e-10
            ));
            assert!(close(
                product_at(IntegratorChoice::Rk45, damping),
                rk45,
                1e-10
            ));
        }
    }

    #[test]
    fn every_solver_has_its_own_limit() {
        for (integrator, accepted_ps, refused_ps) in [
            (IntegratorChoice::Heun, 0.15, 0.5),
            (IntegratorChoice::Rk23, 1.7, 1.8),
            (IntegratorChoice::Rk4, 2.5, 3.3),
            (IntegratorChoice::Rk45, 1.3, 1.5),
        ] {
            let plan = garnet(integrator, 1e-3);
            assert!(strict_accepts(&plan, accepted_ps * 1e-12), "{integrator:?}");
            assert!(!strict_accepts(&plan, refused_ps * 1e-12), "{integrator:?}");
        }
        // One Heun step makes a wave of 153.3 GHz smaller at 0.15 ps and larger at 0.5 ps.
        let factor =
            |step_s: f64| amplification(&HEUN, 1e-3, 2.0 * std::f64::consts::PI * 153.3e9 * step_s);
        assert!(close(factor(0.15e-12), 0.9999085, 1e-6));
        assert!(close(factor(0.5e-12), 1.0061685, 1e-6));
    }

    #[test]
    fn strict_mode_refuses_the_step_and_the_other_modes_warn() {
        let plan = garnet(IntegratorChoice::Rk4, 1e-3);
        let error = check(ExecutionMode::Strict, &plan, 3.3e-12).expect_err("above the limit");
        let mut texts = vec![error.reasons.join(" ")];
        for mode in [ExecutionMode::Extended, ExecutionMode::Hybrid] {
            let notes = check(mode, &plan, 3.3e-12).expect("a warning does not stop the run");
            assert_eq!(notes.len(), 1);
            texts.push(
                notes[0]
                    .strip_prefix(ProvenancePlanIR::WARNING)
                    .expect("the user has to see this note")
                    .to_string(),
            );
        }
        for text in texts {
            assert!(text.contains("3.300000e-12 s is above the estimated stability limit of rk4"));
            for limit in ["heun 2.00", "rk23 1.72", "rk4 2.81", "rk45 1.37"] {
                assert!(text.contains(limit), "{limit}: {text}");
            }
        }
        // A step below the limit leaves a note, not a warning.
        let notes = check(ExecutionMode::Strict, &plan, 2.5e-12).expect("below the limit");
        assert!(notes[0].contains("is inside the estimated stability limit of rk4"));
        assert!(!notes[0].starts_with(ProvenancePlanIR::WARNING));
    }

    #[test]
    fn heun_has_no_stable_step_without_damping() {
        let error = check(
            ExecutionMode::Strict,
            &garnet(IntegratorChoice::Heun, 0.0),
            1e-18,
        )
        .expect_err("a wave without damping grows in every Heun step");
        assert!(error.reasons[0].contains("Without damping this solver has no stable step"));
        assert!(error.reasons[0].contains("heun none, rk23 "));
        assert!(strict_accepts(&garnet(IntegratorChoice::Rk4, 0.0), 2.5e-12));
    }

    #[test]
    fn rk4_limit_holds_for_a_range_of_damping() {
        // Above sqrt(8) a wave still decays at damping 0.2 and grows at 0.4.
        assert!(close(amplification(&RK4, 0.2, 2.98), 0.948921, 1e-6));
        assert!(close(amplification(&RK4, 0.4, 2.98), 1.043257, 1e-6));
        let mut plan = tetrahedron(1e-8);
        plan.integrator = Some(IntegratorChoice::Rk4);
        plan.material.alpha_field = Some(vec![0.2, 0.3, 0.4, 0.5]);
        let rate = fastest_wave(&plan).unwrap().rate;
        assert!(strict_accepts(&plan, 2.828 / rate));
        assert!(!strict_accepts(&plan, 2.98 / rate));
    }

    #[test]
    fn exchange_bound_matches_the_exact_eigenvalues() {
        let single = tetrahedron(1e-8);
        let mut mirrored = tetrahedron(1e-8);
        mirrored.mesh.nodes.push([0.0, 0.0, -1e-8]);
        mirrored.mesh.cells = FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]);
        mirrored.mesh.element_markers = vec![1; 2];
        let mut graded = tetrahedron(1e-8);
        graded.material.a_field = Some(vec![1e-12, 3e-12, 5e-12, 7e-12]);
        // The fastest wave of the flat prism turns from one face to the other: 4 / height².
        let flat = prism(1e-8, 1e-9);
        for (plan, eigenvalue) in [
            (single, 16e16),
            (mirrored, 16e16),
            (graded, 16e16),
            (flat, 4e18),
        ] {
            let wave = fastest_wave(&plan).unwrap();
            let expected = 2.211e5 * 2.0 * 4e-12 * eigenvalue / (MU0 * 139e3);
            assert!(
                close(wave.exchange_rate, expected, 1e-9),
                "{:e}",
                wave.exchange_rate
            );
            assert_eq!(wave.rate, wave.exchange_rate);
        }
    }

    #[test]
    fn exchange_bound_covers_a_prism_with_a_varying_constant() {
        // Exact eigenvalue 1110.989. Six points with the interpolated constant give 1110.445.
        let mut plan = prism(1.0, 0.05);
        plan.material.saturation_magnetisation = 1.0;
        plan.material.a_field = Some(vec![0.01, 1.0, 1.0, 0.01, 1.0, 1.0]);
        let rate = fastest_wave(&plan).unwrap().exchange_rate;
        assert!(rate >= 2.211e5 * 2.0 * 1110.98949 / MU0, "{rate:e}");
    }

    #[test]
    fn air_does_not_change_the_limit() {
        let magnet = tetrahedron(1e-8);
        let mut with_air = tetrahedron(1e-8);
        with_air.mesh.nodes.push([0.0, 0.0, -1e-10]);
        with_air.mesh.cells = FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]);
        with_air.mesh.element_markers = vec![1, 0];
        with_air.ms_element_field = Some(vec![139e3, 1.0]);
        with_air.a_element_field = Some(vec![4e-12, 1.0]);
        with_air.material.alpha_field = Some(vec![1e-3, 1e-3, 1e-3, 1e-3, 0.0]);
        let (alone, inside) = (
            fastest_wave(&magnet).unwrap(),
            fastest_wave(&with_air).unwrap(),
        );
        assert!(close(inside.rate, alone.rate, 1e-12));
        assert_eq!(inside.damping, vec![1e-3; 4]);
    }

    #[test]
    fn local_fields_add_to_the_rate() {
        let mut plan = tetrahedron(1e-8);
        plan.enable_demag = true;
        plan.external_field = Some([3e3, 0.0, 4e3]);
        plan.material.uniaxial_anisotropy = Some(-500.0);
        plan.material.uniaxial_anisotropy_k2 = Some(100.0);
        let wave = fastest_wave(&plan).unwrap();
        let fields = 5e3 + 2.0 * 139e3 + 2.0 * 700.0 / (MU0 * 139e3);
        assert!(close(
            wave.rate - wave.exchange_rate,
            2.211e5 * fields,
            1e-9
        ));
    }

    #[test]
    fn relaxation_uses_the_limit_without_precession() {
        // With damping 1 a wave decays with half of its rate, so the limit of Heun is 4 / rate.
        let mut plan = tetrahedron(1e-8);
        plan.material.damping = 1.0;
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: None,
                max_relaxation_time_s: None,
            },
        });
        let rate = fastest_wave(&plan).unwrap().rate;
        assert!(strict_accepts(&plan, 3.99 / rate));
        assert!(!strict_accepts(&plan, 4.01 / rate));
    }

    #[test]
    fn settle_steps_use_their_own_step_and_damping() {
        let study: StudyIR = serde_json::from_value(serde_json::json!({
            "kind": "hysteresis",
            "sampling": {"outputs": []},
            "settle_pipeline": {"kind": "sequence", "steps": [
                {"kind": "relax", "method": "llg_overdamped", "alpha": 0.5,
                 "torque_tolerance": 1.0, "max_steps": 10, "timestep_s": 1e-12,
                 "on_non_convergence": "continue_with_warning"},
                {"kind": "minimize", "method": "projected_gradient_bb",
                 "torque_tolerance": 1.0, "energy_tolerance": 1.0, "max_steps": 10,
                 "on_non_convergence": "continue_with_warning"}
            ]}
        }))
        .expect("hysteresis study");
        let step = FixedStep {
            size_s: 1e-12,
            damping: Some(0.5),
            precession: false,
        };
        assert_eq!(fixed_steps(&study, &tetrahedron(1e-8)), vec![step]);
    }

    #[test]
    fn a_hysteresis_loop_without_a_time_step_uses_the_default_of_the_runner() {
        let study: StudyIR = serde_json::from_value(serde_json::json!({
            "kind": "hysteresis", "sampling": {"outputs": []}
        }))
        .expect("hysteresis study");
        let mut plan = tetrahedron(1e-8);
        let step = FixedStep {
            size_s: HYSTERESIS_SETTLE_STEP_DT_SECONDS,
            damping: Some(1.0),
            precession: false,
        };
        assert_eq!(fixed_steps(&study, &plan), vec![step]);
        plan.adaptive_timestep = Some(fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            atol: 1e-6,
            rtol: 0.0,
            dt_initial: None,
            dt_min: 1e-18,
            dt_max: None,
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        assert!(fixed_steps(&study, &plan).is_empty());
    }

    #[test]
    fn relaxation_without_damping_prints_no_infinite_limit() {
        let mut plan = tetrahedron(1e-8);
        plan.material.damping = 0.0;
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: None,
                max_relaxation_time_s: None,
            },
        });
        let notes = check(ExecutionMode::Strict, &plan, 1e-12).expect("not refused");
        assert_eq!(notes.len(), 1);
        assert!(notes[0].starts_with(ProvenancePlanIR::WARNING));
        assert!(notes[0].contains("is not checked") && !notes[0].contains("inf"));
    }

    #[test]
    fn a_tunnel_barrier_sweep_with_another_solver_is_not_checked() {
        let time_run = ProblemIR::bootstrap_example().study;
        let hysteresis: StudyIR = serde_json::from_value(serde_json::json!({
            "kind": "hysteresis", "sampling": {"outputs": []}
        }))
        .expect("hysteresis study");
        for (barrier, integrator, study, expected) in [
            (false, IntegratorChoice::Rk45, &time_run, false),
            (true, IntegratorChoice::Rk45, &time_run, true),
            (true, IntegratorChoice::Rk4, &time_run, false),
            (true, IntegratorChoice::Heun, &hysteresis, true),
            (false, IntegratorChoice::Heun, &hysteresis, false),
        ] {
            let mut plan = tetrahedron(1e-8);
            plan.integrator = Some(integrator);
            plan.mtj_interfaces = barrier.then(|| fullmag_ir::ResolvedFemMtjInterfacesIR {
                tunnel_transport: Some(
                    serde_json::from_value(serde_json::json!({
                        "operator_version": "test", "engine": "test", "tunnel_barriers": [],
                        "conduction_object_ids": [], "element_conductivity_spm": [],
                        "minus_terminal_nodes": [], "plus_terminal_nodes": [],
                        "linear_rel_tol": 1e-9, "linear_max_iters": 1,
                        "newton_rel_tol": 1e-9, "newton_max_iters": 1
                    }))
                    .expect("tunnel transport"),
                ),
                ..Default::default()
            });
            assert_eq!(sweep_can_replace_solver(study, &plan), expected, "{barrier} {integrator:?}");
        }
    }

    #[test]
    fn plans_without_a_known_limit_say_so() {
        let changes: [fn(&mut FemPlanIR); 5] = [
            |plan| plan.integrator = Some(IntegratorChoice::Abm3),
            |plan| plan.enable_exchange = false,
            |plan| plan.fe_order = 2,
            |plan| plan.use_consistent_mass = Some(true),
            |plan| plan.mesh.cells.types[0] = FemCellTypeIR::Hex8,
        ];
        for change in changes {
            let mut plan = tetrahedron(1e-8);
            change(&mut plan);
            let notes = check(ExecutionMode::Strict, &plan, 1.0).expect("not refused");
            assert!(notes[0].starts_with(ProvenancePlanIR::WARNING));
            assert!(notes[0].contains("is not checked against a stability limit"));
        }
        // An adaptive run has no fixed step, so there is nothing to say.
        let mut notes = Vec::new();
        check_fixed_step(
            &ProblemIR::bootstrap_example(),
            &tetrahedron(1e-8),
            &mut notes,
        )
        .unwrap();
        assert!(notes.is_empty());
    }
}
