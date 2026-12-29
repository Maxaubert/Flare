# The release notes for a tag: the version's own section of CHANGELOG.md (issue #502, rule 2031). Without one, GitHub's
# generated notes, or the one sentence the parser treats as "no notes".
param(
  [Parameter(Mandatory)][string]$Tag,
  [Parameter(Mandatory)][string]$Out,
  [string]$Changelog = (Join-Path $PSScriptRoot '../../CHANGELOG.md')
)
$ErrorActionPreference = 'Continue'
$body = $null
if (Test-Path -LiteralPath $Changelog) {
  $heading = '^## ' + [regex]::Escape(($Tag -replace '^v', '')) + '\s*$'
  $mine = $false
  $body = (@(foreach ($line in [System.IO.File]::ReadAllLines((Resolve-Path -LiteralPath $Changelog)) ) {
    if ($line -match '^## ') { $mine = $line -match $heading } elseif ($mine) { $line }
  }) -join "`n").Trim()
}
if ([string]::IsNullOrWhiteSpace($body)) { try {
  # gh prints the notes as many lines, which PowerShell keeps as an array; join them with line breaks (rule 1341), or
  # WriteAllText joins them with spaces and the notes lose every heading and bullet.
  $body = (gh api -X POST "repos/$env:GITHUB_REPOSITORY/releases/generate-notes" -f "tag_name=$Tag" --jq .body) -join "`n"
  if ($LASTEXITCODE -ne 0) { $body = $null }
} catch { $body = $null } }
if ([string]::IsNullOrWhiteSpace($body)) { $body = 'No notes were published with this release.' }
[System.IO.File]::WriteAllText($Out, $body, (New-Object System.Text.UTF8Encoding($false)))
Get-Content -LiteralPath $Out -TotalCount 5
exit 0
