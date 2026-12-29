//! Shared objective for the reference and native HPC direct minimizers.
use fullmag_engine::MechanicalEnergySummary;

pub(super) fn reduced_quasistatic_energy(
    magnetic_j: f64,
    mech: MechanicalEnergySummary,
    piezoelectric: bool,
    load_potential_j: f64,
) -> f64 {
    let elastic = if piezoelectric { mech.h_piezo } else { mech.e_el };
    magnetic_j + elastic + mech.e_mel + load_potential_j
}

#[inline]
pub(super) fn armijo_accepts(
    current_j: f64,
    trial_j: f64,
    alpha: f64,
    directional_derivative_j: f64,
) -> bool {
    trial_j
        <= current_j
            + 1.0e-4 * alpha * directional_derivative_j
            + 1.0e-14 * current_j.abs().max(1.0e-30)
}
