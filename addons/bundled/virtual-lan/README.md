# Virtual LAN

Puts everyone in a Porthole lobby on one network, the way a LAN party would. LAN-only
games find each other, and anything a member hosts on their PC is reachable by the
others at a fixed address.

On each member, Porthole runs the addon's network code, which owns a virtual
network adapter and hands its traffic to Porthole. Porthole carries it inside its
own tunnel, encrypted like everything else, to the member it is for. There is no
server: the host only hands out addresses so they never collide.

## Turning the addon on

It comes with Porthole, switched off. Settings > Addons lists it under "comes with
Porthole"; turn it on there once, and it stays on across updates. Nothing is
downloaded and nothing is installed system-wide until a member joins a LAN, so a
Steam Deck or another machine with a read-only system is fine.

## Turning it on

The virtual LAN is a lobby setting. The host finds "Virtual LAN" on the Create
screen and in the lobby settings, next to the other lobby options; it is
remembered with them, so a lobby that had it on gets it again next time.

When it is on, a Virtual LAN tab appears in the bottom panel with a "Join the
virtual LAN" button and a note saying the host turned it on; a member who joins
the lobby lands on it. Every member's address shows on their row, under the name. Joining is each member's choice, and it can be undone with the same button.

Creating the adapter needs administrator rights. Porthole shows you the exact
command before anything runs: you can copy it and run it in a terminal yourself,
or let Porthole ask the system for permission (polkit on Linux, UAC on Windows).
What runs is Porthole's own binary with the addon's library; the app you are
looking at never runs as administrator.

To stop being asked every time, install the LAN service: the button on that
prompt, the one in the Virtual LAN tab, or Administrator rights in the addon's settings
(Automatic, LAN service, Ask every time). The addon
then installs the LAN service once (one more administrator prompt) and starts the
LAN through it from then on. Automatic, the default, uses it on Windows only. The service copies
Porthole and the LAN library into a folder only administrators can change, and
nothing of it runs until the LAN starts:

- Linux: a systemd socket; each start runs one helper for that session. Needs
  systemd. Without it Porthole asks each time.
- macOS: a launchd socket, the same way.
- Windows: a service that starts by hand, which only your account may start.

Only the user who installed it can use it, and it runs the LAN and nothing else:
no files, no driver or adapter removal, private addresses only. Steam does not see
it as Porthole running. The addon's settings card has buttons to install and remove it.

Each member on the LAN then shows their address on their row in the members list. Your
address comes from your Steam id, so it is the same every time unless two members
would collide.

## What it changes on your machine

While you are on the LAN:

- one adapter (`porthole0`) with one address on the shared subnet
  (`10.99.0.x` by default);
- the firewall lets traffic in on that adapter;
- with "Default virtual LAN for discovery" on (the default), LAN-discovery broadcast and multicast
  go to the virtual LAN instead of your real one. See below.

It never changes your default route or DNS, so your other VPNs keep working. When
you leave the LAN, the host turns it off, or you leave the lobby, the network code
exits and all of it is undone.

## Security

A virtual LAN is a real LAN: every member can reach every program listening on
your PC, the way a stranger plugged into your switch could. File sharing, remote
desktop and remote administration are what such a stranger would try, and in a
public lobby anyone who finds the lobby can be that stranger.

So the network code puts a firewall on the virtual adapter, and only there; your
real network is not touched. Its settings are in the addon manager:

- **Firewall on the virtual LAN**, on by default. Under it, four presets, each on
  or off as a whole, with what it covers listed beneath it:
  - file sharing and printers: SMB, NetBIOS, rpcbind, NFS, AFP, rsync, FTP, TFTP,
    IPP, LPD, JetDirect;
  - remote control and admin: Remote Desktop, VNC, Apple Remote Desktop, SSH,
    Telnet, WinRM, MS-RPC;
  - name spoofing: LLMNR and NetBIOS name queries, which a member could answer
    for any name your PC looks up and collect your Windows credentials with;
  - databases and dev services: SQL Server, MySQL, PostgreSQL, Redis, memcached,
    Elasticsearch, CouchDB, Cassandra, Docker, SNMP, UPnP, WS-Discovery. Most of
    these accept anyone who can reach them, and several are a shell for whoever
    does.
- **Your rules**: block more ports, allow a port a preset blocks, or name a
  program instead of ports: "allow game.exe" covers whatever that game listens
  on, and follows it as it opens and closes ports (Porthole rescans every few
  seconds while you are on the LAN). An allow rule is an exception whatever its
  position, and replies to connections your PC opened always get back in.
- **Block everything else**, off by default: only your allow rules (and ping)
  get in. For a lobby where you know exactly which game is played.

