# FullMagValid (dawniej TestLab)

Samodzielna, centralna platforma walidacji zespołu Fullmag do zarządzania testami solverów bez UI (`solver_headless`) oraz testami UI / UI z solverem (`ui`), z logowaniem GitHub OAuth, odwoływalnymi tokenami stacji roboczych (`fmv_...`), międzyzespołową deduplikacją commitów oraz automatycznym zgłaszaniem regresji do GitHub Issues.
[Zlecanie prób solvera w MicroLabie na PCSS](deploy/remote-runner/microlab.md)


Każda wersja badania ma własny limit `timeout_s` od 1 do 259 200 sekund (72 godziny)
na uruchomienie pojedynczego wariantu. Dla testu trwającego do 12 godzin
ustaw `timeout_s: 43200` w manifeście albo wpisz 43 200 w polu „Limit czasu (s)”
w formularzu szkicu. Hub i provisioner przekazują ten sam limit do wykonania
skryptu w backendzie (w tym zestawów `repo_suite`) oraz barier obliczeniowych
Playwrighta (`mesh_build_completed`, `simulation_run_completed`). MuMax3 korzysta
z czasu swojej próby od jej rozpoczęcia, również gdy kampania wskazuje konkretny
commit Fullmaga. Przypisanie commita do kampanii nie dodaje MuMax3 czasu na
przygotowanie backendu. Ciepłe sloty provisionera (`valid-slot-*`) pozostają
aktywne domyślnie przez 8 godzin bezczynności (konfigurowalne przez
`FULLMAG_PROVISIONER_SLOT_IDLE_TTL_S`), a zimna kompilacja frontendu UI ma
wydzielony budżet do 15 minut przed startem właściwego `timeout_s`.

Przed zajęciem nowego slotu, wymuszeniem przebudowy i uruchomieniem
frontendu na gotowym backendzie provisioner pyta launcher o pojemność.
W rootless Podmanie uwzględnia równocześnie miejsce na checkout oraz na
systemie plików `graphRoot`. Pokazuje mniejszą z wartości wolnych bajtów
i większy procent niedostępnego miejsca. Przy mniej niż 32 GiB lub 256
wolnych inode w magazynie Podmana albo braku zgodnego odczytu wstrzymuje
przygotowanie. Sprawny backend można nadal wykorzystać bez zmian.
Dla Docker Desktop sprawdzenie wnętrza VM należy do launchera.
Kontrola wstępna nie rezerwuje miejsca na cały czas pracy kilku agentów.

Okresowy spis pakietów stosuje lokalne gniazdo wskazane przez launcher
Fullmaga. Przed wywołaniem polecenia w kontenerze, uruchomieniem albo
usunięciem kontenera pomocniczego i przed wysłaniem spisu porównuje silnik,
magazyn i sesję. Przy zmianie połączenia odrzuca spis oraz pamięć podręczną
poprzedniego magazynu. Pomocnik spisu wymaga lokalnego obrazu.

W trybach `solver_headless` oraz `ui` dla konkretnego commita Fullmaga wykonawca czeka
do 8 godzin na podjęcie pierwszego zlecenia przygotowania środowiska przez
provisioner. Po podjęciu zlecenia obowiązuje limit 20 godzin liczony od
złożenia tego samego zlecenia. Obejmuje on czas w kolejce, budowanie
zależności CUDA od zera, synchronizację źródeł, kompilację backendu oraz
uruchomienie frontendu (dla trybu `ui`).
Przy uruchamianiu bez interfejsu na synchronizację źródeł i publikację
backendu przypada łącznie do 8 godzin. Jeżeli kompilacja rozpocznie się
w ciągu pierwszych 4 godzin, może wykorzystać całą pozostałą część tych
8 godzin. Przykładowo po godzinie synchronizacji zostaje do 7 godzin
na kompilację i publikację.
Odczyt postępu i kolejne zlecenia nie odnawiają limitu. Czas wykonania
`timeout_s` zaczyna biec po uzyskaniu gotowego środowiska. Operator może
anulować próbę również podczas przygotowania.

Wykonawcy solvera i UI domyślnie odnawiają dzierżawę próby co 15 sekund,
a provisioner odnawia zlecenie przygotowania lub wykonania co 25 sekund.
Obie dzierżawy trwają 30 minut od ostatniego potwierdzenia przez Hub.
Po awarii wykonawcy uzgodnienie stanu zasobu może więc zacząć się później.
Przy przejściowym błędzie łączności wykonawca ponawia tylko odczyt stanu
istniejącego zadania przygotowania przypiętej wersji lub obliczeń, przez
najwyżej połowę czasu dzierżawy i do 15 minut. Nie zleca drugi raz
obliczeń i nie przedłuża limitu przygotowania ani czasu wykonania.
Odrzucenie dzierżawy kończy ponawianie.

