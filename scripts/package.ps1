$ErrorActionPreference = "Stop"

$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

# Short target path: deeply nested deps + long workspace paths can overflow
# rustc's command line on Windows after a clean build.
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = "C:\tmp\rzp-target" }
if (-not $env:RUST_MIN_STACK) { $env:RUST_MIN_STACK = "67108864" }
$TargetDir = $env:CARGO_TARGET_DIR

Write-Host "== cargo build --release =="
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

$Dll = Join-Path $Root "vendor\pdfium\lib\pdfium.dll"
if (-not (Test-Path $Dll)) {
    Write-Host "pdfium.dll missing, provisioning..."
    & (Join-Path $PSScriptRoot "get-pdfium.ps1")
}

$Dist = Join-Path $Root "dist\RzPdfEditor"
if (Test-Path $Dist) { Remove-Item $Dist -Recurse -Force }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

Copy-Item (Join-Path $TargetDir "release\RzPdfEditor.exe") $Dist
Copy-Item $Dll (Join-Path $Dist "pdfium.dll")

# ---- LICENSES/ : license files for direct deps + full third-party list ----
$LicDir = Join-Path $Root "LICENSES"
New-Item -ItemType Directory -Force -Path $LicDir | Out-Null
Get-ChildItem $LicDir -File -ErrorAction SilentlyContinue | Remove-Item -Force

$metadata = cargo metadata --format-version 1 | ConvertFrom-Json
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$srcRoot = Join-Path $cargoHome "registry\src"
$direct = @(
    "slint", "pdfium-render", "lopdf", "p12-keystore", "rsa", "sha2", "image",
    "rfd", "windows", "windows-core", "serde", "serde_json", "dirs", "thiserror", "pkcs8"
)
foreach ($name in $direct) {
    $pkg = $metadata.packages | Where-Object { $_.name -eq $name } |
        Sort-Object { [version]$_.version } -Descending | Select-Object -First 1
    if (-not $pkg) { continue }
    $pkgDir = Join-Path $srcRoot (Join-Path (Split-Path -Leaf (Split-Path -Parent $pkg.manifest_path)) "$($pkg.name)-$($pkg.version)")
    if (-not (Test-Path $pkgDir)) { $pkgDir = Split-Path -Parent $pkg.manifest_path }
    $lic = Get-ChildItem $pkgDir -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING)' } |
        Select-Object -First 1
    if ($lic) {
        Copy-Item $lic.FullName (Join-Path $LicDir "$name-$($pkg.version)-$($lic.Name)")
        Write-Host "license: $name -> $($lic.Name)"
    } else {
        # Some crates declare their license only in Cargo metadata.
        @"
$name $($pkg.version)
License: $($pkg.license)
Repository: $($pkg.repository)
SPDX license expression as declared in the crate metadata (no LICENSE file shipped in the crate package).
"@ | Set-Content -Path (Join-Path $LicDir "$name-$($pkg.version)-LICENSE.txt") -Encoding utf8
        Write-Host "license notice: $name (metadata)"
    }
}

# PDFium binary license (BSD-style, Chromium PDFium via pdfium-binaries)
$VendorLic = Get-ChildItem (Join-Path $Root "vendor\pdfium") -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^(LICENSE|LICENCE|COPYING)' } | Select-Object -First 1
if ($VendorLic) {
    Copy-Item $VendorLic.FullName (Join-Path $LicDir "pdfium-$($VendorLic.Name)")
} else {
    @"
PDFium (Chromium open-source PDF library), binary from bblanchon/pdfium-binaries.
License: BSD-style (https://pdfium.googlesource.com/pdfium/+/main/LICENSES).
The PDFium source is licensed under the BSD-style license reproduced at
https://pdfium.googlesource.com/pdfium/+/main/LICENSES
"@ | Set-Content -Path (Join-Path $LicDir "pdfium-LICENSE.txt") -Encoding utf8
}

$lines = $metadata.packages | Sort-Object name |
    ForEach-Object { "$($_.name) $($_.version) - $($_.license)" }
@"
RzPdfEditor third-party dependencies (from Cargo.lock at package time).
License expressions are SPDX identifiers as declared by each crate.

$($lines -join "`r`n")
"@ | Set-Content -Path (Join-Path $LicDir "THIRD-PARTY-LICENSES.txt") -Encoding utf8

Copy-Item $LicDir (Join-Path $Dist "LICENSES") -Recurse

Write-Host "== packaged =="
Get-ChildItem $Dist -Recurse -File | ForEach-Object {
    $_.FullName.Substring($Dist.Length + 1)
}
Write-Host "Done: $Dist"
