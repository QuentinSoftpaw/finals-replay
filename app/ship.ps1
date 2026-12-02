# Build and drop a new side-by-side build in dist\builds\<time>, leaving older
# builds (and whichever one is running) untouched. dist\ itself is refreshed
# only when its exe isn't in use. -Installer also builds the NSIS installer
# (Start menu entry, uninstaller) into the same folder.
param([string]$Notes = "", [switch]$Installer)
Set-Location $PSScriptRoot
# cargo reports progress on stderr: judge it by its exit code only.
$ErrorActionPreference = "Continue"
cargo build --release 2>&1 | ForEach-Object { "$_" } | Select-String "^(error|warning: unused)"
if ($LASTEXITCODE -ne 0) { throw "build failed" }
$ErrorActionPreference = "Stop"
$stamp = Get-Date -Format "yyyy-MM-dd_HHmm"
$out = Join-Path $PSScriptRoot "..\dist\builds\$stamp"
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item target\release\finals-replay.exe (Join-Path $out "Finals Replay.exe")
Copy-Item target\release\hud-replay.exe (Join-Path $out "hud-replay.exe")
if ($Notes) { Set-Content -Encoding utf8 (Join-Path $out "CHANGES.txt") $Notes }
foreach ($f in @(@("finals-replay.exe", "Finals Replay.exe"), @("hud-replay.exe", "hud-replay.exe"))) {
    try { Copy-Item "target\release\$($f[0])" (Join-Path $PSScriptRoot "..\dist\$($f[1])") -Force -ErrorAction Stop } catch { Write-Host "dist\$($f[1]) in use; left as is" }
}
if ($Installer) {
    $ErrorActionPreference = "Continue"
    cargo tauri build 2>&1 | ForEach-Object { "$_" } | Select-String "^(error|warning: unused)|Finished .* bundle"
    if ($LASTEXITCODE -ne 0) { throw "installer build failed" }
    $ErrorActionPreference = "Stop"
    Get-ChildItem target\release\bundle\nsis\*-setup.exe | Sort-Object LastWriteTime | Select-Object -Last 1 | Copy-Item -Destination $out
}
Write-Host "built $out"
