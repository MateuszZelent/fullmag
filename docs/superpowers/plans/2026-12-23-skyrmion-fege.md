# Dynamika skyrmionu w falowodzie FeGe — dokumentacja i plan wdrożenia

> Wykonanie etapami według Superpowers subagent-driven-development. Każdy etap kończy się sprawdzeniem wyniku i przeglądem zmian.

**Cel**. Zmierzyć przemieszczenie pojedynczego skyrmionu wzdłuż paska podczas impulsu stałego prądu i po jego wyłączeniu, porównać z doświadczeniem oraz udostępnić powtarzalną analizę użytkownikowi Fullmag.

**Architektura**. Skrypt publicznego DSL → ProblemIR → FDM CUDA → zapis m i energii w Zarr → fullmag.analysis → niewielki raport JSON otwierany w Analysis w Control Room. Python liczy obserwable raz. Interfejs prezentuje zweryfikowane próbki, bez przesyłania pól przez JSON. Tutorial MyST w public_docs/site/tutorials będzie korzystał z tych samych skryptów.

**Specyfikacja**. [Ładunek i moment ze znakiem](../../physics/0940-topological-charge-observable.md), szczególnie §3 i §4.2.2. Niniejszy dokument ustala zakres porównania.

## Eksperyment i hipoteza

[Steady motion of 80-nm-size skyrmions in a 100-nm-wide track, Nature Communications (2024)](https://doi.org/10.1038/s41467-024-49976-6). [Pełny tekst i suplement](https://pmc.ncbi.nlm.nih.gov/articles/PMC11224351/).

- Rys. 2a pokazuje w LTEM kolejne położenia dla 8,47 × 10¹⁰ A/m², 5 ns. Rys. 2b i tekst podają około 50 m/s przy 8,69 × 10¹⁰ A/m², czyli około 250 nm na impuls po ustaleniu. W ruchu przepływowym nachylenie wynosi około 8 × 10⁻¹⁰ m³/(A s). Weryfikujemy pojedynczy punkt i kierunek ruchu. Nachylenie wymaga osobnej serii.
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

1. Obie polaryzacje muszą dawać przeciwne Q i tę samą trajektorię po odwróceniu wszystkich spinów.
2. Przy utracie rdzenia, błędnej klatce lub zmianie znaku Q nie wolno wstawiać środka pudełka.
3. Nieregularny czas wymaga rzeczywistych różnic czasu. Brak energii i niezgodne znaczniki czasu nie mogą dawać sztucznych zer.
4. Zakrzywienie rurki przez grubość, szew periodyczny i wejście w brzeg mogą zniekształcić moment. Sprawdzić przekrój i odległość od końców.
5. Oddzielić czas relaksacji, impulsu i ruchu swobodnego. Porównać przesunięcie końcowe podzielone przez 5 ns z wynikiem z rys. 2b.

## Etap 1. Kontrakt i środowisko

- [ ] Uzupełnić notę 0940 przed zmianą obliczeń. Ustalić schemat raportu oraz testy kątów, jakości i czasu. Sprawdzić linki planu i git diff --check.
- [ ] Sprawdzić konfigurację przez python3 -B scripts/setup_docker.py --check, projekt Compose, mount examples i port. Uruchomić just docker-dev-toolchain i just docker-dev z tego samego worktree, potwierdzić backend, frontend i GPU.

## Etap 2. Analiza i scenariusz

- [ ] W packages/fullmag-py/src/fullmag/analysis/skyrmion.py zaimplementować track_skyrmion dla iterowanych klatek xy z czasem i energią. Udostępnić przez analysis/__init__.py. Testy pytest na przesuniętej teksturze, obu znakach, stanie jednorodnym, osobliwości, niejednorodnym czasie i przerwie w energii.
- [ ] W examples/skyrmion_fege.py przygotować jednorodny prąd po relaksacji, 5 ns wymuszenia i powrót przy J=0. Sprawdzić lowering, Dbulk, pole, PBC, czas i wyłączenie STT. W examples/analyze_skyrmion_fege.py odczytać rzeczywiste klatki i energię z Zarr i zapisać raport.
- [ ] Format wymiany to obiekt z schema="fullmag.skyrmion.v1", source (niepusty tekst), layer (indeks od zera), samples (tablica). Rekord zawiera time_s, q, x_m, y_m, vx_m_s, vy_m_s, energy_J i status. Wartości niedostępne zapisujemy jako null. status przyjmuje ok, topology_lost, under_resolved albo invalid. Prędkość to różnica wsteczna na poprawnym odcinku.

## Etap 3. Analysis

- [ ] W apps/control-room/src/modules/analysis-postprocess dodać widok Skyrmion z odczytem raportu, wykresami Q(t), x–y, położenia, prędkości i energii, jednostkami i informacją o lukach. Dostępna tabela i obsługa błędnego pliku. Zachować semantykę istniejącej operacji core_tracking dla wirów.
- [ ] Uruchomić testy parsera i interfejsu oraz sprawdzić import i zmianę widoku w przeglądarce.

## Etap 4. Pomiar i tutorial

- [ ] Uruchomić kontrolę i przebiegi z prądem. Zmierzyć Q, Δx, Δy, zmianę energii, dryf i stabilizację. Policzyć błąd |v−50 m/s|/(50 m/s), opisać rozbieżności i ograniczenia. Zapisać rzeczywiste dane do wykresów wraz ze źródłem.
- [ ] W public_docs/site/tutorials/skyrmion-fege.md i index.md opublikować instrukcję od skryptu do porównania z rys. 2 i 3. Sprawdzić python3 scripts/check_public_doc_examples.py --root public_docs/site, walidator naukowy, Sphinx -W oraz wynik HTML.

## Etap 5. Integracja

- [ ] Przegląd całego diffu, testy regresji, PR do master, wymagane kontrole, merge i kontrola publicznej strony. Zachować wyniki poza usuwanym worktree, zamknąć własną grupę i sprawdzić zasoby według zasad repozytorium. Zapisać dowody i konkretne blokady.
