use super::{Status, managed_text};
use crate::{localization, paths};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

const DECISION_FILE: &str = "shell-integration-decided";
const DECISION: &[u8] = b"finder-actions-v3\n";
const INFO: &str = include_str!("../../packaging/macos/Services.plist");
const BACKGROUND_COLOR: &str =
    "\t\t\t<key>NSBackgroundColorName</key>\n\t\t\t<string>background</string>\n";
const WORKFLOW: &str = include_str!("../../packaging/macos/document.wflow");

struct Action {
    title: &'static str,
    input_type: &'static str,
    flag: &'static str,
}

const LEGACY_EXTRACT: Action = Action {
    title: "用 UniZip 解压",
    input_type: "public.data",
    flag: "--enqueue-extract",
};

const ACTIONS: [Action; 4] = [
    Action {
        title: "用 UniZip 解压到当前文件夹",
        input_type: "public.data",
        flag: "--extract-here",
    },
    Action {
        title: "用 UniZip 解压到…",
        input_type: "public.data",
        flag: "--extract-to",
    },
    Action {
        title: "用 UniZip 打开",
        input_type: "public.data",
        flag: "--open-archive",
    },
    Action {
        title: "用 UniZip 压缩",
        input_type: "public.folder",
        flag: "--create-from-folders",
    },
];

