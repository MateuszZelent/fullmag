#include "cpu/frequency_domain/mfem_operator_context.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <deque>
#include <mutex>

namespace fullmag::fem::frequency_domain {

namespace {

constexpr std::size_t kMfemOperatorContextCacheCapacity = 8;

struct MfemOperatorContextCacheState {
    std::mutex mutex;
    std::deque<std::shared_ptr<const CachedMfemOperatorContext>> entries;
    std::uint64_t hits = 0;
    std::uint64_t misses = 0;
    std::uint64_t evictions = 0;
};

MfemOperatorContextCacheState &context_cache() noexcept
{
    static MfemOperatorContextCacheState state{};
    return state;
}

void copy_error(char out[128], const char *message) noexcept
{
    if (out == nullptr) {
        return;
    }
    std::strncpy(out, message, 127);
    out[127] = '\0';
}

bool element_indices_are_in_range(const MfemOperatorContextRequest &request) noexcept
{
    const std::uint64_t index_count = request.element_count * request.element_node_count;
    for (std::uint64_t index = 0; index < index_count; ++index) {
        if (request.elements[index] >= request.node_count) {
            return false;
        }
    }
    return true;
}

struct DualFnv1a128 {
    std::uint64_t lo = UINT64_C(0xcbf29ce484222325);
    std::uint64_t hi = UINT64_C(0x84222325cbf29ce4);

    void mix_bytes(const void *data, std::size_t bytes) noexcept
    {
        const auto *ptr = static_cast<const std::uint8_t *>(data);
        for (std::size_t i = 0; i < bytes; ++i) {
            const std::uint8_t b = ptr[i];
            lo ^= static_cast<std::uint64_t>(b);
            lo *= UINT64_C(0x100000001b3);
            hi ^= static_cast<std::uint64_t>(b) + (lo >> 32u);
            hi *= UINT64_C(0x100000001b3);
        }
    }

    template <typename T>
    void mix_pod(const T &value) noexcept
    {
        mix_bytes(&value, sizeof(T));
    }

