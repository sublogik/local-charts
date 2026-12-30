use super::*;
use crate::service::{
    keychain::api_keys::{FINNHUB_KEY, KeyBackend, MemoryBackend},
    keychain::webhook_secrets::Scope,
    webhook::delivery::SecretStoreError,
    work_queue::wait_until,
};
use crate::ui::render_tests::Clicker;
use std::sync::OnceLock;

#[test]
fn a_secret_waits_for_blur_then_can_be_removed_without_revealing_it() {
    static MEMORY: OnceLock<ApiKeyStore> = OnceLock::new();
    let store = MEMORY
        .get_or_init(|| ApiKeyStore::with_backend(FINNHUB_KEY, Box::<MemoryBackend>::default()));
    let mut form = Form::default();
    let mut screen = Clicker::new(egui::vec2(500., 210.));
    let mut draw = |ui: &mut egui::Ui| form.show_in(ui, store);
    screen.frame(Vec::new(), &mut draw);
    wait_until("the look for a saved key", || {
        store.stamp().configured.is_some()
    });
    let at = screen.rects_of("API key").last().unwrap().center();
    screen.click_at(at, &mut draw);
    let sample = " sample-only ";
    screen.frame(vec![egui::Event::Text(sample.into())], &mut draw);
    // The input frame can still show the hint. Check the next frame,
    // and require an actual masked value, not just the absence of text.
    screen.frame(Vec::new(), &mut draw);
    assert!(!store.is_configured());
    let mask: String = std::iter::repeat_n(
        egui::epaint::text::PASSWORD_REPLACEMENT_CHAR,
        sample.chars().count(),
    )
    .collect();
    let painted = screen.words().concat();
    assert!(painted.contains(&mask), "Missing mask in {painted:?}");
    assert!(!painted.contains(sample.trim()));
    assert_eq!(form.value.as_str(), sample);
    assert!(form.job.is_none());

    let mut draw = |ui: &mut egui::Ui| form.show_in(ui, store);
    screen.press_key(egui::Key::Enter, &mut draw);
    assert!(form.job.is_some() || store.is_configured());
    wait_until("Finnhub save", || {
        screen.frame(Vec::new(), &mut |ui| form.show_in(ui, store));
        form.job.is_none()
    });
    assert!(form.value.is_empty() && !form.failed);
    assert_eq!(store.api_key().as_deref(), Some("sample-only"));
    let stamp = store.stamp().revision;
    assert!(screen.words().iter().all(|s| !s.contains("sample-only")));
    screen.click_text("Remove key", &mut |ui| form.show_in(ui, store));
    wait_until("Finnhub removal", || {
        screen.frame(Vec::new(), &mut |ui| form.show_in(ui, store));
        form.job.is_none()
    });
    assert!(!form.failed && !store.is_configured());
    assert_ne!(stamp, store.stamp().revision);
}

/// The password storage, which outlives a run of the app.
#[derive(Clone, Default)]
struct Storage(std::sync::Arc<MemoryBackend>);

impl KeyBackend for Storage {
    fn read(&self, scope: Scope, account: &str) -> Option<String> {
        self.0.read(scope, account)
    }
    fn exists(&self, scope: Scope, account: &str) -> bool {
        self.0.exists(scope, account)
    }
    fn write(&self, scope: Scope, account: &str, value: &str) -> Result<(), SecretStoreError> {
        self.0.write(scope, account, value)
    }
    fn delete(&self, scope: Scope, account: &str) -> Result<(), SecretStoreError> {
        self.0.delete(scope, account)
    }
}

/// After a restart nothing has looked at the password storage: a saved key must not read as none.
#[test]
fn a_key_saved_in_an_earlier_run_is_found() {
    static MEMORY: OnceLock<ApiKeyStore> = OnceLock::new();
    let backend = Storage::default();
    ApiKeyStore::with_backend(FINNHUB_KEY, Box::new(backend.clone()))
        .save("sample-only")
        .unwrap();
    let store = MEMORY.get_or_init(|| ApiKeyStore::with_backend(FINNHUB_KEY, Box::new(backend)));
    let mut form = Form::default();
    let ctx = egui::Context::default();
    assert_eq!(form.saved_in(&ctx, store), None, "not \"no key\"");
    wait_until("the saved key", || form.saved_in(&ctx, store) == Some(true));
    let mut screen = Clicker::new(egui::vec2(500., 210.));
    screen.frame(Vec::new(), &mut |ui| form.show_in(ui, store));
    assert!(screen.words().iter().any(|word| word == "Remove key"));
}
