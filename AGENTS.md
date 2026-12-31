# Fullmag — instrukcje dla agentów

## Zakres i sposób pracy

Instrukcje dotyczą wszystkich agentów pracujących w tym repozytorium (w szczególności **Antigravity**, **Codex**, **Claude Code**, GPT-Astra, GPT-Sol, GPT-Luna). Zachowuj model i poziom rozumowania wybrane przez użytkownika lub hosta; nie zmieniaj ich na podstawie liczby plików.

- W granicach instrukcji systemowych i deweloperskich wykonuj intencję użytkownika. Jawne polecenia użytkownika mają pierwszeństwo przed wskazówkami skilli. Niniejszy plik określa zasady pracy; dokumenty naukowe określają zamierzoną fizykę, a bieżący kod i wyniki weryfikacji dowodzą stanu implementacji.
- Doprowadź autoryzowane zadanie do końca. Rutynowe, odwracalne decyzje rozstrzygaj na podstawie kodu i kontekstu. Pytaj, gdy brakująca odpowiedź istotnie zmienia zakres, publiczne zachowanie, bezpieczeństwo danych lub wcześniejszą decyzję użytkownika. Kontynuuj niezależne części pracy.
- Audyt lub plan bez zlecenia implementacji pozostaje tylko do odczytu. Jeżeli użytkownik zlecił również poprawki, nie zatrzymuj pracy na oddaniu planu ani na ponownym pytaniu o wykonanie.
- Przed edycją przeczytaj zmieniane pliki i ich istotnych konsumentów. Dla złożonej pracy podaj krótki plan z kryteriami weryfikacji. Dopasuj się do istniejących wzorców; poprawiaj przyczynę problemu, zachowując zakres zadania.
- Po powtarzającym się niepowodzeniu zmień hipotezę na podstawie dowodów. Sięgnij do aktualnej dokumentacji, gdy problem zależy od nieznanego narzędzia. Nie powtarzaj ślepo poleceń, nie wymagaj „100% pewności” ani resetu sesji jako rutynowej procedury.
- Raporty, plany, audyty i podsumowania artefaktów pisz po polsku. Komentarze kodu, nazwy zmiennych i komunikaty commitów pozostają po angielsku. Podawaj wynik, dowody i istotne ograniczenia bez pochwał, powtórzeń i ceremonialnych zakończeń.

## PCSS wyłącznie przez MicroLaba

- Agentom i uruchamianym przez nich skryptom nie wolno łączyć się bezpośrednio z PCSS. Zakaz dotyczy także odczytu, diagnostyki, testów, kwalifikacji, instalacji, kopiowania plików i sprzątania. Obejmuje SSH, SCP, SFTP, rsync, tunele, bezpośredni dostęp do Slurma, zamontowane zasoby PCSS i inne kanały omijające MicroLaba.
- Wszystkie operacje zdalne Fullmaga na PCSS muszą przechodzić przez uwierzytelniony interfejs działającej instancji MicroLaba. Dotyczy to każdego trybu, w tym rezerwacji, Solve, monitorowania, pobierania wyników, anulowania i zwalniania zasobów. Połączenia z klastrem zestawiają wyłącznie właściwe usługi MicroLaba w ramach autoryzowanej operacji.
- Nie wolno zastępować tej ścieżki bezpośrednim wywołaniem wewnętrznych funkcji, własną bramą, poleceniami w kontenerze, ręcznym ustawianiem stanu w bazie ani atrapami autoryzacji lub kolejki. Testy lokalne bez dostępu do PCSS nie potwierdzają działania na klastrze.
- Jeśli MicroLab nie udostępnia wymaganej operacji lub brakuje uprawnień, wstrzymaj tę operację, opisz blokadę i rozwijaj obsługę w MicroLabie. Nie stosuj obejścia.

## Ochrona pracy i uprawnienia

- Sprawdź tożsamość checkoutu i `git status --short`. Zachowaj cudze zmiany. Użyj izolacji dla szerokiej implementacji; jeżeli zadanie dotyczy aktywnej konfiguracji, edytuj wskazane pliki z kopią i kontrolą zmian.
- Dla zadania implementacyjnego w worktree użytkownik ustanawia domyślną autoryzację cyklu opisanego poniżej: commit, push brancha zadania, PR do `master`, merge i usunięcie wyłącznie zweryfikowanego worktree tego zadania. Jawne ograniczenie zadania (np. audyt, plan, tylko lokalnie, bez push/merge) ma pierwszeństwo. Pozostałe usuwanie danych, force-push i wiadomości zewnętrzne wymagają odrębnej autoryzacji. Nie obchodź sandboxa, branch protection ani automatycznej kontroli uprawnień.
- Przed każdym commitem w współdzielonym checkoutcie sprawdź `git diff --cached --name-only` w osobnym poleceniu. Rozwijaj skrócone identyfikatory przez `git rev-parse`. Nie wnioskuj o właścicielu worktree lub procesu wyłącznie z jego ścieżki.
- Nie usuwaj współdzielonych cache ani worktree bez sprawdzenia aktywnych użytkowników, procesów i mountów. Przed kasowaniem Cargo target uzyskaj aktualne potwierdzenie od każdego korzystającego agenta. Nigdy nie usuwaj worktree `target/`, gdy kontener bind-mountuje ten checkout.
- Nie zmieniaj tych instrukcji automatycznie po każdym błędzie. Dodawaj trwałe reguły na zlecenie użytkownika albo przy zmianie kontraktu w zakresie zadania; usuwaj duplikaty zamiast dopisywać kolejne ogólne zakazy.

### Konsultacje i wdrożenia Codexa z Google Antigravity

