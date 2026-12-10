# Installing Elaris

Elaris is experimental alpha software. Download from a published release or the private link
provided for your testing cohort. If you want to build from source, see [development setup](../SETUP.md).

Before opening the package, verify it against the matching `.sha256` file. Replace `your-package.sha256`
with the checksum filename and run the command in the directory containing both files:

- macOS: `shasum -a 256 -c your-package.sha256`
- Linux: `sha256sum -c your-package.sha256`

## macOS (Apple Silicon)

Requirements: macOS 14.4 or newer, on an Apple Silicon Mac. Intel Macs are not supported for the alpha.

1. Open `Elaris-<version>-macos-arm64.dmg`.
2. Drag **Elaris** into **Applications**.
3. Open Elaris from Applications. On a signed and notarized build, macOS may ask you to confirm the first launch.
   If macOS blocks a build that was distributed as signed, stop and report the warning and package filename.
   Older unsigned test builds do not use [the macOS signing workflow](macos-signing.md).

## Linux (x86-64 and ARM64)

Requirements: a 64-bit Linux desktop with glibc 2.39 or newer and a Vulkan driver (the system's GPU driver or Mesa).
Run `uname -m` and choose the package and checksum ending in the matching architecture:

- `x86_64`: use `Elaris-<version>-linux-x86_64.AppImage` or the `x86_64` tarball.
- `aarch64`: use `Elaris-<version>-linux-aarch64.AppImage` or the `aarch64` tarball.

In the commands below, replace `<version>` with the version in your download, including the leading `v`.

### AppImage

From the directory containing the AppImage, make it executable, then run it:

```sh
package="Elaris-<version>-linux-$(uname -m).AppImage"
chmod +x "$package"
"./$package"
```

The AppImage includes the browser, engine, and bundled libraries. If FUSE 2 is missing, launch
the same file with `APPIMAGE_EXTRACT_AND_RUN=1` set, or use the tarball below.

### Tarball

1. Extract the archive into a separate application directory, outside your browser profile.

   ```sh
   install_root="$HOME/.local/opt"
   mkdir -p "$install_root"
   tar -xzf "Elaris-<version>-linux-$(uname -m).tar.gz" -C "$install_root"
   ```

2. Launch the browser:

   ```sh
   "$HOME/.local/opt/Elaris/bin/elaris"
   ```

3. Optional: add the terminal command and desktop entry.

   ```sh
   install_dir="$HOME/.local/opt/Elaris"
   data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
   mkdir -p "$HOME/.local/bin" "$data_home/applications" "$data_home/icons"
   ln -sf "$install_dir/bin/elaris" "$HOME/.local/bin/elaris"
   cp "$install_dir/share/applications/org.elarisbrowser.Elaris.desktop" "$data_home/applications/"
   cp -R "$install_dir/share/icons/." "$data_home/icons/"
   ```

   The desktop entry runs `elaris` from your desktop session's `PATH`. Make sure that `$HOME/.local/bin` is
   on that path before launching from the application menu. If it isn't, use the direct command in step 2.

The archive still uses the system's C library, C++ runtime and graphics stack. Your profile stays in
`${XDG_DATA_HOME:-$HOME/.local/share}/elaris` for new installs, separate from the install. Existing
profiles in the uppercase `Elaris` directory stay there. Leave your profile directory in place when
upgrading or moving the browser.
