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
   aktywnych sesji i zadań. Dane odświeżają się też przy ponownym pokazaniu karty.
6. **Sign out** w Settings usuwa bieżące powiązanie w Fullmagu. Pozostałe logowania, obliczenia
   i sam token CLI pozostają bez zmian. Token można unieważnić w ustawieniach MicroLabu.
   Jeżeli token trafił do rozmowy, logu lub zrzutu ekranu, unieważnij go i utwórz nowy.

Logowanie obowiązuje w bieżącym oknie. Przejście do innej sekcji HOME zachowuje
sesję tego klienta. Odświeżenie strony lub ponowne otwarcie programu wymaga
powtórzenia logowania. W oknie z ręcznie wybranym zdalnym backendem Fullmaga
formularz jest niedostępny.

## Widoczność w aplikacji

Moduł jest domyślnie wyłączony. Widać wtedy tylko przełącznik w ustawieniach.
Włączenie dodaje zakładkę w HOME oraz polecenie **Start: MicroLab** do palety
ekranu startowego. Przed zalogowaniem zakładka prowadzi do Settings. Wyłączenie
podczas przeglądania zakładki powoduje powrót do Overview.

Opcja MicroLab w oknie **Remote backend**
służy do ręcznego połączenia z już działającym API Fullmaga. W tym oknie używa
się poświadczeń API Fullmaga. Token CLI MicroLabu wkleja się wyłącznie w Settings.
Tworzenie i zamykanie modelu w takim połączeniu przez `/v2/sessions` dotyczy
istniejącej instancji Fullmaga i nie zamawia ani nie zwalnia kontenera w Slurm.

Przeglądarka przechowuje wybór dla swojego profilu i adresu Fullmaga. Karty pod
tym samym adresem synchronizują go przez zdarzenia `storage`. Jedynym zapisem
modułu w `localStorage` jest `fullmag.modules.microlab.enabled.v1=true`. Wyłączenie
usuwa tę wartość. Gdy przeglądarka blokuje magazyn, wybór działa w bieżącym
oknie. Ustawienie dotyczy widoczności funkcji. Dostęp do danych konta nadal
wymaga logowania i sprawdzenia uprawnień przez MicroLab.

Po wyłączeniu Fullmag natychmiast usuwa lokalne powiązanie z kontem i próbuje
usunąć powiązanie w swoim API. Odpowiedź na wcześniejsze logowanie lub
sprawdzanie dostępu nie może go odtworzyć. Zapisane połączenia typu MicroLab
są ukryte. Po ich ponownym pokazaniu użytkownik sam wybiera połączenie.
Bezpośrednie połączenia HTTP i HTTPS pozostają dostępne. Wyłączenie modułu
nie kończy prac na PCSS ani nie unieważnia tokenu CLI w MicroLabie.

## Granice tego etapu

Podgląd obejmuje wyłącznie rekordy zalogowanego użytkownika. Nie ma przycisku,
formularza ani zasobu API do tworzenia lub zatrzymywania kontenerów i zadań.
W MicroLabie brakuje jeszcze szablonu wykonawczego Fullmaga. Żadne z tych
działań nie wywołuje `sbatch`.

Logowanie CLI korzysta z istniejącego
mechanizmu MicroLabu. Fullmag odrzuca nieaktywne konta i wymaganą, niedokończoną
konfigurację 2FA. Ta ścieżka nie daje dowodu świeżego potwierdzenia drugiego
składnika i nie zawęża uprawnień JWT po stronie MicroLabu.
Logowanie przez przeglądarkę z dodatkowym 2FA i ograniczonym tokenem wymaga
odrębnego kontraktu po stronie MicroLabu.

## Co oznaczają obie listy

| Lista | Znaczenie i źródło |
| --- | --- |
| **Interactive sessions** | Aktywne kontenery z interfejsem Fullmaga. Przydział zasobów Slurm może obsługiwać wiele sesji modeli. Podgląd pokazuje nazwę, stan, projekt, numer zadania, partycję, zasoby i limit czasu. |
| **Tasks** | Zlecenia pojedynczych obliczeń z interfejsem (**With UI**) lub bez niego (**Headless**). Oba rodzaje kończą się po obliczeniach. Podgląd pokazuje także dostępny postęp. |

Control Room odczytuje [zasób aktywności](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab.workspace.openapi.json)
przez `GET /v2/platform/microlab/workspace` z nagłówkiem `x-fullmag-microlab-session`.
Fullmag sprawdza zalogowaną tożsamość w `auth/me` i filtruje `owner_id`. Do UI
przekazuje wyłącznie pola widoku w `sessions`, `tasks` i informację `tasks_available`.
Dane aplikacji, takie jak skrypty Slurm, parametry Pythona, ścieżki robocze i dane
tuneli, zostają poza odpowiedzią.

