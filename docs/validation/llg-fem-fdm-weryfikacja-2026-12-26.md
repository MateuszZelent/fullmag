# Naprawy LLG FEM i FDM. Dziennik weryfikacji

Prace wynikają z audytu LLG FEM/FDM z 26 grudnia 2026. [Plan prac](../superpowers/plans/2026-12-26-llg-fem-fdm.md) zapisano przed zmianami solverów w commicie `99b2005f92a80a4394ce33be96a415e1e80f3852`. Baza to `1b85d2575f8309794c0f85244ac1d9394e768d46`. Zakres obejmuje jawną ewolucję LLG w FEM i jednowarstwowym FDM. W trakcie pracy włączono zmiany `master` do `92465087bf14aff647d14f1a27b0f33253e3f897`. Commit `d89e9e9f86a23e0f996ed7872cac96479139b514` zachowuje zarówno tryb `llg-cpu-cuda`, jak i niezależny `fdm-distributed-demag-fft`. Poniższe testy dotyczą pojedynczej karty.

**Wynik** — końcowa, ósma próba potwierdziła poprawki w FDM CPU, FDM CUDA, FEM CPU i FEM CUDA. Przeszło 131 wybranych testów Rust, 15 kontraktów natywnych oraz porównanie FEM FP64. W FP64 maksymalne różnice wektorów makrospinu CPU–GPU wyniosły 3,51 × 10⁻¹⁶ w FDM oraz 1,12 × 10⁻¹⁵ w FEM. Rejestr kwalifikacji produkcyjnej pozostał bez zmian.

## Rozstrzygnięcia i regresje

### P1. Wynik obliczeń i wiarygodność dowodu

| ID | Zmiana | Co rozstrzyga test |
|---|---|---|
| L1 | FEM CPU i GPU przekazują stronę granicy do podetapów na końcu przedziału. W chwili skoku odświeżają pola obserwowane. | `qualify_pulse_edges_and_damping_updates` porównuje m i H dla obu krawędzi impulsu 0,1 T od 1 do 2 ps. Przypadek czasu lokalnego sprawdza również sumę `t + (t_b − t)` zaokrągloną poza granicę impulsu. |
| L2 | O akceptacji FEM CPU decyduje maksymalny lokalny błąd na swobodnych węzłach magnetycznych. Ważony RMS pozostaje w diagnostyce, również po korekcji. | `fem_adaptive_dt_contract` sprawdza duży błąd skupiony w jednym węźle, maski i mianownik normalizacji. `fem_rk_explicit_contract` sprawdza rodzaj normy zapisany po próbie. |
| L3 | W obu pętlach interaktywnych FDM CPU ostatnia próba RK45 ma własny limit. RK23 sygnalizuje niedozwolone skrócenie przed zmianą stanu. | Testy końca 1,5 fs przy dolnej granicy 1 fs sprawdzają zegar, przyrosty, kierunek m i stan po odmowie. Osobne testy AoS i SoA sprawdzają granice impulsu i utratę ważności historii. Dodatkowy impuls trwa 0,4 as, krócej niż tolerancja zapisu. |
| L8 | RK23 i RK45 CUDA w obu precyzjach liczą skalę i odchylenie normy z kandydata przed projekcją. Prawa strona nadal używa unormowanego wektora. | `adaptive_cuda_rejects_raw_norm_defect_before_projection` wymaga odrzucenia dużego błędu normy przy zablokowanym dt oraz niezmienionych czasu i m. Obejmuje zwykły krok i partię. |
| V1 | Walidator odtwarza rozwiązanie makrospinowe z α, γ₀, pola i czasu, a bilans liczy ponownie ze składników z uwzględnieniem ich znaków w J. Sprawdza też mod wymiany, szybki mod i stan przekazany z relaksacji. | Mutacje obejmują zerowy wektor, odwrócone znaki, fałszywy rząd zbieżności, brak spadku dt, sprzeczne energie i brak postępu zegara. |
| V2 | Rejestr sprawdza te same bajty, z których obliczono skrót, zgodność urządzenia, źródeł, zakresu i wyników. | Nagłówek z poprawnym skrótem jest odrzucany. Badanie zbieżności przy stałym kroku nie przenosi na niego kwalifikacji energetycznej kroku adaptacyjnego. |

### P2. Czas, diagnostyka i termika

