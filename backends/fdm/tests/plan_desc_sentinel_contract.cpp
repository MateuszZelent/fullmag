#include "fullmag_fdm.h"

#include <array>
#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <string>
#include <type_traits>

namespace {

static_assert(alignof(fullmag_fdm_plan_desc) == 8);
static_assert(sizeof(fullmag_fdm_plan_desc) == 1280);
static_assert(alignof(fullmag_fdm_plan_desc_v2) == 8);
static_assert(sizeof(fullmag_fdm_plan_desc_v2) == 1440);
static_assert(alignof(fullmag_fdm_multilayer_plan_desc_v2) == 8);
static_assert(sizeof(fullmag_fdm_multilayer_plan_desc_v2) == 160);
static_assert(alignof(fullmag_fdm_rotated_interfacial_dmi_desc_v1) == 8);
static_assert(sizeof(fullmag_fdm_rotated_interfacial_dmi_desc_v1) == 24);
#define FULLMAG_FDM_PLAN_V2_HEADER_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, field) == expected);
#define FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, field) == expected);
#define FULLMAG_FDM_PLAN_V2_BASE_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, base) + \
                      offsetof(fullmag_fdm_plan_desc, field) == expected);
#define FULLMAG_FDM_PLAN_V2_GRID_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, base) + \
                      offsetof(fullmag_fdm_plan_desc, grid) + \
                      offsetof(fullmag_fdm_grid_desc, field) == expected);
#define FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, base) + \
                      offsetof(fullmag_fdm_plan_desc, material) + \
                      offsetof(fullmag_fdm_material_desc, field) == expected);
#define FULLMAG_FDM_PLAN_V2_TIME_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, time_policy) + \
                      offsetof(fullmag_fdm_time_policy_desc_v2, field) == expected);
#define FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD(field, expected) \
    static_assert(offsetof(fullmag_fdm_plan_desc_v2, field) == expected);
#include "fullmag_fdm_plan_desc_v2_layout.def"
#undef FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD
#undef FULLMAG_FDM_PLAN_V2_TIME_FIELD
#undef FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD
#undef FULLMAG_FDM_PLAN_V2_GRID_FIELD
#undef FULLMAG_FDM_PLAN_V2_BASE_FIELD
#undef FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD
#undef FULLMAG_FDM_PLAN_V2_HEADER_FIELD

constexpr std::size_t kHeaderFieldCount = 0
#define FULLMAG_FDM_PLAN_V2_HEADER_FIELD(field, expected) +1
#define FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_BASE_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_GRID_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_TIME_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD(field, expected)
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
constexpr std::size_t kAggregateFieldCount = 0
#undef FULLMAG_FDM_PLAN_V2_HEADER_FIELD
#define FULLMAG_FDM_PLAN_V2_HEADER_FIELD(field, expected)
#undef FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD
#define FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD(field, expected) +1
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
constexpr std::size_t kBaseFieldCount = 0
#undef FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD
#define FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD(field, expected)
#undef FULLMAG_FDM_PLAN_V2_BASE_FIELD
#define FULLMAG_FDM_PLAN_V2_BASE_FIELD(field, expected) +1
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
constexpr std::size_t kGridFieldCount = 0
#undef FULLMAG_FDM_PLAN_V2_BASE_FIELD
#define FULLMAG_FDM_PLAN_V2_BASE_FIELD(field, expected)
#undef FULLMAG_FDM_PLAN_V2_GRID_FIELD
#define FULLMAG_FDM_PLAN_V2_GRID_FIELD(field, expected) +1
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
constexpr std::size_t kMaterialFieldCount = 0
#undef FULLMAG_FDM_PLAN_V2_GRID_FIELD
#define FULLMAG_FDM_PLAN_V2_GRID_FIELD(field, expected)
#undef FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD
#define FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD(field, expected) +1
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
constexpr std::size_t kTimeFieldCount = 0
#undef FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD
#define FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD(field, expected)
#undef FULLMAG_FDM_PLAN_V2_TIME_FIELD
#define FULLMAG_FDM_PLAN_V2_TIME_FIELD(field, expected) +1
#undef FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD
#define FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD(field, expected)
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
constexpr std::size_t kExtensionFieldCount = 0
#undef FULLMAG_FDM_PLAN_V2_TIME_FIELD
#define FULLMAG_FDM_PLAN_V2_TIME_FIELD(field, expected)
#undef FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD
#define FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD(field, expected) +1
#include "fullmag_fdm_plan_desc_v2_layout.def"
;
#undef FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD
#undef FULLMAG_FDM_PLAN_V2_TIME_FIELD
#undef FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD
#undef FULLMAG_FDM_PLAN_V2_GRID_FIELD
#undef FULLMAG_FDM_PLAN_V2_BASE_FIELD
#undef FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD
#undef FULLMAG_FDM_PLAN_V2_HEADER_FIELD
static_assert(kHeaderFieldCount == 2);
static_assert(kAggregateFieldCount == 2);
static_assert(kBaseFieldCount == 140);
static_assert(kGridFieldCount == 6);
static_assert(kMaterialFieldCount == 4);
static_assert(kTimeFieldCount == 13);
static_assert(kExtensionFieldCount == 8);

