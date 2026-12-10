# Zeron

在本机管理编码 Agent，也可以通过经过认证的 WSS 连接 Headless Engine。

*[English](README.md) | 简体中文 | [한국어](README.ko.md) | [日本語](README.ja.md) | [Español](README.es.md)*

![Zeron 桌面应用](docs/media/readme/app-screenshot.jpg)

## 桌面应用

桌面包沿用以下上游格式。当前 Fork 在 Docker 中构建和测试，见[开发容器说明](.fork/PHASE-0.md)。

- **macOS**（Apple 芯片，macOS 13+）— `zeron-<version>-macos-arm64.dmg`
- **Windows** — `zeron-<version>-windows-x86_64-setup.exe`
- **Linux** — `zeron-<version>-linux-<arch>.tar.gz`，解压后运行里面的 `install.sh`

不用账号，也不用联网，会话就存在这台设备上。桌面应用基于 [zgx](https://zgx.zeron.sh) 构建（原生 Rust 与支持热重载的 Luau 界面，支持插件、模板和主题），并会自动更新。

## 无界面运行

运行编译产物 `zeron-engine headless`，用 `zeron-engine status` 查看本地 IPC 状态。需要跨网络访问时，参见 [WSS 直连配置](.fork/PHASE-1.md)。

## 赞助

感谢 [The Context Company](https://www.thecontextcompany.com/) 对 Zeron 的赞助。你也可以[通过 GitHub 成为赞助者](https://github.com/sponsors/zeronsh)，资助 Zeron 的开发。

---

想参与开发，或者好奇它怎么跑起来的？[Ask DeepWiki](https://deepwiki.com/zeronsh/zeron)，阅读 [ARCHITECTURE.md](ARCHITECTURE.md)，或查看 [CONTRIBUTORS.md](CONTRIBUTORS.md) 和 [apps/zgx/README.md](apps/zgx/README.md)。

采用 [MIT License](LICENSE)。
