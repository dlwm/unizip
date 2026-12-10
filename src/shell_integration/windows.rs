use super::Status;
use std::{env, io, path::Path};
use windows_sys::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use winreg::{RegKey, enums::HKEY_CURRENT_USER};

const CLASSES: &str = r"Software\Classes";
const SETTINGS: &str = r"Software\UniZip\Integration";
const PROG_ID: &str = "UniZip.Archive";
const CAPABILITIES: &str = r"Software\UniZip\Capabilities";
const REGISTERED_APPS: &str = r"Software\RegisteredApplications";
const APP: &str = r"Applications\unizip.exe";
const EXTENSIONS: &str = include_str!("../../packaging/windows/extensions.txt");

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn root() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn decision() -> io::Result<Option<u32>> {
    let Some(settings) = optional(root().open_subkey(SETTINGS))? else {
        return Ok(None);
    };
    optional(settings.get_value("Enabled"))
}

fn read_string(key: &RegKey, path: &str, name: &str) -> io::Result<Option<String>> {
    let Some(entry) = optional(key.open_subkey(path))? else {
        return Ok(None);
    };
    optional(entry.get_value(name))
}

fn owner() -> io::Result<Option<String>> {
    read_string(
        &root(),
        r"Software\Classes\UniZip.Archive\shell\open\command",
        "",
    )
}

fn command(binary: &Path, arguments: &str) -> String {
    format!("\"{}\" {arguments}\"%1\"", binary.display())
}

fn windows_11() -> io::Result<bool> {
    let version = RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")?;
    let build: String = version.get_value("CurrentBuildNumber")?;
    Ok(build.parse::<u32>().is_ok_and(|n| n >= 22000))
}

#[derive(PartialEq)]
enum ExplorerPackage {
    Ready,
    Missing,
    Unsigned,
}

// Diagnose with the inbox AppxPackaging.dll when deployment only reports a wrapper HRESULT.
fn inspect_package(path: &Path) -> String {
    use ::windows::{
        Win32::{
            Storage::Packaging::Appx::{AppxFactory, IAppxFactory},
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize, STGM_READ, STGM_SHARE_DENY_WRITE,
            },
            UI::Shell::SHCreateStreamOnFileEx,
        },
        core::HSTRING,
    };
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> ::windows::core::Result<()> {
            let factory: IAppxFactory = CoCreateInstance(&AppxFactory, None, CLSCTX_INPROC_SERVER)?;
            let stream = SHCreateStreamOnFileEx(
                &HSTRING::from(path.as_os_str()),
                (STGM_READ | STGM_SHARE_DENY_WRITE).0,
                0,
                false,
                None,
            )?;
            factory
                .CreatePackageReader(&stream)?
                .GetManifest()?
                .GetPackageId()?;
            Ok(())
        })();
        if initialized {
            CoUninitialize();
        }
        match result {
            Ok(()) => "Windows 包读取器已读出清单和包标识。".to_owned(),
            Err(err) => format!("Windows 包读取器：{err}"),
        }
    }
}

fn explorer_package(action: &str) -> io::Result<ExplorerPackage> {
    use sha2::{Digest, Sha256};
    use std::{os::windows::process::CommandExt, process::Command};
    let exe = env::current_exe()?;
    let powershell = std::path::PathBuf::from(
        env::var_os("SystemRoot").ok_or_else(|| io::Error::other("无法定位 Windows 系统目录。"))?,
    )
    .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let result = Command::new(powershell)
        .creation_flags(0x08000000)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("../../packaging/windows/explorer-registration.ps1"),
        ])
        .env("UNIZIP_EXPLORER_ACTION", action)
        .env(
            "UNIZIP_CERT_HASH",
            format!(
                "{:X}",
                Sha256::digest(include_bytes!(
                    "../../packaging/windows/UniZip.Explorer.cer"
                ))
            ),
        )
        .env("UNIZIP_EXPLORER_ROOT", exe.parent().unwrap())
        .output()?;
    if action == "status" && result.status.code() == Some(2) {
        return Ok(ExplorerPackage::Missing);
    }
    if result.status.code() == Some(3) {
        return Ok(ExplorerPackage::Unsigned);
    }
    if !result.status.success() {
        let mut detail = String::from_utf8_lossy(&result.stderr).trim().to_owned();
        if action == "enable" && result.status.code() != Some(4) {
            detail.push('\n');
            detail.push_str(&inspect_package(
                &exe.with_file_name("UniZip.Explorer.msix"),
            ));
        }
        return Err(io::Error::other(format!(
            "Windows 11 一级右键菜单：{detail}"
        )));
    }
    Ok(ExplorerPackage::Ready)
}

