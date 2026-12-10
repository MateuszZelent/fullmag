# Plan wdrożenia `study.airbox.auto(True)` i lokalnej siatki ferromagnetyków

**Dokument historyczny.** Plan odzwierciedla stan sprzed wdrożenia. Realizację, pomiary i późniejszy eksperyment STL opisuje [raport kwalifikacji](../../guides/fem-airbox-auto-results.md).

**Cel.** Po zdefiniowaniu układu Fullmag ma dobrać granice domeny Poissona i rozkład rozmiarów elementów w powietrzu. Na żądanie ma też dobrać siatkę wewnątrz wskazanych magnesów. Kryterium wyboru to najmniejszy przewidywany koszt wśród sprawdzonych wariantów spełniających wymagania geometrii i dokładności pola.

**Stan na 9 grudnia 2026 r.** Plan dla Fullmaga w rewizji `09601be9c3db8dfef1dff21870ce0894ba30271d`. Przebadane przykłady, warunki ich odtworzenia i granice dowodu podano w rozdziale „Wyniki wykonanych prób”. Wdrożenie publicznego API i kwalifikacja solverów są kolejnymi etapami.

**Architektura.** Python DSL zapisuje zamiar użytkownika. Przygotowanie wspólnej domeny FEM wyznacza cechy CAD, pole odniesienia, wariant granic i lokalne ograniczenia siatki. Gmsh realizuje te ograniczenia. MFEM korzysta z jednej zgodnej siatki obiektów i powietrza. Umową dla tego podziału jest [ADR 0027](../../adr/0027-canonical-fem-mesh-policy-and-quality-evidence.md).

**Co pokazały próby.** Dla dwóch płaskich warstw próg błędu pola na tej samej linii pomiarowej wymagał innego pudełka przy Dirichlecie i Robinie. W rowku jednego ferromagnetyka obecne sterowanie szczelinami przepuściło element zajmujący ponad połowę szerokości. Na dwóch zakrzywionych magnesach o grubości 4 nm jawna gradacja pozwoliła użyć o 38,4% mniej tetraedrów niż drobna siatka jednorodna przy tych samych wymaganiach rozdzielczości przekrojów. Szczegóły i skrypty zawierają rozdziały 5 i 7.

## 1. Kontrakt użytkownika

Plan zakłada dwa kryteria działające jednocześnie. Geometria narzuca rozdzielczość łuku, grubości i prześwitu nawet przy zerowym polu. Wstępne obliczenie pola i tekstury zaostrza tę rozdzielczość tam, gdzie błąd interpolacji przekroczył tolerancję. Po zbudowaniu siatki niezależny pomiar sprawdza, czy generator rzeczywiście spełnił oba warunki.

Przykład **projektowanego** API po zadeklarowaniu geometrii, materiałów, tekstury i modelu demagnetyzacji:

```python
study.airbox.auto(True)       # Select the outer domain and air size field.
lower_layer.mesh.auto(True)  # Optimize this magnet and its interface.
upper_layer.mesh.auto(True)
```

| Decyzja | Proponowane zachowanie |
|---|---|
| Moment wykonania | Deklarację wolno umieścić przed lub po geometrii. Przygotowanie fizyczne (Prepare, także przed automatycznym Solve) przeprowadza preobliczenie po rozstrzygnięciu materiałów, stanu próbnego, periodyczności i rodziny elementów. Zwykłe Build Mesh może pokazać geometrię i status „oczekuje na preobliczenie pola”, również w scenie bez materiałów. Eksport skryptu i edycja formularza pozostają lekkie. |
| Zakres powietrza | `study.airbox.auto(True)` obejmuje zewnętrzne powietrze, wnęki i szczeliny należące do domeny Poissona. Obszary obserwacji użytkownika muszą zmieścić się w domenie. Przy wyłączonym demag lub wyborze realizacji bez domeny powietrznej żądanie daje diagnostykę wskazującą brak zgodnej fizyki. |
| Zakres magnetyczny | `body.mesh.auto(True)` jest osobną zgodą na zmianę siatki tego obiektu. `study.objects.mesh.by_id(object_id)` powinno zwracać ten sam uchwyt. Wspólny interfejs ma jeden zestaw węzłów. Gdy osiągnięcie celu po stronie powietrza wymaga zmiany przypiętego interfejsu, raport wskazuje obiekt, miejsce i wymagane zagęszczenie. Sam obiekt może korzystać z optymalizacji przy wyłączonym demag. |
| Ręczne ustawienia | Jawne `size` i `center` wiążą dokładne granice zgodnie z obecnym kontraktem. Automat może optymalizować wnętrze i ocenia błąd tych granic. Jawny `padding` bez `size` w trybie auto jest dolnym limitem marginesu. `hmin`, `hmax`, dokładne warstwy, topologia, ograniczenia regionu i przypięta siatka są wiążące. Konflikt podaje obie wartości, właściciela oraz obszar. `auto(False)` wyłącza wyłącznie daną politykę i zachowuje ustawienia ręczne. |
| Tolerancje | Proponowane zaawansowane argumenty airboxa to `field_atol` w A/m, `field_rtol` bez jednostki i `max_dofs` jako budżet. Muszą być skończone, `field_atol > 0`, `field_rtol ≥ 0` i budżet dodatni całkowity. Wersjonowany profil domyślny przechodzi kalibrację w etapie 9. Próg 5 kA/m w przykładach jest progiem demonstracyjnym. |
| Wynik | W raporcie widoczne są wybrane granice i marginesy w metrach, zakresy `h` osobno dla materiału, szczeliny i dalekiego powietrza, aktywne ograniczenia, błąd w każdym obszarze obserwacji oraz oszacowane i zmierzone DOF. Przy wyczerpaniu budżetu zachowujemy ostatnią poprawną siatkę i publikujemy przyczynę oraz najlepszy sprawdzony wariant jako diagnostykę. |

## 2. Punkty integracji w obecnym kodzie

| Obszar | Stan sprawdzony w źródłach i konsekwencja |
|---|---|
| DSL i dotychczasowe `auto` | `StudyAirboxHandle` nie ma metody `auto`. `StudyUniverseHandle.mesh` konfiguruje siatkę powietrza, a `GeometryMeshHandle` siatkę obiektu. `_estimate_auto_hmax` dobiera jeden rozmiar z najmniejszej długości wymiany zarejestrowanych magnesów. Te istniejące znaczenia należy zachować dla dotychczasowych skryptów. [world.py](../../../packages/fullmag-py/src/fullmag/world.py) |
| Wymiary | `_study_universe_airbox_options` honoruje jawne wymiary, a z podanego paddingu i granic geometrii wylicza rozpiętość. `build_air_box_config` w plannerze odczytuje później gotową siatkę i certyfikat granicy. Decyzja o granicach musi zatem zapaść **przed** utworzeniem siatki. [asset_pipeline.py](../../../packages/fullmag-py/src/fullmag/meshing/asset_pipeline.py) · [mesh.rs](../../../crates/fullmag-plan/src/mesh.rs) |
| Szczeliny i krzywizna | `add_airbox_feature_fields` ustawia ograniczenia tylko w powietrzu. `_add_air_gap_field` łączy grupy ścian poszczególnych ciał i granicę zewnętrzną. Obowiązuje limit 32 grup, a dwie przeciwległe powierzchnie tej samej wklęsłej bryły trafiają do jednej grupy. `_add_air_curvature_field` próbkuje promień powierzchni. Przy lokalnym ciasnym łuku potrzebne są próbki adaptacyjne i pomiar siatki wynikowej. [Implementacja](../../../packages/fullmag-py/src/fullmag/meshing/_airbox_feature_fields.py) · [nota 0107 wraz z ograniczeniami](../../physics/0107-airbox-feature-refinement.md) |
| Pola rozmiaru | `resolve_shared_domain_targets`, `_build_field_stack` i `_configure_mesh_size_fields` wiążą reguły z właścicielami. Istniejące `remesh_with_size_field` stosuje globalne pole `PostView` do remeshu. Dla domeny wspólnej trzeba włączyć mapę do kompozycji ograniczeń i jawnie związać powierzchnie oraz objętości. [Cele](../../../packages/fullmag-py/src/fullmag/meshing/_mesh_targets.py) · [Kompozycja](../../../packages/fullmag-py/src/fullmag/meshing/_size_field_plan.py) · [Pola Gmsh](../../../packages/fullmag-py/src/fullmag/meshing/_gmsh_fields.py) · [Ścieżka remeshu](../../../packages/fullmag-py/src/fullmag/meshing/_gmsh_remesh.py) |
| IR i identyfikacja | W `/mesh_semantics/requested_policy` jest typowany `FemMeshPolicyIR`. Dzisiejszy `FemAirboxMeshPolicyIR` wymaga `far_element_size`, a `FemMeshPolicyWire` odrzuca obce pola. Nowa wersja musi móc przechować żądanie auto przed wyliczeniem `h` i obsłużyć migrację starszych wejść. [Polityka i fingerprint](../../../crates/fullmag-ir/src/mesh_policy.rs) · [Adapter v0.3 i odczyt polityki](../../../crates/fullmag-ir/src/physics_object.rs) |
| Rząd aproksymacji i brzeg | `demag_poisson_lifecycle.cpp` rozdziela magnetyzację węzłową P1 i przestrzeń potencjału. W tej ścieżce otwarty Poisson wybiera P2, a piramidy, okresowa redukcja lub wiązania typu tie prowadzą do P1. `robin_reference_radius_for_mesh` i faktycznie wybrany warunek na ścianach określają korektę graniczną. Estymator musi użyć właściwego rzędu dla danego etapu, oddzielnie od rzędu geometrii. [Przestrzeń potencjału](../../../backends/fem/cpu/mfem/interactions/demag_poisson_lifecycle.cpp) · [Warunek na brzegu](../../../backends/fem/cpu/mfem/interactions/demag_poisson_boundary.cpp) |
| Adaptacja i publikacja | `study.adaptive_mesh(...)` ma już słownictwo wskaźników dla adaptacji runtime. Nowa polityka działa w przygotowaniu siatki **przed Solve**. `compute_h1_error_indicators` dotyczy dyskretnego rozwiązania w referencyjnym silniku. `build_and_publish_geometry_mesh_with_handle` obsługuje publikację i anulowanie. [DSL](../../../packages/fullmag-py/src/fullmag/world.py) · [Estymator H1](../../../crates/fullmag-engine/src/fem_error_estimator.rs) · [Publikacja siatki](../../../crates/fullmag-api/src/live_geometry_mesh_build.rs) |
| Geometry-only | `build_geometry_only_mesh` ma działać na podstawie geometrii i reguł siatki, również przy niekompletnym modelu fizycznym. Klucz ponownego użycia siatki geometrycznej nie obejmuje wszystkich zależności pola. Prepare musi mieć osobny klucz z tymi zależnościami oraz wspólną ścieżkę dla skryptu i sesji. [ADR 0074](../../adr/0074-geometry-only-mesh-build.md) · [geometry_mesh_build.py](../../../packages/fullmag-py/src/fullmag/meshing/geometry_mesh_build.py) |

