<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="许可证：MIT OR Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="基于 Rust 和 GPUI 构建" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS：已可用" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows 和 Linux：开发中" />
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.pt.md">Português</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.ru.md">Русский</a></sub>
</p>

<h2 align="center">把你的 AI 智能体编排成一支团队。</h2>

<p align="center">
  你已经在用 Claude Code、Codex 或 Gemini CLI。可一旦同时跑五个，就乱套了：每个智能体各占一个终端标签页，没人知道哪个卡住了。Loomfox 让它们作为一支团队运行。把智能体招募为机器人，发布一个任务，主管机器人就会把它拆分给其他机器人。每个机器人在自己的 git worktree 里并行工作，只有需要你拍板的事才会回到你这里：一次审批、一个问题、一个 pull request。
</p>

<p align="center">
  <img src="../../docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>安装</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>官网</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>开发</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="Loomfox 中一家公司的主页：目标、预算提醒、给人分派任务的输入框、任务列表，以及需要你处理的事项" width="960" />
</p>

## 为什么选择 Loomfox

1. **在任意智能体上招募机器人。** 内置 16 种：Claude Code、Codex、Gemini CLI、Cursor Agent、OpenCode、Goose、Amp、Aider 等。
2. **发布一个任务。** 主管机器人负责拆分、排好顺序，再把每一部分交给一个机器人。
3. **它们并行工作。** 每个机器人都有自己的 worktree 和终端，以及自己的记忆和技能。
4. **只有决定才交给你。** 审批、提问和合并都汇集到 Needs you；其余的一切照常运行。

