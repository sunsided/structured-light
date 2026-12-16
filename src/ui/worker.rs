//! Runs one piece of work on a background thread.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
    thread,
};

use eframe::egui::Context;

use crate::{
    error::{Error, Result},
    num::single,
};

/// Connection of a running job back to the UI.
#[derive(Clone)]
pub struct Handle {
    /// Set once the user wants the job to stop.
    pub cancel: Arc<AtomicBool>,
    /// Completed share from 0 to 1, as the bits of an `f32`.
    progress: Arc<AtomicU32>,
    /// Woken up whenever there is something new to show.
    context: Context,
}

impl Handle {
    /// Publishes the completed share, from 0 to 1.
    pub fn report(&self, share: f64) {
        self.progress
            .store(single(share).to_bits(), Ordering::Relaxed);
        self.context.request_repaint();
    }

    /// The UI context, for uploading textures.
    #[must_use]
    pub fn context(&self) -> &Context {
        &self.context
    }
}

/// Work in progress that will yield a `T`. Dropping it cancels the work.
pub struct Job<T> {
    /// What is being done, shown to the user.
    pub title: &'static str,
    /// Shared with the worker thread.
    handle: Handle,
    /// Delivers the outcome once.
    outcome: Receiver<Result<T>>,
}

impl<T: Send + 'static> Job<T> {
    /// Starts `work` on a new thread.
    pub fn spawn(
        context: &Context,
        title: &'static str,
        work: impl FnOnce(&Handle) -> Result<T> + Send + 'static,
    ) -> Self {
        let handle = Handle {
            cancel: Arc::default(),
            progress: Arc::default(),
            context: context.clone(),
        };
        let (sender, outcome) = channel();
        let remote = handle.clone();

        thread::spawn(move || {
            let result = work(&remote);
            // The receiver is gone if the user moved on, in which case nobody needs the result.
            let _ = sender.send(result);
            remote.context.request_repaint();
        });

        Self {
            title,
            handle,
            outcome,
        }
    }
}

impl<T> Job<T> {
    /// Completed share from 0 to 1.
    #[must_use]
    pub fn progress(&self) -> f32 {
        f32::from_bits(self.handle.progress.load(Ordering::Relaxed))
    }

    /// Asks the work to stop; it ends with [`Error::Cancelled`] at its next checkpoint.
    pub fn cancel(&self) {
        self.handle.cancel.store(true, Ordering::Relaxed);
    }

    /// The flag that stops the work, for use outside the UI thread.
    #[must_use]
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.handle.cancel)
    }

    /// Returns the outcome once it is available.
    ///
    /// A worker that panicked yields an error instead of leaving the UI waiting forever.
    #[must_use]
    pub fn poll(&self) -> Option<Result<T>> {
        match self.outcome.try_recv() {
            Ok(outcome) => Some(outcome),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(Error::Unsolvable(
                "the background work stopped unexpectedly; see the terminal for details".to_owned(),
            ))),
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}
