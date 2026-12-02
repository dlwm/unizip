use super::{Status, managed_text};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub fn status(config: &Path, home: &Path) -> io::Result<Status> {
    Ok(Status {
        decided: config.join("shell-integration-decided").try_exists()?,
        enabled: owned(&registration(home))?,
        platform: "linux",
    })
}

pub fn set(config: &Path, home: &Path, enabled: bool) -> io::Result<Status> {
    change(config, &registration(home), enabled)?;
    status(config, home)
}

fn change(config: &Path, path: &Path, enabled: bool) -> io::Result<()> {
    fs::create_dir_all(config)?;
    if enabled {
        if fs::symlink_metadata(path).is_ok() && !owned(path)? {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "已存在同名的文件管理器入口。",
            ));
        }
        register(path)?;
    } else if owned(path)? {
        remove(path)?;
    }
    if let Err(error) = fs::write(config.join("shell-integration-decided"), []) {
        if enabled {
            let _ = remove(path);
        }
        return Err(error);
    }
    if path.parent().is_some_and(Path::is_dir) {
        let _ = std::process::Command::new("/usr/bin/update-desktop-database")
            .arg(path.parent().unwrap())
            .output();
    }
    Ok(())
}

fn registration(home: &Path) -> PathBuf {
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    data.join("applications/app.unizip.extract.desktop")
}

const DESKTOP: &str = include_str!("../../packaging/linux/unizip-extract.desktop");

fn owned(path: &Path) -> io::Result<bool> {
    Ok(managed_text(path)?.is_some_and(|text| text.contains("\nX-UniZip-Managed=true\n")))
}

fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path)
}

fn register(path: &Path) -> io::Result<()> {
    use std::io::Write;
    let binary = env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
        .map_or_else(env::current_exe, Ok)?;
    let binary = binary
        .to_str()
        .filter(|path| !path.chars().any(char::is_control))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "无法读取 UniZip 安装路径。"))?;
    // Escape the command argument, then escape the desktop-entry string layer.
    let argument = binary
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%");
    let argument = format!("\"{}\"", argument.replace('\\', "\\\\"));
    let text = DESKTOP.replace("@UNIZIP_EXEC@", &argument);
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(text.as_bytes())?;
    if owned(path)? {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integration_can_be_declined_enabled_and_removed() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let config = home.join("settings");
        let path = home.join("applications/app.unizip.extract.desktop");
        assert!(!owned(&path).unwrap());

        change(&config, &path, false).unwrap();
        assert!(config.join("shell-integration-decided").is_file());
        assert!(!path.exists());

        change(&config, &path, true).unwrap();
        assert!(owned(&path).unwrap());

        change(&config, &path, false).unwrap();
        assert!(!path.exists());

        fs::write(&path, b"unrelated entry").unwrap();
        assert!(change(&config, &path, true).is_err());
        change(&config, &path, false).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"unrelated entry");
    }
}
