set positional-arguments

[private]
default:
    @just --list

# Open the desktop app.
[group('development')]
run:
    cargo run

# Run the full Rust workspace test suite.
[group('development')]
test:
    cargo test --locked --workspace

# On Linux, build both architectures and the universal ZIP.
[group('release')]
linux: linux-x86_64 linux-aarch64 && (assemble "linux")

# On Linux, build and combine the GNU and MSVC Windows ZIPs.
[group('release')]
windows: windows-gnu windows-msvc && (assemble "windows")

# On macOS, build both architectures and all three desktop DMGs.
[group('release')]
macos: macos-aarch64 macos-x86_64 && (assemble "macos")

# Combine existing archives in dist/ for linux, windows or macos.
[group('release')]
[arg('platform', pattern='linux|windows|macos')]
assemble platform:
    packaging/distribute.sh "$1" "$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"])')"

# Linux desktop ZIP for Intel and AMD.
[group('individual builds')]
linux-x86_64:
    packaging/build.sh linux x86_64

# Linux desktop ZIP for ARM64.
[group('individual builds')]
linux-aarch64:
    packaging/build.sh linux aarch64

# Windows x64 GNU desktop, addons and TAP driver.
[group('individual builds')]
windows-gnu:
    packaging/build.sh windows-gnu x86_64

# Windows x64 MSVC desktop.
[group('individual builds')]
windows-msvc:
    packaging/build.sh windows-msvc x86_64

# macOS desktop for Apple Silicon.
[group('individual builds')]
macos-aarch64:
    packaging/build.sh macos aarch64

# macOS desktop for Intel.
[group('individual builds')]
macos-x86_64:
    packaging/build.sh macos x86_64