    void mix_double(double value) noexcept
    {
        // Normalize -0.0 to +0.0 for canonical bit representation.
        const double normalized = (value == 0.0) ? 0.0 : value;
        std::uint64_t bits = 0;
        std::memcpy(&bits, &normalized, sizeof(bits));
        mix_pod(bits);
    }
};

// Fingerprint strictly over k-independent geometry, equilibrium tangent frame,
// material/region layout, and static operator switches so all k-points in a
// multi-k Floquet sweep share one cached MFEM operator context.
MfemOperatorContextCacheKey compute_k_independent_cache_key(
    const MfemOperatorContextRequest &request) noexcept
{
    DualFnv1a128 hasher{};
    hasher.mix_pod(request.node_count);
    hasher.mix_pod(request.element_count);
    hasher.mix_pod(request.element_node_count);
    hasher.mix_pod(request.material_region_count);
    hasher.mix_pod(static_cast<std::uint8_t>(request.has_mfem_mesh ? 1u : 0u));
    hasher.mix_pod(static_cast<std::uint8_t>(request.periodic_reduced_mesh ? 1u : 0u));

    const auto &op = request.operator_request;
    hasher.mix_pod(op.node_count);
    hasher.mix_pod(op.tangent_dof_count);
    hasher.mix_double(op.alpha);
    hasher.mix_double(op.gamma0);
    hasher.mix_pod(static_cast<std::uint32_t>(op.boundary_kind));
    hasher.mix_pod(static_cast<std::uint32_t>(op.demag_kind));
    hasher.mix_pod(static_cast<std::uint8_t>(op.include_exchange ? 1u : 0u));
    hasher.mix_pod(static_cast<std::uint8_t>(op.include_zeeman ? 1u : 0u));
    hasher.mix_pod(static_cast<std::uint8_t>(op.strict_gpu ? 1u : 0u));

    if (request.nodes_xyz != nullptr) {
        const std::uint64_t coord_count = request.node_count * 3u;
        for (std::uint64_t i = 0; i < coord_count; ++i) {
            hasher.mix_double(request.nodes_xyz[i]);
        }
    }
    if (request.elements != nullptr) {
        const std::uint64_t index_count = request.element_count * request.element_node_count;
        hasher.mix_bytes(
            request.elements,
            static_cast<std::size_t>(index_count) * sizeof(std::uint32_t));
    }
    const std::uint8_t has_mat_ids = request.element_material_ids != nullptr ? 1u : 0u;
    hasher.mix_pod(has_mat_ids);
    if (request.element_material_ids != nullptr) {
        hasher.mix_bytes(
            request.element_material_ids,
            static_cast<std::size_t>(request.element_count) * sizeof(std::uint32_t));
    }
    if (request.tangent_nodes != nullptr) {
        for (std::uint64_t i = 0; i < request.node_count; ++i) {
            const TangentFrameNode &n = request.tangent_nodes[i];
            for (int c = 0; c < 3; ++c) {
                hasher.mix_double(n.m[c]);
                hasher.mix_double(n.e1[c]);
                hasher.mix_double(n.e2[c]);
            }
        }
    }

    MfemOperatorContextCacheKey key{};
    key.fingerprint_lo = hasher.lo;
    key.fingerprint_hi = hasher.hi;
    key.node_count = request.node_count;
    key.element_count = request.element_count;
    key.element_node_count = request.element_node_count;
    key.material_region_count = request.material_region_count;
    return key;
}

bool cached_entry_matches_request(
    const CachedMfemOperatorContext &entry,
    const MfemOperatorContextRequest &request) noexcept
{
    if (entry.descriptor.node_count != request.node_count ||
        entry.descriptor.element_count != request.element_count ||
        entry.descriptor.element_node_count != request.element_node_count ||
        entry.descriptor.material_region_count != request.material_region_count ||
        entry.descriptor.tangent_dof_count != request.operator_request.tangent_dof_count ||
        entry.alpha != request.operator_request.alpha ||
        entry.gamma0 != request.operator_request.gamma0 ||
        entry.strict_gpu != request.operator_request.strict_gpu ||
        entry.descriptor.boundary_kind != request.operator_request.boundary_kind ||
        entry.descriptor.demag_kind != request.operator_request.demag_kind ||
        entry.descriptor.exchange_enabled != request.operator_request.include_exchange ||
        entry.descriptor.zeeman_enabled != request.operator_request.include_zeeman ||
        entry.descriptor.mfem_mesh_available != request.has_mfem_mesh ||
        entry.descriptor.periodic_reduced_mesh != request.periodic_reduced_mesh) {
        return false;
    }
    const std::size_t coord_count = static_cast<std::size_t>(request.node_count * 3u);
    if (entry.nodes_xyz.size() != coord_count ||
        std::memcmp(entry.nodes_xyz.data(), request.nodes_xyz, coord_count * sizeof(double)) != 0) {
        return false;
    }
    const std::size_t elem_count =
        static_cast<std::size_t>(request.element_count * request.element_node_count);
    if (entry.elements.size() != elem_count ||
        std::memcmp(entry.elements.data(), request.elements, elem_count * sizeof(std::uint32_t)) != 0) {
        return false;
    }
    const bool has_mat_ids = request.element_material_ids != nullptr;
    if (has_mat_ids != !entry.element_material_ids.empty()) {
        return false;
    }
    if (has_mat_ids &&
        std::memcmp(
            entry.element_material_ids.data(),
            request.element_material_ids,
            static_cast<std::size_t>(request.element_count) * sizeof(std::uint32_t)) != 0) {
        return false;
    }
    if (entry.tangent_nodes.size() != static_cast<std::size_t>(request.node_count) ||
        std::memcmp(
            entry.tangent_nodes.data(),
            request.tangent_nodes,
            static_cast<std::size_t>(request.node_count) * sizeof(TangentFrameNode)) != 0) {
        return false;
    }
    return true;
}

FrequencyDomainStatus validate_request_basics(
    const MfemOperatorContextRequest &request,
    MfemOperatorContextDiagnostics *out_diagnostics) noexcept
{
    if (request.node_count == 0 || request.element_count == 0 || request.element_node_count < 2) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context requires non-empty mesh topology");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (request.nodes_xyz == nullptr || request.elements == nullptr || request.tangent_nodes == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context requires mesh and tangent buffers");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (request.material_region_count == 0) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context requires material regions");
        }
        return FrequencyDomainStatus::validation_error;
    }
    FrequencyDomainOperatorValidationDiagnostics operator_diagnostics{};
    const FrequencyDomainStatus operator_status =
        validate_frequency_domain_operator_request(request.operator_request, &operator_diagnostics);
    if (operator_status != FrequencyDomainStatus::ok) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, operator_diagnostics.error_message);
        }
        return operator_status;
    }
    if (request.operator_request.node_count != request.node_count) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context node count does not match operator request");
        }
        return FrequencyDomainStatus::validation_error;
    }
    return FrequencyDomainStatus::ok;
}

} // namespace

