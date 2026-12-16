//! Version resources: none until a PE reader (Proton games' exes are PE
//! files, so this can be read on Linux too).

use crate::version::FileInfo;
use std::path::Path;

pub fn file_info(_path: &Path) -> Option<FileInfo> {
    None
}