Jeśli Hub zwróci HTTP 503 z kodem `PROVISIONER_OFFLINE` przed utworzeniem
pierwszego zadania przygotowania przypiętego środowiska, wykonawca może
ponowić zgłoszenie co 5 sekund przez maksymalnie minutę, do połowy czasu
dzierżawy. Utrata odpowiedzi lub inny błąd HTTP wyklucza ponowienie.
Ta reguła dotyczy wyłącznie przygotowania środowiska.

Po zakończeniu obliczeń Fullmaga provisioner czeka na potwierdzenie odbioru
przez Hub. Przy przejściowej awarii łączności ponawia przez maksymalnie
30 minut wysyłkę tego samego wyniku dla tego samego zlecenia. Nie uruchamia
ponownie solvera. Odrzucenie dzierżawy zatrzymuje wysyłkę. Jeśli odpowiedź
zaginie po zapisaniu wyniku, provisioner nie zgłasza sprzecznego błędu
wykonania. Do oceny badania służy wynik zapisany przez Hub.

Jeśli przygotowanie zakończy się po anulowaniu lub błędzie etapu budowania,
Hub sprawdzi właściciela środowiska, commit i stan wykonania. Gdy gotowość
(dla UI) oraz wykonanie nie ruszyły i zwolniono rezerwacje, Hub zleci
provisionerowi sprzątanie tej próby. Status i historia próby pozostaną bez zmian.

Przed podłączeniem wykonawcy do środowiska provisioner ponownie potwierdza
dzierżawę w Hubie. Jeżeli Hub odrzuci przekazanie, provisioner zwalnia
zasoby tej próby i zachowuje połączenia pozostałych prób. Gdy odpowiedź
na przekazanie zaginie, pozostawia środowisko do uzgodnienia, ponieważ
wykonawca mógł już zacząć obliczenia. Odczyty Git podczas sprawdzania
środowisk i pobierania listy zmian odbywają się asynchronicznie, aby
provisioner mógł w tym czasie odnawiać dzierżawy.

Po zakończeniu wykonania worker czeka do 20 s na potwierdzenie zwolnienia
zasobów. Ten limit obejmuje złożenie zlecenia oraz odczyty statusu. Jeśli
podczas odłączania sieci zginie odpowiedź, worker ponawia tylko odczyt
statusu tego samego zadania. Pojedynczy odczyt trwa najwyżej 3 s. Brak
potwierdzenia po 20 s pozostawia ostrzeżenie w dzienniku próby.

Pole `solver_duration_ms` dla skryptu uruchomionego w kontenerze pochodzi
z pomiaru procesu na hoście obliczeniowym. Jeśli ten pomiar jest niedostępny,
worker mierzy czas do rozpoczęcia sprzątania. Po zwolnieniu urządzenia
worker nie pobiera już próbek obciążenia GPU dla tej próby. Całkowity czas
próby nadal obejmuje przygotowanie środowiska, sprzątanie i weryfikację.

Hub zapisuje duże listy zmian Git i odpowiedzi `git_diff_files` w SQLite
z kompresją gzip, jeśli skraca to zapis. Dotyczy to nowych i aktualizowanych
wpisów o wielkości od 4 KiB do 4 MiB. Hub nadal odczytuje poprzedni format
i zwraca pełne listy ścieżek przez API. Aktualizacja nie przepisuje historii
ani nie zmniejsza istniejącego pliku bazy. Przy wycofaniu do wersji bez
obsługi kompresji należy przywrócić razem z aplikacją jej kopię bazy
sprzed aktualizacji, tak jak robi to aktualizator Windows.

## Tryby wdrożenia

1. **Centralny Hub natywnie na Windows (zalecane dla zespołu)**:
   - Zobacz [`deploy/windows/README.md`](deploy/windows/README.md) (`install-hub.ps1`, `migrate-from-docker.ps1`, `Caddyfile.template` z Cloudflare DNS-01 TLS 1.3 na porcie `8443`).
2. **Zdalne stacje robocze (tylko runnery w Dockerze)**:
   - Zobacz [`deploy/remote-runner/README.md`](deploy/remote-runner/README.md) (`deploy/remote-runner/compose.yaml`).
3. **Lokalny tryb deweloperski (Docker Compose)**:

Uruchomienie portalu oraz obu wykonawców (`portal`, `runner-solver`, `runner-ui`):

```bash
docker compose -f testlab/deploy/compose.yaml up -d --build
```