- Codex korzysta z `agy-consult` wyłącznie na wyraźną prośbę użytkownika o konsultację z agy lub Google Antigravity. Trudność problemu, samo zlecenie audytu i wcześniejsza zgoda nie wystarczają. Nie wysyłaj kolejnych pytań z własnej inicjatywy. Na prośbę o kontynuację wznów tę samą sesję.
- Tylko na wyraźne zlecenie agy jako wykonawcy pod nadzorem Codexa użyj [agy-execute](.agents/skills/agy-execute/SKILL.md). Jedno zlecenie obejmuje 2–3 rundy oceny planu w tej samej sesji. Pokaż plan i zaczekaj na wyraźną zgodę użytkownika na wdrożenie. Dopiero potem ułóż kolejkę i zlecaj po jednym punkcie z testami i dokumentacją. Zgoda obejmuje kolejne punkty i poprawki w tym zakresie aż do ukończenia zadania lub blokady. Gemini proponuje kod lub patch. Codex ocenia każdą odpowiedź, sam edytuje worktree, sprawdza dokumentację, testuje i prowadzi Git. Nie przechodź dalej bez weryfikacji. Zwykła prośba o implementację nie uruchamia agy.
- W obu trybach korzystaj wyłącznie z limitu w ramach subskrypcji. Zakazane są wszelkie kredyty, dopłaty, płatne dodatki i rozliczenia za użycie API. Jeśli nie możesz potwierdzić dostępności limitu lub limit się wyczerpał, zakończ konsultację i kontynuuj lokalnie.
- Przy pracy z kodem w obu trybach uruchom agy w tym samym checkoutcie lub worktree, w którym pracuje wątek Codexa. Udostępnij do odczytu dokładnie katalogi tego zadania. Jeśli wątek pracuje w podfolderach, zachowaj ich zakres także przy wznowieniu. Antigravity samodzielnie wyszukuje i czyta potrzebne, niepoufne pliki źródłowe. Nie przekazuj sekretów, danych osobowych, raportów, wyników ani historii rozmowy z Codexem. Przestrzegaj zasad OpenAI i Google Antigravity oraz uprawnień hosta. Zweryfikuj odpowiedź w źródłach lub testach.

## Obowiązkowy cykl pracy w worktree (Antigravity + Codex)

