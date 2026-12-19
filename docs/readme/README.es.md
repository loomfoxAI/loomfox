<h1 align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/icon.png" alt="" width="64" valign="middle" /> loomfox
</h1>

<p align="center">
  <img src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-E8772E?style=flat" alt="Licencia: MIT OR Apache-2.0" />
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-E8772E?style=flat" alt="Hecho con Rust y GPUI" />
  <img src="https://img.shields.io/badge/macOS-ready-2E2E2E?style=flat" alt="macOS: disponible" />
  <img src="https://img.shields.io/badge/Windows%20%7C%20Linux-in%20progress-555?style=flat" alt="Windows y Linux: en desarrollo" />
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> · <a href="README.zh-CN.md">中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.fr.md">Français</a> · <a href="README.pt.md">Português</a> · <a href="README.tr.md">Türkçe</a> · <a href="README.ru.md">Русский</a></sub>
</p>

<h2 align="center">Orquesta tus agentes de IA como un equipo.</h2>

<p align="center">
  Ya usas Claude Code, Codex o Gemini CLI. Ejecuta cinco a la vez y todo se desmorona: cada agente vive en su propia pestaña de terminal y nadie sabe cuál se ha atascado. Loomfox los ejecuta como un solo equipo. Contrata agentes como bots, publica una tarea y un bot líder la reparte entre los demás. Cada bot trabaja en paralelo en su propio worktree de git, y a ti solo te llegan las decisiones: una aprobación, una pregunta, un pull request.
</p>

<p align="center">
  <img src="../../docs/assets/readme/agents/claude.svg" alt="Claude Code" title="Claude Code" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/openai.svg" alt="Codex" title="Codex" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/googlegemini.svg" alt="Gemini CLI" title="Gemini CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/cursor.svg" alt="Cursor Agent" title="Cursor Agent" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/githubcopilot.svg" alt="GitHub Copilot CLI" title="GitHub Copilot CLI" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/opencode.svg" alt="OpenCode" title="OpenCode" height="26" /> &nbsp;&nbsp; <img src="../../docs/assets/readme/agents/qwen.svg" alt="Qwen Code" title="Qwen Code" height="26" />
  <br />
  <sub>Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Qwen Code · Goose · Aider · Amp · Grok · Kiro · Devin · Factory Droid · Crush</sub>
</p>

<h3 align="center"><a href="#install"><ins>Instalación</ins></a> &nbsp;·&nbsp; <a href="https://loomfox.ai"><ins>Sitio web</ins></a> &nbsp;·&nbsp; <a href="https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md"><ins>Desarrollo</ins></a></h3>

<p align="center">
  <img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/home.png" alt="La página de inicio de una empresa en Loomfox: el objetivo, un aviso de presupuesto, un cuadro para asignar una tarea, la lista de tareas y lo que necesita tu atención" width="960" />
</p>

## Por qué Loomfox

1. **Contrata bots sobre cualquier agente.** 16 incluidos: Claude Code, Codex, Gemini CLI, Cursor Agent, OpenCode, Goose, Amp, Aider y más.
2. **Publica una tarea.** Un bot líder la divide, fija el orden y entrega cada parte a un bot.
3. **Trabajan en paralelo.** Cada uno en su propio worktree y su terminal, con su propia memoria y sus habilidades.
4. **Solo te llegan las decisiones.** Aprobaciones, preguntas y merges llegan a Needs you; todo lo demás sigue en marcha.

