/*
 * mtj_multilayer_abi_v1_contract.cpp - Verify frozen §5.1 MTJ ABI v1 struct sizes,
 * offsets, alignment, and fail-closed null/ABI validation.
 */

#include "fullmag_fdm.h"
#include "mtj_abi_v1.h"

#include <cstddef>
#include <cstdio>
#include <cstdlib>

namespace {

void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void verify_struct_layouts() {
    check(sizeof(fullmag_abi_prefix_v1) == 32, "prefix size");
    check(alignof(fullmag_abi_prefix_v1) == 8, "prefix align");
    check(offsetof(fullmag_abi_prefix_v1, abi_version) == 0, "prefix abi_version");
    check(offsetof(fullmag_abi_prefix_v1, struct_version) == 4, "prefix struct_version");
    check(offsetof(fullmag_abi_prefix_v1, struct_size) == 8, "prefix struct_size");
    check(offsetof(fullmag_abi_prefix_v1, reserved_flags) == 12, "prefix reserved_flags");
    check(offsetof(fullmag_abi_prefix_v1, required_features) == 16, "prefix required_features");
    check(offsetof(fullmag_abi_prefix_v1, reserved0) == 24, "prefix reserved0");

    check(sizeof(fullmag_mtj_interlayer_exchange_desc_v1) == 88, "iec size");
    check(offsetof(fullmag_mtj_interlayer_exchange_desc_v1, j1_j_per_m2) == 72, "iec j1 offset");
    check(offsetof(fullmag_mtj_interlayer_exchange_desc_v1, j2_j_per_m2) == 80, "iec j2 offset");

    check(sizeof(fullmag_mtj_exchange_bias_desc_v1) == 120, "eb size");
    check(offsetof(fullmag_mtj_exchange_bias_desc_v1, j_eb_j_per_m2) == 48, "eb j_eb offset");
    check(offsetof(fullmag_mtj_exchange_bias_desc_v1, direction_unit) == 64, "eb dir offset");
    check(offsetof(fullmag_mtj_exchange_bias_desc_v1, face_area_m2) == 112, "eb area offset");

    check(sizeof(fullmag_mtj_interfacial_anisotropy_desc_v1) == 112, "ipma size");
    check(offsetof(fullmag_mtj_interfacial_anisotropy_desc_v1, k_s_j_per_m2) == 48, "ipma ks offset");
    check(offsetof(fullmag_mtj_interfacial_anisotropy_desc_v1, normal_unit) == 72, "ipma normal offset");
    check(offsetof(fullmag_mtj_interfacial_anisotropy_desc_v1, face_area_m2) == 104, "ipma area offset");

    check(sizeof(fullmag_mtj_tunnel_barrier_desc_v1) == 184, "tb size");
    check(sizeof(fullmag_mtj_circuit_desc_v1) == 144, "circuit size");
    check(sizeof(fullmag_mtj_circuit_stage_state_v1) == 152, "stage state size");
    check(sizeof(fullmag_mtj_electrical_observables_v1) == 128, "observables size");
    check(sizeof(fullmag_vortex_core_state_v1) == 80, "vortex core state size");

    check(sizeof(fullmag_fdm_mtj_iec_desc_v1) == 96, "fdm iec wrapper size");
    check(sizeof(fullmag_fdm_mtj_eb_desc_v1) == 128, "fdm eb wrapper size");
    check(sizeof(fullmag_fdm_mtj_ipma_desc_v1) == 120, "fdm ipma wrapper size");
}

void verify_null_handle_rejected() {
    const int rc = fullmag_fdm_backend_set_multilayer_mtj_v1(
        nullptr, nullptr, 0, nullptr, 0, nullptr, 0);
#if FULLMAG_FDM_TEST_CUDA_BUILD
    check(rc == FULLMAG_FDM_ERR_INVALID, "null handle must fail with ERR_INVALID");
#else
    check(rc == FULLMAG_FDM_ERR_CUDA, "CPU-only build must fail with ERR_CUDA");
#endif
}

} // namespace

int main() {
    verify_struct_layouts();
    verify_null_handle_rejected();
    std::printf("MTJ multilayer ABI v1 contract: PASS\n");
    return 0;
}
