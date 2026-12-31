# Mapa FMR w funkcji pola i częstotliwości

## Jak wykonać próbę

[Skrypt FEM P1](../../examples/fem_fmr_field_map.py) definiuje dwie kolejne
wartości $\mu_0 H_x$, 30 i 29 mT, oraz 301 częstotliwości od 1 do 4 GHz
co 10 MHz. Przygotowuje model oczekujący na obliczenia. W Control Room
można też wybrać **Add FMR field sweep** w etapach Study. Zmiana silnika na
FEM P1 i przejście na tryb ścisły z podwójną precyzją wymagają potwierdzenia.

W **Compute Engine → Study Sweep** wybiera się wykonanie lokalne albo PCSS.
Po wyłączeniu MicroLab przycisk **Local sweep** na pasku narzędzi otwiera
panel wykonania lokalnego dla sceny z aktywną pętlą.
Podgląd planu podaje pasma, liczbę zadań i dopuszczoną współbieżność.
Najpierw można policzyć jedno pole w trybie pilotowym. Pełny przebieg ma
następujące zależności.

| Zadanie | Wejście | Przeznaczenie wyniku |
|---|---|---|
| Relax 0 | Magnetyzacja z modelu | Stan początkowy Relax 1 i równowaga obu pasm RF 0 |
| RF 0a, RF 0b | Ta sama równowaga Relax 0 | Pierwszy wiersz widma |
| Relax 1 | Stan końcowy Relax 0, nowe pole | Równowaga obu pasm RF 1 |
| RF 1a, RF 1b | Ta sama równowaga Relax 1 | Drugi wiersz widma |

Na obu polach pierwsze pasmo obejmuje indeksy 0–150, czyli 1,00–2,50 GHz.
Drugie obejmuje 151–300, czyli 2,51–4,00 GHz. Odstęp 10 MHz między 2,50
i 2,51 GHz jest jednym krokiem pierwotnej siatki. Przy pełnym pokryciu
otrzymujemy 602 próbki. Po pierwszej relaksacji oba pasma i następna
relaksacja mogą się wykonywać równolegle. Kolejność zapisu wyników przez
workery nie wyznacza kolejności wierszy.

## Zakres fizyczny i zasoby

- [Warunki równowagi i odpowiedzi wymuszonej](../physics/0700-frequency-domain-linearized-llg.md)
  dotyczą pasywnej magnetycznej odpowiedzi FEM P1, PG-BB, FP64, $k=0$.
  Mapa wymaga jednej osi kartezjańskiej pola, stałej siatki i fizycznej
  gęstości mocy w W/m³. Każda wizyta ma własną relaksację. Nie dopuszcza
  się zamiany siatki ani materiału między etapami.
- [Planista](../../crates/fullmag-plan/src/sweep_invalidation.rs) zachowuje
  kolejność próbek i dzieli listę na możliwie równe części. Limit 252
  wynika z budżetu indeksu 1 MiB przy 16 KiB narzutu i 4 KiB na próbkę.
  Można narzucić mniejszy limit. Dla $N$ węzłów i $F$ częstotliwości
  [preflight](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab/study_dag_orchestrator.rs)
  sprawdza oszacowanie zapisu $2^{20}+8(204N+16384)F$ bajtów względem połowy
  pamięci workera. Bez liczby węzłów dostępny jest tylko limit indeksu.
  Rzeczywista rezerwacja solvera i sprawdzenie nośnika następują oddzielnie.
- Lokalny współbieżny przebieg wymaga odrębnych ofert zasobów. Bez dowodu
  rozłączności używany jest jeden slot. Wybranie GPU zachowuje wymaganie GPU.
  Podział na pasma pozwala utrzymać pamięć roboczą operatora wewnątrz
  pasma. Każdy worker musi nadal przygotować swój operator. Pełne wektory
  odpowiedzi pozostają w wynikach solvera, a do mapy trafiają skalary.