void check(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

template <typename T>
std::enable_if_t<std::is_arithmetic_v<T>> assign_sentinel(T &field, std::size_t seed) {
    field = static_cast<T>(seed + 1);
}

template <typename T, std::size_t N>
void assign_sentinel(T (&field)[N], std::size_t seed) {
    for (std::size_t index = 0; index < N; ++index) {
        assign_sentinel(field[index], seed + index);
    }
}

template <typename T>
void assign_sentinel(const T *&field, std::size_t seed) {
    static std::array<T, 512> storage{};
    field = storage.data() + seed;
}

void assign_sentinel(fullmag_fdm_grid_desc &field, std::size_t seed) {
    field.nx = static_cast<uint32_t>(seed + 1);
    field.ny = static_cast<uint32_t>(seed + 2);
    field.nz = static_cast<uint32_t>(seed + 3);
    field.dx = static_cast<double>(seed + 4);
    field.dy = static_cast<double>(seed + 5);
    field.dz = static_cast<double>(seed + 6);
}

void assign_sentinel(fullmag_fdm_material_desc &field, std::size_t seed) {
    field.saturation_magnetisation = static_cast<double>(seed + 1);
    field.exchange_stiffness = static_cast<double>(seed + 2);
    field.damping = static_cast<double>(seed + 3);
    field.gyromagnetic_ratio = static_cast<double>(seed + 4);
}

void assign_sentinel(fullmag_fdm_precision &field, std::size_t) {
    field = FULLMAG_FDM_PRECISION_DOUBLE;
}

void assign_sentinel(fullmag_fdm_integrator &field, std::size_t) {
    field = FULLMAG_FDM_INTEGRATOR_RK23;
}

void assign_sentinel(fullmag_fdm_zhang_li_formula &field, std::size_t) {
    field = FULLMAG_FDM_ZHANG_LI_MUMAX3_CENTRAL_V1;
}

void assign_sentinel(fullmag_fdm_slonczewski_formula &field, std::size_t) {
    field = FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2;
}

void assign_sentinel(fullmag_fdm_prescribed_sot_formula &field, std::size_t) {
    field = FULLMAG_FDM_PRESCRIBED_SOT_V1;
}

void assign_sentinel(fullmag_fdm_exchange_pair_mode &field, std::size_t) {
    field = FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN;
}

void assign_sentinel(fullmag_fdm_boundary_correction &field, std::size_t) {
    field = FULLMAG_FDM_BOUNDARY_VOLUME;
}

void assign_sentinel(fullmag_fdm_stats_mode &field, std::size_t) {
    field = FULLMAG_FDM_STATS_NONE;
}

void assign_sentinel(fullmag_fdm_adaptive_tolerance_mode &field, std::size_t) {
    field = FULLMAG_FDM_ADAPTIVE_ADVANCED;
}

template <typename T>
std::enable_if_t<
    std::is_arithmetic_v<T> || std::is_enum_v<T> || std::is_pointer_v<T>,
    bool>
semantic_field_equal(const T &left, const T &right) {
    return left == right;
}

template <typename T, std::size_t N>
bool semantic_field_equal(const T (&left)[N], const T (&right)[N]) {
    for (std::size_t index = 0; index < N; ++index) {
        if (!semantic_field_equal(left[index], right[index])) return false;
    }
    return true;
}

bool semantic_field_equal(
    const fullmag_fdm_grid_desc &left,
    const fullmag_fdm_grid_desc &right)
{
    return left.nx == right.nx && left.ny == right.ny && left.nz == right.nz &&
        left.dx == right.dx && left.dy == right.dy && left.dz == right.dz;
}

bool semantic_field_equal(
    const fullmag_fdm_material_desc &left,
    const fullmag_fdm_material_desc &right)
{
    return left.saturation_magnetisation == right.saturation_magnetisation &&
        left.exchange_stiffness == right.exchange_stiffness &&
        left.damping == right.damping &&
        left.gyromagnetic_ratio == right.gyromagnetic_ratio;
}

void populate_distinct_semantic_sentinels(fullmag_fdm_plan_desc_v2 &plan) {
    std::size_t seed = 1;
#define FULLMAG_FDM_PLAN_V2_HEADER_FIELD(field, expected) assign_sentinel(plan.field, seed++);
#define FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_BASE_FIELD(field, expected) \
    assign_sentinel(plan.base.field, seed++);
#define FULLMAG_FDM_PLAN_V2_GRID_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_TIME_FIELD(field, expected) \
    assign_sentinel(plan.time_policy.field, seed++);
#define FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD(field, expected) assign_sentinel(plan.field, seed++);
#include "fullmag_fdm_plan_desc_v2_layout.def"
#undef FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD
#undef FULLMAG_FDM_PLAN_V2_TIME_FIELD
#undef FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD
#undef FULLMAG_FDM_PLAN_V2_GRID_FIELD
#undef FULLMAG_FDM_PLAN_V2_BASE_FIELD
#undef FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD
#undef FULLMAG_FDM_PLAN_V2_HEADER_FIELD
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
}

// The sentinel pass writes counters into the exchange-operator tail as well.
// Keep the pointer and length sentinels, so the receipt check still covers
// them, but give the tail a well-formed FACES discriminant.
void make_exchange_operator_tail_well_formed(fullmag_fdm_plan_desc_v2 &plan) {
    plan.exchange_operator_mode = FULLMAG_FDM_EXCHANGE_OPERATOR_FACES;
    plan.reserved_exchange_operator = 0;
}

void check_semantic_receipt(
    const fullmag_fdm_plan_desc_v2 &plan,
    const fullmag_fdm_plan_desc_v2 &receipt)
{
#define FULLMAG_FDM_CHECK_FIELD(path) \
    check(semantic_field_equal(plan.path, receipt.path), "receipt drift: " #path)
#define FULLMAG_FDM_PLAN_V2_HEADER_FIELD(field, expected) FULLMAG_FDM_CHECK_FIELD(field);
#define FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_BASE_FIELD(field, expected) FULLMAG_FDM_CHECK_FIELD(base.field);
#define FULLMAG_FDM_PLAN_V2_GRID_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD(field, expected)
#define FULLMAG_FDM_PLAN_V2_TIME_FIELD(field, expected) \
    FULLMAG_FDM_CHECK_FIELD(time_policy.field);
#define FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD(field, expected) FULLMAG_FDM_CHECK_FIELD(field);
#include "fullmag_fdm_plan_desc_v2_layout.def"
#undef FULLMAG_FDM_PLAN_V2_EXTENSION_FIELD
#undef FULLMAG_FDM_PLAN_V2_TIME_FIELD
#undef FULLMAG_FDM_PLAN_V2_MATERIAL_FIELD
#undef FULLMAG_FDM_PLAN_V2_GRID_FIELD
#undef FULLMAG_FDM_PLAN_V2_BASE_FIELD
#undef FULLMAG_FDM_PLAN_V2_AGGREGATE_FIELD
#undef FULLMAG_FDM_PLAN_V2_HEADER_FIELD
#undef FULLMAG_FDM_CHECK_FIELD
}

void owner_ingestion_receipt_preserves_every_semantic_field() {
    fullmag_fdm_plan_desc_v2 plan{};
    populate_distinct_semantic_sentinels(plan);
    // The sentinel storage is not a real active mask.  Keep this fixture's
    // boundary open/closed semantics explicit so it exercises receipt copying
    // rather than the rDMI boundary-law validator.
    plan.base.a_field = nullptr;
    plan.base.a_field_len = 0;
    plan.base.active_mask = nullptr;
    plan.base.active_mask_len = 0;
    plan.base.has_interfacial_dmi = 0;
    plan.base.has_bulk_dmi = 0;
    plan.has_rotated_interfacial_dmi = 1;
    make_exchange_operator_tail_well_formed(plan);

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK, "complete v2 descriptor must enter the canonical owner");
    check(ingestion != nullptr, "successful plan ingestion must allocate its narrow owner");

    fullmag_fdm_plan_desc_v2 receipt{};
    status = fullmag_fdm_plan_ingestion_v2_receipt_sized(
        ingestion, &receipt, sizeof(receipt));
    check(status == FULLMAG_FDM_OK, "owner must expose its post-ingestion receipt");
    check_semantic_receipt(plan, receipt);
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void receipt_respects_legacy_output_capacity() {
    fullmag_fdm_plan_desc_v2 plan{};
    populate_distinct_semantic_sentinels(plan);
    // This receipt fixture uses semantic sentinels, not a resolved per-cell
    // Aex field or active mask.  Keep those optional arrays absent so the
    // rDMI boundary-law validator sees the intended scalar material path.
    plan.base.a_field = nullptr;
    plan.base.a_field_len = 0;
    plan.base.active_mask = nullptr;
    plan.base.active_mask_len = 0;
    plan.base.has_interfacial_dmi = 0;
    plan.base.has_bulk_dmi = 0;
    plan.has_rotated_interfacial_dmi = 1;
    make_exchange_operator_tail_well_formed(plan);

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK, "complete v2 descriptor must enter the canonical owner");
    check(ingestion != nullptr, "successful plan ingestion must allocate its narrow owner");

    constexpr std::size_t legacy_size =
        offsetof(fullmag_fdm_plan_desc_v2, has_rotated_interfacial_dmi);
    struct LegacyReceiptStorage {
        alignas(fullmag_fdm_plan_desc_v2) std::array<unsigned char, legacy_size> bytes{};
        std::array<unsigned char, 32> guard{};
    } storage;
    storage.guard.fill(0xA5);
    auto *receipt = reinterpret_cast<fullmag_fdm_plan_desc_v2 *>(storage.bytes.data());
    const uint32_t declared_size = static_cast<uint32_t>(legacy_size);
    std::memcpy(
        reinterpret_cast<unsigned char *>(receipt) +
            offsetof(fullmag_fdm_plan_desc_v2, struct_size),
        &declared_size,
        sizeof(declared_size));

    status = fullmag_fdm_plan_ingestion_v2_receipt(ingestion, receipt);
    check(status == FULLMAG_FDM_OK, "legacy receipt capacity must be accepted");
    check(std::all_of(storage.guard.begin(), storage.guard.end(),
                      [](unsigned char value) { return value == 0xA5; }),
          "legacy receipt must not write beyond its 1384-byte capacity");
    check(receipt->struct_size == legacy_size,
          "legacy receipt must preserve its declared output capacity");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void rotated_dmi_open_boundary_requires_exchange_at_public_ingestion_boundary() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {2, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.base.material.saturation_magnetisation = 8.0e5;
    plan.base.material.exchange_stiffness = 1.3e-11;
    plan.base.material.gyromagnetic_ratio = 2.211e5;
    plan.base.initial_magnetization_xyz = nullptr;
    plan.base.initial_magnetization_len = 0;
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    const int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_ERR_INVALID,
          "open-boundary rotated DMI without Exchange must fail at public ingestion");
    check(ingestion == nullptr,
          "rejected open-boundary rotated DMI must not allocate an ingestion owner");
}

void rotated_dmi_open_boundary_requires_positive_exchange_stiffness_at_public_ingestion_boundary() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {2, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.base.material.saturation_magnetisation = 8.0e5;
    plan.base.material.exchange_stiffness = 0.0;
    plan.base.material.gyromagnetic_ratio = 2.211e5;
    plan.base.enable_exchange = 1;
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_ERR_INVALID,
          "open-boundary rotated DMI must reject zero resolved Aex even with Exchange");
    check(ingestion == nullptr,
          "zero boundary Aex rejection must not allocate an ingestion owner");

    plan.base.material.exchange_stiffness = 1.3e-11;
    status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK,
          "open-boundary rotated DMI must accept positive resolved Aex");
    check(ingestion != nullptr,
          "positive boundary Aex must allocate an ingestion owner");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void rotated_dmi_active_mask_boundary_requires_positive_exchange_stiffness_at_public_ingestion_boundary() {
    const std::array<unsigned char, 3> active = {1, 0, 1};
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {3, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.base.material.saturation_magnetisation = 8.0e5;
    plan.base.material.exchange_stiffness = 0.0;
    plan.base.material.gyromagnetic_ratio = 2.211e5;
    plan.base.enable_exchange = 1;
    plan.base.periodic_x = 1;
    plan.base.periodic_y = 1;
    plan.base.periodic_z = 1;
    plan.base.active_mask = active.data();
    plan.base.active_mask_len = active.size();
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_ERR_INVALID,
          "active-mask rotated DMI must reject zero resolved Aex at the mask boundary");
    check(ingestion == nullptr,
          "zero active-mask boundary Aex rejection must not allocate an owner");

    plan.base.material.exchange_stiffness = 1.3e-11;
    status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK,
          "active-mask rotated DMI must accept positive resolved Aex at the mask boundary");
    check(ingestion != nullptr,
          "positive active-mask boundary Aex must allocate an owner");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void rotated_dmi_zero_is_noop_for_public_open_boundary_exchange_stiffness() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {2, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.base.material.exchange_stiffness = 0.0;
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 0.0;

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    const int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK,
          "D=0 rotated DMI must not require Exchange or positive boundary Aex");
    check(ingestion != nullptr,
          "D=0 rotated DMI must still allocate an ingestion owner");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void rotated_dmi_fully_periodic_boundary_may_omit_exchange() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {3, 2, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.base.periodic_x = 1;
    plan.base.periodic_y = 1;
    plan.base.periodic_z = 1;
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    const int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK,
          "fully periodic rotated DMI need not enable Exchange for the ABI boundary law");
    check(ingestion != nullptr, "fully periodic rotated DMI must allocate an owner");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void rotated_dmi_boundary_exchange_distinguishes_periodic_seams_from_mask_edges() {
    std::array<unsigned char, 3> active = {1, 1, 1};
    std::array<double, 3> exchange = {0.0, 1.3e-11, 1.3e-11};
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {3, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.base.material.exchange_stiffness = 1.3e-11;
    plan.base.enable_exchange = 1;
    plan.base.periodic_x = 1;
    plan.base.periodic_y = 1;
    plan.base.periodic_z = 1;
    plan.base.active_mask = active.data();
    plan.base.active_mask_len = active.size();
    plan.base.a_field = exchange.data();
    plan.base.a_field_len = exchange.size();
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;
    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    check(fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion) == FULLMAG_FDM_OK,
          "a fully active periodic seam is not an open Aex boundary");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
    ingestion = nullptr;
    active[2] = 0;
    check(fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion) == FULLMAG_FDM_ERR_INVALID,
          "mask boundary across the periodic seam must inspect resolved local Aex");
    check(ingestion == nullptr, "invalid masked seam must not allocate an owner");
    exchange[0] = 1.3e-11;
    check(fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion) == FULLMAG_FDM_OK,
          "positive local Aex must allow the masked periodic seam");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void rotated_dmi_flag_constant_and_composition_are_validated() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.periodic_x = 1;
    plan.base.periodic_y = 1;
    plan.base.periodic_z = 1;

    const auto expect_rejected = [&plan](const char *message) {
        fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
        const int status =
            fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
        check(status == FULLMAG_FDM_ERR_INVALID, message);
        check(ingestion == nullptr, "invalid rotated-DMI plan must not allocate an owner");
    };

    plan.has_rotated_interfacial_dmi = 2;
    plan.dmi_D_rotated_interfacial = 3.0e-3;
    expect_rejected("rDMI enable flag must be exactly 0 or 1");

    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = std::numeric_limits<double>::quiet_NaN();
    expect_rejected("NaN rDMI constant must be rejected");

    plan.dmi_D_rotated_interfacial = std::numeric_limits<double>::infinity();
    expect_rejected("infinite rDMI constant must be rejected");

    plan.has_rotated_interfacial_dmi = 0;
    plan.dmi_D_rotated_interfacial = std::numeric_limits<double>::quiet_NaN();
    expect_rejected("non-finite disabled rDMI constant must be rejected");

    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;
    plan.base.has_interfacial_dmi = 1;
    expect_rejected("rDMI cannot be combined with interfacial DMI");

    plan.base.has_interfacial_dmi = 0;
    plan.base.has_bulk_dmi = 1;
    expect_rejected("rDMI cannot be combined with bulk DMI");
}

