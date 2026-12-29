# Plan wdrożenia napraw LLG dla FEM i FDM

**Cel.** Przywrócić kontrolę błędu i czasu fizycznego, wiarygodność pomiarów i odtwarzalność losowań, a następnie ograniczyć koszty obliczeń bez obniżenia dokładności.

**Zakres.** Audyt LLG z 26 grudnia 2026, punkty L1–L8, T1–T3, D1–D3, V1–V3, rozbieżności dokumentacji i O1–O5 oraz synchronizacja FEM CUDA. Baza `1b85d2575f8309794c0f85244ac1d9394e768d46`. Plan dotyczy ewolucji LLG w czasie. LLB, praca wielowarstwowa, relaksacja i dynamika sprzężona mają zachować dotychczasowe odrębne kontrakty.

**Architektura.** Python zachowuje intencję w ProblemIR. Rust wybiera realizację i harmonogram, obsługuje wyniki oraz kontynuację. FDM CPU używa referencyjnego silnika Rust, FDM CUDA natywnych kerneli, FEM natywnego C++ MFEM oraz CUDA. Decyzja o przyjęciu próby należy do integratora. Obowiązują [0960](../../physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md), [0920](../../physics/0920-regional-time-domain-field-drive.md), [0480](../../physics/0480-fdm-higher-order-and-adaptive-time-integrators.md), [0995](../../physics/0995-fdm-fixed-step-abm3.md) i [0406](../../physics/0406-thermal-noise.md). W razie konfliktu zasad kroku z historycznym testem za punkt odniesienia przyjmuję 0960.

**Zasady wykonania.** Pracować w jednym zarejestrowanym worktree, według procedury `executing-plans`. Przed zmianą numeryki uściślić odpowiednią notę naukową. Najpierw utrwalić kontrprzykład, potem wdrożyć i sprawdzić poprawkę. Dla każdego zakończonego fragmentu przejrzeć diff, wykonać kontrole i zapisać osobny commit. Zaliczone pozycje dotyczą zakresu testów opisanego w [dzienniku weryfikacji](../../validation/llg-fem-fdm-weryfikacja-2026-12-26.md). Dziennik wskazuje także ograniczenia pomiarów i różnice względem pierwotnych założeń. Ostatni punkt obejmuje działania po utworzeniu PR.

## Najważniejsze scenariusze do sprawdzenia

- W chwili skoku obserwacja pola i ostatni podetap całkowania wymagają różnych wartości. Sprawdzić również przesunięcie początku etapu.
- Błąd w jednym małym elemencie nie może zostać rozcieńczony przez powietrze, zamrożone węzły lub objętość reszty próbki.
- Krótki koniec fizycznego etapu, termin zapisu i granica wymuszenia są odrębnymi zdarzeniami. Kontrolować też cofnięcie odrzuconej próby.
- Powtórzenie próby termicznej ma zachować losowanie. Kontynuacja trajektorii ma przejść do następnego losowania.
- Zgodny skrót dowodzi identyczności pliku. Zawartość dowodu musi przejść niezależne kontrole fizyczne.

## Etap 1. Izolacja i dane odniesienia

- [x] Potwierdzić bazę i zarejestrować worktree. Przypisać grupę Compose do źródeł i port loopback. Zachować obce wyniki, wolumeny i pracę na master.
- [x] Sprawdzić środowisko i przygotować narzędzia. Host WSL ma GPU o compute capability 8.9, cel DEV to `89-real`. Wybrano port 3597. Sukces obrazu narzędzi nie kwalifikuje solvera.
- [x] Utrwalić małe deterministyczne testy zgodne z parametrami audytu. Przy porównaniach rejestrować faktycznie wybrany silnik, precyzję, czas, wektor, odrzucenia i przyczynę zatrzymania.

## Etap 2. P1 — najpierw przypadki zmieniające wynik

### Zadanie 1. V1 i V2 — jakość dowodów