impl Action {
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.workflow", self.title))
    }

    fn info(&self) -> String {
        INFO.replace("用 UniZip 解压", self.title)
            .replace("public.data", self.input_type)
    }

    fn owns(&self, root: &Path) -> io::Result<bool> {
        let contents = root.join("Contents");
        for path in [root, &contents] {
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        let info = self.info();
        let legacy_info = info.replace(BACKGROUND_COLOR, "");
        Ok(managed_text(&contents.join("Info.plist"))?
            .is_some_and(|text| text == info || text == legacy_info))
    }

    fn localized_menu_items(&self) -> impl Iterator<Item = (&'static str, String)> + '_ {
        localization::supported_languages().map(|language| {
            let directory = match language {
                "zh-CN" => "zh-Hans",
                "zh-TW" => "zh-Hant",
                name => name,
            };
            let label = localization::text_for(language, self.title);
            // Keep the default title as the system's lookup key. Changing it or
            // renaming the bundle would change the service the user enabled.
            (directory, format!("{:?} = {:?};\n", self.title, label))
        })
    }

    fn has_current_menu_items(&self, contents: &Path) -> io::Result<bool> {
        let resources = contents.join("Resources");
        if !is_directory(&resources)? {
            return Ok(false);
        }
        for (locale, strings) in self.localized_menu_items() {
            let localized = resources.join(format!("{locale}.lproj"));
            if !is_directory(&localized)?
                || managed_text(&localized.join("ServicesMenu.strings"))?.as_deref()
                    != Some(&strings)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn write_menu_items(&self, contents: &Path) -> io::Result<()> {
        for (locale, strings) in self.localized_menu_items() {
            let localized = contents.join("Resources").join(format!("{locale}.lproj"));
            fs::create_dir_all(&localized)?;
            fs::write(localized.join("ServicesMenu.strings"), strings)?;
        }
        Ok(())
    }

    fn workflow(&self, binary: &str) -> String {
        let shell_path = format!("'{}'", binary.replace('\'', "'\"'\"'"));
        let flag = if self.flag == "--extract-here" {
            "--extract-here --finder-panel"
        } else {
            self.flag
        };
        let command = format!("{shell_path} {flag} \"$@\" </dev/null >/dev/null 2>&1 &");
        let xml = command
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        WORKFLOW.replace("@UNIZIP_COMMAND@", &xml)
    }
}

fn is_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn services(home: &Path) -> PathBuf {
    home.join("Library/Services")
}

pub fn status(config: &Path, home: &Path) -> io::Result<Status> {
    let dir = services(home);
    let mut count = 0;
    for action in &ACTIONS {
        let path = action.path(&dir);
        if action.owns(&path)? && path.join("Contents/document.wflow").is_file() {
            count += 1;
        }
    }
    let legacy = LEGACY_EXTRACT.owns(&LEGACY_EXTRACT.path(&dir))?;
    let enabled = count > 0 || legacy;
    let partial = enabled && count < ACTIONS.len();
    let decision = managed_text(&config.join(DECISION_FILE))?;
    Ok(Status {
        decided: if partial {
            decision
                .as_deref()
                .is_some_and(|text| text.as_bytes() == DECISION)
        } else {
            decision.is_some()
        },
        enabled,
        partial,
        platform: "macos",
    })
}

pub fn set(config: &Path, home: &Path, enabled: bool) -> io::Result<Status> {
    change(config, home, enabled, &env::current_exe()?)?;
    status(config, home)
}

// Renew the actions covered by the user's existing consent.
#[cfg(feature = "desktop")]
pub fn refresh(config: &Path, home: &Path) -> io::Result<bool> {
    let current = status(config, home)?;
    if !current.decided || !current.enabled || current.partial {
        return Ok(false);
    }
    let binary = env::current_exe()?;
    let binary = binary
        .to_str()
        .ok_or_else(|| io::Error::other("无法读取 UniZip 安装路径。"))?;
    for action in &ACTIONS {
        let contents = action.path(&services(home)).join("Contents");
        if managed_text(&contents.join("Info.plist"))?.as_deref() != Some(&action.info())
            || managed_text(&contents.join("document.wflow"))?.as_deref()
                != Some(&action.workflow(binary))
            || !action.has_current_menu_items(&contents)?
        {
            set(config, home, true)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn keep_existing(config: &Path, home: &Path) -> io::Result<Status> {
    let current = status(config, home)?;
    if current.partial && !current.decided {
        decision_file(config)?.persist(config.join(DECISION_FILE))?;
    }
    status(config, home)
}

fn decision_file(config: &Path) -> io::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    fs::create_dir_all(config)?;
    let mut decision = tempfile::NamedTempFile::new_in(config)?;
    decision.write_all(DECISION)?;
    Ok(decision)
}

struct Change<'a> {
    action: &'a Action,
    install: bool,
    path: PathBuf,
    staged: PathBuf,
    backup: PathBuf,
    owned: bool,
    backed_up: bool,
    installed: bool,
}

fn change(config: &Path, home: &Path, enabled: bool, binary: &Path) -> io::Result<()> {
    let decision = decision_file(config)?;
    let decision_path = config.join(DECISION_FILE);
    let dir = services(home);
    if enabled {
        fs::create_dir_all(&dir)?;
    } else if !dir.try_exists()? {
        decision.persist(decision_path)?;
        return Ok(());
    }

    let binary = if enabled {
        binary
            .to_str()
            .filter(|path| !path.chars().any(char::is_control))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "无法读取 UniZip 安装路径。")
            })?
    } else {
        ""
    };
    let stage = tempfile::tempdir_in(&dir)?;
    let mut changes = Vec::with_capacity(ACTIONS.len() + 1);
    let planned = ACTIONS
        .iter()
        .map(|action| (action, enabled))
        .chain([(&LEGACY_EXTRACT, false)]);
    for (index, (action, install)) in planned.enumerate() {
        let path = action.path(&dir);
        let owned = action.owns(&path)?;
        if !install && !owned {
            continue;
        }
        if install && !owned && path.symlink_metadata().is_ok() {
            return Err(conflict(action));
        }
        let staged = stage.path().join(format!("new-{index}.workflow"));
        if install {
            let workflow = action.workflow(binary);
            let info = action.info();
            if owned
                && managed_text(&path.join("Contents/Info.plist"))?.as_deref() == Some(&info)
                && managed_text(&path.join("Contents/document.wflow"))?.as_deref()
                    == Some(&workflow)
                && action.has_current_menu_items(&path.join("Contents"))?
            {
                continue;
            }
            let contents = staged.join("Contents");
            fs::create_dir_all(&contents)?;
            fs::write(contents.join("Info.plist"), info)?;
            fs::write(contents.join("document.wflow"), workflow)?;
            action.write_menu_items(&contents)?;
        }
        changes.push(Change {
            action,
            install,
            path,
            staged,
            backup: stage.path().join(format!("old-{index}.workflow")),
            owned,
            backed_up: false,
            installed: false,
        });
    }

    let result = (|| {
        for change in &mut changes {
            if change.owned {
                if !change.action.owns(&change.path)? {
                    return Err(conflict(change.action));
                }
                fs::rename(&change.path, &change.backup)?;
                change.backed_up = true;
            }
            if change.install {
                paths::publish(&change.staged, &change.path)?;
                change.installed = true;
            }
        }
        decision.persist(decision_path)?;
        Ok(())
    })();
    if let Err(error) = result {
        let mut recovery_error = None;
        for change in changes.iter().rev() {
            let restore = (|| {
                if change.installed && change.action.owns(&change.path)? {
                    fs::rename(&change.path, &change.staged)?;
                }
                if change.backed_up {
                    paths::publish(&change.backup, &change.path)?;
                }
                Ok::<(), io::Error>(())
            })();
            if let Err(restore) = restore {
                recovery_error = Some(restore);
            }
        }
        if let Some(restore) = recovery_error {
            let backup = stage.keep();
            return Err(io::Error::other(format!(
                "{error}。恢复右键菜单时出错（{restore}），原文件保存在 {}。",
                backup.display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

fn conflict(action: &Action) -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("已存在同名的访达操作「{}」。", action.title),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_actions_require_consent_and_can_be_removed_together() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        let binary = Path::new("/Applications/UniZip.app/Contents/MacOS/unizip");

        assert!(!status(&config, home.path()).unwrap().decided);
        change(&config, home.path(), false, binary).unwrap();
        let declined = status(&config, home.path()).unwrap();
        assert!(declined.decided && !declined.enabled);
        assert!(!services(home.path()).exists());

        change(&config, home.path(), true, binary).unwrap();
        let enabled = status(&config, home.path()).unwrap();
        assert!(enabled.decided && enabled.enabled && !enabled.partial);
        for action in &ACTIONS {
            assert!(action.owns(&action.path(&services(home.path()))).unwrap());
        }

        change(&config, home.path(), false, binary).unwrap();
        assert!(!status(&config, home.path()).unwrap().enabled);
        assert_eq!(fs::read_dir(services(home.path())).unwrap().count(), 0);
    }

    #[test]
    fn upgrading_legacy_extraction_requires_consent_for_other_actions() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        let dir = services(home.path());
        let binary = Path::new("/Applications/UniZip.app/Contents/MacOS/unizip");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join(DECISION_FILE), []).unwrap();
        assert!(status(&config, home.path()).unwrap().decided);

        let extract = LEGACY_EXTRACT.path(&dir);
        let contents = extract.join("Contents");
        fs::create_dir_all(&contents).unwrap();
        fs::write(
            contents.join("Info.plist"),
            INFO.replace(BACKGROUND_COLOR, ""),
        )
        .unwrap();
        fs::write(
            contents.join("document.wflow"),
            LEGACY_EXTRACT.workflow(binary.to_str().unwrap()),
        )
        .unwrap();

        let legacy = status(&config, home.path()).unwrap();
        assert!(!legacy.decided && legacy.enabled && legacy.partial);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        let open = ACTIONS[1].path(&dir);
        fs::write(&open, b"a user's file").unwrap();
        assert_eq!(
            change(&config, home.path(), true, binary)
                .unwrap_err()
                .kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(!status(&config, home.path()).unwrap().decided);
        assert!(extract.exists());
        assert!(!ACTIONS[2].path(&dir).exists());

        let kept = keep_existing(&config, home.path()).unwrap();
        assert!(kept.decided && kept.enabled && kept.partial);
        assert!(extract.exists());
        assert!(!ACTIONS[2].path(&dir).exists());

        change(&config, home.path(), false, binary).unwrap();
        assert!(!extract.exists());
        assert_eq!(fs::read(open).unwrap(), b"a user's file");
    }

    #[test]
    fn renews_owned_workflows_from_the_previous_release() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        let dir = services(home.path());
        let binary = Path::new("/Applications/UniZip.app/Contents/MacOS/unizip");

        change(&config, home.path(), true, binary).unwrap();
        for action in &ACTIONS {
            fs::write(
                action.path(&dir).join("Contents/Info.plist"),
                action.info().replace(BACKGROUND_COLOR, ""),
            )
            .unwrap();
        }
        let current = status(&config, home.path()).unwrap();
        assert!(current.decided && current.enabled && !current.partial);

        change(&config, home.path(), true, binary).unwrap();
        for action in &ACTIONS {
            let info = fs::read_to_string(action.path(&dir).join("Contents/Info.plist")).unwrap();
            assert_eq!(info, action.info());
            assert!(info.contains(BACKGROUND_COLOR));
        }
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn upgrade_refreshes_the_authorized_background_action() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        change(&config, home.path(), true, &env::current_exe().unwrap()).unwrap();

        let workflow = ACTIONS[0]
            .path(&services(home.path()))
            .join("Contents/document.wflow");
        let current = fs::read_to_string(&workflow).unwrap();
        assert!(current.contains("--extract-here --finder-panel"));
        fs::write(&workflow, current.replace(" --finder-panel", "")).unwrap();

        assert!(refresh(&config, home.path()).unwrap());
        assert_eq!(fs::read_to_string(workflow).unwrap(), current);
        assert!(!refresh(&config, home.path()).unwrap());
        assert!(status(&config, home.path()).unwrap().decided);
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn adds_localized_titles_to_existing_enabled_actions_without_renaming_them() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        let dir = services(home.path());
        let binary = env::current_exe().unwrap();

        change(&config, home.path(), true, &binary).unwrap();
        let decision = fs::read(config.join(DECISION_FILE)).unwrap();
        for action in &ACTIONS {
            fs::remove_dir_all(action.path(&dir).join("Contents/Resources")).unwrap();
        }
        assert!(refresh(&config, home.path()).unwrap());
        assert!(!refresh(&config, home.path()).unwrap());
        assert_eq!(fs::read(config.join(DECISION_FILE)).unwrap(), decision);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), ACTIONS.len());

        let mut strings_files = Vec::new();
        for action in &ACTIONS {
            let contents = action.path(&dir).join("Contents");
            assert_eq!(
                fs::read_to_string(contents.join("Info.plist")).unwrap(),
                action.info()
            );
            let resources = contents.join("Resources");
            let locales = fs::read_dir(&resources)
                .unwrap()
                .collect::<io::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(locales.len(), 19);
            strings_files.extend(
                locales
                    .into_iter()
                    .map(|locale| locale.path().join("ServicesMenu.strings")),
            );
            for (language, directory) in [("en", "en"), ("ja", "ja"), ("zh-TW", "zh-Hant")] {
                let file = resources.join(format!("{directory}.lproj/ServicesMenu.strings"));
                assert_eq!(
                    fs::read_to_string(file).unwrap(),
                    format!(
                        "{:?} = {:?};\n",
                        action.title,
                        localization::text_for(language, action.title)
                    )
                );
            }
        }
        let checked = std::process::Command::new("/usr/bin/plutil")
            .args(["-lint", "--"])
            .args(strings_files)
            .output()
            .unwrap();
        assert!(
            checked.status.success(),
            "{}",
            String::from_utf8_lossy(&checked.stdout)
        );
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn refreshing_declined_finder_actions_does_not_install_resources() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        change(&config, home.path(), false, &env::current_exe().unwrap()).unwrap();

        assert!(!refresh(&config, home.path()).unwrap());
        assert!(!services(home.path()).exists());
    }

    #[test]
    fn existing_finder_install_requires_consent_for_new_extract_actions() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        let dir = services(home.path());
        let binary = Path::new("/Applications/UniZip.app/Contents/MacOS/unizip");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join(DECISION_FILE), b"finder-actions-v2\n").unwrap();
        for action in [&LEGACY_EXTRACT, &ACTIONS[2], &ACTIONS[3]] {
            let contents = action.path(&dir).join("Contents");
            fs::create_dir_all(&contents).unwrap();
            fs::write(contents.join("Info.plist"), action.info()).unwrap();
            fs::write(
                contents.join("document.wflow"),
                action.workflow(binary.to_str().unwrap()),
            )
            .unwrap();
        }

        let current = status(&config, home.path()).unwrap();
        assert!(current.enabled && current.partial && !current.decided);
        assert!(keep_existing(&config, home.path()).unwrap().partial);
        assert!(LEGACY_EXTRACT.path(&dir).exists());
        assert!(!ACTIONS[0].path(&dir).exists());

        change(&config, home.path(), true, binary).unwrap();
        let enabled = status(&config, home.path()).unwrap();
        assert!(enabled.enabled && enabled.decided && !enabled.partial);
        assert!(!LEGACY_EXTRACT.path(&dir).exists());
        for action in &ACTIONS {
            assert!(action.owns(&action.path(&dir)).unwrap());
        }
    }

    #[test]
    fn registration_failure_restores_the_previous_actions() {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("settings");
        let dir = services(home.path());
        let binary = Path::new("/Applications/UniZip.app/Contents/MacOS/unizip");
        change(&config, home.path(), true, binary).unwrap();
        fs::remove_file(config.join(DECISION_FILE)).unwrap();
        fs::create_dir(config.join(DECISION_FILE)).unwrap();

        assert!(change(&config, home.path(), false, binary).is_err());
        assert!(
            ACTIONS
                .iter()
                .all(|action| action.owns(&action.path(&dir)).unwrap())
        );
        assert_eq!(fs::read_dir(dir).unwrap().count(), ACTIONS.len());
    }
}