void exchange_operator_tail_is_validated_at_ingestion() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    std::array<double, 2> faces{1.3e-11, 1.3e-11};

    const auto expect_status = [&plan](int expected, const char *message) {
        fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
        const int status =
            fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
        check(status == expected, message);
        check((ingestion != nullptr) == (expected == FULLMAG_FDM_OK),
              "only an accepted exchange-operator tail may allocate an owner");
        fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
    };

    expect_status(FULLMAG_FDM_OK, "zeroed tail is the uniform operator");

    plan.exchange_operator_mode = FULLMAG_FDM_EXCHANGE_OPERATOR_FACES;
    plan.exchange_face_x_plus = faces.data();
    plan.exchange_face_y_plus = faces.data();
    plan.exchange_face_z_plus = faces.data();
    plan.exchange_face_len = faces.size();
    expect_status(FULLMAG_FDM_OK, "FACES with three arrays is accepted");

    plan.reserved_exchange_operator = 1;
    expect_status(FULLMAG_FDM_ERR_INVALID, "reserved exchange-operator word must be zero");
    plan.reserved_exchange_operator = 0;

    plan.exchange_operator_mode = 2;
    expect_status(FULLMAG_FDM_ERR_INVALID, "unknown exchange-operator mode must be rejected");

    plan.exchange_operator_mode = FULLMAG_FDM_EXCHANGE_OPERATOR_UNIFORM;
    expect_status(FULLMAG_FDM_ERR_INVALID, "UNIFORM must not carry face arrays");

    plan.exchange_operator_mode = FULLMAG_FDM_EXCHANGE_OPERATOR_FACES;
    plan.exchange_face_z_plus = nullptr;
    expect_status(FULLMAG_FDM_ERR_INVALID, "FACES requires all three face arrays");
}

