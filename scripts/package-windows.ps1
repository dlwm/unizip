param(
    [Parameter(Mandatory = $true)][string] $VcpkgRoot,
    [string] $InstallTestDirectory,
    [ValidateSet("msi", "nsis")][string] $Format = "nsis"
)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")

& "$PSScriptRoot/prepare-engines.ps1" -VcpkgRoot $VcpkgRoot
if ($LASTEXITCODE -ne 0) { throw "Engine build failed ($LASTEXITCODE)" }

npm exec --yes --package=@tauri-apps/cli@2.12.6 -- tauri build --bundles $Format -- --locked
if ($LASTEXITCODE -ne 0) { throw "$Format build failed ($LASTEXITCODE)" }

$Version = (Get-Content -Raw tauri.conf.json | ConvertFrom-Json).version
$BuildTarget = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
$Bundle = Join-Path $BuildTarget "release/bundle/$Format"
$Pattern = if ($Format -eq "msi") { "*_${Version}_*.msi" } else { "*_${Version}_*-setup.exe" }
$Installers = @(Get-ChildItem $Bundle -File -Filter $Pattern)
if ($Installers.Count -ne 1) { throw "Expected one $Version installer in $Bundle." }
$Installer = $Installers[0].FullName
$Architecture = [regex]::Match($Installers[0].Name, '_(x64|arm64)[_.-]')
if (!$Architecture.Success) {
    throw "Expected x64 or arm64 architecture in installer filename."
}
$EnginePlatform = "windows-$($Architecture.Groups[1].Value)"
if ($Format -eq "nsis") {
    python scripts/verify-package-engines.py $EnginePlatform $Installer .engine/runtime
    if ($LASTEXITCODE -ne 0) { throw "Packaged engine verification failed." }
}

function Invoke-Msi([string] $Arguments) {
    $Process = Start-Process -FilePath "$env:SystemRoot/System32/msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
    if ($Process.ExitCode -ne 0) { throw "Windows Installer failed ($($Process.ExitCode)): $Arguments" }
}

