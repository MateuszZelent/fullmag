# Wejścia przykładów referencyjnych

Audyt z 29 grudnia 2026 obejmuje pięć skryptów wskazanych w punkcie 20 planu. Sprawdza deklaracje przed uruchomieniem i pozwala obejrzeć metadane wskazanego wyniku. Nie uruchamia Fullmaga, nie importuje przykładów i nie potwierdza wykonania solvera ani poprawności fizycznej.

## Odtworzenie

Z katalogu worktree

```bash
/usr/bin/python3 -B scripts/test_magnetic_reference_inputs.py
/usr/bin/python3 -B scripts/analysis/audit_magnetic_reference_inputs.py
```

Raport JSON trafia na stdout. `--output /tmp/reference-inputs.json` zapisuje nowy plik i odmawia nadpisania istniejącego. Parametry modelu można sprawdzić bez uruchamiania jego kodu, na przykład

```bash
/usr/bin/python3 -B scripts/analysis/audit_magnetic_reference_inputs.py \
  --env FULLMAG_SKYRMION_PROFILE=paper \
  --env FULLMAG_SKYRMION_CURRENT=0 \
  --env FULLMAG_RACETRACK_AMPLITUDES=-1e12,0,1e12
```

Jawny wybór istniejącego wyniku ogranicza się do `examples`, `storage/results` i katalogu danych tutoriala FeGe. Przykład kontroli negatywnej na istniejącym zapisie innego badania

```bash
/usr/bin/python3 -B scripts/analysis/audit_magnetic_reference_inputs.py \
  --result fege=examples/magnetic_textures/qualification/fdm_gpu.zarr
```

W tym przypadku raport wykrywa brak etapów `pulse` i `free` oraz inną nazwę problemu. Wynik nadal ma `runtime_qualified=false`. Kod wyjścia 0 oznacza poprawność sprawdzonych deklaracji źródłowych, a 2 oznacza błąd argumentu, odczytu lub niespełniony warunek źródłowy. Problemy metadanych wyniku są zapisane w `metadata_issues` i wymagają osobnej oceny. Domyślne wyszukiwanie obejmuje wyłącznie nazwy katalogów pasujące do przykładów. Brak trafienia nie wyklucza wyniku zapisanego pod inną nazwą.

`--hash-stores` włącza odczyt zawartości wskazanego magazynu. Domyślny limit wynosi 256 MiB na magazyn, a `--max-hash-mib` pozwala go zmienić. Skrót obejmuje nazwy, rozmiary i treść plików. Przekroczenie limitu lub dowiązanie symboliczne przerywa obliczanie skrótu. Bez tej opcji audyt odczytuje manifesty i metadane tablic, bez pobierania danych pól. Skrót skryptu i pole `source_hash` wyniku są oddzielnymi informacjami. Zgodność pochodzenia trzeba potwierdzić dokumentami uruchomienia.

## Co zawierają źródła

