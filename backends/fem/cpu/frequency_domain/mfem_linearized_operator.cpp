#include "cpu/frequency_domain/mfem_linearized_operator.hpp"
#include "frequency_domain/canonical_digest.hpp"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstring>
#include <limits>

namespace fullmag::fem::frequency_domain {

namespace {
void add_doubles(CanonicalDigestBuilder *digest, const char *name, const double *values, std::uint64_t count) {
    digest->add_u64(std::string(name) + ".count", count);
    for (std::uint64_t i = 0; i < count; ++i) digest->add_double(std::string(name) + "[" + std::to_string(i) + "]", values == nullptr ? 0.0 : values[i]);
}

void copy_mtj_error(char out[256], const char *message) noexcept
{
    if (out == nullptr) {
        return;
    }
    std::strncpy(out, message != nullptr ? message : "", 255u);
    out[255] = '\0';
}

bool valid_mtj_sha256_digest(const char *value) noexcept
{
    if (value == nullptr || std::strlen(value) != 71u ||
        std::strncmp(value, "sha256:", 7u) != 0) {
        return false;
    }
    for (std::size_t i = 7u; i < 71u; ++i) {
        if (!std::isxdigit(static_cast<unsigned char>(value[i]))) {
            return false;
        }
    }
    return true;
}

bool valid_mtj_unit_vector(const double vec[3]) noexcept
{
    if (!std::isfinite(vec[0]) || !std::isfinite(vec[1]) || !std::isfinite(vec[2])) {
        return false;
    }
    const double norm = std::sqrt(vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2]);
    return std::isfinite(norm) && std::abs(norm - 1.0) <= 1.0e-4;
}

bool valid_mtj_tri3_nodes(const std::uint32_t nodes[3], std::uint64_t node_count) noexcept
{
    return nodes[0] < node_count && nodes[1] < node_count && nodes[2] < node_count &&
        nodes[0] != nodes[1] && nodes[0] != nodes[2] && nodes[1] != nodes[2];
}
}