void legacy_v2_size_preserves_layout_and_defaults_the_extension() {
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size =
        static_cast<uint32_t>(offsetof(fullmag_fdm_plan_desc_v2, has_rotated_interfacial_dmi));
    plan.base.material.saturation_magnetisation = 8.0e5;
    plan.time_policy.adaptive_atol = 1.0e-6;
    // Bytes beyond the declared legacy extent must never acquire semantics.
    plan.has_rotated_interfacial_dmi = 1;
    plan.dmi_D_rotated_interfacial = 3.0e-3;

    fullmag_fdm_plan_ingestion_v2 *ingestion = nullptr;
    int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_OK, "legacy 1384-byte v2 descriptor must remain accepted");

    fullmag_fdm_plan_desc_v2 receipt{};
    status = fullmag_fdm_plan_ingestion_v2_receipt(ingestion, &receipt);
    check(status == FULLMAG_FDM_OK, "legacy descriptor must expose a bounded receipt");
    check(receipt.struct_size ==
              offsetof(fullmag_fdm_plan_desc_v2, has_rotated_interfacial_dmi),
          "legacy receipt must advertise its historical extent");
    check(receipt.base.material.saturation_magnetisation == 8.0e5,
          "legacy base field changed during ingestion");
    check(receipt.time_policy.adaptive_atol == 1.0e-6,
          "legacy time policy offset changed during ingestion");
    check(receipt.has_rotated_interfacial_dmi == 0 &&
              receipt.dmi_D_rotated_interfacial == 0.0,
          "legacy descriptor must default the appended rotated-DMI extension");
    fullmag_fdm_plan_ingestion_v2_destroy(ingestion);
}

