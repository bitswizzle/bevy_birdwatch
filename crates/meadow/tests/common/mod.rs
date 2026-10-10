//! Helpers the test files share.

use bevy_birdwatch::{DriveError, Driver};

/// Steps until a shot shows anything at all, and returns that shot's pixels. Bevy loads
/// shaders in the background, in wall time, so the first frames draw nothing until they
/// arrive, which takes more steps on a slow machine, such as a CI runner rendering on the
/// CPU. A frame that draws nothing is all zeros, since even the clear colour is opaque.
pub fn step_until_drawn(bw: &mut Driver) -> Result<Vec<u8>, DriveError> {
    const LIMIT: u32 = 600;
    for _ in 0..LIMIT {
        let shot = bw.shot()?.data.unwrap_or_default();
        if shot.iter().any(|&byte| byte != 0) { return Ok(shot); }
        bw.step(1)?;
    }
    Err(DriveError::NeverHeld { max_frames: LIMIT })
}
