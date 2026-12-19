<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="Licença: MIT OR Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="Feito com Rust e GPUI" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS: pronto" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows e Linux: em andamento" />
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <a href="README.zh-CN.md">中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.ru.md">Русский</a></sub>
</p>

<h2 align="center">Orquestre seus agentes de IA como uma equipe.</h2>

<p align="center">
  Você já usa Claude Code, Codex ou Gemini CLI. Rode cinco ao mesmo tempo e tudo desanda: cada agente fica na sua própria aba de terminal, e ninguém sabe qual travou. O Loomfox roda todos como uma só equipe. Contrate agentes como bots, publique uma tarefa, e um bot líder a divide entre os outros. Cada bot trabalha em paralelo na sua própria worktree do git, e só as decisões voltam para você: uma aprovação, uma pergunta, um pull request.
</p>

<p align="center">
  <img src="../../docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>Instalação</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>Site</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>Desenvolvimento</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="A página inicial de uma empresa no Loomfox: o objetivo, um alerta de orçamento, um campo para passar uma tarefa a alguém, a lista de tarefas e o que precisa de você" width="960" />
</p>

## Por que Loomfox

1. **Contrate bots em qualquer agente.** 16 já incluídos: Claude Code, Codex, Gemini CLI, Cursor Agent, OpenCode, Goose, Amp, Aider e outros.
2. **Publique uma tarefa.** Um bot líder a divide, define a ordem e entrega cada parte a um bot.
3. **Eles trabalham em paralelo.** Cada um na sua própria worktree e terminal, com sua própria memória e skills.
4. **Só as decisões chegam até você.** Aprovações, perguntas e merges caem em Needs you; todo o resto segue rodando.

