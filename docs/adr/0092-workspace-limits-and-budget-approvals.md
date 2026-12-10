# ADR 0092 — Limity zasobów i zgody na przekroczenie budżetu

- **Data decyzji** 9 grudnia 2026.
- **Powiązane decyzje** [ADR 0011](0011-resource-first-api.md), [ADR 0035](0035-typed-study-artifact-manifest-and-worker-boundary.md), [ADR 0052](0052-compute-resource-placement-and-parallel-sweeps.md) i [ADR 0084](0084-accepted-fem-eigenmodes.md).

## Kontekst

Koszt zapisania generacji modalnej zależy od liczby próbek, zapisanych pól i rozmiaru siatki. Odrzucenie gotowej generacji po przekroczeniu wartości domyślnej odbiera dostęp do danych pomimo ukończenia Solve. Jednocześnie worker potrzebuje rzeczywistego miejsca na zapis, przydziału schedulera i ochrony przed alokacją ponad dostępną pamięć.

## Decyzja

`GET /v2/workspace/limits` zwraca katalog pochodzący z Rust, wartości domyślne, bieżącą rewizję i dostępne tryby. `PATCH` wymaga rewizji, którą odczytał operator. Zmiany zapisują się w bazie workspace. Puste ustawienie usuwa próg tam, gdzie katalog przewiduje taką możliwość. Pomiary zużycia pochodzą z istniejących zasobów telemetrii.

Przed Solve worker odczytuje aktualną politykę i sprawdza zapotrzebowanie pod swoim przydziałem. Edytowalny próg pozwala ostrzec, zaczekać na decyzję lub wymagać zmiany ustawienia. W stanie `awaiting_limit_confirmation` odpowiedź dotyczy konkretnej sesji, runu, zadania, próby i rewizji polityki. Operator może jednorazowo wyrazić zgodę, zaakceptować proponowaną zmianę ustawienia albo anulować tę próbę. Tryb ostrzeżeń wypisuje `WARN` także przy uruchomieniu z terminala.

Po Solve worker zapisuje sprawdzony manifest v2 i członków CAS strumieniowo. Przekroczenie budżetu artefaktów lub czasu dodaje ostrzeżenie do ukończonego wyniku. Decyzja w Control Room odnosi się do tożsamości generacji, a zamknięcie ostrzeżenia pozostawia wynik dostępny. Miękki próg artefaktów porównuje bajty logiczne przed deduplikacją z domyślnymi 2 GiB. Czytnik historycznego formatu v1 zachowuje limit pojedynczego bufora.

Próg rezerwacji VRAM działa przed Solve. Jeśli cuDSS dostarczy estymatę szczytu po analizie symbolicznej, ukończona generacja może pokazać tę estymatę razem z odpowiadającą jej pojemnością sprawdzoną przez natywny guard. Zgoda na przekroczenie progu polityki nie zwiększa przydziału schedulera ani zasobów dostępnych dla procesu.

Przy imporcie źródła odpowiedź HTTP 409 może zawierać wyzwanie z rewizją i tożsamością dokładnych danych wejściowych. Serwer przyjmuje jednorazową decyzję tylko dla tego wejścia. Zmiana progu i ponowienie importu wymagają potwierdzenia aktualnej polityki.

## Zgodność i weryfikacja

Istniejące bazy bez ustawienia korzystają z domyślnego katalogu. Zmiana polityki nie wymaga restartu backendu. Ustawienia i zgody używają typów wygenerowanych z OpenAPI v2. Payloady modalne pozostają w istniejących zasobach wyników. Rewizja stanowi część zapisu decyzji, a źródło fizyki, ProblemIR i wybór realizacji zachowują dotychczasowe kontrakty.

Bramki obejmują test rewizji i jednorazowej zgody, import przypięty do bajtów, regresję publikacji ponad 2 GiB z weryfikacją członków CAS, testy komponentów Control Room oraz próbę zgody przed Solve i po publikacji w przeglądarce.
