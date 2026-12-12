# Rustcraft

An original Rust voxel sandbox and multiplayer prototype. It creates a finite procedural block world, supports first-person exploration and construction, and lets players share a world through a dedicated UDP server.

This is an evolving game project, not a feature-complete Minecraft replacement. It is not affiliated with Mojang or Microsoft and uses its own code, network protocol, and color-based block visuals.

## Features

- Procedural island terrain, hills, trees, and six block types
- First-person movement, jumping, block collision, mining, and placement
- Inventory stacks and recipes for planks, sticks, crafting tables, and pickaxes
- Health, hunger, starvation, regeneration, food, and respawning
- Passive cows and pigs plus hostile zombies and skeletons
- Dedicated online server with player movement, chat, combat, crafting, and synchronized edits
- Server-side world and player progress saves, restored when the same player name rejoins
- Self-hosted server directory and in-game server browser
- GitHub Actions compiles the workspace on Windows and Linux

## Run

Install the stable Rust toolchain from [rustup.rs](https://rustup.rs/).

### Download for Windows

Download the latest **Rustcraft-Windows-x64.zip** from [GitHub Releases](https://github.com/Aziz24666/minecraft-rust-clone/releases), extract it, and run `rustcraft.exe` for a local single-player world. The ZIP also includes the game server and directory executables plus a Windows setup guide. No Rust installation is needed to run the packaged executables.

To make a server list available, start the directory service:

```sh
cargo run --release -p rustcraft-directory -- --bind 0.0.0.0:27600
```

Start a dedicated game server and advertise its reachable address:

```sh
cargo run --release -p rustcraft-server -- --bind 0.0.0.0:25565 --directory 127.0.0.1:27600 --public-address 127.0.0.1:25565 --server-name "My Server"
```

The server writes world edits and player progress to `rustcraft-world.json` in its working directory. Set `--world-save path/to/world.json` to choose another save file. The server saves periodically and when stopped with Ctrl+C.

Start the client:

```sh
cargo run --release -p rustcraft-client -- --directory 127.0.0.1:27600 --name Alex
```

Press **M** to open the server browser. The directory and game server must be reachable by the players. For internet play, expose TCP port `27600` for the directory and UDP port `25565` for the game server, then set `--public-address` to the server's public `host:port`. Players can also skip the browser and connect directly with `--connect host:25565`.

The directory is self-hosted; the repository does not operate a public matchmaking service. The directory only lists servers and does not provide NAT traversal. Player progress is keyed by player name and is not an authenticated account system.

## Controls

| Input | Action |
| --- | --- |
| WASD | Move |
| Mouse | Look |
| Space | Jump |
| Left mouse | Mine a block |
| Right mouse | Place the selected block from inventory |
| Middle mouse | Attack the creature under the crosshair |
| 1–6 | Select a block stack |
| C, then 1–5 | Craft the recipe shown in the crafting panel |
| F | Eat available food |
| M, arrows, Enter | Browse and join a listed server |
| Enter | Open or send chat |
| Escape | Close chat or the server browser |

Mining blocks adds them to inventory. Crafting pickaxes improves creature damage. Hunger falls over time; eating restores it, and high hunger slowly heals the player.

## Current limits

The world is finite. The directory and server protocol are intended for small friends-and-family sessions and do not implement account authentication, encrypted transport, NAT traversal, a mod API, advanced lighting, redstone-like logic, or the full set of Minecraft systems.

## Build

GitHub Actions runs `cargo build --workspace --all-targets` for Windows and Linux on pushes and pull requests.