| ID | Zmiana | Co rozstrzyga test |
|---|---|---|
| L4 | Oddzielna próba terminalna dla adaptacyjnego RK45 w FEM i FDM CUDA. Terminy zapisu nie udzielają zgody na krok poniżej minimum. | `qualify_bounded_rk45_stage_end`, `terminal_rk45_may_finish_with_a_subminimum_step` i testy interaktywne sprawdzają czas oraz zwykłe granice następnej propozycji. |
| L5 | Skończone przekroczenie limitu obrotu daje na GPU FEM skończony iloraz. Kontroler może zredukować dt. | `qualify_finite_spin_rotation_retries` sprawdza możliwość ponowienia próby po przekroczeniu limitu obrotu. |
| L6 | FDM CPU stosuje surową normę wysokiego rzędu w składniku względnym. | `rk23_relative_error_uses_raw_candidate_before_projection` i `relative_error_scaling_covers_raw_norms_and_projection_policies` sprawdzają skalowanie i projekcję. |
| L7 | Zmiana dt lub parametrów pola unieważnia historię ABM3. API CUDA odrzuca m.in. zmienny prąd cylindra Oersteda. | Skrócenie kroku po rozruchu, wymiana pola, błąd późnej fazy i impuls ukryty wewnątrz kroku. W dokumentacji opisano trzy kroki startowe i dwie ewaluacje RHS w kroku regularnym. |
| T1 | Wersja 2 generatora FEM CPU rozróżnia role ziarna i indeksu. | Sprawdzamy 100 × 100 par, powtarzalność i ponowne użycie losowania po zmianie dt w tej samej próbie. Historyczne trajektorie FEM CPU wymagają poprzedniej wersji generatora. |
| T2 | Kontynuacja Run → Run zachowuje rozstrzygnięte ziarno i indeks kolejnego przedziału. Zmiana ziarna lub wymiana stanu rozpoczyna nowy strumień. | Dzielony przebieg porównujemy z nieprzerwanym w obrębie tego samego urządzenia. Testy obejmują także inspekcję bez zmiany stanu, tożsamość checkpointu, zmianę ziarna w zachowanej sesji FEM oraz wyczerpanie licznika. |
| T3 | FDM CUDA zapisuje wybrane ziarno i licznik przyjętych przedziałów niezależnie od próbkowania wyników. | `cuda_thermal_entropy_replays_100_steps_independent_of_sampling` odtwarza przebieg ustalonym ziarnem z inną częstością zapisu. |
| D1 | Odczyt stanu FEM CPU i podetap składają tę samą prawą stronę, w tym momenty bezpośrednie i maski. | Zamrożony węzeł, niezerowy moment przy zerowym polu, niezależna obserwacja momentu transportowego i pola Oersteda oraz odtworzenie bufora sesji transportu spinowego. |
| D2 | Aktualizacja jednorodnego tłumienia dopuszcza α = 0 na CPU i GPU. | Aktualizacje 0 → 0 i 0,1 → 0, precesja bez tłumienia i odrzucenie niedozwolonych wartości. |
| D3 | Estymata FDM CUDA pochodzi z błędu pary osadzonej. Dla `max_err` wraca do skali bezwzględnej, w trybie zaawansowanym pozostaje znormalizowana. | `adaptive_cuda_reports_embedded_error_when_rotation_controls` rozdziela wpływ limitu obrotu i błędu całkowania. |
| V3 | Minimalna lista wymaganych operatorów GPU wynika z przypadku FEM z GMRES i Jacobim albo bezpośrednim rozwiązaniem cuDSS. | Usunięcie tej samej operacji ze wszystkich masek nie wystarcza do zaliczenia. |
| Dokumentacja | Przykład 0900 i kontrola eksportu rozróżniają żądanie `gpu` od potwierdzenia wykonania CUDA. | Test eksportu Python i weryfikacja źródeł dokumentacji. |

### P3. Koszt obliczeń

| ID | Wdrożenie i sposób weryfikacji |
|---|---|
| O1 | FEM CPU przechowuje raz złożone wagi węzłowe zależne od Mₛ. Ponowny import siatki lub materiału je unieważnia. Test kontroluje licznik złożeń i wartości pola. |
| O2 | FEM CPU pomija wyznaczanie maksimum dla niepełnej prawej strony. Wspólne obliczenie końcowe uwzględnia wszystkie momenty i ograniczenia. |
| O3 | W FDM CUDA ABM3 zachowuje uchwyty trzech pól historii oraz bufora roboczego. Próbna aktualizacja nie nadpisuje przyjętej historii. Kopia m na potrzeby cofnięcia służy też predyktorowi i korektorowi. Stan checkpointu nadal zawiera historię. |
| O4 | FDM CUDA ogranicza liczbę wywołań grafu w partii przed terminem wyjścia, z uwzględnieniem maksymalnego wzrostu dt. Test dla 32 kroków porównuje wynik, uruchomienia, synchronizacje i transfer sterowania dla dwóch rytmów zapisu. |
| O5 | Jeśli jedyną niejednorodną wielkością materiałową jest α, solver może zachować układ SoA. Test porównuje pole i RHS z AoS dla maski, STT, SOT oraz pola termicznego. |
| FEM CUDA | Pomiar liczników synchronizacji, bajtów sterujących i odczytów adaptacyjnych. Decyzja o przyjęciu nadal należy do dotychczasowego kontrolera. |

## Zmiany istotne przy aktualizacji

- Powtórzenie starej trajektorii termicznej FEM CPU wymaga poprzedniej implementacji generatora i zgodnej biblioteki standardowej. Przy powtarzaniu nowych wyników trzeba zachować wpisane w metadanych ziarno, licznik i wersję generatora.
- W wieloetapowym procesie CLI wiąże licznik z kontynuowaną magnetyzacją. Wartość `runtime_stream` jest pomijana przez serializację. Program Rust tworzący `ThermalSeedConfig` literałem ustawia `runtime_stream: None` przy nowym przebiegu. Publiczny skrypt Python nie musi wprowadzać tej zmiany.
- Użytkownicy bezpośredniego ABI z aktywnym zwrotnym momentem transportowym powinni wywołać `fullmag_fem_backend_snapshot_stats_with_sources_v1` z niezależnym źródłem dla każdej aktywnej funkcji zwrotnej. Zwykły odczyt bez bezpiecznego źródła momentu zwraca błąd. Adapter Rust przekazuje oddzielne obiekty na czas odczytu. Obserwacja może więc kosztować dodatkowe rozwiązanie transportu.
- Przy wyłączonej demagnetyzacji FDM CPU pomija nieaktywne pole w pamięci podręcznej podglądu. Jawne żądanie tego pola nadal zwraca błąd.