- Lokalny worker pobiera zaakceptowany stan po identyfikatorze i skrócie
  z magazynu CAS. Przy transferze między niezależnymi magazynami potrzebny
  jest wspólny sekret `FULLMAG_FEM_RELAX_HANDOFF_KEY` o długości co najmniej
  32 bajtów w środowisku zaufanych usług. Nie należy go wpisywać do
  skryptu ani żądania. Import sprawdza HMAC i certyfikaty producenta.
  Informacja o gotowości zwracana przez serwer potwierdza tylko obecność
  odpowiednio długiego klucza. Po rotacji trzeba uzgodnić konfigurację
  wszystkich zaufanych usług i ich procesów wykonawczych. Zmiana klucza
  uniemożliwi import wcześniejszych paczek podpisanych starym kluczem.
  Plik wejściowy z opakowaniem JSON i Base64 ma limit 128 MiB.

### Co zmieniło się po analizie raportu Gemini

Sprawdziłem zgłoszenia na kodzie bieżącej gałęzi. Wybór źródła
równowagi w samym opisie `frequency_response` nie zapewnia przekazania
stanu między procesami. Dlatego kod przyjęcia zadania sprawdza jego
producenta i skrót. Planista tnie listę częstotliwości dopiero po ustaleniu
kolejności przejść po polu. Zależności i wznowienia dotyczą identyfikatorów
zadań. Wartość pola może się powtarzać.

Po stronie solvera na CPU i GPU przybliżenie z poprzedniej częstotliwości
jest porównywane z wektorem zerowym. Na GPU usunięto także nadpisanie
bufora w projekcji Floqueta. Mapa opisana w tym dokumencie pozostaje
ograniczona do $k=0$. Statystyka iteracji CPU obejmuje najgorszy punkt.
Zakres prac nie obejmuje nowej metody QR-RB, rozkładu pojedynczej macierzy
przez MPI ani automatycznego wyboru innego modelu fizycznego.

W kliencie `RemoteEngine` skorygowano sprawdzanie lokalnego adresu,
obsługę nagłówków i odpowiedzi JSON oraz odczyt zaakceptowanej polityki
sesji. Dla tworzonych przez ten interfejs rezerwacji PCSS klient sprawdza
zakresy 10–128 CPU i 24–1024 GiB. Komunikację sprawdzono na lokalnym
serwerze HTTP. Mechanizm rezerwacji i opóźnienia rzeczywistej kolejki
Slurm wymagają osobnego pomiaru na PCSS.

### Planowanie po pilotażu

Seria zlecana jako pula PCSS dopuszcza 10–256 CPU oraz 24–2048 GB na
wykonawcę. To odrębne żądanie od rezerwacji pojedynczego `RemoteEngine`.
Przed rezerwacją warto sprawdzić w planie liczbę pasm, węzłów i pamięć
oraz uruchomić pierwsze pole jako pilota. Wykonuje on relaksację i wszystkie
pasma pierwszej wizyty na jednym wykonawcy. Nie daje pomiaru czasu w kolejce.

Dla mapy planista korzysta z osobnych czasów relaksacji i każdego pasma.
Przydziela zadania w kolejności puli do najwcześniej wolnego wykonawcy
z zachowaniem zależności. Nowe pole może rozpocząć relaksację zaraz po
poprzedniej. Liczbę wykonawców ograniczają żądanie, graf i limit puli.
Przy tym samym czasie planista wybiera mniejszą alokację. Lokalny pilot
potwierdza tylko jeden slot. Bieżące możliwości równoległego wykonania
lokalnego sprawdza ponownie pełny podgląd planu.

Dla syntetycznego pilota z relaksacją 2 s i pasmami 10 s i 8 s oczekiwane
czasy dla dwóch pól to 40, 22, 18 i 14 s przy limitach od 1 do 4 wykonawców.
To kontrola algorytmu szacowania. Pomiary na PCSS wymagałyby osobnego
uruchomienia. Oszacowanie zakłada podobny koszt kolejnych pól i pasm.
Brak czasu zadania oraz przekroczenie limitu 1000 zadań w pełnej puli
wykluczają rekomendację.

