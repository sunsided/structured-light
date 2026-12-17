//! Hands patterns from a measuring thread to whoever draws them.
//!
//! The measuring side calls [`Display::show`] and blocks until the drawing side has confirmed the
//! pattern with [`Display::confirm`].

use std::{
    sync::{
        Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{
    error::{Error, Result},
    pattern::{Grid, Pattern},
};

/// Longest wait for a pattern to appear, including opening the window.
const TIMEOUT: Duration = Duration::from_secs(5);

/// What is wanted and what has been drawn.
#[derive(Default)]
struct State {
    /// The requested pattern.
    pattern: Option<Pattern>,
    /// Increases with every request, so that a repeated pattern is confirmed anew.
    request: u64,
    /// Latest confirmed request and the moment it was drawn.
    confirmed: Option<(u64, Instant)>,
    /// Size of the window in physical pixels when it was last drawn.
    surface: (usize, usize),
    /// Text shown below [`Pattern::Board`].
    caption: String,
}

/// The meeting point of measuring and drawing.
pub struct Display {
    /// Division of the screen that [`Pattern::Cell`] refers to.
    grid: Grid,
    /// Native resolution of the monitor, which the window must cover exactly; `None` accepts
    /// any size, for patterns whose pixels do not matter.
    native: Option<(usize, usize)>,
    /// The requested and confirmed patterns.
    state: Mutex<State>,
    /// Signalled when a pattern is confirmed.
    changed: Condvar,
    /// Asks the drawing side to draw.
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Display {
    /// Creates a display for a monitor of the given native resolution.
    ///
    /// `wake` is called whenever there is something new to draw.
    pub fn new(
        native: Option<(usize, usize)>,
        grid: Grid,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self {
            grid,
            native,
            state: Mutex::default(),
            changed: Condvar::new(),
            wake: Box::new(wake),
        }
    }

    /// Locks the state; a panic elsewhere cannot leave it inconsistent.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shows a pattern and returns the moment it was drawn.
    ///
    /// The light changes some time later, because the desktop and the panel add a delay.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Monitor`] if the pattern is not drawn in time or the window does not cover
    /// the monitor, and [`Error::Cancelled`] once `cancel` is set.
    pub fn show(&self, pattern: Pattern, cancel: &AtomicBool) -> Result<Instant> {
        /// How often `cancel` is checked.
        const PATIENCE: Duration = Duration::from_millis(50);

        let request = {
            let mut state = self.lock();
            state.pattern = Some(pattern);
            state.request += 1;
            state.request
        };
        (self.wake)();

        let deadline = Instant::now() + TIMEOUT;
        let mut state = self.lock();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if let Some((confirmed, at)) = state.confirmed
                && confirmed == request
            {
                return Ok(at);
            }
            if Instant::now() > deadline {
                return Err(self.explain(state.surface));
            }

            state = self
                .changed
                .wait_timeout(state, PATIENCE)
                .map_or_else(|poisoned| poisoned.into_inner().0, |(state, _)| state);
        }
    }

    /// Describes why a pattern was not confirmed.
    fn explain(&self, surface: (usize, usize)) -> Error {
        let (width, height) = self.native.unwrap_or_default();

        Error::Monitor(match surface {
            (0, 0) => "the pattern window did not open".to_owned(),
            (actual_width, actual_height) => format!(
                "the pattern window has {actual_width}x{actual_height} pixels instead of \
                 {width}x{height}; set the display scale to 100 % and the native resolution"
            ),
        })
    }

    /// Division of the screen into cells.
    #[must_use]
    pub fn grid(&self) -> Grid {
        self.grid
    }

    /// Replaces the text below the board and has it drawn.
    pub fn set_caption(&self, caption: &str) {
        caption.clone_into(&mut self.lock().caption);
        (self.wake)();
    }

    /// The text below the board.
    #[must_use]
    pub fn caption(&self) -> String {
        self.lock().caption.clone()
    }

    /// The pattern to draw and its request number.
    #[must_use]
    pub fn wanted(&self) -> (Option<Pattern>, u64) {
        let state = self.lock();
        (state.pattern, state.request)
    }

    /// Reports that the pattern of `request` was drawn into a window of the given physical size.
    ///
    /// It only counts if the window covers the monitor pixel by pixel.
    pub fn confirm(&self, request: u64, surface: (usize, usize)) {
        let mut state = self.lock();
        state.surface = surface;

        let is_new = state.confirmed.is_none_or(|(known, _)| known < request);
        if self.native.is_none_or(|native| native == surface) && is_new {
            state.confirmed = Some((request, Instant::now()));
            self.changed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    /// A pattern counts only once the window has the native size.
    #[test]
    fn confirms_native_size_only() {
        let display = Arc::new(Display::new(Some((20, 10)), Grid::DEFAULT, || {}));
        let drawing = Arc::clone(&display);
        let drawer = std::thread::spawn(move || {
            while drawing.wanted().1 == 0 {
                std::thread::yield_now();
            }
            let (pattern, request) = drawing.wanted();
            drawing.confirm(request, (10, 5));
            assert!(drawing.lock().confirmed.is_none());
            drawing.confirm(request, (20, 10));
            pattern
        });

        let shown = display.show(Pattern::White, &AtomicBool::new(false));
        assert!(shown.is_ok());
        assert_eq!(drawer.join().expect("no panic"), Some(Pattern::White));
    }

    /// Waiting ends when the user cancels.
    #[test]
    fn show_can_be_cancelled() {
        let display = Display::new(Some((1, 1)), Grid::DEFAULT, || {});

        assert!(matches!(
            display.show(Pattern::Black, &AtomicBool::new(true)),
            Err(Error::Cancelled)
        ));
    }
}
