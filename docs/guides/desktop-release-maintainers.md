# Budowanie aplikacji Fullmag na Windows i Linux

[Workflow release](../../.github/workflows/release.yml) uruchamia się ręcznie.
Dla użytkownika przeznaczona jest [instrukcja z archiwum](desktop-release.md).
Poniższe kroki służą zespołowi przygotowującemu wydanie.

## Paczki do sprawdzenia

Zaloguj się do GitHub CLI poleceniem `gh auth login`. Potrzebujesz uprawnienia
do uruchamiania Actions w repozytorium. W katalogu Fullmag wybierz jedno
z poleceń.

| Polecenie | Archiwa |
|---|---|
| `just release` | Windows i Linux |
| `just release windows` | Windows |
| `just release linux` | Linux |

Każde polecenie zleca jeden build `native-mpi` w GitHub Actions z gałęzi
`master`. GitHub bierze kod z serwera. Lokalne zmiany i bieżąca gałąź
w katalogu roboczym nie wpływają na zawartość paczek. Polecenie wypisuje
link do przebiegu i kończy pracę. Pod tym linkiem sprawdzisz wynik i pobierzesz
paczki z sekcji **Artifacts**. Opcja `publish=false` wyłącza tworzenie tagu
i publicznego wydania. Jeśli połączenie zostanie przerwane, zajrzyj
do **Actions → release** przed ponowieniem polecenia.

Do testu innej gałęzi albo profilu użyj GitHub CLI i zmień odpowiedni parametr.

```sh
gh workflow run release.yml --ref master -f solver_profile=native-mpi -f platform=both -f publish=false
```

| `solver_profile` | Wynik |
|---|---|
| `native-mpi` | Tauri z FDM i FEM na CPU oraz GPU, CUDA, Gmsh i hypre na GPU do pola odmagnesowania w FEM |
| `native` | Tauri z FDM i FEM na CPU oraz GPU, CUDA, Gmsh i szeregowym MFEM bez pola odmagnesowania w FEM na GPU |
| `reference` | Tauri z referencyjnym FDM na CPU |
| `native-check` | Próba kompilacji bibliotek C++ i CUDA z MPI oraz hypre na GPU, bez pakowania aplikacji |

`platform=linux` i `platform=windows` skracają diagnostykę do jednego
systemu. Wymagają `publish=false`, podobnie jak `native-check`.

W linuksowym `native-mpi` biblioteki MPICH korzystają domyślnie z komunikacji
wewnątrz jednego procesu. Solver FEM używa `MPI_COMM_SELF`. Plik
`lib/etc/ucx/ucx.conf` ustawia `UCX_TLS=self` tylko dla bibliotek z paczki.
Jawna zmienna `UCX_TLS` ma pierwszeństwo. Test wydania uruchamia też MPICH
z niedostępnymi transportami pamięci współdzielonej.

W Windows także praca na CPU wymaga zainstalowanego Microsoft MPI.
Jeśli go brakuje, uruchom
`prerequisites\MSMpiSetup.exe` przed testami. Workflow weryfikuje sumę
instalatora i używa go tylko na tymczasowym runnerze Windows.

Zapisz identyfikator przebiegu, pełny SHA commita i sumy obu archiwów.
Pobierając wynik z interfejsu Actions, rozpakuj najpierw zewnętrzny plik
artefaktu. Zachowaj wewnętrzny ZIP dla Windows albo tar.gz dla Linuksa
i wypakuj go do osobnego katalogu. W każdym jest plik `release-manifest.json`.

## Weryfikacja na docelowym sprzęcie

Runner kompiluje kod CUDA bez karty. Sprawdza pliki rozpakowanego archiwum,
uruchamia CLI i API oraz krótki przykład na CPU. Dla obu profili z CUDA wykonuje też
test siatki Gmsh i obliczenie FEM na CPU. W Linuksie otwiera okno Tauri
pod Xvfb z menedżerem okien Fluxbox. Sprawdza wymiary okna względem obszaru
nad paskiem zadań i zamyka aplikację przyciskiem w pasku kart.
Do potwierdzenia wykonania CUDA potrzebny jest jeszcze komputer
z kompatybilną kartą i sterownikiem NVIDIA dla każdego systemu.

