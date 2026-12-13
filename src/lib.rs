#![forbid(unsafe_code)]

pub mod core;

#[cfg(feature = "python")]
mod py_api;

#[cfg(feature = "python")]
use pyo3::prelude::*;

#[cfg(feature = "python")]
#[pymodule]
fn _core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    py_api::register_module(m)
}
