//! CLI path selection, kept separate so precedence is unit tested without a
//! process or a display.

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
};

pub const DEFAULT_CLI: &str = "/usr/bin/gm6bg0q";

/// Resolve the CLI in the documented order:
/// 1. `GM6BG0Q_CLI` when non-empty.
/// 2. A sibling `gm6bg0q` next to the currently running GPUI executable.
/// 3. `/usr/bin/gm6bg0q`.
pub fn resolve_cli_path() -> PathBuf {
    resolve_cli_path_with(
        env::var_os("GM6BG0Q_CLI"),
        env::current_exe().ok().as_deref(),
        Path::is_file,
    )
}

pub fn resolve_cli_path_with(
    explicit: Option<OsString>,
    current_exe: Option<&Path>,
    is_file: impl Fn(&Path) -> bool,
) -> PathBuf {
    if let Some(explicit) = explicit.filter(|value| !value.is_empty()) {
        return PathBuf::from(explicit);
    }

    if let Some(current_exe) = current_exe {
        let sibling = current_exe.with_file_name("gm6bg0q");
        if is_file(&sibling) {
            return sibling;
        }
    }

    PathBuf::from(DEFAULT_CLI)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_environment_wins_even_when_sibling_exists() {
        let resolved = resolve_cli_path_with(
            Some(OsString::from("/opt/custom/gm6bg0q")),
            Some(Path::new("/usr/bin/gm6bg0q-center")),
            |_| true,
        );
        assert_eq!(resolved, PathBuf::from("/opt/custom/gm6bg0q"));
    }

    #[test]
    fn sibling_is_used_when_no_override_exists() {
        let resolved = resolve_cli_path_with(
            None,
            Some(Path::new("/home/user/bin/gm6bg0q-center-gpui")),
            |path| path == Path::new("/home/user/bin/gm6bg0q"),
        );
        assert_eq!(resolved, PathBuf::from("/home/user/bin/gm6bg0q"));
    }

    #[test]
    fn fallback_is_used_when_sibling_is_missing() {
        let resolved = resolve_cli_path_with(
            None,
            Some(Path::new("/home/user/bin/gm6bg0q-center-gpui")),
            |_| false,
        );
        assert_eq!(resolved, PathBuf::from(DEFAULT_CLI));
    }

    #[test]
    fn missing_executable_falls_back() {
        assert_eq!(
            resolve_cli_path_with(None, None, |_| true),
            PathBuf::from(DEFAULT_CLI)
        );
    }

    #[test]
    fn empty_override_is_ignored() {
        let resolved = resolve_cli_path_with(
            Some(OsString::new()),
            Some(Path::new("/tmp/gm6bg0q-center")),
            |path| path == Path::new("/tmp/gm6bg0q"),
        );
        assert_eq!(resolved, PathBuf::from("/tmp/gm6bg0q"));
    }
}
