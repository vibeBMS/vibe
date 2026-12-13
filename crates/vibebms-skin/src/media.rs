//! What a skin's media files are, by their names.

use std::path::Path;

/// Video file extensions (charts' `#BMP`, LR2 skin `#IMAGE`).
pub const VIDEO_EXTS: &[&str] = &[
    "mpg", "mpeg", "m1v", "m2v", "avi", "wmv", "mp4", "m4v", "mkv", "webm", "mov", "flv", "ogv",
];

pub fn is_video(p: &Path) -> bool {
    VIDEO_EXTS.contains(&crate::fs::ext_lower(p).as_str())
}
