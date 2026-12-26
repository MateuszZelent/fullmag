# Szkic niezapisanych zmian sesji

Data: 23.12.2026. Właściciel: `crates/fullmag-api/src/scene_draft.rs`.
Stan dowodów: testy jednostkowe w CI; działająca aplikacja NOT VERIFIED.

## Cel

Niezapisane zmiany sceny mają przetrwać zamknięcie sesji i awarię, a na dysku zajmować
jeden wpis, nie katalog plików.

## Kontrakt

- Szkic to jeden wiersz tabeli `kv` w `workspace.db`, klucz `scene.draft.v1.<draft_id>`.
  Schemat bazy się nie zmienia, więc starsza wersja Fullmaga nadal może do niej pisać.
- Wiersz istnieje tylko, gdy scena różni się od ostatnio zapisanej. Jest nadpisywany w miejscu.
- API sprawdza rewizję sceny co 2 s. Bez zmiany nie ma zapisu. Ostatnia zmiana jest też
  zapisywana przy zamknięciu, zastąpieniu i imporcie sesji oraz przy zwykłym zatrzymaniu API.
- Zmianą nie są: numer rewizji sceny, znacznik `mesh:dirty` i wczytanie projektu do nowej, pustej
  sesji (`replace_scene` od rewizji 0).
- Szkic znika po cofnięciu zmian, po zapisie projektu na serwerze
  (`POST /v2/persistence/projects/save`) i po zapisaniu tej sceny w skrypcie użytkownika.
  Skrypt w katalogu roboczym Fullmaga nie liczy się jako zapis.
- Szkicu poprzedniej sesji API nie usuwa samo. Może go odrzucić tylko użytkownik.

## Lista, przywracanie i odrzucanie

| Trasa | Działanie |
|---|---|
| `GET /v2/workspace/drafts` | szkice zamkniętych sesji, od najnowszego; szkiców otwartych sesji nie ma na liście |
| `POST /v2/workspace/drafts/{id}/restore` | zakłada nową sesję obok otwartych, wczytuje scenę i zwraca `session_id` |
| `DELETE /v2/workspace/drafts/{id}` | usuwa szkic i zwraca pozostałe |

- Przywrócona sesja przejmuje ten sam wiersz. Szkic znika dopiero po zapisie, więc przywrócenie
  i ponowne zamknięcie niczego nie gubi ani nie tworzy drugiego szkicu.
- Nieudane przywrócenie zostawia szkic i zamyka pustą sesję.
- Kody błędów: `draft_not_found` (404), `draft_in_use` i `draft_unreadable` (409).
- Home pokazuje sekcję „Unsaved changes” tylko wtedy, gdy są szkice. Odrzucenie wymaga potwierdzenia.

| Pole | Znaczenie |
|---|---|
| `schema` | `fullmag.scene_draft.v1` |
| `draft_id`, `session_id` | tożsamość szkicu i sesji, z której pochodzi |
| `name`, `script_path` | nazwa sceny i powiązany skrypt |
| `scene_revision`, `updated_at` | rewizja sceny i czas zapisu |
| `scene_document` | pełny `scene.v2` |
| `applied_source` | zastosowany skrypt użytkownika; `null`, gdy skrypt powstał ze sceny |

Limit to 16 MiB. Szkic nie zawiera siatek, pól ani zaimportowanych plików geometrii;
scena tylko się do nich odwołuje.

## Błędy

Nieudany zapis nie blokuje edycji ani zamknięcia sesji. API zapisuje jedno ostrzeżenie w logu
i ponawia próbę co 2 s, aż do skutku.

## Znane ograniczenia

- Przywrócona sesja nie jest powiązana z plikiem projektu ani skryptu, z którego pochodzi.
  Użytkownik zapisuje ją jako nowy plik; oryginał się nie zmienia.
- `applied_source` pozostaje w wierszu, ale przywracanie wczytuje samą scenę. Skrypt przywróconej
  sesji powstaje ze sceny, bez ręcznych komentarzy i formatowania.
- Po awaryjnym restarcie API, które samo odtworzy sesję, jej wcześniejszy szkic też jest na liście.
- Zapis projektu przez przeglądarkę do pliku na komputerze użytkownika nie jest widoczny dla API,
  więc zostawia szkic mimo zapisu.
- Tekst w edytorze skryptu, którego użytkownik nie zastosował, nie należy do sceny i nie jest
  w szkicu.
