# Provision libpdfium.dll (Windows x64) into vendor/pdfium/lib/.
# Source: bblanchon/pdfium-binaries GitHub releases (BSD-style license).
# Pin a release by setting $Tag below, e.g. "chromium/7885"; empty = latest.
$ErrorActionPreference = "Stop"

$Tag = ""
$Repo = "bblanchon/pdfium-binaries"
$WantedAsset = "pdfium-win-x64.tgz"  # upstream renamed win32-x64 -> win-x64

$Root = Split-Path -Parent $PSScriptRoot
$VendorDir = Join-Path $Root "vendor\pdfium"
$LibDir = Join-Path $VendorDir "lib"
$DllPath = Join-Path $LibDir "pdfium.dll"
New-Item -ItemType Directory -Force -Path $LibDir | Out-Null

if ($Tag) {
    $Url = "https://github.com/$Repo/releases/download/$([uri]::EscapeDataString($Tag))/$WantedAsset"
} else {
    $headers = @{ "User-Agent" = "RzPdfEditor get-pdfium" }
    $release = Invoke-RestMethod -Headers $headers `
        -Uri "https://api.github.com/repos/$Repo/releases/latest"
    $foundAsset = $release.assets | Where-Object { $_.name -eq $WantedAsset } | Select-Object -First 1
    if (-not $foundAsset) { throw "Release asset $WantedAsset not found in latest $Repo release." }
    $Url = $foundAsset.browser_download_url
    Write-Host "Using $Repo release $($release.tag_name)"
}

$Archive = Join-Path $VendorDir $WantedAsset
Write-Host "Downloading $Url"
Invoke-WebRequest -Uri $Url -OutFile $Archive -Headers @{ "User-Agent" = "RzPdfEditor get-pdfium" }

Write-Host "Extracting..."
& tar -xzf $Archive -C $VendorDir
if ($LASTEXITCODE -ne 0) { throw "tar extraction failed." }

$Extracted = Join-Path $VendorDir "lib\pdfium.dll"
if (-not (Test-Path $Extracted)) {
    # Some archives nest under a folder; find the dll.
    $found = Get-ChildItem -Path $VendorDir -Recurse -Filter "pdfium.dll" | Select-Object -First 1
    if (-not $found) { throw "pdfium.dll not found after extraction." }
    $Extracted = $found.FullName
}
if ($Extracted -ne $DllPath) {
    Copy-Item $Extracted $DllPath -Force
}
Remove-Item $Archive -Force
Write-Host "PDFium ready: $DllPath"
