$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
try {
    $root = $env:UNIZIP_EXPLORER_ROOT
    $file = Join-Path $root "UniZip.Explorer.msix"
    if ($env:UNIZIP_EXPLORER_ACTION -eq "certificate") {
        $cer = Join-Path $root "UniZip.Explorer.cer"
        $certStream = [IO.File]::OpenRead($cer)
        try {
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            $leaf = $signature.SignerCertificate
            $hash = (Get-FileHash -InputStream $certStream -Algorithm SHA256).Hash
            $certStream.Position = 0
            $public = [Security.Cryptography.X509Certificates.X509Certificate2]::new($cer)
            if ($hash -ne $env:UNIZIP_CERT_HASH -or !$leaf -or $signature.Status -eq "HashMismatch" -or
                [Convert]::ToBase64String($leaf.RawData) -cne [Convert]::ToBase64String($public.RawData)) {
                throw "随包证书与菜单扩展不匹配，请重新安装 UniZip。"
            }
            Start-Process -FilePath $cer -Wait
        } finally { $certStream.Dispose() }
        exit 0
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($file)
    try {
        $manifest = [xml]::new()
        $manifest.XmlResolver = $null
        $manifest.Load($zip.GetEntry("AppxManifest.xml").Open())
        $publisher = $manifest.Package.Identity.Publisher
        $version = [version]$manifest.Package.Identity.Version
        $unsigned = $null -eq $zip.GetEntry("AppxSignature.p7x")
    } finally { $zip.Dispose() }
    $settings = "HKCU:\Software\UniZip\Integration"
    $previousFamily = (Get-ItemProperty -LiteralPath $settings -Name ExplorerPackageFamily -ErrorAction SilentlyContinue).ExplorerPackageFamily
    $packages = @(Get-AppxPackage -Name UniZip.ExplorerMenu)
    $previous = @($packages | Where-Object PackageFamilyName -eq $previousFamily)
    if ($unsigned -and $env:UNIZIP_EXPLORER_ACTION -in @("enable", "status")) {
        exit 3
    }
    $matching = @($packages | Where-Object Publisher -eq $publisher)
    switch ($env:UNIZIP_EXPLORER_ACTION) {
        "status" {
            if (!($matching | Where-Object { $_.Version -eq $version })) { exit 2 }
        }
        "enable" {
            $signature = Get-AuthenticodeSignature -LiteralPath $file
            if ($signature.Status -eq "HashMismatch") {
                $digest = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
                throw "菜单扩展的签名摘要校验失败（HashMismatch）。请更换安装包。MSIX SHA256: $digest"
            }
            try {
                Add-AppxPackage -Path $file -ExternalLocation $root
            } catch {
                $detail = $_.Exception.Message
                $digest = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
                $activity = [regex]::Match($detail, '(?i)ActivityId[^0-9a-f]+([0-9a-f-]{36})')
                if ($activity.Success) {
                    $id = ([guid]$activity.Groups[1].Value).ToString("B")
                    $filter = "*[System[Correlation[@ActivityID='$id' or @RelatedActivityID='$id'] and (Level=1 or Level=2 or Level=3)]]"
                    $events = Get-WinEvent -LogName "Microsoft-Windows-AppxPackaging/Operational" -FilterXPath $filter -MaxEvents 3 -ErrorAction SilentlyContinue
                    foreach ($event in $events) { $detail += [Environment]::NewLine + $event.Message }
                }
                throw "$detail | MSIX: $file | SHA256: $digest | Authenticode: $($signature.Status) $($signature.StatusMessage)"
            }
            $installed = Get-AppxPackage -Name UniZip.ExplorerMenu | Where-Object Publisher -eq $publisher
            if (!$installed) { throw "Windows 未返回已注册的 UniZip 菜单扩展。" }
            foreach ($old in $previous) {
                if ($old.PackageFamilyName -ne $installed.PackageFamilyName) {
                    Remove-AppxPackage -Package $old.PackageFullName
                }
            }
            Set-ItemProperty -LiteralPath $settings -Name ExplorerPackageFamily -Value $installed.PackageFamilyName
        }
        "disable" {
            foreach ($package in (@($previous + $matching) | Sort-Object PackageFullName -Unique)) {
                Remove-AppxPackage -Package $package.PackageFullName
            }
            Remove-ItemProperty -LiteralPath $settings -Name ExplorerPackageFamily -ErrorAction SilentlyContinue
        }
        default { throw "Unknown registration action" }
    }
} catch {
    $message = $_.Exception.Message -replace '\\u000[dD]', "" -replace '\\u000[aA]', [Environment]::NewLine
    if ($message -match '0x800B0109|0x800B010A') {
        $code = $Matches[0]
        $cert = $signature.SignerCertificate
        $message = "Windows 无法建立菜单扩展的证书信任链（$code）。"
        if ($cert) {
            $message += " 签名者 $($cert.Subject)，证书指纹 $($cert.Thumbprint)。"
            if ($cert.Subject -eq $cert.Issuer) {
                $machine = Test-Path -LiteralPath "Cert:\LocalMachine\TrustedPeople\$($cert.Thumbprint)"
                $user = Test-Path -LiteralPath "Cert:\CurrentUser\TrustedPeople\$($cert.Thumbprint)"
                if ($machine) {
                    $message += " 本地计算机的「受信任人」中已有此证书。请检查证书有效期和系统策略。"
                } else {
                    if ($user) { $message += " 此证书只导入到了当前用户的「受信任人」。" }
                    $message += " 如在测试机上使用，请核对随包公钥证书的指纹，然后将其安装到「本地计算机 → 受信任人」，返回后点「启用全部」。"
                }
            } else {
                $message += " 请在「数字签名 → 详细信息 → 查看证书 → 证书路径」检查证书链。"
            }
        }
        [Console]::Error.WriteLine($message)
        exit 4
    }
    [Console]::Error.WriteLine($message)
    exit 1
}
