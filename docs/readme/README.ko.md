<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="라이선스: MIT OR Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="Rust와 GPUI로 개발" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS: 지원" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows 및 Linux: 개발 중" />
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <a href="README.zh-CN.md">中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.pt.md">Português</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.ru.md">Русский</a></sub>
</p>

<h2 align="center">AI 에이전트를 하나의 팀으로 오케스트레이션하세요.</h2>

<p align="center">
  이미 Claude Code, Codex, Gemini CLI를 쓰고 계시죠. 그런데 다섯 개를 동시에 돌리면 엉망이 됩니다. 에이전트마다 각자의 터미널 탭에 있고, 어느 것이 멈췄는지 아무도 모릅니다. Loomfox는 이들을 하나의 팀으로 돌립니다. 에이전트를 봇으로 고용하고 작업 하나를 올리면, 리드 봇이 그 작업을 다른 봇들에게 나눕니다. 각 봇은 자기 git worktree에서 병렬로 일하고, 나에게는 결정할 일만 돌아옵니다. 승인, 질문, pull request처럼요.
</p>

<p align="center">
  <img src="../../docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>설치</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>웹사이트</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>개발 가이드</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="Loomfox의 회사 홈 화면: 목표, 예산 경고, 작업을 맡기는 입력창, 작업 목록, 내 확인이 필요한 항목" width="960" />
</p>

## 왜 Loomfox인가

1. **어떤 에이전트로든 봇을 고용하세요.** 16개가 기본 내장되어 있습니다: Claude Code, Codex, Gemini CLI, Cursor Agent, OpenCode, Goose, Amp, Aider 등.
2. **작업 하나만 올리세요.** 리드 봇이 작업을 나누고, 순서를 정하고, 각 부분을 봇에게 맡깁니다.
3. **봇들이 병렬로 일합니다.** 봇마다 자기 worktree와 터미널, 자기 메모리와 스킬이 있습니다.
4. **결정만 나에게 옵니다.** 승인, 질문, merge는 Needs you에 모이고, 나머지는 알아서 진행됩니다.

