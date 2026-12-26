mod batch;
mod poller;
pub mod pool;
mod scanner;
pub(crate) mod tap;
pub mod types;
mod write;

pub use poller::poll_device;
pub use pool::ModbusPool;
pub use scanner::{reference_base, scan_registers};
pub use write::write_tag;

#[cfg(test)]
mod tests;