Every port in a preset was checked against where games live. None of these are
touched: the Valve range 27000 to 27100 (Source and GoldSrc servers, Steam,
Remote Play on 27031 to 27037), Blizzard's 6112 to 6119 and Diablo II's 4000,
DirectPlay's 2300 to 2400, 6073 and 47624 (the pre-2005 generation of LAN games:
Age of Empires, Blade of Darkness, Stronghold, Total Annihilation and the like),
the Westwood games' 1234 to 1237 and CnCNet's 8054 (Red Alert 2, Tiberian Sun),
Unreal's 7777 to 7779, Quake's 26000 and 27910 to 27965, Doom's 666, Call of
Duty's 28960, Halo's 2302, Worms Armageddon's 17011, Rise of Nations' 1077 and
5120 to 5300, Minecraft's 25565 and 19132, Terraria's 7777, Valheim's 2456 to
2458, Factorio's 34197, Stardew's 24642, Xbox Live's 3074, SSDP 1900 and mDNS
5353 (discovery; mDNS can be spoofed too, but games and Macs need it). MongoDB
(27017) is not in the list for that reason: it sits inside the Valve range.
Tools that authenticate their peers (Parsec, Sunshine, TeamViewer, Syncthing,
Plex) are left alone as well; add a rule if you want them off the LAN. A game
that uses IPX (the original Red Alert 2 on a LAN, say) needs its UDP patch or
CnCNet; Ethernet frames of any kind cross the virtual LAN, but IPX is not IP and
the firewall never sees it.

Before you join, Porthole shows what you are joining: how many members, whether
the lobby is public, and what the firewall is set to. The host gets the same
reminder when turning the LAN on. Keep a LAN lobby to people you trust; the
firewall narrows the exposure, it does not make a stranger safe.

On Linux the rules are an iptables chain on the adapter; on Windows, Windows
Firewall rules scoped to the LAN's subnet; on macOS, a pf anchor. They go away
when you leave.

## Default virtual LAN for discovery

A LAN game finds servers by shouting to every machine on the network: a broadcast
to 255.255.255.255, or a multicast group. Your PC sends those out of one adapter,
the one the operating system prefers, which is your real one. Without help, a game
on the virtual LAN would shout into your living room and hear nothing back.

With it on, the network code routes the broadcast and multicast addresses into the
virtual adapter for as long as you are on the LAN (on Windows it also makes the
adapter the preferred one), so the shouts reach the lobby. Games that ask by IP
address work either way; most "LAN" server lists do not, which is why it is on by
default.

The cost: while you are on the LAN, discovery on your real LAN pauses. Printers,
media players and other local games stop answering until you leave. Nothing else
about your network changes. Turn it off in the addon's settings if you would rather
type the host's address into the game yourself.

## MTU

Frames travel inside the tunnel, so the adapter's MTU is smaller than the 1500 a
direct connection would have. The default, 1064, makes every frame one tunnel
packet, the best on a lossy link. Linux and Windows switch IPv6 off on an adapter
under 1280, so raise it to 1280 or more if a game finds others over IPv6 (rare:
older games use IPv4 or IPX). Up to 1500 gives a little more throughput on a clean
link.

## Platform notes

- Linux: no driver needed. The system needs a way to ask for administrator
  rights (polkit with an agent, as any desktop has). On a Steam Deck that means
  desktop mode with a password set.
- Windows: the first start installs the TAP-Windows driver that comes inside the
  package (the one OpenVPN uses, signed by OpenVPN Inc.) and creates one adapter
  named `porthole0`. Both stay for the next time; the adapter shows as unplugged
  while you are off the LAN. Other TAP adapters on the machine are never touched.
  Windows may ask once whether the new network is private or public; either
  answer works, the network code adds its own firewall rule.
- macOS: no driver needed either, but macOS has no Ethernet-level adapter without a
  kernel extension, so a Mac joins at the IP level (a `utun` device). The network
  code wraps its packets in frames and answers ARP for it, so to everyone else it is an
  ordinary member. Everything over IP works, including discovery; only games that
  speak Ethernet itself (IPX-era titles) do not see a Mac. The adapter's name is
  whatever `utun` number is free; `porthole0` is not used there.

## Settings

| key | default | meaning |
|---|---|---|
| `lan` | `on` | the lobby switch, set from the lobby settings |
| `subnet` | automatic | the shared subnet |
| `mtu` | `1064` | the adapter's MTU, 576 to 1500 |
| `lan_discovery` | `on` | steer broadcast and multicast into the virtual LAN |
| `mode` | `auto` | `auto` (Ethernet where the OS has it, IP on macOS), `l2`, or `l3` (IP only, a tun on Linux) |
| `firewall` | `on` | the firewall on the virtual adapter (see Security) |
| `firewall_rules` | the four presets on | the presets and your own rules |
| `firewall_allow_only` | `off` | block everything not in an allow rule |

Change them in the addon manager; they apply the next time the network code starts.

## Translations

`lang/english.toml` holds every string the addon shows. A copy named after a
Steam language code (`german.toml`, `russian.toml`, ...) with translated values is
picked up for that language; anything missing falls back to English.

## Files

    addon.toml           manifest: what the addon may run and change
    main.luau            addresses, the lobby switch, the join button, the network code
    lang/                strings, one file per language
    bin/<os>-<arch>/  the network library for each platform, run by Porthole itself
    bin/macos-universal/  one library for Apple silicon and Intel Macs
    bin/windows-x86_64/driver/  the TAP-Windows driver and its licence
