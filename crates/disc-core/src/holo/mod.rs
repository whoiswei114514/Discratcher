//! Experimental: colour and view-dependent images from the spectrum of each sync
//! frame's marks.

pub mod efm;
pub mod efm_plus;
#[rustfmt::skip]
pub mod efm_plus_tables;
pub mod frame;
pub mod optics;
pub mod codebook;
pub mod cd_codebook;
pub mod swatch;
pub mod design;
pub mod scene;
pub mod testscene;
pub mod testchart;
pub mod model3d;
pub mod lightfield;
pub mod ink;
pub mod turntable;
pub mod flat;
pub mod data_area;
pub mod project;
pub mod community;
#[cfg(test)]
mod color_study;
#[cfg(test)]
mod colour_bench;