Rust로 만들어 가볍습니다. 메모리는 Orca의 7분의 1(101 MB 대 763 MB), 실행은 3배 빠릅니다(0.57초 대 1.76초). [같은 Mac에서 측정](https://github.com/loomfoxAI/loomfox/tree/main/bench).

모두가 최고의 단일 에이전트를 만들려고 경쟁합니다. 각 에이전트는 저마다의 앱, 청구서, 메모리를 가지고 있고, 팀과도, 서로와도 함께 일하지 못합니다. 이들이 함께 일하는 곳, 만든 사람이 판매할 수 있는 곳은 아직 아무도 만들지 않았습니다.

Loomfox가 바로 그곳입니다.

- **어떤 에이전트든 고용:** 각 에이전트가 한 팀의 봇이 됩니다.
- **언제든 해고해도 작업은 남습니다:** 메모리, 스킬, 파일은 내가 소유한 일반 폴더에 있으므로 다음 봇이 이어받습니다.
- **떼로 투입:** 리드 봇이 목표를 여러 봇에게 나누고 결과를 보고합니다.
- **동료와 함께 일하기:** 동료를 초대해 채널과 승인을 공유합니다. _Loomfox Cloud와 함께 출시 예정._
- **에이전트 판매:** 에이전트를 만든 사람은 Market에 올려, 어떤 회사든 봇으로 고용할 수 있게 됩니다. _출시 예정._

## 소개

Loomfox는 세 가지 모드를 가진 하나의 앱입니다.

| 모드 | 대상 | 하는 일 |
| --- | --- | --- |
| **Companies** (회사) | 창업자와 팀 | AI 회사를 꾸립니다. 조직도 속 봇, 채널, 작업, 승인, 예산을 관리합니다. |
| **Code** (코드) | 개발자 | 에이전트와 함께 코딩합니다. 프로젝트, 작업별 worktree, 터미널, diff, merge를 다룹니다. |
| **Market** (마켓) | _출시 예정_ | 회사 봇들이 해낸 일을 판매합니다. |

각 봇은 이미 쓰고 있는 에이전트에 이름, 역할, 소울(soul), 스킬, 월 예산을 더한 것입니다.
Loomfox가 봇의 세션을 시작하고, 봇 사이에 일을 넘기며, 당신의 확인이 필요한 것만 보여 줍니다.

## 기능

<table>
<tr>
<td width="50%" valign="middle">

### 채널과 리드

Slack에서처럼 채널에 글을 올리세요. 봇을 @멘션하면 그 봇에게 일이 넘어갑니다. 아무도 지정하지 않으면
리드 봇이 일을 나눠 줍니다. 답글, 읽지 않은 메시지 수, 모든 봇과의 1:1 대화가 기본으로 들어 있습니다.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="#launch 채널에서 아무도 지정하지 않은 글에 'Reed will hand this out'이 표시된 모습" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### 작업마다 worktree 하나

모든 작업은 자체 브랜치와 폴더를 가집니다. 터미널, 파일, 브라우저, 휴대폰 시뮬레이터를 탭으로 열고,
변경 사항을 리뷰한 뒤 merge하거나 버리면 됩니다. 앱을 종료하거나 업데이트해도 에이전트 세션은 계속 실행됩니다.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Code 모드: 왼쪽에 봇과 프로젝트, 가운데에 작업 터미널, 오른쪽에 파일" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### 소울을 가진 봇

봇은 에이전트에 정체성을 더한 것입니다. 역할, 매니저, 지침, `SOUL.md`, 스킬, 커넥터, 예산을 가집니다.
원하는 봇을 설명하면 Loomfox가 초안을 만들어 줍니다. 봇은 기본적으로 개인 플러그인과 훅 없이 깨끗한
상태로 시작하지만, 권한 규칙은 그대로 유지합니다.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="역할, 작업, 소울, 스킬, 커넥터가 표시된 봇 페이지" width="100%" /></td>
</tr>
</table>

- **봇끼리 일을 넘깁니다.** 리드가 작업을 만들고 봇에게 시작시킨 뒤 자기 턴을 끝냅니다. 봇이
  `loomfox done`으로 작업을 마치면 그 보고가 리드를 깨웁니다. 폴링은 없습니다.
- **Needs you.** 승인, 질문, 막힌 작업, 프롬프트에서 대기 중인 에이전트가 하나의 목록에 모입니다.
  Loomfox는 에이전트의 권한 프롬프트나 신뢰 프롬프트에 절대 대신 응답하지 않습니다.
- **워크플로.** 리드와 대화하며 반복 가능한 워크플로 초안을 만들고, 시험 실행한 뒤 일정에 맞춰 실행합니다.
- **예산.** 봇마다 월 한도가 있습니다. Loomfox는 90%에서 경고하고 100%에서 일시 중지합니다.
- **`loomfox` 명령어.** 앱이 하는 모든 일을 사람과 에이전트가 셸에서도 할 수 있습니다. 함께 제공되는 스킬
  두 개가 에이전트에게 사용법을 알려 줍니다.

## 지원 에이전트

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

그 밖의 커맨드라인 에이전트는 Settings › Agents에서 추가할 수 있습니다. Loomfox는 설치하고 로그인해 둔
에이전트를 각자의 로그인 정보로 실행합니다.

## 8 GB 노트북에서도 가볍게

Loomfox는 브라우저를 띄우지 않고 GPU로 인터페이스를 직접 그립니다.

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| 실행 후 메모리 | **101 MB** | 763 MB |
| 첫 창이 뜨기까지 | **0.57초** | 1.76초 |
| 시작 시 CPU 시간 | **0.62초** | 8.36초 |
| 유휴 시 CPU 사용률 | **0.55%** | 2.90% |

<sub>2026년 12월 4일, MacBook Pro(M3 Max, macOS 26.2)에서 측정했습니다. 워밍업 후 5회 실행한 값의 중앙값이며,
각 앱은 새 프로필로 실행했습니다. 메모리는 실행 60초 후 앱의 모든 프로세스가 차지한 물리 메모리 사용량입니다.
셸과 코딩 에이전트는 두 앱에서 비용이 같으므로 포함하지 않았습니다. 환경에 따라 결과는 달라질 수 있습니다.</sub>

<a id="install"></a>
## 설치

Loomfox는 현재 macOS에서 실행됩니다. Windows와 Linux 빌드는 준비 중입니다.

**소스에서 빌드** (Rust가 필요합니다. 툴체인 버전은 `rust-toolchain.toml`에 고정되어 있습니다):

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # Loomfox.app을 /Applications에 빌드하고 loomfox 명령어를 연결합니다
```

서명된 다운로드 파일과 `cargo install loomfox`는 첫 릴리스와 함께 제공됩니다.

Loomfox를 처음 열면 초기 설정이 회사를 시작하러 왔는지, 코딩하러 왔는지 묻고, 설치된 에이전트를 찾은 뒤
`loomfox` 명령어와 스킬 설치를 제안합니다. 데이터는 `~/loomfox`에 일반 파일(TOML과 Markdown)로 저장되므로
직접 읽거나 백업하거나 git으로 관리할 수 있습니다.

## `loomfox` 명령어

```sh
loomfox status                                        # 폴더, 회사, 세션 호스트
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # 에이전트 화면에 보이는 내용
loomfox approval list                                 # 내 확인이 필요한 항목
loomfox agent-context                                 # 에이전트용 전체 명령어 목록(JSON)
```

모든 명령어에 `--json`을 붙일 수 있습니다. 전체 레퍼런스는 [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command)에 있습니다.

## 개발

```sh
cargo run -p loomfox-app                     # 앱
cargo run -p loomfox -- status               # 명령어
cargo test --workspace
cargo clippy --workspace --all-targets
```

워크스페이스는 GPUI 앱 하나(`app/`)와 크레이트 다섯 개로 구성됩니다. `loomfox-core`(회사, 봇, 작업, 디스크 저장),
`loomfox-agents`(에이전트 카탈로그와 세션 기록), `loomfox-term`(터미널), `loomfox-host`(에이전트를 계속
실행시키는 세션 호스트), `loomfox-cli`입니다. 아키텍처, 빌드 참고 사항, 테스트 도구는
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md)에 정리되어 있습니다.

## 기여하기

이슈와 풀 리퀘스트를 환영합니다. 먼저 [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md)를 읽어 주세요. 단순 수정보다
큰 작업이라면 방향을 함께 정할 수 있도록 이슈를 먼저 열어 주세요. 보안 문제는
[SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md)에 안내된 대로 비공개로 제보해 주세요.

## 라이선스

[Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) 또는 [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT) 중 원하는 라이선스를 선택해 사용할 수 있습니다.
서드파티 코드의 출처는 [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md)에 밝혀 두었습니다.

Copyright (c) 2026 Digital Native, CO. Loomfox 이름, 로고, 여우 일러스트는 Digital Native, CO의 상표이며
코드 라이선스의 적용을 받지 않습니다. 자세한 내용은 [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md)를 참고하세요.

각 에이전트의 이름과 로고는 해당 소유자의 것이며, Loomfox는 그들과 제휴하거나 보증을 받지 않았습니다. 로고 출처: [Simple Icons](https://simpleicons.org) (CC0).