- **1 wątek = 1 izolowane środowisko**: każdy wątek implementacyjny w Antigravity lub Codex pracuje wyłącznie we własnym worktree `<project-root>/worktrees/<task-id>` na własnej gałęzi (`codex/<task-id>` lub `antigravity/<task-id>`), z własną grupą Docker Compose (`fullmag-worktree-<worktree_id>`) i własnym portem loopback. Główny checkout `<project-root>/fullmag` służy jako referencyjny `master` — **nie mieszaj w nim zmian między równoległymi wątkami**; jeżeli główny checkout jest dirty z innej sesji, nie ruszaj go, utwórz worktree bezpośrednio z `origin/master`, a po merge zsynchronizuj tylko `git fetch origin master`.
- Przed implementacją odczytaj [pełną procedurę](docs/guides/fullmag-build-storage-governance.md#cykl-integracji-zadania) oraz skill `using-git-worktrees`. Ustal główny checkout przez Git; użyj lub utwórz jedno `worktrees/<task-id>` obok niego, branch zadania, i zapisz właściciela (`antigravity` / `codex`), bazowy commit oraz cel w rejestrze (`fullmag_storage.py register`). Sprawdź też wolne miejsce na dysku (`fullmag_storage.py inventory` / `df -h`): przy `< 20 GiB` wolnego miejsca lub `>= 90%` zajętości ostrzeż użytkownika przed ciężkim buildem i nie pozostawiaj po sobie żadnych zbędnych artefaktów. Dla Docker DEV resolver może zapisywać w hostowym `storage` wyłącznie dane użytkownika, runów użytkownika i rejestrów operacyjnych; dane techniczne buildu kieruj do nazwanych wolumenów Docker/BuildKit przypisanych do grupy Compose. Recepty release i inne jawnie zarządzane profile mogą mieć własną, odrębną lokalizację opisaną w ich kontrakcie.
- **Obowiązkowe domknięcie i pełne sprzątanie (zero wycieków dysku)** uruchamia `finishing-a-development-branch`: wymagane testy i review → commit zmian zadania → push brancha → PR do `master` → wymagane kontrole i akceptacje PR → merge PR → aktualizacja głównego checkoutu na `master` (fast-forward, o ile jest czysty; w przeciwnym razie `git fetch origin master` bez dotykania cudzych zmian) → **`just worktree-close <task_id> <owner> <purpose>`** (automatycznie zatrzymuje i usuwa **wszystkie** kontenery grupy Compose `fullmag-worktree-<worktree_id>` łącznie z `Exited` i jej sieć, wycofuje prywatne wolumeny Dockera — dla worktree bez stanu Dockera szybką ścieżką `no-docker-state` bez tworzenia zbędnego wolumenu control — usuwa nieużywane prywatne tagi obrazów `fullmag/fullmag-worktree-<worktree_id>-*` oraz czyści efemeryczne katalogi wyłącznie tego worktree: `storage/builds/<worktree_id>`, `storage/runtimes/<worktree_id>`, `storage/runs/<worktree_id>`, `storage/tmp/<worktree_id>`, `apps/control-room/.next*` oraz ewentualny zbłąkany `<worktree>/target`) → usunięcie worktree zadania przez `git worktree remove` (bez `--force`) → usunięcie zmergowanej gałęzi lokalnej i zdalnej → raport końcowy z potwierdzeniem braku pozostałych kontenerów/wolumenów grupy i aktualnym wolnym miejscem na dysku. Nie kończ na „kod gotowy” ani na samym otwarciu PR, jeżeli pozostałe kroki są wykonalne.
- **Techniczna blokada in-tree `<worktree>/target`** (`scripts/rust/cargo_target_guard.rs` wpięty w `fullmag-build-info`, `fullmag-fem-sys`, `fullmag-fdm-sys` i `fullmag-postprocess-sys` + kompaktowy `[profile.dev]` w `Cargo.toml`): nieautoryzowany zapis Cargo do `<repo-root>/target` przerywa build fail-closed przed zapisaniem 20–35 GB na WSL (poza CI i jawnym `FULLMAG_ALLOW_IN_TREE_TARGET=1`). Zawsze używaj Dockera (`just docker-dev "$PWD"` / `fullmag-shared-cargo-v1`) lub zewnętrznego `CARGO_TARGET_DIR` przez `fullmag_storage.py run -- cargo ...`; `just worktree-gc` raportuje dodatkowo każdy zbłąkany `<worktree>/target` w polu `stray_in_tree_targets`.
- **Porzucone/przerwane zadania i okresowa higiena dysku**: przy anulowaniu eksperymentu wykonaj ten sam cleanup zasobów grupy (`just worktree-close ...` lub `just worktree-cleanup-ephemera` + usunięcie kontenerów/wolumenów tej grupy i `git worktree remove`). Dla osieroconych lub wcześniej zmergowanych worktree oraz nadmiarowego cache Dockera używaj bezpiecznych recept: **`just worktree-gc`** (domyślnie `dry-run`, z `apply=true` po akceptacji) oraz **`just docker-cache-trim`** (domyślnie `dry-run`; zachowuje `N=2` najnowsze tagi `fullmag/development-*:inputs-*` oraz limit BuildKit `25GB`, nigdy nie używa globalnego `docker system prune`). Współdzielone wolumeny `fullmag-shared-*` (`cargo`, `pnpm`, `packages`) i `storage/user-data` / `storage/results` pozostają zawsze chronione.
- Nie wykonuj drugiego lokalnego merge po scaleniu PR. Zachowaj cudze zmiany w głównym checkoutcie, dane użytkownika (`storage/user-data`, `storage/results`), współdzielone wolumeny (`fullmag-shared-*`) oraz **wszystkie obce kontenery i usługi spoza `fullmag-worktree-<worktree_id>`** (np. inne projekty użytkownika na Docker Desktop / WSL2). Przed usunięciem potwierdź scalenie PR (lub zgodę na porzucenie), czysty worktree i brak aktywnych procesów/kontenerów/mountów tej grupy. Nie stosuj `--force`, zbiorczego `docker system prune` ani usuwania cudzych zasobów.
- Merge na remote nie kończy lokalnego cyklu: po potwierdzeniu wynikowego commita usuń najpierw dokładnie ten zweryfikowany worktree z poziomu głównego checkoutu (lub innego zachowanego checkoutu bez dotykania cudzych zmian w working tree), a dopiero potem lokalny zmergowany branch zadania. Jeżeli aktywny proces, kontener tej grupy, mount, dirty/untracked pliki lub obcy właściciel blokują cleanup, zapisz `blocked` z dokładną przyczyną i nie przedstawiaj zadania jako zakończonego.
- Jeżeli CI, review, uprawnienia, dirty checkout lub aktywne zasoby blokują cykl, zapisz `blocked`/`review` z dokładną ścieżką, branchem, HEAD, linkiem PR, przyczyną i następnym krokiem. Zgłoś niedokończoną integrację; nie porzucaj worktree bez wpisu i nie oznaczaj całego zadania jako ukończonego.

### Commity w trakcie implementacji

- Commituj na branchu zadania po każdym ukończonym, spójnym fragmencie, który przeszedł adekwatną weryfikację; nie odkładaj wszystkich commitów do końca zadania. Jeden commit obejmuje jeden logiczny cel wraz z potrzebnymi testami i dokumentacją. Granicę wyznacza działający etap, nie liczba plików ani upływ czasu. Zmiany zależne, które osobno łamią build lub kontrakt, pozostają razem.
- Przed każdym commitem przejrzyj diff i wyniki kontroli, stage'uj wyłącznie zmiany tego fragmentu, a następnie w osobnym poleceniu sprawdź `git diff --cached --name-only` oraz staged diff. Nie dołączaj cudzych zmian, sekretów ani artefaktów builda. Komunikat po angielsku opisuje cel zmiany; w checkpointcie zadania zapisz pełny hash, zakres i dowody weryfikacji.
- Dla poprawki zachowania użyj odpowiednich testów; dla dokumentacji wystarczy adekwatna kontrola tekstu/linków/parsera. Nie powtarzaj niezmienionych zielonych testów wyłącznie z powodu commita. Zielony test fragmentu pozwala zapisać fragment, ale nie zastępuje wymaganych bramek integracji, runtime ani nauki przed merge. Nie nazywaj nieweryfikowanego WIP ukończonym etapem.
- Ta sama autoryzacja zadania obejmuje kolejne commity etapów; nie pytaj o każdy osobno. Commit etapu nie uruchamia osobnego merge ani usunięcia worktree: PR i integracja dotyczą całego uzgodnionego zadania. Jawne polecenie „bez commitów” ma pierwszeństwo.

## Kontrakt Fullmag

- Jeden publiczny Python DSL w `packages/fullmag-py`, jeden `ProblemIR`, wspólne jednostki SI, semantyka i provenance. UI musi eksportować kanoniczny, edytowalny skrypt.
- Oddzielaj cztery realizacje: FDM CPU, FDM GPU, FEM CPU, FEM GPU. Zachowuj requested intent i resolved execution. Wymuszone GPU nie może mieć cichego fallbacku CPU. `auto` nie może znikać z provenance.
- `docs/physics/` opisuje fizykę; `docs/specs/` i `docs/adr/` kontrakty aplikacji. `docs/architecture/backend-golden-masterplan.md` określa architekturę backendów. Sprzeczność dokumentów zgłoś i rozstrzygnij w jej zakresie; dokument planu nie jest dowodem działającego runtime.
- Przed dodaniem lub zmianą fizyki/numerics uzupełnij notę naukową. Dla tworzenia, zmiany, przeglądu lub publikacji dokumentacji naukowej agenci MUST use `scientific-documentation-contract`. Zachowaj równania, jednostki, parametry, Python→IR, mapy źródeł i bramki walidacji.
- Encje sceny mają oddzielne niezmienne `object_id`, nazwę użytkownika `name`, prezentacyjny `type` i jawnie zadane moduły fizyki. Nazwa lub typ nie aktywują fizyki.
- Control Room ma jeden workspace, jeden viewport, jeden klient typowany i warstwę resource hooks. JSON control plane jest cienki i revision-driven; pola i topologia używają binary data plane. Komponenty nie tworzą własnych endpointów ani osobnych drzew FDM/FEM.
- Jakość interfejsu Control Room jest wymaganiem produktu: celem jest poziom najlepszych profesjonalnych narzędzi, co najmniej taki jak w makiecie `docs/design/inspector-redesign/`, a najlepiej wyższy. Szkło nad viewportem, skala cieni i promieni, kolory domen, animacje, View Transitions i płynne przejścia są dozwolonymi i oczekiwanymi narzędziami w granicach wydajności, dostępności i stabilności z [reguł frontendu](.agents/instructions/frontend.md). Wszystkie Inspectory używają jednego szablonu, a cała powłoka jednego języka wizualnego; rozbieżny wygląd paneli jest błędem do poprawienia, nie wariantem.

## Build i dowody

- Każdy build podczas pracy nad `master` lub worktree musi należeć do grupy Docker Compose wybranego checkoutu: `fullmag-master` albo `fullmag-worktree-<worktree_id>`. Ustal tę grupę przed rozpoczęciem budowania. Wszystkie buildy backendu, frontendu i ich zależności wykonuj wyłącznie w jej ramach — nigdy na hoście, w innej grupie, w niezależnym kontenerze ani przez dawny runner. Backend kompiluje i następnie uruchamia API/native runtime w tym samym stałym kontenerze `backend`; frontend używa swojej usługi `frontend` i HMR. Nie twórz osobnego kontenera `backend-build`. Recepta musi jawnie zachowywać projekt Compose, źródła, techniczne wolumeny Docker/BuildKit, dane użytkownika, blokady i receipty tej grupy w odpowiednich granicach. W Docker DEV `storage` hosta nie może być miejscem dla cache, stagingu, pakietów, kontekstów, logów buildu, receiptów ani provenance. Brak zgodnej recepty oznacza konieczność naprawy tej ścieżki, nie zgodę na build poza grupą.
- Codzienny development Fullmaga wykonuj wyłącznie przez bezpośrednią ścieżkę Docker Compose w grupie wybranego checkoutu: `python -B scripts/setup_docker.py`, `just docker-dev-toolchain` i `just docker-dev`. Ta ścieżka obsługuje natywny Windows Python/PowerShell oraz Linux/WSL z Pythonem Linux i silnikiem Docker Linux; zarejestrowany checkout pozostaje bind mountem. Windows używa contextu `desktop-linux`, Linux/WSL bieżącego endpointu Docker. Nie kieruj developmentu do `Fullmag_build_runner`, hostowego `cargo`/`cmake`, natywnego launchera Windows ani ręcznego Docker; wybór, storage, lock, provenance i końcowy receipt muszą przejść przez istniejący launcher oraz resolver. Jawne bramki release, GitHub CI/self-hosted i kwalifikacja naukowa zachowują własne, osobno udokumentowane zarządzane recepty.
- Dla Docker dev jawnie wybierz zarejestrowany checkout/worktree przez `--source-root` lub argument `just docker-dev`; launcher wyprowadza źródła i storage przez resolver, bez cichego fallbacku. Dla osobnych bramek release/CI/naukowych jawnie przypnij `snapshot` albo pełny SHA commita i użyj właściwej udokumentowanej recepty. Nie zamieniaj żądanego GPU na CPU. Testy lekkie i odrębne bramki runtime/nauki zachowują swoje recepty; sukces buildu nie zastępuje ich dowodów.

- Nowy worktree na tym samym hoście nie potrzebuje własnego `.env`: resolver ustala główny checkout przez Git i czyta jego plik. Instrukcja i `.env.example` są wersjonowane; wartości hosta pozostają lokalne. Dla nowego klona na innym hoście przed pierwszym buildem skonfiguruj `.env` głównego checkoutu według `.env.example`, zachowując istniejące ustawienia. Jeśli lokalizacja storage nie została określona, uzyskaj ją od użytkownika; nie kopiuj ścieżki z innego hosta ani nie traktuj fallbacku resolvera jako konfiguracji operatora.

- Fizyczną lokalizację storage hosta deklaruj przez `FULLMAG_PROJECT_STORAGE_ROOT` w lokalnym `.env` głównego checkoutu (szablon: `.env.example`). Worktree korzystają z tej samej konfiguracji przez resolver. Poza jawną decyzją hostową dotyczącą obrazów ext4 poniżej nie wpisuj stałych ścieżek Windows/Linux do instrukcji ani skilli i nie kopiuj całego `.env` do worktree. W Docker DEV rozwiązanemu storage wolno zawierać tylko sesje, wyniki, projekty, ustawienia, historię i wymagane rejestry użytkownika; dane buildu są w nazwanych wolumenach Docker/BuildKit. Jawne zmienne procesu, w tym mapowanie kontenera, mają pierwszeństwo i podlegają tej samej walidacji.

- W Linux/WSL każda symulacja ma własny `<stem>.py` i sąsiedni `<stem>.zarr` na ext4 hoście WSL. Skrypt,
  wyniki, PNG/PPTX, checkpointy i provenance potrzebne do interpretacji lub wznowienia muszą być na WSL albo w
  samowystarczalnym Zarr, nigdy jako jedyna kopia w Dockerze. Windows służy tylko dla raportowej kopii jawnie
  wybranej przez użytkownika.

- W Docker DEV `FULLMAG_SCRIPT_OUTPUT_DIRECTORY` w `.env` głównego checkoutu wskazuje istniejący podkatalog
  wybranego checkoutu i mapuje go jako RW `/opt/fullmag/script-output`; bind źródeł pozostaje RO. Zapis
  ogranicz do wybranego drzewa; nie montuj całego checkoutu RW.
  Przed każdym managed update porównaj żądane mounty z bieżącym Compose i zachowaj wcześniej zatwierdzony grant FULLMAG_SCRIPT_OUTPUT_DIRECTORY, także gdy był przekazywany tylko w środowisku procesu. Przed rozpoczęciem operacji Prepare sprawdź odczyt wszystkich przypiętych wejść w kontenerze; brak aliasu musi zatrzymać preflight przed zajęciem blokady.

- Build cache, staging i pakiety w wolumenach Docker mają być odtwarzalne. Istniejący root
  `BuildControl.volume` i ledger mogą zawierać unikalne rekordy control/owner/lock, więc nie traktuj całego
  wolumenu jako cache do usunięcia. Przed migracją lub usunięciem zinwentaryzuj i zachowaj/wyeksportuj
  wymagane rekordy, potwierdź dostępność danych i provenance potrzebnych do interpretacji/wznowienia na WSL
  lub w samowystarczalnym Zarr, brak aktywnych zadań, konsumentów, lease i referencji oraz receipt. Nie usuwaj
  aktywnego lock/ledger; receipt ani metadane nie uchylają blokad. To kontrakt, nie dowód runtime.

- Decyzja hostowa 24.10.2026: nowe pliki obrazów ext4 (backing images) twórz w `E:\git\storage` (widok WSL: `/mnt/e/git/storage`), zamiast w `storage/build-volumes` projektu. To lokalizacja plików obrazów, nie linuksowy mount ext4 ani zmiana `FULLMAG_PROJECT_STORAGE_ROOT` dla danych użytkownika. Docker DEV nadal przechowuje dane buildu w named volumes/BuildKit. Istniejące obrazy zachowaj; ich przeniesienie wymaga osobnego planu migracji z kontrolą właścicieli i mountów. Przed tworzeniem obrazu sprawdź obsługę tej lokalizacji przez właściwy launcher/resolver; sama zmiana instrukcji nie wdraża konfiguracji runtime, a brak obsługi oznacza `NOT VERIFIED` bez fallbacku do starej lokalizacji.

- Przed wyborem polecenia builda czytaj `justfile`. Docker dev używa recept grupy `just docker-dev-toolchain` i `just docker-dev`; natywne FEM/MFEM/CUDA/hypre/libCEED pozostają container-backed i używają właściwej zarządzanej recepty wyłącznie dla jawnych bramek release/naukowych. Hostowe `cargo`, `cmake`, bezpośrednie binaria i ręczny Docker nie są ścieżką kwalifikacji.
- Docker dev uruchamiaj z Windows PowerShell albo Linux/WSL przez silnik Docker Linux. **Zalecany jest checkout i worktree na ext4 w WSL** (np. `/home/<user>/git/fullmag`): bind mount przekazuje zdarzenia inotify, więc frontend nie odpytuje plików, a capture i Git nie przechodzą przez 9p. W profilu Linux/WSL nie montuj ścieżek Windows przez 9p/DrvFs, również jako montowań podrzędnych pod kontekstem buildu, źródłami lub bindami aplikacji. Checkout Windows z odpytywaniem drzewa źródeł jest obsługiwany w osobnej trasie PowerShell. Poradnik: [README, Quick guide](readme.md#quick-guide-working-with-the-containers-on-windows-and-wsl). WSL wymaga integracji Docker Desktop i lokalnego checkoutu/storage ext4, xfs albo btrfs; Windows zachowuje NTFS/ReFS. Profile sesji `linux-native-v1` oraz `windows-folder-v1` mają oddzielne dowody admission; nie zastępuj jednego drugim. Kontrakt rozszerzenia: [ADR 0064](docs/adr/0064-docker-development-linux-wsl-host.md). Dane użytkownika kieruj do kanonicznego `storage` projektu, a dane techniczne buildu do nazwanych wolumenów Docker/BuildKit. `FULLMAG_WINDOWS_*_ROOT` pozostaje wyłącznie zwalidowanym adapterem zgodności danych użytkownika i nie może tworzyć alternatywnych rootów ani miejsc zapisu buildu poza konfiguracją.
- Przed buildem, uruchomieniem lub porządkowaniem storage przeczytaj [reguły backendu i wykonania](.agents/instructions/backend.md), w tym dokładne ścieżki Linux/Windows. Linuxowy runner nigdy nie buduje bezpośrednio na CIFS. Prune jest domyślnie tylko dry-run przez `FULLMAG_RUNTIME_DRY_RUN=1`; usunięcie wymaga autoryzacji.
- Obowiązująca polityka worktree, profili buildów, `justfile`, cache, runów i sprzątania znajduje się w [Fullmag build-storage governance](docs/guides/fullmag-build-storage-governance.md). Resolver wyprowadza project root ze wspólnego katalogu Git głównego checkoutu; `storage` i `worktrees` są jego rodzeństwem. Przed utworzeniem worktree sprawdź rejestr i użyj istniejącej izolacji; bez automatycznego `fetch`/`pull`/bootstrapu.
- Każdy build/run z `justfile`, również ręczny, musi wykonać preflight ścieżek i zarejestrować stan końcowy przed zgłoszeniem zgodności. Instrukcje dokumentują kontrakt, lecz wrapper, preflight i sandbox są właściwą granicą techniczną; brak podpięcia danej recepty oznacz `NOT VERIFIED`.
- Dobierz testy do zmiany i wykonaj obowiązkowe bramki projektu. Dla błędu nietrywialnego zachowaj wykonywalny regression check. Dla zmiany tekstu lub formatowania stosuj adekwatny diff/parser/render check zamiast testu powtarzającego implementację.
- Odczytaj wynik i exit code. Ponawiaj lub rozszerzaj zielone testy tylko po istotnej zmianie, awarii albo nierozstrzygniętej obawie. Wynik pozostaje dowodem dla niezmienionych źródeł, wejść i warunków; nie trzeba uruchamiać go ponownie w każdej wiadomości.
- Rozdzielaj testy źródeł/kontraktów, managed runtime, browser/WebGL, walidację fizyki i kwalifikację wydania. Brakująca wymagana ścieżka to `NOT VERIFIED`. Testy lokalne, zbudowana siatka i wykryte GPU nie dowodzą wykonania ani parytetu.
- Zmiany viewportu wymagają dowodu z przeglądarki: widoczny canvas, niezagubiony kontekst WebGL i niezerowy drawing buffer. Zmiany mutacji Inspectora wymagają stabilności panelu i kontroli Object/Airbox opisanych w regułach frontendowych.

### Docker Compose — jedyna ścieżka codziennego developmentu

Decyzja użytkownika z 18.10.2026: dane **budowania** (zależności, cache,
staging, pakiety, konteksty, provenance, logi i receipty builda) mają pozostawać
w Docker named volumes / BuildKit, bez zapisu w hostowym `storage`. Sesje,
wyniki, projekty i ustawienia pozostają w skonfigurowanym storage hosta. Użyj
[fullmag-docker-build](.agents/skills/fullmag-docker-build/SKILL.md).
Codzienny DEV używa launchera `docker_volume_dev` i kontrolera
`docker_build_control`; sprawdzaj ich kod, mounty oraz konkretny receipt przed
kwalifikacją. Starszy hostowy receipt DEV nie jest ścieżką wznowienia; używaj
przypiętej próby i recept wolumenowych. Nie usuwaj starych cache w ramach
migracji. Sam opis recepty lub audyt mountów nie dowodzi kwalifikacji runtime,
release, CI ani nauki.

Obowiązuje grupa Docker Compose przypisana do wybranego checkoutu: `fullmag-master`
lub `fullmag-worktree-<worktree_id>`. Przed jakimkolwiek buildem ustal źródła i tę
grupę. Wszystkie buildy odbywają się w jej ramach; osobny kontener budujący poza
grupą, hostowy kompilator i dawny runner są niedozwolone. Nie uruchamiaj zastępczej
trasy, jeżeli launcher nie realizuje tego kontraktu — popraw właściwą receptę.

Grupy DEV mają być niezależne ([ADR 0067](docs/adr/0067-docker-dev-group-isolation.md)):
każda ma statyczny budżet `FULLMAG_DEV_*` i własny port. Nowa zmiana schematu lub
polityki stanu DEV jest lokalna dla jednej grupy albo wstecznie zgodna; żadna
migracja DEV nie zatrzymuje cudzych grup. Każda grupa DEV ma własny ledger
zasobów (`group-ledger-v1`, wolumen grupy pod `/host-ledger`), więc grupy z różnym
kodem mogą jednocześnie mieć działające API. Globalny `host-ledger-v1` służy już
tylko release, kwalifikacji i managed runtime; migracja jego polityki zatrzymuje
wyłącznie jego konsumentów, nie grupy DEV.

Topologię prywatnego storage Docker DEV określa [ADR 0076](docs/adr/0076-single-private-volume-per-dev-group.md): dokładnie jeden prywatny named volume na worktree/grupę Compose, używający istniejącej stabilnej nazwy `BuildControl.volume`. Nazwa zależy od tożsamości grupy, nie od toolchaina, profilu, dependency hash ani próby. Dotychczasowy root volume pozostaje rootem control/lock/namespace; nie wprowadzaj wymaganego `control/`. Backend/cache, frontend i group-ledger używają odpowiednio `private/backend`, `private/frontend` i `private/ledger`. Frontend dostaje tylko potrzebny subpath i nie montuje rootu control, backendu ani ledgeru. Shared Cargo/pnpm/package volumes i obrazy/BuildKit pozostają odrębnymi zasobami współdzielonymi. To jest aktualny kontrakt, nie dowód wdrożenia: zgodność Compose, launchera i runtime pozostaje **NOT VERIFIED** do czasu sprawdzenia źródeł, mountów i receiptów.
Retencję `.fullmag-build`, zachowanie cache-hit i nieudanego builda określa ADR 0076; historyczne limity prywatnego incremental nie są aktualną regułą zachowania compiler outputs.

Rozróżniaj dwa etapy: `just docker-dev-toolchain` buduje **obraz zależności**
przez `docker compose build` / BuildKit, przypięty do projektu tego checkoutu.
Nie kompiluje aplikacji i nie uruchamia trzeciej stałej usługi. Jego postęp jest
w wyjściu polecenia / Docker Desktop Builds, nie w logu `backend`. Następnie
`just docker-dev` uruchamia usługi; kompilacja **aplikacji backendowej** i jej
runtime odbywają się w tym samym stałym kontenerze `backend`. Zasoby techniczne
BuildKit i krótkie zarządzane probe nie są osobnymi backendami aplikacji.
Przed startem launcher może też przez BuildKit przygotować brakujący zgodny
obraz development-base/helper; nie zastępuje to buildu aplikacji w `backend`.
Nie uruchamiaj usługi `fem-gpu-toolchain` przez `compose up` jako backendu.

**Architektura CUDA w DEV.** Przed budowaniem kodu CUDA w Docker DEV ustal
compute capability GPU wybranego na hoście i użyj wyłącznie odpowiadającego
celu, np. `86-real`. Przekaż potwierdzony cel do CMake przez launcher i
zapisz go w receipcie buildu. Gdy kontener nie widzi sterownika (również w
profilu wykonawczym CPU), użyj zweryfikowanego wyniku z hosta albo zakończ
próbę przed kompilacją z komunikatem, jak podać potwierdzony cel. W DEV
wyklucz `all` oraz fallback do pełnej macierzy obrazu po błędzie wykrywania.
Macierz wielu architektur pozostaje częścią jawnie wybranej recepty wydania
lub kwalifikacji. Bieżący fallback launchera do macierzy obrazu wymaga
dostosowania do tej reguły.

Oba etapy muszą wskazywać ten sam checkout/projekt. Recepta
`docker-dev-toolchain` wybiera checkout z `repo_root` bieżącego `justfile`, nie
z późniejszego argumentu `docker-dev`. Dlatego przed oboma poleceniami przejdź
do wybranego worktree. Bez `just` przekaż ten checkout jako `--repo-root`
`bootstrap_docker_toolchain.py --direct-development`; nie podawaj `$main`,
jeżeli aplikacja ma korzystać z innego `$source`. Launcher bootstrapu sprawdza
wynikową nazwę projektu Compose i zapisuje ją w receipcie.

Grupa ma dokładnie dwie stałe usługi aplikacji:

- `backend` — sprawdzenie wejść i pakietu, kompilacja do publikacji zgodnie z
  ADR 0076 (może wymagać pełnego buildu), następnie API i native runtime FDM/FEM
  CPU/GPU w tym samym kontenerze;
- `frontend` — Next.js dev z HMR z tego samego checkoutu.

Kompilacja i start backendu są widoczne w jego logu Docker Desktop. Nie twórz
osobnego `backend-build` i nie przenoś dużego pakietu między kontenerami przez
storage hosta. Rola stałego backendu z buildem i runtime pozostaje zgodna z
ADR 0061; bieżącą topologię storage określa [ADR 0076](docs/adr/0076-single-private-volume-per-dev-group.md).

Na nowym hoście uruchom `python -B scripts/setup_docker.py` w PowerShell albo `python3 -B scripts/setup_docker.py` w Linux/WSL.
Kreator zapisuje wybrany `FULLMAG_PROJECT_STORAGE_ROOT`, checkout źródeł i port
frontendu do lokalnego `.env` głównego checkoutu; nie buduje, nie uruchamia i nie
usuwa kontenerów. Sprawdzenie bez zapisu: `python -B scripts/setup_docker.py --check`.

Zarejestrowany checkout jest readonly bind mountem obu usług. Backend sprawdza
zamontowane źródła i pakiet: przy zgodnym pakiecie używa go bez kompilacji,
w przeciwnym razie buduje pakiet do publikacji zgodnie z ADR 0076; zmiana źródeł
może wymagać pełnej kompilacji. Frontend reaguje przez HMR na zapis źródeł
wybranego checkoutu. Nie wymagaj od użytkownika osobnego odświeżania manifestu
ani hostowego polecenia builda. W trybie dev nie pakuj źródeł do ZIP/TAR i nie
wysyłaj archiwum do kontenera: oba serwisy korzystają z live bind mountu
wybranego checkoutu. Współdzielone cache zależności i pakiet current/rollback
zachowują własną retencję. Przed restartem zapisz projekt i zakończ symulację;
zatrzymanie zachowuje native drain, a niepotwierdzony owner wymaga recovery.
Przy zgodnym obrazie i mountach restart zachowuje container ID backendu oraz
działający frontend. Zmiana obrazu lub mountów może wymagać odtworzenia usługi.

Start po konfiguracji (recepty muszą spełniać powyższy kontrakt grupy):

```powershell
Set-Location "<absolutny-checkout-lub-worktree>"
just docker-dev-toolchain
just docker-dev "<absolutny-checkout-lub-worktree>" 3197
# Opcjonalnie: aktywny model z pliku w wybranym checkoutcie.
just docker-dev "<absolutny-checkout-lub-worktree>" 3197 "examples/fem_relax_gpu_smoke.py"
```

Bez `just`: `python -B <main>\scripts\docker_dev.py --repo-root <main> up --source-root <worktree> --port <port> [--script <script>]`.
Plik `.py` jest rozwiązywany względem wybranych źródeł, walidowany i hashowany.
`study.wait_for_solve(True)` publikuje model oczekujący na Compute; zwykły skrypt
uruchamia Solve automatycznie. Restart backendu nie oznacza ponownego Solve.

Frontend publikuje jeden jawnie wybrany, unikalny port loopback. Backend pozostaje
prywatny pod `backend:8081`. Sieć, ustawienia i `workspace.db` są odrębne per grupa;
sesje i wyniki pozostają w fizycznym storage hosta wybranego profilu. Nie resetuj ownera, nie
przejmuj obcej grupy i nie usuwaj cache, sesji ani wyników jako skutku restartu.

Profil dev (`backend-dev`, `live-shadow-v1`) jest odrębny od release/frozen.
Deklaracje bibliotek są w `docker/fem-gpu/Dockerfile`, `rust-toolchain.toml`,
manifestach Cargo i `Cargo.lock`, `packages/fullmag-py/pyproject.toml`,
`apps/control-room/package.json` oraz `pnpm-lock.yaml`; nie instaluj ich na hoście.
Instrukcja jest kontraktem, nie dowodem implementacji. Dopóki właściwa recepta
nie spełnia go i nie ma dowodu runtime, oznacz ją `NOT VERIFIED`.

Szczegóły: [Docker development architecture](docs/guides/docker-development-architecture.md) oraz
[budowanie, zapis danych i retencja](docs/guides/docker-build-storage-lifecycle.md).

## Sprzątanie danych po etapie deweloperskim

- Po publikacji pakietu, zakończeniu etapu (także błędem lub anulowaniem), zwykłym zatrzymaniu po drain oraz domknięciu zadania uzgodnij ostatni receipt i wykonaj kwalifikowaną retencję. Dla sprzątania etapu użyj skilla `fullmag-build-stage-cleanup`; jeżeli nie jest dostępny, zastosuj build-storage governance. Zakończonej retencji nie zastępuje preview ani plan. Jeżeli dostępna ścieżka nie obsługuje danego stanu, oznacz cleanup jako `blocked`, wypisz dokładne pozostałe cele i następny krok; nie omijaj blokad.
- Najpierw kwalifikuj zakończone `execution`, następnie zbędny staging i kopie źródeł, a potem zastąpione pakiety runtime. Przestarzałość oznacza wykazaną zbędność: sam wiek, rozmiar lub nowszy commit nie wystarczają. Zachowaj current + jeden zweryfikowany rollback, cache współdzielonych zależności i dane referencjonowane przez wyniki, projekty lub sesje; prywatne compiler outputs podlegają ADR 0076.
- Przed wykonaniem autoryzowanego planu ponownie sprawdź stan jobów, aktywne procesy, kontenery, mounty, lease oraz dokładne cele w rozwiązanym storage. Zachowaj wyniki, logi, receipty, manifesty i provenance. Nie rozszerzaj zgody na inne katalogi ani nie używaj globalnego prune.
- Dla zachowywanej grupy Docker utrzymuj zweryfikowany pakiet current i jeden bezpośredni rollback; usuń starsze, kwalifikowane generacje. Po scaleniu i drain nieużywanej grupy wykonaj kwalifikowane wycofanie jej prywatnych namespace backend build/package i frontend przez `worktree-finish`; niezależnie potwierdź pokrycie wszystkich identity i brak konsumentów/referencji. Współdzielonych zależności, danych użytkownika, sesji/wyników, control, provenance ani aktywnych pinów nie obejmuje sprzątanie grupy.
- Inwentaryzuj jednocześnie źródło/storage root, worktree i historyczne tożsamości projektu Compose oraz etykiety wolumenów. Pusty receipt nie potwierdza kompletności, jeżeli niezależny inventory nadal pokazuje należące do grupy bajty. Raportuj pomiar przed/po na filesystemie Docker i na C: osobno; `docker system df` jest osobną księgowością logiczną. Szczegółowy kontrakt: [retencja Docker build storage](docs/guides/shared-build-storage.md).
- W checkpointcie etapu zapisz decyzję dla każdego kandydata, dowód zbędności, zachowywane dane, plan i receipt. Dla pozostawionych danych podaj warunek ponownej oceny. Zapis skilla ani opis automatyki nie dowodzi jej wdrożenia lub wykonania.

### Współdzielony cache DEV

Współdzielone, project-scoped wolumeny `fullmag-shared-*` nadal przechowują
pakiety, Cargo registry/git i store pnpm. Zasady oraz utrzymanie:
[shared build storage](docs/guides/shared-build-storage.md). Prywatne cache,
control i ledger podlegają jednemu stabilnemu volume z ADR 0076. Automatyczną
retencję po gotowości API potwierdzaj dla konkretnej wersji launchera i receiptu;
sam kontrakt nie dowodzi jej działania. `docker restart` nie aktualizuje obrazu ani konfiguracji. Starsze worktree migruj aktualnym
launcherem przez przypiętą parę `--helper-source-root`/`--helper-source-commit`;
nie nadpisuj ich źródeł aplikacji. Migracja jest pojedyncza dla zatrzymanej i
drained grupy; stare wolumeny zostają do archiwizacji i kontroli referencji.
Przed każdym recreate ponów kontrolę aktywności i receipts. Działające grupy
innych wątków odłóż do ich naturalnego zatrzymania; brak drain lub osierocony
lease wymaga właściwego recovery, bez kasowania markerów i powtarzania Solve.
Cargo target/CMake, node_modules i `.next` pozostają prywatne w subpaths tej
grupy. Przy cleanupie pojedynczego zadania nie usuwaj całego `fullmag-shared-*`;
prywatny package jest subpath `groups/<unit_key>`. `just docker-dev-maintain-cache
<attempt> <config_sha256> <source_root>` wykonuj wyłącznie z aktualnymi pinami
i kontrolą odbiorców; nieznany konsument lub aktywna publikacja wymaga
zachowania danych. Runtime nowej topologii pozostaje **NOT VERIFIED**.
Prywatne compiler outputs i postpublication cleanup podlegają ADR 0076; ten kontrakt nie potwierdza jeszcze ich działania w runtime.

## Szczegółowe reguły — ładuj według zakresu

Poniższe pliki są wiążącym rozwinięciem tego AGENTS.md. Przed zmianą lub oceną danego obszaru przeczytaj właściwe sekcje; nie ładuj całego zestawu dla każdego zadania. Ścieżki kodu zapisane w backtickach są względem repozytorium.

| Zakres zadania | Reguły do odczytu |
|---|---|
| Architektura, publiczny Python/IR, runtime, planowanie, cross-layer refaktor, kryteria ukończenia | [Kontrakty aplikacji](.agents/instructions/contracts.md) — sekcje właściwe dla zmiany |
| Backend, FEM/FDM, siatka, relaksacja, integratory, eigensolve, build, launcher, storage | [Backend i wykonanie](.agents/instructions/backend.md) |
| `apps/control-room`, API v2, resource hooks, workspace, Inspector, wykresy, viewport, wygląd i ruch UI | [Frontend i API](.agents/instructions/frontend.md) oraz makieta `docs/design/inspector-redesign/` |
| Fizyka, metody numeryczne, dokumentacja naukowa, publiczne przykłady i referencje | [Publikacje i przykłady](.agents/instructions/scientific.md) oraz właściwy skill domenowy |

W `.agents/skills` wybierz skill pasujący do konkretnej czynności. Dla backendów używaj `backend-golden-masterplan`, dla obecnego FEM również `fem-native-backend-architecture`; dla API/workspace `resource-first-api-check` i tylko właściwe `frontend-v2-*`; dla Python/IR odpowiednio `python-api-class` i `problem-ir-design`.

## Kontekst, delegacja i review

- Czytaj skill wskazany przez użytkownika lub istotny dla zadania. Nie ładuj go ponownie bez zmiany treści ani równocześnie z jego duplikatem pluginowym. Referencje w skillu ładuj, gdy konkretny krok ich potrzebuje; nie uruchamiaj łańcucha wszystkich workflow.
- Jeśli skill rzeczywiście powoduje zatrzymanie lub dodatkowe pytanie, wskaż dokładny plik i regułę oraz wyjaśnij ich zastosowanie. Nie interpretuj sugestii jako dodatkowego wymogu zatwierdzenia.
- Preferuj `rg`, ograniczone odczyty i wspólne wykonanie niezależnych wyszukiwań. Zachowuj pełny istotny błąd, ale nie drukuj całych katalogów, sekretów i niepowiązanych logów. Narzędzia dostępne w sesji są źródłem prawdy o możliwościach hosta.
- Deleguj istotne, niezależne podzadanie, gdy host pozwala i podział oszczędza czas lub poprawia jakość. Nie twórz agentów dla formalności. Przekaż zakres, ograniczenia, pliki i wymagane dowody; koordynuj wspólne zapisy, staging i zasoby builda. Zachowaj ustawienia modeli użytkownika.
- Długą pracę kontynuuj z krótkiego checkpointu: cel, decyzje, zakończone kroki, dowody i pozostałe zadania. Nie powtarzaj ukończonej pracy po kompakcji.
- Dla review, PR, commit description i odpowiedzi na review używaj `google-eng-review-practices`. Sprawdź poprawność, zakres, kontrakty i dowody. Rozmiar pliku jest sygnałem do review, nie automatycznym nakazem podziału.


## Project Learnings

- Przed importem `.fms` sprawdź manifest: `manifest/project.json` wymaga publicznego `projects/open`, a `manifest/session.json` ścieżki importu sesji; rozszerzenie pliku nie rozstrzyga formatu. Otwarcie projektu nie oznacza uruchomienia sesji ani Solve.
- Decyzja użytkownika 11.11.2026: przy problemach buildu lub uruchomienia używaj standardowej przebudowy Fullmaga w grupie Docker według skilla i AGENTS.md; nie rozwijaj kolejnych procedur recovery w tym zadaniu. Priorytetem są poprawność fizyki, odtworzenie publikacji i optymalizacja obliczeń. Przebudowa zachowuje wyniki i nie upoważnia do kasowania danych ani obchodzenia istniejących zabezpieczeń.
- W zadaniu anten najpierw zakwalifikuj V/J/H źródła i pole w obszarze próbki (E3–E5); do tego odbioru odłóż LLG, wzbudzanie fal i dalsze kontrole solvera magnetycznego. Punktowa zgodność H dla tego samego prądu nie zastępuje zbieżności i kwalifikacji źródła.