FrequencyDomainStatus validate_modal_mtj_extension_v1(
    const FullmagFemModalMtjExtensionV1 &extension,
    std::uint32_t term_presence_mask,
    std::uint64_t node_count,
    std::uint64_t element_count,
    char error_message[256]) noexcept
{
    copy_mtj_error(error_message, "");
    constexpr std::uint32_t kKnownMtjFlags =
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
        FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT |
        FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT |
        FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING |
        FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN |
        FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL |
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS |
        FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE;
    if (extension.prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        extension.prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        extension.prefix.struct_size < FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_MIN_SIZE ||
        extension.prefix.reserved_flags != 0u ||
        extension.prefix.reserved0 != 0u ||
        (extension.prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0u ||
        extension.reserved0 != 0u ||
        (extension.mtj_flags & ~kKnownMtjFlags) != 0u ||
        extension.schema_version == nullptr ||
        std::strcmp(extension.schema_version, FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA) != 0) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 header, ABI, or flags are invalid");
        return FrequencyDomainStatus::validation_error;
    }
    if (!valid_mtj_sha256_digest(extension.mtj_extension_digest)) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 requires a valid sha256 extension digest");
        return FrequencyDomainStatus::validation_error;
    }
    if ((term_presence_mask & ~FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_KNOWN_TERMS) != 0u) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 term_presence_mask contains unknown bits");
        return FrequencyDomainStatus::validation_error;
    }
    if (extension.dg0_materials != nullptr) {
        const auto &dg0 = *extension.dg0_materials;
        if (dg0.prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
            dg0.prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
            dg0.prefix.struct_size < FULLMAG_FEM_MODAL_DG0_MATERIAL_FIELD_V1_MIN_SIZE ||
            dg0.prefix.reserved_flags != 0u ||
            dg0.prefix.reserved0 != 0u ||
            (dg0.prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0u ||
            dg0.element_count == 0u ||
            (element_count != 0u && dg0.element_count != element_count) ||
            (dg0.ms_per_element_a_per_m == nullptr && dg0.a_ex_per_element_j_per_m == nullptr)) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 DG0 material descriptor is invalid");
            return FrequencyDomainStatus::validation_error;
        }
        if (dg0.ms_per_element_a_per_m != nullptr) {
            for (std::uint64_t elem = 0u; elem < dg0.element_count; ++elem) {
                const double val = dg0.ms_per_element_a_per_m[elem];
                if (!std::isfinite(val) || val < 0.0) {
                    copy_mtj_error(error_message, "mtj_modal_extension_v1 DG0 Ms field contains invalid entries");
                    return FrequencyDomainStatus::validation_error;
                }
            }
        }
        if (dg0.a_ex_per_element_j_per_m != nullptr) {
            for (std::uint64_t elem = 0u; elem < dg0.element_count; ++elem) {
                const double val = dg0.a_ex_per_element_j_per_m[elem];
                if (!std::isfinite(val) || val < 0.0) {
                    copy_mtj_error(error_message, "mtj_modal_extension_v1 DG0 A_ex field contains invalid entries");
                    return FrequencyDomainStatus::validation_error;
                }
            }
        }
    }
    if (extension.volume_only_h_eff0_xyz != nullptr) {
        if (extension.volume_only_h_eff0_xyz_count != 3u * node_count) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 volume_only_h_eff0_xyz count mismatch");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t i = 0u; i < extension.volume_only_h_eff0_xyz_count; ++i) {
            if (!std::isfinite(extension.volume_only_h_eff0_xyz[i])) {
                copy_mtj_error(error_message, "mtj_modal_extension_v1 volume_only_h_eff0_xyz contains non-finite value");
                return FrequencyDomainStatus::validation_error;
            }
        }
    } else if (extension.volume_only_h_eff0_xyz_count != 0u) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 volume_only_h_eff0_xyz_count nonzero with null pointer");
        return FrequencyDomainStatus::validation_error;
    }

    const bool has_surface_terms =
        (term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS) != 0u;
    const bool excludes_surface =
        (extension.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE) != 0u;
    if (has_surface_terms && extension.volume_only_h_eff0_xyz == nullptr && !excludes_surface) {
        copy_mtj_error(
            error_message,
            "mtj_surface_double_counting_risk: surface MTJ terms require volume_only_h_eff0_xyz or H_EFF0_EXCLUDES_SURFACE");
        return FrequencyDomainStatus::validation_error;
    }
    const bool use_lumped_mass =
        (extension.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS) != 0u;
    if (has_surface_terms && !use_lumped_mass) {
        copy_mtj_error(
            error_message,
            "mtj_consistent_mass_surface_unsupported: MTJ surface terms require FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS");
        return FrequencyDomainStatus::validation_error;
    }

    const bool has_iec =
        (term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE) != 0u;
    const bool iec_quadrature =
        (extension.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE) != 0u;
    if (iec_quadrature && !has_iec) {
        copy_mtj_error(error_message, "IEC quadrature flag requires the interlayer exchange term");
        return FrequencyDomainStatus::validation_error;
    }
    if (has_iec) {
        if (extension.rkky_facet_pairs == nullptr || extension.rkky_facet_pair_count == 0u ||
            extension.rkky_facet_pair_count >
                std::numeric_limits<std::size_t>::max() / sizeof(FullmagFemModalRkkyFacetPairV1) ||
            (iec_quadrature && extension.rkky_facet_pair_count % FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT != 0u)) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 RKKY term flag requires rkky_facet_pairs");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t i = 0u; i < extension.rkky_facet_pair_count; ++i) {
            const auto &pair = extension.rkky_facet_pairs[i];
            if (!valid_mtj_tri3_nodes(pair.minus_nodes, node_count) ||
                !valid_mtj_tri3_nodes(pair.plus_nodes, node_count) ||
                !std::isfinite(pair.area_m2) || pair.area_m2 < 0.0 ||
                !std::isfinite(pair.j1_j_per_m2) || !std::isfinite(pair.j2_j_per_m2)) {
                copy_mtj_error(error_message, "mtj_modal_extension_v1 RKKY facet pair contains invalid node or parameter");
                return FrequencyDomainStatus::validation_error;
            }
            if (iec_quadrature && i % FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT != 0u) {
                const auto &first = extension.rkky_facet_pairs[
                    i - i % FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT];
                if (!std::equal(pair.minus_nodes, pair.minus_nodes + 3, first.minus_nodes) ||
                    !std::equal(pair.plus_nodes, pair.plus_nodes + 3, first.plus_nodes) ||
                    pair.area_m2 != first.area_m2) {
                    copy_mtj_error(error_message, "IEC quadrature group must share ordered nodes and area");
                    return FrequencyDomainStatus::validation_error;
                }
            }
        }
    } else if (extension.rkky_facet_pairs != nullptr || extension.rkky_facet_pair_count != 0u) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 carries unadvertised rkky_facet_pairs");
        return FrequencyDomainStatus::validation_error;
    }

    const bool has_eb =
        (term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS) != 0u;
    if (has_eb) {
        if (extension.exchange_bias_facets == nullptr || extension.exchange_bias_facet_count == 0u) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 ExchangeBias term flag requires exchange_bias_facets");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t i = 0u; i < extension.exchange_bias_facet_count; ++i) {
            const auto &facet = extension.exchange_bias_facets[i];
            if (facet.reserved0 != 0u ||
                !valid_mtj_tri3_nodes(facet.nodes, node_count) ||
                !std::isfinite(facet.area_m2) || facet.area_m2 < 0.0 ||
                !std::isfinite(facet.j_eb_j_per_m2) || !std::isfinite(facet.k_rot_j_per_m2) ||
                !valid_mtj_unit_vector(facet.u_eb_xyz)) {
                copy_mtj_error(error_message, "mtj_modal_extension_v1 ExchangeBias facet contains invalid node or parameter");
                return FrequencyDomainStatus::validation_error;
            }
        }
    } else if (extension.exchange_bias_facets != nullptr || extension.exchange_bias_facet_count != 0u) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 carries unadvertised exchange_bias_facets");
        return FrequencyDomainStatus::validation_error;
    }

    const bool has_ipma =
        (term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY) != 0u;
    if (has_ipma) {
        if (extension.ipma_vcma_facets == nullptr || extension.ipma_vcma_facet_count == 0u) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 iPMA/VCMA term flag requires ipma_vcma_facets");
            return FrequencyDomainStatus::validation_error;
        }
        for (std::uint64_t i = 0u; i < extension.ipma_vcma_facet_count; ++i) {
            const auto &facet = extension.ipma_vcma_facets[i];
            const bool uses_vcma = (facet.xi_vcma_j_per_v_m != 0.0 && facet.delta_phi0_v != 0.0);
            if (facet.reserved0 != 0u ||
                !valid_mtj_tri3_nodes(facet.nodes, node_count) ||
                !std::isfinite(facet.area_m2) || facet.area_m2 < 0.0 ||
                !std::isfinite(facet.ks0_j_per_m2) ||
                !std::isfinite(facet.xi_vcma_j_per_v_m) ||
                !std::isfinite(facet.delta_phi0_v) ||
                !std::isfinite(facet.t_barrier_m) ||
                (uses_vcma && !(facet.t_barrier_m > 0.0)) ||
                (!uses_vcma && facet.t_barrier_m < 0.0) ||
                !valid_mtj_unit_vector(facet.n_hat_xyz)) {
                copy_mtj_error(error_message, "mtj_modal_extension_v1 iPMA/VCMA facet contains invalid node or parameter");
                return FrequencyDomainStatus::validation_error;
            }
        }
    } else if (extension.ipma_vcma_facets != nullptr || extension.ipma_vcma_facet_count != 0u) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 carries unadvertised ipma_vcma_facets");
        return FrequencyDomainStatus::validation_error;
    }

    const bool has_stt =
        (term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT) != 0u;
    const bool dl_flag = (extension.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT) != 0u;
    const bool fl_flag = (extension.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT) != 0u;
    const bool non_hermitian_flag = (extension.mtj_flags & FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN) != 0u;
    if (has_stt) {
        if (extension.stt_facet_pairs == nullptr || extension.stt_facet_pair_count == 0u) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 STT term flag requires stt_facet_pairs");
            return FrequencyDomainStatus::validation_error;
        }
        bool saw_nonzero_dl = false;
        bool saw_asymmetric_fl = false;
        for (std::uint64_t i = 0u; i < extension.stt_facet_pair_count; ++i) {
            const auto &facet = extension.stt_facet_pairs[i];
            const bool any_torque_coeff =
                facet.tau_fl_j_per_m2 != 0.0 ||
                facet.dtau_fl_dc0_j_per_m2 != 0.0 ||
                facet.tau_dl_j_per_m2 != 0.0 ||
                facet.dtau_dl_dc0_j_per_m2 != 0.0;
            if ((facet.fl_active > 1u) || (facet.rl_active > 1u) ||
                (facet.fl_receives_torque > 1u) || (facet.rl_receives_torque > 1u) ||
                (facet.fl_active == 0u && facet.rl_active == 0u) ||
                (facet.fl_receives_torque != 0u && facet.fl_active == 0u) ||
                (facet.rl_receives_torque != 0u && facet.rl_active == 0u) ||
                (any_torque_coeff &&
                 facet.fl_receives_torque == 0u && facet.rl_receives_torque == 0u) ||
                (facet.fl_active != 0u && !valid_mtj_tri3_nodes(facet.fl_nodes, node_count)) ||
                (facet.rl_active != 0u && !valid_mtj_tri3_nodes(facet.rl_nodes, node_count)) ||
                (facet.fl_active == 0u && !valid_mtj_unit_vector(facet.fl_equilibrium_m0_xyz)) ||
                (facet.rl_active == 0u && !valid_mtj_unit_vector(facet.rl_equilibrium_m0_xyz)) ||
                !std::isfinite(facet.area_m2) || facet.area_m2 < 0.0 ||
                !std::isfinite(facet.tau_fl_j_per_m2) ||
                !std::isfinite(facet.tau_dl_j_per_m2) ||
                !std::isfinite(facet.dtau_fl_dc0_j_per_m2) ||
                !std::isfinite(facet.dtau_dl_dc0_j_per_m2)) {
                copy_mtj_error(error_message, "mtj_modal_extension_v1 STT facet contains invalid node or parameter");
                return FrequencyDomainStatus::validation_error;
            }
            if (facet.tau_dl_j_per_m2 != 0.0 || facet.dtau_dl_dc0_j_per_m2 != 0.0) {
                saw_nonzero_dl = true;
            }
            if (facet.fl_active != 0u && facet.rl_active != 0u &&
                facet.fl_receives_torque != facet.rl_receives_torque &&
                (facet.tau_fl_j_per_m2 != 0.0 || facet.dtau_fl_dc0_j_per_m2 != 0.0)) {
                saw_asymmetric_fl = true;
            }
        }
        if (saw_asymmetric_fl && !non_hermitian_flag) {
            copy_mtj_error(
                error_message,
                "mtj_modal_extension_v1 one-sided dual-layer FL-STT requires NON_HERMITIAN flag");
            return FrequencyDomainStatus::validation_error;
        }
        if (saw_nonzero_dl && (!dl_flag || !non_hermitian_flag)) {
            copy_mtj_error(
                error_message,
                "mtj_modal_extension_v1 nonzero DL-STT requires INCLUDE_DL_STT and NON_HERMITIAN flags");
            return FrequencyDomainStatus::validation_error;
        }
        if (dl_flag && !non_hermitian_flag) {
            copy_mtj_error(error_message, "mtj_modal_extension_v1 INCLUDE_DL_STT requires NON_HERMITIAN flag");
            return FrequencyDomainStatus::validation_error;
        }
        if (!fl_flag && !dl_flag) {
            copy_mtj_error(
                error_message,
                "mtj_modal_extension_v1 LINEARIZED_STT requires INCLUDE_FL_STT or INCLUDE_DL_STT flag");
            return FrequencyDomainStatus::validation_error;
        }
    } else if (extension.stt_facet_pairs != nullptr || extension.stt_facet_pair_count != 0u ||
               dl_flag || fl_flag) {
        copy_mtj_error(error_message, "mtj_modal_extension_v1 carries unadvertised STT facet pairs or flags");
        return FrequencyDomainStatus::validation_error;
    }

    return FrequencyDomainStatus::ok;
}

