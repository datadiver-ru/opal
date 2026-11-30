# Нарезка иконок Опала из исходника art/opal-source.webp (прозрачный фон).
# Запуск: powershell -NoProfile -ExecutionPolicy Bypass -File tools\make-icons.ps1
# Результат: art/icon/opal-<N>.png и art/icon/opal.ico (Windows, 16..256).
param(
  [string]$Source = (Join-Path $PSScriptRoot '..\art\opal-source.webp'),
  [string]$OutDir = (Join-Path $PSScriptRoot '..\art\icon'),
  [double]$Fill = 0.92   # доля кадра под камень: остальное — воздух по краям
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName PresentationCore, WindowsBase

New-Item -ItemType Directory -Force $OutDir | Out-Null
$fs = [IO.File]::OpenRead((Resolve-Path $Source))
$src = [Windows.Media.Imaging.BitmapDecoder]::Create($fs, 'PreservePixelFormat', 'OnLoad').Frames[0]
$fs.Close()

function Render([int]$size) {
  $dv = New-Object Windows.Media.DrawingVisual
  [Windows.Media.RenderOptions]::SetBitmapScalingMode($dv, 'HighQuality')
  $dc = $dv.RenderOpen()
  $inner = $size * $Fill
  $off = ($size - $inner) / 2
  $dc.DrawImage($src, (New-Object Windows.Rect($off, $off, $inner, $inner)))
  $dc.Close()
  $rtb = New-Object Windows.Media.Imaging.RenderTargetBitmap($size, $size, 96, 96, [Windows.Media.PixelFormats]::Pbgra32)
  $rtb.Render($dv)
  return $rtb
}

function SavePng($bmp, [string]$path) {
  $enc = New-Object Windows.Media.Imaging.PngBitmapEncoder
  $enc.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($bmp))
  $out = [IO.File]::Create($path); $enc.Save($out); $out.Close()
}

$sizes = 1024, 512, 256, 192, 180, 128, 96, 64, 48, 32, 24, 16
foreach ($s in $sizes) { SavePng (Render $s) (Join-Path $OutDir "opal-$s.png") }

# ICO: каталог + PNG-кадры (поддерживается Windows Vista и новее).
$icoSizes = 16, 24, 32, 48, 64, 128, 256
$frames = foreach ($s in $icoSizes) { ,[IO.File]::ReadAllBytes((Join-Path $OutDir "opal-$s.png")) }
$ms = New-Object IO.MemoryStream
$bw = New-Object IO.BinaryWriter($ms)
$bw.Write([uint16]0); $bw.Write([uint16]1); $bw.Write([uint16]$icoSizes.Count)
$offset = 6 + 16 * $icoSizes.Count
for ($i = 0; $i -lt $icoSizes.Count; $i++) {
  $s = $icoSizes[$i]; $b = if ($s -ge 256) { 0 } else { $s }
  $bw.Write([byte]$b); $bw.Write([byte]$b); $bw.Write([byte]0); $bw.Write([byte]0)
  $bw.Write([uint16]1); $bw.Write([uint16]32)
  $bw.Write([uint32]$frames[$i].Length); $bw.Write([uint32]$offset)
  $offset += $frames[$i].Length
}
foreach ($f in $frames) { $bw.Write($f) }
$bw.Flush()
[IO.File]::WriteAllBytes((Join-Path $OutDir 'opal.ico'), $ms.ToArray())
"готово: $($sizes.Count) PNG + opal.ico в $OutDir"
