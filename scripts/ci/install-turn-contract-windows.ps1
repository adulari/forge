# Installs only the exact certified Windows build; leaves configuration untouched.
[CmdletBinding()]
param([string]$InstallDir = 'D:\aiclis\forge')
$ErrorActionPreference = 'Stop'
$Repo = 'Trochez/forge'
$Run = '50558454410'
$Source = '8afa552d451b52068665cd9158a8fdcd32fff1d3'
$WorkflowCommit = '538555ed3d297777ad3b250df4ae5290e28c3156'
$Artifact = 'forge-windows-x64-turn-contract-8afa552'
$Target = Join-Path $InstallDir 'forge.exe'
if (-not (Test-Path -LiteralPath $Target -PathType Leaf)) { throw 'Existing installation not found' }
$gh = (Get-Command gh.exe -ErrorAction Stop).Source
$runJson = & $gh run view $Run --repo $Repo --json conclusion,status,headSha
if ($LASTEXITCODE -ne 0) { throw 'Cannot verify CI run' }
$ci = $runJson | ConvertFrom-Json
if ($ci.status -ne 'completed' -or $ci.conclusion -ne 'success' -or $ci.headSha -ne $WorkflowCommit) { throw 'Exact CI run is not certified' }
function Assert-ForgeClosed {
    if (Get-Process -Name forge -ErrorAction SilentlyContinue) { throw 'Forge process active; close it before installation' }
}
function Assert-Smoke([string]$Exe) {
    $version = (& $Exe --version | Out-String).Trim()
    if ($LASTEXITCODE -ne 0 -or $version -ne 'forge 2.31.0') { throw 'Version smoke failed' }
    & $Exe chat --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Chat smoke failed' }
}
Assert-ForgeClosed
$stage = Join-Path $InstallDir ('turn-contract-' + $Run + '-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
$package = Join-Path $stage 'package'
& $gh run download $Run --repo $Repo --name $Artifact --dir $package
if ($LASTEXITCODE -ne 0) { throw 'Artifact download failed' }
$binary = Join-Path $package 'forge.exe'
$manifest = Get-Content -LiteralPath (Join-Path $package 'build-provenance.json') -Raw | ConvertFrom-Json
$expected = (Get-Content -LiteralPath (Join-Path $package 'SHA256SUMS.txt') -Raw).Trim().Split(' ')[0].ToLowerInvariant()
$actual = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant()
if ($manifest.commit -ne $Source -or [string]$manifest.run_id -ne $Run -or $manifest.platform -ne 'windows-x64' -or $manifest.turn_contract_tests -ne 'PASS' -or $manifest.sha256 -ne $expected -or $actual -ne $expected -or $expected -notmatch '^[a-f0-9]{64}$') { throw 'Artifact provenance or SHA mismatch' }
Assert-Smoke $binary
Assert-ForgeClosed
$before = (Get-FileHash -LiteralPath $Target -Algorithm SHA256).Hash.ToLowerInvariant()
$backup = Join-Path $stage 'forge-before.exe'
$replacement = Join-Path $stage 'forge-replacement.exe'
Copy-Item -LiteralPath $binary -Destination $replacement
[System.IO.File]::Replace($replacement, $Target, $backup)
try {
    $after = (Get-FileHash -LiteralPath $Target -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($after -ne $expected) { throw 'Installed SHA mismatch' }
    Assert-Smoke $Target
    [ordered]@{ installation='PASS'; run_id=$Run; commit=$Source; sha256=$after; previous_sha256=$before; backup=$backup; configuration_changed=$false; smoke='PASS'; live_provider_certification='PENDING'; utc=[DateTime]::UtcNow.ToString('o') } | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $stage 'installation-receipt.json') -Encoding UTF8
    Write-Host "INSTALLATION=PASS SHA256=$after RECEIPT=$stage"
} catch {
    $why = $_
    $failed = Join-Path $stage 'forge-failed.exe'
    [System.IO.File]::Replace($backup, $Target, $failed)
    if ((Get-FileHash -LiteralPath $Target -Algorithm SHA256).Hash.ToLowerInvariant() -ne $before) { throw 'Rollback verification failed; manual recovery needed' }
    throw "Installation failed and original restored: $why"
}
