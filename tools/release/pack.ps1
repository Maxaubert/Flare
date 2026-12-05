# Builds the staging folder and runs vpk pack (decision D8). Fails when anything the app ships beside it is missing.
param(
  [Parameter(Mandatory)][string]$Version,
  [Parameter(Mandatory)][string]$Exe,
  [Parameter(Mandatory)][string]$Notes,
  [Parameter(Mandatory)][string]$Out,
  [string]$Stage = (Join-Path $env:TEMP 'flare-stage')
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
function Need([string]$p) { if (-not (Test-Path -LiteralPath $p)) { throw "missing: $p" }; return $p }
if (Test-Path -LiteralPath $Stage) { Remove-Item -Recurse -Force -LiteralPath $Stage }
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Copy-Item -LiteralPath (Need $Exe) -Destination (Join-Path $Stage 'Flare.exe')
foreach ($f in 'conpty.dll', 'OpenConsole.exe') {
  Copy-Item -LiteralPath (Need (Join-Path $root "crates\flare-term\bundled\x64\$f")) -Destination $Stage
}
# The Claude plugin: M6 D8, the app looks for <exe dir>\claude-plugin and ships it only when hooks\hooks.json exists.
$plugin = Need (Join-Path $root 'crates\flare-agent\claude-plugin')
Need (Join-Path $plugin 'hooks\hooks.json') | Out-Null
Copy-Item -Recurse -LiteralPath $plugin -Destination (Join-Path $Stage 'claude-plugin')
# Dictation (M8 Task 33): the speech engine folder, fetched at build time by tools/fetch-whisper.ps1 into vendor\whisper
# (gitignored), ships beside the app as whisper\ (the app looks there: FLARE_WHISPER_DIR's default, names.rs ENGINE_FOLDER).
# The fake stand-ins are never packed. The Parakeet host is built beside Flare.exe (cargo's target folder) and copied by name.
$dictationSeam = @(
  @{ Source = 'vendor/whisper'; Name = 'whisper' }
)
foreach ($d in $dictationSeam) {
  Copy-Item -Recurse -LiteralPath (Need (Join-Path $root $d.Source)) -Destination (Join-Path $Stage $d.Name)
}
$parakeetHost = Join-Path (Split-Path -Parent $Exe) 'flare-parakeet-host.exe'
Copy-Item -LiteralPath (Need $parakeetHost) -Destination (Join-Path $Stage 'flare-parakeet-host.exe')
# The MCP server (Surfaces stage 2): built beside Flare.exe, found by the app next to itself and handed to every shell as FLARE_MCP_EXE,
# which the bundled claude-plugin names as its server (flare-agent/claude-plugin/.claude-plugin/plugin.json).
$mcpServer = Join-Path (Split-Path -Parent $Exe) 'flare-mcp.exe'
Copy-Item -LiteralPath (Need $mcpServer) -Destination (Join-Path $Stage 'flare-mcp.exe')
# The Android device panel (Android plan PR A6): the emu host, built beside Flare.exe, and the agent helper jar the emu
# host pushes into an emulator. The jar is checked in (crates/flare-device/assets, rule 1369) and goes beside the emu
# host, where it looks first; it takes only a jar with the hash its build expects.
$emuHost = Join-Path (Split-Path -Parent $Exe) 'flare-emu-host.exe'
Copy-Item -LiteralPath (Need $emuHost) -Destination (Join-Path $Stage 'flare-emu-host.exe')
# The CPU temperature helper (rule 1485): Flare starts it elevated only when the person installs the helper, and it
# copies itself to %ProgramFiles%\Flare Helper. It ships beside Flare.exe like the emu host.
$tempHelper = Join-Path (Split-Path -Parent $Exe) 'flare-temp-helper.exe'
Copy-Item -LiteralPath (Need $tempHelper) -Destination (Join-Path $Stage 'flare-temp-helper.exe')
Copy-Item -LiteralPath (Need (Join-Path $root 'crates\flare-device\assets\flare-agent.jar')) -Destination (Join-Path $Stage 'flare-agent.jar')
foreach ($f in 'LICENSE', 'THIRD-PARTY-NOTICES.md') { Copy-Item -LiteralPath (Need (Join-Path $root $f)) -Destination $Stage }
vpk pack --packId Flare --packTitle Flare --packAuthors Max --packVersion $Version --packDir $Stage --mainExe Flare.exe --icon (Join-Path $root 'build\icon.ico') --shortcuts StartMenuRoot --aumid com.flare.terminal --runtime win-x64 --channel win --delta BestSpeed --releaseNotes $Notes --outputDir $Out
exit $LASTEXITCODE
