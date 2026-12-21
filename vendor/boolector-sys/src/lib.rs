//! Low-level bindings for the [Boolector] SMT solver.
//!
//! Please see the Boolector [C API documentation] for function descriptions.
//!
//! [Boolector]: https://boolector.github.io/
//! [C API documentation]: https://boolector.github.io/docs/cboolector.html

#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

include!("../src-generated/bindings.rs");
include!("../src-generated/options.rs");

/// External Boolector builds do not export the Radius2 constant reader.
pub type ConstantReader = unsafe extern "C" fn(*mut Btor, *mut BoolectorNode) -> u64;
#[cfg(bundled_boolector)]
pub const CONSTANT_READER: Option<ConstantReader> = Some(boolector_get_const_u64);
#[cfg(not(bundled_boolector))]
pub const CONSTANT_READER: Option<ConstantReader> = None;
