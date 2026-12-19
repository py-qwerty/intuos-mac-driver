# Empaqueta la versión de Windows en dist/Intuos-Driver-Windows.zip.
# Uso (en Windows, desde la carpeta del proyecto, tras `cargo build --release`):
#   powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1
$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

$out = "dist/Intuos Driver"
if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force -Path $out | Out-Null

# El ejecutable se llama como el proyecto; en el .zip, con un nombre claro.
Copy-Item "target/release/intuos-mac-driver.exe" "$out/Intuos Driver.exe"
Copy-Item "docs/windows.md" "$out/LEEME.md"
Copy-Item "LICENSE" "$out/LICENSE.txt"

$zip = "dist/Intuos-Driver-Windows.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $out -DestinationPath $zip
Write-Host "Listo: $zip"