## Odczyt i wznowienie

Każda próba ma osobny katalog. Odpowiedź API zwraca
`pool.output_directory` i względne `fmr_map_directory`. W generacji Zarr v3
osie `field` i `frequency` są w A/m i Hz. Tablice mocy, zespolonej
podatności, reszty względnej i tolerancji mają układ [wizyta, częstotliwość].
Maska 0 oznacza brak, 1 potwierdzony wynik, 2 brak zbieżności. Fizyczne
zero jest osobną poprawną wartością. Czytnik częściowych wyników powinien
porównać skróty sześciu fragmentów z polem `chunk_sha256` w manifeście
wiersza, który publikowany jest po danych. Przy odtwarzaniu próby API
porównuje też zawartość obu osi i wierszy z zatwierdzonymi pasmami. `provenance` zawiera odpowiedzi
pasm wraz z identyfikatorami wykonań i dowodami pochodzenia.

Control Room pobiera binarną mapę `FMFMR001`. Kliknięcie próbki lub suwaki
wybierają przekroje. Nachylenie pomiędzy kolejnymi wizytami uwzględnia
znak kroku pola i pozostaje niewyznaczone dla luki lub powtórzonego pola.

Zwykłe ponowienie wybiera nieukończone zadania. Ponowne wyznaczenie stanu
Relax unieważnia za to zależną część gałęzi. Dziennik SQLite
`fmr-sweeps-v1.sqlite3` przy bazie workspace wiąże zgłoszenie z właścicielem
i identyfikatorem puli przed startem workerów. Ponowne użycie tego samego
`request_id` wywołuje konflikt z identyfikatorem wcześniejszej puli.
Po restarcie można odtworzyć zamknięte próby, w tym częściowe, z kontrolą
skrótów pasm. Do ponowienia trzeba też zachować źródłowy stan w CAS lub
podpisany plik transportowy. Gdy API przerwano w trakcie pracy i nie ma
zapisu końcowego, wymagane jest uzgodnienie stanu z wykonawcą. Serwis nie
wysyła automatycznie kolejnego zadania do Slurma.

## Weryfikacja

[Szybki model kontrolny](../../examples/validation/fem_fmr_sweep_smoke.py)
zmienia $B_x$ z 50 na 80 mT przy stałym $B_y=10$ mT i wyłączonym
odmagnesowaniu. Dzięki składowej poprzecznej równowagi różnią się kierunkiem.
Ten przypadek pozwala sprawdzić pełny przebieg z poziomu API bez kosztu
obliczania pola odmagnesowującego przy każdej iteracji.

Do niezależnego sprawdzenia takiego wyniku służy
[skrypt porównawczy](../../scripts/analysis/fmr_field_map_check.py).
W środowisku z biblioteką Zarr 3 należy podać katalog mapy z odpowiedzi API.

```bash
python3 scripts/analysis/fmr_field_map_check.py /sciezka/do/fmr-wynik.zarr
```

Skrypt wymaga 602 zbieżnych próbek, zgodnych skrótów danych i powiązań
z obiema relaksacjami. Dla jednorodnej odpowiedzi Gilberta wyznacza
maksima na tej samej siatce oraz szerokość połówkową (FWHM) z interpolacją
liniową między próbkami. Przyjęte przed próbą kryteria dopuszczają odchylenie
położenia maksimum i FWHM do 10 MHz. Największy błąd modułu różnicy
zespolonej podatności oraz największy błąd mocy muszą być mniejsze niż
0,5% odpowiedniego maksimum wartości bezwzględnej wiersza odniesienia.

| $B_x$ | Maksimum odniesienia | Moc w MW/m³ | FWHM w MHz |
|---|---:|---:|---:|
| 50 mT | 1,43 GHz | 2,76324 | 57,846 |
| 80 mT | 2,26 GHz | 2,77118 | 91,095 |

### Kontrola w dziedzinie czasu

