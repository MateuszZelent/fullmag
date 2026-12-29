# Dynamika skyrmionu w falowodzie FeGe — dokumentacja i plan wdrożenia

> Wykonanie etapami według Superpowers subagent-driven-development. Każdy etap kończy się sprawdzeniem wyniku i przeglądem zmian.

**Cel**. Zmierzyć przemieszczenie pojedynczego skyrmionu wzdłuż paska podczas impulsu stałego prądu i po jego wyłączeniu, porównać z doświadczeniem oraz udostępnić powtarzalną analizę użytkownikowi Fullmag.

**Architektura**. Skrypt publicznego DSL → ProblemIR → FDM CUDA → zapis m i energii w Zarr → fullmag.analysis → niewielki raport JSON otwierany w Analysis w Control Room. Python liczy obserwable raz. Interfejs prezentuje zweryfikowane próbki, bez przesyłania pól przez JSON. Tutorial MyST w public_docs/site/tutorials będzie korzystał z tych samych skryptów.

**Specyfikacja**. [Ładunek i moment ze znakiem](../../physics/0940-topological-charge-observable.md), szczególnie §3 i §4.2.2. Niniejszy dokument ustala zakres porównania.

## Eksperyment i hipoteza

[Steady motion of 80-nm-size skyrmions in a 100-nm-wide track, Nature Communications (2024)](https://doi.org/10.1038/s41467-024-49976-6). [Pełny tekst i suplement](https://pmc.ncbi.nlm.nih.gov/articles/PMC11224351/).

- Rys. 2a pokazuje w LTEM kolejne położenia dla 8,47 × 10¹⁰ A/m², 5 ns. Rys. 2b i tekst podają około 50 m/s przy 8,69 × 10¹⁰ A/m², czyli około 250 nm na impuls po ustaleniu. W ruchu przepływowym nachylenie wynosi około 8 × 10⁻¹⁰ m³/(A s). Metody podają 95 K i głównie 234 mT. Autorzy dopasowali położenie dla 15–30 impulsów. Weryfikujemy pojedynczy punkt przy 234 mT i kierunek ruchu, stosując deterministyczne przybliżenie jednego impulsu. Nachylenie wymaga osobnej serii.
- Rys. 3c to **symulacja autorów** przy 5,7 × 10¹⁰ A/m². Do 5 ns przesunięcie podłużne wynosi około 40 nm, poprzeczne około 5 nm. W fazie swobodnej dochodzi około 85 nm wzdłuż paska. Położenie końcowe mierzymy po ustaleniu. Zapisujemy także wynik dokładnie przy wyłączeniu.
- Hipoteza mechanistyczna. Moment Zhang–Li odchyla rdzeń poprzecznie. Po wyłączeniu prądu oddziaływanie z brzegiem przywraca położenie poprzeczne, a ruch wzdłużny trwa. Należy zmierzyć obie współrzędne i energię w całym oknie. Liczba topologiczna i energia pochodzą z symulacji.

## Model i ograniczenia

Pasek modelowy 1000 × 100 × 150 nm³ z periodycznością x, siatka publikacji 2 nm, pole zewnętrzne +z 0,150 T, Ms = 384000 A/m, A = 3,25 pJ/m, D objętościowe = 0,583 mJ/m², α = 0,0167, β = 0,1336, P = 0,7. Jednostki A i D wynikają z gęstości energii wymiany i DMI. W Methods wymiary obu stałych są niespójne z całką. Okres helisy 4πA/|D| ≈ 70 nm jest kontrolą skali. Stosujemy znak Zeemana Fullmag i sprawdzamy polaryzację rdzenia względem tła. Jak w modelu Methods pomijamy demagnetyzację. Wartości anizotropii defektów w podpisie rys. 3 i Methods różnią się dziesięciokrotnie, brak konkretnej mapy. Punktem wyjścia będzie czysty pasek bez dopasowania defektów do wyniku. Nie wyznaczamy progu pinningu ani nagrzewania. Opisać wszystkie odstępstwa, w tym skrócenie okna lub zmianę siatki.

## Global Constraints

- Zapis w SI, jawny znak prądu konwencjonalnego, oś x wzdłuż paska. W porównaniu prędkości użyć modułu i osobno sprawdzić ruch zgodny z przepływem elektronów.
- Wyłącznie własna grupa Compose i GPU 89-real. Zachować identyfikator runu, wersję skryptu, urządzenie, siatkę, warstwę, czasy i miejsce zapisu. Na WSL pozostało około 20 GiB. Oszacować rozmiar przed długim przebiegiem, przechowywać rzadkie klatki lub przekrój, przetwarzać strumieniowo.
- Pozycja z pierwszego momentu podpisanych kątów bryłowych w płaszczyźnie xy przechodzącej przez środek grubości. Otwarte brzegi pozwalają na niecałkowite Q. Przerwać śledzenie przy utracie topologii. Raport dotyczy jednego rdzenia, bez kwalifikacji kąta Halla.
- Weryfikacja ilościowa wymaga stabilnej tekstury, próby bez prądu i kontroli siatki. Robocze progi projektu ustalone przed obliczeniami to błąd względny prędkości ≤20%, zmiana przemieszczenia po zagęszczeniu ≤10%, dryf bez prądu ≤2 nm, zmiana x w ostatniej ns ≤2 nm dla uznania ruchu za ustalony. Nie są to niepewności pomiaru autorów. Pokazać odchylenia również przy przekroczeniu progów.

## Review Focus

1. Dla zapisanej klatki odwrócenie wszystkich spinów zmienia znak Q i zachowuje współrzędne środka. Dynamika przeciwnej polaryzacji wymaga osobnego przebiegu.
2. Przy utracie rdzenia, błędnej klatce lub zmianie znaku Q nie wolno wstawiać środka pudełka.
3. Nieregularny czas wymaga rzeczywistych różnic czasu. Brak energii i niezgodne znaczniki czasu nie mogą dawać sztucznych zer.
4. Zakrzywienie rurki przez grubość, szew periodyczny i wejście w brzeg mogą zniekształcić moment. Sprawdzić przekrój i odległość od końców.
5. Oddzielić czas relaksacji, impulsu i ruchu swobodnego. Porównać przesunięcie końcowe podzielone przez 5 ns z wynikiem z rys. 2b.

## Etap 1. Kontrakt i środowisko

- [x] Uzupełnić notę 0940 przed zmianą obliczeń. Ustalić schemat raportu oraz testy kątów, jakości i czasu. Sprawdzić linki planu i git diff --check.
- [x] Sprawdzić konfigurację przez python3 -B scripts/setup_docker.py --check, projekt Compose, mount examples i port. Uruchomić just docker-dev-toolchain i just docker-dev z tego samego worktree, potwierdzić backend, frontend i GPU.

## Etap 2. Analiza i scenariusz

- [ ] Korekta po audycie planera. FDM odrzuca otwarte brzegi BulkDmi pomimo obecności poprawek pola w CPU i CUDA. Sprawdzić pochodną energii, periodyczny szew i odrzucanie nieobsługiwanych przypadków. Dopuścić pojedynczą pełną siatkę FP64 z jednorodną dodatnią wymianą izotropową bez korekt podkomórkowych. Zob. [nota 0710](../../physics/0710-periodic-and-floquet-boundary-conditions.md).

- [x] W packages/fullmag-py/src/fullmag/analysis/skyrmion.py zaimplementować track_skyrmion dla iterowanych klatek xy z czasem i energią. Udostępnić przez analysis/__init__.py. Testy pytest na przesuniętej teksturze, obu znakach, stanie jednorodnym, osobliwości, niejednorodnym czasie i przerwie w energii.
- [x] W examples/skyrmion_fege.py przygotować jednorodny prąd po relaksacji, 5 ns wymuszenia i powrót przy J=0. Sprawdzić lowering, Dbulk, pole, PBC, czas i wyłączenie STT. W examples/analyze_skyrmion_fege.py odczytać rzeczywiste klatki i energię z Zarr i zapisać raport.
- [x] Format wymiany to obiekt z schema="fullmag.skyrmion.v1", source (niepusty tekst), layer (indeks od zera), samples (tablica). Rekord zawiera time_s, q, x_m, y_m, vx_m_s, vy_m_s, energy_J i status. Wartości niedostępne zapisujemy jako null. status przyjmuje ok, topology_lost, under_resolved albo invalid. Prędkość to różnica wsteczna na poprawnym odcinku.

## Etap 3. Analysis

- [x] W apps/control-room/src/modules/analysis-postprocess dodać widok Skyrmion z odczytem raportu, wykresami Q(t), x–y, położenia, prędkości i energii, jednostkami i informacją o lukach. Dostępna tabela i obsługa błędnego pliku. Zachować semantykę istniejącej operacji core_tracking dla wirów.
- [x] Uruchomić testy parsera i interfejsu oraz sprawdzić import i zmianę widoku w przeglądarce.

## Etap 4. Pomiar i tutorial

- [x] Uruchomić kontrolę i przebiegi z prądem. Zmierzyć Q, Δx, Δy, zmianę energii, dryf i stabilizację. Tylko dla 8,69 × 10¹⁰ A/m² policzyć błąd |v−50 m/s|/(50 m/s), opisać rozbieżności i ograniczenia. Zapisać rzeczywiste dane do wykresów wraz ze źródłem.
- [x] W public_docs/site/tutorials/skyrmion-fege.md i index.md opublikować instrukcję od skryptu do porównania z rys. 2 i 3. Sprawdzić python3 scripts/check_public_doc_examples.py --root public_docs/site, walidator naukowy, Sphinx -W oraz wynik HTML.

## Etap 5. Integracja

- [ ] Przegląd całego diffu, testy regresji, PR do master, wymagane kontrole, merge i kontrola publicznej strony. Zachować wyniki poza usuwanym worktree, zamknąć własną grupę i sprawdzić zasoby według zasad repozytorium. Zapisać dowody i konkretne blokady.

## Dziennik weryfikacji

- `20b1d3830365b88aeff60ec1a71f419e2f4e2cd5` — plan oraz nota 0940. Walidacja mapy źródeł i 63 testy kontraktu dokumentacji.
- `dcf97a590bb649c88123801d9820987f01fc54f1` — tracker. 18 testów z analityczną teksturą, odwróceniem spinów, utratą ładunku i nieregularnym próbkowaniem.
- `5eed7cc966bdf01ba0b1be2523fa5b71daf08e5b` oraz `7db596a0a18e7bb05ff3bac0d7118ea36dc74945` — panel i wejście z Analyze Studio. 9 testów w izolowanym środowisku Vitest, ESLint i kontrola zależności między modułami. Pełny typecheck nie wynika z testu komponentów.
- `a7ee5ff19cc2479648700599869a6aaf21aea331` — zakres planera, nota 0710, mapy i publiczne strony DMI. Niezależne sprawdzenie różnicą centralną dla siatki 3 × 4 × 5 i PBC x dało −8,88242038144 względem −8,88242038068 z pola w jednostkach znormalizowanych. Właściwe testy Rust dodane do Bootstrap Rust. 28 testów konfiguracji CI przeszło.
- Docker DEV. Grupa `fullmag-worktree-skyrmion-fege-20261223-ad0d7215fe50bc11`, port 3497, toolchain `5c748f8c7c3f4f8988c2927deccdb3ae`, GPU RTX 4080 SUPER, 89-real. Pierwsza próba `21ab8628a7614665886506cad7da2743` uruchomiła API i frontend z wersją sprzed zmiany planera. Zweryfikowano źródła RO i grant zapisu do examples. Właściwe obliczenia wymagają zaktualizowanego backendu.
- `f39377605dfecc963f2c956102f7adbb3f589726` i `9c058a2fbdb70907e682c368e6ded85f62925ad3` — stabilne kolumny oraz precyzja etykiet na rzeczywistym raporcie. 11 testów komponentów/modelu w Vitest. ECharts rozdziela 8 etykiet Q i 7 energii. React Doctor względem podstawy zadania nie znalazł nowych problemów.
- `810dc418244e7a984432d99708c52a07dadb846e` — skrypt i czytnik. 30 testów Python i 6 podtestów. Odczytano rzeczywisty zapis SoA z układem siatki w `solver/m_final.json`. Chromium otworzył sześć wykresów 1104 × 288 i ustawił fokus klawiatury na tabeli z pierwszymi 50 wierszami.
- `c25a436910222f287a034cbc05a53eb97e29be8a` — nota 0960 uzgodniona z implementacją CUDA i notą 0990. Współczynnik 1/2 występuje tylko raz. Mapy zmian dokumentacji przeszły walidację.

### Wykonanie na GPU

Aktualizacja `468ff58773e54b429a68b5b7bb79b777` zakończona sukcesem. Identyfikator pakietu według manifestu wyników to snapshot `3fff0a3eb7a3a554a5e8053340d495115e4c693015f4e279403e794dd313b942` z bazą `5eed7cc966bdf01ba0b1be2523fa5b71daf08e5b` oraz zmianą planera. Zapisy zawierają `cuda_fdm`, `double`, `rk45`, `strict`, brak fallbacku i aktywny spin_torque wyłącznie w impulsie. Odrzucone przygotowania wykazały wymaganie `gpu` w ścieżce API, przekroczenie 16 MiB przez powielone próbki oraz brak obsługi PG-BB na tej pojedynczej siatce. Skrypt zachowuje opis analityczny do planowania i korzysta z tłumionej LLG. Każdy nowy przebieg wymaga oddzielnego katalogu wejściowego ze względu na inwentaryzację źródeł.

| Skrypt | Identyfikator po prefiksie run-live- | Obserwacja |
|---|---|---|
| exp5_llg.py | `ea5e8b7da19b0daec9f196f40f100781f75fe4c5d25fdfed141514a20eea4391` | 234 mT, 5 nm. 151 klatek po utracie topologii. |
| fig3_5.py | `33f9d8076d8f2f77d9c6582569db8f35502f82b39e6b2b6553cb7d0561537907` | 150 mT, 5 nm. W 5 ns 36,30 nm wzdłuż i −3,49 nm w poprzek. W 15 ns 68,23 nm. Brak stabilizacji, stąd dodatkowa próba z 120 ns swobodnej ewolucji. |
| exp2.py | `7820e536ef7de68d980f1e2532abc4d7de91f7ef3070388771731d592f29aab7` | 234 mT, 2 nm. 31 poprawnych klatek, Q w pobliżu −1. W 5 ns 47,34 nm i −5,53 nm. Po 15 ns 62,01 nm i −5,25 nm. Iloraz 12,40 m/s jest o 75,2% niższy od około 50 m/s. W ostatniej ns dodatkowe 1,44 nm spełnia próg liczbowy, ale widać dalszy ruch. Siatki różnią się stabilnością rdzenia. Wynik nie przechodzi kryteriów reprodukcji ilościowej. |
| control5.py | `7ce82f396e6af9704625c697bc13982b6abdb8755fcba964e95c589031481904` | 150 mT, 5 nm, 0 A/m², 15 ns. Maksymalny dryf poniżej 0,001 nm. |
| recovery5.py | `d69058feb89cc62900c73e9362b83bd6db13f839b08cf22a543b125bad413797` | 150 mT, 5 nm. Taki sam stan w 5 ns. Po 125 ns łącznie 200,50 nm. Dodatkowe 164,21 nm wobec ok. 85 nm na rys. 3c. W ostatniej ns 0,35 nm. |

### Pochodzenie danych

Skrypty z przyległymi drzewami Zarr pozostają w archiwum wyników WSL w katalogu `results/skyrmion-fege-20261223` skonfigurowanego storage po zakończeniu symulacji. W repozytorium [manifest przebiegów](../../../public_docs/site/_static/tutorials/skyrmion-fege/runs.json) wiąże skrypty i raporty z identyfikatorami wykonań. Pilot ma SHA-256 `d7ffd6eeca040fc161bbe5a40b03c0482f57434073c6c70ee1eebea35143417d` i raport `a2da1b088402519fcd724f6381e90a1c5e57ddf84848784bf8de1c9cd20df675`. Powtórzenie eksportu z `fig3_5.zarr` przez `examples/plot_skyrmion_fege.py` odtworzyło wszystkie trzy pliki PNG i JSON bajt w bajt. Dwa przekroje skrajne po 5 ns dały 36,13 i 36,47 nm.

- `f0b7f42a0fa080b8c42fe8c8c88c21b23d0a02be`, `af242483dc80bf4257fe4cb31292cafbb58b5a06` oraz `d93607057dccdf8c7b224a2351ca0b77428aee34` — tutorial, nawigacja i suwak z atlasem 151 klatek. W Chromium sprawdzono 390 i 1440 px, klawiaturę oraz zachowanie po błędzie ładowania atlasu. 22 testy nawigacji i przykładów oraz 14 testów dokumentacji API.
- `a5d0f7bec585d28a13ac82abd48e7e62161a40fb` — zgodność noty 0405 z planerem i mapą. Walidator sprawdził także symbole obu korekt brzegowych oraz mapowania parametrów.
- `recovery_high5.py`, run `run-live-83703fa94d70f4d555427b4edb28b9854cfdd71c0cb5f7655e373a32dd4c90a5` — 150 mT, 5 nm, 86,9 GA/m². W 5 ns 55,38 nm, w 125 ns 305,74 nm. Różnica w ostatniej ns 0,54 nm. Iloraz 61,15 m/s jest o 22,3% wyższy od 50 m/s przy innym polu. Dwupunktowe nachylenie obu przebiegów przy 150 mT ma moduł 7,04 × 10⁻¹⁰ m³/(A s). Wartość jest o 12% niższa od eksperymentalnej. Dwa punkty nie testują liniowości.
- Kontrola uzupełniająca `drift2.py`, run `run-live-4f793c25080983efd4a0d62f2c0515dcc10aa2bbee20b58739b30d0ede6a1c01`, powtarza warunki `exp2.py` z J = 0 i próbkowaniem co 5 ns, ograniczając zapis do 0, 5, 10 i 15 ns. W czterech klatkach maksymalny dryf jest mniejszy niż 0,001 nm. Raport jest na stronie i w archiwum WSL. Ruchu między klatkami nie można z niej wykluczyć.
- Kontrola sum SHA-256 sześciu raportów, warstw, osi czasu, liczby klatek i zgodności energii z tabelą. Eksport Sphinx z `-W -n` i walidacja naukowa HTML przeszły. Chromium pobrał wszystkie dziesięć odnośników do danych i skryptów oraz odczytał schemat każdego raportu.

- `c1aee6ddc0b6f747f030ee0375f8a3189c6fbcde` — raporty i generator. Po przeniesieniu archiwum o rozmiarze 5,4 GiB zweryfikowano identyfikatory, sumy skryptów i raportów, obecność siedmiu Zarr oraz odnośniki do lokalnego podsumowania. W Chromium zweryfikowano także 151 luk w pozycji po utracie rdzenia i pusty wykres prędkości.
- `1901f2aa926d97b9a0c3bf9be42776bcbcd75f68` — pierwsze wykonanie nowego testu w CI ujawniło, że po usunięciu Exchange pozostały żądania H_ex i E_ex. Usunięto z tego przypadku żądania z przykładu startowego i dodano asercję poprawnego planu dla samego pola Zeemana. Trzy testy narzędzia wybierającego testy Rust przeszły. Ocena testu planera wymaga nowego CI.
