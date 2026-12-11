# Releases

Clone with `git clone --recurse-submodules`. From an existing clone, run `git submodule update --init --recursive`.

Run `just --list` for commands grouped by platform and task. The GitHub workflow calls the same scripts directly.

Set the workspace version, update Cargo.lock and add a matching version heading to CHANGELOG.md before tagging. A tag such as `v4.0.0` builds the packages and publishes the GitHub release after every platform succeeds. Running the Release workflow manually produces downloadable workflow artifacts.

For a Linux release, install the Rust targets with `rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu` in the checkout. The release workflow lists the required Zig, cargo-zigbuild and dump_syms versions.

On Linux, `just linux-x86_64` and `just linux-aarch64` build the desktop archives under `dist/`. The Linux binaries target glibc 2.17. Run `just linux` to build both architectures and assemble the universal ZIP. Use `just assemble linux` if you already have both sets of ZIPs. Set `PORTHOLE_OUT` to choose another output directory.

Windows executables include a 78 MiB text pad. After stripping and build-path scrubbing, packaging writes the PE checksum and rejects sections above 7.0 bits of entropy or appended overlays. Local Windows packaging also needs Python NumPy.

For Windows, run `just windows` on Linux. The Windows archive includes both executables and the signed TAP driver from OpenVPN and its upstream source archive. The release script verifies the driver installer against its pinned SHA-256 digest before extraction. Extract the ZIP and run porthole.exe.

On a Mac, run `just macos` to build and assemble both architectures. The release includes Intel, Apple Silicon and universal disk images. Drag Porthole into Applications to install it. The app and its Virtual LAN helper are ad-hoc signed, so Gatekeeper can require approval to open the app.

The workflow lists the compiler, system packages and Cargo tools for each target. Build with the same Rust nightly and Cargo.lock for each slice. Packages include the matching Steam API runtime, third-party notices and crash symbols. Release checksums are in SHA256SUMS. Set the GitHub repository variable `PORTHOLE_REPORT_URL` to a public HTTPS endpoint to receive crash and issue reports. The endpoint address is embedded in the binary.

Third-party notices are committed. After changing dependencies, license files or notice templates, run `cargo fetch --locked` and `python3 packaging/notices.py` with cargo-about 0.9.2 installed. Commit the updated files and `packaging/notices.sha256`. Release builds check the fingerprint and package those files.

## Test the update prompt

Run `PORTHOLE_TEST_UPDATE=4.0.1 cargo run --locked` to preview a newer version in the standalone debug GUI. **Later** dismisses the prompt for that session.

To exercise **Download**, set the same variable to the path of a real release package for your platform, with the release's `SHA256SUMS` beside it. The debug updater accepts the current version for this test and verifies the package before offering **Restart to update**. Use the desktop ZIP on Linux, the universal DMG on macOS, or the desktop ZIP on Windows. Test packaged builds in a disposable installation. Production builds check GitHub.