| Źródło | Sprawdzone deklaracje | Brak do kwalifikacji |
|---|---|---|
| `examples/skyrmion_fege.py` | FDM, GPU, strict, PBC x, Zhang–Li. Pilot 1000 × 100 × 150 nm, komórka 5 nm, 200 × 20 × 30 komórek. Domyślnie 5,7 × 10¹⁰ A/m², 0,150 T, relaksacja bez momentu, 5 ns impulsu i 10 ns ruchu swobodnego, zapis co 100 ps. Profil paper ma komórkę 2 nm i 500 × 50 × 75 komórek. | Zapis `m` i `e_total` z obu etapów tego samego przebiegu, zgodność pola na przełączeniu i rzeczywista realizacja GPU. Do porównania prądów potrzebne są osobne przebiegi kontrolne. Pilot nie dowodzi zbieżności siatki. |
| `examples/analyze_skyrmion_fege.py` | Odczytuje `pulse` i `free`, wymaga zgodności pól przy 5 ns, sprawdza szew i opcjonalnie rozpakowuje położenie x. Energia jest opcjonalna. | Kompletne pola z fizycznymi czasami i zgodną siatką. Rozpakowanie wymaga przemieszczenia mniejszego od połowy okresu między próbkami. |
| `examples/vortex_mtj_inl_vpw34_workflow.py` | Domyślnie FEM CPU, strict, średnica 300 nm, RKKY `iec_v1`. Deklaruje relaksację, histerezę, I(V), `stno_bias` i `spin_diode_rf`. Etap DC żąda zapisu PSD i rdzenia wiru. | Rzeczywiste wykonanie etapów, rekordy rdzenia, widma i dane transportowe. Uruchomienie `main()` wypisuje definicję. Do niezależnej analizy przestrzennej potrzebne są zapisane pola `m`, siatka i tożsamość warstwy. |
| `examples/fdm_gpu_solved_current_skyrmion_racetrack.py` | FDM CUDA:0, double, strict. Relaksacja bez prądu, checkpoint i jego odczyt przed każdym z sześciu podpisanych wymuszeń od −1,5 × 10¹² do +1,5 × 10¹² A/m². Każdy etap trwa 2 ns, krok 0,1 ps, zapis co 5 ps. Żąda `m`, `V_electric`, `J_charge`, `spin_potential`, `spin_current_tensor`, `torque_stt`. | Potwierdzenie odtworzenia checkpointu, rzeczywistych prądów i realizacji CUDA. Pomiar prędkości wymaga pól `m` na zegarze każdego etapu i kontroli tożsamości obiektu FM. |
| `examples/fem_antidot_waveguide_time_domain_finite_k.py` | FEM GPU, P1, lokalny impuls sinc, `m` i `H_drive`, zapis co 1 ps przez 2 ns. Próg 35 GHz jest poniżej nominalnej granicy Nyquista 500 GHz. PBC y, absorbery x, 128 sond. Nie ma jawnego `study.mode("strict")`. | Potwierdzenie rzeczywistej realizacji, zgodności czasów i węzłów P1, wykluczenia absorberów oraz obecności pola wymuszającego. To falowód bez skyrmionu, przydatny jako kontrola falowa. |

## Zastane dane

W katalogach `examples` i `storage/results` nie znaleziono magazynów Zarr o nazwach odpowiadających tym przykładom. Katalog `storage/results` nie występował podczas audytu. W `public_docs/site/_static/tutorials/skyrmion-fege/fig3_5.skyrmion.json` jest 151 próbek trajektorii dla warstwy 15. Zegar jest rosnący. SHA-256 pliku wynosi `a2da1b088402519fcd724f6381e90a1c5e57ddf84848784bf8de1c9cd20df675`. Wskazany plik źródłowy `fig3_5.zarr` nie leży obok raportu. Trajektoria pozwala sprawdzać odczyt raportu, lecz nie umożliwia ponownego pomiaru pola, ładunku topologicznego ani weryfikacji solvera.

Kontrolny zapis `examples/magnetic_textures/qualification/fdm_gpu.zarr` ma etap `dynamics` i nazwę problemu `magnetic_texture_lane_fdm_gpu`. Nie zastępuje żadnego z etapów FeGe. Audyt odrzuca tę podmianę na poziomie metadanych.

Skróty SHA-256 skryptów z tego audytu

| Skrypt | SHA-256 |
|---|---|
| FeGe | `d7ffd6eeca040fc161bbe5a40b03c0482f57434073c6c70ee1eebea35143417d` |
| Analiza FeGe | `451b623be76a3f28cac8bcb17ec07334ecb64d0761c14225c09da808e8d31f79` |
| MTJ | `5b5118c35f55eed9f6b0cbf7b68073d5fd8b363f0d5d1b26fea7e22191096365` |
| Racetrack | `dbe4846efa50a95e547f109f4084df2289fe745b387679d45c19aa95e986f2aa` |
| Falowód | `f4abaec38f5528f6786f77414caf342e6aa42f626e2ba6e6a5b4c1334b02f7cc` |

## Granice audytu

Kontrola AST obejmuje rozpoznane deklaracje i ograniczony zbiór wyrażeń liczbowych. Nie wykonuje warunków programu ani nie zastępuje wygenerowanego IR. Kontrola Zarr obejmuje obecność manifestów, nazw pól, fragmentów danych, kształtów i osi czasu. Nie sprawdza wartości pola, ciągłości magnetyzacji, faktycznego wykonania ani zbieżności. Pole `runtime_qualified` pozostaje fałszywe. Kwalifikacja wymaga osobnego odczytu danych, porównania z provenance uruchomienia i sprawdzenia odpowiednich warunków fizycznych.