Uruchomienie wraz z izolowaną, neutralną aplikacją docelową (`target-app.internal`) do odbioru Etapów 2–3:

```bash
docker compose -f testlab/deploy/compose.yaml --profile demo-target up -d --build
```

Portal dostępny jest pod jednym wewnętrznym adresem:

- `http://127.0.0.1:4180` (port można zmienić zmienną `TESTLAB_PORT`)
- usługi `runner-solver`, `runner-ui` oraz `target-app` nie wystawiają żadnych portów operatorowi
- komunikacja wykonawców (`/api/workers/*`) wymaga oddzielnych tokenów powiązanych po stronie portalu z tożsamością, typem i dozwolonymi środowiskami (`TESTLAB_SOLVER_WORKER_TOKEN`, `TESTLAB_UI_WORKER_TOKEN` lub `TESTLAB_WORKER_CREDENTIALS_JSON`).

## Praca w portalu

- W katalogu wyszukaj badanie lub test. Skrót `Ctrl+K` otwiera wyszukiwarkę poleceń i scenariuszy. Wybierz pozycję strzałkami i zatwierdź klawiszem `Enter`.
- Adres badania wskazuje scenariusz, wersję i widok. Można wrócić do nich przez historię przeglądarki lub po logowaniu. Szkic pozostaje lokalny do zapisu. Przed opuszczeniem edytowanego widoku portal pyta o odrzucenie zmian.
- W Studio sprawdź źródła i kryteria. Przy tworzeniu wersji portal przenosi również pliki towarzyszące z pakietu. Jeśli zawartości poprzedniej wersji nie da się ustalić jednoznacznie, zapis zostaje zablokowany.
- Przed startem wybierz cel rewizji. Lokalne źródła identyfikuje para złożona ze stacji oraz kopii roboczej. W widoku wariantów sprawdź plan i przyczyny zablokowania kombinacji. W macierzy regresji potwierdzenie dotyczy widocznych scenariuszy.
- Kolejka pobiera po 50 podsumowań. Wyszukiwanie obejmuje całą historię. Szczegóły etapów i dowody są pobierane po wybraniu uruchomienia. Szczegóły uruchomienia można otworzyć też z dziennika w dolnym panelu. Inspektor pokazuje przypiętą wersję i rozróżnia rewizję docelową od potwierdzonej. Przed ponowieniem sprawdź parametry osobnej próby w oknie potwierdzenia.

### Statyczne pomiary z pliku MuMax3

1. W Studio otwórz `reference.mx3` i wybierz **Analizuj .mx3**. Analiza zachowuje kod i kryteria szkicu. W teście `demagcube.mx3` dla siatki 2×2×2 trzy ustawienia namagnesowania dają trzy odczyty i dziewięć porównań. Rozwiń **Wyrażenia i tolerancje**, aby sprawdzić linie źródłowe.
2. Jeśli dotychczasowy skrypt wykonywał krótki krok czasowy, wybierz **Przetłumacz .mx3**. Zatwierdź wymianę po przejrzeniu zmian. Nowy skrypt mierzy pole bez kroku integratora. **Zastosuj tylko kryteria** pozostawia skrypt bez zmian i wymaga, aby już zwracał odpowiednie wielkości.
3. Zapisz nową wersję i uruchom wybrane warianty. Licznik „9 z 9” opisuje rozpoznane porównania. Dopiero w wynikach sprawdzisz zmierzone wartości, tolerancje i urządzenie, które wykonało obliczenia.

Automatyczna translacja tego przypadku wymaga jednorodnego materiału w prostopadłościanie bez warunków okresowych, stałej siatki i jawnie ustawianych jednorodnych stanów magnetyzacji. Używaj różnych etykiet `expect` dla składowych `B_demag.Average()[0]`, `[1]` i `[2]`.

Katalog Git ma osobny test relaksacji sześcianu 20³ o krawędzi 30 nm i identyfikatorze `mx3-demagcube-flower-state`. Przy tej krawędzi stan kwiatowy jest jedynym stanem równowagi. Przy dawnych 100 nm wynik zależał od stanu początkowego. Przy pierwszym przejęciu importowanego badania przez katalog Hub sprawdza pakiet i porównuje źródło MuMax3 z ostatnią zapisaną wersją. Przy błędzie `CATALOG_IMPORT_CONFLICT` nadaj innemu badaniu odrębny identyfikator albo wyeksportuj do Git aktualną wersję właściwego badania.

