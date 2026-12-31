# LLG FEM i FDM. Wyniki drugiego etapu kwalifikacji

**Zakres.** Weryfikacja ograniczeń z audytu z 26 grudnia i [pierwszego etapu](llg-fem-fdm-weryfikacja-2026-12-26.md) zgodnie z [planem](../superpowers/plans/2026-12-29-llg-fem-fdm-qualification.md). Próby przeprowadzono w zarządzanym profilu `llg-cpu-cuda` z wymaganym GPU, na NVIDIA GeForce RTX 4080 SUPER, z celem CUDA `89-real`.

**Wynik.** Testy obejmują trzy naprawy P1 i wykryte w trakcie prac błędy przekazywania stanu w złączach wielowarstwowych oraz zapisu na granicy pauzy. 31 grudnia potwierdzono [aktywację wszystkich dziesięciu wpisów RK45](#aktywacja-rk45) w kompilacji dla zmierzonych źródeł i konfiguracji. Każdy z nich ma status `algebra_validated`. W obliczeniach FEM z wieloma wątkami można oczekiwać zgodności numerycznej w sprawdzonym zakresie. Przy czterech wątkach uzyskano różnice rzędu precyzji maszynowej. Powtórzenia jednowątkowe były zgodne bitowo.

## Zakres potwierdzony bezpośrednio na sprzęcie

| Realizacja | Próby dynamiki i pauzy | Dodatkowe kontrole |
|---|---|---|
| FDM CPU, FP64 | Heun z temperaturą, adaptacja po odrzuceniu próby, harmonogram wyjść | Szum, RKKY, wielowarstwowe MTJ, oba tryby RK45, alokacje |
| FDM CUDA | Heun z temperaturą, adaptacja po odrzuceniu próby, harmonogram wyjść | Bezpośrednie ABI RK23/RK45, szum i RK45 w FP32 i FP64, RKKY i wielowarstwowe MTJ w FP64 |
| FEM CPU, FP64 | Impuls SOT, Heun z temperaturą, adaptacja i wyjścia | Szum, RKKY, MTJ, makrospin, wymiana, Relax → Run, 1/2/4 wątki |
| FEM CUDA, FP64 | Impuls SOT, Heun z temperaturą, adaptacja i wyjścia | Szum, RKKY, MTJ, makrospin, wymiana, Relax → Run, pryzmat P2 z CG-AMG oraz cuDSS |

W niezależnym kontrakcie FEM FP64 największa różnica CPU–GPU dla wektora makrospinu wyniosła **1,116e-15**, dla modu wymiany **4,686e-16**, a dla przyrostu po Relax → Run na wspólnym odcinku **2,664e-11**. W zapisie wykonania potwierdzono `cuda_fem`, urządzenie 0, maskę operacji 4575, brak przejścia na CPU i zerowe transfery obliczeniowe w pętli dla sprawdzanego kroku. Kontrola GPU każdego pomiaru RK45 obejmuje brak obliczeń na CPU i brak przenoszenia pełnych wektorów w pętli. Synchronizacje sterowania mierzone są oddzielnie.

## P1. Skutki błędów i sprawdzone poprawki

### Granice impulsu SOT w FEM

Przy skoku pola ostatni podetap RK w kończącym się odcinku mógł zobaczyć już nową wartość momentu. Wspólna funkcja [czasu podetapu FEM](../../backends/fem/core/fem_rk_stage_time.hpp) i obie realizacje RHS rozpoznają koniec kroku ograniczonego zdarzeniem. Integracja do granicy używa wartości lewostronnej. Pierwsze obliczenie po niej widzi nowy stan. Po skoku solver odrzuca zapamiętaną pochodną FSAL. Sprawdzono czasy lokalny i absolutny oraz włączenie przy 0,1 ps i wyłączenie przy 0,2 ps, porównując pobudzenie z kontrolą. Zestaw obejmuje Heuna, RK4, RK23 i RK45. Szczegóły zawiera [nota o SOT](../physics/0960-spin-torque-sign-units-and-prescribed-sot.md).

### Pauza, sterownik kroku i termika

CLI zachowuje plan, źródło czasu i działający solver. Wznowienie kontynuuje następny proponowany krok oraz historię błędu, licznik przyjętych przedziałów i harmonogram zapisu. Testy oddzielają przebieg termiczny Heuna od deterministycznego testu regulatora po odrzuceniu. Zakres dopuszczonych par integratora i temperatury pozostaje bez zmian. W testach okres wyjścia wynosi 2,5 dt, a pauza wypada po pierwszym kroku lub dokładnie przy pierwszej próbce. Ta ostatnia należy do pierwszego odcinka i pojawia się raz. Odpytywanie o polecenie użytkownika nie zwiększa liczby kroków.

W teście [ścieżki CLI](../../crates/fullmag-cli/src/orchestrator/llg_pause.rs) wznowienie tej samej sesji FDM CPU odtwarza stan bitowo. Osobna komenda może ponownie znormalizować namagnesowanie. W jej teście dopuszczono 8 ε FP64 na składową przy dokładnej zgodności ziarna i indeksu przedziału. Nie jest to obietnica identyczności bitowej po ponownym otwarciu programu. Sam zapis pola na dysku nie odtwarza historii regulatora. Dla wykonania, które nie zachowało wymaganego solvera, program zgłasza brak możliwości dokładnego wznowienia.

W wielowarstwowym FDM przenoszone są ziarno i przesunięcie strumienia liczone z przyjętych przedziałów, również do generatora CUDA. Porównano 2 + 3 kroki z pięcioma ciągłymi dla ustalonego ziarna i rozstrzygniętego ziarna systemowego. Największa różnica składowej wyniosła 3,331e-16 na CPU oraz 0 na GPU. To kontrola kolejnych komend. Oddzielny [kontrakt termiki](../physics/0406-thermal-noise.md) opisuje zasady ponowień i zakres obsługi.

### Koniec odcinka w FDM CUDA

Przy wywołaniu bez planisty Rust propozycja większa o jeden odstęp reprezentacji zmiennoprzecinkowej mogła przekroczyć zadany czas. Graf adaptacyjny ogranicza ją do pozostałej części odcinka. Bezpośrednia próba ABI obejmuje RK23 i RK45 w obu precyzjach, dokładny czas końca, brak dodatkowego kroku i wycofanie odrzuconej próby RK45 przy dolnej granicy dt. Budżet błędu nie uległ zmianie.

## P2. Elementy wyższego rzędu i sprzężenie warstw

P2 w tej sekcji oznacza rząd elementu skończonego. Sprawdzono kontrakt elementu Lagrange’a i przypadek czysto pryzmatyczny na GPU z 441 stopniami swobody. Obie metody rozwiązania dały po zaokrągleniu E_demag = 3,972361e-20 J i E_DMI = −1,042738e-20 J. Poprawiono rozpoznawanie urządzenia przy zarządzanym uruchomieniu. Próby PG-BB korzystają z jawnie zgodnej polityki kierunku `raw_tangent_gradient`. Testy MTJ obejmują także pochodną energii interfejsu, zróżnicowaną grubość i parametry warstw, odrzucenie niewspieranych konfiguracji oraz próbę 300 K na pryzmatach.

Dla RKKY przeprowadzono po cztery przebiegi każdej metody przestrzennej. CPU i GPU całkowały te same dwa magnesy o grubościach 2 nm i odstępie 1 nm, z J₁ = −0,5 mJ/m² i J₂ = −0,1 mJ/m² oraz z oboma współczynnikami równymi zero. Początkowe kierunki to (1, 0, 0) i (0.6, 0.8, 0). Po 12 krokach RK4 po 2⁻⁴⁷ s porównano średnie zmiany m_z warstw względem próby bez sprzężenia, wektory w każdym punkcie oraz energię. FDM miał dwie komórki, FEM 36 węzłów.

| Metoda | Δm_z warstwy 1 | Δm_z warstwy 2 | Maks. różnica składowej CPU–GPU | Różnica energii [J] |
|---|---:|---:|---:|---:|
| FDM | 0,003720 | -0,004651 | 1,110e-16 | 0 |
| FEM | 0,003722 | -0,004652 | 6,661e-16 | 1,204e-35 |

Próba bez sprzężenia i przeciwne znaki odpowiedzi wykrywają także przypadek, w którym oba urządzenia pominęłyby RKKY. Porównanie CPU–GPU nie dowodzi równoważności siatek FEM i FDM ani poprawności każdego kształtu interfejsu, każdego stosu MTJ lub połączenia P2 z innymi oddziaływaniami.

## Warunki przyjęcia RK45

Sprawdzono dokładne współczynniki Dormanda–Prince’a i warunki rzędu dla obu przybliżeń przez drzewa ukorzenione. [Pakiet dowodów z 30 grudnia](../../benchmarks/fem-llg/qualification-evidence/llg-rk45-2026-12-30.json) zawiera dziesięć pomiarów, ich skróty, porównania i potwierdzenie spójności wykonania. [Rejestr](../../benchmarks/fem-llg/qualification-registry-v1.json) przypisuje stan `algebra_validated` tylko zgodnemu wariantowi. Aplikacja weryfikuje powiązanie artefaktu z wejściami kompilacji. Przy braku potwierdzenia, zmianie źródeł lub innej konfiguracji stan pozostaje `unvalidated`.

Ten poziom obejmuje makrospin w stałym polu, kontrolę energii Zeemana, kroku i zbieżności. Nie nadaje statusu `physics_validated` ani `production_qualified`. Dalsze bramki obejmują zbieżność modu wymiany dla każdego wariantu, niejednorodne pola i energetykę, kombinacje oddziaływań, pełną macierz awarii regulatora i kwalifikację wydania.

### Pomiar archiwalny z 29 grudnia

[Poprzedni pakiet](../../benchmarks/fem-llg/qualification-evidence/llg-rk45-2026-12-29.json) zachowano do porównań.

- Pomiar z czystego commita `8d08cb03ae1ce15c56176692353b0614af1b70f8`.
- Identyfikator kopii źródeł `f35bf6df2ae571fb1c01f313f70b4c337bd7bfee917384cc4eb372bb3a53a872`.
- SHA-256 wejść kodu wykonywalnego `1eca4d1dcccd17ca983a089be61aef490a6839ef756c432fd62ad710e98d6341`.
- SHA-256 konfiguracji i obrazu narzędzi `f871d59479294334cca338d43547521dda89ccf72c64a68d21b364168659f328`.
- SHA-256 pakietu dowodów `410722b91a89865172f29fd1b942a172b26ac6f081ea63610a7418f00f59f622`.
- W zestawie Rust zarejestrowano 190 zaliczeń i 0 błędów. Dwie próby tworzące pomiary, pomijane przez zwykły zestaw, uruchomiono osobno.
- Walidator sprawdził komplet 10 wpisów na wersji pomiarowej. Nowy test sprawdza pakiet również po wyłączeniu historycznego powiązania.

## Statystyka termiczna

Próbę wykonano przy T = 300 K, α = 0,1, M_s = 800 kA/m, objętości (5 nm)³ i dt = 0,1 ps. Ziarno wynosiło `0x51a7e123456789ab`. Dla 256 komórek lub węzłów i 256 kolejnych przedziałów zebrano po 65 536 próbek na składową. Pokazano największą bezwzględną średnią podzieloną przez przewidywane σ, skrajne ilorazy wariancji z trzech osi, największą bezwzględną korelację z opóźnieniem jednego przedziału i największą korelację między osiami. Przyjęte przed pomiarem granice to odpowiednio 0,03, przedział [0,95–1,05], 0,03 i 0,03.

| Realizacja | Średnia / σ | Wariancja / σ² | Opóźnienie 1 | Między osiami |
|---|---:|---:|---:|---:|
| FDM CPU | 0,00693 | 1,00009–1,00547 | 0,00698 | 0,00264 |
| FDM GPU FP32 | 0,00178 | 1,00153–1,00410 | 0,00361 | 0,00381 |
| FDM GPU FP64 | 0,00283 | 0,99634–1,00217 | 0,00509 | 0,00699 |
| FEM CPU | 0,00443 | 0,99335–1,01081 | 0,01021 | 0,00563 |
| FEM GPU | 0,00829 | 0,99348–1,00439 | 0,00562 | 0,00474 |

Test dotyczy pola Browna. Długoczasowa korelacja samej magnetyzacji zależy także od pola, tłumienia i geometrii. Ponowienie odrzuconej próby nie jest niezależnym losowaniem.

## Odtwarzanie FEM

Na siatce P1 30 × 20 × 10 nm z 585 węzłami i 2304 czworościanami, z wymianą i demagnetyzacją, powtórzono trzy razy po trzy zaakceptowane kroki RK45 dla każdej liczby wątków. Dla każdej próby odniesieniem był zarówno przebieg przy tym samym ustawieniu, jak i przebieg jednowątkowy.

| Wątki | Zgodność bitowa przy tej samej liczbie | Względem 1 wątku | Maks. Δm względem 1 wątku | Maks. względne Δdt | Liczniki |
|---:|---:|---:|---:|---:|---|
| 1 | 3/3 | 3/3 | 0 | 0 | zgodne |
| 2 | 3/3 | 0/3 | 1,665e-15 | 0 | zgodne |
| 4 | 0/3 | 0/3 | 2,220e-16 | 0 | zgodne |

Przed pierwszym krokiem przy tym samym stanie początkowym największa różnica w H_ex wyniosła 0 A/m, a w H_demag i H_eff odpowiednio 9,313e-10 i 9,313e-10 A/m. Aktywne były oba operatory przenoszenia danych potrzebne do obliczenia prawej strony i odtworzenia pola. Źródło różnicy zawężono do obliczeń pola demagnetyzującego. Test nie rozstrzyga, która konkretna redukcja w solverze liniowym odpowiada za zmianę ostatnich bitów.

Dla odtworzenia bitowego punktem odniesienia pozostaje jeden wątek na tym samym sprzęcie i w tej samej wersji programu. Dla wielu wątków test wymaga zgodności liczników, Δm do 1e-10, względnych zmian czasu i dt do 1e-8 oraz względnej zmiany stanu regulatora do 1e-7. Zgodność bitowa wielu wątków nie jest gwarantowana.

## Dziesięć prób RK45

Dla pola 800 kA/m i tłumienia 0,1 porównano magnetyzację z rozwiązaniem analitycznym z [noty 0960](../physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md). Przy stałym dt podano błąd najdrobniejszego podziału, a dla adaptacji błąd po ostatnim przyjętym kroku. Liczby kroków przy stałym dt wymieniono od najgrubszego do najdrobniejszego podziału.

| Wpis | Przyjęte | Odrzucone | Końcowy błąd wektora | Nachylenia log₂ [1] |
|---|---:|---:|---:|---:|
| fdm-cpu-fp64-adaptive | 25 | 2 | 7,490e-12 | — |
| fdm-cpu-fp64-fixed | 4 / 8 / 16 | 0 / 0 / 0 | 9,561e-11 | 5,907 / 6,003 |
| fdm-cuda-fp32-adaptive | 5 | 1 | 3,683e-7 | — |
| fdm-cuda-fp32-fixed | 1 / 2 / 4 | 0 / 0 / 0 | 5,135e-7 | 9,517 |
| fdm-cuda-fp64-adaptive | 25 | 2 | 7,489e-12 | — |
| fdm-cuda-fp64-fixed | 4 / 8 / 16 | 0 / 0 / 0 | 9,561e-11 | 5,907 / 6,003 |
| fem-cpu-fp64-adaptive | 25 | 2 | 7,489e-12 | — |
| fem-cpu-fp64-fixed | 4 / 8 / 16 | 0 / 0 / 0 | 9,561e-11 | 5,907 / 6,003 |
| fem-gpu-fp64-adaptive | 25 | 2 | 7,489e-12 | — |
| fem-gpu-fp64-fixed | 4 / 8 / 16 | 0 / 0 / 0 | 9,561e-11 | 5,907 / 6,003 |

[1] Dla połowienia kroku, tylko powyżej ustalonego progu zaokrągleń. To lokalne nachylenie błędu w tym problemie. Pojedyncza para FP32 i zanik głównego składnika błędu nie podwyższają formalnego rzędu metody. W próbie adaptacyjnej oceniono odrzucenie pierwszej propozycji i błąd końcowy.

Największa odległość wektorów w porównaniach CPU/GPU wyniosła 8,818e-16 w FP64 oraz 5,134e-7 w próbach CUDA FP32 względem CPU FP64. W przypadku FP32 dodatkowo porównano najdokładniejsze wyniki osiągnięte przy różnych krokach.

## Wydajność

Czasy podano w ms jako medianę i zakres [min–max] pięciu par po rozgrzewce. Stosunek czasu odniesienia do czasu badanego większy od 1 oznacza skrócenie czasu. Wynik poniżej 1 oznacza spowolnienie w danej próbie. Pomiary zależą od obciążenia współdzielonego hosta.

### O1, O2, O3 i O5

| Pomiar | Odniesienie [ms] | Badany wariant [ms] | Stosunek median |
|---|---:|---:|---:|
| O1 FEM CPU, 32 odświeżenia pola termicznego | 33,300 [29,938–35,261] | 34,888 [31,972–35,934] | 0,954 |
| O2 FEM CPU, 512 obliczeń prawej strony | 34,687 [34,613–35,183] | 24,462 [24,327–24,714] | 1,418 |
| O3 FDM CUDA, kopiowanie historii FP32 | 0,245 [0,239–0,253] | 0,039 [0,034–0,045] | 6,286 |
| O3 FDM CUDA, kopiowanie historii FP64 | 0,396 [0,387–0,406] | 0,042 [0,040–0,046] | 9,369 |
| O5 FDM CPU, 4 kroki Heuna, 256 × 256 | 84,570 [79,854–88,254] | 72,323 [71,959–73,176] | 1,169 |

O1 i O2 korzystają z 7623 węzłów i 38 400 czworościanów. O1 porównuje ponowne składanie momentów z użyciem zapamiętanych wag. O2 porównuje dwa wyznaczenia maksimum z jednym końcowym. O3 to pomiar syntetyczny kopiowania 15N i 3N liczb w obrębie GPU przy N = 1 048 576. Każda próbka to średnia z 32 powtórzeń z użyciem zdarzeń CUDA. Nie pozwala określić przyspieszenia całej integracji ABM3. O5 mierzy układ tablicy wektorów (AoS) i osobnych tablic składowych (SoA) przy tym samym przestrzennym rozkładzie tłumienia i włączonej wymianie. Maksymalna różnica składowych wyniosła 0.

### O4. Grupowanie kroków na GPU

Próby FP64 używały 128 × 128 komórek, próba FP32 64 × 64. Każda komórka miała bok 5 nm. Użyto ścieżki adaptacyjnej z przedziałem ograniczonym do dt_min = dt_max = 2⁻⁵⁰ s. Pozwala to odizolować sam koszt grupowania przy identycznej liczbie kroków i czasie fizycznym. W FP64 mierzono po 16 kroków bez demagnetyzacji i po 4 z demagnetyzacją, w FP32 po 4. Dla obu wariantów GPU kontrolowano liczbę wywołań grafu równą liczbie kroków. Bazą na GPU było wywołanie pojedynczego kroku w pętli. Wariant grupowy zachował ten sam schemat i fizykę. CPU stanowi osobny punkt odniesienia w FP64.

| Przypadek | CPU [ms] | GPU pojedynczo [ms] | GPU grupowo [ms] | Stosunek | Synchronizacje | Maks. Δm CPU–GPU | Maks. Δm GPU–GPU | Pamięć [MiB] |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| rk23-fp32-small | 5,563 [5,428–5,912] | 2,594 [2,254–3,918] | 1,579 [1,527–2,726] | 1,642 | 4 → 1 | 1,212e-7 | 0 | 2,428 |
| rk23-fp64-demag | 258,646 [246,732–288,046] | 2,806 [2,266–3,355] | 1,999 [1,701–2,127] | 1,404 | 4 → 1 | 2,220e-16 | 0 | 30,115 |
| rk23-fp64-no-demag | 156,192 [145,330–166,175] | 5,512 [4,803–5,915] | 2,787 [2,533–3,155] | 1,978 | 16 → 1 | 2,220e-16 | 0 | 18,021 |
| rk45-fp64-demag | 461,971 [450,175–474,651] | 10,755 [3,275–15,404] | 9,460 [2,854–14,113] | 1,137 | 4 → 1 | 2,220e-16 | 0 | 32,365 |
| rk45-fp64-no-demag | 243,305 [238,913–250,027] | 6,271 [5,438–7,390] | 3,548 [3,417–3,906] | 1,767 | 16 → 1 | 2,220e-16 | 0 | 20,271 |

Pamięć FDM oznacza sumę szczytowych rozmiarów buforów roboczych raportowanych przez dwa konteksty CUDA. Nie obejmuje całego procesu ani narzutu sterownika.

### Demagnetyzacja FEM

Na siatce 1911 węzłów i 8640 czworościanów mierzono po dwa kroki RK45 po 1 fs w wariantach z polem demagnetyzującym i bez tego pola. Dodatkowo na tej samej trajektorii zmierzono pojedynczy krok z wymuszonym odczytem pola i bez niego. Wyłączenie oddziaływania zmienia fizykę, więc porównanie służy wyłącznie określeniu jego kosztu.

| Urządzenie | Wariant | Czas łączny [ms] | Demag [ms] | Rozwiązanie układu [ms] | Liczba rozwiązań |
|---|---|---:|---:|---:|---:|
| cpu-fp64 | demag | 236,280 [209,502–243,189] | 223,940 | 184,749 | 12 |
| cpu-fp64 | no-demag | 10,624 [10,328–10,700] | 0,000 | 0,000 | 0 |
| cpu-fp64 | demag-no-field-readback | 96,648 [93,780–106,129] | 90,928 | 72,442 | 6 |
| cpu-fp64 | demag-with-field-readback | 96,659 [93,853–105,686] | 90,707 | 72,220 | 6 |
| gpu-fp64 | demag | 10,865 [9,637–11,065] | 2,826 | 2,445 | 12 |
| gpu-fp64 | no-demag | 2,308 [2,155–2,496] | 0,000 | 0,000 | 0 |
| gpu-fp64 | demag-no-field-readback | 5,139 [4,878–7,449] | 1,575 | 1,395 | 6 |
| gpu-fp64 | demag-with-field-readback | 5,167 [5,046–5,929] | 1,474 | 1,259 | 6 |

Czas całkowity obejmuje synchronizację GPU. Wartości dla części obliczeń pochodzą z wewnętrznych liczników solvera. Nie wolno ich sumować ani przypisywać całej różnicy do narzutu CUDA. Maksymalne odchylenie normy końcowej od jedności wyniosło 4,441e-16.

| Urządzenie z demagnetyzacją | Składanie [ms] | Odtwarzanie pola [ms] | RHS [ms] | Wymiana [ms] |
|---|---:|---:|---:|---:|
| cpu-fp64 | 7,328 | 10,341 | 0,430 | 10,081 |
| gpu-fp64 | 0,144 | 0,235 | 0,180 | 0,477 |

Zmiana ilości wolnej pamięci GPU względem stanu przed alokacją, według cudaMemGetInfo. Dodatnia liczba oznacza mniejszą ilość wolnej pamięci. Próbki obejmują pozostałych użytkowników GPU i nie wyznaczają szczytu procesu.

- after-allocation — 128,000 MiB
- after-demag-allocation — 128,000 MiB
- after-primary-steps — 128,000 MiB
- after-steps — 128,000 MiB
- before-allocation — 0,000 MiB


## Co wynika z powtórzenia pomiarów

Powyższe tabele przedstawiają przebieg, z którego pochodzi pakiet RK45 z 29 grudnia. Poniżej zestawiono go z wcześniejszą serią, wykonaną przed poprawką uprawnień przy aktualizacji rejestru. W obu seriach kod solverów był identyczny, a wyniki RK45, RKKY i testów szumu były takie same. W każdej kolumnie podano stosunek median czasu odniesienia do czasu badanego na tej samej maszynie.

| Porównanie | Pomiar do rejestru | Wcześniejsza seria |
|---|---:|---:|
| O1 FEM, wagi termiczne | 0,954 | 1,187 |
| O2 FEM, maksimum RHS | 1,418 | 1,398 |
| O3 FDM, transfer FP32 | 6,286 | 6,220 |
| O3 FDM, transfer FP64 | 9,369 | 9,401 |
| O5 FDM, układ danych | 1,169 | 1,103 |
| O4 rk23-fp32-small | 1,642 | 1,600 |
| O4 rk23-fp64-demag | 1,404 | 1,350 |
| O4 rk23-fp64-no-demag | 1,978 | 2,269 |
| O4 rk45-fp64-demag | 1,137 | 1,007 |
| O4 rk45-fp64-no-demag | 1,767 | 1,545 |

- Wyniki O1 zmieniają się od nieznacznego spowolnienia do przyspieszenia. Nie dają podstaw do stwierdzenia powtarzalnego zysku. Dla O2 obie serie wskazują zysk rzędu 1,4× w mierzonym fragmencie.
- W próbach grupowania kroków FDM CUDA liczba synchronizacji sterowania spadła z 16 lub 4 do jednej, a największa różnica składowych w porównaniach dwóch sposobów wywołania GPU wyniosła 0. Stosunki median od 1,007 do 2,269 dotyczą wyłącznie badanych partii. Czas przy aktywnej demagnetyzacji zależy także od kosztu FFT.
- W FEM CPU z demagnetyzacją mediana wewnętrznego czasu rozwiązywania układu wyniosła 184,749 ms przy medianie całkowitej 236,280 ms. To ważne miejsce do dalszego profilowania przed optymalizowaniem kolejnych lokalnych redukcji.
- W O3 zredukowano liczbę kopiowanych bajtów pięciokrotnie. Stosunek czasu kopiowania zależy od pamięci podręcznej i obciążenia urządzenia. W O5 koszt przejścia między układami i rozmiar siatki mogą zniwelować korzyść.
- Dla małych siatek FDM CPU zastosowano próg pracy równoległej równy 4096 komórek również dla redukcji błędu i wejścia do puli Rayon. W próbie diagnostycznej test RK23 odnotował 9 alokacji podczas 587 przyjętych kroków. Po zmianie test obu metod RK23 i RK45 zaliczył zerowy budżet alokacji dla sprawdzanych wariantów SoA. Sam licznik procesu nie wskazuje miejsca każdej historycznej alokacji.

O1, O2 i O3 izolują operacje. O4 i O5 porównują wykonania na ustalonych obciążeniach. Wyniki nie określają przyspieszenia całej aplikacji, pełnego kosztu uzyskania zadanej dokładności na dowolnej siatce, szczytowej pamięci procesu ani wydajności wielu kart.

## Jak powtórzyć weryfikację

Uruchomić [zarządzany profil](../guides/docker-development-architecture.md) dla zarejestrowanego, czystego worktree z wolnym portem pętli lokalnej oraz potwierdzonym celem GPU. Recepta weryfikuje natywne biblioteki i uruchamia testy Rust oraz C++ przed publikacją pakietu. Port i cel poniżej odpowiadają maszynie pomiarowej.

```bash
export FULLMAG_DEV_CUDA_ARCHITECTURES=89-real FULLMAG_CUDA_ARCHITECTURES=89-real
just docker-dev-toolchain
just docker-dev "$PWD" 3697 "" required llg-cpu-cuda
python3 -B scripts/validate_llg_qualification_registry.py benchmarks/fem-llg/qualification-registry-v1.json --repo-root .
python3 -B scripts/resolve_llg_rk45_build_binding.py --repo-root . --verify-promoted-sources
```

[Sterownik prób](../../scripts/run_llg_dev_contract.py) sprawdza poprawność pojedynczych pomiarów i porównania. Czysty przebieg zapisuje dokładne bajty pomiarów i potwierdzenie zgodności danych przed i po wykonaniu. [Narzędzie aktualizacji](../../scripts/promote_llg_rk45_algebra_bundle.py) odrzuca zestaw niekompletny, zmieniony albo pochodzący z innego kodu. Sprawdzenie archiwum jest niezależne od aktywacji wpisów przez bieżącą kompilację.

### Przebiegi z 29 grudnia 2026

| Seria | Identyfikator uruchomienia | Commit pomiaru | Testy Rust |
|---|---|---|---:|
| Wcześniejsza | `91a6cd4ebba54c3d96c3beb7fcaa8c02` | `ef02e3fb68a04011a27a26914593097195c92813` | 190 |
| Do rejestru | `ed4b5235dedb406aa6d8361b2506dd31` | `8d08cb03ae1ce15c56176692353b0614af1b70f8` | 190 |

W obu przebiegach rejestr na wejściu nie zawierał jeszcze żadnej walidacji algebraicznej. Program poprawnie zgłosił `matched=0 total=10`. Po pierwszej aktualizacji rejestru kolejna próba zatrzymała się przed kompilacją. Atomowy zapis zmieniał uprawnienia na 0600 i uniemożliwiał odczyt przez użytkownika backendu. Po naprawie przetestowano zachowanie trybów 0644, 0640 i 0600, a następnie ponowiono pomiary z czystych źródeł. Druga seria jest podstawą zachowanego pakietu pomiarowego.

Po aktualizacji na commicie `5f876e5486c55a819597b59986a61a74b0aca38c` walidator sprawdził wszystkie wpisy i zgodność skrótów z kodem. Narzędzie używane podczas kompilacji zwróciło poprawne skróty kodu i artefaktu dla zmierzonej konfiguracji i odrzuciło brak konfiguracji oraz inną konfigurację. Kontrole źródeł objęły 210 testów Pythona i 120 podprzypadków, osobno 77 testów fizyki oraz 158 testów narzędzi budowania. Sprawdzono również pięć map dokumentacji naukowej i manifest transferów FDM.

**Stan po kontroli CI.** Dwa zadania wykryły ten sam nieaktualny test tekstowy w `crates/fullmag-runner/src/lib.rs`. Test wymagał bezpośredniego wywołania funkcji GPU. Wspólny obiekt natywny rozstrzyga urządzenie na podstawie wybranego silnika. Test sprawdza teraz obie gałęzie i zastosowanie wybranego planu przy dopasowaniu i kontynuacji. Zmiana dotyczy modułu testów. Cały plik wchodzi jednak do identyfikatora wejść. Skrót po tamtej poprawce wynosił `4719e14bf51c7d1455565e90b3f3aa03db1b75062e010c5f022f45914172fe06`. Poprzedni pakiet został odrzucony dla nowych źródeł. Osobno naprawiono przygotowanie obrazu FEM CPU do CI, w którym APT odczytywał powtórzone puste wiersze z indeksu Intela jako pakiet bez nazwy. Zmiana zachowuje wszystkie wiersze zawierające dane.

29 grudnia zabrakło miejsca na bezpieczne ponowienie pełnej kompilacji. Nowe próby wykonano 30 i 31 grudnia.

## Aktywacja RK45

Pomiar wykonano 30 grudnia, a aktywację potwierdzono 31 grudnia 2026 r. według czasu UTC. W profilu `llg-cpu-cuda` z wymaganym GPU sprawdzono dwa tryby kroku w pięciu konfiguracjach. FDM działał na CPU w FP64 oraz na CUDA w FP64 i FP32. FEM działał na CPU i CUDA w FP64. [Test rejestru](../../crates/fullmag-runner/src/timestep_qualification.rs) po ponownej kompilacji wypisał `LLG_RK45_BUILD_BINDING matched=10 total=10`.

| Seria | Commit | Próba | Dopasowane wpisy | Testy Rust |
|---|---|---|---:|---:|
| Pomiar do rejestru | `0a085326d0b9c66211ed5f690ef2cf4e7a702f4c` | `ca818b405d004e20bdcdebfc94fc8ad8` | 0/10 | 190 |
| Kompilacja z rejestrem i powtórzenie pomiarów | `5c5cc0d66e308a89edc46bdb2c1b18d80cdb903c` | `253c53d452cc4f148116fc67f6762032` | 10/10 | 190 |

W trakcie kwalifikacji do `master` weszły zmiany w FEM, API MicroLaba i obsłudze relaksacji FDM CUDA. Każda z nich zmieniła skrót wejść RK45. Serię do rejestru wykonano na drzewie plików identycznym z `c2ffeb1cbf5c4f444b4a0217a1925827de0c2a6b` z gałęzi `master`. Wcześniejsze wyniki zachowano w historii Git. Obie serie w tabeli zakończyły się powodzeniem. Miały różne kopie źródeł, ponieważ druga zawierała już [rejestr](../../benchmarks/fem-llg/qualification-registry-v1.json) i [nowy pakiet](../../benchmarks/fem-llg/qualification-evidence/llg-rk45-2026-12-30.json). Skróty wejść solvera i konfiguracji pozostały jednakowe.

| Dane | SHA-256 |
|---|---|
| Kopia źródeł do pomiaru | `33730055bf69eea0156276c3b1e88f5f636b42f5d3a10731898ba4eb193db1e6` |
| Kopia źródeł z rejestrem | `782a5e624de8bc0a29a06d741accd1db3445e1113c246fc7436b1077890a7aad` |
| Wejścia solvera | `d9a871106e06674ea72f41ad0f8101898ecc54d07c460ebfdc8371aa7e6580d4` |
| Konfiguracja kompilacji z obrazem narzędzi | `096de2f2d50306562b08983039d4d26dda27d51afe79e3cae76285f792366b2b` |
| Pakiet dowodów | `e181169a2bd9f27567b6ef0709ab7fffc0211382f2a0387f2386a3aad74592c5` |

W obu seriach odtworzono [wyniki dziesięciu prób](#dziesięć-prób-rk45), łącznie z liczbą przyjętych i odrzuconych kroków. W 11 porównaniach CPU–GPU na serię największa odległość wektorów wyniosła 8,818e-16 dla FP64 i 5,134e-7 dla CUDA FP32 względem CPU FP64. Wszystkie sześć wariantów GPU wykonało obliczenia na urządzeniu 0. Liczniki przejść na CPU, obliczeń na CPU w pętli i przesyłania w niej pełnych wektorów w obu kierunkach były zerowe.

Wynik dotyczy wyłącznie [walidacji algebraicznej](../../scripts/llg_rk45_algebra_scope.v1.json). [Kontrola powiązania](../../scripts/resolve_llg_rk45_build_binding.py) odrzuciła brak konfiguracji oraz inną konfigurację. Po zmianie wejść solvera lub konfiguracji nowe powiązanie wymaga ponownego pomiaru.
