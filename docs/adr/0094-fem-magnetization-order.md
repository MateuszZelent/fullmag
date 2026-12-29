# ADR 0094. Rząd magnetyzacji FEM i przenoszenie stanu między etapami

Proponowana decyzja z 21 grudnia 2026 r. Kwalifikacja wykonania oraz porównanie naukowe pozostają oddzielnymi krokami.

## Kontekst

W cienkiej powłoce Ni wierzchołki czworościanu mogą leżeć wyłącznie na obu powierzchniach. Zmiana rzędu interpolacji pola i rozdrobnienie geometrii mają różne skutki. Do kontrolowanego porównania potrzebujemy obu pól na tej samej siatce oraz pewności, że FMR korzysta ze stanu po relaksacji.

## Decyzja

- Jedynym publicznym ustawieniem rzędu magnetyzacji jest `study.fem_magnetization_order(order)` z argumentem 1 lub 2. Inspector Study zapisuje opcjonalne `fem_magnetization_order` w scenie. Eksportowalny Python i ProblemIR zachowują intencję przez `backend_policy.discretization_hints.fem.order`. Brak wyboru pozostawia historyczną ścieżkę P1 magnetyzacji. Reguła siatki `mesh_workflow.fem.order` odnosi się do geometrii. Mechanika zachowuje własną istniejącą interpretację rzędu.
- Domyślnie natywne FEM CPU używa dla P2 dodatniej bazy Bernsteina MFEM i skupionej masy. Uzasadnienie, równania i zakres walidacji zawiera [nota 0700](../physics/0700-frequency-domain-linearized-llg.md). Numerację przestrzeni wyznacza MFEM. Po wierzchołkach następuje po jednym współczynniku dla każdej krawędzi Tet4, w tym w powietrzu. Aktywność wynika z incydencji z co najmniej jednym elementem magnetycznym.
- Referencja stanu wiąże topologię, bazę, liczebności, maskę oraz SHA-256 uporządkowanych par końców krawędzi. Wartości P2 w powietrzu bez incydencji magnetycznej są zerowe. Tablica samych wartości bez takiej identyfikacji nie wystarcza do importu. Świeży stan jednorodny można rozwinąć w tej bazie.
- W zwykłej parze relaksacji i wymuszonej odpowiedzi FEM z `provided` etap RF korzysta z typowanego portu `final_state`. Samodzielny RF zachowuje jawnie dostarczone wejście. W obu przypadkach kontroluje się zgodność przestrzeni. Świadectwo przekazania stanu i świadectwo osiągnięcia równowagi stanowią odrębne dowody.
- Przez istniejący kanał binarny pozostaje dostępny zapis pełnego wektora współczynników. Bieżący liniowy viewport pokazuje wartości w wierzchołkach. Obliczenie w punkcie wewnętrznym wymaga ewaluacji dziesięciu funkcji kształtu. Referencje do dużej maski w metadanych muszą zachować weryfikowalną tożsamość stanu.

## Rozszerzenie z 27 grudnia 2026 r.

Przy jawnym P2 proponujemy jeden wybór `study.fem_p2_formulation("lagrange_consistent")`. Pole `backend_policy.discretization_hints.fem.p2_formulation` jest opcjonalne. Jego brak zachowuje dotychczasowe `bernstein_lumped` i serializację starszych plików. Jest to wybór całego sformułowania od równowagi do RF. Sam przełącznik `use_consistent_mass` dla wymiany nie realizuje tego kontraktu. UI zachowuje wartość przy odczycie, zapisie i eksporcie skryptu.

W węzłach Lagrange'a, w tym w punktach środkowych mapy krawędzi, narzucamy normę jeden. Odpowiadający współczynnik Bernsteina to $c_e=2m_e-(m_a+m_b)/2$. Sam zgodny rozmiar tablicy i odcisk kolejności nie świadczą o zgodnej bazie. Tożsamość stanu obejmuje `fullmag.fem.lagrange-magnetization.v1`, bazę Lagrange'a, sformułowanie i niezmienioną mapę MFEM. Odczyt, wznowienie i przekazanie do następnego etapu wymagają zgodnego deskryptora. Podgląd liniowy używa wyłącznie wierzchołków.

Wybór dotyczy FEM CPU FP64, jednego materiału, prostych lub zakrzywionych tetraedrów, wymiany, stałego pola i potencjału P2 z zewnętrznym warunkiem Dirichleta albo Robina. W równowadze stosujemy styczną iterację Newtona (`tangent_newton`). Mnożnik z [noty 0700](../physics/0700-frequency-domain-linearized-llg.md) liczymy w punktach kwadratury i aktualizujemy przy każdym sprawdzeniu reszty. Moment w A/m odzyskujemy rozwiązując układ z pełną styczną masą. RF ponownie wymaga maksimum do 0,003 A/m. Jedna częstotliwość z jednorodnym polem RF używa `lagrange_direct_fp32`, pełnego sprzężenia, masy, żyroskopii i tłumienia. Rozkład FP32 służy do obliczania poprawek z kontrolą reszty w FP64. Żądania spoza tego zakresu wymagają jawnej odmowy. Obowiązują osobne testy operatorów, kapturka na dwóch siatkach oraz niezmienności wariantu standardowego.

## Konsekwencje i zgodność

[Macierz możliwości](../specs/capability-matrix-v0.md) określa zakres urządzeń, algorytmów i interakcji. Żądanie spoza zakresu kończy się diagnostyką przed uruchomieniem. Wycofanie nowego wyboru w UI zachowuje odczyt historycznych projektów P1. Klient bez obsługi P2 musi odmówić wznowienia wyniku P2. Zmiana rzędu tworzy nową przestrzeń pola, co wymaga ponownego przygotowania przestrzeni i ponownej relaksacji dla porównania.

## Weryfikacja

1. Sprawdzić domyślną oraz jawną wartość P1 i P2 w Pythonie, scenie, Inspectorze, eksporcie oraz pliku projektu. Zachować identyczny odcisk topologii geometrycznej.
2. Na Tet4 sprawdzić wagi, energię wymiany, sprzężenie rozmagnesowania w obu kierunkach, maskę oraz kolejność. Odrzucić podmienione krawędzie, niepełny stan i niedostępne urządzenie.
3. Porównać obie kwadratury i moc z rozwiązaniem jednorodnym oraz skontrolować rzeczywiste residuum liniowe. W woodpile sprawdzić niezależnie wpływ rzędu, geometrii, warunku zewnętrznego i zbieżności relaksacji.
