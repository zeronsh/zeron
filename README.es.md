# Zeron

Administra agentes de código en tu equipo o conéctate al motor headless por WSS autenticado.

*[English](README.md) | [简体中文](README.zh-CN.md) | [한국어](README.ko.md) | [日本語](README.ja.md) | Español*

![App de escritorio de Zeron](docs/media/readme/app-screenshot.jpg)

## App de escritorio

Los paquetes de escritorio utilizan los formatos originales que se indican a continuación. Este fork se compila y se prueba en el [entorno Docker](.fork/PHASE-0.md).

- **macOS** (Apple silicon, macOS 13+) — `zeron-<version>-macos-arm64.dmg`
- **Windows** — `zeron-<version>-windows-x86_64-setup.exe`
- **Linux** — `zeron-<version>-linux-<arch>.tar.gz` y luego ejecuta el `install.sh` que incluye

No necesitas cuenta ni conexión a internet; las sesiones se quedan en tu dispositivo. La app de escritorio está construida sobre [zgx](https://zgx.zeron.sh) (Rust nativo con interfaz Luau de recarga en caliente, plugins, plantillas y temas) y se actualiza sola.

## Motor headless

Inicia el motor compilado con `zeron-engine headless` y consulta la conexión IPC local con `zeron-engine status`. Para acceder por red, consulta la [configuración de WSS](.fork/PHASE-1.md).

## Patrocinadores

Gracias a [The Context Company](https://www.thecontextcompany.com/) por patrocinar Zeron. Tú también puedes ayudar a financiar el desarrollo de Zeron [convirtiéndote en patrocinador en GitHub](https://github.com/sponsors/zeronsh).

---

¿Quieres contribuir o te interesa saber cómo funciona? [Pregúntale a DeepWiki](https://deepwiki.com/zeronsh/zeron), lee [ARCHITECTURE.md](ARCHITECTURE.md) o consulta [CONTRIBUTORS.md](CONTRIBUTORS.md) y [apps/zgx/README.md](apps/zgx/README.md).

Publicado bajo la [licencia MIT](LICENSE).