#[cfg(feature = "desktop")]
pub fn open_menu_certificate() -> io::Result<()> {
    explorer_package("certificate").map(|_| ())
}

fn is_default(ext: &str) -> bool {
    use ::windows::{
        Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_PROGID, AssocQueryStringW},
        core::{HSTRING, PWSTR},
    };
    let mut buffer = [0u16; 512];
    let mut len = buffer.len() as u32;
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_PROGID,
            &HSTRING::from(ext),
            None,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut len,
        )
    };
    if result.0 != 0 || len == 0 || len as usize > buffer.len() {
        return false;
    }
    let id = String::from_utf16_lossy(&buffer[..len as usize - 1]);
    id.eq_ignore_ascii_case(APP)
        || id.eq_ignore_ascii_case(PROG_ID)
        || id.eq_ignore_ascii_case(&format!("{PROG_ID}{ext}"))
}

pub fn status() -> io::Result<Status> {
    let decision = decision()?;
    let expected = command(&env::current_exe()?, "--extract-here ");
    let extract = read_string(
        &root(),
        r"Software\Classes\SystemFileAssociations\.zip\shell\UniZip.ExtractHere\command",
        "",
    )?;
    let classic = decision == Some(1) && extract.as_ref() == Some(&expected);
    let modern = if windows_11()? {
        Some(explorer_package("status")?)
    } else {
        None
    };
    let classic_only = modern == Some(ExplorerPackage::Unsigned);
    let enabled = classic && modern != Some(ExplorerPackage::Missing);
    Ok(Status {
        decided: decision.is_some(),
        enabled,
        classic_only,
        default_formats: EXTENSIONS
            .split_whitespace()
            .filter(|ext| is_default(ext))
            .count(),
        supported_formats: EXTENSIONS.split_whitespace().count(),
        has_menu_certificate: modern.is_some()
            && !classic_only
            && env::current_exe()?
                .with_file_name("UniZip.Explorer.cer")
                .is_file(),
        partial: decision == Some(1) && !enabled,
        platform: "windows",
    })
}

fn write(key: &RegKey, path: &str, name: &str, value: &str) -> io::Result<()> {
    key.create_subkey(path)?.0.set_value(name, &value)
}

fn archive_type_label(extension: &str) -> String {
    let format = extension.to_ascii_uppercase();
    crate::localization::format("{0} 压缩包", &[("0", &format)])
}

