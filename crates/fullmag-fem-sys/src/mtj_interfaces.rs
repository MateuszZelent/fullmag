use std::os::raw::{c_char, c_int};

use crate::{fullmag_fem_backend, fullmag_fem_mesh_desc, FullmagAbiPrefixV1};

pub const FULLMAG_FEM_MTJ_INTERFACES_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_ABI_VERSION: u32 = 1;
pub const FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_STRUCT_VERSION: u32 = 1;

pub const FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SEPARATED: u32 = 1;
pub const FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED: u32 = 2;
pub const FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_CONFORMAL: u32 = 3;
pub const FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE: u32 = 4;

pub const FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1: u32 = 1;
pub const FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0: u32 = 2;

pub const FULLMAG_FEM_INTERFACE_PAIRING_SINGLE_SIDED: u32 = 1;
pub const FULLMAG_FEM_INTERFACE_PAIRING_CONFORMAL_SHARED: u32 = 2;
pub const FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR: u32 = 3;
pub const FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR: u32 = 4;

pub const FULLMAG_FEM_SPACER_KIND_METALLIC_OHMIC: u32 = 1;
pub const FULLMAG_FEM_SPACER_KIND_TUNNEL_BARRIER: u32 = 2;
pub const FULLMAG_FEM_SPACER_KIND_INSULATING: u32 = 3;

