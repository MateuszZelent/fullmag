#pragma once

#include "context.hpp"

#include <string>

/*
 * Native FEM C ABI backend handle storage.
 *
 * This private backend header owns the concrete storage behind the opaque
 * `fullmag_fem_backend` C ABI handle: the native FEM Context plus the last
 * per-handle error string. It does not own public ABI declarations, Context
 * construction sequencing, runtime lifecycle helpers, or physics modules.
 */
struct fullmag_fem_backend {
    fullmag::fem::Context context;
    std::string last_error;
};

void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

namespace fullmag::fem {

// The versioned create gate is necessary but insufficient: a consumer can
// reuse the same public handle for other physics after construction.
inline bool reject_unqualified_mapped_operation(fullmag_fem_backend *handle, const char *operation)
{
    if (!handle || handle->context.mesh.geometry_edges.empty()) return false;
    fullmag_fem_set_handle_error(handle, std::string(operation) +
        " is unavailable on mapped magnetic FEM. Select CPU PG-BB or driven response. "
        "fallback=none");
    return true;
}

} // namespace fullmag::fem
