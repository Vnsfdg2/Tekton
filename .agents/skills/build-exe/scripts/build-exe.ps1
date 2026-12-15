param(
    [switch]$RunTests,
    [switch]$Launch,
    [switch]$AllWorkspace,
    [switch]$NoBump
)

$ErrorActionPreference = 'Stop'

# 1. Zamknięcie ewentualnie otwartych instancji aplikacji (uniknięcie os error 5 przy zapisie .exe)
$processNames = @('Tekton', 'nanxing-converter')
$killedAny = $false
foreach ($name in $processNames) {
    $procs = Get-Process -Name $name -ErrorAction SilentlyContinue
    if ($procs) {
        Write-Host "Zamykanie otwartej instancji: $name (PID: $(($procs.Id) -join ', '))..."
        Stop-Process -Name $name -Force -ErrorAction SilentlyContinue
        $killedAny = $true
    }
}
if ($killedAny) {
    Start-Sleep -Milliseconds 400
}

# 2. Automatyczne podbicie wersji w Cargo.toml (+1 przy każdym nowym .exe; przeniesienie przy 9 -> 0)
$cargoPath = Join-Path (Get-Location) 'Cargo.toml'
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$origCargoContent = $null
$bumpedVersion = $false
$oldVersion = $null
$newVersion = $null

if (-not $NoBump -and (Test-Path $cargoPath)) {
    $origCargoContent = [System.IO.File]::ReadAllText($cargoPath, $utf8NoBom)
    $pattern = '(?ms)(\[workspace\.package\]\r?\n(?:[^\[]*\r?\n)*?version\s*=\s*")(\d+)\.(\d+)\.(\d+)(")'
    $m = [regex]::Match($origCargoContent, $pattern)
    if (-not $m.Success) {
        Write-Error "Nie znaleziono wersji [workspace.package] w Cargo.toml"
        exit 1
    }
    $major = [int]$m.Groups[2].Value
    $minor = [int]$m.Groups[3].Value
    $patch = [int]$m.Groups[4].Value
    $oldVersion = "$major.$minor.$patch"

    $patch++
    if ($patch -ge 10) {
        $patch = 0
        $minor++
        if ($minor -ge 10) {
            $minor = 0
            $major++
        }
    }
    $newVersion = "$major.$minor.$patch"

    $updatedCargo = $origCargoContent.Substring(0, $m.Index) +
        $m.Groups[1].Value + $newVersion + $m.Groups[5].Value +
        $origCargoContent.Substring($m.Index + $m.Length)
    [System.IO.File]::WriteAllText($cargoPath, $updatedCargo, $utf8NoBom)
    $bumpedVersion = $true
    Write-Host "Wersja Cargo.toml: $oldVersion -> $newVersion"
}

# 3. Opcjonalne testy workspace
if ($RunTests) {
    Write-Host "Uruchamianie testow: cargo test --workspace"
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) {
        if ($bumpedVersion -and $null -ne $origCargoContent) {
            [System.IO.File]::WriteAllText($cargoPath, $origCargoContent, $utf8NoBom)
            Write-Host "Przywrocono wersje $oldVersion w Cargo.toml po bledzie testow."
        }
        Write-Error "Testy nie przeszly (kod wyjscia: $LASTEXITCODE)."
        exit $LASTEXITCODE
    }
}

# 4. Kompilacja release
if ($AllWorkspace) {
    Write-Host "Budowanie release (caly workspace)..."
    cargo build --release --workspace
} else {
    Write-Host "Budowanie release: tekton-app (Tekton.exe)..."
    cargo build --release -p tekton-app
}
if ($LASTEXITCODE -ne 0) {
    if ($bumpedVersion -and $null -ne $origCargoContent) {
        [System.IO.File]::WriteAllText($cargoPath, $origCargoContent, $utf8NoBom)
        Write-Host "Przywrocono wersje $oldVersion w Cargo.toml po bledzie kompilacji."
    }
    Write-Error "Kompilacja nie powiodla sie (kod wyjscia: $LASTEXITCODE)."
    exit $LASTEXITCODE
}

# 5. Weryfikacja wynikowego pliku .exe
$exePath = Join-Path (Get-Location) 'target\release\Tekton.exe'
if (-not (Test-Path $exePath)) {
    Write-Error "Nie znaleziono pliku wynikowego: $exePath"
    exit 1
}

$info = Get-Item $exePath
$sizeMb = [Math]::Round($info.Length / 1MB, 2)
Write-Host "Gotowe: $exePath ($sizeMb MB, zapisano: $($info.LastWriteTime.ToString('yyyy-MM-dd HH:mm:ss')))"

# 6. Opcjonalne uruchomienie nowej wersji
if ($Launch) {
    Write-Host "Uruchamianie Tekton.exe..."
    Start-Process -FilePath $exePath
}
