---
name: todo
description: >-
  Zarządza plikiem TODO.md w katalogu głównym workspace (plany, lista zadań i rzeczy do zrobienia).
  Tworzy TODO.md, dopisuje nowe zadania, a na prośbę o sprawdzenie listy weryfikuje w kodzie co zostało
  już zrobione, a co nie, odznacza wykonane pozycje (`- [x]`) w TODO.md i podsumowuje status.
  Użyj tego skilla przy /todo, dodawaniu planów/zadań do zrobienia lub sprawdzaniu postępu prac.
---

# Lista zadań i planów projektu (`TODO.md`)

Skill zarządza centralną listą zadań i planów projektu w pliku [TODO.md](file:///d:/WorkerResource/NanxingConvertert/TODO.md) w katalogu głównym workspace.

## Zasady działania

### 1. Inicjalizacja i dodawanie zadań
- Jeśli `TODO.md` nie istnieje w katalogu głównym workspace, utwórz go z nagłówkiem `# TODO — NanxingConvertert / Tekton` oraz sekcją `## Do zrobienia`.
- Nowe zadania dopisuj jako checkboxy Markdown:
  ```markdown
  - [ ] Krótki, konkretny opis zadania
  ```
- Jeśli użytkownik poda kontekst, datę lub kategorię (np. `DRW.jpg`, `Nesting`, `Formatka`), możesz pogrupować zadania pod czytelnymi podnagłówkami `### ...` lub dopisać krótki opis w nawiasie.
- Nie usuwaj istniejących odznaczonych zadań (`- [x]`), chyba że użytkownik wyraźnie o to poprosi — przenoś je ewentualnie do sekcji `## Zrobione` lub zostawiaj odznaczone w miejscu dla zachowania historii.

### 2. Sprawdzanie listy („co zostało zrobione, a co nie?”)
Gdy użytkownik prosi o sprawdzenie listy zadań / planów:
1. Odczytaj aktualny plik `TODO.md`.
2. Dla każdej otwartej pozycji (`- [ ] ...`) **zweryfikuj w kodzie źródłowym** (np. przez `run_command` z `rg` lub `read_file`), czy dana funkcjonalność / poprawka została już zaimplementowana:
   - Jeśli zadanie **zostało zrealizowane** w kodzie → zmień `- [ ]` na `- [x]` w `TODO.md` (możesz dopisać krótką adnotację z datą lub plikiem, np. `*(zrobione: nesting_ui.rs)*`).
   - Jeśli zadanie **nie zostało jeszcze zrealizowane** lub jest tylko częściowe → pozostaw `- [ ]` (ewentualnie dopisz krótki komentarz o stanie częściowym).
3. Zapisz zaktualizowany `TODO.md` przez `edit_file` lub `write_file`.
4. Przedstaw użytkownikowi zwięzłe podsumowanie w dwóch grupach:
   - **Zrobione (`[x]`)** — co zostało odznaczone i na jakiej podstawie (plik/symbol).
   - **Do zrobienia (`[ ]`)** — co nadal czeka na realizację.

### 3. Oznaczanie na życzenie użytkownika
- Jeśli użytkownik wprost napisze, że coś jest zrobione lub anulowane, zaktualizuj odpowiedni wpis w `TODO.md` (`- [x]` albo usunięcie / dopisek `~~...~~`).
