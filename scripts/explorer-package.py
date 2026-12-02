"""Build the small package which gives Explorer verbs their Windows 11 app identity."""
from base64 import b64encode
from hashlib import sha256
import os
from pathlib import Path
import re
import shutil
import ssl
import sys
import subprocess
import tempfile
from xml.etree import ElementTree as ET
from zipfile import ZipFile, ZIP_STORED
from xml.sax.saxutils import quoteattr

root = Path(__file__).resolve().parents[1]
if sys.argv[1] == "--extension-header":
    extensions = (root / "packaging/windows/extensions.txt").read_text().split()
    if not all(re.fullmatch(r"\.[a-z0-9]+", ext) for ext in extensions):
        raise ValueError("Invalid archive extension")
    Path(sys.argv[2]).write_text(",\n".join(f'L"{ext}"' for ext in extensions))
    sys.exit()

arch = sys.argv[1]
if arch not in ("x64", "arm64"):
    raise ValueError("Unsupported Explorer architecture")
output = root / ".engine/runtime/explorer/UniZip.Explorer.msix"
output.parent.mkdir(parents=True, exist_ok=True)
certificate = output.with_suffix(".cer")
certificate.unlink(missing_ok=True)
test_certificate = root / "packaging/windows/UniZip.Explorer.cer"
version = "1.0.0.1"  # Explorer manifest version, independent of the desktop app.
cached = root / ".engine/signed-explorer" / arch / version / "UniZip.Explorer.msix"
makeappx = shutil.which("makeappx.exe") if os.name == "nt" else None
makemsix = os.environ.get("UNIZIP_MAKEMSIX") or shutil.which("makemsix")
signed = os.environ.get("UNIZIP_EXPLORER_MSIX")
local_tool = root / ".engine/tools/msix-sdk/bin/makemsix"
if not makemsix and local_tool.is_file() and os.name != "nt":
    makemsix = str(local_tool)
if signed is None and not os.environ.get("UNIZIP_EXPLORER_PUBLISHER") and cached.is_file():
    signed = cached
bundled = root / "packaging/windows/UniZip.Explorer.x64.msix"
use_bundled = signed is None and arch == "x64" and not os.environ.get("UNIZIP_EXPLORER_PUBLISHER")
if use_bundled:
    signed = bundled

publisher = os.environ.get("UNIZIP_EXPLORER_PUBLISHER", "CN=UniZip")
if use_bundled:
    # This package describes Explorer integration, which has its own version.
    publisher = "CN=UniZip Explorer Test 3"

root_clsid = "29dff345-b98c-4728-b9c4-46e2331bf811"
classes = f'<com:Class Id="{root_clsid}" Path="UniZipExplorer.dll" ThreadingModel="STA"/>'
command = f'<desktop5:Verb Id="UniZip" Clsid="{root_clsid}"/>'
items = "".join(f'<desktop5:ItemType Type="{kind}">{command}</desktop5:ItemType>' for kind in ("*", "Directory"))
manifest = f'''<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
 xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
 xmlns:uap10="http://schemas.microsoft.com/appx/manifest/uap/windows10/10"
 xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
 xmlns:desktop4="http://schemas.microsoft.com/appx/manifest/desktop/windows10/4"
 xmlns:desktop5="http://schemas.microsoft.com/appx/manifest/desktop/windows10/5"
 xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
 IgnorableNamespaces="uap uap10 com desktop4 desktop5 rescap">
 <Identity Name="UniZip.ExplorerMenu" Publisher={quoteattr(publisher)} Version="{version}" ProcessorArchitecture="{arch}"/>
 <Properties><DisplayName>UniZip</DisplayName><PublisherDisplayName>UniZip</PublisherDisplayName><Logo>Logo.png</Logo><uap10:AllowExternalContent>true</uap10:AllowExternalContent></Properties>
 <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.22000.0" MaxVersionTested="10.0.26100.0"/></Dependencies>
 <Resources><Resource Language="zh-CN"/></Resources>
 <Applications><Application Id="UniZip" Executable="unizip.exe" uap10:RuntimeBehavior="win32App" uap10:TrustLevel="mediumIL">
 <uap:VisualElements DisplayName="UniZip" Description="UniZip" BackgroundColor="transparent" Square150x150Logo="Logo.png" Square44x44Logo="Logo.png" AppListEntry="none"/>
 <Extensions><com:Extension Category="windows.comServer"><com:ComServer><com:SurrogateServer DisplayName="UniZip">{classes}</com:SurrogateServer></com:ComServer></com:Extension>
 <desktop4:Extension Category="windows.fileExplorerContextMenus"><desktop4:FileExplorerContextMenus>{items}</desktop4:FileExplorerContextMenus></desktop4:Extension></Extensions>
 </Application></Applications><Capabilities><rescap:Capability Name="runFullTrust"/></Capabilities></Package>'''

