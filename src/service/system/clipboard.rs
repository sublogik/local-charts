//! Copying a secret, so that it can be pasted but is kept nowhere else.

/// Puts `text` on the clipboard and asks Windows to leave it out of the clipboard history (Win+V),
/// the clipboard shared through a Microsoft account, and programs that watch for copies. False
/// when the clipboard could not be used.
#[cfg(windows)]
pub fn copy_secret(text: &str) -> bool {
    use arboard::SetExtWindows as _;
    arboard::Clipboard::new()
        .and_then(|mut clipboard| {
            clipboard
                .set()
                .exclude_from_monitoring()
                .exclude_from_cloud()
                .exclude_from_history()
                .text(text)
        })
        .is_ok()
}