## Kontrole źródeł

- Po integracji z `master` przeszły 154 testy oraz 120 podtestów Pythona. Obejmują LLG, pola regionalne, termikę, walidatory, ABI siatki, sterownik prób i konfigurację CI. Osobny zestaw launchera zaliczył 155 testów i 91 podtestów.
- Sprawdzono kontrakt czasu LLG, mapy 0406, 0480, 0900, 0960 i 0995, a także 192 miejsca transferów FDM GPU wraz z testami mutacji manifestu. Rejestr zachowuje 10 wpisów `unvalidated`.
- Kwalifikacja produkcyjna wymaga oddzielnych dowodów. Skrót wejść uruchomionego pakietu i skrót kopii źródeł to różne identyfikatory. Przebieg deweloperski sam nie zmienia rejestru.

## Wykonanie natywne

Zarządzany backend grupy `fullmag-worktree-llg-repair-20261226-816ea50927626467` na WSL. Urządzenie 0 to NVIDIA GeForce RTX 4080 SUPER, compute capability 8.9, cel CUDA `89-real`. Wybrano profil `backend-dev` z wymuszeniem GPU. Tryb `llg-cpu-cuda` uruchamia testy Rust, następnie kontrakty natywne i próbę FEM na każdym urządzeniu. Błąd któregokolwiek zestawu blokuje publikację. Testy Rust używają filtrów nazw. Nie jest to cała macierz testów Fullmag.

### Co wykryto w kolejnych próbach

1. W próbie `7a65c0ed8ce94ef2be0522acb3761ba4` trzy testy nie przeszły. Ślad transportu zawierał stan początkowy i jeden krok. Poprawiona asercja sprawdza numery 0 i 1 oraz dokładny czas. Przy wznowieniu FEM porównywano skumulowane liczniki kopiowania z dwóch różnych sesji. Obecny test sprawdza zegar, geometrię, materiał i magnetyzację oraz brak dodatkowej pracy pętli przy terminalnym wznowieniu. Odczyt nieaktywnego pola w podglądzie CPU FDM wymagał poprawki kodu.
2. Przy wznowieniu `4804046c41a849839d54f8663a3554eb` dla kopii `ce4f189b5453a1a0758797b200d5c6b00b488fb24cac8e69f607ab86ab5d0f68` przeszło 5 testów CLI, 27 silnika i 80 z 81 uruchomionych testów runnera. Interaktywny FEM dostał w danych testowych jedną z czterech ścian czworościanu. Uzupełniono siatkę, zachowując walidację kompletności brzegu. Zidentyfikowano też stare założenia dotyczące przekazania sterowania w CUDA, liczby synchronizacji i ważności bufora `H_demag`. FEM GPU przeszedł indywidualną próbę FP64. FEM CPU zgłosił błąd na końcu impulsu, więc ten przebieg nie daje dowodu parytetu FEM.
3. Próba `07a4bbc2379449a9a7e4dfb5f3f3e149` dla kopii `d07cc7221c0a8c0b12c52e81a59ccadfb132de6dd66f80883ed353ed179101cf` potwierdziła pięć kontraktów FDM i indywidualną kwalifikację FEM GPU. Brakowało dwóch importów w nowym teście Rust i aktualizacji testu wywołań RK. W powtórzeniu Relax → Run na CPU przy czterech wątkach maksymalna różnica stanu wyniosła 1,11 × 10⁻¹⁶. Pomimo tych samych decyzji wystąpiły różnice ostatnich bitów w energii i miarach błędu. Tylko procesom porównującym bitowo replay FEM przypisano jeden wątek OpenMP i BLAS. Nie zmieniano kryteriów porównania ani ustawień użytkownika. Powtarzalność bitowa równoległych redukcji CPU pozostaje niepotwierdzona.
4. Próba `85a8d60d6b254b628e919e28ff9cb923` dla kopii `d671971e4876e332bff928d1a93865e977fbc198811fbde5da867a7905e50fe2` ujawniła wspólny błąd w FEM CPU. Po impulsie Heun dawał mᵧ = 0,007516987 zamiast 0,015033820. Czas końcowy i pole po wyłączeniu były prawidłowe, lecz zabrakło jednego z dwóch wkładów do całki. Drugi objaw to różnica między wznowionym i świeżym solverem dla tego samego stanu, ziarna 42 i początku losowania 100. W Rust przeszło 5 testów CLI, 28 silnika i 85 z 86 testów runnera. FEM GPU zaliczył próbę indywidualną.

### Co poprawiono po próbie czwartej

