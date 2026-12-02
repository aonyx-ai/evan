#![cfg_attr(not(doctest), doc = include_str!("../README.md"))]

mod event;

pub use self::event::{Event, Kind, Payload};
