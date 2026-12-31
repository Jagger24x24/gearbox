//! The words that the game shows for the texts in its scripts, from its translation into English.

use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use gearbox_packs::packs::PackSet;

const ARCHIVE: &str = "Translations.zip";
const FILES: [&str; 2] = ["core", "trackmania"];
/// How a file of gettext starts.
const MAGIC: u32 = 0x9504_12DE;

pub fn read(packs: &PackSet) -> Result<HashMap<String, String>> {
    let mut archive = packs.archive(ARCHIVE)?;
    let mut texts = HashMap::new();
    for name in FILES {
        let file = archive.read(&format!("Translations/en-US/{name}.en-US.mo"))?;
        texts.extend(parse(&file).with_context(|| format!("the translation {name}"))?);
    }
    Ok(texts)
}

/// Two tables with the places of the texts, in the same order.
fn parse(file: &[u8]) -> Result<HashMap<String, String>> {
    let number = |at: usize| -> Result<u32> {
        let bytes = file.get(at..at + 4).context("it is cut off")?;
        Ok(u32::from_le_bytes(bytes.try_into()?))
    };
    ensure!(number(0)? == MAGIC, "it is no translation");
    let [count, from, to] = [number(8)? as usize, number(12)? as usize, number(16)? as usize];
    let text = |table: usize, row: usize| -> Result<String> {
        let place = table + row * 8;
        let [length, start] = [number(place)? as usize, number(place + 4)? as usize];
        let bytes = file.get(start..).and_then(|rest| rest.get(..length)).context("it is cut off")?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    };
    let texts = (0..count).map(|row| Ok((text(from, row)?, text(to, row)?)));
    // The first one describes the file itself.
    Ok(texts
        .collect::<Result<Vec<_>>>()?
        .into_iter()
        .filter(|(from, to)| !from.is_empty() && !to.is_empty())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_translation_is_read() {
        let words = [MAGIC, 0, 1, 20, 28, 2, 36, 3, 38];
        let mut file: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        file.extend(b"HiHey");
        assert_eq!(parse(&file).unwrap()["Hi"], "Hey");
        assert!(parse(&file[..40]).is_err());
        assert!(parse(b"something else").is_err());
    }
}
