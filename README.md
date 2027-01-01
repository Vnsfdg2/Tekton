<p align="center">
  <img src="assets/icons/tekton_256.png" alt="Tekton Logo" width="96" />
</p>

<h1 align="center">Tekton</h1>

<p align="center">
  <strong>Narzędzie CAM/CNC do obróbki płyt meblowych: STEP 3D → SCX (Nanxing), DXF (bSolid), Nesting 2D oraz Biesse CIX.</strong>
</p>

<p align="center">
  <a href="https://github.com/Vnsfdg2/Tekton/releases/latest">
    <img src="https://img.shields.io/github/v/release/Vnsfdg2/Tekton?label=Release&color=1fa8c9" alt="Latest Release" />
  </a>
  <img src="https://img.shields.io/badge/Rust-2021-orange?logo=rust" alt="Rust 2021" />
  <img src="https://img.shields.io/badge/Platform-Windows-0078d6?logo=windows" alt="Windows" />
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/License-MIT-green.svg" alt="License: MIT" />
  </a>
</p>

---

## O programie

**Tekton** to natywna aplikacja desktopowa (napisana w Rust + `egui`) oraz narzędzie CLI wspierające przygotowanie produkcji meblowej dla maszyn CNC. Automatyzuje cały proces od wczytania modeli 3D STEP i list zamówień CSV, przez rozpoznanie obróbek technologicznych i generowanie programów na 6-stronną wiertarkę **Nanxing (`.scx`)**, aż po **nesting 2D**, rozkrój **Biesse (`.cix`)**, raporty produkcyjne i etykiety.

---

## Główne funkcje

### 1. Formatki & CSV
- Import brył 3D **STEP** (AP214 / AP242) oraz parowanie z listami zamówień **CSV**.
- Weryfikacja wymiarów, kierunków usłojenia, kodów okleinowania i naddatków.
- Zarządzanie trasą technologiczną każdej formatki (*Wiertarka*, *Nesting*, *Piła*).
- Zapis i odczyt projektów **`.tek`** oraz pojedynczych formatek **`.tek-part`** (z automatycznym skojarzeniem plików i ikon w systemie Windows).

### 2. Wiertarka — SCX & DXF
- Automatyczne rozpoznawanie obróbek bezpośrednio z geometrii B-Rep:
  - wiercenia pionowe i poziome (przelotowe i nieprzelotowe),
  - kieszenie, nuty/rowki (piła i frez), frezowanie konturowe oraz łuki,
  - złącza **Lamello P-14** oraz **Cabineo**.
- Optymalizacja orientacji formatki, analiza stref zacisków i obsługa obróbki dwustronnej.
- Eksport gotowych programów **`.scx`** dla wiertarek 6-stronnych Nanxing oraz rysunków 2D **`.dxf`** (z opcjonalnym podziałem na warstwy głębokości i strzałką usłojenia).

### 3. Nesting 2D & Rozkrój CIX
- Automatyczne układanie formatek prostokątnych i dowolnych kształtów na arkuszach płyt (silnik `jagua-rs` / `sparrow`) z obsługą usłojenia, arkuszy magazynowych i resztek.
- Planowanie kolejności rozkroju (reguły **ILS**) i eksport programów **Biesse `.cix`**.
- Generowanie raportów rozkroju, list formatek oraz etykiet produkcyjnych z rysunkiem obróbek (`DrwP*.jpg`).

---

## Pobieranie

Gotowe pliki wykonywalne dla systemu Windows dostępne są w zakładce **[GitHub Releases](https://github.com/Vnsfdg2/Tekton/releases/latest)**.

Aplikacja posiada wbudowany mechanizm sprawdzania i instalowania aktualizacji bezpośrednio z GitHub Releases.

---

## Budowanie ze źródeł

### Wymagania
- **Rust** (stable, edition 2021) — [rustup.rs](https://rustup.rs)
- **Windows** + narzędzia kompilacji C++ / Windows SDK (do osadzania ikon `.ico` przez `rc.exe`)

### Kompilacja
```powershell
# Klonowanie repozytorium
git clone https://github.com/Vnsfdg2/Tekton.git
cd Tekton

# Budowanie aplikacji desktopowej (GUI) — target/release/Tekton.exe
cargo build --release --bin Tekton

# Budowanie narzędzia wiersza poleceń (CLI) — target/release/tekton_cli.exe
cargo build --release --bin tekton_cli

# Uruchomienie testów jednostkowych
cargo test --workspace
```

---

## Użycie CLI (`tekton_cli`)

Narzędzie `tekton_cli` umożliwia wsadową konwersję pojedynczych plików `.step` lub całych katalogów do formatów `.scx` i `.dxf`:

```powershell
# Konwersja pojedynczego pliku STEP do SCX + DXF
tekton_cli formatka.step -o ./wyjscie

# Konwersja całego folderu wyłącznie do SCX z zadaniem materiału i usłojenia
tekton_cli ./pliki_step --scx-only --material "18mm Biały" --grain L -o ./wyjscie

# Pełna lista dostępnych flag
tekton_cli --help
```

---

## Struktura projektu

```text
Tekton/
├── assets/
│   └── icons/                 # Ikony aplikacji, CLI oraz skojarzeń plików (.tek, .tek-part)
├── crates/
│   ├── tekton-core/           # Silnik CAM/CNC (STEP B-Rep, SCX, DXF, Nesting 2D, CIX, CLI)
│   └── tekton-app/            # Interfejs graficzny desktop (egui / eframe)
├── Cargo.toml                 # Konfiguracja workspace Rust
└── LICENSE                    # Licencja MIT
```

Dodatkowy przewodnik po architekturze GUI znajduje się w [`crates/tekton-app/GUI_GUIDE.md`](crates/tekton-app/GUI_GUIDE.md).

---

## Licencja

Projekt udostępniany jest na licencji **MIT** — szczegóły w pliku [LICENSE](LICENSE).
