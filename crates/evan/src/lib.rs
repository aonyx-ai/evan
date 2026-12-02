#![cfg_attr(not(doctest), doc = include_str!("../README.md"))]

mod event;
pub mod memory;

pub use self::event::{Event, Kind, Payload};