FrequencyDomainStatus acquire_cached_mfem_operator_context(
    const MfemOperatorContextRequest &request,
    std::shared_ptr<const CachedMfemOperatorContext> *out_context,
    MfemOperatorContextDiagnostics *out_diagnostics,
    bool *out_cache_hit) noexcept
{
    if (out_cache_hit != nullptr) {
        *out_cache_hit = false;
    }
    if (out_diagnostics != nullptr) {
        *out_diagnostics = MfemOperatorContextDiagnostics{};
        out_diagnostics->node_count = request.node_count;
        out_diagnostics->element_count = request.element_count;
        out_diagnostics->tangent_dof_count = request.operator_request.tangent_dof_count;
        out_diagnostics->material_region_count = request.material_region_count;
        out_diagnostics->mfem_mesh_available = request.has_mfem_mesh;
    }
    if (out_context != nullptr) {
        out_context->reset();
    }
    if (out_context == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context requires output handle");
        }
        return FrequencyDomainStatus::validation_error;
    }

    const FrequencyDomainStatus basic_status = validate_request_basics(request, out_diagnostics);
    if (basic_status != FrequencyDomainStatus::ok) {
        return basic_status;
    }

    try {
        const MfemOperatorContextCacheKey key = compute_k_independent_cache_key(request);
        MfemOperatorContextCacheState &cache = context_cache();
        {
            std::lock_guard<std::mutex> lock(cache.mutex);
            for (auto it = cache.entries.begin(); it != cache.entries.end(); ++it) {
                if ((*it)->key == key && cached_entry_matches_request(**it, request)) {
                    std::shared_ptr<const CachedMfemOperatorContext> hit = *it;
                    // Promote to MRU front.
                    if (it != cache.entries.begin()) {
                        cache.entries.erase(it);
                        cache.entries.push_front(hit);
                    }
                    ++cache.hits;
                    *out_context = std::move(hit);
                    if (out_cache_hit != nullptr) {
                        *out_cache_hit = true;
                    }
                    return FrequencyDomainStatus::ok;
                }
            }
        }

        if (!element_indices_are_in_range(request)) {
            if (out_diagnostics != nullptr) {
                copy_error(out_diagnostics->error_message, "MFEM operator context has out-of-range element node index");
            }
            return FrequencyDomainStatus::validation_error;
        }

        auto built = std::make_shared<CachedMfemOperatorContext>();
        built->key = key;
        built->descriptor.node_count = request.node_count;
        built->descriptor.element_count = request.element_count;
        built->descriptor.element_node_count = request.element_node_count;
        built->descriptor.full_dof_count = request.node_count * 3u;
        built->descriptor.tangent_dof_count = request.operator_request.tangent_dof_count;
        built->descriptor.material_region_count = request.material_region_count;
        built->descriptor.boundary_kind = request.operator_request.boundary_kind;
        built->descriptor.demag_kind = request.operator_request.demag_kind;
        built->descriptor.exchange_enabled = request.operator_request.include_exchange;
        built->descriptor.zeeman_enabled = request.operator_request.include_zeeman;
        built->descriptor.uniaxial_anisotropy_enabled = false;
        built->descriptor.demag_enabled =
            request.operator_request.demag_kind != FrequencyDomainDemagKind::none;
        built->descriptor.mfem_mesh_available = request.has_mfem_mesh;
        built->descriptor.periodic_reduced_mesh = request.periodic_reduced_mesh;

        const std::size_t coord_count = static_cast<std::size_t>(request.node_count * 3u);
        built->nodes_xyz.assign(request.nodes_xyz, request.nodes_xyz + coord_count);
        const std::size_t elem_index_count =
            static_cast<std::size_t>(request.element_count * request.element_node_count);
        built->elements.assign(request.elements, request.elements + elem_index_count);
        if (request.element_material_ids != nullptr) {
            built->element_material_ids.assign(
                request.element_material_ids,
                request.element_material_ids + static_cast<std::size_t>(request.element_count));
        }
        built->tangent_nodes.assign(
            request.tangent_nodes,
            request.tangent_nodes + static_cast<std::size_t>(request.node_count));
        built->static_node_weights.assign(static_cast<std::size_t>(request.node_count), 0.0);
        for (std::uint64_t idx = 0; idx < request.element_count * request.element_node_count; ++idx) {
            built->static_node_weights[built->elements[static_cast<std::size_t>(idx)]] +=
                1.0 / static_cast<double>(request.element_node_count);
        }
        built->alpha = request.operator_request.alpha;
        built->gamma0 = request.operator_request.gamma0;
        built->strict_gpu = request.operator_request.strict_gpu;

        std::shared_ptr<const CachedMfemOperatorContext> immutable_ctx = std::move(built);
        std::shared_ptr<const CachedMfemOperatorContext> evicted_ctx;
        {
            std::lock_guard<std::mutex> lock(cache.mutex);
            ++cache.misses;
            // Deduplicate if another thread raced to populate the same key.
            for (auto it = cache.entries.begin(); it != cache.entries.end(); ++it) {
                if ((*it)->key == key && cached_entry_matches_request(**it, request)) {
                    *out_context = *it;
                    return FrequencyDomainStatus::ok;
                }
            }
            if (cache.entries.size() >= kMfemOperatorContextCacheCapacity) {
                evicted_ctx = std::move(cache.entries.back());
                cache.entries.pop_back();
                ++cache.evictions;
            }
            cache.entries.push_front(immutable_ctx);
        }
        // Destroy any evicted context outside the cache lock.
        evicted_ctx.reset();

        *out_context = std::move(immutable_ctx);
        return FrequencyDomainStatus::ok;
    } catch (...) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context allocation failed");
        }
        return FrequencyDomainStatus::operator_error;
    }
}

