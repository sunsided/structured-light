//! Collects log messages and shows them in a drawer.

use std::{
    collections::VecDeque,
    sync::{Mutex, MutexGuard, PoisonError},
};

use eframe::egui::{RichText, ScrollArea, Ui};
use log::{Level, LevelFilter, Log, Metadata, Record};

use super::theme;

/// Number of messages kept.
const CAPACITY: usize = 500;

/// The process-wide message store.
static STORE: Store = Store {
    lines: Mutex::new(VecDeque::new()),
};

/// Keeps the latest messages in memory.
struct Store {
    /// Severity and text, oldest first.
    lines: Mutex<VecDeque<(Level, String)>>,
}

impl Store {
    /// Locks the messages; a panic elsewhere cannot leave them inconsistent.
    fn lock(&self) -> MutexGuard<'_, VecDeque<(Level, String)>> {
        self.lines.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Log for Store {
    /// Accepts everything from this crate, but only problems from its dependencies.
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.target().starts_with("structured_light") || metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            let mut lines = self.lock();
            if lines.len() == CAPACITY {
                lines.pop_front();
            }
            lines.push_back((record.level(), record.args().to_string()));
        }
    }

    fn flush(&self) {}
}

/// Routes the `log` macros into the drawer. Does nothing if a logger is already installed.
pub fn install() {
    if log::set_logger(&STORE).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}

/// Draws the collected messages, newest at the bottom.
pub fn show(ui: &mut Ui) {
    let lines = STORE.lock();
    if lines.is_empty() {
        ui.label(RichText::new("Nothing logged yet.").color(theme::MUTED));
        return;
    }

    ScrollArea::vertical()
        .auto_shrink(false)
        .stick_to_bottom(true)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (level, text) in &*lines {
                let colour = match level {
                    Level::Error => theme::ERROR,
                    Level::Warn => theme::WARNING,
                    Level::Info | Level::Debug | Level::Trace => theme::MUTED,
                };
                ui.label(RichText::new(text).monospace().size(12.0).color(colour));
            }
        });
}