- `CpuPublishedFieldBuffers::swap_with` w `rk_step_transaction.cpp` zamieniał wektory z danymi roboczymi. Nowy wektor dziedziczył informację o ważnym polu, przez co na początku kroku solver mógł pominąć wyznaczenie pola regionalnego lub wektora szumu termicznego. Obecnie oba znaczniki tracą ważność. Po wycofaniu wracają pola, ich ważność, czas i wersja źródeł. Niezmienne pole Oersteda i pole demagnetyzacji utrzymywane do zaplanowanego odświeżenia pozostają dostępne bez kopiowania. Test `cpu_field_generations_keep_their_own_cache_metadata` obejmuje też ponowienie próby.
- Testy krawędzi pulsu sprawdzają H_eff oraz maksimum prawej strony **przed** odczytem pól. Wewnętrzny podetap zaokrąglony do prawego końca ma pobrać wartość od strony wnętrza przedziału. W FDM CPU próba przejścia przez ułamek ostatniego reprezentowalnego odstępu do zdarzenia jest odrzucana. W FEM akceptacja czasu przekraczającego odtworzoną sumę wymaga dokładnego trafienia w zaplanowane zdarzenie i zgodności z różnicą czasów.
- W interaktywnym FDM CPU zmiana metody lub początku przebiegu czasowego odświeża politykę kroku i unieważnia historię. Powrót po pauzie z tym samym źródłem zachowuje historię. W FEM ponowne użycie sesji z niezwiązaną entropią oznacza nowe losowanie ziarna. Jawna kontynuacja zachowuje ustalone ziarno.
- W FDM CUDA planer Rust ogranicza początkowe dt do dostępnego przedziału. Jeśli następna propozycja mogłaby przekroczyć cel, osobna partia otrzymuje już zmierzony czas i nowy limit. Przypadek testowy kończy się o jedną jednostkę ostatniego miejsca przed pierwszym lub drugim pełnym krokiem.

### Piąta próba i rozstrzygnięcie rozbieżności

Próba `d613f8a9e3414deb9cc39bb1fcd53359` dla kopii `342587a457035a6813f664ac0342bafa94b4ac72f75c588e95d87548e482842e` potwierdziła poprawkę pola w FEM. Przeszło 14 kontraktów natywnych, oddzielne próby FEM FP64 na CPU i GPU, 5 testów CLI, 29 testów silnika oraz 90 z 91 testów runnera. Pozostały dwie rozbieżności w narzędziach weryfikacji.

- Nowy test granicy o jeden odstęp reprezentacji zmiennoprzecinkowej w FDM wybierał FP32, pozostawiając w planie reguły precyzji dla FP64. Walidacja poprawnie zatrzymała tę próbę. Test tworzy teraz spójny plan w obu precyzjach.
- Walidator porównawczy FEM wymagał operacji przygotowania preconditionera także przy bezpośrednim rozwiązaniu układu demagnetyzacji. Dla tej siatki CUDA wybrała cuDSS i zwróciła maskę 4575. Walidator wymaga teraz wspólnych operatorów oraz dokładnie jednej z dwóch odpowiednich ścieżek. Nadal odrzuca utratę bitu wspólnego, obie metody jednocześnie, brak obu i niezgodne identyfikatory. Po poprawce porównanie tych samych dwóch plików zaliczyło kontrolę. Maksymalne różnice wyniosły 1,116 × 10⁻¹⁵ dla wektora makrospinu oraz 4,686 × 10⁻¹⁶ dla modu wymiany.

### Szósta próba i rozliczenie pamięci RK

W próbie `4223b8c931844e4f90e5cbca4305f5c4` dla kopii `eacdedebf9adf5f9c2fb5359191b0b0de1449978ab661a86bff2d5fc2da35ee4` przeszły wszystkie wybrane testy Rust (5 CLI, 29 silnika, 91 runnera), 5 kontraktów FDM, 9 kontraktów FEM i porównanie FEM CPU/GPU FP64. Wyniki fizyczne są poprawne w zakresie tych prób. Przy publikacji pakietu odrębny test `fem_cuda_rk_guard_contract` zgłosił błąd rozmiaru pamięci roboczej.

Dla pięciu węzłów i siedmiu podetapów test liczył 12 pól po 3 × 5 × 8 B, razem 1440 B. Funkcja `gpu_rk_workspace_allocate` dodatkowo przydziela jeden pakiet `GpuRkAttemptControlPacket` na GPU oraz jego kopię w przypiętej pamięci hosta. Prawidłowa suma VRAM to **1488 B**. Poprawiona kontrola wymaga dokładnie 48 B na urządzeniu poza polami oraz sprawdza własność i zwolnienie obu buforów. W rozliczeniu VRAM pomija się kopię hosta. Odrębna kontrola kopiowania m oraz k₀ w transakcji pozostała bez zmian. Rozszerzono też macierz przerwań FDM CUDA o regularny krok ABM3 po trzech krokach rozruchowych na każdej z dwóch precyzji.

## Siódma próba na CPU i GPU

Próba `43c43c589110450680de2bb3d87edaa0` zakończyła się **sukcesem**. Backend zbudował i opublikował pakiet w grupie zadania. Usługi API i runtime osiągnęły stan gotowości. Obie ścieżki GPU potwierdziły wykonanie CUDA bez zastąpienia obliczeń przez CPU. Weryfikacja obejmuje przypadki opisane poniżej.

- Rozstrzygający identyfikator kopii źródeł to SHA-256 `5ca5e5acb5939dcd60d3a5e605ea7b981a69ee467a9d6a93a4429715c31c8127`. W chwili wykonania dwa ostatnie rozszerzenia testów były w drzewie roboczym. Odpowiadający im kod i testy są w commicie `299a4ecf90d2804063e41ce9735a782d757067c0`. Dokumentację wyników uzupełniono po przebiegu.
- Przeszło **125 testów Rust**. Filtry wybrały 5 testów CLI, 29 testów silnika oraz 91 runnera. W bibliotece IR filtry nie wybrały żadnego testu. Serializację ustawień termicznych sprawdzają też testy CLI.
- Przeszło **15 kontraktów natywnych**. Pięć dotyczy FDM, dziewięć FEM w zestawie LLG. Ostatni test `fem_cuda_rk_guard_contract` sprawdził również alokacje, ważność obserwacji i koszt wycofania kroku. Raport próby `16838651538e43bebee549fe89385d8d` zakończył się wynikiem `FEM CUDA RK guard contract PASS`.
- Dodatkowo przeszły dwa wykonania FEM FP64, dwa niezależne sprawdzenia plików oraz kontrola zgodności CPU/GPU. W FDM FP64 test makrospinu sprawdził `cuda_fdm`, komplet operatorów na urządzeniu, brak rozbieżności decyzji i zerową liczbę przejść na CPU. Dla FP32 oraz FP64 sprawdzono między innymi dopuszczalne granice czasu, surową normę kandydata i przerwania ABM3. Próby FP32 nie zastępują pełnej kwalifikacji wszystkich kombinacji.
- Zachowane wyniki mają następujące skróty SHA-256.