if signed:
    if use_bundled and sha256(bundled.read_bytes()).hexdigest() != "13f8bed072379349eec741012b6b4d5b0e4dfa2a3537b6431a5177d0fb0b2024":
        raise ValueError("Bundled Explorer package does not match the Windows-verified artifact.")
    with ZipFile(signed) as package:
        signature = package.read("AppxSignature.p7x")
        actual_manifest = package.read("AppxManifest.xml")
        def menu_bindings(xml):
            return sorted((group.get("Type"), verb.get("Id"), verb.get("Clsid", "").lower())
                          for group in ET.fromstring(xml).findall(".//{*}FileExplorerContextMenus/{*}ItemType")
                          for verb in group.findall("{*}Verb"))

        if menu_bindings(actual_manifest) != menu_bindings(manifest):
            raise ValueError("Signed package has different Explorer menu commands.")
        if use_bundled and actual_manifest != manifest.encode():
            raise ValueError("Explorer manifest changed. Rebuild and sign the bundled package.")
        identity = ET.fromstring(actual_manifest).find("{*}Identity")
        if (identity.get("Name") != "UniZip.ExplorerMenu" or
                identity.get("ProcessorArchitecture") != arch or identity.get("Version") != version
                or "OID.2.25.311729368913984317654407730594956997722" in identity.get("Publisher", "")
                or not signature.startswith(b"PKCX")):
            raise ValueError("Expected signed UniZip Explorer package for " + arch)
    if (makeappx or makemsix) and not use_bundled:
        with tempfile.TemporaryDirectory(dir=output.parent) as temp:
            if makeappx:
                command = [makeappx, "unpack", "/p", signed, "/d", temp, "/o"]
            else:
                # The tester decides Windows trust. Verify the signed package with the SDK.
                command = [makemsix, "unpack", "-ac", "-p", signed, "-d", temp]
            subprocess.run(command, check=True)
    if use_bundled:
        include_certificate = test_certificate.read_bytes() in signature
    elif os.name == "nt":
        # Exercise the same Windows SIP that verifies the package on the target.
        powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
        verified = subprocess.run([
            powershell, "-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference = 'Stop'; "
            "$sig = Get-AuthenticodeSignature -LiteralPath $env:UNIZIP_VERIFY_MSIX; "
            "if ($sig.Status -ne 'Valid') { throw \"Explorer MSIX: $($sig.Status) $($sig.StatusMessage)\" }; "
            "[Convert]::ToBase64String($sig.SignerCertificate.RawData)",
        ], env={**os.environ, "UNIZIP_VERIFY_MSIX": str(Path(signed).resolve())}, check=True, stdout=subprocess.PIPE)
        include_certificate = verified.stdout.strip() == b64encode(test_certificate.read_bytes())
    else:
        include_certificate = False
        if test_certificate.read_bytes() in signature:
            # Our self-signed test package has exactly one CMS certificate.
            pem = subprocess.check_output(["openssl", "pkcs7", "-inform", "DER", "-print_certs"],
                                          input=signature[4:]).decode("ascii")
            certificates = re.findall(r"-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----", pem, re.S)
            include_certificate = len(certificates) == 1 and ssl.PEM_cert_to_DER_cert(certificates[0]) == test_certificate.read_bytes()
    if Path(signed).resolve() != output.resolve():
        shutil.copyfile(signed, output)
    if include_certificate:
        shutil.copyfile(test_certificate, certificate)
    sys.exit()

files = {"AppxManifest.xml": manifest.encode(), "Logo.png": (root / "icons/icon.png").read_bytes()}
# Packages intended for signing must go through Microsoft's packaging SDK.
# The ZIP fallback below is only the placeholder used by classic-menu builds.
if makeappx or makemsix:
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        source = Path(temp) / "input"
        source.mkdir()
        for name, data in files.items():
            (source / name).write_bytes(data)
        packed = Path(temp) / output.name
        if makeappx:
            # Sparse-package executables and the COM server live in ExternalLocation.
            command = [makeappx, "pack", "/d", source, "/p", packed, "/nv"]
        else:
            command = [makemsix, "pack", "-d", source, "-p", packed]
        subprocess.run(command, check=True)
        os.replace(packed, output)
    sys.exit()
if os.environ.get("UNIZIP_EXPLORER_PUBLISHER"):
    raise SystemExit("Signing requires Windows SDK MakeAppx.exe or Microsoft MSIX SDK makemsix (UNIZIP_MAKEMSIX).")
blockmap = ET.Element("BlockMap", xmlns="http://schemas.microsoft.com/appx/2010/blockmap",
                      HashMethod="http://www.w3.org/2001/04/xmlenc#sha256")
for name, data in files.items():
    node = ET.SubElement(blockmap, "File", Name=name, Size=str(len(data)), LfhSize=str(30 + len(name)))
    for start in range(0, len(data), 65536):
        ET.SubElement(node, "Block", Hash=b64encode(sha256(data[start:start+65536]).digest()).decode())
files["AppxBlockMap.xml"] = ET.tostring(blockmap, encoding="utf-8")
files["[Content_Types].xml"] = b'''<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="png" ContentType="image/png"/>
<Override PartName="/AppxManifest.xml" ContentType="application/vnd.ms-appx.manifest+xml"/>
<Override PartName="/AppxBlockMap.xml" ContentType="application/vnd.ms-appx.blockmap+xml"/></Types>'''
with ZipFile(output, "w", ZIP_STORED) as package:
    for name, data in files.items():
        package.writestr(name, data)