void incompatible_version_and_size_fail_before_backend_allocation() {
    fullmag_fdm_plan_ingestion_v2 *ingestion =
        reinterpret_cast<fullmag_fdm_plan_ingestion_v2 *>(static_cast<std::uintptr_t>(0x1));
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2 + 1;
    plan.struct_size = sizeof(plan);

    int status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_ERR_ABI, "unknown ABI version must return typed ABI error");
    check(ingestion == nullptr, "unknown ABI version must not allocate a plan owner");

    ingestion =
        reinterpret_cast<fullmag_fdm_plan_ingestion_v2 *>(static_cast<std::uintptr_t>(0x1));
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan) - 1;
    status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_ERR_ABI, "truncated descriptor must return typed ABI error");
    check(ingestion == nullptr, "truncated descriptor must not allocate a plan owner");

    ingestion =
        reinterpret_cast<fullmag_fdm_plan_ingestion_v2 *>(static_cast<std::uintptr_t>(0x1));
    plan.struct_size = sizeof(plan) + 1;
    status = fullmag_fdm_plan_ingestion_v2_create_checked(&plan, &ingestion);
    check(status == FULLMAG_FDM_ERR_ABI, "oversized descriptor must return typed ABI error");
    check(ingestion == nullptr, "oversized descriptor must not allocate a plan owner");

