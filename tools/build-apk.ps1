# Собирает APK Опала для arm64 (Pixel и любые современные телефоны).
#
#   powershell -File tools/build-apk.ps1 [-SkipNative]
#
# Все пути инструментов — ASCII (кириллический профиль ломает Gradle):
# JDK 17 — C:\dev\tools\jdk17, SDK — C:\dev\android\sdk, кеши — C:\dev\cache.
# Отладочный ключ подписи — C:\dev\cache\android-user\debug.keystore: обновления APK
# ставятся поверх только с тем же ключом, поэтому эту папку не удалять.

param([switch] $SkipNative)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

$env:JAVA_HOME = 'C:\dev\tools\jdk17'
$env:ANDROID_HOME = 'C:\dev\android\sdk'
$env:ANDROID_SDK_ROOT = $env:ANDROID_HOME
$env:ANDROID_USER_HOME = 'C:\dev\cache\android-user'
$env:GRADLE_USER_HOME = 'C:\dev\cache\gradle'
$env:PUB_CACHE = 'C:\dev\cache\pub'
$env:Path = "C:\dev\tools\flutter\bin;$env:JAVA_HOME\bin;$env:Path"
# JDK создаёт служебный сокет (AF_UNIX) во временной папке; в кириллическом профиле
# это падает с «Unable to establish loopback connection». Даём ASCII-папку.
$tmp = 'C:\dev\cache\tmp'
New-Item -ItemType Directory -Force $tmp | Out-Null
$env:TEMP = $tmp
$env:TMP = $tmp
$env:JAVA_TOOL_OPTIONS = "-Djava.io.tmpdir=$tmp -Djdk.net.unixdomain.tmpdir=$tmp"

function Run([string] $what, [scriptblock] $cmd) {
    Write-Host "== $what"
    $eap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $cmd
        if ($LASTEXITCODE -ne 0) { throw "$what — код $LASTEXITCODE" }
    } finally { $ErrorActionPreference = $eap }
}

if (-not $SkipNative) {
    Run 'движок (Rust)' { & (Join-Path $PSScriptRoot 'build-native.ps1') -Target android -Release }
}
Push-Location (Join-Path $root 'app')
try {
    Run 'Android-движок Flutter' { flutter precache --android }
    Run 'APK' { flutter build apk --release --target-platform android-arm64 }
} finally { Pop-Location }

$apk = Join-Path $root 'app\build\app\outputs\flutter-apk\app-release.apk'
Write-Host ("готово: {0} ({1:N1} МБ)" -f $apk, ((Get-Item $apk).Length / 1MB))