| Plik | SHA-256 |
|---|---|
| `cpu.json` | `36ce0af9b8dc80ee8333c57e269f15ef99802ea0d3bcdd4f0ebe4beb418257cf` |
| `gpu.json` | `b76d219c9567e94d3a6147570a6affdb0998b2b803704915af96b54ba814cc22` |
| `parity.json` | `a4c3e12fb9fffc986d00398764ba347a6a06617aaa988bed32f616f22ad1b16f` |

### Szczegółowe wyniki FEM FP64

Dla każdej wartości α porównano wektor po 2 ps z rozwiązaniem analitycznym. Błędy częstości i tłumienia są względne. Wektor m jest bezwymiarowy.

| Urządzenie | α | Przyjęte / odrzucone | Błąd wektora | Odchylenie normy | Błąd częstości | Błąd tłumienia |
|---|---:|---:|---:|---:|---:|---:|
| CPU | 0,1 | 207 / 0 | 7,280e-16 | 2,220e-16 | 9,509e-16 | 4,438e-14 |
| CPU | 1 | 206 / 0 | 4,586e-16 | 2,220e-16 | 4,708e-16 | 1,004e-14 |
| CPU | 10 | 205 / 0 | 8,006e-16 | 7,772e-16 | 2,476e-15 | 3,804e-14 |
| GPU | 0,1 | 207 / 0 | 5,237e-16 | 0 | 1,268e-15 | 6,339e-15 |
| GPU | 1 | 206 / 0 | 6,939e-16 | 0 | 1,569e-15 | 6,277e-15 |
| GPU | 10 | 205 / 0 | 5,551e-16 | 0 | 1,114e-15 | 2,536e-14 |

Dla modu wymiany zachowano wspólny czas końcowy 40 ps. Podano błąd zespolonej amplitudy. Rząd zbieżności wyznaczono z dwóch najdrobniejszych kroków.

| Urządzenie | 2 ps | 1 ps | 0,5 ps | Rząd zbieżności |
|---|---:|---:|---:|---:|
| CPU | 3,081e-3 | 7,107e-5 | 1,949e-6 | 5,1884 |
| GPU | 3,081e-3 | 7,107e-5 | 1,949e-6 | 5,1884 |

| Szybki mod | Pierwsze dt [s] | Odrzucenia | Przyjęte dt [s] | Przyjęte η | Amplituda po / przed |
|---|---:|---:|---:|---:|---:|
| CPU | 1,000e-9 | 4 | 8,349e-13 | 0,57819 | 0,76703 |
| GPU | 1,000e-9 | 4 | 8,349e-13 | 0,57819 | 0,76703 |

| Relax → Run | Pierwsze dt [s] | ΔE [J] | Tolerancja [J] | Powtórzenie śladu decyzji |
|---|---:|---:|---:|---|
| CPU | 1,000e-15 | 9,557e-33 | 8,784e-32 | dokładne |
| GPU | 1,000e-15 | 2,407e-35 | 8,784e-32 | dokładne |

Największa różnica CPU–GPU dla wektora makrospinu wyniosła **1,116e-15**, a dla modu wymiany **4,686e-16**. Po przejściu Relax → Run różnica przyrostów magnetyzacji na wspólnym przedziale wyniosła **4,351e-11**. Jest to norma różnicy wektorów, bez jednostki czasu.

Dla sprawdzonego kroku FEM żądano `strict_device`. Zapis wykonania wskazuje `cuda_fem`, GPU 0, maskę 4575 i 0 przejść na CPU. Potwierdzone operacje to `exchange`, `demag_rhs`, `demag_solve`, `demag_recovery`, `local_fields`, `llg_rhs`, `rk_stepper`, `reductions`, `direct_solve`. Liczniki pętli obliczeniowej wykazały 0 B CPU → GPU, 0 B GPU → CPU oraz 0 synchronizacji na hoście. Poniżej podano osobny pomiar sterowania.

### Niezależna kontrola fazy FEM

Z końcowych wektorów w plikach JSON przeliczyłem dodatkowo błąd fazowy, korzystając z odwzorowania stereograficznego. Dla stanu początkowego (0,6, 0, 0,8) i stałego pola H = 800 kA/m wzdłuż z zachodzi

$$
w(t) = \frac{m_x+i m_y}{1+m_z} = \frac{1}{3}\exp\left[(-\alpha+i)\frac{\gamma_0 H t}{1+\alpha^2}\right], \qquad \gamma_0 = 2{,}211\cdot 10^5\ \mathrm{m/(A\,s)}.
$$