W układzie o osi trzeciej wzdłuż pola równowagi składowa pierwsza
odpowiada polaryzacji RF. Dla $w=m_1+i m_2$ po jednostkowym impulsie pola
równanie i warunek początkowy mają postać

$$
\dot{w} = \frac{\gamma_0 H_0(i-\alpha)}{1+\alpha^2} w,\qquad
w(0^+) = \frac{\gamma_0(\alpha-i)}{1+\alpha^2}.
$$

Wartość początkowa jest odpowiedzią na jednostkę całki pola po czasie,
w (A·s/m)⁻¹. Transformatę $M_s\,\mathrm{Re}(w)$ liczymy ze znakiem
ujemnym w wykładniku. Przebieg 100 ns daje co 10 MHz dokładnie próbki
używane w mapie. Wykorzystujemy metodę RK4 i całkowanie trapezami.
Po zmianie kroku z 2 do 1 ps błąd zespolonej podatności względem wzoru
analitycznego powinien zmaleć i osiągnąć mniej niż $5\cdot10^{-6}$
maksimum jej modułu. Dla mapy FEM względem przebiegu czasowego obowiązuje
ten sam próg 0,5% co przy porównaniu ze wzorem. Jest to kontrola modelu
jednorodnego. Nie obejmuje ewolucji czasowej siatki FEM z odmagnesowaniem.

### Odrębne wykonania FEM CPU z polem odmagnesowującym

Dla przykładu z filmem 100 × 100 × 10 nm przygotowałem osobne sesje
relaksacji i pasm. Każda otrzymała jawne pole i właściwy identyfikator
wejściowy. Wyniki porównałem po odczycie plików solvera. Test dotyczy
przekazania wektorów i indeksów częstotliwości na krótkiej siatce
kontrolnej. Nie przeprowadzono badania zbieżności względem siatki.

| $B_x$ | Kroki PG-BB | Końcowy moment w A/m | Próg w A/m |
|---|---:|---:|---:|
| 30 mT | 74 | 6,9292 × 10⁻⁵ | 10⁻⁴ |
| 29 mT | 49 | 9,6586 × 10⁻⁵ | 10⁻⁴ |

Porównanie `solver/m_final.json` pierwszej relaksacji z
`execution_plan.backend_plan.initial_magnetization` drugiej dało
maksymalną różnicę 0 dla wszystkich 121 wektorów. Największa różnica
pomiędzy stanami końcowymi obu pól wyniosła 4,7952 × 10⁻⁴.
Każde z czterech pasm pobrało dokładnie 121 wektorów z odpowiedniej
relaksacji. Źródłowy identyfikator runu i skrót stanu zgadzały się
z certyfikatem. Przy każdym polu obie listy dawały po złączeniu tę samą
uporządkowaną siatkę 301 częstotliwości. Nie było duplikatów ani luk.

| $B_x$ | Pasmo w GHz | Zbieżne punkty | Maks. reszta względna | Czas polecenia w s |
|---|---|---:|---:|---:|
| 30 mT | 1,00–2,50 | 151/151 | 0,000999908 | 515,9 |
| 30 mT | 2,51–4,00 | 150/150 | 0,000999999 | 405,6 |
| 29 mT | 1,00–2,50 | 151/151 | 0,000998397 | 410,8 |
| 29 mT | 2,51–4,00 | 150/150 | 0,000999938 | 378,0 |

Tolerancja względna wynosiła 0,001. Dla wymuszenia 1 A/m w kierunku $y$
maksimum próbek wyniosło 1,595 MW/m³ przy 1,85 GHz dla 30 mT oraz
1,557 MW/m³ przy 1,81 GHz dla 29 mT. Różnica częstotliwości maksimów to
40 MHz. Są to maksima próbek bez interpolacji lub dopasowania linii.
Czasy pochodzą z różnicy znaczników utworzenia i zakończenia polecenia w API.
Uwzględniają przygotowanie i publikację oraz obciążenie równoległą kompilacją.
Pomiary nie wyznaczają przyspieszenia względem pojedynczego pasma.

### Szerokość linii i faza

