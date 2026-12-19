// SPDX-License-Identifier: GPL-3.0-only

//! Applies launch data after the storage worker finishes loading nonessential profile files.

use super::AppState;

impl AppState {
    /// Applies what each profile's storage loaded at launch: the window's own profile's, and
    /// those of other profiles its tabs and downloads use, whose history writes wait for it.
    pub(crate) fn poll_startup_data(&mut self) -> bool {
        #[cfg(not(test))]
        {
            let window = self.window_profile();
            let owners: Vec<_> = self
                .storage
                .iter()
                .map(|storage| (window, storage.clone(), self.shared.clone()))
                .chain(
                    self.represented
                        .iter()
                        .filter(|(profile, _)| **profile != window)
                        .map(|(profile, services)| {
                            (
                                *profile,
                                services.storage().clone(),
                                services.shared().clone(),
                            )
                        }),
                )
                .collect();
            let mut applied = false;
            for (profile, storage, shared) in owners {
                let Some(data) = storage.take_startup_data() else {
                    continue;
                };
                let persist_downloads =
                    shared.apply_startup_download_history(data.download_history);
                shared.bookmarks(true).apply_startup(data.bookmarks);
                super::passport::apply_startup(&shared.passport(true), data.passport);
                storage.mark_startup_data_applied();
                if persist_downloads {
                    shared.persist_download_history(&storage, || {
                        self.browser.encoded_download_history_of(profile)
                    });
                }
                applied = true;
            }
            applied
        }
        #[cfg(test)]
        false
    }
}