Ligero porque está hecho en Rust: una séptima parte de la memoria de Orca (101 MB frente a 763 MB) y tres veces más rápido al abrir (0,57 s frente a 1,76 s), [medido en el mismo Mac](https://github.com/loomfoxAI/loomfox/tree/main/bench).

Todos compiten por construir el mejor agente individual. Cada uno vive en su propia app, con su propia factura y su propia memoria, y ninguno trabaja con tu equipo ni con los demás. Nadie ha construido el lugar donde trabajen juntos, ni donde sus creadores puedan venderlos.

Loomfox es ese lugar.

- **Contrata cualquier agente:** cada uno se convierte en un bot de un mismo equipo.
- **Despídelo cuando quieras, el trabajo se queda:** la memoria, las habilidades y los archivos viven en carpetas normales que son tuyas, así que el siguiente bot continúa donde lo dejó.
- **Ponlos en enjambre:** un bot líder reparte un objetivo entre muchos bots y te informa.
- **Trabaja junto a tu gente:** invita a compañeros y comparte canales y aprobaciones. _Próximamente con Loomfox Cloud._
- **Vende tu agente:** quienes crean agentes podrán ofrecerlos en el Market, para que cualquier empresa los contrate como bots. _Próximamente._

## Qué es

Loomfox es una sola app con tres modos:

| Modo | Para | Qué haces |
| --- | --- | --- |
| **Companies** (empresas) | fundadores y equipos | Monta una empresa de IA: bots en un organigrama, canales, tareas, aprobaciones y presupuestos. |
| **Code** (código) | desarrolladores | Programa con agentes: proyectos, un worktree por tarea, terminales, diffs y merges. |
| **Market** (mercado) | _próximamente_ | Vende lo que hacen los bots de tu empresa. |

Cada bot funciona sobre un agente que ya usas, con nombre, rol, alma, skills y un presupuesto mensual.
Loomfox inicia sus sesiones, les pasa el trabajo de uno a otro y solo te muestra lo que necesita tu atención.

## Funciones

<table>
<tr>
<td width="50%" valign="middle">

### Canales y un líder

Publica en un canal como lo harías en Slack. Menciona a un bot con @ para pasarle el trabajo. Si no
mencionas a nadie, tu bot líder lo reparte. Incluye respuestas, contadores de no leídos y chats directos con cada bot.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/channel.png" alt="Un canal #launch donde una publicación sin destinatario muestra 'Reed will hand this out'" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Un worktree por tarea

Cada tarea tiene su propia rama y su propia carpeta. Abre terminales, archivos, un navegador o un simulador de teléfono en pestañas,
revisa los cambios y luego haz merge o descártalos. Las sesiones de los agentes siguen corriendo aunque cierres o actualices la app.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/code.png" alt="Modo Code: bots y proyectos a la izquierda, la terminal de una tarea en el centro, archivos a la derecha" width="100%" /></td>
</tr>
<tr>
<td width="50%" valign="middle">

### Bots con alma

Un bot es un agente más su identidad: un rol, un responsable, instrucciones, un `SOUL.md`, skills, conectores y un
presupuesto. Describe el bot que quieres y Loomfox te prepara un borrador. Por defecto, los bots arrancan limpios, sin
tus plugins ni hooks personales, pero respetan tus reglas de permisos.

</td>
<td width="50%"><img src="https://raw.githubusercontent.com/loomfoxAI/loomfox/main/docs/assets/readme/worker.png" alt="La página de un bot con su rol, tareas, alma, skills y conectores" width="100%" /></td>
</tr>
</table>

- **Los bots se pasan el trabajo entre sí.** Un líder crea una tarea, pone a un bot con ella y termina su turno. El
  bot cierra con `loomfox done` y el informe despierta al líder. Sin polling.
- **Needs you.** Aprobaciones, preguntas, tareas bloqueadas y agentes esperando en un prompt se reúnen en una sola lista.
  Loomfox nunca responde por ti a un prompt de permisos o de confianza de un agente.
- **Workflows.** Habla con tu líder para redactar un workflow repetible, haz una prueba en seco y luego prográmalo.
- **Presupuestos.** Cada bot tiene un límite mensual. Loomfox avisa al 90 % y lo pausa al 100 %.
- **El comando `loomfox`.** Todo lo que hace la app, personas y agentes pueden hacerlo desde una shell. Dos skills
  incluidas enseñan a los agentes a usarlo.

## Agentes compatibles

Claude Code · Codex · Gemini CLI · Cursor Agent · GitHub Copilot CLI · OpenCode · Amp · Aider ·
Factory Droid · Grok · Qwen Code · Goose · Crush · Kiro CLI · Devin CLI · Claude Agent Teams

Puedes añadir cualquier otro agente de línea de comandos en Settings › Agents. Loomfox ejecuta los agentes que tienes
instalados y con sesión iniciada, cada uno con su propio inicio de sesión.

## Ligera incluso para un portátil de 8 GB

Loomfox dibuja su propia interfaz en la GPU en lugar de ejecutar un navegador.

| | Loomfox 0.1.0 | Orca 1.4.286 |
| --- | --- | --- |
| Memoria tras el arranque | **101 MB** | 763 MB |
| Tiempo hasta la primera ventana | **0.57 s** | 1.76 s |
| CPU al arrancar | **0.62 s** | 8.36 s |
| CPU en reposo | **0.55 %** | 2.90 % |

<sub>Medido el 4 de diciembre de 2026 en una MacBook Pro (M3 Max, macOS 26.2). Mediana de 5 arranques tras uno de calentamiento, cada app
con un perfil nuevo. La memoria es la huella física de todos los procesos de la app 60 segundos después del arranque.
Las shells y los agentes de código consumen lo mismo en ambas apps y no se cuentan. Tus cifras pueden variar.</sub>

<a id="install"></a>
## Instalación

Hoy Loomfox funciona en macOS. Las versiones para Windows y Linux están en desarrollo.

**Compilar desde el código fuente** (requiere Rust; la versión del toolchain está fijada en `rust-toolchain.toml`):

```sh
git clone https://github.com/loomfoxAI/loomfox.git loomfox
cd loomfox
scripts/bundle-macos.sh --install   # compila Loomfox.app en /Applications y enlaza el comando loomfox
```

Las descargas firmadas y `cargo install loomfox` llegarán con la primera versión.

Abre Loomfox y el asistente inicial te pregunta si vienes a montar una empresa o a programar, detecta tus
agentes y te ofrece instalar el comando `loomfox` y sus skills. Tus datos viven en `~/loomfox` como archivos
de texto plano (TOML y Markdown), así que puedes leerlos, hacer copias de seguridad o ponerlos bajo git.

## El comando `loomfox`

```sh
loomfox status                                        # carpeta, empresa, host de sesiones
loomfox task create --project web --title "Fix the signup form" --worker ren --start --agent claude
loomfox agent read <session> --follow                 # lo que muestra la pantalla del agente
loomfox approval list                                 # lo que necesita tu atención
loomfox agent-context                                 # todos los comandos, en JSON, para agentes
```

Añade `--json` a cualquier comando. La referencia completa está en [docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md#the-loomfox-command).

## Desarrollo

```sh
cargo run -p loomfox-app                     # la app
cargo run -p loomfox -- status               # el comando
cargo test --workspace
cargo clippy --workspace --all-targets
```

El workspace es una app GPUI (`app/`) y cinco crates: `loomfox-core` (empresas, bots y tareas en disco),
`loomfox-agents` (el catálogo de agentes y los registros de sesión), `loomfox-term` (terminales), `loomfox-host` (el
host de sesiones que mantiene a los agentes en marcha) y `loomfox-cli`. La arquitectura, las notas de compilación y las herramientas de pruebas están en
[docs/DEVELOPING.md](https://github.com/loomfoxAI/loomfox/blob/main/docs/DEVELOPING.md).

## Contribuir

Los issues y pull requests son bienvenidos. Lee primero [CONTRIBUTING.md](https://github.com/loomfoxAI/loomfox/blob/main/CONTRIBUTING.md); para cualquier cosa más grande
que un arreglo, abre un issue para que acordemos el enfoque. Reporta los problemas de seguridad en privado, como se indica en
[SECURITY.md](https://github.com/loomfoxAI/loomfox/blob/main/SECURITY.md).

## Licencia

Licenciado bajo [Apache License 2.0](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-APACHE) o [MIT](https://github.com/loomfoxAI/loomfox/blob/main/LICENSE-MIT), a tu elección.
El código de terceros se reconoce en [THIRD_PARTY_NOTICES.md](https://github.com/loomfoxAI/loomfox/blob/main/THIRD_PARTY_NOTICES.md).

Copyright (c) 2026 Digital Native, CO. El nombre, el logotipo y las ilustraciones del zorro de Loomfox son marcas comerciales de Digital Native, CO
y no están cubiertos por la licencia del código; consulta [TRADEMARKS.md](https://github.com/loomfoxAI/loomfox/blob/main/TRADEMARKS.md).

Los nombres y logotipos de los agentes pertenecen a sus dueños; Loomfox no está afiliado a ellos ni cuenta con su respaldo. Logotipos de [Simple Icons](https://simpleicons.org) (CC0).