| Pole w mT | Maksimum w GHz | FWHM w MHz | Moduł podatności w maksimum | Faza podatności w rad |
|---:|---:|---:|---:|---:|
| 30 | 1,85 | 50,67 | 219,30 | −1,479 |
| 29 | 1,81 | 50,93 | 222,02 | −1,378 |

Szerokość wyznaczono między przecięciami połowy mocy maksymalnej z odcinkami
łączącymi sąsiednie próbki. Krok 10 MHz daje około pięciu punktów na szerokość
linii. Różnicy 0,26 MHz nie należy interpretować jako wykazanej zmiany
szerokości bez zagęszczenia siatki częstotliwości.

Faza FMR jest argumentem podatności rzutowanej na wymuszenie.
Pole `response_phase` oznacza fazę lokalnej składowej o największej
amplitudzie. Ta składowa może się zmienić wraz z częstotliwością. Dla
602 próbek odtworzono `response_phase` z wektorów zespolonych oraz
potwierdzono zgodność mocy z częścią urojoną podatności przy polu 1 A/m.

### Koszt czterech pasm na CPU

W kolumnie „Szablon” podano liczbę próbek z ustawioną flagą
`operator_template_reused`, a w kolumnie „Poprzednik” liczbę odwołań
do poprzedniej częstotliwości w `sweep_reuse.warm_start`.
W każdej z 598 referencji częstotliwość kątowa wskazuje poprzednią
próbkę tego samego pasma. Flaga opisuje dostępny wektor początkowy.
Solver może go odrzucić po sprawdzeniu reszty.

| Pole w mT | Pasmo w GHz | Próbki | Iteracje GMRES | Maks. na próbkę | Szablon | Poprzednik | Wynik w bajtach |
|---:|---|---:|---:|---:|---:|---:|---:|
| 30 | 1,00–2,50 | 151 | 10187 | 116 | 151 | 150 | 12532893 |
| 30 | 2,51–4,00 | 150 | 9474 | 117 | 150 | 149 | 12419683 |
| 29 | 1,00–2,50 | 151 | 10312 | 116 | 151 | 150 | 12496127 |
| 29 | 2,51–4,00 | 150 | 9394 | 117 | 150 | 149 | 12403065 |

Łącznie wykonano 39 367 iteracji. Suma długości plików czterech katalogów
wyników RF wynosi 49 851 768 bajtów. Zapisane stany przekazywane w CAS
zajmują odpowiednio 360 367 i 367 216 bajtów. Te liczby nie obejmują
narzutu transportu sieciowego. Dla tej samej liczby próbek binarny
komunikat mapy ma tylko 7858 bajtów. Zawiera nagłówek, osie, moc i maskę.
Pełne wektory magnetyzacji są nadal dostępne w wynikach solvera.

### Integracja sesji i planu

Pierwsze zgłoszenie do lokalnej puli wykryło niezgodność kontraktu.
Serwer umieszcza wybraną realizację w `status.effective_execution`
odpowiedzi utworzenia sesji, a odczyt `/status` dostarcza jej aktualny
zakres. Zewnętrzny czytnik Zarr 3.2.1 odczytał obie osie oraz 602 braki
i 602 wartości NaN po tym błędzie. Próby pojedynczych zadań wykryły
także nadpisanie żądania budowy siatki podczas eksportu sceny oraz różnicę
między bezpośrednim `study_plan.v2` i skompilowanym planem v4. Plan v2
identyfikuje wynik przez `step_id`. W v4 wymagane jest odwzorowanie
identyfikatora wykonania na etap autorski.

W kolejnej próbie worker odrzucił pojedynczy etap oznaczony jako
`study_pipeline.v3`. Format ten opisuje cały graf z pętlą. Po rozwinięciu
planu worker otrzymuje samodzielny etap w formacie `study_pipeline.v1`,
a autorski graf pozostaje w wersji v3. Próba zatrzymała się przed pierwszą
relaksacją i mapa zachowała wszystkie 602 oznaczenia braku wyniku.

