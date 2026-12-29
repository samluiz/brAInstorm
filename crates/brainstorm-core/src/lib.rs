//! Pure logic of the engine: no PipeWire, no I/O and no clock of its own.
mod detector;
mod machine;
mod types;
pub use detector::*;
pub use machine::*;
pub use types::*;
