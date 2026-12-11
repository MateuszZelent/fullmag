#include "fullmag_fem.h"

#include <array>
#include <cstring>
#include <iostream>

int main()
{
    std::array<char, 4096> output{};
    const int status = fullmag_fem_magnon_polaron_probe_v1(
        "dispersive_nep_synthetic", output.data(), output.size());
    if (status != FULLMAG_FEM_OK) {
        std::cerr << output.data() << '\n';
        if (std::strstr(output.data(), "requires oneMKL PARDISO") != nullptr) return 77;
        return 1;
    }
    if (std::strstr(output.data(), "\"ok\":true") == nullptr ||
        std::strstr(output.data(), "\"max_schur_backward_error\":") == nullptr) {
        std::cerr << "unexpected dispersive NEP probe output: " << output.data() << '\n';
        return 1;
    }
    std::cout << output.data() << '\n';
    return 0;
}