#if FULLMAG_FDM_CONTRACT_HAS_CUDA
    for (auto create : {fullmag_fdm_backend_create_time_policy_v2_checked,
                        fullmag_fdm_backend_create_time_policy_v2_without_async_preview_checked,
                        fullmag_fdm_backend_create_static_probe_v1_checked}) {
        fullmag_fdm_backend *handle =
            reinterpret_cast<fullmag_fdm_backend *>(static_cast<std::uintptr_t>(0x1));
        status = create(&plan, &handle);
        check(status == FULLMAG_FDM_ERR_ABI, "backend checked constructor must preserve ABI error");
        check(handle == nullptr, "ABI rejection must happen before backend allocation");
    }
#endif
}

#if FULLMAG_FDM_CONTRACT_HAS_CUDA
void legacy_unspecified_region_mask_is_rejected_only_with_active_exchange() {
    double magnetization[6] = {1.0, 0.0, 0.0, 0.0, 1.0, 0.0};
    uint32_t region_mask[2] = {1, 2};
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {2, 1, 1, 1e-9, 1e-9, 1e-9};
    plan.base.material = {8e5, 1.3e-11, 0.1, 2.211e5};
    plan.base.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.base.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.base.initial_magnetization_xyz = magnetization;
    plan.base.initial_magnetization_len = 6;
    plan.base.region_mask = region_mask;
    plan.base.region_mask_len = 2;
    plan.base.exchange_pair_default = FULLMAG_FDM_EXCHANGE_PAIR_UNSPECIFIED;
    plan.time_policy.adaptive_tolerance_mode = FULLMAG_FDM_ADAPTIVE_MAX_ERROR;
    plan.time_policy.adaptive_atol = 1e-6;
    plan.time_policy.adaptive_dt_min = 1e-16;
    plan.time_policy.adaptive_dt_max = 1e-14;
    plan.time_policy.adaptive_safety = 0.9;
    plan.time_policy.adaptive_growth_limit = 2.0;
    plan.time_policy.adaptive_shrink_limit = 0.2;

    const auto create_error = [&plan]() {
        fullmag_fdm_backend *handle = nullptr;
        const int status = fullmag_fdm_backend_create_time_policy_v2_checked(&plan, &handle);
        check(status == FULLMAG_FDM_OK && handle != nullptr,
              "legacy UNSPECIFIED descriptor must reach backend ingestion");
        const char *error = fullmag_fdm_backend_last_error(handle);
        const std::string message = error == nullptr ? std::string() : std::string(error);
        fullmag_fdm_backend_destroy(handle);
        return message;
    };

    plan.base.enable_exchange = 0;
    check(create_error().empty(),
          "a region mask kept for observables without exchange must stay accepted");

    plan.base.enable_exchange = 1;
    check(create_error().find("fdm_exchange_pair_unspecified_retired") != std::string::npos,
          "UNSPECIFIED with a region mask and active exchange must not re-couple regions");
}

