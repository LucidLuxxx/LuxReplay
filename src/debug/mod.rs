//! The debug terminal: a look under the hood while LuxReplay records.
//!
//! It is a separate process (`LuxReplay.exe --debug`) with a console window. The recorder does
//! nothing for it until it opens: the terminal then asks the recorder to connect to its pipe, and
//! from that moment the recorder reports once a second. When the terminal goes away the pipe breaks
//! and the recorder stops reporting. Whether the terminal also logs what it shows to a file is its own
//! business. What Windows can tell about the recorder from outside (CPU, GPU and memory use) is
//! measured by the terminal itself.

mod charts;
pub mod checks;
pub mod link;
pub mod meter;
pub mod report;
pub mod terminal;