Uruchom testy z checkoutu tego samego commita, z którego powstała paczka.
Użyj Pythona 3.12 i zastąp pola w nawiasach własnymi wartościami.
`<katalog>` zawiera `bin` i `release-manifest.json`. Jako `<dowody>` podaj
nowy katalog w przestrzeni wyników tego zadania, poza rozpakowaną paczką.

```sh
python -B scripts/ci/verify_release_bundle.py "<katalog>" "<tag>" "<pełny-SHA>" "<platforma>"
python -B scripts/ci/smoke_release_solver.py "<katalog>" examples/fdm_cpu_relax_smoke.py --gpu --evidence "<dowody>"
```

Dla pierwszego polecenia wybierz `linux-x86_64` albo `windows-x86_64`.
W drugim poleceniu `--gpu` wymaga wykonania czterech wariantów na tym samym
komputerze. Zostawia podsumowania, pliki `receipt.json` i wyniki Zarr
dla FDM i FEM. Sprawdza zgodność żądanego i wybranego urządzenia oraz
porównuje końcowe pola FEM na tej samej siatce. Wariant testu `--native`
ogranicza się do CPU. Dla wydania `reference` pomiń oba przełączniki.

Sprawdź też otwarcie okna, uruchomienie skryptu, wynik i zamknięcie API.
Do dowodów wykonania na GPU dołącz ślad kerneli z Nsight Systems dla
procesu solvera, model karty, wersję sterownika oraz ścieżki i sumy
załadowanych bibliotek. Sam wynik `runtime doctor` opisuje dostępność.
Próbki obejmują krótką relaksację FDM z polem odmagnesowania i dynamikę
FEM bez tego pola na ustalonej siatce. [Warunki wyboru FEM na GPU](../specs/capability-matrix-v0.md#fem-gpu-selection-for-models-without-demagnetization)
rozróżniają dostępność CUDA i dostępność solvera Poissona na urządzeniu.
W profilu `native-mpi` test uruchamia też `examples/fem_relax_gpu_smoke.py`
z polem odmagnesowania na CPU, a z opcją `--gpu` również na GPU. Dla każdej
kopii sprawdza stan początkowy i cztery kroki relaksacji. Przy wymuszonym
GPU wymaga potwierdzenia, że solver Poissona pracował na karcie.
Szczegóły ograniczeń każdej edycji opisuje instrukcja w paczce.

## Jak aplikacja rozpoznaje aktualizację

Workflow umieszcza w `release-manifest.json` pola `repository`, `solver_profile`
i `release_build`. Ostatnie z nich to liczbowy `github.run_number` workflow
wydania. Przy publikacji ten sam numer i profil trafiają do komentarza HTML
`fullmag-desktop-v1` w opisie wydania. Zachowaj go przy edycji opisu.

Na ekranie Home program sprawdza wydania z repozytorium `MateuszZelent/fullmag`
w partiach po 50. Ogranicza sprawdzenie do czterech stron i ośmiu sekund.
Gdy lista jest niepełna i nie znaleziono pasującej paczki, zgłasza nieudane
sprawdzenie. Pomija szkice, wersje testowe i wydania bez metadanych.
Wymaga innego tagu, co najmniej tej samej wersji liczbowej `X.Y.Z`, wyższego
numeru przebiegu, zgodnego profilu, archiwum dla danego systemu i `SHA256SUMS`.
Najpierw porównuje wersję liczbową, potem numer przebiegu. Artefakt z
`publish=false` pozwala testować program lokalnie i nie pojawia się na tej liście.

Wynik bez nowszej paczki jest ważny przez sześć godzin, błąd sieci przez pięć
minut. Program pamięta te wyniki także po restarcie tej samej wersji.
Propozycję pobrania przechowuje tylko w pamięci procesu i po restarcie
potwierdza ją na GitHub. **Check now** zawsze ponawia sprawdzenie.
Przełącznik **Check automatically** zapisuje `desktop.updates.automatic` w lokalnej
bazie workspace. Pobranie wymaga kliknięcia i odbywa się w przeglądarce systemowej.

## Lokalne budowanie, testy i diagnostyka GUI w Linuksie przez Podman

To osobna ścieżka przygotowania lokalnej paczki desktopowej na Linuksie
i WSL. Do codziennego developmentu Fullmaga służy grupa Compose wybranego
checkoutu. Do wydania publicznego służy workflow opisany niżej.

Skrypty wymagają Basha, Pythona 3, narzędzi GNU i Podmana na tym samym hoście
co źródła. Domyślne tagi obrazów zawierają skrót `docker/linux-desktop/Dockerfile`.
Etap `builder` dostarcza Node 24.18.0, pnpm 10.8.1 i Rust stable. Etap
`gui-diag` dodaje środowisko X11 i narzędzia do zrzutów ekranu.

- Źródła są tylko do odczytu. W kontenerze powstają schematy ACL Tauri
  i robocza kopia Control Room. Każdy eksport trafia do nowego podkatalogu
  `run.*` we wskazanym `--output-dir`. Skrypt wypisuje dokładną ścieżkę.
  Katalog wyjściowy musi być rozłączny z drzewem źródeł.
- Podman przechowuje zależności w `fullmag-podman-desktop-cargo-v2`
  i `fullmag-podman-desktop-pnpm-v2`. Każdy checkout ma własny
  `fullmag-podman-desktop-target-v2-<id>`. Blokada trwa do końca eksportu.
  Wolumeny muszą mieć etykietę `org.fullmag.desktop.cache` właściwą dla ich
  roli. Skrypty nie przejmują starszych wolumenów bez etykiety.
- Lokalny socket można wskazać przez `FULLMAG_PODMAN_URL=unix:///ścieżka`
  lub `FULLMAG_PODMAN_SOCKET`. Gdy tych zmiennych nie ustawiono,
  `FULLMAG_PODMAN_MODE=local` wybiera lokalny silnik. Domyślnie skrypt
  sprawdza jeszcze socket z `.env` głównego checkoutu i `CONTAINER_HOST`.
  Adres innego hosta lub brak skonfigurowanego gniazda przerywa operację.

| Polecenie `just` | Skrypt | Przeznaczenie |
|---|---|---|
| `just build-desktop-linux-podman` | `scripts/build_desktop_linux_podman.sh` | Buduje `fullmag-ui` (oraz opcjonalny statyczny eksport Control Room; szybki build Rust: `--profile debug --skip-frontend`) i eksportuje artefakty poza repozytorium (`--output-dir`). |
| `just test-desktop-linux-podman` | `scripts/test_desktop_linux_podman.sh` | Uruchamia `check_linux_desktop_deps.sh`, `scripts/test_cargo_target_guard.py` oraz testy jednostkowe Rust `fullmag-desktop` (`fullmag-ui`). |
| `just diag-desktop-linux-podman [url] [flagi]` | `scripts/test_desktop_linux_podman.sh --gui-diag` | Uruchamia zbudowane `fullmag-ui` w etapie `gui-diag` pod `Xvfb` + `Fluxbox` + `dbus-run-session`, mierzy czas mapowania okna, geometrię X11, logi WebKitGTK/EGL oraz opcjonalne zrzuty PNG (`--screenshots`, `--disable-dmabuf`, `--software-gl`, `--output-dir`). Akceptuje zarówno flagi (`--dry-run`), jak i goły adres `http(s)://...`. |
| `just run-desktop-linux-podman [url] [flagi]` | `scripts/run_desktop_linux_podman.sh` | Buduje (o ile nie podano `--skip-build`) i uruchamia żywe okno aplikacji desktopowej Tauri (`fullmag-ui`) bezpośrednio na lokalnym ekranie WSLg lub Linux Wayland/X11 (na WSLg domyślnie wybiera natywny Wayland z obsługą prawdziwej przezroczystości pikseli ekranu startowego; `--x11` i `--wayland` pozwalają na jawny wybór). Tryb `--standalone` buduje pełny pakiet (`fullmag-ui`, `fullmag-api`, `fullmag`, statyczny Control Room `web/` i manifest `cpu-reference`) z zapisywalnym katalogiem stanu `/state`; tryb `--ui-url <url>` podpina się pod działający Control Room z podglądem ekranu startowego (`--splash-ms`, `--no-splash-preview`, `--transparent`/`--opaque`). Bez podanego trybu sprawdza lokalny port frontendu DEV i w razie braku przełącza się na `--standalone`. Kontener GUI nie montuje repozytorium ani wolumenów Cargo. |
| `just build-installer-linux-podman` | `scripts/build_installer_linux_podman.sh` | Buduje minimalną lokalną paczkę linuksową (`.tar.zst` i samowypakowujący instalator `makeself` `.run` bez osadzonego Pythona ani `release-manifest.json` z CI) poza drzewem źródeł (`--output-dir`). |

Paczka domyślna zawiera `fullmag-ui`, `fullmag-api`, `fullmag`, statyczny
Control Room i manifest silnika referencyjnego FDM CPU. Wymaga systemowych
bibliotek GTK i WebKitGTK. Nie zawiera środowiska Pythona dla symulacji,
usług zarządzanych ani solverów natywnych i GPU. Warianty `--ui-only`
i `--skip-frontend` służą do diagnostyki z działającym Control Room.
Przed ich uruchomieniem ustaw `FULLMAG_UI_URL`. Wymóg ten zapisuje się
w polu `external_ui_required` w `share/version.json`.

Instalator `.run` wymaga Pythona 3. Wskaż nowy, bezwzględny katalog w swoim
profilu z prawem zapisu. Aplikacja używa w nim `.fullmag` na stan lokalny.
Skrypt `uninstall.sh` sprawdza katalog i sumy kontrolne plików z instalacji.
Zostawia pliki dodane lub zmienione, w tym zapisane sesje.

Przykładowe polecenia

```sh
# Testy jednostkowe Rust fullmag-desktop (z --dry-run do podglądu komend Podmana)
scripts/test_desktop_linux_podman.sh --dry-run
scripts/test_desktop_linux_podman.sh

# Szybki build debug samego fullmag-ui z eksportem poza repo (domyślnie ~/.cache/fullmag/desktop-podman/<slug>/run.*)
scripts/build_desktop_linux_podman.sh --profile debug --skip-frontend --output-dir "$HOME/.cache/fullmag/desktop-podman/ui-out"

# Diagnostyka startu GUI przeciwko lokalnemu Control Room DEV ze zrzutami ekranu
scripts/test_desktop_linux_podman.sh --skip-rust-tests --gui-diag \
  --ui-url http://127.0.0.1:3297/workspace/ --disable-dmabuf --screenshots \
  --output-dir "$HOME/.cache/fullmag/desktop-podman/gui-diag"

# Uruchomienie pełnej, samodzielnej aplikacji Tauri (standalone + fullmag-api + splash) na żywym ekranie WSLg/X11
just run-desktop-linux-podman --standalone --detach

# Szybkie uruchomienie samego fullmag-ui przeciwko działającemu Control Room DEV
just run-desktop-linux-podman http://127.0.0.1:3297/workspace/ --splash-ms 3500
```

Lista wolumenów używanych przez skrypty paczki desktopowej

```sh
podman volume ls --filter name=fullmag-podman-desktop-
```

## Publikacja

W formularzu Actions sprawdź ustawienie `publish` przed każdym startem.
Publikacja wymaga `platform=both` i kompletu dwóch archiwów. Nowy przebieg
ponownie buduje paczki. Hub sprawdza wyniki testów dla wskazanego commita.
Workflow porównuje commit i skrót SHA-256 pliku `SHA256SUMS` z danymi
w podpisanym potwierdzeniu. Jeżeli choć jedno archiwum ma inną sumę,
potwierdzenie z poprzedniego przebiegu nie wystarczy do publikacji.

Zespół konfiguruje `FULLMAGVALID_HUB_URL`, sekret `FULLMAGVALID_API_TOKEN`
oraz publiczny klucz `FULLMAGVALID_RELEASE_PUBLIC_KEY` do weryfikacji podpisu.
[Kontrola FullMagValid](../../scripts/ci/verify_fullmagvalid_release_gate.py)
blokuje stabilne wydanie bez potwierdzenia. Dopiero po niej workflow wiąże
tag z commitem i publikuje dwa archiwa oraz `SHA256SUMS`. Raport
kwalifikacji i załączniki pozostają w katalogu tymczasowym runnera.
