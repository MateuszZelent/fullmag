/* Shared C ABI for the CUDA host-thread scheduling mode captured at backend
 * initialization. This records CUDA's effective schedule policy; `auto` does
 * not identify which heuristic branch the runtime chooses for a given wait.
 */
#ifndef FULLMAG_CUDA_WAIT_MODE_H
#define FULLMAG_CUDA_WAIT_MODE_H

#include <stdint.h>

#define FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1 1u

typedef enum {
    FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT = 0,
    FULLMAG_CUDA_WAIT_MODE_REQUEST_SPIN = 1,
    FULLMAG_CUDA_WAIT_MODE_REQUEST_YIELD = 2,
    FULLMAG_CUDA_WAIT_MODE_REQUEST_BLOCKING = 3,
} fullmag_cuda_wait_mode_request_v1;

typedef enum {
    FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT = 0,
    FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED = 1,
} fullmag_cuda_wait_mode_resolution_v1;

/* Values match cudaDeviceSchedule* after applying cudaDeviceScheduleMask. */
typedef enum {
    FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_AUTO = 0,
    FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN = 1,
    FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD = 2,
    FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING = 4,
} fullmag_cuda_wait_mode_effective_v1;
#define FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN UINT32_MAX

typedef struct fullmag_cuda_wait_mode_provenance_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t requested_mode;          /* fullmag_cuda_wait_mode_request_v1 */
    uint32_t resolution;              /* fullmag_cuda_wait_mode_resolution_v1 */
    uint32_t effective_mode;          /* fullmag_cuda_wait_mode_effective_v1 */
    uint32_t effective_schedule_flags; /* CUDA schedule-mask bits returned by runtime */
} fullmag_cuda_wait_mode_provenance_v1;

#endif