- [x] V1–V2. W `scripts/test_validate_llg_qualification_registry.py` i testach walidatora odtworzyć zerowe m z deklarowanym błędem 0, ujemne miary, sprzeczny bilans pracy i promocję nagłówka z poprawnym skrótem.
- [x] V1. W `scripts/validate_fem_llg_time_domain_qualification.py` przeliczać normę i resztę ΔE − Wźr − Wnc + Edys w J. Sprawdzić skończoność, nieujemność i zgodność z deklaracją, z uwzględnieniem zaokrągleń. Wymagać kontroli fizycznych dla właściwego zakresu.
- [x] V2. W `scripts/validate_llg_qualification_registry.py` powiązać faktyczny plik, dane źródeł i weryfikację przypadku z wpisem. Przy braku dowodu nie przyznawać kwalifikacji. Zachować poprawny przypadek pozytywny i nie promować wpisów historycznych.

### Zadanie 2. L1 i L2 — FEM na obu urządzeniach

- [x] L1. W `backends/fem/cpu/mfem/integrators` i `backends/fem/gpu/cuda/integrators/rk` przenieść informację o granicy przedziału do ewaluacji regionalnego impulsu. Koniec kroku używa lewej granicy, obserwacja i początek kolejnego prawej. Zachować czas rzeczywisty i unieważnienie FSAL. Sprawdzić obie krawędzie Heuna i RK, także zegar lokalny.
- [x] L2. W `rk_explicit_step.cpp` i `adaptive_dt.cpp` stosować maksimum aktywnych lokalnych estymatorów dla max_err. Zachować RMS jako diagnostykę oraz określić jednoznacznie zachowanie tolerancji zaawansowanej, także przy rtol=0. Sprawdzić ponowne decyzje po korekcjach, maski i metryki.
- [x] Regresje w `backends/fem/tests`. W polu 0,1 T od 1 ps do 2 ps m(1 ps) pozostaje na osi x. Przy jednym zaburzeniu 2 razy większym od limitu wśród 100 równych wag próbę trzeba odrzucić mimo RMS=0,2.

### Zadanie 3. L3 — zegar FDM CPU

- [x] L3. W `crates/fullmag-runner/src/interactive_runtime.rs` i `fdm/cpu/reference.rs` zachować ograniczenie końca dla obu interaktywnych wejść i ścieżki bez UI. W `crates/fullmag-engine/src/fdm/cpu/integrators.rs` pilnować wariantów AoS i SoA. Używać istniejącej pojedynczej próby terminalnej RK45. RK23 ma zaplanować legalny krok lub zakończyć się błędem bez przekroczenia granicy.
- [x] Dla dt_min=1 fs, dt_max=2 fs i końca 1,5 fs porównać czas, sumę dt, fazę i ostatni zapis. Sprawdzić stan po błędzie, pauzę i brak zmiany zwykłych kroków.

### Zadanie 4. L8 — normy CUDA przed projekcją

- [x] L8. Dla RK23 i DP45, FP32 i FP64, w `backends/fdm/gpu/cuda/integrators/llg_*fp*.cu` oraz `runtime/adaptive_metrics.cuh` przekazać długość surowego kandydata do skali względnej i defektu normy. Zachować projekcję dla RHS, maski, graf oraz zwykłe kroki. Unikać nowego transferu do hosta.
- [x] Zaktualizować `backends/fdm/tests/adaptive_error_reduction_contract.cpp` i test numeryczny. Dla H=200 kA/m, α=0,1, γ₀=221100 m/(A·s), h=3 ps i norm_tolerance=1e-6 sprawdzić odrzucenie przy odchyleniu 3,196 limitu, mimo η≈0,486 dla atol=1e-4.

## Etap 3. P2 — spójność decyzji, historii i diagnostyki

### Zadanie 5. L4–L7 — końce kroków i historia

