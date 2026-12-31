# Dwa rdzenie w torze o szerokości 80 nm

## Wejście i procedura

[Skrypt](../../../examples/magnetic_textures/two_cores_cpu_live.py) inicjalizuje
dwa rdzenie Néela o ujemnej polaryzacji w obiekcie `nanotrack`. Rozłączne dyski
o promieniu 19 nm są pobudzane przeciwnymi polami 8 mT wzdłuż osi x. Pole
zmienia kształt rdzeni i ich położenie. Różnicy położeń po 320 ps nie należy
interpretować jako ustalonej prędkości transportu.

Oś czasu etapu `drive_opposing` biegnie od 0 do 320 ps, krok RK4 wynosi
0,1 ps. Pole `m` i monitor mają okres 20 ps. Obie analizy wybierają
przekrój xy jedynej warstwy siatki 80 × 40 × 1. Monitor przetwarza dane
na CPU i śledzi do dwóch skyrmionów. Obliczenia prowadzone są w grupie
Docker DEV `fullmag-worktree-magnetic-textures-completion-202-314d7f3176c6e692`.
Grupa wymaga zezwolenia na zapis plików pod `examples` i dedykowanego portu.

1. Załaduj model przez `just docker-dev-script examples/magnetic_textures/two_cores_cpu_live.py "$PWD" "$PORT"`.
   Nie włączaj ręcznie Solve. Pozostaw pierwsze polecenie uruchomione.
2. W drugim terminalu uruchom poniższe polecenie po załadowaniu skryptu.
   `EVIDENCE` wskazuje nowy plik JSON, a `PORT` ten sam port.
3. Porównaj dodatkowo wynik ze skryptu
   [analyze_two_cores.py](../../../examples/magnetic_textures/analyze_two_cores.py)
   uruchomionego na lokalnym magazynie oraz na ZIP z zawartością `main.zarr`.
   Rozróżnij identyfikatory źródeł. Przypisz tory według początkowych położeń
   i zachowaj przypisanie do końca.

```bash
python3 -B scripts/analysis/verify_magnetic_texture_session.py \
  --port "$PORT" --backend fdm --device cpu --frames 17 --timeout 490 \
  --start-held-run examples/magnetic_textures/two_cores_cpu_live.py \
  --monitor two-cores-cpu-live-textures --object-id nanotrack \
  --source /opt/fullmag/script-output/magnetic_textures/two_cores_cpu_live.zarr \
  --evidence "$EVIDENCE" --position-atol-m 2e-15 --charge-atol 1e-10
```

## Wynik po poprawie pierwszej klatki

29 grudnia 2026 wykonano 3200 kroków w trybie FDM CPU, z podwójną precyzją
i polityką `strict`. Monitor został podłączony **przed** Solve. Dla każdej
klatki osobne żądanie pobrało stan solvera. Niezależny obserwator sprawdził
tę samą sekwencję od kroku 0 do 3200 co 200. W obu zapisach solver był
zajęty przy odbiorze wszystkich 17 klatek. W każdej były dwa rdzenie.

Po zakończeniu biegu zadanie API odczytało pole z `drive_opposing-attempt-1/main.zarr`.
Odrębny proces Pythona otworzył przenośne archiwum ZIP tego magazynu.
Przy takim samym wyborze obiektu i przekroju każde źródło dało 34 pomiary.
Tory skojarzono jednorazowo po początkowych położeniach. Wszystkie czasy
były zgodne. Największa różnica położeń wyniosła **0 m**, a największa
różnica ładunku lokalnego **0**. Liczba luk wyniosła zero. Porównanie
sprawdza zgodność obróbki tego samego pola. Dokładność przestrzenną
i czasową solvera trzeba mierzyć oddzielnie.

| Element | Identyfikator lub SHA-256 |
|---|---|
| Commit odniesienia wykonania z lokalnymi zmianami | `39edda7d2e8e5f77b83479e0e081539c9783302c` |
| Stan źródeł backendu | `b40317d87641f84882d4f92f54243bd493a20a5a4ed849f8722e933c672275e3` |
| Uruchomienie DEV | `2d1738282d22429a94d32d9cb44f9290` |
| Skrypt symulacji | `3ae44f79c5e808b55ee887d0a30cb722c14f9dc737c31f1271e3b15c040c73d9` |
| Bieg z monitorem | `run-live-58f8ed4e13fe4d879e7e30b499b38b518ef48b55a7b1bc9a2427f6dc37dc47a0` |
| ZIP z pełnym przebiegiem pola | `aad931e6be38c494484bb7f517a2b7f3ff4c2630aef0045bd0b918ad2a2d0256` |
| Archiwum sesji | `5fbaa3966702ec3006134d5abf55410e6d155d848d43e0ffce141e991f2224d1` |

Wcześniejsza wersja odrzucała klatkę zerową, gdy znacznik podglądu modelu
był jeszcze aktywny lub gdy metadane rzeczywistego silnika pojawiały się
po próbce pola. Teraz monitor czeka na komplet metadanych. Na kopii stanu
sesji zastępuje podgląd sprawdzonym polem i przesuwa indeks po publikacji.
Odmowa ustalenia silnika przy przekroczeniu czasu oczekiwania pozostaje jawna.

