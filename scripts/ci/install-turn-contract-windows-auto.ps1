# Installs only the exact certified Windows build; leaves configuration untouched.
[CmdletBinding()]
param([string]$InstallDir = 'D:\aiclis\forge')
$ErrorActionPreference = 'Stop'
$Repo = 'Trochez/forge'
$Run = '50575170434'
$Source = 'be0e86d353e8cb5d8e2a6f42414b9281eefae6a6'
$WorkflowCommit = 'dc5e57082d8009bcd7adfce16a63ed45b2d1bdd8'
$Artifact = 'forge-windows-x64-turn-contract-be0e86d'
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
if ($manifest.commit -ne $Source -or [string]$manifest.run_id -ne $Run -or $manifest.platform -ne 'windows-x64' -or $manifest.turn_contract_tests -ne 'PASS' -or $manifest.windows_auto_permission_regression -ne 'PASS' -or $manifest.windows_process_acceptance -ne 'PASS' -or $manifest.sha256 -ne $expected -or $actual -ne $expected -or $expected -notmatch '^[a-f0-9]{64}$') { throw 'Artifact provenance or SHA mismatch' }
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


# Live certification is separate from the atomic installation and never fabricated on failure.
$cases = @(
    @{ Name = 'qwen'; Model = 'omniroute::martllm/qwen/qwen-3-8-27b' },
    @{ Name = 'gptoss'; Model = 'omniroute::martllm/openai/gpt-oss-120b' }
)
$results = @()
foreach ($case in $cases) {
    $dir = Join-Path $stage ('live-' + $case.Name)
    New-Item -ItemType Directory -Path $dir | Out-Null
    $marker = 'ACP_LIVE_' + $case.Name.ToUpperInvariant() + '_OK'
    $command = 'echo ' + $marker + '>>probe.txt && type probe.txt && ver'
    $prompt = 'Use the native shell tool exactly once. Set its command field to the literal text between these delimiters: BEGIN_COMMAND ' + $command + ' END_COMMAND. Exclude the delimiters and their surrounding spaces. Do not split the chain, retry, or use other tools. Report observed marker and Windows version. If blocked report the error.'
    $arguments = 'run --model ' + $case.Model + ' --mode auto --output-format stream-json --max-turns 6 --max-budget-usd 0.10 --no-publish-to-fleet --no-session-persistence "' + $prompt + '"'
    $out = Join-Path $dir 'stdout.ndjson'
    $err = Join-Path $dir 'stderr.txt'
    $p = Start-Process -FilePath $Target -ArgumentList $arguments -WorkingDirectory $dir -RedirectStandardOutput $out -RedirectStandardError $err -PassThru
    $null = $p.Handle
    $finished = $p.WaitForExit(180000)
    if (!$finished) {
        Stop-Process -Id $p.Id -ErrorAction SilentlyContinue
        $p.WaitForExit()
    }
    $p.Refresh()
    $exit = $p.ExitCode
    $events = @(Get-Content -LiteralPath $out | ForEach-Object { if ($_ -ne '') { try { $_ | ConvertFrom-Json -ErrorAction Stop } catch { } } })
    $final = @($events | Where-Object { $_.type -eq 'result' } | Select-Object -Last 1)
    $uses = @($events | Where-Object { $_.type -eq 'assistant' } | ForEach-Object { $_.message.content } | Where-Object { $_.type -eq 'tool_use' })
    $shellResults = @($events | Where-Object { $_.type -eq 'user' } | ForEach-Object { $_.message.content } | Where-Object { $_.type -eq 'tool_result' -and $_.tool_name -eq 'shell' })
    $file = Join-Path $dir 'probe.txt'
    $lines = @()
    if (Test-Path -LiteralPath $file) { $lines = @([IO.File]::ReadAllLines($file)) }
    $markerOK = $lines.Count -eq 1 -and $lines[0].TrimEnd() -ceq $marker
    $modelOK = $final.Count -eq 1 -and $null -ne $final[0].modelUsage -and @($final[0].modelUsage.PSObject.Properties.Name) -contains $case.Model
    $toolOK = $uses.Count -eq 1 -and $uses[0].name -eq 'shell' -and $uses[0].input.command -ceq $command -and $shellResults.Count -eq 1 -and !$shellResults[0].is_error -and $shellResults[0].content -match 'shell: exit 0\b' -and $shellResults[0].content.Contains($marker) -and $shellResults[0].content -match 'Microsoft Windows'
    $noDenials = $final.Count -eq 1 -and @($final[0].permission_denials).Count -eq 0
    $pass = $finished -and $exit -eq 0 -and $markerOK -and $modelOK -and $toolOK -and $noDenials -and !$final[0].is_error
    $receipt = [ordered]@{name=$case.Name; model=$case.Model; pass=$pass; exit_code=$exit; timeout=(!$finished); marker_count=$lines.Count; marker_matches=$markerOK; model_matches=$modelOK; exact_shell_call_and_output=$toolOK; no_permission_denials=$noDenials; marker_sha256=$(if (Test-Path -LiteralPath $file) {(Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLowerInvariant()}else{$null})}
    $receipt | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $dir 'receipt.json') -Encoding UTF8
    $results += [pscustomobject]$receipt
    Write-Host ('LIVE_' + $case.Name.ToUpperInvariant() + '=' + $(if ($pass) {'PASS'}else{'FAIL'}))
}
$all = @($results | Where-Object { !$_.pass }).Count -eq 0 -and $results.Count -eq 2
[ordered]@{run_id=$Run;commit=$Source;sha256=$after;certification=$(if($all){'PASS'}else{'FAIL'});models=$results} | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $stage 'live-certification.json') -Encoding UTF8
if (!$all) { throw "Live certification failed; inspect $stage" }
Write-Host "LIVE_CERTIFICATION=PASS RECEIPT=$stage"
