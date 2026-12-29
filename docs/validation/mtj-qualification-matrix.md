# Macierz kwalifikacji `mtj.v1` (INL `VPW34-TJ8562` B1–B6 + M1–M3.4)

- Status fizyczny (M1–M3.3, 11/12 cech `mtj.*`): `QUALIFIED` (`33/33` wymaganych `MTJ-Q-*` case IDs zaliczonych na clean tree `c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1`; dla M3.4 UI zrealizowano API v2 + 4-warstwowy parytet + 6 pakietów Vitest, natomiast live headless Chromium `smoke:mtj-authoring-ui` w CI pozostaje otwarty do Etapu 2)
- Ostatnia aktualizacja: 2026-12-08
- Kontrakty fizyki: `docs/physics/1010-mtj-multilayer-stack-interlayer-exchange-and-exchange-bias.md`, `1020`, `1030`, `1040`, `1050-inl-vpw34-tj8562-vortex-mtj-validation-suite.md`
- Normatywny zakres: `docs/validation/mtj-v1-scope.yaml` (`fullmag.mtj.scope.v1`)
- Clean source baseline: commit `c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1`, tree `c45d41e25aca74bde3d3b09574c83308686c2581`, `source_snapshot_id = sha256:f02c09909d69cea9aa12652473dfaffeab9b5694b832ffafb8c2a1bb56d75ce5`, `canonical_source_snapshot_sha256 = 82d75c643fbfbe6f58c634268756571d30d2c8f5b1bd4e685af193b30e9b5213`
- Archiwum dowodów na hoście: `/home/kkingstoun/git/storage/results/mtj-qualification-v1/c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1/`
- Niezmienny ledger dowodowy: `evidence-ledger.jsonl` (`SHA-256 = 971ed7679046186f75b807a795471cb44465d421e686511d4639f05dcb4d460f`)
- Zasada: obecność źródła, wykonanie i kwalifikacja produkcyjna są odrębnymi osiami (`FULLMAG_REQUIRE_CUDA_TESTS=1`, `fallback_count=0`, `tests_ignored=0`)

## Constant IEC with an optional nonmagnetic volume

[Scoped A/B verification](rkky/README.md) covers the explicit bilinear alias,
bilinear and biquadratic surface energy, nonmagnetic conductor geometry and
the existing B1 regressions. Use `just verify-rkky-ab <full-commit>` in a
managed GPU worktree. This development check neither replaces nor updates
the MTJ release ledger. The [original audit and analytic references](Fullmag-RKKY.md)
retain their original revision.

## Zależność sprzężenia od grubości Ru

