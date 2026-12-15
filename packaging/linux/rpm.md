# Fedora RPM candidate

Build on **native Fedora 44** (x86-64 or ARM64) from the tested Elaris release
prefix for that architecture. Packaging does not rebuild Ladybird. This does
not add an RPM to a release, configure a DNF repository, or imply support for
older Fedora or RHEL.


```sh
sudo dnf install python3 binutils rpm-build redhat-rpm-config
python3 packaging/linux/make-rpm.py /path/to/prefix 0.1.0-beta.1 "$(uname -m)" dist
```

Install on a clean Fedora machine with `sudo dnf install ./dist/Elaris-*.rpm`.
For an upgrade, use `sudo dnf upgrade ./path/to/newer.rpm`. Verify the package
from a trusted source before installing. These are local package operations,
not automatic updates. For automatic delivery, publish signed RPMs to an
official DNF repository with signed metadata, and configure that repository
separately. Elaris's AppImage updater does not manage RPM installations or
write to the system package directory.

The package owns the application files and launcher, not browser profiles in
the home directory. RPM's dependency generator scans the bundled binaries;
private bundled capabilities are not advertised and only those exact
capabilities are excluded from requirements. System dependencies retain
their symbol versions.

The Fedora CI job tests RPM transactions using a synthetic ELF fixture. Before
offering the RPM upstream, build with the real Elaris prefix, validate DNF
dependency resolution and clean launch/HTTPS on both architectures, and
check an upgrade and removal preserve the user profile. The release asset
workflow does not publish RPMs yet.
