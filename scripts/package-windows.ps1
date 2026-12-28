<#
.SYNOPSIS
  Reproducible Windows x64 NSIS installer, standalone CLI zip, SHA-256 checksum,
  and optional -Install script for PingTodo.

.DESCRIPTION
  Mirrors scripts/package-macos.sh for local Windows 10/11 builds:
    1. Builds the React/Vite frontend (`npm run build`)
    2. Builds the standalone Rust CLI (`pingtodo.exe`)
    3. Stages `pingtodo.exe` as a Tauri resource so NSIS installs it right next
       to `pingtodo-app.exe` (discovered automatically by `locate_tb_binary()`)
    4. Builds the Tauri v2 Windows NSIS installer (`PingTodo-v<version>-windows-x64-setup.exe`)
    5. Packages `pingtodo-cli-v<version>-windows-x64.zip` and `SHA256SUMS-windows.txt`

.EXAMPLE
  .\scripts\package-windows.ps1
  Build frontend, pingtodo.exe, NSIS installer, CLI zip, and checksums into dist-release\.

.EXAMPLE
  .\scripts\package-windows.ps1 -Install
  Build everything, copy pingtodo.exe to %USERPROFILE%\.local\bin\pingtodo.exe,
  and launch the generated NSIS setup wizard.

.EXAMPLE
  .\scripts\package-windows.ps1 -SkipBuild
  Reuse existing dist\ and target\release\pingtodo.exe, then re-package installer & zip.

.EXAMPLE
  .\scripts\package-windows.ps1 -NoInstaller
  Build pingtodo-app.exe + pingtodo.exe and package the standalone CLI zip only.
#>

[CmdletBinding()]
param(
    [switch]$Install,
    [switch]$SkipBuild,
    [switch]$NoInstaller,
    [string]$Version = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$AppName = "PingTodo"
$GuiBinName = "pingtodo-app.exe"
$CliBinName = "pingtodo.exe"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir "..")).Path
Set-Location $RepoRoot

function Require-Command {
    param([Parameter(Mandatory = $true)][string]$Name)
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw "Required tool '$Name' not found in PATH."
    }
}

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $false)][string[]]$ArgumentList = @()
    )
    & $FilePath @ArgumentList
    if ($LASTEXITCODE -ne 0) {
        throw "Command failed with exit code ${LASTEXITCODE}: $FilePath $($ArgumentList -join ' ')"
    }
}

function Resolve-TauriCli {
    # Prefer preinstalled `cargo tauri` (tauri-cli v2); fall back to `npx @tauri-apps/cli@2`.
    try {
        & cargo tauri --version *> $null
        if ($LASTEXITCODE -eq 0) {
            return @{ Mode = "cargo-tauri" }
        }
    } catch {
        # fall through to npx check
    }

    if (Get-Command npx -ErrorAction SilentlyContinue) {
        return @{ Mode = "npx" }
    }

    throw "Tauri CLI v2 not found. Install via 'cargo install tauri-cli --version ^2' or ensure 'npx' (Node.js 20+) is in PATH."
}

# Read default version from src-tauri/tauri.conf.json when -Version is omitted.
$TauriConfPath = Join-Path $RepoRoot "src-tauri\tauri.conf.json"
if (-not (Test-Path $TauriConfPath)) {
    throw "Missing Tauri config: $TauriConfPath"
}
if ([string]::IsNullOrWhiteSpace($Version)) {
    $tauriConf = Get-Content -Path $TauriConfPath -Raw | ConvertFrom-Json
    $Version = [string]$tauriConf.version
}
$Version = $Version.TrimStart("v")
$Tag = "v$Version"

$IconPath = Join-Path $RepoRoot "src-tauri\icons\icon.ico"
if (-not (Test-Path $IconPath)) {
    throw "Missing Windows icon: $IconPath"
}

$DistDir = Join-Path $RepoRoot "dist-release"
$StagingDir = Join-Path $RepoRoot "target\staging"
$CliBinSrc = Join-Path $RepoRoot "target\release\$CliBinName"
$GuiBinSrc = Join-Path $RepoRoot "target\release\$GuiBinName"
$SetupName = "$AppName-$Tag-windows-x64-setup.exe"
$SetupPath = Join-Path $DistDir $SetupName
$CliZipName = "pingtodo-cli-$Tag-windows-x64.zip"
$CliZipPath = Join-Path $DistDir $CliZipName
$ChecksumsPath = Join-Path $DistDir "SHA256SUMS-windows.txt"

if (-not $SkipBuild) {
    Require-Command "npm"
    Require-Command "cargo"

    Write-Host "==> [1/6] Building frontend (npm run build)..." -ForegroundColor Cyan
    if (-not (Test-Path (Join-Path $RepoRoot "node_modules"))) {
        Invoke-Checked "npm" @("ci")
    }
    Invoke-Checked "npm" @("run", "build")

    Write-Host "==> [2/6] Building release CLI binary ($CliBinName)..." -ForegroundColor Cyan
    Invoke-Checked "cargo" @("build", "--release", "--bin", "pingtodo")
    Invoke-Checked $CliBinSrc @("--version")
} else {
    Write-Host "==> [1-2/6] Skipping frontend/CLI build (-SkipBuild); reusing existing artifacts..." -ForegroundColor Yellow
}

