# SPDX-License-Identifier: Apache-2.0 OR MIT
#
# tools/try_program.sh for Windows, in the PowerShell that comes with it:
#
#   tools/try_program.ps1 PLATFORM OUT
#
# The files first get the mark that a browser gives them. Only a person at a screen can see
# the warning of SmartScreen (docs/checks.md).
param([string] $Platform, [string] $Out)
$ErrorActionPreference = 'Stop'

New-Item -ItemType Directory -Force $Out | Out-Null
$Out = (Resolve-Path $Out).Path
$root = (Get-Location).Path
$lines = Get-Content "$root/trial/$Platform"

$work = Join-Path $env:TEMP ([guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
Set-Location $work
Copy-Item "$root/programs/*" .
Get-ChildItem | ForEach-Object { Set-Content $_ -Stream Zone.Identifier "[ZoneTransfer]`r`nZoneId=3" }

function Run([scriptblock] $Command) {
    & $Command
    if ($LASTEXITCODE -ne 0) { throw "FAILED: exit $LASTEXITCODE from $Command" }
}

if ((Invoke-Expression $lines[0]) -ne $true) { throw 'FAILED: the check of the page refuses the archive' }
Run { Invoke-Expression ($lines[1..($lines.Count - 1)] -join "`n") }
Get-ChildItem
"signature: $((Get-AuthenticodeSignature everygraph.exe).Status)"
"streams: $((Get-Item everygraph.exe -Stream *).Stream)"
Run { .\everygraph ingest "$root/trial/small.csv" --out "$work/small.eg" }
Run { .\everygraph run pagerank "$work/small.eg" --out "$Out/pagerank.csv" }
Run { .\everygraph run components "$work/small.eg" --out "$Out/components.csv" }

Set-Location $work
Get-ChildItem *.zip | ForEach-Object { Add-Content $_ 'x' }
if ((Invoke-Expression $lines[0]) -ne $false) { throw 'FAILED: the check passes a damaged archive' }