### Wykonanie automatyczne i wznowienie z mapy częściowej

W podglądzie działającego API pilot miał 3 zadania, a pełna mapa 6.
Próbne podanie 100 000 węzłów i 8 GiB dało 12 pasm na pole i 26 zadań.
Każdy podział zachował ciągłość wszystkich 301 indeksów. Podany rozmiar
siatki służył do weryfikacji planu, nie był rozmiarem obliczanego modelu.

Przy lokalnym żądaniu dwóch wykonawców budżet grupy pozwolił na jeden
(`local_runtime_shared_cpu_or_budget`). Pula
`6f84c845-b4d3-4869-8400-840a41b328cb` opublikowała kolejno 151 i 301
zbieżnych próbek. Podczas odbioru drugiej relaksacji zapis w magazynie
sesji zablokował natychmiastowy odczyt. W tej generacji pozostało 301
prawidłowych próbek i 301 braków. Każdy brak miał maskę 0 oraz wartość NaN.

Po zwolnieniu wykonawcy wywołano `POST …/runs/{pool_id}/retry` z pustym
obiektem. Nowa pula `dd0711cb-39b5-4fbd-b8e0-309d792a9871` otrzymała
tylko trzy zadania drugiej wizyty. Relaksacja trwała 18,5 s, a jej dwa
pasma 84,4 i 91,5 s. Zakończyły się po jednej próbie. Wiersz pierwszej
wizyty i jego manifest pozostały identyczne. Oryginalna mapa częściowa
nie została nadpisana. Po wznowieniu wszystkie 602 próbki miały maskę 1.
W obu generacjach pierwszego wiersza porównano też skróty danych.
Osie, moce oraz maska z binarnego API odpowiadały dokładnie zapisowi Zarr.

| Pole w mT | Maksimum FEM i wzoru w GHz | Moc FEM w MW/m³ | FWHM FEM w MHz | Faza w rad | Maks. błąd podatności | Maks. błąd mocy |
|---:|---:|---:|---:|---:|---:|---:|
| 50 | 1,43 | 2,76331 | 57,844 | −1,63546 | 0,00792% | 0,00614% |
| 80 | 2,26 | 2,77146 | 91,086 | −1,61281 | 0,01142% | 0,01020% |

Błędy w tabeli odniesiono do maksimum odpowiedniej wielkości we wzorze
jednorodnym. Dla kontroli czasowej względne błędy zespolonej podatności
wyniosły 0,00794% oraz 0,01138%. Oba maksima leżą na przewidzianych
próbkach. Największa różnica szerokości połówkowej wyniosła 0,0094 MHz.

W automatycznym teście porównano pliki sześciu zadań. Wszystkie 342
wektory na wyjściu pierwszej relaksacji zgadzały się dokładnie z wejściem
drugiej. Po zmianie pola stan końcowy uległ zmianie. Każde z czterech
pasm otrzymało 342 wektory swojej równowagi, właściwe pole, skrót
artefaktu i identyfikator producenta. Weryfikacja obejmuje mapę wznowioną
w wersji `07b96fee3f797009e28a4cad2ce6c31acd484545`.

Podczas odczytu zaakceptowanego wyniku serwer czeka teraz do 4 s
na zwolnienie blokady zapisu. Czekanie odbywa się w wątku blokującym.
Nie powoduje ponownego zlecenia obliczeń. Konflikt po upływie limitu
i błąd uszkodzonego deskryptora pozostają widoczne w API.

### Czy wynik zależy od miejsca podziału pasma

Dla pierwszego pola modelu kontrolnego porównano 151 + 150 punktów
z niezależnym pilotem `740545cb-0b50-4aac-a5dc-7af7722a6b5c`
o podziale 76 + 75 + 75 + 75. Wykonano pięć zadań po jednej próbie.
Osie, skrót równowagi i 342 wektory były identyczne. Identyfikatory
wykonań były różne. Wszystkie 301 próbek pilota miały maskę 1.
Odpowiedź binarna API była zgodna z Zarr.

