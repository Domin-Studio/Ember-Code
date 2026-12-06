<#
.SYNOPSIS
  Compares Ember Code and VS Code: time until the window exists, and memory
  (working set of all the editor's processes) after an idle period.

.DESCRIPTION
  VS Code runs as a separate instance with a throwaway profile
  (--user-data-dir / --extensions-dir in a temp folder) and extensions
  disabled, so a VS Code window you already have open is never touched.
  Only processes started by this script (recognised by that temp folder) are
  stopped. If VS Code is already running, its program files are in the OS
  cache, so its start-up time here is a "warm" number; the same applies to
  Ember Code after its first run. Run 1 of each is reported but treat it as
  the cold run.

.EXAMPLE
  ./benches/compare-vscode.ps1 -Folder "D:\Ember Code\Ember-Code" -Runs 5
#>
param(
    [string]$Folder = (Resolve-Path "$PSScriptRoot\.."),
    [int]$Runs = 5,
    [int]$IdleSeconds = 10,
    [string]$Ember = (Resolve-Path "$PSScriptRoot\..\target\release\ember.exe"),
    [string]$Code = (@("$env:LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe", "$env:ProgramFiles\Microsoft VS Code\Code.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1),
    [string]$Out = "$PSScriptRoot\results\$(Get-Date -Format yyyy-MM-dd)-ember-vs-vscode.csv"
)

$ErrorActionPreference = "Stop"
# Write numbers with "." decimals whatever the Windows region settings are.
[System.Threading.Thread]::CurrentThread.CurrentCulture = [cultureinfo]::InvariantCulture
if (-not (Test-Path $Ember)) { throw "Build Ember first: cargo build --release -p ember-app" }
if (-not $Code) { throw "VS Code (Code.exe) not found" }

function Get-TreeProcesses([int]$RootId) {
    $all = Get-CimInstance Win32_Process
    $ids = [System.Collections.Generic.HashSet[int]]::new()
    [void]$ids.Add($RootId)
    do {
        $added = $false
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId) -and -not $ids.Contains([int]$p.ProcessId)) {
                [void]$ids.Add([int]$p.ProcessId); $added = $true
            }
        }
    } while ($added)
    $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}

function Get-MarkedProcesses([string]$Marker) {
    Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($Marker) }
}

function Measure-WorkingSetMB($procs) {
    $sum = 0
    foreach ($p in $procs) {
        $gp = Get-Process -Id $p.ProcessId -ErrorAction SilentlyContinue
        if ($gp) { $sum += $gp.WorkingSet64 }
    }
    [math]::Round($sum / 1MB, 1)
}

$rows = @()
for ($i = 1; $i -le $Runs; $i++) {
    # --- Ember Code
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $p = Start-Process $Ember -ArgumentList "`"$Folder`"" -PassThru
    while ($sw.ElapsedMilliseconds -lt 30000) { $p.Refresh(); if ($p.MainWindowHandle -ne 0) { break }; Start-Sleep -Milliseconds 5 }
    $window = $sw.ElapsedMilliseconds
    Start-Sleep -Seconds $IdleSeconds
    $tree = Get-TreeProcesses $p.Id
    $rows += [pscustomobject]@{ editor = "Ember Code"; run = $i; window_ms = $window; working_set_mb = (Measure-WorkingSetMB $tree); processes = @($tree).Count }
    foreach ($t in $tree) { Stop-Process -Id $t.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2

    # --- VS Code, isolated profile
    $tmp = Join-Path $env:TEMP "ember-bench-vscode-$([guid]::NewGuid().ToString('N').Substring(0,8))"
    New-Item -ItemType Directory -Path "$tmp\data", "$tmp\ext" | Out-Null
    $codeArgs = @("--user-data-dir", "`"$tmp\data`"", "--extensions-dir", "`"$tmp\ext`"", "--disable-extensions",
              "--disable-workspace-trust", "--skip-welcome", "--skip-release-notes", "--new-window", "`"$Folder`"")
    $sw = [Diagnostics.Stopwatch]::StartNew()
    Start-Process $Code -ArgumentList $codeArgs | Out-Null
    $window = $null
    while ($sw.ElapsedMilliseconds -lt 60000) {
        $main = Get-MarkedProcesses $tmp | ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue } | Where-Object { $_.MainWindowHandle -ne 0 }
        if ($main) { $window = $sw.ElapsedMilliseconds; break }
        Start-Sleep -Milliseconds 5
    }
    Start-Sleep -Seconds $IdleSeconds
    $procs = Get-MarkedProcesses $tmp
    $rows += [pscustomobject]@{ editor = "VS Code"; run = $i; window_ms = $window; working_set_mb = (Measure-WorkingSetMB $procs); processes = @($procs).Count }
    # Stop only the instance this script started.
    foreach ($q in (Get-MarkedProcesses $tmp)) { Stop-Process -Id $q.ProcessId -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}

New-Item -ItemType Directory -Force -Path (Split-Path $Out) | Out-Null
$rows | Export-Csv -NoTypeInformation -Path $Out
$rows | Format-Table -AutoSize
foreach ($e in "Ember Code", "VS Code") {
    $warm = $rows | Where-Object { $_.editor -eq $e -and $_.run -gt 1 }
    $w = ($warm.window_ms | Sort-Object)[[int][math]::Floor($warm.Count / 2)]
    $m = ($warm.working_set_mb | Sort-Object)[[int][math]::Floor($warm.Count / 2)]
    "{0}: median (runs 2+) window {1} ms, memory {2} MB" -f $e, $w, $m
}
"Saved $Out"