- [x] L4. W `crates/fullmag-runner/src/fem/relax/llg_overdamped.rs`, `native_fem.rs`, API FEM, kontrolerach natywnych i `fdm/gpu/cuda/execute.rs` oznaczyć krótki koniec RK45. Wykorzystać istniejące decyzje dla ograniczonego przedziału. Sprawdzić η poniżej, na i powyżej jedności, bez zmiany dolnego ograniczenia kolejnych propozycji. W partii CUDA odróżnić zapis od końca fizycznego.
- [x] L5. W `backends/fem/gpu/cuda/integrators/rk/adaptive_error_kernels.cu` zachować skończony iloraz kąta. Dla θ=0,066 rad, limitu 0,04 rad i dostępnego mniejszego dt wymagać ponowienia. Dla NaN przerwać.
- [x] L6. W FDM CPU dla skali z rtol użyć normy przed projekcją w AoS i SoA. Odtworzyć przykład sinusoidalny z η≈0,99708 i sprawdzić ścieżki bez projekcji i bez rtol.
- [x] L7. W obu `llg_abm3_fp*.cu` i obsłudze zmian źródeł unieważniać historię przy zmianie kroku poza tolerancją 1e-12 lub zmianie fizyki. Obsłużyć nieobsługiwane zdarzenia w ABI bez pomijania impulsu. Sprawdzić 3h + 0,95h, podmianę pola oraz odtworzenie po błędzie. Uzgodnić opis trzech kroków startowych i dwóch RHS w kroku regularnym z kodem.

### Zadanie 6. T1–T3 — termika

- [x] T1. W `backends/fem/cpu/mfem/interactions/thermal_brown_sampler.cpp` rozdzielić klucz i licznik. Zidentyfikować wersję generatora. Sprawdzić 100 × 100 par, powtarzalność tej samej pary i brak identycznych sekwencji na przekątnej.
- [x] T2. W `crates/fullmag-cli/src/orchestrator.rs` oraz adapterach wykonania ustalić osiągalność T2. Przy ciągłym Run → Run zachować zaakceptowany licznik i ziarno w obrębie tego samego procesu stochastycznego. Rozróżnić zmianę ziarna, restart, odzyskiwanie i celowo niezależne zadania. Porównać 2N z N+N na tej samej realizacji.
- [x] T3. W `crates/fullmag-runner/src/fdm/gpu/cuda/native.rs`, `execute.rs` oraz `artifacts.rs` zapisać faktycznie użyte ziarno z entropii i licznik przyjętych przedziałów niezależny od liczby zapisanych próbek. Odtworzyć stałym ziarnem i porównać 100 kroków z dwoma częstotliwościami próbkowania.

### Zadanie 7. D1–D3, V3 i dokumentacja

- [x] D1. W `backends/fem/cpu/mfem/runtime/snapshot.cpp` złożyć te same aktywne momenty i ograniczenia, co w podetapie, bez przesuwania stanu. Sprawdzić zamrożony węzeł i czysty moment bezpośredni.
- [x] D2. W `backends/fem/src/api.cpp` i `runtime_coefficients_upload.cpp` dopuścić skończone α=0 przy ponownym użyciu, odrzucić wartości ujemne i NaN. Dla przejść 0→0 oraz 0,1→0 sprawdzić precesję bez tłumienia.
- [x] D3. W FDM CUDA rozróżnić η od bezwzględnego błędu max_err. Dla η=0,25 i limitu 1e-6 oczekiwać 2,5e-7 w obu typach kroku. W trybie zaawansowanym zachować η.
- [x] V3. W `scripts/compare_fem_llg_time_domain_qualification.py` wyprowadzić minimum operatorów z zakresu kwalifikacji. Odrzucić jednoczesne usunięcie bitu ze wszystkich masek. Uzgodnić przykład 0900 i `scripts/check_llg_time_domain_contract_docs.py` z rozdzieleniem żądania GPU od wykonania CUDA.

## Etap 4. P3 — optymalizacje po zabezpieczeniu zachowania

### Zadanie 8. O1–O5 i FEM CUDA

