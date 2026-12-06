# Builds the Session bridge plugin: a folder and a zip to install in Flare (Settings, Plugins, Install from file).
# It installs nothing and starts nothing. Usage: pwsh crates\flare-session-bridge\pack.ps1 [-Out <folder>]
# It builds into CARGO_TARGET_DIR when set (Flare's shared target), else the checkout's target.
param([string]$Out = '')
$ErrorActionPreference = 'Stop'
$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
cargo build --release -p flare-session-bridge --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$exe = Join-Path $target 'release\flare-session-bridge.exe'
if (-not $Out) { $Out = Join-Path $target 'session-bridge-plugin' }
$folder = Join-Path $Out 'session-bridge'
New-Item -ItemType Directory -Force $folder | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'plugin\plugin.json') $folder -Force
Copy-Item $exe $folder -Force
$zip = Join-Path $Out 'session-bridge.zip'
if (Test-Path $zip) { Remove-Item $zip -Force }
Compress-Archive -Path (Join-Path $folder '*') -DestinationPath $zip
Write-Host "Plugin folder: $folder"
Write-Host "Plugin zip:    $zip"
