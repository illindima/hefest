# Builds desktop\target\Hefest.exe, the app for Windows.
#
#   bundle.ps1            builds it
#   bundle.ps1 -Install   and puts it where `hefest ui` finds it
param([switch]$Install)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$target = 'x86_64-pc-windows-msvc'
cargo build --release --locked --target $target
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item "target\$target\release\hefest-app.exe" 'target\Hefest.exe' -Force
Write-Host "Built $PWD\target\Hefest.exe"
if ($Install) {
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\hefest\app'
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    $exe = Join-Path $dir 'Hefest.exe'
    # A running program cannot be overwritten, but it can be renamed out of the way.
    if (Test-Path $exe) {
        Remove-Item "$exe.old" -Force -ErrorAction SilentlyContinue
        Rename-Item $exe 'Hefest.exe.old' -Force
    }
    Copy-Item 'target\Hefest.exe' $exe
    Write-Host "Installed $exe; open it with: hefest ui"
}
