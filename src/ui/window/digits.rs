//! egui maps both digit rows to the same Key, including the physical key. Preserve just
//! the first digit's row until winit delivers the corresponding frame to this app.
//! No key value, typed text or OS-wide listener is needed.
use eframe::egui::{self, Event};
use std::cell::Cell;

thread_local! {
    static PAD: Cell<Option<bool>>=const { Cell::new(None) };
}
#[cfg(windows)]
pub(crate) fn observe(ptr: *const std::ffi::c_void) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN, WM_KILLFOCUS, WM_SETFOCUS};
    // SAFETY: winit's Windows EventLoopBuilderExtWindows::with_msg_hook passes a
    // pointer to a MSG that remains valid for this invocation. We only read it.
    let msg = unsafe { &*ptr.cast::<MSG>() };
    match msg.message {
        WM_KEYDOWN => remember(msg.wParam),
        WM_KILLFOCUS | WM_SETFOCUS => PAD.set(None),
        _ => {}
    }
    false // never consume a Windows message
}
#[cfg(any(windows, test))]
fn remember(vk: usize) {
    let is_pad = match vk {
        0x30..=0x39 => false,
        0x60..=0x69 => true,
        _ => return,
    };
    if PAD.get().is_none() {
        PAD.set(Some(is_pad));
    }
}

#[derive(Default)]
struct DigitRow {
    keypad: bool,
}
impl egui::Plugin for DigitRow {
    fn debug_name(&self) -> &'static str {
        "DigitRow"
    }
    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        self.keypad = false;
        let digit = input.events.iter().any(|event| match event {
            Event::Text(t) => t.as_bytes().first().is_some_and(u8::is_ascii_digit),
            Event::Key {
                pressed: true, key, ..
            } => matches!(
                key,
                egui::Key::Num0
                    | egui::Key::Num1
                    | egui::Key::Num2
                    | egui::Key::Num3
                    | egui::Key::Num4
                    | egui::Key::Num5
                    | egui::Key::Num6
                    | egui::Key::Num7
                    | egui::Key::Num8
                    | egui::Key::Num9
            ),
            _ => false,
        });
        if input.focused && !input.events.is_empty() {
            self.keypad = PAD.take().unwrap_or(false) && digit;
        } else if input
            .events
            .iter()
            .any(|e| matches!(e, Event::WindowFocused(false)))
        {
            PAD.set(None);
        }
    }
}
pub(crate) fn install(ctx: &egui::Context) {
    let _ = ctx.plugin_or_default::<DigitRow>();
}
pub(crate) fn keypad(ctx: &egui::Context) -> bool {
    ctx.plugin_or_default::<DigitRow>().lock().keypad
}

#[cfg(test)]
pub(crate) fn test_pad() {
    remember(0x65);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_digit_row_belongs_to_one_frame_only() {
        let ctx = egui::Context::default();
        install(&ctx);
        let frame = |text: &str| {
            let mut pad = false;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    events: vec![Event::Text(text.into())],
                    focused: true,
                    ..Default::default()
                },
                |ui| pad = keypad(ui.ctx()),
            );
            output.textures_delta.clear();
            pad
        };
        remember(0x61);
        remember(0x65);
        assert!(frame("15"));
        assert!(!frame("0"));
        remember(0x30);
        remember(0x62);
        assert!(!frame("02"));
        remember(0x65);
        assert!(!frame("K"));
        assert!(!frame("5"));
    }
    #[cfg(windows)]
    #[test]
    fn native_messages_are_observed_only_and_never_swallowed() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MSG, WM_KEYDOWN};
        for (vk, pad) in [(0x60, true), (0x30, false), (0x69, true), (0x39, false)] {
            let msg = MSG {
                message: WM_KEYDOWN,
                wParam: vk,
                ..Default::default()
            };
            assert!(!observe(std::ptr::from_ref(&msg).cast()));
            assert_eq!(PAD.take(), Some(pad));
        }
    }
}
