//! The domain model: plain data with the rules that belong to it. No I/O, no clocks, no
//! threads; everything else in Hefest is built on these types.

pub mod agent;
pub mod assist;
pub mod diagnostic;
pub mod each;
pub mod files;
pub mod find;
pub mod geometry;
pub mod git;
pub mod glance;
pub mod input;
pub mod key;
pub mod layout;
pub mod note;
pub mod offer;
pub mod preview;
pub mod task;
pub mod ticket;