## Ponowne obliczenie po otwarciu projektu

W nowej sesji otwarto [projekt bez wyników](../../../public_docs/site/_static/tutorials/magnetic-textures/two_cores_live.fms)
o SHA-256 `829ba57f41fde09f247e66eed2c82af257b745403478cb29b90199b89020ad5f`.
Narzędzie [verify_magnetic_texture_project.py](../../../scripts/analysis/verify_magnetic_texture_project.py)
ustawiło osobną ścieżkę wyjściową, podłączyło monitor i wywołało Compute.
W biegu `run-live-f2f755d76c5e2188a600356adbb0725b02000ce025aa56f03fa9ba009f2d3382`
otrzymano 17 klatek i 34 pomiary. Porównanie z jego własnym plikiem dało
maksymalne różnice 0 m oraz 0 dla Q. Wykonanie zaobserwowano podczas Solve.
Pierwotna sesja zachowała tożsamość.

Porównanie obu Zarr przez `open_texture_source` objęło 17 czasów oraz
17 × 40 × 80 × 3 = 163 200 wartości magnetyzacji. Wszystkie były identyczne.
Skrót osobnego archiwum sesji po przeliczeniu wynosi
`aed71dff362828cac71996b65da6a0fa0a41690e59bd34c65e7afe340cfb73b7`.
Zapis sesji zachowuje zarejestrowane wielkości i ostatnie pola. Do odtworzenia
całej dynamiki potrzebny jest również magazyn pól.

## Wcześniejsza próba diagnostyczna z niepełnym strumieniem

Wykonano dwa niezależne obliczenia FDM CPU o podwójnej precyzji.
Pierwsze rozpoczęto przez Solve modelu ze skryptu. Drugie po ponownym otwarciu
[projektu bez wyników](../../../public_docs/site/_static/tutorials/magnetic-textures/two_cores_live.fms)
w nowej sesji, dla której ustawiono oddzielny plik wynikowy. Stosowano jawne
adresy `/sessions/{id}` i nagłówek zakresu sesji. Aktywny model pozostał
w pierwotnym slocie.

| Dane | Identyfikator |
|---|---|
| Commit referencyjny pakietu z lokalnymi zmianami | `2b899098a32a42d03ff1d9adb884187c72c7a024` |
| Stan źródeł backendu SHA-256 | `20c36ee565166a7b0f7bb0a3ab2cafde48e4dbcf66fa7b862652b620a7fcb2fb` |
| Uruchomienie pakietu DEV | `4e0f5d523fd14288bca8243bb56744a9` |
| Skrypt SHA-256 | `3ae44f79c5e808b55ee887d0a30cb722c14f9dc737c31f1271e3b15c040c73d9` |
| Projekt bez wyników SHA-256 | `829ba57f41fde09f247e66eed2c82af257b745403478cb29b90199b89020ad5f` |
| Bieg ze skryptu | `run-live-2ef0b4cc776f7515e5609a4a46e31820e49d377b88f7c55a836e3da7e92428e3` |
| Bieg z projektu | `run-live-88c86a526e43437c142e73bf82c7e6ceeb62a0dabff0cbffd66e7ef9a0a6ca03` |
| Zarr ZIP z biegu ze skryptu SHA-256 | `1d7be07f59e5fe256345180de388b94fa6d19c977014d9309e741cd84431ecca` |
| Archiwum sesji ponownie obliczonego projektu SHA-256 | `3d24ac597af2e3d0f4b313fc6f1b8ee9b78eabbf862e0f6f9a6ba39fc33dc4f2` |

Wszystkie 17 czasów i 163 200 składowych wektora magnetyzacji są dokładnie
równe po otwarciu obu zapisów. Backendowy postprocessing i skrypt lokalny
odtworzyły po 34 pomiary. Maksymalne różnice pozycji i ładunku wyniosły
zero. Wynik pozostał identyczny przy odczycie `main.zarr` w oddzielnym ZIP.
Archiwum sesji zawiera zarejestrowane wielkości i ostatnie pola. Pełny przebieg
wektorowy znajduje się w osobnym Zarr.

| Czas | Lewy rdzeń, x | Prawy rdzeń, x |
|---|---:|---:|
| 0 ps | −35,0000 nm | 35,0000 nm |
| 20 ps | −33,9182 nm | 33,9182 nm |
| 320 ps | −34,1206 nm | 34,1206 nm |

Ta wersja backendu wysłała podczas Solve próbki o numerach kroków
200, 400, …, 3200. Wszystkie 32 wspólne pomiary zgadzają się z odtworzeniem
z dokładnością maszynową. **Próba pełnej zgodności live niezaliczona** z powodu
braku kroku 0. Zidentyfikowano wyłączenie początkowej próbki w wykonaniu ze
zmaterializowanym etapem oraz wyścig między publikacją pola i metadanych.
Tego przebiegu nie należy używać jako dowodu kompletności po zmianie backendu.
