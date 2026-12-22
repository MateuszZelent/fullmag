# Kontrola natywnej relaksacji magnetyzacji P1 i P2

Próba sprawdza dwa wyniki natywne FEM CPU double strict na wspólnej geometrii Tet4.
[Model i baza](../superpowers/specs/2026-12-21-fem-magnetization-order-design.md)
oraz [dane Ni-28](../physics/woodpile-geometry.md) określają zakres.
W obu próbach obowiązują ta sama inicjalizacja wzdłuż pola pod kątem 45°,
wymiana, magnetostatyka z warunkiem Robina, pole zewnętrzne oraz PG-BB.
Przypadek mini służy kontroli przepływu danych. W Ni-28 porównujemy też
pola na końcach prętów i w objętości ich kapturków. Raport nie określa
dokładności interpolacji przez grubość powłoki ani zgodności z publikacją.

## Regresja małej próbki z zatrzymaniem Armijo

Wcześniejsza próba r47 dla P1 zatrzymała się po 55 przyjętych krokach przy
0,0078784593 A/m. Wynik przekraczał granicę 0,003 A/m. Ostatnia próba
zwiększyła energię o 1,026 × 10⁻³⁵ J. W tej sytuacji nie wolno ogłosić
równowagi ani przekazać stanu jako zrelaksowanego do FMR.

[Natywny test PG-BB](../../backends/fem/tests/ni_prism_pgbb_contract.cpp)
w profilu CI `accepted-control-cpu` oraz kontroli DEV
`woodpile-relaxation-contracts` omija kolejkę API. Ponownie liczy obydwa
rzędy w jednym procesie na [siatce tej próby](../../backends/fem/tests/ni_prism_r47.txt).
Tekst zachowuje kolejność i współrzędne w SI. Oryginał FMMT v2 ma 105 024 B
i SHA-256 `f578ffd953de488ff2701b8d6351bbfd62600002f004f62d5e8ebea9ef7d22a1`.
Dla tekstu SHA-256 wynosi `7b55539ffadba85ddd78f78ddcc5454ae6ac811888e9b3cb3bf7083ed59e22a8`.
Warunek Robina dotyczy 484 trójkątów na zewnętrznej powierzchni powietrza.
Pozostałe 232 trójkąty wyznaczają granicę niklu i powietrza.

| Wielkość | P1 | P2 |
|---|---:|---:|
| Tet4 w Ni i w powietrzu | 353 + 1544 | 353 + 1544 |
| Aktywne współczynniki skalarne / wszystkie | 129 / 453 | 726 / 3044 |
| Waga na współczynnik w jednym Tet4 Ni o objętości V | V/4 | V/10 |

Próbka ma wymiary 42 × 28 × 14 nm i objętość 1,6464 × 10⁻²³ m³.
Pole wynosi 0,800 T pod kątem 45° w płaszczyźnie xy. Limit wynosi 500
przyjętych kroków. Wymagamy trzech potwierdzeń progu momentu, dowodu spadku
energii dla każdego przyjętego kroku i zgodności z momentem policzonym
niezależnie z magnetyzacji i pola efektywnego. Wyczerpanie budżetu, brak
reprezentowalnej zmiany i błąd Armijo pozostają odrębnymi niepowodzeniami.
Test podejmuje próbę P2 również po błędzie P1. Wiersz `NI_PRISM_R47_PAIR`
podaje różnicę średniej magnetyzacji, energii i błąd RMS pola liczony
z całki po objętości niklu. Wymaga sukcesu obu rzędów. Takie porównanie
kontroluje solver na małej bryle. Badanie 56 zakończeń wymaga osobnych
obliczeń na całej strukturze Ni-28 oraz powtarzalnego przejścia przez API.

## Co zmieniło użycie masy skupionej w preconditionerze

