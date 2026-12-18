// SPDX-License-Identifier: GPL-3.0-only

//! AppKit's `NSHapticFeedbackManager`.

use objc2_05::msg_send;
use objc2_05::runtime::{AnyClass, AnyObject};

/// `NSHapticFeedbackPerformanceTimeNow`.
const NOW: usize = 1;

/// Plays an `NSHapticFeedbackPattern`.
pub(crate) fn perform(pattern: isize) {
    let Some(class) = AnyClass::get("NSHapticFeedbackManager") else {
        return;
    };
    // SAFETY: `defaultPerformer` returns a shared object conforming to
    // `NSHapticFeedbackPerformer`, which takes these two integer enums.
    unsafe {
        let performer: *mut AnyObject = msg_send![class, defaultPerformer];
        if let Some(performer) = performer.as_ref() {
            let _: () = msg_send![performer, performFeedbackPattern: pattern, performanceTime: NOW];
        }
    }
}

/// Soft Classic Haptic generated with Dictation's feedback.rs (0.6, 0.3).
pub(crate) struct SetupAudio(std::sync::mpsc::SyncSender<()>);

impl SetupAudio {
    pub(crate) fn prepare() -> Self {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name("setup audio".into())
            .spawn(move || {
                let Some(player) = objc2_05::rc::autoreleasepool(|_| click_player()) else {
                    return;
                };
                while receiver.recv().is_ok() {
                    // SAFETY: The worker owns and exclusively uses this NSSound.
                    objc2_05::rc::autoreleasepool(|_| unsafe {
                        let _: bool = msg_send![&*player, play];
                    });
                }
            });
        Self(sender)
    }

    pub(crate) fn play(&self) {
        let _ = self.0.try_send(());
    }
}

fn click_player() -> Option<objc2_05::rc::Retained<AnyObject>> {
    static WAV: &[u8] = include_bytes!("../../../assets/setup.wav");
    let data = AnyClass::get("NSData")?;
    let sound = AnyClass::get("NSSound")?;
    // SAFETY: NSData copies the static PCM file. init returns a retained sound.
    unsafe {
        let bytes: *mut AnyObject = msg_send![data,dataWithBytes: WAV.as_ptr().cast::<std::ffi::c_void>(), length: WAV.len()];
        let allocated: *mut AnyObject = msg_send![sound, alloc];
        let initialized: *mut AnyObject = msg_send![allocated,initWithData: bytes];
        objc2_05::rc::Retained::from_raw(initialized)
    }
}
