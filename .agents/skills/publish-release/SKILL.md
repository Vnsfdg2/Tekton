---
name: publish-release
description: >-
  Publikuje nowe wydanie aplikacji Tekton na GitHubie (testy, build release Tekton.exe,
  commit, tag vX.Y.Z, push oraz utworzenie GitHub Release przez gh CLI z załączonym .exe).
  Użyj tego skilla, gdy użytkownik prosi o opublikowanie nowej wersji, wydanie na GitHubie,
  stworzenie release lub wpisze /publish-release.
---

# Publikowanie wydania na GitHub (`publish-release`)

Procedura przygotowania i opublikowania nowego wydania aplikacji **Tekton** (`vX.Y.Z`) na GitHubie wraz z plikiem wykonywalnym `target\release\Tekton.exe`.

## Kroki

1. **Sprawdź stan repozytorium i historię od ostatniego taga:**
   - Uruchom `git status --short` oraz `git describe --tags --abbrev=0` + `git log <ostatni_tag>..HEAD --oneline`.
   - Jeśli użytkownik podał docelowy numer wersji (np. `1.2.0`), użyj tej wersji; w przeciwnym razie:
     - sprawdź aktualną wersję w `[workspace.package]` pliku `Cargo.toml` — jeśli jest już większa niż ostatni tag (np. po wcześniejszym `/build-exe`), możesz jej użyć z flagą `-NoBump`, a jeśli jest równa ostatniemu tagowi, pozwól skryptowi podbić ją automatycznie (`+1` jednocyfrowo, np. `1.1.7` → `1.1.8`).

2. **Przygotuj treść Release Notes (po polsku):**
   - Wypisz najważniejsze zmiany w wydaniu w krótkich, czytelnych punktach (nowe funkcje, poprawki błędów, zmiany UI/eksportu).
   - Zapisz je tymczasowo (np. do pliku w `scratch/` lub przekaż przez parametr `-NotesFile` / `-Notes`).

3. **Uruchom skrypt [publish-release.ps1](./scripts/publish-release.ps1):**

   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\publish-release\scripts\publish-release.ps1 -NotesFile "<sciezka_do_notatek.md>"
   ```

   Dostępne flagi opcjonalne:
   - `-Version "1.2.0"` — wymusza konkretny numer wersji w `Cargo.toml` i tagu `v1.2.0`.
   - `-NoBump` — używa bieżącej wersji z `Cargo.toml` bez podbijania (przydatne, gdy `/build-exe` już podbił wersję).
   - `-SkipTests` — pomija `cargo test --workspace` (domyślnie testy **są uruchamiane** przed publikacją).
   - `-CommitMessage "v1.1.8: ..."` — własny komunikat commita (domyślnie `vX.Y.Z: Release Tekton vX.Y.Z`).
   - `-Draft` — tworzy wydanie jako szkic (Draft) na GitHubie zamiast od razu publicznego.

4. **Co robi skrypt kolejno:**
   - Weryfikuje dostępność `gh` (GitHub CLI) i sesji zalogowanej (`gh auth status`).
   - Ustala wersję `X.Y.Z` w `Cargo.toml` i sprawdza, czy tag `vX.Y.Z` jeszcze nie istnieje.
   - Zamyka ewentualnie otwarte procesy `Tekton` / `nanxing-converter` (uniknięcie błędu `os error 5`).
   - Uruchamia `cargo test --workspace` (chyba że podano `-SkipTests`).
   - Buduje `cargo build --release -p tekton-app` i weryfikuje istnienie `target\release\Tekton.exe`.
   - Dodaje zmienione pliki projektu (`Cargo.toml`, `Cargo.lock`, `crates/`, `.agents/`), robi `git commit`, tworzy tag `vX.Y.Z` i wypycha na `origin main --follow-tags` (jeśli są niezatwierdzone zmiany).
   - Tworzy wydanie na GitHubie przez `gh release create vX.Y.Z target/release/Tekton.exe ...` i zwraca URL wydania.

5. **Po zakończeniu podaj użytkownikowi:**
   - bezpośredni link do utworzonego wydania (`https://github.com/.../releases/tag/vX.Y.Z`),
   - numer wersji / tag oraz skrót commita,
   - wynik testów oraz listę i rozmiar załączonych plików binarnych.
