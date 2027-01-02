# Spatial CPU MPI model

The reserved worker accepts the legacy `fullmag.cpu_mpi.box.v1` input and
the spatial `fullmag.cpu_mpi.model.v2` input. Both files live in the worker's
working directory. The caller must stage the complete input before launch.
The worker rejects unsupported methods and malformed data collectively.

## Header

`input.txt` contains one whitespace-separated header, in this order.

```text
fullmag.cpu_mpi.model.v2 engine method nx ny nz dx dy dz steps dt_s alpha gamma0 Hx Hy Hz demag atol rtol dt_min dt_max safety growth_limit shrink_limit nvertices ntets
```

- `engine` is `fdm` or `fem`. `method` is `rk4` or `rk45`.
- `steps` is 1–100000. `dt_s` is the output interval in seconds, from
  1e-21 to 1e-9. Samples occur at integer multiples of this interval.
- `alpha` is Gilbert damping in [0,10]. `gamma0` is positive and at most
  1e9 m/(A s). `Hx Hy Hz` are constant applied field components in A/m
  with magnitude at most 1e9 per component. `demag` is 0 or 1.
- For RK4 all seven adaptive controls are zero. For RK45, `atol` and
  `rtol` are nonnegative and at least one is positive. The controller
  requires `0 < dt_min <= dt_max`, `dt_min <= dt_s`,
  `0 < safety <= 1`, `growth_limit > 1`, and
  `0 < shrink_limit < 1`. Times are in seconds. A final step shorter
  than `dt_min` may land on the sample boundary. Its rejection fails
  the run. The controller retains accepted history across sample boundaries.

For FDM, each dimension is 1–512, the cell product is at most 1048576,
and each spacing is 1e-12–1e-3 m. Both mesh counts are zero. For FEM,
all six Cartesian dimension and spacing fields are zero, with
4–100000 vertices and 1–200000 tetrahedra.

## Binary data

`model.bin` contains packed little-endian IEEE binary64 and unsigned
64-bit integers. It has no header, alignment padding or trailing bytes.
All floating-point values must be finite.

For FDM, each cell has five binary64 values `A Ms mx my mz`. The global
cell index is `x + nx * (y + ny * z)`. The worker reads its own
Cartesian rows. `A` is in J/m and `Ms` is in A/m. Air has zero
coefficients and zero magnetization. Magnetic cells have `Ms > 0`,
`0 <= A <= 1e-6`, `Ms <= 1e8`, and unit magnetization within 1e-10.

For FEM, the first `nvertices` records each contain six binary64 values
`x y z mx my mz`, with coordinates in metres. The next `ntets`
records each contain four zero-based vertex indices (u64) and two binary64
values `A Ms`. Vertex coordinates must be unique. Each tetrahedron must
have distinct vertices and nonzero volume. Shared faces must have at most
two incident tetrahedra on opposite sides. Every vertex must be used.
The same material bounds apply as for FDM. Air-only vertices have zero
magnetization. Vertices incident to magnetic tetrahedra have unit
magnetization within 1e-10. With demagnetization enabled, every exterior
face must belong to air. The potential is zero on the exterior boundary.
The caller is responsible for a valid conforming mesh and an adequate
airbox for the desired accuracy.

MFEM requires a replicated mesh during import. Its partitioned spaces and
operators own the subsequent evolution. Initial values are read for owned
magnetic true DOFs. FDM distributes cell state and material from the start.

## Results and limitations

Each rank writes `field-<rank>.bin` with packed little-endian records
`u64 id, f64 mx, f64 my, f64 mz`. FDM emits all cells including air.
FEM emits magnetic vertices using original vertex indices. The worker
writes `trajectory.csv` and `resources.csv` on rank zero. Trajectory
energies are in joules and the mean is volume weighted over magnetic
points. The caller must require successful completion of all ranks before
consuming any output.

The implemented field terms are exchange, constant Zeeman and optional
demagnetization, with precession enabled. Other interactions, time-varying
fields, periodic boundaries, frozen spins and arbitrary stage graphs need
their own representation and qualification. CPU MPI source support does
not establish cluster or production qualification.

## Reading completed fields through MicroLab

With a MicroLab build that signs MPI outputs, use `result="fields"` on
`engine.compute` or on a reusable reservation's `compute`. A successful
receipt includes the verified arrays under `outputs`. The client reuses
the exact mesh it sent. On demand, it releases the allocation before
downloading. On a reusable reservation, it frees the solve slot first.

Use `result="summary"` to defer the download. To fetch the fields later
or recover from a transfer error, call
`engine.mpi_outputs(problem, checkpoint=run_directory)` with the original
problem and the individual solve checkpoint. A reusable reservation has a
separate checkpoint for the lease. Retrieval never needs a new allocation.

```python
# engine is an authenticated fm.remote_engine context with CPU MPI enabled.
receipt = engine.compute(problem, engine="fem", steps=40, result="fields",
                         checkpoint=run_directory)
if receipt["state"] == "succeeded":
    output = receipt["outputs"]
    vertex_ids = output["ids"]
    m = output["m"]  # dimensionless, one xyz vector per ID
    samples = dict(zip(output["trajectory_columns"], output["trajectory"].T))
    rank_data = dict(zip(output["resource_columns"], output["resources"].T))
```

The client rechecks the owner, model, attempt and successful receipt. It reads
the signed file list via `results` and uses the existing binary chunk endpoint.
MicroLab checks the current grant and each block against the signed output.
The client checks the complete file hashes, global IDs, unit vectors, sample
times and final summary before returning any arrays. Empty ranks are valid.
An interrupted read can be repeated without submitting another solve.

The field contains the **last** sample only. The arrays live in memory.
They do not contain a Zarr archive, intermediate fields or integrator
history. The checkpoint records submission state. It is not a physical
restart file. Older workers whose receipts have no artifact manifest cannot
provide these arrays.


## Kontekst klienta w logach MicroLaba

Fullmag wysyła opcjonalne zdarzenia `attached`, `run_requested` i
`detached` po wykryciu protokołu `fullmag.client_context.v1`. Zdarzenia
są przypisane do potwierdzonej próby zadania. Odpytywanie statusu nie tworzy
zdarzeń. Brak obsługi protokołu lub błąd zapisu kontekstu nie zatrzymuje Solve.
Rozłączenie jest zgłaszane po potwierdzeniu zwolnienia zasobu. Przy utracie
połączenia bez potwierdzenia MicroLab pokazuje ostatni kontakt.

Shared Runner odczytuje flagę z odpowiedzi readiness. Compute Engine i SDK MPI
korzystają z flagi katalogu. Konto i adres połączenia ustala MicroLab.
Kontekst nie zmienia podpisanych receiptów ani wyników solvera.

W samodzielnym SDK można przekazać opcjonalne nazwy i identyfikatory przez
argument `client_context` funkcji `fullmag.remote_engine`.

```python
engine = fullmag.remote_engine(
    client_context={
        "session_id": "qualification-session-01",
        "session_name": "MPI qualification",
        "model_name": "Precession test",
    },
    # Pozostałe ustawienia Remote Engine i CPU MPI.
)
```

Identyfikator instancji jest generowany automatycznie. Można podać własny UUID
w polu `client_instance_id`. Nazwa modelu i nazwa sesji są niezależne.
Nie przekazuj tokenów ani ścieżek do danych użytkownika w metadanych.
