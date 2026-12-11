# Porthole

[![Latest release](https://img.shields.io/github/v/release/SeStudio/porthole?label=release)](https://github.com/SeStudio/porthole/releases/latest)
[![Release build](https://github.com/SeStudio/porthole/actions/workflows/release.yml/badge.svg)](https://github.com/SeStudio/porthole/actions/workflows/release.yml)
[![Code license: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

Porthole lets friends play multiplayer games together without setting up port forwarding. It has a desktop app and a command-line interface for Windows, Linux and macOS.

[Download Porthole](https://github.com/SeStudio/porthole/releases/latest)

## Desktop app

Open Porthole, or run `porthole` with no arguments to open the GUI. To host, select your game's TCP or UDP ports, create a lobby and send the share code to your friends. They enter the code in Porthole and connect from the game. For games that discover servers on the local network, turn on Virtual LAN in the lobby.

In Settings, open **Connection method** to use Steam relays or enter your own STUN or TURN servers. Changes apply to new connections. During a session, choose **Reconnect** to apply them to the current connection.

Players using the Steam edition need the standalone download to join standalone lobbies.

## Command line

The desktop download includes the CLI. Share a game server listening on TCP port 25565 with `expose`.

```sh
porthole expose tcp/127.0.0.1:25565
```

On the other computer, replace `SHARE_CODE` with the code printed by the host.

```sh
porthole connect SHARE_CODE
```

Run `porthole --help` for all commands.

## Build from source

Building requires Rust nightly and a C/C++ toolchain.

On Windows, install the Visual Studio C++ Build Tools and Windows SDK. Run the commands below from an x64 Developer Command Prompt.

```sh
git clone --recurse-submodules https://github.com/SeStudio/porthole.git
cd porthole
cargo run
```

Use `just` from the repository root for tests and packaging.

```sh
just --list       # Show all commands and supported targets
just test         # Run the workspace tests
just linux-x86_64 # Build the Linux x86_64 desktop ZIP
```

For a full release build, use `just linux` or `just windows` on Linux, or
`just macos` on a Mac. Packages are written to `dist/`.

[Packaging](packaging/README.md) · [Writing addons](addons/README.md)

For support, email <support@sestudio.org>.

## License

[GPL-3.0-or-later](LICENSE) covers the code. [Branding and asset terms](LICENSE-ASSETS) cover the Porthole name, logos and original artwork.
