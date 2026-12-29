use gearbox_platform::fs;
use std::path::{Path, PathBuf};

pub fn map_stem(path: &Path) -> Option<String> {
    file_stem(path, ".map.gbx")
}

/// The name of a file without its ending, if it has that one.
pub fn file_stem(path: &Path, ending: &str) -> Option<String> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let n = name.len().checked_sub(ending.len())?;
    (name.is_char_boundary(n) && name[n..].eq_ignore_ascii_case(ending)).then(|| name[..n].to_string())
}

/// Add the maps under `dir`, at most `depth` folders down.
pub fn collect_maps(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    collect_files(dir, depth, &|path| map_stem(path).is_some(), out);
}

/// Add the wanted files under `dir`, at most `depth` folders down.
pub fn collect_files(dir: &Path, depth: u32, wanted: &impl Fn(&Path) -> bool, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if fs::is_dir(&path) && depth > 0 {
            collect_files(&path, depth - 1, wanted, out);
        } else if wanted(&path) {
            out.push(path);
        }
    }
}