- [x] O1. Zapamiętać wagi M_s w FEM CPU do następnej zmiany materiału. Unieważnić po zmianie siatki, maski lub M_s. Zmierzyć liczbę ponownych złożeń i porównać pole dla tego samego ziarna.
- [x] O2. Usunąć zbędne pierwiastki i redukcje przed dodaniem momentów. Zachować właściwą normę końcową i metryki D1.
- [x] O3. W `backends/fdm/gpu/cuda/runtime/context.cu` i ABM3 ponownie wykorzystać bezpieczną kopię stanu, ograniczyć kopiowanie historii, sprawdzić rollback po obu fazach i zmianę liczników D2D. Nie kasować kopii wymaganej przez innego konsumenta.
- [x] O4. Ograniczyć puste uruchomienia grafu i zwracane rekordy do bezpiecznej liczby prób w partii bez dodatkowego odczytu na każdy krok. Porównać gęste i rzadkie zapisy, zachować dokładność czasu oraz L4.
- [x] O5. Dla samego przestrzennego α sprawdzić trwałe SoA w `crates/fullmag-engine/src/fdm/cpu/fields.rs`, momenty, maski i termikę. Pozostałe warunki wykluczające SoA zostawić aktywne.
- [x] FEM CUDA. Zmierzyć pakiety sterujące, synchronizacje i transfery na przyjęty krok. Redukować pracę zbędną bez przesuwania odpowiedzialności za decyzję i bez utraty możliwości cofnięcia próby. Porównać stan po nieudanej próbie.

## Etap 5. Odbiór, integracja i zachowanie danych

### Zadanie 9. Sprawdzenie całości

- [x] Uruchomić `PYTHONPATH=packages/fullmag-py/src:scripts python3 -B -m pytest -q -p no:cacheprovider packages/fullmag-py/tests/test_llg_solver_contract.py scripts/test_compare_fem_llg_time_domain_qualification.py scripts/test_validate_llg_qualification_registry.py scripts/test_validate_fem_periodic_antidot_llg_qualification_runtime.py packages/fullmag-py/tests/test_regional_thermal_roundtrip.py packages/fullmag-py/tests/test_regional_field_drive.py` wraz z nowymi regresjami. Sprawdzić mapy źródeł i kontrakty dokumentacji.
- [x] Zbudować bieżące źródła w stałym backendzie grupy zadania przez `just docker-dev "$PWD" 3597` z urządzeniem GPU. Wykonać zarządzane próby FDM CPU, FDM GPU, FEM CPU i FEM GPU z jawnym żądaniem i kontrolą wykonania. Dla każdej zapisać wersję źródeł i wyniki, porównać z analityczną precesją i tłumieniem, krawędziami impulsu i kryteriami powyżej. Wykluczyć zastępowanie GPU przez CPU.
- [x] Zmierzyć koszt przy stałym czasie fizycznym i porównywalnym błędzie. Oddzielić rozgrzewkę. Docelowo pięć prób, mediana, rozrzut, liczba ocen RHS, odrzuceń i transferów. Brak sprzętowego wyniku oznaczyć jako niezweryfikowany.
- [x] Przejrzeć całość i zachować dowody w Markdown. Po włączeniu sześciu testów zadanego odkształcenia przebieg `33489c9cd7064f9e9722e4fab104f7e3` zakończył się pomyślnie na CPU i GPU. Zakres i granice pomiarów zawiera dziennik.

### Integracja po zapisaniu wyników

Wysłać gałąź i otworzyć PR do master, poczekać na wymagane kontrole oraz przegląd. Po scaleniu odświeżyć referencję bez dotykania obcej pracy i zamknąć wyłącznie środowisko zadania przez `just worktree-close`. Potwierdzeniem integracji są wynik PR i rekord `llg-repair-20261226-816ea50927626467` w rejestrze worktree. Przy przeszkodzie zapisać w nim status i konkretny krok wznowienia.
