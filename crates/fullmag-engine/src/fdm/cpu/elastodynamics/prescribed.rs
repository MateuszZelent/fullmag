//! Fixed-deformation coupling on the native magnetic mesh. A symmetric law evaluated
//! at fixed strain is exactly quadratic in m, including the orientation-independent
//! energy offset. Resolve the real material tensors once before stepping.
use super::staggered_grid::{ElasticMaterialData, StaggeredVirieuxGrid};
use super::MultilayerMagneticMapping;
use crate::EngineError;
use fullmag_ir::{FdmElastodynamicsPlanIR, FdmMechanicalModeIR, FdmMultilayerPlanIR,
    FdmPlanIR, MechanicalLoadIR};

type Form = [f64; 7];

fn material_form(mat: &ElasticMaterialData, strain: [f64; 6]) -> Form {
    if !mat.is_ferromagnet { return [0.0; 7]; }
    let constant = mat.eval_symmetric_mel([0.0; 3], strain).0;
    let dx = mat.eval_symmetric_mel([1.0, 0.0, 0.0], strain).2;
    let dy = mat.eval_symmetric_mel([0.0, 1.0, 0.0], strain).2;
    let dz = mat.eval_symmetric_mel([0.0, 0.0, 1.0], strain).2;
    [0.5*dx[0], 0.5*dy[1], 0.5*dz[2], dy[2], dx[2], dx[1], constant]
}

// Forward/back substitution in the positive-definite lab stiffness, C ε = σ.
// C acts on engineering strains; the load uses physical stress shear.
fn strain_for_stress(c: &[[f64; 6]; 6], stress: [f64; 6]) -> Result<[f64; 6], EngineError> {
    let mut lower = [[0.0; 6]; 6];
    for i in 0..6 {
        for j in 0..=i {
            let value = c[i][j] - (0..j).map(|p| lower[i][p]*lower[j][p]).sum::<f64>();
            if i == j {
                if !value.is_finite() || value <= 0.0 {
                    return Err(EngineError::new("prescribed stress requires positive-definite lab stiffness"));
                }
                lower[i][i] = value.sqrt();
            } else {
                lower[i][j] = value / lower[j][j];
            }
        }
    }
    let mut x = stress;
    for i in 0..6 {
        x[i] = (x[i] - (0..i).map(|j| lower[i][j]*x[j]).sum::<f64>()) / lower[i][i];
    }
    for i in (0..6).rev() {
        x[i] = (x[i] - (i+1..6).map(|j| lower[j][i]*x[j]).sum::<f64>()) / lower[i][i];
    }
    Ok(x)
}

fn material_forms(plan: &FdmElastodynamicsPlanIR) -> Result<Vec<Form>, EngineError> {
    let mut strain = [0.0; 6];
    let mut stress = [0.0; 6];
    for load in &plan.loads {
        let (target, values) = match load {
            MechanicalLoadIR::PrescribedStrain { strain: e } => (&mut strain, e),
            MechanicalLoadIR::PrescribedStress { stress: s } => (&mut stress, s),
            MechanicalLoadIR::BodyForce { .. } => return Err(EngineError::new(
                "a body force requires a mechanical solve and cannot prescribe deformation")),
        };
        for j in 0..6 { target[j] += values[j]; }
    }
    let mut result = vec![[0.0; 7]; 1];
    for row in &plan.materials_voigt_lab {
        let index = row.material_id as usize;
        if result.len() <= index { result.resize(index+1, [0.0; 7]); }
        let mat = ElasticMaterialData::from_plan(row, false)?;
        let mut e = strain;
        if stress != [0.0; 6] {
            let response = strain_for_stress(&mat.c_lab, stress)?;
            for j in 0..6 { e[j] += response[j]; }
        }
        result[index] = material_form(&mat, e);
    }
    Ok(result)
}

fn compress(forms: &mut Vec<Form>) {
    if let Some(&first) = forms.first() {
        if forms.len() > 1 && forms.iter().all(|&f| f == first) {
            *forms = vec![first];
        }
    }
}

pub fn single_forms(plan: &FdmPlanIR) -> Result<Option<Vec<Form>>, EngineError> {
    let Some(mech) = plan.elastodynamics.as_ref().filter(|p| p.mode == FdmMechanicalModeIR::PrescribedStrain)
        else { return Ok(None); };
    let palette = material_forms(mech)?;
    let [nx, ny, nz] = plan.grid.cells.map(|v| v as usize);
    let [mx, my, mz] = mech.mech_grid.cells.map(|v| v as usize);
    let [ox, oy, oz] = mech.mag_subgrid_offset.map(|v| v as usize);
    if ox+nx > mx || oy+ny > my || oz+nz > mz {
        return Err(EngineError::new("prescribed strain magnetic grid lies outside the mechanical grid"));
    }
    let mut uniform = None;
    let mut forms = Vec::new();
    for z in oz..oz+nz {
        for y in oy..oy+ny {
            for x in ox..ox+nx {
                let id = mech.material_id_mask[(z*my+y)*mx+x] as usize;
                let i = ((z-oz)*ny + y-oy)*nx + x-ox;
                let nonmagnetic = plan.material.ms_field.as_ref().is_some_and(|ms| ms[i] <= 0.0);
                let form = if nonmagnetic { [0.0; 7] } else {
                    *palette.get(id).ok_or_else(|| EngineError::new("unknown prescribed-strain material"))?
                };
                let first = *uniform.get_or_insert(form);
                if !forms.is_empty() {
                    forms.push(form);
                } else if form != first {
                    forms.reserve_exact(nx*ny*nz);
                    forms.resize(i, first);
                    forms.push(form);
                }
            }
        }
    }
    if forms.is_empty() { forms.extend(uniform); }
    Ok(Some(forms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_layer_releases_its_native_grid_allocation() {
        let form = [2.0; 7];
        let mut layer = vec![form; 4096];
        compress(&mut layer);
        assert_eq!(layer.as_slice(), &[form]);
        assert_eq!(layer.capacity(), 1);
        let mut mixed = vec![form, [3.0; 7], form];
        compress(&mut mixed);
        assert_eq!(mixed, vec![form, [3.0; 7], form]);
    }
}

pub fn multilayer_forms(plan: &FdmMultilayerPlanIR) -> Result<Option<Vec<Vec<Form>>>, EngineError> {
    let Some(mech) = plan.elastodynamics.as_ref().filter(|p| p.mode == FdmMechanicalModeIR::PrescribedStrain)
        else { return Ok(None); };
    let palette = material_forms(mech)?;
    let periodic = plan.periodicity.as_ref().map_or([false; 3], |p|
        [p.is_periodic(0), p.is_periodic(1), p.is_periodic(2)]);
    let grid = StaggeredVirieuxGrid::build(mech, periodic)?;
    let map = MultilayerMagneticMapping::from_multilayer_plan(plan, &grid)?;
    let mut forms: Vec<_> = map.layer_cells.iter().map(|dims| vec![[0.0; 7]; dims.iter().product()]).collect();
    for (c, overlaps) in map.table.cell_overlaps.iter().enumerate() {
        let coeff = palette.get(mech.material_id_mask[c] as usize)
            .ok_or_else(|| EngineError::new("unknown prescribed-strain material"))?;
        for ov in overlaps {
            let w = ov.overlap_vol / map.table.layer_native_volumes[ov.layer];
            for j in 0..7 { forms[ov.layer][ov.native_idx][j] += w*coeff[j]; }
        }
    }
    for layer in &mut forms { compress(layer); }
    Ok(Some(forms))
}
