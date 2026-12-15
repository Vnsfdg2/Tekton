---
name: run-exe
description: >-
  Uruchamia najnowszy plik wykonywalny Tekton.exe (target\release\Tekton.exe) dla projektu
  NanxingConvertert / Tekton. Użyj tego skilla, gdy użytkownik prosi o uruchomienie Tekton.exe,
  otwarcie aplikacji lub wpisze /run-exe.
---

# Uruchamianie najnowszego Tekton.exe (`run-exe`)

Szybkie uruchomienie skompilowanego pliku `target\release\Tekton.exe` z katalogu głównego projektu.

## Kroki

1. Sprawdź w PowerShellu, czy istnieje plik `target\release\Tekton.exe`. Jeśli nie istnieje, poinformuj użytkownika i zaproponuj użycie `/build-exe`.
2. Jeśli działa już starsza instancja procesu `Tekton`, zamknij ją przed uruchomieniem nowej (`Stop-Process -Name "Tekton" -Force -ErrorAction SilentlyContinue`), a następnie uruchom `Tekton.exe` przez `explorer.exe` (aby proces nie został zamknięty po zakończeniu sesji terminala):

   ```powershell
   Stop-Process -Name "Tekton" -ErrorAction SilentlyContinue
   Start-Sleep -Milliseconds 300
   $exe = (Resolve-Path "target\release\Tekton.exe").Path
   explorer.exe $exe
   Start-Sleep -Seconds 2
   Get-Process -Name "Tekton" -ErrorAction SilentlyContinue | Select-Object Name, Id, SessionId, MainWindowHandle, MainWindowTitle
   Get-Item $exe | Select-Object FullName, Length, LastWriteTime
   ```

3. Po uruchomieniu podaj użytkownikowi:
   - potwierdzenie uruchomienia aplikacji,
   - klikalny link do [Tekton.exe](file:///d:/WorkerResource/NanxingConvertert/target/release/Tekton.exe) wraz z rozmiarem i datą modyfikacji pliku.
