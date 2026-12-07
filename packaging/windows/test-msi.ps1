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
$installer = New-Object -ComObject WindowsInstaller.Installer

# Products Windows Installer knows under the name "Ember Code", for the current
# user and for the whole machine. A per-user MSI has no Uninstall registry key:
# Installed apps lists it from the Windows Installer database instead.
# Context: 1 = per user (managed), 2 = per user, 4 = all users.
function Get-EmberProducts {
    @($installer.ProductsEx("", "", 7)) | Where-Object { $_.InstallProperty("ProductName") -eq "Ember Code" }
}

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
$products = @(Get-EmberProducts)
Assert ($products.Count -eq 1) "listed in Installed apps once"
Assert ($products[0].Context() -eq 2) "installed for this user only, not for all users"

# What the in-app updater leaves behind after an update.
Set-Content -Path "$exe.old" -Value "previous version"

Invoke-Msiexec @("/x", "`"$msi`"", "/qn", "/l*v", "`"$env:RUNNER_TEMP\msi-uninstall.log`"")
Assert (-not (Test-Path $exe)) "ember.exe removed"
Assert (-not (Test-Path "$exe.old")) "the updater's backup removed"
Assert (-not (Test-Path $dir)) "install folder removed"
Assert (-not (Test-Path $shortcut)) "shortcut removed"
Assert (@(Get-EmberProducts).Count -eq 0) "no longer listed in Installed apps"
