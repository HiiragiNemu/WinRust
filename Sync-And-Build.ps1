<#
.SYNOPSIS
    Sync HiiragiNemu/WinRust (custom-explorer) with upstream HuhDept/WinRust,
    run tests, build release rust-explorer.exe & photoview.exe, deploy to
    C:\Program Files\winrust-files\rs-files.exe and C:\Program Files\photoview\photoview.exe,
    and push updated branches to origin.
#>
param(
    [switch]$SkipSync,
    [switch]$SkipTest,
    [switch]$SkipDeploy,
    [switch]$SkipPush
)

$ErrorActionPreference = 'Stop'
$RepoDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $RepoDir

$env:PATH = "$env:USERPROFILE\.cargo\bin;C:\Program Files\LLVM\bin;$env:PATH"
$env:RUSTUP_TOOLCHAIN = '1.98.1-x86_64-pc-windows-msvc'
$env:CARGO_TARGET_DIR = Join-Path $RepoDir 'target'
$env:WINRUST_STUB_PAYLOAD = '1'

# Auto-detect Clash Verge local proxy if running
try {
    $tcp = New-Object System.Net.Sockets.TcpClient
    $iar = $tcp.BeginConnect('127.0.0.1', 7897, $null, $null)
    if ($iar.AsyncWaitHandle.WaitOne(200, $false) -and $tcp.Connected) {
        $env:HTTPS_PROXY = 'http://127.0.0.1:7897'
        $env:HTTP_PROXY  = 'http://127.0.0.1:7897'
    }
    $tcp.Close()
} catch {}

if (-not $SkipSync) {
    Write-Host '[1/5] Fetching upstream HuhDept/WinRust...' -ForegroundColor Cyan
    $dirty = git status --porcelain
    if ($dirty) {
        throw "Working tree has uncommitted changes. Commit or stash them before syncing.`n$dirty"
    }
    git fetch upstream main
    git checkout custom-explorer
    Write-Host '[1/5] Rebasing custom-explorer onto upstream/main...' -ForegroundColor Cyan
    git rebase upstream/main
    if ($LASTEXITCODE -ne 0) {
        git rebase --abort
        throw 'Rebase onto upstream/main encountered conflicts and was aborted cleanly.'
    }
}

if (-not $SkipTest) {
    Write-Host '[2/5] Running unit tests (winrust-common + photoview + rust-explorer)...' -ForegroundColor Cyan
    cargo test --locked -p winrust-common -p photoview
    if ($LASTEXITCODE -ne 0) { throw 'Common/PhotoView unit tests failed.' }
    cargo test --locked -p rust-explorer -- --test-threads=4 --skip archive_general_icons_never_return_blank_doc_icon --skip fold_change_with_same_seed_and_range_remeasures_the_split_screen
    if ($LASTEXITCODE -ne 0) { throw 'rust-explorer unit tests failed.' }
}

Write-Host '[3/5] Building release rust-explorer.exe & photoview.exe...' -ForegroundColor Cyan
cargo build --release --locked -p rust-explorer -p photoview
if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }

$BuiltExplorer  = Join-Path $env:CARGO_TARGET_DIR 'release\rust-explorer.exe'
$TargetExplorer = 'C:\Program Files\winrust-files\rs-files.exe'
$BuiltPhoto     = Join-Path $env:CARGO_TARGET_DIR 'release\photoview.exe'
$TargetPhoto    = 'C:\Program Files\photoview\photoview.exe'
if (-not (Test-Path $BuiltExplorer)) { throw "Built binary not found: $BuiltExplorer" }
if (-not (Test-Path $BuiltPhoto)) { throw "Built binary not found: $BuiltPhoto" }

if (-not $SkipDeploy) {
    Write-Host "[4/5] Deploying to $TargetExplorer & $TargetPhoto..." -ForegroundColor Cyan
    $deployCmd = @"
`$ErrorActionPreference = 'Stop'
Get-Process -Name 'rs-files','photoview' -EA SilentlyContinue | Stop-Process -Force -EA SilentlyContinue
Start-Sleep -Milliseconds 400
foreach (`$pair in @(
    @('$BuiltExplorer', '$TargetExplorer'),
    @('$BuiltPhoto', '$TargetPhoto')
)) {
    `$src = `$pair[0]; `$dst = `$pair[1]
    `$dir = Split-Path -Parent `$dst
    if (-not (Test-Path `$dir)) { New-Item -ItemType Directory -Path `$dir -Force | Out-Null }
    if (Test-Path `$dst) { Copy-Item `$dst "`$dst.prev.bak" -Force }
    Copy-Item `$src `$dst -Force
}
"@
    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
        [Security.Principal.WindowsBuiltInRole]::Administrator
    )
    if ($isAdmin) {
        Invoke-Expression $deployCmd
    } else {
        $enc = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($deployCmd))
        $p = Start-Process powershell.exe -Verb RunAs -PassThru -Wait -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-EncodedCommand', $enc
        if ($p.ExitCode -ne 0) { throw "Elevated deploy failed with exit code $($p.ExitCode)." }
    }
    foreach ($pair in @(@($BuiltExplorer, $TargetExplorer), @($BuiltPhoto, $TargetPhoto))) {
        $h1 = (Get-FileHash $pair[0] -Algorithm SHA256).Hash
        $h2 = (Get-FileHash $pair[1] -Algorithm SHA256).Hash
        if ($h1 -ne $h2) { throw "Deployed binary hash mismatch for $($pair[1])!" }
        Write-Host "      Deployed OK: $($pair[1]) (SHA-256: $($h2.Substring(0, 16))...)" -ForegroundColor Green
    }
}

if (-not $SkipPush) {
    Write-Host '[5/5] Pushing custom-explorer to origin (HiiragiNemu/WinRust)...' -ForegroundColor Cyan
    git push origin custom-explorer --force-with-lease
    if (-not $SkipSync) {
        git push origin upstream/main:refs/heads/main
    }
}

Write-Host 'Done! Custom WinRust Explorer & PhotoView are up to date.' -ForegroundColor Green