if ($InstallTestDirectory) {
    if (Test-Path $InstallTestDirectory) { throw "Install-test directory already exists." }
    $Destination = [IO.Path]::GetFullPath($InstallTestDirectory)
    $Classes = "HKCU:\Software\Classes"
    $Extensions = @(".zip", ".7z", ".rar", ".tar")
    $Defaults = @{}
    foreach ($Ext in $Extensions) {
        $Key = Get-Item "$Classes\$Ext" -ErrorAction SilentlyContinue
        $Defaults[$Ext] = if ($Key) { $Key.GetValue("") } else { $null }
    }
    if ($Format -eq "msi") {
        Invoke-Msi ('/i "{0}" /qn /norestart INSTALLDIR="{1}"' -f $Installer, $Destination)
    } else {
        $TestInstall = Start-Process -FilePath $Installer -ArgumentList "/S /D=$Destination" -Wait -PassThru
        if ($TestInstall.ExitCode -ne 0) { throw "NSIS install failed ($($TestInstall.ExitCode))" }
    }

    foreach ($File in @("unizip.exe", "archive.dll", "unizip7.dll")) {
        if (!(Test-Path "$Destination/$File" -PathType Leaf)) { throw "Missing installed file: $File" }
    }
    python scripts/verify-package-engines.py $EnginePlatform $Destination .engine/runtime
    if ($LASTEXITCODE -ne 0) { throw "Installed engine verification failed." }
    $Executable = Join-Path $Destination "unizip.exe"
    $OpenCommand = '"{0}" "%1"' -f $Executable
    $ExtractCommand = '"{0}" --extract-to "%1"' -f $Executable
    function Assert-UniZipAssociation([bool] $Enabled) {
        foreach ($Ext in $Extensions) {
            $Key = Get-Item "$Classes\$Ext" -ErrorAction SilentlyContinue
            $Default = if ($Key) { $Key.GetValue("") } else { $null }
            if ($Default -cne $Defaults[$Ext]) { throw "Default handler changed for $Ext." }
            $OpenWith = Get-Item "$Classes\$Ext\OpenWithProgids" -ErrorAction SilentlyContinue
            $Shell = "$Classes\SystemFileAssociations\$Ext\shell"
            $Verb = Get-Item "$Shell\UniZip.Open\command" -ErrorAction SilentlyContinue
            $ExtractVerb = Get-Item "$Shell\UniZip.Extract\command" -ErrorAction SilentlyContinue
            $Here = Get-Item "$Shell\UniZip.ExtractHere\command" -ErrorAction SilentlyContinue
            $ProgId = "UniZip.Archive$Ext"
            if ($Enabled) {
                if (!$Here -or $Here.GetValue("") -cne ('"{0}" --extract-here "%1"' -f $Executable)) { throw "Invalid extract here for $Ext." }
                if (!$OpenWith -or $OpenWith.GetValueNames() -notcontains $ProgId) {
                    throw "Missing Open With entry for $Ext."
                }
                $IconFile = Join-Path "$Destination\archive-icons" ($Ext.Substring(1) + ".ico")
                if (!(Test-Path -LiteralPath $IconFile) -or (Get-Item "$Classes\$ProgId\DefaultIcon").GetValue("") -ne ('"{0}",0' -f $IconFile)) {
                    throw "Invalid document icon for $Ext."
                }
                if (!$Verb -or $Verb.GetValue("") -cne $OpenCommand) { throw "Invalid Explorer command for $Ext." }
                if (!$ExtractVerb -or $ExtractVerb.GetValue("") -cne $ExtractCommand) {
                    throw "Invalid Explorer extraction command for $Ext."
                }
            } elseif ($Here -or $Verb -or $ExtractVerb -or ($OpenWith -and $OpenWith.GetValueNames() -contains $ProgId)) {
                throw "UniZip association is still present for $Ext."
            }
        }
    }
    Assert-UniZipAssociation $false
    $Enabled = $false
    foreach ($Action in @("skip-install", "enable", "skip-install", "disable", "enable")) {
        $Change = Start-Process -FilePath $Executable -ArgumentList "--shell-integration", $Action -Wait -PassThru
        if ($Change.ExitCode -ne 0) { throw "Registry update failed: $Action" }
        if ($Action -ne "skip-install") { $Enabled = $Action -eq "enable" }
        Assert-UniZipAssociation $Enabled
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $MenuZip = [IO.Compression.ZipFile]::OpenRead((Join-Path $Destination "UniZip.Explorer.msix"))
    try { $SignedMenu = $null -ne $MenuZip.GetEntry("AppxSignature.p7x") } finally { $MenuZip.Dispose() }
    if ($SignedMenu -and [Environment]::OSVersion.Version.Build -ge 22000 -and !(Get-AppxPackage -Name UniZip.ExplorerMenu)) {
        throw "Windows 11 Explorer identity package is missing."
    }
    $Scratch = Join-Path ([IO.Path]::GetTempPath()) ("unizip-here-" + [guid]::NewGuid())
    try {
        $InputDir = New-Item -ItemType Directory -Path "$Scratch/input" -Force
        Set-Content -LiteralPath "$InputDir/keep.txt" -Value "archive"
        Set-Content -LiteralPath "$InputDir/new.txt" -Value "new"
        $Sample = Join-Path $Scratch "归档 sample.zip"
        Compress-Archive -Path "$InputDir/*" -DestinationPath $Sample
        Set-Content -LiteralPath "$Scratch/keep.txt" -Value "original"
        $Here = Start-Process $Executable -ArgumentList ('--extract-here "{0}"' -f $Sample) -PassThru -Wait
        if ($Here.ExitCode -ne 0 -or (Get-Content "$Scratch/keep.txt") -ne "original" -or
            (Test-Path "$Scratch/new.txt") -or (Get-Content "$Scratch/归档 sample/new.txt") -ne "new") { throw "Extract here failed." }
    } finally {
        if (Test-Path $Scratch) { Remove-Item -LiteralPath $Scratch -Recurse -Force }
    }
    $Seven = Join-Path $env:ProgramFiles "7-Zip"
    if (Test-Path "$Seven/7z.exe" -PathType Leaf) { $env:Path = "$Seven;$env:Path" }
    python tests/smoke.py "$Destination/unizip.exe"
    if ($LASTEXITCODE -ne 0) { throw "Installed archive smoke tests failed ($LASTEXITCODE)" }
    if ($Format -eq "msi") {
        Invoke-Msi ('/x "{0}" /qn /norestart' -f $Installer)
    } else {
        $Uninstall = Start-Process -FilePath "$Destination/uninstall.exe" -ArgumentList "/S" -Wait -PassThru
        if ($Uninstall.ExitCode -ne 0) { throw "NSIS uninstall failed ($($Uninstall.ExitCode))" }
    }
    if (Test-Path $Executable) { throw "UniZip executable is still present after uninstall." }
    Assert-UniZipAssociation $false
}

Write-Output $Installer