void checked_backend_constructor_accepts_a_runtime_valid_plan() {
    constexpr double dt = 5.0e-13;
    constexpr double alpha = 0.1;
    constexpr double gamma = 2.211e5;
    constexpr double field = 2.0e5;
    double magnetization[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {1, 1, 1, 1e-9, 1e-9, 1e-9};
    plan.base.material = {8e5, 1.3e-11, 0.1, 2.211e5};
    plan.base.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.base.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.base.has_external_field = 1;
    plan.base.external_field_am[2] = field;
    plan.base.initial_magnetization_xyz = magnetization;
    plan.base.initial_magnetization_len = 3;
    plan.base.exchange_pair_default = FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN;
    plan.time_policy.adaptive_tolerance_mode = FULLMAG_FDM_ADAPTIVE_MAX_ERROR;
    plan.time_policy.adaptive_atol = 1e-6;
    plan.time_policy.adaptive_dt_min = 1e-16;
    plan.time_policy.adaptive_dt_max = 1e-14;
    plan.time_policy.adaptive_safety = 0.9;
    plan.time_policy.adaptive_growth_limit = 2.0;
    plan.time_policy.adaptive_shrink_limit = 0.2;

    fullmag_fdm_backend *handle = nullptr;
    const int status = fullmag_fdm_backend_create_time_policy_v2_checked(&plan, &handle);
    check(status == FULLMAG_FDM_OK, "runtime-valid descriptor must pass checked constructor");
    check(handle != nullptr, "successful checked constructor must return a backend handle");
    check(fullmag_fdm_backend_last_error(handle) == nullptr,
          "runtime-valid descriptor must complete backend ingestion without deferred error");

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, dt, &stats) == FULLMAG_FDM_OK,
          "checked v2 descriptor must execute a CUDA step");
    std::array<double, 3> actual{};
    check(fullmag_fdm_backend_copy_field_f64(
              handle, FULLMAG_FDM_OBSERVABLE_M, actual.data(), actual.size()) ==
              FULLMAG_FDM_OK,
          "checked v2 descriptor must expose the accepted CUDA state");
    const double phase = gamma * field * dt / (1.0 + alpha * alpha);
    const double transverse = 1.0 / std::cosh(alpha * phase);
    const std::array<double, 3> expected = {
        transverse * std::cos(phase),
        transverse * std::sin(phase),
        std::tanh(alpha * phase),
    };
    for (std::size_t component = 0; component < actual.size(); ++component) {
        check(std::abs(actual[component] - expected[component]) <= 2.0e-5,
              "checked v2 descriptor CUDA step failed the macrospin oracle");
    }

    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    check(fullmag_fdm_backend_execution_receipt_v2(handle, &receipt) == FULLMAG_FDM_OK,
          "checked v2 descriptor must publish an execution receipt");
    check(receipt.executed_backend == FULLMAG_FDM_EXECUTED_CUDA_FDM &&
              receipt.fallback_count == 0 && receipt.accounting_valid == 1,
          "checked v2 descriptor receipt must prove accounted CUDA execution without fallback");
    fullmag_fdm_backend_destroy(handle);
}
#endif

} // namespace