[Etap C](rkky/README.md) obejmuje jednorodną grubość Ru i statyczną
[mapę lokalną C03](rkky/README.md#etap-c03-lokalna-grubość-ru).
Polecenie `just verify-rkky-c03 <full-commit>` sprawdza FDM i FEM
na CPU i GPU w FP64. Obejmuje przeciwne lokalne momenty, energię,
regresje A/B i prawo jednorodne. Osobne skrypty CLI porównują pełne
wektory i częstotliwości. Zobacz [macierz C03](rkky/Macierz-C03.csv).

[Etap C04](rkky/README.md#etap-c04-walidacja-na-odłożonych-grubościach)
sprawdza bloki grubości z trzech serii. Porównuje obie gałęzie pętli z historią
pola i dwa mody Py/Ru/Py z odczytami doświadczalnymi. Protokół v2 obejmuje
kontrolę stabilności kątowej, rozdzielczości w z i odpowiedzi LLG w dwóch
oknach czasowych. [Wyniki przeglądu](rkky/README.md#weryfikacja-uwag-z-przeglądu-rkky)
opisują ograniczenia m.in. dla Tet4, transportu i mechaniki wielowarstwowej.
Polecenie `just verify-rkky-c04 <full-commit>` uruchamia również regresje
A–C03. [Macierz C04](rkky/c04/matrix.csv) rozdziela błędy względem pomiaru
i różnice CPU–GPU. [Ocena materiałowa](rkky/c04/results.json) pozostaje
`not_qualified`. Statusy wydawnicze w poniższej macierzy pozostają bez zmian.

## Statusy

| Oś | Dozwolone wartości | Znaczenie |
|---|---|---|
| `scope_status` | `REQUIRED`, `OUT_OF_SCOPE` | Decyzja produktowa z normatywnego scope ledgeru `mtj-v1-scope.yaml` |
| `implementation_status` | `NOT_IMPLEMENTED`, `SOURCE_CONFIRMED`, `RUNTIME_CONFIRMED` | Stan kodu i wykonania; nie jest kwalifikacją release |
| `qualification_status` | `UNQUALIFIED`, `BLOCKED`, `QUALIFIED` | `QUALIFIED` wymaga ważnego immutable receiptu |
| `gate_result` | `PASS`, `FAIL`, `SKIP`, `NOT_RUN` | Wynik dokładnie nazwanej bramki |

Pełna kwalifikacja MTJ v1 została zweryfikowana kryptograficznie na czystym drzewie
`c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1` (`git_dirty = false`, `25` niezmiennych
receiptów `fullmag.mtj_qualification.v1`, łączna liczba zaliczonych asercji w podsumowaniach
`125` — w tym `22/22` natywne pakiety `--release --features cuda,fem-gpu` obejmujące `85`
unikalnych testów integracyjnych Rust oraz podprocesy izolacji GPU, `0` failed, `0` ignored,
`0` fallbacków; `just verify-mtj-qualification` → `PASS: MTJ production qualification receipts are complete (25 receipts, 33/33 required case IDs, 125 checks passed)`).

> Uwaga identyfikowalności skryptu: na czystym commicie `c3c8642eb` wykonano najpierw
> komplet `22/22` fizycznych pakietów `mtj_*.rs`, a następnie na tym samym czystym drzewie
> `c3c8642eb` dogenerowano 3 receipty M3.4 używając pełnej ścieżki filtra
> `router_v2::tests::status_payload_remains_thin_even_with_large_field_buffers --exact`;
> odpowiadającą poprawkę filtra w `scripts/run_mtj_qualification.py` zapisano w commicie
> dokumentacyjnym bez jakichkolwiek zmian w kodzie solverów, API, Pythona ani UI.

## Środowisko wykonania i sprzęt (clean tree `c3c8642eb`)

| Parametr | Wartość |
|---|---|
| GPU | `NVIDIA GeForce RTX 3080` (`sm_86`, PCI `00000000:09:00.0`, UUID `GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f`) |
| Sterownik NVIDIA | `560.94` |
| CPU | `AMD Ryzen Threadripper 1920X 12-Core Processor` |
| Obraz kontenera Docker | `sha256:d576940566f5a2eaa16a251b511ef77f9aaafaf9edccbebd6ed0bbbebb0205c8` |
| Manifest buildu (`/opt/fullmag/package/backend-build-receipt.json`) | `sha256:79050f923b70a5e9ada1f8e5720222076c3f993c8a5fe4d1d4ab096411e0ee99` |
| Egzekwowanie GPU | `FULLMAG_REQUIRE_CUDA_TESTS=1`, `CUDA_VISIBLE_DEVICES=0` (`require_cuda_enforced=true`) |

## Główna macierz lane MTJ v1

| Lane | `scope_status` | `implementation_status` | `qualification_status` | `gate_result` | Stan dowodu (`c3c8642eb`) |
|---|---|---|---|---|---|
| FDM CPU/reference FP64 multilayer (`M1`, `M3.1`, `M3.2`, `M3.3`) | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Variable-$dz$ multilayer B1–B4, B6, 3D FVM Robin + BDR + DAE (`4T`/`2T+FL`/`series_rectenna`), Tier-2 Valet–Fert, `Voronoi`/`Sampled`, moving-aperture $E_{\mathrm{core}}$ ($r_{\mathrm{ap}}=16\;\mathrm{nm}$), i termiczny Brown sLLG Heun (Boltzmann FDT, `300 K` B5). |
| FDM GPU CUDA FP64 multilayer (`M1`, `M3.1`, `M3.2`, `M3.3`) | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | Device-resident CUDA FP64 (`RTX 3080`) dla M1 B1–B6 (`0` warm H2D/D2H), Tier-2 Valet–Fert `cuDSS`, `Voronoi`/`Sampled`, oraz Philox+SplitMix64 termiczny sLLG z zero fallbacku (`FULLMAG_REQUIRE_CUDA_TESTS=1`). |
| FEM CPU MFEM/Swept-Prism FP64 (`M2`, `M3.1`, `M3.2`, `M3.3`) | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | `mixed_certificate_v3` (walec + stożek `Cone`), RKKY/EB/iPMA/VCMA, `Full2x2` mody własne, broken-$H^1$ Robin (`2A`), wolumetryczna referencja `2B`, `SolvedAntennaDrive` (`0950`), Tier-2 Valet–Fert, `Voronoi`, oraz termiczny sLLG `mt19937_64` DG0. |
| FEM GPU CUDA MFEM/`cuDSS` FP64 (`M2`, `M3.1`, `M3.2`, `M3.3`) | `REQUIRED` | `RUNTIME_CONFIRMED` | `QUALIFIED` | `PASS` | `RTX 3080` `--release`: `cuda_fem_b1` (`0` warm H2D/D2H), `cuDSS` Hermitian/general eigenmodes + `fullmag-bin`, `BrokenH1Robin` + `MtjCircuitGpuBridge` + split-interface demag (`2E` B2/B4/B6), `2A↔2B`, `SolvedAntennaDrive`, Tier-2 `cuDSS`, `Voronoi`, oraz `CAP-THERM-GPU-001` sLLG `300 K`. |
| Control Room API v2 + Parity + UI (`M3.4`) | `REQUIRED` | `RUNTIME_CONFIRMED` | `UNQUALIFIED` (brak live browser smoke CI) | `PASS` (kontrakty + 4L parity + Vitest) | `MTJ-EV-M3-4-API-V2` (5/5), `MTJ-EV-M3-4-AUTHORING-PARITY` (4/4 warstwy bez pominięć, 5 sprawdzeń), `MTJ-EV-M3-4-CONTROL-ROOM-UI` (22/22 w 6 plikach Vitest). Live headless Chromium `smoke:mtj-authoring-ui` w CI domykany w Etapie 2. |

## Zestawienie 25 kryptograficznych receiptów (`c3c8642eb27c4ca3cfc7e0bf9094ce562afbe9e1`, `33/33` IDs)

| Evidence ID | Milestone / Backend | Execution | Checks | Pokryte `MTJ-Q-*` IDs | `receipt_sha256` |
|---|---|---|---:|---|---|
| `MTJ-EV-M1-1-SAF-B1` | M1.1 / `fdm` | `cpu+gpu` | 5 | `MTJ-Q-M1-B1-SAF-FDM-CPU`, `MTJ-Q-M1-B1-SAF-FDM-CUDA`, `MTJ-Q-M1-INTERFACES-FAIL-CLOSED`, `MTJ-Q-OOS-GRANULAR-AF-FAIL-CLOSED` | `460673a4f0be53dc330d8edc18bd7cdfc8f3e58cf6c7855ed15b4ed608851246` |
| `MTJ-EV-M1-2-TRANSPORT-CIRCUIT` | M1.2 / `fdm` | `cpu+gpu` | 6 | `MTJ-Q-M1-TRANSPORT-CIRCUIT-FDM-CPU`, `MTJ-Q-M1-TRANSPORT-CIRCUIT-FDM-CUDA`, `MTJ-Q-OOS-FIELD-LINE-ARRAY-FAIL-CLOSED` | `496c08e0c432efb8963a64204caf1b595a247513d578668fd165aa29bc6971a6` |
| `MTJ-EV-M1-2-B2-RH` | M1.2 / `fdm` | `cpu+gpu` | 2 | `MTJ-Q-M1-B2-RH-HYSTERESIS-FDM` | `5aa607329ff5511a34b192d129128f7b45701b6a5d65dd11709e240a3682e6d7` |
| `MTJ-EV-M1-2-B3-MODES` | M1.2 / `fdm` | `cpu+gpu` | 3 | `MTJ-Q-M1-B3-MODES-FFT-FDM` | `7c278c1a8979a3f6001e23da822e061b7a6cb2ea538268115f8a118c3181c242` |
| `MTJ-EV-M1-2-B4-CHIRALITY` | M1.2 / `fdm` | `cpu+gpu` | 3 | `MTJ-Q-M1-B4-CHIRALITY-OFT-FDM` | `a349c46ebe2b5b91ecfd944ea0af06c31da6d7346c9d0dd8d3f102a5bee00bac` |
| `MTJ-EV-M1-2-B6-IV-RECTENNA` | M1.2 / `fdm` | `cpu+gpu` | 4 | `MTJ-Q-M1-B6-IV-RECTENNA-FDM` | `8a97fe338e060a91b4d1fb2b2da79770f2479d41fcfa96272634aa7609642d36` |
| `MTJ-EV-M2-1-B1-FEM-SAF` | M2.1 / `fem` | `cpu+gpu` | 4 | `MTJ-Q-M2-B1-SAF-FEM-CPU-GPU` | `5524702e4a58c484f7931991083efbd1c7dc5dc3659d47bf14d97ce53a0bd7b5` |
| `MTJ-EV-M2-1-B3-FEM-EIGEN` | M2.1 / `fem` | `cpu+gpu` | 10 | `MTJ-Q-M2-B3-EIGEN-FEM-CPU-GPU` | `f3a2874876fb0bf4acd62bd30e137d5dda75d4450777a493637e326564d65fd9` |
| `MTJ-EV-M2-2A-TUNNEL-ORACLE` | M2.2a / `fem` | `cpu` | 3 | `MTJ-Q-M2-TUNNEL-ORACLE-FEM` | `cd021a8ce3e0b84b781180a4a31ebe2763ba6bf0a83a6ab0856725c2097d854f` |
| `MTJ-EV-M2-2C-INTERFACE-STT` | M2.2c / `fem` | `cpu` | 4 | `MTJ-Q-M2-INTERFACE-STT-FEM-CPU` | `edeaf0892bba1a6206d5de400b9ab336a0ca5fb22c0d0cb37da168c42ffee376` |
| `MTJ-EV-M2-2D-CIRCUIT-OERSTED` | M2.2d / `fem` | `cpu` | 4 | `MTJ-Q-M2-CIRCUIT-OERSTED-FEM-CPU` | `2b0af6b5e37663dc8464f7bf0eaf542606ce1d924e48b650a82ace24bf7c56c6` |
| `MTJ-EV-M2-2D2-DEMAG-SWEEPS` | M2.2d2 / `fem` | `cpu` | 7 | `MTJ-Q-M2-DEMAG-SWEEPS-FEM-CPU`, `MTJ-Q-M2-OBS-SWEEPS-FEM-CPU` | `8c3c6379c9c2735daf3fbf7583f2b9ae3f0099d9ccdcb054e0dbf30b236eeaee` |
| `MTJ-EV-M2-2E-FEM-GPU-PARITY` | M2.2e / `fem` | `cpu+gpu` | 6 | `MTJ-Q-M2-FEM-GPU-PARITY-B2-B4-B6`, `MTJ-Q-M2-OBS-SWEEPS-FEM-GPU`, `MTJ-Q-OOS-FP32-FAIL-CLOSED` | `a3a0a212ee263dc582f2ccf623b8a8019fcf376faae476bdcb2da358bd26412d` |
| `MTJ-EV-M3-1A-SOLVED-ANTENNA` | M3.1 / `fdm+fem` | `cpu+gpu` | 5 | `MTJ-Q-M3-1-SOLVED-ANTENNA-CIRCUIT-CPU-GPU` | `cb407127f9d7ed31a82c838b7bff1d294dbb77f1f1903b9a5fd2cf0462540fdf` |
| `MTJ-EV-M3-1B-VOLUMETRIC-2B` | M3.1 / `fem` | `cpu+gpu` | 4 | `MTJ-Q-M3-1-VOLUMETRIC-2B-FEM-CPU-GPU` | `911d5a1448527cf92e379b096ea81e1077613e68fc1c914aba74ab02e991c284` |
| `MTJ-EV-M3-1C-VALET-FERT-FEM` | M3.1 / `fem` | `cpu+gpu` | 4 | `MTJ-Q-M3-1-TIER2-VALET-FERT-FEM-CPU-GPU` | `7a3cc9baf0e392dbaa4f80dba4803980d12e88d08a27718ddd2fb383e87e0ebd` |
| `MTJ-EV-M3-1D-MULTILAYER-FDM` | M3.1 / `fdm+fem` | `cpu+gpu` | 4 | `MTJ-Q-M3-1-TIER2-VALET-FERT-FDM-CPU-GPU-CROSS` | `e729d7dbcfad04f2d86951c1b8c0213d95db80b4c8bc3bd4fa9bd3f236e0399c` |
| `MTJ-EV-M3-2A-VORONOI-FEM` | M3.2 / `fem` | `cpu+gpu` | 2 | `MTJ-Q-M3-2-VORONOI-FEM-CPU-GPU` | `e06e3e4c5ef26728de6489413b84b26c789423ca8686a988d3d49021047e77d5` |
| `MTJ-EV-M3-2B-VORONOI-FDM` | M3.2 / `fdm` | `cpu+gpu` | 3 | `MTJ-Q-M3-2-VORONOI-FDM-CPU-GPU` | `87bb029de1725181d2f7031ef9ad367b3f4ce1a2056753b0fa14c0404ea0266b` |
| `MTJ-EV-M3-2C-B5-VORTEX-ENERGY` | M3.2 / `fdm+fem` | `cpu+gpu` | 4 | `MTJ-Q-M3-2-B5-VORONOI-VORTEX-ENERGY-4LANE` | `22b7f0cccbcdd3a3ba0cd9f84a32192f5c148c023b0b70959530730814869fdd` |
| `MTJ-EV-M3-3B-FDM-THERMAL` | M3.3 / `fdm` | `cpu+gpu` | 3 | `MTJ-Q-M3-3-MULTILAYER-FDM-THERMAL-CPU-GPU` | `6571458c3c9d0b240f3308a46a1aed948807d77f18c9e1ea6728ce475d8ba3b8` |
| `MTJ-EV-M3-3C-FOUR-LANE-THERMAL` | M3.3 / `fdm+fem` | `cpu+gpu` | 3 | `MTJ-Q-M3-3-FOUR-LANE-THERMAL-FDT-B5-300K` | `e73ed62c432e816127e8aa6b263d1a65872f709e61cc0e3a418cfc3dd519811c` |
| `MTJ-EV-M3-4-API-V2` | M3.4 / `api_v2` | `cpu` | 5 | `MTJ-Q-M3-4-CONTROL-ROOM-API-V2` | `52ebcf7d656f2c90fbd755c508366b355bc0c8a83114b6ff4ec0e3559a3284c7` |
| `MTJ-EV-M3-4-AUTHORING-PARITY` | M3.4 / `python+rust+ui` | `cpu` | 5 | `MTJ-Q-M3-4-AUTHORING-PARITY-4LAYER` | `4812a7319a240a551d3596c3dffb622247b51c3d688d292f3995e79ecd016dd5` |
| `MTJ-EV-M3-4-CONTROL-ROOM-UI` | M3.4 / `control_room_ui` | `cpu` | 22 | `MTJ-Q-M3-4-CONTROL-ROOM-UI-CONTRACTS` | `d0c85db0231778717dbb745181f9af01f079619fbb4bd601962e571c719053c4` |

## Jawne granice `OUT_OF_SCOPE` i fail-closed

- **`FP32` multilayer FDM / FEM MTJ (`mtj.precision.fp32_multilayer_and_fem`)**: odrzucane fail-closed bez fallbacku CPU (`MTJ-Q-OOS-FP32-FAIL-CLOSED`).
- **Rotowalny / ziarnisty AF (`mtj.exchange_bias.granular_thermal_af`, `MauriDomainWall`, `GranularThermalAf`)**: odrzucany fail-closed w planerze i API v2 (`MTJ-Q-OOS-GRANULAR-AF-FAIL-CLOSED`).
- **Odłożone topologie obwodów / Oersteda (`mtj.oersted.field_line_array` oraz niekonserwatywne `Relaxation` z aktywnym STT/`BrokenH1Robin`/`ThermalNoise`)**: odrzucane fail-closed (`MTJ-Q-OOS-FIELD-LINE-ARRAY-FAIL-CLOSED`).
- **Wymuszone GPU bez dostępnego urządzenia CUDA**: zatrzymanie fail-closed (`ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN`), brak cichego powrotu do CPU; intencja `auto` zachowywana osobno w `execution_provenance`.
- **M3.4 live headless Chromium UI smoke (`smoke:mtj-authoring-ui`)**: zaplanowany do podpięcia w CI wraz z dokumentacją publiczną i samouczkiem `VPW34-TJ8562` w Etapie 2.