if (-not (Test-Path $CliBinSrc)) {
    throw "Required CLI binary not found: $CliBinSrc (run without -SkipBuild first)."
}

New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
New-Item -ItemType Directory -Force -Path $StagingDir | Out-Null

$BuiltArtifacts = @()
$OverrideConfigPath = Join-Path $StagingDir "tauri.windows.bundle.json"

try {
    if ($NoInstaller) {
        Write-Host "==> [3-4/6] Skipping NSIS installer (-NoInstaller); building GUI binary only..." -ForegroundColor Yellow
        if (-not $SkipBuild) {
            Invoke-Checked "cargo" @("build", "--release", "--bin", "pingtodo-app", "--features", "custom-protocol")
        }
        if (-not (Test-Path $GuiBinSrc)) {
            throw "Expected GUI binary not found: $GuiBinSrc"
        }
    } else {
        $tauriCli = Resolve-TauriCli

        Write-Host "==> [3/6] Staging $CliBinName alongside app bundle resources..." -ForegroundColor Cyan
        $StagedCli = Join-Path $StagingDir $CliBinName
        Copy-Item -Path $CliBinSrc -Destination $StagedCli -Force
        $StagedCliAbs = (Resolve-Path $StagedCli).Path

        $override = @{
            bundle = @{
                resources = @{
                    $StagedCliAbs = $CliBinName
                }
            }
        }
        if ($Version -match '^\d+\.\d+\.\d+$') {
            $override["version"] = $Version
        }
        $jsonText = $override | ConvertTo-Json -Depth 6
        [System.IO.File]::WriteAllText($OverrideConfigPath, $jsonText, [System.Text.UTF8Encoding]::new($false))

        Write-Host "==> [4/6] Building Tauri v2 Windows NSIS installer ($SetupName)..." -ForegroundColor Cyan
        if ($tauriCli.Mode -eq "cargo-tauri") {
            Invoke-Checked "cargo" @("tauri", "build", "--bundles", "nsis", "--config", $OverrideConfigPath)
        } else {
            Invoke-Checked "npx" @("--yes", "@tauri-apps/cli@2", "build", "--bundles", "nsis", "--config", $OverrideConfigPath)
        }

        $NsisDir = Join-Path $RepoRoot "target\release\bundle\nsis"
        $BuiltSetup = Get-ChildItem -Path $NsisDir -Filter "*-setup.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
        if (-not $BuiltSetup) {
            throw "No NSIS *-setup.exe artifact found in $NsisDir"
        }
        Copy-Item -Path $BuiltSetup.FullName -Destination $SetupPath -Force
        $BuiltArtifacts += $SetupPath
    }
} finally {
    if (Test-Path $OverrideConfigPath) {
        Remove-Item -Path $OverrideConfigPath -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "==> [5/6] Packaging standalone CLI zip ($CliZipName)..." -ForegroundColor Cyan
if (Test-Path $CliZipPath) {
    Remove-Item -Path $CliZipPath -Force
}
Compress-Archive -Path $CliBinSrc -DestinationPath $CliZipPath -Force
$BuiltArtifacts += $CliZipPath

Write-Host "==> [6/6] Generating $ChecksumsPath..." -ForegroundColor Cyan
$ChecksumLines = foreach ($artifact in $BuiltArtifacts) {
    $hash = (Get-FileHash -Path $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $(Split-Path -Leaf $artifact)"
}
[System.IO.File]::WriteAllText(
    $ChecksumsPath,
    (($ChecksumLines -join "`n") + "`n"),
    [System.Text.UTF8Encoding]::new($false)
)

Write-Host ""
Write-Host "Build complete:" -ForegroundColor Green
foreach ($artifact in $BuiltArtifacts) {
    $sizeMb = [Math]::Round(((Get-Item $artifact).Length / 1MB), 2)
    Write-Host ("  Artifact   : {0} ({1} MB)" -f $artifact, $sizeMb)
}
Write-Host "  Checksums  : $ChecksumsPath"
Get-Content -Path $ChecksumsPath

if ($Install) {
    Write-Host ""
    $LocalBinDir = Join-Path $env:USERPROFILE ".local\bin"
    New-Item -ItemType Directory -Force -Path $LocalBinDir | Out-Null
    $InstalledCli = Join-Path $LocalBinDir $CliBinName
    Copy-Item -Path $CliBinSrc -Destination $InstalledCli -Force
    Write-Host "Installed CLI: $InstalledCli" -ForegroundColor Green

    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    $PathParts = @(if ($UserPath) { $UserPath.Split(";") | ForEach-Object { $_.TrimEnd("\") } })
    if ($PathParts -notcontains $LocalBinDir.TrimEnd("\")) {
        Write-Host ""
        Write-Host "Note: $LocalBinDir is not in your User PATH yet. Run once in PowerShell:" -ForegroundColor Yellow
        Write-Host "  `$u = [Environment]::GetEnvironmentVariable('Path','User'); [Environment]::SetEnvironmentVariable('Path', ((@(`$u, '$LocalBinDir') | Where-Object { `$_ }) -join ';'), 'User')"
    }

    if ((-not $NoInstaller) -and (Test-Path $SetupPath)) {
        Write-Host ""
        Write-Host "==> Launching Windows installer ($SetupName)..." -ForegroundColor Cyan
        Start-Process -FilePath $SetupPath -Wait
    }
}