## 3. Algorytm

### 3.1. Geometria ma własne wymagania dokładności

1. Zbudować graf obiektów, regionów i powierzchni po CSG i transformacjach w metrach. Każdy fragment ma dwie strony, normalną, właścicieli i klasyfikację materiał/powietrze. Uwzględnić krawędzie cięcia, otwory, zakończenia warstw i naroża. Jedną wspólną powierzchnię dyskretyzować raz.
2. Wyszukać bliskie **płaty powierzchni** przez drzewo ograniczeń przestrzennych (BVH). Zweryfikować punkty najbliższe, zgodność normalnych i materiał przecinany przez odcinek. Dwa ramiona litery U albo dwie odległe parametrycznie części jednej zagiętej ściany mogą tworzyć szczelinę tego samego obiektu. Sąsiednie trójkąty gładkiej ściany ani dwie powierzchnie rozdzielone trzecim ciałem nie tworzą takiej pary. Dla szczeliny stycznej, kontaktu i rzeczywistego przenikania nadać odrębne wyniki topologiczne.
3. Dla każdego płata mierzyć lokalną grubość ferromagnetyka $t$, prześwit w powietrzu $w$ i obie krzywizny główne. Dla prostej cięciwy i dopuszczalnej strzałki $\delta<R$ jej długość jest ograniczona przez $h_\parallel\le2\sqrt{2R\delta-\delta^2}$, gdzie $R=1/|\kappa|$. Dla siodła badać obydwa kierunki. Na ogólnej powierzchni próg z promienia daje kandydata, a ponowna projekcja trójkątów na CAD mierzy osiągniętą odchyłkę. Na ostrym załamaniu stosować jawne cechy i ich sąsiedztwo. Dla importu fasetowego podać dokładność wejściowego STL/mesha i odległość do tej reprezentacji.
4. Wymagać $h_{\perp,\mathrm{air}}\le w/N_a$ i $h_{\perp,\mathrm{ferro}}\le t/N_f$ wzdłuż **lokalnej normalnej**. Próbne bramki dla geometrii walidacyjnych to $N_a=4$, $N_f=3$ i $\delta=\min(t,w)/20$ tam, gdzie obie skale istnieją. Jawna liczba dokładnych warstw ma pierwszeństwo i wymaga testu zgodności. Mierzyć liczbę różnych komórek przeciętych odcinkiem normalnym, najdłuższy odcinek w komórce i odchyłkę powierzchni. Długość dużej stycznej krawędzi pryzmatu nie mierzy rozdzielczości przez warstwę.
5. Na płatach z silną zmianą krzywizny, przy końcu szczeliny i przy niepewnej klasyfikacji zagęścić próbki geometrii przed doborem $h$. Próbki po obu stronach interfejsu leżą we właściwym materiale. Nawet przy zerowym polu obowiązują kryteria krzywizny, prześwitu i grubości. Dla niedostępnej topologii warstw zakrzywionych zwrócić konkretny brak realizacji. Klasyczna ekstruzja w globalnym Z wymaga odrębnej kwalifikacji przed użyciem na łuku.

### 3.2. Pole odniesienia bez siatki powietrza

W trybie automatycznym wyłącznie dla powietrza użyć przypiętej siatki magnesu, jeśli istnieje. Przy pierwszym przygotowaniu zbudować obiekty według ich zadanych reguł i zapisać ich węzły, łączność, markery i triangulację powierzchni jako punkt odniesienia. Gdy ponowne połączenie z powietrzem przesuwa węzły albo wymaga podziału tej powierzchni, podać wymaganą zmianę oraz obiekt w raporcie. Przy włączonym `body.mesh.auto(True)` ponownie zbudować zatwierdzone obiekty i odpowiadające im interfejsy we wspólnej domenie.

Dla ustalonej magnetyzacji $\mathbf M=M_s\mathbf m$, jednorodnej przenikalności $\mu_0$ i układu izolowanego policzyć potencjał w otwartej przestrzeni. Przy normalnej skierowanej od strony „−” do „+”:

$$
\phi_\infty(\mathbf x)=\frac{1}{4\pi}
\left[\int_{\Omega_m}\frac{-\nabla\cdot\mathbf M(\mathbf y)}{|\mathbf x-\mathbf y|}\,dV+
\sum_f\int_f\frac{(\mathbf M^- -\mathbf M^+)\cdot\mathbf n_f}{|\mathbf x-\mathbf y|}\,dS\right],
\qquad \mathbf H_\infty=-\nabla\phi_\infty .
$$

