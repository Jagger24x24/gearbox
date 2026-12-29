//! Compile scripts of the game, unpacked into a folder, and say what doesn't work:
//! `check <folder> <script>...`

use std::collections::HashSet;

use gearbox_maniascript::Library;

fn main() -> anyhow::Result<()> {
    let mut arguments = std::env::args().skip(1);
    let folder = arguments.next().unwrap_or_default();
    let source =
        |name: &str| Ok(String::from_utf8_lossy(&std::fs::read(format!("{folder}/{name}"))?).into_owned());
    let library = Library::default();
    let mut seen = HashSet::new();
    for name in arguments {
        let module = library.read(&name, &source(&name)?, &source)?;
        module.visit(&mut |module| {
            if seen.insert(module.id) {
                for problem in module.problems() {
                    println!("{problem:#}");
                }
            }
        });
    }
    println!("{} scripts", seen.len());
    Ok(())
}
