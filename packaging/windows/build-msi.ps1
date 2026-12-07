<#
.SYNOPSIS
  Builds the per-user Windows installer (Ember-Code-<version>-x64.msi).

.DESCRIPTION
  Needs WiX 5 (`dotnet tool install --global wix --version 5.0.2`; v6 changed its licence terms).
  The version comes from [workspace.package] in Cargo.toml.

.EXAMPLE
  ./packaging/windows/build-msi.ps1 -Exe target/release/ember.exe -Out dist
#>
param(
    [Parameter(Mandatory)] [string]$Exe,
    [string]$Out = "dist",
    [string]$Wix = "wix"
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path "$PSScriptRoot\..\.."
$version = (Select-String -Path "$root\Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
# MSI versions are numeric (major.minor.build); a pre-release suffix is dropped here.
$msiVersion = ($version -split '[-+]')[0]
New-Item -ItemType Directory -Force $Out | Out-Null
$msi = Join-Path (Resolve-Path $Out) "Ember-Code-$version-x64.msi"
& $Wix build "$PSScriptRoot\ember.wxs" -arch x64 `
    -d "Version=$msiVersion" `
    -d "Exe=$(Resolve-Path $Exe)" `
    -d "Icon=$root\packaging\icons\ember.ico" `
    -o $msi
if ($LASTEXITCODE -ne 0) { throw "wix build failed ($LASTEXITCODE)" }
Write-Output $msi
