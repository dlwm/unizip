use super::{Activity, Cancellation, PathBuf, Result, extract, visible};
use crate::{localization, model, model::Problem, vault};
use std::sync::mpsc::{self, Sender, SyncSender};
use zeroize::Zeroizing;

type Passwords = Zeroizing<Vec<String>>;

pub(super) enum PanelEvent {
    Work(Activity),
    Password {
        name: String,
        retry: bool,
        reply: SyncSender<Option<Passwords>>,
    },
    #[cfg(target_os = "macos")]
    Completed(Result<()>),
}

pub(super) fn interactive_extract(
    paths: Vec<PathBuf>,
    task: Cancellation,
    send: &Sender<PanelEvent>,
) -> Result<()> {
    extract(
        paths,
        task,
        |update| {
            let _ = send.send(PanelEvent::Work(update));
        },
        |name, retry| {
            let (reply, answer) = mpsc::sync_channel(0);
            send.send(PanelEvent::Password {
                name: name.into(),
                retry,
                reply,
            })
            .ok()?;
            answer.recv().ok().flatten()
        },
    )
}

pub(super) fn answer(
    cancel: &Cancellation,
    reply: SyncSender<Option<Passwords>>,
    prompt: impl FnOnce() -> Option<Passwords>,
) {
    let passwords = (!cancel.is_cancelled()).then(prompt).flatten();
    if passwords.is_none() {
        cancel.cancel();
    }
    let _ = reply.send(passwords);
}

pub(super) fn prompt(
    name: &str,
    retry: bool,
    mut display: impl FnMut(&str, &str, &[String]) -> Option<(usize, Zeroizing<String>)>,
) -> Option<Passwords> {
    let index = dirs::data_dir()
        .ok_or_else(|| Problem::new("vault", "找不到应用数据目录。").into())
        .and_then(|dir| vault::read_index(&dir.join(vault::SERVICE).join(vault::INDEX_FILE)));
    let (entries, detail) = match index {
        Ok(entries) => (entries, name.to_owned()),
        Err(error) => (
            Vec::new(),
            format!(
                "{name}\n{}",
                visible(localization::text(&error.message), 160)
            ),
        ),
    };
    let mut choices = vec![localization::text("手动输入密码").to_owned()];
    if !entries.is_empty() {
        choices.push(localization::text("密码字典 · 尝试全部").into());
        for entry in &entries {
            let label = visible(&entry.label, 80);
            let mut title = label.clone();
            let mut number = 2;
            while choices.contains(&title) {
                title = format!("{label} ({number})");
                number += 1;
            }
            choices.push(title);
        }
    }
    let mut message = localization::text(if retry {
        "密码有误，请重试"
    } else {
        "此压缩包需要密码"
    })
    .to_owned();
    loop {
        let (choice, manual) = display(&message, &detail, &choices)?;
        match selected_passwords(choice, manual, &entries, vault::read_secret) {
            Ok(passwords) => return Some(passwords),
            Err(error) => message = localization::text(&error.message).to_owned(),
        }
    }
}

fn selected_passwords(
    choice: usize,
    mut manual: Zeroizing<String>,
    entries: &[vault::Credential],
    mut read: impl FnMut(&str) -> std::result::Result<String, model::WorkerError>,
) -> model::Result<Passwords> {
    let mut passwords = Passwords::default();
    if choice == 0 {
        passwords.push(std::mem::take(&mut *manual));
    } else {
        let selected = if choice == 1 {
            entries
        } else {
            entries.get(choice - 2..choice - 1).unwrap_or_default()
        };
        let mut invalid = None;
        for entry in selected {
            let Ok(mut password) = read(&entry.id).map(Zeroizing::new) else {
                continue;
            };
            if let Err(error) = model::validate_passwords(std::slice::from_ref(&*password)) {
                invalid = Some(error);
            } else if !passwords.contains(&password) {
                passwords.push(std::mem::take(&mut *password));
            }
        }
        if passwords.is_empty() {
            return Err(
                invalid.unwrap_or_else(|| Problem::new("vault", "无法读取所选密码。可手动输入。"))
            );
        }
    }
    model::validate_passwords(&passwords)?;
    Ok(passwords)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_password_choices_read_only_requested_credentials() {
        let entries = ["unavailable", "first", "second", "duplicate", "invalid"].map(|id| {
            vault::Credential {
                id: id.to_owned(),
                label: id.to_owned(),
            }
        });
        let mut attempts = Vec::new();
        let mut get = |id: &str| {
            attempts.push(id.to_owned());
            match id {
                "first" | "duplicate" => Ok("pass-one".to_owned()),
                "second" => Ok("pass-two".to_owned()),
                "invalid" => Ok(String::new()),
                _ => Err(Problem::new("vault", "Unavailable fixture").into()),
            }
        };
        let password = |text: &str| Zeroizing::new(text.to_owned());

        let direct = selected_passwords(0, password("manual"), &entries, &mut get).unwrap();
        assert_eq!(*direct, ["manual"]);

        let specific = selected_passwords(4, password("ignored"), &entries, &mut get).unwrap();
        assert_eq!(*specific, ["pass-two"]);

        let all = selected_passwords(1, password("ignored"), &entries, &mut get).unwrap();
        assert_eq!(*all, ["pass-one", "pass-two"]);
        assert_eq!(
            selected_passwords(6, password(""), &entries, &mut get)
                .unwrap_err()
                .code,
            "password"
        );
        assert_eq!(
            attempts,
            [
                "second",
                "unavailable",
                "first",
                "second",
                "duplicate",
                "invalid",
                "invalid"
            ]
        );
    }
}