void add_modal_mtj_extension_to_digest(
    CanonicalDigestBuilder &digest,
    const FullmagFemModalMtjExtensionV1 *extension,
    std::uint32_t term_presence_mask)
{
    digest.add_u64("mtj_term_presence_mask", term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS);
    if (extension == nullptr) {
        digest.add_u64("mtj_extension.present", 0u);
        return;
    }
    digest.add_u64("mtj_extension.present", 1u);
    digest.add_u64("mtj_extension.abi_version", extension->prefix.abi_version);
    digest.add_u64("mtj_extension.struct_version", extension->prefix.struct_version);
    digest.add_u64("mtj_extension.required_features", extension->prefix.required_features);
    digest.add_u64("mtj_extension.mtj_flags", extension->mtj_flags);
    digest.add_string(
        "mtj_extension.digest",
        extension->mtj_extension_digest != nullptr ? extension->mtj_extension_digest : "");
    if (extension->dg0_materials != nullptr) {
        const auto &dg0 = *extension->dg0_materials;
        digest.add_u64("mtj_dg0.present", 1u);
        digest.add_u64("mtj_dg0.element_count", dg0.element_count);
        add_doubles(
            &digest,
            "mtj_dg0.ms",
            dg0.ms_per_element_a_per_m,
            dg0.ms_per_element_a_per_m != nullptr ? dg0.element_count : 0u);
        add_doubles(
            &digest,
            "mtj_dg0.a_ex",
            dg0.a_ex_per_element_j_per_m,
            dg0.a_ex_per_element_j_per_m != nullptr ? dg0.element_count : 0u);
    } else {
        digest.add_u64("mtj_dg0.present", 0u);
    }
    add_doubles(
        &digest,
        "mtj_volume_only_h_eff0",
        extension->volume_only_h_eff0_xyz,
        extension->volume_only_h_eff0_xyz_count);
    digest.add_u64("mtj_rkky.count", extension->rkky_facet_pair_count);
    for (std::uint64_t i = 0u; i < extension->rkky_facet_pair_count; ++i) {
        const auto &p = extension->rkky_facet_pairs[i];
        const std::string key = "mtj_rkky[" + std::to_string(i) + "]";
        for (int a = 0; a < 3; ++a) {
            digest.add_u64(key + ".m[" + std::to_string(a) + "]", p.minus_nodes[a]);
            digest.add_u64(key + ".p[" + std::to_string(a) + "]", p.plus_nodes[a]);
        }
        digest.add_double(key + ".area", p.area_m2);
        digest.add_double(key + ".j1", p.j1_j_per_m2);
        digest.add_double(key + ".j2", p.j2_j_per_m2);
    }
    // The ordered records and flag above bind every local coefficient to its point.
    digest.add_u64("mtj_eb.count", extension->exchange_bias_facet_count);
    for (std::uint64_t i = 0u; i < extension->exchange_bias_facet_count; ++i) {
        const auto &f = extension->exchange_bias_facets[i];
        const std::string key = "mtj_eb[" + std::to_string(i) + "]";
        for (int a = 0; a < 3; ++a) {
            digest.add_u64(key + ".n[" + std::to_string(a) + "]", f.nodes[a]);
            digest.add_double(key + ".u[" + std::to_string(a) + "]", f.u_eb_xyz[a]);
        }
        digest.add_double(key + ".area", f.area_m2);
        digest.add_double(key + ".jeb", f.j_eb_j_per_m2);
        digest.add_double(key + ".krot", f.k_rot_j_per_m2);
    }
    digest.add_u64("mtj_ipma.count", extension->ipma_vcma_facet_count);
    for (std::uint64_t i = 0u; i < extension->ipma_vcma_facet_count; ++i) {
        const auto &f = extension->ipma_vcma_facets[i];
        const std::string key = "mtj_ipma[" + std::to_string(i) + "]";
        for (int a = 0; a < 3; ++a) {
            digest.add_u64(key + ".n[" + std::to_string(a) + "]", f.nodes[a]);
            digest.add_double(key + ".nhat[" + std::to_string(a) + "]", f.n_hat_xyz[a]);
        }
        digest.add_double(key + ".area", f.area_m2);
        digest.add_double(key + ".ks0", f.ks0_j_per_m2);
        digest.add_double(key + ".xi", f.xi_vcma_j_per_v_m);
        digest.add_double(key + ".dphi0", f.delta_phi0_v);
        digest.add_double(key + ".t", f.t_barrier_m);
    }
    digest.add_u64("mtj_stt.count", extension->stt_facet_pair_count);
    for (std::uint64_t i = 0u; i < extension->stt_facet_pair_count; ++i) {
        const auto &f = extension->stt_facet_pairs[i];
        const std::string key = "mtj_stt[" + std::to_string(i) + "]";
        digest.add_u64(key + ".fl_active", f.fl_active);
        digest.add_u64(key + ".rl_active", f.rl_active);
        digest.add_u64(key + ".fl_receives_torque", f.fl_receives_torque);
        digest.add_u64(key + ".rl_receives_torque", f.rl_receives_torque);
        for (int a = 0; a < 3; ++a) {
            digest.add_u64(key + ".fl[" + std::to_string(a) + "]", f.fl_nodes[a]);
            digest.add_u64(key + ".rl[" + std::to_string(a) + "]", f.rl_nodes[a]);
            digest.add_double(key + ".flm0[" + std::to_string(a) + "]", f.fl_equilibrium_m0_xyz[a]);
            digest.add_double(key + ".rlm0[" + std::to_string(a) + "]", f.rl_equilibrium_m0_xyz[a]);
        }
        digest.add_double(key + ".area", f.area_m2);
        digest.add_double(key + ".tau_fl", f.tau_fl_j_per_m2);
        digest.add_double(key + ".tau_dl", f.tau_dl_j_per_m2);
        digest.add_double(key + ".dtau_fl", f.dtau_fl_dc0_j_per_m2);
        digest.add_double(key + ".dtau_dl", f.dtau_dl_dc0_j_per_m2);
    }
}

