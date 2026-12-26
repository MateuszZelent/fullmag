#pragma once

#include "core/fem_element_quadrature_material.hpp"
#include "fullmag_fem_mtj_interfaces.h"

#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;
struct FemMeshRuntimeState;

/*
 * Material-owned realization adapter for P1 and mapped Bernstein P2.
 *
 * It binds ordered physical topology, active magnetic element ordinals, and
 * the independent Ms/A location-tagged values after plan validation.  It owns
 * no MFEM/CUDA state and is deliberately not a new Context-side loose map.
 */
class FemMaterialRuntimeAdapter {
public:
    explicit FemMaterialRuntimeAdapter(
        P1TetrahedralMaterialRealization realization, bool bernstein_p2 = false);

    // Input order is the canonical geometry-edge order, values are the
    // actual global coefficient IDs of the positive MFEM space.
    bool bind_bernstein_moments(const FemMeshRuntimeState &mesh,
                                const std::vector<std::uint32_t> &edge_dofs,
                                std::string &error);
    bool has_moment_layout(std::size_t controls, bool bernstein_p2) const noexcept;

    const P1TetrahedralMaterialRealization &realization() const noexcept;
    bool has_elementwise_ms() const noexcept;
    double ms_weighted_aos3_mass_bilinear(
        const std::vector<double> &left_aos3_nodal_values,
        const std::vector<double> &right_aos3_nodal_values) const;
    Aos3MassBilinearTermwiseResult ms_weighted_aos3_mass_bilinear_termwise(
        const std::vector<double> &left_aos3_nodal_values,
        const std::vector<double> &right_aos3_nodal_values) const;
    MsWeightedAos3AverageReduction ms_weighted_aos3_average_reduction(
        const std::vector<double> &aos3_nodal_values) const;
    MsWeightedAos3AverageReduction ms_weighted_aos3_average_reduction_for_node_set(
        const std::vector<double> &aos3_nodal_values,
        const std::vector<std::uint8_t> &node_member_mask) const;
    MsWeightedAos3AverageReduction ms_weighted_aos3_average_reduction_for_element_set(
        const std::vector<double> &aos3_nodal_values,
        std::vector<std::size_t> element_ordinals) const;
    std::vector<double> ms_weighted_nodal_mass() const;

private:
    MsWeightedAos3AverageReduction bernstein_average(
        const std::vector<double> &values, const std::vector<std::uint8_t> *vertices,
        const std::vector<std::size_t> *elements) const;

    bool bernstein_p2_ = false;
    std::vector<std::array<std::uint32_t, 6>> active_edges_;
    std::vector<double> bernstein_moments_;
    P1TetrahedralMaterialRealization realization_;
};

// Compute w_{Ms,i} = sum_{e ni i, mag} Ms_e * int_e N_i dV across any
// TET4/PRISM6/mixed mesh using exact quadrature (supporting tapered frustum
// prism6 and sharp element_dg0 Ms jumps, plus nodal P1/uniform Ms fallback).
bool compute_ms_weighted_nodal_mass(
    const Context &ctx,
    std::vector<double> &out_weights,
    std::string &error);

// The mapped DG0 v1 measurements also cover a single uniform material:
// W_i = Ms V_i. A partial cellwise assignment never becomes a scalar.
bool mapped_dg0_magnetic_measures(
    const Context &ctx, std::vector<double> &moments, std::string &error);

// Build the exact tetrahedral or prism6/mixed adapter for element-DG0 fields
// after validation. Uniform and nodal-P1 coefficients bypass it in favor of MFEM.
bool initialize_material_runtime(Context &ctx, std::string &error);

// Native v3 mixed-body topology certificate verification (implemented in fem_mesh.cpp).
bool validate_mixed_body_certificate_v3(
    const fullmag_fem_mesh_desc &mesh,
    const fullmag_fem_mixed_body_certificate_v3 *certificate,
    std::string &error);

} // namespace fullmag::fem
