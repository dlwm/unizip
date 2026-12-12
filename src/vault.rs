use crate::model::{self, Problem, WorkerError};
use serde::{Deserialize, Serialize};
use std::{fs, io::BufReader, path::Path};

#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    pub id: String,
    pub label: String,
}

pub const SERVICE: &str = "app.unizip.desktop";
pub const INDEX_FILE: &str = "vault-index.json";

type Response<T> = std::result::Result<T, WorkerError>;

fn issue(code: &'static str, message: impl Into<String>) -> WorkerError {
    Problem::new(code, message).into()
}

pub fn read_index(path: &Path) -> Response<Vec<Credential>> {
    let entries = match fs::File::open(path) {
        Ok(file) => serde_json::from_reader::<_, Vec<Credential>>(BufReader::new(file))
            .map_err(|_| issue("vault", "无法读取密码字典索引。"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(issue("vault", e.to_string())),
    };
    if entries.len() > model::MAX_PASSWORDS
        || entries
            .iter()
            .any(|e| uuid::Uuid::parse_str(&e.id).is_err())
    {
        return Err(issue("vault", "密码字典索引已损坏。"));
    }
    Ok(entries)
}

#[cfg(any(windows, target_os = "macos"))]
pub fn system_entry(id: &str) -> Response<keyring::Entry> {
    keyring::Entry::new(SERVICE, id).map_err(|e| issue("vault", e.to_string()))
}

#[cfg(any(windows, target_os = "macos"))]
pub fn read_secret(id: &str) -> Response<String> {
    system_entry(id)?
        .get_password()
        .map_err(|e| issue("vault", e.to_string()))
}
