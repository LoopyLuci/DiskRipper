# DiskRipper Packaging Script for Windows
# Builds the native egui app + CLI and produces a versioned zip archive
# with checksums. (An MSI would additionally require WiX; the zip contains
# DiskRipper.exe, diskripper.exe, mcp-server/, the raw-disc PowerShell
# helper, LICENSE and README. It then extracts the zip and self-checks the
# packaged CLI, GUI, API smoke and an MCP hardware_demo tool call.)

param(
    [string]$Version = ""
)

$ErrorActionPreference = "Stop"

$ProjectRoot = Split-Path -Parent $PSScriptRoot
Set-Location $ProjectRoot

if ([string]::IsNullOrEmpty($Version)) {
    $CargoToml = Join-Path $ProjectRoot "Cargo.toml"
    $VersionLine = Get-Content $CargoToml | Where-Object { $_ -match '^version\s*=' } | Select-Object -First 1
    $Version = ($VersionLine -split '"')[1]
}

$Arch = if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -match 'Arm64') { "arm64" } else { "x64" }
$DistDir = Join-Path $ProjectRoot "dist\DiskRipper-$Version-windows-$Arch"

Write-Host "=== DiskRipper v$Version (windows/$Arch) ===" -ForegroundColor Green
if (Test-Path $DistDir) { Remove-Item -Recurse -Force $DistDir }
New-Item -ItemType Directory -Force -Path (Join-Path $DistDir "scripts") | Out-Null

Write-Host "Building release binaries..." -ForegroundColor Yellow
cargo build --release -p diskripper-app -p diskripper-core
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$GuiBin = Join-Path $ProjectRoot "target\release\diskripper-app.exe"
$CliBin = Join-Path $ProjectRoot "target\release\diskripper.exe"
if (-not (Test-Path $GuiBin)) { throw "missing GUI binary: $GuiBin" }
if (-not (Test-Path $CliBin)) { throw "missing CLI binary: $CliBin" }

Copy-Item $GuiBin (Join-Path $DistDir "DiskRipper.exe")
Copy-Item $CliBin (Join-Path $DistDir "diskripper.exe")

# Windows raw-disc PowerShell helper (searched next to the exe and in
# scripts/raw.ps1 relative to the exe by the core reader).
Copy-Item (Join-Path $ProjectRoot "scripts\raw.ps1") $DistDir
Copy-Item (Join-Path $ProjectRoot "scripts\raw.ps1") (Join-Path $DistDir "scripts")

# MCP server (bundled so `diskripper mcp` works from the extracted archive).
New-Item -ItemType Directory -Force -Path (Join-Path $DistDir "mcp-server") | Out-Null
Copy-Item (Join-Path $ProjectRoot "packages\mcp-server\cli.js") (Join-Path $DistDir "mcp-server\cli.js")
Copy-Item (Join-Path $ProjectRoot "packages\mcp-server\package.json") (Join-Path $DistDir "mcp-server\package.json")

Copy-Item (Join-Path $ProjectRoot "LICENSE") $DistDir
Copy-Item (Join-Path $ProjectRoot "README.md") $DistDir

$ZipName = "DiskRipper-$Version-windows-$Arch.zip"
$ZipPath = Join-Path $ProjectRoot "dist\$ZipName"
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path $DistDir -DestinationPath $ZipPath
Write-Host "Created $ZipPath" -ForegroundColor Green

$ChecksumFile = Join-Path $ProjectRoot "dist\checksums.txt"
if (Test-Path $ChecksumFile) { Remove-Item -Force $ChecksumFile }
$hash = Get-FileHash $ZipPath -Algorithm SHA256
"$($hash.Hash.ToLower())  $ZipName" | Out-File -FilePath $ChecksumFile -Encoding ascii

# Self-check the extracted archive, not just the build tree.
Write-Host "Self-checking extracted archive..." -ForegroundColor Yellow
$CheckDir = Join-Path $env:TEMP ("diskripper-pkg-" + [guid]::NewGuid().ToString("N"))
Expand-Archive -Path $ZipPath -DestinationPath $CheckDir -Force
$Root = Join-Path $CheckDir (Split-Path $DistDir -Leaf)

& "$Root\diskripper.exe" --version
if ($LASTEXITCODE -ne 0) { throw "CLI --version failed" }
& "$Root\diskripper.exe" --mock-hardware hardware demo
if ($LASTEXITCODE -ne 0) { throw "mock demo failed" }
if (-not (Test-Path (Join-Path $Root "mcp-server\cli.js"))) { throw "MCP server missing from archive" }
if (-not (Test-Path (Join-Path $Root "DiskRipper.exe"))) { throw "GUI missing from archive" }

if (Get-Command python -ErrorAction SilentlyContinue) {
  python (Join-Path $ProjectRoot "scripts\api_smoke.py") "$Root\diskripper.exe"
  if ($LASTEXITCODE -ne 0) { throw "API smoke failed" }
} else {
  Write-Warning "python not found; skipping API smoke"
}

$initialize = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"pkg","version":"1"}}}'
$call = '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"hardware_demo","arguments":{}}}'
$mcpOut = @($initialize, $call) | & "$Root\diskripper.exe" mcp 2>&1
$mcpText = $mcpOut -join "`n"
if ($LASTEXITCODE -ne 0 -or $mcpText -notmatch '"name":"diskripper"' -or $mcpText -notmatch '"passed":true') {
  Write-Host $mcpText
  throw "MCP wrapper smoke failed"
}
Remove-Item -Recurse -Force $CheckDir
Write-Host "Archive self-check OK (CLI, GUI, API, MCP)" -ForegroundColor Green

Write-Host ""
Write-Host "=== Packaging complete: dist/ ===" -ForegroundColor Green
Get-ChildItem -Path (Join-Path $ProjectRoot "dist") | Format-Table Name, Length, LastWriteTime
Get-Content $ChecksumFile