fn register(classes: &RegKey, binary: &Path) -> io::Result<()> {
    let open = command(binary, "");
    let extract = command(binary, "--extract-to ");
    let here = command(binary, "--extract-here ");
    let icon = format!("\"{}\",0", binary.display());
    let icons = binary.with_file_name("archive-icons");
    let document_icon =
        |format: &str| format!("\"{}\",0", icons.join(format!("{format}.ico")).display());
    write(classes, PROG_ID, "", "UniZip archive")?;
    write(
        classes,
        &format!(r"{PROG_ID}\DefaultIcon"),
        "",
        &document_icon("arc"),
    )?;
    write(
        classes,
        &format!(r"{PROG_ID}\shell\open\command"),
        "",
        &open,
    )?;
    write(classes, APP, "FriendlyAppName", "UniZip")?;
    write(
        classes,
        &format!(r"{APP}\DefaultIcon"),
        "",
        &document_icon("arc"),
    )?;
    write(classes, &format!(r"{APP}\shell\open\command"), "", &open)?;
    let types = classes.create_subkey(format!(r"{APP}\SupportedTypes"))?.0;
    let user = root();
    write(&user, CAPABILITIES, "ApplicationName", "UniZip")?;
    let translate = crate::localization::text;
    write(
        &user,
        CAPABILITIES,
        "ApplicationDescription",
        translate("UniZip 压缩包管理器"),
    )?;
    write(&user, CAPABILITIES, "ApplicationIcon", &icon)?;
    let associations = user
        .create_subkey(format!(r"{CAPABILITIES}\FileAssociations"))?
        .0;
    for ext in EXTENSIONS.split_whitespace() {
        let format = &ext[1..];
        let prog_id = format!("{PROG_ID}.{format}");
        write(classes, &prog_id, "", &archive_type_label(format))?;
        write(
            classes,
            &format!(r"{prog_id}\DefaultIcon"),
            "",
            &document_icon(format),
        )?;
        write(
            classes,
            &format!(r"{prog_id}\shell\open\command"),
            "",
            &open,
        )?;
        write(
            classes,
            &format!(r"{prog_id}\Application"),
            "ApplicationName",
            "UniZip",
        )?;
        associations.set_value(ext, &prog_id)?;
        types.set_value(ext, &"")?;
        let choices = classes.create_subkey(format!(r"{ext}\OpenWithProgids"))?.0;
        choices.set_value(&prog_id, &"")?;
        optional(choices.delete_value(PROG_ID))?;
        for (verb, label, action) in [
            ("Open", "用 UniZip 打开", &open),
            ("ExtractHere", "解压到当前文件夹", &here),
            ("Extract", "解压到…", &extract),
        ] {
            let path = format!(r"SystemFileAssociations\{ext}\shell\UniZip.{verb}");
            write(classes, &path, "MUIVerb", translate(label))?;
            write(classes, &path, "Icon", &icon)?;
            write(classes, &format!(r"{path}\command"), "", action)?;
        }
    }
    write(&user, REGISTERED_APPS, "UniZip", CAPABILITIES)
}

fn unregister(classes: &RegKey, uninstalling: bool) -> io::Result<()> {
    use winreg::enums::KEY_SET_VALUE;
    let user = root();
    if read_string(&user, REGISTERED_APPS, "UniZip")?.as_deref() == Some(CAPABILITIES) {
        optional(
            user.open_subkey_with_flags(REGISTERED_APPS, KEY_SET_VALUE)?
                .delete_value("UniZip"),
        )?;
    }
    optional(user.delete_subkey_all(CAPABILITIES))?;
    for ext in EXTENSIONS.split_whitespace() {
        let path = format!(r"{ext}\OpenWithProgids");
        if let Some(key) = optional(classes.open_subkey_with_flags(&path, KEY_SET_VALUE))? {
            optional(key.delete_value(PROG_ID))?;
            optional(key.delete_value(format!("{PROG_ID}.{}", &ext[1..])))?;
        }
        for verb in ["Open", "Extract", "ExtractHere"] {
            optional(
                classes.delete_subkey_all(format!(
                    r"SystemFileAssociations\{ext}\shell\UniZip.{verb}"
                )),
            )?;
        }
    }
    optional(classes.delete_subkey_all(format!(r"{APP}\SupportedTypes")))?;
    let mut defaults = std::collections::HashSet::new();
    if !uninstalling {
        for extension in EXTENSIONS.split_whitespace() {
            let path = format!(
                r"Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\{extension}\UserChoice"
            );
            let default =
                read_string(&root(), &path, "ProgId")?.or(read_string(classes, extension, "")?);
            if let Some(default) = default {
                defaults.insert(default.to_ascii_lowercase());
            }
        }
    }
    let mut keep_owner = defaults.contains(&PROG_ID.to_ascii_lowercase());
    for extension in EXTENSIONS.split_whitespace() {
        let prog_id = format!("{PROG_ID}.{}", &extension[1..]);
        if defaults.contains(&prog_id.to_ascii_lowercase()) {
            keep_owner = true;
        } else {
            optional(classes.delete_subkey_all(prog_id))?;
        }
    }
    if !keep_owner && !defaults.contains(&APP.to_ascii_lowercase()) {
        optional(classes.delete_subkey_all(PROG_ID))?;
    }
    if !defaults.contains(&APP.to_ascii_lowercase()) {
        optional(classes.delete_subkey_all(APP))?;
    }
    Ok(())
}

