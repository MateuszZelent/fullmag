# 1083 — Transport tekstur w falowodach krzywoliniowych, rozpraszanie fal spinowych i sprzężenie zwrotne magnon–tekstura

- **Status:** planowany kontrakt fizyczny i analityczny w trakcie wdrożenia (`implemented_partial` dla estymatora kąta Halla GLS `skyrmion_hall_angle.v1` oraz operatora przekrojów `build_p1_x_cross_section_operator`)
- **Data:** 2026-12-25
- **Właściciel kontraktu:** Fullmag core physics / Runner / Analyze Studio
- **Powiązane noty fizyczne:** [0920 — Regionalne wymuszenia czasowe](0920-regional-time-domain-field-drive.md), [0940 — Ładunek topologiczny](0940-topological-charge-observable.md), [0950 — Anteny mikrofalowe i wzbudzenie selektywne w $k$](0950-quasistatic-microwave-antenna-field-basis-and-k-selective-excitation.md), [1060 — Geometrie krzywoliniowe](1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md), [1080 — Spektroskopia wzbudzeń tekstur topologicznych](1080-topological-spin-texture-excitation-spectroscopy.md), [1081 — Detekcja i śledzenie tekstur magnetycznych](1081-magnetic-texture-detection-and-tracking.md), [1082 — Sieci tekstur i dynamika kolektywna](1082-magnetic-texture-lattices.md)
- **Powiązane specyfikacje:** [Plan implementacji Magnetic Textures](../superpowers/plans/2026-12-25-magnetic-textures-plan.md), [35 — Magnetic Textures, API v2 i eksport PPTX](../specs/frontend-v2/35-topological-excitation-analysis-and-pptx-export.md), [capability-matrix-v0.md](../specs/capability-matrix-v0.md)

(problem-statement)=
## 1. Domena fizyczna i cel analizy

W falowodach magnonicznych i torach pamięci wyścigowej (*racetrack memory*) tekstury topologiczne oddziałują z geometrią toru, prądem spinowym oraz propagującymi się falami spinowymi w obu kierunkach przyczynowych:

1. **Kinematyka w torach prostych, zakrzywionych i z przewężeniami:** na zakrzywionym łuku o promieniu krzywizny $1/\kappa_{\mathrm{wg}}$ pochodna współrzędnej łukowej $\dot{s}(t)$ różni się od fizycznej prędkości stycznej $v_\parallel(t)$ dla każdego rdzenia odsuniętego poprzecznie ($u(t) \neq 0$) wskutek efektu Halla skyrmionu. Ponadto ślizganie się tekstury wzdłuż potencjału odpychającego krawędzi nie może być mylone z wewnętrznym kątem Halla $\theta_{\mathrm{SkHE}}$, a powolny dryf nie dowodzi sam w sobie progu odpięcia (*depinning*).
2. **Wpływ tekstury na falę spinową (rozpraszanie wielomodowe):** pojedyncza sonda punktowa nie rozdziela fali padającej od odbitej i nie mierzy mocy kierunkowej. W falowodach o skończonej szerokości tekstura topologiczna wywołuje asymetryczne rozpraszanie Skew-Scattering, przesunięcie fazy Aharonova–Bohma oraz konwersję między poprzecznymi gałęziami falowodowymi $a \to b$ (Schütte–Garst 2014).
3. **Wpływ fali spinowej na teksturę i sprzężenie zwrotne (*magnonic backaction*, protokół `W0`–`W5`):** strumień magnonów przekazuje pęd rdzeniowi, wywołując jego ruch, deformację kształtu i dopplerowskie pasma boczne, przy czym analiza w układzie laboratoryjnym miesza sztywną translację rdzenia ze sztucznym modem oddychającym (*spurious breathing*).

Niniejsza nota definiuje kanoniczny opis współrzędnych krzywoliniowych Freneta $(s, u)$, kwalifikowanego kąta Halla GLS, wielopłaszczyznowego rozkładu kierunkowego fal spinowych opartego na strumieniu energii oraz protokołu kontrolnego `W0`–`W5` w układzie współporuszającym się.

---

(governing-equations)=
## 2. Równania rządzące i definicje obserwabli

### 2.1. Współrzędne krzywoliniowe osi falowodu $(s, u)$, kinematyka na łuku i prześwit brzegowy

Niech gładka oś centralna falowodu $\boldsymbol{\Gamma}_{\mathrm{wg}}(s)$ w płaszczyźnie przekroju będzie sparametryzowana długością łuku $s$ z jednostkowym wektorem stycznym $\hat{\mathbf{t}}_{\mathrm{wg}}(s) = \mathrm{d}\boldsymbol{\Gamma}_{\mathrm{wg}}/\mathrm{d}s$, lewoskrętną w płaszczyźnie (prawoskrętną z $+\hat{\mathbf{z}}$) normalną poprzeczną $\hat{\mathbf{n}}_{\mathrm{wg}}(s) = \hat{\mathbf{z}} \times \hat{\mathbf{t}}_{\mathrm{wg}}(s)$ oraz podpisaną krzywizną $\kappa_{\mathrm{wg}}(s) = \hat{\mathbf{n}}_{\mathrm{wg}}(s)\cdot(\mathrm{d}\hat{\mathbf{t}}_{\mathrm{wg}}/\mathrm{d}s)$. W obszarze jednoznacznego rzutu tubularnego $1 - \kappa_{\mathrm{wg}}(s)\,u > 0$ (poza osobliwościami rozgałęzień oznaczanymi flagą `ambiguous`) położenie rdzenia $\mathbf{R}_c(t)$, jego fizyczne składowe prędkości $(v_\parallel, v_\perp)$ oraz minimalny prześwit konturu do brzegu materiału $\partial\Omega_{\mathrm{wg}}$ wynoszą:

```{math}
:label: eq-1083-curvilinear-frenet-coordinates
\mathbf{R}_c(t) = \boldsymbol{\Gamma}_{\mathrm{wg}}(s(t)) + u(t)\,\hat{\mathbf{n}}_{\mathrm{wg}}(s(t)),
\qquad
v_\parallel(t) = \hat{\mathbf{t}}_{\mathrm{wg}}(s)\cdot\dot{\mathbf{R}}_c(t) = \left(1 - \kappa_{\mathrm{wg}}(s)\,u(t)\right)\dot{s}(t),
\qquad
v_\perp(t) = \hat{\mathbf{n}}_{\mathrm{wg}}(s)\cdot\dot{\mathbf{R}}_c(t) = \dot{u}(t),
\qquad
d_{\mathrm{edge}}(t) = \min_{\mathbf{x}\in\partial\Omega_{\mathrm{wg}}}\left\lVert \mathbf{x} - \mathbf{R}_c(t)\right\rVert - r_{\mathrm{eq}}(t).
```

Na łuku kołowym ($\kappa_{\mathrm{wg}} \neq 0$) rdzeń poruszający się po torze odsuniętym o $u \neq 0$ ma prędkość styczną $v_\parallel = (1 - \kappa_{\mathrm{wg}} u)\dot{s} \neq \dot{s}$; utożsamianie $\dot{s}$ z prędkością liniową wprowadzałoby systematyczny błąd geometryczny rzędu $\lvert\kappa_{\mathrm{wg}} u\rvert$.

### 2.2. Kwalifikowany kąt Halla skyrmionu (GLS `skyrmion_hall_angle.v1`) i przedziałowy próg odpięcia

Surowy kąt kinematyczny $\theta_{\mathrm{kin}}(t) = \operatorname{atan2}(v_\perp(t), v_\parallel(t))$ zależy od oddziaływania odpychającego z krawędzią falowodu. Kwalifikowany wewnętrzny kąt Halla skyrmionu $\theta_{\mathrm{SkHE}}$ wyznaczamy wyłącznie w oknie ruchu ustalonego metodą uogólnionych najmniejszych kwadratów (GLS) z macierzą kowariancji położeń $\boldsymbol{\Sigma}_R$, macierzą modelu liniowego $\mathbf{H}_{\mathrm{lin}}$ i wektorem obserwacji $\mathbf{Y}_R$, egzekwując komplet bramek `skyrmion_hall_angle.v1` ($N_{\mathrm{win}} \ge 21$ próbek, czas trwania $\ge 100\,\mathrm{ps}$, odległość środka od brzegu $\ge 16\,\mathrm{nm}$, przemieszczenie $\ge 4\,\mathrm{nm}$, średnia prędkość $\ge 1\,\mathrm{m\,s^{-1}}$, współczynnik zmienności prędkości $\le 0.10$, $\lvert Q\rvert \ge 0.5$ ze stabilnością względną $\le 0.05$, spójność kierunkowa $\ge 0.95$ oraz zredukowane $\chi^2_\nu \le 4.0$). Próg odpięcia (*depinning*) z serii impulsów wymuszających raportujemy wyłącznie jako jawny przedział $(J_{\mathrm{pin},\max}, J_{\mathrm{move},\min})$ pomiędzy najwyższym napędem zatrzymanym a najniższym napędem wywołującym trwałe przejście przy stałym protokole obserwacji:

```{math}
:label: eq-1083-gls-hall-angle-and-depinning
\hat{\boldsymbol{\beta}}_{\mathrm{GLS}} = \left(\mathbf{H}_{\mathrm{lin}}^{\mathsf{T}}\boldsymbol{\Sigma}_R^{-1}\mathbf{H}_{\mathrm{lin}}\right)^{-1}\mathbf{H}_{\mathrm{lin}}^{\mathsf{T}}\boldsymbol{\Sigma}_R^{-1}\mathbf{Y}_R,
\qquad
\theta_{\mathrm{SkHE}} = \operatorname{atan2}\!\left(v_{\perp,\mathrm{GLS}},\,v_{\parallel,\mathrm{GLS}}\right),
\qquad
\chi^2_\nu = \frac{1}{\nu_{\mathrm{dof}}}\left(\mathbf{Y}_R - \mathbf{H}_{\mathrm{lin}}\hat{\boldsymbol{\beta}}_{\mathrm{GLS}}\right)^{\mathsf{T}}\boldsymbol{\Sigma}_R^{-1}\left(\mathbf{Y}_R - \mathbf{H}_{\mathrm{lin}}\hat{\boldsymbol{\beta}}_{\mathrm{GLS}}\right),
\qquad
J_{\mathrm{depin}} \in \left(J_{\mathrm{pin},\max},\,J_{\mathrm{move},\min}\right).
```

Gdy rdzeń porusza się w strefie odpychania brzegowego ($d_{\mathrm{edge}} + r_{\mathrm{eq}} < 16\,\mathrm{nm}$), interfejs prezentuje odchylenie poprzeczne $u(t)$ i kąt kinematyczny, oznaczając kwalifikowany $\theta_{\mathrm{SkHE}}$ jako `edge_contaminated` (`null`). Odwrotne dopasowanie równania Thielego na torze uwzględnia zależność masy pozornej i fazy od przyjętej definicji środka rdzenia (moment ładunku $Q$ vs środek konturu $m_z = 0$).

### 2.3. Przekroje sondowe i wielopłaszczyznowy rozkład kierunkowy fal spinowych

Po obu stronach obszaru tekstury rozmieszczamy zespoły zorientowanych przekrojów poprzecznych $s = s_p$ ($p = 1, \dots, N_{\mathrm{pr}} \ge 2$ na stronę, z zachowaniem pełnego profilu poprzecznego $(u, z)$ bez przedwczesnego uśredniania przestrzennego przed separacją gałęzi). Po odjęciu zgodnego stanu równowagi $\mathbf{m}_0(\mathbf{r})$ i rzutowaniu pola dynamicznego $\delta\mathbf{m}$ na ortogonalne profile modów prowadzących $a = 1, \dots, N_{\mathrm{br}}$ otrzymujemy w dziedzinie częstotliwości zespolone sygnały $\tilde{y}_a(s_p, \omega)$, które rozkładamy na falę biegnącą w kierunku $+\hat{\mathbf{t}}_{\mathrm{wg}}$ ($a_a^+$) oraz $-\hat{\mathbf{t}}_{\mathrm{wg}}$ ($a_a^-$) względem płaszczyzny odniesienia $s_{\mathrm{ref}}$, wyznaczając kierunkowy strumień mocy fali spinowej $P_{\mathrm{sw},a}^\pm(\omega)$:

```{math}
:label: eq-1083-multiplane-directional-wave-decomposition
\delta\mathbf{m}(\mathbf{r}, t) = \mathbf{m}(\mathbf{r}, t) - \mathbf{m}_0(\mathbf{r}),
\qquad
\tilde{y}_a(s_p, \omega) = a_a^+(\omega)\,\mathrm{e}^{-\mathrm{i} k_a(\omega)(s_p - s_{\mathrm{ref}})} + a_a^-(\omega)\,\mathrm{e}^{+\mathrm{i} k_a(\omega)(s_p - s_{\mathrm{ref}})},
\qquad
P_{\mathrm{sw},a}^\pm(\omega) = \left\lvert v_{g,a}(\omega)\right\rvert \mathcal{Z}_a(\omega)\left\lvert a_a^\pm(\omega)\right\rvert^2.
```