int main() {
    owner_ingestion_receipt_preserves_every_semantic_field();
    receipt_respects_legacy_output_capacity();
    legacy_v2_size_preserves_layout_and_defaults_the_extension();
    rotated_dmi_open_boundary_requires_exchange_at_public_ingestion_boundary();
    rotated_dmi_open_boundary_requires_positive_exchange_stiffness_at_public_ingestion_boundary();
    rotated_dmi_active_mask_boundary_requires_positive_exchange_stiffness_at_public_ingestion_boundary();
    rotated_dmi_zero_is_noop_for_public_open_boundary_exchange_stiffness();
    rotated_dmi_fully_periodic_boundary_may_omit_exchange();
    rotated_dmi_boundary_exchange_distinguishes_periodic_seams_from_mask_edges();
    rotated_dmi_flag_constant_and_composition_are_validated();
    exchange_operator_tail_is_validated_at_ingestion();
    incompatible_version_and_size_fail_before_backend_allocation();
#if FULLMAG_FDM_CONTRACT_HAS_CUDA
    checked_backend_constructor_accepts_a_runtime_valid_plan();
    legacy_unspecified_region_mask_is_rejected_only_with_active_exchange();
#endif
    std::printf("semantic versioned FDM plan descriptor contract OK\n");
    return 0;
}
