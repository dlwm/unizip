param([Parameter(Mandatory = $true)][string] $VcpkgRoot)

$ErrorActionPreference = "Stop"
Set-Location (Join-Path $PSScriptRoot "..")
$Root = (Get-Location).Path
$Engine = Join-Path $Root ".engine"
$Cache = if ($env:UNIZIP_SOURCE_CACHE) { $env:UNIZIP_SOURCE_CACHE } else { Join-Path $Engine "downloads" }
$Runtime = Join-Path $Engine "runtime"
$Toolchain = Join-Path $VcpkgRoot "scripts/buildsystems/vcpkg.cmake"
if (!(Test-Path $Toolchain)) { throw "Could not find the vcpkg toolchain: $Toolchain" }

function Run([string] $Program, [string[]] $Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed ($LASTEXITCODE)" }
}

function Source([string] $File, [string] $Url, [string] $Hash, [string] $Folder) {
    $Archive = Join-Path $Cache $File
    if (!(Test-Path $Archive)) {
        $Partial = "$Archive.partial"
        Run "curl.exe" @("-fLsS", "--retry", "3", "--max-time", "180", $Url, "-o", $Partial)
        Move-Item $Partial $Archive
    }
    if ((Get-FileHash -Algorithm SHA256 $Archive).Hash -ne $Hash) { throw "Checksum mismatch: $File" }
    $Marker = Join-Path $Folder ".$File"
    if (!(Test-Path $Marker)) {
        New-Item -ItemType Directory -Force -Path $Folder | Out-Null
        Run "tar.exe" @("-xf", $Archive, "--strip-components", "1", "-C", $Folder)
        New-Item -ItemType File -Force -Path $Marker | Out-Null
    }
}

New-Item -ItemType Directory -Force -Path $Cache, "$Runtime/licenses" | Out-Null
Source "libarchive-3.8.11.tar.gz" "https://codeload.github.com/libarchive/libarchive/tar.gz/refs/tags/v3.8.11" "6e9560b2e0659ff688c5efb7717a68bb06b28ef65a69addcd6c424eaf9c319b1" "$Engine/source"
Source "7zip-26.06.tar.gz" "https://codeload.github.com/ip7z/7zip/tar.gz/refs/tags/26.06" "63bbf0ede83e4286ec8a2905ed732a12acc36dd4771984d870b054240ce761fa" "$Engine/7zip"
Run "python" @("scripts/patch-engine.py", "$Engine/source")
Run "python" @("scripts/seven-makefile.py", "$Engine/7zip")

$Arch = $env:VSCMD_ARG_TGT_ARCH
if ($Arch -notin @("x64", "arm64")) { throw "Run from an x64 or ARM64 Visual Studio developer shell." }
$Cmake = @(
    "-S", "$Engine/source", "-B", "$Engine/build", "-A", $Arch,
    "-DCMAKE_TOOLCHAIN_FILE=$Toolchain", "-DVCPKG_TARGET_TRIPLET=$Arch-windows-static-md",
    "-DENABLE_TEST=OFF", "-DENABLE_TAR=OFF", "-DENABLE_CPIO=OFF", "-DENABLE_CAT=OFF",
    "-DENABLE_UNZIP=OFF", "-DENABLE_LZO=OFF", "-DENABLE_LIBB2=OFF",
    "-DENABLE_PCREPOSIX=OFF", "-DENABLE_OPENSSL=OFF", "-DENABLE_CNG=ON"
)
Run "cmake" $Cmake
Run "cmake" @("--build", "$Engine/build", "--config", "Release", "--target", "archive", "--parallel", "8")
$ArchiveDll = Get-ChildItem "$Engine/build/libarchive/Release" -Filter "*archive*.dll" | Select-Object -First 1
if (!$ArchiveDll) { throw "libarchive DLL was not built." }
Copy-Item $ArchiveDll.FullName "$Runtime/archive.dll" -Force

$Bundle = "$Engine/7zip/CPP/7zip/Bundles/Format7zF"
Push-Location $Bundle
try { Run "nmake" @("/f", "unizip.mak", "PLATFORM=$Arch", "O=unizip-out", "USE_C_LZFINDOPT=1") }
finally { Pop-Location }
Copy-Item "$Bundle/unizip-out/7z.dll" "$Runtime/unizip7.dll" -Force
Copy-Item "$Engine/source/COPYING" "$Runtime/licenses/libarchive.txt" -Force
Copy-Item "$Engine/7zip/DOC/License.txt" "$Runtime/licenses/7zip.txt" -Force
Copy-Item "$Engine/7zip/DOC/copying.txt" "$Runtime/licenses/LGPL-2.1.txt" -Force
Copy-Item "$Engine/7zip/DOC/unRarLicense.txt" "$Runtime/licenses/unRAR.txt" -Force

Run "python" @("scripts/explorer-package.py", "--extension-header", "$Engine/archive_extensions.inc")
Run "cl.exe" @("/nologo", "/LD", "/MT", "/EHsc", "/utf-8", "/O2", "/I$Engine", "/Fo$Engine/explorer.obj", "packaging/windows/explorer.cpp", "/link", "/OUT:$Runtime/UniZipExplorer.dll", "/IMPLIB:$Engine/explorer.lib", "shlwapi.lib", "shell32.lib", "ole32.lib", "uuid.lib")
Run "python" @("scripts/explorer-package.py", $Arch)