- Dla `GET /api/v1/jobs/` obowiązuje filtr aktywnych rekordów i dokładna wartość
  `template_name=fullmag.template`. To proponowana nazwa przyszłego szablonu.
  Trzeba ją uzgodnić przed uruchomieniem pierwszych sesji produkcyjnych. Na liście
  nie pojawią się ogólne kontenery MicroLabu nazwane przez użytkownika „Fullmag”.
- Dla `GET /api/v1/tasks/` proponowany kontrakt wymaga oznaczeń serwera wprost
  w rekordzie zadania, `application=fullmag` i `mode=headless` albo `mode=ui`.
  Nazwa zadania i parametry podane przez użytkownika nie identyfikują aplikacji.
  Obecny lokalny schemat MicroLabu nie wystawia tych oznaczeń. Przy braku
  potwierdzenia obsługi Fullmag pokazuje komunikat o niedostępności danych
  (`tasks_available=false`). Liczba zero jest zarezerwowana dla potwierdzonego
  odczytu bez pasujących zadań.
- Pełną integrację trzeba potwierdzić na koncie testowym po udostępnieniu tych
  oznaczeń. Obecne testy dodatnie używają odpowiedzi testowych.

## Przepływ i czas życia poświadczeń

Control Room wywołuje zasób [API Fullmaga](../../crates/fullmag-api/src/router_v2/handlers/platform/microlab.openapi.json)
pod ścieżką `/v2/platform/microlab/session`. Wszystkie operacje zachowują
istniejące uwierzytelnienie API Fullmaga. Token CLI nie zastępuje wartości
`FULLMAG_API_AUTH_TOKEN`.

| Metoda | Co przekazuje klient | Co robi Fullmag |
| --- | --- | --- |
| `POST` | Obiekt JSON z jedynym polem `cli_token` | Wysyła token do `POST /api/v1/auth/cli-login`, następnie weryfikuje JWT przez `GET /api/v1/auth/me`. Zwraca `user_id`, `username`, `expires_at_ms` i losowy `session_handle`. |
| `GET` | Nagłówek `x-fullmag-microlab-session` z identyfikatorem logowania | Ponownie wywołuje `auth/me`, sprawdza tożsamość oraz stan konta i zwraca dane konta bez identyfikatora logowania. |
| `DELETE` | Ten sam nagłówek | Usuwa tylko wskazany wpis. Powtórzenie z poprawnie sformatowanym identyfikatorem zwraca `signed_out: true`. |

Backend łączy się bezpośrednio przez HTTPS z `amucontainers.orion.zfns.eu.org`,
z wyłączonymi przekierowaniami i automatycznym proxy. Ten host musi być osiągalny
z procesu API Fullmaga. Klient wysyła token jedynie do własnego API na adresie
pętli zwrotnej lub pod tym samym adresem HTTPS co aplikacja. Pole jest czyszczone
przy wysłaniu. Kod aplikacji nie zapisuje poświadczeń w ustawieniach, magazynach
przeglądarki, URL ani pamięci podręcznej zasobów. Pośredniczące serwery HTTP
powinny wykluczać z logów ciała żądań i odpowiedzi oraz nagłówki uwierzytelniania.

Otrzymany JWT pozostaje w pamięci instancji API. Klient przechowuje wyłącznie
dane konta i poufny identyfikator logowania w pamięci klienta. Każde logowanie
ma osobny identyfikator. Restart API unieważnia te powiązania. Wdrożenie z wieloma
procesami musi kierować żądania jednej sesji do tej samej instancji. Utrata karty
lub nieudane wylogowanie może pozostawić wpis w API do wygaśnięcia. Serwer odrzuca
wygasłe wpisy przy odczycie i usuwa je także podczas okresowego sprzątania.
Limit wynosi 512 równoczesnych wpisów na router.

## Weryfikacja integracji

- Przy wyłączonym module sprawdź HOME, paletę poleceń, Remote backend oraz
  listę połączeń. Włączenie ma odsłonić zakładkę, a sama aktywacja nie powinna
  powodować logowania ani pobierania danych. Wyłącz moduł z innej karty
  podczas odczytu. Sprawdź powrót do Overview i odrzucenie spóźnionej odpowiedzi.
- W środowisku testowym użyj wydzielonego konta i osobnego, odwoływalnego tokenu.
  Porównaj nazwę konta po zalogowaniu z profilem MicroLabu.
- Sprawdź odrzucenie błędnego tokenu i komunikat o wymaganym skonfigurowaniu 2FA.
  Odpowiedź i diagnostyka nie powinny zawierać poświadczeń.
- Otwórz dwie karty. Wyloguj jedną podczas sprawdzania dostępu. Spóźniona
  odpowiedź nie powinna przywrócić logowania. Druga karta powinna nadal działać.
- Po zakończeniu testów wyloguj obie karty i odwołaj token testowy w MicroLabie.
