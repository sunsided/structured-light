//! 3D reconstruction with a monitor as a programmable area light and a webcam as the sensor.
//!
//! ```mermaid
//! flowchart LR
//!     P[pattern] --> C[capture]
//!     S[synth] --> C
//!     C --> M[photometric]
//!     L[light] --> M
//!     M <--> I[integrate]
//!     M --> E[export]
//!     M --> U[ui]
//! ```

pub mod calibrate;
pub mod capture;
pub mod error;
pub mod export;
pub mod geometry;
pub mod integrate;
pub mod light;
pub mod num;
pub mod parallel;
pub mod pattern;
pub mod photometric;
pub mod project;
pub mod radiometry;
pub mod raster;
pub mod synth;
pub mod ui;
