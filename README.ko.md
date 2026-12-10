# Zeron

로컬에서 코딩 에이전트를 관리하고 인증된 WSS로 헤드리스 엔진에 연결할 수 있습니다.

*[English](README.md) | [简体中文](README.zh-CN.md) | 한국어 | [日本語](README.ja.md) | [Español](README.es.md)*

![Zeron 데스크톱 앱](docs/media/readme/app-screenshot.jpg)

## 데스크톱 앱

데스크톱 패키지는 아래 업스트림 형식을 사용합니다. 이 포크는 [Docker 환경](.fork/PHASE-0.md)에서 빌드하고 테스트합니다.

- **macOS** (Apple Silicon, macOS 13+) — `zeron-<version>-macos-arm64.dmg`
- **Windows** — `zeron-<version>-windows-x86_64-setup.exe`
- **Linux** — `zeron-<version>-linux-<arch>.tar.gz`의 압축을 풀고 안에 있는 `install.sh` 실행

계정이나 네트워크 연결이 필요 없으며, 세션은 사용 중인 기기에 저장됩니다. 데스크톱 앱은 [zgx](https://zgx.zeron.sh)(플러그인, 템플릿, 테마를 지원하는 네이티브 Rust + 핫 리로드 Luau UI)로 빌드되었으며 자동으로 업데이트됩니다.

## 헤드리스 실행

빌드한 엔진을 `zeron-engine headless`로 실행하고 `zeron-engine status`로 로컬 IPC 상태를 확인합니다. 네트워크 연결은 [WSS 설정](.fork/PHASE-1.md)을 참고하세요.

## 후원

Zeron을 후원해 주신 [The Context Company](https://www.thecontextcompany.com/)에 감사드립니다. [GitHub에서 후원자가 되어](https://github.com/sponsors/zeronsh) Zeron 개발을 지원하실 수도 있습니다.

---

개발에 참여하고 싶거나 동작 방식이 궁금하다면 [Ask DeepWiki](https://deepwiki.com/zeronsh/zeron), [ARCHITECTURE.md](ARCHITECTURE.md), [CONTRIBUTORS.md](CONTRIBUTORS.md), [apps/zgx/README.md](apps/zgx/README.md)를 확인하세요.

[MIT License](LICENSE)로 배포됩니다.
