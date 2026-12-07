[CmdletBinding()]
param(
    [switch]$ForceRebuild,
    [switch]$StartAfterInstall
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
Set-Location $ScriptDir

Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host "   ControllerStats - Windows Setup und Installation       " -ForegroundColor Cyan
Write-Host "==========================================================" -ForegroundColor Cyan
Write-Host ""

# 1. Laufende Instanzen beenden
$running = Get-Process -Name "controller-stats", "ControllerStats" -ErrorAction SilentlyContinue
if ($running) {
    Write-Host "[1/4] Beende laufende ControllerStats-Instanzen..." -ForegroundColor Yellow
    $running | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 800
} else {
    Write-Host "[1/4] Keine laufenden Instanzen gefunden." -ForegroundColor Green
}

# 2. Pruefen, ob Release-Build vorhanden ist oder neu gebaut werden soll
$ReleaseExe = Join-Path $ScriptDir "target\release\controller-stats.exe"

if ($ForceRebuild -or !(Test-Path $ReleaseExe)) {
    Write-Host "[2/4] Erstelle optimierte Release-Binary..." -ForegroundColor Cyan

    Write-Host "      -> Kompiliere ControllerStats (cargo build --release)..." -ForegroundColor Gray
    cargo build --release
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Cargo-Build fehlgeschlagen."
        exit $LASTEXITCODE
    }
} else {
    Write-Host "[2/4] Aktueller Release-Build gefunden: $ReleaseExe" -ForegroundColor Green
}

# 3. Installation ausfuehren
Write-Host "[3/4] Fuehre Installation aus (Startmenue + LOCALAPPDATA + Autostart)..." -ForegroundColor Cyan
Start-Process -FilePath $ReleaseExe -ArgumentList "--install" -Wait
Start-Sleep -Milliseconds 600

# 4. Ueberpruefung
$InstallTarget = Join-Path $env:LOCALAPPDATA "Programs\ControllerStats\ControllerStats.exe"
$StartLnk = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\ControllerStats.lnk"

if (Test-Path $InstallTarget) {
    Write-Host ""
    Write-Host "==========================================================" -ForegroundColor Green
    Write-Host " ControllerStats wurde erfolgreich installiert!" -ForegroundColor Green
    Write-Host "==========================================================" -ForegroundColor Green
    Write-Host " - Programm-Pfad : $InstallTarget" -ForegroundColor White
    Write-Host " - Startmenue    : $StartLnk" -ForegroundColor White
    Write-Host " - Autostart     : Aktiviert (HKCU\Software\Microsoft\Windows\CurrentVersion\Run mit --minimized)" -ForegroundColor White
    Write-Host ""
    Write-Host "Du kannst ControllerStats jetzt direkt ueber die Windows-Suche" -ForegroundColor Gray
    Write-Host "oder das Startmenue oeffnen ('ControllerStats')." -ForegroundColor Gray
    Write-Host ""

    if ($StartAfterInstall) {
        Write-Host "Starte ControllerStats..." -ForegroundColor Cyan
        Start-Process -FilePath $InstallTarget
    }
} else {
    Write-Warning "Zieldatei konnte nicht verifiziert werden: $InstallTarget"
}
