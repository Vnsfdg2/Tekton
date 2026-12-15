param(
    [string]$Version,
    [switch]$NoBump,
    [switch]$SkipTests,
    [string]$Notes,
    [string]$NotesFile,
    [string]$CommitMessage,
    [switch]$Draft
)

$ErrorActionPreference = 'Stop'

# 1. Weryfikacja narzedzia gh i uwierzytelnienia GitHub
if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    Write-Error "Nie znaleziono GitHub CLI (gh). Zainstaluj gh i zaloguj sie przez 'gh auth login'."
    exit 1
}
gh auth status | Out-Null
if ($LASTEXITCODE -ne 0) {
    Write-Error "Brak aktywnej sesji GitHub CLI. Uruchom 'gh auth login'."
    exit 1
}

# 2. Odczyt / ustalenie wersji w Cargo.toml
$cargoPath = Join-Path (Get-Location) 'Cargo.toml'
if (-not (Test-Path $cargoPath)) {
    Write-Error "Nie znaleziono Cargo.toml w biezacym katalogu."
    exit 1
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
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
$targetVersion = $oldVersion
$changedCargo = $false

if (-not [string]::IsNullOrWhiteSpace($Version)) {
    $cleanVer = $Version.Trim().TrimStart('v', 'V')
    if ($cleanVer -notmatch '^\d+\.\d+\.\d+$') {
        Write-Error "Niepoprawny format wersji: '$Version'. Oczekiwano X.Y.Z (np. 1.2.0)."
        exit 1
    }
    $targetVersion = $cleanVer
} elseif (-not $NoBump) {
    $patch++
    if ($patch -ge 10) {
        $patch = 0
        $minor++
        if ($minor -ge 10) {
            $minor = 0
            $major++
        }
    }
    $targetVersion = "$major.$minor.$patch"
}

$tagName = "v$targetVersion"
$existingTag = git tag -l $tagName
if (-not [string]::IsNullOrWhiteSpace($existingTag)) {
    Write-Error "Tag '$tagName' juz istnieje w repozytorium. Podaj wyzsza wersje przez -Version lub usun stary tag."
    exit 1
}

if ($targetVersion -ne $oldVersion) {
    $updatedCargo = $origCargoContent.Substring(0, $m.Index) +
        $m.Groups[1].Value + $targetVersion + $m.Groups[5].Value +
        $origCargoContent.Substring($m.Index + $m.Length)
    [System.IO.File]::WriteAllText($cargoPath, $updatedCargo, $utf8NoBom)
    $changedCargo = $true
    Write-Host "Wersja Cargo.toml: $oldVersion -> $targetVersion"
} else {
    Write-Host "Wersja Cargo.toml: $targetVersion (bez zmiany)"
}

function Restore-CargoOnError {
    if ($changedCargo) {
        [System.IO.File]::WriteAllText($cargoPath, $origCargoContent, $utf8NoBom)
        Write-Host "Przywrocono wersje $oldVersion w Cargo.toml po bledzie."
    }
}

# 3. Testy workspace
if (-not $SkipTests) {
    Write-Host "Uruchamianie testow: cargo test --workspace"
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) {
        Restore-CargoOnError
        Write-Error "Testy nie przeszly (kod wyjscia: $LASTEXITCODE)."
        exit $LASTEXITCODE
    }
}

# 4. Zamkniecie otwartego okna aplikacji + build release
$buildScript = Join-Path $PSScriptRoot '..\..\build-exe\scripts\build-exe.ps1'
if (Test-Path $buildScript) {
    & powershell -NoProfile -ExecutionPolicy Bypass -File $buildScript -NoBump
    if ($LASTEXITCODE -ne 0) {
        Restore-CargoOnError
        Write-Error "Budowanie release nie powiodlo sie (kod wyjscia: $LASTEXITCODE)."
        exit $LASTEXITCODE
    }
} else {
    cargo build --release -p tekton-app
    if ($LASTEXITCODE -ne 0) {
        Restore-CargoOnError
        Write-Error "Budowanie release nie powiodlo sie (kod wyjscia: $LASTEXITCODE)."
        exit $LASTEXITCODE
    }
}

$exePath = Join-Path (Get-Location) 'target\release\Tekton.exe'
if (-not (Test-Path $exePath)) {
    Restore-CargoOnError
    Write-Error "Nie znaleziono pliku wynikowego: $exePath"
    exit 1
}

# 5. Commit, tag i push na GitHub
git add Cargo.toml Cargo.lock crates/
if (Test-Path '.agents') {
    git add .agents/
}

$stagedDiff = git diff --cached --name-only
if (-not [string]::IsNullOrWhiteSpace(($stagedDiff -join ''))) {
    $msg = if ([string]::IsNullOrWhiteSpace($CommitMessage)) {
        "$tagName`: Release Tekton $tagName"
    } else {
        $CommitMessage
    }
    git commit -m $msg
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Blad podczas 'git commit'."
        exit $LASTEXITCODE
    }
}

git tag -a $tagName -m "Tekton $tagName"
if ($LASTEXITCODE -ne 0) {
    Write-Error "Blad podczas tworzenia taga $tagName."
    exit $LASTEXITCODE
}

git push origin main --follow-tags
if ($LASTEXITCODE -ne 0) {
    Write-Error "Blad podczas 'git push origin main --follow-tags'."
    exit $LASTEXITCODE
}

# 6. Utworzenie GitHub Release
$ghArgs = @('release', 'create', $tagName, $exePath, '--title', "Tekton $tagName")
if ($Draft) {
    $ghArgs += '--draft'
}
if (-not [string]::IsNullOrWhiteSpace($NotesFile)) {
    $ghArgs += @('--notes-file', $NotesFile)
} elseif (-not [string]::IsNullOrWhiteSpace($Notes)) {
    $ghArgs += @('--notes', $Notes)
} else {
    $ghArgs += '--generate-notes'
}

& gh @ghArgs
if ($LASTEXITCODE -ne 0) {
    Write-Error "Blad podczas 'gh release create'."
    exit $LASTEXITCODE
}

$info = Get-Item $exePath
$mb = [Math]::Round($info.Length / 1MB, 2)
Write-Host "Opublikowano GitHub Release $tagName (Tekton.exe: $mb MB)"
