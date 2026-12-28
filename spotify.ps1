param(
    [string]$DeviceName = "TerminalPC",
    [switch]$KeepAlive,
    [switch]$Relogin,
    [switch]$Restart,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$SptArgs
)

$ErrorActionPreference = "Stop"

$cacheDir = Join-Path $env:LOCALAPPDATA "librespot"
$credFile = Join-Path $cacheDir "credentials.json"
$outLog = Join-Path $cacheDir "librespot.out.log"
$errLog = Join-Path $cacheDir "librespot.err.log"

if (-not (Test-Path $cacheDir)) {
    New-Item -ItemType Directory -Path $cacheDir -Force | Out-Null
}

if ($Relogin -and (Test-Path $credFile)) {
    Remove-Item $credFile -Force
}

if ($Restart -or $Relogin) {
    Get-Process -Name "librespot" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
}

$existing = Get-Process -Name "librespot" -ErrorAction SilentlyContinue
if ($existing -and (Test-Path $errLog) -and (Select-String -Path $errLog -SimpleMatch "audio stream error" -Quiet -ErrorAction SilentlyContinue)) {
    Write-Host "Detectado error de audio en librespot; reiniciando..." -ForegroundColor Yellow
    $existing | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
    $existing = $null
}
$startedProc = $null

if (-not $existing) {
    $librespotArgs = @(
        "--name", $DeviceName,
        "--device-type", "computer",
        "--bitrate", "320",
        "--cache", $cacheDir,
        "--system-cache", $cacheDir,
        "--cache-size-limit", "512M",
        "--enable-volume-normalisation"
    )

    $needsLogin = -not (Test-Path $credFile)
    if ($needsLogin) {
        $librespotArgs += "--enable-oauth"
        Write-Host "Iniciando sesion en librespot (se abrira tu navegador para autorizar Spotify)..." -ForegroundColor Cyan
    } else {
        $librespotArgs += "--quiet"
    }

    $startedProc = Start-Process -FilePath "librespot" `
        -ArgumentList $librespotArgs `
        -WindowStyle Hidden `
        -RedirectStandardOutput $outLog `
        -RedirectStandardError $errLog `
        -PassThru

    if ($needsLogin) {
        $deadline = (Get-Date).AddMinutes(2)
        $urlShown = $false
        while (-not (Test-Path $credFile) -and (Get-Date) -lt $deadline) {
            if ($startedProc.HasExited) {
                Write-Host "librespot termino antes de completar el login. Revisa: $errLog" -ForegroundColor Red
                if (Test-Path $errLog) { Get-Content $errLog }
                return
            }
            if (-not $urlShown -and (Test-Path $errLog)) {
                $match = Select-String -Path $errLog -Pattern 'https://accounts\.spotify\.com\S+' -ErrorAction SilentlyContinue | Select-Object -First 1
                if ($match) {
                    Write-Host "Si el navegador no se abrio automaticamente, abre esta URL:" -ForegroundColor Yellow
                    Write-Host $match.Matches[0].Value
                    $urlShown = $true
                }
            }
            Start-Sleep -Milliseconds 500
        }

        if (-not (Test-Path $credFile)) {
            Write-Host "Tiempo de espera agotado esperando autorizacion de librespot." -ForegroundColor Red
            Stop-Process -Id $startedProc.Id -Force -ErrorAction SilentlyContinue
            return
        }
        Write-Host "Sesion guardada en $credFile. Conectando dispositivo '$DeviceName'..." -ForegroundColor Green
        Start-Sleep -Seconds 2
    } else {
        # Dar tiempo breve a que librespot registre el dispositivo en Spotify Connect
        Start-Sleep -Milliseconds 1200
    }
}

try {
    & spt @SptArgs
} finally {
    if ($startedProc -and -not $KeepAlive) {
        Stop-Process -Id $startedProc.Id -Force -ErrorAction SilentlyContinue
    }
}
