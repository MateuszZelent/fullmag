# Kontrola natywnej relaksacji magnetyzacji P1 i P2

Próba sprawdza dwa wyniki natywne FEM CPU double strict na wspólnej geometrii Tet4.
[Model i baza](../superpowers/specs/2026-12-21-fem-magnetization-order-design.md)
oraz [dane Ni-28](../physics/woodpile-geometry.md) określają zakres.
W obu próbach obowiązują ta sama inicjalizacja wzdłuż pola pod kątem 45°,
wymiana, magnetostatyka z warunkiem Robina, pole zewnętrzne oraz PG-BB.
Przypadek mini służy kontroli przepływu danych. W Ni-28 porównujemy też
pola na końcach prętów i w objętości ich kapturków. Raport nie określa
dokładności interpolacji przez grubość powłoki ani zgodności z publikacją.

## Uruchomienie po zakończeniu obu obliczeń

`CASES` wskazuje katalog z podkatalogami par, a `STORAGE` ich magazyn WSL
z plikami `<nazwa>.py` i katalogami `<nazwa>.zarr`. W każdym podkatalogu
próby znajdują się skrypt, `job.json`, `model-control.json`, `scene.json`,
`applied.json`, potwierdzenia `compute-ack.json` i `compute-terminal.json`
oraz pary `build.json` i `build.fmmt`, `after.json` i `after.fmmt`.
Moduł czyta dane lokalnie, bez uruchamiania skryptu wejściowego i solvera.
Potrzebne są NumPy i SciPy. Z katalogu repozytorium wykonaj poniższą próbę.

```bash
(
set -e
python3 -B -m unittest discover -s tests/fem_woodpile_validation -p test_native_comparison.py
for pair in eqmini eqh80 eqh30; do
  python3 -B tests/fem_woodpile_validation/native_comparison.py \
    --storage "$STORAGE" "$CASES/${pair}p1" "$CASES/${pair}p2" \
    --output "$CASES/${pair}-porownanie.json"
done
)
```

Dla pojedynczego wyniku podaj jeden katalog próby i osobną nazwę raportu.
Brak `--output` kieruje JSON na standardowe wyjście. Błąd kończy kontrolę
kodem niezerowym. Moduł nie zastępuje istniejącego raportu i odmawia
wyboru między kilkoma próbami wykonania tego samego etapu.

## Diagnostyka ostatniego stanu bez potwierdzenia zbieżności

Samo `status=completed` opisuje zakończenie wykonania. Aby odczytać spójne
dane końcowe bez potwierdzenia zbieżności PG-BB, osobno uruchom polecenie
z `--diagnostic`. Wskaż jedną próbę albo obie próby na tym samym FMMT.

```bash
python3 -B tests/fem_woodpile_validation/native_comparison.py --diagnostic \
  --storage "$STORAGE" "$CASES/eqh80p1" "$CASES/eqh80p2" \
  --output "$CASES/eqh80-diagnostyka.json"
```

| Kod | Znaczenie |
|---|---|
| 0 | Wszystkie wskazane stany przeszły kontrolę statyczną. |
| 2 | Brak kwalifikacji w trybie domyślnym, niepełne lub niespójne dane, błąd wejścia albo zapisu. Nie powstaje nowy raport diagnostyczny. |
| 3 | Zapisano diagnostykę przy `qualified=false`. Co najmniej jeden stan nie osiągnął potwierdzonej zbieżności. |

Kod 3 wymaga potwierdzonego zakończenia etapu oraz `converged=false`.
Dopuszczamy tylko następujące przypadki zgłoszone przez natywny FEM.

- Przy `reason=max_steps` metryka `steps` zawiera liczbę kroków. Wartość,
  limit i numer ostatniego zapisanego kroku muszą wynieść 500.
- Przy `reason=gradient` wymagamy metryki `numerical_stagnation` o nazwie
  `representability_stationary` oraz wartości i progu równych 1. Wszystkie
  dopuszczalne próby aktualizacji pozostawiły ten sam reprezentowalny stan.

Obie metryki mają jednostkę `1`. Zasady określają
[typy ProblemIR](../../crates/fullmag-ir/src/study.rs) i
[mapowanie stopu w FEM](../../crates/fullmag-runner/src/native_fem/runtime_info.rs).
W tych przypadkach `torque_stop_apm` i `torque_difference_apm` mają wartość
`null`. Ostatni pomiar `torque_table_apm` otrzymujemy z `max_torque_T / μ₀`.
Nawet wynik poniżej 0,003 A/m nie zastępuje potwierdzenia zbieżności.
Wymagania dotyczące siatki, pochodzenia, pól i energii obowiązują w obu trybach.

