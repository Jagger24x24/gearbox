//! Compiles the plugins in the folder `GEARBOX_PLUGINS`, each in a folder of its own.

use std::path::Path;

use gearbox_script::{compile, preprocess};

fn sources(folder: &Path, files: &mut Vec<(String, String)>) {
    let defines = ["TMNEXT", "SIG_REGULAR"].map(str::to_owned).into();
    let mut entries: Vec<_> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "as") {
            let source = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            files.push((name, preprocess(&source, &defines).unwrap()));
        }
    }
}

#[test]
#[ignore = "needs unpacked plugins"]
fn plugins_compile() {
    let folder = std::env::var("GEARBOX_PLUGINS").expect("GEARBOX_PLUGINS");
    let mut failures = 0;
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let mut files = Vec::new();
        sources(&path, &mut files);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        match compile(&files) {
            Ok(_) => println!("{name}: ok, {} files", files.len()),
            Err(error) => {
                failures += 1;
                println!("{name}: {error:#}");
            }
        }
    }
    println!("{failures} failed");
}
