# Raport weryfikacji korpusu MuMax3 (`.mx3`) i audytu jakości importera

- **Data:** 2026-11-29
- **Zakres roboczy:** `/home/kkingstoun/git/fullmag/.worktrees/mx3-importer` (`$STAGE`)
- **Rola weryfikująca:** `@mx3-verifier` (niezależny audyt i weryfikacja korpusu)
- **Korpus źródłowy (read-only):**
  - `external_solvers/3/test/*.mx3` (**176** plików w **18** kategoriach, łącznie **6652** linie)
  - `external_solvers/3/bench/bench.mx3` (**1** plik benchmarku)
  - pliki `.mx3` w repozytorium Fullmag (`tests/`, `apps/`, `docs/`: **9** plików)
  - pliki wyłącznie z forka `origin/master` w `external_solvers/3` (`abc_layers.mx3`, `skyrmionposition.mx3`: **2** pliki)

---

## 1. Podsumowanie bramki weryfikacyjnej (Gate Summary)

| Bramka weryfikacyjna | Wynik | Szczegóły i dowód |
|---|---|---|
| Korpus testowy `external_solvers/3/test/*.mx3` | **176/176 (100%) PASS** | `parse_ok=176/176`, `interpret_ok=176/176`, `ast_valid=176/176`, `unknown_symbols == []` dla 176/176; `runnable=True`: **82/176**, `unsupported==0`: **71/176**, pełna uruchamialna translacja bez ostrzeżeń: **31/176**, brak cichych strat fizyki w pozostałych. |
| Benchmark `external_solvers/3/bench/bench.mx3` | **1/1 PASS** | `parse_ok=True`, `interpret_ok=True`, `ast_valid=True`, `unknown_symbols=[]`, `runnable=False` (jawna blokada `Steps(FixDt==0)` i `46` pozycji w `unsupported` z pętli remesh/Steps). |
| Pliki `.mx3` w repozytorium Fullmag | **9/9 PASS** | `parse_ok=9/9`, `interpret_ok=9/9`, `ast_valid=9/9`, `unknown_symbols==[]`; `7` uruchomieniowych (`runnable=True`), `2` statyczne sondy bez etapu solvera (`runnable=False`). |
| Pliki fork-only `origin/master:test/*.mx3` | **2/2 PASS** | `abc_layers.mx3` i `skyrmionposition.mx3`: `parse_ok=2/2`, `interpret_ok=2/2`, `ast_valid=2/2`, `unknown_symbols=[]`, `runnable=False` (brak etapu solvera). |
| Pokrycie API CLI (`python3 -m mx3 api-coverage`) | **423/423 (100%) PASS** | `334` `upstream_3_12` + `89` `fork_origin_master`, `27` typów; rozkład: `exact=131`, `harness=43`, `partial=68`, `unsupported=181`; skan Go: `HEAD=334 (missing=0)`, `origin/master=423 (missing=0)`. |
| Zestaw testów jednostkowych i korpusowych (`unittest`) | **PASS** | 57 testów (`test_mx3_*.py`): **56 OK, 1 skipped** w `348.508s` (pominięty wyłącznie `test_cross_check_against_inventory_json_if_present` z powodu braku zewnętrznego katalogu scratch w piaskownicy; wszystkie bramki `176+1+9+2`, `api-coverage` 423, `0/423` rozbieżności kontraktu, `<=1000` linii i `stdlib`-only **PASS**) |
| Zgodność kontraktu ze schematem `registry.py` | **423/423 (0 rozbieżności)** | `test_contract_doc_matches_registry_423`: `docs/specs/mumax3-mx3-interpretation-contract.md` vs `API_REGISTRY` (`missing=[]`, `extra=[]`, `drifts=[]`). |
| Reguła rozmiaru plików (`<= 1000` linii) i czystość `stdlib` | **PASS** | `test_importers_mx3_file_line_limit` + `test_importers_mx3_stdlib_only`: wszystkie **17** plików w `importers/mx3/` mają `<= 1000` linii (maks. `939` w `interpreter_ops.py`), `importers/__init__.py` istnieje (`1`L), `0` importów zewnętrznych. |
| Stan submodułu `external_solvers/3` | **CLEAN** | `git -C external_solvers/3 status --short` zwraca pusty wynik (zero zmian). |
| Obniżanie wygenerowanych skryptów do `ProblemIR` | **NOT VERIFIED** | **`ProblemIR lowering: NOT VERIFIED (host Python lacks numpy/zarr/h5py)`** — próba `python3 -m fullmag.runtime.helper export-run-config --script ... --skip-geometry-assets` kończy się `ModuleNotFoundError: No module named 'numpy'` w `fullmag/model/vector_mask.py:33`; `docker` nieobecny w środowisku, `podman` zablokowany przez system plików tylko do odczytu (`/home/kkingstoun/.local/share`). |

---

## 2. Wykryte i naprawione błędy w trakcie weryfikacji (Regresje z #16 -> #17)

