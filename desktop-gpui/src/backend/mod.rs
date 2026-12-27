//! Backend boundary for the GM6BG0Q control center.
//!
//! All process, parsing and write-state logic lives here. The GPUI layer only
//! reads [`Snapshot`] values, stages [`Action`] values and renders the state
//! machine. No UI test needs a display.

use std::sync::{Arc, atomic::AtomicBool};

pub mod cli_path;
pub mod command;
pub mod flow;
pub mod mock;
pub mod parser;
pub mod power;
pub mod process;

pub use command::{Action, Brightness, ChargeProfile, Mode, RgbColor};
pub use flow::{ControlCenter, WritePhase};
pub use mock::MockBackend;
pub use parser::Snapshot;
pub use power::{PowerReading, PowerSampler};
pub use process::{CliBackend, mock_enabled};

pub trait Backend: Send + Sync + 'static {
    fn read_snapshot(&self) -> Result<Snapshot, String>;
    fn apply(&self, action: &Action) -> Result<String, String>;
    fn apply_session(&self, action: &Action, _stop: &AtomicBool) -> Result<String, String> {
        self.apply(action)
    }
    fn cli_description(&self) -> String;
    fn is_mock(&self) -> bool {
        false
    }
}

impl<T: Backend + ?Sized> Backend for Arc<T> {
    fn read_snapshot(&self) -> Result<Snapshot, String> {
        (**self).read_snapshot()
    }

    fn apply(&self, action: &Action) -> Result<String, String> {
        (**self).apply(action)
    }

    fn apply_session(&self, action: &Action, stop: &AtomicBool) -> Result<String, String> {
        (**self).apply_session(action, stop)
    }
    fn cli_description(&self) -> String {
        (**self).cli_description()
    }

    fn is_mock(&self) -> bool {
        (**self).is_mock()
    }
}
