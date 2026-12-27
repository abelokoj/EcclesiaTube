<#
.SYNOPSIS
Downloads the latest Windows installers from GitHub Actions into `dist/` without overwriting previous versions.

.DESCRIPTION
Follows the EccleSoft Labs monotonic release-archival naming convention:
    dist\EcclesiaTube-v<yy-MM-dd>.<N>-v<version>-win-x64.msi
    dist\EcclesiaTube-v<yy-MM-dd>.<N>-v<version>-win-x64.exe

Every download verifies SHA-256 checksums from the workflow artifact, assigns the next monotonic
`<N> = max(existing N in OutDir) + 1`, refuses to overwrite any existing installer, and updates
`dist\SHA256SUMS.txt` cumulatively across all archived installers.

.PARAMETER RunId
Optional GitHub Actions run ID. Defaults to the latest successful `windows` run on the current branch.

.PARAMETER Release
Optional explicit monotonic release number `<N>`. When omitted, automatically selects
`max(existing N in OutDir) + 1`, starting at 1.

.PARAMETER OutDir
Archive directory for installers (default: `dist`).

.PARAMETER Date
Build date stamp in `yy-MM-dd` format (default: today's local date).

.EXAMPLE
powershell -ExecutionPolicy Bypass -File platforms/windows/download-installer.ps1
powershell -ExecutionPolicy Bypass -File platforms/windows/download-installer.ps1 -RunId 51689103986
#>
[CmdletBinding()]
param(
    [string] $RunId = '',
    [ValidateSet('x64', 'arm64', 'x86', 'all')]
    [string] $Arch = 'x64',
    [int] $Release = 0,
    [string] $OutDir = 'dist',
    [string] $Date = (Get-Date -Format 'yy-MM-dd')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Push-Location $root
try {
    $versionMatch = Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern '^\s*version\s*=\s*"(\d+\.\d+\.\d+)"' | Select-Object -First 1
    if (-not $versionMatch) {
        throw 'Could not parse workspace version from Cargo.toml'
    }
    $version = $versionMatch.Matches[0].Groups[1].Value

    if (-not $RunId) {
        $branch = (git branch --show-current).Trim()
        $runsJson = gh run list --workflow windows.yml --branch $branch --status success --limit 1 --json databaseId
        if ($LASTEXITCODE -ne 0) { throw 'gh run list failed' }
        $runs = $runsJson | ConvertFrom-Json
        if (-not $runs -or $runs.Count -eq 0) {
            throw "No successful windows.yml run found on branch '$branch'"
        }
        $RunId = [string]$runs[0].databaseId
    }

    $outAbs = if ([IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $root $OutDir }
    New-Item -ItemType Directory -Force -Path $outAbs | Out-Null

    $archList = if ($Arch -eq 'all') { @('x64', 'arm64', 'x86') } else { @($Arch) }
    foreach ($targetArch in $archList) {
        $archRelease = $Release
        if ($archRelease -le 0) {
            $maxExisting = 0
            Get-ChildItem -Path $outAbs -File -Filter "EcclesiaTube-v*-win*-$targetArch.*" -ErrorAction SilentlyContinue | ForEach-Object {
                if ($_.Name -match '^EcclesiaTube-v\d{2}-\d{2}-\d{2}\.(\d+)-v') {
                    $n = [int]$Matches[1]
                    if ($n -gt $maxExisting) { $maxExisting = $n }
                }
            }
            $archRelease = $maxExisting + 1
        }

        $baseName = "EcclesiaTube-v$Date.$archRelease-v$version-win-$targetArch"
        $targetMsi = Join-Path $outAbs "$baseName.msi"
        $targetExe = Join-Path $outAbs "$baseName.exe"
        if ((Test-Path -LiteralPath $targetMsi) -or (Test-Path -LiteralPath $targetExe)) {
            throw "Refusing to overwrite existing release $baseName in $outAbs (pass a higher -Release number)"
        }

        $tmp = Join-Path ([IO.Path]::GetTempPath()) "ecclesiatube-dl-$RunId-$targetArch-$PID"
        New-Item -ItemType Directory -Force -Path $tmp | Out-Null
        try {
            gh run download $RunId --name "EcclesiaTube-windows-$targetArch-installers" --dir $tmp
            if ($LASTEXITCODE -ne 0) { throw "Failed to download $targetArch installers from run $RunId" }

            $expectedHashes = @{}
            $sumsPath = Join-Path $tmp 'SHA256SUMS.txt'
            if (Test-Path -LiteralPath $sumsPath) {
                Get-Content -LiteralPath $sumsPath | ForEach-Object {
                    if ($_ -match '^([0-9a-fA-F]{64})\s+(.+)$') {
                        $expectedHashes[$Matches[2].Trim()] = $Matches[1].ToLowerInvariant()
                    }
                }
            }

            $msiSrc = Get-ChildItem -Path $tmp -File -Filter '*.msi' | Select-Object -First 1
            $exeSrc = Get-ChildItem -Path $tmp -File -Filter '*.exe' | Select-Object -First 1
            if (-not $msiSrc -and -not $exeSrc) {
                throw "No .msi or .exe installers found in run $RunId ($targetArch) artifact"
            }

            foreach ($pair in @(
                @{ Src = $msiSrc; Dst = $targetMsi },
                @{ Src = $exeSrc; Dst = $targetExe }
            )) {
                if (-not $pair.Src) { continue }
                $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $pair.Src.FullName).Hash.ToLowerInvariant()
                if ($expectedHashes.ContainsKey($pair.Src.Name) -and $expectedHashes[$pair.Src.Name] -ne $actual) {
                    throw "SHA-256 mismatch for $($pair.Src.Name): expected $($expectedHashes[$pair.Src.Name]), got $actual"
                }
                Copy-Item -LiteralPath $pair.Src.FullName -Destination $pair.Dst
                $item = Get-Item -LiteralPath $pair.Dst
                Write-Output ("Archived: {0} ({1:N2} MB) sha256={2}" -f $item.FullName, ($item.Length / 1MB), $actual)
            }
        }
        finally {
            Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp
        }
    }

    $allSums = Get-ChildItem -Path $outAbs -File |
        Where-Object { $_.Extension -in @('.msi', '.exe') } |
        Sort-Object Name |
        ForEach-Object {
            $h = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant()
            "$h  $($_.Name)"
        }
    $allSums | Set-Content -Path (Join-Path $outAbs 'SHA256SUMS.txt') -Encoding ascii
}
finally {
    Pop-Location
}
