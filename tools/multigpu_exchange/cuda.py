"""Small CUDA 12 bindings for the isolated probe. No runtime compilation."""
from __future__ import annotations

import ctypes as C
from contextlib import ExitStack
import uuid

from .operator_plan import Block, VECTOR_BYTES, validate_blocks

Ptr, Int, Int64, Size = C.c_void_p, C.c_int, C.c_int64, C.c_size_t
OUT = C.POINTER(Ptr)
FP64, INDEX_32I, ROW_MAJOR = 1, 2, 2
H2D, D2H, D2D = 1, 2, 3


def _bind(lib, name, *types):
    fn = getattr(lib, name)
    fn.argtypes = types
    fn.restype = Int

    def checked(*args):
        status = fn(*args)
        if status:
            raise RuntimeError(f"{name} returned status {status}")
    return checked


class Cuda:
    def __init__(self, count: int):
        runtime = C.CDLL("libcudart.so.12")
        driver = C.CDLL("libcuda.so.1")
        _bind(driver, "cuInit", C.c_uint)(0)
        visible = Int()
        _bind(runtime, "cudaGetDeviceCount", C.POINTER(Int))(C.byref(visible))
        if count not in (1, 2, 4) or visible.value < count:
            raise RuntimeError(f"requested {count} GPUs, CUDA sees {visible.value}")
        self.select = _bind(runtime, "cudaSetDevice", Int)
        self.malloc = _bind(runtime, "cudaMalloc", OUT, Size)
        self.free = _bind(runtime, "cudaFree", Ptr)
        self.copy = _bind(runtime, "cudaMemcpy", Ptr, Ptr, Size, Int)
        self.copy_async = _bind(runtime, "cudaMemcpyAsync", Ptr, Ptr, Size, Int, Ptr)
        self.peer_copy = _bind(runtime, "cudaMemcpyPeerAsync", Ptr, Int, Ptr, Int, Size, Ptr)
        self.can_peer = _bind(runtime, "cudaDeviceCanAccessPeer", C.POINTER(Int), Int, Int)
        self.enable = _bind(runtime, "cudaDeviceEnablePeerAccess", Int, C.c_uint)
        self.disable = _bind(runtime, "cudaDeviceDisablePeerAccess", Int)
        self.make_stream = _bind(runtime, "cudaStreamCreateWithFlags", OUT, C.c_uint)
        self.sync = _bind(runtime, "cudaStreamSynchronize", Ptr)
        self.destroy_stream = _bind(runtime, "cudaStreamDestroy", Ptr)
        self.barrier = _bind(runtime, "cudaDeviceSynchronize")
        self.devices = []
        get_uuid = _bind(driver, "cuDeviceGetUuid_v2", Ptr, Int)
        get_name = _bind(driver, "cuDeviceGetName", Ptr, Int, Int)
        get_dev = _bind(driver, "cuDeviceGet", C.POINTER(Int), Int)
        get_bus = _bind(runtime, "cudaDeviceGetPCIBusId", Ptr, Int, Int)
        for ordinal in range(count):
            dev, raw, name = Int(), C.create_string_buffer(16), C.create_string_buffer(256)
            get_dev(C.byref(dev), ordinal)
            get_uuid(raw, dev)
            get_name(name, len(name), dev)
            pci = C.create_string_buffer(32)
            get_bus(pci, len(pci), ordinal)
            self.devices.append({"ordinal": ordinal, "uuid": f"GPU-{uuid.UUID(bytes=raw.raw)}",
                                 "name": name.value.decode(), "pci_bus_id": pci.value.decode()})
        if len({d["uuid"] for d in self.devices}) != count:
            raise RuntimeError("CUDA device identities are not unique")
        if len({d["pci_bus_id"] for d in self.devices}) != count:
            raise RuntimeError("expected distinct PCI devices, not multiple slices of a GPU")
        self.versions = {}
        for key in ("Driver", "Runtime"):
            version = Int()
            _bind(runtime, f"cuda{key}GetVersion", C.POINTER(Int))(C.byref(version))
            self.versions[key.lower()] = version.value

    def require_links(self, stack: ExitStack, links: set[tuple[int, int]]):
        for target, source in sorted(links):
            ok = Int()
            self.can_peer(C.byref(ok), target, source)
            if ok.value != 1:
                raise RuntimeError(f"CUDA peer access {target} -> {source} unavailable")
        for target, source in sorted(links):
            self.select(target)
            self.enable(source, 0)
            stack.callback(self.disable, source)
            stack.callback(self.select, target)


class Sparse:
    def __init__(self):
        lib = C.CDLL("libcusparse.so.12")
        self.create = _bind(lib, "cusparseCreate", OUT)
        self.destroy = _bind(lib, "cusparseDestroy", Ptr)
        self.version = _bind(lib, "cusparseGetVersion", Ptr, C.POINTER(Int))
        self.set_stream = _bind(lib, "cusparseSetStream", Ptr, Ptr)
        self.csr = _bind(lib, "cusparseCreateCsr", OUT, Int64, Int64, Int64, Ptr, Ptr, Ptr, Int, Int, Int, Int)
        self.free_csr = _bind(lib, "cusparseDestroySpMat", Ptr)
        self.dense = _bind(lib, "cusparseCreateDnMat", OUT, Int64, Int64, Int64, Ptr, Int, Int)
        self.free_dense = _bind(lib, "cusparseDestroyDnMat", Ptr)
        args = (Ptr, Int, Int, Ptr, Ptr, Ptr, Ptr, Ptr, Int, Int)
        self.size = _bind(lib, "cusparseSpMM_bufferSize", *args, C.POINTER(Size))
        self.spmm = _bind(lib, "cusparseSpMM", *args, Ptr)


