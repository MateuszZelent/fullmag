#include "../cpu/elastodynamics/elastodynamics_cpu.hpp"
#include "magnetic_overlap_fixture.hpp"

int main() {
    return magnetic_overlap_contract<fullmag::fdm::cpu::CpuElasticMaterial>();
}