Jeśli wcześniejszy katalog przypisał test 20³ do szkicu `mx3-demagcube` 2³, synchronizacja przywraca szkic po sprawdzeniu obu opublikowanych pakietów, źródła importu i planu siedmiu wariantów testu 20³. Zachowuje wszystkie wersje i zapisuje zdarzenie `scenario.catalog_import_restored` w tej samej transakcji. W razie wcześniejszej decyzji operatora, harmonogramu lub wykonania przypisanej wersji katalogowej Hub pozostawia przypisanie bez zmian. Aby wrócić do własnego skryptu, otwórz wersję sprzed wpisu katalogowego i zapisz jej tłumaczenie jako nową wersję.

## Weryfikacja i testy

```bash
# Pełny powtarzalny build (npm ci), typecheck 10 pakietów i pakiet testów portalu oraz CLI
# Test podpisu korzysta z tego samego skryptu co proces wydania.
docker build --build-context ci-scripts=./scripts/ci --target test --progress=plain -f testlab/deploy/Dockerfile.portal testlab

# Realne testy wykonawcy solvera (Python + telemetry.jsonl multi-GPU + weryfikator portalu)
docker build --target test --progress=plain -f testlab/deploy/Dockerfile.solver testlab
```

Test przesyłania artefaktów w etapie `test` portalu wysyła plik 128 MiB
z dysku przez klienta wykonawcy. Co 8 MiB sprawdza, czy przyrost pamięci
zajętej przez aktywne bufory klienta i API pozostaje poniżej 16 MiB. Skrypt
`test` pakietu `@testlab/api` uruchamia Node z `--expose-gc`, aby przed
pomiarem zwolnić nieużywane bufory. Flaga dotyczy tylko testów.

W GitHub Actions zadanie `TestLab FDM CPU and FEM planning` kompiluje
`fullmag-py-core` z badanej rewizji. [Test wykonawcy](workers/solver/test/verify_studies.py)
generuje skrypty z katalogu, uruchamia obie fazy `anisenergy` dla kroków 40, 20 i 10 fs
oraz pręt przy 8, 16 i 32 komórkach na FDM CPU FP64. Odczytuje wyniki przez
wykonawcę i przekazuje pomiary energii do weryfikatora portalu. Dla FEM sprawdza
siatki zwrócone przez planer Rust. Obliczenia FEM i GPU wymagają osobnej kwalifikacji.

### Test przeglądarkowy portalu

GitHub Actions sprawdza pakiet produkcyjny w etapie `browser-test` z
[`Dockerfile.portal`](deploy/Dockerfile.portal). Lokalnie uruchom tę samą
weryfikację w zarejestrowanym checkoutcie Linux/WSL przez bramkę CI TestLab.
Polecenie wykorzystuje grupę Compose tego checkoutu.

```bash
python3 -B scripts/ci/run_testlab_browser.py --source-root "$PWD" --revision "$(git rev-parse HEAD)" --capture
```

Dla zmian lokalnych podaj `--revision snapshot`. Opcja `--capture` zapisuje
zrzuty w katalogu wyników danego checkoutu. Ostatni wiersz JSON zawiera
identyfikator obrazu, skrót wejść, wynik oraz ścieżkę do zrzutów, jeśli je wykonano.

[Scenariusz Playwright](deploy/verify-portal-browser.mjs) otwiera Chromium na pięciu
szerokościach od 320 do 1440 px w jasnym i ciemnym motywie. Używa lokalnego API,
bazy SQLite w pamięci oraz 751 testowych uruchomień. Obejmuje nawigację klawiaturą,
edycję, zapis po utracie odpowiedzi, otwieranie konkretnej wersji, filtrowanie
kolejki i obsługę błędów. Osobna sesja z rolą `viewer` przechodzi przez Studio,
kolejkę, macierz, zestawy i harmonogramy. Test wykrywa próby zapisu i odmowy
dostępu podczas przeglądania. Po zmianie roli w otwartej karcie sprawdza również
zachowanie szkicu i niedokończonych wartości kryteriów. Skrypty startowe katalogu po gzip
muszą zajmować mniej niż 180 000 bajtów. Symulowane odpowiedzi obejmują logowanie,
administrację, urządzenia oraz wyniki obliczeń. Bramka nie łączy się z działającym
Hubem i nie uruchamia solverów. Kwalifikacja wykonawców i testy aktualizacji
Windows pozostają osobnymi zadaniami.

## µMAG Standard Problem #4, pole 1

