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

use crate::platform::haptics::Cue;

/// The sounds, in the order the player loads them.
const ALL_CUES: [Cue; 7] = [
    Cue::Tap,
    Cue::Select,
    Cue::Toggle,
    Cue::Open,
    Cue::Close,
    Cue::Success,
    Cue::Error,
];

fn wav(cue: Cue) -> &'static [u8] {
    match cue {
        Cue::Tap => include_bytes!("../../../assets/sounds/tap.wav"),
        Cue::Select => include_bytes!("../../../assets/sounds/select.wav"),
        Cue::Toggle => include_bytes!("../../../assets/sounds/toggle.wav"),
        Cue::Open => include_bytes!("../../../assets/sounds/open.wav"),
        Cue::Close => include_bytes!("../../../assets/sounds/close.wav"),
        Cue::Success => include_bytes!("../../../assets/sounds/success.wav"),
        Cue::Error => include_bytes!("../../../assets/sounds/error.wav"),
    }
}

/// Plays setup's sounds on a worker thread, which loads them once.
pub(crate) struct SetupAudio(std::sync::mpsc::SyncSender<Cue>);

impl SetupAudio {
    pub(crate) fn prepare() -> Self {
        let (sender, receiver) = std::sync::mpsc::sync_channel::<Cue>(4);
        let _ = std::thread::Builder::new()
            .name("setup audio".into())
            .spawn(move || {
                let players: Vec<_> = objc2_05::rc::autoreleasepool(|_| {
                    ALL_CUES.map(|cue| player(wav(cue))).into_iter().collect()
                });
                while let Ok(cue) = receiver.recv() {
                    let index = ALL_CUES.iter().position(|c| *c == cue).unwrap_or(0);
                    let Some(Some(player)) = players.get(index) else {
                        continue;
                    };
                    // SAFETY: The worker owns and exclusively uses these NSSounds. Stopping first
                    // lets a quick second press restart the sound instead of being dropped.
                    objc2_05::rc::autoreleasepool(|_| unsafe {
                        let _: bool = msg_send![&**player, stop];
                        let _: bool = msg_send![&**player, play];
                    });
                }
            });
        Self(sender)
    }

    pub(crate) fn play(&self, cue: Cue) {
        let _ = self.0.try_send(cue);
    }
}

fn player(wav: &'static [u8]) -> Option<objc2_05::rc::Retained<AnyObject>> {
    let data = AnyClass::get("NSData")?;
    let sound = AnyClass::get("NSSound")?;
    // SAFETY: NSData copies the static PCM file. init returns a retained sound.
    unsafe {
        let bytes: *mut AnyObject = msg_send![data,dataWithBytes: wav.as_ptr().cast::<std::ffi::c_void>(), length: wav.len()];
        let allocated: *mut AnyObject = msg_send![sound, alloc];
        let initialized: *mut AnyObject = msg_send![allocated,initWithData: bytes];
        objc2_05::rc::Retained::from_raw(initialized)
    }
}
