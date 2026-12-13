// One managed executable, with a fresh process for each selected native contract.
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <spawn.h>
#include <sys/wait.h>
#include <unistd.h>

int fem_autonomous_orbit_contract_main();
int fem_autonomous_orbit_abi_contract_main();
int fem_driven_orbit_contract_main();
int fem_driven_orbit_abi_contract_main();
int fem_floquet_hill_contract_main(int, char **);

namespace {
int floquet()
{
    char name[] = "fem_floquet_hill_contract";
    char *args[]{name, nullptr};
    return fem_floquet_hill_contract_main(1, args);
}

} // namespace

#if defined(FULLMAG_GPU_NONLINEAR_SUITE)
int fem_gpu_orbit_field_main();
int fem_gpu_harmonic_balance_main();
int fem_gpu_driven_orbit_main();
int fem_gpu_autonomous_orbit_main();
int fem_gpu_floquet_hill_main();

namespace {
constexpr const char *suite = "fem-gpu-nonlinear";
constexpr struct Case {
    const char *name;
    int (*run)();
} cases[]{
    {"orbit-field", fem_gpu_orbit_field_main},
    {"harmonic-balance", fem_gpu_harmonic_balance_main},
    {"driven-orbit", fem_gpu_driven_orbit_main},
    {"autonomous-orbit", fem_gpu_autonomous_orbit_main},
    {"floquet-hill", fem_gpu_floquet_hill_main},
    {"cpu-driven-orbit", fem_driven_orbit_contract_main},
    {"cpu-driven-abi", fem_driven_orbit_abi_contract_main},
    {"cpu-autonomous-orbit", fem_autonomous_orbit_contract_main},
    {"cpu-autonomous-abi", fem_autonomous_orbit_abi_contract_main},
    {"cpu-floquet-hill", floquet},
};
#else
int fem_conservative_orbit_contract_main();
int fem_conservative_orbit_branch_contract_main();
int fem_conservative_orbit_abi_contract_main();
int fem_periodic_orbit_field_contract_main();
int fem_waveguide_orbit_field_contract_main();
int fem_waveguide_orbit_abi_contract_main();
int fem_dispersive_nep_contract_main();

namespace {
constexpr const char *suite = "fem-cpu-nonlinear";
constexpr struct Case {
    const char *name;
    int (*run)();
} cases[]{
    {"conservative-orbit", fem_conservative_orbit_contract_main},
    {"conservative-branch", fem_conservative_orbit_branch_contract_main},
    {"conservative-abi", fem_conservative_orbit_abi_contract_main},
    {"driven-orbit", fem_driven_orbit_contract_main},
    {"driven-abi", fem_driven_orbit_abi_contract_main},
    {"autonomous-orbit", fem_autonomous_orbit_contract_main},
    {"autonomous-abi", fem_autonomous_orbit_abi_contract_main},
    {"periodic-field", fem_periodic_orbit_field_contract_main},
    {"waveguide-field", fem_waveguide_orbit_field_contract_main},
    {"waveguide-abi", fem_waveguide_orbit_abi_contract_main},
    {"floquet-hill", floquet},
    {"dispersive-nep", fem_dispersive_nep_contract_main},
};
#endif

bool run_isolated(char *executable, const char *name)
{
    char *args[]{executable, const_cast<char *>(name), nullptr};
    pid_t pid{};
    const int error = posix_spawn(&pid, "/proc/self/exe", nullptr, nullptr, args, environ);
    if (error != 0) {
        std::fprintf(stderr, "Cannot start %s: %s\n", name, std::strerror(error));
        return false;
    }
    int status = 0;
    pid_t child;
    do {
        child = waitpid(pid, &status, 0);
    } while (child < 0 && errno == EINTR);
    // A skip (77), abnormal exit or signal cannot qualify a package.
    return child == pid && WIFEXITED(status) && WEXITSTATUS(status) == 0;
}
} // namespace

int main(int argc, char **argv)
{
    if (argc != 1) {
        for (const auto &test : cases) {
            if (argc == 2 && std::strcmp(test.name, argv[1]) == 0) {
                return test.run();
            }
        }
        return 2;
    }
    bool passed = true;
    for (const auto &test : cases) {
        const bool ok = run_isolated(argv[0], test.name);
        std::fprintf(stderr, "%s %s %s\n", suite, test.name, ok ? "PASS" : "FAIL");
        passed &= ok;
    }
    return passed ? 0 : 1;
}