Kontrola odtwarza m z części rzeczywistej i urojonej w oraz z jego modułu. Błąd fazowy to wartość bezwzględna argumentu ilorazu (mₓ + i mᵧ) / w(t). Jest niezależny od dodatniego czynnika 1 + m_z. Tabela zawiera maksima dla trzech wartości α. Przy tak małych błędach ostatnie cyfry zależą od kolejności operacji zmiennoprzecinkowych.

| Urządzenie | Błąd wektora | Błąd fazy [rad] |
|---|---:|---:|
| CPU | 8,455e-16 | 4,023e-16 |
| GPU | 6,087e-16 | 4,916e-16 |

### Pomiary czasu i dokładności

Każdy wiersz obejmuje pięć pomiarów po jednej rozgrzewce. Mierzymy pętlę kroków bez budowy modelu i eksportu końcowego. Wartość na 1 ns to mediana przemnożona przez iloraz 1 ns i rzeczywistego czasu trajektorii. Jest to przeliczenie liniowe krótkiej próby. Nie mierzono trajektorii o długości 1 ns.

- FDM FP64. Dziewięć kopii tego samego makrospinu, początkowo wzdłuż x, bez wymiany i demagnetyzacji. Pole 100 kA/m wzdłuż z. RK45 z `max_err = 1e-6` przyjmuje 100 kroków po 1 ps.
- FEM FP64. Czworościan o czterech węzłach, jednorodny stan początkowy (0,6, 0, 0,8), pole 800 kA/m wzdłuż z. RK45, α = 0,1. Pełny test dokładności obejmuje też α = 1 i 10.

| Wariant | Czas fizyczny | Kroki | Min / mediana / maks. [ms] | Przeliczenie [s/ns] | Maks. błąd wektora względem rozwiązania analitycznego |
|---|---:|---:|---:|---:|---:|
| FDM CPU | 100 ps | 100 | 165,0 / 178,8 / 185,5 | 1,788 | 1,322e-14 |
| FDM CUDA | 100 ps | 100 | 91,50 / 112,4 / 128,7 | 1,124 | 1,342e-14 |
| FEM CPU | 2 ps | 207 | 2,669 / 2,735 / 3,270 | 1,368 | 7,280e-16 |
| FEM CUDA | 2 ps | 207 | 272,7 / 290,8 / 364,2 | 145,4 | 5,237e-16 |

Maksymalna różnica między wektorami FDM CPU i CUDA wyniosła 3,511e-16. Dla każdej powtórki silnik CPU zgłosił 601 obliczeń prawej strony. CUDA zaoszczędziła 99 obliczeń dzięki ponownemu użyciu pochodnej końcowej. W tym pomiarze FDM na obu urządzeniach każdą próbę przyjęto za pierwszym razem.

| Czas pętli [ms] | 1 | 2 | 3 | 4 | 5 |
|---|---:|---:|---:|---:|---:|
| FDM CPU | 171,33065 | 178,81849 | 185,54547 | 183,82750 | 164,99536 |
| FDM CUDA | 110,17459 | 122,51995 | 128,69228 | 112,36593 | 91,50438 |
| FEM CPU | 2,69167 | 2,73539 | 3,26979 | 2,78718 | 2,66938 |
| FEM CUDA | 290,83371 | 299,20274 | 272,74315 | 364,18912 | 279,62495 |

### Transfery i synchronizacje

| Zapis FDM CUDA | Przyjęte kroki | Uruchomienia grafu | Synchronizacje kończące partie | Sterowanie GPU → CPU [B] |
|---|---:|---:|---:|---:|
| Co krok | 32 | 32 | 32 | 5376 |
| Co 16 kroków | 32 | 32 | 2 | 4176 |

W obu wariantach próby FDM sprawdzamy ten sam wektor końcowy i czas. Liczba wywołań grafu odpowiada liczbie kroków. Zmiana rytmu zapisu zmienia liczbę synchronizacji partii. To porównanie dwóch konfiguracji tej samej wersji.

Na każdy zaakceptowany krok FEM GPU przypadają dwie synchronizacje sterowania, 48 B danych kontrolnych GPU → CPU i jeden odczyt decyzji adaptacyjnej. Liczniki dotyczą sterowania. Weryfikacja transferów pól obliczeniowych jest odrębna.

W siódmej próbie dla dziewięciu makrospinów FDM mediana na GPU była o 37% niższa od mediany CPU. W ósmej wynik się odwrócił. Dla pojedynczego czworościanu FEM najszybsze było CPU. Prób nie należy ekstrapolować na duże siatki ani porównywać czasu FEM z FDM, bo różnią się pole, siatka i czas symulacji.

## Ósma próba po kontroli CI

