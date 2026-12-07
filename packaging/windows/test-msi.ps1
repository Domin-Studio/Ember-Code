<#
.SYNOPSIS
  Installs an Ember Code MSI for the current user, checks what it put where,
  then uninstalls it and checks that it's all gone. Meant for CI runners:
  it changes the current user's Start menu and installed programs.
#>
param([Parameter(Mandatory)] [string]$Msi)
$ErrorActionPreference = "Stop"
$msi = Resolve-Path $Msi
$dir = Join-Path $env:LOCALAPPDATA "Programs\Ember Code"
$exe = Join-Path $dir "ember.exe"
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Ember Code.lnk"
$uninstallKeys = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*"

function Assert($ok, $what) {
    if (-not $ok) { throw "FAILED: $what" }
    Write-Output "ok: $what"
}

function Invoke-Msiexec([string[]]$arguments) {
    $p = Start-Process msiexec.exe -ArgumentList $arguments -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "msiexec $($arguments -join ' ') exited with $($p.ExitCode)" }
}

Invoke-Msiexec @("/i", "`"$msi`"", "/qn", "/l*v", "`"$env:RUNNER_TEMP\msi-install.log`"")
Assert (Test-Path $exe) "ember.exe installed in $dir"
Assert ((Get-Item $exe).VersionInfo.ProductName -eq "Ember Code") "ember.exe carries its version info"
Assert (Test-Path $shortcut) "Start menu shortcut"
$entry = Get-ItemProperty $uninstallKeys | Where-Object { $_.DisplayName -eq "Ember Code" }
Assert ($null -ne $entry) "listed in Installed apps (per user)"
Assert (-not (Test-Path "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$($entry.PSChildName)")) "not installed for all users"

# What the in-app updater leaves behind after an update.
Set-Content -Path "$exe.old" -Value "previous version"

Invoke-Msiexec @("/x", "`"$msi`"", "/qn", "/l*v", "`"$env:RUNNER_TEMP\msi-uninstall.log`"")
Assert (-not (Test-Path $exe)) "ember.exe removed"
Assert (-not (Test-Path "$exe.old")) "the updater's backup removed"
Assert (-not (Test-Path $dir)) "install folder removed"
Assert (-not (Test-Path $shortcut)) "shortcut removed"
$entry = Get-ItemProperty $uninstallKeys | Where-Object { $_.DisplayName -eq "Ember Code" }
Assert ($null -eq $entry) "no longer listed in Installed apps"