bool modal_mtj_extension_is_non_hermitian(
    const FullmagFemModalMtjExtensionV1 *extension,
    std::uint32_t term_presence_mask,
    bool include_gilbert_damping) noexcept
{
    if (include_gilbert_damping) {
        return true;
    }
    if (extension == nullptr) {
        return false;
    }
    if ((extension->mtj_flags &
         (FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT |
          FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING |
          FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN |
          FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL)) != 0u) {
        return true;
    }
    if ((term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT) != 0u &&
        extension->stt_facet_pairs != nullptr) {
        for (std::uint64_t i = 0u; i < extension->stt_facet_pair_count; ++i) {
            const auto &f = extension->stt_facet_pairs[i];
            if (f.tau_dl_j_per_m2 != 0.0 || f.dtau_dl_dc0_j_per_m2 != 0.0) {
                return true;
            }
            if (f.fl_active != 0u && f.rl_active != 0u &&
                f.fl_receives_torque != f.rl_receives_torque &&
                (f.tau_fl_j_per_m2 != 0.0 || f.dtau_fl_dc0_j_per_m2 != 0.0)) {
                return true;
            }
        }
    }
    return false;
}

std::string mfem_linearized_pencil_dependency_digest(
    const MfemLinearizedPencilDependency &dependency)
{
    CanonicalDigestBuilder digest("mfem_linearized_jvp_dependencies.v2");
    const auto &d = dependency.descriptor;
    digest.add_u64("descriptor.node_count", d.node_count); digest.add_u64("descriptor.element_count", d.element_count);
    digest.add_u64("descriptor.element_node_count", d.element_node_count); digest.add_u64("descriptor.full_dof_count", d.full_dof_count);
    digest.add_u64("descriptor.tangent_dof_count", d.tangent_dof_count); digest.add_u64("descriptor.material_region_count", d.material_region_count);
    digest.add_u64("descriptor.boundary_kind", static_cast<std::uint64_t>(d.boundary_kind)); digest.add_u64("descriptor.demag_kind", static_cast<std::uint64_t>(d.demag_kind));
    digest.add_u64("descriptor.exchange_enabled", d.exchange_enabled); digest.add_u64("descriptor.zeeman_enabled", d.zeeman_enabled); digest.add_u64("descriptor.uniaxial_anisotropy_enabled", d.uniaxial_anisotropy_enabled);
    digest.add_u64("descriptor.dmi_enabled", d.dmi_enabled); digest.add_u64("descriptor.demag_enabled", d.demag_enabled); digest.add_u64("descriptor.mfem_mesh_available", d.mfem_mesh_available); digest.add_u64("descriptor.periodic_reduced_mesh", d.periodic_reduced_mesh);
    const auto &l = dependency.layout;
    digest.add_u64("layout.node_count", l.node_count); digest.add_u64("layout.full_dof_count", l.full_dof_count); digest.add_u64("layout.tangent_dof_count", l.tangent_dof_count); digest.add_u64("layout.full_components_per_node", l.full_components_per_node); digest.add_u64("layout.tangent_components_per_node", l.tangent_components_per_node); digest.add_u64("layout.tangent_stride", l.tangent_stride); digest.add_u64("layout.e1_component_offset", l.e1_component_offset); digest.add_u64("layout.e2_component_offset", l.e2_component_offset);
    for (std::uint64_t i = 0; i < d.node_count; ++i) { const auto &n = dependency.nodes[i]; for (int j = 0; j < 3; ++j) { const std::string p = "node[" + std::to_string(i) + "]"; digest.add_double(p + ".m[" + std::to_string(j) + "]", n.m[j]); digest.add_double(p + ".e1[" + std::to_string(j) + "]", n.e1[j]); digest.add_double(p + ".e2[" + std::to_string(j) + "]", n.e2[j]); } }
    digest.add_u64("exchange_edge_count", dependency.exchange_edge_count);
    for (std::uint64_t i = 0; i < dependency.exchange_edge_count; ++i) { const auto &e = dependency.exchange_edges[i]; const std::string p = "exchange[" + std::to_string(i) + "]"; digest.add_u64(p + ".kind", static_cast<std::uint64_t>(e.kind)); digest.add_u64(p + ".node_i", e.node_i); digest.add_u64(p + ".node_j", e.node_j); digest.add_double(p + ".stiffness", e.stiffness); }
    add_doubles(&digest, "h_ext_a_per_m", dependency.h_ext_a_per_m, dependency.h_ext_value_count); add_doubles(&digest, "uniaxial_anisotropy_axis", dependency.uniaxial_anisotropy_axis, dependency.uniaxial_anisotropy_axis_value_count); digest.add_double("uniaxial_anisotropy_field_a_per_m", dependency.uniaxial_anisotropy_field_a_per_m); add_doubles(&digest, "alpha_per_node", dependency.alpha_per_node, dependency.alpha_value_count); digest.add_double("gamma0_m_per_a_s", dependency.gamma0); digest.add_double("alpha", dependency.alpha);
    digest.add_u64("dmi_element_count", dependency.dmi_element_count);
    for (std::uint64_t i = 0; i < dependency.dmi_element_count; ++i) { const auto &e = dependency.dmi_elements[i]; const std::string p = "dmi[" + std::to_string(i) + "]"; digest.add_u64(p + ".kind", static_cast<std::uint64_t>(e.kind)); for (int j = 0; j < 4; ++j) { digest.add_u64(p + ".node[" + std::to_string(j) + "]", e.node_indices[j]); digest.add_double(p + ".shape[" + std::to_string(j) + "]", e.shape[j]); for (int k = 0; k < 3; ++k) digest.add_double(p + ".grad[" + std::to_string(j) + "][" + std::to_string(k) + "]", e.grad_shape[j][k]); } digest.add_double(p + ".weight", e.weight); digest.add_double(p + ".d", e.d); for (int j = 0; j < 3; ++j) digest.add_double(p + ".normal[" + std::to_string(j) + "]", e.normal[j]); }
    add_doubles(&digest, "dmi_lumped_mass", dependency.dmi_lumped_mass, dependency.dmi_lumped_mass_value_count); add_doubles(&digest, "dmi_ms_field", dependency.dmi_ms_field, dependency.dmi_ms_field_value_count); digest.add_double("dmi_uniform_ms", dependency.dmi_uniform_ms); add_doubles(&digest, "demag_tangent_matrix", dependency.demag_tangent_matrix_row_major, dependency.demag_tangent_matrix_value_count); digest.add_string("demag_provider_signature", dependency.demag_provider_signature == nullptr ? "" : dependency.demag_provider_signature);
    digest.add_u64("static_periodic_node_pair_count", dependency.static_periodic_node_pair_count); for (std::uint64_t i = 0; i < dependency.static_periodic_node_pair_count * 2; ++i) digest.add_u64("static_periodic_node_pairs[" + std::to_string(i) + "]", dependency.static_periodic_node_pairs[i]); digest.add_u64("periodic_airbox", dependency.periodic_airbox);
    add_modal_mtj_extension_to_digest(
        digest,
        dependency.mtj_extension,
        dependency.mtj_term_presence_mask);
    if (dependency.exchange_inv_mu0_ms_volume != nullptr &&
        dependency.exchange_inv_mu0_ms_volume_len > 0) {
        add_doubles(
            &digest,
            "exchange_inv_mu0_ms_volume",
            dependency.exchange_inv_mu0_ms_volume,
            dependency.exchange_inv_mu0_ms_volume_len);
    }
    if (dependency.static_h_eff_parallel_a_per_m != nullptr &&
        dependency.static_h_eff_parallel_a_per_m_len > 0) {
        add_doubles(
            &digest,
            "static_h_eff_parallel_a_per_m",
            dependency.static_h_eff_parallel_a_per_m,
            dependency.static_h_eff_parallel_a_per_m_len);
    }
    return digest.sha256_hex();
}