fn refresh() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        )
    }
}

pub fn set(enabled: bool) -> io::Result<Status> {
    let classes = root().create_subkey(CLASSES)?.0;
    if enabled {
        let binary = env::current_exe()?;
        if let Err(error) = register(&classes, &binary).and_then(|()| save_decision(true)) {
            let _ = unregister(&classes, false);
            refresh();
            return Err(error);
        }
        if windows_11()? {
            refresh();
            explorer_package("enable")?;
        }
    } else {
        if windows_11()? && decision()? == Some(1) {
            explorer_package("disable")?;
        }
        unregister(&classes, false)?;
        save_decision(false)?;
    }
    refresh();
    status()
}

fn save_decision(enabled: bool) -> io::Result<()> {
    root()
        .create_subkey(SETTINGS)?
        .0
        .set_value("Enabled", &u32::from(enabled))
}

const INSTALL_TITLE: &str = "UniZip · 右键菜单";
const INSTALL_QUESTION: &str = "要在 Windows 文件资源管理器的右键菜单中添加 UniZip 命令吗？可通过菜单打开或解压归档。Windows 11 还支持压缩选中的文件和文件夹。\n\n以后可以在 UniZip「设置 → 右键菜单」打开或关闭这些命令。现有默认应用保持不变。";
const INSTALL_FAILED: &str = "无法更新右键菜单。请前往 UniZip「设置 → 右键菜单」查看详情。如果测试版提示证书不受信任，可在该处打开随附证书，按 Windows 向导完成安装后重试。";

fn prompt_install() -> io::Result<()> {
    use ::windows::{
        Win32::UI::WindowsAndMessaging::{
            IDNO, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_ICONWARNING, MB_OK, MB_RIGHT,
            MB_RTLREADING, MB_SETFOREGROUND, MB_TASKMODAL, MB_YESNO, MessageBoxW,
        },
        core::HSTRING,
    };

    let language = crate::localization::system_language();
    let title = HSTRING::from(crate::localization::text_for(language, INSTALL_TITLE));
    let show = |message, flags| {
        let text = HSTRING::from(crate::localization::text_for(language, message));
        let flags = if language == "ar" {
            flags | MB_RIGHT | MB_RTLREADING
        } else {
            flags
        };
        unsafe { MessageBoxW(None, &text, &title, flags | MB_SETFOREGROUND | MB_TASKMODAL) }
    };
    let result = (|| match decision()? {
        Some(1) => installer_command("silent-install"),
        Some(_) => Ok(()),
        None => match show(INSTALL_QUESTION, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) {
            IDYES => set(true).map(|_| ()),
            IDNO => installer_command("skip-install"),
            _ => Err(io::Error::last_os_error()),
        },
    })();
    if result.is_err() {
        show(INSTALL_FAILED, MB_OK | MB_ICONWARNING);
    }
    result
}

pub fn installer_command(action: &str) -> io::Result<()> {
    match action {
        "interactive-install" => prompt_install(),
        "enable" => set(true).map(|_| ()),
        "disable" => set(false).map(|_| ()),
        "skip-install" => {
            if decision()?.is_none() {
                set(false)?;
            }
            Ok(())
        }
        "silent-install" if decision()? == Some(1) => set(true).map(|_| ()),
        "silent-install" => {
            if decision()?.is_none() && owner()?.is_some() {
                // Old installers registered the entries without asking.
                let classes = root().create_subkey(CLASSES)?.0;
                unregister(&classes, false)?;
                refresh();
            }
            Ok(())
        }
        "uninstall" => {
            if owner()?.as_ref() == Some(&command(&env::current_exe()?, "")) {
                let classes = root().create_subkey(CLASSES)?.0;
                if windows_11()? && decision()? == Some(1) {
                    explorer_package("disable")?;
                }
                unregister(&classes, true)?;
                save_decision(false)?;
                refresh();
            }
            Ok(())
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid integration action",
        )),
    }
}
