//! Lowering of an FDM plan into the shared per-connection exchange operator
//! consumed by both the CPU reference and the native CUDA lane.

use fullmag_engine::{
    build_exchange_operator, first_decoupled_connection, ExchangeFaces, ExchangeOperator,
    ExchangeOperatorInputs, ExchangePairMode, ExchangePairRule, GridShape,
};
use fullmag_ir::{FdmExchangePairModeIR, FdmLayerPlanIR, FdmPeriodicityIR, FdmPlanIR};

use crate::types::RunError;

fn explicit_exchange_faces_from_fields(
    expected_cells: usize,
    x_plus: Option<&[f64]>,
    y_plus: Option<&[f64]>,
    z_plus: Option<&[f64]>,
    enable_exchange: bool,
    error: &impl Fn(String) -> RunError,
) -> Result<Option<ExchangeOperator>, RunError> {
    match (x_plus, y_plus, z_plus) {
        (None, None, None) => Ok(None),
        (Some(xp), Some(yp), Some(zp)) => {
            for (axis_name, values) in [
                ("exchange_face_x_plus", xp),
                ("exchange_face_y_plus", yp),
                ("exchange_face_z_plus", zp),
            ] {
                if values.len() != expected_cells {
                    return Err(error(format!(
                        "{axis_name} length {} does not match grid cell count {expected_cells}",
                        values.len()
                    )));
                }
                if let Some(bad) = values.iter().position(|v| !v.is_finite() || *v < 0.0) {
                    return Err(error(format!(
                        "{axis_name}[{bad}] must be finite and >= 0, got {}",
                        values[bad]
                    )));
                }
            }
            if !enable_exchange {
                return Ok(Some(ExchangeOperator::Uniform));
            }
            Ok(Some(ExchangeOperator::Faces(ExchangeFaces {
                x_plus: xp.to_vec(),
                y_plus: yp.to_vec(),
                z_plus: zp.to_vec(),
            })))
        }
        _ => Err(error(
            "explicit exchange face coefficients require all three axes (x_plus, y_plus, z_plus)"
                .to_string(),
        )),
    }
}

/// Resolve the plan's regions, owners, exchange stiffness and pair rules into
/// `Uniform` or per-connection face coefficients.
pub(crate) fn build_plan_exchange_operator(plan: &FdmPlanIR) -> Result<ExchangeOperator, RunError> {
    let error = |message: String| RunError {
        message: format!("FDM exchange operator: {message}"),
    };
    fullmag_ir::validate_fdm_exchange_pair_rules(&plan.inter_region_exchange).map_err(error)?;
    let grid = GridShape::new(
        plan.grid.cells[0] as usize,
        plan.grid.cells[1] as usize,
        plan.grid.cells[2] as usize,
    )
    .map_err(|engine_error| error(engine_error.to_string()))?;
    let periodic = plan.periodicity.as_ref().map_or([false; 3], |periodicity| {
        periodicity
            .axes
            .map(|axis| matches!(axis, fullmag_ir::AxisBoundary::Periodic))
    });
    let dmi_axes = plan_dmi_axes(plan);
    if let Some(operator) = explicit_exchange_faces_from_fields(
        grid.cell_count(),
        plan.material.exchange_face_x_plus.as_deref(),
        plan.material.exchange_face_y_plus.as_deref(),
        plan.material.exchange_face_z_plus.as_deref(),
        plan.enable_exchange,
        &error,
    )? {
        if plan.enable_exchange {
            if let Some(axes) = dmi_axes {
                reject_dmi_across_decoupled_connection(&operator, plan, periodic, axes)
                    .map_err(error)?;
            }
            return Ok(operator);
        }
        // When exchange is disabled with DMI active, fall through so DMI connectivity still validates.
        if dmi_axes.is_none() {
            return Ok(operator);
        }
    }
    let rules: Vec<ExchangePairRule> = plan
        .inter_region_exchange
        .iter()
        .map(|rule| ExchangePairRule {
            region_i: rule.region_i,
            region_j: rule.region_j,
            mode: match rule.mode {
                FdmExchangePairModeIR::HarmonicScale { scale } => {
                    ExchangePairMode::HarmonicScale(scale)
                }
                FdmExchangePairModeIR::Explicit { exchange_stiffness } => {
                    ExchangePairMode::Explicit(exchange_stiffness)
                }
                FdmExchangePairModeIR::Disabled => ExchangePairMode::Disabled,
            },
        })
        .collect();
    let region_mask = (!plan.region_mask.is_empty()).then_some(plan.region_mask.as_slice());
    if region_mask.is_none() && !rules.is_empty() {
        return Err(error(
            "inter_region_exchange rules require a region_mask; refusing to drop exchange pair intent"
                .to_string(),
        ));
    }
    let region_owner = (!plan.region_owner.is_empty()).then_some(plan.region_owner.as_slice());
    let inputs = ExchangeOperatorInputs {
        grid,
        periodic,
        active: plan.active_mask.as_deref(),
        region_mask,
        region_owner,
        exchange_stiffness: plan.material.exchange_stiffness,
        a_field: plan.material.a_field.as_deref(),
        rules: &rules,
    };
    if !plan.enable_exchange {
        if let Some(axes) = dmi_axes {
            // No exchange field, but objects and rules still decide which cells
            // DMI may couple; a placeholder stiffness keeps A out of that test.
            let connectivity = build_exchange_operator(&ExchangeOperatorInputs {
                exchange_stiffness: 1.0,
                a_field: None,
                ..inputs
            })
            .map_err(error)?;
            reject_dmi_across_decoupled_connection(&connectivity, plan, periodic, axes)
                .map_err(error)?;
        }
        return Ok(ExchangeOperator::Uniform);
    }
    let operator = build_exchange_operator(&inputs).map_err(error)?;
    if let Some(axes) = dmi_axes {
        reject_dmi_across_decoupled_connection(&operator, plan, periodic, axes).map_err(error)?;
    }
    Ok(operator)
}

