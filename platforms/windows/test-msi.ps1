<#
.SYNOPSIS
Builds a test MSI into a temporary directory and validates its MSI 5.0 Single Package Authoring schema,
all 13 UI dialogs, <= 30 MB size budget, protocol & icon metadata, and msiexec /a payload integrity.

.DESCRIPTION
Runs platforms/windows/build-msi.ps1 into $OutDir (defaulting to a unique folder under $env:TEMP so dist/ releases
remain untouched), inspects every Windows Installer SQL table and binary stream programmatically, executes a live
read-only MSI session, and runs `msiexec /a` to verify all 12 packaged payload files unpack cleanly and match their
source SHA-256 digests.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File platforms/windows/test-msi.ps1
#>
[CmdletBinding()]
param(
    [ValidateSet('x64', 'arm64', 'x86')]
    [string] $Arch = 'x64',
    [string] $Exe = 'target/release/ecclesiatube.exe',
    [string] $CliExe = 'target/release/ecclesiatube-cli.exe',
    [string] $OutDir = (Join-Path ([IO.Path]::GetTempPath()) "ecclesiatube-msi-test-$PID"),
    [string] $CrtDir,
    [switch] $KeepTemp
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$is64Bit = ($Arch -ne 'x86')
$expectedTemplate = switch ($Arch) {
    'x64'   { 'x64;1033' }
    'arm64' { 'Arm64;1033' }
    'x86'   { 'Intel;1033' }
}
$expectedProgFiles = if ($is64Bit) { 'ProgramFiles64Folder' } else { 'ProgramFilesFolder' }
$expectedSysDir    = if ($is64Bit) { 'System64Folder' } else { 'SystemFolder' }
$expectedFileCount = if ($is64Bit) { 12 } else { 11 }

$root = Resolve-Path (Join-Path $PSScriptRoot '../..')
$buildScript = Join-Path $PSScriptRoot 'build-msi.ps1'
$extractDir = Join-Path $OutDir 'admin-extract'

function ConvertTo-Plain([object[]] $arguments) {
    , [object[]] @(for ($i = 0; $i -lt $arguments.Count; $i++) {
            $value = $arguments[$i]
            if ($value -is [psobject]) { $value.psobject.BaseObject } else { $value }
        })
}
function Invoke-Com($object, [string] $member, [object[]] $arguments = @()) {
    $object.GetType().InvokeMember($member, 'InvokeMethod', $null, $object, (ConvertTo-Plain $arguments))
}
function Get-ComProperty($object, [string] $member, [object[]] $arguments = @()) {
    $object.GetType().InvokeMember($member, 'GetProperty', $null, $object, (ConvertTo-Plain $arguments))
}

$failures = New-Object System.Collections.Generic.List[string]
function Assert-True([bool] $condition, [string] $message) {
    if (-not $condition) { $failures.Add($message) }
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
try {
    $buildArgs = @{ Release = 0; Arch = $Arch; Exe = $Exe; CliExe = $CliExe; OutDir = $OutDir }
    if ($CrtDir) { $buildArgs.CrtDir = $CrtDir }

    Write-Host "Building test MSI ($Arch) in $OutDir ..."
    $built = & $buildScript @buildArgs
    $msiPath = ($built | Select-Object -Last 1).FullName
    if (-not $msiPath -or -not (Test-Path $msiPath)) { throw 'build-msi.ps1 did not produce an MSI file' }
    $msiItem = Get-Item $msiPath
    $sizeMb = [math]::Round($msiItem.Length / 1MB, 2)
    Write-Host "Built: $($msiItem.Name) ($sizeMb MB)"

    # 1. Release naming & <= 30 MB budget
    Assert-True ($msiItem.Name -match "^EcclesiaTube-v\d{2}-\d{2}-\d{2}\.0-v\d+\.\d+\.\d+-win-$Arch\.msi$") "MSI filename invalid: $($msiItem.Name)"
    Assert-True ($msiItem.Length -le (30 * 1MB)) "MSI size $sizeMb MB exceeds 30 MB budget"

    # 2. Open MSI read-only and validate schema, streams, dialogs, and cross-references
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $db = Invoke-Com $installer 'OpenDatabase' @($msiPath, 0)
    try {
        function Read-Table([string] $table, [string[]] $cols) {
            $colSql = ($cols | ForEach-Object { "``$_``" }) -join ', '
            $view = Invoke-Com $db 'OpenView' @("SELECT $colSql FROM ``$table``")
            [void] (Invoke-Com $view 'Execute')
            $rows = New-Object System.Collections.Generic.List[hashtable]
            while ($true) {
                $rec = Invoke-Com $view 'Fetch'
                if ($null -eq $rec) { break }
                $row = @{}
                for ($i = 0; $i -lt $cols.Count; $i++) {
                    $row[$cols[$i]] = Get-ComProperty $rec 'StringData' @(($i + 1))
                }
                $rows.Add($row)
            }
            [void] (Invoke-Com $view 'Close')
            return $rows
        }

        # Summary Information checks
        $summary = Get-ComProperty $db 'SummaryInformation' @(0)
        $pageCount = [int](Get-ComProperty $summary 'Property' @(14))
        $wordCount = [int](Get-ComProperty $summary 'Property' @(15))
        $template  = [string](Get-ComProperty $summary 'Property' @(7))
        [void] [Runtime.InteropServices.Marshal]::ReleaseComObject($summary)
        Assert-True ($pageCount -eq 500) "Expected MSI 5.0 Page Count 500, got $pageCount"
        Assert-True ($wordCount -eq 2) "Expected Word Count Summary 2, got $wordCount"
        Assert-True ($template -eq $expectedTemplate) "Expected Template '$expectedTemplate', got '$template'"

        # Property checks
        $props = @{}
        foreach ($r in (Read-Table 'Property' @('Property', 'Value'))) { $props[$r.Property] = $r.Value }
        Assert-True ($props['ProductName'] -eq 'Ecclesia Tube') "Unexpected ProductName '$($props['ProductName'])'"
        Assert-True ($props['UpgradeCode'] -eq '{9B4D7E21-5C83-4F16-A2D4-7E91C3B85A10}') "Unexpected UpgradeCode '$($props['UpgradeCode'])'"
        Assert-True ($props['ALLUSERS'] -eq '2') "Expected ALLUSERS=2, got '$($props['ALLUSERS'])'"
        Assert-True ($props['MSIINSTALLPERUSER'] -eq '1') "Expected MSIINSTALLPERUSER=1, got '$($props['MSIINSTALLPERUSER'])'"
        Assert-True ($props['REGISTERPROTOCOL'] -eq '1') "Expected REGISTERPROTOCOL=1"
        Assert-True ($props['ARPPRODUCTICON'] -eq 'AppIcon.ico') "Expected ARPPRODUCTICON=AppIcon.ico"
        Assert-True ($props['ErrorDialog'] -eq 'ErrorDialog') "Expected ErrorDialog='ErrorDialog'"
        Assert-True ($props['DefaultUIFont'] -eq 'DlgFont8') "Expected DefaultUIFont='DlgFont8'"
        foreach ($sec in @('OLDERFOUND', 'NEWERFOUND', 'INSTALLDIR', 'ALLUSERS', 'MSIINSTALLPERUSER', 'REGISTERPROTOCOL', 'USERCUSTOMDIR')) {
            Assert-True (($props['SecureCustomProperties'] -split ';') -contains $sec) "SecureCustomProperties missing $sec"
        }

        # Directory table termination
        $dirs = @{}
        foreach ($r in (Read-Table 'Directory' @('Directory', 'Directory_Parent', 'DefaultDir'))) {
            $dirs[$r.Directory] = $r
        }
        Assert-True ($dirs.ContainsKey('TARGETDIR') -and $dirs['TARGETDIR'].Directory_Parent -eq '') 'TARGETDIR missing or has parent'
        foreach ($d in $dirs.Keys) {
            $cur = $d; $hops = 0
            while ($cur -ne 'TARGETDIR') {
                $parent = $dirs[$cur].Directory_Parent
                Assert-True ($parent -ne '' -and $dirs.ContainsKey($parent)) "Directory '$d' has broken parent '$parent'"
                if ($parent -eq '' -or -not $dirs.ContainsKey($parent)) { break }
                $cur = $parent; $hops++
                if ($hops -gt 32) { Assert-True $false "Directory cycle at '$d'"; break }
            }
        }
        foreach ($reqDir in @('INSTALLDIR', 'BinDir', 'AppIconsDir', 'ProgramMenuAppDir', $expectedProgFiles, $expectedSysDir)) {
            Assert-True ($dirs.ContainsKey($reqDir)) "Directory '$reqDir' missing"
        }

        # Registry dual-scope & protocol checks
        $regs = @{}
        $regRows = Read-Table 'Registry' @('Registry', 'Root', 'Key', 'Name', 'Value', 'Component_')
        foreach ($r in $regRows) {
            $regs[$r.Registry] = $r
            Assert-True ([int]$r.Root -eq -1) "Registry '$($r.Registry)' Root must be -1 for dual-scope, got $($r.Root)"
        }
        $protoCmd = $regRows | Where-Object { $_.Key -eq 'Software\Classes\ecclesiatube\shell\open\command' } | Select-Object -First 1
        Assert-True ($null -ne $protoCmd -and $protoCmd.Value -eq '"[INSTALLDIR]ecclesiatube.exe" "%1"') 'Missing ecclesiatube:// shell\open\command entry'
        $protoIcon = $regRows | Where-Object { $_.Key -eq 'Software\Classes\ecclesiatube\DefaultIcon' } | Select-Object -First 1
        Assert-True ($null -ne $protoIcon -and $protoIcon.Value -eq '"[INSTALLDIR]ecclesiatube.exe",0') 'Missing ecclesiatube:// DefaultIcon entry'
        $appAumid = $regRows | Where-Object { $_.Key -eq 'Software\Classes\Applications\ecclesiatube.exe' -and $_.Name -eq 'AppUserModelID' } | Select-Object -First 1
        Assert-True ($null -ne $appAumid -and $appAumid.Value -eq 'com.ecclesiasoft.ecclesiatube') 'Missing Applications\ecclesiatube.exe AppUserModelID'

        # Shortcuts & MsiShortcutProperty
        $shortcuts = Read-Table 'Shortcut' @('Shortcut', 'Name', 'Target', 'Arguments')
        $appSc = $shortcuts | Where-Object { $_.Shortcut -eq 'StartMenuApp' } | Select-Object -First 1
        $uninsSc = $shortcuts | Where-Object { $_.Shortcut -eq 'StartMenuUninstall' } | Select-Object -First 1
        Assert-True ($null -ne $appSc -and $appSc.Target -eq '[#ecclesiatube.exe]') 'StartMenuApp shortcut missing or wrong target'
        Assert-True ($null -ne $uninsSc -and $uninsSc.Target -eq "[$expectedSysDir]msiexec.exe" -and $uninsSc.Arguments -eq '/x [ProductCode]') 'StartMenuUninstall shortcut missing or wrong target/args'
        $shortcutProps = Read-Table 'MsiShortcutProperty' @('MsiShortcutProperty', 'Shortcut_', 'PropertyKey', 'PropVariantValue')
        $aumidProp = $shortcutProps | Where-Object { $_.Shortcut_ -eq 'StartMenuApp' -and $_.PropertyKey -eq 'System.AppUserModel.ID' } | Select-Object -First 1
        Assert-True ($null -ne $aumidProp -and $aumidProp.PropVariantValue -eq 'com.ecclesiasoft.ecclesiatube') 'Missing StartMenuApp System.AppUserModel.ID property'

        # Files & Components
        $filesTbl = @{}
        foreach ($r in (Read-Table 'File' @('File', 'Component_', 'FileName', 'FileSize'))) { $filesTbl[$r.File] = $r }
        Assert-True ($filesTbl.Count -eq $expectedFileCount) "Expected $expectedFileCount packaged files for $Arch, got $($filesTbl.Count)"
        $components = @{}
        foreach ($c in (Read-Table 'Component' @('Component', 'Directory_', 'Attributes', 'Condition', 'KeyPath'))) {
            $components[$c.Component] = $c
            Assert-True ($dirs.ContainsKey($c.Directory_)) "Component '$($c.Component)' references unknown Directory '$($c.Directory_)'"
            $attrs = [int]$c.Attributes
            if (($attrs -band 4) -ne 0) {
                Assert-True ($regs.ContainsKey($c.KeyPath)) "Component '$($c.Component)' registry KeyPath '$($c.KeyPath)' not in Registry table"
            }
        }
        Assert-True ($components.ContainsKey('Protocol') -and $components['Protocol'].Condition -eq 'REGISTERPROTOCOL = "1"') 'Protocol component missing or unconditioned'

        # Icon & Binary streams
        $icons = @{}
        foreach ($r in (Read-Table 'Icon' @('Name'))) { $icons[$r.Name] = $true }
        Assert-True ($icons.ContainsKey('AppIcon.ico')) 'Icon stream AppIcon.ico missing'

        $binaries = @{}
        foreach ($r in (Read-Table 'Binary' @('Name'))) { $binaries[$r.Name] = $true }
        foreach ($b in @('AppIconBin', 'BannerSide', 'TopBanner', 'UpIco', 'NewFolderIco')) {
            Assert-True ($binaries.ContainsKey($b)) "Binary stream '$b' missing"
        }

        function Read-BinaryBytes([string] $binName) {
            $v = Invoke-Com $db 'OpenView' @("SELECT ``Data`` FROM ``Binary`` WHERE ``Name`` = '$binName'")
            [void] (Invoke-Com $v 'Execute')
            $rec = Invoke-Com $v 'Fetch'
            $sz = [int](Get-ComProperty $rec 'DataSize' @(1))
            $rawStr = Invoke-Com $rec 'ReadStream' @(1, $sz, 2)
            $bytes = [Text.Encoding]::Default.GetBytes($rawStr)
            [void] (Invoke-Com $v 'Close')
            return $bytes
        }
        $bannerChecks = @{ BannerSide = @(164, 312); TopBanner = @(493, 58) }
        foreach ($bn in $bannerChecks.Keys) {
            $bmp = Read-BinaryBytes $bn
            $expW = $bannerChecks[$bn][0]; $expH = $bannerChecks[$bn][1]
            $bmOk = ($bmp.Length -ge 54 -and $bmp[0] -eq 0x42 -and $bmp[1] -eq 0x4D)
            $bw = if ($bmOk) { [BitConverter]::ToInt32($bmp, 18) } else { 0 }
            $bh = if ($bmOk) { [BitConverter]::ToInt32($bmp, 22) } else { 0 }
            $bbpp = if ($bmOk) { [BitConverter]::ToUInt16($bmp, 28) } else { 0 }
            $bcomp = if ($bmOk) { [BitConverter]::ToInt32($bmp, 30) } else { -1 }
            $fmtOk = (($bbpp -eq 24 -and $bcomp -eq 0) -or ($bbpp -eq 8 -and ($bcomp -eq 0 -or $bcomp -eq 1)))
            Assert-True ($bmOk -and $bw -eq $expW -and $bh -eq $expH -and $fmtOk) "Binary '$bn' invalid BMP (${bw}x${bh} ${bbpp}bpp comp=${bcomp})"
        }

        # Dialog & Control cross-reference integrity
        $dialogs = @{}
        foreach ($r in (Read-Table 'Dialog' @('Dialog', 'Attributes', 'Control_First', 'Control_Default', 'Control_Cancel'))) {
            $dialogs[$r.Dialog] = $r
        }
        foreach ($d in @('PrepareDialog', 'WelcomeDialog', 'ScopeDialog', 'FolderDialog', 'BrowseDialog', 'VerifyReadyDialog', 'MaintenanceDialog', 'ProgressDialog', 'ExitDialog', 'CancelDialog', 'UserExitDialog', 'FatalErrorDialog', 'ErrorDialog')) {
            Assert-True ($dialogs.ContainsKey($d)) "Required dialog '$d' missing"
        }

        $controlsByDialog = @{}
        foreach ($d in $dialogs.Keys) { $controlsByDialog[$d] = @{} }
        $hasElevationShield = $false
        foreach ($c in (Read-Table 'Control' @('Dialog_', 'Control', 'Type', 'Attributes', 'Property', 'Text', 'Control_Next'))) {
            Assert-True ($dialogs.ContainsKey($c.Dialog_)) "Control '$($c.Dialog_).$($c.Control)' references missing Dialog"
            if ($dialogs.ContainsKey($c.Dialog_)) { $controlsByDialog[$c.Dialog_][$c.Control] = $c }
            $attrs = [int]$c.Attributes
            if ($c.Dialog_ -eq 'VerifyReadyDialog' -and $c.Type -eq 'PushButton' -and (($attrs -band 8388608) -ne 0)) {
                $hasElevationShield = $true
            }
            if ($c.Type -in @('Bitmap', 'Icon') -or ($c.Type -eq 'PushButton' -and (($attrs -band 524288) -ne 0))) {
                Assert-True ($binaries.ContainsKey($c.Text)) "Control '$($c.Dialog_).$($c.Control)' references missing Binary '$($c.Text)'"
            }
        }
        Assert-True $hasElevationShield 'VerifyReadyDialog missing UAC ElevationShield PushButton'

        foreach ($d in $dialogs.Keys) {
            $dlg = $dialogs[$d]
            $ctls = $controlsByDialog[$d]
            Assert-True ($ctls.ContainsKey($dlg.Control_First)) "Dialog '$d' Control_First '$($dlg.Control_First)' missing"
            foreach ($cn in $ctls.Keys) {
                $nxt = $ctls[$cn].Control_Next
                if ($d -eq 'ErrorDialog' -and $cn -in @('O', 'C', 'Y', 'N', 'R', 'I', 'A')) {
                    Assert-True ($nxt -eq '') "ErrorDialog button '$cn' Control_Next must be empty"
                } elseif ($nxt -ne '') {
                    Assert-True ($ctls.ContainsKey($nxt)) "Control '$d.$cn' Control_Next '$nxt' missing"
                }
            }
        }

        Write-Host "MSI table & schema validation complete ($($dialogs.Count) dialogs, $($filesTbl.Count) files, $($binaries.Count) binaries)."
    }
    finally {
        [void] [Runtime.InteropServices.Marshal]::ReleaseComObject($db)
        [void] [Runtime.InteropServices.Marshal]::ReleaseComObject($installer)
        [GC]::Collect()
        [GC]::WaitForPendingFinalizers()
    }

    # 2b. Live read-only MSI session verification
    $sessionInstaller = New-Object -ComObject WindowsInstaller.Installer
    $session = Invoke-Com $sessionInstaller 'OpenPackage' @($msiPath, 1)
    try {
        foreach ($act in @('FindRelatedProducts', 'AppSearch', 'CostInitialize', 'FileCost', 'CostFinalize')) {
            $rc = [int](Invoke-Com $session 'DoAction' @($act))
            Assert-True ($rc -eq 1) "Live MSI DoAction('$act') returned $rc (expected 1)"
        }
        Write-Host 'Live MSI costing & search actions verified cleanly.'
    }
    finally {
        [void] [Runtime.InteropServices.Marshal]::ReleaseComObject($session)
        [void] [Runtime.InteropServices.Marshal]::ReleaseComObject($sessionInstaller)
        [GC]::Collect()
        [GC]::WaitForPendingFinalizers()
    }

    # 3. Administrative unpack test (msiexec /a) + SHA-256 verification of all 12 payload files
    New-Item -ItemType Directory -Force $extractDir | Out-Null
    $logPath = Join-Path $OutDir 'admin-extract.log'
    Write-Host "Running msiexec /a unpack test into $extractDir ..."
    $proc = Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/a', "`"$msiPath`"", '/qn', "TARGETDIR=`"$extractDir`"", '/l*v', "`"$logPath`"") -Wait -PassThru
    Assert-True ($proc.ExitCode -eq 0) "msiexec /a exited with code $($proc.ExitCode) (see $logPath)"

    $exeFull = if ([IO.Path]::IsPathRooted($Exe)) { (Resolve-Path $Exe).Path } else { (Resolve-Path (Join-Path $root $Exe)).Path }
    $cliFull = if ([IO.Path]::IsPathRooted($CliExe)) { (Resolve-Path $CliExe).Path } else { (Resolve-Path (Join-Path $root $CliExe)).Path }
    if (-not $CrtDir) {
        $CrtDir = Get-ChildItem -Directory -ErrorAction SilentlyContinue -Path @(
            "${env:ProgramFiles}\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\$Arch\Microsoft.VC14*.CRT",
            "${env:ProgramFiles(x86)}\Microsoft Visual Studio\*\*\VC\Redist\MSVC\*\$Arch\Microsoft.VC14*.CRT"
        ) | Sort-Object FullName | Select-Object -Last 1 -ExpandProperty FullName
    }
    $winDir = Join-Path $root 'platforms/windows'
    $appIconsDir = Join-Path $winDir 'app_icons'
    $expectedSources = @{
        'ecclesiatube.exe'                   = $exeFull
        'ecclesiatube-cli.exe'               = $cliFull
        'msvcp140.dll'                       = (Join-Path $CrtDir 'msvcp140.dll')
        'vcruntime140.dll'                   = (Join-Path $CrtDir 'vcruntime140.dll')
        'ecclesiatube.ico'                   = (Join-Path $winDir 'ecclesiatube.ico')
        'app-icon-01-aluminum-sapphire.ico'  = (Join-Path $appIconsDir 'app-icon-01-aluminum-sapphire.ico')
        'app-icon-02-satin-gold-onyx.ico'    = (Join-Path $appIconsDir 'app-icon-02-satin-gold-onyx.ico')
        'app-icon-03-silver-ruby-pearl.ico'  = (Join-Path $appIconsDir 'app-icon-03-silver-ruby-pearl.ico')
        'app-icon-04-titanium-jade.ico'      = (Join-Path $appIconsDir 'app-icon-04-titanium-jade.ico')
        'app-icon-05-aluminum-amethyst.ico'  = (Join-Path $appIconsDir 'app-icon-05-aluminum-amethyst.ico')
        'app-icon-06-studio-cinema.ico'      = (Join-Path $appIconsDir 'app-icon-06-studio-cinema.ico')
    }
    if ($is64Bit) {
        $expectedSources['vcruntime140_1.dll'] = (Join-Path $CrtDir 'vcruntime140_1.dll')
    }
    $extractedFiles = Get-ChildItem -Path $extractDir -Recurse -File
    foreach ($name in $expectedSources.Keys) {
        $match = $extractedFiles | Where-Object { $_.Name -ieq $name } | Select-Object -First 1
        Assert-True ($null -ne $match) "Unpacked payload missing '$name'"
        if ($null -ne $match) {
            $srcHash = (Get-FileHash -Path $expectedSources[$name] -Algorithm SHA256).Hash
            $dstHash = (Get-FileHash -Path $match.FullName -Algorithm SHA256).Hash
            Assert-True ($srcHash -eq $dstHash) "SHA-256 mismatch for '$name' (expected $srcHash, got $dstHash)"
        }
    }

    if ($failures.Count -gt 0) {
        Write-Host "`nFAILED ($($failures.Count) issues):" -ForegroundColor Red
        foreach ($f in $failures) { Write-Host "  - $f" -ForegroundColor Red }
        exit 1
    }

    Write-Host "`nALL CHECKS PASSED: $($msiItem.Name) ($sizeMb MB <= 30 MB), all 13 dialogs & dual-scope tables valid, msiexec /a exit 0 with all $expectedFileCount payload files byte-identical." -ForegroundColor Green
}
finally {
    if (-not $KeepTemp) {
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $OutDir
    }
}
