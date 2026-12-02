# Benchmark: MuMax3 3.10 vs Fullmag FDM i FEM (wydajność i parzystość fizyki)

- **Status:** zweryfikowany zestaw pomiarowy (`backend-dev`, profil `-O3`, `cuda-fem-gpu`, dokładne jądro demagnetyzacji Newella 2D FFT `newell_2d_exact_plus_asymptotic`, bez fallbacków CPU na torach GPU)
- **Data aktualizacji:** 2026-12-02 (korekta serii z PR #613 po audycie: zastąpiono syntetyczny operator demagnetyzacji dokładnym tensorem Newella 2D FFT z samokontrolą fizyczną oraz użyto rzeczywistego zapisu `t = 0` FEM ze `StageAutosave` Zarr)
- **Testowana rewizja Fullmag:** `7a7fe297c0c226f4bb60cddf757424568049be80` (`compute_86`, schemat `fullmag.fdm_gpu_abi_benchmark.v2` + `fullmag.mumax3-benchmark-suite.v3`)
- **Wersja referencyjna MuMax3:** `mumax 3.10 [linux_amd64 go1.18.1(gc) CUDA-11.5]` (kod PTX `cc=75` uruchomiony na GPU `cc=8.6`)
- **GPU 0:** NVIDIA GeForce RTX 3080 (10 GiB VRAM, `cc=8.6`)
- **Limit CPU w kontenerze DEV:** Docker `3 vCPU (cgroup)` (`300000 100000`, `FULLMAG_CPU_THREADS=4`, `OMP_NUM_THREADS=4`)
- **Artefakty danych:** [benchmark_summary.csv](../../benchmarks/mumax3-fdm-fem/benchmark_summary.csv), [benchmark_summary.json](../../benchmarks/mumax3-fdm-fem/benchmark_summary.json), [mumax3_results.json](../../benchmarks/mumax3-fdm-fem/mumax3_results.json), [fdm_gpu_abi_results.json](../../benchmarks/mumax3-fdm-fem/fdm_gpu_abi_results.json)
- **Skrypty reprodukowalne:** [scripts/benchmarks/mumax3_fdm_fem/](../../scripts/benchmarks/mumax3_fdm_fem/)

---

## 1. Układ testowy i parametry fizyczne

Porównanie jest analogiem standardowego benchmarku skalowania `bench.mx3` z repozytorium MuMax3 dla cienkiej warstwy Permalloy o grubości 4 nm:

- **Materiał:** `Ms = 800 kA/m`, `Aex = 13 pJ/m`, `alpha = 0.01`, `GammaLL = 1.7595e11 rad/(s·T)`
- **Pole zewnętrzne i stan początkowy:** `Bext = (0, 10 mT, 0)`, `m0 = (1, 0, 0)`
- **Część 1 — skalowanie przepustowości i opóźnienia kroku:** dyskretyzacja `4 nm`, integrator Heuna (`2` ewaluacje RHS na krok dla MuMax3, Fullmag FDM oraz FEM GPU; `3` logowane ewaluacje RHS/Poissona na krok dla FEM CPU `CG+AMG`), stały krok `fix_dt = 3.4e-14 s` (oraz seria porównawcza adaptacyjnego kroku `bench.mx3` dla MuMax3). W torze FDM GPU ABI zastosowano dokładny, dopełniony zerami do `2nx × 2ny × 1` 2D tensor demagnetyzacji Newella (dokładne całkowanie bliskiego pola dla `|dx|, |dy| < 40` oraz rozwinięcie dipolowe dla większych odległości).
- **Część 2 — parzystość fizyki (100 ps precesji):** warstwa `128 × 128 × 4 nm` (`32 × 32 × 1` komórek w FDM; siatka pryzmatyczna `swept_prism`, 1 warstwa w grubości, P1, `2 530` węzłów magnetycznych / `4 687` węzłów całkowitych i `20 676` elementów z airboxem `3×3×1` i warunkiem Robina `poisson_robin` w FEM), `fix_dt = 1e-13 s`, `1000` kroków (`TableAutoSave` co `1 ps`; dla FEM bezpośredni `StageAutosave(..., format="zarr")` dający rzeczywisty punkt `step=0, t=0.0`).

---

## 2. Skalowanie przepustowości i czasu kroku

![Skalowanie przepustowości i czasu kroku: MuMax3 3.10 vs Fullmag FDM i FEM](mumax3-fdm-fem-benchmark-2026-11-30/benchmark_throughput_scaling.png)

Wersja wektorowa SVG: [benchmark_throughput_scaling.svg](mumax3-fdm-fem-benchmark-2026-11-30/benchmark_throughput_scaling.svg)

### 2.1. FDM vs MuMax3 3.10 (`n × n × 1`, komórka `4 nm`)

| Rozmiar `n` (`N` komórek) | MuMax3 `fixdt` (`ms/krok` / `M·evals/s`) | MuMax3 `bench.mx3` (`ms/krok` / `M·evals/s`) | Fullmag FDM GPU FP32 (`ms/krok` / `M·evals/s`) | Fullmag FDM GPU FP64 (`ms/krok` / `M·evals/s`) | Fullmag FDM CPU FP64 `4T` (`ms/krok` / `M·evals/s`) |
| --- | --- | --- | --- | --- | --- |
| `32` (`1 024`) | `0.640` / `3.20` | `0.900` / `2.27` | `0.399` / `5.14` | `0.518` / `3.96` | `2.632` / `0.78` |
| `64` (`4 096`) | `0.771` / `10.62` | `0.840` / `9.75` | `0.420` / `19.52` | `0.562` / `14.58` | `8.851` / `0.93` |
| `128` (`16 384`) | `0.866` / `37.83` | `0.719` / `45.59` | `0.597` / `54.92` | `0.635` / `51.57` | `19.748` / `1.66` |
| `256` (`65 536`) | `0.871` / `150.47` | `0.953` / `137.58` | `0.505` / `259.31` | `1.448` / `90.49` | `61.279` / `2.14` |
| `512` (`262 144`) | `1.188` / `441.31` | `1.212` / `432.72` | `1.075` / `487.75` | `4.907` / `106.85` | — |
| `1024` (`1 048 576`) | `3.531` / `594.00` | `3.598` / `582.82` | **`3.303` / `634.99`** | **`18.318` / `114.49`** | — |
| `2048` (`4 194 304`) | `13.984` / `599.86` | `14.022` / `598.24` | `13.735` / `610.74` | `74.756` / `112.21` | — |
| `4096` (`16 777 216`) | `61.603` / `544.69` | `61.455` / `546.00` | OOM (`cudaHostAlloc`) | OOM preflight (`13.29 GB > 8.97 GB`) | — |

Najważniejsze obserwacje:

- **Szczyt FDM GPU FP32 (z dokładnym jądrem Newella 2D FFT):** Fullmag osiąga **`634.99 M cells·evals/s`** przy `1024²` (**+6.9%** względem MuMax3 `fixdt` `594.00 M` oraz **+9.0%** względem adaptacyjnego `bench.mx3` `582.82 M`). Przy `2048²` utrzymuje **+1.8%** (`610.74 M` vs `599.86 M`), a przy `256²` uzyskuje **1.72×** wyższą przepustowość (`259.31 M` vs `150.47 M`).
- **Korekta względem pierwotnego PR #613:** w PR #613 główna seria FDM GPU ABI wykorzystywała uproszczone syntetyczne spektrum (`2e-7`) i raportowała `+12.4%` (`667.91 M`). W obecnej rewizji seria główna mierzy ten sam fizyczny operator demagnetyzacji Newella co pełny solver oraz przechodzi samokontrolę przed każdym pomiarem (`8×8` konwolucja w przestrzeni rzeczywistej oraz `32×32` `E_demag(0)`, `m(100 ps)`, `E_total(100 ps)`).
- **Koszt precyzji FP64:** dla `1024²` FDM GPU FP32 jest **5.55×** szybszy od FDM GPU FP64 (`3.303 ms` vs `18.318 ms/krok`).
- **GPU vs CPU:** dla `256²` FDM GPU FP64 wyprzedza FDM CPU FP64 (`4T`, limit `3 vCPU`) **42.3×** (`1.448 ms` vs `61.279 ms/krok`).
- **Granice pamięci przy `4096²`:** dla FP32 alokacja bufora podglądu hosta kończy się błędem `CUDA error in cudaHostAlloc(async_preview_pool.host_xyz): out of memory (2)`; dla FP64 preflight VRAM odrzuca uruchomienie (`required_aggregate_workspace_bytes=13288745936 > usable_device_bytes=8970593895`).

### 2.2. Fullmag FEM (`L × L × 4 nm`, 1 warstwa `swept_prism`, `h = 4 nm`, `poisson_robin`)

| Rozmiar `L` | Węzły mag. (`N_mag`) | Węzły całk. (`N_tot`) | FEM GPU FP64 `cuDSS_direct` (`ms/krok` / `M·evals/s`) | FEM CPU FP64 `CG+AMG`, `4T`, `3 rhs/step` (`ms/krok` / `M·evals/s`) | Przyspieszenie GPU vs CPU (czas kroku) |
| --- | --- | --- | --- | --- | --- |
| `64 nm` | `672` | `1 524` | `1.490` / `0.902` | `30.620` / `0.066` | `20.5×` |
| `128 nm` | `2 530` | `4 687` | `2.045` / `2.475` | `61.321` / `0.124` | `30.0×` |
| `256 nm` | `9 778` | `19 112` | `6.329` / `3.090` | `167.911` / `0.175` | `26.5×` |
| `512 nm` | `38 490` | `48 496` | `8.655` / `8.895` | — | — |
| `768 nm` | — | — | pominięte (`L=512 nm` wall `68.14 s > 45 s`) | — | — |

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
| Fullmag FEM GPU FP64 (`cuDSS`) | `0.413949` | `0.865694` | `-0.110575` | `2.83×10⁻²` | `0.1539` | `1.1081` | `-0.4539` | `0.8081` | `-21.796%` |
| Fullmag FEM CPU FP64 (`CG+AMG`) | `0.413949` | `0.865694` | `-0.110575` | `2.83×10⁻²` | `0.1539` | `1.1081` | `-0.4539` | `0.8081` | `-21.796%` |

- **Samokontrola jądra Newella w `bench_fdm_gpu_abi.py` (`32×32×1` + `8×8×1`):**
  - `FP32`: `rel_H_demag(8×8) = 8.19×10⁻⁸`, `rel_E_demag(t=0) = 3.44×10⁻⁸`, `||Δm(100 ps)||₂ = 3.27×10⁻⁸`, `rel_E_total(100 ps) = 4.70×10⁻⁸`.
  - `FP64`: `rel_H_demag(8×8) = 2.93×10⁻¹⁶`, `rel_E_demag(t=0) = 4.65×10⁻¹¹`, `||Δm(100 ps)||₂ = 2.22×10⁻¹¹`, `rel_E_total(100 ps) = 5.07×10⁻¹¹`.
- **Spójność wewnętrzna torów Fullmag (`max ||Δm||₂` po całej trajektorii 0..100 ps):**
  - `FDM GPU FP32` vs `FDM GPU FP64`: `5.68×10⁻⁸`.
  - `FDM CPU FP64` vs `FDM GPU FP64`: `5.77×10⁻¹⁶`.
  - `FEM CPU FP64 (CG+AMG)` vs `FEM GPU FP64 (cuDSS_direct)`: `3.63×10⁻¹¹`.
  - `FEM GPU FP64` vs `FDM GPU FP64`: `2.91×10⁻²`.
- **Interpretacja różnicy FEM (`-21.796%` `E_total`, `2.83×10⁻²` w `m`):** na pojedynczej warstwie pryzmatów P1 (`h = 4 nm`) ciągły potencjał skalarny `φ` wygładza osobliwości ładunków krawędziowych względem stałych przedziałami komórek Newella (`32×32×1`). Rzeczywisty zmierzony punkt `t = 0` z `parity_table.zarr` daje `E_demag(0) = 0.8646 aJ` w FEM (identycznie dla GPU i CPU) wobec `1.1016 aJ` w Fullmag FDM oraz `1.0995 aJ` w MuMax3.

---

## 4. Metodologia pomiaru i ograniczenia

1. **FDM GPU w procesie (`libfullmag_fdm.so`) z dokładnym jądrem Newella:** główną serię FDM GPU zmierzono bezpośrednio przez ABI C `libfullmag_fdm.so` z `FULLMAG_FDM_STATS_NONE`, synchronizacją `cudaDeviceSynchronize()` oraz pełnym tensorem `newell_2d_exact_plus_asymptotic` i rozgrzewką `20` kroków dla `n <= 512` (`4` dla `n >= 1024`), aby bezpośrednio odzwierciedlić `bench.mx3`.
2. **Brak cichego fallbacku CPU:** wszystkie pomiary GPU zweryfikowano telemetrią wykonania (`fallback_occurred=false`, `fallback_count=0`, zgodność uruchomień z `2 × observed_step_count`, `step_fft_plan_creation_count=0`, `hot_loop_d2h_bytes=0`, `cuDSS_direct` w FEM GPU).
3. **Rzeczywiste `t = 0` FEM bez syntezy punktów:** zarówno `parity_fem_gpu_fp64`, jak i `parity_fem_cpu_fp64` zapisują `StageAutosave(target="parity_table", layout="continuous", format="zarr")`; parser Zarr v2 (`parse_parity_table_zarr`) odczytuje rzeczywisty wiersz `step=0, t=0.0` (`t0_available=true` dla wszystkich 5 solverów Fullmag, brak syntetycznych wierszy `synthesized_t0`).
4. **Ewaluacje RHS w FEM CPU:** w pliku `solver_steps.csv` ścieżka FEM CPU (`CG+AMG`) loguje `3` ewaluacje RHS/Poissona na krok Heuna (wobec `2` w FEM GPU i FDM), dlatego tabela i wykres podają zarówno przepustowość ewaluacji RHS, jak i bezwzględny czas kroku `ms/krok`.
5. **Wyrównanie znaczników czasu `TableAutoSave`:** w `table.txt` z MuMax3 3.10 pojawiają się pojedyncze przekroczenia progu `+0.1 ps` (np. `3.1 ps`, `44.1 ps`). Wyrównanie trajektorii `||Δm(t)||₂` wykonano naturalnym splajnem sześciennym.

---

## 5. Odtwarzanie raportu i wyników

Odtworzenie obu wykresów offline z zapisanego pliku `benchmark_summary.json` (wymaga `python3-gi`, `pycairo`, `librsvg`):

```bash
python3 scripts/benchmarks/mumax3_fdm_fem/plot_benchmarks.py \
  --from-summary benchmarks/mumax3-fdm-fem/benchmark_summary.json \
  --out-plot-dir docs/performance/mumax3-fdm-fem-benchmark-2026-11-30
```

Uruchomienie testów kontraktowych pakietu benchmarkowego (tylko biblioteka standardowa Pythona lub środowisko z NumPy):

```bash
PYTHONPATH=scripts/benchmarks/mumax3_fdm_fem python3 -B -m unittest test_mumax3_fdm_fem_benchmark -v
```

Uruchomienie czystej próby pomiarowej wewnątrz zbudowanego kontenera Docker DEV (`backend`):

```bash
python3 -uB /opt/fullmag/source/scripts/benchmarks/mumax3_fdm_fem/bench_fdm_gpu_abi.py --precision single --out /tmp/trial/fdm_gpu_abi_results.json
python3 -uB /opt/fullmag/source/scripts/benchmarks/mumax3_fdm_fem/bench_fdm_gpu_abi.py --precision double --resume --out /tmp/trial/fdm_gpu_abi_results.json
python3 -uB /opt/fullmag/source/scripts/benchmarks/mumax3_fdm_fem/run_fullmag_suite.py --only cpu,fem,parity --trial-dir /tmp/trial --abi-json /tmp/trial/fdm_gpu_abi_results.json --out-json /tmp/trial/fullmag_results.json
```
