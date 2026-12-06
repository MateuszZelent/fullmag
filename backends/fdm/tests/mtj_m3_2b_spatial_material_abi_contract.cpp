/*
 * mtj_m3_2b_spatial_material_abi_contract.cpp - Verify M3.2b additive spatial
 * material field ABI layouts, capability bit, and fail-closed CPU/CUDA entry guards.
 */

#include "fullmag_fdm.h"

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

void verify_struct_layouts_and_capability() {
    check(
        FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1 == (UINT64_C(1) << 6),
        "capability bit 6 mismatch");

    check(sizeof(fullmag_fdm_spatial_material_fields_desc_v1) == 32,
          "spatial_material_fields_desc_v1 size");
    check(alignof(fullmag_fdm_spatial_material_fields_desc_v1) == 8,
          "spatial_material_fields_desc_v1 align");
    check(offsetof(fullmag_fdm_spatial_material_fields_desc_v1, abi_version) == 0,
          "abi_version offset");
    check(offsetof(fullmag_fdm_spatial_material_fields_desc_v1, struct_size) == 4,
          "struct_size offset");
    check(offsetof(fullmag_fdm_spatial_material_fields_desc_v1, anisotropy_axis_xyz) == 8,
          "anisotropy_axis_xyz offset");
    check(offsetof(fullmag_fdm_spatial_material_fields_desc_v1, anisotropy_axis_len) == 16,
          "anisotropy_axis_len offset");
    check(offsetof(fullmag_fdm_spatial_material_fields_desc_v1, reserved0) == 24,
          "reserved0 offset");

    check(sizeof(fullmag_fdm_layer_spatial_material_v1) == 88,
          "layer_spatial_material_v1 size");
    check(alignof(fullmag_fdm_layer_spatial_material_v1) == 8,
          "layer_spatial_material_v1 align");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, cell_count) == 8,
          "layer cell_count offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, ms_field) == 16,
          "layer ms_field offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, a_field) == 24,
          "layer a_field offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, alpha_field) == 32,
          "layer alpha_field offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, ku1_field) == 40,
          "layer ku1_field offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, ku2_field) == 48,
          "layer ku2_field offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, anisotropy_axis_xyz) == 56,
          "layer anisotropy_axis_xyz offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, exchange_face_x_plus) == 64,
          "layer exchange_face_x_plus offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, exchange_face_y_plus) == 72,
          "layer exchange_face_y_plus offset");
    check(offsetof(fullmag_fdm_layer_spatial_material_v1, exchange_face_z_plus) == 80,
          "layer exchange_face_z_plus offset");

    check(sizeof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1) == 24,
          "multilayer_spatial_material_fields_desc_v1 size");
    check(alignof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1) == 8,
          "multilayer_spatial_material_fields_desc_v1 align");
    check(offsetof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1, layers) == 8,
          "multilayer layers offset");
    check(offsetof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1, entry_count) == 16,
          "multilayer entry_count offset");
    check(offsetof(fullmag_fdm_multilayer_spatial_material_fields_desc_v1, reserved0) == 20,
          "multilayer reserved0 offset");

    const uint64_t caps = fullmag_fdm_capability_bits_v1();
#if FULLMAG_FDM_TEST_CUDA_BUILD
    check((caps & FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1) != 0,
          "CUDA build must advertise FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1");
#else
    check((caps & FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1) == 0,
          "CPU-only build must not advertise FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1");
#endif
}

void verify_null_and_cpu_only_guards() {
    fullmag_fdm_spatial_material_fields_desc_v1 single_desc{};
    single_desc.abi_version = FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1;
    single_desc.struct_size = sizeof(single_desc);

    fullmag_fdm_multilayer_spatial_material_fields_desc_v1 ml_desc{};
    ml_desc.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
    ml_desc.struct_size = sizeof(ml_desc);

    check(fullmag_fdm_backend_set_spatial_material_fields_v1(nullptr, &single_desc) ==
              FULLMAG_FDM_ERR_INVALID,
          "null handle must fail single-grid setter with ERR_INVALID");
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(
              reinterpret_cast<fullmag_fdm_backend *>(0x1), nullptr) == FULLMAG_FDM_ERR_INVALID,
          "null descriptor must fail single-grid setter with ERR_INVALID");

    check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(nullptr, &ml_desc) ==
              FULLMAG_FDM_ERR_INVALID,
          "null handle must fail multilayer setter with ERR_INVALID");
    check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(
              reinterpret_cast<fullmag_fdm_backend *>(0x1), nullptr) == FULLMAG_FDM_ERR_INVALID,
          "null descriptor must fail multilayer setter with ERR_INVALID");

#if !FULLMAG_FDM_TEST_CUDA_BUILD
    auto *dummy = reinterpret_cast<fullmag_fdm_backend *>(0x1);
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(dummy, &single_desc) ==
              FULLMAG_FDM_ERR_CUDA,
          "CPU-only single-grid setter must return ERR_CUDA");
    check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(dummy, &ml_desc) ==
              FULLMAG_FDM_ERR_CUDA,
          "CPU-only multilayer setter must return ERR_CUDA");

    fullmag_fdm_spatial_material_fields_desc_v1 bad_single = single_desc;
    bad_single.abi_version = 999u;
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(dummy, &bad_single) ==
              FULLMAG_FDM_ERR_ABI,
          "bad single-grid ABI version must fail with ERR_ABI");

    fullmag_fdm_multilayer_spatial_material_fields_desc_v1 bad_ml = ml_desc;
    bad_ml.struct_size = 0u;
    check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(dummy, &bad_ml) ==
              FULLMAG_FDM_ERR_ABI,
          "bad multilayer ABI size must fail with ERR_ABI");
#endif
}

} // namespace

int main() {
    verify_struct_layouts_and_capability();
    verify_null_and_cpu_only_guards();
    std::printf("M3.2b spatial material ABI contract: PASS\n");
    return 0;
}