[Pełny zestaw testów runnera w CI](https://github.com/MateuszZelent/fullmag/actions/runs/51949333933/job/160617701453) wykrył regresję obsługi czasu FDM CPU przy zadanym odkształceniu. Dla wewnętrznej krawędzi 2,5 × 10⁻²³ s i minimum 10⁻²² s ogólna obsługa granicy LLG zgłaszała błąd przed kontrolą zegara mechaniki. Mogła też przeplanować sąsiadujące kroki RK23. W tej ścieżce solver znów przycina proponowany krok do zdarzenia i oddaje decyzję funkcji `check_mechanical_interval`. RK45 nadal dopuszcza krótki koniec fizycznego etapu. Warunki istniejącego testu pozostały bez zmian.

Próba `33489c9cd7064f9e9722e4fab104f7e3` zakończyła się **sukcesem** w tej samej grupie i na tym samym GPU. Kopia źródeł ma SHA-256 `4c4d003189b97a6a4d862c8e749ce63ae134c9cdea8d9b3b481716865de97aab`. Poprawka oraz rozszerzenie zestawu testów są w commicie `42e130561dc3fac9be6e22aeea9bc9279c7cc371`.

- Przeszło wszystkich sześć przypadków `coupled_fdm_prescribed_strain_*`, w tym `coupled_fdm_prescribed_strain_respects_adaptive_endpoint_policy`. Łącznie 5 testów CLI, 29 testów silnika i 97 testów runnera. Kontrola konfiguracji launchera po zmianie filtra objęła 45 testów i 4 podtesty.
- Ponownie przeszło 5 kontraktów FDM i 10 kontraktów FEM, w tym test pamięci RK (`e5eab8ec9ee74456aa09e21dda0cb00d`), oba wykonania FEM FP64, walidacja artefaktów i porównanie CPU–GPU. W każdym z trzech plików JSON w stosunku do siódmej próby zmieniło się wyłącznie pole `source_identity`. Powyższe tabele dokładności, rzędu zbieżności, energii i błędu fazy dotyczą więc także ósmej próby.
- Maksymalne błędy FDM i różnica CPU–GPU pozostały takie same. Sprawdzono ponownie 32 uruchomienia grafu i odpowiednio 32 lub 2 synchronizacje. W FEM na GPU nadal przypadały dwie synchronizacje sterowania, jeden odczyt i 48 B na krok.

| Plik końcowy | SHA-256 |
|---|---|
| `cpu.json` | `0f2ad268dd27bc8aebbfdc59b599a1f25eeca7052a3a3b60733c3bbf35d27f9b` |
| `gpu.json` | `6e028ac820edf8b76605b63e63a6650d45fd5fd78c64cc2489ea2f99e045ede5` |
| `parity.json` | `13d0aa46d214f54906231772c6f9205511335603af4713527fa9ba73f5e59736` |

### Powtórzenie pomiarów po korekcie

Te same małe przypadki, jedna rozgrzewka i pięć powtórzeń w każdym wariancie.

| Wariant | Czas fizyczny | Kroki | Min / mediana / maks. [ms] | Przeliczenie [s/ns] | Maks. błąd wektora względem rozwiązania analitycznego |
|---|---:|---:|---:|---:|---:|
| FDM CPU | 100 ps | 100 | 160,9 / 166,0 / 172,5 | 1,660 | 1,322e-14 |
| FDM CUDA | 100 ps | 100 | 78,57 / 194,7 / 243,7 | 1,947 | 1,342e-14 |
| FEM CPU | 2 ps | 207 | 2,668 / 2,751 / 2,822 | 1,376 | 7,280e-16 |
| FEM CUDA | 2 ps | 207 | 210,6 / 468,4 / 490,4 | 234,2 | 5,237e-16 |

| Czas pętli [ms] | 1 | 2 | 3 | 4 | 5 |
|---|---:|---:|---:|---:|---:|
| FDM CPU | 163,40357 | 160,93266 | 165,99468 | 172,51831 | 169,55430 |
| FDM CUDA | 78,56769 | 78,74583 | 209,74496 | 243,72264 | 194,67188 |
| FEM CPU | 2,82236 | 2,66828 | 2,69400 | 2,77187 | 2,75105 |
| FEM CUDA | 210,60720 | 212,82360 | 468,37347 | 490,36192 | 470,89748 |

Mediana czasu FDM CUDA zmieniła się ze 112,4 do 194,7 ms, a CPU ze 178,8 do 166,0 ms. W drugiej serii pojedyncze czasy GPU rozciągają się od 78,57 do 243,7 ms. Sprzęt nie był zarezerwowany do wyłącznego profilowania. Nie przypisuję rozrzutu konkretnej przyczynie. Obie serie potwierdzają redukcję liczby synchronizacji przy rzadszym zapisie. Do porównania szybkości wersji potrzebne są naprzemienne pomiary na tej samej, odizolowanej maszynie.

## Co ograniczają te wyniki

- Dla ABM3 w jednowarstwowym FDM CUDA liczba skalarów kopiowanych na urządzeniu do zabezpieczenia stanu i obsługi predyktora zmalała z 15N do 3N na próbę. Dla miliona komórek są to odpowiednio 120 i 24 MB w FP64 oraz 60 i 12 MB w FP32. Wynik pochodzi z rozmiaru buforów i kontroli liczników. Nie jest pomiarem całego ruchu pamięci, który obejmuje też obliczenia pól, ewentualny powrót po błędzie i operacje wielowarstwowe. Macierz przerwań sprawdza punkty odpytywania w kroku startowym i regularnym, w tym po predyktorze i korektorze. Osobna próba po 1, 3 i 4 krokach wstrzykuje błąd po integracji, po czym porównuje m i wynik ponowienia z czystym przebiegiem.
- Koszt O1 obejmuje trwałą tablicę wag po 8 B na węzeł. Testy O1, O2 i O5 potwierdzają ponowne użycie danych, usunięcie zbędnej redukcji lub wybór układu SoA i zgodność wyników. Brakuje osobnych pomiarów czasu każdej z tych zmian w porównaniu z wersją sprzed audytu. Nie zmierzono szczytowej pamięci ani pełnego profilu demagnetyzacji na dużej siatce.
- Dla termiki testy dotyczą rozdzielenia losowań, ponowień, ziarna i podziału na etapy wewnątrz danej realizacji. Generatory różnią się między urządzeniami. Nie przeprowadzono długich badań wariancji ani autokorelacji. Zapisany stan procesu termicznego nie przywraca całej historii kontrolera kroku adaptacyjnego po dowolnej pauzie UI. Na CPU odtworzenie może rozpocząć się od `dt_initial`.
- Kontrolę przekroczenia granicy o jeden odstęp reprezentacji FDM CUDA wdrożono w planerze Rust. Osobne wywołanie niskopoziomowego ABI z pominięciem tego planera nadal może dopuścić tak małe przekroczenie w `backends/fdm/gpu/cuda/runtime/adaptive_graph.cu`. Weryfikacja obejmuje publiczną ścieżkę solvera przez Rust.
- L1 obejmuje krawędzie regionalnego pola Zeemana. Oddzielny model impulsu SOT w `backends/fem/cpu/mfem/interactions/sot.cpp` ma własną tolerancję czasu i nie otrzymuje tej samej informacji o stronie zdarzenia. To obserwacja z przeglądu źródeł poza zakresem L1. Wpływ na wynik SOT wymaga odrębnego testu.
- Wnioski dotyczą badanych rozmiarów, precyzji i planów. Nie badano tu całego stosu GUI, wielu kart ani ciągłości szumu w wielowarstwowym MTJ. Pomiary całej pętli na CPU oraz GPU po zmianach nie wyznaczają przyspieszenia względem kodu sprzed audytu.

## Jak powtórzyć

Uruchomić z zarejestrowanego checkoutu WSL przez ścieżkę Docker DEV projektu, z przygotowanym środowiskiem i wolnym portem pętli zwrotnej. Poniższe wartości odpowiadają użytej karcie i trasie sieciowej. Przed ponownym użyciem sprawdzić architekturę, dostępność portu i brak kolizji podsieci. Ostatni argument polecenia można pominąć, gdy Docker przydziela wolną podsieć automatycznie.

```sh
export FULLMAG_DEV_CUDA_ARCHITECTURES=89-real FULLMAG_CUDA_ARCHITECTURES=89-real
just docker-dev-toolchain
just docker-dev "$PWD" 3597 "" required llg-cpu-cuda 10.246.39.112/28
```

Lista filtrów Rust leży w `Makefile` w sekcji `llg-cpu-cuda`. Próby natywne i zapis artefaktów kontroluje `scripts/run_llg_dev_contract.py`. Do ponownego porównania zachowanych plików służy poniższe polecenie wykonane z katalogu repozytorium. Zmienna `RESULTS` wskazuje katalog z oryginalnymi plikami `cpu.json` i `gpu.json`.

```sh
python3 -B scripts/compare_fem_llg_time_domain_qualification.py \
  --cpu "$RESULTS/cpu.json" --gpu "$RESULTS/gpu.json" \
  --output "$RESULTS/parity-recomputed.json"
```

### Kontrole bez uruchamiania solvera

Poniższe dwa zestawy używają Pythona z zależnościami testowymi projektu. Pierwszy obejmuje kontrakty fizyczne, sterownik prób i konfigurację CI. Drugi sprawdza launcher. W sesji kontrolnej drugą grupę uruchomiono w Pythonie 3.10, udostępniając `tomli` pod nazwą `tomllib`. Poniższe polecenie zakłada Python 3.11 lub nowszy z wbudowanym `tomllib`.

```sh
PYTHONPATH=packages/fullmag-py/src:scripts python3 -B -m pytest -q -p no:cacheprovider --tb=short \
  packages/fullmag-py/tests/test_llg_solver_contract.py \
  scripts/test_compare_fem_llg_time_domain_qualification.py \
  scripts/test_validate_llg_qualification_registry.py \
  scripts/test_validate_fem_periodic_antidot_llg_qualification_runtime.py \
  packages/fullmag-py/tests/test_regional_thermal_roundtrip.py \
  packages/fullmag-py/tests/test_regional_field_drive.py \
  scripts/test_validate_fem_llg_time_domain_qualification.py \
  scripts/test_validate_fem_regional_field_drive_rk_order.py \
  scripts/test_collect_fem_regional_field_drive_rk_order.py \
  scripts/test_query_fem_mesh_abi.py \
  scripts/test_run_llg_dev_contract.py \
  scripts/test_bootstrap_workflow_contract.py

PYTHONPATH=scripts python3 -B -m pytest -q -p no:cacheprovider --tb=short \
  scripts/test_backend_native_contracts.py \
  scripts/test_docker_native_contract_integration.py \
  scripts/test_docker_dev_up.py \
  scripts/test_just_orphan_recovery_shell.py \
  scripts/test_backend_dev_build_policy.py \
  scripts/test_docker_volume_dev_runtime_state.py

python3 -B scripts/check_llg_time_domain_contract_docs.py
python3 -B scripts/validate_llg_qualification_registry.py benchmarks/fem-llg/qualification-registry-v1.json
python3 -B backends/fdm/tests/generate_fdm_gpu_transfer_manifest.py --check --self-test
```

Dla kontroli wyników należy sprawdzić zgodność `source_identity.source_snapshot_sha256` pomiędzy plikami, skróty plików oraz identyfikatory rzeczywiście wykonanych operatorów. Porównanie należy wykonywać wewnątrz jednej próby. Dla siódmej i ósmej próby oczekujemy `status = pass`, `precision = fp64`, `executed = cuda_fem`, `fallback_count = 0` i identycznych masek wymaganych i wykonanych operatorów urządzenia.
