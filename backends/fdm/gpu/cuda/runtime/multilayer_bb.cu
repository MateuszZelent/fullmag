// Resident FP64 PG-BB vector algebra and layer-local physical reductions.
// The host owns Armijo/BB scalar decisions; no field is downloaded here.
#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "kernels.hpp"
#include "../interactions/prescribed_mel.cuh"
#include "../interactions/dmi_bond_moriya.cuh"
#include <cuda_runtime.h>
#include <cmath>
#include <algorithm>
#include <cfloat>
#include <vector>

namespace fullmag { namespace fdm {
extern void set_cuda_error(Context &, const char *, cudaError_t);
namespace {
constexpr int B = 128;
constexpr int N = 20;
constexpr double MU0 = 4.0 * 3.141592653589793238462643383279502884 * 1e-7;
struct V { double x, y, z; };
__device__ V read(DeviceVectorField f, uint64_t i) {
    return {static_cast<double *>(f.x)[i], static_cast<double *>(f.y)[i], static_cast<double *>(f.z)[i]};
}
__device__ void write(DeviceVectorField f, uint64_t i, V v) {
    static_cast<double *>(f.x)[i]=v.x; static_cast<double *>(f.y)[i]=v.y; static_cast<double *>(f.z)[i]=v.z;
}
__device__ double dot(V a,V b) {return a.x*b.x+a.y*b.y+a.z*b.z;}
__device__ V sub(V a,V b) {return {a.x-b.x,a.y-b.y,a.z-b.z};}
__device__ V scale(V a,double b) {return {a.x*b,a.y*b,a.z*b};}
__device__ V tangent(V m,V a) {return sub(a,scale(m,dot(m,a)/dot(m,m)));}
__device__ bool finite(V v) {return isfinite(v.x)&&isfinite(v.y)&&isfinite(v.z);}
__device__ double length(V v) {return sqrt(dot(v,v));}
__device__ bool max_metric(int k) {return k>=6 && k<=8;}

__global__ void add_mtj_layer_energies_kernel(
    uint32_t layer_count,
    uint64_t stride,
    const double * __restrict__ e_ex,
    const double * __restrict__ e_ani,
    double * __restrict__ scalars)
{
    const uint32_t li = blockIdx.x * blockDim.x + threadIdx.x;
    if (li < layer_count) {
        scalars[static_cast<uint64_t>(li) * stride + 0] += e_ex[li];
        scalars[static_cast<uint64_t>(li) * stride + 3] += e_ani[li];
    }
}

__global__ void vector_op(DeviceMultilayerLayer l, uint32_t op) {
    const uint64_t i=uint64_t(blockIdx.x)*blockDim.x+threadIdx.x;
    if(i>=l.cell_count) return;
    if(op==1) {
        write(l.pre_step_m,i,read(l.m,i));
        write(l.k1,i,read(l.k3,i));
        write(l.k2,i,read(l.tmp,i));
    } else if(op==3) {
        write(l.m,i,read(l.pre_step_m,i));
    }

}

// Validate the raw retraction before any field operator sees it. Invalid
// active vectors match normalized_vec3(None), so the host can backtrack.
// Writes only the 2 trial status channels (0: changed, 1: invalid) so OP_TRIAL
// never zeroes or reduces the 18 unused evaluation metrics.
__global__ void trial_op(DeviceMultilayerLayer l, double lambda,
                         double *out, uint64_t blocks) {
    __shared__ double invalid[B], changed[B];
    const uint64_t i=uint64_t(blockIdx.x)*blockDim.x+threadIdx.x;
    double bad=0, diff=0;
    if(i<l.cell_count) {
        const V old=read(l.pre_step_m,i);
        V trial={0,0,0};
        if(!l.active_mask || l.active_mask[i]) {
            const V raw=sub(old,scale(read(l.k1,i),lambda));
            const double n2=dot(raw,raw);
            if(!finite(raw)||!isfinite(n2)||n2<=DBL_MIN) {
                bad=1;
                trial=old;
            } else trial=scale(raw,1.0/sqrt(n2));
        }
        write(l.m,i,trial);
        diff=(trial.x!=old.x||trial.y!=old.y||trial.z!=old.z)?1.0:0.0;
    }
    invalid[threadIdx.x]=bad;changed[threadIdx.x]=diff;__syncthreads();
    for(int stride=B/2;stride>0;stride/=2) {
        if(threadIdx.x<stride) {
            invalid[threadIdx.x]+=invalid[threadIdx.x+stride];
            changed[threadIdx.x]+=changed[threadIdx.x+stride];
        }
        __syncthreads();
    }
    if(threadIdx.x==0) {
        out[0*blocks+blockIdx.x]=changed[0];
        out[1*blocks+blockIdx.x]=invalid[0];
    }
}

__global__ void finish_trial(const double *in, double *out, uint64_t blocks) {
    __shared__ double shared[B];
    const int k=blockIdx.x;
    double v=0;
    for(uint64_t i=threadIdx.x;i<blocks;i+=B) v+=in[k*blocks+i];
    shared[threadIdx.x]=v;__syncthreads();
    for(int stride=B/2;stride>0;stride/=2) {
        if(threadIdx.x<stride) shared[threadIdx.x]+=shared[threadIdx.x+stride];
        __syncthreads();
    }
    if(threadIdx.x==0) out[k]=shared[0];
}

__global__ void metrics(DeviceMultilayerLayer l, double *out, uint64_t blocks,
                        bool exchange, bool demag, bool external, V hext, bool history) {
    __shared__ double shared[N][B];
    double v[N]={};
    const uint64_t i=uint64_t(blockIdx.x)*blockDim.x+threadIdx.x;
    if(i<l.cell_count) {
        const V m=read(l.m,i), h=read(l.tmp,i);
        const bool active=!l.active_mask || l.active_mask[i];
        const V g=active ? scale(tangent(m,h),-1.0) : V{0,0,0};
        write(l.k3,i,g);
        if(!finite(m)||!finite(h)||!finite(g) ||
           (active ? fabs(dot(m,m)-1.0)>1e-10 : dot(m,m)!=0)) v[19]=1;
        if(active) {
            const double vol=l.native_grid.dx*l.native_grid.dy*l.native_grid.dz;
            const double ms_i=l.ms_field ? l.ms_field[i] : l.material.saturation_magnetisation;
            const double w=MU0*ms_i*vol;
            // Exchange energy uses the same masked open or periodic
            // stencil as the field through its quadratic energy identity.
            if(exchange) v[0]=-0.5*w*dot(m,read(l.h_ex,i));
            if(demag) v[1]=-0.5*w*dot(m,read(l.h_demag,i));
            if(external) v[2]=-w*dot(m,hext);
            if(l.has_uniaxial_anisotropy) {
                const double ku1_i=l.ku1_field ? l.ku1_field[i] : l.Ku1;
                const double ku2_i=l.ku2_field ? l.ku2_field[i] : l.Ku2;
                const V u_i=l.anisotropy_axis_x
                    ? V{l.anisotropy_axis_x[i],l.anisotropy_axis_y[i],l.anisotropy_axis_z[i]}
                    : V{l.anisU[0],l.anisU[1],l.anisU[2]};
                const double a=m.x*u_i.x+m.y*u_i.y+m.z*u_i.z;
                v[3]=-vol*(ku1_i*a*a+ku2_i*a*a*a*a);
            }
            if(l.has_cubic_anisotropy) {
                const V a={l.cubic_axis1[0],l.cubic_axis1[1],l.cubic_axis1[2]};
                const V b={l.cubic_axis2[0],l.cubic_axis2[1],l.cubic_axis2[2]};
                const V c={a.y*b.z-a.z*b.y,a.z*b.x-a.x*b.z,a.x*b.y-a.y*b.x};
                double p=dot(m,a), q=dot(m,b), r=dot(m,c);p*=p;q*=q;r*=r;
                double sigma=p*q+q*r+p*r;
                v[3]+=vol*(l.Kc1*sigma+l.Kc2*p*q*r+l.Kc3*sigma*sigma);
            }
            // Each DMI functional is quadratic in m; Euler's homogeneous
            // identity gives E=-1/2 mu0 Ms V m.H, including the boundary
            // correction in the canonical variational field. The rotated
            // field is read only for the layer that actually owns its term.
            v[4]=-0.5*w*dot(m,read(l.h_dmi,i));
            if(l.has_rotated_interfacial_dmi) v[5]=-0.5*w*dot(m,read(l.h_rotated_dmi,i));
            v[4]+=v[5];
            const V cross={m.y*h.z-m.z*h.y,m.z*h.x-m.x*h.z,m.x*h.y-m.y*h.x};
            v[6]=length(cross); v[7]=length(h);
            if(demag) v[8]=length(read(l.h_demag,i));
            v[9]=m.x;v[10]=m.y;v[11]=m.z;v[12]=1;
            v[13]=w*dot(g,g);
            if(history) {
            const V old=read(l.pre_step_m,i), oldg=read(l.k1,i);
            const V chord=sub(m,old);
            v[14]=-w*dot(read(l.k2,i),chord);
            const V s=tangent(m,chord), y=sub(g,tangent(m,oldg));
            v[15]=w*dot(s,s);v[16]=w*dot(s,y);v[17]=w*dot(y,y);
            v[18]=(m.x!=old.x||m.y!=old.y||m.z!=old.z) ? 1.0:0.0;
            }
        }
    }
    for(int k=0;k<N;k++) shared[k][threadIdx.x]=v[k];
    __syncthreads();
    for(int stride=B/2;stride>0;stride/=2) {
        if(threadIdx.x<stride) for(int k=0;k<N;k++)
            shared[k][threadIdx.x]=max_metric(k)
                ? fmax(shared[k][threadIdx.x],shared[k][threadIdx.x+stride])
                : shared[k][threadIdx.x]+shared[k][threadIdx.x+stride];
        __syncthreads();
    }
    if(threadIdx.x==0) for(int k=0;k<N;k++) out[k*blocks+blockIdx.x]=shared[k][0];
}
__global__ void finish(const double *in, double *out, uint64_t blocks) {
    __shared__ double shared[B];
    int k=blockIdx.x;double v=0;
    for(uint64_t i=threadIdx.x;i<blocks;i+=B)
        v=max_metric(k)?fmax(v,in[k*blocks+i]):v+in[k*blocks+i];
    shared[threadIdx.x]=v;__syncthreads();
    for(int stride=B/2;stride>0;stride/=2) {
        if(threadIdx.x<stride) shared[threadIdx.x]=max_metric(k)
            ?fmax(shared[threadIdx.x],shared[threadIdx.x+stride])
            :shared[threadIdx.x]+shared[threadIdx.x+stride];
        __syncthreads();
    }
    if(threadIdx.x==0) out[k]=shared[0];
}
}

bool context_multilayer_bb(Context &ctx, uint32_t op, double lambda,
                           double *out, uint64_t count) {
    if(op>3 || ((op==0||op==2) && (!out||count!=ctx.multilayer_layers.size()*N))) {
        ctx.last_error="resident BB scalar count/operation mismatch";return false;
    }
    const cudaStream_t stream=context_compute_stream(ctx);
    if(op!=0) {
        if(op==1 && !ctx.multilayer_bb_evaluation_valid) {
            ctx.last_error="resident BB capture requires a fresh evaluated state";return false;
        }
        if(op==2 && (!std::isfinite(lambda) || lambda<=0.0)) {
            ctx.last_error="resident BB trial requires a positive finite step";return false;
        }
        if(op!=1 && !ctx.multilayer_bb_history_valid) {
            ctx.last_error="resident BB has no accepted state";return false;
        }
        if(op==2) {
            ctx.multilayer_bb_evaluation_valid=false;
            context_invalidate_observables(ctx);
            constexpr uint64_t trial_channels = 2;
            const uint64_t layer_count = ctx.multilayer_layers.size();
            const uint64_t trial_scalar_count = layer_count * trial_channels;
            uint64_t layer=0;
            for(auto &l:ctx.multilayer_layers) {
                const uint64_t blocks=(l.cell_count+B-1)/B;
                trial_op<<<unsigned(blocks),B,0,stream>>>(l,lambda,ctx.multilayer_bb_partials,blocks);
                finish_trial<<<static_cast<unsigned>(trial_channels),B,0,stream>>>(
                    ctx.multilayer_bb_partials,
                    ctx.multilayer_bb_scalars+layer*trial_channels,
                    blocks);
                layer++;
            }
            double *host_stage = ctx.multilayer_bb_host_pinned;
            const size_t trial_bytes = trial_scalar_count * sizeof(double);
            auto err=cudaGetLastError();
            if(err==cudaSuccess) {
                err=fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx,
                    host_stage ? host_stage : out,
                    ctx.multilayer_bb_scalars,
                    trial_bytes,
                    cudaMemcpyDeviceToHost,
                    stream);
            }
            if(err==cudaSuccess) err=cudaStreamSynchronize(stream);
            if(err!=cudaSuccess) {set_cuda_error(ctx,"resident BB trial validity reduction",err);return false;}
            if(host_stage) {
                std::fill(out, out + count, 0.0);
                for(uint64_t li=0; li<layer_count; ++li) {
                    out[li*N + 18] = host_stage[li*trial_channels + 0];
                    out[li*N + 19] = host_stage[li*trial_channels + 1];
                }
            } else {
                // Reverse scatter in-place so earlier slots aren't overwritten before read.
                for(uint64_t li=layer_count; li-- > 0;) {
                    const double changed_val = out[li*trial_channels + 0];
                    const double invalid_val = out[li*trial_channels + 1];
                    out[li*N + 18] = changed_val;
                    out[li*N + 19] = invalid_val;
                }
                for(uint64_t li=0; li<layer_count; ++li) {
                    std::fill(out + li*N, out + li*N + 18, 0.0);
                }
            }
            fullmag_fdm_record_control_scalar_d2h(ctx,trial_bytes);
            fullmag_fdm_record_control_scalar_host_sync(ctx);
            return true;
        }
        for(auto &l:ctx.multilayer_layers)
            vector_op<<<unsigned((l.cell_count+B-1)/B),B,0,stream>>>(l,op);
        if (ctx.elasto_ws != nullptr) {
            if (op == 1) {
                if (!elastodynamics::elasto_snapshot_state_to_pre_step(ctx, stream)) return false;
            } else if (op == 3) {
                if (!elastodynamics::elasto_restore_state_from_pre_step(ctx, stream)) return false;
            }
        }
        const auto err=cudaGetLastError();
        if(err!=cudaSuccess) {set_cuda_error(ctx,"resident BB vector operation",err);return false;}
        if(op==1) ctx.multilayer_bb_history_valid=true;
        else {
            ctx.multilayer_bb_evaluation_valid=false;
            context_invalidate_observables(ctx);
        }
        return true;
    }
    ctx.multilayer_bb_evaluation_valid=false;
    uint64_t maxblocks=0;
    for(auto &l:ctx.multilayer_layers) maxblocks=std::max(maxblocks,(l.cell_count+B-1)/B);
    const bool setup_extension = !ctx.multilayer_bb_partials || !ctx.multilayer_bb_scalars;
    if (setup_extension && ctx.gpu_workspace_observed_step_count == 0) {
        ctx.gpu_workspace_setup_complete = false;
    }
    if(!ctx.multilayer_bb_partials) {
        auto err=context_gpu_workspace_cuda_malloc(ctx,&ctx.multilayer_bb_partials,maxblocks*N*sizeof(double));
        if(err!=cudaSuccess) {set_cuda_error(ctx,"allocate resident BB partials",err);return false;}
        ctx.multilayer_bb_partial_capacity=maxblocks;
    }
    if(!ctx.multilayer_bb_scalars) {
        auto err=context_gpu_workspace_cuda_malloc(ctx,&ctx.multilayer_bb_scalars,count*sizeof(double));
        if(err!=cudaSuccess) {set_cuda_error(ctx,"allocate resident BB scalars",err);return false;}
    }
    if(!ctx.multilayer_bb_host_pinned || ctx.multilayer_bb_host_pinned_capacity < count) {
        if(ctx.multilayer_bb_host_pinned) {
            cudaFreeHost(ctx.multilayer_bb_host_pinned);
            ctx.multilayer_bb_host_pinned = nullptr;
            ctx.multilayer_bb_host_pinned_capacity = 0;
        }
        const cudaError_t host_err = cudaHostAlloc(
            reinterpret_cast<void **>(&ctx.multilayer_bb_host_pinned),
            count * sizeof(double),
            cudaHostAllocPortable);
        if (host_err == cudaSuccess) {
            ctx.multilayer_bb_host_pinned_capacity = count;
        } else {
            ctx.multilayer_bb_host_pinned = nullptr;
            ctx.multilayer_bb_host_pinned_capacity = 0;
            (void)cudaGetLastError();
        }
    }
    if(setup_extension) context_mark_gpu_workspace_setup_complete(ctx);
    if(maxblocks>ctx.multilayer_bb_partial_capacity) {ctx.last_error="resident BB workspace shape changed";return false;}
    uint64_t layer=0;
    for(auto &l:ctx.multilayer_layers) {
        const uint64_t blocks=(l.cell_count+B-1)/B;
        metrics<<<unsigned(blocks),B,0,stream>>>(l,ctx.multilayer_bb_partials,blocks,
            ctx.enable_exchange,ctx.enable_demag,ctx.has_external_field,
            {ctx.external_field[0],ctx.external_field[1],ctx.external_field[2]},ctx.multilayer_bb_history_valid);
        finish<<<N,B,0,stream>>>(ctx.multilayer_bb_partials,ctx.multilayer_bb_scalars+layer*N,blocks);
        layer++;
    }
    if (ctx.has_multilayer_mtj) {
        if (!launch_multilayer_mtj_energy_fp64(ctx)) {
            return false;
        }
        const uint64_t layer_count = ctx.multilayer_layers.size();
        const unsigned add_blocks = static_cast<unsigned>((layer_count + B - 1) / B);
        add_mtj_layer_energies_kernel<<<add_blocks, B, 0, stream>>>(
            static_cast<uint32_t>(layer_count),
            static_cast<uint64_t>(N),
            ctx.mtj_layer_e_ex,
            ctx.mtj_layer_e_ani,
            ctx.multilayer_bb_scalars);
    }
    auto err=cudaGetLastError();
    double *eval_dst = ctx.multilayer_bb_host_pinned ? ctx.multilayer_bb_host_pinned : out;
    if(err==cudaSuccess) err=fullmag_fdm_receipt_cuda_memcpy_async(ctx,eval_dst,ctx.multilayer_bb_scalars,count*sizeof(double),cudaMemcpyDeviceToHost,stream);
    if(err==cudaSuccess) err=cudaStreamSynchronize(stream);
    if(err!=cudaSuccess) {set_cuda_error(ctx,"resident BB scalar reduction",err);return false;}
    if(ctx.multilayer_bb_host_pinned) {
        std::copy(ctx.multilayer_bb_host_pinned, ctx.multilayer_bb_host_pinned + count, out);
    }
    fullmag_fdm_record_control_scalar_d2h(ctx,count*sizeof(double));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    ctx.multilayer_bb_evaluation_valid=true;
    return true;
}

namespace {

constexpr int MEL_ENERGY = 15;
constexpr int SCALAR_CHANNELS = MEL_ENERGY + 1;
constexpr uint64_t SCALAR_MAX_BLOCKS = 1024;

__device__ __forceinline__ bool scalar_channel_is_max(int k) {
    return k >= 11 && k <= 14;
}

template <typename Scalar>
__device__ __forceinline__ V read_vec_f64(DeviceVectorField f, uint64_t i) {
    return {
        static_cast<double>(static_cast<const Scalar *>(f.x)[i]),
        static_cast<double>(static_cast<const Scalar *>(f.y)[i]),
        static_cast<double>(static_cast<const Scalar *>(f.z)[i]),
    };
}

__device__ __forceinline__ V cross_vec(V a, V b) {
    return {
        a.y * b.z - a.z * b.y,
        a.z * b.x - a.x * b.z,
        a.x * b.y - a.y * b.x,
    };
}

__device__ __forceinline__ V add_vec(V a, V b) {
    return {a.x + b.x, a.y + b.y, a.z + b.z};
}

inline void normalize_axis_host(const double in[3], double out[3]) {
    const double norm = std::sqrt(in[0] * in[0] + in[1] * in[1] + in[2] * in[2]);
    if (norm > 1e-30) {
        const double inv = 1.0 / norm;
        out[0] = in[0] * inv;
        out[1] = in[1] * inv;
        out[2] = in[2] * inv;
    } else {
        out[0] = 0.0;
        out[1] = 0.0;
        out[2] = 0.0;
    }
}

template <typename Scalar>
__global__ void multilayer_layer_scalars_kernel(
    DeviceMultilayerLayer l,
    double * __restrict__ out,
    uint64_t blocks,
    int enable_exchange,
    int enable_demag,
    int has_external_field,
    V hext,
    int has_conventional_dmi,
    int disable_precession,
    V u_unit,
    V c1_unit,
    V c2_unit,
    V c3_unit)
{
    __shared__ double shared[SCALAR_CHANNELS][B];
    double v[SCALAR_CHANNELS] = {};

    const double vol = l.native_grid.dx * l.native_grid.dy * l.native_grid.dz;
    const double ms_scalar = l.material.saturation_magnetisation;
    const double alpha_scalar = l.material.damping;
    const double gamma = l.material.gyromagnetic_ratio;
    const double precession_scale = disable_precession ? 0.0 : 1.0;

    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;
    for (uint64_t i = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         i < l.cell_count;
         i += stride) {
        if (l.active_mask && l.active_mask[i] == 0) {
            continue;
        }
        const double ms_i =
            (sizeof(Scalar) == sizeof(double) && l.ms_field != nullptr)
                ? l.ms_field[i]
                : ms_scalar;
        const double w = MU0 * ms_i * vol;
        const double alpha_i =
            (sizeof(Scalar) == sizeof(double) && l.alpha_field != nullptr)
                ? l.alpha_field[i]
                : alpha_scalar;
        const double gamma_bar_i = gamma / (1.0 + alpha_i * alpha_i);
        const V m = read_vec_f64<Scalar>(l.m, i);
        const V h_eff = read_vec_f64<Scalar>(l.tmp, i);
        if (l.prescribed_mel.coefficients) {
            v[MEL_ENERGY] += vol * prescribed_mel_density(l.prescribed_mel, i, m.x, m.y, m.z);
        }

        if (enable_exchange) {
            v[0] += -0.5 * w * dot(m, read_vec_f64<Scalar>(l.h_ex, i));
        }
        if (enable_demag) {
            const V h_d = read_vec_f64<Scalar>(l.h_demag, i);
            v[1] += -0.5 * w * dot(m, h_d);
            v[14] = fmax(v[14], length(h_d));
        }
        if (has_external_field) {
            v[2] += -w * dot(m, hext);
        }
        if (l.has_uniaxial_anisotropy) {
            const double ku1_i =
                (sizeof(Scalar) == sizeof(double) && l.ku1_field != nullptr)
                    ? l.ku1_field[i]
                    : l.Ku1;
            const double ku2_i =
                (sizeof(Scalar) == sizeof(double) && l.ku2_field != nullptr)
                    ? l.ku2_field[i]
                    : l.Ku2;
            const V u_i =
                (sizeof(Scalar) == sizeof(double) && l.anisotropy_axis_x != nullptr)
                    ? V{l.anisotropy_axis_x[i], l.anisotropy_axis_y[i], l.anisotropy_axis_z[i]}
                    : u_unit;
            const double a = dot(m, u_i);
            const double a2 = a * a;
            v[3] += -vol * (ku1_i * a2 + ku2_i * a2 * a2);
        }
        if (l.has_cubic_anisotropy) {
            double p = dot(m, c1_unit);
            double q = dot(m, c2_unit);
            double r = dot(m, c3_unit);
            p *= p;
            q *= q;
            r *= r;
            const double sigma = p * q + q * r + p * r;
            v[3] += vol * (l.Kc1 * sigma + l.Kc2 * p * q * r + l.Kc3 * sigma * sigma);
        }
        if (has_conventional_dmi) {
            v[4] += -0.5 * w * dot(m, read_vec_f64<Scalar>(l.h_dmi, i));
        }
        if (l.has_rotated_interfacial_dmi && l.h_rotated_dmi.x != nullptr) {
            v[5] += -0.5 * w * dot(m, read_vec_f64<Scalar>(l.h_rotated_dmi, i));
        }

        const bool weight_by_ms =
            (sizeof(Scalar) == sizeof(double) && l.ms_field != nullptr);
        const double m_cell_w = weight_by_ms ? (vol * ms_i) : 1.0;
        v[6] += m_cell_w * m.x;
        v[7] += m_cell_w * m.y;
        v[8] += m_cell_w * m.z;
        v[9] += vol * ms_i;
        v[10] += 1.0;

        const V cross_mh = cross_vec(m, h_eff);
        const V m_x_cross = cross_vec(m, cross_mh);
        const V rhs = scale(
            add_vec(scale(cross_mh, precession_scale), scale(m_x_cross, alpha_i)),
            -gamma_bar_i);
        v[11] = fmax(v[11], length(cross_mh));
        v[12] = fmax(v[12], length(rhs));
        v[13] = fmax(v[13], length(h_eff));
    }

    for (int k = 0; k < SCALAR_CHANNELS; ++k) {
        shared[k][threadIdx.x] = v[k];
    }
    __syncthreads();
    for (int s = B / 2; s > 0; s >>= 1) {
        if (threadIdx.x < s) {
            for (int k = 0; k < SCALAR_CHANNELS; ++k) {
                shared[k][threadIdx.x] = scalar_channel_is_max(k)
                    ? fmax(shared[k][threadIdx.x], shared[k][threadIdx.x + s])
                    : (shared[k][threadIdx.x] + shared[k][threadIdx.x + s]);
            }
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        for (int k = 0; k < SCALAR_CHANNELS; ++k) {
            out[k * blocks + blockIdx.x] = shared[k][0];
        }
    }
}

__device__ __forceinline__ uint64_t region_pbc_neighbor(
    int coord, int dim, uint64_t stride, uint64_t idx, int delta, int periodic)
{
    int nc = coord + delta;
    if (periodic && dim > 1) {
        if (nc < 0) nc = dim - 1;
        if (nc >= dim) nc = 0;
        return static_cast<uint64_t>(
            static_cast<int64_t>(idx) + static_cast<int64_t>(nc - coord) * static_cast<int64_t>(stride));
    }
    if (nc < 0 || nc >= dim) return idx;
    return static_cast<uint64_t>(
        static_cast<int64_t>(idx) + static_cast<int64_t>(delta) * static_cast<int64_t>(stride));
}

template <typename Scalar>
__global__ void single_grid_region_scalars_kernel(
    DeviceVectorField m_field,
    DeviceVectorField h_ex_field,
    DeviceVectorField h_demag_field,
    DeviceVectorField h_eff_field,
    DeviceVectorField h_rot_dmi_field,
    DeviceVectorField h_oe_field,
    const uint8_t * __restrict__ active_mask,
    const uint8_t * __restrict__ frozen_mask,
    const uint32_t * __restrict__ region_mask,
    const double * __restrict__ volume_fraction,
    const double * __restrict__ ms_field,
    const double * __restrict__ alpha_field,
    const double * __restrict__ ku1_field,
    const double * __restrict__ ku2_field,
    const double * __restrict__ anis_ux,
    const double * __restrict__ anis_uy,
    const double * __restrict__ anis_uz,
    const double * __restrict__ kc1_field,
    const double * __restrict__ kc2_field,
    const double * __restrict__ kc3_field,
    uint32_t target_region,
    uint64_t n,
    int nx,
    int ny,
    int nz,
    int periodic_x,
    int periodic_y,
    int periodic_z,
    double cell_volume,
    double inv_2dx,
    double inv_2dy,
    double inv_2dz,
    double Ms,
    double alpha,
    double gamma,
    int disable_precession,
    int enable_exchange,
    int enable_demag,
    int has_external_field,
    V hext,
    int has_oe_profile,
    double oe_scale,
    int has_vf,
    int has_uniaxial_anisotropy,
    double Ku1,
    double Ku2,
    V u_unit,
    int has_cubic_anisotropy,
    double Kc1,
    double Kc2,
    double Kc3,
    V c1_unit,
    V c2_unit,
    V c3_unit,
    int has_interfacial_dmi,
    double D_interfacial,
    CurvilinearDmiDeviceParams curvilinear_dmi,
    int has_rotated_interfacial_dmi,
    int has_bulk_dmi,
    double D_bulk,
    double * __restrict__ out,
    uint64_t blocks)
{
    __shared__ double shared[SCALAR_CHANNELS][B];
    double v[SCALAR_CHANNELS] = {};

    const double precession_scale = disable_precession ? 0.0 : 1.0;
    const uint64_t plane = static_cast<uint64_t>(nx) * static_cast<uint64_t>(ny);
    const uint64_t stride = static_cast<uint64_t>(gridDim.x) * blockDim.x;
    for (uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
         idx < n;
         idx += stride) {
        if ((active_mask && active_mask[idx] == 0) ||
            region_mask[idx] != target_region) {
            continue;
        }
        const double phi_i = (has_vf && volume_fraction != nullptr) ? volume_fraction[idx] : 1.0;
        const double vol_i = cell_volume * phi_i;
        const double ms_i = ms_field != nullptr ? ms_field[idx] : Ms;
        const double w = MU0 * ms_i * vol_i;
        const V m = read_vec_f64<Scalar>(m_field, idx);
        const V h_eff = read_vec_f64<Scalar>(h_eff_field, idx);

        if (enable_exchange) {
            v[0] += -0.5 * w * dot(m, read_vec_f64<Scalar>(h_ex_field, idx));
        }
        if (enable_demag) {
            const V h_d = read_vec_f64<Scalar>(h_demag_field, idx);
            v[1] += -0.5 * w * dot(m, h_d);
            v[14] = fmax(v[14], length(h_d));
        }
        if (has_external_field || has_oe_profile) {
            V h_ext_i = has_external_field ? hext : V{0.0, 0.0, 0.0};
            if (has_oe_profile && h_oe_field.x != nullptr) {
                const V h_oe = read_vec_f64<Scalar>(h_oe_field, idx);
                h_ext_i.x += oe_scale * h_oe.x;
                h_ext_i.y += oe_scale * h_oe.y;
                h_ext_i.z += oe_scale * h_oe.z;
            }
            v[2] += -w * dot(m, h_ext_i);
        }
        if (has_uniaxial_anisotropy) {
            const double ku1_i = ku1_field != nullptr ? ku1_field[idx] : Ku1;
            const double ku2_i = ku2_field != nullptr ? ku2_field[idx] : Ku2;
            const V u_i = anis_ux != nullptr
                ? V{anis_ux[idx], anis_uy[idx], anis_uz[idx]}
                : u_unit;
            const double a = dot(m, u_i);
            const double a2 = a * a;
            v[3] += -vol_i * (ku1_i * a2 + ku2_i * a2 * a2);
        }
        if (has_cubic_anisotropy) {
            const double kc1_i = kc1_field != nullptr ? kc1_field[idx] : Kc1;
            const double kc2_i = kc2_field != nullptr ? kc2_field[idx] : Kc2;
            const double kc3_i = kc3_field != nullptr ? kc3_field[idx] : Kc3;
            double p = dot(m, c1_unit);
            double q = dot(m, c2_unit);
            double r = dot(m, c3_unit);
            p *= p;
            q *= q;
            r *= r;
            const double sigma = p * q + q * r + p * r;
            v[3] += vol_i * (kc1_i * sigma + kc2_i * p * q * r + kc3_i * sigma * sigma);
        }
        if (has_interfacial_dmi || has_bulk_dmi) {
            const int iz = static_cast<int>(idx / plane);
            const uint64_t rem = idx - static_cast<uint64_t>(iz) * plane;
            const int iy = static_cast<int>(rem / static_cast<uint64_t>(nx));
            const int ix = static_cast<int>(rem - static_cast<uint64_t>(iy) * static_cast<uint64_t>(nx));

            uint64_t xm = region_pbc_neighbor(ix, nx, 1, idx, -1, periodic_x);
            uint64_t xp = region_pbc_neighbor(ix, nx, 1, idx, 1, periodic_x);
            uint64_t ym = region_pbc_neighbor(iy, ny, static_cast<uint64_t>(nx), idx, -1, periodic_y);
            uint64_t yp = region_pbc_neighbor(iy, ny, static_cast<uint64_t>(nx), idx, 1, periodic_y);
            uint64_t zm = region_pbc_neighbor(iz, nz, plane, idx, -1, periodic_z);
            uint64_t zp = region_pbc_neighbor(iz, nz, plane, idx, 1, periodic_z);

            if ((active_mask && active_mask[xm] == 0) || region_mask[xm] != target_region) xm = idx;
            if ((active_mask && active_mask[xp] == 0) || region_mask[xp] != target_region) xp = idx;
            if ((active_mask && active_mask[ym] == 0) || region_mask[ym] != target_region) ym = idx;
            if ((active_mask && active_mask[yp] == 0) || region_mask[yp] != target_region) yp = idx;
            if ((active_mask && active_mask[zm] == 0) || region_mask[zm] != target_region) zm = idx;
            if ((active_mask && active_mask[zp] == 0) || region_mask[zp] != target_region) zp = idx;

            const V mxm = read_vec_f64<Scalar>(m_field, xm);
            const V mxp = read_vec_f64<Scalar>(m_field, xp);
            const V mym = read_vec_f64<Scalar>(m_field, ym);
            const V myp = read_vec_f64<Scalar>(m_field, yp);

            if (has_interfacial_dmi) {
                if (sizeof(Scalar) == sizeof(double) && curvilinear_dmi.enabled) {
                    double rx = 0.0, ry = 0.0, rz = 0.0, phi_c = 1.0;
                    bond_moriya_dmi_residual_fp64(
                        curvilinear_dmi,
                        idx,
                        static_cast<uint32_t>(ix),
                        static_cast<uint32_t>(iy),
                        static_cast<uint32_t>(iz),
                        static_cast<uint32_t>(nx),
                        static_cast<uint32_t>(ny),
                        static_cast<uint32_t>(nz),
                        periodic_x, periodic_y, periodic_z,
                        2.0 * inv_2dx, 2.0 * inv_2dy, 2.0 * inv_2dz,
                        static_cast<const Scalar *>(m_field.x),
                        static_cast<const Scalar *>(m_field.y),
                        static_cast<const Scalar *>(m_field.z),
                        active_mask, active_mask != nullptr ? 1 : 0,
                        region_mask, target_region,
                        rx, ry, rz, phi_c);
                    v[4] += cell_volume * 0.5 * (m.x * rx + m.y * ry + m.z * rz);
                } else {
                    const double dmx_dx = (mxp.x - mxm.x) * inv_2dx;
                    const double dmy_dy = (myp.y - mym.y) * inv_2dy;
                    const double dmz_dx = (mxp.z - mxm.z) * inv_2dx;
                    const double dmz_dy = (myp.z - mym.z) * inv_2dy;
                    v[4] += vol_i * D_interfacial *
                        (m.z * (dmx_dx + dmy_dy) - m.x * dmz_dx - m.y * dmz_dy);
                }
            }
            if (has_bulk_dmi) {
                const V mzm = read_vec_f64<Scalar>(m_field, zm);
                const V mzp = read_vec_f64<Scalar>(m_field, zp);
                const double dmz_dy = (myp.z - mym.z) * inv_2dy;
                const double dmy_dz = (mzp.y - mzm.y) * inv_2dz;
                const double dmx_dz = (mzp.x - mzm.x) * inv_2dz;
                const double dmz_dx = (mxp.z - mxm.z) * inv_2dx;
                const double dmy_dx = (mxp.y - mxm.y) * inv_2dx;
                const double dmx_dy = (myp.x - mym.x) * inv_2dy;
                const double curl_x = dmz_dy - dmy_dz;
                const double curl_y = dmx_dz - dmz_dx;
                const double curl_z = dmy_dx - dmx_dy;
                v[4] += vol_i * D_bulk * (m.x * curl_x + m.y * curl_y + m.z * curl_z);
            }
        }
        if (has_rotated_interfacial_dmi && h_rot_dmi_field.x != nullptr) {
            v[5] += -0.5 * w * dot(m, read_vec_f64<Scalar>(h_rot_dmi_field, idx));
        }

        const bool weight_by_ms =
            (sizeof(Scalar) == sizeof(double) && ms_field != nullptr);
        const double m_cell_w = weight_by_ms ? (vol_i * ms_i) : 1.0;
        v[6] += m_cell_w * m.x;
        v[7] += m_cell_w * m.y;
        v[8] += m_cell_w * m.z;
        v[9] += vol_i * ms_i;
        v[10] += 1.0;

        const bool is_frozen = (frozen_mask != nullptr && frozen_mask[idx] != 0);
        if (!is_frozen) {
            const double alpha_i = alpha_field != nullptr ? alpha_field[idx] : alpha;
            const double gamma_bar_i = gamma / (1.0 + alpha_i * alpha_i);
            const V cross_mh = cross_vec(m, h_eff);
            const V m_x_cross = cross_vec(m, cross_mh);
            const V rhs = scale(
                add_vec(scale(cross_mh, precession_scale), scale(m_x_cross, alpha_i)),
                -gamma_bar_i);
            v[11] = fmax(v[11], length(cross_mh));
            v[12] = fmax(v[12], length(rhs));
        }
        v[13] = fmax(v[13], length(h_eff));
    }

    for (int k = 0; k < SCALAR_CHANNELS; ++k) {
        shared[k][threadIdx.x] = v[k];
    }
    __syncthreads();
    for (int s = B / 2; s > 0; s >>= 1) {
        if (threadIdx.x < s) {
            for (int k = 0; k < SCALAR_CHANNELS; ++k) {
                shared[k][threadIdx.x] = scalar_channel_is_max(k)
                    ? fmax(shared[k][threadIdx.x], shared[k][threadIdx.x + s])
                    : (shared[k][threadIdx.x] + shared[k][threadIdx.x + s]);
            }
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        for (int k = 0; k < SCALAR_CHANNELS; ++k) {
            out[k * blocks + blockIdx.x] = shared[k][0];
        }
    }
}

__global__ void finish_multilayer_scalars(
    const double * __restrict__ in,
    double * __restrict__ out,
    uint64_t blocks)
{
    __shared__ double shared[B];
    const int k = blockIdx.x;
    const bool is_max = scalar_channel_is_max(k);
    double v = 0.0;
    for (uint64_t i = threadIdx.x; i < blocks; i += B) {
        const double val = in[k * blocks + i];
        v = is_max ? fmax(v, val) : (v + val);
    }
    shared[threadIdx.x] = v;
    __syncthreads();
    for (int s = B / 2; s > 0; s >>= 1) {
        if (threadIdx.x < s) {
            shared[threadIdx.x] = is_max
                ? fmax(shared[threadIdx.x], shared[threadIdx.x + s])
                : (shared[threadIdx.x] + shared[threadIdx.x + s]);
        }
        __syncthreads();
    }
    if (threadIdx.x == 0) {
        out[k] = shared[0];
    }
}

bool ensure_multilayer_scalar_buffers(
    Context &ctx,
    uint64_t max_blocks,
    uint64_t layer_count)
{
    const uint64_t required_blocks = std::max<uint64_t>(1, max_blocks);
    const uint64_t required_layers = std::max<uint64_t>(1, layer_count);
    const bool needs_partials =
        !ctx.multilayer_scalar_partials ||
        ctx.multilayer_scalar_partial_capacity < required_blocks;
    const bool needs_results =
        !ctx.multilayer_scalar_results ||
        ctx.multilayer_scalar_layer_capacity < required_layers;
    if (!needs_partials && !needs_results) {
        return true;
    }
    if (ctx.gpu_workspace_step_active || ctx.gpu_workspace_observed_step_count > 0) {
        ctx.last_error =
            "multilayer scalar reduction workspace must be preallocated during backend setup";
        return false;
    }
    const bool setup_extension =
        ctx.gpu_workspace_setup_complete &&
        !ctx.gpu_workspace_step_active &&
        ctx.gpu_workspace_observed_step_count == 0;

    if (needs_partials) {
        if (ctx.multilayer_scalar_partials) {
            context_gpu_workspace_cuda_free(ctx, ctx.multilayer_scalar_partials);
            ctx.multilayer_scalar_partials = nullptr;
            ctx.multilayer_scalar_partial_capacity = 0;
        }
        const size_t bytes =
            static_cast<size_t>(required_blocks) * SCALAR_CHANNELS * sizeof(double);
        const cudaError_t err =
            context_gpu_workspace_cuda_malloc(ctx, &ctx.multilayer_scalar_partials, bytes);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "allocate multilayer scalar reduction partials", err);
            return false;
        }
        ctx.multilayer_scalar_partial_capacity = required_blocks;
    }

    if (needs_results) {
        if (ctx.multilayer_scalar_results) {
            context_gpu_workspace_cuda_free(ctx, ctx.multilayer_scalar_results);
            ctx.multilayer_scalar_results = nullptr;
        }
        if (ctx.multilayer_scalar_host_pinned) {
            cudaFreeHost(ctx.multilayer_scalar_host_pinned);
            ctx.multilayer_scalar_host_pinned = nullptr;
        }
        ctx.multilayer_scalar_layer_capacity = 0;

        const size_t bytes =
            static_cast<size_t>(required_layers) * SCALAR_CHANNELS * sizeof(double);
        const cudaError_t err =
            context_gpu_workspace_cuda_malloc(ctx, &ctx.multilayer_scalar_results, bytes);
        if (err != cudaSuccess) {
            set_cuda_error(ctx, "allocate multilayer scalar reduction results", err);
            return false;
        }
        const cudaError_t host_err = cudaHostAlloc(
            reinterpret_cast<void **>(&ctx.multilayer_scalar_host_pinned),
            bytes,
            cudaHostAllocPortable);
        if (host_err != cudaSuccess) {
            ctx.multilayer_scalar_host_pinned = nullptr;
            (void)cudaGetLastError();
        }
        ctx.multilayer_scalar_layer_capacity = required_layers;
    }

    if (setup_extension) {
        context_mark_gpu_workspace_setup_complete(ctx);
    }
    return true;
}

} // namespace

bool context_prepare_multilayer_scalar_workspace(
    Context &ctx,
    uint32_t layer_count)
{
    if (layer_count == 0) {
        return true;
    }
    uint64_t max_blocks = 1;
    if (ctx.has_multilayer_plan_v2) {
        for (const auto &l : ctx.multilayer_layers) {
            const uint64_t blocks = std::min<uint64_t>(
                SCALAR_MAX_BLOCKS,
                std::max<uint64_t>(1, (l.cell_count + B - 1) / B));
            max_blocks = std::max(max_blocks, blocks);
        }
    } else {
        max_blocks = std::min<uint64_t>(
            SCALAR_MAX_BLOCKS,
            std::max<uint64_t>(1, (ctx.cell_count + B - 1) / B));
    }
    return ensure_multilayer_scalar_buffers(ctx, max_blocks, layer_count);
}

bool context_snapshot_multilayer_scalars_v1(
    Context &ctx,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t layer_count,
    double *out_e_mel)
{
    if (out_layers == nullptr || layer_count == 0) {
        ctx.last_error = "multilayer scalar snapshot requires a non-empty output buffer";
        return false;
    }
    if (ctx.has_multilayer_plan_v2) {
        if (layer_count != ctx.multilayer_layers.size()) {
            ctx.last_error = "multilayer scalar snapshot layer_count mismatch";
            return false;
        }
    } else if (!ctx.has_region_mask || ctx.region_mask == nullptr) {
        ctx.last_error =
            "multilayer scalar snapshot on single-grid handles requires a region mask";
        return false;
    }

    uint64_t max_blocks = 1;
    if (ctx.has_multilayer_plan_v2) {
        for (const auto &l : ctx.multilayer_layers) {
            const uint64_t blocks = std::min<uint64_t>(
                SCALAR_MAX_BLOCKS,
                std::max<uint64_t>(1, (l.cell_count + B - 1) / B));
            max_blocks = std::max(max_blocks, blocks);
        }
    } else {
        max_blocks = std::min<uint64_t>(
            SCALAR_MAX_BLOCKS,
            std::max<uint64_t>(1, (ctx.cell_count + B - 1) / B));
    }

    if (!ensure_multilayer_scalar_buffers(ctx, max_blocks, layer_count)) {
        return false;
    }
    if (ctx.has_multilayer_plan_v2 && ctx.has_multilayer_mtj) {
        const bool mtj_ok = ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? launch_multilayer_mtj_energy_fp64(ctx)
            : launch_multilayer_mtj_energy_fp32(ctx);
        if (!mtj_ok) {
            return false;
        }
    }
    if (!context_begin_compute_stream_work(ctx, "context_snapshot_multilayer_scalars_v1")) {
        return false;
    }

    const cudaStream_t stream = context_compute_stream(ctx);
    const V hext{ctx.external_field[0], ctx.external_field[1], ctx.external_field[2]};
    const int disable_precession = ctx.disable_precession ? 1 : 0;

    if (ctx.has_multilayer_plan_v2) {
        const int has_conv_dmi =
            (ctx.has_interfacial_dmi || ctx.has_bulk_dmi) ? 1 : 0;
        for (uint32_t li = 0; li < layer_count; ++li) {
            const DeviceMultilayerLayer &l = ctx.multilayer_layers[li];
            double u[3] = {0.0, 0.0, 0.0};
            double c1[3] = {0.0, 0.0, 0.0};
            double c2[3] = {0.0, 0.0, 0.0};
            double c3[3] = {0.0, 0.0, 0.0};
            if (l.has_uniaxial_anisotropy) {
                normalize_axis_host(l.anisU, u);
            }
            if (l.has_cubic_anisotropy) {
                normalize_axis_host(l.cubic_axis1, c1);
                normalize_axis_host(l.cubic_axis2, c2);
                c3[0] = c1[1] * c2[2] - c1[2] * c2[1];
                c3[1] = c1[2] * c2[0] - c1[0] * c2[2];
                c3[2] = c1[0] * c2[1] - c1[1] * c2[0];
            }
            const uint64_t blocks = std::min<uint64_t>(
                SCALAR_MAX_BLOCKS,
                std::max<uint64_t>(1, (l.cell_count + B - 1) / B));
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                multilayer_layer_scalars_kernel<double><<<
                    static_cast<unsigned>(blocks), B, 0, stream>>>(
                    l,
                    ctx.multilayer_scalar_partials,
                    blocks,
                    ctx.enable_exchange ? 1 : 0,
                    ctx.enable_demag ? 1 : 0,
                    ctx.has_external_field ? 1 : 0,
                    hext,
                    has_conv_dmi,
                    disable_precession,
                    {u[0], u[1], u[2]},
                    {c1[0], c1[1], c1[2]},
                    {c2[0], c2[1], c2[2]},
                    {c3[0], c3[1], c3[2]});
            } else {
                multilayer_layer_scalars_kernel<float><<<
                    static_cast<unsigned>(blocks), B, 0, stream>>>(
                    l,
                    ctx.multilayer_scalar_partials,
                    blocks,
                    ctx.enable_exchange ? 1 : 0,
                    ctx.enable_demag ? 1 : 0,
                    ctx.has_external_field ? 1 : 0,
                    hext,
                    has_conv_dmi,
                    disable_precession,
                    {u[0], u[1], u[2]},
                    {c1[0], c1[1], c1[2]},
                    {c2[0], c2[1], c2[2]},
                    {c3[0], c3[1], c3[2]});
            }
            finish_multilayer_scalars<<<SCALAR_CHANNELS, B, 0, stream>>>(
                ctx.multilayer_scalar_partials,
                ctx.multilayer_scalar_results +
                    static_cast<uint64_t>(li) * SCALAR_CHANNELS,
                blocks);
        }
        if (ctx.has_multilayer_mtj) {
            const unsigned add_blocks = static_cast<unsigned>((layer_count + B - 1) / B);
            add_mtj_layer_energies_kernel<<<add_blocks, B, 0, stream>>>(
                layer_count,
                static_cast<uint64_t>(SCALAR_CHANNELS),
                ctx.mtj_layer_e_ex,
                ctx.mtj_layer_e_ani,
                ctx.multilayer_scalar_results);
        }
    } else {
        double u[3] = {0.0, 0.0, 0.0};
        double c1[3] = {0.0, 0.0, 0.0};
        double c2[3] = {0.0, 0.0, 0.0};
        double c3[3] = {0.0, 0.0, 0.0};
        if (ctx.has_uniaxial_anisotropy) {
            normalize_axis_host(ctx.anisU, u);
        }
        if (ctx.has_cubic_anisotropy) {
            normalize_axis_host(ctx.cubic_axis1, c1);
            normalize_axis_host(ctx.cubic_axis2, c2);
            c3[0] = c1[1] * c2[2] - c1[2] * c2[1];
            c3[1] = c1[2] * c2[0] - c1[0] * c2[2];
            c3[2] = c1[0] * c2[1] - c1[1] * c2[0];
        }
        const uint64_t blocks = std::min<uint64_t>(
            SCALAR_MAX_BLOCKS,
            std::max<uint64_t>(1, (ctx.cell_count + B - 1) / B));
        const double cell_volume = ctx.dx * ctx.dy * ctx.dz;
        const double inv_2dx = ctx.dx > 0.0 ? 0.5 / ctx.dx : 0.0;
        const double inv_2dy = ctx.dy > 0.0 ? 0.5 / ctx.dy : 0.0;
        const double inv_2dz = ctx.dz > 0.0 ? 0.5 / ctx.dz : 0.0;
        const int has_oe_profile =
            (ctx.has_static_external_field_profile || ctx.has_oersted_field) ? 1 : 0;
        const double oe_scale = ctx.has_static_external_field_profile
            ? 1.0
            : oersted_field_scale(ctx, ctx.current_time);
        const int has_vf =
            (ctx.boundary_tier > 0 && ctx.volume_fraction != nullptr) ? 1 : 0;

        for (uint32_t li = 0; li < layer_count; ++li) {
            const uint32_t target_region = li + 1u;
            if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
                single_grid_region_scalars_kernel<double><<<
                    static_cast<unsigned>(blocks), B, 0, stream>>>(
                    ctx.m,
                    ctx.h_ex,
                    ctx.h_demag,
                    ctx.work,
                    ctx.h_rotated_dmi,
                    ctx.h_oe_static,
                    ctx.has_active_mask ? ctx.active_mask : nullptr,
                    ctx.has_frozen_mask ? ctx.frozen_mask : nullptr,
                    ctx.region_mask,
                    ctx.volume_fraction,
                    ctx.ms_field,
                    ctx.alpha_field,
                    ctx.ku1_field,
                    ctx.ku2_field,
                    ctx.anisotropy_axis_x,
                    ctx.anisotropy_axis_y,
                    ctx.anisotropy_axis_z,
                    ctx.kc1_field,
                    ctx.kc2_field,
                    ctx.kc3_field,
                    target_region,
                    ctx.cell_count,
                    static_cast<int>(ctx.nx),
                    static_cast<int>(ctx.ny),
                    static_cast<int>(ctx.nz),
                    ctx.periodic_x ? 1 : 0,
                    ctx.periodic_y ? 1 : 0,
                    ctx.periodic_z ? 1 : 0,
                    cell_volume,
                    inv_2dx,
                    inv_2dy,
                    inv_2dz,
                    ctx.Ms,
                    ctx.alpha,
                    ctx.gamma,
                    disable_precession,
                    ctx.enable_exchange ? 1 : 0,
                    ctx.enable_demag ? 1 : 0,
                    ctx.has_external_field ? 1 : 0,
                    hext,
                    has_oe_profile,
                    oe_scale,
                    has_vf,
                    ctx.has_uniaxial_anisotropy ? 1 : 0,
                    ctx.Ku1,
                    ctx.Ku2,
                    {u[0], u[1], u[2]},
                    ctx.has_cubic_anisotropy ? 1 : 0,
                    ctx.Kc1,
                    ctx.Kc2,
                    ctx.Kc3,
                    {c1[0], c1[1], c1[2]},
                    {c2[0], c2[1], c2[2]},
                    {c3[0], c3[1], c3[2]},
                    ctx.has_interfacial_dmi ? 1 : 0,
                    ctx.D_interfacial,
                    make_single_grid_curvilinear_dmi_params(ctx),
                    ctx.has_rotated_interfacial_dmi ? 1 : 0,
                    ctx.has_bulk_dmi ? 1 : 0,
                    ctx.D_bulk,
                    ctx.multilayer_scalar_partials,
                    blocks);
            } else {
                single_grid_region_scalars_kernel<float><<<
                    static_cast<unsigned>(blocks), B, 0, stream>>>(
                    ctx.m,
                    ctx.h_ex,
                    ctx.h_demag,
                    ctx.work,
                    ctx.h_rotated_dmi,
                    ctx.h_oe_static,
                    ctx.has_active_mask ? ctx.active_mask : nullptr,
                    ctx.has_frozen_mask ? ctx.frozen_mask : nullptr,
                    ctx.region_mask,
                    ctx.volume_fraction,
                    ctx.ms_field,
                    ctx.alpha_field,
                    ctx.ku1_field,
                    ctx.ku2_field,
                    nullptr,
                    nullptr,
                    nullptr,
                    ctx.kc1_field,
                    ctx.kc2_field,
                    ctx.kc3_field,
                    target_region,
                    ctx.cell_count,
                    static_cast<int>(ctx.nx),
                    static_cast<int>(ctx.ny),
                    static_cast<int>(ctx.nz),
                    ctx.periodic_x ? 1 : 0,
                    ctx.periodic_y ? 1 : 0,
                    ctx.periodic_z ? 1 : 0,
                    cell_volume,
                    inv_2dx,
                    inv_2dy,
                    inv_2dz,
                    ctx.Ms,
                    ctx.alpha,
                    ctx.gamma,
                    disable_precession,
                    ctx.enable_exchange ? 1 : 0,
                    ctx.enable_demag ? 1 : 0,
                    ctx.has_external_field ? 1 : 0,
                    hext,
                    has_oe_profile,
                    oe_scale,
                    has_vf,
                    ctx.has_uniaxial_anisotropy ? 1 : 0,
                    ctx.Ku1,
                    ctx.Ku2,
                    {u[0], u[1], u[2]},
                    ctx.has_cubic_anisotropy ? 1 : 0,
                    ctx.Kc1,
                    ctx.Kc2,
                    ctx.Kc3,
                    {c1[0], c1[1], c1[2]},
                    {c2[0], c2[1], c2[2]},
                    {c3[0], c3[1], c3[2]},
                    ctx.has_interfacial_dmi ? 1 : 0,
                    ctx.D_interfacial,
                    make_disabled_curvilinear_dmi_params(),
                    ctx.has_rotated_interfacial_dmi ? 1 : 0,
                    ctx.has_bulk_dmi ? 1 : 0,
                    ctx.D_bulk,
                    ctx.multilayer_scalar_partials,
                    blocks);
            }
            finish_multilayer_scalars<<<SCALAR_CHANNELS, B, 0, stream>>>(
                ctx.multilayer_scalar_partials,
                ctx.multilayer_scalar_results +
                    static_cast<uint64_t>(li) * SCALAR_CHANNELS,
                blocks);
        }
    }

    const size_t total_scalars = static_cast<size_t>(layer_count) * SCALAR_CHANNELS;
    const size_t copy_bytes = total_scalars * sizeof(double);
    std::vector<double> fallback_host;
    double *host_dst = ctx.multilayer_scalar_host_pinned;
    if (host_dst == nullptr) {
        fallback_host.resize(total_scalars, 0.0);
        host_dst = fallback_host.data();
    }

    cudaError_t err = cudaGetLastError();
    if (err == cudaSuccess) {
        err = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx,
            host_dst,
            ctx.multilayer_scalar_results,
            copy_bytes,
            cudaMemcpyDeviceToHost,
            stream);
    }
    if (err == cudaSuccess) {
        err = cudaStreamSynchronize(stream);
    }
    if (err != cudaSuccess) {
        set_cuda_error(ctx, "context_snapshot_multilayer_scalars_v1", err);
        context_end_compute_stream_work(ctx, "context_snapshot_multilayer_scalars_v1");
        return false;
    }
    if (!context_end_compute_stream_work(ctx, "context_snapshot_multilayer_scalars_v1")) {
        return false;
    }

    fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_REDUCTION);
    if (fullmag_fdm_solver_phase_active(*ctx.execution_receipt)) {
        fullmag_fdm_record_control_scalar_d2h(ctx, copy_bytes);
        fullmag_fdm_record_control_scalar_host_sync(ctx);
    }

    for (uint32_t li = 0; li < layer_count; ++li) {
        const double *row = host_dst + static_cast<size_t>(li) * SCALAR_CHANNELS;
        const uint64_t active_cells =
            row[10] > 0.0 ? static_cast<uint64_t>(std::llround(row[10])) : 0ULL;
        const bool weight_by_ms =
            ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE &&
            (ctx.has_multilayer_plan_v2
                ? (ctx.multilayer_layers[li].ms_field != nullptr)
                : (ctx.ms_field != nullptr));
        const double denom = weight_by_ms ? row[9] : static_cast<double>(active_cells);
        const double inv_denom = denom > 0.0 ? (1.0 / denom) : 0.0;
        fullmag_fdm_multilayer_layer_scalars_v1 &dst = out_layers[li];
        dst.e_ex = row[0];
        dst.e_demag = row[1];
        dst.e_ext = row[2];
        dst.e_ani = row[3];
        dst.e_rotated_dmi = row[5];
        dst.e_dmi = row[4] + row[5];
        dst.e_total = dst.e_ex + dst.e_demag + dst.e_ext + dst.e_ani + dst.e_dmi + row[MEL_ENERGY];
        if (out_e_mel) out_e_mel[li] = row[MEL_ENERGY];
        dst.mx = row[6] * inv_denom;
        dst.my = row[7] * inv_denom;
        dst.mz = row[8] * inv_denom;
        dst.m_weight = row[9];
        dst.max_torque_apm = row[11];
        dst.max_rhs_per_s = row[12];
        dst.max_h_eff = row[13];
        dst.max_h_demag = row[14];
        dst.active_cell_count = active_cells;
    }
    return true;
}

} }