Ustalić $\phi_\infty\to0$ w nieskończoności. W układzie SI $\phi$ jest w A, a pola $\mathbf H,\mathbf M$ w A/m. Dla komórek z magnetyzacją stałą przedziałami źródłem są skoki na ścianach. Przy aproksymacji gładkiej uwzględnić dywergencję wewnątrz komórki i rzeczywiste skoki na jej granicach, bez podwójnego liczenia. Bliskie całki liczyć analitycznie albo adaptacyjną kwadraturą, odległe grupować przy kontrolowanym błędzie rozwinięcia. Rozpocząć od bezpośredniej sumy jako wzorca. Rozdzielczość źródeł sprawdzić przez ponowny podział ciał i porównanie wektorów w tych samych punktach. Aproksymacja jednym dipolem całego obiektu zawodzi m.in. dla warstw o przeciwnych momentach. [Nielsen, Insinga i Bjørk, analityczne pola trójkąta i tetraedru](https://arxiv.org/abs/2004.11700)

Użyć stanu zadanego przez użytkownika. Dla obliczeń, w których magnetyzacja może się zmieniać, dodać reprezentatywne wzbudzenia per obiekt lub per warstwa, w tym ustawienia równoległe i antyrównoległe. Oceniać najgorszy wynik z jawnie zapisanej rodziny prób. Dla modów własnych potrzebne są również perturbacje poprzeczne oraz osobny test częstotliwości. Dla przykładu etap statyczny i perturbacja modalna mogą korzystać z różnych rzędów potencjału. Rejestrować oba. [Kontrakt modalny Poissona](../../physics/0830-fem-poisson-airbox-modal-eigen.md) Brak danych materiałowych lub tekstury potrzebnych do danego testu jest wynikiem walidacji wejścia.

### 3.3. Rozmiar airboxa z wpływu ścian na wynik

Zacząć od obwiedni wszystkich źródeł oraz obszarów obserwacji z dodatnim marginesem na osiach otwartych. Wewnątrz kandydatów nie przesuwać obiektów ani sond. W układzie otwartym generować kandydatów przez zwiększanie marginesów poszczególnych par ścian, a przy asymetrycznej geometrii również pojedynczej ściany. Dla ustalonej $\mathbf M$ i $\mu_r=1$ poprawka $u=\phi_B-\phi_\infty$ w całym pudełku $B$ spełnia $\Delta u=0$. Na rzeczywistej granicy solverowej obowiązuje jeden z warunków:

$$
u=-\phi_\infty \quad\text{(jednorodny Dirichlet)},\qquad
(\partial_n+\beta)u=-(\partial_n+\beta)\phi_\infty \quad\text{(Robin)}.
$$

Pole błędu odcięcia wynosi $-\nabla u$. Dla prostopadłościanu z Dirichletem wystarcza rozwinięcie w szereg sinusów na sześciu ścianach. Dla Robina użyć rzeczywistego $\beta$ w $\mathrm m^{-1}$, normalnych i trybu z planera. Dla izolowanego wariantu `dipole` wartość to $2/R_\star$, gdzie $R_\star$ jest połową maksymalnej rozpiętości otwartej domeny. Przeliczać ją dla **każdego kandydata**. Warunek o przestrzennie zmiennym współczynniku wymaga własnej obsługi. Koszt pomocniczego zagadnienia harmonicznego zależy od dokładności reprezentacji gładkiej poprawki. Nie wymaga odwzorowania wszystkich warstw jako komórek objętościowych. Dla finalistów zwiększyć rozdzielczość pomocniczą i ponownie ocenić przyrost błędu.

Mierzyć błąd wektora objętościowo w każdym ciele, w każdej istotnej szczelinie i w zadanych obszarach obserwacji (ROI). Dodać ustalone sondy przy krawędziach w dodatniej odległości od osobliwości. Dla każdego ROI stosować skalę $S_H=a_H+r_H\,\mathrm{RMS}(|\mathbf H_\infty|)$, osobno dla każdego stanu. Udziały budżetu na błąd źródła, ściany i interpolację zapisać osobno. Proponowany punkt startu do kalibracji to 20%, 30% i 50% wartości $S_H$. Te wskaźniki wymagają porównania z końcowym rozwiązaniem FEM.

Przesiewać kandydatów po szacowanych DOF i budżecie pamięci. Dla izotropowych tetraedrów stałego rzędu pierwszym przybliżeniem liczności jest $\int_B h(\mathbf x)^{-3}dV$. Dla siatki kierunkowej użyć iloczynu trzech rozmiarów kierunkowych, a dla solverowego kosztu uwzględnić osobno `true DOF` potencjału i magnetyzacji. Wybrać najtańszego sprawdzonego kandydata spełniającego kryteria, z deterministycznym rozstrzyganiem remisów. Osiągnięcie limitu iteracji, pamięci lub DOF przed spełnieniem tolerancji daje wynik „nie osiągnięto tolerancji” z pomiarami.

### 3.4. Lokalny rozmiar elementu w powietrzu i w magnesie

Na próbnej komórce $K$ obliczyć interpolację $I_{p,K}\phi$ odpowiednią dla przestrzeni potencjału docelowego operatora. Miarą błędu jest:

$$
\eta_{H,K}=\left(|K|^{-1}\int_K\|\mathbf H+\nabla I_{p,K}\phi\|^2\,dV\right)^{1/2}.
$$

W szczelinie i w materiale pole otwarte służy do oceny wstępnej. Dla wybranego pudełka do doboru siatki można już użyć $\phi_B=\phi_\infty+u$. Próbna komórka nie może przecinać interfejsu. Stosować kwadraturę wnętrza i kontrolę przez podniesienie jej rzędu. Przy ostrych krawędziach badać RMS na skończonej objętości i niezależne sondy odsunięte od krawędzi. Wybierać największy lokalny rozmiar spełniający próg. W wąskich szczelinach ograniczać krok normalny; duży krok styczny jest dopuszczalny tylko wtedy, gdy pole, krzywizna i certyfikowana rodzina elementów na to pozwalają. Produkcyjną decyzję sprawdzić ponownie na **rzeczywiście wygenerowanych** komórkach.

W ferromagnetyku dochodzi drugi zestaw informacji. Dla $A_\mathrm{ex}$ w J/m, $M_s$ w A/m i $K_\mathrm{eff}$ w J/m³ skale $\ell_\mathrm{ex}=\sqrt{2A_\mathrm{ex}/(\mu_0M_s^2)}$ i, dla dodatniego efektywnego członu jednoosiowego, $\Delta=\sqrt{A_\mathrm{ex}/K_\mathrm{eff}}$ pomagają dobrać pierwszy podział. Liczyć je lokalnie dla aktywnego materiału. Dla zadanej tekstury oceniać maksymalny obrót wektora jednostkowego w komórce oraz zintegrowane odchylenie energii wymiany $E_{\mathrm{ex},K}=\int_K A_\mathrm{ex}|\nabla\mathbf m|^2dV$ od rozdzielczego wzorca. W pobliżu jednorodności stosować składnik bezwzględny lub normalizację energią całej ściany. Materiały liczyć po własnych stronach interfejsu. Dla aktywnego DMI, anizotropii lub zadanej długości fali do kwalifikacji włączyć odpowiednią teksturę, energię lub liczbę elementów na falę. Zasada dotyczy fizyki jawnie aktywnej w badaniu. [Energia wymiany w Fullmagu](../../physics/fem_exchange.md) · [NIST, przykład zależności zbieżności od rozdzielczości](https://www.nist.gov/publications/numerical-micromagnetics-finite-difference-methods)

Złożyć lokalne ograniczenia pola, CAD, tekstury i użytkownika według właściciela. Najpierw porównać najmniejszy z aktywnych górnych limitów i największy z dolnych. Sprzeczne limity oznaczyć przed uruchomieniem Gmsh. Wygładzać przejście przez **zagęszczanie sąsiadów**, tak aby zachować wymagany drobny obszar. Ograniczyć propagację na granicach stref zgodnie z ADR 0027. Dla geometrii zgodnej wspólna triangulacja ściany ma spełniać warunki obu stron. Zmierzyć rzeczywisty wzrost między komórkami dzielącymi ścianę zgodnie z definicją `adjacent_size_growth.v1`. Sam parametr `growth_rate` nie stanowi pomiaru. [Kontrakt jakości i metryki](../../physics/0105-fem-meshing-production-acceptance.md)

### 3.5. Jedna iteracja Prepare i dobór gradacji

1. **Zamrozić wejścia.** Zapisać rewizję sceny, źródła, ograniczenia i ROI. Przygotować próbną reprezentację wyłącznie magnesów. Próbki każdej cienkiej ścianki i szczeliny utworzyć już na podstawie CAD, zanim powstanie pierwsza siatka objętościowa.
2. **Oszacować lokalny krok.** W komórkach pomocniczych sprawdzić dwa poziomy $h$ i $h/2$. Dzielić komórkę z przekroczonym budżetem i powtarzać pomiar w potomkach. Dopuszczać połączenie komórek, jeżeli ponowna ocena rodzica spełnia warunki wszystkich stanów próbnych i cech geometrycznych. To daje osobne mapy docelowego kroku w powietrzu i w każdym uprawnionym materiale.
3. **Przesiać marginesy i gradient.** Najpierw odrzucić pudełka o zbyt dużym wpływie ścian. Dla pozostałych przetestować kilka dopuszczalnych ograniczeń wzrostu między sąsiadami, przykładowo $g=1{,}15$, $1{,}30$ i $1{,}50$ w profilu kalibracyjnym. Na grafie sąsiedztwa obniżać docelowy krok sąsiada do najwyżej $g$ razy krok drobniejszej komórki, aż propagacja przestanie zmieniać mapę. Ręczne ograniczenia właściciela obowiązują na każdym kroku. Jeśli pominięto warianty ze względu na budżet, raport ma to pokazać.
4. **Sprawdzić najtańsze warianty w Gmsh.** Po zbudowaniu siatki zmierzyć krok, wzrost i błędy na rzeczywistych elementach. Dla ścisłej gradacji stosować iloraz maksymalnych długości krawędzi sąsiednich komórek na wspólnej ścianie i regułę odbioru z noty 0105. Obsługa dotychczasowego parametru gradacji przez Gmsh ma dziś charakter wskazówki. Osobno zbadać łuk, kierunek normalny, granice materiałów i najgorszą komórkę. Wzrost w dalekim powietrzu może przebiegać szybko tam, gdzie pole i jakość elementów na to pozwalają.
5. **Wybrać i opublikować wynik.** Wygrywa wariant spełniający limity dokładności i budżetu przy najmniejszym koszcie wśród ocenionych. W pierwszej wersji porządek kosztu to liczba rzeczywistych DOF potencjału, następnie magnetyzacji i deterministyczny identyfikator kandydata. Zapisać także czas przygotowania, pamięć i czas solve na potrzeby późniejszej kalibracji kosztu. Niespełniony warunek uruchamia lokalną korektę lub zmianę pudełka z zachowaniem historii prób.


## 4. Kolejność wdrożenia i kryteria odbioru

Każdy etap kończy się osobnym, zweryfikowanym fragmentem na branchu zadania. Nazwy nowych modułów i testów poniżej są propozycją wdrożeniową. Polecenia dla istniejących testów i materiał do odtworzenia dzisiejszych pomiarów są na końcu.

### Etap 1/9. Kontrakt naukowy i wartości wzorcowe

- [ ] Utworzyć `docs/physics/fem-field-guided-meshing.md` z mapą źródeł. Powiązać noty [0102](../../physics/0102-airbox-mesh-grading-geometric.md), [0105](../../physics/0105-fem-meshing-production-acceptance.md), [0107](../../physics/0107-airbox-feature-refinement.md) i ADR 0027. Opisać równania, znaki, SI, osobne błędy źródła, ściany, geometrii i interpolacji oraz zakres dla czterech kombinacji solver–urządzenie.
- [ ] Zamrozić geometrię, stany, sondy w metrach, referencje, kwadratury i tolerancje przed strojeniem. Objąć kulę, bilayer, zakrzywione warstwy, szczelinę pojedynczego obiektu i ścianę domenową. Jednorodne pole, stała dodana do potencjału i zmiana znaku $\mathbf M$ są kontrolami.
- **Odbiór.** Niezależny od runtime przykład odtwarza wartości wzorcowe. Drugi sposób całkowania lub różniczkowania potwierdza znak i jednostki. Ulepszenie samego wskaźnika bez poprawy rzeczywistej obserwabli nie zamyka kwalifikacji.

### Etap 2/9. DSL, zapis zamiaru i zgodność starych modeli

- [ ] Dodać `StudyAirboxHandle.auto(enabled: bool, *, field_atol=None, field_rtol=None, max_dofs=None)` oraz `GeometryMeshHandle.auto(enabled: bool)` w `world.py`. Bool, liczby skończone, budżet oraz aktywny kontekst właściciela podlegają walidacji. Obiekt wiąże się przez niezmienny `object_id`. Nie używać nazwy ani typu obiektu do aktywacji fizyki.
- [ ] Rozszerzyć `FemMeshPolicyIR` w nowej wersji schematu. Proponowane pole `/mesh_semantics/requested_policy/automatic` zawiera zakres airboxa, listę identyfikatorów magnesów, zamówione tolerancje, politykę stanów próbnych, identyfikator profilu. Dane wyliczone i ciężkie tablice trafiają do raportu realizacji. Dotychczasowy writer v1 i fingerprint bez auto mają zachować zgodność bajtową. Obsłużyć adapter wejść v0.3 oraz natywny odczyt v0.4. Starszy czytnik odrzuca nierozpoznaną wersję z przyczyną. Nie wstawiać fikcyjnego `far_element_size` do intencji auto.
- [ ] Uzupełnić `emit_mesh_workflow` i katalog `build_dsl_schema_v1`. Testy Python → IR → eksport → ponowne wczytanie oraz SceneDocument → ten sam IR. Testy odróżniają dawne `universe(mode="auto", padding=...)`, `maximum_element_size="auto"`, nowe auto i jawne wyłączenie. [Eksport](../../../packages/fullmag-py/src/fullmag/runtime/script_builder/domains/mesh_workflow.py) · [Katalog DSL](../../../packages/fullmag-py/src/fullmag/runtime/dsl_schema.py) · [Test typed IR](../../../crates/fullmag-authoring/tests/fem_mesh_policy_roundtrip.rs)
- **Odbiór.** Stary golden `test_mesh_policy_v03_writer_golden.py` nadal przechodzi. Nowy `test_auto_mesh_policy_roundtrip` porównuje skrypt, IR i fingerprint po zmianie nazwy obiektu oraz po zmianie faktycznej tolerancji.

### Etap 3/9. Cechy geometrii, warstwy i prześwity

- [ ] Dodać do `fullmag/meshing` moduł `_mesh_features.py`, który z fragmentów OCC lub certyfikowanej powierzchni zwraca próbki w układzie świata z właścicielem, typem strefy, normalną, krzywizną, parą płatów, lokalną grubością/prześwitem i oszacowaniem rozdzielczości danych. Priorytet próbkowania mają szczeliny, otwory, podcięcia, krawędzie i oba końce cienkiej warstwy.
- [ ] Rozszerzyć `_airbox_feature_fields.py` o lokalne pary płatów i przekazanie ograniczeń niezależnie do odpowiednich objętości i powierzchni. Zachować stare sterowanie ręczne. Wykryć wąski rowek w jednej bryle U, w tym dwie części tej samej powierzchni CAD. Dodać kontrolę negatywną dla topologicznie sąsiednich trójkątów jednej płaskiej ściany i dla par zasłoniętych przez trzeci materiał. Limit pracy BVH kończy się diagnostyką z nieprzebadanym zakresem.
- [ ] Dla warstw zakrzywionych weryfikować płaty od wewnątrz i z zewnątrz, a grubość mierzyć normalnie. Użyć siatki izotropowej, o ile spełnia warunki. Obsługę elementów kierunkowych i ekstruzji po normalnych włączyć dla rodzin z certyfikatem dodatniego Jacobianu, braku przecięć i wymaganej liczby warstw.
- **Odbiór.** `test_auto_mesh_geometry_features` porównuje mapę prześwitu i odchyłkę od CAD z analityką; sprawdza stożkową szczelinę, cienką łupinę, wnękę jednego obiektu, siodło, kontakt i obrót całej sceny. Bramka działa również przy $\mathbf H=0$.

### Etap 4/9. Potencjał otwarty i pokrycie stanów magnetycznych

- [ ] Dodać `_magnetostatic_reference.py` z interfejsem `sample(points_m, state) -> (potential_A, H_Apm, error_estimate)`. Źródła istnieją wyłącznie w magnetycznych częściach siatki pomocniczej. Zdefiniować orientację każdej ściany, skoki $M_s\mathbf m$, kwadraturę bliską i pomiar błędu grupowania w dalekim polu. Cache części geometrycznej może obsłużyć wiele stanów poprzez liniowość operatora.
- [ ] Porównać pole i potencjał z kulą i skończonym prostopadłościanem **wewnątrz i na zewnątrz**, ze skokiem jednej składowej normalnej i ciągłością stycznej $\mathbf H$ bez prądu swobodnego. Pary zgodne, przeciwne oraz zerowy całkowity moment sprawdzają znoszenie składowych. Porównywać cały wektor także na symetrycznej płaszczyźnie, na której jedna składowa znika.
- **Odbiór.** `test_open_field_reference` spełnia budżet źródeł po zagęszczeniu ich reprezentacji na niezależnych próbkach. Wpływ odległych grup ma zbadany błąd względem bezpośredniej sumy, a limity pamięci i liczby par dają deterministyczny status.

### Etap 5/9. Dobór zewnętrznych granic

- [ ] Dodać `_airbox_extent.py`. Wejścia to geometria, ustalone ROI, próbki źródeł, faktyczna strategia demag, osie otwarte i ograniczenia użytkownika. Wyniki to sześć współrzędnych granic, lista ocenionych kandydatów, miary błędu i koszt. Implementować kolejno Dirichleta i izolowany `dipole` Robin. Porównać definicję $R_\star$ i ścian z plannerem/natywnym solverem w teście zgodności wspólnego zestawu przypadków.
- [ ] Dla każdego kandydata zmierzyć błędy względem przestrzeni otwartej osobno na magnesach, w szczelinach i na sondach. W finalistach zwiększyć rozdzielczość problemu pomocniczego. Zapisać wartość $\beta$, błąd tej pomocniczej dyskretyzacji, koszt i przyczynę przyjęcia lub odrzucenia. Dla ręcznej granicy porównać z tolerancją i zgłosić rezultat.
- **Odbiór.** `test_airbox_extent_two_layers` przechodzi dla obu warunków oraz przypadku asymetrycznych marginesów. Na sferycznym brzegu poprawka dla jednorodnie namagnesowanej współśrodkowej kuli ma dla Dirichleta względny błąd pola wewnętrznego $(a/R)^3$; dokładny dipolowy Robin $\beta=2/R$ usuwa ten składnik. W obu testach rozdzielić błąd geometrii od błędu brzegu. PBC dopuszczać dopiero po osobnej walidacji okresowego jądra i zgodnej redukcji. Dla okresowości 2D uwzględnić składową zerową, warunek Neumanna i ustalenie cechowania; okres komórki pozostaje wiążący.

### Etap 6/9. Realizacja mapy pola w powietrzu

- [ ] Dodać `_field_mesh_size.py` z oceną `eta_H` dla P1/P2 oraz rzeczywistych rodzin elementów. Rozdzielić rząd geometrii, potencjału i magnetyzacji. Gdy faktycznie wybrana topologia zmienia przestrzeń potencjału, przeliczyć ocenę lub odrzucić próbę. Rozpoczynać od cech CAD i lokalnie dzielić komórki, które przekraczają próg.
- [ ] Wpiąć przestrzenne pole w `_build_field_stack` i generator wspólnej domeny. Interpolować je ze spójnej siatki pomocniczej lub próbek o sprawdzonym pokryciu. Przypisać jawny rozmiar oddalony od źródeł. Dla Gmsh sprawdzić interpolację na środkach, powierzchniach i pomiędzy próbkami; izolowane wartości punktowe nie dowodzą ciągłego pokrycia. Zachować lokalne dolne limity właścicieli i skalowanie metrów do jednostek CAD. [Instrukcja Gmsh, pola rozmiaru](https://gmsh.info/doc/texinfo/gmsh.html#Specifying-mesh-element-sizes)
- [ ] Po budowie zmierzyć rozmiary w szczelinie i dalekim polu, dodatniość objętości/Jacobianu, zgodność interfejsu i faktyczne $\eta_{H,K}$. Zastosować ograniczoną liczbę ponowień, zwięźle raportując niezrealizowane ograniczenia. Rezygnować z nadmiarowych obliczeń na obszarach o stabilnym polu.
- **Odbiór.** `test_airbox_local_field_size` odróżnia przypadki P1 i P2 z tabeli, poprawnie obsługuje zerowe pole oraz zagęszcza szczelinę bez niekontrolowanego wzrostu liczby odległych elementów. Test niezmienności siatki magnetycznej porównuje współrzędne, łączność i przypisania materiałów.

### Etap 7/9. Lokalna optymalizacja siatki ferromagnetyka

- [ ] Dodać `_magnetic_mesh_size.py`. Dla każdej strefy właściciela łączyć geometrię, teksturę, aktywne parametry materiału i pole. Używać rzeczywistej przestrzeni wektorowej magnetyzacji. Kierunek po normalizacji służy do porównania kątów, a energię liczyć zgodnie z dyskretnym operatorem i regułą całkowania Fullmaga. Zapisać wyniki składowych energii osobno, aby znoszenie błędów nie przepuściło nadmiernie grubej siatki.
- [ ] Najpierw zakwalifikować stały materiał i ścianę domenową. Następnie dwie strefy o różnych $A_\mathrm{ex},M_s,K$, ścianę przy przewężeniu, cienką zakrzywioną ściankę, wreszcie reprezentatywne wzbudzenia dla dynamiki. Dla jednorodnego stanu początkowego uwzględnić materiałową skalę startową i stany próbne badania. Dla zamrożonej lub zaimportowanej siatki zaoferować ocenę możliwej dokładności w granicach trybu.
- [ ] Po zmianie siatki ciała ponownie próbkować analityczną teksturę w układzie świata. Dla wejścia dyskretnego użyć jawnego odwzorowania per materiał, zapisać jego błąd oraz zmianę momentu magnetycznego każdego obiektu. Ponownie ocenić pole źródeł na tych samych sondach, w tym przy rowku. Jeżeli różnica wyczerpuje budżet źródeł, wrócić do doboru granic i siatki. Siatki oraz źródła z ostatniej zaakceptowanej iteracji publikować wspólnie.
- **Odbiór.** `test_magnetic_mesh_texture_wall` wykrywa zbyt gruby podział w ścianie również przy zerowym polu demag. Przechodzi kontrola stałej magnetyzacji oraz zachowanie grubości geometrycznej w jednorodnie namagnesowanej powłoce. Wariant z wolną wspólną powierzchnią spełnia ograniczenia obu stron, a wariant przypięty zwraca wskazanie powierzchni blokującej dalszą poprawę.

### Etap 8/9. Prepare, Control Room, zapis i ponowne użycie

- [ ] Umieścić obliczenia fizyczne we wspólnym przygotowaniu wejść dla headless oraz sesji. Zwykła operacja `mesh_build` opisana w ADR 0074 nadal działa bez materiałów. Prepare może użyć jej siatki jako wejścia geometrycznego, a przy aktywnej polityce auto publikuje końcową siatkę dopiero po porównaniu pełnego klucza. Plikowy skrypt, zmiana w Inspectorze i ponowne otwarcie projektu muszą prowadzić do tego samego wyniku.
- [ ] W preflight zapisać rewizję sceny, identyfikatory geometrii/transformacji, materiały i tekstury, ROI, stany próbne, BC, rzędy, ograniczenia i budżet. Dodać do klucza wersje algorytmu, meshera i strategii. Atomowo opublikować siatkę, mapy i raport pod tą samą rewizją. Zmiana tekstury, `Ms` lub BC unieważnia rekomendację pola również przy identycznym CAD. Test dwóch równoległych przygotowań, anulowania, restartu i ponownego użycia zgodnego wyniku ma wykluczyć adopcję częściowo zapisanej albo przestarzałej siatki. [Utrwalenie siatki](../../../packages/fullmag-py/src/fullmag/meshing/persistence.py) · [Przyjęcie przygotowanego wyniku](../../../crates/fullmag-application/src/preparation.rs)
- [ ] W istniejącym zasobie meshing i `SharedDomainBuildReport` dodać wymiary, poziomy dokładności, kwantyle i maksima z lokalizacją, role/markery, błędy źródła/ścian/interpolacji, mierzone DOF, czas i status. Duże mapy wydać jako wersjonowany artefakt binarny z jednostkami i identyfikatorem topologii. Rozszerzyć OpenAPI v2, wygenerowanego klienta i istniejące Inspectory Airbox/Object. Pokazać wartości zadane i osiągnięte oraz powód ograniczenia; po eksporcie zachować `auto(True)`. [Raport](../../../packages/fullmag-py/src/fullmag/meshing/mesh_build_report.py) · [Metryki API](../../../crates/fullmag-api/src/router_v2/handlers/meshing/airbox_evidence.rs) · [Inspector](../../../apps/control-room/src/modules/inspector/inspectors/universe/UniverseAndAirboxSpec.tsx)
- **Odbiór.** Test API i przeglądarkowy przechodzi pełny cykl edycja → Prepare → raport → eksport → odtworzenie oraz kontrolowane anulowanie. Potwierdzić stabilność paneli Object/Airbox i widoczny canvas z działającym WebGL dla warstwy mapy. Zwykłe uruchomienia zachowują deklarowany tryb CPU/GPU.

### Etap 9/9. Kwalifikacja naukowa, koszt i włączenie ustawień domyślnych

- [ ] Porównać trzy rodziny siatek na tych samych stanach, BC, sondach i tolerancjach solverów: ręcznie zagęszczony wzorzec, najlepsza przechodząca siatka jednorodna i automatyczna. Niezależnie zmieniać (A) położenie ścian przy stałych zasadach w pobliżu magnesów, (B) wyłącznie rozdzielczość powietrza przy stałym pudełku i zamrożonej siatce materiału, (C) rozdzielczość ciał przy zakwalifikowanym otoczeniu. Zapisać tożsamość faktycznej siatki ciał w A/B. W C porównywać poprzez te same fizyczne sondy i całki, nie przez indeks węzła dwóch siatek.
- [ ] Na dwóch warstwach zebrać RMS wektorowego $H_\mathrm{demag}$ w każdej warstwie i szczelinie, sondy przy obu końcach, $E_\mathrm{demag}$ w J i wynik obu orientacji. Na zagiętym filmie dodatkowo sprawdzić lokalne przekroje normalne; na ścianie magnetycznej $E_\mathrm{ex}$, energię anizotropii i błąd kierunku. Wzorzec zagęszczać do zmiany mierzonej obserwabli mniejszej niż 1/3 jej tolerancji. Dla trybów modalnych dopiero identyfikacja tych samych modów i zbieżność ich częstotliwości uprawniają do deklaracji wsparcia.
- [ ] Przed uruchomieniem zamrozić kryteria dla poszczególnych przypadków. Propozycja pierwszej kalibracji pola to $a_H=1000\ \mathrm{A/m}$ i $r_H=0{,}02$ dla błędu RMS w **każdym** ROI, ocenianego względem dokładniejszego wzorca. Dla wzorców o niezerowej energii cel to błąd energii ≤1%, dla danych bliskich zeru użyć jawnego progu bezwzględnego w J wyprowadzonego ze skali $\mu_0 M_s^2 V/2$ danego przypadku. Osobno mierzyć zachowanie sond. Progu wykrywania błędu w pomocniczym modelu nie przepisywać na wynik pełnego solve.
- [ ] Raportować liczbę komórek/DOF, czas przygotowania, pamięć szczytową, czas jednego rozwiązania Poissona i całkowity czas dla jednego oraz wielu stanów. Dla warstw i nieregularnej bryły sprawdzić, czy istnieje wariant o mniejszej liczbie DOF przy tej samej dokładności. Korzyść czasową wyliczać łącznie z kosztami preobliczeń i oddzielnie przy ponownym użyciu siatki. Włączyć domyślny profil dla danej rodziny geometrii/BC dopiero po przejściu bramek. Zachować możliwość powrotu do jawnych ustawień.
- **Odbiór.** Zarządzany FEM CPU oraz niezależnie FEM GPU z tym samym IR i identyfikacją urządzenia przechodzą bramki naukowe. Zgromadzić receipt, wersje źródeł/binarium, hashe rezultatów i osobny dowód przeglądarkowy. Raport musi oddzielać oszczędność osiągniętą w 1D, na siatce 3D i w pełnym solve.

## 5. Wyniki wykonanych prób

### 5.1. Dwie płaskie warstwy i wpływ granic

Każda warstwa ma $200\times100\times4$ nm, między nimi jest 4 nm powietrza. Środki grubości leżą na $z=\pm4$ nm, a $M_s=800$ kA/m. W pomiarze rozmiaru pudełka oba wektory magnetyzacji są skierowane w $+z$. Otwarty potencjał i trzy składowe pola pochodzą z analitycznych całek po czterech prostokątnych powierzchniach z ładunkiem. Użyto tych samych źródeł dla każdego marginesu $p$. [Geometria, wzorzec i Dirichlet](2026-12-09-fem-airbox-auto/two_layers.py) · [Korekta Robina](2026-12-09-fem-airbox-auto/robin_box.py)

| Margines $p$ [nm] | Dirichlet, maks. błąd $H_z$ na linii [kA/m] | Robin, maks. błąd $H_z$ na **tej samej linii** [kA/m] | Robin, $\beta$ [$10^6$ m⁻¹] | Robin, maks. / RMS błędu wektora w ROI [kA/m] | Robin, RMS różnicy między rozdzielczościami* [kA/m] |
|---:|---:|---:|---:|---:|---:|
| 25 | 59,177 | 3,256 | 16,000 | 3,220 / 1,895 | 0,0945 |
| 50 | 19,322 | 0,791 | 13,333 | 0,791 / 0,419 | 0,0180 |
| 100 | 4,193 | 0,141 | 10,000 | 0,129 / 0,0646 | 0,00237 |
| 150 | 1,473 | 0,0738 | 8,000 | 0,0682 / 0,0510 | 0,00052 |

\* RMS **wektora różnic** pomiędzy rozwiązaniami pomocniczymi przy kroku około 10 i 5 nm. Błędy Robina podano dla drobniejszego podziału. Krok rozwiązuje wyłącznie gładką poprawkę harmoniczną. Wspólna linia dla obu warunków obejmuje 100 punktów $x=0,\ldots,99$ nm, $y=z=0$. Dodatkowe ROI Robina obejmuje 45 punktów w płaszczyźnie szczeliny $x\in[-80,80]$, $y\in[-40,40]$, $z=0$ nm.

Dla ilustracyjnego progu 5 kA/m na tej samej linii najpierw przeszedł margines 100 nm dla Dirichleta oraz 25 nm dla Robina spośród czterech kandydatów. Przy 25 nm zmiana kroku pomocniczego Robina z około 10 na 5 nm zmieniła $H_z$ na linii maksymalnie o 0,133 kA/m. W płaskim ROI względny RMS dla Robina spadł z 2,269% przy 25 nm do 0,502% przy 50 nm. Produkcyjny wybór ma dodatkowo przejść kryteria w samych magnesach, pozostałych ROI i stanach próbnych. Dla Dirichleta zwiększenie liczby modów na oś z 36 do 52 i punktów kwadratury z 78 do 100 zmieniło badaną składową o mniej niż 1 A/m. Dla Robina kontrola liniowego potencjału harmonicznego odtworzyła gradient z błędem maksymalnym $1{,}99\cdot10^{-4}$ A/m.

### 5.2. Gdzie zagęścić siatkę w szczelinie między warstwami

Porównano dwa miejsca na osi $y=z=0$. Odległość do prawego końca wynosi odpowiednio 60 nm ($x=40$) i 2 nm ($x=98$). Wokół każdego miejsca sześcian o boku $h$ podzielono na sześć tetraedrów. Tabela podaje maksimum z sześciu wartości $\eta_{H,K}$ dla liniowej i kwadratowej interpolacji **potencjału**, w kA/m. Zwiększenie rzędu kwadratury z 6 do 10 zmieniło każdy wynik o mniej niż 0,1 A/m. Osobny test odtworzył dokładny gradient wielomianu drugiego stopnia dla P2. [Skrypt porównania P1 i P2](2026-12-09-fem-airbox-auto/two_layers.py)

| Bok $h$ [nm] | P1, $x=40$ | P1, $x=98$ | P2, $x=40$ | P2, $x=98$ |
|---:|---:|---:|---:|---:|
| 1 | 0,10465 | 19,10927 | 0,00297 | 2,84131 |
| 0,5 | 0,05151 | 8,82388 | 0,00074 | 0,68749 |
| 0,25 | 0,02556 | 4,23382 | 0,00019 | 0,16908 |
| 0,125 | 0,01273 | 2,07298 | 0,00005 | 0,04193 |

Przy tym samym demonstracyjnym progu 5 kA/m bok 1 nm przechodzi w głębi szczeliny dla obu rzędów. Blisko końca warstwy P1 potrzebuje 0,25 nm spośród sprawdzonych boków, a P2 mieści się w progu przy 1 nm. Dla przeciwnych magnetyzacji w punkcie $(98,0,0)$ nm wyszło $H_z\simeq0$ i $H_x=204{,}09$ kA/m. Próba oparta tylko na jednej składowej pominęłaby to pole. Wynik określa lokalny błąd interpolacji zadanego rozwiązania. O błędzie końcowego rozwiązania Galerkina decyduje osobna bramka z etapu 9.

### 5.3. Zakrzywione warstwy o zmiennej grubości i analityczne pole w szczelinie

Dwie rozłączne sferyczne powłoki mają promienie zewnętrzne 20 i 15 nm, a ich środki są oddalone o 38 nm. Przesunięcie środka każdej wewnętrznej wnęki daje zmienne grubości 1,508–2,492 nm i 1,119–1,881 nm. Pole w przestrzeni otwartej wynika dokładnie z superpozycji potencjałów jednorodnie namagnesowanych kul zewnętrznych i odjętych wewnętrznych. Zbadano dwa kierunki magnetyzacji $M_s=800$ kA/m i kontrolę zerowych źródeł. [Geometria, potencjał sfer i test interpolacji](2026-12-09-fem-airbox-auto/curved_gap.py)

Na osi powierzchnie dzieli 3 nm. Poza osią, przy $y=8$ nm, pozioma szerokość szczeliny wynosi 6,981 nm. Z punktów na obu powierzchniach zmierzono odległości do najbliższego punktu przeciwległej kuli, odpowiednio 6,234 i 6,546 nm. Każdy odcinek jest w powietrzu i dochodzi normalnie do powierzchni docelowej. Do doboru kroku użyto mniejszej z tych dwóch wartości. W samej powłoce użyto zachowawczo globalnych minimów grubości. Przy $N_a=4$, $N_f=3$ otrzymano geometryczne limity kroku w powietrzu 0,750 nm na osi i 1,559 nm poza osią, a w magnesach odpowiednio 0,503 i 0,373 nm dla lewej i prawej powłoki. Wszystkie te limity obowiązują również przy zerowym polu.

Test pola obejmuje obliczenie $-\nabla I_p\phi$ oraz kwadraturę objętościową na sześciu tetraedrach całkowicie leżących w szczelinie. Lokalny budżet to $0{,}5(1000\ \mathrm{A/m}+0{,}02\,\mathrm{RMS}(\|\mathbf H\|))$, przeliczany przy zagęszczaniu. Tabela podaje budżet komórki wyjściowej, wskaźnik przy geometrycznym $h$ i największy zaakceptowany bok spośród kolejnych podziałów przez dwa.

| Położenie i wspólny kierunek $\mathbf M$ | Geometryczne $h$ [nm] | Budżet wyjściowy [A/m] | P1, błąd na starcie [A/m] | P1, końcowe $h$ [nm] | P2, błąd na starcie [A/m] | P2, końcowe $h$ [nm] |
|---|---:|---:|---:|---:|---:|---:|
| Oś, $+x$ | 0,750 | 2767 | 1510 | 0,750 | 308 | 0,750 |
| Oś, $+y$ | 0,750 | 1647 | 989 | 0,750 | 222 | 0,750 |
| Poza osią, $+x$ | 1,559 | 1850 | 16 596 | 0,0974 | 542 | 1,559 |
| Poza osią, $+y$ | 1,559 | 975 | 10 691 | 0,0974 | 228 | 1,559 |

Przy zerowych źródłach oba rzędy dały zerowy wskaźnik i zachowały rozmiary geometryczne. Przy aktywnym polu P1 poza osią wymagał dodatkowego zagęszczenia mimo **szerszej szczeliny**. P2 przeszedł na obu geometrycznych rozmiarach. Wdrożenie powinno używać faktycznego rzędu potencjału i respektować ograniczenie `hmin`. Krok 0,0974 nm dotyczy interpolacji P1 w tym modelu i przy wybranej tolerancji. Jeśli dochodzi do konfliktu z dolnym limitem użytkownika, raport ma podać osiągnięty błąd. Zmiana rzędu kwadratury z 4 na 8 zmieniła wskaźniki maksymalnie o 0,0173 A/m. Kontrola P2 na wielomianie kwadratowym dała błąd pola do $1{,}42\cdot10^{-10}$ A/m.

### 5.4. Nieregularny ferromagnetyk i rowek w jednej bryle

W istniejącym teście Fullmaga dwie kule o promieniu 50 nm rozdziela szczelina 20 nm. Po włączeniu `narrow_region_resolution=1` liczba komórek powietrza w środkowej części szczeliny wzrosła z 89 do 3017, a ich średnia objętość zmalała z 322,31 do 8,32 nm³. Osobno `curvature_factor=0.2` zmniejszył średnią objętość powietrznych komórek, których centroid jest do 10 nm od kuli, z 455,49 do 264,35 nm³. To dzisiejszy pomiar na zadanym podobszarze. [Geometria i definicje obu podobszarów](../../../packages/fullmag-py/tests/test_airbox_feature_refinement.py)

W drugim doświadczeniu z prostopadłościanu $240\times160\times20$ nm odjęto walec o promieniu 30 nm i osobny prostokątny rowek szerokości 36 nm, otwarty na brzegu. Powstał **jeden obiekt magnetyczny** z krzywoliniowym wcięciem i naprzeciwległymi płaskimi ścianami rowka. Użyto wspólnej domeny OCC Fullmaga, airboxa $800^3$ nm³, liniowych tetraedrów, zadanego rozmiaru ciała 30 nm i dalekiego powietrza 60 nm. [Skrypt generacji i pomiar rzeczywistych tetraedrów](2026-12-09-fem-airbox-auto/irregular_mesh.py)

Na zaokrąglonym wcięciu `curvature_factor=0.1` zwiększył liczbę trójkątów na powierzchni walcowej z 16 do 502. Maksymalna **zmierzona** odchyłka od powierzchni OCC zmalała z 3,380 do 0,087 nm, a 95. percentyl z 3,358 do 0,054 nm. Mierzono centroidy trójkątów i środki ich krawędzi. W badanym pasie powietrza średnia długość krawędzi komórki spadła z 25,48 do 5,26 nm. Oba warianty miały dodatnie objętości zorientowane wszystkich tetraedrów.

W prostym rowku tego samego ciała istniejący `narrow_region_resolution=1` znalazł dwie grupy ścian w całej scenie (obiekt i zewnętrzny brzeg). Średnia długość krawędzi w badanej części rowka zmieniła się jedynie z 27,96 na 27,77 nm. Ten przypadek wymaga wyszukiwania par **płatów** również wewnątrz jednego obiektu w etapie 3. Zliczanie obiektów ani przyrost łącznej liczby tetraedrów nie wykrywają tego problemu.

Przez rowek poprowadzono pięć odcinków długości 36 nm, prostopadłych do prostych ścian. Dla każdej siatki odcinki pokryły się w całości z komórkami powietrza. Każdy musiał przeciąć co najmniej cztery różne tetraedry, a odcinek wewnątrz jednego tetraedru mógł mieć najwyżej 9 nm. Ręczna kontrola użyła istniejącego pola Gmsh `Box` z celem 5 nm w rowku i przy obu ścianach magnetycznych.

| Wariant rzeczywistej siatki | Tetraedry ogółem | Min.–maks. liczby komórek przez rowek | Najdłuższy odcinek w komórce [nm] | Oba warunki w pięciu przekrojach |
|---|---:|---:|---:|---|
| Bazowy | 23 798 | 3–6 | 21,240 | Nie |
| Obecna reguła szczelin | 25 464 | 3–6 | 22,516 | Nie |
| Obecna reguła krzywizny | 35 718 | 3–8 | 20,160 | Nie |
| Obie obecne reguły | 37 092 | 4–7 | 23,175 | Nie |
| Ręczne pole lokalne 5 nm | 28 024 | 22–26 | 5,667 | Tak |

Ręczne wymuszenie potwierdza wykonalność celu. Liczba komórek materiału wzrosła z 474 do 1550, a liczba wspólnych faset powietrze–magnes z 380 do 934. We wszystkich pięciu siatkach deklarowane fasety interfejsu pokryły się ze ścianami wyznaczonymi z sąsiedztwa komórek. Każda ściana miała co najwyżej dwóch właścicieli, a wszystkie objętości zorientowane były dodatnie. Wariant z obiema obecnymi regułami przeszedłby test oparty wyłącznie na liczbie przeciętych elementów. Pomiar najdłuższego odcinka ujawnił, że ponad 23 nm szczeliny przypadało na jeden element.

### 5.5. Rzeczywista siatka 3D dwóch cienkich zakrzywionych ferromagnetyków

Zbudowano współosiowe pierścienie o wysokości 8 nm. Pierwszy magnes zajmuje promienie 40–44 nm, szczelina powietrzna 44–48 nm, drugi magnes 48–52 nm, a zewnętrzne powietrze 52–60 nm. W tej próbie geometrycznej dziedzina zaczyna się na promieniu 40 nm. Gmsh/OCC po fragmentacji współdzieli powierzchnie między wszystkimi sąsiednimi strefami. Przez wszystkie trzy warstwy poprowadzono odcinki **wzdłuż miejscowej normalnej** pod kątami 29°, 73° i 137° na wysokości $z=0$. Mierzono ich rzeczywiste przecięcia z liniowymi tetraedrami, włącznie z położeniem przejścia między materiałami. [Skrypt generacji, przecięcia i gradacji](2026-12-09-fem-airbox-auto/curved_mesh.py)

Na każdej sondzie wymagano co najmniej trzech komórek przez 4 nm materiału i czterech przez 4 nm powietrza. Każdy odcinek w jednej komórce musiał też mieć długość najwyżej 1,3333 nm w magnesie i 1 nm w szczelinie. Porównano nastawy ręczne, aby sprawdzić, jakie pole rozmiaru może zrealizować generator. Warianty stopniowe utrzymują $h=0{,}7$ nm w obu magnesach i w szczelinie, a następnie liniowo zwiększają rozmiar do 3 nm w zewnętrznym powietrzu. Osobna próba wykorzystuje pole `Cylinder` o skokowej zmianie rozmiaru.

| Zastosowane pole rozmiaru | Tetraedry | Najdłuższy odcinek w wewn. magnesie [nm] | W szczelinie [nm] | W zewn. magnesie [nm] | Minimum / 5. percentyl jakości SICN |
|---|---:|---:|---:|---:|---:|
| Jednorodne 3 nm | 11 052 | 2,962 | 3,093 | 2,062 | 0,375 / 0,667 |
| Skokowe 0,7 → 3 nm | 318 851 | 0,990 | 0,568 | 0,686 | 0,000234 / 0,499 |
| Liniowy wzrost na 4 nm | 385 884 | 0,818 | 0,685 | 0,960 | 0,305 / 0,524 |
| Liniowy wzrost na 8 nm | 401 880 | 0,818 | 0,685 | 0,660 | 0,330 / 0,539 |
| Jednorodne 0,7 nm | 626 156 | 0,757 | 0,719 | 0,798 | 0,333 / 0,542 |

Na siatce 3 nm każda sonda przecięła w szczelinie tylko trzy komórki. Po wprowadzeniu gradacji na 8 nm sondy przecinały 15–18 komórek w każdej z warstw magnetycznych i 16–17 w szczelinie. Na tych trzech promieniach niedobór pokrycia nominalnego odcinka CAD przez właściwy materiał lub szczelinę wyniósł najwyżej 0,0008 nm. Każda z siatek miała dodatnie objętości zorientowane i dodatnie minimum SICN. Skokowa zmiana rozmiaru dała najmniejszy SICN równy zaledwie 0,000234. Dlatego raport ma pokazywać również najgorszy element, nawet gdy percentyl wygląda dobrze. Jako dodatkowy próg kalibracyjny dla **tej izotropowej próby Tet4** proponujemy minimum SICN ≥0,1. Wówczas najtańszym z badanych wariantów spełniających także wymaganą rozdzielczość jest wzrost na 4 nm. Nota 0105 wymaga dziś minimum >0 i 5. percentyla ≥0,1. W etapie 9 trzeba zmierzyć wpływ najgorszych elementów na rozwiązanie Poissona, zanim ostrzejszy próg trafi do profilu auto. [Definicja i odbiór SICN w Fullmagu](../../physics/0105-fem-meshing-production-acceptance.md)

**Wynik kosztowy 3D.** Gradacja na 4 nm spełniła te same wymagania przekrojów co siatka jednorodna 0,7 nm i wymagała **o 38,4% mniej tetraedrów**. Pomiar dotyczy geometrii i jakości dyskretyzacji. Zbieżność pola, liczba iteracji Poissona i oszczędność czasu całego badania wymagają kwalifikacji FEM. Na rysunku oba panele pokazują ten sam rzeczywisty przekrój, niebieski pas to szczelina 4 nm.

![Przekrój rzeczywistych tetraedrów obu zakrzywionych magnesów i szczeliny. Po lewej krok jednorodny 3 nm, po prawej siatka z gradacją na odcinku 8 nm.](2026-12-09-fem-airbox-auto/curved_mesh.png)

### 5.6. Siatka wewnątrz ferromagnetyka przy zerowym polu demag

Użyto analitycznej ściany Blocha w materiale nieskończonym w poprzek i zmiennym wzdłuż $x$. Kierunek $\mathbf m=(0,\sin\theta,\cos\theta)$, $\theta=2\arctan[\exp(x/\Delta)]$ obraca się o $180^\circ$. Ponieważ $M_x=0$ i brak bocznych powierzchni, pole demag znika. Istnieje natomiast wymiana i anizotropia, więc wnętrze ściany wymaga rozdzielczości. Przyjęto $A_\mathrm{ex}=15$ pJ/m, $M_s=521$ kA/m i $K=161{,}95$ kJ/m³. Daje to $\Delta=9{,}624$ nm, $\pi\Delta=30{,}235$ nm oraz $\ell_\mathrm{ex}=9{,}378$ nm. Obliczenia objęły przedział $[-10\Delta,10\Delta]$. [Demonstrator ściany magnetycznej](2026-12-09-fem-airbox-auto/magnetic_wall.py) · [Parametry materiałowe w przykładzie Fullmaga](../../../examples/cofeb_finite_dispersion_gpu.py)

W węzłach zadano dokładne wektory jednostkowe. Wewnątrz elementu interpolowano wektor liniowo. Do porównania kątów normalizowano interpolowany kierunek, energię liczono z surowego pola P1. Wymiana na przedziale wynosi $A_\mathrm{ex}\|\mathbf m_1-\mathbf m_0\|^2/h$. Anizotropię oceniono z dokładnej całki P1 i osobno przy udziale $h/2$ każdego węzła. Drugi sposób jest jednowymiarowym odpowiednikiem węzłowych wag masowych obecnej ścieżki FEM Fullmaga. Jako stan odniesienia do energii ściany przyjęto jednorodną oś łatwą; wynik analityczny dla każdej składowej wynosi $3{,}11721\cdot10^{-3}$ J/m² przekroju. [Operator natywny](../../../backends/fem/cpu/mfem/interactions/anisotropy_uniaxial.cpp) · [Definicja anizotropii](../../physics/0402-uniaxial-anisotropy.md)

| Reguła anizotropii | Siatka | Przedziały 1D | Maks. próbkowany błąd kierunku [°] | Błąd wymiany | Błąd anizotropii | Błąd sumy |
|---|---|---:|---:|---:|---:|---:|
| Wagi węzłowe | Jednorodna | 58 | 0,4242 | −0,9792% | ≈0% | −0,4896% |
| Wagi węzłowe | Lokalnie zagęszczona | 42 | 0,4769 | −0,4758% | +0,7419% | +0,1330% |
| Dokładna całka P1 | Jednorodna | 68 | 0,3032 | −0,7147% | +0,9557% | +0,1205% |
| Dokładna całka P1 | Lokalnie zagęszczona | 46 | 0,4139 | −0,4091% | +0,9736% | +0,2822% |

W obu rodzinach szukano najmniejszej liczby przedziałów spełniającej kąt ≤0,5° i wartości bezwzględne względnych błędów wymiany, anizotropii i sumy **każda** ≤1%. Dla drugiej rodziny krok rośnie od środka ściany zgodnie z odwrotnością lokalnej szybkości obrotu, do czterokrotności kroku centralnego. W wersji z wagami węzłowymi ta rodzina potrzebowała **o 27,6% mniej przedziałów**, a przy dokładnej całce P1 o 32,4%. Jednorodna magnetyzacja dała zgodne energie na obu typach siatek, m.in. zerową wymianę. Jest to pomiar interpolacji zadanej tekstury w 1D. Czas rzeczywistej relaksacji, wyliczona szerokość ściany i oszczędność DOF w magnesie 3D są do zmierzenia w etapie 9.

## 6. Zakres kwalifikacji i decyzja o udostępnieniu

| Realizacja | Zachowanie projektowane dla `auto(True)` | Dowód wymagany przed udostępnieniem |
|---|---|---|
| FDM CPU | Walidacja DSL/IR zgłasza, że operacja wymaga domeny FEM. | Test starego skryptu FDM i test jawnego żądania auto. |
| FDM GPU | Taka sama walidacja dla siatki kartezjańskiej. | Test zachowania zamówionego urządzenia i diagnostyki. |
| FEM CPU | Najpierw izolowany Poisson, $\mu_r=1$, zgodna domena OCC z tetraedrami oraz zweryfikowany Dirichlet lub dipolowy Robin. Optymalizacja materiału ma własny zakres. | Managed CPU: statyczne pola, energie, geometria i koszt na siatce z Prepare względem drobnego wzorca. |
| FEM GPU | Ten sam zamiar w IR i te same kryteria siatki. Przygotowanie geometryczne/pomocnicze zapisuje własne urządzenie. Wymuszony solve GPU musi rzeczywiście wykonać się na GPU. | Odrębny receipt wykonania CUDA, parytet CPU/GPU na tej samej siatce oraz zbieżność względem wzorca. |

**Dalsze rodziny.** Okresowość wymaga zgodnego źródła odniesienia, cechowania i parowania powierzchni. Przy strategii FEM–BEM bez zewnętrznej siatki powietrza optymalizację ciała można kwalifikować oddzielnie. Przy zadanej niejednorodnej przenikalności, materiałach miękkich o indukowanej odpowiedzi lub dodatkowych prądach należy rozpoznać równania rzeczywiście aktywne w problemie. Model powierzchniowych i objętościowych ładunków zadanej $\mathbf M$ w jednorodnym $\mu_0$ uprawnia do wyników opisanych w tym planie. Siatki importowane, zamrożone, mieszane, piramidy, więzy i periodyczność mają osobne przypadki dopuszczenia. Do ich kwalifikacji jawne żądanie poza obsługiwanym zakresem zwraca przyczynę i zachowuje intencję użytkownika w raporcie.

**Pierwsza wersja dostępna dla użytkownika.** Etapy 1–2 ustalają kontrakt. Etapy 3–6 i minimalna ścieżka Prepare z etapu 8 mają dostarczyć powtarzalny skrypt dwóch warstw z automatycznym pudełkiem i siatką powietrza. Następnie etap 7 i scenariusze wnęk oraz krzywizn rozszerzają tę samą ścieżkę o siatkę materiału. Pełny odbiór obejmuje oba urządzenia i obserwable z etapu 9. Domyślne progi, liczba sond i koszt preobliczeń pozostają wynikami tej kwalifikacji.

**Przypadki obowiązkowe dla bramki naukowej.** Dla każdej geometrii porównać fizycznie te same sondy na kolejnych siatkach. W raporcie wpisać największe odchylenie i jego położenie, mediany i percentyle, liczbę komórek/DOF, obie energie, jeśli aktywne, oraz koszt. Próby referencyjne z rozdziału 5 służą do wykrywania błędów już podczas implementacji.

| Scena | Co niezależnie zmieniamy | Pomiar decydujący |
|---|---|---|
| Dwie płaskie warstwy | Szerokość szczeliny, zgodne i przeciwne $\mathbf M$, marginesy, BC, rząd potencjału | Pole w każdej warstwie, w środku i przy obu końcach szczeliny, energia demag, stała siatka magnesów w teście rozmiaru pudełka. |
| Dwie oddzielne nieregularne warstwy | Krzywizna obu powierzchni, zmienna grubość, orientacja pola i obrót całej sceny | Rozdzielczość normalna obu materiałów i szczeliny, odchyłka od CAD, wektor pola w odsuniętych sondach. |
| Wnęka jednego ferromagnetyka | Rowek U z łukiem, szerokość malejąca ku końcowi, trzecia bryła zasłaniająca część szczeliny, osobno kontakt | Tylko fizycznie otwarte pary otrzymują wymaganie prześwitu. Wszystkie wymagane przekroje muszą spełniać liczbę komórek i maksymalną długość odcinka. Brak lub nadmiar materiału po fragmentacji jest błędem geometrii. |
| Ściana domenowa i stan jednorodny | Tekstura, $A_\mathrm{ex}$, $K$, $M_s$ i położenie przewężenia | Maks. błąd kierunku, składowe energii oddzielnie, liczba DOF względem siatki jednorodnej przy tych samych progach. |
| Zamrożony interfejs, budżet niewystarczający, brak kompatybilnego BC | Ta sama scena ze sprzecznymi ograniczeniami | Diagnostyka wskazuje miejsce, warunek oraz osiągalną wartość. Weryfikacja zgodności źródeł i wcześniejszej siatki po anulowaniu. |

W etapie 9 wykorzystać istniejące `just verify-fem-demag-poisson-contract-focused`, `just verify-fem-demag-analytic-qualification` i `just verify-fem-relaxation-runtime` w ich właściwych profilach kwalifikacyjnych, z przypiętym snapshotem. Dotychczasowy `just verify-fem-demag-mesh-airbox-convergence` dopuszcza 15% dla dwóch metryk zadania relaksacji. Zostawić go jako test trendu i dołożyć osobną kwalifikację tej funkcji z wymienionymi ROI, geometriami i progami. Build DEV funkcji podlega grupie Compose właściwego worktree. [Recepty projektu](../../../justfile) · [Walidator trendu](../../../scripts/validate_fem_demag_mesh_airbox_convergence.py) · [Zestaw kwalifikacji analitycznej](../../../examples/assets/fem_demag_analytic_qualification_suite_v1.json)

## 7. Jak odtworzyć próby

Uruchomić z katalogu głównego repozytorium. Skrypty drukują wartości i sprawdzają własne kontrole liczbowe. Jednostki wejść i wyjść podano w każdym skrypcie. Użyte środowisko obejmowało Python 3.10.13, NumPy 2.2.6, SciPy 1.15.3 i Gmsh 4.15.2. SciPy jest potrzebne do poprawki Robina, a Gmsh do prób rzeczywistej siatki.

```sh
probe_dir=docs/superpowers/plans/2026-12-09-fem-airbox-auto
export OPENBLAS_NUM_THREADS=1
python3 -B "$probe_dir/two_layers.py"
python3 -B "$probe_dir/robin_box.py"
python3 -B "$probe_dir/curved_gap.py"
for profile in step ramp4 ramp8 uniform; do
  python3 -B "$probe_dir/curved_mesh.py" --profile "$profile"
done
PYTHONPATH=packages/fullmag-py/src python3 -B "$probe_dir/irregular_mesh.py"
python3 -B "$probe_dir/magnetic_wall.py"
```

Aby odtworzyć ilustrację, uruchomić `python3 -B "$probe_dir/curved_mesh.py" --profile ramp8 --plot "$probe_dir/curved_mesh.png"` w środowisku z Matplotlib. Zwykła próba wypisuje liczby bez zapisu siatki na dysk.

Istniejące testy Fullmaga uruchomiono z aktywnym Gmsh. Przeszły **23 testy i 2 podtesty**. Obejmują m.in. przeniesienie dotychczasowych nastaw, rzeczywiste siatkowanie dwóch kul, jednostki objętości i zgodność geometrii CSG. Polecenie poniżej wykorzystuje odrębny katalog tymczasowy dla powtórzenia. [Test cech airboxa](../../../packages/fullmag-py/tests/test_airbox_feature_refinement.py) · [Test generacji Gmsh](../../../packages/fullmag-py/tests/test_gmsh_generation_smoke.py) · [Jednostki jakości](../../../packages/fullmag-py/tests/test_gmsh_quality_units.py) · [Testy operacji CSG](../../../packages/fullmag-py/tests/test_geometry_csg_etap_b.py)

```sh
probe_tmp=$(mktemp -d)
PYTHONPATH=packages/fullmag-py/src PYTHONDONTWRITEBYTECODE=1 \
  FULLMAG_RUN_GMSH_TESTS=1 FULLMAG_FEM_MESH_CACHE_DIR="$probe_tmp/mesh-cache" \
  python3 -B -m pytest -p no:cacheprovider --basetemp="$probe_tmp/tests" -q \
  packages/fullmag-py/tests/test_airbox_feature_refinement.py \
  packages/fullmag-py/tests/test_gmsh_generation_smoke.py \
  packages/fullmag-py/tests/test_gmsh_quality_units.py \
  packages/fullmag-py/tests/test_geometry_csg_etap_b.py::test_occ_compatibility_and_analytical_volumes
```
