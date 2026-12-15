# MicroLab w HOME Fullmaga

## Instrukcja dla użytkownika

1. Otwórz **Home → Settings → Integrations** w głównym oknie Fullmaga.
   Włącz **Enable MicroLab**. Poniżej przełącznika pojawi się logowanie.
2. Wybierz [Generate token in MicroLab](https://amucontainers.orion.zfns.eu.org/dashboard/settings/cli-tokens).
   Zaloguj się do MicroLabu i utwórz osobny token CLI dla Fullmaga.
3. Wklej token w pole **MicroLab CLI token** i wybierz **Sign in**.
   Po sprawdzeniu konta zobaczysz nazwę użytkownika i czas wygaśnięcia w swojej strefie czasowej.
4. **Check access** ponownie sprawdza konto. Kiedy serwer nie odpowiada,
   panel oznacza dostęp jako niepotwierdzony i pozwala ponowić próbę lub się wylogować.
5. Przejdź do **Home → MicroLab** po lewej stronie. **Refresh** ponawia odczyt
   aktywnych sesji i zadań. Gdy widzisz panel, lista odświeża się co 15 sekund
   oraz po powrocie do karty. Otwarcie formularza nie dubluje odświeżania.
6. **Sign out** w Settings usuwa bieżące powiązanie w Fullmagu. Pozostałe logowania, obliczenia
   i sam token CLI pozostają bez zmian. Token można unieważnić w ustawieniach MicroLabu.
   Jeżeli token trafił do rozmowy, logu lub zrzutu ekranu, unieważnij go i utwórz nowy.

## Zapamiętanie konta w lokalnych buildach Windows i WSL

Logowanie z pola w aplikacji działa w bieżącym API. Żeby nowe lokalne buildy
korzystały ze wspólnego tokenu, uruchom w katalogu działającego Fullmaga
`just microlab-login`. Wklej nowy token do ukrytego monitu terminala.
Polecenie weryfikuje go przez API tego checkoutu. Po powodzeniu włącz moduł
w ustawieniach i odśwież okno. Na kolejnym porcie wystarczy włączenie modułu.
Korzystaj z tej opcji wyłącznie na prywatnym komputerze i z zaufanymi źródłami.

Windows PowerShell używa DPAPI w zakresie `CurrentUser`. Plik
`%LOCALAPPDATA%\Fullmag\MicroLab\cli-token-v1.dpapi` jest wspólny dla sesji
Windows i WSL uruchomionych z tego samego konta Windows. Procesy działające
z jego uprawnieniami mogą odszyfrować plik. WSL wymaga obsługi programów Windows.
Przy braku DPAPI pozostaje formularz w aplikacji.

Po zapamiętaniu konta uruchomienie lokalnego interfejsu przez `just docker-dev`
próbuje zalogować nowy backend, także przed otwarciem przeglądarki. Uruchomienie
w trybie headless pomija logowanie na komputerze.
Launcher sprawdza lokalny endpoint Dockera oraz tożsamość zarejestrowanej
grupy i jej uruchomionych usług. Podaje token przez standardowe wejście
procesu wewnątrz backendu. Kod każdego uruchamianego checkoutu otrzymuje
dostęp do tokenu. Token nie trafia do argumentów, zmiennych środowiska,
konfiguracji Compose ani wolumenu. Backend zachowuje JWT w pamięci, a w
prywatnym dla kontenera `/dev/shm` pozostają tylko numer portu i identyfikator
sesji. Po uruchomieniu modułu klient z tego samego lokalnego adresu i portu
może wznowić logowanie, jeśli MicroLab potwierdzi ważność konta. Przy zmianie
konta Fullmag odrzuca zapisane karty poprzedniej osoby.

**Sign out** usuwa bieżące logowanie w tym backendzie, także dla okien
używających jego identyfikatora. Odświeżenie nie loguje ponownie. Wygaśnięcie
dostępu wymaga zalogowania. Nowy backend może ponownie użyć zapamiętanego
tokenu. Żeby to wyłączyć, uruchom `just microlab-forget` i wyloguj się
w już działających instancjach. Unieważnienie tokenu CLI w MicroLabie
to oddzielna operacja.

## Uruchamianie i wznawianie Remote

1. Po włączeniu modułu wybierz **Remote** w Home lub **+ Remote** na pasku kart.
   Możesz zalogować się także w tym oknie. Przycisk **Connect to an existing server**
   prowadzi do formularza bezpośredniego połączenia.
2. Wybierz **Remote session**, projekt z dostępnym katalogiem scratch i partycję.
   **Standard CPU** oraz **Proxima CPU** używają obrazu CPU. **Proxima · 1 × H100**
   wymaga GPU. MicroLab zwraca dostępne partycje wraz z listą projektów.
   Wpisz fragment nazwy, np. `lodz` dla Łodzi. Strzałki zmieniają zaznaczenie,
   Enter zatwierdza projekt, a Escape zamyka listę.
3. Podaj nazwę, liczbę CPU, RAM i limit czasu. **PCSS only** zachowuje wyniki
   w `workspace/scratch/fullmag_scratch`. **PCSS + local folder…** dodatkowo kopiuje
   gotowe wyniki do wskazanego katalogu. Po ponownym otwarciu programu wskaż go
   ponownie, żeby wznowić kopiowanie. Dane na PCSS pozostają na miejscu.
4. Kliknij **Queue Remote session** raz. W oknie oczekiwania widzisz,
   czy zadanie jest w kolejce, startuje, czy czeka na połączenie. Możesz zamknąć
   formularz i wrócić przez **View status**. Kiedy Slurm
   przydzieli zasoby, a MicroLab przygotuje połączenie, Fullmag otworzy kartę.
   Możesz utworzyć model lub otworzyć model, który już działa w tej sesji.
5. Zamknięcie okna pozostawia zadanie na PCSS. W tym samym profilu na tym samym
   komputerze i pod tym samym adresem lokalnego Fullmaga aplikacja ponownie
   sprawdzi konto, wróci do oczekiwania albo otworzy ostatni model. Wznowienie
   używa dotychczasowego zadania, bez ponownego zlecenia i bez tworzenia modelu.
   Dostęp wymaga ważnego logowania. Po restarcie API potrzebne jest także
   zapamiętane logowanie na tym komputerze i zgodność identyfikatora konta.
6. **Disconnect** lub zamknięcie samej karty usuwa ją z listy do wznowienia.
   Aby wrócić, otwórz **Remote** i wybierz istniejące zadanie. Zatrzymanie
   zasobów przed limitem czasu wymaga zakończenia zadania w MicroLabie.
   **Sign out**, wygaśnięcie dostępu i wyłączenie modułu usuwają lokalne
   powiązanie. Przy kolejnym wejściu zaloguj się ponownie.

**Headless tasks** kolejkuje od 1 do 100 ścieżek do skryptów Python względem
`workspace/scratch/fullmag_scratch`. Zadania kończą się po wykonaniu skryptów.
**WebUI on PCSS** otwiera formularz MicroLabu z szablonem Fullmaga. W tej sesji
przeglądarka korzysta z interfejsu uruchomionego na PCSS.

## Widoczność w aplikacji

Moduł jest domyślnie wyłączony. Widać wtedy tylko przełącznik w ustawieniach.
Włączenie dodaje zakładkę w HOME oraz polecenie **Start: MicroLab** do palety
ekranu startowego. Przed zalogowaniem zakładka prowadzi do Settings. Wyłączenie
podczas przeglądania zakładki powoduje powrót do Overview.

Przy ręcznym połączeniu z działającym API użyj poświadczeń Fullmaga.
Token CLI służy wyłącznie do logowania w panelu konta MicroLab. Operacje
na modelach przez `/v2/sessions` dotyczą przydzielonego już serwera.

Przeglądarka przechowuje wybór dla swojego profilu i adresu Fullmaga. Karty pod
tym samym adresem synchronizują go przez zdarzenia `storage`. Wyłączenie usuwa
flagę `fullmag.modules.microlab.enabled.v1` z `localStorage`. Formularz zapamiętuje
osobno dla każdego konta i trybu ostatnie poprawne parametry pod kluczem
`fullmag.microlab.launch.v1.<user_id>.<mode>`. Są to numer projektu, partycja,
CPU, RAM i limit czasu. Przy otwarciu ponownie sprawdza projekt i partycję
w aktualnym katalogu. Reset usuwa preferencje danego trybu. Ścieżki, treści
skryptów, nazwy zadań i poświadczenia pozostają poza tym wpisem. Gdy przeglądarka blokuje magazyn, wybór działa w bieżącym
oknie. Ustawienie dotyczy widoczności funkcji. Dostęp do danych konta nadal
wymaga logowania i sprawdzenia uprawnień przez MicroLab.

Po wyłączeniu Fullmag natychmiast usuwa lokalne powiązanie z kontem i próbuje
usunąć powiązanie w swoim API. Odpowiedź na wcześniejsze logowanie lub
sprawdzanie dostępu nie może go odtworzyć. Zapisane połączenia typu MicroLab
są ukryte. Po ich ponownym pokazaniu użytkownik sam wybiera połączenie.
Bezpośrednie połączenia HTTP i HTTPS pozostają dostępne. Wyłączenie modułu
nie kończy prac na PCSS ani nie unieważnia tokenu CLI w MicroLabie.

## Dostęp do kolejki

Control Room wywołuje `POST /v2/platform/microlab/queue` przez lokalne API.
Operacja `catalog` zwraca projekty, partycje i zadania Remote. `enqueue` przekazuje
identyfikator żądania, który pozostaje taki sam przy ponowieniu niezmienionego
zgłoszenia z formularza po niejednoznacznym błędzie. Po utracie odpowiedzi
sprawdź listę istniejących zadań przed utworzeniem nowego zgłoszenia.
`connect` pobiera nowy dostęp po potwierdzeniu tożsamości i gotowości tunelu.
Brak zadania w katalogu podczas wznowienia lub stan końcowy usuwa wpis do
wznowienia. Błąd sieci podczas oczekiwania nie powoduje kolejnego `enqueue`.

Logowanie CLI korzysta z istniejącego
mechanizmu MicroLabu. Fullmag odrzuca nieaktywne konta i wymaganą, niedokończoną
konfigurację 2FA. Ta ścieżka nie daje dowodu świeżego potwierdzenia drugiego
składnika i nie zawęża uprawnień JWT po stronie MicroLabu.
Logowanie przez przeglądarkę z dodatkowym 2FA i ograniczonym tokenem wymaga
odrębnego kontraktu po stronie MicroLabu.

## Widoki aktywności w HOME

Po otwarciu MicroLaba widać **Queue**. Liczniki dotyczą własnych zadań
Fullmaga. Wpisz nazwę, numer Slurm lub nazwę projektu i zawęź listę filtrem
stanu, np. **Queued**. To samo zlecenie Remote może wystąpić w katalogu
połączeń i wśród zadań. Po połączeniu danych jest liczone jeden raz.

| Lista | Znaczenie i źródło |
| --- | --- |
| **Remote Sessions** | Aktywne kontenery z interfejsem Fullmaga. Przydział zasobów Slurm może obsługiwać wiele sesji modeli. Podgląd pokazuje nazwę, stan, projekt, numer zadania, partycję, zasoby i limit czasu. |
| **Remote Tasks** | Zlecenia pojedynczych obliczeń z interfejsem (**With UI**) lub bez niego (**Headless**). Oba rodzaje kończą się po obliczeniach. Podgląd pokazuje także dostępny postęp. |
| **Queue** | Wspólna lista wszystkich aktywnych sesji i zadań Fullmaga tego użytkownika, w tym oczekujących na przydział. |

Control Room odczytuje [zasób aktywności](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab.workspace.openapi.json)
przez `GET /v2/platform/microlab/workspace` z nagłówkiem `x-fullmag-microlab-session`.
Fullmag sprawdza zalogowaną tożsamość w `auth/me` i filtruje `owner_id`. Do UI
przekazuje wyłącznie pola widoku w `sessions`, `tasks` i informację `tasks_available`.
Dane aplikacji, takie jak skrypty Slurm, parametry Pythona, ścieżki robocze i dane
tuneli, zostają poza odpowiedzią.

- Dla `GET /api/v1/jobs/` obowiązuje filtr aktywnych rekordów i dokładna wartość
  `template_name=fullmag.template`. Sama nazwa kontenera nie wystarcza.
- Gdy `GET /api/v1/tasks/` zwraca prawidłową pierwszą stronę z `total=0`
  i pustą listą, Fullmag pokazuje zero aktywnych zadań. Przy niepustej kolejce
  wymaga jawnych oznaczeń aplikacji i trybu dla zadań właściciela.
  Przy niepotwierdzonych oznaczeniach lub błędzie pobierania Fullmag zwraca
  `tasks_available=false` i nadal pokazuje dostępne sesje. Lista zadań Remote
  pochodzi z osobnej operacji `catalog` i pozwala wrócić do istniejącego zadania.

## Przepływ i czas życia poświadczeń

Control Room wywołuje zasób [API Fullmaga](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab.openapi.json)
pod ścieżką `/v2/platform/microlab/session`. Wszystkie operacje zachowują
istniejące uwierzytelnienie API Fullmaga. Token CLI nie zastępuje wartości
`FULLMAG_API_AUTH_TOKEN`.

| Metoda | Co przekazuje klient | Co robi Fullmag |
| --- | --- | --- |
| `POST` | Obiekt JSON z jedynym polem `cli_token` | Wysyła token do `POST /api/v1/auth/cli-login`, następnie weryfikuje JWT przez `GET /api/v1/auth/me`. Zwraca `user_id`, `username`, `expires_at_ms` i losowy `session_handle`. |
| `POST` | `{"device_login":true}` wyłącznie z lokalnego interfejsu DEV | Sprawdza przydzielony port, pochodzenie żądania i dostęp przez `auth/me`. Bez ważnego powiązania zwraca `204`. |
| `GET` | Nagłówek `x-fullmag-microlab-session` z identyfikatorem logowania | Ponownie wywołuje `auth/me`, sprawdza tożsamość oraz stan konta i zwraca dane konta bez identyfikatora logowania. |
| `DELETE` | Ten sam nagłówek | Usuwa tylko wskazany wpis. Powtórzenie z poprawnie sformatowanym identyfikatorem zwraca `signed_out: true`. |

Backend łączy się bezpośrednio przez HTTPS z `amucontainers.orion.zfns.eu.org`,
z wyłączonymi przekierowaniami i automatycznym proxy. Ten host musi być osiągalny
z procesu API Fullmaga. Klient wysyła token jedynie do własnego API na adresie
pętli zwrotnej lub pod tym samym adresem HTTPS co aplikacja. Pole jest czyszczone
przy wysłaniu. Wyłącz z logów ciała żądań i odpowiedzi oraz nagłówki
uwierzytelniania. JWT pozostaje w pamięci lokalnego API. Token CLI, JWT i tokeny
pracowników MicroLabu nie trafiają do zapisu wznowienia ani do Web Storage.

Dla otwartych lub oczekujących kart Remote lokalny klient zapisuje w IndexedDB
wyłącznie poufny identyfikator logowania, identyfikator użytkownika, termin
wygaśnięcia i pary identyfikatorów zadania i modelu. Rekord jest szyfrowany
AES-GCM z nieeksportowalnym kluczem Web Crypto przechowywanym w tym profilu.
Skrypt uruchomiony pod tym samym adresem może użyć klucza. Korzystaj z zaufanego
profilu i wyloguj się na współdzielonym komputerze. Przy braku obsługi zapisu
wróć do działającego zadania ręcznie. Kopiowanie do lokalnego katalogu wymaga
osobnej zgody przeglądarki.

Każde logowanie
ma osobny identyfikator. Restart API unieważnia te powiązania. Wdrożenie z wieloma
procesami musi kierować żądania jednej sesji do tej samej instancji. Utrata karty
lub nieudane wylogowanie może pozostawić wpis w API do wygaśnięcia. Serwer odrzuca
wygasłe wpisy przy odczycie i usuwa je także podczas okresowego sprzątania.
Limit wynosi 512 równoczesnych wpisów na router.

## Weryfikacja integracji

- Przy wyłączonym module sprawdź HOME, paletę poleceń, Remote backend oraz
  listę połączeń. Włączenie ma odsłonić zakładkę. Bez zapamiętanego
  logowania lokalna próba wznowienia ma zwrócić `204` bez wywołania MicroLabu. Wyłącz moduł z innej karty
  podczas odczytu. Sprawdź powrót do Overview i odrzucenie spóźnionej odpowiedzi.
- W środowisku testowym użyj wydzielonego konta i osobnego, odwoływalnego tokenu.
  Porównaj nazwę konta po zalogowaniu z profilem MicroLabu.
- Sprawdź odrzucenie błędnego tokenu i komunikat o wymaganym skonfigurowaniu 2FA.
  Odpowiedź i diagnostyka nie powinny zawierać poświadczeń.
- Otwórz dwie karty. Wyloguj jedną podczas sprawdzania dostępu. Spóźniona
  odpowiedź nie powinna przywrócić logowania. Druga karta powinna nadal działać.
- Zamknij okno podczas oczekiwania oraz po otwarciu modelu. Porównaj numer
  Slurm, identyfikator modelu, ponowne połączenie WebSocket oraz widoczność
  i rozmiar bufora WebGL. Sprawdź, że ponowne wejście nie wysyła `enqueue`
  ani `POST /v2/sessions`. Powtórz po odłączeniu karty i po cofnięciu dostępu.
- Po zakończeniu testów wyloguj obie karty i odwołaj token testowy w MicroLabie.
