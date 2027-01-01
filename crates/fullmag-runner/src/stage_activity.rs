//! Low-rate diagnostics for the CLI heartbeat, independent of solver steps.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

#[derive(Default, Clone, Copy)]
struct State {
    runner: &'static str,
    writer: &'static str,
}

/// One short-lived observer per scripted stage. Never used for solver control.
#[derive(Clone, Default)]
pub struct StageActivity(Arc<Mutex<State>>);

thread_local! {
    // Only the synchronous pipeline constructor reads this binding. Workers
    // receive their own clone with the existing pipeline diagnostics.
    static OBSERVER: RefCell<Option<StageActivity>> = const { RefCell::new(None) };
}

impl StageActivity {
    /// Bind the observer on the calling thread, including nested execution.
    pub fn observe<R>(&self, run: impl FnOnce() -> R) -> R {
        struct Restore(Option<StageActivity>);
        impl Drop for Restore {
            fn drop(&mut self) {
                OBSERVER.set(self.0.take());
            }
        }
        let _restore = Restore(OBSERVER.replace(Some(self.clone())));
        self.runner("preparing stage");
        let result = run();
        self.runner("runner returned");
        result
    }

    pub(crate) fn current() -> Option<Self> {
        OBSERVER.with_borrow(Clone::clone)
    }

    pub(crate) fn runner(&self, phase: &'static str) {
        if let Ok(mut state) = self.0.lock() {
            state.runner = phase;
        }
    }

    pub(crate) fn writer(&self, phase: &'static str) {
        if let Ok(mut state) = self.0.lock() {
            state.writer = phase;
        }
    }

    /// The empty string preserves the output of unobserved stages.
    pub fn description(&self) -> String {
        let Ok(state) = self.0.try_lock().map(|state| *state) else {
            return String::new();
        };
        match (state.runner, state.writer) {
            ("", "") => String::new(),
            (runner, "") => format!("  runner=[{runner}]"),
            (runner, writer) => format!("  runner=[{runner}] writer=[{writer}]"),
        }
    }
}
