# Zeron

Manage coding agents on your machine, or reach a Headless Engine over authenticated WSS.

*English | [简体中文](README.zh-CN.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | [Español](README.es.md)*

![Zeron desktop app](docs/media/readme/app-screenshot.jpg)

## Desktop app

Desktop packages use the upstream formats below. This fork is currently built and tested in Docker. See the [build environment](.fork/PHASE-0.md).

- **macOS** (Apple silicon, macOS 13+) — `zeron-<version>-macos-arm64.dmg`
- **Windows** — `zeron-<version>-windows-x86_64-setup.exe`
- **Linux** — `zeron-<version>-linux-<arch>.tar.gz`, then run its `install.sh`

No account or network connection is needed; sessions stay on your device. The desktop app is built on [zgx](https://zgx.zeron.sh) (native Rust with a hot-reloading Luau UI supporting plugins, templates, and themes) and updates itself.

## Headless Engine

Run the built engine with `zeron-engine headless`. Use `zeron-engine status` to inspect its local IPC connection. [Configure WSS access](.fork/PHASE-1.md) when a client needs to reach the host over the network.

## Sponsors

Thank you to [The Context Company](https://www.thecontextcompany.com/) for sponsoring Zeron. You can help fund Zeron's development too by [becoming a sponsor on GitHub](https://github.com/sponsors/zeronsh).

---

Developing or curious how it works? [Ask DeepWiki](https://deepwiki.com/zeronsh/zeron), read [ARCHITECTURE.md](ARCHITECTURE.md), or see [CONTRIBUTORS.md](CONTRIBUTORS.md) and [apps/zgx/README.md](apps/zgx/README.md).

Licensed under the [MIT License](LICENSE).