W dodatkowym teście przyjęto próg 0,2% maksimum **każdego pasma**
w podziale 151 + 150. Dla każdej wielkości porównano największy moduł
różnicy z największym modułem tej wielkości w danym zakresie.

| Zakres w GHz | Różnica mocy względem maksimum | Różnica podatności względem maksimum | Największa różnica mocy względem wartości lokalnej |
|---|---:|---:|---:|
| 1,00–2,50 | 0,00287% | 0,00297% | 0,2534% |
| 2,51–4,00 | **0,52922%** | 0,02814% | **0,8335%** |
| 1,00–4,00 | 0,00287% | 0,00297% | 0,8335% |

Przy domyślnym `solver_rtol=1e-3` słabsze pasmo **nie spełniło kryterium
dla mocy**. Przy 3,26 GHz, na początku ostatniej części podziału,
otrzymano 4086,249 i 4052,189 W/m³. Obie reszty względne, 0,000904
oraz 0,000734, mieściły się w tolerancji. Przy 2,50 i 2,51 GHz
różnice mocy względem maksimum całego wiersza wyniosły odpowiednio
0,0000346% i 0%. Reszta układu liniowego nie daje bezpośrednio
oszacowania względnego błędu mocy w słabym ogonie widma.

### Kontrola w przeglądarce

W zarządzanej próbie `43dced8fd94d497fbecd8670b3384f66` otwarto w Control
Room lokalny plan i wznowioną mapę 2 × 301. Zaznaczenie kolejno 2,50
i 2,51 GHz na drugim polu pokazało wartości mocy zgodne z binarnym API
po zaokrągleniu do czterech cyfr znaczących. Przekroje zawierały 301
i 2 punkty. Wszystkie 602 komórki miały status poprawny. Tożsamość
sesji i model pozostały bez zmian. Ten sam widoczny canvas zachował
kontekst WebGL2 i niezerowy bufor rysowania. Test korzystał z bieżącego
frontendu i API z wersji `07b96fee3f797009e28a4cad2ce6c31acd484545`.
Nie wysyłał zadań do obliczeń ani nie logował się do MicroLab.

### Sprawdzenie operatorów CPU i GPU

W zarządzanej próbie `4d4ada39affc48a2be31596998b2c263` przeszły
testy wymuszonej odpowiedzi FEM na CPU i GPU, w tym cuDSS oraz projekcji
Kryłowa w problemie Floqueta na RTX 4080 SUPER (CUDA `89-real`).
Pełne mapy w tym raporcie obliczono na CPU. Testy operatora nie określają
czasu przebiegu całej mapy na GPU ani przyspieszenia na wielu urządzeniach.

### Przypadek natywny i wektor początkowy

W głównym przykładzie z odmagnesowaniem i w szablonie UI przyjęto
te same pola 30 i 29 mT. Oddzielny
test natywny używa pojedynczego tetraedru, pól (50, 0, 0) i (80, 10, 0) mT
i wyłączonego pola odmagnesowującego. Zmiana kierunku ułatwia wykrycie
użycia niewłaściwej równowagi. Wyniki tej próby służą do kontroli przepływu
stanu i obliczeń pasm. Nie wyznaczają widma prostopadłościanu z przykładu.

Odtworzono kontrprzykład z raportu Gemini w układzie liniowym 2×2 przy
$M_s=800\,000$ A/m, $\mu_0H=5$ mT, $\alpha=2\cdot10^{-4}$
i $\gamma_0=2{,}211\cdot10^5$ m/(A·s). Dla 15 częstotliwości z 301
poprzednie rozwiązanie było gorszym przybliżeniem początkowym od zera.
Największa względna reszta wyniosła 24,954 przy 2,00 GHz. Wybór mniejszej
reszty ograniczył ją do 1. Jest to test reguły wyboru wektora startowego.
Nie mierzy przyspieszenia solvera. Wartości czasów QR-RB i prognozy dla
wielu węzłów z raportu nie stanowią pomiarów tego wdrożenia.
