# Windows shell and turn-contract qualification (Forge 2.31.0)

[Español](windows-shell-qualification.es.md) · [Quick setup](../quickstart.md) · [Fork](https://github.com/Trochez/forge)

## What changed

- Turn-contract inference now matches directive phrases at whole-word boundaries. Incidental text in a request to implement changes no longer triggers the specific false read-only matches covered by the regression. Explicit read-only requests, scoped protected paths and the existing permission broker still apply.
- In Windows Auto mode, a bare argument-free CMD `ver` (case-insensitively) is recognized as safe after the existing risk checks. A safe compound command such as `echo MARKER>>probe.txt && type probe.txt && ver` no longer needs an auxiliary classifier solely because of `ver`. A path-qualified lookalike, other unknown commands, risky operations and configured/built-in denials remain subject to the normal broker.
- The Windows release qualification runs the public permission broker in a separate Rust integration test. It does not compile unrelated Unix-only unit fixtures on Windows. The Linux unit regressions and native offline release acceptance remain required.
- A stale Codex desktop `node_repl.exe` path was also repaired in a Windows user's Forge global MCP configuration. This was a **local configuration repair**, not a new binary feature or automatic discovery mechanism. See the troubleshooting section.

## Certified revision and evidence

| Gate | Result |
|---|---|
| GitHub Actions (Linux regression and Windows qualification) | PASS |
| Locked Windows x64 release compilation | PASS |
| Native Windows Auto permission integration regression | PASS |
| Offline release process acceptance | PASS |
| Local installation and matching binary SHA-256 | PASS |
| Live Qwen 3.8 27B and GPT-OSS 120B Auto shell acceptance | PASS (2/2) |

- Source commit: `be0e86d353e8cb5d8e2a6f42414b9281eefae6a6`
- Workflow commit: `dc5e57082d8009bcd7adfce16a63ed45b2d1bdd8`
- [GitHub Actions run 50575170434](https://github.com/Trochez/forge/actions/runs/50575170434)
- Artifact: `forge-windows-x64-turn-contract-be0e86d` (CI artifact, **not** an upstream release; recorded expiry 2027-01-19)
- Executable SHA-256: `7ef04046f7bc6dfeab44eb2e961def2c2c0634132e9406305cf2ead8982fe2cf`
- Version: `forge 2.31.0`. The version alone does not distinguish this build.

The live acceptance used two fresh, non-interactive sessions with `--mode auto`, explicitly pinned to `omniroute::martllm/qwen/qwen-3-8-27b` and `omniroute::martllm/openai/gpt-oss-120b`. For each model the native shell executed the exact append/read/version chain once, exited 0, reported Windows, had zero permission denials and produced one independently SHA-256-verified marker. Whole-session times were 6.578 s and 5.549 s respectively (not a latency SLA). The local MCP repair also reconnected all three configured servers. These results establish the tested behavior, not a guarantee for every command/provider/model or every machine.

## Install or upgrade on Windows

For upstream releases use the [normal installer](../../README.md#install). That installer tracks upstream and may not include this fork's changes. To reproduce the qualified fork build, use the pinned artifact or build from its pinned source.

**Existing Windows x64 installation:** GitHub CLI (`gh.exe`, authenticated to the repository), PowerShell 5.1+, an existing `forge.exe`, sufficient disk space and closed Forge sessions are required. The pinned OneShot also runs the two paid/credentialed provider tests; configure the above OmniRoute models beforehand if you want both live gates to pass. A live failure does not undo a verified installation; it leaves certification failed. The installer backs up the old binary, verifies CI provenance and checksums, and preserves configuration. From PowerShell:

```powershell
$ref = 'f9a058bf669607433552d59c2201837bde11c4d8'
$blob = '2015e8e7275356d6f11226d296cb1671075a75b5'
$j = gh.exe api "repos/Trochez/forge/contents/scripts/ci/install-turn-contract-windows-auto.ps1?ref=$ref" | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $j.sha -ne $blob) { throw 'Installer source mismatch' }
$script = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($j.content))
# Set this to the directory of your existing forge.exe.
& ([ScriptBlock]::Create($script)) -InstallDir "$env:LOCALAPPDATA\Programs\forge"
```

For a fresh installation, first install Forge normally, or build the fork from source. Change the install directory if your existing binary lives elsewhere. Review the pinned [installer source](https://github.com/Trochez/forge/blob/f9a058bf669607433552d59c2201837bde11c4d8/scripts/ci/install-turn-contract-windows-auto.ps1) before running. If the artifact expires, do not substitute an unrelated artifact: use the source build or a newly qualified run with its own manifest. The OneShot records `installation-receipt.json` (installation only) and `live-certification.json` (the final model verdict) in its staging directory. It saves the previous executable for rollback; close Forge before restoring it.

**Build from source** (Rust and Git required; Go is not required to run or compile Forge itself):

```powershell
git clone https://github.com/Trochez/forge.git
cd forge
git checkout be0e86d353e8cb5d8e2a6f42414b9281eefae6a6
cargo build --locked --release --bin forge
cargo test --locked --release -p forge-agent-core --test windows_auto_permissions
.\target\release\forge.exe --version
```

A source build is not necessarily byte-identical to the CI artifact because the toolchain/environment can differ. The Linux regressions can be reproduced with `cargo test --locked -p forge-agent-core --lib turn_contract`. See [the pinned workflow](https://github.com/Trochez/forge/blob/dc5e57082d8009bcd7adfce16a63ed45b2d1bdd8/.github/workflows/turn-contract-windows.yml) for full qualification.

## Use and troubleshoot

- Start any new session with `forge chat --mode auto`; no earlier session is needed. Use `forge run --model <provider::model> --mode auto "<task>"` for headless runs. A project that actually uses Go, Git, npm or other tools still needs those dependencies; they are not prerequisites for Forge's shell tool.
- If a tool appears blocked, inspect `forge doctor` and `forge mcp list`. A provider/classifier failure with a permission denial is distinct from an OS process launch failure or a turn-level read-only contract. In headless Auto mode, genuinely unknown/risky commands may require approval; run interactively or review a narrowly scoped allow rule. Do not blanket-disable permission checks.
- On Windows, Forge's default native shell is CMD, not PowerShell; custom terminal shell configuration may differ. Use native syntax appropriate for it. Simple commands can be separated during diagnosis; do not retry a write blindly.
- If `node_repl` fails after a Codex desktop update, inspect its configured command locally with `forge mcp get node_repl` (do not publish configuration or credentials). The Forge user MCP file is typically `%APPDATA%\forge\forge\config\mcp.toml`; a trusted workspace can also override MCP definitions in `.forge/mcp.toml`. To locate the installed desktop package:
```powershell
Get-AppxPackage -Name OpenAI.Codex | ForEach-Object {
    $candidate = Join-Path $_.InstallLocation 'app\resources\cua_node\bin\node_repl.exe'
    if (Test-Path -LiteralPath $candidate) { $candidate }
}
```
  If exactly one valid candidate exists and the Forge registration points to an obsolete version, back up the relevant configuration and update only that command, preserving TOML escaping, args and environment. Do not modify unrelated clients, disable MCP, or change policy. Confirm `forge mcp list` and `forge mcp tools node_repl` afterward. This is only applicable to setups using that Codex desktop MCP server.
- Preserve explicit read-only instructions and existing security floors. See [turn contract](../features/turn-contract.md) and [permission rules](../features/fix-permission-rules.md).

## Related documentation

[Shell tool](../features/shell-tool.md) · [Known issues](../known-issues.md) · [Quickstart](../quickstart.md) · [Español](windows-shell-qualification.es.md)