Przypisanie fali „padającej” ($+$) i „odbitej” ($-$) opiera się **zawsze na znaku prędkości grupowej $v_{g,a}(\omega) = \partial\omega/\partial k_a$ (kierunku strumienia energii)**, a nie na samym znaku wektora falowego $k_a$ — co zapobiega zamianie transmisji z odbiciem w reżimie magnetostatycznych fal wstecznych (BVMSW, gdzie $v_{g,a} \cdot k_a < 0$). Częstotliwości, dla których odstęp sond trafia w osobliwość półfalową $\sin(k_a \Delta s_p) \approx 0$ (liczba uwarunkowania macierzy Vandermonde'a powyżej progu $\kappa_{V,\max}$) lub leżące poniżej odcięcia propagacji (mody zanikające), są jawnie maskowane.

#### Pomiar zakresu propagacji w pustym torze

Dla identycznych czasów i przekrojów odejmujemy przebieg bez wymuszenia od
przebiegu z impulsem. W każdym dodatnim prążku dopasowujemy obie składowe
równania kierunkowego, z tłumieniem przestrzennym wzdłuż drogi propagacji.
Wykładniki mają postać $(-\alpha_k-\mathrm{i}k)\Delta s$ i
$(\alpha_k+\mathrm{i}k)\Delta s$, gdzie $\alpha_k$ ma jednostkę m⁻¹.
Kandydat na falę biegnącą musi przekroczyć próg amplitudy i pięciokrotne
tło. W tej próbie względna norma reszty nie może przekraczać 0,25, a stosunek
amplitudy wstecznej do padającej 0,30. Brak monotoniczności na trzech
sąsiednich zaakceptowanych prążkach wyklucza oszacowanie prędkości grupowej.

Dla niezależnego pomiaru harmonicznego dopasowujemy na każdym przekroju
cosinus, sinus i stałą. Przy zespolonym współczynniku $c_p=A_p-\mathrm{i}B_p$
opóźnienie fazy między kolejnymi sondami w zadanym kierunku wynosi
$-\arg(c_{p+1}c_p^*)$. Dzieląc ten kąt przez częstość kołową, uzyskujemy
opóźnienie fazowe w sekundach. Odróżniamy je od opóźnienia grupowego.
Wymagamy czterech okresów, co najmniej pięciu próbek na okres, sygnału
ponad progiem i co najmniej połowy wyjaśnionej wariancji na każdej sondzie.
Weryfikacja obejmuje znak wobec niepewności oszacowanej z reszty i warunek
$|k|_{\max}\Delta s < \pi$. Ograniczenie liczby falowej pochodzi z osobnej
próby. Dla kierunku przeciwnego powtarzamy pomiar z anteną po prawej stronie.
Empiryczny limit liczby falowej dotyczy mierzonego rzutu poprzecznego i pobliskich prążków. Skończone okno, odbicia i inne mody ograniczają jego wiarygodność. Znak fazy nie wyznacza samodzielnie znaku prędkości grupowej ani strumienia energii. Brak zaakceptowanego prążka w którymkolwiek kierunku nie potwierdza limitu. Dopasowanie nie wyznacza normalizacji strumienia ani siły.

W próbach W4 i W5 stosujemy też porównanie harmoniczne w tym samym
przekroju po drugiej stronie tekstury. Położenie portów zamieniamy przy
odwróceniu kierunku. W każdej z dwóch końcowych, rozłącznych części zapisu
o długości jednej czwartej całego szeregu dopasowujemy osobno współczynniki
zespolone dla $m_\mathrm{z\,falą}-m_\mathrm{bez\,fali}$ w układzie z
teksturą i w pustym torze. Iloraz tych współczynników
$G_p=c_p^\mathrm{tekstura}/c_p^\mathrm{pusty}$ jest bezwymiarowy.
Podajemy jego moduł i argument w radianach. Każde okno wymaga co najmniej
czterech okresów, próbkowania co najwyżej co jedną piątą okresu i amplitudy
skutecznej obu harmonicznych powyżej progu. Udział wyjaśnionej wariancji
musi wynosić co najmniej połowę dla obu sygnałów. Przy braku tych warunków
pozostają dostępne amplitudy i reszty dopasowania, bez ilorazu ani fazy.
Zmiana $G_p$ między oknami mierzy zmienność lokalnej odpowiedzi. Porównanie
nie oddziela fal powrotnych, nie określa strumienia energii i nie dowodzi
stanu ustalonego. Zmieniając amplitudę pola w teslach albo częstość w Hz,
wiążemy każdą serię z własną receptą i zachowujemy oddzielne kontrole.

### 2.4. Macierz rozpraszania, opóźnienie grupowe i domknięcie bilansu mocy

Porównując zespolone elementy macierzy rozpraszania $S_{ba}(\omega)$ z biegiem referencyjnym pustego falowodu `W1` o amplitudach $S_{ba}^{(0)}(\omega)$ (kompensującym tłumienie Gilberta na odcinku propagacji między sondami), wyznaczamy wtrącone przesunięcie fazowe $\Delta\phi_{ba}(\omega)$, opóźnienie grupowe $\tau_{g,ba}(\omega)$ w spójnym paśmie fazowym, znormalizowane strumieniem energii współczynniki mocy transmisji $T_{ba}(\omega)$ i odbicia $R_{ba}(\omega)$ (wraz z konwersją międzygałęziową $b \neq a$) oraz resztę bilansu mocy $\mathcal{E}_{\mathrm{bal},a}(\omega)$:

```{math}
:label: eq-1083-scattering-matrix-and-power-balance
\Delta\phi_{ba}(\omega) = \operatorname{Arg}\!\left(\frac{S_{ba}(\omega)}{S_{ba}^{(0)}(\omega)}\right),
\qquad
\tau_{g,ba}(\omega) = -\frac{\mathrm{d}\Delta\phi_{ba}(\omega)}{\mathrm{d}\omega},
\qquad
T_{ba}(\omega) = \frac{P_{\mathrm{out},b}^+(\omega)}{P_{\mathrm{in},a}^+(\omega)},
\qquad
R_{ba}(\omega) = \frac{P_{\mathrm{refl},b}^-(\omega)}{P_{\mathrm{in},a}^+(\omega)},
\qquad
\mathcal{E}_{\mathrm{bal},a}(\omega) = 1 - \sum_{b=1}^{N_{\mathrm{br}}}\left(T_{ba}(\omega) + R_{ba}(\omega)\right).
```

Jeżeli kalibracja impedancji energetycznej $\mathcal{Z}_a(\omega)\lvert v_{g,a}(\omega)\rvert$ jest niedostępna (np. brak dyspersji odniesienia dla konwersji $b \neq a$), moduł blokuje publikację pozornych współczynników mocy $T_{ba}, R_{ba}$ i udostępnia wyłącznie stosunki zespolonych amplitud oraz przesunięcie fazowe $\Delta\phi_{ba}(\omega)$. Wielkość $\mathcal{E}_{\mathrm{bal},a}(\omega)$ może zostać zinterpretowana jako fizyczna absorpcja na teksturze wyłącznie w stanie ustalonym przy potwierdzonym braku ucieczki energii do niezebranych modów wyższych i braku odbić od absorberów końcowych.

#### Warunkowy pomiar amplitud na portach

Skrypt `measure_magnetic_waveguide_ports.py` stosuje rozkład wielopłaszczyznowy
z §2.3 do projekcji jednej gałęzi pola. Fazory pochodzą ze wspólnego
dopasowania sinusoid, cosinusów i stałej w rozłącznych oknach. Znak fazy
odpowiada konwencji `Re[C exp(+iωt)]`. Kierunki wyznaczają znaki oszacowanej
prędkości grupowej z niezależnych pomiarów pustego toru. Liczby falowe
pochodzą z najbliższych zaakceptowanych prążków obu kierunków. Różnica
częstotliwości i rozdzielczość są zapisywane w wyniku. Dopasowanie zakłada
lokalnie jednorodny tor i dwie przeciwbieżne składowe tej samej projekcji.
Wyższe mody i pola zanikające mogą naruszać to założenie.

Co najmniej trzy płaszczyzny pozwalają sprawdzić resztę przestrzenną.
Prześwit od oszacowanego kołowego konturu musi przekraczać promień rdzenia
i osiągać zadany margines. Zapisane pole `H_drive` musi być zerowe na wszystkich
komórkach użytych do interpolacji przekrojów. Brak zapisu pola napędu
uniemożliwia tę kontrolę. Kontrolujemy też resztę czasową, uwarunkowanie, aliasing,
przeciwną składową w pustych kontrolach oraz czułość rozdziału na liczby
falowe z sąsiednich zaakceptowanych prążków. Ta ostatnia miara opisuje
wrażliwość modelu i nie jest niepewnością fizyczną. Progi są kryteriami
diagnostycznymi. Wynik zawiera powody odrzucenia okna i zachowuje pomiary
diagnostyczne. Dodatkowe częstotliwości wymagają niezależnej kalibracji
obu kierunków i rozdzielczości czasowej okna.

Stosunki zespolonych amplitud porównują pola na tej samej płaszczyźnie
z pustą kontrolą. Zestawienie W4 z W3 obejmuje zmianę pułapki, a W5
odwraca stronę wymuszenia. Różnice tych pól nie ustalają samodzielnie
przyczynowości. Bez kalibracji strumienia nie wyznaczamy z nich mocy,
siły ani bilansu energii.

### 2.5. Sprzężenie zwrotne w układzie współporuszającym się (`W0`–`W5`) i pasma boczne

Oś podłużna pozostaje skierowana od lewego końca falowodu do prawego,
również po zmianie położenia anteny. Dla wzbudzenia z lewej strony jako
sygnał wejściowy przyjmujemy przekrój o największej współrzędnej z grupy
lewych sond. Dla W5 z anteną po prawej stronie używamy przekroju o najmniejszej
współrzędnej z grupy prawych sond. Pomiar odniesienia korzysta z tej samej
sondy. Znak różnicy przemieszczeń pozostaje w układzie laboratoryjnym.
Przy braku kalibracji prędkości grupowej czas dotarcia fali pozostaje nieznany.

Protokół przyczynowy zestawia sześć biegów: `W0` (pusty tor bez fali — dryf tła), `W1` (pusty tor z falą — kalibracja propagacji i absorberów), `W2` (tekstura bez fali — dryf własny i relaksacja brzegowa), `W3` (tekstura utrzymywana w miejscu z falą, z powtórzonym `W1` dla tej samej pułapki), `W4` (swobodna tekstura z falą) oraz `W5` (odwrócenie kierunku wymuszenia i skan częstotliwości/amplitudy). Wokół chwilowego położenia rdzenia $\mathbf{R}_c(t)$ przechodzimy do współrzędnych współporuszających się $\boldsymbol{\xi} = \mathbf{r} - \mathbf{R}_c(t)$ i odejmujemy profil sztywno przesuniętej tekstury $\mathbf{m}_{\mathrm{rigid}}(\boldsymbol{\xi})$, oddzielając rzeczywistą deformację wewnętrzną $\delta\mathbf{m}_{\mathrm{def}}(\boldsymbol{\xi}, t)$, przyrost prędkości indukowany falą $\Delta v_\parallel(t)$ oraz nieelastyczne pasma boczne $\omega_{\mathrm{out},l}$ generowane modulacją o częstości własnej tekstury $\Omega_{\mathrm{mod}}$:

```{math}
:label: eq-1083-comoving-backaction-and-sidebands
\boldsymbol{\xi} = \mathbf{r} - \mathbf{R}_c(t),
\qquad
\delta\mathbf{m}_{\mathrm{def}}(\boldsymbol{\xi}, t) = \mathbf{m}\!\left(\mathbf{R}_c(t) + \boldsymbol{\xi},\,t\right) - \mathbf{m}_{\mathrm{rigid}}(\boldsymbol{\xi}),
\qquad
\Delta v_\parallel(t) = v_{\parallel,\mathrm{W4}}(t) - v_{\parallel,\mathrm{W2}}(t),
\qquad
\omega_{\mathrm{out},l} = \omega_{\mathrm{in}} + l\,\Omega_{\mathrm{mod}}.
```

Dla czystej sztywnej translacji $\mathbf{m}(\mathbf{r}, t) = \mathbf{m}_{\mathrm{rigid}}(\mathbf{r} - \mathbf{R}_c(t))$ zachodzi tożsamościowo $\delta\mathbf{m}_{\mathrm{def}}(\boldsymbol{\xi}, t) \equiv \mathbf{0}$, co eliminuje pozorny mod oddychający ($m = 0$) powstający w nieruchomym oknie laboratoryjnym. Okna czasowe, w których kontur tekstury wkracza w strefę przekrojów sondowych ($\lvert s(t) - s_p\rvert \le 2 r_{\mathrm{eq}}(t)$), są automatycznie odrzucane z estymacji stacjonarnego $T_{ba}(\omega), R_{ba}(\omega)$.
Przypisanie siły magnonowej wymaga porównania trajektorii `W4` i `W2`,
kalibracji padającej fali w `W1` z odniesieniem `W0`, kontroli bezpośredniego
pola napędu przy rdzeniu i niezależnej weryfikacji bilansu strumienia pędu.
Bez tych danych różnicę prędkości można raportować jako obserwablę kinematyczną.

Dla W4/W5 można dołączyć W1 i W0 przez `incident_sources` w żądaniu
analizy. API rozwiązuje źródła i przekazuje workerowi ich identyfikatory oraz
odciski zawartości. Oś toru pozostaje skierowana w stronę +s. Dla W5 kontrola W1
musi mieć odwrócone wymuszenie, a `incident_drive_direction` wynosi −1.
Pole `group_velocity_m_s` ma znak kierunku propagacji i wymaga niezależnej
kalibracji. Bez niego czas dotarcia pozostaje nieznany. Wartość przy sondzie
jest różnicą pól W1 i W0 i może zawierać odbicia. Jej maksimum obwiedni daje
jedynie przybliżony czas dotarcia po kalibracji prędkości grupowej.
Okna odrzucone z powodu kolizji z sondą lub niepoprawnego rozdziału kierunków
nie uczestniczą w estymacji mocy pasm bocznych. Gdy nie ma zaakceptowanych
okien, moc i współczynnik pasm bocznych pozostają nieokreślone. Macierz
transferu wymaga jawnego pasma wejściowego i normalizacji względem mocy
padającej.


---


Zapis pola i tor rdzenia mają odrębne kryteria kompletności. Dla każdej
kontroli z teksturą porównujemy czasy wybranego ciągłego segmentu z czasami
zapisanych pól. Jeżeli rdzeń zanika, ginie jego identyfikacja lub wybrany
segment obejmuje tylko część zegara próbek, zachowujemy pomiar w dostępnym
przedziale. Nie przedłużamy toru do końca pomiaru sond. Stacjonarne
rozpraszanie W3 wymaga obecności wybranego rdzenia w całym analizowanym oknie.
Dla W4 i W5 należy sprawdzić również niezależny tor odniesienia W2.
Brak lokalizacji rdzenia w próbce sam w sobie nie rozstrzyga o anihilacji.

### 2.6. Mapa podłużna i lokalne widmo

Mapa laboratoryjna zachowuje oś $s$ także bez wykrytego rdzenia. Dla każdej
pozycji próbkujemy równomiernie przekrój, odejmujemy jawnie wskazaną klatkę
równowagi i uśredniamy wybraną składową. Pełny przekrój musi leżeć na
aktywnym materiale. Brakująca próbka unieważnia odpowiednie okna.

```{math}
:label: eq-1083-waveguide-map-window-power
d_i(s) = \frac{1}{M}\sum_{j=0}^{M-1}
\left[m_c(s,u_j,t_i)-m_c(s,u_j,t_{\mathrm{eq}})\right],\qquad
f_k=\frac{k}{N\Delta t},\qquad
P_k(s)=\frac{g_k\left|\sum_{n=0}^{N-1} w_n d_{i+n}(s)
\exp(-2\pi\mathrm{i}kn/N)\right|^2}{N\sum_{n=0}^{N-1}w_n^2}.
```

Współrzędne $s$ i $u$ opisują oś i kierunek poprzeczny falowodu. Czynnik
$g_k$ wynosi 1 dla składowej stałej i częstotliwości Nyquista przy parzystym
$N$, a 2 dla pozostałych prążków. Symbol $\mathrm{i}$ oznacza jednostkę
urojoną ($1$). Suma mocy po prążkach odpowiada średniemu kwadratowi sygnału
ważonemu kwadratem okna. Wynik ma jednostkę $1$ na prążek i nie jest gęstością
widmową na herc. Średnia poprzeczna może wyzerować mod antysymetryczny.
Mapa nie wyznacza kierunku przepływu energii ani macierzy rozpraszania.

(symbols-and-si-units)=
## 3. Tabela symboli i jednostek SI

| Symbol | Znaczenie | Jednostka SI |
|---|---|---|
| $\mathbf{R}_c$ | Chwilowe położenie środka rdzenia tekstury w płaszczyźnie toru | $\mathrm{m}$ |
| $t$ | Czas fizyczny symulacji | $\mathrm{s}$ |
| $\boldsymbol{\Gamma}_{\mathrm{wg}}$ | Krzywa gładkiej osi centralnej falowodu | $\mathrm{m}$ |
| $s$ | Współrzędna długości łuku wzdłuż osi centralnej falowodu | $\mathrm{m}$ |
| $u$ | Podpisane odchylenie poprzeczne rdzenia od osi centralnej | $\mathrm{m}$ |
| $\hat{\mathbf{n}}_{\mathrm{wg}}$ | Jednostkowy wektor normalny poprzeczny do osi falowodu | $1$ |
| $v_\parallel$ | Fizyczna składowa prędkości rdzenia styczna do osi falowodu | $\mathrm{m\,s^{-1}}$ |
| $\hat{\mathbf{t}}_{\mathrm{wg}}$ | Jednostkowy wektor styczny wyznaczający dodatni zwrot falowodu | $1$ |
| $\kappa_{\mathrm{wg}}$ | Podpisana krzywizna osi centralnej falowodu | $\mathrm{m^{-1}}$ |
| $v_\perp$ | Fizyczna składowa prędkości rdzenia prostopadła do osi falowodu | $\mathrm{m\,s^{-1}}$ |
| $d_{\mathrm{edge}}$ | Prześwit od konturu tekstury do fizycznej krawędzi falowodu | $\mathrm{m}$ |
| $\mathbf{x}$ | Punkt leżący na fizycznym brzegu domeny falowodu | $\mathrm{m}$ |
| $\partial\Omega_{\mathrm{wg}}$ | Fizyczna granica boczna materiału magnetycznego falowodu | $\mathrm{m}$ |
| $r_{\mathrm{eq}}$ | Chwilowy promień równoważny konturu tekstury | $\mathrm{m}$ |
| $\hat{\boldsymbol{\beta}}_{\mathrm{GLS}}$ | Wektor wyestymowanych parametrów ruchu liniowego GLS | $\mathrm{m}$ |
| $\mathbf{H}_{\mathrm{lin}}$ | Macierz projektowa regresji liniowej trajektorii ustalonej | $1$ |
| $\boldsymbol{\Sigma}_R$ | Macierz kowariancji niepewności położeń próbkowanych rdzenia | $\mathrm{m^2}$ |
| $\mathbf{Y}_R$ | Wektor zaobserwowanych współrzędnych środka rdzenia w oknie GLS | $\mathrm{m}$ |
| $\theta_{\mathrm{SkHE}}$ | Kwalifikowany wewnętrzny kąt Halla skyrmionu | $\mathrm{rad}$ |
| $v_{\perp,\mathrm{GLS}}$ | Wyestymowana metodą GLS składowa prędkości poprzeczna do napędu | $\mathrm{m\,s^{-1}}$ |
| $v_{\parallel,\mathrm{GLS}}$ | Wyestymowana metodą GLS składowa prędkości równoległa do napędu | $\mathrm{m\,s^{-1}}$ |
| $\chi^2_\nu$ | Zredukowana statystyka chi-kwadrat dobroci dopasowania GLS | $1$ |
| $\nu_{\mathrm{dof}}$ | Liczba stopni swobody dopasowania liniowego trajektorii | $1$ |
| $J_{\mathrm{depin}}$ | Przedziałowa gęstość prądu progowego odpięcia tekstury | $\mathrm{A\,m^{-2}}$ |
| $J_{\mathrm{pin},\max}$ | Najwyższa przebadana gęstość prądu bez trwałego odpięcia | $\mathrm{A\,m^{-2}}$ |
| $J_{\mathrm{move},\min}$ | Najniższa przebadana gęstość prądu z potwierdzonym ruchem | $\mathrm{A\,m^{-2}}$ |
| $\delta\mathbf{m}$ | Dynamiczne odchylenie pola magnetyzacji od stanu równowagi | $1$ |
| $\mathbf{r}$ | Trójwymiarowy wektor położenia w falowodzie | $\mathrm{m}$ |
| $\mathbf{m}$ | Chwilowy znormalizowany wektor magnetyzacji | $1$ |
| $\mathbf{m}_0$ | Znormalizowany wektor magnetyzacji stanu odniesienia | $1$ |
| $\tilde{y}_a$ | Zespolona amplituda Fouriera $a$-tej gałęzi poprzecznej na sondzie | $1$ |
| $s_p$ | Współrzędna łukowa $p$-tego przekroju pomiarowego sondy | $\mathrm{m}$ |
| $\omega$ | Częstotliwość kątowa badanej fali spinowej | $\mathrm{rad\,s^{-1}}$ |
| $a_a^+$ | Zespolona amplituda fali biegnącej w kierunku dodatniego strumienia energii | $1$ |
| $k_a$ | Liczba falowa $a$-tej prowadzonej gałęzi falowodowej | $\mathrm{rad\,m^{-1}}$ |
| $s_{\mathrm{ref}}$ | Współrzędna łukowa płaszczyzny fazowej odniesienia | $\mathrm{m}$ |
| $a_a^-$ | Zespolona amplituda fali biegnącej w kierunku ujemnego strumienia energii | $1$ |
| $P_{\mathrm{sw},a}^\pm$ | Kierunkowy strumień mocy fali spinowej w gałęzi $a$ | $\mathrm{W}$ |
| $v_{g,a}$ | Prędkość grupowa $a$-tej gałęzi falowodowej | $\mathrm{m\,s^{-1}}$ |
| $\mathcal{Z}_a$ | Współczynnik gęstości energii na jednostkę długości gałęzi $a$ | $\mathrm{J\,m^{-1}}$ |
| $\Delta\phi_{ba}$ | Wtrącone przesunięcie fazowe rozpraszania względem pustego toru `W1` | $\mathrm{rad}$ |
| $S_{ba}$ | Zespolony element macierzy rozpraszania z teksturą w torze | $1$ |
| $S_{ba}^{(0)}$ | Zespolony element transmisji referencyjnej pustego falowodu `W1` | $1$ |
| $\tau_{g,ba}$ | Wtrącone opóźnienie grupowe kanału rozpraszania $a \to b$ | $\mathrm{s}$ |
| $T_{ba}$ | Współczynnik transmisji mocy z gałęzi $a$ do gałęzi $b$ | $1$ |
| $P_{\mathrm{out},b}^+$ | Dodatni transmitowany strumień mocy za teksturą w gałęzi $b$ | $\mathrm{W}$ |
| $P_{\mathrm{in},a}^+$ | Padający strumień mocy przed teksturą w gałęzi $a$ | $\mathrm{W}$ |
| $R_{ba}$ | Współczynnik odbicia mocy z gałęzi $a$ do gałęzi $b$ | $1$ |
| $P_{\mathrm{refl},b}^-$ | Odbity strumień mocy przed teksturą w gałęzi $b$ | $\mathrm{W}$ |
| $\mathcal{E}_{\mathrm{bal},a}$ | Reszta bilansu mocy dla wejściowego kanału falowodowego $a$ | $1$ |
| $b$ | Indeks wyjściowej gałęzi poprzecznej falowodu | $1$ |
| $N_{\mathrm{br}}$ | Liczba uwzględnionych prowadzonych gałęzi poprzecznych | $1$ |
| $\boldsymbol{\xi}$ | Wektor położenia względnego w układzie współporuszającym się z rdzeniem | $\mathrm{m}$ |
| $\delta\mathbf{m}_{\mathrm{def}}$ | Pole wewnętrznej deformacji dynamicznej tekstury po odjęciu translacji | $1$ |
| $\mathbf{m}_{\mathrm{rigid}}$ | Profil tekstury przesuniętej sztywno bez zmiany kształtu | $1$ |
| $\Delta v_\parallel$ | Przyrost prędkości stycznej rdzenia wywołany oddziaływaniem z falą | $\mathrm{m\,s^{-1}}$ |
| $v_{\parallel,\mathrm{W4}}$ | Prędkość styczna swobodnej tekstury z falą spinową w biegu `W4` | $\mathrm{m\,s^{-1}}$ |
| $v_{\parallel,\mathrm{W2}}$ | Prędkość styczna kontrolna tekstury bez fali w biegu `W2` | $\mathrm{m\,s^{-1}}$ |
| $\omega_{\mathrm{out},l}$ | Częstotliwość kątowa $l$-tego nieelastycznego pasma bocznego | $\mathrm{rad\,s^{-1}}$ |
| $\omega_{\mathrm{in}}$ | Częstotliwość kątowa fali padającej na ruchomą teksturę | $\mathrm{rad\,s^{-1}}$ |
| $l$ | Całkowity rząd harmoniczny pasma bocznego modulacji | $1$ |
| $\Omega_{\mathrm{mod}}$ | Częstotliwość kątowa wewnętrznej modulacji lub żyrotropii tekstury | $\mathrm{rad\,s^{-1}}$ |

---

(assumptions-and-validity)=
| $d_i$ | Średnia poprzeczna składowej zaburzenia w próbce czasu | $1$ |
| $m_c$ | Wybrana kartezjańska składowa jednostkowej magnetyzacji | $1$ |
| $M$ | Liczba równomiernych punktów próbkowania przekroju | $1$ |
| $u_j$ | Położenie poprzeczne punktu przekroju o indeksie $j$ | $\mathrm{m}$ |
| $t_i$ | Czas fizyczny próbki o indeksie $i$ | $\mathrm{s}$ |
| $t_{\mathrm{eq}}$ | Czas jawnie wybranego pomiaru równowagi | $\mathrm{s}$ |
| $P_k$ | Jednostronna moc średniokwadratowa w prążku widma | $1$ |
| $N$ | Liczba próbek w oknie czasowym | $1$ |
| $w_n$ | Waga symetrycznego okna Hann dla próbki $n$ | $1$ |
| $g_k$ | Czynnik widma jednostronnego dla prążka $k$ | $1$ |
| $\Delta t$ | Odstęp czasu równomiernie próbkowanego sygnału | $\mathrm{s}$ |
| $f_k$ | Częstotliwość prążka o indeksie $k$ | $\mathrm{Hz}$ |
| $j$ | Indeks punktu przekroju od zera | $1$ |
| $i$ | Indeks początku okna lub próbki czasu | $1$ |
| $n$ | Indeks próbki w oknie od zera | $1$ |
| $k$ | Indeks prążka widma od zera | $1$ |

## 4. Założenia i granice ważności

1. **Jednoznaczność współrzędnych krzywoliniowych $(s, u)$:** rzut ortogonalny na oś $\boldsymbol{\Gamma}_{\mathrm{wg}}(s)$ jest dyfeomorfizmem wyłącznie w otoczeniu tubularnym spełniającym $1 - \kappa_{\mathrm{wg}}(s)u > 0$. W obszarach rozgałęzień typu Y/T lub ostrych załamań rzut zwraca status `ambiguous`, zachowując dokładne współrzędne kartezjańskie $(X_c, Y_c)$.
2. **Wymóg biegu odniesienia `W1` i tłumienia końców:** wiarygodne wyznaczenie $\Delta\phi_{ba}(\omega)$, $T_{ba}(\omega)$ i $R_{ba}(\omega)$ wymaga stopniowanych stref tłumiących ($\alpha(s)$ rosnącego gładko przy końcach falowodu), wspólnego zegara próbkowania `m` oraz `H_drive` z krokiem spełniającym warunek Nyquista (np. $\Delta t_{\mathrm{probe}} \le 10\,\mathrm{ps}$ dla pasma do $25\,\mathrm{GHz}$) oraz zgodnego biegu referencyjnego `W1` bez tekstury.
3. **Warunek dalekiego pola dla sond:** przekroje sondowe $s_p$ muszą leżeć poza zasięgiem statycznego ogona wymiany i demagnetyzacji tekstury oraz poza strefą bezpośredniego pola źródła antenowego `RegionalFieldDrive`, tak aby mody zanikające wygasły przed pierwszą płaszczyzną pomiarową.
4. **Ostrożność przy przypisywaniu siły magnonowej:** różnica prędkości $\Delta v_\parallel(t) = v_{\parallel,\mathrm{W4}} - v_{\parallel,\mathrm{W2}}$ stanowi bezpośrednią obserwablę kinematyczną; przeliczenie jej na bezwzględną siłę transferu pędu magnonowego wymaga potwierdzenia braku bezpośredniego gradientu pola anteny w miejscu rdzenia oraz znajomości parametrów dyssypacji i żyrowektora z równania Thielego (`1080`).

---

(python-api)=
## 5. Publiczne API Python i przykład przepływu `# %%`

Wzbudzenie fali w falowodzie korzysta z `fm.RegionalFieldDrive` i stref tłumiących `add_region`, a analiza transportu, rozpraszania i protokołu `W0`–`W5` jest realizowana w `fullmag.analysis`.

### 5.1. Wykonywalny wzorzec przepływu (`# %%`)

```python
# %% 1. Konfiguracja falowodu ze skyrmionem, lokalnym źródłem fali i absorberami
import fullmag as fm

study = fm.study("waveguide_skyrmion_spin_wave_scattering_w4")
study.engine("fdm")
study.device("auto", precision="double")
study.mode("strict")
study.cell(2.5e-9, 2.5e-9, 2.0e-9)

guide = study.geometry(
    fm.Box(size=(1200e-9, 120e-9, 2e-9), name="waveguide"),
    name="waveguide",
    object_id="waveguide",
)
guide.Ms = 5.8e5
guide.Aex = 1.5e-11
guide.Dind = 3.0e-3
guide.Ku1 = 0.8e6
guide.anisU = (0.0, 0.0, 1.0)
guide.alpha = 0.008
guide.m = fm.texture.neel_skyrmion(
    radius=18e-9,
    wall_width=6e-9,
    chirality=1,
    core_polarity=-1,
).with_mapping(space="world", projection="object_local")

source_strip = guide.add_region(
    "rf_antenna",
    fm.Box(size=(20e-9, 120e-9, 2e-9), name="rf_antenna_box").translate((-350e-9, 0.0, 0.0)),
    priority=10,
)
left_abs = guide.add_region(
    "left_absorber",
    fm.Box(size=(150e-9, 120e-9, 2e-9), name="left_abs_box").translate((-525e-9, 0.0, 0.0)),
    priority=20,
)
left_abs.material.alpha = 0.5
right_abs = guide.add_region(
    "right_absorber",
    fm.Box(size=(150e-9, 120e-9, 2e-9), name="right_abs_box").translate((525e-9, 0.0, 0.0)),
    priority=20,
)
right_abs.material.alpha = 0.5

study.b_ext(0.0, 0.0, 0.05)

# %% 2. Lokalne wymuszenie pakietem sinc oraz etapy relaksacji i propagacji
study.field_drives.add(
    fm.RegionalFieldDrive(
        id="waveguide-sinc-drive",
        name="Localized sinc spin-wave source",
        target=fm.FieldTarget.region(source_strip.owner_object, source_strip.region_id),
        amplitude_B_T=1.0e-3,
        direction=(1.0, 0.0, 0.0),
        spatial_profile=fm.UniformFieldProfile(),
        waveform=fm.SincPulse(cutoff_hz=25.0e9, t0=8.0e-11),
        time_origin="stage_local",
        activation=fm.DriveActivation.stage_ids(["propagate_w4"]),
    )
)

study.stages.add_relax(
    stage_id="relax",
    algorithm="projected_gradient_bb",
    max_steps=30_000,
    tolT=1e-6,
)
study.stages.add_run(
    stage_id="propagate_w4",
    until=2.0e-9,
)

# %% 3. Kontrakt konfiguracji przekrojów sondowych, rozpraszania i protokołu W0-W5
waveguide_analysis_spec = {
    "upstream_probes_s_m": [-220.0e-9, -195.0e-9, -170.0e-9],
    "downstream_probes_s_m": [170.0e-9, 195.0e-9, 220.0e-9],
    "max_vandermonde_cond": 25.0,
    "min_edge_clearance_m": 16.0e-9,
    "comoving_aperture_m": 45.0e-9,
}
```

Mapa i widmo są opcjonalne. Żądanie operacji `waveguide` zawiera obiekt
`parameters.waveguide_map`. Wymaga zakresu osi i indeksu równowagi.
Okna odnoszą się do zwróconej osi czasu. Bloki FMTB przechowują wartości
i osobne maski 0/1. Zapis przekracza budżet po przekroczeniu 8 MiB na blok,
16 MiB łącznie lub 128 okien. Niepróbkowane miejsca pozostają nieważne.
Czas musi być równomierny. Próbki leżą na płaszczyźnie XY. Dla FEM P1
interpolacja korzysta z istniejących trójkątów przekroju i odrzuca
periodyczne lub niekwalifikowane przekroje. Dostępność danych wejściowych
zależy od czytnika źródła.

### 5.2. Wyczerpująca tabela parametrów publicznego API

(contract-1083-curvilinear-waveguide-transport)=
(contract-1083-multiplane-spin-wave-scattering)=
(contract-1083-comoving-backaction-w0-w5)=

| Parametr | Typ | Domyślny | Jednostka SI | Walidacja | Znaczenie | Wsparcie backendów | Destynacja `ProblemIR` |
|---|---|---|---|---|---|---|---|
| `parameters.waveguide_map.s_range_m` | `list[float]` | `required` | $\mathrm{m}$ | Dwie skończone rosnące wartości | Zakres osi falowodu | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.s_range_m` |
| `parameters.waveguide_map.s_samples` | `int` | `128` | $1$ | Liczba całkowita od 2 do 2048 | Liczba pozycji wzdłuż osi | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.s_samples` |
| `parameters.waveguide_map.transverse_samples` | `int` | `16` | $1$ | Liczba całkowita od 2 do 256 | Liczba punktów przekroju | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.transverse_samples` |
| `parameters.waveguide_map.component` | `str` | `z` | $1$ | Jedno z x, y, z | Składowa jednostkowej magnetyzacji | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.component` |
| `parameters.waveguide_map.start_index` | `int` | `0` | $1$ | Nieujemny indeks istniejącej próbki | Początek przedziału źródła | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.start_index` |
| `parameters.waveguide_map.sample_count` | `int` | `min(256, dostępne)` | $1$ | Od 4 do 4096 i w zakresie źródła | Liczba próbek czasu | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.sample_count` |
| `parameters.waveguide_map.equilibrium_frame_index` | `int` | `required` | $1$ | Indeks w wybranym przedziale | Indeks zmierzonej równowagi | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.equilibrium_frame_index` |
| `parameters.waveguide_map.window_samples` | `int` | `min(64, sample_count)` | $1$ | Od 4 do sample_count | Długość okna Hann | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.window_samples` |
| `parameters.waveguide_map.hop_samples` | `int` | `window_samples // 2` | $1$ | Od 1 do window_samples | Krok okna czasowego | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.hop_samples` |
| `parameters.waveguide_map.propagation_direction` | `Optional[int]` | `None` | $1$ | None, -1 lub +1 | Jawna deklaracja kierunku propagacji | FDM/FEM CPU/GPU (postprocess CPU) | `postprocess_only:waveguide_map.propagation_direction` |
| `RegionalFieldDrive.amplitude_B_T` | `float` | `required` | $\mathrm{T}$ | Skończona wartość `amplitude_B_T >= 0.0` | Amplituda indukcji lokalnego wymuszenia fali spinowej | FDM CPU (ref) / planowanie regionalne (`0920`) | `study.field_drives[].amplitude_B_T` |
| `WaveguideTransportConfig.centerline_points_m` | `Sequence[tuple[float, float]]` | `required` | $\mathrm{m}$ | Co najmniej 2 punkty o dodatniej długości łuku i $1 - \kappa_{\mathrm{wg}}u > 0$ | Węzły gładkiej osi centralnej falowodu $\boldsymbol{\Gamma}_{\mathrm{wg}}(s)$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.transport.centerline_points_m` |
| `WaveguideTransportConfig.min_edge_clearance_m` | `float` | `16.0e-9` | $\mathrm{m}$ | `min_edge_clearance_m >= 0.0` | Minimalny dystans od brzegu dla kwalifikacji kąta Halla GLS `skyrmion_hall_angle.v1` | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.transport.min_edge_clearance_m` |
| `WaveguideScatteringConfig.upstream_probes_s_m` | `Sequence[float]` | `required` | $\mathrm{m}$ | Ściśle rosnąca lista co najmniej 2 przekrojów przed teksturą | Położenia łukowe przekrojów sondowych po stronie źródła fali | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.scattering.upstream_probes_s_m` |
| `WaveguideScatteringConfig.downstream_probes_s_m` | `Sequence[float]` | `required` | $\mathrm{m}$ | Ściśle rosnąca lista co najmniej 2 przekrojów za teksturą | Położenia łukowe przekrojów sondowych po stronie transmisji | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.scattering.downstream_probes_s_m` |
| `WaveguideScatteringConfig.max_vandermonde_cond` | `float` | `25.0` | $1$ | `max_vandermonde_cond > 1.0` | Maksymalny dopuszczalny wskaźnik uwarunkowania rozkładu kierunkowego $\pm k_a$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.scattering.max_vandermonde_cond` |
| `WaveguideScatteringConfig.flux_normalized` | `bool` | `True` | $1$ | Wartość logiczna `bool` | Wymóg normalizacji $T_{ba}, R_{ba}$ dodatnim strumieniem mocy $P_{\mathrm{sw},a}$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.scattering.flux_normalized` |
| `BackactionConfig.comoving_aperture_m` | `float` | `45.0e-9` | $\mathrm{m}$ | `comoving_aperture_m > 0.0` | Promień okna układu współporuszającego się wokół $\mathbf{R}_c(t)$ | FDM/FEM CPU/GPU (postprocess) | `postprocess_only:analysis.textures.backaction.comoving_aperture_m` |

---

(problem-ir)=
## 6. Mapowanie do `ProblemIR` i provenance

Wymuszenia falowe (`RegionalFieldDrive` / `MaskFieldDrive`), regiony tłumiące (`object_regions`) oraz monitor `OutputIR::TextureMonitor` należą do istniejących lub opisanych w nocie `1081` struktur `ProblemIR`. Konfiguracja krzywej osi toru $(s, u)$, przekrojów rozpraszania oraz powiązań serii kontrolnej `W0`–`W5` należy do postprocessingu i manifestu `TextureResultV1`.

| Element Python | Destynacja `ProblemIR` / artefaktu | Normalizacja i provenance |
|---|---|---|
| `RegionalFieldDrive.amplitude_B_T` | `study.field_drives[].amplitude_B_T` | Konwersja do pola $\mathbf{H}_{\mathrm{drive}}$ w $\mathrm{A\,m^{-1}}$ z zachowaniem zegara etapu |
| `guide.add_region(..., alpha=...)` | `objects[].regions[].material_overrides.alpha` | Lokalne tłumienie absorberów na końcach falowodu |
| `TextureMonitor(...)` | `study.sampling.outputs[].texture_monitor` | Wspólna oś czasu próbkowania rdzenia z przekrojami falowymi |
| `WaveguideTransportConfig.*`, `WaveguideScatteringConfig.*`, `BackactionConfig.*` | `postprocess_only:analysis.textures.{transport,scattering,backaction}.*` | Zapis skrótów SHA-256 biegu badanego i referencyjnego `W1`/`W2` oraz uwarunkowania rozkładu |

---

(round-trip-and-failure-semantics)=
## 7. Semantyka round-trip, `Requested intent`, `Resolved execution` i błędy

- **Requested intent:** przepis analizy zachowuje zadaną oś falowodu $\boldsymbol{\Gamma}_{\mathrm{wg}}(s)$, położenia przekrojów `upstream_probes_s_m` i `downstream_probes_s_m`, żądanie normalizacji strumieniem energii (`flux_normalized`), odnośniki do biegów kontrolnych `W0`–`W5` oraz wybraną definicję środka rdzenia dla modelu Thielego.
- **Resolved execution:** wynik `WaveguideResult` rejestruje rzeczywiste położenia przekrojów po dyskretyzacji na siatce FDM lub FEM `Tet4` P1, wyznaczony znak prędkości grupowej $v_{g,a}(\omega)$, profil liczby uwarunkowania Vandermonde'a w funkcji częstotliwości, listę okien czasowych zaakceptowanych i odrzuconych z powodu zbliżenia rdzenia do sondy, kwalifikowany status `skyrmion_hall_angle.v1` oraz provenance `requested` vs `resolved` dla solvera i postprocesora CPU.
- **Validation errors:** mniej niż 2 przekroje sondowe na stronę przy żądaniu rozkładu kierunkowego $\pm k_a$, nieuporządkowane lub pokrywające się współrzędne $s_p$, niezgodność siatki lub kroku czasowego między biegiem z teksturą a biegiem odniesienia `W1`, jitter osi czasu $> 10^{-6}\Delta t_s$ lub oś `assumed_1ps` kończą się błędem walidacji `400`/`422`.
- **Unsupported combinations:** żądanie współczynników mocy $T_{ba}(\omega), R_{ba}(\omega)$ bez kalibracji strumienia energii (`flux_normalized=True` przy braku prędkości grupowej/impedancji gałęzi — zwraca bezpieczny tryb amplitudowo-fazowy z powodem `insufficient_reference`), przypisywanie kwalifikowanego $\theta_{\mathrm{SkHE}}$ trajektorii prowadzonej przez brzeg ($d_{\mathrm{edge}} + r_{\mathrm{eq}} < 16\,\mathrm{nm}$), obliczanie stacjonarnego $T_{ba}(\omega)$ podczas przejścia rdzenia przez przekrój sondy oraz wymuszenie `analysis_device="gpu"` zwracają jawny status odmowy.

---

(discrete-realization)=
## 8. Realizacja dyskretna w czterech torach obliczeniowych

| Solver | Urządzenie | Status | Realizacja próbkowania falowodu, przekrojów sondowych i analizy |
|---|---|---|---|
| **FDM** | **CPU** | `implemented_partial` | Zaimplementowana ewolucja FP64 z `RegionalFieldDrive` / `MaskFieldDrive` i lokalnym $\alpha(\mathbf{r})$. Ekstrakcja pełnych przekrojów poprzecznych $(u, z)$ na komórkach `object_id`, rozkład kierunkowy $\pm k_a$, transport $(s, u)$ i układ współporuszający się działają na CPU FP64. |
| **FDM** | **GPU** | `implemented_partial` | Natywna ewolucja CUDA FDM FP64 dla prostych i zakrzywionych falowodów (`T0+` w `1060`, `MaskFieldDrive` w `0922`); zapis przekrojów sondowych i trajektorii rdzenia konsumowany jest przez postprocesor CPU FP64 bez cichego fallbacku solvera. |
| **FEM** | **CPU** | `implemented_partial` | Istnieje dokładny operator przekrojów `build_p1_x_cross_section_operator` dla płaszczyzn $x = \text{const}$ na `Tet4` P1; rozszerzenie do ogólnych zorientowanych przekrojów falowodowych z zachowaniem profili poprzecznych $(u, z)$ i analiza `W0`–`W5` wykonują się na CPU FP64. |
| **FEM** | **GPU** | `implemented_partial` | Natywne przebiegi czasowe CUDA FEM FP64 z regionalnymi maskami tłumienia i wymuszenia dostarczają pola węzłowe; rzutowanie przekrojów P1, rozpraszanie $T_{ba}/R_{ba}$ i dekompozycja współporuszająca wykonują się na CPU FP64 z pełnym provenance GPU. |

---

(implementation-mapping)=
## 9. Mapa implementacji i modułów docelowych

- **Istniejące prymitywy w repozytorium:** `crates/fullmag-api/src/analysis/skyrmion_trajectory.rs` (`analyze_skyrmion_hall_angle_v1` — ważony estymator GLS i wszystkie 10 bramek kwalifikacyjnych), `crates/fullmag-runner/src/spin_wave_sampling.rs` (`build_p1_x_cross_section_operator`), `packages/fullmag-py/src/fullmag/analysis/spatial_fft.py` (`compute_core_local_energy`) oraz `skyrmion.py` (`track_skyrmion`).
Dla `analyze_moving_texture_scattering` brak `wave_separation_valid`
oznacza nieznaną separację. Wszystkie okna są wtedy odrzucone z estymacji
transmisji i pasm bocznych. Jawna maska logiczna pochodzi od wywołującego.
Pole `wave_separation_evidence` oznacza ją jako deklarację operatora.
Samo przekazanie maski nie potwierdza rozdzielenia fal ani pochodzenia sond.
Pozycje, promienie i współrzędne sond muszą być skończone. Ujemny promień
rdzenia jest niedopuszczalny.

- **Moduły Python `fullmag.analysis.textures`:** `transport.py` (rzut krzywoliniowy Freneta $(s, u)$, kinematyka na łuku $(1 - \kappa_{\mathrm{wg}} u)\dot{s}$, prześwit brzegowy, okna impulsu/relaksacji/stanu ustalonego, przedział odpięcia oraz integracja bramek GLS `skyrmion_hall_angle.v1`), `probes.py` i `scattering.py` (odjęcie równowagi, wielopłaszczyznowy rozkład kierunkowy ze znakiem strumienia energii, kontrola uwarunkowania, $T_{ba}, R_{ba}, \Delta\phi_{ba}, \tau_{g,ba}$ i bilans $\mathcal{E}_{\mathrm{bal},a}$) oraz `backaction.py` (wyrównanie czasów dotarcia pakietu, protokół `W0`–`W5`, układ współporuszający się bez sztucznego *breathing*, spektrogramy i macierz konwersji częstotliwości).
- **Przekroje z zapisanych pól:** Operator `waveguide_sources.py` odczytuje fizyczne czasy i jawne położenia komórek z szeregów Zarr. Dla płaszczyzny FDM $xy$ bez odwrócenia normalnej próbuje przekroje proste lub odcinki jawnej polilinii przez interpolację biliniową. Odejmowana jest wskazana klatka równowagi tego samego źródła. Rzut na profil poprzeczny wymaga jawnego wyboru profili lub używa oznaczonej bazy analitycznej. Porównanie `W3/W1` wymaga zgodnych siatek i zegarów oraz zgodnego pułapkowania. Dyspersja prostej nie kwalifikuje rozpraszania w zakrzywionym torze. Dla polilinii potrzebna jest dyspersja wyznaczona dla tej geometrii. Różnica `W4/W2` opisuje ruch względny, a przypisanie siły wymaga niezależnego bilansu strumienia pędu. Pole FEM i ogólne przekroje przestrzenne pozostają poza tym operatorem.

**API v2 i Control Room:** operacja `waveguide` w `POST /v2/analysis/textures/jobs` oraz zakładka **`Waveguide`** w module core `apps/control-room/src/modules/analysis-magnetic-textures/` (`order: 58`), łącząca mapę $x\text{–}t$, wykres $s\text{–}u$, widma sond i podgląd przekroju w `SpatialModeViewerPane` wspólnym kursorem czasu.

---

(validation)=
## 10. Strategia walidacji numerycznej i testów

1. **Kinematyka na łuku kołowym i przewężeniu (Zadanie 13):** analityczna trajektoria po okręgu o promieniu $R_{\mathrm{arc}}$ z odsunięciem poprzecznym $u_0 \neq 0$ musi odtworzyć dokładnie $v_\parallel = (1 - u_0/R_{\mathrm{arc}})\dot{s}$ oraz stały prześwit $d_{\mathrm{edge}}$; trajektoria w strefie brzegowej $< 16\,\mathrm{nm}$ musi zablokować publikację kwalifikowanego $\theta_{\mathrm{SkHE}}$.
2. **Syntetyczny test rozkładu kierunkowego i odbicia o znanej fazie (Zadanie 14):** superpozycja fal biegnących $+k_a$ i $-k_a$ na dwóch gałęziach poprzecznych z zadanym współczynnikiem odbicia $r_0 = \lvert r_0\rvert\mathrm{e}^{\mathrm{i}\phi_0}$ oraz przypadkiem dyspersji wstecznej ($v_{g,a} < 0$ przy $k_a > 0$) musi odzyskać dokładne $R_{aa} = \lvert r_0\rvert^2$, $T_{aa} = 1 - \lvert r_0\rvert^2$ i fazę $\phi_0$, a także zamaskować osobliwość półfalową $\sin(k_a \Delta s_p) = 0$.
3. **Test zerowego pozornego *breathing* w układzie współporuszającym się (Zadanie 15):** sztywno przesuwający się skyrmion $\mathbf{m}(\mathbf{r}, t) = \mathbf{m}_0(\mathbf{r} - \mathbf{v}_0 t)$ bez fali i bez deformacji musi dać $\lVert\delta\mathbf{m}_{\mathrm{def}}\rVert_\infty \to 0$ (w granicach błędu interpolacji siatki) oraz brak fałszywego piku $m = 0$, podczas gdy nieruchome okno laboratoryjne wykazałoby silną modulację pozorną.
4. **Protokół `W0`–`W5` i kolizja z sondą (Zadanie 15):** automatyczne odrzucenie okna czasowego, w którym rdzeń przekracza płaszczyznę sondy $s_p$, oraz odtworzenie pasm bocznych $\omega_{\mathrm{in}} \pm \Omega_{\mathrm{mod}}$ dla oscylującej tekstury.
5. **Niezależna kontrola kierunku w pustym falowodzie:** impuls i bieg bez wymuszenia są powtarzane od prawej strony. Współrzędna laboratoryjna zachowuje znak $k_a$. Dopasowanie w osi skierowanej ku $-x$ jest przeliczane na ujemną liczbę falową w laboratorium. Porównanie sprawdza osobno oba kierunki w pobliżu zadanej częstotliwości i odrzuca zbyt słabe, źle dopasowane lub przekraczające zadany limit prążki. Wynik wiąże skrót recepty ze skrótami obu raportów.
6. **Mapa i widmo:** `test_texture_waveguide_map.py` sprawdza sinusoidę, normalizację, maski, brakujące próbki, interpolację P1 i limity bloków. Test źródłowy nie kwalifikuje solvera GPU.
7. **Status kwalifikacji runtime:** testy kontraktowe i syntetyczne wykonywane są w `test_texture_transport.py`, `test_texture_waveguide.py` i `test_texture_backaction.py`; pełne przebiegi czasowe FDM/FEM GPU serii `W0`–`W5` w Docker DEV pozostają `NOT VERIFIED` (`docs/validation/magnetic-textures/README.md`).

---

(limitations)=
## 11. Ograniczenia

- Istniejący w `crates/fullmag-runner/src/spin_wave_sampling.rs` natywny operator `build_p1_x_cross_section_operator` obsługuje przekroje prostopadłe do osi $x$ na siatkach `Tet4` P1; przekroje ukośne wzdłuż zakrzywionych falowodów FEM są wyznaczane w warstwie postprocessingu CPU z zapisanych pól węzłowych.
- Porównania z literaturą dla hybrydowych układów „nanodysk ze skyrmionem umieszczony nad falowodem” (np. J. Appl. Phys. 2022, `10.1063/5.0100594`) wymagają jawnego rozdzielenia dwóch obiektów (`object_id` falowodu dla sond falowych oraz `object_id` nanodysku dla śledzenia rdzenia), ponieważ tekstura nie przemieszcza się tam wewnątrz samego kanału falowego.

---

(scientific-bibliography)=
## 12. Bibliografia naukowa

1. A. A. Thiele, *Steady-State Motion of Magnetic Domains*, Phys. Rev. Lett. **30**, 230 (1973), https://doi.org/10.1103/PhysRevLett.30.230
2. J. Iwasaki, W. Koshibae, N. Nagaosa, *Colossal Spin Transfer Torque Effect on Skyrmion along the Edge*, Nano Lett. **14**, 4432 (2014), https://doi.org/10.1021/nl501379k
3. C. Schütte, M. Garst, *Magnon-skyrmion scattering in chiral magnets*, Phys. Rev. B **90**, 094423 (2014), https://doi.org/10.1103/PhysRevB.90.094423
4. W. Jiang et al., *Direct observation of the skyrmion Hall effect*, Nature Phys. **13**, 162 (2017), https://doi.org/10.1038/nphys3883
5. K. Litzius et al., *Skyrmion Hall effect and asymmetric skyrmion mobility visualized by time-resolved X-ray microscopy*, Nature Phys. **13**, 170 (2017), https://doi.org/10.1038/nphys4000
6. *Spin-wave scattering and mode conversion in a multimode waveguide coupled to a skyrmion*, J. Appl. Phys. **132**, 043904 (2022), https://doi.org/10.1063/5.0100594
7. *Guiding-center definition dependence in the massive Thiele equation for magnetic skyrmions*, arXiv:2208.01835 (2022), https://arxiv.org/abs/2208.01835
8. *Transient reversal and magnon-driven skyrmion dynamics in magnetic nanotracks*, Phys. Rev. B **107**, 224418 (2023), https://doi.org/10.1103/PhysRevB.107.224418

---

(source-code-index)=
## 13. Indeks kodu źródłowego i kotwic kontraktowych

| Plik | Symbol / Kotwica | Odpowiedzialność | Status |
|---|---|---|---|
| `crates/fullmag-api/src/analysis/skyrmion_trajectory.rs` | `analyze_skyrmion_hall_angle_v1` | Kwalifikowany estymator GLS kąta Halla `skyrmion_hall_angle.v1` z kontrolą krawędzi i kowariancji | Istnieje |
| `crates/fullmag-runner/src/spin_wave_sampling.rs` | `build_p1_x_cross_section_operator` | Dokładny operator całkowania przekrojów poprzecznych $x = \text{const}$ na siatce `Tet4` P1 | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/spatial_fft.py` | `compute_core_local_energy` | Ruchoma apertura lokalnej energii rdzenia $E_{\mathrm{core}}(t)$ | Istnieje |
| `packages/fullmag-py/src/fullmag/analysis/skyrmion.py` | `track_skyrmion` | Referencyjne śledzenie położenia skyrmionu na warstwie FDM | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/transport.py` | `project_trajectory_to_waveguide` | Rzut krzywoliniowy Freneta $(s, u)$, kinematyka łukowa $(1 - \kappa_{\mathrm{wg}} u)\dot{s}$ i prześwit brzegowy | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/scattering.py` | `decompose_directional_waves` | Wielopłaszczyznowy rozkład kierunkowy $\pm k_a$ ze znakiem strumienia energii $v_{g,a}$ i kontrolą uwarunkowania | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/scattering.py` | `analyze_waveguide_scattering` | Macierz rozpraszania $T_{ba}(\omega), R_{ba}(\omega)$, przesunięcie fazy, opóźnienie grupowe i bilans mocy | Zaimplementowane |
| `scripts/analysis/measure_magnetic_waveguide_ports.py` | `analyze` | Warunkowe porównanie amplitud portowych W0–W5 z kontrolą prześwitu i reszt | Testy źródłowe |
| `scripts/test_magnetic_waveguide_ports.py` | `class PortTests` | Regresje rozdziału fal i odrzucania niewiarygodnych okien | Testy źródłowe |
| `scripts/analysis/measure_magnetic_waveguide_dispersion.py` | `fit_dispersion` | Pomiar dyspersji w pustym torze po odjęciu tła | Zaimplementowane |
| `scripts/analysis/prepare_magnetic_waveguide_reverse_dispersion.py` | `render_reverse` | Niezależny model impulsu i tła dla propagacji ku $-x$ | Zaimplementowane |
| `scripts/analysis/measure_magnetic_waveguide_reverse_dispersion.py` | `compare_directional_reports` | Kontrola limitu $\lvert k_a\rvert$ dla obu kierunków w pobliżu zadanej częstotliwości | Zaimplementowane |
| `scripts/analysis/verify_magnetic_waveguide_series.py` | `paired_harmonic_response` | Porównanie odpowiedzi przy jednakowym położeniu sond po obu stronach eksperymentu | Zaimplementowane |
| `scripts/analysis/verify_magnetic_waveguide_series.py` | `texture_track_coverage` | Sprawdzenie obecności rdzenia w całym oknie W2–W5 | Zaimplementowane |
| `scripts/analysis/verify_magnetic_waveguide_modes.py` | `independent_fields` | Niezależny odczyt pola W4 i dopasowanie fazorów metodą QR | Zaimplementowane |
| `scripts/analysis/verify_magnetic_waveguide_series.py` | `phase_direction_measurement` | Pomiar opóźnienia fazowego w paśmie wymuszenia | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/worker.py` | `_protocol_from_sources` | Wybór strony wejściowej i tych samych sond dla pomiaru i kontroli | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/backaction.py` | `align_waveguide_control_protocol` | Wyrównanie przyczynowego protokołu `W0`–`W5` względem czasu dotarcia pakietu fali spinowej | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/backaction.py` | `decompose_comoving_core_field` | Dekompozycja deformacji $\delta\mathbf{m}_{\mathrm{def}}$ w układzie współporuszającym się bez pozornego *breathing* | Zaimplementowane |
| `crates/fullmag-api/src/router_v2/handlers/analysis/magnetic_textures.rs` | `submit_texture_analysis_job` | Endpoint OpenAPI v2 asynchronicznych zadań analizy falowodu i tekstur (`/v2/analysis/textures/jobs`) | Zaimplementowane |
| `packages/fullmag-py/src/fullmag/analysis/textures/waveguide_map.py` | `measure_waveguide_map` | Próbkowanie przekrojów, odejmowanie równowagi i widmo Hann z maską. | Testy źródłowe |
| `packages/fullmag-py/src/fullmag/analysis/textures/waveguide_map.py` | `_fem_geometry` | Interpolacja barycentryczna na istniejącym przekroju P1. | Testy źródłowe |
| `crates/fullmag-api/src/analysis/texture_binary_sidecar.rs` | `take_sidecar_blocks` | Walidacja rozmiaru, sum kontrolnych i kodowanie bloków FMTB. | Testy źródłowe |
| `packages/fullmag-py/tests/test_texture_waveguide_map.py` | `test_measured_delta_and_window_power` | Test amplitudy, osi czasu i normalizacji mocy. | Testy źródłowe |
