# Builds the Crosslink mod and zips it for installing through ksamods-desktop:
# target/crosslink-mod.zip with crosslink/mod.toml and crosslink/bin/crosslink_mod.dll.
Set-Location (Join-Path $PSScriptRoot '..')
cargo build --release -p crosslink-mod
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
# After cargo: PowerShell 5.1 would treat cargo's progress on stderr as an error.
$ErrorActionPreference = 'Stop'
$stage = 'target/mod-stage'
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force "$stage/crosslink/bin" | Out-Null
Copy-Item crates/crosslink-mod/mod.toml "$stage/crosslink/"
Copy-Item target/release/crosslink_mod.dll "$stage/crosslink/bin/"
Compress-Archive -Force -Path "$stage/crosslink" -DestinationPath target/crosslink-mod.zip
Get-Item target/crosslink-mod.zip | Select-Object FullName, Length
