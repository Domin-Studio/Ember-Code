<#
.SYNOPSIS
  Measures Ember Code's time-to-interactive and keystroke-to-paint latency with
  its built-in trace (EMBER_TRACE, see crates/ember-ui/src/perf.rs).

.DESCRIPTION
  Each run copies -File to a temp folder, starts Ember Code on that copy with
  EMBER_TRACE and EMBER_TRACE_TYPE set, and waits for it to quit by itself.
  Ember Code types the characters into its own window (no keystrokes are sent
  to the desktop) and quits without saving. The copy is deleted afterwards.

  - Launch -> interactive: from just before this script starts the process
    until the first frame that shows the file has been painted.
  - Key -> painted: from the key reaching Ember Code until the editor has
    painted the change. The frame is presented right after that; the
    compositor and the display aren't included.

  -Check turns it into a smoke test for CI: it fails unless every run reports
  being interactive and every typed key. Numbers from debug builds mean nothing.

.EXAMPLE
  ./benches/trace-ember.ps1 -Runs 10 -Keys 200
#>
param(
    [int]$Runs = 10,
    [int]$Keys = 200,
    [string]$File = (Resolve-Path "$PSScriptRoot\..\crates\ember-ui\src\editor.rs"),
    [string]$Ember = "$PSScriptRoot\..\target\release\ember.exe",
    [int]$TimeoutSeconds = 120,
    [string]$Out = "$PSScriptRoot\results\$(Get-Date -Format yyyy-MM-dd)-ember-trace.csv",
    [switch]$Check
)

$ErrorActionPreference = "Stop"
[System.Threading.Thread]::CurrentThread.CurrentCulture = [cultureinfo]::InvariantCulture
if (-not (Test-Path $Ember)) { throw "Build Ember first: cargo build --release -p ember-app" }
$Ember = (Resolve-Path $Ember).Path

$rows = @()
for ($run = 1; $run -le $Runs; $run++) {
    $dir = Join-Path ([IO.Path]::GetTempPath()) "ember-trace-$([guid]::NewGuid())"
    New-Item -ItemType Directory $dir | Out-Null
    try {
        $copy = Join-Path $dir (Split-Path $File -Leaf)
        Copy-Item $File $copy
        $trace = Join-Path $dir "trace.jsonl"
        $env:EMBER_TRACE = $trace
        $env:EMBER_TRACE_TYPE = "$Keys"
        $launched = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $p = Start-Process $Ember -ArgumentList "`"$copy`"" -PassThru
        if (-not $p.WaitForExit($TimeoutSeconds * 1000)) {
            Stop-Process -Id $p.Id -Force
            throw "run ${run}: Ember Code didn't finish within $TimeoutSeconds s"
        }
        $events = @(Get-Content $trace -ErrorAction SilentlyContinue | ForEach-Object { $_ | ConvertFrom-Json })
        $interactive = $events | Where-Object { $_.event -eq "interactive" } | Select-Object -First 1
        $typing = $events | Where-Object { $_.event -eq "typing" } | Select-Object -Last 1
        $keyCount = @($events | Where-Object { $_.event -eq "key" }).Count
        if ($Check) {
            if (-not $interactive) { throw "run ${run}: no interactive event in the trace" }
            if ($keyCount -ne $Keys -or -not $typing -or $typing.count -ne $Keys) {
                throw "run ${run}: expected $Keys keys, the trace has $keyCount"
            }
            if ((Get-Content $copy -Raw) -ne (Get-Content $File -Raw)) { throw "run ${run}: the file was changed on disk" }
        }
        $row = [pscustomobject]@{
            run                 = $run
            launch_to_interactive_ms = if ($interactive) { $interactive.unix_ms - $launched } else { $null }
            process_to_interactive_ms = if ($interactive) { [math]::Round($interactive.since_start_ms, 1) } else { $null }
            keys                = $keyCount
            key_median_ms       = if ($typing) { $typing.median_ms } else { $null }
            key_p95_ms          = if ($typing) { $typing.p95_ms } else { $null }
            key_max_ms          = if ($typing) { $typing.max_ms } else { $null }
        }
        $rows += $row
        $row | Format-Table -HideTableHeaders | Out-String | ForEach-Object { $_.Trim() } | Write-Output
    } finally {
        Remove-Item Env:EMBER_TRACE, Env:EMBER_TRACE_TYPE -ErrorAction SilentlyContinue
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    }
}

if (-not $Check) {
    New-Item -ItemType Directory -Force (Split-Path $Out) | Out-Null
    $rows | Export-Csv -NoTypeInformation $Out
    Write-Output "Saved $Out"
}
$rows | Format-Table -AutoSize | Out-String | Write-Output
