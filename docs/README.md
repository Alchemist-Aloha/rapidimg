# rapidimg documentation

| Document | For |
| --- | --- |
| [specs.md](specs.md) | Product specification (source of truth for behavior) |
| [architecture.md](architecture.md) | Modules, threading, decode pipeline, cache, rendering |
| [development.md](development.md) | Toolchain, building, testing, logging, checklists, GUI testing, egui notes |
| [configuration.md](configuration.md) | `rapidimg.toml` reference, settings page, keybindings, theming, env vars |
| [packaging.md](packaging.md) | CI jobs, release process, pacman/deb/AppImage |
| [benchmarks.md](benchmarks.md) | Launch and decode timings vs imv, swayimg, koko |
| [decisions.md](decisions.md) | Why the code differs from the spec, and other trade-offs |
| [../CHANGELOG.md](../CHANGELOG.md) | User-visible changes per release |

API docs: `cargo doc --no-deps --document-private-items --open`.
