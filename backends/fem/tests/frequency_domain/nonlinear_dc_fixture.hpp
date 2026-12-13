#pragma once

#include "fullmag_fem_nonlinear_gpu.h"
#include "nonlinear_tetrahedron.hpp"

#include <array>
#include <cmath>

namespace fullmag::fem::test::dc {

using namespace fullmag::fem::test::tetrahedron;
constexpr double mu0 = 4.e-7*pi;
constexpr double ms = 8.e5, thickness = 2.e-9, alpha = 0.018, gamma0 = 2.211e5;
constexpr double bias = 6.e4, hk = 4.e4, xi_dl = 0.18, xi_fl = 0.07;
constexpr double spin = gamma0 * 1.054571817e-34 / (1.602176634e-19 * mu0 * ms * thickness);
constexpr std::size_t phases = 32;
using Orbit = std::array<double, kFieldLength*phases>;
inline constexpr std::array<uint8_t, kNodeCount> active{1, 1, 1, 1};
inline constexpr std::array<uint8_t, 1> magnetic_cell{1};
inline constexpr std::array<double, kFieldLength> reference{0,0,1, 0,0,1, 0,0,1, 0,0,1};

enum class Current { cpp, reversed_cpp, sot };

// Solutions used only by the fixture. The HBM initial guesses deliberately
// miss both the cone and frequency, and the two seeds have different phases.
inline double density(Current kind, double u) {
    if (kind == Current::sot) return -2*alpha*gamma0*(bias-hk*u)/(spin*(xi_dl-alpha*xi_fl));
    const double p = kind == Current::cpp ? -1.0 : 1.0;
    return p * alpha * gamma0 * (bias+hk*u) * (5.0+3.0*p*u) / (1.6*spin);
}

inline double frequency(Current kind, double u) {
    return kind == Current::sot ? gamma0*(bias-hk*u) - 0.5*spin*density(kind,u)*xi_fl
                                : gamma0*(bias+hk*u);
}

inline Orbit orbit(double u, double offset, int winding = 1) {
    const double radius = std::sqrt(1.0-u*u);
    Orbit samples{};
    for (std::size_t p = 0; p < phases; ++p) {
        const double theta = 2*pi*p*winding/phases + offset;
        for (std::size_t node = 0; node < kNodeCount; ++node) {
            double *m = samples.data() + p*kFieldLength + 3*node;
            m[0] = radius * std::cos(theta);
            m[1] = radius * std::sin(theta);
            m[2] = u;
        }
    }
    return samples;
}

inline fullmag_fem_plan_desc plan(Current kind, double j) {
    auto p = zeeman_tetrahedron(reference);
    p.external_field_am[2] = bias;
    p.material.saturation_magnetisation = ms;
    p.material.gyromagnetic_ratio = gamma0;
    p.material.damping = alpha;
    p.has_uniaxial_anisotropy = 1;
    p.uniaxial_anisotropy_constant = 0.5*mu0*ms*(kind == Current::sot ? -hk : hk);
    p.anisotropy_axis[2] = 1.0;
    p.has_precession_enabled = p.precession_enabled = 1;
    p.enable_exchange = 1;
    p.gpu_device_index = 0;
    p.mfem_device_string = "cuda";
    if (kind == Current::sot) {
        p.has_prescribed_sot = 1;
        p.sot_formula_version = FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1;
        p.sot_current_density_am2 = j;
        p.sot_xi_dl = xi_dl;
        p.sot_xi_fl = xi_fl;
        p.sot_thickness = thickness;
        p.sot_envelope_value = 1.0;
        p.sot_sigma[2] = 1.0;
        p.sot_active_node_mask = active.data();
        p.sot_active_node_mask_len = active.size();
    } else {
        p.has_slonczewski_stt = 1;
        p.stt_degree = 0.4;
        p.stt_lambda = 2.0;
        p.stt_spin_polarization[2] = kind == Current::cpp ? -1.0 : 1.0;
        p.stt_free_layer_thickness = thickness;
        p.stt_formula_version = FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2;
        p.stt_realization_version = FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_THIN_LAYER_V1;
        for (unsigned i = 0; i < 3; ++i) {
            p.stt_stack_normal[i] = kind == Current::cpp ? double(i == 2) : (1u << i)/std::sqrt(21.0);
            p.stt_current_density_am2[i] = j*p.stt_stack_normal[i];
        }
        p.stt_active_node_mask = active.data();
        p.stt_active_node_mask_len = active.size();
        p.stt_active_element_mask = magnetic_cell.data();
        p.stt_active_element_mask_len = magnetic_cell.size();
    }
    return p;
}

// Two identical exchange-coupled tetrahedra without an inter-cell link.
// The arrays outlive the plan and all backend accesses.
inline void attach_cpp_pair(fullmag_fem_plan_desc &p) {
    static const std::array<double, 24> nodes{
        0,0,0, kEdge,0,0, 0,kEdge,0, 0,0,kEdge,
        3*kEdge,0,0, 4*kEdge,0,0, 3*kEdge,kEdge,0, 3*kEdge,0,kEdge};
    static const std::array<double, 24> initial{
        0,0,1, 0,0,1, 0,0,1, 0,0,1, 0,0,1, 0,0,1, 0,0,1, 0,0,1};
    static const std::array<uint32_t, 8> elements{0,1,2,3, 4,5,6,7};
    static const std::array<uint32_t, 2> types{FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    static const std::array<uint32_t, 3> offsets{0,4,8};
    static const std::array<uint64_t, 2> ordinals{0,1};
    static const std::array<uint32_t, 2> markers{1,1};
    static const std::array<uint32_t, 24> faces{
        0,2,1, 0,1,3, 0,3,2, 1,2,3, 4,6,5, 4,5,7, 4,7,6, 5,6,7};
    static const std::array<uint32_t, 8> face_types{
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
        FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3};
    static const std::array<uint32_t, 8> roles{
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
        FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR};
    static const std::array<uint32_t, 9> face_offsets{0,3,6,9,12,15,18,21,24};
    static const std::array<uint64_t, 8> face_ordinals{0,1,2,3,4,5,6,7};
    static const std::array<uint32_t, 8> face_markers{1,1,1,1,1,1,1,1};
    static const std::array<uint8_t, 8> active_nodes{1,1,1,1,1,1,1,1};
    static const std::array<uint8_t, 2> active_cells{1,1};
    p.mesh.nodes_xyz = nodes.data();
    p.mesh.nodes_xyz_len = nodes.size();
    p.mesh.cell_types = types.data();
    p.mesh.cell_types_len = types.size();
    p.mesh.cell_nodes = elements.data();
    p.mesh.cell_nodes_len = elements.size();
    p.mesh.cell_offsets = offsets.data();
    p.mesh.cell_offsets_len = offsets.size();
    p.mesh.cell_global_ordinals = ordinals.data();
    p.mesh.cell_global_ordinals_len = ordinals.size();
    p.mesh.cell_markers = markers.data();
    p.mesh.cell_markers_len = markers.size();
    p.mesh.facet_nodes = faces.data();
    p.mesh.facet_nodes_len = faces.size();
    p.mesh.facet_offsets = face_offsets.data();
    p.mesh.facet_offsets_len = face_offsets.size();
    p.mesh.facet_types = face_types.data();
    p.mesh.facet_types_len = face_types.size();
    p.mesh.facet_global_ordinals = face_ordinals.data();
    p.mesh.facet_global_ordinals_len = face_ordinals.size();
    p.mesh.facet_markers = face_markers.data();
    p.mesh.facet_markers_len = face_markers.size();
    p.mesh.facet_roles = roles.data();
    p.mesh.facet_roles_len = roles.size();
    p.initial_magnetization_xyz = initial.data();
    p.initial_magnetization_len = initial.size();
    p.stt_active_node_mask = active_nodes.data();
    p.stt_active_node_mask_len = active_nodes.size();
    p.stt_active_element_mask = active_cells.data();
    p.stt_active_element_mask_len = active_cells.size();
}

} // namespace fullmag::fem::test::dc
