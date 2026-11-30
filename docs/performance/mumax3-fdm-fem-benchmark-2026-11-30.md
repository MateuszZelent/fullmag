# Benchmark: MuMax3 3.10 vs Fullmag FDM i FEM (wydajność i parzystość fizyki)

- **Status:** zweryfikowany zestaw pomiarowy (`backend-dev`, profil `-O3`, natywne biblioteki CUDA/CPU)
- **Data wykonania:** 2026-11-30
- **Testowana rewizja Fullmag:** `5395c612bcd48a469a25cde9aff0432469a7bd95` (`compute_86`, bez fallbacków CPU na torach GPU)
- **Wersja referencyjna MuMax3:** `mumax 3.10 [linux_amd64 go1.18.1(gc) CUDA-11.5]` (kod PTX `cc=75` uruchomiony na GPU `cc=8.6`)
- **GPU 0:** NVIDIA GeForce RTX 3080 (10 GiB VRAM, `cc=8.6`)
- **Limit CPU w kontenerze DEV:** Docker `NanoCpus=3` (`FULLMAG_CPU_THREADS=4`, `OMP_NUM_THREADS=4`)
- **Artefakty danych:** [benchmark_summary.csv](../../benchmarks/mumax3-fdm-fem/benchmark_summary.csv), [benchmark_summary.json](../../benchmarks/mumax3-fdm-fem/benchmark_summary.json), [mumax3_results.json](../../benchmarks/mumax3-fdm-fem/mumax3_results.json), [fdm_gpu_abi_results.json](../../benchmarks/mumax3-fdm-fem/fdm_gpu_abi_results.json)
- **Skrypty reprodukowalne:** [scripts/benchmarks/mumax3_fdm_fem/](../../scripts/benchmarks/mumax3_fdm_fem/)

---

## 1. Układ testowy i parametry fizyczne

Porównanie jest analogiem standardowego benchmarku skalowania `bench.mx3` z repozytorium MuMax3 dla cienkiej warstwy Permalloy o grubości 4 nm:

- **Materiał:** `Ms = 800 kA/m`, `Aex = 13 pJ/m`, `alpha = 0.01`, `GammaLL = 1.7595e11 rad/(s·T)`
- **Pole zewnętrzne i stan początkowy:** `Bext = (0, 10 mT, 0)`, `m0 = (1, 0, 0)`
- **Część 1 — skalowanie przepustowości i opóźnienia kroku:** dyskretyzacja `4 nm`, integrator Heuna (`2` ewaluacje RHS na krok dla MuMax3, Fullmag FDM oraz FEM GPU; `3` logowane ewaluacje RHS/Poissona na krok dla FEM CPU `CG+AMG`), stały krok `fix_dt = 3.4e-14 s` (oraz seria porównawcza adaptacyjnego kroku `bench.mx3` dla MuMax3).
- **Część 2 — parzystość fizyki (100 ps precesji):** warstwa `128 × 128 × 4 nm` (`32 × 32 × 1` komórek w FDM; siatka pryzmatyczna `swept_prism`, 1 warstwa w grubości, P1, `2 530` węzłów magnetycznych / `4 687` węzłów całkowitych z airboxem `3×3×1` i warunkiem Robina `poisson_robin` w FEM), `fix_dt = 1e-13 s`, `1000` kroków (`TableAutoSave` co `1 ps`).

---

## 2. Skalowanie przepustowości i czasu kroku

![Skalowanie przepustowości i czasu kroku: MuMax3 3.10 vs Fullmag FDM i FEM](mumax3-fdm-fem-benchmark-2026-11-30/benchmark_throughput_scaling.png)

Wersja wektorowa SVG: [benchmark_throughput_scaling.svg](mumax3-fdm-fem-benchmark-2026-11-30/benchmark_throughput_scaling.svg)

### 2.1. FDM vs MuMax3 3.10 (`n × n × 1`, komórka `4 nm`)

| Rozmiar `n` (`N` komórek) | MuMax3 `fixdt` (`ms/krok` / `M·evals/s`) | MuMax3 `bench.mx3` (`ms/krok` / `M·evals/s`) | Fullmag FDM GPU FP32 (`ms/krok` / `M·evals/s`) | Fullmag FDM GPU FP64 (`ms/krok` / `M·evals/s`) | Fullmag FDM CPU FP64 `4T` (`ms/krok` / `M·evals/s`) |
| --- | --- | --- | --- | --- | --- |
| `32` (`1 024`) | `0.640` / `3.20` | `0.900` / `2.27` | `0.305` / `6.72` | `0.419` / `4.89` | `2.073` / `0.99` |
| `64` (`4 096`) | `0.771` / `10.62` | `0.840` / `9.75` | `0.315` / `25.99` | `0.457` / `17.94` | `7.246` / `1.13` |
| `128` (`16 384`) | `0.866` / `37.83` | `0.719` / `45.59` | `0.333` / `98.51` | `0.555` / `59.00` | `16.960` / `1.93` |
| `256` (`65 536`) | `0.871` / `150.47` | `0.953` / `137.58` | `0.430` / `304.90` | `1.374` / `95.43` | `55.179` / `2.38` |
| `512` (`262 144`) | `1.188` / `441.31` | `1.212` / `432.72` | `1.011` / `518.38` | `4.711` / `111.29` | — |
| `1024` (`1 048 576`) | `3.531` / `594.00` | `3.598` / `582.82` | **`3.140` / `667.91`** | **`18.177` / `115.37`** | — |
| `2048` (`4 194 304`) | `13.984` / `599.86` | `14.022` / `598.24` | `13.626` / `615.63` | `74.610` / `112.43` | — |
| `4096` (`16 777 216`) | `61.603` / `544.69` | `61.455` / `546.00` | OOM (`cudaHostAlloc`) | pominięte | — |

