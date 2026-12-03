//! Admission for the instantaneous plane-stress recovery in transient FDM.
use crate::{AcousticDriveIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR, FdmMechanicalModeIR,
    MagnetostrictionLawIR, MechanicalDampingIR, ResolvedElasticMaterialPlanIR};

pub fn fdm_surface_face_code(surface: &str) -> Option<(usize, i8)> {
    let trimmed = surface.trim().to_ascii_lowercase();
    let tok = trimmed.rsplit_once(':').map_or(trimmed.as_str(), |(_, f)| f);
    match tok {
        "x-" | "-x" | "xmin" | "left" => Some((0, -1)),
        "x+" | "+x" | "xmax" | "right" => Some((0, 1)),
        "y-" | "-y" | "ymin" | "front" => Some((1, -1)),
        "y+" | "+y" | "ymax" | "back" => Some((1, 1)),
        "z-" | "-z" | "zmin" | "bottom" => Some((2, -1)),
        "z+" | "+z" | "zmax" | "top" => Some((2, 1)),
        _ => None,
    }
}

/// Cell-centred, truncated volumetric profile used for both admission and force assembly.
pub struct FdmThomsenProfile {
    normal: usize,
    sign: f64,
    face: f64,
    centre: [f64; 3],
    depth: f64,
    spot_radius: Option<f64>,
}

impl FdmThomsenProfile {
    pub fn new(normal: usize, sign: i8, lo: [f64; 3], hi: [f64; 3], depth: f64, spot_radius: Option<f64>) -> Self {
        Self {
            normal,
            sign: f64::from(sign),
            face: if sign > 0 { hi[normal] } else { lo[normal] },
            centre: std::array::from_fn(|a| 0.5 * (lo[a] + hi[a])),
            depth: depth.max(1.0e-30),
            spot_radius: spot_radius.filter(|&r| r > 0.0),
        }
    }

    pub fn weight(&self, pos: [f64; 3]) -> Option<f64> {
        let depth = ((self.face - pos[self.normal]) * self.sign).max(0.0);
        let mut weight = (-depth / self.depth).exp();
        if let Some(radius) = self.spot_radius {
            let distance_squared: f64 = (0..3).filter(|&a| a != self.normal)
                .map(|a| (pos[a] - self.centre[a]).powi(2)).sum();
            weight *= (-distance_squared / (radius * radius)).exp();
        }
        (weight > 1.0e-12).then_some(weight)
    }
}

const A: [usize; 3] = [0, 1, 5];
const B: [usize; 3] = [2, 3, 4];
const TOL: f64 = 128.0 * f64::EPSILON;
type Mat3 = [[f64; 3]; 3];
type Mat6 = [[f64; 6]; 6];

fn normalized_matrix(upper: &[f64; 21]) -> Mat6 {
    let scale = upper.iter().fold(0.0_f64, |s, x| s.max(x.abs()));
    let mut mat = [[0.0; 6]; 6];
    if scale > 0.0 {
        let mut k = 0;
        for i in 0..6 {
            for j in i..6 { mat[i][j] = upper[k]/scale; mat[j][i] = mat[i][j]; k += 1; }
        }
    }
    mat
}

fn solve_spd(a: &Mat3, b: [f64; 3]) -> Option<[f64; 3]> {
    let mut l = [[0.0_f64; 3]; 3];
    for i in 0..3 {
        for j in 0..=i {
            let v = a[i][j] - (0..j).map(|k| l[i][k] * l[j][k]).sum::<f64>();
            if i == j {
                if !(v > 0.0) { return None; }
                l[i][j] = v.sqrt();
            } else { l[i][j] = v / l[j][j]; }
        }
    }
    let mut x = [0.0; 3];
    for i in 0..3 {
        x[i] = (b[i] - (0..i).map(|j| l[i][j]*x[j]).sum::<f64>()) / l[i][i];
    }
    for i in (0..3).rev() {
        x[i] = (x[i] - (i+1..3).map(|j| l[j][i]*x[j]).sum::<f64>()) / l[i][i];
    }
    Some(x)
}

