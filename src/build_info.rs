//! Which app and build this is, for the About page, crash reports, the updater and iCloud.
//! Constants only, so any layer can name the build without depending on the code that uses it.

/// The app's version, as `Cargo.toml` states it.
pub const VERSION: &str = if LOCAL_CHARTS {
    env!("LOCAL_CHARTS_VERSION")
} else {
    env!("CARGO_PKG_VERSION")
};
/// The commit this build came from (`-dirty` when it had uncommitted changes), set by `build.rs`.
/// Shown in Settings ▸ About and crash reports for bug reports; nothing else reads it.
pub const BUILD_ID: &str = env!("DEGENVIEW_BUILD_ID");
pub const LOCAL_CHARTS: bool = cfg!(all(feature = "personal-ibkr", not(test)));
/// In the Windows desktop app the title-bar X exits the entire workspace.
/// A tab's own X keeps its ordinary meaning.
pub const WINDOW_CLOSE_EXITS: bool = cfg!(all(target_os = "windows", feature = "personal-ibkr"));
/// The window's application id (Wayland `app_id`, X11 class): what a Linux launcher or taskbar
/// matches to the `.desktop` file, and so to its icon. Windows notifications use it as the
/// AppUserModelID. Permanent; see `docs/flatpak.md`.
pub const APP_ID: &str = if LOCAL_CHARTS {
    "LocalCharts.Desktop"
} else {
    "es.nico.degenview"
};
pub const NAME: &str = if LOCAL_CHARTS {
    "Local Charts"
} else {
    "DegenView"
};
/// The name drawn on charts and their pictures. The desktop edition's tests draw it as the shipped
/// app does, so what they check and the pictures they write carry the shipped name.
pub const PICTURE_NAME: &str = if cfg!(feature = "personal-ibkr") {
    "Local Charts"
} else {
    "DegenView"
};
/// The PNG of the app icon with its corners rounded, shared by the window icon and Windows
/// notifications.
#[cfg(not(target_os = "macos"))]
pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/brand/local-charts.png");
/// The CloudKit container iCloud Sync uses, as the signed entitlements name it.
pub const ICLOUD_CONTAINER: &str = "iCloud.es.nico.degenview";

#[cfg(test)]
mod tests {
    #[test]
    fn the_build_id_is_one_word() {
        assert!(!super::BUILD_ID.is_empty());
        assert!(!super::BUILD_ID.contains(char::is_whitespace));
    }

    #[test]
    fn the_shell_icon_decodes_and_matches_the_window_icon() {
        let png = include_bytes!("../assets/brand/local-charts.png");
        let image = image::load_from_memory(png).unwrap().into_rgba8();
        // Explorer, the taskbar and the in-app icon use the same artwork.
        let ico = include_bytes!("../assets/brand/local-charts.ico");
        for (i, size) in [16, 20, 24, 32, 40, 48, 64, 128, 256]
            .into_iter()
            .enumerate()
        {
            let entry = &ico[6 + i * 16..];
            let from = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            let len = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let bitmap = image::load_from_memory(&ico[from..from + len])
                .unwrap()
                .into_rgba8();
            assert_eq!(bitmap.dimensions(), (size, size));
            if size == 256 {
                assert_eq!(bitmap, image);
            }
        }
    }
}