namespace {

void copy_error(char out[128], const char *message) noexcept
{
    if (out == nullptr) {
        return;
    }
    std::strncpy(out, message, 127);
    out[127] = '\0';
}

bool layout_matches_descriptor(
    const MfemOperatorContextDescriptor &descriptor,
    const MfemTangentSpaceLayout &layout) noexcept
{
    return layout.node_count == descriptor.node_count &&
        layout.full_dof_count == descriptor.full_dof_count &&
        layout.tangent_dof_count == descriptor.tangent_dof_count &&
        layout.tangent_components_per_node == 2 &&
        layout.tangent_stride == 2;
}

void zero_buffer(double *buffer, std::uint64_t count) noexcept
{
    if (buffer != nullptr) {
        std::fill(buffer, buffer + count, 0.0);
    }
}

double max_abs_buffer(const double *buffer, std::uint64_t count) noexcept
{
    double max_abs_value = 0.0;
    for (std::uint64_t index = 0; index < count; ++index) {
        max_abs_value = std::max(max_abs_value, std::abs(buffer[index]));
    }
    return max_abs_value;
}

} // namespace

FrequencyDomainStatus apply_mfem_linearized_cpu_operator(
    const MfemOperatorContextDescriptor &descriptor,
    const MfemTangentSpaceLayout &layout,
    const TangentFrameNode *nodes,
    const TangentOperatorEdgeBlock *exchange_edges,
    std::uint64_t exchange_edge_count,
    const double h_ext_a_per_m[3],
    const double uniaxial_anisotropy_axis[3],
    double uniaxial_anisotropy_field_a_per_m,
    const double *alpha_per_node,
    double gamma0,
    double alpha,
    const MfemLinearizedOperatorWorkspace &workspace,
    const double *tangent_in,
    double *out_stiffness_rhs_tangent,
    double *out_mass_tangent,
    MfemLinearizedOperatorDiagnostics *out_diagnostics) noexcept
{
    if (out_diagnostics != nullptr) {
        *out_diagnostics = MfemLinearizedOperatorDiagnostics{};
        out_diagnostics->node_count = descriptor.node_count;
        out_diagnostics->tangent_dof_count = descriptor.tangent_dof_count;
        out_diagnostics->exchange_edge_count = exchange_edge_count;
        out_diagnostics->gamma0 = gamma0;
        out_diagnostics->alpha = alpha;
    }

    if (!layout_matches_descriptor(descriptor, layout)) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator layout does not match descriptor");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (nodes == nullptr ||
        tangent_in == nullptr ||
        out_stiffness_rhs_tangent == nullptr ||
        out_mass_tangent == nullptr ||
        workspace.effective_field_tangent == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires tangent frame and workspace buffers");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (!descriptor.exchange_enabled &&
        !descriptor.zeeman_enabled &&
        !descriptor.uniaxial_anisotropy_enabled &&
        !descriptor.dmi_enabled &&
        !descriptor.demag_enabled) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires at least one field term");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.demag_enabled &&
        descriptor.demag_kind != FrequencyDomainDemagKind::none &&
        workspace.demag_tangent == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized demag requires assembled dynamic demag tangent payload");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.exchange_enabled &&
        (workspace.exchange_tangent == nullptr ||
            exchange_edges == nullptr ||
            exchange_edge_count == 0)) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires exchange workspace and edges");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.zeeman_enabled &&
        (workspace.zeeman_tangent == nullptr ||
            workspace.zeeman_blocks == nullptr ||
            h_ext_a_per_m == nullptr)) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires Zeeman workspace and field");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.uniaxial_anisotropy_enabled &&
        (workspace.uniaxial_anisotropy_tangent == nullptr ||
            workspace.uniaxial_anisotropy_blocks == nullptr ||
            uniaxial_anisotropy_axis == nullptr ||
            !std::isfinite(uniaxial_anisotropy_field_a_per_m))) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires uniaxial anisotropy workspace and finite field");
        }
        return FrequencyDomainStatus::validation_error;
    }
    const bool has_dmi_element_operator =
        workspace.dmi_elements != nullptr ||
        workspace.dmi_element_count != 0 ||
        workspace.dmi_lumped_mass != nullptr ||
        workspace.dmi_delta_xyz != nullptr ||
        workspace.dmi_residual_xyz != nullptr ||
        workspace.dmi_field_xyz != nullptr;
    if (descriptor.dmi_enabled && workspace.dmi_tangent == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires DMI output workspace");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.dmi_enabled &&
        has_dmi_element_operator &&
        (workspace.dmi_elements == nullptr ||
            workspace.dmi_element_count == 0 ||
            workspace.dmi_lumped_mass == nullptr ||
            workspace.dmi_delta_xyz == nullptr ||
            workspace.dmi_residual_xyz == nullptr ||
            workspace.dmi_field_xyz == nullptr)) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires complete DMI element workspace");
        }
        return FrequencyDomainStatus::validation_error;
    }
    if (descriptor.dmi_enabled && !has_dmi_element_operator && workspace.dmi_blocks == nullptr) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, "MFEM linearized operator requires DMI blocks or element data");
        }
        return FrequencyDomainStatus::validation_error;
    }

    const std::uint64_t tangent_dof_count = descriptor.tangent_dof_count;
    zero_buffer(workspace.exchange_tangent, tangent_dof_count);
    zero_buffer(workspace.zeeman_tangent, tangent_dof_count);
    zero_buffer(workspace.uniaxial_anisotropy_tangent, tangent_dof_count);
    zero_buffer(workspace.dmi_tangent, tangent_dof_count);
    zero_buffer(workspace.effective_field_tangent, tangent_dof_count);

    if (descriptor.exchange_enabled) {
        MfemExchangeOperatorDiagnostics exchange_diagnostics{};
        const FrequencyDomainStatus status = apply_mfem_exchange_operator(
            descriptor,
            layout,
            nodes,
            exchange_edges,
            exchange_edge_count,
            tangent_in,
            workspace.exchange_tangent,
            &exchange_diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            if (out_diagnostics != nullptr) {
                copy_error(out_diagnostics->error_message, exchange_diagnostics.error_message);
            }
            return status;
        }
        // Physical linearized exchange field: delta_H_ex = -(1/(mu0*Ms*V_i)) * sum_j w_ij (q_i - R_ij q_j).
        // apply_mfem_exchange_operator computes +sum_j w_ij (q_i - R_ij q_j); negate and apply optional inverse mass.
        double max_abs_exchange = 0.0;
        for (std::uint64_t node = 0; node < descriptor.node_count; ++node) {
            const double inv_w = workspace.exchange_inv_mu0_ms_volume != nullptr
                ? workspace.exchange_inv_mu0_ms_volume[node]
                : 1.0;
            if (!std::isfinite(inv_w) || inv_w < 0.0) {
                if (out_diagnostics != nullptr) {
                    copy_error(out_diagnostics->error_message, "exchange_inv_mu0_ms_volume must be finite and non-negative");
                }
                return FrequencyDomainStatus::validation_error;
            }
            const std::uint64_t d0 = node * 2;
            const std::uint64_t d1 = d0 + 1;
            workspace.exchange_tangent[d0] *= -inv_w;
            workspace.exchange_tangent[d1] *= -inv_w;
            max_abs_exchange = std::max(max_abs_exchange, std::abs(workspace.exchange_tangent[d0]));
            max_abs_exchange = std::max(max_abs_exchange, std::abs(workspace.exchange_tangent[d1]));
        }
        if (out_diagnostics != nullptr) {
            out_diagnostics->max_abs_exchange_field = max_abs_exchange;
        }
    }

    if (descriptor.zeeman_enabled) {
        MfemZeemanOperatorDiagnostics zeeman_diagnostics{};
        const FrequencyDomainStatus status = apply_mfem_zeeman_operator(
            descriptor,
            layout,
            nodes,
            h_ext_a_per_m,
            workspace.zeeman_blocks,
            tangent_in,
            workspace.zeeman_tangent,
            &zeeman_diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            if (out_diagnostics != nullptr) {
                copy_error(out_diagnostics->error_message, zeeman_diagnostics.error_message);
            }
            return status;
        }
        if (out_diagnostics != nullptr) {
            out_diagnostics->max_abs_zeeman_field = zeeman_diagnostics.max_abs_output;
        }
    }

    if (descriptor.uniaxial_anisotropy_enabled) {
        UniaxialAnisotropyTangentOperatorDiagnostics anisotropy_diagnostics{};
        FrequencyDomainStatus status = build_uniaxial_anisotropy_tangent_blocks(
            nodes,
            uniaxial_anisotropy_axis,
            uniaxial_anisotropy_field_a_per_m,
            descriptor.node_count,
            workspace.uniaxial_anisotropy_blocks,
            &anisotropy_diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            if (out_diagnostics != nullptr) {
                copy_error(out_diagnostics->error_message, anisotropy_diagnostics.error_message);
            }
            return status;
        }
        TangentOperatorDiagnostics operator_diagnostics{};
        status = apply_tangent_nodewise_operator(
            workspace.uniaxial_anisotropy_blocks,
            tangent_in,
            TangentWorkspaceShape{
                descriptor.node_count,
                descriptor.full_dof_count,
                descriptor.tangent_dof_count,
            },
            workspace.uniaxial_anisotropy_tangent,
            &operator_diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            if (out_diagnostics != nullptr) {
                copy_error(out_diagnostics->error_message, operator_diagnostics.error_message);
            }
            return status;
        }
        if (out_diagnostics != nullptr) {
            out_diagnostics->max_abs_uniaxial_anisotropy_field =
                operator_diagnostics.max_abs_output;
        }
    }

    if (descriptor.dmi_enabled) {
        MfemDmiOperatorDiagnostics dmi_diagnostics{};
        const FrequencyDomainStatus status = has_dmi_element_operator ?
            apply_mfem_dmi_element_tangent_operator(
                descriptor,
                layout,
                nodes,
                workspace.dmi_elements,
                workspace.dmi_element_count,
                workspace.dmi_lumped_mass,
                workspace.dmi_ms_field,
                workspace.dmi_uniform_ms,
                tangent_in,
                workspace.dmi_delta_xyz,
                workspace.dmi_residual_xyz,
                workspace.dmi_field_xyz,
                workspace.dmi_tangent,
                &dmi_diagnostics) :
            apply_mfem_dmi_operator(
                descriptor,
                layout,
                workspace.dmi_blocks,
                tangent_in,
                workspace.dmi_tangent,
                &dmi_diagnostics);
        if (status != FrequencyDomainStatus::ok) {
            if (out_diagnostics != nullptr) {
                copy_error(out_diagnostics->error_message, dmi_diagnostics.error_message);
            }
            return status;
        }
        if (out_diagnostics != nullptr) {
            out_diagnostics->max_abs_dmi_field = dmi_diagnostics.max_abs_output;
        }
    }

    if (workspace.static_h_eff_parallel_a_per_m != nullptr) {
        for (std::uint64_t node = 0; node < descriptor.node_count; ++node) {
            if (!std::isfinite(workspace.static_h_eff_parallel_a_per_m[node])) {
                if (out_diagnostics != nullptr) {
                    copy_error(out_diagnostics->error_message, "static_h_eff_parallel_a_per_m must be finite");
                }
                return FrequencyDomainStatus::validation_error;
            }
        }
    }

    for (std::uint64_t dof = 0; dof < tangent_dof_count; ++dof) {
        const double exchange_value = descriptor.exchange_enabled ? workspace.exchange_tangent[dof] : 0.0;
        const double zeeman_value = descriptor.zeeman_enabled ? workspace.zeeman_tangent[dof] : 0.0;
        const double anisotropy_value = descriptor.uniaxial_anisotropy_enabled ?
            workspace.uniaxial_anisotropy_tangent[dof] :
            0.0;
        const double dmi_value = descriptor.dmi_enabled ? workspace.dmi_tangent[dof] : 0.0;
        const double demag_value =
            descriptor.demag_enabled && workspace.demag_tangent != nullptr ?
            workspace.demag_tangent[dof] :
            0.0;
        const double static_restoring_value =
            workspace.static_h_eff_parallel_a_per_m != nullptr ?
            -workspace.static_h_eff_parallel_a_per_m[dof / 2] * tangent_in[dof] :
            0.0;
        workspace.effective_field_tangent[dof] =
            exchange_value + zeeman_value + anisotropy_value + dmi_value + demag_value + static_restoring_value;
    }

    TangentPrecessionDiagnostics precession_diagnostics{};
    FrequencyDomainStatus status = apply_tangent_precession_operator(
        nodes,
        workspace.effective_field_tangent,
        TangentWorkspaceShape{
            descriptor.node_count,
            descriptor.full_dof_count,
            descriptor.tangent_dof_count,
        },
        gamma0,
        out_stiffness_rhs_tangent,
        &precession_diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, precession_diagnostics.error_message);
        }
        return status;
    }

    TangentFrequencyMassDiagnostics mass_diagnostics{};
    status = apply_tangent_frequency_mass_operator(
        nodes,
        tangent_in,
        TangentWorkspaceShape{
            descriptor.node_count,
            descriptor.full_dof_count,
            descriptor.tangent_dof_count,
        },
        alpha,
        alpha_per_node,
        out_mass_tangent,
        &mass_diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        if (out_diagnostics != nullptr) {
            copy_error(out_diagnostics->error_message, mass_diagnostics.error_message);
        }
        return status;
    }

    if (out_diagnostics != nullptr) {
        out_diagnostics->max_abs_effective_field = max_abs_buffer(workspace.effective_field_tangent, tangent_dof_count);
        out_diagnostics->max_abs_demag_field =
            descriptor.demag_enabled && workspace.demag_tangent != nullptr ?
            max_abs_buffer(workspace.demag_tangent, tangent_dof_count) :
            0.0;
        out_diagnostics->max_abs_stiffness_rhs = precession_diagnostics.max_abs_rhs;
        out_diagnostics->max_abs_mass_rhs = mass_diagnostics.max_abs_output;
    }
    return FrequencyDomainStatus::ok;
}