W [kontroli natywnej po zmianie](https://github.com/MateuszZelent/fullmag/actions/runs/50928822083/job/157216084896)
po prawej stronie układu preconditionera FEM CPU występuje
`M_L g`. Tę samą masę skupioną stosujemy w iloczynie skalarnym
gradientu i kierunku. Wcześniejszy iloczyn `M_C g` używał macierzy
konsystentnej. Nie zmieniano kryterium Armijo ani progu zatrzymania.
Demagnetyzację obliczano metodą CG z AMG i względną tolerancją
10⁻¹² dla potencjału P2, niezależnie od rzędu magnetyzacji.

| Wariant | Przyjęte kroki P1 | Maks. moment P1 [A/m] | Przyjęte kroki P2 | Maks. moment P2 [A/m] |
|---|---:|---:|---:|---:|
| [Przed zmianą, próba 1](https://github.com/MateuszZelent/fullmag/actions/runs/50905403208/job/157137583093) | 54 | 0,008650 | 184 | 0,189011 |
| [Przed zmianą, próba 2](https://github.com/MateuszZelent/fullmag/actions/runs/50911754305/job/157159029749) | 59 | 0,007482 | 177 | 0,204564 |
| Po zmianie przy rewizji `8f3fde86799335948c086cbbfa1c41a690ad7428` | 12 | 0,001191 | 14 | 0,001309 |

Wcześniejsze próby kończyły się odmową po szukaniu kroku.
Po zmianie oba rzędy uzyskały trzy potwierdzenia progu 0,003 A/m.
Niezależna kontrola momentu odtworzyła obie wartości. Średniokwadratowa
różnica pól m po scałkowaniu po Ni i wyciągnięciu pierwiastka wyniosła
0,00309568. Różnica energii P2 − P1 wyniosła −4,64541 × 10⁻²² J.
Porównanie nie określa błędu względem rozwiązania ciągłego. Iloraz liczby
kroków nie jest pomiarem przyspieszenia do wspólnego celu, ponieważ próby
bazowe zatrzymały się przed jego osiągnięciem.

W [zapisie tego przebiegu](https://github.com/MateuszZelent/fullmag/actions/runs/50928822083/job/157216084896)
przeszedł test `fem_ni_prism_pgbb_contract`. Osobny test walidacji
deskryptora periodycznego nie przeszedł. Stan całego zadania CI
pozostaje odrębny od wyniku numerycznego pryzmatu.

## Jak odróżnić błąd pola od błędu porównania energii

Kryterium Armijo obejmuje zmianę energii i znak modelu liniowego.
Wąski przedział zaokrągleń obliczony dla gotowych pól nie obejmuje
niedokładnego rozwiązania problemu Poissona. Jeśli cały przedział
leży po stronie akceptacji, dokładniejsza ocena nie zostanie wywołana.
Także dwa kolejne rozwiązania przy różnych tolerancjach mogą zakończyć
się na tej samej iteracji i mieć wspólny błąd. Wartości residuum są
względne i bezwymiarowe. Różnicę pól wyrażamy w A/m, a ich pracę
na odcinku między stanami w J.

Test `fem_ni_prism_poisson_probe` powtarza ostatni przyjęty krok
pryzmatu P1 oraz P2 na ustalonych końcach m i t. Najpierw wymaga
potwierdzonego zatrzymania relaksacji. Następnie tworzy osobny kontekst
dla każdego z obu pól i każdej tolerancji 10⁻¹², 10⁻¹³ oraz 10⁻¹⁴.
Początkowe przybliżenie potencjału jest zerowe. Kontrola odczytuje
residuum solvera i niezależnie przelicza ‖Aφ−b‖₂/‖b‖₂ z pełnej
macierzy Robina i potencjału. Nie nadpisuje pól zaakceptowanego kroku.

Dla s = t − m i wᵢ = μ₀ Mₛ Vᵢ porównujemy zmiany między rozwiązaniami
przy dwóch tolerancjach. Oznaczenie δH dotyczy różnicy pól w kolejności
od tolerancji większej do mniejszej.

- Zmiana modelu liniowego wynosi δL = −Σᵢ wᵢ sᵢ · δHᵢ(m).
- Zmiana pracy demagnetyzacji wynosi
  δD = −½ Σᵢ wᵢ sᵢ · [δHᵢ(m) + δHᵢ(t)].
- Zmiana zapasu w nierówności Armijo wynosi c₁ δL − δD.

Wiersze `NI_PRISM_R47_POISSON_SOLVE`, `FIELD` i `WORK`
raportują odpowiednio rozwiązania, różnice pól i zmiany pracy.
Pary `observed_to_*` odwołują się do pola w kontekście przed krokiem
oraz po nim. Jeżeli w trakcie kroku przeliczono oba końce z większą
dokładnością, pole sprzed kroku może się różnić od pola, które
rozstrzygnęło o przyjęciu. Do oceny wrażliwości wykorzystujemy pary
`0_to_1`, `0_to_2` i `1_to_2` z niezależnych powtórzeń.
Dodatkowe kolumny `refrozen_*` sprawdzają wrażliwość na przeliczenie
mnożnika więzu jednostkowej normy z każdym nowym polem bazowym.
Nie zmieniają kryterium przyjęcia kroku. Wiersz `CALIBRATION`
porównuje rozrzut pracy dla dziesięcio- i stukrotnego zaostrzenia
tolerancji. Wartość `certified_error_bound=0` oznacza pomiar
empiryczny. Oznaczenie `unbounded` odpowiada zerowej różnicy
pierwszej pary przy dodatniej różnicy drugiej. Oznaczenie
`indeterminate` dotyczy dwóch zerowych różnic.

### Wyniki kontroli Poissona na ustalonych końcach

W [próbie natywnej FEM CPU](https://github.com/MateuszZelent/fullmag/actions/runs/50945293268/job/157271545645)
na `6990c738b495e62771768da88dbc23ab5057c8b1` przeszło 12 testów.
Prawa strona wykorzystuje masę skupioną, a PG-BB ogranicza obrót do
0,25 rad. Pryzmat wymagał 12 kroków P1 i 14 kroków P2. Zachowano próg
0,003 A/m, trzy potwierdzenia oraz dotychczasowe kryterium przyjęcia kroku.
Wykonano po trzy niezależne rozwiązania na każdym z czterech końców.

| Miara | P1 | P2 |
|---|---:|---:|
| Zapas w nierówności Armijo na przyjętym kroku [J] | 9,533 × 10⁻³⁴ | 1,228 × 10⁻³⁵ |
| Maks. różnica pola 10⁻¹² → 10⁻¹⁴ [A/m] | 2,808 × 10⁻⁹ | 3,685 × 10⁻⁹ |
| Maks. względne residuum CSR przy 10⁻¹² | 7,208 × 10⁻¹⁴ | 7,285 × 10⁻¹⁴ |
| Maks. względne residuum CSR przy 10⁻¹⁴ | 5,681 × 10⁻¹⁵ | 6,269 × 10⁻¹⁵ |
| Zmiana zapasu ze znakiem, 10⁻¹² → 10⁻¹⁴ [J] | +5,609 × 10⁻⁴² | −1,155 × 10⁻⁴⁴ |
| Rozrzut zapasu bez kompensacji znaków [J] | 1,491 × 10⁻⁴⁰ | 5,090 × 10⁻⁴² |
| Rozrzut zapasu / zapas | 1,564 × 10⁻⁷ | 4,144 × 10⁻⁷ |
| Rozrzut pracy przy stukrotnym zaostrzeniu / rozrzut przy dziesięciokrotnym | 1,02217 | 1,02671 |

Dla rozrzutu zamiast iloczynu skalarnego sumujemy iloczyny norm
z bezwzględnymi współczynnikami przy obu polach. Rozrzut samej pracy nie
zawiera c₁. Oba końcowe kroki zachowują znak i decyzję. Stukrotne
zaostrzenie tolerancji daje o 2,22% i 2,67% większy rozrzut pracy niż
dziesięciokrotne. Jest to pomiar wrażliwości dwóch konkretnych kroków.
Równe przybliżenia dla dwóch tolerancji mogą mieć wspólny błąd. Samo
porównanie nie daje ścisłej granicy błędu energii.

### Ponowny start z kroku 22 na pełnym Ni-28

Przy polu 0,794 T pod kątem 45° użyto zapisanych 87 978 wektorów P1
z siatki B, w tym 70 633 aktywnych. Uruchomienie
`run-live-696d13588c408bac4acca64197f2e693c66de330e95449c97d2cb731a75900be`
korzystało z wersji `8f3fde86799335948c086cbbfa1c41a690ad7428`
z poprawioną prawą stroną i świeżą historią BB. Pakiet poprzedza limit
obrotu i poprawkę dokładniejszego przeliczenia energii. Skrót SHA-256
siatki FMMT to `b3a91aa22c777c6041738d33de1869336e7b60355adc8092721aa12bef56a560`,
a pliku wejściowego NPY `c7b398eb558a7d64930ea010ddccad92c7c2ca1394a1d247c90dadb3bebcab48`.

| Krok nowej próby | Maks. moment [A/m] | Odrzucenia | Rozwiązania Poissona | Czas kroku [s] | Czas samego rozwiązania liniowego [s] |
|---|---:|---:|---:|---:|---:|
| 0 | 0,027710265 | — | — | — | — |
| 1 | 0,023978705 | 3 | 5 | 355,42 | 264,12 |
| 2 | 0,023978611 | 19 | 21 | 1187,32 | 853,73 |

Drugi krok zmniejszył moment o 0,000392%. W kolejnej próbie zaostrzenie
tolerancji zmieniło konfigurację zapamiętaną przez operator Poissona.
Unieważnienie zależności uniemożliwiło odświeżenie pola przy cofaniu
kroku. Kod wyjścia 1 i końcowy wpis dziennika zawierają tę samą
przyczynę. Zasoby zostały zwolnione. Stan pozostaje powyżej progu i nie
kwalifikuje się jako równowaga do FMR. [Korekta obsługi tolerancji](https://github.com/MateuszZelent/fullmag/commit/6990c738b495e62771768da88dbc23ab5057c8b1)
oddziela tymczasowy cel solvera liniowego od konfiguracji operatora.
Próba pryzmatu nie dowodzi zachowania tej poprawki na pełnej powłoce.

## Kontrola przez aplikację i ponowny odczyt obu rzędów

W grupie DEV rewizji `3cb09932dc2d57e6988fda83b07b6972ca1ad8c1`
sprawdziliśmy oba uruchomienia z Pythona przez API aż do odczytu Zarr.
Ten pomiar dotyczy pryzmatu Ni 42 × 28 × 14 nm przy 0,8 T pod kątem 45°,
początkowo jednorodnie namagnesowanego wzdłuż pola. Użyto FEM CPU FP64,
wymiany, pola zewnętrznego, demagnetyzacji Poissona z warunkiem Robina
oraz PG-BB z prawą stroną $M_L g$ i ograniczeniem obrotu 0,25 rad.
Siatka liniowa ma 453 wierzchołki i 1897 elementów Tet4, w tym 353 w Ni.
W obu próbach potencjał ma rząd P2. Zmienia się rząd magnetyzacji.

| Wskaźnik | P1 | P2 |
|---|---:|---:|
| Aktywne współczynniki wektorowe w Ni / wszystkie | 129 / 453 | 726 / 3044 |
| Przyjęte kroki / odrzucone próby | 12 / 0 | 14 / 1 |
| Rozwiązania Poissona | 24 | 29 |
| Końcowe maksimum momentu [A/m] | 0,001191064 | 0,001905252 |
| Energia końcowa [10⁻¹⁸ J] | −4,9149884 | −4,9154529 |
| Najmniejszy margines Armijo [J] | 9,4413 × 10⁻³⁴ | 3,2345 × 10⁻³⁶ |
| Największe z zapisanych residuów względnych Poissona | 7,330 × 10⁻¹⁴ | 7,306 × 10⁻¹⁴ |

Dla każdego z 26 przyjętych kroków sprawdziliśmy dodatni margines
`armijo_increment_rhs_j - accepted_energy_delta_upper_j`. Ostatnie
residuum świeżego rozwiązania zapisane w każdym wierszu nie wyznacza
błędu pola we wszystkich próbach. Oba końcowe wyniki mają
`status=completed`, `converged=true`, `reason=torque`, próg 0,003 A/m
i identyczną wartość momentu w zapisie zakończenia i w tabeli. Wynik
wcześniejszego testu natywnego z wielokrotnym potwierdzeniem progu
należy do oddzielnego przebiegu.

Porównanie po objętości Ni daje RMS różnicy magnetyzacji 0,00309568
i RMS różnicy jej składowej z 0,00263586. Energia P2 jest niższa
o 4,6454 × 10⁻²² J, czyli o 0,00945% modułu energii P1. Wyniki mierzą
różnicę dyskretyzacji. Potwierdzają zbieżność statyczną tego pryzmatu.
Nie rozstrzygają o zbieżności dla pełnej powłoki ani o widmie FMR.

| Powiązanie | Identyfikator lub SHA-256 |
|---|---|
| Migawka źródeł | `745d8b22f6b2b7a8400e847aa53a200284adf16e039f7acbeec15d3867f5bd14` |
| Potwierdzenie pakietu | `f81c5c1a914c829ed2a110f4eb71a38cd0b388bdedf14097572d7a6eb1480f96` |
| FMMT przed i po obu uruchomieniach | `f578ffd953de488ff2701b8d6351bbfd62600002f004f62d5e8ebea9ef7d22a1` |
| Przebieg P1 | `run-live-fa19ccd0941a1b38b51113aef7d2a7acedf4e64176cae7b19c3c2251b6403e83` |
| Przebieg P2 | `run-live-0a8a56792ab3e2210c5c6ae2c373bdf9bba4c0da751232f056a92713f701b59e` |
| Tabela P1 | `ee479be96a1526939b5473e8c344cfa1a8e9b1209d4a0771af536c41894a31c7` |
| Tabela P2 | `331a32b317263aeae76d19b9242da8a6ca74967ca81ab7432272aa1739f3bf66` |

W osobnej sesji bez Solve zmieniliśmy w **Study → Execution** rząd P1
na P2. Transakcja zaktualizowała tylko `study.fem_magnetization_order`.
Po ponownym otwarciu i przeładowaniu zaznaczone było **P2 quadratic**.
Porównanie z wejściem wykazało zmianę jednej cyfry w wywołaniu
`study.fem_magnetization_order(2)`. Odczyt skryptu potwierdził
`unpatched_scene_drift=false`. Rozmiar, położenie i przewinięcie
Inspectora nie zmieniły się podczas Apply. Bufor WebGL 673 × 391
pozostawał aktywny. Ten pomiar dotyczy zapisu sesji i skryptu.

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
