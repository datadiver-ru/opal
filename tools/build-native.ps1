# Собирает движок Опала (Rust, ffi/) и раскладывает его туда, откуда его берёт приложение:
#   windows  -> app/windows/native/opal_ffi.dll (+ pt/ — программы мостов из Tor Expert Bundle)
#   android  -> app/android/app/src/main/jniLibs/arm64-v8a/libopal_ffi.so
#
#   powershell -File tools/build-native.ps1 [-Target windows|android|all] [-Release]
#
# Пути инструментов — только ASCII (см. README): C:\dev\cache\{cargo,rustup}, C:\dev\android\sdk.

param(
    [ValidateSet('windows', 'android', 'all')] [string] $Target = 'windows',
    [switch] $Release,
    [switch] $DiagLog
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $env:CARGO_HOME) { $env:CARGO_HOME = 'C:\dev\cache\cargo' }
if (-not $env:RUSTUP_HOME) { $env:RUSTUP_HOME = 'C:\dev\cache\rustup' }
$env:Path = "$env:CARGO_HOME\bin;$env:Path"
$profileDir = if ($Release) { 'release' } else { 'debug' }
$cargoFlags = @('build', '-p', 'opal-ffi')
if ($Release) { $cargoFlags += '--release' }

function Invoke-Cargo([string[]] $flags) {
    Push-Location $root
    # cargo пишет ход сборки в stderr; при перенаправлении PowerShell 5.1 считает это
    # ошибкой и с 'Stop' обрывает скрипт. Судим только по коду выхода.
    $eap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & cargo @flags
        if ($LASTEXITCODE -ne 0) { throw "cargo завершился с кодом $LASTEXITCODE" }
    } finally {
        $ErrorActionPreference = $eap
        Pop-Location
    }
}

if ($Target -in 'windows', 'all') {
    Invoke-Cargo $cargoFlags
    $out = Join-Path $root 'app\windows\native'
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item (Join-Path $root "target\$profileDir\opal_ffi.dll") $out -Force
    # Уничтожение данных по договору камней (этап 2): консольная программа рядом с opal.exe.
    Copy-Item (Join-Path $root "target\$profileDir\opal-wipe.exe") $out -Force
    # Мосты: только lyrebird (obfs4, Snowflake, WebTunnel) и его pt_config.json.
    $pt = Join-Path $root 'target\pt\tor\pluggable_transports'
    if (Test-Path (Join-Path $pt 'pt_config.json')) {
        New-Item -ItemType Directory -Force (Join-Path $out 'pt') | Out-Null
        Copy-Item (Join-Path $pt 'pt_config.json'), (Join-Path $pt 'lyrebird.exe') (Join-Path $out 'pt') -Force
        # lyrebird — консольная программа: запущенная из Опала (у него нет консоли),
        # она открывает пустое окно терминала. Помечаем копию как оконную
        # (поле Subsystem в заголовке PE: 3 → 2) — окна нет, обмен через каналы
        # stdin/stdout с Arti работает как прежде. Подписи у файла нет, ломать нечего.
        $exe = Join-Path $out 'pt\lyrebird.exe'
        $bytes = [IO.File]::ReadAllBytes($exe)
        $sub = [BitConverter]::ToInt32($bytes, 0x3C) + 24 + 68
        if ($bytes[$sub] -eq 3 -and $bytes[$sub + 1] -eq 0) {
            $bytes[$sub] = 2
            [IO.File]::WriteAllBytes($exe, $bytes)
        } elseif ($bytes[$sub] -ne 2) {
            throw "lyrebird.exe: неожиданный Subsystem $($bytes[$sub])"
        }
    } else {
        Write-Warning "нет $pt — приложение будет без мостов (только Tor напрямую)"
    }
    Write-Host "windows: $out"
}

if ($Target -in 'android', 'all') {
    $sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { 'C:\dev\android\sdk' }
    $ndk = Get-ChildItem (Join-Path $sdk 'ndk') -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if (-not $ndk) { throw "нет NDK в $sdk\ndk" }
    $bin = Join-Path $ndk.FullName 'toolchains\llvm\prebuilt\windows-x86_64\bin'
    $api = 28
    $env:CC_aarch64_linux_android = Join-Path $bin "aarch64-linux-android$api-clang.cmd"
    $env:AR_aarch64_linux_android = Join-Path $bin 'llvm-ar.exe'
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $env:CC_aarch64_linux_android
    # Только библиотека: opal-wipe.exe нужен лишь на Windows.
    $androidFlags = $cargoFlags + @('--lib', '--target', 'aarch64-linux-android')
    # Журнал Tor в logcat — только для отладки на телефоне (см. ffi/src/diag.rs).
    if ($DiagLog) { $androidFlags += @('--features', 'diag-log') }
    Invoke-Cargo $androidFlags
    $out = Join-Path $root 'app\android\app\src\main\jniLibs\arm64-v8a'
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item (Join-Path $root "target\aarch64-linux-android\$profileDir\libopal_ffi.so") $out -Force
    # Мосты: lyrebird из Tor Expert Bundle для Android (aarch64). Android разрешает
    # запускать программы только из каталога нативных библиотек приложения, поэтому
    # lyrebird едет в APK под именем liblyrebird.so; pt_config.json — в assets, путь
    # к программе в нём подставляет MainActivity при запуске.
    $pt = Join-Path $root 'target\pt-android\tor\pluggable_transports'
    if (Test-Path (Join-Path $pt 'pt_config.json')) {
        Copy-Item (Join-Path $pt 'lyrebird') (Join-Path $out 'liblyrebird.so') -Force
        $assets = Join-Path $root 'app\android\app\src\main\assets'
        New-Item -ItemType Directory -Force $assets | Out-Null
        Copy-Item (Join-Path $pt 'pt_config.json') $assets -Force
    } else {
        Write-Warning "нет $pt — APK будет без мостов (только Tor напрямую)"
    }
    Write-Host "android: $out"
}
