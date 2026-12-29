//! Web requests of plugins, each on a thread of its own and only to sites that share tracks and skins.

use gearbox_platform::fs;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
pub use gearbox_platform::sites::encode;
use gearbox_platform::{internet, sites};

const MOST_REQUESTS: usize = 32;

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// What came back.
#[derive(Clone, Default)]
pub struct Answer {
    /// The status of the answer, or 0 without one.
    pub code: u16,
    pub data: Arc<Vec<u8>>,
    pub error: String,
}

/// A request of a script, which is filled in before it starts.
#[derive(Default)]
pub struct Request {
    pub url: RefCell<String>,
    /// Openplanet's number for the kind of request, where 0 only asks for something.
    pub method: RefCell<i32>,
    answer: RefCell<Option<Arc<Mutex<Option<Answer>>>>>,
}

impl Request {
    pub fn to(url: &str) -> Self {
        Self { url: RefCell::new(url.to_owned()), ..Self::default() }
    }

    /// Ask for the address, and keep what comes in a new file if one is given.
    pub fn start(&self, file: Option<PathBuf>) {
        let slot = Arc::new(Mutex::new(None));
        *self.answer.borrow_mut() = Some(slot.clone());
        let answer_now = |error: String| {
            *slot.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Answer { error, ..Answer::default() });
        };
        let url = self.url.borrow().clone();
        if *self.method.borrow() != 0 {
            return answer_now("plugins can only read from the web in Gearbox".into());
        }
        if !sites::is_allowed(&url) {
            return answer_now(format!("plugins can't reach {url} from Gearbox"));
        }
        if RUNNING.fetch_add(1, Ordering::Relaxed) >= MOST_REQUESTS {
            RUNNING.fetch_sub(1, Ordering::Relaxed);
            return answer_now("too many requests at once".into());
        }
        internet::ask(url, move |result| {
            let kept = result.map_err(anyhow::Error::msg).and_then(|(code, data)| keep(code, data, file));
            let answer =
                kept.unwrap_or_else(|error| Answer { error: format!("{error:#}"), ..Answer::default() });
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
            RUNNING.fetch_sub(1, Ordering::Relaxed);
        });
    }

    pub fn is_running(&self) -> bool {
        self.answer.borrow().is_some() && self.answer().is_none()
    }

    pub fn answer(&self) -> Option<Answer> {
        let answer = self.answer.borrow();
        answer.as_ref()?.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Keep an answer in a new file if one is given.
fn keep(code: u16, data: Vec<u8>, file: Option<PathBuf>) -> Result<Answer> {
    if let Some(file) = file {
        ensure!(code == 200, "the site answered {code}");
        // Never replaces a file that is there already.
        if fs::metadata(&file).is_err() {
            fs::create_dir_all(file.parent().context("no folder")?)?;
            fs::write(&file, &data)?;
        }
    }
    Ok(Answer { code, data: data.into(), error: String::new() })
}

/// Show a page in the user's browser.
pub fn browse(url: &str) -> Result<()> {
    ensure!(url.starts_with("https://"), "{url} isn't a safe address");
    #[cfg(target_arch = "wasm32")]
    gearbox_platform::page::send("browse", &[("address", url.into())]);
    #[cfg(not(target_arch = "wasm32"))]
    open(url.as_ref())?;
    Ok(())
}

/// Put a text where the user can paste it from.
pub fn copy(text: &str) -> Result<()> {
    #[cfg(target_arch = "wasm32")]
    gearbox_platform::page::send("copy", &[("text", text.into())]);
    #[cfg(not(target_arch = "wasm32"))]
    copy_with_a_program(text)?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn copy_with_a_program(text: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    const PROGRAMS: [(&str, &[&str]); 5] = [
        ("wl-copy", &[]),
        ("xclip", &["-selection", "clipboard"]),
        ("xsel", &["--clipboard", "--input"]),
        ("pbcopy", &[]),
        ("clip", &[]),
    ];
    for (program, arguments) in PROGRAMS {
        let started =
            Command::new(program).args(arguments).stdin(Stdio::piped()).stderr(Stdio::null()).spawn();
        let Ok(mut program) = started else { continue };
        program.stdin.take().context("the program takes no text")?.write_all(text.as_bytes())?;
        if program.wait()?.success() {
            return Ok(());
        }
    }
    anyhow::bail!("no program on this system copies texts")
}

/// Show a folder in the user's file browser.
pub fn show_folder(folder: &Path) -> Result<()> {
    ensure!(fs::is_dir(folder), "there is no folder {}", folder.display());
    #[cfg(target_arch = "wasm32")]
    ensure!(folder.as_os_str().is_empty(), "browsers can't show folders");
    #[cfg(not(target_arch = "wasm32"))]
    open(folder.as_os_str())?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
/// Let the system choose the program that shows something.
fn open(what: &std::ffi::OsStr) -> Result<()> {
    let (program, before): (&str, &[&str]) = match std::env::consts::OS {
        "windows" => ("rundll32", &["url.dll,FileProtocolHandler"]),
        "macos" => ("open", &[]),
        _ => ("xdg-open", &[]),
    };
    let mut browser = std::process::Command::new(program).args(before).arg(what).spawn()?;
    // Waiting for it lets the system forget it.
    std::thread::spawn(move || browser.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_request_ends_with_a_reason() {
        let request = Request::to("https://example.com/");
        assert!(request.answer().is_none());
        request.start(None);
        let answer = request.answer().unwrap();
        assert!(answer.code == 0 && answer.error.contains("example.com"));
    }
}