Przy kodzie 3 różnice opisują ostatnie iteraty (`diagnostic_final_iterates`).
Mogą zawierać błąd niedokończonej relaksacji. Nie wolno używać takiego stanu
jako równowagi dla FMR. Ten raport nigdy nie wydaje certyfikatu równowagi
dla FMR (`fmr_equilibrium_certified=false`). Statyczne pole rzeczywiste
przy 0,8 T nie wyznacza fazy zespolonej odpowiedzi wymuszonej.

## Metoda i kryteria

- Wymagamy zgodnego SHA-256 FMMT przed i po Compute, jednakowych danych w parze
  oraz zgodności z projekcją indeksowaną solvera. Kolejność krawędzi rekonstruujemy
  z pierwszego wystąpienia pary w Tet4 i sprawdzamy podpis mapy MFEM. Maska
  magnetyczna pochodzi z elementów o dodatnim markerze. Wymagamy zer w powietrzu
  i norm współczynników równych jeden z tolerancją 10⁻⁸.
- Wymagamy zakończenia przez moment siły do 0,003 A/m, potwierdzonego
  niezależnym odczytem ostatniej próbki w teslach podzielonej przez μ₀.
  Oba odczyty muszą mieścić się w granicach od 0 do 0,003 A/m. Dopuszczamy
  między nimi różnicę do 10⁻⁷ A/m. Ten próg kontrolny jest mniejszy od
  tolerancji relaksacji 30 000 razy i uwzględnia zaobserwowaną rozbieżność
  6,07 × 10⁻⁹ A/m w archiwalnym P1 dla 0,794 T, h80, krok zerowy.
  Sprawdzamy kompletność tabeli etapu i spójność z końcowym zapisanym polem.
  PG-BB może potwierdzić moment na tym samym stanie bez nowego kroku
  i bez nowego wiersza tabeli. Dlatego porównanie odczytów służy kontroli
  zapisu. Nie wykonujemy ponownego rozwiązania problemu Poissona.
- Średnia pola w elemencie jest średnią czterech lub dziesięciu współczynników.
  Całkę energii wymiany obliczamy z gradientu wielomianu. Energii całkowitej
  wymagamy równej sumie wymiany, zapisanej energii rozmagnesowania i całki
  Zeemana. Progi rachunkowe to 5 × 10⁻¹⁰ bezwzględnie dla składowych średniej,
  10⁻⁸ względnie i 10⁻²⁸ J bezwzględnie dla energii. Wykrywają utratę
  składowych i pomyłki jednostek. Nie stanowią tolerancji błędu metody FEM.
- Różnicę P2 względem P1 liczymy po podniesieniu stopnia P1 do drugiego.
  Współczynnik krawędziowy podniesionego pola P1 jest średnią końców bez
  renormalizacji. Do RMS całkujemy kwadrat różnicy dokładnie macierzą Grama
  bazy Bernsteina, z wagami objętości elementów magnetycznych. Raport obejmuje
  również różnicę średnich i energii. Nie narzucamy progu zgodności dwóch rzędów.
- Na każdej z 56 osi końców prętów badamy punkt odległy o 15 nm od końca
  nominalnego i dwa okręgi o promieniach 10 i 20 nm w płaszczyźnie poprzecznej.
  Raportujemy średnią po 16 równo rozłożonych punktach każdego okręgu.
  Dla 1848 punktów wymagamy odnalezienia elementu niklu i zgodnych wartości
  przy współdzieleniu ściany. Nie przenosimy próbki na najbliższy węzeł.
  Osobną średnią po objętości niklu obliczamy dla |x| > 1900 nm lub
  |y| > 1900 nm. Te cztery rozłączne okna uwzględniają po 100 nm prostego
  odcinka przed zaokrągleniem. Dzielimy przecięty czworościan płaszczyzną
  i całkujemy wielomian na częściach. Próg i okręgi są wspólne z analizą
  archiwalną. Wymagamy zgodności objętości okien do 10⁻¹² względnie.
- Format wejścia wyznaczają `crates/fullmag-api/src/field_store.rs` (FMMT v2),
  `crates/fullmag-runner/src/artifacts.rs::p2_magnetization_layout`,
  `crates/fullmag-runner/src/native_fem/p2_magnetization.rs::P2MagnetizationSpace`
  oraz `crates/fullmag-quantities/src/fem_native_indexed_geometry.rs::FemNativeIndexedGeometryHasher`.
  Podpis mapy i liczby stopni swobody sprawdzamy według
  `crates/fullmag-quantities/src/fem_local_node_map.rs::FemLocalNodeIndexMap`.
  Zakres jest ograniczony do archiwum jednorodnej próbki lub Ni-28 bez periodyczności.
  Porównanie statyki nie kwalifikuje FMR, GPU ani danych autorów publikacji.
