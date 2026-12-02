@echo off
setlocal
title UniZip - Explorer menu diagnostics
echo UniZip Explorer menu - read-only diagnostics
echo.
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference = 'Stop';" ^
  "$exe = Get-Process -Name unizip -ErrorAction SilentlyContinue | Where-Object Path | Select-Object -First 1 -ExpandProperty Path;" ^
  "if (!$exe) { $open = Get-Item -LiteralPath 'HKCU:\Software\Classes\UniZip.Archive\shell\open\command' -ErrorAction SilentlyContinue; if ($open -and $open.GetValue('') -match '^\x22([^\x22]+)\x22') { $exe = $Matches[1] } };" ^
  "if (!$exe) { $exe = Join-Path $env:LOCALAPPDATA 'UniZip\unizip.exe' }; $dir = Split-Path $exe; $file = Join-Path $dir 'UniZip.Explorer.msix';" ^
  "$report = [ordered]@{ OSBuild = [Environment]::OSVersion.Version.Build; NativeArch = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE; AppFound = (Test-Path -LiteralPath $exe -PathType Leaf); MenuDllFound = (Test-Path -LiteralPath (Join-Path $dir 'UniZipExplorer.dll') -PathType Leaf); MsixFound = (Test-Path -LiteralPath $file -PathType Leaf) };" ^
  "if ($report.MsixFound) { $report.MsixSHA256 = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash; $sig = Get-AuthenticodeSignature -LiteralPath $file; $report.Signature = $sig.Status; $cert = $sig.SignerCertificate; if ($cert) { $id = $cert.Thumbprint; $report.Signer = $cert.Subject; $report.Thumbprint = $id; $report.CertInDate = ($cert.NotBefore -le (Get-Date) -and (Get-Date) -le $cert.NotAfter); $report.MachineTrustedPeople = Test-Path -LiteralPath ('Cert:\LocalMachine\TrustedPeople\' + $id); $report.UserTrustedPeople = Test-Path -LiteralPath ('Cert:\CurrentUser\TrustedPeople\' + $id) } };" ^
  "try { $packages = @(Get-AppxPackage -Name UniZip.ExplorerMenu); $report.RegisteredCount = $packages.Count; foreach ($pkg in $packages) { $report[$pkg.PackageFullName] = [string]$pkg.Status; $manifest = Get-AppxPackageManifest -Package $pkg.PackageFullName; $report['ZipVerbs-' + $pkg.PackageFamilyName] = ($manifest.SelectNodes('//*[local-name()=''ItemType'' and @Type=''.zip'']/*[local-name()=''Verb'']') | ForEach-Object { $_.GetAttribute('Id') }) -join ', ' } } catch { $report.RegistrationReadError = $_.Exception.Message };" ^
  "$report.GetEnumerator() | Format-Table -Property Key,Value -HideTableHeaders -Wrap | Out-Host;" ^
  "$log = 'Microsoft-Windows-AppXDeploymentServer/Operational'; try { $events = Get-WinEvent -FilterHashtable @{LogName=$log; StartTime=(Get-Date).AddDays(-3)} -MaxEvents 1500; $last = $events | Where-Object { $_.Message -match 'UniZip\.Explorer' } | Select-Object -First 1; if ($last) { $last | Select-Object TimeCreated,Id,ActivityId | Format-List; if ($last.ActivityId -and $last.ActivityId -ne [guid]::Empty) { Get-AppxLog -ActivityId $last.ActivityId -ErrorAction Stop | Where-Object { $_.Message -match '0x[89a-f][0-9a-f]{7}' } | Select-Object -Last 3 -Property Time,Id,Message | Format-List } } else { 'No recent UniZip deployment event found.' } } catch { Write-Output ('Deployment log: ' + $_.Exception.Message) }"
echo.
pause