FrequencyDomainStatus apply_mfem_linearized_cpu_pencil(
    const MfemOperatorContextDescriptor &descriptor,
    const MfemTangentSpaceLayout &layout,
    const TangentFrameNode *nodes,
    const TangentOperatorEdgeBlock *exchange_edges,
    std::uint64_t exchange_edge_count,
    const double h_ext_a_per_m[3],
    const double uniaxial_anisotropy_axis[3],
    double uniaxial_anisotropy_field_a_per_m,
    const double *alpha_per_node,
    double gamma0,
    double alpha,
    const MfemLinearizedOperatorWorkspace &workspace,
    const double *tangent_in,
    double *out_l_tangent,
    double *out_b_alpha_tangent,
    MfemLinearizedOperatorDiagnostics *out_diagnostics) noexcept
{
    const FrequencyDomainStatus status = apply_mfem_linearized_cpu_operator(
        descriptor,
        layout,
        nodes,
        exchange_edges,
        exchange_edge_count,
        h_ext_a_per_m,
        uniaxial_anisotropy_axis,
        uniaxial_anisotropy_field_a_per_m,
        alpha_per_node,
        gamma0,
        alpha,
        workspace,
        tangent_in,
        out_l_tangent,
        out_b_alpha_tangent,
        out_diagnostics);
    if (status != FrequencyDomainStatus::ok) {
        return status;
    }
    return FrequencyDomainStatus::ok;
}

} // namespace fullmag::fem::frequency_domain
