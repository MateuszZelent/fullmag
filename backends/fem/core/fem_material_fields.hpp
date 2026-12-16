#pragma once

#include "fullmag_fem.h"
#include "core/fem_material_runtime.hpp"

#include <array>
#include <optional>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;

/* Reject non-empty raw ABI spans with null pointers before copy helpers can
 * silently turn them into empty vectors and activate scalar fallbacks. */
bool validate_material_field_spans(
    const fullmag_fem_plan_desc &plan,
    std::string &error);

/*
 * Runtime owner for scalar and optional per-node material fields.
 *
 * The scalar material constants are the fallback values for empty per-node
 * fields. Non-empty node vectors must have one value per FEM node. Non-empty
 * element vectors must have one value per FEM element and are used for
 * discontinuous conformal-domain coefficients.
 */
struct FemMaterialFieldsRuntimeState {
    fullmag_fem_material_desc material{};
    std::vector<double> Ms_field;
    std::vector<double> A_field;
    std::vector<double> alpha_field;
    std::vector<double> Ku_field;
    std::vector<double> Ku2_field;
    std::vector<double> Dind_field;
    std::vector<double> Dbulk_field;
    std::vector<double> Kc1_field;
    std::vector<double> Kc2_field;
    std::vector<double> Kc3_field;
    std::vector<double> Ms_element_field;
    std::vector<double> A_element_field;
    /* Task 3 / Task 4 extensions (docs/physics/1070). */
    bool allow_zero_ms = false;
    bool has_exchange_stiffness_perp = false;
    double exchange_stiffness_perp = 0.0;
    std::vector<double> A_perp_field;
    bool has_exchange_normal = false;
    std::array<double, 3> exchange_normal{0.0, 0.0, 1.0};
    std::vector<double> exchange_normal_x_field;
    std::vector<double> exchange_normal_y_field;
    std::vector<double> exchange_normal_z_field;
    std::optional<FemMaterialRuntimeAdapter> runtime;
};

/*
 * Own FEM scalar and per-node material field import.
 *
 * The module copies scalar material constants, optional per-node material
 * arrays, and optional per-element discontinuous material coefficients from
 * the ABI plan into the module-owned material field state, then validates both
 * field payloads and scalar material constants.
 *
 * It does not own mesh topology, magnetization initialization, field-buffer
 * sizing, runtime device selection, or interaction field computation.
 */
void initialize_material_plan_fields(Context &ctx, const fullmag_fem_plan_desc &plan);

/* Import and ABI-validate optional v6 vdW-exchange / zero-Ms / LLB extension. */
bool initialize_vdw_thermo_llb_ext(
    Context &ctx,
    const fullmag_fem_vdw_thermo_llb_ext_v1 *ext,
    std::string &error);

void copy_plan_material_fields(Context &ctx, const fullmag_fem_plan_desc &plan);

bool validate_material_fields(const Context &ctx, std::string &error);

/*
 * Permit elementwise Ms on CPU only while every enabled owner consumes the
 * common element/quadrature adapter (exchange, Poisson demag, and Zeeman).
 * Other CPU owners and the GPU upload lane fail closed.
 * Elementwise A belongs only to the exchange weak form, so CPU permits it
 * with other interactions while exchange remains enabled; GPU rejects it
 * until it has an element-coefficient upload path.
 */
bool validate_elementwise_ms_runtime_support(const Context &ctx, std::string &error);

/*
 * Reject element-DG0 Ms at a native relaxation boundary.  The planner owns
 * the public legality decision, but reusable ABI handles must fail closed too.
 */
bool validate_elementwise_ms_relaxation_support(const Context &ctx, std::string &error);

} // namespace fullmag::fem
