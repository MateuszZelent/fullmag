#pragma once

#include "frequency_domain/operator_contract.hpp"
#include "frequency_domain/tangent_frame.hpp"

#include <cstdint>
#include <memory>
#include <vector>

namespace fullmag::fem::frequency_domain {

struct MfemOperatorContextRequest {
    std::uint64_t node_count = 0;
    std::uint64_t element_count = 0;
    std::uint64_t element_node_count = 0;
    std::uint64_t material_region_count = 0;
    const double *nodes_xyz = nullptr;
    const std::uint32_t *elements = nullptr;
    const std::uint32_t *element_material_ids = nullptr;
    const TangentFrameNode *tangent_nodes = nullptr;
    FrequencyDomainOperatorRequest operator_request{};
    bool has_mfem_mesh = false;
    bool periodic_reduced_mesh = false;
};

struct MfemOperatorContextDescriptor {
    std::uint64_t node_count = 0;
    std::uint64_t element_count = 0;
    std::uint64_t element_node_count = 0;
    std::uint64_t full_dof_count = 0;
    std::uint64_t tangent_dof_count = 0;
    std::uint64_t material_region_count = 0;
    FrequencyDomainBoundaryKind boundary_kind = FrequencyDomainBoundaryKind::open_boundary;
    FrequencyDomainDemagKind demag_kind = FrequencyDomainDemagKind::none;
    bool exchange_enabled = false;
    bool zeeman_enabled = false;
    bool uniaxial_anisotropy_enabled = false;
    bool dmi_enabled = false;
    bool demag_enabled = false;
    bool mfem_mesh_available = false;
    bool periodic_reduced_mesh = false;
};

struct MfemOperatorContextDiagnostics {
    std::uint64_t node_count = 0;
    std::uint64_t element_count = 0;
    std::uint64_t tangent_dof_count = 0;
    std::uint64_t material_region_count = 0;
    bool mfem_mesh_available = false;
    char error_message[128] = "";
};

struct MfemOperatorContextCacheKey {
    std::uint64_t fingerprint_lo = 0;
    std::uint64_t fingerprint_hi = 0;
    std::uint64_t node_count = 0;
    std::uint64_t element_count = 0;
    std::uint64_t element_node_count = 0;
    std::uint64_t material_region_count = 0;

    bool operator==(const MfemOperatorContextCacheKey &other) const noexcept
    {
        return fingerprint_lo == other.fingerprint_lo &&
            fingerprint_hi == other.fingerprint_hi &&
            node_count == other.node_count &&
            element_count == other.element_count &&
            element_node_count == other.element_node_count &&
            material_region_count == other.material_region_count;
    }
};

struct CachedMfemOperatorContext {
    MfemOperatorContextCacheKey key{};
    MfemOperatorContextDescriptor descriptor{};
    std::vector<double> nodes_xyz;
    std::vector<std::uint32_t> elements;
    std::vector<std::uint32_t> element_material_ids;
    std::vector<TangentFrameNode> tangent_nodes;
    // k-independent tangent-frame node mass/rotation scratch slots reused across k-points.
    std::vector<double> static_node_weights;
    double alpha = 0.0;
    double gamma0 = 0.0;
    bool strict_gpu = false;
};

struct MfemOperatorContextCacheStats {
    std::uint64_t hits = 0;
    std::uint64_t misses = 0;
    std::uint64_t entries = 0;
    std::uint64_t evictions = 0;
    std::uint64_t capacity = 0;
};

FrequencyDomainStatus build_mfem_operator_context_descriptor(
    const MfemOperatorContextRequest &request,
    MfemOperatorContextDescriptor *out_descriptor,
    MfemOperatorContextDiagnostics *out_diagnostics) noexcept;

FrequencyDomainStatus acquire_cached_mfem_operator_context(
    const MfemOperatorContextRequest &request,
    std::shared_ptr<const CachedMfemOperatorContext> *out_context,
    MfemOperatorContextDiagnostics *out_diagnostics,
    bool *out_cache_hit = nullptr) noexcept;

MfemOperatorContextCacheStats mfem_operator_context_cache_stats() noexcept;

void clear_mfem_operator_context_cache() noexcept;

} // namespace fullmag::fem::frequency_domain
