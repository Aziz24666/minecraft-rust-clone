# Rustcraft

A small, original Rust voxel sandbox and multiplayer prototype. It builds a block world from procedural terrain, draws it in 3D, and lets players explore and edit the same world through a dedicated UDP server.

This repository is a starting point for a larger game project. It does not implement every feature of Minecraft and is not affiliated with Mojang or Microsoft. It uses its own code, protocol, and simple color-based block visuals.

## Current features

- Procedural island terrain with hills, stone, soil, sand, and scattered trees
- First-person 3D movement, mouse look, jumping, and block collision
- Six selectable block types, block mining, and block placement
- Multiplayer player movement, chat, and synchronized world edits
- Dedicated server with a 16-player limit and basic packet/edit validation
- GitHub Actions builds the client and server on Linux and Windows

## Build and run

Install a current stable Rust toolchain from [rustup.rs](https://rustup.rs/).

Start a server in one terminal:

```sh
cargo run --release -p rustcraft-server -- --bind 0.0.0.0:25565
```

Start a client in another terminal:

```sh
cargo run --release -p rustcraft-client -- --connect 127.0.0.1:25565 --name Alex
```

For LAN or internet play, allow UDP traffic on port `25565` and connect to the host's address. There is no matchmaking service. The server keeps edits in memory, so they reset when it stops.

## Controls

| Input | Action |
| --- | --- |
| WASD | Move |
| Mouse | Look |
| Space | Jump |
| Left mouse | Mine the block under the crosshair |
| Right mouse | Place the selected block |
| 1–6 | Select grass, dirt, stone, sand, wood, or leaves |
| Enter | Open or send chat |
| Escape | Close chat |

The client starts in a playable local world when no server is reachable, but multiplayer features require a running server.

## Build checks

GitHub Actions runs `cargo build --workspace --all-targets` for Windows and Linux on pushes and pull requests.

## Next steps

The prototype has a finite world and a basic network protocol. Larger milestones include saved worlds, chunk streaming and meshing, richer terrain and biomes, a real inventory and crafting system, survival rules, creatures, lighting and weather, redstone-like logic, and hardened server identity and permissions.
