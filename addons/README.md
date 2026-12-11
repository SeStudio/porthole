# Addons

Addons extend Porthole with Luau scripts. Each addon is a folder with an
`addon.toml` manifest and a `main.luau` entry point.

## Trust tiers

Porthole grants the capabilities an addon requests in its manifest, subject to
the folder it was loaded from.

- `bundled/` and `user/` addons can request any supported capability, including
  `run_helper`, `fetch`, `system` and `sidecar`. Install user addons from sources
  you trust.
- `workshop/` addons can request `ui`, `identity`, `roster` and `net`. The `net`
  capability exchanges messages with the same addon on other lobby members.

## Layout

    addons/
      bundled/     ships with Porthole, next to the binary (in the app bundle's Resources on macOS)
        virtual-lan/
          addon.toml
          main.luau
          lang/
          bin/       shared libraries, one folder per platform, added during packaging (see Native code)
      user/        installed by hand, from a .paddon file
      workshop/    managed by Porthole, do not edit by hand

For a manual install, put the addon folder in `addons/user` under Porthole’s
config directory. A `.paddon` is a ZIP of that folder.

| Platform | Default user addon directory |
| --- | --- |
| Windows | `%APPDATA%\porthole\config\addons\user` |
| macOS | `~/Library/Application Support/porthole/addons/user` |
| Linux | `~/.config/porthole/addons/user` (under `$XDG_CONFIG_HOME` if set) |

Standalone updates leave the config directory in place. If you edited a file
inside the installation and a release replaces it, look for the original here:

- **Windows:** a dated `Porthole backup …` folder in the installation.
- **macOS:** `Porthole Update Backups` beside the app. A customized bundle is kept intact.
- **Portable Linux:** `.porthole-updates/preserved-*/` under the original launcher.
- **Arch:** pacman keeps local edits and writes a `.pacnew` or `.pacsave` when needed.

## Getting addons

Everything Porthole ships lives in `bundled/` and comes switched off: nothing runs
until the user turns it on under Settings > Addons (or `porthole addon enable
<name>`), which records the name in `enabled.txt` under the config folder's addon
directory. User and workshop addons work the other way round: they run unless
listed in `disabled.txt` there.

Nothing is downloaded from outside the install. An addon of your own goes in as a
`.paddon` dropped on the window or installed from Settings > Addons.

## Developing an addon

Point PORTHOLE_ADDON_DEV at a folder of addon folders, for example
`PORTHOLE_ADDON_DEV=addons/bundled cargo run`. Porthole loads them
straight from there, no install, and such a copy shadows an installed or bundled
one of the same name; the manager marks it "from the source tree". Edit `main.luau`
or the strings and press Reload in the manager to run the new version. Without the
variable, Reload re-reads the installed or bundled copy.

An addon's native library is also looked for next to the `porthole` binary, so
one `cargo build -p porthole-lan` puts `target/debug/libporthole_lan.so` where
the LAN addon finds it. Release builds stage the library into
`addons/bundled/<name>/bin/<os>-<arch>/`. A universal macOS library goes in
`bin/macos-universal/` and serves both Apple silicon and Intel Macs.

## Manifest (addon.toml)

    name = "virtual-lan"
    title = "Virtual LAN"
    summary = "One network for the whole lobby ..."   one line for the manager
    version = "0.1.0"
    api_version = 1                    highest porthole.api_version the addon needs
    entry = "main.luau"
    capabilities = ["ui", "roster", "net", "run_helper", "system"]
                                       also: identity (see API)
    natives = ["porthole_lan"]         shared libraries of the addon's own that
                                       run_helper may run (see Native code)
    elevates = true                    whether run_helper may ask for elevation
    ports = ["share", "approve"]       port control the addon uses
    lobby_role = "optional"            what a lobby hosted with the addon on asks of
                                       joiners: required (nobody joins without it),
                                       optional (offered; the host may require it) or
                                       unnecessary (not offered)
                                       (leave out for an addon lobbies say nothing about)
    platforms = ["linux", "windows"]   where it runs; leave out for everywhere

    [settings]
    key = "default"                    read with porthole.config.get(key); a text field

    [settings.mtu]                     or, per key, how the settings card edits it:
    default = "1280"
    kind = "number"                    text | toggle ("on"/"off") | number | choice | path
    min = 576                          number: the range
    max = 1500
    choices = ["auto", "l2"]           choice: the values
    hidden = true                      set elsewhere (a lobby switch): not in the card
    shown_when = "firewall"            only in the card while that toggle is on
    order = 2                          position in the card; then by key

    [settings.firewall_rules]          a list of port rules, edited row by row
    kind = "rules"
    presets = [                        groups the user can switch as one; the
        { key = "sharing", rules = [   default is all of them, on
            "block tcp 445 smb",       action, protocol (tcp|udp|any), ports
            "block any 137-139 netbios",   (one or lo-hi), and a label key
        ] },
    ]

    Labels and hints come from lang/: setting_<key>, setting_<key>_hint, and for a
    choice, choice_<key>_<value>; for rules, preset_<key> and label_<key>. Every
    value reaches the script as a string; a rules list also as a table through
    porthole.config.rules(key): the rows in force, {action, label, preset} plus
    either {proto, lo, hi} or {program} for a row that names a program instead
    of ports (the addon resolves it with porthole.listening()). A preset is on or
    off as a whole and its rows are shown, never edited; the user's own rows are
    the editable part; an allow row is an exception to the block rows whatever
    the order.

    porthole.ui.highlight_member(steam_id, on)  -- call without arguments to clear this addon’s highlights
    porthole.ui.set_settings_status(key, text)  -- nil clears the line in this addon’s settings
    porthole.ui.add_setting_action{label, description?, on_press} -> id
                                       a button in the addon's settings card, for
                                       a deliberate act (install a driver now)
    porthole.ui.set_settings_apply{label, warning, keys} | nil
                                                   a button fixed at the bottom of the
                                                   settings window, with the warning beside
                                                   it, shown while a change to one of `keys`
                                                   made in a lobby is not applied yet;
                                                   label_key/warning_key as elsewhere.
                                                   nil takes it away.

An addon that asks for a newer `api_version` than Porthole has, names a helper it
did not list, or elevates without `elevates = true` is refused with the reason
shown in the addon manager.

### Theme packs

An addon can be data only: a set of themes and nothing to run.

    name = "night"
    type = "theme"
    title = "Night themes"
    version = "1.0.0"

    themes/
      dusk.toml                        a theme file, as under assets/themes
      midnight.toml
      Font.ttf                         a font a theme names sits next to it

Such a pack has no script, no capabilities and no settings; turning it off just
takes its themes out of the picker. Settings > Theme lists them as
`night/dusk`, after the user's own files, and a pack theme chosen there is
applied before the window opens like any other. A theme pack installs, updates
and appears in the repository's list exactly like a script addon.

With `lobby_role` set, a host running the addon publishes it with the lobby (the
browser row shows it), and a joiner who does not run it sees a card once after
joining: what the lobby uses, whether it is not installed, disabled or not for
their OS, an Enable button where that is all it takes, and how to get it
otherwise. Joining never depends on it; the host sees a "without <addon>" chip on
that member instead. A cosmetic role only shows the chip. The list is a hint the
host writes; the one thing Porthole enforces is `required`, and only when the host
turns on "Remove players who lack a required addon" in Settings: then a member
still without it two minutes after joining is removed, with a line in the chat,
and the card had warned them. The lobby data carries an `e` flag on such an addon.

## API

Scripts get one global, `porthole`. The openvpn-lan addon is a worked example.

    porthole.api_version                           integer
    porthole.log(msg)
    porthole.notify(level, msg)                    level = info | warn | error
    porthole.snapshot(text)                        the addon's state in a few lines,
                                                   replacing what it gave before. It
                                                   shows, with its age, on top of a
                                                   log the user sends. Cut at 8 KB;
                                                   no names, and no addresses
                                                   outside the LAN's
    porthole.config.get(key)                       setting from the manifest
    porthole.config.rules(key)                     a rules setting as a table (see
                                                   Manifest)
    porthole.listening()                           system only: what listens on this
                                                   machine, rows of {program, proto,
                                                   port}, as Porthole last scanned it
    porthole.on_listening(fn)                      system only: fn(rows) when that
                                                   changes; Porthole rescans every few
                                                   seconds while an addon asked and a
                                                   session is on
    porthole.on_tick(fn)                           every 500 ms during a session
    porthole.on_session_end(fn)                    before helpers are killed
    porthole.on_role_change(fn)                    fn(role), role = host | peer | idle
    porthole.on_setting_change(fn)                 fn(key, value) when the user edits one
                                                   of the addon's settings; apply it live
                                                   or tell them what it takes
    porthole.on_settings_closed(fn)                fn(keys, now) when the settings window
                                                   closes after changes made in a lobby,
                                                   or at once (now = true) when the user
                                                   presses the button of
                                                   ui.set_settings_apply: then apply
                                                   without asking. Unless
                                                   the manifest sets hot_reload, changes
                                                   made in a lobby reach the addon only
                                                   then, all at once, so it can apply them
                                                   (or offer to); without this hook they
                                                   wait until the player leaves the lobby
    porthole.t(key, vars?)                         a string from lang/, {name} filled
                                                   from vars; an unknown key comes
                                                   back as itself
    porthole.lang()                                the user's language (Steam code)
    porthole.ui.add_lobby_setting{key, label, description?, on_change} -> id
                                                   a switch in the host's lobby
                                                   settings (Create screen and lobby
                                                   settings card), bound to setting
                                                   `key` ("on"/"off"), remembered like
                                                   the other lobby defaults; fn(bool)
    porthole.ui.set_member_action{member, label, on_press}
                                                   one button under a member, usually
                                                   the user's own row; label nil
                                                   takes it away
    porthole.ui.add_member_slider{key, label, label_key?, min, max, step, default, unit?, sidecar_control}
                                                   a slider in other members' details,
                                                   visible while this addon's helper is up.
                                                   Values stay with the local account.
                                                   The helper receives "command member value"
                                                   for changes and restored values.
    porthole.ui.add_toggle{panel, label, description?, on_change} -> slot
    porthole.ui.set_visible(slot, bool)
    porthole.ui.set_description(slot, text)        the line under a toggle, live
    porthole.ui.add_tab{panel, title} -> tab        a tab of the bottom panel
    porthole.ui.render(tab, tree | nil)             what the tab shows; nil hides it
    porthole.ui.set_member_field{member, label, value, icon?}
                                                   a copyable line under a member;
                                                   value = nil clears it; icon names a
                                                   glyph the app draws in place of the
                                                   label ("network"), label on hover
    porthole.ui.confirm{title, message, ok?, cancel?, on_result}  a yes/no card; fn(bool)

Strings: `lang/english.toml` in the addon folder holds `key = "text"` pairs;
`lang/<steam language code>.toml` beside it is used for that language, English
fills any gap. The manifest's `title` and `summary` are looked up there first, so
the manager shows them in the user's language too.

Panels are regions an addon adds to, never draws in. `add_toggle` puts one
switch under the region's own content (panel = "sharing"; "ports" still works);
`add_tab` adds a tab next to the native Ports tab, at most four per addon, shown
while it has content. A tree is data, and Porthole draws it with its own widgets
in the user's theme; a disabled or crashed addon leaves the window untouched.
Tabs come in the order the addons were loaded.

    tree     = node | { node, node, ... }          a bare list is a column
    node     = { "column", node, ... }
             | { "row", node, ... }                wraps when narrow
             | { "text", "words", muted = bool }
             | { "status", level, "words" }        level = info | ok | warn | error
             | { "toggle", id = "x", label = "..", on = bool,
                 description = "..", on_change = fn(bool) }
             | { "button", id = "x", label = "..", primary = bool, on_press = fn() }
             | { "chip", "10.99.0.7" }
             | { "link", "words", "https://..." }
             | { "progress", 0.4, "12 of 30 MB" }

Limits: 200 nodes, 4 KiB of text, 8 levels, ids of 32 letters, digits, - or _.
`render` replaces the whole tab; render again whenever something changes. A
toggle shows the value the tree gave it, flipped at once when the user clicks,
so render with the new value in `on_change` (or not, to snap it back).
    porthole.run_helper{cmd | native, args?, elevate?, on_output?, on_exit?}
                                                   privileged only; returns a
                                                   handle with :stop().
                                                   on_output(line); on_exit(code, note)
                                                   cmd = a program from helpers;
                                                   native = a library from natives
    porthole.fetch{url, sha256, to, unzip?, exec?, on_done, on_progress?}
                                                   privileged only; https into the
                                                   runtime dir, verified before it
                                                   lands. on_done(path, err),
                                                   on_progress(done, total)

An elevated helper never starts on its own. Porthole shows the exact command
first; the user can copy it and run it in a terminal (on_exit gets note =
"manual"), decline (note = "denied"), or let Porthole ask the OS (pkexec,
UAC, or the macOS admin dialog). The app itself never runs as administrator.
A helper still running when the session ends is stopped by Porthole, and its
on_exit gets no code and note = "ended".

    identity (any tier; system implies it):
    porthole.os()  random_token()  steam_id()  role()
    porthole.lobby_visibility()                    "public", "friends" or "private" as the
                                                   host set it; "" outside a lobby

    roster (any tier):
    porthole.roster()                              array of {steam_id, name, is_host, is_you}
    porthole.on_roster_change(fn)                  fn(roster), only when it changed

    net (any tier): the same addon on other members, through the host
    porthole.net.send(data)                        to every other member
    porthole.net.send_to(steam_id, data)           to one member
    porthole.net.on_message(fn)                    fn(from_steam_id, data)
    Messages are byte strings of at most 4096 bytes; the host drops more than 30
    per second from one member. `from` is stamped by the host, so a member
    cannot pretend to be another.

    system (privileged only):
    porthole.addon_dir()                           the addon's own folder (read only)
    porthole.runtime_dir()                         where it may write and download
    porthole.read_file(rel)                        from the addon folder
    porthole.write_file(rel, content) -> path      into the runtime dir
    porthole.exists(path)  which(program) -> path | nil
    porthole.free_port()  forwards()
    porthole.tcp_send(port, data)  tcp_open(port, on_line?) -> {send, close} | nil
    porthole.share_port(proto, port, label?)       needs ports = ["share"]
    porthole.approve_port(proto, port, local?)     needs ports = ["approve"]

    sidecar (privileged only): a native helper of the addon's own
    porthole.sidecar.file() -> path              rendezvous file (port + token) the
                                                   helper takes as an argument
    porthole.sidecar.connected() -> bool
    porthole.sidecar.on_state(fn)                  fn(connected, reason); reason says why
                                                   a helper gave up before starting
    porthole.sidecar.close()                       send Bye and drop the link: how an
                                                   elevated helper is told to exit
    porthole.sidecar.control(text) -> bool         a Control frame with a line of
                                                   arguments for the running helper

## Native code

An addon that needs more than a script (a virtual network adapter, say) ships it
as a shared library, not as a program: `bin/<os>-<arch>/` holds one per
platform, named as the platform names libraries (`libporthole_lan.so`,
`porthole_lan.dll`, `libporthole_lan.dylib`), and the manifest lists the base
name under `natives`. `run_helper{native = "porthole_lan", args = {...}}` starts
it: Porthole runs its own binary as `porthole --native <library> args...`, which
loads the library into that fresh process and calls

    int porthole_native_main(int argc, const char *const *argv);

with the arguments, the way a C main gets them, and exits with what it returns.
Elevation, the command card, on_output and on_exit work exactly as for a program;
the card shows the porthole command with the library's path. Nothing runs inside
the app's own process, and the app itself never runs elevated.

In a debug build, or when the addon does not carry a build for the platform,
Porthole also looks for the library next to its own binary, so `cargo build -p
porthole-lan` is enough to run the source-tree addon.

## Sidecar protocol

The library speaks the frames in `crates/porthole-sidecar` over loopback TCP.
Its datagrams (`Dgram{member, data}`) travel as unreliable addon datagrams
through the host, up to 1600 bytes each and 8 MiB per second per member, and
never pass through the script or the UI. Porthole sends it the member list on
connect and on every change, and `Bye` when the session ends.

Settings: every `[settings]` key gets a text field in the addon manager. Edits
are stored in Porthole's config (not the addon folder) and `config.get` returns
the new value at once.

Each addon runs in its own sandboxed VM, source only, no precompiled bytecode,
with a 64 MiB memory limit and a time budget per callback. An addon that runs
past its budget or raises an error is stopped for the session; the manager shows
why. Packet handling stays in Porthole: addons declare rules, they never see
every packet on a hot path.
