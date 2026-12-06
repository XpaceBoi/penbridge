pub mod portal;
pub mod randr;

use std::fs;
use std::path::Path;

/// Returns `true` if a `vkms` virtual DRM connector is present in `/sys/class/drm`.
pub fn has_vkms_connector() -> bool {
    let Ok(entries) = fs::read_dir(Path::new("/sys/class/drm")) else {
        return false;
    };
    entries.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .contains("Virtual")
    })
}
