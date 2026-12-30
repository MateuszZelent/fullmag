# Drugi etap napraw i kwalifikacji solverów LLG FEM i FDM

**Cel.** Usunąć trzy pozostałe ryzyka poprawności oraz zmierzyć zakres odtwarzalności, kwalifikacji i wydajności opisany w [poprzednim raporcie](../../validation/llg-fem-fdm-weryfikacja-2026-12-26.md). Baza `2b833fbe960431b266c999a7c2458287df30b684`. Wykonanie etapami według `executing-plans`. Przed zmianami numeryki uzupełnić noty fizyczne i utrwalić kontrprzykłady.

**Architektura i narzędzia.** Wspólny Python → ProblemIR → plan Rust. FDM CPU działa w silniku Rust, FDM CUDA w natywnym backendzie, FEM CPU i CUDA w C++/MFEM. Zachować rozróżnienie żądanego i wykonanego urządzenia. Obowiązują [0960 LLG](../../physics/0960-canonical-llg-time-domain-solver-and-qualification-contract.md), [0960 SOT](../../physics/0960-spin-torque-sign-units-and-prescribed-sot.md), [0406](../../physics/0406-thermal-noise.md) i [0480](../../physics/0480-fdm-higher-order-and-adaptive-time-integrators.md). Testy Rust i C++ podłączyć przez `Makefile` i `scripts/run_llg_dev_contract.py`. Uruchomić profil `llg-cpu-cuda` w grupie Docker wybranego worktree z GPU wymaganym i celem `89-real`. Weryfikować status wyjścia, tożsamość źródeł i konkretne wyniki.

**Stan wykonania.** Wyniki dla czterech realizacji, pomiary, kryteria akceptacji i ograniczenia zawiera [raport drugiego etapu](../../validation/llg-fem-fdm-kwalifikacja-2026-12-29.md). 30 grudnia ponowiono pomiary i [potwierdzono aktywację wszystkich dziesięciu wpisów RK45](../../validation/llg-fem-fdm-kwalifikacja-2026-12-29.md#aktywacja-rk45-30-grudnia-2026) na poziomie `algebra_validated` dla sprawdzonej wersji i konfiguracji. Identyczność bitową wielowątkowego FEM i przyspieszenie O1 oceniono doświadczalnie. Oba efekty nie były powtarzalne we wszystkich próbach.

## P1. Czas fizyczny i stan zaakceptowanego kroku

- [x] **SOT FEM.** W testach STT i jawnych metod RK w `backends/fem/tests` sprawdzić włączanie i wyłączanie impulsu, lokalny i absolutny czas, zdarzenia odległe o ułamki ps oraz zdarzenie po horyzoncie. Wspólny harmonogram i RHS CPU/CUDA mają pobrać lewostronną granicę dla końcowego podetapu kroku i prawostronną dla nowego kroku. Sprawdzić dokładny czas, stan po odcinku i inwalidację FSAL przy skoku.
- [x] **Pauza termiczna.** Prześledzić drogę od przechwycenia pauzy w CLI przez runner do stanu natywnego. Powiązać przyjęte pole, czas, licznik i realizację szumu z propozycją następnego kroku i historią regulatora. Oddzielić pauzę od nowego etapu. Odrzucić niespójny stan. Zestawić przebieg ciągły i wznowiony dla tego samego ziarna. Osobno sprawdzić regulator po zmianie dt i odrzuceniu próby na czterech realizacjach. Sprawdzić rzeczywiste przekazywanie stanu przez orkiestrator.
- [x] **FDM CUDA.** W `fdm_adaptive_endpoint_contract` wywołać ABI bez planisty Rust. Dla ostatniego kroku większego o 1 ULP od pozostałego czasu sprawdzić dokładne dojście do końca, brak dodatkowego kroku, liczniki i cofnięcie po odrzuceniu poniżej minimum. Skorygować ścieżki grafu adaptacyjnego i końca RK45 bez rozluźniania tolerancji błędu.

## P2. Granice kwalifikacji naukowej

- [x] **Termostat.** Dla rzeczywistych pól Browna na czterech realizacjach policzyć średnią, stosunek wariancji do przewidywanej przez FDT, korelację kolejnych losowań i składowych. Z góry ustalić liczebność, ziarna i przedziały akceptacji. Oddzielić próbki niezależne od ponowienia odrzuconego kroku.
- [x] **Wielowątkowy FEM.** Powtórzyć identyczne wejście w kilku niezależnych uruchomieniach. Zapisać rzeczywistą liczbę wątków, zgodność bitową i maksymalną różnicę. Osobno sprawdzić parytet CPU/GPU w tolerancji numerycznej. Sprawdzić kolejność redukcji w razie rozbieżności.
- [x] **P2, RKKY i MTJ.** Rozszerzyć testy na elementy drugiego rzędu, sprzężenie między warstwami i wielowarstwowe złącza. Sprawdzić, które konfiguracje naprawdę uruchamiają odpowiedni backend. Zestawić pole, energię lub przebieg z niezależnym odniesieniem oraz zachowanie po odrzuceniu niewspieranej kombinacji. Zapisać dokładne granice pokrycia.
- [x] **Dziesięć wpisów RK45.** Wytworzyć odrębne dowody fixed/adaptive dla FEM CPU i CUDA FP64 oraz FDM CPU FP64, CUDA FP64 i CUDA FP32. Weryfikować przebieg względem rozwiązania odniesienia, zbieżność, tożsamość źródeł i urządzenia. W `scripts/validate_llg_qualification_registry.py` powiązać dowód z właściwym wpisem. Testami mutacyjnymi wykluczyć awans na podstawie innej precyzji, innego trybu albo samego skrótu. Utrzymać odrębną bramkę kwalifikacji produkcyjnej.

## P3. Koszt większych modeli

- [x] Użyć identycznych parametrów fizycznych do pomiaru wariantu odniesienia i optymalizacji. Po rozgrzewce zmierzyć powtórzenia z synchronizacją GPU oraz kontrolą błędu końcowego. Podać rozmiary, precyzję, medianę, rozrzut, liczbę kroków i wywołań pola.
- [x] Rozdzielić koszt demagnetyzacji i samej integracji. Podać metodę pomiaru pamięci, wskazać wpływ współdzielenia GPU i odróżnić rozmiar alokacji, próbkę zajętości i maksimum. Wnioski o przyspieszeniu ograniczyć do porównywalnych prób.

## Odbiór

- [x] Zachować wyniki z WSL i tabelę czterech realizacji. W raporcie Markdown wyszczególnić przypadki wykonane, nieobsługiwane, niezweryfikowane i rozbieżne. Sprawdzić noty, mapy, linki, regresje i walidatory.
- [x] Przejrzeć osobno ryzyka brzegowe czasu, utraty historii, mylenia ponowień z nowymi losowaniami, cichego użycia CPU i awansu wpisu bez danych.
- [x] Po poprawce testu wyboru silnika FEM ponowić pomiar dla bieżącego identyfikatora wejść. Wygenerować pakiet i rejestr oraz sprawdzić w kolejnej kompilacji `LLG_RK45_BUILD_BINDING matched=10 total=10`.

Po testach i review przeprowadzić integrację z master, zachowując cudze zmiany. W dzienniku operacyjnym zapisać stan PR, potwierdzenie retencji i zamknięcia wyłącznie grupy tego zadania.