因为用 Rust 编写，所以很轻：内存只有 Orca 的七分之一（101 MB 对 763 MB），启动快三倍（0.57 秒对 1.76 秒），[在同一台 Mac 上测得](https://github.com/loomfoxAI/loomfox/tree/main/bench)。

人人都在争着打造最强的单个智能体。每个智能体各占一个应用，各有各的账单和记忆，既不能和你的团队协作，也无法彼此协作。还没有人打造一个让它们协同工作、也让开发者能出售它们的地方。

Loomfox 就是这个地方。

- **招募任何智能体：** 每一个都成为同一支团队里的机器人。
- **随时解雇，工作成果留下：** 记忆、技能和文件都保存在你自己的普通文件夹里，下一个机器人可以直接接手。
- **集群作战：** 由一个主管机器人把目标拆分给众多机器人，并回来汇报。
- **与你的同事并肩工作：** 邀请同事，共享频道和审批。_随 Loomfox Cloud 推出，即将到来。_
- **出售你的智能体：** 智能体开发者将可以在 Market 上架，任何公司都能把它们招募为机器人。_即将推出。_

## 这是什么

Loomfox 是一个应用，有三种模式：

| 模式 | 适合 | 你可以做什么 |
| --- | --- | --- |
| **Companies**（公司） | 创始人和团队 | 组建一家 AI 公司：组织架构里的机器人、频道、任务、审批和预算。 |
| **Code**（编码） | 开发者 | 和智能体一起写代码：项目、每个任务一个 worktree、终端、diff 和 merge。 |
| **Market**（市场） | _即将推出_ | 出售你公司里机器人的工作成果。 |

每个机器人都跑在你已经在用的智能体上，再加上名字、角色、灵魂（soul）、技能和月度预算。
Loomfox 负责启动它们的会话、在它们之间交接工作，只把需要你处理的事情推到你面前。

## 功能

<table>
<tr>
<td width="50%" valign="middle">

### 频道与负责人

像在 Slack 里一样往频道发消息。@ 某个机器人，就把活交给它。不 @ 任何人，
负责人（lead）机器人会帮你分派。回复、未读数，以及和每个机器人的私聊都是内置的。

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="#launch 频道中，一条没有 @ 任何人的消息显示“Reed will hand this out”" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### 每个任务一个 worktree

每个任务都有自己的分支和文件夹。在标签页里打开终端、文件、浏览器或手机模拟器，
审查改动，然后 merge 或丢弃。退出或更新应用时，智能体会话会继续运行。

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Code 模式：左侧是机器人和项目，中间是任务的终端，右侧是文件" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### 有灵魂的机器人

机器人就是一个智能体，加上它的身份：角色、上级、指令、`SOUL.md`、技能、连接器和
预算。描述你想要的机器人，Loomfox 会帮你起草一个。机器人默认以干净状态启动，不带
你的个人插件和 hook，但会保留你的权限规则。

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="机器人页面，显示它的角色、任务、灵魂、技能和连接器" width="100%" /></td>
</tr>
</table>

- **机器人之间互相交接工作。** 负责人创建任务、让某个机器人开工，然后结束自己这一轮。
  机器人用 `loomfox done` 收尾，报告会唤醒负责人。无需轮询。
- **Needs you。** 审批、提问、受阻的任务，以及停在提示符前等待的智能体，都汇总在一个列表里。
  Loomfox 绝不会替你回答智能体的权限或信任提示。
- **工作流。** 和负责人聊天，起草一个可重复的工作流，先试运行，再按计划定时执行。
- **预算。** 每个机器人都有月度额度。用到 90% 时 Loomfox 会提醒，到 100% 时会暂停。
- **`loomfox` 命令。** 应用能做的一切，人和智能体都能在 shell 里完成。两个内置的
  技能会教智能体怎么用它。

## 支持的智能体

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

其他任何命令行智能体都可以在 Settings › Agents 里添加。Loomfox 运行的是你已安装并登录的智能体，
使用它们各自的登录凭证。

## 8 GB 笔记本也跑得动

Loomfox 在 GPU 上自绘界面，而不是跑一个浏览器。

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| 启动后内存占用 | **101 MB** | 763 MB |
| 首个窗口出现时间 | **0.57 s** | 1.76 s |
| 启动消耗的 CPU 时间 | **0.62 s** | 8.36 s |
| 空闲时 CPU 占用 | **0.55 %** | 2.90 % |

<sub>测试于 2026 年 12 月 4 日，MacBook Pro（M3 Max，macOS 26.2）。预热后启动 5 次取中位数，每个应用
都使用全新的配置文件。内存为启动 60 秒后应用所有进程的物理内存占用（physical footprint）。
shell 和编程智能体在两个应用中的开销相同，未计入。实际数值因机器而异。</sub>

<a id="install"></a>
## 安装

Loomfox 目前支持 macOS。Windows 和 Linux 版本正在开发中。

**从源码构建**（需要 Rust；工具链版本固定在 `rust-toolchain.toml` 中）：

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # 将 Loomfox.app 构建到 /Applications，并链接 loomfox 命令
```

签名的安装包和 `cargo install loomfox` 将随首个正式版本一起提供。

打开 Loomfox，首次运行的引导会问你是来开公司还是来写代码，自动找到你的
智能体，并提供安装 `loomfox` 命令及其技能。你的数据以普通文件（TOML 和 Markdown）的形式
存放在 `~/loomfox` 中，可以直接阅读、备份，或纳入 git 管理。

## `loomfox` 命令

```sh
loomfox status                                        # 文件夹、公司、会话宿主
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # 智能体屏幕上显示的内容
loomfox approval list                                 # 需要你处理的事项
loomfox agent-context                                 # 所有命令，JSON 格式，供智能体使用
```

任何命令都可以加 `--json`。完整参考见 [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command)。

## 开发

```sh
cargo run -p loomfox-app                     # 应用
cargo run -p loomfox -- status               # 命令行
cargo test --workspace
cargo clippy --workspace --all-targets
```

整个 workspace 由一个 GPUI 应用（`app/`）和五个 crate 组成：`loomfox-core`（公司、机器人、任务及磁盘存储）、
`loomfox-agents`（智能体目录和会话记录）、`loomfox-term`（终端）、`loomfox-host`（让智能体持续运行的
会话宿主）以及 `loomfox-cli`。架构、构建说明和测试工具见
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md)。

## 参与贡献

欢迎提交 issue 和 pull request。请先阅读 [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md)；如果改动不只是修个 bug，
请先开一个 issue，方便我们先对齐方案。安全问题请按
[SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md) 中的说明私下报告。

## 许可证

可任选 [Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) 或 [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT) 许可证。
第三方代码的署名见 [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md)。

Copyright (c) 2026 Digital Native, CO。Loomfox 名称、标志和狐狸插画是 Digital Native, CO 的商标，
不在代码许可证的授权范围内；详见 [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md)。

各智能体的名称和标志归其所有者所有；Loomfox 与它们没有关联，也未获其认可。标志来自 [Simple Icons](https://simpleicons.org)（CC0）。
