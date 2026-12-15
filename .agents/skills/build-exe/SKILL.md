---
name: build-exe
description: >-
  Buduje nowy plik wykonywalny Tekton.exe (release) dla projektu NanxingConvertert / Tekton,
  automatycznie zamykając wcześniej ewentualnie otwartą instancję aplikacji (zapobiega błędowi
  Odmowa dostępu / os error 5 na Windows). Użyj tego skilla, gdy użytkownik prosi o zbudowanie
  nowego .exe, przekompilowanie aplikacji, /build-exe lub zaktualizowanie pliku wykonywalnego.
---

# Budowanie nowego Tekton.exe (`build-exe`)

Procedura bezpiecznego zbudowania wersji release `target\release\Tekton.exe` z automatycznym zamknięciem uruchomionego wcześniej okna aplikacji.

## Kroki

1. Uruchom skrypt [build-exe.ps1](./scripts/build-exe.ps1) w PowerShellu z katalogu głównego projektu:

   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File .agents\skills\build-exe\scripts\build-exe.ps1
   ```

   Dostępne flagi opcjonalne:
   - `-NoBump` — pomija automatyczne podbicie wersji w `Cargo.toml`.
   - `-RunTests` — uruchamia `cargo test --workspace` przed budowaniem release.
   - `-Launch` — po udanym buildzie automatycznie uruchamia nowo utworzone `target\release\Tekton.exe`.
   - `-AllWorkspace` — buduje cały workspace (`cargo build --release --workspace`) zamiast samego `tekton-app`.

2. Skrypt kolejno:
   - Sprawdza, czy działają procesy `Tekton` lub `nanxing-converter`, i jeśli tak — zamyka je (`Stop-Process -Force`) oraz czeka chwilę na zwolnienie uchwytu pliku `.exe`.
   - Podbija wersję w `[workspace.package]` pliku `Cargo.toml` o `1` przy każdym nowym `.exe` w systemie jednocyfrowym (`0.9.9` → `1.0.0`, `1.0.5` → `1.0.6`; w razie błędu testów lub kompilacji cofa zmianę wersji).
   - (Opcjonalnie przy `-RunTests`) uruchamia `cargo test --workspace` i przerywa, jeśli któryś test nie przejdzie.
   - Uruchamia `cargo build --release -p tekton-app` (lub `--workspace`).
   - Weryfikuje istnienie pliku `target\release\Tekton.exe` oraz wypisuje jego rozmiar i czas zapisu.

3. Po zakończeniu podaj użytkownikowi:
   - nową wersję aplikacji (np. `1.0.5 → 1.0.6`),
   - status kompilacji (błędy / ostrzeżenia),
   - klikalny link do [Tekton.exe](file:///d:/WorkerResource/NanxingConvertert/target/release/Tekton.exe) wraz z rozmiarem i informacją, czy wcześniejsze okno zostało zamknięte.