class _Shard:
    """One GPU's row block. All raw pointers are private to this owner."""

    def __init__(self, cuda: Cuda, sparse: Sparse, stack: ExitStack, device: int, b: Block):
        self.device, self.block = device, b
        cuda.select(device)

        def own(release, ptr):
            stack.callback(release, ptr)
            stack.callback(cuda.select, device)
            return ptr

        def allocate(size):
            ptr = Ptr()
            cuda.malloc(C.byref(ptr), max(1, size))
            return own(cuda.free, ptr)

        def upload(kind, values):
            host = (kind * len(values))(*values)
            dst = allocate(C.sizeof(host))
            cuda.copy(dst, host, C.sizeof(host), H2D)
            return dst

        def dense(rows, data):
            desc = Ptr()
            sparse.dense(C.byref(desc), rows, 3, 3, data, FP64, ROW_MAJOR)
            return own(sparse.free_dense, desc)

        self.stream, handle, csr = Ptr(), Ptr(), Ptr()
        cuda.make_stream(C.byref(self.stream), 1)  # cudaStreamNonBlocking
        own(cuda.destroy_stream, self.stream)
        sparse.create(C.byref(handle))
        own(sparse.destroy, handle)
        sparse.set_stream(handle, self.stream)
        version = Int()
        sparse.version(handle, C.byref(version))
        cuda.versions["cusparse"] = version.value
        cols = b.rows + len(b.ghosts)
        sparse.csr(C.byref(csr), b.rows, cols, len(b.values), upload(Int, b.offsets),
                   upload(Int, b.columns), upload(C.c_double, b.values), INDEX_32I, INDEX_32I,
                   0, FP64)
        own(sparse.free_csr, csr)
        self.x, self.y = allocate(cols * VECTOR_BYTES), allocate(b.rows * VECTOR_BYTES)
        alpha, beta = C.c_double(1), C.c_double(0)
        self.args = (handle, 0, 0, C.byref(alpha), csr, dense(cols, self.x),
                     C.byref(beta), dense(b.rows, self.y), FP64, 0)
        workspace = Size()
        sparse.size(*self.args, C.byref(workspace))
        self.scratch = allocate(workspace.value)
        # No descriptor or backing allocation may die with pending operations.
        own(cuda.sync, self.stream)


class Exchange:
    """One process, explicit physical devices or multiple logical blocks on GPU 0."""

    def __init__(self, cuda: Cuda, stack: ExitStack, blocks: tuple[Block, ...]):
        validate_blocks(blocks)
        self.cuda, self.sparse = cuda, Sparse()
        count = len(cuda.devices)
        if count not in (1, len(blocks)):
            raise ValueError("multi-GPU mode needs one physical device per partition")
        ids = [0] * len(blocks) if count == 1 else list(range(count))
        links = {(ids[i], ids[t.owner]) for i, b in enumerate(blocks) for t in b.transfers
                 if ids[i] != ids[t.owner]}
        if count > 1 and len({i for link in links for i in link}) != count:
            raise ValueError("each physical device must participate in the halo exchange")
        cuda.require_links(stack, links)
        self.shards = [_Shard(cuda, self.sparse, stack, i, b) for i, b in zip(ids, blocks)]
        self.rows = sum(b.rows for b in blocks)
        self.peer_bytes = sum(len(b.ghosts) * VECTOR_BYTES for b in blocks) if links else 0
        self.links = sorted(links)
        # Complete all cross-device reads before any owner can release its data.
        stack.callback(self.wait)

    def evaluate(self, m: tuple[float, ...]) -> list[float]:
        if len(m) != 3 * self.rows:
            raise ValueError("unexpected magnetization length")
        cuda = self.cuda
        host = (C.c_double * len(m))(*m)
        for shard in self.shards:
            cuda.select(shard.device)
            b = shard.block
            cuda.copy(shard.x, C.byref(host, b.start * VECTOR_BYTES), b.rows * VECTOR_BYTES, H2D)
        # Pageable H2D may return after staging. Ensure all sources are ready
        # before any nonblocking stream can read the next magnetization.
        self._barrier()
        self.launch()
        self.wait()
        result = (C.c_double * len(m))()
        for shard in self.shards:
            cuda.select(shard.device)
            b = shard.block
            cuda.copy(C.byref(result, b.start * VECTOR_BYTES), shard.y, b.rows * VECTOR_BYTES, D2H)
        return list(result)

    def _barrier(self):
        for i in range(len(self.cuda.devices)):
            self.cuda.select(i)
            self.cuda.barrier()

    def launch(self):
        cuda = self.cuda
        for shard in self.shards:
            cuda.select(shard.device)
            for t in shard.block.transfers:
                owner = self.shards[t.owner]
                dst = shard.x.value + t.destination * VECTOR_BYTES
                src = owner.x.value + t.source * VECTOR_BYTES
                length = t.count * VECTOR_BYTES
                if owner.device == shard.device:
                    cuda.copy_async(dst, src, length, D2D, shard.stream)
                else:
                    cuda.peer_copy(dst, shard.device, src, owner.device, length, shard.stream)
            self.sparse.spmm(*shard.args, shard.scratch)

    def wait(self):
        for shard in self.shards:
            self.cuda.select(shard.device)
            self.cuda.sync(shard.stream)