pub const FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL: u32 = 0;
pub const FULLMAG_FEM_EXCHANGE_BIAS_AF_MAURI_DOMAIN_WALL: u32 = 1;
pub const FULLMAG_FEM_EXCHANGE_BIAS_AF_GRANULAR_THERMAL_AF: u32 = 2;

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mixed_body_interface_v3_desc {
    pub prefix: FullmagAbiPrefixV1,
    pub pairing_kind: u32,
    pub minus_body_index: u32,
    pub plus_body_index: u32,
    pub minus_facet_marker: u32,
    pub plus_facet_marker: u32,
    pub reserved0: u32,
    pub unit_normal: [f64; 3],
    pub facet_count: u64,
    pub minus_facet_nodes: *const u32,
    pub minus_facet_nodes_len: u64,
    pub plus_facet_nodes: *const u32,
    pub plus_facet_nodes_len: u64,
    pub facet_areas_m2: *const f64,
    pub facet_areas_m2_len: u64,
    pub total_area_m2: f64,
    pub max_in_plane_offset_m: f64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mixed_body_certificate_v3 {
    pub prefix: FullmagAbiPrefixV1,
    pub body_count: u64,
    pub body_markers: *const u32,
    pub body_material_basis: *const u32,
    pub body_node_offsets: *const u64,
    pub body_node_offsets_len: u64,
    pub body_node_indices: *const u32,
    pub body_node_index_count: u64,
    pub spacer_count: u64,
    pub spacer_kind: *const u32,
    pub spacer_lower_body_index: *const u32,
    pub spacer_upper_body_index: *const u32,
    pub spacer_element_offsets: *const u64,
    pub spacer_element_offsets_len: u64,
    pub spacer_element_indices: *const u32,
    pub spacer_element_index_count: u64,
    pub pair_count: u64,
    pub pair_body_a: *const u32,
    pub pair_body_b: *const u32,
    pub pair_min_gap_m: *const f64,
    pub pair_contact_state: *const u32,
    pub pair_shared_node_count: *const u64,
    pub pair_spacer_index: *const u32,
    pub pair_interface_index: *const u32,
    pub tie_pair_count: u64,
    pub tie_pairs: *const u32,
    pub tie_pairs_len: u64,
    pub interface_count: u64,
    pub interfaces: *const fullmag_fem_mixed_body_interface_v3_desc,
    pub scaled_jacobian_p05: f64,
    pub has_airbox: i32,
    pub reserved: u32,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_interlayer_coupling_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub j1_j_per_m2: f64,
    pub j2_j_per_m2: f64,
    pub pair_count: u64,
    pub minus_nodes: *const u32,
    pub minus_nodes_len: u64,
    pub plus_nodes: *const u32,
    pub plus_nodes_len: u64,
    pub facet_areas_m2: *const f64,
    pub facet_areas_m2_len: u64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_exchange_bias_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub af_model: u32,
    pub reserved: u32,
    pub j_eb_j_per_m2: f64,
    pub k_rot_j_per_m2: f64,
    pub direction: [f64; 3],
    pub facet_count: u64,
    pub facet_nodes: *const u32,
    pub facet_nodes_len: u64,
    pub facet_areas_m2: *const f64,
    pub facet_areas_m2_len: u64,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_barrier_voltage_view_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub host_delta_phi_per_facet: *const f64,
    pub device_delta_phi_per_facet: *const f64,
    pub facet_count: u64,
    pub revision: u64,
    pub m_dependent_nonvariational: i32,
    pub reserved: i32,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_interfacial_anisotropy_desc_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub ks0_j_per_m2: f64,
    pub xi_vcma_j_per_vm: f64,
    pub barrier_thickness_m: f64,
    pub normal: [f64; 3],
    pub facet_count: u64,
    pub facet_nodes: *const u32,
    pub facet_nodes_len: u64,
    pub facet_areas_m2: *const f64,
    pub facet_areas_m2_len: u64,
    pub static_delta_phi_per_facet: *const f64,
    pub static_delta_phi_len: u64,
    pub m_dependent_nonvariational: i32,
    pub reserved: i32,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_interfaces_config_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub iec_count: u64,
    pub iec_terms: *const fullmag_fem_mtj_interlayer_coupling_desc_v1,
    pub eb_count: u64,
    pub eb_terms: *const fullmag_fem_mtj_exchange_bias_desc_v1,
    pub ipma_count: u64,
    pub ipma_terms: *const fullmag_fem_mtj_interfacial_anisotropy_desc_v1,
    pub mixed_certificate_v3: *const fullmag_fem_mixed_body_certificate_v3,
    pub barrier_voltage_view: *const fullmag_fem_mtj_barrier_voltage_view_v1,
    pub refresh_effective_fields: i32,
    pub reserved: i32,
}

#[repr(C, align(8))]
#[derive(Debug, Copy, Clone)]
pub struct fullmag_fem_mtj_interfaces_state_v1 {
    pub prefix: FullmagAbiPrefixV1,
    pub iec_enabled: i32,
    pub eb_enabled: i32,
    pub ipma_enabled: i32,
    pub ipma_m_dependent_nonvariational: i32,
    pub gpu_ready: i32,
    pub reserved: u32,
    pub iec_pair_count: u64,
    pub eb_facet_count: u64,
    pub ipma_facet_count: u64,
    pub iec_energy_j: f64,
    pub eb_energy_j: f64,
    pub ipma_energy_j: f64,
    pub variational_energy_j: f64,
    pub max_iec_field_apm: f64,
    pub max_eb_field_apm: f64,
    pub max_ipma_field_apm: f64,
}

impl Default for fullmag_fem_mtj_interfaces_state_v1 {
    fn default() -> Self {
        Self {
            prefix: FullmagAbiPrefixV1::new(std::mem::size_of::<Self>(), 0),
            iec_enabled: 0,
            eb_enabled: 0,
            ipma_enabled: 0,
            ipma_m_dependent_nonvariational: 0,
            gpu_ready: 0,
            reserved: 0,
            iec_pair_count: 0,
            eb_facet_count: 0,
            ipma_facet_count: 0,
            iec_energy_j: 0.0,
            eb_energy_j: 0.0,
            ipma_energy_j: 0.0,
            variational_energy_j: 0.0,
            max_iec_field_apm: 0.0,
            max_eb_field_apm: 0.0,
            max_ipma_field_apm: 0.0,
        }
    }
}

const _: () = {
    assert!(std::mem::size_of::<fullmag_fem_mixed_body_interface_v3_desc>() == 152);
    assert!(std::mem::size_of::<fullmag_fem_mixed_body_certificate_v3>() == 272);
    assert!(std::mem::size_of::<fullmag_fem_mtj_interlayer_coupling_desc_v1>() == 104);
    assert!(std::mem::size_of::<fullmag_fem_mtj_exchange_bias_desc_v1>() == 120);
    assert!(std::mem::size_of::<fullmag_fem_mtj_barrier_voltage_view_v1>() == 72);
    assert!(std::mem::size_of::<fullmag_fem_mtj_interfacial_anisotropy_desc_v1>() == 144);
    assert!(std::mem::size_of::<fullmag_fem_mtj_interfaces_config_v1>() == 104);
    assert!(std::mem::size_of::<fullmag_fem_mtj_interfaces_state_v1>() == 136);
};

extern "C" {
    pub fn fullmag_fem_validate_mixed_body_certificate_v3(
        mesh: *const fullmag_fem_mesh_desc,
        certificate: *const fullmag_fem_mixed_body_certificate_v3,
        error_buf: *mut c_char,
        error_buf_len: u64,
    ) -> c_int;

    pub fn fullmag_fem_mtj_configure_interfaces_v1(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_mtj_interfaces_config_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_configure_interfaces_v2(
        handle: *mut fullmag_fem_backend,
        config: *const fullmag_fem_mtj_interfaces_config_v1,
        iec_quadrature_count: u64,
        iec_j1_j_per_m2: *const f64,
        iec_j2_j_per_m2: *const f64,
    ) -> c_int;

    pub fn fullmag_fem_mtj_set_barrier_voltage_view_v1(
        handle: *mut fullmag_fem_backend,
        view: *const fullmag_fem_mtj_barrier_voltage_view_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_query_interfaces_state_v1(
        handle: *mut fullmag_fem_backend,
        out_state: *mut fullmag_fem_mtj_interfaces_state_v1,
    ) -> c_int;

    pub fn fullmag_fem_mtj_compute_effective_fields_v1(
        handle: *mut fullmag_fem_backend,
    ) -> c_int;
}
