#pragma once
#include "exchange.hpp"
#include <array>
#include <cstddef>

namespace fullmag::fdm::distributed::detail {
using Tensor = std::array<Vec3, 3>;
// Disable the bulk dipole approximation to use the single-layer volume average.
Tensor newell_tensor(const Vec3& spacing, const std::array<std::ptrdiff_t, 3>& delta,
                      bool allow_dipole = true);
} // namespace fullmag::fdm::distributed::detail