Najważniejsze obserwacje:

- **Szczyt FDM GPU FP32:** Fullmag osiąga **`667.91 M cells·evals/s`** przy `1024²` (**+12.4%** względem MuMax3 `fixdt` `594.00 M` oraz **+14.6%** względem adaptacyjnego `bench.mx3` `582.82 M`). Przy `2048²` utrzymuje przewagę **+2.6%** (`615.63 M` vs `599.86 M`), a przy `256²` uzyskuje **2.03×** wyższą przepustowość (`304.90 M` vs `150.47 M`).
- **Koszt precyzji FP64:** dla `1024²` FDM GPU FP32 jest **5.79×** szybszy od FDM GPU FP64 (`3.140 ms` vs `18.177 ms/krok`).
- **GPU vs CPU:** dla `256²` FDM GPU FP64 wyprzedza FDM CPU FP64 (`4T`) **40.2×** (`1.374 ms` vs `55.179 ms/krok`).
- **Granica pamięci przy `4096²`:** izolowany proces Fullmag FDM GPU przerywa tworzenie backendu błędem alokacji przypiętego bufora podglądu hosta: `CUDA error in cudaHostAlloc(async_preview_pool.host_xyz): out of memory (2)`.

### 2.2. Fullmag FEM (`L × L × 4 nm`, 1 warstwa `swept_prism`, `h = 4 nm`, `poisson_robin`)

| Rozmiar `L` | Węzły mag. (`N_mag`) | Węzły całk. (`N_tot`) | FEM GPU FP64 `cuDSS_direct` (`ms/krok` / `M·evals/s`) | FEM CPU FP64 `CG+AMG`, `4T`, `3 rhs/step` (`ms/krok` / `M·evals/s`) | Przyspieszenie GPU vs CPU (czas kroku) |
| --- | --- | --- | --- | --- | --- |
| `64 nm` | `672` | `1 524` | `1.236` / `1.087` | `21.161` / `0.095` | `17.1×` |
| `128 nm` | `2 530` | `4 687` | `1.712` / `2.956` | `53.394` / `0.142` | `31.2×` |
| `256 nm` | `9 778` | `19 112` | `4.713` / `4.149` | `133.215` / `0.220` | `28.3×` |
| `512 nm` | `38 490` | `48 496` | `7.104` / `10.836` | — | — |
| `768 nm` | — | — | pominięte (`L=512 nm` wall `80.06 s > 45 s`) | — | — |

---

## 3. Parzystość fizyki i energii (`128 × 128 × 4 nm`, `100 ps`)

![Parzystość trajektorii precesji 100 ps i energii końcowej](mumax3-fdm-fem-benchmark-2026-11-30/benchmark_physics_parity.png)

Wersja wektorowa SVG: [benchmark_physics_parity.svg](mumax3-fdm-fem-benchmark-2026-11-30/benchmark_physics_parity.svg)

| Solver | `⟨mx(100ps)⟩` | `⟨my(100ps)⟩` | `⟨mz(100ps)⟩` | `max \|\|Δm\|\|₂` vs MuMax3 | `E_ex` (`aJ`) | `E_demag` (`aJ`) | `E_Zeeman` (`aJ`) | `E_total` (`aJ`) | `ΔE_total` vs MuMax3 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| MuMax3 3.10 GPU FP32 | `0.397209` | `0.863243` | `-0.099280` | `0` | `0.2430` | `1.2430` | `-0.4526` | `1.0333` | `0.00%` |
| Fullmag FDM GPU FP32 | `0.396366` | `0.863721` | `-0.099130` | `9.84×10⁻⁴` | `0.2428` | `1.2453` | `-0.4528` | `1.0353` | `+0.187%` |
| Fullmag FDM GPU FP64 | `0.396366` | `0.863721` | `-0.099130` | `9.84×10⁻⁴` | `0.2428` | `1.2453` | `-0.4528` | `1.0353` | `+0.187%` |
| Fullmag FDM CPU FP64 | `0.396366` | `0.863721` | `-0.099130` | `9.84×10⁻⁴` | `0.2428` | `1.2453` | `-0.4528` | `1.0353` | `+0.187%` |
| Fullmag FEM GPU FP64 (`cuDSS`) | `0.413949` | `0.865694` | `-0.110575` | `2.83×10⁻²` | `0.1539` | `1.1081` | `-0.4539` | `0.8081` | `-21.80%` |
| Fullmag FEM CPU FP64 (`CG+AMG`) | `0.413949` | `0.865694` | `-0.110575` | `2.83×10⁻²` | `0.1539` | `1.1081` | `-0.4539` | `0.8081` | `-21.80%` |