W badaniu `mumag-sp4` każdy wariant ma do 24 godzin na wykonanie.
Plik `adapters/fullmag-scenarios/mumag-sp4/reference.mx3` korzysta ze
standardowego warunku końca `Relax()` jak w `external_solvers/3/test/standardproblem4.mx3`.
Dodatni próg maksymalnego momentu może zatrzymać relaksację w pętli,
gdy szum numeryczny FP32 uniemożliwia jego osiągnięcie. Domyślna procedura
MuMax3 ocenia spadek energii i poprawę normy momentu. Szczegóły opisuje
[nota 0980, sekcja 3.3.1](../docs/physics/0980-mumag-standard-problem-4-fem-application-validation.md#331-exact-mumax3-reference-behavior)
oraz funkcja `Relax` w `external_solvers/3/engine/relax.go`.

Fullmag zachowuje własne `add_relax(tolT=1e-6)` i limit 100 000 kroków.
Porównanie obejmuje stan S, przebiegi średnich składowych magnetyzacji
w czasie 1 ns po włączeniu pola oraz pierwsze przejście średniej składowej
x przez zero. Czas przełączenia może różnić się o 1,5 ps na FDM i 2,5 ps na FEM.
Dawna granica 25 ps przyjmowała błąd $\gamma$ o 5%. Wydłużenie
limitu wykonania nie zmienia tych kryteriów ani czasu fizycznego.

## Granice zaliczenia badań fizycznych

Granice, seria zagęszczeń i dopuszczalne różnice między metodami są częścią `scenario.yaml`.

- `discretization_limits` podaje osobne wartości dla `fdm` albo `fem`. Wartości podstawowe są
  najostrzejsze i obowiązują zawsze, gdy metoda nie jest znana. Pole dopuszcza tylko te
  granice, które asercja już ma.
- `default_sweep` określa punkty zagęszczenia od najrzadszego do najgęstszego. Kampania bez
  podanej serii wykonuje te punkty. Seria podana przez operatora ma pierwszeństwo.
  Bramka wydania wymaga zaliczenia najgęstszego zadeklarowanego punktu.
- Katalog musi mieć te same granice co `scenario.yaml`. Rozbieżność zatrzymuje wczytanie katalogu
  z kodem `CATALOG_MANIFEST_ASSERTION_DRIFT`.
- Dla energii w dżulach używaj `norm: linf`. Norma `rel` porównuje błąd z większą z wartości:
  energii odniesienia i skali $\mu_0M_s^2V$. Dla małych energii 2% oznaczało przez to kilkanaście procent.

- Sześcian porównuje tylko stan równowagi. Warianty FEM i FDM CPU minimalizują w nim energię metodą
  `projected_gradient_bb`, a warianty FDM GPU używają tłumionego LLG. Minimalizacja w FP32 zatrzymuje się na zaokrągleniach energii.
- W wariancie FEM z ręcznym airboxem `hmin_nm` ogranicza element w magnesie, a `hmax_nm` w powietrzu.
  Element magnesu powinien być krótszy od długości wymiany. Tryb `auto` nie używa `padding_factor`.
  Automatyczne powietrze było w sześcianie za małe i zaniżało energię rozmagnesowania o 12%.
  Wymiar w osi z to `padding_factor` razy większa z wartości: grubość i mniejszy wymiar boczny.
  W SP4 zbyt niski airbox opóźniał przełączenie o 6,5 ps.

[Testy mutacyjne](../scripts/test_fullmagvalid_mutations.py) rozwiązują każdy przypadek niezależnym
kodem NumPy: raz poprawnie i kilka razy z celowym błędem fizycznym. Granice z katalogu muszą przyjąć
rozwiązanie poprawne i odrzucić każde błędne. Przy zmianie granicy uruchom:

```bash
PYTHONPATH=packages/fullmag-py/src python -B -m unittest discover -s scripts -p test_fullmagvalid_mutations.py -v
```

## Odbiór przypadku anisenergy

Katalog i kreator korzystają z jednego [pakietu](adapters/fullmag-scenarios/anisenergy-parity-convergence/).
Punktem odniesienia jest `external_solvers/3/test/anisenergy.mx3` z podmodułu
`899177ce99b1d2c24e8166f0f5a90bf7ab0f40a6`, od ustawienia siatki po końcowe `expect`.
Obowiązują [energia anizotropii jednoosiowej](../docs/physics/0402-uniaxial-anisotropy.md)
i [równanie LLG](../docs/physics/0200-llg-exchange-reference-engine.md).

W obu etapach `scenario.py` definiuje w `study` ten sam prostopadłościan 32 × 20 × 6 nm.
Siatka FDM ma 32 × 10 × 2 komórki o wymiarach 1 × 2 × 3 nm. FEM dyskretyzuje tę samą
objętość. Pole rozmagnesowania i pole zewnętrzne są wyłączone. Wymiana jest aktywna.
Jednorodny film ma zerowe `Ku2` i `Kc1`–`Kc3` w $\mathrm{J/m^3}$ oraz nie ma
wymuszeń polowych. Węzły FEM muszą obejmować wszystkie trzy wymiary filmu,
a wszystkie elementy muszą należeć do magnesu.

Obie fazy rozwiązują równanie LLG z precesją. Domyślna wartość MuMax3
$\Gamma_\mathrm{LL}=1{,}7595\times10^{11}\,\mathrm{rad/(T\,s)}$ pochodzi
z `external_solvers/3/engine/torque.go`. Zgodnie z [importerem Python](../packages/fullmag-py/src/fullmag/importers/mx3/emitter_observables.py)
skrypt przelicza ją na $\gamma=\mu_0\Gamma_\mathrm{LL}$, gdzie w tej konwencji
$\mu_0=4\pi\times10^{-7}\,\mathrm{T\,m/A}$. W obu etapach wykonawca i Hub
porównują deklarację i plan z tą wartością z tolerancją względną $10^{-14}$
na zapis liczby. Wyłączone są DMI (współczynniki zerowe w $\mathrm{J/m^2}$),
szum termiczny ($0\,\mathrm K$), wymuszenia prądowe i zamrożenie spinów.

Dla izolowanego filmu bez powietrza [generator](portal/orchestration/src/study-codegen.ts)
przyjmuje jako rozmiar docelowy Tet4 medianę trzech wymiarów komórki FDM, tutaj
$2\times10^{-9}\,\mathrm{m}$. Siatka pozostaje stała w całej serii 40, 20 i 10 fs.
Przy jednorodnej magnetyzacji i braku rozmagnesowania badamy błąd całkowania
w czasie. Rzeczywistą najkrótszą krawędź $h_{\min}$ w metrach wykorzystuje
[planer FEM](../crates/fullmag-plan/src/fem.rs) do sprawdzenia warunku
$\Delta t \leq 0{,}1\,\mu_0 M_s h_{\min}^2/(2\gamma A)$ dla jawnego RK4.
Tryb ścisły odrzuca zbyt duży krok. [Test natywny](workers/solver/test/verify_studies.py)
sprawdza dopuszczenie przez planer oraz tożsamość węzłów i komórek obu etapów.
Test `scripts/test_fullmagvalid_anisenergy.py` sprawdza `study.to_ir` dla obu etapów.

| Wejście skalarne lub wektorowe DSL | Wartość w SI | ProblemIR |
|---|---|---|
| film.Ms | $10^6\,\mathrm{A\,m^{-1}}$ | materials[].saturation_magnetisation |
| film.Aex | $10^{-20}\,\mathrm{J\,m^{-1}}$, praktycznie zero | materials[].exchange_stiffness |
| film.Ku1, film.anisU | $10^6\,\mathrm{J\,m^{-3}}$, $(0,0,1)$, jednostka $1$ | materials[].uniaxial_anisotropy, anisotropy_axis |
| film.alpha | kolejno $1$ i $0$, jednostka $1$ | materials[].damping |
| film.m | oba przypisania przez fm.texture.uniform, kierunek $(1,0,0.1)$ normalizowany do długości $1$ przed integracją | magnets[].initial_magnetization |
| study.cell | $(1,2,3)\times10^{-9}\,\mathrm{m}$ | backend_policy.discretization_hints.fdm.cell |
| study.solver(gamma=…) | $221105{,}29095964963\,\mathrm{m/(A\,s)}$ | study.dynamics.gyromagnetic_ratio |
| study.solver, study.save | RK4, domyślnie $2\times10^{-14}\,\mathrm{s}$, energia co $10^{-12}\,\mathrm{s}$ | study.dynamics, study.sampling |
| study.tableautosave | numer kroku, czas w s, składowe magnetyzacji o jednostce $1$ i energie w J co $10^{-12}\,\mathrm{s}$ | study.sampling.table_autosave |

Kryterium `energy_ratio_R` wymaga dwóch odrębnych wykonań po $10^{-9}\,\mathrm{s}$
i jawnego resetu. W każdym etapie porównaj tłumienie z planem natywnym, a stan początkowy
z próbką magnetyzacji w czasie lokalnym zero. Zachowaj osobno koniec pierwszego etapu
i początek drugiego. Cztery wartości `E1_0`, `E1_1`, `E2_0`, `E2_1` to skończone energie
całkowite w $\mathrm{J}$ na początku i końcu kolejnych etapów.
Różnice `dE1` i `dE0` oznaczają energię końcową pomniejszoną o początkową przy danym tłumieniu.

Wszystkie zarejestrowane próbki energii muszą być skończone. W `series.json`
oś czasu w sekundach obejmuje oba etapy, a kanał `e_total` zachowuje ich próbki
w dżulach. Dla $n_1$ i $n_2$ pomiarów oś ma $n_1+n_2-1$ punktów. W chwili
resetu wykres zachowuje koniec etapu pierwszego, a `stage_boundaries` przechowuje
obie strony skoku. Hub sprawdza liczebność, kolejność i wartości brzegowe względem
pomiarów wykonawcy. W etapie tłumionym energia nie może wzrosnąć powyżej
dotychczasowego minimum o więcej niż opisany poniżej margines zaokrągleń.
Skrypt obliczający dodatkowe wielkości nie zastępuje przebiegu użytego do kontroli.

Oba etapy muszą używać tej samej siatki i metody całkowania. Plan FDM i zapis
wyniku mają potwierdzać rozmiar komórek i wszystkie 640 aktywnych komórek.
Dla FEM porównujemy identyfikatory topologii z metadanych siatki i pól.
W serii czasowej wykonawca i Hub porównują krok z planu natywnego z wartością
zadaną w skrypcie i współrzędną serii po przeliczeniu na sekundy.

Gdy lista zaakceptowanych kroków FEM rozpoczyna się po chwili zero, wykonawca
odczytuje pierwszy wiersz tabeli StageAutosave z katalogu wyników danego etapu.
Sprawdza manifesty Zarr, pochodzenie danych, urządzenie i zgodność kolejnych
wierszy z zaakceptowanymi krokami. Brak potwierdzonego pomiaru dla kroku zero
wyklucza próbę. Pole `stage_boundaries[].start_source` wskazuje źródło próbki.

Przed dzieleniem wymagaj spadku energii przy tłumieniu większego od progu zaokrągleń.
Przyjęty margines wynosi 64 odstępy od jedności do następnej liczby w danej precyzji,
pomnożone przez większą z energii bezwzględnych pierwszego etapu i skalę anizotropii
$3.84\times10^{-18}\,\mathrm{J}$ (stała anizotropii razy objętość).
Margines chroni przed dzieleniem przez resztę numeryczną przy niemal stałej energii.
Asercja `abs(dE0/dE1) <= 1e-6` (jednostka $1$) sprawdza samo zachowanie energii. Spełnia ją
także solver ze złym polem anizotropii, złą $\gamma$ albo odwróconą precesją. Dlatego oba etapy
porównujemy dodatkowo z rozwiązaniem ścisłym jednorodnego LLG
([observables.py](adapters/fullmag-scenarios/anisenergy-parity-convergence/observables.py)):
największy błąd składowej magnetyzacji nie może przekroczyć $10^{-3}$, a `dE1` musi równać się
$-K_{u1}V(1-m_{z0}^2)$ z dokładnością $10^{-4}$.
Zbieżność czasowa to odrębny wynik.

Sztywność wymiany jest celowo znikoma. Stan jednorodny nie ma energii wymiany, więc rozwiązanie
ścisłe od niej nie zależy. Przy $10\,\mathrm{pJ/m}$ jednorodna precesja wokół osi łatwej jest
jednak niestabilna dla fal o $Ak^2<K_{u1}$. W filmie o długości 32 nm taka fala się mieści, a szum
zaokrągleń na nieregularnej siatce FEM narastał do pełnej amplitudy w około 200 ps.

Kandydatami są FDM CPU FP64, FDM GPU FP64 i FP32 oraz FEM CPU i GPU FP64.
Każdy wariant wymaga potwierdzenia przez planner i własnego wyniku z urządzeniem,
precyzją i identyfikatorem wykonania. Sam wpis w katalogu nie kwalifikuje żadnej ścieżki.

## Porównania i historia wyników

Wykres historii łączy powtórzenia tej samej wersji badania, wariantu, skryptu,
konfiguracji solvera, wielkości i punktu serii z jednostką. Nie porównuje
wybranych składowych wektora, gdy największy błąd może przypadać na różne indeksy.
Filtrowanie GPU korzysta z danych próby, która wytworzyła pomiar.

Dla zgodnych osi i jednostek różnica to kandydat minus referencja.
Dla przebiegów używamy sumy zbiorów czasów obu pomiarów w części wspólnej,
z interpolacją liniową i bez ekstrapolacji. Normy dyskretne i tolerancje
obejmują wszystkie te punkty przed redukcją do wyświetlenia. Pusta wartość
oznacza brak porównania. Rząd zbieżności wyznaczamy z median błędu
dla różnych rozdzielczości przy jednej rewizji i konfiguracji. Na osi
liczby komórek wzdłuż wymiaru krokiem względnym jest odwrotność tej liczby.
Zmiana parametrów materiału nie wyznacza rzędu zbieżności. Dokładne zera
pozostają w danych i nie są logarytmowane.

## Dowody wykonania i rezerwacje GPU

Hub przelicza `energy_ratio_R` z pomiarów granicznych obu etapów i porównuje
`observables.json` z `series.json` oraz raportem wykonawcy. Potwierdzenie
`portal_energy_ratio_v1` nadaje Hub. Starsze próby Fullmaga bez tego dowodu
pozostają w historii uruchomień, ale nie dostarczają wyników do ponownego użycia.

Dla fizycznego przydziału GPU natywny wykonawca MuMax3 sprawdza widoczność
dokładnie jednego urządzenia przez CUDA Driver API w procesie uruchamiającym
solver. Porównuje jego UUID z rezerwacją i model z komunikatem MuMax3.
W trybie Docker wykonawca wiąże PID z kontenera zadania z kontekstem obliczeniowym
w `nvidia-smi`. Źródło dowodu zapisuje w `oracle_execution.json`. Brak jednoznacznego
potwierdzenia urządzenia wyklucza próbę jako referencję. WSL może ograniczać
[dostępność informacji o procesach GPU](https://docs.nvidia.com/cuda/wsl-user-guide/index.html#features-not-yet-supported).

Po zamknięciu procesu nadrzędnego wykonawca Fullmaga i natywnego MuMax3
sprawdza całą grupę procesów POSIX. Zatrzymuje pozostałych potomków także po
awarii lub anulowaniu próby. W trybie Docker po przerwaniu MuMax3 potwierdza
usunięcie konkretnego kontenera. Brak potwierdzenia pozostawia rezerwację w stanie
`held_reconciling`. Przed zwolnieniem sprawdź stan tego samego zadania według
`target_execution_id` i danych kontenera z raportu próby.

## Struktura katalogów

- `contracts/` — schemat `scenario-v1.schema.json` (`testlab/v1`), walidacja `mode`/`ui_scope`, kanoniczny serializator `scenario.yaml`, typy pakietów, artefaktów, uzgodnień i `result.json`
- `authoring/cli/` — wspólne narzędzie `@testlab/cli` (`testlab validate`, `testlab publish`, `testlab draft`, `testlab session`) współdzielone przez Codex i Gemini
- `authoring/skills/` — instrukcje skilli `codex/SKILL.md` oraz `gemini/SKILL.md`
- `authoring/templates/` — neutralne szablony `ui/` (`scenario.yaml`, `scenario.spec.ts`) i `solver_headless/` (`scenario.yaml`, `scenario.py`)
- `portal/web/` — frontend React + TypeScript oparty na szablonie powłoki Fullmag Control Room (katalog, szkice, diff wersji, kwalifikacja, aktywacja/rollback, kolejka, raporty asercji, telemetria, linki do artefaktów)
- `portal/api/` — serwer HTTP Node.js + TypeScript serwujący API (`/api/*`, wzorce `/api/references`, sesje demonstracji, diff/verify/activate/rollback, uzgodnienia `/api/attempts/:id/reconcile`, poświadczenia workerów) oraz zbudowany frontend
- `portal/orchestration/` — trwała baza SQLite (migracje `001`–`007`, ścisłe ograniczenia `CHECK`, atomowe pakiety, scenariusze, wersje, wzorce, kolejka, rezerwacje, protokół dzierżawy, niezależna weryfikacja `numeric.close`, sesje użytkowników, tokeny API SHA-256, deduplikacja `validation_key` i linki GitHub Issues)
- `portal/verification/` — niezależna ocena `numeric.close` (z kontrolą rangi skalar/wektor), kompletności dowodów oraz profili telemetrii CPU/GPU
- `workers/common/` — `WorkerProtocolClient`, pętla `WorkerRunnerLoop`, kolektor telemetrii `ProcessTelemetryCollector` (`telemetry.jsonl` z obsługą wielu kart GPU)
- `workers/playwright/` — biblioteka `@testlab/playwright` (`test`, `lab.check(...)`, zaufany obserwator i nagłówek sesji `X-TestLab-Session`)
- `workers/solver/` — wykonawca `runner-solver` (`ProcessSolverTargetAdapter`, izolowane `scenario.py`, bez przekazywania poświadczeń)
- `workers/ui/` — wykonawca `runner-ui` (`PlaywrightUiExecutor` + `HttpUiTargetObserverAdapter`, Chromium bez retry, `trace.zip`, wiązanie `target_execution_id`)
- `targets/neutral-app/` — neutralna aplikacja testowa (`target-app.internal`) dla odbioru `interface_only` i `interface_and_solver`
- `deploy/` — `compose.yaml`, `Dockerfile.portal`, `Dockerfile.solver`, `Dockerfile.runner-ui`, `Dockerfile.target-app`, `verify-portal-browser.mjs`