// The columns span the image of traceless symmetric variations of m m^T in
// the crystal frame. Off-diagonal columns are tensor stresses (Pa).
fn magnetic_variations(law: &MagnetostrictionLawIR) -> [[f64; 6]; 5] {
    let (a, b, d, shear_abs, shear_xy) = match *law {
        MagnetostrictionLawIR::Cubic { b1, b2, .. } => (b1, 0.0, b1, b2, b2),
        MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
            // Multiplication by the (positive) Voigt shear modulus preserves the span.
            (lambda_s, 0.0, lambda_s, lambda_s, lambda_s)
        }
        MagnetostrictionLawIR::Hexagonal { b1_pa, b2_pa, b3_pa, b4_pa, .. } => {
            (b1_pa, b2_pa, b3_pa, b4_pa, b1_pa)
        }
    };
    [[a-b,-b,-d,0.,0.,0.],[-b,a-b,-d,0.,0.,0.],
     [0.,0.,0.,shear_abs,0.,0.],[0.,0.,0.,0.,shear_abs,0.],[0.,0.,0.,0.,0.,shear_xy]]
}

fn out_of_plane_stress(rotation: &Mat3, stress: [f64; 6]) -> [f64; 3] {
    let [xx, yy, zz, yz, xz, xy] = stress;
    let crystal = [[xx,xy,xz],[xy,yy,yz],[xz,yz,zz]];
    let mut lab = [0.0; 3];
    for (out, (i,j)) in [(2,2),(1,2),(0,2)].into_iter().enumerate() {
        let mut bound = 0.0;
        for a in 0..3 {
            for b in 0..3 {
                let term = rotation[i][a] * crystal[a][b] * rotation[j][b];
                lab[out] += term;
                bound += term.abs();
            }
        }
        if lab[out].abs() <= TOL * bound { lab[out] = 0.0; }
    }
    lab
}

fn validate_material(row: &ResolvedElasticMaterialPlanIR, mobile_mag: bool, laser: bool) -> Result<(), &'static str> {
    let c = normalized_matrix(&row.stiffness_voigt_lab_upper_pa);
    let eta = match &row.damping {
        MechanicalDampingIR::KelvinVoigt { viscosity_voigt_pa_s }
            | MechanicalDampingIR::Combined { viscosity_voigt_pa_s, .. } => normalized_matrix(viscosity_voigt_pa_s),
        MechanicalDampingIR::Rayleigh { beta_r_s, .. } if *beta_r_s > 0.0 => c,
        _ => return Ok(()),
    };
    if B.iter().all(|&b| eta[b].iter().all(|x| *x == 0.0)) { return Ok(()); }
    let cbb = B.map(|i| B.map(|j| c[i][j]));
    let etabb = B.map(|i| B.map(|j| eta[i][j]));
    let compatible = |rhs: [f64;3], target: [f64;3]| -> Result<bool, &'static str> {
        let x = solve_spd(&cbb, rhs).ok_or("singular out-of-plane stiffness")?;
        Ok((0..3).all(|i| {
            let terms = std::array::from_fn::<_, 3, _>(|j| etabb[i][j] * x[j]);
            let bound = target[i].abs() + terms.iter().map(|v| v.abs()).sum::<f64>();
            (terms.iter().sum::<f64>() - target[i]).abs() <= TOL * bound
        }))
    };
    for a in A {
        if !compatible(B.map(|b| c[b][a]), B.map(|b| eta[b][a]))? {
            return Err("in-plane strain rate creates out-of-plane viscous traction");
        }
    }
    if laser && !compatible([1.0,0.0,0.0], [0.0;3])? {
        return Err("time-dependent laser eigenstress requires out-of-plane relaxation");
    }
    if mobile_mag {
        if let Some(law) = &row.magnetostriction_law {
            for stress in magnetic_variations(law) {
                if !compatible(out_of_plane_stress(&row.crystal_rotation_so3, stress), [0.0;3])? {
                    return Err("time-dependent magnetostrictive eigenstress requires out-of-plane relaxation");
                }
            }
        }
    }
    Ok(())
}

