use super::check_entry_count;
use crate::{
    codec::Reader,
    model::{Entry, Kind, MAX_PREVIEW, Outcome, Problem, Result},
    seven::{Archive, Sink},
};

fn unavailable() -> Problem {
    Problem::new("preview", "请选择一个不超过 256 KiB 的普通文本文件。")
}

fn changed() -> Problem {
    Problem::new("changed", "归档条目已变化，请重新打开后再预览。")
}

struct TextPreview<'a> {
    entry: &'a Entry,
    bytes: Vec<u8>,
    started: bool,
    finished: bool,
}

impl<'a> TextPreview<'a> {
    fn new(entry: &'a Entry) -> Result<Self> {
        if entry.kind != Kind::File
            || entry.id >= crate::model::MAX_ENTRIES
            || entry.size.is_some_and(|size| size > MAX_PREVIEW as u64)
        {
            return Err(unavailable());
        }
        Ok(Self {
            entry,
            bytes: Vec::new(),
            started: false,
            finished: false,
        })
    }

    fn into_outcome(self) -> Result<Outcome> {
        if !self.finished {
            return Err(changed());
        }
        let (encoding, text) = decode(self.bytes)?;
        Ok(Outcome::Preview {
            path: self.entry.path.clone(),
            text,
            encoding: encoding.into(),
        })
    }
}

impl Sink for TextPreview<'_> {
    fn begin(&mut self, id: u32) -> Result<()> {
        if self.started || id as usize != self.entry.id {
            return Err(changed());
        }
        self.started = true;
        Ok(())
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        if !self.started || self.finished {
            return Err(changed());
        }
        if bytes.len() > MAX_PREVIEW - self.bytes.len() {
            return Err(unavailable());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn end(&mut self, id: u32) -> Result<()> {
        if !self.started
            || self.finished
            || id as usize != self.entry.id
            || self
                .entry
                .size
                .is_some_and(|size| size != self.bytes.len() as u64)
        {
            return Err(changed());
        }
        self.finished = true;
        Ok(())
    }
}

fn decode(bytes: Vec<u8>) -> Result<(&'static str, String)> {
    fn binary() -> Problem {
        Problem::new(
            "preview_encoding",
            "此文件无法作为文本预览。支持 UTF-8 和带 BOM 的 UTF-16。",
        )
    }
    let (encoding, text) = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes[0] == 0xff;
        let (chunks, extra) = bytes[2..].as_chunks::<2>();
        if !extra.is_empty() {
            return Err(binary());
        }
        let units: Vec<_> = chunks
            .iter()
            .copied()
            .map(|pair| {
                if little {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        (
            if little { "UTF-16 LE" } else { "UTF-16 BE" },
            String::from_utf16(&units).map_err(|_| binary())?,
        )
    } else {
        let mut text = String::from_utf8(bytes).map_err(|_| binary())?;
        if text.starts_with('\u{feff}') {
            text.drain(..3);
        }
        ("UTF-8", text)
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    {
        return Err(binary());
    }
    Ok((encoding, text))
}

pub(super) fn libarchive(reader: &mut Reader<'_>, expected: &Entry) -> Result<Outcome> {
    let mut preview = TextPreview::new(expected)?;
    let mut id = 0;
    while let Some(entry) = reader.next(id)? {
        check_entry_count(id)?;
        if id == expected.id {
            if &entry != expected {
                return Err(changed());
            }
            preview.begin(id as u32)?;
            let mut buffer = [0; 16 * 1024];
            loop {
                let count = reader.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                preview.write(&buffer[..count])?;
            }
            preview.end(id as u32)?;
            return preview.into_outcome();
        }
        reader.skip()?;
        id += 1;
    }
    Err(changed())
}

pub(super) fn seven(archive: &Archive<'_>, expected: &Entry) -> Result<Outcome> {
    let mut preview = TextPreview::new(expected)?;
    if archive.entries()?.get(expected.id) != Some(expected) {
        return Err(changed());
    }
    archive.extract(&[expected.id as u32], &mut preview)?;
    preview.into_outcome()
}