Podczas początkowego przelotu weryfikacyjnego wykryto 6 rzeczywistych defektów w `emitter.py` / `interpreter.py` (zgłoszonych do `@mx3-engine-dev` w #16 i naprawionych w #17):

1. **Niepoprawne `reg_*.material.Ms = 0.0` (`msatzero.mx3`, `regression007.mx3`):** `ObjectRegion.material.Ms` w `fullmag/model/structure.py:765-766` odrzuca `Ms <= 0.0`. Po poprawce przypisanie `Ms <= 0` w regionie nie jest emitowane i trafia jawnie do `unsupported`.
2. **Niepoprawne dodatnie wymiary geometrii `0.0` (`ext_AllRegionShapes.mx3` L36 `circle(0e-9)`, `regression018.mx3` L37 `cuboid(flength-fellipseaxis, ...)`):** `fm.Box` i `fm.Cylinder` wymuszają `require_positive` (`fullmag/model/geometry.py:2063,2096`). Poprawka upraszcza algebraicznie puste operandy (`_EMPTY_SHAPE`) lub raportuje `UnsupportedItem` zamiast emitować wymiar `<= 0.0`.
3. **`runnable=True` przy zerowej liczbie wyemitowanych etapów solvera (`bench.mx3`, `runwhile.mx3`, `regression007.mx3` oraz 14 innych plików w `test/`):** Gdy wszystkie etapy `Steps(N)` (przy `FixDt == 0`) lub `RunWhile(...)` nie mogły zostać przetłumaczone na `add_run`/`add_relax`/`add_minimize`, skrypt miał flagę `runnable=True`. Poprawka śledzi `emitted_solver_stages` i ustawia blokadę (`runnable=False`).
4. **Kumulacja wieloetapowych napędów `B_ext` bez `remove_field_drive`:** Wieloetapowa zamiana pola (`B_ext = ...` w kolejnych etapach lub zerowanie `B_ext = vector(0, 0, 0)`) nie usuwała poprzedniej anteny maskowej. Poprawka nadaje jawne `id=` na `arbitrary_mask` i emituje `study.stages.remove_field_drive(...)` przed kolejnym etapem.
5. **Cicha zmiana `GammaLL` w trakcie symulacji (`gammaLL.mx3` L24):** Brakowało ``"gammall"`` w `changed_scalars`, przez co emiter używał końcowej wartości `GammaLL` globalnie bez wpisu w `unsupported`. Poprawka używa migawki pierwszego etapu w `study.solver(...)` i zgłasza mutację `gammall` w `unsupported`.
6. **Pominięte parametry/tekstury odrzuconego regionu (`regression018.mx3` L41-45):** Gdy `DefRegion` odpadł na białej liście kształtów, `FixedLayer.setRegion(1, ...)` i `m.setRegion(1, ...)` znikały bez ostrzeżenia. Poprawka rejestruje je w `unsupported` poprzez `_record_skipped_region_effects`.

---

## 3. Zbiorcze statystyki dla 18 kategorii (`external_solvers/3/test/`)

| # | Kategoria | Pliki | Linie | `parse` | `interp` | `AST` | `unknown==[]` | `runnable=True` | `unsup==0` | Czyste (`run & unsup==0`) | Suma `unsup` | Suma `harness` |
|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | Solvery, integratory i etapy (`solvers_integrators_stages`) | 18 | 467 | 18/18 | 18/18 | 18/18 | 18/18 | 17 | 4 | 4 | 23 | 56 |
| 2 | Demagnetyzacja, PBC, OpenBC, MFM (`demag_pbc_openbc`) | 17 | 583 | 17/17 | 17/17 | 17/17 | 17/17 | 3 | 11 | 0 | 31 | 169 |
| 3 | DMI międzywarstwowe i objętościowe (`dmi`) | 12 | 409 | 12/12 | 12/12 | 12/12 | 12/12 | 11 | 6 | 6 | 20 | 35 |
| 4 | Wymiana Heisenberga i RKKY (`exchange`) | 12 | 376 | 12/12 | 12/12 | 12/12 | 12/12 | 7 | 8 | 5 | 519 | 24 |
| 5 | Geometria, kształty, `EdgeSmooth` (`geometry_shapes_edgesmooth`) | 12 | 510 | 12/12 | 12/12 | 12/12 | 12/12 | 1 | 4 | 0 | 23 | 4155 |
| 6 | Wyjścia, I/O, `Crop`, `TableAdd` (`outputs_io_crop`) | 12 | 448 | 12/12 | 12/12 | 12/12 | 12/12 | 0 | 7 | 0 | 50 | 114 |
| 7 | Anizotropia jednoosiowa i kubiczna (`anisotropy`) | 11 | 502 | 11/11 | 11/11 | 11/11 | 11/11 | 9 | 5 | 4 | 26 | 83 |
| 8 | Rozszerzenia `ext_*` topologii i śledzenia (`extensions_ext`) | 11 | 366 | 11/11 | 11/11 | 11/11 | 11/11 | 2 | 2 | 0 | 66 | 47 |
| 9 | Okno przesuwne `Shift`, `Resize` (`moving_window_shift_resize`) | 11 | 361 | 11/11 | 11/11 | 11/11 | 11/11 | 4 | 0 | 0 | 529 | 22 |
| 10 | Regiony, ziarna Voronoi, niejednorodność (`regions_inhomogeneous`) | 11 | 375 | 11/11 | 11/11 | 11/11 | 11/11 | 2 | 1 | 0 | 34 | 28 |
| 11 | Standardowe problemy μMAG 4 i 5 (`standard_problems`) | 10 | 369 | 10/10 | 10/10 | 10/10 | 10/10 | 10 | 6 | 6 | 6 | 20 |
| 12 | Magnetostrykcja i siły MEL (`magnetoelastic_magnetostriction`) | 8 | 646 | 8/8 | 8/8 | 8/8 | 8/8 | 1 | 1 | 0 | 7 | 27 |
| 13 | Własne pola i wielkości (`custom_fields_quantities`) | 6 | 263 | 6/6 | 6/6 | 6/6 | 6/6 | 3 | 1 | 0 | 9 | 36 |
| 14 | Energie, Zeeman, tekstury (`energy_zeeman_textures`) | 6 | 250 | 6/6 | 6/6 | 6/6 | 6/6 | 2 | 6 | 2 | 0 | 147 |
| 15 | Testy składni i typów skryptowych (`script_language_unit`) | 6 | 133 | 6/6 | 6/6 | 6/6 | 6/6 | 0 | 5 | 0 | 3 | 16 |
| 16 | Moment spinowo-prądowy STT i pole Oersteda (`stt_oersted`) | 6 | 350 | 6/6 | 6/6 | 6/6 | 6/6 | 3 | 0 | 0 | 268 | 13 |
| 17 | Dynamika termiczna Langevina (`thermal_temperature`) | 5 | 190 | 5/5 | 5/5 | 5/5 | 5/5 | 5 | 4 | 4 | 6 | 1006 |
| 18 | Zamrożone spiny `FrozenSpins` (`frozen_spins`) | 2 | 54 | 2/2 | 2/2 | 2/2 | 2/2 | 2 | 0 | 0 | 2 | 5 |
| — | **RAZEM (`test/*.mx3`)** | **176** | **6652** | **176/176** | **176/176** | **176/176** | **176/176** | **82** | **71** | **31** | **1622** | **6003** |

---

## 4. Wyniki dla `bench.mx3`, 9 plików repozytorium Fullmag oraz 2 plików fork-only

| Zbiór | Plik | Linie | `parse` | `interp` | `AST` | `unknown==[]` | `runnable` | Symbole | `Unsup` | `Harness` | Uwagi |
|---|---|---:|:---:|:---:|:---:|:---:|:---:|---:|---:|---:|---|
| benchmark | `bench/bench.mx3` | 31 | OK | OK | OK | OK | `False` | 18 | 46 | 36 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `SetGridSize`, `Steps`, `m` |
| repo Fullmag | `apps/control-room/src/modules/start/model/__fixtures__/mx3/anisotropic_film.mx3` | 16 | OK | OK | OK | OK | `True` | 16 | 0 | 0 | pełna translacja bez utraty fizyki |
| repo Fullmag | `apps/control-room/src/modules/start/model/__fixtures__/mx3/spin_torque_sweep.mx3` | 22 | OK | OK | OK | OK | `True` | 18 | 1 | 0 | nieobsł.: `ext_makegrains` |
| repo Fullmag | `apps/control-room/src/modules/start/model/__fixtures__/mx3/standardproblem4.mx3` | 20 | OK | OK | OK | OK | `True` | 14 | 0 | 0 | pełna translacja bez utraty fizyki |
| repo Fullmag | `apps/control-room/src/modules/start/model/__fixtures__/mx3/uniform_relax.mx3` | 12 | OK | OK | OK | OK | `True` | 11 | 0 | 0 | pełna translacja bez utraty fizyki |
| repo Fullmag | `docs/diagnostics/viewport-2d-mumax3-parity-2026-10-28/mumax3-vortex-initial.mx3` | 11 | OK | OK | OK | OK | `False` | 13 | 2 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `snapshot`, `snapshotAs` |
| repo Fullmag | `tests/fem_fdm_mumax3_sinc_layer/mumax3_case.mx3` | 42 | OK | OK | OK | OK | `True` | 32 | 1 | 0 | nieobsł.: `TableSave` |
| repo Fullmag | `tests/fem_fdm_mumax3_sinc_layer/mumax3_demag_static_probe.mx3` | 14 | OK | OK | OK | OK | `False` | 11 | 1 | 0 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `TableSave` |
| repo Fullmag | `tests/fem_fdm_mumax3_sinc_layer/mumax3_relax_case.mx3` | 26 | OK | OK | OK | OK | `True` | 23 | 2 | 0 | nieobsł.: `TableSave` |
| repo Fullmag | `tests/standard_problems/transport/racetrack_m1_v1/mumax/common_limit.mx3` | 48 | OK | OK | OK | OK | `True` | 23 | 404 | 0 | nieobsł.: `B_ext.Add`, `TableAdd`, `TableSave` |
| fork `origin/master` | `abc_layers.mx3` | 49 | OK | OK | OK | OK | `False` | 22 | 3 | 18 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SetGridSize`, `ext_AutoAbsorbingBoundary`, `ext_AutoAbsorbingBoundaryAdvanced` |
| fork `origin/master` | `skyrmionposition.mx3` | 31 | OK | OK | OK | OK | `False` | 20 | 69 | 163 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SkyrmionReset`, `SkyrmionTrack`, `TableAdd`, `TableSave` |

---

## 5. Pełna tabela weryfikacyjna 176 plików `external_solvers/3/test/*.mx3`

| # | Plik | Kategoria | Linie | `parse` | `interp` | `AST` | `unknown==[]` | `runnable` | Symbole | `Unsup` | `Harness` | Uwagi |
|---:|---|---|---:|:---:|:---:|:---:|:---:|:---:|---:|---:|---:|---|
| 1 | `anisenergy.mx3` | `anisotropy` | 41 | OK | OK | OK | OK | `True` | 19 | 2 | 4 | nieobsł.: `alpha`, `m` |
| 2 | `anisenergy2.mx3` | `anisotropy` | 41 | OK | OK | OK | OK | `True` | 19 | 2 | 4 | nieobsł.: `alpha`, `m` |
| 3 | `anisenergyconservation.mx3` | `anisotropy` | 29 | OK | OK | OK | OK | `True` | 18 | 0 | 10 | pełna translacja bez utraty fizyki |
| 4 | `anisenergyconservation2.mx3` | `anisotropy` | 30 | OK | OK | OK | OK | `True` | 19 | 0 | 10 | pełna translacja bez utraty fizyki |
| 5 | `anisenergyconservation3.mx3` | `anisotropy` | 30 | OK | OK | OK | OK | `True` | 19 | 0 | 10 | pełna translacja bez utraty fizyki |
| 6 | `anisenergyconservation4.mx3` | `anisotropy` | 30 | OK | OK | OK | OK | `True` | 19 | 0 | 10 | pełna translacja bez utraty fizyki |
| 7 | `average.mx3` | `geometry_shapes_edgesmooth` | 68 | OK | OK | OK | OK | `False` | 15 | 0 | 28 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 8 | `axes.mx3` | `geometry_shapes_edgesmooth` | 36 | OK | OK | OK | OK | `False` | 12 | 1 | 0 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `snapshot` |
| 9 | `b_ext_add.mx3` | `stt_oersted` | 63 | OK | OK | OK | OK | `True` | 16 | 1 | 1 | nieobsł.: `Save` |
| 10 | `bubblepos.mx3` | `extensions_ext` | 39 | OK | OK | OK | OK | `True` | 23 | 2 | 4 | nieobsł.: `SetGridSize`, `m` |
| 11 | `bubbleshiftpos.mx3` | `extensions_ext` | 41 | OK | OK | OK | OK | `True` | 28 | 4 | 1 | nieobsł.: `ext_ScaleExchange`, `ext_centerbubble`, `ext_makegrains`, `j` |
| 12 | `bw_euler.mx3` | `solvers_integrators_stages` | 18 | OK | OK | OK | OK | `True` | 12 | 1 | 1 | nieobsł.: `SetSolver` |
| 13 | `cellindices.mx3` | `custom_fields_quantities` | 22 | OK | OK | OK | OK | `False` | 14 | 0 | 3 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 14 | `centerwall.mx3` | `moving_window_shift_resize` | 27 | OK | OK | OK | OK | `True` | 13 | 2 | 2 | nieobsł.: `ext_centerWall`, `ext_rmSurfaceCharge` |
| 15 | `centerwall_layer.mx3` | `moving_window_shift_resize` | 43 | OK | OK | OK | OK | `True` | 22 | 1 | 2 | nieobsł.: `ext_centerWallInLayer` |
| 16 | `centerwall_region.mx3` | `moving_window_shift_resize` | 44 | OK | OK | OK | OK | `True` | 22 | 1 | 2 | nieobsł.: `ext_centerWallInRegion` |
| 17 | `closure.mx3` | `script_language_unit` | 26 | OK | OK | OK | OK | `False` | 10 | 3 | 3 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Msat`, `Steps` |
| 18 | `comp.mx3` | `outputs_io_crop` | 34 | OK | OK | OK | OK | `False` | 18 | 0 | 6 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 19 | `conical.mx3` | `energy_zeeman_textures` | 53 | OK | OK | OK | OK | `False` | 9 | 0 | 6 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 20 | `coreposition.mx3` | `extensions_ext` | 31 | OK | OK | OK | OK | `False` | 11 | 2 | 6 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `TableAdd` |
| 21 | `crop.mx3` | `outputs_io_crop` | 53 | OK | OK | OK | OK | `False` | 16 | 3 | 15 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `TableAdd`, `TableSave` |
| 22 | `cubic_full.mx3` | `anisotropy` | 49 | OK | OK | OK | OK | `False` | 18 | 0 | 6 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 23 | `cubicanisotropy.mx3` | `anisotropy` | 54 | OK | OK | OK | OK | `True` | 20 | 4 | 5 | nieobsł.: `Save` |
| 24 | `custom_anisotropy.mx3` | `custom_fields_quantities` | 51 | OK | OK | OK | OK | `True` | 21 | 2 | 14 | nieobsł.: `AddEdensTerm`, `AddFieldTerm` |
| 25 | `custom_exchange.mx3` | `custom_fields_quantities` | 39 | OK | OK | OK | OK | `False` | 27 | 2 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `AddFieldTerm`, `addEdensTerm` |
| 26 | `custom_quantities.mx3` | `custom_fields_quantities` | 109 | OK | OK | OK | OK | `True` | 30 | 3 | 12 | nieobsł.: `AddEdensTerm`, `AddFieldTerm`, `m` |
| 27 | `custom_std4.mx3` | `custom_fields_quantities` | 27 | OK | OK | OK | OK | `True` | 19 | 1 | 2 | nieobsł.: `AddFieldTerm` |
| 28 | `demag2D.mx3` | `demag_pbc_openbc` | 28 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 29 | `demag2D_long.mx3` | `demag_pbc_openbc` | 25 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 30 | `demag2Dpbc.mx3` | `demag_pbc_openbc` | 26 | OK | OK | OK | OK | `False` | 9 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 31 | `demag2Dpbc2.mx3` | `demag_pbc_openbc` | 55 | OK | OK | OK | OK | `False` | 9 | 1 | 18 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SetGridSize` |
| 32 | `demag3Dfilm.mx3` | `demag_pbc_openbc` | 28 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 33 | `demagRegion.mx3` | `demag_pbc_openbc` | 37 | OK | OK | OK | OK | `False` | 12 | 2 | 10 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `DefRegion`, `SetRegion` |
| 34 | `demagSmall.mx3` | `demag_pbc_openbc` | 28 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 35 | `demagSmall3D.mx3` | `demag_pbc_openbc` | 28 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 36 | `demagcube.mx3` | `demag_pbc_openbc` | 29 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 37 | `demagodd.mx3` | `demag_pbc_openbc` | 28 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 38 | `demagrod.mx3` | `demag_pbc_openbc` | 25 | OK | OK | OK | OK | `False` | 8 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 39 | `demagrodpbc.mx3` | `demag_pbc_openbc` | 26 | OK | OK | OK | OK | `False` | 9 | 0 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 40 | `dindcoupling.mx3` | `dmi` | 29 | OK | OK | OK | OK | `False` | 10 | 1 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_ScaleDind` |
| 41 | `dmi.mx3` | `dmi` | 28 | OK | OK | OK | OK | `True` | 14 | 0 | 2 | pełna translacja bez utraty fizyki |
| 42 | `dmi3d.mx3` | `dmi` | 22 | OK | OK | OK | OK | `True` | 13 | 0 | 1 | pełna translacja bez utraty fizyki |
| 43 | `dmiY.mx3` | `dmi` | 24 | OK | OK | OK | OK | `True` | 15 | 0 | 2 | pełna translacja bez utraty fizyki |
| 44 | `dmibc.mx3` | `dmi` | 37 | OK | OK | OK | OK | `True` | 22 | 5 | 1 | nieobsł.: `TableAdd`, `alpha`, `ext_centerWall` |
| 45 | `dmibulksymm.mx3` | `dmi` | 48 | OK | OK | OK | OK | `True` | 11 | 5 | 10 | nieobsł.: `m` |
| 46 | `dmibulksymm1D.mx3` | `dmi` | 43 | OK | OK | OK | OK | `True` | 16 | 3 | 5 | nieobsł.: `SetGridSize`, `m` |
| 47 | `dmienergy-vardbulk.mx3` | `dmi` | 33 | OK | OK | OK | OK | `True` | 21 | 0 | 1 | pełna translacja bez utraty fizyki |
| 48 | `dmienergy-vardmi.mx3` | `dmi` | 44 | OK | OK | OK | OK | `True` | 22 | 0 | 5 | pełna translacja bez utraty fizyki |
| 49 | `dmienergy.mx3` | `dmi` | 33 | OK | OK | OK | OK | `True` | 15 | 0 | 5 | pełna translacja bez utraty fizyki |
| 50 | `dmiholes.mx3` | `dmi` | 38 | OK | OK | OK | OK | `True` | 24 | 5 | 1 | nieobsł.: `TableAdd`, `alpha`, `ext_centerWall` |
| 51 | `dmipbc.mx3` | `dmi` | 30 | OK | OK | OK | OK | `True` | 17 | 1 | 1 | nieobsł.: `alpha` |
| 52 | `edens.mx3` | `energy_zeeman_textures` | 46 | OK | OK | OK | OK | `True` | 31 | 0 | 5 | pełna translacja bez utraty fizyki |
| 53 | `edgeCarryShift.mx3` | `moving_window_shift_resize` | 30 | OK | OK | OK | OK | `False` | 19 | 5 | 9 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `shift`, `snapshot` |
| 54 | `energy.mx3` | `energy_zeeman_textures` | 56 | OK | OK | OK | OK | `True` | 21 | 0 | 5 | pełna translacja bez utraty fizyki |
| 55 | `euler.mx3` | `solvers_integrators_stages` | 26 | OK | OK | OK | OK | `True` | 13 | 1 | 1 | nieobsł.: `alpha` |
| 56 | `exchange.mx3` | `exchange` | 22 | OK | OK | OK | OK | `False` | 14 | 0 | 3 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 57 | `exchange3d.mx3` | `exchange` | 18 | OK | OK | OK | OK | `True` | 9 | 0 | 1 | pełna translacja bez utraty fizyki |
| 58 | `exchange3d_dmi.mx3` | `exchange` | 21 | OK | OK | OK | OK | `True` | 10 | 0 | 1 | pełna translacja bez utraty fizyki |
| 59 | `exchange3dlong.mx3` | `exchange` | 19 | OK | OK | OK | OK | `True` | 9 | 0 | 1 | pełna translacja bez utraty fizyki |
| 60 | `exchange_inhomo.mx3` | `exchange` | 52 | OK | OK | OK | OK | `False` | 11 | 0 | 2 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 61 | `exchcoupling.mx3` | `exchange` | 45 | OK | OK | OK | OK | `False` | 20 | 511 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `anisc1.SetRegion`, `anisc2.SetRegion`, `ext_makegrains` |
| 62 | `ext_AllRegionShapes.mx3` | `regions_inhomogeneous` | 53 | OK | OK | OK | OK | `False` | 14 | 1 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_makegrains` |
| 63 | `ext_GeometryEdge.mx3` | `geometry_shapes_edgesmooth` | 72 | OK | OK | OK | OK | `False` | 16 | 7 | 3362 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ExtGeomEdge`, `SetGridSize`, `ext_GeomEdge` |
| 64 | `ext_grainboundaries.mx3` | `regions_inhomogeneous` | 35 | OK | OK | OK | OK | `False` | 12 | 10 | 0 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_grainboundaries`, `ext_make3dgrains`, `snapshotas` |
| 65 | `fixedlayer.mx3` | `stt_oersted` | 85 | OK | OK | OK | OK | `False` | 27 | 256 | 5 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_makegrains`, `fixedlayer.SetRegion` |
| 66 | `for.mx3` | `script_language_unit` | 15 | OK | OK | OK | OK | `False` | 2 | 0 | 0 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 67 | `fprintln.mx3` | `outputs_io_crop` | 9 | OK | OK | OK | OK | `False` | 4 | 0 | 2 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 68 | `freelayerthickness.mx3` | `stt_oersted` | 44 | OK | OK | OK | OK | `False` | 15 | 1 | 2 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SetGridSize` |
| 69 | `frozenspins.mx3` | `frozen_spins` | 28 | OK | OK | OK | OK | `True` | 13 | 1 | 2 | nieobsł.: `alpha` |
| 70 | `frozenspins_region.mx3` | `frozen_spins` | 26 | OK | OK | OK | OK | `True` | 17 | 1 | 3 | nieobsł.: `alpha` |
| 71 | `functionfromfile.mx3` | `solvers_integrators_stages` | 66 | OK | OK | OK | OK | `True` | 13 | 4 | 27 | nieobsł.: `FunctionFromDatafile`, `m` |
| 72 | `gammaLL.mx3` | `solvers_integrators_stages` | 28 | OK | OK | OK | OK | `True` | 16 | 1 | 1 | nieobsł.: `gammall` |
| 73 | `geom2d.mx3` | `geometry_shapes_edgesmooth` | 21 | OK | OK | OK | OK | `False` | 8 | 0 | 4 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 74 | `hopfindex-hopfion.mx3` | `extensions_ext` | 15 | OK | OK | OK | OK | `False` | 9 | 0 | 4 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 75 | `hopfindex-uniform.mx3` | `extensions_ext` | 15 | OK | OK | OK | OK | `False` | 9 | 0 | 4 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 76 | `ifelse.mx3` | `script_language_unit` | 36 | OK | OK | OK | OK | `False` | 5 | 0 | 4 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 77 | `imageshape.mx3` | `geometry_shapes_edgesmooth` | 19 | OK | OK | OK | OK | `False` | 7 | 2 | 2 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ImageShape`, `snapshot` |
| 78 | `initgeomfromovf.mx3` | `geometry_shapes_edgesmooth` | 51 | OK | OK | OK | OK | `True` | 12 | 7 | 21 | nieobsł.: `Save`, `SetGridSize`, `Shift`, `ext_InitGeomFromOVF`, `snapshot` |
| 79 | `inregion.mx3` | `regions_inhomogeneous` | 16 | OK | OK | OK | OK | `False` | 7 | 0 | 2 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 80 | `interexchange.mx3` | `exchange` | 21 | OK | OK | OK | OK | `True` | 14 | 0 | 1 | pełna translacja bez utraty fizyki |
| 81 | `interexchange2.mx3` | `exchange` | 23 | OK | OK | OK | OK | `True` | 16 | 0 | 2 | pełna translacja bez utraty fizyki |
| 82 | `io.mx3` | `outputs_io_crop` | 94 | OK | OK | OK | OK | `False` | 31 | 39 | 15 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Save`, `Steps`, `TableAdd` |
| 83 | `isotropicEnergy.mx3` | `energy_zeeman_textures` | 45 | OK | OK | OK | OK | `False` | 14 | 0 | 126 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 84 | `line.mx3` | `geometry_shapes_edgesmooth` | 111 | OK | OK | OK | OK | `False` | 12 | 1 | 724 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `Line` |
| 85 | `loadfile.mx3` | `outputs_io_crop` | 68 | OK | OK | OK | OK | `False` | 9 | 0 | 37 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 86 | `magnetostriction.mx3` | `magnetoelastic_magnetostriction` | 28 | OK | OK | OK | OK | `True` | 13 | 1 | 0 | nieobsł.: `AddFieldTerm` |
| 87 | `make3dgrains.mx3` | `regions_inhomogeneous` | 33 | OK | OK | OK | OK | `False` | 17 | 2 | 0 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_ScaleExchange`, `ext_make3dgrains` |
| 88 | `make3dgrains_shape_edge.mx3` | `regions_inhomogeneous` | 32 | OK | OK | OK | OK | `False` | 16 | 1 | 3 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_make3Dgrains` |
| 89 | `maskedquantity.mx3` | `custom_fields_quantities` | 15 | OK | OK | OK | OK | `False` | 9 | 1 | 1 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `AddFieldTerm` |
| 90 | `maxangle.mx3` | `exchange` | 52 | OK | OK | OK | OK | `False` | 19 | 1 | 7 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SetGridSize` |
| 91 | `mel-field.mx3` | `magnetoelastic_magnetostriction` | 54 | OK | OK | OK | OK | `False` | 18 | 0 | 3 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 92 | `mel-force-dmxdx-dmydx.mx3` | `magnetoelastic_magnetostriction` | 94 | OK | OK | OK | OK | `False` | 20 | 1 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `m.SetArray` |
| 93 | `mel-force-dmxdx-dmzdx.mx3` | `magnetoelastic_magnetostriction` | 94 | OK | OK | OK | OK | `False` | 20 | 1 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `m.SetArray` |
| 94 | `mel-force-dmydy-dmxdy.mx3` | `magnetoelastic_magnetostriction` | 94 | OK | OK | OK | OK | `False` | 20 | 1 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `m.SetArray` |
| 95 | `mel-force-dmydy-dmzdy.mx3` | `magnetoelastic_magnetostriction` | 94 | OK | OK | OK | OK | `False` | 20 | 1 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `m.SetArray` |
| 96 | `mel-force-dmzdz-dmxdz.mx3` | `magnetoelastic_magnetostriction` | 94 | OK | OK | OK | OK | `False` | 20 | 1 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `m.SetArray` |
| 97 | `mel-force-dmzdz-dmydz.mx3` | `magnetoelastic_magnetostriction` | 94 | OK | OK | OK | OK | `False` | 20 | 1 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `m.SetArray` |
| 98 | `memleak.mx3` | `moving_window_shift_resize` | 20 | OK | OK | OK | OK | `False` | 7 | 31 | 0 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `SetGridSize`, `Steps` |
| 99 | `mfm.mx3` | `demag_pbc_openbc` | 21 | OK | OK | OK | OK | `False` | 13 | 0 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 100 | `mfm_sizes.mx3` | `demag_pbc_openbc` | 27 | OK | OK | OK | OK | `False` | 17 | 23 | 33 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SetGridSize`, `SnapshotAs` |
| 101 | `minimizer-stress.mx3` | `solvers_integrators_stages` | 16 | OK | OK | OK | OK | `True` | 11 | 0 | 0 | pełna translacja bez utraty fizyki |
| 102 | `minimizer.mx3` | `solvers_integrators_stages` | 22 | OK | OK | OK | OK | `True` | 11 | 0 | 3 | pełna translacja bez utraty fizyki |
| 103 | `msatzero.mx3` | `regions_inhomogeneous` | 23 | OK | OK | OK | OK | `True` | 12 | 1 | 2 | nieobsł.: `Msat.SetRegion` |
| 104 | `nodemagspins.mx3` | `demag_pbc_openbc` | 54 | OK | OK | OK | OK | `True` | 17 | 2 | 12 | nieobsł.: `nodemagspins.SetRegion` |
| 105 | `openbc.mx3` | `demag_pbc_openbc` | 104 | OK | OK | OK | OK | `True` | 24 | 2 | 4 | nieobsł.: `SetGridSize`, `m` |
| 106 | `outputformat.mx3` | `outputs_io_crop` | 29 | OK | OK | OK | OK | `False` | 16 | 1 | 5 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps` |
| 107 | `pbc1.mx3` | `exchange` | 34 | OK | OK | OK | OK | `True` | 14 | 1 | 2 | nieobsł.: `m` |
| 108 | `quantities.mx3` | `outputs_io_crop` | 28 | OK | OK | OK | OK | `False` | 13 | 0 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 109 | `redefregion.mx3` | `regions_inhomogeneous` | 64 | OK | OK | OK | OK | `False` | 12 | 13 | 10 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `RedefRegion`, `SetGridSize`, `SnapshotAs` |
| 110 | `regions.mx3` | `regions_inhomogeneous` | 29 | OK | OK | OK | OK | `False` | 11 | 1 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `regions.SetCell` |
| 111 | `regionsload.mx3` | `regions_inhomogeneous` | 24 | OK | OK | OK | OK | `False` | 11 | 1 | 2 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `regions.LoadFile` |
| 112 | `regression001.mx3` | `stt_oersted` | 97 | OK | OK | OK | OK | `True` | 27 | 2 | 1 | nieobsł.: `Save`, `TableAdd` |
| 113 | `regression002.mx3` | `regions_inhomogeneous` | 46 | OK | OK | OK | OK | `True` | 21 | 3 | 2 | nieobsł.: `RunWhile`, `alpha` |
| 114 | `regression003.mx3` | `regions_inhomogeneous` | 20 | OK | OK | OK | OK | `False` | 16 | 1 | 5 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_makegrains` |
| 115 | `regression006.mx3` | `exchange` | 38 | OK | OK | OK | OK | `True` | 19 | 6 | 1 | nieobsł.: `RunWhile`, `alpha`, `ext_ScaleExchange`, `ext_centerwall`, `ext_makegrains` (+1) |
| 116 | `regression007.mx3` | `stt_oersted` | 32 | OK | OK | OK | OK | `False` | 20 | 7 | 1 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `AutoSave`, `Msat.SetRegion`, `Steps`, `TableAdd`, `ext_centerwall` (+2) |
| 117 | `regression009.mx3` | `moving_window_shift_resize` | 20 | OK | OK | OK | OK | `False` | 10 | 4 | 0 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `SetGridSize`, `Steps`, `shift` |
| 118 | `regression010.mx3` | `moving_window_shift_resize` | 58 | OK | OK | OK | OK | `False` | 15 | 3 | 0 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `SetGridSize`, `Steps` |
| 119 | `regression011.mx3` | `script_language_unit` | 17 | OK | OK | OK | OK | `False` | 4 | 0 | 0 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 120 | `regression013.mx3` | `moving_window_shift_resize` | 32 | OK | OK | OK | OK | `False` | 20 | 320 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `shift` |
| 121 | `regression015.mx3` | `energy_zeeman_textures` | 18 | OK | OK | OK | OK | `False` | 9 | 0 | 1 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 122 | `regression016.mx3` | `outputs_io_crop` | 16 | OK | OK | OK | OK | `False` | 9 | 0 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 123 | `regression017.mx3` | `solvers_integrators_stages` | 19 | OK | OK | OK | OK | `True` | 11 | 1 | 0 | nieobsł.: `m` |
| 124 | `regression018.mx3` | `thermal_temperature` | 75 | OK | OK | OK | OK | `True` | 32 | 6 | 1001 | nieobsł.: `DefRegion`, `SetRegion`, `TableAdd`, `m.SetRegion` |
| 125 | `relax-stress.mx3` | `solvers_integrators_stages` | 14 | OK | OK | OK | OK | `True` | 8 | 0 | 0 | pełna translacja bez utraty fizyki |
| 126 | `repeat.mx3` | `geometry_shapes_edgesmooth` | 24 | OK | OK | OK | OK | `False` | 12 | 1 | 1 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps` |
| 127 | `resize.mx3` | `moving_window_shift_resize` | 27 | OK | OK | OK | OK | `True` | 12 | 2 | 3 | nieobsł.: `RunWhile`, `SetGridSize` |
| 128 | `rk4.mx3` | `solvers_integrators_stages` | 28 | OK | OK | OK | OK | `True` | 13 | 2 | 2 | nieobsł.: `alpha` |
| 129 | `rk4temperature.mx3` | `thermal_temperature` | 22 | OK | OK | OK | OK | `True` | 18 | 0 | 2 | pełna translacja bez utraty fizyki |
| 130 | `rk56.mx3` | `solvers_integrators_stages` | 28 | OK | OK | OK | OK | `True` | 13 | 3 | 2 | nieobsł.: `SetSolver`, `alpha` |
| 131 | `rkky.mx3` | `exchange` | 31 | OK | OK | OK | OK | `False` | 12 | 0 | 2 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 132 | `rmsurfacecharge.mx3` | `demag_pbc_openbc` | 14 | OK | OK | OK | OK | `True` | 10 | 1 | 1 | nieobsł.: `ext_rmsurfacecharge` |
| 133 | `roughness.mx3` | `geometry_shapes_edgesmooth` | 14 | OK | OK | OK | OK | `False` | 7 | 1 | 1 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `GrainRoughness` |
| 134 | `runningaverage.mx3` | `thermal_temperature` | 59 | OK | OK | OK | OK | `True` | 22 | 0 | 1 | pełna translacja bez utraty fizyki |
| 135 | `runwhile.mx3` | `solvers_integrators_stages` | 24 | OK | OK | OK | OK | `False` | 14 | 2 | 1 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `RunWhile` |
| 136 | `savefile.mx3` | `outputs_io_crop` | 63 | OK | OK | OK | OK | `False` | 18 | 0 | 21 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 137 | `shiftgeom.mx3` | `moving_window_shift_resize` | 27 | OK | OK | OK | OK | `False` | 17 | 101 | 1 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_centerwall`, `shift` |
| 138 | `shiftgrains.mx3` | `moving_window_shift_resize` | 33 | OK | OK | OK | OK | `False` | 14 | 59 | 2 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `ext_centerwall`, `ext_makegrains`, `ext_rmsurfacecharge`, `shift` |
| 139 | `slice.mx3` | `script_language_unit` | 19 | OK | OK | OK | OK | `False` | 5 | 0 | 5 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 140 | `smoothdemag.mx3` | `geometry_shapes_edgesmooth` | 32 | OK | OK | OK | OK | `False` | 13 | 0 | 6 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 141 | `smoothgeom.mx3` | `geometry_shapes_edgesmooth` | 20 | OK | OK | OK | OK | `False` | 8 | 0 | 2 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 142 | `snapshot.mx3` | `outputs_io_crop` | 17 | OK | OK | OK | OK | `False` | 8 | 3 | 0 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `snapshot` |
| 143 | `sp4_angles.mx3` | `outputs_io_crop` | 23 | OK | OK | OK | OK | `False` | 9 | 0 | 8 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 144 | `standardproblem4-3d-minimize.mx3` | `standard_problems` | 19 | OK | OK | OK | OK | `True` | 9 | 0 | 1 | pełna translacja bez utraty fizyki |
| 145 | `standardproblem4-3d.mx3` | `standard_problems` | 24 | OK | OK | OK | OK | `True` | 12 | 1 | 2 | nieobsł.: `alpha` |
| 146 | `standardproblem4.mx3` | `standard_problems` | 31 | OK | OK | OK | OK | `True` | 17 | 0 | 2 | pełna translacja bez utraty fizyki |
| 147 | `standardproblem4_rk56.mx3` | `standard_problems` | 34 | OK | OK | OK | OK | `True` | 18 | 1 | 2 | nieobsł.: `SetSolver` |
| 148 | `standardproblem4b.mx3` | `standard_problems` | 25 | OK | OK | OK | OK | `True` | 12 | 0 | 2 | pełna translacja bez utraty fizyki |
| 149 | `standardproblem5.mx3` | `standard_problems` | 26 | OK | OK | OK | OK | `True` | 14 | 1 | 3 | nieobsł.: `j` |
| 150 | `standardproblem5a.mx3` | `standard_problems` | 59 | OK | OK | OK | OK | `True` | 23 | 3 | 4 | nieobsł.: `Save`, `alpha` |
| 151 | `std5b.mx3` | `standard_problems` | 71 | OK | OK | OK | OK | `True` | 27 | 0 | 2 | pełna translacja bez utraty fizyki |
| 152 | `std5c.mx3` | `standard_problems` | 40 | OK | OK | OK | OK | `True` | 19 | 0 | 1 | pełna translacja bez utraty fizyki |
| 153 | `std5c3d.mx3` | `standard_problems` | 40 | OK | OK | OK | OK | `True` | 19 | 0 | 1 | pełna translacja bez utraty fizyki |
| 154 | `steppercache.mx3` | `solvers_integrators_stages` | 27 | OK | OK | OK | OK | `True` | 13 | 1 | 1 | nieobsł.: `m` |
| 155 | `table.mx3` | `outputs_io_crop` | 14 | OK | OK | OK | OK | `False` | 3 | 4 | 0 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `TableAddVar`, `TableSave` |
| 156 | `tempminimize.mx3` | `thermal_temperature` | 17 | OK | OK | OK | OK | `True` | 10 | 0 | 1 | pełna translacja bez utraty fizyki |
| 157 | `temprelax.mx3` | `thermal_temperature` | 17 | OK | OK | OK | OK | `True` | 10 | 0 | 1 | pełna translacja bez utraty fizyki |
| 158 | `timedep.mx3` | `solvers_integrators_stages` | 22 | OK | OK | OK | OK | `True` | 15 | 2 | 1 | nieobsł.: `Ku1`, `TableAdd` |
| 159 | `timedep3.mx3` | `solvers_integrators_stages` | 23 | OK | OK | OK | OK | `True` | 17 | 1 | 1 | nieobsł.: `TableAdd` |
| 160 | `timedep3Region.mx3` | `solvers_integrators_stages` | 25 | OK | OK | OK | OK | `True` | 19 | 0 | 1 | pełna translacja bez utraty fizyki |
| 161 | `timedepRegion.mx3` | `solvers_integrators_stages` | 24 | OK | OK | OK | OK | `True` | 17 | 1 | 3 | nieobsł.: `ku1.SetRegion` |
| 162 | `timedepRegion2.mx3` | `solvers_integrators_stages` | 25 | OK | OK | OK | OK | `True` | 17 | 1 | 1 | nieobsł.: `ku1.SetRegion` |
| 163 | `topologicalcharge-skyrmion.mx3` | `extensions_ext` | 32 | OK | OK | OK | OK | `False` | 13 | 7 | 4 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `m` |
| 164 | `topologicalcharge-uniform.mx3` | `extensions_ext` | 49 | OK | OK | OK | OK | `False` | 14 | 15 | 6 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `ku1`, `m` |
| 165 | `topologicalcharge-vortex.mx3` | `extensions_ext` | 30 | OK | OK | OK | OK | `False` | 10 | 7 | 4 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `m` |
| 166 | `topologicalchargelattice-skyrmion.mx3` | `extensions_ext` | 33 | OK | OK | OK | OK | `False` | 13 | 7 | 4 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `m` |
| 167 | `topologicalchargelattice-uniform.mx3` | `extensions_ext` | 50 | OK | OK | OK | OK | `False` | 14 | 15 | 6 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `ku1`, `m` |
| 168 | `topologicalchargelattice-vortex.mx3` | `extensions_ext` | 31 | OK | OK | OK | OK | `False` | 10 | 7 | 4 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps`, `m` |
| 169 | `uniaxial_full.mx3` | `anisotropy` | 46 | OK | OK | OK | OK | `False` | 17 | 1 | 4 | blokada: `no runnable Relax(), Minimize(), Run(), or Steps(FixDt>0) solver stage emitted`; nieobsł.: `Steps` |
| 170 | `uniaxialanisotropy-minimize.mx3` | `anisotropy` | 76 | OK | OK | OK | OK | `True` | 18 | 9 | 10 | nieobsł.: `Save`, `ku1`, `m` |
| 171 | `uniaxialanisotropy.mx3` | `anisotropy` | 76 | OK | OK | OK | OK | `True` | 18 | 8 | 10 | nieobsł.: `Save`, `ku1` |
| 172 | `vector.mx3` | `script_language_unit` | 20 | OK | OK | OK | OK | `False` | 4 | 0 | 4 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 173 | `voxelshape.mx3` | `geometry_shapes_edgesmooth` | 42 | OK | OK | OK | OK | `False` | 13 | 3 | 4 | blokada: `missing positive saturation magnetization Msat; no Relax(), Minimize(), Run(), or Steps() solver stage`; nieobsł.: `SetGridSize`, `VoxelShape`, `m.SetInShape` |
| 174 | `wallclocktime.mx3` | `solvers_integrators_stages` | 32 | OK | OK | OK | OK | `True` | 20 | 2 | 10 | nieobsł.: `m` |
| 175 | `zeemanenergy.mx3` | `energy_zeeman_textures` | 32 | OK | OK | OK | OK | `False` | 10 | 0 | 4 | blokada: `no Relax(), Minimize(), Run(), or Steps() solver stage` |
| 176 | `zhangliPBC.mx3` | `stt_oersted` | 29 | OK | OK | OK | OK | `True` | 17 | 1 | 3 | nieobsł.: `alpha` |

---

## 6. Audyt inżynierski (`google-eng-review-practices`) w `$STAGE`

### 6.1 Zakres przeglądu i metryki plików

- Cały pakiet `packages/fullmag-py/src/fullmag/importers/` liczy **17** plików w `mx3/` (**8891** linii; maks. `interpreter_ops.py`: **939** linii `<= 1000`) oraz `importers/__init__.py` (**1** linia), z `0` komentarzy `TODO`/`FIXME`/`XXX` i `0` importów zewnętrznych (`stdlib`-only).
- Zestaw testów (`packages/fullmag-py/tests/test_mx3_*.py`) liczy **4** pliki (**1990** linii), a `helper.py` **774** linie (`translate-mx3` ładowany leniwie wewnątrz `main()`).
- Submoduł `external_solvers/3` pozostaje całkowicie czysty (`git status --short` pusty).

### 6.2 Znaleziska przeglądu i weryfikacja poprawek (#19-#26)

- **Blocker (środowisko runtime — poza zakresem `stdlib`):** Weryfikacja obniżania wygenerowanych skryptów do `ProblemIR` poprzez `python3 -m fullmag.runtime.helper export-run-config --skip-geometry-assets` pozostaje **`NOT VERIFIED`** na hoście (`Python 3.10.12` bez `numpy`/`zarr`/`h5py`; ponadto import `fullmag/__init__.py` wymaga `numpy`). W zakresie statyczno-symbolicznej translacji `.mx3 -> fullmag Python DSL` oraz spójności specyfikacji brak blokerów.
- **Required — 0 otwartych uwag po poprawkach (`Resolved`):**
  - *Zsynchronizowano kontrakt i rejestr (`0/423` rozbieżności):* `@mx3-frontend-dev` (#24) i `@spec-author` (#26) uzgodnili `registry.py` (`exact=131, harness=43, partial=68, unsupported=181`) z `docs/specs/mumax3-mx3-interpretation-contract.md` (`drifts=[]`, potwierdzone testem `test_contract_doc_matches_registry_423`).
  - *Modułowy podział plików `<= 1000` linii + `importers/__init__.py`:* `@mx3-engine-dev` (#25) podzielił `values.py`, `interpreter.py` i `emitter.py` na spójne moduły (`time_expr.py` 520L, `shapes.py` 270L, `values.py` 688L, `interpreter_state.py` 467L, `interpreter_ops.py` 939L, `interpreter.py` 896L, `emitter_shapes.py` 646L, `emitter_drives.py` 597L, `emitter.py` 660L) oraz dodał `importers/__init__.py` (1L), potwierdzone testem `test_importers_mx3_file_line_limit`.
  - *Naprawiono Nit w `test_mx3_registry.py`:* `test_cross_check_against_inventory_json_if_present` (L165-167) używa jawnego `self.skipTest(...)` zamiast cichego `return`, gdy zewnętrzny plik scratch nie jest dostępny w piaskownicy.
- **Suggestion (nieblokujące ulepszenia na kolejne iteracje):**
  - *Deduplikacja powielonych wpisów `unsupported` w pętlach (`exchcoupling.mx3`: 511, `common_limit.mx3`: 404, `regression013.mx3`: 320, `fixedlayer.mx3`: 256, `shiftgeom.mx3`: 101, `bench.mx3`: 46):* Grupowanie identycznych `(symbol, reason)` z licznikiem powtórzeń poprawiłoby czytelność JSON.
  - *Zaślepki regionów po odrzuceniu `ext_makegrains` (`ext_AllRegionShapes.mx3`):* Wykrywanie niezdefiniowanych regionów z nieobsłużonego generatora ziaren zapobiegłoby emisji 127 zaślepek `reg_0..reg_126` o kształcie całego uniwersum `Box(...)`.
  - *Bezpośrednia obsługa `ArchWaveguide`, `SinWaveguide` i `RTriangle` (`fm.PolygonPrism`):* Wszystkie trzy mają reprezentacje w `fullmag.model.geometry`, więc w przyszłości mogą przejść z `unsupported` na bezpośrednie mapowanie.
  - *Dalsza dekompozycja długich metod wewnątrz modułów `<= 1000`L (opcjonalnie):* `emit_fullmag_script` (`emitter.py` 541L) i `_dispatch_concrete_engine_call` (`interpreter_ops.py` 420L) mieszczą się w limicie pliku, ale zyskałyby na podziale na mniejsze funkcje pomocnicze.
- **FYI — Ścieżka uruchomienia `helper.py translate-mx3` poza kontenerem:** Wywołanie `python3 -m mx3 ...` działa bez `numpy` (`importers/mx3/` jest w 100% `stdlib`), natomiast `python3 -m fullmag.runtime.helper translate-mx3` importuje najpierw pakiet nadrzędny `fullmag/__init__.py`, który wymaga `numpy` (poprawne dla docelowego kontenera `backend`, lecz uniemożliwia uruchomienie samego `helper.py` na gołym hoście).