impl FdmElastodynamicsPlanIR {
    fn has_plane_stress_laser(&self, row: &ResolvedElasticMaterialPlanIR) -> bool {
        let [nx, ny, _] = self.mech_grid.cells.map(|n| n as usize);
        if nx == 0 || ny == 0 { return false; }
        let cell_indices = |i: usize| [i % nx, (i / nx) % ny, i / (nx * ny)];
        let pulses: Vec<_> = self.acoustic_drives.iter().filter_map(|d| {
            if d.object_id != row.object_id { return None; }
            let AcousticDriveIR::PicosecondLaserStrain { surface, sigma_peak_pa, absorption_depth_m,
                spot_radius_m, t0_s, tau_rise_s, tau_cool_s, .. } = &d.drive else { return None; };
            if *sigma_peak_pa == 0.0 { return None; }
            let (axis, sign) = fdm_surface_face_code(surface)?;
            let shape = [if *t0_s == 0.0 { 0 } else { t0_s.to_bits() },
                tau_rise_s.max(1e-30).to_bits(), tau_cool_s.max(1e-30).to_bits()];
            Some((shape, *sigma_peak_pa, axis, sign, *absorption_depth_m, *spot_radius_m))
        }).collect();
        if pulses.is_empty() { return false; }
        let material_cells = || self.material_id_mask.iter().enumerate()
            .filter_map(|(i, &id)| (id == row.material_id).then_some(cell_indices(i)));
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        for ijk in material_cells() {
            for a in 0..3 {
                let lo = self.mech_origin_m[a] + ijk[a] as f64 * self.mech_cell_m[a];
                min[a] = min[a].min(lo);
                max[a] = max[a].max(lo + self.mech_cell_m[a]);
            }
        }
        let mut groups = Vec::new();
        let profiles: Vec<_> = pulses.into_iter().map(|(shape, peak, axis, sign, depth, spot)| {
            let group = groups.iter().position(|v| *v == shape).unwrap_or_else(|| {
                groups.push(shape);
                groups.len() - 1
            });
            (group, peak, FdmThomsenProfile::new(axis, sign, min, max, depth, spot))
        }).collect();
        let mut sums = vec![0.0; groups.len()];
        material_cells().any(|ijk| {
            let pos = std::array::from_fn(|a| self.mech_origin_m[a] + (ijk[a] as f64 + 0.5) * self.mech_cell_m[a]);
            sums.fill(0.0);
            for (group, peak, profile) in &profiles {
                if let Some(weight) = profile.weight(pos) { sums[*group] += weight * peak; }
            }
            sums.iter().any(|&a| a != 0.0)
        })
    }

    pub fn validate_plane_stress_viscosity(&self) -> Result<(), String> {
        if self.layout != FdmMechanicalLayoutIR::PlaneStress2D ||
            matches!(self.mode, FdmMechanicalModeIR::PrescribedStrain | FdmMechanicalModeIR::Quasistatic)
        { return Ok(()); }
        let mut present = vec![false; self.materials_voigt_lab.len()+1];
        for &id in &self.material_id_mask {
            if let Some(value) = present.get_mut(id as usize) { *value = true; }
        }
        for row in &self.materials_voigt_lab {
            if !present.get(row.material_id as usize).copied().unwrap_or(false) { continue; }
            let laser = self.has_plane_stress_laser(row);
            let mobile_mag = row.is_ferromagnet && !self.stationary_magnetic_materials.contains(&row.material_id);
            validate_material(row, mobile_mag, laser).map_err(|why| format!(
                "fdm_plane_stress_viscous_memory_required: object '{}': {why}. Resolve the film thickness in 3D to evolve its transverse strain.", row.object_id))?;
        }
        Ok(())
    }
}