- **Spójność wewnętrzna torów Fullmag:**
  - `FDM GPU FP32` vs `FDM GPU FP64`: `max ||Δm||₂ = 5.68×10⁻⁸`.
  - `FDM CPU FP64` vs `FDM GPU FP64`: `max ||Δm||₂ = 5.77×10⁻¹⁶`.
  - `FEM CPU FP64 (CG+AMG)` vs `FEM GPU FP64 (cuDSS_direct)`: `max ||Δm||₂ = 3.63×10⁻¹¹`.
- **Interpretacja różnicy FEM (`-21.80%` `E_total`, `2.83×10⁻²` w `m`):** na pojedynczej warstwie pryzmatów P1 (`h = 4 nm`) ciągły potencjał skalarny `φ` wygładza osobliwości ładunków krawędziowych względem stałych przedziałami komórek Newella (`32×32×1`). Już w chwili `t = 0` początkowa energia demagnetyzacji wynosi `E_demag(0) = 0.8646 aJ` w FEM wobec `1.1016 aJ` w Fullmag FDM oraz `1.0995 aJ` w MuMax3.

---

## 4. Metodologia pomiaru i ograniczenia

1. **FDM GPU w procesie (`libfullmag_fdm.so`) vs CLI `fullmag-bin`:** główną serię FDM GPU zmierzono bezpośrednio przez ABI C `libfullmag_fdm.so` z `FULLMAG_FDM_STATS_NONE` i synchronizacją `cudaDeviceSynchronize()`, aby dokładnie odzwierciedlić metodologię `bench.mx3`. Uruchomienia CLI `fullmag-bin --headless` wnoszą narzut serializacji plików JSON (`metadata.json` z maską regionów oraz `m_initial/m_final`) rzędu `8.81–16.41 s` dla `n=32..256` (zachowane w `fdm_gpu_fp32_cli_crosscheck` wewnątrz `benchmark_summary.json`).
2. **Brak cichego fallbacku CPU:** wszystkie pomiary GPU zweryfikowano telemetrią wykonania (`fallback_occurred=false`, `fallback_count=0`, zgodność uruchomień z `2 × observed_step_count` w FDM oraz `cuDSS_direct` w FEM GPU).
3. **Ewaluacje RHS w FEM CPU:** w pliku `solver_steps.csv` ścieżka FEM CPU (`CG+AMG`) loguje `3` ewaluacje RHS/Poissona na krok Heuna (wobec `2` w FEM GPU i FDM), dlatego tabela i wykres podają zarówno przepustowość ewaluacji RHS, jak i bezwzględny czas kroku `ms/krok`.
4. **Wyrównanie znaczników czasu `TableAutoSave`:** w `table.txt` z MuMax3 3.10 pojawiają się pojedyncze przekroczenia progu `+0.1 ps` (np. `3.1 ps`, `44.1 ps`). Wyrównanie trajektorii `||Δm(t)||₂` wykonano naturalnym splajnem sześciennym (dokładność względem gęstego zapisu FEM co `0.1 ps` sprawdzona na poziomie `< 1.3×10⁻⁷`).

---

## 5. Odtwarzanie raportu i wyników

Odtworzenie obu wykresów offline z zapisanego pliku `benchmark_summary.json` (wymaga `python3-gi`, `pycairo`, `librsvg`):

```bash
python3 scripts/benchmarks/mumax3_fdm_fem/plot_benchmarks.py \
  --from-summary benchmarks/mumax3-fdm-fem/benchmark_summary.json \
  --out-plot-dir docs/performance/mumax3-fdm-fem-benchmark-2026-11-30
```

Uruchomienie testów kontraktowych pakietu benchmarkowego (tylko biblioteka standardowa Pythona):

```bash
python3 -B -m unittest scripts/benchmarks/mumax3_fdm_fem/test_mumax3_fdm_fem_benchmark.py -v
```

Uruchomienie pomiarów wewnątrz zbudowanego kontenera Docker DEV (`backend`):

```bash
python3 -u scripts/benchmarks/mumax3_fdm_fem/bench_fdm_gpu_abi.py --precision single
python3 -u scripts/benchmarks/mumax3_fdm_fem/bench_fdm_gpu_abi.py --precision double
python3 -u scripts/benchmarks/mumax3_fdm_fem/run_fullmag_suite.py --only cpu,fem,parity
```
