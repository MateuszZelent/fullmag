#include "../cpu/elastodynamics/elastodynamics_cpu.hpp"

#include <algorithm>
#include <cstdint>
#include <utility>

int main()
{
    using namespace fullmag::fdm::cpu;
    AlignedPaddedF64Buffer buffer;
    for (const size_t count : {1u, 8u, 17u, 4097u}) {
        if (!buffer.allocate_uninitialized(count) || !buffer.data()) return 1;
        if (reinterpret_cast<std::uintptr_t>(buffer.data()) % kCacheAlignBytes != 0) return 2;
        if (buffer.count != count || buffer.alloc_count < count + kTailPadFp64) return 3;
        std::fill_n(buffer.data(), buffer.alloc_count, 1.0);
        AlignedPaddedF64Buffer copy(buffer);
        if (!copy.data() || copy.data() == buffer.data() || copy[count - 1] != 1.0) return 4;
        buffer = std::move(copy);
        if (copy.data() || buffer[buffer.alloc_count - 1] != 1.0) return 5;
    }
    if (!buffer.allocate_uninitialized(0) || buffer.data() || buffer.alloc_count) return 6;
    buffer.release();
    return 0;
}
