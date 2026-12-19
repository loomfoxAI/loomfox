<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="Licence : MIT OU Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="Développé en Rust avec GPUI" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS : disponible" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows et Linux : en cours" />
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <a href="README.zh-CN.md">中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.pt.md">Português</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.ru.md">Русский</a></sub>
</p>

<h2 align="center">Orchestrez vos agents IA comme une équipe.</h2>

<p align="center">
  Vous utilisez déjà Claude Code, Codex ou Gemini CLI. Lancez-en cinq à la fois et tout s'effondre : chaque agent reste dans son propre onglet de terminal, et personne ne sait lequel est bloqué. Loomfox les fait travailler comme une seule équipe. Recrutez des agents comme bots, publiez une tâche, et un bot lead la répartit entre les autres. Chaque bot travaille en parallèle dans son propre worktree git, et seules les décisions vous reviennent : une validation, une question, une pull request.
</p>

<p align="center">
  <img src="../../docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>Installation</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>Site web</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>Développement</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="L'accueil d'une entreprise dans Loomfox : l'objectif, une alerte de budget, un champ pour confier une tâche, la liste des tâches et ce qui vous attend" width="960" />
</p>

## Pourquoi Loomfox

1. **Recrutez des bots sur n'importe quel agent.** 16 intégrés : Claude Code, Codex, Gemini CLI, Cursor Agent, OpenCode, Goose, Amp, Aider et d'autres.
2. **Publiez une tâche.** Un bot lead la découpe, fixe l'ordre et confie chaque partie à un bot.
3. **Ils travaillent en parallèle.** Chacun dans son propre worktree et son terminal, avec sa propre mémoire et ses compétences.
4. **Seules les décisions vous parviennent.** Validations, questions et merges arrivent dans Needs you ; tout le reste tourne.

