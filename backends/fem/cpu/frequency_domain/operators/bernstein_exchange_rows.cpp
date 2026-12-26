#include "fullmag_fem.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <exception>
#include <limits>
#include <memory>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include "context.hpp"
#include "core/fem_marker_map.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include <mfem.hpp>
#endif

// The driven operator takes signed off-diagonal entries. Constant fields
// lie in the null space by partition of unity, so the omitted diagonal is
// the negative sum of the off-diagonal entries, just as for P1.
extern "C" FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v1(
    const fullmag_fem_mesh_desc *input,
    double exchange_j_per_m,
    const uint64_t *compact_to_full,
    uint64_t compact_count,
    uint64_t full_count,
    fullmag_fem_rf_rows_sink_v1 sink,
    void *user_data,
    char *message,
    size_t message_size)
{
    const auto fail = [&](const char *detail) {
        if (message != nullptr && message_size > 0) {
            std::snprintf(message, message_size, "%s", detail);
        }
        return -1;
    };
#if FULLMAG_HAS_MFEM_STACK
    if (!input || !compact_to_full || !sink || !user_data ||
        !std::isfinite(exchange_j_per_m) || exchange_j_per_m < 0. ||
        compact_count == 0 || compact_count > full_count ||
        full_count > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        return fail("Invalid Bernstein P2 exchange arguments");
    }
    try {
        using namespace fullmag::fem;
        Context context;
        std::string error;
        if (!initialize_mesh_plan_fields(context, *input, error)) {
            return fail(error.c_str());
        }
        const auto &source = context.mesh;
        if (!std::all_of(source.cell_types.begin(), source.cell_types.end(),
                         [](uint32_t t) { return t == FULLMAG_FEM_CELL_TET4; }) ||
            !source.periodic_node_pairs.empty() || !source.periodic_boundary_pair_markers.empty() ||
            std::find(source.facet_roles.begin(), source.facet_roles.end(),
                      FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM) != source.facet_roles.end()) {
            return fail("P2 RF requires a nonperiodic Tet4 domain");
        }
        std::unique_ptr<mfem::Mesh> mesh;
        FemMarkerMaps markers;
        if (!build_mfem_mesh(source, mesh, error, &markers)) {
            return fail(error.c_str());
        }
        if (mesh->Dimension() != 3 || source.cell_markers.size() != source.n_elements ||
            static_cast<size_t>(mesh->GetNE()) != source.n_elements ||
            static_cast<uint64_t>(mesh->GetNV()) + mesh->GetNEdges() != full_count) {
            return fail("P2 RF requires a conforming Tet4 mesh and all MFEM edge coefficients");
        }
        mfem::H1_FECollection collection(2, 3, mfem::BasisType::Positive);
        mfem::FiniteElementSpace space(mesh.get(), &collection);
        if (!verify_mfem_magnetization_ordering(source, space, 2u, error)) {
            return fail(error.c_str());
        }
        std::vector<int> index(full_count, -1);
        for (uint64_t i = 0; i < compact_count; ++i) {
            const auto full = compact_to_full[i];
            if (full >= full_count || (i != 0 && full <= compact_to_full[i-1])) {
                return fail("Noncanonical compact P2 RF coefficient map");
            }
            index[full] = static_cast<int>(i);
        }

        // Assemble only the magnetic block, never a dense N x N object or
        // a matrix on the air DOFs. For affine tetrahedra the gradient
        // products are quadratic. The scalar basis integrates to V/10.
        const int n = static_cast<int>(compact_count);
        mfem::SparseMatrix stiffness(n);
        mfem::ConstantCoefficient a(exchange_j_per_m);
        mfem::DiffusionIntegrator diffusion(a);
        diffusion.SetIntRule(&mfem::IntRules.Get(mfem::Geometry::TETRAHEDRON, 2));
        mfem::DenseMatrix local;
        mfem::Array<int> dofs, compact_dofs(10);
        std::vector<double> volumes(n, 0.);
        for (int e = 0; e < mesh->GetNE(); ++e) {
            if (mesh->GetElementType(e) != mfem::Element::TETRAHEDRON) {
                return fail("P2 RF requires only Tet4 cells");
            }
            if (source.cell_markers[e] == 0u) {
                continue;
            }
            space.GetElementDofs(e, dofs);
            const double w = mesh->GetElementVolume(e) / 10.;
            if (dofs.Size() != 10 || !std::isfinite(w) || w <= 0.) {
                return fail("Invalid P2 RF element volume or basis");
            }
            for (int i = 0; i < dofs.Size(); ++i) {
                const int full = dofs[i];
                if (full < 0 || static_cast<uint64_t>(full) >= full_count || index[full] < 0) {
                    return fail("Missing active P2 RF coefficient");
                }
                compact_dofs[i] = index[full];
                volumes[compact_dofs[i]] += w;
            }
            diffusion.AssembleElementMatrix(*space.GetFE(e), *space.GetElementTransformation(e), local);
            stiffness.AddSubMatrix(compact_dofs, compact_dofs, local, 0);
        }
        stiffness.Finalize(0);
        if (stiffness.NumNonZeroElems() <= 0) {
            return fail("Empty P2 RF exchange matrix");
        }
        for (double w : volumes) {
            if (!std::isfinite(w) || w <= 0.) {
                return fail("Inactive P2 RF coefficient in magnetic index map");
            }
        }
        static_assert(sizeof(int) == sizeof(int32_t));
        if (sink(user_data, compact_count, volumes.data(), stiffness.GetI(),
                 stiffness.GetJ(), stiffness.GetData(), stiffness.NumNonZeroElems()) != 0) {
            return fail("Invalid compact P2 RF rows");
        }
        return 0;
    } catch (const std::exception &e) {
        return fail(e.what());
    } catch (...) {
        return fail("Unknown error assembling Bernstein P2 RF rows");
    }
#else
    (void)input;
    (void)exchange_j_per_m;
    (void)compact_to_full;
    (void)compact_count;
    (void)full_count;
    (void)sink;
    (void)user_data;
    return fail("P2 RF requires the native MFEM stack");
#endif
}
