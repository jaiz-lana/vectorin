$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path "$PSScriptRoot\..\..").Path
Set-Location $Root

Write-Host "==> Building Vectorin release binary (Windows)..."
cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$Dist = Join-Path $Root "dist"
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

$isccPath = $null
$cmd = Get-Command iscc -ErrorAction SilentlyContinue
if ($cmd) {
  $isccPath = $cmd.Source
} else {
  $defaultPath = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
  if (Test-Path $defaultPath) { $isccPath = $defaultPath }
}

if ($isccPath) {
  Write-Host "==> Building installer with Inno Setup ($isccPath)..."
  & $isccPath (Join-Path $Root "packaging\windows\vectorin.iss")
  if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
  Write-Host "==> Done: $Dist\Vectorin-Setup-0.0.1.exe"
} else {
  Copy-Item (Join-Path $Root "target\release\vectorin.exe") (Join-Path $Dist "vectorin.exe") -Force
  Write-Warning "Inno Setup (ISCC.exe) not found. Copied portable binary to $Dist\vectorin.exe"
}
