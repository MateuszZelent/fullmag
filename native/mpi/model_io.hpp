#pragma once

#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <limits>

namespace fullmag::mpi::solve::model_io {
// v2 records are packed little-endian words, independent of host alignment.
inline bool word(std::istream &in, std::uint64_t &v) {
    unsigned char b[8];
    if (!in.read(reinterpret_cast<char *>(b), sizeof(b))) return false;
    v = 0;
    for (unsigned i = 0; i < 8; ++i) v |= std::uint64_t(b[i]) << (8 * i);
    return true;
}
inline bool real(std::istream &in, double &v) {
    static_assert(sizeof(double) == 8 && std::numeric_limits<double>::is_iec559);
    std::uint64_t bits;
    if (!word(in, bits)) return false;
    std::memcpy(&v, &bits, sizeof(v));
    return std::isfinite(v);
}
template<std::size_t N> bool reals(std::istream &in, std::array<double, N> &v) {
    for (auto &x : v) if (!real(in, x)) return false;
    return true;
}
inline bool seek(std::istream &in, std::uint64_t offset) {
    if (offset > static_cast<std::uint64_t>(std::numeric_limits<std::streamoff>::max())) return false;
    in.clear();
    return bool(in.seekg(static_cast<std::streamoff>(offset)));
}
inline bool unit(const std::array<double, 3> &m) {
    return std::abs(std::hypot(m[0], m[1], m[2]) - 1.0) <= 1e-10;
}
inline bool zero(const std::array<double, 3> &m) {
    return m[0] == 0 && m[1] == 0 && m[2] == 0;
}
} // namespace fullmag::mpi::solve::model_io
