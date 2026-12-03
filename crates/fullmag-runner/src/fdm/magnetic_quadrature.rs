use crate::types::RunError;
use fullmag_engine::fdm::cpu::elastodynamics::{
    staggered_grid::{CellMagneticAnisotropy, StaggeredVirieuxGrid},
    MultilayerMagneticMapping, SingleGridMagneticMapping,
};
use fullmag_fdm_sys as ffi;
use fullmag_ir::{FdmMultilayerPlanIR, FdmPlanIR};

pub(crate) struct MagneticQuadrature {
    offsets: Vec<u32>,
    samples: Vec<ffi::fullmag_fdm_magnetic_sample_v1>,
}

impl MagneticQuadrature {
    pub(crate) fn new(
        grid: &StaggeredVirieuxGrid,
        magnetic_offset: [u32; 3],
        single: Option<&FdmPlanIR>,
        multilayer: Option<&MultilayerMagneticMapping>,
    ) -> Result<Self, RunError> {
        let mut offsets = Vec::with_capacity(grid.cell_count() + 1);
        let mut samples = Vec::new();
        let sample = |ani: &CellMagneticAnisotropy, cell_weight| {
            let axis = |j| [ani.cubic_rot[0][j], ani.cubic_rot[1][j], ani.cubic_rot[2][j]];
            ffi::fullmag_fdm_magnetic_sample_v1 {
                cell_weight,
                ms: ani.ms,
                ku1: ani.ku1,
                u_axis: ani.anis_u,
                kc1: ani.kc1,
                c1: axis(0),
                c2: axis(1),
                c3: axis(2),
            }
        };
        let offset = |n| u32::try_from(n).map_err(|_| RunError {
            message: "FDM magnetoelastic overlap table exceeds the native CSR index range".into(),
        });
        offsets.push(0);
        if let Some(map) = multilayer {
            for overlaps in &map.table.cell_overlaps {
                for ov in overlaps {
                    samples.push(sample(&map.table.layer_anis[ov.layer][ov.native_idx], ov.overlap_vol / grid.vc));
                }
                offsets.push(offset(samples.len())?);
            }
        } else if let Some(plan) = single {
            let map = SingleGridMagneticMapping::from_fdm_plan(plan, grid, magnetic_offset);
            for ani in &map.ani_mech {
                samples.push(sample(ani, 1.0));
                offsets.push(offset(samples.len())?);
            }
        } else {
            offsets.resize(grid.cell_count() + 1, 0);
        }
        Ok(Self { offsets, samples })
    }

    pub(crate) fn mapping(
        grid: &StaggeredVirieuxGrid,
        plan: Option<&FdmMultilayerPlanIR>,
    ) -> Result<Option<MultilayerMagneticMapping>, RunError> {
        plan.map(|p| MultilayerMagneticMapping::from_multilayer_plan(p, grid))
            .transpose()
            .map_err(|e| RunError { message: format!("FDM magnetic overlap map: {e}") })
    }

    pub(crate) fn descriptor(
        &self, mut base: ffi::fullmag_fdm_elastodynamics_ext_desc_v1,
    ) -> ffi::fullmag_fdm_elastodynamics_magnetic_ext_v2 {
        base.struct_size = std::mem::size_of::<ffi::fullmag_fdm_elastodynamics_magnetic_ext_v2>() as u32;
        ffi::fullmag_fdm_elastodynamics_magnetic_ext_v2 {
            base,
            sample_count: self.samples.len() as u64,
            cell_offsets: self.offsets.as_ptr(),
            samples: self.samples.as_ptr(),
        }
    }
}