FrequencyDomainStatus build_mfem_operator_context_descriptor(
    const MfemOperatorContextRequest &request,
    MfemOperatorContextDescriptor *out_descriptor,
    MfemOperatorContextDiagnostics *out_diagnostics) noexcept
{
    if (out_diagnostics != nullptr) {
        *out_diagnostics = MfemOperatorContextDiagnostics{};
        out_diagnostics->node_count = request.node_count;
        out_diagnostics->element_count = request.element_count;
        out_diagnostics->tangent_dof_count = request.operator_request.tangent_dof_count;
        out_diagnostics->material_region_count = request.material_region_count;
        out_diagnostics->mfem_mesh_available = request.has_mfem_mesh;
    }
    if (out_descriptor != nullptr) {
        *out_descriptor = MfemOperatorContextDescriptor{};
    }
    if (out_descriptor == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM operator context requires output descriptor");
        }
        return FrequencyDomainStatus::validation_error;
    }

    std::shared_ptr<const CachedMfemOperatorContext> cached;
    const FrequencyDomainStatus status =
        acquire_cached_mfem_operator_context(request, &cached, out_diagnostics, nullptr);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    *out_descriptor = cached->descriptor;
    return FrequencyDomainStatus::ok;
}

MfemOperatorContextCacheStats mfem_operator_context_cache_stats() noexcept
{
    MfemOperatorContextCacheState &cache = context_cache();
    std::lock_guard<std::mutex> lock(cache.mutex);
    MfemOperatorContextCacheStats stats{};
    stats.hits = cache.hits;
    stats.misses = cache.misses;
    stats.entries = static_cast<std::uint64_t>(cache.entries.size());
    stats.evictions = cache.evictions;
    stats.capacity = static_cast<std::uint64_t>(kMfemOperatorContextCacheCapacity);
    return stats;
}

void clear_mfem_operator_context_cache() noexcept
{
    MfemOperatorContextCacheState &cache = context_cache();
    std::lock_guard<std::mutex> lock(cache.mutex);
    cache.entries.clear();
    cache.hits = 0;
    cache.misses = 0;
    cache.evictions = 0;
}

} // namespace fullmag::fem::frequency_domain