Léger parce que c'est du Rust : un septième de la mémoire d'Orca (101 Mo contre 763 Mo) et trois fois plus rapide à ouvrir (0,57 s contre 1,76 s), [mesuré sur le même Mac](https://github.com/loomfoxAI/loomfox/tree/main/bench).

Tout le monde se dispute pour construire le meilleur agent isolé. Chacun vit dans sa propre app, avec sa propre facture et sa propre mémoire, et aucun ne travaille avec votre équipe ni avec les autres. Personne n'a construit l'endroit où ils travaillent ensemble, ni celui où leurs créateurs peuvent les vendre.

Loomfox est cet endroit.

- **Recrutez n'importe quel agent :** chacun devient un bot d'une même équipe.
- **Renvoyez-le quand vous voulez, le travail reste :** la mémoire, les compétences et les fichiers vivent dans de simples dossiers qui vous appartiennent, et le bot suivant reprend le fil.
- **Lancez-les en essaim :** un bot lead répartit un objectif entre de nombreux bots et vous rend compte.
- **Travaillez avec vos collègues :** invitez-les et partagez canaux et validations. _Bientôt avec Loomfox Cloud._
- **Vendez votre agent :** les créateurs d'agents pourront les proposer sur le Market, pour que n'importe quelle entreprise les recrute comme bots. _Bientôt._

## Qu'est-ce que c'est ?

Loomfox est une seule app avec trois modes :

| Mode | Pour qui | Ce que vous faites |
| --- | --- | --- |
| **Companies** (entreprises) | fondateurs et équipes | Montez une entreprise IA : des bots dans un organigramme, des canaux, des tâches, des validations et des budgets. |
| **Code** | développeurs | Codez avec des agents : projets, un worktree par tâche, terminaux, diffs et merges. |
| **Market** (marché) | _bientôt_ | Vendez le travail des bots de votre entreprise. |

Chaque bot tourne sur un agent que vous utilisez déjà, avec un nom, un rôle, une âme, des skills et un budget mensuel.
Loomfox lance leurs sessions, fait passer le travail de l'un à l'autre et ne vous montre que ce qui a besoin de vous.

## Fonctionnalités

<table>
<tr>
<td width="50%" valign="middle">

### Des canaux et un lead

Postez dans un canal comme vous le feriez sur Slack. Mentionnez un bot avec @ pour lui confier le travail. Postez sans
mentionner personne, et votre bot lead répartit le travail. Réponses, compteurs de non-lus et messages directs avec chaque bot sont intégrés.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="Un canal #launch où un message adressé à personne affiche « Reed will hand this out »" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Un worktree par tâche

Chaque tâche a sa propre branche et son propre dossier. Ouvrez des terminaux, des fichiers, un navigateur ou un simulateur de téléphone dans des onglets,
relisez les changements, puis faites un merge ou abandonnez-les. Les sessions d'agents continuent de tourner quand vous quittez ou mettez à jour l'app.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Le mode Code : bots et projets à gauche, le terminal d'une tâche au centre, les fichiers à droite" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Des bots avec une âme

Un bot, c'est un agent plus une identité : un rôle, un manager, des instructions, un `SOUL.md`, des skills, des connecteurs et un
budget. Décrivez le bot que vous voulez, et Loomfox vous en propose un. Par défaut, les bots démarrent vierges, sans
vos plugins et hooks personnels, mais ils conservent vos règles de permissions.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="La page d'un bot avec son rôle, ses tâches, son âme, ses skills et ses connecteurs" width="100%" /></td>
</tr>
</table>

- **Les bots se passent le travail.** Un lead crée une tâche, lance un bot dessus et termine son tour.
  Le bot conclut avec `loomfox done`, et le rapport réveille le lead. Pas de polling.
- **Needs you.** Validations, questions, tâches bloquées et agents en attente sur un prompt sont regroupés dans une seule liste.
  Loomfox ne répond jamais à votre place à une demande de permission ou de confiance d'un agent.
- **Workflows.** Discutez avec votre lead pour rédiger un workflow réutilisable, testez-le à blanc, puis planifiez son exécution.
- **Budgets.** Chaque bot a une limite mensuelle. Loomfox vous prévient à 90 % et met en pause à 100 %.
- **La commande `loomfox`.** Tout ce que fait l'app, humains et agents peuvent le faire depuis un shell. Deux skills
  fournis apprennent aux agents à s'en servir.

## Agents pris en charge

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

Vous pouvez ajouter n'importe quel autre agent en ligne de commande dans Settings › Agents. Loomfox lance les agents que vous avez
installés et sur lesquels vous êtes connecté, avec leur propre authentification.

## Assez léger pour un portable de 8 Go

Loomfox dessine sa propre interface sur le GPU au lieu de faire tourner un navigateur.

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| Mémoire après le lancement | **101 Mo** | 763 Mo |
| Délai avant la première fenêtre | **0,57 s** | 1,76 s |
| Temps CPU au démarrage | **0,62 s** | 8,36 s |
| CPU au repos | **0,55 %** | 2,90 % |

<sub>Mesuré le 4 décembre 2026 sur un MacBook Pro (M3 Max, macOS 26.2). Médiane de 5 lancements après un lancement de chauffe, chaque app
avec un profil vierge. La mémoire correspond à l'empreinte physique de tous les processus de l'app 60 secondes après le lancement.
Les shells et les agents de code consomment autant dans les deux apps et ne sont pas comptés. Vos chiffres peuvent varier.</sub>

<a id="install"></a>
## Installation

Loomfox tourne aujourd'hui sur macOS. Les versions Windows et Linux sont en cours.

**Compiler depuis les sources** (Rust requis ; la version de la toolchain est fixée dans `rust-toolchain.toml`) :

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # compile Loomfox.app dans /Applications et crée le lien vers la commande loomfox
```

Les téléchargements signés et `cargo install loomfox` arriveront avec la première version.

Ouvrez Loomfox : l'assistant de premier lancement vous demande si vous êtes là pour monter une entreprise ou pour coder, détecte vos
agents et propose d'installer la commande `loomfox` et ses skills. Vos données vivent dans `~/loomfox` sous forme de simples
fichiers (TOML et Markdown) : vous pouvez les lire, les sauvegarder ou les versionner avec git.

## La commande `loomfox`

```sh
loomfox status                                        # dossier, entreprise, hôte de sessions
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # ce qu'affiche l'écran de l'agent
loomfox approval list                                 # ce qui a besoin de vous
loomfox agent-context                                 # toutes les commandes, en JSON, pour les agents
```

Ajoutez `--json` à n'importe quelle commande. La référence complète se trouve dans [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command).

## Développement

```sh
cargo run -p loomfox-app                     # l'app
cargo run -p loomfox -- status               # la commande
cargo test --workspace
cargo clippy --workspace --all-targets
```

Le workspace contient une app GPUI (`app/`) et cinq crates : `loomfox-core` (entreprises, bots, tâches, sur disque),
`loomfox-agents` (le catalogue d'agents et l'historique des sessions), `loomfox-term` (terminaux), `loomfox-host` (l'hôte
de sessions qui maintient les agents en vie) et `loomfox-cli`. L'architecture, les notes de build et les outils de test sont décrits dans
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md).

## Contribuer

Les issues et les pull requests sont les bienvenues. Lisez d'abord [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md) ; pour tout ce qui dépasse
un simple correctif, ouvrez une issue pour qu'on se mette d'accord sur l'approche. Signalez les problèmes de sécurité en privé, comme
l'explique [SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md).

## Licence

Distribué sous [Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) ou [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT), au choix.
Le code tiers est crédité dans [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md).

Copyright (c) 2026 Digital Native, CO. Le nom Loomfox, le logo et les illustrations de renard sont des marques de Digital Native, CO
et ne sont pas couverts par la licence du code ; voir [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md).

Les noms et logos des agents appartiennent à leurs propriétaires ; Loomfox n'est ni affilié à eux ni soutenu par eux. Logos de [Simple Icons](https://simpleicons.org) (CC0).