/// Resolve one multilayer layer's exchange operator (`Uniform` or per-connection faces).
pub(crate) fn build_layer_exchange_operator(
    layer: &FdmLayerPlanIR,
    common_cells: [u32; 3],
    periodicity: Option<&FdmPeriodicityIR>,
    enable_exchange: bool,
) -> Result<ExchangeOperator, RunError> {
    let error = |message: String| RunError {
        message: format!(
            "FDM multilayer layer '{}' magnet '{}' exchange operator: {message}",
            layer.layer_id, layer.magnet_name
        ),
    };
    let grid = GridShape::new(
        layer.native_grid[0] as usize,
        layer.native_grid[1] as usize,
        layer.native_grid[2] as usize,
    )
    .map_err(|engine_error| error(engine_error.to_string()))?;
    if let Some(operator) = explicit_exchange_faces_from_fields(
        grid.cell_count(),
        layer.material.exchange_face_x_plus.as_deref(),
        layer.material.exchange_face_y_plus.as_deref(),
        layer.material.exchange_face_z_plus.as_deref(),
        enable_exchange,
        &error,
    )? {
        return Ok(operator);
    }
    if !enable_exchange || layer.material.a_field.is_none() {
        return Ok(ExchangeOperator::Uniform);
    }
    let periodic = [
        periodicity.is_some_and(|p| p.is_periodic(0) && layer.native_grid[0] == common_cells[0]),
        periodicity.is_some_and(|p| p.is_periodic(1) && layer.native_grid[1] == common_cells[1]),
        false,
    ];
    build_exchange_operator(&ExchangeOperatorInputs {
        grid,
        periodic,
        active: layer.native_active_mask.as_deref(),
        region_mask: None,
        region_owner: None,
        exchange_stiffness: layer.material.exchange_stiffness,
        a_field: layer.material.a_field.as_deref(),
        rules: &[],
    })
    .map_err(error)
}

fn reject_dmi_across_decoupled_connection(
    operator: &ExchangeOperator,
    plan: &FdmPlanIR,
    periodic: [bool; 3],
    axes: [bool; 3],
) -> Result<(), String> {
    let ExchangeOperator::Faces(faces) = operator else {
        return Ok(());
    };
    let grid = GridShape::new(
        plan.grid.cells[0] as usize,
        plan.grid.cells[1] as usize,
        plan.grid.cells[2] as usize,
    )
    .map_err(|engine_error| engine_error.to_string())?;
    match first_decoupled_connection(faces, grid, periodic, plan.active_mask.as_deref(), axes) {
        Some((cell, neighbor)) => Err(format!(
            "fdm_dmi_decoupled_exchange_connection: cells {cell} and {neighbor} are active but \
             not exchange-coupled (touching objects, a zero inter-region stiffness or a disabled \
             rule); DMI would still couple them and omit their free-surface term, so DMI is not \
             supported with this exchange operator (note 0104)"
        )),
        None => Ok(()),
    }
}

/// Axes on which a non-zero DMI term couples neighbours: interfacial and
/// rotated interfacial DMI use x and y, bulk DMI also z. `None` without DMI.
fn plan_dmi_axes(plan: &FdmPlanIR) -> Option<[bool; 3]> {
    let nonzero = |value: Option<f64>| value.is_some_and(|d| d != 0.0);
    let any_nonzero = |field: &Option<Vec<f64>>| {
        field
            .as_deref()
            .is_some_and(|values| values.iter().any(|d| *d != 0.0))
    };
    let interfacial = nonzero(plan.interfacial_dmi)
        || nonzero(plan.rotated_interfacial_dmi)
        || any_nonzero(&plan.dind_field);
    let bulk = nonzero(plan.bulk_dmi) || any_nonzero(&plan.dbulk_field);
    (interfacial || bulk).then_some([true, true, bulk])
}