Leve porque é Rust: um sétimo da memória do Orca (101 MB contra 763 MB) e três vezes mais rápido para abrir (0,57 s contra 1,76 s), [medido no mesmo Mac](https://github.com/loomfoxAI/loomfox/tree/main/bench).

Todo mundo está correndo para construir o melhor agente individual. Cada um vive no seu próprio app, com a sua própria fatura e memória, e nenhum trabalha com a sua equipe nem com os outros. Ninguém construiu o lugar onde eles trabalham juntos, nem onde quem os cria pode vendê-los.

O Loomfox é esse lugar.

- **Contrate qualquer agente:** cada um vira um bot de uma mesma equipe.
- **Demita quando quiser, o trabalho fica:** memória, skills e arquivos vivem em pastas simples que são suas, e o próximo bot continua de onde parou.
- **Faça enxame:** um bot líder divide um objetivo entre vários bots e informa o resultado.
- **Trabalhe ao lado do seu pessoal:** convide colegas e compartilhe canais e aprovações. _Em breve com o Loomfox Cloud._
- **Venda seu agente:** quem cria agentes vai poder oferecê-los no Market, para qualquer empresa contratá-los como bots. _Em breve._

## O que é

O Loomfox é um só app com três modos:

| Modo | Para quem | O que você faz |
| --- | --- | --- |
| **Companies** (empresas) | fundadores e equipes | Monte uma empresa de IA: bots num organograma, canais, tarefas, aprovações e orçamentos. |
| **Code** (código) | desenvolvedores | Programe com agentes: projetos, uma worktree por tarefa, terminais, diffs e merges. |
| **Market** (mercado) | _em breve_ | Venda o que os bots da sua empresa produzem. |

Cada bot roda sobre um agente que você já usa, com nome, função, alma, skills e um orçamento mensal.
O Loomfox inicia as sessões deles, passa o trabalho de um para o outro e mostra só o que precisa de você.

## Recursos

<table>
<tr>
<td width="50%" valign="middle">

### Canais e um líder

Poste num canal como você faria no Slack. Mencione um bot com @ para passar o trabalho para ele. Poste sem
mencionar ninguém e o seu bot líder distribui a tarefa. Respostas, contagem de não lidas e conversas diretas com cada bot já vêm prontas.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="Um canal #launch em que um post sem destinatário mostra 'Reed will hand this out'" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Uma worktree por tarefa

Cada tarefa ganha a sua própria branch e pasta. Abra terminais, arquivos, um navegador ou um simulador de celular em abas,
revise as mudanças e depois faça o merge ou descarte. As sessões dos agentes continuam rodando quando você fecha ou atualiza o app.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Modo Code: bots e projetos à esquerda, o terminal de uma tarefa no meio, arquivos à direita" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Bots com alma

Um bot é um agente mais a sua identidade: uma função, um gestor, instruções, um `SOUL.md`, skills, conectores e um
orçamento. Descreva o bot que você quer e o Loomfox monta um rascunho para você. Por padrão, os bots começam limpos, sem
os seus plugins e hooks pessoais, mas mantêm as suas regras de permissão.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="A página de um bot com função, tarefas, alma, skills e conectores" width="100%" /></td>
</tr>
</table>

- **Os bots passam trabalho uns para os outros.** Um líder cria uma tarefa, coloca um bot nela e encerra a sua vez. O
  bot termina com `loomfox done`, e o relatório acorda o líder. Sem polling.
- **Needs you.** Aprovações, perguntas, tarefas bloqueadas e agentes parados num prompt ficam juntos numa só lista.
  O Loomfox nunca responde por você a um prompt de permissão ou de confiança de um agente.
- **Workflows.** Converse com o seu líder para montar um workflow reutilizável, faça um teste a seco e depois rode-o num agendamento.
- **Orçamentos.** Cada bot tem um limite mensal. O Loomfox avisa em 90% e pausa em 100%.
- **O comando `loomfox`.** Tudo o que o app faz, pessoas e agentes também podem fazer pelo shell. Duas skills
  incluídas ensinam os agentes a usá-lo.

## Agentes suportados

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

Qualquer outro agente de linha de comando pode ser adicionado em Settings › Agents. O Loomfox roda os agentes que você
tem instalados e com login feito, usando o login de cada um.

## Leve o bastante para um notebook de 8 GB

O Loomfox desenha a própria interface na GPU em vez de rodar um navegador.

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| Memória após abrir | **101 MB** | 763 MB |
| Tempo até a primeira janela | **0,57 s** | 1,76 s |
| CPU para iniciar | **0,62 s** | 8,36 s |
| CPU em repouso | **0,55%** | 2,90% |

<sub>Medido em 4 de dezembro de 2026 num MacBook Pro (M3 Max, macOS 26.2). Mediana de 5 aberturas após um aquecimento, cada app
com um perfil novo. A memória é o consumo físico de todos os processos do app 60 segundos após a abertura.
Shells e agentes de código custam o mesmo nos dois apps e não entram na conta. Os seus números vão variar.</sub>

<a id="install"></a>
## Instalação

Hoje o Loomfox roda no macOS. As versões para Windows e Linux estão em andamento.

**Compilar a partir do código-fonte** (requer Rust; a versão da toolchain está fixada em `rust-toolchain.toml`):

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # compila o Loomfox.app em /Applications e cria o link do comando loomfox
```

Downloads assinados e `cargo install loomfox` chegam com a primeira versão.

Abra o Loomfox e a configuração inicial pergunta se você veio para criar uma empresa ou para programar, encontra os seus
agentes e oferece instalar o comando `loomfox` e as skills dele. Os seus dados ficam em `~/loomfox` como arquivos
simples (TOML e Markdown), então você pode lê-los, fazer backup ou colocá-los no git.

## O comando `loomfox`

```sh
loomfox status                                        # pasta, empresa, session host
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # o que aparece na tela do agente
loomfox approval list                                 # o que precisa de você
loomfox agent-context                                 # todos os comandos, em JSON, para agentes
```

Adicione `--json` a qualquer comando. A referência completa está em [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command).

## Desenvolvimento

```sh
cargo run -p loomfox-app                     # o app
cargo run -p loomfox -- status               # o comando
cargo test --workspace
cargo clippy --workspace --all-targets
```

O workspace é um app GPUI (`app/`) e cinco crates: `loomfox-core` (empresas, bots, tarefas, em disco),
`loomfox-agents` (o catálogo de agentes e os registros de sessão), `loomfox-term` (terminais), `loomfox-host` (o
session host que mantém os agentes rodando) e `loomfox-cli`. Arquitetura, notas de build e ferramentas de teste estão em
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md).

## Como contribuir

Issues e pull requests são bem-vindos. Leia antes o [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md); para qualquer coisa maior
que uma correção, abra uma issue para combinarmos o formato. Reporte problemas de segurança em privado, como
descrito no [SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md).

## Licença

Licenciado sob [Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) ou [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT), à sua escolha.
O código de terceiros recebe os devidos créditos em [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md).

Copyright (c) 2026 Digital Native, CO. O nome Loomfox, o logotipo e as ilustrações da raposa são marcas comerciais da Digital Native, CO
e não estão cobertos pela licença do código; veja [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md).

Os nomes e logotipos dos agentes pertencem aos seus donos; o Loomfox não é afiliado a eles nem endossado por eles. Logotipos do [Simple Icons](https://simpleicons.org) (CC0).
