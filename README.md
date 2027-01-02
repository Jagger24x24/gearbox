<p align="center"><img src=".github/assets/banner.jpg" alt="Gearbox: Trackmania physics, tick for tick" width="100%"></p>

[![Release](https://img.shields.io/github/v/release/Mergemat/gearbox?include_prereleases)](https://github.com/Mergemat/gearbox/releases)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)

# Gearbox — Trackmania 2020 Physics Engine

Gearbox is an open-source Trackmania 2020 physics engine and standalone
simulator written in Rust. It runs deterministic TM2020 races at 100 Hz
using a map file and the packs from your game installation, without
launching the game.

Use Gearbox to analyze replays, search for faster inputs and compare
tool-assisted speedruns (TAS) in the editor.

- **Engine.** Car, collision, water and race rules at 100 ticks per second,
  deterministic, with savestates and forks.
- **World builder.** Builds a race from a `.Map.Gbx` and the game's packs:
  blocks, items, triggers, moving bodies and the four cars.
- **Search.** Finds inputs that reach goals sooner: checkpoints, positions,
  speeds, whole routes.
- **Editor.** A macOS app to drive, scrub, set goals, run searches and compare
  runs against replays and ghosts.
- **Player.** Load a map and drive it with the keyboard or a controller, drawn with
  the models, textures, skies, light, car skin, fonts and menus in your packs, on
  Linux, Windows and macOS.
- **GBX.** Reads maps, replays and ghosts, and the game's packs.

## Fair play

Gearbox runs offline. It never touches the game process, and it is not a
tool for leaderboards: runs made with it don't belong on them.

## Install

Download the latest build from
[Releases](https://github.com/Mergemat/gearbox/releases):

- `gearbox-<version>-<platform>`: the command-line tool for macOS, Linux and Windows.
- `Gearbox-<version>-macos-arm64.zip`: the editor for Apple silicon Macs. The
  app isn't notarized: the first time, right-click it and choose **Open**.

You need Trackmania 2020 installed. Gearbox reads its packs; nothing else
from the game.

## Build from source

```sh
git clone https://github.com/Mergemat/gearbox && cd gearbox
cargo run --release -p gearbox-cli -- setup
```

`setup` finds your Trackmania install (Ubisoft Connect, Epic, Steam, Proton
and the usual Wine setups) and remembers it. If it's somewhere else:

```sh
cargo run --release -p gearbox-cli -- setup --game "/path/to/Trackmania"
```

The Rust toolchain version is pinned in `rust-toolchain.toml`; `rustup`
installs it on first build.

## Use

```sh
gearbox map MyMap.Map.Gbx                 # blocks, items and waypoints
gearbox replay MyRun.Replay.Gbx           # replay summary
gearbox replay-inputs MyRun.Replay.Gbx run.txt
gearbox golden check                      # the engine against the reference traces in tests/golden
```

`gearbox --help` lists every command.

The player:

```sh
cargo run --release -p gearbox-player                     # start at the home screen
cargo run --release -p gearbox-player -- MyMap.Map.Gbx    # drive this one
```

| | Keyboard | PS5 controller |
|---|---|---|
| Accelerate, brake | Up, Down or W, S | R2, L2 or Cross, Square |
| Steer | Left, Right or A, D | Left stick or D-pad |
| Respawn, restart | Enter, Delete | Triangle, Circle |
| Camera | 1, 2, 3 or C | R1 |
| Everybody's times | Tab | L1 |
| Pause | Esc | Options |

The first start asks for your name and country. Settings > Gearbox changes them.
Other controllers use the buttons in the same places. F11 is full screen.
Before the first checkpoint a respawn starts the race again.

PLAY > LOCAL > PLAY A TRACK opens the track browser with your Trackmania maps and
downloads. Type there to search in all folders. AGAINST REPLAY does the same
for replays, and races against the one you choose. HOTSEAT lets two to
eight players take turns with one controller. SPLITSCREEN
lets two or four drive at once, in the game's own modes: the controllers
belong to the first players, and the keyboard to the next one. LOCAL NETWORK drives with
others on the same network: open a server for up to 16 players, or join one. It finds Gearbox servers and
Trackmania dedicated servers by itself; if a firewall hides one, type its address (port 2350, TCP
and UDP). Trackmania can't join Gearbox's own server. To play with it too, unpack Nadeo's free dedicated
server into `gearbox/trackmania-server` in your data folder and choose ... AND WITH TRACKMANIA: Gearbox then
starts that server with your track. Your best run
drives along as a ghost. The player only counts runs driven in it, and keeps the best ones as inputs in `gearbox` in your data folder (`~/.local/share` on Linux). SAVE REPLAY
after a finish writes a `.Replay.Gbx` file with the map inside to `gearbox/replays`, which AGAINST
REPLAY lists too. The file says that Gearbox made it and that it can't be validated. The menus show your own car skin and suit.

The game's music plays in the menus and on the track, once you turn it up in the settings.

CREATE has the GARAGE, with the skins in the game's `Skins/Models/CarSport` folder and the look of
your driver.

The menus and the races are the game's own: Gearbox runs the ManiaScript in your packs, so everything over the
track, the pause, the table of times and the rules of each mode look and work as in Trackmania. That includes
the ghosts for the medals of a campaign, splitscreen, hotseat and races on the local network, where the host
finds the next track under ADVANCED OPTIONS > MANAGE SERVER in the pause. The settings are the game's
too, without what would do nothing here and with a Gearbox tab for the rest. The garage and the list of
servers on the local network are Gearbox's own pages, and the editors and online rooms can't be opened. Medals, and the campaign tracks that they unlock, come from your times in Gearbox.

PLAY and CLUBS also show what is on Nadeo's servers, to look at and to drive alone: the track of the day,
weekly tracks, all seasonal campaigns, club campaigns, the tracks of online rooms, cups, rankings and the
world's records, which appear beside the medals during a race too. Where the game shows club tags,
you see those that players wear, but can't change your own. This needs a
[service account](https://www.trackmania.com/player/service-account) in the file `tm_service.env` in your
home folder, or in the one that `GEARBOX_SERVICE_ACCOUNT` names:

```sh
USER=the account's login
PASS=its password
API_ID=the identifier of an application
API_SECRET=its secret
```

Gearbox only reads: it never sends times or changes anything, and asks at most twice a second. That is also why
the menus show no trophies and no global rank. The account
belongs to your Ubisoft account, so keep the file to yourself (`chmod 600 ~/tm_service.env`). The last
two lines are optional: they show the names of players, and come from an application that you register at
[api.trackmania.com](https://api.trackmania.com). Downloaded tracks are kept in
`gearbox/nadeo` in your cache folder, at most 100.

### Your own server

`gearbox server` takes the place of Nadeo's servers for you and your friends, with accounts, records and
rankings for the tracks of the season, those for learning and your own. Runs are sent to it after a finish,
and it drives each one again: only a finish that it reaches itself counts, so times can't be made up.
Nothing is sent to Nadeo, and nothing is asked there while a server is set. Trackmania can't use it.

```sh
cargo run --release -p gearbox-cli -- server                    # for this computer
GEARBOX_SERVER_PASSWORD=secret cargo run --release -p gearbox-cli -- server --listen 0.0.0.0   # for others too
```

The computer of the server needs Trackmania's packs as well. Everybody who plays writes the address into
`gearbox/server.env` in their settings folder (`~/.config` on Linux), or into the file that `GEARBOX_SERVER` names:

```sh
ADDRESS=http://192.168.1.2:8340
PASSWORD=secret
```

A phone needs the same file, in the app's own folder:

```sh
adb push server.env /sdcard/Android/data/dev.gearbox.player/files/kept/config/gearbox/
```

The name and the region from the settings make the account, and names are taken once. The key to it stays in
`gearbox/server-accounts.json` in the data folder; without that file the account is lost. Best runs from before are sent at the
next start. `http://` only works within your own network, as the key could be read on the way: over the
internet, put a proxy with `https://` in front of the server.

The server keeps everything in `gearbox/server` in the data folder. Each folder with tracks in its `tracks`
folder is a campaign under PLAY > SOLO > LIBRARY, after the server is started again.

The menus show what else there is:

- **Ghosts:** choose somebody in the list of records to race or watch them. The server sends their inputs, which your
  computer drives again.
- **Club:** everybody is a member of the club "This server", with its campaigns, rooms and cups. `--club NAME` calls it
  something else.
- **Club tag:** the button with the tag on the club's page puts `[HERE]` in front of your name, on your profile and in the
  scores table, for others in a room too. The same button takes it off. `--tag '$f80OWL'` makes it another one, with colors as in names.
- **Rooms:** up to 16 players drive together, on the track of the day, on the season or on a campaign of yours. A room
  opens when somebody joins and closes when it was empty for two minutes. Those with many tracks go on to
  the next one every five minutes.
- **Track of the day:** Nadeo's with `--find` and a service account, else one of the season's.
- **Chat and watching:** in rooms and on Gearbox's servers on your network, T or the CHAT button on a phone opens the
  chat. SPECTATOR in the pause menu takes your car off the track to watch the others; steer to go from one to
  the next. Neither works on Trackmania's dedicated servers.
- **Cup of the day:** when the track of the day comes out, and eight and sixteen hours later, its room is a cup for ten
  minutes. The fastest wins, and there are no knockout rounds. LIVE > EVENTS keeps the results.

Rooms use the 16 ports after the server's own, 8341 to 8356, over TCP and UDP. Open those too if a firewall is in
the way. A proxy with `https://` doesn't pass them on, so they have to be reachable under the same name. Only who
got a ticket from the server comes in, but what happens in a room isn't encrypted. Browsers can't join rooms.

With `--find` the server also looks for tracks that it doesn't have, once somebody plays them: on Nadeo's servers
if it has a service account in `tm_service.env`, and on TrackmaniaExchange if there is none or the track
isn't there. It keeps up to 1000 of them in its `found` folder, and searches at most 200 times an hour.
With the service account the menus also show all seasonal campaigns, the weekly tracks, the track of the day and
Nadeo's clubs and events, with your server's own records and rankings. Rooms of other clubs are only shown, not joined. In a browser you see the rankings, but its runs aren't sent.

Openplanet plugins run in the player, on the desktop and in a browser. F3 opens Openplanet's menus, with
the Plugin Manager and the other plugins that come with your installation of Openplanet. The Plugin Manager
installs plugins from openplanet.dev; the settings show why a plugin can't run: those that need
the game's memory, Nadeo's servers or the map editor don't. The player has its own plugins folder,
`gearbox/openplanet` in your data folder, and never changes Openplanet's.
Openplanet > Copy my plugins from Trackmania brings over the ones you have there.
Settings > Gearbox turns all plugins off.

ManiaExchange can browse, play and download tracks. Plugins can only read from the exchange
sites, `openplanet.dev`, `api.github.com` and `assets.xk.io`, where Modless Skids gets its pictures.
Tracks played from the exchange are kept in Gearbox's data folder. Its download button puts them in
Trackmania's `Maps/Downloaded`, where plugins can add files but never change any.
Modless Skids changes the marks and smoke of the tires here too.

Signs can show pictures that a map's author keeps on a website. The player downloads them when the
map loads, from any public site that the map names, and only keeps files with the checksum in the map.
Settings > System > Custom signs turns this off.

Settings > Gearbox also makes the picture cheaper for slow graphics cards. Render resolution counts most: the
race is drawn smaller, while its texts stay sharp. Antialiasing, shadows, ambient occlusion, plants and clouds can
be off, and a frame rate limit keeps a device cool.

Settings > Gearbox > Ray tracing adds soft shadows, light that bounces between surfaces, glowing lamps and
reflections of the track and the cars. It needs a graphics card with ray tracing, takes up to twice as
long per frame, and is off at first. Splitscreen and the browser always draw without it.

The settings change these keys and buttons, the stick, the sound, the picture and
the color of the snow, rally and desert cars, once you apply them.
Building on Linux needs the headers of libudev (`libudev-dev` or `systemd-devel`)
and ALSA (`libasound2-dev` or `alsa-lib-devel`). The windows of the plugins need a C++ compiler.

The editor:

```sh
cargo run --release -p gearbox-editor                     # run it
cargo run --release -p gearbox-editor -- bundle --install # install Gearbox.app in ~/Applications
```

## Play in a browser

The player also runs in Chrome and Edge, with Openplanet plugins. It reads the game's files from a server
on the same computer, from a smaller copy of your packs (about 1.1 GB instead of 6.8 GB). Pictures and models
in it lose a little detail that is hard to see; the physics doesn't change.

```sh
gearbox web pack                # once, and after updates of the game; ffmpeg makes the music smaller
apps/player/web/build.sh        # builds the page; the script tells what it needs
gearbox web serve               # then open http://localhost:8321
```

Browsers don't let a page read most other sites, so the server fetches what plugins ask for, only from the
sites they may read, and keeps the answers in `gearbox/web` in your cache folder: pictures for 30 days, the
rest for five minutes. It also asks Nadeo's servers for the page, which never sees the service account. The page needs `clang` for the windows of the plugins.

The server answers only this computer, and shares your maps, replays and skins read-only. The game's files
belong to Nadeo: don't put them on a public server.

## Play on an Android phone

The app needs Android 11 and a 64-bit phone with Vulkan. It has none of the game's files, which come over a USB
cable from a computer with Trackmania:

```sh
rustup target add aarch64-linux-android
sdkmanager "ndk;30.0.16248370" "platforms;android-36" "build-tools;36.0.0"
sh apps/player/android/build.sh                    # makes target/android/gearbox-player.apk
adb install -r target/android/gearbox-player.apk
gearbox web pack                                   # makes the game's assets small, once
gearbox android copy                               # about 4 GB: the assets, your maps, replays, skins and plugins
```

The arrows on the left steer, all the way at their middle and less between them. The pedals are on the right, under
the buttons for the camera, the pause, restarting and respawning. OPENPLANET opens Openplanet's menus, on the track
too, and "Close" in their bar or the phone's own way back closes them. In menus a finger is the mouse: tap to
choose, move up and down to scroll. KEYBOARD brings the phone's keyboard, for example to search.

Rooms and servers on your network need `Trackmania.exe` on the phone, which `gearbox android copy` brings along. Run
it again if you copied the files before it did.

Controllers work over Bluetooth and USB. While one drives, the arrows and pedals go away until you touch the screen.
The race is drawn in half of the screen's resolution and with at most 60 frames per second there, unless
Settings > Gearbox says otherwise.

## Crates

| Crate | |
|---|---|
| `gearbox-engine` | the physics: car, collision, water, race rules, sessions |
| `gearbox-world` | builds a session from a map and the game's packs |
| `gearbox-gbx` | maps, replays, ghosts and their inputs |
| `gearbox-packs` | the game's packs: blocks, items, materials, cars |
| `gearbox-run` | input timelines and playback of replays and ghosts |
| `gearbox-net` | driving network inference and observations |
| `gearbox-lan` | races on a local network: the client, which also joins Trackmania's dedicated server, our server, and starting Trackmania's |
| `gearbox-search` | the editor's optimizer and setup sweeps |
| `gearbox-render` | the 3D view: pack visuals, cars, cameras and the wgpu renderer |
| `gearbox-platform` | files, threads and clocks, on computers and in browsers |
| `gearbox-trace` | reference traces and the per-tick comparison |
| `gearbox-cli` | the `gearbox` command |
| `gearbox-player` | the player |
| `gearbox-editor` | the editor (macOS) |

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[GPL-3.0-or-later](LICENSE). The GBX and pack readers build on
[GBX.NET](https://github.com/BigBang1112/gbx-net) (MIT).

Trackmania is a trademark of Ubisoft Nadeo. Gearbox isn't affiliated with or
endorsed by Ubisoft or Nadeo.
