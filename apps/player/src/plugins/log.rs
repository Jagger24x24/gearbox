//! What plugins say, for the log window.

use std::collections::VecDeque;

const LONGEST: usize = 1000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Trace,
    Info,
    Warning,
    Error,
}

pub struct Line {
    pub time: String,
    pub level: Level,
    pub plugin: String,
    pub text: String,
}

#[derive(Default)]
pub struct Log {
    pub lines: VecDeque<Line>,
}

impl Log {
    pub fn add(&mut self, level: Level, plugin: &str, text: &str) {
        gearbox_platform::log!("[{plugin}] {text}");
        if self.lines.len() == LONGEST {
            self.lines.pop_front();
        }
        let time = super::formats::date("%H:%M:%S", -1, false).unwrap_or_default();
        self.lines.push_back(Line { time, level, plugin: plugin.into(), text: text.into() });
    }

    pub fn error(&mut self, plugin: &str, text: &str) {
        self.add(Level::Error, plugin, text);
    }
}
